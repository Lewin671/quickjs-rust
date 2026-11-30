//! Safe-Rust Bacon-Rajan trial-deletion backup cycle collector and ephemeron solver.
//!
//! Reference counting (`Rc`) reclaims acyclic values immediately on last-owner drop.
//! Cycle-capable heap allocations register non-owning `Weak` handles in [`GcWeakLists`]
//! on [`AtomDomain`]. At explicit GC calls (`Runtime::collect_garbage`, `$262.gc()`)
//! or quiescent job boundaries once allocation debt exceeds [`AUTO_GC_DEBT_THRESHOLD`]:
//!
//! 1. Live registered roots are upgraded and transitively expanded across all
//!    shared `Rc` edges into a deduplicated snapshot, recording
//!    `trial_count = strong_count - 1`.
//! 2. Physical owning edges (including conditional `WeakMap` entry values)
//!    decrement target `trial_count`s.
//! 3. Nodes with `trial_count > 0` are externally rooted (Rust stack locals,
//!    host `Value`s, `kept_alive`, active `Realm`s, queued jobs).
//! 4. Strong semantic edges and linear-time `WeakMap` ephemeron waiters mark all
//!    reachable nodes in $O(V + E)$ time.
//! 5. Unmarked nodes are unreachable garbage cycles: dead `WeakMap` entries are
//!    swept, outgoing edges on all unmarked nodes are severed while pinned by
//!    the snapshot, and the snapshot is released iteratively.
//! 6. Dead `WeakSet` entries and `FinalizationRegistry` cells are swept, queuing
//!    `PromiseJob::FinalizationCleanup` jobs for live registries without running
//!    JS synchronously inside collection.

use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, VecDeque},
    rc::Rc,
};

use crate::{
    ArrayRef, Function, MapRef, ObjectRef, Prototype, SetRef, Value,
    binding::{BindingCell, ScopeLease, VarHolder},
    context::{CallOwner, CreationContext, RuntimeGroup},
    function::{FunctionWeakRef, InstanceElementInitializer, LazyArguments, NativeCaptures},
    private::{
        PrivateBinding, PrivateEnvironment, PrivateState, PrivateStorage,
        clear_private_bindings_cycle_edges, visit_private_bindings_gc_edges,
    },
    promise::PromiseJob,
    proxy::{ProxyRef, ProxyWeakRef},
    value::{
        AccessorState, ArrayWeakRef, IteratorHelperSlots, MapWeakRef, ObjectWeakRef, Property,
        SetWeakRef, layout::NamedStorage, teardown,
    },
};

pub(crate) const AUTO_GC_DEBT_THRESHOLD: usize = 32_768;
const INITIAL_PRUNE_THRESHOLD: usize = 4_096;

struct WeakBucket<W> {
    items: Vec<W>,
    prune_at: usize,
}

impl<W> Default for WeakBucket<W> {
    fn default() -> Self {
        Self {
            items: Vec::new(),
            prune_at: INITIAL_PRUNE_THRESHOLD,
        }
    }
}

impl<W> WeakBucket<W> {
    #[inline]
    fn push(&mut self, item: W, can_prune: bool, mut is_alive: impl FnMut(&W) -> bool) {
        if can_prune && self.items.len() >= self.prune_at {
            self.items.retain(&mut is_alive);
            self.prune_at = self
                .items
                .len()
                .saturating_mul(2)
                .max(INITIAL_PRUNE_THRESHOLD);
        }
        self.items.push(item);
    }
}

#[derive(Default)]
pub(crate) struct GcWeakLists {
    busy: Cell<bool>,
    allocation_debt: Cell<usize>,
    objects: RefCell<WeakBucket<ObjectWeakRef>>,
    arrays: RefCell<WeakBucket<ArrayWeakRef>>,
    functions: RefCell<WeakBucket<FunctionWeakRef>>,
    proxies: RefCell<WeakBucket<ProxyWeakRef>>,
    maps: RefCell<WeakBucket<MapWeakRef>>,
    sets: RefCell<WeakBucket<SetWeakRef>>,
    weak_maps: RefCell<WeakBucket<ObjectWeakRef>>,
    weak_sets: RefCell<WeakBucket<ObjectWeakRef>>,
    finalization_registries: RefCell<WeakBucket<ObjectWeakRef>>,
}

