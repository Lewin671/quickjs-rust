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
//! its own pooled `FrameStorage`). Calls whose arguments are not adjacent caller
//! registers (bound functions, `apply` of a dense array or of `arguments`) push
//! the same clean frame from `vm_call_indirect.rs`; an argument list is built
//! only for spread calls, `Reflect.apply`/`construct`, observable argument
//! lists, direct `eval`, and callees without a frame plan.

#[cfg(test)]
use std::cell::Cell;
use std::rc::Rc;

use crate::{NativeFunction, RuntimeError, Value};

use crate::bytecode::frame_bank::{
    clear_slot, drop_value_fast, receiver_for_used_this, store_into_undefined_slot,
    store_number_slot_pinned, store_slot,
};
use crate::bytecode::frame_stack::FrameExit;
use crate::bytecode::vm::Vm;

pub(in crate::bytecode) use crate::bytecode::vm_call_fast::try_guarded_math_binary_in_regs;

mod dispatch;
mod eval_construct;
mod fast_natives;

pub(in crate::bytecode) use fast_natives::{
    fast_string_from_char_code_primitives, math_unary, try_fast_global_native_call,
};
#[cfg(test)]
thread_local! {
    static GUARDED_MATH_UNARY_HITS: Cell<usize> = const { Cell::new(0) };
}

#[cfg(test)]
pub(in crate::bytecode) fn reset_guarded_math_unary_hits() {
    GUARDED_MATH_UNARY_HITS.with(|hits| hits.set(0));
}

#[cfg(test)]
pub(in crate::bytecode) fn guarded_math_unary_hits() -> usize {
    GUARDED_MATH_UNARY_HITS.with(Cell::get)
}

#[cfg(test)]
pub(in crate::bytecode) fn record_guarded_math_unary_hit() {
    GUARDED_MATH_UNARY_HITS.with(|hits| hits.set(hits.get() + 1));
}

#[inline(always)]
pub(in crate::bytecode) fn try_guarded_math_unary_in_regs(
    regs: &mut [Value],
    dst: u16,
    base: u16,
    discard: bool,
    num_off: crate::value::DoubleOffset,
) -> bool {
    let b = usize::from(base);
    let Some([recv_slot, callee_slot, arg_slot]) = regs.get_mut(b..b + 3) else {
        return false;
    };
    if let Some(function) = callee_slot.as_function()
        && let Some(native) = function.native_kind()
        && let Some(argument) = arg_slot.as_number_pinned(num_off)
        && let Some(result) = math_unary(native, argument)
    {
        let old_arg = std::mem::replace(arg_slot, Value::undefined());
        debug_assert!(!old_arg.is_heap_value());
        std::mem::forget(old_arg);
        clear_slot(callee_slot);
        if discard {
            clear_slot(recv_slot);
        } else if dst == base {
            store_number_slot_pinned(recv_slot, result, num_off);
        } else {
            clear_slot(recv_slot);
            store_number_slot_pinned(&mut regs[usize::from(dst)], result, num_off);
        }
        #[cfg(test)]
        GUARDED_MATH_UNARY_HITS.with(|hits| hits.set(hits.get() + 1));
        return true;
    }
    false
}

impl Vm<'_, '_> {
    pub(in crate::bytecode) fn require_callable(&self, reg: u16) -> Result<(), RuntimeError> {
        let callee = self.peek_reg(reg);
        if crate::function::is_callable_value(callee) {
            return Ok(());
        }
        Err(RuntimeError::msg("value is not callable"))
    }

