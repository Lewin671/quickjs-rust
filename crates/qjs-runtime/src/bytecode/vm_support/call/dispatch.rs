use std::rc::Rc;

use crate::{NativeFunction, RuntimeError, Value, function::is_direct_leaf_function};

use super::try_fast_global_native_call;
use crate::bytecode::frame_stack::FrameExit;
use crate::bytecode::vm::Vm;

impl Vm<'_, '_> {
    pub(super) fn call_with_arguments_and_store(
        &mut self,
        dst: u16,
        callee: &Value,
        this_value: Value,
        args: &[Value],
    ) -> Result<Option<FrameExit>, RuntimeError> {
        let result = self.with_context(|ctx| {
            crate::function::call_with_arguments(callee, this_value, args, ctx, false, None)
        });
        if let Some(value) = self.handle_call_result(result)? {
            self.write_call_dst(dst, value);
        }
        Ok(None)
    }

    pub(in crate::bytecode) fn dispatch_call_slice(
        &mut self,
        dst: u16,
        mut callee: Value,
        mut this_value: Value,
        initial_args: &[Value],
    ) -> Result<Option<FrameExit>, RuntimeError> {
        use crate::conversion::arg;
        let mut owned_args: Option<Vec<Value>> = None;
        let mut forwarding_steps: usize = 0;
        let mut loop_steps: u32 = 0;
        let max_forwarding_steps = self.runtime.stack_policy().max_js_frames();
        loop {
            if loop_steps != 0 && (loop_steps & 0xff) == 0 {
                if let Err(err) = self.runtime.stack_policy().poll_interrupt() {
                    self.raise_in_current_frame(err)?;
                    return Ok(None);
                }
            }
            loop_steps = loop_steps.wrapping_add(1);
            let args: &[Value] = owned_args.as_deref().unwrap_or(initial_args);
            let Some(func) = (callee).as_function() else {
                return self.call_with_arguments_and_store(dst, &callee, this_value, args);
            };

            if let Some(bound) = &func.bound {
                if matches!(
                    (bound.target).view(),
                    crate::ValueView::Function(target)
                        if target.native == Some(NativeFunction::FunctionPrototypeCall)
                            && Rc::ptr_eq(target.creation_realm(), self.realm())
                ) {
                    forwarding_steps += 1;
                    if forwarding_steps > max_forwarding_steps {
                        self.raise_forwarding_overflow()?;
                        return Ok(None);
                    }
                    let mut combined = Vec::with_capacity(bound.arguments.len() + args.len());
                    combined.extend_from_slice(&bound.arguments);
                    combined.extend_from_slice(args);
                    let next_this = arg(&combined, 0);
                    let next_args = combined.get(1..).unwrap_or_default().to_vec();
                    let next_callee = bound.this_value.clone();
                    callee = next_callee;
                    this_value = next_this;
                    owned_args = Some(next_args);
                    continue;
                }
                let mut combined = Vec::with_capacity(bound.arguments.len() + args.len());
                combined.extend_from_slice(&bound.arguments);
                combined.extend_from_slice(args);
                let next_callee = bound.target.clone();
                this_value = bound.this_value.clone();
                callee = next_callee;
                owned_args = Some(combined);
                continue;
            }

            if func.is_class_constructor {
                let error = crate::function::class_constructor_call_error(func);
                self.raise_in_current_frame(error)?;
                return Ok(None);
            }

            if func.native_entry.is_some() {
                if let Some(result) =
                    try_fast_global_native_call(&callee, &this_value, args, &mut self.context())
                {
                    if let Some(value) = self.handle_call_result(result)? {
                        self.write_call_dst(dst, value);
                    }
                    return Ok(None);
                }
                if func.native == Some(NativeFunction::FunctionPrototypeApply)
                    && let Some(result) = crate::function::apply_dense_native_fast_path(
                        &this_value,
                        args,
                        &self.context(),
                    )
                {
                    if let Some(value) = self.handle_call_result(result)? {
                        self.write_call_dst(dst, value);
                    }
                    return Ok(None);
                }
                if Rc::ptr_eq(func.creation_realm(), self.realm()) {
                    match func.native {
                        Some(NativeFunction::FunctionPrototypeCall)
                            if crate::function::is_callable_value(&this_value) =>
                        {
                            forwarding_steps += 1;
                            if forwarding_steps > max_forwarding_steps {
                                self.raise_forwarding_overflow()?;
                                return Ok(None);
                            }
                            crate::diagnostics::count!(native_calls);
                            let next_this = arg(args, 0);
                            let next_args = args.get(1..).unwrap_or_default().to_vec();
                            callee = this_value;
                            this_value = next_this;
                            owned_args = Some(next_args);
                            continue;
                        }
                        Some(NativeFunction::FunctionPrototypeApply)
                            if crate::function::is_callable_value(&this_value) =>
                        {
                            forwarding_steps += 1;
                            if forwarding_steps > max_forwarding_steps {
                                self.raise_forwarding_overflow()?;
                                return Ok(None);
                            }
                            crate::diagnostics::count!(native_calls);
                            let next_this = arg(args, 0);
                            let arg_array = arg(args, 1);
                            let list_res = self.with_context(|ctx| {
                                crate::function::apply_argument_list(arg_array, ctx)
                            });
                            let Some(next_args) = self.handle_runtime_result(list_res)? else {
                                return Ok(None);
                            };
                            callee = this_value;
                            this_value = next_this;
                            owned_args = Some(next_args);
                            continue;
                        }
                        Some(NativeFunction::ReflectApply) => {
                            let target = arg(args, 0);
                            if crate::function::is_callable_value(&target) {
                                forwarding_steps += 1;
                                if forwarding_steps > max_forwarding_steps {
                                    self.raise_forwarding_overflow()?;
                                    return Ok(None);
                                }
                                crate::diagnostics::count!(native_calls);
                                let next_this = arg(args, 1);
                                let arg_list = arg(args, 2);
                                let list_res = self.with_context(|ctx| {
                                    crate::reflect::reflect_argument_list(
                                        arg_list,
                                        "Reflect.apply",
                                        ctx,
                                    )
                                });
                                let Some(next_args) = self.handle_runtime_result(list_res)? else {
                                    return Ok(None);
                                };
                                callee = target;
                                this_value = next_this;
                                owned_args = Some(next_args);
                                continue;
                            }
                        }
                        Some(NativeFunction::ReflectConstruct) => {
                            let target = arg(args, 0);
                            let new_target = args.get(2).cloned().unwrap_or_else(|| target.clone());
                            if crate::reflect::ensure_reflect_constructor(&target, "target").is_ok()
                                && crate::reflect::ensure_reflect_constructor(
                                    &new_target,
                                    "newTarget",
                                )
                                .is_ok()
                            {
                                crate::diagnostics::count!(native_calls);
                                let arg_list = arg(args, 1);
                                let list_res = self.with_context(|ctx| {
                                    crate::reflect::reflect_argument_list(
                                        arg_list,
                                        "Reflect.construct",
                                        ctx,
                                    )
                                });
                                let Some(next_args) = self.handle_runtime_result(list_res)? else {
                                    return Ok(None);
                                };
                                return self
                                    .dispatch_construct_slice(dst, target, new_target, &next_args);
                            }
                        }
                        _ => {}
                    }
                }
                return self.call_with_arguments_and_store(dst, &callee, this_value, args);
            }

            if func.is_generator || func.is_async || func.bytecode.is_none() {
                return self.call_with_arguments_and_store(dst, &callee, this_value, args);
            }

            if let Some(plan) = crate::bytecode::vm_call_fast::frame_call_plan_if_admitted_for_argc(
                func,
                args.len(),
            ) {
                let func = func.clone();
                let pushed = self.push_indirect_frame(
                    dst,
                    func,
                    this_value,
                    plan,
                    args.len(),
                    |_, window| window.copy(0, args),
                );
                return self.settle_indirect_push(pushed);
            }

            let bytecode = Rc::clone(
                func.bytecode
                    .as_ref()
                    .expect("checked synchronous bytecode"),
            );
            crate::diagnostics::count!(ordinary_call_attempts);
            if let Err(overflow_error) = self
                .runtime
                .stack_policy
                .try_push_js_frame(func.creation_realm())
            {
                self.raise_in_current_frame(overflow_error)?;
                return Ok(None);
            }
            if is_direct_leaf_function(&callee) {
                crate::diagnostics::count!(direct_leaf_frames);
                let prepared = crate::function::enter_indexed_function_activation(
                    func,
                    &bytecode,
                    this_value,
                    args,
                    &mut self.context(),
                    None,
                );
                let push_res = self.push_prepared_frame(
                    Rc::clone(&bytecode),
                    callee.clone(),
                    prepared.env,
                    Vec::new(),
                    prepared.direct_call_slots,
                    None,
                    dst,
                    0,
                    None,
                );
                if let Err(err) = push_res {
                    self.runtime.stack_policy.pop_js_frame();
                    self.raise_in_current_frame(err)?;
                    return Ok(None);
                }
            } else {
                crate::diagnostics::count!(generic_call_frames);
                let upvalues = func.upvalues.clone();
                let prepared = crate::function::enter_function_activation(
                    func,
                    &bytecode,
                    &callee,
                    this_value,
                    args,
                    &mut self.context(),
                    None,
                );
                let push_res = self.push_prepared_frame(
                    Rc::clone(&bytecode),
                    callee.clone(),
                    prepared.env,
                    upvalues,
                    prepared.direct_call_slots,
                    prepared.call_inputs,
                    dst,
                    0,
                    None,
                );
                if let Err(err) = push_res {
                    self.runtime.stack_policy.pop_js_frame();
                    self.raise_in_current_frame(err)?;
                    return Ok(None);
                }
            }
            crate::diagnostics::count!(same_vm_frame_entries);
            return Ok(Some(FrameExit::PushedFrame));
        }
    }
}
