use crate::{RuntimeError, Value, conversion::arg};

use super::{
    array_like::array_like_length,
    indexing::{array_slice_end, array_slice_start},
};

const MAX_SAFE_INTEGER_LENGTH: usize = 9_007_199_254_740_991;
const COPY_WITHIN_SET_ERR: &str = "Array.prototype.copyWithin cannot set target property";
const COPY_WITHIN_DELETE_ERR: &str = "Array.prototype.copyWithin cannot delete target property";
const PUSH_SET_ERR: &str = "Array.prototype.push cannot set property";
const PUSH_LENGTH_ERR: &str = "Array.prototype.push cannot set length";
const POP_DELETE_ERR: &str = "Array.prototype.pop cannot delete property";
const POP_LENGTH_ERR: &str = "Array.prototype.pop cannot set length";

pub(crate) fn native_array_prototype_fill(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let source = array_like_length(this_value, "Array.prototype.fill", env)?;
    let receiver = source.receiver;
    let length = source.length;
    let start = array_slice_start(length, arg(argument_values, 1), env)?;
    let end = array_slice_end(length, arg(argument_values, 2), env)?;
    let value = arg(argument_values, 0);
    if let crate::ValueView::Array(array) = receiver.view()
        && array.fill_plain_dense(env, start, end, &value)
    {
        return Ok(receiver);
    }
    for index in start..end {
        set_array_like_index_property(receiver.clone(), index, value.clone(), env)?;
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
    let target = array_slice_start(length, arg(argument_values, 0), env)?;
    let start = array_slice_start(length, arg(argument_values, 1), env)?;
    let end = array_slice_end(length, arg(argument_values, 2), env)?;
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
            set_array_like_index_property(receiver.clone(), target + index, value, env)?;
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
    set_array_like_property_with_error(receiver, key, value, env, COPY_WITHIN_SET_ERR)
}

pub(super) fn set_array_like_index_property(
    receiver: Value,
    index: usize,
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<(), RuntimeError> {
    set_array_like_index_property_with_error(receiver, index, value, env, COPY_WITHIN_SET_ERR)
}

pub(super) fn delete_array_like_index_property(
    receiver: Value,
    index: usize,
    env: &mut crate::context::Context<'_>,
) -> Result<(), RuntimeError> {
    delete_array_like_index_property_with_error(receiver, index, env, COPY_WITHIN_DELETE_ERR)
}

pub(super) fn set_array_like_property_with_error(
    receiver: Value,
    key: String,
    value: Value,
    env: &mut crate::context::Context<'_>,
    error_detail: &'static str,
) -> Result<(), RuntimeError> {
    if crate::bytecode::set_object_property(receiver, key, value, env)? {
        Ok(())
    } else {
        Err(RuntimeError::type_error(error_detail))
    }
}

pub(super) fn set_array_like_length_with_error(
    receiver: Value,
    length: usize,
    env: &mut crate::context::Context<'_>,
    error_detail: &'static str,
) -> Result<(), RuntimeError> {
    set_array_like_property_with_error(
        receiver,
        "length".to_owned(),
        Value::number(length as f64),
        env,
        error_detail,
    )
}

pub(super) fn set_array_like_index_property_with_error(
    receiver: Value,
    index: usize,
    value: Value,
    env: &mut crate::context::Context<'_>,
    error_detail: &'static str,
) -> Result<(), RuntimeError> {
    if crate::property::set_index_property(receiver, index, value, env)? {
        Ok(())
    } else {
        Err(RuntimeError::type_error(error_detail))
    }
}

pub(super) fn delete_array_like_index_property_with_error(
    receiver: Value,
    index: usize,
    env: &mut crate::context::Context<'_>,
    error_detail: &'static str,
) -> Result<(), RuntimeError> {
    if crate::property::delete_index_property(receiver, index, env)? {
        Ok(())
    } else {
        Err(RuntimeError::type_error(error_detail))
    }
}

pub(crate) fn native_array_prototype_push(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    if matches!(this_value.view(), crate::ValueView::String(_)) {
        return Err(RuntimeError::type_error(PUSH_LENGTH_ERR));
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
        .ok_or_else(|| RuntimeError::type_error(PUSH_LENGTH_ERR))?;
    for (offset, value) in argument_values.iter().cloned().enumerate() {
        set_array_like_index_property_with_error(
            receiver.clone(),
            length + offset,
            value,
            env,
            PUSH_SET_ERR,
        )?;
    }
    set_array_like_length_with_error(receiver, new_length, env, PUSH_LENGTH_ERR)?;
    Ok(Value::number(new_length as f64))
}

pub(crate) fn native_array_prototype_pop(
    this_value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    if matches!(this_value.view(), crate::ValueView::String(_)) {
        return Err(RuntimeError::type_error(POP_LENGTH_ERR));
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
        set_array_like_length_with_error(receiver, 0, env, POP_LENGTH_ERR)?;
        return Ok(Value::undefined());
    }

    let new_length = length - 1;
    let element = crate::property::property_index_value(receiver.clone(), new_length, env)?;
    delete_array_like_index_property_with_error(receiver.clone(), new_length, env, POP_DELETE_ERR)?;
    set_array_like_length_with_error(receiver, new_length, env, POP_LENGTH_ERR)?;
    Ok(element)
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
                set_array_like_index_property(receiver.clone(), lower, upper_value, env)?;
                set_array_like_index_property(receiver.clone(), upper, lower_value, env)?;
            }
            (Some(lower_value), None) => {
                delete_array_like_index_property(receiver.clone(), lower, env)?;
                set_array_like_index_property(receiver.clone(), upper, lower_value, env)?;
            }
            (None, Some(upper_value)) => {
                set_array_like_index_property(receiver.clone(), lower, upper_value, env)?;
                delete_array_like_index_property(receiver.clone(), upper, env)?;
            }
            (None, None) => {}
        }
    }
    Ok(receiver)
}
