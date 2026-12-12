//! General basic-block virtual-stack operand resolver and post-lowering verifier.
//!
//! Replaces ad-hoc multi-instruction peephole matchers with a single forward
//! abstract-interpretation pass over the verified stack [`Op`] stream. Within
//! each basic block, pure operand loads (`LoadLocal`, `LoadConst`, `LoadThis`,
//! and fusable `LoadGlobal`) remain virtual on a compile-time operand stack
//! until either a consumer encodes them directly via operand flags/fields or a
//! soundness boundary requires materialization into their canonical temporary
//! register `num_locals + stack_depth`.
//!
//! # Soundness Invariants
//!
//! 1. **Canonical stack positions**: At every reachable `pc`, `vstack.len()`
//!    equals the verified stack depth `depths[pc]`. Entry `i` materializes into
//!    register `num_locals + i`.
//! 2. **Left-to-right materialization**: Whenever multiple virtual entries are
//!    materialized, they are materialized strictly from index `0` upward so
//!    TDZ (`ReferenceError`) and global-lookup exceptions fire in exact ECMA-262
//!    left-to-right evaluation order.
//! 3. **Direct-write aliasing**: Before any instruction writes to local `slot`,
//!    every still-live `VirtualOp::Local { slot }` below its consumed operands
//!    is materialized so expressions like `x + (x = 10)` observe the pre-write
//!    value of `x`.
//! 4. **Stability across effects**: A `VirtualOp::Local { slot }` is `stable`
//!    only when `!global_scope`, `!plan.dynamic_scope_tree` (no `eval`/`with`),
//!    `slot < 128`, `slot` is neither captured/upvalue (`!cell_slots`) nor a
//!    mapped `arguments` alias, `!locals[slot].sloppy_global_fallback`, and the
//!    CFG must-be-initialized dataflow proves `slot` is initialized on every
//!    path reaching `pc`. Before any effectful or throwing instruction, every
//!    non-`stable` local, every non-`stable` `this`, and every deferred global
//!    below the instruction's directly fused operands is materialized.
//! 5. **Control-flow and scope boundaries**: Jump targets, branches, calls that
//!    do not fuse, try/catch/finally, suspensions (`Yield`/`Await`),
//!    `BindingBoundary`, `with`, reference/exposure/prologue pins, and block
//!    ends flush the virtual stack completely.
//! 6. **Destination targeting (Amendment 6)**: Any instruction carrying
//!    `ASSIGN_DST` writes its destination local strictly after every operation
//!    that can throw or execute user code has completed, so a caught
//!    mid-expression exception always leaves the target local with its prior
//!    value. Statically (in `debug_assertions`/`test` builds), `Lowerer`
//!    asserts no pending `VirtualOp::Local { slot: dst }` remains below the
//!    write and `verify::verify_reg_code` asserts flag admissibility, slot
//!    eligibility, temp/local separation, and that every instruction placed in
//!    the op's lowered emission window before the `ASSIGN_DST` write is a pure
//!    temp-register materialization never writing `dst`. Runtime post-effect
//!    write ordering inside each VM handler is enforced by handler structure
//!    and verified differentially.

use std::collections::HashMap;
use std::rc::Rc;

use crate::binding::ScopeId;
use crate::bytecode::binding_plan::{BindingPlan, InitialSlot};
use crate::bytecode::frame_bank::FAST_RECEIVED_INDEX_BITS;
use crate::bytecode::ir::{Local, Op};
use crate::bytecode::reg_code::{
    FLAG_BIN_ASSIGN_DST, FLAG_BIN_LHS_LOCAL, FLAG_BIN_RHS_LOCAL, FLAG_CMP_LHS_LOCAL,
    FLAG_CMP_POP_FALLTHROUGH, FLAG_CMP_RHS_LOCAL, FLAG_SRC_LOCAL, FLAG_UPDATE_POSTFIX,
    FLAG_UPDATE_PRODUCE_VALUE, NO_REG, NamedGetSite, NamedSetSite, RegInst, RegOp,
    encode_binary_op, encode_update_op,
};

use super::ctmp_forward::analyze_ctmp_forwarding;
use super::must_init::compute_must_init;
use super::single_op::{SideTables, lower_single_op};
use super::{is_fusable_compare, stack_effect};

#[derive(Clone, Copy, Debug)]
pub(super) enum CtmpAlias {
    Local(u16),
    This,
}

#[derive(Clone, Copy, Debug)]
pub(super) struct DstTarget {
    pub(super) slot: u16,
    pub(super) extra_ops: usize,
    pub(super) keep_value: bool,
}

#[derive(Clone, Debug)]
pub(super) enum VirtualOp {
    Reg {
        reg: u16,
    },
    Local {
        slot: u16,
        stable: bool,
        fast_local: bool,
        non_sloppy: bool,
    },
    Const {
        const_idx: u32,
    },
    This {
        stable: bool,
    },
    Global {
        name: String,
    },
}

impl VirtualOp {
    pub(super) fn is_pure_or_materialized(&self) -> bool {
        matches!(self, VirtualOp::Reg { .. } | VirtualOp::Const { .. })
    }

    pub(super) fn is_stable_operand(&self) -> bool {
        match self {
            VirtualOp::Reg { .. } | VirtualOp::Const { .. } => true,
            VirtualOp::Local { stable, .. } | VirtualOp::This { stable } => *stable,
            VirtualOp::Global { .. } => false,
        }
    }
}

pub(super) struct Lowerer<'a> {
    pub(super) locals: &'a [Local],
    pub(super) plan: &'a BindingPlan,
    pub(super) num_locals: usize,
    pub(super) num_registers: u16,
    pub(super) can_short_string_idx: bool,
    pub(super) private_unaliased_mask: u128,
    pub(super) this_stable: bool,
    pub(super) insts: Vec<RegInst>,
    pub(super) new_pc_scopes: Vec<ScopeId>,
    pub(super) tables: SideTables,
    pub(super) vstack: Vec<VirtualOp>,
    /// Active same-block `compiler_temporary` copy aliases (`ctmp -> src`).
    /// Cleared at every block reset.
    pub(super) ctmp_aliases: HashMap<usize, CtmpAlias>,
    /// `(inst_idx, reg)` when the very last emitted instruction in the current
    /// basic block was `ClearReg(reg)` and may be overwritten in place by an
    /// immediate unconditional temp write.
    pub(super) last_clear_reg: Option<(usize, u16)>,
}

impl<'a> Lowerer<'a> {
    pub(super) fn ctmp_alias(&self, slot: usize) -> Option<CtmpAlias> {
        self.ctmp_aliases.get(&slot).copied()
    }

    pub(super) fn can_store_as_assign(&self, slot: usize, must_init: u128) -> bool {
        self.is_stable_local(slot, must_init) && self.locals.get(slot).is_some_and(|l| l.mutable)
    }
    pub(super) fn temp(&self, d: usize) -> u16 {
        (self.num_locals + d) as u16
    }

    pub(super) fn can_fast_local(&self, slot: usize) -> bool {
        slot < 128
            && self
                .locals
                .get(slot)
                .is_some_and(|l| !l.is_received_upvalue() && !l.sloppy_global_fallback)
    }

    pub(super) fn can_non_sloppy_local(&self, slot: usize) -> bool {
        slot < 128
            && self
                .locals
                .get(slot)
                .is_some_and(|l| !l.sloppy_global_fallback)
    }

    pub(super) fn can_call_local_callee(&self, slot: usize) -> bool {
        self.can_fast_local(slot)
            || (slot < FAST_RECEIVED_INDEX_BITS
                && self
                    .locals
                    .get(slot)
                    .is_some_and(|l| !l.sloppy_global_fallback))
    }

    pub(super) fn is_private_unaliased(&self, slot: usize) -> bool {
        slot < 128 && (self.private_unaliased_mask & (1_u128 << slot)) != 0
    }

    pub(super) fn is_stable_local(&self, slot: usize, must_init: u128) -> bool {
        slot < 128
            && (self.private_unaliased_mask & (1_u128 << slot)) != 0
            && (must_init & (1_u128 << slot)) != 0
    }

    pub(super) fn emit(&mut self, inst: RegInst, scope: ScopeId) {
        self.last_clear_reg = if inst.op == RegOp::ClearReg {
            Some((self.insts.len(), inst.a))
        } else {
            None
        };
        self.insts.push(inst);
        self.new_pc_scopes.push(scope);
    }

