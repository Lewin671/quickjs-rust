//! Verifier-proven, branded length-free dispatch views (`VerifiedInsts`,
//! `CodeRef`, `RegWindow`, `VerifiedTables`, `OpInst`, `DecodedInst`) and typed
//! indices (`Pc`, `Reg`, `ConstIdx`, `NamedGetSiteIdx`, `NamedSetSiteIdx`,
//! `GlobalCacheIdx`) for `Vm::dispatch`.
//!
//! This is the sole `#[allow(unsafe_code)]` module in the bytecode dispatch
//! subsystem. Soundness rests on four structural guarantees so safe code in
//! `vm` cannot trigger undefined behavior, with **zero** runtime overhead beyond
//! the instruction fetch itself:
//!
//! 1. **Single exhaustive operand-kind table (`op_spec`)**: every [`RegOp`]
//!    variant is classified with no wildcard arm. Both [`VerifiedInsts::verify`]
//!    (construction-time single linear pass in debug and release builds) and
//!    every typed accessor on [`OpInst`] consult `op_spec`.
//! 2. **Compile-time opcode proof (`OpInst<'s, 'c, const OP: u8>`)**:
//!    [`CodeRef::fetch_decoded`] narrows the fetched instruction into
//!    [`DecodedInst`], binding each dispatch arm to its exact compile-time `OP`.
//!    Every accessor checks `op_spec(OP)` inside a `const { assert!(...) }`
//!    block, so invalid operand access or calling `next_pc` on a terminator is
//!    a **compile-time error** and emits zero runtime checks or panic pads.
//! 3. **Rank-2 lifetime branding (`Brand<'s>`)**: [`enter_segment`] binds
//!    `CodeRef<'s, 'c>`, `RegWindow<'s, 'r>`, `VerifiedTables<'s, 'c>`, and all
//!    typed indices to a unique invariant lifetime `'s`, making it a compile-time
//!    error to mix indices or views across functions or segments.
//! 4. **Segment-scoped exclusive borrow**: `RegWindow<'s, 'r>` exclusively
//!    borrows `FrameStorage::registers` for the duration of `enter_segment`. Any
//!    operation that can push a frame, grow storage, run JS/getters/proxies, or
//!    unwind exits `enter_segment` first, dropping `RegWindow` before `'frame`
//!    touches `FrameStorage` and re-forming a fresh window on re-entry.

#![allow(unsafe_code)]

use std::marker::PhantomData;
use std::ops::Deref;
use std::rc::Rc;

use crate::Value;
use crate::bytecode::frame_bank::{copy_value_into_slot, store_slot};
use crate::bytecode::global_binding_cache::GlobalBindingCache;
use crate::bytecode::reg_code::{
    FLAG_CALL_ARG0_TEMP, FLAG_CALL_ARG1_TEMP, FLAG_MATH_BIN_OP_MASK, FLAG_SET_KEY_LOCAL,
    FLAG_SET_OBJ_LOCAL, FLAG_UPDATE_PRODUCE_VALUE, GuardedMathBinaryOp, NO_REG, NamedGetSite,
    NamedSetSite, RegInst, RegOp,
};

mod num_conv;
mod spec;
mod verify_error;
pub(in crate::bytecode) use num_conv::to_int32_fast;
#[cfg(test)]
pub(in crate::bytecode) use spec::ALL_REG_OPS;
use spec::reg_op_from_u8;
#[cfg(test)]
pub(super) use spec::{FieldKind, ImmKind, OpSpec, op_spec};
#[cfg(not(test))]
use spec::{FieldKind, ImmKind, OpSpec, op_spec};
pub(in crate::bytecode) use spec::{is_dispatch_terminator, op_has_jump_target_imm};
pub(in crate::bytecode) use verify_error::VerifyError;

/// Verified immutable instruction buffer stored inside `RegCode`.
///
/// Invariant (enforced by [`Self::verify`] in all build profiles):
/// - If `!self.insts.is_empty()`, `op_spec(self.insts[len - 1].op).terminator`
///   is `true`.
/// - Every operand classified by [`op_spec`] satisfies its corresponding table
///   or register bound (`num_registers`, `insts.len()`, `num_constants`,
///   `num_named_get_sites`, `num_named_set_sites`, `num_global_caches`).
#[derive(Clone, Debug, Default)]
pub(in crate::bytecode) struct VerifiedInsts {
    insts: Box<[RegInst]>,
    constants: Rc<[Value]>,
    named_get_sites: Rc<[NamedGetSite]>,
    named_set_sites: Rc<[NamedSetSite]>,
    global_caches: Rc<[GlobalBindingCache]>,
    num_registers: u16,
}

impl Deref for VerifiedInsts {
    type Target = [RegInst];

    #[inline(always)]
    fn deref(&self) -> &[RegInst] {
        &self.insts
    }
}

impl<'a> IntoIterator for &'a VerifiedInsts {
    type Item = &'a RegInst;
    type IntoIter = std::slice::Iter<'a, RegInst>;

    #[inline(always)]
    fn into_iter(self) -> Self::IntoIter {
        self.insts.iter()
    }
}

