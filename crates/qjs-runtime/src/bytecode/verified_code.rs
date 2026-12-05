//! Memory-bounds-verified register bytecode and lifetime-branded safe access API.
//!
//! This is the **only** module in `qjs-runtime` permitted to use `unsafe`
//! (`#[allow(unsafe_code)]` is scoped strictly to the unchecked indexing
//! accessors below; verification itself is 100% safe Rust).
//!
//! # Soundness Invariants
//!
//! 1. **Unconditional single-pass verification**: Every non-empty [`VerifiedCode`]
//!    is constructed solely by [`VerifiedCode::verify`], which runs in both debug
//!    and release builds over an exhaustive `match inst.op` (no wildcard) and
//!    proves every register, constant, site, cache, and jump operand is in bounds.
//! 2. **Trailing terminal sentinel**: Every non-empty [`VerifiedCode`] appends a
//!    terminal [`RegOp::Unreachable`] sentinel at `insts[orig_len]`. Together with
//!    consuming [`VerifiedCursor::fetch`] on `Unreachable`, this proves by
//!    induction that `cursor.pc < insts.len()` holds for every safe caller.
//! 3. **Structural `'brand` + borrow scope**: [`with_verified_frame`] exclusively
//!    borrows `regs: &mut [Value]` (from `RuntimeServices::active_storage`) and
//!    introduces a rank-2 invariant lifetime `'brand`. Safe code can neither
//!    access `active_storage` inside the branded scope (preventing register-stack
//!    reallocation) nor escape any branded handle across a segment boundary.

use std::marker::PhantomData;

use super::global_binding_cache::GlobalBindingCache;
use super::reg_code::{
    FLAG_BIN_ASSIGN_DST, FLAG_BIN_LHS_LOCAL, FLAG_BIN_RHS_LOCAL, FLAG_CMP_LHS_LOCAL,
    FLAG_CMP_RHS_LOCAL, FLAG_GET_KEY_LOCAL, FLAG_GET_OBJ_LOCAL, FLAG_SET_DISCARD,
    FLAG_SET_KEY_LOCAL, FLAG_SET_NAMED_OBJ_LOCAL, FLAG_SET_NAMED_OBJ_THIS,
    FLAG_SET_NAMED_VAL_LOCAL, FLAG_SET_OBJ_LOCAL, FLAG_SET_VAL_LOCAL, FLAG_SRC_LOCAL,
    FLAG_UNARY_SRC_LOCAL, FLAG_UPDATE_PRODUCE_VALUE, NO_REG, NamedGetSite, NamedSetSite, RegInst,
    RegOp, TryHandlerDef,
};
use crate::Value;

/// Side-table lengths checked by [`VerifiedCode::verify`].
#[derive(Clone, Copy, Debug, Default)]
pub(super) struct TableLengths {
    pub(super) num_constants: usize,
    pub(super) num_strings: usize,
    pub(super) num_global_caches: usize,
    pub(super) num_append_strings: usize,
    pub(super) num_append_globals: usize,
    pub(super) num_with_sites: usize,
    pub(super) num_named_get_sites: usize,
    pub(super) num_named_set_sites: usize,
    pub(super) num_arrays: usize,
    pub(super) num_const_arrays: usize,
    pub(super) num_templates: usize,
    pub(super) num_regexps: usize,
    pub(super) num_object_shapes: usize,
    pub(super) num_enum_caches: usize,
    pub(super) num_object_rests: usize,
    pub(super) num_functions: usize,
    pub(super) num_classes: usize,
    pub(super) num_iter_scopes: usize,
    pub(super) num_try_handlers: usize,
}

/// Zero-allocation error returned by [`VerifiedCode::verify`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum VerifyErrorKind {
    InvalidRegisterCounts,
    RegOutOfBounds,
    LocalOutOfBounds,
    InvalidNoReg,
    ConstOutOfBounds,
    SiteOutOfBounds,
    GlobalCacheOutOfBounds,
    TableOutOfBounds,
    JumpOutOfBounds,
    RangeOverflow,
    InvalidFlags,
    TryHandlerOutOfBounds,
}

/// Structured verification failure with offending instruction index.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct VerifyError {
    pub(super) pc: usize,
    pub(super) kind: VerifyErrorKind,
}

/// Sealed, memory-bounds-verified register bytecode stream.
///
/// Fields are private to this module so no outside code can construct or mutate
/// instructions or register counts without passing [`VerifiedCode::verify`].
#[derive(Clone, Debug, Default)]
pub(super) struct VerifiedCode {
    /// Empty if `orig_len == 0`; otherwise length `orig_len + 1` with
    /// `insts[orig_len] == RegInst::new(RegOp::Unreachable)`.
    insts: Box<[RegInst]>,
    num_locals: u16,
    num_registers: u16,
    num_constants: usize,
    num_named_get_sites: usize,
    num_named_set_sites: usize,
    num_global_caches: usize,
}

impl VerifiedCode {
    /// Constructs an empty verified stream (rejected before entering dispatch).
    pub(super) fn empty(num_locals: u16, num_registers: u16) -> Self {
        debug_assert!(num_locals <= num_registers && num_registers < NO_REG);
        Self {
            insts: Box::new([]),
            num_locals,
            num_registers,
            num_constants: 0,
            num_named_get_sites: 0,
            num_named_set_sites: 0,
            num_global_caches: 0,
        }
    }

