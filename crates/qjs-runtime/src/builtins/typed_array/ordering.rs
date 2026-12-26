//! `%TypedArray.prototype%` write and ordering methods (ES2023 23.2.3):
//! `set`, `fill`, `copyWithin`, `reverse`, `sort`, `toReversed`, `toSorted`,
//! `with`.
//!
//! Writes route per-type conversion through [`element::set_view_elements`],
//! which persists the backing buffer in one pass and refreshes the materialized
//! index properties so ordinary `array[i]` reads stay consistent (indexed
//! *writes* through `array[i] = v` are still not hooked — see the campaign
//! notes).

use std::cmp::Ordering;

use crate::conversion::arg;
use crate::{
    NativeFunction, ObjectRef, RuntimeError, Value, array, array_buffer, to_number_with_env,
};

use super::element::{
    fill_view_elements, get_view_element, read_uint8_view_bytes, read_view_elements,
    set_view_element, set_view_elements, write_uint8_view_bytes,
};
use super::{
    MAX_TYPED_ARRAY_LENGTH, coerce_element, construct, is_big_int_kind, is_typed_array_object,
    relative_index, relative_index_from_integer, relative_integer, set_from_encoding_result,
    string_argument, typed_array_is_out_of_bounds, typed_array_kind, typed_array_length,
    validate_typed_array, validate_typed_array_write,
};

// --- set --------------------------------------------------------------------

pub(crate) fn native_typed_array_prototype_set(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let (object, _) = validate_typed_array_write(&this_value)?;
    let native = typed_array_kind(&object);
    let source = arg(argument_values, 0);
    let offset = set_offset(argument_values.get(1).cloned(), env)?;
    let (object, length) = validate_typed_array(&this_value)?;

    match source.view() {
        crate::ValueView::Object(source_object) if is_typed_array_object(source_object) => {
            set_from_typed_array(&object, native, length, source_object, offset, env)
        }
        _ => set_from_array_like(&object, native, length, source, offset, env),
    }?;
    Ok(Value::undefined())
}

fn set_offset(
    value: Option<Value>,
    env: &mut crate::context::Context<'_>,
) -> Result<usize, RuntimeError> {
    let number = to_number_with_env(value.unwrap_or(Value::undefined()), env)?;
    let integer = if number.is_nan() { 0.0 } else { number.trunc() };
    if integer < 0.0 {
        return Err(RuntimeError::range_error("offset is out of bounds"));
    }
    Ok(integer as usize)
}

fn set_from_typed_array(
    object: &ObjectRef,
    native: NativeFunction,
    length: usize,
    source: &ObjectRef,
    offset: usize,
    env: &mut crate::context::Context<'_>,
) -> Result<(), RuntimeError> {
    if super::typed_array_buffer_detached(source) {
        return Err(array_buffer::detached_error());
    }
    if typed_array_is_out_of_bounds(source) {
        return Err(RuntimeError::type_error("TypedArray is out of bounds"));
    }
    let source_native = typed_array_kind(source);
    if is_big_int_kind(native) != is_big_int_kind(source_native) {
        return Err(RuntimeError::type_error(
            "cannot mix BigInt and Number typed arrays",
        ));
    }
    let source_length = typed_array_length(source);
    if offset
        .checked_add(source_length)
        .is_none_or(|end| end > length)
    {
        return Err(RuntimeError::range_error("source is too large"));
    }
    // Snapshot the source first so overlapping buffers behave per spec.
    let values = read_view_elements(source, 0, source_length);
    let mut coerced = Vec::with_capacity(values.len());
    for value in values {
        coerced.push(coerce_element(native, value, env)?);
    }
    set_view_elements(object, offset, &coerced);
    Ok(())
}

fn set_from_array_like(
    object: &ObjectRef,
    native: NativeFunction,
    length: usize,
    source: Value,
    offset: usize,
    env: &mut crate::context::Context<'_>,
) -> Result<(), RuntimeError> {
    if let Some(values) = dense_primitive_array_values(&source, native, env) {
        if offset
            .checked_add(values.len())
            .is_none_or(|end| end > length)
        {
            return Err(RuntimeError::range_error("source is too large"));
        }
        let mut coerced = Vec::with_capacity(values.len());
        for value in values {
            coerced.push(coerce_element(native, value, env)?);
        }
        set_view_elements(object, offset, &coerced);
        return Ok(());
    }

    let source = array::array_like_length(source, "TypedArray.prototype.set", env)?;
    if offset
        .checked_add(source.length)
        .is_none_or(|end| end > length)
    {
        return Err(RuntimeError::range_error("source is too large"));
    }
    for index in 0..source.length {
        let value = crate::property::property_index_value(source.receiver.clone(), index, env)?;
        let coerced = coerce_element(native, value, env)?;
        set_view_element(object, offset + index, &coerced);
    }
    Ok(())
}

