//! Unit and Miri tests for the frames of particular call forms: rest
//! parameters, finalizers, accessors and `super` methods.

use super::*;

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