    /// Single-pass, zero-allocation memory-bounds verifier run unconditionally
    /// in debug and release builds.
    pub(super) fn verify(
        mut insts: Vec<RegInst>,
        num_locals: u16,
        num_registers: u16,
        tables: TableLengths,
        try_handlers: &[TryHandlerDef],
    ) -> Result<Self, VerifyError> {
        if num_locals > num_registers || num_registers == NO_REG {
            return Err(VerifyError {
                pc: 0,
                kind: VerifyErrorKind::InvalidRegisterCounts,
            });
        }
        let orig_len = insts.len();
        if orig_len == 0 {
            return Ok(Self::empty(num_locals, num_registers));
        }
        if tables.num_try_handlers != try_handlers.len() {
            return Err(VerifyError {
                pc: 0,
                kind: VerifyErrorKind::TryHandlerOutOfBounds,
            });
        }

        let nreg = usize::from(num_registers);
        let nloc = usize::from(num_locals);

        let check_reg = |pc: usize, r: u16| -> Result<(), VerifyError> {
            if usize::from(r) < nreg {
                Ok(())
            } else {
                Err(VerifyError {
                    pc,
                    kind: VerifyErrorKind::RegOutOfBounds,
                })
            }
        };
        let check_local = |pc: usize, r: u16| -> Result<(), VerifyError> {
            if usize::from(r) < nloc {
                Ok(())
            } else {
                Err(VerifyError {
                    pc,
                    kind: VerifyErrorKind::LocalOutOfBounds,
                })
            }
        };
        let check_no_reg = |pc: usize, r: u16| -> Result<(), VerifyError> {
            if r == NO_REG {
                Ok(())
            } else {
                Err(VerifyError {
                    pc,
                    kind: VerifyErrorKind::InvalidNoReg,
                })
            }
        };
        let check_range = |pc: usize, start: u16, count: usize| -> Result<(), VerifyError> {
            if usize::from(start)
                .checked_add(count)
                .is_some_and(|end| end <= nreg)
            {
                Ok(())
            } else {
                Err(VerifyError {
                    pc,
                    kind: VerifyErrorKind::RangeOverflow,
                })
            }
        };
        let check_const = |pc: usize, idx: usize| -> Result<(), VerifyError> {
            if idx < tables.num_constants {
                Ok(())
            } else {
                Err(VerifyError {
                    pc,
                    kind: VerifyErrorKind::ConstOutOfBounds,
                })
            }
        };
        let check_get_site = |pc: usize, idx: usize| -> Result<(), VerifyError> {
            if idx < tables.num_named_get_sites {
                Ok(())
            } else {
                Err(VerifyError {
                    pc,
                    kind: VerifyErrorKind::SiteOutOfBounds,
                })
            }
        };
        let check_set_site = |pc: usize, idx: usize| -> Result<(), VerifyError> {
            if idx < tables.num_named_set_sites {
                Ok(())
            } else {
                Err(VerifyError {
                    pc,
                    kind: VerifyErrorKind::SiteOutOfBounds,
                })
            }
        };
        let check_global = |pc: usize, idx: usize| -> Result<(), VerifyError> {
            if idx < tables.num_global_caches && idx < tables.num_strings {
                Ok(())
            } else {
                Err(VerifyError {
                    pc,
                    kind: VerifyErrorKind::GlobalCacheOutOfBounds,
                })
            }
        };
        let check_table = |pc: usize, idx: usize, len: usize| -> Result<(), VerifyError> {
            if idx < len {
                Ok(())
            } else {
                Err(VerifyError {
                    pc,
                    kind: VerifyErrorKind::TableOutOfBounds,
                })
            }
        };
        let check_jump = |pc: usize, target: usize| -> Result<(), VerifyError> {
            if target <= orig_len {
                Ok(())
            } else {
                Err(VerifyError {
                    pc,
                    kind: VerifyErrorKind::JumpOutOfBounds,
                })
            }
        };

        for (pc, &inst) in insts.iter().enumerate() {
            match inst.op {
                RegOp::BindingBoundary
                | RegOp::ExitWith
                | RegOp::EnterDisposableScope
                | RegOp::DisposeScope
                | RegOp::ExitTry
                | RegOp::EndFinally
                | RegOp::FunctionPrologueEnd
                | RegOp::Unreachable => {}

                RegOp::LoadConst => {
                    check_reg(pc, inst.a)?;
                    check_const(pc, inst.imm as usize)?;
                }
                RegOp::Dup => {
                    check_reg(pc, inst.a)?;
                    check_reg(pc, inst.b)?;
                }
                RegOp::ClearReg
                | RegOp::LoadThis
                | RegOp::LoadNewTarget
                | RegOp::EnterWith
                | RegOp::NewObjectLiteral
                | RegOp::RegisterDisposable
                | RegOp::RegisterAsyncDisposable
                | RegOp::DisposeAsyncRejected
                | RegOp::IteratorClose
                | RegOp::RequireCallable
                | RegOp::FinishClass
                | RegOp::Throw
                | RegOp::Yield
                | RegOp::Await
                | RegOp::ImportMeta => {
                    check_reg(pc, inst.a)?;
                }
                RegOp::LoadLocal | RegOp::LoadLocalOrUndefined => {
                    check_reg(pc, inst.a)?;
                    check_local(pc, inst.b)?;
                }
                RegOp::StoreLocal | RegOp::AssignLocal => {
                    check_local(pc, inst.a)?;
                    if (inst.flags & FLAG_SRC_LOCAL) != 0 {
                        check_local(pc, inst.b)?;
                    } else {
                        check_reg(pc, inst.b)?;
                    }
                }
                RegOp::StoreConstLocal => {
                    check_local(pc, inst.a)?;
                    check_const(pc, inst.imm as usize)?;
                }
                RegOp::ClearLocal => {
                    check_local(pc, inst.a)?;
                }
                RegOp::GetThisPropNamed => {
                    check_reg(pc, inst.a)?;
                    check_get_site(pc, inst.imm as usize)?;
                }
                RegOp::GetThisMethodNamed => {
                    check_range(pc, inst.a, 2)?;
                    check_get_site(pc, inst.imm as usize)?;
                }
                RegOp::AppendStringLiteralLocal => {
                    if inst.flags == 0 {
                        check_reg(pc, inst.a)?;
                    } else {
                        check_no_reg(pc, inst.a)?;
                    }
                    check_local(pc, inst.b)?;
                    check_table(pc, inst.imm as usize, tables.num_append_strings)?;
                }
                RegOp::AppendStringLiteralGlobal => {
                    if (inst.flags & 2) == 0 {
                        check_reg(pc, inst.a)?;
                    } else {
                        check_no_reg(pc, inst.a)?;
                    }
                    check_table(pc, inst.imm as usize, tables.num_append_globals)?;
                }
                RegOp::DefineGlobalVar
                | RegOp::TypeofGlobal
                | RegOp::DeleteIdent
                | RegOp::SuperGet => {
                    check_reg(pc, inst.a)?;
                    check_table(pc, inst.imm as usize, tables.num_strings)?;
                }
                RegOp::LoadGlobal | RegOp::StoreGlobalStrict => {
                    check_reg(pc, inst.a)?;
                    check_global(pc, inst.imm as usize)?;
                }
                RegOp::StoreGlobalSloppy | RegOp::StoreLocalOrGlobalSloppy => {
                    check_reg(pc, inst.a)?;
                    check_local(pc, inst.b)?;
                    check_global(pc, inst.imm as usize)?;
                }
                RegOp::UpdateGlobal => {
                    check_global(pc, inst.imm as usize)?;
                    let kind = inst.flags >> 2;
                    if kind > 2 {
                        return Err(VerifyError {
                            pc,
                            kind: VerifyErrorKind::InvalidFlags,
                        });
                    }
                    if kind != 0 {
                        check_local(pc, inst.b)?;
                    }
                }
                RegOp::ResolveIdentWith => {
                    check_table(pc, inst.imm as usize, tables.num_with_sites)?;
                }
                RegOp::LoadIdentWith
                | RegOp::LoadResolvedIdentWith
                | RegOp::StoreIdentWith
                | RegOp::StoreResolvedIdentWith
                | RegOp::TypeofIdentWith
                | RegOp::DeleteIdentWith => {
                    check_reg(pc, inst.a)?;
                    check_table(pc, inst.imm as usize, tables.num_with_sites)?;
                }
                RegOp::NewArray => {
                    check_range(pc, inst.a, usize::from(inst.b).max(1))?;
                    check_table(pc, inst.imm as usize, tables.num_arrays)?;
                }
                RegOp::NewConstArray => {
                    check_reg(pc, inst.a)?;
                    check_table(pc, inst.imm as usize, tables.num_const_arrays)?;
                }
                RegOp::ExtendArray => {
                    let needed = usize::from(inst.b).checked_add(1).ok_or(VerifyError {
                        pc,
                        kind: VerifyErrorKind::RangeOverflow,
                    })?;
                    check_range(pc, inst.a, needed)?;
                    check_table(pc, inst.imm as usize, tables.num_arrays)?;
                }
                RegOp::NewTemplateObject => {
                    check_reg(pc, inst.a)?;
                    check_table(pc, inst.imm as usize, tables.num_templates)?;
                }
                RegOp::NewRegExp => {
                    check_reg(pc, inst.a)?;
                    check_table(pc, inst.imm as usize, tables.num_regexps)?;
                }
                RegOp::NewObjectDataLiteral => {
                    check_range(pc, inst.a, usize::from(inst.b).max(1))?;
                    check_table(pc, inst.imm as usize, tables.num_object_shapes)?;
                }
                RegOp::DisposeAsyncStep | RegOp::SuperReference => {
                    check_range(pc, inst.a, 2)?;
                }
                RegOp::SetComputedFunctionName
                | RegOp::CopyObjectSpread
                | RegOp::GetIterator
                | RegOp::GetAsyncIterator
                | RegOp::SuperCallSpread
                | RegOp::Typeof
                | RegOp::ToString
                | RegOp::ToPropertyKey
                | RegOp::ToNumeric
                | RegOp::Update => {
                    check_reg(pc, inst.a)?;
                    check_reg(pc, inst.b)?;
                }
                RegOp::DefineObjectProperty
                | RegOp::ForInKeyIsEnumerable
                | RegOp::DeleteProp
                | RegOp::CallSpread
                | RegOp::CallDirectEvalSpread
                | RegOp::NewSpread => {
                    check_reg(pc, inst.a)?;
                    check_reg(pc, inst.b)?;
                    check_reg(pc, inst.c)?;
                }
                RegOp::EnumerateKeys => {
                    check_reg(pc, inst.a)?;
                    check_reg(pc, inst.b)?;
                    check_table(pc, inst.imm as usize, tables.num_enum_caches)?;
                }
                RegOp::GetPropNamed => {
                    check_reg(pc, inst.a)?;
                    if inst.b == NO_REG {
                        check_local(pc, inst.c)?;
                    } else {
                        check_reg(pc, inst.b)?;
                        check_no_reg(pc, inst.c)?;
                    }
                    check_get_site(pc, inst.imm as usize)?;
                }
                RegOp::GetMethodNamed => {
                    check_get_site(pc, inst.imm as usize)?;
                    if inst.c != NO_REG {
                        check_no_reg(pc, inst.b)?;
                        check_local(pc, inst.c)?;
                        check_range(pc, inst.a, 2)?;
                    } else {
                        check_reg(pc, inst.a)?;
                        check_reg(pc, inst.b)?;
                    }
                }
                RegOp::GetPropIndex => {
                    check_reg(pc, inst.a)?;
                    if inst.b == NO_REG {
                        check_local(pc, inst.c)?;
                    } else {
                        check_reg(pc, inst.b)?;
                        check_no_reg(pc, inst.c)?;
                    }
                }
                RegOp::GetProp => {
                    check_reg(pc, inst.a)?;
                    if (inst.flags & FLAG_GET_OBJ_LOCAL) != 0 {
                        check_local(pc, inst.b)?;
                    } else {
                        check_reg(pc, inst.b)?;
                    }
                    if (inst.flags & FLAG_GET_KEY_LOCAL) != 0 {
                        check_local(pc, inst.c)?;
                    } else {
                        check_reg(pc, inst.c)?;
                    }
                }
                RegOp::SetProp => {
                    if (inst.flags & FLAG_SET_OBJ_LOCAL) != 0 {
                        check_local(pc, (inst.imm & 0xffff) as u16)?;
                    } else {
                        check_reg(pc, inst.a)?;
                    }
                    if (inst.flags & FLAG_SET_KEY_LOCAL) != 0 {
                        check_local(pc, (inst.imm >> 16) as u16)?;
                    } else {
                        check_reg(pc, inst.b)?;
                    }
                    if (inst.flags & FLAG_SET_VAL_LOCAL) != 0 {
                        check_local(pc, inst.c)?;
                    } else {
                        check_reg(pc, inst.c)?;
                    }
                    if (inst.flags & FLAG_SET_DISCARD) == 0 {
                        check_reg(pc, inst.a)?;
                    }
                }
                RegOp::SetPropNamed | RegOp::SetPropIndex => {
                    if (inst.flags & FLAG_SET_NAMED_OBJ_THIS) != 0 {
                        check_no_reg(pc, inst.b)?;
                    } else if (inst.flags & FLAG_SET_NAMED_OBJ_LOCAL) != 0 {
                        check_local(pc, inst.b)?;
                    } else {
                        check_reg(pc, inst.b)?;
                    }
                    if (inst.flags & FLAG_SET_NAMED_VAL_LOCAL) != 0 {
                        check_local(pc, inst.c)?;
                    } else {
                        check_reg(pc, inst.c)?;
                    }
                    if (inst.flags & FLAG_SET_DISCARD) == 0 {
                        check_reg(pc, inst.a)?;
                    }
                    if inst.op == RegOp::SetPropNamed {
                        check_set_site(pc, inst.imm as usize)?;
                    }
                }
                RegOp::GetPrivate | RegOp::PrivateIn | RegOp::SuperSet => {
                    check_reg(pc, inst.a)?;
                    check_reg(pc, inst.b)?;
                    check_table(pc, inst.imm as usize, tables.num_strings)?;
                }
                RegOp::SetPrivate => {
                    check_reg(pc, inst.a)?;
                    check_reg(pc, inst.b)?;
                    check_reg(pc, inst.c)?;
                    check_table(pc, inst.imm as usize, tables.num_strings)?;
                }
                RegOp::AsyncIteratorComplete => {
                    check_reg(pc, inst.a)?;
                    check_reg(pc, inst.b)?;
                    check_local(pc, inst.c)?;
                }
                RegOp::IteratorStep | RegOp::IteratorRest => {
                    check_reg(pc, inst.a)?;
                    check_reg(pc, inst.b)?;
                    check_reg(pc, inst.c)?;
                    if (inst.imm as usize) >= nloc {
                        return Err(VerifyError {
                            pc,
                            kind: VerifyErrorKind::LocalOutOfBounds,
                        });
                    }
                }
                RegOp::ObjectRestExcluding => {
                    check_reg(pc, inst.a)?;
                    check_reg(pc, inst.b)?;
                    check_table(pc, inst.imm as usize, tables.num_object_rests)?;
                }
                RegOp::RequireObjectCoercible | RegOp::Return => {
                    if (inst.flags & FLAG_SRC_LOCAL) != 0 {
                        check_local(pc, inst.a)?;
                    } else {
                        check_reg(pc, inst.a)?;
                    }
                }
                RegOp::Call | RegOp::New => {
                    if (inst.flags & 0x40) == 0 {
                        check_reg(pc, inst.a)?;
                    }
                    let needed = (inst.imm as usize).checked_add(1).ok_or(VerifyError {
                        pc,
                        kind: VerifyErrorKind::RangeOverflow,
                    })?;
                    check_range(pc, inst.b, needed)?;
                }
                RegOp::CallDirectEval => {
                    check_reg(pc, inst.a)?;
                    let needed = (inst.imm as usize).checked_add(1).ok_or(VerifyError {
                        pc,
                        kind: VerifyErrorKind::RangeOverflow,
                    })?;
                    check_range(pc, inst.b, needed)?;
                }
                RegOp::CallLocal => {
                    let argc = usize::from(inst.flags & 0x03);
                    if argc > 2 {
                        return Err(VerifyError {
                            pc,
                            kind: VerifyErrorKind::InvalidFlags,
                        });
                    }
                    check_local(pc, inst.b)?;
                    if argc >= 1 {
                        check_local(pc, inst.c)?;
                    }
                    if argc >= 2 && (inst.imm as usize) >= nloc {
                        return Err(VerifyError {
                            pc,
                            kind: VerifyErrorKind::LocalOutOfBounds,
                        });
                    }
                    check_range(pc, inst.a, 1 + argc)?;
                }
                RegOp::CallGlobal => {
                    let argc = usize::from(inst.flags & 0x03);
                    if argc > 2 {
                        return Err(VerifyError {
                            pc,
                            kind: VerifyErrorKind::InvalidFlags,
                        });
                    }
                    check_table(pc, inst.imm as usize, tables.num_strings)?;
                    if argc >= 1 {
                        check_local(pc, inst.b)?;
                    }
                    if argc >= 2 {
                        check_local(pc, inst.c)?;
                    }
                    check_range(pc, inst.a, 1 + argc)?;
                }
                RegOp::CallResolved => {
                    if (inst.flags & 0x40) == 0 {
                        check_reg(pc, inst.a)?;
                    }
                    let needed = (inst.imm as usize).checked_add(2).ok_or(VerifyError {
                        pc,
                        kind: VerifyErrorKind::RangeOverflow,
                    })?;
                    check_range(pc, inst.b, needed)?;
                }
                RegOp::CallResolvedGuardedMathUnary => {
                    check_reg(pc, inst.a)?;
                    check_range(pc, inst.b, 3)?;
                }
                RegOp::CallResolvedSpread => {
                    check_reg(pc, inst.a)?;
                    check_reg(pc, inst.c)?;
                    check_range(pc, inst.b, 3)?;
                }
                RegOp::SuperCall => {
                    check_reg(pc, inst.a)?;
                    check_range(pc, inst.b, (inst.imm as usize).max(1))?;
                }
                RegOp::NewFunction => {
                    check_reg(pc, inst.a)?;
                    check_table(pc, inst.imm as usize, tables.num_functions)?;
                }
                RegOp::NewClass => {
                    check_table(pc, inst.imm as usize, tables.num_classes)?;
                }
                RegOp::BeginClass | RegOp::DefineClassElement => {
                    if inst.flags != 0 {
                        check_reg(pc, inst.a)?;
                    } else {
                        check_no_reg(pc, inst.a)?;
                    }
                }
                RegOp::SuperMethod => {
                    check_range(pc, inst.a, 2)?;
                    check_table(pc, inst.imm as usize, tables.num_strings)?;
                }
                RegOp::SuperGetComputed | RegOp::SuperMethodComputed => {
                    check_range(pc, inst.a, 3)?;
                }
                RegOp::SuperSetComputed => {
                    check_range(pc, inst.a, 4)?;
                }
                RegOp::ToPropertyKeyForAccess => {
                    check_reg(pc, inst.a)?;
                    if (inst.flags & FLAG_SRC_LOCAL) != 0 {
                        check_local(pc, inst.b)?;
                    } else {
                        check_reg(pc, inst.b)?;
                    }
                }
                RegOp::Unary => {
                    check_reg(pc, inst.a)?;
                    if (inst.flags & FLAG_UNARY_SRC_LOCAL) != 0 {
                        check_local(pc, inst.b)?;
                    } else {
                        check_reg(pc, inst.b)?;
                    }
                }
                RegOp::UpdateLocal => {
                    check_local(pc, inst.a)?;
                    if (inst.flags & FLAG_UPDATE_PRODUCE_VALUE) != 0 {
                        check_reg(pc, inst.b)?;
                    } else {
                        check_no_reg(pc, inst.b)?;
                    }
                }
                RegOp::Binary | RegOp::Add | RegOp::Sub | RegOp::Mul => {
                    if (inst.flags & FLAG_BIN_ASSIGN_DST) != 0 {
                        check_local(pc, inst.a)?;
                    } else {
                        check_reg(pc, inst.a)?;
                    }
                    if (inst.flags & FLAG_BIN_LHS_LOCAL) != 0 {
                        check_local(pc, inst.b)?;
                    } else {
                        check_reg(pc, inst.b)?;
                    }
                    if (inst.flags & FLAG_BIN_RHS_LOCAL) != 0 {
                        check_local(pc, inst.c)?;
                    } else {
                        check_reg(pc, inst.c)?;
                    }
                }
                RegOp::BinaryConst | RegOp::AddConst | RegOp::StrictEqConst => {
                    if (inst.flags & FLAG_BIN_ASSIGN_DST) != 0 {
                        check_local(pc, inst.a)?;
                    } else {
                        check_reg(pc, inst.a)?;
                    }
                    if (inst.flags & FLAG_BIN_LHS_LOCAL) != 0 {
                        check_local(pc, inst.b)?;
                    } else {
                        check_reg(pc, inst.b)?;
                    }
                    check_const(pc, usize::from(inst.c))?;
                }
                RegOp::BinaryGlobal => {
                    check_reg(pc, inst.a)?;
                    check_global(pc, usize::from(inst.b))?;
                    match inst.flags >> 5 {
                        0 => check_global(pc, usize::from(inst.c))?,
                        1 => check_local(pc, inst.c)?,
                        2 => check_const(pc, usize::from(inst.c))?,
                        _ => {
                            return Err(VerifyError {
                                pc,
                                kind: VerifyErrorKind::InvalidFlags,
                            });
                        }
                    }
                }
                RegOp::Jump | RegOp::AbruptJump | RegOp::BeginFinally => {
                    check_jump(pc, inst.imm as usize)?;
                }
                RegOp::JumpIfFalse | RegOp::JumpIfTrue | RegOp::JumpIfNotNullish => {
                    if (inst.flags & FLAG_SRC_LOCAL) != 0 {
                        check_local(pc, inst.a)?;
                    } else {
                        check_reg(pc, inst.a)?;
                    }
                    check_jump(pc, inst.imm as usize)?;
                }
                RegOp::CompareJumpFalse | RegOp::CmpLtJumpFalse => {
                    check_reg(pc, inst.a)?;
                    if (inst.flags & FLAG_CMP_LHS_LOCAL) != 0 {
                        check_local(pc, inst.b)?;
                    } else {
                        check_reg(pc, inst.b)?;
                    }
                    if (inst.flags & FLAG_CMP_RHS_LOCAL) != 0 {
                        check_local(pc, inst.c)?;
                    } else {
                        check_reg(pc, inst.c)?;
                    }
                    check_jump(pc, inst.imm as usize)?;
                }
                RegOp::CompareConstJumpFalse | RegOp::CmpConstStrictEqJumpFalse => {
                    check_reg(pc, inst.a)?;
                    if (inst.flags & FLAG_CMP_LHS_LOCAL) != 0 {
                        check_local(pc, inst.b)?;
                    } else {
                        check_reg(pc, inst.b)?;
                    }
                    check_const(pc, usize::from(inst.c))?;
                    check_jump(pc, inst.imm as usize)?;
                }
                RegOp::CompareGlobalConstJumpFalse => {
                    check_reg(pc, inst.a)?;
                    check_global(pc, usize::from(inst.b))?;
                    check_const(pc, usize::from(inst.c))?;
                    check_jump(pc, inst.imm as usize)?;
                }
                RegOp::FreshIterationScope => {
                    check_table(pc, inst.imm as usize, tables.num_iter_scopes)?;
                }
                RegOp::EnterTry => {
                    let idx = inst.imm as usize;
                    check_table(pc, idx, tables.num_try_handlers)?;
                    if try_handlers[idx].catch.is_some() {
                        check_reg(pc, inst.a)?;
                    } else if usize::from(inst.a) > nreg {
                        return Err(VerifyError {
                            pc,
                            kind: VerifyErrorKind::RegOutOfBounds,
                        });
                    }
                }
                RegOp::ThrowReferenceError => {
                    check_table(pc, inst.imm as usize, tables.num_strings)?;
                }
                RegOp::YieldDelegate => {
                    check_reg(pc, inst.a)?;
                    check_local(pc, inst.b)?;
                    check_local(pc, inst.c)?;
                }
                RegOp::ImportCall => {
                    check_reg(pc, inst.a)?;
                    if inst.flags != 0 {
                        check_reg(pc, inst.b)?;
                    } else {
                        check_no_reg(pc, inst.b)?;
                    }
                }
            }
        }

        for (idx, handler) in try_handlers.iter().enumerate() {
            if handler.catch.is_some_and(|c| c > orig_len)
                || handler.finally.is_some_and(|f| f > orig_len)
                || handler.end > orig_len
            {
                return Err(VerifyError {
                    pc: idx,
                    kind: VerifyErrorKind::TryHandlerOutOfBounds,
                });
            }
        }

        // Append trailing terminal sentinel so `insts[orig_len]` is always
        // `RegOp::Unreachable` and every verified jump target `<= orig_len`
        // satisfies `target < insts.len()`.
        insts.push(RegInst::new(RegOp::Unreachable));

        Ok(Self {
            insts: insts.into_boxed_slice(),
            num_locals,
            num_registers,
            num_constants: tables.num_constants,
            num_named_get_sites: tables.num_named_get_sites,
            num_named_set_sites: tables.num_named_set_sites,
            num_global_caches: tables.num_global_caches,
        })
    }

