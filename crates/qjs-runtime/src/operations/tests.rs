use num_bigint::BigInt;

use super::*;
use crate::JsString;

#[test]
fn eval_binary_without_env_matches_strict_and_loose_equality_invariants() {
    let obj_a = crate::eval("({})").expect("obj a");
    let obj_b = crate::eval("({})").expect("obj b");
    let sym_a = crate::eval("Symbol('a')").expect("sym a");
    let sym_b = crate::eval("Symbol('b')").expect("sym b");
    let func = crate::eval("(function () {})").expect("fn");
    let html_dda = crate::eval_test262("__quickjsRustIsHTMLDDA").expect("html dda");

    // Strict equality: NaN, +0/-0, BigInt, strings, objects, cross-type.
    assert_eq!(
        eval_binary_without_env(
            &Value::number(f64::NAN),
            BinaryOp::StrictEq,
            &Value::number(f64::NAN)
        ),
        Some(Value::boolean(false))
    );
    assert_eq!(
        eval_binary_without_env(
            &Value::number(f64::NAN),
            BinaryOp::StrictNe,
            &Value::number(f64::NAN)
        ),
        Some(Value::boolean(true))
    );
    assert_eq!(
        eval_binary_without_env(
            &Value::number(0.0),
            BinaryOp::StrictEq,
            &Value::number(-0.0)
        ),
        Some(Value::boolean(true))
    );
    assert_eq!(
        eval_binary_without_env(
            &Value::bigint(BigInt::from(42)),
            BinaryOp::StrictEq,
            &Value::bigint(BigInt::from(42))
        ),
        Some(Value::boolean(true))
    );
    assert_eq!(
        eval_binary_without_env(
            &Value::bigint(BigInt::from(42)),
            BinaryOp::StrictEq,
            &Value::number(42.0)
        ),
        Some(Value::boolean(false))
    );
    assert_eq!(
        eval_binary_without_env(
            &Value::string(JsString::from("abc")),
            BinaryOp::StrictEq,
            &Value::string(JsString::from("abc"))
        ),
        Some(Value::boolean(true))
    );
    assert_eq!(
        eval_binary_without_env(
            &Value::string(JsString::from("abc")),
            BinaryOp::StrictEq,
            &Value::string(JsString::from("abd"))
        ),
        Some(Value::boolean(false))
    );

    // Loose equality vs null/undefined: non-Function returns false/true,
    // Function (including IsHTMLDDA) returns None so abstract_eq runs.
    assert_eq!(
        eval_binary_without_env(
            const { &Value::null() },
            BinaryOp::Eq,
            const { &Value::undefined() }
        ),
        Some(Value::boolean(true))
    );
    assert_eq!(
        eval_binary_without_env(&obj_a, BinaryOp::Eq, const { &Value::null() }),
        Some(Value::boolean(false))
    );
    assert_eq!(
        eval_binary_without_env(const { &Value::undefined() }, BinaryOp::Ne, &obj_a),
        Some(Value::boolean(true))
    );
    assert_eq!(
        eval_binary_without_env(&sym_a, BinaryOp::Eq, const { &Value::null() }),
        Some(Value::boolean(false))
    );
    assert_eq!(
        eval_binary_without_env(&func, BinaryOp::Eq, const { &Value::null() }),
        Some(Value::boolean(false))
    );
    assert_eq!(
        eval_binary_without_env(const { &Value::undefined() }, BinaryOp::Ne, &func),
        Some(Value::boolean(true))
    );
    assert_eq!(
        eval_binary_without_env(&html_dda, BinaryOp::Eq, const { &Value::null() }),
        Some(Value::boolean(true))
    );
    assert_eq!(
        eval_binary_without_env(const { &Value::null() }, BinaryOp::Eq, &html_dda),
        Some(Value::boolean(true))
    );
    assert_eq!(
        eval_binary_without_env(&html_dda, BinaryOp::Ne, const { &Value::undefined() }),
        Some(Value::boolean(false))
    );

    // Same-family object and symbol equality vs mixed symbol/object fallback.
    assert_eq!(
        eval_binary_without_env(&obj_a, BinaryOp::Eq, &obj_a),
        Some(Value::boolean(true))
    );
    assert_eq!(
        eval_binary_without_env(&obj_a, BinaryOp::Eq, &obj_b),
        Some(Value::boolean(false))
    );
    assert_eq!(
        eval_binary_without_env(&sym_a, BinaryOp::Eq, &sym_a),
        Some(Value::boolean(true))
    );
    assert_eq!(
        eval_binary_without_env(&sym_a, BinaryOp::Eq, &sym_b),
        Some(Value::boolean(false))
    );
    // Symbol vs non-symbol Object must fall back so `sym == Object(sym)` invokes ToPrimitive.
    assert_eq!(eval_binary_without_env(&sym_a, BinaryOp::Eq, &obj_a), None);
    assert_eq!(eval_binary_without_env(&obj_a, BinaryOp::Ne, &sym_a), None);
}

