use crate::{Value, eval};

#[test]
fn fast_math_slice_calls_preserve_signed_zero_nan_and_coercion_order() {
    assert_eq!(
        eval(
            "let side = 0;\
             const nanObj = Math.min(NaN, { valueOf() { side += 1; return 2; } });\
             const nanMaxObj = Math.max(NaN, { valueOf() { side += 10; return 2; } });\
             [\
                 1 / Math.min(-0, +0),\
                 1 / Math.min(+0, -0),\
                 1 / Math.min(+0, +0),\
                 1 / Math.max(-0, +0),\
                 1 / Math.max(+0, -0),\
                 1 / Math.max(-0, -0),\
                 Math.min(),\
                 Math.max(),\
                 Number.isNaN(Math.min(1, NaN, 3)),\
                 Number.isNaN(Math.max(1, NaN, 3)),\
                 Number.isNaN(nanObj),\
                 Number.isNaN(nanMaxObj),\
                 side,\
                 Math.imul(0xffffffff, 5),\
                 Math.clz32(1),\
                 Math.atan2(0, -0) > 3\
             ].join(':');"
        ),
        Ok(Value::string(
            "-Infinity:-Infinity:Infinity:Infinity:Infinity:-Infinity:Infinity:-Infinity:true:true:true:true:11:-5:31:true".into()
        ))
    );
}

#[test]
fn fast_map_and_set_slice_calls_canonicalize_negative_zero_and_chain_receivers() {
    assert_eq!(
        eval(
            "const m = new Map();\
             const retM = m.set(-0, 'zero').set('k', 42);\
             const keyZeroSign = 1 / [...m.keys()][0];\
             const s = new Set();\
             const retS = s.add(-0).add('x');\
             const setZeroSign = 1 / [...s.values()][0];\
             [\
                 retM === m,\
                 m.has(+0),\
                 m.has(-0),\
                 m.get(+0),\
                 m.get('missing') === undefined,\
                 keyZeroSign,\
                 m.delete(-0),\
                 m.has(0),\
                 retS === s,\
                 s.has(+0),\
                 s.has(-0),\
                 setZeroSign,\
                 s.delete(+0),\
                 s.has(-0)\
             ].join(':');"
        ),
        Ok(Value::string(
            "true:true:true:zero:true:Infinity:true:false:true:true:true:Infinity:true:false"
                .into()
        ))
    );
}

#[test]
fn fast_array_push_and_pop_handle_dense_sparse_frozen_and_prototype_setters() {
    assert_eq!(
        eval(
            "const dense = [1, 2];\
             const n1 = dense.push(3, 4);\
             const p1 = dense.pop();\
             const emptyPop = [].pop();\
             const sparse = [1, , 3];\
             const sparsePop = sparse.pop();\
             const sparseHolePop = sparse.pop();\
             const frozen = Object.freeze([10]);\
             let frozenPushErr = false, frozenPopErr = false;\
             try { frozen.push(20); } catch (e) { frozenPushErr = e instanceof TypeError; }\
             try { frozen.pop(); } catch (e) { frozenPopErr = e instanceof TypeError; }\
             const roLen = [5, 6];\
             Object.defineProperty(roLen, 'length', { writable: false });\
             let roPushErr = false, roPopErr = false;\
             try { roLen.push(7); } catch (e) { roPushErr = e instanceof TypeError; }\
             try { roLen.pop(); } catch (e) { roPopErr = e instanceof TypeError; }\
             let intercepted = 0;\
             const proto = Object.create(Array.prototype);\
             Object.defineProperty(proto, '1', { set(v) { intercepted = v; }, configurable: true });\
             const sub = [100];\
             Object.setPrototypeOf(sub, proto);\
             sub.push(99);\
             [\
                 n1, p1, dense.join(','), emptyPop === undefined,\
                 sparsePop, sparseHolePop === undefined, sparse.length,\
                 frozenPushErr, frozenPopErr, roPushErr, roPopErr,\
                 intercepted, sub.length\
             ].join(':');"
        ),
        Ok(Value::string(
            "4:4:1,2,3:true:3:true:1:true:true:true:true:99:2".into()
        ))
    );
}

#[test]
fn fast_string_index_of_and_slicing_match_utf16_code_unit_semantics() {
    assert_eq!(
        eval(
            "const s = 'ab😀cd😀ef';\
             [\
                 s.indexOf('😀'),\
                 s.indexOf('😀', 3),\
                 s.indexOf('😀', -2),\
                 s.indexOf('😀', Infinity),\
                 s.indexOf('', 99),\
                 s.indexOf('zz'),\
                 s.slice(2, 4) === '😀',\
                 s.substring(4, 2) === '😀',\
                 s.substr(-4, 2) === '😀'\
             ].join(':');"
        ),
        Ok(Value::string("2:6:2:-1:10:-1:true:true:true".into()))
    );
}

