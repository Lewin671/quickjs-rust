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

use std::rc::Rc;

use crate::binding::ScopeId;
use crate::bytecode::binding_plan::{BindingPlan, InitialSlot};
use crate::bytecode::frame_bank::FAST_RECEIVED_INDEX_BITS;
use crate::bytecode::ir::{Local, Op};
use crate::bytecode::reg_code::{
    FLAG_SRC_LOCAL, GuardedMathBinaryOp, NamedGetSite, NamedSetSite, RegInst, RegOp, TryHandlerDef,
};
use crate::bytecode::try_regions::{Exit, RegionPlan};

use super::ctmp_forward::analyze_ctmp_forwarding;
use super::exits::ExitLowerer;
use super::must_init::compute_must_init;
use super::single_op::{SideTables, checked_u32, lower_single_op};
use super::stack_effect;
use super::static_locals::op_meta::{IMM_JUMP_TARGET, reg_op_meta};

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
    pub(super) constants: &'a [crate::Value],
    pub(super) plan: &'a BindingPlan,
    pub(super) num_locals: usize,
    pub(super) num_registers: u16,
    pub(super) can_short_string_idx: bool,
    pub(super) private_unaliased_mask: u128,
    pub(super) hoisted_readonly_mask: u128,
    pub(super) this_stable: bool,
    pub(super) insts: Vec<RegInst>,
    pub(super) new_pc_scopes: Vec<ScopeId>,
    pub(super) tables: SideTables,
    pub(super) vstack: Vec<VirtualOp>,
    /// Active same-block `compiler_temporary` copy aliases (`ctmp -> src`).
    /// Cleared at every block reset.
    pub(super) ctmp_aliases: Vec<(usize, CtmpAlias)>,
    /// `(inst_idx, reg)` when the very last emitted instruction in the current
    /// basic block was `ClearReg(reg)` and may be overwritten in place by an
    /// immediate unconditional temp write.
    pub(super) last_clear_reg: Option<(usize, u16)>,
    pub(super) pending_math_binary: Vec<(usize, GuardedMathBinaryOp)>,
}

impl<'a> Lowerer<'a> {
    pub(super) fn ctmp_alias(&self, slot: usize) -> Option<CtmpAlias> {
        self.ctmp_aliases
            .iter()
            .find(|&&(entry_slot, _)| entry_slot == slot)
            .map(|&(_, alias)| alias)
    }