#[test]
fn eval_instanceof_without_env_handles_ordinary_and_exotic_bails() {
    let runtime = crate::Runtime::new();
    let realm_handle = runtime.create_realm();
    let realm = realm_handle.raw_realm_for_test();
    let atoms = realm.atoms();

    let ctor = realm_handle
        .eval("function C() {}; C")
        .expect("constructor");
    let inst = realm_handle.eval("new C()").expect("instance");
    let plain = realm_handle.eval("({})").expect("plain object");
    let sub_ctor = realm_handle
        .eval("class Base {}; class Sub extends Base {}; Sub")
        .expect("subclass");
    let base_ctor = realm_handle.eval("Base").expect("base class");
    let sub_inst = realm_handle.eval("new Sub()").expect("sub instance");

    // Ordinary true/false and subclass chain.
    assert_eq!(eval_instanceof_without_env(&inst, &ctor), Some(true));
    assert_eq!(eval_instanceof_without_env(&plain, &ctor), Some(false));
    assert_eq!(
        eval_instanceof_without_env(&sub_inst, &sub_ctor),
        Some(true)
    );
    assert_eq!(
        eval_instanceof_without_env(&sub_inst, &base_ctor),
        Some(true)
    );
    assert_eq!(eval_instanceof_without_env(&plain, &sub_ctor), Some(false));

    // Non-object LHS returns Some(false) even when `.prototype` is missing/accessor.
    let arrow = realm_handle.eval("() => {}").expect("arrow");
    let sym = realm_handle.eval("Symbol('s')").expect("symbol");
    for prim in [
        Value::null(),
        Value::undefined(),
        Value::number(42.0),
        Value::boolean(true),
        Value::string("x".into()),
        sym,
    ] {
        assert_eq!(eval_instanceof_without_env(&prim, &arrow), Some(false));
    }
    // Object LHS against non-constructor arrow must bail (None) so slow path throws TypeError.
    assert_eq!(eval_instanceof_without_env(&plain, &arrow), None);

    // Non-function RHS, bound, generator, async, custom @@hasInstance, non-object prototype must bail (None).
    let bound = realm_handle.eval("C.bind(null)").expect("bound");
    let gen_fn = realm_handle.eval("function* g() {}; g").expect("gen");
    let async_fn = realm_handle
        .eval("async function a() {}; a")
        .expect("async");
    let custom_own = realm_handle
        .eval("function H() {}; Object.defineProperty(H, Symbol.hasInstance, { value: () => false }); H")
        .expect("custom own");
    let custom_inh = realm_handle
        .eval("const hp = { [Symbol.hasInstance]() { return true; } }; function HI() {}; Object.setPrototypeOf(HI, hp); HI")
        .expect("custom inherited");
    let non_obj_proto = realm_handle
        .eval("function NP() {}; NP.prototype = 123; NP")
        .expect("non-obj proto");
    assert_eq!(eval_instanceof_without_env(&plain, &plain), None);
    assert_eq!(eval_instanceof_without_env(&inst, &bound), None);
    assert_eq!(eval_instanceof_without_env(&plain, &gen_fn), None);
    assert_eq!(eval_instanceof_without_env(&plain, &async_fn), None);
    assert_eq!(eval_instanceof_without_env(&plain, &custom_own), None);
    assert_eq!(eval_instanceof_without_env(&plain, &custom_inh), None);
    assert_eq!(eval_instanceof_without_env(&plain, &non_obj_proto), None);

    // Same-realm and cross-realm Array/Date instances resolve accurately via seed prototypes.
    let arr = realm_handle.eval("[1, 2]").expect("array");
    let arr_ctor = realm_handle.eval("Array").expect("Array");
    assert_eq!(eval_instanceof_without_env(&arr, &arr_ctor), Some(true));

    let other_realm = runtime.create_realm();
    let other_arr = other_realm.eval("[1, 2]").expect("other Array inst");
    let other_arr_ctor = other_realm.eval("Array").expect("other Array ctor");
    assert_eq!(
        eval_instanceof_without_env(&other_arr, &arr_ctor),
        Some(false)
    );
    assert_eq!(
        eval_instanceof_without_env(&other_arr, &other_arr_ctor),
        Some(true)
    );
    let other_date = other_realm.eval("new Date()").expect("other Date inst");
    let other_date_ctor = other_realm.eval("Date").expect("other Date ctor");
    let date_ctor = realm_handle.eval("Date").expect("Date ctor");
    assert_eq!(
        eval_instanceof_without_env(&other_date, &date_ctor),
        Some(false)
    );
    assert_eq!(
        eval_instanceof_without_env(&other_date, &other_date_ctor),
        Some(true)
    );

    // Proxy in every position must bail (None).
    let proxy_lhs = realm_handle.eval("new Proxy({}, {})").expect("proxy lhs");
    let proxy_chain_lhs = realm_handle
        .eval("Object.create(new Proxy({}, {}))")
        .expect("proxy chain lhs");
    let proxy_rhs = realm_handle.eval("new Proxy(C, {})").expect("proxy rhs");
    let proxy_chain_rhs = realm_handle
        .eval("function PR() {}; Object.setPrototypeOf(PR, new Proxy({}, {})); PR")
        .expect("proxy chain rhs");
    let proxy_proto_rhs = realm_handle
        .eval("function PP() {}; PP.prototype = new Proxy({}, {}); PP")
        .expect("proxy proto rhs");
    assert_eq!(eval_instanceof_without_env(&proxy_lhs, &ctor), None);
    assert_eq!(eval_instanceof_without_env(&proxy_chain_lhs, &ctor), None);
    assert_eq!(eval_instanceof_without_env(&plain, &proxy_rhs), None);
    assert_eq!(eval_instanceof_without_env(&plain, &proxy_chain_rhs), None);
    assert_eq!(eval_instanceof_without_env(&plain, &proxy_proto_rhs), None);

    // Module namespace exotic in LHS, LHS chain, RHS chain, and `.prototype` must bail (None).
    let ns = crate::ObjectRef::new(std::collections::HashMap::new(), atoms);
    ns.mark_module_namespace_exotic();
    let sub_ns =
        crate::ObjectRef::with_prototype(std::collections::HashMap::new(), Some(ns.clone()), atoms);
    assert_eq!(
        eval_instanceof_without_env(&Value::object(ns.clone()), &ctor),
        None
    );
    assert_eq!(
        eval_instanceof_without_env(&Value::object(sub_ns), &ctor),
        None
    );
    let ns_rhs = realm_handle.eval("function NSR() {}; NSR").expect("ns rhs");
    ns_rhs
        .as_function()
        .expect("function")
        .set_internal_prototype_slot(Some(crate::Prototype::Object(ns.clone())))
        .expect("set proto");
    assert_eq!(eval_instanceof_without_env(&plain, &ns_rhs), None);
    let ns_proto_rhs = realm_handle
        .eval("function NSP() {}; NSP")
        .expect("ns proto rhs");
    ns_proto_rhs
        .as_function()
        .expect("function")
        .define_property(
            "prototype".to_owned(),
            crate::Property::data(Value::object(ns), true, false, false),
        );
    assert_eq!(eval_instanceof_without_env(&plain, &ns_proto_rhs), None);

    // TypedArray exotic in LHS, LHS chain, RHS chain, and `.prototype` must bail (None).
    let ta_val = realm_handle.eval("new Uint8Array(2)").expect("typed array");
    let ta_obj = ta_val.as_object().expect("typed array object").clone();
    let sub_ta = crate::ObjectRef::with_prototype(
        std::collections::HashMap::new(),
        Some(ta_obj.clone()),
        atoms,
    );
    assert_eq!(eval_instanceof_without_env(&ta_val, &ctor), None);
    assert_eq!(
        eval_instanceof_without_env(&Value::object(sub_ta), &ctor),
        None
    );
    let ta_rhs = realm_handle.eval("function TAR() {}; TAR").expect("ta rhs");
    ta_rhs
        .as_function()
        .expect("function")
        .set_internal_prototype_slot(Some(crate::Prototype::Object(ta_obj.clone())))
        .expect("set proto");
    assert_eq!(eval_instanceof_without_env(&plain, &ta_rhs), None);
    let ta_proto_rhs = realm_handle
        .eval("function TAP() {}; TAP")
        .expect("ta proto rhs");
    ta_proto_rhs
        .as_function()
        .expect("function")
        .define_property(
            "prototype".to_owned(),
            crate::Property::data(Value::object(ta_obj), true, false, false),
        );
    assert_eq!(eval_instanceof_without_env(&plain, &ta_proto_rhs), None);
}

