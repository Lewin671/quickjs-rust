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

pub(super) mod op_meta;

use crate::bytecode::binding_plan::BindingPlan;
use crate::bytecode::ir::Local;
use crate::bytecode::reg_code::{
    BIN_STATIC_IMM, FLAG_BIN_ASSIGN_DST, FLAG_BIN_LHS_LOCAL, FLAG_BIN_RHS_LOCAL,
    FLAG_CMP_LHS_LOCAL, FLAG_CMP_RHS_LOCAL, FLAG_DST_ASSIGN_LOCAL, FLAG_GET_ASSIGN_DST,
    FLAG_GET_KEY_LOCAL, FLAG_GET_OBJ_LOCAL, FLAG_SET_KEY_LOCAL, FLAG_SET_NAMED_OBJ_LOCAL,
    FLAG_SET_NAMED_VAL_LOCAL, FLAG_SET_OBJ_LOCAL, FLAG_SET_VAL_LOCAL, FLAG_SRC_LOCAL,
    FLAG_STORE_CONST_ASSIGN, FLAG_UNARY_SRC_LOCAL, NO_REG, RegInst, RegOp, TryHandlerDef,
};
use crate::bytecode::vm::unchecked::VerifyError;

use op_meta::reg_op_meta;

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
    /// Complete ordered table of all `RegOp` discriminants from the canonical metadata table.
    pub(in crate::bytecode) const ALL_REG_OPS: &'static [RegOp] = op_meta::ALL_REG_OPS;

    /// Encoded `(a, b, c, imm, terminator)` spec tuple from the canonical metadata table.
    #[inline(always)]
    pub(in crate::bytecode) const fn raw_op_spec(op: RegOp) -> (u8, u8, u8, u8, bool) {
        op_meta::raw_op_spec(op)
    }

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

enum RegMustInit {
    /// Every reachable instruction has `mask`, and reachability for `n <= 128`
    /// lives in a single register bitmask (zero heap allocations).
    UniformSmall { mask: u128, reachable: u128 },
    /// Every reachable instruction has `mask`, tracked by a compact 1-byte/inst vec.
    UniformLarge { mask: u128, reachable: Vec<u8> },
    /// Full per-PC must-init masks.
    PerPc(Vec<u128>),
}

impl RegMustInit {
    #[inline(always)]
    fn at(&self, pc: usize) -> u128 {
        match self {
            Self::UniformSmall { mask, reachable } => {
                if pc < 128 && (reachable & (1_u128 << pc)) != 0 {
                    *mask
                } else {
                    0
                }
            }
            Self::UniformLarge { mask, reachable } => {
                if reachable[pc] != 0 {
                    *mask
                } else {
                    0
                }
            }
            Self::PerPc(masks) => masks[pc],
        }
    }
}

fn compute_reachable_small(insts: &[RegInst], try_handlers: &[TryHandlerDef]) -> u128 {
    let n = insts.len();
    let mut reachable = 1_u128; // pc 0
    for handler in try_handlers {
        if let Some(target) = handler.catch
            && target < n
        {
            reachable |= 1_u128 << target;
        }
        if let Some(finally) = handler.finally
            && finally.target < n
        {
            reachable |= 1_u128 << finally.target;
        }
    }
    loop {
        let mut back_added = false;
        for pc in 0..n {
            if (reachable & (1_u128 << pc)) == 0 {
                continue;
            }
            let inst = insts[pc];
            match inst.op {
                RegOp::Jump | RegOp::AbruptJump => {
                    let target = inst.imm as usize;
                    if target < n {
                        let bit = 1_u128 << target;
                        if (reachable & bit) == 0 {
                            reachable |= bit;
                            if target <= pc {
                                back_added = true;
                            }
                        }
                    }
                }
                RegOp::Return | RegOp::Throw | RegOp::ThrowReferenceError | RegOp::Unreachable => {}
                op if reg_op_meta(op).is_cond_jump() => {
                    if pc + 1 < n {
                        reachable |= 1_u128 << (pc + 1);
                    }
                    let target = inst.imm as usize;
                    if target < n {
                        let bit = 1_u128 << target;
                        if (reachable & bit) == 0 {
                            reachable |= bit;
                            if target <= pc {
                                back_added = true;
                            }
                        }
                    }
                }
                _ => {
                    if pc + 1 < n {
                        reachable |= 1_u128 << (pc + 1);
                    }
                }
            }
        }
        if !back_added {
            break;
        }
    }
    reachable
}

