//! Every call owns its activation even when a frame driver or a callback
//! entry rebinds a released one: receiver, new.target, home object, strictness
//! and exposed scopes never leak from the previous callee at that depth.
use crate::{Value, eval};

fn result(source: &str, expected: &str) {
    assert_eq!(eval(source), Ok(Value::string(expected.into())), "{source}");
}

#[test]
fn alternating_methods_keep_their_own_home_objects() {
    result(
        "class A { get v() { return 'a'; } } class B { get v() { return 'b'; } } \
         class C extends A { m() { return super.v; } } class D extends B { m() { return super.v; } } \
         function run(xs) { var out = ''; for (var i = 0; i < xs.length; i++) out += xs[i].m(); return out; } \
         var xs = []; for (var k = 0; k < 60; k++) xs.push(k % 3 ? new C() : new D()); \
         var last; for (var r = 0; r < 4; r++) last = run(xs); last.slice(0, 6)",
        "baabaa",
    );
}

#[test]
fn methods_and_plain_functions_alternate_without_sharing_class_state() {
    result(
        "var o = { base() { return 'p'; }, m() { return super.toString === Object.prototype.toString; } }; \
         Object.setPrototypeOf(o, { toString: Object.prototype.toString }); \
         function plain() { return typeof this; } \
         function run() { var s = ''; for (var i = 0; i < 40; i++) s += (i & 1 ? o.m() : plain.call(5)); return s; } \
         var out; for (var r = 0; r < 4; r++) out = run(); out.slice(0, 20)",
        "objecttrueobjecttrue",
    );
}

#[test]
fn strict_and_sloppy_callees_alternate_with_their_own_receivers() {
    result(
        "function sloppy() { return this === globalThis; } \
         function strict() { 'use strict'; return this === undefined; } \
         function run() { var ok = 0; for (var i = 0; i < 50; i++) ok += (i & 1 ? strict() : sloppy()) ? 1 : 0; return ok; } \
         var out; for (var r = 0; r < 4; r++) out = run(); '' + out",
        "50",
    );
}

#[test]
fn constructor_new_target_does_not_reach_a_later_call() {
    result(
        "function T() { this.t = new.target === T; } function f() { return new.target === undefined; } \
         function run() { var ok = 0; for (var i = 0; i < 50; i++) ok += (i & 1 ? f() : new T().t) ? 1 : 0; return ok; } \
         var out; for (var r = 0; r < 4; r++) out = run(); '' + out",
        "50",
    );
}

#[test]
fn callbacks_that_expose_their_owner_do_not_share_it() {
    result(
        "var arrows = []; \
         function keep(x) { arrows.push(() => this.tag + x); return x; } \
         function plain(x) { return this === undefined || this === globalThis ? x : -1; } \
         var tagged = [1, 2, 3].map(function (x) { return keep.call({ tag: 'k' }, x); }); \
         var sum = [1, 2, 3].reduce(function (a, x) { return a + plain(x); }, 0); \
         arrows.map(f => f()).join() + ':' + sum + ':' + tagged.join()",
        "k1,k2,k3:6:1,2,3",
    );
}

#[test]
fn errors_in_inline_callees_leave_the_caller_receiver_in_place() {
    result(
        "var o = { tag: 'o', bad() { return this.missing.key; }, run() { \
             try { this.bad(); } catch (e) { return this.tag + ':' + e.name; } } }; \
         var out; for (var r = 0; r < 60; r++) out = o.run(); out",
        "o:TypeError",
    );
}

#[test]
fn multi_arg_calls_5_to_12_preserve_primitives_heap_values_and_arity_mismatches() {
    result(
        "function f5(a,b,c,d,e){ return a+b+c+d+e; } \
         function f6(a,b,c,d,e,f){ return a+b+c+d+e+f; } \
         function f7(a,b,c,d,e,f,g){ return ((a << 1) | (b & 3)) + c + d + e + f + g; } \
         function f8(a,b,c,d,e,f,g,h){ return a+b+c+d+e+f+g+h; } \
         function f12(a,b,c,d,e,f,g,h,i,j,k,l){ return a+b+c+d+e+f+g+h+i+j+k+l; } \
         function join7(a,b,c,d,e,f,g){ return [a&&a.s,b&&b.s,c&&c.s,d&&d.s,e&&e.s,f&&f.s,g&&g.s].join(','); } \
         function run() { \
           var s = 0; \
           for (var i = 0; i < 30; i++) { \
             s += f5(1,2,3,4,5) + f6(1,2,3,4,5,6) + f7(1,2,3,4,5,6,7) + f8(1,2,3,4,5,6,7,8,9,10); \
             s += f12(1,2,3,4,5,6,7,8,9,10,11,12); \
           } \
           var h = join7({s:'a'},{s:'b'},{s:'c'},{s:'d'},{s:'e'}); \
           var h2 = join7({s:'1'},{s:'2'},{s:'3'},{s:'4'},{s:'5'},{s:'6'},{s:'7'},{s:'drop'},{s:'drop2'}); \
           return s + '|' + h + '|' + h2; \
         } \
         run()",
        "5310|a,b,c,d,e,,|1,2,3,4,5,6,7",
    );
}