#[test]
fn instanceof_fast_path_preserves_spec_order_proxies_and_custom_has_instance() {
    let out = crate::eval(
        r#"
        (function() {
            "use strict";
            let log = [];

            // 1. Primitive LHS must return false before reading `.prototype` getter.
            const ThrowProto = () => {};
            Object.defineProperty(ThrowProto, "prototype", {
                get() { log.push("proto-get"); return {}; }
            });
            const primRes = [
                null instanceof ThrowProto,
                undefined instanceof ThrowProto,
                1 instanceof ThrowProto,
                "a" instanceof ThrowProto,
                false instanceof ThrowProto,
                1n instanceof ThrowProto,
                Symbol() instanceof ThrowProto,
            ];
            if (log.length !== 0) throw new Error("prototype getter ran for primitive");

            // Object LHS must invoke `.prototype` getter.
            const objRes = ({}) instanceof ThrowProto;
            if (objRes !== false || log.join(",") !== "proto-get") {
                throw new Error("prototype getter did not run for object");
            }

            // 2. Custom Symbol.hasInstance (own, inherited, getter, non-callable, null/undefined).
            function CustomOwn() {}
            Object.defineProperty(CustomOwn, Symbol.hasInstance, {
                value(v) { log.push("own:" + typeof v); return v === 7; }
            });
            const ownHit = (7 instanceof CustomOwn) && !(8 instanceof CustomOwn);

            const protoWithGetter = {};
            Object.defineProperty(protoWithGetter, Symbol.hasInstance, {
                get() {
                    log.push("inh-get");
                    return (v) => v === "ok";
                }
            });
            function CustomInh() {}
            Object.setPrototypeOf(CustomInh, protoWithGetter);
            const inhHit = ("ok" instanceof CustomInh) && !("no" instanceof CustomInh);

            function NullProtoFn() {}
            Object.setPrototypeOf(NullProtoFn, null);
            const npInst = Object.create(NullProtoFn.prototype);
            const npHit = (npInst instanceof NullProtoFn) && !({} instanceof NullProtoFn);

            // 3. Proxy traps on LHS, LHS chain, RHS, RHS chain, and revoked proxies.
            let traps = 0;
            const pLhs = new Proxy({}, {
                getPrototypeOf(t) { traps += 1; return Object.getPrototypeOf(t); }
            });
            const pChainLhs = Object.create(new Proxy({}, {
                getPrototypeOf(t) { traps += 10; return Object.getPrototypeOf(t); }
            }));
            function Plain() {}
            const pRhs = new Proxy(Plain, {
                get(t, k, r) {
                    if (k === Symbol.hasInstance) {
                        traps += 100;
                        return () => false;
                    }
                    return Reflect.get(t, k, r);
                }
            });
            const pChainRhs = function() {};
            Object.setPrototypeOf(pChainRhs, new Proxy({}, {
                get(t, k, r) {
                    if (k === Symbol.hasInstance) traps += 1000;
                    return Reflect.get(t, k, r);
                }
            }));
            const pRes = [
                pLhs instanceof Plain,
                pChainLhs instanceof Plain,
                ({}) instanceof pRhs,
                ({}) instanceof pChainRhs,
            ];

            const rev = Proxy.revocable({}, {});
            rev.revoke();
            let revErr = 0;
            try { void (rev.proxy instanceof Plain); } catch (e) { if (e instanceof TypeError) revErr += 1; }
            try { void (Object.create(rev.proxy) instanceof Plain); } catch (e) { if (e instanceof TypeError) revErr += 10; }
            const revFn = Proxy.revocable(Plain, {});
            revFn.revoke();
            try { void (({}) instanceof revFn.proxy); } catch (e) { if (e instanceof TypeError) revErr += 100; }

            // 4. Deep prototype chain (> 64 links) still returns exact true/false.
            function Deep() {}
            let deepObj = Object.create(Deep.prototype);
            for (let i = 0; i < 80; i++) deepObj = Object.create(deepObj);
            const deepHit = deepObj instanceof Deep;

            return [
                primRes.every(x => x === false),
                ownHit,
                inhHit,
                npHit,
                pRes.every(x => x === false),
                traps,
                revErr,
                deepHit,
                log.join("|"),
            ].join(":");
        })();
        "#,
    )
    .expect("instanceof spec test");
    assert_eq!(
        out,
        Value::string(
            "true:true:true:true:true:1111:111:true:proto-get|own:number|own:number|inh-get|inh-get"
                .into()
        )
    );
}

