use super::{
    array_like::array_like_length,
    species::{
        array_species_create, create_data_property_or_throw, validate_array_species_constructor,
    },
};
use crate::{
    RuntimeError, Value, array_prototype, function::call_function_slice, has_property, is_truthy,
    property_value,
};

const MAX_ARRAY_LENGTH: usize = u32::MAX as usize;
const DYNAMIC_MAP_INDEX_LIMIT: usize = 100_000;

struct MethodSpec {
    name: &'static str,
    full_name: &'static str,
    not_callable_msg: &'static str,
    check_max_len: bool,
    check_species: bool,
}

const SPEC_MAP: MethodSpec = MethodSpec {
    name: "map",
    full_name: "Array.prototype.map",
    not_callable_msg: "Array.prototype.map callback is not callable",
    check_max_len: true,
    check_species: true,
};
const SPEC_FILTER: MethodSpec = MethodSpec {
    name: "filter",
    full_name: "Array.prototype.filter",
    not_callable_msg: "Array.prototype.filter callback is not callable",
    check_max_len: false,
    check_species: true,
};
const SPEC_FIND: MethodSpec = MethodSpec {
    name: "find",
    full_name: "Array.prototype.find",
    not_callable_msg: "Array.prototype.find callback is not callable",
    check_max_len: false,
    check_species: false,
};
const SPEC_FIND_LAST: MethodSpec = MethodSpec {
    name: "findLast",
    full_name: "Array.prototype.findLast",
    not_callable_msg: "Array.prototype.findLast callback is not callable",
    check_max_len: false,
    check_species: false,
};
const SPEC_FIND_LAST_INDEX: MethodSpec = MethodSpec {
    name: "findLastIndex",
    full_name: "Array.prototype.findLastIndex",
    not_callable_msg: "Array.prototype.findLastIndex callback is not callable",
    check_max_len: false,
    check_species: false,
};
const SPEC_FIND_INDEX: MethodSpec = MethodSpec {
    name: "findIndex",
    full_name: "Array.prototype.findIndex",
    not_callable_msg: "Array.prototype.findIndex callback is not callable",
    check_max_len: false,
    check_species: false,
};
const SPEC_FOR_EACH: MethodSpec = MethodSpec {
    name: "forEach",
    full_name: "Array.prototype.forEach",
    not_callable_msg: "Array.prototype.forEach callback is not callable",
    check_max_len: false,
    check_species: false,
};
const SPEC_SOME: MethodSpec = MethodSpec {
    name: "some",
    full_name: "Array.prototype.some",
    not_callable_msg: "Array.prototype.some callback is not callable",
    check_max_len: false,
    check_species: false,
};
const SPEC_EVERY: MethodSpec = MethodSpec {
    name: "every",
    full_name: "Array.prototype.every",
    not_callable_msg: "Array.prototype.every callback is not callable",
    check_max_len: false,
    check_species: false,
};
const SPEC_REDUCE: MethodSpec = MethodSpec {
    name: "reduce",
    full_name: "Array.prototype.reduce",
    not_callable_msg: "Array.prototype.reduce callback is not callable",
    check_max_len: false,
    check_species: false,
};
const SPEC_REDUCE_RIGHT: MethodSpec = MethodSpec {
    name: "reduceRight",
    full_name: "Array.prototype.reduceRight",
    not_callable_msg: "Array.prototype.reduceRight callback is not callable",
    check_max_len: false,
    check_species: false,
};

enum CallbackPlan {
    DirectLeaf { plan: u16 },
    General,
}

impl CallbackPlan {
    #[inline]
    fn from_value(callback: &Value) -> Self {
        if let crate::ValueView::Function(function) = callback.view()
            && function.lexical_scope_proof.get() == 0
            && crate::function::is_direct_leaf_function(callback)
            && let Some(plan) = crate::bytecode::frame_call_plan_if_admitted(function)
        {
            return Self::DirectLeaf { plan };
        }
        Self::General
    }
}

struct ArrayIteration {
    receiver: Value,
    callback: Value,
    callback_plan: CallbackPlan,
    callback_this: Value,
    source_len: usize,
}

struct ArrayReduction {
    receiver: Value,
    callback: Value,
    callback_plan: CallbackPlan,
    source_len: usize,
}