    pub(super) fn emit_maybe_replace_clear(
        &mut self,
        inst: RegInst,
        scope: ScopeId,
        allow_replace: bool,
        overwrites_reg: Option<u16>,
    ) {
        if allow_replace
            && let (Some((idx, clear_reg)), Some(dst_reg)) = (self.last_clear_reg, overwrites_reg)
            && clear_reg == dst_reg
        {
            self.insts[idx] = inst;
            self.new_pc_scopes[idx] = scope;
            self.last_clear_reg = None;
            return;
        }
        self.emit(inst, scope);
    }

    /// Single entry point enforcing left-to-right materialization order: before
    /// any non-stable entry (unstable local, derived `this`, or `Global`) is
    /// materialized or directly evaluated by a consumer, every unstable virtual
    /// entry in `0..below` is materialized first from index `0` upward.
    pub(super) fn prepare_non_stable_below(
        &mut self,
        below: usize,
        is_stable: bool,
        scope: ScopeId,
    ) {
        if !is_stable {
            self.materialize_unstable(below, scope);
        }
    }

    /// Flushes every unstable virtual entry in `0..below` before an effectful
    /// or potentially-throwing consumer runs.
    pub(super) fn prepare_effect_below(&mut self, below: usize, scope: ScopeId) {
        self.prepare_non_stable_below(below, false, scope);
    }

    /// Materializes entry `idx` of `self.vstack` into its canonical register
    /// `temp(idx)` if not already materialized.
    pub(super) fn materialize_at(&mut self, idx: usize, scope: ScopeId) -> u16 {
        let stable = self.vstack[idx].is_stable_operand();
        self.prepare_non_stable_below(idx, stable, scope);
        let reg = self.temp(idx);
        let entry = std::mem::replace(&mut self.vstack[idx], VirtualOp::Reg { reg });
        match entry {
            VirtualOp::Reg { reg: existing } => {
                debug_assert_eq!(existing, reg);
                existing
            }
            VirtualOp::Local { slot, .. } => {
                self.emit(RegInst::op_ab(RegOp::LoadLocal, reg, slot), scope);
                reg
            }
            VirtualOp::Const { const_idx } => {
                self.emit(RegInst::op_a_imm(RegOp::LoadConst, reg, const_idx), scope);
                reg
            }
            VirtualOp::This { .. } => {
                self.emit(RegInst::op_a(RegOp::LoadThis, reg), scope);
                reg
            }
            VirtualOp::Global { name } => {
                let sidx = self.tables.intern_string(name);
                self.emit(RegInst::op_a_imm(RegOp::LoadGlobal, reg, sidx), scope);
                reg
            }
        }
    }

    /// Materializes a popped `VirtualOp` into `reg`, flushing any unstable
    /// entries remaining below it on `self.vstack` first when `op` is
    /// non-stable.
    pub(super) fn materialize_value(&mut self, op: VirtualOp, reg: u16, scope: ScopeId) -> u16 {
        self.prepare_non_stable_below(self.vstack.len(), op.is_stable_operand(), scope);
        match op {
            VirtualOp::Reg { reg: existing } => {
                debug_assert_eq!(existing, reg);
                existing
            }
            VirtualOp::Local { slot, .. } => {
                self.emit(RegInst::op_ab(RegOp::LoadLocal, reg, slot), scope);
                reg
            }
            VirtualOp::Const { const_idx } => {
                self.emit(RegInst::op_a_imm(RegOp::LoadConst, reg, const_idx), scope);
                reg
            }
            VirtualOp::This { .. } => {
                self.emit(RegInst::op_a(RegOp::LoadThis, reg), scope);
                reg
            }
            VirtualOp::Global { name } => {
                let sidx = self.tables.intern_string(name);
                self.emit(RegInst::op_a_imm(RegOp::LoadGlobal, reg, sidx), scope);
                reg
            }
        }
    }

    /// Materializes all virtual stack entries in `0..end` in left-to-right order.
    pub(super) fn materialize_prefix(&mut self, end: usize, scope: ScopeId) {
        let limit = end.min(self.vstack.len());
        for i in 0..limit {
            if !matches!(self.vstack[i], VirtualOp::Reg { .. }) {
                self.materialize_at(i, scope);
            }
        }
    }

    /// Materializes all virtual stack entries in left-to-right order.
    pub(super) fn flush_all(&mut self, scope: ScopeId) {
        let n = self.vstack.len();
        self.materialize_prefix(n, scope);
    }

    /// Materializes any `VirtualOp::Local { slot }` in `0..end` (in left-to-right
    /// order) before a direct write to `slot`.
    pub(super) fn materialize_local_slot(&mut self, slot: u16, end: usize, scope: ScopeId) {
        let limit = end.min(self.vstack.len());
        for i in 0..limit {
            if matches!(self.vstack[i], VirtualOp::Local { slot: s, .. } if s == slot) {
                self.materialize_at(i, scope);
            }
        }
        debug_assert!(
            !self.vstack[..limit]
                .iter()
                .any(|v| matches!(v, VirtualOp::Local { slot: s, .. } if *s == slot)),
            "pending virtual read of local slot {slot} survived materialize_local_slot"
        );
    }

    /// Materializes any non-stable local, non-stable `this`, or `Global` in
    /// `0..end` (in left-to-right order) before an effectful or throwing op.
    /// Private so every consumer goes through [`Self::prepare_non_stable_below`]
    /// or [`Self::prepare_effect_below`].
    fn materialize_unstable(&mut self, end: usize, scope: ScopeId) {
        let limit = end.min(self.vstack.len());
        for i in 0..limit {
            if !self.vstack[i].is_stable_operand() {
                self.materialize_at(i, scope);
            }
        }
        debug_assert!(
            self.vstack[..limit]
                .iter()
                .all(VirtualOp::is_stable_operand),
            "unstable virtual operand survived materialize_unstable"
        );
    }

    /// Materializes any `VirtualOp::Global` in `0..end` before an op that is
    /// not part of a global fusion.
    pub(super) fn materialize_globals(&mut self, end: usize, scope: ScopeId) {
        let limit = end.min(self.vstack.len());
        for i in 0..limit {
            if matches!(self.vstack[i], VirtualOp::Global { .. }) {
                self.materialize_at(i, scope);
            }
        }
    }

    pub(super) fn reset_block_to_depth(&mut self, depth: usize) {
        self.vstack.clear();
        for i in 0..depth {
            self.vstack.push(VirtualOp::Reg { reg: self.temp(i) });
        }
        self.ctmp_aliases.clear();
        self.last_clear_reg = None;
    }

    pub(super) fn intern_named_get(
        &mut self,
        key: Rc<str>,
        name: crate::bytecode::ir::PropertyNameId,
        cache: crate::bytecode::ir::NamedPropertyCache,
    ) -> u32 {
        let idx =
            u32::try_from(self.tables.named_get_sites.len()).expect("named get table overflow");
        self.tables
            .named_get_sites
            .push(NamedGetSite::new(key, name, cache));
        idx
    }

    pub(super) fn intern_named_set(
        &mut self,
        key: Rc<str>,
        name: crate::bytecode::ir::PropertyNameId,
        cache: Option<crate::bytecode::ir::NamedPropertyCache>,
    ) -> u32 {
        let idx =
            u32::try_from(self.tables.named_set_sites.len()).expect("named set table overflow");
        self.tables
            .named_set_sites
            .push(NamedSetSite { key, name, cache });
        idx
    }
}

pub(super) struct LoweredStream {
    pub(super) insts: Vec<RegInst>,
    pub(super) pc_scopes: Vec<ScopeId>,
    pub(super) pc_start: Vec<usize>,
    pub(super) tables: SideTables,
}

