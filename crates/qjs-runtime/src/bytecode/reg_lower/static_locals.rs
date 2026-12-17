//! Final-instruction static local-authority proof, stamping, and load-time
//! verification (`FLAG_*_STATIC`).
//!
//! Proves when a local slot's frame register is guaranteed to be its sole
//! runtime authority and already initialized (`local_init_mask` bit set) at a
//! specific post-peephole `RegInst`, so `run_frame_dispatch::<false>` can skip
//! per-instruction `active_ref` reloads and `fast_local_flags` / bitmask tests.
//!
//! # Soundness Contract
//!
//! A `FLAG_*_STATIC` bit on final instruction `pc` asserts that **at that
//! instruction**, the referenced local slot `s < 128` is already initialized
//! (`local_init_mask`) and its frame register is its sole runtime authority
//! (`authoritative_slots`), with mutability (`local.mutable`) and empty
//! reference hooks checked for writes/updates.
//!
//! ## Why authority cannot leave a register mid-segment (the real invariant)
//!
//! Runtime authority can leave a frame's register mid-frame **only** through
//! two funnels:
//!
//! 1. **Cell promotion — `Vm::ensure_upvalue_for_parent_slot`
//!    (`bytecode/vm_capture.rs`)**: clears `slot` from
//!    `active.authoritative_slots`, calls `recompute_fast_local_masks()`,
//!    installs a `binding_scope` if none is set, and sets
//!    `active.slow_flags |= SLOW_AUTHORITY | SLOW_SCOPES`.
//!    Every release-build caller is reached strictly from a
//!    **segment-terminating** opcode (never from an inline fast arm inside
//!    `run_frame_dispatch::<false>`):
//!    - `vm_capture.rs::captured_upvalues_for_function_with_override`
//!      (`CaptureRoute::ParentLocal` and `CaptureRoute::ParentUpvalue`), called by:
//!      - `RegOp::NewFunction` (`vm/rare_ops.rs`; inline `try_fast_new_function`
//!        declines whenever `!tpl.bytecode.binding_plan.received.is_empty()`),
//!      - `RegOp::BeginClass` (`vm_class_region.rs::build_class_state`,
//!        class constructor),
//!      - `RegOp::DefineClassElement` (`vm_class.rs` methods, field
//!        initializers, and static blocks; `vm_private.rs` private methods,
//!        private accessors, and private field initializers).
//!    - `vm_class_region.rs::enter_class` (`name_slot`), called by
//!      `RegOp::NewClass` (`vm/rare_ops.rs`).
//!    - `vm_scopes.rs::prepare_scope_cursor_at`, reached via
//!      `prepare_scope_cursor` / `prepare_scope_cursor_at` from:
//!      - `RegOp::CallDirectEval` / `CallDirectEvalSpread` (`vm_call.rs`),
//!      - `RegOp::LoadIdentWith` / `StoreIdentWith` / `TypeofIdentWith` /
//!        `DeleteIdentWith` / `DeleteIdent` (`vm_scopes.rs::resolve_scope_binding`,
//!        `vm_bindings.rs::delete_ident`),
//!      - `RegOp::ResolveIdentWith` / `RegOp::BindingBoundary`
//!        (`vm_scopes.rs::select_binding_reference`),
//!      - `RegOp::NewFunction` / `BeginClass` / `DefineClassElement`
//!        (`vm_scopes.rs::closure_scope_cursor`).
//!    - Debug-only caller: `vm_binding_debug.rs::force_binding_exposure`
//!      (active only under `QJS_FORCE_EVAL_EXPOSURE=1`, which forces `SLOW = true`).
//! 2. **Dynamic-scope installation / binding-scope transitions —
//!    `Vm::update_binding_scope` (`bytecode/vm_scopes.rs`, setting
//!    `SLOW_SCOPES` and `SLOW_AUTHORITY`), `RegOp::EnterWith` (`vm_with.rs`),
//!    and `set_direct_eval_with_stack` (`vm/frame_access.rs`)**:
//!    - `update_binding_scope` is called only from `vm_references.rs::run_binding_boundary`
//!      (reached only from segment-terminating `RegOp::BindingBoundary`, and
//!      only when `binding_scope` is already `Some`, i.e., already in `SLOW = true`).
//!    - `EnterWith` is segment-terminating (and functions containing `with` or
//!      a dynamic scope tree are also excluded at compile time).
//!    - Frames with `DIRECT_EVAL_WITH_STACK` route to `SLOW = true` on entry.
//!
//! Because every release-build caller exits `run_frame_dispatch::<false>`
//! first, the segment-boundary check in `Vm::dispatch::<false>` (`vm.rs`, right
//! after the miss handler) inspects `slow_flags != 0` and
//! `has_binding_scope() || authoritative_slots != authority_at_entry` and
//! returns `FrameExit::RefreshBindings` (and if a miss pushes a callee via
//! `FrameExit::PushedFrame`, the top-of-loop `must_slow` check in `Vm::dispatch`
//! switches to `SLOW = true` before re-entering the caller). Thus `<false>`
//! always exits to `<true>` (where `!SLOW` folds to `false`) **before the next
//! statically flagged instruction can execute**.
//!
//! In debug builds, `ActiveFrameCache::authority_changed_in_segment` latches
//! any promotion or dynamic-scope installation, clears at segment boundaries,
//! and is asserted clear at every statically flagged local path so a future
//! in-segment promotion fails loudly. Note that
//! [`preserve_repeating_pair_branch_diversity`](super::branch_diversity::preserve_repeating_pair_branch_diversity)
//! withholds `FLAG_*_STATIC` on alternating occurrences inside the hottest
//! repeated op-pair sequences, thinning this debug tripwire on those
//! occurrences so its runtime coverage is not complete across all eligible
//! instructions.
//!
//! ## Role of `StaticLocalProof::compute` and `plan.cell_slots`
//!
//! 1. **Function/script-level exclusion**: `(is_function_body || global_scope) &&
//!    !is_direct_eval_source && !contains_direct_eval && !contains_with &&
//!    !plan.dynamic_scope_tree`. In `global_scope`, only non-hoisted,
//!    non-parameter, non-realm-lexical block `let`/`const` slots (and compiler
//!    temporaries) are eligible; global `var` and realm lexical slots remain
//!    excluded.
//! 2. **Per-slot exclusion**: excludes sloppy-global fallback, received
//!    upvalues, `"this"` (derived constructor cell), realm lexical slots,
//!    `arguments_slot` / `arguments_body_copy`, mapped parameter slots when
//!    `arguments_slot.is_some()`, and `plan.cell_slots`.
//!    **Important**: `plan.cell_slots` comes from `upvalue_resolver::resolve_upvalues`,
//!    which is a **frame-entry** plan covering only `Op::NewFunction` captures
//!    (see `upvalue_resolver.rs`, "Resolution scope") — it is **not** the
//!    complete capture set (class methods, field initializers, static blocks,
//!    and private members attach lazily on `Op::NewClass` / `BeginClass` /
//!    `DefineClassElement`). Excluding `plan.cell_slots` here is purely an
//!    **optimization** that avoids pointless stamps on slots already boxed at
//!    frame entry, **not** the soundness argument.
//! 3. **Final-instruction must-init dataflow**: forward intersection dataflow
//!    over the final post-peephole, post-`select_specialized_ops` `RegInst`
//!    slice proves `s` is initialized along every reachable path to `pc` (with
//!    only declaration `StoreLocal` / non-assign `StoreConstLocal` setting bits,
//!    `ClearLocal` / `FreshIterationScope` / `BindingBoundary` / `EnterTry` /
//!    `EndFinally` / `AbruptJump` conservatively clearing bits).
//! 4. **Runtime `SLOW` barrier**: `Vm::run_current_activation` and
//!    `Vm::dispatch` route `has_binding_scope || REFERENCE_HOOKS ||
//!    DIRECT_EVAL_WITH_STACK || binding_debug.forcing()` to `SLOW = true`
//!    (in release builds `binding_debug.forcing()` folds to `false`, leaving
//!    `has_binding_scope || REFERENCE_HOOKS || DIRECT_EVAL_WITH_STACK`).
//!
//! [`verify_static_local_flags`] re-runs the same eligibility and must-init
//! dataflow check inside `VerifiedInsts::verify_with_static_proof` in both
//! debug and release builds (catching post-stamping mutations, corrupted or
//! hand-crafted bytecode, and flag-bit conflicts; it shares the stamping logic
//! and therefore does not independently prove the stamping judgement itself).

