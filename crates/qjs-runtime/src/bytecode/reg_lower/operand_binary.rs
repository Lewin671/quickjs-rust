//! Binary, update-fusion, and generic fallback lowering for [`Lowerer`].
//!
//! Separated from [`super::operand_resolve`] to keep every lowering file
//! reviewable and well below the repository file-size budget while sharing the
//! same virtual operand stack and materialization invariants.

use qjs_ast::BinaryOp;

use crate::binding::ScopeId;
use crate::bytecode::binding_plan::BindingPlan;
use crate::bytecode::ir::Op;
use crate::bytecode::reg_code::{
    FLAG_BIN_ASSIGN_DST, FLAG_BIN_LHS_LOCAL, FLAG_BIN_RHS_LOCAL, FLAG_BOUNDARY_HAS_STARTS,
    FLAG_CMP_LHS_LOCAL, FLAG_CMP_POP_FALLTHROUGH, FLAG_CMP_RHS_LOCAL, FLAG_UPDATE_POSTFIX,
    FLAG_UPDATE_PRODUCE_VALUE, NO_REG, RegInst, RegOp, encode_binary_op, encode_update_op,
};

use super::operand_resolve::{Lowerer, VirtualOp};
use super::single_op::{checked_u32, lower_single_op};
use super::{is_fusable_compare, stack_effect};