impl VerifiedInsts {
    /// Verifies all memory-safety bounds in a single zero-allocation linear
    /// pass over `insts`, driven exclusively by [`op_spec`]. Co-owns the
    /// immutable constant and inline-cache tables so their lengths are proven
    /// once at construction time rather than re-checked on every segment entry.
    #[cfg(test)]
    pub(in crate::bytecode) fn verify(
        insts: Box<[RegInst]>,
        num_registers: u16,
        constants: Rc<[Value]>,
        named_get_sites: Rc<[NamedGetSite]>,
        named_set_sites: Rc<[NamedSetSite]>,
        global_caches: Rc<[GlobalBindingCache]>,
    ) -> Result<Self, VerifyError> {
        Self::verify_with_static_proof(
            insts,
            num_registers,
            constants,
            named_get_sites,
            named_set_sites,
            global_caches,
            &[],
            &[],
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(in crate::bytecode) fn verify_with_static_proof(
        insts: Box<[RegInst]>,
        num_registers: u16,
        constants: Rc<[Value]>,
        named_get_sites: Rc<[NamedGetSite]>,
        named_set_sites: Rc<[NamedSetSite]>,
        global_caches: Rc<[GlobalBindingCache]>,
        iter_scopes: &[Box<[usize]>],
        try_handlers: &[crate::bytecode::reg_code::TryHandlerDef],
        static_proof: Option<&crate::bytecode::reg_lower::StaticLocalProof>,
    ) -> Result<Self, VerifyError> {
        let num_constants = constants.len();
        let num_named_get_sites = named_get_sites.len();
        let num_named_set_sites = named_set_sites.len();
        let num_global_caches = global_caches.len();
        let len = insts.len();
        if len > 0 {
            let last_op = insts[len - 1].op;
            if !op_spec(last_op).terminator {
                return Err(VerifyError::MissingTerminator { last_op });
            }
        }
        for (pc, inst) in insts.iter().enumerate() {
            let spec = op_spec(inst.op);
            verify_field(
                pc,
                spec.a,
                inst.a,
                inst.flags,
                inst.b,
                num_registers,
                num_constants,
                num_global_caches,
            )?;
            verify_field(
                pc,
                spec.b,
                inst.b,
                inst.flags,
                inst.b,
                num_registers,
                num_constants,
                num_global_caches,
            )?;
            verify_field(
                pc,
                spec.c,
                inst.c,
                inst.flags,
                inst.b,
                num_registers,
                num_constants,
                num_global_caches,
            )?;
            match spec.imm {
                ImmKind::Other => {}
                ImmKind::JumpTarget => {
                    if (inst.imm as usize) >= len {
                        return Err(VerifyError::JumpOutOfBounds {
                            pc,
                            target: inst.imm,
                            len,
                        });
                    }
                }
                ImmKind::Const => {
                    let index = inst.imm as usize;
                    if index >= num_constants {
                        return Err(VerifyError::ConstOutOfBounds {
                            pc,
                            index,
                            num_constants,
                        });
                    }
                }
                ImmKind::NamedGetSite => {
                    let index = inst.imm as usize;
                    if index >= num_named_get_sites {
                        return Err(VerifyError::NamedGetSiteOutOfBounds {
                            pc,
                            index,
                            num_sites: num_named_get_sites,
                        });
                    }
                }
                ImmKind::NamedSetSite => {
                    let index = inst.imm as usize;
                    if index >= num_named_set_sites {
                        return Err(VerifyError::NamedSetSiteOutOfBounds {
                            pc,
                            index,
                            num_sites: num_named_set_sites,
                        });
                    }
                }
                ImmKind::SetPropLocalSlots => {
                    if (inst.flags & FLAG_SET_OBJ_LOCAL) != 0 {
                        let reg = (inst.imm & 0xffff) as u16;
                        if reg >= num_registers {
                            return Err(VerifyError::RegOutOfBounds {
                                pc,
                                reg,
                                num_registers,
                            });
                        }
                    }
                    if (inst.flags & FLAG_SET_KEY_LOCAL) != 0 {
                        let reg = (inst.imm >> 16) as u16;
                        if reg >= num_registers {
                            return Err(VerifyError::RegOutOfBounds {
                                pc,
                                reg,
                                num_registers,
                            });
                        }
                    }
                }
            }
            // Verify call operand bounds once at compile/verification time so
            // in-dispatch call trampolines (`try_fast_call_*`) can index caller
            // registers and global caches without per-call bounds branches.
            match inst.op {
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
                    const ALLOWED_FLAGS: u8 =
                        0x03 | FLAG_CALL_ARG0_TEMP | FLAG_CALL_ARG1_TEMP | 0x40;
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
                    const ALLOWED_FLAGS: u8 =
                        0x03 | FLAG_CALL_ARG0_TEMP | FLAG_CALL_ARG1_TEMP | 0x40;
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
                    let index = inst.imm as usize;
                    if index >= num_global_caches {
                        return Err(VerifyError::GlobalCacheOutOfBounds {
                            pc,
                            index,
                            num_caches: num_global_caches,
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
                            || GuardedMathBinaryOp::from_code(inst.flags & FLAG_MATH_BIN_OP_MASK)
                                .is_none()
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
        }
        crate::bytecode::reg_lower::verify_static_local_flags(
            &insts,
            iter_scopes,
            try_handlers,
            static_proof,
        )?;
        Ok(Self {
            insts,
            constants,
            named_get_sites,
            named_set_sites,
            global_caches,
            num_registers,
        })
    }

    #[inline(always)]
    pub(in crate::bytecode) fn constants(&self) -> &[Value] {
        &self.constants
    }

    #[inline(always)]
    pub(in crate::bytecode) fn named_get_sites(&self) -> &Rc<[NamedGetSite]> {
        &self.named_get_sites
    }

    #[inline(always)]
    pub(in crate::bytecode) fn named_set_sites(&self) -> &Rc<[NamedSetSite]> {
        &self.named_set_sites
    }

    #[inline(always)]
    pub(in crate::bytecode) fn global_caches(&self) -> &Rc<[GlobalBindingCache]> {
        &self.global_caches
    }

    /// Clones `self` with fresh per-domain cache slots while structurally
    /// preserving the exact verified slice lengths.
    pub(in crate::bytecode) fn clone_with_fresh_caches(&self) -> Self {
        let global_caches: Rc<[GlobalBindingCache]> = self
            .global_caches
            .iter()
            .cloned()
            .collect::<Vec<_>>()
            .into();
        let named_get_sites: Rc<[NamedGetSite]> = self
            .named_get_sites
            .iter()
            .map(|site| {
                let mut fresh = site.clone();
                fresh.cache = site.cache.fresh_copy();
                fresh
            })
            .collect::<Vec<_>>()
            .into();
        let named_set_sites: Rc<[NamedSetSite]> = self
            .named_set_sites
            .iter()
            .map(|site| {
                let mut fresh = site.clone();
                if let Some(cache) = &mut fresh.cache {
                    *cache = cache.fresh_copy();
                }
                fresh
            })
            .collect::<Vec<_>>()
            .into();
        debug_assert_eq!(global_caches.len(), self.global_caches.len());
        debug_assert_eq!(named_get_sites.len(), self.named_get_sites.len());
        debug_assert_eq!(named_set_sites.len(), self.named_set_sites.len());
        Self {
            insts: self.insts.clone(),
            constants: Rc::clone(&self.constants),
            named_get_sites,
            named_set_sites,
            global_caches,
            num_registers: self.num_registers,
        }
    }
}

#[allow(clippy::too_many_arguments)]
#[inline(always)]
fn verify_field(
    pc: usize,
    kind: FieldKind,
    val: u16,
    flags: u8,
    b_field: u16,
    num_registers: u16,
    num_constants: usize,
    num_global_caches: usize,
) -> Result<(), VerifyError> {
    let check_reg = |reg: u16| -> Result<(), VerifyError> {
        if reg < num_registers {
            Ok(())
        } else {
            Err(VerifyError::RegOutOfBounds {
                pc,
                reg,
                num_registers,
            })
        }
    };
    match kind {
        FieldKind::Other => Ok(()),
        FieldKind::Reg => check_reg(val),
        FieldKind::OptReg => {
            if val != NO_REG {
                check_reg(val)
            } else {
                Ok(())
            }
        }
        FieldKind::RegIfBIsNoReg => {
            if b_field == NO_REG {
                check_reg(val)
            } else {
                Ok(())
            }
        }
        FieldKind::RegIfUpdateProducesValue => {
            if (flags & FLAG_UPDATE_PRODUCE_VALUE) != 0 {
                check_reg(val)
            } else {
                Ok(())
            }
        }
        FieldKind::RegIfSetObjNotLocal => {
            if (flags & FLAG_SET_OBJ_LOCAL) == 0 {
                check_reg(val)
            } else {
                Ok(())
            }
        }
        FieldKind::RegIfSetKeyNotLocal => {
            if (flags & FLAG_SET_KEY_LOCAL) == 0 {
                check_reg(val)
            } else {
                Ok(())
            }
        }
        FieldKind::Const => {
            let index = val as usize;
            if index < num_constants {
                Ok(())
            } else {
                Err(VerifyError::ConstOutOfBounds {
                    pc,
                    index,
                    num_constants,
                })
            }
        }
        FieldKind::GlobalCache => {
            let index = val as usize;
            if index < num_global_caches {
                Ok(())
            } else {
                Err(VerifyError::GlobalCacheOutOfBounds {
                    pc,
                    index,
                    num_caches: num_global_caches,
                })
            }
        }
    }
}

/// Zero-sized invariant lifetime brand tying views and typed indices to one
/// verified segment.
#[derive(Clone, Copy)]
struct Brand<'s>(PhantomData<fn(&'s ()) -> &'s ()>);

impl<'s> Brand<'s> {
    #[inline(always)]
    const fn new() -> Self {
        Self(PhantomData)
    }
}

/// Verified instruction pointer strictly within `[code.base, code.base + len)`
/// for segment `'s`. Always derived from `code.base` via pointer `add` so its
/// provenance stays tied to the verified immutable instruction slice.
#[derive(Clone, Copy)]
pub(super) struct Pc<'s>(*const RegInst, Brand<'s>);

impl<'s> Pc<'s> {
    /// Returns `true` iff `self` points to an earlier instruction than `after`
    /// within the same `'s`-branded instruction slice (backward branch check).
    #[cfg(test)]
    #[inline(always)]
    pub(super) fn is_before(self, after: AfterPc<'s>) -> bool {
        self.0 < after.0
    }

    /// Returns `true` iff `self` points to `cur` or an earlier instruction
    /// within the same `'s`-branded instruction slice (`self <= cur`, exact
    /// equivalent of `self < cur + 1` for `RegInst`-aligned pointers without
    /// keeping a duplicate `after_pc` register live across `'dispatch`).
    #[inline(always)]
    pub(super) fn is_backward_from(self, cur: Pc<'s>) -> bool {
        self.0 <= cur.0
    }

    /// Computes the post-fetch pointer `self + 1` on demand (cold exit / call
    /// boundary) while preserving slice provenance from `self.0`.
    #[inline(always)]
    pub(super) fn after_pc(self) -> AfterPc<'s> {
        // SAFETY: Every `Pc<'s>` lies strictly inside `[code.base, code.base + len)`,
        // so `self.0.add(1)` is at most one-past-end of the same allocated `[RegInst]`
        // slice and preserves its provenance.
        AfterPc(unsafe { self.0.add(1) }, self.1)
    }

    /// Fetches the verified instruction at `self` directly from the pointer
    /// without touching `FrameRef::bytecode` on opcodes that do not need tables.
    #[inline(always)]
    pub(super) fn fetch<'c>(
        self,
        #[cfg(debug_assertions)] code: CodeRef<'s, 'c>,
    ) -> FetchedInst<'s, 'c> {
        #[cfg(debug_assertions)]
        let _ = code.pc_index(self);
        // SAFETY: `self.0` can only be constructed inside `[code.base, code.base + len)`
        // with full slice provenance from `code.base`.
        let op = unsafe { (*self.0).op };
        FetchedInst {
            ptr: self.0,
            op,
            #[cfg(debug_assertions)]
            // SAFETY: `code.base` is valid for `code.len` elements from `enter_segment`.
            code_end: unsafe { code.base.add(code.len) },
            brand: self.1,
            _life: PhantomData,
        }
    }
}

/// Verified post-fetch instruction pointer strictly within
/// `[code.base + 1, code.base + len]` (always `inst_ptr.add(1)` for a valid
/// `inst_ptr` in `[code.base, code.base + len)`) for segment `'s`.
///
/// Guarantees `after.0.sub(1)` points inside `[code.base, code.base + len)`,
/// allowing [`CodeRef::inst_copy_prev`] to reload the missed instruction once
/// outside the hot `'dispatch` loop without keeping a duplicate `pc` register
/// alive inside the loop.
#[derive(Clone, Copy)]
pub(super) struct AfterPc<'s>(*const RegInst, Brand<'s>);

/// Typed exit value of `'dispatch`: either an interrupt at `target: Pc<'s>` or
/// a segment miss immediately after the instruction at `after.0.sub(1)`.
#[derive(Clone, Copy)]
pub(super) enum SegmentExit<'s> {
    Interrupt(Pc<'s>),
    Miss(AfterPc<'s>),
}

/// Verified register index strictly `< num_registers <= regs.len()` for
/// segment `'s`.
#[derive(Clone, Copy)]
pub(in crate::bytecode) struct Reg<'s>(usize, Brand<'s>);

impl<'s> PartialEq for Reg<'s> {
    #[inline(always)]
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}

impl<'s> Eq for Reg<'s> {}

impl<'s> Reg<'s> {
    #[inline(always)]
    pub(in crate::bytecode) fn idx(self) -> usize {
        self.0
    }

