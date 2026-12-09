//! Repeating op-pair branch-diversity preservation for static-local stamping.
//!
//! # Evidence and Explanation
//!
//! - **Proven on Comet Lake (no PMU)**: On byte-identical `run_frame_dispatch::<false>`
//!   machine code, flipping a single bytecode `FLAG_*_STATIC` bit in a repeating
//!   `(GetPropNamed, Add) × 3` loop shifts `sentinel/heterogeneous_property_read`
//!   wall time from `1.1779×` to `0.9458×`, uniform added branches fail in both
//!   polarities while a differentiating zero-load branch recovers the full win,
//!   and the monomorphic `N = 1` case already regresses `+9.2%` without calling
//!   the polymorphic IC (`tasks/diagnostics/T077-stage16-attribution/README.md`,
//!   `docs/performance-knowledge.md`).
//! - **Inferred mechanism**: Eliding per-instruction checks across `>= 3`
//!   consecutive identical opcode pairs `(op_a, op_b)` collapses their dynamic
//!   taken-branch sequences into one uniform trajectory, which we infer aliases
//!   history-indexed indirect and conditional predictors at `.Ldispatch` and in
//!   unchanged callees (cannot be directly split without hardware PMU counters).
//!   Withholding `FLAG_*_STATIC` on alternating occurrences (`k = 1, 3, ...`) on
//!   one side of the pair restores distinct branch paths without changing
//!   `run_frame_dispatch::<false>`.
//! - **Scope boundary (open question, Stage 17)**: This pass handles only
//!   period-2 pairs with `op_a != op_b`. Period-1 runs (`op_a == op_b`, e.g.
//!   `GetPropNamed × 3`) are excluded, and whether the mechanism predicts an
//!   effect there is **not settled either way**. Occurrences of one opcode share
//!   a dispatch arm, so where they are also alike in their operand-shape flags
//!   their trajectories were already uniform *before* the elision, and S15.1
//!   degraded nothing. Where they differ in those flags (receiver kind,
//!   operand locality) the elided check's own path differed per occurrence, and
//!   the elision did collapse it. Run detection requires a uniform static-bit
//!   polarity but not uniform operand-shape flags, so a run this pass would
//!   call period-1 can be either case. This turns on the same variable as the
//!   deferred item on operand-shape flags in the uniformity test, and Stage 17
//!   has to measure it rather than argue it.
//!
//! # Monotone Safety
//!
//! This pass is **monotone-safe**:
//!
//! 1. [`verify_static_local_flags`](super::static_locals::verify_static_local_flags)
//!    only rejects a `FLAG_*_STATIC` bit that is *set* without justification; a
//!    missing (cleared) bit is always accepted. This pass only ever clears bits.
//! 2. `compute_reg_must_init` reads no `FLAG_*_STATIC` bit, so clearing a flag
//!    at one PC cannot perturb the must-init dataflow or cause load-time
//!    verification to reject a different PC.
//!
//! Consequently, the worst this pass can do is route an instruction back onto
//! the dynamic-checked local-authority path; it cannot introduce a semantic
//! divergence or a verification failure.

use super::static_locals::static_flag_bit_for_op;
use crate::bytecode::reg_code::{
    FLAG_BIN_ASSIGN_DST, FLAG_BIN_LHS_LOCAL, FLAG_BIN_RHS_LOCAL, FLAG_CMP_LHS_LOCAL,
    FLAG_CMP_RHS_LOCAL, FLAG_DST_ASSIGN_LOCAL, FLAG_GET_ASSIGN_DST, FLAG_GET_KEY_LOCAL,
    FLAG_GET_OBJ_LOCAL, FLAG_SET_KEY_LOCAL, FLAG_SET_NAMED_OBJ_LOCAL, FLAG_SET_NAMED_VAL_LOCAL,
    FLAG_SET_OBJ_LOCAL, FLAG_SET_VAL_LOCAL, FLAG_SRC_LOCAL, NO_REG, RegInst, RegOp, TryHandlerDef,
};

/// Counts the local-operand flag bits `inst` would have to validate on its
/// dynamic path if `FLAG_*_STATIC` is withheld, used as a tie-breaking proxy
/// to pick which side of a repeating op pair to unstamp.
///
/// Note what this number omits and approximates: withholding `FLAG_*_STATIC`
/// also enters a `cold_if_fast` branch (non-free even when this count is `0`),
/// and for `Add`/`Sub`/`Mul` this counts up to `3` flag bits even though the
/// runtime performs one combined `fast_read_opt_two_hot` check plus one assign
/// check. A score of `0` is both reachable and *preferred* (e.g., `Add` is
/// stamped unconditionally even with zero local operands, scores `0`, and is
/// therefore always selected over a non-zero partner).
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
        if crate::bytecode::vm::unchecked::op_has_jump_target_imm(inst.op) {
            let target = inst.imm as usize;
            if target < n {
                is_jump_target[target] = true;
            }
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
