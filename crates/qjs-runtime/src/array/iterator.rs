use std::collections::HashMap;

use crate::{
    ArrayRef, ObjectRef, RuntimeError, Value,
    function::NativeFunction,
    property_value, to_length_with_env,
    value::{ArrayIteratorKind, ArrayIteratorSlots},
};

use super::array_like::array_like_receiver;

pub(crate) fn array_iterator_next_is_native(env: &crate::context::Context<'_>) -> bool {
    let Some(prototype) = crate::iterator::builtin_iterator_prototype(
        env,
        crate::iterator::BuiltinIteratorKind::Array,
    ) else {
        return false;
    };
    let Some(property) = prototype.own_property("next") else {
        return false;
    };
    if property.is_accessor() {
        return false;
    }
    matches!(
        property.value.view(),
        crate::ValueView::Function(function)
            if function.native_kind() == Some(NativeFunction::ArrayIteratorPrototypeNext)
    )
}

pub(crate) fn array_iterator_return_is_absent(env: &crate::context::Context<'_>) -> bool {
    let Some(mut current) = crate::iterator::builtin_iterator_prototype(
        env,
        crate::iterator::BuiltinIteratorKind::Array,
    ) else {
        return false;
    };
    let mut hops = 0usize;
    loop {
        if current.own_property("return").is_some() {
            return false;
        }
        hops += 1;
        if hops > 32 {
            return false;
        }
        match current.prototype_slot() {
            None => return true,
            Some(crate::Prototype::Object(next)) => current = next,
            Some(_) => return false,
        }
    }
}

pub(crate) fn array_iterator_values_from_receiver(
    receiver: Value,
    env: &mut crate::context::Context<'_>,
) -> Value {
    array_iterator_from_receiver(receiver, env, ArrayIteratorKind::Value)
}

pub(crate) fn native_array_prototype_entries(
    this_value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    array_iterator(
        this_value,
        env,
        "Array.prototype.entries",
        ArrayIteratorKind::KeyValue,
    )
}

pub(crate) fn native_array_prototype_keys(
    this_value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    array_iterator(
        this_value,
        env,
        "Array.prototype.keys",
        ArrayIteratorKind::Key,
    )
}

pub(crate) fn native_array_prototype_values(
    this_value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    array_iterator(
        this_value,
        env,
        "Array.prototype.values",
        ArrayIteratorKind::Value,
    )
}

pub(crate) fn array_key_iterator(receiver: Value, env: &mut crate::context::Context<'_>) -> Value {
    array_iterator_from_receiver(receiver, env, ArrayIteratorKind::Key)
}

pub(crate) fn array_value_iterator(
    receiver: Value,
    env: &mut crate::context::Context<'_>,
) -> Value {
    array_iterator_from_receiver(receiver, env, ArrayIteratorKind::Value)
}

pub(crate) fn array_key_value_iterator(
    receiver: Value,
    env: &mut crate::context::Context<'_>,
) -> Value {
    array_iterator_from_receiver(receiver, env, ArrayIteratorKind::KeyValue)
}

fn array_iterator(
    this_value: Value,
    env: &mut crate::context::Context<'_>,
    context: &str,
    kind: ArrayIteratorKind,
) -> Result<Value, RuntimeError> {
    let receiver = match this_value.into_owned() {
        crate::ValueOwned::Null | crate::ValueOwned::Undefined => {
            return Err(RuntimeError {
                thrown: None,
                message: format!("{context} called on null or undefined"),
            });
        }
        value => {
            let value = value.into_value();
            array_like_receiver(value, env)
        }
    };
    Ok(array_iterator_from_receiver(receiver, env, kind))
}

fn array_iterator_from_receiver(
    receiver: Value,
    env: &mut crate::context::Context<'_>,
    kind: ArrayIteratorKind,
) -> Value {
    // `%ArrayIteratorPrototype%` inherits `%Iterator.prototype%`, so the
    // instance gets `next`, `Symbol.iterator`, and the iterator helpers through
    // the chain rather than per-instance own properties.
    let prototype = crate::iterator::builtin_iterator_prototype(
        env,
        crate::iterator::BuiltinIteratorKind::Array,
    );
    let iterator = ObjectRef::with_prototype(HashMap::new(), prototype, env.realm().atoms());
    iterator.set_array_iterator_slots(ArrayIteratorSlots {
        target: receiver,
        next_index: 0,
        done: false,
        kind,
    });
    Value::object(iterator)
}

