use crate::function::NativeCaptures;
use std::{cell::RefCell, rc::Rc};

use crate::{
    ArrayRef, Function, NativeFunction, ObjectRef, Property, PropertyKey, RuntimeError, Value,
    call_function, construct_function, is_truthy,
    object::{
        PropertyDescriptor, array_length_from_descriptor_value, define_array_length_value,
        define_property_descriptor_on_value_key,
    },
    property_value, property_value_key,
    reflect::ordinary_set,
    symbol,
};

use super::array_like::{array_like_length, array_like_values_with_env};

enum ArrayFromAsyncSource {
    Uninitialized,
    Iterator { iterator: Value, next: Value },
    ArrayLike { receiver: Value, length: usize },
}

pub(crate) struct ArrayFromAsyncState {
    capability: ObjectRef,
    mapping: Option<Value>,
    this_arg: Value,
    target: Option<Value>,
    source: ArrayFromAsyncSource,
    index: usize,
}

impl ArrayFromAsyncState {
    pub(crate) fn visit_gc_edges(&self, visitor: &mut crate::gc::GcVisitor<'_>) {
        visitor.visit_object(&self.capability);
        if let Some(mapping) = &self.mapping {
            visitor.visit_value(mapping);
        }
        visitor.visit_value(&self.this_arg);
        if let Some(target) = &self.target {
            visitor.visit_value(target);
        }
        match &self.source {
            ArrayFromAsyncSource::Uninitialized => {}
            ArrayFromAsyncSource::Iterator { iterator, next } => {
                visitor.visit_value(iterator);
                visitor.visit_value(next);
            }
            ArrayFromAsyncSource::ArrayLike { receiver, .. } => {
                visitor.visit_value(receiver);
            }
        }
    }

    pub(crate) fn clear_cycle_edges(&mut self, pending: &mut Vec<Value>) {
        use crate::value::teardown::defer_if_last;
        if let Some(mut mapping) = self.mapping.take() {
            defer_if_last(&mut mapping, pending);
        }
        defer_if_last(&mut self.this_arg, pending);
        if let Some(mut target) = self.target.take() {
            defer_if_last(&mut target, pending);
        }
        match std::mem::replace(&mut self.source, ArrayFromAsyncSource::Uninitialized) {
            ArrayFromAsyncSource::Uninitialized => {}
            ArrayFromAsyncSource::Iterator {
                mut iterator,
                mut next,
            } => {
                defer_if_last(&mut iterator, pending);
                defer_if_last(&mut next, pending);
            }
            ArrayFromAsyncSource::ArrayLike { mut receiver, .. } => {
                defer_if_last(&mut receiver, pending);
            }
        }
    }
}

type ArrayFromAsyncStateRef = Rc<RefCell<ArrayFromAsyncState>>;

pub(crate) fn native_array(
    function: &Function,
    argument_values: &[Value],
    is_construct: bool,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let prototype = if is_construct {
        crate::native_construct_prototype_slot(function, env)?
    } else {
        None
    };
    if let [__qjs_v0] = argument_values
        && let Some(length) = __qjs_v0.as_number()
    {
        let length = array_length_from_descriptor_value(Value::number(length), env)?;
        return Ok(Value::array(array_with_prototype(
            ArrayRef::new_with_length(env.realm(), length),
            prototype,
        )));
    }

    Ok(Value::array(array_with_prototype(
        ArrayRef::new(env.realm(), argument_values.to_vec()),
        prototype,
    )))
}

fn array_with_prototype(array: ArrayRef, prototype: Option<crate::Prototype>) -> ArrayRef {
    if let Some(prototype) = prototype {
        let _ = array.set_prototype_slot(Some(prototype));
    }
    array
}

pub(crate) fn native_array_from(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let items = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    let map_fn = argument_values
        .get(1)
        .cloned()
        .unwrap_or(Value::undefined());
    let this_arg = argument_values
        .get(2)
        .cloned()
        .unwrap_or(Value::undefined());
    let mapping = match map_fn.into_owned() {
        crate::ValueOwned::Undefined => None,
        crate::ValueOwned::Function(f) => Some(Value::function(f)),
        _ => {
            return Err(RuntimeError {
                thrown: None,
                message: "Array.from map function is not callable".to_owned(),
            });
        }
    };

    let constructor = array_from_constructor(this_value);
    array_from_values(items, mapping.as_ref(), this_arg, constructor, env)
}

