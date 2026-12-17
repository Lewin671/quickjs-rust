//! `%TypedArray.prototype%` iteration and read-family methods (ES2023 23.2.3).
//!
//! Each method brand-checks its receiver and validates the backing buffer is
//! attached, then reads elements straight from the buffer (the source of truth)
//! so values stay correct even if index properties drift.

use crate::{
    ObjectRef, RuntimeError, Value, array_buffer, call_function, is_truthy, property_value,
    to_js_string_with_env, to_number_with_env,
};

use super::element::{get_view_element, read_view_elements, set_view_elements};
use super::{
    bytes_per_element, typed_array_buffer, typed_array_buffer_detached, typed_array_byte_offset,
    typed_array_is_length_tracking, typed_array_is_out_of_bounds, typed_array_kind,
    typed_array_length, typed_array_receiver, typed_array_species_create,
    typed_array_species_create_read, typed_array_species_create_with_args, validate_typed_array,
};

// --- shared iteration scaffolding -------------------------------------------

struct Iteration {
    receiver: Value,
    object: ObjectRef,
    callback: Value,
    callback_this: Value,
    length: usize,
}

fn prepare_iteration(
    method: &str,
    this_value: Value,
    argument_values: &[Value],
) -> Result<Iteration, RuntimeError> {
    let (object, length) = validate_typed_array(&this_value)?;
    let callback = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    if !matches!(callback.view(), crate::ValueView::Function(_)) {
        return Err(RuntimeError {
            thrown: None,
            message: format!("TypeError: %TypedArray%.prototype.{method} callback is not callable"),
        });
    }
    Ok(Iteration {
        receiver: this_value,
        object,
        callback,
        callback_this: argument_values
            .get(1)
            .cloned()
            .unwrap_or(Value::undefined()),
        length,
    })
}

fn call_callback(
    iteration: &Iteration,
    value: Value,
    index: usize,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    crate::function::call_function_slice(
        &iteration.callback,
        iteration.callback_this.clone(),
        &[
            value,
            Value::number(index as f64),
            iteration.receiver.clone(),
        ],
        env,
    )
}

/// A relative index argument (`at`, `slice`, `subarray`, …) resolved against
/// `length`: negative values count from the end, clamped to `[0, length]`.
fn relative_index(
    value: Value,
    length: usize,
    default: i64,
    env: &mut crate::context::Context<'_>,
) -> Result<usize, RuntimeError> {
    let relative = match value.into_owned() {
        crate::ValueOwned::Undefined => default as f64,
        other => {
            let other = other.into_value();
            let number = to_number_with_env(other, env)?;
            if number.is_nan() { 0.0 } else { number.trunc() }
        }
    };
    let resolved = if relative < 0.0 {
        (length as f64 + relative).max(0.0)
    } else {
        relative.min(length as f64)
    };
    Ok(resolved as usize)
}

// --- at / indexOf / lastIndexOf / includes ----------------------------------

pub(crate) fn native_typed_array_prototype_at(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let (object, length) = validate_typed_array(&this_value)?;
    let argument = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    let number = to_number_with_env(argument, env)?;
    let relative = if number.is_nan() { 0.0 } else { number.trunc() };
    let index = if relative < 0.0 {
        length as f64 + relative
    } else {
        relative
    };
    if index < 0.0 || index >= length as f64 {
        return Ok(Value::undefined());
    }
    Ok(get_view_element(&object, index as usize))
}

pub(crate) fn native_typed_array_prototype_index_of(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let (object, original_length) = validate_typed_array(&this_value)?;
    if original_length == 0 {
        return Ok(Value::number(-1.0));
    }
    let search = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    let start = search_start_index(
        argument_values
            .get(1)
            .cloned()
            .unwrap_or(Value::undefined()),
        original_length,
        env,
    )?;
    if typed_array_buffer_detached(&object) || typed_array_is_out_of_bounds(&object) {
        return Ok(Value::number(-1.0));
    }
    let length = typed_array_length(&object).min(original_length);
    if start >= length {
        return Ok(Value::number(-1.0));
    }
    for index in start..length {
        if strict_same(&get_view_element(&object, index), &search) {
            return Ok(Value::number(index as f64));
        }
    }
    Ok(Value::number(-1.0))
}

