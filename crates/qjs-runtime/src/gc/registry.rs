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
/// Minimum weighted retained live-bucket score before a synchronous safepoint
/// triggers mid-turn cycle collection. Updated only when `WeakBucket::retain`
/// observes still-alive weak entries (so short-lived acyclic objects reclaimed
/// by `Rc` never inflate it) and reset to the exact post-GC live bucket score
/// after every collection.
pub(crate) const SYNC_GC_MIN_LIVE_THRESHOLD: usize = 147_456;
/// Each non-first realm adds `CHILD_REALM_DEBT` (`4_096`) to allocation debt, so
/// `$262.createRealm`-heavy runs trigger a full GC roughly every 8 realms at
/// quiescent boundaries (`32_768 / 4_096 = 8`).
const CHILD_REALM_DEBT: usize = 4_096;
pub(super) const INITIAL_PRUNE_THRESHOLD: usize = 4_096;

/// Weighted retention pressure for a primary bucket's live entry count:
/// - `Function` closures retain `FunctionData` + `upvalues` + `BindingCell`s +
///   `ScopeLease`s + `ActivationContext`/`CreationContext` (~8× heap/cycle-graph
///   weight per entry).
/// - `Object`/`Map`/`Set`/`Proxy` entries carry weight 1 (pure primitive leaf
///   `ObjectRef`s are already excluded from `gc.objects`).
/// - `Array` entries carry weight 1/2 (small primitive tuple arrays such as
///   `[a, b]` still register in `gc.arrays` and carry lower per-entry weight).
#[inline(always)]
pub(super) const fn weighted_live_score(live: usize, shift_left: u32, shift_right: u32) -> usize {
    (live.saturating_mul(1usize << shift_left)) >> shift_right
}

pub(super) const WEIGHT_OBJECT: (u32, u32) = (0, 0);
pub(super) const WEIGHT_ARRAY: (u32, u32) = (0, 1);
pub(super) const WEIGHT_FUNCTION: (u32, u32) = (3, 0);
pub(super) const WEIGHT_CONTAINER: (u32, u32) = (0, 0);

#[inline]
pub(crate) fn compute_next_debt_threshold(surviving_tracked: usize) -> usize {
    surviving_tracked
        .saturating_add(surviving_tracked / 2)
        .max(AUTO_GC_MIN_DEBT_THRESHOLD)
}

#[inline]
pub(crate) fn compute_next_sync_live_threshold(surviving_registered: usize) -> usize {
    surviving_registered
        .saturating_mul(2)
        .max(SYNC_GC_MIN_LIVE_THRESHOLD)
}

pub(super) struct WeakBucket<W> {
    pub(super) items: Vec<W>,
    pub(super) prune_at: usize,
    pub(super) last_live: usize,
}

