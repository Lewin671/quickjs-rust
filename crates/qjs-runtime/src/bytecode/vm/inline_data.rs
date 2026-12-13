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
use super::inline_compare::{
    eval_non_number_compare_inline, eval_number_compare, eval_number_compare_code,
    eval_primitive_compare_fast,
};
use super::unchecked::{
    ActiveAccess, ActiveRef, ConstIdx, FrameRef, NonTermInst, OpInst, Reg, RegWindow,
    VerifiedTables,
};
use super::*;
use crate::bytecode::frame_bank::{
    CLEAN_GLOBAL_SCRIPT, CLEAN_SIMPLE, CLEAN_SIMPLE_INIT_MASK_BITS, DIRECT_EVAL_WITH_STACK,
    DIRECT_MUTABLE_UPVALUES, FAST_CAPTURED_CELLS, FAST_RECEIVED_INDEX_BITS, HAS_GLOBAL_ROOT,
    HAS_MODULE_IMPORTS, HAS_REALM_LEXICALS, READONLY_UPVALUES, clear_slot, copy_reg_slot_fast,
    store_bool_slot, store_into_undefined_slot, store_number_slot, store_slot,
};
use crate::bytecode::global_binding_cache::GlobalBindingCache;
use crate::bytecode::reg_code::{
    FLAG_BIN_ASSIGN_DST, FLAG_BIN_LHS_LOCAL, FLAG_BIN_RHS_LOCAL, FLAG_CMP_LHS_LOCAL,
    FLAG_CMP_OP_MASK, FLAG_CMP_POP_FALLTHROUGH, FLAG_CMP_RHS_LOCAL, FLAG_DST_ASSIGN_LOCAL,
    FLAG_LOCAL_OP_STATIC, FLAG_SPEC_BIN_STATIC, FLAG_SRC_LOCAL, FLAG_UNARY_OP_MASK,
    FLAG_UNARY_SRC_LOCAL, FLAG_UPDATE_OP_MASK, FLAG_UPDATE_POSTFIX, FLAG_UPDATE_STATIC,
    decode_unary_op,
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
            && let Some(tpl) = meta.bytecode().direct_leaf_template()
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

#[path = "inline_data_global.rs"]
mod global;

pub(super) use global::{try_elide_binding_boundary, try_fast_global_op};

#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
pub(super) fn try_private_load<'s, const SLOW: bool>(
    regs: &mut RegWindow<'s, '_>,
    tables: &VerifiedTables<'s, '_>,
    active: &ActiveFrameCache,
    meta: FrameMeta<'_>,
    dst: Reg<'s>,
    slot: Reg<'s>,
    flags: u8,
) -> bool {
    let fast_ok = if !SLOW && (flags & FLAG_LOCAL_OP_STATIC) != 0 {
        debug_assert!(active.debug_fast_read_slot(slot.idx()));
        true
    } else {
        cold_if_fast::<SLOW>();
        active.fast_read_slot_hot(slot.idx())
    };
    if fast_ok {
        regs.copy_slot(dst, slot);
        crate::diagnostics::count!(authoritative_load_local_hits);
        return true;
    }
    if slot.idx() < 128 {
        return try_captured_cell_load(
            regs.as_slice_mut(tables),
            active,
            meta,
            dst.raw_u16(),
            slot.idx(),
        );
    }
    false
}

#[path = "inline_data_captured.rs"]
mod captured;

