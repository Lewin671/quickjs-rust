//! Callback-free inline register, numeric, and global/cell fast paths for
//! `Vm::dispatch`.
//!
//! Hot Tier A helpers take `regs: &mut [Value]` and `active: &mut ActiveFrameCache`
//! directly (never packaged into a stack-escaped `&mut` struct) so `regs`,
//! `code`, and `pc` remain register-resident across `'dispatch`. Immutable
//! frame metadata lives in [`FrameMeta`] and is passed by shared reference
//! only to out-of-line Tier B helpers.

use super::frame_access::{ALL_LOCALS_FAST_ASSIGN, ALL_LOCALS_FAST_READ, all_locals_mask};
pub(super) use super::frame_meta::FrameMeta;
use super::unchecked::{
    ActiveAccess, ActiveRef, FrameRef, NonTermInst, OpInst, RegWindow, StoreOrAssignInst,
};
use super::*;
use crate::bytecode::frame_bank::{
    CLEAN_GLOBAL_SCRIPT, CLEAN_SIMPLE, CLEAN_SIMPLE_INIT_MASK_BITS, DIRECT_EVAL_WITH_STACK,
    DIRECT_MUTABLE_UPVALUES, FAST_CAPTURED_CELLS, FAST_RECEIVED_INDEX_BITS, HAS_GLOBAL_ROOT,
    HAS_INLINE_CELLS, HAS_MODULE_IMPORTS, HAS_REALM_LEXICALS, READONLY_UPVALUES, clear_slot,
    copy_reg_slot_fast, store_into_undefined_slot, store_number_slot, store_slot,
};
use crate::bytecode::global_binding_cache::GlobalBindingCache;
use crate::bytecode::reg_code::{
    FLAG_DST_ASSIGN_LOCAL, FLAG_LOCAL_OP_STATIC, FLAG_SRC_LOCAL, FLAG_STORE_CONST_ASSIGN,
    FLAG_UNARY_OP_MASK, FLAG_UNARY_SRC_LOCAL, FLAG_UPDATE_OP_MASK, FLAG_UPDATE_POSTFIX,
    FLAG_UPDATE_STATIC, decode_unary_op,
};

#[inline(always)]
fn init_authoritative_local_under_128(
    regs: &mut [Value],
    active_mut: &mut ActiveFrameCache,
    meta: FrameMeta<'_>,
    slot: usize,
    bit: u128,
    value: Value,
) {
    debug_assert!(slot < 128);
    debug_assert!(
        slot < CLEAN_SIMPLE_INIT_MASK_BITS || (meta.header_flags() & CLEAN_SIMPLE) == 0,
        "CLEAN_SIMPLE frame must not dynamically initialize slot >= CLEAN_SIMPLE_INIT_MASK_BITS"
    );
    debug_assert!((active_mut.authoritative_slots & bit) != 0);
    debug_assert!((active_mut.local_init_mask & bit) == 0);
    debug_assert!(regs[slot].is_undefined());
    store_into_undefined_slot(&mut regs[slot], value);
    active_mut.local_init_mask |= bit;
    if !meta.direct_eval_with_stack() {
        let fast_read = active_mut.fast_read_locals | bit;
        let fast_assign = active_mut.fast_assign_locals | (active_mut.fast_store_locals & bit);
        active_mut.fast_read_locals = fast_read;
        active_mut.fast_assign_locals = fast_assign;
        let all_mask = all_locals_mask(meta.bytecode().locals.len());
        if all_mask != 0 && (fast_read & all_mask) == all_mask {
            active_mut.fast_local_flags = if (fast_assign & all_mask) == all_mask {
                ALL_LOCALS_FAST_READ | ALL_LOCALS_FAST_ASSIGN
            } else {
                ALL_LOCALS_FAST_READ
            };
        }
    }
    #[cfg(debug_assertions)]
    {
        let mut expected = *active_mut;
        expected.recompute_fast_local_masks(
            meta.bytecode().mutable_mask(),
            meta.bytecode().locals.len(),
            meta.direct_eval_with_stack(),
        );
        if (meta.header_flags() & crate::bytecode::frame_bank::PROMOTED_RO_UPVALUES) != 0
            && let Some(tpl) = meta.bytecode().frame_template()
        {
            expected.fast_read_locals |= active_mut.fast_read_locals & tpl.received_upvalue_mask;
            expected.fast_local_flags = super::frame_access::compute_fast_local_flags(
                tpl.all_locals_mask,
                expected.fast_read_locals,
                expected.fast_assign_locals,
            );
        }
        debug_assert_eq!(active_mut.fast_store_locals, expected.fast_store_locals);
        debug_assert_eq!(active_mut.fast_read_locals, expected.fast_read_locals);
        debug_assert_eq!(active_mut.fast_assign_locals, expected.fast_assign_locals);
        debug_assert_eq!(active_mut.fast_local_flags, expected.fast_local_flags);
    }
}

#[inline(always)]
fn set_local_under_128(
    regs: &mut [Value],
    active: &mut ActiveAccess<'_>,
    meta: FrameMeta<'_>,
    slot: usize,
    value: Value,
) -> bool {
    debug_assert!(slot < 128);
    let bit = 1_u128 << slot;
    if (active.get().local_init_mask & bit) == 0 {
        let Some(active_mut) = active.get_mut() else {
            return false;
        };
        init_authoritative_local_under_128(regs, active_mut, meta, slot, bit, value);
    } else {
        store_slot(&mut regs[slot], value);
    }
    true
}

#[path = "inline_data_binary.rs"]
mod binary;

pub(super) use binary::{
    finish_num_bin_hot, finish_num_cmp_hot, try_binary_const_miss, try_binary_miss,
    try_compare_const_jump_false_general, try_compare_jump_false_general, try_strict_eq_fast,
};

#[path = "inline_data_global.rs"]
mod global;

pub(super) use global::{try_elide_binding_boundary, try_fast_global_op};

#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
pub(super) fn try_private_load<'s, 'c, const SLOW: bool>(
    regs: &mut RegWindow<'s, '_>,
    frame: FrameRef<'s, 'c>,
    active: &ActiveFrameCache,
    inst: OpInst<'s, 'c, { RegOp::LoadLocal as u8 }>,
) -> bool {
    let dst = inst.reg_a();
    let slot = inst.reg_b();
    let flags = inst.flags();
    let fast_ok = if !SLOW && (flags & FLAG_LOCAL_OP_STATIC) != 0 {
        debug_assert!(active.debug_fast_read_slot(slot.idx()));
        true
    } else {
        cold_if_fast::<SLOW>();
        (active.fast_local_flags & ALL_LOCALS_FAST_READ) != 0
    };
    if fast_ok {
        regs.copy_slot(dst, slot);
        crate::diagnostics::count!(authoritative_load_local_hits);
        return true;
    }
    try_load_local_miss(regs.reborrow(), frame, inst.as_non_term())
}

