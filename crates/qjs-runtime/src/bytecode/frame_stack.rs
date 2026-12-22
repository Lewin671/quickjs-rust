//! Contiguous activation stack driver for synchronous JS->JS calls and constructs.
//!
//! A single concrete [`Vm`] pushes 64-byte [`ExecFrame`]s and register windows
//! directly onto `self.runtime.active_storage`, resuming or unwinding callers without consuming
//! Rust call stack proportional to JS call depth.

use crate::{RuntimeError, Value};

use super::frame_bank::{
    CLEAN_SIMPLE, CONSTRUCT, ExecFrame, LAZY_ARGUMENTS, PREFIX, clear_slot, clear_written,
    store_slot,
};
use super::reg_code::NO_REG;
use super::vm::Vm;
use super::vm_result::Completion;

/// How one activation dispatch call ended.
pub(super) enum FrameExit {
    Completed(Completion),
    /// Binding promotion changed the instruction-stream authority inputs.
    RefreshBindings,
    /// Active frame switched between fast (`SLOW = false`) and slow (`SLOW = true`) dispatch.
    SwitchMode,
    /// A callee frame was pushed directly onto `self.runtime.active_storage`.
    PushedFrame,
}

#[inline]
pub(in crate::bytecode) fn is_constructor_return_object(value: &Value) -> bool {
    matches!(
        value.view(),
        crate::ValueView::Array(_)
            | crate::ValueView::Function(_)
            | crate::ValueView::Map(_)
            | crate::ValueView::Set(_)
            | crate::ValueView::Proxy(_)
    ) || matches!(
        value.view(),
        crate::ValueView::Object(object) if !crate::symbol::is_symbol_primitive(object)
    )
}

impl Vm<'_, '_> {
    /// Pops and clears the active frame, recycling any attached `ColdFrame`.
    #[cold]
    #[inline(never)]
    pub(super) fn pop_and_recycle_top_frame(&mut self) -> ExecFrame {
        let top = self
            .runtime
            .active_storage
            .frames
            .last()
            .expect("active frame");
        let base = top.base as usize;
        let width = usize::from(top.width);
        self.runtime.active_storage.clear_full_window(base, width);
        let (popped, aux) = self.runtime.active_storage.pop_header();
        if let Some(mut aux) = aux
            && let Some(cold) = aux.cold.take()
        {
            self.runtime.frame_stacks.general().put_cold(cold);
        }
        popped
    }