    /// Original instruction slice without the trailing terminal sentinel.
    #[inline(always)]
    pub(super) fn code_insts(&self) -> &[RegInst] {
        if self.insts.is_empty() {
            &[]
        } else {
            &self.insts[..self.insts.len() - 1]
        }
    }

    #[inline(always)]
    pub(super) fn orig_len(&self) -> usize {
        self.insts.len().saturating_sub(1)
    }

    #[inline(always)]
    pub(super) fn num_locals(&self) -> u16 {
        self.num_locals
    }

    #[inline(always)]
    pub(super) fn num_registers(&self) -> u16 {
        self.num_registers
    }
}

/// Invariant lifetime brand tying verified indices to one [`with_verified_frame`] scope.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Brand<'brand>(PhantomData<fn(&'brand ()) -> &'brand ()>);

/// Register index statically proven `< code.num_registers <= regs.len()`.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct RegIdx<'brand>(u16, Brand<'brand>);

impl<'brand> RegIdx<'brand> {
    #[inline(always)]
    pub(super) fn index(self) -> usize {
        usize::from(self.0)
    }

    #[inline(always)]
    pub(super) fn raw(self) -> u16 {
        self.0
    }
}

/// Constant-pool index statically proven `< constants.len()`.
#[derive(Clone, Copy)]
pub(super) struct ConstIdx<'brand>(u32, Brand<'brand>);

