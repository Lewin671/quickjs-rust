use crate::{Value, eval};

#[test]
fn evaluates_array_search_builtins() {
    assert_eq!(eval("[1, 2, 3].at(1);"), Ok(Value::number(2.0)));
    assert_eq!(eval("[1, 2, 3].at(-1);"), Ok(Value::number(3.0)));
    assert_eq!(eval("[1, 2, 3].at(5);"), Ok(Value::undefined()));
    assert_eq!(
        eval("Array.prototype.at.call('abc', -2);"),
        Ok(Value::string("b".to_owned().into()))
    );
    assert_eq!(
        eval("Array.prototype.at.call({ length: 2, 1: 'x' }, 1);"),
        Ok(Value::string("x".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let log = ''; let object = {}; Object.defineProperty(object, 'length', { get: function() { log += 'l'; return 2; } }); Object.defineProperty(object, '1', { get: function() { log += 'g'; return 7; } }); Array.prototype.at.call(object, { valueOf: function() { log += 'i'; return -1; } }) + ':' + log;"
        ),
        Ok(Value::string("7:lig".to_owned().into()))
    );
    assert!(eval("Array.prototype.at.call(null, 0);").is_err());
    assert!(eval("Array.prototype.at.call(undefined, 0);").is_err());

    assert_eq!(eval("[1, 2, 1].indexOf(1);"), Ok(Value::number(0.0)));
    assert_eq!(eval("[1, 2, 1].indexOf(1, 1);"), Ok(Value::number(2.0)));
    assert_eq!(eval("[1, 2, 1].indexOf(1, -1);"), Ok(Value::number(2.0)));
    assert_eq!(eval("[1, 2, 1].indexOf(1, -5);"), Ok(Value::number(0.0)));
    assert_eq!(eval("[1, 2, 3].indexOf(4);"), Ok(Value::number(-1.0)));
    assert_eq!(
        eval("[false, 'false'].indexOf(false);"),
        Ok(Value::number(0.0))
    );
    assert_eq!(
        eval("[false, 'false'].indexOf('false');"),
        Ok(Value::number(1.0))
    );
    assert_eq!(
        eval("Array.prototype.indexOf.call('abc', 'b');"),
        Ok(Value::number(1.0))
    );
    assert_eq!(
        eval("Array.prototype.indexOf.call({ length: 3, 2: 'x' }, 'x');"),
        Ok(Value::number(2.0))
    );
    assert_eq!(
        eval("[, undefined].indexOf(undefined);"),
        Ok(Value::number(1.0))
    );
    assert_eq!(
        eval(
            "let calls = 0; [0, 1].indexOf(1, { valueOf: function() { calls += 1; return 1; } }) + ':' + calls;"
        ),
        Ok(Value::string("1:1".to_owned().into()))
    );
    assert_eq!(eval("[1, 2, 1].lastIndexOf(1);"), Ok(Value::number(2.0)));
    assert_eq!(eval("[1, 2, 1].lastIndexOf(1, 1);"), Ok(Value::number(0.0)));
    assert_eq!(
        eval("[1, 2, 1].lastIndexOf(1, -2);"),
        Ok(Value::number(0.0))
    );
    assert_eq!(
        eval("[1, 2, 1].lastIndexOf(1, -5);"),
        Ok(Value::number(-1.0))
    );
    assert_eq!(eval("[1, 2, 3].lastIndexOf(4);"), Ok(Value::number(-1.0)));
    assert_eq!(
        eval("[false, 'false'].lastIndexOf(false);"),
        Ok(Value::number(0.0))
    );
    assert_eq!(
        eval("Array.prototype.lastIndexOf.call('abc', 'b');"),
        Ok(Value::number(1.0))
    );
    assert_eq!(
        eval("Array.prototype.lastIndexOf.call({ length: 3, 2: 'x' }, 'x');"),
        Ok(Value::number(2.0))
    );
    assert_eq!(
        eval("[undefined, ,].lastIndexOf(undefined);"),
        Ok(Value::number(0.0))
    );
    assert_eq!(
        eval(
            "let calls = 0; [0, 1, 2].lastIndexOf(1, { valueOf: function() { calls += 1; return 1; } }) + ':' + calls;"
        ),
        Ok(Value::string("1:1".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let array = [5, undefined, 7]; \
             let log = []; \
             let proxy = new Proxy(Array.prototype, { \
               has: function(target, key) { log.push('has:' + key); return key in target; }, \
               get: function() { throw new Error('unexpected get'); } \
             }); \
             Object.setPrototypeOf(array, proxy); \
             let fromIndex = { valueOf: function() { array.length = 0; return 2; } }; \
             Array.prototype.lastIndexOf.call(array, 100, fromIndex); \
             log.join('|');"
        ),
        Ok(Value::string("has:2|has:1|has:0".to_owned().into()))
    );
    assert_eq!(eval("[1, 2, 3].includes(2);"), Ok(Value::boolean(true)));
    assert_eq!(eval("[1, 2, 3].includes(4);"), Ok(Value::boolean(false)));
    assert_eq!(eval("[1, 2, 3].includes(1, 1);"), Ok(Value::boolean(false)));
    assert_eq!(eval("[1, 2, 3].includes(3, -1);"), Ok(Value::boolean(true)));
    assert_eq!(eval("[0 / 0].includes(0 / 0);"), Ok(Value::boolean(true)));
    assert_eq!(
        eval("Array.prototype.includes.call('abc', 'b');"),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval("Array.prototype.includes.call({ length: 2, 1: 'x' }, 'x');"),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(
            "let calls = 0; let object = { length: 3, 0: 'a' }; Object.defineProperty(object, '1', { get: function() { calls += 1; object[2] = 'z'; return 'b'; } }); Array.prototype.includes.call(object, 'z') + ':' + calls;"
        ),
        Ok(Value::string("true:1".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let calls = 0; [0, 1].includes(1, { valueOf: function() { calls += 1; return 1; } }) + ':' + calls;"
        ),
        Ok(Value::string("true:1".to_owned().into()))
    );
    assert!(eval("Array.prototype.includes.call(null, 0);").is_err());
    assert!(eval("Array.prototype.includes.call(undefined, 0);").is_err());
}

#[test]
fn preserves_index_of_counted_loop_guards() {
    assert_eq!(
        eval(
            "(function () { var array = [1, 2, 3, 4]; var sum = 0; for (var i = 0; i < 100; i++) { sum += array.indexOf(3); } return sum; })();"
        ),
        Ok(Value::number(200.0))
    );
    assert_eq!(
        eval(
            "(function () { var array = [1, 2, 1]; var sum = 0; for (var i = 0; i < 4; i++) { sum += array.indexOf(1, -2); } return sum; })();"
        ),
        Ok(Value::number(8.0))
    );
    assert_eq!(
        eval(
            "(function () { var calls = 0; var array = [1, 2, 3, 4]; array.indexOf = function (value) { calls += 1; return value; }; var sum = 0; for (var i = 0; i < 4; i++) { sum += array.indexOf(3); } return calls === 4 && sum === 12; })();"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(
            "(function () { var calls = 0; Array.prototype.indexOf = function (value) { calls += 1; return value; }; var array = [1, 2, 3, 4]; var sum = 0; for (var i = 0; i < 4; i++) { sum += array.indexOf(3); } return calls === 4 && sum === 12; })();"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(
            "(function () { var reads = 0; var array = [1, 2, 3, 4]; Object.defineProperty(array, 'indexOf', { get: function () { reads += 1; return Array.prototype.indexOf; } }); var sum = 0; for (var i = 0; i < 4; i++) { sum += array.indexOf(3); } return reads === 4 && sum === 8; })();"
        ),
        Ok(Value::boolean(true))
    );
}
