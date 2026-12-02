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

use std::cell::{Cell, OnceCell, RefCell};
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

#[derive(Debug)]
pub(super) struct GlobalBindingCache {
    pub(super) key: JsString,
    pub(super) sloppy_fallback_slot: u16,
    pub(super) mirror_slot: u16,
    pub(super) has_global_hoist_slot: bool,
    hot_load: OnceCell<GlobalLoadEntry>,
    hot_load_active: Cell<bool>,
    hot_store: OnceCell<GlobalStoreEntry>,
    hot_store_active: Cell<bool>,
    state: RefCell<GlobalCacheState>,
}

impl Clone for GlobalBindingCache {
    fn clone(&self) -> Self {
        Self {
            key: self.key.clone(),
            sloppy_fallback_slot: self.sloppy_fallback_slot,
            mirror_slot: self.mirror_slot,
            has_global_hoist_slot: self.has_global_hoist_slot,
            hot_load: OnceCell::new(),
            hot_load_active: Cell::new(false),
            hot_store: OnceCell::new(),
            hot_store_active: Cell::new(false),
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
            hot_load: OnceCell::new(),
            hot_load_active: Cell::new(false),
            hot_store: OnceCell::new(),
            hot_store_active: Cell::new(false),
            state: RefCell::new(GlobalCacheState::default()),
        }
    }

    pub(super) fn clear(&self) {
        self.hot_load_active.set(false);
        self.hot_store_active.set(false);
        *self.state.borrow_mut() = GlobalCacheState::default();
    }

    #[inline(always)]
    fn eval_load_entry(entry: &GlobalLoadEntry, realm: &Realm) -> Option<Value> {
        let realm_addr = Rc::as_ptr(realm) as usize;
        let realm_generation = realm.binding_cells().generation();
        match entry {
            GlobalLoadEntry::Empty => None,
            GlobalLoadEntry::RealmCell {
                realm_addr: cached_addr,
                realm_generation: cached_gen,
                cell,
            } => {
                if *cached_addr != realm_addr || *cached_gen != realm_generation {
                    return None;
                }
                cell.with_value(clone_local_value)
            }
            GlobalLoadEntry::GlobalObjectProp {
                realm_addr: cached_addr,
                realm_generation: cached_gen,
                prop_cache,
            } => {
                if *cached_addr != realm_addr || *cached_gen != realm_generation {
                    return None;
                }
                let global_this = realm.global_object()?;
                if global_this.is_typed_array_exotic() {
                    return None;
                }
                prop_cache.get(global_this)
            }
        }
    }

    #[inline(always)]
    pub(super) fn try_load(&self, realm: &Realm) -> Option<Value> {
        if self.hot_load_active.get()
            && let Some(entry) = self.hot_load.get()
        {
            return Self::eval_load_entry(entry, realm);
        }
        self.try_load_slow(realm)
    }

