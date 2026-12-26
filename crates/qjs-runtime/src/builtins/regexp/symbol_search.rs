use crate::conversion::arg;
use crate::{RuntimeError, Value, property_value, to_js_string_value_with_env};

pub(crate) fn native_regexp_prototype_search(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    if !this_value.is_object() {
        return Err(RuntimeError::msg(
            "RegExp.prototype[Symbol.search] requires an object receiver",
        ));
    }
    let input = to_js_string_value_with_env(arg(argument_values, 0), env)?;
    let previous_last_index = property_value(this_value.clone(), "lastIndex", env)?;
    if !previous_last_index.same_value(&Value::number(0.0)) {
        super::exec::set_last_index(this_value.clone(), Value::number(0.0), "search", env)?;
    }
    let result = super::exec::regexp_exec(this_value.clone(), &input, env)?;
    let current_last_index = property_value(this_value.clone(), "lastIndex", env)?;
    if !current_last_index.same_value(&previous_last_index) {
        super::exec::set_last_index(this_value.clone(), previous_last_index, "search", env)?;
    }
    if matches!(result.view(), crate::ValueView::Null) {
        Ok(Value::number(-1.0))
    } else {
        property_value(result, "index", env)
    }
}
