//! Lazy iterator helpers (`map`/`filter`/`take`/`drop`/`flatMap`/`concat`) and
//! the `%IteratorHelperPrototype%` `next`/`return` methods.
//!
//! Each helper validates the receiver, coerces its arguments, and returns an
//! Iterator Helper object whose internal state lives in a typed internal slot:
//! the underlying iterator and its `next` method, the helper kind, the callback
//! or remaining count, a per-element counter, and (for `flatMap`) the
//! in-progress inner iterator. The helper's `next` advances the underlying
//! iterator, applying the transform, and closes the underlying iterator on any
//! abrupt completion; `return` closes the underlying iterator and marks the
//! helper done.

use std::{collections::HashMap, rc::Rc};

use crate::{
    NativeFunction, ObjectRef, Property, PropertyKey, RuntimeError, Value, call_function,
    is_truthy, object_prototype, property_value, property_value_key, symbol, to_number_with_env,
    value::{IteratorHelperSlots, IteratorHelperState},
};

use super::protocol::{iterator_close_on_throw, iterator_step, iterator_value};

#[derive(Clone, Copy, PartialEq, Eq)]
enum HelperKind {
    Map,
    Filter,
    Take,
    Drop,
    FlatMap,
}

/// `Iterator.concat(...items)`.
pub(super) fn native_iterator_concat(
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let Some(iterator_symbol) = symbol::iterator_symbol(env) else {
        return Err(RuntimeError {
            thrown: None,
            message: "iterator symbol is unavailable".to_owned(),
        });
    };

    let mut items = Vec::with_capacity(argument_values.len());
    for item in argument_values.iter().cloned() {
        if !is_object_value(&item) {
            return Err(RuntimeError {
                thrown: None,
                message: "TypeError: Iterator.concat item is not an object".to_owned(),
            });
        }
        let method = property_value_key(
            item.clone(),
            &PropertyKey::Symbol(iterator_symbol.clone()),
            env,
        )?;
        if matches!(
            method.view(),
            crate::ValueView::Undefined | crate::ValueView::Null
        ) || !is_callable_value(&method)
        {
            return Err(RuntimeError {
                thrown: None,
                message: "TypeError: Iterator.concat item is not iterable".to_owned(),
            });
        }
        items.push((item, method));
    }

    let helper = ObjectRef::with_prototype(
        HashMap::new(),
        super::iterator_helper_prototype(env),
        env.realm().atoms(),
    );
    helper.init_iterator_helper(IteratorHelperState::Concat {
        items,
        index: 0,
        active: None,
    });

    Ok(Value::object(helper))
}

pub(super) use super::zip::{native_iterator_zip, native_iterator_zip_keyed};

fn iterator_receiver(this_value: &Value, method: &str) -> Result<Value, RuntimeError> {
    if !matches!(this_value.view(), crate::ValueView::Object(_)) {
        return Err(RuntimeError {
            thrown: None,
            message: format!("TypeError: Iterator.prototype.{method} called on a non-object"),
        });
    }
    Ok(this_value.clone())
}

