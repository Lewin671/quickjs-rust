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

use super::UNREACHABLE_DEPTH;

pub(super) enum MustInit {
    Uniform(u128),
    PerPc(Vec<u128>),
}

impl MustInit {
    #[inline(always)]
    pub(super) fn at(&self, pc: usize) -> u128 {
        match self {
            Self::Uniform(mask) => *mask,
            Self::PerPc(masks) => masks[pc],
        }
    }
}

#[inline(never)]
pub(super) fn compute_must_init(
    code: &[Op],
    plan: &BindingPlan,
    locals: &[Local],
    depths: &[u32],
    private_unaliased_mask: u128,
) -> MustInit {
    let len = code.len();
    if len == 0 || private_unaliased_mask == 0 {
        return MustInit::Uniform(0);
    }

    let mut cleared_anywhere = 0_u128;
    let mut has_binding_boundary = false;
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
            Op::BindingBoundary { .. } => {
                has_binding_boundary = true;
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

    let mut scope_declared_mask = 0_u128;
    if has_binding_boundary {
        for scope in &plan.scopes.0 {
            if scope.id.0 != 0 {
                for &binding_id in &scope.declarations {
                    let slot = plan.bindings[binding_id.0].slot.0;
                    if slot < 128 && plan.local_bindings.get(slot) == Some(&Some(binding_id)) {
                        scope_declared_mask |= 1_u128 << slot;
                    }
                }
            }
        }
    }
    let _ = locals;

    // Fast path: when every private, unaliased slot is already initialized at
    // entry and never cleared by `ClearLocal`, `FreshIterationScope`, or
    // `BindingBoundary`, its must-init bit stays 1 at every reachable PC.
    if (private_unaliased_mask & !entry_init) == 0
        && (cleared_anywhere & private_unaliased_mask) == 0
        && (scope_declared_mask & private_unaliased_mask) == 0
    {
        return MustInit::Uniform(entry_init);
    }

    // `always_init` slots start initialized and are never cleared anywhere in
    // the body (safe to retain across exception edges and BindingBoundary).
    let always_init = entry_init & !cleared_anywhere;

    // State bits per PC: bit 0 = visited, bit 1 = in worklist.
    const VISITED: u8 = 1;
    const IN_WORKLIST: u8 = 2;
    let mut in_mask: Vec<u128> = vec![0; len];
    let mut state: Vec<u8> = vec![0; len];
    let mut worklist: Vec<usize> = Vec::new();
    in_mask[0] = entry_init;
    state[0] = VISITED;

    let propagate = |target: usize,
                     cur_pc: usize,
                     in_linear_pass: bool,
                     mask: u128,
                     in_mask: &mut [u128],
                     state: &mut [u8],
                     worklist: &mut Vec<usize>| {
        if target >= len || depths[target] == UNREACHABLE_DEPTH {
            return;
        }
        let changed = if (state[target] & VISITED) == 0 {
            in_mask[target] = mask;
            state[target] |= VISITED;
            true
        } else {
            let prev = in_mask[target];
            let merged = prev & mask;
            if merged != prev {
                in_mask[target] = merged;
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

    let mut next_linear = 0_usize;
    loop {
        let (pc, in_linear_pass) = if next_linear < len {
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

        let cur = in_mask[pc];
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
                propagate(
                    *target,
                    pc,
                    in_linear_pass,
                    next,
                    &mut in_mask,
                    &mut state,
                    &mut worklist,
                );
            }
            Op::JumpIfFalse(target) | Op::JumpIfTrue(target) | Op::JumpIfNotNullish(target) => {
                propagate(
                    *target,
                    pc,
                    in_linear_pass,
                    next,
                    &mut in_mask,
                    &mut state,
                    &mut worklist,
                );
                if pc + 1 < len {
                    propagate(
                        pc + 1,
                        pc,
                        in_linear_pass,
                        next,
                        &mut in_mask,
                        &mut state,
                        &mut worklist,
                    );
                }
            }
            Op::EnterTry { catch, finally, .. } => {
                let handler_mask = cur & always_init;
                if let Some(catch_pc) = catch {
                    propagate(
                        *catch_pc,
                        pc,
                        in_linear_pass,
                        handler_mask,
                        &mut in_mask,
                        &mut state,
                        &mut worklist,
                    );
                }
                if let Some(finally_pc) = finally {
                    propagate(
                        finally_pc.target,
                        pc,
                        in_linear_pass,
                        handler_mask,
                        &mut in_mask,
                        &mut state,
                        &mut worklist,
                    );
                }
                if pc + 1 < len {
                    propagate(
                        pc + 1,
                        pc,
                        in_linear_pass,
                        next,
                        &mut in_mask,
                        &mut state,
                        &mut worklist,
                    );
                }
            }
            Op::Return | Op::Throw | Op::ThrowReferenceError(_) => {}
            _ => {
                if pc + 1 < len {
                    propagate(
                        pc + 1,
                        pc,
                        in_linear_pass,
                        next,
                        &mut in_mask,
                        &mut state,
                        &mut worklist,
                    );
                }
            }
        }
    }

    MustInit::PerPc(in_mask)
}
