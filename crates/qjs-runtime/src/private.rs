//! Private class names (`#x`), their per-class-evaluation identities, and the
//! per-object storage that backs private fields, methods, and accessors.
//!
//! Private names are not ordinary properties: they live in a side table keyed
//! by a unique [`PrivateName`] identity created fresh on every evaluation of a
//! class definition. A [`PrivateEnvironment`] maps the source-level name text
//! (without the `#`) to the identity and, for methods/accessors, the bound
//! function values shared by every instance of the class. Member access is
//! resolved lexically through a function's creation context. Class prototypes
//! also attach the environment for instance-element initialization; home objects
//! separately supply super-property semantics.

use std::{cell::RefCell, rc::Rc};

use crate::{ObjectRef, Value};

/// Compares names without calling out for one of ordinary length.
#[inline(always)]
fn same_name(a: &str, b: &str) -> bool {
    if a.len() != b.len() {
        return false;
    }
    if a.len() > 16 {
        return a == b;
    }
    a.bytes().zip(b.bytes()).all(|(a, b)| a == b)
}

/// A unique private-name identity. Two [`PrivateName`]s are equal only when
/// they share the same allocation, so each class evaluation produces distinct
/// identities even for the same source text.
#[derive(Clone)]
pub(crate) struct PrivateName {
    inner: Rc<PrivateNameData>,
}

struct PrivateNameData {
    /// Source name without the leading `#`, used only for diagnostics.
    name: String,
}

impl PrivateName {
    pub(crate) fn new(name: &str) -> Self {
        Self {
            inner: Rc::new(PrivateNameData {
                name: name.to_owned(),
            }),
        }
    }

    pub(crate) fn description(&self) -> &str {
        &self.inner.name
    }

    pub(crate) fn same(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.inner, &other.inner)
    }
}

/// What a private name maps to within a class: an instance field placeholder, a
/// shared method, or a shared accessor pair. Fields are installed per instance
/// during field initialization; methods and accessors are shared across all
/// instances and only branded onto each instance.
#[derive(Clone)]
pub(crate) enum PrivateKind {
    /// An instance or static field. The value is stored per object.
    Field,
    /// A shared method function value, boxed so the enum stays small.
    Method(Box<Value>),
    /// A shared accessor pair, boxed so the field/method variants stay small.
    Accessor(Box<PrivateAccessor>),
}

/// The getter and setter function values for a private accessor.
#[derive(Clone)]
pub(crate) struct PrivateAccessor {
    pub(crate) get: Option<Value>,
    pub(crate) set: Option<Value>,
}

/// A binding declared by a class for one private name: its identity and kind.
#[derive(Clone)]
pub(crate) struct PrivateBinding {
    pub(crate) id: PrivateName,
    pub(crate) kind: PrivateKind,
    pub(crate) type_error_prototype: Option<ObjectRef>,
}

/// The set of private names declared by one class evaluation, keyed by source
/// text. Shared (via `Rc`) by the class prototype, the constructor, and every
/// method/field/constructor function so a `#x` reference resolves to the same
/// identity. Accessor halves declared separately merge into one binding.
#[derive(Clone)]
pub(crate) struct PrivateEnvironment {
    bindings: Rc<RefCell<Vec<(String, PrivateBinding)>>>,
    /// The lexically enclosing class's private environment, so a member body
    /// inside a nested class can resolve a private name declared by an outer
    /// class. Resolution walks this chain outward.
    outer: Option<Rc<PrivateEnvironment>>,
    type_error_prototype: Option<ObjectRef>,
}

