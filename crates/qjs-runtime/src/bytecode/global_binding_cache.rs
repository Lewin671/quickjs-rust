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
    JsString, Value,
    binding::BindingKind,
    function::{BindingCell, Realm},
    value::layout::{LayoutVersion, NamedStore},
};

use super::{
    frame_bank::{DIRECT_EVAL_WITH_STACK, FrameHeader, HAS_GLOBAL_ROOT, store_slot},
    ir::{Bytecode, Local},
    named_property_cache::NamedPropertyCache,
    reg_code::NO_REG,
    vm::ActiveFrameCache,
    vm_bindings::clone_local_value,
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
        layout_epoch: u64,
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
}

impl Default for GlobalCacheState {
    fn default() -> Self {
        Self {
            load: GlobalLoadEntry::Empty,
            store: GlobalStoreEntry::Empty,
        }
    }
}

const FAST_GLOBAL_SLOT_MASK: u32 = crate::value::layout::MAX_LAYOUT_SLOT;

#[derive(Debug)]
pub(super) struct GlobalBindingCache {
    pub(super) key: JsString,
    pub(super) sloppy_fallback_slot: u16,
    pub(super) mirror_slot: u16,
    pub(super) has_global_hoist_slot: bool,
    /// `Cell` fast fields mirroring `CacheData` for own ordinary `globalThis`
    /// data properties (both shared `epoch == 0` and private dictionary
    /// `epoch >= 1`). Checked against exact `realm_addr`, `realm_generation`,
    /// and `globalThis` `(LayoutId, epoch)` (within `realm.atoms()`), bypassing
    /// `self.state.borrow()` and `NamedPropertyCache` on hot global loads.
    fast_realm_addr: Cell<usize>,
    fast_realm_gen: Cell<u64>,
    fast_layout_id: Cell<u64>,
    fast_layout_epoch: Cell<u64>,
    fast_slot_flags: Cell<u32>,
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
            fast_layout_epoch: Cell::new(0),
            fast_slot_flags: Cell::new(0),
            state: RefCell::new(GlobalCacheState::default()),
        }
    }
}

