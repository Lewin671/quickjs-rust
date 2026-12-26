//! Repeating op-pair branch-diversity preservation for static-local stamping.
//!
//! # Admission Rule
//!
//! Static-local stamping (`FLAG_*_STATIC`) removes per-instruction authority
//! checks. Lowering must not collapse `>= 3` consecutive repeating op pairs
//! `(op_a, op_b)` (`op_a != op_b`) into **indistinguishable executed branch
//! paths** along one uninterrupted in-dispatch trajectory:
//!
//! 1. **Uninterrupted in-dispatch trajectory**: neither opcode may be a
//!    dispatch terminator (`OpSpec::terminator`, including `Return`, `Throw`,
//!    `Yield`, `Await`, `YieldDelegate`) or a jump/conditional-jump op
//!    (`op_has_jump_target_imm`, whose occurrences can already diverge on every
//!    step), and no interior PC may be a jump target or `try`/`catch`/`finally`
//!    handler target.
//! 2. **Indistinguishable executed paths**: occurrences belong to the same
//!    uniform run only when both halves execute the same branch path in
//!    `run_frame_dispatch::<false>`, captured by [`executed_path_signature`]
//!    (static-flag polarity plus every operand-shape flag/receiver-kind check
//!    actually branched on along that path). If occurrences already differ in
//!    receiver kind, locality-dependent slot clearing, or partner-op shape,
//!    they already follow distinct paths and stay fully stamped.
//! 3. **Honest withholding cost**: when a run of `>= 3` indistinguishable pairs
//!    is found with at least one statically stamped side, alternating
//!    occurrences (`k = 1, 3, ...`) withhold `FLAG_*_STATIC` on the lower-cost
//!    side priced by [`withhold_cost`] (which always charges `+1` for entering
//!    the `cold_if_fast` branch plus the actual runtime authority checks
//!    performed on the dynamic path).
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
//!   effect there is **not settled either way**. Stage 17 will measure period-1
//!   separately rather than widening admission during Stage 16 repair.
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

use super::static_locals::op_meta::{DiversityKind, reg_op_meta};
use super::static_locals::{clear_inst_static_stamp, is_inst_statically_stamped};
use crate::bytecode::reg_code::{
    FLAG_BIN_ASSIGN_DST, FLAG_BIN_LHS_LOCAL, FLAG_BIN_OP_MASK, FLAG_BIN_RHS_LOCAL,
    FLAG_DST_ASSIGN_LOCAL, FLAG_GET_ASSIGN_DST, FLAG_GET_KEY_LOCAL, FLAG_GET_OBJ_LOCAL,
    FLAG_SET_DISCARD, FLAG_SET_KEY_LOCAL, FLAG_SET_NAMED_OBJ_LOCAL, FLAG_SET_NAMED_OBJ_THIS,
    FLAG_SET_NAMED_VAL_LOCAL, FLAG_SET_OBJ_LOCAL, FLAG_SET_VAL_LOCAL, FLAG_SRC_LOCAL,
    FLAG_UNARY_OP_MASK, FLAG_UNARY_SRC_LOCAL, FLAG_UPDATE_OP_MASK, FLAG_UPDATE_POSTFIX,
    FLAG_UPDATE_PRODUCE_VALUE, NO_REG, RegInst, RegOp, TryHandlerDef,
};
use crate::bytecode::vm::unchecked::{is_dispatch_terminator, op_has_jump_target_imm};

/// Returns `true` iff `op` cannot participate in an uninterrupted in-dispatch
/// uniform trajectory: either it exits `run_frame_dispatch` (dispatch
/// terminators including `Yield`/`Await`/`YieldDelegate`) or it carries a jump
/// target (unconditional jumps and conditional jumps, whose occurrences can
/// already diverge on every step).
#[inline]
fn breaks_uninterrupted_trajectory(op: RegOp) -> bool {
    is_dispatch_terminator(op) || op_has_jump_target_imm(op)
}