    #[inline(always)]
    pub(in crate::bytecode) fn raw_u16(self) -> u16 {
        self.0 as u16
    }
}

/// Verified constant-pool index strictly `< constants.len()` for segment `'s`.
#[derive(Clone, Copy)]
pub(super) struct ConstIdx<'s>(usize, Brand<'s>);

impl<'s> ConstIdx<'s> {
    #[inline(always)]
    pub(super) fn idx(self) -> usize {
        self.0
    }
}

/// Verified `named_get_sites` index for segment `'s`.
#[derive(Clone, Copy)]
pub(super) struct NamedGetSiteIdx<'s>(usize, Brand<'s>);

/// Verified `named_set_sites` index for segment `'s`.
#[derive(Clone, Copy)]
pub(super) struct NamedSetSiteIdx<'s>(usize, Brand<'s>);

/// Verified `global_caches` index for segment `'s`.
#[derive(Clone, Copy)]
pub(super) struct GlobalCacheIdx<'s>(usize, Brand<'s>);

/// Decoded target of a verified `GetPropNamed` or `GetThisPropNamed`
/// instruction.
#[derive(Clone, Copy)]
pub(super) enum GetNamedTarget<'s> {
    /// Receiver is `this` (`GetThisPropNamed`).
    This,
    /// Object is stored in local slot `c` (`b == NO_REG`).
    Local(Reg<'s>),
    /// Object is stored in temporary register `b` (`b != NO_REG`).
    Obj(Reg<'s>),
}

/// Verified non-terminator instruction pointer ready to advance by `+1`.
///
/// Carrying the proven non-terminator `ptr` into a single `'seq` join block in
/// `run_frame_dispatch` lets every sequential arm jump directly to one shared
/// `addq $12, %pc` placed immediately before the loop header (fall-through,
/// zero double-branch exit stubs) while keeping the safe API airtight against
/// pairing a non-terminator proof with a different `Pc`.
#[derive(Clone, Copy)]
pub(super) struct PcStep<'s> {
    ptr: *const RegInst,
    #[cfg(debug_assertions)]
    code_end: *const RegInst,
    brand: Brand<'s>,
}

impl<'s> PcStep<'s> {
    #[inline(always)]
    pub(super) fn advance(self) -> Pc<'s> {
        // SAFETY: Constructors prove `self.ptr` points to a non-terminator within
        // `[code.base, code.base + len)`, and `VerifiedInsts::verify` guarantees the
        // last instruction is a terminator, so `self.ptr.add(1) < code.base + len`
        // with slice provenance intact.
        let next = unsafe { self.ptr.add(1) };
        #[cfg(debug_assertions)]
        debug_assert!(next < self.code_end);
        Pc(next, self.brand)
    }
}

/// Verified fetched instruction whose opcode is fixed at compile time to `OP`.
///
/// Constructible ONLY via [`FetchedInst::narrow`], which checks
/// `raw.op as u8 == OP` (constant-folded away when called inside the matching
/// `match fetched.op()` arm). Every typed accessor verifies `op_spec(OP)` inside
/// a `const { assert!(...) }` block so misuse is a compile-time error and
/// release codegen emits zero runtime checks.
#[derive(Clone, Copy)]
pub(super) struct OpInst<'s, 'c, const OP: u8> {
    ptr: *const RegInst,
    #[cfg(debug_assertions)]
    code_end: *const RegInst,
    brand: Brand<'s>,
    _life: PhantomData<&'c RegInst>,
}

impl<'s, 'c, const OP: u8> OpInst<'s, 'c, OP> {
    const SPEC: OpSpec = op_spec(reg_op_from_u8(OP));

    #[inline(always)]
    fn new(ptr: *const RegInst, #[cfg(debug_assertions)] code_end: *const RegInst) -> Self {
        // SAFETY: `ptr` comes from a verified `Pc<'s>` inside `[code.base, code.base + len)`.
        debug_assert_eq!(unsafe { (*ptr).op as u8 }, OP);
        Self {
            ptr,
            #[cfg(debug_assertions)]
            code_end,
            brand: Brand::new(),
            _life: PhantomData,
        }
    }

