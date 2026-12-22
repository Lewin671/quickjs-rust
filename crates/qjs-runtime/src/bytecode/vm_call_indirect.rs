//! Clean-frame pushes for calls that reach a JS function indirectly.
//!
//! `vm_call.rs` moves the arguments of `f(a, b)` from adjacent caller registers
//! into the callee's window. A bound function and the forwarding natives find
//! their arguments elsewhere, but the callee needs exactly the frame a direct
//! call gives it. This module owns the one push they share,
//! [`Vm::push_indirect_frame`]: the plan (`vm_call_fast.rs`) decides admission
//! from what the callee needs, and the caller of the push says where each
//! argument is, so no argument list is allocated.
//!
//! Resolution comes first and changes nothing: a call these helpers decline is
//! still intact in its registers for the general path. Once the callee's window
//! exists, arguments are only cloned or moved; no user code runs before the
//! frame is complete.

use crate::{Function, RuntimeError, Value};

use super::frame_bank::{
    LAZY_ARGUMENTS, PREFIX, receiver_for_used_this, store_into_undefined_slot,
};
use super::frame_stack::FrameExit;
use super::vm::Vm;
use super::vm_bindings::clone_local_value;
use super::vm_call_fast::{
    PLAN_HAS_INLINE_CELLS, PLAN_LAZY_ARGUMENTS, frame_call_plan_if_admitted_for_argc,
};

/// Longest chain of bound functions resolved here. The general path unwraps
/// longer ones and polls for interrupts while it does.
const MAX_BOUND_HOPS: usize = 32;

/// The registers of a callee whose arguments are being staged.
pub(super) struct ArgumentWindow<'a> {
    registers: &'a mut [Value],
    parameters: &'a [u16],
    /// Start of the raw argument tail, for a callee that stages one.
    raw_base: Option<usize>,
}

impl ArgumentWindow<'_> {
    /// How many of `argc` arguments the callee keeps.
    pub(super) fn kept(&self, argc: usize) -> usize {
        if self.raw_base.is_some() {
            argc
        } else {
            argc.min(self.parameters.len())
        }
    }

    #[inline]
    pub(super) fn put(&mut self, index: usize, value: Value) {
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
    pub(super) fn copy(&mut self, first: usize, values: &[Value]) {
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
    pub(super) fn push_indirect_frame(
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
    pub(super) fn settle_indirect_push(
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
    pub(super) fn try_call_bound(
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
            super::vm_call_fast::clear_caller_arg_tail(
                &mut self.runtime.active_storage.registers,
                start,
                argc,
            );
        }
        self.settle_indirect_push(pushed).map(Some)
    }
}