impl<'brand> ConstIdx<'brand> {
    #[inline(always)]
    pub(super) fn index(self) -> usize {
        self.0 as usize
    }
}

/// Named-get site index statically proven `< named_get_sites.len()`.
#[derive(Clone, Copy)]
pub(super) struct NamedGetIdx<'brand>(u32, Brand<'brand>);

/// Named-set site index statically proven `< named_set_sites.len()`.
#[derive(Clone, Copy)]
pub(super) struct NamedSetIdx<'brand>(u32, Brand<'brand>);

/// Global-binding cache index statically proven `< global_caches.len()`.
#[derive(Clone, Copy)]
pub(super) struct GlobalCacheIdx<'brand>(u32, Brand<'brand>);

/// Jump target PC statically proven `< code.insts.len()`.
#[derive(Clone, Copy)]
pub(super) struct PcIdx<'brand>(u32, Brand<'brand>);

impl<'brand> PcIdx<'brand> {
    #[inline(always)]
    pub(super) fn index(self) -> usize {
        self.0 as usize
    }
}

/// Receiver operand for `GetPropNamed` (eliminates `NO_REG` from `RegIdx`).
#[derive(Clone, Copy)]
pub(super) enum ReceiverOperand<'brand> {
    Temp(RegIdx<'brand>),
    Local(RegIdx<'brand>),
}

/// Decoded instruction with branded, bounds-proven operands for every hot op.
pub(super) enum VerifiedOp<'brand> {
    BindingBoundary {
        flags: u8,
        imm: u32,
    },
    LoadConst {
        dst: RegIdx<'brand>,
        constant: ConstIdx<'brand>,
    },
    Dup {
        dst: RegIdx<'brand>,
        src: RegIdx<'brand>,
    },
    ClearReg {
        reg: RegIdx<'brand>,
    },
    ClearLocal {
        slot: RegIdx<'brand>,
    },
    LoadLocal {
        dst: RegIdx<'brand>,
        slot: RegIdx<'brand>,
    },
    StoreLocal {
        slot: RegIdx<'brand>,
        src: RegIdx<'brand>,
        src_is_local: bool,
    },
    AssignLocal {
        slot: RegIdx<'brand>,
        src: RegIdx<'brand>,
        src_is_local: bool,
    },
    StoreConstLocal {
        slot: RegIdx<'brand>,
        constant: ConstIdx<'brand>,
        assign: bool,
    },
    LoadThis {
        dst: RegIdx<'brand>,
    },
    GlobalOp(RegInst),
    GetPropNamed {
        dst: RegIdx<'brand>,
        receiver: ReceiverOperand<'brand>,
        site: NamedGetIdx<'brand>,
        flags: u8,
    },
    GetThisPropNamed {
        dst: RegIdx<'brand>,
        site: NamedGetIdx<'brand>,
        flags: u8,
    },
    GetThisMethodNamed {
        dst: RegIdx<'brand>,
        site: NamedGetIdx<'brand>,
    },
    GetMethodNamed {
        dst: u16,
        recv_reg: u16,
        local_slot_reg: u16,
        site: NamedGetIdx<'brand>,
    },
    SetPropNamed {
        inst: RegInst,
        site: NamedSetIdx<'brand>,
    },
    GetPropIndex {
        dst: u16,
        obj_reg: u16,
        local_slot_reg: u16,
        index: u32,
        flags: u8,
    },
    GetProp {
        dst: RegIdx<'brand>,
        obj: RegIdx<'brand>,
        key: RegIdx<'brand>,
        flags: u8,
    },
    SetProp {
        dst_raw: u16,
        key_raw: u16,
        obj: RegIdx<'brand>,
        key: RegIdx<'brand>,
        val: RegIdx<'brand>,
        imm: u32,
        flags: u8,
    },
    SetPropIndex {
        dst: u16,
        obj_reg: u16,
        val_reg: u16,
        index: u32,
        flags: u8,
    },
    Call {
        dst: u16,
        callee: RegIdx<'brand>,
        argc: u32,
        flags: u8,
    },
    CallResolved {
        dst: u16,
        base: u16,
        callee: RegIdx<'brand>,
        argc: u32,
        flags: u8,
    },
    CallResolvedGuardedMathUnary {
        dst: u16,
        base: u16,
    },
    CallLocalOrGlobalOrNew,
    Unary {
        dst: RegIdx<'brand>,
        src: RegIdx<'brand>,
        flags: u8,
    },
    ToPropertyKeyForAccess {
        dst: RegIdx<'brand>,
        src: RegIdx<'brand>,
        flags: u8,
    },
    ToNumeric {
        dst: RegIdx<'brand>,
        src: RegIdx<'brand>,
    },
    Update {
        dst: RegIdx<'brand>,
        src: RegIdx<'brand>,
        flags: u8,
    },
    UpdateLocal {
        slot: RegIdx<'brand>,
        dst: Option<RegIdx<'brand>>,
        flags: u8,
    },
    Add {
        dst: RegIdx<'brand>,
        lhs: RegIdx<'brand>,
        rhs: RegIdx<'brand>,
        flags: u8,
    },
    Sub {
        dst: RegIdx<'brand>,
        lhs: RegIdx<'brand>,
        rhs: RegIdx<'brand>,
        flags: u8,
    },
    Mul {
        dst: RegIdx<'brand>,
        lhs: RegIdx<'brand>,
        rhs: RegIdx<'brand>,
        flags: u8,
    },
    AddConst {
        dst: RegIdx<'brand>,
        lhs: RegIdx<'brand>,
        constant: ConstIdx<'brand>,
        flags: u8,
    },
    StrictEqConst {
        dst: RegIdx<'brand>,
        lhs: RegIdx<'brand>,
        constant: ConstIdx<'brand>,
        flags: u8,
    },
    Binary {
        dst: RegIdx<'brand>,
        lhs: RegIdx<'brand>,
        rhs: RegIdx<'brand>,
        flags: u8,
    },
    BinaryConst {
        dst: RegIdx<'brand>,
        lhs: RegIdx<'brand>,
        constant: ConstIdx<'brand>,
        flags: u8,
    },
    CmpLtJumpFalse {
        dst: RegIdx<'brand>,
        lhs: RegIdx<'brand>,
        rhs: RegIdx<'brand>,
        target: PcIdx<'brand>,
        flags: u8,
    },
    CmpConstStrictEqJumpFalse {
        dst: RegIdx<'brand>,
        lhs: RegIdx<'brand>,
        constant: ConstIdx<'brand>,
        target: PcIdx<'brand>,
        flags: u8,
    },
    CompareJumpFalse {
        dst: RegIdx<'brand>,
        lhs: RegIdx<'brand>,
        rhs: RegIdx<'brand>,
        target: PcIdx<'brand>,
        flags: u8,
    },
    CompareConstJumpFalse {
        dst: RegIdx<'brand>,
        lhs: RegIdx<'brand>,
        constant: ConstIdx<'brand>,
        target: PcIdx<'brand>,
        flags: u8,
    },
    CompareGlobalConstJumpFalse {
        dst: RegIdx<'brand>,
        cache: GlobalCacheIdx<'brand>,
        constant: ConstIdx<'brand>,
        target: PcIdx<'brand>,
        flags: u8,
    },
    Jump {
        target: PcIdx<'brand>,
    },
    JumpIfFalse {
        cond: RegIdx<'brand>,
        target: PcIdx<'brand>,
        src_is_local: bool,
    },
    JumpIfTrue {
        cond: RegIdx<'brand>,
        target: PcIdx<'brand>,
        src_is_local: bool,
    },
    JumpIfNotNullish {
        cond: RegIdx<'brand>,
        target: PcIdx<'brand>,
        src_is_local: bool,
    },
    RequireObjectCoercible {
        val: RegIdx<'brand>,
        src_is_local: bool,
    },
    RequireCallable {
        val: RegIdx<'brand>,
    },
    InlineGeneral(RegInst),
    Return,
    Slow,
}