pub(crate) fn native_typed_array_prototype_last_index_of(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let (object, original_length) = validate_typed_array(&this_value)?;
    if original_length == 0 {
        return Ok(Value::number(-1.0));
    }
    let search = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    let from_index = argument_values
        .get(1)
        .cloned()
        .map(|value| to_number_with_env(value, env))
        .transpose()?
        .map(|number| if number.is_nan() { 0.0 } else { number.trunc() });
    let length = typed_array_length(&object);
    if length == 0 {
        return Ok(Value::number(-1.0));
    }
    let start = match from_index {
        None => original_length - 1,
        Some(from) if from >= 0.0 => (from as usize).min(original_length - 1),
        Some(from) => {
            let candidate = original_length as f64 + from;
            if candidate < 0.0 {
                return Ok(Value::number(-1.0));
            }
            candidate as usize
        }
    };
    let start = start.min(length - 1);
    for index in (0..=start).rev() {
        if strict_same(&get_view_element(&object, index), &search) {
            return Ok(Value::number(index as f64));
        }
    }
    Ok(Value::number(-1.0))
}

pub(crate) fn native_typed_array_prototype_includes(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let (object, original_length) = validate_typed_array(&this_value)?;
    if original_length == 0 {
        return Ok(Value::boolean(false));
    }
    let search = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    let start = search_start_index(
        argument_values
            .get(1)
            .cloned()
            .unwrap_or(Value::undefined()),
        original_length,
        env,
    )?;
    for index in start..original_length {
        if same_value_zero(&get_view_element(&object, index), &search) {
            return Ok(Value::boolean(true));
        }
    }
    Ok(Value::boolean(false))
}

fn search_start_index(
    value: Value,
    length: usize,
    env: &mut crate::context::Context<'_>,
) -> Result<usize, RuntimeError> {
    let number = to_number_with_env(value, env)?;
    let from = if number.is_nan() { 0.0 } else { number.trunc() };
    Ok(if from >= 0.0 {
        (from as usize).min(length)
    } else {
        (length as f64 + from).max(0.0) as usize
    })
}

fn strict_same(left: &Value, right: &Value) -> bool {
    left == right
}

fn same_value_zero(left: &Value, right: &Value) -> bool {
    match (left.view(), right.view()) {
        (crate::ValueView::Number(left), crate::ValueView::Number(right)) => {
            left == right || (left.is_nan() && right.is_nan())
        }
        _ => left == right,
    }
}

// --- join / toString / toLocaleString ---------------------------------------

pub(crate) fn native_typed_array_prototype_join(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let (object, length) = validate_typed_array(&this_value)?;
    let separator = match argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined())
        .into_owned()
    {
        crate::ValueOwned::Undefined => crate::JsString::from(","),
        value => {
            let value = value.into_value();
            to_js_string_with_env(value, env)?
        }
    };
    let mut builder = crate::value::JsStringBuilder::with_capacity(
        length.saturating_mul(2 + separator.len_units()),
    );
    for index in 0..length {
        if index != 0 {
            builder.push_js_string(&separator);
        }
        let element = get_view_element(&object, index);
        if !matches!(
            element.view(),
            crate::ValueView::Undefined | crate::ValueView::Null
        ) {
            let part = to_js_string_with_env(element, env)?;
            builder.push_js_string(&part);
        }
    }
    Ok(Value::string(builder.finish()))
}

pub(crate) fn native_typed_array_prototype_to_string(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    // %TypedArray.prototype.toString% is %Array.prototype.toString%, which calls
    // the receiver's own `join` and falls back to Object.prototype.toString.
    native_typed_array_prototype_join(this_value, argument_values, env)
}

pub(crate) fn native_typed_array_prototype_to_locale_string(
    this_value: Value,
    _argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let (object, length) = validate_typed_array(&this_value)?;
    let mut builder = crate::value::JsStringBuilder::with_capacity(length.saturating_mul(3));
    for index in 0..length {
        if index != 0 {
            builder.push_ascii_byte(b',');
        }
        let element = get_view_element(&object, index);
        let part = call_to_locale_string(element, env)?;
        builder.push_js_string(&part);
    }
    Ok(Value::string(builder.finish()))
}