/// Dispatches the lazy helper constructors.
pub(super) fn native_lazy_helper(
    native: NativeFunction,
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let (kind, method) = match native {
        NativeFunction::IteratorPrototypeMap => (HelperKind::Map, "map"),
        NativeFunction::IteratorPrototypeFilter => (HelperKind::Filter, "filter"),
        NativeFunction::IteratorPrototypeTake => (HelperKind::Take, "take"),
        NativeFunction::IteratorPrototypeDrop => (HelperKind::Drop, "drop"),
        NativeFunction::IteratorPrototypeFlatMap => (HelperKind::FlatMap, "flatMap"),
        _ => unreachable!("native_lazy_helper received a non-helper native"),
    };

    let state = match kind {
        HelperKind::Map | HelperKind::Filter | HelperKind::FlatMap => {
            let iterator = iterator_receiver(&this_value, method)?;
            let callback = argument_values
                .first()
                .cloned()
                .unwrap_or(Value::undefined());
            if !matches!(callback.view(), crate::ValueView::Function(_)) {
                let err = RuntimeError {
                    thrown: None,
                    message: format!(
                        "TypeError: Iterator.prototype.{method} callback is not a function"
                    ),
                };
                return Err(iterator_close_on_throw(&iterator, err, env));
            }
            let next = property_value(iterator.clone(), "next", env)?;
            match kind {
                HelperKind::Map => IteratorHelperState::Map {
                    underlying: iterator,
                    next,
                    callback,
                    counter: 0,
                },
                HelperKind::Filter => IteratorHelperState::Filter {
                    underlying: iterator,
                    next,
                    callback,
                    counter: 0,
                },
                HelperKind::FlatMap => IteratorHelperState::FlatMap {
                    underlying: iterator,
                    next,
                    callback,
                    counter: 0,
                    inner: None,
                },
                HelperKind::Take | HelperKind::Drop => unreachable!(),
            }
        }
        HelperKind::Take | HelperKind::Drop => {
            let iterator = iterator_receiver(&this_value, method)?;
            let raw = argument_values
                .first()
                .cloned()
                .unwrap_or(Value::undefined());
            let limit = match number_to_integer_or_infinity(raw, env) {
                Ok(value) => value,
                Err(err) => return Err(iterator_close_on_throw(&iterator, err, env)),
            };
            if limit.is_nan() || limit < 0.0 {
                let err = RuntimeError {
                    thrown: None,
                    message: format!(
                        "RangeError: Iterator.prototype.{method} argument must not be negative or NaN"
                    ),
                };
                return Err(iterator_close_on_throw(&iterator, err, env));
            }
            let next = property_value(iterator.clone(), "next", env)?;
            match kind {
                HelperKind::Take => IteratorHelperState::Take {
                    underlying: iterator,
                    next,
                    remaining: limit,
                },
                HelperKind::Drop => IteratorHelperState::Drop {
                    underlying: iterator,
                    next,
                    remaining: limit,
                },
                _ => unreachable!(),
            }
        }
    };

    let helper = ObjectRef::with_prototype(
        HashMap::new(),
        super::iterator_helper_prototype(env),
        env.realm().atoms(),
    );
    helper.init_iterator_helper(state);

    Ok(Value::object(helper))
}

/// ToIntegerOrInfinity for the take/drop limit, surfacing NaN as a distinct
/// value so the caller can raise the RangeError the proposal requires.
fn number_to_integer_or_infinity(
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<f64, RuntimeError> {
    let number = to_number_with_env(value, env)?;
    if number.is_nan() {
        return Ok(f64::NAN);
    }
    if number.is_infinite() {
        return Ok(number);
    }
    Ok(number.trunc())
}

fn iterator_result(
    value: Value,
    done: bool,
    env: &crate::context::Context<'_>,
    domain: &crate::property::atom::AtomDomain,
) -> Value {
    let object = ObjectRef::with_prototype(HashMap::new(), object_prototype(env), domain);
    object.define_property("value".to_owned(), Property::enumerable(value));
    object.define_property(
        "done".to_owned(),
        Property::enumerable(Value::boolean(done)),
    );
    Value::object(object)
}

/// `%IteratorHelperPrototype%.next`.
pub(super) fn native_helper_next(
    this_value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let crate::ValueOwned::Object(helper) = this_value.into_owned() else {
        return Err(not_a_helper());
    };
    let Some(slots) = helper.iterator_helper_slots() else {
        return Err(not_a_helper());
    };
    if slots.done.get() {
        return Ok(iterator_result(
            Value::undefined(),
            true,
            env,
            env.realm().atoms(),
        ));
    }
    if slots.executing.get() {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: iterator helper is already executing".to_owned(),
        });
    }
    slots.executing.set(true);
    slots.started.set(true);
    let advanced = advance(&helper, &slots, env);
    slots.executing.set(false);

    match advanced {
        Ok(Some(value)) => Ok(iterator_result(value, false, env, env.realm().atoms())),
        Ok(None) => {
            slots.done.set(true);
            Ok(iterator_result(
                Value::undefined(),
                true,
                env,
                env.realm().atoms(),
            ))
        }
        Err(error) => {
            slots.done.set(true);
            Err(error)
        }
    }
}

#[derive(Clone, Copy)]
enum StepDispatch {
    Map,
    Filter,
    Take,
    Drop,
    FlatMap,
    Concat,
    Zip,
}

