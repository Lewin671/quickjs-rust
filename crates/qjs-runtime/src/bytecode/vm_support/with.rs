//! With-aware opcodes use the ordered live scope resolver. Only the active
//! frame's own object regions live on its stack; functions retain ScopeLeases.
//! Explicit references are selected once and consumed without a fallback lookup.
use crate::bytecode::{
    reg_code::{RegCode, RegInst, RegOp},
    util::typeof_value,
    vm::Vm,
};
use crate::{RuntimeError, Value, binding::ResolvedReference, object::boxed_primitive};

impl Vm<'_, '_> {
    pub(in crate::bytecode) fn run_with_op(
        &mut self,
        inst: RegInst,
        reg_code: &RegCode,
    ) -> Result<(), RuntimeError> {
        match inst.op {
            RegOp::EnterWith => {
                let value = self.take_reg(inst.a);
                let result: Result<Value, RuntimeError> = match value.into_owned() {
                    crate::ValueOwned::Null | crate::ValueOwned::Undefined => Err(RuntimeError {
                        thrown: None,
                        message: "TypeError: cannot convert null or undefined to object".to_owned(),
                    }),
                    value @ (crate::ValueOwned::String(_)
                    | crate::ValueOwned::Number(_)
                    | crate::ValueOwned::BigInt(_)
                    | crate::ValueOwned::Boolean(_)) => {
                        let env = self.context();
                        Ok(boxed_primitive(value.into_value(), &env)
                            .expect("primitive value should box to object"))
                    }
                    other => {
                        let other = other.into_value();
                        Ok(other)
                    }
                };
                if let Some(object) = self.handle_runtime_result(result)? {
                    self.cold_mut().with_stack.push(object);
                    #[cfg(debug_assertions)]
                    {
                        self.active.authority_changed_in_segment = true;
                    }
                }
            }
            RegOp::ExitWith => {
                if let Some(cold) = self.cold_opt_mut() {
                    cold.with_stack.pop();
                }
            }
            RegOp::LoadIdentWith => {
                let site = &reg_code.with_sites[inst.imm as usize];
                let result = self.load_ident_with(&site.name, site.slot, site.is_strict);
                if let Some(value) = self.handle_runtime_result(result)? {
                    self.write_reg(inst.a, value);
                }
            }
            RegOp::ResolveIdentWith => {
                let site = &reg_code.with_sites[inst.imm as usize];
                let result = self.resolve_ident_with(&site.name, site.object_slot);
                self.handle_runtime_result(result)?;
            }
            RegOp::LoadResolvedIdentWith => {
                let site = &reg_code.with_sites[inst.imm as usize];
                let result = self.load_resolved_ident_with(
                    &site.name,
                    site.slot,
                    site.object_slot,
                    site.is_strict,
                );
                if let Some(value) = self.handle_runtime_result(result)? {
                    self.write_reg(inst.a, value);
                }
            }
            RegOp::StoreIdentWith => {
                let value = self.take_reg(inst.a);
                let site = &reg_code.with_sites[inst.imm as usize];
                let result = self.store_ident_with(&site.name, site.slot, site.is_strict, value);
                self.handle_runtime_result(result)?;
            }
            RegOp::StoreResolvedIdentWith => {
                let value = self.take_reg(inst.a);
                let site = &reg_code.with_sites[inst.imm as usize];
                let result = self.store_resolved_ident_with(
                    &site.name,
                    site.slot,
                    site.object_slot,
                    site.is_strict,
                    value,
                );
                self.handle_runtime_result(result)?;
            }
            RegOp::TypeofIdentWith => {
                let site = &reg_code.with_sites[inst.imm as usize];
                let result = self.typeof_ident_with(&site.name, site.slot);
                if let Some(value) = self.handle_runtime_result(result)? {
                    self.write_reg(inst.a, value);
                }
            }
            RegOp::DeleteIdentWith => {
                let site = &reg_code.with_sites[inst.imm as usize];
                let result = self.delete_ident_with_value(&site.name, site.slot);
                if let Some(deleted) = self.handle_runtime_result(result)? {
                    self.write_reg(inst.a, Value::boolean(deleted));
                }
            }
            _ => unreachable!("run_with_op received a non-with opcode"),
        }
        Ok(())
    }

