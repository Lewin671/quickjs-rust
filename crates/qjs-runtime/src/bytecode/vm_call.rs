//! Call and construct opcodes on the unified register VM and contiguous [`FrameStorage`].
//!
//! Synchronous JS->JS calls and constructs (including `bound` chains,
//! `Function.prototype.call`, `Function.prototype.apply`, `Reflect.apply`, and
//! `Reflect.construct`) push 64-byte `FrameHeader`s directly onto `Vm::storage`
//! in O(1) Rust stack space.
//!
//! Zero-copy native calls borrow caller argument slices `&storage.registers[..]`
//! immutably while `Context` borrows `Vm::runtime` and `storage.frames` mutably
//! (sound because Stage 1 executes native->JS callbacks in a separate `Vm` with
//! its own pooled `FrameStorage`). Copies occur only where JS semantics require
//! a new list: spread calls, bound-argument concatenation, forwarding
//! (`Function.prototype.call`/`apply`, `Reflect.apply`/`construct`), and direct
//! `eval`.

#[cfg(test)]
use std::cell::Cell;
use std::{collections::HashMap, rc::Rc};

use crate::{
    NativeFunction, ObjectRef, RuntimeError, Value,
    function::{is_direct_construct_class, is_direct_leaf_function, lexical_scope_admits_entry},
    to_int32_number,
};

use super::frame_bank::{CONSTRUCT, PREFIX, ROOT_FULL_ENV, receiver, store_slot};
use super::frame_stack::FrameExit;
use super::vm::Vm;

#[cfg(test)]
thread_local! {
    static GUARDED_MATH_UNARY_HITS: Cell<usize> = const { Cell::new(0) };
}

#[cfg(test)]
pub(super) fn reset_guarded_math_unary_hits() {
    GUARDED_MATH_UNARY_HITS.with(|hits| hits.set(0));
}

#[cfg(test)]
pub(super) fn guarded_math_unary_hits() -> usize {
    GUARDED_MATH_UNARY_HITS.with(Cell::get)
}

#[inline]
pub(super) fn try_guarded_math_unary_in_regs(regs: &mut [Value], dst: u16, base: u16) -> bool {
    if let Value::Function(function) = &regs[(base + 1) as usize]
        && let Some(native) = function.native_kind()
        && let Value::Number(argument) = &regs[(base + 2) as usize]
        && let Some(result) = math_unary(native, *argument)
    {
        let _ = std::mem::replace(&mut regs[base as usize], Value::Undefined);
        let _ = std::mem::replace(&mut regs[(base + 1) as usize], Value::Undefined);
        let _ = std::mem::replace(&mut regs[(base + 2) as usize], Value::Undefined);
        store_slot(&mut regs[dst as usize], Value::Number(result));
        #[cfg(test)]
        GUARDED_MATH_UNARY_HITS.with(|hits| hits.set(hits.get() + 1));
        return true;
    }
    false
}

impl Vm<'_, '_> {
    pub(super) fn require_callable(&self, reg: u16) -> Result<(), RuntimeError> {
        let callee = self.peek_reg(reg);
        if crate::function::is_callable_value(callee) {
            return Ok(());
        }
        Err(RuntimeError {
            thrown: None,
            message: "value is not callable".to_owned(),
        })
    }

    #[inline(always)]
    fn write_call_dst(&mut self, dst: u16, value: Value) {
        if dst != super::reg_code::NO_REG {
            self.write_reg(dst, value);
        }
    }

    /// Invokes an ordinary native function directly from `self.storage.registers`.
    /// Non-reentrant fast built-ins (`try_fast_global_native_call`) borrow
    /// arguments zero-copy without parking `self.storage`; all other native
    /// entries move `callee`, optional `this`, and arguments out of the register
    /// window and park `self.storage` into `RuntimeServices::active_storage` so
    /// any Rust->JS callback executes on the shared stack without borrowing
    /// parked registers.
    fn try_zero_copy_general_native_call(
        &mut self,
        dst: u16,
        this_reg: Option<u16>,
        callee_reg: u16,
        arg_start: u16,
        argc: usize,
    ) -> Result<bool, RuntimeError> {
        let base = self.top_base();
        let abs_callee = base + callee_reg as usize;
        let abs_arg_start = base + arg_start as usize;
        let abs_this = this_reg.map(|r| base + r as usize);
        let is_direct_native = {
            let Value::Function(func) = &self.storage.registers[abs_callee] else {
                return Ok(false);
            };
            if func.bound.is_some() || func.is_class_constructor || func.native_entry.is_none() {
                return Ok(false);
            }
            !matches!(
                func.native,
                Some(
                    NativeFunction::FunctionPrototypeCall
                        | NativeFunction::FunctionPrototypeApply
                        | NativeFunction::ReflectApply
                        | NativeFunction::ReflectConstruct
                )
            )
        };
        if !is_direct_native {
            return Ok(false);
        }

        let fast_result =
            self.try_unparked_fast_native_call(base, abs_this, abs_callee, abs_arg_start, argc);

        let result = if let Some(fast_res) = fast_result {
            if let Some(i) = abs_this {
                store_slot(&mut self.storage.registers[i], Value::Undefined);
            }
            store_slot(&mut self.storage.registers[abs_callee], Value::Undefined);
            for slot in &mut self.storage.registers[abs_arg_start..abs_arg_start + argc] {
                store_slot(slot, Value::Undefined);
            }
            fast_res
        } else if argc <= 2 {
            let this_val = abs_this.map_or(Value::Undefined, |i| {
                std::mem::replace(&mut self.storage.registers[i], Value::Undefined)
            });
            let callee_val =
                std::mem::replace(&mut self.storage.registers[abs_callee], Value::Undefined);
            let mut stack_args = [const { Value::Undefined }; 2];
            for (dst_arg, src_reg) in stack_args
                .iter_mut()
                .take(argc)
                .zip(&mut self.storage.registers[abs_arg_start..abs_arg_start + argc])
            {
                *dst_arg = std::mem::replace(src_reg, Value::Undefined);
            }
            let Value::Function(func) = &callee_val else {
                unreachable!("checked native function");
            };
            crate::diagnostics::count!(native_calls);
            let entry = func.native_entry.expect("checked native entry");
            let mut parked = self.park_context();
            crate::native::call_native_function(
                entry,
                crate::native::CallInfo {
                    callee: func,
                    this_value: &this_val,
                    is_construct: false,
                },
                &stack_args[..argc],
                None,
                None,
                &mut parked.context(),
            )
        } else {
            self.invoke_parked_direct_native_many(abs_this, abs_callee, abs_arg_start, argc)
        };

        if let Some(value) = self.handle_call_result(result)? {
            self.write_call_dst(dst, value);
        }
        Ok(true)
    }

