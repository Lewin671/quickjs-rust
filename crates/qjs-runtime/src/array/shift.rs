use crate::{
    RuntimeError, Value,
    property::{get_present_index_property, property_index_value},
};

use super::{
    array_like::array_like_length,
    mutation::{
        delete_array_like_index_property_with_error, set_array_like_index_property_with_error,
        set_array_like_property_with_error,
    },
};

pub(crate) fn native_array_prototype_shift(
    this_value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    if matches!(this_value.view(), crate::ValueView::String(_)) {
        return Err(shift_length_error());
    }

    if let crate::ValueView::Array(array) = (this_value).view()
        && let Some(first) = array.with_plain_dense_mutation(env, 0, |elements| {
            if elements.is_empty() {
                Value::undefined()
            } else {
                elements.remove(0)
            }
        })
    {
        return Ok(first);
    }

    let source = array_like_length(this_value, "Array.prototype.shift", env)?;
    let receiver = source.receiver;
    let length = source.length;
    if length == 0 {
        shift_set_length(receiver, 0, env)?;
        return Ok(Value::undefined());
    }

    let first = property_index_value(receiver.clone(), 0, env)?;
    for index in 1..length {
        let to = index - 1;
        if let Some(value) = get_present_index_property(&receiver, index, env)? {
            shift_set_property(receiver.clone(), to, value, env)?;
        } else {
            shift_delete_property(receiver.clone(), to, env)?;
        }
    }
    shift_delete_property(receiver.clone(), length - 1, env)?;
    shift_set_length(receiver, length - 1, env)?;
    Ok(first)
}

fn shift_set_property(
    receiver: Value,
    index: usize,
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<(), RuntimeError> {
    set_array_like_index_property_with_error(receiver, index, value, env, shift_property_error)
}

fn shift_delete_property(
    receiver: Value,
    index: usize,
    env: &mut crate::context::Context<'_>,
) -> Result<(), RuntimeError> {
    delete_array_like_index_property_with_error(receiver, index, env, shift_delete_error)
}

fn shift_set_length(
    receiver: Value,
    length: usize,
    env: &mut crate::context::Context<'_>,
) -> Result<(), RuntimeError> {
    set_array_like_property_with_error(
        receiver,
        "length".to_owned(),
        Value::number(length as f64),
        env,
        shift_length_error,
    )
}

fn shift_property_error() -> RuntimeError {
    RuntimeError {
        thrown: None,
        message: "TypeError: Array.prototype.shift cannot set property".to_owned(),
    }
}

fn shift_delete_error() -> RuntimeError {
    RuntimeError {
        thrown: None,
        message: "TypeError: Array.prototype.shift cannot delete property".to_owned(),
    }
}

fn shift_length_error() -> RuntimeError {
    RuntimeError {
        thrown: None,
        message: "TypeError: Array.prototype.shift cannot set length".to_owned(),
    }
}