    #[inline(always)]
    pub(in crate::bytecode) fn write_call_dst(&mut self, dst: u16, value: Value) {
        if dst != crate::bytecode::reg_code::NO_REG {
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
    pub(in crate::bytecode) fn call_with_discard(
        &mut self,
        dst: u16,
        base: u16,
        argc: usize,
        discard: bool,
    ) -> Result<Option<FrameExit>, RuntimeError> {
        let effective_dst = if discard {
            crate::bytecode::reg_code::NO_REG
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
        if let Some(exit) = self.try_call_bound(effective_dst, None, base, base + 1, argc)? {
            return Ok(exit);
        }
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

    #[inline(never)]
    pub(in crate::bytecode) fn call_resolved_with_discard(
        &mut self,
        dst: u16,
        base: u16,
        argc: usize,
        discard: bool,
    ) -> Result<Option<FrameExit>, RuntimeError> {
        let effective_dst = if discard {
            crate::bytecode::reg_code::NO_REG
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
            && let Some(target) = self.peek_reg(base).as_function()
        {
            let is_native = target.native_entry.is_some();
            if is_native
                && self.try_fast_native_slice_call(
                    effective_dst,
                    Some(base + 2),
                    base,
                    base + 3,
                    argc - 1,
                )
            {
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
            if let Some(exit) =
                self.try_call_bound(effective_dst, Some(base + 2), base, base + 3, argc - 1)?
            {
                crate::diagnostics::count!(native_calls);
                store_slot(
                    &mut self.runtime.active_storage.registers[caller_base + (base + 1) as usize],
                    Value::undefined(),
                );
                return Ok(exit);
            }
        }
        if let Some(exit) =
            self.try_call_bound(effective_dst, Some(base), base + 1, base + 2, argc)?
        {
            return Ok(exit);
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
        if let Some(exit) = self.try_apply_dense_array(effective_dst, base, argc)? {
            return Ok(exit);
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
        crate::bytecode::vm_call_fast::clear_caller_arg_tail(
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
        crate::bytecode::vm_call_fast::clear_caller_arg_tail(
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
            let Some(p) =
                crate::bytecode::vm_call_fast::frame_call_plan_if_admitted_for_argc(func, argc)
            else {
                return Ok(None);
            };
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

        let lazy_args = (plan & crate::bytecode::vm_call_fast::PLAN_LAZY_ARGUMENTS) != 0;
        let has_inline_cells = (plan & crate::bytecode::vm_call_fast::PLAN_HAS_INLINE_CELLS) != 0;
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
                    crate::bytecode::frame_bank::LAZY_ARGUMENTS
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
                let val = crate::bytecode::vm_bindings::clone_local_value(&callers[start + i]);
                store_into_undefined_slot(&mut callee_tail[num_regs + i], val);
            }
        }
        if copy_count > 0 {
            if contiguous_param_base != crate::bytecode::reg_code::NO_REG {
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
                crate::bytecode::vm_call_fast::stage_non_contiguous_direct_leaf_args(
                    &mut self.runtime.active_storage.registers,
                    start,
                    callee_base,
                    copy_count,
                );
            }
        }
        if argc > copy_count {
            crate::bytecode::vm_call_fast::clear_caller_arg_tail(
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

    pub(in crate::bytecode) fn call_resolved_guarded_math(
        &mut self,
        inst: crate::bytecode::reg_code::RegInst,
    ) -> Result<Option<FrameExit>, RuntimeError> {
        if (inst.imm & crate::bytecode::reg_code::FUSED_GLOBAL_MATH_BIT) != 0 {
            return crate::bytecode::vm::inline_math::cold_fused_global_math(self, inst);
        }
        let discard = (inst.flags & 0x40) != 0;
        let num_off = crate::value::DoubleOffset::pinned();
        if inst.imm == 1 {
            if try_guarded_math_unary_in_regs(self.regs_mut(), inst.a, inst.b, discard, num_off) {
                return Ok(None);
            }
            return self.call_resolved_with_discard(inst.a, inst.b, 1, discard);
        }
        if try_guarded_math_binary_in_regs(self.regs_mut(), &inst, num_off) {
            return Ok(None);
        }
        self.call_resolved_with_discard(inst.a, inst.b, 2, discard)
    }

    pub(in crate::bytecode) fn call_spread(
        &mut self,
        dst: u16,
        callee_reg: u16,
        args_reg: u16,
    ) -> Result<Option<FrameExit>, RuntimeError> {
        let arguments = self.pop_argument_array(args_reg, "function call spread")?;
        let callee = self.take_reg(callee_reg);
        self.dispatch_call_slice(dst, callee, Value::undefined(), &arguments)
    }

    pub(in crate::bytecode) fn call_resolved_spread(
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

    pub(in crate::bytecode) fn take_arg_vec(&mut self, start_reg: u16, argc: usize) -> Vec<Value> {
        let mut args = Vec::with_capacity(argc);
        for i in 0..argc {
            args.push(self.take_reg(start_reg + i as u16));
        }
        args
    }

    /// Iteratively unwraps bound and same-realm forwarding functions (`call`,
    /// `apply`, `Reflect.apply`, `Reflect.construct`), pushing synchronous
    /// bytecode callees onto `self.pending_frame_entry`.
    #[cold]
    #[inline(never)]
    pub(in crate::bytecode) fn raise_forwarding_overflow(&mut self) -> Result<(), RuntimeError> {
        let err = self
            .runtime
            .stack_policy()
            .stack_overflow_error_in_realm(self.realm());
        self.raise_in_current_frame(err)
    }
}

#[cfg(test)]
#[path = "../call_tests.rs"]
mod tests;
