//! Handler choice, finalizer order and cleanup when the live handlers are
//! derived from the program counter instead of a run-time stack. Each case sits
//! at a boundary a position-based table could get wrong: the instruction just
//! before or after a region, a resumed `yield`, code after `ExitTry` that still
//! lies below the region's end, and a frame that keeps running after a caught
//! callee failure.
use crate::{Value, eval};

fn expect(source: &str, expected: &str) {
    assert_eq!(eval(source), Ok(Value::string(expected.to_owned().into())));
}

#[test]
fn a_throw_at_a_boundary_instruction_is_not_claimed_by_the_adjacent_region() {
    expect(
        "function* gen() { yield 1; try { yield 2; } catch (e) { return 'caught:' + e; } }
             var it = gen(); it.next();
             var seen; try { it.throw('at-1'); } catch (e) { seen = 'outer:' + e; }
             function* tail() { try { yield 1; } catch (e) { return 'caught:' + e; } }
             var t = tail(); t.next();
             seen + '|' + JSON.stringify(t.throw('x'));",
        r#"outer:at-1|{"value":"caught:x","done":true}"#,
    );
}

#[test]
fn a_resumed_return_runs_the_finalizers_of_the_yield_position() {
    expect(
        "var log = [];
             function* g() { try { yield 1; } finally { log.push('f'); } }
             var it = g(); it.next(); it.return(5);
             function* h() { try { yield 1; return 9; } finally { yield 2; } }
             var i2 = h();
             log.join() + '|' + JSON.stringify([i2.next(), i2.return(7), i2.next(), i2.next()]);",
        r#"f|[{"value":1,"done":false},{"value":2,"done":false},{"value":7,"done":true},{"done":true}]"#,
    );
}

#[test]
fn iterator_close_after_a_closed_region_runs_once_and_is_not_rerouted() {
    expect(
        "var closes = 0;
             var iter = { [Symbol.iterator]() { return this; },
               next() { return { value: 1, done: false }; },
               return() { closes++; throw new Error('close-err'); } };
             var r = [];
             try { const [a] = iter; } catch (e) { r.push(closes + ':' + e.message); }
             closes = 0;
             try { const [a = (() => { throw new Error('orig'); })()] = iter; }
             catch (e) { r.push(closes + ':' + e.message); }
             closes = 0;
             try { for (const x of iter) throw new Error('body-boom'); }
             catch (e) { r.push(closes + ':' + e.message); }
             r.join('|');",
        "1:close-err|1:close-err|1:body-boom",
    );
}

#[test]
fn return_inside_for_of_closes_the_iterator() {
    expect(
        "var closed = false;
             var it = { [Symbol.iterator]() { return this; },
               next() { return { value: 1, done: false }; },
               return() { closed = true; return { done: true }; } };
             (function () { for (const x of it) return x; })();
             String(closed);",
        "true",
    );
}

#[test]
fn finalizer_completions_override_in_innermost_first_order() {
    expect(
        "var o = [];
             function nested() { try { return 1; } finally { try {} finally {} return 2; } }
             function thrower() { try { return 1; } finally { throw 'x'; } }
             var v; try { thrower(); } catch (e) { v = e; }
             try { try { throw 'a'; } finally { o.push('f1'); } }
             catch (e) { o.push('c' + e); } finally { o.push('f2'); }
             outer: for (var i = 0; i < 3; i++) {
               try { try { if (i == 1) break outer; o.push('a' + i); } finally { o.push('f' + i); } }
               catch (e) { o.push('c'); } }
             for (var j = 0; j < 3; j++) { try { if (j == 1) continue; o.push(j); } finally { o.push('F'); } }
             nested() + v + '|' + o.join();",
        "2x|f1,ca,f2,a0,f0,f1,0,F,F,2,F",
    );
}

#[test]
fn a_using_scope_disposes_on_normal_exit_inside_a_region() {
    expect(
        "function f() { { using r = { [Symbol.dispose]() { throw new Error('dispose'); } }; } }
             var m; try { f(); } catch (e) { m = e.message; }
             m;",
        "dispose",
    );
}