impl GlobalBindingCache {
    pub(super) fn new(name: &str, locals: &[Local], global_scope: bool) -> Self {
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
            fast_layout_epoch: Cell::new(0),
            fast_slot_flags: Cell::new(0),
            state: RefCell::new(GlobalCacheState::default()),
        }
    }

    pub(super) fn clear(&self) {
        self.fast_realm_addr.set(0);
        self.fast_realm_gen.set(0);
        self.fast_layout_id.set(0);
        self.fast_layout_epoch.set(0);
        self.fast_slot_flags.set(0);
        *self.state.borrow_mut() = GlobalCacheState::default();
    }

    pub(super) fn visit_gc_edges(&self, visitor: &mut crate::gc::GcVisitor<'_>) {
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
        }
    }

    #[cfg(test)]
    pub(super) fn is_empty_for_test(&self) -> bool {
        let state = self.state.borrow();
        self.fast_layout_id.get() == 0
            && self.fast_realm_addr.get() == 0
            && matches!(state.load, GlobalLoadEntry::Empty)
            && matches!(state.store, GlobalStoreEntry::Empty)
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
            if global_this.load_slot_by_id_epoch_into(
                realm.atoms(),
                expected_id,
                self.fast_layout_epoch.get(),
                slot,
                dst,
            ) {
                return true;
            }
        }
        false
    }

    #[inline(always)]
    pub(super) fn try_load_into(&self, realm: &Realm, dst: &mut Value) -> bool {
        if self.try_load_fast_fields_into(realm, dst) {
            return true;
        }
        self.try_load_state_into(realm, dst)
    }

    #[inline(never)]
    fn try_load_state_into(&self, realm: &Realm, dst: &mut Value) -> bool {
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
            } => {
                if *cached_addr != realm_addr || *cached_gen != realm_generation {
                    return false;
                }
                let Some(val) = Self::load_prop_cache_cold(realm, prop_cache) else {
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
    fn load_prop_cache_cold(realm: &Realm, prop_cache: &NamedPropertyCache) -> Option<Value> {
        let global_this = realm.global_object()?;
        if global_this.is_typed_array_exotic() {
            return None;
        }
        prop_cache.get(global_this)
    }

    #[inline(always)]
    pub(super) fn try_load_number(&self, realm: &Realm) -> Option<f64> {
        let expected_id = self.fast_layout_id.get();
        if expected_id != 0
            && self.fast_realm_addr.get() == Rc::as_ptr(realm) as usize
            && self.fast_realm_gen.get() == realm.binding_cells().generation()
            && let Some(global_this) = realm.global_object()
        {
            let slot = (self.fast_slot_flags.get() & FAST_GLOBAL_SLOT_MASK) as usize;
            if let Some(n) = global_this.load_number_by_id_epoch(
                realm.atoms(),
                expected_id,
                self.fast_layout_epoch.get(),
                slot,
            ) {
                return Some(n);
            }
        }
        self.try_load_state_number(realm)
    }

    #[inline(never)]
    fn try_load_state_number(&self, realm: &Realm) -> Option<f64> {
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
            } => {
                if *cached_addr != realm_addr || *cached_gen != realm_generation {
                    return None;
                }
                Self::load_prop_cache_number_cold(realm, prop_cache)
            }
        }
    }

    #[cold]
    #[inline(never)]
    fn load_prop_cache_number_cold(realm: &Realm, prop_cache: &NamedPropertyCache) -> Option<f64> {
        match Self::load_prop_cache_cold(realm, prop_cache)? {
            Value::Number(n) => Some(n),
            _ => None,
        }
    }

    #[inline(always)]
    pub(super) fn with_loaded_value<R>(
        &self,
        realm: &Realm,
        f: impl FnOnce(&Value) -> R,
    ) -> Option<R> {
        let mut f = Some(f);
        let expected_id = self.fast_layout_id.get();
        if expected_id != 0
            && self.fast_realm_addr.get() == Rc::as_ptr(realm) as usize
            && self.fast_realm_gen.get() == realm.binding_cells().generation()
            && let Some(global_this) = realm.global_object()
        {
            let expected_epoch = self.fast_layout_epoch.get();
            let slot = (self.fast_slot_flags.get() & FAST_GLOBAL_SLOT_MASK) as usize;
            let hit = global_this.with_named(|store| {
                if store.layout_id().get() != expected_id
                    || store.epoch() != expected_epoch
                    || !store.domain().ptr_eq(realm.atoms())
                {
                    return None;
                }
                store.slot_value(slot).map(|v| (f.take().unwrap())(v))
            });
            if hit.is_some() {
                return hit;
            }
        }
        let f = f.expect("callback unconsumed on miss");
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
                cell.with_value(f)
            }
            GlobalLoadEntry::GlobalObjectProp {
                realm_addr: cached_addr,
                realm_generation: cached_gen,
                prop_cache,
            } => {
                if *cached_addr != realm_addr || *cached_gen != realm_generation {
                    return None;
                }
                let val = Self::load_prop_cache_cold(realm, prop_cache)?;
                Some(f(&val))
            }
        }
    }

    #[cold]
    #[inline(never)]
    pub(super) fn populate_load(&self, realm: &Realm, name: &str) {
        let realm_addr = Rc::as_ptr(realm) as usize;
        let realm_generation = realm.binding_cells().generation();
        self.fast_layout_id.set(0);
        self.fast_layout_epoch.set(0);
        self.fast_realm_addr.set(0);
        self.fast_realm_gen.set(0);
        self.fast_slot_flags.set(0);
        let try_sync_fast_global_slot = |global_this: &crate::ObjectRef| {
            if !realm.atoms().ic_policy().enabled
                || global_this.named_kind() != Some(0)
                || self.key.eq_str("globalThis")
            {
                return;
            }
            let resolved = global_this.with_named_mut(|store| {
                NamedStore::materialize_layout(store);
                let version = store.version();
                let (id, epoch) = version.ordinary_layout_id_and_epoch_in(realm.atoms())?;
                let key = self.key.property_key_lease(store.domain())?;
                match store.probe_slot(&key) {
                    crate::value::named::Probe::Data { slot, .. }
                        if slot <= FAST_GLOBAL_SLOT_MASK =>
                    {
                        Some((id.get(), epoch, slot))
                    }
                    _ => None,
                }
            });
            if let Some((lid, epoch, slot)) = resolved {
                self.fast_slot_flags.set(slot & FAST_GLOBAL_SLOT_MASK);
                self.fast_realm_addr.set(realm_addr);
                self.fast_realm_gen.set(realm_generation);
                self.fast_layout_epoch.set(epoch);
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
                try_sync_fast_global_slot(global_this);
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
            if !prop_cache.record_existing_data(global_this, &self.key, Some(realm.atoms())) {
                return;
            }
            try_sync_fast_global_slot(global_this);
            GlobalLoadEntry::GlobalObjectProp {
                realm_addr,
                realm_generation,
                prop_cache,
            }
        };
        self.state.borrow_mut().load = new_entry;
    }

    #[inline(always)]
    fn clear_mirror_slot_if_needed(
        regs: &mut [Value],
        active: &mut ActiveFrameCache,
        header: &FrameHeader,
        bytecode: &Bytecode,
        mirror_slot: u16,
    ) {
        if mirror_slot != NO_REG {
            let slot_idx = mirror_slot as usize;
            if slot_idx < 128
                && (active.local_init_mask & (1_u128 << slot_idx)) != 0
                && (header.flags & HAS_GLOBAL_ROOT) == 0
            {
                Self::clear_mirror_slot_cold(regs, active, header, bytecode, slot_idx);
            }
        }
    }

    #[cold]
    #[inline(never)]
    fn clear_mirror_slot_cold(
        regs: &mut [Value],
        active: &mut ActiveFrameCache,
        header: &FrameHeader,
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
            store_slot(&mut regs[slot_idx], Value::Undefined);
            let bit = 1_u128 << slot_idx;
            if (active.local_init_mask & bit) != 0 {
                active.local_init_mask &= !bit;
                active.recompute_fast_local_masks(
                    bytecode.mutable_mask(),
                    bytecode.locals.len(),
                    (header.flags & DIRECT_EVAL_WITH_STACK) != 0,
                );
            }
        }
    }

    #[inline(always)]
    #[allow(clippy::too_many_arguments)]
    fn eval_store_entry(
        entry: &GlobalStoreEntry,
        regs: &mut [Value],
        active: &mut ActiveFrameCache,
        header: &FrameHeader,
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
                layout_epoch,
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
                if global_this.named_kind() != Some(0) {
                    return false;
                }
                let wrote = if *layout_id != 0 {
                    global_this.write_slot_by_id_epoch_ref(
                        realm.atoms(),
                        *layout_id,
                        *layout_epoch,
                        *slot as usize,
                        &regs[src_reg as usize],
                    )
                } else {
                    let prop_copy = clone_local_value(&regs[src_reg as usize]);
                    global_this.with_named_mut(|store| {
                        store.matches_own_version(version)
                            && store.overwrite_guarded_data(*slot as usize, prop_copy)
                    })
                };
                if !wrote {
                    return false;
                }
                let published = if let Value::Number(n) = regs[src_reg as usize] {
                    cell.publish_object_number(n)
                } else {
                    let cell_value =
                        std::mem::replace(&mut regs[src_reg as usize], Value::Undefined);
                    cell.publish_object_value(cell_value)
                };
                debug_assert!(published, "guarded ObjectStorage cell must accept write");
                Self::clear_mirror_slot_if_needed(regs, active, header, bytecode, mirror_slot);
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
                let value = std::mem::replace(&mut regs[src_reg as usize], Value::Undefined);
                let ok = cell.assign(value, false).is_ok();
                debug_assert!(ok, "cached mutable initialized lexical cell must assign");
                ok
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    #[inline(always)]
    pub(super) fn try_store(
        &self,
        regs: &mut [Value],
        active: &mut ActiveFrameCache,
        header: &FrameHeader,
        bytecode: &Bytecode,
        realm: &Realm,
        src_reg: u16,
        mirror_slot: u16,
    ) -> bool {
        if mirror_slot != NO_REG && mirror_slot >= 128 {
            return false;
        }
        if let Value::Number(n) = regs[src_reg as usize] {
            let state = self.state.borrow();
            if let GlobalStoreEntry::ObjectData {
                realm_addr: cached_addr,
                realm_generation: cached_gen,
                layout_id,
                layout_epoch,
                slot,
                cell,
                ..
            } = &state.store
                && *layout_id != 0
                && *cached_addr == Rc::as_ptr(realm) as usize
                && *cached_gen == realm.binding_cells().generation()
                && let Some(global_this) = realm.global_object()
                && global_this.named_kind() == Some(0)
                && cell.try_write_active_object_number(n, |num| {
                    global_this.write_number_in_place_by_id_epoch(
                        realm.atoms(),
                        *layout_id,
                        *layout_epoch,
                        *slot as usize,
                        num,
                    )
                })
            {
                drop(state);
                Self::clear_mirror_slot_if_needed(regs, active, header, bytecode, mirror_slot);
                return true;
            }
        }
        self.try_store_slow(regs, active, header, bytecode, realm, src_reg, mirror_slot)
    }

    #[allow(clippy::too_many_arguments)]
    #[inline(never)]
    fn try_store_slow(
        &self,
        regs: &mut [Value],
        active: &mut ActiveFrameCache,
        header: &FrameHeader,
        bytecode: &Bytecode,
        realm: &Realm,
        src_reg: u16,
        mirror_slot: u16,
    ) -> bool {
        let state = self.state.borrow();
        let entry_ok = match &state.store {
            GlobalStoreEntry::Empty => return false,
            entry => Self::eval_store_entry(
                entry, regs, active, header, bytecode, realm, src_reg, NO_REG,
            ),
        };
        drop(state);
        if entry_ok {
            Self::clear_mirror_slot_if_needed(regs, active, header, bytecode, mirror_slot);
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
                layout_epoch,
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
                if global_this.named_kind() != Some(0) {
                    return Err(value);
                }
                let wrote = if *layout_id != 0 {
                    global_this.write_slot_by_id_epoch_ref(
                        realm.atoms(),
                        *layout_id,
                        *layout_epoch,
                        *slot as usize,
                        &value,
                    )
                } else {
                    let prop_copy = clone_local_value(&value);
                    global_this.with_named_mut(|store| {
                        store.matches_own_version(version)
                            && store.overwrite_guarded_data(*slot as usize, prop_copy)
                    })
                };
                if !wrote {
                    return Err(value);
                }
                let published = if let Value::Number(n) = value {
                    cell.publish_object_number(n)
                } else {
                    cell.publish_object_value(value)
                };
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
    pub(super) fn try_store_in_realm(&self, realm: &Realm, value: Value) -> Result<(), Value> {
        if let Value::Number(n) = value {
            let state = self.state.borrow();
            if let GlobalStoreEntry::ObjectData {
                realm_addr: cached_addr,
                realm_generation: cached_gen,
                layout_id,
                layout_epoch,
                slot,
                cell,
                ..
            } = &state.store
                && *layout_id != 0
                && *cached_addr == Rc::as_ptr(realm) as usize
                && *cached_gen == realm.binding_cells().generation()
                && let Some(global_this) = realm.global_object()
                && global_this.named_kind() == Some(0)
                && cell.try_write_active_object_number(n, |num| {
                    global_this.write_number_in_place_by_id_epoch(
                        realm.atoms(),
                        *layout_id,
                        *layout_epoch,
                        *slot as usize,
                        num,
                    )
                })
            {
                return Ok(());
            }
        }
        self.try_store_in_realm_slow(realm, value)
    }

    #[inline(never)]
    fn try_store_in_realm_slow(&self, realm: &Realm, value: Value) -> Result<(), Value> {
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
                layout_epoch,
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
                if global_this.named_kind() != Some(0) {
                    return false;
                }
                let next = cur + delta;
                let wrote = if *layout_id != 0 {
                    global_this.write_slot_by_id_epoch_ref(
                        realm.atoms(),
                        *layout_id,
                        *layout_epoch,
                        *slot as usize,
                        &Value::Number(next),
                    )
                } else {
                    global_this.with_named_mut(|store| {
                        store.matches_own_version(version)
                            && store.overwrite_guarded_data(*slot as usize, Value::Number(next))
                    })
                };
                if !wrote {
                    return false;
                }
                let published = cell.publish_object_number(next);
                debug_assert!(published, "guarded ObjectStorage cell must accept write");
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
    pub(super) fn try_update_number_in_realm(&self, realm: &Realm, op: qjs_ast::UpdateOp) -> bool {
        let delta = match op {
            qjs_ast::UpdateOp::Increment => 1.0,
            qjs_ast::UpdateOp::Decrement => -1.0,
        };
        let state = self.state.borrow();
        if let GlobalStoreEntry::ObjectData {
            realm_addr: cached_addr,
            realm_generation: cached_gen,
            layout_id,
            layout_epoch,
            slot,
            cell,
            ..
        } = &state.store
            && *layout_id != 0
            && *cached_addr == Rc::as_ptr(realm) as usize
            && *cached_gen == realm.binding_cells().generation()
            && let Some(global_this) = realm.global_object()
            && global_this.named_kind() == Some(0)
            && cell.try_update_active_object_number(delta, |next| {
                global_this.write_number_in_place_by_id_epoch(
                    realm.atoms(),
                    *layout_id,
                    *layout_epoch,
                    *slot as usize,
                    next,
                )
            })
        {
            return true;
        }
        drop(state);
        self.try_update_number_in_realm_slow(realm, delta)
    }

    #[inline(never)]
    fn try_update_number_in_realm_slow(&self, realm: &Realm, delta: f64) -> bool {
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
        active: &mut ActiveFrameCache,
        header: &FrameHeader,
        bytecode: &Bytecode,
        realm: &Realm,
        delta: f64,
        mirror_slot: u16,
    ) -> bool {
        let ok = Self::eval_update_in_realm(entry, realm, delta);
        if ok && matches!(entry, GlobalStoreEntry::ObjectData { .. }) {
            Self::clear_mirror_slot_if_needed(regs, active, header, bytecode, mirror_slot);
        }
        ok
    }

    #[allow(clippy::too_many_arguments)]
    #[inline(always)]
    pub(super) fn try_update_number(
        &self,
        regs: &mut [Value],
        active: &mut ActiveFrameCache,
        header: &FrameHeader,
        bytecode: &Bytecode,
        realm: &Realm,
        op: qjs_ast::UpdateOp,
        mirror_slot: u16,
    ) -> bool {
        if mirror_slot != NO_REG && mirror_slot >= 128 {
            return false;
        }
        let delta = match op {
            qjs_ast::UpdateOp::Increment => 1.0,
            qjs_ast::UpdateOp::Decrement => -1.0,
        };
        let state = self.state.borrow();
        if let GlobalStoreEntry::ObjectData {
            realm_addr: cached_addr,
            realm_generation: cached_gen,
            layout_id,
            layout_epoch,
            slot,
            cell,
            ..
        } = &state.store
            && *layout_id != 0
            && *cached_addr == Rc::as_ptr(realm) as usize
            && *cached_gen == realm.binding_cells().generation()
            && let Some(global_this) = realm.global_object()
            && global_this.named_kind() == Some(0)
            && cell.try_update_active_object_number(delta, |next| {
                global_this.write_number_in_place_by_id_epoch(
                    realm.atoms(),
                    *layout_id,
                    *layout_epoch,
                    *slot as usize,
                    next,
                )
            })
        {
            drop(state);
            Self::clear_mirror_slot_if_needed(regs, active, header, bytecode, mirror_slot);
            return true;
        }
        drop(state);
        self.try_update_number_slow(regs, active, header, bytecode, realm, delta, mirror_slot)
    }

    #[allow(clippy::too_many_arguments)]
    #[inline(never)]
    fn try_update_number_slow(
        &self,
        regs: &mut [Value],
        active: &mut ActiveFrameCache,
        header: &FrameHeader,
        bytecode: &Bytecode,
        realm: &Realm,
        delta: f64,
        mirror_slot: u16,
    ) -> bool {
        let state = self.state.borrow();
        let ok = match &state.store {
            GlobalStoreEntry::Empty => return false,
            entry => {
                Self::eval_update_entry(entry, regs, active, header, bytecode, realm, delta, NO_REG)
            }
        };
        drop(state);
        if ok {
            Self::clear_mirror_slot_if_needed(regs, active, header, bytecode, mirror_slot);
        }
        ok
    }

    #[cold]
    #[inline(never)]
    pub(super) fn populate_store(&self, realm: &Realm, name: &str) {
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
                if global_this.named_kind() != Some(0) {
                    return;
                }
                let Some((version, layout_id, layout_epoch, slot)) =
                    global_this.with_named_mut(|store| {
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
                                let (layout_id, layout_epoch) = if self.key.eq_str("globalThis") {
                                    (0, 0)
                                } else {
                                    version
                                        .ordinary_layout_id_and_epoch_in(realm.atoms())
                                        .map_or((0, 0), |(id, epoch)| (id.get(), epoch))
                                };
                                Some((version, layout_id, layout_epoch, slot))
                            }
                            _ => None,
                        }
                    })
                else {
                    return;
                };
                GlobalStoreEntry::ObjectData {
                    realm_addr,
                    realm_generation,
                    version,
                    layout_id,
                    layout_epoch,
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
            Ok(Value::Number(200.0))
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
            Ok(Value::String("200:true".into()))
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
            Ok(Value::String("1:5|42:g,s7|true".into()))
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
            Ok(Value::Number(20.0))
        );
        assert_eq!(
            realm2.eval("let shadowed = 300; setS(400); shadowed + ':' + globalThis.shadowed;"),
            Ok(Value::String("400:20".into()))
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
            Ok(Value::String("15:true".into()))
        );

        // Configurable undeclared sloppy globals stay in `SLOW == true` (`reference_hooks`),
        // hit the inline global IC while bound, and preserve ES2025 9.1.1.4.5 Reference
        // semantics when deleted or created mid-assignment.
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
            Ok(Value::String("true:false".into()))
        );
        assert_eq!(
            realm3.eval(
                "var threw = false;\
                 try {\
                     (function() { 'use strict'; undeclared = (globalThis.undeclared = 1, 2); })();\
                 } catch (e) { threw = e instanceof ReferenceError; }\
                 threw + ':' + globalThis.undeclared;"
            ),
            Ok(Value::String("true:1".into()))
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
                Ok(Value::Number((100 + round) as f64))
            );
            // Must miss before populate on this realm (never return stale value from a dropped realm).
            let mut dst = Value::Undefined;
            let inner = realm.inner_realm();
            assert!(
                !cache.try_load_into(inner, &mut dst),
                "stale fast-field hit across dropped/recreated realm on round {round}"
            );
            assert!(cache.try_load_number(inner).is_none());
            cache.populate_load(inner, "sharedGlobal");
            assert!(cache.try_load_into(inner, &mut dst));
            assert_eq!(dst, Value::Number((100 + round) as f64));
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
                Ok(Value::Number(round as f64))
            );
            assert_eq!(realm.eval(src), Ok(Value::Number((2 * round + 1) as f64)));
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
            Ok(Value::Boolean(true))
        );
    }

    #[test]
    fn dictionary_global_ic_invalidates_on_builtin_delete_accessor_readonly_shadow_freeze_and_slot_recycle()
     {
        // 1. Builtin deleted from globalThis after warmup.
        let rt1 = Runtime::new();
        let realm1 = rt1.main_realm();
        assert_eq!(
            realm1.eval(
                r#"
                function readMath() { return Math.abs(-5); }
                let acc = 0;
                for (let i = 0; i < 64; i++) acc += readMath();
                if (acc !== 320) throw new Error("warmup-math");
                delete globalThis.Math;
                let threw = false;
                try { readMath(); } catch (e) { threw = e instanceof ReferenceError; }
                if (!threw) throw new Error("expected-ref-err-after-delete-math");
                globalThis.Math = { abs(x) { return x * 10; } };
                if (readMath() !== -50) throw new Error("readded-math");
                true;
                "#
            ),
            Ok(Value::Boolean(true))
        );

        // 2. Global redefined as accessor or made non-writable after warmup (both read & write).
        let rt2 = Runtime::new();
        let realm2 = rt2.main_realm();
        assert_eq!(
            realm2.eval(
                r#"
                var gv = 1;
                function readGv() { return gv; }
                function writeGvSloppy(v) { gv = v; }
                function writeGvStrict(v) { "use strict"; gv = v; }
                function bumpGv() { gv++; return gv; }
                for (let i = 0; i < 64; i++) {
                    writeGvSloppy(i);
                    if (readGv() !== i) throw new Error("warmup-gv");
                    bumpGv();
                }
                Object.defineProperty(globalThis, "gv", { writable: false, value: 77 });
                if (readGv() !== 77) throw new Error("readonly-read");
                writeGvSloppy(88);
                if (readGv() !== 77) throw new Error("readonly-sloppy-mutated");
                let strictThrew = false;
                try { writeGvStrict(99); } catch (e) { strictThrew = e instanceof TypeError; }
                if (!strictThrew) throw new Error("readonly-strict-no-throw");
                bumpGv();
                if (readGv() !== 77) throw new Error("readonly-bump-mutated");

                // Redefine a configurable global as an accessor after warmup.
                globalThis.accProp = 10;
                function readAcc() { return accProp; }
                function writeAcc(v) { accProp = v; }
                for (let i = 0; i < 64; i++) {
                    writeAcc(i);
                    if (readAcc() !== i) throw new Error("warmup-acc");
                }
                let backing = 500;
                let gets = 0, sets = 0;
                Object.defineProperty(globalThis, "accProp", {
                    get() { gets++; return backing; },
                    set(v) { sets++; backing = v * 2; },
                    configurable: true,
                });
                if (readAcc() !== 500 || gets !== 1) throw new Error("accessor-get");
                writeAcc(12);
                if (sets !== 1 || readAcc() !== 24 || gets !== 2) throw new Error("accessor-set");
                true;
                "#
            ),
            Ok(Value::Boolean(true))
        );

        // 3. `let`/`const` shadowing a cached global across scripts.
        let rt3 = Runtime::new();
        let realm3 = rt3.main_realm();
        assert_eq!(
            realm3.eval(
                r#"
                globalThis.shadowedLet = 10;
                globalThis.shadowedConst = 20;
                function readBoth() { return shadowedLet + shadowedConst; }
                for (let i = 0; i < 64; i++) {
                    if (readBoth() !== 30) throw new Error("pre-shadow");
                }
                true;
                "#
            ),
            Ok(Value::Boolean(true))
        );
        assert_eq!(
            realm3.eval(
                r#"
                let shadowedLet = 100;
                const shadowedConst = 200;
                if (readBoth() !== 300) throw new Error("post-shadow");
                shadowedLet = 150;
                if (readBoth() !== 350) throw new Error("post-shadow-assign");
                true;
                "#
            ),
            Ok(Value::Boolean(true))
        );

        // 4. `Object.freeze(globalThis)` after warmup.
        let rt4 = Runtime::new();
        let realm4 = rt4.main_realm();
        assert_eq!(
            realm4.eval(
                r#"
                var frozenVar = 1;
                globalThis.frozenProp = 2;
                function readFrozen() { return frozenVar + frozenProp; }
                function writeFrozenStrict(v) { "use strict"; frozenVar = v; }
                function writeFrozenSloppy(v) { frozenVar = v; }
                function bumpFrozen() { frozenVar++; }
                for (let i = 0; i < 64; i++) {
                    writeFrozenSloppy(i);
                    if (readFrozen() !== i + 2) throw new Error("pre-freeze");
                }
                writeFrozenSloppy(40);
                Object.freeze(globalThis);
                if (readFrozen() !== 42) throw new Error("post-freeze-read");
                writeFrozenSloppy(999);
                bumpFrozen();
                if (readFrozen() !== 42) throw new Error("post-freeze-sloppy-mutated");
                let frozeThrew = false;
                try { writeFrozenStrict(999); } catch (e) { frozeThrew = e instanceof TypeError; }
                if (!frozeThrew) throw new Error("post-freeze-strict-no-throw");
                true;
                "#
            ),
            Ok(Value::Boolean(true))
        );

        // 5. Global whose dictionary slot is recycled after `delete` + re-add (and swap_remove).
        let rt5 = Runtime::new();
        let realm5 = rt5.main_realm();
        assert_eq!(
            realm5.eval(
                r#"
                globalThis.slotA = 11;
                globalThis.slotB = 22;
                globalThis.slotC = 33;
                function readA() { return slotA; }
                function readB() { return slotB; }
                function readC() { return slotC; }
                for (let i = 0; i < 64; i++) {
                    if (readA() !== 11 || readB() !== 22 || readC() !== 33) {
                        throw new Error("warmup-slots");
                    }
                }
                // Deleting slotA causes dictionary swap_remove: slotC moves into slotA's old index.
                delete globalThis.slotA;
                if (readC() !== 33 || readB() !== 22) throw new Error("post-delete-other-slots");
                let missingA = false;
                try { readA(); } catch (e) { missingA = e instanceof ReferenceError; }
                if (!missingA) throw new Error("deleted-slotA-should-throw");
                // Add an unrelated property (taking the freed end slot) and then re-add slotA at a new slot.
                globalThis.slotD = 44;
                globalThis.slotA = 111;
                if (readA() !== 111 || readB() !== 22 || readC() !== 33 || slotD !== 44) {
                    throw new Error("post-readd-slots");
                }
                // Warm up again, delete slotB, immediately add slotE to recycle slotB's slot index.
                for (let i = 0; i < 64; i++) {
                    if (readA() !== 111 || readB() !== 22) throw new Error("rewarm");
                }
                delete globalThis.slotB;
                globalThis.slotE = 555;
                let missingB = false;
                try { readB(); } catch (e) { missingB = e instanceof ReferenceError; }
                if (!missingB || slotE !== 555) throw new Error("recycled-slot-leaked");
                true;
                "#
            ),
            Ok(Value::Boolean(true))
        );
    }
}
