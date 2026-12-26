//! Async function evaluation (ES2023 27.7): suspend/resume on `await`, returning
//! a promise that settles with the body's completion.
//!
//! Calling an async function drives the body directly in a single `Vm` segment
//! until its first `await` (`Op::Await`) or synchronous completion. Bodies that
//! complete synchronously allocate zero `SuspendedActivation` or context
//! `ObjectRef` wrappers; bodies that suspend pass their `SuspendedActivation`
//! straight into `PromiseJob::AsyncResume` (for non-pending awaits) or a
//! zero-closure GC-traced `PromiseReaction` (for pending awaits).

use std::collections::HashMap;

use crate::{
    Function, NativeFunction, ObjectRef, Property, RuntimeError, Value,
    bytecode::{
        AsyncRunOutcome, SuspendedActivation, resume_async_activation,
        run_async_activation_from_start, run_async_start, take_suspended_activation,
    },
    function_constructor_as_prototype_slot, function_intrinsic_prototype_slot, promise, symbol,
};

/// Installs `%AsyncFunction.prototype%`: an ordinary object whose `[[Prototype]]`
/// is `%Function.prototype%`, carrying the "AsyncFunction" `Symbol.toStringTag`.
/// The callable `%AsyncFunction%` constructor is reachable through async
/// function `.constructor`, but is not exposed as a global binding.
#[cold]
#[inline(never)]
pub(crate) fn install_async_function(
    env: &mut crate::context::Context<'_>,
    _global_this: &Value,
    object_prototype: ObjectRef,
) {
    let realm = env.realm();
    let async_function_prototype = ObjectRef::with_prototype_slot(
        HashMap::new(),
        function_intrinsic_prototype_slot(env).or(Some(crate::Prototype::Object(object_prototype))),
        realm.atoms(),
    );
    let async_function = Function::new_native_constructor_with_prototype(
        "AsyncFunction",
        1,
        NativeFunction::AsyncFunction,
        Property::fixed_non_enumerable(Value::object(async_function_prototype.clone())),
        realm,
    );
    let _ = async_function.set_internal_prototype_slot(function_constructor_as_prototype_slot(env));
    async_function_prototype.set_to_string_tag("AsyncFunction");
    symbol::define_well_known_to_string_tag(env, &async_function_prototype, "AsyncFunction");
    async_function_prototype.define_builtin_properties(vec![(
        "constructor",
        Property::data(Value::function(async_function), false, false, true),
    )]);
    realm.initialize_constructor_prototype(
        crate::context::ConstructorIntrinsic::AsyncFunction,
        async_function_prototype,
    );
}

/// Returns `%AsyncFunction.prototype%` from the current realm.
pub(crate) fn async_function_prototype(env: &crate::context::Context<'_>) -> Option<ObjectRef> {
    env.realm()
        .constructor_prototype(crate::context::ConstructorIntrinsic::AsyncFunction)
}

/// Calls an async function: drives the body in one `Vm` segment to its first
/// `await` or synchronous completion and returns its promise. Body errors —
/// including ones raised before the first `await`, such as parameter-binding
/// failures — reject the returned promise rather than throwing synchronously.
pub(crate) fn call_async_function(
    function: &Function,
    function_env: crate::context::ActivationContext,
    inputs: Option<crate::function::CallInputs<'_>>,
    env: &mut crate::context::Context<'_>,
) -> Value {
    let bytecode = function
        .bytecode
        .clone()
        .expect("async function has a bytecode body");
    let outcome = run_async_start(function, bytecode, function_env, inputs, env.runtime);
    let async_realm = function.creation_realm();
    let result_promise = promise::new_pending_promise_in_realm(async_realm);
    if std::rc::Rc::ptr_eq(async_realm, env.realm()) {
        settle_async_outcome(outcome, None, result_promise.clone(), env);
    } else {
        settle_async_outcome_in_realm(outcome, None, result_promise.clone(), async_realm, env);
    }
    Value::object(result_promise)
}

