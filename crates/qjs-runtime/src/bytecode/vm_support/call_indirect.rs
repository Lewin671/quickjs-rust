//! Clean-frame pushes for calls that reach a JS function indirectly.
//!
//! `vm_call.rs` moves the arguments of `f(a, b)` from adjacent caller registers
//! into the callee's window. A bound function, `Function.prototype.apply`, the
//! forwarding natives and accessors (`vm/accessor_ops.rs`) find their arguments
//! elsewhere, but the callee needs exactly the frame a direct call gives it.
//! This module owns the one push they share, [`Vm::push_indirect_frame`]: the
//! plan (`vm_call_fast.rs`) decides admission from what the callee needs, and
//! the caller of the push says where each argument is, so no argument list is
//! allocated.
//!
//! Resolution comes first and changes nothing: a call these helpers decline is
//! still intact in its registers for the general path. Once the callee's window
//! exists, arguments are only cloned or moved; no user code runs before the
//! frame is complete.

use std::rc::Rc;

use crate::{Function, NativeFunction, RuntimeError, Value};

use crate::bytecode::frame_bank::{
    LAZY_ARGUMENTS, PREFIX, clear_slot, receiver_for_used_this, store_into_undefined_slot,
};
use crate::bytecode::frame_stack::FrameExit;
use crate::bytecode::vm::Vm;
use crate::bytecode::vm_bindings::clone_local_value;
use crate::bytecode::vm_call_fast::{
    PLAN_HAS_INLINE_CELLS, PLAN_LAZY_ARGUMENTS, frame_call_plan_if_admitted_for_argc,
};

/// Longest chain of bound functions resolved here. The general path unwraps
/// longer ones and polls for interrupts while it does.
const MAX_BOUND_HOPS: usize = 32;

/// The registers of a callee whose arguments are being staged.
pub(in crate::bytecode) struct ArgumentWindow<'a> {
    registers: &'a mut [Value],
    parameters: &'a [u16],
    /// Start of the raw argument tail, for a callee that stages one.
    raw_base: Option<usize>,
}

impl ArgumentWindow<'_> {
    /// How many of `argc` arguments the callee keeps.
    pub(in crate::bytecode) fn kept(&self, argc: usize) -> usize {
        if self.raw_base.is_some() {
            argc
        } else {
            argc.min(self.parameters.len())
        }
    }

    #[inline]
    pub(in crate::bytecode) fn put(&mut self, index: usize, value: Value) {
        if let Some(raw_base) = self.raw_base {
            store_into_undefined_slot(
                &mut self.registers[raw_base + index],
                clone_local_value(&value),
            );
        }
        if let Some(&slot) = self.parameters.get(index) {
            store_into_undefined_slot(&mut self.registers[usize::from(slot)], value);
        }
    }

    /// Stages copies of `values` as the arguments from `first` on.
    #[inline]
    pub(in crate::bytecode) fn copy(&mut self, first: usize, values: &[Value]) {
        let kept = self.kept(first + values.len()).saturating_sub(first);
        for (offset, value) in values.iter().take(kept).enumerate() {
            self.put(first + offset, clone_local_value(value));
        }
    }
}

