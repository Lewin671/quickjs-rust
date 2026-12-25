use super::super::{FrameExit, Vm};
use super::get_constant;
use crate::bytecode::global_binding_cache::GlobalBindingCache;
use crate::bytecode::reg_code::{FLAG_CALL_ARG0_TEMP, FLAG_CALL_ARG1_TEMP};
use crate::{RuntimeError, Value};
use qjs_ast::UpdateOp;

impl Vm<'_, '_> {
    #[inline(never)]
    pub(in crate::bytecode::vm) fn op_load_local(
        &mut self,
        dst: u16,
        slot: usize,
    ) -> Result<(), RuntimeError> {
        let result = self.eval_load_local_op(slot);
        if let Some(value) = self.handle_runtime_result(result)? {
            self.populate_local_global_load_cache(slot);
            self.write_reg(dst, value);
        }
        Ok(())
    }

    #[inline(never)]
    pub(in crate::bytecode::vm) fn op_store_local(
        &mut self,
        slot: usize,
        src: u16,
        src_is_local: bool,
    ) -> Result<(), RuntimeError> {
        let Some(value) = self.load_src_reg_or_local(src, src_is_local)? else {
            return Ok(());
        };
        let result = self.store_local(slot, value);
        if self.handle_runtime_result(result)?.is_some() {
            self.populate_local_global_store_cache(slot);
        }
        Ok(())
    }

    #[inline(never)]
    pub(in crate::bytecode::vm) fn op_assign_local(
        &mut self,
        slot: usize,
        src: u16,
        src_is_local: bool,
    ) -> Result<(), RuntimeError> {
        let Some(value) = self.load_src_reg_or_local(src, src_is_local)? else {
            return Ok(());
        };
        let result = self.eval_assign_local_op(slot, value);
        if self.handle_runtime_result(result)?.is_some() {
            self.populate_local_global_store_cache(slot);
        }
        Ok(())
    }

    #[inline(never)]
    pub(in crate::bytecode::vm) fn op_store_const_local(
        &mut self,
        constants: &[Value],
        slot: usize,
        const_idx: usize,
        assign: bool,
    ) -> Result<(), RuntimeError> {
        let value = get_constant(constants, const_idx)?;
        let result = if assign {
            self.eval_assign_local_op(slot, value)
        } else {
            self.store_local(slot, value)
        };
        if self.handle_runtime_result(result)?.is_some() {
            self.populate_local_global_store_cache(slot);
        }
        Ok(())
    }

    #[inline(always)]
    pub(super) fn can_populate_global_cache(&self) -> bool {
        !self.direct_eval_with_stack()
            && !self.has_binding_scope()
            && self.active.active_reference_count == 0
            && self.scope_cursor().is_none()
            && !self.has_module_imports()
    }

    #[inline]
    pub(super) fn populate_local_global_load_cache(&self, slot: usize) {
        if self.has_global_binding_root()
            && self.can_populate_global_cache()
            && let Some(Some(cache)) = self
                .current_bytecode()
                .reg_code
                .local_global_caches
                .get(slot)
        {
            cache.populate_load(self.realm(), &self.current_bytecode().locals[slot].name);
        }
    }

    #[inline]
    pub(super) fn populate_local_global_store_cache(&self, slot: usize) {
        if self.has_global_binding_root()
            && self.can_populate_global_cache()
            && let Some(Some(cache)) = self
                .current_bytecode()
                .reg_code
                .local_global_caches
                .get(slot)
        {
            cache.populate_store(self.realm(), &self.current_bytecode().locals[slot].name);
        }
    }

    #[inline(never)]
    pub(in crate::bytecode::vm) fn op_load_this(&mut self, dst: u16) -> Result<(), RuntimeError> {
        let result = self.this_value();
        if let Some(value) = self.handle_runtime_result(result)? {
            self.write_reg(dst, value);
        }
        Ok(())
    }