#[cold]
#[inline(never)]
fn compute_reachable_large(insts: &[RegInst], try_handlers: &[TryHandlerDef]) -> Vec<u8> {
    let n = insts.len();
    let mut reachable = vec![0_u8; n];
    let mut worklist: Vec<usize> = Vec::new();
    reachable[0] = 1;
    for handler in try_handlers {
        let finally = handler.finally.map(|f| f.target);
        for target in handler.catch.into_iter().chain(finally) {
            if target < n {
                reachable[target] = 1;
            }
        }
    }
    let mark = |target: usize,
                cur_pc: usize,
                in_linear_pass: bool,
                reachable: &mut [u8],
                worklist: &mut Vec<usize>| {
        if target < n && reachable[target] == 0 {
            reachable[target] = 1;
            if !in_linear_pass || target <= cur_pc {
                worklist.push(target);
            }
        }
    };
    let mut next_linear = 0_usize;
    loop {
        let (pc, in_linear_pass) = if next_linear < n {
            let pc = next_linear;
            next_linear += 1;
            if reachable[pc] == 0 {
                continue;
            }
            (pc, true)
        } else if let Some(pc) = worklist.pop() {
            (pc, false)
        } else {
            break;
        };
        let inst = insts[pc];
        match inst.op {
            RegOp::Jump | RegOp::AbruptJump => {
                mark(
                    inst.imm as usize,
                    pc,
                    in_linear_pass,
                    &mut reachable,
                    &mut worklist,
                );
            }
            RegOp::Return | RegOp::Throw | RegOp::ThrowReferenceError | RegOp::Unreachable => {}
            op if reg_op_meta(op).is_cond_jump() => {
                mark(pc + 1, pc, in_linear_pass, &mut reachable, &mut worklist);
                mark(
                    inst.imm as usize,
                    pc,
                    in_linear_pass,
                    &mut reachable,
                    &mut worklist,
                );
            }
            _ => {
                mark(pc + 1, pc, in_linear_pass, &mut reachable, &mut worklist);
            }
        }
    }
    reachable
}

/// Computes the per-PC bitmask of local slots (`0..128`) provably initialized
/// (`local_init_mask` bit guaranteed set) on every reachable control-flow path
/// reaching each instruction in the final `insts` slice.
#[inline(never)]
fn compute_reg_must_init_for_proof(
    insts: &[RegInst],
    iter_scopes: &[Box<[usize]>],
    try_handlers: &[TryHandlerDef],
    proof: &StaticLocalProof,
) -> RegMustInit {
    let n = insts.len();
    if n == 0 || proof.read_eligible == 0 {
        return RegMustInit::UniformSmall {
            mask: 0,
            reachable: 0,
        };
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
            _ => {}
        }
    }
    let entry_init = proof.entry_init;
    // Fast path: every eligible slot starts initialized and is never cleared,
    // so every reachable instruction has the exact same eligible bits set.
    if (proof.read_eligible & !entry_init) == 0 && (cleared_anywhere & proof.read_eligible) == 0 {
        if n <= 128 {
            return RegMustInit::UniformSmall {
                mask: entry_init,
                reachable: compute_reachable_small(insts, try_handlers),
            };
        }
        return RegMustInit::UniformLarge {
            mask: entry_init,
            reachable: compute_reachable_large(insts, try_handlers),
        };
    }

    RegMustInit::PerPc(compute_reg_must_init_full(
        insts,
        iter_scopes,
        try_handlers,
        entry_init,
        cleared_anywhere,
    ))
}