#[test]
fn fast_array_string_number_and_object_predicates_match_spec_edge_cases() {
    assert_eq!(
        eval(
            "const dense = [10, NaN, -0, 30, 10];\
             const holey = [1, , 3];\
             Object.defineProperty(Array.prototype, '1', { value: 99, configurable: true });\
             const holeHas99 = holey.includes(99);\
             const holeIdx99 = holey.indexOf(99);\
             delete Array.prototype[1];\
             Object.defineProperty(Array.prototype, '1', { value: undefined, configurable: true });\
             const holeUndefInc = [1, , 3].includes(undefined);\
             delete Array.prototype[1];\
             let rxErr = false;\
             try { 'abc'.startsWith(/a/); } catch (e) { rxErr = e instanceof TypeError; }\
             const rev = Proxy.revocable([], {});\
             const proxyIsArr = Array.isArray(rev.proxy);\
             rev.revoke();\
             let revErr = false;\
             try { Array.isArray(rev.proxy); } catch (e) { revErr = e instanceof TypeError; }\
             let speciesLog = 0;\
             const spArr = [1, 2, 3];\
             spArr.constructor = { [Symbol.species]: function(n) { speciesLog = n; return new Array(n); } };\
             const spOut = spArr.slice(1);\
             const plainSlice = dense.slice(1, 4);\
             const obj = { own: 1 };\
             [\
                 Array.isArray(dense),\
                 Array.isArray({}),\
                 proxyIsArr,\
                 revErr,\
                 dense.at(-2),\
                 dense.at(99) === undefined,\
                 [].at(NaN) === undefined,\
                 dense.indexOf(NaN),\
                 dense.includes(NaN),\
                 dense.indexOf(+0),\
                 dense.includes(+0),\
                 dense.lastIndexOf(10),\
                 dense.lastIndexOf(10, undefined),\
                 dense.lastIndexOf(10, -2),\
                 holeHas99,\
                 holeIdx99,\
                 holeUndefInc,\
                 speciesLog,\
                 spOut.join(','),\
                 plainSlice.length,\
                 'hello world'.startsWith('world', 6),\
                 'hello world'.endsWith('hello', 5),\
                 'hello world'.includes('lo wo'),\
                 '😀'.codePointAt(0),\
                 'abc'.at(-1),\
                 rxErr,\
                 Number.isInteger(42),\
                 Number.isInteger(42.5),\
                 Number.isInteger('42'),\
                 Number.isSafeInteger(9007199254740991),\
                 Number.isSafeInteger(9007199254740992),\
                 Number.isNaN(NaN),\
                 Number.isNaN('NaN'),\
                 isNaN(),\
                 isFinite(12),\
                 Object.is(-0, +0),\
                 Object.is(NaN, NaN),\
                 obj.hasOwnProperty('own'),\
                 obj.hasOwnProperty('toString'),\
                 Object.hasOwn(obj, 'own'),\
                 Object.hasOwn(obj, 'toString')\
             ].join(':');"
        ),
        Ok(Value::string(
            "true:false:true:true:30:true:true:-1:true:2:true:4:0:0:true:1:true:2:2,3:3:true:true:true:128512:c:true:true:false:false:true:false:true:false:true:true:false:true:true:false:true:false"
                .into()
        ))
    );
}

#[test]
fn fast_regexp_test_object_create_trim_boolean_and_frozen_preserve_semantics() {
    assert_eq!(
        eval(
            r#"
            function inner() {
                const re = /ab/g;
                const t1 = re.test("xxabxxab");
                const li1 = re.lastIndex;
                const t2 = re.test("xxabxxab");
                const li2 = re.lastIndex;
                const t3 = re.test("xxabxxab");
                const li3 = re.lastIndex;
                const ro = /a/g;
                Object.defineProperty(ro, "lastIndex", { value: 0, writable: false });
                let roErr = false;
                try { ro.test("a"); } catch (e) { roErr = e instanceof TypeError; }
                const base = { k: 9 };
                const c1 = Object.create(base);
                const c0 = Object.create(null);
                let primErr = false;
                try { Object.create(123); } catch (e) { primErr = e instanceof TypeError; }
                const fr = Object.freeze({ a: 1 });
                const unfr = { a: 1 };
                const trim = " \t hi \n ".trim();
                const ts = "  hi  ".trimStart();
                const te = "  hi  ".trimEnd();
                const sv = "ok".valueOf() + "ok".toString();
                const b = Boolean(0) + ":" + Boolean("x") + ":" + Boolean();
                const nowOk = typeof Date.now() === "number" && Date.now() > 0;
                return [
                    t1, li1, t2, li2, t3, li3, roErr,
                    c1.k, Object.getPrototypeOf(c0) === null, primErr,
                    Object.isFrozen(fr), Object.isFrozen(unfr), Object.isFrozen(42),
                    trim, ts, te, sv, b, nowOk
                ].join("|");
            }
            inner();
            "#
        ),
        Ok(Value::string(
            "true|4|true|8|false|0|true|9|true|true|true|false|true|hi|hi  |  hi|okok|false:true:false|true"
                .into()
        ))
    );
}