#[inline(never)]
fn try_load_local_miss<'s, 'c>(
    mut regs: RegWindow<'s, '_>,
    frame: FrameRef<'s, 'c>,
    inst: NonTermInst<'s, 'c>,
) -> bool {
    let tables = frame.tables();
    let regs_slice = regs.as_slice_mut(&tables);
    let active = frame.active_ref().get();
    let raw = inst.raw();
    let slot = raw.b as usize;
    if active.fast_read_slot_hot(slot) {
        copy_reg_slot_fast(regs_slice, raw.a as usize, slot);
        crate::diagnostics::count!(authoritative_load_local_hits);
        return true;
    }
    if slot < 128 {
        return try_captured_cell_load(regs_slice, active, frame.meta(), raw.a, slot);
    }
    false
}

#[path = "inline_data_captured.rs"]
mod captured;

pub(super) use captured::try_load_local_or_undefined;
use captured::{
    can_write_lexical_cell_raw, read_captured_number_cold, try_assign_lexical_cell_value,
    try_captured_cell_assign_slow, try_captured_cell_load_cold, try_load_realm_lexical,
    try_store_const_captured_cell, try_store_const_inline_cell, try_store_const_local_global_cache,
    try_store_inline_cell_reg, try_store_inline_cell_value, try_store_local_global_cache,
    warm_captured_cell_core, warm_captured_cell_core_inline,
};

#[inline(always)]
fn warm_captured_cell<'r, const INLINE_CORE: bool>(
    active: &ActiveFrameCache,
    meta: FrameMeta<'r>,
    slot: usize,
    check_indexed_fallback: bool,
) -> Option<&'r BindingCell> {
    let flags = meta.header_flags();
    if (flags & FAST_CAPTURED_CELLS) != 0 && slot < FAST_RECEIVED_INDEX_BITS {
        let idx = meta.bytecode().fast_received_index[slot];
        if idx != u8::MAX
            && let Some(owner) = meta.callee_fn()
        {
            return owner.upvalues.get(idx as usize);
        }
    }
    if INLINE_CORE {
        warm_captured_cell_core_inline::<false>(active, meta, slot, flags, check_indexed_fallback)
    } else {
        warm_captured_cell_core(active, meta, slot, flags, check_indexed_fallback)
    }
}

/// Shared Tier-B helper for borrowing a captured local's value without cloning
/// or bouncing through `handle_segment_miss`.
///
/// Reuses `warm_captured_cell` (the exact predicate `try_captured_cell_load`
/// uses). `f` must be callback-free and must not overwrite registers that could
/// run `drop_value_cold` while the `BindingCell` borrow is held.
#[inline(always)]
pub(super) fn with_captured_local_ref<R>(
    active: &ActiveFrameCache,
    meta: FrameMeta<'_>,
    slot: usize,
    f: impl FnOnce(&Value) -> Option<R>,
) -> Option<R> {
    let cell = warm_captured_cell::<false>(active, meta, slot, true)?;
    cell.with_value(f).flatten()
}

#[inline(always)]
fn has_realm_slot_bit(mask: u128, slot: usize) -> bool {
    if slot < 64 {
        ((mask as u64) & (1_u64 << slot)) != 0
    } else if slot < 128 {
        (((mask >> 64) as u64) & (1_u64 << (slot - 64))) != 0
    } else {
        false
    }
}

#[inline(always)]
fn realm_binding_cell_fast<'r>(
    active: &ActiveFrameCache,
    meta: FrameMeta<'r>,
    slot: usize,
    flags: u32,
) -> Option<&'r BindingCell> {
    if (flags & CLEAN_GLOBAL_SCRIPT) != 0
        && has_realm_slot_bit(active.realm_binding_slots, slot)
        && !active.has_binding_scope()
        && meta.realm().binding_cells().generation() == active.realm_binding_generation
    {
        return meta
            .cold_local_upvalues()?
            .get(slot)
            .and_then(Option::as_ref);
    }
    None
}

#[inline(never)]
fn try_captured_cell_load(
    regs: &mut [Value],
    active: &ActiveFrameCache,
    meta: FrameMeta<'_>,
    dst: u16,
    slot: usize,
) -> bool {
    let flags = meta.header_flags();
    if (flags & FAST_CAPTURED_CELLS) != 0 && slot < FAST_RECEIVED_INDEX_BITS {
        debug_assert!(
            !active.has_binding_scope()
                && !meta.bytecode().contains_direct_eval()
                && meta.scope_cursor_is_none()
                && (flags & (HAS_GLOBAL_ROOT | DIRECT_EVAL_WITH_STACK)) == 0
                && (flags & (READONLY_UPVALUES | DIRECT_MUTABLE_UPVALUES)) != 0,
            "FAST_CAPTURED_CELLS captured-cell load invariant violated"
        );
        let idx = meta.bytecode().fast_received_index[slot];
        if idx != u8::MAX
            && let Some(owner) = meta.callee_fn()
            && let Some(cell) = owner.upvalues.get(idx as usize)
            && let Some(dst_slot) = regs.get_mut(dst as usize)
        {
            if cell.copy_value_into(dst_slot) {
                #[cfg(feature = "perf-counters")]
                if (meta.indexed_cell_slots() & (1_u128 << slot)) != 0 {
                    crate::diagnostics::count!(indexed_cell_reads);
                }
                return true;
            }
            return false;
        }
    }
    try_captured_cell_load_slow(regs, active, meta, dst, slot)
}

