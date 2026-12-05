use crate::{
    JsString, PropertyKey, RuntimeError, Value, call_function, property_value, reflect, symbol,
    to_js_string_value_with_env,
};

pub(crate) fn native_regexp_prototype_search(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    if !is_object_value(&this_value) {
        return Err(RuntimeError {
            thrown: None,
            message: "RegExp.prototype[Symbol.search] requires an object receiver".to_owned(),
        });
    }
    let input = to_js_string_value_with_env(
        argument_values
            .first()
            .cloned()
            .unwrap_or(Value::undefined()),
        env,
    )?;
    let previous_last_index = property_value(this_value.clone(), "lastIndex", env)?;
    if !previous_last_index.same_value(&Value::number(0.0)) {
        set_last_index(this_value.clone(), Value::number(0.0), env)?;
    }
    let exec = property_value(this_value.clone(), "exec", env)?;
    let result = call_function(
        exec,
        this_value.clone(),
        vec![Value::string(input)],
        env,
        false,
    )?;
    let current_last_index = property_value(this_value.clone(), "lastIndex", env)?;
    if !current_last_index.same_value(&previous_last_index) {
        set_last_index(this_value.clone(), previous_last_index, env)?;
    }
    match result.into_owned() {
        crate::ValueOwned::Array(array) => property_value(Value::array(array), "index", env),
        crate::ValueOwned::Object(object) if symbol::is_symbol_primitive(&object) => {
            Err(exec_result_error())
        }
        crate::ValueOwned::Object(object) => property_value(Value::object(object), "index", env),
        crate::ValueOwned::Function(function) => {
            property_value(Value::function(function), "index", env)
        }
        crate::ValueOwned::Map(map) => property_value(Value::map(map), "index", env),
        crate::ValueOwned::Set(set) => property_value(Value::set(set), "index", env),
        crate::ValueOwned::Null => Ok(Value::number(-1.0)),
        _ => Err(exec_result_error()),
    }
}

fn exec_result_error() -> RuntimeError {
    RuntimeError {
        thrown: None,
        message: "TypeError: RegExp exec must return an object or null".to_owned(),
    }
}

fn set_last_index(
    receiver: Value,
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<(), RuntimeError> {
    if reflect::ordinary_set(
        receiver.clone(),
        &PropertyKey::String(JsString::from("lastIndex")),
        value,
        receiver,
        env,
    )? {
        Ok(())
    } else {
        Err(RuntimeError {
            thrown: None,
            message: "TypeError: RegExp.prototype[Symbol.search] cannot set lastIndex".to_owned(),
        })
    }
}

fn is_object_value(value: &Value) -> bool {
    matches!(
        value.view(),
        crate::ValueView::Object(object) if !symbol::is_symbol_primitive(object)
    ) || matches!(
        value.view(),
        crate::ValueView::Array(_)
            | crate::ValueView::Function(_)
            | crate::ValueView::Map(_)
            | crate::ValueView::Set(_)
    )
}
