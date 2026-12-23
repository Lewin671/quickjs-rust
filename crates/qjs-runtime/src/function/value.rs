//! Function identity, captured execution state and explicit lazy descriptor hooks.
//! All materialized public keys share NamedStore; private names stay separate.
//! Fresh functions install their prototype before publication; existing ones
//! retain extensibility and cycle checks on every prototype mutation.
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    fmt,
    ops::Deref,
    rc::Rc,
};

use qjs_ast::FunctionParams;

use crate::function::{BindingCell, Realm};
use crate::value::heap_rc::{HeapRc, HeapWeak};
use crate::{Bytecode, NativeFunction, ObjectRef, Property, PropertyKey, Prototype, Value};

/// A compiled instance-field initializer attached to a class constructor. It
/// runs at construction time with `this` bound to the new instance.
#[derive(Clone)]
pub(crate) struct InstanceFieldInitializer {
    /// The property key the field installs (computed keys are resolved at class
    /// definition time).
    key: InstanceFieldKey,
    pub(crate) definition_plan: Rc<RefCell<crate::value::layout::FieldPlans>>,
    /// The initializer thunk: a function evaluated with `this` = the instance.
    /// `None` for a field with no initializer (which installs `undefined`).
    pub(crate) initializer: Option<Function>,
}

/// A class field key after class-definition-time resolution.
///
/// Public string keys are immutable for the class's lifetime, so retaining
/// them as a shared string avoids deep-copying the same source key for every
/// constructed instance. Symbols retain their existing identity handle and
/// use the generic installation path.
#[derive(Clone)]
enum InstanceFieldKey {
    String(crate::JsString),
    Symbol(ObjectRef),
}

impl InstanceFieldInitializer {
    pub(crate) fn new(key: PropertyKey, initializer: Option<Function>) -> Self {
        let key = match key {
            PropertyKey::Index(idx) => {
                InstanceFieldKey::String(PropertyKey::index_to_js_string(idx))
            }
            PropertyKey::String(key) => InstanceFieldKey::String(key),
            PropertyKey::Symbol(symbol) => InstanceFieldKey::Symbol(symbol),
        };
        Self {
            key,
            initializer,
            definition_plan: Rc::default(),
        }
    }

    /// Returns the shareable public string key when the field can take the
    /// ordinary-object installation route.
    pub(crate) fn shared_string_key(&self) -> Option<&crate::JsString> {
        match &self.key {
            InstanceFieldKey::String(key) => Some(key),
            InstanceFieldKey::Symbol(_) => None,
        }
    }

    /// Rebuilds the generic key only when the field cannot use the ordinary
    /// fast path. This preserves the full symbol and exotic-receiver route.
    pub(crate) fn property_key(&self) -> PropertyKey {
        match &self.key {
            InstanceFieldKey::String(key) => PropertyKey::String(key.clone()),
            InstanceFieldKey::Symbol(symbol) => PropertyKey::Symbol(symbol.clone()),
        }
    }
}

/// A class element applied to each instance at construction time.
#[derive(Clone)]
pub(crate) enum InstanceElementInitializer {
    PublicField(InstanceFieldInitializer),
    PrivateElement(InstancePrivateElement),
}

/// A private element applied to each instance at construction time. Methods and
/// accessors only brand the instance (the function is shared); a field both
/// brands and installs a per-instance value.
#[derive(Clone)]
pub(crate) struct InstancePrivateElement {
    /// The private-name source text, resolved through the constructor's class
    /// private environment when the instance is initialized.
    pub(crate) name: String,
    /// `Some` for a private field: the initializer thunk (or `None` for an
    /// initializer-less field, which installs `undefined`). `None` for a
    /// private method or accessor, which only brands the instance.
    pub(crate) field_initializer: Option<PrivateFieldInit>,
}

/// The initializer for an instance private field.
#[derive(Clone)]
pub(crate) struct PrivateFieldInit {
    /// The thunk evaluated with `this` = the instance, or `None` to install
    /// `undefined`.
    pub(crate) initializer: Option<Function>,
}

/// Cheap shared handle to a user-defined or native function value.
///
/// Functions are copied through the operand stack, environments, properties,
/// and argument vectors on every call. Keeping the object behind one shared
/// allocation makes those copies reference-count bumps instead of repeatedly
/// cloning the function's vectors and maps. Post-construction identity state is
/// interior-mutable inside that same allocation, so handles can never detach
/// into distinct objects through copy-on-write metadata mutation.
#[repr(transparent)]
#[derive(Clone)]
pub struct Function(HeapRc<FunctionData>);

#[cfg(target_pointer_width = "64")]
const _: () = assert!(std::mem::size_of::<FunctionData>() <= 240);

/// A non-owning handle to a [`Function`], for caches that must not keep
/// the function, or a cycle through its own code, alive.
#[derive(Clone)]
pub(crate) struct FunctionWeakRef(HeapWeak<FunctionData>);

impl FunctionWeakRef {
    pub(crate) fn address(&self) -> usize {
        self.0.as_ptr() as usize
    }

    pub(crate) fn upgrade(&self) -> Option<Function> {
        self.0.upgrade().map(Function)
    }

    #[inline(always)]
    pub(crate) fn gc_slot(&self) -> u32 {
        self.0.gc_slot()
    }
}

impl fmt::Debug for FunctionWeakRef {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("FunctionWeakRef(..)")
    }
}

impl Function {
    #[inline(always)]
    #[allow(dead_code)]
    pub(crate) fn into_heap_rc(self) -> HeapRc<FunctionData> {
        self.0
    }

    #[inline(always)]
    #[allow(dead_code)]
    pub(crate) fn from_heap_rc(inner: HeapRc<FunctionData>) -> Self {
        Self(inner)
    }

    pub(crate) fn is_last_reference(&self) -> bool {
        HeapRc::strong_count(&self.0) == 1
    }
    pub(crate) fn release_into(self, pending: &mut Vec<Value>) {
        if let Some(mut data) = HeapRc::into_inner(self.0) {
            data.defer_all_children(pending);
        }
    }
}