    #[inline(always)]
    pub(super) fn raw(&self) -> &'c RegInst {
        // SAFETY: `self.ptr` points into the active frame's `'c`-live `VerifiedInsts` slice.
        unsafe { &*self.ptr }
    }

    #[inline(always)]
    pub(super) fn flags(&self) -> u8 {
        self.raw().flags
    }

    /// Verified non-terminator token aliasing `self.ptr` (`pc`) so shared
    /// post-arms like `finish_num_bin_hot` advance `pc` without keeping an
    /// extra `pc + 1` register live across the join block.
    #[inline(always)]
    pub(super) fn as_non_term(&self) -> NonTermInst<'s, 'c> {
        const {
            assert!(!Self::SPEC.terminator, "as_non_term called on terminator");
        }
        NonTermInst {
            ptr: self.ptr,
            #[cfg(debug_assertions)]
            code_end: self.code_end,
            brand: self.brand,
            _life: PhantomData,
        }
    }

    /// Returns a verified non-terminator [`PcStep`] aliasing `self.ptr` (`pc`)
    /// so sequential arms join at one fall-through `addq $12, %pc` before the
    /// dispatch header instead of emitting per-arm adds or double-branch stubs.
    #[inline(always)]
    pub(super) fn step(&self) -> PcStep<'s> {
        const {
            assert!(!Self::SPEC.terminator, "step called on terminator");
        }
        PcStep {
            ptr: self.ptr,
            #[cfg(debug_assertions)]
            code_end: self.code_end,
            brand: self.brand,
        }
    }

    /// Verified successor `Pc<'s>` of a non-terminator opcode (enforced at
    /// compile time by `const { assert!(!Self::SPEC.terminator) }`).
    /// Computed on demand (`ptr + 1`) so `pc` occupies a single pointer register.
    #[cfg(test)]
    #[inline(always)]
    pub(super) fn next_pc(&self) -> Pc<'s> {
        const {
            assert!(!Self::SPEC.terminator, "next_pc called on terminator");
        }
        // SAFETY: `VerifiedInsts::verify` proved `insts[len - 1]` is a terminator, so
        // any non-terminator `self.ptr` has `self.ptr.add(1) < code.base + len` with
        // full slice provenance preserved from `self.ptr`.
        let next = unsafe { self.ptr.add(1) };
        #[cfg(debug_assertions)]
        debug_assert!(next < self.code_end);
        Pc(next, self.brand)
    }

    #[inline(always)]
    pub(super) fn jump_target(&self, code: CodeRef<'s, 'c>) -> Pc<'s> {
        const {
            assert!(
                matches!(Self::SPEC.imm, ImmKind::JumpTarget),
                "jump_target called on non-jump"
            );
        }
        let target = self.raw().imm as usize;
        #[cfg(debug_assertions)]
        {
            // SAFETY: `code.base` is valid for `code.len` elements from `enter_segment`.
            let end = unsafe { code.base.add(code.len) };
            debug_assert!(target < code.len && std::ptr::eq(end, self.code_end));
        }
        // SAFETY: `VerifiedInsts::verify` proved `target < len` for every
        // `ImmKind::JumpTarget`, and `Brand<'s>` ties `code` to this exact
        // verified slice, so `code.base.add(target)` is strictly inside
        // `[code.base, code.base + len)` with `code.base` provenance intact.
        Pc(unsafe { code.base.add(target) }, self.brand)
    }

    #[inline(always)]
    pub(super) fn callee_reg(&self) -> Reg<'s> {
        const {
            assert!(
                OP == RegOp::CallResolved as u8,
                "callee_reg requires RegOp::CallResolved"
            );
        }
        // `VerifiedInsts::verify_with_static_proof` proved `b + 2 + argc <= num_registers`
        // for every `RegOp::CallResolved`, so `b + 1` is strictly `< num_registers`.
        Reg(usize::from(self.raw().b) + 1, self.brand)
    }

    #[inline(always)]
    pub(super) fn reg_a(&self) -> Reg<'s> {
        const {
            assert!(
                matches!(Self::SPEC.a, FieldKind::Reg),
                "reg_a called on opcode without FieldKind::Reg for a"
            );
        }
        Reg(self.raw().a as usize, self.brand)
    }

    #[inline(always)]
    pub(super) fn reg_b(&self) -> Reg<'s> {
        const {
            assert!(
                matches!(Self::SPEC.b, FieldKind::Reg),
                "reg_b called on opcode without FieldKind::Reg for b"
            );
        }
        Reg(self.raw().b as usize, self.brand)
    }

    #[inline(always)]
    pub(super) fn reg_c(&self) -> Reg<'s> {
        const {
            assert!(
                matches!(Self::SPEC.c, FieldKind::Reg),
                "reg_c called on opcode without FieldKind::Reg for c"
            );
        }
        Reg(self.raw().c as usize, self.brand)
    }

    #[inline(always)]
    pub(super) fn update_local_dst(&self) -> Option<Reg<'s>> {
        const {
            assert!(
                matches!(Self::SPEC.b, FieldKind::RegIfUpdateProducesValue),
                "update_local_dst requires RegIfUpdateProducesValue b"
            );
        }
        let raw = self.raw();
        if (raw.flags & FLAG_UPDATE_PRODUCE_VALUE) != 0 {
            Some(Reg(raw.b as usize, self.brand))
        } else {
            None
        }
    }

    #[inline(always)]
    pub(super) fn set_prop_obj_reg(&self) -> Reg<'s> {
        const {
            assert!(
                matches!(Self::SPEC.a, FieldKind::RegIfSetObjNotLocal)
                    && matches!(Self::SPEC.imm, ImmKind::SetPropLocalSlots),
                "set_prop_obj_reg requires SetProp op_spec"
            );
        }
        let raw = self.raw();
        let reg = if (raw.flags & FLAG_SET_OBJ_LOCAL) != 0 {
            (raw.imm & 0xffff) as usize
        } else {
            raw.a as usize
        };
        Reg(reg, self.brand)
    }

    #[inline(always)]
    pub(super) fn set_prop_key_reg(&self) -> Reg<'s> {
        const {
            assert!(
                matches!(Self::SPEC.b, FieldKind::RegIfSetKeyNotLocal)
                    && matches!(Self::SPEC.imm, ImmKind::SetPropLocalSlots),
                "set_prop_key_reg requires SetProp op_spec"
            );
        }
        let raw = self.raw();
        let reg = if (raw.flags & FLAG_SET_KEY_LOCAL) != 0 {
            (raw.imm >> 16) as usize
        } else {
            raw.b as usize
        };
        Reg(reg, self.brand)
    }

    #[inline(always)]
    pub(super) fn const_imm(&self) -> ConstIdx<'s> {
        const {
            assert!(
                matches!(Self::SPEC.imm, ImmKind::Const),
                "const_imm requires ImmKind::Const"
            );
        }
        ConstIdx(self.raw().imm as usize, self.brand)
    }

    #[inline(always)]
    pub(super) fn const_c(&self) -> ConstIdx<'s> {
        const {
            assert!(
                matches!(Self::SPEC.c, FieldKind::Const),
                "const_c requires FieldKind::Const"
            );
        }
        ConstIdx(self.raw().c as usize, self.brand)
    }

    #[inline(always)]
    pub(super) fn named_get_site_imm(&self) -> NamedGetSiteIdx<'s> {
        const {
            assert!(
                matches!(Self::SPEC.imm, ImmKind::NamedGetSite),
                "named_get_site_imm requires ImmKind::NamedGetSite"
            );
        }
        NamedGetSiteIdx(self.raw().imm as usize, self.brand)
    }

    #[inline(always)]
    pub(super) fn named_set_site_imm(&self) -> NamedSetSiteIdx<'s> {
        const {
            assert!(
                matches!(Self::SPEC.imm, ImmKind::NamedSetSite),
                "named_set_site_imm requires ImmKind::NamedSetSite"
            );
        }
        NamedSetSiteIdx(self.raw().imm as usize, self.brand)
    }

    #[inline(always)]
    pub(super) fn imm_usize(&self) -> usize {
        self.raw().imm as usize
    }

    #[inline(always)]
    pub(super) fn index_target(&self) -> GetIndexTarget<'s> {
        const {
            assert!(
                matches!(Self::SPEC.b, FieldKind::OptReg)
                    && matches!(Self::SPEC.c, FieldKind::RegIfBIsNoReg),
                "index_target requires FieldKind::OptReg b and FieldKind::RegIfBIsNoReg c"
            );
        }
        let raw = self.raw();
        if raw.b == NO_REG {
            GetIndexTarget::Local(Reg(raw.c as usize, self.brand))
        } else {
            GetIndexTarget::Obj(Reg(raw.b as usize, self.brand))
        }
    }

    #[inline(always)]
    pub(super) fn global_cache_b(&self) -> GlobalCacheIdx<'s> {
        const {
            assert!(
                matches!(Self::SPEC.b, FieldKind::GlobalCache),
                "global_cache_b requires FieldKind::GlobalCache"
            );
        }
        GlobalCacheIdx(self.raw().b as usize, self.brand)
    }
}