impl PrivateEnvironment {
    pub(crate) fn same(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.bindings, &other.bindings)
    }

    /// Creates a private environment nested inside `outer`, so unresolved names
    /// fall through to the enclosing class.
    pub(crate) fn with_outer(
        outer: Option<PrivateEnvironment>,
        type_error_prototype: Option<ObjectRef>,
    ) -> Self {
        Self {
            bindings: Rc::new(RefCell::new(Vec::new())),
            outer: outer.map(Rc::new),
            type_error_prototype,
        }
    }

    /// Declares a fresh private-name identity for `name`, returning it. A field,
    /// method, or the first half of an accessor pair creates a new binding.
    pub(crate) fn declare_field(&self, name: &str) -> PrivateName {
        if let Some(id) = self.local_id(name) {
            return id;
        }
        let id = PrivateName::new(name);
        self.bindings.borrow_mut().push((
            name.to_owned(),
            PrivateBinding {
                id: id.clone(),
                kind: PrivateKind::Field,
                type_error_prototype: self.type_error_prototype.clone(),
            },
        ));
        id
    }

    /// Predeclares a private name before class element evaluation has built the
    /// final field/method/accessor metadata.
    pub(crate) fn declare_placeholder(&self, name: &str) -> PrivateName {
        self.declare_field(name)
    }

    /// Declares a shared method binding, returning its identity.
    pub(crate) fn declare_method(&self, name: &str, function: Value) -> PrivateName {
        if let Some(id) =
            self.replace_local_kind(name, PrivateKind::Method(Box::new(function.clone())))
        {
            return id;
        }
        let id = PrivateName::new(name);
        self.bindings.borrow_mut().push((
            name.to_owned(),
            PrivateBinding {
                id: id.clone(),
                kind: PrivateKind::Method(Box::new(function)),
                type_error_prototype: self.type_error_prototype.clone(),
            },
        ));
        id
    }

    /// Declares or extends a shared accessor binding for `name`. A getter and a
    /// setter for the same name (already verified to be a legal pair by the
    /// parser) merge into a single binding sharing one identity.
    pub(crate) fn declare_accessor(
        &self,
        name: &str,
        get: Option<Value>,
        set: Option<Value>,
    ) -> PrivateName {
        let mut bindings = self.bindings.borrow_mut();
        if let Some((_, binding)) = bindings.iter_mut().find(|(existing, binding)| {
            existing == name
                && matches!(binding.kind, PrivateKind::Accessor(_) | PrivateKind::Field)
        }) {
            match &mut binding.kind {
                PrivateKind::Accessor(accessor) => {
                    if get.is_some() {
                        accessor.get = get;
                    }
                    if set.is_some() {
                        accessor.set = set;
                    }
                }
                PrivateKind::Field => {
                    binding.kind = PrivateKind::Accessor(Box::new(PrivateAccessor { get, set }));
                }
                PrivateKind::Method(_) => unreachable!("parser rejects private duplicate names"),
            }
            return binding.id.clone();
        }
        let id = PrivateName::new(name);
        bindings.push((
            name.to_owned(),
            PrivateBinding {
                id: id.clone(),
                kind: PrivateKind::Accessor(Box::new(PrivateAccessor { get, set })),
                type_error_prototype: self.type_error_prototype.clone(),
            },
        ));
        id
    }

    fn local_id(&self, name: &str) -> Option<PrivateName> {
        self.bindings
            .borrow()
            .iter()
            .find(|(existing, _)| existing == name)
            .map(|(_, binding)| binding.id.clone())
    }

    fn replace_local_kind(&self, name: &str, kind: PrivateKind) -> Option<PrivateName> {
        let mut bindings = self.bindings.borrow_mut();
        let (_, binding) = bindings.iter_mut().find(|(existing, _)| existing == name)?;
        binding.kind = kind;
        Some(binding.id.clone())
    }

    /// Resolves a private-name reference by source text to its binding, walking
    /// outward through enclosing class environments.
    pub(crate) fn resolve(&self, name: &str) -> Option<PrivateBinding> {
        let mut current = Some(self);
        while let Some(env) = current {
            if let Some(binding) = env
                .bindings
                .borrow()
                .iter()
                .find(|(existing, _)| existing == name)
                .map(|(_, binding)| binding.clone())
            {
                return Some(binding);
            }
            current = env.outer.as_deref();
        }
        None
    }

    /// Reads the binding that [`Self::resolve`] finds.
    #[inline]
    pub(crate) fn with_binding<R>(
        &self,
        name: &str,
        read: impl FnOnce(&PrivateBinding) -> R,
    ) -> Option<R> {
        let mut environment = self;
        loop {
            let bindings = environment.bindings.borrow();
            if let Some((_, binding)) = bindings.iter().find(|(known, _)| same_name(known, name)) {
                return Some(read(binding));
            }
            drop(bindings);
            environment = environment.outer.as_deref()?;
        }
    }

    pub(crate) fn visible_names(&self) -> Vec<String> {
        let mut chain = Vec::new();
        let mut current = Some(self);
        while let Some(env) = current {
            chain.push(env);
            current = env.outer.as_deref();
        }
        let mut names = Vec::new();
        for env in chain.into_iter().rev() {
            for (name, _) in env.bindings.borrow().iter() {
                if !names.iter().any(|existing| existing == name) {
                    names.push(name.clone());
                }
            }
        }
        names
    }

    fn defer_own_bindings(&mut self, pending: &mut Vec<Value>) {
        if Rc::strong_count(&self.bindings) == 1 {
            clear_private_bindings_cycle_edges(&self.bindings, pending);
        }
        if let Some(proto) = self.type_error_prototype.take() {
            crate::value::teardown::defer_object_if_last(proto, pending);
        }
    }

    pub(crate) fn release_into(mut self, pending: &mut Vec<Value>) {
        self.defer_own_bindings(pending);
        let mut current = self.outer.take();
        while let Some(rc) = current {
            let Ok(mut env) = Rc::try_unwrap(rc) else {
                break;
            };
            env.defer_own_bindings(pending);
            current = env.outer.take();
        }
    }
}

