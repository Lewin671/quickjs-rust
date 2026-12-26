//! Pure-argument global `Math.<op>` fusion onto
//! `RegOp::CallResolvedGuardedMathUnary` (`FUSED_GLOBAL_MATH_BIT`).
//!
//! Separated from `operand_resolve.rs` to keep both files well under the
//! repository file-size limit.

use crate::binding::ScopeId;
use crate::bytecode::ir::Op;
use crate::bytecode::reg_code::{
    FLAG_FUSED_MATH_ARG0_CONST, FLAG_FUSED_MATH_ARG1_CONST, FUSED_GLOBAL_MATH_BIT,
    FUSED_GLOBAL_MATH_CACHE_MASK, FUSED_GLOBAL_MATH_OP_SHIFT, FusedMathOp, GuardedMathBinaryOp,
    NO_REG, RegInst, RegOp,
};

use super::operand_resolve::{Lowerer, VirtualOp, take_op};
use super::{PC_HARD_BARRIER, PC_PINNED, PC_REF_EVENT};

/// Handles `Op::Dup + Op::GetPropNamed` lowering: tries pure-argument fused
/// global `Math.<op>` first, then falls through to `GetThisMethodNamed` /
/// `GetMethodNamed` fusion.
#[inline(never)]
#[allow(clippy::too_many_arguments)]
pub(super) fn try_lower_dup_get_prop_named(
    lowerer: &mut Lowerer<'_>,
    pc: usize,
    cur_init: u128,
    code: &mut [Op],
    pc_flags: &[u8],
    pc_start: &mut [usize],
    scope: ScopeId,
) -> Option<usize> {
    if let Some(step) =
        try_lower_fused_global_math(lowerer, pc, cur_init, code, pc_flags, pc_start, scope)
    {
        return Some(step);
    }
    let len = code.len();
    if pc + 1 >= len
        || (pc_flags[pc + 1] & (PC_PINNED | PC_HARD_BARRIER)) != 0
        || !matches!(
            &code[pc + 1],
            Op::GetPropNamed { cache, .. } if cache.local_slot().is_none()
        )
    {
        return None;
    }
    let Op::GetPropNamed { key, name, cache } = take_op(&mut code[pc + 1]) else {
        unreachable!();
    };
    let top = lowerer.vstack.pop().expect("Dup operand");
    lowerer.prepare_effect_below(lowerer.vstack.len(), scope);
    let base_d = lowerer.vstack.len();
    let math_bin_op = matches!(&top, VirtualOp::Global { name } if name == "Math")
        .then(|| GuardedMathBinaryOp::from_name(&key))
        .flatten();
    let site_idx = lowerer.intern_named_get(key, name, cache);
    match top {
        VirtualOp::This { .. } => {
            let dst = lowerer.temp(base_d);
            lowerer.emit(
                RegInst::op_a_imm(RegOp::GetThisMethodNamed, dst, site_idx),
                scope,
            );
            lowerer.vstack.push(VirtualOp::Reg { reg: dst });
            lowerer.vstack.push(VirtualOp::Reg { reg: dst + 1 });
        }
        VirtualOp::Local {
            slot,
            fast_local: true,
            ..
        } => {
            let dst = lowerer.temp(base_d);
            lowerer.emit(
                RegInst::full(RegOp::GetMethodNamed, 0, dst, NO_REG, slot, site_idx),
                scope,
            );
            lowerer.vstack.push(VirtualOp::Reg { reg: dst });
            lowerer.vstack.push(VirtualOp::Reg { reg: dst + 1 });
        }
        other => {
            let recv_reg = lowerer.temp(base_d);
            lowerer.materialize_value(other, recv_reg, scope);
            let callee_reg = lowerer.temp(base_d + 1);
            lowerer.emit(
                RegInst::full(
                    RegOp::GetMethodNamed,
                    0,
                    callee_reg,
                    recv_reg,
                    NO_REG,
                    site_idx,
                ),
                scope,
            );
            lowerer.vstack.push(VirtualOp::Reg { reg: recv_reg });
            lowerer.vstack.push(VirtualOp::Reg { reg: callee_reg });
            if let Some(op) = math_bin_op {
                lowerer.pending_math_binary.push((base_d, op));
            }
        }
    }
    pc_start[pc + 1] = lowerer.insts.len();
    Some(2)
}

