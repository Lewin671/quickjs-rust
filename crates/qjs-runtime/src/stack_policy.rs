//! Safe host stack budget, JS call-frame cap, and host interrupt polling.
//!
//! All stack accounting uses 100% safe Rust (`unsafe_code = "deny"`): an
//! out-of-line stack marker approximates the active OS thread stack address
//! relative to the outermost host entry anchor, raising a catchable intrinsic
//! `RangeError` well before touching the OS guard page.

use std::cell::{Cell, RefCell};

use crate::{
    RuntimeError, Value,
    context::{CreationContext, ErrorKind, Realm},
    error::{error_value_with_prototype, intrinsic_error_from_creation},
};

pub(crate) const STACK_OVERFLOW_MESSAGE: &str = "Maximum call stack size exceeded";
pub(crate) const INTERRUPTED_ERROR_MESSAGE: &str = "InternalError: interrupted";

/// Execution stack, call-frame, and emergency headroom budgets for a [`crate::Runtime`].
///
/// Host interrupt handlers installed via [`crate::Runtime::set_interrupt_handler`]
/// are polled on every VM loop backedge (at most one loop iteration — bounded by
/// the static straight-line instruction count of the enclosing loop body) and on
/// every JavaScript or native call entry. When no interrupt handler is installed,
/// loop backedges perform a single byte check against the idle state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RuntimeOptions {
    /// Maximum native stack bytes consumed from outermost host entry during
    /// normal JS/native execution before throwing `RangeError`.
    pub native_stack_bytes: usize,
    /// Additional native stack bytes reserved for internal error construction
    /// and unwinding after `native_stack_bytes` is reached.
    pub emergency_stack_bytes: usize,
    /// Maximum active JavaScript call frames across all execution tiers.
    pub max_js_frames: usize,
}

impl Default for RuntimeOptions {
    fn default() -> Self {
        Self {
            native_stack_bytes: 1024 * 1024,
            emergency_stack_bytes: 256 * 1024,
            max_js_frames: 200_000,
        }
    }
}

impl RuntimeOptions {
    pub(crate) fn validate(self) -> Result<(), String> {
        if self.native_stack_bytes == 0 {
            return Err("RuntimeOptions.native_stack_bytes must be non-zero".to_owned());
        }
        if self.emergency_stack_bytes == 0 {
            return Err("RuntimeOptions.emergency_stack_bytes must be non-zero".to_owned());
        }
        if self.max_js_frames == 0 {
            return Err("RuntimeOptions.max_js_frames must be non-zero".to_owned());
        }
        Ok(())
    }
}

#[inline(never)]
pub(crate) fn current_stack_addr() -> usize {
    let marker = 0u8;
    std::hint::black_box(&marker as *const u8 as usize)
}

type InterruptCallback = Box<dyn FnMut() -> bool>;

const INTERRUPT_ARMED: u8 = 1 << 0;
const INTERRUPT_TRIGGERED: u8 = 1 << 1;

pub(crate) struct StackPolicy {
    anchor: Cell<usize>,
    native_stack_bytes: usize,
    emergency_stack_bytes: usize,
    in_emergency: Cell<bool>,
    js_frames: Cell<usize>,
    max_js_frames: usize,
    /// Bit 0 (`INTERRUPT_ARMED`): host interrupt handler is installed.
    /// Bit 1 (`INTERRUPT_TRIGGERED`): interrupt latched for current host entry.
    /// Zero means idle (no handler and not interrupted), allowing a single-byte
    /// fast check on VM loop backedges.
    interrupt_state: Cell<u8>,
    interrupt_handler: RefCell<Option<InterruptCallback>>,
    /// Set once the first suspendable generator activation is prepared in this
    /// `RuntimeGroup`. Gates `active_fast_calls` updates in `enter_fast_segment`
    /// so non-generator programs pay zero per-segment store/restore.
    has_generators: Cell<bool>,
    /// Whether the innermost active `enter_fast_segment` on this single-threaded
    /// `RuntimeGroup` permits in-dispatch fast calls (only maintained while
    /// `has_generators` is true). Replaces thread-local storage and keeps
    /// `&FastCtx` unescaped for LLVM `readonly`/argument promotion.
    active_fast_calls: Cell<bool>,
}

