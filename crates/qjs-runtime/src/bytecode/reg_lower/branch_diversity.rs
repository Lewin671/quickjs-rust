//! Repeating op-pair branch-diversity preservation for static-local stamping.
//!
//! Lowering must not make repeated op-pair sequences branch-identical: eliding
//! per-instruction checks across `>= 3` consecutive identical opcode pairs
//! `(op_a, op_b)` collapses their dynamic branch histories into one trajectory,
//! aliasing history-indexed indirect and conditional predictors at `.Ldispatch`
//! and in unchanged callees. Withholding `FLAG_*_STATIC` on alternating
//! occurrences (`k = 1, 3, ...`) on the cheaper side of the pair preserves
//! distinct branch paths while keeping `run_frame_dispatch::<false>` untouched.

use super::static_locals::static_flag_bit_for_op;
use crate::bytecode::reg_code::{
    FLAG_BIN_ASSIGN_DST, FLAG_BIN_LHS_LOCAL, FLAG_BIN_RHS_LOCAL, FLAG_CMP_LHS_LOCAL,
    FLAG_CMP_RHS_LOCAL, FLAG_DST_ASSIGN_LOCAL, FLAG_GET_ASSIGN_DST, FLAG_GET_KEY_LOCAL,
    FLAG_GET_OBJ_LOCAL, FLAG_SET_KEY_LOCAL, FLAG_SET_NAMED_OBJ_LOCAL, FLAG_SET_NAMED_VAL_LOCAL,
    FLAG_SET_OBJ_LOCAL, FLAG_SET_VAL_LOCAL, FLAG_SRC_LOCAL, NO_REG, RegInst, RegOp, TryHandlerDef,
};

/// Returns the number of dynamic local-authority checks `inst` performs if its
/// `FLAG_*_STATIC` bit is withheld. Used to pick the cheaper side of a
/// repeating op pair when breaking branch-history symmetry.
fn local_check_count(inst: RegInst) -> u8 {
    match inst.op {
        RegOp::LoadLocal | RegOp::StoreConstLocal | RegOp::UpdateLocal => 1,
        RegOp::StoreLocal | RegOp::AssignLocal => 1 + u8::from((inst.flags & FLAG_SRC_LOCAL) != 0),
        RegOp::Add | RegOp::Sub | RegOp::Mul => {
            u8::from((inst.flags & FLAG_BIN_LHS_LOCAL) != 0)
                + u8::from((inst.flags & FLAG_BIN_RHS_LOCAL) != 0)
                + u8::from((inst.flags & FLAG_BIN_ASSIGN_DST) != 0)
        }
        RegOp::AddConst | RegOp::StrictEqConst => {
            u8::from((inst.flags & FLAG_BIN_LHS_LOCAL) != 0)
                + u8::from((inst.flags & FLAG_BIN_ASSIGN_DST) != 0)
        }
        RegOp::CmpLtJumpFalse => {
            u8::from((inst.flags & FLAG_CMP_LHS_LOCAL) != 0)
                + u8::from((inst.flags & FLAG_CMP_RHS_LOCAL) != 0)
        }
        RegOp::CmpConstStrictEqJumpFalse => u8::from((inst.flags & FLAG_CMP_LHS_LOCAL) != 0),
        RegOp::GetPropNamed | RegOp::GetPropIndex => {
            u8::from((inst.flags & FLAG_DST_ASSIGN_LOCAL) != 0) + u8::from(inst.b == NO_REG)
        }
        RegOp::GetThisPropNamed => u8::from((inst.flags & FLAG_DST_ASSIGN_LOCAL) != 0),
        RegOp::GetProp => {
            u8::from((inst.flags & FLAG_GET_OBJ_LOCAL) != 0)
                + u8::from((inst.flags & FLAG_GET_KEY_LOCAL) != 0)
                + u8::from((inst.flags & FLAG_GET_ASSIGN_DST) != 0)
        }
        RegOp::SetProp => {
            u8::from((inst.flags & FLAG_SET_OBJ_LOCAL) != 0)
                + u8::from((inst.flags & FLAG_SET_KEY_LOCAL) != 0)
                + u8::from((inst.flags & FLAG_SET_VAL_LOCAL) != 0)
        }
        RegOp::SetPropNamed | RegOp::SetPropIndex => {
            u8::from((inst.flags & FLAG_SET_NAMED_OBJ_LOCAL) != 0)
                + u8::from((inst.flags & FLAG_SET_NAMED_VAL_LOCAL) != 0)
        }
        RegOp::JumpIfFalse
        | RegOp::JumpIfTrue
        | RegOp::JumpIfNotNullish
        | RegOp::RequireObjectCoercible
        | RegOp::Return => u8::from((inst.flags & FLAG_SRC_LOCAL) != 0),
        _ => u8::MAX,
    }
}

