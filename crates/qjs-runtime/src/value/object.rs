//! Ordinary object identity, internal slots and live prototype edges.
//!
//! NamedStore is the sole string/symbol authority. Layouts own key leases;
//! per-object slots contain values, with accessors cold. Layouts include
//! prototype identity; prototype-mode cells guard inherited structural facts.
//! Pure String virtual-index hooks do not materialize or intern on reads.

use std::{
    cell::{Cell, OnceCell, RefCell},
    collections::HashMap,
    fmt,
    rc::Rc,
};

use crate::private::{PrivateEnvironment, PrivateStorage};
use crate::{ArrayRef, Function, RuntimeError, function::DynamicBindings, proxy::ProxyRef};

use super::{Property, Value};

mod array_buffer_methods;
mod class_fields;
mod cold;
pub(crate) use array_buffer_methods::{
    FIXED_BACKING_DETACHED, FIXED_BACKING_HEADER_LEN, FIXED_BACKING_IMMUTABLE, FixedBufferBacking,
};
use cold::{ColdPayload, TypedArrayColdData};
mod construction;
mod data_write;
mod internal_slots;
mod key_order;
mod literal;
mod named_properties;
mod ordered_data_builder;
mod slot_reads;
mod teardown;
mod typed_array_methods;

use super::heap_rc::{HeapRc, HeapWeak};
use super::layout::NamedStore;
pub(crate) use internal_slots::{
    ArrayIteratorKind, ArrayIteratorSlots, DataViewSlots, DisposableResource,
    DisposableResourceKind, FinalizationRegistryCell, IteratorHelperSlots, IteratorHelperState,
    MapIteratorKind, MapIteratorSlots, PromiseReaction, PromiseReactionTarget, PromiseState,
    RegExpStringIteratorSlots, SetIteratorKind, SetIteratorSlots, StringIteratorSlots,
    WrapForValidIteratorSlots,
};
pub(crate) use literal::ObjectLiteralShape;

pub(crate) use ordered_data_builder::OrderedDataPropertyBuilder;
pub(crate) use slot_reads::{
    POLY_MISSING_BIT, POLY_NON_OWN_BIT, POLY_READONLY_BIT, POLY_SLOT_MASK, POLY_WRITABLE_BIT,
    PolySharedMatch,
};

type NamespaceBindingCell = DynamicBindings;
pub(crate) type NamespaceAliasMap = HashMap<crate::JsString, (NamespaceBindingCell, String)>;

/// Result of probing one ordinary object's string-keyed storage for the VM
/// direct-get path. A data hit clones only its value; descriptors that need
/// observable accessor or module-namespace behavior stay on the slow path.
pub(crate) enum OwnDataPropertyRead {
    Missing,
    Data(Value),
    NeedsSlowPath,
}

/// Result of trying to complete `OrdinarySet` against an existing own data
/// property. `NeedsSlowPath` preserves the full descriptor/prototype path.
pub(crate) enum OwnDataPropertyWrite {
    Written,
    ReadOnly,
    NeedsSlowPath,
}

#[derive(Clone)]
pub(crate) struct ModuleNamespaceBindings {
    lexical: NamespaceBindingCell,
    aliases: Rc<NamespaceAliasMap>,
}

impl ModuleNamespaceBindings {
    #[allow(clippy::mutable_key_type)]
    pub(crate) fn new(lexical: NamespaceBindingCell, aliases: NamespaceAliasMap) -> Self {
        Self {
            lexical,
            aliases: Rc::new(aliases),
        }
    }

    fn value_for_export(
        &self,
        export_name: &crate::JsString,
    ) -> Option<Result<Value, RuntimeError>> {
        if let Some((lexical, binding_name)) = self.aliases.get(export_name) {
            return lexical.cell(binding_name).map(|cell| cell.read());
        }
        if let Some(ascii) = export_name.as_ascii() {
            return self.lexical.cell(ascii).map(|cell| cell.read());
        }
        let utf8 = export_name.to_utf8_strict().ok()?;
        self.lexical.cell(&utf8).map(|cell| cell.read())
    }

    fn value_for_export_str(&self, export_name: &str) -> Option<Result<Value, RuntimeError>> {
        self.value_for_export(&crate::JsString::from(export_name))
    }

    fn defer_children(self, pending: &mut Vec<Value>) {
        self.lexical.release_into(pending);
        if let Some(aliases) = Rc::into_inner(self.aliases) {
            for (_, (lexical, _)) in aliases {
                lexical.release_into(pending);
            }
        }
    }
}

/// A [[Prototype]] slot value. Most prototypes are plain objects, but a
/// function may also sit in a prototype chain (for example a subclass
/// constructor whose [[Prototype]] is its superclass, or an object created with
/// `Object.create(fn)`). The variants keep both forms first-class so property
/// lookup walks through either uniformly.
#[derive(Clone)]
#[allow(clippy::large_enum_variant)]
pub(crate) enum Prototype {
    Object(ObjectRef),
    /// A live array object used as a [[Prototype]]. Keep the original
    /// `ArrayRef`, rather than copying its current descriptors into an
    /// `ObjectRef`, so later indexed-property mutations remain observable.
    Array(ArrayPrototypeRef),
    Function(Function),
    Proxy(ProxyRef),
    Map(super::MapRef),
    Set(super::SetRef),
}

/// A live array prototype identity; no contextual wrapper allocation.
#[derive(Clone)]
pub(crate) struct ArrayPrototypeRef(ArrayRef);

impl ArrayPrototypeRef {
    pub(crate) fn array_ref(&self) -> &ArrayRef {
        &self.0
    }

    pub(crate) fn array(&self) -> ArrayRef {
        self.0.clone()
    }

    pub(crate) fn into_array(self) -> ArrayRef {
        self.0
    }

    pub(crate) fn effective_prototype_slot(&self) -> Option<Prototype> {
        self.0.prototype_slot()
    }

    fn ptr_eq(&self, other: &Self) -> bool {
        self.0.ptr_eq(&other.0)
    }

    pub(crate) fn property_js(&self, key: &crate::JsString) -> Option<Property> {
        crate::array_own_js_property_descriptor(&self.0, key).or_else(|| {
            self.effective_prototype_slot()
                .and_then(|prototype| prototype.property_js(key))
        })
    }
}

impl Prototype {
    pub(crate) fn array(array: ArrayRef) -> Self {
        Self::Array(ArrayPrototypeRef(array))
    }

    pub(crate) fn identity(&self) -> (u8, usize) {
        match self {
            Self::Object(o) => (1, o.address()),
            Self::Array(a) => (2, a.array_ref().address()),
            Self::Function(f) => (3, f.address()),
            Self::Proxy(p) => (4, p.address()),
            Self::Map(m) => (5, m.address()),
            Self::Set(s) => (6, s.address()),
        }
    }
    #[inline(always)]
    pub(crate) fn load_guarded_data(&self, slot: u32) -> Option<Value> {
        use super::named::NamedTarget;
        match self {
            Self::Object(o) => NamedTarget::Object(o).load_data(slot),
            Self::Array(a) => NamedTarget::Array(a.array_ref()).load_data(slot),
            Self::Function(f) => NamedTarget::Function(f).load_data(slot),
            Self::Map(m) => NamedTarget::Map(m).load_data(slot),
            Self::Set(s) => NamedTarget::Set(s).load_data(slot),
            Self::Proxy(_) => None,
        }
    }
    pub(crate) fn into_value(self) -> Value {
        match self {
            Self::Object(v) => Value::object(v),
            Self::Array(v) => Value::array(v.0),
            Self::Function(v) => Value::function(v),
            Self::Proxy(v) => Value::proxy(v),
            Self::Map(v) => Value::map(v),
            Self::Set(v) => Value::set(v),
        }
    }