    pub(super) fn insert_ctmp_alias(&mut self, slot: usize, alias: CtmpAlias) {
        if let Some(entry) = self
            .ctmp_aliases
            .iter_mut()
            .find(|(entry_slot, _)| *entry_slot == slot)
        {
            entry.1 = alias;
        } else {
            self.ctmp_aliases.push((slot, alias));
        }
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

    pub(super) fn is_stable_local_read(&self, slot: usize, must_init: u128) -> bool {
        slot < 128
            && ((self.private_unaliased_mask | self.hoisted_readonly_mask) & (1_u128 << slot)) != 0
            && (must_init & (1_u128 << slot)) != 0
    }

    #[inline(never)]
    pub(super) fn emit(&mut self, inst: RegInst, scope: ScopeId) {
        self.last_clear_reg = if inst.op == RegOp::ClearReg {
            Some((self.insts.len(), inst.a))
        } else {
            None
        };
        self.insts.push(inst);
        self.new_pc_scopes.push(scope);
    }

    #[inline(never)]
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

    #[inline(never)]
    fn emit_materialize_virtual(&mut self, entry: VirtualOp, reg: u16, scope: ScopeId) -> u16 {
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

    /// Materializes entry `idx` of `self.vstack` into its canonical register
    /// `temp(idx)` if not already materialized.
    #[inline(never)]
    pub(super) fn materialize_at(&mut self, idx: usize, scope: ScopeId) -> u16 {
        let stable = self.vstack[idx].is_stable_operand();
        self.prepare_non_stable_below(idx, stable, scope);
        let reg = self.temp(idx);
        let entry = std::mem::replace(&mut self.vstack[idx], VirtualOp::Reg { reg });
        self.emit_materialize_virtual(entry, reg, scope)
    }

    /// Materializes a popped `VirtualOp` into `reg`, flushing any unstable
    /// entries remaining below it on `self.vstack` first when `op` is
    /// non-stable.
    #[inline(never)]
    pub(super) fn materialize_value(&mut self, op: VirtualOp, reg: u16, scope: ScopeId) -> u16 {
        self.prepare_non_stable_below(self.vstack.len(), op.is_stable_operand(), scope);
        self.emit_materialize_virtual(op, reg, scope)
    }

    /// Materializes all virtual stack entries in `0..end` in left-to-right order.
    #[inline(never)]
    pub(super) fn materialize_prefix(&mut self, end: usize, scope: ScopeId) {
        let limit = end.min(self.vstack.len());
        for i in 0..limit {
            if !matches!(self.vstack[i], VirtualOp::Reg { .. }) {
                self.materialize_at(i, scope);
            }
        }
    }

    /// Materializes all virtual stack entries in left-to-right order.
    #[inline(never)]
    pub(super) fn flush_all(&mut self, scope: ScopeId) {
        let n = self.vstack.len();
        self.materialize_prefix(n, scope);
    }

    /// Materializes any `VirtualOp::Local { slot }` in `0..end` (in left-to-right
    /// order) before a direct write to `slot`.
    #[inline(never)]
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
    #[inline(never)]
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
    #[inline(never)]
    pub(super) fn materialize_globals(&mut self, end: usize, scope: ScopeId) {
        let limit = end.min(self.vstack.len());
        for i in 0..limit {
            if matches!(self.vstack[i], VirtualOp::Global { .. }) {
                self.materialize_at(i, scope);
            }
        }
    }

    #[inline(never)]
    pub(super) fn reset_block_to_depth(&mut self, depth: usize) {
        self.vstack.clear();
        for i in 0..depth {
            self.vstack.push(VirtualOp::Reg { reg: self.temp(i) });
        }
        self.ctmp_aliases.clear();
        self.last_clear_reg = None;
        self.pending_math_binary.clear();
    }

    #[inline(never)]
    pub(super) fn intern_named_get(
        &mut self,
        key: Rc<str>,
        name: crate::bytecode::ir::PropertyNameId,
        cache: crate::bytecode::ir::NamedPropertyCache,
    ) -> u32 {
        let idx = checked_u32(self.tables.named_get_sites.len());
        self.tables
            .named_get_sites
            .push(NamedGetSite::new(key, name, cache));
        idx
    }

    #[inline(never)]
    pub(super) fn intern_named_set(
        &mut self,
        key: Rc<str>,
        name: crate::bytecode::ir::PropertyNameId,
        cache: Option<crate::bytecode::ir::NamedPropertyCache>,
    ) -> u32 {
        let idx = checked_u32(self.tables.named_set_sites.len());
        self.tables
            .named_set_sites
            .push(NamedSetSite { key, name, cache });
        idx
    }

    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    pub(super) fn emit_local_write(
        &mut self,
        reg_op: RegOp,
        const_assign_flag: u8,
        slot: u16,
        val: VirtualOp,
        allow_const: bool,
        allow_local_src: bool,
        scope: ScopeId,
    ) {
        match val {
            VirtualOp::Const { const_idx } if allow_const => {
                self.emit(
                    RegInst::full(
                        RegOp::StoreConstLocal,
                        const_assign_flag,
                        slot,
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
            } if allow_local_src => {
                self.emit(
                    RegInst::full(reg_op, FLAG_SRC_LOCAL, slot, src_slot, 0, 0),
                    scope,
                );
            }
            other => {
                let src_reg = self.temp(self.vstack.len());
                self.materialize_value(other, src_reg, scope);
                self.emit(RegInst::op_ab(reg_op, slot, src_reg), scope);
            }
        }
    }

    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    pub(super) fn find_dst_target(
        &self,
        code_slots: &[Option<Op>],
        cur_pc: usize,
        cur_init: u128,
        is_ref: bool,
        pinned: &[bool],
        hard_barrier: &[bool],
        has_reference_event: &[bool],
        require_fast_local: bool,
    ) -> Option<DstTarget> {
        let len = code_slots.len();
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
                    self.can_fast_local(*dst_slot)
                } else {
                    self.can_non_sloppy_local(*dst_slot)
                };
                ok.then_some(DstTarget {
                    slot: *dst_slot as u16,
                    extra_ops: 1,
                    keep_value: false,
                })
            }
            Some(Op::StoreLocal(dst_slot)) if self.can_store_as_assign(*dst_slot, cur_init) => {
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
                    && self.can_store_as_assign(*dst_slot, cur_init)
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
    }
}

pub(super) struct LoweredStream {
    pub(super) insts: Vec<RegInst>,
    pub(super) pc_scopes: Vec<ScopeId>,
    pub(super) pc_start: Vec<usize>,
    pub(super) tables: SideTables,
}

#[inline]
fn can_fuse_pop(
    pc: usize,
    is_ref: bool,
    code_slots: &[Option<Op>],
    pinned: &[bool],
    hard_barrier: &[bool],
) -> bool {
    !is_ref
        && pc + 1 < code_slots.len()
        && !pinned[pc + 1]
        && !hard_barrier[pc + 1]
        && matches!(code_slots[pc + 1].as_ref(), Some(Op::Pop))
}

#[inline]
fn fill_fused_pc_start(pc_start: &mut [usize], pc: usize, extra: usize, inst_len: usize) {
    for off in 1..=extra {
        pc_start[pc + off] = inst_len;
    }
}

#[inline(never)]
fn compute_private_unaliased_mask(
    locals: &[Local],
    plan: &BindingPlan,
    global_scope: bool,
) -> u128 {
    let mut private_unaliased_mask = 0_u128;
    if plan.dynamic_scope_tree {
        return 0;
    }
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
                && !plan.slot_may_escape_to_cell(slot, local)
                && (mapped_arg_mask & bit) == 0)
        {
            private_unaliased_mask |= bit;
        }
    }
    private_unaliased_mask
}

#[allow(clippy::too_many_arguments)]
pub(super) fn lower_with_operand_resolution(
    code: Vec<Op>,
    plan: &mut BindingPlan,
    locals: &[Local],
    constants: &[crate::Value],
    global_scope: bool,
    depths: &[Option<usize>],
    num_registers: u16,
    elide_prologue_end: bool,
    pinned: &[bool],
    has_reference_event: &[bool],
    regions: &RegionPlan,
) -> LoweredStream {
    let len = code.len();
    let num_locals = locals.len();
    let must_init = compute_must_init(&code, plan, locals, depths);
    let private_unaliased_mask = compute_private_unaliased_mask(locals, plan, global_scope);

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

    let hoisted_readonly_mask = super::upvalue_call_fuse::compute_hoisted_readonly_locals_mask(
        &code,
        plan,
        locals,
        global_scope,
    );
    let mut lowerer = Lowerer {
        locals,
        constants,
        plan,
        num_locals,
        num_registers,
        can_short_string_idx: len <= (u16::MAX as usize) / 2,
        private_unaliased_mask,
        hoisted_readonly_mask,
        this_stable,
        insts: Vec::with_capacity(len),
        new_pc_scopes: Vec::with_capacity(len),
        tables: SideTables::default(),
        vstack: Vec::with_capacity(16),
        ctmp_aliases: Vec::new(),
        last_clear_reg: None,
        pending_math_binary: Vec::new(),
    };

    let mut exits = ExitLowerer::new(regions);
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

        // Positional handler state: the markers execute nothing. Each handler
        // is recorded in emission order with unmapped op indices; spans map
        // them once `pc_start` is final.
        if regions.positional
            && matches!(
                code_slots[pc].as_ref(),
                Some(Op::EnterTry { .. } | Op::ExitTry)
            )
        {
            if reachable.is_some() {
                lowerer.flush_all(scope);
            }
            if let Some(Op::EnterTry {
                catch,
                finally,
                end,
            }) = code_slots[pc].take()
            {
                let base = lowerer.num_locals + reachable.unwrap_or(0);
                lowerer.tables.try_handlers.push(TryHandlerDef {
                    catch,
                    finally,
                    end,
                    start: pc + 1,
                    base_reg: u16::try_from(base).unwrap_or(0),
                });
            }
            in_block = false;
            pc += 1;
            continue;
        }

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
            let inst = if !keep {
                RegInst::new(RegOp::Unreachable)
            } else {
                let safe_d = stack_effect(&op).peek;
                lower_single_op(
                    op,
                    safe_d,
                    lowerer.num_locals,
                    lowerer.num_registers,
                    true,
                    &mut lowerer.tables,
                )
            };
            lowerer.emit(inst, scope);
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

        let is_ref = has_reference_event[pc];
        let is_hard = hard_barrier[pc];

        lowerer.prune_pending_math_binary(op_ref, d);
        match op_ref {
            // --- Same-block forwarded `compiler_temporary` loads ---
            Op::LoadLocal(slot) if !is_ref && !is_hard && lowerer.ctmp_alias(*slot).is_some() => {
                match lowerer.ctmp_alias(*slot).expect("checked ctmp alias") {
                    CtmpAlias::Local(src_slot) => lowerer.vstack.push(VirtualOp::Local {
                        slot: src_slot,
                        stable: true,
                        fast_local: true,
                        non_sloppy: true,
                    }),
                    CtmpAlias::This => lowerer.vstack.push(VirtualOp::This { stable: true }),
                }
                pc += 1;
            }
            // --- Deferrable pure / operand-load ops ---
            Op::LoadLocal(slot) if !is_ref && !is_hard && lowerer.can_non_sloppy_local(*slot) => {
                let slot = *slot;
                lowerer.vstack.push(VirtualOp::Local {
                    slot: slot as u16,
                    stable: lowerer.is_stable_local_read(slot, cur_init),
                    fast_local: lowerer.can_fast_local(slot),
                    non_sloppy: true,
                });
                pc += 1;
            }
            Op::LoadConst(c_idx) if !is_ref && !is_hard => {
                lowerer.vstack.push(VirtualOp::Const {
                    const_idx: *c_idx as u32,
                });
                pc += 1;
            }
            Op::LoadThis if !is_ref && !is_hard => {
                lowerer.vstack.push(VirtualOp::This {
                    stable: lowerer.this_stable,
                });
                pc += 1;
            }
            Op::LoadGlobal(_) if !is_ref && !is_hard => {
                let Some(Op::LoadGlobal(name)) = code_slots[pc].take() else {
                    unreachable!();
                };
                lowerer.vstack.push(VirtualOp::Global { name });
                pc += 1;
            }

            // --- Dup (including GetThisMethodNamed / GetMethodNamed / Dup+AssignLocal fusion) ---
            Op::Dup => {
                if !is_ref
                    && let Some(step) = super::math_fuse::try_lower_dup_get_prop_named(
                        &mut lowerer,
                        pc,
                        cur_init,
                        &mut code_slots,
                        pinned,
                        &hard_barrier,
                        has_reference_event,
                        &mut pc_start,
                        scope,
                    )
                {
                    pc += step;
                } else if !is_ref
                    && pc + 1 < len
                    && !pinned[pc + 1]
                    && !hard_barrier[pc + 1]
                    && !has_reference_event[pc + 1]
                    && let Some(Op::AssignLocal(dst_slot)) = code_slots[pc + 1].as_ref()
                    && lowerer.can_store_as_assign(*dst_slot, cur_init)
                {
                    let dst_slot = *dst_slot as u16;
                    let val = lowerer.vstack.pop().expect("Dup+AssignLocal value");
                    lowerer.materialize_local_slot(dst_slot, lowerer.vstack.len(), scope);
                    lowerer.prepare_effect_below(lowerer.vstack.len(), scope);
                    lowerer.emit_local_write(
                        RegOp::AssignLocal,
                        1,
                        dst_slot,
                        val,
                        true,
                        true,
                        scope,
                    );
                    lowerer.vstack.push(VirtualOp::Local {
                        slot: dst_slot,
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
                        let src_reg = lowerer.materialize_at(lowerer.vstack.len() - 1, scope);
                        let dst_reg = lowerer.temp(d);
                        lowerer.emit(RegInst::op_ab(RegOp::Dup, dst_reg, src_reg), scope);
                        lowerer.vstack.push(VirtualOp::Reg { reg: dst_reg });
                    }
                    pc += 1;
                }
            }

            // --- Pop ---
            Op::Pop => {
                match lowerer.vstack.pop().expect("Pop operand") {
                    VirtualOp::Const { .. }
                    | VirtualOp::Local { stable: true, .. }
                    | VirtualOp::This { stable: true } => {}
                    VirtualOp::Reg { reg } => {
                        lowerer.emit(RegInst::op_a(RegOp::ClearReg, reg), scope);
                    }
                    other => {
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
                            lowerer.insert_ctmp_alias(slot, CtmpAlias::Local(src_slot));
                            pc += 1;
                            continue;
                        }
                        VirtualOp::This { stable: true } => {
                            lowerer.insert_ctmp_alias(slot, CtmpAlias::This);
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
                lowerer.emit_local_write(
                    RegOp::StoreLocal,
                    0,
                    slot as u16,
                    val,
                    !is_ref && lowerer.can_fast_local(slot),
                    !is_ref,
                    scope,
                );
                pc += 1;
            }
            Op::AssignLocal(slot) => {
                let slot = *slot;
                let val = lowerer.vstack.pop().expect("AssignLocal value");
                lowerer.materialize_local_slot(slot as u16, lowerer.vstack.len(), scope);
                lowerer.prepare_effect_below(lowerer.vstack.len(), scope);
                lowerer.emit_local_write(
                    RegOp::AssignLocal,
                    1,
                    slot as u16,
                    val,
                    !is_ref && lowerer.can_non_sloppy_local(slot),
                    !is_ref,
                    scope,
                );
                pc += 1;
            }

            // --- ClearLocal ---
            Op::ClearLocal(slot) => {
                let slot = *slot;
                lowerer.materialize_local_slot(slot as u16, lowerer.vstack.len(), scope);
                if is_ref
                    || slot >= 128
                    || (lowerer.plan.preinit_non_tdz_mask & (1_u128 << slot)) == 0
                {
                    lowerer.prepare_non_stable_below(
                        lowerer.vstack.len(),
                        !is_ref && lowerer.is_private_unaliased(slot),
                        scope,
                    );
                    lowerer.emit(RegInst::op_a(RegOp::ClearLocal, slot as u16), scope);
                }
                pc += 1;
            }

            // --- ToNumeric / Binary (implemented in `operand_binary.rs`) ---
            Op::ToNumeric => {
                let consumed = lowerer.lower_to_numeric(
                    pc,
                    global_scope,
                    is_ref,
                    &code_slots,
                    pinned,
                    &hard_barrier,
                    has_reference_event,
                    scope,
                );
                fill_fused_pc_start(&mut pc_start, pc, consumed - 1, lowerer.insts.len());
                pc += consumed;
            }
            Op::Binary(binop) => {
                let (consumed, ends_block) = lowerer.lower_binary_op(
                    *binop,
                    pc,
                    cur_init,
                    global_scope,
                    is_ref,
                    &code_slots,
                    pinned,
                    &hard_barrier,
                    has_reference_event,
                    scope,
                );
                fill_fused_pc_start(&mut pc_start, pc, consumed - 1, lowerer.insts.len());
                if ends_block {
                    in_block = false;
                }
                pc += consumed;
            }

            // --- Unary / property / call ops (implemented in `operand_ops.rs`) ---
            Op::RequireObjectCoercible => {
                lowerer.lower_require_object_coercible(scope);
                pc += 1;
            }
            Op::Unary(_)
            | Op::ToPropertyKeyForAccess
            | Op::GetPropNamed { .. }
            | Op::GetPropIndex(_)
            | Op::GetProp => {
                let dst_target = lowerer.find_dst_target(
                    &code_slots,
                    pc,
                    cur_init,
                    is_ref,
                    pinned,
                    &hard_barrier,
                    has_reference_event,
                    true,
                );
                match op_ref {
                    Op::Unary(uop) => lowerer.lower_unary(*uop, dst_target, scope),
                    Op::ToPropertyKeyForAccess => {
                        lowerer.lower_to_property_key_for_access(dst_target, scope);
                    }
                    Op::GetPropNamed { .. } => {
                        let Some(Op::GetPropNamed { key, name, cache }) = code_slots[pc].take()
                        else {
                            unreachable!();
                        };
                        lowerer.lower_get_prop_named(key, name, cache, dst_target, scope);
                    }
                    Op::GetPropIndex(encoded) => {
                        lowerer.lower_get_prop_index(*encoded, dst_target, scope);
                    }
                    Op::GetProp => lowerer.lower_get_prop(dst_target, scope),
                    _ => unreachable!(),
                }
                let extra = dst_target.map_or(0, |t| t.extra_ops);
                fill_fused_pc_start(&mut pc_start, pc, extra, lowerer.insts.len());
                pc += 1 + extra;
            }
            Op::SetProp { .. }
            | Op::SetPropNamed { .. }
            | Op::SetPropIndex { .. }
            | Op::Call(_)
            | Op::CallResolved(_)
            | Op::New(_) => {
                let discard = can_fuse_pop(pc, is_ref, &code_slots, pinned, &hard_barrier);
                match op_ref {
                    Op::SetProp { is_strict } => {
                        lowerer.lower_set_prop(*is_strict, discard, scope);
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
                        lowerer.lower_set_prop_named(key, name, cache, is_strict, discard, scope);
                    }
                    Op::SetPropIndex { index, is_strict } => {
                        lowerer.lower_set_prop_index(*index, *is_strict, discard, scope);
                    }
                    Op::Call(argc) => lowerer.lower_call(*argc, d, discard, scope),
                    Op::CallResolved(argc) => {
                        let argc = *argc;
                        lowerer.lower_call_resolved(argc, d - argc - 2, d, discard, scope);
                    }
                    Op::New(argc) => {
                        let argc = *argc;
                        lowerer.lower_call_like(RegOp::New, argc, d - argc - 1, d, discard, scope);
                    }
                    _ => unreachable!(),
                }
                let extra = usize::from(discard);
                fill_fused_pc_start(&mut pc_start, pc, extra, lowerer.insts.len());
                pc += 1 + extra;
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
                let pop_both = can_fuse_pop(pc, is_ref, &code_slots, pinned, &hard_barrier)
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
                        RegInst::full(reg_op, FLAG_SRC_LOCAL, slot, 0, 0, checked_u32(target)),
                        scope,
                    );
                    pc_start[pc + 1] = lowerer.insts.len();
                    in_block = false;
                    pc += 2;
                } else {
                    lowerer.flush_all(scope);
                    lowerer.emit(
                        RegInst::op_a_imm(reg_op, lowerer.temp(d - 1), checked_u32(target)),
                        scope,
                    );
                    in_block = false;
                    pc += 1;
                }
            }

            // --- Return (`FLAG_SRC_LOCAL`), positional exits and finalizer ends ---
            Op::Return => {
                let val = lowerer.vstack.pop().expect("Return value");
                lowerer.flush_all(scope);
                let exit = regions.exit_at(pc).unwrap_or(Exit::Direct);
                match val {
                    VirtualOp::Local {
                        slot,
                        fast_local: true,
                        ..
                    } => exits.emit_return(&mut lowerer, exit, slot, true, scope),
                    other => {
                        let reg = lowerer.temp(lowerer.vstack.len());
                        lowerer.materialize_value(other, reg, scope);
                        exits.emit_return(&mut lowerer, exit, reg, false, scope);
                    }
                }
                in_block = false;
                pc += 1;
            }
            Op::AbruptJump(target) if regions.positional => {
                lowerer.flush_all(scope);
                exits.emit_jump(
                    &mut lowerer,
                    regions.exit_at(pc).expect("abrupt jump exit registered"),
                    *target,
                    scope,
                );
                in_block = false;
                pc += 1;
            }
            Op::EndFinally(completion) if regions.positional => {
                lowerer.flush_all(scope);
                let scratch = lowerer.temp(d);
                exits.emit_end_finally(&mut lowerer, *completion, pc, scratch, scope);
                in_block = false;
                pc += 1;
            }

            // --- Fallback: generic single-op lowering ---
            _ => {
                let op = code_slots[pc].take().expect("unconsumed generic op");
                let allow_replace = !pinned[pc] && !hard_barrier[pc] && !is_ref;
                if lowerer.lower_fallback_op(op, d, allow_replace, plan, scope) {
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
        if reg_op_meta(inst.op).imm == IMM_JUMP_TARGET || inst.op == RegOp::AbruptJump {
            inst.imm = checked_u32(pc_start[inst.imm as usize]);
        }
    }
    exits.patch_local_labels(&mut insts);
    for handler in &mut tables.try_handlers {
        handler.catch = handler.catch.map(|t| pc_start[t]);
        if let Some(finally) = &mut handler.finally {
            finally.target = pc_start[finally.target];
        }
        handler.end = pc_start[handler.end];
        handler.start = pc_start[handler.start.min(len)];
    }

    LoweredStream {
        insts,
        pc_scopes: new_pc_scopes,
        pc_start,
        tables,
    }
}