    #[inline]
    pub(in crate::bytecode) fn load_local_arg_for_call(
        &mut self,
        slot: usize,
    ) -> Result<Option<Value>, RuntimeError> {
        if self.active.fast_read_slot_hot(slot) {
            return Ok(Some(crate::bytecode::vm_bindings::clone_local_value(
                self.peek_reg(slot as u16),
            )));
        }
        if self.has_global_binding_root()
            && self.fast_global_guards()
            && let Some(Some(cache)) = self
                .current_bytecode()
                .reg_code
                .local_global_caches
                .get(slot)
        {
            let mut value = Value::undefined();
            if cache.try_load_into(self.realm(), &mut value) {
                return Ok(Some(value));
            }
        }
        let res = self.eval_load_local_op(slot);
        let Some(v) = self.handle_runtime_result(res)? else {
            return Ok(None);
        };
        self.populate_local_global_load_cache(slot);
        Ok(Some(v))
    }

    pub(in crate::bytecode::vm) fn eval_load_global_value(
        &mut self,
        name: &str,
        cache: &GlobalBindingCache,
    ) -> Result<Option<Value>, RuntimeError> {
        if self.can_fast_read_global(cache) {
            let mut value = Value::undefined();
            if cache.try_load_into(self.realm(), &mut value) {
                return Ok(Some(value));
            }
        }
        let result = if self.direct_eval_with_stack() {
            self.load_ident_with(name, None, self.current_bytecode().is_strict())
        } else {
            self.load_global(name)
        };
        if let Some(value) = self.handle_runtime_result(result)? {
            if self.can_populate_global_cache()
                && (self.has_global_binding_root() || !cache.has_global_hoist_slot)
            {
                cache.populate_load(self.realm(), name);
            }
            return Ok(Some(value));
        }
        Ok(None)
    }

    #[inline(never)]
    pub(in crate::bytecode::vm) fn op_load_global(
        &mut self,
        dst: u16,
        name: &str,
        cache: &GlobalBindingCache,
    ) -> Result<(), RuntimeError> {
        if let Some(value) = self.eval_load_global_value(name, cache)? {
            self.write_reg(dst, value);
        }
        Ok(())
    }

    fn take_call_temp_args(
        &mut self,
        arg0_slot: u16,
        arg1_slot: u16,
        argc: usize,
        temp_flags: u8,
    ) -> (Option<Value>, Option<Value>) {
        // Take any temp arguments out of caller registers first so they are
        // cleared even if callee/local-arg resolution throws (or if
        // `scratch_base + 1`/`+ 2` aliases `arg0_slot`/`arg1_slot`).
        let temp_arg1 = (argc >= 2 && (temp_flags & FLAG_CALL_ARG1_TEMP) != 0)
            .then(|| self.take_reg(arg1_slot));
        let temp_arg0 = (argc >= 1 && (temp_flags & FLAG_CALL_ARG0_TEMP) != 0)
            .then(|| self.take_reg(arg0_slot));
        (temp_arg0, temp_arg1)
    }

    #[allow(clippy::too_many_arguments)]
    fn finish_call_with_args(
        &mut self,
        scratch_base: u16,
        callee: Value,
        arg0_slot: u16,
        arg1_slot: u16,
        argc: usize,
        temp_arg0: Option<Value>,
        temp_arg1: Option<Value>,
        discard: bool,
    ) -> Result<Option<FrameExit>, RuntimeError> {
        // Load arguments into Rust locals before writing into `scratch_base..`:
        // if a later argument load throws and is caught in this frame,
        // `handle_runtime_result` writes the caught exception into
        // `regs[num_locals + handler_depth]` (which aliases `scratch_base` at
        // try-block base depth), so touching `scratch_base` on error would wipe
        // the caught exception value.
        let arg0 = if argc >= 1 {
            match temp_arg0 {
                Some(v) => Some(v),
                None => match self.load_local_arg_for_call(arg0_slot as usize)? {
                    Some(v) => Some(v),
                    None => return Ok(None),
                },
            }
        } else {
            None
        };
        let arg1 = if argc >= 2 {
            match temp_arg1 {
                Some(v) => Some(v),
                None => match self.load_local_arg_for_call(arg1_slot as usize)? {
                    Some(v) => Some(v),
                    None => return Ok(None),
                },
            }
        } else {
            None
        };
        self.write_reg(scratch_base, callee);
        if let Some(v) = arg0 {
            self.write_reg(scratch_base + 1, v);
        }
        if let Some(v) = arg1 {
            self.write_reg(scratch_base + 2, v);
        }
        self.call_with_discard(scratch_base, scratch_base, argc, discard)
    }