#[test]
fn catch_bindings_are_fresh_per_entry_and_cleared_on_exit() {
    expect(
        "var fs = [];
             for (var i = 0; i < 3; i++) { try { throw i; } catch (e) { fs.push(() => e); } }
             fs.map(f => f()).join();",
        "0,1,2",
    );
    expect(
        "var out;
             try { for (let i = 0; i < 2; i++) {
               try { throw i === 0 ? [10, 20] : [undefined, 30]; }
               catch ([a = b, b]) { if (i === 1) out = 'read:' + a; } } }
             catch (e) { out = e.name; }
             out;",
        "ReferenceError",
    );
}

#[test]
fn a_finalizer_sees_uninitialized_lexicals_of_a_skipped_case() {
    expect(
        "function f(k, boom) { switch (k) { case 0: let x = 1;
               case 1: try { if (boom) throw 1; } finally { if (k === 1) return x; } } }
             var n; try { f(1, true); } catch (e) { n = e.name; }
             n;",
        "ReferenceError",
    );
}

#[test]
fn a_frame_resumes_after_a_caught_failure_in_its_callee_with_its_locals_intact() {
    // The callee's closure captures `frz`, so the caller keeps its cells inline
    // and its initialized-binding mask must survive the callee's unwind.
    expect(
        "y = 1;
             function s() {
               let ft = false;
               let frz = Object.freeze({ x: 1 });
               try { (function () { 'use strict'; frz.x = 2; })(); }
               catch (e) { ft = e instanceof TypeError; }
               return ft;
             }
             String(s());",
        "true",
    );
}

#[test]
fn a_popped_derived_constructor_failure_is_claimed_by_the_call_site_region() {
    expect(
        "class B {} class D extends B { constructor() { super(); return 1; } }
             function f() { try { new D(); } catch (e) { return e.name; } }
             f();",
        "TypeError",
    );
}

#[test]
fn fusing_stable_sibling_calls_keeps_regions_on_their_instructions() {
    // The parent rewrites `child` after it was lowered and drops one instruction
    // per fused call, so every region below one moves.
    expect(
        "function outer() {
               function h(a, b, c) { return a; }
               function child(x) {
                 h(x + 1); h(x + 2, x); h(x + 3); h(x + 4); h(x + 5);
                 var r = '';
                 try { h(x + 1); r += 't'; null.foo; r += 'bad'; } catch (e) { r += 'c'; h(x + 1); }
                 h(x + 6); h(x + 7);
                 try { h(x + 1); return r; } finally { r += 'z'; h(x); }
               }
               function outside(x) {
                 h(x + 1); h(x + 2, x); h(x + 3);
                 try { h(1); } catch (e) { return 'wrong'; }
                 null.foo;
               }
               var m; try { m = outside(1); } catch (e) { m = e.name; }
               return child(1) + child(2) + m;
             }
             outer();",
        "tctcTypeError",
    );
}

#[test]
fn abrupt_exits_leave_fresh_bindings_for_the_next_entry() {
    // No exit clears anything, so each entry must: a closure of an earlier
    // iteration keeps its own cell and a read before the declaration is a TDZ
    // error even though the slot still holds the previous iteration's value.
    expect(
        "function f(mode) {
               var fs = [], log = [];
               for (var i = 0; i < 3; i++) {
                 try {
                   if (i === 2) try { log.push(late); } catch (e) { log.push(e.name); }
                   let late = i, kept = i * 10;
                   fs.push(() => kept);
                   if (mode === 0) continue;
                   if (mode === 1) throw i;
                 } catch (e) {
                   fs.push(() => 'e' + e);
                   if (i === 1) continue;
                   e = 'w' + e;
                 }
               }
               return fs.map(g => g()).join() + ':' + log.join();
             }
             f(0) + '|' + f(1);",
        "0,10,20:ReferenceError|0,ew0,10,e1,20,ew2:ReferenceError",
    );
    expect(
        "function* g() { for (var i = 0; ; i++) { try { throw i; } catch (e) { yield () => e; continue; } } }
             var it = g(), a = it.next().value, b = it.next().value; it.return();
             a() + ',' + b();",
        "0,1",
    );
}
