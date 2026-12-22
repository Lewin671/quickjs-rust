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
    CLEAN_GLOBAL_SCRIPT, PROMOTE_EXTRA_GLOBALS, PROMOTE_GLOBAL_SLOTS, PROMOTE_RO_UPVALUES,
    PROMOTED_GLOBALS, PROMOTED_RO_UPVALUES, SEGMENT_GLOBAL_PROMOTABLE, clear_slot,
};
use crate::bytecode::ir::{FrameTemplate, backward_branch_loop_span};
use crate::bytecode::reg_code::{NO_REG, RegOp};
use crate::bytecode::vm::unchecked::SegmentTag;
use crate::{Function, ObjectRef, Value};

pub(super) const PROMO_NONE: u8 = 0;
pub(super) const PROMO_GLOBALS: u8 = 1;
pub(super) const PROMO_RO_UPVALUES: u8 = 2;

#[cfg(test)]
thread_local! {
    static TEST_MAX_PROMOTED_EXTRA_SLOTS: Cell<usize> = const { Cell::new(0) };
}

pub(crate) struct PromotedExtraSlot {
    pub(crate) prop_slot: u32,
    pub(crate) cell: Option<BindingCell>,
}

pub(in crate::bytecode) struct PromotedGlobalsCache {
    global_this: ObjectRef,
    global_layout_id: u64,
    realm_generation: u64,
    has_backward_branch: bool,
    promoted_mask: u64,
    /// Bitmask of `sloppy_global_fallback` slots belonging to promoted
    /// `extra_slots` (verified `0` on segment entry in `cache_valid` so Phase 1
    /// can consult `extra_slot(cidx)` directly without touching `global_caches`).
    extra_sloppy_mask: u128,
    pairs: Box<[(u16, u32)]>,
    /// Candidate top-level `BindingKind::Lexical` (`let`/`const`/`class`)
    /// realm-binding slots `< 64`: `(local_slot, mutable)`.
    lexical_slots: Box<[(u16, bool)]>,
    /// Subset of `lexical_slots` actually initialized and promoted as mutable
    /// registers for the current segment (flushed back to `local_upvalues` on exit).
    active_lexical_mut_mask: u64,
    /// Subset of `lexical_slots` actually initialized and promoted as read-only
    /// registers (`const`) for the current segment (cleared on exit).
    active_lexical_ro_mask: u64,
    extra_slots: Box<[PromotedExtraSlot]>,
    extra_values: Box<[Cell<u64>]>,
    extra_cache_map: Box<[u8]>,
    orig_authoritative_slots: u128,
    orig_local_init_mask: u128,
    orig_fast_store_locals: u128,
    orig_fast_read_locals: u128,
    orig_fast_assign_locals: u128,
    num_locals: usize,
    entry_pc: u32,
    max_miss_pc: u32,
    miss_streak: u8,
    pending_extra_rechecks: u8,
    backward_jump_pcs: Box<[u32]>,
}

impl PromotedGlobalsCache {
    #[inline(always)]
    pub(super) fn extra_slot(&self, cache_idx: usize) -> Option<&Cell<u64>> {
        let &mapped = self.extra_cache_map.get(cache_idx)?;
        self.extra_values.get(usize::from(mapped))
    }

    #[inline(always)]
    pub(super) fn global_layout_id(&self) -> u64 {
        self.global_layout_id
    }

    #[inline(always)]
    pub(super) fn realm_generation(&self) -> u64 {
        self.realm_generation
    }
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
    tpl: &FrameTemplate,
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
pub(in crate::bytecode) fn clear_ro_upvalues_slice(regs: &mut [Value], tpl: &FrameTemplate) {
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
    tpl: &FrameTemplate,
) {
    active.fast_read_locals &= !tpl.received_upvalue_mask;
    active.fast_local_flags = compute_fast_local_flags(
        tpl.all_locals_mask,
        active.fast_read_locals,
        active.fast_assign_locals,
    );
}

impl Vm<'_, '_> {
    /// Single cold-dispatched depth-0 promotion entry gated by
    /// `(flags & SEGMENT_PROMOTABLE) != 0` in `Vm::dispatch`. Returns a 1-byte
    /// tag (`PROMO_NONE`, `PROMO_GLOBALS`, or `PROMO_RO_UPVALUES`) so
    /// `Vm::dispatch` keeps zero promotion state on its stack.
    #[cold]
    #[inline(never)]
    pub(super) fn try_enter_segment_promotion(&mut self, top_idx: usize, flags: u32) -> u8 {
        if (flags & SEGMENT_GLOBAL_PROMOTABLE) != 0 {
            if self.try_promote_clean_global_slots(top_idx, flags) {
                PROMO_GLOBALS
            } else {
                PROMO_NONE
            }
        } else if self.try_promote_ro_upvalues_depth0(top_idx) {
            PROMO_RO_UPVALUES
        } else {
            PROMO_NONE
        }
    }

    /// Re-arms global-promotion eligibility when an unpromoted segment completed
    /// a full clean interrupt quantum (`SegmentTag::Interrupt`, `fast_depth == 0`),
    /// signaling that the frame has entered a genuine hot loop.
    #[cold]
    #[inline(never)]
    pub(super) fn reset_global_promotion_cooldown(&mut self, top_idx: usize, flags: u32) {
        let rearm = self
            .runtime
            .active_storage
            .frame_cold_mut(top_idx)
            .and_then(|cold| cold.promoted_globals.as_deref_mut())
            .is_some_and(|cache| {
                if cache.has_backward_branch
                    && (!cache.pairs.is_empty()
                        || !cache.lexical_slots.is_empty()
                        || !cache.extra_slots.is_empty())
                {
                    cache.miss_streak = 0;
                    true
                } else {
                    false
                }
            });
        if rearm {
            let header = &mut self.runtime.active_storage.frames[top_idx];
            if (flags & CLEAN_GLOBAL_SCRIPT) != 0 {
                header.flags |= PROMOTE_GLOBAL_SLOTS;
            } else {
                header.flags |= PROMOTE_EXTRA_GLOBALS;
            }
        }
    }

