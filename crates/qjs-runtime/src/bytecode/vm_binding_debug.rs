//! Binding stress hooks never retain or mutate escaped storage. Force mode
//! exercises indexed cell routes through the existing VM; production paths
//! and their admission remain unchanged when the debug mode is off.
use super::vm::{FrameState, Vm};
use crate::binding::{BindingDebug, BindingKind, ScopeId, WritePolicy};

impl FrameState<'_> {
    #[inline]
    pub(super) fn force_binding_exposure(&mut self, debug: &BindingDebug, id: ScopeId) {
        if !debug.forcing() {
            return;
        }
        let owner = self.bytecode.clone();
        let mut current = Some(id);
        while let Some(id) = current {
            let descriptor = &owner.binding_plan.scopes[id.0];
            for binding in &descriptor.declarations {
                let meta = &owner.binding_plan.bindings[binding.0];
                let slot = meta.slot.0;
                let local = &owner.locals[slot];
                if meta.kind == BindingKind::Received
                    || local.compiler_temporary
                    || local.sloppy_global_fallback
                    || self.env.has_global_binding_root() && local.hoisted && !local.parameter
                {
                    continue;
                }
                self.ensure_upvalue_for_parent_slot(slot);
            }
            current = descriptor.parent;
        }
        self.set_binding_scope(Some(id));
        self.slow_flags |= super::vm::SLOW_SCOPES;
    }

    #[inline]
    pub(super) fn verify_binding_authority(&self, debug: &BindingDebug) {
        #[cfg(debug_assertions)]
        {
            let expected_store = self.authoritative_slots & self.bytecode.mutable_mask();
            let (expected_read, expected_assign) = if self.direct_eval_with_stack {
                (0, 0)
            } else {
                (
                    self.authoritative_slots & self.local_init_mask,
                    expected_store & self.local_init_mask,
                )
            };
            debug_assert_eq!(self.fast_store_locals, expected_store);
            debug_assert_eq!(self.fast_read_locals, expected_read);
            debug_assert_eq!(self.fast_assign_locals, expected_assign);
        }
        if !debug.verifying() {
            return;
        }
        for (slot, local) in self.bytecode.locals.iter().enumerate() {
            let Some(cell) = self.local_upvalue_cell(slot) else {
                continue;
            };
            assert!(
                !local.compiler_temporary,
                "temporary has a binding cell: {slot}"
            );
            assert!(
                !self.is_local_initialized(slot),
                "cell retains a slot copy: {} ({slot})",
                local.name
            );
            assert!(
                !self.slot_is_authoritative(slot),
                "cell and slot both authoritative: {}",
                local.name
            );
            if let Some(index) = self.bytecode.binding_plan.received_indices[slot]
                && let Some(source) = self.upvalues().get(index).or_else(|| {
                    self.direct_readonly_upvalue_owner
                        .as_ref()?
                        .upvalues
                        .get(index)
                })
            {
                assert!(
                    source.ptr_eq(cell),
                    "received order changed: {}",
                    local.name
                );
            }
            if local.is_received_upvalue()
                || cell.metadata().kind == BindingKind::ObjectStorage
                || self
                    .env
                    .realm_binding_cell(&local.name)
                    .is_some_and(|canonical| canonical.ptr_eq(cell))
                || self.env.has_module_import(&local.name)
                || self.env.entry_scope().is_some()
                || local.name == "this"
            {
                continue;
            }
            if let Some(meta) = self.bytecode.binding_meta(slot) {
                assert_eq!(cell.metadata().name, meta.name, "metadata name: {slot}");
                let semantic_policy = |policy| match policy {
                    WritePolicy::InitializedMutable => WritePolicy::Mutable,
                    other => other,
                };
                assert_eq!(
                    semantic_policy(cell.metadata().strict_write),
                    semantic_policy(meta.strict_write),
                    "metadata policy: {slot}"
                );
            }
        }
    }
}

