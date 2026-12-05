use crate::{RuntimeError, Value, has_property, property_value};

use super::array_like::array_like_length;
use super::indexing::{array_at_index, array_search_end_index, array_search_start_index};

pub(crate) fn native_array_prototype_at(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let source = array_like_length(this_value, "Array.prototype.at", env)?;
    let Some(index) = array_at_index(
        source.length,
        argument_values
            .first()
            .cloned()
            .unwrap_or(Value::undefined()),
        env,
    )?
    else {
        return Ok(Value::undefined());
    };
    property_value(source.receiver, &index.to_string(), env)
}

pub(crate) fn native_array_prototype_includes(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let source = array_like_length(this_value, "Array.prototype.includes", env)?;
    if source.length == 0 {
        return Ok(Value::boolean(false));
    }

    let search_element = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    let start = array_search_start_index(
        source.length,
        argument_values
            .get(1)
            .cloned()
            .unwrap_or(Value::undefined()),
        env,
    )?;
    if let crate::ValueView::Array(array) = (source.receiver).view()
        && let Some(found) = array.with_dense_readable_elements(|elements| {
            elements
                .get(start..source.length)
                .map(|slice| slice.iter().any(|el| same_value_zero(el, &search_element)))
        })
        && let Some(found) = found
    {
        return Ok(Value::boolean(found));
    }
    for index in start..source.length {
        let element = property_value(source.receiver.clone(), &index.to_string(), env)?;
        if same_value_zero(&element, &search_element) {
            return Ok(Value::boolean(true));
        }
    }
    Ok(Value::boolean(false))
}

pub(crate) fn native_array_prototype_index_of(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    if let Some(result) = fast_dense_array_index_of(&this_value, argument_values, env) {
        return Ok(result);
    }
    let source = array_like_length(this_value, "Array.prototype.indexOf", env)?;
    if source.length == 0 {
        return Ok(Value::number(-1.0));
    }

    let search_element = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    let start = array_search_start_index(
        source.length,
        argument_values
            .get(1)
            .cloned()
            .unwrap_or(Value::undefined()),
        env,
    )?;
    if let crate::ValueView::Array(array) = (source.receiver).view()
        && let Some(Some(pos)) = array.with_dense_readable_elements(|elements| {
            elements.get(start..source.length).map(|slice| {
                slice
                    .iter()
                    .position(|el| el == &search_element)
                    .map_or(-1.0, |off| (start + off) as f64)
            })
        })
    {
        return Ok(Value::number(pos));
    }
    for index in start..source.length {
        let key = index.to_string();
        if !has_property(source.receiver.clone(), env, &key)? {
            continue;
        }
        if property_value(source.receiver.clone(), &key, env)? == search_element {
            return Ok(Value::number(index as f64));
        }
    }
    Ok(Value::number(-1.0))
}

pub(crate) fn fast_dense_array_index_of(
    this_value: &Value,
    argument_values: &[Value],
    env: &crate::context::Context<'_>,
) -> Option<Value> {
    let crate::ValueView::Array(array) = this_value.view() else {
        return None;
    };
    let length = array.len();
    let from_index = match argument_values.get(1).as_ref().map(|v| v.view()) {
        None | Some(crate::ValueView::Undefined) => 0.0,
        Some(crate::ValueView::Number(number)) => number,
        _ => return None,
    };
    let start = if from_index.is_nan() {
        0
    } else if from_index >= length as f64 {
        length
    } else if from_index >= 0.0 {
        from_index.trunc() as usize
    } else {
        (length as f64 + from_index.trunc()).max(0.0) as usize
    };
    let search_element = argument_values
        .first()
        .unwrap_or(const { &Value::undefined() });
    array.with_dense_argument_elements(env, |elements| {
        elements[start..]
            .iter()
            .position(|element| element == search_element)
            .map_or(Value::number(-1.0), |offset| {
                Value::number((start + offset) as f64)
            })
    })
}

pub(crate) fn native_array_prototype_last_index_of(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let source = array_like_length(this_value, "Array.prototype.lastIndexOf", env)?;
    if source.length == 0 {
        return Ok(Value::number(-1.0));
    }

    let search_element = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    let Some(start) = array_search_end_index(source.length, argument_values.get(1).cloned(), env)?
    else {
        return Ok(Value::number(-1.0));
    };
    for index in (0..=start).rev() {
        let key = index.to_string();
        if !has_property(source.receiver.clone(), env, &key)? {
            continue;
        }
        if property_value(source.receiver.clone(), &key, env)? == search_element {
            return Ok(Value::number(index as f64));
        }
    }
    Ok(Value::number(-1.0))
}

fn same_value_zero(left: &Value, right: &Value) -> bool {
    match (left.view(), right.view()) {
        (crate::ValueView::Number(left), crate::ValueView::Number(right)) => {
            left == right || (left.is_nan() && right.is_nan())
        }
        _ => left == right,
    }
}
