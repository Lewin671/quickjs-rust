//! Indexed shared-upvalue construction for nested functions.

use crate::function::BindingCell;

use crate::bytecode::ir::Bytecode;
use crate::bytecode::vm::Vm;

impl Vm<'_, '_> {
    pub(in crate::bytecode) fn ensure_upvalue_for_parent_slot(
        &mut self,
        slot: usize,
    ) -> BindingCell {
        if let Some(upvalue) = self.local_upvalue_cell(slot) {
            return upvalue.clone();
        }
        let is_received = self
            .current_bytecode()
            .locals
            .get(slot)
            .is_some_and(|local| local.is_received_upvalue());
        if is_received {
            let index = self.current_bytecode().binding_plan.received_indices[slot]
                .expect("received slot has a positional route");
            if let Some(upvalue) = self.upvalues().get(index) {
                return upvalue.clone();
            }
        }
        if (self.top_header().flags & crate::bytecode::frame_bank::LAZY_ARGUMENTS) != 0 {
            let needs_lazy_args = {
                let bc = self.current_bytecode();
                bc.binding_plan.arguments_slot == Some(slot)
                    || (!self.is_strict()
                        && bc.locals.get(slot).is_some_and(|local| local.parameter))
            };
            if needs_lazy_args {
                self.ensure_lazy_arguments_materialized();
                if let Some(upvalue) = self.local_upvalue_cell(slot) {
                    return upvalue.clone();
                }
            }
        }
        // Materialize `ColdFrame` (clearing `CLEAN_SIMPLE | EXEC_STATIC_ACTIVE`)
        // before `take_local_slot` mutates `local_init_mask`.
        let _ = self.cold_mut();
        let value = self.take_local_slot(slot);
        let meta = self
            .current_bytecode()
            .binding_meta(slot)
            .expect("exposed declaration metadata");
        let upvalue = crate::binding::BindingCell::with_metadata(meta, value);
        {
            let cold = self.cold_mut();
            if cold.local_upvalues.len() <= slot {
                cold.local_upvalues.resize_with(slot + 1, || None);
            }
            cold.local_upvalues[slot] = Some(upvalue.clone());
        }
        // Promotion links the compiler-selected own route exactly once. A
        // later read/write uses this slot's cell, never a name or value cache.
        if slot < 128
            && !self.has_global_binding_root()
            && upvalue.validates_initialized_mutable(&self.current_bytecode().locals[slot].name)
        {
            self.active.initialized_mutable_slots |= 1_u128 << slot;
            crate::diagnostics::count!(initialized_mutable_frame_routes);
        }
        if slot < u128::BITS as usize {
            self.active.authoritative_slots &= !(1_u128 << slot);
        }
        self.recompute_fast_local_masks();
        if !self.has_binding_scope()
            && (self.current_bytecode().binding_plan.scopes.len() > 1
                || self.runtime.binding_debug.forcing()
                || self.runtime.binding_debug.poisoning())
        {
            let ip = self.ip();
            let bc = self.current_bytecode();
            let scope = bc.binding_plan.pc_scopes.get(ip.saturating_sub(1)).copied();
            let debug_or_dynamic = self.runtime.binding_debug.forcing()
                || self.runtime.binding_debug.poisoning()
                || bc.has_dynamic_scope_tree();
            let in_reenterable_inner = scope.is_some_and(|mut id| {
                let scopes = &bc.binding_plan.scopes;
                loop {
                    if matches!(
                        scopes[id.0].kind,
                        crate::binding::ScopeKind::Block
                            | crate::binding::ScopeKind::Catch
                            | crate::binding::ScopeKind::Loop
                            | crate::binding::ScopeKind::ClassName
                    ) {
                        return true;
                    }
                    let Some(parent) = scopes[id.0].parent else {
                        return false;
                    };
                    id = parent;
                }
            });
            let statically_expected_cell = bc.binding_plan.cell_slots.binary_search(&slot).is_ok()
                || (!bc.locals[slot].compiler_temporary
                    && bc.locals[slot].name.starts_with("\0class_"))
                || bc
                    .binding_plan
                    .realm_lexical_slots
                    .get(slot)
                    .copied()
                    .unwrap_or(false)
                || (bc.global_scope && bc.locals[slot].hoisted);
            if debug_or_dynamic || in_reenterable_inner || !statically_expected_cell {
                self.set_binding_scope(scope);
            }
        }
        self.active.slow_flags |= crate::bytecode::vm::SLOW_AUTHORITY
            | if self.has_binding_scope() {
                crate::bytecode::vm::SLOW_SCOPES
            } else {
                0
            };
        #[cfg(debug_assertions)]
        {
            self.active.authority_changed_in_segment = true;
        }
        crate::diagnostics::count!(binding_promotions);
        upvalue
    }

