//! Inline fast-path helpers for Stage 7.2 specialized binary and compare-jump
//! register ops (`Add`, `Sub`, `Mul`, `AddConst`, `StrictEqConst`,
//! `CmpLtJumpFalse`, `CmpConstStrictEqJumpFalse`).
//!
//! Each helper is `#[inline(always)]` in release builds so `Vm::dispatch` keeps
//! the exact inline fast path using verifier-proven typed indices, and
//! `#[inline(never)]` in debug builds so the unoptimized `Vm::dispatch` frame
//! stays small enough to preserve JS callback recursion depth.

use super::frame_access::ActiveFrameCache;
use super::inline_data::{self, FrameMeta};
use super::unchecked::{OpInst, RegWindow, VerifiedTables};
use crate::Value;
use crate::bytecode::frame_bank::{clear_slot, store_bool_slot, store_number_slot};
use crate::bytecode::reg_code::{
    FLAG_BIN_ASSIGN_DST, FLAG_BIN_LHS_LOCAL, FLAG_BIN_RHS_LOCAL, FLAG_CMP_LHS_LOCAL,
    FLAG_CMP_POP_FALLTHROUGH, FLAG_CMP_RHS_LOCAL, FLAG_SPEC_BIN_STATIC, FLAG_SPEC_CMP_STATIC,
    RegInst, RegOp,
};

/// Shared out-of-line miss handler for specialized `Add`/`Sub`/`Mul` ops:
/// handles unflagged dynamic-authority numeric hits as well as non-number and
/// captured-local paths.
#[inline(never)]
fn try_binary_miss(
    regs: &mut [Value],
    active: &ActiveFrameCache,
    meta: FrameMeta<'_>,
    inst: &RegInst,
) -> bool {
    let flags = inst.flags & !FLAG_SPEC_BIN_STATIC;
    let lhs_local = (flags & FLAG_BIN_LHS_LOCAL) != 0;
    let rhs_local = (flags & FLAG_BIN_RHS_LOCAL) != 0;
    let assign_dst = (flags & FLAG_BIN_ASSIGN_DST) != 0;
    let fast_ok =
        active.fast_read_opt_two_hot(inst.b as usize, lhs_local, inst.c as usize, rhs_local)
            && (!assign_dst || active.fast_assign_slot_hot(inst.a as usize));
    if fast_ok {
        if let (Some(left), Some(right)) = (
            regs[inst.b as usize].as_number(),
            regs[inst.c as usize].as_number(),
        ) {
            let result = match inst.op {
                RegOp::Add => Some(left + right),
                RegOp::Sub => Some(left - right),
                RegOp::Mul => Some(left * right),
                _ => None,
            };
            if let Some(result) = result {
                store_number_slot(&mut regs[inst.a as usize], result);
                if assign_dst {
                    crate::diagnostics::count!(authoritative_assign_local_hits);
                }
                return true;
            }
        }
        inline_data::try_non_number_binary_fast(regs, inst.a, inst.b, inst.c, flags)
    } else {
        inline_data::try_binary_slow(regs, active, meta, inst.a, inst.b, inst.c, flags)
    }
}

