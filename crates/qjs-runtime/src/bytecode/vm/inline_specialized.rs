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
    FLAG_CMP_POP_FALLTHROUGH, FLAG_CMP_RHS_LOCAL, RegInst,
};

#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
pub(super) fn try_add(
    regs: &mut [Value],
    active: &ActiveFrameCache,
    meta: &FrameMeta<'_>,
    inst: &RegInst,
) -> bool {
    let flags = inst.flags;
    let lhs = inst.b as usize;
    let rhs = inst.c as usize;
    let assign_dst = (flags & FLAG_BIN_ASSIGN_DST) != 0;
    if active.fast_read_opt_two_hot(
        lhs,
        (flags & FLAG_BIN_LHS_LOCAL) != 0,
        rhs,
        (flags & FLAG_BIN_RHS_LOCAL) != 0,
    ) && (!assign_dst || active.fast_assign_slot_hot(inst.a as usize))
    {
        if let (Value::Number(left), Value::Number(right)) = (&regs[lhs], &regs[rhs]) {
            let result = *left + *right;
            store_number_slot(&mut regs[inst.a as usize], result);
            if assign_dst {
                crate::diagnostics::count!(authoritative_assign_local_hits);
            }
            return true;
        }
        return inline_data::try_non_number_binary_fast(regs, inst.a, inst.b, inst.c, flags);
    }
    inline_data::try_binary_slow(regs, active, meta, inst.a, inst.b, inst.c, flags)
}

#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
pub(super) fn try_sub(
    regs: &mut [Value],
    active: &ActiveFrameCache,
    meta: &FrameMeta<'_>,
    inst: &RegInst,
) -> bool {
    let flags = inst.flags;
    let lhs = inst.b as usize;
    let rhs = inst.c as usize;
    let assign_dst = (flags & FLAG_BIN_ASSIGN_DST) != 0;
    if active.fast_read_opt_two_hot(
        lhs,
        (flags & FLAG_BIN_LHS_LOCAL) != 0,
        rhs,
        (flags & FLAG_BIN_RHS_LOCAL) != 0,
    ) && (!assign_dst || active.fast_assign_slot_hot(inst.a as usize))
    {
        if let (Value::Number(left), Value::Number(right)) = (&regs[lhs], &regs[rhs]) {
            let result = *left - *right;
            store_number_slot(&mut regs[inst.a as usize], result);
            if assign_dst {
                crate::diagnostics::count!(authoritative_assign_local_hits);
            }
            return true;
        }
        return inline_data::try_non_number_binary_fast(regs, inst.a, inst.b, inst.c, flags);
    }
    inline_data::try_binary_slow(regs, active, meta, inst.a, inst.b, inst.c, flags)
}

#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
pub(super) fn try_mul(
    regs: &mut [Value],
    active: &ActiveFrameCache,
    meta: &FrameMeta<'_>,
    inst: &RegInst,
) -> bool {
    let flags = inst.flags;
    let lhs = inst.b as usize;
    let rhs = inst.c as usize;
    let assign_dst = (flags & FLAG_BIN_ASSIGN_DST) != 0;
    if active.fast_read_opt_two_hot(
        lhs,
        (flags & FLAG_BIN_LHS_LOCAL) != 0,
        rhs,
        (flags & FLAG_BIN_RHS_LOCAL) != 0,
    ) && (!assign_dst || active.fast_assign_slot_hot(inst.a as usize))
    {
        if let (Value::Number(left), Value::Number(right)) = (&regs[lhs], &regs[rhs]) {
            let result = *left * *right;
            store_number_slot(&mut regs[inst.a as usize], result);
            if assign_dst {
                crate::diagnostics::count!(authoritative_assign_local_hits);
            }
            return true;
        }
        return inline_data::try_non_number_binary_fast(regs, inst.a, inst.b, inst.c, flags);
    }
    inline_data::try_binary_slow(regs, active, meta, inst.a, inst.b, inst.c, flags)
}

