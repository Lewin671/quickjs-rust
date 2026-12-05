//! Inline fast-path helpers for Stage 7.2 specialized binary and compare-jump
//! register ops (`Add`, `Sub`, `Mul`, `AddConst`, `StrictEqConst`,
//! `CmpLtJumpFalse`, `CmpConstStrictEqJumpFalse`).
//!
//! Each helper is `#[inline(always)]` in release builds so `Vm::dispatch` keeps
//! the exact inline fast path, and `#[inline(never)]` in debug builds so the
//! unoptimized `Vm::dispatch` frame stays small enough to preserve JS callback
//! recursion depth.

use super::frame_access::ActiveFrameCache;
use super::inline_data::{self, FrameMeta};
use crate::Value;
use crate::bytecode::frame_bank::{clear_slot, store_bool_slot, store_number_slot};
use crate::bytecode::reg_code::{
    FLAG_BIN_ASSIGN_DST, FLAG_BIN_LHS_LOCAL, FLAG_BIN_RHS_LOCAL, FLAG_CMP_LHS_LOCAL,
    FLAG_CMP_POP_FALLTHROUGH, FLAG_CMP_RHS_LOCAL,
};
use crate::bytecode::verified_code::{ConstIdx, RegIdx, VerifiedRegs, VerifiedTables};

#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
pub(super) fn try_add<'brand>(
    regs: &mut VerifiedRegs<'brand, '_>,
    active: &ActiveFrameCache,
    meta: &FrameMeta<'_>,
    dst: RegIdx<'brand>,
    lhs: RegIdx<'brand>,
    rhs: RegIdx<'brand>,
    flags: u8,
) -> bool {
    let assign_dst = (flags & FLAG_BIN_ASSIGN_DST) != 0;
    if active.fast_read_opt_two_hot(
        lhs.index(),
        (flags & FLAG_BIN_LHS_LOCAL) != 0,
        rhs.index(),
        (flags & FLAG_BIN_RHS_LOCAL) != 0,
    ) && (!assign_dst || active.fast_assign_slot_hot(dst.index()))
        && let (Value::Number(left), Value::Number(right)) = (regs.get(lhs), regs.get(rhs))
    {
        let result = *left + *right;
        store_number_slot(regs.get_mut(dst), result);
        if assign_dst {
            crate::diagnostics::count!(authoritative_assign_local_hits);
        }
        return true;
    }
    inline_data::try_binary_miss(
        regs.as_slice_mut(),
        active,
        meta,
        dst.raw(),
        lhs.raw(),
        rhs.raw(),
        flags,
    )
}

#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
pub(super) fn try_sub<'brand>(
    regs: &mut VerifiedRegs<'brand, '_>,
    active: &ActiveFrameCache,
    meta: &FrameMeta<'_>,
    dst: RegIdx<'brand>,
    lhs: RegIdx<'brand>,
    rhs: RegIdx<'brand>,
    flags: u8,
) -> bool {
    let assign_dst = (flags & FLAG_BIN_ASSIGN_DST) != 0;
    if active.fast_read_opt_two_hot(
        lhs.index(),
        (flags & FLAG_BIN_LHS_LOCAL) != 0,
        rhs.index(),
        (flags & FLAG_BIN_RHS_LOCAL) != 0,
    ) && (!assign_dst || active.fast_assign_slot_hot(dst.index()))
        && let (Value::Number(left), Value::Number(right)) = (regs.get(lhs), regs.get(rhs))
    {
        let result = *left - *right;
        store_number_slot(regs.get_mut(dst), result);
        if assign_dst {
            crate::diagnostics::count!(authoritative_assign_local_hits);
        }
        return true;
    }
    inline_data::try_binary_miss(
        regs.as_slice_mut(),
        active,
        meta,
        dst.raw(),
        lhs.raw(),
        rhs.raw(),
        flags,
    )
}

#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
pub(super) fn try_mul<'brand>(
    regs: &mut VerifiedRegs<'brand, '_>,
    active: &ActiveFrameCache,
    meta: &FrameMeta<'_>,
    dst: RegIdx<'brand>,
    lhs: RegIdx<'brand>,
    rhs: RegIdx<'brand>,
    flags: u8,
) -> bool {
    let assign_dst = (flags & FLAG_BIN_ASSIGN_DST) != 0;
    if active.fast_read_opt_two_hot(
        lhs.index(),
        (flags & FLAG_BIN_LHS_LOCAL) != 0,
        rhs.index(),
        (flags & FLAG_BIN_RHS_LOCAL) != 0,
    ) && (!assign_dst || active.fast_assign_slot_hot(dst.index()))
        && let (Value::Number(left), Value::Number(right)) = (regs.get(lhs), regs.get(rhs))
    {
        let result = *left * *right;
        store_number_slot(regs.get_mut(dst), result);
        if assign_dst {
            crate::diagnostics::count!(authoritative_assign_local_hits);
        }
        return true;
    }
    inline_data::try_binary_miss(
        regs.as_slice_mut(),
        active,
        meta,
        dst.raw(),
        lhs.raw(),
        rhs.raw(),
        flags,
    )
}

