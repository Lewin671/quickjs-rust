//! Readers of the raw arguments behind a `LAZY_ARGUMENTS` frame's registers:
//! collecting a rest parameter, and a non-materializing fast path for
//! `fn.apply(thisArg, arguments)`, routed through `RegOp::CallResolvedSpread` with
//! [`FLAG_CALL_RESOLVED_LAZY_ARGS`] so the hot `CallResolved` dispatch path
//! remains completely untouched.

use std::rc::Rc;

use crate::{NativeFunction, RuntimeError, Value};

use crate::bytecode::frame_stack::FrameExit;
use crate::bytecode::reg_code::{NO_REG, RegInst};
use crate::bytecode::vm::Vm;

impl Vm<'_, '_> {
    /// The array for the rest parameter: built from the raw arguments behind
    /// the registers of a frame that a direct call pushed, which end here, or
    /// already in the parameter's slot when general frame setup made it.
    ///
    /// Runs before any other operation of the body, so nothing has read or
    /// grown the frame since its arguments were staged.
    #[cold]
    #[inline(never)]
    pub(in crate::bytecode) fn load_rest_arguments(&mut self) -> Result<Value, RuntimeError> {
        let header = self.top_header();
        let (base, width) = (header.base as usize, usize::from(header.width));
        let raw = (header.flags & crate::bytecode::frame_bank::LAZY_ARGUMENTS) != 0;
        let bc = self.current_bytecode();
        let registers = usize::from(bc.reg_code.num_registers);
        let positional = bc.parameter_slots().len();
        let slot = bc.binding_plan.parameters.rest_slot;
        if !raw {
            return self.load_local_or_undefined(slot.expect("rest parameter slot"));
        }
        let top = self.top_index();
        let storage = &mut self.runtime.active_storage;
        let mut arguments = storage.registers[base + registers..base + width].iter_mut();
        for unused in arguments.by_ref().take(positional) {
            crate::bytecode::frame_bank::clear_slot(unused);
        }
        let elements = arguments
            .map(|value| std::mem::replace(value, Value::undefined()))
            .collect();
        storage.frames[top].width = registers as u16;
        storage.frames[top].flags &= !crate::bytecode::frame_bank::LAZY_ARGUMENTS;
        Ok(Value::array(crate::ArrayRef::new(self.realm(), elements)))
    }

    /// Non-materializing fast path for `fn.apply(thisArg, arguments)` on
    /// `LAZY_ARGUMENTS` frames (`RegOp::CallResolvedSpread` with
    /// `FLAG_CALL_RESOLVED_LAZY_ARGS`). Reads inline argument slots directly
    /// (respecting sloppy mapped parameter slots) without allocating an
    /// `Arguments` object or demoting `CLEAN_SIMPLE`. Falls back to loading
    /// `arguments` normally when `apply` is overridden, `arguments` was already
    /// materialized/reassigned, or a dynamic scope could shadow `arguments`.
    #[cold]
    #[inline(never)]
    pub(in crate::bytecode) fn call_resolved_lazy_arguments(
        &mut self,
        inst: RegInst,
    ) -> Result<Option<FrameExit>, RuntimeError> {
        let base = inst.b;
        let arg_slot = usize::from(inst.c);
        let discard = (inst.flags & 0x40) != 0;
        let can_forward_lazy =
            (self.top_header().flags & crate::bytecode::frame_bank::LAZY_ARGUMENTS) != 0
                && !self.active.has_binding_scope()
                && !self.direct_eval_with_stack()
                && self.current_bytecode().binding_plan.arguments_slot == Some(arg_slot)
                && matches!(
                    self.peek_reg(base + 1).view(),
                    crate::ValueView::Function(apply_fn)
                        if apply_fn.bound.is_none()
                            && apply_fn.native == Some(NativeFunction::FunctionPrototypeApply)
                            && Rc::ptr_eq(apply_fn.creation_realm(), self.realm())
                )
                && crate::function::is_callable_value(self.peek_reg(base));

        if can_forward_lazy {
            crate::diagnostics::count!(native_calls);
            let effective_dst = if discard { NO_REG } else { inst.a };
            let target_callee = self.take_reg(base);
            let _apply = self.take_reg(base + 1);
            let target_this = self.take_reg(base + 2);
            let (num_regs, lazy_argc, sloppy) = {
                let bc = self.current_bytecode();
                let num_regs = usize::from(bc.reg_code.num_registers);
                let argc = usize::from(self.top_header().width).saturating_sub(num_regs);
                (num_regs, argc, !self.is_strict())
            };
            if let Some(target) = target_callee.as_function()
                && let Some(plan) =
                    crate::bytecode::vm_call_fast::frame_call_plan_if_admitted_for_argc(
                        target, lazy_argc,
                    )
            {
                let target = target.clone();
                return self.apply_raw_arguments(
                    effective_dst,
                    target,
                    target_this,
                    plan,
                    lazy_argc,
                );
            }
            if lazy_argc <= 8 {
                let mut buf = [const { Value::undefined() }; 8];
                {
                    let bc = self.current_bytecode();
                    let regs = self.regs();
                    for (i, slot) in buf.iter_mut().take(lazy_argc).enumerate() {
                        *slot = if sloppy && let Some(pslot) = bc.mapped_argument_slot(i) {
                            crate::bytecode::vm_bindings::clone_local_value(&regs[pslot])
                        } else {
                            crate::bytecode::vm_bindings::clone_local_value(&regs[num_regs + i])
                        };
                    }
                }
                return self.dispatch_call_slice(
                    effective_dst,
                    target_callee,
                    target_this,
                    &buf[..lazy_argc],
                );
            }
            let mut forwarded = Vec::with_capacity(lazy_argc);
            {
                let bc = self.current_bytecode();
                let regs = self.regs();
                for i in 0..lazy_argc {
                    let value = if sloppy && let Some(pslot) = bc.mapped_argument_slot(i) {
                        crate::bytecode::vm_bindings::clone_local_value(&regs[pslot])
                    } else {
                        crate::bytecode::vm_bindings::clone_local_value(&regs[num_regs + i])
                    };
                    forwarded.push(value);
                }
            }
            return self.dispatch_call_slice(effective_dst, target_callee, target_this, &forwarded);
        }

        let Some(arg1) = self.load_local_arg_for_call(arg_slot)? else {
            return Ok(None);
        };
        self.write_reg(base + 3, arg1);
        self.call_resolved_with_discard(inst.a, base, 2, discard)
    }
}