    pub(crate) fn ptr_eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Object(left), Self::Object(right)) => left.ptr_eq(right),
            (Self::Array(left), Self::Array(right)) => left.ptr_eq(right),
            (Self::Function(left), Self::Function(right)) => left.ptr_eq(right),
            (Self::Proxy(left), Self::Proxy(right)) => left.ptr_eq(right),
            (Self::Map(left), Self::Map(right)) => left.ptr_eq(right),
            (Self::Set(left), Self::Set(right)) => left.ptr_eq(right),
            _ => false,
        }
    }

    /// Walks this prototype (and its own chain) for the data/accessor property
    /// `key`, returning the first match.
    pub(crate) fn property(&self, key: &str) -> Option<Property> {
        let mut current = Some(self.clone());
        while let Some(proto) = current {
            match proto {
                Self::Object(object) => {
                    if object.is_typed_array_exotic()
                        && crate::typed_array::canonical_numeric_index(key).is_some()
                    {
                        return crate::typed_array::typed_array_own_property_descriptor(
                            &object, key,
                        );
                    }
                    if let Some(prop) = object.own_property(key) {
                        return Some(prop);
                    }
                    current = object.prototype_slot();
                }
                Self::Array(array) => {
                    if let Some(prop) = crate::array_own_property_descriptor(array.array_ref(), key)
                    {
                        return Some(prop);
                    }
                    current = array.effective_prototype_slot();
                }
                Self::Function(function) => {
                    if let Some(prop) = function.own_property(key) {
                        return Some(prop);
                    }
                    current = function.effective_internal_prototype();
                }
                Self::Map(carrier) => {
                    let object = carrier.object_ref();
                    if let Some(prop) = object.own_property(key) {
                        return Some(prop);
                    }
                    current = object.prototype_slot();
                }
                Self::Set(carrier) => {
                    let object = carrier.object_ref();
                    if let Some(prop) = object.own_property(key) {
                        return Some(prop);
                    }
                    current = object.prototype_slot();
                }
                Self::Proxy(mut proxy) => {
                    let target = loop {
                        let Ok(target) = proxy.target_result() else {
                            return None;
                        };
                        match target.into_owned() {
                            crate::ValueOwned::Proxy(inner) => proxy = inner,
                            other => break other,
                        }
                    };
                    match target {
                        crate::ValueOwned::Object(object) => current = Some(Self::Object(object)),
                        crate::ValueOwned::Array(elements) => {
                            if let Some(prop) = crate::array_own_property_descriptor(&elements, key)
                            {
                                return Some(prop);
                            }
                            current = elements.prototype_slot_override().and_then(|slot| slot);
                        }
                        crate::ValueOwned::Function(function) => {
                            current = Some(Self::Function(function));
                        }
                        crate::ValueOwned::Map(map) => current = Some(Self::Map(map)),
                        crate::ValueOwned::Set(set) => current = Some(Self::Set(set)),
                        crate::ValueOwned::String(value) => {
                            return crate::string::string_own_property_descriptor(&value, key);
                        }
                        _ => return None,
                    }
                }
            }
        }
        None
    }

    pub(crate) fn property_js(&self, key: &crate::JsString) -> Option<Property> {
        let mut current = Some(self.clone());
        while let Some(proto) = current {
            match proto {
                Self::Object(object) => {
                    if object.is_typed_array_exotic()
                        && let Some(ascii) = key.as_ascii()
                        && crate::typed_array::canonical_numeric_index(ascii).is_some()
                    {
                        return crate::typed_array::typed_array_own_property_descriptor(
                            &object, ascii,
                        );
                    }
                    if let Some(prop) = object.own_property_js(key) {
                        return Some(prop);
                    }
                    current = object.prototype_slot();
                }
                Self::Array(array) => {
                    if let Some(prop) =
                        crate::array_own_js_property_descriptor(array.array_ref(), key)
                    {
                        return Some(prop);
                    }
                    current = array.effective_prototype_slot();
                }
                Self::Function(function) => {
                    if let Some(prop) = function.own_property_js(key) {
                        return Some(prop);
                    }
                    current = function.effective_internal_prototype();
                }
                Self::Map(carrier) => {
                    let object = carrier.object_ref();
                    if let Some(prop) = object.own_property_js(key) {
                        return Some(prop);
                    }
                    current = object.prototype_slot();
                }
                Self::Set(carrier) => {
                    let object = carrier.object_ref();
                    if let Some(prop) = object.own_property_js(key) {
                        return Some(prop);
                    }
                    current = object.prototype_slot();
                }
                Self::Proxy(mut proxy) => {
                    let target = loop {
                        let Ok(target) = proxy.target_result() else {
                            return None;
                        };
                        match target.into_owned() {
                            crate::ValueOwned::Proxy(inner) => proxy = inner,
                            other => break other,
                        }
                    };
                    match target {
                        crate::ValueOwned::Object(object) => current = Some(Self::Object(object)),
                        crate::ValueOwned::Array(elements) => {
                            if let Some(prop) =
                                crate::array_own_js_property_descriptor(&elements, key)
                            {
                                return Some(prop);
                            }
                            current = elements.prototype_slot_override().and_then(|slot| slot);
                        }
                        crate::ValueOwned::Function(function) => {
                            current = Some(Self::Function(function));
                        }
                        crate::ValueOwned::Map(map) => current = Some(Self::Map(map)),
                        crate::ValueOwned::Set(set) => current = Some(Self::Set(set)),
                        crate::ValueOwned::String(value) => {
                            return key.as_ascii().and_then(|ascii| {
                                crate::string::string_own_property_descriptor(&value, ascii)
                            });
                        }
                        _ => return None,
                    }
                }
            }
        }
        None
    }

    pub(crate) fn symbol_property(&self, symbol: &ObjectRef) -> Option<Property> {
        let mut current = Some(self.clone());
        while let Some(proto) = current {
            match proto {
                Self::Object(object) => {
                    if let Some(prop) = object.own_symbol_property(symbol) {
                        return Some(prop);
                    }
                    current = object.prototype_slot();
                }
                Self::Array(array) => {
                    if let Some(prop) = array.array_ref().own_symbol_property(symbol) {
                        return Some(prop);
                    }
                    current = array.effective_prototype_slot();
                }
                Self::Function(function) => {
                    if let Some(prop) = function.own_symbol_property(symbol) {
                        return Some(prop);
                    }
                    current = function.effective_internal_prototype();
                }
                Self::Map(carrier) => {
                    let object = carrier.object_ref();
                    if let Some(prop) = object.own_symbol_property(symbol) {
                        return Some(prop);
                    }
                    current = object.prototype_slot();
                }
                Self::Set(carrier) => {
                    let object = carrier.object_ref();
                    if let Some(prop) = object.own_symbol_property(symbol) {
                        return Some(prop);
                    }
                    current = object.prototype_slot();
                }
                Self::Proxy(mut proxy) => {
                    let target = loop {
                        let Ok(target) = proxy.target_result() else {
                            return None;
                        };
                        match target.into_owned() {
                            crate::ValueOwned::Proxy(inner) => proxy = inner,
                            other => break other,
                        }
                    };
                    match target {
                        crate::ValueOwned::Object(object) => current = Some(Self::Object(object)),
                        crate::ValueOwned::Array(elements) => {
                            if let Some(prop) = elements.symbol_property(symbol) {
                                return Some(prop);
                            }
                            current = elements.prototype_slot_override().and_then(|slot| slot);
                        }
                        crate::ValueOwned::Function(function) => {
                            current = Some(Self::Function(function));
                        }
                        crate::ValueOwned::Map(map) => current = Some(Self::Map(map)),
                        crate::ValueOwned::Set(set) => current = Some(Self::Set(set)),
                        _ => return None,
                    }
                }
            }
        }
        None
    }

    /// Ordinary cycle checks stop at proxies, without invoking their traps.
    /// Carrier objects use their ordinary payload identity, matching [[Prototype]].
    fn would_cycle(&self, target: &ObjectRef) -> bool {
        self.chain_contains((1, target.address()))
    }

    pub(crate) fn would_cycle_array(&self, target: &ArrayRef) -> bool {
        self.chain_contains((2, target.address()))
    }

    pub(crate) fn would_cycle_function(&self, target: &Function) -> bool {
        self.chain_contains((3, target.address()))
    }

    /// Brent's checkpoint detects even a host-created malformed cycle with
    /// constant storage. Ordinary JS chains are acyclic; proxies terminate
    /// this pure walk without invoking traps.
    fn chain_contains(&self, target: (u8, usize)) -> bool {
        let mut next = Some(self.clone());
        let mut checkpoint = None;
        let mut power = 1usize;
        let mut span = 0usize;
        while let Some(prototype) = next {
            crate::diagnostics::count!(prototype_cycle_visits);
            let identity = match &prototype {
                Self::Map(m) => (1, m.object_ref().address()),
                Self::Set(s) => (1, s.object_ref().address()),
                _ => prototype.identity(),
            };
            if identity == target {
                return true;
            }
            if checkpoint == Some(identity) {
                return false;
            }
            if span == power {
                checkpoint = Some(identity);
                power = power.saturating_mul(2);
                span = 0;
            }
            span += 1;
            next = match prototype {
                Self::Object(o) => o.prototype_slot(),
                Self::Array(a) => a.effective_prototype_slot(),
                Self::Function(f) => f.effective_internal_prototype(),
                Self::Map(m) => m.object_ref().prototype_slot(),
                Self::Set(s) => s.object_ref().prototype_slot(),
                Self::Proxy(_) => None,
            };
        }
        false
    }

    /// The prototype as a JavaScript value, for `getPrototypeOf` and friends.
    pub(crate) fn to_value(&self) -> Value {
        match self {
            Self::Object(object) => Value::object(object.clone()),
            Self::Array(array) => Value::array(array.array()),
            Self::Function(function) => Value::function(function.clone()),
            Self::Proxy(proxy) => Value::proxy(proxy.clone()),
            Self::Map(map) => Value::map(map.clone()),
            Self::Set(set) => Value::set(set.clone()),
        }
    }
}