impl GcWeakLists {
    #[inline]
    fn bump_debt(&self) {
        if !self.busy.get() {
            self.allocation_debt
                .set(self.allocation_debt.get().saturating_add(1));
        }
    }

    #[inline]
    pub(crate) fn allocation_debt(&self) -> usize {
        self.allocation_debt.get()
    }

    #[inline]
    pub(crate) fn register_object(&self, object: &ObjectRef) {
        let can_prune = !self.busy.get();
        self.bump_debt();
        self.objects
            .borrow_mut()
            .push(object.downgrade(), can_prune, ObjectWeakRef::is_alive);
    }

    #[inline]
    pub(crate) fn register_array(&self, array: &ArrayRef) {
        let can_prune = !self.busy.get();
        self.bump_debt();
        self.arrays
            .borrow_mut()
            .push(array.downgrade(), can_prune, ArrayWeakRef::is_alive);
    }

    #[inline]
    pub(crate) fn register_function(&self, function: &Function) {
        let can_prune = !self.busy.get();
        self.bump_debt();
        self.functions.borrow_mut().push(
            function.downgrade(),
            can_prune,
            FunctionWeakRef::is_alive,
        );
    }

    #[inline]
    pub(crate) fn register_proxy(&self, proxy: &ProxyRef) {
        let can_prune = !self.busy.get();
        self.bump_debt();
        self.proxies
            .borrow_mut()
            .push(proxy.downgrade(), can_prune, ProxyWeakRef::is_alive);
    }

    #[inline]
    pub(crate) fn register_map(&self, map: &MapRef) {
        let can_prune = !self.busy.get();
        self.bump_debt();
        self.maps
            .borrow_mut()
            .push(map.downgrade(), can_prune, MapWeakRef::is_alive);
    }

    #[inline]
    pub(crate) fn register_set(&self, set: &SetRef) {
        let can_prune = !self.busy.get();
        self.bump_debt();
        self.sets
            .borrow_mut()
            .push(set.downgrade(), can_prune, SetWeakRef::is_alive);
    }

    pub(crate) fn register_weak_map(&self, object: &ObjectRef) {
        let can_prune = !self.busy.get();
        self.weak_maps
            .borrow_mut()
            .push(object.downgrade(), can_prune, ObjectWeakRef::is_alive);
    }

    pub(crate) fn register_weak_set(&self, object: &ObjectRef) {
        let can_prune = !self.busy.get();
        self.weak_sets
            .borrow_mut()
            .push(object.downgrade(), can_prune, ObjectWeakRef::is_alive);
    }

    pub(crate) fn register_finalization_registry(&self, object: &ObjectRef) {
        let can_prune = !self.busy.get();
        self.finalization_registries.borrow_mut().push(
            object.downgrade(),
            can_prune,
            ObjectWeakRef::is_alive,
        );
    }
}

struct BusyGuard<'a>(&'a Cell<bool>);

impl Drop for BusyGuard<'_> {
    fn drop(&mut self) {
        self.0.set(false);
    }
}

#[derive(Clone)]
enum GcNode {
    Object(ObjectRef),
    Array(ArrayRef),
    Function(Function),
    Proxy(ProxyRef),
    Map(MapRef),
    Set(SetRef),
    BindingCell(BindingCell),
    Accessor(Rc<AccessorState>),
    NamedStorage(Rc<NamedStorage>),
    SharedPrototype(Rc<Prototype>),
    ScopeLease(Rc<ScopeLease>),
    VarHolder(Rc<VarHolder>),
    CallOwner(Rc<CallOwner>),
    CreationContext(Rc<CreationContext>),
    NativeCaptures(Rc<NativeCaptures>),
    InstanceElements(Rc<Vec<InstanceElementInitializer>>),
    PrivateStorage(PrivateStorage),
    PrivateEnvOuter(Rc<PrivateEnvironment>),
    PrivateEnvBindings(Rc<RefCell<Vec<(String, PrivateBinding)>>>),
    IteratorHelper(Rc<IteratorHelperSlots>),
    LazyArguments(Rc<LazyArguments>),
}