impl Default for StackPolicy {
    fn default() -> Self {
        Self::new(RuntimeOptions::default())
    }
}

impl StackPolicy {
    #[must_use]
    pub(crate) fn new(options: RuntimeOptions) -> Self {
        Self {
            anchor: Cell::new(0),
            native_stack_bytes: options.native_stack_bytes,
            emergency_stack_bytes: options.emergency_stack_bytes,
            in_emergency: Cell::new(false),
            js_frames: Cell::new(0),
            max_js_frames: options.max_js_frames,
            interrupt_state: Cell::new(0),
            interrupt_handler: RefCell::new(None),
            has_generators: Cell::new(false),
            active_fast_calls: Cell::new(false),
        }
    }

    pub(crate) fn set_interrupt_handler(&self, handler: Option<InterruptCallback>) {
        let active = handler.is_some();
        *self.interrupt_handler.borrow_mut() = handler;
        if active {
            self.interrupt_state
                .set(self.interrupt_state.get() | INTERRUPT_ARMED);
        } else {
            self.interrupt_state.set(0);
        }
    }

    #[inline(always)]
    pub(crate) fn interrupt_state_cell(&self) -> &Cell<u8> {
        &self.interrupt_state
    }

    #[inline(always)]
    pub(crate) fn js_frames_cell(&self) -> &Cell<usize> {
        &self.js_frames
    }

    #[inline(always)]
    pub(crate) fn max_js_frames(&self) -> usize {
        self.max_js_frames
    }

    #[inline(always)]
    pub(crate) fn mark_has_generators(&self) {
        self.has_generators.set(true);
    }

    #[inline(always)]
    pub(crate) fn has_generators(&self) -> bool {
        self.has_generators.get()
    }

    #[inline(always)]
    pub(crate) fn active_fast_calls_cell(&self) -> &Cell<bool> {
        &self.active_fast_calls
    }

    #[inline(always)]
    pub(crate) fn is_interrupted(&self) -> bool {
        (self.interrupt_state.get() & INTERRUPT_TRIGGERED) != 0
    }

    #[inline(always)]
    pub(crate) fn poll_interrupt(&self) -> Result<(), RuntimeError> {
        if self.interrupt_state.get() == 0 {
            return Ok(());
        }
        self.poll_interrupt_slow()
    }

    #[cold]
    #[inline(never)]
    pub(crate) fn poll_interrupt_slow(&self) -> Result<(), RuntimeError> {
        if (self.interrupt_state.get() & INTERRUPT_TRIGGERED) != 0 {
            return Err(RuntimeError::interrupted());
        }
        let triggered = match self.interrupt_handler.try_borrow_mut() {
            Ok(mut slot) => slot.as_mut().is_some_and(|callback| callback()),
            Err(_) => false,
        };
        if triggered {
            self.interrupt_state
                .set(self.interrupt_state.get() | INTERRUPT_TRIGGERED);
            return Err(RuntimeError::interrupted());
        }
        Ok(())
    }

