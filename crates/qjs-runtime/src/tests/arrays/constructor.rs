use crate::{Value, eval, promise};

#[test]
fn evaluates_array_constructor_length_argument() {
    assert_eq!(eval("new Array(3).length;"), Ok(Value::number(3.0)));
    assert_eq!(eval("new Array(3)[0];"), Ok(Value::undefined()));
    assert_eq!(
        eval("let value = new Array('3'); value.length + ':' + value[0];"),
        Ok(Value::string("1:3".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let caught = false; try { new Array(1.5); } catch (error) { caught = error instanceof RangeError; } caught;"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(
            "let caught = false; try { new Array(Number.MAX_VALUE); } catch (error) { caught = error instanceof RangeError; } caught;"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(
            "let value = new Array(4294967295); value.length === 4294967295 && !(0 in value) && !(4294967294 in value);"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(
            "let caught = false; try { new Array(4294967296); } catch (error) { caught = error instanceof RangeError; } caught;"
        ),
        Ok(Value::boolean(true))
    );
}

#[test]
fn array_constructor_uses_new_target_array_prototype() {
    assert_eq!(
        eval(
            "let proto = { tag: 'custom' }; function C() {} C.prototype = proto; Object.getPrototypeOf(Reflect.construct(Array, [], C)) === proto;"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        crate::eval_test262(
            "let other = __quickjsRustCreateRealm().global; \
             let realmArrayPrototype = other.Array.prototype; \
             let C = other.eval('(function() {})'); \
             delete other.Array; \
             C.prototype = undefined; let a0 = Reflect.construct(Array, [], C); \
             C.prototype = null; let a1 = Reflect.construct(Array, [1], C); \
             C.prototype = 0; let a2 = Reflect.construct(Array, ['x', 'y'], C); \
             Object.getPrototypeOf(a0) === realmArrayPrototype \
               && Object.getPrototypeOf(a1) === realmArrayPrototype \
               && Object.getPrototypeOf(a2) === realmArrayPrototype \
               && a0.length === 0 && a1.length === 1 && a2[1] === 'y';"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        crate::eval_test262(
            "let other = __quickjsRustCreateRealm().global; \
             let realmArrayPrototype = other.Array.prototype; \
             let C = other.eval('(function() {})'); \
             C.prototype = false; \
             let proxy = new Proxy(C, {}); \
             Object.getPrototypeOf(Reflect.construct(Array, [], proxy)) === realmArrayPrototype;"
        ),
        Ok(Value::boolean(true))
    );
}

#[test]
fn default_array_prototype_is_stable_after_global_rebinding() {
    assert_eq!(
        eval(
            "var getPrototypeOf = Object.getPrototypeOf; \
             var create = Object.create; \
             var defineProperty = Object.defineProperty; \
             var intrinsic = Array.prototype; \
             var setterHits = 0; \
             var replacementPrototype = create(null); \
             defineProperty(replacementPrototype, '0', { \
               set: function() { setterHits += 1; } \
             }); \
             Array = function ReplacementArray() {}; \
             Array.prototype = replacementPrototype; \
             var literal = []; \
             literal[0] = 1; \
             var make = Function('return [];'); \
             setterHits === 0 \
               && literal[0] === 1 \
               && getPrototypeOf(literal) === intrinsic \
               && getPrototypeOf(make()) === intrinsic;"
        ),
        Ok(Value::boolean(true))
    );
}

#[test]
fn ordinary_array_literal_stores_its_explicit_intrinsic_prototype() {
    let Ok(crate::ValueOwned::Array(array)) = eval("[]").map(crate::Value::into_owned) else {
        panic!("array literal did not evaluate to an array");
    };
    assert!(
        matches!(array.prototype_slot(),Some(crate::Prototype::Object(p)) if p.is_array_prototype_exotic())
    );
}

#[test]
fn cross_realm_dynamic_function_array_literal_uses_creation_realm_prototype() {
    assert_eq!(
        crate::eval_test262(
            "var other = __quickjsRustCreateRealm().global; \
             var expected = other.Array.prototype; \
             other.Array = function ReplacementArray() {}; \
             var make = other.Function('return [];'); \
             Object.getPrototypeOf(make()) === expected \
               && Object.getPrototypeOf(make()) !== Array.prototype;"
        ),
        Ok(Value::boolean(true))
    );
}

#[test]
fn evaluates_array_of_static_constructor() {
    assert_eq!(eval("Array.of.length;"), Ok(Value::number(0.0)));
    assert_eq!(
        eval(
            "let values = Array.of(1, 'x', true, null, undefined); values.length + ':' + values[0] + ':' + values[1] + ':' + values[2] + ':' + (values[3] === null) + ':' + (values[4] === undefined);"
        ),
        Ok(Value::string("5:1:x:true:true:true".to_owned().into()))
    );
    assert_eq!(eval("Array.of(3).length;"), Ok(Value::number(1.0)));
    assert_eq!(eval("Array.of(3)[0];"), Ok(Value::number(3.0)));
    assert_eq!(
        eval("Array.isArray(Array.of(1, 2));"),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(
            "function Coop() {} let coop = Array.of.call(Coop, 'a', 'b'); (coop instanceof Coop) + ':' + coop.length + ':' + coop[0] + ':' + coop[1];"
        ),
        Ok(Value::string("true:2:a:b".to_owned().into()))
    );
    assert_eq!(
        eval(
            "function T() { Object.preventExtensions(this); } let caught = false; try { Array.of.call(T, 'x'); } catch (error) { caught = error instanceof TypeError; } caught;"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(
            "function T() { Object.defineProperty(this, 0, { configurable: false, writable: true, enumerable: true }); } let caught = false; try { Array.of.call(T, 'x'); } catch (error) { caught = error instanceof TypeError; } caught;"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(
            "function C() {} C.prototype = null; Object.getPrototypeOf(Array.of.call(C, 1, 2, 3)) === Object.prototype;"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(
            "let marker = {}; function T() { return new Proxy({}, { defineProperty: function() { throw marker; } }); } let caught = false; try { Array.of.call(T, 'Bob'); } catch (error) { caught = error === marker; } caught;"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(
            "let hits = 0; let value = 0; function Pack() { Object.defineProperty(this, 'length', { set: function(next) { hits = hits + 1; value = next; } }); } Array.of.call(Pack, 'a', 'b'); hits + ':' + value;"
        ),
        Ok(Value::string("1:2".to_owned().into()))
    );
    assert_eq!(
        eval(
            "function Pack() { Object.defineProperty(this, 'length', { set: function() { throw 'length'; } }); } let caught = false; try { Array.of.call(Pack); } catch (error) { caught = error === 'length'; } caught;"
        ),
        Ok(Value::boolean(true))
    );
}

#[test]
fn evaluates_array_from_static_constructor() {
    assert_eq!(eval("Array.from.length;"), Ok(Value::number(1.0)));
    assert_eq!(
        eval(
            "let source = [0, 'foo', undefined, Infinity]; let result = Array.from(source); result.length + ':' + result[0] + ':' + result[1] + ':' + (result[2] === undefined) + ':' + result[3] + ':' + (result === source);"
        ),
        Ok(Value::string(
            "4:0:foo:true:Infinity:false".to_owned().into()
        ))
    );
    assert_eq!(
        eval("Array.from('Test').join('');"),
        Ok(Value::string("Test".to_owned().into()))
    );
    assert_eq!(
        eval("Array.from({ length: 3, 0: 'a', 2: 'c' }).join('|');"),
        Ok(Value::string("a||c".to_owned().into()))
    );
    assert_eq!(
        eval("Array.from.call(Object, []).constructor === Object;"),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(
            "function C(length) { this.args = arguments; } let result = Array.from.call(C, { length: 42 }); result instanceof C && result.args.length === 1 && result.args[0] === 42 && result.length === 42;"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(
            "function C() { Object.defineProperty(this, '0', { value: 1, writable: false, configurable: true }); } let result = Array.from.call(C, { length: 1, 0: 2 }); let desc = Object.getOwnPropertyDescriptor(result, '0'); result[0] + ':' + desc.writable + ':' + desc.enumerable + ':' + desc.configurable;"
        ),
        Ok(Value::string("2:true:true:true".to_owned().into()))
    );
    assert_eq!(
        eval(
            "function C() { Object.preventExtensions(this); } let caught = false; try { Array.from.call(C, { length: 1 }); } catch (error) { caught = error instanceof TypeError; } caught;"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(
            "function C() {} C.prototype = null; Object.getPrototypeOf(Array.from.call(C, [])) === Object.prototype;"
        ),
        Ok(Value::boolean(true))
    );
}

#[test]
fn array_from_and_of_use_constructor_realm_object_prototype() {
    assert_eq!(
        crate::eval_test262(
            "var realmGlobal = __quickjsRustCreateRealm().global; \
             var expected = realmGlobal.Object.prototype; \
             var C = new realmGlobal.Function(); \
             C.prototype = null; \
             realmGlobal.Object = function ReplacementObject() {}; \
             var ofResult = Array.of.call(C, 1, 2, 3); \
             var fromResult = Array.from.call(C, []); \
             Object.getPrototypeOf(ofResult) === expected \
               && Object.getPrototypeOf(fromResult) === expected;"
        ),
        Ok(Value::boolean(true))
    );
}

#[test]
fn exposes_array_from_async_static_surface() {
    assert_eq!(
        eval("typeof Array.fromAsync + ':' + Array.fromAsync.length + ':' + Array.fromAsync.name;"),
        Ok(Value::string("function:1:fromAsync".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let desc = Object.getOwnPropertyDescriptor(Array, 'fromAsync'); desc.writable + ':' + desc.enumerable + ':' + desc.configurable;"
        ),
        Ok(Value::string("true:false:true".to_owned().into()))
    );
    assert_eq!(
        eval("Array.fromAsync.hasOwnProperty('prototype');"),
        Ok(Value::boolean(false))
    );
    assert_eq!(
        eval(
            "let caught = false; try { Reflect.construct(function() {}, [], Array.fromAsync); } catch (error) { caught = error instanceof TypeError; } caught;"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval("Array.fromAsync([]) instanceof Promise;"),
        Ok(Value::boolean(true))
    );
}

#[test]
fn array_from_async_resolves_array_like_and_sync_iterable_inputs() {
    assert_eq!(
        promise::promise_debug_state_result(
            &eval(
                "Array.fromAsync({ length: 3, 0: 'a', 1: 'b' }).then(function(value) { return value.length + ':' + value[0] + ':' + value[1] + ':' + value[2]; });"
            )
            .unwrap()
        ),
        Some((
            "fulfilled".to_owned(),
            Value::string("3:a:b:undefined".to_owned().into())
        ))
    );
    assert_eq!(
        promise::promise_debug_state_result(
            &eval("Array.fromAsync('hi', function(value, index) { return value + index; }).then(function(value) { return value.join(''); });")
                .unwrap()
        ),
        Some(("fulfilled".to_owned(), Value::string("h0i1".to_owned().into())))
    );
    assert_eq!(
        promise::promise_debug_state_result(
            &eval(
                "Number.prototype.length = 2; Number.prototype[0] = 'x'; Number.prototype[1] = 'y'; Array.fromAsync(1).then(function(value) { return value.join(''); });"
            )
            .unwrap()
        ),
        Some(("fulfilled".to_owned(), Value::string("xy".to_owned().into())))
    );
    assert_eq!(
        promise::promise_debug_state_result(
            &eval(
                "BigInt.prototype.length = 2; BigInt.prototype[0] = 1; BigInt.prototype[1] = 2; Array.fromAsync(1n).then(function(value) { return value.join(':'); });"
            )
            .unwrap()
        ),
        Some(("fulfilled".to_owned(), Value::string("1:2".to_owned().into())))
    );
}

#[test]
fn array_from_async_awaits_thenable_inputs_and_map_results() {
    assert_eq!(
        promise::promise_debug_state_result(
            &eval(
                "let count = 0; \
                 let thenable = { then(resolve) { count++; resolve(7); } }; \
                 Array.fromAsync({ length: 1, 0: thenable }).then(function() { return count; });"
            )
            .unwrap()
        ),
        Some(("fulfilled".to_owned(), Value::number(1.0)))
    );
    assert_eq!(
        promise::promise_debug_state_result(
            &eval(
                "let count = 0; \
                 let thenable = { then(resolve) { count++; resolve(8); } }; \
                 Array.fromAsync([1], function() { return thenable; }).then(function(value) { return count + ':' + value[0]; });"
            )
            .unwrap()
        ),
        Some(("fulfilled".to_owned(), Value::string("1:8".to_owned().into())))
    );
}

#[test]
fn array_from_async_thenable_writes_remain_visible_after_async_await() {
    assert_eq!(
        promise::promise_debug_state_result(
            &eval(
                "async function f() { \
                   let count = 0; \
                   let thenable = { then(resolve) { count += 1; resolve(7); } }; \
                   await Array.fromAsync({ length: 1, 0: thenable }); \
                   return count; \
                 } \
                 f();"
            )
            .unwrap()
        ),
        Some(("fulfilled".to_owned(), Value::number(1.0)))
    );
}

#[test]
fn array_from_async_awaits_async_iterable_mapped_thenables() {
    assert_eq!(
        promise::promise_debug_state_result(
            &eval(
                "let count = 0; \
                 async function* input() { yield* [0, 1, 2]; } \
                 Array.fromAsync(input(), function(value) { \
                   return { then(resolve) { count += 1; resolve(value); } }; \
                 }).then(function(array) { return count + ':' + array.join(','); });"
            )
            .unwrap()
        ),
        Some((
            "fulfilled".to_owned(),
            Value::string("3:0,1,2".to_owned().into())
        ))
    );
}

#[test]
fn array_from_async_closes_iterators_when_async_mapping_rejects() {
    assert_eq!(
        promise::promise_debug_state_result(
            &eval(
                "let closed = false; \
                 let iterator = { \
                   next() { return Promise.resolve({ value: 1, done: false }); }, \
                   return() { closed = true; return Promise.resolve({ done: true }); }, \
                   [Symbol.asyncIterator]() { return this; } \
                 }; \
                 Array.fromAsync(iterator, async function() { throw new Error('boom'); }) \
                   .then(function() { return 'fulfilled'; }, function(error) { return closed + ':' + (error instanceof Error); });"
            )
            .unwrap()
        ),
        Some((
            "fulfilled".to_owned(),
            Value::string("true:true".to_owned().into())
        ))
    );

    assert_eq!(
        promise::promise_debug_state_result(
            &eval(
                "let closed = false; \
                 let iterator = { \
                   next() { return { value: 1, done: false }; }, \
                   return() { closed = true; return { done: true }; }, \
                   [Symbol.iterator]() { return this; } \
                 }; \
                 Array.fromAsync(iterator, async function() { throw new Error('boom'); }) \
                   .then(function() { return 'fulfilled'; }, function(error) { return closed + ':' + (error instanceof Error); });"
            )
            .unwrap()
        ),
        Some((
            "fulfilled".to_owned(),
            Value::string("true:true".to_owned().into())
        ))
    );
}

#[test]
fn array_from_async_iterator_close_visible_after_throws_async_await() {
    assert_eq!(
        promise::promise_debug_state_result(
            &eval(
                "async function throwsAsync(func) { \
                   let res = func(); \
                   let onResFulfilled, onResRejected; \
                   let resSettlementP = new Promise(function(resolve, reject) { \
                     onResFulfilled = resolve; onResRejected = reject; \
                   }); \
                   res.then(onResFulfilled, onResRejected); \
                   await resSettlementP.then(function() { throw new Error('missing'); }, function() {}); \
                 } \
                 let closed = false; \
                 let iterator = { \
                   next() { return Promise.resolve({ value: 1, done: false }); }, \
                   return() { closed = true; return Promise.resolve({ done: true }); }, \
                   [Symbol.asyncIterator]() { return this; } \
                 }; \
                 (async function() { \
                   await throwsAsync(function() { \
                     return Array.fromAsync(iterator, async function(value) { \
                       if (value !== 1) { throw new TypeError('bad value'); } \
                       throw new Error('boom'); \
                     }); \
                   }); \
                   return closed; \
                 })();"
            )
            .unwrap()
        ),
        Some(("fulfilled".to_owned(), Value::boolean(true)))
    );
}

#[test]
fn array_from_async_closes_sync_iterators_when_awaited_value_rejects() {
    assert_eq!(
        promise::promise_debug_state_result(
            &eval(
                "let closed = false; \
                 let thenable = { then(resolve, reject) { reject('boom'); } }; \
                 let iterator = { \
                   next() { return { value: thenable, done: false }; }, \
                   return() { closed = true; return { done: true }; }, \
                   [Symbol.iterator]() { return this; } \
                 }; \
                 Array.fromAsync(iterator) \
                   .then(function() { return 'fulfilled'; }, function() { return closed; });"
            )
            .unwrap()
        ),
        Some(("fulfilled".to_owned(), Value::boolean(true)))
    );
}

#[test]
fn array_from_async_sync_iterator_close_writes_back_captured_generator_locals() {
    assert_eq!(
        promise::promise_debug_state_result(
            &eval(
                "var log = []; \
                 async function outer() { \
                   let closed = 0; \
                   let bad = { then(resolve, reject) { reject('bad'); } }; \
                   function* input() { \
                     try { yield bad; } finally { closed += 1; } \
                   } \
                   try { await Array.fromAsync(input()); } finally { log.push(closed); } \
                 } \
                 outer().then(function() { return log.join(','); }, function() { return log.join(','); });"
            )
            .unwrap()
        ),
        Some(("fulfilled".to_owned(), Value::string("1".to_owned().into())))
    );
}

#[test]
fn array_from_async_boxes_sloppy_primitive_this_arg() {
    assert_eq!(
        promise::promise_debug_state_result(
            &eval(
                "Array.fromAsync([1], async function() { \
                   return typeof this + ':' + (this !== 42n) + ':' + (this.valueOf() === 42n); \
                 }, 42n).then(function(array) { return array[0]; });"
            )
            .unwrap()
        ),
        Some((
            "fulfilled".to_owned(),
            Value::string("object:true:true".to_owned().into())
        ))
    );

    assert_eq!(
        promise::promise_debug_state_result(
            &eval(
                "let symbol = Symbol('id'); \
                 Array.fromAsync([1], async function() { \
                   return typeof this + ':' + (this !== symbol) + ':' + (this.valueOf() === symbol); \
                 }, symbol).then(function(array) { return array[0]; });"
            )
            .unwrap()
        ),
        Some((
            "fulfilled".to_owned(),
            Value::string("object:true:true".to_owned().into())
        ))
    );
}

#[test]
fn array_from_async_custom_constructor_sets_proxy_length_after_elements() {
    assert_eq!(
        promise::promise_debug_state_result(
            &eval(
                "let calls = []; \
                 function MyArray() { \
                   return new Proxy(Object.create(null), { \
                     set(target, key, value) { calls.push('set ' + String(key)); return Reflect.set(target, key, value); }, \
                     defineProperty(target, key, descriptor) { calls.push('define ' + String(key)); return Reflect.defineProperty(target, key, descriptor); } \
                   }); \
                 } \
                 Array.fromAsync.call(MyArray, [1, 2]).then(function() { return calls.join('|'); });"
            )
            .unwrap()
        ),
        Some((
            "fulfilled".to_owned(),
            Value::string("define 0|define 1|set length".to_owned().into())
        ))
    );
}

#[test]
fn array_from_async_rejects_early_errors() {
    assert_eq!(
        promise::promise_debug_state_result(
            &eval(
                "Array.fromAsync([], null).then(null, function(error) { return error instanceof TypeError; });"
            )
            .unwrap()
        ),
        Some(("fulfilled".to_owned(), Value::boolean(true)))
    );
    assert_eq!(
        promise::promise_debug_state_result(
            &eval(
                "Array.fromAsync(null).then(null, function(error) { return error instanceof TypeError; });"
            )
            .unwrap()
        ),
        Some(("fulfilled".to_owned(), Value::boolean(true)))
    );
    assert_eq!(
        promise::promise_debug_state_result(
            &eval(
                "Array.fromAsync({ get length() { throw new RangeError('boom'); } }).then(null, function(error) { return error instanceof RangeError; });"
            )
            .unwrap()
        ),
        Some(("fulfilled".to_owned(), Value::boolean(true)))
    );
    assert_eq!(
        promise::promise_debug_state_result(
            &eval(
                "Array.fromAsync.call({}, { length: 4294967296 }).then(null, function(error) { return error instanceof RangeError; });"
            )
            .unwrap()
        ),
        Some(("fulfilled".to_owned(), Value::boolean(true)))
    );
}

#[test]
fn exposes_array_species_accessor() {
    assert_eq!(
        eval(
            "let desc = Object.getOwnPropertyDescriptor(Array, Symbol.species); let receiver = {}; [desc.get.call(receiver) === receiver, desc.set === undefined, desc.enumerable, desc.configurable, desc.get.name, desc.get.length].join(':');"
        ),
        Ok(Value::string(
            "true:true:false:true:get [Symbol.species]:0"
                .to_owned()
                .into()
        ))
    );
}

#[test]
fn evaluates_array_from_mapping() {
    assert_eq!(
        eval("Array.from([1, 2], function(value, index) { return value + index; }).join();"),
        Ok(Value::string("1,3".to_owned().into()))
    );
    assert_eq!(
        eval("Array.from([1], function(value) { return value + this.offset; }, { offset: 4 })[0];"),
        Ok(Value::number(5.0))
    );
    assert!(eval("Array.from([1], null);").is_err());
    assert!(eval("Array.from(null);").is_err());
}

#[test]
fn evaluates_array_from_iterables() {
    assert_eq!(
        eval("Array.from(new Set(['a', 'b'])).join('|');"),
        Ok(Value::string("a|b".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let source = { length: 1, 0: 'array-like' }; source[Symbol.iterator] = function() { return ['iterable'][Symbol.iterator](); }; Array.from(source)[0];"
        ),
        Ok(Value::string("iterable".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let source = {}; source[Symbol.iterator] = function() { let index = 0; return { next: function() { index = index + 1; return index > 2 ? { done: true } : { value: index * 3, done: false }; } }; }; Array.from(source).join();"
        ),
        Ok(Value::string("3,6".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let log = ''; function C() { log += 'c'; } let source = {}; source[Symbol.iterator] = function() { log += 'i'; return { next: function() { return { done: true }; } }; }; let result = Array.from.call(C, source); log + ':' + (result instanceof C);"
        ),
        Ok(Value::string("ci:true".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let marker = {}; function C() { throw marker; } let source = {}; source[Symbol.iterator] = function() { return { next: function() { throw {}; } }; }; let caught = false; try { Array.from.call(C, source); } catch (error) { caught = error === marker; } caught;"
        ),
        Ok(Value::boolean(true))
    );
}

#[test]
fn maps_array_from_iterables_during_consumption() {
    assert_eq!(
        eval(
            "let log = ''; let source = {}; source[Symbol.iterator] = function() { let index = 0; return { next: function() { log = log + 'n' + index; index = index + 1; return index > 2 ? { done: true } : { value: index, done: false }; } }; }; Array.from(source, function(value, index) { log = log + 'm' + index; return value; }); log;"
        ),
        Ok(Value::string("n0m0n1m1n2".to_owned().into()))
    );
    assert_eq!(
        eval(
            "Array.from(new Set([1, 2]), function(value, index) { return value + index + this.offset; }, { offset: 4 }).join();"
        ),
        Ok(Value::string("5,7".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let closeCount = 0; let marker = {}; let source = {}; source[Symbol.iterator] = function() { return { return: function() { closeCount += 1; return {}; }, next: function() { return { value: 1, done: false }; } }; }; let caught = false; try { Array.from(source, function() { throw marker; }); } catch (error) { caught = error === marker; } caught + ':' + closeCount;"
        ),
        Ok(Value::string("true:1".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let marker = {}; function C() {} Object.defineProperty(C.prototype, 'length', { set: function(_) { throw marker; } }); let source = {}; source[Symbol.iterator] = function() { return { next: function() { return { done: true }; } }; }; let caught = false; try { Array.from.call(C, source); } catch (error) { caught = error === marker; } caught;"
        ),
        Ok(Value::boolean(true))
    );
    assert!(eval("let source = {}; source[Symbol.iterator] = 1; Array.from(source);").is_err());
}

#[test]
fn array_from_array_fast_path_preserves_iterator_observability() {
    assert_eq!(
        eval(
            "let source = [1, 2]; let result = Array.from(source); result.length + ':' + result[0] + ':' + (result === source);"
        ),
        Ok(Value::string("2:1:false".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let original = Array.prototype[Symbol.iterator]; \
             Array.prototype[Symbol.iterator] = function() { return original.call([9]); }; \
             let out; \
             try { out = Array.from([1, 2]).join(); } \
             finally { Array.prototype[Symbol.iterator] = original; } \
             out;"
        ),
        Ok(Value::string("9".to_owned().into()))
    );
    assert_eq!(
        eval(
            "Object.defineProperty(Array.prototype, '0', { get() { return 7; }, configurable: true }); \
             let out; \
             try { out = Array.from([, 3]).join(); } \
             finally { delete Array.prototype[0]; } \
             out;"
        ),
        Ok(Value::string("7,3".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let proto = Object.getPrototypeOf([].values()); \
             let original = proto.next; \
             let values = [1, 2, 3, 4]; \
             proto.next = function() { \
                 let done = values.length === 0; \
                 return { value: values.pop(), done: done }; \
             }; \
             let out; \
             try { out = Array.from([0]).join(); } \
             finally { proto.next = original; } \
             out;"
        ),
        Ok(Value::string("4,3,2,1".to_owned().into()))
    );
}

#[test]
fn array_from_mapped_array_of_and_define_property_stay_plain_dense() {
    let cases = [
        ("Array.from([1, 2, 3], x => x * 2);", 2usize, 6.0),
        ("Array.from({ length: 4 }, (_, i) => i + 10);", 3usize, 13.0),
        ("Array.of(10, 20, 30);", 2usize, 30.0),
        (
            "let a = []; Object.defineProperty(a, '0', { value: 42, writable: true, enumerable: true, configurable: true }); a;",
            0usize,
            42.0,
        ),
        (
            "let a = []; Reflect.defineProperty(a, '0', { value: 99, writable: true, enumerable: true, configurable: true }); a;",
            0usize,
            99.0,
        ),
        ("let a = [1, 2, 3, 4]; a.length = 2; a;", 1usize, 2.0),
        ("new Array(5).fill(7);", 4usize, 7.0),
        ("[1, 2, 3].reverse();", 0usize, 3.0),
        ("[1, 2, 3, 4].copyWithin(0, 2);", 1usize, 4.0),
        ("[[1, 2], [3, 4]].flat();", 3usize, 4.0),
        ("[1, 2].flatMap(x => [x, x * 10]);", 3usize, 20.0),
        ("[3, 1, 2].toSorted();", 2usize, 3.0),
        ("[1, 2, 3].toReversed();", 0usize, 3.0),
        ("[1, 2, 3].toSpliced(1, 1, 9, 8);", 2usize, 8.0),
        ("[1, 2, 3].with(1, 42);", 1usize, 42.0),
    ];

    for (source, index, expected) in cases {
        let value = eval(source).expect("case should evaluate");
        let crate::ValueView::Array(array) = value.view() else {
            panic!("expected Array for `{source}`");
        };
        assert_eq!(
            array.direct_dense_index_fast(index),
            Some(Value::number(expected)),
            "expected plain dense fast storage without cold metadata for `{source}`"
        );
    }

    assert_eq!(
        eval(
            "let a = []; \
             Object.defineProperty(a, '0', { value: 7, writable: false, enumerable: true, configurable: true }); \
             a[0] = 9; \
             a[0];"
        ),
        Ok(Value::number(7.0))
    );
    assert_eq!(
        crate::eval_test262(
            "var realmGlobal = __quickjsRustCreateRealm().global; \
             var a = Array.from.call(realmGlobal.Array, [1, 2], x => x + 1); \
             var b = Array.from.call(realmGlobal.Array, { length: 2, 0: 3, 1: 4 }); \
             var c = Array.of.call(realmGlobal.Array, 5, 6); \
             Object.getPrototypeOf(a) === realmGlobal.Array.prototype \
               && Object.getPrototypeOf(b) === realmGlobal.Array.prototype \
               && Object.getPrototypeOf(c) === realmGlobal.Array.prototype \
               && a.join(',') === '2,3' && b.join(',') === '3,4' && c.join(',') === '5,6';"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(
            "let closed = 0; \
             let proto = Object.getPrototypeOf([].values()); \
             let caught = false; \
             try { \
                 Array.from([1, 2, 3], (v, i) => { \
                     if (i === 1) { \
                         proto.return = function() { closed++; return { done: true }; }; \
                         throw new Error('boom'); \
                     } \
                     return v; \
                 }); \
             } catch (e) { caught = e.message === 'boom'; } \
             finally { delete proto.return; } \
             caught + ':' + closed;"
        ),
        Ok(Value::string("true:1".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let obj = Object.fromEntries([['a', 1], ['b', 2], ['c', 3]]); \
             obj.a + ':' + obj.b + ':' + obj.c;"
        ),
        Ok(Value::string("1:2:3".to_owned().into()))
    );
}
