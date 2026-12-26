//! Realm ownership: canonical global cells, stable intrinsics, construction
//! schemas and immutable eval/regexp plans. No activation-local names live here.
mod construction;
use super::eval_cache::DirectEvalCache;
use crate::{
    Bytecode, Function, JsString, NativeFunction, ObjectRef, Value,
    function::{BindingCell, DynamicBindings},
    property::atom::AtomDomain,
};
use qjs_parser::EvalParseContext;
use std::{
    cell::{Cell, OnceCell, RefCell},
    collections::HashMap,
    fmt,
    rc::Rc,
};

/// Shared realm state: intrinsics, true globals, and captured-global cells.
///
/// `bindings` is the single source of truth for every realm-level name: it is
/// a name-to-[`BindingCell`] map from the start, not a plain `Value` map with a
/// separate lazily-populated cell registry layered on top. A name that never
/// gets captured or hoisted-global-cached still costs exactly one hash lookup
/// to read or write (through its cell); a name that does get a cell no longer
/// needs a *second* hash lookup into a separate registry to keep that cell in
/// sync, which the old two-map design required on every store.
#[derive(Default)]
struct RealmFunctionIntrinsics {
    function_prototype: Option<crate::Prototype>,
    function_constructor: Option<Function>,
    throw_type_error: Option<Function>,
    array_proto_values: Option<Function>,
    array_proto_to_string: Option<Function>,
    errors: [Option<super::intrinsics::ErrorIntrinsic>; 9],
    intrinsic_constructors: [Option<Function>; super::IntrinsicConstructor::COUNT],
    function_named_seeds: [Option<crate::value::layout::NamedStorage>; 16],
}

use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_REALM_UID: AtomicU64 = AtomicU64::new(1);

enum MathPristineState {
    Unset,
    Armed(crate::value::layout::StructuralDependency, bool),
    Unstable,
}

enum ArraySpeciesPristineState {
    Unset,
    Armed(
        crate::value::layout::StructuralDependency,
        crate::value::layout::StructuralDependency,
        bool,
    ),
    Unstable,
}

pub(crate) struct RealmState {
    uid: u64,
    bindings: DynamicBindings,
    group: super::RuntimeGroup,
    root_creation: RefCell<std::rc::Weak<crate::context::CreationContext>>,
    /// Stable realm intrinsics are separate from the mutable global bindings.
    /// Rebinding `Object` or `Array` must not change the default prototype used
    /// by literals, classes, or abstract operations that name an intrinsic.
    object_prototype: OnceCell<ObjectRef>,
    array_prototype: OnceCell<ObjectRef>,
    /// Intrinsic arguments schemas contain only descriptor metadata and this
    /// realm's well-known symbols; their actual values/accessors stay per object.
    arguments_layouts: RefCell<Vec<Rc<crate::value::layout::Layout>>>,
    array_named_seed: OnceCell<Rc<crate::value::layout::NamedStorage>>,
    /// Cold intrinsic `Function`/`Prototype` handles that point back to this
    /// realm via `CreationContext`. Held behind one `RefCell` so GC sweep can
    /// break direct `RealmState -> Function -> CreationContext -> RealmState`
    /// cycles while keeping hot `ObjectRef` prototype `OnceCell`s borrow-free.
    function_intrinsics: RefCell<RealmFunctionIntrinsics>,
    /// Stable `%String.prototype%` identity used by primitive String reads.
    /// The mutable global `String` binding is not the intrinsic authority.
    string_prototype: OnceCell<ObjectRef>,
    string_wrapper_layout: OnceCell<crate::value::layout::StringWrapperLayout>,
    /// Stable `%Number.prototype%` identity used by primitive Number reads.
    number_prototype: OnceCell<ObjectRef>,
    other_primitive_prototypes: [OnceCell<ObjectRef>; 3],
    constructors: [OnceCell<ObjectRef>; super::ConstructorIntrinsic::COUNT],
    realm_prototypes: [OnceCell<ObjectRef>; super::RealmPrototypeIntrinsic::COUNT],
    symbol_registry: OnceCell<ObjectRef>,
    /// The realm's well-known symbols, in `symbol::WELL_KNOWN_SYMBOL_NAMES`
    /// order.
    well_known_symbols: OnceCell<Vec<ObjectRef>>,
    /// Property keys every boxed String installs, shared instead of allocated.
    string_object_keys: crate::string::StringObjectKeys,
    global_this: Option<ObjectRef>,
    global_object_addr: Cell<usize>,
    /// Address and zero-borrow pristine token for this realm's intrinsic
    /// `%Math%` object (no `ObjectRef` stored here -> zero GC cycles). The
    /// primary `OnceCell` stays borrow-free on the 99.99% unmutated path; after
    /// any mutation, cold revalidation maintains the fallback state at the end
    /// of `RealmState`.
    math_object_addr: Cell<usize>,
    math_pristine: OnceCell<crate::value::layout::StructuralDependency>,
    /// Zero-borrow pristine tokens for `(%Array.prototype%, %Array%)` proving
    /// `Array.prototype.constructor === %Array%` and `%Array%[@@species]` is
    /// the intrinsic getter. Holds only `StructuralDependency` (`Rc<Cell<bool>>`),
    /// creating zero GC cycles; post-mutation revalidation lives in the cold
    /// fallback fields at the end of `RealmState`.
    array_species_pristine: OnceCell<(
        crate::value::layout::StructuralDependency,
        crate::value::layout::StructuralDependency,
    )>,
    /// Parsed/compiled blueprints for small, declaration-free direct eval
    /// sources. Entries share only immutable bytecode; each invocation still
    /// receives an independent VM frame and runtime values.
    direct_eval_cache: RefCell<DirectEvalCache>,
    /// Compiled regular-expression programs and validated patterns, shared
    /// by every RegExp object with the same source and flags. Bounded; holds
    /// no objects or realm references.
    regexp_programs: RefCell<crate::regexp::ProgramCache>,
    /// The property-name atom domain. A realm derived from another (a
    /// dynamic-function scope) shares its parent's domain because the two
    /// exchange objects; an independent root owns a fresh one.
    property_owner: crate::value::layout::PropertyOwner,
    /// Cold post-mutation revalidation state for `%Math%` and `Array[@@species]`.
    /// Placed last so existing hot field offsets in `RealmState` stay unchanged,
    /// and gated by `Cell<bool>` flags so unmutated realms never touch `RefCell`.
    math_pristine_revalidated_valid: Cell<bool>,
    math_pristine_revalidated: RefCell<MathPristineState>,
    array_species_revalidated_armed: Cell<bool>,
    array_species_unstable: Cell<bool>,
    array_species_revalidated: RefCell<ArraySpeciesPristineState>,
    /// Weak self-handle set in `new_realm_sharing_atoms` so `&RealmState`
    /// accessors can realize deferred Tier-B built-ins without an `Rc` cycle.
    self_weak: OnceCell<std::rc::Weak<RealmState>>,
    /// Bitmask of pending Tier-B built-in families (`LazyBuiltinFamily`).
    pending_lazy_mask: Cell<u32>,
    /// Set during `teardown_global_environment` so global lookups never
    /// resurrect globals after drop while surviving closures can still realize
    /// unrealized intrinsic prototypes.
    global_teardown_done: Cell<bool>,
    /// Active lazy built-in install mode: `0 = None`, `1 = Normal`, `2 = SuppressedGlobal`.
    lazy_install_mode: Cell<u8>,
}

