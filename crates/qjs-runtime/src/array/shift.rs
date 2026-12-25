use crate::{
    RuntimeError, Value,
    property::{get_present_index_property, property_index_value},
};

use super::{
    array_like::array_like_length,
    mutation::{
        delete_array_like_index_property_with_error, set_array_like_index_property_with_error,
        set_array_like_length_with_error,
    },
};

const SHIFT_SET_ERR: &str = "Array.prototype.shift cannot set property";
const SHIFT_DELETE_ERR: &str = "Array.prototype.shift cannot delete property";
const SHIFT_LENGTH_ERR: &str = "Array.prototype.shift cannot set length";

pub(crate) fn native_array_prototype_shift(
    this_value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    if matches!(this_value.view(), crate::ValueView::String(_)) {
        return Err(RuntimeError::type_error(SHIFT_LENGTH_ERR));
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
        set_array_like_length_with_error(receiver, 0, env, SHIFT_LENGTH_ERR)?;
        return Ok(Value::undefined());
    }

    let first = property_index_value(receiver.clone(), 0, env)?;
    for index in 1..length {
        let to = index - 1;
        if let Some(value) = get_present_index_property(&receiver, index, env)? {
            set_array_like_index_property_with_error(
                receiver.clone(),
                to,
                value,
                env,
                SHIFT_SET_ERR,
            )?;
        } else {
            delete_array_like_index_property_with_error(
                receiver.clone(),
                to,
                env,
                SHIFT_DELETE_ERR,
            )?;
        }
    }
    delete_array_like_index_property_with_error(
        receiver.clone(),
        length - 1,
        env,
        SHIFT_DELETE_ERR,
    )?;
    set_array_like_length_with_error(receiver, length - 1, env, SHIFT_LENGTH_ERR)?;
    Ok(first)
}