/// Shared out-of-line miss handler for specialized `AddConst`/`StrictEqConst`
/// ops: handles unflagged dynamic-authority numeric hits as well as non-number
/// and captured-local paths.
#[inline(never)]
fn try_binary_const_miss(
    regs: &mut [Value],
    active: &ActiveFrameCache,
    meta: FrameMeta<'_>,
    constants: &[Value],
    inst: &RegInst,
) -> bool {
    let flags = inst.flags & !FLAG_SPEC_BIN_STATIC;
    let lhs_local = (flags & FLAG_BIN_LHS_LOCAL) != 0;
    let assign_dst = (flags & FLAG_BIN_ASSIGN_DST) != 0;
    let fast_ok = (!lhs_local || active.fast_read_slot_hot(inst.b as usize))
        && (!assign_dst || active.fast_assign_slot_hot(inst.a as usize));
    if fast_ok {
        if inst.op == RegOp::AddConst
            && let (Some(left), Some(right)) = (
                regs[inst.b as usize].as_number(),
                constants.get(inst.c as usize).and_then(Value::as_number),
            )
        {
            store_number_slot(&mut regs[inst.a as usize], left + right);
            if assign_dst {
                crate::diagnostics::count!(authoritative_assign_local_hits);
            }
            return true;
        }
        inline_data::try_binary_const_non_number(
            regs,
            constants,
            inst.a,
            inst.b,
            inst.c as usize,
            flags,
        )
    } else {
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
}

#[cfg(debug_assertions)]
#[inline]
fn debug_check_spec_bin(
    active: &ActiveFrameCache,
    dst: usize,
    lhs: usize,
    rhs: Option<usize>,
    flags: u8,
) {
    if (flags & FLAG_BIN_LHS_LOCAL) != 0 {
        debug_assert!(active.debug_fast_read_slot(lhs));
    }
    if let Some(r) = rhs
        && (flags & FLAG_BIN_RHS_LOCAL) != 0
    {
        debug_assert!(active.debug_fast_read_slot(r));
    }
    if (flags & FLAG_BIN_ASSIGN_DST) != 0 {
        debug_assert!(active.debug_fast_assign_slot(dst));
    }
}

#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
pub(super) fn try_add<'s, const SLOW: bool>(
    regs: &mut RegWindow<'s, '_>,
    tables: &VerifiedTables<'s, '_>,
    active: &ActiveFrameCache,
    meta: FrameMeta<'_>,
    inst: OpInst<'s, '_, { RegOp::Add as u8 }>,
) -> bool {
    let flags = inst.flags();
    let dst = inst.reg_a();
    let lhs = inst.reg_b();
    let rhs = inst.reg_c();
    let assign_dst = (flags & FLAG_BIN_ASSIGN_DST) != 0;
    let fast_ok = if !SLOW {
        if (flags & FLAG_SPEC_BIN_STATIC) != 0 {
            #[cfg(debug_assertions)]
            debug_check_spec_bin(active, dst.idx(), lhs.idx(), Some(rhs.idx()), flags);
            true
        } else {
            false
        }
    } else {
        active.fast_read_opt_two_hot(
            lhs.idx(),
            (flags & FLAG_BIN_LHS_LOCAL) != 0,
            rhs.idx(),
            (flags & FLAG_BIN_RHS_LOCAL) != 0,
        ) && (!assign_dst || active.fast_assign_slot_hot(dst.idx()))
    };
    if fast_ok
        && let (Some(left), Some(right)) = (regs.get(lhs).as_number(), regs.get(rhs).as_number())
    {
        let result = left + right;
        store_number_slot(regs.get_mut(dst), result);
        if assign_dst {
            crate::diagnostics::count!(authoritative_assign_local_hits);
        }
        return true;
    }
    try_binary_miss(regs.as_slice_mut(tables), active, meta, inst.raw())
}

#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
pub(super) fn try_sub<'s, const SLOW: bool>(
    regs: &mut RegWindow<'s, '_>,
    tables: &VerifiedTables<'s, '_>,
    active: &ActiveFrameCache,
    meta: FrameMeta<'_>,
    inst: OpInst<'s, '_, { RegOp::Sub as u8 }>,
) -> bool {
    let flags = inst.flags();
    let dst = inst.reg_a();
    let lhs = inst.reg_b();
    let rhs = inst.reg_c();
    let assign_dst = (flags & FLAG_BIN_ASSIGN_DST) != 0;
    let fast_ok = if !SLOW {
        if (flags & FLAG_SPEC_BIN_STATIC) != 0 {
            #[cfg(debug_assertions)]
            debug_check_spec_bin(active, dst.idx(), lhs.idx(), Some(rhs.idx()), flags);
            true
        } else {
            false
        }
    } else {
        active.fast_read_opt_two_hot(
            lhs.idx(),
            (flags & FLAG_BIN_LHS_LOCAL) != 0,
            rhs.idx(),
            (flags & FLAG_BIN_RHS_LOCAL) != 0,
        ) && (!assign_dst || active.fast_assign_slot_hot(dst.idx()))
    };
    if fast_ok
        && let (Some(left), Some(right)) = (regs.get(lhs).as_number(), regs.get(rhs).as_number())
    {
        let result = left - right;
        store_number_slot(regs.get_mut(dst), result);
        if assign_dst {
            crate::diagnostics::count!(authoritative_assign_local_hits);
        }
        return true;
    }
    try_binary_miss(regs.as_slice_mut(tables), active, meta, inst.raw())
}

