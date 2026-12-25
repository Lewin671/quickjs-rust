//! Forward must-be-initialized CFG dataflow over local slots `< 128`.
//!
//! Computes `must_init[pc]: u128` for each bytecode `pc` such that bit `s` is
//! set only if every reachable control-flow path from function entry to `pc`
//! initializes local slot `s` and does not clear it without re-initializing it
//! before `pc`. Used by [`super::operand_resolve`] to determine whether a
//! private, unaliased local can safely stay deferred across effectful
//! operations without reordering TDZ `ReferenceError`s.

use crate::bytecode::binding_plan::{BindingPlan, InitialSlot};
use crate::bytecode::ir::{Local, Op};

#[inline(never)]
pub(super) fn compute_must_init(
    code: &[Op],
    plan: &BindingPlan,
    locals: &[Local],
    depths: &[Option<usize>],
) -> Vec<u128> {
    let len = code.len();
    if len == 0 {
        return Vec::new();
    }

    let mut cleared_anywhere = 0_u128;
    for op in code {
        match op {
            Op::ClearLocal(slot)
                if *slot < 128 && (plan.preinit_non_tdz_mask & (1_u128 << *slot)) == 0 =>
            {
                cleared_anywhere |= 1_u128 << *slot;
            }
            Op::FreshIterationScope(slots) => {
                for &slot in slots {
                    if slot < 128 {
                        cleared_anywhere |= 1_u128 << slot;
                    }
                }
            }
            _ => {}
        }
    }

    let mut entry_init = 0_u128;
    for (slot, init) in plan.initial_slots.iter().enumerate().take(128) {
        if matches!(
            init,
            InitialSlot::Undefined
                | InitialSlot::IncomingOrUndefined
                | InitialSlot::ReceiverOrUndefined
        ) {
            entry_init |= 1_u128 << slot;
        }
    }
    // `always_init` slots start initialized and are never cleared anywhere in
    // the body (safe to retain across exception edges and BindingBoundary).
    let always_init = entry_init & !cleared_anywhere;

    let mut scope_declared_mask = 0_u128;
    for scope in &plan.scopes.0 {
        if scope.id.0 != 0 {
            for &binding_id in &scope.declarations {
                if let Some((slot, _)) = plan
                    .local_bindings
                    .iter()
                    .enumerate()
                    .find(|(_, bid)| **bid == Some(binding_id))
                    && slot < 128
                {
                    scope_declared_mask |= 1_u128 << slot;
                }
            }
        }
    }
    let _ = locals;

    let mut in_mask: Vec<Option<u128>> = vec![None; len];
    let mut worklist = Vec::with_capacity(len);
    in_mask[0] = Some(entry_init);
    worklist.push(0_usize);

    let propagate =
        |target: usize, mask: u128, in_mask: &mut [Option<u128>], worklist: &mut Vec<usize>| {
            if target >= len || depths[target].is_none() {
                return;
            }
            match in_mask[target] {
                None => {
                    in_mask[target] = Some(mask);
                    worklist.push(target);
                }
                Some(prev) => {
                    let merged = prev & mask;
                    if merged != prev {
                        in_mask[target] = Some(merged);
                        worklist.push(target);
                    }
                }
            }
        };

    while let Some(pc) = worklist.pop() {
        let Some(cur) = in_mask[pc] else {
            continue;
        };
        let op = &code[pc];
        let mut next = cur;
        match op {
            Op::StoreLocal(slot) | Op::AssignLocal(slot) | Op::LoadLocal(slot) if *slot < 128 => {
                next |= 1_u128 << *slot;
            }
            Op::ClearLocal(slot)
                if *slot < 128 && (plan.preinit_non_tdz_mask & (1_u128 << *slot)) == 0 =>
            {
                next &= !(1_u128 << *slot);
            }
            Op::FreshIterationScope(slots) => {
                for &slot in slots {
                    if slot < 128 {
                        next &= !(1_u128 << slot);
                    }
                }
            }
            Op::BindingBoundary { .. } => {
                next &= !scope_declared_mask;
            }
            _ => {}
        }

        match op {
            Op::Jump(target) | Op::AbruptJump(target) => {
                propagate(*target, next, &mut in_mask, &mut worklist);
            }
            Op::JumpIfFalse(target) | Op::JumpIfTrue(target) | Op::JumpIfNotNullish(target) => {
                propagate(*target, next, &mut in_mask, &mut worklist);
                if pc + 1 < len {
                    propagate(pc + 1, next, &mut in_mask, &mut worklist);
                }
            }
            Op::EnterTry { catch, finally, .. } => {
                let handler_mask = cur & always_init;
                if let Some(catch_pc) = catch {
                    propagate(*catch_pc, handler_mask, &mut in_mask, &mut worklist);
                }
                if let Some(finally_pc) = finally {
                    propagate(finally_pc.target, handler_mask, &mut in_mask, &mut worklist);
                }
                if pc + 1 < len {
                    propagate(pc + 1, next, &mut in_mask, &mut worklist);
                }
            }
            Op::Return | Op::Throw | Op::ThrowReferenceError(_) => {}
            _ => {
                if pc + 1 < len {
                    propagate(pc + 1, next, &mut in_mask, &mut worklist);
                }
            }
        }
    }

    in_mask
        .into_iter()
        .map(|m| m.unwrap_or(0))
        .collect::<Vec<_>>()
}