impl FunctionData {
    fn defer_all_children(&mut self, pending: &mut Vec<Value>) {
        use crate::value::teardown::{defer_function_if_last, defer_if_last, defer_object_if_last};
        self.named.get_mut().defer_children(pending);
        if !self.upvalues.is_empty() {
            for cell in self.upvalues.drain(..) {
                cell.release_into(pending);
            }
        }
        if let Some(mut bound) = self.bound.take() {
            defer_if_last(&mut bound.target, pending);
            defer_if_last(&mut bound.this_value, pending);
            for arg in &mut bound.arguments {
                defer_if_last(arg, pending);
            }
        }
        if self
            .native_captures
            .as_ref()
            .is_some_and(|captures| Rc::strong_count(captures) == 1)
            && let Some(captures) = self.native_captures.take().and_then(Rc::into_inner)
        {
            captures.release_into(pending);
        }
        if let Some(mut state) = self.auxiliary.cold.get_mut().take() {
            if let Some(mut home) = state.home_object.take() {
                defer_if_last(&mut home, pending);
            }
            if let Some(mut super_ctor) = state.super_constructor.take() {
                defer_if_last(&mut super_ctor, pending);
            }
            if let Some(call) = state.lexical_call.take()
                && let Some(call) = Rc::into_inner(call)
            {
                call.release_into(pending);
            }
            if let Some(scope) = state.lexical_scope.take() {
                scope.release_into(pending);
            }
            if Rc::strong_count(&state.instance_elements) == 1 {
                let elements = std::mem::take(&mut state.instance_elements);
                if let Some(elements) = Rc::into_inner(elements) {
                    for element in elements {
                        match element {
                            InstanceElementInitializer::PublicField(field) => {
                                if let InstanceFieldKey::Symbol(symbol) = field.key {
                                    defer_object_if_last(symbol, pending);
                                }
                                if let Some(init) = field.initializer {
                                    defer_function_if_last(init, pending);
                                }
                            }
                            InstanceElementInitializer::PrivateElement(private) => {
                                if let Some(init) = private.field_initializer
                                    && let Some(init) = init.initializer
                                {
                                    defer_function_if_last(init, pending);
                                }
                            }
                        }
                    }
                }
            }
            state.private_state.defer_children(pending);
        }
        if self
            .creation
            .as_ref()
            .is_some_and(|creation| Rc::strong_count(creation) == 1)
            && let Some(creation) = self.creation.take().and_then(Rc::into_inner)
            && let Some(private) = creation.private
        {
            private.release_into(pending);
        }
    }

    #[cold]
    #[inline(never)]
    fn drop_orphaned(&mut self) {
        let mut pending = Vec::new();
        let domain = self
            .creation
            .as_ref()
            .map(|c| c.realm.atoms().clone())
            .or_else(|| self.named.get_mut().try_domain().cloned());
        self.defer_all_children(&mut pending);
        self.native_captures = None;
        self.creation = None;
        self.bytecode = None;
        *self.named.get_mut() = crate::value::layout::NamedStorage::Sentinel;
        if !pending.is_empty() {
            crate::value::teardown::release(pending);
        }
        if let Some(domain) = domain {
            crate::gc::sweep_orphaned_domain(&domain);
        }
    }
    #[inline]
    fn has_deferrable_children(&mut self) -> bool {
        if self.bound.is_some()
            || self.native_captures.is_some()
            || self.auxiliary.cold.get_mut().is_some()
        {
            return true;
        }
        if matches!(
            self.named.get_mut(),
            crate::value::layout::NamedStorage::Full(_)
        ) {
            return true;
        }
        if let crate::value::layout::NamedStorage::Empty {
            prototype: Some(proto),
            ..
        } = self.named.get_mut()
            && Rc::strong_count(proto) == 1
        {
            return true;
        }
        if !self.upvalues.is_empty()
            && self
                .upvalues
                .iter()
                .any(crate::binding::BindingCell::needs_iterative_teardown)
        {
            return true;
        }
        self.creation
            .as_ref()
            .is_some_and(|creation| creation.private.is_some() && Rc::strong_count(creation) == 1)
    }

    #[cold]
    #[inline(never)]
    fn drop_slow(&mut self) {
        let mut pending = Vec::new();
        self.defer_all_children(&mut pending);
        if !pending.is_empty() {
            crate::value::teardown::release(pending);
        }
    }
}

impl Drop for FunctionData {
    #[inline]
    fn drop(&mut self) {
        if self.auxiliary.orphan_sweep.get() {
            self.drop_orphaned();
            return;
        }
        if self.has_deferrable_children() {
            self.drop_slow();
        }
    }
}

