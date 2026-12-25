//! Lowers the exits of a positional body (see [`crate::bytecode::try_regions`]).
//!
//! An exit that no finalizer observes is a plain `Return` or `Jump`. The others
//! store their completion kind, and a `return` its value, in the slots of the
//! nearest finalizer and jump to it. That finalizer's `EndFinally` becomes a
//! chain of compares over the kinds that can reach it, each continuing its exit
//! outward, with the cold `EndFinally` instruction last for a throw. Everything
//! but the throw therefore runs on ordinary hot instructions.

use qjs_ast::BinaryOp;

use crate::binding::ScopeId;
use crate::bytecode::ir::CompletionSlots;
use crate::bytecode::reg_code::{
    FLAG_CMP_LHS_LOCAL, FLAG_CMP_POP_FALLTHROUGH, FLAG_SRC_LOCAL, RegInst, RegOp, encode_binary_op,
};
use crate::bytecode::try_regions::{Exit, RegionPlan};
use crate::bytecode::vm_try::CompletionKind;

use super::operand_resolve::Lowerer;

pub(super) struct ExitLowerer<'a> {
    regions: &'a RegionPlan,
    /// Branches to an instruction inside an expansion, which has no op index of
    /// its own: `(instruction, target instruction)`.
    local_labels: Vec<(usize, usize)>,
}

impl<'a> ExitLowerer<'a> {
    pub(super) fn new(regions: &'a RegionPlan) -> Self {
        Self {
            regions,
            local_labels: Vec::new(),
        }
    }

    #[inline(never)]
    pub(super) fn emit_return(
        &self,
        lowerer: &mut Lowerer<'_>,
        exit: Exit,
        src: u16,
        src_is_local: bool,
        scope: ScopeId,
    ) {
        let flags = if src_is_local { FLAG_SRC_LOCAL } else { 0 };
        match exit {
            Exit::Direct => {
                lowerer.emit(RegInst::full(RegOp::Return, flags, src, 0, 0, 0), scope);
            }
            Exit::Finalizer { target, completion } => {
                let value = completion.value() as u16;
                lowerer.emit(
                    RegInst::full(RegOp::StoreLocal, flags, value, src, 0, 0),
                    scope,
                );
                self.emit_enter_finalizer(
                    lowerer,
                    CompletionKind::Return,
                    target,
                    completion,
                    scope,
                );
            }
        }
    }

    #[inline(never)]
    pub(super) fn emit_jump(
        &self,
        lowerer: &mut Lowerer<'_>,
        exit: Exit,
        jump_target: usize,
        scope: ScopeId,
    ) {
        match exit {
            Exit::Direct => emit_op_jump(lowerer, jump_target, scope),
            Exit::Finalizer { target, completion } => self.emit_enter_finalizer(
                lowerer,
                CompletionKind::Jump(jump_target),
                target,
                completion,
                scope,
            ),
        }
    }

    #[inline(never)]
    fn emit_enter_finalizer(
        &self,
        lowerer: &mut Lowerer<'_>,
        kind: CompletionKind,
        target: usize,
        completion: CompletionSlots,
        scope: ScopeId,
    ) {
        lowerer.emit(
            RegInst::full(
                RegOp::StoreConstLocal,
                0,
                completion.kind() as u16,
                0,
                0,
                self.regions.kind_constant(kind),
            ),
            scope,
        );
        emit_op_jump(lowerer, target, scope);
    }

    /// `scratch` is a free operand register for the compare results.
    #[inline(never)]
    pub(super) fn emit_end_finally(
        &mut self,
        lowerer: &mut Lowerer<'_>,
        completion: CompletionSlots,
        pc: usize,
        scratch: u16,
        scope: ScopeId,
    ) {
        let regions = self.regions;
        let end = &regions.finalizer_ends[&pc];
        let kind_slot = completion.kind() as u16;
        // Entered normally: the kind is `false`.
        lowerer.emit(
            RegInst::full(
                RegOp::JumpIfFalse,
                FLAG_SRC_LOCAL,
                kind_slot,
                0,
                0,
                op_target(pc + 1),
            ),
            scope,
        );
        let mut on_kind =
            |lowerer: &mut Lowerer<'_>, kind: CompletionKind, onward: &dyn Fn(&mut Lowerer<'_>)| {
                let compare = lowerer.insts.len();
                lowerer.emit(
                    RegInst::full(
                        RegOp::CompareConstJumpFalse,
                        FLAG_CMP_LHS_LOCAL
                            | FLAG_CMP_POP_FALLTHROUGH
                            | encode_binary_op(BinaryOp::StrictEq),
                        scratch,
                        kind_slot,
                        regions.kind_constant(kind) as u16,
                        0,
                    ),
                    scope,
                );
                onward(lowerer);
                self.local_labels.push((compare, lowerer.insts.len()));
            };
        let exits = ExitLowerer::new(regions);
        if let Some(exit) = end.returns {
            let value = completion.value() as u16;
            on_kind(lowerer, CompletionKind::Return, &|lowerer| {
                exits.emit_return(lowerer, exit, value, true, scope);
            });
        }
        for &(target, exit) in &end.jumps {
            on_kind(lowerer, CompletionKind::Jump(target), &|lowerer| {
                exits.emit_jump(lowerer, exit, target, scope);
            });
        }
        lowerer.emit(RegInst::op_a(RegOp::EndFinally, kind_slot), scope);
    }

    /// Runs after op-index targets were mapped to instructions.
    pub(super) fn patch_local_labels(&self, insts: &mut [RegInst]) {
        for &(inst, target) in &self.local_labels {
            insts[inst].imm = super::single_op::checked_u32(target);
        }
    }
}

fn op_target(pc: usize) -> u32 {
    super::single_op::checked_u32(pc)
}

/// Emits a jump to an op index, mapped with all the others after lowering.
fn emit_op_jump(lowerer: &mut Lowerer<'_>, target: usize, scope: ScopeId) {
    lowerer.emit(RegInst::op_imm(RegOp::Jump, op_target(target)), scope);
}
