//! Cold non-materializing fast path for `fn.apply(thisArg, arguments)` on
//! `LAZY_ARGUMENTS` frames, routed through `RegOp::CallResolvedSpread` with
//! [`FLAG_CALL_RESOLVED_LAZY_ARGS`] so the hot `CallResolved` dispatch path
//! remains completely untouched.

use std::rc::Rc;

use crate::{NativeFunction, RuntimeError, Value};

use super::frame_stack::FrameExit;
use super::reg_code::{NO_REG, RegInst};
use super::vm::Vm;

impl Vm<'_, '_> {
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
        let can_forward_lazy = (self.top_header().flags & super::frame_bank::LAZY_ARGUMENTS) != 0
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
            if lazy_argc <= 8 {
                let mut buf = [const { Value::undefined() }; 8];
                {
                    let bc = self.current_bytecode();
                    let regs = self.regs();
                    for (i, slot) in buf.iter_mut().take(lazy_argc).enumerate() {
                        *slot = if sloppy && let Some(pslot) = bc.mapped_argument_slot(i) {
                            super::vm_bindings::clone_local_value(&regs[pslot])
                        } else {
                            super::vm_bindings::clone_local_value(&regs[num_regs + i])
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
                        super::vm_bindings::clone_local_value(&regs[pslot])
                    } else {
                        super::vm_bindings::clone_local_value(&regs[num_regs + i])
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