/// Object storage reference.
#[repr(transparent)]
#[derive(Clone)]
pub struct ObjectRef(HeapRc<ObjectData>);

#[derive(Clone)]
pub(crate) struct ObjectWeakRef(HeapWeak<ObjectData>);

impl fmt::Debug for ObjectWeakRef {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("ObjectWeakRef(..)")
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SymbolBrand {
    None,
    Primitive,
    Boxed,
}

mod flags {
    pub(super) const EXTENSIBLE: u16 = 1;
    pub(super) const RAW_JSON: u16 = 1 << 1;
    pub(super) const ARRAY_PROTOTYPE: u16 = 1 << 2;
    pub(super) const TYPED_ARRAY: u16 = 1 << 3;
    pub(super) const IMMUTABLE_PROTOTYPE: u16 = 1 << 4;
    pub(super) const MODULE_NAMESPACE: u16 = 1 << 5;
    pub(super) const STRING_INDICES: u16 = 1 << 6;
    pub(super) const SYMBOL_MASK: u16 = 3 << 7;
    pub(super) const ERROR_DATA: u16 = 1 << 9;
    /// Set on `globalThis` only for the duration of a promoted-globals fast
    /// dispatch segment. Forces any inline property IC or object fast-native
    /// observing an aliased `globalThis` reference to miss and exit the
    /// segment so promoted register slots are flushed before observation.
    pub(super) const GLOBAL_PROMOTED: u16 = 1 << 10;
    /// Set permanently on any `ObjectRef` installed as a realm's global object
    /// (`RealmState::new`). Allows inline property write paths and write ICs
    /// to decline global objects in one flag check without chasing `Realm`.
    pub(super) const GLOBAL_OBJECT: u16 = 1 << 11;
    /// Set on `globalThis` while the realm still has unrealized Tier-B lazy
    /// built-in globals. Cleared automatically once all families are realized
    /// or on global teardown.
    pub(super) const LAZY_BUILTINS: u16 = 1 << 12;
    /// Set once this object has been registered in `GcWeakLists::objects`.
    /// Pure primitive leaf objects defer registration until a cycle-capable
    /// property, accessor, custom prototype mutation, or GC-edge internal slot
    /// is attached, skipping `WeakBucket` churn and slab pinning.
    pub(super) const GC_REGISTERED: u16 = 1 << 13;
    pub(super) const ORPHAN_SWEEP: u16 = 1 << 15;
}

/// Returns `true` iff `value` can participate in an ownership cycle
/// (`Object`, `Array`, `Function`, `Map`, `Set`, `Proxy`).
#[inline(always)]
pub(super) fn is_cycle_capable_value(value: &Value) -> bool {
    value.is_heap_value() && !value.is_string() && !value.is_bigint()
}

/// Returns `true` iff `property` carries an accessor pair or a cycle-capable
/// data value.
#[inline(always)]
pub(super) fn is_cycle_capable_property(property: &Property) -> bool {
    property.is_accessor() || is_cycle_capable_value(&property.value)
}

/// Scans slots `start..end` of a `NamedStore` to determine whether any slot
/// holds a cycle-capable value or accessor pair.
#[cold]
#[inline(never)]
pub(super) fn store_range_has_cycle_edge(store: &NamedStore, start: usize, end: usize) -> bool {
    for slot in start..end {
        let Some(v) = store.slot_value(slot) else {
            return true;
        };
        if is_cycle_capable_value(v) {
            return true;
        }
        if v.is_undefined() && store.accessor_at(slot).is_some() {
            return true;
        }
    }
    false
}

/// Scans a `NamedStore`'s own slots to determine whether any slot holds a
/// cycle-capable value or accessor pair.
#[inline]
pub(super) fn store_has_cycle_edge(store: &NamedStore) -> bool {
    store_range_has_cycle_edge(store, 0, store.len())
}

pub(crate) struct ObjectData {
    properties: RefCell<NamedStore>,
    /// Count of own string keys that parse as array indices. Maintained as keys
    /// are added and removed so `has_own_index_property` is an O(1) check; this
    /// keeps the `array[i] = x` fast path from scanning a prototype's keys on
    /// every write.
    index_property_count: Cell<u32>,
    flags: Cell<u16>,
    cold: OnceCell<ColdPayload>,
}

#[cfg(all(target_pointer_width = "64", not(feature = "portable-value")))]
const _: () = assert!(std::mem::size_of::<ObjectData>() <= 88);
#[cfg(all(target_pointer_width = "64", feature = "portable-value"))]
const _: () = assert!(std::mem::size_of::<ObjectData>() == 96);

#[derive(Default)]
struct ObjectColdData {
    to_string_tag: RefCell<Option<String>>,
    module_namespace_bindings: RefCell<Option<ModuleNamespaceBindings>>,
    /// Generator [[GeneratorState]] for generator objects; `None` for ordinary
    /// objects. Lazily allocated so non-generator objects pay only one `Rc`.
    generator_state: RefCell<Option<crate::bytecode::GeneratorState>>,
    /// Async-generator internal state (the [[AsyncGeneratorQueue]] of pending
    /// requests plus the draining flag) for async generator objects; `None` for
    /// every other object.
    async_generator_state: RefCell<Option<crate::async_generator::AsyncGeneratorInternal>>,
    /// Private-name state: per-object storage (fields and brands) and, for class
    /// prototype objects, the private environment their members resolve `#x`
    /// references through. Lazily populated.
    private_state: RefCell<crate::private::PrivateState>,
    /// Opaque byte storage for resizable ordinary ArrayBuffer and
    /// SharedArrayBuffer objects. Fixed-length ordinary ArrayBuffers use
    /// `fixed_backing` below so TypedArray views can read/write bytes directly
    /// without chasing through the buffer's `ObjectData` or taking a `RefCell`
    /// borrow on every element access.
    internal_bytes: RefCell<Option<Vec<u8>>>,
    /// Shared single-allocation `[state_hdr (8 B), data...]` backing for
    /// fixed-length non-resizable ordinary `ArrayBuffer` objects.
    fixed_backing: RefCell<Option<FixedBufferBacking>>,
    /// Stable ArrayBuffer/SharedArrayBuffer brand. NUL-prefixed ordinary
    /// properties are observable and mutable JavaScript state, so they cannot
    /// be authoritative for buffer validation or optimized backing leases.
    array_buffer_kind: Cell<ArrayBufferKind>,
    /// Ordinary ArrayBuffer detach state. SharedArrayBuffer never detaches.
    array_buffer_detached: Cell<bool>,
    /// Resizable/growable maximum. `None` denotes fixed-length storage.
    array_buffer_max_byte_length: Cell<Option<usize>>,
    /// True for immutable ArrayBuffer backing stores. This is a real internal
    /// slot rather than a NUL-prefixed ordinary property, so JavaScript cannot
    /// delete or overwrite the state that guards indexed writes and leases.
    array_buffer_immutable: Cell<bool>,
    /// TypedArray internal slots. Keeping these out of string-keyed property
    /// storage avoids repeated hashing on every indexed access and prevents
    /// guessed property names from mutating spec-internal view metadata.
    typed_array_slots: OnceCell<crate::typed_array::TypedArraySlots>,
    /// Built-in internal slots when general cold metadata was already allocated
    /// before branding (e.g. `to_string_tag` or private fields).
    builtin_slot: RefCell<Option<internal_slots::BuiltinSlot>>,
    /// Cross-thread backing for a `SharedArrayBuffer` under the Test262
    /// `$262.agent` harness. When present, the buffer's bytes live in this
    /// `Arc`-shared store (so a worker agent on another OS thread observes the
    /// same memory) instead of `internal_bytes`. Gated so the default build's
    /// object layout is unchanged.
    #[cfg(feature = "agents")]
    shared_backing: RefCell<Option<crate::array_buffer::SharedBackingRef>>,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum ArrayBufferKind {
    #[default]
    None,
    Ordinary,
    Shared,
}

impl ObjectData {
    fn flag(&self, mask: u16) -> bool {
        self.flags.get() & mask != 0
    }
    fn set_flag(&self, mask: u16, value: bool) {
        self.flags.set(if value {
            self.flags.get() | mask
        } else {
            self.flags.get() & !mask
        });
    }
    fn symbol_brand(&self) -> SymbolBrand {
        match (self.flags.get() & flags::SYMBOL_MASK) >> 7 {
            1 => SymbolBrand::Primitive,
            2 => SymbolBrand::Boxed,
            _ => SymbolBrand::None,
        }
    }
    fn set_symbol_brand(&self, brand: SymbolBrand) {
        self.flags
            .set((self.flags.get() & !flags::SYMBOL_MASK) | ((brand as u16) << 7));
    }
}

impl fmt::Debug for ObjectRef {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let symbol_property_count = self.own_property_symbols().len();
        let to_string_tag = self
            .0
            .cold_if_present()
            .and_then(|cold| cold.to_string_tag.borrow().clone());
        formatter
            .debug_struct("ObjectRef")
            .field("properties", &self.properties().borrow().len())
            .field("symbol_count", &symbol_property_count)
            .field("has_prototype", &self.prototype_slot().is_some())
            .field("to_string_tag", &to_string_tag)
            .field("raw_json", &self.0.flag(flags::RAW_JSON))
            .field(
                "array_prototype_exotic",
                &self.0.flag(flags::ARRAY_PROTOTYPE),
            )
            .field(
                "immutable_prototype_exotic",
                &self.0.flag(flags::IMMUTABLE_PROTOTYPE),
            )
            .finish()
    }
}

impl ObjectRef {
    #[inline(always)]
    pub(super) fn maybe_register_gc_value_in(
        &self,
        value: &Value,
        domain: &crate::property::atom::AtomDomain,
    ) {
        if value.is_heap_value() && !self.0.flag(flags::GC_REGISTERED) {
            self.maybe_register_gc_heap_cold_in(value, domain);
        }
    }

