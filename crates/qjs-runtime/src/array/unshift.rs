use crate::{RuntimeError, Value, property::get_present_index_property};

use super::{
    array_like::array_like_length,
    mutation::{
        delete_array_like_index_property_with_error, set_array_like_index_property_with_error,
        set_array_like_length_with_error,
    },
};

const MAX_SAFE_INTEGER_LENGTH: usize = 9_007_199_254_740_991;
const UNSHIFT_SET_ERR: &str = "Array.prototype.unshift cannot set property";
const UNSHIFT_DELETE_ERR: &str = "Array.prototype.unshift cannot delete property";
const UNSHIFT_LENGTH_ERR: &str = "Array.prototype.unshift cannot set length";

pub(crate) fn native_array_prototype_unshift(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    if matches!(this_value.view(), crate::ValueView::String(_)) {
        return Err(RuntimeError::type_error(UNSHIFT_LENGTH_ERR));
    }

    if let crate::ValueView::Array(array) = (this_value).view()
        && let Some(length) =
            array.with_plain_dense_mutation(env, argument_values.len(), |elements| {
                elements.splice(0..0, argument_values.iter().cloned());
                elements.len()
            })
    {
        return Ok(Value::number(length as f64));
    }

    let source = array_like_length(this_value, "Array.prototype.unshift", env)?;
    let receiver = source.receiver;
    let length = source.length;
    let argument_count = argument_values.len();
    let new_length = length
        .checked_add(argument_count)
        .filter(|length| *length <= MAX_SAFE_INTEGER_LENGTH)
        .ok_or_else(|| RuntimeError::type_error(UNSHIFT_LENGTH_ERR))?;

    if argument_count > 0 {
        for index in (0..length).rev() {
            let to = index + argument_count;
            if let Some(value) = get_present_index_property(&receiver, index, env)? {
                set_array_like_index_property_with_error(
                    receiver.clone(),
                    to,
                    value,
                    env,
                    UNSHIFT_SET_ERR,
                )?;
            } else {
                delete_array_like_index_property_with_error(
                    receiver.clone(),
                    to,
                    env,
                    UNSHIFT_DELETE_ERR,
                )?;
            }
        }

        for (index, value) in argument_values.iter().cloned().enumerate() {
            set_array_like_index_property_with_error(
                receiver.clone(),
                index,
                value,
                env,
                UNSHIFT_SET_ERR,
            )?;
        }
    }

    set_array_like_length_with_error(receiver, new_length, env, UNSHIFT_LENGTH_ERR)?;
    Ok(Value::number(new_length as f64))
}