/// Attempts to fuse `VirtualOp::Global("Math")`, `Op::Dup`, `Op::GetPropNamed`,
/// `1..=2` pure (`LoadLocal` fast stable | `LoadConst`) arguments, and
/// `Op::CallResolvedGuardedMathUnary` / `Op::CallResolved(arity)` (with an
/// optional trailing `Op::Pop`) into a single
/// `RegOp::CallResolvedGuardedMathUnary` instruction with
/// [`FUSED_GLOBAL_MATH_BIT`] set.
///
/// Never fuses across any potentially effectful or throwing operand (e.g.
/// `Op::Binary`, `Op::GetProp`, or non-stable/TDZ local), preserving 100%
/// ECMA-262 `ReferenceError`, getter, and `valueOf()` ordering.
#[inline(never)]
#[allow(clippy::too_many_arguments)]
pub(super) fn try_lower_fused_global_math(
    lowerer: &mut Lowerer<'_>,
    pc: usize,
    cur_init: u128,
    code: &[Op],
    pc_flags: &[u8],
    pc_start: &mut [usize],
    scope: ScopeId,
) -> Option<usize> {
    let len = code.len();
    const ANY_FLAG: u8 = PC_PINNED | PC_HARD_BARRIER | PC_REF_EVENT;
    if pc + 3 >= len || (pc_flags[pc + 1] & ANY_FLAG) != 0 {
        return None;
    }
    if !matches!(lowerer.vstack.last(), Some(VirtualOp::Global { name }) if name == "Math") {
        return None;
    }
    let math_op = match &code[pc + 1] {
        Op::GetPropNamed { key, cache, .. } if cache.local_slot().is_none() => {
            FusedMathOp::from_name(key)?
        }
        _ => return None,
    };
    let arity = math_op.arity();
    let call_pc = pc + 2 + arity;
    if call_pc >= len {
        return None;
    }
    for &flag in &pc_flags[(pc + 2)..=call_pc] {
        if (flag & ANY_FLAG) != 0 {
            return None;
        }
    }
    let call_matches = match &code[call_pc] {
        Op::CallResolvedGuardedMathUnary => arity == 1,
        Op::CallResolved(a) => *a == arity,
        _ => false,
    };
    if !call_matches {
        return None;
    }

    let mut arg_vals = [0_u16; 2];
    let mut arg_const = [false; 2];
    for k in 0..arity {
        match &code[pc + 2 + k] {
            Op::LoadLocal(slot) => {
                let resolved_slot = match lowerer.ctmp_alias(*slot) {
                    Some(super::operand_resolve::CtmpAlias::Local(src)) => usize::from(src),
                    Some(super::operand_resolve::CtmpAlias::This) => return None,
                    None => *slot,
                };
                if lowerer.can_fast_local(resolved_slot)
                    && lowerer.is_stable_local_read(resolved_slot, cur_init)
                {
                    arg_vals[k] = resolved_slot as u16;
                    arg_const[k] = false;
                } else {
                    return None;
                }
            }
            Op::LoadConst(cidx) if *cidx <= u16::MAX as usize => {
                arg_vals[k] = *cidx as u16;
                arg_const[k] = true;
            }
            _ => return None,
        }
    }

    let math_cidx = lowerer.tables.intern_string("Math".to_owned());
    if math_cidx > FUSED_GLOBAL_MATH_CACHE_MASK {
        return None;
    }

    let discard = call_pc + 1 < len
        && (pc_flags[call_pc + 1] & ANY_FLAG) == 0
        && matches!(code[call_pc + 1], Op::Pop);
    let consumed = if discard { 4 + arity } else { 3 + arity };

    let popped = lowerer.vstack.pop();
    debug_assert!(matches!(popped, Some(VirtualOp::Global { ref name }) if name == "Math"));
    let base_d = lowerer.vstack.len();
    lowerer.prepare_effect_below(base_d, scope);
    let dst = lowerer.temp(base_d);
    let mut flags = if discard { 0x40 } else { 0 };
    if arg_const[0] {
        flags |= FLAG_FUSED_MATH_ARG0_CONST;
    }
    if arity == 2 && arg_const[1] {
        flags |= FLAG_FUSED_MATH_ARG1_CONST;
    }
    let imm = FUSED_GLOBAL_MATH_BIT | ((math_op as u32) << FUSED_GLOBAL_MATH_OP_SHIFT) | math_cidx;
    lowerer.emit(
        RegInst::full(
            RegOp::CallResolvedGuardedMathUnary,
            flags,
            dst,
            arg_vals[0],
            if arity == 2 { arg_vals[1] } else { 0 },
            imm,
        ),
        scope,
    );
    if !discard {
        lowerer.vstack.push(VirtualOp::Reg { reg: dst });
    }
    let next_inst = lowerer.insts.len();
    for slot in &mut pc_start[(pc + 1)..(pc + consumed)] {
        *slot = next_inst;
    }
    Some(consumed)
}