#[cold]
#[inline(never)]
fn try_captured_cell_load_slow(
    regs: &mut [Value],
    active: &ActiveFrameCache,
    meta: FrameMeta<'_>,
    dst: u16,
    slot: usize,
) -> bool {
    let flags = meta.header_flags();
    if (flags & HAS_INLINE_CELLS) != 0
        && slot < 64
        && let Some(cell) = meta.local_upvalue_cell(slot)
        && let Some(dst_slot) = regs.get_mut(dst as usize)
    {
        return cell.copy_value_into(dst_slot);
    }
    if (flags & HAS_GLOBAL_ROOT) != 0
        && let Some(cell) = realm_binding_cell_fast(active, meta, slot, flags)
        && cell.copy_value_into(&mut regs[dst as usize])
    {
        return true;
    }
    if slot >= 64 && (((active.fast_read_locals >> 64) as u64) & (1_u64 << (slot - 64))) != 0 {
        copy_reg_slot_fast(regs, dst as usize, slot);
        crate::diagnostics::count!(authoritative_load_local_hits);
        return true;
    }
    if (flags & HAS_GLOBAL_ROOT) != 0 {
        if meta.fast_global_guards(active)
            && let Some(Some(cache)) = meta.bytecode().reg_code.local_global_caches.get(slot)
            && cache.try_load_into(meta.realm(), &mut regs[dst as usize])
        {
            return true;
        }
        if (flags & HAS_REALM_LEXICALS) != 0
            && let Some(hit) = try_load_realm_lexical(regs, active, meta, dst, slot, flags)
        {
            return hit;
        }
    } else if let Some(cell) = warm_captured_cell_core(active, meta, slot, flags, true) {
        if cell.copy_value_into(&mut regs[dst as usize]) {
            #[cfg(feature = "perf-counters")]
            if (meta.indexed_cell_slots() & (1_u128 << slot)) != 0 {
                crate::diagnostics::count!(indexed_cell_reads);
            }
            return true;
        }
        return false;
    }
    try_captured_cell_load_cold(regs, active, meta, dst, slot, flags)
}

#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
pub(super) fn try_private_store<'s, 'c, const SLOW: bool>(
    regs: &mut RegWindow<'s, '_>,
    frame: FrameRef<'s, 'c>,
    active_ref: ActiveRef<'s, 'c>,
    inst: StoreOrAssignInst<'s, 'c>,
) -> bool {
    let slot = inst.reg_a();
    let src = inst.reg_b();
    let assign = inst.assign();
    let flags = inst.flags();
    let src_is_local = (flags & FLAG_SRC_LOCAL) != 0;
    let fast_ok = if !SLOW && (flags & FLAG_LOCAL_OP_STATIC) != 0 {
        #[cfg(debug_assertions)]
        debug_assert!(
            (if assign {
                active_ref.get().debug_fast_assign_slot(slot.idx())
            } else {
                active_ref.get().debug_fast_read_slot(slot.idx())
            }) && (!src_is_local || active_ref.get().debug_fast_read_slot(src.idx()))
        );
        true
    } else {
        cold_if_fast::<SLOW>();
        (active_ref.get().fast_local_flags & ALL_LOCALS_FAST_ASSIGN) != 0
    };
    if fast_ok {
        if src_is_local {
            regs.copy_slot(slot, src);
        } else {
            regs.move_slot(slot, src);
        }
        if assign {
            crate::diagnostics::count!(authoritative_assign_local_hits);
        } else {
            crate::diagnostics::count!(authoritative_store_local_hits);
        }
        return true;
    }
    try_private_store_miss(regs.reborrow(), frame, inst.as_non_term())
}

#[inline(never)]
fn try_private_store_miss<'s, 'c>(
    mut regs: RegWindow<'s, '_>,
    frame: FrameRef<'s, 'c>,
    inst: NonTermInst<'s, 'c>,
) -> bool {
    let tables = frame.tables();
    let regs_slice = regs.as_slice_mut(&tables);
    let active = frame.active_ref().get();
    let raw = inst.raw();
    let slot = raw.a as usize;
    let src = raw.b;
    let assign = raw.op == RegOp::AssignLocal;
    let src_is_local = (raw.flags & FLAG_SRC_LOCAL) != 0;
    if active.fast_assign_slot_hot(slot)
        && (!src_is_local || active.fast_read_slot_hot(src as usize))
    {
        if src_is_local {
            copy_reg_slot_fast(regs_slice, slot, src as usize);
        } else {
            let value = std::mem::replace(&mut regs_slice[src as usize], Value::undefined());
            store_slot(&mut regs_slice[slot], value);
        }
        if assign {
            crate::diagnostics::count!(authoritative_assign_local_hits);
        } else {
            crate::diagnostics::count!(authoritative_store_local_hits);
        }
        return true;
    }
    let meta = frame.meta();
    if src_is_local {
        return try_private_store_local_src(
            regs_slice,
            frame.active_access(),
            meta,
            slot,
            src,
            assign,
        );
    }
    if assign {
        if slot < 128 {
            return try_captured_cell_assign(regs_slice, active, meta, slot, src);
        }
        return false;
    }
    if slot >= 128 {
        return false;
    }
    try_store_local_slow(regs_slice, frame.active_access(), meta, slot, src)
}

#[inline(never)]
fn try_private_store_local_src(
    regs: &mut [Value],
    mut active: ActiveAccess<'_>,
    meta: FrameMeta<'_>,
    slot: usize,
    src: u16,
    assign: bool,
) -> bool {
    let src_idx = src as usize;
    let act = active.get();
    if act.fast_read_slot_hot(src_idx) && act.fast_assign_slot_hot(slot) {
        copy_reg_slot_fast(regs, slot, src_idx);
        if assign {
            crate::diagnostics::count!(authoritative_assign_local_hits);
        } else {
            crate::diagnostics::count!(authoritative_store_local_hits);
        }
        return true;
    }
    if slot >= 128 || src_idx >= 128 || (act.fast_read_locals & (1_u128 << src_idx)) == 0 {
        return false;
    }
    let bit = 1_u128 << slot;
    if assign {
        if (act.fast_assign_locals & bit) != 0 {
            copy_reg_slot_fast(regs, slot, src_idx);
            crate::diagnostics::count!(authoritative_assign_local_hits);
            return true;
        }
        let value = crate::bytecode::vm_bindings::clone_local_value(&regs[src_idx]);
        return try_assign_captured_value(act, meta, slot, value);
    }
    let preinit_non_tdz = (meta.bytecode().binding_plan.preinit_non_tdz_mask & bit) != 0;
    if (act.fast_store_locals & bit) != 0
        || (preinit_non_tdz && (act.fast_read_locals & bit) != 0)
        || ((act.authoritative_slots & bit) != 0
            && (act.local_init_mask & bit) == 0
            && (slot < CLEAN_SIMPLE_INIT_MASK_BITS || (meta.header_flags() & CLEAN_SIMPLE) == 0))
    {
        let value = crate::bytecode::vm_bindings::clone_local_value(&regs[src_idx]);
        if set_local_under_128(regs, &mut active, meta, slot, value) {
            crate::diagnostics::count!(authoritative_store_local_hits);
            return true;
        }
    }
    if (meta.header_flags() & HAS_INLINE_CELLS) != 0 && slot < 64 {
        let value = crate::bytecode::vm_bindings::clone_local_value(&regs[src_idx]);
        return try_store_inline_cell_value(active.get(), meta, slot, value).is_ok();
    }
    false
}