#[test]
fn call_local_and_call_global_temp_const_args_self_rec_and_tdz_safety() {
    // 1. Self-recursive FAST_CAPTURED_CELLS CallLocal with temp args (`fib(n-1) + fib(n-2)`),
    //    nested 2-level hoisted-readonly closure, const & temp args, heap temps, and extra args.
    result(
        "function outer() { \
           function fib(n) { return n <= 1 ? n : fib(n - 1) + fib(n - 2); } \
           function take0() { return 7; } \
           function take1(a) { return a.v + 1; } \
           function take2(a, b) { return a + b; } \
           function mid(x) { \
             function deep(y) { return fib(y - 1) + take2(x + 1, 10); } \
             return deep(x); \
           } \
           var r0 = take0({ drop: 1 }, 99); \
           var r1 = take1({ v: 40 }, { drop: 2 }); \
           var r2 = take2(3 + 4, 100); \
           return fib(12) + ':' + r0 + ':' + r1 + ':' + r2 + ':' + mid(8); \
         } \
         outer()",
        "144:7:41:107:32",
    );

    // 2. CallGlobal with temp & const args (0, 1, 2 args, extra args, native callee).
    result(
        "function g0() { return 5; } \
         function g1(a) { return a.x * 2; } \
         function g2(a, b) { return a * 10 + b; } \
         function runGlobal(k) { \
           return g0(k + 1, { dead: 1 }) + ':' + g1({ x: k + 2 }, 99) + ':' + g2(k + 1, 7) + ':' + g2(3, k + 4); \
         } \
         runGlobal(5)",
        "5:14:67:39",
    );

    // 3. Phase-1 bailouts to Phase-2 with temp/const args (non-function, Proxy, generator, stack limit)
    //    must preserve temp arguments intact on fallback and clear them cleanly after throwing/returning.
    result(
        "function bailouts(n) { \
           var notFn = 123; \
           var err1 = ''; \
           try { notFn(n + 1, { a: 2 }); } catch (e) { err1 = e.name; } \
           var p = new Proxy(function (x, y) { return x + y.v; }, { \
             apply(target, thisArg, args) { return target(args[0] * 2, args[1]); } \
           }); \
           var pr = p(n + 1, { v: 10 }); \
           function* gen(a, b) { yield a + b; } \
           var gr = gen(n + 2, 5).next().value; \
           function boom(k) { return boom(k + 1, { tag: k }); } \
           var err2 = ''; \
           try { boom(0); } catch (e) { err2 = e.name; } \
           var nativeLocal = Math.max; \
           var nr = nativeLocal(n + 3, 2); \
           return err1 + ':' + pr + ':' + gr + ':' + err2 + ':' + nr; \
         } \
         bailouts(4)",
        "TypeError:20:11:RangeError:7",
    );

    // 4. CRITICAL TDZ negative test: calling a lexical `const`/`let` upvalue before its
    //    declaration MUST throw ReferenceError BEFORE evaluating argument expressions.
    result(
        "function outerConst() { \
           let side = 0; \
           function inner() { return c((side = 1)); } \
           let err = ''; \
           try { inner(); } catch (e) { err = e.name; } \
           const c = () => 99; \
           return err + ':' + side + ':' + inner() + ':' + side; \
         } \
         function outerLet() { \
           let side = 0; \
           function inner() { return l((side = 2), 10); } \
           let err = ''; \
           try { inner(); } catch (e) { err = e.name; } \
           let l = (a, b) => a + b; \
           return err + ':' + side + ':' + inner() + ':' + side; \
         } \
         outerConst() + '|' + outerLet()",
        "ReferenceError:0:99:1|ReferenceError:0:12:2",
    );

    // 5. Mutable hoisted function negative test: mutating `f` during argument evaluation
    //    must still invoke the original `f` fetched before evaluating the argument.
    result(
        "function outerMut() { \
           function f(x) { return x + 1; } \
           function run() { return f((f = () => 999, 10)); } \
           return run() + ':' + f(10); \
         } \
         outerMut()",
        "11:999",
    );

    // 6. P0-1 regressions: inner block-scoped `{ let f = 1; }` shadowing inside a
    //    mutator closure MUST NOT hide the outer `f = ...` write in direct calls,
    //    sibling closure calls, 3-level nested mutators, or class methods.
    result(
        "function directShadowedMutator() { \
           function f(x) { return x; } \
           function mutator() { f = (x) => x + 100; { let f = 1; } } \
           return f((mutator(), 5)); \
         } \
         function siblingShadowedMutator() { \
           function f(x) { return x; } \
           function mutator() { f = (x) => x + 100; { let f = 1; } } \
           function caller(a) { return f((mutator(), a)); } \
           return caller(5); \
         } \
         function deepShadowedMutator() { \
           function f(x) { return x; } \
           function mid() { \
             return function leaf() { f = (x) => x + 100; { let f = 1; } }; \
           } \
           const m = mid(); \
           function caller(a) { return f((m(), a)); } \
           return caller(5); \
         } \
         function classShadowedMutator() { \
           function f(x) { return x; } \
           class C { mut() { f = (x) => x + 100; { let f = 1; } } } \
           const c = new C(); \
           function caller(a) { return f((c.mut(), a)); } \
           return caller(5); \
         } \
         directShadowedMutator() + ':' + siblingShadowedMutator() + ':' + deepShadowedMutator() + ':' + classShadowedMutator()",
        "5:5:5:5",
    );

    // 7. P0-2 regression: fused child closure ending in `try { return f(n - 1); } finally { ... }`
    //    (trailing synthetic `RegOp::Unreachable` beyond `pc_scopes.len()`) + nested class inside child.
    result(
        "function outerTryFinally() { \
           let x = 0; \
           function f(n) { \
             if (n <= 0) return 10; \
             try { return f(n - 1) + n; } finally { x += 1; } \
           } \
           function mid() { \
             class Box { \
               #p(k) { return f(k - 1); } \
               run(k) { return this.#p(k); } \
             } \
             return new Box().run(3); \
           } \
           return f(4) + ':' + x + ':' + mid(); \
         } \
         outerTryFinally()",
        "20:4:13",
    );

    // 8. P0-1 regression: `RegOp::AppendStringLiteralLocal` writes local slot `inst.b`
    //    (not `inst.a`), so `f += "!"` inside a mutator must disqualify `f`.
    result(
        "function directAppendMutator() { \
           function f(x) { return x; } \
           function mutator() { f += '!'; } \
           return f((mutator(), 5)); \
         } \
         function siblingAppendMutator() { \
           function f(x) { return x; } \
           function mutator() { f += '!'; } \
           function caller(a) { return f((mutator(), a)); } \
           return caller(5); \
         } \
         directAppendMutator() + ':' + siblingAppendMutator()",
        "5:5",
    );
}

#[cfg(feature = "perf-counters")]
mod tiers {
    //! Polymorphic method calls push onto the single VM's explicit frame stack.
    use crate::{counters, eval, reset_counters};

    #[test]
    fn alternating_methods_run_on_explicit_frame_stack() {
        reset_counters();
        eval(
            "class A { constructor() { this.v = 1; } m(o) { var t = this.v; return t + o.v; } } \
             class B { constructor() { this.v = 2; } m(o) { var t = this.v; return t * o.v; } } \
             function run(xs) { var s = 0; for (var i = 0; i < xs.length; i++) s += xs[i].m(xs[0]); return s; } \
             var xs = []; for (var k = 0; k < 60; k++) xs.push(k & 1 ? new A() : new B()); \
             var s; for (var r = 0; r < 4; r++) s = run(xs); if (s !== 210) throw s;",
        )
        .expect("source must evaluate");
        let counters = counters().expect("perf-counters build exposes counters");
        assert_eq!(counters.same_vm_frame_entries, 60 + 4 + 240);
        assert_eq!(counters.nested_vm_constructions, 1);
    }
}
