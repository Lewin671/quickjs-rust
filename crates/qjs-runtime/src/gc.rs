//! Safe-Rust Bacon-Rajan trial-deletion backup cycle collector and ephemeron solver.
//!
//! Reference counting (`Rc`) reclaims acyclic values immediately on last-owner drop.
//! Cycle-capable heap allocations (including [`RealmState`]) register non-owning
//! `Weak` handles in [`GcWeakLists`] on [`AtomDomain`]. At explicit GC calls
//! (`Runtime::collect_garbage`, `$262.gc()`), quiescent turn/job boundaries once
//! allocation debt exceeds the live-proportional threshold (floor
//! [`AUTO_GC_MIN_DEBT_THRESHOLD`]), or orphan teardown when the last
//! [`RuntimeServices`] handle drops:
//!
//! 1. Live registered roots are upgraded and transitively expanded strictly
//!    within `group.atoms()` across all shared `Rc` edges into a deduplicated
//!    snapshot, recording `trial_count = strong_count - 1`. Foreign-domain
//!    values, realms, IC clones, and template entries are never crossed.
//! 2. Physical owning edges (including conditional `WeakMap` entry values)
//!    decrement target `trial_count`s.
//! 3. Nodes with `trial_count > 0` are externally rooted (Rust stack locals,
//!    host `Value`s, `kept_alive`, active `Realm`s, queued jobs).
//! 4. Strong semantic edges and linear-time `WeakMap` ephemeron waiters mark all
//!    reachable nodes in $O(V + E)$ time.
//! 5. Unmarked nodes are unreachable garbage cycles: dead `WeakMap` entries are
//!    swept, outgoing edges on all unmarked nodes (including unreachable
//!    [`RealmState`]s and their intrinsic cycles) are severed while pinned by
//!    the snapshot, and the snapshot is released iteratively.
//! 6. On normal collection, dead `WeakSet` entries and `FinalizationRegistry`
//!    cells are swept, queuing `PromiseJob::FinalizationCleanup` jobs for live
//!    registries without running JS synchronously inside collection.
//!
//! ## Runtime / Realm Teardown Contract
//!
//! [`RuntimeGroup`] tracks the number of live [`RuntimeServices`] owners
//! (`Runtime`, `Realm`, `HostRoot`, `EvalOutcome`). While `live_services > 0`
//! (including while a host callback retains a `Realm` clone), realms keep full
//! semantics. When the last owner drops (`live_services == 0`),
//! [`RuntimeGroup::teardown_when_orphaned`] clears `kept_alive` and
//! `promise_jobs`, tears down each realm's global environment (emptying global
//! object own properties while preserving its prototype, clearing global
//! declarative/lexical bindings and realm-owned runtime caches), detaches
//! dead-domain IC/shape/template caches from bound [`Bytecode`]s (via bounded
//! `WeakBucket` lists pruned starting at 4096), demotes `ModuleGraph` cached
//! namespaces to weak handles (preserving namespace identity on cross-runtime
//! calls), and runs [`collect_cycles_and_sweep_orphaned`]:
//!
//! - With no surviving host `Value`s, every `RealmState`, intrinsic cycle, and
//!   heap cycle is severed immediately, leaving zero live `RealmState` and
//!   `AtomDomain` allocations.
//! - Any host-held heap `Value` (`Object`, `Array`, `Function`, `Proxy`, `Map`,
//!   `Set`) outliving its `Runtime`/`Realm` remains memory-safe, keeps its own
//!   data and prototype chain, and may still be called: syntax and realm
//!   intrinsics (literals, spread, `for-of`, destructuring, generators,
//!   `async`/`await`, classes, templates) keep working, except that explicit
//!   global identifier references throw `ReferenceError` and `globalThis` as
//!   an identifier is gone (`typeof globalThis === "undefined"`). Non-primitive
//!   external roots are armed with `orphan_sweep` on `*Data::drop` (zero
//!   overhead on normal `Value::drop`), reclaiming the remaining subgraph,
//!   `RealmState`, and `AtomDomain` when the final acyclic host handle drops.
//!   Cross-runtime references to orphaned domains (including foreign-domain
//!   self-cycles) are also swept when the referencing runtime collects or tears
//!   down.
//! - **Known limits:**
//!   - Directly host-held values that are self-cyclic without going through a
//!     global (e.g. `class K { static s = K }` or `var o = {}; o.self = o; o`
//!     retained past `Runtime::drop`) never reach `*Data::drop` when dropped
//!     (avoiding `Drop` on the `Rc` wrappers on the hot path); drop them before
//!     `Runtime` for deterministic reclamation.
//!   - A `Realm::global_this()` handle held past `Runtime::drop` keeps its
//!     domain alive through `global -> prototype chain -> intrinsics ->
//!     RealmState -> global` (since `RealmState.global_this` stays a plain
//!     `Option<ObjectRef>` without `RefCell` to avoid hot-path borrow overhead);
//!     drop `Realm::global_this()` before `Runtime`.
//!   - A host callback capturing a `Realm` clone (e.g. an interrupt handler or
//!     module resolver) keeps `live_services > 0` until cleared or dropped.
//!
//!   Primitive `String`s and `Symbol`s never pin `RealmState` and drop via `Rc`.

mod weak_sweep;

use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, VecDeque},
    hash::{BuildHasherDefault, Hasher},
    rc::{Rc, Weak},
};

use crate::{
    ArrayRef, Bytecode, Function, MapRef, ObjectRef, Prototype, SetRef, Value,
    array::ArrayFromAsyncState,
    binding::{BindingCell, DynamicBindings, ScopeLease, VarHolder},
    bytecode::{BoundDomainCaches, CachedTemplate, ClassDefinition, IcDomainGuard},
    context::{
        CallOwner, CreationContext, ModuleContext, ModuleImports, Realm, RealmState, RuntimeGroup,
    },
    function::{FunctionWeakRef, InstanceElementInitializer, LazyArguments, NativeCaptures},
    module::{ImportMetaSlot, ModuleGraph, ModuleHostRef},
    private::{
        PrivateBinding, PrivateEnvironment, PrivateState, PrivateStorage,
        clear_private_bindings_cycle_edges, visit_private_bindings_gc_edges,
    },
    promise::PromiseJob,
    property::atom::AtomDomain,
    proxy::{ProxyRef, ProxyWeakRef},
    value::{
        AccessorState, ArrayWeakRef, IteratorHelperSlots, MapWeakRef, NamespaceAliasMap,
        ObjectLiteralShape, ObjectWeakRef, Property, SetWeakRef, layout::NamedStorage, teardown,
    },
};

/// Packed 64-bit GC node identity: `(tag << 56) | addr`.
///
/// User-space pointers on 64-bit platforms occupy at most 56 bits (48-bit VA
/// on x86_64/arm64, 52/56-bit with LA57/PAC), so packing `(tag, addr)` into a
/// single `u64` halves `GcIdentityMap` key storage and hashes in one SplitMix64
/// finalizer.
type GcId = u64;

#[inline(always)]
fn pack_gc_id((tag, addr): (u8, usize)) -> GcId {
    debug_assert_eq!((addr as u64) >> 56, 0, "GC pointer exceeds 56 bits");
    (u64::from(tag) << 56) | (addr as u64)
}