/// Storage behind [`Function`]. Public only because it is the target of the
/// handle's public `Deref` implementation; the runtime does not re-export it.
#[doc(hidden)]
pub struct FunctionData {
    /// Optional internal function name.
    pub name: Option<crate::JsString>,
    /// Whether `name` also creates the function body's internal name binding.
    /// Method definitions have a name property but no inner binding.
    pub(crate) has_name_binding: bool,
    /// Parameter names. Held behind `Rc` so the frequent `Function` value
    /// clones (every property read, capture sync, and call setup) only bump a
    /// refcount instead of deep-cloning the parameter AST, which dominated call
    /// cost (`tasks/archive/T011-call-performance.md`). Parameters are immutable after
    /// the function is created.
    pub params: Rc<FunctionParams>,
    /// Opaque state carried by native closure-like functions (promise
    /// reactions, async helpers, RegExp accessors, ...). User bytecode functions
    /// keep this empty: lexical captures live in indexed [`BindingCell`] cells and
    /// globals live in the shared `realm` cell below.
    native_captures: Option<Rc<crate::function::NativeCaptures>>,
    /// Stable creation realm for bytecode and native functions; intrinsic
    /// prototypes never resolve through mutable global constructor bindings.
    pub(crate) creation: Option<Rc<crate::context::CreationContext>>,
    /// Memoized result of `can_seed_direct_leaf_call`: every input it checks
    /// (function flags, parameter simplicity, bytecode analysis bits) is
    /// fixed once this function is created, so recomputing it — including an
    /// O(parameter count) scan — on every single call is pure waste.
    pub(crate) direct_leaf_call_eligible: Cell<Option<bool>>,
    /// For a function that retains a lexical scope: the holder epoch (plus
    /// one, shifted) at which `ScopeCursor::resolves_globally` was last
    /// decided, and its answer in bit 0; 1 before the first proof. Zero when
    /// an indexed entry needs no scope proof (`function::call`).
    pub(crate) lexical_scope_proof: Cell<u64>,
    /// Memoized: whether `new` on this base class constructor may run on the
    /// direct-leaf frame with its instance fields installed by the fast field
    /// loop. Resolved on the first construction, after class definition has
    /// recorded every instance element.
    pub(crate) direct_construct_eligible: Cell<Option<bool>>,
    /// Memoized unified `FrameTemplate` call & construct admission plan
    /// (`0 = PLAN_UNRESOLVED`, bit 0 = `PLAN_RESOLVED`, bits 1..=15 = mode/flags).
    pub(crate) frame_call_plan: Cell<u16>,
    /// Precomputed Phase-1 `ExecFrame::flags` for admitted in-dispatch
    /// functions (set once inside `resolve_frame_call_plan`).
    pub(crate) fast_exec_flags: Cell<u32>,
    /// Precomputed static `&FrameTemplate::clean_active*` pointer for
    /// admitted `static_active_safe` functions (`null` when dynamic or RO-promotable).
    pub(crate) fast_active_ptr: Cell<*mut crate::bytecode::ActiveFrameCache>,
    /// Enables the body's shared capture-write mask only after all selected
    /// routes validate. A failed link keeps the whole instance checked.
    #[cfg_attr(not(test), allow(dead_code))]
    initialized_mutable_upvalues: bool,
    pub(crate) upvalues: Vec<BindingCell>,
    /// Received-upvalue slots backed by the function creation realm. The cells
    /// stay live; this mask only avoids rediscovering their identity by name on
    /// every direct call.
    pub(crate) realm_upvalue_slots: u128,
    pub(crate) local_names: Rc<Vec<String>>,
    pub(crate) bytecode: Option<Rc<Bytecode>>,
    /// Original source retained for `Function.prototype.toString`. Function
    /// source is fixed at creation, so it does not need a `RefCell` in the
    /// mutable auxiliary header.
    pub(crate) source_text: Option<crate::JsString>,
    pub(crate) native: Option<NativeFunction>,
    /// Operation-specific entry bound at native installation, never on first call.
    pub(crate) native_entry: Option<crate::native::NativeEntry>,
    pub(crate) constructable: bool,
    pub(crate) is_strict: bool,
    pub(crate) lexical_this: bool,
    pub(crate) lexical_arguments: bool,
    /// Whether this is a generator function (`function*` / `*m()`), which
    /// returns a generator object when called instead of running its body.
    pub(crate) is_generator: bool,
    /// Whether this is an async function (`async function` / `async () =>` /
    /// async method), which returns a promise when called and suspends its body
    /// on `await`.
    pub(crate) is_async: bool,
    /// Whether this is a class constructor, which must be invoked with `new`.
    pub(crate) is_class_constructor: bool,
    /// Whether this is a derived (extends) class constructor, whose `this` is
    /// uninitialized until `super(...)` runs.
    pub(crate) is_derived_constructor: bool,
    /// Call-owner restrictions for an ordinary body, field or static block.
    pub(crate) owner_kind: crate::context::OwnerKind,
    /// The method/constructor [[HomeObject]] used to resolve `super.x`. For an
    /// instance method this is the class prototype; for a static method it is
    /// the constructor; for a derived constructor it is the prototype.
    pub(crate) auxiliary: FunctionAuxiliaryState,
    pub(crate) bound: Option<Box<BoundFunction>>,
    /// Function object properties.
    named: RefCell<crate::value::layout::NamedStorage>,
}

/// Identity-bearing mutable state that is cold for ordinary calls. Keeping
/// these cells behind one shared allocation preserves function identity across
/// cloned handles without paying for ten independent `Rc` allocations for
/// every closure.
#[doc(hidden)]
pub struct FunctionAuxiliaryState {
    /// Fresh functions expose the standard `length` and `name` data
    /// properties without allocating entries in the general property table.
    /// They are materialized together only when descriptor mutation requires
    /// identity-bearing storage.
    implicit_length_property: Cell<bool>,
    implicit_name_property: Cell<bool>,
    extensible: Cell<bool>,
    sealed: Cell<bool>,
    frozen: Cell<bool>,
    lazy_default_prototype: Cell<bool>,
    orphan_sweep: Cell<bool>,
    /// Metadata absent from ordinary closures. A single lazy allocation keeps
    /// the hot function object compact while preserving shared object identity
    /// when methods, classes, symbols, or prototype mutation need this state.
    cold: RefCell<Option<Box<FunctionColdState>>>,
}

struct FunctionColdState {
    lexical_scope: Option<crate::binding::ScopeCursor>,
    receiver_layout: Option<Rc<crate::value::layout::Layout>>,
    constructor_prototype_slot: Option<(crate::value::layout::LayoutVersion, usize)>,
    home_object: Option<Value>,
    /// An arrow's lexical receiver, target, home and restriction owner.
    lexical_call: Option<Rc<crate::context::CallOwner>>,
    /// For a derived constructor, the parent constructor invoked by `super()`.
    super_constructor: Option<Value>,
    /// For a class constructor, the instance-field initializers run when a new
    /// instance is constructed (base class: at construction start; derived
    /// class: immediately after `super()` returns).
    instance_elements: Rc<Vec<InstanceElementInitializer>>,
    /// Explicit [[Prototype]] override. `None` means "use the default
    /// %Function.prototype% intrinsic"; `Some(None)` means it is null.
    private_state: crate::private::PrivateState,
}