use crate::bytecode::binding_plan::BindingPlan;
use crate::bytecode::ir::{CatchScope, Local};
use crate::bytecode::reg_code::{
    BIN_STATIC_IMM, FLAG_BIN_ASSIGN_DST, FLAG_BIN_CONST_STATIC, FLAG_BIN_LHS_LOCAL,
    FLAG_BIN_RHS_LOCAL, FLAG_CMP_CONST_STATIC, FLAG_CMP_LHS_LOCAL, FLAG_CMP_RHS_LOCAL,
    FLAG_DST_ASSIGN_LOCAL, FLAG_GET_ASSIGN_DST, FLAG_GET_KEY_LOCAL, FLAG_GET_NAMED_STATIC,
    FLAG_GET_OBJ_LOCAL, FLAG_GET_PROP_STATIC, FLAG_LOCAL_OP_STATIC, FLAG_SET_KEY_LOCAL,
    FLAG_SET_NAMED_OBJ_LOCAL, FLAG_SET_NAMED_STATIC, FLAG_SET_NAMED_VAL_LOCAL, FLAG_SET_OBJ_LOCAL,
    FLAG_SET_PROP_STATIC, FLAG_SET_VAL_LOCAL, FLAG_SPEC_BIN_STATIC, FLAG_SPEC_CMP_STATIC,
    FLAG_SRC_LOCAL, FLAG_SRC_STATIC, FLAG_STORE_CONST_ASSIGN, FLAG_UNARY_SRC_LOCAL,
    FLAG_UNARY_STATIC, FLAG_UPDATE_STATIC, NO_REG, RegInst, RegOp, TryHandlerDef,
};
use crate::bytecode::vm::unchecked::VerifyError;