    #[cold]
    #[inline(never)]
    pub(super) fn maybe_register_gc_heap_cold_in(
        &self,
        value: &Value,
        domain: &crate::property::atom::AtomDomain,
    ) {
        if is_cycle_capable_value(value) {
            self.register_gc_cold_in(domain);
        }
    }

    #[cold]
    #[inline(never)]
    pub(super) fn maybe_register_gc_slot_cold(&self, slot: usize) {
        if self.0.flag(flags::GC_REGISTERED) {
            return;
        }
        let store = self.0.properties.borrow();
        if store.slot_value(slot).is_some_and(is_cycle_capable_value) {
            self.register_gc_cold_in(store.domain());
        }
    }

    #[cold]
    #[inline(never)]
    pub(super) fn maybe_register_gc_value_cold(&self, value: &Value) {
        if is_cycle_capable_value(value) {
            self.register_gc_cold();
        }
    }

    #[inline(always)]
    pub(super) fn ensure_gc_registered(&self) {
        if !self.0.flag(flags::GC_REGISTERED) {
            self.register_gc_cold();
        }
    }

    #[cold]
    #[inline(never)]
    pub(super) fn register_gc_cold(&self) {
        if !self.0.flag(flags::GC_REGISTERED) {
            self.0.set_flag(flags::GC_REGISTERED, true);
            self.0
                .properties
                .borrow()
                .domain()
                .gc()
                .register_object_lazy(self);
        }
    }

    #[cold]
    #[inline(never)]
    pub(super) fn register_gc_cold_in(&self, domain: &crate::property::atom::AtomDomain) {
        if !self.0.flag(flags::GC_REGISTERED) {
            self.0.set_flag(flags::GC_REGISTERED, true);
            domain.gc().register_object_lazy(self);
        }
    }

    #[cold]
    #[inline(never)]
    pub(super) fn maybe_register_gc_after_mut(&self, store: &NamedStore, before_len: usize) {
        let after_len = store.len();
        if after_len == before_len + 1
            && let Some(v) = store.slot_value(before_len)
        {
            if is_cycle_capable_value(v)
                || (v.is_undefined() && store.accessor_at(before_len).is_some())
            {
                self.0.set_flag(flags::GC_REGISTERED, true);
                store.domain().gc().register_object_lazy(self);
            }
            return;
        }
        if store_range_has_cycle_edge(store, 0, after_len) {
            self.0.set_flag(flags::GC_REGISTERED, true);
            store.domain().gc().register_object_lazy(self);
        }
    }

    #[cfg(test)]
    pub(crate) fn is_gc_registered(&self) -> bool {
        self.0.flag(flags::GC_REGISTERED)
    }