impl FunctionAuxiliaryState {
    fn new(
        home_object: Option<Value>,
        super_constructor: Option<Value>,
        lazy_default_prototype: bool,
    ) -> Self {
        let cold = (home_object.is_some() || super_constructor.is_some())
            .then(|| Box::new(FunctionColdState::new(home_object, super_constructor)));
        Self {
            implicit_length_property: Cell::new(true),
            implicit_name_property: Cell::new(true),
            extensible: Cell::new(true),
            sealed: Cell::new(false),
            frozen: Cell::new(false),
            lazy_default_prototype: Cell::new(lazy_default_prototype),
            orphan_sweep: Cell::new(false),
            cold: RefCell::new(cold),
        }
    }

    fn with_cold<R>(&self, read: impl FnOnce(Option<&FunctionColdState>) -> R) -> R {
        let cold = self.cold.borrow();
        read(cold.as_deref())
    }

    fn with_cold_mut<R>(&self, mutate: impl FnOnce(&mut FunctionColdState) -> R) -> R {
        let mut cold = self.cold.borrow_mut();
        let cold = cold.get_or_insert_with(|| Box::new(FunctionColdState::new(None, None)));
        mutate(cold)
    }
}

/// See `Function::call_owner_inputs`.
pub(crate) enum CallOwnerInputs {
    Lexical(Rc<crate::context::CallOwner>),
    Root {
        home: Option<Value>,
        super_constructor: Option<Value>,
    },
}

impl FunctionColdState {
    fn new(home_object: Option<Value>, super_constructor: Option<Value>) -> Self {
        Self {
            lexical_scope: None,
            home_object,
            receiver_layout: None,
            constructor_prototype_slot: None,
            lexical_call: None,
            super_constructor,
            instance_elements: Rc::new(Vec::new()),
            private_state: crate::private::PrivateState::default(),
        }
    }
}

impl Deref for Function {
    type Target = FunctionData;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

/// Bound function internal slots.
#[derive(Clone)]
pub(crate) struct BoundFunction {
    pub(crate) target: Value,
    pub(crate) this_value: Value,
    pub(crate) arguments: Vec<Value>,
}

pub(crate) struct CompiledUserFunction {
    pub(crate) name: Option<crate::JsString>,
    pub(crate) has_name_binding: bool,
    pub(crate) params: Rc<FunctionParams>,
    pub(crate) creation: Rc<crate::context::CreationContext>,
    pub(crate) bytecode: Rc<Bytecode>,
    pub(crate) source_text: Option<crate::JsString>,
    pub(crate) local_names: Rc<Vec<String>>,
    pub(crate) constructable: bool,
    pub(crate) is_strict: bool,
    pub(crate) lexical_this: bool,
    pub(crate) lexical_arguments: bool,
    pub(crate) lexical_call: Option<Rc<crate::context::CallOwner>>,
    pub(crate) is_generator: bool,
    pub(crate) is_async: bool,
    pub(crate) is_class_constructor: bool,
    pub(crate) is_derived_constructor: bool,
    pub(crate) owner_kind: crate::context::OwnerKind,
    pub(crate) home_object: Option<Value>,
    pub(crate) super_constructor: Option<Value>,
    pub(crate) lexical_scope: Option<crate::binding::ScopeCursor>,
    pub(crate) upvalues: Vec<BindingCell>,
}

impl fmt::Debug for Function {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Function")
            .field("name", &self.name)
            .field("length", &self.params.length())
            .field("native", &self.native)
            .field("local_names", &self.local_names.len())
            .field("bytecode", &self.bytecode.is_some())
            .field("constructable", &self.constructable)
            .field("is_strict", &self.is_strict)
            .field("lexical_this", &self.lexical_this)
            .field("lexical_arguments", &self.lexical_arguments)
            .field("bound", &self.bound.is_some())
            .finish()
    }
}

impl Function {
    #[inline(always)]
    pub(crate) fn has_initialized_mutable_upvalues(&self) -> bool {
        self.initialized_mutable_upvalues
    }
    #[cfg(test)]
    pub(crate) fn initialized_mutable_upvalues(&self) -> &u128 {
        if self.initialized_mutable_upvalues {
            self.bytecode
                .as_ref()
                .expect("validated user body")
                .received_write_capabilities()
        } else {
            &0
        }
    }
    pub(crate) fn native_captures(&self) -> &crate::function::NativeCaptures {
        self.native_captures
            .as_deref()
            .unwrap_or(&crate::function::NativeCaptures::None)
    }
    pub(crate) fn set_native_captures(&mut self, captures: crate::function::NativeCaptures) {
        let data = HeapRc::get_mut(&mut self.0)
            .expect("capture payload is installed before function sharing");
        crate::diagnostics::count!(native_capture_payload_allocations);
        data.native_captures = Some(Rc::new(captures));
    }

    /// Adds an indexed capture while constructing a fresh internal native
    /// function. Keeping this mutation behind the handle prevents general
    /// copy-on-write detachment of JavaScript function identity.
    pub(crate) fn push_upvalue(&mut self, upvalue: BindingCell) {
        HeapRc::get_mut(&mut self.0)
            .expect("upvalues must be populated before sharing the function")
            .upvalues
            .push(upvalue);
    }

    pub(crate) fn lexical_scope(&self) -> Option<crate::binding::ScopeCursor> {
        self.auxiliary
            .with_cold(|cold| cold.and_then(|cold| cold.lexical_scope.clone()))
    }

    pub(crate) fn new_user_compiled(compiled: CompiledUserFunction) -> Self {
        Self::new_user_compiled_inner(compiled, None)
    }

    /// Sets the internal prototype before the fresh function is published.
    /// An unpublished function cannot occur in the existing parent chain.
    pub(crate) fn new_user_compiled_with_prototype(
        compiled: CompiledUserFunction,
        prototype: Option<Prototype>,
    ) -> Self {
        crate::diagnostics::count!(class_constructor_links);
        Self::new_user_compiled_inner(compiled, Some(prototype))
    }

