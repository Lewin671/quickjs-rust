use crate::{Value, bytecode, eval};
use qjs_parser::parse_module;

fn eval_log(source: &str) -> String {
    match eval(source)
        .expect("disposable stack evaluation should succeed")
        .into_owned()
    {
        crate::ValueOwned::Array(array) => array
            .to_vec()
            .into_iter()
            .map(|value| match value.into_owned() {
                crate::ValueOwned::String(text) => text.to_string(),
                crate::ValueOwned::Number(number) => number.to_string(),
                crate::ValueOwned::Boolean(flag) => flag.to_string(),
                crate::ValueOwned::Undefined => "undefined".to_owned(),
                other => {
                    let other = other.into_value();
                    format!("{other:?}")
                }
            })
            .collect::<Vec<_>>()
            .join(","),
        other => {
            let other = other.into_value();
            panic!("expected an array log, got {other:?}")
        }
    }
}

#[test]
fn disposable_stack_constructor_and_prototype_surface() {
    assert_eq!(
        eval("typeof DisposableStack;"),
        Ok(Value::string("function".to_owned().into()))
    );
    assert_eq!(eval("DisposableStack.length;"), Ok(Value::number(0.0)));
    assert_eq!(
        eval("DisposableStack.prototype.constructor === DisposableStack;"),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval("Object.getPrototypeOf(DisposableStack.prototype) === Object.prototype;"),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval("Object.prototype.toString.call(new DisposableStack());"),
        Ok(Value::string("[object DisposableStack]".to_owned().into()))
    );
    assert!(eval("DisposableStack();").is_err());
}

