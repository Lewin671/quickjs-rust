//! Call and method-lookup operand verification for [`super::VerifiedInsts`].

use crate::bytecode::reg_code::{
    CALL_CONTIGUOUS_ARGS_TAG, FLAG_CALL_ARG0_TEMP, FLAG_CALL_ARG1_TEMP, FLAG_FUSED_MATH_ARG0_CONST,
    FLAG_FUSED_MATH_ARG1_CONST, FLAG_MATH_BIN_OP_MASK, FUSED_GLOBAL_MATH_BIT,
    FUSED_GLOBAL_MATH_CACHE_MASK, FUSED_GLOBAL_MATH_OP_MASK, FUSED_GLOBAL_MATH_OP_SHIFT,
    FusedMathOp, GuardedMathBinaryOp, NO_REG, RegInst, RegOp,
};

use super::verify_error::VerifyError;

pub(super) fn verify_call_or_method_inst(
    pc: usize,
    inst: &RegInst,
    num_registers: u16,
    num_constants: usize,
    num_global_caches: usize,
) -> Result<(), VerifyError> {
    match inst.op {
        RegOp::GetMethodNamed
            if inst.b == NO_REG
                && usize::from(inst.a).saturating_add(2) > usize::from(num_registers) =>
        {
            return Err(VerifyError::RegOutOfBounds {
                pc,
                reg: inst.a.saturating_add(1),
                num_registers,
            });
        }
        RegOp::Call | RegOp::CallResolved | RegOp::New => {
            if (inst.flags & 0x40) == 0 && inst.a >= num_registers {
                return Err(VerifyError::RegOutOfBounds {
                    pc,
                    reg: inst.a,
                    num_registers,
                });
            }
            let extra = if matches!(inst.op, RegOp::CallResolved) {
                2_usize
            } else {
                1_usize
            };
            let end = usize::from(inst.b)
                .saturating_add(extra)
                .checked_add(inst.imm as usize);
            if end.is_none_or(|e| e > usize::from(num_registers)) {
                return Err(VerifyError::RegOutOfBounds {
                    pc,
                    reg: inst.b,
                    num_registers,
                });
            }
        }
        RegOp::CallLocal => {
            let argc_tag = inst.flags & 0x03;
            if argc_tag == CALL_CONTIGUOUS_ARGS_TAG {
                if (inst.flags & !(0x03 | 0x40)) != 0 {
                    return Err(VerifyError::InvalidCallFlags {
                        pc,
                        op: inst.op,
                        flags: inst.flags,
                    });
                }
                if inst.b >= num_registers {
                    return Err(VerifyError::RegOutOfBounds {
                        pc,
                        reg: inst.b,
                        num_registers,
                    });
                }
                let argc = inst.imm as usize;
                if !(3..=usize::from(u16::MAX)).contains(&argc) {
                    return Err(VerifyError::InvalidCallArgc {
                        pc,
                        op: inst.op,
                        argc: CALL_CONTIGUOUS_ARGS_TAG,
                    });
                }
                if inst.a.checked_add(1) != Some(inst.c) {
                    return Err(VerifyError::InvalidCallFlags {
                        pc,
                        op: inst.op,
                        flags: inst.flags,
                    });
                }
                let Some(end) = usize::from(inst.c).checked_add(argc) else {
                    return Err(VerifyError::RegOutOfBounds {
                        pc,
                        reg: inst.c,
                        num_registers,
                    });
                };
                if end > usize::from(num_registers) {
                    return Err(VerifyError::RegOutOfBounds {
                        pc,
                        reg: inst.c,
                        num_registers,
                    });
                }
                // `callee_slot` must not alias `dst` or any moved temp argument in
                // `[arg_start, arg_start + argc)`.
                if usize::from(inst.b) >= usize::from(inst.a) && usize::from(inst.b) < end {
                    return Err(VerifyError::InvalidCallFlags {
                        pc,
                        op: inst.op,
                        flags: inst.flags,
                    });
                }
            } else {
                const ALLOWED_FLAGS: u8 = 0x03 | FLAG_CALL_ARG0_TEMP | FLAG_CALL_ARG1_TEMP | 0x40;
                if (inst.flags & !ALLOWED_FLAGS) != 0 {
                    return Err(VerifyError::InvalidCallFlags {
                        pc,
                        op: inst.op,
                        flags: inst.flags,
                    });
                }
                if (inst.flags & 0x40) == 0 && inst.a >= num_registers {
                    return Err(VerifyError::RegOutOfBounds {
                        pc,
                        reg: inst.a,
                        num_registers,
                    });
                }
                if inst.b >= num_registers {
                    return Err(VerifyError::RegOutOfBounds {
                        pc,
                        reg: inst.b,
                        num_registers,
                    });
                }
                let argc = usize::from(argc_tag);
                let arg0_temp = (inst.flags & FLAG_CALL_ARG0_TEMP) != 0;
                let arg1_temp = (inst.flags & FLAG_CALL_ARG1_TEMP) != 0;
                if (argc < 1 && arg0_temp) || (argc < 2 && arg1_temp) {
                    return Err(VerifyError::InvalidCallFlags {
                        pc,
                        op: inst.op,
                        flags: inst.flags,
                    });
                }
                if argc >= 1 && inst.c >= num_registers {
                    return Err(VerifyError::RegOutOfBounds {
                        pc,
                        reg: inst.c,
                        num_registers,
                    });
                }
                if argc >= 2 && (inst.imm as usize) >= usize::from(num_registers) {
                    return Err(VerifyError::RegOutOfBounds {
                        pc,
                        reg: inst.imm as u16,
                        num_registers,
                    });
                }
                if (arg0_temp && inst.b == inst.c)
                    || (arg1_temp && inst.b == inst.imm as u16)
                    || (arg0_temp && arg1_temp && inst.c == inst.imm as u16)
                {
                    return Err(VerifyError::InvalidCallFlags {
                        pc,
                        op: inst.op,
                        flags: inst.flags,
                    });
                }
            }
        }
        RegOp::CallGlobal => {
            let index = inst.imm as usize;
            if index >= num_global_caches {
                return Err(VerifyError::GlobalCacheOutOfBounds {
                    pc,
                    index,
                    num_caches: num_global_caches,
                });
            }
            let argc_tag = inst.flags & 0x03;
            if argc_tag == CALL_CONTIGUOUS_ARGS_TAG {
                if (inst.flags & !(0x03 | 0x40)) != 0 {
                    return Err(VerifyError::InvalidCallFlags {
                        pc,
                        op: inst.op,
                        flags: inst.flags,
                    });
                }
                let argc = usize::from(inst.c);
                if argc < 3 {
                    return Err(VerifyError::InvalidCallArgc {
                        pc,
                        op: inst.op,
                        argc: CALL_CONTIGUOUS_ARGS_TAG,
                    });
                }
                if inst.a.checked_add(1) != Some(inst.b) {
                    return Err(VerifyError::InvalidCallFlags {
                        pc,
                        op: inst.op,
                        flags: inst.flags,
                    });
                }
                let Some(end) = usize::from(inst.b).checked_add(argc) else {
                    return Err(VerifyError::RegOutOfBounds {
                        pc,
                        reg: inst.b,
                        num_registers,
                    });
                };
                if end > usize::from(num_registers) {
                    return Err(VerifyError::RegOutOfBounds {
                        pc,
                        reg: inst.b,
                        num_registers,
                    });
                }
            } else {
                const ALLOWED_FLAGS: u8 = 0x03 | FLAG_CALL_ARG0_TEMP | FLAG_CALL_ARG1_TEMP | 0x40;
                if (inst.flags & !ALLOWED_FLAGS) != 0 {
                    return Err(VerifyError::InvalidCallFlags {
                        pc,
                        op: inst.op,
                        flags: inst.flags,
                    });
                }
                if (inst.flags & 0x40) == 0 && inst.a >= num_registers {
                    return Err(VerifyError::RegOutOfBounds {
                        pc,
                        reg: inst.a,
                        num_registers,
                    });
                }
                let argc = usize::from(argc_tag);
                let arg0_temp = (inst.flags & FLAG_CALL_ARG0_TEMP) != 0;
                let arg1_temp = (inst.flags & FLAG_CALL_ARG1_TEMP) != 0;
                if (argc < 1 && arg0_temp) || (argc < 2 && arg1_temp) {
                    return Err(VerifyError::InvalidCallFlags {
                        pc,
                        op: inst.op,
                        flags: inst.flags,
                    });
                }
                if argc >= 1 && inst.b >= num_registers {
                    return Err(VerifyError::RegOutOfBounds {
                        pc,
                        reg: inst.b,
                        num_registers,
                    });
                }
                if argc >= 2 && inst.c >= num_registers {
                    return Err(VerifyError::RegOutOfBounds {
                        pc,
                        reg: inst.c,
                        num_registers,
                    });
                }
                if arg0_temp && arg1_temp && inst.b == inst.c {
                    return Err(VerifyError::InvalidCallFlags {
                        pc,
                        op: inst.op,
                        flags: inst.flags,
                    });
                }
            }
        }
        RegOp::CallResolvedGuardedMathUnary if (inst.imm & FUSED_GLOBAL_MATH_BIT) != 0 => {
            let op_code =
                ((inst.imm >> FUSED_GLOBAL_MATH_OP_SHIFT) & FUSED_GLOBAL_MATH_OP_MASK) as u8;
            let Some(op) = FusedMathOp::from_code(op_code) else {
                return Err(VerifyError::InvalidCallFlags {
                    pc,
                    op: inst.op,
                    flags: op_code,
                });
            };
            let cache_idx = (inst.imm & FUSED_GLOBAL_MATH_CACHE_MASK) as usize;
            if cache_idx >= num_global_caches {
                return Err(VerifyError::GlobalCacheOutOfBounds {
                    pc,
                    index: cache_idx,
                    num_caches: num_global_caches,
                });
            }
            let allowed_flags = FLAG_FUSED_MATH_ARG0_CONST
                | if op.is_binary() {
                    FLAG_FUSED_MATH_ARG1_CONST
                } else {
                    0
                }
                | 0x40;
            if (inst.flags & !allowed_flags) != 0 || (!op.is_binary() && inst.c != 0) {
                return Err(VerifyError::InvalidCallFlags {
                    pc,
                    op: inst.op,
                    flags: inst.flags,
                });
            }
            if (inst.flags & 0x40) == 0 && inst.a >= num_registers {
                return Err(VerifyError::RegOutOfBounds {
                    pc,
                    reg: inst.a,
                    num_registers,
                });
            }
            if (inst.flags & FLAG_FUSED_MATH_ARG0_CONST) != 0 {
                let cidx = usize::from(inst.b);
                if cidx >= num_constants {
                    return Err(VerifyError::ConstOutOfBounds {
                        pc,
                        index: cidx,
                        num_constants,
                    });
                }
            } else if inst.b >= num_registers {
                return Err(VerifyError::RegOutOfBounds {
                    pc,
                    reg: inst.b,
                    num_registers,
                });
            }
            if op.is_binary() {
                if (inst.flags & FLAG_FUSED_MATH_ARG1_CONST) != 0 {
                    let cidx = usize::from(inst.c);
                    if cidx >= num_constants {
                        return Err(VerifyError::ConstOutOfBounds {
                            pc,
                            index: cidx,
                            num_constants,
                        });
                    }
                } else if inst.c >= num_registers {
                    return Err(VerifyError::RegOutOfBounds {
                        pc,
                        reg: inst.c,
                        num_registers,
                    });
                }
            }
        }
        RegOp::CallResolvedGuardedMathUnary => match inst.imm {
            1 => {
                if (inst.flags & !0x40) != 0 {
                    return Err(VerifyError::InvalidCallFlags {
                        pc,
                        op: inst.op,
                        flags: inst.flags,
                    });
                }
                if (inst.flags & 0x40) == 0 && inst.a >= num_registers {
                    return Err(VerifyError::RegOutOfBounds {
                        pc,
                        reg: inst.a,
                        num_registers,
                    });
                }
                if usize::from(inst.b).saturating_add(3) > usize::from(num_registers) {
                    return Err(VerifyError::RegOutOfBounds {
                        pc,
                        reg: inst.b.saturating_add(2),
                        num_registers,
                    });
                }
            }
            2 => {
                if (inst.flags & !(FLAG_MATH_BIN_OP_MASK | 0x40)) != 0
                    || GuardedMathBinaryOp::from_code(inst.flags & FLAG_MATH_BIN_OP_MASK).is_none()
                {
                    return Err(VerifyError::InvalidCallFlags {
                        pc,
                        op: inst.op,
                        flags: inst.flags,
                    });
                }
                if (inst.flags & 0x40) == 0 && inst.a >= num_registers {
                    return Err(VerifyError::RegOutOfBounds {
                        pc,
                        reg: inst.a,
                        num_registers,
                    });
                }
                if usize::from(inst.b).saturating_add(4) > usize::from(num_registers) {
                    return Err(VerifyError::RegOutOfBounds {
                        pc,
                        reg: inst.b.saturating_add(3),
                        num_registers,
                    });
                }
            }
            other => {
                return Err(VerifyError::InvalidCallArgc {
                    pc,
                    op: inst.op,
                    argc: other.min(u32::from(u8::MAX)) as u8,
                });
            }
        },
        RegOp::CallResolvedSpread
            if (inst.flags & crate::bytecode::reg_code::FLAG_CALL_RESOLVED_LAZY_ARGS) != 0 =>
        {
            if (inst.flags & !(0x40 | crate::bytecode::reg_code::FLAG_CALL_RESOLVED_LAZY_ARGS)) != 0
            {
                return Err(VerifyError::InvalidCallFlags {
                    pc,
                    op: inst.op,
                    flags: inst.flags,
                });
            }
            if inst.imm != 2 {
                return Err(VerifyError::InvalidCallArgc {
                    pc,
                    op: inst.op,
                    argc: inst.imm.min(u32::from(u8::MAX)) as u8,
                });
            }
            if inst.a != NO_REG && inst.a >= num_registers {
                return Err(VerifyError::RegOutOfBounds {
                    pc,
                    reg: inst.a,
                    num_registers,
                });
            }
            if usize::from(inst.b).saturating_add(4) > usize::from(num_registers) {
                return Err(VerifyError::RegOutOfBounds {
                    pc,
                    reg: inst.b.saturating_add(3),
                    num_registers,
                });
            }
        }
        RegOp::CallResolvedSpread if inst.flags != 0 => {
            return Err(VerifyError::InvalidCallFlags {
                pc,
                op: inst.op,
                flags: inst.flags,
            });
        }
        RegOp::CallDirectEval
        | RegOp::CallSpread
        | RegOp::CallDirectEvalSpread
        | RegOp::CallResolvedSpread
        | RegOp::NewSpread
        | RegOp::SuperCall
        | RegOp::SuperCallSpread
            if inst.a != NO_REG && inst.a >= num_registers =>
        {
            return Err(VerifyError::RegOutOfBounds {
                pc,
                reg: inst.a,
                num_registers,
            });
        }
        _ => {}
    }
    Ok(())
}
