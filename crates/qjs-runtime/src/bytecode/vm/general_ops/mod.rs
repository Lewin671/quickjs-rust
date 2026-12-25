//! Out-of-line opcode bodies for the register VM dispatch loop.

use super::{FrameExit, FrameProgramView, Vm};
use crate::bytecode::global_binding_cache::GlobalBindingCache;
use crate::bytecode::reg_code::{RegInst, RegOp, decode_object_property_meta};
use crate::bytecode::util::typeof_value;
use crate::{RuntimeError, Value};

mod arithmetic;
mod bindings;
mod props;

pub(super) fn get_constant(constants: &[Value], index: usize) -> Result<Value, RuntimeError> {
    constants
        .get(index)
        .cloned()
        .ok_or_else(|| RuntimeError::msg("bytecode constant index out of bounds"))
}

impl Vm<'_, '_> {
    pub(super) fn load_src_reg_or_local(
        &mut self,
        reg: u16,
        src_is_local: bool,
    ) -> Result<Option<Value>, RuntimeError> {
        if src_is_local {
            let load = self.eval_load_local_op(reg as usize);
            self.handle_runtime_result(load)
        } else {
            Ok(Some(self.take_reg(reg)))
        }
    }

    pub(super) fn load_local_and_cache(&mut self, slot: usize) -> Result<Value, RuntimeError> {
        let value = self.eval_load_local_op(slot)?;
        self.populate_local_global_load_cache(slot);
        Ok(value)
    }

    pub(super) fn populate_global_store_cache_and_refresh(
        &mut self,
        cache: &GlobalBindingCache,
        name: &str,
    ) {
        cache.populate_store(self.realm(), name);
        if self.has_global_binding_root()
            && self.active.realm_binding_generation != self.realm().binding_cells().generation()
        {
            self.refresh_authoritative_slots();
        }
    }

    pub(super) fn jump_to(&mut self, target: usize) -> Result<(), RuntimeError> {
        if target < self.ip() {
            crate::diagnostics::count!(loop_backedges);
            self.runtime.stack_policy.poll_interrupt()?;
        }
        self.set_ip(target);
        Ok(())
    }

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
                let value = get_constant(bytecode.constants(), inst.imm as usize)?;
                self.write_reg(inst.a, value);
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
                return Err(RuntimeError::msg(
                    "bytecode opcode is dispatched inline, not generally",
                ));
            }
            RegOp::YieldDelegate => return self.op_yield_delegate(inst),
            RegOp::LoadNewTarget
            | RegOp::LoadRestArguments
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
            | RegOp::EndFinally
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
                return Err(RuntimeError::msg(
                    "executed unreachable bytecode instruction",
                ));
            }
        }
        Ok(None)
    }

    #[inline(never)]
    pub(super) fn op_return(
        &mut self,
        reg: u16,
        src_is_local: bool,
    ) -> Result<Option<Value>, RuntimeError> {
        let Some(value) = self.load_src_reg_or_local(reg, src_is_local)? else {
            return Ok(None);
        };
        if self.current_bytecode().reg_code.positional_try {
            // Lowering sent every `return` that a finalizer observes to it.
            self.clear_temp_regs();
            return Ok(Some(value));
        }
        self.return_value(value)
    }
}
