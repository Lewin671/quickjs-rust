//! Per-site inline caches for global identifier loads, stores, and updates.
//!
//! `RegCode::global_caches` is indexed parallel to `RegCode::strings`
//! (`inst.imm as usize`) for global ops (`LoadGlobal`, `StoreGlobalStrict`,
//! `StoreGlobalSloppy`, `StoreLocalOrGlobalSloppy`, `UpdateGlobal`,
//! `BinaryGlobal`, `CompareGlobalConstJumpFalse`), while
//! `RegCode::local_global_caches` is indexed by hoisted local slot for
//! global-scope scripts (`LoadLocal`, `StoreLocal`, `AssignLocal`,
//! `StoreConstLocal`, `UpdateLocal`, and fused local/global binary/compare ops)
//! so both resolve in O(1) without hashing identifier names on every access.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use crate::{
    Function, JsString, Value,
    binding::BindingKind,
    function::{BindingCell, Realm},
    value::layout::{LayoutVersion, NamedStore},
};

use crate::bytecode::{
    frame_bank::{
        DIRECT_EVAL_WITH_STACK, DIRECT_MUTABLE_UPVALUES, EXEC_STATIC_ACTIVE, FAST_CAPTURED_CELLS,
        HAS_AUX, HAS_GLOBAL_ROOT, HAS_INLINE_CELLS, HAS_OWNER, LAZY_ARGUMENTS, READONLY_UPVALUES,
        store_into_undefined_slot, store_slot,
    },
    ir::{Bytecode, Local},
    named_property_cache::NamedPropertyCache,
    reg_code::{NO_REG, RegInst},
    vm::ActiveFrameCache,
    vm_bindings::clone_local_value,
    vm_call_fast::{PLAN_NO_UPVALUES, PLAN_PLAIN_NO_RECV_FAST, PLAN_UPVALUE_KIND_MASK},
};

#[derive(Debug)]
enum GlobalLoadEntry {
    Empty,
    RealmCell {
        realm_addr: usize,
        realm_generation: u64,
        cell: BindingCell,
    },
    GlobalObjectProp {
        realm_addr: usize,
        realm_generation: u64,
        prop_cache: NamedPropertyCache,
        direct_slot: Option<(LayoutVersion, u32)>,
    },
}

#[derive(Debug)]
enum GlobalStoreEntry {
    Empty,
    ObjectData {
        realm_addr: usize,
        realm_generation: u64,
        version: LayoutVersion,
        layout_id: u64,
        slot: u32,
        cell: BindingCell,
    },
    Lexical {
        realm_addr: usize,
        realm_generation: u64,
        cell: BindingCell,
    },
}

#[derive(Debug)]
struct GlobalCacheState {
    load: GlobalLoadEntry,
    store: GlobalStoreEntry,
    /// Cycle-GC-tracked strong root for a static-active, non-capturing,
    /// non-closure-creating `CallGlobal` callee pinned once at this site so
    /// subsequent Phase-1 calls borrow it with zero `Rc::clone` and zero
    /// `Rc::drop`. Cleared in `GlobalBindingCache::clear` and `populate_load`
    /// (both Phase-2 only); never overwritten during Phase 1 once set.
    pinned_callee: Option<Function>,
}

impl Default for GlobalCacheState {
    fn default() -> Self {
        Self {
            load: GlobalLoadEntry::Empty,
            store: GlobalStoreEntry::Empty,
            pinned_callee: None,
        }
    }
}

const FAST_GLOBAL_SLOT_MASK: u32 = crate::value::layout::MAX_LAYOUT_SLOT;
/// Flag bit in `GlobalBindingCache::fast_slot_flags` indicating that the
/// cached own-shared `globalThis` slot is a writable data property paired with
/// an active `BindingKind::ObjectStorage` realm cell (verified by
/// `populate_store` or `populate_load`).
const FAST_STORE_WRITABLE_BIT: u32 = 1 << 30;

#[derive(Debug)]
pub(in crate::bytecode) struct GlobalBindingCache {
    pub(in crate::bytecode) key: JsString,
    pub(in crate::bytecode) sloppy_fallback_slot: u16,
    pub(in crate::bytecode) mirror_slot: u16,
    pub(in crate::bytecode) has_global_hoist_slot: bool,
    /// `Cell` fast fields mirroring `CacheData` for own-shared `globalThis`
    /// data properties. Checked against exact `realm_addr`, `realm_generation`,
    /// and `globalThis` `LayoutId` (within `realm.atoms()`), bypassing
    /// `self.state.borrow()` and `NamedPropertyCache` on hot global loads.
    fast_realm_addr: Cell<usize>,
    fast_realm_gen: Cell<u64>,
    fast_layout_id: Cell<u64>,
    fast_slot_flags: Cell<u32>,
    fast_callee_addr: Cell<usize>,
    state: RefCell<GlobalCacheState>,
}

impl Clone for GlobalBindingCache {
    fn clone(&self) -> Self {
        Self {
            key: self.key.clone(),
            sloppy_fallback_slot: self.sloppy_fallback_slot,
            mirror_slot: self.mirror_slot,
            has_global_hoist_slot: self.has_global_hoist_slot,
            fast_realm_addr: Cell::new(0),
            fast_realm_gen: Cell::new(0),
            fast_layout_id: Cell::new(0),
            fast_slot_flags: Cell::new(0),
            fast_callee_addr: Cell::new(0),
            state: RefCell::new(GlobalCacheState::default()),
        }
    }
}

impl GlobalBindingCache {
    pub(in crate::bytecode) fn new(name: &str, locals: &[Local], global_scope: bool) -> Self {
        let local_idx = locals
            .iter()
            .position(|local| local.name == name)
            .filter(|&slot| slot < NO_REG as usize);
        let mut sloppy_fallback_slot = NO_REG;
        let mut mirror_slot = NO_REG;
        let mut has_global_hoist_slot = false;
        if let Some(slot) = local_idx {
            let local = &locals[slot];
            if local.sloppy_global_fallback {
                sloppy_fallback_slot = slot as u16;
            }
            let body_hoist_only = local.hoisted && !local.parameter;
            if global_scope && body_hoist_only && !local.compiler_temporary {
                has_global_hoist_slot = true;
            }
            if !local.compiler_temporary
                && (local.sloppy_global_fallback
                    || local.is_received_upvalue()
                    || (global_scope && body_hoist_only))
            {
                mirror_slot = slot as u16;
            }
        }
        Self {
            key: JsString::from(name),
            sloppy_fallback_slot,
            mirror_slot,
            has_global_hoist_slot,
            fast_realm_addr: Cell::new(0),
            fast_realm_gen: Cell::new(0),
            fast_layout_id: Cell::new(0),
            fast_slot_flags: Cell::new(0),
            fast_callee_addr: Cell::new(0),
            state: RefCell::new(GlobalCacheState::default()),
        }
    }

    pub(in crate::bytecode) fn clear(&self) {
        self.fast_realm_addr.set(0);
        self.fast_realm_gen.set(0);
        self.fast_layout_id.set(0);
        self.fast_slot_flags.set(0);
        self.fast_callee_addr.set(0);
        *self.state.borrow_mut() = GlobalCacheState::default();
    }

    pub(in crate::bytecode) fn visit_gc_edges(&self, visitor: &mut crate::gc::GcVisitor<'_>) {
        if let Ok(state) = self.state.try_borrow() {
            if let GlobalLoadEntry::RealmCell { cell, .. } = &state.load {
                visitor.visit_binding_cell(cell);
            }
            match &state.store {
                GlobalStoreEntry::Empty => {}
                GlobalStoreEntry::ObjectData { cell, .. }
                | GlobalStoreEntry::Lexical { cell, .. } => {
                    visitor.visit_binding_cell(cell);
                }
            }
            if let Some(func) = &state.pinned_callee {
                visitor.visit_function(func);
            }
        }
    }

    #[cfg(test)]
    pub(in crate::bytecode) fn is_empty_for_test(&self) -> bool {
        let state = self.state.borrow();
        self.fast_layout_id.get() == 0
            && self.fast_realm_addr.get() == 0
            && self.fast_callee_addr.get() == 0
            && matches!(state.load, GlobalLoadEntry::Empty)
            && matches!(state.store, GlobalStoreEntry::Empty)
            && state.pinned_callee.is_none()
    }

