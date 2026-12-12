//! Segment-scoped register promotion of:
//! 1. Clean hoisted writable `globalThis` `var`/fn slots `< 64` and hot
//!    undeclared writable numeric globals (`extra_slots`) for
//!    `CLEAN_GLOBAL_SCRIPT` frames (`PROMOTED_GLOBALS`).
//! 2. Initialized read-only received upvalues `< 64` for `CLEAN_SIMPLE |
//!    READONLY_UPVALUES` loop functions (`PROMOTED_RO_UPVALUES`).
//!
//! Both promotions are strictly scoped to a single `enter_fast_segment` call
//! and unconditionally demoted/flushed before any aliasing call, global write,
//! property observation, `this` access, generator resume, or slow-path miss.

use std::cell::Cell;

use super::ActiveFrameCache;
use super::Vm;
use super::frame_access::{all_locals_mask, compute_fast_local_flags};
use crate::binding::{BindingCell, BindingKind};
use crate::bytecode::frame_bank::{
    PROMOTED_GLOBALS, PROMOTED_RO_UPVALUES, RO_UPVALUES_DEMOTED, clear_slot,
};
use crate::bytecode::ir::DirectLeafTemplate;
use crate::bytecode::reg_code::{NO_REG, RegInst, RegOp};
use crate::bytecode::vm::unchecked::SegmentTag;
use crate::{Function, ObjectRef, Value};

pub(in crate::bytecode) struct PromotedExtraSlot {
    pub(super) prop_slot: u32,
    pub(super) cell: Option<BindingCell>,
    pub(super) value_bits: Cell<u64>,
}

pub(in crate::bytecode) struct PromotedGlobalsCache {
    global_layout_id: u64,
    realm_generation: u64,
    has_backward_branch: bool,
    promoted_mask: u64,
    pairs: Box<[(u16, u32)]>,
    extra_slots: Box<[PromotedExtraSlot]>,
    extra_cache_map: Box<[u8]>,
    miss_streak: u8,
    cooldown: u16,
}

impl PromotedGlobalsCache {
    #[inline(always)]
    pub(super) fn extra_slot(&self, cache_idx: usize) -> Option<&Cell<u64>> {
        let &mapped = self.extra_cache_map.get(cache_idx)?;
        if mapped == u8::MAX {
            return None;
        }
        Some(&self.extra_slots[usize::from(mapped)].value_bits)
    }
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
}

pub(super) struct RoUpvalueSegmentGuard {
    promoted_mask: u64,
    num_locals: usize,
}

pub(super) enum SegmentPromotionGuard {
    Globals(PromotedSegmentGuard),
    RoUpvalues(RoUpvalueSegmentGuard),
}

fn has_backward_branch(insts: &[RegInst]) -> bool {
    for (pc, inst) in insts.iter().enumerate() {
        let is_branch = matches!(
            inst.op,
            RegOp::Jump
                | RegOp::JumpIfFalse
                | RegOp::JumpIfTrue
                | RegOp::JumpIfNotNullish
                | RegOp::CompareJumpFalse
                | RegOp::CmpLtJumpFalse
                | RegOp::CompareConstJumpFalse
                | RegOp::CmpConstStrictEqJumpFalse
                | RegOp::CompareGlobalConstJumpFalse
        );
        if is_branch && (inst.imm as usize) <= pc {
            return true;
        }
    }
    false
}

/// Promotes initialized read-only received upvalues `< 64` of `func` directly
/// into `regs[slot]` and adds them to `active.fast_read_locals` /
/// `active.fast_local_flags`. Returns the 64-bit promoted slot mask (`0` if
/// no upvalue was promoted).
#[cold]
#[inline(never)]
pub(in crate::bytecode) fn try_promote_ro_upvalues_slice(
    regs: &mut [Value],
    active: &mut ActiveFrameCache,
    func: &Function,
    tpl: &DirectLeafTemplate,
) -> u64 {
    let mut promoted_mask = 0_u64;
    for &(slot, upvalue_idx) in tpl.received_upvalues.iter() {
        let s = usize::from(slot);
        let Some(cell) = func.upvalues.get(usize::from(upvalue_idx)) else {
            continue;
        };
        if s >= 64 || s >= regs.len() {
            continue;
        }
        if cell.copy_value_into(&mut regs[s]) {
            promoted_mask |= 1_u64 << s;
        }
    }
    if promoted_mask != 0 {
        active.fast_read_locals |= u128::from(promoted_mask);
        active.fast_local_flags = compute_fast_local_flags(
            tpl.all_locals_mask,
            active.fast_read_locals,
            active.fast_assign_locals,
        );
    }
    promoted_mask
}