    fn new_user_compiled_inner(
        compiled: CompiledUserFunction,
        prototype: Option<Option<Prototype>>,
    ) -> Self {
        let CompiledUserFunction {
            name,
            has_name_binding,
            params,
            creation,
            bytecode,
            source_text,
            local_names,
            constructable,
            is_strict,
            lexical_this,
            lexical_arguments,
            lexical_call,
            is_generator,
            is_async,
            is_class_constructor,
            is_derived_constructor,
            owner_kind,
            home_object,
            super_constructor,
            lexical_scope,
            upvalues,
        } = compiled;
        let bytecode = match bytecode.bind_ic_domain_for_function(creation.realm.atoms()) {
            None => bytecode,
            Some(fresh) => fresh,
        };
        let self_name = has_name_binding.then(|| {
            BindingCell::with_metadata(
                bytecode
                    .self_name_binding()
                    .expect("compiled self-name metadata")
                    .binding
                    .clone(),
                None,
            )
        });
        let lexical_scope = if let Some(cell) = &self_name {
            Some(crate::binding::ScopeCursor::with_function_name(
                lexical_scope,
                cell.clone(),
                bytecode.self_name_binding().expect("self name plan"),
            ))
        } else {
            lexical_scope
        };
        let mask = bytecode.link_write_capabilities(&upvalues);
        // The plan owns the immutable mask. One instance bit enables it only
        // when every selected route validated; a mismatch keeps all checked.
        let initialized_mutable_upvalues =
            mask != 0 && mask == *bytecode.received_write_capabilities();
        #[cfg(feature = "perf-counters")]
        if initialized_mutable_upvalues {
            crate::diagnostics::update(|c| {
                c.initialized_mutable_links += u64::from(mask.count_ones())
            });
        }
        let needs_scope_proof = lexical_scope.is_some();
        let realm = &creation.realm;
        let realm_upvalue_slots = bytecode
            .received_upvalue_slots()
            .iter()
            .zip(&upvalues)
            .filter(|&(slot, cell)| {
                *slot < u128::BITS as usize
                    && bytecode
                        .local_name_at(*slot)
                        .is_some_and(|name| realm.is_binding_cell(name, cell))
            })
            .map(|(slot, _)| 1_u128 << *slot)
            .fold(0, |slots, slot| slots | slot);
        let lazy_default_prototype = constructable && !is_class_constructor;
        let auxiliary =
            FunctionAuxiliaryState::new(home_object, super_constructor, lazy_default_prototype);
        let function = Self(HeapRc::new(FunctionData {
            has_name_binding,
            name,
            params,
            native_captures: None,
            creation: Some(creation),
            direct_leaf_call_eligible: Cell::new(None),
            lexical_scope_proof: Cell::new(u64::from(needs_scope_proof)),
            direct_construct_eligible: Cell::new(None),
            frame_call_plan: Cell::new(0),
            fast_exec_flags: Cell::new(0),
            fast_active_ptr: Cell::new(std::ptr::null_mut()),
            upvalues,
            initialized_mutable_upvalues,
            realm_upvalue_slots,
            local_names,
            bytecode: Some(bytecode),
            source_text,
            native: None,
            native_entry: None,
            constructable,
            is_strict,
            lexical_this,
            lexical_arguments,
            is_generator,
            is_async,
            is_class_constructor,
            is_derived_constructor,
            owner_kind,
            auxiliary,
            bound: None,
            named: RefCell::new(crate::value::layout::NamedStorage::Sentinel),
        }));
        if let Some(cell) = self_name {
            cell.initialize(Value::function(function.clone()))
                .expect("fresh self binding");
        }
        if let Some(scope) = lexical_scope {
            crate::diagnostics::count!(function_scope_retentions);
            function
                .auxiliary
                .with_cold_mut(|cold| cold.lexical_scope = Some(scope));
        }
        if let Some(owner) = lexical_call {
            function
                .auxiliary
                .with_cold_mut(|cold| cold.lexical_call = Some(owner));
        }
        match prototype {
            Some(prototype) => function.initialize_named_with_prototype(prototype),
            None => function.initialize_named(),
        }
        function
    }

    /// Installs the class-constructor `prototype` property and its
    /// `constructor` back-reference with the attributes ECMAScript mandates:
    /// the constructor's `prototype` is non-writable, non-enumerable, and
    /// non-configurable, while the prototype's `constructor` is writable,
    /// non-enumerable, and configurable.
    pub(crate) fn install_class_prototype(&self, prototype: ObjectRef) {
        prototype.define_property(
            "constructor".to_owned(),
            Property::data(Value::function(self.clone()), false, true, true),
        );
        self.define_property(
            "prototype".to_owned(),
            Property::data(Value::object(prototype), false, false, false),
        );
    }

    pub(crate) fn new_native(
        name: Option<&str>,
        length: usize,
        native: NativeFunction,
        constructable: bool,
        realm: &Realm,
    ) -> Self {
        Self::new(
            name.map(crate::JsString::from),
            vec![String::new(); length],
            Some(native),
            constructable,
            Some(realm.atoms()),
            Some(realm.clone()),
        )
    }
    pub(crate) fn creation_context(&self) -> &Rc<crate::context::CreationContext> {
        self.creation.as_ref().expect("callable creation context")
    }
    pub(crate) fn realm(&self) -> Option<&Realm> {
        self.creation.as_ref().map(|creation| &creation.realm)
    }
    pub(crate) fn creation_realm(&self) -> &Realm {
        &self.creation_context().realm
    }

    #[cfg(test)]
    pub(crate) fn new_native_in_domain(
        name: Option<&str>,
        length: usize,
        native: NativeFunction,
        constructable: bool,
        domain: &crate::property::atom::AtomDomain,
    ) -> Self {
        Self::new(
            name.map(crate::JsString::from),
            vec![String::new(); length],
            Some(native),
            constructable,
            Some(domain),
            Some(crate::context::new_realm_sharing_atoms(
                HashMap::new(),
                domain.clone(),
            )),
        )
    }

    #[cfg(test)]
    pub(crate) fn uninitialized_lexical_marker() -> Self {
        Self::new(
            Some(crate::JsString::from("\0\0uninitialized_lexical")),
            Vec::new(),
            Some(NativeFunction::UninitializedLexical),
            false,
            None,
            None,
        )
    }