impl Vm<'_, '_> {
    /// Pushes the frame of the admitted JS function `callee`, whose `argc`
    /// arguments `stage` writes; it also gets the registers below the new
    /// frame, the caller's among them. An error is raised before the frame
    /// exists and leaves the caller on top.
    ///
    /// `plan` is `callee`'s plan for `argc` arguments
    /// ([`frame_call_plan_if_admitted_for_argc`]).
    #[inline]
    pub(in crate::bytecode) fn push_indirect_frame(
        &mut self,
        dst: u16,
        callee: Function,
        this_value: Value,
        plan: u16,
        argc: usize,
        stage: impl FnOnce(&mut [Value], &mut ArgumentWindow<'_>),
    ) -> Result<(), RuntimeError> {
        crate::diagnostics::count!(ordinary_call_attempts);
        self.runtime
            .stack_policy
            .try_push_js_frame(callee.creation_realm())?;
        crate::diagnostics::count!(direct_leaf_frames);
        self.flush_active_to_top();
        let forcing = self.runtime.binding_debug.forcing();
        let raw_arguments = (plan & PLAN_LAZY_ARGUMENTS) != 0;
        let lexical_this = callee.lexical_this;
        let (registers, uses_this, clean) = {
            let bytecode = callee.bytecode.as_deref().expect("checked bytecode");
            let template = bytecode.frame_template().expect("checked frame template");
            (
                usize::from(template.num_registers),
                template.uses_this() && !lexical_this,
                self.install_clean_direct_leaf_active(&callee, template, plan, forcing),
            )
        };
        let receiver = if uses_this {
            receiver_for_used_this(&callee, Some(this_value), self.runtime)
        } else {
            drop(this_value);
            Value::undefined()
        };
        let (flags, written) = clean.unwrap_or((if raw_arguments { LAZY_ARGUMENTS } else { 0 }, 0));
        let base = match self.runtime.active_storage.push_clean_direct_leaf(
            Value::function(callee),
            receiver,
            None,
            if raw_arguments {
                registers + argc
            } else {
                registers
            },
            argc,
            dst,
            flags,
            written,
            lexical_this,
        ) {
            Ok(base) => base,
            Err(error) => {
                self.load_active_from_top();
                self.runtime.stack_policy.pop_js_frame();
                return Err(error);
            }
        };
        {
            let (callers, frame) = self
                .runtime
                .active_storage
                .registers
                .split_at_mut(base - PREFIX);
            let (prefix, window) = frame.split_at_mut(PREFIX);
            let parameters = &prefix[0]
                .as_function()
                .and_then(|callee| callee.bytecode.as_deref())
                .and_then(|bytecode| bytecode.frame_template())
                .expect("pushed template callee")
                .param_slots;
            stage(
                callers,
                &mut ArgumentWindow {
                    registers: window,
                    parameters,
                    raw_base: raw_arguments.then_some(registers),
                },
            );
        }
        let cells_ok = (plan & PLAN_HAS_INLINE_CELLS) == 0 || self.populate_top_inline_cells();
        self.finish_direct_leaf_push(clean.is_some() && cells_ok, plan);
        crate::diagnostics::count!(same_vm_frame_entries);
        Ok(())
    }

    /// Settles a push whose operands are gone from the caller's registers.
    #[inline]
    pub(in crate::bytecode) fn settle_indirect_push(
        &mut self,
        pushed: Result<(), RuntimeError>,
    ) -> Result<Option<FrameExit>, RuntimeError> {
        match pushed {
            Ok(()) => Ok(Some(FrameExit::PushedFrame)),
            Err(error) => {
                self.raise_in_current_frame(error)?;
                Ok(None)
            }
        }
    }

    /// Calls the bound function in `callee_reg` when its chain ends in an
    /// admitted JS function, placing the bound arguments in front of the
    /// caller's. `None` leaves every register as it was.
    #[inline(always)]
    pub(in crate::bytecode) fn try_call_bound(
        &mut self,
        dst: u16,
        this_reg: Option<u16>,
        callee_reg: u16,
        arg_start: u16,
        argc: usize,
    ) -> Result<Option<Option<FrameExit>>, RuntimeError> {
        let is_bound = self
            .peek_reg(callee_reg)
            .as_function()
            .is_some_and(|function| function.bound.is_some());
        if !is_bound {
            return Ok(None);
        }
        self.call_bound(dst, this_reg, callee_reg, arg_start, argc)
    }

    #[inline(never)]
    fn call_bound(
        &mut self,
        dst: u16,
        this_reg: Option<u16>,
        callee_reg: u16,
        arg_start: u16,
        argc: usize,
    ) -> Result<Option<Option<FrameExit>>, RuntimeError> {
        let (target, plan, bound_this, total) = {
            let Some(mut function) = self.peek_reg(callee_reg).as_function() else {
                return Ok(None);
            };
            let mut bound_this = None;
            let mut total = argc;
            let mut hops = 0;
            while let Some(bound) = &function.bound {
                hops += 1;
                let Some(target) = bound.target.as_function() else {
                    return Ok(None);
                };
                if hops > MAX_BOUND_HOPS {
                    return Ok(None);
                }
                total += bound.arguments.len();
                bound_this = Some(&bound.this_value);
                function = target;
            }
            let Some(bound_this) = bound_this else {
                return Ok(None);
            };
            let Some(plan) = frame_call_plan_if_admitted_for_argc(function, total) else {
                return Ok(None);
            };
            (function.clone(), plan, bound_this.clone(), total)
        };
        let base = self.top_base();
        let start = base + usize::from(arg_start);
        let bound = self.take_reg(callee_reg);
        if let Some(reg) = this_reg {
            drop(self.take_reg(reg));
        }
        let pushed =
            self.push_indirect_frame(dst, target, bound_this, plan, total, |callers, window| {
                let mut end = total - argc;
                let mut function = bound.as_function();
                while let Some(bound) = function.and_then(|function| function.bound.as_ref()) {
                    end -= bound.arguments.len();
                    window.copy(end, &bound.arguments);
                    function = bound.target.as_function();
                }
                for (offset, slot) in callers[start..start + argc].iter_mut().enumerate() {
                    let value = std::mem::replace(slot, Value::undefined());
                    window.put(total - argc + offset, value);
                }
            });
        if pushed.is_err() {
            crate::bytecode::vm_call_fast::clear_caller_arg_tail(
                &mut self.runtime.active_storage.registers,
                start,
                argc,
            );
        }
        self.settle_indirect_push(pushed).map(Some)
    }

    /// `target.apply(this, list)` with `target` in `base`, `apply` behind it
    /// and `argc` arguments after that, when `target` is an admitted JS
    /// function and reading `list` cannot run user code: a dense array without
    /// holes or indexed descriptors, `null`, `undefined`, or no argument.
    /// `None` leaves every register as it was.
    #[inline(never)]
    pub(in crate::bytecode) fn try_apply_dense_array(
        &mut self,
        dst: u16,
        base: u16,
        argc: usize,
    ) -> Result<Option<Option<FrameExit>>, RuntimeError> {
        let is_apply = self
            .peek_reg(base + 1)
            .as_function()
            .is_some_and(|function| {
                function.native == Some(NativeFunction::FunctionPrototypeApply)
                    && function.bound.is_none()
                    && Rc::ptr_eq(function.creation_realm(), self.realm())
            });
        if !is_apply {
            return Ok(None);
        }
        let Some(target) = self.peek_reg(base).as_function() else {
            return Ok(None);
        };
        let count = if argc < 2 || self.peek_reg(base + 3).is_nullish() {
            0
        } else if let Some(count) = self
            .peek_reg(base + 3)
            .as_array()
            .and_then(|array| array.with_plain_dense_elements(<[Value]>::len))
        {
            count
        } else {
            return Ok(None);
        };
        let Some(plan) = frame_call_plan_if_admitted_for_argc(target, count) else {
            return Ok(None);
        };
        crate::diagnostics::count!(native_calls);
        let Some(target) = self.take_reg(base).into_function() else {
            unreachable!("checked JS function");
        };
        clear_slot(&mut self.regs_mut()[usize::from(base + 1)]);
        let this_value = if argc > 0 {
            self.take_reg(base + 2)
        } else {
            Value::undefined()
        };
        let list = if argc > 1 {
            self.take_reg(base + 3)
        } else {
            Value::undefined()
        };
        for unused in 2..argc {
            drop(self.take_reg(base + 2 + unused as u16));
        }
        let pushed = self.push_indirect_frame(dst, target, this_value, plan, count, |_, window| {
            if let Some(array) = list.as_array() {
                let read = array.with_plain_dense_elements(|values| window.copy(0, values));
                debug_assert!(read.is_some(), "staging runs no user code");
            }
        });
        self.settle_indirect_push(pushed).map(Some)
    }

    /// `target.apply(this_value, arguments)` from a frame whose `arguments`
    /// object does not exist yet: the callee's arguments are read from the
    /// caller's parameters (where a sloppy function maps them) and raw
    /// argument tail. The caller of this has checked that nothing shadows or
    /// replaced `arguments`, and `plan` is `target`'s plan for them.
    pub(in crate::bytecode) fn apply_raw_arguments(
        &mut self,
        dst: u16,
        target: Function,
        this_value: Value,
        plan: u16,
        argc: usize,
    ) -> Result<Option<FrameExit>, RuntimeError> {
        let caller = self.clone_current_bytecode();
        let base = self.top_base();
        let raw_base = base + usize::from(caller.reg_code.num_registers);
        let mapped = !self.is_strict();
        let pushed =
            self.push_indirect_frame(dst, target, this_value, plan, argc, |callers, window| {
                for index in 0..window.kept(argc) {
                    let slot = match caller.mapped_argument_slot(index) {
                        Some(slot) if mapped => base + slot,
                        _ => raw_base + index,
                    };
                    window.put(index, clone_local_value(&callers[slot]));
                }
            });
        self.settle_indirect_push(pushed)
    }
}
