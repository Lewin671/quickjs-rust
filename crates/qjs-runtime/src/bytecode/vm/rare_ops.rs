//! Cold and infrequent register opcodes kept out of `Vm::dispatch`.

use super::{FrameExit, Vm, VmFrame};
use crate::bytecode::reg_code::{RegCode, RegInst, RegOp, decode_computed_name_kind};
use crate::bytecode::util::typeof_value;
use crate::bytecode::vm_iter::DelegateStep;
use crate::bytecode::vm_props::array_index_from_number;
use crate::bytecode::vm_result::Completion;
use crate::{
    Function, PropertyKey, RuntimeError, Value, function::CompiledUserFunction,
    to_js_string_with_env,
};
use std::rc::Rc;

impl<'a, F: VmFrame<'a>> Vm<'a, '_, F> {
    #[cold]
    #[inline(never)]
    pub(super) fn run_rare_op(
        &mut self,
        inst: RegInst,
        reg_code: &RegCode,
    ) -> Result<Option<FrameExit>, RuntimeError> {
        match inst.op {
            RegOp::LoadNewTarget => {
                let value = self.load_new_target();
                self.write_reg(inst.a, value);
            }
            RegOp::ClearLocal => self.clear_local(inst.a as usize)?,
            RegOp::DefineGlobalVar => {
                let name = reg_code.strings[inst.imm as usize].to_string();
                let value = self.take_reg(inst.a);
                let result = self.define_global_var(name, value);
                self.handle_runtime_result(result)?;
            }
            RegOp::StoreLocalOrGlobalSloppy => {
                let name = &reg_code.strings[inst.imm as usize];
                let value = self.take_reg(inst.a);
                let result = self.store_local_or_global_sloppy(inst.b as usize, name, value);
                self.handle_runtime_result(result)?;
            }
            RegOp::TypeofGlobal => {
                let name = &reg_code.strings[inst.imm as usize];
                let result: Result<Value, RuntimeError> = (|| {
                    if let Some(reference) = self.resolve_scope_binding(name, false)? {
                        return Ok(Value::String(typeof_value(
                            self.read_scope_binding(&reference)?,
                        )));
                    }
                    if self.env.has_global_binding_root() {
                        return Ok(Value::String(typeof_value(
                            self.read_global_binding(name)?.unwrap_or(Value::Undefined),
                        )));
                    }
                    if self.direct_eval_with_stack {
                        return self.typeof_ident_with(name, None);
                    }
                    let value = if let Some(cell) = self.env.realm_binding_cell(name)
                        && cell.metadata().kind == crate::binding::BindingKind::Lexical
                    {
                        cell.read()?
                    } else if let Some(value) = self.env.module_import_value(name) {
                        value?
                    } else if let Some(value) = self.env.get(name) {
                        value
                    } else {
                        self.global_this_property_value(name)?
                            .unwrap_or(Value::Undefined)
                    };
                    Ok(Value::String(typeof_value(value)))
                })();
                if let Some(value) = self.handle_runtime_result(result)? {
                    self.write_reg(inst.a, value);
                }
            }
            RegOp::EnterWith
            | RegOp::ExitWith
            | RegOp::LoadIdentWith
            | RegOp::ResolveIdentWith
            | RegOp::LoadResolvedIdentWith
            | RegOp::StoreIdentWith
            | RegOp::StoreResolvedIdentWith
            | RegOp::TypeofIdentWith
            | RegOp::DeleteIdentWith => {
                self.run_with_op(inst, reg_code)?;
            }
            RegOp::NewTemplateObject => {
                let site = &reg_code.templates[inst.imm as usize];
                self.new_template_object(inst.a, site.site, &site.cooked, &site.raw);
            }
            RegOp::EnterDisposableScope
            | RegOp::RegisterDisposable
            | RegOp::RegisterAsyncDisposable
            | RegOp::DisposeScope
            | RegOp::DisposeAsyncStep
            | RegOp::DisposeAsyncRejected => {
                self.run_disposal_op(inst)?;
            }
            RegOp::SetComputedFunctionName => {
                self.set_computed_function_name(
                    inst.a,
                    inst.b,
                    decode_computed_name_kind(inst.flags),
                )?;
            }
            RegOp::CopyObjectSpread => self.copy_object_spread(inst.a, inst.b)?,
            RegOp::GetIterator => self.get_iterator(inst.a, inst.b)?,
            RegOp::GetAsyncIterator => self.get_async_iterator(inst.a, inst.b)?,
            RegOp::AsyncIteratorComplete => {
                self.async_iterator_complete(inst.a, inst.b, inst.c as usize)?;
            }
            RegOp::IteratorStep => {
                self.iterator_step(inst.a, inst.b, inst.c, inst.imm as usize)?;
            }
            RegOp::IteratorRest => {
                self.iterator_rest(inst.a, inst.b, inst.c, inst.imm as usize)?;
            }
            RegOp::ObjectRestExcluding => {
                let excluded = &reg_code.object_rests[inst.imm as usize];
                self.object_rest_excluding(inst.a, inst.b, excluded)?;
            }
            RegOp::RequireObjectCoercible => self.require_object_coercible(inst.a)?,
            RegOp::GetPrivate => {
                let name = &reg_code.strings[inst.imm as usize];
                let result = self.get_private(inst.b, name);
                if let Some(value) = self.handle_runtime_result(result)? {
                    self.write_reg(inst.a, value);
                }
            }
            RegOp::SetPrivate => {
                let name = &reg_code.strings[inst.imm as usize];
                let result = self.set_private(inst.b, inst.c, name);
                if let Some(value) = self.handle_runtime_result(result)? {
                    self.write_reg(inst.a, value);
                }
            }
            RegOp::PrivateIn => {
                let name = &reg_code.strings[inst.imm as usize];
                let result = self.private_in(inst.b, name);
                if let Some(value) = self.handle_runtime_result(result)? {
                    self.write_reg(inst.a, value);
                }
            }
            RegOp::DeleteProp => {
                let result = self.delete_prop(inst.b, inst.c, inst.flags != 0);
                if let Some(value) = self.handle_runtime_result(result)? {
                    self.write_reg(inst.a, value);
                }
            }
            RegOp::DeleteIdent => {
                let name = &reg_code.strings[inst.imm as usize];
                let result = self.delete_ident(name);
                if let Some(deleted) = self.handle_runtime_result(result)? {
                    self.write_reg(inst.a, Value::Boolean(deleted));
                }
            }
            RegOp::RequireCallable => {
                let result = self.require_callable(inst.a);
                self.handle_runtime_result(result)?;
            }
            RegOp::CallDirectEval => {
                return self.call_direct_eval(inst.a, inst.b, inst.imm as usize, inst.flags != 0);
            }
            RegOp::CallSpread => {
                return self.call_spread(inst.a, inst.b, inst.c);
            }
            RegOp::CallDirectEvalSpread => {
                return self.call_direct_eval_spread(inst.a, inst.b, inst.c, inst.flags != 0);
            }
            RegOp::IteratorClose => self.iterator_close(inst.a, inst.flags != 0)?,
            RegOp::NewSpread => {
                return self.construct_spread(inst.a, inst.b, inst.c);
            }
            RegOp::NewFunction => {
                let tpl = &reg_code.functions[inst.imm as usize];
                let lexical_call = if tpl.lexical_this && tpl.bytecode.needs_lexical_owner() {
                    self.env.capture_call_owner()
                } else {
                    None
                };
                let upvalues =
                    self.captured_upvalues_for_function(&tpl.bytecode, &tpl.lexical_captures);
                let function = Function::new_user_compiled(CompiledUserFunction {
                    name: tpl.name.clone(),
                    has_name_binding: tpl.has_name_binding,
                    params: Rc::clone(&tpl.params),
                    creation: self.current_creation_context(),
                    bytecode: Rc::clone(&tpl.bytecode),
                    source_text: tpl.source_text.clone(),
                    local_names: Rc::clone(&tpl.local_names),
                    constructable: tpl.constructable,
                    is_strict: tpl.is_strict,
                    lexical_this: tpl.lexical_this,
                    lexical_arguments: tpl.lexical_arguments,
                    lexical_call,
                    is_generator: tpl.is_generator,
                    is_async: tpl.is_async,
                    is_class_constructor: false,
                    is_derived_constructor: false,
                    owner_kind: crate::context::OwnerKind::Function,
                    home_object: None,
                    super_constructor: None,
                    lexical_scope: self.closure_scope_cursor(&tpl.bytecode),
                    upvalues,
                });
                if tpl.is_generator && tpl.is_async {
                    crate::async_generator::wire_async_generator_function_intrinsics(
                        &function,
                        &self.context(),
                    );
                } else if tpl.is_generator {
                    self.wire_generator_function_intrinsics(&function);
                } else if tpl.is_async {
                    self.wire_async_function_intrinsics(&function);
                }
                self.write_reg(inst.a, Value::Function(function));
            }
            RegOp::NewClass => {
                let definition = reg_code.classes[inst.imm as usize].clone();
                self.enter_class(definition);
            }
            RegOp::BeginClass => {
                let result = self.begin_class(inst.a);
                self.handle_runtime_result(result)?;
            }
            RegOp::DefineClassElement => {
                let result = self.define_class_element(inst.imm as usize, inst.a);
                self.handle_runtime_result(result)?;
            }
            RegOp::FinishClass => {
                let result = self.finish_class();
                if let Some(value) = self.handle_runtime_result(result)? {
                    self.write_reg(inst.a, value);
                }
            }
            RegOp::SuperGet => {
                let key = crate::JsString::from(reg_code.strings[inst.imm as usize].as_str());
                let result = self.super_get(&PropertyKey::String(key));
                if let Some(value) = self.handle_runtime_result(result)? {
                    self.write_reg(inst.a, value);
                }
            }
            RegOp::SuperReference => {
                let result = self.super_reference();
                if let Some((receiver, lookup_base)) = self.handle_runtime_result(result)? {
                    self.write_reg(inst.a, receiver);
                    self.write_reg(inst.a + 1, lookup_base);
                }
            }
            RegOp::SuperGetComputed => {
                let key_value = self.take_reg(inst.a + 2);
                let key = self.coerce_property_key(key_value);
                if let Some(key) = self.handle_runtime_result(key)? {
                    let lookup_base = self.take_reg(inst.a + 1);
                    let receiver = self.take_reg(inst.a);
                    let result = self.super_get_from(lookup_base, receiver, &key);
                    if let Some(value) = self.handle_runtime_result(result)? {
                        self.write_reg(inst.a, value);
                    }
                }
            }
            RegOp::SuperSet => {
                let key = crate::JsString::from(reg_code.strings[inst.imm as usize].as_str());
                let result = self.super_set(inst.b, &PropertyKey::String(key), inst.flags != 0);
                if let Some(value) = self.handle_runtime_result(result)? {
                    self.write_reg(inst.a, value);
                }
            }
            RegOp::SuperSetComputed => {
                let value = self.take_reg(inst.a + 3);
                let key_value = self.take_reg(inst.a + 2);
                let key = self.coerce_property_key(key_value);
                if let Some(key) = self.handle_runtime_result(key)? {
                    let lookup_base = self.take_reg(inst.a + 1);
                    let receiver = self.take_reg(inst.a);
                    let result = self.super_set_value_from(
                        lookup_base,
                        receiver,
                        key,
                        value,
                        inst.flags != 0,
                    );
                    if let Some(value) = self.handle_runtime_result(result)? {
                        self.write_reg(inst.a, value);
                    }
                }
            }
            RegOp::SuperMethod => {
                let key = crate::JsString::from(reg_code.strings[inst.imm as usize].as_str());
                let result = self.super_method(inst.a, PropertyKey::String(key));
                self.handle_runtime_result(result)?;
            }
            RegOp::SuperMethodComputed => {
                let key_value = self.take_reg(inst.a + 2);
                let key = self.coerce_property_key(key_value);
                if let Some(key) = self.handle_runtime_result(key)? {
                    let lookup_base = self.take_reg(inst.a + 1);
                    let receiver = self.take_reg(inst.a);
                    let result = self.super_method_from(inst.a, lookup_base, receiver, key);
                    self.handle_runtime_result(result)?;
                }
            }
            RegOp::CallResolvedSpread => {
                return self.call_resolved_spread(inst.a, inst.b, inst.c);
            }
            RegOp::SuperCall => {
                let arguments = self.pop_argument_regs(inst.b, inst.imm as usize);
                self.super_call(inst.a, arguments)?;
            }
            RegOp::SuperCallSpread => {
                let arguments = self.pop_argument_array(inst.b, "super call spread")?;
                self.super_call(inst.a, arguments)?;
            }
            RegOp::ToString => {
                let value = self.take_reg(inst.b);
                let mut env = self.context();
                let result = to_js_string_with_env(value, &mut env);
                if let Some(string) = self.handle_runtime_result(result)? {
                    self.write_reg(inst.a, Value::String(string));
                }
            }
            RegOp::ToPropertyKey => {
                let value = self.take_reg(inst.b);
                let result = self.coerce_property_key(value);
                if let Some(key) = self.handle_runtime_result(result)? {
                    self.write_reg(inst.a, key.into_value());
                }
            }
            RegOp::ToPropertyKeyForAccess => {
                let value = self.take_reg(inst.b);
                if matches!(
                    &value,
                    Value::Number(number) if array_index_from_number(*number).is_some()
                ) {
                    self.write_reg(inst.a, value);
                } else {
                    let result = self.coerce_property_key(value);
                    if let Some(key) = self.handle_runtime_result(result)? {
                        self.write_reg(inst.a, key.into_value());
                    }
                }
            }
            RegOp::AbruptJump => self.abrupt_jump(inst.imm as usize)?,
            RegOp::EnterTry => {
                let handler = &reg_code.try_handlers[inst.imm as usize];
                self.enter_try(
                    inst.a,
                    handler.catch,
                    handler.finally,
                    handler.end,
                    handler.catch_scope.clone(),
                    handler.cleanup_slots.to_vec(),
                );
            }
            RegOp::ExitTry => self.exit_try()?,
            RegOp::BeginFinally => self.begin_finally(inst.imm as usize),
            RegOp::EndFinally => {
                if let Some(value) = self.end_finally()? {
                    return Ok(Some(FrameExit::Completed(Completion::Return(value))));
                }
            }
            RegOp::Throw => {
                let value = self.take_reg(inst.a);
                self.throw_value(value)?;
            }
            RegOp::ThrowReferenceError => {
                let message = &reg_code.strings[inst.imm as usize];
                let err = RuntimeError {
                    thrown: None,
                    message: format!("ReferenceError: {message}"),
                };
                self.raise_in_current_frame(err)?;
            }
            RegOp::FunctionPrologueEnd => {
                self.enter_function_body();
                if self.stop_at_prologue {
                    self.stop_at_prologue = false;
                    return Ok(Some(FrameExit::Completed(Completion::PrologueEnd)));
                }
            }
            RegOp::Yield => {
                let value = self.take_reg(inst.a);
                self.cold_mut().resume_dst = inst.a;
                return Ok(Some(FrameExit::Completed(Completion::Yield(value))));
            }
            RegOp::Await => {
                let value = self.take_reg(inst.a);
                self.cold_mut().resume_dst = inst.a;
                return Ok(Some(FrameExit::Completed(Completion::Await(value))));
            }
            RegOp::YieldDelegate => {
                match self.yield_delegate(
                    inst.a,
                    inst.b as usize,
                    inst.c as usize,
                    inst.flags != 0,
                )? {
                    DelegateStep::Suspend(value) if inst.flags != 0 => {
                        return Ok(Some(FrameExit::Completed(Completion::YieldDelegateAsync(
                            value,
                        ))));
                    }
                    DelegateStep::Suspend(value) => {
                        return Ok(Some(FrameExit::Completed(Completion::YieldDelegate(value))));
                    }
                    DelegateStep::Await(value) => {
                        return Ok(Some(FrameExit::Completed(Completion::YieldDelegateAwait(
                            value,
                        ))));
                    }
                    DelegateStep::AwaitReturn(value) => {
                        return Ok(Some(FrameExit::Completed(
                            Completion::YieldDelegateAwaitReturn(value),
                        )));
                    }
                    DelegateStep::AwaitReturnValue(value) => {
                        return Ok(Some(FrameExit::Completed(
                            Completion::YieldDelegateAwaitReturnValue(value),
                        )));
                    }
                    DelegateStep::Return(value) => {
                        return Ok(Some(FrameExit::Completed(Completion::Return(value))));
                    }
                    DelegateStep::Continue => {}
                }
            }
            RegOp::ImportCall => self.import_call(inst.a, inst.a, inst.b, inst.flags != 0)?,
            RegOp::ImportMeta => {
                let Some(host) = self.current.module_host.as_ref() else {
                    return Err(RuntimeError {
                        thrown: None,
                        message: "SyntaxError: 'import.meta' is only valid in a module".to_owned(),
                    });
                };
                let import_meta = host.borrow_mut().import_meta(self.env.realm().atoms());
                self.write_reg(inst.a, Value::Object(import_meta));
            }
            other => {
                return Err(RuntimeError {
                    thrown: None,
                    message: format!("bytecode opcode is not routed to the rare path: {other:?}"),
                });
            }
        }
        Ok(None)
    }
}
