//! Ordinary named-property authority: shared immutable shapes or a private
//! dictionary, a single ID index, and keyless owning value slots.
//!
//! Owners retain bounded shape caches outside the atom domain. Layouts retain
//! the domain and only a weak cache owner, avoiding an owner/layout RC cycle.
//! Every structural edit publishes layout and slots under one mutable borrow;
//! data writes preserve identity and epoch; prototype-mode writes invalidate
//! guarded constants until the holder becomes value-unstable. No borrow may cross JS.

use std::cell::{OnceCell, RefCell};
use std::collections::VecDeque;
use std::rc::{Rc, Weak};

use crate::property::atom::{AtomDomain, KeyId, KeyLease, LayoutId};
use crate::{Property, Value};

mod append_recipe;
pub(crate) use append_recipe::{AppendRecipe, FieldPlans};
mod append_batch;
mod cold;
mod edit;
use cold::ColdStorage;
mod host;
mod index;
mod storage;
mod string_wrapper;
pub(crate) use string_wrapper::StringWrapperLayout;
mod tiny;
mod transitions;
use index::{IdIndex, IdProbe};
mod links;
use links::LayoutLinks;
mod lazy;
mod prototype;
mod roots;
mod sequence;
#[cfg(test)]
mod sequence_tests;
mod slots;
pub(crate) use sequence::DataSequence;
mod value_slots;
mod version;
pub(crate) use lazy::NamedStorage;
pub(crate) use prototype::{PrototypeState, WeakPrototype};
use value_slots::ValueSlots;
pub(crate) use version::{LayoutVersion, StructuralDependency};
#[cfg(test)]
mod sharing_tests;
#[cfg(test)]
mod tests;

#[cfg(all(target_pointer_width = "64", not(feature = "portable-value")))]
const _: () = {
    assert!(std::mem::size_of::<Layout>() == 80);
    assert!(std::mem::size_of::<KeyId>() == 4);
    assert!(std::mem::size_of::<KeyLease>() == 8);
    assert!(std::mem::size_of::<ShapeEntry>() == 16);
    assert!(std::mem::size_of::<NamedStore>() == 56);
    assert!(std::mem::size_of::<RefCell<NamedStore>>() == 64);
    assert!(std::mem::size_of::<Value>() == 8);
};

#[cfg(all(target_pointer_width = "64", feature = "portable-value"))]
const _: () = {
    assert!(std::mem::size_of::<Layout>() == 80);
    assert!(std::mem::size_of::<KeyId>() == 4);
    assert!(std::mem::size_of::<KeyLease>() == 8);
    assert!(std::mem::size_of::<ShapeEntry>() == 16);
    assert!(std::mem::size_of::<NamedStore>() == 64);
    assert!(std::mem::size_of::<RefCell<NamedStore>>() == 72);
    assert!(std::mem::size_of::<Value>() == 16);
};

const MAX_CACHED_BYTES: usize = 8 * 1024 * 1024;
pub(crate) const DICTIONARY_WIDTH: usize = 128;
/// Minimum own-property count before high `append_misses` on a layout routes
/// uncached dynamic property additions into private dictionary mode. Keeps
/// shared roots and small dynamically constructed objects on shared shapes.
pub(crate) const DYNAMIC_DICTIONARY_MIN_LEN: usize = 16;
/// Maximum slot index assignable by [`LayoutData::append`], enforced at slot
/// assignment so 29-bit IC slot fields (`MONO_SLOT_MASK`) can never alias
/// high flag bits (`MONO_WRITABLE_BIT`, `MONO_VERIFY_BIT`, `MONO_PROTO_CONST_BIT`).
pub(crate) const MAX_LAYOUT_SLOT: u32 = 0x1fff_ffff;
const _: () = assert!(DICTIONARY_WIDTH <= MAX_LAYOUT_SLOT as usize);
const DICTIONARY_EDITS: u64 = 32;

/// Sorts `(index_or_order, slot_position)` pairs in ascending key order.
/// Shared across layout enumeration and order compaction so `core::slice::sort`
/// is monomorphized once for `(u32, usize)` instead of per closure call site.
#[inline(never)]
pub(super) fn sort_order_positions(items: &mut [(u32, usize)]) {
    items.sort_unstable();
}

