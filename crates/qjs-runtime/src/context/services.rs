//! Services at the existing communicating-realm/atom boundary. Registry entries
//! are weak metadata; they neither retain realms nor copy global values. The
//! register-stack pool owns only cleared value/header capacity, bounded and
//! dropped with the services; semantic activations never enter that pool.
//!
//! `GroupState::live_services` counts active [`RuntimeServices`] owners
//! (`Runtime`, `Realm`, `HostRoot`, `EvalOutcome`). While `live_services > 0`
//! (including while any host callback such as an interrupt handler or module
//! resolver retains a `Realm` clone), realms keep full semantics. Dropping the
//! last owner invokes [`RuntimeGroup::teardown_when_orphaned`], which clears
//! `kept_alive` and `promise_jobs`, tears down each realm's global environment
//! (own global properties, global bindings, and realm-owned runtime caches),
//! and runs per-domain orphan cycle collection (`gc.rs`). Host-held values stay
//! memory-safe with their own data and prototype chain: held functions keep
//! working (including syntax and realm intrinsics), except that global
//! identifier references throw `ReferenceError` and `globalThis` as an
//! identifier is gone, so `typeof globalThis` is `"undefined"`.
use super::{Realm, realm::RealmState};
use crate::{ObjectRef, property::atom::AtomDomain, stack_policy::StackPolicy};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::{Rc, Weak},
};

// Thread-local count of currently live `RuntimeGroup`s that have entered
// orphan teardown (`live_services == 0`). Because `RuntimeGroup`, `AtomDomain`,
// and `Value` are `!Send`, cross-runtime foreign references can only exist on
// the same OS thread. When no *other* orphaned group exists on this thread,
// orphan teardown can safely clear global environments and release acyclic
// global trees before building the cycle-GC snapshot.
thread_local! {
    static ORPHANED_LIVE_GROUPS: Cell<usize> = const { Cell::new(0) };
}

#[cfg(test)]
pub(crate) fn orphaned_live_group_count() -> usize {
    ORPHANED_LIVE_GROUPS.with(Cell::get)
}

pub(crate) struct GroupState {
    atoms: AtomDomain,
    realms: RefCell<HashMap<usize, Weak<RealmState>>>,
    promise_jobs: RefCell<Vec<crate::promise::PromiseJob>>,
    kept_alive: RefCell<Vec<crate::Value>>,
    cleanup_at: Cell<usize>,
    multiple_realms: Cell<bool>,
    live_services: Cell<usize>,
    orphaned_registered: Cell<bool>,
    /// Latch set on the cold `WeakBucket::prune_and_account` path once the
    /// weighted live-bucket score reaches `sync_live_threshold` and cleared at
    /// the start of every cycle GC. Enables a 1-deref `Cell<bool>` check at
    /// synchronous call/frame safepoints.
    sync_gc_pending: Cell<bool>,
    stack_policy: Rc<StackPolicy>,
}