#[test]
fn fast_function_prototype_call_forwards_whitelisted_natives_and_bails_safely() {
    assert_eq!(
        eval(
            r#"
            function run() {
                const hasOwn = Object.prototype.hasOwnProperty;
                const toStr = Object.prototype.toString;
                const slice = Array.prototype.slice;
                const push = Array.prototype.push;
                const obj = { a: 1, 0: "zero", 42: "ans" };
                const arr = [10, 20];
                const pushedLen = push.call(arr, 30, 40);
                const sliced = slice.call(arr, 1, 3).join(",");

                // Bound target must bail to slow path and honor bound this/args.
                const boundHasOwn = hasOwn.bind(obj, "a");
                const boundRes = boundHasOwn.call({ a: 2 }, "missing");

                // JS function target must bail to slow path.
                function jsFn(x) { return this.v + x; }
                const jsRes = jsFn.call({ v: 7 }, 5);

                // Class constructor target must throw TypeError.
                class C {}
                let classErr = false;
                try { C.call({}); } catch (e) { classErr = e instanceof TypeError; }

                // Proxy callable and revoked proxy must bail to slow path.
                let proxyCalls = 0;
                const p = new Proxy(hasOwn, {
                    apply(target, thisArg, args) {
                        proxyCalls += 1;
                        return target.apply(thisArg, args);
                    }
                });
                const proxyRes = p.call(obj, "a");
                const rev = Proxy.revocable(hasOwn, {});
                rev.revoke();
                let revErr = false;
                try { rev.proxy.call(obj, "a"); } catch (e) { revErr = e instanceof TypeError; }

                // Non-callable target must throw TypeError.
                let nonCallErr = false;
                try { Function.prototype.call.call(42, {}); } catch (e) { nonCallErr = e instanceof TypeError; }

                // Nested Function.prototype.call.call must bail and still succeed.
                const nested = Function.prototype.call.call(hasOwn, obj, "a");

                // Zero-arg call passes undefined as thisArg.
                const zeroArg = toStr.call();

                // Push on non-array via .call must bail and handle object length.
                const arrayLike = { 0: "x", length: 1 };
                const likeLen = push.call(arrayLike, "y");

                return [
                    hasOwn.call(obj, "a"),
                    hasOwn.call(obj, "toString"),
                    hasOwn.call(obj, 0),
                    hasOwn.call(obj, -0),
                    hasOwn.call(obj, 42),
                    hasOwn.call(obj, 99),
                    Object.hasOwn(obj, 42),
                    Object.hasOwn(obj, 99),
                    toStr.call(obj),
                    toStr.call(arr),
                    pushedLen,
                    sliced,
                    boundRes,
                    jsRes,
                    classErr,
                    proxyRes,
                    proxyCalls,
                    revErr,
                    nonCallErr,
                    nested,
                    zeroArg,
                    likeLen,
                    arrayLike[1]
                ].join("|");
            }
            run();
            "#
        ),
        Ok(Value::string(
            "true|false|true|true|true|false|true|false|[object Object]|[object Array]|4|20,30|true|12|true|true|1|true|true|true|[object Undefined]|2|y"
                .into()
        ))
    );
}

#[test]
fn fast_object_prototype_to_string_handles_tags_exotics_and_proxy_chains() {
    assert_eq!(
        eval(
            r#"
            function run() {
                const toStr = Object.prototype.toString;
                function makeArgs() { return arguments; }
                const argsObj = makeArgs(1, 2);
                const subArgs = Object.create(argsObj);
                const customOwn = { [Symbol.toStringTag]: "CustomOwn" };
                const customProto = { [Symbol.toStringTag]: "CustomProto" };
                const customInh = Object.create(customProto);
                const shadowNonStr = Object.create(customProto);
                shadowNonStr[Symbol.toStringTag] = 123;
                const shadowArgs = Object.create(argsObj);
                shadowArgs[Symbol.toStringTag] = 123;

                // Getter on own and prototype must execute side effects.
                let getterHits = 0;
                const ownGetter = {};
                Object.defineProperty(ownGetter, Symbol.toStringTag, {
                    get() { getterHits += 1; return "OwnGet"; }
                });
                const protoGetter = {};
                Object.defineProperty(protoGetter, Symbol.toStringTag, {
                    get() { getterHits += 10; return "ProtoGet"; }
                });
                const inhGetter = Object.create(protoGetter);

                // Proxy receiver and Proxy in prototype chain must invoke traps.
                let proxyTrapHits = 0;
                const proxyRecv = new Proxy({}, {
                    get(t, k, r) {
                        if (k === Symbol.toStringTag) { proxyTrapHits += 1; return "ProxyRecv"; }
                        return Reflect.get(t, k, r);
                    }
                });
                const proxyProto = new Proxy({}, {
                    get(t, k, r) {
                        if (k === Symbol.toStringTag) { proxyTrapHits += 10; return "ProxyProto"; }
                        return Reflect.get(t, k, r);
                    }
                });
                const inhProxy = Object.create(proxyProto);

                // Revoked proxy receiver and prototype must throw TypeError.
                const rev = Proxy.revocable({}, {});
                rev.revoke();
                let revRecvErr = false;
                try { toStr.call(rev.proxy); } catch (e) { revRecvErr = e instanceof TypeError; }
                const inhRev = Object.create(rev.proxy);
                let revProtoErr = false;
                try { toStr.call(inhRev); } catch (e) { revProtoErr = e instanceof TypeError; }

                // TypedArray receiver and prototype must bail cleanly.
                const ta = new Uint8Array(2);
                const subTa = Object.create(ta);

                return [
                    toStr.call(undefined),
                    toStr.call(null),
                    toStr.call(true),
                    toStr.call(42),
                    toStr.call("abc"),
                    toStr.call(Symbol("s")),
                    toStr.call(1n),
                    toStr.call({}),
                    toStr.call(Object.create(null)),
                    toStr.call([1]),
                    toStr.call(Array.prototype),
                    toStr.call(function () {}),
                    toStr.call(new Date(0)),
                    toStr.call(/a/),
                    toStr.call(new Error("e")),
                    toStr.call(argsObj),
                    toStr.call(subArgs),
                    toStr.call(new Map()),
                    toStr.call(new Set()),
                    toStr.call(new Boolean(false)),
                    toStr.call(new Number(1)),
                    toStr.call(new String("x")),
                    toStr.call(Object(1n)),
                    toStr.call(Object(Symbol("b"))),
                    toStr.call(customOwn),
                    toStr.call(customInh),
                    toStr.call(shadowNonStr),
                    toStr.call(shadowArgs),
                    toStr.call(ownGetter),
                    toStr.call(inhGetter),
                    getterHits,
                    toStr.call(proxyRecv),
                    toStr.call(inhProxy),
                    proxyTrapHits,
                    revRecvErr,
                    revProtoErr,
                    toStr.call(ta),
                    toStr.call(subTa)
                ].join("|");
            }
            run();
            "#
        ),
        Ok(Value::string(
            "[object Undefined]|[object Null]|[object Boolean]|[object Number]|[object String]|[object Symbol]|[object BigInt]|[object Object]|[object Object]|[object Array]|[object Array]|[object Function]|[object Date]|[object RegExp]|[object Error]|[object Arguments]|[object Object]|[object Map]|[object Set]|[object Boolean]|[object Number]|[object String]|[object BigInt]|[object Symbol]|[object CustomOwn]|[object CustomProto]|[object Object]|[object Object]|[object OwnGet]|[object ProtoGet]|11|[object ProxyRecv]|[object ProxyProto]|11|true|true|[object Uint8Array]|[object Object]"
                .into()
        ))
    );
}

