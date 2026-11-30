//! Functions retain one creation authority; globals remain live property routes.
use crate::{Value, eval};

#[test]
fn dynamic_functions_retain_live_creation_realm_globals_without_overwriting_the_origin() {
    assert_eq!(
        crate::eval_test262(
            r#"var value = 1; const origin = () => value;
        const other = __quickjsRustCreateRealm().global;
        other.value = 2;
        const read = other.Function('return value');
        const write = other.Function('v', 'value = v; return value');
        const remove = other.Function('return delete value');
        let got = read(); other.value = 3; got += ':' + read();
        let calls = 0, seen;
        Object.defineProperty(other, 'value', {get() { calls++; return 7; }, set(v) { seen = v; }, configurable: true});
        got += ':' + write(4) + ':' + calls + ':' + seen + ':' + globalThis.value;
        got += ':' + remove() + ':' + origin();
        got;"#
        ),
        Ok(Value::String("2:3:7:1:4:1:true:1".into()))
    );
}

#[test]
fn primitive_this_boxing_uses_intrinsics_after_public_constructor_rebinding() {
    assert_eq!(
        eval(
            r#"const p = [Boolean.prototype, Number.prototype, String.prototype, BigInt.prototype, Symbol.prototype];
        const values = [true, 1, 'x', 2n, Symbol()];
        function f() { return Object.getPrototypeOf(this); }
        Boolean = Number = String = BigInt = Symbol = function Replacement() {};
        values.map((value, i) => f.call(value) === p[i]).join(':');"#
        ),
        Ok(Value::String("true:true:true:true:true".into()))
    );
}

#[test]
fn nested_heritage_and_keys_retain_distinct_private_creation_contexts() {
    assert_eq!(
        eval(include_str!(
            "../../../../tests/fixtures/compare-qjs/s3b-scope-class-heritage-private-parent.js"
        )),
        Ok(Value::String("true:false:false:true".into()))
    );
}

#[test]
fn dynamic_function_nested_source_text_retains_the_parsed_source() {
    assert_eq!(
        eval("Function('return function inner(value) { return value + 1; };')().toString();"),
        Ok(Value::String(
            "function inner(value) { return value + 1; }".into()
        ))
    );
}

#[test]
fn indirect_eval_uses_live_creation_realm_getters_and_deletion() {
    assert_eq!(
        crate::eval_test262(
            r#"
        const other = __quickjsRustCreateRealm().global; let reads = 0;
        Object.defineProperty(other, 'value', { get() { reads++; return reads; }, configurable: true });
        let result = (0, other.eval)('value') + ':' + (0, other.eval)('value');
        delete other.value;
        result += ':' + (0, other.eval)('typeof value');
        result + ':' + reads;
    "#
        ),
        Ok(Value::String("1:2:undefined:2".into()))
    );
}

#[test]
fn production_realm_exposes_zero_internal_test262_globals() {
    let runtime = crate::Runtime::new();
    let other = runtime.create_realm();
    let check = r#"Object.getOwnPropertyNames(globalThis).filter(k => k.startsWith('__quickjsRust')).length"#;
    assert_eq!(runtime.main_realm().eval(check), Ok(Value::Number(0.0)));
    assert_eq!(other.eval(check), Ok(Value::Number(0.0)));
}

#[test]
fn get_prototype_from_constructor_revoked_proxy_ordering_and_error_realm() {
    assert_eq!(
        crate::eval_test262(
            r#"
        const other = __quickjsRustCreateRealm().global;
        const customProto = { tag: 'custom' };
        let gets = 0;
        const okRev = Proxy.revocable(function() {}, {
            get(target, key) {
                if (key === 'prototype') {
                    gets += 1;
                    okRev.revoke();
                    return customProto;
                }
                return Reflect.get(target, key);
            }
        });
        const created = Reflect.construct(other.Array, [1, 2], okRev.proxy);
        let nonObjectThrowsOtherTypeError = true;
        for (const nonObj of [null, undefined, 42, 'str', true, Symbol('s')]) {
            const badRev = Proxy.revocable(function() {}, {
                get(target, key) {
                    if (key === 'prototype') {
                        badRev.revoke();
                        return nonObj;
                    }
                    return Reflect.get(target, key);
                }
            });
            let caught = null;
            try {
                Reflect.construct(other.Array, [], badRev.proxy);
            } catch (e) {
                caught = e;
            }
            if (!(caught instanceof other.TypeError) || (caught instanceof TypeError)) {
                nonObjectThrowsOtherTypeError = false;
            }
        }
        gets === 1
            && Object.getPrototypeOf(created) === customProto
            && created.length === 2
            && nonObjectThrowsOtherTypeError;
    "#
        ),
        Ok(Value::Boolean(true))
    );
}