    fn from_named(
        mut properties: NamedStore,
        prototype: Option<Prototype>,
        index_property_count: usize,
        register_gc: bool,
    ) -> Self {
        Self::realize_lazy_prototype(prototype.as_ref());
        properties.set_prototype(prototype);
        Self::from_ready_named(properties, index_property_count, register_gc)
    }
    /// The store already owns its final explicit prototype.
    fn from_ready_named(
        properties: NamedStore,
        index_property_count: usize,
        register_gc: bool,
    ) -> Self {
        if !register_gc {
            properties.domain().gc().bump_untracked_object_debt();
        }
        let object = Self(HeapRc::new(ObjectData {
            properties: RefCell::new(properties),
            index_property_count: Cell::new(
                u32::try_from(index_property_count).expect("index count bounded by key namespace"),
            ),
            flags: Cell::new(if register_gc {
                flags::EXTENSIBLE | flags::GC_REGISTERED
            } else {
                flags::EXTENSIBLE
            }),
            cold: OnceCell::new(),
        }));
        if register_gc {
            object
                .0
                .properties
                .borrow()
                .domain()
                .gc()
                .register_object(&object);
        }
        object
    }

    /// Materialized named storage. Virtual String indices stay in the exotic hook.
    #[inline(always)]
    fn properties(&self) -> &RefCell<NamedStore> {
        &self.0.properties
    }

    #[cold]
    #[inline(never)]
    fn virtual_index_property(&self, key: &str) -> Option<Property> {
        if !self.0.flag(flags::STRING_INDICES) {
            return None;
        }
        let text = self.string_data()?;
        let value = crate::string::string_property(&text, key)?;
        Some(Property::data(value, true, false, false))
    }

    #[cold]
    #[inline(never)]
    fn virtual_index_property_js(&self, key: &crate::JsString) -> Option<Property> {
        if !self.0.flag(flags::STRING_INDICES) {
            return None;
        }
        let crate::value::StringUnits::Latin1(bytes) = key.units() else {
            return None;
        };
        if !bytes.first().is_some_and(u8::is_ascii_digit) {
            return None;
        }
        key.as_ascii()
            .and_then(|ascii| self.virtual_index_property(ascii))
    }

    /// Enables the String virtual-index exotic hook without creating named keys.
    pub(crate) fn defer_string_indices(&self) {
        self.0.set_flag(flags::STRING_INDICES, true);
        self.refresh_named_flavor();
    }

    pub(crate) fn new(
        properties: HashMap<String, Value>,
        domain: &crate::property::atom::AtomDomain,
    ) -> Self {
        Self::with_prototype(properties, None, domain)
    }

    pub(crate) fn with_prototype(
        properties: HashMap<String, Value>,
        prototype: Option<ObjectRef>,
        domain: &crate::property::atom::AtomDomain,
    ) -> Self {
        Self::with_prototype_slot(properties, prototype.map(Prototype::Object), domain)
    }

    pub(crate) fn with_prototype_slot(
        properties: HashMap<String, Value>,
        prototype: Option<Prototype>,
        domain: &crate::property::atom::AtomDomain,
    ) -> Self {
        assert!(
            properties.is_empty(),
            "nonempty host input requires explicit order"
        );
        Self::with_ordered_prototype_slot(Vec::new(), prototype, domain)
    }

    /// Ordered host creation: duplicate keys keep their first insertion position
    /// and last value. A HashMap cannot supply a JavaScript insertion order.
    pub(crate) fn new_ordered(
        properties: Vec<(String, Value)>,
        domain: &crate::property::atom::AtomDomain,
    ) -> Self {
        Self::with_ordered_prototype_slot(properties, None, domain)
    }

    pub(crate) fn with_ordered_prototype(
        properties: Vec<(String, Value)>,
        prototype: Option<ObjectRef>,
        domain: &crate::property::atom::AtomDomain,
    ) -> Self {
        Self::with_ordered_prototype_slot(properties, prototype.map(Prototype::Object), domain)
    }

    fn with_ordered_prototype_slot(
        properties: Vec<(String, Value)>,
        prototype: Option<Prototype>,
        domain: &crate::property::atom::AtomDomain,
    ) -> Self {
        let mut builder =
            OrderedDataPropertyBuilder::with_prototype(properties.len(), domain, prototype.clone());
        for (key, value) in properties {
            builder.insert(Rc::from(key), value);
        }
        builder.finish_slot(prototype)
    }

    /// Builds a plain object literal from statically known string keys without
    /// re-running observable property-key conversion or copying the keys for
    /// every object. Duplicate keys retain their first insertion position and
    /// their last value, matching CreateDataProperty semantics.
    /// Host input with explicit order validates the complete key permutation
    /// before allocating any keys. Key creation itself is infallible.
    #[cfg(test)]
    pub(crate) fn with_property_order(
        mut properties: HashMap<String, Value>,
        order: Vec<String>,
        prototype: Option<Prototype>,
        domain: &crate::property::atom::AtomDomain,
    ) -> Result<Self, RuntimeError> {
        let unique: std::collections::HashSet<_> = order.iter().collect();
        if order.len() != properties.len()
            || unique.len() != order.len()
            || order.iter().any(|key| !properties.contains_key(key))
        {
            return Err(RuntimeError {
                thrown: None,
                message: "invalid host property order".to_owned(),
            });
        }
        let mut builder =
            OrderedDataPropertyBuilder::with_prototype(order.len(), domain, prototype.clone());
        for key in order {
            let value = properties.remove(&key).expect("validated host order");
            builder.insert(Rc::from(key), value);
        }
        Ok(builder.finish_slot(prototype))
    }

    #[cfg(test)]
    pub(crate) fn test_set_layout_epoch(&self, epoch: u64) {
        self.0.properties.borrow_mut().test_set_epoch(epoch);
    }

    pub(crate) fn with_literal_properties(
        shape: Rc<ObjectLiteralShape>,
        mut values: Vec<Value>,
        prototype: Option<ObjectRef>,
        domain: &crate::property::atom::AtomDomain,
    ) -> Self {
        assert_eq!(shape.input_len(), values.len());
        // Input slots never point ahead: each unique key gets its slot on
        // first encounter. Compact duplicates in the producer's vector.
        // Equal input/unique cardinalities prove that the first-occurrence
        // slot map is the identity. Most literals need no remapping at all.
        if shape.input_len() != shape.unique_len() {
            for (input, slot) in shape.input_slots.iter().copied().enumerate() {
                if input != slot {
                    let value = std::mem::replace(&mut values[input], Value::undefined());
                    values[slot] = value;
                }
            }
            values.truncate(shape.unique_len());
        }
        let register_gc = values.iter().any(is_cycle_capable_value);
        let prototype = prototype.map(Prototype::Object);
        let store = NamedStore::from_data_layout(
            shape.linked_layout(domain, prototype.as_ref()),
            values,
            prototype,
        );
        Self::from_ready_named(store, shape.index_property_count, register_gc)
    }

    pub(crate) fn with_literal_pair(
        shape: Rc<ObjectLiteralShape>,
        values: [Value; 2],
        prototype: Option<ObjectRef>,
        domain: &crate::property::atom::AtomDomain,
    ) -> Self {
        if shape.input_len() != 2 || shape.unique_len() != 2 {
            return Self::with_literal_properties(shape, Vec::from(values), prototype, domain);
        }
        let register_gc = is_cycle_capable_value(&values[0]) || is_cycle_capable_value(&values[1]);
        let prototype = prototype.map(Prototype::Object);
        let store = NamedStore::from_data_pair(
            shape.linked_layout(domain, prototype.as_ref()),
            values,
            prototype,
        );
        Self::from_ready_named(store, shape.index_property_count, register_gc)
    }

    /// The generator [[GeneratorState]] cell for this object. Non-generator
    /// objects hold `None`; generator objects store their resumable state here.
    #[inline(always)]
    pub(crate) fn generator_state(&self) -> &RefCell<Option<crate::bytecode::GeneratorState>> {
        self.ensure_gc_registered();
        &self.0.cold().generator_state
    }