impl GcNode {
    #[inline]
    fn identity(&self) -> (u8, usize) {
        match self {
            Self::Object(v) => (1, v.address()),
            Self::Array(v) => (2, v.address()),
            Self::Function(v) => (3, v.address()),
            Self::Proxy(v) => (4, v.address()),
            Self::Map(v) => (5, v.address()),
            Self::Set(v) => (6, v.address()),
            Self::BindingCell(v) => (7, v.address()),
            Self::Accessor(v) => (8, Rc::as_ptr(v) as usize),
            Self::NamedStorage(v) => (9, Rc::as_ptr(v) as usize),
            Self::SharedPrototype(v) => (10, Rc::as_ptr(v) as usize),
            Self::ScopeLease(v) => (11, Rc::as_ptr(v) as usize),
            Self::VarHolder(v) => (12, Rc::as_ptr(v) as usize),
            Self::CallOwner(v) => (13, Rc::as_ptr(v) as usize),
            Self::CreationContext(v) => (14, Rc::as_ptr(v) as usize),
            Self::NativeCaptures(v) => (15, Rc::as_ptr(v) as usize),
            Self::InstanceElements(v) => (16, Rc::as_ptr(v) as usize),
            Self::PrivateStorage(v) => (17, v.address()),
            Self::PrivateEnvOuter(v) => (18, Rc::as_ptr(v) as usize),
            Self::PrivateEnvBindings(v) => (19, Rc::as_ptr(v) as usize),
            Self::IteratorHelper(v) => (20, Rc::as_ptr(v) as usize),
            Self::LazyArguments(v) => (21, Rc::as_ptr(v) as usize),
        }
    }

    #[inline]
    fn strong_count(&self) -> usize {
        match self {
            Self::Object(v) => v.strong_count(),
            Self::Array(v) => v.strong_count(),
            Self::Function(v) => v.strong_count(),
            Self::Proxy(v) => v.strong_count(),
            Self::Map(v) => v.strong_count(),
            Self::Set(v) => v.strong_count(),
            Self::BindingCell(v) => v.strong_count(),
            Self::Accessor(v) => Rc::strong_count(v),
            Self::NamedStorage(v) => Rc::strong_count(v),
            Self::SharedPrototype(v) => Rc::strong_count(v),
            Self::ScopeLease(v) => Rc::strong_count(v),
            Self::VarHolder(v) => Rc::strong_count(v),
            Self::CallOwner(v) => Rc::strong_count(v),
            Self::CreationContext(v) => Rc::strong_count(v),
            Self::NativeCaptures(v) => Rc::strong_count(v),
            Self::InstanceElements(v) => Rc::strong_count(v),
            Self::PrivateStorage(v) => v.strong_count(),
            Self::PrivateEnvOuter(v) => Rc::strong_count(v),
            Self::PrivateEnvBindings(v) => Rc::strong_count(v),
            Self::IteratorHelper(v) => Rc::strong_count(v),
            Self::LazyArguments(v) => Rc::strong_count(v),
        }
    }

    #[inline]
    fn is_primary(&self) -> bool {
        matches!(
            self,
            Self::Object(_)
                | Self::Array(_)
                | Self::Function(_)
                | Self::Proxy(_)
                | Self::Map(_)
                | Self::Set(_)
                | Self::BindingCell(_)
        )
    }

    fn visit_edges(&self, visitor: &mut GcVisitor<'_>) {
        match self {
            Self::Object(v) => v.visit_gc_edges(visitor),
            Self::Array(v) => v.visit_gc_edges(visitor),
            Self::Function(v) => v.visit_gc_edges(visitor),
            Self::Proxy(v) => v.visit_gc_edges(visitor),
            Self::Map(v) => v.visit_gc_edges(visitor),
            Self::Set(v) => v.visit_gc_edges(visitor),
            Self::BindingCell(v) => v.visit_gc_edges(visitor),
            Self::Accessor(v) => v.visit_gc_edges(visitor),
            Self::NamedStorage(v) => v.visit_gc_edges(visitor),
            Self::SharedPrototype(v) => visitor.visit_prototype(v),
            Self::ScopeLease(v) => v.visit_gc_edges(visitor),
            Self::VarHolder(v) => v.visit_gc_edges(visitor),
            Self::CallOwner(v) => v.visit_gc_edges(visitor),
            Self::CreationContext(v) => v.visit_gc_edges(visitor),
            Self::NativeCaptures(v) => v.visit_gc_edges(visitor),
            Self::InstanceElements(v) => {
                InstanceElementInitializer::visit_slice_gc_edges(v, visitor)
            }
            Self::PrivateStorage(v) => v.visit_gc_edges(visitor),
            Self::PrivateEnvOuter(v) => visitor.visit_private_environment(v),
            Self::PrivateEnvBindings(v) => visit_private_bindings_gc_edges(v, visitor),
            Self::IteratorHelper(v) => v.visit_gc_edges(visitor),
            Self::LazyArguments(v) => v.visit_gc_edges(visitor),
        }
    }