impl<'a, F: crate::bytecode::vm::VmFrame<'a>> Vm<'a, '_, F> {
    #[inline]
    pub(super) fn force_binding_exposure(&mut self, id: ScopeId) {
        self.current
            .force_binding_exposure(&self.runtime.binding_debug, id);
    }

    #[inline]
    pub(super) fn verify_binding_authority(&self) {
        self.current
            .verify_binding_authority(&self.runtime.binding_debug);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Value;

    fn eval_with_policy(source: &str, force: bool) -> Result<Value, crate::RuntimeError> {
        let script = qjs_parser::parse_script(source).unwrap();
        let bytecode = super::super::compiler::compile_script(&script).unwrap();
        let mut root = crate::context::HostRoot::script();
        if let Some(global) = root.activation.realm().global_this() {
            crate::global::install_test262_host(&mut root.context(), &global);
        }
        let (mut runtime, activation) = root.into_parts();
        runtime.binding_debug = crate::binding::BindingDebug {
            verify: true,
            force,
            poison: true,
        };
        let mut vm = Vm::new(&bytecode, &mut runtime, activation)?;
        let value = vm.run()?;
        vm.drain_promise_jobs()?;
        Ok(value)
    }

    #[test]
    fn forced_exposure_keeps_nested_loop_bindings_and_rest_redeclarations() {
        for (source, expected) in [
            (
                "var p=function(){var t=0;for(let j=0;j<2;j++){var n=0;while(n++<2){if(this.q!==0.5)t+=j;}}return t;};p.call({q:1});",
                Value::Number(2.0),
            ),
            (
                "function f(c,...a){eval('var b=8;');var a=(b+a);return +a;}f('s');",
                Value::Number(8.0),
            ),
        ] {
            assert_eq!(eval_with_policy(source, true), Ok(expected), "{source}");
        }
    }

    #[test]
    fn verifier_uses_canonical_global_lexical_metadata_for_free_routes() {
        for source in [
            "const y=1;var f=eval('(function(){return y--;})');var err;try{f();}catch(e){err=e.name;}err+':'+y;",
            "const z=1;function f(){{let z=2;}return z--;}var err;try{f();}catch(e){err=e.name;}err+':'+z;",
        ] {
            assert_eq!(
                eval_with_policy(source, false),
                Ok(Value::String("TypeError:1".into())),
                "{source}"
            );
        }
    }

    #[test]
    fn forced_cells_and_recycled_poison_preserve_escaping_identity() {
        let Value::Function(function) =
            crate::eval("function f() { let value = 4; return () => value; } f;").unwrap()
        else {
            panic!("function");
        };
        let bytecode = function.bytecode.as_ref().unwrap();
        let slot = bytecode.local_slot("value").unwrap();
        let mut retained = Vec::new();
        let initial = crate::function::enter_indexed_activation(&function);
        let mut runtime = crate::context::RuntimeServices::for_realm(initial.realm());
        for force in [false, true, false, true] {
            let activation = crate::function::enter_indexed_activation(&function);
            runtime.binding_debug = crate::binding::BindingDebug {
                verify: true,
                force,
                poison: true,
            };
            let mut vm = Vm::new_with_globals(bytecode, &mut runtime, activation);
            vm.stop_at_prologue = true;
            assert!(matches!(
                vm.run_completion().unwrap(),
                super::super::vm_result::Completion::PrologueEnd
            ));
            vm.stop_at_prologue = false;
            let body_scope = vm.bytecode.binding_plan.pc_scopes[vm.ip];
            vm.force_binding_exposure(body_scope);
            assert_eq!(vm.local_upvalue_cell(slot).is_some(), force);
            let Value::Function(read) = vm.run().unwrap() else {
                panic!("reader");
            };
            let cell = vm.local_upvalue_cell(slot).unwrap().clone();
            assert!(cell.ptr_eq(&read.upvalues[0]));
            vm.verify_binding_authority();
            drop(vm);
            retained.push(cell);
        }
        for cell in retained {
            assert_eq!(cell.read(), Ok(Value::Number(4.0)));
        }
    }
}
