//! Callback-free inline register, numeric, and IC fast paths for `Vm::dispatch`.
//!
//! All hot operations run on [`SegmentFrame`], whose `regs: &mut [Value]` slice
//! is bound once per non-reentrant segment inside `Vm::dispatch` so LLVM
//! addresses `regs[r]` directly without recomputing `base + r` or reloading
//! `storage.frames.last()`.

use super::*;
use crate::bytecode::frame_bank::{
    DIRECT_EVAL_WITH_STACK, DIRECT_MUTABLE_UPVALUES, FrameHeader, HAS_GLOBAL_ROOT,
    HAS_MODULE_IMPORTS, READONLY_UPVALUES, store_slot,
};
use crate::bytecode::global_binding_cache::GlobalBindingCache;
use crate::bytecode::reg_code::{NamedGetSite, NamedSetSite};
use crate::bytecode::vm::frame_access::{
    resolve_frame_initialized_receiver, resolve_frame_scope_cursor, resolve_is_local_initialized,
    resolve_local_upvalue_cell,
};

pub(super) struct SegmentFrame<'r> {
    pub(super) regs: &'r mut [Value],
    pub(super) prefix: &'r [Value],
    pub(super) header: &'r FrameHeader,
    pub(super) active: &'r mut ActiveFrameCache,
    pub(super) bytecode: &'r Bytecode,
    pub(super) realm: &'r Realm,
    pub(super) root_env: Option<&'r crate::context::ActivationContext>,
    pub(super) is_root: bool,
}

