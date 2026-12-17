use crate::{RuntimeError, Value};

use super::{
    array_like::array_like_length,
    indexing::{array_slice_end, array_slice_start},
};

const MAX_SAFE_INTEGER_LENGTH: usize = 9_007_199_254_740_991;

pub(crate) fn native_array_prototype_fill(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let source = array_like_length(this_value, "Array.prototype.fill", env)?;
    let receiver = source.receiver;
    let length = source.length;
    let start = array_slice_start(
        length,
        argument_values
            .get(1)
            .cloned()
            .unwrap_or(Value::undefined()),
        env,
    )?;
    let end = array_slice_end(
        length,
        argument_values
            .get(2)
            .cloned()
            .unwrap_or(Value::undefined()),
        env,
    )?;
    let value = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    if let crate::ValueView::Array(array) = receiver.view()
        && array.fill_plain_dense(env, start, end, &value)
    {
        return Ok(receiver);
    }
    for index in start..end {
        if !crate::property::set_index_property(receiver.clone(), index, value.clone(), env)? {
            return Err(copy_within_set_error());
        }
    }
    Ok(receiver)
}

pub(crate) fn native_array_prototype_copy_within(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let source = array_like_length(this_value, "Array.prototype.copyWithin", env)?;
    let receiver = source.receiver;
    let length = source.length;
    let target = array_slice_start(
        length,
        argument_values
            .first()
            .cloned()
            .unwrap_or(Value::undefined()),
        env,
    )?;
    let start = array_slice_start(
        length,
        argument_values
            .get(1)
            .cloned()
            .unwrap_or(Value::undefined()),
        env,
    )?;
    let end = array_slice_end(
        length,
        argument_values
            .get(2)
            .cloned()
            .unwrap_or(Value::undefined()),
        env,
    )?;
    let count = (end.saturating_sub(start)).min(length.saturating_sub(target));
    if count == 0 {
        return Ok(receiver);
    }

    if let crate::ValueView::Array(array) = receiver.view()
        && let Some(true) = array.with_plain_dense_mutation(env, 0, |elements| {
            if elements.len() != length
                || start + count > elements.len()
                || target + count > elements.len()
            {
                return false;
            }
            let backwards = start < target && target < start + count;
            if backwards {
                for offset in (0..count).rev() {
                    elements[target + offset] = elements[start + offset].clone();
                }
            } else {
                for offset in 0..count {
                    elements[target + offset] = elements[start + offset].clone();
                }
            }
            true
        })
    {
        return Ok(receiver);
    }

    let backwards = start < target && target < start + count;
    for offset in 0..count {
        let index = if backwards {
            count - 1 - offset
        } else {
            offset
        };
        if let Some(value) =
            crate::property::get_present_index_property(&receiver, start + index, env)?
        {
            if !crate::property::set_index_property(receiver.clone(), target + index, value, env)? {
                return Err(copy_within_set_error());
            }
        } else {
            delete_array_like_index_property(receiver.clone(), target + index, env)?;
        }
    }
    Ok(receiver)
}