    fn finish_call_contiguous(
        &mut self,
        scratch_base: u16,
        callee_res: Result<Option<Value>, RuntimeError>,
        argc: usize,
        discard: bool,
    ) -> Result<Option<FrameExit>, RuntimeError> {
        let callee = match callee_res {
            Ok(Some(callee)) => callee,
            other => {
                for k in 0..argc {
                    let _ = self.take_reg(scratch_base + 1 + k as u16);
                }
                return other.map(|_| None);
            }
        };
        self.write_reg(scratch_base, callee);
        self.call_with_discard(scratch_base, scratch_base, argc, discard)
    }

    #[allow(clippy::too_many_arguments)]
    #[inline(never)]
    pub(in crate::bytecode::vm) fn op_call_local(
        &mut self,
        scratch_base: u16,
        callee_slot: u16,
        arg0_slot: u16,
        arg1_slot: u16,
        argc: usize,
        temp_flags: u8,
        discard: bool,
    ) -> Result<Option<FrameExit>, RuntimeError> {
        let (temp_arg0, temp_arg1) =
            self.take_call_temp_args(arg0_slot, arg1_slot, argc, temp_flags);
        let Some(callee) = self.load_local_arg_for_call(callee_slot as usize)? else {
            return Ok(None);
        };
        self.finish_call_with_args(
            scratch_base,
            callee,
            arg0_slot,
            arg1_slot,
            argc,
            temp_arg0,
            temp_arg1,
            discard,
        )
    }

    #[cold]
    #[inline(never)]
    pub(in crate::bytecode::vm) fn op_call_local_contiguous(
        &mut self,
        scratch_base: u16,
        callee_slot: u16,
        argc: usize,
        discard: bool,
    ) -> Result<Option<FrameExit>, RuntimeError> {
        let callee = self.load_local_arg_for_call(callee_slot as usize);
        self.finish_call_contiguous(scratch_base, callee, argc, discard)
    }

    #[cold]
    #[inline(never)]
    pub(in crate::bytecode::vm) fn op_call_global_contiguous(
        &mut self,
        scratch_base: u16,
        str_idx: usize,
        argc: usize,
        discard: bool,
    ) -> Result<Option<FrameExit>, RuntimeError> {
        let owner = self.clone_current_bytecode();
        let reg_code = &owner.reg_code;
        let callee = self.eval_load_global_value(
            &reg_code.strings[str_idx],
            &reg_code.global_caches()[str_idx],
        );
        self.finish_call_contiguous(scratch_base, callee, argc, discard)
    }

    #[allow(clippy::too_many_arguments)]
    #[inline(never)]
    pub(in crate::bytecode) fn op_call_global(
        &mut self,
        scratch_base: u16,
        name: &str,
        cache: &GlobalBindingCache,
        arg0_slot: u16,
        arg1_slot: u16,
        argc: usize,
        temp_flags: u8,
        discard: bool,
    ) -> Result<Option<FrameExit>, RuntimeError> {
        let (temp_arg0, temp_arg1) =
            self.take_call_temp_args(arg0_slot, arg1_slot, argc, temp_flags);
        let Some(callee) = self.eval_load_global_value(name, cache)? else {
            return Ok(None);
        };
        self.finish_call_with_args(
            scratch_base,
            callee,
            arg0_slot,
            arg1_slot,
            argc,
            temp_arg0,
            temp_arg1,
            discard,
        )
    }

    #[inline(never)]
    pub(in crate::bytecode::vm) fn op_store_global_strict(
        &mut self,
        src: u16,
        name: &str,
        cache: &GlobalBindingCache,
    ) -> Result<(), RuntimeError> {
        let value = self.take_reg(src);
        let result = if self.direct_eval_with_stack() {
            self.store_ident_with(name, None, true, value)
        } else {
            self.store_global_strict(name, value)
        };
        if self.handle_runtime_result(result)?.is_some() && self.can_populate_global_cache() {
            self.populate_global_store_cache_and_refresh(cache, name);
        }
        Ok(())
    }

    #[inline(never)]
    pub(in crate::bytecode::vm) fn op_store_global_sloppy(
        &mut self,
        slot: usize,
        src: u16,
        name: &str,
        cache: &GlobalBindingCache,
    ) -> Result<(), RuntimeError> {
        let value = self.take_reg(src);
        let result = if self.direct_eval_with_stack() {
            self.store_ident_with(name, None, false, value)
        } else {
            self.store_global_sloppy_at_slot(slot, name, value)
        };
        if self.handle_runtime_result(result)?.is_some() && self.can_populate_global_cache() {
            self.populate_global_store_cache_and_refresh(cache, name);
        }
        Ok(())
    }

