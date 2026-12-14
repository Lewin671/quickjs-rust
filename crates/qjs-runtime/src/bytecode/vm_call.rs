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

use super::frame_bank::{
    CONSTRUCT, clear_slot, drop_value_fast, receiver_for_used_this, store_into_undefined_slot,
    store_slot,
};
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
    if let Some(function) = (regs[(base + 1) as usize]).as_function()
        && let Some(native) = function.native_kind()
        && let Some(argument) = (regs[(base + 2) as usize]).as_number()
        && let Some(result) = math_unary(native, argument)
    {
        let _ = std::mem::replace(&mut regs[base as usize], Value::undefined());
        let _ = std::mem::replace(&mut regs[(base + 1) as usize], Value::undefined());
        let _ = std::mem::replace(&mut regs[(base + 2) as usize], Value::undefined());
        store_slot(&mut regs[dst as usize], Value::number(result));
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

    /// Invokes an ordinary native function directly from `active_storage.registers`.
    /// Moves `callee`, optional `this`, and arguments out of the register window
    /// in a single pass (clearing caller slots immediately with zero post-call
    /// clear loop and zero `drop_in_place` on initialization), then runs with a
    /// zero-move [`Vm::context`] so any Rust->JS re-entry pushes frames directly
    /// onto `RuntimeServices::active_storage`.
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
        let entry = {
            let Some(func) = (self.runtime.active_storage.registers[abs_callee]).as_function()
            else {
                return Ok(false);
            };
            if func.bound.is_some() || func.is_class_constructor {
                return Ok(false);
            }
            let Some(entry) = func.native_entry else {
                return Ok(false);
            };
            if matches!(
                func.native,
                Some(
                    NativeFunction::FunctionPrototypeCall
                        | NativeFunction::FunctionPrototypeApply
                        | NativeFunction::ReflectApply
                        | NativeFunction::ReflectConstruct
                )
            ) {
                return Ok(false);
            }
            entry
        };

        let result = if argc <= 2 {
            let regs = self.runtime.active_storage.registers.as_mut_slice();
            let this_val = match abs_this {
                Some(i) => std::mem::replace(&mut regs[i], Value::undefined()),
                None => Value::undefined(),
            };
            let callee_val = std::mem::replace(&mut regs[abs_callee], Value::undefined());
            let stack_args: [Value; 2] = match argc {
                0 => [Value::undefined(), Value::undefined()],
                1 => [
                    std::mem::replace(&mut regs[abs_arg_start], Value::undefined()),
                    Value::undefined(),
                ],
                _ => [
                    std::mem::replace(&mut regs[abs_arg_start], Value::undefined()),
                    std::mem::replace(&mut regs[abs_arg_start + 1], Value::undefined()),
                ],
            };
            let res =
                self.invoke_direct_native_slice(entry, &callee_val, &this_val, &stack_args[..argc]);
            let [a0, a1] = stack_args;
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
            if abs_this.is_some() {
                drop_value_fast(this_val);
            } else {
                std::mem::forget(this_val);
            }
            drop(callee_val);
            res
        } else if argc <= 8 {
            self.invoke_direct_native_medium(entry, abs_this, abs_callee, abs_arg_start, argc)
        } else {
            self.invoke_direct_native_many(entry, abs_this, abs_callee, abs_arg_start, argc)
        };

        if let Some(value) = self.handle_call_result(result)? {
            self.write_call_dst(dst, value);
        }
        Ok(true)
    }

    #[inline(always)]
    fn invoke_direct_native_slice(
        &mut self,
        entry: crate::native::NativeEntry,
        callee_val: &Value,
        this_val: &Value,
        args: &[Value],
    ) -> Result<Value, RuntimeError> {
        let mut ctx = self.context();
        if let Some(fast_res) = try_fast_global_native_call(callee_val, this_val, args, &mut ctx) {
            return fast_res;
        }
        let Some(func) = callee_val.as_function() else {
            unreachable!("checked native function");
        };
        crate::diagnostics::count!(native_calls);
        crate::native::call_native_function(
            entry,
            crate::native::CallInfo {
                callee: func,
                this_value: this_val,
                is_construct: false,
            },
            args,
            None,
            None,
            &mut ctx,
        )
    }

    #[inline(never)]
    fn invoke_direct_native_medium(
        &mut self,
        entry: crate::native::NativeEntry,
        abs_this: Option<usize>,
        abs_callee: usize,
        abs_arg_start: usize,
        argc: usize,
    ) -> Result<Value, RuntimeError> {
        let regs = self.runtime.active_storage.registers.as_mut_slice();
        let this_val = match abs_this {
            Some(i) => std::mem::replace(&mut regs[i], Value::undefined()),
            None => Value::undefined(),
        };
        let callee_val = std::mem::replace(&mut regs[abs_callee], Value::undefined());
        let stack_args: [Value; 8] = std::array::from_fn(|i| {
            if i < argc {
                std::mem::replace(&mut regs[abs_arg_start + i], Value::undefined())
            } else {
                Value::undefined()
            }
        });
        let res =
            self.invoke_direct_native_slice(entry, &callee_val, &this_val, &stack_args[..argc]);
        for (i, val) in stack_args.into_iter().enumerate() {
            if i < argc {
                drop_value_fast(val);
            } else {
                std::mem::forget(val);
            }
        }
        if abs_this.is_some() {
            drop_value_fast(this_val);
        } else {
            std::mem::forget(this_val);
        }
        drop(callee_val);
        res
    }

    #[cold]
    #[inline(never)]
    fn invoke_direct_native_many(
        &mut self,
        entry: crate::native::NativeEntry,
        abs_this: Option<usize>,
        abs_callee: usize,
        abs_arg_start: usize,
        argc: usize,
    ) -> Result<Value, RuntimeError> {
        let regs = self.runtime.active_storage.registers.as_mut_slice();
        let this_val = match abs_this {
            Some(i) => std::mem::replace(&mut regs[i], Value::undefined()),
            None => Value::undefined(),
        };
        let callee_val = std::mem::replace(&mut regs[abs_callee], Value::undefined());
        let mut vec_args = Vec::with_capacity(argc);
        for src_reg in &mut regs[abs_arg_start..abs_arg_start + argc] {
            vec_args.push(std::mem::replace(src_reg, Value::undefined()));
        }
        self.invoke_direct_native_slice(entry, &callee_val, &this_val, &vec_args)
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
        self.call_with_discard_fallback(effective_dst, base, argc)
    }

    #[cfg_attr(debug_assertions, inline(always))]
    #[cfg_attr(not(debug_assertions), inline(never))]
    fn call_with_discard_fallback(
        &mut self,
        effective_dst: u16,
        base: u16,
        argc: usize,
    ) -> Result<Option<FrameExit>, RuntimeError> {
        if self.try_zero_copy_general_native_call(effective_dst, None, base, base + 1, argc)? {
            return Ok(None);
        }
        let callee = self.take_reg(base);
        if argc <= 8 {
            let mut buf = [const { Value::undefined() }; 8];
            for (i, slot) in buf.iter_mut().take(argc).enumerate() {
                *slot = self.take_reg(base + 1 + i as u16);
            }
            self.dispatch_call_slice(effective_dst, callee, Value::undefined(), &buf[..argc])
        } else {
            let args = self.take_arg_vec(base + 1, argc);
            self.dispatch_call_slice(effective_dst, callee, Value::undefined(), &args)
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
        self.call_resolved_with_discard_fallback(effective_dst, base, argc)
    }

    #[cfg_attr(debug_assertions, inline(always))]
    #[cfg_attr(not(debug_assertions), inline(never))]
    fn call_resolved_with_discard_fallback(
        &mut self,
        effective_dst: u16,
        base: u16,
        argc: usize,
    ) -> Result<Option<FrameExit>, RuntimeError> {
        // Zero-alloc in-place forwarding for `fn.call(thisArg, a, b, ...)` (`argc >= 1`):
        // `regs[base]` holds `fn`, `regs[base + 1]` holds `Function.prototype.call`,
        // `regs[base + 2]` holds `thisArg`, and `regs[base + 3 ..]` holds `fn`'s args.
        if argc >= 1
            && matches!(
                self.peek_reg(base + 1).view(),
                crate::ValueView::Function(f)
                    if f.bound.is_none()
                        && f.native == Some(NativeFunction::FunctionPrototypeCall)
                        && Rc::ptr_eq(f.creation_realm(), self.realm())
            )
            && matches!(self.peek_reg(base).view(), crate::ValueView::Function(_))
        {
            if self.try_fast_native_slice_call(
                effective_dst,
                Some(base + 2),
                base,
                base + 3,
                argc - 1,
            ) {
                crate::diagnostics::count!(native_calls);
                self.write_reg(base + 1, Value::undefined());
                return Ok(None);
            }
            let caller_base = self.top_base();
            if let Some(exit) = self.try_fast_direct_leaf_call_ool(
                effective_dst,
                Some(base + 2),
                base,
                base + 3,
                argc - 1,
            )? {
                crate::diagnostics::count!(native_calls);
                store_slot(
                    &mut self.runtime.active_storage.registers[caller_base + (base + 1) as usize],
                    Value::undefined(),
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
                    &mut self.runtime.active_storage.registers[caller_base + (base + 1) as usize],
                    Value::undefined(),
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
        self.call_resolved_general_slow(effective_dst, base, argc)
    }

    #[inline(never)]
    fn call_resolved_general_slow(
        &mut self,
        effective_dst: u16,
        base: u16,
        argc: usize,
    ) -> Result<Option<FrameExit>, RuntimeError> {
        let this_value = self.take_reg(base);
        let callee = self.take_reg(base + 1);
        if argc <= 8 {
            let mut buf = [const { Value::undefined() }; 8];
            for (i, slot) in buf.iter_mut().take(argc).enumerate() {
                *slot = self.take_reg(base + 2 + i as u16);
            }
            self.dispatch_call_slice(effective_dst, callee, this_value, &buf[..argc])
        } else {
            let args = self.take_arg_vec(base + 2, argc);
            self.dispatch_call_slice(effective_dst, callee, this_value, &args)
        }
    }

    #[cold]
    #[inline(never)]
    fn fail_direct_leaf_overflow(
        &mut self,
        caller_base: usize,
        this_reg: Option<u16>,
        arg_start: u16,
        argc: usize,
        func: crate::Function,
        overflow_error: RuntimeError,
    ) -> Result<Option<Option<FrameExit>>, RuntimeError> {
        if let Some(r) = this_reg {
            clear_slot(&mut self.runtime.active_storage.registers[caller_base + r as usize]);
        }
        super::vm_call_fast::clear_caller_arg_tail(
            &mut self.runtime.active_storage.registers,
            caller_base + arg_start as usize,
            argc,
        );
        drop(func);
        self.raise_in_current_frame(overflow_error)?;
        Ok(Some(None))
    }

    #[cold]
    #[inline(never)]
    fn fail_direct_leaf_push_err(
        &mut self,
        caller_base: usize,
        arg_start: u16,
        argc: usize,
        err: RuntimeError,
    ) -> Result<Option<Option<FrameExit>>, RuntimeError> {
        self.load_active_from_top();
        self.runtime.stack_policy.pop_js_frame();
        super::vm_call_fast::clear_caller_arg_tail(
            &mut self.runtime.active_storage.registers,
            caller_base + arg_start as usize,
            argc,
        );
        self.raise_in_current_frame(err)?;
        Ok(Some(None))
    }

    #[inline(never)]
    fn try_fast_direct_leaf_call_ool(
        &mut self,
        dst: u16,
        this_reg: Option<u16>,
        callee_reg: u16,
        arg_start: u16,
        argc: usize,
    ) -> Result<Option<Option<FrameExit>>, RuntimeError> {
        self.try_fast_direct_leaf_call(dst, this_reg, callee_reg, arg_start, argc)
    }

    #[cfg_attr(debug_assertions, inline(never))]
    #[cfg_attr(not(debug_assertions), inline(always))]
    fn try_fast_direct_leaf_call(
        &mut self,
        dst: u16,
        this_reg: Option<u16>,
        callee_reg: u16,
        arg_start: u16,
        argc: usize,
    ) -> Result<Option<Option<FrameExit>>, RuntimeError> {
        let plan = {
            let Some(func) = self.peek_reg(callee_reg).as_function() else {
                return Ok(None);
            };
            let Some(p) = super::vm_call_fast::frame_call_plan_if_admitted(func) else {
                return Ok(None);
            };
            if (p & super::vm_call_fast::PLAN_LAZY_ARGUMENTS) != 0 {
                let Some(tpl) = func.bytecode.as_deref().and_then(|b| b.frame_template()) else {
                    return Ok(None);
                };
                if usize::from(tpl.num_registers) + argc > usize::from(u16::MAX) {
                    return Ok(None);
                }
            }
            p
        };

        let Some(func) = self.take_reg(callee_reg).into_function() else {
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
            return self.fail_direct_leaf_overflow(
                caller_base,
                this_reg,
                arg_start,
                argc,
                func,
                overflow_error,
            );
        }

        let lazy_args = (plan & super::vm_call_fast::PLAN_LAZY_ARGUMENTS) != 0;
        let has_inline_cells = (plan & super::vm_call_fast::PLAN_HAS_INLINE_CELLS) != 0;
        self.flush_active_to_top();
        let forcing = self.runtime.binding_debug.forcing();
        let (num_regs, need_this, lexical_this, param_count, contiguous_param_base, clean_meta) = {
            let bc = func.bytecode.as_deref().expect("checked bytecode");
            let tpl = bc.frame_template().expect("checked frame template");
            let clean_meta = self.install_clean_direct_leaf_active(&func, tpl, plan, forcing);
            (
                usize::from(tpl.num_registers),
                tpl.uses_this() && !func.lexical_this,
                func.lexical_this,
                tpl.param_slots.len(),
                tpl.contiguous_param_base,
                clean_meta,
            )
        };
        let width = if lazy_args { num_regs + argc } else { num_regs };

        let recv = if need_this {
            let raw_this = this_reg.map(|r| self.take_reg(r));
            receiver_for_used_this(&func, raw_this, self.runtime)
        } else {
            if let Some(r) = this_reg {
                clear_slot(&mut self.runtime.active_storage.registers[caller_base + r as usize]);
            }
            Value::undefined()
        };

        let (initial_flags, initial_written, is_clean) = match clean_meta {
            Some((flags, written)) => (flags, written, true),
            None => (
                if lazy_args {
                    super::frame_bank::LAZY_ARGUMENTS
                } else {
                    0
                },
                0,
                false,
            ),
        };
        let callee_base = match self.runtime.active_storage.push_clean_direct_leaf(
            Value::function(func),
            recv,
            None,
            width,
            argc,
            dst,
            initial_flags,
            initial_written,
            lexical_this,
        ) {
            Ok(base) => base,
            Err(err) => return self.fail_direct_leaf_push_err(caller_base, arg_start, argc, err),
        };

        let copy_count = argc.min(param_count);
        let start = caller_base + arg_start as usize;
        if lazy_args && argc > 0 {
            let (callers, callee_tail) = self
                .runtime
                .active_storage
                .registers
                .split_at_mut(callee_base);
            for i in 0..argc {
                let val = super::vm_bindings::clone_local_value(&callers[start + i]);
                store_into_undefined_slot(&mut callee_tail[num_regs + i], val);
            }
        }
        if copy_count > 0 {
            if contiguous_param_base != super::reg_code::NO_REG {
                let param_base = usize::from(contiguous_param_base);
                let (callers, callee_tail) = self
                    .runtime
                    .active_storage
                    .registers
                    .split_at_mut(callee_base);
                for (i, dst_slot) in callee_tail[param_base..param_base + copy_count]
                    .iter_mut()
                    .enumerate()
                {
                    let val = std::mem::replace(&mut callers[start + i], Value::undefined());
                    store_into_undefined_slot(dst_slot, val);
                }
            } else {
                super::vm_call_fast::stage_non_contiguous_direct_leaf_args(
                    &mut self.runtime.active_storage.registers,
                    start,
                    callee_base,
                    copy_count,
                );
            }
        }
        if argc > copy_count {
            super::vm_call_fast::clear_caller_arg_tail(
                &mut self.runtime.active_storage.registers,
                start + copy_count,
                argc - copy_count,
            );
        }
        let inline_ok = !has_inline_cells || self.populate_top_inline_cells();

        self.finish_direct_leaf_push(is_clean && inline_ok, plan);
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
        self.dispatch_call_slice(dst, callee, Value::undefined(), &arguments)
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
            (callee).view(),
            crate::ValueView::Function(function)
                if function.native == Some(NativeFunction::Eval)
                    && Rc::ptr_eq(function.creation_realm(), self.realm())
        );
        if !effective_direct_eval {
            return self.dispatch_call_slice(dst, callee, Value::undefined(), arguments);
        }
        if let Some(result) = try_fast_global_native_call(
            &callee,
            &Value::undefined(),
            arguments,
            &mut self.context(),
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
            let Some(func) = (callee).as_function() else {
                let result = self.with_context(|ctx| {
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
                    (bound.target).view(),
                    crate::ValueView::Function(target)
                        if target.native == Some(NativeFunction::FunctionPrototypeCall)
                            && Rc::ptr_eq(target.creation_realm(), self.realm())
                ) {
                    let mut combined = Vec::with_capacity(bound.arguments.len() + args.len());
                    combined.extend_from_slice(&bound.arguments);
                    combined.extend_from_slice(args);
                    let next_this = combined.first().cloned().unwrap_or(Value::undefined());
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
                            crate::diagnostics::count!(native_calls);
                            let next_this = args.first().cloned().unwrap_or(Value::undefined());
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
                            let next_this = args.first().cloned().unwrap_or(Value::undefined());
                            let arg_array = args.get(1).cloned().unwrap_or(Value::undefined());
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
                            let target = args.first().cloned().unwrap_or(Value::undefined());
                            if crate::function::is_callable_value(&target) {
                                crate::diagnostics::count!(native_calls);
                                let next_this = args.get(1).cloned().unwrap_or(Value::undefined());
                                let arg_list = args.get(2).cloned().unwrap_or(Value::undefined());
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
                            let target = args.first().cloned().unwrap_or(Value::undefined());
                            let new_target = args.get(2).cloned().unwrap_or_else(|| target.clone());
                            if crate::reflect::ensure_reflect_constructor(&target, "target").is_ok()
                                && crate::reflect::ensure_reflect_constructor(
                                    &new_target,
                                    "newTarget",
                                )
                                .is_ok()
                            {
                                crate::diagnostics::count!(native_calls);
                                let arg_list = args.get(1).cloned().unwrap_or(Value::undefined());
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
                let result = self.with_context(|ctx| {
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
                let result = self.with_context(|ctx| {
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
    let function = callee.as_function()?;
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
            let source = match arguments
                .first()
                .cloned()
                .unwrap_or(Value::undefined())
                .into_owned()
            {
                crate::ValueOwned::String(source) => source,
                crate::ValueOwned::Undefined => "undefined".to_owned().into(),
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
            result.map(Value::string)
        }
        NativeFunction::StringFromCharCode => {
            if let [__qjs_v0] = arguments
                && let Some(number) = __qjs_v0.as_number()
            {
                let code_unit = crate::to_uint32_number(number) as u16;
                crate::diagnostics::count!(native_calls);
                return Some(Ok(Value::string(crate::JsString::from_code_unit(
                    code_unit,
                ))));
            }
            let result = fast_string_from_char_code_primitives(arguments)?;
            result.map(Value::string)
        }
        NativeFunction::ParseInt => {
            let source = match arguments
                .first()
                .cloned()
                .unwrap_or(Value::undefined())
                .into_owned()
            {
                crate::ValueOwned::String(source) => source,
                crate::ValueOwned::Undefined => "undefined".to_owned().into(),
                _ => return None,
            };
            let radix = match arguments
                .get(1)
                .cloned()
                .unwrap_or(Value::undefined())
                .into_owned()
            {
                crate::ValueOwned::Undefined => 0,
                crate::ValueOwned::Number(number) => to_int32_number(number),
                _ => return None,
            };
            let prefix = source.units().trim_start_ecmascript().ascii_prefix_cow();
            Ok(Value::number(crate::number::parse_int_string(
                &prefix, radix,
            )))
        }
        NativeFunction::ParseFloat => {
            let source = match arguments
                .first()
                .cloned()
                .unwrap_or(Value::undefined())
                .into_owned()
            {
                crate::ValueOwned::String(source) => source,
                crate::ValueOwned::Undefined => "undefined".to_owned().into(),
                _ => return None,
            };
            let prefix = source.units().trim_start_ecmascript().ascii_prefix_cow();
            Ok(Value::number(crate::number::parse_float_string(&prefix)))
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
            Ok(Value::number(fast_primitive_unary_math(native, arguments)?))
        }
        NativeFunction::MathPow => Ok(Value::number(fast_primitive_math_pow(arguments)?)),
        NativeFunction::MathRandom if arguments.is_empty() => crate::math::native_math_random(),
        NativeFunction::ArrayPrototypeIndexOf => Ok(crate::array::fast_dense_array_index_of(
            this_value, arguments, context,
        )?),
        NativeFunction::Eval => {
            let source = arguments.first().and_then(crate::Value::as_js_string)?;
            if crate::global::eval_source_is_only_comments_and_whitespace(source) {
                crate::diagnostics::count!(native_calls);
                return Some(Ok(Value::undefined()));
            }
            match crate::global::try_eval_regexp_literal_source(source, context) {
                Ok(Some(value)) => Ok(value),
                Ok(None) => return None,
                Err(error) => Err(error),
            }
        }
        NativeFunction::NumberPrototypeToString => {
            let number = this_value.as_number()?;
            let radix = match arguments.first().as_ref().map(|v| v.view()) {
                None | Some(crate::ValueView::Undefined) => 10,
                Some(crate::ValueView::Number(radix)) if radix.fract() == 0.0 => {
                    if !(2.0..=36.0).contains(&radix) {
                        return None;
                    }
                    radix as u32
                }
                _ => return None,
            };
            crate::number::number_to_radix_string(number, radix).map(|s| Value::string(s.into()))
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
            if !matches!(
                arguments.first().as_ref().map(|v| v.view()),
                Some(crate::ValueView::Number(_))
            ) || arguments.iter().skip(1).any(|value| !value.is_undefined())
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
            let text = this_value.as_js_string()?;
            let position = match arguments.first().as_ref().map(|v| v.view()) {
                None | Some(crate::ValueView::Undefined) => 0.0,
                Some(crate::ValueView::Number(number)) if number.is_nan() => 0.0,
                Some(crate::ValueView::Number(number)) => number.trunc(),
                _ => return None,
            };
            let code_unit = if position < 0.0 || position >= usize::MAX as f64 {
                None
            } else {
                text.unit_at(position as usize)
            };
            Ok(Value::string(match code_unit {
                Some(code_unit) => crate::JsString::from_code_unit(code_unit),
                None => crate::JsString::default(),
            }))
        }
        NativeFunction::StringPrototypeCharCodeAt => {
            Ok(fast_primitive_string_char_code_at(this_value, arguments)?)
        }
        NativeFunction::StringPrototypeConcat => {
            let _ = this_value.as_js_string()?;
            if !arguments.iter().all(|value| {
                matches!(
                    value.view(),
                    crate::ValueView::String(_) | crate::ValueView::Number(_)
                )
            }) {
                return None;
            }
            let env = &mut *context;
            crate::string::native_string_prototype_concat(this_value.clone(), arguments, env)
        }
        NativeFunction::RegExpPrototypeTest => {
            let obj = this_value.as_object()?;
            if !matches!(
                arguments.first().as_ref().map(|v| v.view()),
                Some(crate::ValueView::String(_))
            ) || !matches!(
                obj.own_data_property_read("lastIndex"),
                crate::value::OwnDataPropertyRead::Data(v) if v.is_number()
            ) {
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
    let number = match arguments.first().as_ref().map(|v| v.view()) {
        Some(crate::ValueView::Number(number)) => number,
        None | Some(crate::ValueView::Undefined) => f64::NAN,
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
    let primitive_number = |value: Option<&Value>| match value.as_ref().map(|v| v.view()) {
        Some(crate::ValueView::Number(number)) => Some(number),
        None | Some(crate::ValueView::Undefined) => Some(f64::NAN),
        _ => None,
    };
    let base = primitive_number(arguments.first())?;
    let exponent = primitive_number(arguments.get(1))?;
    Some(crate::operations::number_exponentiate(base, exponent))
}

fn fast_primitive_string_char_code_at(this_value: &Value, arguments: &[Value]) -> Option<Value> {
    let value = this_value.as_js_string()?;
    let number = match arguments.first().as_ref().map(|v| v.view()) {
        Some(crate::ValueView::Number(number)) => number,
        None | Some(crate::ValueView::Undefined) => 0.0,
        _ => return None,
    };
    let position = if number.is_nan() { 0.0 } else { number.trunc() };
    let code_unit = if position < 0.0 || !position.is_finite() {
        None
    } else {
        value.unit_at(position as usize)
    };
    Some(Value::number(code_unit.map_or(f64::NAN, f64::from)))
}

fn fast_string_sequence_native(
    native: NativeFunction,
    this_value: &Value,
    arguments: &[Value],
    context: &mut crate::context::Context<'_>,
) -> Option<Result<Value, RuntimeError>> {
    if !this_value.is_string() {
        return None;
    }
    if !arguments.iter().all(|value| {
        matches!(
            value.view(),
            crate::ValueView::Number(_) | crate::ValueView::Undefined
        )
    }) {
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
        let code_unit = match value.view() {
            crate::ValueView::Number(number) if number.is_finite() && number != 0.0 => {
                number.trunc().rem_euclid(65_536.0) as u16
            }
            crate::ValueView::Number(_) => 0,
            _ => unreachable!("fast path only accepts numeric arguments"),
        };
        result.push_unit(code_unit);
    }
    result.finish()
}

pub(super) fn fast_string_from_char_code_primitives(
    arguments: &[Value],
) -> Option<Result<crate::JsString, RuntimeError>> {
    if arguments.iter().all(|value| value.is_number()) {
        return Some(Ok(fast_string_from_char_code_numbers(arguments)));
    }

    let mut result = crate::value::JsStringBuilder::with_capacity(arguments.len());
    for value in arguments {
        let number = match value.view() {
            crate::ValueView::Number(number) => number,
            crate::ValueView::String(source) => {
                match crate::conversion::js_string_to_number(source) {
                    Ok(number) => number,
                    Err(error) => return Some(Err(error)),
                }
            }
            crate::ValueView::Boolean(true) => 1.0,
            crate::ValueView::Boolean(false) | crate::ValueView::Null => 0.0,
            crate::ValueView::Undefined => f64::NAN,
            crate::ValueView::BigInt(_) => {
                return Some(Err(RuntimeError {
                    thrown: None,
                    message: "TypeError: cannot convert BigInt to number".to_owned(),
                }));
            }
            crate::ValueView::Object(_)
            | crate::ValueView::Function(_)
            | crate::ValueView::Array(_)
            | crate::ValueView::Map(_)
            | crate::ValueView::Set(_)
            | crate::ValueView::Proxy(_) => return None,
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
            assert_eq!(vm.run().unwrap(), crate::Value::number(2.0));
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
            Ok(crate::Value::string("500500:500500|501500".into()))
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
            Ok(crate::Value::string("true:true:9".into()))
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
            Ok(crate::Value::string("true:42".into()))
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
            Ok(crate::Value::boolean(true))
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
        assert_eq!(val, crate::Value::number(500_500.0));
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