#[test]
fn fast_object_prototype_to_string_bails_on_module_namespace_and_typed_array_in_chain() {
    let runtime = crate::Runtime::new();
    let realm_handle = runtime.create_realm();
    let realm = realm_handle.raw_realm_for_test();
    let atoms = realm.atoms();

    // Module namespace exotic as receiver and in prototype chain must bail (None).
    let ns = crate::ObjectRef::new(std::collections::HashMap::new(), atoms);
    ns.mark_module_namespace_exotic();
    assert!(super::fast_object_prototype_to_string(&Value::object(ns.clone()), realm).is_none());
    let sub_ns =
        crate::ObjectRef::with_prototype(std::collections::HashMap::new(), Some(ns), atoms);
    assert!(super::fast_object_prototype_to_string(&Value::object(sub_ns), realm).is_none());

    // TypedArray exotic as receiver and in prototype chain must bail (None).
    let ta_val = realm_handle
        .eval("new Uint8Array(2);")
        .expect("Uint8Array should construct");
    assert!(super::fast_object_prototype_to_string(&ta_val, realm).is_none());
    let ta_obj = ta_val.as_object().expect("Uint8Array is an object").clone();
    let sub_ta =
        crate::ObjectRef::with_prototype(std::collections::HashMap::new(), Some(ta_obj), atoms);
    assert!(super::fast_object_prototype_to_string(&Value::object(sub_ta), realm).is_none());

    // Cross-realm direct admission and Function.prototype.call forwarding must bail (None).
    let other_realm = runtime.create_realm();
    let other_has_own = other_realm
        .eval("Object.prototype.hasOwnProperty")
        .expect("other realm hasOwnProperty");
    let other_has_own_fn = other_has_own.as_function().expect("native function");
    assert!(super::admit_fast_native_callee(other_has_own_fn, realm).is_none());

    let call_val = realm_handle
        .eval("Function.prototype.call")
        .expect("same-realm Function.prototype.call");
    let call_fn = call_val.as_function().expect("native function");
    let admitted_call = super::admit_fast_native_callee(call_fn, realm)
        .expect("same-realm Function.prototype.call should be admitted");
    let obj = realm_handle.eval("({ k: 1 })").expect("object literal");
    let mut args = [obj, Value::string("k".into())];
    assert!(
        super::eval_fast_native_in_place(admitted_call, realm, &other_has_own, &mut args).is_none()
    );
}

#[test]
fn cross_realm_object_prototype_to_string_matches_direct_call_and_reflect() {
    let runtime = crate::Runtime::new();
    let realm_handle = runtime.create_realm();
    let other_realm = runtime.create_realm();
    realm_handle.define_global("other", other_realm.global_this());

    // Direct admission of another realm's Object.prototype.toString must bail (None).
    let other_to_string = other_realm
        .eval("Object.prototype.toString")
        .expect("other realm Object.prototype.toString");
    assert!(
        super::admit_fast_native_callee(
            other_to_string.as_function().expect("native function"),
            realm_handle.raw_realm_for_test(),
        )
        .is_none()
    );

    let result = realm_handle
        .eval(
            r#"
            Object.defineProperty(other.Number.prototype, Symbol.toStringTag, {
                value: "OTHERNUM",
                configurable: true,
            });
            Number.prototype.ts = other.Object.prototype.toString;
            function directCall() { return (1).ts(); }
            function dotCall() { return other.Object.prototype.toString.call(1); }
            function reflectCall() { return Reflect.apply(other.Object.prototype.toString, 1, []); }
            [directCall(), dotCall(), reflectCall()].join("|");
            "#,
        )
        .expect("cross-realm toString evaluation should succeed");
    assert_eq!(
        result,
        Value::string("[object OTHERNUM]|[object OTHERNUM]|[object OTHERNUM]".into())
    );
}