#[inline(never)]
fn try_store_local_slow(
    regs: &mut [Value],
    mut active: ActiveAccess<'_>,
    meta: FrameMeta<'_>,
    slot: usize,
    src: u16,
) -> bool {
    let bit = if slot < 64 {
        u128::from(1_u64 << slot)
    } else {
        1_u128 << slot
    };
    let act = active.get();
    let uninit = (act.local_init_mask & bit) == 0;
    let preinit_non_tdz = (meta.bytecode().binding_plan.preinit_non_tdz_mask & bit) != 0;
    if (act.fast_store_locals & bit) != 0
        || (preinit_non_tdz && (act.fast_read_locals & bit) != 0)
        || (uninit
            && (act.authoritative_slots & bit) != 0
            && (slot < CLEAN_SIMPLE_INIT_MASK_BITS || (meta.header_flags() & CLEAN_SIMPLE) == 0))
    {
        if uninit {
            let Some(active_mut) = active.get_mut() else {
                return false;
            };
            let value = std::mem::replace(&mut regs[src as usize], Value::undefined());
            init_authoritative_local_under_128(regs, active_mut, meta, slot, bit, value);
        } else {
            let value = std::mem::replace(&mut regs[src as usize], Value::undefined());
            store_slot(&mut regs[slot], value);
        }
        crate::diagnostics::count!(authoritative_store_local_hits);
        return true;
    }
    if try_store_inline_cell_reg(regs, act, meta, slot, src) {
        return true;
    }
    try_store_local_global_cache(regs, act, meta, slot, src)
}

#[inline(never)]
fn try_captured_cell_assign(
    regs: &mut [Value],
    active: &ActiveFrameCache,
    meta: FrameMeta<'_>,
    slot: usize,
    src: u16,
) -> bool {
    let hf = meta.header_flags();
    if (hf & FAST_CAPTURED_CELLS) != 0 && slot < FAST_RECEIVED_INDEX_BITS {
        let idx = meta.bytecode().fast_received_index[slot];
        if idx != u8::MAX
            && let Some(owner) = meta.callee_fn()
            && let Some(cell) = owner.upvalues.get(usize::from(idx))
        {
            if has_realm_slot_bit(active.initialized_mutable_slots, slot) {
                let value = std::mem::replace(&mut regs[src as usize], Value::undefined());
                cell.replace_initialized_mutable(value);
                return true;
            }
            if (hf & HAS_MODULE_IMPORTS) == 0 && !meta.bytecode().is_direct_eval_code() {
                let value = std::mem::replace(&mut regs[src as usize], Value::undefined());
                match cell.try_replace_initialized_lexical(value) {
                    Ok(()) => return true,
                    Err(restored) => {
                        regs[src as usize] = restored;
                        return false;
                    }
                }
            }
        }
    }
    try_captured_cell_assign_slow(regs, active, meta, slot, src, hf)
}

#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
pub(super) fn try_store_const_local<'s, 'c, const SLOW: bool>(
    regs: &mut RegWindow<'s, '_>,
    frame: FrameRef<'s, 'c>,
    active_ref: ActiveRef<'s, 'c>,
    inst: OpInst<'s, 'c, { RegOp::StoreConstLocal as u8 }>,
) -> bool {
    let slot = inst.reg_a();
    let const_idx = inst.const_imm();
    let flags = inst.flags();
    let assign = (flags & FLAG_STORE_CONST_ASSIGN) != 0;
    debug_assert!(slot.idx() < 128);
    let fast_ok = if !SLOW && (flags & FLAG_LOCAL_OP_STATIC) != 0 {
        #[cfg(debug_assertions)]
        debug_assert!(if assign {
            active_ref.get().debug_fast_assign_slot(slot.idx())
        } else {
            active_ref.get().debug_fast_read_slot(slot.idx())
        });
        true
    } else {
        cold_if_fast::<SLOW>();
        (active_ref.get().fast_local_flags & ALL_LOCALS_FAST_ASSIGN) != 0
    };
    if fast_ok {
        let tables = frame.tables();
        let value = crate::bytecode::vm_bindings::clone_local_value(tables.const_at(const_idx));
        store_slot(regs.get_mut(slot), value);
        if assign {
            crate::diagnostics::count!(authoritative_assign_local_hits);
        } else {
            crate::diagnostics::count!(authoritative_store_local_hits);
        }
        return true;
    }
    try_store_const_local_miss(regs.reborrow(), frame, inst.as_non_term())
}

#[inline(never)]
fn try_store_const_local_miss<'s, 'c>(
    mut regs: RegWindow<'s, '_>,
    frame: FrameRef<'s, 'c>,
    inst: NonTermInst<'s, 'c>,
) -> bool {
    let tables = frame.tables();
    let regs_slice = regs.as_slice_mut(&tables);
    let constants = tables.constants();
    let raw = inst.raw();
    let slot = raw.a as usize;
    let const_idx = raw.imm as usize;
    let assign = (raw.flags & FLAG_STORE_CONST_ASSIGN) != 0;
    if frame.active_ref().get().fast_assign_slot_hot(slot)
        && let Some(constant) = constants.get(const_idx)
    {
        let value = crate::bytecode::vm_bindings::clone_local_value(constant);
        store_slot(&mut regs_slice[slot], value);
        if assign {
            crate::diagnostics::count!(authoritative_assign_local_hits);
        } else {
            crate::diagnostics::count!(authoritative_store_local_hits);
        }
        return true;
    }
    try_store_const_local_slow(
        regs_slice,
        frame.active_access(),
        frame.meta(),
        constants,
        slot,
        const_idx,
        assign,
    )
}

#[inline(never)]
fn try_store_const_local_slow(
    regs: &mut [Value],
    mut active: ActiveAccess<'_>,
    meta: FrameMeta<'_>,
    constants: &[Value],
    slot: usize,
    const_idx: usize,
    assign: bool,
) -> bool {
    let bit = 1_u128 << slot;
    let act = active.get();
    if assign {
        if (act.fast_assign_locals & bit) != 0
            && let Some(constant) = constants.get(const_idx)
        {
            let value = crate::bytecode::vm_bindings::clone_local_value(constant);
            store_slot(&mut regs[slot], value);
            crate::diagnostics::count!(authoritative_assign_local_hits);
            return true;
        }
        return try_store_const_captured_cell(act, meta, constants, slot, const_idx);
    }
    let preinit_non_tdz = (meta.bytecode().binding_plan.preinit_non_tdz_mask & bit) != 0;
    if ((act.fast_store_locals & bit) != 0
        || (preinit_non_tdz && (act.fast_read_locals & bit) != 0)
        || ((act.authoritative_slots & bit) != 0
            && (act.local_init_mask & bit) == 0
            && (slot < CLEAN_SIMPLE_INIT_MASK_BITS || (meta.header_flags() & CLEAN_SIMPLE) == 0)))
        && let Some(constant) = constants.get(const_idx)
    {
        let value = crate::bytecode::vm_bindings::clone_local_value(constant);
        if set_local_under_128(regs, &mut active, meta, slot, value) {
            crate::diagnostics::count!(authoritative_store_local_hits);
            return true;
        }
        return false;
    }
    if try_store_const_inline_cell(act, meta, constants, slot, const_idx) {
        return true;
    }
    try_store_const_local_global_cache(act, meta, constants, slot, const_idx)
}

