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