fn dense_primitive_array_values(
    source: &Value,
    native: NativeFunction,
    env: &crate::context::Context<'_>,
) -> Option<Vec<Value>> {
    let crate::ValueView::Array(array) = source.view() else {
        return None;
    };
    let values = array.dense_argument_values(env)?;
    if values.is_empty() {
        return Some(values);
    }
    let compatible = if is_big_int_kind(native) {
        values
            .iter()
            .all(|value| matches!(value.view(), crate::ValueView::BigInt(_)))
    } else {
        values
            .iter()
            .all(|value| matches!(value.view(), crate::ValueView::Number(_)))
    };
    compatible.then_some(values)
}

// --- fill -------------------------------------------------------------------

pub(crate) fn native_typed_array_prototype_fill(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let (object, length) = validate_typed_array_write(&this_value)?;
    let native = typed_array_kind(&object);
    let value = coerce_element(native, arg(argument_values, 0), env)?;
    let start = relative_index(arg(argument_values, 1), length, 0, env)?;
    let end = relative_index(arg(argument_values, 2), length, length as i64, env)?;
    validate_typed_array(&this_value)?;
    if start < end {
        fill_view_elements(&object, start, end - start, &value);
    }
    Ok(this_value)
}

// --- copyWithin -------------------------------------------------------------

pub(crate) fn native_typed_array_prototype_copy_within(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let (object, initial_length) = validate_typed_array_write(&this_value)?;
    let target = relative_integer(arg(argument_values, 0), 0.0, env)?;
    let start = relative_integer(arg(argument_values, 1), 0.0, env)?;
    let end = match arg(argument_values, 2).into_owned() {
        crate::ValueOwned::Undefined => None,
        value => {
            let value = value.into_value();
            Some(relative_integer(value, initial_length as f64, env)?)
        }
    };
    let target = relative_index_from_integer(target, initial_length);
    let start = relative_index_from_integer(start, initial_length);
    let end = relative_index_from_integer(end.unwrap_or(initial_length as f64), initial_length);
    let (_object, current_length) = validate_typed_array(&this_value)?;
    let count = end
        .saturating_sub(start)
        .min(initial_length.saturating_sub(target))
        .min(current_length.saturating_sub(target.max(start)));
    // Snapshot the source range to handle overlap correctly.
    let snapshot = read_view_elements(&object, start, count);
    set_view_elements(&object, target, &snapshot);
    Ok(this_value)
}

// --- reverse / toReversed ---------------------------------------------------

pub(crate) fn native_typed_array_prototype_reverse(
    this_value: Value,
    _argument_values: &[Value],
    _env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let (object, length) = validate_typed_array_write(&this_value)?;
    let mut values: Vec<Value> = read_view_elements(&object, 0, length);
    values.reverse();
    set_view_elements(&object, 0, &values);
    Ok(this_value)
}

pub(crate) fn native_typed_array_prototype_to_reversed(
    this_value: Value,
    _argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let (object, length) = validate_typed_array(&this_value)?;
    let native = typed_array_kind(&object);
    let mut values: Vec<Value> = read_view_elements(&object, 0, length);
    values.reverse();
    Ok(Value::object(super::create_typed_array_of_kind(
        native, values, env,
    )))
}

// --- sort / toSorted --------------------------------------------------------

pub(crate) fn native_typed_array_prototype_sort(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let (object, length) = validate_typed_array_write(&this_value)?;
    let comparator = sort_comparator(argument_values, "sort")?;
    let mut values: Vec<Value> = read_view_elements(&object, 0, length);
    sort_values(&mut values, comparator.as_ref(), env)?;
    set_view_elements(&object, 0, &values);
    Ok(this_value)
}

pub(crate) fn native_typed_array_prototype_to_sorted(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let (object, length) = validate_typed_array(&this_value)?;
    let native = typed_array_kind(&object);
    let comparator = sort_comparator(argument_values, "toSorted")?;
    let mut values: Vec<Value> = read_view_elements(&object, 0, length);
    sort_values(&mut values, comparator.as_ref(), env)?;
    Ok(Value::object(super::create_typed_array_of_kind(
        native, values, env,
    )))
}