impl<'brand> VerifiedOp<'brand> {
    #[inline(always)]
    fn decode(inst: RegInst, b: Brand<'brand>) -> Self {
        match inst.op {
            RegOp::BindingBoundary => Self::BindingBoundary {
                flags: inst.flags,
                imm: inst.imm,
            },
            RegOp::LoadConst => Self::LoadConst {
                dst: RegIdx(inst.a, b),
                constant: ConstIdx(inst.imm, b),
            },
            RegOp::Dup => Self::Dup {
                dst: RegIdx(inst.a, b),
                src: RegIdx(inst.b, b),
            },
            RegOp::ClearReg => Self::ClearReg {
                reg: RegIdx(inst.a, b),
            },
            RegOp::ClearLocal => Self::ClearLocal {
                slot: RegIdx(inst.a, b),
            },
            RegOp::LoadLocal => Self::LoadLocal {
                dst: RegIdx(inst.a, b),
                slot: RegIdx(inst.b, b),
            },
            RegOp::StoreLocal => Self::StoreLocal {
                slot: RegIdx(inst.a, b),
                src: RegIdx(inst.b, b),
                src_is_local: (inst.flags & FLAG_SRC_LOCAL) != 0,
            },
            RegOp::AssignLocal => Self::AssignLocal {
                slot: RegIdx(inst.a, b),
                src: RegIdx(inst.b, b),
                src_is_local: (inst.flags & FLAG_SRC_LOCAL) != 0,
            },
            RegOp::StoreConstLocal => Self::StoreConstLocal {
                slot: RegIdx(inst.a, b),
                constant: ConstIdx(inst.imm, b),
                assign: inst.flags != 0,
            },
            RegOp::LoadThis => Self::LoadThis {
                dst: RegIdx(inst.a, b),
            },
            RegOp::LoadGlobal
            | RegOp::StoreGlobalStrict
            | RegOp::StoreGlobalSloppy
            | RegOp::StoreLocalOrGlobalSloppy
            | RegOp::UpdateGlobal
            | RegOp::BinaryGlobal => Self::GlobalOp(inst),
            RegOp::GetPropNamed => Self::GetPropNamed {
                dst: RegIdx(inst.a, b),
                receiver: if inst.b == NO_REG {
                    ReceiverOperand::Local(RegIdx(inst.c, b))
                } else {
                    ReceiverOperand::Temp(RegIdx(inst.b, b))
                },
                site: NamedGetIdx(inst.imm, b),
                flags: inst.flags,
            },
            RegOp::GetThisPropNamed => Self::GetThisPropNamed {
                dst: RegIdx(inst.a, b),
                site: NamedGetIdx(inst.imm, b),
                flags: inst.flags,
            },
            RegOp::GetThisMethodNamed => Self::GetThisMethodNamed {
                dst: RegIdx(inst.a, b),
                site: NamedGetIdx(inst.imm, b),
            },
            RegOp::GetMethodNamed => Self::GetMethodNamed {
                dst: inst.a,
                recv_reg: inst.b,
                local_slot_reg: inst.c,
                site: NamedGetIdx(inst.imm, b),
            },
            RegOp::SetPropNamed => Self::SetPropNamed {
                inst,
                site: NamedSetIdx(inst.imm, b),
            },
            RegOp::GetPropIndex => Self::GetPropIndex {
                dst: inst.a,
                obj_reg: inst.b,
                local_slot_reg: inst.c,
                index: inst.imm,
                flags: inst.flags,
            },
            RegOp::GetProp => Self::GetProp {
                dst: RegIdx(inst.a, b),
                obj: RegIdx(inst.b, b),
                key: RegIdx(inst.c, b),
                flags: inst.flags,
            },
            RegOp::SetProp => {
                let obj = if (inst.flags & FLAG_SET_OBJ_LOCAL) != 0 {
                    (inst.imm & 0xffff) as u16
                } else {
                    inst.a
                };
                let key = if (inst.flags & FLAG_SET_KEY_LOCAL) != 0 {
                    (inst.imm >> 16) as u16
                } else {
                    inst.b
                };
                Self::SetProp {
                    dst_raw: inst.a,
                    key_raw: inst.b,
                    obj: RegIdx(obj, b),
                    key: RegIdx(key, b),
                    val: RegIdx(inst.c, b),
                    imm: inst.imm,
                    flags: inst.flags,
                }
            }
            RegOp::SetPropIndex => Self::SetPropIndex {
                dst: inst.a,
                obj_reg: inst.b,
                val_reg: inst.c,
                index: inst.imm,
                flags: inst.flags,
            },
            RegOp::Call => Self::Call {
                dst: inst.a,
                callee: RegIdx(inst.b, b),
                argc: inst.imm,
                flags: inst.flags,
            },
            RegOp::CallResolved => Self::CallResolved {
                dst: inst.a,
                base: inst.b,
                callee: RegIdx(inst.b + 1, b),
                argc: inst.imm,
                flags: inst.flags,
            },
            RegOp::CallResolvedGuardedMathUnary => Self::CallResolvedGuardedMathUnary {
                dst: inst.a,
                base: inst.b,
            },
            RegOp::CallLocal | RegOp::CallGlobal | RegOp::New => Self::CallLocalOrGlobalOrNew,
            RegOp::Unary => Self::Unary {
                dst: RegIdx(inst.a, b),
                src: RegIdx(inst.b, b),
                flags: inst.flags,
            },
            RegOp::ToPropertyKeyForAccess => Self::ToPropertyKeyForAccess {
                dst: RegIdx(inst.a, b),
                src: RegIdx(inst.b, b),
                flags: inst.flags,
            },
            RegOp::ToNumeric => Self::ToNumeric {
                dst: RegIdx(inst.a, b),
                src: RegIdx(inst.b, b),
            },
            RegOp::Update => Self::Update {
                dst: RegIdx(inst.a, b),
                src: RegIdx(inst.b, b),
                flags: inst.flags,
            },
            RegOp::UpdateLocal => Self::UpdateLocal {
                slot: RegIdx(inst.a, b),
                dst: ((inst.flags & FLAG_UPDATE_PRODUCE_VALUE) != 0).then_some(RegIdx(inst.b, b)),
                flags: inst.flags,
            },
            RegOp::Add => Self::Add {
                dst: RegIdx(inst.a, b),
                lhs: RegIdx(inst.b, b),
                rhs: RegIdx(inst.c, b),
                flags: inst.flags,
            },
            RegOp::Sub => Self::Sub {
                dst: RegIdx(inst.a, b),
                lhs: RegIdx(inst.b, b),
                rhs: RegIdx(inst.c, b),
                flags: inst.flags,
            },
            RegOp::Mul => Self::Mul {
                dst: RegIdx(inst.a, b),
                lhs: RegIdx(inst.b, b),
                rhs: RegIdx(inst.c, b),
                flags: inst.flags,
            },
            RegOp::AddConst => Self::AddConst {
                dst: RegIdx(inst.a, b),
                lhs: RegIdx(inst.b, b),
                constant: ConstIdx(u32::from(inst.c), b),
                flags: inst.flags,
            },
            RegOp::StrictEqConst => Self::StrictEqConst {
                dst: RegIdx(inst.a, b),
                lhs: RegIdx(inst.b, b),
                constant: ConstIdx(u32::from(inst.c), b),
                flags: inst.flags,
            },
            RegOp::Binary => Self::Binary {
                dst: RegIdx(inst.a, b),
                lhs: RegIdx(inst.b, b),
                rhs: RegIdx(inst.c, b),
                flags: inst.flags,
            },
            RegOp::BinaryConst => Self::BinaryConst {
                dst: RegIdx(inst.a, b),
                lhs: RegIdx(inst.b, b),
                constant: ConstIdx(u32::from(inst.c), b),
                flags: inst.flags,
            },
            RegOp::CmpLtJumpFalse => Self::CmpLtJumpFalse {
                dst: RegIdx(inst.a, b),
                lhs: RegIdx(inst.b, b),
                rhs: RegIdx(inst.c, b),
                target: PcIdx(inst.imm, b),
                flags: inst.flags,
            },
            RegOp::CmpConstStrictEqJumpFalse => Self::CmpConstStrictEqJumpFalse {
                dst: RegIdx(inst.a, b),
                lhs: RegIdx(inst.b, b),
                constant: ConstIdx(u32::from(inst.c), b),
                target: PcIdx(inst.imm, b),
                flags: inst.flags,
            },
            RegOp::CompareJumpFalse => Self::CompareJumpFalse {
                dst: RegIdx(inst.a, b),
                lhs: RegIdx(inst.b, b),
                rhs: RegIdx(inst.c, b),
                target: PcIdx(inst.imm, b),
                flags: inst.flags,
            },
            RegOp::CompareConstJumpFalse => Self::CompareConstJumpFalse {
                dst: RegIdx(inst.a, b),
                lhs: RegIdx(inst.b, b),
                constant: ConstIdx(u32::from(inst.c), b),
                target: PcIdx(inst.imm, b),
                flags: inst.flags,
            },
            RegOp::CompareGlobalConstJumpFalse => Self::CompareGlobalConstJumpFalse {
                dst: RegIdx(inst.a, b),
                cache: GlobalCacheIdx(u32::from(inst.b), b),
                constant: ConstIdx(u32::from(inst.c), b),
                target: PcIdx(inst.imm, b),
                flags: inst.flags,
            },
            RegOp::Jump => Self::Jump {
                target: PcIdx(inst.imm, b),
            },
            RegOp::JumpIfFalse => Self::JumpIfFalse {
                cond: RegIdx(inst.a, b),
                target: PcIdx(inst.imm, b),
                src_is_local: (inst.flags & FLAG_SRC_LOCAL) != 0,
            },
            RegOp::JumpIfTrue => Self::JumpIfTrue {
                cond: RegIdx(inst.a, b),
                target: PcIdx(inst.imm, b),
                src_is_local: (inst.flags & FLAG_SRC_LOCAL) != 0,
            },
            RegOp::JumpIfNotNullish => Self::JumpIfNotNullish {
                cond: RegIdx(inst.a, b),
                target: PcIdx(inst.imm, b),
                src_is_local: (inst.flags & FLAG_SRC_LOCAL) != 0,
            },
            RegOp::RequireObjectCoercible => Self::RequireObjectCoercible {
                val: RegIdx(inst.a, b),
                src_is_local: (inst.flags & FLAG_SRC_LOCAL) != 0,
            },
            RegOp::RequireCallable => Self::RequireCallable {
                val: RegIdx(inst.a, b),
            },
            RegOp::Typeof
            | RegOp::NewArray
            | RegOp::NewConstArray
            | RegOp::NewObjectLiteral
            | RegOp::NewObjectDataLiteral
            | RegOp::ForInKeyIsEnumerable => Self::InlineGeneral(inst),
            RegOp::Return => Self::Return,
            _ => Self::Slow,
        }
    }
}

