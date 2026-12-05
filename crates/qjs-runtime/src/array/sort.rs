use std::cmp::Ordering;

use crate::{
    ArrayRef, Function, RuntimeError, Value, call_function, has_property, property_value,
    to_js_string_with_env, to_number_with_env,
};

use super::{
    array_like::array_like_length,
    mutation::{delete_array_like_property, set_array_like_property},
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
        source.receiver.clone(),
        source.length,
        comparator.as_ref(),
        env,
    )?;
    write_sorted_array_like_values(source.receiver.clone(), source.length, sorted, env)?;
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
    let mut values = Vec::with_capacity(source.length);
    for index in 0..source.length {
        values.push(property_value(
            source.receiver.clone(),
            &index.to_string(),
            env,
        )?);
    }
    Ok(values)
}

fn sorted_array_values(
    values: Vec<Value>,
    comparator: Option<&Function>,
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

    merge_sort(&mut defined, comparator, env)?;
    defined.extend(std::iter::repeat_n(Value::undefined(), undefined_count));
    Ok(defined)
}

fn sorted_present_array_like_values(
    receiver: Value,
    length: usize,
    comparator: Option<&Function>,
    env: &mut crate::context::Context<'_>,
) -> Result<Vec<Value>, RuntimeError> {
    // A fully dense array's elements are all present own data values, so the
    // per-index HasProperty/Get pairs read exactly its storage.
    if let crate::ValueView::Array(array) = (receiver).view()
        && let Some(values) = array.with_dense_readable_elements(|elements| {
            (elements.len() == length).then(|| elements.to_vec())
        })
        && let Some(values) = values
    {
        return sorted_array_values(values, comparator, env);
    }
    let mut values = Vec::new();
    for index in 0..length {
        let key = index.to_string();
        if has_property(receiver.clone(), env, &key)? {
            values.push(property_value(receiver.clone(), &key, env)?);
        }
    }
    sorted_array_values(values, comparator, env)
}

fn write_sorted_array_like_values(
    receiver: Value,
    length: usize,
    values: Vec<Value>,
    env: &mut crate::context::Context<'_>,
) -> Result<(), RuntimeError> {
    // Writing every index of a fully dense, writable array whose indices no
    // setter or read-only descriptor intercepts is replacing its storage.
    if let crate::ValueView::Array(array) = (receiver).view()
        && values.len() == length
        && array.replace_dense_elements(&values)
    {
        return Ok(());
    }
    let item_count = values.len();
    for (index, value) in values.into_iter().enumerate() {
        set_array_like_property(receiver.clone(), index.to_string(), value, env)?;
    }
    for index in item_count..length {
        delete_array_like_property(receiver.clone(), &index.to_string(), env)?;
    }
    Ok(())
}

fn array_sort_comparator(
    argument_values: &[Value],
    context: &str,
) -> Result<Option<Function>, RuntimeError> {
    match argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined())
        .into_owned()
    {
        crate::ValueOwned::Undefined => Ok(None),
        crate::ValueOwned::Function(function) => Ok(Some(function)),
        _ => Err(RuntimeError {
            thrown: None,
            message: format!("{context} comparator must be callable"),
        }),
    }
}

/// Stable, O(n log n)-comparison bottom-up merge sort.
///
/// QuickJS-NG and the ECMAScript specification both require `Array.prototype.sort`
/// to be stable. A merge sort keeps the comparator-call count at `O(n log n)`,
/// which prevents harness-heavy Test262 cases (e.g. the 513-element stability
/// fixture) from timing out the way the previous `O(n^2)` insertion sort did.
fn merge_sort(
    values: &mut Vec<Value>,
    comparator: Option<&Function>,
    env: &mut crate::context::Context<'_>,
) -> Result<(), RuntimeError> {
    let len = values.len();
    if len <= 1 {
        return Ok(());
    }
    let mut buffer: Vec<Value> = values.clone();
    let mut width = 1;
    while width < len {
        let mut start = 0;
        while start < len {
            let left = start;
            let mid = (start + width).min(len);
            let right = (start + 2 * width).min(len);
            merge_runs(values, &mut buffer, left, mid, right, comparator, env)?;
            start += 2 * width;
        }
        std::mem::swap(values, &mut buffer);
        width *= 2;
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn merge_runs(
    src: &[Value],
    dst: &mut [Value],
    left: usize,
    mid: usize,
    right: usize,
    comparator: Option<&Function>,
    env: &mut crate::context::Context<'_>,
) -> Result<(), RuntimeError> {
    let mut i = left;
    let mut j = mid;
    let mut k = left;
    while i < mid && j < right {
        // Stability: take from the left run whenever it does not compare greater,
        // so equal elements keep their original relative order.
        if compare_values(&src[i], &src[j], comparator, env)? == Ordering::Greater {
            dst[k] = src[j].clone();
            j += 1;
        } else {
            dst[k] = src[i].clone();
            i += 1;
        }
        k += 1;
    }
    while i < mid {
        dst[k] = src[i].clone();
        i += 1;
        k += 1;
    }
    while j < right {
        dst[k] = src[j].clone();
        j += 1;
        k += 1;
    }
    Ok(())
}

fn compare_values(
    left: &Value,
    right: &Value,
    comparator: Option<&Function>,
    env: &mut crate::context::Context<'_>,
) -> Result<Ordering, RuntimeError> {
    if let Some(function) = comparator {
        let callee = Value::function(function.clone());
        let result = if crate::function::is_direct_leaf_function(&callee) {
            crate::function::call_direct_leaf_function(
                callee,
                Value::undefined(),
                &[left.clone(), right.clone()],
                env,
            )?
        } else {
            call_function(
                callee,
                Value::undefined(),
                vec![left.clone(), right.clone()],
                env,
                false,
            )?
        };
        let order = to_number_with_env(result, env)?;
        if order.is_nan() || order == 0.0 {
            Ok(Ordering::Equal)
        } else if order < 0.0 {
            Ok(Ordering::Less)
        } else {
            Ok(Ordering::Greater)
        }
    } else {
        // SortCompare orders the ToString results by UTF-16 code units, which
        // differs from Rust's code-point order once astral characters meet
        // U+E000..U+FFFF.
        if let (crate::ValueView::String(left), crate::ValueView::String(right)) =
            (left.view(), right.view())
        {
            return Ok(left.cmp(right));
        }
        let left = to_js_string_with_env(left.clone(), env)?;
        let right = to_js_string_with_env(right.clone(), env)?;
        Ok(left.cmp(&right))
    }
}