impl SegmentFrame<'_> {
    #[inline(always)]
    pub(super) fn peek_reg(&self, reg: u16) -> &Value {
        &self.regs[reg as usize]
    }

    #[inline(always)]
    pub(super) fn take_reg(&mut self, reg: u16) -> Value {
        std::mem::replace(&mut self.regs[reg as usize], Value::Undefined)
    }

    #[inline(always)]
    pub(super) fn write_reg(&mut self, reg: u16, value: Value) {
        store_slot(&mut self.regs[reg as usize], value);
    }

    #[inline(always)]
    fn direct_eval_with_stack(&self) -> bool {
        (self.header.flags & DIRECT_EVAL_WITH_STACK) != 0
    }

    #[inline(always)]
    fn has_global_binding_root(&self) -> bool {
        (self.header.flags & HAS_GLOBAL_ROOT) != 0
    }

    #[inline(always)]
    fn has_module_imports(&self) -> bool {
        (self.header.flags & HAS_MODULE_IMPORTS) != 0
    }

    #[inline(always)]
    fn has_direct_upvalue_owner(&self) -> bool {
        (self.header.flags & (READONLY_UPVALUES | DIRECT_MUTABLE_UPVALUES)) != 0
    }

    #[inline(always)]
    fn scope_cursor_is_none(&self) -> bool {
        resolve_frame_scope_cursor(self.is_root, self.header.flags, self.root_env, self.header)
            .is_none()
    }

    #[inline(always)]
    fn indexed_cell_slots(&self) -> u128 {
        if self.has_global_binding_root() {
            0
        } else {
            self.bytecode.binding_plan.indexed_cells
        }
    }

    #[inline(always)]
    fn local_upvalue_cell(&self, slot: usize) -> Option<&BindingCell> {
        resolve_local_upvalue_cell(self.prefix, self.header, self.bytecode, slot)
    }

    #[inline(always)]
    fn is_local_initialized(&self, slot: usize) -> bool {
        resolve_is_local_initialized(self.active, self.header, slot)
    }

    #[inline(always)]
    fn is_global_object(&self, object: &Value) -> bool {
        matches!(object, Value::Object(obj) if self.realm.is_global_object(obj))
    }

    #[inline(always)]
    pub(super) fn initialized_receiver(&self) -> Option<&Value> {
        resolve_frame_initialized_receiver(
            self.is_root,
            self.header.flags,
            self.root_env,
            self.prefix,
            self.header,
        )
    }

    #[inline(always)]
    fn set_local_under_128(&mut self, slot: usize, value: Value) {
        debug_assert!(slot < 128);
        store_slot(&mut self.regs[slot], value);
        let bit = 1_u128 << slot;
        if (self.active.local_init_mask & bit) == 0 {
            debug_assert!(
                slot < 32 || (self.header.flags & crate::bytecode::frame_bank::CLEAN_SIMPLE) == 0,
                "CLEAN_SIMPLE frame must not dynamically initialize slot >= 32"
            );
            self.active.local_init_mask |= bit;
            self.active.recompute_fast_local_masks(
                self.bytecode.mutable_mask(),
                self.direct_eval_with_stack(),
            );
        }
    }

    #[inline(always)]
    fn fast_global_guards(&self) -> bool {
        !self.active.has_binding_scope()
            && self.active.active_reference_count == 0
            && !self.direct_eval_with_stack()
            && self.scope_cursor_is_none()
            && !self.has_module_imports()
    }

    #[inline(always)]
    fn can_fast_read_global(&self, cache: &GlobalBindingCache) -> bool {
        if !self.fast_global_guards() {
            return false;
        }
        if !self.has_global_binding_root() {
            if cache.sloppy_fallback_slot != NO_REG
                && self.is_local_initialized(cache.sloppy_fallback_slot as usize)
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
        if let Some(value) = cache.try_load(self.realm) {
            self.write_reg(dst, value);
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
        cache.try_store(
            self.regs,
            self.active,
            self.header,
            self.bytecode,
            self.realm,
            src_reg,
            cache.mirror_slot,
        )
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
        cache.try_store(
            self.regs,
            self.active,
            self.header,
            self.bytecode,
            self.realm,
            src_reg,
            slot,
        )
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
            || self.is_local_initialized(slot as usize)
        {
            return false;
        }
        cache.try_store(
            self.regs,
            self.active,
            self.header,
            self.bytecode,
            self.realm,
            src_reg,
            NO_REG,
        )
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
        if !self.has_global_binding_root() {
            if cache.sloppy_fallback_slot != NO_REG
                && self.is_local_initialized(cache.sloppy_fallback_slot as usize)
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
                if cache.sloppy_fallback_slot != slot || self.is_local_initialized(slot as usize) {
                    return false;
                }
                NO_REG
            }
        };
        cache.try_update_number(
            self.regs,
            self.active,
            self.header,
            self.bytecode,
            self.realm,
            op,
            mirror_slot,
        )
    }

    #[cfg_attr(debug_assertions, inline(never))]
    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(super) fn try_private_load(&mut self, dst: u16, slot: usize) -> bool {
        if slot < 128 {
            let bit = 1_u128 << slot;
            if (self.active.fast_read_locals & bit) != 0 {
                let value = crate::bytecode::vm_bindings::clone_local_value(&self.regs[slot]);
                self.write_reg(dst, value);
                crate::diagnostics::count!(authoritative_load_local_hits);
                return true;
            }
            return self.try_captured_cell_load(dst, slot);
        }
        false
    }

    #[inline(never)]
    fn try_captured_cell_load(&mut self, dst: u16, slot: usize) -> bool {
        if self.has_global_binding_root()
            && self.fast_global_guards()
            && let Some(Some(cache)) = self.bytecode.reg_code.local_global_caches.get(slot)
            && let Some(value) = cache.try_load(self.realm)
        {
            self.write_reg(dst, value);
            return true;
        }
        let bit = 1_u128 << slot;
        if !self.direct_eval_with_stack() {
            if (self.indexed_cell_slots() & bit) != 0 {
                if let Some(cell) = self.local_upvalue_cell(slot)
                    && let Some(value) =
                        cell.with_value(crate::bytecode::vm_bindings::clone_local_value)
                {
                    crate::diagnostics::count!(indexed_cell_reads);
                    self.write_reg(dst, value);
                    return true;
                }
            } else if !self.active.has_binding_scope()
                && !self.bytecode.contains_direct_eval()
                && self.scope_cursor_is_none()
            {
                if (self.active.initialized_mutable_slots & bit) != 0
                    || self.has_direct_upvalue_owner()
                    || ((self.active.realm_binding_slots & bit) != 0
                        && self.realm.binding_cells().generation()
                            == self.active.realm_binding_generation)
                {
                    if let Some(cell) = self.local_upvalue_cell(slot)
                        && let Some(value) =
                            cell.with_value(crate::bytecode::vm_bindings::clone_local_value)
                    {
                        self.write_reg(dst, value);
                        return true;
                    }
                } else if !self.has_global_binding_root()
                    && !self.bytecode.is_direct_eval_code()
                    && let Some(cell) = self.local_upvalue_cell(slot)
                    && let Some(local) = self.bytecode.locals.get(slot)
                    && !local.sloppy_global_fallback
                    && local.name != "this"
                    && let Some(value) =
                        cell.with_value(crate::bytecode::vm_bindings::clone_local_value)
                {
                    self.write_reg(dst, value);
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
            if (self.active.fast_assign_locals & bit) != 0 {
                let value = self.take_reg(src);
                store_slot(&mut self.regs[slot], value);
                crate::diagnostics::count!(authoritative_assign_local_hits);
                return true;
            }
            return self.try_captured_cell_assign(slot, src);
        }
        if (self.active.fast_store_locals & bit) != 0 {
            let value = self.take_reg(src);
            self.set_local_under_128(slot, value);
            crate::diagnostics::count!(authoritative_store_local_hits);
            return true;
        }
        self.try_store_local_global_cache(slot, src)
    }

    #[inline(never)]
    fn try_store_local_global_cache(&mut self, slot: usize, src: u16) -> bool {
        if self.has_global_binding_root()
            && self.fast_global_guards()
            && self
                .bytecode
                .reg_code
                .local_global_caches
                .get(slot)
                .is_some_and(Option::is_some)
        {
            let value = std::mem::replace(&mut self.regs[src as usize], Value::Undefined);
            let cache = self.bytecode.reg_code.local_global_caches[slot]
                .as_ref()
                .expect("verified local global cache");
            match cache.try_store_in_realm(self.realm, value) {
                Ok(()) => return true,
                Err(restored) => {
                    self.regs[src as usize] = restored;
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
        if !self.direct_eval_with_stack()
            && !self.active.has_binding_scope()
            && self.scope_cursor_is_none()
        {
            if (self.active.initialized_mutable_slots & bit) != 0 {
                let value = std::mem::replace(&mut self.regs[src as usize], Value::Undefined);
                if let Some(cell) = self.local_upvalue_cell(slot) {
                    cell.replace_initialized_mutable(value);
                    return true;
                }
                self.regs[src as usize] = value;
            } else if !self.bytecode.contains_direct_eval()
                && !self.has_global_binding_root()
                && !self.has_module_imports()
                && !self.bytecode.is_direct_eval_code()
            {
                let value = std::mem::replace(&mut self.regs[src as usize], Value::Undefined);
                if let Some(cell) = self.local_upvalue_cell(slot) {
                    match cell.try_replace_initialized_lexical(value) {
                        Ok(()) => return true,
                        Err(restored) => {
                            self.regs[src as usize] = restored;
                        }
                    }
                } else {
                    self.regs[src as usize] = value;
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
            if (self.active.fast_assign_locals & bit) != 0
                && let Some(constant) = constants.get(const_idx)
            {
                let value = crate::bytecode::vm_bindings::clone_local_value(constant);
                store_slot(&mut self.regs[slot], value);
                crate::diagnostics::count!(authoritative_assign_local_hits);
                return true;
            }
            return self.try_store_const_captured_cell(constants, slot, const_idx);
        }
        if (self.active.fast_store_locals & bit) != 0
            && let Some(constant) = constants.get(const_idx)
        {
            let value = crate::bytecode::vm_bindings::clone_local_value(constant);
            self.set_local_under_128(slot, value);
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
        if self.has_global_binding_root()
            && self.fast_global_guards()
            && let Some(Some(cache)) = self.bytecode.reg_code.local_global_caches.get(slot)
            && let Some(constant) = constants.get(const_idx)
        {
            let value = crate::bytecode::vm_bindings::clone_local_value(constant);
            return cache.try_store_in_realm(self.realm, value).is_ok();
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
        if !self.direct_eval_with_stack()
            && !self.active.has_binding_scope()
            && self.scope_cursor_is_none()
            && let Some(constant) = constants.get(const_idx)
        {
            if (self.active.initialized_mutable_slots & bit) != 0 {
                if let Some(cell) = self.local_upvalue_cell(slot) {
                    let value = crate::bytecode::vm_bindings::clone_local_value(constant);
                    cell.replace_initialized_mutable(value);
                    return true;
                }
            } else if !self.bytecode.contains_direct_eval()
                && !self.has_global_binding_root()
                && !self.has_module_imports()
                && !self.bytecode.is_direct_eval_code()
                && let Some(cell) = self.local_upvalue_cell(slot)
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
        if self.has_global_binding_root()
            && self.fast_global_guards()
            && let Some(Some(cache)) = self.bytecode.reg_code.local_global_caches.get(slot)
            && let Some(number) = cache.try_load_number(self.realm)
        {
            return Some(number);
        }
        let bit = 1_u128 << slot;
        if !self.direct_eval_with_stack() {
            if (self.indexed_cell_slots() & bit) != 0 {
                return self
                    .local_upvalue_cell(slot)
                    .and_then(|cell| cell.number_if_active_object_route());
            }
            if !self.active.has_binding_scope()
                && !self.bytecode.contains_direct_eval()
                && self.scope_cursor_is_none()
            {
                if (self.active.initialized_mutable_slots & bit) != 0
                    || self.has_direct_upvalue_owner()
                    || ((self.active.realm_binding_slots & bit) != 0
                        && self.realm.binding_cells().generation()
                            == self.active.realm_binding_generation)
                {
                    return self
                        .local_upvalue_cell(slot)
                        .and_then(|cell| cell.number_if_active_object_route());
                }
                if !self.has_global_binding_root()
                    && !self.bytecode.is_direct_eval_code()
                    && let Some(cell) = self.local_upvalue_cell(slot)
                    && let Some(local) = self.bytecode.locals.get(slot)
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
        if self.has_global_binding_root()
            && self.fast_global_guards()
            && let Some(Some(cache)) = self.bytecode.reg_code.local_global_caches.get(slot)
        {
            return cache.try_store_in_realm(self.realm, value).is_ok();
        }
        let bit = 1_u128 << slot;
        if !self.direct_eval_with_stack()
            && !self.active.has_binding_scope()
            && self.scope_cursor_is_none()
        {
            if (self.active.initialized_mutable_slots & bit) != 0 {
                if let Some(cell) = self.local_upvalue_cell(slot) {
                    cell.replace_initialized_mutable(value);
                    return true;
                }
            } else if !self.bytecode.contains_direct_eval()
                && !self.has_global_binding_root()
                && !self.has_module_imports()
                && !self.bytecode.is_direct_eval_code()
                && let Some(cell) = self.local_upvalue_cell(slot)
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
        if (self.active.fast_read_locals & read_mask) == read_mask
            && (!assign_dst || (self.active.fast_assign_locals & (1_u128 << dst)) != 0)
        {
            let (Value::Number(left), Value::Number(right)) =
                (&self.regs[lhs_slot], &self.regs[rhs_slot])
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
            self.write_reg(dst, value);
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
        let left = if (self.active.fast_read_locals & (1_u128 << lhs_slot)) != 0 {
            let Value::Number(n) = self.regs[lhs_slot] else {
                return false;
            };
            n
        } else {
            let Some(n) = self.try_read_captured_number(lhs_slot) else {
                return false;
            };
            n
        };
        let right = if (self.active.fast_read_locals & (1_u128 << rhs_slot)) != 0 {
            let Value::Number(n) = self.regs[rhs_slot] else {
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
            if (self.active.fast_assign_locals & (1_u128 << dst)) == 0 {
                return self.try_assign_captured_value(dst as usize, value);
            }
            crate::diagnostics::count!(authoritative_assign_local_hits);
        }
        self.write_reg(dst, value);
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
        if (self.active.fast_read_locals & (1_u128 << lhs_slot)) != 0
            && (!assign_dst || (self.active.fast_assign_locals & (1_u128 << dst)) != 0)
        {
            let (Value::Number(left), Some(Value::Number(right))) =
                (&self.regs[lhs_slot], constants.get(const_idx))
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
            self.write_reg(dst, value);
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
        let left = if (self.active.fast_read_locals & (1_u128 << lhs_slot)) != 0 {
            let Value::Number(l) = self.regs[lhs_slot] else {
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
            if (self.active.fast_assign_locals & (1_u128 << dst)) == 0 {
                return self.try_assign_captured_value(dst as usize, value);
            }
            crate::diagnostics::count!(authoritative_assign_local_hits);
        }
        self.write_reg(dst, value);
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
        let Some(left) = lhs_cache.try_load_number(self.realm) else {
            return false;
        };
        let right = match rhs_kind {
            0 => {
                let rhs_cache = &global_caches[rhs_idx];
                if !self.can_fast_read_global(rhs_cache) {
                    return false;
                }
                let Some(n) = rhs_cache.try_load_number(self.realm) else {
                    return false;
                };
                n
            }
            1 => {
                if (self.active.fast_read_locals & (1_u128 << rhs_idx)) != 0 {
                    let Value::Number(n) = self.regs[rhs_idx] else {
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
        self.write_reg(dst, value);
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
        if let (Value::Number(left), Value::Number(right)) =
            (self.peek_reg(left_reg), self.peek_reg(right_reg))
            && let Some(value) =
                crate::bytecode::vm_props::fast_number_binary_numbers(*left, op, *right)
        {
            if assign_dst {
                if (self.active.fast_assign_locals & (1_u128 << dst)) == 0 {
                    if !self.try_assign_captured_value(dst as usize, value) {
                        return false;
                    }
                    self.regs[right_reg as usize] = Value::Undefined;
                    self.regs[left_reg as usize] = Value::Undefined;
                    return true;
                }
                crate::diagnostics::count!(authoritative_assign_local_hits);
            }
            self.regs[right_reg as usize] = Value::Undefined;
            if dst != left_reg {
                self.regs[left_reg as usize] = Value::Undefined;
            }
            self.write_reg(dst, value);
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
        let (Value::Number(left), Value::Number(right)) =
            (self.peek_reg(left_reg), self.peek_reg(right_reg))
        else {
            return None;
        };
        let cond = eval_number_compare(*left, *right, op)?;
        self.regs[right_reg as usize] = Value::Undefined;
        if dst != left_reg {
            self.regs[left_reg as usize] = Value::Undefined;
        }
        self.write_reg(dst, Value::Boolean(cond));
        Some(cond)
    }

    #[cfg_attr(debug_assertions, inline(never))]
    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(super) fn try_update_local_number(&mut self, slot: usize, op: qjs_ast::UpdateOp) -> bool {
        if slot < 128 && (self.active.fast_assign_locals & (1_u128 << slot)) != 0 {
            if let Value::Number(number) = &mut self.regs[slot] {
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
        if (self.active.fast_read_locals & mask) == mask {
            let (Value::Number(left), Value::Number(right)) =
                (&self.regs[lhs_slot], &self.regs[rhs_slot])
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
        let left = if (self.active.fast_read_locals & (1_u128 << lhs_slot)) != 0 {
            let Value::Number(n) = self.regs[lhs_slot] else {
                return None;
            };
            n
        } else {
            self.try_read_captured_number(lhs_slot)?
        };
        let right = if (self.active.fast_read_locals & (1_u128 << rhs_slot)) != 0 {
            let Value::Number(n) = self.regs[rhs_slot] else {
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
        if (self.active.fast_read_locals & (1_u128 << lhs_slot)) != 0 {
            let (Value::Number(left), Some(Value::Number(right))) =
                (&self.regs[lhs_slot], constants.get(const_idx))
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
        let left = cache.try_load_number(self.realm)?;
        eval_number_compare(left, *right, op)
    }

    #[cfg_attr(debug_assertions, inline(never))]
    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(super) fn try_number_unary(&mut self, dst: u16, src: u16, op: qjs_ast::UnaryOp) -> bool {
        if let Some(value) = crate::bytecode::vm_props::fast_number_unary(op, self.peek_reg(src)) {
            if dst != src {
                let _ = self.take_reg(src);
            }
            self.write_reg(dst, value);
            return true;
        }
        false
    }

    #[cfg_attr(debug_assertions, inline(never))]
    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(super) fn try_constant(&mut self, constants: &[Value], dst: u16, index: usize) -> bool {
        if let Some(value) = constants.get(index) {
            let cloned = crate::bytecode::vm_bindings::clone_local_value(value);
            self.write_reg(dst, cloned);
            return true;
        }
        false
    }

    #[cfg_attr(debug_assertions, inline(never))]
    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(super) fn inline_dup(&mut self, dst: u16, src: u16) {
        let value = crate::bytecode::vm_bindings::clone_local_value(self.peek_reg(src));
        self.write_reg(dst, value);
    }

    #[cfg_attr(debug_assertions, inline(never))]
    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(super) fn try_fast_clear_local(&mut self, slot: usize) -> bool {
        if slot < 128
            && (self.active.authoritative_slots & (1_u128 << slot)) != 0
            && (slot < 32 || (self.header.flags & crate::bytecode::frame_bank::CLEAN_SIMPLE) == 0)
        {
            store_slot(&mut self.regs[slot], Value::Undefined);
            let clear = !(1_u128 << slot);
            self.active.local_init_mask &= clear;
            self.active.fast_read_locals &= clear;
            self.active.fast_assign_locals &= clear;
            return true;
        }
        false
    }

    #[cfg_attr(debug_assertions, inline(never))]
    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(super) fn try_fast_to_property_key_for_access(&mut self, dst: u16, src: u16) -> bool {
        let ok = match self.peek_reg(src) {
            Value::Number(number) => {
                crate::bytecode::vm_props::array_index_from_number(*number).is_some()
            }
            Value::String(_) => true,
            _ => false,
        };
        if ok {
            if dst != src {
                let value = self.take_reg(src);
                self.write_reg(dst, value);
            }
            return true;
        }
        false
    }

    #[inline(never)]
    pub(super) fn inline_typeof(&mut self, dst: u16, src: u16) {
        let value = self.take_reg(src);
        self.write_reg(
            dst,
            Value::String(crate::bytecode::util::typeof_value(value)),
        );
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
            if slot >= 128 || (self.active.fast_read_locals & (1_u128 << slot)) == 0 {
                return false;
            }
            if let Some(value) = fast_get_named_from_value(self.realm, &self.regs[slot], site) {
                self.write_reg(dst, value);
                return true;
            }
            return false;
        }
        if let Some(value) = fast_get_named_from_value(self.realm, self.peek_reg(obj_reg), site) {
            if dst != obj_reg {
                let _ = self.take_reg(obj_reg);
            }
            self.write_reg(dst, value);
            return true;
        }
        false
    }

    #[cfg_attr(debug_assertions, inline(never))]
    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(super) fn try_fast_get_this_named(&mut self, dst: u16, site: &NamedGetSite) -> bool {
        if self.direct_eval_with_stack() {
            return false;
        }
        let Some(receiver) = self.initialized_receiver() else {
            return false;
        };
        if let Some(value) = fast_get_named_from_value(self.realm, receiver, site) {
            self.write_reg(dst, value);
            return true;
        }
        false
    }

    #[cfg_attr(debug_assertions, inline(never))]
    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(super) fn try_fast_get_this_method_named(&mut self, dst: u16, site: &NamedGetSite) -> bool {
        if self.direct_eval_with_stack() {
            return false;
        }
        let Some(receiver) = self.initialized_receiver() else {
            return false;
        };
        if let Some(callee) = fast_get_named_from_value(self.realm, receiver, site) {
            let recv_val = crate::bytecode::vm_bindings::clone_local_value(receiver);
            self.write_reg(dst, recv_val);
            self.write_reg(dst + 1, callee);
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
            if slot >= 128 || (self.active.fast_read_locals & (1_u128 << slot)) == 0 {
                return false;
            }
            if let Some(callee) = fast_get_named_from_value(self.realm, &self.regs[slot], site) {
                let recv_val = crate::bytecode::vm_bindings::clone_local_value(&self.regs[slot]);
                self.write_reg(dst, recv_val);
                self.write_reg(dst + 1, callee);
                return true;
            }
            return false;
        }
        if let Some(callee) = fast_get_named_from_value(self.realm, self.peek_reg(recv_reg), site) {
            self.write_reg(dst, callee);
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
        let object = self.peek_reg(obj_reg);
        if self.is_global_object(object) {
            return false;
        }
        if discard && obj_reg < val_reg {
            let (head, tail) = self.regs.split_at_mut(val_reg as usize);
            let Some(receiver) = head[obj_reg as usize].as_ordinary_object() else {
                return false;
            };
            let value = std::mem::replace(&mut tail[0], Value::Undefined);
            match cache.write_owned(receiver, value) {
                Ok(OwnDataPropertyWrite::Written) => {
                    store_slot(&mut head[obj_reg as usize], Value::Undefined);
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
                cache.write(receiver, &site.key, self.peek_reg(val_reg))
        {
            let value = self.take_reg(val_reg);
            if dst != obj_reg {
                let _ = self.take_reg(obj_reg);
            }
            self.write_reg(dst, value);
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
            && (val_reg >= 128 || (self.active.fast_read_locals & (1_u128 << val_reg)) == 0)
        {
            return false;
        }
        if obj_is_this {
            if self.direct_eval_with_stack() {
                return false;
            }
            let Some(receiver_val) = self.initialized_receiver() else {
                return false;
            };
            let Some(receiver) = receiver_val.as_ordinary_object() else {
                return false;
            };
            if self.realm.is_global_object(receiver) {
                return false;
            }
            let receiver = receiver.clone();
            if discard && !val_is_local {
                let value = std::mem::replace(&mut self.regs[val_reg as usize], Value::Undefined);
                match cache.write_owned(&receiver, value) {
                    Ok(OwnDataPropertyWrite::Written) => return true,
                    Ok(_) => unreachable!("write_owned only returns Written"),
                    Err(restored) => {
                        self.regs[val_reg as usize] = restored;
                        return false;
                    }
                }
            }
            if let Some(OwnDataPropertyWrite::Written) =
                cache.write(&receiver, &site.key, &self.regs[val_reg as usize])
            {
                if !discard {
                    let out = if val_is_local {
                        crate::bytecode::vm_bindings::clone_local_value(
                            &self.regs[val_reg as usize],
                        )
                    } else {
                        std::mem::replace(&mut self.regs[val_reg as usize], Value::Undefined)
                    };
                    self.write_reg(dst, out);
                } else if !val_is_local {
                    store_slot(&mut self.regs[val_reg as usize], Value::Undefined);
                }
                return true;
            }
            return false;
        }
        if obj_is_local
            && (obj_reg >= 128 || (self.active.fast_read_locals & (1_u128 << obj_reg)) == 0)
        {
            return false;
        }
        let object = self.peek_reg(obj_reg);
        if self.is_global_object(object) {
            return false;
        }
        if discard && !val_is_local && obj_reg < val_reg {
            let (head, tail) = self.regs.split_at_mut(val_reg as usize);
            let Some(receiver) = head[obj_reg as usize].as_ordinary_object() else {
                return false;
            };
            let value = std::mem::replace(&mut tail[0], Value::Undefined);
            match cache.write_owned(receiver, value) {
                Ok(OwnDataPropertyWrite::Written) => {
                    if !obj_is_local {
                        store_slot(&mut head[obj_reg as usize], Value::Undefined);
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
                cache.write(receiver, &site.key, self.peek_reg(val_reg))
        {
            if discard {
                if !val_is_local {
                    let _ = self.take_reg(val_reg);
                }
                if !obj_is_local {
                    let _ = self.take_reg(obj_reg);
                }
            } else {
                let out = if val_is_local {
                    crate::bytecode::vm_bindings::clone_local_value(self.peek_reg(val_reg))
                } else {
                    self.take_reg(val_reg)
                };
                if !obj_is_local && dst != obj_reg {
                    let _ = self.take_reg(obj_reg);
                }
                self.write_reg(dst, out);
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
            let (head, tail) = self.regs.split_at_mut(val_reg as usize);
            if let Value::Array(elements) = &head[obj_reg as usize] {
                let value = std::mem::replace(&mut tail[0], Value::Undefined);
                match elements.try_overwrite_dense_index_owned(index, value) {
                    Ok(()) => {
                        store_slot(&mut head[obj_reg as usize], Value::Undefined);
                        return true;
                    }
                    Err(restored) => {
                        tail[0] = restored;
                        return false;
                    }
                }
            }
        }
        match self.peek_reg(obj_reg) {
            Value::Array(elements) => {
                if elements.try_overwrite_dense_index(index, self.peek_reg(val_reg)) {
                    let value = self.take_reg(val_reg);
                    if discard {
                        let _ = self.take_reg(obj_reg);
                    } else {
                        if dst != obj_reg {
                            let _ = self.take_reg(obj_reg);
                        }
                        self.write_reg(dst, value);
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
        let Value::Object(object) = self.peek_reg(obj_reg) else {
            return false;
        };
        if crate::typed_array::try_set_integer_indexed_primitive_element(
            object,
            index,
            self.peek_reg(val_reg),
        ) == Some(true)
        {
            let value = self.take_reg(val_reg);
            if discard {
                let _ = self.take_reg(obj_reg);
            } else {
                if dst != obj_reg {
                    let _ = self.take_reg(obj_reg);
                }
                self.write_reg(dst, value);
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
            if (self.active.fast_read_locals & mask) != mask {
                return false;
            }
            (o, k)
        } else {
            (dst, key_or_zero)
        };
        if val_is_local
            && (val_reg >= 128 || (self.active.fast_read_locals & (1_u128 << val_reg)) == 0)
        {
            return false;
        }
        let Value::Number(number) = self.peek_reg(key_reg) else {
            return false;
        };
        let Some(index) = array_index_from_number(*number) else {
            return false;
        };
        if index >= crate::value::MAX_DENSE_STORAGE_LENGTH {
            return false;
        }
        if discard && !val_is_local && obj_reg < val_reg {
            let (head, tail) = self.regs.split_at_mut(val_reg as usize);
            if let Value::Array(elements) = &head[obj_reg as usize] {
                let value = std::mem::replace(&mut tail[0], Value::Undefined);
                match elements.try_overwrite_dense_index_owned(index, value) {
                    Ok(()) => {
                        if !obj_key_locals {
                            store_slot(&mut head[obj_reg as usize], Value::Undefined);
                            self.regs[key_reg as usize] = Value::Undefined;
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
        match self.peek_reg(obj_reg) {
            Value::Array(elements) => {
                if elements.try_overwrite_dense_index(index, self.peek_reg(val_reg)) {
                    if discard {
                        if !val_is_local {
                            let _ = self.take_reg(val_reg);
                        }
                        if !obj_key_locals {
                            self.regs[key_reg as usize] = Value::Undefined;
                            let _ = self.take_reg(obj_reg);
                        }
                    } else {
                        let out = if val_is_local {
                            crate::bytecode::vm_bindings::clone_local_value(self.peek_reg(val_reg))
                        } else {
                            self.take_reg(val_reg)
                        };
                        if !obj_key_locals {
                            self.regs[key_reg as usize] = Value::Undefined;
                            if dst != obj_reg {
                                let _ = self.take_reg(obj_reg);
                            }
                        }
                        self.write_reg(dst, out);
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
        let Value::Object(object) = self.peek_reg(obj_reg) else {
            return false;
        };
        if crate::typed_array::try_set_integer_indexed_primitive_element(
            object,
            index,
            self.peek_reg(val_reg),
        ) == Some(true)
        {
            let obj_key_locals = (flags & 0x02) != 0;
            let val_is_local = (flags & 0x04) != 0;
            let discard = (flags & 0x80) != 0;
            if discard {
                if !val_is_local {
                    let _ = self.take_reg(val_reg);
                }
                if !obj_key_locals {
                    self.regs[key_reg as usize] = Value::Undefined;
                    let _ = self.take_reg(obj_reg);
                }
            } else {
                let out = if val_is_local {
                    crate::bytecode::vm_bindings::clone_local_value(self.peek_reg(val_reg))
                } else {
                    self.take_reg(val_reg)
                };
                if !obj_key_locals {
                    self.regs[key_reg as usize] = Value::Undefined;
                    if dst != obj_reg {
                        let _ = self.take_reg(obj_reg);
                    }
                }
                self.write_reg(dst, out);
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
            if slot >= 128 || (self.active.fast_read_locals & (1_u128 << slot)) == 0 {
                return false;
            }
            let value = match &self.regs[slot] {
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
                self.write_reg(dst, value);
                return true;
            }
            return false;
        }
        let value = match self.peek_reg(obj_reg) {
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
                let _ = self.take_reg(obj_reg);
            }
            self.write_reg(dst, value);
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
        if assign_dst && (dst >= 128 || (self.active.fast_assign_locals & (1_u128 << dst)) == 0) {
            return false;
        }
        if key_is_local
            && (key_reg >= 128 || (self.active.fast_read_locals & (1_u128 << key_reg)) == 0)
        {
            return false;
        }
        if obj_is_local
            && (obj_reg >= 128 || (self.active.fast_read_locals & (1_u128 << obj_reg)) == 0)
        {
            return false;
        }
        let value = match self.peek_reg(key_reg) {
            Value::Number(number) => {
                let Some(index) = array_index_from_number(*number) else {
                    return false;
                };
                if index >= crate::value::MAX_DENSE_STORAGE_LENGTH {
                    return false;
                }
                match self.peek_reg(obj_reg) {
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
            Value::String(name) => match self.peek_reg(obj_reg) {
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
                let _ = self.take_reg(key_reg);
            }
            if !obj_is_local && dst != obj_reg {
                let _ = self.take_reg(obj_reg);
            }
            if assign_dst {
                crate::diagnostics::count!(authoritative_assign_local_hits);
            }
            self.write_reg(dst, value);
            return true;
        }
        false
    }
}

impl Vm<'_, '_> {
    #[inline(always)]
    pub(in crate::bytecode) fn fast_global_guards(&self) -> bool {
        !self.active.has_binding_scope()
            && self.active.active_reference_count == 0
            && !self.direct_eval_with_stack()
            && self.scope_cursor().is_none()
            && !self.has_module_imports()
    }

    #[inline(always)]
    pub(in crate::bytecode) fn can_fast_read_global(&self, cache: &GlobalBindingCache) -> bool {
        if !self.fast_global_guards() {
            return false;
        }
        if !self.has_global_binding_root() {
            if cache.sloppy_fallback_slot != NO_REG
                && self.is_local_initialized(cache.sloppy_fallback_slot as usize)
            {
                return false;
            }
            if cache.has_global_hoist_slot {
                return false;
            }
        }
        true
    }

    #[inline(never)]
    pub(super) fn try_update_captured_number(
        &mut self,
        slot: usize,
        op: qjs_ast::UpdateOp,
    ) -> bool {
        if self.has_global_binding_root()
            && self.fast_global_guards()
            && let Some(Some(cache)) = self
                .current_bytecode()
                .reg_code
                .local_global_caches
                .get(slot)
            && cache.try_update_number_in_realm(self.realm(), op)
        {
            return true;
        }
        let bit = 1_u128 << slot;
        let delta = match op {
            qjs_ast::UpdateOp::Increment => 1.0,
            qjs_ast::UpdateOp::Decrement => -1.0,
        };
        if !self.direct_eval_with_stack()
            && !self.active.has_binding_scope()
            && self.scope_cursor().is_none()
        {
            if (self.active.initialized_mutable_slots & bit) != 0 {
                if let Some(cell) = self.local_upvalue_cell(slot) {
                    return cell.try_update_initialized_mutable_number(delta);
                }
            } else if !self.current_bytecode().contains_direct_eval()
                && !self.has_global_binding_root()
                && !self.has_module_imports()
                && !self.current_bytecode().is_direct_eval_code()
                && let Some(cell) = self.local_upvalue_cell(slot)
            {
                return cell.try_update_lexical_number(delta);
            }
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

    #[cfg(all(debug_assertions, test))]
    pub(super) fn verify_dispatch_interval<const SLOW: bool>(
        &self,
        authority_at_entry: u128,
        pc: usize,
        code: &[RegInst],
    ) {
        verify_dispatch_interval_inner::<SLOW>(
            &self.active,
            self.top_header(),
            self.current_bytecode(),
            authority_at_entry,
            pc,
            code,
        );
    }
}

#[cfg(debug_assertions)]
#[inline(never)]
pub(super) fn verify_dispatch_interval_inner<const SLOW: bool>(
    active: &ActiveFrameCache,
    header: &FrameHeader,
    bytecode: &Bytecode,
    authority_at_entry: u128,
    pc: usize,
    code: &[RegInst],
) {
    if SLOW
        && !matches!(code.get(pc), Some(inst) if inst.op == RegOp::BindingBoundary)
        && let Some(scope) = active.binding_scope()
        && let Some(expected) = bytecode.binding_plan.pc_scopes.get(pc)
    {
        debug_assert_eq!(scope, *expected, "missing binding checkpoint at pc {pc}");
    }
    debug_assert!(
        SLOW || (!active.has_binding_scope()
            && (header.flags & crate::bytecode::frame_bank::REFERENCE_HOOKS) == 0
            && active.authoritative_slots == authority_at_entry),
        "the fast dispatch loop outlived a slow-path change"
    );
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
        vm.set_binding_scope(Some(crate::binding::ScopeId(0)));
        vm.verify_dispatch_interval::<true>(
            vm.active.authoritative_slots,
            pc,
            &bytecode.reg_code.insts,
        );
    }
}
