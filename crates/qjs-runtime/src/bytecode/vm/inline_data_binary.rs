//! Binary arithmetic and compare-jump inline and out-of-line fast paths for
//! `Vm::dispatch`.
//!
//! Child module of `inline_data`, keeping both `inline_data.rs` and
//! `inline_data_binary.rs` well under the file-size limit while preserving
//! Q5's exact cold/hot function placement and parameter signatures.

use super::super::frame_access::ActiveFrameCache;
use super::super::inline_compare::{
    eval_non_number_compare_inline, eval_number_compare, eval_number_compare_code,
};
use super::super::unchecked::{FrameRef, NonTermInst, OpInst, Reg, RegWindow, VerifiedTables};
use super::{
    FrameMeta, has_realm_slot_bit, read_captured_number_inline, try_assign_captured_value,
};
use crate::Value;
use crate::binding::BindingCell;
use crate::bytecode::frame_bank::{
    CLEAN_GLOBAL_SCRIPT, FAST_CAPTURED_CELLS, FAST_RECEIVED_INDEX_BITS, HAS_GLOBAL_ROOT,
    HAS_MODULE_IMPORTS, clear_slot, store_bool_slot, store_number_slot, store_slot,
};
use crate::bytecode::reg_code::{
    FLAG_BIN_ASSIGN_DST, FLAG_BIN_CONST_STATIC, FLAG_BIN_LHS_LOCAL, FLAG_BIN_OP_MASK,
    FLAG_BIN_RHS_LOCAL, FLAG_CMP_CONST_STATIC, FLAG_CMP_LHS_LOCAL, FLAG_CMP_OP_MASK,
    FLAG_CMP_POP_FALLTHROUGH, FLAG_CMP_RHS_LOCAL, FLAG_SPEC_BIN_STATIC, RegOp, decode_binary_op,
};
use qjs_ast::BinaryOp;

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
pub(in crate::bytecode::vm) fn try_binary_slow<'s, 'c>(
    mut regs: RegWindow<'s, '_>,
    frame: FrameRef<'s, 'c>,
    inst: NonTermInst<'s, 'c>,
) -> bool {
    let tables = frame.tables();
    let regs = regs.as_slice_mut(&tables);
    let active = frame.active_ref().get();
    let meta = frame.meta();
    let raw = inst.raw();
    if try_binary_slow_inline(regs, active, meta, raw.a, raw.b, raw.c, raw.flags) {
        return true;
    }
    try_binary_non_number_slow(
        regs,
        active,
        meta,
        inst.followed_by_compound_string_store(),
        raw.a,
        raw.b,
        raw.c,
        raw.flags,
    )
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

#[inline(never)]
pub(in crate::bytecode::vm) fn try_binary_const_slow<'s, 'c>(
    mut regs: RegWindow<'s, '_>,
    frame: FrameRef<'s, 'c>,
    inst: NonTermInst<'s, 'c>,
) -> bool {
    let tables = frame.tables();
    let regs = regs.as_slice_mut(&tables);
    let active = frame.active_ref().get();
    let meta = frame.meta();
    let raw = inst.raw();
    let flags = raw.flags & !FLAG_BIN_CONST_STATIC;
    if try_binary_const_slow_inline(
        regs,
        active,
        meta,
        tables.constants(),
        raw.a,
        raw.b,
        raw.c as usize,
        flags,
    ) {
        return true;
    }
    try_binary_const_non_number_slow(
        regs,
        active,
        meta,
        tables.constants(),
        inst.followed_by_compound_string_store(),
        raw.a,
        raw.b,
        raw.c as usize,
        flags,
    )
}

#[allow(clippy::too_many_arguments)]
#[inline(never)]
pub(in crate::bytecode::vm) fn try_non_number_binary_fast(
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
pub(in crate::bytecode::vm) fn try_binary_const_non_number(
    regs: &mut [Value],
    constants: &[Value],
    dst: u16,
    left_reg: u16,
    const_idx: usize,
    flags: u8,
) -> bool {
    let flags = flags & !FLAG_BIN_CONST_STATIC;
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
pub(in crate::bytecode::vm) fn try_strict_eq_fast(left: &Value, right: &Value) -> Option<bool> {
    Some(left.strict_eq(right))
}

/// Shared 3-pointer out-of-line miss handler for specialized `Add`/`Sub`/`Mul`
/// ops: handles `FAST_CAPTURED_CELLS` numeric reads into fast/temp destinations
/// as a tiny leaf path and tail-calls `try_binary_miss_cold` for everything else.
#[cold]
#[inline(never)]
pub(in crate::bytecode::vm) fn try_binary_miss<'s, 'c>(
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
        if raw.op == RegOp::Add
            && let Some(handled) = try_fast_string_concat_binary(
                regs,
                meta.header_flags(),
                inst.followed_by_compound_string_store(),
                raw.a,
                raw.b,
                raw.c,
                flags,
            )
        {
            return handled;
        }
        try_non_number_binary_fast(regs, raw.a, raw.b, raw.c, flags)
    } else if try_binary_slow_inline(regs, active, meta, raw.a, raw.b, raw.c, flags) {
        true
    } else {
        try_binary_non_number_slow(
            regs,
            active,
            meta,
            inst.followed_by_compound_string_store(),
            raw.a,
            raw.b,
            raw.c,
            flags,
        )
    }
}

/// Shared 3-pointer out-of-line miss handler for specialized
/// `AddConst`/`StrictEqConst` ops: keeps the `AddConst` lock-free
/// captured-cell numeric update inline on the fast miss path, delegating
/// everything else to `try_binary_const_miss_cold`.
#[inline(never)]
pub(in crate::bytecode::vm) fn try_binary_const_miss<'s, 'c>(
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
        if raw.op == RegOp::AddConst
            && let Some(handled) = try_fast_string_concat_const(
                regs,
                constants,
                meta.header_flags(),
                inst.followed_by_compound_string_store(),
                raw.a,
                raw.b,
                raw.c as usize,
                flags,
            )
        {
            return handled;
        }
        try_binary_const_non_number(regs, constants, raw.a, raw.b, raw.c as usize, flags)
    } else if try_binary_const_slow_inline(
        regs,
        active,
        meta,
        constants,
        raw.a,
        raw.b,
        raw.c as usize,
        flags,
    ) {
        true
    } else {
        try_binary_const_non_number_slow(
            regs,
            active,
            meta,
            constants,
            inst.followed_by_compound_string_store(),
            raw.a,
            raw.b,
            raw.c as usize,
            flags,
        )
    }
}

#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
pub(in crate::bytecode::vm) fn try_compare_jump_false<'s, 'c>(
    regs: &mut RegWindow<'s, '_>,
    frame: FrameRef<'s, 'c>,
    active: &ActiveFrameCache,
    inst: OpInst<'s, 'c, { RegOp::CompareJumpFalse as u8 }>,
    num_off: crate::value::DoubleOffset,
) -> Option<bool> {
    const HOT_LOCAL_CMP: u8 = FLAG_CMP_LHS_LOCAL | FLAG_CMP_RHS_LOCAL | FLAG_CMP_POP_FALLTHROUGH;
    const BOTH_LOCAL_CMP: u8 = FLAG_CMP_LHS_LOCAL | FLAG_CMP_RHS_LOCAL;
    let dst = inst.reg_a();
    let left_reg = inst.reg_b();
    let right_reg = inst.reg_c();
    let flags = inst.flags();
    if flags >= HOT_LOCAL_CMP {
        if active.fast_read_two_hot(left_reg.idx(), right_reg.idx())
            && let (Some(l), Some(r)) = (
                regs.get(left_reg).as_number_pinned(num_off),
                regs.get(right_reg).as_number_pinned(num_off),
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
            regs.get(left_reg).as_number_pinned(num_off),
            regs.get(right_reg).as_number_pinned(num_off),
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
    try_compare_jump_false_general(regs.reborrow(), frame, inst.as_non_term())
}

#[inline(never)]
pub(in crate::bytecode::vm) fn try_compare_jump_false_general<'s, 'c>(
    mut regs: RegWindow<'s, '_>,
    frame: FrameRef<'s, 'c>,
    inst: NonTermInst<'s, 'c>,
) -> Option<bool> {
    let tables = frame.tables();
    let regs = regs.as_slice_mut(&tables);
    let active = frame.active_ref().get();
    let meta = frame.meta();
    let inst = inst.raw();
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
    } else if let Some(cond) = try_compare_numbers_slow(
        regs, active, meta, left_reg, right_reg, lhs_local, rhs_local, op_code,
    ) {
        (cond, true)
    } else {
        try_compare_non_number_slow(
            regs, active, meta, left_reg, right_reg, lhs_local, rhs_local, op_code,
        )?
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

#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
pub(in crate::bytecode::vm) fn try_compare_const_jump_false<'s, 'c, const SLOW: bool>(
    regs: &mut RegWindow<'s, '_>,
    tables: &VerifiedTables<'s, 'c>,
    frame: FrameRef<'s, 'c>,
    active: &ActiveFrameCache,
    inst: OpInst<'s, 'c, { RegOp::CompareConstJumpFalse as u8 }>,
    num_off: crate::value::DoubleOffset,
) -> Option<bool> {
    let dst = inst.reg_a();
    let left_reg = inst.reg_b();
    let const_idx = inst.const_c();
    let flags = inst.flags();
    let pop_fallthrough = (flags & FLAG_CMP_POP_FALLTHROUGH) != 0;
    if pop_fallthrough {
        let lhs_local = (flags & FLAG_CMP_LHS_LOCAL) != 0;
        let lhs_ok = if !SLOW && (flags & FLAG_CMP_CONST_STATIC) != 0 {
            #[cfg(debug_assertions)]
            {
                active.debug_assert_segment_authority_intact();
                if lhs_local {
                    debug_assert!(active.debug_fast_read_slot(left_reg.idx()));
                }
            }
            true
        } else {
            super::super::cold_if_fast::<SLOW>();
            !lhs_local || active.fast_read_slot_hot(left_reg.idx())
        };
        if lhs_ok {
            let left = regs.get(left_reg);
            let right = tables.const_at(const_idx);
            let op_code = flags & FLAG_CMP_OP_MASK;
            if let (Some(l), Some(r)) = (
                left.as_number_pinned(num_off),
                right.as_number_pinned(num_off),
            ) {
                let cond = eval_number_compare_code(l, r, op_code)?;
                if !cond {
                    store_bool_slot(regs.get_mut(dst), false);
                }
                return Some(cond);
            }
        }
    }
    try_compare_const_jump_false_general(regs.reborrow(), frame, inst.as_non_term())
}

#[inline(never)]
pub(in crate::bytecode::vm) fn try_compare_const_jump_false_general<'s, 'c>(
    mut regs: RegWindow<'s, '_>,
    frame: FrameRef<'s, 'c>,
    inst: NonTermInst<'s, 'c>,
) -> Option<bool> {
    let tables = frame.tables();
    let regs = regs.as_slice_mut(&tables);
    let active = frame.active_ref().get();
    let meta = frame.meta();
    let constants = tables.constants();
    let raw = inst.raw();
    let dst = raw.a;
    let left_reg = raw.b;
    let const_idx = raw.c as usize;
    let flags = if raw.op == RegOp::CmpConstStrictEqJumpFalse {
        raw.flags & !crate::bytecode::reg_code::FLAG_SPEC_CMP_STATIC
    } else {
        raw.flags & !FLAG_CMP_CONST_STATIC
    };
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
    } else if let Some(cond) = try_compare_const_numbers_slow(
        regs,
        active,
        meta,
        constants,
        left_reg as usize,
        const_idx,
        op_code,
    ) {
        (cond, true)
    } else {
        try_compare_const_non_number_slow(
            regs, active, meta, constants, left_reg, lhs_local, const_idx, op_code,
        )?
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
pub(in crate::bytecode::vm) fn finish_num_bin_hot<'s>(
    regs: &mut RegWindow<'s, '_>,
    num_left: f64,
    num_op_code: u8,
    num_right: f64,
    num_dst: Reg<'s>,
    num_assign_dst: bool,
    num_off: crate::value::DoubleOffset,
) -> bool {
    if !crate::bytecode::vm_props::eval_number_binary_code_into_pinned(
        regs.get_mut(num_dst),
        num_left,
        num_op_code,
        num_right,
        num_off,
    ) {
        return false;
    }
    if num_assign_dst {
        crate::diagnostics::count!(authoritative_assign_local_hits);
    }
    true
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
        || ((64..128).contains(&lhs_slot) && (active.fast_read_locals & (1_u128 << lhs_slot)) != 0)
    {
        regs[lhs_slot].as_number()?
    } else {
        read_captured_number_inline(active, meta, lhs_slot)?
    };
    eval_number_compare_code(left, right, op_code)
}

#[inline(never)]
pub(in crate::bytecode::vm) fn try_compare_global_const_numbers<'s, 'c>(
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

/// Safe Phase-1 primitive string concatenation for `RegOp::Add` (`fast_ok`),
/// preserving Phase-2 `prepare_*_string_reuse` in-place buffer reuse whenever
/// a shared non-empty left string is headed for a compound assignment store.
#[allow(clippy::too_many_arguments)]
#[inline(never)]
fn try_fast_string_concat_binary(
    regs: &mut [Value],
    header_flags: u32,
    followed_by_compound_store: bool,
    dst: u16,
    left_reg: u16,
    right_reg: u16,
    flags: u8,
) -> Option<bool> {
    let left = &regs[left_reg as usize];
    let right = &regs[right_reg as usize];
    if !(left.is_string() || right.is_string())
        || !crate::bytecode::vm_string_append::is_appendable(left)
        || !crate::bytecode::vm_string_append::is_appendable(right)
    {
        return None;
    }
    let lhs_local = (flags & FLAG_BIN_LHS_LOCAL) != 0;
    let rhs_local = (flags & FLAG_BIN_RHS_LOCAL) != 0;
    let assign_dst = (flags & FLAG_BIN_ASSIGN_DST) != 0;
    let can_detach_fused_local = assign_dst
        && lhs_local
        && dst == left_reg
        && ((header_flags & HAS_GLOBAL_ROOT) == 0
            || (header_flags & crate::bytecode::frame_bank::PROMOTED_GLOBALS) != 0);
    if let crate::ValueView::String(left_str) = left.view()
        && left_str.len_units() > 0
        && !left_str.is_unique()
    {
        if assign_dst {
            if !can_detach_fused_local {
                return Some(false);
            }
        } else if followed_by_compound_store {
            return Some(false);
        }
    }
    let move_left = !lhs_local || can_detach_fused_local;
    let move_right = !rhs_local && left_reg != right_reg;
    let (left_val, right_val) = if left_reg == right_reg {
        let right_val = regs[right_reg as usize].clone();
        let left_val = if move_left {
            std::mem::replace(&mut regs[left_reg as usize], Value::undefined())
        } else {
            regs[left_reg as usize].clone()
        };
        (left_val, right_val)
    } else {
        let right_val = if move_right {
            std::mem::replace(&mut regs[right_reg as usize], Value::undefined())
        } else {
            regs[right_reg as usize].clone()
        };
        let left_val = if move_left {
            std::mem::replace(&mut regs[left_reg as usize], Value::undefined())
        } else {
            regs[left_reg as usize].clone()
        };
        (left_val, right_val)
    };
    match crate::bytecode::vm_string_append::concat_primitives(left_val, right_val) {
        Ok(value) => {
            if assign_dst {
                crate::diagnostics::count!(authoritative_assign_local_hits);
            }
            store_slot(&mut regs[dst as usize], value);
            Some(true)
        }
        Err((l, r)) => {
            if move_left {
                regs[left_reg as usize] = l;
            }
            if move_right {
                regs[right_reg as usize] = r;
            }
            Some(false)
        }
    }
}

/// Safe Phase-1 primitive string concatenation for `RegOp::AddConst` (`fast_ok`),
/// preserving Phase-2 compound buffer reuse whenever a shared non-empty left
/// string precedes a compound store or targets a global-root local.
#[allow(clippy::too_many_arguments)]
#[inline(never)]
fn try_fast_string_concat_const(
    regs: &mut [Value],
    constants: &[Value],
    header_flags: u32,
    followed_by_compound_store: bool,
    dst: u16,
    left_reg: u16,
    const_idx: usize,
    flags: u8,
) -> Option<bool> {
    let right = constants.get(const_idx)?;
    let left = &regs[left_reg as usize];
    if !(left.is_string() || right.is_string())
        || !crate::bytecode::vm_string_append::is_appendable(left)
        || !crate::bytecode::vm_string_append::is_appendable(right)
    {
        return None;
    }
    let lhs_local = (flags & FLAG_BIN_LHS_LOCAL) != 0;
    let assign_dst = (flags & FLAG_BIN_ASSIGN_DST) != 0;
    let can_detach_fused_local = assign_dst
        && lhs_local
        && dst == left_reg
        && ((header_flags & HAS_GLOBAL_ROOT) == 0
            || (header_flags & crate::bytecode::frame_bank::PROMOTED_GLOBALS) != 0);
    if let crate::ValueView::String(left_str) = left.view()
        && left_str.len_units() > 0
        && !left_str.is_unique()
    {
        if assign_dst {
            if !can_detach_fused_local {
                return Some(false);
            }
        } else if followed_by_compound_store {
            return Some(false);
        }
    }
    let move_left = !lhs_local || can_detach_fused_local;
    let left_val = if move_left {
        std::mem::replace(&mut regs[left_reg as usize], Value::undefined())
    } else {
        regs[left_reg as usize].clone()
    };
    let right_val = right.clone();
    match crate::bytecode::vm_string_append::concat_primitives(left_val, right_val) {
        Ok(value) => {
            if assign_dst {
                crate::diagnostics::count!(authoritative_assign_local_hits);
            }
            store_slot(&mut regs[dst as usize], value);
            Some(true)
        }
        Err((l, _r)) => {
            if move_left {
                regs[left_reg as usize] = l;
            }
            Some(false)
        }
    }
}

#[inline(always)]
fn read_slow_operand_value(
    regs: &[Value],
    active: &ActiveFrameCache,
    meta: FrameMeta<'_>,
    reg: u16,
    is_local: bool,
) -> Option<Value> {
    if !is_local || (reg < 128 && (active.fast_read_locals & (1_u128 << reg)) != 0) {
        return Some(crate::bytecode::vm_bindings::clone_local_value(
            &regs[reg as usize],
        ));
    }
    if let Some(val) = super::with_captured_local_ref(active, meta, reg as usize, |v| {
        Some(crate::bytecode::vm_bindings::clone_local_value(v))
    }) {
        return Some(val);
    }
    if (meta.header_flags() & HAS_GLOBAL_ROOT) != 0
        && meta.fast_global_guards(active)
        && let Some(Some(cache)) = meta
            .bytecode()
            .reg_code
            .local_global_caches
            .get(reg as usize)
    {
        let mut out = Value::undefined();
        if cache.try_load_into(meta.realm(), &mut out) {
            return Some(out);
        }
    }
    None
}

#[inline(always)]
fn write_slow_binary_dst(
    regs: &mut [Value],
    active: &ActiveFrameCache,
    meta: FrameMeta<'_>,
    dst: u16,
    assign_dst: bool,
    value: Value,
) -> Option<bool> {
    if !assign_dst {
        store_slot(&mut regs[dst as usize], value);
        return Some(true);
    }
    if dst < 128 && (active.fast_assign_locals & (1_u128 << dst)) != 0 {
        store_slot(&mut regs[dst as usize], value);
        crate::diagnostics::count!(authoritative_assign_local_hits);
        return Some(true);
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
            && let Some(cell) = owner.upvalues.get(usize::from(idx))
        {
            cell.replace_initialized_mutable(value);
            return Some(false);
        }
    }
    try_assign_captured_value(active, meta, dst_idx, value).then_some(false)
}

#[allow(clippy::too_many_arguments)]
#[cold]
#[inline(never)]
fn try_binary_non_number_slow(
    regs: &mut [Value],
    active: &ActiveFrameCache,
    meta: FrameMeta<'_>,
    followed_by_compound_store: bool,
    dst: u16,
    left_reg: u16,
    right_reg: u16,
    flags: u8,
) -> bool {
    let op = decode_binary_op(flags & FLAG_BIN_OP_MASK);
    let lhs_local = (flags & FLAG_BIN_LHS_LOCAL) != 0;
    let rhs_local = (flags & FLAG_BIN_RHS_LOCAL) != 0;
    let assign_dst = (flags & FLAG_BIN_ASSIGN_DST) != 0;
    let Some(left) = read_slow_operand_value(regs, active, meta, left_reg, lhs_local) else {
        return false;
    };
    if op == BinaryOp::Add
        && (assign_dst || followed_by_compound_store)
        && let crate::ValueView::String(left_str) = left.view()
        && left_str.len_units() > 0
        && !left_str.is_unique()
    {
        return false;
    }
    let Some(right) = read_slow_operand_value(regs, active, meta, right_reg, rhs_local) else {
        return false;
    };
    let Some(value) = crate::operations::eval_binary_without_env(&left, op, &right) else {
        return false;
    };
    let Some(wrote_reg) = write_slow_binary_dst(regs, active, meta, dst, assign_dst, value) else {
        return false;
    };
    if !rhs_local && (!wrote_reg || dst != right_reg) {
        clear_slot(&mut regs[right_reg as usize]);
    }
    if !lhs_local && (!wrote_reg || dst != left_reg) {
        clear_slot(&mut regs[left_reg as usize]);
    }
    true
}

#[allow(clippy::too_many_arguments)]
#[cold]
#[inline(never)]
fn try_binary_const_non_number_slow(
    regs: &mut [Value],
    active: &ActiveFrameCache,
    meta: FrameMeta<'_>,
    constants: &[Value],
    followed_by_compound_store: bool,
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
    let Some(left) = read_slow_operand_value(regs, active, meta, left_reg, lhs_local) else {
        return false;
    };
    if op == BinaryOp::Add
        && (assign_dst || followed_by_compound_store)
        && let crate::ValueView::String(left_str) = left.view()
        && left_str.len_units() > 0
        && !left_str.is_unique()
    {
        return false;
    }
    let Some(value) = crate::operations::eval_binary_without_env(&left, op, right) else {
        return false;
    };
    let Some(wrote_reg) = write_slow_binary_dst(regs, active, meta, dst, assign_dst, value) else {
        return false;
    };
    if !lhs_local && (!wrote_reg || dst != left_reg) {
        clear_slot(&mut regs[left_reg as usize]);
    }
    true
}

#[allow(clippy::too_many_arguments)]
#[cold]
#[inline(never)]
fn try_compare_non_number_slow(
    regs: &[Value],
    active: &ActiveFrameCache,
    meta: FrameMeta<'_>,
    left_reg: u16,
    right_reg: u16,
    lhs_local: bool,
    rhs_local: bool,
    op_code: u8,
) -> Option<(bool, bool)> {
    let left = read_slow_operand_value(regs, active, meta, left_reg, lhs_local)?;
    let right = read_slow_operand_value(regs, active, meta, right_reg, rhs_local)?;
    let cond = eval_non_number_compare_inline(&left, &right, op_code)?;
    Some((cond, false))
}

#[allow(clippy::too_many_arguments)]
#[cold]
#[inline(never)]
fn try_compare_const_non_number_slow(
    regs: &[Value],
    active: &ActiveFrameCache,
    meta: FrameMeta<'_>,
    constants: &[Value],
    left_reg: u16,
    lhs_local: bool,
    const_idx: usize,
    op_code: u8,
) -> Option<(bool, bool)> {
    let right = constants.get(const_idx)?;
    let left = read_slow_operand_value(regs, active, meta, left_reg, lhs_local)?;
    let cond = eval_non_number_compare_inline(&left, right, op_code)?;
    Some((cond, false))
}