    #[cfg_attr(debug_assertions, inline(never))]
    #[cfg_attr(not(debug_assertions), inline)]
    fn try_unparked_fast_native_call(
        &mut self,
        base: usize,
        abs_this: Option<usize>,
        abs_callee: usize,
        abs_arg_start: usize,
        argc: usize,
    ) -> Option<Result<Value, RuntimeError>> {
        let needs_array_check = matches!(
            &self.storage.registers[abs_callee],
            Value::Function(func)
                if matches!(
                    func.native,
                    Some(
                        NativeFunction::ArrayPrototypePush
                            | NativeFunction::ArrayPrototypePop
                            | NativeFunction::ArrayPrototypeShift
                            | NativeFunction::ArrayPrototypeUnshift
                            | NativeFunction::ArrayPrototypeReverse
                            | NativeFunction::ArrayPrototypeIndexOf
                            | NativeFunction::ArrayPrototypeLastIndexOf
                            | NativeFunction::ArrayPrototypeIncludes
                    )
                )
        );
        let plain_dense_array = needs_array_check
            && abs_this.is_some_and(|i| {
                matches!(
                    &self.storage.registers[i],
                    Value::Array(arr) if arr.is_plain_dense_default_proto()
                )
            })
            && self.array_prototype_chain_has_index_hazard() == Some(false);
        let top = self.storage.frames.len() - 1;
        let header = &mut self.storage.frames[top];
        let regs = &self.storage.registers;
        let prefix = &regs[base - PREFIX..base];
        let callee_val = &regs[abs_callee];
        let this_val = abs_this.map_or(&Value::Undefined, |i| &regs[i]);
        let args = &regs[abs_arg_start..abs_arg_start + argc];
        let mut ctx = if top == self.boundary_depth && (header.flags & ROOT_FULL_ENV) != 0 {
            crate::context::Context {
                runtime: self.runtime,
                activation: crate::context::ActivationBorrow::Full(
                    self.root_env.as_deref_mut().expect("root activation"),
                ),
                native: None,
            }
        } else if let Some(owner) = header.service.owner.get_mut() {
            crate::context::Context {
                runtime: self.runtime,
                activation: crate::context::ActivationBorrow::Full(owner),
                native: None,
            }
        } else {
            let Value::Function(active_fn) = &prefix[0] else {
                unreachable!("indexed frame carries callee function");
            };
            header.service.view(active_fn, prefix, self.runtime)
        };
        if let Some(fast_res) = try_fast_global_native_call(callee_val, this_val, args, &mut ctx) {
            return Some(fast_res);
        }
        let Value::Function(func) = callee_val else {
            return None;
        };
        if func
            .native
            .is_some_and(|native| native.is_non_reentrant_call(this_val, args, plain_dense_array))
        {
            crate::diagnostics::count!(native_calls);
            return Some(crate::native::call_native_function(
                func.native_entry.expect("checked native entry"),
                crate::native::CallInfo {
                    callee: func,
                    this_value: this_val,
                    is_construct: false,
                },
                args,
                None,
                None,
                &mut ctx,
            ));
        }
        None
    }

    #[cold]
    #[inline(never)]
    fn invoke_parked_direct_native_many(
        &mut self,
        abs_this: Option<usize>,
        abs_callee: usize,
        abs_arg_start: usize,
        argc: usize,
    ) -> Result<Value, RuntimeError> {
        let this_val = abs_this.map_or(Value::Undefined, |i| {
            std::mem::replace(&mut self.storage.registers[i], Value::Undefined)
        });
        let callee_val =
            std::mem::replace(&mut self.storage.registers[abs_callee], Value::Undefined);
        let mut vec_args = Vec::with_capacity(argc);
        for src_reg in &mut self.storage.registers[abs_arg_start..abs_arg_start + argc] {
            vec_args.push(std::mem::replace(src_reg, Value::Undefined));
        }
        let Value::Function(func) = &callee_val else {
            unreachable!("checked native function");
        };
        crate::diagnostics::count!(native_calls);
        let entry = func.native_entry.expect("checked native entry");
        let mut parked = self.park_context();
        crate::native::call_native_function(
            entry,
            crate::native::CallInfo {
                callee: func,
                this_value: &this_val,
                is_construct: false,
            },
            &vec_args,
            None,
            None,
            &mut parked.context(),
        )
    }

    #[inline(never)]
    pub(super) fn call_with_discard(
        &mut self,
        dst: u16,
        base: u16,
        argc: usize,
        discard: bool,
    ) -> Result<Option<FrameExit>, RuntimeError> {
        let effective_dst = if discard {
            super::reg_code::NO_REG
        } else {
            dst
        };
        if let Some(exit) =
            self.try_fast_direct_leaf_call(effective_dst, None, base, base + 1, argc)?
        {
            return Ok(exit);
        }
        if self.try_zero_copy_general_native_call(effective_dst, None, base, base + 1, argc)? {
            return Ok(None);
        }
        let callee = self.take_reg(base);
        if argc <= 8 {
            let mut buf = [const { Value::Undefined }; 8];
            for (i, slot) in buf.iter_mut().take(argc).enumerate() {
                *slot = self.take_reg(base + 1 + i as u16);
            }
            self.dispatch_call_slice(effective_dst, callee, Value::Undefined, &buf[..argc])
        } else {
            let args = self.take_arg_vec(base + 1, argc);
            self.dispatch_call_slice(effective_dst, callee, Value::Undefined, &args)
        }
    }

    pub(super) fn call_resolved(
        &mut self,
        dst: u16,
        base: u16,
        argc: usize,
    ) -> Result<Option<FrameExit>, RuntimeError> {
        self.call_resolved_with_discard(dst, base, argc, false)
    }

