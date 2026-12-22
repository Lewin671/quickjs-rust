//! Calls that reach a JS function through a bound function, `call`/`apply`,
//! an accessor or `super`, and run it on an ordinary frame of the same VM.
use crate::{Value, eval};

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
         function deep(n) { return again(n + 1); }
         var again = deep.bind(null);
         try { log.push(g(0)); g(2); } catch (e) { log.push('caught' + e); }
         try { again(0); } catch (e) { log.push(e instanceof RangeError); }
         log.push(g(0));
         log.join();",
        "0,10,2,caught12,true,0,10",
    );
}