    /// Captures the stack anchor at outermost host entry. Nested JS/native/eval
    /// entries keep the outermost anchor until it unwinds.
    #[inline]
    pub(crate) fn enter_host(&self) -> HostEntryGuard<'_> {
        if self.anchor.get() != 0 {
            return HostEntryGuard { policy: None };
        }
        self.anchor.set(current_stack_addr());
        self.interrupt_state
            .set(self.interrupt_state.get() & !INTERRUPT_TRIGGERED);
        self.in_emergency.set(false);
        HostEntryGuard { policy: Some(self) }
    }

    #[inline]
    fn active_budget_bytes(&self) -> usize {
        if self.in_emergency.get() {
            self.native_stack_bytes
                .saturating_add(self.emergency_stack_bytes)
        } else {
            self.native_stack_bytes
        }
    }

    #[inline]
    pub(crate) fn is_native_stack_exhausted(&self) -> bool {
        let anchor = self.anchor.get();
        if anchor == 0 {
            return false;
        }
        anchor.abs_diff(current_stack_addr()) >= self.active_budget_bytes()
    }

    /// Returns `(anchor, budget_bytes)` while inside a host entry so parser,
    /// compiler, and regexp front-ends can share the active native stack limit
    /// without global state.
    #[inline]
    pub(crate) fn active_stack_window(&self) -> Option<(usize, usize)> {
        let anchor = self.anchor.get();
        if anchor == 0 {
            return None;
        }
        Some((anchor, self.active_budget_bytes()))
    }

    #[inline]
    #[allow(dead_code)]
    pub(crate) fn remaining_native_stack_bytes(&self) -> usize {
        let anchor = self.anchor.get();
        let budget = self.active_budget_bytes();
        if anchor == 0 {
            return budget;
        }
        budget.saturating_sub(anchor.abs_diff(current_stack_addr()))
    }

    /// Checks interrupt and native stack headroom before entering a native,
    /// Proxy trap, accessor, or JSON callback frame.
    #[inline]
    pub(crate) fn check_call_entry(&self, creation: &CreationContext) -> Result<(), RuntimeError> {
        self.poll_interrupt()?;
        if self.is_native_stack_exhausted() {
            return Err(self.stack_overflow_error(creation));
        }
        Ok(())
    }

    #[inline]
    pub(crate) fn check_call_entry_in_realm(&self, realm: &Realm) -> Result<(), RuntimeError> {
        self.poll_interrupt()?;
        if self.is_native_stack_exhausted() {
            return Err(self.stack_overflow_error_in_realm(realm));
        }
        Ok(())
    }

    /// Checks interrupt, native stack headroom, and `max_js_frames`, returning
    /// an RAII guard that decrements `js_frames` when the frame exits.
    #[inline]
    pub(crate) fn enter_js_frame(
        &self,
        creation: &CreationContext,
    ) -> Result<JsFrameGuard<'_>, RuntimeError> {
        self.poll_interrupt()?;
        let frames = self.js_frames.get();
        if frames >= self.max_js_frames || self.is_native_stack_exhausted() {
            return Err(self.stack_overflow_error(creation));
        }
        self.js_frames.set(frames + 1);
        Ok(JsFrameGuard { policy: self })
    }

    /// Saves `js_frames` at entry to an iterative frame-bank runner so early
    /// `Err` exits always restore the exact outer count.
    #[inline]
    pub(crate) fn scoped_js_frames(&self) -> JsFramesResetGuard<'_> {
        JsFramesResetGuard {
            policy: self,
            saved: self.js_frames.get(),
        }
    }

    /// Reserves one JS frame on the explicit heap activation stack where Rust
    /// call depth is flat.
    #[inline]
    pub(crate) fn try_push_js_frame(&self, realm: &Realm) -> Result<(), RuntimeError> {
        self.poll_interrupt()?;
        let frames = self.js_frames.get();
        if frames >= self.max_js_frames {
            return Err(self.stack_overflow_error_in_realm(realm));
        }
        self.js_frames.set(frames + 1);
        Ok(())
    }

    #[inline]
    pub(crate) fn pop_js_frame(&self) {
        let frames = self.js_frames.get();
        debug_assert!(frames > 0, "js_frames underflow");
        self.js_frames.set(frames.saturating_sub(1));
    }

    #[inline]
    pub(crate) fn js_frames(&self) -> usize {
        self.js_frames.get()
    }

    #[cold]
    #[inline(never)]
    pub(crate) fn stack_overflow_error(&self, creation: &CreationContext) -> RuntimeError {
        let was_emergency = self.in_emergency.replace(true);
        let thrown =
            intrinsic_error_from_creation(creation, ErrorKind::RangeError, STACK_OVERFLOW_MESSAGE);
        self.in_emergency.set(was_emergency);
        Self::finish_overflow_error(thrown)
    }

    #[cold]
    #[inline(never)]
    pub(crate) fn stack_overflow_error_in_realm(&self, realm: &Realm) -> RuntimeError {
        let was_emergency = self.in_emergency.replace(true);
        let thrown = realm
            .error_prototype(ErrorKind::RangeError)
            .map(|prototype| error_value_with_prototype(prototype, STACK_OVERFLOW_MESSAGE));
        self.in_emergency.set(was_emergency);
        Self::finish_overflow_error(thrown)
    }

    fn finish_overflow_error(thrown: Option<Value>) -> RuntimeError {
        RuntimeError {
            thrown: thrown.map(Box::new),
            message: format!("RangeError: {STACK_OVERFLOW_MESSAGE}"),
        }
    }
}

