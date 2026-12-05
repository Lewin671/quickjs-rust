use crate::{JsString, RuntimeError, Value};

use super::super::indexing::{
    relative_string_code_unit_index, this_js_string_value, to_char_code_position,
};

pub(crate) fn native_string_prototype_at(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let value = this_js_string_value(this_value, env)?;
    let Some(index) = relative_string_code_unit_index(
        value.len_units(),
        argument_values
            .first()
            .cloned()
            .unwrap_or(Value::undefined()),
        env,
    )?
    else {
        return Ok(Value::undefined());
    };

    let Some(code_unit) = value.unit_at(index) else {
        return Ok(Value::undefined());
    };
    Ok(Value::string(JsString::from_code_unit(code_unit)))
}

pub(crate) fn native_string_prototype_char_at(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let value = this_js_string_value(this_value, env)?;
    let position = to_char_code_position(
        argument_values
            .first()
            .cloned()
            .unwrap_or(Value::undefined()),
        env,
    )?;
    if position < 0.0 || !position.is_finite() {
        return Ok(Value::string(JsString::default()));
    }
    let index = position as usize;
    Ok(Value::string(
        value
            .unit_at(index)
            .map(JsString::from_code_unit)
            .unwrap_or_default(),
    ))
}

pub(crate) fn native_string_prototype_char_code_at(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let value = this_js_string_value(this_value, env)?;
    let position = to_char_code_position(
        argument_values
            .first()
            .cloned()
            .unwrap_or(Value::undefined()),
        env,
    )?;
    if position < 0.0 || !position.is_finite() {
        return Ok(Value::number(f64::NAN));
    }

    let index = position as usize;
    Ok(value
        .unit_at(index)
        .map(|code_unit| Value::number(f64::from(code_unit)))
        .unwrap_or(Value::number(f64::NAN)))
}

pub(crate) fn native_string_prototype_code_point_at(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let value = this_js_string_value(this_value, env)?;
    let position = to_char_code_position(
        argument_values
            .first()
            .cloned()
            .unwrap_or(Value::undefined()),
        env,
    )?;
    if position < 0.0 || !position.is_finite() {
        return Ok(Value::undefined());
    }

    let index = position as usize;
    Ok(value
        .code_point_at(index)
        .map(|cp| Value::number(f64::from(cp)))
        .unwrap_or(Value::undefined()))
}