/// Fast avalanche hasher for packed 64-bit `GcId` node identities.
///
/// Heap allocations from `SizeClassAllocator` are aligned to 32–64 bytes, so a
/// plain multiply-only hash leaves the low bucket bits constant across slabs.
/// SplitMix64 mixes the shifted pointer bits into both `hashbrown`'s low bucket
/// bits and top H2 tag bits, avoiding alignment-driven probe clusters.
#[derive(Default)]
struct GcIdHasher {
    state: u64,
}

impl Hasher for GcIdHasher {
    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        for &byte in bytes {
            self.state = self
                .state
                .wrapping_mul(0x517c_c1b7_2722_0a95)
                .wrapping_add(u64::from(byte));
        }
    }

    #[inline(always)]
    fn write_u64(&mut self, value: u64) {
        let mut x = value.rotate_right(5);
        x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        self.state = x ^ (x >> 31);
    }

    #[inline]
    fn finish(&self) -> u64 {
        self.state
    }
}

type GcIdentityMap<V> = HashMap<GcId, V, BuildHasherDefault<GcIdHasher>>;

/// Minimum allocation debt before automatic cycle collection triggers.
/// After each collection, the threshold adjusts dynamically to
/// `max(AUTO_GC_MIN_DEBT_THRESHOLD, surviving_tracked + surviving_tracked / 2)`
/// (matching QuickJS-NG's live-proportional trigger), so large live heaps
/// amortize GC cost without repeated futile scans and shrinking heaps return
/// to the floor.
pub(crate) const AUTO_GC_MIN_DEBT_THRESHOLD: usize = 32_768;
/// Each non-first realm adds `CHILD_REALM_DEBT` (`4_096`) to allocation debt, so
/// `$262.createRealm`-heavy runs trigger a full GC roughly every 8 realms at
/// quiescent boundaries (`32_768 / 4_096 = 8`).
const CHILD_REALM_DEBT: usize = 4_096;
const INITIAL_PRUNE_THRESHOLD: usize = 4_096;

#[inline]
pub(crate) fn compute_next_debt_threshold(surviving_tracked: usize) -> usize {
    surviving_tracked
        .saturating_add(surviving_tracked / 2)
        .max(AUTO_GC_MIN_DEBT_THRESHOLD)
}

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

enum OrphanWeakHandle {
    Object(ObjectWeakRef),
    Array(ArrayWeakRef),
    Function(FunctionWeakRef),
    Proxy(ProxyWeakRef),
    Map(MapWeakRef),
    Set(SetWeakRef),
}

impl OrphanWeakHandle {
    #[inline]
    fn strong_count(&self) -> usize {
        match self {
            Self::Object(v) => v.strong_count(),
            Self::Array(v) => v.strong_count(),
            Self::Function(v) => v.strong_count(),
            Self::Proxy(v) => v.strong_count(),
            Self::Map(v) => v.strong_count(),
            Self::Set(v) => v.strong_count(),
        }
    }
}

struct OrphanRoot {
    handle: OrphanWeakHandle,
    internal_refs: usize,
}

pub(crate) struct GcWeakLists {
    busy: Cell<bool>,
    allocation_debt: Cell<usize>,
    debt_threshold: Cell<usize>,
    #[cfg(test)]
    normal_collections: Cell<usize>,
    #[cfg(test)]
    orphan_collections: Cell<usize>,
    objects: RefCell<WeakBucket<ObjectWeakRef>>,
    arrays: RefCell<WeakBucket<ArrayWeakRef>>,
    functions: RefCell<WeakBucket<FunctionWeakRef>>,
    proxies: RefCell<WeakBucket<ProxyWeakRef>>,
    maps: RefCell<WeakBucket<MapWeakRef>>,
    sets: RefCell<WeakBucket<SetWeakRef>>,
    weak_maps: RefCell<WeakBucket<ObjectWeakRef>>,
    weak_sets: RefCell<WeakBucket<ObjectWeakRef>>,
    finalization_registries: RefCell<WeakBucket<ObjectWeakRef>>,
    realms: RefCell<WeakBucket<Weak<RealmState>>>,
    bound_caches: RefCell<WeakBucket<BoundDomainCaches>>,
    object_shapes: RefCell<WeakBucket<Weak<ObjectLiteralShape>>>,
    orphan_roots: RefCell<Vec<OrphanRoot>>,
}

impl Default for GcWeakLists {
    fn default() -> Self {
        Self {
            busy: Cell::new(false),
            allocation_debt: Cell::new(0),
            debt_threshold: Cell::new(AUTO_GC_MIN_DEBT_THRESHOLD),
            #[cfg(test)]
            normal_collections: Cell::new(0),
            #[cfg(test)]
            orphan_collections: Cell::new(0),
            objects: RefCell::default(),
            arrays: RefCell::default(),
            functions: RefCell::default(),
            proxies: RefCell::default(),
            maps: RefCell::default(),
            sets: RefCell::default(),
            weak_maps: RefCell::default(),
            weak_sets: RefCell::default(),
            finalization_registries: RefCell::default(),
            realms: RefCell::default(),
            bound_caches: RefCell::default(),
            object_shapes: RefCell::default(),
            orphan_roots: RefCell::default(),
        }
    }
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
    pub(crate) fn is_busy(&self) -> bool {
        self.busy.get()
    }

    #[inline]
    pub(crate) fn should_collect_for_debt(&self) -> bool {
        self.allocation_debt.get() >= self.debt_threshold.get()
    }

    #[inline]
    #[cfg(test)]
    pub(crate) fn allocation_debt(&self) -> usize {
        self.allocation_debt.get()
    }

    #[inline]
    #[cfg(test)]
    pub(crate) fn debt_threshold(&self) -> usize {
        self.debt_threshold.get()
    }

    #[inline]
    #[cfg(test)]
    pub(crate) fn normal_collection_count(&self) -> usize {
        self.normal_collections.get()
    }

    #[inline]
    #[cfg(test)]
    pub(crate) fn orphan_collection_count(&self) -> usize {
        self.orphan_collections.get()
    }

    #[inline]
    #[cfg(test)]
    pub(crate) fn total_collection_count(&self) -> usize {
        self.normal_collections
            .get()
            .saturating_add(self.orphan_collections.get())
    }