/// Drives a module body with top-level `await` as an async evaluation: the
/// caller has staged the body in a `SuspendedStart` async context, and this
/// runs it to its first `await` or completion, returning the promise that
/// settles with the module's completion (16.2.1.5.3 AsyncModuleExecution). A
/// later `await` resumes through the job queue exactly as an async function
/// body does, so the caller drains the job queue to settle the module.
#[inline(never)]
pub(crate) fn drive_async_module(
    context: &ObjectRef,
    env: &mut crate::context::Context<'_>,
) -> ObjectRef {
    let Some(activation) = take_suspended_activation(context) else {
        let result_promise = promise::new_pending_promise(env);
        promise::resolve_promise_capability(&result_promise, Value::undefined(), env);
        return result_promise;
    };
    let same_realm = activation
        .realm()
        .is_none_or(|realm| std::rc::Rc::ptr_eq(realm, env.realm()));
    if same_realm {
        let result_promise = promise::new_pending_promise(env);
        let outcome = run_async_activation_from_start(activation, env.runtime);
        settle_async_outcome(outcome, Some(context.clone()), result_promise.clone(), env);
        result_promise
    } else {
        let async_realm = activation.realm().expect("checked cross-realm").clone();
        let result_promise = promise::new_pending_promise_in_realm(&async_realm);
        let outcome = run_async_activation_from_start(activation, env.runtime);
        settle_async_outcome_in_realm(
            outcome,
            Some(context.clone()),
            result_promise.clone(),
            &async_realm,
            env,
        );
        result_promise
    }
}

/// Resumes an async activation carried directly by `PromiseJob::AsyncResume`.
#[inline(never)]
pub(crate) fn drive_resumed_activation(
    activation: SuspendedActivation,
    reusable_context: Option<ObjectRef>,
    result_promise: ObjectRef,
    value: Value,
    is_throw: bool,
    env: &mut crate::context::Context<'_>,
) {
    let same_realm = activation
        .realm()
        .is_none_or(|realm| std::rc::Rc::ptr_eq(realm, env.realm()));
    if same_realm {
        let outcome = resume_async_activation(activation, value, is_throw, env.runtime);
        settle_async_outcome(outcome, reusable_context, result_promise, env);
    } else {
        drive_resumed_activation_cross_realm(
            activation,
            reusable_context,
            result_promise,
            value,
            is_throw,
            env,
        );
    }
}

#[cold]
#[inline(never)]
fn drive_resumed_activation_cross_realm(
    activation: SuspendedActivation,
    reusable_context: Option<ObjectRef>,
    result_promise: ObjectRef,
    value: Value,
    is_throw: bool,
    env: &mut crate::context::Context<'_>,
) {
    let async_realm = activation.realm().expect("checked cross-realm").clone();
    let outcome = resume_async_activation(activation, value, is_throw, env.runtime);
    settle_async_outcome_in_realm(outcome, reusable_context, result_promise, &async_realm, env);
}

/// Resumes an async activation triggered by a zero-closure pending-promise
/// reaction, reusing `context` if the body suspends on another pending promise.
#[inline(never)]
pub(crate) fn drive_from_pending_await(
    context: ObjectRef,
    result_promise: ObjectRef,
    value: Value,
    is_throw: bool,
    env: &mut crate::context::Context<'_>,
) {
    let Some(activation) = take_suspended_activation(&context) else {
        return;
    };
    drive_resumed_activation(
        activation,
        Some(context),
        result_promise,
        value,
        is_throw,
        env,
    );
}

#[cold]
#[inline(never)]
fn settle_async_outcome_in_realm(
    outcome: Result<AsyncRunOutcome, RuntimeError>,
    reusable_context: Option<ObjectRef>,
    result_promise: ObjectRef,
    realm: &crate::function::Realm,
    env: &mut crate::context::Context<'_>,
) {
    let mut realm_activation = crate::context::ActivationContext::new(
        crate::context::CreationContext::root(realm.clone()),
        crate::context::ExecutionMode::Function,
    );
    let mut realm_env = crate::context::Context {
        runtime: env.runtime,
        activation: (&mut realm_activation).into(),
        native: None,
    };
    settle_async_outcome(outcome, reusable_context, result_promise, &mut realm_env);
}

