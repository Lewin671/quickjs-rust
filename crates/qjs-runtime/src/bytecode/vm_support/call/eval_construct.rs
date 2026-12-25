use std::{collections::HashMap, rc::Rc};

use crate::{
    NativeFunction, ObjectRef, RuntimeError, Value,
    function::{is_direct_construct_class, is_direct_leaf_function, lexical_scope_admits_entry},
};

use super::try_fast_global_native_call;
use crate::bytecode::frame_bank::{CONSTRUCT, drop_value_fast};
use crate::bytecode::frame_stack::FrameExit;
use crate::bytecode::vm::Vm;

impl Vm<'_, '_> {
    pub(in crate::bytecode) fn call_direct_eval(
        &mut self,
        dst: u16,
        base: u16,
        argc: usize,
        is_strict: bool,
    ) -> Result<Option<FrameExit>, RuntimeError> {
        let callee = self.take_reg(base);
        match argc {
            0 => self.invoke_direct_eval_or_call(dst, callee, &[], is_strict),
            1 => {
                let arg0 = [self.take_reg(base + 1)];
                self.invoke_direct_eval_or_call(dst, callee, &arg0, is_strict)
            }
            _ => {
                let args = self.take_arg_vec(base + 1, argc);
                self.invoke_direct_eval_or_call(dst, callee, &args, is_strict)
            }
        }
    }

    pub(in crate::bytecode) fn call_direct_eval_spread(
        &mut self,
        dst: u16,
        callee_reg: u16,
        args_reg: u16,
        is_strict: bool,
    ) -> Result<Option<FrameExit>, RuntimeError> {
        let arguments = self.pop_argument_array(args_reg, "direct eval spread")?;
        let callee = self.take_reg(callee_reg);
        self.invoke_direct_eval_or_call(dst, callee, &arguments, is_strict)
    }

    fn invoke_direct_eval_or_call(
        &mut self,
        dst: u16,
        callee: Value,
        arguments: &[Value],
        direct_eval_strict: bool,
    ) -> Result<Option<FrameExit>, RuntimeError> {
        let effective_direct_eval = matches!(
            (callee).view(),
            crate::ValueView::Function(function)
                if function.native == Some(NativeFunction::Eval)
                    && Rc::ptr_eq(function.creation_realm(), self.realm())
        );
        if !effective_direct_eval {
            return self.dispatch_call_slice(dst, callee, Value::undefined(), arguments);
        }
        let may_shortcut_eval =
            arguments
                .first()
                .and_then(Value::as_js_string)
                .is_some_and(|source| match source.unit_at(0) {
                    None => true,
                    Some(unit) => {
                        unit == u16::from(b'/')
                            || crate::value::StringUnits::is_ecmascript_whitespace(unit)
                    }
                });
        if may_shortcut_eval
            && let Some(result) = try_fast_global_native_call(
                &callee,
                &Value::undefined(),
                arguments,
                &mut self.context(),
            )
        {
            if let Some(value) = self.handle_call_result(result)? {
                self.write_reg(dst, value);
            }
            return Ok(None);
        }
        let scope = self.prepare_scope_cursor();
        let private = self.current_private_environment();
        let site = crate::context::DirectEvalSite {
            strict: direct_eval_strict,
            in_parameters: self.in_parameter_prologue(),
            scope: scope.as_ref(),
            private: private.as_ref(),
        };
        let Some(function) = (callee).as_function() else {
            unreachable!("direct eval function");
        };
        let result = self.with_context(|ctx| {
            crate::native::call_native_function(
                function.native_entry.expect("eval entry"),
                crate::native::CallInfo {
                    callee: function,
                    this_value: &Value::undefined(),
                    is_construct: false,
                },
                arguments,
                None,
                Some(&site),
                ctx,
            )
        });
        if let Some(value) = self.handle_call_result(result)? {
            self.write_reg(dst, value);
        }
        Ok(None)
    }