/// Captures the statically known branch path `inst` executes inside
/// `run_frame_dispatch::<false>`.
///
/// Two occurrences of the same `RegOp` are considered path-identical only when
/// their signatures match: same static-flag polarity (`bit 15`) and same
/// runtime branch-controlling operand-shape bits (`bits 0..14`). On ops whose
/// stamped fast path skips operand-locality branches completely (e.g. stamped
/// `Add`/`Sub`/`Mul`/`AddConst`), those skipped locality flags do not
/// differentiate the executed path and are masked out; on ops that still
/// branch on receiver kind, `same_reg`, or slot-clearing locality on the
/// stamped path (`GetPropNamed`, `GetProp`, `SetProp`, `SetPropNamed`,
/// `StrictEqConst`, `StoreLocal`, `AssignLocal`, `UpdateLocal`), those bits
/// remain part of the signature so already-divergent runs stay fully stamped.
pub(super) fn executed_path_signature(inst: RegInst) -> u16 {
    let is_static = is_inst_statically_stamped(inst);
    let shape: u16 = match reg_op_meta(inst.op).diversity {
        DiversityKind::SpecBin | DiversityKind::SpecBinConst => {
            if is_static {
                0
            } else {
                u16::from(
                    inst.flags & (FLAG_BIN_LHS_LOCAL | FLAG_BIN_RHS_LOCAL | FLAG_BIN_ASSIGN_DST),
                )
            }
        }
        DiversityKind::Binary => {
            let op_code = u16::from(inst.flags & FLAG_BIN_OP_MASK);
            if is_static {
                op_code
            } else {
                op_code
                    | (u16::from(
                        inst.flags
                            & (FLAG_BIN_LHS_LOCAL | FLAG_BIN_RHS_LOCAL | FLAG_BIN_ASSIGN_DST),
                    ) << 5)
            }
        }
        DiversityKind::BinaryConst => {
            let op_code = u16::from(inst.flags & FLAG_BIN_OP_MASK);
            if is_static {
                op_code
            } else {
                op_code | (u16::from(inst.flags & (FLAG_BIN_LHS_LOCAL | FLAG_BIN_ASSIGN_DST)) << 5)
            }
        }
        DiversityKind::Unary => {
            let op_code = u16::from(inst.flags & FLAG_UNARY_OP_MASK);
            if is_static {
                op_code
            } else {
                op_code
                    | (u16::from(inst.flags & (FLAG_UNARY_SRC_LOCAL | FLAG_DST_ASSIGN_LOCAL)) << 4)
            }
        }
        DiversityKind::StrictEqConst => {
            let lhs_local = (inst.flags & FLAG_BIN_LHS_LOCAL) != 0;
            let clear_lhs = u16::from(!lhs_local && inst.a != inst.b);
            if is_static {
                clear_lhs
            } else {
                u16::from(inst.flags & (FLAG_BIN_LHS_LOCAL | FLAG_BIN_ASSIGN_DST))
                    | (clear_lhs << 8)
            }
        }
        DiversityKind::GetPropNamedOrIndex => {
            let is_local_recv = inst.b == NO_REG;
            let recv_reg = if is_local_recv { inst.c } else { inst.b };
            let same_reg = recv_reg == inst.a;
            let dyn_assign = if is_static {
                0
            } else {
                u16::from((inst.flags & FLAG_DST_ASSIGN_LOCAL) != 0)
            };
            u16::from(is_local_recv) | (u16::from(same_reg) << 1) | (dyn_assign << 2)
        }
        DiversityKind::GetThisPropNamed => {
            if is_static {
                0
            } else {
                u16::from((inst.flags & FLAG_DST_ASSIGN_LOCAL) != 0)
            }
        }
        DiversityKind::GetProp => {
            let obj_local = (inst.flags & FLAG_GET_OBJ_LOCAL) != 0;
            let clear_obj = u16::from(!obj_local && inst.a != inst.b);
            if is_static {
                clear_obj
            } else {
                u16::from(
                    inst.flags & (FLAG_GET_OBJ_LOCAL | FLAG_GET_KEY_LOCAL | FLAG_GET_ASSIGN_DST),
                ) | (clear_obj << 8)
            }
        }
        DiversityKind::SetProp => {
            let mask = if is_static {
                FLAG_SET_DISCARD | FLAG_SET_OBJ_LOCAL | FLAG_SET_VAL_LOCAL
            } else {
                FLAG_SET_DISCARD | FLAG_SET_OBJ_LOCAL | FLAG_SET_KEY_LOCAL | FLAG_SET_VAL_LOCAL
            };
            u16::from(inst.flags & mask)
        }
        DiversityKind::SetPropNamedOrIndex => {
            let discard = (inst.flags & FLAG_SET_DISCARD) != 0;
            let val_local = (inst.flags & FLAG_SET_NAMED_VAL_LOCAL) != 0;
            let owned_fast = u16::from(discard && !val_local && inst.b < inst.c);
            u16::from(
                inst.flags
                    & (FLAG_SET_DISCARD
                        | FLAG_SET_NAMED_OBJ_LOCAL
                        | FLAG_SET_NAMED_OBJ_THIS
                        | FLAG_SET_NAMED_VAL_LOCAL),
            ) | (owned_fast << 8)
        }
        DiversityKind::StoreOrAssignLocal => u16::from((inst.flags & FLAG_SRC_LOCAL) != 0),
        DiversityKind::UpdateLocal => u16::from(
            inst.flags & (FLAG_UPDATE_OP_MASK | FLAG_UPDATE_PRODUCE_VALUE | FLAG_UPDATE_POSTFIX),
        ),
        DiversityKind::LoadOrStoreConstLocal => 0,
        DiversityKind::RequireObjectCoercible => {
            if is_static {
                0
            } else {
                u16::from((inst.flags & FLAG_SRC_LOCAL) != 0)
            }
        }
        DiversityKind::GetMethodNamed => u16::from(inst.flags) | (u16::from(inst.b == NO_REG) << 8),
        DiversityKind::Default => u16::from(inst.flags),
    };
    (u16::from(is_static) << 15) | shape
}