#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
pub(super) fn try_mul<'s, const SLOW: bool>(
    regs: &mut RegWindow<'s, '_>,
    tables: &VerifiedTables<'s, '_>,
    active: &ActiveFrameCache,
    meta: FrameMeta<'_>,
    inst: OpInst<'s, '_, { RegOp::Mul as u8 }>,
) -> bool {
    let flags = inst.flags();
    let dst = inst.reg_a();
    let lhs = inst.reg_b();
    let rhs = inst.reg_c();
    let assign_dst = (flags & FLAG_BIN_ASSIGN_DST) != 0;
    let fast_ok = if !SLOW {
        if (flags & FLAG_SPEC_BIN_STATIC) != 0 {
            #[cfg(debug_assertions)]
            debug_check_spec_bin(active, dst.idx(), lhs.idx(), Some(rhs.idx()), flags);
            true
        } else {
            false
        }
    } else {
        active.fast_read_opt_two_hot(
            lhs.idx(),
            (flags & FLAG_BIN_LHS_LOCAL) != 0,
            rhs.idx(),
            (flags & FLAG_BIN_RHS_LOCAL) != 0,
        ) && (!assign_dst || active.fast_assign_slot_hot(dst.idx()))
    };
    if fast_ok
        && let (Some(left), Some(right)) = (regs.get(lhs).as_number(), regs.get(rhs).as_number())
    {
        let result = left * right;
        store_number_slot(regs.get_mut(dst), result);
        if assign_dst {
            crate::diagnostics::count!(authoritative_assign_local_hits);
        }
        return true;
    }
    try_binary_miss(regs.as_slice_mut(tables), active, meta, inst.raw())
}

#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
pub(super) fn try_add_const<'s, const SLOW: bool>(
    regs: &mut RegWindow<'s, '_>,
    tables: &VerifiedTables<'s, '_>,
    active: &ActiveFrameCache,
    meta: FrameMeta<'_>,
    constants: &[Value],
    inst: OpInst<'s, '_, { RegOp::AddConst as u8 }>,
) -> bool {
    let flags = inst.flags();
    let dst = inst.reg_a();
    let lhs = inst.reg_b();
    let const_idx = inst.const_c();
    let lhs_local = (flags & FLAG_BIN_LHS_LOCAL) != 0;
    let assign_dst = (flags & FLAG_BIN_ASSIGN_DST) != 0;
    let fast_ok = if !SLOW {
        if (flags & FLAG_SPEC_BIN_STATIC) != 0 {
            #[cfg(debug_assertions)]
            debug_check_spec_bin(active, dst.idx(), lhs.idx(), None, flags);
            true
        } else {
            false
        }
    } else {
        (!lhs_local || active.fast_read_slot_hot(lhs.idx()))
            && (!assign_dst || active.fast_assign_slot_hot(dst.idx()))
    };
    if fast_ok
        && let (Some(left), Some(right)) = (
            regs.get(lhs).as_number(),
            tables.const_at(const_idx).as_number(),
        )
    {
        let result = left + right;
        store_number_slot(regs.get_mut(dst), result);
        if assign_dst {
            crate::diagnostics::count!(authoritative_assign_local_hits);
        }
        return true;
    }
    try_binary_const_miss(
        regs.as_slice_mut(tables),
        active,
        meta,
        constants,
        inst.raw(),
    )
}