pub(crate) fn native_array_from_async(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let items = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    let map_fn = argument_values
        .get(1)
        .cloned()
        .unwrap_or(Value::undefined());
    let this_arg = argument_values
        .get(2)
        .cloned()
        .unwrap_or(Value::undefined());
    let mapping = match map_fn.into_owned() {
        crate::ValueOwned::Undefined => None,
        crate::ValueOwned::Function(f) => Some(Value::function(f)),
        _ => {
            return array_from_async_rejected(
                RuntimeError {
                    thrown: None,
                    message: "TypeError: Array.fromAsync map function is not callable".to_owned(),
                },
                env,
            );
        }
    };

    let constructor = array_from_constructor(this_value);
    array_from_async_start(items, mapping, this_arg, constructor, env)
}

struct ArrayFromElements {
    values: Vec<Value>,
    construct_length: Option<usize>,
}

fn array_from_values(
    items: Value,
    mapping: Option<&Value>,
    this_arg: Value,
    constructor: Option<Value>,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    if matches!(
        items.view(),
        crate::ValueView::Null | crate::ValueView::Undefined
    ) {
        let elements = array_like_values_with_env(items, "Array.from", env).map(|values| {
            ArrayFromElements {
                construct_length: Some(values.len()),
                values,
            }
        })?;
        return array_from_array_like_result(constructor, elements, env);
    }

    let iterator_method = match symbol::iterator_symbol(env) {
        Some(iterator_symbol) => {
            property_value_key(items.clone(), &PropertyKey::Symbol(iterator_symbol), env)?
        }
        None => Value::undefined(),
    };

    match iterator_method.view() {
        crate::ValueView::Undefined | crate::ValueView::Null => {
            let values = map_array_like_values(items, mapping, this_arg, env)?;
            array_from_array_like_result(
                constructor,
                ArrayFromElements {
                    construct_length: Some(values.len()),
                    values,
                },
                env,
            )
        }
        crate::ValueView::Function(function)
            if mapping.is_none()
                && function.native_kind() == Some(NativeFunction::ArrayPrototypeValues)
                && super::iterator::array_iterator_next_is_native(env)
                && is_native_array_constructor(constructor.as_ref(), env) =>
        {
            if let crate::ValueView::Array(array) = (items).view()
                && let Some(values) = array.dense_argument_values(env)
            {
                return Ok(Value::array(ArrayRef::new(env.realm(), values)));
            }
            array_from_iterable_result(items, iterator_method, mapping, this_arg, constructor, env)
        }
        crate::ValueView::Function(_) => {
            array_from_iterable_result(items, iterator_method, mapping, this_arg, constructor, env)
        }
        _ => Err(RuntimeError {
            thrown: None,
            message: "Array.from iterator method is not callable".to_owned(),
        }),
    }
}

fn is_native_array_constructor(
    constructor: Option<&Value>,
    env: &crate::context::Context<'_>,
) -> bool {
    matches!(
        constructor.as_ref().map(|v| v.view()),
        Some(crate::ValueView::Function(function))
            if function.native_kind() == Some(NativeFunction::Array)
                && Rc::ptr_eq(function.creation_realm(), env.realm())
    )
}

fn array_from_array_like_result(
    constructor: Option<Value>,
    elements: ArrayFromElements,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let length = elements.values.len();
    if constructor.is_none() || is_native_array_constructor(constructor.as_ref(), env) {
        return Ok(Value::array(ArrayRef::new(env.realm(), elements.values)));
    }
    let constructor = constructor.expect("checked Some above");

    let arguments = elements
        .construct_length
        .map(|length| vec![Value::number(length as f64)])
        .unwrap_or_default();
    let target = construct_function(constructor.clone(), constructor, arguments, env)?;
    for (index, value) in elements.values.into_iter().enumerate() {
        create_data_property_or_throw(target.clone(), index, value, env)?;
    }
    set_array_from_length(target.clone(), length, env)?;
    Ok(target)
}