impl RealmState {
    #[inline(always)]
    fn realm_binding_tag(&self) -> u16 {
        crate::binding::realm_binding_tag_for_uid(self.uid)
    }

    pub(crate) fn uid(&self) -> u64 {
        self.uid
    }

    /// Canonical realm cell table; callers never copy its values into frames.
    pub(crate) fn group(&self) -> &super::RuntimeGroup {
        &self.group
    }

    pub(crate) fn binding_cells(&self) -> &DynamicBindings {
        &self.bindings
    }

    pub(crate) fn cached_root_creation(&self) -> Option<Rc<crate::context::CreationContext>> {
        self.root_creation.borrow().upgrade()
    }
    pub(crate) fn cache_root_creation(
        &self,
        creation: std::rc::Weak<crate::context::CreationContext>,
    ) {
        *self.root_creation.borrow_mut() = creation;
    }

    pub(crate) fn initialize_other_primitive_prototype(
        &self,
        kind: crate::context::PrimitiveIntrinsic,
        prototype: ObjectRef,
    ) {
        use crate::context::PrimitiveIntrinsic as P;
        let index = match kind {
            P::Boolean => 0,
            P::BigInt => 1,
            P::Symbol => 2,
            _ => unreachable!("existing dedicated intrinsic"),
        };
        assert!(
            self.other_primitive_prototypes[index]
                .set(prototype)
                .is_ok(),
            "primitive intrinsic initialized twice"
        );
    }
    pub(crate) fn primitive_prototype(
        &self,
        kind: crate::context::PrimitiveIntrinsic,
    ) -> Option<ObjectRef> {
        use crate::context::PrimitiveIntrinsic as P;
        match kind {
            P::Number => self.number_prototype(),
            P::String => self.string_prototype(),
            P::Boolean => {
                if let Some(proto) = self.other_primitive_prototypes[0].get() {
                    return Some(proto.clone());
                }
                if let Some(family) = crate::builtins::lazy::family_for_primitive_intrinsic(kind) {
                    self.ensure_lazy_family_unless_promoted(family);
                }
                self.other_primitive_prototypes[0].get().cloned()
            }
            P::BigInt => {
                if let Some(proto) = self.other_primitive_prototypes[1].get() {
                    return Some(proto.clone());
                }
                if let Some(family) = crate::builtins::lazy::family_for_primitive_intrinsic(kind) {
                    self.ensure_lazy_family_unless_promoted(family);
                }
                self.other_primitive_prototypes[1].get().cloned()
            }
            P::Symbol => self.other_primitive_prototypes[2].get().cloned(),
        }
    }
    pub(crate) fn next_variable_identity(&self) -> u64 {
        self.atoms().next_variable_identity()
    }

    fn new(bindings: HashMap<String, Value>, atoms: AtomDomain) -> Self {
        let global_this = match bindings
            .get(crate::GLOBAL_THIS_BINDING)
            .as_ref()
            .map(|v| v.view())
        {
            Some(crate::ValueView::Object(global)) => {
                global.mark_global_object();
                Some(global.clone())
            }
            _ => None,
        };
        let global_object_addr = global_this.as_ref().map_or(0, ObjectRef::address);
        let uid = NEXT_REALM_UID.fetch_add(1, Ordering::Relaxed);
        let realm_tag = crate::binding::realm_binding_tag_for_uid(uid);
        Self {
            uid,
            bindings: DynamicBindings::from_realm_values(bindings, realm_tag),
            group: super::RuntimeGroup::for_atoms(&atoms),
            root_creation: RefCell::default(),
            object_prototype: OnceCell::new(),
            array_prototype: OnceCell::new(),
            arguments_layouts: RefCell::default(),
            array_named_seed: OnceCell::new(),
            function_intrinsics: RefCell::default(),
            string_prototype: OnceCell::new(),
            string_wrapper_layout: OnceCell::new(),
            number_prototype: OnceCell::new(),
            other_primitive_prototypes: std::array::from_fn(|_| OnceCell::new()),
            constructors: std::array::from_fn(|_| OnceCell::new()),
            realm_prototypes: std::array::from_fn(|_| OnceCell::new()),
            symbol_registry: OnceCell::new(),
            well_known_symbols: OnceCell::new(),
            string_object_keys: crate::string::StringObjectKeys::default(),
            global_this,
            global_object_addr: Cell::new(global_object_addr),
            math_object_addr: Cell::new(0),
            math_pristine: OnceCell::new(),
            array_species_pristine: OnceCell::new(),
            direct_eval_cache: RefCell::new(DirectEvalCache::default()),
            regexp_programs: RefCell::default(),
            property_owner: crate::value::layout::PropertyOwner::new(atoms.clone()),
            math_pristine_revalidated_valid: Cell::new(false),
            math_pristine_revalidated: RefCell::new(MathPristineState::Unset),
            array_species_revalidated_armed: Cell::new(false),
            array_species_unstable: Cell::new(false),
            array_species_revalidated: RefCell::new(ArraySpeciesPristineState::Unset),
            self_weak: OnceCell::new(),
            pending_lazy_mask: Cell::new(0),
            global_teardown_done: Cell::new(false),
            lazy_install_mode: Cell::new(0),
        }
    }

