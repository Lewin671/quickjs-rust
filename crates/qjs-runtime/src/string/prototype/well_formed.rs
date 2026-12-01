use crate::{RuntimeError, Value};

use super::super::indexing::this_js_string_value;

pub(crate) fn native_string_prototype_is_well_formed(
    this_value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let value = this_js_string_value(this_value, env)?;
    Ok(Value::Boolean(value.is_well_formed()))
}

pub(crate) fn native_string_prototype_to_well_formed(
    this_value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let value = this_js_string_value(this_value, env)?;
    Ok(Value::String(value.to_well_formed()))
}