/// Produces the next yielded value (or `None` when exhausted), advancing the
/// underlying iterator and closing it on an abrupt completion in the transform.
fn advance(
    helper: &ObjectRef,
    slots: &Rc<IteratorHelperSlots>,
    env: &mut crate::context::Context<'_>,
) -> Result<Option<Value>, RuntimeError> {
    let dispatch = match &*slots.state.borrow() {
        IteratorHelperState::Map { .. } => StepDispatch::Map,
        IteratorHelperState::Filter { .. } => StepDispatch::Filter,
        IteratorHelperState::Take { .. } => StepDispatch::Take,
        IteratorHelperState::Drop { .. } => StepDispatch::Drop,
        IteratorHelperState::FlatMap { .. } => StepDispatch::FlatMap,
        IteratorHelperState::Concat { .. } => StepDispatch::Concat,
        IteratorHelperState::Zip(_) => StepDispatch::Zip,
    };
    match dispatch {
        StepDispatch::Map => advance_map(slots, env),
        StepDispatch::Filter => advance_filter(slots, env),
        StepDispatch::Take => advance_take(slots, env),
        StepDispatch::Drop => advance_drop(slots, env),
        StepDispatch::FlatMap => advance_flat_map(slots, env),
        StepDispatch::Concat => advance_concat(slots, env),
        StepDispatch::Zip => super::zip::advance_zip(helper, env),
    }
}

fn is_object_value(value: &Value) -> bool {
    match value.view() {
        crate::ValueView::Object(object) => !symbol::is_symbol_primitive(object),
        crate::ValueView::Array(_)
        | crate::ValueView::Function(_)
        | crate::ValueView::Map(_)
        | crate::ValueView::Set(_)
        | crate::ValueView::Proxy(_) => true,
        _ => false,
    }
}

fn is_callable_value(value: &Value) -> bool {
    match value.view() {
        crate::ValueView::Function(_) => true,
        crate::ValueView::Proxy(proxy) => crate::proxy::proxy_is_callable(proxy),
        _ => false,
    }
}

fn advance_concat(
    slots: &Rc<IteratorHelperSlots>,
    env: &mut crate::context::Context<'_>,
) -> Result<Option<Value>, RuntimeError> {
    loop {
        let active_pair = match &*slots.state.borrow() {
            IteratorHelperState::Concat { active, .. } => active.clone(),
            _ => None,
        };
        if let Some((iterator, next)) = active_pair {
            match iterator_step(&iterator, &next, env)? {
                Some(result) => return Ok(Some(iterator_value(result, env)?)),
                None => {
                    if let IteratorHelperState::Concat { index, active, .. } =
                        &mut *slots.state.borrow_mut()
                    {
                        *active = None;
                        *index += 1;
                    }
                }
            }
        } else {
            let next_item = match &*slots.state.borrow() {
                IteratorHelperState::Concat { items, index, .. } => items.get(*index).cloned(),
                _ => None,
            };
            let Some((iterable, method)) = next_item else {
                return Ok(None);
            };
            let iterator = call_function(method, iterable, Vec::new(), env, false)?;
            if !is_object_value(&iterator) {
                return Err(RuntimeError {
                    thrown: None,
                    message: "TypeError: Iterator.concat iterator is not an object".to_owned(),
                });
            }
            let next = property_value(iterator.clone(), "next", env)?;
            if let IteratorHelperState::Concat { active, .. } = &mut *slots.state.borrow_mut() {
                *active = Some((iterator, next));
            }
        }
    }
}

fn advance_map(
    slots: &Rc<IteratorHelperSlots>,
    env: &mut crate::context::Context<'_>,
) -> Result<Option<Value>, RuntimeError> {
    let (iterator, next, callback) = match &*slots.state.borrow() {
        IteratorHelperState::Map {
            underlying,
            next,
            callback,
            ..
        } => (underlying.clone(), next.clone(), callback.clone()),
        _ => return Err(not_a_helper()),
    };
    let Some(result) = iterator_step(&iterator, &next, env)? else {
        return Ok(None);
    };
    let value = iterator_value(result, env)?;
    let index = match &mut *slots.state.borrow_mut() {
        IteratorHelperState::Map { counter, .. } => {
            let current = *counter as f64;
            *counter += 1;
            current
        }
        _ => 0.0,
    };
    let mapped = call_function(
        callback,
        Value::undefined(),
        vec![value, Value::number(index)],
        env,
        false,
    );
    match mapped {
        Ok(value) => Ok(Some(value)),
        Err(error) => Err(iterator_close_on_throw(&iterator, error, env)),
    }
}

fn advance_filter(
    slots: &Rc<IteratorHelperSlots>,
    env: &mut crate::context::Context<'_>,
) -> Result<Option<Value>, RuntimeError> {
    let (iterator, next, callback) = match &*slots.state.borrow() {
        IteratorHelperState::Filter {
            underlying,
            next,
            callback,
            ..
        } => (underlying.clone(), next.clone(), callback.clone()),
        _ => return Err(not_a_helper()),
    };
    loop {
        let Some(result) = iterator_step(&iterator, &next, env)? else {
            return Ok(None);
        };
        let value = iterator_value(result, env)?;
        let index = match &mut *slots.state.borrow_mut() {
            IteratorHelperState::Filter { counter, .. } => {
                let current = *counter as f64;
                *counter += 1;
                current
            }
            _ => 0.0,
        };
        let selected = call_function(
            callback.clone(),
            Value::undefined(),
            vec![value.clone(), Value::number(index)],
            env,
            false,
        );
        match selected {
            Ok(selected) => {
                if is_truthy(&selected) {
                    return Ok(Some(value));
                }
            }
            Err(error) => return Err(iterator_close_on_throw(&iterator, error, env)),
        }
    }
}

