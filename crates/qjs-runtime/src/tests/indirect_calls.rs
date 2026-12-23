//! Calls that reach a JS function through a bound function, `call`/`apply`,
//! an accessor or `super`, and run it on an ordinary frame of the same VM.
use crate::{Runtime, RuntimeOptions, Value, eval};

#[track_caller]
fn check(source: &str, expected: &str) {
    assert_eq!(eval(source), Ok(Value::string(expected.to_owned().into())));
}

#[test]
fn bound_arguments_precede_the_callers_through_a_chain() {
    check(
        "function f(a, b, c) { return [a, b, c, arguments.length].join(); }
         var chain = f;
         for (var i = 0; i < 40; i++) { chain = chain.bind(null, i); }
         [f.bind(null, 1).bind(null, 2)(3, 4), chain('x'), f.bind(null, 1, 2, 3, 4)()].join('|');",
        "1,2,3,4|0,1,2,41|1,2,3,4",
    );
}

#[test]
fn bound_receiver_is_coerced_by_the_target_and_replaces_the_callers() {
    check(
        "function sloppy() { return typeof this; }
         function strict() { 'use strict'; return typeof this; }
         function own() { return this.v; }
         var o = { v: 'own', m: own.bind({ v: 'bound' }) };
         [sloppy.bind(1)(), strict.bind(1)(), sloppy.bind(null)(), o.m(), o.m.call({ v: 'call' })].join();",
        "object,number,object,bound,bound",
    );
}

#[test]
fn bound_targets_that_need_other_entries_keep_them() {
    check(
        "function* g(a, b) { yield a + b; }
         async function p() { throw 1; }
         var revocable = Proxy.revocable(function () {}, {});
         var revoked = revocable.proxy.bind(null);
         revocable.revoke();
         function error(run) { try { run(); return 'none'; } catch (e) { return e.name; } }
         var rejected = p.bind(null)();
         rejected.catch(function () {});
         [g.bind(null, 1)(2).next().value, rejected instanceof Promise,
          error((class {}).bind(null)), error(revoked)].join();",
        "3,true,TypeError,TypeError",
    );
}

#[test]
fn errors_unwind_through_frames_pushed_for_bound_calls() {
    check(
        "var log = [];
         function f(a, b) { try { if (b) { throw a + b; } return a; } finally { log.push(b); } }
         var g = f.bind(null, 10);
         try { log.push(g(0)); g(2); } catch (e) { log.push('caught' + e); }
         log.join();",
        "0,10,2,caught12",
    );
}

#[test]
fn apply_reads_dense_arrays_without_their_iterator() {
    check(
        "function f(a, b) { return [a, b, arguments.length].join(); }
         function two(a, b) { return a + b; }
         var list = [1, 2, 3];
         list[Symbol.iterator] = function () { throw new Error('iterated'); };
         var wide = [];
         for (var i = 0; i < 70000; i++) { wide.push(i); }
         [f.apply(null, list), two.apply(null, wide), f.apply(null, []), f.apply(null, null),
          f.apply(null), f.apply(), f.apply(null, [1], 2, 3)].join('|');",
        "1,2,3|1|,,0|,,0|,,0|,,0|1,,1",
    );
}

#[test]
fn apply_reads_observable_lists_element_by_element() {
    check(
        "function f(a, b, c) { return [a, b, c, arguments.length].join(); }
         Object.defineProperty(Array.prototype, 1, { configurable: true, get() { return 'proto'; } });
         var hole = f.apply(null, [1, , 3]);
         delete Array.prototype[1];
         var list = [1, 2, 3];
         Object.defineProperty(list, 0, { get() { list.length = 1; return 'got'; } });
         var error;
         try { f.apply(null, 1); } catch (e) { error = e.name; }
         [hole, f.apply(null, list), f.apply(null, { length: 2, 0: 'a' }), error].join('|');",
        "1,proto,3,3|got,,,3|a,,,2|TypeError",
    );
}

#[test]
fn an_applied_array_can_change_while_its_call_runs() {
    check(
        "var list = [1, { n: 2 }];
         function f(a, b) { list[0] = 9; list.length = 0; b.n++; return a + b.n; }
         [f.apply(null, list), list.length].join();",
        "4,0",
    );
}