/// Verified receiver target for `GetPropIndex`.
#[derive(Clone, Copy)]
pub(super) enum GetIndexTarget<'s> {
    Local(Reg<'s>),
    Obj(Reg<'s>),
}

/// Verified fetched instruction for `StoreLocal | AssignLocal` so both share
/// one `try_private_store` inline arm without code duplication.
#[derive(Clone, Copy)]
pub(super) struct StoreOrAssignInst<'s, 'c> {
    ptr: *const RegInst,
    op: RegOp,
    #[cfg(debug_assertions)]
    code_end: *const RegInst,
    brand: Brand<'s>,
    _life: PhantomData<&'c RegInst>,
}

impl<'s, 'c> StoreOrAssignInst<'s, 'c> {
    const _CHECK: () = {
        let s = op_spec(RegOp::StoreLocal);
        let a = op_spec(RegOp::AssignLocal);
        assert!(matches!(s.a, FieldKind::Reg) && matches!(a.a, FieldKind::Reg));
        assert!(matches!(s.b, FieldKind::Reg) && matches!(a.b, FieldKind::Reg));
        assert!(!s.terminator && !a.terminator);
    };

    #[inline(always)]
    fn raw(&self) -> &'c RegInst {
        // SAFETY: `self.ptr` points into the active frame's `'c`-live `VerifiedInsts` slice.
        unsafe { &*self.ptr }
    }

    #[inline(always)]
    pub(super) fn assign(&self) -> bool {
        self.op == RegOp::AssignLocal
    }

    #[inline(always)]
    pub(super) fn flags(&self) -> u8 {
        self.raw().flags
    }

    #[inline(always)]
    pub(super) fn reg_a(&self) -> Reg<'s> {
        Reg(self.raw().a as usize, self.brand)
    }

    #[inline(always)]
    pub(super) fn reg_b(&self) -> Reg<'s> {
        Reg(self.raw().b as usize, self.brand)
    }

    #[inline(always)]
    pub(super) fn step(&self) -> PcStep<'s> {
        PcStep {
            ptr: self.ptr,
            #[cfg(debug_assertions)]
            code_end: self.code_end,
            brand: self.brand,
        }
    }
}

/// Verified fetched instruction for `GetPropNamed | GetThisPropNamed` so both
/// share one `try_fast_get_named_op` inline arm without code duplication.
#[derive(Clone, Copy)]
pub(super) struct GetNamedInst<'s, 'c> {
    ptr: *const RegInst,
    op: RegOp,
    #[cfg(debug_assertions)]
    code_end: *const RegInst,
    brand: Brand<'s>,
    _life: PhantomData<&'c RegInst>,
}

impl<'s, 'c> GetNamedInst<'s, 'c> {
    const _CHECK: () = {
        let p = op_spec(RegOp::GetPropNamed);
        let t = op_spec(RegOp::GetThisPropNamed);
        assert!(matches!(p.a, FieldKind::Reg) && matches!(t.a, FieldKind::Reg));
        assert!(matches!(p.b, FieldKind::OptReg) && matches!(p.c, FieldKind::RegIfBIsNoReg));
        assert!(matches!(p.imm, ImmKind::NamedGetSite) && matches!(t.imm, ImmKind::NamedGetSite));
        assert!(!p.terminator && !t.terminator);
    };

    #[inline(always)]
    fn raw(&self) -> &'c RegInst {
        // SAFETY: `self.ptr` points into the active frame's `'c`-live `VerifiedInsts` slice.
        unsafe { &*self.ptr }
    }

    #[inline(always)]
    pub(super) fn flags(&self) -> u8 {
        self.raw().flags
    }

    #[inline(always)]
    pub(super) fn reg_a(&self) -> Reg<'s> {
        Reg(self.raw().a as usize, self.brand)
    }

    #[inline(always)]
    pub(super) fn named_get_site_imm(&self) -> NamedGetSiteIdx<'s> {
        NamedGetSiteIdx(self.raw().imm as usize, self.brand)
    }

    #[inline(always)]
    pub(super) fn target(&self) -> GetNamedTarget<'s> {
        let raw = self.raw();
        if self.op == RegOp::GetPropNamed {
            if raw.b == NO_REG {
                GetNamedTarget::Local(Reg(raw.c as usize, self.brand))
            } else {
                GetNamedTarget::Obj(Reg(raw.b as usize, self.brand))
            }
        } else {
            GetNamedTarget::This
        }
    }

    #[inline(always)]
    pub(super) fn step(&self) -> PcStep<'s> {
        PcStep {
            ptr: self.ptr,
            #[cfg(debug_assertions)]
            code_end: self.code_end,
            brand: self.brand,
        }
    }
}

/// Verified fetched instruction before opcode narrowing.
///
/// Stores a single slice-provenance `ptr: *const RegInst` so `pc` occupies one
/// callee-saved pointer register across the entire loop without keeping a
/// separate `after_pc` register live across non-call arms.
#[derive(Clone, Copy)]
pub(super) struct FetchedInst<'s, 'c> {
    ptr: *const RegInst,
    op: RegOp,
    #[cfg(debug_assertions)]
    code_end: *const RegInst,
    brand: Brand<'s>,
    _life: PhantomData<&'c RegInst>,
}

/// Verified non-terminator fetched instruction without carrying `op` across
/// helper calls so the opcode register dies immediately after dispatch.
#[derive(Clone, Copy)]
pub(super) struct NonTermInst<'s, 'c> {
    ptr: *const RegInst,
    #[cfg(debug_assertions)]
    code_end: *const RegInst,
    brand: Brand<'s>,
    _life: PhantomData<&'c RegInst>,
}

impl<'s, 'c> NonTermInst<'s, 'c> {
    #[inline(always)]
    pub(super) fn raw(&self) -> &'c RegInst {
        // SAFETY: `self.ptr` points into the active frame's `'c`-live `VerifiedInsts` slice.
        unsafe { &*self.ptr }
    }

    #[inline(always)]
    pub(super) fn step(&self) -> PcStep<'s> {
        PcStep {
            ptr: self.ptr,
            #[cfg(debug_assertions)]
            code_end: self.code_end,
            brand: self.brand,
        }
    }
}

impl<'s, 'c> FetchedInst<'s, 'c> {
    #[inline(always)]
    pub(super) fn op(&self) -> RegOp {
        self.op
    }

