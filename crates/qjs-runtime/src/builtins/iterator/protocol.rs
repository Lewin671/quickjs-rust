//! Shared iterator-protocol primitives used by the eager helpers and the lazy
//! Iterator Helper objects: `IteratorStep`, `IteratorValue`, and the two
//! `IteratorClose` variants (swallowing for a normal completion, preserving the
//! pending error for an abrupt one).

use std::collections::HashMap;

use crate::{
    ObjectRef, Property, RuntimeError, Value, call_function_slice, conversion::is_object_like,
    is_truthy, object_prototype, property_value,
};

/// ES2025 `CreateIterResultObject(value, done)`: constructs `{ value, done }`
/// inheriting `%Object.prototype%`.
pub(crate) fn create_iter_result_object(
    value: Value,
    done: bool,
    env: &crate::context::Context<'_>,
) -> Value {
    let object =
        ObjectRef::with_prototype(HashMap::new(), object_prototype(env), env.realm().atoms());
    object.define_property("value".to_owned(), Property::enumerable(value));
    object.define_property(
        "done".to_owned(),
        Property::enumerable(Value::boolean(done)),
    );
    Value::object(object)
}

/// IteratorStep: calls `next` on `iterator`, validates the result object, and
/// returns the result object when not done, or `None` when the iterator is
/// exhausted.
pub(super) fn iterator_step(
    iterator: &Value,
    next: &Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Option<Value>, RuntimeError> {
    let result = call_function_slice(next, iterator.clone(), &[], env)?;
    if !is_object_like(&result) {
        return Err(RuntimeError::type_error("iterator result is not an object"));
    }
    if is_truthy(&property_value(result.clone(), "done", env)?) {
        return Ok(None);
    }
    Ok(Some(result))
}

/// IteratorValue: reads `value` off an iterator result object.
pub(super) fn iterator_value(
    result: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    property_value(result, "value", env)
}

/// IteratorClose for a normal completion: calls `return` if present and
/// propagates any error it raises (but ignores a non-object return result, per
/// the normal-completion branch of IteratorClose, which still requires an
/// object).
pub(super) fn iterator_close(
    iterator: &Value,
    env: &mut crate::context::Context<'_>,
) -> Result<(), RuntimeError> {
    let return_method = property_value(iterator.clone(), "return", env)?;
    if matches!(
        return_method.view(),
        crate::ValueView::Null | crate::ValueView::Undefined
    ) {
        return Ok(());
    }
    let result = call_function_slice(&return_method, iterator.clone(), &[], env)?;
    if is_object_like(&result) {
        return Ok(());
    }
    Err(RuntimeError::type_error(
        "iterator return result must be an object",
    ))
}

/// IteratorClose for an abrupt (throw) completion: calls `return` for its side
/// effects but always re-raises the original `error`, discarding any error or
/// non-object result from `return` (27.1 IteratorClose with a throw
/// completion).
pub(super) fn iterator_close_on_throw(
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
        let _ = call_function_slice(&return_method, iterator.clone(), &[], env);
    }
    error
}

/// Drives synchronous iteration over `iterable` with an already-resolved
/// `iterator_method`, invoking `f(index, value, env)` for each yielded element.
///
/// When `iterable` is a plain `Array` using the native `Array.prototype.values`
/// iterator, native `%ArrayIteratorPrototype%.next`, and no `return` method on
/// the iterator prototype chain, this avoids allocating an iterator object and
/// per-step `{ value, done }` result objects while preserving live length
/// checks, element lookup semantics, and abrupt `IteratorClose` if `return` is
/// added before a throw.
pub(crate) fn for_each_sync_iterable_with_method<F>(
    iterable: Value,
    iterator_method: Value,
    env: &mut crate::context::Context<'_>,
    mut f: F,
) -> Result<(), RuntimeError>
where
    F: FnMut(usize, Value, &mut crate::context::Context<'_>) -> Result<(), RuntimeError>,
{
    if let (crate::ValueView::Array(array), crate::ValueView::Function(function)) =
        (iterable.view(), iterator_method.view())
        && function.native_kind() == Some(crate::NativeFunction::ArrayPrototypeValues)
        && crate::array::array_iterator_next_is_native(env)
        && crate::array::array_iterator_return_is_absent(env)
    {
        let mut index = 0usize;
        while index < array.len() {
            let value = crate::property::property_index_value(iterable.clone(), index, env)?;
            if let Err(error) = f(index, value, env) {
                if !crate::array::array_iterator_return_is_absent(env) {
                    let iterator = crate::array::array_iterator_values_from_receiver(iterable, env);
                    return Err(iterator_close_on_throw(&iterator, error, env));
                }
                return Err(error);
            }
            index += 1;
        }
        return Ok(());
    }

    let iterator = call_function_slice(&iterator_method, iterable, &[], env)?;
    let next = property_value(iterator.clone(), "next", env)?;
    if !crate::function::is_callable_value(&next) {
        return Err(RuntimeError::type_error(
            "iterator next method is not callable",
        ));
    }

    let mut index = 0usize;
    while let Some(step) = iterator_step(&iterator, &next, env)? {
        let value = iterator_value(step, env)?;
        if let Err(error) = f(index, value, env) {
            return Err(iterator_close_on_throw(&iterator, error, env));
        }
        index += 1;
    }
    Ok(())
}
