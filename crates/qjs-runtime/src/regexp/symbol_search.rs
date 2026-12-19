use crate::{
    JsString, PropertyKey, RuntimeError, Value, property_value, reflect,
    to_js_string_value_with_env,
};

pub(crate) fn native_regexp_prototype_search(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    if !this_value.is_object() {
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
    let result = super::exec::regexp_exec(this_value.clone(), &input, env)?;
    let current_last_index = property_value(this_value.clone(), "lastIndex", env)?;
    if !current_last_index.same_value(&previous_last_index) {
        set_last_index(this_value.clone(), previous_last_index, env)?;
    }
    if matches!(result.view(), crate::ValueView::Null) {
        Ok(Value::number(-1.0))
    } else {
        property_value(result, "index", env)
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