/// Descriptor kind and flags live on the layout, never in data slots.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct Attributes(u16);
impl Attributes {
    const ENUMERABLE: u16 = 1;
    const WRITABLE: u16 = 2;
    const CONFIGURABLE: u16 = 4;
    const ACCESSOR: u16 = 8;

    fn of(p: &Property) -> Self {
        Self(
            u16::from(p.enumerable)
                | (u16::from(p.writable) << 1)
                | (u16::from(p.configurable) << 2)
                | (u16::from(p.is_accessor()) << 3),
        )
    }
    fn has(self, flag: u16) -> bool {
        self.0 & flag != 0
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) struct ShapeEntry {
    key: KeyId,
    slot: u32,
    order: u32,
    attrs: Attributes,
    #[cfg_attr(not(debug_assertions), allow(dead_code))]
    reserved: u16,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Transition {
    Append { key: KeyId, attrs: Attributes },
    Reconfigure { position: u32, attrs: Attributes },
    Integrity { frozen: bool },
}

/// The index is the only key lookup authority. Shapes keep insertion-ordered
/// entries; dictionaries retain explicit order numbers when slots move, and
/// edit privately without transitions.
pub(crate) struct Layout {
    budget: storage::Budget,
    domain: AtomDomain,
    id: LayoutId,
    data: Rc<RefCell<storage::LayoutData>>,
    links: OnceCell<Box<LayoutLinks>>,
    len: usize,
    dictionary: bool,
    epoch: std::cell::Cell<u64>,
    deferred_seed: bool,
    transient: bool,
    edits: u8,
    prototype: Option<WeakPrototype>,
    flavor: u16,
    capacity_hint: std::cell::Cell<u8>,
    append_misses: std::cell::Cell<u8>,
}

type FnDefaultKey = (u8, usize, u16, bool);

pub(crate) struct OwnerState {
    root: Rc<Layout>,
    roots: RefCell<crate::value::name_hash::NameMap<(u8, usize, u16), Weak<Layout>>>,
    fn_defaults: RefCell<crate::value::name_hash::NameMap<FnDefaultKey, Weak<Layout>>>,
    roots_until_sweep: std::cell::Cell<usize>,
    seeds: RefCell<crate::value::name_hash::NameMap<u16, Rc<Layout>>>,
    tiny_data:
        RefCell<crate::value::name_hash::NameMap<[u64; 2], Weak<RefCell<storage::LayoutData>>>>,
    retained: RefCell<transitions::Retention>,
}

#[cfg(feature = "perf-counters")]
impl Drop for OwnerState {
    fn drop(&mut self) {
        let released = 1 + self.retained.get_mut().nodes.len() as u64;
        crate::diagnostics::update(|counters| {
            // A diagnostic reset may occur while owners are live.
            counters.property_cached_shape_nodes = counters
                .property_cached_shape_nodes
                .saturating_sub(released);
        });
    }
}

/// Runtime/realm-owned roots. Cloning shares both the domain and shape cache.
/// A host must supply an owner explicitly, including for null-prototype objects.
#[derive(Clone)]
pub(crate) struct PropertyOwner(Rc<OwnerState>);
impl PropertyOwner {
    pub(crate) fn new(domain: AtomDomain) -> Self {
        if let Some(owner) = domain.shape_owner().borrow().upgrade() {
            return Self(owner);
        }
        let attachment = domain.clone();
        let budget = storage::Budget::default();
        budget.add(size_of::<Layout>());
        let root_id = domain.next_layout_id();
        let owner = Rc::new(OwnerState {
            root: Rc::new(Layout {
                budget: budget.clone(),
                domain,
                id: root_id,
                data: Rc::new(RefCell::new(storage::LayoutData::new(budget.clone()))),
                len: 0,
                links: OnceCell::new(),
                dictionary: false,
                epoch: std::cell::Cell::new(0),
                deferred_seed: false,
                transient: false,
                edits: 0,
                prototype: None,
                flavor: 0,
                capacity_hint: std::cell::Cell::new(0),
                append_misses: std::cell::Cell::new(0),
            }),
            roots: RefCell::default(),
            fn_defaults: RefCell::default(),
            roots_until_sweep: std::cell::Cell::new(64),
            seeds: RefCell::default(),
            tiny_data: RefCell::default(),
            retained: RefCell::new(transitions::Retention::default()),
        });
        *attachment.shape_owner().borrow_mut() = Rc::downgrade(&owner);
        crate::diagnostics::count!(property_cached_shape_nodes);
        Self(owner)
    }
    pub(crate) fn domain(&self) -> &AtomDomain {
        &self.0.root.domain
    }
    pub(crate) fn empty_store(&self) -> NamedStore {
        NamedStore {
            layout: self.0.root.clone(),
            values: ValueSlots::Empty,
            cold: ColdStorage::default(),
            prototype: None,
        }
    }
    #[cfg(test)]
    fn retained_nodes(&self) -> usize {
        1 + self.0.retained.borrow().nodes.len()
    }
}

/// Accessor pairs by slot. The key is an engine-assigned index and every
/// accessor read that is not cached as a constant looks one up, so the table
/// uses the engine's internal hasher.
type AccessorSlots = crate::value::name_hash::NameMap<u32, Rc<super::property::AccessorState>>;

pub(crate) struct NamedStore {
    layout: Rc<Layout>,
    values: ValueSlots,
    cold: ColdStorage,
    prototype: Option<crate::Prototype>,
}

/// A lookup borrows the store exclusively. Its miss proof therefore cannot
/// cross another edit or any callback capable of editing this store.
pub(crate) struct Lookup<'a> {
    store: &'a mut NamedStore,
    key: &'a KeyLease,
    position: Option<usize>,
    proof: IdProbe,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct ForeignKey;

impl NamedStore {
    pub(crate) fn domain(&self) -> &AtomDomain {
        &self.layout.domain
    }
    fn position(&self, key: &KeyLease) -> Result<Option<usize>, ForeignKey> {
        if !key.belongs_to(self.domain()) {
            return Err(ForeignKey);
        }
        Ok(self.layout.probe(key.id()).position)
    }
    pub(crate) fn lookup<'a>(&'a mut self, key: &'a KeyLease) -> Result<Lookup<'a>, ForeignKey> {
        if !key.belongs_to(self.domain()) {
            return Err(ForeignKey);
        }
        let proof = self.layout.probe(key.id());
        Ok(Lookup {
            store: self,
            key,
            position: proof.position,
            proof,
        })
    }
    pub(crate) fn get(&self, key: &KeyLease) -> Result<Option<Property>, ForeignKey> {
        Ok(self
            .position(key)?
            .map(|position| self.descriptor(position)))
    }
    pub(crate) fn define(&mut self, key: &KeyLease, property: Property) -> Result<(), ForeignKey> {
        self.lookup(key)?.define(property);
        Ok(())
    }
    pub(crate) fn has_any_array_index(&self) -> bool {
        if self.layout.len == 0 {
            return false;
        }
        let data = self.layout.data.borrow();
        if data.index_count == 0 {
            return false;
        }
        if self.layout.len == data.keys.len() {
            return true;
        }
        data.keys[..self.layout.len]
            .iter()
            .any(|key| key.array_index().is_some())
    }
    pub(crate) fn has_any_enumerable_string_key(&self) -> bool {
        self.layout.has_any_enumerable_string_key()
    }
    pub(crate) fn own_enumerable_string_keys(&self) -> Vec<crate::JsString> {
        if self.layout.len == 0 {
            return Vec::new();
        }
        if !self.layout.dictionary {
            return self.layout.cached_own_enum_keys().to_vec();
        }
        self.layout.compute_own_enumerable_string_keys()
    }
    pub(crate) fn own_enumerable_string_values(&self) -> Vec<Value> {
        if self.layout.len == 0 {
            return Vec::new();
        }
        if !self.layout.dictionary {
            return self
                .layout
                .cached_own_enum_keys()
                .iter()
                .map(|key| Value::string(key.clone()))
                .collect();
        }
        self.layout
            .compute_own_enumerable_string_keys()
            .into_iter()
            .map(Value::string)
            .collect()
    }
    /// Visits this store's own string keys in `[[OwnPropertyKeys]]` order
    /// (ascending array indices, then insertion order) with each key's
    /// `(KeyId, &JsString, enumerable)` without allocating intermediate
    /// `BTreeMap` or `KeyLease` vectors on the common non-index shared path.
    pub(crate) fn for_each_own_string_key_ordered(
        &self,
        mut visit: impl FnMut(KeyId, &crate::JsString, bool),
    ) {
        if self.layout.len == 0 {
            return;
        }
        let data = self.layout.data.borrow();
        let keys = &data.keys[..self.layout.len];
        let entries = &data.entries[..self.layout.len];
        if !self.layout.dictionary && data.index_count == 0 {
            for (key, entry) in keys.iter().zip(entries.iter()) {
                if let Some(text) = key.string() {
                    visit(entry.key, text, entry.attrs.has(Attributes::ENUMERABLE));
                }
            }
            return;
        }
        let mut indices: Vec<(u32, usize)> = Vec::new();
        let mut strings: Vec<(u32, usize)> = Vec::new();
        for (pos, (key, entry)) in keys.iter().zip(entries.iter()).enumerate() {
            if key.symbol().is_some() {
                continue;
            }
            if let Some(index) = key.array_index() {
                indices.push((index, pos));
            } else {
                strings.push((entry.order, pos));
            }
        }
        if indices.len() > 1 {
            sort_order_positions(&mut indices);
        }
        if self.layout.dictionary && strings.len() > 1 {
            sort_order_positions(&mut strings);
        }
        for (_, pos) in indices {
            let entry = entries[pos];
            visit(
                entry.key,
                keys[pos].js_string(),
                entry.attrs.has(Attributes::ENUMERABLE),
            );
        }
        for (_, pos) in strings {
            let entry = entries[pos];
            visit(
                entry.key,
                keys[pos].js_string(),
                entry.attrs.has(Attributes::ENUMERABLE),
            );
        }
    }
    pub(crate) fn key_enumerability(&self) -> Vec<(KeyLease, bool)> {
        let keys = self.layout.keys();
        let fields = self.layout.entries();
        let mut indices: Vec<(u32, usize)> = Vec::new();
        let mut strings: Vec<(u32, usize)> = Vec::new();
        let mut symbols: Vec<(u32, usize)> = Vec::new();
        for (pos, (key, entry)) in keys.iter().zip(fields.iter()).enumerate() {
            if let Some(index) = key.array_index() {
                indices.push((index, pos));
            } else if key.symbol().is_none() {
                strings.push((entry.order, pos));
            } else {
                symbols.push((entry.order, pos));
            }
        }
        if indices.len() > 1 {
            sort_order_positions(&mut indices);
        }
        if self.layout.dictionary {
            if strings.len() > 1 {
                sort_order_positions(&mut strings);
            }
            if symbols.len() > 1 {
                sort_order_positions(&mut symbols);
            }
        }
        let mut out = Vec::with_capacity(keys.len());
        for (_, pos) in indices.into_iter().chain(strings).chain(symbols) {
            out.push((
                keys[pos].clone(),
                fields[pos].attrs.has(Attributes::ENUMERABLE),
            ));
        }
        out
    }
    fn verify_slot(&self, position: usize) {
        #[cfg(debug_assertions)]
        {
            assert_eq!(self.layout.len, self.values.len());
            assert_eq!(self.layout.len, self.layout.keys().len());
            assert!(self.layout.data.borrow().entries.len() >= self.layout.len);
            let entry = self.layout.entry(position);
            assert_eq!(entry.slot as usize, position);
            assert_eq!(entry.key, self.layout.keys()[position].id());
            assert_eq!(self.layout.verify_position(entry.key), Some(position));
            assert_eq!(
                self.cold
                    .as_deref()
                    .is_some_and(|slots| slots.contains_key(&entry.slot)),
                entry.attrs.has(Attributes::ACCESSOR)
            );
            if entry.attrs.has(Attributes::ACCESSOR) {
                assert_eq!(self.values[position], Value::undefined());
            }
        }
        #[cfg(not(debug_assertions))]
        let _ = position;
    }
    pub(crate) fn keys(&self) -> Vec<KeyLease> {
        let keys = self.layout.keys();
        let entries = self.layout.entries();
        let mut indices: Vec<(u32, usize)> = Vec::new();
        let mut strings: Vec<(u32, usize)> = Vec::new();
        let mut symbols: Vec<(u32, usize)> = Vec::new();
        for (pos, (key, entry)) in keys.iter().zip(entries.iter()).enumerate() {
            if let Some(index) = key.array_index() {
                indices.push((index, pos));
            } else if key.symbol().is_some() {
                symbols.push((entry.order, pos));
            } else {
                strings.push((entry.order, pos));
            }
        }
        if indices.len() > 1 {
            sort_order_positions(&mut indices);
        }
        if self.layout.dictionary {
            if strings.len() > 1 {
                sort_order_positions(&mut strings);
            }
            if symbols.len() > 1 {
                sort_order_positions(&mut symbols);
            }
        }
        let mut out = Vec::with_capacity(keys.len());
        for (_, pos) in indices.into_iter().chain(strings).chain(symbols) {
            out.push(keys[pos].clone());
        }
        out
    }
    pub(crate) fn layout(&self) -> &Rc<Layout> {
        self.guard_layout()
    }
    #[inline(always)]
    pub(crate) fn layout_id(&self) -> LayoutId {
        self.layout.id
    }
    /// Checks whether this store's published shared layout matches `expected_id`
    /// within `domain`. Because `LayoutVersion::shared_ordinary_layout_id_in`
    /// excludes deferred seeds, dictionaries, transient layouts, non-ordinary
    /// flavors, and foreign domains, a match implies exact `[[Prototype]]` and
    /// own-property shape.
    #[inline(always)]
    pub(crate) fn matches_shared_layout_id(&self, domain: &AtomDomain, expected_id: u64) -> bool {
        (self.layout.id.get() == expected_id
            || (self.needs_publication()
                && self
                    .cold
                    .guard()
                    .is_some_and(|guard| guard.id.get() == expected_id)))
            && self.domain().ptr_eq(domain)
    }
    #[inline(always)]
    pub(crate) fn is_published(&self) -> bool {
        !self.needs_publication()
    }
    #[inline(always)]
    pub(crate) fn mega_epoch(&self) -> u64 {
        if self.layout.dictionary {
            self.epoch().max(1)
        } else {
            0
        }
    }
    #[cfg(test)]
    pub(crate) fn test_set_epoch(&mut self, epoch: u64) {
        self.set_epoch(epoch);
    }
    pub(super) fn epoch(&self) -> u64 {
        self.layout.epoch.get()
    }
    pub(super) fn set_epoch(&self, epoch: u64) {
        debug_assert!(self.layout.dictionary || epoch == 0);
        if self.layout.dictionary {
            self.layout.epoch.set(epoch);
        }
    }
    #[inline(always)]
    pub(crate) fn is_dictionary(&self) -> bool {
        self.layout.dictionary
    }
    pub(crate) fn len(&self) -> usize {
        self.layout.len
    }

    /// Structural verification has no callbacks and never repeats key coercion.
    fn verify(&self) {
        #[cfg(debug_assertions)]
        {
            let layout = &self.layout;
            assert_eq!(layout.len, layout.keys().len());
            assert!(layout.data.borrow().entries.len() >= layout.len);
            assert_eq!(
                layout.data.borrow().index_count as usize,
                layout
                    .data
                    .borrow()
                    .keys
                    .iter()
                    .filter(|key| key.array_index().is_some())
                    .count()
            );
            assert_eq!(layout.len, self.values.len());
            let mut accessor_count = 0;
            let mut orders = std::collections::HashSet::new();
            for (position, (entry, key)) in layout
                .entries()
                .iter()
                .zip(layout.keys().iter())
                .enumerate()
            {
                assert_eq!(entry.key, key.id());
                assert!(key.belongs_to(&layout.domain));
                assert_eq!(entry.slot as usize, position);
                assert!(entry.order < layout.next_order());
                assert!(orders.insert(entry.order));
                assert_eq!(entry.reserved, 0);
                assert_eq!(layout.verify_position(entry.key), Some(position));
                let accessor = entry.attrs.has(Attributes::ACCESSOR);
                assert_eq!(
                    self.cold
                        .as_deref()
                        .is_some_and(|slots| slots.contains_key(&entry.slot)),
                    accessor
                );
                if accessor {
                    accessor_count += 1;
                    assert_eq!(self.values[position], Value::undefined());
                }
                assert_eq!(Attributes::of(&self.descriptor(position)), entry.attrs);
            }
            assert_eq!(
                self.cold.as_deref().map_or(0, |slots| slots.len()),
                accessor_count
            );
            if layout.dictionary {
                assert!(layout.transitions_empty());
            }
        }
    }
}