impl Drop for GroupState {
    fn drop(&mut self) {
        if self.orphaned_registered.get() {
            let _ = ORPHANED_LIVE_GROUPS.try_with(|count| {
                count.set(count.get().saturating_sub(1));
            });
        }
    }
}
#[derive(Clone)]
pub(crate) struct RuntimeGroup(Rc<GroupState>);
impl RuntimeGroup {
    pub(crate) fn from_state(state: Rc<GroupState>) -> Self {
        Self(state)
    }
    pub(crate) fn for_atoms(atoms: &AtomDomain) -> Self {
        if let Some(group) = atoms.runtime_group().borrow().upgrade() {
            return Self(group);
        }
        Self::with_stack_policy(atoms, Rc::new(StackPolicy::default()))
    }
    pub(crate) fn with_stack_policy(atoms: &AtomDomain, stack_policy: Rc<StackPolicy>) -> Self {
        let group = Rc::new(GroupState {
            atoms: atoms.clone(),
            realms: RefCell::default(),
            promise_jobs: RefCell::default(),
            kept_alive: RefCell::default(),
            cleanup_at: Cell::new(32),
            multiple_realms: Cell::new(false),
            live_services: Cell::new(0),
            orphaned_registered: Cell::new(false),
            sync_gc_pending: Cell::new(false),
            stack_policy,
        });
        let weak = Rc::downgrade(&group);
        *atoms.runtime_group().borrow_mut() = weak.clone();
        atoms.gc().attach_group(weak);
        Self(group)
    }
    #[inline]
    pub(crate) fn live_services(&self) -> usize {
        self.0.live_services.get()
    }
    #[inline]
    fn increment_live_services(&self) {
        if self.0.orphaned_registered.replace(false) {
            self.0.atoms.gc().set_orphaned(false);
            let _ = ORPHANED_LIVE_GROUPS.try_with(|count| {
                count.set(count.get().saturating_sub(1));
            });
        }
        self.0
            .live_services
            .set(self.0.live_services.get().saturating_add(1));
    }
    #[inline]
    pub(crate) fn mark_orphaned(&self) {
        if !self.0.orphaned_registered.replace(true) {
            let _ = ORPHANED_LIVE_GROUPS.try_with(|count| {
                count.set(count.get().saturating_add(1));
            });
        }
    }
    #[inline]
    pub(crate) fn has_other_orphaned_groups(&self) -> bool {
        let self_contrib = usize::from(self.0.orphaned_registered.get());
        ORPHANED_LIVE_GROUPS
            .try_with(|count| count.get() > self_contrib)
            .unwrap_or(true)
    }
    #[inline]
    fn decrement_live_services(&self) -> usize {
        let next = self.0.live_services.get().saturating_sub(1);
        self.0.live_services.set(next);
        next
    }
    #[inline]
    pub(crate) fn stack_policy(&self) -> &Rc<StackPolicy> {
        &self.0.stack_policy
    }
    pub(crate) fn push_promise_job(&self, job: crate::promise::PromiseJob) {
        self.0.promise_jobs.borrow_mut().push(job);
    }
    pub(crate) fn has_promise_jobs(&self) -> bool {
        !self.0.promise_jobs.borrow().is_empty()
    }
    pub(crate) fn take_promise_jobs(&self) -> Vec<crate::promise::PromiseJob> {
        std::mem::take(&mut *self.0.promise_jobs.borrow_mut())
    }
    pub(crate) fn prepend_promise_jobs(&self, mut deferred: Vec<crate::promise::PromiseJob>) {
        let mut jobs = self.0.promise_jobs.borrow_mut();
        deferred.append(&mut *jobs);
        *jobs = deferred;
    }
    /// ECMA-262 `AddToKeptObjects(value)`.
    pub(crate) fn keep_alive(&self, value: crate::Value) {
        self.0.kept_alive.borrow_mut().push(value);
    }
    /// ECMA-262 `ClearKeptObjects()`.
    pub(crate) fn clear_kept_objects(&self) {
        let mut kept = std::mem::take(&mut *self.0.kept_alive.borrow_mut());
        if kept.is_empty() {
            return;
        }
        let mut pending = Vec::new();
        for value in &mut kept {
            crate::value::teardown::defer_if_last(value, &mut pending);
        }
        drop(kept);
        if !pending.is_empty() {
            crate::value::teardown::release(pending);
        }
    }
    pub(crate) fn clear_promise_jobs(&self) {
        let jobs = std::mem::take(&mut *self.0.promise_jobs.borrow_mut());
        if jobs.is_empty() {
            return;
        }
        let mut pending = Vec::new();
        for job in jobs {
            job.defer_children(&mut pending);
        }
        if !pending.is_empty() {
            crate::value::teardown::release(pending);
        }
    }
    /// Tears down each realm's global environment and collects unreachable
    /// cycles once the last embedder handle (`Runtime`, `Realm`, `HostRoot`, or
    /// `EvalOutcome`) for this group has dropped. Any host-held `Value` stays
    /// memory-safe with its own data and prototype chain (held functions
    /// reading globals observe the torn-down realm, e.g. `ReferenceError`);
    /// orphan-sweep arming on `*Data::drop` reclaims the remaining subgraph and
    /// `AtomDomain` when the final acyclic host handle drops. Direct host-held
    /// self-cycles not rooted through a global (e.g. `class K { static s = K }`)
    /// are a known limit and should be dropped before `Runtime`.
    pub(crate) fn teardown_when_orphaned(&self) {
        self.mark_orphaned();
        self.clear_kept_objects();
        self.clear_promise_jobs();
        crate::gc::collect_cycles_and_sweep_orphaned(self);
    }
    pub(crate) fn prune_dead_realms(&self) {
        if let Ok(mut realms) = self.0.realms.try_borrow_mut() {
            realms.retain(|_, realm| realm.strong_count() != 0);
            self.0.multiple_realms.set(realms.len() > 1);
            self.0
                .cleanup_at
                .set(realms.len().saturating_mul(2).max(32));
        }
    }
    pub(crate) fn should_collect_for_debt(&self) -> bool {
        self.0.atoms.gc().should_collect_for_debt()
    }
    pub(crate) fn has_live_finalization_registries(&self) -> bool {
        self.0.atoms.gc().has_live_finalization_registries()
    }
    pub(crate) fn collect_for_debt_if_quiescent(&self) {
        if self.0.stack_policy.js_frames() == 0 && self.should_collect_for_debt() {
            self.collect_garbage_from_host();
        }
    }
    #[inline(always)]
    pub(crate) fn set_sync_gc_pending(&self, pending: bool) {
        self.0.sync_gc_pending.set(pending);
    }
    /// Triggers a mid-turn cycle collection at a clean zero-borrow safepoint
    /// when cycle-capable retained live pressure reaches the live-proportional
    /// synchronous threshold. Uses [`Self::collect_garbage_from_js`] so
    /// `kept_alive` (`WeakRef` `KeepDuringJob`) stays intact and
    /// `FinalizationRegistry` callbacks are only queued for job boundaries.
    #[inline(always)]
    pub(crate) fn maybe_collect_for_sync_debt(&self) {
        if self.0.sync_gc_pending.get() {
            self.collect_for_sync_debt_cold();
        }
    }
    #[cold]
    #[inline(never)]
    fn collect_for_sync_debt_cold(&self) {
        if !self.0.atoms.gc().should_collect_sync()
            || self.0.atoms.gc().is_busy()
            || self.0.stack_policy.is_native_stack_exhausted()
        {
            return;
        }
        self.collect_garbage_from_js();
    }
    pub(crate) fn collect_garbage_from_host(&self) -> usize {
        if self.0.stack_policy.js_frames() == 0 {
            self.clear_kept_objects();
        }
        crate::gc::collect_cycles_and_sweep(self)
    }
    pub(crate) fn collect_garbage_from_js(&self) -> usize {
        crate::gc::collect_cycles_and_sweep(self)
    }
    pub(crate) fn register(&self, realm: &Realm) {
        if let Some(crate::ValueOwned::Object(global)) =
            realm.global_this().map(crate::Value::into_owned)
        {
            let mut realms = self.0.realms.borrow_mut();
            realms.insert(global.address(), Rc::downgrade(realm));
            if realms.len() >= self.0.cleanup_at.get() {
                realms.retain(|_, realm| realm.strong_count() != 0);
                self.0
                    .cleanup_at
                    .set(realms.len().saturating_mul(2).max(32));
            }
            self.0.multiple_realms.set(realms.len() > 1);
        }
    }
    pub(crate) fn global_realm(&self, object: &ObjectRef) -> Option<Realm> {
        let realms = self.0.realms.borrow();
        let addr = object.address();
        let weak = if realms.len() == 1 {
            let (&key, value) = realms.iter().next()?;
            (key == addr).then_some(value)?
        } else {
            realms.get(&addr)?
        };
        let realm = weak.upgrade()?;
        realm.is_global_object(object).then_some(realm)
    }
    pub(crate) fn ptr_eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
    pub(crate) fn has_foreign_realms(&self) -> bool {
        self.0.multiple_realms.get()
    }
    pub(crate) fn atoms(&self) -> &AtomDomain {
        &self.0.atoms
    }
}

