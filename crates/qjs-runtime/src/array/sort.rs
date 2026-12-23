use std::cmp::Ordering;

use crate::{ArrayRef, RuntimeError, Value, to_js_string_with_env};

use super::{
    array_like::array_like_length,
    comparator_sort::sort_with_comparator,
    mutation::{delete_array_like_index_property, set_array_like_index_property},
};

const MAX_ARRAY_LENGTH: usize = u32::MAX as usize;

pub(crate) fn native_array_prototype_sort(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let comparator = array_sort_comparator(argument_values, "Array.prototype.sort")?;
    let source = array_like_length(this_value, "Array.prototype.sort", env)?;
    let sorted = sorted_present_array_like_values(
        &source.receiver,
        source.length,
        comparator.as_ref(),
        env,
    )?;
    write_sorted_array_like_values(&source.receiver, source.length, sorted, env)?;
    Ok(source.receiver)
}

pub(crate) fn native_array_prototype_to_sorted(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let comparator = array_sort_comparator(argument_values, "Array.prototype.toSorted")?;
    let values = to_sorted_array_like_values(this_value, env)?;
    let sorted = sorted_array_values(values, comparator.as_ref(), env)?;
    Ok(Value::array(ArrayRef::new(env.realm(), sorted)))
}

fn to_sorted_array_like_values(
    this_value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Vec<Value>, RuntimeError> {
    let source = array_like_length(this_value, "Array.prototype.toSorted", env)?;
    if source.length > MAX_ARRAY_LENGTH {
        return Err(RuntimeError {
            thrown: None,
            message: "RangeError: invalid array length".to_owned(),
        });
    }
    if let crate::ValueView::Array(array) = source.receiver.view()
        && let Some(values) = array.with_dense_readable_elements(|elements| {
            (elements.len() == source.length).then(|| elements.to_vec())
        })
        && let Some(values) = values
    {
        return Ok(values);
    }
    let mut values = Vec::with_capacity(source.length);
    for index in 0..source.length {
        values.push(crate::property::property_index_value(
            source.receiver.clone(),
            index,
            env,
        )?);
    }
    Ok(values)
}

fn sorted_array_values(
    values: Vec<Value>,
    comparator: Option<&Value>,
    env: &mut crate::context::Context<'_>,
) -> Result<Vec<Value>, RuntimeError> {
    let mut defined = Vec::new();
    let mut undefined_count = 0;
    for value in values {
        if matches!(value.view(), crate::ValueView::Undefined) {
            undefined_count += 1;
        } else {
            defined.push(value);
        }
    }

    let mut defined = match comparator {
        Some(comparator) => sort_with_comparator(defined, comparator, env)?,
        None => sort_by_strings(defined, env)?,
    };
    defined.extend(std::iter::repeat_n(Value::undefined(), undefined_count));
    Ok(defined)
}

fn sorted_present_array_like_values(
    receiver: &Value,
    length: usize,
    comparator: Option<&Value>,
    env: &mut crate::context::Context<'_>,
) -> Result<Vec<Value>, RuntimeError> {
    // A fully dense array's elements are all present own data values, so the
    // per-index HasProperty/Get pairs read exactly its storage.
    if let crate::ValueView::Array(array) = receiver.view()
        && let Some(values) = array.with_dense_readable_elements(|elements| {
            (elements.len() == length).then(|| elements.to_vec())
        })
        && let Some(values) = values
    {
        return sorted_array_values(values, comparator, env);
    }
    let mut values = Vec::new();
    for index in 0..length {
        if let Some(value) = crate::property::get_present_index_property(receiver, index, env)? {
            values.push(value);
        }
    }
    sorted_array_values(values, comparator, env)
}

fn write_sorted_array_like_values(
    receiver: &Value,
    length: usize,
    mut values: Vec<Value>,
    env: &mut crate::context::Context<'_>,
) -> Result<(), RuntimeError> {
    // Writing every index of a fully dense, writable array whose indices no
    // setter or read-only descriptor intercepts is replacing its storage.
    if let crate::ValueView::Array(array) = receiver.view()
        && values.len() == length
    {
        match array.replace_dense_elements_owned(values) {
            Ok(()) => return Ok(()),
            Err(returned) => values = returned,
        }
    }
    let item_count = values.len();
    for (index, value) in values.into_iter().enumerate() {
        set_array_like_index_property(receiver.clone(), index, value, env)?;
    }
    for index in item_count..length {
        delete_array_like_index_property(receiver.clone(), index, env)?;
    }
    Ok(())
}

fn array_sort_comparator(
    argument_values: &[Value],
    context: &str,
) -> Result<Option<Value>, RuntimeError> {
    match argument_values.first() {
        None => Ok(None),
        Some(value) if matches!(value.view(), crate::ValueView::Undefined) => Ok(None),
        Some(value) if crate::function::is_callable_value(value) => Ok(Some(value.clone())),
        _ => Err(RuntimeError {
            thrown: None,
            message: format!("{context} comparator must be callable"),
        }),
    }
}

/// Without a comparator values are ordered by the UTF-16 code units of their
/// `ToString`, each taken once per comparison as the merge needs it.
fn sort_by_strings(
    values: Vec<Value>,
    env: &mut crate::context::Context<'_>,
) -> Result<Vec<Value>, RuntimeError> {
    let mut values = values;
    let len = values.len();
    let mut buffer: Vec<Value> = (0..len).map(|_| Value::undefined()).collect();
    let mut width = 1;
    while width < len {
        let mut start = 0;
        while start < len {
            let mid = (start + width).min(len);
            let right = (start + 2 * width).min(len);
            merge_runs(&mut values, &mut buffer, start, mid, right, env)?;
            start += 2 * width;
        }
        std::mem::swap(&mut values, &mut buffer);
        width *= 2;
    }
    Ok(values)
}

#[inline(always)]
fn move_slice_values(src: &mut [Value], dst: &mut [Value]) {
    debug_assert_eq!(src.len(), dst.len());
    for (d, s) in dst.iter_mut().zip(src.iter_mut()) {
        *d = std::mem::replace(s, Value::undefined());
    }
}

fn merge_runs(
    src: &mut [Value],
    dst: &mut [Value],
    left: usize,
    mid: usize,
    right: usize,
    env: &mut crate::context::Context<'_>,
) -> Result<(), RuntimeError> {
    if mid >= right {
        move_slice_values(&mut src[left..right], &mut dst[left..right]);
        return Ok(());
    }
    let mut mid_pair_known_greater = false;
    if mid - left > 1 {
        if compare_strings(&src[mid - 1], &src[mid], env)? != Ordering::Greater {
            move_slice_values(&mut src[left..right], &mut dst[left..right]);
            return Ok(());
        }
        mid_pair_known_greater = true;
    }
    let mut i = left;
    let mut j = mid;
    let mut k = left;
    while i < mid && j < right {
        // Stability: take from the left run whenever it does not compare greater,
        // so equal elements keep their original relative order.
        let take_right = if mid_pair_known_greater && i == mid - 1 && j == mid {
            true
        } else {
            compare_strings(&src[i], &src[j], env)? == Ordering::Greater
        };
        if take_right {
            dst[k] = std::mem::replace(&mut src[j], Value::undefined());
            j += 1;
        } else {
            dst[k] = std::mem::replace(&mut src[i], Value::undefined());
            i += 1;
        }
        k += 1;
    }
    if i < mid {
        move_slice_values(&mut src[i..mid], &mut dst[k..k + (mid - i)]);
    } else if j < right {
        move_slice_values(&mut src[j..right], &mut dst[k..k + (right - j)]);
    }
    Ok(())
}

/// SortCompare orders the ToString results by UTF-16 code units, which differs
/// from Rust's code-point order once astral characters meet U+E000..U+FFFF.
fn compare_strings(
    left: &Value,
    right: &Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Ordering, RuntimeError> {
    if let (crate::ValueView::String(left), crate::ValueView::String(right)) =
        (left.view(), right.view())
    {
        return Ok(left.cmp(right));
    }
    let left = to_js_string_with_env(left.clone(), env)?;
    let right = to_js_string_with_env(right.clone(), env)?;
    Ok(left.cmp(&right))
}
