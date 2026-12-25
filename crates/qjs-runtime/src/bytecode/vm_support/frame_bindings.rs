//! Frame-local slot and shared-cell initialization.
//!
//! Immutable routes come from `BindingPlan`; only runtime context selects
//! realm/module/dynamic identities. Positional inputs are seeded before cells
//! are created, so declaring frames and every escaping closure share one cell.

use crate::bytecode::{binding_plan::InitialSlot, frame_bank::store_slot, ir::Bytecode, vm::Vm};
use crate::{Value, function::BindingCell};

#[inline(always)]
pub(in crate::bytecode) fn mark_local_initialized(
    slot: usize,
    local_init_mask: &mut u128,
    local_init_extra: &mut [bool],
) {
    if slot < 128 {
        *local_init_mask |= 1_u128 << slot;
    } else {
        local_init_extra[slot - 128] = true;
    }
}

#[inline(always)]
pub(in crate::bytecode) fn clear_local_initialized(
    slot: usize,
    local_init_mask: &mut u128,
    local_init_extra: &mut [bool],
) {
    if slot < 128 {
        *local_init_mask &= !(1_u128 << slot);
    } else if let Some(flag) = local_init_extra.get_mut(slot - 128) {
        *flag = false;
    }
}

#[inline(always)]
pub(in crate::bytecode) fn is_slot_initialized(
    slot: usize,
    local_init_mask: u128,
    local_init_extra: &[bool],
) -> bool {
    if slot < 128 {
        (local_init_mask & (1_u128 << slot)) != 0
    } else {
        local_init_extra.get(slot - 128).copied().unwrap_or(false)
    }
}

impl Vm<'_, '_> {
    pub(in crate::bytecode) fn initial_slots(
        bytecode: &Bytecode,
        env: &crate::context::ActivationContext,
        regs: &mut [Value],
        local_init_mask: &mut u128,
        local_init_extra: &mut [bool],
        upvalues_len: usize,
    ) {
        for (slot, route) in bytecode.binding_plan.initial_slots.iter().enumerate() {
            match route {
                InitialSlot::Empty | InitialSlot::Arguments => {}
                InitialSlot::Undefined | InitialSlot::IncomingOrUndefined => {
                    mark_local_initialized(slot, local_init_mask, local_init_extra);
                }
                InitialSlot::Receiver => {
                    if let Some(val) = env.receiver_seed() {
                        store_slot(&mut regs[slot], val);
                        mark_local_initialized(slot, local_init_mask, local_init_extra);
                    }
                }
                InitialSlot::ReceiverOrUndefined => {
                    if let Some(val) = env.receiver_seed() {
                        store_slot(&mut regs[slot], val);
                    }
                    mark_local_initialized(slot, local_init_mask, local_init_extra);
                }
                InitialSlot::IncomingOrRealm => {
                    // Received upvalues supplied by `upvalues` are always bound
                    // in `initial_local_upvalues` and have their register slot
                    // cleared immediately after; skip dead realm lookups (and
                    // avoid spuriously realizing shadowed lazy built-ins).
                    let local = &bytecode.locals[slot];
                    if !local.sloppy_global_fallback
                        && bytecode.binding_plan.received_indices[slot]
                            .is_some_and(|idx| idx < upvalues_len)
                    {
                        continue;
                    }
                    if let Some(val) = env.get_realm(&local.name) {
                        store_slot(&mut regs[slot], val);
                        mark_local_initialized(slot, local_init_mask, local_init_extra);
                    }
                }
            }
        }
    }

    #[inline(never)]
    pub(in crate::bytecode) fn initial_slots_direct_mutable(
        bytecode: &Bytecode,
        env: &crate::context::ActivationContext,
        regs: &mut [Value],
        local_init_mask: &mut u128,
        direct_upvalue_slots: u128,
    ) {
        debug_assert!(bytecode.locals.len() <= 128);
        for (slot, route) in bytecode.binding_plan.initial_slots.iter().enumerate() {
            let bit = 1_u128 << slot;
            if (direct_upvalue_slots & bit) != 0 {
                continue;
            }
            match route {
                InitialSlot::Empty | InitialSlot::Arguments => {}
                InitialSlot::Undefined | InitialSlot::IncomingOrUndefined => {
                    *local_init_mask |= bit;
                }
                InitialSlot::Receiver => {
                    if let Some(val) = env.receiver_seed() {
                        store_slot(&mut regs[slot], val);
                        *local_init_mask |= bit;
                    }
                }
                InitialSlot::ReceiverOrUndefined => {
                    if let Some(val) = env.receiver_seed() {
                        store_slot(&mut regs[slot], val);
                    }
                    *local_init_mask |= bit;
                }
                InitialSlot::IncomingOrRealm => {
                    if let Some(val) = env.get_realm(&bytecode.locals[slot].name) {
                        store_slot(&mut regs[slot], val);
                        *local_init_mask |= bit;
                    }
                }
            }
        }
    }