    /// Returns `true` if at least one `FinalizationRegistry` in this domain is
    /// still alive, pruning any already-dropped weak handles on the way.
    pub(crate) fn has_live_finalization_registries(&self) -> bool {
        let mut bucket = self.finalization_registries.borrow_mut();
        if bucket.items.is_empty() {
            return false;
        }
        bucket.items.retain(ObjectWeakRef::is_alive);
        !bucket.items.is_empty()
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

    pub(crate) fn register_realm(&self, realm: &Realm) {
        let can_prune = !self.busy.get();
        let mut realms = self.realms.borrow_mut();
        if !realms.items.is_empty() && can_prune {
            // Each non-first realm allocates a full intrinsic graph (~500 KB)
            // and adds `CHILD_REALM_DEBT` (4_096), so `$262.createRealm`-heavy
            // runs do a full GC roughly every 8 realms at job boundaries
            // instead of growing unboundedly.
            self.allocation_debt
                .set(self.allocation_debt.get().saturating_add(CHILD_REALM_DEBT));
        }
        realms.push(Rc::downgrade(realm), can_prune, |weak| {
            weak.strong_count() > 0
        });
    }

    /// Records weak handles to a bound `Bytecode`'s per-domain IC/shape/template
    /// tables. Bounded by `WeakBucket` pruning (starting at
    /// `INITIAL_PRUNE_THRESHOLD` = 4096 and doubling on live retention).
    pub(crate) fn register_bound_caches(&self, caches: BoundDomainCaches) {
        let can_prune = !self.busy.get();
        self.bound_caches
            .borrow_mut()
            .push(caches, can_prune, BoundDomainCaches::is_alive);
    }

    /// Records a weak handle to a bound `ObjectLiteralShape`. Bounded by
    /// `WeakBucket` pruning (starting at `INITIAL_PRUNE_THRESHOLD` = 4096).
    pub(crate) fn register_object_shape(&self, shape: &Rc<ObjectLiteralShape>) {
        let can_prune = !self.busy.get();
        self.object_shapes
            .borrow_mut()
            .push(Rc::downgrade(shape), can_prune, |weak| {
                weak.strong_count() > 0
            });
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
    Realm(Realm),
    DynamicBindings(DynamicBindings),
    ModuleContext(Rc<ModuleContext>),
    ModuleImports(ModuleImports),
    ModuleHost(ModuleHostRef),
    ModuleGraph(Rc<RefCell<ModuleGraph>>),
    Bytecode(Rc<Bytecode>),
    TemplateCache(Rc<RefCell<Vec<CachedTemplate>>>),
    ClassDefinition(Rc<ClassDefinition>),
    IcDomainGuard(IcDomainGuard),
    ArrayFromAsync(Rc<RefCell<ArrayFromAsyncState>>),
    ModuleNamespaceAliases(Rc<NamespaceAliasMap>),
    ImportMetaSlot(ImportMetaSlot),
}

impl GcNode {
    #[inline]
    fn identity(&self) -> GcId {
        let raw = match self {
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
            Self::Realm(v) => (22, Rc::as_ptr(v) as usize),
            Self::DynamicBindings(v) => (23, v.address()),
            Self::ModuleContext(v) => (24, Rc::as_ptr(v) as usize),
            Self::ModuleImports(v) => (25, Rc::as_ptr(v) as usize),
            Self::ModuleHost(v) => (26, Rc::as_ptr(v) as usize),
            Self::ModuleGraph(v) => (27, Rc::as_ptr(v) as usize),
            Self::Bytecode(v) => (28, Rc::as_ptr(v) as usize),
            Self::TemplateCache(v) => (29, Rc::as_ptr(v) as usize),
            Self::ClassDefinition(v) => (30, Rc::as_ptr(v) as usize),
            Self::IcDomainGuard(v) => (31, v.address()),
            Self::ArrayFromAsync(v) => (32, Rc::as_ptr(v) as usize),
            Self::ModuleNamespaceAliases(v) => (33, Rc::as_ptr(v) as usize),
            Self::ImportMetaSlot(v) => (34, Rc::as_ptr(v) as usize),
        };
        pack_gc_id(raw)
    }

    #[inline]
    fn inline_gc_slot(&self) -> Option<u32> {
        Some(match self {
            Self::Object(v) => v.gc_slot(),
            Self::Array(v) => v.gc_slot(),
            Self::Function(v) => v.gc_slot(),
            Self::Proxy(v) => v.gc_slot(),
            Self::Map(v) => v.gc_slot(),
            Self::Set(v) => v.gc_slot(),
            Self::BindingCell(v) => v.gc_slot(),
            _ => return None,
        })
    }

    #[inline]
    fn set_inline_gc_slot(&self, slot: u32) {
        match self {
            Self::Object(v) => v.set_gc_slot(slot),
            Self::Array(v) => v.set_gc_slot(slot),
            Self::Function(v) => v.set_gc_slot(slot),
            Self::Proxy(v) => v.set_gc_slot(slot),
            Self::Map(v) => v.set_gc_slot(slot),
            Self::Set(v) => v.set_gc_slot(slot),
            Self::BindingCell(v) => v.set_gc_slot(slot),
            _ => {}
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
            Self::Realm(v) => Rc::strong_count(v),
            Self::DynamicBindings(v) => v.strong_count(),
            Self::ModuleContext(v) => Rc::strong_count(v),
            Self::ModuleImports(v) => Rc::strong_count(v),
            Self::ModuleHost(v) => Rc::strong_count(v),
            Self::ModuleGraph(v) => Rc::strong_count(v),
            Self::Bytecode(v) => Rc::strong_count(v),
            Self::TemplateCache(v) => Rc::strong_count(v),
            Self::ClassDefinition(v) => Rc::strong_count(v),
            Self::IcDomainGuard(v) => v.strong_count(),
            Self::ArrayFromAsync(v) => Rc::strong_count(v),
            Self::ModuleNamespaceAliases(v) => Rc::strong_count(v),
            Self::ImportMetaSlot(v) => Rc::strong_count(v),
        }
    }

    fn arm_orphan_sweep(&self) -> Option<OrphanWeakHandle> {
        match self {
            // Primitive Symbols are immutable, prototype-free leaf allocations
            // (and may be retained by layout `KeyRecord`s); they can never pin
            // a cycle and drop directly via `Rc` when released.
            Self::Object(v) if !v.is_symbol_primitive() => {
                v.arm_orphan_sweep();
                Some(OrphanWeakHandle::Object(v.downgrade()))
            }
            Self::Array(v) => {
                v.arm_orphan_sweep();
                Some(OrphanWeakHandle::Array(v.downgrade()))
            }
            Self::Function(v) => {
                v.arm_orphan_sweep();
                Some(OrphanWeakHandle::Function(v.downgrade()))
            }
            Self::Proxy(v) => {
                v.arm_orphan_sweep();
                Some(OrphanWeakHandle::Proxy(v.downgrade()))
            }
            Self::Map(v) => {
                v.arm_orphan_sweep();
                Some(OrphanWeakHandle::Map(v.downgrade()))
            }
            Self::Set(v) => {
                v.arm_orphan_sweep();
                Some(OrphanWeakHandle::Set(v.downgrade()))
            }
            _ => None,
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

    /// Whether this node corresponds to one unit of `GcWeakLists::allocation_debt`
    /// (the six cycle-tracked JS heap containers registered via `bump_debt()`).
    #[inline]
    fn is_tracked_allocation(&self) -> bool {
        matches!(
            self,
            Self::Object(_)
                | Self::Array(_)
                | Self::Function(_)
                | Self::Proxy(_)
                | Self::Map(_)
                | Self::Set(_)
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
            Self::Realm(v) => v.visit_gc_edges(visitor),
            Self::DynamicBindings(v) => v.visit_gc_edges(visitor),
            Self::ModuleContext(v) => v.visit_gc_edges(visitor),
            Self::ModuleImports(v) => {
                for (bindings, _) in v.values() {
                    visitor.visit_dynamic_bindings(bindings);
                }
            }
            Self::ModuleHost(v) => {
                if let Ok(host) = v.try_borrow() {
                    host.visit_gc_edges(visitor);
                }
            }
            Self::ModuleGraph(v) => {
                if let Ok(graph) = v.try_borrow() {
                    graph.visit_gc_edges(visitor);
                }
            }
            Self::Bytecode(v) => v.visit_gc_edges(visitor),
            Self::TemplateCache(v) => {
                let domain = visitor.domain();
                if let Ok(entries) = v.try_borrow() {
                    for entry in entries.iter() {
                        if entry
                            .realm
                            .upgrade()
                            .is_some_and(|realm| realm.atoms().ptr_eq(domain))
                        {
                            visitor.visit_value(&entry.value);
                        }
                    }
                }
            }
            Self::ClassDefinition(v) => v.visit_gc_edges(visitor),
            Self::IcDomainGuard(v) => v.visit_gc_edges(visitor),
            Self::ArrayFromAsync(v) => {
                if let Ok(state) = v.try_borrow() {
                    state.visit_gc_edges(visitor);
                }
            }
            Self::ModuleNamespaceAliases(v) => {
                for (bindings, _) in v.values() {
                    visitor.visit_dynamic_bindings(bindings);
                }
            }
            Self::ImportMetaSlot(v) => {
                if let Ok(slot) = v.try_borrow()
                    && let Some(meta) = slot.as_ref()
                {
                    visitor.visit_object(meta);
                }
            }
        }
    }

    fn clear_cycle_edges(&self, domain: &AtomDomain, pending: &mut Vec<Value>) {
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
            Self::Realm(v) => v.clear_cycle_edges(pending),
            Self::DynamicBindings(v) => v.clear_cycle_edges(),
            Self::ModuleGraph(v) => {
                if let Ok(mut graph) = v.try_borrow_mut() {
                    graph.clear_cycle_edges(pending);
                }
            }
            Self::Bytecode(v) => v.clear_cycle_edges(domain),
            Self::TemplateCache(v) => {
                if let Ok(mut entries) = v.try_borrow_mut() {
                    let mut idx = 0;
                    while idx < entries.len() {
                        let belongs_to_domain = entries[idx]
                            .realm
                            .upgrade()
                            .is_none_or(|realm| realm.atoms().ptr_eq(domain));
                        if belongs_to_domain {
                            let mut removed = entries.swap_remove(idx);
                            teardown::defer_if_last(&mut removed.value, pending);
                        } else {
                            idx += 1;
                        }
                    }
                }
            }
            Self::IcDomainGuard(v) => v.clear_cycle_edges(domain),
            Self::ArrayFromAsync(v) => {
                if let Ok(mut state) = v.try_borrow_mut() {
                    state.clear_cycle_edges(pending);
                }
            }
            Self::ImportMetaSlot(v) => {
                if let Ok(mut slot) = v.try_borrow_mut() {
                    *slot = None;
                }
            }
            Self::Accessor(_)
            | Self::NamedStorage(_)
            | Self::SharedPrototype(_)
            | Self::ScopeLease(_)
            | Self::CallOwner(_)
            | Self::CreationContext(_)
            | Self::NativeCaptures(_)
            | Self::InstanceElements(_)
            | Self::PrivateEnvOuter(_)
            | Self::ModuleContext(_)
            | Self::ModuleImports(_)
            | Self::ModuleHost(_)
            | Self::ClassDefinition(_)
            | Self::ModuleNamespaceAliases(_) => {}
        }
    }
}

struct SnapshotEntry {
    identity: GcId,
    node: GcNode,
    in_degree: usize,
    trial_count: usize,
    marked: bool,
}

/// RAII wrapper ensuring every visited inline-slotted `GcNode` resets its
/// `gc_slot` back to `GC_SLOT_UNVISITED` on normal exit or unwind.
struct SnapshotNodes(Vec<SnapshotEntry>);

impl Drop for SnapshotNodes {
    fn drop(&mut self) {
        let unvisited = crate::value::heap_rc::GC_SLOT_UNVISITED;
        for entry in &self.0 {
            entry.node.set_inline_gc_slot(unvisited);
        }
    }
}

impl std::ops::Deref for SnapshotNodes {
    type Target = Vec<SnapshotEntry>;
    #[inline(always)]
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl std::ops::DerefMut for SnapshotNodes {
    #[inline(always)]
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.0
    }
}

enum VisitorAction<'a> {
    Discover {
        nodes: &'a mut Vec<SnapshotEntry>,
        index_map: &'a mut GcIdentityMap<usize>,
        foreign_domains: &'a mut Vec<AtomDomain>,
    },
    TrialDelete {
        nodes: &'a mut [SnapshotEntry],
        index_map: &'a GcIdentityMap<usize>,
    },
    MarkStrong {
        nodes: &'a mut [SnapshotEntry],
        index_map: &'a GcIdentityMap<usize>,
        mark_queue: &'a mut VecDeque<usize>,
    },
}

pub(crate) struct GcVisitor<'a> {
    domain: &'a AtomDomain,
    action: VisitorAction<'a>,
}

impl<'a> GcVisitor<'a> {
    #[inline]
    pub(crate) fn domain(&self) -> &'a AtomDomain {
        self.domain
    }