    #[cfg(test)]
    #[inline(always)]
    pub(super) fn after_pc(&self) -> AfterPc<'s> {
        // SAFETY: `self.ptr` is in `[code.base, code.base + len)`, so `add(1)` is at
        // most one-past-end of the same allocated `[RegInst]` slice with provenance intact.
        AfterPc(unsafe { self.ptr.add(1) }, self.brand)
    }

    /// Narrows to `OpInst<OP>` after checking `self.op as u8 == OP`.
    /// Called inside `RegOp::X =>`, LLVM folds the check to `true`.
    #[inline(always)]
    pub(super) fn narrow<const OP: u8>(self) -> OpInst<'s, 'c, OP> {
        assert_eq!(self.op as u8, OP, "FetchedInst::narrow opcode mismatch");
        OpInst::new(
            self.ptr,
            #[cfg(debug_assertions)]
            self.code_end,
        )
    }

    /// Narrows to `StoreOrAssignInst` for `StoreLocal | AssignLocal`.
    #[inline(always)]
    pub(super) fn narrow_store_or_assign(self) -> StoreOrAssignInst<'s, 'c> {
        let () = StoreOrAssignInst::_CHECK;
        assert!(
            matches!(self.op, RegOp::StoreLocal | RegOp::AssignLocal),
            "narrow_store_or_assign opcode mismatch"
        );
        StoreOrAssignInst {
            ptr: self.ptr,
            op: self.op,
            #[cfg(debug_assertions)]
            code_end: self.code_end,
            brand: self.brand,
            _life: PhantomData,
        }
    }

    /// Narrows to `GetNamedInst` for `GetPropNamed | GetThisPropNamed`.
    #[inline(always)]
    pub(super) fn narrow_get_named(self) -> GetNamedInst<'s, 'c> {
        let () = GetNamedInst::_CHECK;
        assert!(
            matches!(self.op, RegOp::GetPropNamed | RegOp::GetThisPropNamed),
            "narrow_get_named opcode mismatch"
        );
        GetNamedInst {
            ptr: self.ptr,
            op: self.op,
            #[cfg(debug_assertions)]
            code_end: self.code_end,
            brand: self.brand,
            _life: PhantomData,
        }
    }

    /// Narrows the `GlobalOp` arm at entry so `self.op` dies before the helper call.
    #[inline(always)]
    pub(super) fn narrow_global_op(self) -> NonTermInst<'s, 'c> {
        const {
            assert!(!op_spec(RegOp::LoadGlobal).terminator);
            assert!(!op_spec(RegOp::StoreGlobalStrict).terminator);
            assert!(!op_spec(RegOp::StoreGlobalSloppy).terminator);
            assert!(!op_spec(RegOp::StoreLocalOrGlobalSloppy).terminator);
            assert!(!op_spec(RegOp::UpdateGlobal).terminator);
            assert!(!op_spec(RegOp::BinaryGlobal).terminator);
        }
        assert!(
            matches!(
                self.op,
                RegOp::LoadGlobal
                    | RegOp::StoreGlobalStrict
                    | RegOp::StoreGlobalSloppy
                    | RegOp::StoreLocalOrGlobalSloppy
                    | RegOp::UpdateGlobal
                    | RegOp::BinaryGlobal
            ),
            "narrow_global_op opcode mismatch"
        );
        NonTermInst {
            ptr: self.ptr,
            #[cfg(debug_assertions)]
            code_end: self.code_end,
            brand: self.brand,
            _life: PhantomData,
        }
    }

    /// Narrows the `InlineGeneral` arm at entry so `self.op` dies before the helper call.
    #[inline(always)]
    pub(super) fn narrow_inline_general(self) -> NonTermInst<'s, 'c> {
        const {
            assert!(!op_spec(RegOp::BindingBoundary).terminator);
            assert!(!op_spec(RegOp::Typeof).terminator);
            assert!(!op_spec(RegOp::NewArray).terminator);
            assert!(!op_spec(RegOp::NewConstArray).terminator);
            assert!(!op_spec(RegOp::NewObjectLiteral).terminator);
            assert!(!op_spec(RegOp::NewObjectDataLiteral).terminator);
            assert!(!op_spec(RegOp::ForInKeyIsEnumerable).terminator);
            assert!(!op_spec(RegOp::GetIterator).terminator);
            assert!(!op_spec(RegOp::IteratorClose).terminator);
            assert!(!op_spec(RegOp::IteratorStep).terminator);
            assert!(!op_spec(RegOp::RequireCallable).terminator);
        }
        assert!(
            matches!(
                self.op,
                RegOp::BindingBoundary
                    | RegOp::Typeof
                    | RegOp::NewArray
                    | RegOp::NewConstArray
                    | RegOp::NewObjectLiteral
                    | RegOp::NewObjectDataLiteral
                    | RegOp::ForInKeyIsEnumerable
                    | RegOp::GetIterator
                    | RegOp::IteratorClose
                    | RegOp::IteratorStep
                    | RegOp::RequireCallable
            ),
            "narrow_inline_general opcode mismatch"
        );
        NonTermInst {
            ptr: self.ptr,
            #[cfg(debug_assertions)]
            code_end: self.code_end,
            brand: self.brand,
            _life: PhantomData,
        }
    }
}

/// Length-free instruction-stream pointer (8 bytes in release builds), branded
/// to segment `'s`.
#[derive(Clone, Copy)]
pub(super) struct CodeRef<'s, 'c> {
    base: *const RegInst,
    #[cfg(debug_assertions)]
    len: usize,
    _marker: PhantomData<(&'c [RegInst], Brand<'s>)>,
}

impl<'s, 'c> CodeRef<'s, 'c> {
    /// Single segment-exit index recomputation helper: converts a branded
    /// pointer `ptr` in `[self.base, self.base + len]` back to its `usize`
    /// instruction index via `offset_from`.
    ///
    /// # Safety
    /// `ptr` must be derived from `self.base` and lie in `[self.base, self.base + len]`.
    #[inline(always)]
    unsafe fn ptr_to_index(self, ptr: *const RegInst) -> usize {
        #[cfg(debug_assertions)]
        {
            // SAFETY: `enter_segment` constructed `self.base` and `self.len`
            // from `&'c [RegInst]`.
            let end = unsafe { self.base.add(self.len) };
            debug_assert!(
                ptr >= self.base && ptr <= end,
                "CodeRef::ptr_to_index out of bounds: base={:?} ptr={:?} end={:?}",
                self.base,
                ptr,
                end
            );
        }
        // SAFETY: Caller guarantees `ptr` was derived from `self.base` within
        // the same allocated `[RegInst]` object (`[self.base, self.base + len]`),
        // with `ptr >= self.base` and aligned to `RegInst`.
        let idx = unsafe { ptr.offset_from(self.base) };
        debug_assert!(idx >= 0);
        #[cfg(debug_assertions)]
        debug_assert!((idx as usize) <= self.len);
        idx as usize
    }

    /// Converts a verified `Pc<'s>` (`[self.base, self.base + len)`) back to
    /// its `usize` instruction index (`0..len`).
    #[inline(always)]
    pub(super) fn pc_index(self, pc: Pc<'s>) -> usize {
        // SAFETY: `Pc<'s>` is always derived from `self.base` inside
        // `[self.base, self.base + len)` (enforced by `Brand<'s>`).
        let idx = unsafe { self.ptr_to_index(pc.0) };
        #[cfg(debug_assertions)]
        debug_assert!(idx < self.len);
        idx
    }

    /// Converts a verified `AfterPc<'s>` (`[self.base + 1, self.base + len]`)
    /// back to its `usize` instruction index (`1..=len`).
    #[inline(always)]
    pub(super) fn after_pc_index(self, after: AfterPc<'s>) -> usize {
        // SAFETY: `AfterPc<'s>` is always `pc.0.add(1)` for a verified `Pc<'s>`
        // in `[self.base, self.base + len)`, so `after.0` lies in
        // `[self.base + 1, self.base + len]` with `self.base` provenance.
        let idx = unsafe { self.ptr_to_index(after.0) };
        #[cfg(debug_assertions)]
        debug_assert!(idx >= 1 && idx <= self.len);
        idx
    }

    /// Copies the raw [`RegInst`] at `after.0.sub(1)` (used once per segment
    /// exit outside the hot `'dispatch` loop).
    #[inline(always)]
    pub(super) fn inst_copy_prev(self, after: AfterPc<'s>) -> RegInst {
        #[cfg(debug_assertions)]
        {
            let idx = self.after_pc_index(after);
            debug_assert!(idx >= 1 && idx <= self.len);
        }
        // SAFETY: `AfterPc<'s>` is constructed solely from `pc.0.add(1)` where
        // `pc: Pc<'s>` points inside `[self.base, self.base + len)`, so
        // `after.0.sub(1)` points to that valid initialized `RegInst` for `'c`.
        unsafe { *after.0.sub(1) }
    }