#[test]
fn eval_binary_without_env_primitive_relational_preserves_symbol_string_and_object_semantics() {
    use super::eval_binary_without_env;
    use qjs_ast::BinaryOp::{Ge, Gt, Le, Lt};

    let ops = [Lt, Le, Gt, Ge];
    let undef = Value::undefined();
    let non_object_prims = [
        Value::undefined(),
        Value::null(),
        Value::boolean(false),
        Value::boolean(true),
        Value::number(0.0),
        Value::number(f64::NAN),
        Value::string_from_utf8("1"),
        Value::bigint(num_bigint::BigInt::from(1)),
    ];
    for prim in &non_object_prims {
        for op in ops {
            assert_eq!(
                eval_binary_without_env(&undef, op, prim),
                Some(Value::boolean(false))
            );
            assert_eq!(
                eval_binary_without_env(prim, op, &undef),
                Some(Value::boolean(false))
            );
        }
    }

    // Number / Boolean / Null direct f64 relational comparison
    assert_eq!(
        eval_binary_without_env(&Value::null(), Lt, &Value::number(1.0)),
        Some(Value::boolean(true))
    );
    assert_eq!(
        eval_binary_without_env(&Value::null(), Le, &Value::number(0.0)),
        Some(Value::boolean(true))
    );
    assert_eq!(
        eval_binary_without_env(&Value::null(), Ge, &Value::number(-0.0)),
        Some(Value::boolean(true))
    );
    assert_eq!(
        eval_binary_without_env(&Value::boolean(true), Gt, &Value::boolean(false)),
        Some(Value::boolean(true))
    );
    assert_eq!(
        eval_binary_without_env(&Value::boolean(true), Ge, &Value::number(1.0)),
        Some(Value::boolean(true))
    );
    assert_eq!(
        eval_binary_without_env(&Value::number(f64::NAN), Le, &Value::null()),
        Some(Value::boolean(false))
    );
    assert_eq!(
        eval_binary_without_env(&Value::boolean(false), Gt, &Value::number(f64::NAN)),
        Some(Value::boolean(false))
    );

    // Both-operands-are-strings path stays intact
    assert_eq!(
        eval_binary_without_env(
            &Value::string_from_utf8("a"),
            Lt,
            &Value::string_from_utf8("b")
        ),
        Some(Value::boolean(true))
    );
    assert_eq!(
        eval_binary_without_env(
            &Value::string_from_utf8("10"),
            Lt,
            &Value::string_from_utf8("2")
        ),
        Some(Value::boolean(true))
    );
    assert_eq!(
        eval_binary_without_env(
            &Value::string_from_utf8("ab"),
            Ge,
            &Value::string_from_utf8("ab")
        ),
        Some(Value::boolean(true))
    );

    // Symbol primitives (represented as Object) and ordinary Objects MUST return None
    // so `ToNumber(Symbol)` TypeError and `ToPrimitive` run via `eval_relational`.
    let sym = crate::eval("Symbol('rel')").expect("symbol");
    let obj = crate::eval("({ valueOf() { return 1; } })").expect("object");
    for other in [
        &undef,
        &Value::number(1.0),
        &Value::null(),
        &Value::boolean(true),
        &Value::string_from_utf8("1"),
    ] {
        for op in ops {
            assert_eq!(eval_binary_without_env(&sym, op, other), None);
            assert_eq!(eval_binary_without_env(other, op, &sym), None);
            assert_eq!(eval_binary_without_env(&obj, op, other), None);
            assert_eq!(eval_binary_without_env(other, op, &obj), None);
        }
    }

    // End-to-end JS verification including TypeError on Symbol and ToPrimitive ordering with undefined.
    let out = crate::eval(
        r#"
        const results = [];
        results.push(1 < undefined, 1 <= undefined, 1 > undefined, 1 >= undefined);
        results.push(undefined < 1, undefined <= 1, undefined > 1, undefined >= 1);
        results.push(undefined < "1", "1" <= undefined, undefined < 1n, 1n >= undefined);
        results.push(null < 1, null <= 0, null >= 0, null > 0);
        results.push(true > false, true >= 1, false <= -0, NaN <= null, NaN >= true);
        results.push("a" < "b", "b" <= "b", "10" < "2", "z" > "a");

        let symThrows = 0;
        const s = Symbol("s");
        for (const fn of [
            () => s < undefined,
            () => undefined < s,
            () => s <= 0,
            () => 0 >= s,
            () => s > null,
            () => true < s,
            () => s < s,
        ]) {
            try { fn(); } catch (e) { if (e instanceof TypeError) symThrows++; }
        }

        let log = [];
        const probe = { valueOf() { log.push("v"); return 5; } };
        const p1 = undefined < probe;
        const p2 = probe < undefined;

        `${results.map(Number).join("")}|${symThrows}|${p1}:${p2}:${log.join("")}`;
        "#,
    )
    .expect("eval relational");
    assert_eq!(
        out,
        Value::string_from_utf8("0000000000001110111001111|7|false:false:vv")
    );
}