    #[inline(always)]
    fn try_load_fast_fields_into(&self, realm: &Realm, dst: &mut Value) -> bool {
        let expected_id = self.fast_layout_id.get();
        if expected_id != 0
            && self.fast_realm_addr.get() == Rc::as_ptr(realm) as usize
            && self.fast_realm_gen.get() == realm.binding_cells().generation()
            && let Some(global_this) = realm.global_object()
        {
            let slot = (self.fast_slot_flags.get() & FAST_GLOBAL_SLOT_MASK) as usize;
            if global_this.load_shared_slot_by_id_into(realm.atoms(), expected_id, slot, dst) {
                return true;
            }
        }
        false
    }

    #[inline(always)]
    pub(in crate::bytecode) fn try_load_into(&self, realm: &Realm, dst: &mut Value) -> bool {
        if self.try_load_fast_fields_into(realm, dst) {
            return true;
        }
        self.try_load_slow(realm, dst)
    }

    #[inline(always)]
    pub(in crate::bytecode) fn matches_fast_object_addr(
        &self,
        realm: &Realm,
        expected_addr: usize,
    ) -> bool {
        let expected_id = self.fast_layout_id.get();
        if expected_id != 0
            && self.fast_realm_addr.get() == Rc::as_ptr(realm) as usize
            && self.fast_realm_gen.get() == realm.binding_cells().generation()
            && let Some(global_this) = realm.global_object()
        {
            let slot = (self.fast_slot_flags.get() & FAST_GLOBAL_SLOT_MASK) as usize;
            return global_this.shared_slot_matches_object_addr(
                realm.atoms(),
                expected_id,
                slot,
                expected_addr,
            );
        }
        false
    }

    #[cold]
    #[inline(never)]
    fn try_load_slow(&self, realm: &Realm, dst: &mut Value) -> bool {
        let state = self.state.borrow();
        let realm_addr = Rc::as_ptr(realm) as usize;
        let realm_generation = realm.binding_cells().generation();
        match &state.load {
            GlobalLoadEntry::Empty => false,
            GlobalLoadEntry::RealmCell {
                realm_addr: cached_addr,
                realm_generation: cached_gen,
                cell,
            } => {
                if *cached_addr != realm_addr || *cached_gen != realm_generation {
                    return false;
                }
                cell.copy_value_into(dst)
            }
            GlobalLoadEntry::GlobalObjectProp {
                realm_addr: cached_addr,
                realm_generation: cached_gen,
                prop_cache,
                direct_slot,
            } => {
                if *cached_addr != realm_addr || *cached_gen != realm_generation {
                    return false;
                }
                let Some(val) = Self::load_prop_cache_cold(realm, prop_cache, direct_slot.as_ref())
                else {
                    return false;
                };
                drop(state);
                store_slot(dst, val);
                true
            }
        }
    }

    #[cold]
    #[inline(never)]
    fn load_prop_cache_cold(
        realm: &Realm,
        prop_cache: &NamedPropertyCache,
        direct_slot: Option<&(LayoutVersion, u32)>,
    ) -> Option<Value> {
        let global_this = realm.global_object()?;
        if global_this.is_typed_array_exotic() {
            return None;
        }
        if let Some((version, slot)) = direct_slot {
            if !global_this.is_ordinary_global_storage() {
                return None;
            }
            return global_this.with_named(|store| {
                store
                    .matches_own_version(version)
                    .then(|| store.load_guarded_data(*slot as usize))
                    .flatten()
            });
        }
        prop_cache.get(global_this)
    }

    #[inline(always)]
    pub(in crate::bytecode) fn try_load_number(&self, realm: &Realm) -> Option<f64> {
        let expected_id = self.fast_layout_id.get();
        if expected_id != 0
            && self.fast_realm_addr.get() == Rc::as_ptr(realm) as usize
            && self.fast_realm_gen.get() == realm.binding_cells().generation()
            && let Some(global_this) = realm.global_object()
        {
            let slot = (self.fast_slot_flags.get() & FAST_GLOBAL_SLOT_MASK) as usize;
            if let Some(n) = global_this.load_shared_number_by_id(realm.atoms(), expected_id, slot)
            {
                return Some(n);
            }
        }
        self.try_load_number_slow(realm)
    }

    #[cold]
    #[inline(never)]
    fn try_load_number_slow(&self, realm: &Realm) -> Option<f64> {
        let state = self.state.borrow();
        let realm_addr = Rc::as_ptr(realm) as usize;
        let realm_generation = realm.binding_cells().generation();
        match &state.load {
            GlobalLoadEntry::Empty => None,
            GlobalLoadEntry::RealmCell {
                realm_addr: cached_addr,
                realm_generation: cached_gen,
                cell,
            } => {
                if *cached_addr != realm_addr || *cached_gen != realm_generation {
                    return None;
                }
                cell.number_if_active_object_route()
            }
            GlobalLoadEntry::GlobalObjectProp {
                realm_addr: cached_addr,
                realm_generation: cached_gen,
                prop_cache,
                direct_slot,
            } => {
                if *cached_addr != realm_addr || *cached_gen != realm_generation {
                    return None;
                }
                Self::load_prop_cache_number_cold(realm, prop_cache, direct_slot.as_ref())
            }
        }
    }

    #[cold]
    #[inline(never)]
    fn load_prop_cache_number_cold(
        realm: &Realm,
        prop_cache: &NamedPropertyCache,
        direct_slot: Option<&(LayoutVersion, u32)>,
    ) -> Option<f64> {
        match (Self::load_prop_cache_cold(realm, prop_cache, direct_slot)?).into_owned() {
            crate::ValueOwned::Number(n) => Some(n),
            _ => None,
        }
    }
}

/// Copy descriptor for a static-active, non-capturing, non-closure-creating
/// leaf JS callee rooted for the duration of Phase 1 (either in
/// `GlobalCacheState::pinned_callee` or in a caller's immutable received
/// upvalue cell). All raw pointers reference immutable heap-allocated
/// `Bytecode`/`FrameTemplate`/`Realm` storage owned by that rooted `Function`.
#[derive(Clone, Copy, Debug)]
pub(in crate::bytecode) struct BorrowedStaticCallee {
    pub(in crate::bytecode) plan: u16,
    pub(in crate::bytecode) callee_width: u16,
    pub(in crate::bytecode) param_count: u16,
    pub(in crate::bytecode) param_base: u16,
    pub(in crate::bytecode) callee_flags: u32,
    pub(in crate::bytecode) active_ptr: *mut ActiveFrameCache,
    pub(in crate::bytecode) resume_pc: *const RegInst,
    pub(in crate::bytecode) bytecode: *const Bytecode,
    pub(in crate::bytecode) realm: *const Realm,
    pub(in crate::bytecode) written_ranges_hi: u64,
}

const BORROWED_STATIC_REQUIRED_MASK: u32 = EXEC_STATIC_ACTIVE
    | READONLY_UPVALUES
    | DIRECT_MUTABLE_UPVALUES
    | FAST_CAPTURED_CELLS
    | HAS_INLINE_CELLS
    | LAZY_ARGUMENTS
    | HAS_OWNER
    | HAS_AUX;

/// Returns a `BorrowedStaticCallee` descriptor iff `func` is a warmed
/// `PLAN_NO_UPVALUES | PLAN_PLAIN_NO_RECV_FAST` static-active leaf function
/// that creates no closures (so Phase 1 never queries `exec_frame_callee_fn_raw`
/// on its frame).
#[inline(always)]
pub(in crate::bytecode) fn borrowed_static_callee_of(
    func: &Function,
) -> Option<BorrowedStaticCallee> {
    let plan = func.frame_call_plan.get();
    if (plan & PLAN_PLAIN_NO_RECV_FAST) == 0 || (plan & PLAN_UPVALUE_KIND_MASK) != PLAN_NO_UPVALUES
    {
        return None;
    }
    let active_ptr = func.fast_active_ptr.get();
    let callee_flags = func.fast_exec_flags.get();
    if active_ptr.is_null() || (callee_flags & BORROWED_STATIC_REQUIRED_MASK) != EXEC_STATIC_ACTIVE
    {
        return None;
    }
    let bc = func.bytecode.as_deref()?;
    let tpl = bc.frame_template()?;
    if tpl.creates_closures() {
        return None;
    }
    debug_assert_eq!(func.lexical_scope_proof.get(), 0);
    Some(BorrowedStaticCallee {
        plan,
        callee_width: tpl.num_registers,
        param_count: tpl.param_count,
        param_base: tpl.contiguous_param_base,
        callee_flags,
        active_ptr,
        resume_pc: bc.reg_code.insts.as_ptr(),
        bytecode: bc as *const Bytecode,
        realm: func.creation_realm() as *const Realm,
        written_ranges_hi: tpl.written_ranges_hi,
    })
}

