use crate::{Value, eval};

#[test]
fn default_constructor_creates_instance() {
    assert_eq!(
        eval("class C {} typeof new C();"),
        Ok(Value::string("object".to_owned().into()))
    );
}

#[test]
fn base_constructor_slot_frame_preserves_construct_context() {
    assert_eq!(
        eval(
            "let trace = []; \
             let NewTarget = function() {}; \
             let C = class { \
               #value; \
               field = trace.push('field'); \
               constructor(value = 1) { \
                 trace.push('constructor'); \
                 this.#value = value; \
                 this.target = new.target; \
               } \
               read() { return this.#value; } \
             }; \
             let instance = Reflect.construct(C, [7], NewTarget); \
             let called; try { C(); } catch (error) { called = error.name; } \
             [trace.join(','), C.prototype.read.call(instance), instance.target === NewTarget, Object.getPrototypeOf(instance) === NewTarget.prototype, called].join(':');"
        ),
        Ok(Value::string(
            "field,constructor:7:true:true:TypeError".to_owned().into()
        ))
    );
}

#[test]
fn default_derived_constructor_arguments_do_not_shadow_outer_bindings() {
    assert_eq!(
        eval(
            "var args, that; \
             class Base { constructor() { that = this; args = arguments; } } \
             class Derived extends Base {} \
             new Derived(0, 1, 2); \
             args.length + ':' + (that instanceof Derived);"
        ),
        Ok(Value::string("3:true".to_owned().into()))
    );
}

#[test]
fn default_derived_constructor_forwards_arguments_without_spread_iteration() {
    assert_eq!(
        eval(
            "Array.prototype[Symbol.iterator] = function() { throw new Error('iterated'); }; \
             class Base { constructor(value) { this.value = value; } } \
             class Derived extends Base {} \
             new Derived(5).value;"
        ),
        Ok(Value::number(5.0))
    );
}

#[test]
fn native_super_constructors_use_derived_new_target_prototype() {
    for (source, expected) in [
        (
            "class SubMap extends Map {} \
             var value = new SubMap(); \
             [value instanceof SubMap, value instanceof Map, Object.getPrototypeOf(value) === SubMap.prototype].join(':');",
            "true:true:true",
        ),
        (
            "class SubSet extends Set {} \
             var value = new SubSet(); \
             [value instanceof SubSet, value instanceof Set, Object.getPrototypeOf(value) === SubSet.prototype].join(':');",
            "true:true:true",
        ),
        (
            "class SubWeakMap extends WeakMap {} \
             var value = new SubWeakMap(); \
             [value instanceof SubWeakMap, value instanceof WeakMap, Object.getPrototypeOf(value) === SubWeakMap.prototype].join(':');",
            "true:true:true",
        ),
        (
            "class SubWeakSet extends WeakSet {} \
             var value = new SubWeakSet(); \
             [value instanceof SubWeakSet, value instanceof WeakSet, Object.getPrototypeOf(value) === SubWeakSet.prototype].join(':');",
            "true:true:true",
        ),
        (
            "class SubArrayBuffer extends ArrayBuffer {} \
             var value = new SubArrayBuffer(4); \
             var slice = value.slice(0, 1); \
             [value instanceof SubArrayBuffer, value instanceof ArrayBuffer, Object.getPrototypeOf(value) === SubArrayBuffer.prototype, value.byteLength, slice instanceof SubArrayBuffer, slice instanceof ArrayBuffer, slice.byteLength].join(':');",
            "true:true:true:4:true:true:1",
        ),
        (
            "class SubFunction extends Function {} \
             var value = new SubFunction('return 7;'); \
             [value instanceof SubFunction, value instanceof Function, Object.getPrototypeOf(value) === SubFunction.prototype, value()].join(':');",
            "true:true:true:7",
        ),
        (
            "var GeneratorFunction = Object.getPrototypeOf(function* () {}).constructor; \
             class SubGeneratorFunction extends GeneratorFunction {} \
             var value = new SubGeneratorFunction('yield 7;'); \
             [value instanceof SubGeneratorFunction, value instanceof GeneratorFunction, Object.getPrototypeOf(value) === SubGeneratorFunction.prototype, value().next().value].join(':');",
            "true:true:true:7",
        ),
        (
            "class SubSharedArrayBuffer extends SharedArrayBuffer {} \
             var value = new SubSharedArrayBuffer(); \
             [value instanceof SubSharedArrayBuffer, value instanceof SharedArrayBuffer, Object.getPrototypeOf(value) === SubSharedArrayBuffer.prototype, value.byteLength].join(':');",
            "true:true:true:0",
        ),
        (
            "class SubWeakRef extends WeakRef {} \
             var target = {}; \
             var value = new SubWeakRef(target); \
             [value instanceof SubWeakRef, value instanceof WeakRef, Object.getPrototypeOf(value) === SubWeakRef.prototype, value.deref() === target].join(':');",
            "true:true:true:true",
        ),
    ] {
        assert_eq!(eval(source), Ok(Value::string(expected.to_owned().into())));
    }
}