/// Static eligibility masks derived from a function's `Local` table and
/// `BindingPlan` before final-instruction dataflow.
#[derive(Clone, Copy, Debug, Default)]
pub(in crate::bytecode) struct StaticLocalProof {
    pub(in crate::bytecode) allow_static_locals: bool,
    pub(in crate::bytecode) read_eligible: u128,
    pub(in crate::bytecode) assign_eligible: u128,
    pub(in crate::bytecode) update_eligible: u128,
    pub(in crate::bytecode) entry_init: u128,
}

impl StaticLocalProof {
    pub(in crate::bytecode) fn compute(
        locals: &[Local],
        plan: &BindingPlan,
        is_function_body: bool,
        global_scope: bool,
        is_direct_eval_source: bool,
        contains_direct_eval: bool,
        contains_with: bool,
    ) -> Self {
        let allow_static_locals = (is_function_body || global_scope)
            && !is_direct_eval_source
            && !contains_direct_eval
            && !contains_with
            && !plan.dynamic_scope_tree;
        if !allow_static_locals {
            return Self::default();
        }
        let mut excluded = 0_u128;
        for &slot in &plan.cell_slots {
            if slot < 128 {
                excluded |= 1_u128 << slot;
            }
        }
        for (slot, local) in locals.iter().enumerate().take(128) {
            if !local.compiler_temporary && local.name.starts_with("\0class_") {
                excluded |= 1_u128 << slot;
            }
        }
        if let Some(slot) = plan.arguments_slot {
            if slot < 128 {
                excluded |= 1_u128 << slot;
            }
            for mapped in plan.parameters.mapped_slots.iter().flatten().copied() {
                if mapped < 128 {
                    excluded |= 1_u128 << mapped;
                }
            }
        }
        if let Some((_, target)) = plan.arguments_body_copy
            && target < 128
        {
            excluded |= 1_u128 << target;
        }
        let no_ref_hooks = !plan.references.dynamic && plan.references.sites.is_empty();
        let mut read_eligible = 0_u128;
        let mut assign_eligible = 0_u128;
        let mut entry_init = 0_u128;
        for (slot, local) in locals.iter().enumerate().take(128) {
            let bit = 1_u128 << slot;
            let is_entry_init = if global_scope {
                local.compiler_temporary || (plan.preinit_non_tdz_mask & bit) != 0
            } else {
                local.hoisted || local.parameter || (plan.preinit_non_tdz_mask & bit) != 0
            };
            if is_entry_init {
                entry_init |= bit;
            }
            let realm_lexical = plan.realm_lexical_slots.get(slot).copied().unwrap_or(false);
            if (excluded & bit) != 0
                || local.sloppy_global_fallback
                || local.is_received_upvalue()
                || local.name == "this"
                || realm_lexical
                || (global_scope && !local.compiler_temporary && (local.hoisted || local.parameter))
            {
                continue;
            }
            read_eligible |= bit;
            if local.mutable {
                assign_eligible |= bit;
            }
        }
        Self {
            allow_static_locals: true,
            read_eligible,
            assign_eligible,
            update_eligible: if no_ref_hooks { assign_eligible } else { 0 },
            entry_init,
        }
    }
}

#[inline]
fn slot_bit(slot: u16) -> u128 {
    if slot < 128 { 1_u128 << slot } else { 0 }
}

