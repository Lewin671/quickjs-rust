//! Explicit heap activation stack for synchronous JS->JS calls and constructs.
//!
//! A single [`Vm`] keeps suspended caller activations in `self.callers`, runs
//! the active frame in `self.current`, and resumes or unwinds callers without
//! consuming Rust call stack proportional to JS call depth.

use crate::function::BindingCell;
use crate::{ObjectRef, RuntimeError, Value};

use super::vm::Vm;
use super::vm_result::Completion;

/// How one activation step ended.
///
/// A handler cannot install a callee frame while a `FrameProgramView` derived
/// from `self.current` is alive inside the dispatch loop. Instead, it records
/// `(callee_frame, continuation)` in `self.pending_frame_entry` and returns
/// `FrameExit::EnterFrame` so the view drops before `self.current` is swapped.
pub(super) enum FrameExit {
    Completed(Completion),
    /// Binding promotion changed the instruction-stream authority inputs.
    RefreshBindings,
    /// Active frame switched between fast (`SLOW = false`) and slow (`SLOW = true`) dispatch.
    SwitchMode,
    /// The current frame asked to enter the frame recorded in `pending_frame_entry`.
    EnterFrame,
    /// The callee frame was already pushed onto `self.callers` and installed in `self.current`.
    PushedFrame,
}

/// How a caller settles the return value of the callee frame above it.
pub(super) enum FrameContinuation {
    PushResult {
        dst: u16,
    },
    PlainConstruct {
        dst: u16,
        instance: ObjectRef,
    },
    BaseClassConstruct {
        dst: u16,
        instance: ObjectRef,
    },
    DerivedClassConstruct {
        dst: u16,
        derived_this_cell: BindingCell,
    },
}

/// A caller waiting for the frame above it to finish.
pub(super) struct SuspendedFrame<F> {
    pub(super) frame: F,
    continuation: FrameContinuation,
}

#[inline]
pub(super) fn is_constructor_return_object(value: &Value) -> bool {
    matches!(
        value,
        Value::Array(_) | Value::Function(_) | Value::Map(_) | Value::Set(_) | Value::Proxy(_)
    ) || matches!(
        value,
        Value::Object(object) if !crate::symbol::is_symbol_primitive(object)
    )
}

