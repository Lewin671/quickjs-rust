//! Direct-call upvalue initialization.
//!
//! Ordinary frames own a local-sized cell vector inside `ColdFrame`. Direct
//! slot-seeded frames avoid allocating per-local cell vectors when they have no
//! upvalues or share the callee function's upvalues via `prefix[0]`.

use crate::function::BindingCell;

use crate::bytecode::{ir::Bytecode, vm::Vm};

impl Vm<'_, '_> {
    pub(in crate::bytecode) fn initial_direct_local_upvalues_into(
        local_upvalues: &mut Vec<Option<BindingCell>>,
        bytecode: &Bytecode,
        upvalues: &[BindingCell],
        received_realm_binding_slots: u128,
        env: &crate::context::ActivationContext,
    ) -> Option<u128> {
        local_upvalues.clear();
        // Most direct leaf calls have no captured, module, or sloppy-global
        // cells. An empty vector represents the all-None state for those
        // frames and avoids allocating one pointer-sized entry per local on
        // every call. Direct-call eligibility excludes operations that can
        // create cells later (closures, eval, and with).
        if !bytecode.has_direct_local_upvalue_routes() && !env.has_module_imports() {
            return Some(0);
        }
        let mut next_received = 0;
        let mut realm_binding_slots = 0_u128;
        local_upvalues.reserve(bytecode.locals.len());
        for (slot, local) in bytecode.locals.iter().enumerate() {
            if local.compiler_temporary {
                local_upvalues.push(None);
                continue;
            }
            if local.sloppy_global_fallback {
                let upvalue = env.realm_binding_cell(&local.name);
                if upvalue.is_some() && slot < u128::BITS as usize {
                    realm_binding_slots |= 1_u128 << slot;
                }
                local_upvalues.push(upvalue);
                continue;
            }
            if local.is_received_upvalue() {
                // Positional captures select a declaration, not a name. A
                // module import homonym cannot replace a nearer captured cell.
                let upvalue = upvalues
                    .get(next_received)
                    .cloned()
                    .or_else(|| env.module_import_cell(&local.name));
                next_received += 1;
                if slot < u128::BITS as usize
                    && received_realm_binding_slots & (1_u128 << slot) != 0
                {
                    realm_binding_slots |= 1_u128 << slot;
                }
                local_upvalues.push(upvalue);
                continue;
            }
            local_upvalues.push(None);
        }
        Some(realm_binding_slots)
    }

    #[cfg(test)]
    pub(in crate::bytecode) fn initial_direct_local_upvalues(
        bytecode: &Bytecode,
        upvalues: &[BindingCell],
        received_realm_binding_slots: u128,
        env: &crate::context::ActivationContext,
    ) -> (Vec<Option<BindingCell>>, Option<u128>) {
        let mut local_upvalues = Vec::new();
        let realm_binding_slots = Self::initial_direct_local_upvalues_into(
            &mut local_upvalues,
            bytecode,
            upvalues,
            received_realm_binding_slots,
            env,
        );
        (local_upvalues, realm_binding_slots)
    }
}
