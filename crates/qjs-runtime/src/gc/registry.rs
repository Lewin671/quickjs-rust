//! Per-domain GC weak-handle registries, allocation debt tracking, and orphan root handles.

use std::{
    cell::{Cell, RefCell},
    rc::{Rc, Weak},
};

use crate::{
    ArrayRef, Function, MapRef, ObjectRef, SetRef,
    bytecode::BoundDomainCaches,
    context::{Realm, RealmState},
    function::FunctionWeakRef,
    proxy::{ProxyRef, ProxyWeakRef},
    value::{ArrayWeakRef, MapWeakRef, ObjectLiteralShape, ObjectWeakRef, SetWeakRef},
};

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
pub(super) const INITIAL_PRUNE_THRESHOLD: usize = 4_096;

#[inline]
pub(crate) fn compute_next_debt_threshold(surviving_tracked: usize) -> usize {
    surviving_tracked
        .saturating_add(surviving_tracked / 2)
        .max(AUTO_GC_MIN_DEBT_THRESHOLD)
}

pub(super) struct WeakBucket<W> {
    pub(super) items: Vec<W>,
    pub(super) prune_at: usize,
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

pub(super) enum OrphanWeakHandle {
    Object(ObjectWeakRef),
    Array(ArrayWeakRef),
    Function(FunctionWeakRef),
    Proxy(ProxyWeakRef),
    Map(MapWeakRef),
    Set(SetWeakRef),
}

impl OrphanWeakHandle {
    #[inline]
    pub(super) fn strong_count(&self) -> usize {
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

pub(super) struct OrphanRoot {
    pub(super) handle: OrphanWeakHandle,
    pub(super) internal_refs: usize,
}

pub(crate) struct GcWeakLists {
    pub(super) busy: Cell<bool>,
    pub(super) orphaned: Cell<bool>,
    pub(super) allocation_debt: Cell<usize>,
    pub(super) debt_threshold: Cell<usize>,
    #[cfg(test)]
    pub(super) normal_collections: Cell<usize>,
    #[cfg(test)]
    pub(super) orphan_collections: Cell<usize>,
    pub(super) objects: RefCell<WeakBucket<ObjectWeakRef>>,
    pub(super) arrays: RefCell<WeakBucket<ArrayWeakRef>>,
    pub(super) functions: RefCell<WeakBucket<FunctionWeakRef>>,
    pub(super) proxies: RefCell<WeakBucket<ProxyWeakRef>>,
    pub(super) maps: RefCell<WeakBucket<MapWeakRef>>,
    pub(super) sets: RefCell<WeakBucket<SetWeakRef>>,
    pub(super) weak_maps: RefCell<WeakBucket<ObjectWeakRef>>,
    pub(super) weak_sets: RefCell<WeakBucket<ObjectWeakRef>>,
    pub(super) finalization_registries: RefCell<WeakBucket<ObjectWeakRef>>,
    pub(super) realms: RefCell<WeakBucket<Weak<RealmState>>>,
    pub(super) bound_caches: RefCell<WeakBucket<BoundDomainCaches>>,
    pub(super) object_shapes: RefCell<WeakBucket<Weak<ObjectLiteralShape>>>,
    pub(super) orphan_roots: RefCell<Vec<OrphanRoot>>,
}

impl Default for GcWeakLists {
    fn default() -> Self {
        Self {
            busy: Cell::new(false),
            orphaned: Cell::new(false),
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
    #[inline(always)]
    fn bump_debt(&self) {
        if !self.busy.get() {
            self.allocation_debt
                .set(self.allocation_debt.get().saturating_add(1));
        }
    }

    /// Accounts for a leaf `ObjectRef` that carries no cycle-capable edges and
    /// therefore defers weak-bucket registration until a cycle-capable edge is
    /// written to it. Keeps `allocation_debt` faithful for end-of-turn GC and
    /// `FinalizationRegistry` drains without touching `WeakBucket` or `HeapWeak`.
    #[inline(always)]
    pub(crate) fn bump_untracked_object_debt(&self) {
        self.bump_debt();
    }

    #[inline(always)]
    pub(crate) fn set_orphaned(&self, value: bool) {
        self.orphaned.set(value);
    }

    #[inline(always)]
    pub(crate) fn should_drop_unregistered_orphaned(&self) -> bool {
        self.orphaned.get() && !self.busy.get()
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

    /// Registers a previously untracked `ObjectRef` once it acquires a
    /// cycle-capable edge. Does not re-increment `allocation_debt` because
    /// creation already called [`Self::bump_untracked_object_debt`].
    #[cold]
    #[inline(never)]
    pub(crate) fn register_object_lazy(&self, object: &ObjectRef) {
        let can_prune = !self.busy.get();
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

pub(super) struct BusyGuard<'a>(pub(super) &'a Cell<bool>);

impl Drop for BusyGuard<'_> {
    fn drop(&mut self) {
        self.0.set(false);
    }
}