    #[inline]
    pub(crate) fn follows_weak_map_values(&self) -> bool {
        !matches!(self.action, VisitorAction::MarkStrong { .. })
    }

    #[inline]
    fn record_slotted(
        &mut self,
        slot: u32,
        set_slot: impl FnOnce(u32),
        raw_id: (u8, usize),
        make_node: impl FnOnce() -> GcNode,
    ) {
        let unvisited = crate::value::heap_rc::GC_SLOT_UNVISITED;
        match &mut self.action {
            VisitorAction::Discover { nodes, .. } => {
                if slot != unvisited {
                    nodes[slot as usize].in_degree += 1;
                } else {
                    let idx = u32::try_from(nodes.len()).expect("GC snapshot exceeds u32::MAX");
                    debug_assert!(idx != unvisited);
                    set_slot(idx);
                    nodes.push(SnapshotEntry {
                        identity: pack_gc_id(raw_id),
                        node: make_node(),
                        in_degree: 1,
                        trial_count: 0,
                        marked: false,
                    });
                }
            }
            VisitorAction::TrialDelete { nodes, .. } => {
                if slot != unvisited {
                    let idx = slot as usize;
                    debug_assert!(
                        nodes[idx].trial_count > 0,
                        "trial_count underflow on GC node kind {}",
                        raw_id.0
                    );
                    nodes[idx].trial_count = nodes[idx].trial_count.saturating_sub(1);
                }
            }
            VisitorAction::MarkStrong {
                nodes, mark_queue, ..
            } => {
                if slot != unvisited {
                    let idx = slot as usize;
                    if !nodes[idx].marked {
                        nodes[idx].marked = true;
                        mark_queue.push_back(idx);
                    }
                }
            }
        }
    }

    #[inline(always)]
    fn record_id(&mut self, raw_id: (u8, usize), make_node: impl FnOnce() -> GcNode) {
        let id = pack_gc_id(raw_id);
        if self.record_id_existing(id) {
            let node = make_node();
            self.insert_discovered_id(id, node);
        }
    }