impl<W> Default for WeakBucket<W> {
    fn default() -> Self {
        Self {
            items: Vec::new(),
            prune_at: INITIAL_PRUNE_THRESHOLD,
            last_live: 0,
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

    #[inline]
    fn push_tracked(
        &mut self,
        item: W,
        can_prune: bool,
        gc: &GcWeakLists,
        weight: (u32, u32),
        mut is_alive: impl FnMut(&W) -> bool,
    ) {
        if can_prune && self.items.len() >= self.prune_at {
            self.prune_and_account(gc, weight, &mut is_alive);
        }
        self.items.push(item);
    }

    #[cold]
    #[inline(never)]
    fn prune_and_account(
        &mut self,
        gc: &GcWeakLists,
        weight: (u32, u32),
        is_alive: &mut dyn FnMut(&W) -> bool,
    ) {
        self.items.retain(is_alive);
        let new_live = self.items.len();
        let old_score = weighted_live_score(self.last_live, weight.0, weight.1);
        let new_score = weighted_live_score(new_live, weight.0, weight.1);
        self.last_live = new_live;
        let updated = gc
            .retained_live_estimate
            .get()
            .saturating_sub(old_score)
            .saturating_add(new_score);
        gc.retained_live_estimate.set(updated);
        if updated >= gc.sync_live_threshold.get() {
            gc.notify_sync_gc_pending();
        }
        self.prune_at = new_live
            .saturating_add(new_live / 2)
            .max(INITIAL_PRUNE_THRESHOLD);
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
    pub(super) retained_live_estimate: Cell<usize>,
    pub(super) sync_live_threshold: Cell<usize>,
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
    pub(super) group_weak: RefCell<Weak<crate::context::GroupState>>,
}

impl Default for GcWeakLists {
    fn default() -> Self {
        Self {
            busy: Cell::new(false),
            orphaned: Cell::new(false),
            allocation_debt: Cell::new(0),
            debt_threshold: Cell::new(AUTO_GC_MIN_DEBT_THRESHOLD),
            retained_live_estimate: Cell::new(0),
            sync_live_threshold: Cell::new(SYNC_GC_MIN_LIVE_THRESHOLD),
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
            group_weak: RefCell::default(),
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

    pub(crate) fn attach_group(&self, group: Weak<crate::context::GroupState>) {
        *self.group_weak.borrow_mut() = group;
    }

    #[cold]
    #[inline(never)]
    pub(super) fn notify_sync_gc_pending(&self) {
        if let Ok(weak) = self.group_weak.try_borrow()
            && let Some(state) = weak.upgrade()
        {
            crate::context::RuntimeGroup::from_state(state).set_sync_gc_pending(true);
        }
    }

    #[inline(always)]
    pub(crate) fn should_collect_sync(&self) -> bool {
        self.retained_live_estimate.get() >= self.sync_live_threshold.get()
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
    pub(crate) fn retained_live_estimate(&self) -> usize {
        self.retained_live_estimate.get()
    }

    #[inline]
    #[cfg(test)]
    pub(crate) fn sync_live_threshold(&self) -> usize {
        self.sync_live_threshold.get()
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
        self.objects.borrow_mut().push_tracked(
            object.downgrade(),
            can_prune,
            self,
            WEIGHT_OBJECT,
            ObjectWeakRef::is_alive,
        );
    }

    /// Registers a previously untracked `ObjectRef` once it acquires a
    /// cycle-capable edge. Does not re-increment `allocation_debt` because
    /// creation already called [`Self::bump_untracked_object_debt`].
    #[cold]
    #[inline(never)]
    pub(crate) fn register_object_lazy(&self, object: &ObjectRef) {
        let can_prune = !self.busy.get();
        self.objects.borrow_mut().push_tracked(
            object.downgrade(),
            can_prune,
            self,
            WEIGHT_OBJECT,
            ObjectWeakRef::is_alive,
        );
    }

    #[inline]
    pub(crate) fn register_array(&self, array: &ArrayRef) {
        let can_prune = !self.busy.get();
        self.bump_debt();
        self.arrays.borrow_mut().push_tracked(
            array.downgrade(),
            can_prune,
            self,
            WEIGHT_ARRAY,
            ArrayWeakRef::is_alive,
        );
    }

    #[inline]
    pub(crate) fn register_function(&self, function: &Function) {
        let can_prune = !self.busy.get();
        self.bump_debt();
        self.functions.borrow_mut().push_tracked(
            function.downgrade(),
            can_prune,
            self,
            WEIGHT_FUNCTION,
            FunctionWeakRef::is_alive,
        );
    }

    #[inline]
    pub(crate) fn register_proxy(&self, proxy: &ProxyRef) {
        let can_prune = !self.busy.get();
        self.bump_debt();
        self.proxies.borrow_mut().push_tracked(
            proxy.downgrade(),
            can_prune,
            self,
            WEIGHT_CONTAINER,
            ProxyWeakRef::is_alive,
        );
    }

    #[inline]
    pub(crate) fn register_map(&self, map: &MapRef) {
        let can_prune = !self.busy.get();
        self.bump_debt();
        self.maps.borrow_mut().push_tracked(
            map.downgrade(),
            can_prune,
            self,
            WEIGHT_CONTAINER,
            MapWeakRef::is_alive,
        );
    }

    #[inline]
    pub(crate) fn register_set(&self, set: &SetRef) {
        let can_prune = !self.busy.get();
        self.bump_debt();
        self.sets.borrow_mut().push_tracked(
            set.downgrade(),
            can_prune,
            self,
            WEIGHT_CONTAINER,
            SetWeakRef::is_alive,
        );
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
            let updated = self
                .retained_live_estimate
                .get()
                .saturating_add(CHILD_REALM_DEBT);
            self.retained_live_estimate.set(updated);
            if updated >= self.sync_live_threshold.get() {
                self.notify_sync_gc_pending();
            }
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