    fn clear_cycle_edges(&self, pending: &mut Vec<Value>) {
        match self {
            Self::Object(v) => v.clear_cycle_edges(pending),
            Self::Array(v) => v.clear_cycle_edges(pending),
            Self::Function(v) => v.clear_cycle_edges(pending),
            Self::Proxy(v) => v.clear_cycle_edges(pending),
            Self::Map(v) => v.clear_cycle_edges(pending),
            Self::Set(v) => v.clear_cycle_edges(pending),
            Self::BindingCell(v) => v.clear_cycle_edges(pending),
            Self::VarHolder(v) => v.clear_cycle_edges(),
            Self::PrivateStorage(v) => v.clear_cycle_edges(pending),
            Self::PrivateEnvBindings(v) => clear_private_bindings_cycle_edges(v, pending),
            Self::IteratorHelper(v) => v.clear_cycle_edges(pending),
            Self::LazyArguments(v) => v.clear_cycle_edges(pending),
            Self::Accessor(_)
            | Self::NamedStorage(_)
            | Self::SharedPrototype(_)
            | Self::ScopeLease(_)
            | Self::CallOwner(_)
            | Self::CreationContext(_)
            | Self::NativeCaptures(_)
            | Self::InstanceElements(_)
            | Self::PrivateEnvOuter(_) => {}
        }
    }
}

struct SnapshotEntry {
    identity: (u8, usize),
    node: GcNode,
    trial_count: usize,
    marked: bool,
}

enum VisitorAction<'a> {
    Discover {
        nodes: &'a mut Vec<SnapshotEntry>,
        index_map: &'a mut HashMap<(u8, usize), usize>,
    },
    TrialDelete {
        nodes: &'a mut [SnapshotEntry],
        index_map: &'a HashMap<(u8, usize), usize>,
    },
    MarkStrong {
        nodes: &'a mut [SnapshotEntry],
        index_map: &'a HashMap<(u8, usize), usize>,
        mark_queue: &'a mut VecDeque<usize>,
    },
}

pub(crate) struct GcVisitor<'a> {
    action: VisitorAction<'a>,
}

impl<'a> GcVisitor<'a> {
    #[inline]
    pub(crate) fn follows_weak_map_values(&self) -> bool {
        !matches!(self.action, VisitorAction::MarkStrong { .. })
    }

    #[inline]
    fn record_id(&mut self, id: (u8, usize), make_node: impl FnOnce() -> GcNode) {
        match &mut self.action {
            VisitorAction::Discover { nodes, index_map } => {
                if let std::collections::hash_map::Entry::Vacant(entry) = index_map.entry(id) {
                    let idx = nodes.len();
                    entry.insert(idx);
                    nodes.push(SnapshotEntry {
                        identity: id,
                        node: make_node(),
                        trial_count: 0,
                        marked: false,
                    });
                }
            }
            VisitorAction::TrialDelete { nodes, index_map } => {
                if let Some(&target_idx) = index_map.get(&id) {
                    debug_assert!(
                        nodes[target_idx].trial_count > 0,
                        "trial_count underflow on GC node kind {}",
                        id.0
                    );
                    nodes[target_idx].trial_count = nodes[target_idx].trial_count.saturating_sub(1);
                }
            }
            VisitorAction::MarkStrong {
                nodes,
                index_map,
                mark_queue,
            } => {
                if let Some(&target_idx) = index_map.get(&id)
                    && !nodes[target_idx].marked
                {
                    nodes[target_idx].marked = true;
                    mark_queue.push_back(target_idx);
                }
            }
        }
    }

    #[inline]
    pub(crate) fn visit_value(&mut self, value: &Value) {
        match value {
            Value::Object(v) => self.visit_object(v),
            Value::Array(v) => self.visit_array(v),
            Value::Function(v) => self.visit_function(v),
            Value::Proxy(v) => self.visit_proxy(v),
            Value::Map(v) => self.visit_map(v),
            Value::Set(v) => self.visit_set(v),
            Value::Number(_)
            | Value::BigInt(_)
            | Value::String(_)
            | Value::Boolean(_)
            | Value::Null
            | Value::Undefined => {}
        }
    }

