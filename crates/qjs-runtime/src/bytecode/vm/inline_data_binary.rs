//! Out-of-line binary and comparison slow paths for `Vm::dispatch`.
//!
//! Owns the Tier B `#[inline(never)]` handlers invoked when a `Binary`,
//! `BinaryConst`, specialized binary, or compare-jump instruction misses the
//! hot numeric-register path. Every numeric fast path keeps its register
//! footprint untouched by delegating non-numeric captured operands to
//! `#[cold] #[inline(never)]` helpers.

use super::{
    ActiveFrameCache, FrameMeta, eval_number_compare_code, read_captured_number_inline,
    try_assign_captured_value, with_captured_local_ref,
};
use crate::Value;
use crate::bytecode::frame_bank::{clear_slot, store_bool_slot, store_slot};
use crate::bytecode::reg_code::{
    FLAG_BIN_ASSIGN_DST, FLAG_BIN_LHS_LOCAL, FLAG_BIN_OP_MASK, FLAG_BIN_RHS_LOCAL,
    FLAG_CMP_LHS_LOCAL, FLAG_CMP_OP_MASK, FLAG_CMP_POP_FALLTHROUGH, FLAG_CMP_RHS_LOCAL,
    FLAG_SPEC_BIN_STATIC, RegInst, decode_binary_op,
};

#[inline(always)]
fn is_unique_string(value: &Value) -> bool {
    matches!(value.view(), crate::ValueView::String(s) if s.is_unique())
}

#[inline(never)]
fn read_operand_value_slow(
    regs: &[Value],
    active: &ActiveFrameCache,
    meta: FrameMeta<'_>,
    slot: usize,
    is_local: bool,
) -> Option<Value> {
    if !is_local || (slot < 128 && (active.fast_read_locals & (1_u128 << slot)) != 0) {
        return Some(regs[slot].clone());
    }
    if slot < 128 {
        return with_captured_local_ref(active, meta, slot, |v| Some(v.clone()));
    }
    None
}

#[inline(always)]
fn pack_bin_args(dst: u16, left_reg: u16, right_reg: u16, flags: u8) -> u64 {
    u64::from(dst)
        | (u64::from(left_reg) << 16)
        | (u64::from(right_reg) << 32)
        | (u64::from(flags) << 48)
}

#[cold]
#[inline(never)]
fn try_binary_slow_non_number(
    regs: &mut [Value],
    active: &ActiveFrameCache,
    meta: FrameMeta<'_>,
    packed: u64,
) -> bool {
    let dst = packed as u16;
    let left_reg = (packed >> 16) as u16;
    let right_reg = (packed >> 32) as u16;
    let flags = (packed >> 48) as u8;
    let op = decode_binary_op(flags & FLAG_BIN_OP_MASK);
    let lhs_local = (flags & FLAG_BIN_LHS_LOCAL) != 0;
    let rhs_local = (flags & FLAG_BIN_RHS_LOCAL) != 0;
    let assign_dst = (flags & FLAG_BIN_ASSIGN_DST) != 0;
    // Let `op_binary` handle self-appending local strings so
    // `prepare_fused_local_string_reuse` can detach binding mirrors in-place.
    if op == qjs_ast::BinaryOp::Add && lhs_local && dst == left_reg {
        return false;
    }
    let Some(left) = read_operand_value_slow(regs, active, meta, left_reg as usize, lhs_local)
    else {
        return false;
    };
    let Some(right) = read_operand_value_slow(regs, active, meta, right_reg as usize, rhs_local)
    else {
        return false;
    };
    let Some(value) = crate::operations::eval_binary_without_env(&left, op, &right) else {
        return false;
    };
    let write_reg_in_place =
        !assign_dst || (dst < 128 && (active.fast_assign_locals & (1_u128 << dst)) != 0);
    if write_reg_in_place {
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
        return true;
    }
    if try_assign_captured_value(active, meta, dst as usize, value) {
        if !rhs_local && dst != right_reg {
            clear_slot(&mut regs[right_reg as usize]);
        }
        if !lhs_local && dst != left_reg {
            clear_slot(&mut regs[left_reg as usize]);
        }
        return true;
    }
    false
}