fn call_to_locale_string(
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<crate::JsString, RuntimeError> {
    // Per spec, Invoke the element's own `toLocaleString` (resolved through its
    // prototype, so a user-overridden Number.prototype.toLocaleString is
    // honored) and ToString the result. Elements that became out-of-bounds
    // during iteration read as `undefined` and contribute the empty string.
    if matches!(
        value.view(),
        crate::ValueView::Undefined | crate::ValueView::Null
    ) {
        return Ok(crate::JsString::default());
    }
    let method = property_value(value.clone(), "toLocaleString", env)?;
    let localized = call_function(method, value, Vec::new(), env, false)?;
    to_js_string_with_env(localized, env)
}

// --- keys / values / entries / Symbol.iterator ------------------------------

pub(crate) fn native_typed_array_prototype_keys(
    this_value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let (object, _) = validate_typed_array(&this_value)?;
    Ok(crate::array::array_key_iterator(Value::object(object), env))
}

pub(crate) fn native_typed_array_prototype_values(
    this_value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let (object, _) = validate_typed_array(&this_value)?;
    Ok(crate::array::array_value_iterator(
        Value::object(object),
        env,
    ))
}

pub(crate) fn native_typed_array_prototype_entries(
    this_value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let (object, _) = validate_typed_array(&this_value)?;
    Ok(crate::array::array_key_value_iterator(
        Value::object(object),
        env,
    ))
}

// --- forEach / some / every / find* -----------------------------------------

pub(crate) fn native_typed_array_prototype_for_each(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let iteration = prepare_iteration("forEach", this_value, argument_values)?;
    for index in 0..iteration.length {
        let value = get_view_element(&iteration.object, index);
        call_callback(&iteration, value, index, env)?;
    }
    Ok(Value::undefined())
}

pub(crate) fn native_typed_array_prototype_some(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let iteration = prepare_iteration("some", this_value, argument_values)?;
    for index in 0..iteration.length {
        let value = get_view_element(&iteration.object, index);
        if is_truthy(&call_callback(&iteration, value, index, env)?) {
            return Ok(Value::boolean(true));
        }
    }
    Ok(Value::boolean(false))
}

pub(crate) fn native_typed_array_prototype_every(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let iteration = prepare_iteration("every", this_value, argument_values)?;
    for index in 0..iteration.length {
        let value = get_view_element(&iteration.object, index);
        if !is_truthy(&call_callback(&iteration, value, index, env)?) {
            return Ok(Value::boolean(false));
        }
    }
    Ok(Value::boolean(true))
}

pub(crate) fn native_typed_array_prototype_find(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let iteration = prepare_iteration("find", this_value, argument_values)?;
    for index in 0..iteration.length {
        let value = get_view_element(&iteration.object, index);
        if is_truthy(&call_callback(&iteration, value.clone(), index, env)?) {
            return Ok(value);
        }
    }
    Ok(Value::undefined())
}

pub(crate) fn native_typed_array_prototype_find_index(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let iteration = prepare_iteration("findIndex", this_value, argument_values)?;
    for index in 0..iteration.length {
        let value = get_view_element(&iteration.object, index);
        if is_truthy(&call_callback(&iteration, value, index, env)?) {
            return Ok(Value::number(index as f64));
        }
    }
    Ok(Value::number(-1.0))
}

pub(crate) fn native_typed_array_prototype_find_last(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let iteration = prepare_iteration("findLast", this_value, argument_values)?;
    for index in (0..iteration.length).rev() {
        let value = get_view_element(&iteration.object, index);
        if is_truthy(&call_callback(&iteration, value.clone(), index, env)?) {
            return Ok(value);
        }
    }
    Ok(Value::undefined())
}

pub(crate) fn native_typed_array_prototype_find_last_index(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let iteration = prepare_iteration("findLastIndex", this_value, argument_values)?;
    for index in (0..iteration.length).rev() {
        let value = get_view_element(&iteration.object, index);
        if is_truthy(&call_callback(&iteration, value, index, env)?) {
            return Ok(Value::number(index as f64));
        }
    }
    Ok(Value::number(-1.0))
}

// --- map / filter / reduce / reduceRight ------------------------------------

pub(crate) fn native_typed_array_prototype_map(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let iteration = prepare_iteration("map", this_value, argument_values)?;
    let len = iteration.length;
    // TypedArraySpeciesCreate(O, « len ») runs before the callback loop, so a
    // throwing/observed @@species is reflected even when len is zero.
    let (result, _result_object) = typed_array_species_create(&iteration.object, len, env)?;
    for index in 0..len {
        // Read live each step (values are not cached): a callback that mutates
        // the source must be observed on the following iterations.
        let value = get_view_element(&iteration.object, index);
        let mapped = call_callback(&iteration, value, index, env)?;
        // Set on the result routes through the typed array's element
        // coercion, matching the spec's Set(A, Pk, mappedValue, true).
        if !crate::property::set_index_property(result.clone(), index, mapped, env)? {
            return Err(RuntimeError {
                thrown: None,
                message: "TypeError: cannot assign typed array element".to_owned(),
            });
        }
    }
    Ok(result)
}

pub(crate) fn native_typed_array_prototype_filter(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let iteration = prepare_iteration("filter", this_value, argument_values)?;
    let mut kept = Vec::new();
    for index in 0..iteration.length {
        // Live read so callbacks observe in-flight mutations, not a snapshot.
        let value = get_view_element(&iteration.object, index);
        if is_truthy(&call_callback(&iteration, value.clone(), index, env)?) {
            kept.push(value);
        }
    }
    // TypedArraySpeciesCreate runs after every callback has fired, with the
    // captured count as its only argument.
    let (result, _result_object) = typed_array_species_create(&iteration.object, kept.len(), env)?;
    for (index, value) in kept.into_iter().enumerate() {
        if !crate::property::set_index_property(result.clone(), index, value, env)? {
            return Err(RuntimeError {
                thrown: None,
                message: "TypeError: cannot assign typed array element".to_owned(),
            });
        }
    }
    Ok(result)
}

pub(crate) fn native_typed_array_prototype_reduce(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let (object, length) = validate_typed_array(&this_value)?;
    let callback = require_callback("reduce", argument_values)?;
    let (mut accumulator, mut index) = if argument_values.len() >= 2 {
        (argument_values[1].clone(), 0)
    } else {
        if length == 0 {
            return Err(reduce_empty_error());
        }
        (get_view_element(&object, 0), 1)
    };
    while index < length {
        let value = get_view_element(&object, index);
        accumulator = crate::function::call_function_slice(
            &callback,
            Value::undefined(),
            &[
                accumulator,
                value,
                Value::number(index as f64),
                this_value.clone(),
            ],
            env,
        )?;
        index += 1;
    }
    Ok(accumulator)
}

pub(crate) fn native_typed_array_prototype_reduce_right(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let (object, length) = validate_typed_array(&this_value)?;
    let callback = require_callback("reduceRight", argument_values)?;
    let (mut accumulator, mut next) = if argument_values.len() >= 2 {
        (argument_values[1].clone(), length)
    } else {
        if length == 0 {
            return Err(reduce_empty_error());
        }
        (get_view_element(&object, length - 1), length - 1)
    };
    while next > 0 {
        next -= 1;
        let value = get_view_element(&object, next);
        accumulator = crate::function::call_function_slice(
            &callback,
            Value::undefined(),
            &[
                accumulator,
                value,
                Value::number(next as f64),
                this_value.clone(),
            ],
            env,
        )?;
    }
    Ok(accumulator)
}

fn require_callback(method: &str, argument_values: &[Value]) -> Result<Value, RuntimeError> {
    let callback = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    if matches!(callback.view(), crate::ValueView::Function(_)) {
        Ok(callback)
    } else {
        Err(RuntimeError {
            thrown: None,
            message: format!("TypeError: %TypedArray%.prototype.{method} callback is not callable"),
        })
    }
}

fn reduce_empty_error() -> RuntimeError {
    RuntimeError {
        thrown: None,
        message: "TypeError: Reduce of empty array with no initial value".to_owned(),
    }
}

// --- slice / subarray --------------------------------------------------------

pub(crate) fn native_typed_array_prototype_slice(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let (object, length) = validate_typed_array(&this_value)?;
    let start = relative_index(
        argument_values
            .first()
            .cloned()
            .unwrap_or(Value::undefined()),
        length,
        0,
        env,
    )?;
    let end = relative_index(
        argument_values
            .get(1)
            .cloned()
            .unwrap_or(Value::undefined()),
        length,
        length as i64,
        env,
    )?;
    let count = end.saturating_sub(start);
    let (result, result_object) = typed_array_species_create_read(&object, count, env)?;
    let overlaps_same_type = slice_uses_overlapping_same_type_buffer(&object, &result_object);
    if !overlaps_same_type
        && typed_array_buffer(&result_object)
            .is_some_and(|buffer| array_buffer::is_immutable(&buffer))
    {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: ArrayBuffer is immutable".to_owned(),
        });
    }
    if count > 0 {
        if super::typed_array_buffer_detached(&object) || typed_array_is_out_of_bounds(&object) {
            return Err(array_buffer::detached_error());
        }
        if overlaps_same_type {
            for index in 0..count {
                let value = get_view_element(&object, start + index);
                set_view_elements(&result_object, index, [value]);
            }
        } else {
            for (index, value) in read_view_elements(&object, start, count)
                .into_iter()
                .enumerate()
            {
                if !crate::property::set_index_property(result.clone(), index, value, env)? {
                    return Err(RuntimeError {
                        thrown: None,
                        message: format!(
                            "TypeError: cannot set read-only or non-extensible property `{index}`"
                        ),
                    });
                }
            }
        }
        Ok(result)
    } else {
        Ok(result)
    }
}