    pub(in crate::bytecode) fn construct_with_discard(
        &mut self,
        dst: u16,
        base: u16,
        argc: usize,
        discard: bool,
    ) -> Result<Option<FrameExit>, RuntimeError> {
        if let Some(exit) = self.try_fast_direct_construct(dst, base, argc, discard)? {
            return Ok(exit);
        }
        let effective_dst = if discard {
            crate::bytecode::reg_code::NO_REG
        } else {
            dst
        };
        let callee = self.take_reg(base);
        if argc <= 2 {
            let buf: [Value; 2] = match argc {
                0 => [Value::undefined(), Value::undefined()],
                1 => [self.take_reg(base + 1), Value::undefined()],
                _ => [self.take_reg(base + 1), self.take_reg(base + 2)],
            };
            let res =
                self.dispatch_construct_slice(effective_dst, callee.clone(), callee, &buf[..argc]);
            let [a0, a1] = buf;
            if argc >= 1 {
                drop_value_fast(a0);
                if argc == 2 {
                    drop_value_fast(a1);
                } else {
                    std::mem::forget(a1);
                }
            } else {
                std::mem::forget(a0);
                std::mem::forget(a1);
            }
            res
        } else if argc <= 8 {
            let buf: [Value; 8] = std::array::from_fn(|i| {
                if i < argc {
                    self.take_reg(base + 1 + i as u16)
                } else {
                    Value::undefined()
                }
            });
            let res =
                self.dispatch_construct_slice(effective_dst, callee.clone(), callee, &buf[..argc]);
            for (i, val) in buf.into_iter().enumerate() {
                if i < argc {
                    drop_value_fast(val);
                } else {
                    std::mem::forget(val);
                }
            }
            res
        } else {
            let args = self.take_arg_vec(base + 1, argc);
            self.dispatch_construct_slice(effective_dst, callee.clone(), callee, &args)
        }
    }

    pub(in crate::bytecode) fn construct_spread(
        &mut self,
        dst: u16,
        callee_reg: u16,
        args_reg: u16,
    ) -> Result<Option<FrameExit>, RuntimeError> {
        let arguments = self.pop_argument_array(args_reg, "constructor spread")?;
        let callee = self.take_reg(callee_reg);
        self.dispatch_construct_slice(dst, callee.clone(), callee, &arguments)
    }

