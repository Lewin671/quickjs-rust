//! Unit and Miri tests for the frames of particular call forms: rest
//! parameters, finalizers, accessors and `super` methods.

use super::*;
use crate::bytecode::{
    CallbackArguments, CallbackLoop, CallbackTarget, LoopStep, run_callback_loop,
};

/// Raw arguments staged on a frame with and without inline cells, taken by the
/// rest array; and finalizers entered normally, by `return` and by a throw.
#[test]
fn rest_and_finalizer_frames_under_miri() {
    let (out, _, _) = eval_under_miri(
        r#"
        function rest(...r) { return r.length + r[0].v; }
        function both(a, ...r) { const get = () => r[1].v + a; r[2] = 1; return get(); }
        function New(...r) { this.n = r[1].v; }
        function fin(x) { try { if (x.v === 2) throw x; return x; } finally { x.w = 1; } }
        function run(n) {
            let s = 0;
            const o = { m(a, ...r) { return () => r[0].v + a; } };
            for (let i = 0; i < n; i++) {
                const v = { v: i };
                s += rest(v, v) + both(i, v, { v: 1 }) + new New(v, v).n + o.m(1, v)();
                try { s += fin(v).w; } catch (e) { s += e.v * 100; }
            }
            return s;
        }
        run(4);
        "#,
        64,
    );
    // Per i: (2+i) + (1+i) + i + (i+1) + (1, or 200 for i == 2).
    assert_eq!(out, Ok(Value::number(243.0)));
}

/// Frames pushed by a cold opcode that reads or writes a property: getters,
/// setters and `super` methods returning into the segment, and one unwinding.
#[test]
fn accessor_and_super_frames_under_miri() {
    let (out, _, _) = eval_under_miri(
        r#"
        const base = {
            get g() { return this.o.v; },
            set s(x) { const keep = () => x; this.o = { v: keep() }; },
            m(a) { return a.v + this.o.v; },
            get bad() { throw this.o; },
        };
        const obj = {
            __proto__: base, o: { v: 1 },
            m(a) { const get = () => a.v; return super.m(a) + super.g + get(); },
        };
        function run(n) {
            let s = 0;
            for (let i = 0; i < n; i++) {
                obj.s = i;
                s += obj.g + obj.m({ v: 1 });
                try { s += obj.bad; } catch (e) { s += e.v * 100; }
            }
            return s;
        }
        run(4);
        "#,
        64,
    );
    // Per i: i + (1 + i) + i + 1 + 100 * i.
    assert_eq!(out, Ok(Value::number(626.0)));
}

/// Passes `(input, index)` for each input, leaving once after `pause_after`
/// calls, and keeps the results.
struct Inputs {
    inputs: Vec<Value>,
    results: Vec<Value>,
    pause_after: usize,
}

impl CallbackLoop for Inputs {
    fn step(&mut self, result: Option<Value>, arguments: &mut CallbackArguments<'_>) -> LoopStep {
        self.results.extend(result);
        let index = self.results.len();
        if index == self.inputs.len() || index == self.pause_after {
            self.pause_after = usize::MAX;
            return LoopStep::Leave;
        }
        arguments.put(0, self.inputs[index].clone());
        if arguments.wants(1) {
            arguments.put(1, Value::number(index as f64));
        }
        LoopStep::Call
    }
}

/// One segment around all callbacks of a native loop: arguments and results
/// that own memory, registers cleared between calls, inner calls, calls that
/// the general VM finishes, a loop body that leaves and comes back, and a throw.
#[test]
fn callback_segments_under_miri() {
    let mut root = minimal_root();
    root.runtime.stack_policy = std::rc::Rc::new(crate::stack_policy::StackPolicy::new(
        crate::RuntimeOptions {
            max_js_frames: 64,
            #[cfg(miri)]
            native_stack_bytes: usize::MAX,
            ..crate::RuntimeOptions::default()
        },
    ));
    let mut define = |source: &str| {
        let program = qjs_parser::parse_script(source).expect("parse");
        let code = crate::compile_script(&program).expect("compile");
        let (runtime, realm) = (&mut root.runtime, root.activation.realm());
        crate::bytecode::eval_bytecode_in_realm(&code, realm, runtime, None).expect("callback")
    };
    let callbacks = [
        // The result, a local, and what an earlier call must not leave behind.
        ("(function (v, i) { if (i === 1) var kept = { v }; const own = { n: v.n + i }; return kept ? kept.v : own; })", false),
        ("(function (v) { return v; })", false),
        ("(function () { return 1; })", false),
        ("(function (v, i, missing) { v = [v, missing]; missing = v; return v[0]; })", false),
        ("(() => { function inner(a, b) { return b > 0 ? inner(a, b - 1) : a; } return (v, i) => inner(v, i); })()", false),
        // `delete` ends the segment inside the callback and inside its callee.
        ("(function (v, i) { const o = { a: v }; if (i === 2) delete o.b; return o.a; })", false),
        ("(() => { function inner(a) { const o = { a }; delete o.b; return o.a; } return v => inner(v); })()", false),
        ("(() => { let n = 0; return v => { n += v.n; return n; }; })()", false),
        ("(function (v, i) { const held = { v }; if (i === 3) throw held.v; return held; })", true),
        ("(() => { function inner(v) { throw v; } return (v, i) => i === 3 ? inner(v) : v; })()", true),
    ]
    .map(|(source, throws)| (define(source), throws));
    let inputs = define("[{ n: 1 }, { n: 2 }, { n: 3 }, { n: 4 }, { n: 5 }, { n: 6 }]");
    let inputs = inputs.as_array().expect("an array").to_vec();
    root.runtime
        .active_storage
        .push(
            Value::undefined(),
            Value::undefined(),
            None,
            4,
            0,
            NO_REG,
            0,
        )
        .expect("outer frame");
    let this_value = Value::undefined();
    for (callback, throws) in &callbacks {
        for pause_after in [1, 4, usize::MAX] {
            let mut body = Inputs {
                inputs: inputs.clone(),
                results: Vec::new(),
                pause_after,
            };
            let target = CallbackTarget::new(callback, &this_value, 2);
            let mut outcome = run_callback_loop(&target, &mut body, &mut root.context());
            while outcome.is_ok() && body.results.len() < inputs.len() {
                outcome = run_callback_loop(&target, &mut body, &mut root.context());
            }
            assert_eq!(outcome.is_err(), *throws);
            assert_eq!(body.results.len(), if *throws { 3 } else { inputs.len() });
            let storage = &root.runtime.active_storage;
            assert_eq!(storage.frames.len(), 1);
            assert!(storage.registers.iter().all(Value::is_undefined));
            assert_eq!(root.runtime.stack_policy.js_frames(), 0);
        }
    }
}
