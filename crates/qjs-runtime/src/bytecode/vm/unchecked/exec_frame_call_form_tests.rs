//! Unit and Miri tests for the frames of particular call forms: rest
//! parameters, finalizers, accessors, `super`, private members, bound functions
//! and the forwarding builtins.

use super::*;
use crate::bytecode::{
    CallbackArguments, CallbackLoop, CallbackTarget, LoopStep, run_callback_loop,
};
use crate::{Function, NativeFunction};

/// The minimal realm with `call`, `apply`, `bind` and `reflectApply` as globals.
fn root_with_forwarding_builtins() -> HostRoot {
    let atoms = crate::property::atom::AtomDomain::new();
    let global = crate::ObjectRef::new(std::collections::HashMap::new(), &atoms);
    let mut values = std::collections::HashMap::new();
    values.insert(
        crate::GLOBAL_THIS_BINDING.into(),
        Value::object(global.clone()),
    );
    values.insert("undefined".into(), Value::undefined());
    let realm = crate::context::new_realm_sharing_atoms(values, atoms);
    for (name, native) in [
        ("call", NativeFunction::FunctionPrototypeCall),
        ("apply", NativeFunction::FunctionPrototypeApply),
        ("bind", NativeFunction::FunctionPrototypeBind),
        ("reflectApply", NativeFunction::ReflectApply),
        ("abs", NativeFunction::MathAbs),
    ] {
        let function = Function::new_native(Some(name), 1, native, false, &realm);
        global.define_property(
            name.to_owned(),
            crate::Property::data(Value::function(function), true, false, true),
        );
    }
    HostRoot::new(realm)
}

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

/// Bound functions with a JS and a native target, called through a local, a
/// global, a method and an expression, with arguments from every place.
#[test]
fn bound_call_frames_under_miri() {
    let (out, _, _) = eval_in_root_under_miri(
        root_with_forwarding_builtins(),
        r#"
        function add(a, b, c) { return this.v + a.v + (b ? b.v : 0) + (c ? c.v : 0); }
        function raw() { return arguments.length + arguments[0].v; }
        function keep(a, b) { const get = () => a.v + b.v; return get(); }
        add.bind = raw.bind = keep.bind = abs.bind = bind;
        const self = { v: 100 };
        const one = add.bind(self, { v: 10 });
        one.bind = bind;
        const two = one.bind(null, { v: 20 });
        const tail = raw.bind(null, { v: 1 });
        const cell = keep.bind(null, { v: 2 });
        const native = abs.bind(null, -3);
        var shared = add.bind(self);
        function run(n) {
            let s = 0;
            const holder = { one, get later() { return one; } };
            for (let i = 0; i < n; i++) {
                const v = { v: i };
                s += one(v) + one({ v: i }) + two(v) + holder.one(v) + holder.later(v);
                s += tail(v, v) + cell(v) + native() + native(v) + shared(v, v);
            }
            return s;
        }
        run(4);
        "#,
        64,
    );
    // Per i: 4 * (110 + i) + (130 + i) + (3 + 1) + (2 + i) + 3 + 3 + (100 + 2 * i).
    assert_eq!(out, Ok(Value::number(2776.0)));
}

/// `call`, `apply` and `Reflect.apply`, including the frame's own arguments and
/// a list whose array is released by the call.
#[test]
fn forwarded_call_frames_under_miri() {
    let (out, _, _) = eval_in_root_under_miri(
        root_with_forwarding_builtins(),
        r#"
        function add(a, b) { return this.v + (a ? a.v : 0) + (b ? b.v : 0); }
        function count() { return arguments.length; }
        add.call = count.call = call; add.apply = count.apply = apply; add.bind = bind;
        const bound = add.bind({ v: 7 });
        bound.call = call;
        const R = { apply: reflectApply };
        function own(a, b) { a = b; return add.apply(this, arguments) + count.apply(null, arguments); }
        function strict(a, b) { "use strict"; a = b; return add.apply(this, arguments); }
        const self = { v: 100, own, strict };
        function run(n) {
            let s = 0;
            for (let i = 0; i < n; i++) {
                const v = { v: i };
                s += add.call(self) + add.call(self, v) + add.call(self, v, { v: 1 });
                s += count.call() + bound.call(null, v);
                s += add.apply(self) + add.apply(self, [v, { v: 1 }]) + count.apply(null, [v, v, v]);
                s += R.apply(add, self, [{ v: 1 }]);
                s += self.own({ v: 50 }, v) + self.own({ v: 50 }, v, v) + self.strict({ v: 50 }, v);
            }
            return s;
        }
        run(4);
        "#,
        64,
    );
    // Per i: 100 + (100 + i) + (101 + i) + 0 + (7 + i) + 100 + (101 + i) + 3
    //        + 101 + (102 + 2 * i) + (103 + 2 * i) + (150 + i).
    assert_eq!(out, Ok(Value::number(3926.0)));
}

