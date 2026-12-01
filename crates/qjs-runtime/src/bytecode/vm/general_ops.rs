//! Out-of-line opcode bodies for the register VM dispatch loop.

use super::{FrameExit, FrameProgramView, Vm, VmFrame};
use crate::Bytecode;
use crate::bytecode::global_binding_cache::GlobalBindingCache;
use crate::bytecode::ir::{NamedPropertyCache, PropertyNameId};
use crate::bytecode::reg_code::{NamedGetSite, RegInst, RegOp, decode_object_property_meta};
use crate::bytecode::util::typeof_value;
use crate::{RuntimeError, Value, is_truthy};
use qjs_ast::{BinaryOp, UnaryOp, UpdateOp};

impl<'a, F: VmFrame<'a>> Vm<'a, '_, F> {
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
                    self.current.authoritative_slots,
                );
            }
            RegOp::LoadConst => {
                let Some(value) = bytecode.constants.get(inst.imm as usize) else {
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
                self.write_reg(inst.a, Value::Undefined);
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
                self.write_reg(inst.a, Value::String(typeof_value(value)));
            }
            RegOp::FreshIterationScope => {
                let slots = &reg_code.iter_scopes[inst.imm as usize];
                self.fresh_iteration_scope(slots);
            }
            RegOp::LoadLocal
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
            | RegOp::CallResolved
            | RegOp::CallResolvedGuardedMathUnary
            | RegOp::New
            | RegOp::ToNumeric
            | RegOp::Unary
            | RegOp::Update
            | RegOp::UpdateLocal
            | RegOp::Binary
            | RegOp::BinaryLocals
            | RegOp::BinaryLocalConst
            | RegOp::CompareJumpFalse
            | RegOp::CompareLocalsJumpFalse
            | RegOp::CompareLocalConstJumpFalse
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
            RegOp::LoadNewTarget
            | RegOp::ClearLocal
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
            | RegOp::ToPropertyKeyForAccess
            | RegOp::AbruptJump
            | RegOp::EnterTry
            | RegOp::ExitTry
            | RegOp::BeginFinally
            | RegOp::EndFinally
            | RegOp::Throw
            | RegOp::ThrowReferenceError
            | RegOp::FunctionPrologueEnd
            | RegOp::Yield
            | RegOp::Await
            | RegOp::YieldDelegate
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
        let result = if self.direct_eval_with_stack && self.bytecode.local_is_from_env(slot) {
            let name = self.bytecode.locals[slot].name.clone();
            self.load_ident_with(&name, Some(slot), self.bytecode.is_strict())
        } else {
            self.load_local(slot)
        };
        if let Some(value) = self.handle_runtime_result(result)? {
            self.write_reg(dst, value);
        }
        Ok(())
    }

    #[inline(never)]
    pub(super) fn op_store_local(&mut self, slot: usize, src: u16) -> Result<(), RuntimeError> {
        let value = self.take_reg(src);
        let result = self.store_local(slot, value);
        self.handle_runtime_result(result)?;
        Ok(())
    }

    #[inline(never)]
    pub(super) fn op_assign_local(&mut self, slot: usize, src: u16) -> Result<(), RuntimeError> {
        let value = self.take_reg(src);
        let result = if self.direct_eval_with_stack && self.bytecode.local_is_from_env(slot) {
            let name = self.bytecode.locals[slot].name.clone();
            self.store_ident_with(&name, Some(slot), self.bytecode.is_strict(), value)
        } else {
            self.assign_local(slot, value)
        };
        self.handle_runtime_result(result)?;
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
            if self.direct_eval_with_stack && self.bytecode.local_is_from_env(slot) {
                let name = self.bytecode.locals[slot].name.clone();
                self.store_ident_with(&name, Some(slot), self.bytecode.is_strict(), value)
            } else {
                self.assign_local(slot, value)
            }
        } else {
            self.store_local(slot, value)
        };
        self.handle_runtime_result(result)?;
        Ok(())
    }

    #[inline(always)]
    fn can_populate_global_cache(&self) -> bool {
        !self.direct_eval_with_stack
            && !self.has_binding_scope()
            && self.active_reference_count == 0
            && self.env.scope_cursor().is_none()
            && !self.env.has_module_imports()
    }

    #[inline(never)]
    pub(super) fn op_load_this(&mut self, dst: u16) -> Result<(), RuntimeError> {
        let result = self.env.this_value();
        if let Some(value) = self.handle_runtime_result(result)? {
            self.write_reg(dst, value);
        }
        Ok(())
    }

    #[inline(never)]
    pub(super) fn op_load_global(
        &mut self,
        dst: u16,
        name: &str,
        cache: &GlobalBindingCache,
    ) -> Result<(), RuntimeError> {
        let result = if self.direct_eval_with_stack {
            self.load_ident_with(name, None, self.bytecode.is_strict())
        } else {
            self.load_global(name)
        };
        if let Some(value) = self.handle_runtime_result(result)? {
            if self.can_populate_global_cache()
                && (self.env.has_global_binding_root() || !cache.has_global_hoist_slot)
            {
                cache.populate_load(self.realm(), name);
            }
            self.write_reg(dst, value);
        }
        Ok(())
    }

    #[inline(never)]
    pub(super) fn op_store_global_strict(
        &mut self,
        src: u16,
        name: &str,
        cache: &GlobalBindingCache,
    ) -> Result<(), RuntimeError> {
        let value = self.take_reg(src);
        let result = if self.direct_eval_with_stack {
            self.store_ident_with(name, None, true, value)
        } else {
            self.store_global_strict(name, value)
        };
        if self.handle_runtime_result(result)?.is_some() && self.can_populate_global_cache() {
            cache.populate_store(self.realm(), name);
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
        let result = if self.direct_eval_with_stack {
            self.store_ident_with(name, None, false, value)
        } else {
            self.store_global_sloppy_at_slot(slot, name, value)
        };
        if self.handle_runtime_result(result)?.is_some() && self.can_populate_global_cache() {
            cache.populate_store(self.realm(), name);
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
            let value = if self.direct_eval_with_stack {
                self.load_ident_with(name, None, is_strict)?
            } else {
                self.load_global(name)?
            };
            let numeric = self.eval_to_numeric_value(value)?;
            let updated = self.eval_update_value(op, numeric)?;
            match kind {
                0 => {
                    if self.direct_eval_with_stack {
                        self.store_ident_with(name, None, true, updated)
                    } else {
                        self.store_global_strict(name, updated)
                    }
                }
                1 => {
                    if self.direct_eval_with_stack {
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
        }
        Ok(())
    }

    #[inline(never)]
    pub(super) fn op_get_prop_named(
        &mut self,
        code: &Bytecode,
        dst: u16,
        obj_reg: u16,
        site: &NamedGetSite,
    ) -> Result<(), RuntimeError> {
        let result = code
            .linked_property_name(self.current.realm().atoms(), site.name)
            .and_then(|atom| {
                debug_assert_eq!(atom.js_string(), &site.js_key);
                self.get_named_prop(dst, obj_reg, &atom, &site.cache)
            });
        self.handle_runtime_result(result)?;
        Ok(())
    }

    #[inline(never)]
    pub(super) fn op_get_this_prop_named(
        &mut self,
        code: &Bytecode,
        dst: u16,
        site: &NamedGetSite,
    ) -> Result<(), RuntimeError> {
        let this_res = self.env.this_value();
        let Some(object) = self.handle_runtime_result(this_res)? else {
            return Ok(());
        };
        if matches!(&object, Value::String(_))
            && site.is_non_index
            && let Some(proto) = self.realm().string_prototype_ref()
            && let Some(value) = site.cache.get(proto)
        {
            self.write_reg(dst, value);
            return Ok(());
        }
        let result = code
            .linked_property_name(self.current.realm().atoms(), site.name)
            .and_then(|atom| {
                let _ = &site.js_key;
                self.get_named_prop_of_value(dst, object, &atom, &site.cache)
            });
        self.handle_runtime_result(result)?;
        Ok(())
    }

    #[inline(never)]
    pub(super) fn op_get_this_method_named(
        &mut self,
        code: &Bytecode,
        dst: u16,
        site: &NamedGetSite,
    ) -> Result<(), RuntimeError> {
        let this_res = self.env.this_value();
        let Some(object) = self.handle_runtime_result(this_res)? else {
            return Ok(());
        };
        let recv_copy = crate::bytecode::vm_bindings::clone_local_value(&object);
        self.write_reg(dst, recv_copy);
        if matches!(&object, Value::String(_))
            && site.is_non_index
            && let Some(proto) = self.realm().string_prototype_ref()
            && let Some(value) = site.cache.get(proto)
        {
            self.write_reg(dst + 1, value);
            return Ok(());
        }
        let result = code
            .linked_property_name(self.current.realm().atoms(), site.name)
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
            let load_res = if self.direct_eval_with_stack && self.bytecode.local_is_from_env(slot) {
                let name = self.bytecode.locals[slot].name.clone();
                self.load_ident_with(&name, Some(slot), self.bytecode.is_strict())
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
        if matches!(&object, Value::String(_))
            && site.is_non_index
            && let Some(proto) = self.realm().string_prototype_ref()
            && let Some(value) = site.cache.get(proto)
        {
            self.write_reg(callee_dst, value);
            return Ok(());
        }
        let result = code
            .linked_property_name(self.current.realm().atoms(), site.name)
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
    ) -> Result<(), RuntimeError> {
        let result = self.get_index_prop(dst, obj_reg, local_slot_reg, index);
        self.handle_runtime_result(result)?;
        Ok(())
    }

    #[inline(never)]
    pub(super) fn op_get_prop(
        &mut self,
        dst: u16,
        obj_reg: u16,
        key_reg: u16,
    ) -> Result<(), RuntimeError> {
        let result = self.get_prop(dst, obj_reg, key_reg);
        self.handle_runtime_result(result)?;
        Ok(())
    }

    #[inline(never)]
    pub(super) fn op_set_prop(
        &mut self,
        dst: u16,
        obj_reg: u16,
        key_reg: u16,
        val_reg: u16,
        is_strict: bool,
        discard: bool,
    ) -> Result<(), RuntimeError> {
        let result = self.set_prop(dst, obj_reg, key_reg, val_reg, is_strict, discard);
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
        is_strict: bool,
        discard: bool,
    ) -> Result<(), RuntimeError> {
        let result = self.set_index_prop(dst, obj_reg, val_reg, index, is_strict, discard);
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
        is_strict: bool,
        discard: bool,
    ) -> Result<(), RuntimeError> {
        let value = self.take_reg(val_reg);
        let object = self.take_reg(obj_reg);
        let result = code
            .linked_property_name(self.current.realm().atoms(), name)
            .and_then(|atom| self.set_named_prop(object, value, key_str, &atom, cache, is_strict));
        if let Some(written) = self.handle_runtime_result(result)?
            && !discard
        {
            self.write_reg(dst, written);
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
    pub(super) fn op_unary(&mut self, dst: u16, src: u16, op: UnaryOp) -> Result<(), RuntimeError> {
        let value = self.take_reg(src);
        let result = self.eval_unary_value(op, value);
        if let Some(value) = self.handle_runtime_result(result)? {
            self.write_reg(dst, value);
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
        assign_dst: bool,
    ) -> Result<(), RuntimeError> {
        let right = self.take_reg(right_reg);
        let left = self.take_reg(left_reg);
        let result = (|| {
            let value = self.eval_binary_values_with_fused_target(
                left,
                op,
                right,
                assign_dst.then_some(dst as usize),
            )?;
            if assign_dst {
                let slot = dst as usize;
                if self.direct_eval_with_stack && self.bytecode.local_is_from_env(slot) {
                    let name = self.bytecode.locals[slot].name.clone();
                    self.store_ident_with(&name, Some(slot), self.bytecode.is_strict(), value)?;
                } else {
                    self.assign_local(slot, value)?;
                }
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
    pub(super) fn op_binary_locals(
        &mut self,
        dst: u16,
        lhs_slot: usize,
        rhs_slot: usize,
        op: BinaryOp,
        assign_dst: bool,
    ) -> Result<(), RuntimeError> {
        let result = (|| {
            let left = if self.direct_eval_with_stack && self.bytecode.local_is_from_env(lhs_slot) {
                let name = self.bytecode.locals[lhs_slot].name.clone();
                self.load_ident_with(&name, Some(lhs_slot), self.bytecode.is_strict())?
            } else {
                self.load_local(lhs_slot)?
            };
            let right = if self.direct_eval_with_stack && self.bytecode.local_is_from_env(rhs_slot)
            {
                let name = self.bytecode.locals[rhs_slot].name.clone();
                self.load_ident_with(&name, Some(rhs_slot), self.bytecode.is_strict())?
            } else {
                self.load_local(rhs_slot)?
            };
            let value = self.eval_binary_values_with_fused_target(
                left,
                op,
                right,
                assign_dst.then_some(dst as usize),
            )?;
            if assign_dst {
                let slot = dst as usize;
                if self.direct_eval_with_stack && self.bytecode.local_is_from_env(slot) {
                    let name = self.bytecode.locals[slot].name.clone();
                    self.store_ident_with(&name, Some(slot), self.bytecode.is_strict(), value)?;
                } else {
                    self.assign_local(slot, value)?;
                }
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
    pub(super) fn op_binary_local_const(
        &mut self,
        constants: &[Value],
        dst: u16,
        lhs_slot: usize,
        const_idx: usize,
        op: BinaryOp,
        assign_dst: bool,
    ) -> Result<(), RuntimeError> {
        let result = (|| {
            let left = if self.direct_eval_with_stack && self.bytecode.local_is_from_env(lhs_slot) {
                let name = self.bytecode.locals[lhs_slot].name.clone();
                self.load_ident_with(&name, Some(lhs_slot), self.bytecode.is_strict())?
            } else {
                self.load_local(lhs_slot)?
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
                if self.direct_eval_with_stack && self.bytecode.local_is_from_env(slot) {
                    let name = self.bytecode.locals[slot].name.clone();
                    self.store_ident_with(&name, Some(slot), self.bytecode.is_strict(), value)?;
                } else {
                    self.assign_local(slot, value)?;
                }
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
        op: BinaryOp,
        target: usize,
    ) -> Result<(), RuntimeError> {
        let right = self.take_reg(right_reg);
        let left = self.take_reg(left_reg);
        let result = self.eval_binary_values(left, op, right);
        let Some(value) = self.handle_runtime_result(result)? else {
            return Ok(());
        };
        let cond = is_truthy(&value);
        self.write_reg(dst, value);
        if !cond {
            if target < self.ip {
                crate::diagnostics::count!(loop_backedges);
                self.runtime.stack_policy.poll_interrupt()?;
            }
            self.ip = target;
        }
        Ok(())
    }

    #[inline(never)]
    pub(super) fn op_update_local(
        &mut self,
        slot: usize,
        op: UpdateOp,
    ) -> Result<(), RuntimeError> {
        let result = (|| {
            let value = if self.direct_eval_with_stack && self.bytecode.local_is_from_env(slot) {
                let name = self.bytecode.locals[slot].name.clone();
                self.load_ident_with(&name, Some(slot), self.bytecode.is_strict())?
            } else {
                self.load_local(slot)?
            };
            let numeric = self.eval_to_numeric_value(value)?;
            let updated = self.eval_update_value(op, numeric)?;
            if self.direct_eval_with_stack && self.bytecode.local_is_from_env(slot) {
                let name = self.bytecode.locals[slot].name.clone();
                self.store_ident_with(&name, Some(slot), self.bytecode.is_strict(), updated)
            } else {
                self.assign_local(slot, updated)
            }
        })();
        self.handle_runtime_result(result)?;
        Ok(())
    }

    #[inline(never)]
    pub(super) fn op_compare_locals_jump_false(
        &mut self,
        dst: u16,
        lhs_slot: usize,
        rhs_slot: usize,
        op: BinaryOp,
        target: usize,
    ) -> Result<(), RuntimeError> {
        let result = (|| {
            let left = if self.direct_eval_with_stack && self.bytecode.local_is_from_env(lhs_slot) {
                let name = self.bytecode.locals[lhs_slot].name.clone();
                self.load_ident_with(&name, Some(lhs_slot), self.bytecode.is_strict())?
            } else {
                self.load_local(lhs_slot)?
            };
            let right = if self.direct_eval_with_stack && self.bytecode.local_is_from_env(rhs_slot)
            {
                let name = self.bytecode.locals[rhs_slot].name.clone();
                self.load_ident_with(&name, Some(rhs_slot), self.bytecode.is_strict())?
            } else {
                self.load_local(rhs_slot)?
            };
            self.eval_binary_values(left, op, right)
        })();
        let Some(value) = self.handle_runtime_result(result)? else {
            return Ok(());
        };
        if !is_truthy(&value) {
            self.write_reg(dst, value);
            if target < self.ip {
                crate::diagnostics::count!(loop_backedges);
                self.runtime.stack_policy.poll_interrupt()?;
            }
            self.ip = target;
        }
        Ok(())
    }

    #[inline(never)]
    pub(super) fn op_compare_local_const_jump_false(
        &mut self,
        constants: &[Value],
        dst: u16,
        lhs_slot: usize,
        const_idx: usize,
        op: BinaryOp,
        target: usize,
    ) -> Result<(), RuntimeError> {
        let result = (|| {
            let left = if self.direct_eval_with_stack && self.bytecode.local_is_from_env(lhs_slot) {
                let name = self.bytecode.locals[lhs_slot].name.clone();
                self.load_ident_with(&name, Some(lhs_slot), self.bytecode.is_strict())?
            } else {
                self.load_local(lhs_slot)?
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
        if !is_truthy(&value) {
            self.write_reg(dst, value);
            if target < self.ip {
                crate::diagnostics::count!(loop_backedges);
                self.runtime.stack_policy.poll_interrupt()?;
            }
            self.ip = target;
        }
        Ok(())
    }

    #[inline(never)]
    pub(super) fn op_return(&mut self, reg: u16) -> Result<Option<Value>, RuntimeError> {
        let value = self.take_reg(reg);
        self.return_value(value)
    }
}