    pub(crate) fn property_domain(&self) -> &crate::property::atom::AtomDomain {
        if let Some(realm) = self.realm() {
            return realm.atoms();
        }
        panic!("TDZ sentinel has no property domain")
    }

    pub(crate) fn downgrade(&self) -> FunctionWeakRef {
        FunctionWeakRef(HeapRc::downgrade(&self.0))
    }

    pub(crate) fn is_uninitialized_lexical_marker(&self) -> bool {
        matches!(self.native, Some(NativeFunction::UninitializedLexical))
    }

    pub(crate) fn native_kind(&self) -> Option<NativeFunction> {
        self.native
    }

    pub(crate) fn new_bound(
        target: Value,
        this_value: Value,
        arguments: Vec<Value>,
        length: usize,
        fallback_realm: &Realm,
    ) -> Self {
        let constructable = crate::ensure_constructor(&target).is_ok();
        let name = bound_function_name(&target);
        let auxiliary = FunctionAuxiliaryState::new(None, None, false);
        let creation = callable_creation(&target).or_else(|| {
            Some(crate::context::CreationContext::root(
                fallback_realm.clone(),
            ))
        });
        let function = Self(HeapRc::new(FunctionData {
            name: Some(name),
            has_name_binding: false,
            params: Rc::new(FunctionParams::positional(vec![String::new(); length])),
            native_captures: None,
            creation,
            direct_leaf_call_eligible: Cell::new(Some(false)),
            lexical_scope_proof: Cell::new(0),
            direct_construct_eligible: Cell::new(Some(false)),
            frame_call_plan: Cell::new(1),
            fast_exec_flags: Cell::new(0),
            fast_active_ptr: Cell::new(std::ptr::null_mut()),
            upvalues: Vec::new(),
            initialized_mutable_upvalues: false,
            realm_upvalue_slots: 0,
            local_names: Rc::new(Vec::new()),
            bytecode: None,
            source_text: None,
            native: None,
            native_entry: None,
            constructable,
            is_strict: false,
            lexical_this: false,
            lexical_arguments: false,
            is_generator: false,
            is_async: false,
            is_class_constructor: false,
            is_derived_constructor: false,
            owner_kind: crate::context::OwnerKind::Function,
            auxiliary,
            bound: Some(Box::new(BoundFunction {
                target,
                this_value,
                arguments,
            })),
            named: RefCell::new(crate::value::layout::NamedStorage::Sentinel),
        }));
        function.initialize_named();
        function.define_length_property();
        function.define_name_property();
        function
    }

    fn new(
        name: Option<crate::JsString>,
        params: Vec<String>,
        native: Option<NativeFunction>,
        constructable: bool,
        domain: Option<&crate::property::atom::AtomDomain>,
        creation_realm: Option<Realm>,
    ) -> Self {
        let prototype = constructable.then(|| {
            ObjectRef::new(
                HashMap::new(),
                domain.expect("constructors require an explicit domain"),
            )
        });
        let auxiliary = FunctionAuxiliaryState::new(None, None, false);
        let function = Self(HeapRc::new(FunctionData {
            has_name_binding: false,
            name,
            params: Rc::new(FunctionParams::positional(params)),
            native_captures: None,
            creation: creation_realm.map(crate::context::CreationContext::root),
            direct_leaf_call_eligible: Cell::new(Some(false)),
            lexical_scope_proof: Cell::new(0),
            direct_construct_eligible: Cell::new(Some(false)),
            frame_call_plan: Cell::new(1),
            fast_exec_flags: Cell::new(0),
            fast_active_ptr: Cell::new(std::ptr::null_mut()),
            upvalues: Vec::new(),
            initialized_mutable_upvalues: false,
            realm_upvalue_slots: 0,
            local_names: Rc::new(Vec::new()),
            bytecode: None,
            source_text: None,
            native,
            native_entry: native.map(crate::native::bind),
            constructable,
            is_strict: false,
            lexical_this: false,
            lexical_arguments: false,
            is_generator: false,
            is_async: false,
            is_class_constructor: false,
            is_derived_constructor: false,
            owner_kind: crate::context::OwnerKind::Function,
            auxiliary,
            bound: None,
            named: RefCell::new(crate::value::layout::NamedStorage::Sentinel),
        }));
        function.initialize_named();
        function.define_length_property();
        function.define_name_property();
        if let Some(prototype) = prototype {
            prototype
                .define_non_enumerable("constructor".to_owned(), Value::function(function.clone()));
            function.define_property(
                "prototype".to_owned(),
                // A function's `prototype` is writable and non-enumerable but
                // non-configurable (a class constructor's is also non-writable,
                // wired separately by the class builder).
                Property::data(Value::object(prototype), false, true, false),
            );
        }
        function
    }

    fn define_length_property(&self) {
        self.auxiliary.implicit_length_property.set(true);
    }

    fn define_name_property(&self) {
        self.auxiliary.implicit_name_property.set(true);
    }

    fn default_length_property(&self) -> Property {
        Property::data(
            Value::number(self.params.length() as f64),
            false,
            false,
            true,
        )
    }

    fn default_name_property(&self) -> Property {
        Property::data(
            Value::string(self.name.clone().unwrap_or_default()),
            false,
            false,
            true,
        )
    }

    pub(crate) fn symbol_property(
        &self,
        symbol: &ObjectRef,
        _env: &crate::context::Context<'_>,
    ) -> Option<Property> {
        self.chain_symbol_property(symbol)
    }

    /// The selected [[Prototype]] identity; construction installed the intrinsic
    /// default once. Pure descriptor walking requires no execution context.
    pub(crate) fn effective_internal_prototype(&self) -> Option<Prototype> {
        self.named.borrow().prototype()
    }

    pub(crate) fn chain_property_js(&self, key: &crate::JsString) -> Option<Property> {
        self.own_property_js(key).or_else(|| {
            self.effective_internal_prototype()
                .and_then(|prototype| prototype.property_js(key))
        })
    }

