use crate::{Value, eval};

#[test]
fn evaluates_map_constructor_and_prototype() {
    assert_eq!(
        eval("typeof Map;"),
        Ok(Value::String("function".to_owned().into()))
    );
    assert_eq!(eval("Map.length;"), Ok(Value::Number(0.0)));
    assert_eq!(
        eval("Map.prototype.constructor === Map;"),
        Ok(Value::Boolean(true))
    );
    assert_eq!(eval("new Map() instanceof Map;"), Ok(Value::Boolean(true)));
    assert_eq!(
        eval("Object.prototype.toString.call(new Map());"),
        Ok(Value::String("[object Map]".to_owned().into()))
    );
    assert_eq!(
        eval("let map = new Map(); map.extra = 7; map.extra;"),
        Ok(Value::Number(7.0))
    );
    assert!(eval("Map();").is_err());
}

#[test]
fn exposes_map_species_accessor() {
    assert_eq!(
        eval(
            "let desc = Object.getOwnPropertyDescriptor(Map, Symbol.species); let receiver = {}; [desc.get.call(receiver) === receiver, desc.set === undefined, desc.enumerable, desc.configurable, desc.get.name, desc.get.length].join(':');"
        ),
        Ok(Value::String(
            "true:true:false:true:get [Symbol.species]:0"
                .to_owned()
                .into()
        ))
    );
}