#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
pub(super) fn try_add_const(
    regs: &mut [Value],
    active: &ActiveFrameCache,
    meta: &FrameMeta<'_>,
    constants: &[Value],
    inst: &RegInst,
) -> bool {
    let flags = inst.flags;
    let lhs_local = (flags & FLAG_BIN_LHS_LOCAL) != 0;
    let assign_dst = (flags & FLAG_BIN_ASSIGN_DST) != 0;
    if (!lhs_local || active.fast_read_slot_hot(inst.b as usize))
        && (!assign_dst || active.fast_assign_slot_hot(inst.a as usize))
    {
        if let (Value::Number(left), Some(Value::Number(right))) =
            (&regs[inst.b as usize], constants.get(inst.c as usize))
        {
            let result = *left + *right;
            store_number_slot(&mut regs[inst.a as usize], result);
            if assign_dst {
                crate::diagnostics::count!(authoritative_assign_local_hits);
            }
            return true;
        }
        return inline_data::try_binary_const_non_number(
            regs,
            constants,
            inst.a,
            inst.b,
            inst.c as usize,
            flags,
        );
    }
    inline_data::try_binary_const_slow(
        regs,
        active,
        meta,
        constants,
        inst.a,
        inst.b,
        inst.c as usize,
        flags,
    )
}

#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
pub(super) fn try_strict_eq_const(
    regs: &mut [Value],
    active: &ActiveFrameCache,
    meta: &FrameMeta<'_>,
    constants: &[Value],
    inst: &RegInst,
) -> bool {
    let flags = inst.flags;
    let lhs_local = (flags & FLAG_BIN_LHS_LOCAL) != 0;
    let assign_dst = (flags & FLAG_BIN_ASSIGN_DST) != 0;
    if (!lhs_local || active.fast_read_slot_hot(inst.b as usize))
        && (!assign_dst || active.fast_assign_slot_hot(inst.a as usize))
    {
        if let Some(right) = constants.get(inst.c as usize)
            && let Some(eq) = inline_data::try_strict_eq_fast(&regs[inst.b as usize], right)
        {
            if !lhs_local && inst.a != inst.b {
                clear_slot(&mut regs[inst.b as usize]);
            }
            store_bool_slot(&mut regs[inst.a as usize], eq);
            if assign_dst {
                crate::diagnostics::count!(authoritative_assign_local_hits);
            }
            return true;
        }
        return inline_data::try_binary_const_non_number(
            regs,
            constants,
            inst.a,
            inst.b,
            inst.c as usize,
            flags,
        );
    }
    inline_data::try_binary_const_slow(
        regs,
        active,
        meta,
        constants,
        inst.a,
        inst.b,
        inst.c as usize,
        flags,
    )
}

#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
pub(super) fn try_cmp_lt_jump_false(
    regs: &mut [Value],
    active: &ActiveFrameCache,
    meta: &FrameMeta<'_>,
    inst: &RegInst,
) -> Option<bool> {
    let flags = inst.flags;
    let lhs = inst.b as usize;
    let rhs = inst.c as usize;
    if active.fast_read_opt_two_hot(
        lhs,
        (flags & FLAG_CMP_LHS_LOCAL) != 0,
        rhs,
        (flags & FLAG_CMP_RHS_LOCAL) != 0,
    ) && let (Value::Number(l), Value::Number(r)) = (&regs[lhs], &regs[rhs])
    {
        let cond = *l < *r;
        if !cond {
            store_bool_slot(&mut regs[inst.a as usize], false);
            return Some(false);
        }
        if (flags & FLAG_CMP_POP_FALLTHROUGH) == 0 {
            store_bool_slot(&mut regs[inst.a as usize], true);
        }
        return Some(true);
    }
    inline_data::try_compare_jump_false_general(regs, active, meta, inst.a, inst.b, inst.c, flags)
}

#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
pub(super) fn try_cmp_const_strict_eq_jump_false(
    regs: &mut [Value],
    active: &ActiveFrameCache,
    meta: &FrameMeta<'_>,
    constants: &[Value],
    inst: &RegInst,
) -> Option<bool> {
    let flags = inst.flags;
    let lhs_local = (flags & FLAG_CMP_LHS_LOCAL) != 0;
    if (!lhs_local || active.fast_read_slot_hot(inst.b as usize))
        && let Some(right) = constants.get(inst.c as usize)
        && let Some(cond) = inline_data::try_strict_eq_fast(&regs[inst.b as usize], right)
    {
        let write_dst = !cond || (flags & FLAG_CMP_POP_FALLTHROUGH) == 0;
        if !lhs_local && (!write_dst || inst.a != inst.b) {
            clear_slot(&mut regs[inst.b as usize]);
        }
        if !cond {
            store_bool_slot(&mut regs[inst.a as usize], false);
            return Some(false);
        }
        if write_dst {
            store_bool_slot(&mut regs[inst.a as usize], true);
        }
        return Some(true);
    }
    inline_data::try_compare_const_jump_false_general(
        regs,
        active,
        meta,
        constants,
        inst.a,
        inst.b,
        inst.c as usize,
        flags,
    )
}
