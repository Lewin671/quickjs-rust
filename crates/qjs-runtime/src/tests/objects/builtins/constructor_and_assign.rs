use crate::{Value, eval};

#[test]
fn evaluates_object_constructor_and_assign() {
    assert_eq!(
        eval("typeof Object;"),
        Ok(Value::string("function".to_owned().into()))
    );
    assert_eq!(eval("Object.length;"), Ok(Value::number(1.0)));
    assert_eq!(eval("Object.assign.length;"), Ok(Value::number(2.0)));
    assert_eq!(
        eval(
            "let target = { foo: 1 }; let result = Object.assign(target, { a: 2 }); result === target;"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval("let target = { foo: 1 }; Object.assign(target, { a: 2 }); target.a;"),
        Ok(Value::number(2.0))
    );
    assert_eq!(
        eval(
            "let target = { a: 1 }; Object.assign(target, { a: 5 }, { b: 6 }); target.a + target.b;"
        ),
        Ok(Value::number(11.0))
    );
    assert_eq!(
        eval("let target = {}; Object.assign(target, 'ab', null, undefined); target[1];"),
        Ok(Value::string("b".to_owned().into()))
    );
    assert_eq!(
        eval("let result = Object.assign('a'); typeof result + ':' + result.valueOf();"),
        Ok(Value::string("object:a".to_owned().into()))
    );
    assert_eq!(
        eval("let result = Object.assign(1, { a: 2 }); result.valueOf() + result.a;"),
        Ok(Value::number(3.0))
    );
    assert_eq!(
        eval("let result = Object.assign(true, { a: 2 }); result.valueOf() && result.a === 2;"),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(
            "let result = Object.assign(Symbol('foo'), { a: 1 }); typeof result + ':' + result.toString() + ':' + result.a;"
        ),
        Ok(Value::string("object:Symbol(foo):1".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let target = {}; Object.assign(target, Object.create({ inherited: 1 })); Object.keys(target).length;"
        ),
        Ok(Value::number(0.0))
    );
    assert_eq!(
        eval(
            "let target = []; let result = Object.assign(target, { 0: 'a', 2: 'c' }); (result === target) + ':' + target.length + ':' + target.join('-');"
        ),
        Ok(Value::string("true:3:a--c".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let target = [1]; Object.assign(target, { label: 'ok' }); target.length + ':' + target.label;"
        ),
        Ok(Value::string("1:ok".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let target = [1, 2, 3]; Object.assign(target, { length: 1 }); target.length + ':' + target.join('-');"
        ),
        Ok(Value::string("1:1".to_owned().into()))
    );
    assert!(
        eval(
            "let target = {}; Object.defineProperty(target, 'attr', { value: 0, writable: false }); Object.assign(target, { attr: 1 });"
        )
        .is_err()
    );
    assert!(eval("Object.assign('a', [1]);").is_err());
    assert_eq!(
        eval(
            "let target = {}; let seen = 0; Object.defineProperty(target, 'attr', { set: function(value) { seen = value; } }); Object.assign(target, { attr: 3 }); seen;"
        ),
        Ok(Value::number(3.0))
    );
    assert_eq!(
        eval(
            "let target = 12; let result = Object.assign(target, 'aaa', 'bb2b', '1c'); Object.getOwnPropertyNames(result).length + ':' + result[0] + ':' + result[1] + ':' + result[2] + ':' + result[3];"
        ),
        Ok(Value::string("4:1:c:2:b".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let seen = 1; let target = Object.seal({ set value(next) { seen = next; } }); Object.assign(target, { value: 2 }); seen;"
        ),
        Ok(Value::number(2.0))
    );
    assert_eq!(
        eval(
            "let symbol = Symbol(); let target = { [symbol]: 1 }; Object.seal(target); Object.assign(target, { [symbol]: 2 }); target[symbol];"
        ),
        Ok(Value::number(2.0))
    );
    assert_eq!(
        eval(
            "let symbol = Symbol(); let seen = 1; let target = { set [symbol](next) { seen = next; } }; Object.seal(target); Object.assign(target, { [symbol]: 2 }); seen;"
        ),
        Ok(Value::number(2.0))
    );
}

#[test]
fn object_constructor_subclass_ignores_value_argument() {
    // new Subclass(value) ignores `value` and uses NewTarget.prototype.
    assert_eq!(
        eval(
            "class O extends Object {} var o = new O({ a: 1 }); o.a === undefined && Object.getPrototypeOf(o) === O.prototype;"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(
            "class O extends Object {} var o = Reflect.construct(Object, [{ b: 2 }], O); o.b === undefined && Object.getPrototypeOf(o) === O.prototype;"
        ),
        Ok(Value::boolean(true))
    );
}