#[test]
fn eval_binary_without_env_primitive_numeric_and_bitwise_preserves_symbol_bigint_object() {
    use BinaryOp::*;
    assert_eq!(
        eval_binary_without_env(&Value::boolean(true), BitwiseOr, &Value::number(0.0)),
        Some(Value::number(1.0))
    );
    assert_eq!(
        eval_binary_without_env(&Value::null(), Add, &Value::boolean(true)),
        Some(Value::number(1.0))
    );
    assert_eq!(
        eval_binary_without_env(&Value::undefined(), BitwiseOr, &Value::number(0.0)),
        Some(Value::number(0.0))
    );
    assert_eq!(
        eval_binary_without_env(&Value::boolean(false), Shl, &Value::number(1.0)),
        Some(Value::number(0.0))
    );
    let add_undef = eval_binary_without_env(&Value::undefined(), Add, &Value::number(1.0))
        .expect("undefined + 1 is NaN");
    assert!(add_undef.as_number().is_some_and(f64::is_nan));

    let sym = crate::eval("Symbol('num')").expect("symbol");
    let obj = crate::eval("({ valueOf() { return 2; } })").expect("object");
    let bi = crate::eval("1n").expect("bigint");
    let s = Value::string_from_utf8("2");
    for blocked in [&sym, &obj, &bi, &s] {
        for op in [Add, Sub, Mul, BitwiseOr, Shl] {
            assert_eq!(
                eval_binary_without_env(blocked, op, &Value::number(1.0)),
                None
            );
            assert_eq!(
                eval_binary_without_env(&Value::number(1.0), op, blocked),
                None
            );
        }
    }
}