#[inline(never)]
fn settle_async_outcome(
    outcome: Result<AsyncRunOutcome, RuntimeError>,
    reusable_context: Option<ObjectRef>,
    result_promise: ObjectRef,
    env: &mut crate::context::Context<'_>,
) {
    match outcome {
        Ok(AsyncRunOutcome::Await {
            awaited,
            activation,
        }) => {
            promise::perform_async_await(
                awaited,
                activation,
                reusable_context,
                result_promise,
                env,
            );
        }
        Ok(AsyncRunOutcome::Return(value)) => {
            promise::resolve_promise_capability(&result_promise, value, env);
        }
        Err(error) => {
            let reason = crate::error::runtime_error_to_value(error, env);
            promise::reject_promise_capability(&result_promise, reason, env);
        }
    }
}

/// Wires a freshly created async function into the async intrinsic chain: its
/// `[[Prototype]]` becomes `%AsyncFunction.prototype%`. Async functions have no
/// own `prototype` property (the non-constructable default wiring already
/// skipped it).
pub(crate) fn wire_async_function_intrinsics(
    function: &Function,
    env: &crate::context::Context<'_>,
) {
    if let Some(async_function_prototype) = async_function_prototype(env) {
        let _ = function
            .set_internal_prototype_slot(Some(crate::Prototype::Object(async_function_prototype)));
    }
}

#[cfg(test)]
mod tests {
    use crate::{Runtime, Value};

    fn js_str(s: &str) -> Value {
        Value::string(s.to_owned().into())
    }

    #[test]
    fn direct_async_await_primitives_thenables_and_microtask_order() {
        let rt = Runtime::new();
        let realm = rt.main_realm();
        realm
            .eval(
                r#"
                globalThis.log = [];
                async function f() {
                    log.push('a1');
                    const x = await 10;
                    log.push('a2:' + x);
                    const y = await Promise.resolve(20);
                    log.push('a3:' + y);
                    const z = await { then(res) { log.push('thenable'); res(30); } };
                    log.push('a4:' + z);
                    return x + y + z;
                }
                f().then(v => log.push('done:' + v));
                Promise.resolve().then(() => log.push('p1')).then(() => log.push('p2'));
                log.push('sync');
                "#,
            )
            .expect("script runs");
        let trace = realm.eval("log.join(',')").expect("trace");
        assert_eq!(
            trace,
            js_str("a1,sync,a2:10,p1,a3:20,p2,thenable,a4:30,done:60")
        );
    }

    #[test]
    fn direct_async_sync_return_throw_and_default_param_error() {
        let rt = Runtime::new();
        let realm = rt.main_realm();
        realm
            .eval(
                r#"
                globalThis.out = [];
                async function syncOk(x) { return x * 2; }
                async function syncThrow() { throw 'sync-err'; }
                async function badParam(x = (() => { throw 'param-err'; })()) { return x; }
                syncOk(21).then(v => out.push('ok:' + v));
                syncThrow().catch(e => out.push('err:' + e));
                badParam().catch(e => out.push('param:' + e));
                "#,
            )
            .expect("script runs");
        let out = realm.eval("out.join(',')").expect("out");
        assert_eq!(out, js_str("ok:42,err:sync-err,param:param-err"));
    }

    #[test]
    fn direct_async_await_reuses_context_across_pending_and_handles_rejections() {
        let rt = Runtime::new();
        let realm = rt.main_realm();
        realm
            .eval(
                r#"
                globalThis.events = [];
                let r1, r2, j3;
                const p1 = new Promise(r => { r1 = r; });
                const p2 = new Promise(r => { r2 = r; });
                const p3 = new Promise((_, j) => { j3 = j; });
                async function multi() {
                    const a = await p1;
                    const b = await p2;
                    try {
                        await p3;
                    } catch (e) {
                        events.push('caught:' + e);
                    }
                    const bad = { get then() { throw 'getter-err'; } };
                    try {
                        await bad;
                    } catch (e) {
                        events.push('then-getter:' + e);
                    }
                    return a + b;
                }
                multi().then(v => events.push('res:' + v));
                r1(7);
                r2(35);
                j3('boom');
                "#,
            )
            .expect("script runs");
        let events = realm.eval("events.join('|')").expect("events");
        assert_eq!(events, js_str("caught:boom|then-getter:getter-err|res:42"));
    }