impl Drop for PrivateEnvironment {
    fn drop(&mut self) {
        let has_unique_outer = self
            .outer
            .as_ref()
            .is_some_and(|outer| Rc::strong_count(outer) == 1);
        let has_unique_bindings = Rc::strong_count(&self.bindings) == 1
            && self
                .bindings
                .try_borrow()
                .is_ok_and(|list| !list.is_empty());
        if !has_unique_outer && !has_unique_bindings {
            return;
        }
        self.drop_iterative();
    }
}

impl PrivateEnvironment {
    #[cold]
    #[inline(never)]
    fn drop_iterative(&mut self) {
        let mut pending = Vec::new();
        self.defer_own_bindings(&mut pending);
        let mut current = self.outer.take();
        while let Some(rc) = current {
            let Ok(mut env) = Rc::try_unwrap(rc) else {
                break;
            };
            env.defer_own_bindings(&mut pending);
            current = env.outer.take();
        }
        if !pending.is_empty() {
            crate::value::teardown::release(pending);
        }
    }
}

/// The private-name state carried by a class constructor or prototype: the
/// per-object brand/field storage, and the private environment its members
/// resolve `#x` references through. Combined behind one allocation so adding
/// private-name support keeps the inline `Function`/`ObjectRef` size unchanged.
#[derive(Default)]
pub(crate) struct PrivateState {
    pub(crate) storage: Option<PrivateStorage>,
    pub(crate) environment: Option<PrivateEnvironment>,
}

impl PrivateState {
    pub(crate) fn defer_children(&mut self, pending: &mut Vec<Value>) {
        if let Some(storage) = self.storage.take() {
            storage.release_into(pending);
        }
        if let Some(environment) = self.environment.take() {
            environment.release_into(pending);
        }
    }
}

/// Per-object private storage: the names branded onto the object, each with its
/// stored field value (methods/accessors are branded with no per-object value).
/// Brand presence is what `#x in obj` and access checks test.
#[derive(Clone)]
pub(crate) struct PrivateStorage {
    slots: Rc<RefCell<Vec<PrivateSlot>>>,
}

struct PrivateSlot {
    id: PrivateName,
    /// The field value for a field slot; `None` for a method/accessor brand.
    value: Option<Value>,
}

impl PrivateStorage {
    pub(crate) fn new() -> Self {
        Self {
            slots: Rc::new(RefCell::new(Vec::new())),
        }
    }

    /// Reports whether the object carries a brand or field for `id`.
    pub(crate) fn has(&self, id: &PrivateName) -> bool {
        self.slots.borrow().iter().any(|slot| slot.id.same(id))
    }

    /// Brands the object with a method/accessor private name (no stored value).
    /// Returns `false` when that private name is already present.
    pub(crate) fn add_brand(&self, id: PrivateName) -> bool {
        if self.has(&id) {
            return false;
        }
        self.slots
            .borrow_mut()
            .push(PrivateSlot { id, value: None });
        true
    }

    /// Installs an instance/static private field value. Returns `false` when a
    /// field of that identity is already present (a re-initialization, which
    /// the field installation path treats as an error).
    pub(crate) fn add_field(&self, id: PrivateName, value: Value) -> bool {
        if self.has(&id) {
            return false;
        }
        self.slots.borrow_mut().push(PrivateSlot {
            id,
            value: Some(value),
        });
        true
    }

