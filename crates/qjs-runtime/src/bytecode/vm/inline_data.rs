//! Callback-free inline register, numeric, and IC fast paths for `Vm::dispatch`.

use super::*;
use crate::bytecode::global_binding_cache::GlobalBindingCache;
use crate::bytecode::reg_code::{NamedGetSite, NamedSetSite};

impl<'a, F: VmFrame<'a>> Vm<'a, '_, F> {
    #[inline(always)]
    fn fast_global_guards(&self) -> bool {
        self.current.binding_scope.is_none()
            && self.current.active_reference_count == 0
            && !self.current.direct_eval_with_stack
            && self.current.env.scope_cursor().is_none()
            && !self.current.env.has_module_imports()
    }

    #[cfg_attr(debug_assertions, inline(never))]
    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(super) fn try_fast_load_global(&mut self, dst: u16, cache: &GlobalBindingCache) -> bool {
        if !self.fast_global_guards() {
            return false;
        }
        if !self.current.env.has_global_binding_root() {
            if cache.sloppy_fallback_slot != NO_REG
                && self
                    .current
                    .is_local_initialized(cache.sloppy_fallback_slot as usize)
            {
                return false;
            }
            if cache.has_global_hoist_slot {
                return false;
            }
        }
        if let Some(value) = cache.try_load(&self.current.realm) {
            self.current.write_reg(dst, value);
            return true;
        }
        false
    }

    #[cfg_attr(debug_assertions, inline(never))]
    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(super) fn try_fast_store_global_strict(
        &mut self,
        src_reg: u16,
        cache: &GlobalBindingCache,
    ) -> bool {
        if !self.fast_global_guards() {
            return false;
        }
        cache.try_store(&mut self.current, src_reg, cache.mirror_slot)
    }

    #[cfg_attr(debug_assertions, inline(never))]
    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(super) fn try_fast_store_global_sloppy(
        &mut self,
        slot: u16,
        src_reg: u16,
        cache: &GlobalBindingCache,
    ) -> bool {
        if !self.fast_global_guards() {
            return false;
        }
        cache.try_store(&mut self.current, src_reg, slot)
    }

    #[cfg_attr(debug_assertions, inline(never))]
    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(super) fn try_fast_store_local_or_global_sloppy(
        &mut self,
        slot: u16,
        src_reg: u16,
        cache: &GlobalBindingCache,
    ) -> bool {
        if !self.fast_global_guards()
            || cache.sloppy_fallback_slot != slot
            || self.current.is_local_initialized(slot as usize)
        {
            return false;
        }
        cache.try_store(&mut self.current, src_reg, NO_REG)
    }
    #[cfg_attr(debug_assertions, inline(never))]
    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(super) fn try_private_load(&mut self, dst: u16, slot: usize) -> bool {
        if slot < 128 && (self.current.fast_read_locals & (1_u128 << slot)) != 0 {
            let value = crate::bytecode::vm_bindings::clone_local_value(&self.current.regs[slot]);
            self.current.write_reg(dst, value);
            crate::diagnostics::count!(authoritative_load_local_hits);
            return true;
        }
        false
    }

    #[cfg_attr(debug_assertions, inline(never))]
    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(super) fn try_private_store(&mut self, slot: usize, src: u16, assign: bool) -> bool {
        if assign {
            if slot < 128 && (self.current.fast_assign_locals & (1_u128 << slot)) != 0 {
                let value = self.current.take_reg(src);
                crate::bytecode::frame_bank::store_slot(&mut self.current.regs[slot], value);
                crate::diagnostics::count!(authoritative_assign_local_hits);
                return true;
            }
        } else if slot < 128 && (self.current.fast_store_locals & (1_u128 << slot)) != 0 {
            let value = self.current.take_reg(src);
            self.current.set_local(slot, value);
            crate::diagnostics::count!(authoritative_store_local_hits);
            return true;
        }
        false
    }