    /// Arms Tier-B lazy built-in realization for this realm and flags its
    /// global object so property probes intercept unrealized built-in globals.
    #[cold]
    #[inline(never)]
    pub(crate) fn arm_lazy_builtins(&self) {
        self.pending_lazy_mask
            .set(crate::builtins::lazy::LazyBuiltinFamily::ALL_MASK);
        if let Some(global) = &self.global_this {
            global.mark_lazy_builtins(true);
        }
    }

    #[cfg(test)]
    pub(crate) fn pending_lazy_mask(&self) -> u32 {
        self.pending_lazy_mask.get()
    }

    #[inline(always)]
    fn is_global_promoted_active(&self) -> bool {
        self.global_this
            .as_ref()
            .is_some_and(ObjectRef::is_global_promoted)
    }

    /// Cold single entry point for lazy intrinsic getters: skips realization
    /// while `PROMOTED_GLOBALS` locks `globalThis`'s layout so fast paths
    /// gracefully exit and replay on the slow path.
    #[cold]
    #[inline(never)]
    fn ensure_lazy_family_unless_promoted(&self, family: crate::builtins::lazy::LazyBuiltinFamily) {
        if !self.is_global_promoted_active() {
            self.ensure_lazy_family(family);
        }
    }

    /// Realizes `family` (and its prerequisite, if any) at most once. Safe
    /// against re-entrancy because the pending bit is cleared before running
    /// the installer. When invoked after orphan global teardown, global writes
    /// are suppressed so surviving closures obtain intrinsic prototypes without
    /// resurrecting globals.
    #[cold]
    #[inline(never)]
    pub(crate) fn ensure_lazy_family(&self, family: crate::builtins::lazy::LazyBuiltinFamily) {
        let bit = family.bit();
        if (self.pending_lazy_mask.get() & bit) == 0 {
            return;
        }
        debug_assert!(
            !self.is_global_promoted_active(),
            "lazy built-in realization must not mutate globalThis while PROMOTED_GLOBALS is active"
        );
        if let Some(prereq) = family.prereq() {
            self.ensure_lazy_family(prereq);
        }
        let current = self.pending_lazy_mask.get();
        if (current & bit) == 0 {
            return;
        }
        self.pending_lazy_mask.set(current & !bit);
        let Some(realm) = self.self_weak.get().and_then(std::rc::Weak::upgrade) else {
            return;
        };
        let Some(object_prototype) = self.object_prototype.get().cloned() else {
            return;
        };
        let suppressed = self.global_teardown_done.get();
        let global_this = if suppressed {
            Value::undefined()
        } else {
            self.global_this().unwrap_or(Value::undefined())
        };
        let prev_mode = self
            .lazy_install_mode
            .replace(if suppressed { 2 } else { 1 });
        let mut runtime = super::RuntimeServices::new_ephemeral_bootstrap(&realm);
        let mut activation = super::ActivationContext::new(
            super::CreationContext::root(realm),
            super::ExecutionMode::Script,
        );
        {
            let mut env = super::Context {
                runtime: &mut runtime,
                activation: (&mut activation).into(),
                native: None,
            };
            crate::builtins::lazy::install_family(family, &mut env, &global_this, object_prototype);
        }
        self.lazy_install_mode.set(prev_mode);
        if self.pending_lazy_mask.get() == 0
            && let Some(global) = &self.global_this
        {
            global.mark_lazy_builtins(false);
        }
    }

    #[cold]
    #[inline(never)]
    pub(crate) fn realize_all_lazy_families(&self) {
        if self.pending_lazy_mask.get() == 0 || self.global_teardown_done.get() {
            return;
        }
        for family in crate::builtins::lazy::LazyBuiltinFamily::ALL {
            if (self.pending_lazy_mask.get() & family.bit()) != 0 {
                self.ensure_lazy_family(family);
            }
        }
    }

    #[cold]
    #[inline(never)]
    pub(crate) fn ensure_lazy_family_if_pending(
        &self,
        family: crate::builtins::lazy::LazyBuiltinFamily,
    ) -> bool {
        if (self.pending_lazy_mask.get() & family.bit()) == 0 || self.global_teardown_done.get() {
            return false;
        }
        self.ensure_lazy_family(family);
        true
    }

    #[inline(always)]
    pub(crate) fn ensure_lazy_global_name(&self, name: &str) {
        if self.pending_lazy_mask.get() != 0
            && !self.global_teardown_done.get()
            && self.lazy_install_mode.get() == 0
            && crate::builtins::lazy::may_be_lazy_global_name(name)
        {
            self.ensure_lazy_global_name_cold(name);
        }
    }

    #[cold]
    #[inline(never)]
    fn ensure_lazy_global_name_cold(&self, name: &str) -> bool {
        if let Some(family) = crate::builtins::lazy::family_for_global_name(name)
            && (self.pending_lazy_mask.get() & family.bit()) != 0
        {
            self.ensure_lazy_family(family);
            return true;
        }
        false
    }

    /// Realizes `LazyBuiltinFamily::Array` before entering a `PROMOTED_GLOBALS`
    /// segment if it is still pending, returning `true` when realization
    /// mutated `globalThis` so the caller refreshes its cached layout ID.
    #[cold]
    #[inline(never)]
    pub(crate) fn ensure_lazy_array_if_pending(&self) -> bool {
        let family = crate::builtins::lazy::LazyBuiltinFamily::Array;
        if (self.pending_lazy_mask.get() & family.bit()) == 0 || self.global_teardown_done.get() {
            return false;
        }
        self.ensure_lazy_family(family);
        true
    }

