//! Region-owned cleanup preserves lexical visibility and eager disposal.
use crate::{Value, eval};
fn text(s: &str) -> Value {
    Value::string(s.to_owned().into())
}

#[test]
fn with_exits_follow_inner_finalizers_for_all_abrupt_completions() {
    assert_eq!(
        eval(include_str!(
            "../../../../tests/fixtures/compare-qjs/with-abrupt-finalizer-scope.js"
        )),
        Ok(text("w/1/w/g/b0/b1/z/2"))
    );
}

#[test]
fn labeled_using_loop_exits_dispose_before_the_target_runs() {
    assert_eq!(
        eval(include_str!(
            "../../../../tests/fixtures/compare-qjs/for-using-labeled-cleanup.js"
        )),
        Ok(text("d1,after1,dy0,dy1,after2,dz,mid,end,1000"))
    );
}

#[test]
fn repeated_using_loop_exits_leave_no_deferred_resources() {
    assert_eq!(
        eval(
            "function f(n){var disposed=0;outer:for(var i=0;i<n;i++){for(using x={[Symbol.dispose](){disposed++;}};;){continue outer;}}var before=disposed;return before+':'+disposed;}f(100000);"
        ),
        Ok(text("100000:100000"))
    );
}

/// Statements leave nothing on the operand stack, so every region exit --
/// normal, break, a finally's break overriding another, `with` and `using`
/// scopes -- leaves at the depth it entered with. Debug builds assert that
/// depth at each `ExitTry` and at each region an abrupt jump leaves.
#[test]
fn region_exits_leave_the_operand_stack_at_its_entry_depth() {
    assert_eq!(
        eval(include_str!(
            "../../../../tests/fixtures/compare-qjs/for-using-exit-stack-balance.js"
        )),
        Ok(text("1000,2000,4000,1001,6000"))
    );
}

#[test]
fn suspended_with_finalizers_keep_their_object_until_completion() {
    assert_eq!(
        eval(
            "function* g(){with({x:'w'}){try{return yield 0;}finally{yield x;}}}var q=g();q.next().value+':'+q.next(9).value+':'+q.next().value;"
        ),
        Ok(text("0:w:9"))
    );
    let crate::ValueOwned::Array(log) = (eval("var log=[];async function f(){with({x:'w'}){try{return 1;}finally{await 0;log.push(x);}}}f().then(v=>log.push(v));log;").unwrap()).into_owned() else { panic!("expected array") };
    assert_eq!(log.to_vec(), vec![text("w"), Value::number(1.0)]);
}

/// Every entry to a catch clause creates fresh parameter bindings, so a
/// default that reads a later name is in its temporal dead zone even when an
/// earlier iteration initialized that name.
#[test]
fn catch_pattern_bindings_are_uninitialized_on_every_entry() {
    let source = "let out = []; \
        for (let i = 0; i < 2; i++) { \
          try { \
            try { throw i === 0 ? [10, 20] : [undefined, 30]; } \
            catch ([a = b, b]) { out.push(a + ':' + b); } \
          } catch (e) { out.push(e.name); } \
        } \
        out.join();";
    assert_eq!(
        eval(source),
        Ok(Value::string("10:20,ReferenceError".into()))
    );
}

#[test]
fn an_unwind_keeps_arguments_beyond_the_declared_parameters() {
    let source = "function c(a) { try { throw 1; } catch (e) { return arguments[2] + ':' + arguments.length; } } \
         function r(a) { try { return 1; } finally { return arguments[1]; } } \
         function j(a) { for (;;) { try { break; } finally {} } return arguments[1]; } \
         [c(7, 8, 9), r(7, 8), j(7, 8)].join();";
    assert_eq!(eval(source), Ok(text("9:3,8,8")));
}