    #[cfg_attr(debug_assertions, inline(never))]
    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(super) fn try_number_binary(
        &mut self,
        dst: u16,
        left_reg: u16,
        right_reg: u16,
        op: qjs_ast::BinaryOp,
    ) -> bool {
        if let (Value::Number(left), Value::Number(right)) = (
            self.current.peek_reg(left_reg),
            self.current.peek_reg(right_reg),
        ) && let Some(value) =
            crate::bytecode::vm_props::fast_number_binary_numbers(*left, op, *right)
        {
            self.current.regs[right_reg as usize] = Value::Undefined;
            if dst != left_reg {
                self.current.regs[left_reg as usize] = Value::Undefined;
            }
            self.current.write_reg(dst, value);
            return true;
        }
        false
    }

    #[cfg_attr(debug_assertions, inline(never))]
    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(super) fn try_number_compare(
        &mut self,
        dst: u16,
        left_reg: u16,
        right_reg: u16,
        op: qjs_ast::BinaryOp,
    ) -> Option<bool> {
        let (Value::Number(left), Value::Number(right)) = (
            self.current.peek_reg(left_reg),
            self.current.peek_reg(right_reg),
        ) else {
            return None;
        };
        let cond = eval_number_compare(*left, *right, op)?;
        self.current.regs[right_reg as usize] = Value::Undefined;
        if dst != left_reg {
            self.current.regs[left_reg as usize] = Value::Undefined;
        }
        self.current.write_reg(dst, Value::Boolean(cond));
        Some(cond)
    }

    #[cfg_attr(debug_assertions, inline(never))]
    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(super) fn try_update_local_number(&mut self, slot: usize, op: qjs_ast::UpdateOp) -> bool {
        if slot < 128
            && (self.current.fast_assign_locals & (1_u128 << slot)) != 0
            && let Value::Number(number) = &mut self.current.regs[slot]
        {
            match op {
                qjs_ast::UpdateOp::Increment => *number += 1.0,
                qjs_ast::UpdateOp::Decrement => *number -= 1.0,
            }
            return true;
        }
        false
    }

    #[cfg_attr(debug_assertions, inline(never))]
    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(super) fn try_compare_locals_numbers(
        &self,
        lhs_slot: usize,
        rhs_slot: usize,
        op: qjs_ast::BinaryOp,
    ) -> Option<bool> {
        debug_assert!(lhs_slot < 128 && rhs_slot < 128);
        let mask = (1_u128 << lhs_slot) | (1_u128 << rhs_slot);
        if (self.current.fast_read_locals & mask) != mask {
            return None;
        }
        let (Value::Number(left), Value::Number(right)) =
            (&self.current.regs[lhs_slot], &self.current.regs[rhs_slot])
        else {
            return None;
        };
        eval_number_compare(*left, *right, op)
    }

    #[cfg_attr(debug_assertions, inline(never))]
    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(super) fn try_compare_local_const_numbers(
        &self,
        constants: &[Value],
        lhs_slot: usize,
        const_idx: usize,
        op: qjs_ast::BinaryOp,
    ) -> Option<bool> {
        debug_assert!(lhs_slot < 128);
        if (self.current.fast_read_locals & (1_u128 << lhs_slot)) == 0 {
            return None;
        }
        let (Value::Number(left), Some(Value::Number(right))) =
            (&self.current.regs[lhs_slot], constants.get(const_idx))
        else {
            return None;
        };
        eval_number_compare(*left, *right, op)
    }

    #[cfg_attr(debug_assertions, inline(never))]
    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(super) fn try_number_unary(&mut self, dst: u16, src: u16, op: qjs_ast::UnaryOp) -> bool {
        if let Some(value) =
            crate::bytecode::vm_props::fast_number_unary(op, self.current.peek_reg(src))
        {
            if dst != src {
                let _ = self.current.take_reg(src);
            }
            self.current.write_reg(dst, value);
            return true;
        }
        false
    }

    #[cfg_attr(debug_assertions, inline(never))]
    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(super) fn try_constant(&mut self, constants: &[Value], dst: u16, index: usize) -> bool {
        if let Some(value) = constants.get(index) {
            let cloned = crate::bytecode::vm_bindings::clone_local_value(value);
            self.current.write_reg(dst, cloned);
            return true;
        }
        false
    }

