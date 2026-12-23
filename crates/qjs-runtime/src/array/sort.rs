use std::cmp::Ordering;

use crate::{ArrayRef, RuntimeError, Value, to_js_string_with_env, to_number_with_env};

use super::{
    array_like::array_like_length,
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

    merge_sort(&mut defined, comparator, env)?;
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

#[allow(clippy::large_enum_variant)]
enum ComparatorPlan {
    DefaultLexicographic,
    DirectLeaf(crate::bytecode::PinnedDirectLeafPair),
    DirectLeafSlow { callee: Value },
    General { callee: Value },
}

impl ComparatorPlan {
    fn from_option(
        comparator: Option<&Value>,
        runtime: &mut crate::context::RuntimeServices,
    ) -> Result<Self, RuntimeError> {
        let Some(comparator) = comparator else {
            return Ok(Self::DefaultLexicographic);
        };
        let callee = comparator.clone();
        let Some(function) = comparator.as_function() else {
            return Ok(Self::General { callee });
        };
        // Only cache the direct-leaf plan across comparisons when the function
        // carries no retained dynamic lexical (`with`) chain; otherwise a
        // mid-sort mutation to the `with` object can invalidate the proof.
        if function.lexical_scope_proof.get() == 0
            && crate::function::is_direct_leaf_function(&callee)
        {
            if let Some(plan) = crate::bytecode::frame_call_plan_if_admitted(function, 2) {
                Ok(Self::DirectLeaf(
                    crate::bytecode::PinnedDirectLeafPair::new(callee, plan, runtime)?,
                ))
            } else {
                Ok(Self::DirectLeafSlow { callee })
            }
        } else {
            Ok(Self::General { callee })
        }
    }

    fn unpin(&mut self, runtime: &mut crate::context::RuntimeServices) {
        if let Self::DirectLeaf(pair) = self {
            pair.unpin(runtime);
        }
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
    comparator: Option<&Value>,
    env: &mut crate::context::Context<'_>,
) -> Result<(), RuntimeError> {
    let len = values.len();
    if len <= 1 {
        return Ok(());
    }
    let mut plan = ComparatorPlan::from_option(comparator, env.runtime)?;
    let res = merge_sort_with_plan(values, &mut plan, env);
    plan.unpin(env.runtime);
    res
}

fn merge_sort_with_plan(
    values: &mut Vec<Value>,
    plan: &mut ComparatorPlan,
    env: &mut crate::context::Context<'_>,
) -> Result<(), RuntimeError> {
    let len = values.len();
    let mut buffer: Vec<Value> = (0..len).map(|_| Value::undefined()).collect();
    let mut width = 1;
    while width < len {
        let mut start = 0;
        while start < len {
            let left = start;
            let mid = (start + width).min(len);
            let right = (start + 2 * width).min(len);
            merge_runs(values, &mut buffer, left, mid, right, plan, env)?;
            start += 2 * width;
        }
        std::mem::swap(values, &mut buffer);
        width *= 2;
    }
    Ok(())
}

#[inline(always)]
fn move_slice_values(src: &mut [Value], dst: &mut [Value]) {
    debug_assert_eq!(src.len(), dst.len());
    for (d, s) in dst.iter_mut().zip(src.iter_mut()) {
        *d = std::mem::replace(s, Value::undefined());
    }
}

#[allow(clippy::too_many_arguments)]
fn merge_runs(
    src: &mut [Value],
    dst: &mut [Value],
    left: usize,
    mid: usize,
    right: usize,
    plan: &mut ComparatorPlan,
    env: &mut crate::context::Context<'_>,
) -> Result<(), RuntimeError> {
    if mid >= right {
        move_slice_values(&mut src[left..right], &mut dst[left..right]);
        return Ok(());
    }
    let mut mid_pair_known_greater = false;
    if mid - left > 1 {
        if compare_values(&src[mid - 1], &src[mid], plan, env)? != Ordering::Greater {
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
            compare_values(&src[i], &src[j], plan, env)? == Ordering::Greater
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

fn compare_values(
    left: &Value,
    right: &Value,
    plan: &mut ComparatorPlan,
    env: &mut crate::context::Context<'_>,
) -> Result<Ordering, RuntimeError> {
    let result = match plan {
        ComparatorPlan::DirectLeaf(pair) => pair.eval_pair(left, right, env.runtime)?,
        ComparatorPlan::DirectLeafSlow { callee } => crate::function::call_direct_leaf_function(
            callee.clone(),
            Value::undefined(),
            &[left.clone(), right.clone()],
            env,
        )?,
        ComparatorPlan::General { callee } => crate::function::call_with_arguments(
            callee,
            Value::undefined(),
            &[left.clone(), right.clone()],
            env,
            false,
            None,
        )?,
        ComparatorPlan::DefaultLexicographic => {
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
            return Ok(left.cmp(&right));
        }
    };
    let order = match result.as_number() {
        Some(n) => n,
        None => {
            plan.unpin(env.runtime);
            to_number_with_env(result, env)?
        }
    };
    if order.is_nan() || order == 0.0 {
        Ok(Ordering::Equal)
    } else if order < 0.0 {
        Ok(Ordering::Less)
    } else {
        Ok(Ordering::Greater)
    }
}