#[inline(always)]
fn read_captured_number_inline(
    active: &ActiveFrameCache,
    meta: FrameMeta<'_>,
    slot: usize,
) -> Option<f64> {
    let flags = meta.header_flags();
    if (flags & HAS_GLOBAL_ROOT) != 0 {
        if let Some(cell) = realm_binding_cell_fast(active, meta, slot, flags)
            && let Some(number) = cell.number_if_active_object_route()
        {
            return Some(number);
        }
        if meta.fast_global_guards(active)
            && let Some(Some(cache)) = meta.bytecode().reg_code.local_global_caches.get(slot)
            && let Some(number) = cache.try_load_number(meta.realm())
        {
            return Some(number);
        }
    } else if let Some(cell) = warm_captured_cell::<true>(active, meta, slot, false) {
        return cell.number_if_active_object_route();
    }
    read_captured_number_cold(active, meta, slot, flags)
}

#[inline(never)]
pub(super) fn try_assign_captured_value(
    active: &ActiveFrameCache,
    meta: FrameMeta<'_>,
    slot: usize,
    value: Value,
) -> bool {
    if meta.has_global_binding_root()
        && meta.fast_global_guards(active)
        && let Some(Some(cache)) = meta.bytecode().reg_code.local_global_caches.get(slot)
    {
        return cache.try_store_in_realm(meta.realm(), value).is_ok();
    }
    if slot < 128
        && !meta.direct_eval_with_stack()
        && !active.has_binding_scope()
        && meta.scope_cursor_is_none()
    {
        let bit = 1_u128 << slot;
        if (active.initialized_mutable_slots & bit) != 0 {
            if let Some(cell) = meta.local_upvalue_cell(slot) {
                cell.replace_initialized_mutable(value);
                return true;
            }
        } else {
            return try_assign_lexical_cell_value(meta, slot, value);
        }
    }
    false
}

#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
pub(super) fn try_update_local_number<'s, const SLOW: bool>(
    regs: &mut RegWindow<'s, '_>,
    active: &ActiveFrameCache,
    inst: OpInst<'s, '_, { RegOp::UpdateLocal as u8 }>,
) -> bool {
    let slot = inst.reg_a();
    let flags = inst.flags();
    let fast_ok = if !SLOW && (flags & FLAG_UPDATE_STATIC) != 0 {
        debug_assert_eq!(active.active_reference_count, 0);
        debug_assert!(active.debug_fast_assign_slot(slot.idx()));
        true
    } else {
        cold_if_fast::<SLOW>();
        active.active_reference_count == 0 && active.fast_assign_slot_hot(slot.idx())
    };
    if fast_ok {
        if let Some(old) = regs.get(slot).as_number() {
            let next = if (flags & FLAG_UPDATE_OP_MASK) == 0 {
                old + 1.0
            } else {
                old - 1.0
            };
            regs.get_mut(slot).overwrite_if_number(next);
            if let Some(dst) = inst.update_local_dst() {
                let out = if (flags & FLAG_UPDATE_POSTFIX) != 0 {
                    old
                } else {
                    next
                };
                store_number_slot(regs.get_mut(dst), out);
            }
            return true;
        }
        return false;
    }
    false
}

#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
pub(super) fn try_number_unary<'s, 'c>(
    regs: &mut RegWindow<'s, '_>,
    frame: FrameRef<'s, 'c>,
    active: &ActiveFrameCache,
    inst: OpInst<'s, 'c, { RegOp::Unary as u8 }>,
) -> bool {
    let dst = inst.reg_a();
    let src = inst.reg_b();
    let flags = inst.flags();
    let src_is_local = (flags & FLAG_UNARY_SRC_LOCAL) != 0;
    let assign_dst = (flags & FLAG_DST_ASSIGN_LOCAL) != 0;
    let fast_ok = (active.fast_local_flags & ALL_LOCALS_FAST_ASSIGN) != 0
        || (!assign_dst && (active.fast_local_flags & ALL_LOCALS_FAST_READ) != 0)
        || (!src_is_local && !assign_dst);
    if fast_ok && let Some(n) = regs.get(src).as_number() {
        let out = match decode_unary_op(flags & FLAG_UNARY_OP_MASK) {
            qjs_ast::UnaryOp::BitwiseNot => {
                let i = n as i32;
                if (i as f64) == n {
                    Some((!i) as f64)
                } else {
                    None
                }
            }
            qjs_ast::UnaryOp::Minus => Some(-n),
            qjs_ast::UnaryOp::Plus => Some(n),
            _ => None,
        };
        if let Some(result) = out {
            store_number_slot(regs.get_mut(dst), result);
            if assign_dst {
                crate::diagnostics::count!(authoritative_assign_local_hits);
            }
            return true;
        }
    }
    try_number_unary_slow(regs.reborrow(), frame, inst.as_non_term())
}

#[inline(never)]
fn try_number_unary_slow<'s, 'c>(
    mut regs: RegWindow<'s, '_>,
    frame: FrameRef<'s, 'c>,
    inst: NonTermInst<'s, 'c>,
) -> bool {
    let inst = inst.narrow::<{ RegOp::Unary as u8 }>();
    let active = frame.active_ref().get();
    let dst = inst.reg_a();
    let src = inst.reg_b();
    let flags = inst.flags();
    let src_is_local = (flags & FLAG_UNARY_SRC_LOCAL) != 0;
    let assign_dst = (flags & FLAG_DST_ASSIGN_LOCAL) != 0;
    if (src_is_local && !active.fast_read_slot_hot(src.idx()))
        || (assign_dst && !active.fast_assign_slot_hot(dst.idx()))
    {
        return false;
    }
    let op = decode_unary_op(flags & FLAG_UNARY_OP_MASK);
    let ok =
        crate::bytecode::vm_props::eval_number_unary_into(&mut regs, dst, src, op, src_is_local);
    if ok && assign_dst {
        crate::diagnostics::count!(authoritative_assign_local_hits);
    }
    ok
}