    #[cfg_attr(debug_assertions, inline(never))]
    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(super) fn inline_dup(&mut self, dst: u16, src: u16) {
        let value = crate::bytecode::vm_bindings::clone_local_value(self.current.peek_reg(src));
        self.current.write_reg(dst, value);
    }

    #[cfg_attr(debug_assertions, inline(never))]
    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(super) fn try_fast_get_named(
        &mut self,
        dst: u16,
        obj_reg: u16,
        site: &NamedGetSite,
    ) -> bool {
        if obj_reg == NO_REG {
            let Some(slot) = site.cache.local_slot() else {
                return false;
            };
            if slot >= 128 || (self.current.fast_read_locals & (1_u128 << slot)) == 0 {
                return false;
            }
            let object = &self.current.regs[slot];
            if let Some(value) = object.unconditional_named_hook(&site.key) {
                self.current.write_reg(dst, value);
                return true;
            }
            if let Value::Object(receiver) = object
                && !receiver.is_typed_array_exotic()
                && let Some(value) = site.cache.get(receiver)
            {
                self.current.write_reg(dst, value);
                return true;
            }
            return false;
        }
        let object = self.current.peek_reg(obj_reg);
        if let Some(value) = object.unconditional_named_hook(&site.key) {
            if dst != obj_reg {
                let _ = self.current.take_reg(obj_reg);
            }
            self.current.write_reg(dst, value);
            return true;
        }
        if let Value::Object(receiver) = object
            && !receiver.is_typed_array_exotic()
            && let Some(value) = site.cache.get(receiver)
        {
            if dst != obj_reg {
                let _ = self.current.take_reg(obj_reg);
            }
            self.current.write_reg(dst, value);
            return true;
        }
        false
    }

    #[cfg_attr(debug_assertions, inline(never))]
    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(super) fn try_fast_set_named(
        &mut self,
        dst: u16,
        obj_reg: u16,
        val_reg: u16,
        site: &NamedSetSite,
    ) -> bool {
        let object = self.current.peek_reg(obj_reg);
        if !self.is_global_object(object)
            && let Some(receiver) = object.as_ordinary_object()
            && let Some(OwnDataPropertyWrite::Written) = site
                .cache
                .as_ref()
                .and_then(|cache| cache.write(receiver, &site.key, self.current.peek_reg(val_reg)))
        {
            let value = self.current.take_reg(val_reg);
            if dst != obj_reg {
                let _ = self.current.take_reg(obj_reg);
            }
            self.current.write_reg(dst, value);
            return true;
        }
        false
    }

    #[cfg_attr(debug_assertions, inline(never))]
    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(super) fn try_fast_get_index(
        &mut self,
        dst: u16,
        obj_reg: u16,
        local_slot_reg: u16,
        index: usize,
    ) -> bool {
        if index >= crate::value::MAX_DENSE_STORAGE_LENGTH {
            return false;
        }
        if local_slot_reg != NO_REG {
            let slot = local_slot_reg as usize;
            if slot >= 128 || (self.current.fast_read_locals & (1_u128 << slot)) == 0 {
                return false;
            }
            let value = match &self.current.regs[slot] {
                Value::Array(elements) => elements.direct_dense_index_value(index),
                Value::Object(object) if crate::typed_array::is_typed_array_object(object) => {
                    Some(crate::typed_array::integer_indexed_value(object, index))
                }
                _ => None,
            };
            if let Some(value) = value {
                self.current.write_reg(dst, value);
                return true;
            }
            return false;
        }
        let value = match self.current.peek_reg(obj_reg) {
            Value::Array(elements) => elements.direct_dense_index_value(index),
            Value::Object(object) if crate::typed_array::is_typed_array_object(object) => {
                Some(crate::typed_array::integer_indexed_value(object, index))
            }
            _ => None,
        };
        if let Some(value) = value {
            if dst != obj_reg {
                let _ = self.current.take_reg(obj_reg);
            }
            self.current.write_reg(dst, value);
            return true;
        }
        false
    }

