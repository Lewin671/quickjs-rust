//! Callback-free inline register, numeric, and IC fast paths for `Vm::dispatch`.

use super::*;
use crate::bytecode::global_binding_cache::GlobalBindingCache;
use crate::bytecode::reg_code::{NamedGetSite, NamedSetSite};

impl<'a, F: VmFrame<'a>> Vm<'a, '_, F> {
    #[inline(always)]
    fn fast_global_guards(&self) -> bool {
        !self.current.has_binding_scope()
            && self.current.active_reference_count == 0
            && !self.current.direct_eval_with_stack
            && self.current.env.scope_cursor().is_none()
            && !self.current.env.has_module_imports()
    }

    #[inline(always)]
    pub(in crate::bytecode) fn can_fast_read_global(&self, cache: &GlobalBindingCache) -> bool {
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
        true
    }

    #[cfg_attr(debug_assertions, inline(never))]
    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(super) fn try_fast_load_global(&mut self, dst: u16, cache: &GlobalBindingCache) -> bool {
        if !self.can_fast_read_global(cache) {
            return false;
        }
        if let Some(value) = cache.try_load(self.current.realm()) {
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
    pub(super) fn try_fast_update_global(
        &mut self,
        kind: u8,
        slot: u16,
        op: qjs_ast::UpdateOp,
        cache: &GlobalBindingCache,
    ) -> bool {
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
        let mirror_slot = match kind {
            0 => cache.mirror_slot,
            1 => slot,
            _ => {
                if cache.sloppy_fallback_slot != slot
                    || self.current.is_local_initialized(slot as usize)
                {
                    return false;
                }
                NO_REG
            }
        };
        cache.try_update_number(&mut self.current, op, mirror_slot)
    }
    #[cfg_attr(debug_assertions, inline(never))]
    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(super) fn try_private_load(&mut self, dst: u16, slot: usize) -> bool {
        if slot < 128 {
            let bit = 1_u128 << slot;
            if (self.current.fast_read_locals & bit) != 0 {
                let value =
                    crate::bytecode::vm_bindings::clone_local_value(&self.current.regs[slot]);
                self.current.write_reg(dst, value);
                crate::diagnostics::count!(authoritative_load_local_hits);
                return true;
            }
            return self.try_captured_cell_load(dst, slot);
        }
        false
    }

    #[inline(never)]
    fn try_captured_cell_load(&mut self, dst: u16, slot: usize) -> bool {
        if self.current.env.has_global_binding_root()
            && self.fast_global_guards()
            && let Some(Some(cache)) = self.current.bytecode.reg_code.local_global_caches.get(slot)
            && let Some(value) = cache.try_load(self.current.realm())
        {
            self.current.write_reg(dst, value);
            return true;
        }
        let bit = 1_u128 << slot;
        if !self.current.direct_eval_with_stack {
            if (self.current.indexed_cell_slots() & bit) != 0 {
                if let Some(cell) = self.current.local_upvalue_cell(slot)
                    && let Some(value) =
                        cell.with_value(crate::bytecode::vm_bindings::clone_local_value)
                {
                    crate::diagnostics::count!(indexed_cell_reads);
                    self.current.write_reg(dst, value);
                    return true;
                }
            } else if !self.current.has_binding_scope()
                && !self.current.bytecode.contains_direct_eval()
                && self.current.env.scope_cursor().is_none()
            {
                if (self.current.initialized_mutable_slots & bit) != 0
                    || self.current.direct_readonly_upvalue_owner.is_some()
                    || ((self.current.realm_binding_slots & bit) != 0
                        && self.current.realm().binding_cells().generation()
                            == self.current.realm_binding_generation)
                {
                    if let Some(cell) = self.current.local_upvalue_cell(slot)
                        && let Some(value) =
                            cell.with_value(crate::bytecode::vm_bindings::clone_local_value)
                    {
                        self.current.write_reg(dst, value);
                        return true;
                    }
                } else if !self.current.env.has_global_binding_root()
                    && !self.current.bytecode.is_direct_eval_code()
                    && let Some(cell) = self.current.local_upvalue_cell(slot)
                    && let Some(local) = self.current.bytecode.locals.get(slot)
                    && !local.sloppy_global_fallback
                    && local.name != "this"
                    && let Some(value) =
                        cell.with_value(crate::bytecode::vm_bindings::clone_local_value)
                {
                    self.current.write_reg(dst, value);
                    return true;
                }
            }
        }
        false
    }

    #[cfg_attr(debug_assertions, inline(never))]
    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(super) fn try_private_store(&mut self, slot: usize, src: u16, assign: bool) -> bool {
        if slot >= 128 {
            return false;
        }
        let bit = 1_u128 << slot;
        if assign {
            if (self.current.fast_assign_locals & bit) != 0 {
                let value = self.current.take_reg(src);
                crate::bytecode::frame_bank::store_slot(&mut self.current.regs[slot], value);
                crate::diagnostics::count!(authoritative_assign_local_hits);
                return true;
            }
            return self.try_captured_cell_assign(slot, src);
        }
        if (self.current.fast_store_locals & bit) != 0 {
            let value = self.current.take_reg(src);
            self.current.set_local(slot, value);
            crate::diagnostics::count!(authoritative_store_local_hits);
            return true;
        }
        self.try_store_local_global_cache(slot, src)
    }

    #[inline(never)]
    fn try_store_local_global_cache(&mut self, slot: usize, src: u16) -> bool {
        if self.current.env.has_global_binding_root()
            && self.fast_global_guards()
            && self
                .current
                .bytecode
                .reg_code
                .local_global_caches
                .get(slot)
                .is_some_and(Option::is_some)
        {
            let value = std::mem::replace(&mut self.current.regs[src as usize], Value::Undefined);
            let cache = self.current.bytecode.reg_code.local_global_caches[slot]
                .as_ref()
                .expect("verified local global cache");
            match cache.try_store_in_realm(self.current.realm(), value) {
                Ok(()) => return true,
                Err(restored) => {
                    self.current.regs[src as usize] = restored;
                }
            }
        }
        false
    }

    #[inline(never)]
    fn try_captured_cell_assign(&mut self, slot: usize, src: u16) -> bool {
        if self.try_store_local_global_cache(slot, src) {
            return true;
        }
        let bit = 1_u128 << slot;
        if !self.current.direct_eval_with_stack
            && !self.current.has_binding_scope()
            && self.current.env.scope_cursor().is_none()
        {
            if (self.current.initialized_mutable_slots & bit) != 0 {
                let frame = &mut *self.current;
                let value = std::mem::replace(&mut frame.regs[src as usize], Value::Undefined);
                if let Some(cell) = frame.local_upvalue_cell(slot) {
                    cell.replace_initialized_mutable(value);
                    return true;
                }
                frame.regs[src as usize] = value;
            } else if !self.current.bytecode.contains_direct_eval()
                && !self.current.env.has_global_binding_root()
                && !self.current.env.has_module_imports()
                && !self.current.bytecode.is_direct_eval_code()
            {
                let frame = &mut *self.current;
                let value = std::mem::replace(&mut frame.regs[src as usize], Value::Undefined);
                if let Some(cell) = frame.local_upvalue_cell(slot) {
                    match cell.try_replace_initialized_lexical(value) {
                        Ok(()) => return true,
                        Err(restored) => {
                            frame.regs[src as usize] = restored;
                        }
                    }
                } else {
                    frame.regs[src as usize] = value;
                }
            }
        }
        false
    }

    #[cfg_attr(debug_assertions, inline(never))]
    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(super) fn try_store_const_local(
        &mut self,
        constants: &[Value],
        slot: usize,
        const_idx: usize,
        assign: bool,
    ) -> bool {
        debug_assert!(slot < 128);
        let bit = 1_u128 << slot;
        if assign {
            if (self.current.fast_assign_locals & bit) != 0
                && let Some(constant) = constants.get(const_idx)
            {
                let value = crate::bytecode::vm_bindings::clone_local_value(constant);
                crate::bytecode::frame_bank::store_slot(&mut self.current.regs[slot], value);
                crate::diagnostics::count!(authoritative_assign_local_hits);
                return true;
            }
            return self.try_store_const_captured_cell(constants, slot, const_idx);
        }
        if (self.current.fast_store_locals & bit) != 0
            && let Some(constant) = constants.get(const_idx)
        {
            let value = crate::bytecode::vm_bindings::clone_local_value(constant);
            self.current.set_local(slot, value);
            crate::diagnostics::count!(authoritative_store_local_hits);
            return true;
        }
        self.try_store_const_local_global_cache(constants, slot, const_idx)
    }

    #[inline(never)]
    fn try_store_const_local_global_cache(
        &mut self,
        constants: &[Value],
        slot: usize,
        const_idx: usize,
    ) -> bool {
        if self.current.env.has_global_binding_root()
            && self.fast_global_guards()
            && let Some(Some(cache)) = self.current.bytecode.reg_code.local_global_caches.get(slot)
            && let Some(constant) = constants.get(const_idx)
        {
            let value = crate::bytecode::vm_bindings::clone_local_value(constant);
            return cache
                .try_store_in_realm(self.current.realm(), value)
                .is_ok();
        }
        false
    }

    #[inline(never)]
    fn try_store_const_captured_cell(
        &mut self,
        constants: &[Value],
        slot: usize,
        const_idx: usize,
    ) -> bool {
        if self.try_store_const_local_global_cache(constants, slot, const_idx) {
            return true;
        }
        let bit = 1_u128 << slot;
        if !self.current.direct_eval_with_stack
            && !self.current.has_binding_scope()
            && self.current.env.scope_cursor().is_none()
            && let Some(constant) = constants.get(const_idx)
        {
            if (self.current.initialized_mutable_slots & bit) != 0 {
                if let Some(cell) = self.current.local_upvalue_cell(slot) {
                    let value = crate::bytecode::vm_bindings::clone_local_value(constant);
                    cell.replace_initialized_mutable(value);
                    return true;
                }
            } else if !self.current.bytecode.contains_direct_eval()
                && !self.current.env.has_global_binding_root()
                && !self.current.env.has_module_imports()
                && !self.current.bytecode.is_direct_eval_code()
                && let Some(cell) = self.current.local_upvalue_cell(slot)
            {
                let value = crate::bytecode::vm_bindings::clone_local_value(constant);
                if cell.try_replace_initialized_lexical(value).is_ok() {
                    return true;
                }
            }
        }
        false
    }

    #[inline(never)]
    fn try_read_captured_number(&self, slot: usize) -> Option<f64> {
        if self.current.env.has_global_binding_root()
            && self.fast_global_guards()
            && let Some(Some(cache)) = self.current.bytecode.reg_code.local_global_caches.get(slot)
            && let Some(number) = cache.try_load_number(self.current.realm())
        {
            return Some(number);
        }
        let bit = 1_u128 << slot;
        if !self.current.direct_eval_with_stack {
            if (self.current.indexed_cell_slots() & bit) != 0 {
                return self
                    .current
                    .local_upvalue_cell(slot)
                    .and_then(|cell| cell.number_if_active_object_route());
            }
            if !self.current.has_binding_scope()
                && !self.current.bytecode.contains_direct_eval()
                && self.current.env.scope_cursor().is_none()
            {
                if (self.current.initialized_mutable_slots & bit) != 0
                    || self.current.direct_readonly_upvalue_owner.is_some()
                    || ((self.current.realm_binding_slots & bit) != 0
                        && self.current.realm().binding_cells().generation()
                            == self.current.realm_binding_generation)
                {
                    return self
                        .current
                        .local_upvalue_cell(slot)
                        .and_then(|cell| cell.number_if_active_object_route());
                }
                if !self.current.env.has_global_binding_root()
                    && !self.current.bytecode.is_direct_eval_code()
                    && let Some(cell) = self.current.local_upvalue_cell(slot)
                    && let Some(local) = self.current.bytecode.locals.get(slot)
                    && !local.sloppy_global_fallback
                    && local.name != "this"
                {
                    return cell.number_if_active_object_route();
                }
            }
        }
        None
    }

    #[inline(never)]
    fn try_assign_captured_value(&mut self, slot: usize, value: Value) -> bool {
        if self.current.env.has_global_binding_root()
            && self.fast_global_guards()
            && let Some(Some(cache)) = self.current.bytecode.reg_code.local_global_caches.get(slot)
        {
            return cache
                .try_store_in_realm(self.current.realm(), value)
                .is_ok();
        }
        let bit = 1_u128 << slot;
        if !self.current.direct_eval_with_stack
            && !self.current.has_binding_scope()
            && self.current.env.scope_cursor().is_none()
        {
            if (self.current.initialized_mutable_slots & bit) != 0 {
                if let Some(cell) = self.current.local_upvalue_cell(slot) {
                    cell.replace_initialized_mutable(value);
                    return true;
                }
            } else if !self.current.bytecode.contains_direct_eval()
                && !self.current.env.has_global_binding_root()
                && !self.current.env.has_module_imports()
                && !self.current.bytecode.is_direct_eval_code()
                && let Some(cell) = self.current.local_upvalue_cell(slot)
            {
                return cell.try_replace_initialized_lexical(value).is_ok();
            }
        }
        false
    }

    #[cfg_attr(debug_assertions, inline(never))]
    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(super) fn try_binary_locals(
        &mut self,
        dst: u16,
        lhs_slot: usize,
        rhs_slot: usize,
        op: qjs_ast::BinaryOp,
        assign_dst: bool,
    ) -> bool {
        debug_assert!(lhs_slot < 128 && rhs_slot < 128);
        let read_mask = (1_u128 << lhs_slot) | (1_u128 << rhs_slot);
        if (self.current.fast_read_locals & read_mask) == read_mask
            && (!assign_dst || (self.current.fast_assign_locals & (1_u128 << dst)) != 0)
        {
            let (Value::Number(left), Value::Number(right)) =
                (&self.current.regs[lhs_slot], &self.current.regs[rhs_slot])
            else {
                return false;
            };
            let Some(value) =
                crate::bytecode::vm_props::fast_number_binary_numbers(*left, op, *right)
            else {
                return false;
            };
            if assign_dst {
                crate::diagnostics::count!(authoritative_assign_local_hits);
            }
            self.current.write_reg(dst, value);
            return true;
        }
        self.try_binary_locals_slow(dst, lhs_slot, rhs_slot, op, assign_dst)
    }

    #[inline(never)]
    fn try_binary_locals_slow(
        &mut self,
        dst: u16,
        lhs_slot: usize,
        rhs_slot: usize,
        op: qjs_ast::BinaryOp,
        assign_dst: bool,
    ) -> bool {
        let left = if (self.current.fast_read_locals & (1_u128 << lhs_slot)) != 0 {
            let Value::Number(n) = self.current.regs[lhs_slot] else {
                return false;
            };
            n
        } else {
            let Some(n) = self.try_read_captured_number(lhs_slot) else {
                return false;
            };
            n
        };
        let right = if (self.current.fast_read_locals & (1_u128 << rhs_slot)) != 0 {
            let Value::Number(n) = self.current.regs[rhs_slot] else {
                return false;
            };
            n
        } else {
            let Some(n) = self.try_read_captured_number(rhs_slot) else {
                return false;
            };
            n
        };
        let Some(value) = crate::bytecode::vm_props::fast_number_binary_numbers(left, op, right)
        else {
            return false;
        };
        if assign_dst {
            if (self.current.fast_assign_locals & (1_u128 << dst)) == 0 {
                return self.try_assign_captured_value(dst as usize, value);
            }
            crate::diagnostics::count!(authoritative_assign_local_hits);
        }
        self.current.write_reg(dst, value);
        true
    }

    #[cfg_attr(debug_assertions, inline(never))]
    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(super) fn try_binary_local_const(
        &mut self,
        constants: &[Value],
        dst: u16,
        lhs_slot: usize,
        const_idx: usize,
        op: qjs_ast::BinaryOp,
        assign_dst: bool,
    ) -> bool {
        debug_assert!(lhs_slot < 128);
        if (self.current.fast_read_locals & (1_u128 << lhs_slot)) != 0
            && (!assign_dst || (self.current.fast_assign_locals & (1_u128 << dst)) != 0)
        {
            let (Value::Number(left), Some(Value::Number(right))) =
                (&self.current.regs[lhs_slot], constants.get(const_idx))
            else {
                return false;
            };
            let Some(value) =
                crate::bytecode::vm_props::fast_number_binary_numbers(*left, op, *right)
            else {
                return false;
            };
            if assign_dst {
                crate::diagnostics::count!(authoritative_assign_local_hits);
            }
            self.current.write_reg(dst, value);
            return true;
        }
        self.try_binary_local_const_slow(constants, dst, lhs_slot, const_idx, op, assign_dst)
    }

    #[inline(never)]
    fn try_binary_local_const_slow(
        &mut self,
        constants: &[Value],
        dst: u16,
        lhs_slot: usize,
        const_idx: usize,
        op: qjs_ast::BinaryOp,
        assign_dst: bool,
    ) -> bool {
        let Some(Value::Number(right)) = constants.get(const_idx) else {
            return false;
        };
        let left = if (self.current.fast_read_locals & (1_u128 << lhs_slot)) != 0 {
            let Value::Number(l) = self.current.regs[lhs_slot] else {
                return false;
            };
            l
        } else {
            let Some(l) = self.try_read_captured_number(lhs_slot) else {
                return false;
            };
            l
        };
        let Some(value) = crate::bytecode::vm_props::fast_number_binary_numbers(left, op, *right)
        else {
            return false;
        };
        if assign_dst {
            if (self.current.fast_assign_locals & (1_u128 << dst)) == 0 {
                return self.try_assign_captured_value(dst as usize, value);
            }
            crate::diagnostics::count!(authoritative_assign_local_hits);
        }
        self.current.write_reg(dst, value);
        true
    }

    #[allow(clippy::too_many_arguments)]
    #[inline(never)]
    pub(super) fn try_binary_global(
        &mut self,
        constants: &[Value],
        global_caches: &[GlobalBindingCache],
        dst: u16,
        lhs_idx: usize,
        rhs_idx: usize,
        rhs_kind: u8,
        op: qjs_ast::BinaryOp,
    ) -> bool {
        let lhs_cache = &global_caches[lhs_idx];
        if !self.can_fast_read_global(lhs_cache) {
            return false;
        }
        let Some(left) = lhs_cache.try_load_number(self.current.realm()) else {
            return false;
        };
        let right = match rhs_kind {
            0 => {
                let rhs_cache = &global_caches[rhs_idx];
                if !self.can_fast_read_global(rhs_cache) {
                    return false;
                }
                let Some(n) = rhs_cache.try_load_number(self.current.realm()) else {
                    return false;
                };
                n
            }
            1 => {
                if (self.current.fast_read_locals & (1_u128 << rhs_idx)) != 0 {
                    let Value::Number(n) = self.current.regs[rhs_idx] else {
                        return false;
                    };
                    n
                } else {
                    let Some(n) = self.try_read_captured_number(rhs_idx) else {
                        return false;
                    };
                    n
                }
            }
            _ => {
                let Some(Value::Number(n)) = constants.get(rhs_idx) else {
                    return false;
                };
                *n
            }
        };
        let Some(value) = crate::bytecode::vm_props::fast_number_binary_numbers(left, op, right)
        else {
            return false;
        };
        self.current.write_reg(dst, value);
        true
    }

    #[cfg_attr(debug_assertions, inline(never))]
    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(super) fn try_number_binary(
        &mut self,
        dst: u16,
        left_reg: u16,
        right_reg: u16,
        op: qjs_ast::BinaryOp,
        assign_dst: bool,
    ) -> bool {
        if let (Value::Number(left), Value::Number(right)) = (
            self.current.peek_reg(left_reg),
            self.current.peek_reg(right_reg),
        ) && let Some(value) =
            crate::bytecode::vm_props::fast_number_binary_numbers(*left, op, *right)
        {
            if assign_dst {
                if (self.current.fast_assign_locals & (1_u128 << dst)) == 0 {
                    if !self.try_assign_captured_value(dst as usize, value) {
                        return false;
                    }
                    self.current.regs[right_reg as usize] = Value::Undefined;
                    self.current.regs[left_reg as usize] = Value::Undefined;
                    return true;
                }
                crate::diagnostics::count!(authoritative_assign_local_hits);
            }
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
        if slot < 128 && (self.current.fast_assign_locals & (1_u128 << slot)) != 0 {
            if let Value::Number(number) = &mut self.current.regs[slot] {
                match op {
                    qjs_ast::UpdateOp::Increment => *number += 1.0,
                    qjs_ast::UpdateOp::Decrement => *number -= 1.0,
                }
                return true;
            }
            return false;
        }
        false
    }

    #[inline(never)]
    pub(super) fn try_update_captured_number(
        &mut self,
        slot: usize,
        op: qjs_ast::UpdateOp,
    ) -> bool {
        if self.current.env.has_global_binding_root()
            && self.fast_global_guards()
            && let Some(Some(cache)) = self.current.bytecode.reg_code.local_global_caches.get(slot)
            && cache.try_update_number_in_realm(self.current.realm(), op)
        {
            return true;
        }
        let bit = 1_u128 << slot;
        let delta = match op {
            qjs_ast::UpdateOp::Increment => 1.0,
            qjs_ast::UpdateOp::Decrement => -1.0,
        };
        if !self.current.direct_eval_with_stack
            && !self.current.has_binding_scope()
            && self.current.env.scope_cursor().is_none()
        {
            if (self.current.initialized_mutable_slots & bit) != 0 {
                if let Some(cell) = self.current.local_upvalue_cell(slot) {
                    return cell.try_update_initialized_mutable_number(delta);
                }
            } else if !self.current.bytecode.contains_direct_eval()
                && !self.current.env.has_global_binding_root()
                && !self.current.env.has_module_imports()
                && !self.current.bytecode.is_direct_eval_code()
                && let Some(cell) = self.current.local_upvalue_cell(slot)
            {
                return cell.try_update_lexical_number(delta);
            }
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
        if (self.current.fast_read_locals & mask) == mask {
            let (Value::Number(left), Value::Number(right)) =
                (&self.current.regs[lhs_slot], &self.current.regs[rhs_slot])
            else {
                return None;
            };
            return eval_number_compare(*left, *right, op);
        }
        self.try_compare_locals_numbers_slow(lhs_slot, rhs_slot, op)
    }

    #[inline(never)]
    fn try_compare_locals_numbers_slow(
        &self,
        lhs_slot: usize,
        rhs_slot: usize,
        op: qjs_ast::BinaryOp,
    ) -> Option<bool> {
        let left = if (self.current.fast_read_locals & (1_u128 << lhs_slot)) != 0 {
            let Value::Number(n) = self.current.regs[lhs_slot] else {
                return None;
            };
            n
        } else {
            self.try_read_captured_number(lhs_slot)?
        };
        let right = if (self.current.fast_read_locals & (1_u128 << rhs_slot)) != 0 {
            let Value::Number(n) = self.current.regs[rhs_slot] else {
                return None;
            };
            n
        } else {
            self.try_read_captured_number(rhs_slot)?
        };
        eval_number_compare(left, right, op)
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
        if (self.current.fast_read_locals & (1_u128 << lhs_slot)) != 0 {
            let (Value::Number(left), Some(Value::Number(right))) =
                (&self.current.regs[lhs_slot], constants.get(const_idx))
            else {
                return None;
            };
            return eval_number_compare(*left, *right, op);
        }
        self.try_compare_local_const_numbers_slow(constants, lhs_slot, const_idx, op)
    }

    #[inline(never)]
    fn try_compare_local_const_numbers_slow(
        &self,
        constants: &[Value],
        lhs_slot: usize,
        const_idx: usize,
        op: qjs_ast::BinaryOp,
    ) -> Option<bool> {
        let Some(Value::Number(right)) = constants.get(const_idx) else {
            return None;
        };
        let left = self.try_read_captured_number(lhs_slot)?;
        eval_number_compare(left, *right, op)
    }

    #[inline(never)]
    pub(super) fn try_compare_global_const_numbers(
        &self,
        constants: &[Value],
        cache: &GlobalBindingCache,
        const_idx: usize,
        op: qjs_ast::BinaryOp,
    ) -> Option<bool> {
        if !self.can_fast_read_global(cache) {
            return None;
        }
        let Some(Value::Number(right)) = constants.get(const_idx) else {
            return None;
        };
        let left = cache.try_load_number(self.current.realm())?;
        eval_number_compare(left, *right, op)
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
            if let Some(value) =
                fast_get_named_from_value(self.current.realm(), &self.current.regs[slot], site)
            {
                self.current.write_reg(dst, value);
                return true;
            }
            return false;
        }
        if let Some(value) =
            fast_get_named_from_value(self.current.realm(), self.current.peek_reg(obj_reg), site)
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
    pub(super) fn try_fast_get_this_named(&mut self, dst: u16, site: &NamedGetSite) -> bool {
        if self.current.direct_eval_with_stack {
            return false;
        }
        let Some(receiver) = self.current.env.initialized_receiver() else {
            return false;
        };
        if let Some(value) = fast_get_named_from_value(self.current.realm(), receiver, site) {
            self.current.write_reg(dst, value);
            return true;
        }
        false
    }

    #[cfg_attr(debug_assertions, inline(never))]
    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(super) fn try_fast_get_this_method_named(&mut self, dst: u16, site: &NamedGetSite) -> bool {
        if self.current.direct_eval_with_stack {
            return false;
        }
        let Some(receiver) = self.current.env.initialized_receiver() else {
            return false;
        };
        if let Some(callee) = fast_get_named_from_value(self.current.realm(), receiver, site) {
            let recv_val = crate::bytecode::vm_bindings::clone_local_value(receiver);
            self.current.write_reg(dst, recv_val);
            self.current.write_reg(dst + 1, callee);
            return true;
        }
        false
    }

    #[cfg_attr(debug_assertions, inline(never))]
    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(super) fn try_fast_get_method_named(
        &mut self,
        dst: u16,
        recv_reg: u16,
        local_slot_reg: u16,
        site: &NamedGetSite,
    ) -> bool {
        if local_slot_reg != NO_REG {
            let slot = local_slot_reg as usize;
            if slot >= 128 || (self.current.fast_read_locals & (1_u128 << slot)) == 0 {
                return false;
            }
            if let Some(callee) =
                fast_get_named_from_value(self.current.realm(), &self.current.regs[slot], site)
            {
                let recv_val =
                    crate::bytecode::vm_bindings::clone_local_value(&self.current.regs[slot]);
                self.current.write_reg(dst, recv_val);
                self.current.write_reg(dst + 1, callee);
                return true;
            }
            return false;
        }
        if let Some(callee) =
            fast_get_named_from_value(self.current.realm(), self.current.peek_reg(recv_reg), site)
        {
            self.current.write_reg(dst, callee);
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
        flags: u8,
    ) -> bool {
        let Some(cache) = site.cache.as_ref() else {
            return false;
        };
        let discard = (flags & 0x80) != 0;
        if (flags & 0x0e) != 0 {
            return self.try_fast_set_named_fused(dst, obj_reg, val_reg, site, cache, flags);
        }
        let object = self.current.peek_reg(obj_reg);
        if self.is_global_object(object) {
            return false;
        }
        if discard && obj_reg < val_reg {
            let (head, tail) = self.current.regs.split_at_mut(val_reg as usize);
            let Some(receiver) = head[obj_reg as usize].as_ordinary_object() else {
                return false;
            };
            let value = std::mem::replace(&mut tail[0], Value::Undefined);
            match cache.write_owned(receiver, value) {
                Ok(OwnDataPropertyWrite::Written) => {
                    crate::bytecode::frame_bank::store_slot(
                        &mut head[obj_reg as usize],
                        Value::Undefined,
                    );
                    return true;
                }
                Ok(_) => unreachable!("write_owned only returns Written"),
                Err(restored) => {
                    tail[0] = restored;
                    return false;
                }
            }
        }
        if let Some(receiver) = object.as_ordinary_object()
            && let Some(OwnDataPropertyWrite::Written) =
                cache.write(receiver, &site.key, self.current.peek_reg(val_reg))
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

    #[inline(never)]
    fn try_fast_set_named_fused(
        &mut self,
        dst: u16,
        obj_reg: u16,
        val_reg: u16,
        site: &NamedSetSite,
        cache: &crate::bytecode::ir::NamedPropertyCache,
        flags: u8,
    ) -> bool {
        let obj_is_local = (flags & 0x02) != 0;
        let obj_is_this = (flags & 0x04) != 0;
        let val_is_local = (flags & 0x08) != 0;
        let discard = (flags & 0x80) != 0;
        if val_is_local
            && (val_reg >= 128 || (self.current.fast_read_locals & (1_u128 << val_reg)) == 0)
        {
            return false;
        }
        if obj_is_this {
            let frame = &mut *self.current;
            if frame.direct_eval_with_stack {
                return false;
            }
            let Some(receiver_val) = frame.env.initialized_receiver() else {
                return false;
            };
            let Some(receiver) = receiver_val.as_ordinary_object() else {
                return false;
            };
            if frame.env.realm().is_global_object(receiver) {
                return false;
            }
            if discard && !val_is_local {
                let value = std::mem::replace(&mut frame.regs[val_reg as usize], Value::Undefined);
                match cache.write_owned(receiver, value) {
                    Ok(OwnDataPropertyWrite::Written) => return true,
                    Ok(_) => unreachable!("write_owned only returns Written"),
                    Err(restored) => {
                        frame.regs[val_reg as usize] = restored;
                        return false;
                    }
                }
            }
            if let Some(OwnDataPropertyWrite::Written) =
                cache.write(receiver, &site.key, &frame.regs[val_reg as usize])
            {
                if !discard {
                    let out = if val_is_local {
                        crate::bytecode::vm_bindings::clone_local_value(
                            &frame.regs[val_reg as usize],
                        )
                    } else {
                        std::mem::replace(&mut frame.regs[val_reg as usize], Value::Undefined)
                    };
                    frame.write_reg(dst, out);
                } else if !val_is_local {
                    crate::bytecode::frame_bank::store_slot(
                        &mut frame.regs[val_reg as usize],
                        Value::Undefined,
                    );
                }
                return true;
            }
            return false;
        }
        if obj_is_local
            && (obj_reg >= 128 || (self.current.fast_read_locals & (1_u128 << obj_reg)) == 0)
        {
            return false;
        }
        let object = self.current.peek_reg(obj_reg);
        if self.is_global_object(object) {
            return false;
        }
        if discard && !val_is_local && obj_reg < val_reg {
            let (head, tail) = self.current.regs.split_at_mut(val_reg as usize);
            let Some(receiver) = head[obj_reg as usize].as_ordinary_object() else {
                return false;
            };
            let value = std::mem::replace(&mut tail[0], Value::Undefined);
            match cache.write_owned(receiver, value) {
                Ok(OwnDataPropertyWrite::Written) => {
                    if !obj_is_local {
                        crate::bytecode::frame_bank::store_slot(
                            &mut head[obj_reg as usize],
                            Value::Undefined,
                        );
                    }
                    return true;
                }
                Ok(_) => unreachable!("write_owned only returns Written"),
                Err(restored) => {
                    tail[0] = restored;
                    return false;
                }
            }
        }
        if let Some(receiver) = object.as_ordinary_object()
            && let Some(OwnDataPropertyWrite::Written) =
                cache.write(receiver, &site.key, self.current.peek_reg(val_reg))
        {
            if discard {
                if !val_is_local {
                    let _ = self.current.take_reg(val_reg);
                }
                if !obj_is_local {
                    let _ = self.current.take_reg(obj_reg);
                }
            } else {
                let out = if val_is_local {
                    crate::bytecode::vm_bindings::clone_local_value(self.current.peek_reg(val_reg))
                } else {
                    self.current.take_reg(val_reg)
                };
                if !obj_is_local && dst != obj_reg {
                    let _ = self.current.take_reg(obj_reg);
                }
                self.current.write_reg(dst, out);
            }
            return true;
        }
        false
    }

    #[cfg_attr(debug_assertions, inline(never))]
    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(super) fn try_fast_set_index(
        &mut self,
        dst: u16,
        obj_reg: u16,
        val_reg: u16,
        index: usize,
        discard: bool,
    ) -> bool {
        if index >= crate::value::MAX_DENSE_STORAGE_LENGTH {
            return false;
        }
        if discard && obj_reg < val_reg {
            let (head, tail) = self.current.regs.split_at_mut(val_reg as usize);
            if let Value::Array(elements) = &head[obj_reg as usize] {
                let value = std::mem::replace(&mut tail[0], Value::Undefined);
                match elements.try_overwrite_dense_index_owned(index, value) {
                    Ok(()) => {
                        crate::bytecode::frame_bank::store_slot(
                            &mut head[obj_reg as usize],
                            Value::Undefined,
                        );
                        return true;
                    }
                    Err(restored) => {
                        tail[0] = restored;
                        return false;
                    }
                }
            }
        }
        match self.current.peek_reg(obj_reg) {
            Value::Array(elements) => {
                if elements.try_overwrite_dense_index(index, self.current.peek_reg(val_reg)) {
                    let value = self.current.take_reg(val_reg);
                    if discard {
                        let _ = self.current.take_reg(obj_reg);
                    } else {
                        if dst != obj_reg {
                            let _ = self.current.take_reg(obj_reg);
                        }
                        self.current.write_reg(dst, value);
                    }
                    return true;
                }
                false
            }
            Value::Object(object) if object.is_typed_array_exotic() => {
                self.try_fast_set_typed_array_index(dst, obj_reg, val_reg, index, discard)
            }
            _ => false,
        }
    }

    #[inline(never)]
    fn try_fast_set_typed_array_index(
        &mut self,
        dst: u16,
        obj_reg: u16,
        val_reg: u16,
        index: usize,
        discard: bool,
    ) -> bool {
        let Value::Object(object) = self.current.peek_reg(obj_reg) else {
            return false;
        };
        if crate::typed_array::try_set_integer_indexed_primitive_element(
            object,
            index,
            self.current.peek_reg(val_reg),
        ) == Some(true)
        {
            let value = self.current.take_reg(val_reg);
            if discard {
                let _ = self.current.take_reg(obj_reg);
            } else {
                if dst != obj_reg {
                    let _ = self.current.take_reg(obj_reg);
                }
                self.current.write_reg(dst, value);
            }
            return true;
        }
        false
    }

    #[inline(never)]
    pub(super) fn try_fast_set_prop(
        &mut self,
        dst: u16,
        key_or_zero: u16,
        val_reg: u16,
        imm: u32,
        flags: u8,
    ) -> bool {
        let obj_key_locals = (flags & 0x02) != 0;
        let val_is_local = (flags & 0x04) != 0;
        let discard = (flags & 0x80) != 0;
        let (obj_reg, key_reg) = if obj_key_locals {
            let o = imm as u16;
            let k = (imm >> 16) as u16;
            if o >= 128 || k >= 128 {
                return false;
            }
            let mask = (1_u128 << o) | (1_u128 << k);
            if (self.current.fast_read_locals & mask) != mask {
                return false;
            }
            (o, k)
        } else {
            (dst, key_or_zero)
        };
        if val_is_local
            && (val_reg >= 128 || (self.current.fast_read_locals & (1_u128 << val_reg)) == 0)
        {
            return false;
        }
        let Value::Number(number) = self.current.peek_reg(key_reg) else {
            return false;
        };
        let Some(index) = array_index_from_number(*number) else {
            return false;
        };
        if index >= crate::value::MAX_DENSE_STORAGE_LENGTH {
            return false;
        }
        if discard && !val_is_local && obj_reg < val_reg {
            let (head, tail) = self.current.regs.split_at_mut(val_reg as usize);
            if let Value::Array(elements) = &head[obj_reg as usize] {
                let value = std::mem::replace(&mut tail[0], Value::Undefined);
                match elements.try_overwrite_dense_index_owned(index, value) {
                    Ok(()) => {
                        if !obj_key_locals {
                            crate::bytecode::frame_bank::store_slot(
                                &mut head[obj_reg as usize],
                                Value::Undefined,
                            );
                            self.current.regs[key_reg as usize] = Value::Undefined;
                        }
                        return true;
                    }
                    Err(restored) => {
                        tail[0] = restored;
                        return false;
                    }
                }
            }
        }
        match self.current.peek_reg(obj_reg) {
            Value::Array(elements) => {
                if elements.try_overwrite_dense_index(index, self.current.peek_reg(val_reg)) {
                    if discard {
                        if !val_is_local {
                            let _ = self.current.take_reg(val_reg);
                        }
                        if !obj_key_locals {
                            self.current.regs[key_reg as usize] = Value::Undefined;
                            let _ = self.current.take_reg(obj_reg);
                        }
                    } else {
                        let out = if val_is_local {
                            crate::bytecode::vm_bindings::clone_local_value(
                                self.current.peek_reg(val_reg),
                            )
                        } else {
                            self.current.take_reg(val_reg)
                        };
                        if !obj_key_locals {
                            self.current.regs[key_reg as usize] = Value::Undefined;
                            if dst != obj_reg {
                                let _ = self.current.take_reg(obj_reg);
                            }
                        }
                        self.current.write_reg(dst, out);
                    }
                    return true;
                }
                false
            }
            Value::Object(object) if object.is_typed_array_exotic() => {
                self.try_fast_set_typed_array_prop(dst, obj_reg, key_reg, val_reg, index, flags)
            }
            _ => false,
        }
    }

    #[inline(never)]
    fn try_fast_set_typed_array_prop(
        &mut self,
        dst: u16,
        obj_reg: u16,
        key_reg: u16,
        val_reg: u16,
        index: usize,
        flags: u8,
    ) -> bool {
        let Value::Object(object) = self.current.peek_reg(obj_reg) else {
            return false;
        };
        if crate::typed_array::try_set_integer_indexed_primitive_element(
            object,
            index,
            self.current.peek_reg(val_reg),
        ) == Some(true)
        {
            let obj_key_locals = (flags & 0x02) != 0;
            let val_is_local = (flags & 0x04) != 0;
            let discard = (flags & 0x80) != 0;
            if discard {
                if !val_is_local {
                    let _ = self.current.take_reg(val_reg);
                }
                if !obj_key_locals {
                    self.current.regs[key_reg as usize] = Value::Undefined;
                    let _ = self.current.take_reg(obj_reg);
                }
            } else {
                let out = if val_is_local {
                    crate::bytecode::vm_bindings::clone_local_value(self.current.peek_reg(val_reg))
                } else {
                    self.current.take_reg(val_reg)
                };
                if !obj_key_locals {
                    self.current.regs[key_reg as usize] = Value::Undefined;
                    if dst != obj_reg {
                        let _ = self.current.take_reg(obj_reg);
                    }
                }
                self.current.write_reg(dst, out);
            }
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
                Value::String(text) => text
                    .unit_at(index)
                    .map(|u| Value::String(crate::JsString::from_code_unit(u))),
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
            Value::String(text) => text
                .unit_at(index)
                .map(|u| Value::String(crate::JsString::from_code_unit(u))),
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

    #[inline(never)]
    pub(super) fn try_fast_get_prop(
        &mut self,
        dst: u16,
        obj_reg: u16,
        key_reg: u16,
        flags: u8,
    ) -> bool {
        let obj_is_local = (flags & 0x01) != 0;
        let key_is_local = (flags & 0x02) != 0;
        let assign_dst = (flags & 0x80) != 0;
        if assign_dst && (dst >= 128 || (self.current.fast_assign_locals & (1_u128 << dst)) == 0) {
            return false;
        }
        if key_is_local
            && (key_reg >= 128 || (self.current.fast_read_locals & (1_u128 << key_reg)) == 0)
        {
            return false;
        }
        if obj_is_local
            && (obj_reg >= 128 || (self.current.fast_read_locals & (1_u128 << obj_reg)) == 0)
        {
            return false;
        }
        let value = match self.current.peek_reg(key_reg) {
            Value::Number(number) => {
                let Some(index) = array_index_from_number(*number) else {
                    return false;
                };
                if index >= crate::value::MAX_DENSE_STORAGE_LENGTH {
                    return false;
                }
                match self.current.peek_reg(obj_reg) {
                    Value::Array(elements) => elements.direct_dense_index_value(index),
                    Value::Object(object) if crate::typed_array::is_typed_array_object(object) => {
                        Some(crate::typed_array::integer_indexed_value(object, index))
                    }
                    Value::String(text) => text
                        .unit_at(index)
                        .map(|u| Value::String(crate::JsString::from_code_unit(u))),
                    _ => None,
                }
            }
            Value::String(name) => match self.current.peek_reg(obj_reg) {
                Value::Object(receiver)
                    if !crate::symbol::is_symbol_primitive(receiver)
                        && !receiver.is_typed_array_exotic() =>
                {
                    match receiver.own_data_property_read_string(name) {
                        crate::value::OwnDataPropertyRead::Data(value) => Some(value),
                        crate::value::OwnDataPropertyRead::Missing
                            if receiver.prototype_slot().is_none() =>
                        {
                            Some(Value::Undefined)
                        }
                        _ => None,
                    }
                }
                _ => None,
            },
            _ => None,
        };
        if let Some(value) = value {
            if !key_is_local && dst != key_reg {
                let _ = self.current.take_reg(key_reg);
            }
            if !obj_is_local && dst != obj_reg {
                let _ = self.current.take_reg(obj_reg);
            }
            if assign_dst {
                crate::diagnostics::count!(authoritative_assign_local_hits);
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
            && let Some(active) = self.current.binding_scope()
            && let Some(expected) = self.current.bytecode.binding_plan.pc_scopes.get(pc)
        {
            debug_assert_eq!(active, *expected, "missing binding checkpoint at pc {pc}");
        }
        debug_assert!(
            SLOW || (!self.current.has_binding_scope()
                && !self.current.reference_hooks
                && self.current.authoritative_slots == authority_at_entry),
            "the fast dispatch loop outlived a slow-path change"
        );
    }
}

#[inline(always)]
fn fast_get_named_from_value(realm: &Realm, object: &Value, site: &NamedGetSite) -> Option<Value> {
    if site.is_length {
        match object {
            Value::Array(array) => return Some(Value::Number(array.len() as f64)),
            Value::String(text) => return Some(Value::Number(text.len_units() as f64)),
            _ => {}
        }
    }
    match object {
        Value::Object(receiver)
            if !receiver.is_typed_array_exotic()
                && !crate::symbol::is_symbol_primitive(receiver) =>
        {
            site.cache.get(receiver)
        }
        Value::Array(_) | Value::Function(_) | Value::Map(_) | Value::Set(_) | Value::String(_) => {
            fast_get_named_non_object(realm, object, site)
        }
        _ => None,
    }
}

#[inline(never)]
fn fast_get_named_non_object(realm: &Realm, object: &Value, site: &NamedGetSite) -> Option<Value> {
    match object {
        Value::Array(_) | Value::Function(_) | Value::Map(_) | Value::Set(_) => {
            site.cache.get_value(object, None)
        }
        Value::String(_) if site.is_non_index => {
            let proto = realm.string_prototype_ref()?;
            site.cache.get(proto)
        }
        _ => None,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn symbol_primitive_does_not_hit_null_prototype_missing_property_ic() {
        assert_eq!(
            crate::eval(
                "const f = x => x.toString;\
                 const g = (o) => { const y = o; return y.valueOf; };\
                 function readThis() { 'use strict'; return this.toString; }\
                 const a = f(Object.create(null)) === undefined;\
                 const b = f(Symbol('s')) === Symbol.prototype.toString;\
                 const c = g(Object.create(null)) === undefined;\
                 const d = g(Symbol('t')) === Symbol.prototype.valueOf;\
                 const e = readThis.call(Object.create(null)) === undefined;\
                 const h = readThis.call(Symbol('u')) === Symbol.prototype.toString;\
                 a && b && c && d && e && h;"
            ),
            Ok(Value::Boolean(true))
        );
    }

    #[cfg(debug_assertions)]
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
        vm.current
            .set_binding_scope(Some(crate::binding::ScopeId(0)));
        vm.verify_dispatch_interval::<true>(
            vm.current.authoritative_slots,
            pc,
            &bytecode.reg_code.insts,
        );
    }
}