    pub(crate) fn initialize_constructor_prototype(
        &self,
        kind: super::ConstructorIntrinsic,
        prototype: ObjectRef,
    ) {
        #[cfg(debug_assertions)]
        assert!(
            self.constructors[kind.index()].set(prototype).is_ok(),
            "constructor intrinsic {kind:?} initialized twice"
        );
        #[cfg(not(debug_assertions))]
        assert!(
            self.constructors[kind.index()].set(prototype).is_ok(),
            "constructor intrinsic {} initialized twice",
            kind.index()
        );
    }

    pub(crate) fn constructor_prototype(
        &self,
        kind: super::ConstructorIntrinsic,
    ) -> Option<ObjectRef> {
        if let Some(proto) = self.constructors[kind.index()].get() {
            return Some(proto.clone());
        }
        self.ensure_lazy_family_unless_promoted(
            crate::builtins::lazy::family_for_constructor_intrinsic(kind),
        );
        self.constructors[kind.index()].get().cloned()
    }

    #[inline(always)]
    pub(crate) fn constructor_prototype_ref(
        &self,
        kind: super::ConstructorIntrinsic,
    ) -> Option<&ObjectRef> {
        self.constructors[kind.index()].get()
    }

    pub(crate) fn initialize_realm_prototype(
        &self,
        kind: super::RealmPrototypeIntrinsic,
        prototype: ObjectRef,
    ) {
        #[cfg(debug_assertions)]
        assert!(
            self.realm_prototypes[kind.index()].set(prototype).is_ok(),
            "realm prototype intrinsic {kind:?} initialized twice"
        );
        #[cfg(not(debug_assertions))]
        assert!(
            self.realm_prototypes[kind.index()].set(prototype).is_ok(),
            "realm prototype intrinsic {} initialized twice",
            kind.index()
        );
    }

    pub(crate) fn realm_prototype(
        &self,
        kind: super::RealmPrototypeIntrinsic,
    ) -> Option<ObjectRef> {
        if let Some(proto) = self.realm_prototypes[kind.index()].get() {
            return Some(proto.clone());
        }
        self.ensure_lazy_family_unless_promoted(crate::builtins::lazy::family_for_realm_prototype(
            kind,
        ));
        self.realm_prototypes[kind.index()].get().cloned()
    }

    #[inline(always)]
    pub(crate) fn realm_prototype_ref(
        &self,
        kind: super::RealmPrototypeIntrinsic,
    ) -> Option<&ObjectRef> {
        self.realm_prototypes[kind.index()].get()
    }

    pub(crate) fn initialize_intrinsic_constructor(
        &self,
        kind: super::IntrinsicConstructor,
        constructor: Function,
    ) {
        let mut intrinsics = self.function_intrinsics.borrow_mut();
        #[cfg(debug_assertions)]
        assert!(
            intrinsics.intrinsic_constructors[kind.index()]
                .replace(constructor)
                .is_none(),
            "intrinsic constructor {kind:?} initialized twice"
        );
        #[cfg(not(debug_assertions))]
        assert!(
            intrinsics.intrinsic_constructors[kind.index()]
                .replace(constructor)
                .is_none(),
            "intrinsic constructor {} initialized twice",
            kind.index()
        );
    }

    pub(crate) fn intrinsic_constructor(
        &self,
        kind: super::IntrinsicConstructor,
    ) -> Option<Function> {
        if let Some(ctor) =
            self.function_intrinsics.borrow().intrinsic_constructors[kind.index()].clone()
        {
            return Some(ctor);
        }
        self.ensure_lazy_family_unless_promoted(
            crate::builtins::lazy::family_for_intrinsic_constructor(kind),
        );
        self.function_intrinsics.borrow().intrinsic_constructors[kind.index()].clone()
    }

    pub(crate) fn symbol_registry(&self) -> Option<ObjectRef> {
        self.symbol_registry.get().cloned()
    }

    pub(crate) fn get_or_init_symbol_registry(
        &self,
        init: impl FnOnce() -> ObjectRef,
    ) -> ObjectRef {
        self.symbol_registry.get_or_init(init).clone()
    }

    pub(crate) fn initialize_throw_type_error(&self, function: Function) {
        let mut intrinsics = self.function_intrinsics.borrow_mut();
        assert!(
            intrinsics.throw_type_error.replace(function).is_none(),
            "realm %ThrowTypeError% initialized twice"
        );
    }

    pub(crate) fn throw_type_error(&self) -> Option<Function> {
        self.function_intrinsics.borrow().throw_type_error.clone()
    }

    pub(crate) fn initialize_array_proto_values(&self, function: Function) {
        let mut intrinsics = self.function_intrinsics.borrow_mut();
        assert!(
            intrinsics.array_proto_values.replace(function).is_none(),
            "realm %Array.prototype.values% initialized twice"
        );
    }

    pub(crate) fn array_proto_values(&self) -> Option<Function> {
        if let Some(values) = self.function_intrinsics.borrow().array_proto_values.clone() {
            return Some(values);
        }
        self.ensure_lazy_family_unless_promoted(crate::builtins::lazy::LazyBuiltinFamily::Array);
        self.function_intrinsics.borrow().array_proto_values.clone()
    }

    pub(crate) fn initialize_array_proto_to_string(&self, function: Function) {
        self.function_intrinsics.borrow_mut().array_proto_to_string = Some(function);
    }

    pub(crate) fn array_proto_to_string(&self) -> Option<Function> {
        self.function_intrinsics
            .borrow()
            .array_proto_to_string
            .clone()
    }