    pub(in crate::bytecode) fn captured_upvalues_for_function(
        &mut self,
        function_bytecode: &Bytecode,
        lexical_captures: &[(String, usize)],
    ) -> Vec<BindingCell> {
        self.captured_upvalues_for_function_with_override(function_bytecode, lexical_captures, None)
    }

    pub(in crate::bytecode) fn captured_upvalues_for_function_with_override(
        &mut self,
        function_bytecode: &Bytecode,
        _lexical_captures: &[(String, usize)],
        binding_override: Option<(&str, &BindingCell)>,
    ) -> Vec<BindingCell> {
        function_bytecode
            .locals
            .iter()
            // The producer and consumer must use exactly the same positional
            // upvalue classification. Hoisted locals and call-frame metadata
            // (`this`, `arguments`, new.target, ...) are seeded by call setup;
            // including one opportunistically when a same-named outer/global
            // binding exists shifts every later lexical upvalue.
            .filter(|local| local.is_received_upvalue())
            .enumerate()
            .filter_map(|(received, local)| {
                if local.name == "this"
                    && let Some(cell) = self.derived_this_cell()
                {
                    return Some(cell);
                }
                if let Some((name, upvalue)) = binding_override
                    && local.name == name
                {
                    return Some(upvalue.clone());
                }
                match function_bytecode.binding_plan.received[received] {
                    crate::bytecode::binding_captures::CaptureRoute::ParentLocal(slot) => {
                        if self.current_bytecode().is_global_scope()
                            && self.current_bytecode().local_is_body_hoist_only(slot.0)
                        {
                            return self.realm_binding_cell(&local.name);
                        }
                        let cell = self.ensure_upvalue_for_parent_slot(slot.0);
                        self.verify_binding_authority();
                        return Some(cell);
                    }
                    crate::bytecode::binding_captures::CaptureRoute::ParentUpvalue(index) => {
                        let slot = self.current_bytecode().received_upvalue_slots()[index];
                        let cell = self.ensure_upvalue_for_parent_slot(slot);
                        self.verify_binding_authority();
                        return Some(cell);
                    }
                    crate::bytecode::binding_captures::CaptureRoute::Named => {}
                }
                if let Some(upvalue) = self.module_import_cell(&local.name) {
                    return Some(upvalue);
                }
                if self.current_bytecode().is_global_scope() {
                    return self.realm_binding_cell(&local.name);
                }
                self.module_live_binding_cell(&local.name).or_else(|| {
                    (local.name == "this")
                        .then(|| self.derived_this_cell())
                        .flatten()
                })
            })
            .collect()
    }

    pub(in crate::bytecode) fn in_parameter_prologue(&self) -> bool {
        self.current_bytecode()
            .binding_plan
            .prologue_end
            .is_some_and(|end| self.ip() <= end)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn capture_moves_the_value_and_tdz_without_retaining_a_slot_copy() {
        for source in [
            "function f() { let value = 4; return () => value; } f;",
            "function f() { return () => value; let value = 4; } f;",
        ] {
            let Some(function) = (crate::eval(source).unwrap()).into_function() else {
                panic!("function");
            };
            let bytecode = function.bytecode.as_ref().unwrap();
            let slot = bytecode.local_slot("value").unwrap();
            let activation = crate::function::enter_indexed_activation(&function);
            let mut runtime = crate::context::RuntimeServices::for_realm(activation.realm());
            runtime.binding_debug.force = false;
            let mut vm = Vm::new_with_globals(bytecode, &mut runtime, activation);
            assert!(vm.local_upvalue_cell(slot).is_none());
            let Some(closure) = vm.run().unwrap().into_function() else {
                panic!("closure");
            };
            let cell = vm.local_upvalue_cell(slot).unwrap();
            assert!(cell.ptr_eq(&closure.upvalues[0]));
            assert!(vm.get_local(slot).is_none());
            assert_eq!(
                cell.is_initialized(),
                source.contains("let value = 4; return")
            );
        }
    }
}
