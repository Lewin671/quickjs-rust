//! Intrinsic resolution must follow ECMA-262 realm intrinsics, never mutable
//! global bindings or shadowed local identifiers.

use crate::{MapResolver, Runtime, Value, eval};

#[test]
fn regexp_literal_ignores_deleted_or_shadowed_regexp_global() {
    let source = r#"
        const proto = RegExp.prototype;
        delete globalThis.RegExp;
        const r1 = /a(b)/g;
        const m1 = r1.exec("xaby");

        let r2, m2;
        {
            let RegExp = function () { throw new Error("shadowed RegExp called"); };
            r2 = /c(\d+)/;
            m2 = r2.exec("c42");
        }

        [
            Object.getPrototypeOf(r1) === proto,
            m1[0],
            m1[1],
            Object.getPrototypeOf(r2) === proto,
            m2[1],
        ].join("|");
    "#;
    assert_eq!(eval(source), Ok(Value::string("true|ab|b|true|42".into())));
}

#[test]
fn async_await_and_async_generator_ignore_deleted_promise_global() {
    let source = r#"
        var log = [];
        var SavedPromise = Promise;
        var SavedPromiseProto = Promise.prototype;
        delete globalThis.Promise;

        async function runAsync() {
            var a = await 10;
            var b = await SavedPromise.resolve(20);
            return a + b;
        }

        async function* genAsync() {
            yield 1;
            yield SavedPromise.resolve(2);
        }

        async function consumeForAwait() {
            var items = [];
            for await (var v of [3, SavedPromise.resolve(4)]) {
                items.push(v);
            }
            for await (var g of genAsync()) {
                items.push(g);
            }
            return items.join(",");
        }

        var p1 = runAsync();
        var p2 = consumeForAwait();
        log.push(Object.getPrototypeOf(p1) === SavedPromiseProto);
        p1.then(function (v) { log.push("sum:" + v); });
        p2.then(function (v) { log.push("items:" + v); });
        log;
    "#;
    let rt = Runtime::new();
    let realm = rt.main_realm();
    let result = realm.eval(source).expect("script succeeds");
    assert!(matches!(result.view(), crate::ValueView::Array(_)));
    let joined = realm
        .eval("log.join('|');")
        .expect("read log after jobs drain");
    assert_eq!(joined, Value::string("true|sum:30|items:3,4,1,2".into()));
}

#[test]
fn promise_any_and_array_from_async_and_async_dispose_ignore_deleted_globals() {
    let source = r#"
        var log = [];
        var SavedPromise = Promise;
        var SavedAggregateError = AggregateError;
        var SavedArray = Array;
        var SavedAsyncIteratorProto = Object.getPrototypeOf(
            Object.getPrototypeOf((async function* () {})())
        );
        var asyncDispose = Symbol.asyncDispose;

        delete globalThis.Promise;
        delete globalThis.AggregateError;
        delete globalThis.Array;
        delete globalThis.Symbol;

        SavedPromise.any([SavedPromise.reject("e1"), SavedPromise.reject("e2")]).catch(
            function (err) {
                log.push("any:" + (err instanceof SavedAggregateError) + ":" + err.errors.join(","));
            }
        );

        SavedArray.fromAsync([1, SavedPromise.resolve(2)]).then(function (arr) {
            log.push("fromAsync:" + arr.join(","));
        });

        var disposed = false;
        var fakeAsyncIter = {
            return: function () {
                disposed = true;
                return SavedPromise.resolve({ value: undefined, done: true });
            }
        };
        SavedAsyncIteratorProto[asyncDispose].call(fakeAsyncIter).then(function (v) {
            log.push("dispose:" + disposed + ":" + String(v));
        });
    "#;
    let rt = Runtime::new();
    let realm = rt.main_realm();
    realm.eval(source).expect("script succeeds");
    assert_eq!(
        realm.eval("log.join('|');"),
        Ok(Value::string(
            "any:true:e1,e2|dispose:true:undefined|fromAsync:1,2".into()
        ))
    );
}

#[test]
fn promise_species_default_ignores_mutated_promise_prototype_constructor() {
    let source = r#"
        var SavedPromiseProto = Promise.prototype;
        var hostileCalled = false;
        Promise.prototype.constructor = function () {
            hostileCalled = true;
            return {};
        };
        delete globalThis.Promise;

        var p = (async () => 7)();
        p.constructor = undefined;
        var p2 = p.then(v => v + 1);
        var p3 = p.finally(() => {});
        var result = "";
        p2.then(v => { result += "v=" + v; });
        p3.then(v => { result += "|f=" + v; });
        (Object.getPrototypeOf(p2) === SavedPromiseProto)
            + ":" + (Object.getPrototypeOf(p3) === SavedPromiseProto)
            + ":" + hostileCalled;
    "#;
    let rt = Runtime::new();
    let realm = rt.main_realm();
    let sync = realm.eval(source).expect("script succeeds");
    assert_eq!(sync, Value::string("true:true:false".into()));
    assert_eq!(realm.eval("result;"), Ok(Value::string("v=8|f=7".into())));
}

#[test]
fn dynamic_import_ignores_deleted_promise_global() {
    let rt = Runtime::new();
    let realm = rt.main_realm();
    let resolver = MapResolver::new().with("./dep.mjs", "export const value = 99;");
    realm
        .eval_module(
            None,
            r#"
            const SavedPromiseProto = Promise.prototype;
            delete globalThis.Promise;
            const p = import("./dep.mjs");
            globalThis.protoOk = Object.getPrototypeOf(p) === SavedPromiseProto;
            p.then(ns => { globalThis.imported = ns.value; });
            "#,
            "/entry.mjs",
            Box::new(resolver),
        )
        .expect("dynamic import module succeeds");
    assert_eq!(realm.eval("protoOk"), Ok(Value::boolean(true)));
    assert_eq!(realm.eval("imported"), Ok(Value::number(99.0)));
}
