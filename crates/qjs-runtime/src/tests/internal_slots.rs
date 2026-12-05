use crate::{Value, eval};

#[test]
fn nul_prefixed_ordinary_keys_are_visible_everywhere() {
    assert_eq!(
        eval(
            r#"
            const o = {
                ["\0foo"]: 42,
                ["\0ErrorData"]: 1,
                ["\0PromiseState"]: "fulfilled",
                ["\0RegExpSource"]: "abc",
                normal: 7,
            };
            const forIn = [];
            for (const k in o) {
                forIn.push(k);
            }
            const fnObj = function () {};
            fnObj["\0fnSlot"] = 9;
            JSON.stringify({
                keys: Object.keys(o),
                names: Object.getOwnPropertyNames(o),
                own: Reflect.ownKeys(o),
                forIn,
                json: JSON.stringify(o),
                fnHasKey: Object.getOwnPropertyNames(fnObj).includes("\0fnSlot"),
            }) === JSON.stringify({
                keys: ["\0foo", "\0ErrorData", "\0PromiseState", "\0RegExpSource", "normal"],
                names: ["\0foo", "\0ErrorData", "\0PromiseState", "\0RegExpSource", "normal"],
                own: ["\0foo", "\0ErrorData", "\0PromiseState", "\0RegExpSource", "normal"],
                forIn: ["\0foo", "\0ErrorData", "\0PromiseState", "\0RegExpSource", "normal"],
                json: '{"\\u0000foo":42,"\\u0000ErrorData":1,"\\u0000PromiseState":"fulfilled","\\u0000RegExpSource":"abc","normal":7}',
                fnHasKey: true,
            });
            "#
        ),
        Ok(Value::boolean(true))
    );
}

#[test]
fn builtin_brands_and_internal_slots_cannot_be_forged_or_mutated() {
    assert_eq!(
        eval(
            r#"
            function throwsTypeError(fn) {
                try {
                    fn();
                    return false;
                } catch (e) {
                    return e instanceof TypeError;
                }
            }

            const errorForged = { ["\0ErrorData"]: true };
            const realError = new Error("boom");
            realError["\0ErrorData"] = false;

            const boolObj = new Boolean(true);
            boolObj["\0BooleanData"] = false;

            const numObj = new Number(7);
            numObj["\0NumberData"] = 99;

            const bigObj = Object(5n);
            bigObj["\0BigIntData"] = 99n;

            const re = /abc/;
            re["\0RegExpSource"] = "xyz";
            re["\0RegExpFlags"] = "i";

            const buf = new ArrayBuffer(8);
            const dv = new DataView(buf, 2, 4);
            dv.setUint8(0, 77);
            dv["\0DataViewByteOffset"] = 0;
            dv["\0DataViewByteLength"] = 8;
            dv["\0DataViewBuffer"] = null;

            const target = {};
            const wr = new WeakRef(target);
            const wm = new WeakMap([[target, "secret"]]);
            const ws = new WeakSet([target]);
            const fr = new FinalizationRegistry(() => {});
            fr.register(target, "held", target);

            const stack = new DisposableStack();
            let disposedCount = 0;
            stack.defer(() => { disposedCount += 1; });
            stack["\0DisposableStackDisposed"] = true;
            stack["\0DisposableStackResources"] = [];
            stack.dispose();

            const arrIt = [10][Symbol.iterator]();
            arrIt["\0ArrayIteratorIndex"] = 99;
            const helperIt = [1, 2].values().map(x => x * 10);
            helperIt["\0HelperDone"] = true;

            [
                Error.isError(errorForged) === false,
                Object.prototype.toString.call(errorForged) === "[object Object]",
                Error.isError(realError) === true,
                Reflect.ownKeys(new Error("clean")).every(k => !String(k).startsWith("\0")),
                throwsTypeError(() => Boolean.prototype.valueOf.call({ ["\0BooleanData"]: true })),
                boolObj.valueOf() === true && JSON.stringify(boolObj) === "true",
                throwsTypeError(() => Number.prototype.valueOf.call({ ["\0NumberData"]: 1 })),
                numObj.valueOf() === 7 && JSON.stringify(numObj) === "7",
                throwsTypeError(() => BigInt.prototype.valueOf.call({ ["\0BigIntData"]: 1n })),
                bigObj.valueOf() === 5n,
                re.source === "abc" && re.test("abc") === true && re.test("xyz") === false,
                throwsTypeError(() => DataView.prototype.getUint8.call({ ["\0DataViewBuffer"]: buf }, 0)),
                dv.byteOffset === 2 && dv.byteLength === 4 && dv.getUint8(0) === 77,
                wr["\0WeakRefTarget"] === undefined && wr.deref() === target,
                throwsTypeError(() => WeakRef.prototype.deref.call({ ["\0WeakRefTarget"]: 999 })),
                wm["\0weak_map_entries"] === undefined && wm.get(target) === "secret",
                throwsTypeError(() => WeakMap.prototype.get.call({ ["\0weak_map"]: true, ["\0weak_map_entries"]: new Map() }, target)),
                ws["\0weak_set_entries"] === undefined && ws.has(target) === true,
                throwsTypeError(() => WeakSet.prototype.has.call({ ["\0weak_set"]: true }, target)),
                fr["\0FinalizationRegistryCells"] === undefined && fr.unregister(target) === true,
                throwsTypeError(() => FinalizationRegistry.prototype.unregister.call({ ["\0FinalizationRegistryCells"]: [] }, target)),
                disposedCount === 1 && stack.disposed === true,
                throwsTypeError(() => DisposableStack.prototype.dispose.call({ ["\0DisposableStackDisposed"]: false, ["\0DisposableStackResources"]: [] })),
                arrIt.next().value === 10,
                throwsTypeError(() => Object.getPrototypeOf(arrIt).next.call({ ["\0ArrayIteratorTarget"]: [1], ["\0ArrayIteratorIndex"]: 0, ["\0ArrayIteratorKind"]: "value" })),
                helperIt.next().value === 10,
                throwsTypeError(() => Object.getPrototypeOf(helperIt).next.call({ ["\0HelperKind"]: "map", ["\0HelperDone"]: false })),
            ].every(Boolean);
            "#
        ),
        Ok(Value::boolean(true))
    );
}