impl Lowerer<'_> {
    #[inline(never)]
    pub(super) fn resolve_binary_reg_pair(
        &mut self,
        lhs_op: VirtualOp,
        rhs_op: VirtualOp,
        base_d: usize,
        lhs_local_flag: u8,
        rhs_local_flag: u8,
        scope: ScopeId,
    ) -> (u16, u16, u8) {
        let rhs_impure_mat = !matches!(
            rhs_op,
            VirtualOp::Local {
                non_sloppy: true,
                ..
            }
        ) && !rhs_op.is_pure_or_materialized();
        let (lhs_reg, lhs_flag) = match lhs_op {
            VirtualOp::Local {
                slot,
                non_sloppy: true,
                ..
            } if !rhs_impure_mat || lhs_op.is_stable_operand() => (slot, lhs_local_flag),
            other => (self.materialize_value(other, self.temp(base_d), scope), 0),
        };
        let (rhs_reg, rhs_flag) = match rhs_op {
            VirtualOp::Local {
                slot,
                non_sloppy: true,
                ..
            } => (slot, rhs_local_flag),
            other => (
                self.materialize_value(other, self.temp(base_d + 1), scope),
                0,
            ),
        };
        (lhs_reg, rhs_reg, lhs_flag | rhs_flag)
    }

    /// Lowers `Op::ToNumeric`, fusing postfix/prefix/discarded `UpdateLocal`
    /// and `UpdateGlobal` patterns when unpinned. Returns the number of stack
    /// `Op`s consumed (`1`, `3`, or `4`).
    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    pub(super) fn lower_to_numeric(
        &mut self,
        pc: usize,
        global_scope: bool,
        is_ref: bool,
        code_slots: &[Option<Op>],
        pinned: &[bool],
        hard_barrier: &[bool],
        has_reference_event: &[bool],
        scope: ScopeId,
    ) -> usize {
        let len = code_slots.len();
        if !is_ref
            && pc + 3 < len
            && !pinned[pc + 1]
            && !pinned[pc + 2]
            && !pinned[pc + 3]
            && !hard_barrier[pc + 1]
            && !hard_barrier[pc + 2]
            && !hard_barrier[pc + 3]
            && !has_reference_event[pc + 3]
            && let (
                Some(VirtualOp::Local {
                    slot,
                    non_sloppy: true,
                    ..
                }),
                Some(Op::AssignLocal(dst_slot)),
            ) = (self.vstack.last(), code_slots[pc + 3].as_ref())
            && usize::from(*slot) == *dst_slot
        {
            // Postfix `x++`/`x--`: `Local(s); ToNumeric; Dup; Update(uop); AssignLocal(s)`.
            // Prefix `++x`/`--x`: `Local(s); ToNumeric; Update(uop); Dup; AssignLocal(s)`.
            let matched = match (code_slots[pc + 1].as_ref(), code_slots[pc + 2].as_ref()) {
                (Some(Op::Dup), Some(Op::Update(uop))) => Some((*uop, FLAG_UPDATE_POSTFIX)),
                (Some(Op::Update(uop)), Some(Op::Dup)) => Some((*uop, 0_u8)),
                _ => None,
            };
            if let Some((uop, postfix_flag)) = matched {
                let slot = *slot;
                self.vstack.pop();
                let base_d = self.vstack.len();
                self.materialize_local_slot(slot, base_d, scope);
                self.prepare_effect_below(base_d, scope);
                let dst = self.temp(base_d);
                self.emit(
                    RegInst::full(
                        RegOp::UpdateLocal,
                        encode_update_op(uop) | FLAG_UPDATE_PRODUCE_VALUE | postfix_flag,
                        slot,
                        dst,
                        0,
                        0,
                    ),
                    scope,
                );
                self.vstack.push(VirtualOp::Reg { reg: dst });
                return 4;
            }
        }
        if !is_ref
            && pc + 2 < len
            && !pinned[pc + 1]
            && !pinned[pc + 2]
            && !hard_barrier[pc + 1]
            && !hard_barrier[pc + 2]
            && let Some(Op::Update(uop)) = code_slots[pc + 1].as_ref()
        {
            let uop = *uop;
            // Discarded `Local(s); ToNumeric; Update(uop); AssignLocal(s)`.
            if let (
                Some(VirtualOp::Local {
                    slot,
                    non_sloppy: true,
                    ..
                }),
                Some(Op::AssignLocal(dst_slot)),
            ) = (self.vstack.last(), code_slots[pc + 2].as_ref())
                && usize::from(*slot) == *dst_slot
                && !has_reference_event[pc + 2]
            {
                let slot = *slot;
                self.vstack.pop();
                self.materialize_local_slot(slot, self.vstack.len(), scope);
                self.prepare_effect_below(self.vstack.len(), scope);
                self.emit(
                    RegInst::full(
                        RegOp::UpdateLocal,
                        encode_update_op(uop),
                        slot,
                        NO_REG,
                        0,
                        0,
                    ),
                    scope,
                );
                return 3;
            }
            // Global-hoisted `Local(slot); ToNumeric; Update(uop); StoreGlobalSloppy { slot, name }`.
            if global_scope
                && let (
                    Some(VirtualOp::Local {
                        slot,
                        non_sloppy: true,
                        ..
                    }),
                    Some(Op::StoreGlobalSloppy {
                        slot: store_slot,
                        name,
                    }),
                ) = (self.vstack.last(), code_slots[pc + 2].as_ref())
                && usize::from(*slot) == *store_slot
                && !has_reference_event[pc + 2]
                && self
                    .locals
                    .get(usize::from(*slot))
                    .is_some_and(|l| l.hoisted && !l.compiler_temporary && l.name == *name)
            {
                let slot = *slot;
                let name = name.clone();
                self.vstack.pop();
                self.emit_update_global(uop, 1, slot, name, scope);
                return 3;
            }
            // `Global(name); ToNumeric; Update(uop); StoreGlobal*(name)`.
            if let Some(VirtualOp::Global { name: load_name }) = self.vstack.last() {
                let store_match = match code_slots[pc + 2].as_ref() {
                    Some(Op::StoreGlobalStrict(store_name)) if store_name == load_name => {
                        Some((0_u8, 0_u16))
                    }
                    Some(Op::StoreGlobalSloppy { slot, name })
                        if name == load_name && *slot <= u16::MAX as usize =>
                    {
                        Some((1_u8, *slot as u16))
                    }
                    Some(Op::StoreLocalOrGlobalSloppy { slot, name })
                        if name == load_name && *slot <= u16::MAX as usize =>
                    {
                        Some((2_u8, *slot as u16))
                    }
                    _ => None,
                };
                if let Some((kind, slot)) = store_match {
                    let Some(VirtualOp::Global { name }) = self.vstack.pop() else {
                        unreachable!();
                    };
                    self.emit_update_global(uop, kind, slot, name, scope);
                    return 3;
                }
            }
        }
        let val = self.vstack.pop().expect("ToNumeric operand");
        self.prepare_effect_below(self.vstack.len(), scope);
        let reg = self.temp(self.vstack.len());
        self.materialize_value(val, reg, scope);
        self.emit(RegInst::op_ab(RegOp::ToNumeric, reg, reg), scope);
        self.vstack.push(VirtualOp::Reg { reg });
        1
    }

    #[inline(never)]
    fn emit_update_global(
        &mut self,
        uop: qjs_ast::UpdateOp,
        kind: u8,
        slot: u16,
        name: String,
        scope: ScopeId,
    ) {
        if kind != 0 {
            self.materialize_local_slot(slot, self.vstack.len(), scope);
        }
        self.prepare_effect_below(self.vstack.len(), scope);
        let sidx = self.tables.intern_string(name);
        self.emit(
            RegInst::full(
                RegOp::UpdateGlobal,
                encode_update_op(uop) | (kind << 2),
                0,
                slot,
                0,
                sidx,
            ),
            scope,
        );
    }

    /// Lowers `Op::Binary` (including `CompareJumpFalse` / `CompareConstJumpFalse` /
    /// `CompareGlobalConstJumpFalse` / `BinaryGlobal` / `BinaryConst` / `ASSIGN_DST`).
    /// Returns `(consumed_ops, ends_block)`.
    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    pub(super) fn lower_binary_op(
        &mut self,
        binop: BinaryOp,
        pc: usize,
        cur_init: u128,
        global_scope: bool,
        is_ref: bool,
        code_slots: &[Option<Op>],
        pinned: &[bool],
        hard_barrier: &[bool],
        has_reference_event: &[bool],
        scope: ScopeId,
    ) -> (usize, bool) {
        let len = code_slots.len();
        let rhs = self.vstack.pop().expect("Binary rhs");
        let lhs = self.vstack.pop().expect("Binary lhs");
        let base_d = self.vstack.len();

        // 1. Compare + JumpIfFalse [+ Pop] fusion.
        if !is_ref
            && is_fusable_compare(binop)
            && pc + 1 < len
            && !pinned[pc + 1]
            && !hard_barrier[pc + 1]
            && let Some(Op::JumpIfFalse(target)) = code_slots[pc + 1].as_ref()
        {
            let target = *target;
            let pop_fallthrough = pc + 2 < len
                && !pinned[pc + 2]
                && !hard_barrier[pc + 2]
                && matches!(code_slots[pc + 2].as_ref(), Some(Op::Pop));
            // Control flow branches here: flush anything below lhs/rhs.
            self.flush_all(scope);
            let dst = self.temp(base_d);
            let pop_flag = if pop_fallthrough {
                FLAG_CMP_POP_FALLTHROUGH
            } else {
                0
            };
            let consumed = if pop_fallthrough { 3 } else { 2 };

            match (lhs, rhs) {
                (VirtualOp::Global { name }, VirtualOp::Const { const_idx })
                    if pop_fallthrough
                        && self.can_short_string_idx
                        && const_idx <= u32::from(u16::MAX) =>
                {
                    self.emit_compare_global_const_jump_false(
                        binop, name, const_idx, dst, target, scope,
                    );
                }
                (VirtualOp::Const { const_idx }, VirtualOp::Global { name })
                    if pop_fallthrough
                        && self.can_short_string_idx
                        && const_idx <= u32::from(u16::MAX)
                        && let Some(commuted) =
                            self.commute_left_const_compare(binop, const_idx) =>
                {
                    self.emit_compare_global_const_jump_false(
                        commuted, name, const_idx, dst, target, scope,
                    );
                }
                (lhs_op, VirtualOp::Const { const_idx }) if const_idx <= u32::from(u16::MAX) => {
                    self.emit_compare_const_jump_false(
                        binop, lhs_op, const_idx, dst, pop_flag, target, false, scope,
                    );
                }
                (VirtualOp::Const { const_idx }, rhs_op)
                    if const_idx <= u32::from(u16::MAX)
                        && let Some(commuted) =
                            self.commute_left_const_compare(binop, const_idx) =>
                {
                    self.emit_compare_const_jump_false(
                        commuted, rhs_op, const_idx, dst, pop_flag, target, true, scope,
                    );
                }
                (lhs_op, rhs_op) => {
                    let (lhs_reg, rhs_reg, reg_flags) = self.resolve_binary_reg_pair(
                        lhs_op,
                        rhs_op,
                        base_d,
                        FLAG_CMP_LHS_LOCAL,
                        FLAG_CMP_RHS_LOCAL,
                        scope,
                    );
                    self.emit(
                        RegInst::full(
                            RegOp::CompareJumpFalse,
                            encode_binary_op(binop) | reg_flags | pop_flag,
                            dst,
                            lhs_reg,
                            rhs_reg,
                            checked_u32(target),
                        ),
                        scope,
                    );
                }
            }

            if !pop_fallthrough {
                self.vstack.push(VirtualOp::Reg { reg: dst });
            }
            return (consumed, true);
        }

        // 2. BinaryGlobal (`Global op (Global | Local | Const)` or `Local op Global`),
        //    optionally fused with `AssignLocal` / `StoreLocal` (`imm = 1`) or
        //    in-place `StoreGlobal*` (`imm = 2..=4`).
        let (lhs, rhs) = match self.try_lower_binary_global(
            binop,
            lhs,
            rhs,
            base_d,
            pc,
            cur_init,
            global_scope,
            is_ref,
            code_slots,
            pinned,
            hard_barrier,
            has_reference_event,
            scope,
        ) {
            Ok(extra) => return (1 + extra, false),
            Err(pair) => pair,
        };

        // 3. Check fused `AssignLocal` / `StoreLocal(stable mutable)` / `Dup; AssignLocal`.
        let dst_target = self.find_dst_target(
            code_slots,
            pc,
            cur_init,
            is_ref,
            pinned,
            hard_barrier,
            has_reference_event,
            false,
        );
        let (dst, assign_flag) =
            self.prepare_dst_target(base_d, dst_target, FLAG_BIN_ASSIGN_DST, scope);

        match (lhs, rhs) {
            (lhs_op, VirtualOp::Const { const_idx }) if const_idx <= u32::from(u16::MAX) => {
                self.emit_binary_const(
                    binop,
                    lhs_op,
                    const_idx,
                    dst,
                    base_d,
                    assign_flag,
                    false,
                    scope,
                );
            }
            (VirtualOp::Const { const_idx }, rhs_op)
                if const_idx <= u32::from(u16::MAX)
                    && let Some(commuted) = self.commute_left_const_binary(binop, const_idx) =>
            {
                self.emit_binary_const(
                    commuted,
                    rhs_op,
                    const_idx,
                    dst,
                    base_d,
                    assign_flag,
                    true,
                    scope,
                );
            }
            (lhs_op, rhs_op) => {
                let (lhs_reg, rhs_reg, reg_flags) = self.resolve_binary_reg_pair(
                    lhs_op,
                    rhs_op,
                    base_d,
                    FLAG_BIN_LHS_LOCAL,
                    FLAG_BIN_RHS_LOCAL,
                    scope,
                );
                self.emit(
                    RegInst::full(
                        RegOp::Binary,
                        encode_binary_op(binop) | reg_flags | assign_flag,
                        dst,
                        lhs_reg,
                        rhs_reg,
                        0,
                    ),
                    scope,
                );
            }
        }

        self.finish_dst_target(dst, dst_target);
        (1 + dst_target.map_or(0, |t| t.extra_ops), false)
    }

    /// Generic single-op fallback lowering. Returns `true` if the op terminates
    /// the current basic block.
    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    pub(super) fn lower_fallback_op(
        &mut self,
        op: Op,
        d: usize,
        allow_replace: bool,
        plan: &BindingPlan,
        scope: ScopeId,
    ) -> bool {
        let effect = stack_effect(&op);
        let is_boundary = matches!(
            op,
            Op::BindingBoundary { .. }
                | Op::EnterTry { .. }
                | Op::ExitTry
                | Op::EndFinally(_)
                | Op::Jump(_)
                | Op::AbruptJump(_)
                | Op::Throw
                | Op::ThrowReferenceError(_)
                | Op::Yield
                | Op::Await
                | Op::YieldDelegate { .. }
                | Op::FreshIterationScope(_)
                | Op::EnterWith
                | Op::ExitWith
                | Op::EnterDisposableScope
                | Op::DisposeScope(_)
                | Op::DisposeAsyncStep(_)
                | Op::FunctionPrologueEnd
        );

        // Direct local writes in generic ops must materialize aliased virtual locals first.
        match &op {
            Op::AppendStringLiteralLocal { slot, .. }
            | Op::StoreGlobalSloppy { slot, .. }
            | Op::StoreLocalOrGlobalSloppy { slot, .. }
            | Op::AsyncIteratorComplete { done_slot: slot }
            | Op::IteratorRest { done_slot: slot } => {
                self.materialize_local_slot(*slot as u16, d - effect.peek, scope);
            }
            Op::IteratorStep {
                iterator_slot,
                next_slot,
                done_slot,
            } => {
                self.materialize_local_slot(*iterator_slot as u16, d, scope);
                self.materialize_local_slot(*next_slot as u16, d, scope);
                self.materialize_local_slot(*done_slot as u16, d, scope);
            }
            Op::StoreIdentWith { slot: Some(s), .. }
            | Op::StoreResolvedIdentWith { slot: Some(s), .. } => {
                self.materialize_local_slot(*s as u16, d - effect.peek, scope);
            }
            _ => {}
        }

        if is_boundary {
            self.flush_all(scope);
        } else {
            let below = d - effect.peek;
            let is_pure_alloc = matches!(
                op,
                Op::NewConstArray(_) | Op::NewObjectLiteral | Op::LoadConst(_)
            );
            if !is_pure_alloc {
                self.prepare_effect_below(below, scope);
            } else {
                self.materialize_globals(below, scope);
            }
            for i in below..d {
                self.materialize_at(i, scope);
            }
        }

        let overwrites = match &op {
            Op::LoadConst(_) | Op::NewConstArray(_) | Op::NewObjectLiteral => Some(self.temp(d)),
            _ => None,
        };

        let mut inst = lower_single_op(
            op,
            d,
            self.num_locals,
            self.num_registers,
            false,
            &mut self.tables,
        );
        if inst.op == RegOp::BindingBoundary
            && (inst.flags & 2) != 0
            && !plan.references.events[inst.imm as usize].starts.is_empty()
        {
            inst.flags |= FLAG_BOUNDARY_HAS_STARTS;
        }
        self.emit_maybe_replace_clear(inst, scope, allow_replace, overwrites);

        let after = d - effect.pops + effect.pushes;
        self.vstack.truncate(d - effect.pops);
        for pos in (d - effect.pops)..after {
            self.vstack.push(VirtualOp::Reg {
                reg: self.temp(pos),
            });
        }

        is_boundary || !effect.falls_through
    }
}
