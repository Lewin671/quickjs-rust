//! `Iterator.from(O)` (27.1.3.1) and the `%WrapForValidIteratorPrototype%`
//! wrapper it returns for foreign iterators.
//!
//! `Iterator.from` accepts a string or an object. When the obtained iterator
//! already inherits `%Iterator.prototype%` it is returned directly; otherwise
//! it is wrapped so the helper methods become available. The wrapper's
//! `next`/`return` forward to the underlying iterator record.

use std::collections::HashMap;

use crate::{
    NativeFunction, ObjectRef, Property, PropertyKey, RuntimeError, Value, call_function,
    object_prototype, property_value, property_value_key, symbol, value::WrapForValidIteratorSlots,
};

/// `Iterator.from(O)`.
pub(super) fn native_iterator_from(
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let object = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());

    // GetIteratorFlattenable(O, iterate-string-primitives): a string is iterated
    // through its own `Symbol.iterator`; a primitive other than a string is
    // rejected; an object is resolved through `Symbol.iterator` or, when the
    // method is null/undefined, treated as the iterator object itself.
    let iterator = iterator_flattenable(object, env)?;

    // If the iterator already inherits %Iterator.prototype%, return it as-is.
    if iterator_inherits_iterator_prototype(&iterator, env)? {
        return Ok(iterator);
    }

    // Otherwise wrap it so the helpers apply.
    let next = property_value(iterator.clone(), "next", env)?;
    let wrapper =
        ObjectRef::with_prototype(HashMap::new(), wrap_prototype(env), env.realm().atoms());
    wrapper.set_wrap_for_valid_iterator_slots(WrapForValidIteratorSlots { iterator, next });
    Ok(Value::object(wrapper))
}

/// GetIteratorFlattenable for `Iterator.from`: a string primitive is iterated;
/// any other primitive is a TypeError; objects go through GetIterator(sync).
fn iterator_flattenable(
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    match (value).view() {
        crate::ValueView::String(_) => crate::bytecode::sync_iterator_for_value(value, env),
        crate::ValueView::Object(object) if symbol::is_symbol_primitive(object) => {
            Err(RuntimeError {
                thrown: None,
                message: "TypeError: Iterator.from called on a non-iterable primitive".to_owned(),
            })
        }
        crate::ValueView::Object(_)
        | crate::ValueView::Array(_)
        | crate::ValueView::Function(_)
        | crate::ValueView::Map(_)
        | crate::ValueView::Set(_)
        | crate::ValueView::Proxy(_) => {
            let Some(iterator_symbol) = symbol::iterator_symbol(env) else {
                return Err(RuntimeError {
                    thrown: None,
                    message: "iterator symbol is unavailable".to_owned(),
                });
            };
            let method =
                property_value_key(value.clone(), &PropertyKey::Symbol(iterator_symbol), env)?;
            if matches!(
                method.view(),
                crate::ValueView::Undefined | crate::ValueView::Null
            ) {
                return Ok(value);
            }
            if !matches!(method.view(), crate::ValueView::Function(_)) {
                return Err(RuntimeError {
                    thrown: None,
                    message: "TypeError: value is not iterable".to_owned(),
                });
            }
            let iterator = call_function(method, value, Vec::new(), env, false)?;
            if !is_object_value(&iterator) {
                return Err(RuntimeError {
                    thrown: None,
                    message: "TypeError: iterator method must return an object".to_owned(),
                });
            }
            Ok(iterator)
        }
        _ => Err(RuntimeError {
            thrown: None,
            message: "TypeError: Iterator.from called on a non-iterable primitive".to_owned(),
        }),
    }
}

