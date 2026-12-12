//! Segment-scoped register promotion of hoisted writable `globalThis` `var`/fn
//! slots for `CLEAN_GLOBAL_SCRIPT` frames.
//!
//! While a promoted segment runs inside `enter_fast_segment`:
//! - Eligible hoisted mutable `globalThis` slots `< 64` live in `regs[slot]`
//!   and are added to `active`'s `authoritative_slots` / `fast_*_locals` masks.
//! - `PROMOTED_GLOBALS` is set on `frames[top_idx].flags` and `GLOBAL_PROMOTED`
//!   is set on `globalThis`, so any inline property IC, object fast-native,
//!   `LoadThis`, `GetThis*`, non-promoted global write, generator resume, or
//!   non-isolated JS callee misses and exits the segment.
//! - Immediately on segment exit, `GLOBAL_PROMOTED` and `PROMOTED_GLOBALS` are
//!   cleared, depth-0 `ActiveFrameCache` masks are restored (before
//!   `materialize_fast_frames` if `fast_depth > 0`), and all promoted slots are
//!   flushed back into `globalThis` + `cold.local_upvalues` in a single
//!   `RefCell::borrow_mut()` (after `materialize_fast_frames` so any
//!   `FAST_BORROWED_CALLEE` clone observes the live callee register).

use super::ActiveFrameCache;
use super::Vm;
use super::frame_access::{all_locals_mask, compute_fast_local_flags};
use crate::ObjectRef;
use crate::binding::BindingKind;
use crate::bytecode::frame_bank::PROMOTED_GLOBALS;
use crate::bytecode::vm::unchecked::SegmentTag;

pub(in crate::bytecode) struct PromotedGlobalsCache {
    global_layout_id: u64,
    realm_generation: u64,
    promoted_mask: u64,
    pairs: Box<[(u16, u32)]>,
    last_entry_pc: u32,
    last_exit_pc: u32,
    repeat_miss_streak: u8,
    cooldown: u8,
}

pub(super) struct PromotedSegmentGuard {
    global_this: ObjectRef,
    layout_id: u64,
    promoted_mask: u64,
    orig_authoritative_slots: u128,
    orig_local_init_mask: u128,
    orig_fast_store_locals: u128,
    orig_fast_read_locals: u128,
    orig_fast_assign_locals: u128,
    num_locals: usize,
    entry_pc: u32,
}