#[test]
fn forwarded_arguments_follow_mapping_and_materialization() {
    check(
        "function f(a, b, c) { return [a, b, c, arguments.length].join(); }
         function rest(a, ...r) { return a + ':' + r.join(); }
         function mapped(a) { a = 'x'; return f.apply(this, arguments); }
         function strict(a) { 'use strict'; a = 'x'; return f.apply(this, arguments); }
         function made(a) { arguments[0] = 'w'; arguments.length = 1; return f.apply(this, arguments); }
         function toRest() { return rest.apply(this, arguments); }
         [mapped(1, 2), strict(1, 2), made(1, 2), toRest(1, 2, 3), mapped()].join('|');",
        "x,2,,2|1,2,,2|w,,,1|1:2,3|,,,0",
    );
}

/// Each source recurses through one form of indirect call until the frame
/// limit; the `RangeError` must be catchable and leave the caller usable.
#[test]
fn recursion_through_indirect_calls_ends_in_a_catchable_range_error() {
    for body in [
        "function f(n) { return again(n + 1); } var again = f.bind(null); again(0);",
        "function f(n) { return f.call(null, n + 1); } f(0);",
        "function f(n) { return f.apply(null, [n + 1]); } f(0);",
        "function f(n) { return f.apply(null, arguments); } f(0);",
        "function f(n) { return again.call(null, n + 1); } var again = f.bind(null); f(0);",
        "var o = { get x() { return o.x; } }; return o.x;",
        "var o = { set x(v) { o.x = v; } }; o.x = 1;",
    ] {
        let runtime = Runtime::with_options(RuntimeOptions {
            max_js_frames: 300,
            ..RuntimeOptions::default()
        })
        .expect("runtime options");
        let realm = runtime.create_realm();
        let source = format!(
            "(function () {{
                 function run(a, b) {{ {body} }}
                 var caught = [];
                 for (var i = 0; i < 2; i++) {{
                     try {{ run(i, 'x'); }} catch (e) {{ caught.push(e instanceof RangeError, i); }}
                 }}
                 return caught.join();
             }})()"
        );
        let result = realm.eval(&source).expect("caught");
        assert_eq!(result, Value::string("true,0,true,1".into()), "{body}");
    }
}

#[test]
fn a_getter_result_reaches_every_kind_of_destination() {
    check(
        "var o = { n: 0, get x() { return ++this.n; } };
         function plain() { let a; a = o.x; return a; }
         function captured() { let a = 0; const read = () => a; a = o.x; return read(); }
         function constant() { const c = 'c'; try { c = o.x; } catch (e) { return e.name + c; } }
         function early() { try { z = o.x; let z; } catch (e) { return e.name; } }
         function fused() { var k = 'x'; return o.x + 10 * o[k]; }
         [plain(), captured(), constant(), early(), fused(), plain()].join();",
        "1,2,TypeErrorc,ReferenceError,65,7",
    );
}

#[test]
fn an_assignment_through_a_setter_keeps_the_assigned_value() {
    check(
        "var o = { set x(v) { this.seen = v; return 'returned'; } };
         function use(o) { var k = 'x'; var a = (o.x = 1); var b = (o[k] = 2); o.x = 3; return [a, b, o.seen]; }
         var self = o; o = (o.x = 5);
         [use(self), o, use(self)].join();",
        "1,2,3,5,1,2,3",
    );
}

#[test]
fn cached_accessors_follow_changes_of_the_holder() {
    check(
        "var o = Object.create({ get x() { return 'a'; }, set x(v) { this.log += 'a' + v; } });
         o.log = '';
         function use() { o.x = 1; return o.x; }
         var out = [use(), use()];
         Object.setPrototypeOf(o, { get x() { return 'b'; }, set x(v) { this.log += 'b' + v; } });
         out.push(use());
         Object.defineProperty(o, 'x', { value: 'own', writable: true, configurable: true });
         out.push(use(), o.log);
         var once = { get x() { delete this.x; this.x = 'fixed'; return 'first'; } };
         function read() { return once.x; }
         out.push(read(), read());
         out.join();",
        "a,a,b,1,a1a1b1,first,fixed",
    );
}

