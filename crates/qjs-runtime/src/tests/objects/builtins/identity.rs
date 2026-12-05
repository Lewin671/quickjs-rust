use crate::{Value, eval};

#[test]
fn evaluates_object_identity_builtins() {
    assert_eq!(eval("Object.is.length;"), Ok(Value::number(2.0)));
    assert_eq!(eval("Object.is(NaN, NaN);"), Ok(Value::boolean(true)));
    assert_eq!(eval("Object.is(+0, -0);"), Ok(Value::boolean(false)));
    assert_eq!(eval("Object.is(-0, -0);"), Ok(Value::boolean(true)));
    assert_eq!(eval("Object.is(1, 1);"), Ok(Value::boolean(true)));
    assert_eq!(eval("Object.is(1, '1');"), Ok(Value::boolean(false)));
    assert_eq!(
        eval("let object = {}; Object.is(object, object);"),
        Ok(Value::boolean(true))
    );
    assert_eq!(eval("Object.is({}, {});"), Ok(Value::boolean(false)));
    assert_eq!(eval("Object.is();"), Ok(Value::boolean(true)));
    assert_eq!(eval("Object.is(0);"), Ok(Value::boolean(false)));
}