    /// Returns the generator [[GeneratorState]] cell without lazily allocating
    /// cold storage for non-generator objects.
    #[inline(always)]
    pub(crate) fn try_generator_state(
        &self,
    ) -> Option<&RefCell<Option<crate::bytecode::GeneratorState>>> {
        self.0.cold_if_present().map(|cold| &cold.generator_state)
    }

    /// The async-generator internal-state cell for this object. Ordinary objects
    /// (and plain generators) hold `None`; async generator objects store their
    /// request queue and draining flag here.
    pub(crate) fn async_generator_state(
        &self,
    ) -> &RefCell<Option<crate::async_generator::AsyncGeneratorInternal>> {
        self.ensure_gc_registered();
        &self.0.cold().async_generator_state
    }

    /// Returns the object's private-name storage, creating it on first use.
    pub(crate) fn private_storage(&self) -> PrivateStorage {
        self.ensure_gc_registered();
        self.0
            .cold()
            .private_state
            .borrow_mut()
            .storage
            .get_or_insert_with(PrivateStorage::new)
            .clone()
    }

    /// Sets the private environment carried by a class prototype object.
    pub(crate) fn set_private_environment(&self, environment: PrivateEnvironment) {
        self.ensure_gc_registered();
        self.0.cold().private_state.borrow_mut().environment = Some(environment);
    }

    /// Returns the private environment carried by this object, if any.
    pub(crate) fn private_environment(&self) -> Option<PrivateEnvironment> {
        self.0
            .cold_if_present()
            .and_then(|cold| cold.private_state.borrow().environment.clone())
    }

    fn refresh_named_flavor(&self) {
        let flavor = if self.is_module_namespace_exotic()
            || self.is_symbol_primitive()
            || self.is_global_promoted()
        {
            9
        } else if self.is_typed_array_exotic() {
            1
        } else if self.is_array_prototype_exotic() {
            2
        } else if self.0.flag(flags::STRING_INDICES) {
            3
        } else {
            0
        };
        self.0.properties.borrow_mut().set_flavor(flavor);
    }
    pub(crate) fn domain(&self) -> crate::property::atom::AtomDomain {
        self.0.properties.borrow().domain().clone()
    }

    #[inline(always)]
    #[allow(dead_code)]
    pub(crate) fn into_heap_rc(self) -> HeapRc<ObjectData> {
        self.0
    }

    #[inline(always)]
    #[allow(dead_code)]
    pub(crate) fn from_heap_rc(inner: HeapRc<ObjectData>) -> Self {
        Self(inner)
    }

    pub(crate) fn ptr_eq(&self, other: &Self) -> bool {
        HeapRc::ptr_eq(&self.0, &other.0)
    }

    /// Identity of the shared storage, for hashing this reference as a key.
    pub(crate) fn address(&self) -> usize {
        HeapRc::as_ptr(&self.0) as usize
    }

    pub(crate) fn downgrade(&self) -> ObjectWeakRef {
        ObjectWeakRef(HeapRc::downgrade(&self.0))
    }

    pub(crate) fn layout_revision(&self) -> super::layout::LayoutVersion {
        self.0.properties.borrow().version()
    }

    pub(crate) fn mark_raw_json(&self) {
        self.0.set_flag(flags::RAW_JSON, true);
    }

    pub(crate) fn is_raw_json(&self) -> bool {
        self.0.flag(flags::RAW_JSON)
    }

    pub(crate) fn mark_error_object(&self) {
        self.0.set_flag(flags::ERROR_DATA, true);
    }

    pub(crate) fn is_error_object(&self) -> bool {
        self.0.flag(flags::ERROR_DATA)
    }

    pub(crate) fn mark_array_prototype_exotic(&self) {
        self.0.set_flag(flags::ARRAY_PROTOTYPE, true);
        self.refresh_named_flavor();
    }

    pub(crate) fn is_array_prototype_exotic(&self) -> bool {
        self.0.flag(flags::ARRAY_PROTOTYPE)
    }

    pub(crate) fn mark_symbol_primitive(&self) {
        self.0.set_symbol_brand(SymbolBrand::Primitive);
        self.refresh_named_flavor();
    }

    pub(crate) fn mark_symbol_boxed(&self) {
        self.0.set_symbol_brand(SymbolBrand::Boxed);
        self.refresh_named_flavor();
    }

    pub(crate) fn is_symbol_object(&self) -> bool {
        self.0.symbol_brand() != SymbolBrand::None
    }

    pub(crate) fn is_symbol_primitive(&self) -> bool {
        self.0.symbol_brand() == SymbolBrand::Primitive
    }

    pub(crate) fn mark_immutable_prototype_exotic(&self) {
        self.0.set_flag(flags::IMMUTABLE_PROTOTYPE, true);
    }

    pub(crate) fn mark_module_namespace_exotic(&self) {
        self.0.set_flag(flags::MODULE_NAMESPACE, true);
        self.refresh_named_flavor();
    }

    pub(crate) fn is_module_namespace_exotic(&self) -> bool {
        self.0.flag(flags::MODULE_NAMESPACE)
    }

    /// True when the object has virtual own string keys not materialized in
    /// `NamedStore` (`String` wrapper indices or pending Tier-B lazy built-in
    /// globals). Sole caller (`vm_props::is_fast_enumerable_ordinary`) uses
    /// this to decline direct `NamedStore` enumeration so `for..in` observes
    /// full shadowing.
    #[inline(always)]
    pub(crate) fn has_string_indices(&self) -> bool {
        self.0.flag(flags::STRING_INDICES | flags::LAZY_BUILTINS)
    }

    #[inline]
    pub(crate) fn has_any_enumerable_string_key(&self) -> bool {
        if self.0.flag(flags::STRING_INDICES)
            && self.string_data().is_some_and(|text| text.len_units() > 0)
        {
            return true;
        }
        self.0.properties.borrow().has_any_enumerable_string_key()
    }

    /// The enumerable flag of an own string-keyed property of an ordinary
    /// object, or `None` when the property is absent. Exotic own-property
    /// behaviour (a module namespace, a typed array) is not answered here;
    /// callers check for it first.
    #[inline]
    pub(crate) fn own_property_enumerable_js(&self, key: &crate::JsString) -> Option<bool> {
        if self.0.flag(flags::STRING_INDICES) && self.check_special_enumerable_js(key) {
            return Some(true);
        }
        let res = self.0.properties.borrow().is_enumerable_js_string(key);
        if res.is_none() && self.0.flag(flags::LAZY_BUILTINS) {
            return self.own_property_enumerable_js_lazy_miss(key);
        }
        res
    }

    #[cold]
    #[inline(never)]
    fn own_property_enumerable_js_lazy_miss(&self, key: &crate::JsString) -> Option<bool> {
        if self.ensure_lazy_builtin_js_key_fast(key) {
            self.0.properties.borrow().is_enumerable_js_string(key)
        } else {
            None
        }
    }

    #[cold]
    #[inline(never)]
    fn check_special_enumerable_js(&self, key: &crate::JsString) -> bool {
        self.virtual_index_property_js(key).is_some()
    }

    pub(crate) fn set_module_namespace_bindings(&self, bindings: ModuleNamespaceBindings) {
        self.ensure_gc_registered();
        *self.0.cold().module_namespace_bindings.borrow_mut() = Some(bindings);
    }

    pub(crate) fn get(&self, key: &str) -> Option<Value> {
        self.property(key).map(|p| p.value)
    }

    #[cfg(test)]
    pub(crate) fn get_js(&self, key: &crate::JsString) -> Option<Value> {
        self.property_js(key).map(|p| p.value)
    }