/// Branded view of the active frame's register window (`regs.len() >= code.num_registers`).
pub(super) struct VerifiedRegs<'brand, 'r> {
    regs: &'r mut [Value],
    #[cfg(debug_assertions)]
    entry_ptr: *const Value,
    #[cfg(debug_assertions)]
    entry_len: usize,
    _brand: Brand<'brand>,
}

impl<'brand, 'r> VerifiedRegs<'brand, 'r> {
    #[inline(always)]
    fn debug_check_storage(&self) {
        #[cfg(debug_assertions)]
        {
            debug_assert_eq!(
                self.regs.as_ptr(),
                self.entry_ptr,
                "register storage base pointer moved inside branded scope"
            );
            debug_assert_eq!(
                self.regs.len(),
                self.entry_len,
                "register storage length changed inside branded scope"
            );
        }
    }

    #[inline(always)]
    pub(super) fn as_slice_mut(&mut self) -> &mut [Value] {
        self.debug_check_storage();
        self.regs
    }

    #[allow(unsafe_code)]
    #[inline(always)]
    pub(super) fn get(&self, idx: RegIdx<'brand>) -> &Value {
        self.debug_check_storage();
        let i = idx.index();
        debug_assert!(i < self.regs.len());
        // SAFETY: `idx` is branded by `'brand`, so `VerifiedCode::verify` proved
        // `i < code.num_registers`, and `with_verified_frame` asserted
        // `code.num_registers <= self.regs.len()`.
        unsafe { self.regs.get_unchecked(i) }
    }

