use crate::{JsString, RuntimeError, Value};

use super::super::indexing::this_js_string_value;

pub(crate) fn native_string_prototype_trim(
    this_value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let value = this_js_string_value(this_value, env)?;
    let (start, end) = value.units().trim_range(true, true);
    Ok(Value::string(value.slice_units(start, end)))
}

pub(crate) fn native_string_prototype_trim_end(
    this_value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let value = this_js_string_value(this_value, env)?;
    let (start, end) = value.units().trim_range(false, true);
    Ok(Value::string(value.slice_units(start, end)))
}

pub(crate) fn native_string_prototype_trim_start(
    this_value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let value = this_js_string_value(this_value, env)?;
    let (start, end) = value.units().trim_range(true, false);
    Ok(Value::string(value.slice_units(start, end)))
}

pub(crate) fn native_string_prototype_to_string(
    this_value: Value,
    _env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    Ok(Value::string(strict_this_string_value(this_value)?))
}

/// thisStringValue: the primitive or the wrapper's string data, shared.
fn strict_this_string_value(value: Value) -> Result<JsString, RuntimeError> {
    match value.into_owned() {
        crate::ValueOwned::String(value) => Ok(value),
        crate::ValueOwned::Object(object) => object.string_data().ok_or_else(string_receiver_error),
        _ => Err(string_receiver_error()),
    }
}

fn string_receiver_error() -> RuntimeError {
    RuntimeError {
        thrown: None,
        message: "TypeError: String.prototype.toString requires a string receiver".to_owned(),
    }
}