/// Computes the per-PC bitmask of local slots (`0..128`) provably initialized
/// (`local_init_mask` bit guaranteed set) on every reachable control-flow path
/// reaching each instruction in the final `insts` slice.
pub(in crate::bytecode) fn compute_reg_must_init(
    insts: &[RegInst],
    iter_scopes: &[Box<[usize]>],
    try_handlers: &[TryHandlerDef],
    entry_init: u128,
) -> Vec<u128> {
    let n = insts.len();
    if n == 0 {
        return Vec::new();
    }
    let mut cleared_anywhere = 0_u128;
    for inst in insts {
        match inst.op {
            RegOp::ClearLocal => cleared_anywhere |= slot_bit(inst.a),
            RegOp::FreshIterationScope => {
                if let Some(slots) = iter_scopes.get(inst.imm as usize) {
                    for &slot in slots.iter() {
                        if slot < 128 {
                            cleared_anywhere |= 1_u128 << slot;
                        }
                    }
                }
            }
            RegOp::EnterTry => {
                if let Some(handler) = try_handlers.get(inst.imm as usize) {
                    for &slot in handler.cleanup_slots.iter() {
                        if slot < 128 {
                            cleared_anywhere |= 1_u128 << slot;
                        }
                    }
                    if let Some(CatchScope::Clear { slots }) = &handler.catch_scope {
                        for &slot in slots {
                            if slot < 128 {
                                cleared_anywhere |= 1_u128 << slot;
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }
    let never_cleared_entry = entry_init & !cleared_anywhere;

    let mut in_masks: Vec<Option<u128>> = vec![None; n];
    let mut worklist: Vec<usize> = Vec::with_capacity(n.min(64));
    let mut in_worklist: Vec<bool> = vec![false; n];
    in_masks[0] = Some(entry_init);
    worklist.push(0);
    in_worklist[0] = true;

    let enqueue = |target: usize,
                   mask: u128,
                   in_masks: &mut [Option<u128>],
                   worklist: &mut Vec<usize>,
                   in_worklist: &mut [bool]| {
        if target >= n {
            return;
        }
        let changed = match in_masks[target] {
            None => {
                in_masks[target] = Some(mask);
                true
            }
            Some(prev) => {
                let next = prev & mask;
                if next != prev {
                    in_masks[target] = Some(next);
                    true
                } else {
                    false
                }
            }
        };
        if changed && !in_worklist[target] {
            worklist.push(target);
            in_worklist[target] = true;
        }
    };

    while let Some(pc) = worklist.pop() {
        in_worklist[pc] = false;
        let in_mask = in_masks[pc].unwrap_or(0);
        let inst = insts[pc];
        match inst.op {
            RegOp::StoreLocal => {
                let out = in_mask | slot_bit(inst.a);
                enqueue(pc + 1, out, &mut in_masks, &mut worklist, &mut in_worklist);
            }
            RegOp::StoreConstLocal => {
                let out = if (inst.flags & FLAG_STORE_CONST_ASSIGN) == 0 {
                    in_mask | slot_bit(inst.a)
                } else {
                    in_mask
                };
                enqueue(pc + 1, out, &mut in_masks, &mut worklist, &mut in_worklist);
            }
            RegOp::ClearLocal => {
                let out = in_mask & !slot_bit(inst.a);
                enqueue(pc + 1, out, &mut in_masks, &mut worklist, &mut in_worklist);
            }
            RegOp::FreshIterationScope => {
                let mut clear = 0_u128;
                if let Some(slots) = iter_scopes.get(inst.imm as usize) {
                    for &slot in slots.iter() {
                        if slot < 128 {
                            clear |= 1_u128 << slot;
                        }
                    }
                }
                let out = in_mask & !clear;
                enqueue(pc + 1, out, &mut in_masks, &mut worklist, &mut in_worklist);
            }
            RegOp::BindingBoundary | RegOp::EndFinally => {
                let out = in_mask & never_cleared_entry;
                enqueue(pc + 1, out, &mut in_masks, &mut worklist, &mut in_worklist);
            }
            RegOp::EnterTry => {
                if let Some(handler) = try_handlers.get(inst.imm as usize) {
                    if let Some(catch_pc) = handler.catch {
                        enqueue(
                            catch_pc,
                            never_cleared_entry,
                            &mut in_masks,
                            &mut worklist,
                            &mut in_worklist,
                        );
                    }
                    if let Some(finally_pc) = handler.finally {
                        enqueue(
                            finally_pc,
                            never_cleared_entry,
                            &mut in_masks,
                            &mut worklist,
                            &mut in_worklist,
                        );
                    }
                }
                enqueue(
                    pc + 1,
                    in_mask,
                    &mut in_masks,
                    &mut worklist,
                    &mut in_worklist,
                );
            }
            RegOp::Jump => {
                enqueue(
                    inst.imm as usize,
                    in_mask,
                    &mut in_masks,
                    &mut worklist,
                    &mut in_worklist,
                );
            }
            RegOp::AbruptJump => {
                // Exiting try regions may execute `cleanup_slots` / `catch_scope`.
                enqueue(
                    inst.imm as usize,
                    in_mask & !cleared_anywhere,
                    &mut in_masks,
                    &mut worklist,
                    &mut in_worklist,
                );
            }
            RegOp::JumpIfFalse
            | RegOp::JumpIfTrue
            | RegOp::JumpIfNotNullish
            | RegOp::CompareJumpFalse
            | RegOp::CmpLtJumpFalse
            | RegOp::CompareConstJumpFalse
            | RegOp::CmpConstStrictEqJumpFalse
            | RegOp::CompareGlobalConstJumpFalse => {
                enqueue(
                    pc + 1,
                    in_mask,
                    &mut in_masks,
                    &mut worklist,
                    &mut in_worklist,
                );
                enqueue(
                    inst.imm as usize,
                    in_mask,
                    &mut in_masks,
                    &mut worklist,
                    &mut in_worklist,
                );
            }
            RegOp::Return | RegOp::Throw | RegOp::ThrowReferenceError | RegOp::Unreachable => {}
            _ => {
                enqueue(
                    pc + 1,
                    in_mask,
                    &mut in_masks,
                    &mut worklist,
                    &mut in_worklist,
                );
            }
        }
    }

    in_masks.into_iter().map(|m| m.unwrap_or(0)).collect()
}

/// Encoding of a compile-time static local-authority stamp on a `RegInst`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::bytecode) enum StaticMark {
    /// Bit in `inst.flags`.
    Flag(u8),
    /// `inst.imm == BIN_STATIC_IMM` on `RegOp::Binary` (whose `flags` uses all 8 bits).
    BinaryImm,
}

/// Checks whether a single instruction's local operands satisfy static
/// authority & must-init requirements, returning `Ok(Some(mark))`
/// when stampable, `Ok(None)` when the opcode has no static stamp (or has no
/// local operand where required), or `Err(failing_slot)` when a local operand
/// is not statically proven.
fn check_inst_static_eligibility(
    inst: RegInst,
    init_mask: u128,
    proof: &StaticLocalProof,
) -> Result<Option<StaticMark>, u16> {
    let check_read = |slot: u16| -> Result<(), u16> {
        let bit = slot_bit(slot);
        if bit != 0 && (proof.read_eligible & init_mask & bit) != 0 {
            Ok(())
        } else {
            Err(slot)
        }
    };
    let check_assign = |slot: u16| -> Result<(), u16> {
        let bit = slot_bit(slot);
        if bit != 0 && (proof.assign_eligible & init_mask & bit) != 0 {
            Ok(())
        } else {
            Err(slot)
        }
    };
    let check_update = |slot: u16| -> Result<(), u16> {
        let bit = slot_bit(slot);
        if bit != 0 && (proof.update_eligible & init_mask & bit) != 0 {
            Ok(())
        } else {
            Err(slot)
        }
    };

    match inst.op {
        RegOp::LoadLocal => {
            check_read(inst.b)?;
            Ok(Some(StaticMark::Flag(FLAG_LOCAL_OP_STATIC)))
        }
        RegOp::StoreLocal => {
            // Only stamp when `dst` is ALREADY initialized so `local_init_mask`
            // does not need to be updated at runtime.
            check_read(inst.a)?;
            if (inst.flags & FLAG_SRC_LOCAL) != 0 {
                check_read(inst.b)?;
            }
            Ok(Some(StaticMark::Flag(FLAG_LOCAL_OP_STATIC)))
        }
        RegOp::AssignLocal => {
            check_assign(inst.a)?;
            if (inst.flags & FLAG_SRC_LOCAL) != 0 {
                check_read(inst.b)?;
            }
            Ok(Some(StaticMark::Flag(FLAG_LOCAL_OP_STATIC)))
        }
        RegOp::StoreConstLocal => {
            if (inst.flags & FLAG_STORE_CONST_ASSIGN) != 0 {
                check_assign(inst.a)?;
            } else {
                check_read(inst.a)?;
            }
            Ok(Some(StaticMark::Flag(FLAG_LOCAL_OP_STATIC)))
        }
        RegOp::UpdateLocal => {
            check_update(inst.a)?;
            Ok(Some(StaticMark::Flag(FLAG_UPDATE_STATIC)))
        }
        RegOp::Add | RegOp::Sub | RegOp::Mul => {
            if (inst.flags & FLAG_BIN_LHS_LOCAL) != 0 {
                check_read(inst.b)?;
            }
            if (inst.flags & FLAG_BIN_RHS_LOCAL) != 0 {
                check_read(inst.c)?;
            }
            if (inst.flags & FLAG_BIN_ASSIGN_DST) != 0 {
                check_assign(inst.a)?;
            }
            Ok(Some(StaticMark::Flag(FLAG_SPEC_BIN_STATIC)))
        }
        RegOp::Binary => {
            if (inst.flags & FLAG_BIN_LHS_LOCAL) != 0 {
                check_read(inst.b)?;
            }
            if (inst.flags & FLAG_BIN_RHS_LOCAL) != 0 {
                check_read(inst.c)?;
            }
            if (inst.flags & FLAG_BIN_ASSIGN_DST) != 0 {
                check_assign(inst.a)?;
            }
            Ok(Some(StaticMark::BinaryImm))
        }
        RegOp::AddConst | RegOp::StrictEqConst => {
            if (inst.flags & FLAG_BIN_LHS_LOCAL) != 0 {
                check_read(inst.b)?;
            }
            if (inst.flags & FLAG_BIN_ASSIGN_DST) != 0 {
                check_assign(inst.a)?;
            }
            Ok(Some(StaticMark::Flag(FLAG_SPEC_BIN_STATIC)))
        }
        RegOp::BinaryConst => {
            if (inst.flags & FLAG_BIN_LHS_LOCAL) != 0 {
                check_read(inst.b)?;
            }
            if (inst.flags & FLAG_BIN_ASSIGN_DST) != 0 {
                check_assign(inst.a)?;
            }
            Ok(Some(StaticMark::Flag(FLAG_BIN_CONST_STATIC)))
        }
        RegOp::CmpLtJumpFalse => {
            if (inst.flags & FLAG_CMP_LHS_LOCAL) != 0 {
                check_read(inst.b)?;
            }
            if (inst.flags & FLAG_CMP_RHS_LOCAL) != 0 {
                check_read(inst.c)?;
            }
            Ok(Some(StaticMark::Flag(FLAG_SPEC_CMP_STATIC)))
        }
        RegOp::CmpConstStrictEqJumpFalse => {
            if (inst.flags & FLAG_CMP_LHS_LOCAL) != 0 {
                check_read(inst.b)?;
            }
            Ok(Some(StaticMark::Flag(FLAG_SPEC_CMP_STATIC)))
        }
        RegOp::CompareConstJumpFalse => {
            if (inst.flags & FLAG_CMP_LHS_LOCAL) != 0 {
                check_read(inst.b)?;
            }
            Ok(Some(StaticMark::Flag(FLAG_CMP_CONST_STATIC)))
        }
        RegOp::Unary => {
            let src_local = (inst.flags & FLAG_UNARY_SRC_LOCAL) != 0;
            let assign_dst = (inst.flags & FLAG_DST_ASSIGN_LOCAL) != 0;
            if !src_local && !assign_dst {
                return Ok(None);
            }
            if src_local {
                check_read(inst.b)?;
            }
            if assign_dst {
                check_assign(inst.a)?;
            }
            Ok(Some(StaticMark::Flag(FLAG_UNARY_STATIC)))
        }
        RegOp::GetPropNamed | RegOp::GetPropIndex => {
            let assign_dst = (inst.flags & FLAG_DST_ASSIGN_LOCAL) != 0;
            let obj_local = inst.b == NO_REG;
            if !assign_dst && !obj_local {
                return Ok(None);
            }
            if assign_dst {
                check_assign(inst.a)?;
            }
            if obj_local {
                check_read(inst.c)?;
            }
            Ok(Some(StaticMark::Flag(FLAG_GET_NAMED_STATIC)))
        }
        RegOp::GetThisPropNamed => {
            if (inst.flags & FLAG_DST_ASSIGN_LOCAL) == 0 {
                return Ok(None);
            }
            check_assign(inst.a)?;
            Ok(Some(StaticMark::Flag(FLAG_GET_NAMED_STATIC)))
        }
        RegOp::GetProp => {
            if (inst.flags & FLAG_GET_OBJ_LOCAL) != 0 {
                check_read(inst.b)?;
            }
            if (inst.flags & FLAG_GET_KEY_LOCAL) != 0 {
                check_read(inst.c)?;
            }
            if (inst.flags & FLAG_GET_ASSIGN_DST) != 0 {
                check_assign(inst.a)?;
            }
            Ok(Some(StaticMark::Flag(FLAG_GET_PROP_STATIC)))
        }
        RegOp::SetProp => {
            if (inst.flags & FLAG_SET_OBJ_LOCAL) != 0 {
                check_read((inst.imm & 0xffff) as u16)?;
            }
            if (inst.flags & FLAG_SET_KEY_LOCAL) != 0 {
                check_read((inst.imm >> 16) as u16)?;
            }
            if (inst.flags & FLAG_SET_VAL_LOCAL) != 0 {
                check_read(inst.c)?;
            }
            Ok(Some(StaticMark::Flag(FLAG_SET_PROP_STATIC)))
        }
        RegOp::SetPropNamed | RegOp::SetPropIndex => {
            let obj_local = (inst.flags & FLAG_SET_NAMED_OBJ_LOCAL) != 0;
            let val_local = (inst.flags & FLAG_SET_NAMED_VAL_LOCAL) != 0;
            if !obj_local && !val_local {
                return Ok(None);
            }
            if obj_local {
                check_read(inst.b)?;
            }
            if val_local {
                check_read(inst.c)?;
            }
            Ok(Some(StaticMark::Flag(FLAG_SET_NAMED_STATIC)))
        }
        RegOp::JumpIfFalse
        | RegOp::JumpIfTrue
        | RegOp::JumpIfNotNullish
        | RegOp::RequireObjectCoercible
        | RegOp::Return => {
            if (inst.flags & FLAG_SRC_LOCAL) == 0 {
                return Ok(None);
            }
            check_read(inst.a)?;
            Ok(Some(StaticMark::Flag(FLAG_SRC_STATIC)))
        }
        _ => Ok(None),
    }
}

/// Returns the static flag bit in `inst.flags` for `op`, or `0` if `op` uses no
/// `inst.flags` static bit (note: `RegOp::Binary` uses `inst.imm == BIN_STATIC_IMM`).
pub(in crate::bytecode) const fn static_flag_bit_for_op(op: RegOp) -> u8 {
    match op {
        RegOp::LoadLocal | RegOp::StoreLocal | RegOp::AssignLocal | RegOp::StoreConstLocal => {
            FLAG_LOCAL_OP_STATIC
        }
        RegOp::UpdateLocal => FLAG_UPDATE_STATIC,
        RegOp::Add | RegOp::Sub | RegOp::Mul | RegOp::AddConst | RegOp::StrictEqConst => {
            FLAG_SPEC_BIN_STATIC
        }
        RegOp::BinaryConst => FLAG_BIN_CONST_STATIC,
        RegOp::CmpLtJumpFalse | RegOp::CmpConstStrictEqJumpFalse => FLAG_SPEC_CMP_STATIC,
        RegOp::CompareConstJumpFalse => FLAG_CMP_CONST_STATIC,
        RegOp::Unary => FLAG_UNARY_STATIC,
        RegOp::GetPropNamed | RegOp::GetThisPropNamed | RegOp::GetPropIndex => {
            FLAG_GET_NAMED_STATIC
        }
        RegOp::GetProp => FLAG_GET_PROP_STATIC,
        RegOp::SetProp => FLAG_SET_PROP_STATIC,
        RegOp::SetPropNamed | RegOp::SetPropIndex => FLAG_SET_NAMED_STATIC,
        RegOp::JumpIfFalse
        | RegOp::JumpIfTrue
        | RegOp::JumpIfNotNullish
        | RegOp::RequireObjectCoercible
        | RegOp::Return => FLAG_SRC_STATIC,
        _ => 0,
    }
}

/// Returns the static mark encoding supported by `op`, if any.
pub(in crate::bytecode) const fn static_mark_for_op(op: RegOp) -> Option<StaticMark> {
    if matches!(op, RegOp::Binary) {
        return Some(StaticMark::BinaryImm);
    }
    let bit = static_flag_bit_for_op(op);
    if bit != 0 {
        Some(StaticMark::Flag(bit))
    } else {
        None
    }
}

/// Returns `true` iff `inst` currently carries a static local-authority stamp.
#[inline]
pub(in crate::bytecode) const fn is_inst_statically_stamped(inst: RegInst) -> bool {
    match static_mark_for_op(inst.op) {
        Some(StaticMark::Flag(bit)) => (inst.flags & bit) != 0,
        Some(StaticMark::BinaryImm) => inst.imm == BIN_STATIC_IMM,
        None => false,
    }
}

/// Clears any static local-authority stamp on `inst`.
#[inline]
pub(in crate::bytecode) fn clear_inst_static_stamp(inst: &mut RegInst) {
    match static_mark_for_op(inst.op) {
        Some(StaticMark::Flag(bit)) => inst.flags &= !bit,
        Some(StaticMark::BinaryImm) => inst.imm = 0,
        None => {}
    }
}

/// Stamps `FLAG_*_STATIC` bits (and `BIN_STATIC_IMM` on `RegOp::Binary`) onto
/// the final post-peephole, post-specialized `RegInst` slice.
pub(in crate::bytecode) fn stamp_static_local_flags(
    insts: &mut [RegInst],
    iter_scopes: &[Box<[usize]>],
    try_handlers: &[TryHandlerDef],
    proof: &StaticLocalProof,
) {
    if !proof.allow_static_locals {
        return;
    }
    let must_init = compute_reg_must_init(insts, iter_scopes, try_handlers, proof.entry_init);
    for (pc, inst) in insts.iter_mut().enumerate() {
        match check_inst_static_eligibility(*inst, must_init[pc], proof) {
            Ok(Some(StaticMark::Flag(bit))) => {
                debug_assert_eq!(
                    inst.flags & bit,
                    0,
                    "static flag bit {bit:#x} already set before stamping on {:?} at pc {pc}",
                    inst.op
                );
                inst.flags |= bit;
            }
            Ok(Some(StaticMark::BinaryImm)) => {
                debug_assert_eq!(
                    inst.imm, 0,
                    "Binary.imm ({}) already non-zero before stamping at pc {pc}",
                    inst.imm
                );
                inst.imm = BIN_STATIC_IMM;
            }
            _ => {}
        }
    }
    super::branch_diversity::preserve_repeating_pair_branch_diversity(insts, try_handlers);
}

/// Load-time verification called by `VerifiedInsts::verify*` (in both debug
/// and release builds): re-runs `compute_reg_must_init` and
/// `check_inst_static_eligibility` to reject any `FLAG_*_STATIC` bit or
/// `RegOp::Binary` `imm` stamp that is not justified by `proof` and the final
/// instruction stream (catching post-stamping mutations, hand-crafted/corrupted
/// bytecode, and flag-bit conflicts; because it shares the eligibility helper
/// with stamping, it does not independently prove the stamping judgement itself).
pub(in crate::bytecode) fn verify_static_local_flags(
    insts: &[RegInst],
    iter_scopes: &[Box<[usize]>],
    try_handlers: &[TryHandlerDef],
    proof: Option<&StaticLocalProof>,
) -> Result<(), VerifyError> {
    let Some(proof) = proof.filter(|p| p.allow_static_locals) else {
        for (pc, inst) in insts.iter().enumerate() {
            match static_mark_for_op(inst.op) {
                Some(StaticMark::Flag(static_bit)) if (inst.flags & static_bit) != 0 => {
                    return Err(VerifyError::InvalidStaticLocalFlag { pc, slot: inst.a });
                }
                Some(StaticMark::BinaryImm) if inst.imm != 0 => {
                    return Err(VerifyError::InvalidStaticLocalFlag { pc, slot: inst.a });
                }
                _ => {}
            }
        }
        return Ok(());
    };
    let must_init = compute_reg_must_init(insts, iter_scopes, try_handlers, proof.entry_init);
    for (pc, &inst) in insts.iter().enumerate() {
        let expected_mark = match static_mark_for_op(inst.op) {
            Some(StaticMark::Flag(static_bit)) => {
                if (inst.flags & static_bit) == 0 {
                    continue;
                }
                StaticMark::Flag(static_bit)
            }
            Some(StaticMark::BinaryImm) => {
                if inst.imm == 0 {
                    continue;
                }
                if inst.imm != BIN_STATIC_IMM {
                    return Err(VerifyError::InvalidStaticLocalFlag { pc, slot: inst.a });
                }
                StaticMark::BinaryImm
            }
            None => continue,
        };
        match check_inst_static_eligibility(inst, must_init[pc], proof) {
            Ok(Some(actual)) if actual == expected_mark => {}
            Ok(_) => return Err(VerifyError::InvalidStaticLocalFlag { pc, slot: inst.a }),
            Err(slot) => return Err(VerifyError::InvalidStaticLocalFlag { pc, slot }),
        }
    }
    Ok(())
}