/// Clears any promoted read-only received upvalue slots in `regs` back to
/// `Value::undefined()`. Safe to call even if some slots were never promoted.
#[cold]
#[inline(never)]
pub(in crate::bytecode) fn clear_ro_upvalues_slice(regs: &mut [Value], tpl: &DirectLeafTemplate) {
    for &(slot, _) in tpl.received_upvalues.iter() {
        let s = usize::from(slot);
        if s < regs.len() {
            clear_slot(&mut regs[s]);
        }
    }
}

/// Restores `active.fast_read_locals` and `active.fast_local_flags` after
/// demoting `PROMOTED_RO_UPVALUES`.
#[cold]
#[inline(never)]
pub(in crate::bytecode) fn demote_ro_upvalues_state(
    active: &mut ActiveFrameCache,
    tpl: &DirectLeafTemplate,
) {
    active.fast_read_locals &= !tpl.received_upvalue_mask;
    active.fast_local_flags = compute_fast_local_flags(
        tpl.all_locals_mask,
        active.fast_read_locals,
        active.fast_assign_locals,
    );
}

impl Vm<'_, '_> {
    /// Attempts to promote clean hoisted writable `globalThis` `var`/function
    /// slots `< 64` (plus hot undeclared writable numeric globals) into depth-0
    /// `regs[slot]` / `extra_slots` for one `enter_fast_segment` run.
    #[inline(never)]
    pub(super) fn try_promote_clean_global_slots(
        &mut self,
        top_idx: usize,
    ) -> Option<PromotedSegmentGuard> {
        let is_root = top_idx == self.boundary_depth;
        let storage = &mut self.runtime.active_storage;
        let frame_base = storage.frames[top_idx].service.base as usize;
        let frame_width = storage.frames[top_idx].width as usize;

        // 1. Check cooldown / backward-branch gate and gather globalThis handle.
        let (global_this, layout_id, realm_gen, num_locals) = {
            let header = &mut storage.frames[top_idx];
            let cold = header.cold.as_deref_mut()?;
            if let Some(cache) = cold.promoted_globals.as_deref_mut() {
                if !cache.has_backward_branch {
                    return None;
                }
                if cache.cooldown > 0 {
                    cache.cooldown -= 1;
                    return None;
                }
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

        // 2. Refresh or reuse the cached `(local_slot, global_prop_slot)` + `extra_slots`.
        let cache_valid = storage.frames[top_idx]
            .cold
            .as_deref()
            .and_then(|c| c.promoted_globals.as_deref())
            .is_some_and(|c| c.global_layout_id == layout_id && c.realm_generation == realm_gen);

        if !cache_valid {
            let header = &storage.frames[top_idx];
            let prefix = &storage.registers[frame_base - super::PREFIX..frame_base];
            let (bc, realm) = super::frame_access::resolve_frame_bytecode_and_realm(
                is_root,
                self.root_bytecode,
                self.root_env.as_deref(),
                prefix,
                header,
            );
            let has_loop = has_backward_branch(&bc.reg_code.insts);
            let mut pairs: Vec<(u16, u32)> = Vec::new();
            let mut promoted_mask = 0_u64;
            let mut extra_slots: Vec<PromotedExtraSlot> = Vec::new();
            let mut extra_cache_map: Vec<u8> = Vec::new();
            if has_loop {
                let candidates =
                    (self.active.realm_binding_slots & !self.active.authoritative_slots) as u64;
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

                // Also discover mutated undeclared global_caches entries (e.g.
                // sloppy `x = x & i`) currently holding writable own Numbers on
                // `globalThis`, capped at 16 slots.
                let global_caches = bc.reg_code.global_caches();
                if !global_caches.is_empty() {
                    let mut written_caches: Vec<usize> = Vec::new();
                    for inst in &bc.reg_code.insts {
                        let idx = match inst.op {
                            RegOp::StoreGlobalSloppy if inst.b == NO_REG => Some(inst.imm as usize),
                            RegOp::StoreGlobalStrict => Some(inst.imm as usize),
                            RegOp::UpdateGlobal => {
                                let kind = inst.flags >> 2;
                                if kind == 0 || (kind == 1 && inst.b == NO_REG) {
                                    Some(inst.imm as usize)
                                } else {
                                    None
                                }
                            }
                            RegOp::BinaryGlobal if inst.imm >= 2 => {
                                if inst.imm == 2 || inst.a == NO_REG {
                                    Some(inst.b as usize)
                                } else {
                                    None
                                }
                            }
                            _ => None,
                        };
                        if let Some(cidx) = idx
                            && cidx < global_caches.len()
                            && !written_caches.contains(&cidx)
                        {
                            written_caches.push(cidx);
                            if written_caches.len() >= 16 {
                                break;
                            }
                        }
                    }
                    let strings = &bc.reg_code.strings;
                    for cidx in written_caches {
                        let cache = &global_caches[cidx];
                        if cache.mirror_slot != NO_REG {
                            continue;
                        }
                        let Some(name) = strings.get(cidx) else {
                            continue;
                        };
                        let cell = realm.binding_cells().cell(name);
                        if let Some(ref c) = cell
                            && (c.metadata().kind != BindingKind::ObjectStorage
                                || c.object_route_is_invalidated())
                        {
                            continue;
                        }
                        let Some((prop_slot, is_num)) =
                            global_this.probe_writable_own_data_slot_and_is_number(name)
                        else {
                            continue;
                        };
                        if !is_num
                            || pairs.iter().any(|&(_, existing)| existing == prop_slot)
                            || extra_slots.iter().any(|s| s.prop_slot == prop_slot)
                        {
                            continue;
                        }
                        if extra_cache_map.is_empty() {
                            extra_cache_map.resize(global_caches.len(), u8::MAX);
                        }
                        extra_cache_map[cidx] = extra_slots.len() as u8;
                        extra_slots.push(PromotedExtraSlot {
                            prop_slot,
                            cell,
                            value_bits: Cell::new(0),
                        });
                    }
                }
            }
            let cold = storage.frames[top_idx].cold.as_deref_mut()?;
            cold.promoted_globals = Some(Box::new(PromotedGlobalsCache {
                global_layout_id: layout_id,
                realm_generation: realm_gen,
                has_backward_branch: has_loop,
                promoted_mask,
                pairs: pairs.into_boxed_slice(),
                extra_slots: extra_slots.into_boxed_slice(),
                extra_cache_map: extra_cache_map.into_boxed_slice(),
                miss_streak: 0,
                cooldown: 0,
            }));
            if !has_loop {
                return None;
            }
        }

        // 3. Load promoted slot values into depth-0 `regs` + `extra_slots` under one borrow.
        let promoted_mask = {
            let cold = storage.frames[top_idx].cold.as_deref()?;
            let cache = cold.promoted_globals.as_deref()?;
            if cache.pairs.is_empty() && cache.extra_slots.is_empty() {
                return None;
            }
            let extra_refs: Vec<(u32, &Cell<u64>)> = cache
                .extra_slots
                .iter()
                .map(|s| (s.prop_slot, &s.value_bits))
                .collect();
            let frame_regs = &mut storage.registers[frame_base..frame_base + frame_width];
            if !global_this.load_promoted_slots(layout_id, &cache.pairs, &extra_refs, frame_regs) {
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

    /// Attempts to promote initialized read-only received upvalues for a
    /// depth-0 `CLEAN_SIMPLE | READONLY_UPVALUES` loop frame (e.g. after an
    /// `Interrupt` re-entry).
    #[cold]
    #[inline(never)]
    pub(super) fn try_promote_ro_upvalues_depth0(
        &mut self,
        top_idx: usize,
    ) -> Option<RoUpvalueSegmentGuard> {
        let storage = &mut self.runtime.active_storage;
        let frame_base = storage.frames[top_idx].service.base as usize;
        let frame_width = storage.frames[top_idx].width as usize;
        if frame_base < super::PREFIX {
            return None;
        }
        let (before, frame_tail) = storage.registers.split_at_mut(frame_base);
        let func = before[frame_base - super::PREFIX].as_function()?;
        let bc = func.bytecode.as_deref()?;
        let tpl = bc.direct_leaf_template()?;
        if !tpl.promote_ro_upvalues {
            return None;
        }
        let promoted_mask = try_promote_ro_upvalues_slice(
            &mut frame_tail[..frame_width],
            &mut self.active,
            func,
            tpl,
        );
        if promoted_mask == 0 {
            return None;
        }
        storage.frames[top_idx].flags |= PROMOTED_RO_UPVALUES;
        Some(RoUpvalueSegmentGuard {
            promoted_mask,
            num_locals: bc.locals.len(),
        })
    }

    /// Phase 1 of segment-exit demotion (runs immediately after
    /// `enter_fast_segment`, BEFORE `materialize_fast_frames`): clears
    /// promotion flags and restores depth-0's `ActiveFrameCache` masks.
    #[inline(never)]
    pub(super) fn restore_segment_promotion_state(
        &mut self,
        top_idx: usize,
        guard: &SegmentPromotionGuard,
    ) {
        match guard {
            SegmentPromotionGuard::Globals(g) => {
                g.global_this.set_global_promoted(false);
                self.runtime.active_storage.frames[top_idx].flags &= !PROMOTED_GLOBALS;
                let promoted_bits = u128::from(g.promoted_mask);
                let keep_mask = !promoted_bits;
                self.active.authoritative_slots = (self.active.authoritative_slots & keep_mask)
                    | (g.orig_authoritative_slots & promoted_bits);
                self.active.local_init_mask = (self.active.local_init_mask & keep_mask)
                    | (g.orig_local_init_mask & promoted_bits);
                self.active.fast_store_locals = (self.active.fast_store_locals & keep_mask)
                    | (g.orig_fast_store_locals & promoted_bits);
                self.active.fast_read_locals = (self.active.fast_read_locals & keep_mask)
                    | (g.orig_fast_read_locals & promoted_bits);
                self.active.fast_assign_locals = (self.active.fast_assign_locals & keep_mask)
                    | (g.orig_fast_assign_locals & promoted_bits);
                self.active.fast_local_flags = compute_fast_local_flags(
                    all_locals_mask(g.num_locals),
                    self.active.fast_read_locals,
                    self.active.fast_assign_locals,
                );
            }
            SegmentPromotionGuard::RoUpvalues(r) => {
                self.runtime.active_storage.frames[top_idx].flags &= !PROMOTED_RO_UPVALUES;
                self.active.fast_read_locals &= !u128::from(r.promoted_mask);
                self.active.fast_local_flags = compute_fast_local_flags(
                    all_locals_mask(r.num_locals),
                    self.active.fast_read_locals,
                    self.active.fast_assign_locals,
                );
            }
        }
    }

    /// Phase 2 of segment-exit demotion (runs AFTER `materialize_fast_frames`
    /// if `fast_depth > 0`, BEFORE `match exit_tag`): flushes/clears promoted
    /// depth-0 register slots and updates adaptive cooldown / sticky demotion.
    #[inline(never)]
    pub(super) fn finish_segment_promotion(
        &mut self,
        top_idx: usize,
        guard: SegmentPromotionGuard,
        exit_tag: SegmentTag,
        fast_depth: usize,
    ) {
        let storage = &mut self.runtime.active_storage;
        let frame_base = storage.frames[top_idx].service.base as usize;
        let frame_width = storage.frames[top_idx].width as usize;
        let frame_regs = &mut storage.registers[frame_base..frame_base + frame_width];
        match guard {
            SegmentPromotionGuard::Globals(g) => {
                if let Some(cold) = storage.frames[top_idx].cold.as_deref_mut()
                    && let Some(cache) = cold.promoted_globals.as_deref_mut()
                {
                    let extra_refs: Vec<(u32, &Cell<u64>, Option<&BindingCell>)> = cache
                        .extra_slots
                        .iter()
                        .map(|s| (s.prop_slot, &s.value_bits, s.cell.as_ref()))
                        .collect();
                    g.global_this.flush_promoted_slots(
                        g.layout_id,
                        &cache.pairs,
                        &extra_refs,
                        frame_regs,
                        Some(&cold.local_upvalues),
                    );
                    if exit_tag == SegmentTag::Interrupt || fast_depth > 0 {
                        cache.miss_streak = 0;
                        cache.cooldown = 0;
                    } else if exit_tag == SegmentTag::Miss {
                        cache.miss_streak = cache.miss_streak.saturating_add(1);
                        cache.cooldown = match cache.miss_streak {
                            0 | 1 => 0,
                            2 => 32,
                            3 => 128,
                            4 => 512,
                            _ => 4096,
                        };
                    }
                }
            }
            SegmentPromotionGuard::RoUpvalues(r) => {
                let mut rem = r.promoted_mask;
                while rem != 0 {
                    let s = rem.trailing_zeros() as usize;
                    rem &= rem - 1;
                    clear_slot(&mut frame_regs[s]);
                }
                if exit_tag == SegmentTag::Miss && fast_depth == 0 {
                    storage.frames[top_idx].flags |= RO_UPVALUES_DEMOTED;
                }
            }
        }
    }
}

/// Computes the 64-bit promoted-global slot mask for an active promoted frame.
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
        // Verify loop function reading read-only upvalue gets promote_ro_upvalues = true.
        let gr = realm
            .eval(
                r#"
                var gOne = 1;
                function runGR(n) {
                    var s = 0;
                    for (var i = 0; i < n; i++) { s += gOne; }
                    return s;
                }
                runGR
                "#,
            )
            .expect("runGR");
        let gr_fn = gr.as_function().expect("fn");
        let gr_tpl = gr_fn
            .bytecode
            .as_deref()
            .expect("bc")
            .direct_leaf_template()
            .expect("tpl");
        assert!(
            gr_tpl.promote_ro_upvalues,
            "runGR must admit promote_ro_upvalues"
        );
    }

    #[test]
    fn promoted_globals_and_ro_upvalues_edge_cases_preserve_spec_semantics() {
        // 1. Isolated top-level function call + hoisted var loop + undeclared sloppy global loop.
        assert_eq!(
            eval(
                r#"
                function addOne(x) { return x + 1; }
                var total = 0;
                for (var i = 0; i < 200; i++) {
                    total += addOne(i);
                }
                undeclaredBits = 4294967296;
                for (var j = 0; j < 200; j++) {
                    undeclaredBits = undeclaredBits & j;
                }
                var bits = 0xffff;
                for (var k = 1; k <= 10; k++) {
                    bits = bits & (0xffff ^ (1 << k));
                }
                total + bits + undeclaredBits;
                "#
            ),
            Value::number((200 * 201 / 2) as f64 + (0xffff ^ 0x07fe) as f64)
        );

        // 2. Undeclared sloppy global read + mutation + aliasing with globalThis.
        assert_eq!(
            eval(
                r#"
                sloppyNum = 10;
                var acc = 0;
                for (var i = 1; i <= 5; i++) {
                    sloppyNum = sloppyNum + i;
                    acc += globalThis.sloppyNum;
                }
                acc + sloppyNum;
                "#
            ),
            Value::number((11 + 13 + 16 + 20 + 25 + 25) as f64)
        );

        // 3. Aliased globalThis read/write and `this` observation inside loop.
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

        // 4. Object.create(globalThis) both before and inside a loop.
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

        // 5. Non-isolated closure mutating promoted top-level var AND read-only upvalue inside loop!
        assert_eq!(
            eval(
                r#"
                var shared = 1;
                function bump() { shared += 10; }
                function readInLoopWithMutator(n) {
                    var sum = 0;
                    for (var i = 0; i < n; i++) {
                        sum += shared;
                        bump();
                    }
                    return sum;
                }
                readInLoopWithMutator(5);
                "#
            ),
            Value::number((1 + 11 + 21 + 31 + 41) as f64)
        );

        // 6. RO upvalue promoted inside loop, mutated via globalThis.shared inside loop!
        assert_eq!(
            eval(
                r#"
                var gMut = 1;
                function readAndMutateViaGlobalThis(n) {
                    var sum = 0;
                    for (var i = 0; i < n; i++) {
                        sum += gMut;
                        globalThis.gMut = gMut + 1;
                    }
                    return sum;
                }
                readAndMutateViaGlobalThis(5);
                "#
            ),
            Value::number((1 + 2 + 3 + 4 + 5) as f64)
        );

        // 7. FAST_BORROWED_CALLEE materialization on fast_depth > 0 miss inside isolated callee.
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

        // 8. Generator resumed inside promoted top-level and promoted-RO-upvalue for-of loops.
        assert_eq!(
            eval(
                r#"
                var gShared = 0;
                function* gen() {
                    for (var k = 0; k < 5; k++) {
                        gShared += 10;
                        yield gShared;
                    }
                }
                function consumeInRoLoop() {
                    var out = 0;
                    for (var v of gen()) {
                        out += v + gShared;
                    }
                    return out;
                }
                consumeInRoLoop();
                "#
            ),
            Value::number(((10 + 20 + 30 + 40 + 50) * 2) as f64)
        );

        // 9. Read-only global property must not be promoted (sloppy ignores, strict throws).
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

        // 10. Strict-mode top-level script with promoted vars.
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