#[inline(always)]
fn read_binary_numbers_slow(
    regs: &[Value],
    active: &ActiveFrameCache,
    meta: FrameMeta<'_>,
    left_reg: u16,
    right_reg: u16,
    lhs_local: bool,
    rhs_local: bool,
) -> Option<(f64, f64)> {
    let left = if !lhs_local
        || active.fast_read_slot_hot(left_reg as usize)
        || ((64..128).contains(&left_reg) && (active.fast_read_locals & (1_u128 << left_reg)) != 0)
    {
        regs[left_reg as usize].as_number()?
    } else if left_reg < 128 {
        read_captured_number_inline(active, meta, left_reg as usize)?
    } else {
        return None;
    };
    let right = if !rhs_local
        || active.fast_read_slot_hot(right_reg as usize)
        || ((64..128).contains(&right_reg)
            && (active.fast_read_locals & (1_u128 << right_reg)) != 0)
    {
        regs[right_reg as usize].as_number()?
    } else if right_reg < 128 {
        read_captured_number_inline(active, meta, right_reg as usize)?
    } else {
        return None;
    };
    Some((left, right))
}

#[allow(clippy::too_many_arguments)]
#[inline(never)]
pub(in super::super) fn try_binary_slow(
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
    let Some((left, right)) = read_binary_numbers_slow(
        regs, active, meta, left_reg, right_reg, lhs_local, rhs_local,
    ) else {
        if (lhs_local && left_reg >= 128) || (rhs_local && right_reg >= 128) {
            return false;
        }
        return try_binary_slow_non_number(
            regs,
            active,
            meta,
            pack_bin_args(dst, left_reg, right_reg, flags),
        );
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

#[cold]
#[inline(never)]
fn try_binary_const_slow_non_number(
    regs: &mut [Value],
    active: &ActiveFrameCache,
    meta: FrameMeta<'_>,
    packed: u64,
    const_idx: usize,
) -> bool {
    let dst = packed as u16;
    let left_reg = (packed >> 16) as u16;
    let flags = (packed >> 48) as u8;
    let op = decode_binary_op(flags & FLAG_BIN_OP_MASK);
    let lhs_local = (flags & FLAG_BIN_LHS_LOCAL) != 0;
    let assign_dst = (flags & FLAG_BIN_ASSIGN_DST) != 0;
    if op == qjs_ast::BinaryOp::Add && lhs_local && dst == left_reg {
        return false;
    }
    let Some(right) = meta.bytecode().constants().get(const_idx) else {
        return false;
    };
    let Some(left) = read_operand_value_slow(regs, active, meta, left_reg as usize, lhs_local)
    else {
        return false;
    };
    let Some(value) = crate::operations::eval_binary_without_env(&left, op, right) else {
        return false;
    };
    let write_reg_in_place =
        !assign_dst || (dst < 128 && (active.fast_assign_locals & (1_u128 << dst)) != 0);
    if write_reg_in_place {
        if !lhs_local && dst != left_reg {
            clear_slot(&mut regs[left_reg as usize]);
        }
        if assign_dst {
            crate::diagnostics::count!(authoritative_assign_local_hits);
        }
        store_slot(&mut regs[dst as usize], value);
        return true;
    }
    if try_assign_captured_value(active, meta, dst as usize, value) {
        if !lhs_local && dst != left_reg {
            clear_slot(&mut regs[left_reg as usize]);
        }
        return true;
    }
    false
}

#[inline(always)]
fn read_binary_const_numbers_slow(
    regs: &[Value],
    active: &ActiveFrameCache,
    meta: FrameMeta<'_>,
    constants: &[Value],
    left_reg: u16,
    const_idx: usize,
    lhs_local: bool,
) -> Option<(f64, f64)> {
    let right = constants.get(const_idx).and_then(crate::Value::as_number)?;
    let left = if !lhs_local
        || (left_reg < 128 && (active.fast_read_locals & (1_u128 << left_reg)) != 0)
    {
        regs[left_reg as usize].as_number()?
    } else if left_reg < 128 {
        read_captured_number_inline(active, meta, left_reg as usize)?
    } else {
        return None;
    };
    Some((left, right))
}

#[allow(clippy::too_many_arguments)]
#[inline(never)]
pub(in super::super) fn try_binary_const_slow(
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
    let Some((left, right)) = read_binary_const_numbers_slow(
        regs, active, meta, constants, left_reg, const_idx, lhs_local,
    ) else {
        if lhs_local && left_reg >= 128 {
            return false;
        }
        return try_binary_const_slow_non_number(
            regs,
            active,
            meta,
            pack_bin_args(dst, left_reg, 0, flags),
            const_idx,
        );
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
        return try_assign_captured_value(active, meta, dst as usize, value);
    }
    store_slot(&mut regs[dst as usize], value);
    true
}

#[allow(clippy::too_many_arguments)]
#[inline(never)]
pub(in super::super) fn try_non_number_binary_fast(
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
    if op == qjs_ast::BinaryOp::Add && dst == left_reg && regs[left_reg as usize].is_string() {
        if left_reg != right_reg && is_unique_string(&regs[left_reg as usize]) {
            let left = std::mem::replace(&mut regs[left_reg as usize], Value::undefined());
            let right = if !rhs_local {
                std::mem::replace(&mut regs[right_reg as usize], Value::undefined())
            } else {
                regs[right_reg as usize].clone()
            };
            match crate::bytecode::concat_primitives(left, right) {
                Ok(value) => {
                    if assign_dst {
                        crate::diagnostics::count!(authoritative_assign_local_hits);
                    }
                    store_slot(&mut regs[dst as usize], value);
                    return true;
                }
                Err((left, right)) => {
                    regs[left_reg as usize] = left;
                    if !rhs_local {
                        regs[right_reg as usize] = right;
                    }
                    return false;
                }
            }
        }
        return false;
    }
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
pub(in super::super) fn try_binary_const_non_number(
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
    if op == qjs_ast::BinaryOp::Add && dst == left_reg && regs[left_reg as usize].is_string() {
        if is_unique_string(&regs[left_reg as usize]) {
            let left = std::mem::replace(&mut regs[left_reg as usize], Value::undefined());
            match crate::bytecode::concat_primitives(left, right.clone()) {
                Ok(value) => {
                    if assign_dst {
                        crate::diagnostics::count!(authoritative_assign_local_hits);
                    }
                    store_slot(&mut regs[dst as usize], value);
                    return true;
                }
                Err((left, _)) => {
                    regs[left_reg as usize] = left;
                    return false;
                }
            }
        }
        return false;
    }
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

/// Shared out-of-line miss handler for specialized `Add`/`Sub`/`Mul` ops:
/// delegates directly to `try_non_number_binary_fast` / `try_binary_slow`
/// (and returns `false` to fall back to `op_binary`).
#[inline(never)]
pub(in super::super) fn try_binary_miss(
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
        try_non_number_binary_fast(regs, inst.a, inst.b, inst.c, flags)
    } else {
        try_binary_slow(regs, active, meta, inst.a, inst.b, inst.c, flags)
    }
}

/// Shared out-of-line miss handler for specialized `AddConst`/`StrictEqConst`
/// ops: delegates directly to `try_binary_const_non_number` /
/// `try_binary_const_slow` (and returns `false` to fall back to
/// `op_binary_const`).
#[inline(never)]
pub(in super::super) fn try_binary_const_miss(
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
        try_binary_const_non_number(regs, constants, inst.a, inst.b, inst.c as usize, flags)
    } else {
        try_binary_const_slow(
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

#[inline(never)]
fn eval_non_number_compare_values(
    left: &Value,
    right: &Value,
    op: qjs_ast::BinaryOp,
) -> Option<bool> {
    match (crate::operations::eval_binary_without_env(left, op, right)?).into_owned() {
        crate::ValueOwned::Boolean(cond) => Some(cond),
        _ => None,
    }
}

#[inline(always)]
fn eval_non_number_compare_inline(left: &Value, right: &Value, op_code: u8) -> Option<bool> {
    match op_code {
        // StrictEq (10) / StrictNe (12)
        10 | 12 => {
            let eq = left.strict_eq(right);
            Some(if op_code == 10 { eq } else { !eq })
        }
        // Eq (9) / Ne (11)
        9 | 11 => {
            let eq = match (left.view(), right.view()) {
                // Symbols are Value::Object internally; symbol == Object(sym) must run ToPrimitive.
                (crate::ValueView::Object(l), crate::ValueView::Object(r))
                    if crate::symbol::is_symbol_primitive(l)
                        == crate::symbol::is_symbol_primitive(r) =>
                {
                    l.ptr_eq(r)
                }
                (crate::ValueView::Array(l), crate::ValueView::Array(r)) => l.ptr_eq(r),
                (crate::ValueView::Function(l), crate::ValueView::Function(r)) => l.ptr_eq(r),
                (
                    crate::ValueView::Null | crate::ValueView::Undefined,
                    crate::ValueView::Null | crate::ValueView::Undefined,
                ) => true,
                (crate::ValueView::Boolean(l), crate::ValueView::Boolean(r)) => l == r,
                (
                    crate::ValueView::Null | crate::ValueView::Undefined,
                    crate::ValueView::Number(_)
                    | crate::ValueView::Boolean(_)
                    | crate::ValueView::String(_)
                    | crate::ValueView::BigInt(_)
                    | crate::ValueView::Object(_)
                    | crate::ValueView::Array(_)
                    | crate::ValueView::Map(_)
                    | crate::ValueView::Set(_)
                    | crate::ValueView::Proxy(_),
                )
                | (
                    crate::ValueView::Number(_)
                    | crate::ValueView::Boolean(_)
                    | crate::ValueView::String(_)
                    | crate::ValueView::BigInt(_)
                    | crate::ValueView::Object(_)
                    | crate::ValueView::Array(_)
                    | crate::ValueView::Map(_)
                    | crate::ValueView::Set(_)
                    | crate::ValueView::Proxy(_),
                    crate::ValueView::Null | crate::ValueView::Undefined,
                ) => false,
                _ => return eval_non_number_compare_values(left, right, decode_binary_op(op_code)),
            };
            Some(if op_code == 9 { eq } else { !eq })
        }
        _ => eval_non_number_compare_values(left, right, decode_binary_op(op_code)),
    }
}

#[allow(clippy::too_many_arguments)]
#[inline(never)]
pub(in super::super) fn try_compare_jump_false_general(
    regs: &mut [Value],
    active: &ActiveFrameCache,
    meta: FrameMeta<'_>,
    dst: u16,
    left_reg: u16,
    right_reg: u16,
    flags: u8,
) -> Option<bool> {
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
    } else {
        try_compare_slow_with_fallback(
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

#[allow(clippy::too_many_arguments)]
#[inline(never)]
pub(in super::super) fn try_compare_const_jump_false_general(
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
    } else {
        try_compare_const_slow_with_fallback(
            regs,
            active,
            meta,
            constants,
            left_reg as usize,
            const_idx,
            op_code,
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
#[inline(never)]
fn try_compare_slow_with_fallback(
    regs: &[Value],
    active: &ActiveFrameCache,
    meta: FrameMeta<'_>,
    left_reg: u16,
    right_reg: u16,
    lhs_local: bool,
    rhs_local: bool,
    op_code: u8,
) -> Option<(bool, bool)> {
    if let Some((left, right)) = read_binary_numbers_slow(
        regs, active, meta, left_reg, right_reg, lhs_local, rhs_local,
    ) {
        return Some((eval_number_compare_code(left, right, op_code)?, true));
    }
    let packed = pack_bin_args(
        0,
        left_reg,
        right_reg,
        (op_code & FLAG_CMP_OP_MASK)
            | if lhs_local { FLAG_CMP_LHS_LOCAL } else { 0 }
            | if rhs_local { FLAG_CMP_RHS_LOCAL } else { 0 },
    );
    Some((
        try_compare_non_number_slow(regs, active, meta, packed)?,
        false,
    ))
}

#[cold]
#[inline(never)]
fn try_compare_non_number_slow(
    regs: &[Value],
    active: &ActiveFrameCache,
    meta: FrameMeta<'_>,
    packed: u64,
) -> Option<bool> {
    let left_reg = (packed >> 16) as u16;
    let right_reg = (packed >> 32) as u16;
    let flags = (packed >> 48) as u8;
    let op_code = flags & FLAG_CMP_OP_MASK;
    let lhs_local = (flags & FLAG_CMP_LHS_LOCAL) != 0;
    let rhs_local = (flags & FLAG_CMP_RHS_LOCAL) != 0;
    let left = read_operand_value_slow(regs, active, meta, left_reg as usize, lhs_local)?;
    let right = read_operand_value_slow(regs, active, meta, right_reg as usize, rhs_local)?;
    eval_non_number_compare_inline(&left, &right, op_code)
}

#[inline(always)]
fn try_compare_const_slow_with_fallback(
    regs: &[Value],
    active: &ActiveFrameCache,
    meta: FrameMeta<'_>,
    constants: &[Value],
    lhs_slot: usize,
    const_idx: usize,
    op_code: u8,
) -> Option<(bool, bool)> {
    if let Some(right) = constants.get(const_idx).and_then(crate::Value::as_number) {
        let left = if active.fast_read_slot_hot(lhs_slot)
            || (lhs_slot >= 64 && (active.fast_read_locals & (1_u128 << lhs_slot)) != 0)
        {
            regs[lhs_slot].as_number()
        } else {
            read_captured_number_inline(active, meta, lhs_slot)
        };
        if let Some(left) = left {
            return Some((eval_number_compare_code(left, right, op_code)?, true));
        }
    }
    Some((
        try_compare_const_non_number_slow(
            regs,
            active,
            meta,
            pack_bin_args(0, lhs_slot as u16, 0, op_code),
            const_idx,
        )?,
        false,
    ))
}

#[cold]
#[inline(never)]
fn try_compare_const_non_number_slow(
    regs: &[Value],
    active: &ActiveFrameCache,
    meta: FrameMeta<'_>,
    packed: u64,
    const_idx: usize,
) -> Option<bool> {
    let lhs_slot = ((packed >> 16) as u16) as usize;
    let op_code = (packed >> 48) as u8;
    let right = meta.bytecode().constants().get(const_idx)?;
    let left = read_operand_value_slow(regs, active, meta, lhs_slot, true)?;
    eval_non_number_compare_inline(&left, right, op_code)
}