/// Accessors in every operand position, `super` reads and private members, in
/// functions with and without inline cells.
#[test]
fn member_frames_under_miri() {
    let (out, _, _) = eval_under_miri(
        r#"
        class A {
            get up() { return this.k.v; }
            get way() { const get = () => this.k.v; return get; }
        }
        A.prototype.plain = { v: 5 };
        class B extends A {
            #f = { v: 1 };
            #twice(a) { return a.v * 2; }
            get #half() { return this.#f; }
            set #half(x) { this.#f = x; }
            k = { v: 3 };
            supers() { return super.up + super.plain.v + super.way(); }
            hidden(a) { this.#half = a; const r = (this.#f = a); return this.#half.v + this.#twice(r); }
            own() { return this.up + this.way(); }
            set s(x) { const keep = () => x; this.k = keep(); }
            store(x) { this.s = x; return (this.s = x).v; }
        }
        const b = new B();
        function read(o) { return o.up; }
        function write(o, x) { o.s = x; }
        function run(n) {
            let s = 0;
            for (let i = 0; i < n; i++) {
                const v = { v: i };
                write(b, v);
                const { up } = b;
                s += read(b) + up + b.way() + b.own() + b.supers() + b.hidden(v) + b.store({ v: i });
            }
            return s;
        }
        run(4);
        "#,
        64,
    );
    // Per i: 3 * i + 2 * i + (2 * i + 5) + 3 * i + i.
    assert_eq!(out, Ok(Value::number(86.0)));
}

/// An accessor called by a function that touches no global itself runs while
/// the script's globals would be in registers.
#[test]
fn accessor_frames_above_promoted_bindings_under_miri() {
    let (out, _, _) = eval_under_miri(
        r#"
        var calls = 0, last = 0;
        const o = { get g() { calls++; return calls; }, set s(v) { last = v + calls; } };
        function read(o) { return o.g; }
        function write(o, v) { o.s = v; }
        for (var i = 0; i < 6; i++) { if (read(o) !== calls) throw 1; write(o, i); if (last !== i + calls) throw 2; }
        calls * 100 + last;
        "#,
        64,
    );
    assert_eq!(out, Ok(Value::number(611.0)));
}

/// A callee without calls of its own is entered on the strength of the captured
/// variable that holds it. An accessor that it reaches may replace that variable
/// and release the callee while its frame is live.
#[test]
fn accessor_that_replaces_its_running_caller_under_miri() {
    let (out, _, _) = eval_under_miri(
        r#"
        function setup() {
            const o = { get g() { read = null; return 1; }, h: 2, set s(v) { write = null; } };
            let read, write;
            function reads(p) { return read(p); }
            function writes(p, a, b) { return write(p, a, b, 0); }
            return function (n) {
                let s = 0;
                for (let i = 0; i < n; i++) {
                    read = function (o) { const g = o.g; return g + o.h; };
                    s += reads(o);
                    write = function (o, a, b) { o.s = a; return a + b; };
                    s += writes(o, i, 1);
                }
                return s;
            };
        }
        setup()(4);
        "#,
        64,
    );
    // Per i: 3 + (i + 1).
    assert_eq!(out, Ok(Value::number(22.0)));
}

/// Errors that unwind through frames entered for each form, and recursion
/// through them up to the frame limit.
#[test]
fn call_form_unwinding_and_depth_under_miri() {
    let (out, frames, _) = eval_in_root_under_miri(
        root_with_forwarding_builtins(),
        r#"
        function boom(a) { const get = () => a; throw { v: get().v + 1 }; }
        boom.bind = bind; boom.call = call; boom.apply = apply;
        const bound = boom.bind(null);
        const o = { get g() { throw { v: 1 }; }, set s(v) { throw { v }; } };
        let s = 0;
        function one(form, i) {
            let kept = i;
            try {
                if (form === 0) kept = bound({ v: i });
                else if (form === 1) kept = boom.call(o, { v: i });
                else if (form === 2) kept = boom.apply(o, [{ v: i }]);
                else if (form === 3) kept = o.g;
                else kept = (o.s = i);
            } catch (e) { return e.v + kept; }
        }
        for (let i = 0; i < 4; i++) for (let form = 0; form < 5; form++) s += one(form, i);
        let depth = 0;
        const deep = {
            get g() { depth++; return this.g; },
            m() { depth++; return m2.call(this); },
        };
        const m2 = deep.m; m2.call = call; m2.bind = bind;
        const again = function () { depth++; return self(); };
        again.bind = bind;
        const self = again.bind(null);
        let caught = 0;
        try { deep.g; } catch (e) { caught++; }
        try { deep.m(); } catch (e) { caught++; }
        try { self(); } catch (e) { caught++; }
        s * 10 + caught + (depth > 60 ? 0.5 : 0);
        "#,
        48,
    );
    // Per i: 3 * (2 * i + 1) + (1 + i) + 2 * i.
    assert_eq!(out, Ok(Value::number(703.5)));
    assert!(frames >= 48);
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