/// Fast global-call target resolved directly from `GlobalBindingCache`.
///
/// - `SelfRecursive(fn_addr)` avoids `Rc::clone` when `CallGlobal` targets the
///   caller's own bytecode and `PLAN_PLAIN_NO_RECV_FAST` function identity.
/// - `BorrowedPinned(desc)` avoids `Rc::clone` and `Rc::drop` for static-active
///   non-capturing leaf callees pinned in `GlobalCacheState::pinned_callee`.
pub(in crate::bytecode) enum GlobalCallTarget {
    SelfRecursive(usize),
    BorrowedPinned(BorrowedStaticCallee),
    Action(crate::bytecode::vm_call_fast::BorrowedCalleeAction),
}

impl GlobalBindingCache {
    #[cold]
    #[inline(never)]
    fn pin_callee_once_cold(&self, func: Function) {
        if self.fast_callee_addr.get() == 0 {
            let addr = func.address();
            self.state.borrow_mut().pinned_callee = Some(func);
            self.fast_callee_addr.set(addr);
        }
    }

    /// Materializes `pinned_callee` into an uninitialized callee `prefix[0]`
    /// slot during `commit_switched_frames_cold`.
    #[cold]
    #[inline(never)]
    pub(in crate::bytecode) fn copy_pinned_callee_into(&self, dst: &mut Value) -> bool {
        let func = self.state.borrow().pinned_callee.clone();
        if let Some(func) = func {
            store_into_undefined_slot(dst, Value::function(func));
            true
        } else {
            false
        }
    }

    #[inline(always)]
    pub(in crate::bytecode) fn load_global_call_target(
        &self,
        realm: &Realm,
        cur_bytecode: *const crate::bytecode::ir::Bytecode,
    ) -> Option<GlobalCallTarget> {
        enum FastLookup {
            Direct(GlobalCallTarget),
            PinOnce(Function, BorrowedStaticCallee),
        }
        let expected_id = self.fast_layout_id.get();
        if expected_id != 0
            && self.fast_realm_addr.get() == Rc::as_ptr(realm) as usize
            && self.fast_realm_gen.get() == realm.binding_cells().generation()
            && let Some(global_this) = realm.global_object()
        {
            let slot = (self.fast_slot_flags.get() & FAST_GLOBAL_SLOT_MASK) as usize;
            let cached_addr = self.fast_callee_addr.get();
            let hit = global_this.with_named(|store| {
                if store.layout_id().get() != expected_id || !store.domain().ptr_eq(realm.atoms()) {
                    return None;
                }
                let value = store.slot_value(slot)?;
                if let Some(f) = value.as_function() {
                    if f.bytecode.as_deref().map(std::ptr::from_ref) == Some(cur_bytecode)
                        && (f.frame_call_plan.get() & PLAN_PLAIN_NO_RECV_FAST) != 0
                    {
                        debug_assert_eq!(f.lexical_scope_proof.get(), 0);
                        return Some(FastLookup::Direct(GlobalCallTarget::SelfRecursive(
                            f.address(),
                        )));
                    }
                    let addr = f.address();
                    if cached_addr == addr {
                        if let Some(desc) = borrowed_static_callee_of(f) {
                            return Some(FastLookup::Direct(GlobalCallTarget::BorrowedPinned(
                                desc,
                            )));
                        }
                    } else if cached_addr == 0
                        && let Some(desc) = borrowed_static_callee_of(f)
                    {
                        return Some(FastLookup::PinOnce(f.clone(), desc));
                    }
                }
                Some(FastLookup::Direct(GlobalCallTarget::Action(
                    crate::bytecode::vm_call_fast::classify_borrowed_callee(value),
                )))
            });
            if let Some(found) = hit {
                return Some(match found {
                    FastLookup::Direct(target) => target,
                    FastLookup::PinOnce(func, desc) => {
                        self.pin_callee_once_cold(func);
                        GlobalCallTarget::BorrowedPinned(desc)
                    }
                });
            }
        }
        self.load_borrowed_callee_slow(realm)
            .map(GlobalCallTarget::Action)
    }

    #[inline(always)]
    pub(in crate::bytecode) fn load_borrowed_callee(
        &self,
        realm: &Realm,
    ) -> Option<crate::bytecode::vm_call_fast::BorrowedCalleeAction> {
        use crate::bytecode::vm_call_fast::classify_borrowed_callee;
        let expected_id = self.fast_layout_id.get();
        if expected_id != 0
            && self.fast_realm_addr.get() == Rc::as_ptr(realm) as usize
            && self.fast_realm_gen.get() == realm.binding_cells().generation()
            && let Some(global_this) = realm.global_object()
        {
            let slot = (self.fast_slot_flags.get() & FAST_GLOBAL_SLOT_MASK) as usize;
            let hit = global_this.with_named(|store| {
                if store.layout_id().get() != expected_id || !store.domain().ptr_eq(realm.atoms()) {
                    return None;
                }
                let value = store.slot_value(slot)?;
                Some(classify_borrowed_callee(value))
            });
            if hit.is_some() {
                return hit;
            }
        }
        self.load_borrowed_callee_slow(realm)
    }

    #[cold]
    #[inline(never)]
    fn load_borrowed_callee_slow(
        &self,
        realm: &Realm,
    ) -> Option<crate::bytecode::vm_call_fast::BorrowedCalleeAction> {
        use crate::bytecode::vm_call_fast::classify_borrowed_callee;
        let state = self.state.borrow();
        let realm_addr = Rc::as_ptr(realm) as usize;
        let realm_generation = realm.binding_cells().generation();
        match &state.load {
            GlobalLoadEntry::Empty => None,
            GlobalLoadEntry::RealmCell {
                realm_addr: cached_addr,
                realm_generation: cached_gen,
                cell,
            } => {
                if *cached_addr != realm_addr || *cached_gen != realm_generation {
                    return None;
                }
                match &*cell.borrow_state() {
                    crate::binding::BindingState::Initialized(v) => {
                        Some(classify_borrowed_callee(v))
                    }
                    _ => None,
                }
            }
            GlobalLoadEntry::GlobalObjectProp {
                realm_addr: cached_addr,
                realm_generation: cached_gen,
                prop_cache,
                direct_slot,
            } => {
                if *cached_addr != realm_addr || *cached_gen != realm_generation {
                    return None;
                }
                let val = Self::load_prop_cache_cold(realm, prop_cache, direct_slot.as_ref())?;
                Some(classify_borrowed_callee(&val))
            }
        }
    }

