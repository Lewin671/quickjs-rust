use crate::{RuntimeError, Value, property_value, to_length_with_env, to_number_with_env};

use super::{array_like::array_like_length, species::array_species_create};

const MAX_SAFE_LENGTH: usize = (1usize << 53) - 1;

pub(crate) fn native_array_prototype_flat(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let source = array_like_length(this_value, "Array.prototype.flat", env)?;
    let depth = flat_depth(
        argument_values
            .first()
            .cloned()
            .unwrap_or(Value::undefined()),
        env,
    )?;
    let result = array_species_create(source.receiver.clone(), 0, "flat", env)?;
    flatten_source_into_result(
        result.clone(),
        0,
        source.receiver,
        source.length,
        depth,
        env,
    )?;
    Ok(result)
}

pub(crate) fn native_array_prototype_flat_map(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let source = array_like_length(this_value, "Array.prototype.flatMap", env)?;
    let callback = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    if !matches!(callback.view(), crate::ValueView::Function(_)) {
        return Err(RuntimeError {
            thrown: None,
            message: "Array.prototype.flatMap callback is not callable".to_owned(),
        });
    }
    let result = array_species_create(source.receiver.clone(), 0, "flatMap", env)?;

    let callback_this = argument_values
        .get(1)
        .cloned()
        .unwrap_or(Value::undefined());
    let mut target_index = 0;
    for index in 0..source.length {
        let Some(value) =
            crate::property::get_present_index_property(&source.receiver, index, env)?
        else {
            continue;
        };
        let mapped = crate::function::call_function_slice(
            &callback,
            callback_this.clone(),
            &[value, Value::number(index as f64), source.receiver.clone()],
            env,
        )?;
        target_index = flatten_value_into_result(result.clone(), target_index, mapped, 1, env)?;
    }

    Ok(result)
}

fn flat_depth(value: Value, env: &mut crate::context::Context<'_>) -> Result<usize, RuntimeError> {
    let number = match value.into_owned() {
        crate::ValueOwned::Undefined => return Ok(1),
        value => {
            let value = value.into_value();
            to_number_with_env(value, env)?
        }
    };

    if number.is_nan() || number <= 0.0 {
        return Ok(0);
    }
    if number.is_infinite() {
        return Ok(usize::MAX);
    }
    Ok(number.trunc() as usize)
}

fn flatten_source_into_result(
    target: Value,
    mut target_index: usize,
    receiver: Value,
    length: usize,
    depth: usize,
    env: &mut crate::context::Context<'_>,
) -> Result<usize, RuntimeError> {
    for source_index in 0..length {
        let Some(value) =
            crate::property::get_present_index_property(&receiver, source_index, env)?
        else {
            continue;
        };
        if should_flatten(value.clone(), depth)? {
            let element_length = flattenable_length(value.clone(), env)?;
            target_index = flatten_source_into_result(
                target.clone(),
                target_index,
                value,
                element_length,
                depth.saturating_sub(1),
                env,
            )?;
        } else {
            if target_index >= MAX_SAFE_LENGTH {
                return Err(RuntimeError {
                    thrown: None,
                    message: "TypeError: invalid array length".to_owned(),
                });
            }
            if !crate::property::create_index_data_property(
                target.clone(),
                target_index,
                value,
                env,
            )? {
                return Err(RuntimeError {
                    thrown: None,
                    message: "TypeError: Array.prototype.flat cannot create result property"
                        .to_owned(),
                });
            }
            target_index += 1;
        }
    }
    Ok(target_index)
}

fn flatten_value_into_result(
    target: Value,
    target_index: usize,
    value: Value,
    depth: usize,
    env: &mut crate::context::Context<'_>,
) -> Result<usize, RuntimeError> {
    if should_flatten(value.clone(), depth)? {
        let element_length = flattenable_length(value.clone(), env)?;
        return flatten_source_into_result(
            target,
            target_index,
            value,
            element_length,
            depth.saturating_sub(1),
            env,
        );
    }

    if target_index >= MAX_SAFE_LENGTH {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: invalid array length".to_owned(),
        });
    }
    if !crate::property::create_index_data_property(target, target_index, value, env)? {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: Array.prototype.flat cannot create result property".to_owned(),
        });
    }
    Ok(target_index + 1)
}

fn should_flatten(value: Value, depth: usize) -> Result<bool, RuntimeError> {
    if depth == 0 {
        return Ok(false);
    }
    match value.into_owned() {
        crate::ValueOwned::Array(_) => Ok(true),
        crate::ValueOwned::Proxy(proxy) => crate::proxy::proxy_target_is_array_result(&proxy),
        _ => Ok(false),
    }
}

fn flattenable_length(
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<usize, RuntimeError> {
    match value.into_owned() {
        crate::ValueOwned::Array(array) => Ok(array.len()),
        value => {
            let value = value.into_value();
            to_length_with_env(property_value(value, "length", env)?, env)
        }
    }
}
