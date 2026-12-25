use crate::{
    ObjectRef, PropertyKey, RuntimeError, Value, call_function, is_truthy, object, property_value,
    property_value_key, symbol, to_length_with_env,
};

pub(crate) struct ArrayLikeLength {
    pub(crate) receiver: Value,
    pub(crate) length: usize,
}

pub(crate) fn array_like_length(
    value: Value,
    context: &str,
    env: &mut crate::context::Context<'_>,
) -> Result<ArrayLikeLength, RuntimeError> {
    let receiver = array_like_receiver(value, env);
    let length = match receiver.clone().into_owned() {
        crate::ValueOwned::Array(array) => array.len(),
        crate::ValueOwned::String(value) => value.len_units(),
        crate::ValueOwned::BigInt(_)
        | crate::ValueOwned::Object(_)
        | crate::ValueOwned::Proxy(_) => {
            to_length_with_env(property_value(receiver.clone(), "length", env)?, env)?
        }
        crate::ValueOwned::Function(function) => function.params.length(),
        crate::ValueOwned::Null | crate::ValueOwned::Undefined => {
            return Err(RuntimeError {
                thrown: None,
                message: format!("{context} called on null or undefined"),
            });
        }
        _ => 0,
    };
    Ok(ArrayLikeLength { receiver, length })
}

pub(crate) fn array_like_values_with_env(
    value: Value,
    context: &str,
    env: &mut crate::context::Context<'_>,
) -> Result<Vec<Value>, RuntimeError> {
    match value.into_owned() {
        crate::ValueOwned::Array(array) => {
            let length = array.len();
            array_like_values_from_array(array, length, env)
        }
        crate::ValueOwned::String(value) => Ok(value
            .code_units_iter()
            .map(|unit| Value::string(crate::JsString::from_code_unit(unit)))
            .collect()),
        value @ (crate::ValueOwned::Boolean(_)
        | crate::ValueOwned::BigInt(_)
        | crate::ValueOwned::Number(_)
        | crate::ValueOwned::Object(_)
        | crate::ValueOwned::Proxy(_)) => {
            let receiver = array_like_receiver(value.into_value(), env);
            let length = to_length_with_env(property_value(receiver.clone(), "length", env)?, env)?;
            array_like_values_from_receiver(receiver, length, env)
        }
        crate::ValueOwned::Function(function) => {
            let length = function.params.length();
            Ok((0..length)
                .map(|index| {
                    u32::try_from(index)
                        .ok()
                        .filter(|idx| *idx < u32::MAX)
                        .map_or_else(
                            || function.own_property(&index.to_string()),
                            |idx| function.own_index_property(idx),
                        )
                        .map(|property| property.value)
                        .unwrap_or(Value::undefined())
                })
                .collect())
        }
        crate::ValueOwned::Null | crate::ValueOwned::Undefined => Err(RuntimeError {
            thrown: None,
            message: format!("{context} called on null or undefined"),
        }),
        _ => Ok(Vec::new()),
    }
}

pub(crate) fn iterable_values_with_env(
    value: Value,
    context: &str,
    env: &mut crate::context::Context<'_>,
) -> Result<Vec<Value>, RuntimeError> {
    let mut values = Vec::new();
    if crate::bytecode::vm_iter_fast::try_extend_fast_iterable(&value, env.realm(), &mut values) {
        return Ok(values);
    }
    for_each_iterable_value_with_env(value, context, env, |value, _| {
        values.push(value);
        Ok(())
    })?;
    Ok(values)
}

pub(crate) fn iterable_values_from_method_with_env(
    value: Value,
    iterator_method: Value,
    context: &str,
    env: &mut crate::context::Context<'_>,
) -> Result<Vec<Value>, RuntimeError> {
    let mut values = Vec::new();
    for_each_iterable_value_from_method_with_env(
        value,
        iterator_method,
        context,
        env,
        |value, _| {
            values.push(value);
            Ok(())
        },
    )?;
    Ok(values)
}