#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
pub(super) fn try_strict_eq_const<'s, const SLOW: bool>(
    regs: &mut RegWindow<'s, '_>,
    tables: &VerifiedTables<'s, '_>,
    active: &ActiveFrameCache,
    meta: FrameMeta<'_>,
    constants: &[Value],
    inst: OpInst<'s, '_, { RegOp::StrictEqConst as u8 }>,
) -> bool {
    let flags = inst.flags();
    let dst = inst.reg_a();
    let lhs = inst.reg_b();
    let const_idx = inst.const_c();
    let lhs_local = (flags & FLAG_BIN_LHS_LOCAL) != 0;
    let assign_dst = (flags & FLAG_BIN_ASSIGN_DST) != 0;
    let fast_ok = if !SLOW {
        if (flags & FLAG_SPEC_BIN_STATIC) != 0 {
            #[cfg(debug_assertions)]
            debug_check_spec_bin(active, dst.idx(), lhs.idx(), None, flags);
            true
        } else {
            false
        }
    } else {
        (!lhs_local || active.fast_read_slot_hot(lhs.idx()))
            && (!assign_dst || active.fast_assign_slot_hot(dst.idx()))
    };
    if fast_ok
        && let Some(eq) = inline_data::try_strict_eq_fast(regs.get(lhs), tables.const_at(const_idx))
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
    try_binary_const_miss(
        regs.as_slice_mut(tables),
        active,
        meta,
        constants,
        inst.raw(),
    )
}

#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
pub(super) fn try_cmp_lt_jump_false<'s, const SLOW: bool>(
    regs: &mut RegWindow<'s, '_>,
    tables: &VerifiedTables<'s, '_>,
    active: &ActiveFrameCache,
    meta: FrameMeta<'_>,
    inst: OpInst<'s, '_, { RegOp::CmpLtJumpFalse as u8 }>,
) -> Option<bool> {
    let flags = inst.flags();
    let dst = inst.reg_a();
    let lhs = inst.reg_b();
    let rhs = inst.reg_c();
    let fast_ok = if !SLOW {
        if (flags & FLAG_SPEC_CMP_STATIC) != 0 {
            if (flags & FLAG_CMP_LHS_LOCAL) != 0 {
                debug_assert!(active.debug_fast_read_slot(lhs.idx()));
            }
            if (flags & FLAG_CMP_RHS_LOCAL) != 0 {
                debug_assert!(active.debug_fast_read_slot(rhs.idx()));
            }
            true
        } else {
            false
        }
    } else {
        active.fast_read_opt_two_hot(
            lhs.idx(),
            (flags & FLAG_CMP_LHS_LOCAL) != 0,
            rhs.idx(),
            (flags & FLAG_CMP_RHS_LOCAL) != 0,
        )
    };
    if fast_ok && let (Some(l), Some(r)) = (regs.get(lhs).as_number(), regs.get(rhs).as_number()) {
        let cond = l < r;
        if !cond {
            store_bool_slot(regs.get_mut(dst), false);
            return Some(false);
        }
        if (flags & FLAG_CMP_POP_FALLTHROUGH) == 0 {
            store_bool_slot(regs.get_mut(dst), true);
        }
        return Some(true);
    }
    let raw = inst.raw();
    inline_data::try_compare_jump_false_general(
        regs.as_slice_mut(tables),
        active,
        meta,
        raw.a,
        raw.b,
        raw.c,
        flags & !FLAG_SPEC_CMP_STATIC,
    )
}

#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
pub(super) fn try_cmp_const_strict_eq_jump_false<'s, const SLOW: bool>(
    regs: &mut RegWindow<'s, '_>,
    tables: &VerifiedTables<'s, '_>,
    active: &ActiveFrameCache,
    meta: FrameMeta<'_>,
    constants: &[Value],
    inst: OpInst<'s, '_, { RegOp::CmpConstStrictEqJumpFalse as u8 }>,
) -> Option<bool> {
    let flags = inst.flags();
    let dst = inst.reg_a();
    let lhs = inst.reg_b();
    let const_idx = inst.const_c();
    let lhs_local = (flags & FLAG_CMP_LHS_LOCAL) != 0;
    let fast_ok = if !SLOW {
        if (flags & FLAG_SPEC_CMP_STATIC) != 0 {
            if lhs_local {
                debug_assert!(active.debug_fast_read_slot(lhs.idx()));
            }
            true
        } else {
            false
        }
    } else {
        !lhs_local || active.fast_read_slot_hot(lhs.idx())
    };
    if fast_ok
        && let Some(cond) =
            inline_data::try_strict_eq_fast(regs.get(lhs), tables.const_at(const_idx))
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
    let raw = inst.raw();
    inline_data::try_compare_const_jump_false_general(
        regs.as_slice_mut(tables),
        active,
        meta,
        constants,
        raw.a,
        raw.b,
        raw.c as usize,
        flags & !FLAG_SPEC_CMP_STATIC,
    )
}