pub(crate) struct HostEntryGuard<'a> {
    policy: Option<&'a StackPolicy>,
}

impl Drop for HostEntryGuard<'_> {
    #[inline]
    fn drop(&mut self) {
        if let Some(policy) = self.policy {
            policy.anchor.set(0);
            policy
                .interrupt_state
                .set(policy.interrupt_state.get() & !INTERRUPT_TRIGGERED);
            policy.in_emergency.set(false);
        }
    }
}

pub(crate) struct JsFrameGuard<'a> {
    policy: &'a StackPolicy,
}

impl Drop for JsFrameGuard<'_> {
    #[inline]
    fn drop(&mut self) {
        self.policy.pop_js_frame();
    }
}

pub(crate) struct JsFramesResetGuard<'a> {
    policy: &'a StackPolicy,
    saved: usize,
}

impl Drop for JsFramesResetGuard<'_> {
    #[inline]
    fn drop(&mut self) {
        self.policy.js_frames.set(self.saved);
    }
}

#[cfg(test)]
mod tests {
    use std::{cell::Cell, rc::Rc};

    use crate::{EvalErrorKind, Runtime, RuntimeOptions, Value};

    #[test]
    fn runtime_with_options_rejects_zero_budgets() {
        assert!(
            Runtime::with_options(RuntimeOptions {
                native_stack_bytes: 0,
                ..RuntimeOptions::default()
            })
            .is_err()
        );
        assert!(
            Runtime::with_options(RuntimeOptions {
                emergency_stack_bytes: 0,
                ..RuntimeOptions::default()
            })
            .is_err()
        );
        assert!(
            Runtime::with_options(RuntimeOptions {
                max_js_frames: 0,
                ..RuntimeOptions::default()
            })
            .is_err()
        );
    }

    #[test]
    fn parser_depth_guard_surfaces_syntax_error_at_host_and_eval_boundaries() {
        let runtime = Runtime::new();
        let realm = runtime.main_realm();

        let host_cases = [
            format!("{}1{}", "(".repeat(5000), ")".repeat(5000)),
            format!("{}{}", "[".repeat(5000), "]".repeat(5000)),
            format!("{}{}", "{".repeat(5000), "}".repeat(5000)),
            format!("{}0", "!".repeat(10000)),
            format!("{}1", "()=>".repeat(2000)),
            format!("let {}x{} = [];", "[".repeat(2000), "]".repeat(2000)),
        ];
        for source in &host_cases {
            let error = realm
                .eval_classified(source)
                .expect_err("pathological nesting must fail parse");
            assert_eq!(error.kind, EvalErrorKind::Parse);
            assert_eq!(error.error_type_name(), "SyntaxError");
        }

        let js_eval_result = realm
            .eval(
                r#"
                const cases = [
                    "(".repeat(5000) + "1" + ")".repeat(5000),
                    "[".repeat(5000) + "]".repeat(5000),
                    "{".repeat(5000) + "}".repeat(5000),
                    "!".repeat(10000) + "0",
                    "()=>".repeat(2000) + "1",
                    "let " + "[".repeat(2000) + "x" + "]".repeat(2000) + " = 1;",
                ];
                let ok = true;
                for (const src of cases) {
                    let caughtEval = false;
                    try { eval(src); } catch (e) { caughtEval = e instanceof SyntaxError; }
                    let caughtFn = false;
                    try { new Function(src); } catch (e) { caughtFn = e instanceof SyntaxError; }
                    ok = ok && caughtEval && caughtFn;
                }
                ok;
                "#,
            )
            .expect("eval and Function constructor should catch SyntaxError");
        assert_eq!(js_eval_result, Value::boolean(true));
    }