fn is_object_value(value: &Value) -> bool {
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

/// `OrdinaryHasInstance(%Iterator%, iterator)`: walks the iterator's prototype
/// chain looking for `%Iterator.prototype%`.
fn iterator_inherits_iterator_prototype(
    iterator: &Value,
    env: &mut crate::context::Context<'_>,
) -> Result<bool, RuntimeError> {
    let Some(target) = super::iterator_prototype(env) else {
        return Ok(false);
    };
    let mut current =
        crate::object::native_object_get_prototype_of(std::slice::from_ref(iterator), env)?;
    loop {
        if matches!((current).view(), crate::ValueView::Object(object) if object.ptr_eq(&target)) {
            return Ok(true);
        }
        if matches!((current).view(), crate::ValueView::Null) {
            return Ok(false);
        }
        current =
            crate::object::native_object_get_prototype_of(std::slice::from_ref(&current), env)?;
    }
}

/// `%WrapForValidIteratorPrototype%`, recorded on the realm under
/// `RealmPrototypeIntrinsic::WrapForValidIterator`. It inherits
/// `%Iterator.prototype%` and forwards `next`/`return` to the wrapped iterator
/// record.
pub(super) fn build_wrap_prototype(
    env: &crate::context::Context<'_>,
    iterator_prototype: &ObjectRef,
) -> ObjectRef {
    let _ = env;
    let prototype = ObjectRef::with_prototype(
        HashMap::new(),
        Some(iterator_prototype.clone()),
        env.realm().atoms(),
    );
    prototype.define_non_enumerable(
        "next".to_owned(),
        Value::function(crate::Function::new_native(
            Some("next"),
            0,
            NativeFunction::WrapForValidIteratorPrototypeNext,
            false,
            env.realm(),
        )),
    );
    prototype.define_non_enumerable(
        "return".to_owned(),
        Value::function(crate::Function::new_native(
            Some("return"),
            0,
            NativeFunction::WrapForValidIteratorPrototypeReturn,
            false,
            env.realm(),
        )),
    );
    prototype
}

fn wrap_prototype(env: &crate::context::Context<'_>) -> Option<ObjectRef> {
    env.realm()
        .realm_prototype(crate::context::RealmPrototypeIntrinsic::WrapForValidIterator)
}

/// `%WrapForValidIteratorPrototype%.next`: forwards to the wrapped iterator's
/// `next` method with no arguments.
pub(super) fn native_wrap_next(
    this_value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let crate::ValueView::Object(wrapper) = (this_value).view() else {
        return Err(not_a_wrapper());
    };
    let Some(slots) = wrapper.wrap_for_valid_iterator_slots() else {
        return Err(not_a_wrapper());
    };
    call_function(slots.next, slots.iterator, Vec::new(), env, false)
}

/// `%WrapForValidIteratorPrototype%.return`: calls the wrapped iterator's
/// `return` method if present, otherwise returns a done result object.
pub(super) fn native_wrap_return(
    this_value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let crate::ValueView::Object(wrapper) = (this_value).view() else {
        return Err(not_a_wrapper());
    };
    let Some(slots) = wrapper.wrap_for_valid_iterator_slots() else {
        return Err(not_a_wrapper());
    };
    let return_method = property_value(slots.iterator.clone(), "return", env)?;
    if matches!(
        return_method.view(),
        crate::ValueView::Null | crate::ValueView::Undefined
    ) {
        return Ok(done_result(env));
    }
    if !matches!(return_method.view(), crate::ValueView::Function(_)) {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: iterator return is not a function".to_owned(),
        });
    }
    call_function(return_method, slots.iterator, Vec::new(), env, false)
}

fn done_result(env: &crate::context::Context<'_>) -> Value {
    let object =
        ObjectRef::with_prototype(HashMap::new(), object_prototype(env), env.realm().atoms());
    object.define_property("value".to_owned(), Property::enumerable(Value::undefined()));
    object.define_property(
        "done".to_owned(),
        Property::enumerable(Value::boolean(true)),
    );
    Value::object(object)
}

fn not_a_wrapper() -> RuntimeError {
    RuntimeError {
        thrown: None,
        message: "TypeError: method called on a non-wrapper object".to_owned(),
    }
}