fn prepare_array_iteration(
    spec: &MethodSpec,
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<ArrayIteration, RuntimeError> {
    let source = array_like_length(this_value, spec.full_name, env)?;
    let callback = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    if !matches!(callback.view(), crate::ValueView::Function(_)) {
        return Err(RuntimeError {
            thrown: None,
            message: spec.not_callable_msg.to_owned(),
        });
    }
    if spec.check_max_len && source.length > MAX_ARRAY_LENGTH {
        return Err(RuntimeError {
            thrown: None,
            message: "RangeError: invalid array length".to_owned(),
        });
    }
    if spec.check_species {
        validate_array_species_constructor(source.receiver.clone(), spec.name, env)?;
    }
    let callback_plan = CallbackPlan::from_value(&callback);
    Ok(ArrayIteration {
        receiver: source.receiver,
        source_len: source.length,
        callback,
        callback_plan,
        callback_this: argument_values
            .get(1)
            .cloned()
            .unwrap_or(Value::undefined()),
    })
}

fn prepare_array_reduction(
    spec: &MethodSpec,
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<ArrayReduction, RuntimeError> {
    let source = array_like_length(this_value, spec.full_name, env)?;
    let callback = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    if !matches!(callback.view(), crate::ValueView::Function(_)) {
        return Err(RuntimeError {
            thrown: None,
            message: spec.not_callable_msg.to_owned(),
        });
    }
    let callback_plan = CallbackPlan::from_value(&callback);
    Ok(ArrayReduction {
        receiver: source.receiver,
        source_len: source.length,
        callback,
        callback_plan,
    })
}

#[inline]
fn call_iteration_callback(
    iteration: &ArrayIteration,
    value: Value,
    index: usize,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let args = [
        value,
        Value::number(index as f64),
        iteration.receiver.clone(),
    ];
    match iteration.callback_plan {
        CallbackPlan::DirectLeaf { plan } => {
            crate::diagnostics::count!(ordinary_call_attempts);
            crate::diagnostics::count!(direct_leaf_frames);
            crate::bytecode::eval_shared_stack_direct_leaf(
                iteration.callback.clone(),
                iteration.callback_this.clone(),
                None,
                &args,
                env.runtime,
                plan,
                false,
            )
        }
        CallbackPlan::General => call_function_slice(
            &iteration.callback,
            iteration.callback_this.clone(),
            &args,
            env,
        ),
    }
}

#[inline]
fn call_reduction_callback(
    reduction: &ArrayReduction,
    accumulator: Value,
    value: Value,
    index: usize,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let args = [
        accumulator,
        value,
        Value::number(index as f64),
        reduction.receiver.clone(),
    ];
    match reduction.callback_plan {
        CallbackPlan::DirectLeaf { plan } => {
            crate::diagnostics::count!(ordinary_call_attempts);
            crate::diagnostics::count!(direct_leaf_frames);
            crate::bytecode::eval_shared_stack_direct_leaf(
                reduction.callback.clone(),
                Value::undefined(),
                None,
                &args,
                env.runtime,
                plan,
                false,
            )
        }
        CallbackPlan::General => {
            call_function_slice(&reduction.callback, Value::undefined(), &args, env)
        }
    }
}

/// Reads element `index` of an iteration receiver (`HasProperty` + `Get`).
#[inline]
fn iteration_element(
    receiver: &Value,
    index: usize,
    env: &mut crate::context::Context<'_>,
) -> Result<Option<Value>, RuntimeError> {
    if let crate::ValueView::Array(array) = receiver.view()
        && let Some(value) = array.plain_dense_index_value(index)
    {
        return Ok(Some(value));
    }
    let key = index.to_string();
    if !has_property(receiver.clone(), env, &key)? {
        return Ok(None);
    }
    property_value(receiver.clone(), &key, env).map(Some)
}

/// Reads element `index` unconditionally (`Get` without `HasProperty`, used by
/// `find` / `findIndex` / `findLast` / `findLastIndex`).
#[inline]
fn find_element(
    receiver: &Value,
    index: usize,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    if let crate::ValueView::Array(array) = receiver.view()
        && let Some(value) = array.plain_dense_index_value(index)
    {
        return Ok(value);
    }
    property_value(receiver.clone(), &index.to_string(), env)
}

#[inline]
fn define_result_element(
    result: &Value,
    index: usize,
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<(), RuntimeError> {
    let value = if let crate::ValueView::Array(array) = result.view() {
        match array.try_define_plain_dense_index(index, value) {
            Ok(()) => return Ok(()),
            Err(value) => value,
        }
    } else {
        value
    };
    create_data_property_or_throw(result.clone(), index.to_string(), value, env)
}

fn sparse_iteration_indices(
    iteration: &ArrayIteration,
    env: &crate::context::Context<'_>,
) -> Vec<usize> {
    match (iteration.receiver).view() {
        crate::ValueView::Array(array) => {
            let mut indices = array.present_indices();
            if let Some(prototype) = array_prototype(env) {
                indices.extend(
                    prototype
                        .own_property_names()
                        .into_iter()
                        .filter_map(|key| key.as_ascii()?.parse::<usize>().ok()),
                );
            }
            indices.retain(|index| *index < iteration.source_len);
            indices.sort_unstable();
            indices.dedup();
            indices
        }
        crate::ValueView::Object(object) => {
            numeric_indices_from_names(object.own_property_names(), iteration.source_len)
        }
        crate::ValueView::Function(function) => {
            numeric_indices_from_names(function.own_property_names(), iteration.source_len)
        }
        _ => (0..iteration.source_len).collect(),
    }
}

fn numeric_indices_from_names(names: Vec<crate::JsString>, length: usize) -> Vec<usize> {
    let mut indices: Vec<_> = names
        .into_iter()
        .filter_map(|key| key.as_ascii()?.parse::<usize>().ok())
        .filter(|index| *index < length)
        .collect();
    indices.sort_unstable();
    indices.dedup();
    indices
}

pub(crate) fn native_array_prototype_map(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let iteration = prepare_array_iteration(&SPEC_MAP, this_value, argument_values, env)?;
    let result =
        array_species_create(iteration.receiver.clone(), iteration.source_len, "map", env)?;
    if iteration.source_len <= DYNAMIC_MAP_INDEX_LIMIT {
        for index in 0..iteration.source_len {
            if let Some(value) = iteration_element(&iteration.receiver, index, env)? {
                let mapped = call_iteration_callback(&iteration, value, index, env)?;
                define_result_element(&result, index, mapped, env)?;
            }
        }
    } else {
        for index in sparse_iteration_indices(&iteration, env) {
            if let Some(value) = iteration_element(&iteration.receiver, index, env)? {
                let mapped = call_iteration_callback(&iteration, value, index, env)?;
                define_result_element(&result, index, mapped, env)?;
            }
        }
    }

    Ok(result)
}

pub(crate) fn native_array_prototype_filter(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let iteration = prepare_array_iteration(&SPEC_FILTER, this_value, argument_values, env)?;
    let result = array_species_create(iteration.receiver.clone(), 0, "filter", env)?;
    let mut target_index = 0;
    if iteration.source_len <= DYNAMIC_MAP_INDEX_LIMIT {
        for index in 0..iteration.source_len {
            if let Some(value) = iteration_element(&iteration.receiver, index, env)? {
                let selected = call_iteration_callback(&iteration, value.clone(), index, env)?;
                if is_truthy(&selected) {
                    define_result_element(&result, target_index, value, env)?;
                    target_index += 1;
                }
            }
        }
    } else {
        for index in sparse_iteration_indices(&iteration, env) {
            if let Some(value) = iteration_element(&iteration.receiver, index, env)? {
                let selected = call_iteration_callback(&iteration, value.clone(), index, env)?;
                if is_truthy(&selected) {
                    define_result_element(&result, target_index, value, env)?;
                    target_index += 1;
                }
            }
        }
    }

    Ok(result)
}

pub(crate) fn native_array_prototype_find(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let iteration = prepare_array_iteration(&SPEC_FIND, this_value, argument_values, env)?;
    for index in 0..iteration.source_len {
        let value = find_element(&iteration.receiver, index, env)?;
        let selected = call_iteration_callback(&iteration, value.clone(), index, env)?;
        if is_truthy(&selected) {
            return Ok(value);
        }
    }

    Ok(Value::undefined())
}

pub(crate) fn native_array_prototype_find_last(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let iteration = prepare_array_iteration(&SPEC_FIND_LAST, this_value, argument_values, env)?;
    for index in (0..iteration.source_len).rev() {
        let value = find_element(&iteration.receiver, index, env)?;
        let selected = call_iteration_callback(&iteration, value.clone(), index, env)?;
        if is_truthy(&selected) {
            return Ok(value);
        }
    }

    Ok(Value::undefined())
}

pub(crate) fn native_array_prototype_find_last_index(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let iteration =
        prepare_array_iteration(&SPEC_FIND_LAST_INDEX, this_value, argument_values, env)?;
    for index in (0..iteration.source_len).rev() {
        let value = find_element(&iteration.receiver, index, env)?;
        let selected = call_iteration_callback(&iteration, value, index, env)?;
        if is_truthy(&selected) {
            return Ok(Value::number(index as f64));
        }
    }

    Ok(Value::number(-1.0))
}

pub(crate) fn native_array_prototype_find_index(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let iteration = prepare_array_iteration(&SPEC_FIND_INDEX, this_value, argument_values, env)?;
    for index in 0..iteration.source_len {
        let value = find_element(&iteration.receiver, index, env)?;
        let selected = call_iteration_callback(&iteration, value, index, env)?;
        if is_truthy(&selected) {
            return Ok(Value::number(index as f64));
        }
    }

    Ok(Value::number(-1.0))
}

pub(crate) fn native_array_prototype_for_each(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let iteration = prepare_array_iteration(&SPEC_FOR_EACH, this_value, argument_values, env)?;
    if iteration.source_len <= DYNAMIC_MAP_INDEX_LIMIT {
        for index in 0..iteration.source_len {
            if let Some(value) = iteration_element(&iteration.receiver, index, env)? {
                call_iteration_callback(&iteration, value, index, env)?;
            }
        }
    } else {
        for index in sparse_iteration_indices(&iteration, env) {
            if let Some(value) = iteration_element(&iteration.receiver, index, env)? {
                call_iteration_callback(&iteration, value, index, env)?;
            }
        }
    }

    Ok(Value::undefined())
}

pub(crate) fn native_array_prototype_some(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let iteration = prepare_array_iteration(&SPEC_SOME, this_value, argument_values, env)?;
    if iteration.source_len <= DYNAMIC_MAP_INDEX_LIMIT {
        for index in 0..iteration.source_len {
            if let Some(value) = iteration_element(&iteration.receiver, index, env)? {
                let selected = call_iteration_callback(&iteration, value, index, env)?;
                if is_truthy(&selected) {
                    return Ok(Value::boolean(true));
                }
            }
        }
    } else {
        for index in sparse_iteration_indices(&iteration, env) {
            if let Some(value) = iteration_element(&iteration.receiver, index, env)? {
                let selected = call_iteration_callback(&iteration, value, index, env)?;
                if is_truthy(&selected) {
                    return Ok(Value::boolean(true));
                }
            }
        }
    }

    Ok(Value::boolean(false))
}

pub(crate) fn native_array_prototype_every(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let iteration = prepare_array_iteration(&SPEC_EVERY, this_value, argument_values, env)?;
    if iteration.source_len <= DYNAMIC_MAP_INDEX_LIMIT {
        for index in 0..iteration.source_len {
            if let Some(value) = iteration_element(&iteration.receiver, index, env)? {
                let selected = call_iteration_callback(&iteration, value, index, env)?;
                if !is_truthy(&selected) {
                    return Ok(Value::boolean(false));
                }
            }
        }
    } else {
        for index in sparse_iteration_indices(&iteration, env) {
            if let Some(value) = iteration_element(&iteration.receiver, index, env)? {
                let selected = call_iteration_callback(&iteration, value, index, env)?;
                if !is_truthy(&selected) {
                    return Ok(Value::boolean(false));
                }
            }
        }
    }

    Ok(Value::boolean(true))
}

pub(crate) fn native_array_prototype_reduce(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let reduction = prepare_array_reduction(&SPEC_REDUCE, this_value, argument_values, env)?;
    let (mut accumulator, start_index) = if argument_values.len() >= 2 {
        (argument_values[1].clone(), 0)
    } else {
        let Some((index, value)) = first_reduction_value(&reduction, env)? else {
            return Err(RuntimeError {
                thrown: None,
                message: "Reduce of empty array with no initial value".to_owned(),
            });
        };
        (value, index + 1)
    };

    for index in start_index..reduction.source_len {
        if let Some(value) = iteration_element(&reduction.receiver, index, env)? {
            accumulator = call_reduction_callback(&reduction, accumulator, value, index, env)?;
        }
    }

    Ok(accumulator)
}

pub(crate) fn native_array_prototype_reduce_right(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let reduction = prepare_array_reduction(&SPEC_REDUCE_RIGHT, this_value, argument_values, env)?;
    let (mut accumulator, next_index) = if argument_values.len() >= 2 {
        (argument_values[1].clone(), reduction.source_len)
    } else {
        let Some((index, value)) = last_reduction_value(&reduction, env)? else {
            return Err(RuntimeError {
                thrown: None,
                message: "Reduce of empty array with no initial value".to_owned(),
            });
        };
        (value, index)
    };

    for index in (0..next_index).rev() {
        if let Some(value) = iteration_element(&reduction.receiver, index, env)? {
            accumulator = call_reduction_callback(&reduction, accumulator, value, index, env)?;
        }
    }

    Ok(accumulator)
}

fn first_reduction_value(
    reduction: &ArrayReduction,
    env: &mut crate::context::Context<'_>,
) -> Result<Option<(usize, Value)>, RuntimeError> {
    for index in 0..reduction.source_len {
        if let Some(value) = iteration_element(&reduction.receiver, index, env)? {
            return Ok(Some((index, value)));
        }
    }
    Ok(None)
}

fn last_reduction_value(
    reduction: &ArrayReduction,
    env: &mut crate::context::Context<'_>,
) -> Result<Option<(usize, Value)>, RuntimeError> {
    for index in (0..reduction.source_len).rev() {
        if let Some(value) = iteration_element(&reduction.receiver, index, env)? {
            return Ok(Some((index, value)));
        }
    }
    Ok(None)
}