    #[inline]
    pub(crate) fn visit_object(&mut self, object: &ObjectRef) {
        self.record_id((1, object.address()), || GcNode::Object(object.clone()));
    }

    #[inline]
    pub(crate) fn visit_array(&mut self, array: &ArrayRef) {
        self.record_id((2, array.address()), || GcNode::Array(array.clone()));
    }

    #[inline]
    pub(crate) fn visit_function(&mut self, function: &Function) {
        self.record_id((3, function.address()), || {
            GcNode::Function(function.clone())
        });
    }

    #[inline]
    pub(crate) fn visit_proxy(&mut self, proxy: &ProxyRef) {
        self.record_id((4, proxy.address()), || GcNode::Proxy(proxy.clone()));
    }

    #[inline]
    pub(crate) fn visit_map(&mut self, map: &MapRef) {
        self.record_id((5, map.address()), || GcNode::Map(map.clone()));
    }

    #[inline]
    pub(crate) fn visit_set(&mut self, set: &SetRef) {
        self.record_id((6, set.address()), || GcNode::Set(set.clone()));
    }

    #[inline]
    pub(crate) fn visit_prototype(&mut self, prototype: &Prototype) {
        match prototype {
            Prototype::Object(v) => self.visit_object(v),
            Prototype::Array(v) => self.visit_array(v.array_ref()),
            Prototype::Function(v) => self.visit_function(v),
            Prototype::Proxy(v) => self.visit_proxy(v),
            Prototype::Map(v) => self.visit_map(v),
            Prototype::Set(v) => self.visit_set(v),
        }
    }

    #[inline]
    pub(crate) fn visit_property(&mut self, property: &Property) {
        self.visit_value(&property.value);
        if let Some(acc) = property.shared_accessors_ref() {
            self.visit_accessor(acc);
        }
    }

    #[inline]
    pub(crate) fn visit_binding_cell(&mut self, cell: &BindingCell) {
        self.record_id((7, cell.address()), || GcNode::BindingCell(cell.clone()));
    }

    #[inline]
    pub(crate) fn visit_accessor(&mut self, accessor: &Rc<AccessorState>) {
        self.record_id((8, Rc::as_ptr(accessor) as usize), || {
            GcNode::Accessor(Rc::clone(accessor))
        });
    }

    #[inline]
    pub(crate) fn visit_named_storage(&mut self, storage: &Rc<NamedStorage>) {
        self.record_id((9, Rc::as_ptr(storage) as usize), || {
            GcNode::NamedStorage(Rc::clone(storage))
        });
    }

    #[inline]
    pub(crate) fn visit_shared_prototype(&mut self, prototype: &Rc<Prototype>) {
        self.record_id((10, Rc::as_ptr(prototype) as usize), || {
            GcNode::SharedPrototype(Rc::clone(prototype))
        });
    }

    #[inline]
    pub(crate) fn visit_scope_lease(&mut self, lease: &Rc<ScopeLease>) {
        self.record_id((11, Rc::as_ptr(lease) as usize), || {
            GcNode::ScopeLease(Rc::clone(lease))
        });
    }

    #[inline]
    pub(crate) fn visit_var_holder(&mut self, holder: &Rc<VarHolder>) {
        self.record_id((12, Rc::as_ptr(holder) as usize), || {
            GcNode::VarHolder(Rc::clone(holder))
        });
    }

    #[inline]
    pub(crate) fn visit_call_owner(&mut self, owner: &Rc<CallOwner>) {
        self.record_id((13, Rc::as_ptr(owner) as usize), || {
            GcNode::CallOwner(Rc::clone(owner))
        });
    }

    #[inline]
    pub(crate) fn visit_creation_context(&mut self, creation: &Rc<CreationContext>) {
        self.record_id((14, Rc::as_ptr(creation) as usize), || {
            GcNode::CreationContext(Rc::clone(creation))
        });
    }

    #[inline]
    pub(crate) fn visit_native_captures(&mut self, captures: &Rc<NativeCaptures>) {
        self.record_id((15, Rc::as_ptr(captures) as usize), || {
            GcNode::NativeCaptures(Rc::clone(captures))
        });
    }

    #[inline]
    pub(crate) fn visit_instance_elements(
        &mut self,
        elements: &Rc<Vec<InstanceElementInitializer>>,
    ) {
        if !elements.is_empty() {
            self.record_id((16, Rc::as_ptr(elements) as usize), || {
                GcNode::InstanceElements(Rc::clone(elements))
            });
        }
    }