#[test]
fn promise_and_async_jobs_isolate_internal_slots_and_keep_global_clean() {
    let promise = eval(
        r#"
        const p = Promise.resolve(1);
        p["\0PromiseResult"] = 999;
        p["\0PromiseState"] = "rejected";
        p["\0PromiseReactions"] = [];
        p.then(v => {
            return Array.fromAsync([Promise.resolve(v + 1), 3]).then(arr => {
                const hasInternalGlobal = Object.getOwnPropertyNames(globalThis)
                    .some(k => k.startsWith("\0"));
                return v + "|" + arr.join(",") + "|" + hasInternalGlobal;
            });
        });
        "#,
    )
    .unwrap();
    assert_eq!(
        crate::promise::promise_debug_state_result(&promise),
        Some(("fulfilled".to_owned(), Value::string("1|2,3|false".into())))
    );
}

#[test]
fn weak_map_and_weak_set_accept_proxy_and_revoked_proxy_keys() {
    assert_eq!(
        eval(
            r#"
            const proxy = new Proxy({}, {});
            const revocable = Proxy.revocable({}, {});
            revocable.revoke();
            const revoked = revocable.proxy;

            const wm = new WeakMap();
            wm.set(proxy, 42);
            wm.set(revoked, 99);

            const ws = new WeakSet();
            ws.add(proxy);
            ws.add(revoked);

            wm.get(proxy) === 42
                && wm.get(revoked) === 99
                && wm.has(proxy)
                && wm.has(revoked)
                && ws.has(proxy)
                && ws.has(revoked)
                && wm.delete(proxy) === true
                && ws.delete(revoked) === true
                && !wm.has(proxy)
                && !ws.has(revoked);
            "#
        ),
        Ok(Value::boolean(true))
    );
}