    pub(crate) fn chain_symbol_property(&self, symbol: &ObjectRef) -> Option<Property> {
        self.own_symbol_property(symbol).or_else(|| {
            self.effective_internal_prototype()
                .and_then(|prototype| prototype.symbol_property(symbol))
        })
    }

    /// Returns the function's private-name storage, creating it on first use.
    pub(crate) fn private_storage(&self) -> crate::private::PrivateStorage {
        self.auxiliary.with_cold_mut(|cold| {
            cold.private_state
                .storage
                .get_or_insert_with(crate::private::PrivateStorage::new)
                .clone()
        })
    }

    /// Reads the function's private-name storage, if it has one.
    #[inline]
    pub(crate) fn with_private_storage<R>(
        &self,
        read: impl FnOnce(&crate::private::PrivateStorage) -> Option<R>,
    ) -> Option<R> {
        self.auxiliary
            .with_cold(|cold| read(cold?.private_state.storage.as_ref()?))
    }

    pub(crate) fn private_environment(&self) -> Option<crate::private::PrivateEnvironment> {
        self.creation
            .as_ref()
            .and_then(|creation| creation.private.clone())
    }

    /// Records an instance private element (a field initializer or a
    /// method/accessor brand) applied to each instance at construction time.
    pub(crate) fn push_instance_private_element(&self, element: InstancePrivateElement) {
        self.auxiliary.with_cold_mut(|cold| {
            Rc::make_mut(&mut cold.instance_elements)
                .push(InstanceElementInitializer::PrivateElement(element));
        });
    }

    /// Records a public instance field applied at construction time.
    pub(crate) fn push_instance_public_field(&self, field: InstanceFieldInitializer) {
        self.auxiliary.with_cold_mut(|cold| {
            Rc::make_mut(&mut cold.instance_elements)
                .push(InstanceElementInitializer::PublicField(field));
        });
    }

    /// Returns this constructor's instance elements. The list is shared, so a
    /// construction borrows it for one reference-count increment instead of
    /// cloning every initializer thunk per instance.
    pub(crate) fn has_instance_elements(&self) -> bool {
        self.auxiliary
            .with_cold(|cold| cold.is_some_and(|cold| !cold.instance_elements.is_empty()))
    }

    pub(crate) fn instance_elements(&self) -> Rc<Vec<InstanceElementInitializer>> {
        self.auxiliary.with_cold(|cold| {
            cold.map_or_else(
                || Rc::new(Vec::new()),
                |cold| Rc::clone(&cold.instance_elements),
            )
        })
    }

    /// The raw [[Prototype]] override slot, preserving a function prototype.
    pub(crate) fn internal_prototype_slot(&self) -> Option<Option<Prototype>> {
        Some(self.effective_internal_prototype())
    }

    /// The function's original source text, when retained.
    pub(crate) fn source_text(&self) -> Option<crate::JsString> {
        self.source_text.clone()
    }

    pub(crate) fn set_internal_prototype_slot(
        &self,
        prototype: Option<Prototype>,
    ) -> Result<(), ()> {
        if same_prototype_slot(&self.effective_internal_prototype(), &prototype) {
            return Ok(());
        }
        if !self.auxiliary.extensible.get() {
            return Err(());
        }
        if prototype
            .as_ref()
            .is_some_and(|prototype| prototype_chain_contains_function(prototype, self))
        {
            return Err(());
        }
        self.named
            .borrow_mut()
            .set_prototype(prototype, self.named_shape_flavor());
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn has_cold_lexical_state(&self) -> bool {
        self.creation
            .as_ref()
            .is_some_and(|creation| creation.private.is_some())
            || self.auxiliary.with_cold(|cold| {
                cold.is_some_and(|cold| {
                    cold.home_object.is_some()
                        || cold.lexical_scope.is_some()
                        || cold.lexical_call.is_some()
                })
            })
    }

    pub(crate) fn home_object(&self) -> Option<Value> {
        self.auxiliary
            .with_cold(|cold| cold.and_then(|cold| cold.home_object.clone()))
    }

    /// The [[Prototype]] of the home object, where a `super` reference in this
    /// method starts its lookup. `None` if there is no home object, or if it is
    /// not an ordinary object or a function with a prototype of its own.
    #[inline]
    pub(crate) fn plain_super_lookup_base(&self) -> Option<Value> {
        let prototype = self.auxiliary.with_cold(|cold| {
            let home = cold?.home_object.as_ref()?;
            if let Some(object) = home.as_ordinary_object() {
                object.prototype_slot()
            } else {
                home.as_function()?.internal_prototype_slot()?
            }
        })?;
        Some(prototype.to_value())
    }

    pub(crate) fn set_home_object(&self, home_object: Value) {
        self.auxiliary
            .with_cold_mut(|cold| cold.home_object = Some(home_object));
    }

    pub(crate) fn super_constructor(&self) -> Option<Value> {
        self.auxiliary
            .with_cold(|cold| cold.and_then(|cold| cold.super_constructor.clone()))
    }

    pub(crate) fn lexical_call(&self) -> Option<Rc<crate::context::CallOwner>> {
        self.auxiliary
            .with_cold(|cold| cold.and_then(|cold| cold.lexical_call.clone()))
    }

    /// The call-owner inputs an indexed entry needs, under one borrow: a
    /// retained lexical owner, else the home object and super constructor.
    /// A function without cold state answers without cloning anything.
    pub(crate) fn call_owner_inputs(&self) -> CallOwnerInputs {
        self.auxiliary.with_cold(|cold| match cold {
            None => CallOwnerInputs::Root {
                home: None,
                super_constructor: None,
            },
            Some(cold) => match &cold.lexical_call {
                Some(owner) => CallOwnerInputs::Lexical(owner.clone()),
                None => CallOwnerInputs::Root {
                    home: cold.home_object.clone(),
                    super_constructor: cold.super_constructor.clone(),
                },
            },
        })
    }

    #[cfg(test)]
    fn property_order(&self) -> Vec<crate::JsString> {
        self.with_named(|s| s.map_or_else(Vec::new, |s| s.js_string_keys()))
    }
}

fn callable_creation(value: &Value) -> Option<Rc<crate::context::CreationContext>> {
    let mut current = value.clone();
    loop {
        match current.into_owned() {
            crate::ValueOwned::Function(function) => return function.creation.clone(),
            crate::ValueOwned::Proxy(proxy) => {
                current = proxy.target_result().ok()?;
            }
            _ => return None,
        }
    }
}

fn bound_function_name(target: &Value) -> crate::JsString {
    let target_name = match target.view() {
        crate::ValueView::Function(function) => function
            .own_property("name")
            .and_then(|property| match (property.value).view() {
                crate::ValueView::String(name) => Some(name.clone()),
                _ => None,
            })
            .or_else(|| function.name.clone()),
        _ => None,
    };
    let mut builder = crate::value::JsStringBuilder::with_capacity(
        6 + target_name.as_ref().map_or(0, crate::JsString::len_units),
    );
    builder.push_str("bound ");
    if let Some(name) = &target_name {
        builder.push_js_string(name);
    }
    builder.finish()
}

impl PartialEq for Function {
    fn eq(&self, other: &Self) -> bool {
        self.ptr_eq(other)
    }
}

fn same_prototype_slot(left: &Option<Prototype>, right: &Option<Prototype>) -> bool {
    match (left, right) {
        (None, None) => true,
        (Some(left), Some(right)) => left.ptr_eq(right),
        _ => false,
    }
}

fn prototype_chain_contains_function(prototype: &Prototype, target: &Function) -> bool {
    prototype_chain_contains_function_inner(prototype, target, &mut Vec::new(), &mut Vec::new())
}

fn prototype_chain_contains_function_inner(
    prototype: &Prototype,
    target: &Function,
    _seen_functions: &mut Vec<Function>,
    _seen_objects: &mut Vec<ObjectRef>,
) -> bool {
    prototype.would_cycle_function(target)
}

#[cfg(test)]
mod tests;

mod construction;
mod named;

impl FunctionWeakRef {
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
}

impl Function {
    #[inline]
    pub(crate) fn strong_count(&self) -> usize {
        HeapRc::strong_count(&self.0)
    }