#[test]
fn eval_binary_without_env_mixed_primitive_eq_and_relational() {
    use BinaryOp::{Eq, Ge, Gt, Le, Lt, Ne};

    // Pure-primitive loose equality across Number/String/Boolean/BigInt/Symbol.
    assert_eq!(
        eval_binary_without_env(&Value::number(42.0), Eq, &Value::string_from_utf8("42")),
        Some(Value::boolean(true))
    );
    assert_eq!(
        eval_binary_without_env(&Value::string_from_utf8(" \t\n "), Eq, &Value::number(0.0)),
        Some(Value::boolean(true))
    );
    assert_eq!(
        eval_binary_without_env(
            &Value::number(f64::NAN),
            Eq,
            &Value::string_from_utf8("NaN")
        ),
        Some(Value::boolean(false))
    );
    assert_eq!(
        eval_binary_without_env(&Value::boolean(true), Eq, &Value::number(1.0)),
        Some(Value::boolean(true))
    );
    assert_eq!(
        eval_binary_without_env(&Value::boolean(false), Ne, &Value::string_from_utf8("0")),
        Some(Value::boolean(false))
    );
    let sym = crate::eval("Symbol('s')").expect("sym");
    let obj = crate::eval("({})").expect("obj");
    let arr = crate::eval("[]").expect("arr");
    for prim in [
        Value::number(1.0),
        Value::string_from_utf8("1"),
        Value::boolean(true),
        Value::bigint(BigInt::from(1)),
    ] {
        // Object vs primitive must bail so ToPrimitive runs.
        assert_eq!(eval_binary_without_env(&obj, Eq, &prim), None);
        assert_eq!(eval_binary_without_env(&arr, Eq, &prim), None);
    }
    assert_eq!(eval_binary_without_env(&sym, Eq, &arr), None);
    assert_eq!(
        crate::eval(
            "7n == 7 && 7n == ' 7 ' && !(7n == '7.5') && 1n == true && !(Symbol('x') == 1) && !({} == [])"
        ),
        Ok(Value::boolean(true))
    );

    // Number/Boolean/Null vs String relational comparison.
    assert_eq!(
        eval_binary_without_env(&Value::number(1.0), Lt, &Value::string_from_utf8("2")),
        Some(Value::boolean(true))
    );
    assert_eq!(
        eval_binary_without_env(&Value::string_from_utf8("10"), Gt, &Value::number(2.0)),
        Some(Value::boolean(true))
    );
    assert_eq!(
        eval_binary_without_env(&Value::string_from_utf8("abc"), Lt, &Value::number(1.0)),
        Some(Value::boolean(false))
    );
    assert_eq!(
        eval_binary_without_env(&Value::null(), Le, &Value::string_from_utf8("")),
        Some(Value::boolean(true))
    );
    assert_eq!(
        eval_binary_without_env(&Value::boolean(true), Ge, &Value::string_from_utf8("1")),
        Some(Value::boolean(true))
    );
}