/// 3-GPR wrapper around `vm_fast_native::try_fast_native_slice_call_in_regs`
/// for `Call` and `CallResolved`, removing 8-argument stack-push call sites
/// from `run_frame_dispatch` while preserving `vm_fast_native`'s ABI.
#[inline(never)]
pub(super) fn try_fast_native_call<'s, 'c>(
    mut regs: RegWindow<'s, '_>,
    frame: FrameRef<'s, 'c>,
    inst: NonTermInst<'s, 'c>,
) -> bool {
    let raw = inst.raw();
    let argc = raw.imm as usize;
    let discard = (raw.flags & 0x40) != 0;
    let eff_dst = if discard { NO_REG } else { raw.a };
    let tables = frame.tables();
    let (this_reg, callee_reg, arg_start) = if raw.op == RegOp::CallResolved {
        (Some(raw.b), raw.b + 1, raw.b + 2)
    } else {
        (None, raw.b, raw.b + 1)
    };
    crate::bytecode::vm_fast_native::try_fast_native_slice_call_in_regs(
        regs.as_slice_mut(&tables),
        frame.realm(),
        eff_dst,
        this_reg,
        callee_reg,
        arg_start,
        argc,
    )
}

#[cold]
#[inline(never)]
fn try_fast_clear_local_high(
    regs: &mut [Value],
    active_mut: &mut ActiveFrameCache,
    header_flags: u32,
    slot: usize,
) -> bool {
    if slot < 128 && (header_flags & CLEAN_SIMPLE) == 0 {
        let bit = 1_u128 << slot;
        if (active_mut.authoritative_slots & bit) != 0 {
            if (active_mut.local_init_mask & bit) != 0 {
                clear_slot(&mut regs[slot]);
                let clear = !bit;
                active_mut.local_init_mask &= clear;
                active_mut.fast_read_locals &= clear;
                active_mut.fast_assign_locals &= clear;
                active_mut.fast_local_flags = 0;
            } else {
                debug_assert!(regs[slot].is_undefined());
                debug_assert_eq!(active_mut.fast_read_locals & bit, 0);
                debug_assert_eq!(active_mut.fast_assign_locals & bit, 0);
                debug_assert_eq!(active_mut.fast_local_flags, 0);
            }
            return true;
        }
    }
    false
}

#[inline(never)]
fn try_fast_clear_local<'s, 'c>(
    mut regs: RegWindow<'s, '_>,
    frame: FrameRef<'s, 'c>,
    inst: NonTermInst<'s, 'c>,
) -> bool {
    let header_flags = frame.header_flags();
    if (header_flags & crate::bytecode::frame_bank::PROMOTED_GLOBALS) != 0 {
        return false;
    }
    let mut active = frame.active_access();
    let Some(active_mut) = active.get_mut() else {
        return false;
    };
    let tables = frame.tables();
    let regs = regs.as_slice_mut(&tables);
    let slot = inst.raw().a as usize;
    if slot >= 64 {
        return try_fast_clear_local_high(regs, active_mut, header_flags, slot);
    }
    let bit = 1_u64 << slot;
    if ((active_mut.authoritative_slots as u64) & bit) != 0
        && (slot < CLEAN_SIMPLE_INIT_MASK_BITS || (header_flags & CLEAN_SIMPLE) == 0)
    {
        if ((active_mut.local_init_mask as u64) & bit) != 0 {
            clear_slot(&mut regs[slot]);
            let clear = !u128::from(bit);
            active_mut.local_init_mask &= clear;
            active_mut.fast_read_locals &= clear;
            active_mut.fast_assign_locals &= clear;
            active_mut.fast_local_flags = 0;
        } else {
            debug_assert!(regs[slot].is_undefined());
            debug_assert_eq!((active_mut.fast_read_locals as u64) & bit, 0);
            debug_assert_eq!((active_mut.fast_assign_locals as u64) & bit, 0);
            debug_assert_eq!(active_mut.fast_local_flags, 0);
        }
        return true;
    }
    false
}

#[inline(never)]
fn try_fast_to_property_key_for_access<'s, 'c>(
    mut regs: RegWindow<'s, '_>,
    frame: FrameRef<'s, 'c>,
    inst: NonTermInst<'s, 'c>,
) -> bool {
    let inst = inst.narrow::<{ RegOp::ToPropertyKeyForAccess as u8 }>();
    let active = frame.active_ref().get();
    let dst = inst.reg_a();
    let src = inst.reg_b();
    let flags = inst.flags();
    let src_is_local = (flags & FLAG_SRC_LOCAL) != 0;
    let assign_dst = (flags & FLAG_DST_ASSIGN_LOCAL) != 0;
    if (src_is_local && !active.fast_read_slot_hot(src.idx()))
        || (assign_dst && !active.fast_assign_slot_hot(dst.idx()))
    {
        return false;
    }
    let ok = match regs.get(src).view() {
        crate::ValueView::Number(number) => {
            crate::bytecode::vm_props::array_index_from_number(number).is_some()
        }
        crate::ValueView::String(_) => true,
        _ => false,
    };
    if ok {
        if src_is_local {
            regs.copy_slot(dst, src);
        } else if dst != src {
            regs.move_slot(dst, src);
        }
        if assign_dst {
            crate::diagnostics::count!(authoritative_assign_local_hits);
        }
        return true;
    }
    false
}