#[test]
fn accessor_receivers_follow_the_accessors_strictness() {
    check(
        "Object.defineProperty(Number.prototype, 'loose',
             { get() { return typeof this; }, set(v) { v.push(typeof this); } });
         Object.defineProperty(Number.prototype, 'strict',
             { get() { 'use strict'; return typeof this; }, set(v) { 'use strict'; v.push(typeof this); } });
         var seen = [];
         (1).loose = seen; (1).strict = seen;
         [(1).loose, (1).strict, seen].join();",
        "object,number,object,number",
    );
}

#[test]
fn an_accessors_error_is_caught_where_the_property_was_used() {
    check(
        "var o = { get g() { throw 'g'; }, set s(v) { throw v; } };
         function run(i) {
             var log = [];
             try { log.push(o.g); } catch (e) { log.push(e); } finally { log.push('f'); }
             try { o.s = i; } catch (e) { log.push(e); }
             return log.join('');
         }
         [run(1), run(2)].join();",
        "gf1,gf2",
    );
}

#[test]
fn super_methods_follow_the_current_prototype_of_the_home_object() {
    // The receiver of the lookup itself is `this`, also for a method call;
    // QuickJS-NG passes the prototype there.
    check(
        "class A { constructor(v) { this.v = v; } m() { return 'A' + this.v; } }
         class C extends A { m() { return super.m(); } }
         var c = new C(1);
         var out = [c.m(), c.m()];
         Object.setPrototypeOf(C.prototype, { m() { return 'new' + this.v; } });
         out.push(c.m());
         Object.setPrototypeOf(C.prototype, { get m() { return () => 'got' + this.v; } });
         out.push(c.m(), c.m());
         Object.setPrototypeOf(C.prototype, new Proxy({}, { get(t, k, r) { return () => k + (r === c); } }));
         out.push(c.m());
         Object.setPrototypeOf(C.prototype, null);
         try { c.m(); } catch (e) { out.push(e.name); }
         out.join();",
        "A1,A1,new1,got1,got1,mtrue,TypeError",
    );
}

#[test]
fn super_bodies_keep_arguments_closures_and_unwinding() {
    check(
        "class A { m(...a) { return this.k + a.join(''); } get g() { return this.k; }
                   boom() { throw this.k; } }
         class B extends A {
             all() { return super.m.apply(this, arguments) + super.m(...arguments); }
             later(a) { const f = () => super.m(a++); f(); return f; }
             safe() { try { return super.boom(); } catch (e) { return super.g + e; } finally { this.k = 'z'; } }
             static make() { return super.toString === Function.prototype.toString; }
         }
         var b = new B(); b.k = 'k';
         [b.all(1, 2), b.later(3)(), b.safe(), b.k, B.make()].join();",
        "k12k12,k4,kk,z,true",
    );
}

#[test]
fn accessors_reached_from_leaf_functions_see_the_scripts_globals() {
    // `read` and `write` touch no global themselves, but their accessors do.
    check(
        "var calls = 0, last = 0;
         const step = 1;
         var o = {
             get g() { calls += step; return calls; },
             set s(v) { calls += v; last = calls; },
             get through() { return this.g; }
         };
         function read(o) { return o.g; }
         function nested(o) { return o.through; }
         function write(o, v) { o.s = v; }
         var out = 0;
         for (var i = 0; i < 40; i++) {
             out = read(o) + nested(o);
             write(o, 1);
             if (last !== calls) { throw 'stale'; }
         }
         [out, calls, last].join();",
        "237,120,120",
    );
}

#[test]
fn accessors_reached_from_leaf_functions_see_captured_variables() {
    check(
        "(function () {
             let calls = 0, bias = 0;
             const o = { get g() { bias++; return ++calls; }, set s(v) { bias = v; } };
             function read(o) { return o.g; }
             function write(o, v) { o.s = v; }
             function loop(n) {
                 let sum = 0;
                 for (let i = 0; i < n; i++) { read(o); sum += bias; write(o, i); sum += bias; }
                 return sum;
             }
             return [loop(40), calls, bias].join();
         })()",
        "1561,40,39",
    );
}

