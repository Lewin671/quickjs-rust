//! Out-of-line opcode bodies for the register VM dispatch loop.

use super::{FrameExit, FrameProgramView, Vm};
use crate::Bytecode;
use crate::bytecode::global_binding_cache::GlobalBindingCache;
use crate::bytecode::ir::{NamedPropertyCache, PropertyNameId};
use crate::bytecode::reg_code::{
    FLAG_BIN_ASSIGN_DST, FLAG_BIN_LHS_LOCAL, FLAG_BIN_RHS_LOCAL, FLAG_CMP_LHS_LOCAL,
    FLAG_CMP_OP_MASK, FLAG_CMP_POP_FALLTHROUGH, FLAG_CMP_RHS_LOCAL, FLAG_DST_ASSIGN_LOCAL,
    FLAG_SET_DISCARD, FLAG_SET_KEY_LOCAL, FLAG_SET_OBJ_LOCAL, FLAG_SET_STRICT, FLAG_SET_VAL_LOCAL,
    FLAG_SRC_LOCAL, FLAG_UNARY_OP_MASK, FLAG_UNARY_SRC_LOCAL, FLAG_UPDATE_OP_MASK,
    FLAG_UPDATE_POSTFIX, FLAG_UPDATE_PRODUCE_VALUE, NamedGetSite, RegInst, RegOp, decode_binary_op,
    decode_object_property_meta, decode_unary_op, decode_update_op,
};
use crate::bytecode::util::typeof_value;
use crate::{RuntimeError, Value, is_truthy};
use qjs_ast::{BinaryOp, UnaryOp, UpdateOp};

impl Vm<'_, '_> {
    #[inline(never)]
    pub(super) fn run_general_op(
        &mut self,
        inst: RegInst,
        program: &FrameProgramView<'_>,
    ) -> Result<Option<FrameExit>, RuntimeError> {
        let bytecode = program.bytecode;
        let reg_code = program.reg_code;
        match inst.op {
            RegOp::BindingBoundary => {
                let cleanup = (inst.flags & 1) != 0;
                let event = ((inst.flags & 2) != 0).then_some(inst.imm as usize);
                return self.run_binding_boundary(
                    program,
                    event,
                    cleanup,
                    self.active.authoritative_slots,
                );
            }
            RegOp::LoadConst => {
                let Some(value) = bytecode.constants().get(inst.imm as usize) else {
                    return Err(RuntimeError {
                        thrown: None,
                        message: "bytecode constant index out of bounds".to_owned(),
                    });
                };
                self.write_reg(inst.a, value.clone());
            }
            RegOp::LoadLocalOrUndefined => {
                let value = self.load_local_or_undefined(inst.b as usize)?;
                self.write_reg(inst.a, value);
            }
            RegOp::AppendStringLiteralLocal | RegOp::AppendStringLiteralGlobal => {
                self.run_string_append_op(inst, reg_code)?;
            }
            RegOp::ClearReg => {
                self.write_reg(inst.a, Value::undefined());
            }
            RegOp::Dup => {
                let value = crate::bytecode::vm_bindings::clone_local_value(self.peek_reg(inst.b));
                self.write_reg(inst.a, value);
            }
            RegOp::NewArray => {
                let elements = &reg_code.arrays[inst.imm as usize];
                self.new_array(inst.a, inst.b as usize, elements)?;
            }
            RegOp::NewConstArray => {
                let template = &reg_code.const_arrays[inst.imm as usize];
                self.new_const_array(inst.a, template);
            }
            RegOp::ExtendArray => {
                let elements = &reg_code.arrays[inst.imm as usize];
                self.extend_array(inst.a, inst.b as usize, elements)?;
            }
            RegOp::NewObjectLiteral => self.new_object_literal(inst.a),
            RegOp::NewObjectDataLiteral => {
                let shape = reg_code.object_shapes[inst.imm as usize].clone();
                self.new_object_data_literal(inst.a, inst.b as usize, shape)?;
            }
            RegOp::DefineObjectProperty => {
                self.define_object_property(
                    inst.a,
                    inst.b,
                    inst.c,
                    decode_object_property_meta(inst.flags),
                )?;
            }
            RegOp::EnumerateKeys => {
                let cache = &reg_code.enum_caches[inst.imm as usize];
                self.enumerate_keys(inst.a, inst.b, cache)?;
            }
            RegOp::ForInKeyIsEnumerable => {
                self.for_in_key_is_enumerable(inst.a, inst.b, inst.c)?;
            }
            RegOp::Typeof => {
                let value = self.take_reg(inst.b);
                self.write_reg(inst.a, Value::string(typeof_value(value)));
            }
            RegOp::FreshIterationScope => {
                let slots = &reg_code.iter_scopes[inst.imm as usize];
                self.fresh_iteration_scope(slots);
            }
            RegOp::LoadLocal
            | RegOp::ClearLocal
            | RegOp::StoreLocal
            | RegOp::AssignLocal
            | RegOp::StoreConstLocal
            | RegOp::LoadThis
            | RegOp::GetThisPropNamed
            | RegOp::GetThisMethodNamed
            | RegOp::LoadGlobal
            | RegOp::StoreGlobalStrict
            | RegOp::StoreGlobalSloppy
            | RegOp::StoreLocalOrGlobalSloppy
            | RegOp::UpdateGlobal
            | RegOp::GetPropNamed
            | RegOp::GetMethodNamed
            | RegOp::GetPropIndex
            | RegOp::GetProp
            | RegOp::SetProp
            | RegOp::SetPropIndex
            | RegOp::SetPropNamed
            | RegOp::Call
            | RegOp::CallLocal
            | RegOp::CallGlobal
            | RegOp::CallResolved
            | RegOp::CallResolvedGuardedMathUnary
            | RegOp::New
            | RegOp::ToPropertyKeyForAccess
            | RegOp::ToNumeric
            | RegOp::Unary
            | RegOp::Update
            | RegOp::UpdateLocal
            | RegOp::Binary
            | RegOp::Add
            | RegOp::Sub
            | RegOp::Mul
            | RegOp::BinaryConst
            | RegOp::AddConst
            | RegOp::StrictEqConst
            | RegOp::BinaryGlobal
            | RegOp::CompareJumpFalse
            | RegOp::CmpLtJumpFalse
            | RegOp::CompareConstJumpFalse
            | RegOp::CmpConstStrictEqJumpFalse
            | RegOp::CompareGlobalConstJumpFalse
            | RegOp::Jump
            | RegOp::JumpIfFalse
            | RegOp::JumpIfTrue
            | RegOp::JumpIfNotNullish
            | RegOp::Return => {
                return Err(RuntimeError {
                    thrown: None,
                    message: "bytecode opcode is dispatched inline, not generally".to_owned(),
                });
            }
            RegOp::YieldDelegate => return self.op_yield_delegate(inst),
            RegOp::LoadNewTarget
            | RegOp::DefineGlobalVar
            | RegOp::TypeofGlobal
            | RegOp::EnterWith
            | RegOp::ExitWith
            | RegOp::LoadIdentWith
            | RegOp::ResolveIdentWith
            | RegOp::LoadResolvedIdentWith
            | RegOp::StoreIdentWith
            | RegOp::StoreResolvedIdentWith
            | RegOp::TypeofIdentWith
            | RegOp::DeleteIdentWith
            | RegOp::NewTemplateObject
            | RegOp::NewRegExp
            | RegOp::EnterDisposableScope
            | RegOp::RegisterDisposable
            | RegOp::RegisterAsyncDisposable
            | RegOp::DisposeScope
            | RegOp::DisposeAsyncStep
            | RegOp::DisposeAsyncRejected
            | RegOp::SetComputedFunctionName
            | RegOp::CopyObjectSpread
            | RegOp::GetIterator
            | RegOp::GetAsyncIterator
            | RegOp::AsyncIteratorComplete
            | RegOp::IteratorStep
            | RegOp::IteratorRest
            | RegOp::ObjectRestExcluding
            | RegOp::RequireObjectCoercible
            | RegOp::GetPrivate
            | RegOp::SetPrivate
            | RegOp::PrivateIn
            | RegOp::DeleteProp
            | RegOp::DeleteIdent
            | RegOp::RequireCallable
            | RegOp::CallDirectEval
            | RegOp::CallSpread
            | RegOp::CallDirectEvalSpread
            | RegOp::IteratorClose
            | RegOp::NewSpread
            | RegOp::NewFunction
            | RegOp::NewClass
            | RegOp::BeginClass
            | RegOp::DefineClassElement
            | RegOp::FinishClass
            | RegOp::SuperGet
            | RegOp::SuperReference
            | RegOp::SuperGetComputed
            | RegOp::SuperSet
            | RegOp::SuperSetComputed
            | RegOp::SuperMethod
            | RegOp::SuperMethodComputed
            | RegOp::CallResolvedSpread
            | RegOp::SuperCall
            | RegOp::SuperCallSpread
            | RegOp::ToString
            | RegOp::ToPropertyKey
            | RegOp::AbruptJump
            | RegOp::EnterTry
            | RegOp::ExitTry
            | RegOp::BeginFinally
            | RegOp::EndFinally
            | RegOp::ReturnFinalizing
            | RegOp::Throw
            | RegOp::ThrowReferenceError
            | RegOp::FunctionPrologueEnd
            | RegOp::Yield
            | RegOp::Await
            | RegOp::ImportCall
            | RegOp::ImportMeta => {
                return self.run_rare_op(inst, reg_code);
            }
            RegOp::Unreachable => {
                return Err(RuntimeError {
                    thrown: None,
                    message: "executed unreachable bytecode instruction".to_owned(),
                });
            }
        }
        Ok(None)
    }