    /// Fetches the instruction at verified `pc` and advances
    /// `after_pc = pc.add(1)` once up front without reading `self.base`.
    #[cfg(test)]
    #[inline(always)]
    pub(super) fn fetch(self, pc: Pc<'s>) -> FetchedInst<'s, 'c> {
        #[cfg(debug_assertions)]
        let _ = self.pc_index(pc);
        // SAFETY: `pc.0` can only be constructed inside `[self.base, self.base + len)`
        // with full slice provenance from `self.base`.
        let op = unsafe { (*pc.0).op };
        FetchedInst {
            ptr: pc.0,
            op,
            #[cfg(debug_assertions)]
            // SAFETY: `self.base` is valid for `self.len` elements from `enter_segment`.
            code_end: unsafe { self.base.add(self.len) },
            brand: Brand::new(),
            _life: PhantomData,
        }
    }

    #[cfg(debug_assertions)]
    #[inline(always)]
    pub(super) fn as_slice(self) -> &'c [RegInst] {
        // SAFETY: `enter_segment` constructed `self.base` and `self.len` from
        // `&'c [RegInst]`.
        unsafe { std::slice::from_raw_parts(self.base, self.len) }
    }
}

/// Length-free mutable register-window pointer (8 bytes in release builds),
/// branded to segment `'s`.
///
/// Lifetime `'r` borrows `FrameStorage::registers` exclusively for the duration
/// of `enter_segment`.
pub(in crate::bytecode) struct RegWindow<'s, 'r> {
    base: std::ptr::NonNull<Value>,
    #[cfg(debug_assertions)]
    len: usize,
    _marker: PhantomData<(&'r mut [Value], Brand<'s>)>,
}

/// Gives LLVM's register allocator a zero-instruction loop-header use of
/// `regs_ptr` on x86_64 release builds so `RAGreedy` keeps `regs_ptr` in a
/// callee-saved register (`%rbx`) instead of demoting it to caller-saved `%r11`
/// or spilling it across the large dispatch switch.
///
/// This is a register-allocation hint that a compiler upgrade can invalidate;
/// `ASM_SUMMARY` checks that `regs_ptr` and `pc` stay in callee-saved registers
/// without stack reloads in non-call arms.
#[inline(always)]
pub(in crate::bytecode::vm) fn pin_dispatch_regs<'s, 'r>(regs: &RegWindow<'s, 'r>) {
    #[cfg(all(not(miri), not(debug_assertions), target_arch = "x86_64"))]
    {
        let regs_ptr = regs.base.as_ptr();
        // SAFETY: Empty inline asm comment with `nomem, nostack, preserves_flags`
        // emits zero instructions and touches no memory, stack, flags, or registers.
        unsafe {
            std::arch::asm!(
                "/* {0} */",
                in(reg) regs_ptr,
                options(nomem, nostack, preserves_flags),
            );
        }
    }
    #[cfg(not(all(not(miri), not(debug_assertions), target_arch = "x86_64")))]
    {
        let _ = regs;
    }
}

/// Classification of a verified call instruction's callee register.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(in crate::bytecode::vm) enum CalleeCheck {
    Native,
    Js,
    NonCallable,
}

impl<'s, 'r> RegWindow<'s, 'r> {
    /// Classifies `regs[reg]` once in `dispatch.rs` so native calls enter
    /// `try_fast_native_slice_call_in_regs` directly while JS calls route to
    /// `try_fast_call` / `try_fast_call_resolved`.
    #[inline(always)]
    pub(in crate::bytecode::vm) fn classify_callee(&self, reg: Reg<'s>) -> CalleeCheck {
        match self.get(reg).as_function() {
            Some(f) if f.native_entry.is_some() => CalleeCheck::Native,
            Some(_) => CalleeCheck::Js,
            None => CalleeCheck::NonCallable,
        }
    }

    /// Reborrows this register window by value (a single pointer in release
    /// builds) so `#[inline(never)]` helpers receive `regs` in a register
    /// instead of taking `&mut regs` and spilling `regs` to the stack.
    #[inline(always)]
    pub(in crate::bytecode::vm) fn reborrow(&mut self) -> RegWindow<'s, '_> {
        RegWindow {
            base: self.base,
            #[cfg(debug_assertions)]
            len: self.len,
            _marker: PhantomData,
        }
    }

    #[inline(always)]
    pub(in crate::bytecode) fn get(&self, reg: Reg<'s>) -> &Value {
        #[cfg(debug_assertions)]
        debug_assert!(
            reg.0 < self.len,
            "RegWindow::get idx={} >= len={}",
            reg.0,
            self.len
        );
        // SAFETY: `enter_segment` verified `regs.len() >= num_registers` and
        // `reg: Reg<'s>` was minted from a verified operand `< num_registers`
        // of the same `'s`-branded `VerifiedInsts`. `&self` prevents aliasing
        // mutable references.
        unsafe { &*self.base.as_ptr().add(reg.0) }
    }

    #[inline(always)]
    pub(in crate::bytecode) fn get_mut(&mut self, reg: Reg<'s>) -> &mut Value {
        #[cfg(debug_assertions)]
        debug_assert!(
            reg.0 < self.len,
            "RegWindow::get_mut idx={} >= len={}",
            reg.0,
            self.len
        );
        // SAFETY: `reg.0 < num_registers <= regs.len()`, `'s`-branded to this
        // segment, and `&mut self` guarantees exclusive access.
        unsafe { &mut *self.base.as_ptr().add(reg.0) }
    }

    /// Checked accessor for any computed index outside a verified operand field
    /// (for example `CallResolved`'s `inst.b + 1`).
    #[cfg(test)]
    #[inline(always)]
    pub(super) fn get_checked(
        &self,
        idx: usize,
        tables: &VerifiedTables<'s, '_>,
    ) -> Option<&Value> {
        #[cfg(debug_assertions)]
        debug_assert_eq!(tables.regs_len, self.len);
        if idx < tables.regs_len {
            // SAFETY: `idx < tables.regs_len`, and `Brand<'s>` guarantees
            // `tables.regs_len` is the exact length of `self`'s backing slice.
            Some(unsafe { &*self.base.as_ptr().add(idx) })
        } else {
            None
        }
    }

    /// Returns `Some((&regs[src], &mut regs[dst]))` when `src != dst`, or
    /// `None` if `src == dst` (preventing aliasing mutable references).
    #[inline(always)]
    pub(super) fn get_src_dst_mut(
        &mut self,
        src: Reg<'s>,
        dst: Reg<'s>,
    ) -> Option<(&Value, &mut Value)> {
        if src.0 == dst.0 {
            return None;
        }
        #[cfg(debug_assertions)]
        {
            debug_assert!(src.0 < self.len);
            debug_assert!(dst.0 < self.len);
        }
        let base = self.base.as_ptr();
        // SAFETY: `src.0 != dst.0` (checked above), both `< num_registers <= regs.len()`,
        // and `&mut self` guarantees exclusive access to the register window.
        Some(unsafe { (&*base.add(src.0), &mut *base.add(dst.0)) })
    }

    /// Copies `regs[src]` into `regs[dst]` without per-op bounds checks.
    #[inline(always)]
    pub(super) fn copy_slot(&mut self, dst: Reg<'s>, src: Reg<'s>) {
        if dst.0 == src.0 {
            return;
        }
        #[cfg(debug_assertions)]
        {
            debug_assert!(src.0 < self.len);
            debug_assert!(dst.0 < self.len);
        }
        let base = self.base.as_ptr();
        // SAFETY: `src.0 != dst.0` and both `< num_registers <= regs.len()`.
        let (src_ref, dst_mut) = unsafe { (&*base.add(src.0), &mut *base.add(dst.0)) };
        copy_value_into_slot(dst_mut, src_ref);
    }

    /// Moves `regs[src]` into `regs[dst]` (replacing `regs[src]` with
    /// `Undefined`) without per-op bounds checks.
    #[inline(always)]
    pub(super) fn move_slot(&mut self, dst: Reg<'s>, src: Reg<'s>) {
        #[cfg(debug_assertions)]
        {
            debug_assert!(src.0 < self.len);
            debug_assert!(dst.0 < self.len);
        }
        let value = std::mem::replace(self.get_mut(src), Value::undefined());
        store_slot(self.get_mut(dst), value);
    }