    #[cold]
    #[inline(never)]
    pub(in crate::bytecode) fn populate_load(&self, realm: &Realm, name: &str) {
        let realm_addr = Rc::as_ptr(realm) as usize;
        let realm_generation = realm.binding_cells().generation();
        self.fast_layout_id.set(0);
        self.fast_realm_addr.set(0);
        self.fast_realm_gen.set(0);
        self.fast_slot_flags.set(0);
        self.fast_callee_addr.set(0);
        self.state.borrow_mut().pinned_callee = None;
        let try_sync_fast_global_slot = |global_this: &crate::ObjectRef, allow_store_bit: bool| {
            if !realm.atoms().ic_policy().enabled
                || !global_this.is_ordinary_global_storage()
                || self.key.eq_str("globalThis")
            {
                return;
            }
            let resolved = global_this.with_named_mut(|store| {
                NamedStore::materialize_layout(store);
                let version = store.version();
                let id = version.shared_ordinary_layout_id_in(realm.atoms())?;
                let key = self.key.property_key_lease(store.domain())?;
                match store.probe_slot(&key) {
                    crate::value::named::Probe::Data { slot, writable }
                        if slot <= FAST_GLOBAL_SLOT_MASK =>
                    {
                        Some((id.get(), slot, writable))
                    }
                    _ => None,
                }
            });
            if let Some((lid, slot, writable)) = resolved {
                let flags = (slot & FAST_GLOBAL_SLOT_MASK)
                    | if allow_store_bit && writable {
                        FAST_STORE_WRITABLE_BIT
                    } else {
                        0
                    };
                self.fast_slot_flags.set(flags);
                self.fast_realm_addr.set(realm_addr);
                self.fast_realm_gen.set(realm_generation);
                self.fast_layout_id.set(lid);
            }
        };
        let new_entry = if let Some(cell) = realm.cell(name) {
            if !cell.is_initialized() {
                return;
            }
            if cell.metadata().kind == BindingKind::ObjectStorage
                && !cell.object_route_is_invalidated()
                && let Some(global_this) = realm.global_object()
            {
                try_sync_fast_global_slot(global_this, true);
            }
            GlobalLoadEntry::RealmCell {
                realm_addr,
                realm_generation,
                cell,
            }
        } else {
            let Some(global_this) = realm.global_object() else {
                return;
            };
            if global_this.is_typed_array_exotic() {
                return;
            }
            let prop_cache = NamedPropertyCache::default();
            let recorded =
                prop_cache.record_existing_data(global_this, &self.key, Some(realm.atoms()));
            let direct_slot = if recorded {
                None
            } else if global_this.is_ordinary_global_storage() {
                global_this.with_named(|store| {
                    let key = self.key.property_key_lease(store.domain())?;
                    match store.probe_slot(&key) {
                        crate::value::named::Probe::Data { slot, .. } => {
                            Some((store.version(), slot))
                        }
                        _ => None,
                    }
                })
            } else {
                None
            };
            if !recorded && direct_slot.is_none() {
                return;
            }
            try_sync_fast_global_slot(global_this, false);
            GlobalLoadEntry::GlobalObjectProp {
                realm_addr,
                realm_generation,
                prop_cache,
                direct_slot,
            }
        };
        self.state.borrow_mut().load = new_entry;
    }

    #[inline(always)]
    fn clear_mirror_slot_if_needed(
        regs: &mut [Value],
        active: Option<&mut ActiveFrameCache>,
        header_flags: u32,
        bytecode: &Bytecode,
        mirror_slot: u16,
    ) {
        if mirror_slot != NO_REG
            && let Some(active) = active
        {
            let slot_idx = mirror_slot as usize;
            if slot_idx < 128
                && (active.local_init_mask & (1_u128 << slot_idx)) != 0
                && (header_flags & HAS_GLOBAL_ROOT) == 0
            {
                Self::clear_mirror_slot_cold(regs, active, header_flags, bytecode, slot_idx);
            }
        }
    }

    #[cold]
    #[inline(never)]
    fn clear_mirror_slot_cold(
        regs: &mut [Value],
        active: &mut ActiveFrameCache,
        header_flags: u32,
        bytecode: &Bytecode,
        slot_idx: usize,
    ) {
        if (slot_idx < u128::BITS as usize
            && active.realm_binding_slots & (1_u128 << slot_idx) != 0)
            || bytecode.locals.get(slot_idx).is_some_and(|local| {
                !local.compiler_temporary
                    && (local.sloppy_global_fallback
                        || bytecode.global_scope && bytecode.local_is_body_hoist_only(slot_idx))
            })
        {
            store_slot(&mut regs[slot_idx], Value::undefined());
            let bit = 1_u128 << slot_idx;
            if (active.local_init_mask & bit) != 0 {
                active.local_init_mask &= !bit;
                active.recompute_fast_local_masks(
                    bytecode.mutable_mask(),
                    bytecode.locals.len(),
                    (header_flags & DIRECT_EVAL_WITH_STACK) != 0,
                );
            }
        }
    }

