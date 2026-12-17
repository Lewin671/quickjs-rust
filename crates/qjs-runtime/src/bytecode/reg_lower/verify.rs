//! Post-lowering structural, bounds, and static destination-ordering verifier
//! for [`RegCode`].
//!
//! Runs in `debug_assertions` and `test` builds after operand resolution,
//! jump-target relocation, and `written_ranges` computation. A violation here
//! is strictly an internal lowering bug, never a user-JS error, so release
//! builds omit this pass and rely on debug builds, unit tests, and the dual
//! debug-stress runs to enforce it.
//!
//! # What Is Statically Checked
//!
//! 1. **Bounds & temp/local separation**: Every register operand is `<
//!    num_registers`; every reachable temporary destination is in
//!    `num_locals..num_registers`; every local-slot operand is `< num_locals`
//!    (and `< 128` where required by 128-bit inline masks); every constant,
//!    string, named-get/set site, jump target, and try-handler target is in
//!    bounds; every register written by an instruction is covered by
//!    `written_ranges`.
//! 2. **Flag hygiene & destination-targeting admissibility**: No reserved flag
//!    bits are set on flagged instructions; only the 8 admitted post-effect
//!    opcodes (`Binary`, `BinaryConst`, `Unary`, `ToPropertyKeyForAccess`,
//!    `GetPropNamed`, `GetThisPropNamed`, `GetPropIndex`, `GetProp`) may carry
//!    a destination-targeting local-write flag (`FLAG_BIN_ASSIGN_DST` /
//!    `FLAG_DST_ASSIGN_LOCAL` / `FLAG_GET_ASSIGN_DST`); every targeted local
//!    slot satisfies `!sloppy_global_fallback` (and `!is_received_upvalue()`
//!    for the 6 opcodes that require a fast local destination).
//! 3. **Static destination-write ordering**: For every reachable `ASSIGN_DST`
//!    instruction at `inst_pc` targeting local `dst`, every instruction the
//!    resolver placed in that source op's lowered emission window
//!    `win_start..inst_pc` (between operand reads/materializations and the
//!    instruction's own write) must be a pure operand materialization
//!    (`LoadLocal`, `LoadConst`, `LoadThis`, `LoadGlobal`) writing a temporary
//!    register `>= num_locals` — never writing or clearing `dst` (or any local
//!    slot). Paired with the `debug_assert!` in `operand_resolve.rs`, this also
//!    guarantees no pending `VirtualOp::Local { slot: dst }` remains on the
//!    virtual stack below the write.
//!
//! # What Is Not Statically Checked Here
//!
//! Runtime execution order *inside* each VM opcode handler (that all throwing,
//! coercion, getter, and user-code steps complete before committing `dst`, and
//! leave `dst` unmodified on exception) is upheld by handler construction and
//! verified differentially by the evaluation-order corpus, Test262, and fuzzers.

use crate::bytecode::ir::Local;
use crate::bytecode::reg_code::{
    BIN_STATIC_IMM, CALL_CONTIGUOUS_ARGS_TAG, FLAG_BIN_ASSIGN_DST, FLAG_BIN_CONST_STATIC,
    FLAG_BIN_LHS_LOCAL, FLAG_BIN_OP_MASK, FLAG_BIN_RHS_LOCAL, FLAG_CALL_ARG0_TEMP,
    FLAG_CALL_ARG1_TEMP, FLAG_CMP_CONST_STATIC, FLAG_CMP_LHS_LOCAL, FLAG_CMP_OP_MASK,
    FLAG_CMP_POP_FALLTHROUGH, FLAG_CMP_RHS_LOCAL, FLAG_DST_ASSIGN_LOCAL,
    FLAG_FUSED_MATH_ARG0_CONST, FLAG_FUSED_MATH_ARG1_CONST, FLAG_GET_ASSIGN_DST,
    FLAG_GET_KEY_LOCAL, FLAG_GET_NAMED_STATIC, FLAG_GET_OBJ_LOCAL, FLAG_GET_PROP_STATIC,
    FLAG_LOCAL_OP_STATIC, FLAG_MATH_BIN_OP_MASK, FLAG_SET_DISCARD, FLAG_SET_KEY_LOCAL,
    FLAG_SET_NAMED_OBJ_LOCAL, FLAG_SET_NAMED_OBJ_THIS, FLAG_SET_NAMED_STATIC,
    FLAG_SET_NAMED_VAL_LOCAL, FLAG_SET_OBJ_LOCAL, FLAG_SET_PROP_STATIC, FLAG_SET_STRICT,
    FLAG_SET_VAL_LOCAL, FLAG_SPEC_BIN_STATIC, FLAG_SPEC_CMP_STATIC, FLAG_SRC_LOCAL,
    FLAG_SRC_STATIC, FLAG_STORE_CONST_ASSIGN, FLAG_UNARY_OP_MASK, FLAG_UNARY_SRC_LOCAL,
    FLAG_UNARY_STATIC, FLAG_UPDATE_OP_MASK, FLAG_UPDATE_POSTFIX, FLAG_UPDATE_PRODUCE_VALUE,
    FLAG_UPDATE_STATIC, FUSED_GLOBAL_MATH_BIT, FUSED_GLOBAL_MATH_CACHE_MASK,
    FUSED_GLOBAL_MATH_OP_MASK, FUSED_GLOBAL_MATH_OP_SHIFT, FusedMathOp, GuardedMathBinaryOp,
    NO_REG, RegInst, RegOp,
};