    #[inline(never)]
    fn record_id_existing(&mut self, id: GcId) -> bool {
        match &mut self.action {
            VisitorAction::Discover {
                nodes, index_map, ..
            } => {
                if let Some(&idx) = index_map.get(&id) {
                    nodes[idx].in_degree += 1;
                    false
                } else {
                    true
                }
            }
            VisitorAction::TrialDelete { nodes, index_map } => {
                if let Some(&target_idx) = index_map.get(&id) {
                    debug_assert!(
                        nodes[target_idx].trial_count > 0,
                        "trial_count underflow on GC node kind {}",
                        (id >> 56) as u8
                    );
                    nodes[target_idx].trial_count = nodes[target_idx].trial_count.saturating_sub(1);
                }
                false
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
                false
            }
        }
    }

    #[inline(never)]
    fn insert_discovered_id(&mut self, id: GcId, node: GcNode) {
        if let VisitorAction::Discover {
            nodes, index_map, ..
        } = &mut self.action
        {
            let idx = nodes.len();
            index_map.insert(id, idx);
            nodes.push(SnapshotEntry {
                identity: id,
                node,
                in_degree: 1,
                trial_count: 0,
                marked: false,
            });
        }
    }

    #[inline]
    pub(crate) fn visit_value(&mut self, value: &Value) {
        if !value.is_heap_value() {
            return;
        }
        match value.view() {
            crate::ValueView::Object(v) => self.visit_object(v),
            crate::ValueView::Array(v) => self.visit_array(v),
            crate::ValueView::Function(v) => self.visit_function(v),
            crate::ValueView::Proxy(v) => self.visit_proxy(v),
            crate::ValueView::Map(v) => self.visit_map(v),
            crate::ValueView::Set(v) => self.visit_set(v),
            crate::ValueView::Number(_)
            | crate::ValueView::BigInt(_)
            | crate::ValueView::String(_)
            | crate::ValueView::Boolean(_)
            | crate::ValueView::Null
            | crate::ValueView::Undefined => {}
        }
    }

    #[cold]
    #[inline(never)]
    fn push_foreign_domain(&mut self, foreign: AtomDomain) {
        if let VisitorAction::Discover {
            foreign_domains, ..
        } = &mut self.action
            && !foreign.ptr_eq(self.domain)
            && foreign
                .runtime_group_if_live()
                .is_some_and(|group| group.live_services() == 0)
            && !foreign_domains.iter().any(|seen| seen.ptr_eq(&foreign))
        {
            foreign_domains.push(foreign);
        }
    }

    #[inline(always)]
    fn record_foreign_domain(&mut self, foreign: impl FnOnce() -> Option<AtomDomain>) {
        if matches!(self.action, VisitorAction::Discover { .. })
            && let Some(domain) = foreign()
        {
            self.push_foreign_domain(domain);
        }
    }

    #[inline]
    pub(crate) fn visit_object(&mut self, object: &ObjectRef) {
        if !object.is_in_domain(self.domain) {
            self.record_foreign_domain(|| object.atom_domain());
            return;
        }
        self.record_slotted(
            object.gc_slot(),
            |idx| object.set_gc_slot(idx),
            (1, object.address()),
            || GcNode::Object(object.clone()),
        );
    }

    #[inline]
    pub(crate) fn visit_array(&mut self, array: &ArrayRef) {
        if !array.is_in_domain(self.domain) {
            self.record_foreign_domain(|| array.atom_domain());
            return;
        }
        self.record_slotted(
            array.gc_slot(),
            |idx| array.set_gc_slot(idx),
            (2, array.address()),
            || GcNode::Array(array.clone()),
        );
    }

    #[inline]
    pub(crate) fn visit_function(&mut self, function: &Function) {
        if !function.is_in_domain(self.domain) {
            self.record_foreign_domain(|| function.atom_domain());
            return;
        }
        self.record_slotted(
            function.gc_slot(),
            |idx| function.set_gc_slot(idx),
            (3, function.address()),
            || GcNode::Function(function.clone()),
        );
    }

    #[inline]
    pub(crate) fn visit_proxy(&mut self, proxy: &ProxyRef) {
        if !proxy.is_in_domain(self.domain) {
            self.record_foreign_domain(|| proxy.atom_domain());
            return;
        }
        self.record_slotted(
            proxy.gc_slot(),
            |idx| proxy.set_gc_slot(idx),
            (4, proxy.address()),
            || GcNode::Proxy(proxy.clone()),
        );
    }

    #[inline]
    pub(crate) fn visit_map(&mut self, map: &MapRef) {
        if !map.is_in_domain(self.domain) {
            self.record_foreign_domain(|| map.atom_domain());
            return;
        }
        self.record_slotted(
            map.gc_slot(),
            |idx| map.set_gc_slot(idx),
            (5, map.address()),
            || GcNode::Map(map.clone()),
        );
    }