pub(super) fn set_array_like_property(
    receiver: Value,
    key: String,
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<(), RuntimeError> {
    set_array_like_property_with_error(receiver, key, value, env, copy_within_set_error)
}

pub(super) fn set_array_like_index_property(
    receiver: Value,
    index: usize,
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<(), RuntimeError> {
    set_array_like_index_property_with_error(receiver, index, value, env, copy_within_set_error)
}

pub(super) fn delete_array_like_index_property(
    receiver: Value,
    index: usize,
    env: &mut crate::context::Context<'_>,
) -> Result<(), RuntimeError> {
    delete_array_like_index_property_with_error(receiver, index, env, copy_within_delete_error)
}

pub(super) fn set_array_like_property_with_error(
    receiver: Value,
    key: String,
    value: Value,
    env: &mut crate::context::Context<'_>,
    error: fn() -> RuntimeError,
) -> Result<(), RuntimeError> {
    if crate::bytecode::set_object_property(receiver, key, value, env)? {
        Ok(())
    } else {
        Err(error())
    }
}

pub(super) fn set_array_like_index_property_with_error(
    receiver: Value,
    index: usize,
    value: Value,
    env: &mut crate::context::Context<'_>,
    error: fn() -> RuntimeError,
) -> Result<(), RuntimeError> {
    if crate::property::set_index_property(receiver, index, value, env)? {
        Ok(())
    } else {
        Err(error())
    }
}

pub(super) fn delete_array_like_index_property_with_error(
    receiver: Value,
    index: usize,
    env: &mut crate::context::Context<'_>,
    error: fn() -> RuntimeError,
) -> Result<(), RuntimeError> {
    if crate::property::delete_index_property(receiver, index, env)? {
        Ok(())
    } else {
        Err(error())
    }
}

fn copy_within_set_error() -> RuntimeError {
    RuntimeError {
        thrown: None,
        message: "TypeError: Array.prototype.copyWithin cannot set target property".to_owned(),
    }
}

fn copy_within_delete_error() -> RuntimeError {
    RuntimeError {
        thrown: None,
        message: "TypeError: Array.prototype.copyWithin cannot delete target property".to_owned(),
    }
}

pub(crate) fn native_array_prototype_push(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    if matches!(this_value.view(), crate::ValueView::String(_)) {
        return Err(push_length_error());
    }

    // An ordinary dense array cannot observe the per-index property protocol
    // the specification describes, so append straight to its elements.
    if let crate::ValueView::Array(array) = (this_value).view()
        && let Some(length) =
            array.with_plain_dense_mutation(env, argument_values.len(), |elements| {
                elements.extend(argument_values.iter().cloned());
                elements.len()
            })
    {
        return Ok(Value::number(length as f64));
    }

    let source = array_like_length(this_value, "Array.prototype.push", env)?;
    let receiver = source.receiver;
    let length = source.length;
    let new_length = length
        .checked_add(argument_values.len())
        .filter(|length| *length <= MAX_SAFE_INTEGER_LENGTH)
        .ok_or_else(push_length_error)?;
    for (offset, value) in argument_values.iter().cloned().enumerate() {
        push_set_property(receiver.clone(), length + offset, value, env)?;
    }
    push_set_length(receiver, new_length, env)?;
    Ok(Value::number(new_length as f64))
}

fn push_set_property(
    receiver: Value,
    index: usize,
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<(), RuntimeError> {
    set_array_like_index_property_with_error(receiver, index, value, env, push_property_error)
}

fn push_set_length(
    receiver: Value,
    length: usize,
    env: &mut crate::context::Context<'_>,
) -> Result<(), RuntimeError> {
    set_array_like_property_with_error(
        receiver,
        "length".to_owned(),
        Value::number(length as f64),
        env,
        push_length_error,
    )
}

fn push_property_error() -> RuntimeError {
    RuntimeError {
        thrown: None,
        message: "TypeError: Array.prototype.push cannot set property".to_owned(),
    }
}

fn push_length_error() -> RuntimeError {
    RuntimeError {
        thrown: None,
        message: "TypeError: Array.prototype.push cannot set length".to_owned(),
    }
}

pub(crate) fn native_array_prototype_pop(
    this_value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    if matches!(this_value.view(), crate::ValueView::String(_)) {
        return Err(pop_length_error());
    }

    if let crate::ValueView::Array(array) = (this_value).view()
        && let Some(last) = array.with_plain_dense_mutation(env, 0, |elements| elements.pop())
    {
        return Ok(last.unwrap_or(Value::undefined()));
    }

    let source = array_like_length(this_value, "Array.prototype.pop", env)?;
    let receiver = source.receiver;
    let length = source.length;
    if length == 0 {
        if let crate::ValueOwned::Array(elements) = receiver.clone().into_owned() {
            let _ = elements.pop();
        }
        pop_set_length(receiver, 0, env)?;
        return Ok(Value::undefined());
    }

    let new_length = length - 1;
    let element = crate::property::property_index_value(receiver.clone(), new_length, env)?;
    pop_delete_property(receiver.clone(), new_length, env)?;
    pop_set_length(receiver, new_length, env)?;
    Ok(element)
}

fn pop_delete_property(
    receiver: Value,
    index: usize,
    env: &mut crate::context::Context<'_>,
) -> Result<(), RuntimeError> {
    delete_array_like_index_property_with_error(receiver, index, env, pop_delete_error)
}

fn pop_set_length(
    receiver: Value,
    length: usize,
    env: &mut crate::context::Context<'_>,
) -> Result<(), RuntimeError> {
    set_array_like_property_with_error(
        receiver,
        "length".to_owned(),
        Value::number(length as f64),
        env,
        pop_length_error,
    )
}

fn pop_delete_error() -> RuntimeError {
    RuntimeError {
        thrown: None,
        message: "TypeError: Array.prototype.pop cannot delete property".to_owned(),
    }
}

fn pop_length_error() -> RuntimeError {
    RuntimeError {
        thrown: None,
        message: "TypeError: Array.prototype.pop cannot set length".to_owned(),
    }
}

pub(crate) fn native_array_prototype_reverse(
    this_value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let source = array_like_length(this_value, "Array.prototype.reverse", env)?;
    let receiver = source.receiver;
    let length = source.length;
    if length < 2 {
        return Ok(receiver);
    }

    if let crate::ValueView::Array(array) = receiver.view()
        && array
            .with_plain_dense_mutation(env, 0, |elements| elements.reverse())
            .is_some()
    {
        return Ok(receiver);
    }

    for lower in 0..(length / 2) {
        let upper = length - lower - 1;
        let lower_value = crate::property::get_present_index_property(&receiver, lower, env)?;
        let upper_value = crate::property::get_present_index_property(&receiver, upper, env)?;

        match (lower_value, upper_value) {
            (Some(lower_value), Some(upper_value)) => {
                if !crate::property::set_index_property(receiver.clone(), lower, upper_value, env)?
                    || !crate::property::set_index_property(
                        receiver.clone(),
                        upper,
                        lower_value,
                        env,
                    )?
                {
                    return Err(copy_within_set_error());
                }
            }
            (Some(lower_value), None) => {
                delete_array_like_index_property(receiver.clone(), lower, env)?;
                if !crate::property::set_index_property(receiver.clone(), upper, lower_value, env)?
                {
                    return Err(copy_within_set_error());
                }
            }
            (None, Some(upper_value)) => {
                if !crate::property::set_index_property(receiver.clone(), lower, upper_value, env)?
                {
                    return Err(copy_within_set_error());
                }
                delete_array_like_index_property(receiver.clone(), upper, env)?;
            }
            (None, None) => {}
        }
    }
    Ok(receiver)
}