fn sort_comparator(
    argument_values: &[Value],
    context: &str,
) -> Result<Option<Value>, RuntimeError> {
    match argument_values.first() {
        None => Ok(None),
        Some(value) if matches!(value.view(), crate::ValueView::Undefined) => Ok(None),
        Some(value) if crate::function::is_callable_value(value) => Ok(Some(value.clone())),
        _ => Err(RuntimeError::type_error_fmt(format_args!(
            "%TypedArray%.prototype.{context} comparator must be callable"
        ))),
    }
}

/// Stable sort by the TypedArray default numeric ordering, or by the result of
/// `comparator` when supplied.
fn sort_values(
    values: &mut Vec<Value>,
    comparator: Option<&Value>,
    env: &mut crate::context::Context<'_>,
) -> Result<(), RuntimeError> {
    match comparator {
        Some(comparator) => {
            let sorted =
                crate::array::sort_with_comparator(std::mem::take(values), comparator, env)?;
            *values = sorted;
        }
        None => sort_values_by(values, default_numeric_order),
    }
    Ok(())
}

/// Compact O(n log n) stable bottom-up merge sort avoiding `core::slice::sort`'s
/// large driftsort monomorphization for `Value`.
fn sort_values_by(values: &mut [Value], cmp: fn(&Value, &Value) -> Ordering) {
    let len = values.len();
    if len <= 1 {
        return;
    }
    const RUN: usize = 16;
    for start in (0..len).step_by(RUN) {
        let end = (start + RUN).min(len);
        for i in (start + 1)..end {
            let mut j = i;
            while j > start && cmp(&values[j - 1], &values[j]) == Ordering::Greater {
                values.swap(j - 1, j);
                j -= 1;
            }
        }
    }
    if len <= RUN {
        return;
    }
    let mut scratch = vec![Value::undefined(); len];
    let mut width = RUN;
    while width < len {
        for start in (0..len).step_by(width * 2) {
            let mid = (start + width).min(len);
            let end = (start + width * 2).min(len);
            if mid >= end || cmp(&values[mid - 1], &values[mid]) != Ordering::Greater {
                continue;
            }
            let (mut l, mut r, mut out) = (start, mid, start);
            while l < mid && r < end {
                if cmp(&values[l], &values[r]) != Ordering::Greater {
                    scratch[out] = std::mem::replace(&mut values[l], Value::undefined());
                    l += 1;
                } else {
                    scratch[out] = std::mem::replace(&mut values[r], Value::undefined());
                    r += 1;
                }
                out += 1;
            }
            while l < mid {
                scratch[out] = std::mem::replace(&mut values[l], Value::undefined());
                l += 1;
                out += 1;
            }
            while r < end {
                scratch[out] = std::mem::replace(&mut values[r], Value::undefined());
                r += 1;
                out += 1;
            }
            values[start..end].swap_with_slice(&mut scratch[start..end]);
        }
        width *= 2;
    }
}

/// Default TypedArray numeric ordering: ascending, NaN sorts to the end, and
/// `-0` precedes `+0`. BigInt elements compare numerically.
fn default_numeric_order(left: &Value, right: &Value) -> Ordering {
    match (left.view(), right.view()) {
        (crate::ValueView::Number(a), crate::ValueView::Number(b)) => number_order(a, b),
        (crate::ValueView::BigInt(a), crate::ValueView::BigInt(b)) => a.cmp(b),
        _ => Ordering::Equal,
    }
}

fn number_order(a: f64, b: f64) -> Ordering {
    if a.is_nan() {
        return if b.is_nan() {
            Ordering::Equal
        } else {
            Ordering::Greater
        };
    }
    if b.is_nan() {
        return Ordering::Less;
    }
    if a < b {
        Ordering::Less
    } else if a > b {
        Ordering::Greater
    } else if a == 0.0 && b == 0.0 {
        // -0 before +0.
        a.is_sign_negative().cmp(&b.is_sign_negative()).reverse()
    } else {
        Ordering::Equal
    }
}

// --- with -------------------------------------------------------------------