pub(crate) fn for_each_iterable_value_with_env<F>(
    value: Value,
    context: &str,
    env: &mut crate::context::Context<'_>,
    mut visit: F,
) -> Result<(), RuntimeError>
where
    F: FnMut(Value, &mut crate::context::Context<'_>) -> Result<(), RuntimeError>,
{
    for_each_iterable_value_dyn(value, context, env, &mut visit)
}

#[inline(never)]
fn for_each_iterable_value_dyn(
    value: Value,
    context: &str,
    env: &mut crate::context::Context<'_>,
    visit: &mut dyn FnMut(Value, &mut crate::context::Context<'_>) -> Result<(), RuntimeError>,
) -> Result<(), RuntimeError> {
    let Some(iterator_symbol) = symbol::iterator_symbol(env) else {
        return Err(RuntimeError {
            thrown: None,
            message: format!("{context} iterator symbol is unavailable"),
        });
    };
    let iterator_method =
        property_value_key(value.clone(), &PropertyKey::Symbol(iterator_symbol), env)?;
    for_each_iterable_value_from_method_dyn(value, iterator_method, context, env, visit)
}

fn for_each_iterable_value_from_method_with_env<F>(
    value: Value,
    iterator_method: Value,
    context: &str,
    env: &mut crate::context::Context<'_>,
    mut visit: F,
) -> Result<(), RuntimeError>
where
    F: FnMut(Value, &mut crate::context::Context<'_>) -> Result<(), RuntimeError>,
{
    for_each_iterable_value_from_method_dyn(value, iterator_method, context, env, &mut visit)
}

#[inline(never)]
fn for_each_iterable_value_from_method_dyn(
    value: Value,
    iterator_method: Value,
    context: &str,
    env: &mut crate::context::Context<'_>,
    visit: &mut dyn FnMut(Value, &mut crate::context::Context<'_>) -> Result<(), RuntimeError>,
) -> Result<(), RuntimeError> {
    if !crate::function::is_callable_value(&iterator_method) {
        return Err(RuntimeError {
            thrown: None,
            message: format!("{context} argument is not iterable"),
        });
    }
    let iterator = call_function(iterator_method, value, Vec::new(), env, false)?;
    if !is_object_like(&iterator) {
        return Err(RuntimeError {
            thrown: None,
            message: format!("{context} iterator method must return an object"),
        });
    }
    let next = property_value(iterator.clone(), "next", env)?;
    if !crate::function::is_callable_value(&next) {
        return Err(RuntimeError {
            thrown: None,
            message: format!("{context} iterator next method is not callable"),
        });
    }

    loop {
        let value = match crate::bytecode::vm_iter_fast::try_step_builtin_iterator(
            &iterator,
            &next,
            env.realm(),
        ) {
            crate::bytecode::vm_iter_fast::FastStepOutcome::Value(value) => value,
            crate::bytecode::vm_iter_fast::FastStepOutcome::Done => break,
            crate::bytecode::vm_iter_fast::FastStepOutcome::Fallback => {
                let step = crate::call_function_slice(&next, iterator.clone(), &[], env)?;
                if !is_object_like(&step) {
                    return Err(RuntimeError {
                        thrown: None,
                        message: format!("{context} iterator result is not an object"),
                    });
                }
                if let Some(outcome) = crate::bytecode::vm_iter_fast::try_read_ordinary_iter_result(
                    &step,
                    env.realm().atoms(),
                ) {
                    match outcome {
                        Some(value) => value,
                        None => break,
                    }
                } else {
                    if is_truthy(&property_value(step.clone(), "done", env)?) {
                        break;
                    }
                    match property_value(step, "value", env) {
                        Ok(value) => value,
                        Err(error) => return Err(iterator_close_on_throw(&iterator, error, env)),
                    }
                }
            }
        };
        if let Err(error) = visit(value, env) {
            return Err(iterator_close_on_throw(&iterator, error, env));
        }
    }
    Ok(())
}

pub(crate) fn array_like_values_from_receiver(
    receiver: Value,
    length: usize,
    env: &mut crate::context::Context<'_>,
) -> Result<Vec<Value>, RuntimeError> {
    match receiver.into_owned() {
        crate::ValueOwned::Object(object) => object_array_like_values(object, length, env),
        crate::ValueOwned::Proxy(proxy) => {
            let receiver = Value::proxy(proxy);
            (0..length)
                .map(|index| crate::property::property_index_value(receiver.clone(), index, env))
                .collect()
        }
        crate::ValueOwned::Array(array) => array_like_values_from_array(array, length, env),
        crate::ValueOwned::String(value) => Ok(value
            .code_units_iter()
            .map(|unit| Value::string(crate::JsString::from_code_unit(unit)))
            .collect()),
        crate::ValueOwned::Function(function) => Ok((0..length)
            .map(|index| {
                u32::try_from(index)
                    .ok()
                    .filter(|idx| *idx < u32::MAX)
                    .map_or_else(
                        || function.own_property(&index.to_string()),
                        |idx| function.own_index_property(idx),
                    )
                    .map(|property| property.value)
                    .unwrap_or(Value::undefined())
            })
            .collect()),
        _ => Ok(Vec::new()),
    }
}

pub(crate) fn array_like_values_from_array(
    array: crate::ArrayRef,
    length: usize,
    env: &mut crate::context::Context<'_>,
) -> Result<Vec<Value>, RuntimeError> {
    if length == array.len()
        && let Some(values) = array.dense_argument_values(env)
    {
        return Ok(values);
    }
    if !array.has_holes_or_indexed_named()
        && !array.prototype_chain_intercepts_index_write(env)
        && let Some(values) = array.clone_implicit_tail_values(length)
    {
        return Ok(values);
    }
    let receiver = Value::array(array);
    let mut values = Vec::with_capacity(length.min(1024));
    for index in 0..length {
        values.push(crate::property::property_index_value(
            receiver.clone(),
            index,
            env,
        )?);
    }
    Ok(values)
}

fn object_array_like_values(
    object: ObjectRef,
    length: usize,
    env: &mut crate::context::Context<'_>,
) -> Result<Vec<Value>, RuntimeError> {
    let receiver = Value::object(object.clone());
    let mut values = Vec::with_capacity(length.min(1024));
    for index in 0..length {
        if let Ok(idx) = u32::try_from(index)
            && idx < u32::MAX
            && !crate::typed_array::is_typed_array_object(&object)
            && !object.is_module_namespace_exotic()
            && let Some(property) = object.own_index_property(idx)
            && !property.is_accessor()
        {
            values.push(property.value);
        } else {
            values.push(crate::property::property_index_value(
                receiver.clone(),
                index,
                env,
            )?);
        }
    }
    Ok(values)
}

pub(super) fn array_like_receiver(value: Value, env: &crate::context::Context<'_>) -> Value {
    match value.view() {
        crate::ValueView::Boolean(_)
        | crate::ValueView::BigInt(_)
        | crate::ValueView::Number(_)
        | crate::ValueView::String(_) => {
            object::boxed_primitive(value.clone(), env).unwrap_or(value)
        }
        crate::ValueView::Object(object) if symbol::is_symbol_primitive(object) => {
            // A Symbol primitive (represented as `Value::Object`) is boxed to a
            // Symbol wrapper object by ToObject, like the other primitives.
            object::boxed_primitive(value.clone(), env).unwrap_or(value)
        }
        _ => value,
    }
}

fn is_object_like(value: &Value) -> bool {
    matches!(
        value.view(),
        crate::ValueView::Object(_)
            | crate::ValueView::Array(_)
            | crate::ValueView::Function(_)
            | crate::ValueView::Map(_)
            | crate::ValueView::Set(_)
            | crate::ValueView::Proxy(_)
    )
}

fn iterator_close_on_throw(
    iterator: &Value,
    error: RuntimeError,
    env: &mut crate::context::Context<'_>,
) -> RuntimeError {
    if let Ok(return_method) = property_value(iterator.clone(), "return", env)
        && !matches!(
            return_method.view(),
            crate::ValueView::Null | crate::ValueView::Undefined
        )
    {
        let _ = call_function(return_method, iterator.clone(), Vec::new(), env, false);
    }
    error
}