use captured::{
    can_write_lexical_cell_raw, read_captured_number_cold, try_assign_lexical_cell_value,
    try_captured_cell_assign_slow, try_captured_cell_load_cold, try_load_realm_lexical,
    try_store_const_captured_cell, try_store_const_local_global_cache,
    try_store_local_global_cache, warm_captured_cell_core, warm_captured_cell_core_inline,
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

#[allow(clippy::too_many_arguments)]
#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
pub(super) fn try_private_store<'s, 'c, const SLOW: bool>(
    regs: &mut RegWindow<'s, '_>,
    tables: &VerifiedTables<'s, '_>,
    frame: FrameRef<'s, 'c>,
    active_ref: ActiveRef<'s, 'c>,
    meta: FrameMeta<'_>,
    slot: Reg<'s>,
    src: Reg<'s>,
    assign: bool,
    flags: u8,
) -> bool {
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
        let active = active_ref.get();
        active.fast_assign_slot_hot(slot.idx())
            && (!src_is_local || active.fast_read_slot_hot(src.idx()))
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
    let active = active_ref.get();
    let regs_slice = regs.as_slice_mut(tables);
    if src_is_local {
        return try_private_store_local_src(
            regs_slice,
            frame.active_access(),
            meta,
            slot.idx(),
            src.raw_u16(),
            assign,
        );
    }
    if assign {
        if slot.idx() < 128 {
            return try_captured_cell_assign(regs_slice, active, meta, slot.idx(), src.raw_u16());
        }
        return false;
    }
    if slot.idx() >= 128 {
        return false;
    }
    try_store_local_slow(
        regs_slice,
        frame.active_access(),
        meta,
        slot.idx(),
        src.raw_u16(),
    )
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

#[allow(clippy::too_many_arguments)]
#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
pub(super) fn try_store_const_local<'s, 'c, const SLOW: bool>(
    regs: &mut RegWindow<'s, '_>,
    tables: &VerifiedTables<'s, '_>,
    frame: FrameRef<'s, 'c>,
    active_ref: ActiveRef<'s, 'c>,
    meta: FrameMeta<'_>,
    constants: &[Value],
    slot: Reg<'s>,
    const_idx: ConstIdx<'s>,
    assign: bool,
    flags: u8,
) -> bool {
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
        active_ref.get().fast_assign_slot_hot(slot.idx())
    };
    if fast_ok {
        let value = crate::bytecode::vm_bindings::clone_local_value(tables.const_at(const_idx));
        store_slot(regs.get_mut(slot), value);
        if assign {
            crate::diagnostics::count!(authoritative_assign_local_hits);
        } else {
            crate::diagnostics::count!(authoritative_store_local_hits);
        }
        return true;
    }
    try_store_const_local_slow(
        regs.as_slice_mut(tables),
        frame.active_access(),
        meta,
        constants,
        slot.idx(),
        const_idx.idx(),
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

#[inline(always)]
fn try_binary_slow_inline(
    regs: &mut [Value],
    active: &ActiveFrameCache,
    meta: FrameMeta<'_>,
    dst: u16,
    left_reg: u16,
    right_reg: u16,
    flags: u8,
) -> bool {
    let op_code = flags & FLAG_BIN_OP_MASK;
    let lhs_local = (flags & FLAG_BIN_LHS_LOCAL) != 0;
    let rhs_local = (flags & FLAG_BIN_RHS_LOCAL) != 0;
    let assign_dst = (flags & FLAG_BIN_ASSIGN_DST) != 0;
    let left = if !lhs_local
        || active.fast_read_slot_hot(left_reg as usize)
        || ((64..128).contains(&left_reg) && (active.fast_read_locals & (1_u128 << left_reg)) != 0)
    {
        let Some(n) = regs[left_reg as usize].as_number() else {
            return false;
        };
        n
    } else if left_reg < 128 {
        let Some(n) = read_captured_number_inline(active, meta, left_reg as usize) else {
            return false;
        };
        n
    } else {
        return false;
    };
    let right = if !rhs_local
        || active.fast_read_slot_hot(right_reg as usize)
        || ((64..128).contains(&right_reg)
            && (active.fast_read_locals & (1_u128 << right_reg)) != 0)
    {
        let Some(n) = regs[right_reg as usize].as_number() else {
            return false;
        };
        n
    } else if right_reg < 128 {
        let Some(n) = read_captured_number_inline(active, meta, right_reg as usize) else {
            return false;
        };
        n
    } else {
        return false;
    };
    let write_reg_in_place = !assign_dst
        || active.fast_assign_slot_hot(dst as usize)
        || ((64..128).contains(&dst) && (active.fast_assign_locals & (1_u128 << dst)) != 0);
    if write_reg_in_place {
        if !crate::bytecode::vm_props::eval_number_binary_code_into(
            &mut regs[dst as usize],
            left,
            op_code,
            right,
        ) {
            return false;
        }
        if assign_dst {
            crate::diagnostics::count!(authoritative_assign_local_hits);
        }
        return true;
    }
    let op = decode_binary_op(op_code);
    let Some(value) = crate::bytecode::vm_props::fast_number_binary_numbers(left, op, right) else {
        return false;
    };
    try_assign_captured_value(active, meta, dst as usize, value)
}

#[inline(never)]
pub(super) fn try_binary_slow(
    regs: &mut [Value],
    active: &ActiveFrameCache,
    meta: FrameMeta<'_>,
    inst: &RegInst,
) -> bool {
    try_binary_slow_inline(regs, active, meta, inst.a, inst.b, inst.c, inst.flags)
}

#[allow(clippy::too_many_arguments)]
#[inline(always)]
fn try_binary_const_slow_inline(
    regs: &mut [Value],
    active: &ActiveFrameCache,
    meta: FrameMeta<'_>,
    constants: &[Value],
    dst: u16,
    left_reg: u16,
    const_idx: usize,
    flags: u8,
) -> bool {
    let op_code = flags & FLAG_BIN_OP_MASK;
    let lhs_local = (flags & FLAG_BIN_LHS_LOCAL) != 0;
    let assign_dst = (flags & FLAG_BIN_ASSIGN_DST) != 0;
    let Some(right) = constants.get(const_idx).and_then(crate::Value::as_number) else {
        return false;
    };
    let left = if !lhs_local
        || (left_reg < 128 && (active.fast_read_locals & (1_u128 << left_reg)) != 0)
    {
        let Some(l) = regs[left_reg as usize].as_number() else {
            return false;
        };
        l
    } else if left_reg < 128 {
        let Some(l) = read_captured_number_inline(active, meta, left_reg as usize) else {
            return false;
        };
        l
    } else {
        return false;
    };
    let op = decode_binary_op(op_code);
    let Some(value) = crate::bytecode::vm_props::fast_number_binary_numbers(left, op, right) else {
        return false;
    };
    if assign_dst {
        if dst < 128 && (active.fast_assign_locals & (1_u128 << dst)) != 0 {
            store_slot(&mut regs[dst as usize], value);
            crate::diagnostics::count!(authoritative_assign_local_hits);
            return true;
        }
        let dst_idx = dst as usize;
        let hf = meta.header_flags();
        if (hf & FAST_CAPTURED_CELLS) != 0
            && dst_idx < FAST_RECEIVED_INDEX_BITS
            && has_realm_slot_bit(active.initialized_mutable_slots, dst_idx)
        {
            let idx = meta.bytecode().fast_received_index[dst_idx];
            if idx != u8::MAX
                && let Some(owner) = meta.callee_fn()
                && let Some(cell) = owner.upvalues.get(idx as usize)
            {
                cell.replace_initialized_mutable(value);
                return true;
            }
        }
        return try_assign_captured_value(active, meta, dst_idx, value);
    }
    store_slot(&mut regs[dst as usize], value);
    true
}

#[allow(clippy::too_many_arguments)]
#[inline(never)]
pub(super) fn try_binary_const_slow(
    regs: &mut [Value],
    active: &ActiveFrameCache,
    meta: FrameMeta<'_>,
    constants: &[Value],
    dst: u16,
    left_reg: u16,
    const_idx: usize,
    flags: u8,
) -> bool {
    try_binary_const_slow_inline(
        regs, active, meta, constants, dst, left_reg, const_idx, flags,
    )
}

#[allow(clippy::too_many_arguments)]
#[inline(never)]
pub(super) fn try_non_number_binary_fast(
    regs: &mut [Value],
    dst: u16,
    left_reg: u16,
    right_reg: u16,
    flags: u8,
) -> bool {
    let op = decode_binary_op(flags & FLAG_BIN_OP_MASK);
    let lhs_local = (flags & FLAG_BIN_LHS_LOCAL) != 0;
    let rhs_local = (flags & FLAG_BIN_RHS_LOCAL) != 0;
    let assign_dst = (flags & FLAG_BIN_ASSIGN_DST) != 0;
    let Some(value) = crate::operations::eval_binary_without_env(
        &regs[left_reg as usize],
        op,
        &regs[right_reg as usize],
    ) else {
        return false;
    };
    if !rhs_local && dst != right_reg {
        clear_slot(&mut regs[right_reg as usize]);
    }
    if !lhs_local && dst != left_reg {
        clear_slot(&mut regs[left_reg as usize]);
    }
    if assign_dst {
        crate::diagnostics::count!(authoritative_assign_local_hits);
    }
    store_slot(&mut regs[dst as usize], value);
    true
}

#[allow(clippy::too_many_arguments)]
#[inline(never)]
pub(super) fn try_binary_const_non_number(
    regs: &mut [Value],
    constants: &[Value],
    dst: u16,
    left_reg: u16,
    const_idx: usize,
    flags: u8,
) -> bool {
    let op = decode_binary_op(flags & FLAG_BIN_OP_MASK);
    let lhs_local = (flags & FLAG_BIN_LHS_LOCAL) != 0;
    let assign_dst = (flags & FLAG_BIN_ASSIGN_DST) != 0;
    let Some(right) = constants.get(const_idx) else {
        return false;
    };
    let Some(value) =
        crate::operations::eval_binary_without_env(&regs[left_reg as usize], op, right)
    else {
        return false;
    };
    if !lhs_local && dst != left_reg {
        clear_slot(&mut regs[left_reg as usize]);
    }
    if assign_dst {
        crate::diagnostics::count!(authoritative_assign_local_hits);
    }
    store_slot(&mut regs[dst as usize], value);
    true
}

#[inline(always)]
pub(super) fn try_strict_eq_fast(left: &Value, right: &Value) -> Option<bool> {
    Some(left.strict_eq(right))
}

/// Shared 3-pointer out-of-line miss handler for specialized `Add`/`Sub`/`Mul`
/// ops: handles `FAST_CAPTURED_CELLS` numeric reads into fast/temp destinations
/// as a tiny leaf path and tail-calls `try_binary_miss_cold` for everything else.
#[cold]
#[inline(never)]
pub(super) fn try_binary_miss<'s, 'c>(
    mut regs: RegWindow<'s, '_>,
    frame: FrameRef<'s, 'c>,
    inst: NonTermInst<'s, 'c>,
) -> bool {
    let tables = frame.tables();
    let regs_slice = regs.as_slice_mut(&tables);
    let active = frame.active_ref().get();
    let meta = frame.meta();
    let raw = inst.raw();
    let flags = raw.flags & !FLAG_SPEC_BIN_STATIC;
    let hf = meta.header_flags();
    if (hf & FAST_CAPTURED_CELLS) != 0 {
        let assign_dst = (flags & FLAG_BIN_ASSIGN_DST) != 0;
        let dst = raw.a as usize;
        if !assign_dst || active.fast_assign_slot_hot(dst) {
            let lhs_local = (flags & FLAG_BIN_LHS_LOCAL) != 0;
            let rhs_local = (flags & FLAG_BIN_RHS_LOCAL) != 0;
            let b = raw.b as usize;
            let c = raw.c as usize;
            let fast_r = active.fast_read_locals as u64;
            if let Some(owner) = meta.callee_fn() {
                let left = if !lhs_local || (b < 64 && (fast_r & (1_u64 << b)) != 0) {
                    regs_slice[b].as_number()
                } else if b < FAST_RECEIVED_INDEX_BITS {
                    let idx = meta.bytecode().fast_received_index[b];
                    if idx != u8::MAX {
                        owner
                            .upvalues
                            .get(usize::from(idx))
                            .and_then(BindingCell::number_if_active_object_route)
                    } else {
                        None
                    }
                } else {
                    None
                };
                if let Some(l) = left {
                    let right = if !rhs_local || (c < 64 && (fast_r & (1_u64 << c)) != 0) {
                        regs_slice[c].as_number()
                    } else if c < FAST_RECEIVED_INDEX_BITS {
                        let idx = meta.bytecode().fast_received_index[c];
                        if idx != u8::MAX {
                            owner
                                .upvalues
                                .get(usize::from(idx))
                                .and_then(BindingCell::number_if_active_object_route)
                        } else {
                            None
                        }
                    } else {
                        None
                    };
                    if let Some(r) = right {
                        let out = match raw.op {
                            RegOp::Add => l + r,
                            RegOp::Sub => l - r,
                            _ => l * r,
                        };
                        let slot = &mut regs_slice[dst];
                        if !slot.overwrite_if_number(out) {
                            store_number_slot(slot, out);
                        }
                        if assign_dst {
                            crate::diagnostics::count!(authoritative_assign_local_hits);
                        }
                        return true;
                    }
                }
            }
        }
    }
    try_binary_miss_cold(regs, frame, inst)
}

#[cold]
#[inline(never)]
fn try_binary_miss_cold<'s, 'c>(
    mut regs: RegWindow<'s, '_>,
    frame: FrameRef<'s, 'c>,
    inst: NonTermInst<'s, 'c>,
) -> bool {
    let tables = frame.tables();
    let regs = regs.as_slice_mut(&tables);
    let active = frame.active_ref().get();
    let meta = frame.meta();
    let raw = inst.raw();
    let flags = raw.flags & !FLAG_SPEC_BIN_STATIC;
    let lhs_local = (flags & FLAG_BIN_LHS_LOCAL) != 0;
    let rhs_local = (flags & FLAG_BIN_RHS_LOCAL) != 0;
    let assign_dst = (flags & FLAG_BIN_ASSIGN_DST) != 0;
    if (meta.header_flags() & CLEAN_GLOBAL_SCRIPT) != 0
        && (!assign_dst || active.fast_assign_slot_hot(raw.a as usize))
        && !active.has_binding_scope()
        && meta.realm().binding_cells().generation() == active.realm_binding_generation
        && let Some(upvalues) = meta.cold_local_upvalues()
    {
        let left = if !lhs_local || active.fast_read_slot_hot(raw.b as usize) {
            regs[raw.b as usize].as_number()
        } else if has_realm_slot_bit(active.realm_binding_slots, raw.b as usize) {
            upvalues
                .get(raw.b as usize)
                .and_then(Option::as_ref)
                .and_then(BindingCell::number_if_active_object_route)
        } else {
            None
        };
        if let Some(l) = left {
            let right = if !rhs_local || active.fast_read_slot_hot(raw.c as usize) {
                regs[raw.c as usize].as_number()
            } else if has_realm_slot_bit(active.realm_binding_slots, raw.c as usize) {
                upvalues
                    .get(raw.c as usize)
                    .and_then(Option::as_ref)
                    .and_then(BindingCell::number_if_active_object_route)
            } else {
                None
            };
            if let Some(r) = right {
                let out = match raw.op {
                    RegOp::Add => l + r,
                    RegOp::Sub => l - r,
                    _ => l * r,
                };
                store_number_slot(&mut regs[raw.a as usize], out);
                if assign_dst {
                    crate::diagnostics::count!(authoritative_assign_local_hits);
                }
                return true;
            }
        }
    }
    let fast_ok =
        active.fast_read_opt_two_hot(raw.b as usize, lhs_local, raw.c as usize, rhs_local)
            && (!assign_dst || active.fast_assign_slot_hot(raw.a as usize));
    if fast_ok {
        try_non_number_binary_fast(regs, raw.a, raw.b, raw.c, flags)
    } else {
        try_binary_slow_inline(regs, active, meta, raw.a, raw.b, raw.c, flags)
    }
}

/// Shared 3-pointer out-of-line miss handler for specialized
/// `AddConst`/`StrictEqConst` ops: keeps the `AddConst` lock-free
/// captured-cell numeric update inline on the fast miss path, delegating
/// everything else to `try_binary_const_miss_cold`.
#[inline(never)]
pub(super) fn try_binary_const_miss<'s, 'c>(
    regs: RegWindow<'s, '_>,
    frame: FrameRef<'s, 'c>,
    inst: NonTermInst<'s, 'c>,
) -> bool {
    let raw = inst.raw();
    let flags = raw.flags & !FLAG_SPEC_BIN_STATIC;
    let lhs_local = (flags & FLAG_BIN_LHS_LOCAL) != 0;
    let assign_dst = (flags & FLAG_BIN_ASSIGN_DST) != 0;
    let hf = frame.header_flags();
    if raw.op == RegOp::AddConst
        && assign_dst
        && lhs_local
        && raw.a == raw.b
        && (hf & FAST_CAPTURED_CELLS) != 0
        && (raw.a as usize) < FAST_RECEIVED_INDEX_BITS
        && let Some(right) = frame
            .tables()
            .constants()
            .get(raw.c as usize)
            .and_then(Value::as_number)
        && let Some(owner) = frame.meta().callee_fn()
    {
        let slot = raw.a as usize;
        let bc = frame.bytecode();
        let idx = bc.fast_received_index[slot];
        if idx != u8::MAX
            && let Some(cell) = owner.upvalues.get(usize::from(idx))
        {
            let active = frame.active_ref().get();
            if has_realm_slot_bit(active.initialized_mutable_slots, slot) {
                if cell.try_update_initialized_mutable_number(right) {
                    return true;
                }
            } else if (hf & HAS_MODULE_IMPORTS) == 0
                && !bc.is_direct_eval_code()
                && cell.try_update_lexical_number(right)
            {
                return true;
            }
        }
    }
    try_binary_const_miss_cold(regs, frame, inst)
}

#[cold]
#[inline(never)]
fn try_binary_const_miss_cold<'s, 'c>(
    mut regs: RegWindow<'s, '_>,
    frame: FrameRef<'s, 'c>,
    inst: NonTermInst<'s, 'c>,
) -> bool {
    let tables = frame.tables();
    let regs = regs.as_slice_mut(&tables);
    let active = frame.active_ref().get();
    let meta = frame.meta();
    let constants = tables.constants();
    let raw = inst.raw();
    let flags = raw.flags & !FLAG_SPEC_BIN_STATIC;
    let lhs_local = (flags & FLAG_BIN_LHS_LOCAL) != 0;
    let assign_dst = (flags & FLAG_BIN_ASSIGN_DST) != 0;
    let fast_ok = (!lhs_local || active.fast_read_slot_hot(raw.b as usize))
        && (!assign_dst || active.fast_assign_slot_hot(raw.a as usize));
    if fast_ok {
        try_binary_const_non_number(regs, constants, raw.a, raw.b, raw.c as usize, flags)
    } else {
        try_binary_const_slow_inline(
            regs,
            active,
            meta,
            constants,
            raw.a,
            raw.b,
            raw.c as usize,
            flags,
        )
    }
}

#[allow(clippy::too_many_arguments)]
#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
pub(super) fn try_compare_jump_false<'s>(
    regs: &mut RegWindow<'s, '_>,
    tables: &VerifiedTables<'s, '_>,
    active: &ActiveFrameCache,
    meta: FrameMeta<'_>,
    dst: Reg<'s>,
    left_reg: Reg<'s>,
    right_reg: Reg<'s>,
    flags: u8,
    raw: &RegInst,
) -> Option<bool> {
    const HOT_LOCAL_CMP: u8 = FLAG_CMP_LHS_LOCAL | FLAG_CMP_RHS_LOCAL | FLAG_CMP_POP_FALLTHROUGH;
    const BOTH_LOCAL_CMP: u8 = FLAG_CMP_LHS_LOCAL | FLAG_CMP_RHS_LOCAL;
    if flags >= HOT_LOCAL_CMP {
        if active.fast_read_two_hot(left_reg.idx(), right_reg.idx())
            && let (Some(l), Some(r)) = (
                regs.get(left_reg).as_number(),
                regs.get(right_reg).as_number(),
            )
        {
            let cond = eval_number_compare_code(l, r, flags & FLAG_CMP_OP_MASK)?;
            if cond {
                return Some(true);
            }
            store_bool_slot(regs.get_mut(dst), false);
            return Some(false);
        }
    } else if (flags & BOTH_LOCAL_CMP) == BOTH_LOCAL_CMP
        && active.fast_read_two_hot(left_reg.idx(), right_reg.idx())
        && let (Some(l), Some(r)) = (
            regs.get(left_reg).as_number(),
            regs.get(right_reg).as_number(),
        )
    {
        let cond = eval_number_compare_code(l, r, flags & FLAG_CMP_OP_MASK)?;
        if cond {
            store_bool_slot(regs.get_mut(dst), true);
            return Some(true);
        }
        store_bool_slot(regs.get_mut(dst), false);
        return Some(false);
    }
    try_compare_jump_false_general(regs.as_slice_mut(tables), active, meta, raw)
}

#[inline(never)]
pub(super) fn try_compare_jump_false_general(
    regs: &mut [Value],
    active: &ActiveFrameCache,
    meta: FrameMeta<'_>,
    inst: &RegInst,
) -> Option<bool> {
    let dst = inst.a;
    let left_reg = inst.b;
    let right_reg = inst.c;
    let flags = if inst.op == RegOp::CmpLtJumpFalse {
        inst.flags & !crate::bytecode::reg_code::FLAG_SPEC_CMP_STATIC
    } else {
        inst.flags
    };
    let op_code = flags & FLAG_CMP_OP_MASK;
    let lhs_local = (flags & FLAG_CMP_LHS_LOCAL) != 0;
    let rhs_local = (flags & FLAG_CMP_RHS_LOCAL) != 0;
    let pop_fallthrough = (flags & FLAG_CMP_POP_FALLTHROUGH) != 0;
    let (cond, prim) = if active.fast_read_opt_two_hot(
        left_reg as usize,
        lhs_local,
        right_reg as usize,
        rhs_local,
    ) {
        let left = &regs[left_reg as usize];
        let right = &regs[right_reg as usize];
        if let (Some(l), Some(r)) = (left.as_number(), right.as_number()) {
            (eval_number_compare_code(l, r, op_code)?, true)
        } else {
            (eval_non_number_compare_inline(left, right, op_code)?, false)
        }
    } else if (meta.header_flags() & CLEAN_GLOBAL_SCRIPT) != 0
        && !active.has_binding_scope()
        && meta.realm().binding_cells().generation() == active.realm_binding_generation
        && let Some(upvalues) = meta.cold_local_upvalues()
        && let Some(l) = if !lhs_local || active.fast_read_slot_hot(left_reg as usize) {
            regs[left_reg as usize].as_number()
        } else if has_realm_slot_bit(active.realm_binding_slots, left_reg as usize) {
            upvalues
                .get(left_reg as usize)
                .and_then(Option::as_ref)
                .and_then(BindingCell::number_if_active_object_route)
        } else {
            None
        }
        && let Some(r) = if !rhs_local || active.fast_read_slot_hot(right_reg as usize) {
            regs[right_reg as usize].as_number()
        } else if has_realm_slot_bit(active.realm_binding_slots, right_reg as usize) {
            upvalues
                .get(right_reg as usize)
                .and_then(Option::as_ref)
                .and_then(BindingCell::number_if_active_object_route)
        } else {
            None
        }
    {
        (eval_number_compare_code(l, r, op_code)?, true)
    } else {
        (
            try_compare_numbers_slow(
                regs, active, meta, left_reg, right_reg, lhs_local, rhs_local, op_code,
            )?,
            true,
        )
    };
    let write_dst = !cond || !pop_fallthrough;
    if !prim {
        if !rhs_local && (!write_dst || dst != right_reg) {
            clear_slot(&mut regs[right_reg as usize]);
        }
        if !lhs_local && (!write_dst || dst != left_reg) {
            clear_slot(&mut regs[left_reg as usize]);
        }
    }
    if write_dst {
        store_bool_slot(&mut regs[dst as usize], cond);
    }
    Some(cond)
}

#[allow(clippy::too_many_arguments)]
#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
pub(super) fn try_compare_const_jump_false<'s>(
    regs: &mut RegWindow<'s, '_>,
    tables: &VerifiedTables<'s, '_>,
    active: &ActiveFrameCache,
    meta: FrameMeta<'_>,
    constants: &[Value],
    dst: Reg<'s>,
    left_reg: Reg<'s>,
    const_idx: ConstIdx<'s>,
    flags: u8,
) -> Option<bool> {
    let pop_fallthrough = (flags & FLAG_CMP_POP_FALLTHROUGH) != 0;
    if pop_fallthrough {
        let lhs_local = (flags & FLAG_CMP_LHS_LOCAL) != 0;
        let lhs_ok = if lhs_local {
            active.fast_read_slot_hot(left_reg.idx())
        } else {
            true
        };
        if lhs_ok {
            let left = regs.get(left_reg);
            let right = tables.const_at(const_idx);
            let op_code = flags & FLAG_CMP_OP_MASK;
            if let (Some(l), Some(r)) = (left.as_number(), right.as_number()) {
                let cond = eval_number_compare_code(l, r, op_code)?;
                if !cond {
                    store_bool_slot(regs.get_mut(dst), false);
                }
                return Some(cond);
            }
            if lhs_local
                && let Some(cond) =
                    eval_primitive_compare_fast(left, right, decode_binary_op(op_code))
            {
                if !cond {
                    store_bool_slot(regs.get_mut(dst), false);
                }
                return Some(cond);
            }
        }
    }
    try_compare_const_jump_false_general(
        regs.as_slice_mut(tables),
        active,
        meta,
        constants,
        dst.raw_u16(),
        left_reg.raw_u16(),
        const_idx.idx(),
        flags,
    )
}

#[allow(clippy::too_many_arguments)]
#[inline(never)]
pub(super) fn try_compare_const_jump_false_general(
    regs: &mut [Value],
    active: &ActiveFrameCache,
    meta: FrameMeta<'_>,
    constants: &[Value],
    dst: u16,
    left_reg: u16,
    const_idx: usize,
    flags: u8,
) -> Option<bool> {
    let op_code = flags & FLAG_CMP_OP_MASK;
    let lhs_local = (flags & FLAG_CMP_LHS_LOCAL) != 0;
    let pop_fallthrough = (flags & FLAG_CMP_POP_FALLTHROUGH) != 0;
    let (cond, prim) = if !lhs_local || active.fast_read_slot_hot(left_reg as usize) {
        let right = constants.get(const_idx)?;
        let left = &regs[left_reg as usize];
        if let (Some(l), Some(r)) = (left.as_number(), right.as_number()) {
            (eval_number_compare_code(l, r, op_code)?, true)
        } else {
            (eval_non_number_compare_inline(left, right, op_code)?, false)
        }
    } else if (meta.header_flags() & CLEAN_GLOBAL_SCRIPT) != 0
        && !active.has_binding_scope()
        && has_realm_slot_bit(active.realm_binding_slots, left_reg as usize)
        && meta.realm().binding_cells().generation() == active.realm_binding_generation
        && let Some(right) = constants.get(const_idx).and_then(Value::as_number)
        && let Some(left) = meta
            .cold_local_upvalues()
            .and_then(|u| u.get(left_reg as usize))
            .and_then(Option::as_ref)
            .and_then(BindingCell::number_if_active_object_route)
    {
        (eval_number_compare_code(left, right, op_code)?, true)
    } else if (meta.header_flags() & FAST_CAPTURED_CELLS) != 0
        && (left_reg as usize) < FAST_RECEIVED_INDEX_BITS
        && let Some(right) = constants.get(const_idx).and_then(Value::as_number)
        && let Some(owner) = meta.callee_fn()
        && let Some(left) = {
            let idx = meta.bytecode().fast_received_index[left_reg as usize];
            if idx != u8::MAX {
                owner
                    .upvalues
                    .get(usize::from(idx))
                    .and_then(BindingCell::number_if_active_object_route)
            } else {
                None
            }
        }
    {
        (eval_number_compare_code(left, right, op_code)?, true)
    } else {
        (
            try_compare_const_numbers_slow(
                regs,
                active,
                meta,
                constants,
                left_reg as usize,
                const_idx,
                op_code,
            )?,
            true,
        )
    };
    let write_dst = !cond || !pop_fallthrough;
    if !prim && !lhs_local && (!write_dst || dst != left_reg) {
        clear_slot(&mut regs[left_reg as usize]);
    }
    if write_dst {
        store_bool_slot(&mut regs[dst as usize], cond);
    }
    Some(cond)
}

#[allow(clippy::too_many_arguments)]
#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
pub(super) fn finish_num_bin_hot<'s>(
    regs: &mut RegWindow<'s, '_>,
    num_left: f64,
    num_op_code: u8,
    num_right: f64,
    num_dst: Reg<'s>,
    num_assign_dst: bool,
) -> bool {
    if !crate::bytecode::vm_props::eval_number_binary_code_into(
        regs.get_mut(num_dst),
        num_left,
        num_op_code,
        num_right,
    ) {
        return false;
    }
    if num_assign_dst {
        crate::diagnostics::count!(authoritative_assign_local_hits);
    }
    true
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

#[allow(clippy::too_many_arguments)]
#[cold]
#[inline(never)]
fn try_compare_numbers_slow(
    regs: &[Value],
    active: &ActiveFrameCache,
    meta: FrameMeta<'_>,
    left_reg: u16,
    right_reg: u16,
    lhs_local: bool,
    rhs_local: bool,
    op_code: u8,
) -> Option<bool> {
    let left = if !lhs_local
        || active.fast_read_slot_hot(left_reg as usize)
        || ((64..128).contains(&left_reg) && (active.fast_read_locals & (1_u128 << left_reg)) != 0)
    {
        regs[left_reg as usize].as_number()?
    } else {
        read_captured_number_inline(active, meta, left_reg as usize)?
    };
    let right = if !rhs_local
        || active.fast_read_slot_hot(right_reg as usize)
        || ((64..128).contains(&right_reg)
            && (active.fast_read_locals & (1_u128 << right_reg)) != 0)
    {
        regs[right_reg as usize].as_number()?
    } else {
        read_captured_number_inline(active, meta, right_reg as usize)?
    };
    eval_number_compare_code(left, right, op_code)
}

#[cold]
#[inline(never)]
fn try_compare_const_numbers_slow(
    regs: &[Value],
    active: &ActiveFrameCache,
    meta: FrameMeta<'_>,
    constants: &[Value],
    lhs_slot: usize,
    const_idx: usize,
    op_code: u8,
) -> Option<bool> {
    let right = constants.get(const_idx).and_then(crate::Value::as_number)?;
    let left = if active.fast_read_slot_hot(lhs_slot)
        || (lhs_slot >= 64 && (active.fast_read_locals & (1_u128 << lhs_slot)) != 0)
    {
        regs[lhs_slot].as_number()?
    } else {
        read_captured_number_inline(active, meta, lhs_slot)?
    };
    eval_number_compare_code(left, right, op_code)
}

#[inline(never)]
pub(super) fn try_compare_global_const_numbers<'s, 'c>(
    frame: FrameRef<'s, 'c>,
    inst: OpInst<'s, 'c, { RegOp::CompareGlobalConstJumpFalse as u8 }>,
) -> Option<bool> {
    let meta = frame.meta();
    if (meta.header_flags() & crate::bytecode::frame_bank::PROMOTED_GLOBALS) != 0 {
        return None;
    }
    let active = frame.active_ref().get();
    let tables = frame.tables();
    let cache = tables.global_cache_at(inst.global_cache_b());
    if !meta.can_fast_read_global(active, cache) {
        return None;
    }
    let right = tables.const_at(inst.const_c()).as_number()?;
    let left = cache.try_load_number(meta.realm())?;
    eval_number_compare(left, right, decode_binary_op(inst.flags()))
}

#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
pub(super) fn try_number_unary<'s>(
    regs: &mut RegWindow<'s, '_>,
    active: &ActiveFrameCache,
    dst: Reg<'s>,
    src: Reg<'s>,
    flags: u8,
) -> bool {
    let src_is_local = (flags & FLAG_UNARY_SRC_LOCAL) != 0;
    let assign_dst = (flags & FLAG_DST_ASSIGN_LOCAL) != 0;
    if (src_is_local && !active.fast_read_slot_hot(src.idx()))
        || (assign_dst && !active.fast_assign_slot_hot(dst.idx()))
    {
        return false;
    }
    let op = decode_unary_op(flags & FLAG_UNARY_OP_MASK);
    let ok = crate::bytecode::vm_props::eval_number_unary_into(regs, dst, src, op, src_is_local);
    if ok && assign_dst {
        crate::diagnostics::count!(authoritative_assign_local_hits);
    }
    ok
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
pub(super) fn try_fast_clear_local<'s, 'c>(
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

#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
pub(super) fn try_fast_to_property_key_for_access<'s>(
    regs: &mut RegWindow<'s, '_>,
    active: &ActiveFrameCache,
    dst: Reg<'s>,
    src: Reg<'s>,
    flags: u8,
) -> bool {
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

/// Zero-push tail-call router for pure in-segment general opcodes
/// (`IteratorStep`, `BindingBoundary`, `NewObjectLiteral`,
/// `NewObjectDataLiteral`, `NewArray`, `NewConstArray`, `Typeof`,
/// `ForInKeyIsEnumerable`, `GetIterator`, `IteratorClose`).
///
/// Takes 3 pointer-sized arguments by value (`regs`, `frame`, `inst`) so x86_64
/// SysV emits zero stack arguments, never takes `&mut regs`, and keeps `ctx`
/// out of this dispatch arm. Every hot arm tail-calls directly with zero
/// callee-saved register spills or panic calls in this router.
#[inline(never)]
pub(super) fn try_inline_general_op<'s, 'c>(
    mut regs: RegWindow<'s, '_>,
    frame: FrameRef<'s, 'c>,
    inst: NonTermInst<'s, 'c>,
) -> bool {
    let raw = inst.raw();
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
    let tables = frame.tables();
    let regs = regs.as_slice_mut(&tables);
    let realm = frame.realm();
    let reg_code = &frame.bytecode().reg_code;
    match raw.op {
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
    if (64..128).contains(&slot)
        && (((active.fast_read_locals >> 64) as u64) & (1_u64 << (slot - 64))) != 0
    {
        return Some(eval(&regs[slot]));
    }
    with_captured_local_ref(active, meta, slot, |val| Some(eval(val)))
}

/// Callback-free fast path for `LoadLocalOrUndefined` inside `run_frame_dispatch`.
#[inline(never)]
pub(super) fn try_load_local_or_undefined<'s, 'c>(
    mut regs: RegWindow<'s, '_>,
    frame: FrameRef<'s, 'c>,
    inst: NonTermInst<'s, 'c>,
) -> bool {
    let tables = frame.tables();
    let regs = regs.as_slice_mut(&tables);
    let active = frame.active_ref().get();
    let meta = frame.meta();
    let raw = inst.raw();
    let dst = raw.a;
    let slot = raw.b as usize;
    if slot < 128 && (active.authoritative_slots & (1_u128 << slot)) != 0 {
        if (active.local_init_mask & (1_u128 << slot)) != 0 {
            copy_reg_slot_fast(regs, dst as usize, slot);
        } else {
            clear_slot(&mut regs[dst as usize]);
        }
        return true;
    }
    if let Some(cell) = warm_captured_cell::<false>(active, meta, slot, true) {
        if cell.copy_value_into(&mut regs[dst as usize]) {
            return true;
        }
        clear_slot(&mut regs[dst as usize]);
        return true;
    }
    false
}

#[cfg(test)]
#[path = "inline_data_tests.rs"]
mod tests;
