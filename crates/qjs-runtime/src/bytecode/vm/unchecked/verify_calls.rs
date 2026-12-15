//! Call and method-lookup operand verification for [`super::VerifiedInsts`].

use crate::bytecode::reg_code::{
    FLAG_CALL_ARG0_TEMP, FLAG_CALL_ARG1_TEMP, FLAG_CALL_CONTIGUOUS_TEMPS,
    FLAG_GET_METHOD_GLOBAL_RECV, FLAG_GET_METHOD_GUARDED_MATH_BINARY,
    FLAG_GET_METHOD_GUARDED_MATH_UNARY, FLAG_MATH_BIN_OP_MASK, GuardedMathBinaryOp,
    MAX_CONTIGUOUS_CALL_ARGC, NO_REG, RegInst, RegOp,
};

use super::verify_error::VerifyError;

pub(super) fn verify_call_or_method_inst(
    pc: usize,
    inst: &RegInst,
    num_registers: u16,
    num_global_caches: usize,
) -> Result<(), VerifyError> {
    match inst.op {
        RegOp::GetMethodNamed => {
            const ALLOWED_FLAGS: u8 = FLAG_GET_METHOD_GLOBAL_RECV
                | FLAG_GET_METHOD_GUARDED_MATH_UNARY
                | FLAG_GET_METHOD_GUARDED_MATH_BINARY;
            let is_global = (inst.flags & FLAG_GET_METHOD_GLOBAL_RECV) != 0;
            let math_bits = inst.flags
                & (FLAG_GET_METHOD_GUARDED_MATH_UNARY | FLAG_GET_METHOD_GUARDED_MATH_BINARY);
            if (inst.flags & !ALLOWED_FLAGS) != 0
                || (math_bits != 0
                    && (!is_global
                        || math_bits
                            == (FLAG_GET_METHOD_GUARDED_MATH_UNARY
                                | FLAG_GET_METHOD_GUARDED_MATH_BINARY)))
            {
                return Err(VerifyError::InvalidCallFlags {
                    pc,
                    op: inst.op,
                    flags: inst.flags,
                });
            }
            if is_global {
                if inst.b != NO_REG {
                    return Err(VerifyError::InvalidCallFlags {
                        pc,
                        op: inst.op,
                        flags: inst.flags,
                    });
                }
                if usize::from(inst.a).saturating_add(2) > usize::from(num_registers) {
                    return Err(VerifyError::RegOutOfBounds {
                        pc,
                        reg: inst.a.saturating_add(1),
                        num_registers,
                    });
                }
                if usize::from(inst.c) >= num_global_caches {
                    return Err(VerifyError::GlobalCacheOutOfBounds {
                        pc,
                        index: usize::from(inst.c),
                        num_caches: num_global_caches,
                    });
                }
            } else if inst.b == NO_REG {
                if usize::from(inst.a).saturating_add(2) > usize::from(num_registers) {
                    return Err(VerifyError::RegOutOfBounds {
                        pc,
                        reg: inst.a.saturating_add(1),
                        num_registers,
                    });
                }
                if inst.c >= num_registers {
                    return Err(VerifyError::RegOutOfBounds {
                        pc,
                        reg: inst.c,
                        num_registers,
                    });
                }
            } else if inst.c != NO_REG {
                return Err(VerifyError::InvalidCallFlags {
                    pc,
                    op: inst.op,
                    flags: inst.flags,
                });
            }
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
            if (inst.flags & FLAG_CALL_CONTIGUOUS_TEMPS) != 0 {
                if (inst.flags & !(FLAG_CALL_CONTIGUOUS_TEMPS | 0x40)) != 0 || inst.imm != 0 {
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
                let argc = usize::from(inst.c);
                if !(3..=MAX_CONTIGUOUS_CALL_ARGC).contains(&argc) {
                    return Err(VerifyError::InvalidCallArgc {
                        pc,
                        op: inst.op,
                        argc: argc.min(usize::from(u8::MAX)) as u8,
                    });
                }
                let end = usize::from(inst.a).saturating_add(1).saturating_add(argc);
                if end > usize::from(num_registers) {
                    return Err(VerifyError::RegOutOfBounds {
                        pc,
                        reg: inst.a.saturating_add(argc as u16),
                        num_registers,
                    });
                }
                if usize::from(inst.b) > usize::from(inst.a) && usize::from(inst.b) < end {
                    return Err(VerifyError::InvalidCallFlags {
                        pc,
                        op: inst.op,
                        flags: inst.flags,
                    });
                }
                return Ok(());
            }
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
            let argc = (inst.flags & 0x03) as usize;
            if argc > 2 {
                return Err(VerifyError::InvalidCallArgc {
                    pc,
                    op: inst.op,
                    argc: argc as u8,
                });
            }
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
        RegOp::CallGlobal => {
            let index = inst.imm as usize;
            if index >= num_global_caches {
                return Err(VerifyError::GlobalCacheOutOfBounds {
                    pc,
                    index,
                    num_caches: num_global_caches,
                });
            }
            if (inst.flags & FLAG_CALL_CONTIGUOUS_TEMPS) != 0 {
                if (inst.flags & !(FLAG_CALL_CONTIGUOUS_TEMPS | 0x40)) != 0 || inst.c != 0 {
                    return Err(VerifyError::InvalidCallFlags {
                        pc,
                        op: inst.op,
                        flags: inst.flags,
                    });
                }
                let argc = usize::from(inst.b);
                if !(3..=MAX_CONTIGUOUS_CALL_ARGC).contains(&argc) {
                    return Err(VerifyError::InvalidCallArgc {
                        pc,
                        op: inst.op,
                        argc: argc.min(usize::from(u8::MAX)) as u8,
                    });
                }
                let end = usize::from(inst.a).saturating_add(1).saturating_add(argc);
                if end > usize::from(num_registers) {
                    return Err(VerifyError::RegOutOfBounds {
                        pc,
                        reg: inst.a.saturating_add(argc as u16),
                        num_registers,
                    });
                }
                return Ok(());
            }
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
            let argc = (inst.flags & 0x03) as usize;
            if argc > 2 {
                return Err(VerifyError::InvalidCallArgc {
                    pc,
                    op: inst.op,
                    argc: argc as u8,
                });
            }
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