    #[test]
    fn direct_async_await_respects_finally_using_and_await_using_on_return() {
        let rt = Runtime::new();
        let realm = rt.main_realm();
        realm
            .eval(
                r#"
                globalThis.out = [];
                async function withFinally() {
                    try {
                        const v = await 1;
                        return v + 10;
                    } finally {
                        out.push('finally');
                    }
                }
                async function withUsing() {
                    using r = { [Symbol.dispose]() { out.push('sync-dispose'); } };
                    await using ar = {
                        async [Symbol.asyncDispose]() {
                            await 0;
                            out.push('async-dispose');
                        }
                    };
                    const v = await 2;
                    return v + 20;
                }
                withFinally().then(v => out.push('f:' + v));
                withUsing().then(v => out.push('u:' + v));
                "#,
            )
            .expect("script runs");
        let out = realm.eval("out.join(',')").expect("out");
        assert_eq!(out, js_str("finally,f:11,async-dispose,sync-dispose,u:22"));
    }

    #[test]
    fn direct_async_await_closures_capture_received_and_own_locals() {
        let rt = Runtime::new();
        let realm = rt.main_realm();
        realm
            .eval(
                r#"
                globalThis.ans = '';
                (function outer() {
                    const base = 100;
                    let mutableOuter = 1;
                    async function helper(x) {
                        return x + base;
                    }
                    async function compute(n) {
                        let sum = 0;
                        const fns = [];
                        for (let i = 0; i < n; i++) {
                            const v = await helper(i);
                            fns.push(() => v + i + base);
                            sum += v;
                        }
                        mutableOuter += sum;
                        const closureSum = fns.reduce((acc, fn) => acc + fn(), 0);
                        return `${sum}:${closureSum}:${mutableOuter}`;
                    }
                    compute(4).then(v => { ans = v; });
                })();
                "#,
            )
            .expect("script runs");
        let ans = realm.eval("ans").expect("ans");
        assert_eq!(ans, js_str("406:812:407"));
    }

    #[test]
    fn direct_promise_fast_paths_respect_overrides_cross_realm_and_to_string_tag() {
        let rt = Runtime::new();
        let realm = rt.main_realm();
        realm.install_test262_host();
        realm
            .eval(
                r#"
                globalThis.checks = [];
                const p = Promise.resolve(1);
                checks.push(Object.prototype.toString.call(p));
                const desc = Object.getOwnPropertyDescriptor(Promise.prototype, Symbol.toStringTag);
                delete Promise.prototype[Symbol.toStringTag];
                checks.push(Object.prototype.toString.call(p));
                Object.defineProperty(Promise.prototype, Symbol.toStringTag, desc);

                let thenCalls = 0;
                const origThen = Promise.prototype.then;
                Promise.prototype.then = function(a, b) { thenCalls++; return origThen.call(this, a, b); };
                async function awaitNative() { return await Promise.resolve(9); }
                let nativeRes = 0;
                origThen.call(awaitNative(), v => { nativeRes = v; });
                Promise.prototype.then = origThen;

                class SubPromise extends Promise {}
                const sub = SubPromise.resolve(5);
                checks.push(String(Promise.resolve(sub) instanceof Promise && !(Promise.resolve(sub) instanceof SubPromise)));
                let speciesUsed = false;
                class SpeciesPromise extends Promise {
                    static get [Symbol.species]() { speciesUsed = true; return SubPromise; }
                }
                const sp = SpeciesPromise.resolve(1).then(x => x + 1);
                checks.push(String(speciesUsed && sp instanceof SubPromise));

                // Cross-realm Promise.prototype.then and async function preserve realm prototypes.
                const other = __quickjsRustCreateRealm().global;
                const otherP = other.Promise.resolve(12);
                const chained = Promise.prototype.then.call(otherP, x => x + 1);
                checks.push(String(chained instanceof other.Promise && !(chained instanceof Promise)));
                const otherAsync = other.eval('(async function(x) { return (await x) + 1; })');
                const otherAsyncP = otherAsync(Promise.resolve(41));
                checks.push(String(otherAsyncP instanceof other.Promise));
                let crossVal = 0;
                otherAsyncP.then(v => { crossVal = v; });

                const badCtor = Promise.resolve(1);
                Object.defineProperty(badCtor, 'constructor', { get() { throw 'ctor-boom'; } });
                async function awaitBadCtor() {
                    try { await badCtor; return 'ok'; } catch (e) { return 'caught:' + e; }
                }
                let badRes = '';
                awaitBadCtor().then(v => { badRes = v; });

                globalThis.getSummary = () => `${checks.join('|')}|then:${thenCalls}|native:${nativeRes}|cross:${crossVal}|bad:${badRes}`;
                "#,
            )
            .expect("script runs");
        let summary = realm.eval("getSummary()").expect("summary");
        assert_eq!(
            summary,
            js_str(
                "[object Promise]|[object Object]|true|true|true|true|then:0|native:9|cross:42|bad:caught:ctor-boom"
            )
        );
    }