impl Vm<'_, '_> {
    /// Attempts to promote clean hoisted writable `globalThis` `var`/function
    /// slots `< 64` into depth-0 `regs[slot]` for one `enter_fast_segment` run.
    #[inline(never)]
    pub(super) fn try_promote_clean_global_slots(
        &mut self,
        top_idx: usize,
        entry_pc: u32,
    ) -> Option<PromotedSegmentGuard> {
        let is_root = top_idx == self.boundary_depth;
        let storage = &mut self.runtime.active_storage;
        let frame_base = storage.frames[top_idx].service.base as usize;
        let frame_width = storage.frames[top_idx].width as usize;

        // 1. Check cooldown and gather immutable metadata + globalThis handle.
        let (global_this, layout_id, realm_gen, num_locals) = {
            let header = &mut storage.frames[top_idx];
            let cold = header.cold.as_deref_mut()?;
            if let Some(cache) = cold.promoted_globals.as_deref_mut()
                && cache.cooldown > 0
            {
                cache.cooldown -= 1;
                return None;
            }
            let prefix = &storage.registers[frame_base - super::PREFIX..frame_base];
            let (bc, realm) = super::frame_access::resolve_frame_bytecode_and_realm(
                is_root,
                self.root_bytecode,
                self.root_env.as_deref(),
                prefix,
                header,
            );
            let realm_gen = realm.binding_cells().generation();
            if self.active.realm_binding_generation != realm_gen {
                return None;
            }
            let global_this = realm.global_object()?.clone();
            let layout_id = global_this.promotable_global_layout_id()?;
            (global_this, layout_id, realm_gen, bc.locals.len())
        };

        // 2. Refresh or reuse the cached `(local_slot, global_prop_slot)` pairs.
        let cache_valid = storage.frames[top_idx]
            .cold
            .as_deref()
            .and_then(|c| c.promoted_globals.as_deref())
            .is_some_and(|c| c.global_layout_id == layout_id && c.realm_generation == realm_gen);

        if !cache_valid {
            let candidates =
                (self.active.realm_binding_slots & !self.active.authoritative_slots) as u64;
            let mut pairs: Vec<(u16, u32)> = Vec::new();
            let mut promoted_mask = 0_u64;
            if candidates != 0 {
                let header = &storage.frames[top_idx];
                let prefix = &storage.registers[frame_base - super::PREFIX..frame_base];
                let (bc, _realm) = super::frame_access::resolve_frame_bytecode_and_realm(
                    is_root,
                    self.root_bytecode,
                    self.root_env.as_deref(),
                    prefix,
                    header,
                );
                let upvalues = &header.cold.as_deref()?.local_upvalues;
                let mut rem = candidates;
                while rem != 0 {
                    let slot = rem.trailing_zeros() as usize;
                    rem &= rem - 1;
                    if slot >= frame_width || slot >= bc.locals.len() {
                        continue;
                    }
                    let local = &bc.locals[slot];
                    if local.compiler_temporary
                        || !local.hoisted
                        || local.parameter
                        || !local.mutable
                    {
                        continue;
                    }
                    // Guarantee every `GlobalBindingCache` of `local.name` sets
                    // `mirror_slot == slot`, so no other global op can alias this slot.
                    if bc.locals.iter().position(|l| l.name == local.name) != Some(slot) {
                        continue;
                    }
                    let Some(cell) = upvalues.get(slot).and_then(Option::as_ref) else {
                        continue;
                    };
                    if cell.metadata().kind != BindingKind::ObjectStorage
                        || cell.object_route_is_invalidated()
                    {
                        continue;
                    }
                    let Some(prop_slot) = global_this.probe_writable_own_data_slot(&local.name)
                    else {
                        continue;
                    };
                    if pairs.iter().any(|&(_, existing)| existing == prop_slot) {
                        continue;
                    }
                    pairs.push((slot as u16, prop_slot));
                    promoted_mask |= 1_u64 << slot;
                }
            }
            let cold = storage.frames[top_idx].cold.as_deref_mut()?;
            cold.promoted_globals = Some(Box::new(PromotedGlobalsCache {
                global_layout_id: layout_id,
                realm_generation: realm_gen,
                promoted_mask,
                pairs: pairs.into_boxed_slice(),
                last_entry_pc: u32::MAX,
                last_exit_pc: u32::MAX,
                repeat_miss_streak: 0,
                cooldown: 0,
            }));
        }

        // 3. Load promoted slot values into depth-0 `regs` under one borrow.
        let promoted_mask = {
            let cold = storage.frames[top_idx].cold.as_deref()?;
            let cache = cold.promoted_globals.as_deref()?;
            if cache.pairs.is_empty() {
                return None;
            }
            let frame_regs = &mut storage.registers[frame_base..frame_base + frame_width];
            if !global_this.load_promoted_slots(layout_id, &cache.pairs, frame_regs) {
                return None;
            }
            cache.promoted_mask
        };

        // 4. Arm `GLOBAL_PROMOTED`, `PROMOTED_GLOBALS`, and promoted active masks.
        let guard = PromotedSegmentGuard {
            global_this,
            layout_id,
            promoted_mask,
            orig_authoritative_slots: self.active.authoritative_slots,
            orig_local_init_mask: self.active.local_init_mask,
            orig_fast_store_locals: self.active.fast_store_locals,
            orig_fast_read_locals: self.active.fast_read_locals,
            orig_fast_assign_locals: self.active.fast_assign_locals,
            num_locals,
            entry_pc,
        };
        guard.global_this.set_global_promoted(true);
        storage.frames[top_idx].flags |= PROMOTED_GLOBALS;

        let promoted_bits = u128::from(promoted_mask);
        debug_assert_eq!(self.active.authoritative_slots & promoted_bits, 0);
        self.active.authoritative_slots |= promoted_bits;
        self.active.local_init_mask |= promoted_bits;
        self.active.fast_store_locals |= promoted_bits;
        self.active.fast_read_locals |= promoted_bits;
        self.active.fast_assign_locals |= promoted_bits;
        self.active.fast_local_flags = compute_fast_local_flags(
            all_locals_mask(num_locals),
            self.active.fast_read_locals,
            self.active.fast_assign_locals,
        );
        Some(guard)
    }

    /// Phase 1 of segment-exit demotion (runs immediately after
    /// `enter_fast_segment`, BEFORE `materialize_fast_frames`): clears
    /// `GLOBAL_PROMOTED` and `PROMOTED_GLOBALS` and restores depth-0's
    /// `ActiveFrameCache` masks while preserving non-promoted bit updates.
    #[inline(never)]
    pub(super) fn restore_promoted_globals_state(
        &mut self,
        top_idx: usize,
        guard: &PromotedSegmentGuard,
    ) {
        guard.global_this.set_global_promoted(false);
        self.runtime.active_storage.frames[top_idx].flags &= !PROMOTED_GLOBALS;
        let promoted_bits = u128::from(guard.promoted_mask);
        let keep_mask = !promoted_bits;
        self.active.authoritative_slots = (self.active.authoritative_slots & keep_mask)
            | (guard.orig_authoritative_slots & promoted_bits);
        self.active.local_init_mask = (self.active.local_init_mask & keep_mask)
            | (guard.orig_local_init_mask & promoted_bits);
        self.active.fast_store_locals = (self.active.fast_store_locals & keep_mask)
            | (guard.orig_fast_store_locals & promoted_bits);
        self.active.fast_read_locals = (self.active.fast_read_locals & keep_mask)
            | (guard.orig_fast_read_locals & promoted_bits);
        self.active.fast_assign_locals = (self.active.fast_assign_locals & keep_mask)
            | (guard.orig_fast_assign_locals & promoted_bits);
        self.active.fast_local_flags = compute_fast_local_flags(
            all_locals_mask(guard.num_locals),
            self.active.fast_read_locals,
            self.active.fast_assign_locals,
        );
    }