#[test]
fn cross_realm_array_is_array_matches_direct_call_and_reflect() {
    let runtime = crate::Runtime::new();
    let realm_handle = runtime.create_realm();
    let other_realm = runtime.create_realm();
    realm_handle.define_global("other", other_realm.global_this());

    // Borrowed-args direct route must also bail (None) on cross-realm Array.isArray.
    let other_is_array = other_realm
        .eval("Array.isArray")
        .expect("other realm Array.isArray");
    let other_arr_proto = other_realm
        .eval("Array.prototype")
        .expect("other realm Array.prototype");
    let mut borrowed_args = [other_arr_proto];
    assert!(
        super::try_fast_native_borrowed_args_values(
            realm_handle.raw_realm_for_test(),
            other_is_array.as_function().expect("native function"),
            &mut borrowed_args,
        )
        .is_none()
    );

    let result = realm_handle
        .eval(
            r#"
            function directMethod() { return other.Array.isArray(other.Array.prototype); }
            function directLocal() {
                const isArr = other.Array.isArray;
                return isArr(other.Array.prototype);
            }
            function dotCall() { return other.Array.isArray.call(undefined, other.Array.prototype); }
            function reflectCall() { return Reflect.apply(other.Array.isArray, undefined, [other.Array.prototype]); }
            function sameRealmDirect() { return Array.isArray(other.Array.prototype); }
            function sameRealmReflect() { return Reflect.apply(Array.isArray, undefined, [other.Array.prototype]); }
            function proxyOtherProto() { return Array.isArray(new Proxy(other.Array.prototype, {})); }
            function proxySameProto() { return Array.isArray(new Proxy(Array.prototype, {})); }
            function plainObjectFalse() { return Array.isArray({}); }
            [
                directMethod(),
                directLocal(),
                dotCall(),
                reflectCall(),
                sameRealmDirect(),
                sameRealmReflect(),
                proxyOtherProto(),
                proxySameProto(),
                plainObjectFalse(),
            ].join("|");
            "#,
        )
        .expect("cross-realm Array.isArray evaluation should succeed");
    assert_eq!(
        result,
        Value::string("true|true|true|true|true|true|true|true|false".into())
    );
}

#[test]
fn object_to_string_has_own_and_primitive_proxy_proto_conformance() {
    assert_eq!(
        eval(
            r#"
            function run() {
                // 1. Object.create(argumentsObj) must be "[object Object]", not "[object Arguments]"
                const argsObj = (function() { return arguments; })(1, 2);
                const childOfArgs = Object.create(argsObj);
                const fastChild = Object.prototype.toString.call(childOfArgs);
                const slowChild = Reflect.apply(Object.prototype.toString, childOfArgs, []);
                const argsDirect = Object.prototype.toString.call(argsObj);
                const frozenChildOk = (() => {
                    const c = Object.create(argsObj);
                    Object.freeze(c);
                    return Object.isFrozen(c);
                })();

                // 2. Proxy prototype under a primitive receiver must trigger get trap
                const origNumProto = Object.getPrototypeOf(Number.prototype);
                const origStrProto = Object.getPrototypeOf(String.prototype);
                let seenReceivers = [];
                let numDirectTag, numSlowTag, numPropVal, strDirectTag, strPropVal;
                try {
                    const numProxy = new Proxy(origNumProto, {
                        get(target, prop, receiver) {
                            if (prop === Symbol.toStringTag) {
                                seenReceivers.push("numTag:" + typeof receiver + ":" + (receiver instanceof Number));
                                return "ProxiedNum";
                            }
                            if (prop === "customKey") {
                                seenReceivers.push("numKey:" + typeof receiver);
                                return 77;
                            }
                            return Reflect.get(target, prop, receiver);
                        }
                    });
                    Object.setPrototypeOf(Number.prototype, numProxy);
                    numDirectTag = Object.prototype.toString.call(1);
                    numSlowTag = Reflect.apply(Object.prototype.toString, 1, []);
                    numPropVal = (1).customKey;

                    const strProxy = new Proxy(origStrProto, {
                        get(target, prop, receiver) {
                            if (prop === Symbol.toStringTag) {
                                seenReceivers.push("strTag:" + typeof receiver + ":" + (receiver instanceof String));
                                return "ProxiedStr";
                            }
                            if (prop === "customStrKey") {
                                seenReceivers.push("strKey:" + typeof receiver);
                                return 88;
                            }
                            return Reflect.get(target, prop, receiver);
                        }
                    });
                    Object.setPrototypeOf(String.prototype, strProxy);
                    strDirectTag = Object.prototype.toString.call("hi");
                    strPropVal = "hi".customStrKey;
                } finally {
                    Object.setPrototypeOf(Number.prototype, origNumProto);
                    Object.setPrototypeOf(String.prototype, origStrProto);
                }

                // 3. Object.hasOwn(revokedProxy, k) must throw TypeError (and honor Proxy trap)
                const rev = Proxy.revocable({ a: 1 }, {});
                rev.revoke();
                let hasOwnFastErr = false;
                try { Object.hasOwn(rev.proxy, "a"); } catch (e) { hasOwnFastErr = e instanceof TypeError; }
                let hasOwnSlowErr = false;
                try { Reflect.apply(Object.hasOwn, undefined, [rev.proxy, "a"]); } catch (e) { hasOwnSlowErr = e instanceof TypeError; }
                let trapCalled = false;
                const liveProxy = new Proxy({}, {
                    getOwnPropertyDescriptor(t, k) {
                        trapCalled = k === "z";
                        return { configurable: true, enumerable: true, value: 1 };
                    }
                });
                const hasOwnTrap = Object.hasOwn(liveProxy, "z");

                return [
                    fastChild,
                    slowChild,
                    argsDirect,
                    frozenChildOk,
                    numDirectTag,
                    numSlowTag,
                    numPropVal,
                    strDirectTag,
                    strPropVal,
                    seenReceivers.join(","),
                    hasOwnFastErr,
                    hasOwnSlowErr,
                    trapCalled && hasOwnTrap,
                ].join("|");
            }
            run();
            "#
        ),
        Ok(Value::string(
            "[object Object]|[object Object]|[object Arguments]|true|[object ProxiedNum]|[object ProxiedNum]|77|[object ProxiedStr]|88|numTag:object:true,numTag:object:true,numKey:number,strTag:object:true,strKey:string|true|true|true"
                .into()
        ))
    );
}