#[test]
fn eval_in_without_env_matches_spec_and_bails_on_exotics_and_proxies() {
    let runtime = crate::Runtime::new();
    let realm = runtime.create_realm();
    let atoms = realm.raw_realm_for_test().atoms();

    let obj = realm.eval("({ a: 1, 0: 'z' })").expect("obj");
    let null_proto = realm
        .eval("Object.assign(Object.create(null), { k: 1 })")
        .expect("np");
    let arr = realm.eval("[10, , 30]").expect("arr");
    let func = realm.eval("(function f(x, y) {})").expect("func");
    let sym_present = realm.eval("const _s = Symbol('p'); _s").expect("sym");
    let sym_missing = realm.eval("Symbol('m')").expect("sym2");
    let sym_obj = realm.eval("({ [_s]: 1 })").expect("sym_obj");

    assert_eq!(
        eval_binary_without_env(&Value::string_from_utf8("a"), BinaryOp::In, &obj),
        Some(Value::boolean(true))
    );
    assert_eq!(
        eval_binary_without_env(&Value::string_from_utf8("toString"), BinaryOp::In, &obj),
        Some(Value::boolean(true))
    );
    assert_eq!(
        eval_binary_without_env(&Value::string_from_utf8("missing"), BinaryOp::In, &obj),
        Some(Value::boolean(false))
    );
    assert_eq!(
        eval_binary_without_env(&Value::number(-0.0), BinaryOp::In, &obj),
        Some(Value::boolean(true))
    );
    assert_eq!(
        eval_binary_without_env(&Value::string_from_utf8("k"), BinaryOp::In, &null_proto),
        Some(Value::boolean(true))
    );
    assert_eq!(
        eval_binary_without_env(
            &Value::string_from_utf8("toString"),
            BinaryOp::In,
            &null_proto
        ),
        Some(Value::boolean(false))
    );
    assert_eq!(
        eval_binary_without_env(&Value::number(0.0), BinaryOp::In, &arr),
        Some(Value::boolean(true))
    );
    assert_eq!(
        eval_binary_without_env(&Value::number(1.0), BinaryOp::In, &arr),
        Some(Value::boolean(false))
    );
    assert_eq!(
        eval_binary_without_env(&Value::string_from_utf8("push"), BinaryOp::In, &arr),
        Some(Value::boolean(true))
    );
    assert_eq!(
        eval_binary_without_env(&Value::string_from_utf8("length"), BinaryOp::In, &func),
        Some(Value::boolean(true))
    );
    assert_eq!(
        eval_binary_without_env(&Value::string_from_utf8("call"), BinaryOp::In, &func),
        Some(Value::boolean(true))
    );
    assert_eq!(
        eval_binary_without_env(&sym_present, BinaryOp::In, &sym_obj),
        Some(Value::boolean(true))
    );
    assert_eq!(
        eval_binary_without_env(&sym_missing, BinaryOp::In, &sym_obj),
        Some(Value::boolean(false))
    );

    // Primitives, Symbol RHS, Proxy, boxed String, TypedArray, module namespace must bail.
    let proxy = realm.eval("new Proxy({}, {})").expect("proxy");
    let proxy_proto = realm.eval("Object.create(new Proxy({}, {}))").expect("pp");
    let boxed_str = realm.eval("new String('hi')").expect("boxed");
    let ta = realm.eval("new Uint8Array(2)").expect("ta");
    let ns = crate::ObjectRef::new(std::collections::HashMap::new(), atoms);
    ns.mark_module_namespace_exotic();
    for rhs in [
        Value::null(),
        Value::undefined(),
        Value::number(1.0),
        Value::string_from_utf8("a"),
        sym_present.clone(),
        proxy,
        proxy_proto,
        boxed_str,
        ta,
        Value::object(ns),
    ] {
        assert_eq!(
            eval_binary_without_env(&Value::string_from_utf8("0"), BinaryOp::In, &rhs),
            None
        );
    }

    // End-to-end JS spec check: getters not invoked, Proxy has trap invoked, subclass instanceof.
    let out = crate::eval(
        r#"
        (function() {
            "use strict";
            let getterCalls = 0;
            const o = {};
            Object.defineProperty(o, "g", { get() { getterCalls++; return 1; } });
            const hasGetter = "g" in o;
            let traps = 0;
            const p = new Proxy({ a: 1 }, { has(t, k) { traps++; return k in t; } });
            const pChild = Object.create(p);
            const p1 = "a" in p;
            const p2 = "a" in pChild;
            let primErr = 0;
            try { "a" in null; } catch (e) { if (e instanceof TypeError) primErr += 1; }
            try { "a" in Symbol(); } catch (e) { if (e instanceof TypeError) primErr += 10; }
            const boxedOk = (0 in new String("xy")) && !(2 in new String("xy"));
            const maxU32Obj = { "4294967295": 1 };
            const maxU32Arr = [];
            maxU32Arr[4294967295] = 2;
            const maxU32Ok = (4294967295 in maxU32Obj) && (4294967295 in maxU32Arr);

            class A {}
            class B extends A {}
            class C extends B {}
            const c = new C();
            const subOk = (c instanceof C) && (c instanceof B) && (c instanceof A) && !(1 instanceof C);
            let customCalls = 0;
            class CustomBase {
                static [Symbol.hasInstance](v) { customCalls++; return v === 99; }
            }
            class CustomSub extends CustomBase {}
            const customOk = (99 instanceof CustomSub) && !(new CustomSub() instanceof CustomSub);
            return [hasGetter, getterCalls, p1, p2, traps, primErr, boxedOk, maxU32Ok, subOk, customOk, customCalls].join(":");
        })();
        "#,
    )
    .expect("in and subclass instanceof spec test");
    assert_eq!(
        out,
        Value::string_from_utf8("true:0:true:true:2:11:true:true:true:true:2")
    );
}