    #[test]
    fn json_parse_and_stringify_enforce_depth_and_preserve_cycle_type_error() {
        let runtime = Runtime::new();
        let realm = runtime.main_realm();
        let result = realm
            .eval(
                r#"
                function catchesRangeError(thunk) {
                    try {
                        thunk();
                        return false;
                    } catch (e) {
                        return e instanceof RangeError;
                    }
                }
                const deepArrays = catchesRangeError(() =>
                    JSON.parse("[".repeat(5000) + "]".repeat(5000))
                );
                const deepObjects = catchesRangeError(() =>
                    JSON.parse('{"a":'.repeat(5000) + "1" + "}".repeat(5000))
                );
                const deepReviver = catchesRangeError(() =>
                    JSON.parse("[".repeat(5000) + "]".repeat(5000), (k, v) => v)
                );
                let nestedObj = 1;
                for (let i = 0; i < 2000; i++) nestedObj = { a: nestedObj };
                const deepStringifyObj = catchesRangeError(() => JSON.stringify(nestedObj));

                let nestedArr = 1;
                for (let i = 0; i < 2000; i++) nestedArr = [nestedArr];
                const deepStringifyArr = catchesRangeError(() => JSON.stringify(nestedArr));

                let cyclic = {};
                cyclic.self = cyclic;
                let cyclicTypeError = false;
                try {
                    JSON.stringify(cyclic);
                } catch (e) {
                    cyclicTypeError = e instanceof TypeError;
                }

                deepArrays && deepObjects && deepReviver && deepStringifyObj && deepStringifyArr && cyclicTypeError;
                "#,
            )
            .expect("JSON depth guards must throw catchable RangeError");
        assert_eq!(result, Value::boolean(true));
    }

    #[test]
    fn regexp_parser_and_matcher_bound_recursion_cleanly() {
        let runtime = Runtime::new();
        let realm = runtime.main_realm();
        let result = realm
            .eval(
                r#"
                let ctorSyntaxError = false;
                try {
                    new RegExp("(".repeat(5000) + ")".repeat(5000));
                } catch (e) {
                    ctorSyntaxError = e instanceof SyntaxError;
                }
                let literalSyntaxError = false;
                try {
                    eval("/" + "(".repeat(5000) + ")".repeat(5000) + "/");
                } catch (e) {
                    literalSyntaxError = e instanceof SyntaxError;
                }
                const deepGroups = new RegExp("(".repeat(400) + "a" + ")".repeat(400)).exec("a");
                const longSeq = new RegExp("a".repeat(3000)).test("a".repeat(3000));
                const longLookbehind = new RegExp("^a{300}(?<=" + "a".repeat(300) + ")b").test("a".repeat(300) + "b");
                ctorSyntaxError && literalSyntaxError && deepGroups !== null && deepGroups[0] === "a" && longSeq && longLookbehind;
                "#,
            )
            .expect("RegExp guards must reject deep group syntax and run long sequences");
        assert_eq!(result, Value::boolean(true));
    }

    #[test]
    fn vm_native_proxy_and_accessor_recursion_throw_catchable_range_error() {
        let runtime = Runtime::new();
        let realm = runtime.main_realm();
        let result = realm
            .eval(
                r#"
                function catchesRangeError(thunk) {
                    try {
                        thunk();
                        return false;
                    } catch (e) {
                        return e instanceof RangeError && typeof e.message === "string";
                    }
                }

                // Pure JS recursion (compact / wide / numeric tiers)
                const pureJs = catchesRangeError(function () {
                    function f(n) { return 1 + f(n + 1); }
                    return f(0);
                });

                // Exact S3c finding: native Array.prototype.forEach callback recursion
                const forEachRecursion = catchesRangeError(function () {
                    var fn = function () { [1].forEach(fn); };
                    fn();
                });

                // Function.prototype.call recursion
                const callRecursion = catchesRangeError(function () {
                    function step() { return step.call(null); }
                    return step();
                });

                // Proxy get trap recursion + deep target-chained Proxies
                const proxyTrapRecursion = catchesRangeError(function () {
                    let p;
                    p = new Proxy({}, { get() { return p.x; } });
                    return p.x;
                });
                const proxyChainRecursion = catchesRangeError(function () {
                    let p = { x: 1 };
                    for (let i = 0; i < 5000; i++) p = new Proxy(p, {});
                    return p.x;
                });

                // Accessor getter & setter recursion
                const getterRecursion = catchesRangeError(function () {
                    const o = { get x() { return this.x; } };
                    return o.x;
                });
                const setterRecursion = catchesRangeError(function () {
                    const o = { set x(v) { this.x = v; } };
                    o.x = 1;
                });

                pureJs && forEachRecursion && callRecursion && proxyTrapRecursion && proxyChainRecursion && getterRecursion && setterRecursion;
                "#,
            )
            .expect("all recursion shapes must throw catchable RangeError");
        assert_eq!(result, Value::boolean(true));

        // Verify runtime state (anchor + js_frames) recovered cleanly for subsequent turns.
        assert_eq!(realm.eval("20 + 22"), Ok(Value::number(42.0)));
    }