    /// Phase 2 of segment-exit demotion (runs AFTER `materialize_fast_frames`
    /// if `fast_depth > 0`, BEFORE `match exit_tag`): flushes promoted
    /// depth-0 register slots back to `globalThis` + `cold.local_upvalues`,
    /// clears those register slots to `Value::undefined()`, and updates the
    /// adaptive thrash-avoidance cooldown.
    #[inline(never)]
    pub(super) fn flush_promoted_globals_slots(
        &mut self,
        top_idx: usize,
        guard: PromotedSegmentGuard,
        exit_pc: usize,
        exit_tag: SegmentTag,
        fast_depth: usize,
    ) {
        let storage = &mut self.runtime.active_storage;
        let frame_base = storage.frames[top_idx].service.base as usize;
        let frame_width = storage.frames[top_idx].width as usize;
        let frame_regs = &mut storage.registers[frame_base..frame_base + frame_width];
        if let Some(cold) = storage.frames[top_idx].cold.as_deref_mut()
            && let Some(cache) = cold.promoted_globals.as_deref_mut()
        {
            guard.global_this.flush_promoted_slots(
                guard.layout_id,
                &cache.pairs,
                frame_regs,
                Some(&cold.local_upvalues),
            );
            if exit_tag == SegmentTag::Interrupt || fast_depth > 0 {
                cache.repeat_miss_streak = 0;
                cache.cooldown = 0;
            } else if exit_tag == SegmentTag::Miss {
                let exit_pc_u32 = exit_pc as u32;
                if exit_pc_u32 == guard.entry_pc {
                    cache.repeat_miss_streak = cache.repeat_miss_streak.saturating_add(1);
                    cache.cooldown = 16;
                } else if cache.last_entry_pc == guard.entry_pc && cache.last_exit_pc == exit_pc_u32
                {
                    cache.repeat_miss_streak = cache.repeat_miss_streak.saturating_add(1);
                    if cache.repeat_miss_streak >= 4 {
                        cache.cooldown = cache
                            .repeat_miss_streak
                            .saturating_sub(3)
                            .saturating_mul(64)
                            .max(64);
                    }
                } else {
                    cache.last_entry_pc = guard.entry_pc;
                    cache.last_exit_pc = exit_pc_u32;
                    cache.repeat_miss_streak = 0;
                }
            }
        }
    }
}

/// Computes the 64-bit promoted-global slot mask for an active promoted frame.
/// Exact because every promoted slot has both `realm_binding_slots` and
/// `fast_assign_locals` set, whereas unpromoted `realm_binding_slots` are not
/// authoritative (`fast_assign_locals == 0`).
#[inline(always)]
pub(in crate::bytecode) fn promoted_slots_mask(active: &ActiveFrameCache) -> u64 {
    (active.realm_binding_slots & active.fast_assign_locals) as u64
}

#[cfg(test)]
mod tests {
    use crate::{Runtime, Value};

    fn eval(source: &str) -> Value {
        let runtime = Runtime::new();
        let realm = runtime.create_realm();
        realm.eval(source).expect("script should succeed")
    }

    #[test]
    fn realm_global_this_is_promotable_and_isolated_leaf_is_flagged() {
        let runtime = Runtime::new();
        let realm = runtime.create_realm();
        let raw = realm.raw_realm_for_test();
        let global_this = raw.global_object().expect("globalThis");
        let layout_id = global_this.promotable_global_layout_id();
        eprintln!(
            "globalThis len={}, dict={}, layout_id={:?}",
            global_this.with_named(|s| s.len()),
            global_this.with_named(|s| s.is_dictionary()),
            layout_id,
        );
        assert!(
            layout_id.is_some(),
            "fresh realm globalThis must be promotable (shared non-dictionary layout)"
        );
        let add_one = realm
            .eval("function addOne(x) { return x + 1; } addOne")
            .expect("addOne");
        let f = add_one.as_function().expect("function");
        let bc = f.bytecode.as_deref().expect("bytecode");
        let tpl = bc.direct_leaf_template().expect("direct leaf template");
        assert!(tpl.is_global_isolated, "addOne must be global_isolated");
        let kind = crate::bytecode::vm_call_fast::resolve_fast_call_kind(f);
        assert_ne!(
            kind & crate::bytecode::vm_call_fast::FAST_CALL_GLOBAL_ISOLATED,
            0,
            "addOne must carry FAST_CALL_GLOBAL_ISOLATED"
        );
    }