fn advance_take(
    slots: &Rc<IteratorHelperSlots>,
    env: &mut crate::context::Context<'_>,
) -> Result<Option<Value>, RuntimeError> {
    let (iterator, next, remaining) = match &mut *slots.state.borrow_mut() {
        IteratorHelperState::Take {
            underlying,
            next,
            remaining,
        } => {
            let current = *remaining;
            if current > 0.0 && current.is_finite() {
                *remaining = current - 1.0;
            }
            (underlying.clone(), next.clone(), current)
        }
        _ => return Err(not_a_helper()),
    };
    if remaining <= 0.0 {
        // Close the underlying iterator when the budget is exhausted.
        super::protocol::iterator_close(&iterator, env)?;
        return Ok(None);
    }
    let Some(result) = iterator_step(&iterator, &next, env)? else {
        return Ok(None);
    };
    Ok(Some(iterator_value(result, env)?))
}

fn advance_drop(
    slots: &Rc<IteratorHelperSlots>,
    env: &mut crate::context::Context<'_>,
) -> Result<Option<Value>, RuntimeError> {
    let (iterator, next, mut remaining) = match &mut *slots.state.borrow_mut() {
        IteratorHelperState::Drop {
            underlying,
            next,
            remaining,
        } => {
            let current = *remaining;
            *remaining = 0.0;
            (underlying.clone(), next.clone(), current)
        }
        _ => return Err(not_a_helper()),
    };
    while remaining > 0.0 {
        remaining -= 1.0;
        if iterator_step(&iterator, &next, env)?.is_none() {
            return Ok(None);
        }
    }
    let Some(result) = iterator_step(&iterator, &next, env)? else {
        return Ok(None);
    };
    Ok(Some(iterator_value(result, env)?))
}

fn advance_flat_map(
    slots: &Rc<IteratorHelperSlots>,
    env: &mut crate::context::Context<'_>,
) -> Result<Option<Value>, RuntimeError> {
    loop {
        let (iterator, next, callback, inner_state) = match &*slots.state.borrow() {
            IteratorHelperState::FlatMap {
                underlying,
                next,
                callback,
                inner,
                ..
            } => (
                underlying.clone(),
                next.clone(),
                callback.clone(),
                inner.clone(),
            ),
            _ => return Err(not_a_helper()),
        };

        // Drain the in-progress inner iterator first.
        if let Some((inner, inner_next)) = inner_state {
            match iterator_step(&inner, &inner_next, env) {
                Ok(Some(result)) => {
                    let value = iterator_value(result, env)?;
                    return Ok(Some(value));
                }
                Ok(None) => {
                    if let IteratorHelperState::FlatMap { inner, .. } =
                        &mut *slots.state.borrow_mut()
                    {
                        *inner = None;
                    }
                }
                Err(error) => {
                    // An inner-iterator failure closes the outer iterator too.
                    return Err(iterator_close_on_throw(&iterator, error, env));
                }
            }
        }

        let Some(result) = iterator_step(&iterator, &next, env)? else {
            return Ok(None);
        };
        let value = iterator_value(result, env)?;
        let index = match &mut *slots.state.borrow_mut() {
            IteratorHelperState::FlatMap { counter, .. } => {
                let current = *counter as f64;
                *counter += 1;
                current
            }
            _ => 0.0,
        };
        let mapped = call_function(
            callback,
            Value::undefined(),
            vec![value, Value::number(index)],
            env,
            false,
        );
        let mapped = match mapped {
            Ok(mapped) => mapped,
            Err(error) => return Err(iterator_close_on_throw(&iterator, error, env)),
        };
        // GetIteratorFlattenable(mapped, reject-primitives): the mapped value
        // must be an object; get its iterator.
        let inner_pair = match get_iterator_flattenable(mapped, env) {
            Ok(inner) => inner,
            Err(error) => return Err(iterator_close_on_throw(&iterator, error, env)),
        };
        if let IteratorHelperState::FlatMap { inner, .. } = &mut *slots.state.borrow_mut() {
            *inner = Some(inner_pair);
        }
    }
}