    #[inline]
    pub(crate) fn visit_private_storage(&mut self, storage: &PrivateStorage) {
        self.record_id((17, storage.address()), || {
            GcNode::PrivateStorage(storage.clone())
        });
    }

    #[inline]
    pub(crate) fn visit_private_environment(&mut self, env: &PrivateEnvironment) {
        let bindings = env.bindings_rc();
        self.record_id((19, Rc::as_ptr(bindings) as usize), || {
            GcNode::PrivateEnvBindings(Rc::clone(bindings))
        });
        if let Some(outer) = env.outer_rc() {
            self.record_id((18, Rc::as_ptr(outer) as usize), || {
                GcNode::PrivateEnvOuter(Rc::clone(outer))
            });
        }
        if let Some(proto) = env.type_error_prototype() {
            self.visit_object(proto);
        }
    }

    #[inline]
    pub(crate) fn visit_private_state(&mut self, state: &PrivateState) {
        if let Some(storage) = &state.storage {
            self.visit_private_storage(storage);
        }
        if let Some(env) = &state.environment {
            self.visit_private_environment(env);
        }
    }

    #[inline]
    pub(crate) fn visit_iterator_helper(&mut self, helper: &Rc<IteratorHelperSlots>) {
        self.record_id((20, Rc::as_ptr(helper) as usize), || {
            GcNode::IteratorHelper(Rc::clone(helper))
        });
    }

    #[inline]
    pub(crate) fn visit_lazy_arguments(&mut self, lazy: &Rc<LazyArguments>) {
        self.record_id((21, Rc::as_ptr(lazy) as usize), || {
            GcNode::LazyArguments(Rc::clone(lazy))
        });
    }
}

fn push_unique_seed(
    node: GcNode,
    nodes: &mut Vec<SnapshotEntry>,
    index_map: &mut HashMap<(u8, usize), usize>,
) {
    let id = node.identity();
    if let std::collections::hash_map::Entry::Vacant(entry) = index_map.entry(id) {
        let idx = nodes.len();
        entry.insert(idx);
        nodes.push(SnapshotEntry {
            identity: id,
            node,
            trial_count: 0,
            marked: false,
        });
    }
}