    #[inline(never)]
    pub(in crate::bytecode::vm) fn op_store_local_or_global_sloppy(
        &mut self,
        slot: usize,
        src: u16,
        name: &str,
        cache: &GlobalBindingCache,
    ) -> Result<(), RuntimeError> {
        let value = self.take_reg(src);
        let result = self.store_local_or_global_sloppy(slot, name, value);
        if self.handle_runtime_result(result)?.is_some()
            && cache.sloppy_fallback_slot as usize == slot
            && !self.is_local_initialized(slot)
            && self.can_populate_global_cache()
        {
            self.populate_global_store_cache_and_refresh(cache, name);
        }
        Ok(())
    }

    #[inline(never)]
    pub(in crate::bytecode::vm) fn op_update_global(
        &mut self,
        kind: u8,
        slot: usize,
        op: UpdateOp,
        name: &str,
        cache: &GlobalBindingCache,
    ) -> Result<(), RuntimeError> {
        let is_strict = kind == 0;
        let result = (|| {
            let value = if self.direct_eval_with_stack() {
                self.load_ident_with(name, None, is_strict)?
            } else {
                self.load_global(name)?
            };
            let numeric = self.eval_to_numeric_value(value)?;
            let updated = self.eval_update_value(op, numeric)?;
            match kind {
                0 => {
                    if self.direct_eval_with_stack() {
                        self.store_ident_with(name, None, true, updated)
                    } else {
                        self.store_global_strict(name, updated)
                    }
                }
                1 => {
                    if self.direct_eval_with_stack() {
                        self.store_ident_with(name, None, false, updated)
                    } else {
                        self.store_global_sloppy_at_slot(slot, name, updated)
                    }
                }
                _ => self.store_local_or_global_sloppy(slot, name, updated),
            }
        })();
        if self.handle_runtime_result(result)?.is_some()
            && self.can_populate_global_cache()
            && (kind != 2
                || (cache.sloppy_fallback_slot as usize == slot
                    && !self.is_local_initialized(slot)))
        {
            self.populate_global_store_cache_and_refresh(cache, name);
        }
        Ok(())
    }

    #[inline]
    pub(in crate::bytecode::vm) fn write_dst_or_assign(
        &mut self,
        dst: u16,
        value: Value,
        assign_dst: bool,
    ) -> Result<(), RuntimeError> {
        if assign_dst {
            if self.is_plain_assignable_local(dst) {
                self.write_reg(dst, value);
                crate::diagnostics::count!(authoritative_assign_local_hits);
            } else {
                let res = self.eval_assign_local_op(dst as usize, value);
                if self.handle_runtime_result(res)?.is_some() {
                    self.populate_local_global_store_cache(dst as usize);
                }
            }
        } else {
            self.write_reg(dst, value);
        }
        Ok(())
    }

    #[inline]
    pub(in crate::bytecode::vm) fn eval_load_local_op(
        &mut self,
        slot: usize,
    ) -> Result<Value, RuntimeError> {
        if self.direct_eval_with_stack() && self.current_bytecode().local_is_from_env(slot) {
            let name = self.current_bytecode().locals[slot].name.clone();
            self.load_ident_with(&name, Some(slot), self.current_bytecode().is_strict())
        } else {
            self.load_local(slot)
        }
    }

    #[inline]
    pub(in crate::bytecode::vm) fn eval_assign_local_op(
        &mut self,
        slot: usize,
        value: Value,
    ) -> Result<(), RuntimeError> {
        if self.direct_eval_with_stack() && self.current_bytecode().local_is_from_env(slot) {
            let name = self.current_bytecode().locals[slot].name.clone();
            self.store_ident_with(
                &name,
                Some(slot),
                self.current_bytecode().is_strict(),
                value,
            )
        } else {
            self.assign_local(slot, value)
        }
    }

    #[inline(never)]
    pub(in crate::bytecode::vm) fn op_clear_local(
        &mut self,
        slot: usize,
    ) -> Result<(), RuntimeError> {
        if slot < self.num_locals() && self.local_upvalue_cell(slot).is_none() {
            self.clear_local_slot(slot);
            return Ok(());
        }
        self.clear_local(slot)
    }
}