    /// Resolves this realm's stable intrinsic default prototype for a
    /// constructor `target_native` (`None` = user JS constructor ->
    /// `%Object.prototype%`).
    pub(crate) fn intrinsic_default_prototype(
        &self,
        target_native: Option<NativeFunction>,
    ) -> Option<crate::Prototype> {
        let Some(native) = target_native else {
            return self.object_prototype().map(crate::Prototype::Object);
        };
        match native {
            NativeFunction::Object => self.object_prototype().map(crate::Prototype::Object),
            NativeFunction::Array => self.array_prototype().map(crate::Prototype::Object),
            NativeFunction::Function => self.function_prototype(),
            NativeFunction::Boolean => self
                .primitive_prototype(super::PrimitiveIntrinsic::Boolean)
                .map(crate::Prototype::Object),
            NativeFunction::Number => self.number_prototype().map(crate::Prototype::Object),
            NativeFunction::String => self.string_prototype().map(crate::Prototype::Object),
            other => {
                if let Some(kind) = super::ErrorKind::from_native(other) {
                    return self.error_prototype(kind).map(crate::Prototype::Object);
                }
                if let Some(kind) = super::ConstructorIntrinsic::from_native(other) {
                    return self
                        .constructor_prototype(kind)
                        .map(crate::Prototype::Object);
                }
                self.object_prototype().map(crate::Prototype::Object)
            }
        }
    }

    pub(crate) fn initialize_error_intrinsic(
        &self,
        kind: super::ErrorKind,
        constructor: Function,
        prototype: ObjectRef,
    ) {
        let mut intrinsics = self.function_intrinsics.borrow_mut();
        assert!(
            intrinsics.errors[kind.index()]
                .replace(super::intrinsics::ErrorIntrinsic {
                    constructor,
                    prototype,
                })
                .is_none(),
            "error intrinsic initialized twice"
        );
    }
    pub(crate) fn error_prototype(&self, kind: super::ErrorKind) -> Option<ObjectRef> {
        if let Some(proto) = self.function_intrinsics.borrow().errors[kind.index()]
            .as_ref()
            .map(|intrinsic| intrinsic.prototype.clone())
        {
            return Some(proto);
        }
        self.ensure_lazy_family_unless_promoted(crate::builtins::lazy::LazyBuiltinFamily::Error);
        self.function_intrinsics.borrow().errors[kind.index()]
            .as_ref()
            .map(|intrinsic| intrinsic.prototype.clone())
    }

    pub(crate) fn error_constructor(&self, kind: super::ErrorKind) -> Option<Function> {
        if let Some(ctor) = self.function_intrinsics.borrow().errors[kind.index()]
            .as_ref()
            .map(|intrinsic| intrinsic.constructor.clone())
        {
            return Some(ctor);
        }
        self.ensure_lazy_family_unless_promoted(crate::builtins::lazy::LazyBuiltinFamily::Error);
        self.function_intrinsics.borrow().errors[kind.index()]
            .as_ref()
            .map(|intrinsic| intrinsic.constructor.clone())
    }

    pub(crate) fn string_object_keys(&self) -> &crate::string::StringObjectKeys {
        &self.string_object_keys
    }

    pub(crate) fn regexp_programs(&self) -> &RefCell<crate::regexp::ProgramCache> {
        &self.regexp_programs
    }

    /// The property-name atom domain this realm's code links against.
    #[inline]
    pub(crate) fn atoms(&self) -> &AtomDomain {
        self.property_owner.domain()
    }

    pub(crate) fn initialize_object_prototype(&self, prototype: ObjectRef) {
        assert!(
            self.object_prototype.set(prototype).is_ok(),
            "realm Object.prototype intrinsic initialized twice"
        );
    }

    pub(crate) fn initialize_array_prototype(&self, prototype: ObjectRef) {
        assert!(
            self.array_prototype.set(prototype).is_ok(),
            "realm Array.prototype intrinsic initialized twice"
        );
    }

    pub(crate) fn initialize_function_prototype(&self, prototype: crate::Prototype) {
        let mut intrinsics = self.function_intrinsics.borrow_mut();
        assert!(
            intrinsics.function_prototype.replace(prototype).is_none(),
            "Function.prototype initialized twice"
        );
    }
    pub(crate) fn function_prototype(&self) -> Option<crate::Prototype> {
        self.function_intrinsics.borrow().function_prototype.clone()
    }
    #[inline]
    pub(crate) fn function_prototype_matches_ptr(&self, candidate: &crate::Prototype) -> bool {
        self.function_intrinsics
            .borrow()
            .function_prototype
            .as_ref()
            .is_some_and(|fp| fp.ptr_eq(candidate))
    }
    pub(crate) fn function_named_seed(
        &self,
        flavor: u16,
    ) -> Option<crate::value::layout::NamedStorage> {
        debug_assert_eq!(flavor & !0x0f, 0x100);
        let idx = (flavor & 0x0f) as usize;
        {
            let intrinsics = self.function_intrinsics.borrow();
            if let Some(seed) = &intrinsics.function_named_seeds[idx] {
                return Some(seed.clone_empty_seed());
            }
            intrinsics.function_prototype.as_ref()?;
        }
        let proto = self.function_prototype();
        let seed = crate::value::layout::NamedStorage::new(self.atoms(), proto, flavor);
        let cloned = seed.clone_empty_seed();
        let mut intrinsics = self.function_intrinsics.borrow_mut();
        if intrinsics.function_prototype.is_some() {
            intrinsics.function_named_seeds[idx] = Some(seed);
        }
        Some(cloned)
    }
    pub(crate) fn initialize_function_constructor(&self, constructor: Function) {
        let mut intrinsics = self.function_intrinsics.borrow_mut();
        assert!(
            intrinsics
                .function_constructor
                .replace(constructor)
                .is_none(),
            "Function constructor initialized twice"
        );
    }
    pub(crate) fn function_constructor(&self) -> Option<Function> {
        self.function_intrinsics
            .borrow()
            .function_constructor
            .clone()
    }
    pub(crate) fn initialize_number_prototype(&self, prototype: ObjectRef) {
        assert!(
            self.number_prototype.set(prototype).is_ok(),
            "realm Number.prototype intrinsic initialized twice"
        );
    }

    pub(crate) fn initialize_well_known_symbols(&self, symbols: Vec<ObjectRef>) {
        assert!(
            self.well_known_symbols.set(symbols).is_ok(),
            "realm well-known symbols initialized twice"
        );
    }

    pub(crate) fn well_known_symbol(&self, index: usize) -> Option<ObjectRef> {
        self.well_known_symbols.get()?.get(index).cloned()
    }