#[test]
fn evaluates_map_iterable_constructor_arguments() {
    assert_eq!(
        eval(
            "let map = new Map([['attr', 1], ['foo', 2]]); map.size + ':' + map.get('attr') + ':' + map.get('foo');"
        ),
        Ok(Value::String("2:1:2".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let entries = [['a', 1], ['b', 2]]; let iterable = {}; iterable[Symbol.iterator] = function() { return entries[Symbol.iterator](); }; let map = new Map(iterable); map.get('b');"
        ),
        Ok(Value::Number(2.0))
    );
    assert_eq!(
        eval("let map = new Map([['a', 1], ['a', 2]]); map.size + ':' + map.get('a');"),
        Ok(Value::String("1:2".to_owned().into()))
    );
    assert!(eval("new Map([1]);").is_err());
    assert!(eval("new Map(['']);").is_err());
    assert!(eval("new Map([Symbol('a')]);").is_err());
    assert!(eval("new Map([null]);").is_err());
    assert!(eval("new Map({});").is_err());
}

#[test]
fn map_constructor_uses_prototype_set_adder() {
    assert_eq!(
        eval(
            "let original = Map.prototype.set; let calls = 0; let receivers = []; let seen = ''; Map.prototype.set = function(key, value) { calls = calls + 1; receivers.push(this); seen = seen + key + ':' + value + '|'; return original.call(this, key, value); }; let map = new Map([['a', 1], ['b', 2]]); calls + ':' + seen + ':' + (receivers[0] === map) + ':' + (receivers[1] === map) + ':' + map.get('b');"
        ),
        Ok(Value::String("2:a:1|b:2|:true:true:2".to_owned().into()))
    );
    assert!(eval("Map.prototype.set = null; new Map([[1, 1]]);").is_err());
    assert!(
        eval(
            "Object.defineProperty(Map.prototype, 'set', { get: function() { throw new TypeError('boom'); } }); new Map([]);"
        )
        .is_err()
    );
}

#[test]
fn map_constructor_uses_new_target_realm_default_prototype() {
    assert_eq!(
        crate::eval_test262(
            "let other = __quickjsRustCreateRealm().global; \
             let realmPrototype = other.Map.prototype; \
             let C = other.eval('(function() {})'); \
             C.prototype = null; \
             delete other.Map; \
             Object.getPrototypeOf(Reflect.construct(Map, [], C)) === realmPrototype;"
        ),
        Ok(Value::Boolean(true))
    );
}

#[test]
fn map_constructor_closes_iterator_on_entry_errors() {
    assert_eq!(
        eval(
            "let count = 0; let iterable = {}; iterable[Symbol.iterator] = function() { return { next() { return { value: [], done: false }; }, return() { count = count + 1; return {}; } }; }; Map.prototype.set = function() { throw new TypeError('set'); }; try { new Map(iterable); } catch (e) {} count;"
        ),
        Ok(Value::Number(1.0))
    );
    assert_eq!(
        eval(
            "let count = 0; let item = ['k', 'v']; Object.defineProperty(item, 0, { get() { throw new TypeError('key'); } }); let iterable = {}; iterable[Symbol.iterator] = function() { return { next() { return { value: item, done: false }; }, return() { count = count + 1; return {}; } }; }; try { new Map(iterable); } catch (e) {} count;"
        ),
        Ok(Value::Number(1.0))
    );
    assert_eq!(
        eval(
            "let count = 0; let iterable = {}; iterable[Symbol.iterator] = function() { return { next() { return { value: 1, done: false }; }, return() { count = count + 1; return {}; } }; }; try { new Map(iterable); } catch (e) {} count;"
        ),
        Ok(Value::Number(1.0))
    );
}

#[test]
fn evaluates_map_group_by_arrays() {
    assert_eq!(eval("Map.groupBy.length;"), Ok(Value::Number(2.0)));
    assert_eq!(
        eval(
            "let groups = Map.groupBy([1, 2, 3, 4], function(value) { return value % 2; }); groups instanceof Map && groups.get(1).join('|') + ':' + groups.get(0).join('|');"
        ),
        Ok(Value::String("1|3:2|4".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let seen = ''; let groups = Map.groupBy(['a', 'b'], function(value, index) { seen = seen + value + index; return index; }); groups.size + ':' + groups.get(0)[0] + ':' + groups.get(1)[0] + ':' + seen;"
        ),
        Ok(Value::String("2:a:b:a0b1".to_owned().into()))
    );
    assert!(
        eval("Map.groupBy({ 0: 'a', 1: 'b', length: 2 }, function() { return 'x'; });").is_err()
    );
    assert_eq!(
        eval(
            "let key = {}; let groups = Map.groupBy(['x', 'y'], function(value) { return value === 'x' ? key : {}; }); groups.get(key)[0] + ':' + groups.size;"
        ),
        Ok(Value::String("x:2".to_owned().into()))
    );
    assert!(eval("Map.groupBy([1], 1);").is_err());
    assert!(eval("Map.groupBy(undefined, function(value) { return value; });").is_err());
}

#[test]
fn evaluates_map_basic_methods() {
    assert_eq!(
        eval("let map = new Map(); map.size;"),
        Ok(Value::Number(0.0))
    );
    assert_eq!(
        eval("let map = new Map(); map.set('a', 1) === map;"),
        Ok(Value::Boolean(true))
    );
    assert_eq!(
        eval("let map = new Map(); map.set('a', 1); map.get('a');"),
        Ok(Value::Number(1.0))
    );
    assert_eq!(
        eval("let map = new Map(); map.set('a', 1); map.has('a');"),
        Ok(Value::Boolean(true))
    );
    assert_eq!(
        eval(
            "let map = new Map(); map.set('a', 1); map.set('a', 2); map.size + ':' + map.get('a');"
        ),
        Ok(Value::String("1:2".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let map = new Map(); map.set('a', 1); map.delete('a') + ':' + map.delete('a') + ':' + map.size;"
        ),
        Ok(Value::String("true:false:0".to_owned().into()))
    );
    assert_eq!(
        eval("let map = new Map(); map.set('a', 1); map.set('b', 2); map.clear(); map.size;"),
        Ok(Value::Number(0.0))
    );
}

#[test]
fn evaluates_map_get_or_insert_methods() {
    assert_eq!(
        eval(
            "let map = new Map(); map.set('a', 1); map.getOrInsert('a', 2) + ':' + map.get('a') + ':' + map.size;"
        ),
        Ok(Value::String("1:1:1".to_owned().into()))
    );
    assert_eq!(
        eval("let map = new Map(); map.getOrInsert('a', 2) + ':' + map.get('a') + ':' + map.size;"),
        Ok(Value::String("2:2:1".to_owned().into()))
    );
    assert_eq!(
        eval("Map.prototype.getOrInsert.length;"),
        Ok(Value::Number(2.0))
    );
    assert_eq!(
        eval(
            "let calls = 0; let map = new Map(); map.set('a', 1); map.getOrInsertComputed('a', function(key) { calls = calls + 1; return 2; }) + ':' + calls + ':' + map.get('a');"
        ),
        Ok(Value::String("1:0:1".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let seen = ''; let map = new Map(); map.getOrInsertComputed(-0, function(key) { seen = String(1 / key); return 3; }) + ':' + map.get(0) + ':' + seen;"
        ),
        Ok(Value::String("3:3:Infinity".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let map = new Map(); map.getOrInsertComputed('a', function(key) { map.set(key, 1); return 2; }); map.get('a') + ':' + map.size;"
        ),
        Ok(Value::String("2:1".to_owned().into()))
    );
    assert_eq!(
        eval("Map.prototype.getOrInsertComputed.length;"),
        Ok(Value::Number(2.0))
    );
    assert!(eval("Map.prototype.getOrInsert.call({}, 'a', 1);").is_err());
    assert!(eval("new Map().getOrInsertComputed('a', 1);").is_err());
}

#[test]
fn evaluates_map_same_value_zero_keys() {
    assert_eq!(
        eval("let map = new Map(); map.set(NaN, 1); map.get(NaN);"),
        Ok(Value::Number(1.0))
    );
    assert_eq!(
        eval("let map = new Map(); map.set(-0, 1); map.set(0, 2); map.size + ':' + map.get(-0);"),
        Ok(Value::String("1:2".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let a = {}; let b = {}; let map = new Map(); map.set(a, 1); map.get(a) + ':' + map.has(b);"
        ),
        Ok(Value::String("1:false".to_owned().into()))
    );
}

#[test]
fn evaluates_map_iterators_and_for_each() {
    assert_eq!(
        eval(
            "let map = new Map(); map.set('a', 1); map.set('b', 2); let iterator = map.entries(); let first = iterator.next(); let second = iterator.next(); let last = iterator.next(); first.done + ':' + first.value[0] + ':' + first.value[1] + '|' + second.value[0] + ':' + second.value[1] + '|' + last.done + ':' + (last.value === undefined);"
        ),
        Ok(Value::String("false:a:1|b:2|true:true".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let map = new Map(); map.set('a', 1); map.set('b', 2); let iterator = map.keys(); let first = iterator.next(); let second = iterator.next(); let last = iterator.next(); first.value + ':' + first.done + '|' + second.value + ':' + second.done + '|' + (last.value === undefined) + ':' + last.done;"
        ),
        Ok(Value::String("a:false|b:false|true:true".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let map = new Map(); map.set('a', 1); map.set('b', 2); let iterator = map.values(); let first = iterator.next(); let second = iterator.next(); let last = iterator.next(); first.value + ':' + first.done + '|' + second.value + ':' + second.done + '|' + (last.value === undefined) + ':' + last.done;"
        ),
        Ok(Value::String("1:false|2:false|true:true".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let seen = ''; let thisArg = { marker: 'ctx' }; let map = new Map(); map.set('a', 1); map.set('b', 2); let returned = map.forEach(function(value, key, receiver) { seen = seen + this.marker + ':' + key + ':' + value + ':' + (receiver === map) + '|'; }, thisArg); seen + ':' + (returned === undefined);"
        ),
        Ok(Value::String(
            "ctx:a:1:true|ctx:b:2:true|:true".to_owned().into()
        ))
    );
    assert_eq!(
        eval(
            "let seen = ''; let map = new Map([['a', 1], ['b', 2]]); map.forEach(function(value, key) { if (key === 'a') { map.set('c', 3); } seen = seen + key + ':' + value + '|'; }); seen;"
        ),
        Ok(Value::String("a:1|b:2|c:3|".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let seen = ''; let count = 0; let map = new Map([['a', 1], ['b', 2]]); map.forEach(function(value, key) { if (count === 0) { map.delete('a'); map.set('a', 3); } seen = seen + key + ':' + value + '|'; count = count + 1; }); seen + ':' + map.size;"
        ),
        Ok(Value::String("a:1|b:2|a:3|:2".to_owned().into()))
    );
    assert!(eval("Map.prototype.entries.call({});").is_err());
    assert!(eval("Map.prototype.forEach.call(new Map(), 1);").is_err());
}

#[test]
fn rejects_map_methods_with_incompatible_receivers() {
    assert!(eval("Map.prototype.get.call({}, 'x');").is_err());
    assert!(eval("Map.prototype.size;").is_err());
}

#[test]
fn indexed_map_storage_preserves_order_identity_and_holes() {
    // Entries iterate in insertion order, a re-set key keeps its original
    // position, and a deleted key can be re-added at the end.
    assert_eq!(
        eval(
            "var m = new Map(); m.set('a', 1); m.set('b', 2); m.set('c', 3); m.set('b', 20);\
             m.delete('a'); m.set('a', 10);\
             var out = []; m.forEach(function (v, k) { out.push(k + '=' + v); });\
             out.join(',') + '|' + m.size;"
        ),
        Ok(Value::String("b=20,c=3,a=10|3".to_owned().into()))
    );
    // SameValueZero: the two zeroes are one key, NaN matches itself, and
    // distinct objects with equal contents stay distinct.
    assert_eq!(
        eval(
            "var m = new Map(); m.set(-0, 'zero'); m.set(NaN, 'nan');\
             var a = {}, b = {}; m.set(a, 'a'); m.set(b, 'b');\
             [m.get(0), m.get(-0), m.get(NaN), m.get(a), m.get(b), m.size,\
              Array.from(m.keys())[0]].join(':');"
        ),
        Ok(Value::String("zero:zero:nan:a:b:4:0".to_owned().into()))
    );
    // Strings that share code units share a key even when their sources differ.
    assert_eq!(
        eval(
            "var m = new Map(); m.set('\\u{1F600}', 1);\
             m.get(String.fromCharCode(0xD83D) + String.fromCharCode(0xDE00)) + ':' + m.size;"
        ),
        Ok(Value::String("1:1".to_owned().into()))
    );
    // Repeated insert/delete cycles stay correct after the storage compacts.
    assert_eq!(
        eval(
            "var m = new Map(); var total = 0;\
             for (var i = 0; i < 200; i++) { m.set('k' + i, i); if (i % 2 === 0) m.delete('k' + i); }\
             m.forEach(function (v) { total += v; });\
             total + ':' + m.size + ':' + m.has('k199') + ':' + m.has('k198');"
        ),
        Ok(Value::String("10000:100:true:false".to_owned().into()))
    );
}

#[test]
fn map_and_set_iteration_observes_live_mutation() {
    // Iteration walks storage positions: an entry added during the walk is
    // visited, one deleted during it is skipped, and a re-added key is visited
    // again at its new position. Verified against the reference engine.
    assert_eq!(
        eval(
            "var out = [];\
             var m = new Map([['a',1],['b',2],['c',3]]);\
             m.forEach(function (v, k) { out.push(k); if (k === 'a') { m.delete('b'); m.set('d', 4); } });\
             out.push('|');\
             var m3 = new Map([['a',1],['b',2],['c',3]]);\
             for (var e of m3) { out.push(e[0]); if (e[0] === 'a') m3.delete('b'); }\
             out.push('|');\
             var m4 = new Map([['a',1]]); var it = m4.entries(); m4.set('b', 2);\
             var r; while (!(r = it.next()).done) out.push(r.value[0]);\
             out.push('|');\
             var s = new Set([1,2,3]);\
             s.forEach(function (v) { out.push(v); if (v === 1) { s.delete(2); s.add(4); } });\
             out.push('|');\
             var m5 = new Map([['a',1],['b',2]]);\
             m5.forEach(function (v, k) { out.push(k); m5.clear(); });\
             out.push('|');\
             var once = 0; var m6 = new Map([['a',1],['b',2]]);\
             m6.forEach(function (v, k) { out.push(k); if (once++ === 0) { m6.delete('a'); m6.set('a', 9); } });\
             out.join(',');"
        ),
        Ok(Value::String(
            "a,c,d,|,a,c,|,a,b,|,1,3,4,|,a,|,a,b,a".to_owned().into()
        ))
    );
    // Emptying a collection releases its storage, and later entries start over
    // at the first position.
    assert_eq!(
        eval(
            "var m = new Map(); for (var i = 0; i < 50; i++) m.set(i, i);\
             for (var i = 0; i < 50; i++) m.delete(i);\
             m.set('x', 1); m.set('y', 2);\
             var out = []; m.forEach(function (v, k) { out.push(k); });\
             out.join(',') + ':' + m.size;"
        ),
        Ok(Value::String("x,y:2".to_owned().into()))
    );
}