fn is_unconditional_terminator(op: RegOp) -> bool {
    matches!(
        op,
        RegOp::Jump
            | RegOp::AbruptJump
            | RegOp::Return
            | RegOp::Throw
            | RegOp::ThrowReferenceError
            | RegOp::Unreachable
    )
}

/// Preserves dynamic branch-history diversity across repeating op-pair
/// sequences (Stage 16 S16.0).
#[inline(never)]
pub(super) fn preserve_repeating_pair_branch_diversity(
    insts: &mut [RegInst],
    try_handlers: &[TryHandlerDef],
) {
    let n = insts.len();
    if n < 6 {
        return;
    }
    let mut is_jump_target = vec![false; n];
    for inst in insts.iter() {
        match inst.op {
            RegOp::Jump
            | RegOp::AbruptJump
            | RegOp::JumpIfFalse
            | RegOp::JumpIfTrue
            | RegOp::JumpIfNotNullish
            | RegOp::CompareJumpFalse
            | RegOp::CmpLtJumpFalse
            | RegOp::CompareConstJumpFalse
            | RegOp::CmpConstStrictEqJumpFalse
            | RegOp::CompareGlobalConstJumpFalse => {
                let target = inst.imm as usize;
                if target < n {
                    is_jump_target[target] = true;
                }
            }
            _ => {}
        }
    }
    for handler in try_handlers {
        if let Some(catch_pc) = handler.catch
            && catch_pc < n
        {
            is_jump_target[catch_pc] = true;
        }
        if let Some(finally_pc) = handler.finally
            && finally_pc < n
        {
            is_jump_target[finally_pc] = true;
        }
    }

    let mut pc = 0;
    while pc + 5 < n {
        let op_a = insts[pc].op;
        let op_b = insts[pc + 1].op;
        if op_a == op_b
            || is_unconditional_terminator(op_a)
            || is_unconditional_terminator(op_b)
            || is_jump_target[pc + 1]
        {
            pc += 1;
            continue;
        }
        let bit_a = static_flag_bit_for_op(op_a);
        let bit_b = static_flag_bit_for_op(op_b);
        let a_stamped = bit_a != 0 && (insts[pc].flags & bit_a) != 0;
        let b_stamped = bit_b != 0 && (insts[pc + 1].flags & bit_b) != 0;
        if !a_stamped && !b_stamped {
            pc += 1;
            continue;
        }
        let mut run_pairs = 1_usize;
        while pc + 2 * run_pairs + 1 < n {
            let p = pc + 2 * run_pairs;
            if is_jump_target[p] || is_jump_target[p + 1] {
                break;
            }
            if insts[p].op != op_a || insts[p + 1].op != op_b {
                break;
            }
            let next_a_stamped = bit_a != 0 && (insts[p].flags & bit_a) != 0;
            let next_b_stamped = bit_b != 0 && (insts[p + 1].flags & bit_b) != 0;
            if next_a_stamped != a_stamped || next_b_stamped != b_stamped {
                break;
            }
            run_pairs += 1;
        }
        if run_pairs >= 3 {
            let mut k = 1_usize;
            while k < run_pairs {
                let pa = pc + 2 * k;
                let pb = pa + 1;
                if a_stamped && !b_stamped {
                    insts[pa].flags &= !bit_a;
                } else if !a_stamped && b_stamped {
                    insts[pb].flags &= !bit_b;
                } else if local_check_count(insts[pa]) < local_check_count(insts[pb]) {
                    insts[pa].flags &= !bit_a;
                } else {
                    insts[pb].flags &= !bit_b;
                }
                k += 2;
            }
            pc += 2 * run_pairs;
        } else {
            pc += 1;
        }
    }
}