    #[cfg_attr(debug_assertions, inline(never))]
    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(super) fn try_fast_get_prop(&mut self, dst: u16, obj_reg: u16, key_reg: u16) -> bool {
        let Value::Number(number) = self.current.peek_reg(key_reg) else {
            return false;
        };
        let Some(index) = array_index_from_number(*number) else {
            return false;
        };
        if index >= crate::value::MAX_DENSE_STORAGE_LENGTH {
            return false;
        }
        let value = match self.current.peek_reg(obj_reg) {
            Value::Array(elements) => elements.direct_dense_index_value(index),
            Value::Object(object) if crate::typed_array::is_typed_array_object(object) => {
                Some(crate::typed_array::integer_indexed_value(object, index))
            }
            _ => None,
        };
        if let Some(value) = value {
            self.current.regs[key_reg as usize] = Value::Undefined;
            if dst != obj_reg {
                let _ = self.current.take_reg(obj_reg);
            }
            self.current.write_reg(dst, value);
            return true;
        }
        false
    }

    #[cfg_attr(debug_assertions, inline(never))]
    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(super) fn inline_return(
        &mut self,
        reg: u16,
    ) -> Result<Option<crate::bytecode::frame_stack::FrameExit>, RuntimeError> {
        Ok(self.op_return(reg)?.map(|value| {
            crate::bytecode::frame_stack::FrameExit::Completed(
                crate::bytecode::vm_result::Completion::Return(value),
            )
        }))
    }

    #[cfg(debug_assertions)]
    #[inline(never)]
    pub(super) fn verify_dispatch_interval<const SLOW: bool>(
        &self,
        authority_at_entry: u128,
        pc: usize,
        code: &[RegInst],
    ) {
        if SLOW
            && !matches!(code.get(pc), Some(inst) if inst.op == RegOp::BindingBoundary)
            && let Some(active) = self.current.binding_scope
            && let Some(expected) = self.current.bytecode.binding_plan.pc_scopes.get(pc)
        {
            debug_assert_eq!(active, *expected, "missing binding checkpoint at pc {pc}");
        }
        debug_assert!(
            SLOW || (self.current.binding_scope.is_none()
                && !self.current.reference_hooks
                && self.current.authoritative_slots == authority_at_entry),
            "the fast dispatch loop outlived a slow-path change"
        );
    }
}

#[inline(always)]
fn eval_number_compare(l: f64, r: f64, op: qjs_ast::BinaryOp) -> Option<bool> {
    Some(match op {
        qjs_ast::BinaryOp::Lt => l < r,
        qjs_ast::BinaryOp::Le => l <= r,
        qjs_ast::BinaryOp::Gt => l > r,
        qjs_ast::BinaryOp::Ge => l >= r,
        qjs_ast::BinaryOp::Eq | qjs_ast::BinaryOp::StrictEq => l == r,
        qjs_ast::BinaryOp::Ne | qjs_ast::BinaryOp::StrictNe => l != r,
        _ => return None,
    })
}

#[cfg(all(test, debug_assertions))]
mod tests {
    use super::*;

    #[test]
    #[should_panic(expected = "missing binding checkpoint")]
    fn dispatch_verifier_rejects_a_scope_transfer_without_a_checkpoint() {
        let script = qjs_parser::parse_script("let a=1; {let b=2; b;}").unwrap();
        let bytecode = crate::bytecode::compile_script(&script).unwrap();
        let (mut runtime, activation) = crate::context::HostRoot::script().into_parts();
        let mut vm = Vm::new(&bytecode, &mut runtime, activation).unwrap();
        let pc = bytecode
            .binding_plan
            .pc_scopes
            .iter()
            .enumerate()
            .find(|(pc, scope)| {
                scope.0 != 0 && bytecode.reg_code.insts[*pc].op != RegOp::BindingBoundary
            })
            .map(|(pc, _)| pc)
            .expect("nested binding scope");
        vm.current.binding_scope = Some(crate::binding::ScopeId(0));
        vm.verify_dispatch_interval::<true>(
            vm.current.authoritative_slots,
            pc,
            &bytecode.reg_code.insts,
        );
    }
}