use super::single_op::SideTables;

fn is_in_written_ranges(reg: u16, ranges: &[std::ops::Range<u16>]) -> bool {
    ranges.iter().any(|range| range.contains(&reg))
}

fn assign_dst_slot(inst: RegInst) -> Option<(u16, bool)> {
    match inst.op {
        RegOp::Binary
        | RegOp::Add
        | RegOp::Sub
        | RegOp::Mul
        | RegOp::BinaryConst
        | RegOp::AddConst
        | RegOp::StrictEqConst
            if (inst.flags & FLAG_BIN_ASSIGN_DST) != 0 =>
        {
            Some((inst.a, false))
        }
        RegOp::Unary
        | RegOp::ToPropertyKeyForAccess
        | RegOp::GetPropNamed
        | RegOp::GetThisPropNamed
        | RegOp::GetPropIndex
            if (inst.flags & FLAG_DST_ASSIGN_LOCAL) != 0 =>
        {
            Some((inst.a, true))
        }
        RegOp::GetProp if (inst.flags & FLAG_GET_ASSIGN_DST) != 0 => Some((inst.a, true)),
        _ => None,
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn verify_reg_code(
    insts: &[RegInst],
    locals: &[Local],
    num_locals: u16,
    num_registers: u16,
    num_constants: usize,
    depths: &[Option<usize>],
    pc_start: &[usize],
    tables: &SideTables,
    written_ranges: &[std::ops::Range<u16>],
) {
    assert_eq!(
        usize::from(num_locals),
        locals.len(),
        "num_locals mismatch with locals slice"
    );
    assert!(
        num_locals <= num_registers,
        "num_locals ({num_locals}) > num_registers ({num_registers})"
    );

    // Map each lowered instruction index to its originating source op's
    // emission window start and reachability.
    let mut inst_win_start = vec![0_usize; insts.len()];
    let mut inst_reachable = vec![false; insts.len()];
    let src_len = depths.len();
    for src_pc in 0..src_len {
        let start = pc_start[src_pc];
        let end = pc_start[src_pc + 1];
        assert!(
            start <= end && end <= insts.len(),
            "invalid pc_start window [{start}..{end}] for src_pc {src_pc} (insts={})",
            insts.len()
        );
        let reachable = depths[src_pc].is_some();
        for idx in start..end {
            inst_win_start[idx] = start;
            inst_reachable[idx] = reachable;
        }
    }

    let check_reg = |reg: u16, ctx: &str| {
        assert!(
            reg < num_registers,
            "register {reg} out of bounds ({num_registers}) in {ctx}"
        );
    };
    let check_temp_dst = |reg: u16, reachable: bool, ctx: &str| {
        assert!(
            reg < num_registers,
            "temp dst {reg} out of bounds ({num_registers}) in {ctx}"
        );
        if reachable {
            assert!(
                reg >= num_locals,
                "temp dst {reg} aliases local slot (< {num_locals}) in {ctx}"
            );
        }
    };
    let check_local_128 = |slot: u16, ctx: &str| {
        assert!(
            slot < num_locals && slot < 128,
            "fast local slot {slot} out of bounds (locals={num_locals}) in {ctx}"
        );
    };
    let check_local = |slot: u16, ctx: &str| {
        assert!(
            slot < num_locals,
            "local slot {slot} out of bounds (locals={num_locals}) in {ctx}"
        );
    };
    let check_written = |reg: u16, ctx: &str| {
        if reg < num_registers {
            assert!(
                is_in_written_ranges(reg, written_ranges),
                "written register {reg} missing from written_ranges in {ctx}"
            );
        }
    };

    for (pc, &inst) in insts.iter().enumerate() {
        let reachable = inst_reachable[pc];

        // Static destination-targeting admissibility & emission-window ordering check.
        if let Some((dst, require_fast_local)) = assign_dst_slot(inst) {
            check_local_128(dst, "ASSIGN_DST target");
            let local = &locals[dst as usize];
            assert!(
                !local.sloppy_global_fallback,
                "ASSIGN_DST targets sloppy-global-fallback local slot {dst} at pc {pc}"
            );
            if require_fast_local {
                assert!(
                    !local.is_received_upvalue(),
                    "ASSIGN_DST targets received-upvalue local slot {dst} on {:?} at pc {pc}",
                    inst.op
                );
            }
            if reachable {
                let win_start = inst_win_start[pc];
                for (mid_pc, &mid) in insts[win_start..pc].iter().enumerate() {
                    let abs_pc = win_start + mid_pc;
                    assert!(
                        matches!(
                            mid.op,
                            RegOp::LoadLocal
                                | RegOp::LoadConst
                                | RegOp::LoadThis
                                | RegOp::LoadGlobal
                        ),
                        "non-materialization op {:?} at pc {abs_pc} inside ASSIGN_DST emission window [{win_start}..{pc}] for {:?} dst={dst}",
                        mid.op,
                        inst.op
                    );
                    assert!(
                        mid.a >= num_locals && mid.a < num_registers,
                        "materialization op {:?} at pc {abs_pc} writes non-temp register {} inside ASSIGN_DST window for dst={dst}",
                        mid.op,
                        mid.a
                    );
                    assert_ne!(
                        mid.a, dst,
                        "intervening instruction at pc {abs_pc} overwrites ASSIGN_DST target {dst} before pc {pc}"
                    );
                }
            }
        }

        match inst.op {
            RegOp::Binary | RegOp::Add | RegOp::Sub | RegOp::Mul => {
                if let Some(expected_code) = inst.op.specialized_binary_op_code() {
                    let op_code = (inst.flags & !FLAG_SPEC_BIN_STATIC) & FLAG_BIN_OP_MASK;
                    assert_eq!(
                        op_code, expected_code,
                        "specialized op {:?} has mismatched op_code {op_code} (expected {expected_code}) at pc {pc}",
                        inst.op,
                    );
                }
                assert_eq!(
                    inst.flags
                        & !(FLAG_BIN_OP_MASK
                            | FLAG_BIN_LHS_LOCAL
                            | FLAG_BIN_RHS_LOCAL
                            | FLAG_BIN_ASSIGN_DST),
                    0,
                    "reserved flags on {:?} at pc {pc}: {:#x}",
                    inst.op,
                    inst.flags
                );
                assert!(
                    inst.imm == 0 || (inst.op == RegOp::Binary && inst.imm == BIN_STATIC_IMM),
                    "reserved imm on {:?} at pc {pc}: {}",
                    inst.op,
                    inst.imm
                );
                let lhs_local = (inst.flags & FLAG_BIN_LHS_LOCAL) != 0;
                let rhs_local = (inst.flags & FLAG_BIN_RHS_LOCAL) != 0;
                let assign_dst = (inst.flags & FLAG_BIN_ASSIGN_DST) != 0;
                if assign_dst {
                    check_local_128(inst.a, "Binary assign_dst");
                } else {
                    check_temp_dst(inst.a, reachable, "Binary dst");
                }
                check_written(inst.a, "Binary dst");
                if lhs_local {
                    check_local_128(inst.b, "Binary lhs_local");
                } else {
                    check_reg(inst.b, "Binary lhs");
                }
                if rhs_local {
                    check_local_128(inst.c, "Binary rhs_local");
                } else {
                    check_reg(inst.c, "Binary rhs");
                }
            }
            RegOp::BinaryConst | RegOp::AddConst | RegOp::StrictEqConst => {
                if let Some(expected_code) = inst.op.specialized_binary_op_code() {
                    let op_code = (inst.flags & !FLAG_SPEC_BIN_STATIC) & FLAG_BIN_OP_MASK;
                    assert_eq!(
                        op_code, expected_code,
                        "specialized op {:?} has mismatched op_code {op_code} (expected {expected_code}) at pc {pc}",
                        inst.op,
                    );
                }
                let allowed_flags = if inst.op == RegOp::BinaryConst {
                    FLAG_BIN_OP_MASK
                        | FLAG_BIN_LHS_LOCAL
                        | FLAG_BIN_CONST_STATIC
                        | FLAG_BIN_ASSIGN_DST
                } else {
                    FLAG_BIN_OP_MASK | FLAG_BIN_LHS_LOCAL | FLAG_BIN_ASSIGN_DST
                };
                assert_eq!(
                    inst.flags & !allowed_flags,
                    0,
                    "reserved flags on {:?} at pc {pc}: {:#x}",
                    inst.op,
                    inst.flags
                );
                let lhs_local = (inst.flags & FLAG_BIN_LHS_LOCAL) != 0;
                let assign_dst = (inst.flags & FLAG_BIN_ASSIGN_DST) != 0;
                if assign_dst {
                    check_local_128(inst.a, "BinaryConst assign_dst");
                } else {
                    check_temp_dst(inst.a, reachable, "BinaryConst dst");
                }
                check_written(inst.a, "BinaryConst dst");
                if lhs_local {
                    check_local_128(inst.b, "BinaryConst lhs_local");
                } else {
                    check_reg(inst.b, "BinaryConst lhs");
                }
                assert!(
                    usize::from(inst.c) < num_constants,
                    "BinaryConst const_idx {} out of bounds ({num_constants}) at pc {pc}",
                    inst.c
                );
            }
            RegOp::CompareJumpFalse | RegOp::CmpLtJumpFalse => {
                if let Some(expected_code) = inst.op.specialized_binary_op_code() {
                    let op_code = (inst.flags & !FLAG_SPEC_CMP_STATIC) & FLAG_CMP_OP_MASK;
                    assert_eq!(
                        op_code, expected_code,
                        "specialized op {:?} has mismatched op_code {op_code} (expected {expected_code}) at pc {pc}",
                        inst.op,
                    );
                }
                assert_eq!(
                    inst.flags
                        & !(FLAG_CMP_OP_MASK
                            | FLAG_CMP_LHS_LOCAL
                            | FLAG_CMP_RHS_LOCAL
                            | FLAG_CMP_POP_FALLTHROUGH),
                    0,
                    "reserved flags on {:?} at pc {pc}: {:#x}",
                    inst.op,
                    inst.flags
                );
                check_temp_dst(inst.a, reachable, "CompareJumpFalse dst");
                check_written(inst.a, "CompareJumpFalse dst");
                if (inst.flags & FLAG_CMP_LHS_LOCAL) != 0 {
                    check_local_128(inst.b, "CompareJumpFalse lhs_local");
                } else {
                    check_reg(inst.b, "CompareJumpFalse lhs");
                }
                if (inst.flags & FLAG_CMP_RHS_LOCAL) != 0 {
                    check_local_128(inst.c, "CompareJumpFalse rhs_local");
                } else {
                    check_reg(inst.c, "CompareJumpFalse rhs");
                }
                assert!(
                    (inst.imm as usize) <= insts.len(),
                    "CompareJumpFalse target {} out of bounds at pc {pc}",
                    inst.imm
                );
            }
            RegOp::CompareConstJumpFalse | RegOp::CmpConstStrictEqJumpFalse => {
                if let Some(expected_code) = inst.op.specialized_binary_op_code() {
                    let op_code = (inst.flags & !FLAG_SPEC_CMP_STATIC) & FLAG_CMP_OP_MASK;
                    assert_eq!(
                        op_code, expected_code,
                        "specialized op {:?} has mismatched op_code {op_code} (expected {expected_code}) at pc {pc}",
                        inst.op,
                    );
                }
                let allowed_flags = if inst.op == RegOp::CompareConstJumpFalse {
                    FLAG_CMP_OP_MASK
                        | FLAG_CMP_LHS_LOCAL
                        | FLAG_CMP_CONST_STATIC
                        | FLAG_CMP_POP_FALLTHROUGH
                } else {
                    FLAG_CMP_OP_MASK | FLAG_CMP_LHS_LOCAL | FLAG_CMP_POP_FALLTHROUGH
                };
                assert_eq!(
                    inst.flags & !allowed_flags,
                    0,
                    "reserved flags on {:?} at pc {pc}: {:#x}",
                    inst.op,
                    inst.flags
                );
                check_temp_dst(inst.a, reachable, "CompareConstJumpFalse dst");
                check_written(inst.a, "CompareConstJumpFalse dst");
                if (inst.flags & FLAG_CMP_LHS_LOCAL) != 0 {
                    check_local_128(inst.b, "CompareConstJumpFalse lhs_local");
                } else {
                    check_reg(inst.b, "CompareConstJumpFalse lhs");
                }
                assert!(usize::from(inst.c) < num_constants);
                assert!((inst.imm as usize) <= insts.len());
            }
            RegOp::CompareGlobalConstJumpFalse => {
                check_temp_dst(inst.a, reachable, "CompareGlobalConstJumpFalse dst");
                check_written(inst.a, "CompareGlobalConstJumpFalse dst");
                assert!(usize::from(inst.b) < tables.strings.len());
                assert!(usize::from(inst.c) < num_constants);
                assert!((inst.imm as usize) <= insts.len());
            }
            RegOp::Jump | RegOp::AbruptJump | RegOp::BeginFinally => {
                assert!((inst.imm as usize) <= insts.len());
            }
            RegOp::JumpIfFalse | RegOp::JumpIfTrue | RegOp::JumpIfNotNullish => {
                assert_eq!(
                    inst.flags & !(FLAG_SRC_LOCAL | FLAG_SRC_STATIC),
                    0,
                    "reserved flags on JumpIf* at pc {pc}: {:#x}",
                    inst.flags
                );
                if (inst.flags & FLAG_SRC_LOCAL) != 0 {
                    check_local_128(inst.a, "JumpIf* src_local");
                } else {
                    check_reg(inst.a, "JumpIf* cond");
                }
                assert!((inst.imm as usize) <= insts.len());
            }
            RegOp::Return => {
                assert_eq!(
                    inst.flags & !(FLAG_SRC_LOCAL | FLAG_SRC_STATIC),
                    0,
                    "reserved flags on Return at pc {pc}: {:#x}",
                    inst.flags
                );
                if (inst.flags & FLAG_SRC_LOCAL) != 0 {
                    check_local_128(inst.a, "Return src_local");
                } else {
                    check_reg(inst.a, "Return val");
                }
            }
            RegOp::RequireObjectCoercible => {
                assert_eq!(
                    inst.flags & !(FLAG_SRC_LOCAL | FLAG_SRC_STATIC),
                    0,
                    "reserved flags on RequireObjectCoercible at pc {pc}: {:#x}",
                    inst.flags
                );
                if (inst.flags & FLAG_SRC_LOCAL) != 0 {
                    check_local_128(inst.a, "RequireObjectCoercible src_local");
                } else {
                    check_reg(inst.a, "RequireObjectCoercible val");
                }
            }
            RegOp::ToPropertyKeyForAccess => {
                assert_eq!(
                    inst.flags & !(FLAG_SRC_LOCAL | FLAG_DST_ASSIGN_LOCAL),
                    0,
                    "reserved flags on ToPropertyKeyForAccess at pc {pc}: {:#x}",
                    inst.flags
                );
                if (inst.flags & FLAG_DST_ASSIGN_LOCAL) != 0 {
                    check_local_128(inst.a, "ToPropertyKeyForAccess assign_dst");
                } else {
                    check_temp_dst(inst.a, reachable, "ToPropertyKeyForAccess dst");
                }
                check_written(inst.a, "ToPropertyKeyForAccess dst");
                if (inst.flags & FLAG_SRC_LOCAL) != 0 {
                    check_local_128(inst.b, "ToPropertyKeyForAccess src_local");
                } else {
                    check_reg(inst.b, "ToPropertyKeyForAccess src");
                }
            }
            RegOp::Unary => {
                assert_eq!(
                    inst.flags
                        & !(FLAG_UNARY_OP_MASK
                            | FLAG_UNARY_SRC_LOCAL
                            | FLAG_UNARY_STATIC
                            | FLAG_DST_ASSIGN_LOCAL),
                    0,
                    "reserved flags on Unary at pc {pc}: {:#x}",
                    inst.flags
                );
                if (inst.flags & FLAG_DST_ASSIGN_LOCAL) != 0 {
                    check_local_128(inst.a, "Unary assign_dst");
                } else {
                    check_temp_dst(inst.a, reachable, "Unary dst");
                }
                check_written(inst.a, "Unary dst");
                if (inst.flags & FLAG_UNARY_SRC_LOCAL) != 0 {
                    check_local_128(inst.b, "Unary src_local");
                } else {
                    check_reg(inst.b, "Unary src");
                }
            }
            RegOp::StoreLocal | RegOp::AssignLocal => {
                assert_eq!(
                    inst.flags & !(FLAG_SRC_LOCAL | FLAG_LOCAL_OP_STATIC),
                    0,
                    "reserved flags on Store/AssignLocal at pc {pc}: {:#x}",
                    inst.flags
                );
                check_local(inst.a, "Store/AssignLocal dst");
                check_written(inst.a, "Store/AssignLocal dst");
                if (inst.flags & FLAG_SRC_LOCAL) != 0 {
                    check_local_128(inst.b, "Store/AssignLocal src_local");
                } else {
                    check_reg(inst.b, "Store/AssignLocal src");
                }
            }
            RegOp::StoreConstLocal => {
                assert_eq!(
                    inst.flags & !(FLAG_STORE_CONST_ASSIGN | FLAG_LOCAL_OP_STATIC),
                    0,
                    "invalid StoreConstLocal flags at pc {pc}: {:#x}",
                    inst.flags
                );
                check_local_128(inst.a, "StoreConstLocal dst");
                check_written(inst.a, "StoreConstLocal dst");
                assert!((inst.imm as usize) < num_constants);
            }
            RegOp::UpdateLocal => {
                assert_eq!(
                    inst.flags
                        & !(FLAG_UPDATE_OP_MASK
                            | FLAG_UPDATE_PRODUCE_VALUE
                            | FLAG_UPDATE_POSTFIX
                            | FLAG_UPDATE_STATIC),
                    0,
                    "reserved flags on UpdateLocal at pc {pc}: {:#x}",
                    inst.flags
                );
                check_local_128(inst.a, "UpdateLocal slot");
                check_written(inst.a, "UpdateLocal slot");
                if (inst.flags & FLAG_UPDATE_PRODUCE_VALUE) != 0 {
                    check_temp_dst(inst.b, reachable, "UpdateLocal dst");
                    check_written(inst.b, "UpdateLocal dst");
                } else {
                    assert_eq!(inst.b, NO_REG, "UpdateLocal unused dst must be NO_REG");
                }
            }
            RegOp::GetPropNamed => {
                assert_eq!(
                    inst.flags & !(FLAG_DST_ASSIGN_LOCAL | FLAG_GET_NAMED_STATIC),
                    0,
                    "reserved flags on GetPropNamed at pc {pc}: {:#x}",
                    inst.flags
                );
                if (inst.flags & FLAG_DST_ASSIGN_LOCAL) != 0 {
                    check_local_128(inst.a, "GetPropNamed assign_dst");
                } else {
                    check_temp_dst(inst.a, reachable, "GetPropNamed dst");
                }
                check_written(inst.a, "GetPropNamed dst");
                if inst.b == NO_REG {
                    check_local(inst.c, "GetPropNamed local_slot");
                } else {
                    check_reg(inst.b, "GetPropNamed obj");
                    assert_eq!(inst.c, NO_REG);
                }
                assert!((inst.imm as usize) < tables.named_get_sites.len());
            }
            RegOp::GetThisPropNamed => {
                assert_eq!(
                    inst.flags & !(FLAG_DST_ASSIGN_LOCAL | FLAG_GET_NAMED_STATIC),
                    0,
                    "reserved flags on GetThisPropNamed at pc {pc}: {:#x}",
                    inst.flags
                );
                if (inst.flags & FLAG_DST_ASSIGN_LOCAL) != 0 {
                    check_local_128(inst.a, "GetThisPropNamed assign_dst");
                } else {
                    check_temp_dst(inst.a, reachable, "GetThisPropNamed dst");
                }
                check_written(inst.a, "GetThisPropNamed dst");
                assert!((inst.imm as usize) < tables.named_get_sites.len());
            }
            RegOp::GetPropIndex => {
                assert_eq!(
                    inst.flags & !(FLAG_DST_ASSIGN_LOCAL | FLAG_GET_NAMED_STATIC),
                    0,
                    "reserved flags on GetPropIndex at pc {pc}: {:#x}",
                    inst.flags
                );
                if (inst.flags & FLAG_DST_ASSIGN_LOCAL) != 0 {
                    check_local_128(inst.a, "GetPropIndex assign_dst");
                } else {
                    check_temp_dst(inst.a, reachable, "GetPropIndex dst");
                }
                check_written(inst.a, "GetPropIndex dst");
                if inst.b == NO_REG {
                    check_local(inst.c, "GetPropIndex local_slot");
                } else {
                    check_reg(inst.b, "GetPropIndex obj");
                    assert_eq!(inst.c, NO_REG);
                }
            }
            RegOp::GetProp => {
                assert_eq!(
                    inst.flags
                        & !(FLAG_GET_OBJ_LOCAL
                            | FLAG_GET_KEY_LOCAL
                            | FLAG_GET_PROP_STATIC
                            | FLAG_GET_ASSIGN_DST),
                    0,
                    "reserved flags on GetProp at pc {pc}: {:#x}",
                    inst.flags
                );
                if (inst.flags & FLAG_GET_ASSIGN_DST) != 0 {
                    check_local_128(inst.a, "GetProp assign_dst");
                } else {
                    check_temp_dst(inst.a, reachable, "GetProp dst");
                }
                check_written(inst.a, "GetProp dst");
                if (inst.flags & FLAG_GET_OBJ_LOCAL) != 0 {
                    check_local_128(inst.b, "GetProp obj_local");
                } else {
                    check_reg(inst.b, "GetProp obj");
                }
                if (inst.flags & FLAG_GET_KEY_LOCAL) != 0 {
                    check_local_128(inst.c, "GetProp key_local");
                } else {
                    check_reg(inst.c, "GetProp key");
                }
            }
            RegOp::SetProp => {
                assert_eq!(
                    inst.flags
                        & !(FLAG_SET_STRICT
                            | FLAG_SET_OBJ_LOCAL
                            | FLAG_SET_VAL_LOCAL
                            | FLAG_SET_KEY_LOCAL
                            | FLAG_SET_PROP_STATIC
                            | FLAG_SET_DISCARD),
                    0,
                    "reserved flags on SetProp at pc {pc}: {:#x}",
                    inst.flags
                );
                if (inst.flags & FLAG_SET_OBJ_LOCAL) != 0 {
                    check_local_128((inst.imm & 0xffff) as u16, "SetProp obj_local");
                } else {
                    check_reg(inst.a, "SetProp obj");
                }
                if (inst.flags & FLAG_SET_KEY_LOCAL) != 0 {
                    check_local_128((inst.imm >> 16) as u16, "SetProp key_local");
                } else {
                    check_reg(inst.b, "SetProp key");
                }
                if (inst.flags & FLAG_SET_VAL_LOCAL) != 0 {
                    check_local_128(inst.c, "SetProp val_local");
                } else {
                    check_reg(inst.c, "SetProp val");
                }
                if (inst.flags & FLAG_SET_DISCARD) == 0 {
                    check_temp_dst(inst.a, reachable, "SetProp dst");
                    check_written(inst.a, "SetProp dst");
                }
            }
            RegOp::SetPropNamed | RegOp::SetPropIndex => {
                assert_eq!(
                    inst.flags
                        & !(FLAG_SET_STRICT
                            | FLAG_SET_NAMED_OBJ_LOCAL
                            | FLAG_SET_NAMED_OBJ_THIS
                            | FLAG_SET_NAMED_VAL_LOCAL
                            | FLAG_SET_NAMED_STATIC
                            | FLAG_SET_DISCARD),
                    0,
                    "reserved flags on SetPropNamed/Index at pc {pc}: {:#x}",
                    inst.flags
                );
                if (inst.flags & FLAG_SET_NAMED_OBJ_THIS) != 0 {
                    assert_eq!(inst.b, NO_REG);
                } else if (inst.flags & FLAG_SET_NAMED_OBJ_LOCAL) != 0 {
                    check_local_128(inst.b, "SetPropNamed/Index obj_local");
                } else {
                    check_reg(inst.b, "SetPropNamed/Index obj");
                }
                if (inst.flags & FLAG_SET_NAMED_VAL_LOCAL) != 0 {
                    check_local_128(inst.c, "SetPropNamed/Index val_local");
                } else {
                    check_reg(inst.c, "SetPropNamed/Index val");
                }
                if (inst.flags & FLAG_SET_DISCARD) == 0 {
                    check_temp_dst(inst.a, reachable, "SetPropNamed/Index dst");
                    check_written(inst.a, "SetPropNamed/Index dst");
                }
                if inst.op == RegOp::SetPropNamed {
                    assert!((inst.imm as usize) < tables.named_set_sites.len());
                }
            }
            RegOp::CallLocal => {
                let argc_tag = inst.flags & 0x03;
                if argc_tag == CALL_CONTIGUOUS_ARGS_TAG {
                    assert_eq!(
                        inst.flags & !(0x03 | 0x40),
                        0,
                        "reserved flags on contiguous CallLocal at pc {pc}: {:#x}",
                        inst.flags
                    );
                    check_local_128(inst.b, "CallLocal callee");
                    assert!(
                        (3..=u32::from(u16::MAX)).contains(&inst.imm),
                        "contiguous CallLocal argc out of range at pc {pc}: {}",
                        inst.imm
                    );
                    assert_eq!(
                        inst.a.checked_add(1),
                        Some(inst.c),
                        "contiguous CallLocal arg_start must equal dst + 1 at pc {pc}"
                    );
                    assert!(
                        usize::from(inst.c) >= usize::from(num_locals),
                        "contiguous CallLocal arg_start must be temp at pc {pc}"
                    );
                    let argc = inst.imm as u16;
                    for k in 0..argc {
                        let arg_reg = inst
                            .c
                            .checked_add(k)
                            .expect("contiguous CallLocal arg overflow");
                        check_temp_dst(arg_reg, reachable, "CallLocal contiguous arg");
                    }
                    check_written(inst.a, "CallLocal dst");
                } else {
                    assert_eq!(
                        inst.flags & !(0x03 | 0x40 | FLAG_CALL_ARG0_TEMP | FLAG_CALL_ARG1_TEMP),
                        0,
                        "reserved flags on CallLocal at pc {pc}: {:#x}",
                        inst.flags
                    );
                    let argc = usize::from(argc_tag);
                    assert!(argc <= 2);
                    let arg0_temp = (inst.flags & FLAG_CALL_ARG0_TEMP) != 0;
                    let arg1_temp = (inst.flags & FLAG_CALL_ARG1_TEMP) != 0;
                    assert!(
                        argc >= 1 || !arg0_temp,
                        "CallLocal arg0_temp set with argc=0 at pc {pc}"
                    );
                    assert!(
                        argc >= 2 || !arg1_temp,
                        "CallLocal arg1_temp set with argc<2 at pc {pc}"
                    );
                    assert!(
                        !(argc >= 2 && arg0_temp && arg1_temp && inst.c == inst.imm as u16),
                        "CallLocal duplicate temp args at pc {pc}"
                    );
                    check_local_128(inst.b, "CallLocal callee");
                    if argc >= 1 {
                        if arg0_temp {
                            check_temp_dst(inst.c, reachable, "CallLocal arg0 temp");
                        } else {
                            check_local_128(inst.c, "CallLocal arg0");
                        }
                    }
                    if argc >= 2 {
                        assert!(inst.imm <= u32::from(u16::MAX));
                        if arg1_temp {
                            check_temp_dst(inst.imm as u16, reachable, "CallLocal arg1 temp");
                        } else {
                            check_local_128(inst.imm as u16, "CallLocal arg1");
                        }
                    }
                    check_written(inst.a, "CallLocal dst");
                }
            }
            RegOp::CallGlobal => {
                let argc_tag = inst.flags & 0x03;
                if argc_tag == CALL_CONTIGUOUS_ARGS_TAG {
                    assert_eq!(
                        inst.flags & !(0x03 | 0x40),
                        0,
                        "reserved flags on contiguous CallGlobal at pc {pc}: {:#x}",
                        inst.flags
                    );
                    assert!((inst.imm as usize) < tables.strings.len());
                    assert!(
                        inst.c >= 3,
                        "contiguous CallGlobal argc must be >= 3 at pc {pc}: {}",
                        inst.c
                    );
                    assert_eq!(
                        inst.a.checked_add(1),
                        Some(inst.b),
                        "contiguous CallGlobal arg_start must equal dst + 1 at pc {pc}"
                    );
                    assert!(
                        usize::from(inst.b) >= usize::from(num_locals),
                        "contiguous CallGlobal arg_start must be temp at pc {pc}"
                    );
                    for k in 0..inst.c {
                        let arg_reg = inst
                            .b
                            .checked_add(k)
                            .expect("contiguous CallGlobal arg overflow");
                        check_temp_dst(arg_reg, reachable, "CallGlobal contiguous arg");
                    }
                    check_written(inst.a, "CallGlobal dst");
                } else {
                    assert_eq!(
                        inst.flags & !(0x03 | 0x40 | FLAG_CALL_ARG0_TEMP | FLAG_CALL_ARG1_TEMP),
                        0,
                        "reserved flags on CallGlobal at pc {pc}: {:#x}",
                        inst.flags
                    );
                    let argc = usize::from(argc_tag);
                    assert!(argc <= 2);
                    let arg0_temp = (inst.flags & FLAG_CALL_ARG0_TEMP) != 0;
                    let arg1_temp = (inst.flags & FLAG_CALL_ARG1_TEMP) != 0;
                    assert!(
                        argc >= 1 || !arg0_temp,
                        "CallGlobal arg0_temp set with argc=0 at pc {pc}"
                    );
                    assert!(
                        argc >= 2 || !arg1_temp,
                        "CallGlobal arg1_temp set with argc<2 at pc {pc}"
                    );
                    assert!((inst.imm as usize) < tables.strings.len());
                    assert!(
                        !(argc >= 2 && arg0_temp && arg1_temp && inst.b == inst.c),
                        "CallGlobal duplicate temp args at pc {pc}"
                    );
                    if argc >= 1 {
                        if arg0_temp {
                            check_temp_dst(inst.b, reachable, "CallGlobal arg0 temp");
                        } else {
                            check_local_128(inst.b, "CallGlobal arg0");
                        }
                    }
                    if argc >= 2 {
                        if arg1_temp {
                            check_temp_dst(inst.c, reachable, "CallGlobal arg1 temp");
                        } else {
                            check_local_128(inst.c, "CallGlobal arg1");
                        }
                    }
                    check_written(inst.a, "CallGlobal dst");
                }
            }
            RegOp::CallResolvedSpread
                if (inst.flags & crate::bytecode::reg_code::FLAG_CALL_RESOLVED_LAZY_ARGS) != 0 =>
            {
                assert_eq!(
                    inst.flags & !(0x40 | crate::bytecode::reg_code::FLAG_CALL_RESOLVED_LAZY_ARGS),
                    0,
                    "reserved flags on lazy-args CallResolvedSpread at pc {pc}: {:#x}",
                    inst.flags
                );
                assert_eq!(
                    inst.imm, 2,
                    "lazy-args CallResolvedSpread must have argc == 2"
                );
                assert!(
                    usize::from(inst.c) < usize::from(num_locals),
                    "lazy-args CallResolvedSpread slot out of bounds at pc {pc}"
                );
                assert!(
                    usize::from(inst.b).saturating_add(4) <= usize::from(num_registers),
                    "lazy-args CallResolvedSpread window out of bounds at pc {pc}: base={} num_registers={num_registers}",
                    inst.b
                );
                check_temp_dst(inst.a, reachable, "lazy-args CallResolvedSpread dst");
                check_written(inst.a, "lazy-args CallResolvedSpread dst");
                check_written(inst.b + 3, "lazy-args CallResolvedSpread fallback arg1");
            }
            RegOp::CallResolvedSpread => {
                assert_eq!(
                    inst.flags, 0,
                    "reserved flags on CallResolvedSpread at pc {pc}: {:#x}",
                    inst.flags
                );
            }
            RegOp::CallResolvedGuardedMathUnary if (inst.imm & FUSED_GLOBAL_MATH_BIT) != 0 => {
                let op_code =
                    ((inst.imm >> FUSED_GLOBAL_MATH_OP_SHIFT) & FUSED_GLOBAL_MATH_OP_MASK) as u8;
                let op = FusedMathOp::from_code(op_code).expect("valid FusedMathOp code");
                let cache_idx = (inst.imm & FUSED_GLOBAL_MATH_CACHE_MASK) as usize;
                assert!(cache_idx < tables.strings.len());
                let allowed_flags = FLAG_FUSED_MATH_ARG0_CONST
                    | if op.is_binary() {
                        FLAG_FUSED_MATH_ARG1_CONST
                    } else {
                        0
                    }
                    | 0x40;
                assert_eq!(
                    inst.flags & !allowed_flags,
                    0,
                    "reserved flags on fused global Math at pc {pc}: {:#x}",
                    inst.flags
                );
                if (inst.flags & 0x40) == 0 {
                    check_temp_dst(inst.a, reachable, "fused global Math dst");
                    check_written(inst.a, "fused global Math dst");
                }
                if (inst.flags & FLAG_FUSED_MATH_ARG0_CONST) != 0 {
                    assert!(usize::from(inst.b) < num_constants);
                } else {
                    check_local_128(inst.b, "fused global Math arg0");
                }
                if op.is_binary() {
                    if (inst.flags & FLAG_FUSED_MATH_ARG1_CONST) != 0 {
                        assert!(usize::from(inst.c) < num_constants);
                    } else {
                        check_local_128(inst.c, "fused global Math arg1");
                    }
                } else {
                    assert_eq!(inst.c, 0, "fused unary global Math c must be 0 at pc {pc}");
                }
            }
            RegOp::CallResolvedGuardedMathUnary => match inst.imm {
                1 => {
                    assert_eq!(
                        inst.flags & !0x40,
                        0,
                        "reserved flags on CallResolvedGuardedMathUnary(1) at pc {pc}: {:#x}",
                        inst.flags
                    );
                    assert!(
                        usize::from(inst.b).saturating_add(3) <= usize::from(num_registers),
                        "CallResolvedGuardedMathUnary(1) window out of bounds at pc {pc}: base={} num_registers={num_registers}",
                        inst.b
                    );
                    check_temp_dst(inst.a, reachable, "CallResolvedGuardedMathUnary dst");
                    check_written(inst.a, "CallResolvedGuardedMathUnary dst");
                }
                2 => {
                    assert_eq!(
                        inst.flags & !(FLAG_MATH_BIN_OP_MASK | 0x40),
                        0,
                        "reserved flags on CallResolvedGuardedMathUnary(2) at pc {pc}: {:#x}",
                        inst.flags
                    );
                    assert!(
                        GuardedMathBinaryOp::from_code(inst.flags & FLAG_MATH_BIN_OP_MASK)
                            .is_some(),
                        "invalid math binary op on CallResolvedGuardedMathUnary(2) at pc {pc}: {:#x}",
                        inst.flags
                    );
                    assert!(
                        usize::from(inst.b).saturating_add(4) <= usize::from(num_registers),
                        "CallResolvedGuardedMathUnary(2) window out of bounds at pc {pc}: base={} num_registers={num_registers}",
                        inst.b
                    );
                    check_temp_dst(inst.a, reachable, "CallResolvedGuardedMathUnary dst");
                    check_written(inst.a, "CallResolvedGuardedMathUnary dst");
                }
                other => {
                    panic!("invalid arity imm on CallResolvedGuardedMathUnary at pc {pc}: {other}")
                }
            },
            RegOp::LoadLocal
            | RegOp::LoadConst
            | RegOp::LoadThis
            | RegOp::LoadGlobal
            | RegOp::Dup => {
                check_temp_dst(inst.a, reachable, "materialization dst");
                check_written(inst.a, "materialization dst");
            }
            _ => {}
        }
    }

    for handler in &tables.try_handlers {
        if let Some(c) = handler.catch {
            assert!(c <= insts.len());
        }
        if let Some(f) = handler.finally {
            assert!(f <= insts.len());
        }
        assert!(handler.end <= insts.len());
    }
}
