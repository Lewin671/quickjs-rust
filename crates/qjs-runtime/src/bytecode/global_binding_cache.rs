//! Per-site inline caches for global identifier loads and stores.
//!
//! Indexed parallel to `RegCode::strings` (`inst.imm as usize`) so existing
//! string-table indices stay intact while `LoadGlobal`, `StoreGlobalStrict`,
//! `StoreGlobalSloppy`, and `StoreLocalOrGlobalSloppy` resolve in O(1) inside
//! `Vm::dispatch` without hashing identifier names on every access.

use std::cell::RefCell;
use std::rc::Rc;

use crate::{
    JsString, Value,
    binding::BindingKind,
    function::{BindingCell, Realm},
    value::layout::{LayoutVersion, NamedStore},
};

use super::{
    ir::Local, named_property_cache::NamedPropertyCache, reg_code::NO_REG, vm::FrameState,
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
    state: RefCell<GlobalCacheState>,
}

impl Clone for GlobalBindingCache {
    fn clone(&self) -> Self {
        Self {
            key: self.key.clone(),
            sloppy_fallback_slot: self.sloppy_fallback_slot,
            mirror_slot: self.mirror_slot,
            has_global_hoist_slot: self.has_global_hoist_slot,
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
            state: RefCell::new(GlobalCacheState::default()),
        }
    }

    #[inline(always)]
    pub(super) fn try_load(&self, realm: &Realm) -> Option<Value> {
        let realm_addr = Rc::as_ptr(realm) as usize;
        let realm_generation = realm.binding_cells().generation();
        let state = self.state.borrow();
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

    #[cold]
    #[inline(never)]
    pub(super) fn populate_load(&self, realm: &Realm, name: &str) {
        let realm_addr = Rc::as_ptr(realm) as usize;
        let realm_generation = realm.binding_cells().generation();
        if let Some(cell) = realm.cell(name) {
            if cell.is_initialized() {
                self.state.borrow_mut().load = GlobalLoadEntry::RealmCell {
                    realm_addr,
                    realm_generation,
                    cell,
                };
            }
            return;
        }
        let Some(global_this) = realm.global_object() else {
            return;
        };
        if global_this.is_typed_array_exotic() {
            return;
        }
        let prop_cache = NamedPropertyCache::default();
        if prop_cache.record_existing_data(global_this, &self.key) {
            self.state.borrow_mut().load = GlobalLoadEntry::GlobalObjectProp {
                realm_addr,
                realm_generation,
                prop_cache,
            };
        }
    }

    #[inline(always)]
    pub(super) fn try_store(
        &self,
        frame: &mut FrameState<'_>,
        src_reg: u16,
        mirror_slot: u16,
    ) -> bool {
        let realm_addr = Rc::as_ptr(frame.realm()) as usize;
        let realm_generation = frame.realm().binding_cells().generation();
        let state = self.state.borrow();
        match &state.store {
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
                let Some(global_this) = frame.realm().global_object() else {
                    return false;
                };
                if global_this.named_kind() != Some(0) {
                    return false;
                }
                let prop_copy = clone_local_value(frame.peek_reg(src_reg));
                let wrote = global_this.with_named_mut(|store| {
                    store.matches_own_version(version)
                        && store.overwrite_guarded_data(*slot as usize, prop_copy)
                });
                if !wrote {
                    return false;
                }
                let cell_value = frame.take_reg(src_reg);
                let published = cell.publish_object_value(cell_value);
                debug_assert!(published, "guarded ObjectStorage cell must accept write");
                drop(state);
                if mirror_slot != NO_REG {
                    let slot_idx = mirror_slot as usize;
                    if frame.is_local_initialized(slot_idx)
                        && !frame.env.has_global_binding_root()
                        && ((slot_idx < u128::BITS as usize
                            && frame.realm_binding_slots & (1_u128 << slot_idx) != 0)
                            || frame.bytecode.locals.get(slot_idx).is_some_and(|local| {
                                !local.compiler_temporary
                                    && (local.sloppy_global_fallback
                                        || frame.bytecode.global_scope
                                            && frame.bytecode.local_is_body_hoist_only(slot_idx))
                            }))
                    {
                        frame.clear_local_slot(slot_idx);
                    }
                }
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
                let value = frame.take_reg(src_reg);
                let ok = cell.assign(value, false).is_ok();
                debug_assert!(ok, "cached mutable initialized lexical cell must assign");
                ok
            }
        }
    }

    #[cold]
    #[inline(never)]
    pub(super) fn populate_store(&self, realm: &Realm, name: &str) {
        let realm_addr = Rc::as_ptr(realm) as usize;
        let realm_generation = realm.binding_cells().generation();
        let Some(cell) = realm.cell(name) else {
            return;
        };
        match cell.metadata().kind {
            BindingKind::Lexical if cell.metadata().mutable && cell.is_initialized() => {
                self.state.borrow_mut().store = GlobalStoreEntry::Lexical {
                    realm_addr,
                    realm_generation,
                    cell,
                };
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
                let slot_guard = global_this.with_named_mut(|store| {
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
                });
                if let Some((version, slot)) = slot_guard {
                    self.state.borrow_mut().store = GlobalStoreEntry::ObjectData {
                        realm_addr,
                        realm_generation,
                        version,
                        slot,
                        cell,
                    };
                }
            }
            _ => {}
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