    /// Reconstructs `&mut [Value]` for out-of-line helpers using the
    /// `'s`-branded `regs_len` recorded at segment entry.
    #[inline(always)]
    pub(super) fn as_slice_mut(&mut self, tables: &VerifiedTables<'s, '_>) -> &mut [Value] {
        #[cfg(debug_assertions)]
        debug_assert_eq!(tables.regs_len, self.len);
        // SAFETY: `Brand<'s>` guarantees `tables` was constructed by the same
        // `enter_segment` call as `self`, so `self.base` is valid for
        // `tables.regs_len` contiguous `Value` slots for the borrow duration.
        unsafe { std::slice::from_raw_parts_mut(self.base.as_ptr(), tables.regs_len) }
    }
}

/// Verified table view backed by the single co-owned [`VerifiedInsts`]
/// reference plus private `regs_len`, branded to segment `'s`.
///
/// Storing `&'c VerifiedInsts` rather than four eager table base pointers avoids
/// loading and spilling `constants`, `named_get_sites`, `named_set_sites`, and
/// `global_caches` pointers on every call/return segment entry that never reads
/// those tables.
#[derive(Clone, Copy)]
pub(super) struct VerifiedTables<'s, 'c> {
    verified: &'c VerifiedInsts,
    regs_len: usize,
    _marker: PhantomData<Brand<'s>>,
}

impl<'s, 'c> VerifiedTables<'s, 'c> {
    #[inline(always)]
    pub(super) fn constants(&self) -> &'c [Value] {
        &self.verified.constants
    }

    #[inline(always)]
    pub(super) fn const_at(&self, idx: ConstIdx<'s>) -> &'c Value {
        debug_assert!(
            idx.0 < self.verified.constants.len(),
            "VerifiedTables::const_at idx={} >= len={}",
            idx.0,
            self.verified.constants.len()
        );
        // SAFETY: `VerifiedInsts::verify` proved `idx < self.verified.constants.len()`
        // on this co-owned immutable `Rc<[Value]>`, and `Brand<'s>` ties `idx`
        // to the same `VerifiedInsts`.
        unsafe { &*self.verified.constants.as_ptr().add(idx.0) }
    }

    #[inline(always)]
    pub(super) fn named_get_site_at(&self, idx: NamedGetSiteIdx<'s>) -> &'c NamedGetSite {
        debug_assert!(
            idx.0 < self.verified.named_get_sites.len(),
            "VerifiedTables::named_get_site_at idx={} >= len={}",
            idx.0,
            self.verified.named_get_sites.len()
        );
        // SAFETY: `VerifiedInsts::verify` proved `idx < self.verified.named_get_sites.len()`
        // on this co-owned immutable `Rc<[NamedGetSite]>`, and `Brand<'s>` ties
        // `idx` to the same `VerifiedInsts`.
        unsafe { &*self.verified.named_get_sites.as_ptr().add(idx.0) }
    }

    #[inline(always)]
    pub(super) fn named_set_site_at(&self, idx: NamedSetSiteIdx<'s>) -> &'c NamedSetSite {
        debug_assert!(
            idx.0 < self.verified.named_set_sites.len(),
            "VerifiedTables::named_set_site_at idx={} >= len={}",
            idx.0,
            self.verified.named_set_sites.len()
        );
        // SAFETY: `VerifiedInsts::verify` proved `idx < self.verified.named_set_sites.len()`
        // on this co-owned immutable `Rc<[NamedSetSite]>`, and `Brand<'s>` ties
        // `idx` to the same `VerifiedInsts`.
        unsafe { &*self.verified.named_set_sites.as_ptr().add(idx.0) }
    }

    #[inline(always)]
    pub(super) fn global_cache_at(&self, idx: GlobalCacheIdx<'s>) -> &'c GlobalBindingCache {
        debug_assert!(
            idx.0 < self.verified.global_caches.len(),
            "VerifiedTables::global_cache_at idx={} >= len={}",
            idx.0,
            self.verified.global_caches.len()
        );
        // SAFETY: `VerifiedInsts::verify` proved `idx < self.verified.global_caches.len()`
        // on this co-owned immutable `Rc<[GlobalBindingCache]>`, and `Brand<'s>`
        // ties `idx` to the same `VerifiedInsts`.
        unsafe { &*self.verified.global_caches.as_ptr().add(idx.0) }
    }
}

/// Separate 1-byte exit discriminator returned alongside `(pc, RegInst)` so
/// rustc never niche-packs `RegInst` inside nested `Option<Option<RegInst>>`
/// (which splits byte 0 from bytes 1..12 and causes overlapping unaligned stack
/// copies on every call and return).
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::bytecode) enum SegmentTag {
    Miss = 0,
    Interrupt = 1,
    OutOfBounds = 2,
}

/// Rank-2 runner invoked inside [`enter_segment`] so the caller can annotate
/// `run` with `#[cfg_attr(not(debug_assertions), inline(always))]` (which Rust
/// closures cannot carry), guaranteeing single-function release codegen while
/// keeping debug builds out-of-line for callback recursion depth.
#[cfg(test)]
pub(super) trait SegmentRunner<'r, 'c> {
    type Output;

    fn run<'s>(
        self,
        code: CodeRef<'s, 'c>,
        regs: RegWindow<'s, 'r>,
        tables: VerifiedTables<'s, 'c>,
        entry_pc: Pc<'s>,
    ) -> Self::Output;
}

/// Single segment-entry proof boundary: checks `entry_pc` and `regs.len()`
/// once (all bytecode tables are structurally co-owned by `verified`), then
/// invokes `runner.run(...)` with a fresh invariant lifetime brand `'s`.
#[cfg(test)]
#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
pub(super) fn enter_segment<
    'r,
    'c,
    T: SegmentRunner<'r, 'c, Output = (usize, SegmentTag, RegInst)>,
>(
    regs: &'r mut [Value],
    verified: &'c VerifiedInsts,
    entry_pc: usize,
    runner: T,
) -> (usize, SegmentTag, RegInst) {
    if entry_pc >= verified.insts.len() || regs.len() < usize::from(verified.num_registers) {
        return (
            entry_pc,
            SegmentTag::OutOfBounds,
            RegInst::new(RegOp::Unreachable),
        );
    }
    let regs_len = regs.len();
    let brand = Brand::new();
    let code = CodeRef {
        base: verified.insts.as_ptr(),
        #[cfg(debug_assertions)]
        len: verified.insts.len(),
        _marker: PhantomData,
    };
    let window = RegWindow {
        // SAFETY: `regs` is a valid Rust slice, so `regs.as_mut_ptr()` is non-null.
        base: unsafe { std::ptr::NonNull::new_unchecked(regs.as_mut_ptr()) },
        #[cfg(debug_assertions)]
        len: regs_len,
        _marker: PhantomData,
    };
    let tables = VerifiedTables {
        verified,
        regs_len,
        _marker: PhantomData,
    };
    // SAFETY: `entry_pc < verified.insts.len()` was just verified above, so
    // `code.base.add(entry_pc)` lies strictly inside `[code.base, code.base + len)`
    // with `code.base`'s provenance intact.
    let entry_ptr = unsafe { code.base.add(entry_pc) };
    runner.run(code, window, tables, Pc(entry_ptr, brand))
}

mod exec_frame;
mod exec_frame_calls;
mod exec_frame_entry;
mod exec_frame_extended;
mod generator_fast;
pub(super) use exec_frame::{
    ActiveAccess, ActiveRef, ExecCtx, ExecFramePtr, ExecFrameRef, FastSegmentRunner, FrameRef,
    SegmentOutcome, exec_frame_bytecode, exec_frame_callee_fn, exec_frame_cold,
    exec_frame_copy_static_active, exec_frame_inline_cell, exec_frame_is_root, exec_frame_owner,
    exec_frame_prefix, exec_frame_realm, exec_frame_root_env,
};
pub(super) use exec_frame_entry::enter_fast_segment;
pub(super) use generator_fast::resume_fast_generator_segment;

#[cfg(test)]
#[path = "../unchecked_tests.rs"]
mod tests;