    #[inline(never)]
    pub(super) fn op_load_local(&mut self, dst: u16, slot: usize) -> Result<(), RuntimeError> {
        let result =
            if self.direct_eval_with_stack() && self.current_bytecode().local_is_from_env(slot) {
                let name = self.current_bytecode().locals[slot].name.clone();
                self.load_ident_with(&name, Some(slot), self.current_bytecode().is_strict())
            } else {
                self.load_local(slot)
            };
        if let Some(value) = self.handle_runtime_result(result)? {
            self.populate_local_global_load_cache(slot);
            self.write_reg(dst, value);
        }
        Ok(())
    }

    #[inline(never)]
    pub(super) fn op_store_local(
        &mut self,
        slot: usize,
        src: u16,
        src_is_local: bool,
    ) -> Result<(), RuntimeError> {
        let value = if src_is_local {
            let load = self.eval_load_local_op(src as usize);
            let Some(v) = self.handle_runtime_result(load)? else {
                return Ok(());
            };
            v
        } else {
            self.take_reg(src)
        };
        let result = self.store_local(slot, value);
        if self.handle_runtime_result(result)?.is_some() {
            self.populate_local_global_store_cache(slot);
        }
        Ok(())
    }

    #[inline(never)]
    pub(super) fn op_assign_local(
        &mut self,
        slot: usize,
        src: u16,
        src_is_local: bool,
    ) -> Result<(), RuntimeError> {
        let value = if src_is_local {
            let load = self.eval_load_local_op(src as usize);
            let Some(v) = self.handle_runtime_result(load)? else {
                return Ok(());
            };
            v
        } else {
            self.take_reg(src)
        };
        let result =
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
            };
        if self.handle_runtime_result(result)?.is_some() {
            self.populate_local_global_store_cache(slot);
        }
        Ok(())
    }

    #[inline(never)]
    pub(super) fn op_store_const_local(
        &mut self,
        constants: &[Value],
        slot: usize,
        const_idx: usize,
        assign: bool,
    ) -> Result<(), RuntimeError> {
        let Some(value) = constants.get(const_idx).cloned() else {
            return Err(RuntimeError {
                thrown: None,
                message: "bytecode constant index out of bounds".to_owned(),
            });
        };
        let result = if assign {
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
        } else {
            self.store_local(slot, value)
        };
        if self.handle_runtime_result(result)?.is_some() {
            self.populate_local_global_store_cache(slot);
        }
        Ok(())
    }

    #[inline(always)]
    fn can_populate_global_cache(&self) -> bool {
        !self.direct_eval_with_stack()
            && !self.has_binding_scope()
            && self.active.active_reference_count == 0
            && self.scope_cursor().is_none()
            && !self.has_module_imports()
    }

    #[inline]
    fn populate_local_global_load_cache(&self, slot: usize) {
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
    fn populate_local_global_store_cache(&self, slot: usize) {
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
    pub(super) fn op_load_this(&mut self, dst: u16) -> Result<(), RuntimeError> {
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

    pub(super) fn eval_load_global_value(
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
    pub(super) fn op_load_global(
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

    #[allow(clippy::too_many_arguments)]
    #[inline(never)]
    pub(super) fn op_call_local(
        &mut self,
        scratch_base: u16,
        callee_slot: u16,
        arg0_slot: u16,
        arg1_slot: u16,
        argc: usize,
        temp_flags: u8,
        discard: bool,
    ) -> Result<Option<FrameExit>, RuntimeError> {
        use super::super::reg_code::{FLAG_CALL_ARG0_TEMP, FLAG_CALL_ARG1_TEMP};
        // Take any temp arguments out of caller registers first so they are
        // cleared even if callee/local-arg resolution throws (or if
        // `scratch_base + 1`/`+ 2` aliases `arg0_slot`/`arg1_slot`).
        let temp_arg1 = if argc >= 2 && (temp_flags & FLAG_CALL_ARG1_TEMP) != 0 {
            Some(self.take_reg(arg1_slot))
        } else {
            None
        };
        let temp_arg0 = if argc >= 1 && (temp_flags & FLAG_CALL_ARG0_TEMP) != 0 {
            Some(self.take_reg(arg0_slot))
        } else {
            None
        };
        // Load callee and arguments into Rust locals before writing into
        // `scratch_base..`: if a later argument load throws and is caught in
        // this frame, `handle_runtime_result` writes the caught exception into
        // `regs[num_locals + handler_depth]` (which aliases `scratch_base` at
        // try-block base depth), so touching `scratch_base` on error would wipe
        // the caught exception value.
        let Some(callee) = self.load_local_arg_for_call(callee_slot as usize)? else {
            return Ok(None);
        };
        let arg0 = if argc >= 1 {
            if let Some(v) = temp_arg0 {
                Some(v)
            } else {
                let Some(v) = self.load_local_arg_for_call(arg0_slot as usize)? else {
                    return Ok(None);
                };
                Some(v)
            }
        } else {
            None
        };
        let arg1 = if argc >= 2 {
            if let Some(v) = temp_arg1 {
                Some(v)
            } else {
                let Some(v) = self.load_local_arg_for_call(arg1_slot as usize)? else {
                    return Ok(None);
                };
                Some(v)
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

    #[cold]
    #[inline(never)]
    pub(super) fn op_call_local_contiguous(
        &mut self,
        scratch_base: u16,
        callee_slot: u16,
        argc: usize,
        discard: bool,
    ) -> Result<Option<FrameExit>, RuntimeError> {
        let callee = match self.load_local_arg_for_call(callee_slot as usize) {
            Ok(Some(callee)) => callee,
            Ok(None) => {
                for k in 0..argc {
                    let _ = self.take_reg(scratch_base + 1 + k as u16);
                }
                return Ok(None);
            }
            Err(err) => {
                for k in 0..argc {
                    let _ = self.take_reg(scratch_base + 1 + k as u16);
                }
                return Err(err);
            }
        };
        self.write_reg(scratch_base, callee);
        self.call_with_discard(scratch_base, scratch_base, argc, discard)
    }

    #[cold]
    #[inline(never)]
    pub(super) fn op_call_global_contiguous(
        &mut self,
        scratch_base: u16,
        str_idx: usize,
        argc: usize,
        discard: bool,
    ) -> Result<Option<FrameExit>, RuntimeError> {
        let owner = self.clone_current_bytecode();
        let reg_code = &owner.reg_code;
        let callee = match self.eval_load_global_value(
            &reg_code.strings[str_idx],
            &reg_code.global_caches()[str_idx],
        ) {
            Ok(Some(callee)) => callee,
            Ok(None) => {
                for k in 0..argc {
                    let _ = self.take_reg(scratch_base + 1 + k as u16);
                }
                return Ok(None);
            }
            Err(err) => {
                for k in 0..argc {
                    let _ = self.take_reg(scratch_base + 1 + k as u16);
                }
                return Err(err);
            }
        };
        self.write_reg(scratch_base, callee);
        self.call_with_discard(scratch_base, scratch_base, argc, discard)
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
        use super::super::reg_code::{FLAG_CALL_ARG0_TEMP, FLAG_CALL_ARG1_TEMP};
        let temp_arg1 = if argc >= 2 && (temp_flags & FLAG_CALL_ARG1_TEMP) != 0 {
            Some(self.take_reg(arg1_slot))
        } else {
            None
        };
        let temp_arg0 = if argc >= 1 && (temp_flags & FLAG_CALL_ARG0_TEMP) != 0 {
            Some(self.take_reg(arg0_slot))
        } else {
            None
        };
        let Some(callee) = self.eval_load_global_value(name, cache)? else {
            return Ok(None);
        };
        let arg0 = if argc >= 1 {
            if let Some(v) = temp_arg0 {
                Some(v)
            } else {
                let Some(v) = self.load_local_arg_for_call(arg0_slot as usize)? else {
                    return Ok(None);
                };
                Some(v)
            }
        } else {
            None
        };
        let arg1 = if argc >= 2 {
            if let Some(v) = temp_arg1 {
                Some(v)
            } else {
                let Some(v) = self.load_local_arg_for_call(arg1_slot as usize)? else {
                    return Ok(None);
                };
                Some(v)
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

    #[inline(never)]
    pub(super) fn op_store_global_strict(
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
            cache.populate_store(self.realm(), name);
            if self.has_global_binding_root()
                && self.active.realm_binding_generation != self.realm().binding_cells().generation()
            {
                self.refresh_authoritative_slots();
            }
        }
        Ok(())
    }

    #[inline(never)]
    pub(super) fn op_store_global_sloppy(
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
            cache.populate_store(self.realm(), name);
            if self.has_global_binding_root()
                && self.active.realm_binding_generation != self.realm().binding_cells().generation()
            {
                self.refresh_authoritative_slots();
            }
        }
        Ok(())
    }

    #[inline(never)]
    pub(super) fn op_store_local_or_global_sloppy(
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
            cache.populate_store(self.realm(), name);
            if self.has_global_binding_root()
                && self.active.realm_binding_generation != self.realm().binding_cells().generation()
            {
                self.refresh_authoritative_slots();
            }
        }
        Ok(())
    }

    #[inline(never)]
    pub(super) fn op_update_global(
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
            cache.populate_store(self.realm(), name);
            if self.has_global_binding_root()
                && self.active.realm_binding_generation != self.realm().binding_cells().generation()
            {
                self.refresh_authoritative_slots();
            }
        }
        Ok(())
    }

    #[inline]
    fn write_dst_or_assign(
        &mut self,
        dst: u16,
        value: Value,
        assign_dst: bool,
    ) -> Result<(), RuntimeError> {
        if assign_dst {
            if dst < 128 && (self.active.fast_assign_locals & (1_u128 << dst)) != 0 {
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

    #[inline(never)]
    pub(super) fn op_get_prop_named(
        &mut self,
        code: &Bytecode,
        dst: u16,
        obj_reg: u16,
        local_slot_reg: u16,
        site: &NamedGetSite,
        flags: u8,
    ) -> Result<(), RuntimeError> {
        let assign_dst = (flags & FLAG_DST_ASSIGN_LOCAL) != 0;
        let result = code
            .linked_property_name(self.realm().atoms(), site.name)
            .and_then(|atom| {
                debug_assert_eq!(atom.js_string(), &site.js_key);
                self.get_named_prop_value(obj_reg, local_slot_reg, &atom, &site.cache)
            });
        if let Some(value) = self.handle_runtime_result(result)? {
            self.write_dst_or_assign(dst, value, assign_dst)?;
        }
        Ok(())
    }

    #[inline(never)]
    pub(super) fn op_get_this_prop_named(
        &mut self,
        code: &Bytecode,
        dst: u16,
        site: &NamedGetSite,
        flags: u8,
    ) -> Result<(), RuntimeError> {
        let assign_dst = (flags & FLAG_DST_ASSIGN_LOCAL) != 0;
        let this_res = self.this_value();
        let Some(object) = self.handle_runtime_result(this_res)? else {
            return Ok(());
        };
        if (object).is_string()
            && site.is_non_index
            && let Some(proto) = self.realm().string_prototype_ref()
            && let Some(value) = site.cache.get(proto)
        {
            self.write_dst_or_assign(dst, value, assign_dst)?;
            return Ok(());
        }
        let result = code
            .linked_property_name(self.realm().atoms(), site.name)
            .and_then(|atom| {
                let _ = &site.js_key;
                self.get_named_prop_of_value_result(object, &atom, &site.cache)
            });
        if let Some(value) = self.handle_runtime_result(result)? {
            self.write_dst_or_assign(dst, value, assign_dst)?;
        }
        Ok(())
    }

    #[inline(never)]
    pub(super) fn op_get_this_method_named(
        &mut self,
        code: &Bytecode,
        dst: u16,
        site: &NamedGetSite,
    ) -> Result<(), RuntimeError> {
        let this_res = self.this_value();
        let Some(object) = self.handle_runtime_result(this_res)? else {
            return Ok(());
        };
        let recv_copy = crate::bytecode::vm_bindings::clone_local_value(&object);
        self.write_reg(dst, recv_copy);
        if (object).is_string()
            && site.is_non_index
            && let Some(proto) = self.realm().string_prototype_ref()
            && let Some(value) = site.cache.get(proto)
        {
            self.write_reg(dst + 1, value);
            return Ok(());
        }
        let result = code
            .linked_property_name(self.realm().atoms(), site.name)
            .and_then(|atom| self.get_named_prop_of_value(dst + 1, object, &atom, &site.cache));
        self.handle_runtime_result(result)?;
        Ok(())
    }

    #[inline(never)]
    pub(super) fn op_get_method_named(
        &mut self,
        code: &Bytecode,
        dst: u16,
        recv_reg: u16,
        local_slot_reg: u16,
        site: &NamedGetSite,
    ) -> Result<(), RuntimeError> {
        let (object, callee_dst) = if local_slot_reg != crate::bytecode::reg_code::NO_REG {
            let slot = local_slot_reg as usize;
            let load_res = if self.direct_eval_with_stack()
                && self.current_bytecode().local_is_from_env(slot)
            {
                let name = self.current_bytecode().locals[slot].name.clone();
                self.load_ident_with(&name, Some(slot), self.current_bytecode().is_strict())
            } else {
                self.load_local(slot)
            };
            let Some(val) = self.handle_runtime_result(load_res)? else {
                return Ok(());
            };
            let recv_copy = crate::bytecode::vm_bindings::clone_local_value(&val);
            self.write_reg(dst, recv_copy);
            (val, dst + 1)
        } else {
            (
                crate::bytecode::vm_bindings::clone_local_value(self.peek_reg(recv_reg)),
                dst,
            )
        };
        if (object).is_string()
            && site.is_non_index
            && let Some(proto) = self.realm().string_prototype_ref()
            && let Some(value) = site.cache.get(proto)
        {
            self.write_reg(callee_dst, value);
            return Ok(());
        }
        let result = code
            .linked_property_name(self.realm().atoms(), site.name)
            .and_then(|atom| self.get_named_prop_of_value(callee_dst, object, &atom, &site.cache));
        self.handle_runtime_result(result)?;
        Ok(())
    }

    #[inline(never)]
    pub(super) fn op_get_prop_index(
        &mut self,
        dst: u16,
        obj_reg: u16,
        local_slot_reg: u16,
        index: usize,
        flags: u8,
    ) -> Result<(), RuntimeError> {
        let assign_dst = (flags & FLAG_DST_ASSIGN_LOCAL) != 0;
        let result = self.get_index_prop_value(obj_reg, local_slot_reg, index);
        if let Some(value) = self.handle_runtime_result(result)? {
            self.write_dst_or_assign(dst, value, assign_dst)?;
        }
        Ok(())
    }

    #[inline]
    pub(super) fn eval_load_local_op(&mut self, slot: usize) -> Result<Value, RuntimeError> {
        if self.direct_eval_with_stack() && self.current_bytecode().local_is_from_env(slot) {
            let name = self.current_bytecode().locals[slot].name.clone();
            self.load_ident_with(&name, Some(slot), self.current_bytecode().is_strict())
        } else {
            self.load_local(slot)
        }
    }

    #[inline]
    fn eval_assign_local_op(&mut self, slot: usize, value: Value) -> Result<(), RuntimeError> {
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

    #[cold]
    #[inline(never)]
    fn try_op_get_elem_lazy_arguments_cold(
        &mut self,
        dst: u16,
        obj_reg: u16,
        key_reg: u16,
        temp_key: Option<&Value>,
        assign_dst: bool,
    ) -> Result<bool, RuntimeError> {
        let lazy_val = {
            let key_ref = temp_key.unwrap_or_else(|| &self.regs()[key_reg as usize]);
            match key_ref.view() {
                crate::ValueView::Number(n) => super::array_index_from_number(n)
                    .and_then(|idx| self.try_read_lazy_arguments_index(obj_reg as usize, idx)),
                crate::ValueView::String(s) if s.eq_str("length") => {
                    self.try_read_lazy_arguments_length(obj_reg as usize)
                }
                _ => None,
            }
        };
        let Some(value) = lazy_val else {
            return Ok(false);
        };
        if assign_dst {
            if dst < 128 && (self.active.fast_assign_locals & (1_u128 << dst)) != 0 {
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
        Ok(true)
    }

    #[inline(never)]
    pub(super) fn op_get_prop(
        &mut self,
        dst: u16,
        obj_reg: u16,
        key_reg: u16,
        flags: u8,
    ) -> Result<(), RuntimeError> {
        let obj_is_local = (flags & 0x01) != 0;
        let key_is_local = (flags & 0x02) != 0;
        let assign_dst = (flags & 0x80) != 0;
        let obj_fast_local = obj_is_local
            && obj_reg < 128
            && (self.active.fast_read_locals & (1_u128 << obj_reg)) != 0;
        let key_fast_local = key_is_local
            && key_reg < 128
            && (self.active.fast_read_locals & (1_u128 << key_reg)) != 0;
        let temp_key = (!key_is_local).then(|| self.take_reg(key_reg));
        let temp_obj = (!obj_is_local).then(|| self.take_reg(obj_reg));
        if obj_is_local
            && !obj_fast_local
            && (self.top_header().flags & super::super::frame_bank::LAZY_ARGUMENTS) != 0
            && (!key_is_local || key_fast_local)
            && self.try_op_get_elem_lazy_arguments_cold(
                dst,
                obj_reg,
                key_reg,
                temp_key.as_ref(),
                assign_dst,
            )?
        {
            return Ok(());
        }
        if (!obj_is_local || obj_fast_local) && (!key_is_local || key_fast_local) {
            let direct = {
                let regs = self.regs();
                let obj_ref = temp_obj.as_ref().unwrap_or_else(|| &regs[obj_reg as usize]);
                let key_ref = temp_key.as_ref().unwrap_or_else(|| &regs[key_reg as usize]);
                match (obj_ref.view(), key_ref.view()) {
                    (crate::ValueView::Object(receiver), crate::ValueView::String(name))
                        if !crate::symbol::is_symbol_primitive(receiver)
                            && !receiver.is_typed_array_exotic()
                            && !receiver.is_module_namespace_exotic() =>
                    {
                        match crate::bytecode::vm_props::ordinary_chain_data_value(receiver, name) {
                            Ok(crate::bytecode::vm_props::DirectPropertyRead::Data(value)) => {
                                Some(value)
                            }
                            Ok(crate::bytecode::vm_props::DirectPropertyRead::Missing) => {
                                Some(Value::undefined())
                            }
                            Ok(crate::bytecode::vm_props::DirectPropertyRead::NeedsSlowPath)
                            | Err(_) => None,
                        }
                    }
                    _ => None,
                }
            };
            if let Some(value) = direct {
                if assign_dst {
                    if dst < 128 && (self.active.fast_assign_locals & (1_u128 << dst)) != 0 {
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
                return Ok(());
            }
        }
        let result = (|| {
            let object = match temp_obj {
                Some(v) => v,
                None if obj_fast_local => {
                    crate::bytecode::vm_bindings::clone_local_value(self.peek_reg(obj_reg))
                }
                None => {
                    let v = self.eval_load_local_op(obj_reg as usize)?;
                    self.populate_local_global_load_cache(obj_reg as usize);
                    v
                }
            };
            let key_value = match temp_key {
                Some(v) => v,
                None if key_fast_local => {
                    crate::bytecode::vm_bindings::clone_local_value(self.peek_reg(key_reg))
                }
                None => {
                    let v = self.eval_load_local_op(key_reg as usize)?;
                    self.populate_local_global_load_cache(key_reg as usize);
                    v
                }
            };
            let value = self.get_prop_values(object, key_value)?;
            if assign_dst {
                if dst < 128 && (self.active.fast_assign_locals & (1_u128 << dst)) != 0 {
                    self.write_reg(dst, value);
                    crate::diagnostics::count!(authoritative_assign_local_hits);
                } else {
                    self.eval_assign_local_op(dst as usize, value)?;
                    self.populate_local_global_store_cache(dst as usize);
                }
            } else {
                self.write_reg(dst, value);
            }
            Ok(())
        })();
        self.handle_runtime_result(result)?;
        Ok(())
    }

    #[inline(never)]
    pub(super) fn op_set_prop(
        &mut self,
        dst: u16,
        key_or_zero: u16,
        val_reg: u16,
        imm: u32,
        flags: u8,
    ) -> Result<(), RuntimeError> {
        let is_strict = (flags & FLAG_SET_STRICT) != 0;
        let obj_is_local = (flags & FLAG_SET_OBJ_LOCAL) != 0;
        let key_is_local = (flags & FLAG_SET_KEY_LOCAL) != 0;
        let val_is_local = (flags & FLAG_SET_VAL_LOCAL) != 0;
        let discard = (flags & FLAG_SET_DISCARD) != 0;
        let temp_val = (!val_is_local).then(|| self.take_reg(val_reg));
        let temp_key = (!key_is_local).then(|| self.take_reg(key_or_zero));
        let temp_obj = (!obj_is_local).then(|| self.take_reg(dst));
        let result = (|| {
            let object = match temp_obj {
                Some(v) => v,
                None => self.eval_load_local_op((imm & 0xffff) as usize)?,
            };
            let key_value = match temp_key {
                Some(v) => v,
                None => self.eval_load_local_op((imm >> 16) as usize)?,
            };
            let value = match temp_val {
                Some(v) => v,
                None => self.eval_load_local_op(val_reg as usize)?,
            };
            self.set_prop_values(dst, object, key_value, value, is_strict, discard)
        })();
        self.handle_runtime_result(result)?;
        Ok(())
    }

    #[inline(never)]
    pub(super) fn op_set_prop_index(
        &mut self,
        dst: u16,
        obj_reg: u16,
        val_reg: u16,
        index: usize,
        flags: u8,
    ) -> Result<(), RuntimeError> {
        let result = self.set_index_prop(dst, obj_reg, val_reg, index, flags);
        self.handle_runtime_result(result)?;
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    #[inline(never)]
    pub(super) fn op_set_prop_named(
        &mut self,
        code: &Bytecode,
        dst: u16,
        obj_reg: u16,
        val_reg: u16,
        key_str: &str,
        name: PropertyNameId,
        cache: Option<&NamedPropertyCache>,
        flags: u8,
    ) -> Result<(), RuntimeError> {
        let is_strict = (flags & 0x01) != 0;
        let obj_is_local = (flags & 0x02) != 0;
        let obj_is_this = (flags & 0x04) != 0;
        let val_is_local = (flags & 0x08) != 0;
        let discard = (flags & 0x80) != 0;
        let temp_val = (!val_is_local).then(|| self.take_reg(val_reg));
        let temp_obj = (!obj_is_local && !obj_is_this).then(|| self.take_reg(obj_reg));
        let result = (|| {
            let object = if obj_is_this {
                self.this_value()?
            } else if obj_is_local {
                self.eval_load_local_op(obj_reg as usize)?
            } else {
                temp_obj.expect("temp obj")
            };
            let value = match temp_val {
                Some(v) => v,
                None => self.eval_load_local_op(val_reg as usize)?,
            };
            let atom = code.linked_property_name(self.realm().atoms(), name)?;
            self.set_named_prop(object, value, key_str, &atom, cache, is_strict)
        })();
        if let Some(written) = self.handle_runtime_result(result)?
            && !discard
        {
            self.write_reg(dst, written);
        }
        Ok(())
    }

    #[inline(never)]
    pub(super) fn op_clear_local(&mut self, slot: usize) -> Result<(), RuntimeError> {
        if slot < self.num_locals() && self.local_upvalue_cell(slot).is_none() {
            self.clear_local_slot(slot);
            return Ok(());
        }
        self.clear_local(slot)
    }

    #[inline(never)]
    pub(super) fn op_to_property_key_for_access(
        &mut self,
        dst: u16,
        src: u16,
        flags: u8,
    ) -> Result<(), RuntimeError> {
        let src_is_local = (flags & FLAG_SRC_LOCAL) != 0;
        let assign_dst = (flags & FLAG_DST_ASSIGN_LOCAL) != 0;
        let value = if src_is_local {
            let load = self.eval_load_local_op(src as usize);
            let Some(v) = self.handle_runtime_result(load)? else {
                return Ok(());
            };
            v
        } else {
            match self.peek_reg(src).view() {
                crate::ValueView::Number(number)
                    if crate::bytecode::vm_props::array_index_from_number(number).is_some() =>
                {
                    if assign_dst || dst != src {
                        let value = self.take_reg(src);
                        self.write_dst_or_assign(dst, value, assign_dst)?;
                    }
                    return Ok(());
                }
                crate::ValueView::String(_) => {
                    if assign_dst || dst != src {
                        let value = self.take_reg(src);
                        self.write_dst_or_assign(dst, value, assign_dst)?;
                    }
                    return Ok(());
                }
                _ => self.take_reg(src),
            }
        };
        if matches!(
            (value).view(),
            crate::ValueView::String(_) | crate::ValueView::Number(_)
        ) {
            if let Some(number) = (value).as_number()
                && crate::bytecode::vm_props::array_index_from_number(number).is_some()
            {
                self.write_dst_or_assign(dst, value, assign_dst)?;
                return Ok(());
            }
            if (value).is_string() {
                self.write_dst_or_assign(dst, value, assign_dst)?;
                return Ok(());
            }
        }
        let result = self.coerce_property_key(value);
        if let Some(key) = self.handle_runtime_result(result)? {
            self.write_dst_or_assign(dst, key.into_value(), assign_dst)?;
        }
        Ok(())
    }

    #[inline(never)]
    pub(super) fn op_to_numeric(&mut self, dst: u16, src: u16) -> Result<(), RuntimeError> {
        let value = self.take_reg(src);
        let result = self.eval_to_numeric_value(value);
        if let Some(value) = self.handle_runtime_result(result)? {
            self.write_reg(dst, value);
        }
        Ok(())
    }

    #[inline(never)]
    pub(super) fn op_unary(&mut self, dst: u16, src: u16, flags: u8) -> Result<(), RuntimeError> {
        let op: UnaryOp = decode_unary_op(flags & FLAG_UNARY_OP_MASK);
        let src_is_local = (flags & FLAG_UNARY_SRC_LOCAL) != 0;
        let assign_dst = (flags & FLAG_DST_ASSIGN_LOCAL) != 0;
        let value = if src_is_local {
            let load = self.eval_load_local_op(src as usize);
            let Some(v) = self.handle_runtime_result(load)? else {
                return Ok(());
            };
            v
        } else {
            self.take_reg(src)
        };
        let result = self.eval_unary_value(op, value);
        if let Some(value) = self.handle_runtime_result(result)? {
            self.write_dst_or_assign(dst, value, assign_dst)?;
        }
        Ok(())
    }

    #[inline(never)]
    pub(super) fn op_update(
        &mut self,
        dst: u16,
        src: u16,
        op: UpdateOp,
    ) -> Result<(), RuntimeError> {
        let value = self.take_reg(src);
        let result = self.eval_update_value(op, value);
        if let Some(value) = self.handle_runtime_result(result)? {
            self.write_reg(dst, value);
        }
        Ok(())
    }

    #[inline(never)]
    pub(super) fn op_binary(
        &mut self,
        dst: u16,
        left_reg: u16,
        right_reg: u16,
        op: BinaryOp,
        flags: u8,
    ) -> Result<(), RuntimeError> {
        let lhs_local = (flags & FLAG_BIN_LHS_LOCAL) != 0;
        let rhs_local = (flags & FLAG_BIN_RHS_LOCAL) != 0;
        let assign_dst = (flags & FLAG_BIN_ASSIGN_DST) != 0;
        let temp_right = (!rhs_local).then(|| self.take_reg(right_reg));
        let temp_left = (!lhs_local).then(|| self.take_reg(left_reg));
        let result = (|| {
            let left = match temp_left {
                Some(v) => v,
                None => {
                    let v = self.eval_load_local_op(left_reg as usize)?;
                    self.populate_local_global_load_cache(left_reg as usize);
                    v
                }
            };
            let right = match temp_right {
                Some(v) => v,
                None => {
                    let v = self.eval_load_local_op(right_reg as usize)?;
                    self.populate_local_global_load_cache(right_reg as usize);
                    v
                }
            };
            let value = self.eval_binary_values_with_fused_target(
                left,
                op,
                right,
                assign_dst.then_some(dst as usize),
            )?;
            if assign_dst {
                let slot = dst as usize;
                self.eval_assign_local_op(slot, value)?;
                self.populate_local_global_store_cache(slot);
                Ok(None)
            } else {
                Ok(Some(value))
            }
        })();
        if let Some(Some(value)) = self.handle_runtime_result(result)? {
            self.write_reg(dst, value);
        }
        Ok(())
    }

    #[inline(never)]
    pub(super) fn op_binary_const(
        &mut self,
        constants: &[Value],
        dst: u16,
        left_reg: u16,
        const_idx: usize,
        op: BinaryOp,
        flags: u8,
    ) -> Result<(), RuntimeError> {
        let lhs_local = (flags & FLAG_BIN_LHS_LOCAL) != 0;
        let assign_dst = (flags & FLAG_BIN_ASSIGN_DST) != 0;
        let temp_left = (!lhs_local).then(|| self.take_reg(left_reg));
        let result = (|| {
            let left = match temp_left {
                Some(v) => v,
                None => {
                    let v = self.eval_load_local_op(left_reg as usize)?;
                    self.populate_local_global_load_cache(left_reg as usize);
                    v
                }
            };
            let Some(right) = constants.get(const_idx).cloned() else {
                return Err(RuntimeError {
                    thrown: None,
                    message: "bytecode constant index out of bounds".to_owned(),
                });
            };
            let value = self.eval_binary_values_with_fused_target(
                left,
                op,
                right,
                assign_dst.then_some(dst as usize),
            )?;
            if assign_dst {
                let slot = dst as usize;
                self.eval_assign_local_op(slot, value)?;
                self.populate_local_global_store_cache(slot);
                Ok(None)
            } else {
                Ok(Some(value))
            }
        })();
        if let Some(Some(value)) = self.handle_runtime_result(result)? {
            self.write_reg(dst, value);
        }
        Ok(())
    }

    #[inline(never)]
    pub(super) fn op_compare_jump_false(
        &mut self,
        dst: u16,
        left_reg: u16,
        right_reg: u16,
        flags: u8,
        target: usize,
    ) -> Result<(), RuntimeError> {
        let op = decode_binary_op(flags & FLAG_CMP_OP_MASK);
        let lhs_local = (flags & FLAG_CMP_LHS_LOCAL) != 0;
        let rhs_local = (flags & FLAG_CMP_RHS_LOCAL) != 0;
        let pop_fallthrough = (flags & FLAG_CMP_POP_FALLTHROUGH) != 0;
        let temp_right = (!rhs_local).then(|| self.take_reg(right_reg));
        let temp_left = (!lhs_local).then(|| self.take_reg(left_reg));
        let result = (|| {
            let left = match temp_left {
                Some(v) => v,
                None => {
                    let v = self.eval_load_local_op(left_reg as usize)?;
                    self.populate_local_global_load_cache(left_reg as usize);
                    v
                }
            };
            let right = match temp_right {
                Some(v) => v,
                None => {
                    let v = self.eval_load_local_op(right_reg as usize)?;
                    self.populate_local_global_load_cache(right_reg as usize);
                    v
                }
            };
            self.eval_binary_values(left, op, right)
        })();
        let Some(value) = self.handle_runtime_result(result)? else {
            return Ok(());
        };
        let cond = is_truthy(&value);
        if !cond || !pop_fallthrough {
            self.write_reg(dst, value);
        }
        if !cond {
            if target < self.ip() {
                crate::diagnostics::count!(loop_backedges);
                self.runtime.stack_policy.poll_interrupt()?;
            }
            self.set_ip(target);
        }
        Ok(())
    }

    #[inline(never)]
    pub(super) fn op_update_local(
        &mut self,
        slot: usize,
        dst: u16,
        flags: u8,
    ) -> Result<(), RuntimeError> {
        let op = decode_update_op(flags & FLAG_UPDATE_OP_MASK);
        let produce_value = (flags & FLAG_UPDATE_PRODUCE_VALUE) != 0;
        let postfix = (flags & FLAG_UPDATE_POSTFIX) != 0;
        if !produce_value
            && self.active.active_reference_count == 0
            && slot < 128
            && self.try_update_captured_number(slot, op)
        {
            return Ok(());
        }
        let result = (|| {
            let value = self.eval_load_local_op(slot)?;
            let numeric = self.eval_to_numeric_value(value)?;
            let updated = self.eval_update_value(op, numeric.clone())?;
            let out = if produce_value {
                Some(if postfix { numeric } else { updated.clone() })
            } else {
                None
            };
            self.eval_assign_local_op(slot, updated)?;
            Ok(out)
        })();
        if let Some(out) = self.handle_runtime_result(result)? {
            self.populate_local_global_store_cache(slot);
            if let Some(value) = out {
                self.write_reg(dst, value);
            }
        }
        Ok(())
    }

    #[inline(never)]
    pub(super) fn op_compare_const_jump_false(
        &mut self,
        constants: &[Value],
        dst: u16,
        left_reg: u16,
        const_idx: usize,
        flags: u8,
        target: usize,
    ) -> Result<(), RuntimeError> {
        let op = decode_binary_op(flags & FLAG_CMP_OP_MASK);
        let lhs_local = (flags & FLAG_CMP_LHS_LOCAL) != 0;
        let pop_fallthrough = (flags & FLAG_CMP_POP_FALLTHROUGH) != 0;
        let temp_left = (!lhs_local).then(|| self.take_reg(left_reg));
        let result = (|| {
            let left = match temp_left {
                Some(v) => v,
                None => {
                    let v = self.eval_load_local_op(left_reg as usize)?;
                    self.populate_local_global_load_cache(left_reg as usize);
                    v
                }
            };
            let Some(right) = constants.get(const_idx).cloned() else {
                return Err(RuntimeError {
                    thrown: None,
                    message: "bytecode constant index out of bounds".to_owned(),
                });
            };
            self.eval_binary_values(left, op, right)
        })();
        let Some(value) = self.handle_runtime_result(result)? else {
            return Ok(());
        };
        let cond = is_truthy(&value);
        if !cond || !pop_fallthrough {
            self.write_reg(dst, value);
        }
        if !cond {
            if target < self.ip() {
                crate::diagnostics::count!(loop_backedges);
                self.runtime.stack_policy.poll_interrupt()?;
            }
            self.set_ip(target);
        }
        Ok(())
    }

    #[inline(never)]
    pub(super) fn op_jump_if_local(
        &mut self,
        op: RegOp,
        slot: usize,
        target: usize,
    ) -> Result<(), RuntimeError> {
        let load = self.eval_load_local_op(slot);
        let Some(value) = self.handle_runtime_result(load)? else {
            return Ok(());
        };
        let take = match op {
            RegOp::JumpIfFalse => !is_truthy(&value),
            RegOp::JumpIfTrue => is_truthy(&value),
            RegOp::JumpIfNotNullish => !value.is_nullish(),
            _ => unreachable!("non-branch passed to op_jump_if_local"),
        };
        if take {
            if target < self.ip() {
                crate::diagnostics::count!(loop_backedges);
                self.runtime.stack_policy.poll_interrupt()?;
            }
            self.set_ip(target);
        }
        Ok(())
    }

    #[inline(never)]
    pub(super) fn op_require_object_coercible(
        &mut self,
        reg: u16,
        flags: u8,
    ) -> Result<(), RuntimeError> {
        if (flags & FLAG_SRC_LOCAL) != 0 {
            let load = self.eval_load_local_op(reg as usize);
            let Some(value) = self.handle_runtime_result(load)? else {
                return Ok(());
            };
            if value.is_nullish() {
                let result: Result<(), RuntimeError> = Err(RuntimeError {
                    thrown: None,
                    message: "TypeError: cannot destructure undefined or null".to_owned(),
                });
                self.handle_runtime_result(result)?;
            }
            return Ok(());
        }
        self.require_object_coercible(reg)
    }

    #[allow(clippy::too_many_arguments)]
    #[inline(never)]
    pub(super) fn op_binary_global(
        &mut self,
        constants: &[Value],
        strings: &[String],
        global_caches: &[GlobalBindingCache],
        dst: u16,
        lhs_idx: usize,
        rhs_idx: usize,
        rhs_kind: u8,
        op: BinaryOp,
        store_mode: u8,
    ) -> Result<(), RuntimeError> {
        let (left, right) = if rhs_kind == 3 {
            let res = self.eval_load_local_op(lhs_idx);
            let Some(left) = self.handle_runtime_result(res)? else {
                return Ok(());
            };
            self.populate_local_global_load_cache(lhs_idx);
            let Some(right) =
                self.eval_load_global_value(&strings[rhs_idx], &global_caches[rhs_idx])?
            else {
                return Ok(());
            };
            (left, right)
        } else {
            let Some(left) =
                self.eval_load_global_value(&strings[lhs_idx], &global_caches[lhs_idx])?
            else {
                return Ok(());
            };
            let right = match rhs_kind {
                0 => {
                    let Some(val) =
                        self.eval_load_global_value(&strings[rhs_idx], &global_caches[rhs_idx])?
                    else {
                        return Ok(());
                    };
                    val
                }
                1 => {
                    let res = self.eval_load_local_op(rhs_idx);
                    let Some(val) = self.handle_runtime_result(res)? else {
                        return Ok(());
                    };
                    self.populate_local_global_load_cache(rhs_idx);
                    val
                }
                _ => {
                    let Some(val) = constants.get(rhs_idx).cloned() else {
                        return Err(RuntimeError {
                            thrown: None,
                            message: "bytecode constant index out of bounds".to_owned(),
                        });
                    };
                    val
                }
            };
            (left, right)
        };
        let assign_dst = store_mode == 1;
        let result = (|| {
            if op == BinaryOp::Add
                && store_mode >= 2
                && !self.direct_eval_with_stack()
                && super::super::vm_string_append::is_appendable(&right)
                && let crate::ValueView::String(left_str) = left.view()
            {
                let fallback_slot = (store_mode == 4).then_some(dst as usize);
                self.prepare_fused_global_string_reuse(&strings[lhs_idx], fallback_slot, left_str);
            }
            let value = self.eval_binary_values_with_fused_target(
                left,
                op,
                right,
                assign_dst.then_some(dst as usize),
            )?;
            match store_mode {
                0 => Ok(Some(value)),
                1 => {
                    let slot = dst as usize;
                    self.eval_assign_local_op(slot, value)?;
                    self.populate_local_global_store_cache(slot);
                    Ok(None)
                }
                2 => {
                    let name = &strings[lhs_idx];
                    if self.direct_eval_with_stack() {
                        self.store_ident_with(name, None, true, value)?;
                    } else {
                        self.store_global_strict(name, value)?;
                    }
                    Ok(None)
                }
                3 => {
                    let name = &strings[lhs_idx];
                    if self.direct_eval_with_stack() {
                        self.store_ident_with(name, None, false, value)?;
                    } else {
                        self.store_global_sloppy_at_slot(dst as usize, name, value)?;
                    }
                    Ok(None)
                }
                _ => {
                    let name = &strings[lhs_idx];
                    self.store_local_or_global_sloppy(dst as usize, name, value)?;
                    Ok(None)
                }
            }
        })();
        if let Some(maybe_val) = self.handle_runtime_result(result)? {
            if let Some(value) = maybe_val {
                self.write_reg(dst, value);
            } else if store_mode >= 2
                && self.can_populate_global_cache()
                && (store_mode != 4
                    || (global_caches[lhs_idx].sloppy_fallback_slot == dst
                        && !self.is_local_initialized(dst as usize)))
            {
                global_caches[lhs_idx].populate_store(self.realm(), &strings[lhs_idx]);
                if self.has_global_binding_root()
                    && self.active.realm_binding_generation
                        != self.realm().binding_cells().generation()
                {
                    self.refresh_authoritative_slots();
                }
            }
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    #[inline(never)]
    pub(super) fn op_compare_global_const_jump_false(
        &mut self,
        constants: &[Value],
        dst: u16,
        name: &str,
        cache: &GlobalBindingCache,
        const_idx: usize,
        op: BinaryOp,
        target: usize,
    ) -> Result<(), RuntimeError> {
        let Some(left) = self.eval_load_global_value(name, cache)? else {
            return Ok(());
        };
        let Some(right) = constants.get(const_idx).cloned() else {
            return Err(RuntimeError {
                thrown: None,
                message: "bytecode constant index out of bounds".to_owned(),
            });
        };
        let result = self.eval_binary_values(left, op, right);
        let Some(value) = self.handle_runtime_result(result)? else {
            return Ok(());
        };
        if !is_truthy(&value) {
            self.write_reg(dst, value);
            if target < self.ip() {
                crate::diagnostics::count!(loop_backedges);
                self.runtime.stack_policy.poll_interrupt()?;
            }
            self.set_ip(target);
        }
        Ok(())
    }

    #[inline(never)]
    pub(super) fn op_return(
        &mut self,
        reg: u16,
        src_is_local: bool,
    ) -> Result<Option<Value>, RuntimeError> {
        let value = if src_is_local {
            let load = self.eval_load_local_op(reg as usize);
            let Some(v) = self.handle_runtime_result(load)? else {
                return Ok(None);
            };
            v
        } else {
            self.take_reg(reg)
        };
        if self.current_bytecode().reg_code.positional_try {
            // Plain `Return` is emitted only where no live handler has a
            // finalizer; `ReturnFinalizing` covers the rest.
            return Ok(Some(self.return_unobserved(value)));
        }
        self.return_value(value)
    }
}