    fn with_name_reference(
        &mut self,
        name: &str,
        strict: bool,
    ) -> Result<ResolvedReference, RuntimeError> {
        let scope = self.current_bytecode().binding_plan.pc_scopes[self.ip().saturating_sub(1)];
        self.select_binding_reference(name, strict, scope)
    }
    fn with_name_needs_live_lookup(&self, slot: Option<usize>) -> bool {
        self.current_bytecode().has_dynamic_scope_tree()
            || self.scope_cursor().is_some()
            || !self.with_stack().is_empty()
            || slot.is_none_or(|slot| {
                self.current_bytecode().locals[slot].sloppy_global_fallback
                    || self.slot_is_realm_binding(slot)
            })
    }
    pub(in crate::bytecode) fn load_ident_with(
        &mut self,
        name: &str,
        slot: Option<usize>,
        strict: bool,
    ) -> Result<Value, RuntimeError> {
        if !self.with_name_needs_live_lookup(slot) {
            return self.load_local(slot.expect("indexed binding"));
        }
        let reference = self.with_name_reference(name, strict)?;
        self.read_scope_binding(&reference)
    }
    pub(in crate::bytecode) fn store_ident_with(
        &mut self,
        name: &str,
        slot: Option<usize>,
        strict: bool,
        value: Value,
    ) -> Result<(), RuntimeError> {
        if !self.with_name_needs_live_lookup(slot) {
            return self.assign_local(slot.expect("indexed binding"), value);
        }
        let reference = self.with_name_reference(name, strict)?;
        self.assign_scope_binding(&reference, value, strict)
    }
    pub(in crate::bytecode) fn resolve_ident_with(
        &mut self,
        name: &str,
        object_slot: usize,
    ) -> Result<(), RuntimeError> {
        let reference = self.with_name_reference(name, self.execution_is_strict())?;
        let object = match &reference {
            ResolvedReference::Property {
                base,
                with_environment: true,
                ..
            } => base.clone(),
            _ => Value::undefined(),
        };
        self.store_local(object_slot, object)?;
        let lifetime = self.current_bytecode().binding_plan.references.explicit[object_slot]
            .expect("explicit reference lifetime");
        self.save_reference(object_slot, lifetime, reference);
        Ok(())
    }
    pub(in crate::bytecode) fn load_resolved_ident_with(
        &mut self,
        name: &str,
        _slot: Option<usize>,
        bank: usize,
        _strict: bool,
    ) -> Result<Value, RuntimeError> {
        let reference = self
            .cold()
            .and_then(|cold| cold.resolved_bindings.get(bank))
            .and_then(Option::as_ref)
            .cloned()
            .ok_or_else(|| missing_reference(name))?;
        self.read_scope_binding(&reference)
    }
    pub(in crate::bytecode) fn store_resolved_ident_with(
        &mut self,
        name: &str,
        _slot: Option<usize>,
        bank: usize,
        strict: bool,
        value: Value,
    ) -> Result<(), RuntimeError> {
        let reference = self
            .cold_opt_mut()
            .and_then(|cold| cold.resolved_bindings.get_mut(bank))
            .and_then(Option::take)
            .ok_or_else(|| missing_reference(name))?;
        self.assign_scope_binding(&reference, value, strict)
    }
    pub(in crate::bytecode) fn typeof_ident_with(
        &mut self,
        name: &str,
        slot: Option<usize>,
    ) -> Result<Value, RuntimeError> {
        if !self.with_name_needs_live_lookup(slot) {
            return self
                .load_local(slot.expect("indexed binding"))
                .map(|value| Value::string(typeof_value(value)));
        }
        let reference = self.with_name_reference(name, false)?;
        if matches!(&reference, ResolvedReference::Unresolvable)
            || matches!(&reference, ResolvedReference::Global(global) if !global.is_bound())
        {
            return Ok(Value::string("undefined".into()));
        }
        self.read_scope_binding(&reference)
            .map(|value| Value::string(typeof_value(value)))
    }
    fn delete_ident_with_value(
        &mut self,
        name: &str,
        slot: Option<usize>,
    ) -> Result<bool, RuntimeError> {
        if self.with_name_needs_live_lookup(slot) {
            let reference = self.with_name_reference(name, false)?;
            self.with_context(|env| reference.delete(env))
        } else {
            Ok(false)
        }
    }
}
fn missing_reference(name: &str) -> RuntimeError {
    RuntimeError {
        thrown: None,
        message: format!("bytecode reference for `{name}` was not selected"),
    }
}