/// Prices the runtime cost of withholding `FLAG_*_STATIC` on `inst`.
///
/// Every stampable instruction pays a base cost of `1` for entering the
/// `cold_if_fast` dynamic-fallback branch (never `0`), plus the actual runtime
/// authority checks executed on that path (one combined check for
/// `fast_read_opt_two_hot`/`fast_read_opt_three_hot`, plus one check for
/// `fast_assign_slot_hot` when assigning a local).
pub(super) fn withhold_cost(inst: RegInst) -> u8 {
    const COLD_BRANCH_COST: u8 = 1;
    match reg_op_meta(inst.op).diversity {
        DiversityKind::LoadOrStoreConstLocal | DiversityKind::UpdateLocal => COLD_BRANCH_COST + 1,
        DiversityKind::StoreOrAssignLocal => {
            COLD_BRANCH_COST + 1 + u8::from((inst.flags & FLAG_SRC_LOCAL) != 0)
        }
        DiversityKind::SpecBin | DiversityKind::Binary => {
            let reads_any_local = (inst.flags & (FLAG_BIN_LHS_LOCAL | FLAG_BIN_RHS_LOCAL)) != 0;
            let assigns_local = (inst.flags & FLAG_BIN_ASSIGN_DST) != 0;
            COLD_BRANCH_COST + u8::from(reads_any_local) + u8::from(assigns_local)
        }
        DiversityKind::SpecBinConst | DiversityKind::StrictEqConst | DiversityKind::BinaryConst => {
            COLD_BRANCH_COST
                + u8::from((inst.flags & FLAG_BIN_LHS_LOCAL) != 0)
                + u8::from((inst.flags & FLAG_BIN_ASSIGN_DST) != 0)
        }
        DiversityKind::Unary => {
            COLD_BRANCH_COST
                + u8::from((inst.flags & FLAG_UNARY_SRC_LOCAL) != 0)
                + u8::from((inst.flags & FLAG_DST_ASSIGN_LOCAL) != 0)
        }
        DiversityKind::GetPropNamedOrIndex => {
            COLD_BRANCH_COST
                + u8::from(inst.b == NO_REG)
                + u8::from((inst.flags & FLAG_DST_ASSIGN_LOCAL) != 0)
        }
        DiversityKind::GetThisPropNamed => {
            COLD_BRANCH_COST + u8::from((inst.flags & FLAG_DST_ASSIGN_LOCAL) != 0)
        }
        DiversityKind::GetProp => {
            let reads_any_local = (inst.flags & (FLAG_GET_OBJ_LOCAL | FLAG_GET_KEY_LOCAL)) != 0;
            let assigns_local = (inst.flags & FLAG_GET_ASSIGN_DST) != 0;
            COLD_BRANCH_COST + u8::from(reads_any_local) + u8::from(assigns_local)
        }
        DiversityKind::SetProp => {
            let reads_any_local =
                (inst.flags & (FLAG_SET_OBJ_LOCAL | FLAG_SET_KEY_LOCAL | FLAG_SET_VAL_LOCAL)) != 0;
            COLD_BRANCH_COST + u8::from(reads_any_local)
        }
        DiversityKind::SetPropNamedOrIndex => {
            COLD_BRANCH_COST
                + u8::from((inst.flags & FLAG_SET_NAMED_OBJ_LOCAL) != 0)
                + u8::from((inst.flags & FLAG_SET_NAMED_VAL_LOCAL) != 0)
        }
        DiversityKind::RequireObjectCoercible => {
            COLD_BRANCH_COST + u8::from((inst.flags & FLAG_SRC_LOCAL) != 0)
        }
        DiversityKind::Default | DiversityKind::GetMethodNamed => u8::MAX,
    }
}