    #[inline(always)]
    pub(crate) fn well_known_symbol_ref(&self, index: usize) -> Option<&ObjectRef> {
        self.well_known_symbols.get()?.get(index)
    }

    pub(crate) fn number_prototype(&self) -> Option<ObjectRef> {
        if let Some(proto) = self.number_prototype.get() {
            return Some(proto.clone());
        }
        self.ensure_lazy_family_unless_promoted(crate::builtins::lazy::LazyBuiltinFamily::Number);
        self.number_prototype.get().cloned()
    }

    pub(crate) fn initialize_string_prototype(&self, prototype: ObjectRef) {
        assert!(
            self.string_prototype.set(prototype).is_ok(),
            "realm String.prototype intrinsic initialized twice"
        );
    }

    pub(crate) fn object_prototype(&self) -> Option<ObjectRef> {
        self.object_prototype.get().cloned()
    }

    #[inline(always)]
    pub(crate) fn object_prototype_ref(&self) -> Option<&ObjectRef> {
        self.object_prototype.get()
    }

    pub(crate) fn array_prototype(&self) -> Option<ObjectRef> {
        if let Some(proto) = self.array_prototype.get() {
            return Some(proto.clone());
        }
        self.ensure_lazy_family_unless_promoted(crate::builtins::lazy::LazyBuiltinFamily::Array);
        self.array_prototype.get().cloned()
    }

    #[inline(always)]
    pub(crate) fn array_prototype_ref(&self) -> Option<&ObjectRef> {
        self.array_prototype.get()
    }

    pub(crate) fn string_prototype(&self) -> Option<ObjectRef> {
        if let Some(proto) = self.string_prototype.get() {
            return Some(proto.clone());
        }
        self.ensure_lazy_family_unless_promoted(crate::builtins::lazy::LazyBuiltinFamily::String);
        self.string_prototype.get().cloned()
    }

    #[inline(always)]
    pub(crate) fn string_prototype_ref(&self) -> Option<&ObjectRef> {
        self.string_prototype.get()
    }

    pub(crate) fn get_value(&self, name: &str) -> Option<Value> {
        if let Some(value) = self.bindings.get(name) {
            return Some(value);
        }
        if self.pending_lazy_mask.get() != 0
            && !self.global_teardown_done.get()
            && crate::builtins::lazy::may_be_lazy_global_name(name)
            && self.ensure_lazy_global_name_cold(name)
        {
            return self.bindings.get(name);
        }
        None
    }

    pub(crate) fn contains(&self, name: &str) -> bool {
        if self.bindings.contains_key(name) {
            return true;
        }
        if self.pending_lazy_mask.get() != 0
            && !self.global_teardown_done.get()
            && crate::builtins::lazy::may_be_lazy_global_name(name)
            && self.ensure_lazy_global_name_cold(name)
        {
            return self.bindings.contains_key(name);
        }
        false
    }

    pub(crate) fn cell(&self, name: &str) -> Option<BindingCell> {
        if let Some(cell) = self.bindings.cell(name) {
            return Some(cell);
        }
        if self.pending_lazy_mask.get() != 0
            && !self.global_teardown_done.get()
            && crate::builtins::lazy::may_be_lazy_global_name(name)
            && self.ensure_lazy_global_name_cold(name)
        {
            return self.bindings.cell(name);
        }
        None
    }

    pub(crate) fn insert_value(&self, name: String, value: Value) -> Option<Value> {
        let tag = self.realm_binding_tag();
        match self.lazy_install_mode.get() {
            2 => None,
            1 => self.bindings.insert_lazy_builtin(name, value, tag),
            _ => {
                self.ensure_lazy_global_name(&name);
                self.bindings.insert_realm(name, value, tag)
            }
        }
    }

    pub(crate) fn remove_value(&self, name: &str) -> Option<Value> {
        self.ensure_lazy_global_name(name);
        // Removed object routes may still be retained by closures or suspended
        // frames. Invalidate at this common boundary, including descriptor and
        // property deletion paths that do not call Context::remove_realm.
        let previous = self.bindings.get(name);
        if let Some(cell) = self.bindings.cell(name) {
            cell.invalidate_object_route();
        }
        self.bindings.remove(name);
        previous
    }

    pub(crate) fn entry_or_insert_value(&self, name: String, value: Value) {
        if self.lazy_install_mode.get() == 2 || self.bindings.contains_key(&name) {
            return;
        }
        self.ensure_lazy_global_name(&name);
        if !self.bindings.contains_key(&name) {
            self.bindings
                .insert_realm(name, value, self.realm_binding_tag());
        }
    }

    pub(crate) fn global_this(&self) -> Option<Value> {
        self.global_this
            .as_ref()
            .map(|global| Value::object(global.clone()))
    }

    /// Borrows the realm's global object directly (zero `RefCell` overhead).
    #[inline(always)]
    pub(crate) fn global_object(&self) -> Option<&ObjectRef> {
        self.global_this.as_ref()
    }

    /// Whether `object` is this realm's global object, without borrowing or cloning it.
    #[inline(always)]
    pub(crate) fn is_global_object(&self, object: &ObjectRef) -> bool {
        let addr = self.global_object_addr.get();
        addr != 0 && addr == object.address()
    }

    pub(crate) fn initialize_math_intrinsic(
        &self,
        addr: usize,
        dep: crate::value::layout::StructuralDependency,
    ) {
        self.math_object_addr.set(addr);
        let _ = self.math_pristine.set(dep);
    }

    #[inline(always)]
    pub(crate) fn math_object_addr(&self) -> usize {
        self.math_object_addr.get()
    }

    #[inline(always)]
    pub(crate) fn math_pristine_is_valid(&self) -> bool {
        self.math_object_addr.get() != 0
            && (self
                .math_pristine
                .get()
                .is_some_and(crate::value::layout::StructuralDependency::is_valid)
                || (self.math_pristine_revalidated_valid.get()
                    && self.check_revalidated_math_pristine()))
    }