fn array_from_async_start(
    items: Value,
    mapping: Option<Value>,
    this_arg: Value,
    constructor: Option<Value>,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let capability = crate::promise::new_pending_promise(env);
    let state = Rc::new(RefCell::new(ArrayFromAsyncState {
        capability: capability.clone(),
        mapping,
        this_arg,
        target: None,
        source: ArrayFromAsyncSource::Uninitialized,
        index: 0,
    }));

    let start_result = array_from_async_start_result(items, constructor, &state, env);
    if let Err(error) = start_result {
        array_from_async_reject_error(&state, error, env);
    }
    Ok(Value::object(capability))
}

fn array_from_async_start_result(
    items: Value,
    constructor: Option<Value>,
    state: &ArrayFromAsyncStateRef,
    env: &mut crate::context::Context<'_>,
) -> Result<(), RuntimeError> {
    if matches!(
        items.view(),
        crate::ValueView::Null | crate::ValueView::Undefined
    ) {
        array_like_values_with_env(items.clone(), "Array.fromAsync", env)?;
    }

    if let Some(iterator) = array_from_async_iterator(items.clone(), env)? {
        let target = match constructor {
            Some(constructor) => {
                construct_function(constructor.clone(), constructor, Vec::new(), env)?
            }
            None => Value::array(ArrayRef::new(env.realm(), Vec::new())),
        };
        let next = property_value(iterator.clone(), "next", env)?;
        if !matches!(next.view(), crate::ValueView::Function(_)) {
            return Err(RuntimeError {
                thrown: None,
                message: "TypeError: Array.fromAsync iterator next method is not callable"
                    .to_owned(),
            });
        }
        {
            let mut borrow = state.borrow_mut();
            borrow.target = Some(target);
            borrow.source = ArrayFromAsyncSource::Iterator { iterator, next };
            borrow.index = 0;
        }
        array_from_async_continue_iterator(state, env);
        return Ok(());
    }

    let source = array_like_length(items, "Array.fromAsync", env)?;
    if constructor.is_none() && source.length > u32::MAX as usize {
        return Err(RuntimeError {
            thrown: None,
            message: "RangeError: invalid array length".to_owned(),
        });
    }
    let target = match constructor {
        Some(constructor) => construct_function(
            constructor.clone(),
            constructor,
            vec![Value::number(source.length as f64)],
            env,
        )?,
        None => Value::array(ArrayRef::new(env.realm(), Vec::new())),
    };
    {
        let mut borrow = state.borrow_mut();
        borrow.target = Some(target);
        borrow.source = ArrayFromAsyncSource::ArrayLike {
            receiver: source.receiver,
            length: source.length,
        };
        borrow.index = 0;
    }
    array_from_async_continue_array_like(state, env);
    Ok(())
}