    pub(in crate::bytecode) fn initial_local_upvalues(
        bytecode: &Bytecode,
        mut slot_value: impl FnMut(usize) -> Option<Value>,
        upvalues: &[BindingCell],
        env: &crate::context::ActivationContext,
    ) -> Vec<Option<BindingCell>> {
        let mut next_received = 0;
        let mut local_upvalues = vec![None; bytecode.locals.len()];
        let direct_eval_frame = bytecode.is_direct_eval_code();
        if !bytecode.global_scope
            && !env.has_global_binding_root()
            && !bytecode.binding_plan.has_realm_lexicals
            && !direct_eval_frame
            && !env.has_module_imports()
            && env.entry_scope().is_none()
            && env.derived_this_cell().is_none()
            && !env.has_module_live_bindings()
        {
            for (index, &slot) in bytecode
                .received_upvalue_slots()
                .iter()
                .filter(|&&slot| {
                    !bytecode.locals[slot].compiler_temporary
                        && !bytecode.locals[slot].sloppy_global_fallback
                })
                .enumerate()
            {
                local_upvalues[slot] = upvalues.get(index).cloned();
            }
            for &slot in &bytecode.binding_plan.sloppy_global_slots {
                local_upvalues[slot] = env.realm_binding_cell(&bytecode.locals[slot].name);
            }
        } else {
            for (slot, local) in bytecode.locals.iter().enumerate() {
                if local.compiler_temporary {
                    continue;
                }
                if local.name == "this"
                    && let Some(cell) = env.derived_this_cell()
                {
                    local_upvalues[slot] = Some(cell);
                    if local.is_received_upvalue() {
                        next_received += 1;
                    }
                    continue;
                }
                // Positional captures name their source cell. Import tables
                // cannot replace a nearer parameter/lexical homonym.
                if local.is_received_upvalue()
                    && let Some(cell) = upvalues.get(next_received)
                {
                    next_received += 1;
                    local_upvalues[slot] = Some(cell.clone());
                    continue;
                }
                if env.has_global_binding_root()
                    && (bytecode.global_scope || bytecode.is_direct_eval_code())
                    && local.hoisted
                    && !local.parameter
                {
                    local_upvalues[slot] = env.realm_binding_cell(&local.name);
                    continue;
                }
                if bytecode.is_direct_eval_code()
                    && let Some(root) = env.entry_scope()
                    && let Some(ordinal) = bytecode.binding_plan.root_ordinals[slot]
                {
                    local_upvalues[slot] = Some(root.cells[ordinal].cell.clone());
                    continue;
                }
                if bytecode.binding_plan.realm_lexical_slots[slot] {
                    local_upvalues[slot] = env.realm_binding_cell(&local.name);
                    continue;
                }
                let module_root_binding = env.has_module_live_bindings()
                    && bytecode.binding_plan.scopes[0]
                        .lookup
                        .get(&local.name)
                        .is_some_and(|id| bytecode.binding_plan.bindings[id.0].slot.0 == slot);
                if (local.is_received_upvalue() || module_root_binding)
                    && let Some(upvalue) = env.module_import_cell(&local.name)
                {
                    local_upvalues[slot] = Some(upvalue);
                    if local.is_received_upvalue() {
                        next_received += 1;
                    }
                    continue;
                }
                if bytecode.global_scope
                    && local.hoisted
                    && let Some(upvalue) = env.realm_binding_cell(&local.name)
                {
                    local_upvalues[slot] = Some(upvalue);
                    continue;
                }
                if local.sloppy_global_fallback {
                    local_upvalues[slot] = env.realm_binding_cell(&local.name);
                    continue;
                }
                if local.is_received_upvalue() {
                    if let Some(upvalue) = upvalues.get(next_received) {
                        local_upvalues[slot] = Some(upvalue.clone());
                    }
                    next_received += 1;
                }
            }
        }
        // Own captured/eval-visible declarations stay in slots until their
        // first actual capture/exposure. Arguments recipes and module exports
        // already require canonical entry cells.
        let cell_slots: Vec<_> = bytecode
            .binding_plan
            .cell_slots
            .iter()
            .copied()
            .filter(|&slot| {
                bytecode.binding_plan.arguments_slot == Some(slot)
                    || bytecode
                        .binding_plan
                        .arguments_body_copy
                        .is_some_and(|(_, target)| target == slot)
                    || env
                        .module_live_binding_cell(&bytecode.locals[slot].name)
                        .is_some()
            })
            .chain(
                bytecode
                    .binding_plan
                    .module_live_candidates
                    .iter()
                    .copied()
                    .filter(|&slot| {
                        env.module_live_binding_cell(&bytecode.locals[slot].name)
                            .is_some()
                    }),
            )
            .collect();
        for slot in cell_slots {
            let Some(local) = bytecode.locals.get(slot) else {
                continue;
            };
            if local.compiler_temporary {
                continue;
            }
            if local_upvalues[slot].is_some() {
                continue;
            }
            if local.is_received_upvalue() {
                continue;
            }
            if bytecode.global_scope
                && local.hoisted
                && let Some(upvalue) = env.realm_binding_cell(&local.name)
            {
                local_upvalues[slot] = Some(upvalue);
                continue;
            }
            if bytecode.local_slot(&local.name) == Some(slot)
                && let Some(upvalue) = env.module_live_binding_cell(&local.name)
            {
                local_upvalues[slot] = Some(upvalue);
                continue;
            }
            let value = slot_value(slot);
            local_upvalues[slot] = Some(BindingCell::with_metadata(
                bytecode.binding_meta(slot).expect("entry binding metadata"),
                value,
            ));
        }
        local_upvalues
    }

