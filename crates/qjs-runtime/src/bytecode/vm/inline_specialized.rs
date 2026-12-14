//! Inline fast-path helpers for Stage 7.2 specialized binary and compare-jump
//! register ops (`Add`, `Sub`, `Mul`, `AddConst`, `StrictEqConst`,
//! `CmpLtJumpFalse`, `CmpConstStrictEqJumpFalse`).
//!
//! Each helper is `#[inline(always)]` in release builds so `Vm::dispatch` keeps
//! the exact inline fast path using verifier-proven typed indices, and
//! `#[inline(never)]` in debug builds so the unoptimized `Vm::dispatch` frame
//! stays small enough to preserve JS callback recursion depth.

use super::cold_if_fast;
use super::frame_access::ActiveFrameCache;
use super::inline_data;
use super::unchecked::{FrameRef, OpInst, RegWindow, VerifiedTables};
use crate::bytecode::frame_bank::{clear_slot_cold, store_bool_slot, store_number_slot_pinned};
use crate::bytecode::reg_code::{
    FLAG_BIN_ASSIGN_DST, FLAG_BIN_LHS_LOCAL, FLAG_BIN_RHS_LOCAL, FLAG_CMP_LHS_LOCAL,
    FLAG_CMP_POP_FALLTHROUGH, FLAG_CMP_RHS_LOCAL, FLAG_SPEC_BIN_STATIC, FLAG_SPEC_CMP_STATIC,
    RegOp,
};