/// GetIteratorFlattenable(obj, reject-primitives): rejects a primitive, then
/// reads `Symbol.iterator` (falling back to treating `obj` itself as the
/// iterator when absent) and returns `(iterator, next)`.
fn get_iterator_flattenable(
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<(Value, Value), RuntimeError> {
    if !matches!(
        value.view(),
        crate::ValueView::Object(_)
            | crate::ValueView::Array(_)
            | crate::ValueView::Function(_)
            | crate::ValueView::Map(_)
            | crate::ValueView::Set(_)
    ) {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: flatMap callback must return an object".to_owned(),
        });
    }
    let Some(iterator_symbol) = symbol::iterator_symbol(env) else {
        return Err(RuntimeError {
            thrown: None,
            message: "iterator symbol is unavailable".to_owned(),
        });
    };
    let method = property_value_key(value.clone(), &PropertyKey::Symbol(iterator_symbol), env)?;
    let iterator = if matches!(
        method.view(),
        crate::ValueView::Undefined | crate::ValueView::Null
    ) {
        value
    } else if matches!(method.view(), crate::ValueView::Function(_)) {
        let iterator = call_function(method, value, Vec::new(), env, false)?;
        if !matches!(
            iterator.view(),
            crate::ValueView::Object(_)
                | crate::ValueView::Array(_)
                | crate::ValueView::Function(_)
                | crate::ValueView::Map(_)
                | crate::ValueView::Set(_)
        ) {
            return Err(RuntimeError {
                thrown: None,
                message: "TypeError: iterator method must return an object".to_owned(),
            });
        }
        iterator
    } else {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: flatMap mapper result is not iterable".to_owned(),
        });
    };
    let next = property_value(iterator.clone(), "next", env)?;
    Ok((iterator, next))
}

/// `%IteratorHelperPrototype%.return`: closes the underlying iterator (and any
/// in-progress inner iterator for `flatMap`) and marks the helper done.
pub(super) fn native_helper_return(
    this_value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let crate::ValueOwned::Object(helper) = this_value.into_owned() else {
        return Err(not_a_helper());
    };
    let Some(slots) = helper.iterator_helper_slots() else {
        return Err(not_a_helper());
    };
    if slots.executing.get() {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: iterator helper is already executing".to_owned(),
        });
    }
    if !slots.done.get() {
        let started = slots.started.get();
        if started {
            slots.executing.set(true);
        } else {
            slots.done.set(true);
        }
        let closed = close_helper_iterators(&helper, &slots, env);
        if started {
            slots.executing.set(false);
            slots.done.set(true);
        }
        closed?;
    }
    Ok(iterator_result(
        Value::undefined(),
        true,
        env,
        env.realm().atoms(),
    ))
}

fn close_helper_iterators(
    helper: &ObjectRef,
    slots: &Rc<IteratorHelperSlots>,
    env: &mut crate::context::Context<'_>,
) -> Result<(), RuntimeError> {
    let (inner_to_close, concat_to_close, is_zip, underlying_to_close) = {
        let mut state = slots.state.borrow_mut();
        match &mut *state {
            IteratorHelperState::Map { underlying, .. }
            | IteratorHelperState::Filter { underlying, .. }
            | IteratorHelperState::Take { underlying, .. }
            | IteratorHelperState::Drop { underlying, .. } => {
                (None, None, false, Some(underlying.clone()))
            }
            IteratorHelperState::FlatMap {
                underlying, inner, ..
            } => (
                inner.as_ref().map(|(iter, _)| iter.clone()),
                None,
                false,
                Some(underlying.clone()),
            ),
            IteratorHelperState::Concat { active, .. } => {
                let iter = active.take().map(|(iter, _)| iter);
                (None, iter, false, None)
            }
            IteratorHelperState::Zip(_) => (None, None, true, None),
        }
    };
    if let Some(inner) = inner_to_close {
        super::protocol::iterator_close(&inner, env)?;
    }
    if let Some(iterator) = concat_to_close {
        super::protocol::iterator_close(&iterator, env)?;
    }
    if is_zip {
        super::zip::close_open_zip_iterators(helper, None, env)?;
    }
    if let Some(iterator) = underlying_to_close {
        super::protocol::iterator_close(&iterator, env)?;
    }
    Ok(())
}

fn not_a_helper() -> RuntimeError {
    RuntimeError {
        thrown: None,
        message: "TypeError: method called on a non-iterator-helper object".to_owned(),
    }
}