fn array_from_async_iterator(
    items: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Option<Value>, RuntimeError> {
    if let Some(async_iterator_symbol) = symbol::async_iterator_symbol(env) {
        let method = property_value_key(
            items.clone(),
            &PropertyKey::Symbol(async_iterator_symbol),
            env,
        )?;
        match method.into_owned() {
            crate::ValueOwned::Undefined | crate::ValueOwned::Null => {}
            crate::ValueOwned::Function(f) => {
                let iterator = call_function(Value::function(f), items, Vec::new(), env, false)?;
                if !matches!(
                    iterator.view(),
                    crate::ValueView::Object(_)
                        | crate::ValueView::Array(_)
                        | crate::ValueView::Function(_)
                ) {
                    return Err(RuntimeError {
                        thrown: None,
                        message: "TypeError: async iterator method must return an object"
                            .to_owned(),
                    });
                }
                return Ok(Some(iterator));
            }
            _ => {
                return Err(RuntimeError {
                    thrown: None,
                    message: "TypeError: Array.fromAsync async iterator method is not callable"
                        .to_owned(),
                });
            }
        }
    }

    let iterator_method = match symbol::iterator_symbol(env) {
        Some(iterator_symbol) => {
            property_value_key(items.clone(), &PropertyKey::Symbol(iterator_symbol), env)?
        }
        None => Value::undefined(),
    };
    match iterator_method.into_owned() {
        crate::ValueOwned::Undefined | crate::ValueOwned::Null => Ok(None),
        crate::ValueOwned::Function(f) => {
            let sync_iterator = call_function(Value::function(f), items, Vec::new(), env, false)?;
            crate::async_generator::create_async_from_sync_iterator(sync_iterator, env).map(Some)
        }
        _ => Err(RuntimeError {
            thrown: None,
            message: "TypeError: Array.fromAsync iterator method is not callable".to_owned(),
        }),
    }
}

fn array_from_async_rejected(
    error: RuntimeError,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let promise_constructor = promise_constructor(env)?;
    let reason = crate::error::runtime_error_to_value(error, env);
    crate::promise::native_promise_reject(promise_constructor, &[reason], env)
}

fn array_from_async_continue_array_like(
    state: &ArrayFromAsyncStateRef,
    env: &mut crate::context::Context<'_>,
) {
    let (index, receiver, length) = {
        let borrow = state.borrow();
        match &borrow.source {
            ArrayFromAsyncSource::ArrayLike { receiver, length } => {
                (borrow.index, receiver.clone(), *length)
            }
            _ => {
                drop(borrow);
                array_from_async_reject_message(
                    state,
                    "TypeError: Array.fromAsync state is invalid",
                    env,
                );
                return;
            }
        }
    };
    if index >= length {
        array_from_async_finish(state, length, env);
        return;
    }
    let value = match property_value(receiver, &index.to_string(), env) {
        Ok(value) => value,
        Err(error) => {
            array_from_async_reject_error(state, error, env);
            return;
        }
    };
    let on_fulfilled = array_from_async_reaction(
        env.realm(),
        NativeFunction::ArrayFromAsyncArrayLikeValueFulfilled,
        state,
    );
    let on_rejected =
        array_from_async_reaction(env.realm(), NativeFunction::ArrayFromAsyncRejected, state);
    crate::promise::perform_await(value, on_fulfilled, on_rejected, env);
}

pub(crate) fn native_array_from_async_array_like_value_fulfilled(
    function: &Function,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let state = array_from_async_state(function)?;
    let value = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    let mapping_info = {
        let borrow = state.borrow();
        borrow
            .mapping
            .clone()
            .map(|mapping| (mapping, borrow.this_arg.clone(), borrow.index))
    };
    if let Some((mapping, this_arg, index)) = mapping_info {
        let mapped = call_function(
            mapping,
            this_arg,
            vec![value, Value::number(index as f64)],
            env,
            false,
        );
        match mapped {
            Ok(mapped) => {
                let on_fulfilled = array_from_async_reaction(
                    env.realm(),
                    NativeFunction::ArrayFromAsyncArrayLikeMappedFulfilled,
                    &state,
                );
                let on_rejected = array_from_async_reaction(
                    env.realm(),
                    NativeFunction::ArrayFromAsyncRejected,
                    &state,
                );
                crate::promise::perform_await(mapped, on_fulfilled, on_rejected, env);
            }
            Err(error) => array_from_async_reject_error(&state, error, env),
        }
        return Ok(Value::undefined());
    }
    array_from_async_store_and_continue_array_like(&state, value, env);
    Ok(Value::undefined())
}

pub(crate) fn native_array_from_async_array_like_mapped_fulfilled(
    function: &Function,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let state = array_from_async_state(function)?;
    let value = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    array_from_async_store_and_continue_array_like(&state, value, env);
    Ok(Value::undefined())
}

fn array_from_async_store_and_continue_array_like(
    state: &ArrayFromAsyncStateRef,
    value: Value,
    env: &mut crate::context::Context<'_>,
) {
    if array_from_async_store(state, value, env) {
        state.borrow_mut().index += 1;
        array_from_async_continue_array_like(state, env);
    }
}

fn array_from_async_continue_iterator(
    state: &ArrayFromAsyncStateRef,
    env: &mut crate::context::Context<'_>,
) {
    let (iterator, next) = {
        let borrow = state.borrow();
        match &borrow.source {
            ArrayFromAsyncSource::Iterator { iterator, next } => (iterator.clone(), next.clone()),
            _ => {
                drop(borrow);
                array_from_async_reject_message(
                    state,
                    "TypeError: Array.fromAsync state is invalid",
                    env,
                );
                return;
            }
        }
    };
    let step = match call_function(next, iterator, Vec::new(), env, false) {
        Ok(step) => step,
        Err(error) => {
            array_from_async_reject_error(state, error, env);
            return;
        }
    };
    let on_fulfilled = array_from_async_reaction(
        env.realm(),
        NativeFunction::ArrayFromAsyncIteratorStepFulfilled,
        state,
    );
    let on_rejected = array_from_async_reaction(
        env.realm(),
        NativeFunction::ArrayFromAsyncIteratorRejected,
        state,
    );
    crate::promise::perform_await(step, on_fulfilled, on_rejected, env);
}

pub(crate) fn native_array_from_async_iterator_step_fulfilled(
    function: &Function,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let state = array_from_async_state(function)?;
    let step = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    if !is_iterator_result_object(&step) {
        array_from_async_close_and_reject_message(
            &state,
            "TypeError: Array.fromAsync iterator result is not an object",
            env,
        );
        return Ok(Value::undefined());
    }
    if is_truthy(&property_value(step.clone(), "done", env)?) {
        let index = state.borrow().index;
        array_from_async_finish(&state, index, env);
        return Ok(Value::undefined());
    }
    let value = property_value(step, "value", env)?;
    let mapping_info = {
        let borrow = state.borrow();
        borrow
            .mapping
            .clone()
            .map(|mapping| (mapping, borrow.this_arg.clone(), borrow.index))
    };
    if let Some((mapping, this_arg, index)) = mapping_info {
        let mapped = call_function(
            mapping,
            this_arg,
            vec![value, Value::number(index as f64)],
            env,
            false,
        );
        match mapped {
            Ok(mapped) => {
                let on_fulfilled = array_from_async_reaction(
                    env.realm(),
                    NativeFunction::ArrayFromAsyncIteratorMappedFulfilled,
                    &state,
                );
                let on_rejected = array_from_async_reaction(
                    env.realm(),
                    NativeFunction::ArrayFromAsyncIteratorRejected,
                    &state,
                );
                crate::promise::perform_await(mapped, on_fulfilled, on_rejected, env);
            }
            Err(error) => array_from_async_close_and_reject_error(&state, error, env),
        }
        return Ok(Value::undefined());
    }
    array_from_async_store_and_continue_iterator(&state, value, env);
    Ok(Value::undefined())
}

pub(crate) fn native_array_from_async_iterator_mapped_fulfilled(
    function: &Function,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let state = array_from_async_state(function)?;
    let value = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    array_from_async_store_and_continue_iterator(&state, value, env);
    Ok(Value::undefined())
}

pub(crate) fn native_array_from_async_iterator_rejected(
    function: &Function,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let state = array_from_async_state(function)?;
    let reason = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    array_from_async_close_iterator(&state, env);
    array_from_async_reject_value(&state, reason, env);
    Ok(Value::undefined())
}

fn array_from_async_store_and_continue_iterator(
    state: &ArrayFromAsyncStateRef,
    value: Value,
    env: &mut crate::context::Context<'_>,
) {
    if array_from_async_store(state, value, env) {
        state.borrow_mut().index += 1;
        array_from_async_continue_iterator(state, env);
    }
}

pub(crate) fn native_array_from_async_rejected(
    function: &Function,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let state = array_from_async_state(function)?;
    let reason = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    array_from_async_reject_value(&state, reason, env);
    Ok(Value::undefined())
}

fn array_from_async_finish(
    state: &ArrayFromAsyncStateRef,
    length: usize,
    env: &mut crate::context::Context<'_>,
) {
    let target = state.borrow().target.clone();
    let Some(target) = target else {
        array_from_async_reject_message(state, "TypeError: Array.fromAsync state is invalid", env);
        return;
    };
    match set_array_from_length(target.clone(), length, env) {
        Ok(()) => array_from_async_resolve_value(state, target, env),
        Err(error) => array_from_async_reject_error(state, error, env),
    }
}

fn array_from_async_store(
    state: &ArrayFromAsyncStateRef,
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> bool {
    let (target, index, is_iterator) = {
        let borrow = state.borrow();
        (
            borrow.target.clone(),
            borrow.index,
            matches!(borrow.source, ArrayFromAsyncSource::Iterator { .. }),
        )
    };
    let Some(target) = target else {
        array_from_async_reject_message(state, "TypeError: Array.fromAsync state is invalid", env);
        return false;
    };
    match create_data_property_or_throw(target, index, value, env) {
        Ok(()) => true,
        Err(error) => {
            if is_iterator {
                array_from_async_close_and_reject_error(state, error, env);
            } else {
                array_from_async_reject_error(state, error, env);
            }
            false
        }
    }
}

fn array_from_async_close_and_reject_message(
    state: &ArrayFromAsyncStateRef,
    message: &str,
    env: &mut crate::context::Context<'_>,
) {
    array_from_async_close_iterator(state, env);
    array_from_async_reject_message(state, message, env);
}

fn array_from_async_close_and_reject_error(
    state: &ArrayFromAsyncStateRef,
    error: RuntimeError,
    env: &mut crate::context::Context<'_>,
) {
    array_from_async_close_iterator(state, env);
    array_from_async_reject_error(state, error, env);
}

fn array_from_async_close_iterator(
    state: &ArrayFromAsyncStateRef,
    env: &mut crate::context::Context<'_>,
) {
    let iterator = match &state.borrow().source {
        ArrayFromAsyncSource::Iterator { iterator, .. } => Some(iterator.clone()),
        _ => None,
    };
    let Some(iterator) = iterator else {
        return;
    };
    let Ok(return_method) = property_value(iterator.clone(), "return", env) else {
        return;
    };
    if matches!(return_method.view(), crate::ValueView::Function(_)) {
        let _ = call_function(return_method, iterator, Vec::new(), env, false);
    }
}

fn array_from_async_resolve_value(
    state: &ArrayFromAsyncStateRef,
    value: Value,
    env: &mut crate::context::Context<'_>,
) {
    let capability = state.borrow().capability.clone();
    crate::promise::resolve_promise_capability(&capability, value, env);
}

fn array_from_async_reject_error(
    state: &ArrayFromAsyncStateRef,
    error: RuntimeError,
    env: &mut crate::context::Context<'_>,
) {
    let reason = match error.thrown {
        Some(value) => *value,
        None => crate::error::runtime_error_to_value(error, env),
    };
    array_from_async_reject_value(state, reason, env);
}

fn array_from_async_reject_message(
    state: &ArrayFromAsyncStateRef,
    message: &str,
    env: &mut crate::context::Context<'_>,
) {
    let reason = crate::error::runtime_error_to_value(
        RuntimeError {
            thrown: None,
            message: message.to_owned(),
        },
        env,
    );
    array_from_async_reject_value(state, reason, env);
}

fn array_from_async_reject_value(
    state: &ArrayFromAsyncStateRef,
    reason: Value,
    env: &mut crate::context::Context<'_>,
) {
    let capability = state.borrow().capability.clone();
    crate::promise::reject_promise_capability(&capability, reason, env);
}

fn array_from_async_reaction(
    realm: &crate::function::Realm,
    native: NativeFunction,
    state: &ArrayFromAsyncStateRef,
) -> Value {
    let mut function = Function::new_native(None, 1, native, false, realm);
    function.set_native_captures(NativeCaptures::ArrayFromAsync(state.clone()));
    Value::function(function)
}

fn array_from_async_state(function: &Function) -> Result<ArrayFromAsyncStateRef, RuntimeError> {
    match function.native_captures() {
        NativeCaptures::ArrayFromAsync(state) => Ok(state.clone()),
        _ => Err(RuntimeError {
            thrown: None,
            message: "TypeError: Array.fromAsync reaction state is missing".to_owned(),
        }),
    }
}

fn promise_constructor(env: &crate::context::Context<'_>) -> Result<Value, RuntimeError> {
    env.realm()
        .intrinsic_constructor(crate::context::IntrinsicConstructor::Promise)
        .map(Value::function)
        .ok_or_else(|| RuntimeError {
            thrown: None,
            message: "TypeError: Promise constructor is unavailable".to_owned(),
        })
}

fn array_from_constructor(value: Value) -> Option<Value> {
    crate::ensure_constructor(&value).is_ok().then_some(value)
}

fn create_data_property_or_throw(
    target: Value,
    index: usize,
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<(), RuntimeError> {
    if let crate::ValueView::Array(elements) = target.view()
        && elements.dense_data_property_eligible(index)
    {
        if elements.set(index, value) {
            return Ok(());
        }
        return Err(create_data_property_error());
    }
    let key = PropertyKey::from(index.to_string());
    let descriptor = PropertyDescriptor::data(value, true, true, true);
    if define_property_descriptor_on_value_key(target, key, descriptor, env)? {
        Ok(())
    } else {
        Err(create_data_property_error())
    }
}

fn create_data_property_error() -> RuntimeError {
    RuntimeError {
        thrown: None,
        message: "TypeError: Array.from cannot create result property".to_owned(),
    }
}

fn map_array_like_values(
    items: Value,
    mapping: Option<&Value>,
    this_arg: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Vec<Value>, RuntimeError> {
    let values = array_like_values_with_env(items, "Array.from", env)?;
    map_array_from_values(values, mapping, this_arg, env)
}

fn map_array_from_values(
    values: Vec<Value>,
    mapping: Option<&Value>,
    this_arg: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Vec<Value>, RuntimeError> {
    let mut result = Vec::with_capacity(values.len());
    for (index, value) in values.into_iter().enumerate() {
        result.push(array_from_mapped_value(
            value,
            index,
            mapping,
            this_arg.clone(),
            env,
        )?);
    }
    Ok(result)
}

fn array_from_iterable_result(
    items: Value,
    iterator_method: Value,
    mapping: Option<&Value>,
    this_arg: Value,
    constructor: Option<Value>,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let target = match constructor {
        Some(constructor) => construct_function(constructor.clone(), constructor, Vec::new(), env)?,
        None => Value::array(ArrayRef::new(env.realm(), Vec::new())),
    };
    let iterator = call_function(iterator_method, items, Vec::new(), env, false)?;
    let next = property_value(iterator.clone(), "next", env)?;
    if !matches!(next.view(), crate::ValueView::Function(_)) {
        return Err(RuntimeError {
            thrown: None,
            message: "Array.from iterator next method is not callable".to_owned(),
        });
    }

    let mut index = 0usize;
    loop {
        let step = call_function(next.clone(), iterator.clone(), Vec::new(), env, false)?;
        if !is_iterator_result_object(&step) {
            return Err(RuntimeError {
                thrown: None,
                message: "Array.from iterator result is not an object".to_owned(),
            });
        }
        if is_truthy(&property_value(step.clone(), "done", env)?) {
            set_array_from_length(target.clone(), index, env)?;
            break;
        }
        let value = property_value(step, "value", env)?;
        let value = match array_from_mapped_value(value, index, mapping, this_arg.clone(), env) {
            Ok(value) => value,
            Err(error) => {
                let _ = close_array_from_iterator(iterator, env);
                return Err(error);
            }
        };
        if let Err(error) = create_data_property_or_throw(target.clone(), index, value, env) {
            let _ = close_array_from_iterator(iterator, env);
            return Err(error);
        }
        index += 1;
    }
    Ok(target)
}

fn close_array_from_iterator(
    iterator: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<(), RuntimeError> {
    match (property_value(iterator.clone(), "return", env)?).into_owned() {
        crate::ValueOwned::Undefined | crate::ValueOwned::Null => Ok(()),
        return_method @ crate::ValueOwned::Function(_) => {
            let return_method = return_method.into_value();
            let result = call_function(return_method, iterator, Vec::new(), env, false)?;
            if is_iterator_result_object(&result) {
                Ok(())
            } else {
                Err(RuntimeError {
                    thrown: None,
                    message: "Array.from iterator return result is not an object".to_owned(),
                })
            }
        }
        _ => Err(RuntimeError {
            thrown: None,
            message: "Array.from iterator return method is not callable".to_owned(),
        }),
    }
}

fn set_array_from_length(
    target: Value,
    length: usize,
    env: &mut crate::context::Context<'_>,
) -> Result<(), RuntimeError> {
    if let crate::ValueView::Array(elements) = (target).view() {
        if define_array_length_value(elements, Value::number(length as f64), env)? {
            return Ok(());
        }
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: Array.from cannot set result length".to_owned(),
        });
    }

    let key = PropertyKey::from("length");
    let value = Value::number(length as f64);
    if ordinary_set(target.clone(), &key, value, target, env)? {
        Ok(())
    } else {
        Err(RuntimeError {
            thrown: None,
            message: "TypeError: Array.from cannot set result length".to_owned(),
        })
    }
}

fn array_from_mapped_value(
    value: Value,
    index: usize,
    mapping: Option<&Value>,
    this_arg: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    if let Some(callback) = mapping {
        call_function(
            callback.clone(),
            this_arg,
            vec![value, Value::number(index as f64)],
            env,
            false,
        )
    } else {
        Ok(value)
    }
}

fn is_iterator_result_object(value: &Value) -> bool {
    matches!(
        value.view(),
        crate::ValueView::Object(_)
            | crate::ValueView::Array(_)
            | crate::ValueView::Function(_)
            | crate::ValueView::Map(_)
            | crate::ValueView::Set(_)
    )
}

pub(crate) fn native_array_of(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let length = argument_values.len();
    if is_native_array_constructor(Some(&this_value), env)
        || crate::ensure_constructor(&this_value).is_err()
    {
        return Ok(Value::array(ArrayRef::new(
            env.realm(),
            argument_values.to_vec(),
        )));
    }
    let result = construct_function(
        this_value.clone(),
        this_value,
        vec![Value::number(length as f64)],
        env,
    )?;
    for (index, value) in argument_values.iter().enumerate() {
        create_array_of_data_property(&result, index, value.clone(), env)?;
    }
    set_array_of_length(&result, Value::number(length as f64), env)?;
    Ok(result)
}

fn create_array_of_data_property(
    target: &Value,
    index: usize,
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<(), RuntimeError> {
    if let crate::ValueView::Array(elements) = target.view()
        && elements.dense_data_property_eligible(index)
    {
        if elements.set(index, value) {
            return Ok(());
        }
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: cannot create array property".to_owned(),
        });
    }
    let key = PropertyKey::from(index.to_string());
    let descriptor = PropertyDescriptor::data(value, true, true, true);
    if define_property_descriptor_on_value_key(target.clone(), key, descriptor, env)? {
        Ok(())
    } else {
        Err(RuntimeError {
            thrown: None,
            message: "TypeError: cannot create array property".to_owned(),
        })
    }
}

fn set_array_of_length(
    target: &Value,
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<(), RuntimeError> {
    match target.view() {
        crate::ValueView::Object(object) => set_object_array_of_length(
            target,
            object.own_property("length"),
            value,
            |property| {
                object.define_property("length".to_owned(), property);
            },
            env,
        ),
        crate::ValueView::Function(function) => set_object_array_of_length(
            target,
            function.own_property("length"),
            value,
            |property| {
                function.define_property("length".to_owned(), property);
            },
            env,
        ),
        crate::ValueView::Map(map) => {
            let object = map.object();
            set_object_array_of_length(
                target,
                object.own_property("length"),
                value,
                |property| {
                    object.define_property("length".to_owned(), property);
                },
                env,
            )
        }
        crate::ValueView::Set(set) => {
            let object = set.object();
            set_object_array_of_length(
                target,
                object.own_property("length"),
                value,
                |property| {
                    object.define_property("length".to_owned(), property);
                },
                env,
            )
        }
        crate::ValueView::Array(_) => Ok(()),
        _ => Err(RuntimeError {
            thrown: None,
            message: "TypeError: cannot set array length".to_owned(),
        }),
    }
}

fn set_object_array_of_length(
    target: &Value,
    existing: Option<Property>,
    value: Value,
    define: impl FnOnce(Property),
    env: &mut crate::context::Context<'_>,
) -> Result<(), RuntimeError> {
    if let Some(existing) = existing {
        if existing.is_accessor() {
            let (_, setter) = existing
                .into_accessor_parts()
                .expect("accessor properties have accessor state");
            let Some(setter) = setter else {
                return Err(RuntimeError {
                    thrown: None,
                    message: "TypeError: length property has no setter".to_owned(),
                });
            };
            call_function(setter, target.clone(), vec![value], env, false)?;
            return Ok(());
        }
        if !existing.writable {
            return Err(RuntimeError {
                thrown: None,
                message: "TypeError: length property is not writable".to_owned(),
            });
        }
        define(Property::data(
            value,
            existing.enumerable,
            existing.writable,
            existing.configurable,
        ));
        return Ok(());
    }
    define(Property::data(value, false, true, true));
    Ok(())
}