    pub(crate) fn property(&self, key: &str) -> Option<Property> {
        if self.is_typed_array_exotic()
            && crate::typed_array::canonical_numeric_index(key).is_some()
        {
            return crate::typed_array::typed_array_own_property_descriptor(self, key);
        }
        self.own_property(key)
            .or_else(|| self.prototype_slot().as_ref().and_then(|p| p.property(key)))
    }

    pub(crate) fn property_js(&self, key: &crate::JsString) -> Option<Property> {
        if self.is_typed_array_exotic()
            && let Some(ascii) = key.as_ascii()
            && crate::typed_array::canonical_numeric_index(ascii).is_some()
        {
            return crate::typed_array::typed_array_own_property_descriptor(self, ascii);
        }
        self.own_property_js(key).or_else(|| {
            self.prototype_slot()
                .as_ref()
                .and_then(|p| p.property_js(key))
        })
    }

    /// Whether any own property key parses as an array index. Used to gate the
    /// dense `array[i] = x` fast path: a default prototype with no own indexed
    /// property cannot intercept an index store with an inherited accessor or a
    /// non-writable data property.
    pub(crate) fn has_own_index_property(&self) -> bool {
        self.0.index_property_count.get() > 0
            || self.is_typed_array_exotic()
            || (self.0.flag(flags::STRING_INDICES)
                && self.string_data().is_some_and(|s| !s.is_empty()))
    }

    /// Whether creating a new indexed property on an object with this
    /// prototype could be intercepted anywhere up the chain.
    ///
    /// `CreateDataProperty` on a receiver that has no own property at the key
    /// still walks the prototype chain looking for a setter or a non-writable
    /// data property, so a fast path that writes an element directly may only
    /// run when the whole chain is ordinary and indexless. An exotic link — a
    /// proxy, a callable, or a live array prototype — declines.
    pub(crate) fn chain_intercepts_index_write(&self) -> bool {
        let mut current = self.clone();
        for _ in 0..16 {
            if current.has_own_index_property() || current.is_module_namespace_exotic() {
                return true;
            }
            match current.prototype_slot() {
                None => return false,
                Some(Prototype::Object(next)) => current = next,
                Some(_) => return true,
            }
        }
        true
    }

    pub(crate) fn symbol_property(&self, symbol: &ObjectRef) -> Option<Property> {
        self.own_symbol_property(symbol).or_else(|| {
            self.prototype_slot()
                .as_ref()
                .and_then(|proto| proto.symbol_property(symbol))
        })
    }

    /// The raw [[Prototype]] slot, distinguishing object and function
    /// prototypes.
    pub(crate) fn prototype_slot(&self) -> Option<Prototype> {
        self.0.properties.borrow().prototype()
    }

    /// Pure identity check for an ordinary object [[Prototype]] without cloning
    /// `Prototype` (`HeapRc` refcount churn).
    #[inline]
    pub(crate) fn prototype_is_object_ptr(&self, expected: &ObjectRef) -> bool {
        self.0.properties.borrow().prototype_is_object(expected)
    }

    /// True iff this object's [[Prototype]] slot is `null` (`None`), without
    /// cloning `Prototype`.
    #[inline]
    pub(crate) fn prototype_is_none(&self) -> bool {
        self.0.properties.borrow().prototype_ref().is_none()
    }

    /// This object's [[Prototype]] when it is an ordinary object.
    ///
    /// Separate from `prototype_slot` because a property-read cache only ever
    /// wants the ordinary case and should not clone a slot it will discard.
    pub(crate) fn ordinary_prototype(&self) -> Option<ObjectRef> {
        match self.prototype_slot().as_ref() {
            Some(Prototype::Object(prototype)) => Some(prototype.clone()),
            _ => None,
        }
    }

    pub(crate) fn set_prototype_slot(&self, prototype: Option<Prototype>) -> Result<(), ()> {
        if same_prototype_slot(self.prototype_slot().as_ref(), prototype.as_ref()) {
            return Ok(());
        }
        if self.0.flag(flags::IMMUTABLE_PROTOTYPE) {
            return Err(());
        }
        if !self.0.flag(flags::EXTENSIBLE) {
            return Err(());
        }
        if prototype
            .as_ref()
            .is_some_and(|prototype| prototype.would_cycle(self))
        {
            return Err(());
        }
        Self::realize_lazy_prototype(prototype.as_ref());
        let has_prototype = prototype.is_some();
        self.0.properties.borrow_mut().set_prototype(prototype);
        if has_prototype {
            self.ensure_gc_registered();
        }
        Ok(())
    }

    pub(crate) fn module_namespace_export_property(
        &self,
        key: &crate::JsString,
    ) -> Result<Option<Property>, RuntimeError> {
        if !self.0.flag(flags::MODULE_NAMESPACE) {
            return Ok(None);
        }
        let mut property = match self.properties().borrow().get_js_string(key) {
            Some(property) => property,
            None => return Ok(None),
        };
        if let Some(cold) = self.0.cold_if_present()
            && let Some(bindings) = cold.module_namespace_bindings.borrow().as_ref()
            && let Some(value) = bindings.value_for_export(key)
        {
            property.value = value?;
        }
        Ok(Some(property))
    }

    pub(crate) fn set_prototype(&self, prototype: Option<ObjectRef>) -> Result<(), ()> {
        self.set_prototype_slot(prototype.map(Prototype::Object))
    }

    #[cfg(test)]
    pub(crate) fn own_to_string_tag(&self) -> Option<String> {
        self.0
            .cold_if_present()
            .and_then(|cold| cold.to_string_tag.borrow().clone())
    }

    pub(crate) fn set_to_string_tag(&self, tag: &str) {
        *self.0.cold().to_string_tag.borrow_mut() = Some(tag.to_owned());
    }
}

impl ObjectColdData {
    fn visit_gc_edges(&self, visitor: &mut crate::gc::GcVisitor<'_>) {
        if let Ok(ns) = self.module_namespace_bindings.try_borrow()
            && let Some(ns) = ns.as_ref()
        {
            visitor.visit_dynamic_bindings(&ns.lexical);
            visitor.visit_module_namespace_aliases(&ns.aliases);
        }
        if let Ok(gs) = self.generator_state.try_borrow()
            && let Some(gs) = gs.as_ref()
        {
            gs.visit_gc_edges(visitor);
        }
        if let Ok(ag) = self.async_generator_state.try_borrow()
            && let Some(ag) = ag.as_ref()
        {
            ag.visit_gc_edges(visitor);
        }
        if let Ok(ps) = self.private_state.try_borrow() {
            visitor.visit_private_state(&ps);
        }
        if let Some(ta) = self.typed_array_slots.get() {
            visitor.visit_object(ta.buffer_ref());
        }
        if let Ok(slot) = self.builtin_slot.try_borrow()
            && let Some(slot) = slot.as_ref()
        {
            slot.visit_gc_edges(visitor);
        }
    }

    fn clear_cycle_edges(&self, pending: &mut Vec<Value>) {
        if let Ok(mut ns) = self.module_namespace_bindings.try_borrow_mut()
            && let Some(ns) = ns.take()
        {
            ns.defer_children(pending);
        }
        if let Ok(mut gs) = self.generator_state.try_borrow_mut()
            && let Some(gs) = gs.take()
        {
            gs.defer_children(pending);
        }
        if let Ok(mut ag) = self.async_generator_state.try_borrow_mut()
            && let Some(mut state) = ag.take()
        {
            state.defer_children(pending);
        }
        if let Ok(mut ps) = self.private_state.try_borrow_mut() {
            ps.defer_children(pending);
        }
        if let Ok(mut slot) = self.builtin_slot.try_borrow_mut()
            && let Some(mut s) = slot.take()
        {
            s.clear_cycle_edges(pending);
        }
    }