    #[cold]
    #[inline(never)]
    fn check_revalidated_math_pristine(&self) -> bool {
        let valid = matches!(
            &*self.math_pristine_revalidated.borrow(),
            MathPristineState::Armed(dep, true) if dep.is_valid()
        );
        if !valid {
            self.math_pristine_revalidated_valid.set(false);
        }
        valid
    }

    /// Cold revalidation for `%Math%` after a structural or value mutation.
    /// Short-circuits in O(1) once `%Math%` leaves `prototype_values_stable()`
    /// (`>= 4` value writes) so hot loops never re-scan all 33 `Math` methods.
    #[cold]
    #[inline(never)]
    pub(crate) fn revalidate_math_pristine(
        realm: &crate::function::Realm,
        math_object: &ObjectRef,
    ) -> bool {
        if realm.math_object_addr.get() != math_object.address() {
            return false;
        }
        match &*realm.math_pristine_revalidated.borrow() {
            MathPristineState::Unstable => return false,
            MathPristineState::Armed(dep, pristine) if dep.is_valid() => {
                realm.math_pristine_revalidated_valid.set(*pristine);
                return *pristine;
            }
            MathPristineState::Unset | MathPristineState::Armed(..) => {}
        }
        if !math_object.with_named(crate::value::layout::NamedStore::prototype_values_stable) {
            *realm.math_pristine_revalidated.borrow_mut() = MathPristineState::Unstable;
            realm.math_pristine_revalidated_valid.set(false);
            return false;
        }
        let is_pristine = crate::math::is_pristine_fused_math_object(math_object, realm);
        if let Some(dep) = crate::Prototype::Object(math_object.clone())
            .enter_prototype_mode()
            .and_then(|state| state.token())
        {
            *realm.math_pristine_revalidated.borrow_mut() =
                MathPristineState::Armed(dep, is_pristine);
            realm.math_pristine_revalidated_valid.set(is_pristine);
        } else {
            *realm.math_pristine_revalidated.borrow_mut() = MathPristineState::Unstable;
            realm.math_pristine_revalidated_valid.set(false);
        }
        is_pristine
    }

    pub(crate) fn initialize_array_species_pristine(
        &self,
        proto_dep: crate::value::layout::StructuralDependency,
        ctor_dep: crate::value::layout::StructuralDependency,
    ) {
        let _ = self.array_species_pristine.set((proto_dep, ctor_dep));
    }

    #[inline(always)]
    pub(crate) fn array_species_pristine_cached(&self) -> Option<bool> {
        if self
            .array_species_pristine
            .get()
            .is_some_and(|(proto, ctor)| proto.is_valid() && ctor.is_valid())
        {
            return Some(true);
        }
        if !self.array_species_revalidated_armed.get() {
            return None;
        }
        self.check_revalidated_array_species_pristine()
    }

    #[cold]
    #[inline(never)]
    fn check_revalidated_array_species_pristine(&self) -> Option<bool> {
        match &*self.array_species_revalidated.borrow() {
            ArraySpeciesPristineState::Armed(proto, ctor, pristine)
                if proto.is_valid() && ctor.is_valid() =>
            {
                Some(*pristine)
            }
            _ => {
                self.array_species_revalidated_armed.set(false);
                None
            }
        }
    }

    #[inline(always)]
    pub(crate) fn array_species_pristine_is_unstable(&self) -> bool {
        self.array_species_unstable.get()
    }

    /// Cold re-arm for `(%Array.prototype%, %Array%)` species sentinel after a
    /// live semantic check. Latches `Unstable` once either object leaves
    /// `prototype_values_stable()` so repeated checks skip `enter_prototype_mode()`.
    #[cold]
    #[inline(never)]
    pub(crate) fn rearm_array_species_pristine(&self, prototype: &ObjectRef, is_pristine: bool) {
        let Some(ctor) = self.intrinsic_constructor(super::IntrinsicConstructor::Array) else {
            *self.array_species_revalidated.borrow_mut() = ArraySpeciesPristineState::Unstable;
            self.array_species_revalidated_armed.set(false);
            self.array_species_unstable.set(true);
            return;
        };
        let proto_stable =
            prototype.with_named(crate::value::layout::NamedStore::prototype_values_stable);
        let ctor_stable = ctor.with_named(|store| {
            store.is_some_and(crate::value::layout::NamedStore::prototype_values_stable)
        });
        if proto_stable
            && ctor_stable
            && let (Some(proto_dep), Some(ctor_dep)) = (
                crate::Prototype::Object(prototype.clone())
                    .enter_prototype_mode()
                    .and_then(|state| state.token()),
                crate::Prototype::Function(ctor)
                    .enter_prototype_mode()
                    .and_then(|state| state.token()),
            )
        {
            *self.array_species_revalidated.borrow_mut() =
                ArraySpeciesPristineState::Armed(proto_dep, ctor_dep, is_pristine);
            self.array_species_revalidated_armed.set(true);
        } else {
            *self.array_species_revalidated.borrow_mut() = ArraySpeciesPristineState::Unstable;
            self.array_species_revalidated_armed.set(false);
            self.array_species_unstable.set(true);
        }
    }

    pub(crate) fn cached_direct_eval_bytecode(
        &self,
        source: &JsString,
        context: &EvalParseContext,
    ) -> Option<Rc<Bytecode>> {
        self.direct_eval_cache.borrow().lookup(source, context)
    }

    pub(crate) fn cache_direct_eval_bytecode(
        &self,
        source: JsString,
        context: EvalParseContext,
        bytecode: Rc<Bytecode>,
    ) {
        self.direct_eval_cache
            .borrow_mut()
            .insert(source, context, bytecode);
    }

    #[cfg(test)]
    pub(crate) fn direct_eval_cache_len(&self) -> usize {
        self.direct_eval_cache.borrow().len()
    }

    #[inline(always)]
    pub(crate) fn is_binding_cell(&self, name: &str, cell: &BindingCell) -> bool {
        let tag = cell.realm_binding_tag();
        if tag == 0 {
            debug_assert!(!self.is_binding_cell_slow(name, cell));
            return false;
        }
        if tag == self.realm_binding_tag()
            && !self.group.has_foreign_realms()
            && cell.metadata().name == name
        {
            debug_assert!(self.is_binding_cell_slow(name, cell));
            return true;
        }
        self.is_binding_cell_slow(name, cell)
    }