/// Preserves dynamic branch-history diversity across repeating op-pair
/// sequences whose executed paths would otherwise be indistinguishable
/// (Stage 16 S16.0).
#[inline(never)]
pub(super) fn preserve_repeating_pair_branch_diversity(
    insts: &mut [RegInst],
    try_handlers: &[TryHandlerDef],
) {
    let n = insts.len();
    if n < 6 {
        return;
    }
    // Zero-allocation pre-scan: a period-2 run of >= 3 pairs requires at least
    // one window `A, B, A, B, A, B` (`A != B`). Skip allocating `is_jump_target`
    // for the ~99.5% of functions with no such window.
    let mut has_candidate = false;
    for pc in 0..=(n - 6) {
        let op_a = insts[pc].op;
        let op_b = insts[pc + 1].op;
        if op_a != op_b
            && insts[pc + 2].op == op_a
            && insts[pc + 3].op == op_b
            && insts[pc + 4].op == op_a
            && insts[pc + 5].op == op_b
        {
            has_candidate = true;
            break;
        }
    }
    if !has_candidate {
        return;
    }
    let mut is_jump_target = vec![false; n];
    for inst in insts.iter() {
        if op_has_jump_target_imm(inst.op) {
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
        if let Some(finally) = handler.finally
            && finally.target < n
        {
            is_jump_target[finally.target] = true;
        }
    }

    let mut pc = 0;
    while pc + 5 < n {
        let op_a = insts[pc].op;
        let op_b = insts[pc + 1].op;
        if op_a == op_b
            || breaks_uninterrupted_trajectory(op_a)
            || breaks_uninterrupted_trajectory(op_b)
            || is_jump_target[pc + 1]
        {
            pc += 1;
            continue;
        }
        let a_stamped = is_inst_statically_stamped(insts[pc]);
        let b_stamped = is_inst_statically_stamped(insts[pc + 1]);
        if !a_stamped && !b_stamped {
            pc += 1;
            continue;
        }
        let sig_a = executed_path_signature(insts[pc]);
        let sig_b = executed_path_signature(insts[pc + 1]);
        let mut run_pairs = 1_usize;
        while pc + 2 * run_pairs + 1 < n {
            let p = pc + 2 * run_pairs;
            if is_jump_target[p] || is_jump_target[p + 1] {
                break;
            }
            if insts[p].op != op_a || insts[p + 1].op != op_b {
                break;
            }
            if executed_path_signature(insts[p]) != sig_a
                || executed_path_signature(insts[p + 1]) != sig_b
            {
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
                    clear_inst_static_stamp(&mut insts[pa]);
                } else if !a_stamped && b_stamped {
                    clear_inst_static_stamp(&mut insts[pb]);
                } else if withhold_cost(insts[pa]) < withhold_cost(insts[pb]) {
                    clear_inst_static_stamp(&mut insts[pa]);
                } else {
                    clear_inst_static_stamp(&mut insts[pb]);
                }
                k += 2;
            }
            pc += 2 * run_pairs;
        } else {
            pc += 1;
        }
    }
}