    #[test]
    fn max_js_frames_and_catch_reentry_terminate_without_crashing() {
        let runtime = Runtime::with_options(RuntimeOptions {
            native_stack_bytes: 1024 * 1024,
            emergency_stack_bytes: 256 * 1024,
            max_js_frames: 12,
        })
        .expect("valid custom RuntimeOptions");
        let realm = runtime.main_realm();

        let result = realm
            .eval(
                r#"
                let calls = 0;
                function f() {
                    calls++;
                    try {
                        f();
                    } catch (e) {
                        if (!(e instanceof RangeError)) throw e;
                        f();
                    }
                }
                let outerCaught = false;
                try {
                    f();
                } catch (e) {
                    outerCaught = e instanceof RangeError;
                }
                outerCaught && calls > 12;
                "#,
            )
            .expect("catch re-entry must stay bounded by max_js_frames");
        assert_eq!(result, Value::boolean(true));
        assert_eq!(realm.eval("6 * 7"), Ok(Value::number(42.0)));
    }

    #[test]
    fn host_interrupt_terminates_loops_and_cannot_be_caught_by_js() {
        let runtime = Runtime::new();
        let realm = runtime.main_realm();

        let cases = [
            "while (true) {}",
            "for (;;) {}",
            "do {} while (true);",
            "for (let i = 0; i < 1e12; i++) {}",
            "(function () { while (true) {} })();",
            "try { while (true) {} } catch (e) { 123; } finally { globalThis.ranFinally = true; }",
            "function rec() { return rec(); } try { rec(); } catch (e) {}",
            "function spin() { Promise.resolve().then(spin); } spin();",
        ];

        for source in cases {
            let polls = Rc::new(Cell::new(0usize));
            let polls_in_hook = Rc::clone(&polls);
            runtime.set_interrupt_handler(Some(Box::new(move || {
                let next = polls_in_hook.get() + 1;
                polls_in_hook.set(next);
                next >= 32
            })));

            let error = realm
                .eval_classified(source)
                .expect_err("interrupt handler must abort infinite execution");
            assert_eq!(error.kind, EvalErrorKind::Runtime, "case: {source}");
            assert_eq!(error.error_type_name(), "InternalError", "case: {source}");
            assert_eq!(
                error.message, "InternalError: interrupted",
                "case: {source}"
            );
            assert!(polls.get() >= 32, "case: {source}");
        }

        runtime.set_interrupt_handler(None);
        assert_eq!(
            realm.eval("globalThis.ranFinally === undefined && 40 + 2 === 42"),
            Ok(Value::boolean(true))
        );
    }

