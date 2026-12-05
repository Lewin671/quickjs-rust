use crate::{Value, eval};

#[test]
fn evaluates_weak_map_constructor_and_prototype() {
    assert_eq!(
        eval("typeof WeakMap;"),
        Ok(Value::string("function".to_owned().into()))
    );
    assert_eq!(eval("WeakMap.length;"), Ok(Value::number(0.0)));
    assert_eq!(
        eval("WeakMap.prototype.constructor === WeakMap;"),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval("new WeakMap() instanceof WeakMap;"),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval("Object.prototype.toString.call(new WeakMap());"),
        Ok(Value::string("[object WeakMap]".to_owned().into()))
    );
    assert_eq!(eval("WeakMap.prototype.size;"), Ok(Value::undefined()));
    assert_eq!(
        eval("let map = new WeakMap(); map.extra = 7; map.extra;"),
        Ok(Value::number(7.0))
    );
    assert!(eval("WeakMap();").is_err());
}

#[test]
fn evaluates_weak_map_iterable_constructor_arguments() {
    assert_eq!(
        eval("let key = {}; let map = new WeakMap([[key, 1]]); map.get(key);"),
        Ok(Value::number(1.0))
    );
    assert_eq!(
        eval(
            "let key = {}; let entries = [[key, 1]]; let iterable = {}; iterable[Symbol.iterator] = function() { return entries[Symbol.iterator](); }; let map = new WeakMap(iterable); map.has(key);"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval("let key = {}; let map = new WeakMap([[key, 1], [key, 2]]); map.get(key);"),
        Ok(Value::number(2.0))
    );
    assert!(eval("new WeakMap([1]);").is_err());
    assert!(eval("new WeakMap([[1, 2]]);").is_err());
    assert!(eval("new WeakMap({});").is_err());
}

#[test]
fn weak_map_constructor_uses_prototype_set_adder() {
    assert_eq!(
        eval(
            "let first = {}; let second = {}; let calls = 0; let original = WeakMap.prototype.set; WeakMap.prototype.set = function(key, value) { calls = calls + 1; return original.call(this, key, value); }; let map = new WeakMap([[first, 1], [second, 2]]); calls + ':' + map.get(first) + ':' + map.get(second);"
        ),
        Ok(Value::string("2:1:2".to_owned().into()))
    );
    assert!(
        eval(
            "Object.defineProperty(WeakMap.prototype, 'set', { get: function() { throw new TypeError('boom'); } }); new WeakMap([]);"
        )
        .is_err()
    );
    assert!(eval("WeakMap.prototype.set = null; new WeakMap([]);").is_err());
}

#[test]
fn weak_map_constructor_uses_new_target_realm_default_prototype() {
    assert_eq!(
        crate::eval_test262(
            "let other = __quickjsRustCreateRealm().global; \
             let realmPrototype = other.WeakMap.prototype; \
             let C = other.eval('(function() {})'); \
             C.prototype = null; \
             delete other.WeakMap; \
             Object.getPrototypeOf(Reflect.construct(WeakMap, [], C)) === realmPrototype;"
        ),
        Ok(Value::boolean(true))
    );
}

#[test]
fn weak_map_constructor_closes_iterator_on_entry_errors() {
    assert_eq!(
        eval(
            "let count = 0; let iterable = {}; iterable[Symbol.iterator] = function() { return { next() { return { value: [], done: false }; }, return() { count = count + 1; return {}; } }; }; WeakMap.prototype.set = function() { throw new TypeError('set'); }; try { new WeakMap(iterable); } catch (e) {} count;"
        ),
        Ok(Value::number(1.0))
    );
    assert_eq!(
        eval(
            "let count = 0; let item = [{}, 'v']; Object.defineProperty(item, 1, { get() { throw new TypeError('value'); } }); let iterable = {}; iterable[Symbol.iterator] = function() { return { next() { return { value: item, done: false }; }, return() { count = count + 1; return {}; } }; }; try { new WeakMap(iterable); } catch (e) {} count;"
        ),
        Ok(Value::number(1.0))
    );
    assert_eq!(
        eval(
            "let count = 0; let iterable = {}; iterable[Symbol.iterator] = function() { return { next() { return { value: 1, done: false }; }, return() { count = count + 1; return {}; } }; }; try { new WeakMap(iterable); } catch (e) {} count;"
        ),
        Ok(Value::number(1.0))
    );
}

#[test]
fn evaluates_weak_map_basic_methods() {
    assert_eq!(
        eval("let key = {}; let map = new WeakMap(); map.set(key, 1) === map;"),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval("let key = {}; let map = new WeakMap(); map.set(key, 1); map.get(key);"),
        Ok(Value::number(1.0))
    );
    assert_eq!(
        eval("let key = {}; let map = new WeakMap(); map.set(key, 1); map.has(key);"),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(
            "let key = {}; let map = new WeakMap(); map.set(key, 1); map.set(key, 2); map.get(key);"
        ),
        Ok(Value::number(2.0))
    );
    assert_eq!(
        eval(
            "let key = {}; let map = new WeakMap(); map.set(key, 1); map.delete(key) + ':' + map.delete(key) + ':' + map.has(key);"
        ),
        Ok(Value::string("true:false:false".to_owned().into()))
    );
}

#[test]
fn evaluates_weak_map_get_or_insert() {
    assert_eq!(
        eval(
            "let key = {}; let map = new WeakMap(); map.set(key, 1); map.getOrInsert(key, 2) + ':' + map.get(key);"
        ),
        Ok(Value::string("1:1".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let key = {}; let map = new WeakMap(); map.getOrInsert(key, 2) + ':' + map.get(key);"
        ),
        Ok(Value::string("2:2".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let key = Symbol('key'); let map = new WeakMap(); map.getOrInsert(key, 3) + ':' + map.get(key);"
        ),
        Ok(Value::string("3:3".to_owned().into()))
    );
    assert_eq!(
        eval("WeakMap.prototype.getOrInsert.length;"),
        Ok(Value::number(2.0))
    );
    assert!(eval("WeakMap.prototype.getOrInsert.call({}, {}, 1);").is_err());
    assert!(eval("new WeakMap().getOrInsert('key', 1);").is_err());
    assert!(eval("new WeakMap().getOrInsert(Symbol.for('key'), 1);").is_err());
}

#[test]
fn evaluates_weak_map_get_or_insert_computed() {
    assert_eq!(
        eval(
            "let calls = 0; let key = {}; let map = new WeakMap(); map.set(key, 1); map.getOrInsertComputed(key, function() { calls = calls + 1; return 2; }) + ':' + map.get(key) + ':' + calls;"
        ),
        Ok(Value::string("1:1:0".to_owned().into()))
    );
    assert_eq!(
        eval(
            "\"use strict\"; let key = {}; let seen; let map = new WeakMap(); map.getOrInsertComputed(key, function(arg) { seen = arg === key && this === undefined && arguments.length === 1; return 2; }) + ':' + map.get(key) + ':' + seen;"
        ),
        Ok(Value::string("2:2:true".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let key = Symbol('key'); let map = new WeakMap(); map.getOrInsertComputed(key, function(arg) { return arg === key ? 3 : 4; }) + ':' + map.get(key);"
        ),
        Ok(Value::string("3:3".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let key = {}; let map = new WeakMap(); map.getOrInsertComputed(key, function() { map.set(key, 1); return 2; }); map.get(key);"
        ),
        Ok(Value::number(2.0))
    );
    assert_eq!(
        eval("WeakMap.prototype.getOrInsertComputed.length;"),
        Ok(Value::number(2.0))
    );
    assert!(eval("WeakMap.prototype.getOrInsertComputed.call({}, {}, function() {});").is_err());
    assert!(eval("new WeakMap().getOrInsertComputed({}, 1);").is_err());
    assert!(
        eval("let key = {}; let map = new WeakMap([[key, 1]]); map.getOrInsertComputed(key, 1);")
            .is_err()
    );
    assert!(eval("new WeakMap().getOrInsertComputed('key', function() { return 1; });").is_err());
    assert_eq!(
        eval(
            "let key = {}; let map = new WeakMap(); try { map.getOrInsertComputed(key, function() { throw new Error('boom'); }); } catch (error) {} map.has(key);"
        ),
        Ok(Value::boolean(false))
    );
}

#[test]
fn evaluates_weak_map_object_key_identity() {
    assert_eq!(
        eval(
            "let a = {}; let b = {}; let map = new WeakMap(); map.set(a, 1); map.get(a) + ':' + map.has(b);"
        ),
        Ok(Value::string("1:false".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let array = []; let fn = function() {}; let map = new WeakMap(); map.set(array, 1); map.set(fn, 2); map.get(array) + ':' + map.get(fn);"
        ),
        Ok(Value::string("1:2".to_owned().into()))
    );
}

#[test]
fn rejects_weak_map_invalid_receivers_and_primitive_set_keys() {
    assert!(eval("WeakMap.prototype.get.call({}, {});").is_err());
    assert!(eval("WeakMap.prototype.set.call({}, {}, 1);").is_err());
    assert!(eval("new WeakMap().set('key', 1);").is_err());
    assert_eq!(
        eval("let key = Symbol('key'); let map = new WeakMap(); map.set(key, 1); map.get(key);"),
        Ok(Value::number(1.0))
    );
    assert_eq!(
        eval(
            "let map = new WeakMap(); let caught = false; try { map.set(Symbol.for('key'), 1); } catch (error) { caught = error instanceof TypeError; } caught;"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(
            "let map = new WeakMap(); map.get('key') === undefined && !map.has('key') && !map.delete('key');"
        ),
        Ok(Value::boolean(true))
    );
}

#[test]
fn weak_collections_keep_identity_semantics_on_indexed_storage() {
    assert_eq!(
        eval(
            "var a = {}, b = {}, fn = function () {};\
             var wm = new WeakMap([[a, 1]]);\
             wm.set(b, 2).set(fn, 3); wm.set(a, 10);\
             var before = [wm.get(a), wm.get(b), wm.get(fn), wm.has({}), wm.get({}) === undefined].join(':');\
             var deleted = wm.delete(b);\
             [before, deleted, wm.has(b), wm.get(b) === undefined, wm.delete(b)].join('|');"
        ),
        Ok(Value::string(
            "10:2:3:false:true|true|false|true|false".to_owned().into()
        ))
    );
    assert_eq!(
        eval(
            "var s = Symbol('k'); var wm = new WeakMap(); wm.set(s, 1);\
             var threwPrimitive = false;\
             try { wm.set(1, 1); } catch (error) { threwPrimitive = error instanceof TypeError; }\
             var threwRegistered = false;\
             try { wm.set(Symbol.for('r'), 1); } catch (error) { threwRegistered = error instanceof TypeError; }\
             [wm.get(s), threwPrimitive, threwRegistered].join(':');"
        ),
        Ok(Value::string("1:true:true".to_owned().into()))
    );
    assert_eq!(
        eval(
            "var a = {}, b = {}; var ws = new WeakSet([a]);\
             ws.add(b); ws.add(a);\
             [ws.has(a), ws.has(b), ws.has({}), ws.delete(a), ws.has(a), ws.delete(a)].join(':');"
        ),
        Ok(Value::string(
            "true:true:false:true:false:false".to_owned().into()
        ))
    );
    // Repeated add/delete cycles stay correct.
    assert_eq!(
        eval(
            "var wm = new WeakMap(); var keys = [];\
             for (var i = 0; i < 100; i++) { var k = {}; keys.push(k); wm.set(k, i); if (i % 2 === 0) wm.delete(k); }\
             var total = 0, present = 0;\
             for (var i = 0; i < 100; i++) if (wm.has(keys[i])) { present++; total += wm.get(keys[i]); }\
             present + ':' + total;"
        ),
        Ok(Value::string("50:2500".to_owned().into()))
    );
}