    #[allow(unsafe_code)]
    #[inline(always)]
    pub(super) fn get_mut(&mut self, idx: RegIdx<'brand>) -> &mut Value {
        self.debug_check_storage();
        let i = idx.index();
        debug_assert!(i < self.regs.len());
        // SAFETY: `idx` is branded by `'brand`, so `VerifiedCode::verify` proved
        // `i < code.num_registers`, and `with_verified_frame` asserted
        // `code.num_registers <= self.regs.len()`.
        unsafe { self.regs.get_unchecked_mut(i) }
    }

    /// Returns disjoint `(&Value, &mut Value)` for `src != dst`, or `None` when `src == dst`.
    #[allow(unsafe_code)]
    #[inline(always)]
    pub(super) fn get_src_dst_mut(
        &mut self,
        src: RegIdx<'brand>,
        dst: RegIdx<'brand>,
    ) -> Option<(&Value, &mut Value)> {
        let s = src.index();
        let d = dst.index();
        if s == d {
            return None;
        }
        self.debug_check_storage();
        debug_assert!(s < self.regs.len() && d < self.regs.len());
        // SAFETY: Both `s` and `d` are branded `< code.num_registers <= self.regs.len()`,
        // and `s != d` guarantees the two elements occupy strictly disjoint memory regions
        // within the exclusively borrowed `self.regs` slice.
        unsafe {
            let base = self.regs.as_mut_ptr();
            Some((&*base.add(s), &mut *base.add(d)))
        }
    }

    /// Returns disjoint `(&mut Value, &mut Value)` for `a != b`, or `None` when `a == b`.
    #[allow(unsafe_code)]
    #[cfg(test)]
    #[inline(always)]
    pub(super) fn reg_pair_mut(
        &mut self,
        a: RegIdx<'brand>,
        b: RegIdx<'brand>,
    ) -> Option<(&mut Value, &mut Value)> {
        let ia = a.index();
        let ib = b.index();
        if ia == ib {
            return None;
        }
        self.debug_check_storage();
        debug_assert!(ia < self.regs.len() && ib < self.regs.len());
        // SAFETY: Both `ia` and `ib` are branded `< code.num_registers <= self.regs.len()`,
        // and `ia != ib` guarantees the two mutable references are strictly disjoint.
        unsafe {
            let base = self.regs.as_mut_ptr();
            Some((&mut *base.add(ia), &mut *base.add(ib)))
        }
    }

