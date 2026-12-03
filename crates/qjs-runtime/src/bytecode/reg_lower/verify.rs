//! Post-lowering structural and bounds verifier for [`RegCode`].
//!
//! Runs after operand resolution and jump-target relocation to enforce
//! register bounds, local-slot flag bounds (`< num_locals` and `< 128` where
//! required by inline bitmasks), jump and exception-handler bounds, side-table
//! bounds, and the destination-targeting invariant (only verified post-effect
//! instructions may write directly to a local slot via `ASSIGN_DST`/`STORE_DST`).

use crate::bytecode::reg_code::{
    FLAG_BIN_ASSIGN_DST, FLAG_BIN_LHS_LOCAL, FLAG_BIN_RHS_LOCAL, FLAG_CMP_LHS_LOCAL,
    FLAG_CMP_RHS_LOCAL, FLAG_DST_ASSIGN_LOCAL, FLAG_GET_ASSIGN_DST, FLAG_GET_KEY_LOCAL,
    FLAG_GET_OBJ_LOCAL, FLAG_SET_DISCARD, FLAG_SET_KEY_LOCAL, FLAG_SET_NAMED_OBJ_LOCAL,
    FLAG_SET_NAMED_OBJ_THIS, FLAG_SET_NAMED_VAL_LOCAL, FLAG_SET_OBJ_LOCAL, FLAG_SET_VAL_LOCAL,
    FLAG_SRC_LOCAL, FLAG_UNARY_SRC_LOCAL, FLAG_UPDATE_PRODUCE_VALUE, NO_REG, RegInst, RegOp,
};

use super::single_op::SideTables;