/// Resolver ownership stays with ScriptOrModule; this service selects that
/// canonical host and never creates a second loader or job queue.
#[derive(Default)]
pub(crate) struct HostServices;
impl HostServices {
    pub(crate) fn module<'a>(
        &self,
        creation: &'a super::CreationContext,
    ) -> Option<&'a crate::module::ModuleHostRef> {
        creation.referrer.host()
    }
}

pub(crate) struct RuntimeServices {
    /// Active execution stack owned permanently by `RuntimeServices`. Placed
    /// first so `&self.runtime.active_storage` sits at offset 0 on hot VM paths.
    pub(crate) active_storage: crate::bytecode::frame_bank::FrameStorage,
    pub(crate) stack_policy: Rc<StackPolicy>,
    pub(crate) binding_debug: crate::binding::BindingDebug,
    pub(crate) group: RuntimeGroup,
    pub(crate) host: HostServices,
    #[cfg(feature = "agents")]
    pub(crate) agent: Option<crate::agent::AgentContextRef>,
    /// Cleared owning register/header stacks; no activation identity is pooled.
    pub(crate) frame_stacks: crate::bytecode::frame_bank::StackPool,
    /// Outer active stacks temporarily stashed while a suspendable generator or
    /// async body runs on its own detached `FrameStorage` (heap-backed so
    /// recursive `yield*` frames never carry `FrameStorage` on the Rust stack).
    pub(crate) saved_active_storages: Vec<crate::bytecode::frame_bank::FrameStorage>,
    /// True for stack-scoped bootstrap facades used to realize lazy built-ins;
    /// skips `live_services` accounting so realization never perturbs orphan
    /// teardown or `ORPHANED_LIVE_GROUPS`.
    ephemeral: bool,
}
impl RuntimeServices {
    #[inline(always)]
    pub(crate) fn stack_policy(&self) -> &crate::stack_policy::StackPolicy {
        &self.stack_policy
    }