    #[inline(never)]
    pub(super) fn call_resolved_with_discard(
        &mut self,
        dst: u16,
        base: u16,
        argc: usize,
        discard: bool,
    ) -> Result<Option<FrameExit>, RuntimeError> {
        let effective_dst = if discard {
            super::reg_code::NO_REG
        } else {
            dst
        };
        if let Some(exit) =
            self.try_fast_direct_leaf_call(effective_dst, Some(base), base + 1, base + 2, argc)?
        {
            return Ok(exit);
        }
        // Zero-alloc in-place forwarding for `fn.call(thisArg, a, b, ...)` (`argc >= 1`):
        // `regs[base]` holds `fn`, `regs[base + 1]` holds `Function.prototype.call`,
        // `regs[base + 2]` holds `thisArg`, and `regs[base + 3 ..]` holds `fn`'s args.
        if argc >= 1
            && matches!(
                self.peek_reg(base + 1),
                Value::Function(f)
                    if f.bound.is_none()
                        && f.native == Some(NativeFunction::FunctionPrototypeCall)
                        && Rc::ptr_eq(f.creation_realm(), self.realm())
            )
            && matches!(self.peek_reg(base), Value::Function(_))
        {
            if self.try_fast_native_slice_call(
                effective_dst,
                Some(base + 2),
                base,
                base + 3,
                argc - 1,
            ) {
                crate::diagnostics::count!(native_calls);
                self.write_reg(base + 1, Value::Undefined);
                return Ok(None);
            }
            let caller_base = self.top_base();
            if let Some(exit) = self.try_fast_direct_leaf_call(
                effective_dst,
                Some(base + 2),
                base,
                base + 3,
                argc - 1,
            )? {
                crate::diagnostics::count!(native_calls);
                store_slot(
                    &mut self.storage.registers[caller_base + (base + 1) as usize],
                    Value::Undefined,
                );
                return Ok(exit);
            }
            if self.try_zero_copy_general_native_call(
                effective_dst,
                Some(base + 2),
                base,
                base + 3,
                argc - 1,
            )? {
                crate::diagnostics::count!(native_calls);
                store_slot(
                    &mut self.storage.registers[caller_base + (base + 1) as usize],
                    Value::Undefined,
                );
                return Ok(None);
            }
        }
        if self.try_zero_copy_general_native_call(
            effective_dst,
            Some(base),
            base + 1,
            base + 2,
            argc,
        )? {
            return Ok(None);
        }
        let this_value = self.take_reg(base);
        let callee = self.take_reg(base + 1);
        if argc <= 8 {
            let mut buf = [const { Value::Undefined }; 8];
            for (i, slot) in buf.iter_mut().take(argc).enumerate() {
                *slot = self.take_reg(base + 2 + i as u16);
            }
            self.dispatch_call_slice(effective_dst, callee, this_value, &buf[..argc])
        } else {
            let args = self.take_arg_vec(base + 2, argc);
            self.dispatch_call_slice(effective_dst, callee, this_value, &args)
        }
    }

    fn try_fast_direct_leaf_call(
        &mut self,
        dst: u16,
        this_reg: Option<u16>,
        callee_reg: u16,
        arg_start: u16,
        argc: usize,
    ) -> Result<Option<Option<FrameExit>>, RuntimeError> {
        let kind = {
            let Value::Function(func) = self.peek_reg(callee_reg) else {
                return Ok(None);
            };
            let Some(k) = super::vm_call_fast::fast_call_kind_if_admitted(func) else {
                return Ok(None);
            };
            k
        };

        let Value::Function(func) = self.take_reg(callee_reg) else {
            unreachable!("verified direct leaf function");
        };
        crate::diagnostics::count!(ordinary_call_attempts);
        crate::diagnostics::count!(direct_leaf_frames);

        let caller_base = self.top_base();
        if let Err(overflow_error) = self
            .runtime
            .stack_policy
            .try_push_js_frame(func.creation_realm())
        {
            if let Some(r) = this_reg {
                store_slot(
                    &mut self.storage.registers[caller_base + r as usize],
                    Value::Undefined,
                );
            }
            let start = caller_base + arg_start as usize;
            for slot in &mut self.storage.registers[start..start + argc] {
                store_slot(slot, Value::Undefined);
            }
            drop(func);
            self.raise_in_current_frame(overflow_error)?;
            return Ok(Some(None));
        }

        let (width, uses_this) = {
            let bc = func.bytecode.as_deref().expect("checked bytecode");
            let tpl = bc
                .direct_leaf_template()
                .expect("checked direct leaf template");
            (usize::from(tpl.num_registers), tpl.uses_this)
        };

        let raw_this = match this_reg {
            Some(r) if uses_this => Some(self.take_reg(r)),
            Some(r) => {
                self.write_reg(r, Value::Undefined);
                None
            }
            None => None,
        };
        let recv = receiver(&func, raw_this, uses_this, self.runtime);

        self.flush_active_to_top();
        if let Err(err) = self
            .storage
            .push(Value::Function(func), recv, None, width, argc, dst, 0)
        {
            self.runtime.stack_policy.pop_js_frame();
            let start = caller_base + arg_start as usize;
            for slot in &mut self.storage.registers[start..start + argc] {
                store_slot(slot, Value::Undefined);
            }
            self.raise_in_current_frame(err)?;
            return Ok(Some(None));
        }

        let callee_base = self.top_base();
        {
            let (callers, callee_region) =
                self.storage.registers.split_at_mut(callee_base - PREFIX);
            let (prefix, callee_tail) = callee_region.split_at_mut(PREFIX);
            let Value::Function(callee_fn) = &prefix[0] else {
                unreachable!("pushed direct leaf callee");
            };
            let tpl = callee_fn
                .bytecode
                .as_deref()
                .expect("checked bytecode")
                .direct_leaf_template()
                .expect("checked direct leaf template");
            let copy_count = argc.min(tpl.param_slots.len());
            let start = caller_base + arg_start as usize;
            if tpl.param_slots_are_identity {
                for (i, dst_slot) in callee_tail.iter_mut().take(copy_count).enumerate() {
                    let val = std::mem::replace(&mut callers[start + i], Value::Undefined);
                    store_slot(dst_slot, val);
                }
            } else {
                for i in 0..copy_count {
                    let val = std::mem::replace(&mut callers[start + i], Value::Undefined);
                    store_slot(&mut callee_tail[tpl.param_slots[i] as usize], val);
                }
            }
            for slot in &mut callers[start + copy_count..start + argc] {
                store_slot(slot, Value::Undefined);
            }
        }

        self.finalize_direct_leaf_push_from_top(kind);
        crate::diagnostics::count!(same_vm_frame_entries);
        Ok(Some(Some(FrameExit::PushedFrame)))
    }