    /// Reads a stored field value. Returns `None` when the slot is absent or is
    /// a method/accessor brand (which has no stored value).
    pub(crate) fn get_field(&self, id: &PrivateName) -> Option<Value> {
        self.slots
            .borrow()
            .iter()
            .find(|slot| slot.id.same(id))
            .and_then(|slot| slot.value.clone())
    }

    /// Writes a stored field value. Returns `false` when no field slot exists.
    pub(crate) fn set_field(&self, id: &PrivateName, value: Value) -> bool {
        let mut slots = self.slots.borrow_mut();
        let Some(stored) = slots
            .iter_mut()
            .find(|slot| slot.id.same(id))
            .and_then(|slot| slot.value.as_mut())
        else {
            return false;
        };
        let previous = std::mem::replace(stored, value);
        // Releasing the old value can free objects; no borrow may be open then.
        drop(slots);
        drop(previous);
        true
    }

    /// Drops this reference; when it was the last, the stored values go onto
    /// `pending` first.
    pub(crate) fn release_into(self, pending: &mut Vec<Value>) {
        let Some(slots) = Rc::into_inner(self.slots) else {
            return;
        };
        for mut slot in slots.into_inner() {
            if let Some(mut value) = slot.value.take() {
                crate::value::teardown::defer_if_last(&mut value, pending);
            }
        }
    }

    pub(crate) fn address(&self) -> usize {
        Rc::as_ptr(&self.slots) as usize
    }

    pub(crate) fn strong_count(&self) -> usize {
        Rc::strong_count(&self.slots)
    }

    pub(crate) fn visit_gc_edges(&self, visitor: &mut crate::gc::GcVisitor<'_>) {
        if let Ok(slots) = self.slots.try_borrow() {
            for slot in slots.iter() {
                if let Some(value) = &slot.value {
                    visitor.visit_value(value);
                }
            }
        }
    }

    pub(crate) fn clear_cycle_edges(&self, pending: &mut Vec<Value>) {
        if let Ok(mut slots) = self.slots.try_borrow_mut() {
            for mut slot in slots.drain(..) {
                if let Some(mut value) = slot.value.take() {
                    crate::value::teardown::defer_if_last(&mut value, pending);
                }
            }
        }
    }
}

impl PrivateEnvironment {
    pub(crate) fn bindings_rc(&self) -> &Rc<RefCell<Vec<(String, PrivateBinding)>>> {
        &self.bindings
    }

    pub(crate) fn outer_rc(&self) -> Option<&Rc<PrivateEnvironment>> {
        self.outer.as_ref()
    }

    pub(crate) fn type_error_prototype(&self) -> Option<&ObjectRef> {
        self.type_error_prototype.as_ref()
    }
}

pub(crate) fn visit_private_bindings_gc_edges(
    bindings: &RefCell<Vec<(String, PrivateBinding)>>,
    visitor: &mut crate::gc::GcVisitor<'_>,
) {
    if let Ok(list) = bindings.try_borrow() {
        for (_, binding) in list.iter() {
            if let Some(proto) = &binding.type_error_prototype {
                visitor.visit_object(proto);
            }
            match &binding.kind {
                PrivateKind::Field => {}
                PrivateKind::Method(method) => visitor.visit_value(method),
                PrivateKind::Accessor(accessor) => {
                    if let Some(get) = &accessor.get {
                        visitor.visit_value(get);
                    }
                    if let Some(set) = &accessor.set {
                        visitor.visit_value(set);
                    }
                }
            }
        }
    }
}

pub(crate) fn clear_private_bindings_cycle_edges(
    bindings: &RefCell<Vec<(String, PrivateBinding)>>,
    pending: &mut Vec<Value>,
) {
    if let Ok(mut list) = bindings.try_borrow_mut() {
        for (_, mut binding) in list.drain(..) {
            match &mut binding.kind {
                PrivateKind::Field => {}
                PrivateKind::Method(method) => {
                    crate::value::teardown::defer_if_last(method, pending);
                }
                PrivateKind::Accessor(accessor) => {
                    if let Some(get) = &mut accessor.get {
                        crate::value::teardown::defer_if_last(get, pending);
                    }
                    if let Some(set) = &mut accessor.set {
                        crate::value::teardown::defer_if_last(set, pending);
                    }
                }
            }
        }
    }
}