#[allow(clippy::too_many_arguments)]
pub(super) fn lower_with_operand_resolution(
    code: Vec<Op>,
    plan: &mut BindingPlan,
    locals: &[Local],
    global_scope: bool,
    depths: &[Option<usize>],
    num_registers: u16,
    elide_prologue_end: bool,
    pinned: &[bool],
    has_reference_event: &[bool],
) -> LoweredStream {
    let len = code.len();
    let num_locals = locals.len();
    let must_init = compute_must_init(&code, plan, locals, depths);

    // Compute which local slots `< 128` are strictly private & unaliased
    // (cannot be observed or mutated by any callee, getter, `valueOf`,
    // `arguments`, `with`, or `eval`). Compiler temporaries are always private
    // and unaliased even in `global_scope` (when `!plan.dynamic_scope_tree`).
    let mut private_unaliased_mask = 0_u128;
    if !plan.dynamic_scope_tree {
        let mut cell_mask = 0_u128;
        for &slot in &plan.cell_slots {
            if slot < 128 {
                cell_mask |= 1_u128 << slot;
            }
        }
        let mut mapped_arg_mask = 0_u128;
        if plan.arguments_slot.is_some() || plan.needs_lexical_arguments {
            for slot in plan.parameters.mapped_slots.iter().flatten() {
                if *slot < 128 {
                    mapped_arg_mask |= 1_u128 << *slot;
                }
            }
        }
        for (slot, local) in locals.iter().enumerate().take(128) {
            let bit = 1_u128 << slot;
            let is_global_private_block_lexical = global_scope
                && !local.hoisted
                && !local.parameter
                && local.name != "this"
                && !plan.slot_may_escape_to_cell(slot, local);
            if local.compiler_temporary
                || is_global_private_block_lexical
                || (!global_scope
                    && !local.is_received_upvalue()
                    && !local.sloppy_global_fallback
                    && (cell_mask & bit) == 0
                    && (mapped_arg_mask & bit) == 0)
            {
                private_unaliased_mask |= bit;
            }
        }
    }

    let this_stable = !global_scope
        && !plan.dynamic_scope_tree
        && !plan.maybe_uninitialized_this
        && locals.iter().enumerate().all(|(slot, local)| {
            local.name != "this"
                || matches!(
                    plan.initial_slots.get(slot),
                    Some(InitialSlot::ReceiverOrUndefined)
                )
        });

    // Exposure sites and prologue_end are hard barriers that must not be
    // deferred. Reference lifetimes/sites/events are already in `pinned` (which
    // flushes preceding virtual operands before them), and actual reference
    // read/store events are guarded by `has_reference_event[pc]`.
    let mut hard_barrier = vec![false; len + 1];
    for site in &plan.exposure.sites {
        hard_barrier[site.pc] = true;
    }
    if let Some(pc) = plan.prologue_end {
        hard_barrier[pc] = true;
    }

    let ctmp_plan = analyze_ctmp_forwarding(
        &code,
        locals,
        depths,
        pinned,
        &hard_barrier,
        has_reference_event,
    );

    let old_scopes = &plan.pc_scopes;
    let default_scope = old_scopes.first().copied().unwrap_or(ScopeId(0));

    // Identity PC map used only during lowering (all jump/try targets are
    // patched from old_pc -> pc_start[old_pc] in a single pass right after).
    let identity_pc: Vec<usize> = (0..=len).collect();

    let mut lowerer = Lowerer {
        locals,
        plan,
        num_locals,
        num_registers,
        can_short_string_idx: len <= (u16::MAX as usize) / 2,
        private_unaliased_mask,
        this_stable,
        insts: Vec::with_capacity(len),
        new_pc_scopes: Vec::with_capacity(len),
        tables: SideTables::default(),
        vstack: Vec::with_capacity(16),
        ctmp_aliases: HashMap::new(),
        last_clear_reg: None,
    };

    let mut pc_start = vec![0_usize; len + 1];
    let mut elided_prologue = false;
    let mut code_slots: Vec<Option<Op>> = code.into_iter().map(Some).collect();

    let mut pc = 0_usize;
    let mut in_block = false;
    while pc < len {
        let scope = old_scopes.get(pc).copied().unwrap_or(default_scope);
        let reachable = depths[pc];

        // Start a fresh block at any pin or after an unreachable / terminator op.
        if pinned[pc] || !in_block || reachable.is_none() {
            if in_block {
                let prev_scope = old_scopes
                    .get(pc.saturating_sub(1))
                    .copied()
                    .unwrap_or(default_scope);
                lowerer.flush_all(prev_scope);
            }
            if let Some(d) = reachable {
                lowerer.reset_block_to_depth(d);
                in_block = true;
            } else {
                lowerer.vstack.clear();
                lowerer.ctmp_aliases.clear();
                lowerer.last_clear_reg = None;
                in_block = false;
            }
        }

        pc_start[pc] = lowerer.insts.len();

        let Some(d) = reachable else {
            let op = code_slots[pc].take().expect("unconsumed unreachable op");
            let keep = matches!(
                op,
                Op::NewFunction { .. }
                    | Op::NewClass { .. }
                    | Op::GetPropNamed { .. }
                    | Op::SetPropNamed { .. }
                    | Op::CallDirectEval { .. }
                    | Op::CallDirectEvalSpread { .. }
                    | Op::FunctionPrologueEnd
                    | Op::BindingBoundary { .. }
                    | Op::NewTemplateObject { .. }
                    | Op::NewRegExp { .. }
            );
            if !keep {
                lowerer.emit(RegInst::new(RegOp::Unreachable), scope);
            } else {
                let effect = stack_effect(&op);
                let safe_d = effect.peek;
                let n_loc = lowerer.num_locals;
                let n_reg = lowerer.num_registers as usize;
                let safe_t = |idx: usize| -> u16 {
                    let r = n_loc + idx;
                    if r < n_reg { r as u16 } else { 0 }
                };
                let inst = lower_single_op(op, safe_d, &safe_t, &identity_pc, &mut lowerer.tables);
                lowerer.emit(inst, scope);
            }
            pc += 1;
            continue;
        };

        debug_assert_eq!(
            lowerer.vstack.len(),
            d,
            "virtual stack depth mismatch at pc {pc}"
        );

        let cur_init = must_init[pc];
        let op_ref = code_slots[pc].as_ref().expect("unconsumed reachable op");

        // Elide provably no-op FunctionPrologueEnd.
        if elide_prologue_end
            && lowerer.plan.prologue_end == Some(pc)
            && matches!(op_ref, Op::FunctionPrologueEnd)
        {
            lowerer.flush_all(scope);
            elided_prologue = true;
            pc += 1;
            continue;
        }

        // Elide FreshIterationScope when BindingPlan proved none of its loop
        // slots can escape to a BindingCell (empty slot list is a runtime no-op).
        if !has_reference_event[pc]
            && matches!(op_ref, Op::FreshIterationScope(slots) if slots.is_empty())
        {
            lowerer.flush_all(scope);
            pc += 1;
            continue;
        }

        // Flush before hard barrier ops (and do not defer them).
        let is_ref = has_reference_event[pc];
        let is_hard = hard_barrier[pc];

        let find_dst_target = |lowerer: &Lowerer<'_>,
                               code_slots: &[Option<Op>],
                               cur_pc: usize,
                               require_fast_local: bool|
         -> Option<DstTarget> {
            if is_ref
                || cur_pc + 1 >= len
                || pinned[cur_pc + 1]
                || hard_barrier[cur_pc + 1]
                || has_reference_event[cur_pc + 1]
            {
                return None;
            }
            match code_slots[cur_pc + 1].as_ref() {
                Some(Op::AssignLocal(dst_slot)) => {
                    let ok = if require_fast_local {
                        lowerer.can_fast_local(*dst_slot)
                    } else {
                        lowerer.can_non_sloppy_local(*dst_slot)
                    };
                    ok.then_some(DstTarget {
                        slot: *dst_slot as u16,
                        extra_ops: 1,
                        keep_value: false,
                    })
                }
                Some(Op::StoreLocal(dst_slot))
                    if lowerer.can_store_as_assign(*dst_slot, cur_init) =>
                {
                    Some(DstTarget {
                        slot: *dst_slot as u16,
                        extra_ops: 1,
                        keep_value: false,
                    })
                }
                Some(Op::Dup)
                    if cur_pc + 2 < len
                        && !pinned[cur_pc + 2]
                        && !hard_barrier[cur_pc + 2]
                        && !has_reference_event[cur_pc + 2] =>
                {
                    if let Some(Op::AssignLocal(dst_slot)) = code_slots[cur_pc + 2].as_ref()
                        && lowerer.can_store_as_assign(*dst_slot, cur_init)
                    {
                        Some(DstTarget {
                            slot: *dst_slot as u16,
                            extra_ops: 2,
                            keep_value: true,
                        })
                    } else {
                        None
                    }
                }
                _ => None,
            }
        };

        match op_ref {
            // --- Same-block forwarded `compiler_temporary` loads ---
            Op::LoadLocal(slot) if !is_ref && !is_hard && lowerer.ctmp_alias(*slot).is_some() => {
                let alias = lowerer.ctmp_alias(*slot).expect("checked ctmp alias");
                match alias {
                    CtmpAlias::Local(src_slot) => {
                        lowerer.vstack.push(VirtualOp::Local {
                            slot: src_slot,
                            stable: true,
                            fast_local: true,
                            non_sloppy: true,
                        });
                    }
                    CtmpAlias::This => {
                        lowerer.vstack.push(VirtualOp::This { stable: true });
                    }
                }
                pc += 1;
            }
            // --- Deferrable pure / operand-load ops ---
            Op::LoadLocal(slot) if !is_ref && !is_hard && lowerer.can_non_sloppy_local(*slot) => {
                let slot = *slot;
                // Keep non-stable locals left-to-right ordered if an earlier
                // unstable op is already pending? No: consecutive LoadLocal /
                // LoadConst / LoadGlobal are allowed so multi-operand ops
                // (`Binary`, `CompareJumpFalse`, `CallLocal`, `CallGlobal`,
                // `GetProp`, `SetProp`) can fuse them; left-to-right order is
                // preserved by both the fused op and left-to-right flush!
                let stable = lowerer.is_stable_local(slot, cur_init);
                let fast_local = lowerer.can_fast_local(slot);
                lowerer.vstack.push(VirtualOp::Local {
                    slot: slot as u16,
                    stable,
                    fast_local,
                    non_sloppy: true,
                });
                pc += 1;
            }
            Op::LoadConst(c_idx) if !is_ref && !is_hard => {
                let const_idx = *c_idx as u32;
                lowerer.vstack.push(VirtualOp::Const { const_idx });
                pc += 1;
            }
            Op::LoadThis if !is_ref && !is_hard => {
                let stable = lowerer.this_stable;
                lowerer.vstack.push(VirtualOp::This { stable });
                pc += 1;
            }
            Op::LoadGlobal(_) if !is_ref && !is_hard => {
                let Some(Op::LoadGlobal(name)) = code_slots[pc].take() else {
                    unreachable!();
                };
                lowerer.vstack.push(VirtualOp::Global { name });
                pc += 1;
            }

            // --- Dup (including GetThisMethodNamed / GetMethodNamed fusion) ---
            Op::Dup => {
                // Check `Dup + GetPropNamed` method lookup fusion.
                if !is_ref
                    && pc + 1 < len
                    && !pinned[pc + 1]
                    && !hard_barrier[pc + 1]
                    && matches!(
                        code_slots[pc + 1].as_ref(),
                        Some(Op::GetPropNamed { cache, .. }) if cache.local_slot().is_none()
                    )
                {
                    let Some(Op::GetPropNamed { key, name, cache }) = code_slots[pc + 1].take()
                    else {
                        unreachable!();
                    };
                    let top = lowerer.vstack.pop().expect("Dup operand");
                    lowerer.prepare_effect_below(lowerer.vstack.len(), scope);
                    let base_d = lowerer.vstack.len();
                    let site_idx = lowerer.intern_named_get(key, name, cache);
                    match top {
                        VirtualOp::This { .. } => {
                            let dst = lowerer.temp(base_d);
                            lowerer.emit(
                                RegInst::op_a_imm(RegOp::GetThisMethodNamed, dst, site_idx),
                                scope,
                            );
                            lowerer.vstack.push(VirtualOp::Reg { reg: dst });
                            lowerer.vstack.push(VirtualOp::Reg { reg: dst + 1 });
                        }
                        VirtualOp::Local {
                            slot,
                            fast_local: true,
                            ..
                        } => {
                            let dst = lowerer.temp(base_d);
                            lowerer.emit(
                                RegInst::full(
                                    RegOp::GetMethodNamed,
                                    0,
                                    dst,
                                    NO_REG,
                                    slot,
                                    site_idx,
                                ),
                                scope,
                            );
                            lowerer.vstack.push(VirtualOp::Reg { reg: dst });
                            lowerer.vstack.push(VirtualOp::Reg { reg: dst + 1 });
                        }
                        other => {
                            let recv_reg = lowerer.temp(base_d);
                            lowerer.materialize_value(other, recv_reg, scope);
                            let callee_reg = lowerer.temp(base_d + 1);
                            lowerer.emit(
                                RegInst::full(
                                    RegOp::GetMethodNamed,
                                    0,
                                    callee_reg,
                                    recv_reg,
                                    NO_REG,
                                    site_idx,
                                ),
                                scope,
                            );
                            lowerer.vstack.push(VirtualOp::Reg { reg: recv_reg });
                            lowerer.vstack.push(VirtualOp::Reg { reg: callee_reg });
                        }
                    }
                    pc_start[pc + 1] = lowerer.insts.len();
                    pc += 2;
                } else if !is_ref
                    && pc + 1 < len
                    && !pinned[pc + 1]
                    && !hard_barrier[pc + 1]
                    && !has_reference_event[pc + 1]
                    && let Some(Op::AssignLocal(dst_slot)) = code_slots[pc + 1].as_ref()
                    && lowerer.can_store_as_assign(*dst_slot, cur_init)
                {
                    // `Dup; AssignLocal(dst_slot)` on a stable mutable local:
                    // assign directly and leave `VirtualOp::Local(dst_slot)` on the stack.
                    let dst_slot = *dst_slot;
                    let val = lowerer.vstack.pop().expect("Dup+AssignLocal value");
                    lowerer.materialize_local_slot(dst_slot as u16, lowerer.vstack.len(), scope);
                    lowerer.prepare_effect_below(lowerer.vstack.len(), scope);
                    match val {
                        VirtualOp::Const { const_idx } => {
                            lowerer.emit(
                                RegInst::full(
                                    RegOp::StoreConstLocal,
                                    1,
                                    dst_slot as u16,
                                    0,
                                    0,
                                    const_idx,
                                ),
                                scope,
                            );
                        }
                        VirtualOp::Local {
                            slot: src_slot,
                            non_sloppy: true,
                            ..
                        } => {
                            lowerer.emit(
                                RegInst::full(
                                    RegOp::AssignLocal,
                                    FLAG_SRC_LOCAL,
                                    dst_slot as u16,
                                    src_slot,
                                    0,
                                    0,
                                ),
                                scope,
                            );
                        }
                        other => {
                            let src_reg = lowerer.temp(lowerer.vstack.len());
                            lowerer.materialize_value(other, src_reg, scope);
                            lowerer.emit(
                                RegInst::op_ab(RegOp::AssignLocal, dst_slot as u16, src_reg),
                                scope,
                            );
                        }
                    }
                    lowerer.vstack.push(VirtualOp::Local {
                        slot: dst_slot as u16,
                        stable: true,
                        fast_local: true,
                        non_sloppy: true,
                    });
                    pc_start[pc + 1] = lowerer.insts.len();
                    pc += 2;
                } else {
                    let top_clone = match lowerer.vstack.last().expect("Dup operand") {
                        VirtualOp::Const { const_idx } => Some(VirtualOp::Const {
                            const_idx: *const_idx,
                        }),
                        VirtualOp::Local {
                            slot,
                            stable: true,
                            fast_local,
                            non_sloppy,
                        } => Some(VirtualOp::Local {
                            slot: *slot,
                            stable: true,
                            fast_local: *fast_local,
                            non_sloppy: *non_sloppy,
                        }),
                        VirtualOp::This { stable: true } => Some(VirtualOp::This { stable: true }),
                        _ => None,
                    };
                    if let Some(cloned) = top_clone {
                        lowerer.vstack.push(cloned);
                    } else {
                        let idx = lowerer.vstack.len() - 1;
                        let src_reg = lowerer.materialize_at(idx, scope);
                        let dst_reg = lowerer.temp(d);
                        lowerer.emit(RegInst::op_ab(RegOp::Dup, dst_reg, src_reg), scope);
                        lowerer.vstack.push(VirtualOp::Reg { reg: dst_reg });
                    }
                    pc += 1;
                }
            }

            // --- Pop ---
            Op::Pop => {
                let top = lowerer.vstack.pop().expect("Pop operand");
                match top {
                    VirtualOp::Const { .. }
                    | VirtualOp::Local { stable: true, .. }
                    | VirtualOp::This { stable: true } => {
                        // Pure unused value; no instruction needed.
                    }
                    VirtualOp::Reg { reg } => {
                        lowerer.emit(RegInst::op_a(RegOp::ClearReg, reg), scope);
                    }
                    other => {
                        // Unstable local / global / derived-this may throw TDZ
                        // or ReferenceError; materialize then clear.
                        let reg = lowerer.temp(lowerer.vstack.len());
                        lowerer.materialize_value(other, reg, scope);
                        lowerer.emit(RegInst::op_a(RegOp::ClearReg, reg), scope);
                    }
                }
                pc += 1;
            }

            // --- StoreLocal / AssignLocal ---
            Op::StoreLocal(slot) => {
                let slot = *slot;
                let val = lowerer.vstack.pop().expect("StoreLocal value");
                lowerer.materialize_local_slot(slot as u16, lowerer.vstack.len(), scope);
                if !is_ref && let Some(last_use) = ctmp_plan.last_use_for_def(pc) {
                    match val {
                        VirtualOp::Local {
                            slot: src_slot,
                            stable: true,
                            fast_local: true,
                            non_sloppy: true,
                        } if !ctmp_plan.is_slot_written_in(src_slot as usize, pc + 1, last_use) => {
                            lowerer
                                .ctmp_aliases
                                .insert(slot, CtmpAlias::Local(src_slot));
                            pc += 1;
                            continue;
                        }
                        VirtualOp::This { stable: true } => {
                            lowerer.ctmp_aliases.insert(slot, CtmpAlias::This);
                            pc += 1;
                            continue;
                        }
                        _ => {}
                    }
                }
                lowerer.prepare_non_stable_below(
                    lowerer.vstack.len(),
                    !is_ref && val.is_stable_operand() && lowerer.is_private_unaliased(slot),
                    scope,
                );
                if !is_ref {
                    match val {
                        VirtualOp::Const { const_idx } if lowerer.can_fast_local(slot) => {
                            lowerer.emit(
                                RegInst::full(
                                    RegOp::StoreConstLocal,
                                    0,
                                    slot as u16,
                                    0,
                                    0,
                                    const_idx,
                                ),
                                scope,
                            );
                            pc += 1;
                            continue;
                        }
                        VirtualOp::Local {
                            slot: src_slot,
                            non_sloppy: true,
                            ..
                        } => {
                            lowerer.emit(
                                RegInst::full(
                                    RegOp::StoreLocal,
                                    FLAG_SRC_LOCAL,
                                    slot as u16,
                                    src_slot,
                                    0,
                                    0,
                                ),
                                scope,
                            );
                            pc += 1;
                            continue;
                        }
                        _ => {}
                    }
                }
                let src_reg = lowerer.temp(lowerer.vstack.len());
                lowerer.materialize_value(val, src_reg, scope);
                lowerer.emit(
                    RegInst::op_ab(RegOp::StoreLocal, slot as u16, src_reg),
                    scope,
                );
                pc += 1;
            }
            Op::AssignLocal(slot) => {
                let slot = *slot;
                let val = lowerer.vstack.pop().expect("AssignLocal value");
                lowerer.materialize_local_slot(slot as u16, lowerer.vstack.len(), scope);
                // If `slot` might be const/TDZ, AssignLocal can throw; materialize
                // unstable stack entries below before throwing.
                lowerer.prepare_effect_below(lowerer.vstack.len(), scope);
                if !is_ref {
                    match val {
                        VirtualOp::Const { const_idx } if lowerer.can_non_sloppy_local(slot) => {
                            lowerer.emit(
                                RegInst::full(
                                    RegOp::StoreConstLocal,
                                    1,
                                    slot as u16,
                                    0,
                                    0,
                                    const_idx,
                                ),
                                scope,
                            );
                            pc += 1;
                            continue;
                        }
                        VirtualOp::Local {
                            slot: src_slot,
                            non_sloppy: true,
                            ..
                        } => {
                            lowerer.emit(
                                RegInst::full(
                                    RegOp::AssignLocal,
                                    FLAG_SRC_LOCAL,
                                    slot as u16,
                                    src_slot,
                                    0,
                                    0,
                                ),
                                scope,
                            );
                            pc += 1;
                            continue;
                        }
                        _ => {}
                    }
                }
                let src_reg = lowerer.temp(lowerer.vstack.len());
                lowerer.materialize_value(val, src_reg, scope);
                lowerer.emit(
                    RegInst::op_ab(RegOp::AssignLocal, slot as u16, src_reg),
                    scope,
                );
                pc += 1;
            }

            // --- ClearLocal ---
            Op::ClearLocal(slot) => {
                let slot = *slot;
                if !is_ref
                    && slot < 128
                    && (lowerer.plan.preinit_non_tdz_mask & (1_u128 << slot)) != 0
                {
                    lowerer.materialize_local_slot(slot as u16, lowerer.vstack.len(), scope);
                    pc += 1;
                    continue;
                }
                lowerer.materialize_local_slot(slot as u16, lowerer.vstack.len(), scope);
                lowerer.prepare_non_stable_below(
                    lowerer.vstack.len(),
                    !is_ref && lowerer.is_private_unaliased(slot),
                    scope,
                );
                lowerer.emit(RegInst::op_a(RegOp::ClearLocal, slot as u16), scope);
                pc += 1;
            }

            // --- ToNumeric (including discarded & value-producing UpdateLocal / UpdateGlobal fusion) ---
            Op::ToNumeric => {
                // Value-producing postfix `x++` / `x--`:
                // `Local(s); ToNumeric; Dup; Update(uop); AssignLocal(s)`.
                if !is_ref
                    && pc + 3 < len
                    && !pinned[pc + 1]
                    && !pinned[pc + 2]
                    && !pinned[pc + 3]
                    && !hard_barrier[pc + 1]
                    && !hard_barrier[pc + 2]
                    && !hard_barrier[pc + 3]
                    && !has_reference_event[pc + 3]
                    && matches!(code_slots[pc + 1].as_ref(), Some(Op::Dup))
                    && let Some(Op::Update(uop)) = code_slots[pc + 2].as_ref()
                    && let (
                        Some(VirtualOp::Local {
                            slot,
                            non_sloppy: true,
                            ..
                        }),
                        Some(Op::AssignLocal(dst_slot)),
                    ) = (lowerer.vstack.last(), code_slots[pc + 3].as_ref())
                    && usize::from(*slot) == *dst_slot
                {
                    let uop = *uop;
                    let slot = *slot;
                    lowerer.vstack.pop();
                    let base_d = lowerer.vstack.len();
                    lowerer.materialize_local_slot(slot, base_d, scope);
                    lowerer.prepare_effect_below(base_d, scope);
                    let dst = lowerer.temp(base_d);
                    lowerer.emit(
                        RegInst::full(
                            RegOp::UpdateLocal,
                            encode_update_op(uop) | FLAG_UPDATE_PRODUCE_VALUE | FLAG_UPDATE_POSTFIX,
                            slot,
                            dst,
                            0,
                            0,
                        ),
                        scope,
                    );
                    lowerer.vstack.push(VirtualOp::Reg { reg: dst });
                    pc_start[pc + 1] = lowerer.insts.len();
                    pc_start[pc + 2] = lowerer.insts.len();
                    pc_start[pc + 3] = lowerer.insts.len();
                    pc += 4;
                    continue;
                }
                // Value-producing prefix `++x` / `--x`:
                // `Local(s); ToNumeric; Update(uop); Dup; AssignLocal(s)`.
                if !is_ref
                    && pc + 3 < len
                    && !pinned[pc + 1]
                    && !pinned[pc + 2]
                    && !pinned[pc + 3]
                    && !hard_barrier[pc + 1]
                    && !hard_barrier[pc + 2]
                    && !hard_barrier[pc + 3]
                    && !has_reference_event[pc + 3]
                    && let Some(Op::Update(uop)) = code_slots[pc + 1].as_ref()
                    && matches!(code_slots[pc + 2].as_ref(), Some(Op::Dup))
                    && let (
                        Some(VirtualOp::Local {
                            slot,
                            non_sloppy: true,
                            ..
                        }),
                        Some(Op::AssignLocal(dst_slot)),
                    ) = (lowerer.vstack.last(), code_slots[pc + 3].as_ref())
                    && usize::from(*slot) == *dst_slot
                {
                    let uop = *uop;
                    let slot = *slot;
                    lowerer.vstack.pop();
                    let base_d = lowerer.vstack.len();
                    lowerer.materialize_local_slot(slot, base_d, scope);
                    lowerer.prepare_effect_below(base_d, scope);
                    let dst = lowerer.temp(base_d);
                    lowerer.emit(
                        RegInst::full(
                            RegOp::UpdateLocal,
                            encode_update_op(uop) | FLAG_UPDATE_PRODUCE_VALUE,
                            slot,
                            dst,
                            0,
                            0,
                        ),
                        scope,
                    );
                    lowerer.vstack.push(VirtualOp::Reg { reg: dst });
                    pc_start[pc + 1] = lowerer.insts.len();
                    pc_start[pc + 2] = lowerer.insts.len();
                    pc_start[pc + 3] = lowerer.insts.len();
                    pc += 4;
                    continue;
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
                    // Check `Local(s); ToNumeric; Update(uop); AssignLocal(s)`.
                    if let (
                        Some(VirtualOp::Local {
                            slot,
                            non_sloppy: true,
                            ..
                        }),
                        Some(Op::AssignLocal(dst_slot)),
                    ) = (lowerer.vstack.last(), code_slots[pc + 2].as_ref())
                        && usize::from(*slot) == *dst_slot
                        && !has_reference_event[pc + 2]
                    {
                        let slot = *slot;
                        lowerer.vstack.pop();
                        lowerer.materialize_local_slot(slot, lowerer.vstack.len(), scope);
                        lowerer.prepare_effect_below(lowerer.vstack.len(), scope);
                        lowerer.emit(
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
                        pc_start[pc + 1] = lowerer.insts.len();
                        pc_start[pc + 2] = lowerer.insts.len();
                        pc += 3;
                        continue;
                    }
                    // Check `Global(name); ToNumeric; Update(uop); StoreGlobal*(name)`.
                    if let Some(VirtualOp::Global { name: load_name }) = lowerer.vstack.last() {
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
                            let Some(VirtualOp::Global { name }) = lowerer.vstack.pop() else {
                                unreachable!();
                            };
                            if kind != 0 {
                                lowerer.materialize_local_slot(slot, lowerer.vstack.len(), scope);
                            }
                            lowerer.prepare_effect_below(lowerer.vstack.len(), scope);
                            let sidx = lowerer.tables.intern_string(name);
                            lowerer.emit(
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
                            pc_start[pc + 1] = lowerer.insts.len();
                            pc_start[pc + 2] = lowerer.insts.len();
                            pc += 3;
                            continue;
                        }
                    }
                }
                let val = lowerer.vstack.pop().expect("ToNumeric operand");
                lowerer.prepare_effect_below(lowerer.vstack.len(), scope);
                let reg = lowerer.temp(lowerer.vstack.len());
                lowerer.materialize_value(val, reg, scope);
                lowerer.emit(RegInst::op_ab(RegOp::ToNumeric, reg, reg), scope);
                lowerer.vstack.push(VirtualOp::Reg { reg });
                pc += 1;
            }

            // --- Unary / RequireObjectCoercible / ToPropertyKeyForAccess (in `operand_ops.rs`) ---
            Op::Unary(uop) => {
                let uop = *uop;
                let dst_target = find_dst_target(&lowerer, &code_slots, pc, true);
                lowerer.lower_unary(uop, dst_target, scope);
                let extra = dst_target.map_or(0, |t| t.extra_ops);
                for off in 1..=extra {
                    pc_start[pc + off] = lowerer.insts.len();
                }
                pc += 1 + extra;
            }
            Op::RequireObjectCoercible => {
                lowerer.lower_require_object_coercible(scope);
                pc += 1;
            }
            Op::ToPropertyKeyForAccess => {
                let dst_target = find_dst_target(&lowerer, &code_slots, pc, true);
                lowerer.lower_to_property_key_for_access(dst_target, scope);
                let extra = dst_target.map_or(0, |t| t.extra_ops);
                for off in 1..=extra {
                    pc_start[pc + off] = lowerer.insts.len();
                }
                pc += 1 + extra;
            }

            // --- Binary (including CompareJumpFalse / CompareConstJumpFalse /
            //     CompareGlobalConstJumpFalse / BinaryConst / BinaryGlobal / ASSIGN_DST) ---
            Op::Binary(binop) => {
                let binop = *binop;
                let rhs = lowerer.vstack.pop().expect("Binary rhs");
                let lhs = lowerer.vstack.pop().expect("Binary lhs");
                let base_d = lowerer.vstack.len();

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
                    lowerer.flush_all(scope);
                    let dst = lowerer.temp(base_d);
                    let pop_flag = if pop_fallthrough {
                        FLAG_CMP_POP_FALLTHROUGH
                    } else {
                        0
                    };
                    let mut consumed = 2_usize;
                    if pop_fallthrough {
                        consumed = 3;
                    }

                    match (lhs, rhs) {
                        (VirtualOp::Global { name }, VirtualOp::Const { const_idx })
                            if pop_fallthrough
                                && lowerer.can_short_string_idx
                                && const_idx <= u32::from(u16::MAX) =>
                        {
                            let str_idx = u16::try_from(lowerer.tables.intern_string(name))
                                .expect("global str u16");
                            lowerer.emit(
                                RegInst::full(
                                    RegOp::CompareGlobalConstJumpFalse,
                                    encode_binary_op(binop),
                                    dst,
                                    str_idx,
                                    const_idx as u16,
                                    u32::try_from(target).expect("jump target u32"),
                                ),
                                scope,
                            );
                        }
                        (lhs_op, VirtualOp::Const { const_idx })
                            if const_idx <= u32::from(u16::MAX) =>
                        {
                            let (lhs_reg, lhs_flag) = match lhs_op {
                                VirtualOp::Local {
                                    slot,
                                    non_sloppy: true,
                                    ..
                                } => (slot, FLAG_CMP_LHS_LOCAL),
                                other => {
                                    let r = lowerer.materialize_value(other, dst, scope);
                                    (r, 0)
                                }
                            };
                            lowerer.emit(
                                RegInst::full(
                                    RegOp::CompareConstJumpFalse,
                                    encode_binary_op(binop) | lhs_flag | pop_flag,
                                    dst,
                                    lhs_reg,
                                    const_idx as u16,
                                    u32::try_from(target).expect("jump target u32"),
                                ),
                                scope,
                            );
                        }
                        (lhs_op, rhs_op) => {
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
                                } if !rhs_impure_mat || lhs_op.is_stable_operand() => {
                                    (slot, FLAG_CMP_LHS_LOCAL)
                                }
                                other => {
                                    let r = lowerer.materialize_value(other, dst, scope);
                                    (r, 0)
                                }
                            };
                            let (rhs_reg, rhs_flag) = match rhs_op {
                                VirtualOp::Local {
                                    slot,
                                    non_sloppy: true,
                                    ..
                                } => (slot, FLAG_CMP_RHS_LOCAL),
                                other => {
                                    let r = lowerer.materialize_value(
                                        other,
                                        lowerer.temp(base_d + 1),
                                        scope,
                                    );
                                    (r, 0)
                                }
                            };
                            lowerer.emit(
                                RegInst::full(
                                    RegOp::CompareJumpFalse,
                                    encode_binary_op(binop) | lhs_flag | rhs_flag | pop_flag,
                                    dst,
                                    lhs_reg,
                                    rhs_reg,
                                    u32::try_from(target).expect("jump target u32"),
                                ),
                                scope,
                            );
                        }
                    }

                    if !pop_fallthrough {
                        lowerer.vstack.push(VirtualOp::Reg { reg: dst });
                    }
                    for off in 1..consumed {
                        pc_start[pc + off] = lowerer.insts.len();
                    }
                    in_block = false;
                    pc += consumed;
                    continue;
                }

                // 2. BinaryGlobal (`Global op (Global | Local | Const)` or `Local op Global`),
                //    optionally fused with `AssignLocal` / `StoreLocal(stable mutable)` via `imm = 1`.
                if lowerer.can_short_string_idx {
                    let global_form = match (&lhs, &rhs) {
                        (VirtualOp::Global { .. }, VirtualOp::Global { .. }) => Some(0_u8),
                        (
                            VirtualOp::Global { .. },
                            VirtualOp::Local {
                                non_sloppy: true, ..
                            },
                        ) => Some(1_u8),
                        (VirtualOp::Global { .. }, VirtualOp::Const { const_idx })
                            if *const_idx <= u32::from(u16::MAX) =>
                        {
                            Some(2_u8)
                        }
                        (
                            VirtualOp::Local {
                                non_sloppy: true, ..
                            },
                            VirtualOp::Global { .. },
                        ) => Some(3_u8),
                        _ => None,
                    };
                    if let Some(rhs_kind) = global_form {
                        let dst_target = find_dst_target(&lowerer, &code_slots, pc, false);
                        if let Some(target) = dst_target {
                            lowerer.materialize_local_slot(target.slot, base_d, scope);
                        }
                        lowerer.prepare_effect_below(base_d, scope);
                        let (b_val, c_val) = match rhs_kind {
                            0 => {
                                let VirtualOp::Global { name: lhs_name } = lhs else {
                                    unreachable!();
                                };
                                let VirtualOp::Global { name: rhs_name } = rhs else {
                                    unreachable!();
                                };
                                let lhs_str = u16::try_from(lowerer.tables.intern_string(lhs_name))
                                    .expect("global lhs str u16");
                                let rhs_str = u16::try_from(lowerer.tables.intern_string(rhs_name))
                                    .expect("global rhs str u16");
                                (lhs_str, rhs_str)
                            }
                            1 => {
                                let VirtualOp::Global { name: lhs_name } = lhs else {
                                    unreachable!();
                                };
                                let VirtualOp::Local { slot, .. } = rhs else {
                                    unreachable!();
                                };
                                let lhs_str = u16::try_from(lowerer.tables.intern_string(lhs_name))
                                    .expect("global lhs str u16");
                                (lhs_str, slot)
                            }
                            2 => {
                                let VirtualOp::Global { name: lhs_name } = lhs else {
                                    unreachable!();
                                };
                                let VirtualOp::Const { const_idx } = rhs else {
                                    unreachable!();
                                };
                                let lhs_str = u16::try_from(lowerer.tables.intern_string(lhs_name))
                                    .expect("global lhs str u16");
                                (lhs_str, const_idx as u16)
                            }
                            _ => {
                                let VirtualOp::Local { slot, .. } = lhs else {
                                    unreachable!();
                                };
                                let VirtualOp::Global { name: rhs_name } = rhs else {
                                    unreachable!();
                                };
                                let rhs_str = u16::try_from(lowerer.tables.intern_string(rhs_name))
                                    .expect("global rhs str u16");
                                (slot, rhs_str)
                            }
                        };
                        let dst = dst_target.map_or_else(|| lowerer.temp(base_d), |t| t.slot);
                        lowerer.emit(
                            RegInst::full(
                                RegOp::BinaryGlobal,
                                encode_binary_op(binop) | (rhs_kind << 5),
                                dst,
                                b_val,
                                c_val,
                                u32::from(dst_target.is_some()),
                            ),
                            scope,
                        );
                        lowerer.finish_dst_target(dst, dst_target);
                        let extra = dst_target.map_or(0, |t| t.extra_ops);
                        for off in 1..=extra {
                            pc_start[pc + off] = lowerer.insts.len();
                        }
                        pc += 1 + extra;
                        continue;
                    }
                }

                // 3. Check fused `AssignLocal` / `StoreLocal(stable mutable)` / `Dup; AssignLocal`.
                let dst_target = find_dst_target(&lowerer, &code_slots, pc, false);

                if let Some(target) = dst_target {
                    lowerer.materialize_local_slot(target.slot, base_d, scope);
                }
                lowerer.prepare_effect_below(base_d, scope);

                let dst = dst_target.map_or_else(|| lowerer.temp(base_d), |t| t.slot);
                let assign_flag = if dst_target.is_some() {
                    FLAG_BIN_ASSIGN_DST
                } else {
                    0
                };

                match (lhs, rhs) {
                    (lhs_op, VirtualOp::Const { const_idx })
                        if const_idx <= u32::from(u16::MAX) =>
                    {
                        let (lhs_reg, lhs_flag) = match lhs_op {
                            VirtualOp::Local {
                                slot,
                                non_sloppy: true,
                                ..
                            } => (slot, FLAG_BIN_LHS_LOCAL),
                            other => {
                                let r =
                                    lowerer.materialize_value(other, lowerer.temp(base_d), scope);
                                (r, 0)
                            }
                        };
                        lowerer.emit(
                            RegInst::full(
                                RegOp::BinaryConst,
                                encode_binary_op(binop) | lhs_flag | assign_flag,
                                dst,
                                lhs_reg,
                                const_idx as u16,
                                0,
                            ),
                            scope,
                        );
                    }
                    (lhs_op, rhs_op) => {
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
                            } if !rhs_impure_mat || lhs_op.is_stable_operand() => {
                                (slot, FLAG_BIN_LHS_LOCAL)
                            }
                            other => {
                                let r =
                                    lowerer.materialize_value(other, lowerer.temp(base_d), scope);
                                (r, 0)
                            }
                        };
                        let (rhs_reg, rhs_flag) = match rhs_op {
                            VirtualOp::Local {
                                slot,
                                non_sloppy: true,
                                ..
                            } => (slot, FLAG_BIN_RHS_LOCAL),
                            other => {
                                let r = lowerer.materialize_value(
                                    other,
                                    lowerer.temp(base_d + 1),
                                    scope,
                                );
                                (r, 0)
                            }
                        };
                        lowerer.emit(
                            RegInst::full(
                                RegOp::Binary,
                                encode_binary_op(binop) | lhs_flag | rhs_flag | assign_flag,
                                dst,
                                lhs_reg,
                                rhs_reg,
                                0,
                            ),
                            scope,
                        );
                    }
                }

                lowerer.finish_dst_target(dst, dst_target);
                let extra = dst_target.map_or(0, |t| t.extra_ops);
                for off in 1..=extra {
                    pc_start[pc + off] = lowerer.insts.len();
                }
                pc += 1 + extra;
            }

            // --- Property and call ops (implemented in `operand_ops.rs`) ---
            Op::GetPropNamed { .. } => {
                let dst_target = find_dst_target(&lowerer, &code_slots, pc, true);
                let Some(Op::GetPropNamed { key, name, cache }) = code_slots[pc].take() else {
                    unreachable!();
                };
                lowerer.lower_get_prop_named(key, name, cache, dst_target, scope);
                let extra = dst_target.map_or(0, |t| t.extra_ops);
                for off in 1..=extra {
                    pc_start[pc + off] = lowerer.insts.len();
                }
                pc += 1 + extra;
            }
            Op::GetPropIndex(encoded) => {
                let dst_target = find_dst_target(&lowerer, &code_slots, pc, true);
                lowerer.lower_get_prop_index(*encoded, dst_target, scope);
                let extra = dst_target.map_or(0, |t| t.extra_ops);
                for off in 1..=extra {
                    pc_start[pc + off] = lowerer.insts.len();
                }
                pc += 1 + extra;
            }
            Op::GetProp => {
                let dst_target = find_dst_target(&lowerer, &code_slots, pc, true);
                lowerer.lower_get_prop(dst_target, scope);
                let extra = dst_target.map_or(0, |t| t.extra_ops);
                for off in 1..=extra {
                    pc_start[pc + off] = lowerer.insts.len();
                }
                pc += 1 + extra;
            }
            Op::SetProp { is_strict } => {
                let discard = !is_ref
                    && pc + 1 < len
                    && !pinned[pc + 1]
                    && !hard_barrier[pc + 1]
                    && matches!(code_slots[pc + 1].as_ref(), Some(Op::Pop));
                lowerer.lower_set_prop(*is_strict, discard, scope);
                if discard {
                    pc_start[pc + 1] = lowerer.insts.len();
                    pc += 2;
                } else {
                    pc += 1;
                }
            }
            Op::SetPropNamed { .. } => {
                let Some(Op::SetPropNamed {
                    key,
                    name,
                    cache,
                    is_strict,
                }) = code_slots[pc].take()
                else {
                    unreachable!();
                };
                let discard = !is_ref
                    && pc + 1 < len
                    && !pinned[pc + 1]
                    && !hard_barrier[pc + 1]
                    && matches!(code_slots[pc + 1].as_ref(), Some(Op::Pop));
                lowerer.lower_set_prop_named(key, name, cache, is_strict, discard, scope);
                if discard {
                    pc_start[pc + 1] = lowerer.insts.len();
                    pc += 2;
                } else {
                    pc += 1;
                }
            }
            Op::SetPropIndex { index, is_strict } => {
                let discard = !is_ref
                    && pc + 1 < len
                    && !pinned[pc + 1]
                    && !hard_barrier[pc + 1]
                    && matches!(code_slots[pc + 1].as_ref(), Some(Op::Pop));
                lowerer.lower_set_prop_index(*index, *is_strict, discard, scope);
                if discard {
                    pc_start[pc + 1] = lowerer.insts.len();
                    pc += 2;
                } else {
                    pc += 1;
                }
            }
            Op::Call(argc) => {
                let discard = !is_ref
                    && pc + 1 < len
                    && !pinned[pc + 1]
                    && !hard_barrier[pc + 1]
                    && matches!(code_slots[pc + 1].as_ref(), Some(Op::Pop));
                lowerer.lower_call(*argc, d, discard, scope);
                if discard {
                    pc_start[pc + 1] = lowerer.insts.len();
                    pc += 2;
                } else {
                    pc += 1;
                }
            }
            Op::CallResolved(argc) => {
                let argc = *argc;
                let discard = !is_ref
                    && pc + 1 < len
                    && !pinned[pc + 1]
                    && !hard_barrier[pc + 1]
                    && matches!(code_slots[pc + 1].as_ref(), Some(Op::Pop));
                lowerer.lower_call_like(RegOp::CallResolved, argc, d - argc - 2, d, discard, scope);
                if discard {
                    pc_start[pc + 1] = lowerer.insts.len();
                    pc += 2;
                } else {
                    pc += 1;
                }
            }
            Op::New(argc) => {
                let argc = *argc;
                let discard = !is_ref
                    && pc + 1 < len
                    && !pinned[pc + 1]
                    && !hard_barrier[pc + 1]
                    && matches!(code_slots[pc + 1].as_ref(), Some(Op::Pop));
                lowerer.lower_call_like(RegOp::New, argc, d - argc - 1, d, discard, scope);
                if discard {
                    pc_start[pc + 1] = lowerer.insts.len();
                    pc += 2;
                } else {
                    pc += 1;
                }
            }

            // --- Conditional branches (`JumpIfFalse`, `JumpIfTrue`, `JumpIfNotNullish`) ---
            Op::JumpIfFalse(target) | Op::JumpIfTrue(target) | Op::JumpIfNotNullish(target) => {
                let target = *target;
                let reg_op = match op_ref {
                    Op::JumpIfFalse(_) => RegOp::JumpIfFalse,
                    Op::JumpIfTrue(_) => RegOp::JumpIfTrue,
                    Op::JumpIfNotNullish(_) => RegOp::JumpIfNotNullish,
                    _ => unreachable!(),
                };
                let pop_both = !is_ref
                    && pc + 1 < len
                    && !pinned[pc + 1]
                    && !hard_barrier[pc + 1]
                    && matches!(code_slots[pc + 1].as_ref(), Some(Op::Pop))
                    && matches!(
                        code_slots.get(target).and_then(Option::as_ref),
                        Some(Op::Pop)
                    );
                if pop_both
                    && let Some(VirtualOp::Local {
                        slot,
                        non_sloppy: true,
                        ..
                    }) = lowerer.vstack.last().cloned()
                {
                    lowerer.vstack.pop();
                    lowerer.flush_all(scope);
                    lowerer.emit(
                        RegInst::full(
                            reg_op,
                            FLAG_SRC_LOCAL,
                            slot,
                            0,
                            0,
                            u32::try_from(target).expect("jump target u32"),
                        ),
                        scope,
                    );
                    pc_start[pc + 1] = lowerer.insts.len();
                    in_block = false;
                    pc += 2;
                } else {
                    lowerer.flush_all(scope);
                    let cond_reg = lowerer.temp(d - 1);
                    lowerer.emit(
                        RegInst::op_a_imm(
                            reg_op,
                            cond_reg,
                            u32::try_from(target).expect("jump target u32"),
                        ),
                        scope,
                    );
                    in_block = false;
                    pc += 1;
                }
            }

            // --- Return (`FLAG_SRC_LOCAL`) ---
            Op::Return => {
                let val = lowerer.vstack.pop().expect("Return value");
                lowerer.flush_all(scope);
                match val {
                    VirtualOp::Local {
                        slot,
                        fast_local: true,
                        ..
                    } => {
                        lowerer.emit(
                            RegInst::full(RegOp::Return, FLAG_SRC_LOCAL, slot, 0, 0, 0),
                            scope,
                        );
                    }
                    other => {
                        let reg = lowerer.temp(lowerer.vstack.len());
                        lowerer.materialize_value(other, reg, scope);
                        lowerer.emit(RegInst::op_a(RegOp::Return, reg), scope);
                    }
                }
                in_block = false;
                pc += 1;
            }

            // --- Fallback: generic single-op lowering ---
            _ => {
                let op = code_slots[pc].take().expect("unconsumed generic op");
                let effect = stack_effect(&op);
                let is_boundary = matches!(
                    op,
                    Op::BindingBoundary { .. }
                        | Op::EnterTry { .. }
                        | Op::ExitTry
                        | Op::BeginFinally(_)
                        | Op::EndFinally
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
                        | Op::DisposeScope
                        | Op::DisposeAsyncStep
                        | Op::FunctionPrologueEnd
                );

                // Direct local writes in generic ops must materialize aliased virtual locals first.
                match &op {
                    Op::AppendStringLiteralLocal { slot, .. }
                    | Op::StoreGlobalSloppy { slot, .. }
                    | Op::StoreLocalOrGlobalSloppy { slot, .. }
                    | Op::AsyncIteratorComplete { done_slot: slot }
                    | Op::IteratorRest { done_slot: slot } => {
                        lowerer.materialize_local_slot(*slot as u16, d - effect.peek, scope);
                    }
                    Op::IteratorStep {
                        iterator_slot,
                        next_slot,
                        done_slot,
                    } => {
                        lowerer.materialize_local_slot(*iterator_slot as u16, d, scope);
                        lowerer.materialize_local_slot(*next_slot as u16, d, scope);
                        lowerer.materialize_local_slot(*done_slot as u16, d, scope);
                    }
                    Op::StoreIdentWith { slot: Some(s), .. }
                    | Op::StoreResolvedIdentWith { slot: Some(s), .. } => {
                        lowerer.materialize_local_slot(*s as u16, d - effect.peek, scope);
                    }
                    _ => {}
                }

                if is_boundary {
                    lowerer.flush_all(scope);
                } else {
                    let below = d - effect.peek;
                    let is_pure_alloc = matches!(
                        op,
                        Op::NewConstArray(_) | Op::NewObjectLiteral | Op::LoadConst(_)
                    );
                    if !is_pure_alloc {
                        lowerer.prepare_effect_below(below, scope);
                    } else {
                        lowerer.materialize_globals(below, scope);
                    }
                    for i in below..d {
                        lowerer.materialize_at(i, scope);
                    }
                }

                let overwrites = match &op {
                    Op::LoadConst(_) | Op::NewConstArray(_) | Op::NewObjectLiteral => {
                        Some(lowerer.temp(d))
                    }
                    _ => None,
                };
                let allow_replace = !pinned[pc] && !hard_barrier[pc] && !is_ref;

                let n_loc = lowerer.num_locals;
                let t = |idx: usize| -> u16 { (n_loc + idx) as u16 };
                let mut inst = lower_single_op(op, d, &t, &identity_pc, &mut lowerer.tables);
                if inst.op == RegOp::BindingBoundary
                    && (inst.flags & 2) != 0
                    && !plan.references.events[inst.imm as usize].starts.is_empty()
                {
                    inst.flags |= crate::bytecode::reg_code::FLAG_BOUNDARY_HAS_STARTS;
                }
                lowerer.emit_maybe_replace_clear(inst, scope, allow_replace, overwrites);

                let after = d - effect.pops + effect.pushes;
                lowerer.vstack.truncate(d - effect.pops);
                for pos in (d - effect.pops)..after {
                    lowerer.vstack.push(VirtualOp::Reg {
                        reg: lowerer.temp(pos),
                    });
                }

                if is_boundary || !effect.falls_through {
                    in_block = false;
                }
                pc += 1;
            }
        }
    }

    if in_block {
        let last_scope = old_scopes
            .get(len.saturating_sub(1))
            .copied()
            .unwrap_or(default_scope);
        lowerer.flush_all(last_scope);
    }
    pc_start[len] = lowerer.insts.len();

    let Lowerer {
        mut insts,
        new_pc_scopes,
        mut tables,
        ..
    } = lowerer;

    if elided_prologue {
        plan.prologue_end = None;
    }

    // Patch every jump and exception-handler target from old_pc to pc_start[old_pc].
    for inst in &mut insts {
        match inst.op {
            RegOp::Jump
            | RegOp::JumpIfFalse
            | RegOp::JumpIfTrue
            | RegOp::JumpIfNotNullish
            | RegOp::AbruptJump
            | RegOp::BeginFinally
            | RegOp::CompareJumpFalse
            | RegOp::CompareConstJumpFalse
            | RegOp::CompareGlobalConstJumpFalse => {
                let mapped = pc_start[inst.imm as usize];
                inst.imm = u32::try_from(mapped).expect("patched jump target u32");
            }
            _ => {}
        }
    }
    for handler in &mut tables.try_handlers {
        handler.catch = handler.catch.map(|t| pc_start[t]);
        handler.finally = handler.finally.map(|t| pc_start[t]);
        handler.end = pc_start[handler.end];
    }

    LoweredStream {
        insts,
        pc_scopes: new_pc_scopes,
        pc_start,
        tables,
    }
}