#[test]
fn all_constructible_builtins_resolve_cross_realm_intrinsic_prototypes() {
    assert_eq!(
        crate::eval_test262(
            r#"
        const other = __quickjsRustCreateRealm().global;
        const C = other.eval('(function() {})');
        C.prototype = null;
        const liveProxy = new Proxy(C, {});
        const target = {};
        const AsyncFunction = Object.getPrototypeOf(async function() {}).constructor;
        const otherAsyncFunctionPrototype = Object.getPrototypeOf(other.eval('(async function() {})'));
        const cases = [
            [Promise, [function() {}], other.Promise.prototype],
            [ArrayBuffer, [4], other.ArrayBuffer.prototype],
            [SharedArrayBuffer, [4], other.SharedArrayBuffer.prototype],
            [DataView, [new ArrayBuffer(4)], other.DataView.prototype],
            [Int8Array, [2], other.Int8Array.prototype],
            [Uint8Array, [2], other.Uint8Array.prototype],
            [Uint8ClampedArray, [2], other.Uint8ClampedArray.prototype],
            [Int16Array, [2], other.Int16Array.prototype],
            [Uint16Array, [2], other.Uint16Array.prototype],
            [Int32Array, [2], other.Int32Array.prototype],
            [Uint32Array, [2], other.Uint32Array.prototype],
            [Float32Array, [2], other.Float32Array.prototype],
            [Float64Array, [2], other.Float64Array.prototype],
            [BigInt64Array, [2], other.BigInt64Array.prototype],
            [BigUint64Array, [2], other.BigUint64Array.prototype],
            [WeakRef, [target], other.WeakRef.prototype],
            [FinalizationRegistry, [function() {}], other.FinalizationRegistry.prototype],
            [DisposableStack, [], other.DisposableStack.prototype],
            [AsyncDisposableStack, [], other.AsyncDisposableStack.prototype],
            [AsyncFunction, ['return 1;'], otherAsyncFunctionPrototype],
        ];
        for (const name of [
            'Promise', 'ArrayBuffer', 'SharedArrayBuffer', 'DataView',
            'Int8Array', 'Uint8Array', 'Uint8ClampedArray', 'Int16Array', 'Uint16Array',
            'Int32Array', 'Uint32Array', 'Float32Array', 'Float64Array',
            'BigInt64Array', 'BigUint64Array', 'WeakRef', 'FinalizationRegistry',
            'DisposableStack', 'AsyncDisposableStack'
        ]) {
            delete other[name];
        }
        cases.every(([ctor, args, expected]) =>
            Object.getPrototypeOf(Reflect.construct(ctor, args, C)) === expected
            && Object.getPrototypeOf(Reflect.construct(ctor, args, liveProxy)) === expected
        );
    "#
        ),
        Ok(Value::Boolean(true))
    );
}

#[test]
fn test262_create_realm_exposes_complete_host_object() {
    assert_eq!(
        crate::eval_test262(
            r#"
        const r = __quickjsRustCreateRealm();
        r.global.$262 === r
            && r.global.globalThis === r.global
            && typeof r.evalScript === 'function'
            && typeof r.createRealm === 'function'
            && typeof r.detachArrayBuffer === 'function'
            && typeof r.gc === 'function'
            && typeof r.IsHTMLDDA === 'undefined'
            && r.IsHTMLDDA !== undefined
            && r.gc() === undefined
            && r.evalScript('var realmVar = 99; realmVar') === 99
            && r.global.realmVar === 99
            && typeof globalThis.realmVar === 'undefined'
            && r.global.Symbol.iterator === Symbol.iterator
            && r.global.Symbol.hasInstance === Symbol.hasInstance
            && r.global.Symbol.for('shared-key') === Symbol.for('shared-key')
            && r.global.Symbol.keyFor(Symbol.for('shared-key')) === 'shared-key';
    "#
        ),
        Ok(Value::Boolean(true))
    );
}