/// Zero-push 3-GPR router for secondary Phase-1 non-terminator opcodes
/// (`IteratorStep`, `BindingBoundary`, `ClearLocal`, `NewFunction`,
/// `LoadLocalOrUndefined`, `CallResolvedGuardedMathUnary`,
/// `ToPropertyKeyForAccess`, `ToNumeric`, `Update`, `RequireObjectCoercible`,
/// `GetThisMethodNamed`, `SetPropIndex`, `NewObjectLiteral`,
/// `NewObjectDataLiteral`, `NewArray`, `NewConstArray`, `Typeof`,
/// `ForInKeyIsEnumerable`, `GetIterator`, `IteratorClose`, `RequireCallable`).
///
/// Takes 3 pointer-sized arguments by value (`regs`, `frame`, `inst`) so x86_64
/// SysV emits zero stack arguments, never takes `&mut regs`, and keeps `ctx`
/// out of this dispatch arm.
#[inline(never)]
pub(super) fn try_inline_general_op<'s, 'c>(
    mut regs: RegWindow<'s, '_>,
    frame: FrameRef<'s, 'c>,
    inst: NonTermInst<'s, 'c>,
) -> bool {
    let raw = inst.raw();
    #[cfg(feature = "perf-counters")]
    match raw.op {
        RegOp::LoadLocalOrUndefined => {
            crate::diagnostics::count!(dispatched_local_binding_ops);
            crate::diagnostics::count!(dispatched_load_local_ops);
        }
        RegOp::GetThisMethodNamed => {
            crate::diagnostics::count!(dispatched_named_property_ops);
            crate::diagnostics::count!(named_property_reads);
        }
        RegOp::SetPropIndex => {
            crate::diagnostics::count!(dispatched_computed_property_ops);
            crate::diagnostics::count!(computed_property_writes);
        }
        RegOp::ToPropertyKeyForAccess => {
            crate::diagnostics::count!(dispatched_computed_property_ops);
        }
        RegOp::CallResolvedGuardedMathUnary => {
            crate::diagnostics::count!(dispatched_call_construct_ops);
        }
        RegOp::ToNumeric | RegOp::Update => {
            crate::diagnostics::count!(dispatched_numeric_ops);
        }
        _ => {
            crate::diagnostics::count!(dispatched_general_ops);
        }
    }
    if raw.op == RegOp::IteratorStep {
        let tables = frame.tables();
        return crate::bytecode::vm_iter_fast::try_fast_iterator_step_in_regs(
            regs.as_slice_mut(&tables),
            frame.active_ref().get(),
            frame.realm(),
            raw,
            frame.header_flags(),
        );
    }
    if raw.op == RegOp::GetThisMethodNamed {
        let inst = inst.narrow::<{ RegOp::GetThisMethodNamed as u8 }>();
        let tables = frame.tables();
        let site = tables.named_get_site_at(inst.named_get_site_imm());
        return inline_props::try_fast_get_this_method_named(
            regs.as_slice_mut(&tables),
            frame.meta(),
            inst.reg_a().raw_u16(),
            site,
        );
    }
    if raw.op == RegOp::SetPropIndex {
        return inline_props::try_fast_set_index(
            regs,
            frame,
            inst.narrow::<{ RegOp::SetPropIndex as u8 }>(),
        );
    }
    try_inline_general_op_rest(regs, frame, inst)
}

#[inline(never)]
fn try_inline_general_op_rest<'s, 'c>(
    mut regs: RegWindow<'s, '_>,
    frame: FrameRef<'s, 'c>,
    inst: NonTermInst<'s, 'c>,
) -> bool {
    let raw = inst.raw();
    match raw.op {
        RegOp::BindingBoundary => {
            crate::diagnostics::count!(binding_boundary_events);
            if (raw.flags & crate::bytecode::reg_code::FLAG_BOUNDARY_HAS_STARTS) != 0
                && (frame.header_flags() & crate::bytecode::frame_bank::REFERENCE_HOOKS) != 0
            {
                try_elide_binding_boundary(frame, raw)
            } else {
                true
            }
        }
        RegOp::ClearLocal => try_fast_clear_local(regs, frame, inst),
        RegOp::NewFunction => frame_meta::try_fast_new_function(regs, frame, inst),
        RegOp::LoadLocalOrUndefined => try_load_local_or_undefined(regs, frame, inst),
        RegOp::ForInKeyIsEnumerable => {
            let tables = frame.tables();
            try_for_in_key_is_enumerable_in_regs(regs.as_slice_mut(&tables), raw)
        }
        RegOp::NewObjectLiteral => {
            let tables = frame.tables();
            crate::bytecode::vm_literals::try_new_object_literal_in_regs(
                regs.as_slice_mut(&tables),
                frame.realm(),
                raw.a,
            )
        }
        RegOp::NewObjectDataLiteral => {
            let tables = frame.tables();
            crate::bytecode::vm_literals::try_new_object_data_literal_in_regs(
                regs.as_slice_mut(&tables),
                frame.realm(),
                raw,
                &frame.bytecode().reg_code,
            )
        }
        RegOp::NewArray => {
            let tables = frame.tables();
            crate::bytecode::vm_literals::try_new_dense_array_in_regs(
                regs.as_slice_mut(&tables),
                frame.realm(),
                raw,
                &frame.bytecode().reg_code,
            )
        }
        _ => try_inline_general_op_other(regs, frame, inst),
    }
}

#[inline(never)]
fn try_for_in_key_is_enumerable_in_regs(regs: &mut [Value], raw: &RegInst) -> bool {
    let Some(key) = (regs[raw.c as usize]).as_js_string() else {
        return false;
    };
    let Some(enumerable) =
        crate::bytecode::vm_ops::for_in_ordinary_property_is_enumerable(&regs[raw.b as usize], key)
    else {
        return false;
    };
    clear_slot(&mut regs[raw.c as usize]);
    clear_slot(&mut regs[raw.b as usize]);
    store_slot(&mut regs[raw.a as usize], Value::boolean(enumerable));
    true
}

#[inline(never)]
fn try_inline_general_op_other<'s, 'c>(
    mut regs: RegWindow<'s, '_>,
    frame: FrameRef<'s, 'c>,
    inst: NonTermInst<'s, 'c>,
) -> bool {
    let raw = inst.raw();
    match raw.op {
        RegOp::ToPropertyKeyForAccess => {
            return try_fast_to_property_key_for_access(regs, frame, inst);
        }
        RegOp::ToNumeric => {
            let inst = inst.narrow::<{ RegOp::ToNumeric as u8 }>();
            let dst = inst.reg_a();
            let src = inst.reg_b();
            if let Some(number) = regs.get(src).as_number() {
                if dst != src {
                    store_number_slot(regs.get_mut(dst), number);
                }
                return true;
            }
            return false;
        }
        RegOp::Update => {
            let inst = inst.narrow::<{ RegOp::Update as u8 }>();
            let op = decode_update_op(inst.flags());
            if let Some(number) = regs.get(inst.reg_b()).as_number() {
                let next = match op {
                    qjs_ast::UpdateOp::Increment => number + 1.0,
                    qjs_ast::UpdateOp::Decrement => number - 1.0,
                };
                store_number_slot(regs.get_mut(inst.reg_a()), next);
                return true;
            }
            return false;
        }
        RegOp::RequireObjectCoercible => {
            let inst = inst.narrow::<{ RegOp::RequireObjectCoercible as u8 }>();
            let src = inst.reg_a();
            let flags = inst.flags();
            if (flags & FLAG_SRC_LOCAL) != 0
                && !frame.active_ref().get().fast_read_slot_hot(src.idx())
            {
                return false;
            }
            return !regs.get(src).is_nullish();
        }
        _ => {}
    }
    let tables = frame.tables();
    let regs = regs.as_slice_mut(&tables);
    let realm = frame.realm();
    let reg_code = &frame.bytecode().reg_code;
    match raw.op {
        RegOp::CallResolvedGuardedMathUnary => {
            crate::bytecode::vm_call::try_guarded_math_unary_in_regs(regs, raw.a, raw.b)
        }
        RegOp::RequireCallable => regs[raw.a as usize].as_function().is_some(),
        RegOp::Typeof => {
            let value = std::mem::replace(&mut regs[raw.b as usize], Value::undefined());
            store_slot(
                &mut regs[raw.a as usize],
                Value::string(crate::bytecode::util::typeof_value(value)),
            );
            true
        }
        RegOp::NewConstArray => {
            crate::bytecode::vm_literals::new_const_array_in_regs(
                regs,
                realm,
                raw.a,
                &reg_code.const_arrays[raw.imm as usize],
            );
            true
        }
        RegOp::GetIterator => {
            crate::bytecode::vm_iter_fast::try_fast_get_iterator(regs, realm, raw.a, raw.b)
        }
        RegOp::IteratorClose => {
            crate::bytecode::vm_iter_fast::try_fast_iterator_close(regs, realm, raw.a)
        }
        _ => false,
    }
}