    /// Attempts to promote clean hoisted writable `globalThis` `var`/function
    /// slots `< 64` (for `CLEAN_GLOBAL_SCRIPT`) and/or mutated undeclared
    /// writable numeric globals (`extra_slots`, for `CLEAN_GLOBAL_SCRIPT |
    /// PROMOTE_EXTRA_GLOBALS`) for one `enter_fast_segment` run.
    #[cold]
    #[inline(never)]
    fn try_promote_clean_global_slots(&mut self, top_idx: usize, flags: u32) -> bool {
        let is_global_script = (flags & CLEAN_GLOBAL_SCRIPT) != 0;
        if !is_global_script && self.runtime.active_storage.frame_cold(top_idx).is_none() {
            let _ = self.cold_mut();
        }
        let is_root = top_idx == self.boundary_depth;
        let storage = &mut self.runtime.active_storage;
        let frame_base = storage.frames[top_idx].base as usize;
        let frame_width = usize::from(storage.frames[top_idx].width);

        // 1. Check backward-branch gate and gather globalThis handle.
        let (global_this, layout_id, realm_gen, num_locals) = {
            let Some(cold) = storage.frame_cold(top_idx) else {
                storage.frames[top_idx].flags &= !SEGMENT_GLOBAL_PROMOTABLE;
                return false;
            };
            if let Some(cache) = cold.promoted_globals.as_deref()
                && !cache.has_backward_branch
            {
                storage.frames[top_idx].flags &= !SEGMENT_GLOBAL_PROMOTABLE;
                return false;
            }
            let header_flags = storage.frames[top_idx].flags;
            let prefix = &storage.registers[frame_base - super::PREFIX..frame_base];
            let (bc, realm) = super::frame_access::resolve_frame_bytecode_and_realm(
                is_root,
                self.root_bytecode,
                self.root_env.as_deref(),
                prefix,
                header_flags,
                storage.frame_program(top_idx),
                storage.owner_at(top_idx),
            );
            let realm_gen = realm.binding_cells().generation();
            if is_global_script && self.active.realm_binding_generation != realm_gen {
                return false;
            }
            let Some(global_this) = realm.global_object().cloned() else {
                return false;
            };
            let Some(layout_id) = global_this.promotable_global_layout_id() else {
                return false;
            };
            (global_this, layout_id, realm_gen, bc.locals.len())
        };

        // 2. Refresh or reuse the cached `(local_slot, global_prop_slot)` + `extra_slots`.
        let prev_cache_meta = storage
            .frame_cold(top_idx)
            .and_then(|c| c.promoted_globals.as_deref())
            .map(|c| {
                (
                    c.global_layout_id,
                    c.realm_generation,
                    c.extra_slots.len(),
                    c.pending_extra_rechecks,
                    c.max_miss_pc,
                    c.miss_streak,
                    c.extra_sloppy_mask,
                )
            });
        let cache_valid =
            prev_cache_meta.is_some_and(|(lid, rgen, _, pending, _, _, sloppy_mask)| {
                lid == layout_id
                    && rgen == realm_gen
                    && pending == 0
                    && (self.active.local_init_mask & sloppy_mask) == 0
            });

        if !cache_valid {
            let header_flags = storage.frames[top_idx].flags;
            let prefix = &storage.registers[frame_base - super::PREFIX..frame_base];
            let (bc, realm) = super::frame_access::resolve_frame_bytecode_and_realm(
                is_root,
                self.root_bytecode,
                self.root_env.as_deref(),
                prefix,
                header_flags,
                storage.frame_program(top_idx),
                storage.owner_at(top_idx),
            );
            let loop_span = backward_branch_loop_span(&bc.reg_code.insts);
            let has_loop = loop_span.is_some();
            let mut backward_jump_pcs: Vec<u32> = Vec::new();
            if has_loop {
                for (pc, inst) in bc.reg_code.insts.iter().enumerate() {
                    if crate::bytecode::vm::unchecked::op_has_jump_target_imm(inst.op)
                        && (inst.imm as usize) <= pc
                    {
                        backward_jump_pcs.push(pc as u32);
                    }
                }
            }
            let mut pairs: Vec<(u16, u32)> = Vec::new();
            let mut lexical_slots: Vec<(u16, bool)> = Vec::new();
            let mut promoted_mask = 0_u64;
            let mut extra_sloppy_mask = 0_u128;
            let mut extra_slots: Vec<PromotedExtraSlot> = Vec::new();
            let mut extra_values: Vec<Cell<u64>> = Vec::new();
            let mut extra_cache_map: Vec<u8> = Vec::new();
            let mut has_written_extra_candidates = false;
            let mut saw_non_num_extra_candidate = false;
            if let Some((min_loop, max_loop)) = loop_span {
                let global_caches = bc.reg_code.global_caches();
                if is_global_script {
                    let candidates =
                        ((self.active.realm_binding_slots | bc.binding_plan.realm_lexical_mask)
                            & !self.active.authoritative_slots) as u64;
                    let Some(cold_ref) = storage.frame_cold(top_idx) else {
                        return false;
                    };
                    let upvalues = &cold_ref.local_upvalues;
                    let mut rem = candidates;
                    while rem != 0 {
                        let slot = rem.trailing_zeros() as usize;
                        rem &= rem - 1;
                        if slot >= frame_width || slot >= bc.locals.len() {
                            continue;
                        }
                        let local = &bc.locals[slot];
                        if local.compiler_temporary || local.parameter {
                            continue;
                        }
                        let Some(cell) = upvalues.get(slot).and_then(Option::as_ref) else {
                            continue;
                        };
                        if local.hoisted {
                            if !local.mutable
                                || bc.locals.iter().position(|l| l.name == local.name) != Some(slot)
                                || cell.metadata().kind != BindingKind::ObjectStorage
                                || cell.object_route_is_invalidated()
                            {
                                continue;
                            }
                            let Some(prop_slot) =
                                global_this.probe_writable_own_data_slot(&local.name)
                            else {
                                continue;
                            };
                            if pairs.iter().any(|&(_, existing)| existing == prop_slot) {
                                continue;
                            }
                            pairs.push((slot as u16, prop_slot));
                            promoted_mask |= 1_u64 << slot;
                        } else if cell.metadata().kind == BindingKind::Lexical {
                            let mutable = local.mutable && cell.metadata().mutable;
                            lexical_slots.push((slot as u16, mutable));
                        }
                    }
                }

                // Discover mutated undeclared `global_caches` entries (e.g.
                // sloppy `x = x & i`, `a2 += ...`) currently holding writable
                // own Numbers on `globalThis`, capped at 16 slots.
                if !global_caches.is_empty() {
                    let mut written_caches: Vec<usize> = Vec::new();
                    for inst in &bc.reg_code.insts[min_loop..=max_loop] {
                        let idx = match inst.op {
                            RegOp::StoreGlobalSloppy
                            | RegOp::StoreGlobalStrict
                            | RegOp::StoreLocalOrGlobalSloppy
                            | RegOp::UpdateGlobal => Some(inst.imm as usize),
                            RegOp::BinaryGlobal if inst.imm >= 2 => Some(inst.b as usize),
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
                    has_written_extra_candidates = !written_caches.is_empty();
                    let strings = &bc.reg_code.strings;
                    for cidx in written_caches {
                        let cache = &global_caches[cidx];
                        if cache.mirror_slot != NO_REG
                            && cache.mirror_slot != cache.sloppy_fallback_slot
                        {
                            continue;
                        }
                        if !is_global_script && cache.has_global_hoist_slot {
                            continue;
                        }
                        if cache.sloppy_fallback_slot != NO_REG {
                            let fslot = usize::from(cache.sloppy_fallback_slot);
                            if fslot >= 128
                                || fslot >= bc.locals.len()
                                || !bc.locals[fslot].sloppy_global_fallback
                                || (self.active.local_init_mask & (1_u128 << fslot)) != 0
                            {
                                continue;
                            }
                        }
                        let Some(name) = strings.get(cidx) else {
                            continue;
                        };
                        if bc
                            .locals
                            .iter()
                            .any(|l| !l.sloppy_global_fallback && l.name == *name)
                        {
                            continue;
                        }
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
                        if !is_num {
                            saw_non_num_extra_candidate = true;
                            continue;
                        }
                        if pairs.iter().any(|&(_, existing)| existing == prop_slot)
                            || extra_slots.iter().any(|s| s.prop_slot == prop_slot)
                        {
                            continue;
                        }
                        if extra_cache_map.is_empty() {
                            extra_cache_map.resize(global_caches.len(), u8::MAX);
                        }
                        if cache.sloppy_fallback_slot != NO_REG {
                            extra_sloppy_mask |= 1_u128 << cache.sloppy_fallback_slot;
                        }
                        debug_assert!(extra_slots.len() < u8::MAX as usize);
                        extra_cache_map[cidx] = extra_slots.len() as u8;
                        extra_slots.push(PromotedExtraSlot { prop_slot, cell });
                        extra_values.push(Cell::new(0));
                    }
                }
            }
            let empty_and_permanent = !has_loop
                || (pairs.is_empty() && lexical_slots.is_empty() && !has_written_extra_candidates);
            let same_layout_no_growth =
                prev_cache_meta.filter(|&(lid, rgen, prev_len, _, _, _, _)| {
                    lid == layout_id && rgen == realm_gen && extra_slots.len() <= prev_len
                });
            let pending_extra_rechecks = if !saw_non_num_extra_candidate {
                0
            } else if let Some((_, _, _, prev_pending, _, _, _)) = same_layout_no_growth {
                prev_pending.saturating_sub(1)
            } else {
                4
            };
            let (max_miss_pc, miss_streak) = match same_layout_no_growth {
                Some((_, _, _, _, prev_max_miss, prev_streak, _)) => (prev_max_miss, prev_streak),
                None => (u32::MAX, 0),
            };
            let Some(cold) = storage.frame_cold_mut(top_idx) else {
                return false;
            };
            cold.promoted_globals = Some(Box::new(PromotedGlobalsCache {
                global_this,
                global_layout_id: layout_id,
                realm_generation: realm_gen,
                has_backward_branch: has_loop,
                promoted_mask,
                extra_sloppy_mask,
                pairs: pairs.into_boxed_slice(),
                lexical_slots: lexical_slots.into_boxed_slice(),
                active_lexical_mut_mask: 0,
                active_lexical_ro_mask: 0,
                extra_slots: extra_slots.into_boxed_slice(),
                extra_values: extra_values.into_boxed_slice(),
                extra_cache_map: extra_cache_map.into_boxed_slice(),
                orig_authoritative_slots: 0,
                orig_local_init_mask: 0,
                orig_fast_store_locals: 0,
                orig_fast_read_locals: 0,
                orig_fast_assign_locals: 0,
                num_locals,
                entry_pc: 0,
                max_miss_pc,
                miss_streak,
                pending_extra_rechecks,
                backward_jump_pcs: backward_jump_pcs.into_boxed_slice(),
            }));
            if empty_and_permanent {
                storage.frames[top_idx].flags &= !SEGMENT_GLOBAL_PROMOTABLE;
                return false;
            }
        }

        // 3. Load promoted slot values into depth-0 `regs` + `extra_slots` under one borrow
        //    and stash original `ActiveFrameCache` masks inside `PromotedGlobalsCache`.
        let (mut_mask, ro_mask) = {
            let aux_idx = storage.frames[top_idx].aux_idx();
            if aux_idx == super::super::frame_bank::NO_AUX {
                return false;
            }
            let Some(cold) = storage.aux[aux_idx as usize]
                .as_mut()
                .and_then(|a| a.cold.as_deref_mut())
            else {
                return false;
            };
            let Some(cache) = cold.promoted_globals.as_deref_mut() else {
                return false;
            };
            if cache.pairs.is_empty()
                && cache.lexical_slots.is_empty()
                && cache.extra_slots.is_empty()
            {
                return false;
            }
            #[cfg(test)]
            TEST_MAX_PROMOTED_EXTRA_SLOTS.with(|c| c.set(c.get().max(cache.extra_slots.len())));
            let frame_regs = &mut storage.registers[frame_base..frame_base + frame_width];
            let has_global_obj_slots = !cache.pairs.is_empty() || !cache.extra_slots.is_empty();
            if has_global_obj_slots
                && !cache.global_this.load_promoted_slots(
                    layout_id,
                    &cache.pairs,
                    &cache.extra_slots,
                    &cache.extra_values,
                    frame_regs,
                )
            {
                return false;
            }
            let mut active_lex_mut = 0_u64;
            let mut active_lex_ro = 0_u64;
            for &(slot, mutable) in cache.lexical_slots.iter() {
                let s = usize::from(slot);
                if let Some(cell) = cold.local_upvalues.get(s).and_then(Option::as_ref)
                    && cell.copy_value_into(&mut frame_regs[s])
                {
                    if mutable {
                        active_lex_mut |= 1_u64 << s;
                    } else {
                        active_lex_ro |= 1_u64 << s;
                    }
                }
            }
            if !has_global_obj_slots && active_lex_mut == 0 && active_lex_ro == 0 {
                return false;
            }
            cache.active_lexical_mut_mask = active_lex_mut;
            cache.active_lexical_ro_mask = active_lex_ro;
            cache.orig_authoritative_slots = self.active.authoritative_slots;
            cache.orig_local_init_mask = self.active.local_init_mask;
            cache.orig_fast_store_locals = self.active.fast_store_locals;
            cache.orig_fast_read_locals = self.active.fast_read_locals;
            cache.orig_fast_assign_locals = self.active.fast_assign_locals;
            cache.num_locals = num_locals;
            cache.entry_pc = storage.frames[top_idx].pc;
            if has_global_obj_slots {
                cache.global_this.set_global_promoted(true);
            }
            (cache.promoted_mask | active_lex_mut, active_lex_ro)
        };

        // 4. Arm `PROMOTED_GLOBALS` and promoted active masks.
        storage.frames[top_idx].flags |= PROMOTED_GLOBALS;
        if mut_mask != 0 {
            let promoted_bits = u128::from(mut_mask);
            debug_assert_eq!(self.active.authoritative_slots & promoted_bits, 0);
            self.active.authoritative_slots |= promoted_bits;
            self.active.local_init_mask |= promoted_bits;
            self.active.fast_store_locals |= promoted_bits;
            self.active.fast_read_locals |= promoted_bits;
            self.active.fast_assign_locals |= promoted_bits;
        }
        if ro_mask != 0 {
            let ro_bits = u128::from(ro_mask);
            self.active.local_init_mask |= ro_bits;
            self.active.fast_read_locals |= ro_bits;
        }
        if (mut_mask | ro_mask) != 0 {
            self.active.fast_local_flags = compute_fast_local_flags(
                all_locals_mask(num_locals),
                self.active.fast_read_locals,
                self.active.fast_assign_locals,
            );
        }
        true
    }

    /// Attempts to promote initialized read-only received upvalues for a
    /// depth-0 `PROMOTE_RO_UPVALUES` loop frame.
    #[cold]
    #[inline(never)]
    fn try_promote_ro_upvalues_depth0(&mut self, top_idx: usize) -> bool {
        let storage = &mut self.runtime.active_storage;
        let frame_base = storage.frames[top_idx].base as usize;
        let frame_width = usize::from(storage.frames[top_idx].width);
        if frame_base < super::PREFIX {
            return false;
        }
        let (before, frame_tail) = storage.registers.split_at_mut(frame_base);
        let Some(func) = before[frame_base - super::PREFIX].as_function() else {
            return false;
        };
        let Some(bc) = func.bytecode.as_deref() else {
            return false;
        };
        let Some(tpl) = bc.frame_template() else {
            return false;
        };
        if !tpl.ro_upvalue_promotion_enabled() {
            storage.frames[top_idx].flags &= !PROMOTE_RO_UPVALUES;
            return false;
        }
        let promoted_mask = try_promote_ro_upvalues_slice(
            &mut frame_tail[..frame_width],
            &mut self.active,
            func,
            tpl,
        );
        if promoted_mask == 0 {
            return false;
        }
        storage.frames[top_idx].flags |= PROMOTED_RO_UPVALUES;
        true
    }

    /// Combined depth-0 segment-exit demotion + flush (when `fast_depth == 0`,
    /// no `materialize_fast_frames` runs so state restore and slot flush happen
    /// in a single cold call).
    #[cold]
    #[inline(never)]
    pub(super) fn finish_segment_promotion_depth0(
        &mut self,
        top_idx: usize,
        promoted: u8,
        exit_pc: usize,
        exit_tag: SegmentTag,
    ) {
        self.restore_segment_promotion_state(top_idx, promoted);
        self.finish_segment_promotion_slots(top_idx, promoted, exit_pc, exit_tag, false);
    }

    /// Phase 1 of segment-exit demotion (runs BEFORE `materialize_fast_frames`
    /// when `fast_depth > 0`): clears promotion flags and restores depth-0's
    /// `ActiveFrameCache` masks.
    #[cold]
    #[inline(never)]
    pub(super) fn restore_segment_promotion_state(&mut self, top_idx: usize, promoted: u8) {
        let storage = &mut self.runtime.active_storage;
        if promoted == PROMO_GLOBALS {
            storage.frames[top_idx].flags &= !PROMOTED_GLOBALS;
            if let Some(cold) = storage.frame_cold(top_idx)
                && let Some(cache) = cold.promoted_globals.as_deref()
            {
                cache.global_this.set_global_promoted(false);
                let all_promoted = cache.promoted_mask
                    | cache.active_lexical_mut_mask
                    | cache.active_lexical_ro_mask;
                if all_promoted != 0 {
                    let promoted_bits = u128::from(all_promoted);
                    let keep_mask = !promoted_bits;
                    self.active.authoritative_slots = (self.active.authoritative_slots & keep_mask)
                        | (cache.orig_authoritative_slots & promoted_bits);
                    self.active.local_init_mask = (self.active.local_init_mask & keep_mask)
                        | (cache.orig_local_init_mask & promoted_bits);
                    self.active.fast_store_locals = (self.active.fast_store_locals & keep_mask)
                        | (cache.orig_fast_store_locals & promoted_bits);
                    self.active.fast_read_locals = (self.active.fast_read_locals & keep_mask)
                        | (cache.orig_fast_read_locals & promoted_bits);
                    self.active.fast_assign_locals = (self.active.fast_assign_locals & keep_mask)
                        | (cache.orig_fast_assign_locals & promoted_bits);
                    self.active.fast_local_flags = compute_fast_local_flags(
                        all_locals_mask(cache.num_locals),
                        self.active.fast_read_locals,
                        self.active.fast_assign_locals,
                    );
                }
            }
        } else if promoted == PROMO_RO_UPVALUES {
            storage.frames[top_idx].flags &= !PROMOTED_RO_UPVALUES;
            let frame_base = storage.frames[top_idx].base as usize;
            if frame_base >= super::PREFIX
                && let Some(func) = storage.registers[frame_base - super::PREFIX].as_function()
                && let Some(bc) = func.bytecode.as_deref()
                && let Some(tpl) = bc.frame_template()
            {
                demote_ro_upvalues_state(&mut self.active, tpl);
            }
        }
    }

    /// Phase 2 of segment-exit demotion: flushes/clears promoted depth-0
    /// register slots and updates adaptive saturation state.
    #[cold]
    #[inline(never)]
    pub(super) fn finish_segment_promotion_slots(
        &mut self,
        top_idx: usize,
        promoted: u8,
        exit_pc: usize,
        exit_tag: SegmentTag,
        nested_exit: bool,
    ) {
        let storage = &mut self.runtime.active_storage;
        let frame_base = storage.frames[top_idx].base as usize;
        let frame_width = usize::from(storage.frames[top_idx].width);
        let frame_pc = storage.frames[top_idx].pc;
        let aux_idx = storage.frames[top_idx].aux_idx();
        if promoted == PROMO_GLOBALS {
            let mut disable_promotion = false;
            if aux_idx != crate::bytecode::frame_bank::NO_AUX
                && let Some(aux) = storage.aux[aux_idx as usize].as_mut()
                && let Some(cold) = aux.cold.as_deref_mut()
                && let Some(cache) = cold.promoted_globals.as_deref_mut()
            {
                let frame_regs = &mut storage.registers[frame_base..frame_base + frame_width];
                if !cache.pairs.is_empty() || !cache.extra_slots.is_empty() {
                    cache.global_this.flush_promoted_slots(
                        cache.global_layout_id,
                        &cache.pairs,
                        &cache.extra_slots,
                        &cache.extra_values,
                        frame_regs,
                        Some(&cold.local_upvalues),
                    );
                }
                let mut rem = cache.active_lexical_mut_mask;
                cache.active_lexical_mut_mask = 0;
                while rem != 0 {
                    let slot = rem.trailing_zeros() as usize;
                    rem &= rem - 1;
                    let value = std::mem::replace(&mut frame_regs[slot], Value::undefined());
                    if let Some(cell) = cold.local_upvalues.get(slot).and_then(Option::as_ref) {
                        let res = cell.try_replace_initialized_lexical(value);
                        debug_assert!(
                            res.is_ok(),
                            "promoted lexical slot must be initialized & mutable"
                        );
                    }
                }
                let mut ro_rem = cache.active_lexical_ro_mask;
                cache.active_lexical_ro_mask = 0;
                while ro_rem != 0 {
                    let slot = ro_rem.trailing_zeros() as usize;
                    ro_rem &= ro_rem - 1;
                    clear_slot(&mut frame_regs[slot]);
                }
                let crossed_loop_exit = !nested_exit
                    && cache
                        .backward_jump_pcs
                        .iter()
                        .any(|&jump_pc| cache.entry_pc <= jump_pc && (exit_pc as u32) > jump_pc);
                if (exit_tag == SegmentTag::Interrupt && !nested_exit) || crossed_loop_exit {
                    cache.miss_streak = 0;
                } else if exit_tag == SegmentTag::Miss {
                    // Straight-line startup misses advance `exit_pc` strictly
                    // past `max_miss_pc` and never arm saturation; revisiting
                    // any PC `<= max_miss_pc` (loop thrashing across 1 or N
                    // sites) saturates and clears `SEGMENT_GLOBAL_PROMOTABLE`
                    // so subsequent loop iterations pay zero promotion calls.
                    let miss_pc = if !nested_exit {
                        exit_pc as u32
                    } else {
                        frame_pc
                    };
                    if cache.max_miss_pc == u32::MAX || miss_pc > cache.max_miss_pc {
                        cache.max_miss_pc = miss_pc;
                    } else {
                        cache.miss_streak = cache.miss_streak.saturating_add(1);
                        if cache.miss_streak >= 2 {
                            disable_promotion = true;
                        }
                    }
                }
            }
            if disable_promotion {
                storage.frames[top_idx].flags &= !SEGMENT_GLOBAL_PROMOTABLE;
            }
        } else if promoted == PROMO_RO_UPVALUES && frame_base >= super::PREFIX {
            let (before, frame_tail) = storage.registers.split_at_mut(frame_base);
            if let Some(func) = before[frame_base - super::PREFIX].as_function()
                && let Some(bc) = func.bytecode.as_deref()
                && let Some(tpl) = bc.frame_template()
            {
                clear_ro_upvalues_slice(&mut frame_tail[..frame_width], tpl);
                let miss_pc = if !nested_exit {
                    exit_pc as u32
                } else {
                    frame_pc
                };
                if exit_tag == SegmentTag::Miss {
                    if miss_pc < tpl.ro_loop_min_pc {
                        // Pre-loop prologue miss: charge one demote so early-exiting
                        // functions saturate, while keeping `PROMOTE_RO_UPVALUES`
                        // armed on this frame while still under the limit.
                        if !nested_exit {
                            tpl.note_ro_upvalue_demote(1);
                        }
                        if !tpl.ro_upvalue_promotion_enabled() {
                            storage.frames[top_idx].flags &= !PROMOTE_RO_UPVALUES;
                        }
                    } else if miss_pc > tpl.ro_loop_max_pc {
                        storage.frames[top_idx].flags &= !PROMOTE_RO_UPVALUES;
                        if !nested_exit {
                            tpl.reset_ro_upvalue_demotes();
                        }
                    } else {
                        storage.frames[top_idx].flags &= !PROMOTE_RO_UPVALUES;
                        if !nested_exit {
                            tpl.note_ro_upvalue_demote(1);
                        }
                    }
                } else if exit_tag == SegmentTag::Interrupt
                    && !nested_exit
                    && tpl.ro_loop_min_pc <= miss_pc
                    && miss_pc <= tpl.ro_loop_max_pc
                {
                    tpl.reset_ro_upvalue_demotes();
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
    use super::TEST_MAX_PROMOTED_EXTRA_SLOTS;
    use crate::bytecode::ir::{
        TPL_GLOBAL_ISOLATED, TPL_PROMOTE_EXTRA_GLOBALS, TPL_PROMOTE_RO_UPVALUES,
    };
    use crate::{Runtime, Value};
    use std::cell::Cell;

    fn eval(source: &str) -> Value {
        let runtime = Runtime::new();
        let realm = runtime.create_realm();
        realm.eval(source).expect("script should succeed")
    }

    /// A finalizer does not make a callee touch the caller's promoted globals,
    /// and a throw out of it writes them back before the catch reads them.
    #[test]
    fn finalizing_leaf_is_isolated_and_its_throw_sees_current_globals() {
        let runtime = Runtime::new();
        let realm = runtime.create_realm();
        let leaf = realm
            .eval("function leaf(x) { try { if (x === 5) throw x; return x } finally { } } leaf")
            .expect("leaf");
        let bytecode = leaf.as_function().unwrap().bytecode.clone().unwrap();
        assert!(
            bytecode
                .frame_template()
                .expect("frame template")
                .has_flag(TPL_GLOBAL_ISOLATED)
        );
        let seen = realm
            .eval(
                "var total = 0, seen = ''; \
                 function read() { return total } \
                 function run(n) { \
                   for (var i = 0; i < n; i++) { \
                     total += 1; \
                     try { total += leaf(i) } catch (e) { seen += read() + ':' + e } \
                   } \
                   return seen + '|' + total \
                 } \
                 run(8)",
            )
            .expect("run");
        // 1+0 1+1 1+2 1+3 1+4 = 15, then 16 when leaf(5) throws.
        assert_eq!(seen, crate::Value::string("16:5|31".into()));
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
        let tpl = bc.frame_template().expect("frame template");
        assert!(
            tpl.has_flag(TPL_GLOBAL_ISOLATED),
            "addOne must be global_isolated"
        );
        let plan = crate::bytecode::vm_call_fast::resolve_frame_call_plan(f);
        assert_ne!(
            plan & crate::bytecode::vm_call_fast::PLAN_GLOBAL_ISOLATED,
            0,
            "addOne must carry PLAN_GLOBAL_ISOLATED"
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
            .frame_template()
            .expect("tpl");
        assert!(
            gr_tpl.has_flag(TPL_PROMOTE_RO_UPVALUES),
            "runGR must admit promote_ro_upvalues"
        );
        // Verify function with undeclared sloppy numeric globals in a loop gets promote_extra_globals.
        let partial = realm
            .eval(
                r#"
                function partialLike(n) {
                    var a1 = a2 = a3 = 0.0;
                    for (var k = 1; k <= n; k++) {
                        a1 += k;
                        a2 += 1.0 / k;
                        a3 = a3 + k;
                    }
                    return a1 + a2 + a3;
                }
                partialLike
                "#,
            )
            .expect("partialLike");
        let p_fn = partial.as_function().expect("fn");
        let p_tpl = p_fn
            .bytecode
            .as_deref()
            .expect("bc")
            .frame_template()
            .expect("tpl");
        assert!(
            p_tpl.has_flag(TPL_PROMOTE_EXTRA_GLOBALS),
            "partialLike must admit promote_extra_globals"
        );

        // Verify extra_slots ACTUALLY activates for both top-level sloppy loop
        // (bitops-bitwise-and pattern) and function-scoped sloppy loop (math-partial-sums pattern).
        TEST_MAX_PROMOTED_EXTRA_SLOTS.with(|c| c.set(0));
        assert_eq!(
            eval(
                r#"
                bitwiseVal = 4294967296;
                for (var i = 0; i < 200; i++) {
                    bitwiseVal = bitwiseVal & i;
                }
                bitwiseVal;
                "#
            ),
            Value::number(0.0)
        );
        assert_eq!(
            TEST_MAX_PROMOTED_EXTRA_SLOTS.with(Cell::get),
            1,
            "top-level undeclared sloppy loop must promote bitwiseVal into extra_slots"
        );

        TEST_MAX_PROMOTED_EXTRA_SLOTS.with(|c| c.set(0));
        assert_eq!(
            eval(
                r#"
                function partial11(n) {
                    var a1 = a2 = a3 = a4 = a5 = a6 = a7 = a8 = a9 = 0.0;
                    var k2 = k3 = sk = ck = 0.0;
                    for (var k = 1; k <= n; k++) {
                        k2 = k * k;
                        k3 = k2 * k;
                        sk = Math.sin(k);
                        ck = Math.cos(k);
                        a1 += 1; a2 += 1; a3 += 1; a4 += 1; a5 += 1;
                        a6 += 1; a7 += 1; a8 += 1; a9 += 1;
                    }
                    return a2 + a3 + a4 + a5 + a6 + a7 + a8 + a9 + (k3 > 0 ? 1 : 0) + (sk + ck >= -2 ? 1 : 0);
                }
                partial11(100);
                "#
            ),
            Value::number(802.0)
        );
        assert_eq!(
            TEST_MAX_PROMOTED_EXTRA_SLOTS.with(Cell::get),
            11,
            "function-scoped undeclared sloppy loop must promote all 11 globals into extra_slots"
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

        // 11. Function-scoped PROMOTE_EXTRA_GLOBALS (undeclared sloppy numeric globals in loop),
        //     including non-number mid-loop store, globalThis observation, and repeat calls.
        assert_eq!(
            eval(
                r#"
                function sloppyPartial(n) {
                    var a1 = a2 = a3 = 0;
                    for (var k = 1; k <= n; k++) {
                        a1 += k;
                        a2 += k * 2;
                        a3 = a3 + Math.abs(-k);
                        if (k === 5) {
                            a3 = a3 + globalThis.a2;
                        }
                    }
                    return a1 + a2 + a3;
                }
                var r1 = sloppyPartial(10);
                var r2 = sloppyPartial(10);
                var seen = globalThis.a2 + globalThis.a3;
                r1 + r2 + seen;
                "#
            ),
            // a1=55, a2=110, a3=55 + (2*(1+2+3+4+5)=30) = 85 -> r1=r2=250, seen=110+85=195
            Value::number((250 + 250 + 195) as f64)
        );

        // 12. Function-scoped PROMOTE_EXTRA_GLOBALS non-number store fallback mid-loop.
        assert_eq!(
            eval(
                r#"
                function sloppyMixed(n) {
                    var dummy = acc = 0;
                    for (var k = 1; k <= n; k++) {
                        if (k === 4) {
                            acc = "x";
                        } else if (typeof acc === "number") {
                            acc += k;
                        } else {
                            acc += k;
                        }
                    }
                    return acc;
                }
                sloppyMixed(6);
                "#
            ),
            Value::string("x56".into())
        );

        // 13. Adaptive RO_UPVALUE_DEMOTE_LIMIT saturation on repeated non-isolated callees.
        {
            let runtime = Runtime::new();
            let realm = runtime.create_realm();
            let fval = realm
                .eval(
                    r#"
                    var sharedRo = 3;
                    var sink = 0;
                    function nonIsolated(x) { sink += x; return sink; }
                    function loopWithCall(n) {
                        var out = 0;
                        for (var i = 0; i < n; i++) {
                            out += sharedRo + nonIsolated(1);
                        }
                        return out;
                    }
                    for (var r = 0; r < 8; r++) {
                        loopWithCall(2);
                    }
                    loopWithCall;
                    "#,
                )
                .expect("adaptive ro saturation");
            let f = fval.as_function().expect("function");
            let tpl = f
                .bytecode
                .as_deref()
                .expect("bc")
                .frame_template()
                .expect("tpl");
            assert!(
                !tpl.ro_upvalue_promotion_enabled(),
                "repeated non-isolated misses must saturate RO_UPVALUE_DEMOTE_LIMIT"
            );
        }

        // 14. Promoted BinaryGlobal arithmetic (+, -, *, /, %, **, &, |, ^, shifts,
        //     comparisons) across both promoted mirror slots and promoted extra slots
        //     (in-place and non-in-place).
        assert_eq!(
            eval(
                r#"
                var m1 = 100;
                var m2 = 4;
                var mOut = 0;
                for (var i = 1; i <= 5; i++) {
                    m1 += i;
                    m1 -= 1;
                    m1 *= 2;
                    m1 /= 2;
                    mOut += (m1 / m2) + (m1 - m2) + (m1 * 2) + (m1 % 7) + (m1 & 15) + (m1 | 3) + (m1 ^ 5);
                }
                function extraArith(n) {
                    var local = 3;
                    e1 = 64;
                    e2 = 8;
                    e3 = 0;
                    for (var k = 1; k <= n; k++) {
                        e1 += k;
                        e1 -= 1;
                        e1 *= 4;
                        e1 /= 4;
                        e1 = e1 % 97;
                        var q = e1 / e2;
                        var p = (e1 ** 2) + (e1 << 1) + (e1 >> 1) + (e1 >>> 1);
                        var cmp = (e1 < 100) ? 1 : 0;
                        e3 += q + (local + e2) + (e1 & 7) + (e1 | 1) + (e1 ^ 2) + p + cmp;
                    }
                    return e3 + globalThis.e1;
                }
                var rExtra = extraArith(5);
                // Verify exact reference computation in pure locals:
                function refCheck() {
                    let rm1 = 100, rm2 = 4, rmOut = 0;
                    for (let i = 1; i <= 5; i++) {
                        rm1 += i; rm1 -= 1; rm1 *= 2; rm1 /= 2;
                        rmOut += (rm1 / rm2) + (rm1 - rm2) + (rm1 * 2) + (rm1 % 7) + (rm1 & 15) + (rm1 | 3) + (rm1 ^ 5);
                    }
                    let re1 = 64, re2 = 8, re3 = 0, local = 3;
                    for (let k = 1; k <= 5; k++) {
                        re1 += k; re1 -= 1; re1 *= 4; re1 /= 4;
                        re1 = re1 % 97;
                        let q = re1 / re2;
                        let p = (re1 ** 2) + (re1 << 1) + (re1 >> 1) + (re1 >>> 1);
                        let cmp = (re1 < 100) ? 1 : 0;
                        re3 += q + (local + re2) + (re1 & 7) + (re1 | 1) + (re1 ^ 2) + p + cmp;
                    }
                    return rmOut === mOut && (re3 + re1) === rExtra;
                }
                refCheck();
                "#
            ),
            Value::boolean(true)
        );

        // 15. Loop-span RO upvalue promotion survives pre-loop and post-loop misses
        //     without saturating `RO_UPVALUE_DEMOTE_LIMIT`.
        {
            let runtime = Runtime::new();
            let realm = runtime.create_realm();
            let fval = realm
                .eval(
                    r#"
                    function helper(x, y) { return (x + y) | 0; }
                    function work(arr) {
                        arr[arr.length + 5] = 1;
                        var scratch = Array(8);
                        var acc = 0;
                        for (var i = 0; i < 16; i++) {
                            scratch[i & 7] = helper(i, 3);
                            acc = helper(acc, scratch[i & 7]);
                        }
                        return Array(acc, scratch[0]);
                    }
                    var sum = 0;
                    for (var r = 0; r < 8; r++) {
                        sum += work([1, 2])[0];
                    }
                    if (sum !== 8 * 168) throw new Error("bad sum: " + sum);
                    work;
                    "#,
                )
                .expect("loop-span ro promotion");
            let f = fval.as_function().expect("function");
            let tpl = f
                .bytecode
                .as_deref()
                .expect("bc")
                .frame_template()
                .expect("tpl");
            assert!(
                tpl.ro_upvalue_promotion_enabled(),
                "pre-loop and post-loop misses must not saturate RO_UPVALUE_DEMOTE_LIMIT"
            );

            // Companion check: a function that repeatedly hits a pre-loop miss
            // and returns early without completing a promoted loop must saturate
            // `RO_UPVALUE_DEMOTE_LIMIT` and stop promoting.
            let thrash_val = realm
                .eval(
                    r#"
                    var side = 0;
                    function nonIso() { side = side + 1; return side; }
                    function roVal(x) { return x; }
                    function earlyThrash(flag) {
                        var v = nonIso();
                        if (flag) return v;
                        var acc = 0;
                        for (var i = 0; i < 8; i++) {
                            acc += roVal(i);
                        }
                        return acc + v;
                    }
                    for (var k = 0; k < 12; k++) {
                        earlyThrash(true);
                    }
                    earlyThrash;
                    "#,
                )
                .expect("early-exit pre-loop thrash");
            let thrash_fn = thrash_val.as_function().expect("function");
            let thrash_tpl = thrash_fn
                .bytecode
                .as_deref()
                .expect("bc")
                .frame_template()
                .expect("tpl");
            assert!(
                !thrash_tpl.ro_upvalue_promotion_enabled(),
                "repeated pre-loop misses without loop completion must saturate RO_UPVALUE_DEMOTE_LIMIT"
            );
        }
    }

    #[test]
    fn promoted_top_level_lexical_and_isolated_method_or_ro_closure_preserve_spec_semantics() {
        // 1. Top-level `let` / `const` / `class` hot loops flush back to realm lexical
        //    bindings, observe closures capturing top-level `let`, and preserve `const`
        //    immutability and TDZ.
        assert_eq!(
            eval(
                r#"
                class Counter {
                    constructor(v) { this.v = v; }
                    inc(x) { this.v += x; return this.v; }
                }
                const step = 2;
                let c = new Counter(0);
                let makeAdder = (k) => (x) => x + k;
                let add5 = makeAdder(5);
                let total = 0;
                for (let i = 0; i < 200; i++) {
                    total += c.inc(step) + add5(i);
                }
                let readTotal = () => total;
                for (let i = 0; i < 10; i++) {
                    total += 1;
                    if (readTotal() !== total) throw new Error("stale closure read");
                }
                total === (200 * 201 + 200 * 5 + 200 * 199 / 2 + 10);
                "#
            ),
            Value::boolean(true)
        );

        // 2. Top-level `const` assignment inside a promoted hot loop must still throw TypeError.
        {
            let runtime = Runtime::new();
            let realm = runtime.create_realm();
            let err = realm.eval(
                r#"
                const c = 1;
                let sum = 0;
                for (let i = 0; i < 5; i++) {
                    sum += c;
                    if (i === 3) { c = 2; }
                }
                sum;
                "#,
            );
            assert!(
                err.is_err(),
                "assigning to promoted top-level const must throw"
            );
        }

        // 3. Uninitialized top-level `let` (TDZ) must not be promoted before initialization.
        {
            let runtime = Runtime::new();
            let realm = runtime.create_realm();
            let err = realm.eval(
                r#"
                let sum = 0;
                for (let i = 0; i < 5; i++) {
                    sum += i;
                    if (i === 2) { sum += lateLet; }
                }
                let lateLet = 10;
                sum;
                "#,
            );
            assert!(
                err.is_err(),
                "reading TDZ top-level let in loop must throw ReferenceError"
            );
        }

        // 4. Calling an isolated method with `globalThis` as receiver must still
        //    demote via `GLOBAL_PROMOTED` and observe/mutate promoted top-level `var`.
        assert_eq!(
            eval(
                r#"
                var v = 0;
                class Box {
                    inc(x) { this.v += x; return this.v; }
                }
                var b = new Box();
                b.v = 0;
                var incFn = b.inc;
                var acc = 0;
                for (var i = 0; i < 10; i++) {
                    v += 1;
                    if (i === 5) {
                        globalThis.incGlobal = incFn;
                        acc += globalThis.incGlobal(100);
                    }
                }
                v === 110 && acc === 106;
                "#
            ),
            Value::boolean(true)
        );

        // 5. Reassigning a promoted top-level `var` function mid-loop must be observed
        //    by `CallGlobal` on the very next iteration.
        assert_eq!(
            eval(
                r#"
                var f = (x) => x + 1;
                var g = (x) => x + 10;
                var acc = 0;
                for (var i = 0; i < 10; i++) {
                    if (i === 5) { f = g; }
                    acc += f(i);
                }
                acc === (1+2+3+4+5 + 15+16+17+18+19);
                "#
            ),
            Value::boolean(true)
        );

        // 6. Declaring a class inside a loop must still create distinct per-iteration
        //    inner class bindings and release inner binding_scope after the loop exits.
        assert_eq!(
            eval(
                r#"
                let ctors = [];
                for (let i = 0; i < 3; i++) {
                    class C {
                        static id() { return C; }
                        val() { return i; }
                    }
                    ctors.push(C);
                }
                let ok = ctors[0] !== ctors[1] && ctors[1] !== ctors[2]
                    && ctors[0].id() === ctors[0]
                    && ctors[1].id() === ctors[1]
                    && new ctors[0]().val() === 0
                    && new ctors[2]().val() === 2;
                let s = 0;
                for (let j = 0; j < 20; j++) { s += j; }
                ok && s === 190;
                "#
            ),
            Value::boolean(true)
        );
    }
}