    #[cold]
    #[inline(never)]
    fn is_binding_cell_slow(&self, name: &str, cell: &BindingCell) -> bool {
        self.bindings.cell(name).is_some_and(|candidate| {
            candidate.metadata().kind != crate::binding::BindingKind::Lexical
                && candidate.ptr_eq(cell)
        })
    }

    pub(crate) fn visit_gc_edges(&self, visitor: &mut crate::gc::GcVisitor<'_>) {
        visitor.visit_dynamic_bindings(&self.bindings);
        if let Some(proto) = self.object_prototype.get() {
            visitor.visit_object(proto);
        }
        if let Some(proto) = self.array_prototype.get() {
            visitor.visit_object(proto);
        }
        if let Some(seed) = self.array_named_seed.get() {
            visitor.visit_named_storage(seed);
        }
        if let Some(proto) = self.string_prototype.get() {
            visitor.visit_object(proto);
        }
        if let Some(layout) = self.string_wrapper_layout.get() {
            layout.visit_gc_edges(visitor);
        }
        if let Some(proto) = self.number_prototype.get() {
            visitor.visit_object(proto);
        }
        for cell in &self.other_primitive_prototypes {
            if let Some(proto) = cell.get() {
                visitor.visit_object(proto);
            }
        }
        for cell in &self.constructors {
            if let Some(proto) = cell.get() {
                visitor.visit_object(proto);
            }
        }
        for cell in &self.realm_prototypes {
            if let Some(proto) = cell.get() {
                visitor.visit_object(proto);
            }
        }
        if let Some(registry) = self.symbol_registry.get() {
            visitor.visit_object(registry);
        }
        if let Some(symbols) = self.well_known_symbols.get() {
            for symbol in symbols {
                visitor.visit_object(symbol);
            }
        }
        if let Some(global) = &self.global_this {
            visitor.visit_object(global);
        }
        if let Ok(intrinsics) = self.function_intrinsics.try_borrow() {
            if let Some(proto) = &intrinsics.function_prototype {
                visitor.visit_prototype(proto);
            }
            if let Some(ctor) = &intrinsics.function_constructor {
                visitor.visit_function(ctor);
            }
            if let Some(throw_te) = &intrinsics.throw_type_error {
                visitor.visit_function(throw_te);
            }
            if let Some(values) = &intrinsics.array_proto_values {
                visitor.visit_function(values);
            }
            if let Some(to_string) = &intrinsics.array_proto_to_string {
                visitor.visit_function(to_string);
            }
            for error in intrinsics.errors.iter().flatten() {
                visitor.visit_function(&error.constructor);
                visitor.visit_object(&error.prototype);
            }
            for ctor in intrinsics.intrinsic_constructors.iter().flatten() {
                visitor.visit_function(ctor);
            }
            for seed in intrinsics.function_named_seeds.iter().flatten() {
                seed.visit_gc_edges(visitor);
            }
        }
        if let Ok(eval_cache) = self.direct_eval_cache.try_borrow() {
            eval_cache.visit_gc_edges(visitor);
        }
    }

    /// Empties this realm's global environment (global object own properties
    /// and global declarative/lexical bindings) and realm-owned runtime caches
    /// during orphan teardown (`live_services == 0`). Preserves intrinsic
    /// prototypes and `function_intrinsics` so host-held values and functions
    /// keep their prototype chains and can still run against the torn-down
    /// realm.
    pub(crate) fn teardown_global_environment(&self, pending: &mut Vec<Value>) {
        self.global_teardown_done.set(true);
        self.bindings.clear_and_invalidate(pending);
        self.global_object_addr.set(0);
        self.math_object_addr.set(0);
        if let Some(global) = &self.global_this {
            global.mark_lazy_builtins(false);
            global.clear_own_properties_preserving_prototype(pending);
        }
        if let Ok(mut layouts) = self.arguments_layouts.try_borrow_mut() {
            layouts.clear();
        }
        if let Ok(mut eval_cache) = self.direct_eval_cache.try_borrow_mut() {
            eval_cache.clear();
        }
        if let Ok(mut regexps) = self.regexp_programs.try_borrow_mut() {
            *regexps = crate::regexp::ProgramCache::default();
        }
        if let Ok(mut root) = self.root_creation.try_borrow_mut() {
            *root = std::rc::Weak::new();
        }
        if let Ok(mut intrinsics) = self.function_intrinsics.try_borrow_mut() {
            for slot in &mut intrinsics.function_named_seeds {
                if let Some(mut seed) = slot.take() {
                    seed.defer_children(pending);
                }
            }
        }
    }

    pub(crate) fn clear_cycle_edges(&self, pending: &mut Vec<Value>) {
        self.pending_lazy_mask.set(0);
        self.teardown_global_environment(pending);
        if let Ok(mut intrinsics) = self.function_intrinsics.try_borrow_mut() {
            *intrinsics = RealmFunctionIntrinsics::default();
        }
    }
}

impl fmt::Debug for RealmState {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("RealmState")
            .field("bindings", &self.bindings.snapshot())
            .finish_non_exhaustive()
    }
}

pub(crate) type Realm = Rc<RealmState>;

/// A realm for an independent root, with its own atom domain.
#[cfg(test)]
pub(crate) fn new_realm(bindings: HashMap<String, Value>) -> Realm {
    new_realm_sharing_atoms(bindings, AtomDomain::new())
}

/// A realm that exchanges objects with code using `atoms`, and so shares it.
pub(crate) fn new_realm_sharing_atoms(
    bindings: HashMap<String, Value>,
    atoms: AtomDomain,
) -> Realm {
    let realm = Rc::new(RealmState::new(bindings, atoms));
    let _ = realm.self_weak.set(Rc::downgrade(&realm));
    realm.group.register(&realm);
    realm.atoms().gc().register_realm(&realm);
    realm
}
