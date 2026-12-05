use crate::{Value, eval};

#[test]
fn evaluates_weak_set_constructor_and_prototype() {
    assert_eq!(
        eval("typeof WeakSet;"),
        Ok(Value::string("function".to_owned().into()))
    );
    assert_eq!(eval("WeakSet.length;"), Ok(Value::number(0.0)));
    assert_eq!(
        eval("WeakSet.prototype.constructor === WeakSet;"),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval("new WeakSet() instanceof WeakSet;"),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval("Object.prototype.toString.call(new WeakSet());"),
        Ok(Value::string("[object WeakSet]".to_owned().into()))
    );
    assert_eq!(eval("WeakSet.prototype.size;"), Ok(Value::undefined()));
    assert_eq!(
        eval("let set = new WeakSet(); set.extra = 7; set.extra;"),
        Ok(Value::number(7.0))
    );
    assert!(eval("WeakSet();").is_err());
}

#[test]
fn weak_set_constructor_uses_new_target_realm_default_prototype() {
    assert_eq!(
        crate::eval_test262(
            "let other = __quickjsRustCreateRealm().global; \
             let realmPrototype = other.WeakSet.prototype; \
             let C = other.eval('(function() {})'); \
             C.prototype = null; \
             delete other.WeakSet; \
             Object.getPrototypeOf(Reflect.construct(WeakSet, [], C)) === realmPrototype;"
        ),
        Ok(Value::boolean(true))
    );
}

#[test]
fn evaluates_weak_set_iterable_constructor_arguments() {
    assert_eq!(
        eval("let key = {}; let set = new WeakSet([key]); set.has(key);"),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(
            "let key = {}; let values = [key]; let iterable = {}; iterable[Symbol.iterator] = function() { return values[Symbol.iterator](); }; let set = new WeakSet(iterable); set.has(key);"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(
            "let key = {}; let set = new WeakSet([key, key]); set.delete(key) + ':' + set.has(key);"
        ),
        Ok(Value::string("true:false".to_owned().into()))
    );
    assert!(eval("new WeakSet([1]);").is_err());
    assert!(eval("new WeakSet({});").is_err());
}

#[test]
fn weak_set_constructor_uses_prototype_add_adder() {
    assert_eq!(
        eval(
            "let first = {}; let second = {}; let calls = 0; let original = WeakSet.prototype.add; WeakSet.prototype.add = function(value) { calls = calls + 1; return original.call(this, value); }; let set = new WeakSet([first, second]); calls + ':' + set.has(first) + ':' + set.has(second);"
        ),
        Ok(Value::string("2:true:true".to_owned().into()))
    );
    assert!(
        eval(
            "Object.defineProperty(WeakSet.prototype, 'add', { get: function() { throw new TypeError('boom'); } }); new WeakSet([]);"
        )
        .is_err()
    );
    assert!(eval("WeakSet.prototype.add = null; new WeakSet([]);").is_err());
    assert_eq!(
        eval(
            "let count = 0; \
             let iterable = { [Symbol.iterator]: function() { return { \
                 next: function() { return { value: null, done: false }; }, \
                 return: function() { count = count + 1; return {}; } \
             }; } }; \
             WeakSet.prototype.add = function() { throw new Error('stop'); }; \
             try { new WeakSet(iterable); } catch (_) {} \
             count;"
        ),
        Ok(Value::number(1.0))
    );
}

#[test]
fn evaluates_weak_set_basic_methods() {
    assert_eq!(
        eval("let key = {}; let set = new WeakSet(); set.add(key) === set;"),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval("let key = {}; let set = new WeakSet(); set.add(key); set.has(key);"),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(
            "let key = {}; let set = new WeakSet(); set.add(key); set.delete(key) + ':' + set.delete(key) + ':' + set.has(key);"
        ),
        Ok(Value::string("true:false:false".to_owned().into()))
    );
}

#[test]
fn evaluates_weak_set_object_value_identity() {
    assert_eq!(
        eval(
            "let a = {}; let b = {}; let set = new WeakSet(); set.add(a); set.has(a) + ':' + set.has(b);"
        ),
        Ok(Value::string("true:false".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let array = []; let fn = function() {}; let set = new WeakSet(); set.add(array); set.add(fn); set.has(array) + ':' + set.has(fn);"
        ),
        Ok(Value::string("true:true".to_owned().into()))
    );
}

#[test]
fn rejects_weak_set_invalid_receivers_and_primitive_add_values() {
    assert!(eval("WeakSet.prototype.has.call({}, {});").is_err());
    assert!(eval("WeakSet.prototype.add.call({}, {});").is_err());
    assert!(eval("new WeakSet().add('key');").is_err());
    assert_eq!(
        eval(
            "let value = Symbol('value'); let set = new WeakSet(); set.add(value); set.has(value);"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(
            "let set = new WeakSet(); let caught = false; try { set.add(Symbol.for('value')); } catch (error) { caught = error instanceof TypeError; } caught;"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval("let set = new WeakSet(); !set.has('key') && !set.delete('key');"),
        Ok(Value::boolean(true))
    );
}