/// Runs a full trial-deletion + ephemeron garbage collection pass across `group`.
/// Returns the number of unreachable primary JS / binding nodes reclaimed.
pub(crate) fn collect_cycles_and_sweep(group: &RuntimeGroup) -> usize {
    let atoms = group.atoms();
    let gc = atoms.gc();
    if gc.busy.replace(true) {
        return 0;
    }
    let _busy_guard = BusyGuard(&gc.busy);
    gc.allocation_debt.set(0);

    // Release cached shape transitions whose only strong reference is the LRU cache
    // so any Symbol keys held solely by dead shapes drop before snapshotting.
    atoms.sweep_unused_retained_layouts();

    let mut nodes: Vec<SnapshotEntry> = Vec::new();
    let mut index_map: HashMap<(u8, usize), usize> = HashMap::new();

    // 1. Upgrade live registered weak handles and compact dead buckets.
    {
        let mut bucket = gc.objects.borrow_mut();
        bucket.items.retain(|weak| {
            let Some(v) = weak.upgrade() else {
                return false;
            };
            push_unique_seed(GcNode::Object(v), &mut nodes, &mut index_map);
            true
        });
        bucket.prune_at = bucket
            .items
            .len()
            .saturating_mul(2)
            .max(INITIAL_PRUNE_THRESHOLD);
    }
    {
        let mut bucket = gc.arrays.borrow_mut();
        bucket.items.retain(|weak| {
            let Some(v) = weak.upgrade() else {
                return false;
            };
            push_unique_seed(GcNode::Array(v), &mut nodes, &mut index_map);
            true
        });
        bucket.prune_at = bucket
            .items
            .len()
            .saturating_mul(2)
            .max(INITIAL_PRUNE_THRESHOLD);
    }
    {
        let mut bucket = gc.functions.borrow_mut();
        bucket.items.retain(|weak| {
            let Some(v) = weak.upgrade() else {
                return false;
            };
            push_unique_seed(GcNode::Function(v), &mut nodes, &mut index_map);
            true
        });
        bucket.prune_at = bucket
            .items
            .len()
            .saturating_mul(2)
            .max(INITIAL_PRUNE_THRESHOLD);
    }
    {
        let mut bucket = gc.proxies.borrow_mut();
        bucket.items.retain(|weak| {
            let Some(v) = weak.upgrade() else {
                return false;
            };
            push_unique_seed(GcNode::Proxy(v), &mut nodes, &mut index_map);
            true
        });
        bucket.prune_at = bucket
            .items
            .len()
            .saturating_mul(2)
            .max(INITIAL_PRUNE_THRESHOLD);
    }
    {
        let mut bucket = gc.maps.borrow_mut();
        bucket.items.retain(|weak| {
            let Some(v) = weak.upgrade() else {
                return false;
            };
            push_unique_seed(GcNode::Map(v), &mut nodes, &mut index_map);
            true
        });
        bucket.prune_at = bucket
            .items
            .len()
            .saturating_mul(2)
            .max(INITIAL_PRUNE_THRESHOLD);
    }
    {
        let mut bucket = gc.sets.borrow_mut();
        bucket.items.retain(|weak| {
            let Some(v) = weak.upgrade() else {
                return false;
            };
            push_unique_seed(GcNode::Set(v), &mut nodes, &mut index_map);
            true
        });
        bucket.prune_at = bucket
            .items
            .len()
            .saturating_mul(2)
            .max(INITIAL_PRUNE_THRESHOLD);
    }

    // Transitively discover all reachable GcNodes (BindingCells, ScopeLeases, Accessors, etc.).
    let mut cursor = 0;
    while cursor < nodes.len() {
        let current = nodes[cursor].node.clone();
        let mut visitor = GcVisitor {
            action: VisitorAction::Discover {
                nodes: &mut nodes,
                index_map: &mut index_map,
            },
        };
        current.visit_edges(&mut visitor);
        drop(current);
        cursor += 1;
    }

    // Record exact external+internal strong count (excluding `nodes`'s single handle).
    for entry in &mut nodes {
        let strong = entry.node.strong_count();
        debug_assert!(strong >= 1);
        entry.trial_count = strong - 1;
    }

    // 2. Trial deletion: subtract every physical owning edge inside the snapshot.
    for idx in 0..nodes.len() {
        let current = nodes[idx].node.clone();
        let mut visitor = GcVisitor {
            action: VisitorAction::TrialDelete {
                nodes: &mut nodes,
                index_map: &index_map,
            },
        };
        current.visit_edges(&mut visitor);
    }

    // 3. Seed mark queue with externally rooted nodes (`trial_count > 0`).
    let mut mark_queue: VecDeque<usize> = VecDeque::new();
    for (idx, entry) in nodes.iter_mut().enumerate() {
        if entry.trial_count > 0 {
            entry.marked = true;
            mark_queue.push_back(idx);
        }
    }

    // 4. Strong reachability + O(V + E) linear-time Ephemeron fixed-point solver.
    let mut ephemeron_waiters: HashMap<(u8, usize), Vec<usize>> = HashMap::new();
    while let Some(idx) = mark_queue.pop_front() {
        let node_id = nodes[idx].identity;
        if let Some(waiting_values) = ephemeron_waiters.remove(&node_id) {
            for val_idx in waiting_values {
                if !nodes[val_idx].marked {
                    nodes[val_idx].marked = true;
                    mark_queue.push_back(val_idx);
                }
            }
        }

        let current = nodes[idx].node.clone();
        if let GcNode::Object(ref obj) = current
            && obj.is_weak_map()
        {
            obj.with_weak_map(|slots| {
                for (weak_key, val) in slots.entries_iter() {
                    let Some(val_id) = crate::value::WeakTarget::value_identity(val) else {
                        continue;
                    };
                    let Some(&val_idx) = index_map.get(&val_id) else {
                        continue;
                    };
                    if nodes[val_idx].marked || !weak_key.is_alive() {
                        continue;
                    }
                    let key_id = weak_key.identity();
                    match index_map.get(&key_id) {
                        Some(&key_idx) => {
                            if nodes[key_idx].marked {
                                nodes[val_idx].marked = true;
                                mark_queue.push_back(val_idx);
                            } else {
                                ephemeron_waiters.entry(key_id).or_default().push(val_idx);
                            }
                        }
                        None => {
                            // Key is alive outside the snapshot (external root).
                            nodes[val_idx].marked = true;
                            mark_queue.push_back(val_idx);
                        }
                    }
                }
            });
        }

        let mut visitor = GcVisitor {
            action: VisitorAction::MarkStrong {
                nodes: &mut nodes,
                index_map: &index_map,
                mark_queue: &mut mark_queue,
            },
        };
        current.visit_edges(&mut visitor);
    }

    // 5. Sweep dead/unmarked keys from marked WeakMaps before tearing down unmarked nodes.
    let mut deferred_teardown: Vec<Value> = Vec::new();
    for entry in &nodes {
        if entry.marked
            && let GcNode::Object(ref obj) = entry.node
            && obj.is_weak_map()
        {
            obj.with_weak_map_mut(|slots| {
                slots.sweep_with_predicate(
                    |weak_key| {
                        index_map
                            .get(&weak_key.identity())
                            .is_none_or(|&key_idx| nodes[key_idx].marked)
                    },
                    &mut deferred_teardown,
                );
            });
        }
    }

    // 6. Sever outgoing edges on all unmarked nodes while `nodes` keeps each allocation pinned.
    let mut reclaimed = 0usize;
    for entry in &nodes {
        if !entry.marked {
            if entry.node.is_primary() {
                reclaimed += 1;
            }
            entry.node.clear_cycle_edges(&mut deferred_teardown);
        }
    }

    // Drop snapshot vector and iteratively release any deferred ownership chains.
    drop(nodes);
    drop(index_map);
    if !deferred_teardown.is_empty() {
        teardown::release(deferred_teardown);
    }

    // Sweep any cached layouts whose last receiver was part of a reclaimed cycle.
    atoms.sweep_unused_retained_layouts();

    // 7. Sweep dead WeakSet/WeakMap buckets and enqueue FinalizationRegistry cleanup jobs.
    {
        let mut ws_bucket = gc.weak_sets.borrow_mut();
        ws_bucket.items.retain(|weak| {
            let Some(obj) = weak.upgrade() else {
                return false;
            };
            obj.with_weak_set_mut(|slots| slots.sweep_dead());
            true
        });
        ws_bucket.prune_at = ws_bucket
            .items
            .len()
            .saturating_mul(2)
            .max(INITIAL_PRUNE_THRESHOLD);
    }
    {
        let mut wm_pending = Vec::new();
        let mut wm_bucket = gc.weak_maps.borrow_mut();
        wm_bucket.items.retain(|weak| {
            let Some(obj) = weak.upgrade() else {
                return false;
            };
            obj.with_weak_map_mut(|slots| slots.sweep_dead(&mut wm_pending));
            true
        });
        wm_bucket.prune_at = wm_bucket
            .items
            .len()
            .saturating_mul(2)
            .max(INITIAL_PRUNE_THRESHOLD);
        drop(wm_bucket);
        if !wm_pending.is_empty() {
            teardown::release(wm_pending);
        }
    }

    let mut registries_to_enqueue: Vec<ObjectWeakRef> = Vec::new();
    {
        let mut fr_bucket = gc.finalization_registries.borrow_mut();
        fr_bucket.items.retain(|weak| {
            let Some(fr) = weak.upgrade() else {
                return false;
            };
            let should_enqueue = fr
                .with_finalization_registry_mut(|slots| {
                    let mut has_dead_target = false;
                    for cell in &mut slots.cells {
                        if cell
                            .unregister_token
                            .as_ref()
                            .is_some_and(|token| !token.is_alive())
                        {
                            cell.unregister_token = None;
                        }
                        if cell
                            .target
                            .as_ref()
                            .is_some_and(|target| !target.is_alive())
                        {
                            cell.target = None;
                        }
                        if cell.target.is_none() {
                            has_dead_target = true;
                        }
                    }
                    if has_dead_target && !slots.cleanup_queued {
                        slots.cleanup_queued = true;
                        true
                    } else {
                        false
                    }
                })
                .unwrap_or(false);
            if should_enqueue {
                registries_to_enqueue.push(fr.downgrade());
            }
            true
        });
        fr_bucket.prune_at = fr_bucket
            .items
            .len()
            .saturating_mul(2)
            .max(INITIAL_PRUNE_THRESHOLD);
    }

    drop(_busy_guard);
    for registry in registries_to_enqueue {
        group.push_promise_job(PromiseJob::FinalizationCleanup { registry });
    }

    reclaimed
}