#[test]
fn array_buffer_constructors_read_bound_new_target_prototype_lazily() {
    assert_eq!(
        eval(
            "let proto = { marker: 'array-buffer' }; \
             let newTarget = (function() {}).bind(null); \
             Object.defineProperty(newTarget, 'prototype', { get() { return proto; } }); \
             Object.getPrototypeOf(Reflect.construct(ArrayBuffer, [8], newTarget)) === proto;"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(
            "let proto = { marker: 'shared-array-buffer' }; \
             let newTarget = (function() {}).bind(null); \
             Object.defineProperty(newTarget, 'prototype', { get() { return proto; } }); \
             Object.getPrototypeOf(Reflect.construct(SharedArrayBuffer, [8], newTarget)) === proto;"
        ),
        Ok(Value::boolean(true))
    );
}

#[test]
fn array_buffer_constructor_reads_new_target_prototype_before_large_allocation() {
    assert_eq!(
        eval(
            "let marker = {}; \
             let newTarget = (function() {}).bind(null); \
             Object.defineProperty(newTarget, 'prototype', { get() { throw marker; } }); \
             let caught = false; \
             try { Reflect.construct(ArrayBuffer, [7 * 1125899906842624], newTarget); } catch (e) { caught = e === marker; } \
             caught;"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(
            "let marker = {}; \
             let newTarget = (function() {}).bind(null); \
             Object.defineProperty(newTarget, 'prototype', { get() { throw marker; } }); \
             let caught = false; \
             try { Reflect.construct(ArrayBuffer, [0, { maxByteLength: 7 * 1125899906842624 }], newTarget); } catch (e) { caught = e === marker; } \
             caught;"
        ),
        Ok(Value::boolean(true))
    );
}

#[test]
fn proxy_constructor_has_no_class_heritage_prototype() {
    assert_eq!(
        eval(
            "var result; \
             try { class P extends Proxy {} result = 'ok'; } \
             catch (error) { result = error.name; } \
             [Proxy.hasOwnProperty('prototype'), result].join(':');"
        ),
        Ok(Value::string("false:TypeError".to_owned().into()))
    );
}

#[test]
fn null_extending_class_uses_function_prototype_as_constructor_parent() {
    assert_eq!(
        eval(
            "var reached = 0, after = 0, superError, returnError; \
             class C extends null { \
               constructor(mode) { \
                 if (mode === 'super') { \
                   reached += 1; \
                   try { super(); } catch (error) { superError = error.name; } \
                   after += 1; \
                   return {}; \
                 } \
               } \
             } \
             try { new C('return'); } catch (error) { returnError = error.name; } \
             new C('super'); \
             [Object.getPrototypeOf(C) === Function.prototype, superError, returnError, reached, after].join(':');"
        ),
        Ok(Value::string(
            "true:TypeError:ReferenceError:1:1".to_owned().into()
        ))
    );
}

#[test]
fn null_extending_constructor_arrows_keep_this_uninitialized() {
    assert_eq!(
        eval(
            "var inner; \
             class C extends null { \
               constructor() { \
                 try { (() => this)(); } catch (error) { inner = error.name; } \
               } \
             } \
             var outer; \
             try { new C(); } catch (error) { outer = error.name; } \
             inner + ':' + outer;"
        ),
        Ok(Value::string(
            "ReferenceError:ReferenceError".to_owned().into()
        ))
    );
}

#[test]
fn explicit_derived_constructor_must_call_super_before_returning() {
    assert!(
        eval("class B {} class C extends B { constructor() {} } new C();").is_err(),
        "derived constructor without super() must throw"
    );
}

#[test]
fn derived_super_property_requires_initialized_this() {
    assert!(
        eval(
            "class B {} \
             class C extends B { constructor() { super.m(); } } \
             new C();"
        )
        .is_err(),
        "super property access before super() must throw"
    );
}

#[test]
fn repeated_super_call_runs_parent_before_reference_error() {
    assert_eq!(
        eval(
            "var calls = 0; \
             class B { constructor() { calls += 1; } } \
             class C extends B { \
               constructor() { \
                 super(); \
                 try { super(); } catch (e) {} \
               } \
             } \
             new C(); calls;"
        ),
        Ok(Value::number(2.0))
    );
}

#[test]
fn derived_constructor_return_waits_for_lexical_super_in_cleanup() {
    assert_eq!(
        eval(
            "class C extends class {} { \
               constructor() { \
                 var f = () => super(); \
                 try { return; } finally { f(); } \
               } \
             } \
             typeof new C();"
        ),
        Ok(Value::string("object".to_owned().into()))
    );
    assert_eq!(
        eval(
            "class C extends class {} { \
               constructor() { \
                 var f = () => super(); \
                 try { throw null; } catch (e) { return; } finally { f(); } \
               } \
             } \
             typeof new C();"
        ),
        Ok(Value::string("object".to_owned().into()))
    );
    assert_eq!(
        eval(
            "var iter = { \
               [Symbol.iterator]() { return this; }, \
               next() { return { done: false }; }, \
               return() { this.f(); return { done: true }; } \
             }; \
             class C extends class {} { \
               constructor() { \
                 iter.f = () => super(); \
                 for (var k of iter) { return; } \
               } \
             } \
             typeof new C();"
        ),
        Ok(Value::string("object".to_owned().into()))
    );
}

#[test]
fn new_target_is_visible_exactly_where_the_spec_requires() {
    // `new.target` now lives in a dedicated frame slot rather than a
    // NUL-prefixed frame binding. It must still be the constructor under
    // `new`, `undefined` in an ordinary call and in a nested call made from a
    // constructor, the original target through `super()`, and whatever
    // `Reflect.construct` was given.
    assert_eq!(
        eval("function F() { return typeof new.target; } (new F()).valueOf ? 'obj' : 'obj';"),
        Ok(Value::string("obj".to_owned().into()))
    );
    assert_eq!(
        eval("function F() { this.t = new.target; } (new F()).t === F;"),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval("function F() { return new.target; } F();"),
        Ok(Value::undefined())
    );
    assert_eq!(
        eval(
            "function inner() { return new.target; } function F() { this.t = inner(); } (new F()).t;"
        ),
        Ok(Value::undefined())
    );
    assert_eq!(
        eval(
            "class A { constructor() { this.t = new.target; } } class B extends A {} (new B()).t === B;"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(
            "function A() { this.t = new.target; } function B() {} Reflect.construct(A, [], B).t === B;"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval("class A { constructor() { this.t = new.target.name; } } (new A()).t;"),
        Ok(Value::string("A".to_owned().into()))
    );
    // A construct nested inside another construct restores the outer value.
    assert_eq!(
        eval(
            "function Inner() { this.t = new.target; } function Outer() { this.inner = new Inner(); this.t = new.target; } var o = new Outer(); (o.t === Outer) + ':' + (o.inner.t === Inner);"
        ),
        Ok(Value::string("true:true".to_owned().into()))
    );
    // A constructor that throws must not leave the caller's value behind.
    assert_eq!(
        eval(
            "function Bad() { throw 'x'; } function Outer() { try { new Bad(); } catch (e) {} this.t = new.target; } (new Outer()).t === Outer;"
        ),
        Ok(Value::boolean(true))
    );
    // Arrow functions take `new.target` from their enclosing frame.
    assert_eq!(
        eval("function F() { var a = () => new.target; this.t = a(); } (new F()).t === F;"),
        Ok(Value::boolean(true))
    );
}