#[allow(clippy::too_many_arguments)]
#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
pub(super) fn try_add_const<'brand>(
    regs: &mut VerifiedRegs<'brand, '_>,
    active: &ActiveFrameCache,
    meta: &FrameMeta<'_>,
    tables: VerifiedTables<'brand, '_>,
    dst: RegIdx<'brand>,
    lhs: RegIdx<'brand>,
    constant: ConstIdx<'brand>,
    flags: u8,
) -> bool {
    let lhs_local = (flags & FLAG_BIN_LHS_LOCAL) != 0;
    let assign_dst = (flags & FLAG_BIN_ASSIGN_DST) != 0;
    if (!lhs_local || active.fast_read_slot_hot(lhs.index()))
        && (!assign_dst || active.fast_assign_slot_hot(dst.index()))
        && let (Value::Number(left), Value::Number(right)) =
            (regs.get(lhs), tables.constant(constant))
    {
        let result = *left + *right;
        store_number_slot(regs.get_mut(dst), result);
        if assign_dst {
            crate::diagnostics::count!(authoritative_assign_local_hits);
        }
        return true;
    }
    inline_data::try_binary_const_miss(
        regs.as_slice_mut(),
        active,
        meta,
        tables.constants_slice(),
        dst.raw(),
        lhs.raw(),
        constant.index(),
        flags,
    )
}

#[allow(clippy::too_many_arguments)]
#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
pub(super) fn try_strict_eq_const<'brand>(
    regs: &mut VerifiedRegs<'brand, '_>,
    active: &ActiveFrameCache,
    meta: &FrameMeta<'_>,
    tables: VerifiedTables<'brand, '_>,
    dst: RegIdx<'brand>,
    lhs: RegIdx<'brand>,
    constant: ConstIdx<'brand>,
    flags: u8,
) -> bool {
    let lhs_local = (flags & FLAG_BIN_LHS_LOCAL) != 0;
    let assign_dst = (flags & FLAG_BIN_ASSIGN_DST) != 0;
    if (!lhs_local || active.fast_read_slot_hot(lhs.index()))
        && (!assign_dst || active.fast_assign_slot_hot(dst.index()))
        && let Some(eq) = inline_data::try_strict_eq_fast(regs.get(lhs), tables.constant(constant))
    {
        if !lhs_local && dst != lhs {
            clear_slot(regs.get_mut(lhs));
        }
        store_bool_slot(regs.get_mut(dst), eq);
        if assign_dst {
            crate::diagnostics::count!(authoritative_assign_local_hits);
        }
        return true;
    }
    inline_data::try_binary_const_miss(
        regs.as_slice_mut(),
        active,
        meta,
        tables.constants_slice(),
        dst.raw(),
        lhs.raw(),
        constant.index(),
        flags,
    )
}

#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
pub(super) fn try_cmp_lt_jump_false<'brand>(
    regs: &mut VerifiedRegs<'brand, '_>,
    active: &ActiveFrameCache,
    meta: &FrameMeta<'_>,
    dst: RegIdx<'brand>,
    lhs: RegIdx<'brand>,
    rhs: RegIdx<'brand>,
    flags: u8,
) -> Option<bool> {
    if active.fast_read_opt_two_hot(
        lhs.index(),
        (flags & FLAG_CMP_LHS_LOCAL) != 0,
        rhs.index(),
        (flags & FLAG_CMP_RHS_LOCAL) != 0,
    ) && let (Value::Number(l), Value::Number(r)) = (regs.get(lhs), regs.get(rhs))
    {
        let cond = *l < *r;
        if !cond {
            store_bool_slot(regs.get_mut(dst), false);
            return Some(false);
        }
        if (flags & FLAG_CMP_POP_FALLTHROUGH) == 0 {
            store_bool_slot(regs.get_mut(dst), true);
        }
        return Some(true);
    }
    inline_data::try_compare_jump_false_general(
        regs.as_slice_mut(),
        active,
        meta,
        dst.raw(),
        lhs.raw(),
        rhs.raw(),
        flags,
    )
}

#[allow(clippy::too_many_arguments)]
#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
pub(super) fn try_cmp_const_strict_eq_jump_false<'brand>(
    regs: &mut VerifiedRegs<'brand, '_>,
    active: &ActiveFrameCache,
    meta: &FrameMeta<'_>,
    tables: VerifiedTables<'brand, '_>,
    dst: RegIdx<'brand>,
    lhs: RegIdx<'brand>,
    constant: ConstIdx<'brand>,
    flags: u8,
) -> Option<bool> {
    let lhs_local = (flags & FLAG_CMP_LHS_LOCAL) != 0;
    if (!lhs_local || active.fast_read_slot_hot(lhs.index()))
        && let Some(cond) =
            inline_data::try_strict_eq_fast(regs.get(lhs), tables.constant(constant))
    {
        let write_dst = !cond || (flags & FLAG_CMP_POP_FALLTHROUGH) == 0;
        if !lhs_local && (!write_dst || dst != lhs) {
            clear_slot(regs.get_mut(lhs));
        }
        if !cond {
            store_bool_slot(regs.get_mut(dst), false);
            return Some(false);
        }
        if write_dst {
            store_bool_slot(regs.get_mut(dst), true);
        }
        return Some(true);
    }
    inline_data::try_compare_const_jump_false_general(
        regs.as_slice_mut(),
        active,
        meta,
        tables.constants_slice(),
        dst.raw(),
        lhs.raw(),
        constant.index(),
        flags,
    )
}