pub(crate) fn native_array_iterator_next(
    this_value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let crate::ValueOwned::Object(iterator) = this_value.into_owned() else {
        return Err(RuntimeError {
            thrown: None,
            message: "Array iterator next called on non-object".to_owned(),
        });
    };
    let Some(slots) = iterator.array_iterator_slots() else {
        return Err(RuntimeError {
            thrown: None,
            message: "Array iterator is missing internal state".to_owned(),
        });
    };
    if slots.done {
        return Ok(iterator_result(
            Value::undefined(),
            true,
            env.realm().atoms(),
        ));
    }

    // Fast dense-array and TypedArray element access: avoids string-keyed
    // `"length"` and generic property lookups when direct dense storage
    // answers the spec steps identically.
    if let crate::ValueView::Array(array) = slots.target.view() {
        let length = array.len();
        if slots.next_index >= length {
            iterator.update_array_iterator_slots(|state| state.done = true);
            return Ok(iterator_result(
                Value::undefined(),
                true,
                env.realm().atoms(),
            ));
        }
        let index = slots.next_index;
        iterator.update_array_iterator_slots(|state| state.next_index = index + 1);
        let key = Value::number(index as f64);
        let value = match slots.kind {
            ArrayIteratorKind::Key => key,
            ArrayIteratorKind::Value => match array.direct_dense_index_fast(index) {
                Some(v) => v,
                None => crate::property::property_index_value(slots.target, index, env)?,
            },
            ArrayIteratorKind::KeyValue => {
                let v = match array.direct_dense_index_fast(index) {
                    Some(v) => v,
                    None => crate::property::property_index_value(slots.target, index, env)?,
                };
                Value::array(ArrayRef::new(env.realm(), vec![key, v]))
            }
        };
        return Ok(iterator_result(value, false, env.realm().atoms()));
    }

    if let crate::ValueView::Object(object) = (slots.target).view()
        && crate::typed_array::is_typed_array_object(object)
    {
        if crate::typed_array::typed_array_buffer_detached(object) {
            return Err(crate::array_buffer::detached_error());
        }
        if crate::typed_array::typed_array_is_out_of_bounds(object) {
            return Err(RuntimeError {
                thrown: None,
                message: "TypeError: Array iterator next on out-of-bounds TypedArray".to_owned(),
            });
        }
        let length = crate::typed_array::typed_array_length(object);
        if slots.next_index >= length {
            iterator.update_array_iterator_slots(|state| state.done = true);
            return Ok(iterator_result(
                Value::undefined(),
                true,
                env.realm().atoms(),
            ));
        }
        let index = slots.next_index;
        iterator.update_array_iterator_slots(|state| state.next_index = index + 1);
        let key = Value::number(index as f64);
        let value = match slots.kind {
            ArrayIteratorKind::Key => key,
            ArrayIteratorKind::Value => crate::typed_array::integer_indexed_value(object, index),
            ArrayIteratorKind::KeyValue => {
                let v = crate::typed_array::integer_indexed_value(object, index);
                Value::array(ArrayRef::new(env.realm(), vec![key, v]))
            }
        };
        return Ok(iterator_result(value, false, env.realm().atoms()));
    }
    let length = to_length_with_env(property_value(slots.target.clone(), "length", env)?, env)?;
    if slots.next_index >= length {
        iterator.update_array_iterator_slots(|state| state.done = true);
        return Ok(iterator_result(
            Value::undefined(),
            true,
            env.realm().atoms(),
        ));
    }

    let index = slots.next_index;
    iterator.update_array_iterator_slots(|state| state.next_index = index + 1);
    let key = Value::number(index as f64);
    let value = match slots.kind {
        ArrayIteratorKind::Key => key,
        ArrayIteratorKind::Value => {
            crate::property::property_index_value(slots.target, index, env)?
        }
        ArrayIteratorKind::KeyValue => {
            let value = crate::property::property_index_value(slots.target, index, env)?;
            Value::array(ArrayRef::new(env.realm(), vec![key, value]))
        }
    };
    Ok(iterator_result(value, false, env.realm().atoms()))
}

fn iterator_result(value: Value, done: bool, domain: &crate::property::atom::AtomDomain) -> Value {
    let properties = vec![
        ("value".to_owned(), value),
        ("done".to_owned(), Value::boolean(done)),
    ];
    Value::object(ObjectRef::new_ordered(properties, domain))
}