impl<'a, 's, F: crate::bytecode::vm::VmFrame<'a>> Vm<'a, 's, F> {
    /// Suspends the current frame and installs `frame` above it.
    #[inline(always)]
    pub(super) fn push_frame(&mut self, frame: F, continuation: FrameContinuation) {
        let caller = std::mem::replace(&mut self.current, frame);
        self.callers.push(SuspendedFrame {
            frame: caller,
            continuation,
        });
    }

    #[inline(always)]
    pub(super) fn recycle_current_frame(&mut self) {
        let regs = std::mem::take(&mut self.current.regs);
        self.local_regs.recycle(regs);
        if let Some(cold) = self.current.cold.take() {
            self.local_regs.recycle_cold(cold);
        }
    }

    #[cfg_attr(debug_assertions, inline(never))]
    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(super) fn try_fast_return_to_caller(&mut self, reg: u16) -> bool {
        if self.current.cold.is_none()
            && matches!(
                self.callers.last(),
                Some(c)
                    if !matches!(
                        c.continuation,
                        FrameContinuation::DerivedClassConstruct { .. }
                    )
            )
        {
            let value = self.current.take_reg(reg);
            let caller = self.callers.pop().expect("checked caller");
            self.runtime.stack_policy.pop_js_frame();
            let regs = std::mem::take(&mut self.current.regs);
            self.local_regs.recycle(regs);
            self.current = caller.frame;
            match caller.continuation {
                FrameContinuation::PushResult { dst } => {
                    if dst != super::reg_code::NO_REG {
                        self.current.write_reg(dst, value);
                    }
                }
                FrameContinuation::PlainConstruct { dst, instance }
                | FrameContinuation::BaseClassConstruct { dst, instance } => {
                    if dst != super::reg_code::NO_REG {
                        let out = if is_constructor_return_object(&value) {
                            value
                        } else {
                            Value::Object(instance)
                        };
                        self.current.write_reg(dst, out);
                    }
                }
                FrameContinuation::DerivedClassConstruct { .. } => unreachable!(),
            }
            return true;
        }
        false
    }

    /// Runs frames on the explicit heap activation stack until the root frame completes.
    pub(super) fn run_completion(&mut self) -> Result<Completion, RuntimeError> {
        let stack_policy = std::rc::Rc::clone(&self.runtime.stack_policy);
        let _host = stack_policy.enter_host();
        let _frames_reset = stack_policy.scoped_js_frames();
        let _js_frame = stack_policy.enter_js_frame(self.current.env.creation_context_ref())?;
        for caller in &self.callers {
            stack_policy.try_push_js_frame(caller.frame.env.realm())?;
        }
        // Only generators stop at the prologue, and their bodies always keep
        // `FunctionPrologueEnd` (reg_lower elides it only for non-generators).
        debug_assert!(
            !self.current.stop_at_prologue
                || self.current.bytecode.binding_plan.prologue_end.is_some(),
            "stop_at_prologue requires an emitted FunctionPrologueEnd"
        );
        loop {
            let exit = self.run_current_activation();
            match exit {
                Ok(FrameExit::PushedFrame | FrameExit::RefreshBindings | FrameExit::SwitchMode) => {
                    continue;
                }
                Ok(FrameExit::EnterFrame) => {
                    let (frame, continuation) = self
                        .pending_frame_entry
                        .take()
                        .expect("an EnterFrame exit records the frame it wants entered");
                    if let Err(overflow_error) = stack_policy.try_push_js_frame(frame.env.realm()) {
                        drop(frame);
                        self.settle_enter_overflow(overflow_error, &stack_policy)?;
                        continue;
                    }
                    crate::diagnostics::count!(same_vm_frame_entries);
                    self.push_frame(frame, continuation);
                }
                Ok(FrameExit::Completed(Completion::Return(value))) => {
                    if let Some(caller) = self.callers.pop() {
                        stack_policy.pop_js_frame();
                        if let FrameContinuation::PushResult { dst } = caller.continuation {
                            self.recycle_current_frame();
                            self.current = caller.frame;
                            if dst != super::reg_code::NO_REG {
                                self.write_reg(dst, value);
                            }
                            continue;
                        }
                        self.settle_non_push_return(caller, value, &stack_policy)?;
                        continue;
                    }
                    if stack_policy.is_interrupted() {
                        return Err(RuntimeError::interrupted());
                    }
                    return Ok(Completion::Return(value));
                }
                Ok(FrameExit::Completed(completion)) if self.callers.is_empty() => {
                    if stack_policy.is_interrupted() {
                        return Err(RuntimeError::interrupted());
                    }
                    return Ok(completion);
                }
                Err(error) if self.callers.is_empty() => {
                    if stack_policy.is_interrupted() {
                        return Err(RuntimeError::interrupted());
                    }
                    return Err(error);
                }
                exit => self.settle_stacked_exit(exit, &stack_policy)?,
            }
        }
    }

    #[cold]
    #[inline(never)]
    fn settle_enter_overflow(
        &mut self,
        overflow_error: RuntimeError,
        stack_policy: &crate::stack_policy::StackPolicy,
    ) -> Result<(), RuntimeError> {
        if let Err(unhandled) = self.raise_in_current_frame(overflow_error) {
            self.unwind_error(unhandled, stack_policy)?;
        }
        Ok(())
    }

    #[cold]
    #[inline(never)]
    fn settle_non_push_return(
        &mut self,
        caller: SuspendedFrame<F>,
        value: Value,
        stack_policy: &crate::stack_policy::StackPolicy,
    ) -> Result<(), RuntimeError> {
        if let Err(error) = self.resume_caller(caller, Completion::Return(value)) {
            self.unwind_error(error, stack_policy)?;
        }
        Ok(())
    }

    #[cold]
    #[inline(never)]
    fn settle_stacked_exit(
        &mut self,
        exit: Result<FrameExit, RuntimeError>,
        stack_policy: &crate::stack_policy::StackPolicy,
    ) -> Result<(), RuntimeError> {
        match exit {
            Ok(
                FrameExit::RefreshBindings
                | FrameExit::SwitchMode
                | FrameExit::EnterFrame
                | FrameExit::PushedFrame,
            ) => {}
            Ok(FrameExit::Completed(completion)) => {
                let caller = self.callers.pop().expect("stacked completion has a caller");
                stack_policy.pop_js_frame();
                if let Err(error) = self.resume_caller(caller, completion) {
                    self.unwind_error(error, stack_policy)?;
                }
            }
            Err(error) => {
                self.unwind_error(error, stack_policy)?;
            }
        }
        Ok(())
    }

    /// Unwinds `error` up `self.callers` until a caller's `try`/`finally`
    /// claims it or the root frame is reached.
    fn unwind_error(
        &mut self,
        mut error: RuntimeError,
        stack_policy: &crate::stack_policy::StackPolicy,
    ) -> Result<(), RuntimeError> {
        if error.is_interrupted() || stack_policy.is_interrupted() {
            self.callers.clear();
            return Err(RuntimeError::interrupted());
        }
        while let Some(caller) = self.callers.pop() {
            stack_policy.pop_js_frame();
            self.recycle_current_frame();
            self.current = caller.frame;
            match self.raise_in_current_frame(error) {
                Ok(()) => return Ok(()),
                Err(unhandled) => {
                    if unhandled.is_interrupted() || stack_policy.is_interrupted() {
                        self.callers.clear();
                        return Err(RuntimeError::interrupted());
                    }
                    error = unhandled;
                }
            }
        }
        Err(error)
    }

    /// Restores `caller` and delivers the completion of the frame above it.
    fn resume_caller(
        &mut self,
        caller: SuspendedFrame<F>,
        completion: Completion,
    ) -> Result<(), RuntimeError> {
        let Completion::Return(value) = completion else {
            return Err(RuntimeError {
                thrown: None,
                message: "a suspended frame cannot resume its caller".to_owned(),
            });
        };
        let SuspendedFrame {
            frame,
            continuation,
        } = caller;
        self.recycle_current_frame();
        self.current = frame;
        match continuation {
            FrameContinuation::PushResult { dst } => {
                if dst != super::reg_code::NO_REG {
                    self.write_reg(dst, value);
                }
            }
            FrameContinuation::PlainConstruct { dst, instance }
            | FrameContinuation::BaseClassConstruct { dst, instance } => {
                if dst != super::reg_code::NO_REG {
                    let out = if is_constructor_return_object(&value) {
                        value
                    } else {
                        Value::Object(instance)
                    };
                    self.write_reg(dst, out);
                }
            }
            FrameContinuation::DerivedClassConstruct {
                dst,
                derived_this_cell,
            } => {
                if is_constructor_return_object(&value) {
                    if dst != super::reg_code::NO_REG {
                        self.write_reg(dst, value);
                    }
                } else if matches!(value, Value::Undefined) {
                    match derived_this_cell.read().ok() {
                        Some(this_value) => {
                            if dst != super::reg_code::NO_REG {
                                self.write_reg(dst, this_value);
                            }
                        }
                        None => {
                            return self.raise_in_current_frame(RuntimeError {
                                thrown: None,
                                message: "ReferenceError: must call super constructor before \
                                          returning from derived constructor"
                                    .to_owned(),
                            });
                        }
                    }
                } else {
                    return self.raise_in_current_frame(RuntimeError {
                        thrown: None,
                        message: "TypeError: derived constructor may only return an object or \
                                  undefined"
                            .to_owned(),
                    });
                }
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Value;
    use crate::bytecode::compile_script;
    use crate::eval;
    use qjs_parser::parse_script;

    fn undriven(source: &str) -> Result<Value, RuntimeError> {
        eval(source)
    }

    #[test]
    fn a_script_with_no_callers_still_runs_exactly_one_activation() {
        assert_eq!(undriven("1 + 2;").unwrap(), Value::Number(3.0));
        assert_eq!(
            undriven("var total = 0; for (var i = 0; i < 5; i++) { total += i; } total;").unwrap(),
            Value::Number(10.0),
        );
    }

    #[test]
    fn a_throw_with_no_caller_still_propagates_out_of_the_driver() {
        let error = undriven("throw new TypeError('boom');").unwrap_err();
        assert!(error.message.contains("boom"), "{}", error.message);
    }

    #[test]
    fn a_returning_frame_hands_its_value_to_the_caller() {
        let outer = parse_script("0;").expect("outer parses");
        let outer = compile_script(&outer).expect("outer compiles");
        let inner = parse_script("41 + 1;").expect("inner parses");
        let inner = compile_script(&inner).expect("inner compiles");

        let (mut vm_services, vm_activation) = crate::context::HostRoot::script().into_parts();

        let mut vm = Vm::new(&outer, &mut vm_services, vm_activation).expect("root frame");
        let (mut inner_frame_services, inner_frame_activation) =
            crate::context::HostRoot::script().into_parts();
        let inner_frame = Vm::new(&inner, &mut inner_frame_services, inner_frame_activation)
            .expect("second frame")
            .into_frame();
        vm.push_frame(inner_frame, FrameContinuation::PushResult { dst: 0 });
        assert_eq!(vm.callers.len(), 1);

        let completion = vm.run_completion().expect("driver completes");
        assert!(matches!(completion, Completion::Return(_)));
        assert!(vm.callers.is_empty(), "the caller stack must be drained");
    }

    #[test]
    fn a_throwing_frame_without_a_caller_handler_propagates() {
        let outer = parse_script("0;").expect("outer parses");
        let outer = compile_script(&outer).expect("outer compiles");
        let inner =
            parse_script("throw new TypeError('from the frame above');").expect("inner parses");
        let inner = compile_script(&inner).expect("inner compiles");

        let (mut vm_services, vm_activation) = crate::context::HostRoot::script().into_parts();

        let mut vm = Vm::new(&outer, &mut vm_services, vm_activation).expect("root frame");
        let (mut inner_frame_services, inner_frame_activation) =
            crate::context::HostRoot::script().into_parts();
        let inner_frame = Vm::new(&inner, &mut inner_frame_services, inner_frame_activation)
            .expect("second frame")
            .into_frame();
        vm.push_frame(inner_frame, FrameContinuation::PushResult { dst: 0 });

        let error = match vm.run_completion() {
            Err(error) => error,
            Ok(_) => panic!("the throw must propagate"),
        };
        assert!(
            error.message.contains("from the frame above"),
            "{}",
            error.message
        );
        assert!(vm.callers.is_empty(), "the caller stack must be drained");
    }

    #[test]
    fn a_throwing_frame_is_claimed_by_the_callers_live_handler() {
        let outer = parse_script("var seen = 1; seen;").expect("outer parses");
        let outer = compile_script(&outer).expect("outer compiles");
        let inner = parse_script("throw new TypeError('claimed');").expect("inner parses");
        let inner = compile_script(&inner).expect("inner compiles");

        let (mut vm_services, vm_activation) = crate::context::HostRoot::script().into_parts();

        let mut vm = Vm::new(&outer, &mut vm_services, vm_activation).expect("root frame");
        let catch_target = outer.reg_code.insts.len() - 1;
        vm.enter_try(
            outer.reg_code.num_locals,
            Some(catch_target),
            None,
            catch_target + 1,
            None,
            Vec::new(),
        );
        let (mut inner_frame_services, inner_frame_activation) =
            crate::context::HostRoot::script().into_parts();
        let inner_frame = Vm::new(&inner, &mut inner_frame_services, inner_frame_activation)
            .expect("second frame")
            .into_frame();
        vm.push_frame(inner_frame, FrameContinuation::PushResult { dst: 0 });

        let completion = match vm.run_completion() {
            Ok(completion) => completion,
            Err(error) => panic!(
                "the caller's handler must claim the throw: {}",
                error.message
            ),
        };
        assert!(matches!(completion, Completion::Return(_)));
        assert!(vm.callers.is_empty(), "the caller stack must be drained");
    }

    #[test]
    fn multi_frame_throw_unwinds_through_intermediate_frame_to_outer_handler() {
        let result = eval(
            r#"
            function leaf() { throw new RangeError("deep-leaf"); }
            function mid() { return leaf() + 1; }
            function root() {
                try {
                    return mid();
                } catch (e) {
                    return e.message;
                }
            }
            root();
            "#,
        )
        .expect("outer catch must claim leaf throw across intermediate frame");
        assert_eq!(result, Value::String("deep-leaf".into()));
    }

    #[test]
    fn a_frame_built_from_a_shared_handle_outlives_its_only_other_owner() {
        use crate::bytecode::frame_program::FrameBytecode;
        use std::rc::Rc;

        let outer = parse_script("0;").expect("outer parses");
        let outer = compile_script(&outer).expect("outer compiles");
        let inner = parse_script("41 + 1;").expect("inner parses");
        let inner = Rc::new(compile_script(&inner).expect("inner compiles"));
        let observer = Rc::downgrade(&inner);

        let (mut vm_services, vm_activation) = crate::context::HostRoot::script().into_parts();

        let mut vm = Vm::new(&outer, &mut vm_services, vm_activation).expect("root frame");
        let env = vm.env.retain_continuation();
        let callee = Vm::with_frame_bytecode(
            FrameBytecode::Shared(Rc::clone(&inner)),
            vm.runtime,
            env,
            Vec::new(),
            Vec::new(),
            None,
            None,
        )
        .into_frame();
        vm.push_frame(callee, FrameContinuation::PushResult { dst: 0 });

        drop(inner);
        assert!(observer.upgrade().is_some(), "the frame must be the owner");
        let completion = match vm.run_completion() {
            Ok(completion) => completion,
            Err(error) => panic!("the routed frame must complete: {}", error.message),
        };
        assert!(matches!(completion, Completion::Return(_)));
        assert!(vm.callers.is_empty());
    }

    #[test]
    fn a_suspension_cannot_resume_a_caller() {
        let outer = parse_script("0;").expect("outer parses");
        let outer = compile_script(&outer).expect("outer compiles");
        let inner = parse_script("0;").expect("inner parses");
        let inner = compile_script(&inner).expect("inner compiles");

        let (mut vm_services, vm_activation) = crate::context::HostRoot::script().into_parts();

        let mut vm = Vm::new(&outer, &mut vm_services, vm_activation).expect("root frame");
        let (mut inner_frame_services, inner_frame_activation) =
            crate::context::HostRoot::script().into_parts();
        let inner_frame = Vm::new(&inner, &mut inner_frame_services, inner_frame_activation)
            .expect("second frame")
            .into_frame();
        vm.push_frame(inner_frame, FrameContinuation::PushResult { dst: 0 });
        let caller = vm.callers.pop().expect("one caller");
        let error = match vm.resume_caller(caller, Completion::Yield(Value::Undefined)) {
            Err(error) => error,
            Ok(()) => panic!("a suspension must be rejected"),
        };
        assert!(
            error.message.contains("suspended frame"),
            "{}",
            error.message
        );
    }
}