    fn defer_children(&mut self, pending: &mut Vec<Value>) {
        if let Some(ns) = self.module_namespace_bindings.get_mut().take() {
            ns.defer_children(pending);
        }
        if let Some(gs) = self.generator_state.get_mut().take() {
            gs.defer_children(pending);
        }
        if let Some(mut ag) = self.async_generator_state.get_mut().take() {
            ag.defer_children(pending);
        }
        self.private_state.get_mut().defer_children(pending);
        if let Some(ta) = self.typed_array_slots.take() {
            super::teardown::defer_object_if_last(ta.into_buffer(), pending);
        }
        if let Some(mut slot) = self.builtin_slot.get_mut().take() {
            slot.defer_children(pending);
        }
    }
}

impl ObjectRef {
    pub(crate) fn strong_count(&self) -> usize {
        HeapRc::strong_count(&self.0)
    }

    #[inline(always)]
    pub(crate) fn gc_slot(&self) -> u32 {
        HeapRc::gc_slot(&self.0)
    }

    #[inline(always)]
    pub(crate) fn set_gc_slot(&self, slot: u32) {
        HeapRc::set_gc_slot(&self.0, slot);
    }

    pub(crate) fn arm_orphan_sweep(&self) {
        self.0.set_flag(flags::ORPHAN_SWEEP, true);
    }

    #[inline]
    pub(crate) fn is_in_domain(&self, domain: &crate::property::atom::AtomDomain) -> bool {
        self.0
            .properties
            .try_borrow()
            .map_or(true, |properties| properties.domain().ptr_eq(domain))
    }

    #[cold]
    pub(crate) fn atom_domain(&self) -> Option<crate::property::atom::AtomDomain> {
        self.0
            .properties
            .try_borrow()
            .ok()
            .map(|properties| properties.domain().clone())
    }

    pub(crate) fn visit_gc_edges(&self, visitor: &mut crate::gc::GcVisitor<'_>) {
        if !self.0.flag(flags::GC_REGISTERED) {
            if let Ok(properties) = self.0.properties.try_borrow()
                && let Some(prototype) = properties.prototype_ref()
            {
                visitor.visit_prototype(prototype);
            }
            return;
        }
        if let Ok(properties) = self.0.properties.try_borrow() {
            properties.visit_gc_edges(visitor);
        }
        if let Some(cold) = self.0.cold.get() {
            cold.visit_gc_edges(visitor);
        }
    }

    pub(crate) fn clear_own_properties_preserving_prototype(&self, pending: &mut Vec<Value>) {
        if let Ok(mut properties) = self.0.properties.try_borrow_mut() {
            properties.clear_own_properties_preserving_prototype(pending);
        }
        self.0.index_property_count.set(0);
    }

    pub(crate) fn clear_cycle_edges(&self, pending: &mut Vec<Value>) {
        self.0.set_flag(flags::ORPHAN_SWEEP, false);
        if let Ok(mut properties) = self.0.properties.try_borrow_mut() {
            properties.clear_cycle_edges(pending);
        }
        self.0.index_property_count.set(0);
        if let Some(cold) = self.0.cold.get() {
            cold.clear_cycle_edges(pending);
        }
    }

    #[inline(never)]
    pub(crate) fn define_property_str(&self, key: &str, property: Property) {
        if self.0.flag(flags::LAZY_BUILTINS) {
            self.ensure_lazy_if_absent(key);
        }
        let needs_gc = !self.0.flag(flags::GC_REGISTERED) && is_cycle_capable_property(&property);
        let domain = self.domain();
        let lease = domain.find(key).unwrap_or_else(|| domain.intern(key));
        let mut store = self.0.properties.borrow_mut();
        let lookup = store.lookup(&lease).expect("own domain");
        let added = lookup.descriptor().is_none();
        lookup.define(property);
        drop(store);
        if added && lease.array_index().is_some() {
            self.0
                .index_property_count
                .set(self.0.index_property_count.get() + 1);
        }
        if needs_gc {
            self.register_gc_cold_in(&domain);
        }
    }

    pub(crate) fn define_non_enumerable_str(&self, key: &str, value: Value) {
        self.define_property_str(key, Property::non_enumerable(value));
    }

    /// Installs a batch of built-in properties in one shared `Layout` build,
    /// avoiding intermediate transition shapes and incremental `IdIndex`
    /// rebuilds during realm bootstrap.
    pub(crate) fn define_builtin_properties(&self, entries: Vec<(&str, Property)>) {
        if entries.is_empty() {
            return;
        }
        let needs_gc = !self.0.flag(flags::GC_REGISTERED)
            && entries
                .iter()
                .any(|(_, prop)| is_cycle_capable_property(prop));
        let domain = self.domain();
        let leased: Vec<_> = entries
            .into_iter()
            .map(|(key, prop)| {
                let lease = domain.find(key).unwrap_or_else(|| domain.intern(key));
                (lease, prop)
            })
            .collect();
        let added_indices = self
            .0
            .properties
            .borrow_mut()
            .define_batch_properties(leased);
        if added_indices > 0 {
            let delta = u32::try_from(added_indices).expect("index property count overflow");
            self.0
                .index_property_count
                .set(self.0.index_property_count.get() + delta);
        }
        if needs_gc {
            self.register_gc_cold_in(&domain);
        }
    }
}

impl ObjectWeakRef {
    pub(crate) fn address(&self) -> usize {
        self.0.as_ptr() as usize
    }

    pub(crate) fn upgrade(&self) -> Option<ObjectRef> {
        self.0.upgrade().map(ObjectRef)
    }

    #[inline]
    pub(crate) fn strong_count(&self) -> usize {
        self.0.strong_count()
    }

    #[inline]
    pub(crate) fn is_alive(&self) -> bool {
        self.0.strong_count() > 0
    }

    #[inline]
    pub(crate) fn ptr_eq(&self, other: &Self) -> bool {
        HeapWeak::ptr_eq(&self.0, &other.0)
    }

    #[inline(always)]
    pub(crate) fn gc_slot(&self) -> u32 {
        self.0.gc_slot()
    }
}

fn same_prototype_slot(left: Option<&Prototype>, right: Option<&Prototype>) -> bool {
    match (left, right) {
        (None, None) => true,
        (Some(left), Some(right)) => left.ptr_eq(right),
        _ => false,
    }
}

/// Parses an array index in its canonical decimal spelling.
///
/// This is a predicate on the element path -- every string-keyed array access
/// asks it, and `has_index`, the element read, and the element write each ask
/// it again -- and it used to answer by formatting the parsed number back into
/// a fresh `String` to compare against the key. That is a heap allocation per
/// array access.
///
/// The canonical form is exactly what the digits already say: no sign, no
/// leading zero unless the key is `"0"`, and a value below `u32::MAX` (the
/// array length itself is not an index).
fn array_index_property_key(key: &str) -> Option<u32> {
    let bytes = key.as_bytes();
    // `u32::MAX` has ten digits, so anything longer is out of range; a leading
    // zero is a distinct string property rather than an index.
    if bytes.is_empty() || bytes.len() > 10 || (bytes[0] == b'0' && bytes.len() > 1) {
        return None;
    }
    let mut index: u32 = 0;
    for byte in bytes {
        let digit = byte.wrapping_sub(b'0');
        if digit > 9 {
            return None;
        }
        // Ten digits still overflow above `4294967295`, so the accumulation is
        // checked rather than merely bounded by the length.
        index = index.checked_mul(10)?.checked_add(u32::from(digit))?;
    }
    (index < u32::MAX).then_some(index)
}

fn is_array_index_key(key: &str) -> bool {
    array_index_property_key(key).is_some()
}

fn is_js_array_index_key(key: &crate::JsString) -> bool {
    crate::value::array_index_property_key_js(key).is_some()
}

#[cfg(test)]
mod tests;