#[test]
fn private_members_check_their_brand_on_every_access() {
    check(
        "class P {
             #f; #m() { return 'm' + this.#f; }
             get #a() { return this.#f + 1; } set #a(v) { this.#f = v * 2; }
             constructor(f) { this.#f = f; }
             run(o) { var r = (o.#a = o.#f + 1); return [o.#m(), o.#a, r].join(':'); }
         }
         var p = new P(1), out = [];
         [p, p, {}, new P(5), p, new Proxy(p, {}), 1].forEach(function (o) {
             try { out.push(p.run(o)); } catch (e) { out.push(e.name); }
         });
         out.join();",
        "m4:5:2,m10:11:5,TypeError,m12:13:6,m22:23:11,TypeError,TypeError",
    );
}

#[test]
fn a_setters_error_keeps_the_target_of_the_assignment() {
    check(
        "var o = { set x(v) { throw v; } }, kept = 'kept', out = [];
         for (var i = 0; i < 4; i++) {
             try { kept = (o.x = i); } catch (e) { out.push(kept + e); }
         }
         out.join();",
        "kept0,kept1,kept2,kept3",
    );
}

#[test]
fn functions_of_another_realm_run_in_their_own() {
    let runtime = Runtime::new();
    let realm = runtime.main_realm();
    realm.install_test262_host();
    let result = realm.eval(
        "var other = __quickjsRustCreateRealm().global;
         var f = other.eval('(function f() { return this === globalThis ? \"theirs\" : typeof this; })');
         var bound = f.bind(undefined);
         var o = Object.defineProperty({}, 'g', { get: other.eval('(function () { return Object; })') });
         var out;
         function mine(o) { return o.g; }
         for (var i = 0; i < 4; i++) {
             out = [bound(), f.call(undefined), f.apply(null, []), Reflect.apply(f, 1, []),
                    other.Function.prototype.call.call(f), mine(o) === other.Object].join();
         }
         out;",
    );
    let expected = "theirs,theirs,theirs,object,theirs,true".to_owned();
    assert_eq!(result, Ok(Value::string(expected.into())));
}

#[test]
fn indirect_calls_work_inside_generators_and_async_functions() {
    check(
        "function add(a, b) { return this.v + a + b; }
         var o = { v: 1, get g() { return this.v; }, set s(x) { this.v = x; } }, seen = [];
         var bound = add.bind(o, 1);
         function* gen(n) {
             for (let i = 0; i < n; i++) {
                 o.s = i;
                 yield bound(i) + (yield o.g) + add.call(o, 1, 2) + add.apply(o, [i, i]);
             }
         }
         function* deep(g) { yield* { [Symbol.iterator]: gen.bind(null, 3) }; return bound(g); }
         var it = deep(5), r = it.next();
         while (!r.done) { seen.push(r.value); r = it.next(10); }
         seen.push(r.value);
         seen.join();",
        "0,14,1,20,2,26,8",
    );
}

#[test]
fn a_callee_replaced_while_it_runs_keeps_running() {
    check(
        "var log = [];
         var o = {
             get g() { Object.defineProperty(o, 'g', { get: () => 'second', configurable: true }); return 'first'; }
         };
         function read(o) { return o.g; }
         function swap(x) { bound = other; swap = null; return x + 'kept'; }
         function other() { return 'other'; }
         var bound = swap.bind(null, 'a');
         for (var i = 0; i < 3; i++) { log.push(read(o), bound()); }
         log.join();",
        "first,akept,second,other,second,other",
    );
}

#[test]
fn a_callee_released_by_its_accessor_keeps_its_code() {
    // The function in `read` calls nothing, so a frame borrows it from the
    // variable, which the getter overwrites. `new Function` leaves no other
    // owner of the code.
    check(
        "(function () {
             let read, armed = false, junk = [], out = [];
             const o = {
                 get g() {
                     if (armed) { read = null; for (let i = 0; i < 20; i++) { junk.push([i, { i }]); } }
                     return 1;
                 },
                 get boom() { if (armed) { read = null; throw 'boom'; } return 0; }
             };
             function run(p) { return read(p); }
             function wide(p) { return read(p, 1, 2, 3); }
             for (var i = 0; i < 20; i++) {
                 for (const call of [run, wide]) {
                     read = new Function('o', 'var a = o.g; var b = o.g; return a + b + o.g + ' + i);
                     armed = false; call(o); call(o); call(o); armed = true;
                     out.push(call(o));
                 }
                 read = new Function('o', 'var a = o.boom; return a + ' + i);
                 armed = false; run(o); run(o); run(o); armed = true;
                 try { run(o); } catch (e) { out.push(e === 'boom' ? 0 : e); }
             }
             return String(out.reduce((a, b) => a + b));
         })()",
        "500",
    );
}