fn slice_uses_overlapping_same_type_buffer(source: &ObjectRef, target: &ObjectRef) -> bool {
    if typed_array_kind(source) != typed_array_kind(target) {
        return false;
    }
    match (typed_array_buffer(source), typed_array_buffer(target)) {
        (Some(source_buffer), Some(target_buffer)) => source_buffer.ptr_eq(&target_buffer),
        _ => false,
    }
}

pub(crate) fn native_typed_array_prototype_subarray(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    // subarray only brand-checks O up front; a detached or out-of-bounds view
    // yields srcLength 0 but still coerces start/end (observable valueOf) and
    // then lets TypedArraySpeciesCreate throw when it builds over the buffer.
    let object = typed_array_receiver(&this_value)?;
    let length = if typed_array_buffer_detached(&object) || typed_array_is_out_of_bounds(&object) {
        0
    } else {
        typed_array_length(&object)
    };
    let native = typed_array_kind(&object);
    let start = relative_index(
        argument_values
            .first()
            .cloned()
            .unwrap_or(Value::undefined()),
        length,
        0,
        env,
    )?;
    let end_argument = argument_values
        .get(1)
        .cloned()
        .unwrap_or(Value::undefined());
    let end_is_undefined = matches!(end_argument.view(), crate::ValueView::Undefined);
    let end = relative_index(end_argument, length, length as i64, env)?;
    // newLength = max(end - start, 0). subarray itself never range-checks the
    // result against the buffer (start/end are already clamped to the source
    // length); TypedArraySpeciesCreate validates when it builds over the buffer,
    // so a buffer detached by a coercion side effect is the species' concern.
    let count = end.saturating_sub(start);
    let byte_offset = typed_array_byte_offset(&object) + start * bytes_per_element(native);
    let buffer = typed_array_buffer(&object).ok_or_else(|| RuntimeError {
        thrown: None,
        message: "TypeError: TypedArray has no backing buffer".to_owned(),
    })?;
    // TypedArraySpeciesCreate allocates through @@species over O's buffer.
    // Auto-length receivers with an undefined end omit the length argument so
    // the result also tracks the resizable backing buffer.
    let mut args = vec![Value::object(buffer), Value::number(byte_offset as f64)];
    if !(typed_array_is_length_tracking(&object) && end_is_undefined) {
        args.push(Value::number(count as f64));
    }
    let (result, _result_object) = typed_array_species_create_with_args(&object, args, env)?;
    Ok(result)
}
