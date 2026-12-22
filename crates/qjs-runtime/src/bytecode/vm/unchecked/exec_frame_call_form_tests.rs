//! Unit and Miri tests for the frames of particular call forms: rest
//! parameters, finalizers, accessors, `super`, bound functions and the
//! forwarding builtins.

use super::*;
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