    pub(crate) fn for_realm(realm: &Realm) -> Self {
        debug_assert!(realm.group().atoms().ptr_eq(realm.atoms()));
        let binding_debug = crate::binding::BindingDebug::capture();
        let group = realm.group().clone();
        group.increment_live_services();
        let stack_policy = Rc::clone(group.stack_policy());
        Self {
            group,
            stack_policy,
            host: HostServices,
            binding_debug,
            #[cfg(feature = "agents")]
            agent: None,
            frame_stacks: crate::bytecode::frame_bank::StackPool::new(binding_debug.poisoning()),
            active_storage: crate::bytecode::frame_bank::FrameStorage::default(),
            saved_active_storages: Vec::new(),
            ephemeral: false,
        }
    }

    /// Ephemeral, zero-heap-allocation `RuntimeServices` shell for pure-Rust
    /// lazy built-in installation. Does not touch `live_services` or trigger
    /// orphan teardown on drop.
    #[cold]
    #[inline(never)]
    pub(crate) fn new_ephemeral_bootstrap(realm: &Realm) -> Self {
        let group = realm.group().clone();
        let stack_policy = Rc::clone(group.stack_policy());
        Self {
            group,
            stack_policy,
            host: HostServices,
            binding_debug: crate::binding::BindingDebug::capture(),
            #[cfg(feature = "agents")]
            agent: None,
            frame_stacks: crate::bytecode::frame_bank::StackPool::new(false),
            active_storage: crate::bytecode::frame_bank::FrameStorage::default(),
            saved_active_storages: Vec::new(),
            ephemeral: true,
        }
    }

    /// Explicit retention for the host EvalOutcome Clone API. Internal calls
    /// reborrow services; they cannot clone an execution facade.
    pub(crate) fn retain_host_root(&self) -> Self {
        self.group.increment_live_services();
        Self {
            group: self.group.clone(),
            stack_policy: Rc::clone(&self.stack_policy),
            host: HostServices,
            binding_debug: self.binding_debug,
            #[cfg(feature = "agents")]
            agent: self.agent.clone(),
            frame_stacks: crate::bytecode::frame_bank::StackPool::new(
                self.binding_debug.poisoning(),
            ),
            active_storage: crate::bytecode::frame_bank::FrameStorage::default(),
            saved_active_storages: Vec::new(),
            ephemeral: false,
        }
    }
}

impl Drop for RuntimeServices {
    fn drop(&mut self) {
        self.active_storage.unwind();
        for mut storage in self.saved_active_storages.drain(..) {
            storage.unwind();
            drop(storage);
        }
        if !self.ephemeral && self.group.decrement_live_services() == 0 {
            self.group.teardown_when_orphaned();
        }
    }
}