#[test]
fn disposable_stack_surface_descriptors_match_spec() {
    assert_eq!(
        eval(
            "let d = Object.getOwnPropertyDescriptor(DisposableStack, 'prototype'); \
             d.writable + ':' + d.enumerable + ':' + d.configurable;"
        ),
        Ok(Value::string("false:false:false".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let d = Object.getOwnPropertyDescriptor(DisposableStack.prototype, 'constructor'); \
             (d.value === DisposableStack) + ':' + d.writable + ':' + d.enumerable + ':' + d.configurable;"
        ),
        Ok(Value::string("true:true:false:true".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let d = Object.getOwnPropertyDescriptor(DisposableStack.prototype, Symbol.toStringTag); \
             d.value + ':' + d.writable + ':' + d.enumerable + ':' + d.configurable;"
        ),
        Ok(Value::string(
            "DisposableStack:false:false:true".to_owned().into()
        ))
    );
    assert_eq!(
        eval(
            "let d = Object.getOwnPropertyDescriptor(DisposableStack.prototype, Symbol.dispose); \
             (d.value === DisposableStack.prototype.dispose) + ':' + d.writable + ':' + d.enumerable + ':' + d.configurable;"
        ),
        Ok(Value::string("true:true:false:true".to_owned().into()))
    );
}

#[test]
fn disposable_stack_empty_dispose_marks_receiver() {
    assert_eq!(
        eval(
            "let stack = new DisposableStack(); \
             let before = stack.disposed; \
             stack.dispose(); \
             before + ':' + stack.disposed;"
        ),
        Ok(Value::string("false:true".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let d = Object.getOwnPropertyDescriptor(DisposableStack.prototype, 'disposed'); typeof d.get + ':' + d.get.name + ':' + d.get.length + ':' + d.enumerable + ':' + d.configurable;"
        ),
        Ok(Value::string(
            "function:get disposed:0:false:true".to_owned().into()
        ))
    );
    assert!(eval("let get = Object.getOwnPropertyDescriptor(DisposableStack.prototype, 'disposed').get; get.call([]);").is_err());
    assert!(eval("DisposableStack.prototype.dispose.call({});").is_err());
    assert!(eval("DisposableStack.prototype.dispose.call(new AsyncDisposableStack());").is_err());
}

#[test]
fn disposable_stack_disposes_resources_in_reverse_order() {
    assert_eq!(
        eval(
            "let stack = new DisposableStack(); \
             let order = []; \
             let resource = { [Symbol.dispose]() { order.push('use'); } }; \
             stack.use(resource); \
             stack.adopt('value', value => order.push('adopt:' + value)); \
             stack.defer(() => order.push('defer')); \
             stack.dispose(); \
             order.join(',') + ':' + stack.disposed;"
        ),
        Ok(Value::string(
            "defer,adopt:value,use:true".to_owned().into()
        ))
    );
}

#[test]
fn disposable_stack_dispose_is_not_reentrant_after_disposed() {
    assert_eq!(
        eval(
            "let stack = new DisposableStack(); \
             let count = 0; \
             stack.defer(() => count++); \
             stack.dispose(); \
             stack.dispose(); \
             count;"
        ),
        Ok(Value::number(1.0))
    );
    assert!(
        eval("let stack = new DisposableStack(); stack.dispose(); stack.defer(() => {});").is_err()
    );
}

#[test]
fn disposable_stack_dispose_error_completion_matches_sync_disposal() {
    assert_eq!(
        eval(
            "class MyError extends Error {} \
             let err = new MyError(); \
             let stack = new DisposableStack(); \
             stack.defer(() => { throw err; }); \
             try { stack.dispose(); 'no throw'; } catch (e) { e === err; }"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(
            "class MyError extends Error {} \
             let error1 = new MyError(); \
             let error2 = new MyError(); \
             let error3 = new MyError(); \
             let stack = new DisposableStack(); \
             stack.defer(() => { throw error1; }); \
             stack.defer(() => { throw error2; }); \
             stack.defer(() => { throw error3; }); \
             try { stack.dispose(); 'no throw'; } \
             catch (e) { \
               (e instanceof SuppressedError) + ':' + \
               (e.error === error1) + ':' + \
               (e.suppressed instanceof SuppressedError) + ':' + \
               (e.suppressed.error === error2) + ':' + \
               (e.suppressed.suppressed === error3); \
             }"
        ),
        Ok(Value::string("true:true:true:true:true".to_owned().into()))
    );
}

#[test]
fn disposable_stack_move_transfers_resources_and_disposes_source() {
    assert_eq!(
        eval(
            "let source = new DisposableStack(); \
             let order = []; \
             source.defer(() => order.push('first')); \
             source.defer(() => order.push('second')); \
             let moved = source.move(); \
             let before = order.join(',') + ':' + source.disposed + ':' + moved.disposed; \
             moved.dispose(); \
             before + ':' + order.join(',');"
        ),
        Ok(Value::string(":true:false:second,first".to_owned().into()))
    );
    assert!(eval("let stack = new DisposableStack(); stack.dispose(); stack.move();").is_err());
    assert!(eval("DisposableStack.prototype.move.call({});").is_err());
}

#[test]
fn disposable_stack_move_surface_and_subclassing() {
    assert_eq!(
        eval(
            "let d = Object.getOwnPropertyDescriptor(DisposableStack.prototype, 'move'); \
             typeof d.value + ':' + d.value.name + ':' + d.value.length + ':' + d.writable + ':' + d.enumerable + ':' + d.configurable;"
        ),
        Ok(Value::string(
            "function:move:0:true:false:true".to_owned().into()
        ))
    );
    assert_eq!(
        eval(
            "class MyDisposableStack extends DisposableStack {} \
             let source = new MyDisposableStack(); \
             let moved = source.move(); \
             (moved !== source) + ':' + \
             (moved instanceof DisposableStack) + ':' + \
             (moved instanceof MyDisposableStack);"
        ),
        Ok(Value::string("true:true:false".to_owned().into()))
    );
}

#[test]
fn async_disposable_stack_move_transfers_resources_and_disposes_source() {
    assert_eq!(
        eval_log(
            "let source = new AsyncDisposableStack(); \
             let order = []; \
             let log = []; \
             source.defer(() => order.push('first')); \
             source.defer(() => order.push('second')); \
             let moved = source.move(); \
             let before = order.join(',') + ':' + source.disposed + ':' + moved.disposed; \
             moved.disposeAsync().then(() => { log.push(before); log.push(order.join(',')); }); \
             log;"
        ),
        ":true:false,second,first"
    );
    assert!(
        eval("let stack = new AsyncDisposableStack(); stack.disposeAsync(); stack.move();")
            .is_err()
    );
    assert!(eval("AsyncDisposableStack.prototype.move.call({});").is_err());
}

#[test]
fn async_disposable_stack_move_surface_and_subclassing() {
    assert_eq!(
        eval(
            "let d = Object.getOwnPropertyDescriptor(AsyncDisposableStack.prototype, 'move'); \
             typeof d.value + ':' + d.value.name + ':' + d.value.length + ':' + d.writable + ':' + d.enumerable + ':' + d.configurable;"
        ),
        Ok(Value::string(
            "function:move:0:true:false:true".to_owned().into()
        ))
    );
    assert_eq!(
        eval(
            "class MyAsyncDisposableStack extends AsyncDisposableStack {} \
             let source = new MyAsyncDisposableStack(); \
             let moved = source.move(); \
             (moved !== source) + ':' + \
             (moved instanceof AsyncDisposableStack) + ':' + \
             (moved instanceof MyAsyncDisposableStack);"
        ),
        Ok(Value::string("true:true:false".to_owned().into()))
    );
}

#[test]
fn async_disposable_stack_adopt_and_use_register_resources() {
    assert_eq!(
        eval(
            "let log = []; \
             let stack = new AsyncDisposableStack(); \
             let order = []; \
             let asyncResource = { [Symbol.asyncDispose]() { order.push('async-use'); } }; \
             let syncResource = { [Symbol.dispose]() { order.push('sync-use'); } }; \
             let adopted = {}; \
             let adoptResult = stack.adopt(adopted, value => order.push(value === adopted ? 'adopt' : 'wrong')); \
             let asyncResult = stack.use(asyncResource); \
             let syncResult = stack.use(syncResource); \
             let nullResult = stack.use(null); \
             (adoptResult === adopted) + ':' + \
               (asyncResult === asyncResource) + ':' + \
               (syncResult === syncResource) + ':' + \
               (nullResult === null);"
        ),
        Ok(Value::string("true:true:true:true".to_owned().into()))
    );
}

#[test]
fn async_disposable_stack_adopt_and_use_surface_and_errors() {
    assert_eq!(
        eval(
            "let adopt = Object.getOwnPropertyDescriptor(AsyncDisposableStack.prototype, 'adopt'); \
             let use = Object.getOwnPropertyDescriptor(AsyncDisposableStack.prototype, 'use'); \
             adopt.value.name + ':' + adopt.value.length + ':' + adopt.writable + ':' + adopt.enumerable + ':' + adopt.configurable + ';' + \
             use.value.name + ':' + use.value.length + ':' + use.writable + ':' + use.enumerable + ':' + use.configurable;"
        ),
        Ok(Value::string(
            "adopt:2:true:false:true;use:1:true:false:true"
                .to_owned()
                .into()
        ))
    );
    assert!(
        eval("let stack = new AsyncDisposableStack(); stack.disposeAsync(); stack.adopt(null, () => {});")
            .is_err()
    );
    assert!(
        eval("let stack = new AsyncDisposableStack(); stack.disposeAsync(); stack.use({ [Symbol.dispose]() {} });")
            .is_err()
    );
    assert!(eval("AsyncDisposableStack.prototype.adopt.call({}, null, () => {});").is_err());
    assert!(eval("AsyncDisposableStack.prototype.use.call({}, null);").is_err());
    assert!(eval("new AsyncDisposableStack().adopt(null, null);").is_err());
    assert!(eval("new AsyncDisposableStack().use({});").is_err());
}

#[test]
fn async_disposable_stack_dispose_async_rejects_in_returned_promise() {
    assert_eq!(
        eval_log(
            "let log = []; \
             AsyncDisposableStack.prototype.disposeAsync.call({}).then( \
               () => log.push('fulfilled'), \
               error => log.push(error instanceof TypeError)); \
             log;"
        ),
        "true"
    );
    assert_eq!(
        eval_log(
            "class MyError extends Error {} \
             let error = new MyError(); \
             let stack = new AsyncDisposableStack(); \
             stack.defer(async function () { throw error; }); \
             let log = []; \
             stack.disposeAsync().then( \
               () => log.push('fulfilled'), \
               reason => log.push(reason === error)); \
             log;"
        ),
        "true"
    );
}

#[test]
fn using_declaration_disposes_at_block_exit() {
    // Resources are disposed LIFO when the block completes normally.
    assert_eq!(
        eval(
            "let log = []; \
             { using a = { [Symbol.dispose]() { log.push('a'); } }; \
               using b = { [Symbol.dispose]() { log.push('b'); } }; \
               log.push('body'); } \
             log.join(',');"
        ),
        Ok(Value::string("body,b,a".to_owned().into()))
    );
}

#[test]
fn using_declaration_disposes_on_abrupt_completion() {
    // Disposal runs on throw, then the error propagates.
    assert_eq!(
        eval(
            "let log = []; \
             try { { using x = { [Symbol.dispose]() { log.push('d'); } }; \
                     throw new Error('boom'); } } \
             catch (e) { log.push('caught'); } \
             log.join(',');"
        ),
        Ok(Value::string("d,caught".to_owned().into()))
    );
    // And on return from a function.
    assert_eq!(
        eval(
            "let log = []; \
             function f() { { using x = { [Symbol.dispose]() { log.push('d'); } }; \
                             return 7; } } \
             f() + ':' + log.join(',');"
        ),
        Ok(Value::string("7:d".to_owned().into()))
    );
}

#[test]
fn using_declaration_rejects_non_disposable_initializers() {
    // null/undefined are allowed (no-op); other non-disposables throw a
    // TypeError when the declaration is evaluated.
    assert_eq!(
        eval("{ using x = null; using y = undefined; } 'ok';"),
        Ok(Value::string("ok".to_owned().into()))
    );
    assert!(eval("{ using x = {}; }").is_err());
    assert!(eval("{ using x = 5; }").is_err());
}

#[test]
fn using_declaration_has_empty_block_completion() {
    assert_eq!(eval("{ using x = null; }"), Ok(Value::undefined()));
    assert_eq!(eval("4; { using x = null; }"), Ok(Value::number(4.0)));
    assert_eq!(eval("5; { 6; using x = null; }"), Ok(Value::number(6.0)));
}

#[test]
fn await_using_block_registers_async_disposables() {
    assert_eq!(
        eval_log(
            "let log = []; \
             async function f() { \
               let asyncResource = { \
                 [Symbol.asyncDispose]() { log.push('async'); }, \
                 [Symbol.dispose]() { log.push('sync-unreached'); } \
               }; \
               let fallback = { \
                 [Symbol.asyncDispose]: null, \
                 [Symbol.dispose]() { log.push('fallback'); } \
               }; \
               { await using a = asyncResource; await using b = fallback; await using c = null; } \
               log.push('after'); \
             } \
             f(); log;"
        ),
        "fallback,async,after"
    );
}

#[test]
fn await_using_awaits_each_dispose_before_the_next_and_chains_errors() {
    let prelude = "let log = []; \
         function fmt(e) { return e && e.constructor === SuppressedError \
           ? 'S(' + fmt(e.error) + ',' + fmt(e.suppressed) + ')' : String(e); } \
         function A(n, t) { return { async [Symbol.asyncDispose]() { \
           log.push(n + '1'); await null; log.push(n + '2'); if (t) throw 'E' + n; } }; } \
         function run(f) { f().then(v => log.push('ok:' + v), e => log.push('err:' + fmt(e))); } ";
    // Each async dispose finishes before the next starts; every rejection
    // is kept, the later one suppressing the earlier.
    assert_eq!(
        eval_log(&format!(
            "{prelude} run(async function () {{ await using a = A('a', 1), b = A('b', 1); }}); log;"
        )),
        "b1,b2,a1,a2,err:S(Ea,Eb)"
    );
    // A rejection overrides a pending return and suppresses a body throw.
    assert_eq!(
        eval_log(&format!(
            "{prelude} run(async function () {{ await using a = A('a', 1), b = A('b'); return 1; }}); \
             run(async function () {{ await using a = A('c', 1); throw 'body'; }}); log;"
        )),
        "b1,c1,b2,c2,a1,a2,err:S(Ec,body),err:Ea"
    );
    // A skipped `await using null` awaits before a later sync dispose runs,
    // and a `Symbol.dispose` fallback throw surfaces after its await.
    assert_eq!(
        eval_log(&format!(
            "{prelude} run(async function () {{ \
               {{ using s = {{ [Symbol.dispose]() {{ log.push('s'); }} }}; await using n = null; }} \
               await using f = {{ [Symbol.dispose]() {{ log.push('f'); throw 'Ef'; }} }}, a = A('a', 1); \
             }}); \
             Promise.resolve().then(() => log.push('t0')).then(() => log.push('t1')); log;"
        )),
        "s,a1,t0,a2,t1,f,err:S(Ef,Ea)"
    );
    // With nothing skipped, a sync dispose owes no await, so the following
    // async dispose starts in the same job: DisposeResources awaits before a
    // sync-dispose resource only when needsAwait is set. Node agrees; NG
    // defers `a1`.
    assert_eq!(
        eval_log(&format!(
            "{prelude} (async function () {{ await using a = A('a'); \
               using s = {{ [Symbol.dispose]() {{ log.push('s'); }} }}; }})(); \
             log.push('sync'); log;"
        )),
        "s,a1,sync,a2"
    );
}

#[test]
fn await_using_null_disposal_suspends_async_function() {
    assert_eq!(
        eval_log(
            "let log = []; \
             async function f() { \
               log.push('start'); \
               { await using _ = null; log.push('inside'); } \
               log.push('after'); \
             } \
             f(); \
             log.push('sync'); \
             Promise.resolve().then(() => log.push('then')); \
             log;"
        ),
        "start,inside,sync,after,then"
    );
    assert_eq!(
        eval_log(
            "let log = []; \
             let same = true; \
             async function f() { \
               { await using _ = null; } \
               log.push(same); \
             } \
             let p = f(); \
             same = false; \
             p.then(() => log.push('done')); \
             log;"
        ),
        "false,done"
    );
    assert_eq!(
        eval_log(
            "let log = []; \
             async function outer() { \
               let same = true; \
               let observed; \
               async function f() { \
                 { await using _ = null; } \
                 observed = same; \
               } \
               let p = f(); \
               same = false; \
               await p; \
               log.push(observed); \
             } \
             outer(); log;"
        ),
        "false"
    );
    assert_eq!(
        eval_log(
            "let log = []; \
             function asyncTest(testFunc) { testFunc().then(() => log.push('done'), e => log.push('fail')); } \
             asyncTest(async function () { \
               var isRunningInSameMicrotask = true; \
               var wasRunningInSameMicrotask = true; \
               async function f() { \
                 { \
                   await using _ = null; \
                 } \
                 wasRunningInSameMicrotask = isRunningInSameMicrotask; \
               } \
               var p = f(); \
               isRunningInSameMicrotask = false; \
               await p; \
               log.push(wasRunningInSameMicrotask); \
             }); \
             log;"
        ),
        "false,done"
    );
}

#[test]
fn unevaluated_await_using_does_not_suspend_async_function() {
    assert_eq!(
        eval_log(
            "let log = []; \
             function asyncTest(testFunc) { testFunc().then(() => log.push('done'), e => log.push('fail')); } \
             asyncTest(async function () { \
               var breakEarly = true; \
               var same = true; \
               var observed = false; \
               async function f() { \
                 outer: { \
                   if (breakEarly) break outer; \
                   await using _ = null; \
                 } \
                 observed = same; \
               } \
               var p = f(); \
               same = false; \
               await p; \
               log.push(observed); \
             }); \
             log;"
        ),
        "true,done"
    );
}

#[test]
fn await_using_rejected_async_disposer_throws_reason() {
    assert_eq!(
        eval_log(
            "class MyError extends Error {} \
             let reason = new MyError(); \
             let log = []; \
             async function f() { \
               try { \
                 await using _ = { [Symbol.asyncDispose]() { return Promise.reject(reason); } }; \
               } catch (e) { \
                 log.push(e === reason); \
               } \
             } \
             f(); log;"
        ),
        "true"
    );
}

#[test]
fn await_using_multiple_rejections_chain_suppressed_error() {
    assert_eq!(
        eval_log(
            "class MyError extends Error {} \
             let error1 = new MyError(); \
             let error2 = new MyError(); \
             let error3 = new MyError(); \
             let log = []; \
             async function f() { \
               try { \
                 await using _1 = { [Symbol.asyncDispose]() { return Promise.reject(error1); } }; \
                 await using _2 = { [Symbol.asyncDispose]() { return Promise.reject(error2); } }; \
                 throw error3; \
               } catch (e) { \
                 log.push((e instanceof SuppressedError) + ':' + \
                   (e.error === error1) + ':' + \
                   (e.suppressed instanceof SuppressedError) + ':' + \
                   (e.suppressed.error === error2) + ':' + \
                   (e.suppressed.suppressed === error3)); \
               } \
             } \
             f(); log;"
        ),
        "true:true:true:true:true"
    );
}

#[test]
fn await_using_for_initializer_disposes_at_loop_exit() {
    assert_eq!(
        eval_log(
            "let log = []; \
             async function f() { \
               let resource = { [Symbol.dispose]() { log.push('disposed'); } }; \
               let during; \
               for (await using x = resource; log.length < 1; log.push('update')) { \
                 during = log.length; \
               } \
               log.push('during:' + during); \
             } \
             f(); log;"
        ),
        "update,disposed,during:0"
    );
}

#[test]
fn await_using_for_initializer_disposes_if_later_initializer_throws() {
    assert_eq!(
        eval_log(
            "let log = []; \
             async function f() { \
               let resource = { [Symbol.dispose]() { log.push('disposed'); } }; \
               try { \
                 for (await using x = resource, y = (() => { throw new Error('boom'); })(); false;) {} \
               } catch (error) { \
                 log.push(error instanceof Error); \
               } \
             } \
             f(); log;"
        ),
        "disposed,true"
    );
}

#[test]
fn await_using_for_of_head_disposes_each_iteration() {
    assert_eq!(
        eval_log(
            "let log = []; \
             async function f() { \
               let resources = [ \
                 { name: 'a', [Symbol.dispose]() { log.push('dispose:' + this.name); } }, \
                 { name: 'b', [Symbol.dispose]() { log.push('dispose:' + this.name); } } \
               ]; \
               for (await using value of resources) { \
                 log.push('body:' + value.name); \
               } \
             } \
             f(); log;"
        ),
        "body:a,dispose:a,body:b,dispose:b"
    );
}

#[test]
fn await_using_for_of_head_disposes_before_continue() {
    assert_eq!(
        eval_log(
            "let log = []; \
             async function f() { \
               let resources = [ \
                 { name: 'a', [Symbol.dispose]() { log.push('dispose:' + this.name); } }, \
                 { name: 'b', [Symbol.dispose]() { log.push('dispose:' + this.name); } } \
               ]; \
               for (await using value of resources) { \
                 log.push('body:' + value.name); \
                 continue; \
               } \
             } \
             f(); log;"
        ),
        "body:a,dispose:a,body:b,dispose:b"
    );
}

#[test]
fn await_using_for_of_head_disposes_before_break_and_closes_iterator() {
    assert_eq!(
        eval_log(
            "let log = []; \
             async function f() { \
               let iterator = { \
                 index: 0, \
                 next() { \
                   this.index++; \
                   return { done: false, value: { \
                     name: 'v' + this.index, \
                     [Symbol.dispose]() { log.push('dispose:' + this.name); } \
                   } }; \
                 }, \
                 return() { log.push('return'); return { done: true }; } \
               }; \
               let iterable = { [Symbol.iterator]() { return iterator; } }; \
               for (await using value of iterable) { \
                 log.push('body:' + value.name); \
                 break; \
               } \
             } \
             f(); log;"
        ),
        "body:v1,dispose:v1,return"
    );
}

#[test]
fn using_disposal_errors_chain_with_suppressed_error() {
    // A dispose failure that overrides a body throw is wrapped in a
    // SuppressedError carrying both errors.
    assert_eq!(
        eval(
            "try { { using x = { [Symbol.dispose]() { throw new Error('dispose'); } }; \
                     throw new Error('body'); } } \
             catch (e) { e.constructor.name + ':' + e.error.message + ':' + e.suppressed.message; }"
        ),
        Ok(Value::string(
            "SuppressedError:dispose:body".to_owned().into()
        ))
    );
}

#[test]
fn using_in_function_body_disposes_at_return() {
    // A `using` at the top level of a function body disposes when the function
    // returns, after any nested-block resources.
    assert_eq!(
        eval(
            "let log = []; \
             function f() { using a = { [Symbol.dispose]() { log.push('a'); } }; \
                            { using b = { [Symbol.dispose]() { log.push('b'); } }; } \
                            log.push('body'); return 9; } \
             f() + ':' + log.join(',');"
        ),
        Ok(Value::string("9:b,body,a".to_owned().into()))
    );
    // And when the body throws.
    assert_eq!(
        eval(
            "let log = []; \
             function f() { using x = { [Symbol.dispose]() { log.push('d'); } }; \
                            throw new Error('boom'); } \
             try { f(); } catch (e) { log.push('caught'); } log.join(',');"
        ),
        Ok(Value::string("d,caught".to_owned().into()))
    );
}

#[test]
fn using_for_initializer_disposes_when_loop_exits() {
    assert_eq!(
        eval(
            "let log = []; \
             let i = 0; \
             for (using x = { [Symbol.dispose]() { log.push('dispose'); } }; i < 2; i++) { \
               log.push('body:' + i); \
             } \
             log.join(',');"
        ),
        Ok(Value::string("body:0,body:1,dispose".to_owned().into()))
    );
}

#[test]
fn using_for_initializer_disposes_if_later_initializer_throws() {
    assert_eq!(
        eval(
            "let log = []; \
             function fail() { throw new Error('boom'); } \
             try { \
               for (using x = { [Symbol.dispose]() { log.push('dispose'); } }, y = fail(); false;) {} \
             } catch (e) { log.push('caught'); } \
             log.join(',');"
        ),
        Ok(Value::string("dispose,caught".to_owned().into()))
    );
}

#[test]
fn using_generator_body_preserves_disposal_scope_across_yield() {
    assert_eq!(
        eval(
            "let log = []; \
             function *f() { \
               using x = { [Symbol.dispose]() { log.push('dispose'); } }; \
               yield 'pause'; \
             } \
             let g = f(); \
             let first = g.next(); \
             let before = log.join(','); \
             let second = g.next(); \
             first.value + ':' + first.done + ':' + before + ':' + second.done + ':' + log.join(',');"
        ),
        Ok(Value::string("pause:false::true:dispose".to_owned().into()))
    );
}

#[test]
fn using_module_statement_list_disposes_top_level_resources() {
    let script = parse_module(
        "class MyError extends Error {} \
         const error1 = new MyError(); \
         const error2 = new MyError(); \
         const error3 = new MyError(); \
         let result; \
         try { \
           using _1 = { [Symbol.dispose]() { throw error1; } }; \
           using _2 = { [Symbol.dispose]() { throw error2; } }; \
           throw error3; \
         } catch (e) { \
           result = (e instanceof SuppressedError) + ':' + \
             (e.error === error1) + ':' + \
             (e.suppressed instanceof SuppressedError) + ':' + \
             (e.suppressed.error === error2) + ':' + \
             (e.suppressed.suppressed === error3); \
         } \
         result;",
    )
    .expect("module source should parse");
    let bytecode =
        bytecode::compile_module_with_stack_window(&script, None).expect("module should compile");

    assert_eq!(
        bytecode::eval_bytecode(&bytecode),
        Ok(Value::string("true:true:true:true:true".to_owned().into()))
    );
}