pub(crate) fn native_typed_array_prototype_with(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let (object, length) = validate_typed_array(&this_value)?;
    let native = typed_array_kind(&object);
    let relative = {
        let number = to_number_with_env(arg(argument_values, 0), env)?;
        if number.is_nan() { 0.0 } else { number.trunc() }
    };
    let actual = if relative < 0.0 {
        length as f64 + relative
    } else {
        relative
    };
    // Coerce the replacement value up front so type errors surface before the
    // current-index validation (BigInt arrays reject Number values, and vice
    // versa).
    let replacement = coerce_element(native, arg(argument_values, 1), env)?;
    if actual < 0.0 {
        return Err(RuntimeError::range_error("invalid index"));
    }
    let actual = actual as usize;
    if actual >= typed_array_length(&object) || typed_array_is_out_of_bounds(&object) {
        return Err(RuntimeError::range_error("invalid index"));
    }
    let mut values = Vec::with_capacity(length);
    for index in 0..length {
        let value = if index == actual {
            replacement.clone()
        } else {
            coerce_element(native, get_view_element(&object, index), env)?
        };
        values.push(value);
    }
    Ok(Value::object(super::create_typed_array_of_kind(
        native, values, env,
    )))
}

// --- Uint8Array hex codecs ---------------------------------------------------

pub(crate) fn native_uint8_array_from_hex(
    argument_values: &[Value],
    env: &crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let source = string_argument(argument_values.first(), "Uint8Array.fromHex")?;
    let bytes = decode_hex_string(&source, MAX_TYPED_ARRAY_LENGTH)?;
    Ok(Value::object(construct::create_uint8_from_bytes(
        &bytes, env,
    )))
}

pub(crate) fn native_uint8_array_prototype_to_hex(
    this_value: Value,
) -> Result<Value, RuntimeError> {
    let (object, length) = validate_typed_array(&this_value)?;
    if typed_array_kind(&object) != NativeFunction::Uint8Array {
        return Err(RuntimeError::type_error(
            "Uint8Array.prototype.toHex requires a Uint8Array receiver",
        ));
    }
    let bytes = read_uint8_view_bytes(&object, length);
    Ok(Value::string(encode_hex_string(&bytes).into()))
}

pub(crate) fn native_uint8_array_prototype_set_from_hex(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let (object, length) = validate_typed_array_write(&this_value)?;
    if typed_array_kind(&object) != NativeFunction::Uint8Array {
        return Err(RuntimeError::type_error(
            "Uint8Array.prototype.setFromHex requires a Uint8Array receiver",
        ));
    }
    let source = string_argument(argument_values.first(), "Uint8Array.prototype.setFromHex")?;

    let chars: Vec<char> = source.chars().collect();
    if chars.len() % 2 != 0 {
        return Err(RuntimeError::syntax_error(
            "hex string must contain an even number of digits",
        ));
    }

    let mut values = Vec::new();
    let mut read = 0usize;
    while values.len() < length && read < chars.len() {
        let high = match hex_value(chars[read]) {
            Some(value) => value,
            None => {
                write_uint8_view_bytes(&object, &values);
                return Err(RuntimeError::syntax_error("invalid hex digit"));
            }
        };
        let low = match hex_value(chars[read + 1]) {
            Some(value) => value,
            None => {
                write_uint8_view_bytes(&object, &values);
                return Err(RuntimeError::syntax_error("invalid hex digit"));
            }
        };
        values.push((high << 4) | low);
        read += 2;
    }

    let written = values.len();
    write_uint8_view_bytes(&object, &values);
    Ok(set_from_encoding_result(read, written, env))
}

fn decode_hex_string(source: &str, max_length: usize) -> Result<Vec<u8>, RuntimeError> {
    let chars: Vec<char> = source.chars().collect();
    if chars.len() % 2 != 0 {
        return Err(RuntimeError::syntax_error(
            "hex string must contain an even number of digits",
        ));
    }
    let byte_length = chars.len() / 2;
    if byte_length > max_length {
        return Err(RuntimeError::range_error("invalid typed array length"));
    }
    let mut values = Vec::with_capacity(byte_length);
    let mut read = 0usize;
    while read < chars.len() {
        let high = hex_value(chars[read])
            .ok_or_else(|| RuntimeError::syntax_error("invalid hex digit"))?;
        let low = hex_value(chars[read + 1])
            .ok_or_else(|| RuntimeError::syntax_error("invalid hex digit"))?;
        values.push((high << 4) | low);
        read += 2;
    }
    Ok(values)
}

fn encode_hex_string(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut result = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        result.push(HEX[(byte >> 4) as usize] as char);
        result.push(HEX[(byte & 0x0f) as usize] as char);
    }
    result
}

fn hex_value(ch: char) -> Option<u8> {
    match ch {
        '0'..='9' => Some(ch as u8 - b'0'),
        'a'..='f' => Some(ch as u8 - b'a' + 10),
        'A'..='F' => Some(ch as u8 - b'A' + 10),
        _ => None,
    }
}
