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
    let shape: u16 = match inst.op {
        RegOp::Add | RegOp::Sub | RegOp::Mul | RegOp::AddConst => {
            if is_static {
                0
            } else {
                u16::from(
                    inst.flags & (FLAG_BIN_LHS_LOCAL | FLAG_BIN_RHS_LOCAL | FLAG_BIN_ASSIGN_DST),
                )
            }
        }
        RegOp::Binary => {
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
        RegOp::BinaryConst => {
            let op_code = u16::from(inst.flags & FLAG_BIN_OP_MASK);
            if is_static {
                op_code
            } else {
                op_code | (u16::from(inst.flags & (FLAG_BIN_LHS_LOCAL | FLAG_BIN_ASSIGN_DST)) << 5)
            }
        }
        RegOp::Unary => {
            let op_code = u16::from(inst.flags & FLAG_UNARY_OP_MASK);
            if is_static {
                op_code
            } else {
                op_code
                    | (u16::from(inst.flags & (FLAG_UNARY_SRC_LOCAL | FLAG_DST_ASSIGN_LOCAL)) << 4)
            }
        }
        RegOp::StrictEqConst => {
            let lhs_local = (inst.flags & FLAG_BIN_LHS_LOCAL) != 0;
            let clear_lhs = u16::from(!lhs_local && inst.a != inst.b);
            if is_static {
                clear_lhs
            } else {
                u16::from(inst.flags & (FLAG_BIN_LHS_LOCAL | FLAG_BIN_ASSIGN_DST))
                    | (clear_lhs << 8)
            }
        }
        RegOp::GetPropNamed | RegOp::GetPropIndex => {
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
        RegOp::GetThisPropNamed => {
            if is_static {
                0
            } else {
                u16::from((inst.flags & FLAG_DST_ASSIGN_LOCAL) != 0)
            }
        }
        RegOp::GetProp => {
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
        RegOp::SetProp => {
            let mask = if is_static {
                FLAG_SET_DISCARD | FLAG_SET_OBJ_LOCAL | FLAG_SET_VAL_LOCAL
            } else {
                FLAG_SET_DISCARD | FLAG_SET_OBJ_LOCAL | FLAG_SET_KEY_LOCAL | FLAG_SET_VAL_LOCAL
            };
            u16::from(inst.flags & mask)
        }
        RegOp::SetPropNamed | RegOp::SetPropIndex => {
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
        RegOp::StoreLocal | RegOp::AssignLocal => u16::from((inst.flags & FLAG_SRC_LOCAL) != 0),
        RegOp::UpdateLocal => u16::from(
            inst.flags & (FLAG_UPDATE_OP_MASK | FLAG_UPDATE_PRODUCE_VALUE | FLAG_UPDATE_POSTFIX),
        ),
        RegOp::LoadLocal | RegOp::StoreConstLocal => 0,
        RegOp::RequireObjectCoercible => {
            if is_static {
                0
            } else {
                u16::from((inst.flags & FLAG_SRC_LOCAL) != 0)
            }
        }
        RegOp::GetMethodNamed => u16::from(inst.flags) | (u16::from(inst.b == NO_REG) << 8),
        // Exhaustive list of all remaining `RegOp`s (non-stamped ops and
        // jump/terminator ops filtered out by `breaks_uninterrupted_trajectory`):
        // adding a new `RegOp` variant is a compile error until classified here.
        RegOp::BindingBoundary
        | RegOp::LoadConst
        | RegOp::Dup
        | RegOp::ClearReg
        | RegOp::LoadLocalOrUndefined
        | RegOp::ClearLocal
        | RegOp::LoadThis
        | RegOp::GetThisMethodNamed
        | RegOp::LoadNewTarget
        | RegOp::AppendStringLiteralLocal
        | RegOp::AppendStringLiteralGlobal
        | RegOp::DefineGlobalVar
        | RegOp::LoadGlobal
        | RegOp::StoreGlobalStrict
        | RegOp::StoreGlobalSloppy
        | RegOp::StoreLocalOrGlobalSloppy
        | RegOp::UpdateGlobal
        | RegOp::TypeofGlobal
        | RegOp::DeleteIdent
        | RegOp::EnterWith
        | RegOp::ExitWith
        | RegOp::LoadIdentWith
        | RegOp::ResolveIdentWith
        | RegOp::LoadResolvedIdentWith
        | RegOp::StoreIdentWith
        | RegOp::StoreResolvedIdentWith
        | RegOp::TypeofIdentWith
        | RegOp::DeleteIdentWith
        | RegOp::NewArray
        | RegOp::NewConstArray
        | RegOp::ExtendArray
        | RegOp::NewTemplateObject
        | RegOp::NewRegExp
        | RegOp::NewObjectLiteral
        | RegOp::NewObjectDataLiteral
        | RegOp::EnterDisposableScope
        | RegOp::RegisterDisposable
        | RegOp::RegisterAsyncDisposable
        | RegOp::DisposeScope
        | RegOp::DisposeAsyncStep
        | RegOp::DisposeAsyncRejected
        | RegOp::SetComputedFunctionName
        | RegOp::DefineObjectProperty
        | RegOp::CopyObjectSpread
        | RegOp::EnumerateKeys
        | RegOp::ForInKeyIsEnumerable
        | RegOp::GetPrivate
        | RegOp::SetPrivate
        | RegOp::PrivateIn
        | RegOp::DeleteProp
        | RegOp::GetIterator
        | RegOp::GetAsyncIterator
        | RegOp::AsyncIteratorComplete
        | RegOp::IteratorStep
        | RegOp::IteratorRest
        | RegOp::IteratorClose
        | RegOp::ObjectRestExcluding
        | RegOp::RequireCallable
        | RegOp::Call
        | RegOp::CallLocal
        | RegOp::CallGlobal
        | RegOp::CallDirectEval
        | RegOp::CallSpread
        | RegOp::CallDirectEvalSpread
        | RegOp::CallResolved
        | RegOp::CallResolvedGuardedMathUnary
        | RegOp::CallResolvedGuardedMathBinary
        | RegOp::CallResolvedSpread
        | RegOp::New
        | RegOp::NewSpread
        | RegOp::SuperCall
        | RegOp::SuperCallSpread
        | RegOp::NewFunction
        | RegOp::NewClass
        | RegOp::BeginClass
        | RegOp::DefineClassElement
        | RegOp::FinishClass
        | RegOp::SuperGet
        | RegOp::SuperReference
        | RegOp::SuperGetComputed
        | RegOp::SuperSet
        | RegOp::SuperSetComputed
        | RegOp::SuperMethod
        | RegOp::SuperMethodComputed
        | RegOp::Typeof
        | RegOp::ToString
        | RegOp::ToPropertyKey
        | RegOp::ToPropertyKeyForAccess
        | RegOp::ToNumeric
        | RegOp::Update
        | RegOp::BinaryGlobal
        | RegOp::Jump
        | RegOp::JumpIfFalse
        | RegOp::JumpIfTrue
        | RegOp::JumpIfNotNullish
        | RegOp::CompareJumpFalse
        | RegOp::CmpLtJumpFalse
        | RegOp::CompareConstJumpFalse
        | RegOp::CmpConstStrictEqJumpFalse
        | RegOp::CompareGlobalConstJumpFalse
        | RegOp::AbruptJump
        | RegOp::FreshIterationScope
        | RegOp::EnterTry
        | RegOp::ExitTry
        | RegOp::BeginFinally
        | RegOp::EndFinally
        | RegOp::Return
        | RegOp::Throw
        | RegOp::ThrowReferenceError
        | RegOp::FunctionPrologueEnd
        | RegOp::Yield
        | RegOp::Await
        | RegOp::YieldDelegate
        | RegOp::ImportCall
        | RegOp::ImportMeta
        | RegOp::Unreachable => u16::from(inst.flags),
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
    match inst.op {
        RegOp::LoadLocal | RegOp::StoreConstLocal | RegOp::UpdateLocal => COLD_BRANCH_COST + 1,
        RegOp::StoreLocal | RegOp::AssignLocal => {
            COLD_BRANCH_COST + 1 + u8::from((inst.flags & FLAG_SRC_LOCAL) != 0)
        }
        RegOp::Add | RegOp::Sub | RegOp::Mul | RegOp::Binary => {
            let reads_any_local = (inst.flags & (FLAG_BIN_LHS_LOCAL | FLAG_BIN_RHS_LOCAL)) != 0;
            let assigns_local = (inst.flags & FLAG_BIN_ASSIGN_DST) != 0;
            COLD_BRANCH_COST + u8::from(reads_any_local) + u8::from(assigns_local)
        }
        RegOp::AddConst | RegOp::StrictEqConst | RegOp::BinaryConst => {
            COLD_BRANCH_COST
                + u8::from((inst.flags & FLAG_BIN_LHS_LOCAL) != 0)
                + u8::from((inst.flags & FLAG_BIN_ASSIGN_DST) != 0)
        }
        RegOp::Unary => {
            COLD_BRANCH_COST
                + u8::from((inst.flags & FLAG_UNARY_SRC_LOCAL) != 0)
                + u8::from((inst.flags & FLAG_DST_ASSIGN_LOCAL) != 0)
        }
        RegOp::GetPropNamed | RegOp::GetPropIndex => {
            COLD_BRANCH_COST
                + u8::from(inst.b == NO_REG)
                + u8::from((inst.flags & FLAG_DST_ASSIGN_LOCAL) != 0)
        }
        RegOp::GetThisPropNamed => {
            COLD_BRANCH_COST + u8::from((inst.flags & FLAG_DST_ASSIGN_LOCAL) != 0)
        }
        RegOp::GetProp => {
            let reads_any_local = (inst.flags & (FLAG_GET_OBJ_LOCAL | FLAG_GET_KEY_LOCAL)) != 0;
            let assigns_local = (inst.flags & FLAG_GET_ASSIGN_DST) != 0;
            COLD_BRANCH_COST + u8::from(reads_any_local) + u8::from(assigns_local)
        }
        RegOp::SetProp => {
            let reads_any_local =
                (inst.flags & (FLAG_SET_OBJ_LOCAL | FLAG_SET_KEY_LOCAL | FLAG_SET_VAL_LOCAL)) != 0;
            COLD_BRANCH_COST + u8::from(reads_any_local)
        }
        RegOp::SetPropNamed | RegOp::SetPropIndex => {
            COLD_BRANCH_COST
                + u8::from((inst.flags & FLAG_SET_NAMED_OBJ_LOCAL) != 0)
                + u8::from((inst.flags & FLAG_SET_NAMED_VAL_LOCAL) != 0)
        }
        RegOp::RequireObjectCoercible => {
            COLD_BRANCH_COST + u8::from((inst.flags & FLAG_SRC_LOCAL) != 0)
        }
        // Exhaustive list of all remaining `RegOp`s: jump/terminator ops
        // excluded by `breaks_uninterrupted_trajectory` (even if stampable) and
        // all non-stampable ops return `u8::MAX`. Adding a new `RegOp` is a
        // compile error until priced here.
        RegOp::CmpLtJumpFalse
        | RegOp::CmpConstStrictEqJumpFalse
        | RegOp::JumpIfFalse
        | RegOp::JumpIfTrue
        | RegOp::JumpIfNotNullish
        | RegOp::Return
        | RegOp::BindingBoundary
        | RegOp::LoadConst
        | RegOp::Dup
        | RegOp::ClearReg
        | RegOp::LoadLocalOrUndefined
        | RegOp::ClearLocal
        | RegOp::LoadThis
        | RegOp::GetThisMethodNamed
        | RegOp::LoadNewTarget
        | RegOp::AppendStringLiteralLocal
        | RegOp::AppendStringLiteralGlobal
        | RegOp::DefineGlobalVar
        | RegOp::LoadGlobal
        | RegOp::StoreGlobalStrict
        | RegOp::StoreGlobalSloppy
        | RegOp::StoreLocalOrGlobalSloppy
        | RegOp::UpdateGlobal
        | RegOp::TypeofGlobal
        | RegOp::DeleteIdent
        | RegOp::EnterWith
        | RegOp::ExitWith
        | RegOp::LoadIdentWith
        | RegOp::ResolveIdentWith
        | RegOp::LoadResolvedIdentWith
        | RegOp::StoreIdentWith
        | RegOp::StoreResolvedIdentWith
        | RegOp::TypeofIdentWith
        | RegOp::DeleteIdentWith
        | RegOp::NewArray
        | RegOp::NewConstArray
        | RegOp::ExtendArray
        | RegOp::NewTemplateObject
        | RegOp::NewRegExp
        | RegOp::NewObjectLiteral
        | RegOp::NewObjectDataLiteral
        | RegOp::EnterDisposableScope
        | RegOp::RegisterDisposable
        | RegOp::RegisterAsyncDisposable
        | RegOp::DisposeScope
        | RegOp::DisposeAsyncStep
        | RegOp::DisposeAsyncRejected
        | RegOp::SetComputedFunctionName
        | RegOp::DefineObjectProperty
        | RegOp::CopyObjectSpread
        | RegOp::EnumerateKeys
        | RegOp::ForInKeyIsEnumerable
        | RegOp::GetMethodNamed
        | RegOp::GetPrivate
        | RegOp::SetPrivate
        | RegOp::PrivateIn
        | RegOp::DeleteProp
        | RegOp::GetIterator
        | RegOp::GetAsyncIterator
        | RegOp::AsyncIteratorComplete
        | RegOp::IteratorStep
        | RegOp::IteratorRest
        | RegOp::IteratorClose
        | RegOp::ObjectRestExcluding
        | RegOp::RequireCallable
        | RegOp::Call
        | RegOp::CallLocal
        | RegOp::CallGlobal
        | RegOp::CallDirectEval
        | RegOp::CallSpread
        | RegOp::CallDirectEvalSpread
        | RegOp::CallResolved
        | RegOp::CallResolvedGuardedMathUnary
        | RegOp::CallResolvedGuardedMathBinary
        | RegOp::CallResolvedSpread
        | RegOp::New
        | RegOp::NewSpread
        | RegOp::SuperCall
        | RegOp::SuperCallSpread
        | RegOp::NewFunction
        | RegOp::NewClass
        | RegOp::BeginClass
        | RegOp::DefineClassElement
        | RegOp::FinishClass
        | RegOp::SuperGet
        | RegOp::SuperReference
        | RegOp::SuperGetComputed
        | RegOp::SuperSet
        | RegOp::SuperSetComputed
        | RegOp::SuperMethod
        | RegOp::SuperMethodComputed
        | RegOp::Typeof
        | RegOp::ToString
        | RegOp::ToPropertyKey
        | RegOp::ToPropertyKeyForAccess
        | RegOp::ToNumeric
        | RegOp::Update
        | RegOp::BinaryGlobal
        | RegOp::Jump
        | RegOp::CompareJumpFalse
        | RegOp::CompareConstJumpFalse
        | RegOp::CompareGlobalConstJumpFalse
        | RegOp::AbruptJump
        | RegOp::FreshIterationScope
        | RegOp::EnterTry
        | RegOp::ExitTry
        | RegOp::BeginFinally
        | RegOp::EndFinally
        | RegOp::Throw
        | RegOp::ThrowReferenceError
        | RegOp::FunctionPrologueEnd
        | RegOp::Yield
        | RegOp::Await
        | RegOp::YieldDelegate
        | RegOp::ImportCall
        | RegOp::ImportMeta
        | RegOp::Unreachable => u8::MAX,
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