    pub(super) fn call_resolved_guarded_math_unary(
        &mut self,
        dst: u16,
        base: u16,
    ) -> Result<Option<FrameExit>, RuntimeError> {
        if try_guarded_math_unary_in_regs(self.regs_mut(), dst, base) {
            return Ok(None);
        }
        self.call_resolved(dst, base, 1)
    }

    pub(super) fn call_spread(
        &mut self,
        dst: u16,
        callee_reg: u16,
        args_reg: u16,
    ) -> Result<Option<FrameExit>, RuntimeError> {
        let arguments = self.pop_argument_array(args_reg, "function call spread")?;
        let callee = self.take_reg(callee_reg);
        self.dispatch_call_slice(dst, callee, Value::Undefined, &arguments)
    }

    pub(super) fn call_resolved_spread(
        &mut self,
        dst: u16,
        recv_reg: u16,
        callee_reg: u16,
    ) -> Result<Option<FrameExit>, RuntimeError> {
        let arguments = self.pop_argument_array(callee_reg + 1, "super method call spread")?;
        let callee = self.take_reg(callee_reg);
        let this_value = self.take_reg(recv_reg);
        self.dispatch_call_slice(dst, callee, this_value, &arguments)
    }

    pub(super) fn call_direct_eval(
        &mut self,
        dst: u16,
        base: u16,
        argc: usize,
        is_strict: bool,
    ) -> Result<Option<FrameExit>, RuntimeError> {
        let callee = self.take_reg(base);
        let args = self.take_arg_vec(base + 1, argc);
        self.invoke_direct_eval_or_call(dst, callee, &args, is_strict)
    }