    #[test]
    fn host_interrupt_fires_within_bounded_iterations_in_tight_loop_and_deep_recursion() {
        let runtime = Runtime::new();
        let realm = runtime.main_realm();

        // Tight counted loop: hook fires on the 5th backedge (zero multi-iteration deferral).
        let polls = Rc::new(Cell::new(0usize));
        let polls_in_hook = Rc::clone(&polls);
        runtime.set_interrupt_handler(Some(Box::new(move || {
            let next = polls_in_hook.get() + 1;
            polls_in_hook.set(next);
            next >= 5
        })));
        let err = realm
            .eval_classified(
                "globalThis.iters = 0; for (let i = 0; i < 1e9; i++) { globalThis.iters = i + 1; }",
            )
            .expect_err("tight loop must interrupt");
        assert_eq!(err.message, "InternalError: interrupted");
        assert_eq!(polls.get(), 5);
        runtime.set_interrupt_handler(None);
        assert_eq!(
            realm.eval("globalThis.iters <= 6"),
            Ok(Value::boolean(true))
        );

        // Deep JS recursion: hook fires on call entry well before max_js_frames.
        polls.set(0);
        let polls_in_rec = Rc::clone(&polls);
        runtime.set_interrupt_handler(Some(Box::new(move || {
            let next = polls_in_rec.get() + 1;
            polls_in_rec.set(next);
            next >= 10
        })));
        let err = realm
            .eval_classified("globalThis.depth = 0; function f(n) { globalThis.depth = n; return f(n + 1); } f(0);")
            .expect_err("deep recursion must interrupt");
        assert_eq!(err.message, "InternalError: interrupted");
        assert_eq!(polls.get(), 10);

        // Handler remains armed across host entries once the latched trigger clears.
        polls.set(0);
        let err = realm
            .eval_classified("let x = 1; do { x++; } while (x > 0);")
            .expect_err("handler must stay armed for subsequent evals");
        assert_eq!(err.message, "InternalError: interrupted");
        assert_eq!(polls.get(), 10);

        // Catastrophic RegExp backtracking honours the host interrupt handler
        // and cannot be caught by JS try/catch.
        for pattern in [r"/(a+)+b/", r"/((a+)*)+b/", r"/(a|aa)+b/"] {
            polls.set(0);
            let polls_in_re = Rc::clone(&polls);
            runtime.set_interrupt_handler(Some(Box::new(move || {
                let next = polls_in_re.get() + 1;
                polls_in_re.set(next);
                next >= 8
            })));
            let src = format!(
                r#"try {{ {pattern}.test("a".repeat(35) + "!"); }} catch (e) {{ "caught"; }}"#
            );
            let err = realm
                .eval_classified(&src)
                .expect_err("catastrophic RegExp backtracking must interrupt");
            assert_eq!(err.kind, EvalErrorKind::Runtime, "pattern: {pattern}");
            assert_eq!(err.error_type_name(), "InternalError", "pattern: {pattern}");
            assert_eq!(
                err.message, "InternalError: interrupted",
                "pattern: {pattern}"
            );
            assert!(polls.get() >= 8, "pattern: {pattern}");
        }

        runtime.set_interrupt_handler(None);
        assert_eq!(
            realm.eval("globalThis.depth <= 10"),
            Ok(Value::boolean(true))
        );
        assert_eq!(
            realm.eval("let s = 0; for (let i = 0; i < 100; i++) s += i; s"),
            Ok(Value::number(4950.0))
        );
    }

    #[test]
    fn regexp_long_input_and_large_quantifier_parity() {
        let runtime = Runtime::new();
        let realm = runtime.main_realm();
        let result = realm
            .eval(
                r#"
                const n = 100000;
                const s1 = "a".repeat(n);
                const s2 = "a".repeat(n) + "c";
                const s3 = "ab ".repeat(Math.floor(n / 3));
                const okStar1 = /(?:a|bc)*$/.test(s1);
                const okStar2 = /(a|b)*c/.test(s2);
                const okStar3 = /(\w+\s?)*$/.test(s3);
                const okCapDot = /^(.)*x/.test(s1 + "x");
                const okCapAlt = /^(a|b|c)*x/.test(s1 + "x");
                const okCapFail = !/^(a|b)*c/.test(s1);
                const okHugeCount = new RegExp("a{100000}").test(s1);
                const okNullableCount = /(a?){1000}/.test("a".repeat(50));
                okStar1 && okStar2 && okStar3 && okCapDot && okCapAlt && okCapFail && okHugeCount && okNullableCount;
                "#,
            )
            .expect("long capture-group star and large quantifiers must match cleanly");
        assert_eq!(result, Value::boolean(true));
    }
}