#[inline(never)]
fn compute_reg_must_init_full(
    insts: &[RegInst],
    iter_scopes: &[Box<[usize]>],
    try_handlers: &[TryHandlerDef],
    entry_init: u128,
    cleared_anywhere: u128,
) -> Vec<u128> {
    let n = insts.len();
    let never_cleared_entry = entry_init & !cleared_anywhere;

    const VISITED: u8 = 1;
    const IN_WORKLIST: u8 = 2;
    let mut in_masks: Vec<u128> = vec![0; n];
    let mut state: Vec<u8> = vec![0; n];
    let mut worklist: Vec<usize> = Vec::new();
    in_masks[0] = entry_init;
    state[0] = VISITED;

    let enqueue = |target: usize,
                   cur_pc: usize,
                   in_linear_pass: bool,
                   mask: u128,
                   in_masks: &mut [u128],
                   state: &mut [u8],
                   worklist: &mut Vec<usize>| {
        if target >= n {
            return;
        }
        let changed = if (state[target] & VISITED) == 0 {
            in_masks[target] = mask;
            state[target] |= VISITED;
            true
        } else {
            let prev = in_masks[target];
            let next = prev & mask;
            if next != prev {
                in_masks[target] = next;
                true
            } else {
                false
            }
        };
        if changed && (!in_linear_pass || target <= cur_pc) && (state[target] & IN_WORKLIST) == 0 {
            state[target] |= IN_WORKLIST;
            worklist.push(target);
        }
    };

    // Exception edges: an unwind may arrive at a handler target from any
    // instruction of its region with only the never-cleared entry slots known
    // initialized. Seeding every handler is conservative for dead regions.
    for handler in try_handlers {
        let finally = handler.finally.map(|finally| finally.target);
        for target in handler.catch.into_iter().chain(finally) {
            if target < n {
                if (state[target] & VISITED) == 0 {
                    in_masks[target] = never_cleared_entry;
                    state[target] |= VISITED;
                } else {
                    in_masks[target] &= never_cleared_entry;
                }
            }
        }
    }

    let mut next_linear = 0_usize;
    loop {
        let (pc, in_linear_pass) = if next_linear < n {
            let pc = next_linear;
            next_linear += 1;
            if (state[pc] & VISITED) == 0 {
                continue;
            }
            (pc, true)
        } else if let Some(pc) = worklist.pop() {
            state[pc] &= !IN_WORKLIST;
            (pc, false)
        } else {
            break;
        };

        let in_mask = in_masks[pc];
        let inst = insts[pc];
        match inst.op {
            RegOp::StoreLocal => {
                let out = in_mask | slot_bit(inst.a);
                enqueue(
                    pc + 1,
                    pc,
                    in_linear_pass,
                    out,
                    &mut in_masks,
                    &mut state,
                    &mut worklist,
                );
            }
            RegOp::StoreConstLocal => {
                let out = if (inst.flags & FLAG_STORE_CONST_ASSIGN) == 0 {
                    in_mask | slot_bit(inst.a)
                } else {
                    in_mask
                };
                enqueue(
                    pc + 1,
                    pc,
                    in_linear_pass,
                    out,
                    &mut in_masks,
                    &mut state,
                    &mut worklist,
                );
            }
            RegOp::ClearLocal => {
                let out = in_mask & !slot_bit(inst.a);
                enqueue(
                    pc + 1,
                    pc,
                    in_linear_pass,
                    out,
                    &mut in_masks,
                    &mut state,
                    &mut worklist,
                );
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
                enqueue(
                    pc + 1,
                    pc,
                    in_linear_pass,
                    out,
                    &mut in_masks,
                    &mut state,
                    &mut worklist,
                );
            }
            RegOp::BindingBoundary | RegOp::EndFinally => {
                let out = in_mask & never_cleared_entry;
                enqueue(
                    pc + 1,
                    pc,
                    in_linear_pass,
                    out,
                    &mut in_masks,
                    &mut state,
                    &mut worklist,
                );
            }
            RegOp::Jump => {
                enqueue(
                    inst.imm as usize,
                    pc,
                    in_linear_pass,
                    in_mask,
                    &mut in_masks,
                    &mut state,
                    &mut worklist,
                );
            }
            RegOp::AbruptJump => {
                // Finalizers may run in between and clear any slot.
                enqueue(
                    inst.imm as usize,
                    pc,
                    in_linear_pass,
                    in_mask & !cleared_anywhere,
                    &mut in_masks,
                    &mut state,
                    &mut worklist,
                );
            }
            RegOp::Return | RegOp::Throw | RegOp::ThrowReferenceError | RegOp::Unreachable => {}
            op if reg_op_meta(op).is_cond_jump() => {
                enqueue(
                    pc + 1,
                    pc,
                    in_linear_pass,
                    in_mask,
                    &mut in_masks,
                    &mut state,
                    &mut worklist,
                );
                enqueue(
                    inst.imm as usize,
                    pc,
                    in_linear_pass,
                    in_mask,
                    &mut in_masks,
                    &mut state,
                    &mut worklist,
                );
            }
            _ => {
                enqueue(
                    pc + 1,
                    pc,
                    in_linear_pass,
                    in_mask,
                    &mut in_masks,
                    &mut state,
                    &mut worklist,
                );
            }
        }
    }

    in_masks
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

    let Some(mark) = static_mark_for_op(inst.op) else {
        return Ok(None);
    };
    match inst.op {
        RegOp::LoadLocal => {
            check_read(inst.b)?;
        }
        RegOp::StoreLocal => {
            // Only stamp when `dst` is ALREADY initialized so `local_init_mask`
            // does not need to be updated at runtime.
            check_read(inst.a)?;
            if (inst.flags & FLAG_SRC_LOCAL) != 0 {
                check_read(inst.b)?;
            }
        }
        RegOp::AssignLocal => {
            check_assign(inst.a)?;
            if (inst.flags & FLAG_SRC_LOCAL) != 0 {
                check_read(inst.b)?;
            }
        }
        RegOp::StoreConstLocal => {
            if (inst.flags & FLAG_STORE_CONST_ASSIGN) != 0 {
                check_assign(inst.a)?;
            } else {
                check_read(inst.a)?;
            }
        }
        RegOp::UpdateLocal => {
            check_update(inst.a)?;
        }
        RegOp::Add | RegOp::Sub | RegOp::Mul | RegOp::Binary => {
            if (inst.flags & FLAG_BIN_LHS_LOCAL) != 0 {
                check_read(inst.b)?;
            }
            if (inst.flags & FLAG_BIN_RHS_LOCAL) != 0 {
                check_read(inst.c)?;
            }
            if (inst.flags & FLAG_BIN_ASSIGN_DST) != 0 {
                check_assign(inst.a)?;
            }
        }
        RegOp::AddConst | RegOp::StrictEqConst | RegOp::BinaryConst => {
            if (inst.flags & FLAG_BIN_LHS_LOCAL) != 0 {
                check_read(inst.b)?;
            }
            if (inst.flags & FLAG_BIN_ASSIGN_DST) != 0 {
                check_assign(inst.a)?;
            }
        }
        RegOp::CmpLtJumpFalse => {
            if (inst.flags & FLAG_CMP_LHS_LOCAL) != 0 {
                check_read(inst.b)?;
            }
            if (inst.flags & FLAG_CMP_RHS_LOCAL) != 0 {
                check_read(inst.c)?;
            }
        }
        RegOp::CmpConstStrictEqJumpFalse | RegOp::CompareConstJumpFalse => {
            if (inst.flags & FLAG_CMP_LHS_LOCAL) != 0 {
                check_read(inst.b)?;
            }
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
        }
        RegOp::GetThisPropNamed => {
            if (inst.flags & FLAG_DST_ASSIGN_LOCAL) == 0 {
                return Ok(None);
            }
            check_assign(inst.a)?;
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
        }
        _ => return Ok(None),
    }
    Ok(Some(mark))
}