#[test]
fn bound_native_targets_preserve_bound_receiver_and_leading_arguments() {
    check(
        "(function () {
             const tag = Object.prototype.toString.bind([]);
             const slice1 = String.prototype.slice.bind('hello', 1);
             const sliceNested = slice1.bind('ignored', 4);
             const hasOwn = Object.prototype.hasOwnProperty.bind({ a: 1 });
             const callAbs = Function.prototype.call.bind(Math.abs);
             const max5 = Math.max.bind(null, 5);
             let out = [];
             for (let i = 0; i < 4; i++) {
                 out.push([
                     tag(),
                     slice1(4),
                     sliceNested(),
                     hasOwn('a'),
                     hasOwn('b'),
                     callAbs(null, -7),
                     max5(i),
                 ].join(':'));
             }
             return out.join('|');
         })()",
        "[object Array]:ell:ell:true:false:7:5|[object Array]:ell:ell:true:false:7:5|[object Array]:ell:ell:true:false:7:5|[object Array]:ell:ell:true:false:7:5",
    );
}

#[test]
fn native_iteration_callbacks_compose_with_in_segment_indirect_calls_and_exotic_privates() {
    check(
        "(function () {
             function make(n) {
                 return {
                     _v: n,
                     get g() { return this._v * 2; },
                     set s(v) { this._v = v; },
                 };
             }
             const add = (a, b) => a + b;
             const addTen = add.bind(null, 10);
             const items = [make(1), make(2), make(3), make(4)];
             items.forEach(x => { x.s = addTen(x.g); });
             const mapped = items.map(x => x.g);

             class ExoticPrivate extends Array {
                 #tag;
                 constructor(t, ...xs) { super(...xs); this.#tag = t; }
                 bump(d) { this.#tag += d; return this.#tag; }
             }
             const ea = new ExoticPrivate(5, 1, 2);
             const bumped = [1, 2, 3].map(d => ea.bump(d));
             return mapped.join(',') + '|' + bumped.join(',');
         })()",
        "24,28,32,36|6,8,11",
    );
}

#[test]
fn an_interrupt_stops_recursion_and_loops_through_every_indirect_form() {
    let runtime = Runtime::new();
    let realm = runtime.main_realm();
    for source in [
        "var f = function () { return b(); }, b = f.bind(null); for (;;) { try { b(); } catch (e) {} }",
        "function c() { return c.call(null); } for (;;) { try { c(); } catch (e) {} }",
        "function a() { return a.apply(this, arguments); } for (;;) { try { a(1); } catch (e) {} }",
        "var o = { get g() { return this.g; } }; for (;;) { try { o.g; } catch (e) {} }",
        "var o = { set s(v) { this.s = v; } }; for (;;) { try { o.s = 1; } catch (e) {} }",
    ] {
        let mut polls = 0;
        runtime.set_interrupt_handler(Some(Box::new(move || {
            polls += 1;
            polls >= 500
        })));
        let error = realm
            .eval(source)
            .expect_err("the handler stops the script");
        assert_eq!(error.message, "InternalError: interrupted", "{source}");
    }
    runtime.set_interrupt_handler(None);
    assert_eq!(realm.eval("40 + 2"), Ok(Value::number(42.0)));
}