    #[test]
    fn direct_async_await_cross_realm_uses_async_function_realm() {
        let rt = Runtime::new();
        let realm = rt.main_realm();
        realm.install_test262_host();
        realm
            .eval(
                r#"
                const other = __quickjsRustCreateRealm().global;
                let thenCalls = 0;
                const origOtherThen = other.Promise.prototype.then;
                other.Promise.prototype.then = function(a, b) {
                    thenCalls++;
                    return origOtherThen.call(this, a, b);
                };

                // (1) Child-realm multi-await on child-realm Promises: neither the 1st nor
                //     2nd await may call `other.Promise.prototype.then` (ECMA-262 27.7.5.3).
                const childMulti = other.eval('(async function(p1, p2) { return (await p1) + (await p2); })');
                let r1 = 0;
                const p1 = other.Promise.resolve(10);
                const p2 = other.Promise.resolve(32);
                origOtherThen.call(childMulti(p1, p2), v => { r1 = v; });

                // (2) Main-realm call to child-realm async function awaiting a child-realm
                //     Promise (1st await) and then a pending child-realm Promise (2nd await).
                let resolvePending;
                const pendingChild = new other.Promise(r => { resolvePending = r; });
                const childSingleAndPending = other.eval('(async function(a, b) { const x = await a; const y = await b; return x + y; })');
                let r2 = 0;
                origOtherThen.call(childSingleAndPending(other.Promise.resolve(40), pendingChild), v => { r2 = v; });
                resolvePending(2);

                // (3) Unthrown RuntimeError inside child-realm async function rejects with
                //     child realm's TypeError (both synchronously and after await).
                const childSyncErr = other.eval('(async function() { return null.x; })');
                const childAsyncErr = other.eval('(async function(p) { await p; return null.x; })');
                let syncErrChild = false;
                let asyncErrChild = false;
                origOtherThen.call(childSyncErr(), null, e => { syncErrChild = e instanceof other.TypeError; });
                origOtherThen.call(childAsyncErr(other.Promise.resolve(1)), null, e => { asyncErrChild = e instanceof other.TypeError; });

                globalThis.getCrossRealmResult = () =>
                    `then:${thenCalls}|r1:${r1}|r2:${r2}|syncErr:${syncErrChild}|asyncErr:${asyncErrChild}`;
                "#,
            )
            .expect("script runs");
        let summary = realm.eval("getCrossRealmResult()").expect("summary");
        assert_eq!(
            summary,
            js_str("then:0|r1:42|r2:42|syncErr:true|asyncErr:true")
        );
    }

    #[test]
    fn direct_async_await_unresolved_cycle_is_gc_collectible() {
        let rt = Runtime::new();
        let realm = rt.main_realm();
        realm
            .eval(
                r#"
                function makeCycle() {
                    let pending = new Promise(() => {});
                    async function stuck() {
                        return await pending;
                    }
                    const result = stuck();
                    pending.selfRef = result;
                    result.pendingRef = pending;
                    return new WeakRef(result);
                }
                globalThis.wr = makeCycle();
                "#,
            )
            .expect("script runs");
        let reclaimed = rt.collect_garbage();
        assert!(
            reclaimed >= 2,
            "expected cyclic pending promise + async context reclaimed, got {reclaimed}"
        );
        assert_eq!(realm.eval("wr.deref()"), Ok(Value::undefined()));
    }
}