    #[inline]
    pub(crate) fn visit_set(&mut self, set: &SetRef) {
        if !set.is_in_domain(self.domain) {
            self.record_foreign_domain(|| set.atom_domain());
            return;
        }
        self.record_slotted(
            set.gc_slot(),
            |idx| set.set_gc_slot(idx),
            (6, set.address()),
            || GcNode::Set(set.clone()),
        );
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
        self.record_slotted(
            cell.gc_slot(),
            |idx| cell.set_gc_slot(idx),
            (7, cell.address()),
            || GcNode::BindingCell(cell.clone()),
        );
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

    #[inline]
    pub(crate) fn visit_realm(&mut self, realm: &Realm) {
        if !realm.atoms().ptr_eq(self.domain) {
            self.record_foreign_domain(|| Some(realm.atoms().clone()));
            return;
        }
        self.record_id((22, Rc::as_ptr(realm) as usize), || {
            GcNode::Realm(Rc::clone(realm))
        });
    }

    #[inline]
    pub(crate) fn visit_dynamic_bindings(&mut self, bindings: &DynamicBindings) {
        self.record_id((23, bindings.address()), || {
            GcNode::DynamicBindings(bindings.clone())
        });
    }

    #[inline]
    pub(crate) fn visit_module_context(&mut self, module: &Rc<ModuleContext>) {
        self.record_id((24, Rc::as_ptr(module) as usize), || {
            GcNode::ModuleContext(Rc::clone(module))
        });
    }

    #[inline]
    pub(crate) fn visit_module_imports(&mut self, imports: &ModuleImports) {
        if !imports.is_empty() {
            self.record_id((25, Rc::as_ptr(imports) as usize), || {
                GcNode::ModuleImports(Rc::clone(imports))
            });
        }
    }

    #[inline]
    pub(crate) fn visit_module_host(&mut self, host: &ModuleHostRef) {
        self.record_id((26, Rc::as_ptr(host) as usize), || {
            GcNode::ModuleHost(Rc::clone(host))
        });
    }

    #[inline]
    pub(crate) fn visit_module_graph(&mut self, graph: &Rc<RefCell<ModuleGraph>>) {
        self.record_id((27, Rc::as_ptr(graph) as usize), || {
            GcNode::ModuleGraph(Rc::clone(graph))
        });
    }

    #[inline]
    pub(crate) fn visit_bytecode(&mut self, bytecode: &Rc<Bytecode>) {
        self.record_id((28, Rc::as_ptr(bytecode) as usize), || {
            GcNode::Bytecode(Rc::clone(bytecode))
        });
    }

    #[inline]
    pub(crate) fn visit_template_cache(&mut self, cache: &Rc<RefCell<Vec<CachedTemplate>>>) {
        self.record_id((29, Rc::as_ptr(cache) as usize), || {
            GcNode::TemplateCache(Rc::clone(cache))
        });
    }

    #[inline]
    pub(crate) fn visit_class_definition(&mut self, class: &Rc<ClassDefinition>) {
        self.record_id((30, Rc::as_ptr(class) as usize), || {
            GcNode::ClassDefinition(Rc::clone(class))
        });
    }

    #[inline]
    pub(crate) fn visit_ic_domain_guard(&mut self, guard: &IcDomainGuard) {
        self.record_id((31, guard.address()), || {
            GcNode::IcDomainGuard(guard.clone())
        });
    }

    #[inline]
    pub(crate) fn visit_array_from_async(&mut self, state: &Rc<RefCell<ArrayFromAsyncState>>) {
        self.record_id((32, Rc::as_ptr(state) as usize), || {
            GcNode::ArrayFromAsync(Rc::clone(state))
        });
    }

    #[inline]
    pub(crate) fn visit_module_namespace_aliases(&mut self, aliases: &Rc<NamespaceAliasMap>) {
        if !aliases.is_empty() {
            self.record_id((33, Rc::as_ptr(aliases) as usize), || {
                GcNode::ModuleNamespaceAliases(Rc::clone(aliases))
            });
        }
    }

    #[inline]
    pub(crate) fn visit_import_meta_slot(&mut self, slot: &ImportMetaSlot) {
        self.record_id((34, Rc::as_ptr(slot) as usize), || {
            GcNode::ImportMetaSlot(Rc::clone(slot))
        });
    }
}

fn push_unique_seed(
    node: GcNode,
    nodes: &mut Vec<SnapshotEntry>,
    index_map: &mut GcIdentityMap<usize>,
) {
    let id = node.identity();
    if let Some(slot) = node.inline_gc_slot() {
        let unvisited = crate::value::heap_rc::GC_SLOT_UNVISITED;
        if slot != unvisited {
            debug_assert!(nodes.get(slot as usize).is_some_and(|e| e.identity == id));
            return;
        }
        let idx = u32::try_from(nodes.len()).expect("GC snapshot exceeds u32::MAX");
        debug_assert!(idx != unvisited);
        node.set_inline_gc_slot(idx);
        nodes.push(SnapshotEntry {
            identity: id,
            node,
            in_degree: 0,
            trial_count: 0,
            marked: false,
        });
        return;
    }
    if let std::collections::hash_map::Entry::Vacant(entry) = index_map.entry(id) {
        let idx = nodes.len();
        entry.insert(idx);
        nodes.push(SnapshotEntry {
            identity: id,
            node,
            in_degree: 0,
            trial_count: 0,
            marked: false,
        });
    }
}

/// Runs a full trial-deletion + ephemeron garbage collection pass across `group`.
/// Returns the number of unreachable primary JS / binding nodes reclaimed.
pub(crate) fn collect_cycles_and_sweep(group: &RuntimeGroup) -> usize {
    let mut visited_domains = Vec::new();
    collect_cycles_and_sweep_inner(group, false, &mut visited_domains)
}

/// Runs a teardown collection pass when no embedder `Runtime`, `Realm`,
/// `HostRoot`, or `EvalOutcome` remains for `group`. Tears down each realm's
/// global environment before trial deletion so host-held values extracted from
/// globals (or `Realm::global_this()`) are no longer pinned by the realm and
/// reclaim on drop; any surviving acyclic external roots are armed so dropping
/// the last handle runs [`sweep_orphaned_domain`] from `*Data::drop`.
pub(crate) fn collect_cycles_and_sweep_orphaned(group: &RuntimeGroup) -> usize {
    let mut visited_domains = Vec::new();
    collect_cycles_and_sweep_inner(group, true, &mut visited_domains)
}

/// Invoked from the cold `*Data::drop` path of a host-held `Value` that outlived
/// its `Runtime`/`Realm` once its `Rc` count reaches zero.
#[cold]
#[inline(never)]
pub(crate) fn sweep_orphaned_domain(domain: &AtomDomain) {
    let gc = domain.gc();
    if gc.is_busy() {
        return;
    }
    let Some(group) = domain.runtime_group_if_live() else {
        return;
    };
    if group.live_services() != 0 {
        return;
    }
    // O(1) amortized guard: if another previously-armed external root still has
    // more strong references than its recorded internal edges, at least one
    // host handle still pins the domain, so defer the final sweep until the
    // last external root drops instead of running O(N^2) passes.
    if let Ok(mut roots) = gc.orphan_roots.try_borrow_mut() {
        while let Some(last) = roots.last() {
            if last.handle.strong_count() > last.internal_refs {
                return;
            }
            roots.pop();
        }
    }
    group.teardown_when_orphaned();
}

#[cold]
fn sweep_orphaned_foreign_domains(
    foreign_domains: Vec<AtomDomain>,
    visited_domains: &mut Vec<usize>,
) {
    for foreign in foreign_domains {
        let id = foreign.identity_ptr();
        if visited_domains.contains(&id) || foreign.gc().is_busy() {
            continue;
        }
        let Some(foreign_group) = foreign.runtime_group_if_live() else {
            continue;
        };
        if foreign_group.live_services() != 0 {
            continue;
        }
        foreign_group.mark_orphaned();
        foreign_group.clear_kept_objects();
        foreign_group.clear_promise_jobs();
        collect_cycles_and_sweep_inner(&foreign_group, true, visited_domains);
    }
}

fn collect_cycles_and_sweep_inner(
    group: &RuntimeGroup,
    arm_orphan_roots: bool,
    visited_domains: &mut Vec<usize>,
) -> usize {
    let atoms = group.atoms();
    let gc = atoms.gc();
    if gc.busy.replace(true) {
        return 0;
    }
    let _busy_guard = BusyGuard(&gc.busy);
    visited_domains.push(atoms.identity_ptr());
    gc.allocation_debt.set(0);
    if arm_orphan_roots {
        #[cfg(test)]
        gc.orphan_collections
            .set(gc.orphan_collections.get().saturating_add(1));
        crate::diagnostics::count!(gc_orphan_collections);
    } else {
        #[cfg(test)]
        gc.normal_collections
            .set(gc.normal_collections.get().saturating_add(1));
        crate::diagnostics::count!(gc_normal_collections);
    }

    let early_orphan_teardown = arm_orphan_roots && !group.has_other_orphaned_groups();

    // Release cached shape transitions whose only strong reference is the LRU cache
    // so any Symbol keys held solely by dead shapes drop before snapshotting.
    // (`early_orphan_teardown` runs this right after tearing down realm globals.)
    if !early_orphan_teardown {
        atoms.sweep_unused_retained_layouts();
    }

    let mut foreign_domains: Vec<AtomDomain> = Vec::new();
    let mut deferred_teardown: Vec<Value> = Vec::new();

    // On orphan teardown (`live_services == 0`), when no *other* orphaned live
    // `RuntimeGroup` exists on this thread, there is no orphaned foreign domain
    // to discover across edges. Clear domain caches and tear down each realm's
    // global environment *before* snapshotting the weak buckets so acyclic
    // global trees drop directly via `Rc` instead of entering `nodes`/`index_map`.
    // When another orphaned group exists on this thread, skip early teardown
    // and execute the full pre-D1 discovery order across all 34 `GcNode` kinds.
    if early_orphan_teardown {
        {
            let mut caches = gc.bound_caches.borrow_mut();
            for entry in caches.items.drain(..) {
                entry.clear_for_domain(atoms);
            }
            caches.prune_at = INITIAL_PRUNE_THRESHOLD;
        }
        {
            let mut shapes = gc.object_shapes.borrow_mut();
            for weak in shapes.items.drain(..) {
                if let Some(shape) = weak.upgrade() {
                    shape.clear_for_domain(atoms);
                }
            }
            shapes.prune_at = INITIAL_PRUNE_THRESHOLD;
        }
        let mut live_realms = Vec::new();
        {
            let mut bucket = gc.realms.borrow_mut();
            bucket.items.retain(|weak| {
                let Some(realm) = weak.upgrade() else {
                    return false;
                };
                live_realms.push(realm);
                true
            });
        }
        for realm in &live_realms {
            realm.teardown_global_environment(&mut deferred_teardown);
        }
        drop(live_realms);
        if !deferred_teardown.is_empty() {
            teardown::release(std::mem::take(&mut deferred_teardown));
        }
        atoms.sweep_unused_retained_layouts();
    }

    // 1. Upgrade live registered weak handles and compact dead buckets first so
    //    `nodes` can be pre-sized in one allocation (and skipped entirely when
    //    zero primary allocations remain).
    fn collect_bucket_seeds<W, T>(
        bucket: &RefCell<WeakBucket<W>>,
        mut upgrade: impl FnMut(&W) -> Option<T>,
        mut wrap: impl FnMut(T) -> GcNode,
        out: &mut Vec<GcNode>,
    ) {
        let mut bucket = bucket.borrow_mut();
        bucket.items.retain(|weak| {
            let Some(v) = upgrade(weak) else {
                return false;
            };
            out.push(wrap(v));
            true
        });
        bucket.prune_at = bucket
            .items
            .len()
            .saturating_mul(2)
            .max(INITIAL_PRUNE_THRESHOLD);
    }
    let mut primary_seeds: Vec<GcNode> = Vec::new();
    collect_bucket_seeds(
        &gc.objects,
        ObjectWeakRef::upgrade,
        GcNode::Object,
        &mut primary_seeds,
    );
    collect_bucket_seeds(
        &gc.arrays,
        ArrayWeakRef::upgrade,
        GcNode::Array,
        &mut primary_seeds,
    );
    collect_bucket_seeds(
        &gc.functions,
        FunctionWeakRef::upgrade,
        GcNode::Function,
        &mut primary_seeds,
    );
    collect_bucket_seeds(
        &gc.proxies,
        ProxyWeakRef::upgrade,
        GcNode::Proxy,
        &mut primary_seeds,
    );
    collect_bucket_seeds(
        &gc.maps,
        MapWeakRef::upgrade,
        GcNode::Map,
        &mut primary_seeds,
    );
    collect_bucket_seeds(
        &gc.sets,
        SetWeakRef::upgrade,
        GcNode::Set,
        &mut primary_seeds,
    );
    collect_bucket_seeds(&gc.realms, Weak::upgrade, GcNode::Realm, &mut primary_seeds);

    let mut reclaimed = 0usize;
    if primary_seeds.is_empty() {
        if arm_orphan_roots {
            if !early_orphan_teardown {
                {
                    let mut caches = gc.bound_caches.borrow_mut();
                    for entry in caches.items.drain(..) {
                        entry.clear_for_domain(atoms);
                    }
                    caches.prune_at = INITIAL_PRUNE_THRESHOLD;
                }
                {
                    let mut shapes = gc.object_shapes.borrow_mut();
                    for weak in shapes.items.drain(..) {
                        if let Some(shape) = weak.upgrade() {
                            shape.clear_for_domain(atoms);
                        }
                    }
                    shapes.prune_at = INITIAL_PRUNE_THRESHOLD;
                }
            }
            if let Ok(mut roots) = gc.orphan_roots.try_borrow_mut() {
                roots.clear();
            }
            gc.debt_threshold.set(compute_next_debt_threshold(0));
            group.prune_dead_realms();
            drop(_busy_guard);
            return 0;
        }
        gc.debt_threshold.set(compute_next_debt_threshold(0));
        group.prune_dead_realms();
    } else {
        let initial_cap = primary_seeds.len().saturating_mul(2);
        let mut nodes = SnapshotNodes(Vec::with_capacity(initial_cap));
        let mut index_map: GcIdentityMap<usize> = GcIdentityMap::default();
        for seed in primary_seeds {
            push_unique_seed(seed, &mut nodes, &mut index_map);
        }

        // Transitively discover all reachable GcNodes (BindingCells, ScopeLeases, Accessors, etc.)
        // while accumulating exact physical `in_degree` counts in the same pass.
        let mut cursor = 0;
        while cursor < nodes.len() {
            let current = nodes[cursor].node.clone();
            if early_orphan_teardown {
                match &current {
                    GcNode::Realm(realm) => {
                        realm.teardown_global_environment(&mut deferred_teardown);
                    }
                    GcNode::Bytecode(v) => v.clear_cycle_edges(atoms),
                    GcNode::IcDomainGuard(v) => v.clear_cycle_edges(atoms),
                    GcNode::TemplateCache(_) => {
                        current.clear_cycle_edges(atoms, &mut deferred_teardown);
                    }
                    GcNode::ModuleGraph(v) => {
                        if let Ok(mut graph) = v.try_borrow_mut() {
                            graph.demote_cached_namespaces(&mut deferred_teardown);
                        }
                    }
                    _ => {}
                }
            }
            let mut visitor = GcVisitor {
                domain: atoms,
                action: VisitorAction::Discover {
                    nodes: &mut nodes,
                    index_map: &mut index_map,
                    foreign_domains: &mut foreign_domains,
                },
            };
            current.visit_edges(&mut visitor);
            drop(current);
            cursor += 1;
        }

        let need_trial_delete_pass = arm_orphan_roots && !early_orphan_teardown;
        if need_trial_delete_pass {
            {
                let mut caches = gc.bound_caches.borrow_mut();
                for entry in caches.items.drain(..) {
                    entry.clear_for_domain(atoms);
                }
                caches.prune_at = INITIAL_PRUNE_THRESHOLD;
            }
            {
                let mut shapes = gc.object_shapes.borrow_mut();
                for weak in shapes.items.drain(..) {
                    if let Some(shape) = weak.upgrade() {
                        shape.clear_for_domain(atoms);
                    }
                }
                shapes.prune_at = INITIAL_PRUNE_THRESHOLD;
            }
            for entry in &nodes.0 {
                match &entry.node {
                    GcNode::Realm(realm) => {
                        realm.teardown_global_environment(&mut deferred_teardown);
                    }
                    GcNode::Bytecode(v) => v.clear_cycle_edges(atoms),
                    GcNode::IcDomainGuard(v) => v.clear_cycle_edges(atoms),
                    GcNode::TemplateCache(_) => {
                        entry.node.clear_cycle_edges(atoms, &mut deferred_teardown);
                    }
                    GcNode::ModuleGraph(v) => {
                        if let Ok(mut graph) = v.try_borrow_mut() {
                            graph.demote_cached_namespaces(&mut deferred_teardown);
                        }
                    }
                    _ => {}
                }
            }
        }
        // Release any non-discovered values removed above before measuring
        // `strong_count` so `deferred_teardown` never inflates `trial_count`.
        if !deferred_teardown.is_empty() {
            teardown::release(std::mem::take(&mut deferred_teardown));
        }

        // Record exact external+internal strong count (excluding `nodes`'s single handle),
        // and directly subtract `in_degree` on the single-pass path (`!need_trial_delete_pass`).
        let mut initial_counts: Vec<usize> = if arm_orphan_roots {
            Vec::with_capacity(nodes.len())
        } else {
            Vec::new()
        };
        if need_trial_delete_pass {
            for entry in &mut nodes.0 {
                let strong = entry.node.strong_count();
                debug_assert!(strong >= 1);
                let base = strong - 1;
                entry.trial_count = base;
                initial_counts.push(base);
            }
            // 2. Trial deletion: subtract every physical owning edge inside the snapshot.
            for idx in 0..nodes.len() {
                let current = nodes[idx].node.clone();
                let mut visitor = GcVisitor {
                    domain: atoms,
                    action: VisitorAction::TrialDelete {
                        nodes: &mut nodes,
                        index_map: &index_map,
                    },
                };
                current.visit_edges(&mut visitor);
            }
        } else {
            for entry in &mut nodes.0 {
                let strong = entry.node.strong_count();
                debug_assert!(strong >= 1);
                let base = strong - 1;
                debug_assert!(
                    base >= entry.in_degree,
                    "single-pass in_degree overflow on GC node kind {}",
                    (entry.identity >> 56) as u8
                );
                entry.trial_count = base.saturating_sub(entry.in_degree);
                if arm_orphan_roots {
                    initial_counts.push(base);
                }
            }
        }

        // 3. Seed mark queue with externally rooted nodes (`trial_count > 0`).
        let mut mark_queue: VecDeque<usize> = VecDeque::new();
        let mut new_orphan_roots: Vec<OrphanRoot> = Vec::new();
        for (idx, entry) in nodes.iter_mut().enumerate() {
            if entry.trial_count > 0 {
                entry.marked = true;
                if arm_orphan_roots && let Some(handle) = entry.node.arm_orphan_sweep() {
                    let internal_refs = initial_counts[idx].saturating_sub(entry.trial_count);
                    new_orphan_roots.push(OrphanRoot {
                        handle,
                        internal_refs,
                    });
                }
                mark_queue.push_back(idx);
            }
        }
        if arm_orphan_roots && let Ok(mut roots) = gc.orphan_roots.try_borrow_mut() {
            *roots = new_orphan_roots;
        }

        // 4. Strong reachability + O(V + E) linear-time Ephemeron fixed-point solver.
        if !mark_queue.is_empty() {
            let mut ephemeron_waiters: GcIdentityMap<Vec<usize>> = GcIdentityMap::default();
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
                        let unvisited = crate::value::heap_rc::GC_SLOT_UNVISITED;
                        for (weak_key, val) in slots.entries_iter() {
                            let val_slot = crate::value::WeakTarget::value_gc_slot(val);
                            if val_slot == unvisited {
                                continue;
                            }
                            let val_idx = val_slot as usize;
                            if nodes[val_idx].marked || !weak_key.is_alive() {
                                continue;
                            }
                            let key_slot = weak_key.gc_slot();
                            if key_slot != unvisited {
                                let key_idx = key_slot as usize;
                                if nodes[key_idx].marked {
                                    nodes[val_idx].marked = true;
                                    mark_queue.push_back(val_idx);
                                } else {
                                    let key_id = pack_gc_id(weak_key.identity());
                                    ephemeron_waiters.entry(key_id).or_default().push(val_idx);
                                }
                            } else {
                                // Key is alive outside the snapshot (external root).
                                nodes[val_idx].marked = true;
                                mark_queue.push_back(val_idx);
                            }
                        }
                    });
                }