    #[test]
    fn promoted_globals_edge_cases_preserve_spec_semantics() {
        // 1. Isolated top-level function call + hoisted var loop + bitwise binary global.
        assert_eq!(
            eval(
                r#"
                function addOne(x) { return x + 1; }
                var total = 0;
                for (var i = 0; i < 200; i++) {
                    total += addOne(i);
                }
                var bits = 0xffff;
                for (var j = 1; j <= 10; j++) {
                    bits = bits & (0xffff ^ (1 << j));
                }
                total + bits;
                "#
            ),
            Value::number((200 * 201 / 2) as f64 + (0xffff ^ 0x07fe) as f64)
        );

        // 2. Aliased globalThis read/write and `this` observation inside loop.
        assert_eq!(
            eval(
                r#"
                var x = 0;
                var g = globalThis;
                var sum = 0;
                for (var i = 1; i <= 10; i++) {
                    x = i;
                    sum += g.x + this.x;
                    g.x = i * 10;
                    sum += x;
                }
                sum;
                "#
            ),
            Value::number((55 * 2 + 55 * 10) as f64)
        );

        // 3. Object.create(globalThis) both before and inside a loop.
        assert_eq!(
            eval(
                r#"
                var gx = 1;
                var child = Object.create(globalThis);
                var acc = child.gx;
                for (var i = 2; i <= 5; i++) {
                    gx = i;
                    acc += child.gx;
                }
                acc;
                "#
            ),
            Value::number(15.0)
        );

        // 4. Non-isolated closure mutating promoted top-level var.
        assert_eq!(
            eval(
                r#"
                var count = 0;
                function bump() { count += 10; }
                for (var i = 0; i < 10; i++) {
                    count += 1;
                    bump();
                }
                count;
                "#
            ),
            Value::number(110.0)
        );

        // 5. FAST_BORROWED_CALLEE materialization on fast_depth > 0 miss inside isolated callee:
        // `addOne(obj)` misses on `x + 1`, calling `obj.valueOf()` which observes fresh `total`!
        assert_eq!(
            eval(
                r#"
                function addOne(x) { return x + 1; }
                var total = 0;
                var obj = { valueOf() { return total; } };
                for (var i = 1; i <= 5; i++) {
                    total = i * 10;
                    if (i === 5) {
                        total = addOne(obj);
                    } else {
                        total += addOne(i);
                    }
                }
                total;
                "#
            ),
            Value::number(51.0)
        );

        // 6. Generator resumed inside promoted top-level for-of loop observes fresh global var!
        assert_eq!(
            eval(
                r#"
                var shared = 0;
                function* gen() {
                    for (var k = 0; k < 5; k++) {
                        yield shared;
                    }
                }
                var out = 0;
                for (var v of gen()) {
                    out += v;
                    shared += 10;
                }
                out;
                "#
            ),
            Value::number(100.0)
        );

        // 7. Read-only global property must not be promoted (sloppy ignores, strict throws TypeError).
        {
            let runtime = Runtime::new();
            let realm = runtime.create_realm();
            realm
                .eval(r#"Object.defineProperty(globalThis, "ro", { value: 7, writable: false, configurable: true });"#)
                .expect("define ro");
            assert_eq!(
                realm.eval("var ro = 99; ro;").expect("sloppy write to ro"),
                Value::number(7.0)
            );
            let strict_err = realm.eval(
                r#"
                "use strict";
                Object.defineProperty(globalThis, "ro2", { value: 7, writable: false, configurable: true });
                ro2 = 99;
                "#,
            );
            assert!(
                strict_err.is_err(),
                "strict write to read-only global must throw"
            );
        }

        // 8. Object fast-natives observing globalThis.
        assert_eq!(
            eval(
                r#"
                var hv = 1;
                var ok = true;
                for (var i = 0; i < 5; i++) {
                    hv = i;
                    ok = ok && Object.hasOwn(globalThis, "hv")
                        && Object.prototype.hasOwnProperty.call(globalThis, "hv")
                        && !Object.isFrozen(globalThis);
                }
                ok && hv === 4;
                "#
            ),
            Value::boolean(true)
        );

        // 9. Strict-mode top-level script with promoted vars.
        assert_eq!(
            eval(
                r#"
                "use strict";
                function inc(v) { return v + 1; }
                var s = 0;
                for (var i = 0; i < 50; i++) {
                    s += inc(i);
                }
                s;
                "#
            ),
            Value::number((50 * 51 / 2) as f64)
        );
    }
}