impl Vm<'_, '_> {
    #[inline(always)]
    pub(in crate::bytecode) fn fast_global_guards(&self) -> bool {
        !self.active.has_binding_scope()
            && self.active.active_reference_count == 0
            && !self.direct_eval_with_stack()
            && self.scope_cursor().is_none()
            && !self.has_module_imports()
    }

    #[inline(always)]
    pub(in crate::bytecode) fn can_fast_read_global(&self, cache: &GlobalBindingCache) -> bool {
        if !self.fast_global_guards() {
            return false;
        }
        if !self.has_global_binding_root() {
            if cache.sloppy_fallback_slot != NO_REG
                && self.is_local_initialized(cache.sloppy_fallback_slot as usize)
            {
                return false;
            }
            if cache.has_global_hoist_slot {
                return false;
            }
        }
        true
    }

    #[inline(never)]
    pub(super) fn try_update_captured_number(
        &mut self,
        slot: usize,
        op: qjs_ast::UpdateOp,
    ) -> bool {
        if self.has_global_binding_root()
            && self.fast_global_guards()
            && let Some(Some(cache)) = self
                .current_bytecode()
                .reg_code
                .local_global_caches
                .get(slot)
            && cache.try_update_number_in_realm(self.realm(), op)
        {
            return true;
        }
        if slot >= 128 {
            return false;
        }
        let bit = 1_u128 << slot;
        let delta = match op {
            qjs_ast::UpdateOp::Increment => 1.0,
            qjs_ast::UpdateOp::Decrement => -1.0,
        };
        if !self.direct_eval_with_stack()
            && !self.active.has_binding_scope()
            && self.scope_cursor().is_none()
        {
            if (self.active.initialized_mutable_slots & bit) != 0 {
                if let Some(cell) = self.local_upvalue_cell(slot) {
                    return cell.try_update_initialized_mutable_number(delta);
                }
            } else if can_write_lexical_cell_raw(
                self.current_bytecode(),
                self.top_header().flags,
                slot,
            ) && let Some(cell) = self.local_upvalue_cell(slot)
            {
                return cell.try_update_lexical_number(delta);
            }
        }
        false
    }

    #[cfg_attr(debug_assertions, inline(never))]
    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(super) fn inline_return(
        &mut self,
        reg: u16,
        src_is_local: bool,
    ) -> Result<Option<crate::bytecode::frame_stack::FrameExit>, RuntimeError> {
        Ok(self.op_return(reg, src_is_local)?.map(|value| {
            crate::bytecode::frame_stack::FrameExit::Completed(
                crate::bytecode::vm_result::Completion::Return(value),
            )
        }))
    }

    #[cfg(all(debug_assertions, test))]
    pub(super) fn verify_dispatch_interval<const SLOW: bool>(
        &self,
        authority_at_entry: u128,
        pc: usize,
        code: &[RegInst],
    ) {
        verify_dispatch_interval_inner::<SLOW>(
            &self.active,
            self.top_header().flags,
            self.current_bytecode(),
            authority_at_entry,
            pc,
            code,
        );
    }
}

#[cfg(debug_assertions)]
#[inline(never)]
pub(super) fn verify_dispatch_interval_inner<const SLOW: bool>(
    active: &ActiveFrameCache,
    header_flags: u32,
    bytecode: &Bytecode,
    authority_at_entry: u128,
    pc: usize,
    code: &[RegInst],
) {
    if SLOW
        && !matches!(code.get(pc), Some(inst) if inst.op == RegOp::BindingBoundary)
        && let Some(scope) = active.binding_scope()
        && let Some(expected) = bytecode.binding_plan.pc_scopes.get(pc)
    {
        debug_assert_eq!(scope, *expected, "missing binding checkpoint at pc {pc}");
    }
    let _ = header_flags;
    debug_assert!(
        SLOW || (!active.has_binding_scope()
            && active.active_reference_count == 0
            && active.authoritative_slots == authority_at_entry),
        "the fast dispatch loop outlived a slow-path change"
    );
}

/// Evaluates a branch condition (`JumpIfFalse`, `JumpIfTrue`,
/// `JumpIfNotNullish`) for a local slot that missed `fast_read_slot_hot`
/// (slots `64..128` or warm captured cells).
#[inline(never)]
pub(super) fn try_jump_cond_slow<'s, 'c>(
    mut regs: RegWindow<'s, '_>,
    frame: FrameRef<'s, 'c>,
    inst: NonTermInst<'s, 'c>,
) -> Option<bool> {
    let tables = frame.tables();
    let regs = regs.as_slice_mut(&tables);
    let active = frame.active_ref().get();
    let meta = frame.meta();
    let raw = inst.raw();
    let slot = raw.a as usize;
    let op = raw.op;
    let eval = |val: &Value| match op {
        RegOp::JumpIfFalse => !crate::conversion::is_truthy(val),
        RegOp::JumpIfTrue => crate::conversion::is_truthy(val),
        _ => !val.is_nullish(),
    };
    if active.fast_read_slot_hot(slot)
        || ((64..128).contains(&slot)
            && (((active.fast_read_locals >> 64) as u64) & (1_u64 << (slot - 64))) != 0)
    {
        return Some(eval(&regs[slot]));
    }
    with_captured_local_ref(active, meta, slot, |val| Some(eval(val)))
}

#[cfg(test)]
#[path = "inline_data_tests.rs"]
mod tests;