    pub(super) fn call_direct_eval_spread(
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
            &callee,
            Value::Function(function)
                if function.native == Some(NativeFunction::Eval)
                    && Rc::ptr_eq(function.creation_realm(), self.realm())
        );
        if !effective_direct_eval {
            return self.dispatch_call_slice(dst, callee, Value::Undefined, arguments);
        }
        if let Some(result) = try_fast_global_native_call(
            &callee,
            &Value::Undefined,
            arguments,
            &mut self.unparked_context(),
        ) {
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
        let Value::Function(function) = &callee else {
            unreachable!("direct eval function");
        };
        let result = self.with_parked_context(|ctx| {
            crate::native::call_native_function(
                function.native_entry.expect("eval entry"),
                crate::native::CallInfo {
                    callee: function,
                    this_value: &Value::Undefined,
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

    pub(super) fn construct_with_discard(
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
            super::reg_code::NO_REG
        } else {
            dst
        };
        let callee = self.take_reg(base);
        if argc <= 8 {
            let mut buf = [const { Value::Undefined }; 8];
            for (i, slot) in buf.iter_mut().take(argc).enumerate() {
                *slot = self.take_reg(base + 1 + i as u16);
            }
            self.dispatch_construct_slice(effective_dst, callee.clone(), callee, &buf[..argc])
        } else {
            let args = self.take_arg_vec(base + 1, argc);
            self.dispatch_construct_slice(effective_dst, callee.clone(), callee, &args)
        }
    }

    pub(super) fn construct_spread(
        &mut self,
        dst: u16,
        callee_reg: u16,
        args_reg: u16,
    ) -> Result<Option<FrameExit>, RuntimeError> {
        let arguments = self.pop_argument_array(args_reg, "constructor spread")?;
        let callee = self.take_reg(callee_reg);
        self.dispatch_construct_slice(dst, callee.clone(), callee, &arguments)
    }

    fn take_arg_vec(&mut self, start_reg: u16, argc: usize) -> Vec<Value> {
        let mut args = Vec::with_capacity(argc);
        for i in 0..argc {
            args.push(self.take_reg(start_reg + i as u16));
        }
        args
    }

    /// Iteratively unwraps bound and same-realm forwarding functions (`call`,
    /// `apply`, `Reflect.apply`, `Reflect.construct`), pushing synchronous
    /// bytecode callees onto `self.pending_frame_entry`.
    fn dispatch_call_slice(
        &mut self,
        dst: u16,
        mut callee: Value,
        mut this_value: Value,
        initial_args: &[Value],
    ) -> Result<Option<FrameExit>, RuntimeError> {
        let mut owned_args: Option<Vec<Value>> = None;
        loop {
            let args: &[Value] = owned_args.as_deref().unwrap_or(initial_args);
            let Value::Function(func) = &callee else {
                let result = self.with_parked_context(|ctx| {
                    crate::function::call_with_arguments(
                        &callee, this_value, args, ctx, false, None,
                    )
                });
                if let Some(value) = self.handle_call_result(result)? {
                    self.write_call_dst(dst, value);
                }
                return Ok(None);
            };

            if let Some(bound) = &func.bound {
                if matches!(
                    &bound.target,
                    Value::Function(target)
                        if target.native == Some(NativeFunction::FunctionPrototypeCall)
                            && Rc::ptr_eq(target.creation_realm(), self.realm())
                ) {
                    let mut combined = Vec::with_capacity(bound.arguments.len() + args.len());
                    combined.extend_from_slice(&bound.arguments);
                    combined.extend_from_slice(args);
                    let next_this = combined.first().cloned().unwrap_or(Value::Undefined);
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
                if let Some(result) = try_fast_global_native_call(
                    &callee,
                    &this_value,
                    args,
                    &mut self.unparked_context(),
                ) {
                    if let Some(value) = self.handle_call_result(result)? {
                        self.write_call_dst(dst, value);
                    }
                    return Ok(None);
                }
                if func.native == Some(NativeFunction::FunctionPrototypeApply)
                    && let Some(result) = crate::function::apply_dense_native_fast_path(
                        &this_value,
                        args,
                        &self.unparked_context(),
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
                            crate::diagnostics::count!(native_calls);
                            let next_this = args.first().cloned().unwrap_or(Value::Undefined);
                            let next_args = args.get(1..).unwrap_or_default().to_vec();
                            callee = this_value;
                            this_value = next_this;
                            owned_args = Some(next_args);
                            continue;
                        }
                        Some(NativeFunction::FunctionPrototypeApply)
                            if crate::function::is_callable_value(&this_value) =>
                        {
                            crate::diagnostics::count!(native_calls);
                            let next_this = args.first().cloned().unwrap_or(Value::Undefined);
                            let arg_array = args.get(1).cloned().unwrap_or(Value::Undefined);
                            let list_res = self.with_parked_context(|ctx| {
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
                            let target = args.first().cloned().unwrap_or(Value::Undefined);
                            if crate::function::is_callable_value(&target) {
                                crate::diagnostics::count!(native_calls);
                                let next_this = args.get(1).cloned().unwrap_or(Value::Undefined);
                                let arg_list = args.get(2).cloned().unwrap_or(Value::Undefined);
                                let list_res = self.with_parked_context(|ctx| {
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
                            let target = args.first().cloned().unwrap_or(Value::Undefined);
                            let new_target = args.get(2).cloned().unwrap_or_else(|| target.clone());
                            if crate::reflect::ensure_reflect_constructor(&target, "target").is_ok()
                                && crate::reflect::ensure_reflect_constructor(
                                    &new_target,
                                    "newTarget",
                                )
                                .is_ok()
                            {
                                crate::diagnostics::count!(native_calls);
                                let arg_list = args.get(1).cloned().unwrap_or(Value::Undefined);
                                let list_res = self.with_parked_context(|ctx| {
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
                let result = self.with_parked_context(|ctx| {
                    crate::function::call_with_arguments(
                        &callee, this_value, args, ctx, false, None,
                    )
                });
                if let Some(value) = self.handle_call_result(result)? {
                    self.write_call_dst(dst, value);
                }
                return Ok(None);
            }

            if func.is_generator || func.is_async || func.bytecode.is_none() {
                let result = self.with_parked_context(|ctx| {
                    crate::function::call_with_arguments(
                        &callee, this_value, args, ctx, false, None,
                    )
                });
                if let Some(value) = self.handle_call_result(result)? {
                    self.write_call_dst(dst, value);
                }
                return Ok(None);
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
                    &mut self.unparked_context(),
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
                    &mut self.unparked_context(),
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

    /// Iteratively unwraps bound constructors and routes synchronous bytecode
    /// constructors onto `self.pending_frame_entry`.
    fn dispatch_construct_slice(
        &mut self,
        dst: u16,
        mut target: Value,
        mut new_target: Value,
        initial_args: &[Value],
    ) -> Result<Option<FrameExit>, RuntimeError> {
        let mut owned_args: Option<Vec<Value>> = None;
        loop {
            let args: &[Value] = owned_args.as_deref().unwrap_or(initial_args);
            if let Value::Function(func) = &target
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

            if let [Value::Number(date_value)] = args
                && matches!(
                    &target,
                    Value::Function(func) if func.native_kind() == Some(NativeFunction::Date)
                )
                && target.same_value(&new_target)
            {
                let result = crate::date::fast_construct_date_from_number(
                    target,
                    *date_value,
                    &mut self.unparked_context(),
                );
                if let Some(value) = self.handle_call_result(result)? {
                    self.write_call_dst(dst, value);
                }
                return Ok(None);
            }

            let Value::Function(func) = &target else {
                let result = self.with_parked_context(|ctx| {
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
                let result = self.with_parked_context(|ctx| {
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
                        let init_res = self.with_parked_context(|ctx| {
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
                            Value::Object(receiver.clone()),
                            args,
                            &mut self.unparked_context(),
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
                        Value::Object(receiver.clone()),
                        args,
                        &mut self.unparked_context(),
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
                    Value::Undefined,
                    args,
                    &mut self.unparked_context(),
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

            let proto_res = self.with_parked_context(|ctx| {
                crate::function::construct_prototype_slot(&target, &new_target, ctx)
            });
            let Some(prototype) = self.handle_runtime_result(proto_res)? else {
                return Ok(None);
            };
            let atoms = self.realm().atoms();
            let receiver = match &new_target {
                Value::Function(nt_fn) => nt_fn.new_instance_receiver(prototype, atoms),
                _ => ObjectRef::with_prototype_slot(HashMap::new(), prototype, atoms),
            };
            let this_value = Value::Object(receiver.clone());
            if func.is_class_constructor {
                let init_res = self.with_parked_context(|ctx| {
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
                &mut self.unparked_context(),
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

pub(super) fn math_unary(native: NativeFunction, argument: f64) -> Option<f64> {
    let value = match native {
        NativeFunction::MathAbs => argument.abs(),
        NativeFunction::MathSqrt => argument.sqrt(),
        NativeFunction::MathFloor => argument.floor(),
        NativeFunction::MathCeil => argument.ceil(),
        NativeFunction::MathTrunc => argument.trunc(),
        NativeFunction::MathRound => crate::math::round_number(argument),
        NativeFunction::MathSin => argument.sin(),
        NativeFunction::MathCos => argument.cos(),
        NativeFunction::MathTan => argument.tan(),
        NativeFunction::MathExp => argument.exp(),
        NativeFunction::MathLog => argument.ln(),
        NativeFunction::MathAcos => argument.acos(),
        NativeFunction::MathAcosh => argument.acosh(),
        NativeFunction::MathAsin => argument.asin(),
        NativeFunction::MathAsinh => argument.asinh(),
        NativeFunction::MathAtan => argument.atan(),
        NativeFunction::MathAtanh => argument.atanh(),
        NativeFunction::MathCbrt => argument.cbrt(),
        NativeFunction::MathCosh => argument.cosh(),
        NativeFunction::MathExpm1 => argument.exp_m1(),
        NativeFunction::MathLog1p => argument.ln_1p(),
        NativeFunction::MathLog10 => argument.log10(),
        NativeFunction::MathLog2 => argument.log2(),
        NativeFunction::MathSinh => argument.sinh(),
        NativeFunction::MathTanh => argument.tanh(),
        NativeFunction::MathSign => {
            if argument.is_nan() || argument == 0.0 {
                argument
            } else if argument.is_sign_negative() {
                -1.0
            } else {
                1.0
            }
        }
        NativeFunction::MathFround => f64::from(argument as f32),
        _ => return None,
    };
    Some(value)
}

pub(super) fn try_fast_global_native_call(
    callee: &Value,
    this_value: &Value,
    arguments: &[Value],
    context: &mut crate::context::Context<'_>,
) -> Option<Result<Value, RuntimeError>> {
    let Value::Function(function) = callee else {
        return None;
    };
    let native = function.native?;
    let info = crate::native::CallInfo {
        callee: function,
        this_value,
        is_construct: false,
    };
    let native_site = crate::context::NativeSite {
        info: &info,
        target: None,
        direct_eval: None,
    };
    let mut site = context.with_native(&native_site);
    let context = &mut site;
    let result = match native {
        NativeFunction::DecodeUri
        | NativeFunction::DecodeUriComponent
        | NativeFunction::EncodeUri
        | NativeFunction::EncodeUriComponent => {
            let source = match arguments.first().cloned().unwrap_or(Value::Undefined) {
                Value::String(source) => source,
                Value::Undefined => "undefined".to_owned().into(),
                _ => return None,
            };
            let result = match native {
                NativeFunction::DecodeUri => crate::global::decode_uri_string(&source),
                NativeFunction::DecodeUriComponent => {
                    crate::global::decode_uri_component_string(&source)
                }
                NativeFunction::EncodeUri => crate::global::encode_uri_string(&source),
                NativeFunction::EncodeUriComponent => {
                    crate::global::encode_uri_component_string(&source)
                }
                _ => unreachable!("URI native matched above"),
            };
            result.map(Value::String)
        }
        NativeFunction::StringFromCharCode => {
            if let [Value::Number(number)] = arguments {
                let code_unit = crate::to_uint32_number(*number) as u16;
                crate::diagnostics::count!(native_calls);
                return Some(Ok(Value::String(crate::JsString::from_code_unit(
                    code_unit,
                ))));
            }
            let result = fast_string_from_char_code_primitives(arguments)?;
            result.map(Value::String)
        }
        NativeFunction::ParseInt => {
            let source = match arguments.first().cloned().unwrap_or(Value::Undefined) {
                Value::String(source) => source,
                Value::Undefined => "undefined".to_owned().into(),
                _ => return None,
            };
            let radix = match arguments.get(1).cloned().unwrap_or(Value::Undefined) {
                Value::Undefined => 0,
                Value::Number(number) => to_int32_number(number),
                _ => return None,
            };
            let prefix = source.units().trim_start_ecmascript().ascii_prefix_cow();
            Ok(Value::Number(crate::number::parse_int_string(
                &prefix, radix,
            )))
        }
        NativeFunction::ParseFloat => {
            let source = match arguments.first().cloned().unwrap_or(Value::Undefined) {
                Value::String(source) => source,
                Value::Undefined => "undefined".to_owned().into(),
                _ => return None,
            };
            let prefix = source.units().trim_start_ecmascript().ascii_prefix_cow();
            Ok(Value::Number(crate::number::parse_float_string(&prefix)))
        }
        NativeFunction::MathAbs
        | NativeFunction::MathAcos
        | NativeFunction::MathAcosh
        | NativeFunction::MathAsin
        | NativeFunction::MathAsinh
        | NativeFunction::MathAtan
        | NativeFunction::MathAtanh
        | NativeFunction::MathCbrt
        | NativeFunction::MathCeil
        | NativeFunction::MathCos
        | NativeFunction::MathCosh
        | NativeFunction::MathExp
        | NativeFunction::MathExpm1
        | NativeFunction::MathFloor
        | NativeFunction::MathLog
        | NativeFunction::MathLog1p
        | NativeFunction::MathLog10
        | NativeFunction::MathLog2
        | NativeFunction::MathSin
        | NativeFunction::MathSinh
        | NativeFunction::MathSqrt
        | NativeFunction::MathTan
        | NativeFunction::MathTanh
        | NativeFunction::MathTrunc => {
            Ok(Value::Number(fast_primitive_unary_math(native, arguments)?))
        }
        NativeFunction::MathPow => Ok(Value::Number(fast_primitive_math_pow(arguments)?)),
        NativeFunction::MathRandom if arguments.is_empty() => crate::math::native_math_random(),
        NativeFunction::ArrayPrototypeIndexOf => Ok(crate::array::fast_dense_array_index_of(
            this_value, arguments, context,
        )?),
        NativeFunction::Eval => {
            let Some(Value::String(source)) = arguments.first() else {
                return None;
            };
            if crate::global::eval_source_is_only_comments_and_whitespace(source) {
                crate::diagnostics::count!(native_calls);
                return Some(Ok(Value::Undefined));
            }
            match crate::global::try_eval_regexp_literal_source(source, context) {
                Ok(Some(value)) => Ok(value),
                Ok(None) => return None,
                Err(error) => Err(error),
            }
        }
        NativeFunction::NumberPrototypeToString => {
            let Value::Number(number) = this_value else {
                return None;
            };
            let radix = match arguments.first() {
                None | Some(Value::Undefined) => 10,
                Some(Value::Number(radix)) if radix.fract() == 0.0 => {
                    if !(2.0..=36.0).contains(radix) {
                        return None;
                    }
                    *radix as u32
                }
                _ => return None,
            };
            crate::number::number_to_radix_string(*number, radix).map(|s| Value::String(s.into()))
        }
        NativeFunction::DatePrototypeGetTime => {
            crate::date::native_date_prototype_get_time(this_value.clone())
        }
        NativeFunction::DatePrototypeGetTimezoneOffset => {
            crate::date::native_date_prototype_get_timezone_offset(this_value.clone())
        }
        NativeFunction::DatePrototypeGetYear => {
            crate::date::native_date_prototype_get_year(this_value.clone())
        }
        NativeFunction::DatePrototypeGetUtcDate => {
            crate::date::native_date_prototype_get_utc_date(this_value.clone())
        }
        NativeFunction::DatePrototypeGetUtcDay => {
            crate::date::native_date_prototype_get_utc_day(this_value.clone())
        }
        NativeFunction::DatePrototypeGetUtcFullYear => {
            crate::date::native_date_prototype_get_utc_full_year(this_value.clone())
        }
        NativeFunction::DatePrototypeGetUtcHours => {
            crate::date::native_date_prototype_get_utc_hours(this_value.clone())
        }
        NativeFunction::DatePrototypeGetUtcMilliseconds => {
            crate::date::native_date_prototype_get_utc_milliseconds(this_value.clone())
        }
        NativeFunction::DatePrototypeGetUtcMinutes => {
            crate::date::native_date_prototype_get_utc_minutes(this_value.clone())
        }
        NativeFunction::DatePrototypeGetUtcMonth => {
            crate::date::native_date_prototype_get_utc_month(this_value.clone())
        }
        NativeFunction::DatePrototypeGetUtcSeconds => {
            crate::date::native_date_prototype_get_utc_seconds(this_value.clone())
        }
        NativeFunction::DatePrototypeValueOf => {
            crate::date::native_date_prototype_value_of(this_value.clone())
        }
        NativeFunction::DatePrototypeSetTime => {
            if !matches!(arguments.first(), Some(Value::Number(_)))
                || arguments
                    .iter()
                    .skip(1)
                    .any(|value| !matches!(value, Value::Undefined))
            {
                return None;
            }
            let env = &mut *context;
            crate::date::native_date_prototype_set_time(this_value.clone(), arguments, env)
        }
        NativeFunction::StringPrototypeSlice
        | NativeFunction::StringPrototypeSubstr
        | NativeFunction::StringPrototypeSubstring => {
            fast_string_sequence_native(native, this_value, arguments, context)?
        }
        NativeFunction::StringPrototypeCharAt => {
            let Value::String(text) = this_value else {
                return None;
            };
            let position = match arguments.first() {
                None | Some(Value::Undefined) => 0.0,
                Some(Value::Number(number)) if number.is_nan() => 0.0,
                Some(Value::Number(number)) => number.trunc(),
                _ => return None,
            };
            let code_unit = if position < 0.0 || position >= usize::MAX as f64 {
                None
            } else {
                text.unit_at(position as usize)
            };
            Ok(Value::String(match code_unit {
                Some(code_unit) => crate::JsString::from_code_unit(code_unit),
                None => crate::JsString::default(),
            }))
        }
        NativeFunction::StringPrototypeCharCodeAt => {
            Ok(fast_primitive_string_char_code_at(this_value, arguments)?)
        }
        NativeFunction::StringPrototypeConcat => {
            let Value::String(_) = this_value else {
                return None;
            };
            if !arguments
                .iter()
                .all(|value| matches!(value, Value::String(_) | Value::Number(_)))
            {
                return None;
            }
            let env = &mut *context;
            crate::string::native_string_prototype_concat(this_value.clone(), arguments, env)
        }
        NativeFunction::RegExpPrototypeTest => {
            let Value::Object(obj) = this_value else {
                return None;
            };
            if !matches!(arguments.first(), Some(Value::String(_)))
                || !matches!(
                    obj.own_data_property_read("lastIndex"),
                    crate::value::OwnDataPropertyRead::Data(Value::Number(_))
                )
            {
                return None;
            }
            let env = &mut *context;
            crate::regexp::native_regexp_prototype_test(this_value.clone(), arguments, env)
        }
        NativeFunction::Test262AssertSameValue => {
            crate::global::native_test262_assert_same_value(arguments)
        }
        _ => return None,
    };
    crate::diagnostics::count!(native_calls);
    Some(result.map_err(|error| crate::error::capture_error_origin(error, context)))
}

fn fast_primitive_unary_math(native: NativeFunction, arguments: &[Value]) -> Option<f64> {
    let number = match arguments.first() {
        Some(Value::Number(number)) => *number,
        None | Some(Value::Undefined) => f64::NAN,
        _ => return None,
    };
    let result = match native {
        NativeFunction::MathAbs => number.abs(),
        NativeFunction::MathAcos => number.acos(),
        NativeFunction::MathAcosh => number.acosh(),
        NativeFunction::MathAsin => number.asin(),
        NativeFunction::MathAsinh => number.asinh(),
        NativeFunction::MathAtan => number.atan(),
        NativeFunction::MathAtanh => number.atanh(),
        NativeFunction::MathCbrt => number.cbrt(),
        NativeFunction::MathCeil => number.ceil(),
        NativeFunction::MathCos => number.cos(),
        NativeFunction::MathCosh => number.cosh(),
        NativeFunction::MathExp => number.exp(),
        NativeFunction::MathExpm1 => number.exp_m1(),
        NativeFunction::MathFloor => number.floor(),
        NativeFunction::MathLog => number.ln(),
        NativeFunction::MathLog1p => number.ln_1p(),
        NativeFunction::MathLog10 => number.log10(),
        NativeFunction::MathLog2 => number.log2(),
        NativeFunction::MathSin => number.sin(),
        NativeFunction::MathSinh => number.sinh(),
        NativeFunction::MathSqrt => number.sqrt(),
        NativeFunction::MathTan => number.tan(),
        NativeFunction::MathTanh => number.tanh(),
        NativeFunction::MathTrunc => number.trunc(),
        _ => return None,
    };
    Some(result)
}

fn fast_primitive_math_pow(arguments: &[Value]) -> Option<f64> {
    let primitive_number = |value: Option<&Value>| match value {
        Some(Value::Number(number)) => Some(*number),
        None | Some(Value::Undefined) => Some(f64::NAN),
        _ => None,
    };
    let base = primitive_number(arguments.first())?;
    let exponent = primitive_number(arguments.get(1))?;
    Some(crate::operations::number_exponentiate(base, exponent))
}

fn fast_primitive_string_char_code_at(this_value: &Value, arguments: &[Value]) -> Option<Value> {
    let Value::String(value) = this_value else {
        return None;
    };
    let number = match arguments.first() {
        Some(Value::Number(number)) => *number,
        None | Some(Value::Undefined) => 0.0,
        _ => return None,
    };
    let position = if number.is_nan() { 0.0 } else { number.trunc() };
    let code_unit = if position < 0.0 || !position.is_finite() {
        None
    } else {
        value.unit_at(position as usize)
    };
    Some(Value::Number(code_unit.map_or(f64::NAN, f64::from)))
}

fn fast_string_sequence_native(
    native: NativeFunction,
    this_value: &Value,
    arguments: &[Value],
    context: &mut crate::context::Context<'_>,
) -> Option<Result<Value, RuntimeError>> {
    if !matches!(this_value, Value::String(_)) {
        return None;
    }
    if !arguments
        .iter()
        .all(|value| matches!(value, Value::Number(_) | Value::Undefined))
    {
        return None;
    }
    let env = &mut *context;
    let result = match native {
        NativeFunction::StringPrototypeSlice => {
            crate::string::native_string_prototype_slice(this_value.clone(), arguments, env)
        }
        NativeFunction::StringPrototypeSubstr => {
            crate::string::native_string_prototype_substr(this_value.clone(), arguments, env)
        }
        NativeFunction::StringPrototypeSubstring => {
            crate::string::native_string_prototype_substring(this_value.clone(), arguments, env)
        }
        _ => unreachable!("string sequence native fast path only accepts sequence natives"),
    };
    Some(result)
}

fn fast_string_from_char_code_numbers(arguments: &[Value]) -> crate::JsString {
    let mut result = crate::value::JsStringBuilder::with_capacity(arguments.len());
    for value in arguments {
        let code_unit = match value {
            Value::Number(number) if number.is_finite() && *number != 0.0 => {
                number.trunc().rem_euclid(65_536.0) as u16
            }
            Value::Number(_) => 0,
            _ => unreachable!("fast path only accepts numeric arguments"),
        };
        result.push_unit(code_unit);
    }
    result.finish()
}

pub(super) fn fast_string_from_char_code_primitives(
    arguments: &[Value],
) -> Option<Result<crate::JsString, RuntimeError>> {
    if arguments
        .iter()
        .all(|value| matches!(value, Value::Number(_)))
    {
        return Some(Ok(fast_string_from_char_code_numbers(arguments)));
    }

    let mut result = crate::value::JsStringBuilder::with_capacity(arguments.len());
    for value in arguments {
        let number = match value {
            Value::Number(number) => *number,
            Value::String(source) => match crate::conversion::js_string_to_number(source) {
                Ok(number) => number,
                Err(error) => return Some(Err(error)),
            },
            Value::Boolean(true) => 1.0,
            Value::Boolean(false) | Value::Null => 0.0,
            Value::Undefined => f64::NAN,
            Value::BigInt(_) => {
                return Some(Err(RuntimeError {
                    thrown: None,
                    message: "TypeError: cannot convert BigInt to number".to_owned(),
                }));
            }
            Value::Object(_)
            | Value::Function(_)
            | Value::Array(_)
            | Value::Map(_)
            | Value::Set(_)
            | Value::Proxy(_) => return None,
        };
        let code_unit = if number.is_finite() && number != 0.0 {
            number.trunc().rem_euclid(65_536.0) as u16
        } else {
            0
        };
        result.push_unit(code_unit);
    }
    Some(Ok(result.finish()))
}

#[cfg(test)]
mod tests {
    use super::super::compiler::compile_script;

    #[test]
    fn native_argument_borrows_preserve_reusable_register_capacity() {
        let script = qjs_parser::parse_script(&"Math.max(1, 2);".repeat(40)).unwrap();
        let code = compile_script(&script).unwrap();
        let (mut runtime, activation) = crate::context::HostRoot::script().into_parts();
        let creation = activation.creation_context();
        for _ in 0..2 {
            let activation = crate::context::ActivationContext::new(
                creation.clone(),
                crate::context::ExecutionMode::Script,
            );
            let mut vm = super::super::vm::Vm::new(&code, &mut runtime, activation).unwrap();
            assert_eq!(vm.run().unwrap(), crate::Value::Number(2.0));
            drop(vm);
            let storage = runtime.frame_stacks.take(false);
            assert!(
                storage.registers.capacity() > 0,
                "native return discarded the caller's reusable stack storage"
            );
            runtime.frame_stacks.put(storage);
        }
    }

    #[test]
    fn mutable_upvalue_direct_leaf_closures_update_shared_cells_and_preserve_errors() {
        assert_eq!(
            crate::eval(
                "function runLet() {\
                     let acc = 0;\
                     const add = (x, y) => { acc += x + y; return acc; };\
                     let last = 0;\
                     for (let i = 0; i < 1000; i++) { last = add(i, 1); }\
                     return acc + ':' + last;\
                 }\
                 function runVarAndMethod() {\
                     var total = 0;\
                     var obj = { step: 2, bump(v) { total += v + this.step; return total; } };\
                     for (var i = 0; i < 1000; i++) { obj.bump(i); }\
                     return total;\
                 }\
                 runLet() + '|' + runVarAndMethod();"
            ),
            Ok(crate::Value::String("500500:500500|501500".into()))
        );

        // TDZ on uninitialized outer `let` capture (both read and write).
        assert_eq!(
            crate::eval(
                "function checkTdz() {\
                     const readUninit = () => late;\
                     const writeUninit = () => { late = 9; };\
                     let rErr = false, wErr = false;\
                     try { readUninit(); } catch (e) { rErr = e instanceof ReferenceError; }\
                     try { writeUninit(); } catch (e) { wErr = e instanceof ReferenceError; }\
                     let late = 4;\
                     writeUninit();\
                     return rErr + ':' + wErr + ':' + readUninit();\
                 }\
                 checkTdz();"
            ),
            Ok(crate::Value::String("true:true:9".into()))
        );

        // `const` capture throws TypeError on write while leaving binding intact.
        assert_eq!(
            crate::eval(
                "function checkConst() {\
                     const fixed = 42;\
                     const mutate = (v) => { fixed = v; };\
                     let threw = false;\
                     try { mutate(99); } catch (e) { threw = e instanceof TypeError; }\
                     return threw + ':' + fixed;\
                 }\
                 checkConst();"
            ),
            Ok(crate::Value::String("true:42".into()))
        );

        // Stack-overflow unwinds cleanly and leaves subsequent calls functional.
        assert_eq!(
            crate::eval(
                "function checkOverflow() {\
                     let depth = 0;\
                     const dive = (a, b) => { depth += 1; return dive(a, b) + 1; };\
                     let caught = false;\
                     try { dive({ a: 1 }, { b: 2 }); } catch (e) { caught = e instanceof RangeError; }\
                     const after = ((x) => { depth += x; return depth; })(5);\
                     return caught && depth > 100 && after === depth;\
                 }\
                 checkOverflow();"
            ),
            Ok(crate::Value::Boolean(true))
        );
    }

    #[cfg(feature = "perf-counters")]
    #[test]
    fn mutable_upvalue_closures_take_direct_leaf_frames_and_local_reg_pool() {
        crate::reset_counters();
        let val = crate::eval(
            "function driver() {\
                 let acc = 0;\
                 const add = (x, y) => { acc += x + y; return acc; };\
                 for (let i = 0; i < 1000; i++) { add(i, 1); }\
                 return acc;\
             }\
             driver();",
        )
        .unwrap();
        assert_eq!(val, crate::Value::Number(500_500.0));
        let c = crate::counters().unwrap();
        // `driver` creates a capturing closure (1 generic frame); all 1,000 `add`
        // invocations enter as mutable-upvalue direct-leaf frames.
        assert_eq!(
            c.generic_call_frames, 1,
            "expected only driver generic: {c:?}"
        );
        assert_eq!(c.direct_leaf_frames, 1000);
        assert_eq!(c.local_slot_pool_requests, 1002);
        assert!(
            c.local_slot_allocations <= 3,
            "FrameStorage should reuse register storage without re-allocating: {}",
            c.local_slot_allocations
        );
    }
}