                let mut visitor = GcVisitor {
                    domain: atoms,
                    action: VisitorAction::MarkStrong {
                        nodes: &mut nodes,
                        index_map: &index_map,
                        mark_queue: &mut mark_queue,
                    },
                };
                current.visit_edges(&mut visitor);
            }

            // 5. Sweep dead/unmarked keys from marked WeakMaps before tearing down unmarked nodes.
            for entry in &nodes.0 {
                if entry.marked
                    && let GcNode::Object(ref obj) = entry.node
                    && obj.is_weak_map()
                {
                    obj.with_weak_map_mut(|slots| {
                        let unvisited = crate::value::heap_rc::GC_SLOT_UNVISITED;
                        slots.sweep_with_predicate(
                            |weak_key| {
                                let key_slot = weak_key.gc_slot();
                                key_slot == unvisited || nodes[key_slot as usize].marked
                            },
                            &mut deferred_teardown,
                        );
                    });
                }
            }
        }

        // 6. Sever outgoing edges on all unmarked nodes while `nodes` keeps each allocation pinned,
        //    and update the live-proportional auto-GC threshold from surviving tracked allocations.
        #[cfg(feature = "perf-counters")]
        {
            let snapshot_len = nodes.len() as u64;
            crate::diagnostics::update(|counters| counters.gc_snapshot_nodes += snapshot_len);
        }
        let mut surviving_tracked = 0usize;
        for entry in &nodes.0 {
            if entry.marked {
                if entry.node.is_tracked_allocation() {
                    surviving_tracked += 1;
                }
            } else {
                if entry.node.is_primary() {
                    reclaimed += 1;
                }
                entry.node.clear_cycle_edges(atoms, &mut deferred_teardown);
            }
        }
        gc.debt_threshold
            .set(compute_next_debt_threshold(surviving_tracked));

        // Drop snapshot vector and iteratively release any deferred ownership chains.
        drop(nodes);
        drop(index_map);
        if !deferred_teardown.is_empty() {
            teardown::release(deferred_teardown);
        }

        // Sweep any cached layouts whose last receiver was part of a reclaimed cycle,
        // and prune dead realm entries from the communicating-realm registry.
        atoms.sweep_unused_retained_layouts();
        group.prune_dead_realms();
    }

    if arm_orphan_roots {
        // No embedder handle can observe WeakSet/WeakMap/FinalizationRegistry
        // cleanup jobs on an orphaned RuntimeGroup; avoid re-queuing jobs.
        drop(_busy_guard);
        if !foreign_domains.is_empty() {
            sweep_orphaned_foreign_domains(foreign_domains, visited_domains);
        }
        return reclaimed;
    }

    // 7. Sweep dead WeakSet/WeakMap buckets and enqueue FinalizationRegistry cleanup jobs.
    let registries_to_enqueue = weak_sweep::sweep_weak_collections_and_collect_registries(gc);

    drop(_busy_guard);
    for registry in registries_to_enqueue {
        group.push_promise_job(PromiseJob::FinalizationCleanup { registry });
    }
    if !foreign_domains.is_empty() {
        sweep_orphaned_foreign_domains(foreign_domains, visited_domains);
    }

    reclaimed
}