    /// Iteratively unwraps bound constructors and routes synchronous bytecode
    /// constructors onto `self.pending_frame_entry`.
    pub(super) fn dispatch_construct_slice(
        &mut self,
        dst: u16,
        mut target: Value,
        mut new_target: Value,
        initial_args: &[Value],
    ) -> Result<Option<FrameExit>, RuntimeError> {
        let mut owned_args: Option<Vec<Value>> = None;
        loop {
            let args: &[Value] = owned_args.as_deref().unwrap_or(initial_args);
            if let Some(func) = (target).as_function()
                && let Some(bound) = &func.bound
            {
                let real_target = bound.target.clone();
                let mut combined = Vec::with_capacity(bound.arguments.len() + args.len());
                combined.extend_from_slice(&bound.arguments);
                combined.extend_from_slice(args);
                if target.same_value(&new_target) {
                    new_target = real_target.clone();
                }
                target = real_target;
                owned_args = Some(combined);
                continue;
            }

            if let [__qjs_v0] = args
                && let Some(date_value) = __qjs_v0.as_number()
                && matches!(
                    (target).view(),
                    crate::ValueView::Function(func) if func.native_kind() == Some(NativeFunction::Date)
                )
                && target.same_value(&new_target)
            {
                let result = crate::date::fast_construct_date_from_number(
                    target,
                    date_value,
                    &mut self.context(),
                );
                if let Some(value) = self.handle_call_result(result)? {
                    self.write_call_dst(dst, value);
                }
                return Ok(None);
            }

            let Some(func) = (target).as_function() else {
                let result = self.with_context(|ctx| {
                    crate::function::construct_function_slice(target, new_target, args, ctx)
                });
                if let Some(value) = self.handle_call_result(result)? {
                    self.write_call_dst(dst, value);
                }
                return Ok(None);
            };

            if func.native.is_some()
                || !func.constructable
                || func.is_generator
                || func.is_async
                || func.bytecode.is_none()
                || crate::function::ensure_constructor(&new_target).is_err()
            {
                let result = self.with_context(|ctx| {
                    crate::function::construct_function_slice(target, new_target, args, ctx)
                });
                if let Some(value) = self.handle_call_result(result)? {
                    self.write_call_dst(dst, value);
                }
                return Ok(None);
            }

            let bytecode = Rc::clone(
                func.bytecode
                    .as_ref()
                    .expect("checked constructor bytecode"),
            );
            if target.same_value(&new_target) {
                if func.is_class_constructor {
                    if is_direct_construct_class(func)
                        && lexical_scope_admits_entry(func)
                        && let Some(receiver) = func.direct_instance_receiver(self.realm().atoms())
                    {
                        crate::diagnostics::count!(ordinary_call_attempts);
                        crate::diagnostics::count!(direct_leaf_frames);
                        let elements = func.instance_elements();
                        let init_res = self.with_context(|ctx| {
                            crate::function::initialize_direct_instance_fields(
                                &elements, &receiver, ctx,
                            )
                        });
                        if self.handle_runtime_result(init_res)?.is_none() {
                            return Ok(None);
                        }
                        if let Err(overflow_error) = self
                            .runtime
                            .stack_policy
                            .try_push_js_frame(func.creation_realm())
                        {
                            self.raise_in_current_frame(overflow_error)?;
                            return Ok(None);
                        }
                        let new_target_arg = (bytecode.reads_new_target()
                            || bytecode.creates_closures()
                            || bytecode.has_dynamic_scope_tree())
                        .then(|| target.clone());
                        let prepared = crate::function::enter_indexed_function_activation(
                            func,
                            &bytecode,
                            Value::object(receiver.clone()),
                            args,
                            &mut self.context(),
                            new_target_arg,
                        );
                        let push_res = self.push_prepared_frame(
                            Rc::clone(&bytecode),
                            target.clone(),
                            prepared.env,
                            Vec::new(),
                            prepared.direct_call_slots,
                            None,
                            dst,
                            CONSTRUCT,
                            Some(Ok(receiver)),
                        );
                        if let Err(err) = push_res {
                            self.runtime.stack_policy.pop_js_frame();
                            self.raise_in_current_frame(err)?;
                            return Ok(None);
                        }
                        crate::diagnostics::count!(same_vm_frame_entries);
                        return Ok(Some(FrameExit::PushedFrame));
                    }
                } else if is_direct_leaf_function(&target)
                    && let Some(receiver) = func.direct_instance_receiver(self.realm().atoms())
                {
                    crate::diagnostics::count!(ordinary_call_attempts);
                    crate::diagnostics::count!(direct_leaf_frames);
                    if let Err(overflow_error) = self
                        .runtime
                        .stack_policy
                        .try_push_js_frame(func.creation_realm())
                    {
                        self.raise_in_current_frame(overflow_error)?;
                        return Ok(None);
                    }
                    let new_target_arg = (bytecode.reads_new_target()
                        || bytecode.creates_closures()
                        || bytecode.has_dynamic_scope_tree())
                    .then(|| target.clone());
                    let prepared = crate::function::enter_indexed_function_activation(
                        func,
                        &bytecode,
                        Value::object(receiver.clone()),
                        args,
                        &mut self.context(),
                        new_target_arg,
                    );
                    let push_res = self.push_prepared_frame(
                        Rc::clone(&bytecode),
                        target.clone(),
                        prepared.env,
                        Vec::new(),
                        prepared.direct_call_slots,
                        None,
                        dst,
                        CONSTRUCT,
                        Some(Ok(receiver)),
                    );
                    if let Err(err) = push_res {
                        self.runtime.stack_policy.pop_js_frame();
                        self.raise_in_current_frame(err)?;
                        return Ok(None);
                    }
                    crate::diagnostics::count!(same_vm_frame_entries);
                    return Ok(Some(FrameExit::PushedFrame));
                }
            }

            if func.is_derived_constructor {
                crate::diagnostics::count!(ordinary_call_attempts);
                crate::diagnostics::count!(generic_call_frames);
                if let Err(overflow_error) = self
                    .runtime
                    .stack_policy
                    .try_push_js_frame(func.creation_realm())
                {
                    self.raise_in_current_frame(overflow_error)?;
                    return Ok(None);
                }
                let upvalues = func.upvalues.clone();
                let prepared = crate::function::enter_function_activation(
                    func,
                    &bytecode,
                    &target,
                    Value::undefined(),
                    args,
                    &mut self.context(),
                    Some(&new_target),
                );
                let derived_this_cell = prepared
                    .env
                    .derived_this_cell()
                    .expect("derived constructor activation provides derived_this_cell");
                let push_res = self.push_prepared_frame(
                    Rc::clone(&bytecode),
                    target.clone(),
                    prepared.env,
                    upvalues,
                    prepared.direct_call_slots,
                    prepared.call_inputs,
                    dst,
                    0,
                    Some(Err(derived_this_cell)),
                );
                if let Err(err) = push_res {
                    self.runtime.stack_policy.pop_js_frame();
                    self.raise_in_current_frame(err)?;
                    return Ok(None);
                }
                crate::diagnostics::count!(same_vm_frame_entries);
                return Ok(Some(FrameExit::PushedFrame));
            }

            let proto_res = self.with_context(|ctx| {
                crate::function::construct_prototype_slot(&target, &new_target, ctx)
            });
            let Some(prototype) = self.handle_runtime_result(proto_res)? else {
                return Ok(None);
            };
            let atoms = self.realm().atoms();
            let receiver = match (new_target).view() {
                crate::ValueView::Function(nt_fn) => nt_fn.new_instance_receiver(prototype, atoms),
                _ => ObjectRef::with_prototype_slot(HashMap::new(), prototype, atoms),
            };
            let this_value = Value::object(receiver.clone());
            if func.is_class_constructor {
                let init_res = self.with_context(|ctx| {
                    crate::function::initialize_instance_fields(func, &this_value, ctx)
                });
                if self.handle_runtime_result(init_res)?.is_none() {
                    return Ok(None);
                }
            }
            if let Err(overflow_error) = self
                .runtime
                .stack_policy
                .try_push_js_frame(func.creation_realm())
            {
                self.raise_in_current_frame(overflow_error)?;
                return Ok(None);
            }
            crate::diagnostics::count!(ordinary_call_attempts);
            crate::diagnostics::count!(generic_call_frames);
            let upvalues = func.upvalues.clone();
            let prepared = crate::function::enter_function_activation(
                func,
                &bytecode,
                &target,
                this_value,
                args,
                &mut self.context(),
                Some(&new_target),
            );
            let push_res = self.push_prepared_frame(
                Rc::clone(&bytecode),
                target.clone(),
                prepared.env,
                upvalues,
                prepared.direct_call_slots,
                prepared.call_inputs,
                dst,
                CONSTRUCT,
                Some(Ok(receiver)),
            );
            if let Err(err) = push_res {
                self.runtime.stack_policy.pop_js_frame();
                self.raise_in_current_frame(err)?;
                return Ok(None);
            }
            crate::diagnostics::count!(same_vm_frame_entries);
            return Ok(Some(FrameExit::PushedFrame));
        }
    }
}