    #[inline(always)]
    pub(super) fn try_load_number(&self, realm: &Realm) -> Option<f64> {
        if self.hot_load_active.get()
            && let Some(entry) = self.hot_load.get()
        {
            let realm_addr = Rc::as_ptr(realm) as usize;
            let realm_generation = realm.binding_cells().generation();
            return match entry {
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
                    let global_this = realm.global_object()?;
                    if global_this.is_typed_array_exotic() {
                        return None;
                    }
                    match prop_cache.get(global_this)? {
                        Value::Number(n) => Some(n),
                        _ => None,
                    }
                }
            };
        }
        match self.try_load_slow(realm)? {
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
        if self.hot_load_active.get()
            && let Some(entry) = self.hot_load.get()
        {
            let realm_addr = Rc::as_ptr(realm) as usize;
            let realm_generation = realm.binding_cells().generation();
            return match entry {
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
                    let global_this = realm.global_object()?;
                    if global_this.is_typed_array_exotic() {
                        return None;
                    }
                    let val = prop_cache.get(global_this)?;
                    Some(f(&val))
                }
            };
        }
        self.try_load_slow(realm).map(|val| f(&val))
    }

    #[inline(never)]
    fn try_load_slow(&self, realm: &Realm) -> Option<Value> {
        let state = self.state.borrow();
        Self::eval_load_entry(&state.load, realm)
    }

    #[cold]
    #[inline(never)]
    pub(super) fn populate_load(&self, realm: &Realm, name: &str) {
        let realm_addr = Rc::as_ptr(realm) as usize;
        let realm_generation = realm.binding_cells().generation();
        let new_entry = if let Some(cell) = realm.cell(name) {
            if !cell.is_initialized() {
                return;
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
            if !prop_cache.record_existing_data(global_this, &self.key, None) {
                return;
            }
            GlobalLoadEntry::GlobalObjectProp {
                realm_addr,
                realm_generation,
                prop_cache,
            }
        };
        if self.hot_load.get().is_none() {
            let _ = self.hot_load.set(new_entry);
            self.hot_load_active.set(true);
        } else {
            self.hot_load_active.set(false);
            self.state.borrow_mut().load = new_entry;
        }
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
                let prop_copy = clone_local_value(&regs[src_reg as usize]);
                let wrote = global_this.with_named_mut(|store| {
                    store.matches_own_version(version)
                        && store.overwrite_guarded_data(*slot as usize, prop_copy)
                });
                if !wrote {
                    return false;
                }
                let cell_value = std::mem::replace(&mut regs[src_reg as usize], Value::Undefined);
                let published = cell.publish_object_value(cell_value);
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
        if self.hot_store_active.get()
            && let Some(entry) = self.hot_store.get()
        {
            return Self::eval_store_entry(
                entry,
                regs,
                active,
                header,
                bytecode,
                realm,
                src_reg,
                mirror_slot,
            );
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
                let prop_copy = clone_local_value(&value);
                let wrote = global_this.with_named_mut(|store| {
                    store.matches_own_version(version)
                        && store.overwrite_guarded_data(*slot as usize, prop_copy)
                });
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
    pub(super) fn try_store_in_realm(&self, realm: &Realm, value: Value) -> Result<(), Value> {
        if self.hot_store_active.get()
            && let Some(entry) = self.hot_store.get()
        {
            return Self::eval_store_value_entry(entry, realm, value);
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
                let wrote = global_this.with_named_mut(|store| {
                    store.matches_own_version(version)
                        && store.overwrite_guarded_data(*slot as usize, Value::Number(next))
                });
                if !wrote {
                    return false;
                }
                let published = cell.publish_object_value(Value::Number(next));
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
        if self.hot_store_active.get()
            && let Some(entry) = self.hot_store.get()
        {
            return Self::eval_update_in_realm(entry, realm, delta);
        }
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
        if self.hot_store_active.get()
            && let Some(entry) = self.hot_store.get()
        {
            return Self::eval_update_entry(
                entry,
                regs,
                active,
                header,
                bytecode,
                realm,
                delta,
                mirror_slot,
            );
        }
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
                let Some((version, slot)) = global_this.with_named_mut(|store| {
                    if !store.domain().ic_policy().enabled {
                        return None;
                    }
                    NamedStore::materialize_layout(store);
                    let key = store.domain().find_js_string(&self.key)?;
                    match store.probe_slot(&key) {
                        crate::value::named::Probe::Data {
                            slot,
                            writable: true,
                        } => Some((store.version(), slot)),
                        _ => None,
                    }
                }) else {
                    return;
                };
                GlobalStoreEntry::ObjectData {
                    realm_addr,
                    realm_generation,
                    version,
                    slot,
                    cell,
                }
            }
            _ => return,
        };
        if self.hot_store.get().is_none() {
            let _ = self.hot_store.set(new_entry);
            self.hot_store_active.set(true);
        } else {
            self.hot_store_active.set(false);
            self.state.borrow_mut().store = new_entry;
        }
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
}