pub(super) fn verify_reg_code(
    insts: &[RegInst],
    num_locals: u16,
    num_registers: u16,
    num_constants: usize,
    tables: &SideTables,
) {
    let check_reg = |reg: u16, ctx: &str| {
        assert!(
            reg < num_registers,
            "register {reg} out of bounds ({num_registers}) in {ctx}"
        );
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

    for (pc, &inst) in insts.iter().enumerate() {
        match inst.op {
            RegOp::Binary => {
                let lhs_local = (inst.flags & FLAG_BIN_LHS_LOCAL) != 0;
                let rhs_local = (inst.flags & FLAG_BIN_RHS_LOCAL) != 0;
                let assign_dst = (inst.flags & FLAG_BIN_ASSIGN_DST) != 0;
                if assign_dst {
                    check_local_128(inst.a, "Binary assign_dst");
                } else {
                    check_reg(inst.a, "Binary dst");
                }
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
            RegOp::BinaryConst => {
                let lhs_local = (inst.flags & FLAG_BIN_LHS_LOCAL) != 0;
                let assign_dst = (inst.flags & FLAG_BIN_ASSIGN_DST) != 0;
                if assign_dst {
                    check_local_128(inst.a, "BinaryConst assign_dst");
                } else {
                    check_reg(inst.a, "BinaryConst dst");
                }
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
            RegOp::CompareJumpFalse => {
                check_reg(inst.a, "CompareJumpFalse dst");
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
            RegOp::CompareConstJumpFalse => {
                check_reg(inst.a, "CompareConstJumpFalse dst");
                if (inst.flags & FLAG_CMP_LHS_LOCAL) != 0 {
                    check_local_128(inst.b, "CompareConstJumpFalse lhs_local");
                } else {
                    check_reg(inst.b, "CompareConstJumpFalse lhs");
                }
                assert!(usize::from(inst.c) < num_constants);
                assert!((inst.imm as usize) <= insts.len());
            }
            RegOp::CompareGlobalConstJumpFalse => {
                check_reg(inst.a, "CompareGlobalConstJumpFalse dst");
                assert!(usize::from(inst.b) < tables.strings.len());
                assert!(usize::from(inst.c) < num_constants);
                assert!((inst.imm as usize) <= insts.len());
            }
            RegOp::Jump | RegOp::AbruptJump | RegOp::BeginFinally => {
                assert!((inst.imm as usize) <= insts.len());
            }
            RegOp::JumpIfFalse | RegOp::JumpIfTrue | RegOp::JumpIfNotNullish => {
                if (inst.flags & FLAG_SRC_LOCAL) != 0 {
                    check_local_128(inst.a, "JumpIf* src_local");
                } else {
                    check_reg(inst.a, "JumpIf* cond");
                }
                assert!((inst.imm as usize) <= insts.len());
            }
            RegOp::Return => {
                if (inst.flags & FLAG_SRC_LOCAL) != 0 {
                    check_local_128(inst.a, "Return src_local");
                } else {
                    check_reg(inst.a, "Return val");
                }
            }
            RegOp::RequireObjectCoercible => {
                if (inst.flags & FLAG_SRC_LOCAL) != 0 {
                    check_local_128(inst.a, "RequireObjectCoercible src_local");
                } else {
                    check_reg(inst.a, "RequireObjectCoercible val");
                }
            }
            RegOp::ToPropertyKeyForAccess => {
                if (inst.flags & FLAG_DST_ASSIGN_LOCAL) != 0 {
                    check_local_128(inst.a, "ToPropertyKeyForAccess assign_dst");
                } else {
                    check_reg(inst.a, "ToPropertyKeyForAccess dst");
                }
                if (inst.flags & FLAG_SRC_LOCAL) != 0 {
                    check_local_128(inst.b, "ToPropertyKeyForAccess src_local");
                } else {
                    check_reg(inst.b, "ToPropertyKeyForAccess src");
                }
            }
            RegOp::Unary => {
                if (inst.flags & FLAG_DST_ASSIGN_LOCAL) != 0 {
                    check_local_128(inst.a, "Unary assign_dst");
                } else {
                    check_reg(inst.a, "Unary dst");
                }
                if (inst.flags & FLAG_UNARY_SRC_LOCAL) != 0 {
                    check_local_128(inst.b, "Unary src_local");
                } else {
                    check_reg(inst.b, "Unary src");
                }
            }
            RegOp::StoreLocal | RegOp::AssignLocal => {
                check_local(inst.a, "Store/AssignLocal dst");
                if (inst.flags & FLAG_SRC_LOCAL) != 0 {
                    check_local_128(inst.b, "Store/AssignLocal src_local");
                } else {
                    check_reg(inst.b, "Store/AssignLocal src");
                }
            }
            RegOp::StoreConstLocal => {
                check_local_128(inst.a, "StoreConstLocal dst");
                assert!((inst.imm as usize) < num_constants);
            }
            RegOp::UpdateLocal => {
                check_local_128(inst.a, "UpdateLocal slot");
                if (inst.flags & FLAG_UPDATE_PRODUCE_VALUE) != 0 {
                    check_reg(inst.b, "UpdateLocal dst");
                } else {
                    assert_eq!(inst.b, NO_REG, "UpdateLocal unused dst must be NO_REG");
                }
            }
            RegOp::GetPropNamed => {
                if (inst.flags & FLAG_DST_ASSIGN_LOCAL) != 0 {
                    check_local_128(inst.a, "GetPropNamed assign_dst");
                } else {
                    check_reg(inst.a, "GetPropNamed dst");
                }
                if inst.b == NO_REG {
                    check_local(inst.c, "GetPropNamed local_slot");
                } else {
                    check_reg(inst.b, "GetPropNamed obj");
                    assert_eq!(inst.c, NO_REG);
                }
                assert!((inst.imm as usize) < tables.named_get_sites.len());
            }
            RegOp::GetThisPropNamed => {
                if (inst.flags & FLAG_DST_ASSIGN_LOCAL) != 0 {
                    check_local_128(inst.a, "GetThisPropNamed assign_dst");
                } else {
                    check_reg(inst.a, "GetThisPropNamed dst");
                }
                assert!((inst.imm as usize) < tables.named_get_sites.len());
            }
            RegOp::GetPropIndex => {
                if (inst.flags & FLAG_DST_ASSIGN_LOCAL) != 0 {
                    check_local_128(inst.a, "GetPropIndex assign_dst");
                } else {
                    check_reg(inst.a, "GetPropIndex dst");
                }
                if inst.b == NO_REG {
                    check_local(inst.c, "GetPropIndex local_slot");
                } else {
                    check_reg(inst.b, "GetPropIndex obj");
                    assert_eq!(inst.c, NO_REG);
                }
            }
            RegOp::GetProp => {
                if (inst.flags & FLAG_GET_ASSIGN_DST) != 0 {
                    check_local_128(inst.a, "GetProp assign_dst");
                } else {
                    check_reg(inst.a, "GetProp dst");
                }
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
                    check_reg(inst.a, "SetProp dst");
                }
            }
            RegOp::SetPropNamed | RegOp::SetPropIndex => {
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
                    check_reg(inst.a, "SetPropNamed/Index dst");
                }
                if inst.op == RegOp::SetPropNamed {
                    assert!((inst.imm as usize) < tables.named_set_sites.len());
                }
            }
            RegOp::CallLocal => {
                let argc = usize::from(inst.flags & 0x03);
                assert!(argc <= 2);
                check_local_128(inst.b, "CallLocal callee");
                if argc >= 1 {
                    check_local_128(inst.c, "CallLocal arg0");
                }
                if argc >= 2 {
                    check_local_128(inst.imm as u16, "CallLocal arg1");
                }
            }
            RegOp::CallGlobal => {
                let argc = usize::from(inst.flags & 0x03);
                assert!(argc <= 2);
                assert!((inst.imm as usize) < tables.strings.len());
                if argc >= 1 {
                    check_local_128(inst.b, "CallGlobal arg0");
                }
                if argc >= 2 {
                    check_local_128(inst.c, "CallGlobal arg1");
                }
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