/// Returns the static mark encoding supported by `op`, if any.
#[inline(always)]
pub(in crate::bytecode) const fn static_mark_for_op(op: RegOp) -> Option<StaticMark> {
    reg_op_meta(op).static_mark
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
#[inline(never)]
pub(in crate::bytecode) fn stamp_static_local_flags(
    insts: &mut [RegInst],
    iter_scopes: &[Box<[usize]>],
    try_handlers: &[TryHandlerDef],
    proof: &StaticLocalProof,
) {
    if !proof.allow_static_locals {
        return;
    }
    let must_init = compute_reg_must_init_for_proof(insts, iter_scopes, try_handlers, proof);
    let mut any_stamped = false;
    for (pc, inst) in insts.iter_mut().enumerate() {
        match check_inst_static_eligibility(*inst, must_init.at(pc), proof) {
            Ok(Some(StaticMark::Flag(bit))) => {
                debug_assert_eq!(
                    inst.flags & bit,
                    0,
                    "static flag bit {bit:#x} already set before stamping on {:?} at pc {pc}",
                    inst.op
                );
                inst.flags |= bit;
                any_stamped = true;
            }
            Ok(Some(StaticMark::BinaryImm)) => {
                debug_assert_eq!(
                    inst.imm, 0,
                    "Binary.imm ({}) already non-zero before stamping at pc {pc}",
                    inst.imm
                );
                inst.imm = BIN_STATIC_IMM;
                any_stamped = true;
            }
            _ => {}
        }
    }
    if any_stamped {
        super::branch_diversity::preserve_repeating_pair_branch_diversity(insts, try_handlers);
    }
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
    let must_init = compute_reg_must_init_for_proof(insts, iter_scopes, try_handlers, proof);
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
        match check_inst_static_eligibility(inst, must_init.at(pc), proof) {
            Ok(Some(actual)) if actual == expected_mark => {}
            Ok(_) => return Err(VerifyError::InvalidStaticLocalFlag { pc, slot: inst.a }),
            Err(slot) => return Err(VerifyError::InvalidStaticLocalFlag { pc, slot }),
        }
    }
    Ok(())
}