    pub(in crate::bytecode) fn initial_authoritative_slots(
        bytecode: &Bytecode,
        local_upvalues: &[Option<BindingCell>],
        env: &crate::context::ActivationContext,
    ) -> u128 {
        if !(bytecode.global_scope
            || bytecode.is_direct_eval_code() && env.scope_cursor().is_none())
        {
            return bytecode
                .locals
                .iter()
                .enumerate()
                .take(u128::BITS as usize)
                .filter_map(|(slot, local)| {
                    if local.sloppy_global_fallback
                        || local.is_received_upvalue()
                        || local_upvalues.get(slot).is_some_and(Option::is_some)
                    {
                        return None;
                    }
                    if env.has_global_binding_root()
                        && bytecode.is_direct_eval_code()
                        && local.hoisted
                        && !local.parameter
                    {
                        return None;
                    }
                    Some(1_u128 << slot)
                })
                .fold(0, |mask, slot| mask | slot);
        }
        if env.indexed_bindings_only() {
            let occupied = local_upvalues
                .iter()
                .take(u128::BITS as usize)
                .enumerate()
                .fold(0, |mask, (slot, cell)| {
                    mask | if cell.is_some() { 1_u128 << slot } else { 0 }
                });
            return bytecode.authoritative_mask_clean() & !occupied;
        }
        if bytecode.global_scope {
            return Self::initial_global_authoritative_slots(bytecode, local_upvalues, env);
        }
        let permits_owned = env.permits_owned_slots();
        bytecode
            .locals
            .iter()
            .enumerate()
            .take(u128::BITS as usize)
            .filter_map(|(slot, local)| {
                (!local.sloppy_global_fallback
                    && local_upvalues.get(slot).is_none_or(Option::is_none)
                    && (local.compiler_temporary || permits_owned))
                    .then_some(1_u128 << slot)
            })
            .fold(0, |slots, slot| slots | slot)
    }

    #[inline(never)]
    fn initial_global_authoritative_slots(
        bytecode: &Bytecode,
        local_upvalues: &[Option<BindingCell>],
        env: &crate::context::ActivationContext,
    ) -> u128 {
        let allow_private_block = env.permits_owned_slots() && !bytecode.is_direct_eval_code();
        bytecode
            .locals
            .iter()
            .enumerate()
            .take(u128::BITS as usize)
            .filter_map(|(slot, local)| {
                let is_global_private_block_lexical = allow_private_block
                    && !local.hoisted
                    && !local.parameter
                    && !local.is_received_upvalue()
                    && local.name != "this"
                    && !bytecode
                        .binding_plan
                        .realm_lexical_slots
                        .get(slot)
                        .copied()
                        .unwrap_or(false);
                (!local.sloppy_global_fallback
                    && local_upvalues.get(slot).is_none_or(Option::is_none)
                    && (local.compiler_temporary || is_global_private_block_lexical))
                    .then_some(1_u128 << slot)
            })
            .fold(0, |slots, slot| slots | slot)
    }

    pub(in crate::bytecode) fn initial_realm_binding_slots(
        bytecode: &Bytecode,
        local_upvalues: &[Option<BindingCell>],
        env: &crate::context::ActivationContext,
    ) -> u128 {
        bytecode
            .locals
            .iter()
            .enumerate()
            .take(u128::BITS as usize)
            .filter_map(|(slot, local)| {
                local_upvalues
                    .get(slot)
                    .and_then(Option::as_ref)
                    .is_some_and(|cell| env.is_realm_binding_cell(&local.name, cell))
                    .then_some(1_u128 << slot)
            })
            .fold(0, |slots, slot| slots | slot)
    }
}