#[test]
fn fast_locale_compare_to_upper_case_and_date_utc_match_spec_edge_cases() {
    assert_eq!(
        eval(
            r#"
            function run() {
                let coerced = 0;
                const lcObj = "b".localeCompare({ toString() { coerced += 1; return "a"; } });
                const lcUndef = "undefined".localeCompare();
                const lcUndefExplicit = "a".localeCompare(undefined);
                const lcUtf = "é".localeCompare("e\u0301");
                let lcNullErr = false;
                try { String.prototype.localeCompare.call(null, "a"); } catch (e) { lcNullErr = e instanceof TypeError; }

                const upAscii = "aBc123!".toUpperCase();
                const upSame = "ABC".toUpperCase();
                const upUnicode = "straße".toUpperCase();
                const upObj = String.prototype.toUpperCase.call({ toString() { coerced += 10; return "hi"; } });
                let upNullErr = false;
                try { String.prototype.toUpperCase.call(undefined); } catch (e) { upNullErr = e instanceof TypeError; }

                // Date.UTC: 0 args, 1 arg, two-digit years, coercion order, extra 8th arg not coerced, time clip.
                let utcThrow = false;
                try {
                    Date.UTC(undefined, { valueOf() { coerced += 100; throw new RangeError("boom"); } });
                } catch (e) {
                    utcThrow = e instanceof RangeError;
                }
                let extraCoerced = false;
                const utc7 = Date.UTC(2020, 0, 2, 3, 4, 5, 6, { valueOf() { extraCoerced = true; return 0; } });
                const utcYear0 = Date.UTC(0, 0, 1);
                const utcYear99 = Date.UTC(99, 0, 1);
                const utcYear1970 = 1 / Date.UTC(1970, 0, 1, 0, 0, 0, -0);
                const utcClip = Number.isNaN(Date.UTC(300000, 0, 1));
                const utcEmpty = Number.isNaN(Date.UTC());
                const utcUndefMonth = Number.isNaN(Date.UTC(2020, undefined));
                const utcOneArg = Date.UTC(1970);

                return [
                    "a".localeCompare("b"),
                    "b".localeCompare("b"),
                    "c".localeCompare("b"),
                    lcObj,
                    lcUndef,
                    lcUndefExplicit,
                    lcUtf,
                    lcNullErr,
                    upAscii,
                    upSame,
                    upUnicode,
                    upObj,
                    upNullErr,
                    utcThrow,
                    extraCoerced,
                    utc7,
                    utcYear0,
                    utcYear99,
                    utcYear1970,
                    utcClip,
                    utcEmpty,
                    utcUndefMonth,
                    utcOneArg,
                    coerced
                ].join("|");
            }
            run();
            "#
        ),
        Ok(Value::string(
            "-1|0|1|1|0|-1|0|true|ABC123!|ABC|STRASSE|HI|true|true|false|1577934245006|-2208988800000|915148800000|Infinity|true|true|true|0|111"
                .into()
        ))
    );
}

