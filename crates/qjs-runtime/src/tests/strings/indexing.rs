use crate::{Value, eval};

#[test]
fn evaluates_string_member_access() {
    assert_eq!(eval("'abc'.length;"), Ok(Value::number(3.0)));
    assert_eq!(eval("''.length;"), Ok(Value::number(0.0)));
    assert_eq!(eval("'abc'[0];"), Ok(Value::string("a".to_owned().into())));
    assert_eq!(
        eval("'abc'['1'];"),
        Ok(Value::string("b".to_owned().into()))
    );
    assert_eq!(eval("'abc'[3];"), Ok(Value::undefined()));
    assert_eq!(eval("'abc'['01'];"), Ok(Value::undefined()));
}