    // SAFETY: `.qjs_hot.*` is an executable text section merged into `.text.qjs_hot`.
    #[cfg_attr(
        all(target_os = "linux", not(debug_assertions), not(test)),
        allow(unsafe_code),
        unsafe(link_section = ".qjs_hot.180_return_caller")
    )]
    #[inline(never)]
    pub(super) fn try_fast_return_to_caller(&mut self, reg: u16, src_is_local: bool) -> bool {
        let storage = &mut self.runtime.active_storage;
        let len = storage.frames.len();
        if len <= self.boundary_depth + 1 {
            return false;
        }
        let top = len - 1;
        let flags = storage.frames[top].flags;
        if (flags & CLEAN_SIMPLE) == 0 {
            return false;
        }
        if src_is_local && !self.active.fast_read_slot_hot(reg as usize) {
            return false;
        }
        let base = storage.frames[top].base as usize;
        let width = usize::from(storage.frames[top].width);
        let value = std::mem::replace(
            &mut storage.registers[base + reg as usize],
            Value::undefined(),
        );
        let out = if (flags & CONSTRUCT) != 0 && !is_constructor_return_object(&value) {
            std::mem::replace(
                &mut storage.registers[base - PREFIX + 1],
                Value::undefined(),
            )
        } else {
            value
        };
        {
            let (before_frame, frame_tail) = storage.registers.split_at_mut(base);
            let Some(func) = (before_frame[base - PREFIX]).as_function() else {
                unreachable!("CLEAN_SIMPLE frame carries callee function in prefix[0]");
            };
            let bc = func
                .bytecode
                .as_deref()
                .expect("CLEAN_SIMPLE callee bytecode");
            let num_regs = usize::from(bc.reg_code.num_registers);
            if (flags & LAZY_ARGUMENTS) != 0 && width > num_regs {
                for slot in &mut frame_tail[num_regs..width] {
                    clear_slot(slot);
                }
            }
            clear_written(
                &mut frame_tail[..num_regs],
                &bc.reg_code.written_ranges,
                storage.poison,
            );
            if cfg!(debug_assertions) && storage.poison && width > num_regs {
                for slot in &mut frame_tail[num_regs..width] {
                    *slot = Value::debug_poison();
                }
            }
        }
        let dst = storage.pop_clean_simple();
        self.runtime.stack_policy.pop_js_frame();
        if dst != u32::from(NO_REG) {
            let caller_base = storage.frames[top - 1].base as usize;
            store_slot(&mut storage.registers[caller_base + dst as usize], out);
        }
        self.load_active_from_top();
        crate::diagnostics::count!(fast_return_to_caller_hits);
        true
    }

    /// Runs frames on the contiguous activation stack until frame `self.boundary_depth`
    /// completes (or unwinds an uncaught error back to the native boundary).
    pub(super) fn run_completion(&mut self) -> Result<Completion, RuntimeError> {
        let base_len = self.boundary_depth + 1;
        let stack_policy = std::rc::Rc::clone(&self.runtime.stack_policy);
        let _host = stack_policy.enter_host();
        let _frames_reset = stack_policy.scoped_js_frames();
        let _js_frame = stack_policy.enter_js_frame(self.creation_context_ref())?;
        for idx in self.boundary_depth..self.runtime.active_storage.frames.len().saturating_sub(1) {
            let storage = &self.runtime.active_storage;
            let header = &storage.frames[idx];
            let base = header.base as usize;
            let realm = super::vm::frame_access::resolve_frame_realm(
                idx == self.boundary_depth,
                header.flags,
                self.root_env.as_deref(),
                &storage.registers[base - PREFIX..base],
                storage.owner_at(idx),
            );
            stack_policy.try_push_js_frame(realm)?;
        }
        // Only generators stop at the prologue, and their bodies always keep
        // `FunctionPrologueEnd` (reg_lower elides it only for non-generators).
        debug_assert!(
            !self.stop_at_prologue() || self.current_bytecode().binding_plan.prologue_end.is_some(),
            "stop_at_prologue requires an emitted FunctionPrologueEnd"
        );
        loop {
            let exit = self.run_current_activation();
            match exit {
                Ok(FrameExit::PushedFrame | FrameExit::RefreshBindings | FrameExit::SwitchMode) => {
                    continue;
                }
                Ok(FrameExit::Completed(Completion::Return(value)))
                    if self.runtime.active_storage.frames.len() > base_len =>
                {
                    stack_policy.pop_js_frame();
                    if let Err(error) = self.settle_return_to_caller(value) {
                        self.unwind_error(error, &stack_policy)?;
                    }
                }
                Ok(FrameExit::Completed(completion))
                    if self.runtime.active_storage.frames.len() == base_len =>
                {
                    if stack_policy.is_interrupted() {
                        return Err(RuntimeError::interrupted());
                    }
                    return Ok(completion);
                }
                Err(mut error) if self.runtime.active_storage.frames.len() == base_len => {
                    if stack_policy.is_interrupted() {
                        return Err(RuntimeError::interrupted());
                    }
                    self.refine_segment_oob_error(&mut error);
                    return Err(error);
                }
                exit => self.settle_stacked_exit(exit, &stack_policy)?,
            }
        }
    }

    #[cold]
    #[inline(never)]
    pub(super) fn settle_stacked_exit(
        &mut self,
        exit: Result<FrameExit, RuntimeError>,
        stack_policy: &crate::stack_policy::StackPolicy,
    ) -> Result<(), RuntimeError> {
        match exit {
            Ok(FrameExit::RefreshBindings | FrameExit::SwitchMode | FrameExit::PushedFrame) => {}
            Ok(FrameExit::Completed(completion)) => {
                stack_policy.pop_js_frame();
                if let Err(error) = self.resume_caller_with_completion(completion) {
                    self.unwind_error(error, stack_policy)?;
                }
            }
            Err(mut error) => {
                self.refine_segment_oob_error(&mut error);
                self.unwind_error(error, stack_policy)?;
            }
        }
        Ok(())
    }

    /// Unwinds `error` down `self.runtime.active_storage.frames` until a caller's `try`/`finally`
    /// claims it or frame `self.boundary_depth` is reached.
    fn unwind_error(
        &mut self,
        mut error: RuntimeError,
        stack_policy: &crate::stack_policy::StackPolicy,
    ) -> Result<(), RuntimeError> {
        let base_len = self.boundary_depth + 1;
        if error.is_interrupted() || stack_policy.is_interrupted() {
            while self.runtime.active_storage.frames.len() > base_len {
                stack_policy.pop_js_frame();
                let _ = self.pop_and_recycle_top_frame();
            }
            self.load_active_from_top();
            return Err(RuntimeError::interrupted());
        }
        while self.runtime.active_storage.frames.len() > base_len {
            stack_policy.pop_js_frame();
            let _ = self.pop_and_recycle_top_frame();
            self.load_active_from_top();
            match self.raise_in_current_frame(error) {
                Ok(()) => return Ok(()),
                Err(unhandled) => {
                    if unhandled.is_interrupted() || stack_policy.is_interrupted() {
                        while self.runtime.active_storage.frames.len() > base_len {
                            stack_policy.pop_js_frame();
                            let _ = self.pop_and_recycle_top_frame();
                        }
                        self.load_active_from_top();
                        return Err(RuntimeError::interrupted());
                    }
                    error = unhandled;
                }
            }
        }
        Err(error)
    }

    fn resume_caller_with_completion(
        &mut self,
        completion: Completion,
    ) -> Result<(), RuntimeError> {
        let Completion::Return(value) = completion else {
            let _ = self.pop_and_recycle_top_frame();
            self.load_active_from_top();
            return Err(RuntimeError {
                thrown: None,
                message: "a suspended frame cannot resume its caller".to_owned(),
            });
        };
        self.settle_return_to_caller(value)
    }

    #[cold]
    #[inline(never)]
    fn settle_return_to_caller(&mut self, value: Value) -> Result<(), RuntimeError> {
        let top = self.runtime.active_storage.frames.len() - 1;
        let flags = self.runtime.active_storage.frames[top].flags;
        let base = self.runtime.active_storage.frames[top].base as usize;
        let width = usize::from(self.runtime.active_storage.frames[top].width);

        let construct_fallback =
            if (flags & CONSTRUCT) != 0 && !is_constructor_return_object(&value) {
                Some(std::mem::replace(
                    &mut self.runtime.active_storage.registers[base - PREFIX + 1],
                    Value::undefined(),
                ))
            } else {
                None
            };
        let derived_this_cell = self
            .runtime
            .active_storage
            .frame_cold_mut(top)
            .and_then(|cold| cold.derived_this_cell.take());
        let is_derived_construct = derived_this_cell.is_some();

        self.runtime.active_storage.clear_full_window(base, width);
        let (popped, aux) = self.runtime.active_storage.pop_header();
        if let Some(mut aux) = aux
            && let Some(cold) = aux.cold.take()
        {
            self.runtime.frame_stacks.general().put_cold(cold);
        }
        self.load_active_from_top();

        let dst = popped.dst;
        if is_derived_construct {
            if is_constructor_return_object(&value) {
                if dst != NO_REG {
                    self.write_reg(dst, value);
                }
            } else if value.is_undefined() {
                match derived_this_cell.and_then(|cell| cell.read().ok()) {
                    Some(this_value) => {
                        if dst != NO_REG {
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
        } else if let Some(instance) = construct_fallback {
            if dst != NO_REG {
                self.write_reg(dst, instance);
            }
        } else if dst != NO_REG {
            self.write_reg(dst, value);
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
    use std::rc::Rc;

    fn undriven(source: &str) -> Result<Value, RuntimeError> {
        eval(source)
    }

    #[test]
    fn a_script_with_no_callers_still_runs_exactly_one_activation() {
        assert_eq!(undriven("1 + 2;").unwrap(), Value::number(3.0));
        assert_eq!(
            undriven("var total = 0; for (var i = 0; i < 5; i++) { total += i; } total;").unwrap(),
            Value::number(10.0),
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
        let inner = Rc::new(compile_script(&inner).expect("inner compiles"));

        let (mut vm_services, vm_activation) = crate::context::HostRoot::script().into_parts();
        let mut vm = Vm::new(&outer, &mut vm_services, vm_activation).expect("root frame");
        let (_, inner_activation) = crate::context::HostRoot::script().into_parts();
        vm.push_prepared_frame(
            inner,
            Value::undefined(),
            inner_activation,
            Vec::new(),
            None,
            None,
            0,
            0,
            None,
        )
        .expect("push inner frame");
        assert_eq!(vm.runtime.active_storage.frames.len(), 2);

        let completion = vm.run_completion().expect("driver completes");
        assert!(matches!(completion, Completion::Return(_)));
        assert_eq!(
            vm.runtime.active_storage.frames.len(),
            1,
            "caller stack must be drained"
        );
    }

    #[test]
    fn a_throwing_frame_without_a_caller_handler_propagates() {
        let outer = parse_script("0;").expect("outer parses");
        let outer = compile_script(&outer).expect("outer compiles");
        let inner =
            parse_script("throw new TypeError('from the frame above');").expect("inner parses");
        let inner = Rc::new(compile_script(&inner).expect("inner compiles"));

        let (mut vm_services, vm_activation) = crate::context::HostRoot::script().into_parts();
        let mut vm = Vm::new(&outer, &mut vm_services, vm_activation).expect("root frame");
        let (_inner_services, inner_activation) = crate::context::HostRoot::script().into_parts();
        vm.push_prepared_frame(
            inner,
            Value::undefined(),
            inner_activation,
            Vec::new(),
            None,
            None,
            0,
            0,
            None,
        )
        .expect("push inner frame");

        let error = match vm.run_completion() {
            Err(error) => error,
            Ok(_) => panic!("the throw must propagate"),
        };
        assert!(
            error.message.contains("from the frame above"),
            "{}",
            error.message
        );
        assert_eq!(
            vm.runtime.active_storage.frames.len(),
            1,
            "caller stack must be drained"
        );
    }

    #[test]
    fn a_throwing_frame_is_claimed_by_the_callers_live_handler() {
        let outer = parse_script("var seen = 1; seen;").expect("outer parses");
        let mut outer = compile_script(&outer).expect("outer compiles");
        // This test installs its handler through the run-time stack.
        outer.reg_code.positional_try = false;
        let inner = parse_script("throw new TypeError('claimed');").expect("inner parses");
        let inner = Rc::new(compile_script(&inner).expect("inner compiles"));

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
        let (_inner_services, inner_activation) = crate::context::HostRoot::script().into_parts();
        vm.push_prepared_frame(
            inner,
            Value::undefined(),
            inner_activation,
            Vec::new(),
            None,
            None,
            0,
            0,
            None,
        )
        .expect("push inner frame");

        let completion = match vm.run_completion() {
            Ok(completion) => completion,
            Err(error) => panic!(
                "the caller's handler must claim the throw: {}",
                error.message
            ),
        };
        assert!(matches!(completion, Completion::Return(_)));
        assert_eq!(
            vm.runtime.active_storage.frames.len(),
            1,
            "caller stack must be drained"
        );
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
        assert_eq!(result, Value::string("deep-leaf".into()));
    }

    #[test]
    fn a_frame_built_from_a_shared_handle_outlives_its_only_other_owner() {
        let outer = parse_script("0;").expect("outer parses");
        let outer = compile_script(&outer).expect("outer compiles");
        let inner = parse_script("41 + 1;").expect("inner parses");
        let inner = Rc::new(compile_script(&inner).expect("inner compiles"));
        let observer = Rc::downgrade(&inner);

        let (mut vm_services, vm_activation) = crate::context::HostRoot::script().into_parts();
        let mut vm = Vm::new(&outer, &mut vm_services, vm_activation).expect("root frame");
        let env = vm.env_mut().retain_continuation();
        vm.push_prepared_frame(
            Rc::clone(&inner),
            Value::undefined(),
            env,
            Vec::new(),
            None,
            None,
            0,
            0,
            None,
        )
        .expect("push shared frame");

        drop(inner);
        assert!(observer.upgrade().is_some(), "the frame must be the owner");
        let completion = match vm.run_completion() {
            Ok(completion) => completion,
            Err(error) => panic!("the routed frame must complete: {}", error.message),
        };
        assert!(matches!(completion, Completion::Return(_)));
        assert_eq!(vm.runtime.active_storage.frames.len(), 1);
    }

    #[test]
    fn a_suspension_cannot_resume_a_caller() {
        let outer = parse_script("0;").expect("outer parses");
        let outer = compile_script(&outer).expect("outer compiles");
        let inner = parse_script("0;").expect("inner parses");
        let inner = Rc::new(compile_script(&inner).expect("inner compiles"));

        let (mut vm_services, vm_activation) = crate::context::HostRoot::script().into_parts();
        let mut vm = Vm::new(&outer, &mut vm_services, vm_activation).expect("root frame");
        let (_, inner_activation) = crate::context::HostRoot::script().into_parts();
        vm.push_prepared_frame(
            inner,
            Value::undefined(),
            inner_activation,
            Vec::new(),
            None,
            None,
            0,
            0,
            None,
        )
        .expect("push inner frame");
        let error = match vm.resume_caller_with_completion(Completion::Yield(Value::undefined())) {
            Err(error) => error,
            Ok(()) => panic!("a suspension must be rejected"),
        };
        assert!(
            error.message.contains("suspended frame"),
            "{}",
            error.message
        );
    }

    #[test]
    fn clean_simple_direct_leaf_calls_construct_this_and_callback_unwind() {
        let result = crate::eval(
            r#"
            (function () {
                // 1. Recursive CLEAN_SIMPLE with heap args, excess args, and dynamic let init.
                function rec(n, tag) {
                    if (n <= 0) return tag;
                    let mid = n - 1;
                    return rec(mid, tag + ".", "excess-1", { dropMe: n });
                }
                if (rec(5, "x") !== "x.....") return "bad-rec";

                // 2. Caller with dynamic late-initialized let across nested CLEAN_SIMPLE return.
                function lateLet(flag) {
                    function id(v) { return v + 1; }
                    if (flag) {
                        let late = id(41);
                        return late;
                    }
                    return id(1);
                }
                if (lateLet(true) !== 42 || lateLet(false) !== 2) return "bad-late-let";

                // 3. Direct construct returning primitive vs object (with excess args).
                function PrimCtor(a, b) {
                    this.sum = a + b;
                    return 123;
                }
                function ObjCtor(a) {
                    this.ignored = a;
                    return { custom: a * 2 };
                }
                const p = new PrimCtor(3, 4, { unused: true });
                const o = new ObjCtor(9, "extra");
                if (p.sum !== 7 || o.custom !== 18 || o.ignored !== undefined) return "bad-ctor";

                // 4. Sloppy vs strict `this` coercion + lexical arrow `this`.
                function sloppyThis(x) { return (typeof this) + ":" + (this === globalThis) + ":" + x; }
                function strictThis(x) { "use strict"; return String(this) + ":" + x; }
                if (sloppyThis(1) !== "object:true:1") return "bad-sloppy-bare";
                if (strictThis(2) !== "undefined:2") return "bad-strict-bare";
                const box = {
                    val: 10,
                    sloppyMethod(d) { return this.val + d; },
                    strictMethod(d) { "use strict"; return this.val + d; },
                    makeArrow() {
                        const arrow = (k) => this.val + k;
                        return arrow(5) + arrow.call({ val: 999 }, 6);
                    }
                };
                if (box.sloppyMethod(3) !== 13 || box.strictMethod(4) !== 14) return "bad-method";
                if (box.makeArrow() !== 31) return "bad-arrow";
                if (sloppyThis.call(7, 8) !== "object:false:8") return "bad-sloppy-box";
                if (strictThis.call(7, 8) !== "7:8") return "bad-strict-prim";

                // 5. Exception unwind across stacked CLEAN_SIMPLE + shared-stack native callback frames.
                let log = "";
                function boom(v) {
                    if (v === 2) throw new Error("cb-boom");
                    return v * 10;
                }
                function outerMap(arr) {
                    try {
                        return arr.map(function (item) {
                            return boom(item);
                        });
                    } finally {
                        log += "F";
                    }
                }
                try {
                    outerMap([1, 2, 3]);
                    return "no-throw";
                } catch (e) {
                    if (e.message !== "cb-boom" || log !== "F") return "bad-unwind";
                }
                return "ok";
            })();
            "#,
        )
        .expect("S6.3 clean-simple matrix should succeed");
        assert_eq!(result, Value::string("ok".into()));
    }

    #[test]
    fn direct_leaf_call_heap_slot_overwrite_and_captured_cell_load_matrix() {
        let result = crate::eval(
            r#"
            (function () {
                // 1. Captured-cell reads inside CLEAN_SIMPLE direct-leaf recursion.
                let base = 3;
                const factor = 2;
                function recCap(n, tag) {
                    let s = tag;
                    s = { k: n };
                    s = [n, base];
                    s = () => n;
                    s = n;
                    if (n <= 0) return base;
                    return recCap(n - 1, "t" + n) + factor + s;
                }
                if (recCap(6, "start") !== 3 + 6 * 2 + 21) return "bad-rec-cap";

                // 2. Direct-leaf Call, CallResolved, and CallLocal with heap-slot overwrites.
                const arr = [1, 2, 3, 4];
                let idxSum = 0;
                for (let i = 0; i < 64; i++) {
                    idxSum += arr.indexOf(3);
                }
                if (idxSum !== 128) return "bad-index-of";

                const obj = {
                    offset: 10,
                    add(a, b) { return this.offset + a + b + base; }
                };
                function applyDirect(fn, a, b) {
                    return fn(a, b) + obj.add(a, b);
                }
                const pair = (x, y) => x * y + factor;
                if (applyDirect(pair, 4, 5) !== (22 + 22)) return "bad-direct";

                // 3. Interleaved generator + direct-leaf calls + fn.call forwarding.
                function* gen(limit) {
                    for (let i = 0; i < limit; i++) {
                        yield obj.add(i, pair(i, 2));
                    }
                }
                const g = gen(3);
                const gSum = g.next().value + g.next().value + g.next().value;
                // i=0: 10+0+2+3=15; i=1: 10+1+4+3=18; i=2: 10+2+6+3=21 => 54
                if (gSum !== 54) return "bad-gen:" + gSum;
                if (obj.add.call({ offset: 100 }, 1, 2) !== 106) return "bad-fn-call";
                return "ok";
            })();
            "#,
        )
        .expect("S8.3 direct-leaf / heap-slot / captured-cell matrix should succeed");
        assert_eq!(result, Value::string("ok".into()));
    }
}