    #[cfg_attr(debug_assertions, inline(never))]
    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(super) fn copy_slot_fast(&mut self, dst: RegIdx<'brand>, src: RegIdx<'brand>) {
        if let Value::Number(number) = *self.get(src) {
            super::frame_bank::store_number_slot(self.get_mut(dst), number);
        } else {
            super::frame_bank::copy_non_number_reg_slot(
                self.as_slice_mut(),
                dst.index(),
                src.index(),
            );
        }
    }
}

/// Branded instruction cursor maintaining the invariant `pc < insts.len()`.
pub(super) struct VerifiedCursor<'brand, 'c> {
    insts: &'c [RegInst],
    pc: usize,
    _brand: Brand<'brand>,
}

/// Result of advancing a [`VerifiedCursor`] by one instruction.
pub(super) enum FetchStep<'brand, 'c> {
    Inst(VerifiedCursor<'brand, 'c>, VerifiedOp<'brand>),
    Terminal(usize, RegInst),
}

impl<'brand, 'c> VerifiedCursor<'brand, 'c> {
    #[inline(always)]
    pub(super) fn pc(&self) -> usize {
        self.pc
    }

    #[inline(always)]
    pub(super) fn jump(&mut self, target: PcIdx<'brand>) {
        let next = target.index();
        debug_assert!(next < self.insts.len());
        self.pc = next;
    }

    /// Reads the instruction previously fetched (at `pc - 1`) for segment exit.
    #[inline(always)]
    pub(super) fn prev_inst(&self) -> Option<RegInst> {
        self.pc
            .checked_sub(1)
            .and_then(|idx| self.insts.get(idx).copied())
    }

    #[allow(unsafe_code)]
    #[inline(always)]
    pub(super) fn fetch(mut self) -> FetchStep<'brand, 'c> {
        debug_assert!(self.pc < self.insts.len());
        // SAFETY: `with_verified_frame` checks `initial_pc < orig_len < insts.len()`.
        // Every non-terminal step advances `self.pc` by 1 only when `inst.op != Unreachable`;
        // because `VerifiedCode::verify` appends a terminal `Unreachable` sentinel at
        // `insts[insts.len() - 1]`, `inst.op != Unreachable` proves `self.pc < insts.len() - 1`,
        // preserving `self.pc + 1 < insts.len()`. `jump` only accepts branded `PcIdx < insts.len()`.
        let inst = unsafe { *self.insts.get_unchecked(self.pc) };
        self.pc += 1;
        if inst.op == RegOp::Unreachable {
            return FetchStep::Terminal(self.pc, inst);
        }
        let op = VerifiedOp::decode(inst, self._brand);
        FetchStep::Inst(self, op)
    }
}

/// Branded read-only side tables proven large enough for every index in `VerifiedCode`.
#[derive(Clone, Copy)]
pub(super) struct VerifiedTables<'brand, 'c> {
    constants: &'c [Value],
    named_get_sites: &'c [NamedGetSite],
    named_set_sites: &'c [NamedSetSite],
    global_caches: &'c [GlobalBindingCache],
    _brand: Brand<'brand>,
}

impl<'brand, 'c> VerifiedTables<'brand, 'c> {
    #[inline(always)]
    pub(super) fn constants_slice(&self) -> &'c [Value] {
        self.constants
    }

    #[allow(unsafe_code)]
    #[inline(always)]
    pub(super) fn constant(&self, idx: ConstIdx<'brand>) -> &'c Value {
        let i = idx.index();
        debug_assert!(i < self.constants.len());
        // SAFETY: `idx` is branded `< code.num_constants <= self.constants.len()`.
        unsafe { self.constants.get_unchecked(i) }
    }

    #[allow(unsafe_code)]
    #[inline(always)]
    pub(super) fn named_get_site(&self, idx: NamedGetIdx<'brand>) -> &'c NamedGetSite {
        let i = idx.0 as usize;
        debug_assert!(i < self.named_get_sites.len());
        // SAFETY: `idx` is branded `< code.num_named_get_sites <= self.named_get_sites.len()`.
        unsafe { self.named_get_sites.get_unchecked(i) }
    }

    #[allow(unsafe_code)]
    #[inline(always)]
    pub(super) fn named_set_site(&self, idx: NamedSetIdx<'brand>) -> &'c NamedSetSite {
        let i = idx.0 as usize;
        debug_assert!(i < self.named_set_sites.len());
        // SAFETY: `idx` is branded `< code.num_named_set_sites <= self.named_set_sites.len()`.
        unsafe { self.named_set_sites.get_unchecked(i) }
    }

    #[allow(unsafe_code)]
    #[inline(always)]
    pub(super) fn global_cache(&self, idx: GlobalCacheIdx<'brand>) -> &'c GlobalBindingCache {
        let i = idx.0 as usize;
        debug_assert!(i < self.global_caches.len());
        // SAFETY: `idx` is branded `< code.num_global_caches <= self.global_caches.len()`.
        unsafe { self.global_caches.get_unchecked(i) }
    }
}

/// Enters a lifetime-branded verified execution segment.
///
/// Returns `None` if `initial_pc >= code.orig_len()`. The rank-2 lifetimes
/// `'brand` and `'local` guarantee no branded register/cursor/table handle can
/// escape across a segment boundary, and the exclusive `&mut [Value]` borrow
/// prevents `FrameStorage::registers` from moving while the segment runs.
#[inline(always)]
#[allow(clippy::too_many_arguments)]
pub(super) fn with_verified_frame<'r, 'c, R>(
    regs: &'r mut [Value],
    constants: &'c [Value],
    code: &'c VerifiedCode,
    named_get_sites: &'c [NamedGetSite],
    named_set_sites: &'c [NamedSetSite],
    global_caches: &'c [GlobalBindingCache],
    initial_pc: usize,
    body: impl for<'brand, 'local> FnOnce(
        VerifiedRegs<'brand, 'local>,
        VerifiedCursor<'brand, 'c>,
        VerifiedTables<'brand, 'c>,
    ) -> R,
) -> Option<R> {
    if initial_pc >= code.orig_len() {
        return None;
    }
    assert!(
        regs.len() >= usize::from(code.num_registers),
        "verified frame register slice too short"
    );
    assert!(
        constants.len() >= code.num_constants,
        "verified frame constants slice too short"
    );
    assert!(
        named_get_sites.len() >= code.num_named_get_sites,
        "verified frame named_get_sites slice too short"
    );
    assert!(
        named_set_sites.len() >= code.num_named_set_sites,
        "verified frame named_set_sites slice too short"
    );
    assert!(
        global_caches.len() >= code.num_global_caches,
        "verified frame global_caches slice too short"
    );

    #[cfg(debug_assertions)]
    let entry_ptr = regs.as_ptr();
    #[cfg(debug_assertions)]
    let entry_len = regs.len();

    let brand = Brand(PhantomData);
    let v_regs = VerifiedRegs {
        regs: &mut *regs,
        #[cfg(debug_assertions)]
        entry_ptr,
        #[cfg(debug_assertions)]
        entry_len,
        _brand: brand,
    };
    let v_cursor = VerifiedCursor {
        insts: &code.insts,
        pc: initial_pc,
        _brand: brand,
    };
    let v_tables = VerifiedTables {
        constants,
        named_get_sites,
        named_set_sites,
        global_caches,
        _brand: brand,
    };
    let result = body(v_regs, v_cursor, v_tables);

    #[cfg(debug_assertions)]
    {
        debug_assert_eq!(
            regs.as_ptr(),
            entry_ptr,
            "register storage base pointer moved across branded scope"
        );
        debug_assert_eq!(
            regs.len(),
            entry_len,
            "register storage length changed across branded scope"
        );
    }

    Some(result)
}