    #[inline(always)]
    #[allow(clippy::too_many_arguments)]
    fn eval_store_entry(
        entry: &GlobalStoreEntry,
        regs: &mut [Value],
        active: Option<&mut ActiveFrameCache>,
        header_flags: u32,
        bytecode: &Bytecode,
        realm: &Realm,
        src_reg: u16,
        mirror_slot: u16,
    ) -> bool {
        let realm_addr = Rc::as_ptr(realm) as usize;
        let realm_generation = realm.binding_cells().generation();
        match entry {
            GlobalStoreEntry::Empty => false,
            GlobalStoreEntry::ObjectData {
                realm_addr: cached_addr,
                realm_generation: cached_gen,
                version,
                layout_id,
                slot,
                cell,
            } => {
                if *cached_addr != realm_addr
                    || *cached_gen != realm_generation
                    || cell.object_route_is_invalidated()
                {
                    return false;
                }
                let Some(global_this) = realm.global_object() else {
                    return false;
                };
                if let Some(n) = regs[src_reg as usize].as_number() {
                    let wrote = if *layout_id != 0 {
                        global_this.write_shared_number_by_id(
                            realm.atoms(),
                            *layout_id,
                            *slot as usize,
                            n,
                        )
                    } else if global_this.is_ordinary_global_storage() {
                        global_this.with_named_mut(|store| {
                            store.matches_own_version(version)
                                && store.overwrite_guarded_number(*slot as usize, n)
                        })
                    } else {
                        false
                    };
                    if !wrote {
                        return false;
                    }
                    cell.publish_object_number_unchecked(n);
                } else {
                    let wrote = if *layout_id != 0 {
                        global_this.write_shared_slot_by_id_ref(
                            realm.atoms(),
                            *layout_id,
                            *slot as usize,
                            &regs[src_reg as usize],
                        )
                    } else if global_this.is_ordinary_global_storage() {
                        let prop_copy = clone_local_value(&regs[src_reg as usize]);
                        global_this.with_named_mut(|store| {
                            store.matches_own_version(version)
                                && store.overwrite_guarded_data(*slot as usize, prop_copy)
                        })
                    } else {
                        false
                    };
                    if !wrote {
                        return false;
                    }
                    let cell_value =
                        std::mem::replace(&mut regs[src_reg as usize], Value::undefined());
                    let published = cell.publish_object_value(cell_value);
                    debug_assert!(published, "guarded ObjectStorage cell must accept write");
                }
                Self::clear_mirror_slot_if_needed(
                    regs,
                    active,
                    header_flags,
                    bytecode,
                    mirror_slot,
                );
                true
            }
            GlobalStoreEntry::Lexical {
                realm_addr: cached_addr,
                realm_generation: cached_gen,
                cell,
            } => {
                if *cached_addr != realm_addr
                    || *cached_gen != realm_generation
                    || !cell.is_initialized()
                {
                    return false;
                }
                let value = std::mem::replace(&mut regs[src_reg as usize], Value::undefined());
                let ok = cell.assign(value, false).is_ok();
                debug_assert!(ok, "cached mutable initialized lexical cell must assign");
                ok
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    #[inline(always)]
    pub(in crate::bytecode) fn try_store(
        &self,
        regs: &mut [Value],
        active: Option<&mut ActiveFrameCache>,
        header_flags: u32,
        bytecode: &Bytecode,
        realm: &Realm,
        realm_gen: u64,
        src_reg: u16,
        mirror_slot: u16,
        realm_cell: Option<&BindingCell>,
    ) -> bool {
        if let Some(n) = regs[src_reg as usize].as_number() {
            let expected_id = self.fast_layout_id.get();
            let slot_flags = self.fast_slot_flags.get();
            if expected_id != 0
                && (slot_flags & FAST_STORE_WRITABLE_BIT) != 0
                && self.fast_realm_addr.get() == Rc::as_ptr(realm) as usize
                && self.fast_realm_gen.get() == realm_gen
                && let Some(global_this) = realm.global_object()
            {
                if let Some(cell) = realm_cell {
                    if !cell.object_route_is_invalidated()
                        && global_this.write_shared_number_by_id(
                            realm.atoms(),
                            expected_id,
                            (slot_flags & FAST_GLOBAL_SLOT_MASK) as usize,
                            n,
                        )
                    {
                        cell.publish_object_number_unchecked(n);
                        return true;
                    }
                } else if (mirror_slot == NO_REG || (header_flags & HAS_GLOBAL_ROOT) != 0)
                    && self.try_store_number_via_state(
                        realm,
                        global_this,
                        expected_id,
                        (slot_flags & FAST_GLOBAL_SLOT_MASK) as usize,
                        n,
                    )
                {
                    return true;
                }
            }
        }
        self.try_store_cold(
            regs,
            active,
            header_flags,
            bytecode,
            realm,
            src_reg,
            mirror_slot,
        )
    }

    #[inline(never)]
    fn try_store_number_via_state(
        &self,
        realm: &Realm,
        global_this: &crate::ObjectRef,
        expected_id: u64,
        slot: usize,
        n: f64,
    ) -> bool {
        let state = self.state.borrow();
        if let GlobalStoreEntry::ObjectData { cell, .. } = &state.store
            && !cell.object_route_is_invalidated()
            && global_this.write_shared_number_by_id(realm.atoms(), expected_id, slot, n)
        {
            cell.publish_object_number_unchecked(n);
            return true;
        }
        false
    }

    #[cold]
    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    fn try_store_cold(
        &self,
        regs: &mut [Value],
        mut active: Option<&mut ActiveFrameCache>,
        header_flags: u32,
        bytecode: &Bytecode,
        realm: &Realm,
        src_reg: u16,
        mirror_slot: u16,
    ) -> bool {
        if (header_flags & HAS_GLOBAL_ROOT) == 0
            && mirror_slot != NO_REG
            && (mirror_slot >= 128 || active.is_none())
        {
            return false;
        }
        let state = self.state.borrow();
        let entry_ok = match &state.store {
            GlobalStoreEntry::Empty => return false,
            entry => Self::eval_store_entry(
                entry,
                regs,
                active.as_deref_mut(),
                header_flags,
                bytecode,
                realm,
                src_reg,
                NO_REG,
            ),
        };
        drop(state);
        if entry_ok {
            Self::clear_mirror_slot_if_needed(regs, active, header_flags, bytecode, mirror_slot);
        }
        entry_ok
    }

    #[inline(always)]
    fn eval_store_value_entry(
        entry: &GlobalStoreEntry,
        realm: &Realm,
        value: Value,
    ) -> Result<(), Value> {
        let realm_addr = Rc::as_ptr(realm) as usize;
        let realm_generation = realm.binding_cells().generation();
        match entry {
            GlobalStoreEntry::Empty => Err(value),
            GlobalStoreEntry::ObjectData {
                realm_addr: cached_addr,
                realm_generation: cached_gen,
                version,
                layout_id,
                slot,
                cell,
            } => {
                if *cached_addr != realm_addr
                    || *cached_gen != realm_generation
                    || cell.object_route_is_invalidated()
                {
                    return Err(value);
                }
                let Some(global_this) = realm.global_object() else {
                    return Err(value);
                };
                if let Some(n) = value.as_number() {
                    let wrote = if *layout_id != 0 {
                        global_this.write_shared_number_by_id(
                            realm.atoms(),
                            *layout_id,
                            *slot as usize,
                            n,
                        )
                    } else if global_this.is_ordinary_global_storage() {
                        global_this.with_named_mut(|store| {
                            store.matches_own_version(version)
                                && store.overwrite_guarded_number(*slot as usize, n)
                        })
                    } else {
                        false
                    };
                    if !wrote {
                        return Err(value);
                    }
                    cell.publish_object_number_unchecked(n);
                    return Ok(());
                }
                let wrote = if *layout_id != 0 {
                    global_this.write_shared_slot_by_id_ref(
                        realm.atoms(),
                        *layout_id,
                        *slot as usize,
                        &value,
                    )
                } else if global_this.is_ordinary_global_storage() {
                    let prop_copy = clone_local_value(&value);
                    global_this.with_named_mut(|store| {
                        store.matches_own_version(version)
                            && store.overwrite_guarded_data(*slot as usize, prop_copy)
                    })
                } else {
                    false
                };
                if !wrote {
                    return Err(value);
                }
                let published = cell.publish_object_value(value);
                debug_assert!(published, "guarded ObjectStorage cell must accept write");
                Ok(())
            }
            GlobalStoreEntry::Lexical {
                realm_addr: cached_addr,
                realm_generation: cached_gen,
                cell,
            } => {
                if *cached_addr != realm_addr
                    || *cached_gen != realm_generation
                    || !cell.is_initialized()
                {
                    return Err(value);
                }
                let ok = cell.assign(value, false).is_ok();
                debug_assert!(ok, "cached mutable initialized lexical cell must assign");
                Ok(())
            }
        }
    }

    #[inline(always)]
    pub(in crate::bytecode) fn try_store_in_realm(
        &self,
        realm: &Realm,
        value: Value,
    ) -> Result<(), Value> {
        let state = self.state.borrow();
        match &state.store {
            GlobalStoreEntry::Empty => Err(value),
            entry => Self::eval_store_value_entry(entry, realm, value),
        }
    }

    #[inline(always)]
    fn eval_update_in_realm(entry: &GlobalStoreEntry, realm: &Realm, delta: f64) -> bool {
        let realm_addr = Rc::as_ptr(realm) as usize;
        let realm_generation = realm.binding_cells().generation();
        match entry {
            GlobalStoreEntry::Empty => false,
            GlobalStoreEntry::ObjectData {
                realm_addr: cached_addr,
                realm_generation: cached_gen,
                version,
                layout_id,
                slot,
                cell,
            } => {
                if *cached_addr != realm_addr || *cached_gen != realm_generation {
                    return false;
                }
                let Some(cur) = cell.number_if_active_object_route() else {
                    return false;
                };
                let Some(global_this) = realm.global_object() else {
                    return false;
                };
                let next = cur + delta;
                let wrote = if *layout_id != 0 {
                    global_this.write_shared_number_by_id(
                        realm.atoms(),
                        *layout_id,
                        *slot as usize,
                        next,
                    )
                } else if global_this.is_ordinary_global_storage() {
                    global_this.with_named_mut(|store| {
                        store.matches_own_version(version)
                            && store.overwrite_guarded_number(*slot as usize, next)
                    })
                } else {
                    false
                };
                if !wrote {
                    return false;
                }
                cell.publish_object_number_unchecked(next);
                true
            }
            GlobalStoreEntry::Lexical {
                realm_addr: cached_addr,
                realm_generation: cached_gen,
                cell,
            } => {
                if *cached_addr != realm_addr || *cached_gen != realm_generation {
                    return false;
                }
                cell.try_update_lexical_number(delta)
            }
        }
    }

    #[inline(always)]
    pub(in crate::bytecode) fn try_update_number_in_realm(
        &self,
        realm: &Realm,
        op: qjs_ast::UpdateOp,
    ) -> bool {
        let delta = match op {
            qjs_ast::UpdateOp::Increment => 1.0,
            qjs_ast::UpdateOp::Decrement => -1.0,
        };
        let state = self.state.borrow();
        match &state.store {
            GlobalStoreEntry::Empty => false,
            entry => Self::eval_update_in_realm(entry, realm, delta),
        }
    }

    #[allow(clippy::too_many_arguments)]
    #[inline(always)]
    fn eval_update_entry(
        entry: &GlobalStoreEntry,
        regs: &mut [Value],
        active: Option<&mut ActiveFrameCache>,
        header_flags: u32,
        bytecode: &Bytecode,
        realm: &Realm,
        delta: f64,
        mirror_slot: u16,
    ) -> bool {
        let ok = Self::eval_update_in_realm(entry, realm, delta);
        if ok && matches!(entry, GlobalStoreEntry::ObjectData { .. }) {
            Self::clear_mirror_slot_if_needed(regs, active, header_flags, bytecode, mirror_slot);
        }
        ok
    }

    #[cold]
    #[inline(never)]
    fn eval_binary_number_cold(op: qjs_ast::BinaryOp, left: f64, right: f64) -> Option<f64> {
        crate::bytecode::vm_props::fast_number_binary_numbers(left, op, right)
            .and_then(|v| v.as_number())
    }

    #[inline(always)]
    fn eval_binary_number_hot(op: qjs_ast::BinaryOp, left: f64, right: f64) -> Option<f64> {
        match op {
            qjs_ast::BinaryOp::Add => Some(left + right),
            qjs_ast::BinaryOp::Sub => Some(left - right),
            qjs_ast::BinaryOp::Mul => Some(left * right),
            qjs_ast::BinaryOp::BitwiseAnd => Some(f64::from(
                crate::to_int32_number(left) & crate::to_int32_number(right),
            )),
            qjs_ast::BinaryOp::BitwiseOr => Some(f64::from(
                crate::to_int32_number(left) | crate::to_int32_number(right),
            )),
            qjs_ast::BinaryOp::BitwiseXor => Some(f64::from(
                crate::to_int32_number(left) ^ crate::to_int32_number(right),
            )),
            _ => Self::eval_binary_number_cold(op, left, right),
        }
    }

    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    fn try_modify_number_inplace_via_state(
        &self,
        realm: &Realm,
        global_this: &crate::ObjectRef,
        expected_id: u64,
        slot: usize,
        op: qjs_ast::BinaryOp,
        right: f64,
    ) -> bool {
        let state = self.state.borrow();
        if let GlobalStoreEntry::ObjectData { cell, .. } = &state.store
            && let Some(cur) = cell.number_if_active_object_route()
            && let Some(next) = Self::eval_binary_number_hot(op, cur, right)
            && global_this.write_shared_number_by_id(realm.atoms(), expected_id, slot, next)
        {
            cell.publish_object_number_unchecked(next);
            return true;
        }
        false
    }

    /// Single-write read-modify-write for fused in-place numeric global ops
    /// (`x = x op y` / `x op= y`) when `x` is an own writable shared `globalThis`
    /// data slot paired with an active `ObjectStorage` realm cell.
    #[allow(clippy::too_many_arguments)]
    #[inline(always)]
    pub(in crate::bytecode) fn try_modify_number_inplace(
        &self,
        header_flags: u32,
        realm: &Realm,
        realm_gen: u64,
        mirror_slot: u16,
        realm_cell: Option<&BindingCell>,
        op: qjs_ast::BinaryOp,
        right: f64,
    ) -> bool {
        let expected_id = self.fast_layout_id.get();
        let slot_flags = self.fast_slot_flags.get();
        if expected_id != 0
            && (slot_flags & FAST_STORE_WRITABLE_BIT) != 0
            && self.fast_realm_addr.get() == Rc::as_ptr(realm) as usize
            && self.fast_realm_gen.get() == realm_gen
            && let Some(global_this) = realm.global_object()
        {
            let slot = (slot_flags & FAST_GLOBAL_SLOT_MASK) as usize;
            if let Some(cell) = realm_cell {
                if let Some(cur) = cell.number_if_active_object_route()
                    && let Some(next) = Self::eval_binary_number_hot(op, cur, right)
                    && global_this.write_shared_number_by_id(realm.atoms(), expected_id, slot, next)
                {
                    cell.publish_object_number_unchecked(next);
                    return true;
                }
            } else if mirror_slot == NO_REG || (header_flags & HAS_GLOBAL_ROOT) != 0 {
                return self.try_modify_number_inplace_via_state(
                    realm,
                    global_this,
                    expected_id,
                    slot,
                    op,
                    right,
                );
            }
        }
        false
    }

    #[allow(clippy::too_many_arguments)]
    #[inline(always)]
    pub(in crate::bytecode) fn try_update_number(
        &self,
        regs: &mut [Value],
        active: Option<&mut ActiveFrameCache>,
        header_flags: u32,
        bytecode: &Bytecode,
        realm: &Realm,
        realm_gen: u64,
        op: qjs_ast::UpdateOp,
        mirror_slot: u16,
        realm_cell: Option<&BindingCell>,
    ) -> bool {
        let delta = match op {
            qjs_ast::UpdateOp::Increment => 1.0,
            qjs_ast::UpdateOp::Decrement => -1.0,
        };
        if let Some(cell) = realm_cell
            && let Some(cur) = cell.number_if_active_object_route()
        {
            let expected_id = self.fast_layout_id.get();
            let slot_flags = self.fast_slot_flags.get();
            if expected_id != 0
                && (slot_flags & FAST_STORE_WRITABLE_BIT) != 0
                && self.fast_realm_addr.get() == Rc::as_ptr(realm) as usize
                && self.fast_realm_gen.get() == realm_gen
                && let Some(global_this) = realm.global_object()
            {
                let next = cur + delta;
                if global_this.write_shared_number_by_id(
                    realm.atoms(),
                    expected_id,
                    (slot_flags & FAST_GLOBAL_SLOT_MASK) as usize,
                    next,
                ) {
                    cell.publish_object_number_unchecked(next);
                    return true;
                }
            }
        }
        self.try_update_number_cold(
            regs,
            active,
            header_flags,
            bytecode,
            realm,
            delta,
            mirror_slot,
        )
    }

    #[cold]
    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    fn try_update_number_cold(
        &self,
        regs: &mut [Value],
        mut active: Option<&mut ActiveFrameCache>,
        header_flags: u32,
        bytecode: &Bytecode,
        realm: &Realm,
        delta: f64,
        mirror_slot: u16,
    ) -> bool {
        if (header_flags & HAS_GLOBAL_ROOT) == 0
            && mirror_slot != NO_REG
            && (mirror_slot >= 128 || active.is_none())
        {
            return false;
        }
        let state = self.state.borrow();
        let ok = match &state.store {
            GlobalStoreEntry::Empty => return false,
            entry => Self::eval_update_entry(
                entry,
                regs,
                active.as_deref_mut(),
                header_flags,
                bytecode,
                realm,
                delta,
                NO_REG,
            ),
        };
        drop(state);
        if ok {
            Self::clear_mirror_slot_if_needed(regs, active, header_flags, bytecode, mirror_slot);
        }
        ok
    }

    #[cold]
    #[inline(never)]
    pub(in crate::bytecode) fn populate_store(&self, realm: &Realm, name: &str) {
        let realm_addr = Rc::as_ptr(realm) as usize;
        let realm_generation = realm.binding_cells().generation();
        let Some(cell) = realm.cell(name) else {
            return;
        };
        let new_entry = match cell.metadata().kind {
            BindingKind::Lexical if cell.metadata().mutable && cell.is_initialized() => {
                GlobalStoreEntry::Lexical {
                    realm_addr,
                    realm_generation,
                    cell,
                }
            }
            BindingKind::ObjectStorage => {
                if cell.object_route_is_invalidated() || !cell.is_initialized() {
                    return;
                }
                let Some(global_this) = realm.global_object() else {
                    return;
                };
                if !global_this.is_ordinary_global_storage() {
                    return;
                }
                let Some((version, layout_id, slot)) = global_this.with_named_mut(|store| {
                    if !store.domain().ic_policy().enabled {
                        return None;
                    }
                    NamedStore::materialize_layout(store);
                    let key = self.key.property_key_lease(store.domain())?;
                    match store.probe_slot(&key) {
                        crate::value::named::Probe::Data {
                            slot,
                            writable: true,
                        } => {
                            let version = store.version();
                            let layout_id = if self.key.eq_str("globalThis") {
                                0
                            } else {
                                version
                                    .shared_ordinary_layout_id_in(realm.atoms())
                                    .map_or(0, |id| id.get())
                            };
                            Some((version, layout_id, slot))
                        }
                        _ => None,
                    }
                }) else {
                    return;
                };
                if layout_id != 0 && slot <= FAST_GLOBAL_SLOT_MASK {
                    self.fast_slot_flags
                        .set((slot & FAST_GLOBAL_SLOT_MASK) | FAST_STORE_WRITABLE_BIT);
                    self.fast_realm_addr.set(realm_addr);
                    self.fast_realm_gen.set(realm_generation);
                    self.fast_layout_id.set(layout_id);
                }
                GlobalStoreEntry::ObjectData {
                    realm_addr,
                    realm_generation,
                    version,
                    layout_id,
                    slot,
                    cell,
                }
            }
            _ => return,
        };
        self.state.borrow_mut().store = new_entry;
    }
}

#[cfg(test)]
mod tests {
    use crate::{Runtime, Value, eval};

    #[test]
    fn load_this_and_global_binding_ic_invalidate_on_readonly_accessor_delete_and_lexical_shadow() {
        let rt = Runtime::new();
        let realm = rt.main_realm();
        assert_eq!(
            realm.eval(
                "var counter = 0;\
                 function step(v) { counter = counter + v; return counter; }\
                 for (var i = 0; i < 200; i++) step(1);\
                 counter;"
            ),
            Ok(Value::number(200.0))
        );

        // Making `globalThis.counter` non-writable must invalidate the store IC:
        // sloppy write becomes a silent no-op, strict write throws TypeError.
        assert_eq!(
            realm.eval(
                "Object.defineProperty(globalThis, 'counter', { writable: false });\
                 step(10);\
                 var strictThrew = false;\
                 try { (function() { 'use strict'; counter = 999; })(); } catch (e) { strictThrew = e instanceof TypeError; }\
                 counter + ':' + strictThrew;"
            ),
            Ok(Value::string("200:true".into()))
        );

        // Accessor replacement and deletion on configurable global property must invalidate both load and store ICs.
        assert_eq!(
            realm.eval(
                "globalThis.dyn = 1;\
                 function readDyn() { return dyn; }\
                 function writeDyn(v) { dyn = v; }\
                 var a = readDyn() + ':' + (writeDyn(5), readDyn());\
                 var log = [];\
                 Object.defineProperty(globalThis, 'dyn', {\
                     get() { log.push('g'); return 42; },\
                     set(v) { log.push('s' + v); },\
                     configurable: true\
                 });\
                 var b = readDyn() + ':' + (writeDyn(7), log.join(','));\
                 delete globalThis.dyn;\
                 var missingThrew = false;\
                 try { readDyn(); } catch (e) { missingThrew = e instanceof ReferenceError; }\
                 a + '|' + b + '|' + missingThrew;"
            ),
            Ok(Value::string("1:5|42:g,s7|true".into()))
        );

        // Global `let` declaration in a subsequent script bumps `realm_generation` and shadows `globalThis` property.
        let rt2 = Runtime::new();
        let realm2 = rt2.main_realm();
        assert_eq!(
            realm2.eval(
                "globalThis.shadowed = 10;\
                 function getS() { return shadowed; }\
                 function setS(v) { shadowed = v; }\
                 setS(20); getS();"
            ),
            Ok(Value::number(20.0))
        );
        assert_eq!(
            realm2.eval("let shadowed = 300; setS(400); shadowed + ':' + globalThis.shadowed;"),
            Ok(Value::string("400:20".into()))
        );

        // `LoadThis` preserves normal receiver, sloppy boxing, `with` non-capture, and derived constructor TDZ.
        assert_eq!(
            eval(
                "function Box(x) { this.x = x; }\
                 Box.prototype.add = function(y) { with ({ this: 999 }) { return this.x + y; } };\
                 class Base {}\
                 class Derived extends Base {\
                     constructor() {\
                         let tdz = false;\
                         try { this.x; } catch (e) { tdz = e instanceof ReferenceError; }\
                         super();\
                         this.tdz = tdz;\
                     }\
                 }\
                 new Box(10).add(5) + ':' + new Derived().tdz;"
            ),
            Ok(Value::string("15:true".into()))
        );

        // Configurable undeclared sloppy globals stay in `SLOW == false` while
        // bound (`active_reference_count == 0`), hit the inline global IC, and
        // switch to `SLOW == true` when a reference must be saved, preserving
        // ES2025 9.1.1.4.5 Reference semantics when deleted or created mid-RHS.
        let rt3 = Runtime::new();
        let realm3 = rt3.main_realm();
        assert_eq!(
            realm3.eval(
                "undeclared = 4294967296;\
                 for (var i = 0; i < 1000; i++) undeclared = undeclared & i;\
                 function sloppyAssignWithDelete() {\
                     undeclared = (delete globalThis.undeclared, 77);\
                 }\
                 sloppyAssignWithDelete();\
                 var strictDeletedThrew = false;\
                 try {\
                     (function() { 'use strict'; undeclared = (delete globalThis.undeclared, 88); })();\
                 } catch (e) { strictDeletedThrew = e instanceof ReferenceError; }\
                 strictDeletedThrew + ':' + ('undeclared' in globalThis);"
            ),
            Ok(Value::string("true:false".into()))
        );
        assert_eq!(
            realm3.eval(
                "var threw = false;\
                 try {\
                     (function() { 'use strict'; undeclared = (globalThis.undeclared = 1, 2); })();\
                 } catch (e) { threw = e instanceof ReferenceError; }\
                 threw + ':' + globalThis.undeclared;"
            ),
            Ok(Value::string("true:1".into()))
        );
    }

    #[test]
    fn global_binding_cache_cell_fast_fields_isolate_dropped_and_recreated_realms() {
        let rt = Runtime::new();
        // Direct cache-site test: populate on realm1, drop realm1, create realm2
        // sharing the same AtomDomain, and probe the same GlobalBindingCache.
        let cache = super::GlobalBindingCache::new("sharedGlobal", &[], false);
        for round in 0..8 {
            let realm = rt.create_realm();
            assert_eq!(
                realm.eval(&format!("globalThis.sharedGlobal = {};", 100 + round)),
                Ok(Value::number((100 + round) as f64))
            );
            // Must miss before populate on this realm (never return stale value from a dropped realm).
            let mut dst = Value::undefined();
            let inner = realm.inner_realm();
            assert!(
                !cache.try_load_into(inner, &mut dst),
                "stale fast-field hit across dropped/recreated realm on round {round}"
            );
            assert!(cache.try_load_number(inner).is_none());
            cache.populate_load(inner, "sharedGlobal");
            assert!(cache.try_load_into(inner, &mut dst));
            assert_eq!(dst, Value::number((100 + round) as f64));
            assert_eq!(cache.try_load_number(inner), Some((100 + round) as f64));
            // Drop realm before next round so its heap address may be reused.
            drop(realm);
        }

        // End-to-end eval across dropped & recreated realms with the same source text
        // (exercising any eval cache / bytecode sharing within one Runtime).
        let src = "var g = (globalThis.seed || 0) + 1; function readG() { return g + globalThis.seed; } readG();";
        for round in 1..=6 {
            let realm = rt.create_realm();
            assert_eq!(
                realm.eval(&format!("globalThis.seed = {round};")),
                Ok(Value::number(round as f64))
            );
            assert_eq!(realm.eval(src), Ok(Value::number((2 * round + 1) as f64)));
            drop(realm);
        }
    }

    #[test]
    fn captured_local_property_ops_respect_tdz_with_eval_and_mutations() {
        let rt = Runtime::new();
        let realm = rt.main_realm();
        assert_eq!(
            realm.eval(
                r#"
                // 1. Captured object/array property read, method call, write, computed read/write.
                function makeClosure() {
                    let obj = { x: 10, mul(k) { return this.x * k; } };
                    let arr = [1, 2, 3, 4];
                    let idx = 2;
                    return {
                        readProp() { return obj.x; },
                        callMethod(k) { return obj.mul(k); },
                        writeProp(v) { obj.x = v; },
                        readIdx() { return arr[idx]; },
                        writeIdx(v) { arr[idx] = v; return arr[idx]; },
                        swapObj(o) { obj = o; },
                        swapIdx(i) { idx = i; },
                    };
                }
                const c = makeClosure();
                for (let i = 0; i < 16; i++) {
                    c.writeProp(i);
                    if (c.readProp() !== i || c.callMethod(3) !== i * 3) throw new Error("cap-named");
                    if (c.writeIdx(i + 10) !== i + 10 || c.readIdx() !== i + 10) throw new Error("cap-idx");
                }
                c.swapObj({ x: 99, mul(k) { return this.x + k; } });
                c.swapIdx(0);
                if (c.readProp() !== 99 || c.callMethod(1) !== 100 || c.readIdx() !== 1) {
                    throw new Error("cap-swap");
                }

                // 2. TDZ on captured lexical object must throw ReferenceError on read/write/method/computed.
                let tdzErrors = 0;
                {
                    function readBefore() { return tdzObj.x; }
                    function callBefore() { return tdzObj.m(); }
                    function writeBefore() { tdzObj.x = 1; }
                    function getPropBefore() { return tdzObj[0]; }
                    function setPropBefore() { tdzObj[0] = 1; }
                    for (const fn of [readBefore, callBefore, writeBefore, getPropBefore, setPropBefore]) {
                        try { fn(); } catch (e) { if (e instanceof ReferenceError) tdzErrors++; }
                    }
                    let tdzObj = { x: 7, m() { return 8; }, 0: 9 };
                    if (readBefore() !== 7 || callBefore() !== 8 || getPropBefore() !== 9) {
                        throw new Error("post-tdz");
                    }
                }
                if (tdzErrors !== 5) throw new Error("tdz-count:" + tdzErrors);

                // 3. `with` and direct `eval` shadowing a captured object.
                function testWithEval() {
                    let target = { v: 1 };
                    let inner = () => {
                        let a = target.v;
                        with ({ target: { v: 2 } }) {
                            a += target.v * 10;
                        }
                        return a;
                    };
                    if (inner() !== 21) throw new Error("with-shadow");
                    function withEval(code) {
                        eval(code);
                        return target.v;
                    }
                    if (withEval("") !== 1 || withEval("var target = { v: 3 };") !== 3) {
                        throw new Error("eval-shadow");
                    }
                }
                testWithEval();

                // 4. Top-level let/const loop variables and global compare/update.
                let topSum = 0;
                const topLimit = 50;
                for (let k = 0; k < topLimit; k++) topSum += k;
                if (topSum !== 1225) throw new Error("top-let");
                true;
                "#
            ),
            Ok(Value::boolean(true))
        );
    }

    #[test]
    fn global_binding_cache_fast_layout_and_dictionary_cold_paths_are_both_live() {
        let rt = Runtime::new();
        let realm = rt.main_realm();
        let inner = realm.inner_realm();

        // 1. Fresh `globalThis` starts in shared ordinary layout mode (< DICTIONARY_WIDTH = 128).
        //    Defining an own data property via `Object.defineProperty(globalThis, ...)` does not
        //    create a `realm.bindings` cell, so reading it arms `fast_layout_id != 0`
        //    (`try_load_fast_fields_into`).
        let global_obj = inner.global_object().expect("globalThis");
        assert!(
            !global_obj.with_named(|s| s.is_dictionary()),
            "fresh globalThis must start in shared ordinary layout mode"
        );
        assert_eq!(
            realm.eval(
                "Object.defineProperty(globalThis, 'defProp', { value: 42, configurable: true, writable: true });\
                 globalThis.tmpDelete = 1;"
            ),
            Ok(Value::number(1.0))
        );
        assert!(inner.cell("defProp").is_none());
        assert!(!global_obj.with_named(|s| s.is_dictionary()));

        let cache = super::GlobalBindingCache::new("defProp", &[], false);
        cache.populate_load(inner, "defProp");
        assert_ne!(
            cache.fast_layout_id.get(),
            0,
            "shared-layout defineProperty globalThis property must arm fast_layout_id"
        );
        let mut dst = Value::undefined();
        assert!(cache.try_load_into(inner, &mut dst));
        assert_eq!(dst, Value::number(42.0));
        assert_eq!(cache.try_load_number(inner), Some(42.0));

        // 2. Exceeding `DICTIONARY_WIDTH = 128` own properties transitions `globalThis` to
        //    dictionary mode; re-populating clears `fast_layout_id`, installs
        //    `GlobalLoadEntry::GlobalObjectProp`, and hits `load_prop_cache_cold`.
        assert_eq!(
            realm.eval(
                "for (let i = 0; i < 130; i++) globalThis['extraDict_' + i] = i;\
                 Object.defineProperty(globalThis, 'defProp', { value: 99, configurable: true, writable: true });"
            ),
            Ok(Value::object(global_obj.clone()))
        );
        assert!(inner.cell("defProp").is_none());
        assert!(global_obj.with_named(|s| s.is_dictionary()));

        cache.populate_load(inner, "defProp");
        assert_eq!(
            cache.fast_layout_id.get(),
            0,
            "dictionary-mode globalThis must clear fast_layout_id and use GlobalObjectProp"
        );
        assert!(matches!(
            cache.state.borrow().load,
            super::GlobalLoadEntry::GlobalObjectProp { .. }
        ));
        let mut dict_dst = Value::undefined();
        assert!(cache.try_load_into(inner, &mut dict_dst));
        assert_eq!(dict_dst, Value::number(99.0));
        assert_eq!(cache.try_load_number(inner), Some(99.0));
    }

    #[test]
    fn binary_global_local_lhs_and_reference_hooks_fast_mode_preserve_semantics() {
        let rt = Runtime::new();
        let realm = rt.main_realm();
        // 1. `local += global` (`BinaryGlobal` rhs_kind=3 with assign_dst=1)
        //    must evaluate `local` BEFORE `global` getter side effects.
        assert_eq!(
            realm.eval(
                r#"
                var gData = 3;
                function sumLocalPlusGlobal(n) {
                    var acc = 0;
                    for (var i = 0; i < n; i++) acc += gData;
                    return acc;
                }
                var fastSum = sumLocalPlusGlobal(100);
                var getterRes = (function() {
                    let x = 10;
                    Object.defineProperty(globalThis, 'mutatingG', {
                        configurable: true,
                        get() { x = 500; return 7; }
                    });
                    x += mutatingG;
                    delete globalThis.mutatingG;
                    return x;
                })();
                // Non-numeric global (string) must fall back cleanly to string concat.
                var gStr = '!';
                var strRes = (function() {
                    let s = 'hi';
                    s += gStr;
                    return s;
                })();
                // Const / TDZ destination must throw TypeError / ReferenceError.
                var constThrew = false;
                try {
                    (function() { const c = 1; c += gData; })();
                } catch (e) { constThrew = e instanceof TypeError; }
                var tdzThrew = false;
                try {
                    (function() { x += gData; let x = 1; })();
                } catch (e) { tdzThrew = e instanceof ReferenceError; }
                [fastSum, getterRes, strRes, constThrew, tdzThrew].join('|');
                "#
            ),
            Ok(Value::string("300|17|hi!|true|true".into()))
        );

        // 2. `BindingCell::cached_number` tracks NaN, -0, Infinity, and
        //    number <-> object/string/undefined transitions accurately.
        assert_eq!(
            realm.eval(
                r#"
                var cellVal = -0;
                function readCell() { return cellVal; }
                var negZero = Object.is(readCell(), -0);
                cellVal = NaN;
                var isNan = Number.isNaN(readCell());
                cellVal = { v: 9 };
                var isObj = readCell().v === 9;
                cellVal = 42;
                var backNum = readCell() + 1;
                let lexVal = 10;
                function bumpLex() { lexVal++; return lexVal; }
                var lex1 = bumpLex();
                lexVal = 'str';
                var lex2 = lexVal;
                lexVal = -0;
                var lexNeg0 = Object.is(lexVal, -0);
                [negZero, isNan, isObj, backNum, lex1, lex2, lexNeg0].join('|');
                "#
            ),
            Ok(Value::string("true|true|true|43|11|str|true".into()))
        );

        // 3. Top-level script with `REFERENCE_HOOKS` (`undeclared` write) calling
        //    hot direct-leaf functions stays fast while bound and switches to
        //    SLOW mode accurately when an undeclared binding is deleted/created mid-RHS.
        assert_eq!(
            realm.eval(
                r#"
                function addOne(x) { return x + 1; }
                dynTop = 0;
                for (var k = 0; k < 200; k++) {
                    dynTop = addOne(dynTop);
                }
                var strictMiss = false;
                try {
                    (function() {
                        'use strict';
                        dynTop = (delete globalThis.dynTop, 123);
                    })();
                } catch (e) {
                    strictMiss = e instanceof ReferenceError;
                }
                var recreated = ('dynTop' in globalThis);
                // Re-bind in sloppy mode and verify subsequent writes work.
                dynTop = (globalThis.dynTop = 5, 7);
                [k, strictMiss, recreated, dynTop].join('|');
                "#
            ),
            Ok(Value::string("200|true|false|7".into()))
        );

        // 4. `ReferencePlan` fast_realm_uid must never alias across dropped/recreated realms.
        let src = "'use strict'; probeUndef = (globalThis.probeUndef = 1, 2);";
        for round in 0..6 {
            let r = rt.create_realm();
            if round % 2 == 0 {
                // Bound before execution -> must succeed and set probeUndef = 2.
                assert_eq!(r.eval("globalThis.probeUndef = 0;"), Ok(Value::number(0.0)));
                assert_eq!(r.eval(src), Ok(Value::number(2.0)));
            } else {
                // Unbound at LHS selection -> strict assignment MUST throw ReferenceError.
                assert!(
                    r.eval(src).is_err(),
                    "dropped/recreated realm round {round} must not elide unbound reference"
                );
            }
            drop(r);
        }
    }
}