#[cfg(debug_assertions)]
#[inline]
fn debug_check_spec_bin(
    active: &ActiveFrameCache,
    dst: usize,
    lhs: usize,
    rhs: Option<usize>,
    flags: u8,
) {
    active.debug_assert_segment_authority_intact();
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
pub(super) fn try_add<'s, 'c, const SLOW: bool>(
    regs: &mut RegWindow<'s, '_>,
    frame: FrameRef<'s, 'c>,
    active: &ActiveFrameCache,
    inst: OpInst<'s, 'c, { RegOp::Add as u8 }>,
    num_off: crate::value::DoubleOffset,
) -> bool {
    let flags = inst.flags();
    let dst = inst.reg_a();
    let lhs = inst.reg_b();
    let rhs = inst.reg_c();
    let assign_dst = (flags & FLAG_BIN_ASSIGN_DST) != 0;
    let fast_ok = if !SLOW && (flags & FLAG_SPEC_BIN_STATIC) != 0 {
        #[cfg(debug_assertions)]
        debug_check_spec_bin(active, dst.idx(), lhs.idx(), Some(rhs.idx()), flags);
        true
    } else {
        cold_if_fast::<SLOW>();
        active.fast_read_opt_two_hot(
            lhs.idx(),
            (flags & FLAG_BIN_LHS_LOCAL) != 0,
            rhs.idx(),
            (flags & FLAG_BIN_RHS_LOCAL) != 0,
        ) && (!assign_dst || active.fast_assign_slot_hot(dst.idx()))
    };
    if fast_ok
        && let (Some(left), Some(right)) = (
            regs.get(lhs).as_number_pinned(num_off),
            regs.get(rhs).as_number_pinned(num_off),
        )
    {
        let result = left + right;
        store_number_slot_pinned(regs.get_mut(dst), result, num_off);
        if assign_dst {
            crate::diagnostics::count!(authoritative_assign_local_hits);
        }
        return true;
    }
    inline_data::try_binary_miss(regs.reborrow(), frame, inst.as_non_term())
}

#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
pub(super) fn try_sub<'s, 'c, const SLOW: bool>(
    regs: &mut RegWindow<'s, '_>,
    frame: FrameRef<'s, 'c>,
    active: &ActiveFrameCache,
    inst: OpInst<'s, 'c, { RegOp::Sub as u8 }>,
    num_off: crate::value::DoubleOffset,
) -> bool {
    let flags = inst.flags();
    let dst = inst.reg_a();
    let lhs = inst.reg_b();
    let rhs = inst.reg_c();
    let assign_dst = (flags & FLAG_BIN_ASSIGN_DST) != 0;
    let fast_ok = if !SLOW && (flags & FLAG_SPEC_BIN_STATIC) != 0 {
        #[cfg(debug_assertions)]
        debug_check_spec_bin(active, dst.idx(), lhs.idx(), Some(rhs.idx()), flags);
        true
    } else {
        cold_if_fast::<SLOW>();
        active.fast_read_opt_two_hot(
            lhs.idx(),
            (flags & FLAG_BIN_LHS_LOCAL) != 0,
            rhs.idx(),
            (flags & FLAG_BIN_RHS_LOCAL) != 0,
        ) && (!assign_dst || active.fast_assign_slot_hot(dst.idx()))
    };
    if fast_ok
        && let (Some(left), Some(right)) = (
            regs.get(lhs).as_number_pinned(num_off),
            regs.get(rhs).as_number_pinned(num_off),
        )
    {
        let result = left - right;
        store_number_slot_pinned(regs.get_mut(dst), result, num_off);
        if assign_dst {
            crate::diagnostics::count!(authoritative_assign_local_hits);
        }
        return true;
    }
    inline_data::try_binary_miss(regs.reborrow(), frame, inst.as_non_term())
}

#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
pub(super) fn try_mul<'s, 'c, const SLOW: bool>(
    regs: &mut RegWindow<'s, '_>,
    frame: FrameRef<'s, 'c>,
    active: &ActiveFrameCache,
    inst: OpInst<'s, 'c, { RegOp::Mul as u8 }>,
    num_off: crate::value::DoubleOffset,
) -> bool {
    let flags = inst.flags();
    let dst = inst.reg_a();
    let lhs = inst.reg_b();
    let rhs = inst.reg_c();
    let assign_dst = (flags & FLAG_BIN_ASSIGN_DST) != 0;
    let fast_ok = if !SLOW && (flags & FLAG_SPEC_BIN_STATIC) != 0 {
        #[cfg(debug_assertions)]
        debug_check_spec_bin(active, dst.idx(), lhs.idx(), Some(rhs.idx()), flags);
        true
    } else {
        cold_if_fast::<SLOW>();
        active.fast_read_opt_two_hot(
            lhs.idx(),
            (flags & FLAG_BIN_LHS_LOCAL) != 0,
            rhs.idx(),
            (flags & FLAG_BIN_RHS_LOCAL) != 0,
        ) && (!assign_dst || active.fast_assign_slot_hot(dst.idx()))
    };
    if fast_ok
        && let (Some(left), Some(right)) = (
            regs.get(lhs).as_number_pinned(num_off),
            regs.get(rhs).as_number_pinned(num_off),
        )
    {
        let result = left * right;
        store_number_slot_pinned(regs.get_mut(dst), result, num_off);
        if assign_dst {
            crate::diagnostics::count!(authoritative_assign_local_hits);
        }
        return true;
    }
    inline_data::try_binary_miss(regs.reborrow(), frame, inst.as_non_term())
}

#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
pub(super) fn try_add_const<'s, 'c, const SLOW: bool>(
    regs: &mut RegWindow<'s, '_>,
    tables: &VerifiedTables<'s, 'c>,
    frame: FrameRef<'s, 'c>,
    active: &ActiveFrameCache,
    inst: OpInst<'s, 'c, { RegOp::AddConst as u8 }>,
    num_off: crate::value::DoubleOffset,
) -> bool {
    let flags = inst.flags();
    let dst = inst.reg_a();
    let lhs = inst.reg_b();
    let const_idx = inst.const_c();
    let lhs_local = (flags & FLAG_BIN_LHS_LOCAL) != 0;
    let assign_dst = (flags & FLAG_BIN_ASSIGN_DST) != 0;
    let fast_ok = if !SLOW && (flags & FLAG_SPEC_BIN_STATIC) != 0 {
        #[cfg(debug_assertions)]
        debug_check_spec_bin(active, dst.idx(), lhs.idx(), None, flags);
        true
    } else {
        cold_if_fast::<SLOW>();
        (!lhs_local || active.fast_read_slot_hot(lhs.idx()))
            && (!assign_dst || active.fast_assign_slot_hot(dst.idx()))
    };
    if fast_ok
        && let (Some(left), Some(right)) = (
            regs.get(lhs).as_number_pinned(num_off),
            tables.const_at(const_idx).as_number_pinned(num_off),
        )
    {
        let result = left + right;
        store_number_slot_pinned(regs.get_mut(dst), result, num_off);
        if assign_dst {
            crate::diagnostics::count!(authoritative_assign_local_hits);
        }
        return true;
    }
    inline_data::try_binary_const_miss(regs.reborrow(), frame, inst.as_non_term())
}

#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
pub(super) fn try_strict_eq_const<'s, 'c, const SLOW: bool>(
    regs: &mut RegWindow<'s, '_>,
    tables: &VerifiedTables<'s, 'c>,
    frame: FrameRef<'s, 'c>,
    active: &ActiveFrameCache,
    inst: OpInst<'s, 'c, { RegOp::StrictEqConst as u8 }>,
) -> bool {
    let flags = inst.flags();
    let dst = inst.reg_a();
    let lhs = inst.reg_b();
    let const_idx = inst.const_c();
    let lhs_local = (flags & FLAG_BIN_LHS_LOCAL) != 0;
    let assign_dst = (flags & FLAG_BIN_ASSIGN_DST) != 0;
    let fast_ok = if !SLOW && (flags & FLAG_SPEC_BIN_STATIC) != 0 {
        #[cfg(debug_assertions)]
        debug_check_spec_bin(active, dst.idx(), lhs.idx(), None, flags);
        true
    } else {
        cold_if_fast::<SLOW>();
        (!lhs_local || active.fast_read_slot_hot(lhs.idx()))
            && (!assign_dst || active.fast_assign_slot_hot(dst.idx()))
    };
    if fast_ok
        && let Some(eq) = inline_data::try_strict_eq_fast(regs.get(lhs), tables.const_at(const_idx))
    {
        if !lhs_local && dst != lhs {
            clear_slot_cold(regs.get_mut(lhs));
        }
        if assign_dst {
            crate::diagnostics::count!(authoritative_assign_local_hits);
        }
        store_bool_slot(regs.get_mut(dst), eq);
        return true;
    }
    inline_data::try_binary_const_miss(regs.reborrow(), frame, inst.as_non_term())
}

#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
pub(super) fn try_cmp_lt_jump_false<'s, 'c, const SLOW: bool>(
    regs: &mut RegWindow<'s, '_>,
    frame: FrameRef<'s, 'c>,
    active: &ActiveFrameCache,
    inst: OpInst<'s, 'c, { RegOp::CmpLtJumpFalse as u8 }>,
    num_off: crate::value::DoubleOffset,
) -> Option<bool> {
    let flags = inst.flags();
    let dst = inst.reg_a();
    let lhs = inst.reg_b();
    let rhs = inst.reg_c();
    let fast_ok = if !SLOW && (flags & FLAG_SPEC_CMP_STATIC) != 0 {
        #[cfg(debug_assertions)]
        active.debug_assert_segment_authority_intact();
        if (flags & FLAG_CMP_LHS_LOCAL) != 0 {
            debug_assert!(active.debug_fast_read_slot(lhs.idx()));
        }
        if (flags & FLAG_CMP_RHS_LOCAL) != 0 {
            debug_assert!(active.debug_fast_read_slot(rhs.idx()));
        }
        true
    } else {
        cold_if_fast::<SLOW>();
        active.fast_read_opt_two_hot(
            lhs.idx(),
            (flags & FLAG_CMP_LHS_LOCAL) != 0,
            rhs.idx(),
            (flags & FLAG_CMP_RHS_LOCAL) != 0,
        )
    };
    if fast_ok
        && let (Some(l), Some(r)) = (
            regs.get(lhs).as_number_pinned(num_off),
            regs.get(rhs).as_number_pinned(num_off),
        )
    {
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
    inline_data::try_compare_jump_false_general(regs.reborrow(), frame, inst.as_non_term())
}

#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
pub(super) fn try_cmp_const_strict_eq_jump_false<'s, 'c, const SLOW: bool>(
    regs: &mut RegWindow<'s, '_>,
    tables: &VerifiedTables<'s, 'c>,
    frame: FrameRef<'s, 'c>,
    active: &ActiveFrameCache,
    inst: OpInst<'s, 'c, { RegOp::CmpConstStrictEqJumpFalse as u8 }>,
) -> Option<bool> {
    let flags = inst.flags();
    let dst = inst.reg_a();
    let lhs = inst.reg_b();
    let const_idx = inst.const_c();
    let lhs_local = (flags & FLAG_CMP_LHS_LOCAL) != 0;
    let fast_ok = if !SLOW && (flags & FLAG_SPEC_CMP_STATIC) != 0 {
        #[cfg(debug_assertions)]
        active.debug_assert_segment_authority_intact();
        if lhs_local {
            debug_assert!(active.debug_fast_read_slot(lhs.idx()));
        }
        true
    } else {
        cold_if_fast::<SLOW>();
        !lhs_local || active.fast_read_slot_hot(lhs.idx())
    };
    if fast_ok
        && let Some(cond) =
            inline_data::try_strict_eq_fast(regs.get(lhs), tables.const_at(const_idx))
    {
        let write_dst = !cond || (flags & FLAG_CMP_POP_FALLTHROUGH) == 0;
        if !lhs_local && (!write_dst || dst != lhs) {
            clear_slot_cold(regs.get_mut(lhs));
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
    inline_data::try_compare_const_jump_false_general(regs.reborrow(), frame, inst.as_non_term())
}