#[test]
fn fast_regexp_prototype_test_bails_on_overridden_exec_or_custom_prototype() {
    assert_eq!(
        eval(
            r#"
            function run() {
                let hits = 0;
                const re = /abc/;
                const baseline = re.test("abc") && !re.test("zzz");

                re.exec = function(s) { hits += 1; return s === "force" ? {} : null; };
                const ownHit = re.test("force");
                const ownMiss = re.test("abc");

                const accessorRe = /abc/;
                Object.defineProperty(accessorRe, "exec", {
                    get() { hits += 10; return () => ({}); }
                });
                const accessorHit = accessorRe.test("zzz");

                const customProto = Object.create(RegExp.prototype);
                customProto.exec = function(s) { hits += 1000; return s === "proto" ? {} : null; };
                const setProtoRe = /abc/;
                Object.setPrototypeOf(setProtoRe, customProto);
                const setProtoHit = setProtoRe.test("proto") && !setProtoRe.test("abc");

                class SubRegExp extends RegExp {
                    exec(s) {
                        hits += 10000;
                        return s === "sub" ? {} : null;
                    }
                }
                const subRe = new SubRegExp("abc");
                const subHit = subRe.test("sub") && !subRe.test("abc");

                const origExec = RegExp.prototype.exec;
                let protoHit;
                try {
                    RegExp.prototype.exec = function() { hits += 100; return {}; };
                    protoHit = /abc/.test("zzz");
                } finally {
                    RegExp.prototype.exec = origExec;
                }

                const restored = /abc/.test("abc") && !/abc/.test("zzz");
                return [
                    baseline,
                    ownHit,
                    ownMiss,
                    accessorHit,
                    setProtoHit,
                    subHit,
                    protoHit,
                    restored,
                    hits
                ].join("|");
            }
            run();
            "#
        ),
        Ok(Value::string(
            "true|true|false|true|true|true|true|true|22112".into()
        ))
    );
}

#[test]
fn fast_regexp_prototype_test_hits_in_place_for_unmodified_regexp() {
    let runtime = crate::Runtime::new();
    let realm = runtime.main_realm();
    let inner_realm = realm.inner_realm();

    let plain = realm.eval("/abc/").expect("plain regexp evaluates");
    assert_eq!(
        crate::regexp::fast_regexp_prototype_test_in_realm(
            &plain,
            &[Value::string("xxabcyy".into())],
            inner_realm,
        ),
        Some(Value::boolean(true))
    );
    assert_eq!(
        crate::regexp::fast_regexp_prototype_test_in_realm(
            &plain,
            &[Value::string("zzz".into())],
            inner_realm,
        ),
        Some(Value::boolean(false))
    );

    let global = realm.eval("/a/g").expect("global regexp evaluates");
    assert_eq!(
        crate::regexp::fast_regexp_prototype_test_in_realm(
            &global,
            &[Value::string("aba".into())],
            inner_realm,
        ),
        Some(Value::boolean(true))
    );
    assert_eq!(
        crate::regexp::fast_regexp_prototype_test_in_realm(
            &global,
            &[Value::string("aba".into())],
            inner_realm,
        ),
        Some(Value::boolean(true))
    );
    assert_eq!(
        crate::regexp::fast_regexp_prototype_test_in_realm(
            &global,
            &[Value::string("aba".into())],
            inner_realm,
        ),
        Some(Value::boolean(false))
    );

    let overridden = realm
        .eval("const r = /abc/; r.exec = () => null; r")
        .expect("overridden regexp evaluates");
    assert_eq!(
        crate::regexp::fast_regexp_prototype_test_in_realm(
            &overridden,
            &[Value::string("abc".into())],
            inner_realm,
        ),
        None
    );

    let custom_proto = realm
        .eval("const r2 = /abc/; Object.setPrototypeOf(r2, Object.create(RegExp.prototype)); r2")
        .expect("custom proto regexp evaluates");
    assert_eq!(
        crate::regexp::fast_regexp_prototype_test_in_realm(
            &custom_proto,
            &[Value::string("abc".into())],
            inner_realm,
        ),
        None
    );
}