    pub(crate) fn arm_orphan_sweep(&self) {
        self.auxiliary.orphan_sweep.set(true);
    }

    #[inline]
    pub(crate) fn is_in_domain(&self, domain: &crate::property::atom::AtomDomain) -> bool {
        if let Some(creation) = &self.creation {
            return creation.realm.atoms().ptr_eq(domain);
        }
        self.named
            .try_borrow()
            .ok()
            .and_then(|named| named.try_domain().map(|d| d.ptr_eq(domain)))
            .unwrap_or(true)
    }

    #[cold]
    pub(crate) fn atom_domain(&self) -> Option<crate::property::atom::AtomDomain> {
        if let Some(creation) = &self.creation {
            return Some(creation.realm.atoms().clone());
        }
        self.named
            .try_borrow()
            .ok()
            .and_then(|named| named.try_domain().cloned())
    }

    pub(crate) fn visit_gc_edges(&self, visitor: &mut crate::gc::GcVisitor<'_>) {
        if let Some(captures) = &self.native_captures {
            visitor.visit_native_captures(captures);
        }
        if let Some(creation) = &self.creation {
            visitor.visit_creation_context(creation);
        }
        if let Some(bytecode) = &self.bytecode {
            visitor.visit_bytecode(bytecode);
        }
        for cell in &self.upvalues {
            visitor.visit_binding_cell(cell);
        }
        if let Some(bound) = &self.bound {
            visitor.visit_value(&bound.target);
            visitor.visit_value(&bound.this_value);
            for arg in &bound.arguments {
                visitor.visit_value(arg);
            }
        }
        if let Ok(cold) = self.auxiliary.cold.try_borrow()
            && let Some(cold) = cold.as_deref()
        {
            if let Some(scope) = &cold.lexical_scope {
                visitor.visit_scope_lease(&scope.head);
                visitor.visit_scope_lease(&scope.variable);
            }
            if let Some(home) = &cold.home_object {
                visitor.visit_value(home);
            }
            if let Some(owner) = &cold.lexical_call {
                visitor.visit_call_owner(owner);
            }
            if let Some(super_ctor) = &cold.super_constructor {
                visitor.visit_value(super_ctor);
            }
            visitor.visit_instance_elements(&cold.instance_elements);
            visitor.visit_private_state(&cold.private_state);
        }
        if let Ok(named) = self.named.try_borrow() {
            named.visit_gc_edges(visitor);
        }
    }

    pub(crate) fn clear_cycle_edges(&self, pending: &mut Vec<Value>) {
        self.auxiliary.orphan_sweep.set(false);
        if let Ok(mut cold) = self.auxiliary.cold.try_borrow_mut()
            && let Some(mut state) = cold.take()
        {
            if let Some(mut home) = state.home_object.take() {
                crate::value::teardown::defer_if_last(&mut home, pending);
            }
            if let Some(mut super_ctor) = state.super_constructor.take() {
                crate::value::teardown::defer_if_last(&mut super_ctor, pending);
            }
        }
        if let Ok(mut named) = self.named.try_borrow_mut() {
            named.defer_children(pending);
            *named = crate::value::layout::NamedStorage::Sentinel;
        }
    }
}

impl InstanceElementInitializer {
    pub(crate) fn visit_slice_gc_edges(elements: &[Self], visitor: &mut crate::gc::GcVisitor<'_>) {
        for element in elements {
            match element {
                Self::PublicField(field) => {
                    if let InstanceFieldKey::Symbol(symbol) = &field.key {
                        visitor.visit_object(symbol);
                    }
                    if let Some(init) = &field.initializer {
                        visitor.visit_function(init);
                    }
                }
                Self::PrivateElement(private_el) => {
                    if let Some(field_init) = &private_el.field_initializer
                        && let Some(init) = &field_init.initializer
                    {
                        visitor.visit_function(init);
                    }
                }
            }
        }
    }
}