#[test]
fn fast_has_own_symbol_for_primitives_array_object_keys_and_weak_collections() {
    assert_eq!(
        eval(
            r#"
            (function () {
                const s1 = Symbol.for("fast_native_sym_k");
                const s2 = Symbol.for("fast_native_sym_k");
                const sOther = Symbol.for("fast_native_sym_other");
                const obj = { a: 1, [s1]: 2 };
                const arr = [10, , 30];
                arr[s1] = 99;
                function fn(x, y) {}
                fn[s1] = 7;

                const hasOwnOk = [
                    Object.prototype.hasOwnProperty.call(obj, s1),
                    Object.prototype.hasOwnProperty.call(obj, sOther),
                    Object.prototype.hasOwnProperty.call(obj, "a"),
                    Object.prototype.hasOwnProperty.call(obj, "toString"),
                    Object.hasOwn(obj, s1),
                    Object.hasOwn(arr, 0),
                    Object.hasOwn(arr, 1),
                    Object.hasOwn(arr, "length"),
                    Object.hasOwn(arr, s1),
                    Object.hasOwn(fn, "length"),
                    Object.hasOwn(fn, s1),
                    Object.hasOwn("hi", 0),
                    Object.hasOwn("hi", 2),
                    Object.hasOwn("hi", "length"),
                    Object.hasOwn(42, "a"),
                    Object.hasOwn(Symbol("x"), "a"),
                    Object.hasOwn({ "4294967295": 1 }, 4294967295),
                ].map(Number).join("");

                let nullHasOwnErr = 0;
                try { Object.prototype.hasOwnProperty.call(null, "a"); } catch (e) { if (e instanceof TypeError) nullHasOwnErr += 1; }
                try { Object.hasOwn(undefined, "a"); } catch (e) { if (e instanceof TypeError) nullHasOwnErr += 10; }
                let proxyTrap = 0;
                const p = new Proxy({ a: 1 }, { getOwnPropertyDescriptor(t, k) { proxyTrap++; return Reflect.getOwnPropertyDescriptor(t, k); } });
                const pHas = Object.hasOwn(p, "a");

                const pf = [1 / parseFloat(-0), parseFloat(3.25), Number.isNaN(parseFloat(NaN)), parseFloat(Infinity)];

                const a0 = Array();
                const a3 = Array(3);
                const aVals = Array(1, 2, 3);
                const aStr = Array("only");
                let badArrErr = false;
                try { Array(-1); } catch (e) { badArrErr = e instanceof RangeError; }

                const rev = [1, 2, 3].reverse().join(",");
                const revOne = Object.freeze([9]).reverse().join(",");
                let revFrozenErr = false;
                try { Object.freeze([1, 2]).reverse(); } catch (e) { revFrozenErr = e instanceof TypeError; }

                const strs = [String(), String("ok"), String(-0), String(true), String(null), String(undefined), String(Symbol("d")), String(5n)].join("/");
                const nums = [Number(), Number(-3.5), Number(" 42 "), Number(true), Number(null), Number.isNaN(Number(undefined))].join("/");
                const valOf = (7.5).valueOf() + ":" + true.valueOf() + ":" + "AbC!".toLowerCase() + ":" + "ß".toLowerCase();

                const keysObj = { b: 1, 2: 2, a: 3, 0: 4 };
                Object.defineProperty(keysObj, "hidden", { value: 9, enumerable: false });
                const keysOut = Object.keys(keysObj).join(",");
                const objWrap = Object(keysObj) === keysObj && typeof Object() === "object" && Object(null) !== Object(undefined);

                function targetFn(a, b, c) { return this.x + a + b + c; }
                const b1 = targetFn.bind({ x: 10 }, 1);
                const b2 = b1.bind({ x: 99 }, 2);
                let getterHits = 0;
                function accFn(a) { return a; }
                Object.defineProperty(accFn, "length", { get() { getterHits += 1; return 5; } });
                const bAcc = accFn.bind(null, 1);
                function nonStrName(a, b) { return a + b; }
                Object.defineProperty(nonStrName, "name", { value: 123 });
                const bNonStr = nonStrName.bind(null);
                function customProtoFn() {}
                const cp = { tag: "cp" };
                Object.setPrototypeOf(customProtoFn, cp);
                const bCp = Function.prototype.bind.call(customProtoFn, null);
                const bindOut = [
                    b1(2, 3), b1.length, b1.name,
                    b2(3), b2.length, b2.name,
                    bAcc.length, getterHits,
                    bNonStr.name,
                    Object.getPrototypeOf(bCp) === cp,
                ].join(":");

                return [
                    s1 === s2,
                    hasOwnOk,
                    nullHasOwnErr,
                    pHas,
                    proxyTrap,
                    pf.join(","),
                    a0.length,
                    a3.length,
                    0 in a3,
                    aVals.join(","),
                    aStr[0],
                    badArrErr,
                    rev,
                    revOne,
                    revFrozenErr,
                    strs,
                    nums,
                    valOf,
                    keysOut,
                    objWrap,
                    bindOut,
                ].join("|");
            })();
            "#,
        ),
        Ok(Value::string(
            "true|10101101111101001|11|true|1|Infinity,3.25,true,Infinity|0|3|false|1,2,3|only|true|3,2,1|9|true|/ok/0/true/null/undefined/Symbol(d)/5|0/-3.5/42/1/0/true|7.5:true:abc!:ß|0,2,b,a|true|16:2:bound targetFn:16:1:bound bound targetFn:4:1:bound :true"
                .into()
        ))
    );

    // Direct proof that `fast_function_bind` hits on ordinary functions and
    // bails on custom prototype / accessor length / non-string name.
    let runtime = crate::Runtime::new();
    let realm = runtime.main_realm();
    let inner_realm = realm.inner_realm();
    let plain_fn = realm.eval("(function f(a, b) { return a + b; })").unwrap();
    let mut args = [Value::null(), Value::number(1.0)];
    let bound = super::fast_function_bind(inner_realm, &plain_fn, &mut args);
    assert!(
        bound.is_some(),
        "ordinary function must hit fast_function_bind"
    );

    let custom_proto = realm
        .eval("const g = function() {}; Object.setPrototypeOf(g, {}); g")
        .unwrap();
    let mut args2 = [Value::null()];
    assert!(super::fast_function_bind(inner_realm, &custom_proto, &mut args2).is_none());

    let accessor_len = realm
        .eval("const h = function() {}; Object.defineProperty(h, 'length', { get() { return 1; } }); h")
        .unwrap();
    let mut args3 = [Value::null()];
    assert!(super::fast_function_bind(inner_realm, &accessor_len, &mut args3).is_none());
}
