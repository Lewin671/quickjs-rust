use std::collections::HashMap;

use crate::{
    Function, ObjectRef, PropertyKey, RuntimeError, Value, function_prototype, string, symbol,
};

use super::descriptor::native_object_define_properties;
use super::enumeration::enumerable_property_entries_with_symbols;

pub(crate) fn native_object_assign(
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let target = match argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined())
        .into_owned()
    {
        crate::ValueOwned::Object(object) if symbol::is_symbol_primitive(&object) => {
            symbol::boxed_symbol(&object, env)
        }
        value @ (crate::ValueOwned::Array(_)
        | crate::ValueOwned::Object(_)
        | crate::ValueOwned::Function(_)
        | crate::ValueOwned::Map(_)
        | crate::ValueOwned::Set(_)
        | crate::ValueOwned::Proxy(_)) => value.into_value(),
        crate::ValueOwned::Null | crate::ValueOwned::Undefined => {
            return Err(RuntimeError {
                thrown: None,
                message: "Object.assign target must not be null or undefined".to_owned(),
            });
        }
        value @ (crate::ValueOwned::String(_)
        | crate::ValueOwned::Number(_)
        | crate::ValueOwned::BigInt(_)
        | crate::ValueOwned::Boolean(_)) => {
            let value = value.into_value();
            boxed_primitive(value, env).expect("primitive value should box")
        }
    };

    for source in argument_values.iter().skip(1).cloned() {
        if matches!(
            source.view(),
            crate::ValueView::Null | crate::ValueView::Undefined
        ) {
            continue;
        }
        for (key, value) in enumerable_property_entries_with_symbols(source, env)? {
            assign_property(target.clone(), key, value, env)?;
        }
    }
    Ok(target)
}

pub(crate) fn native_object(
    function: &Function,
    this_value: Value,
    argument_values: &[Value],
    is_construct: bool,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    // Object([value]) step 1: when NewTarget is neither undefined nor the active
    // Object constructor, return OrdinaryCreateFromConstructor(NewTarget,
    // "%Object.prototype%") and ignore `value`.
    if is_construct
        && let Some(new_target) = env.new_target()
        && !matches!(new_target.view(), crate::ValueView::Function(target) if target.ptr_eq(function))
    {
        return match this_value.into_owned() {
            crate::ValueOwned::Object(o) => Ok(Value::object(o)),
            _ => Ok(Value::object(ObjectRef::with_prototype_slot(
                HashMap::new(),
                crate::native_construct_prototype_slot(function, env)?,
                env.realm().atoms(),
            ))),
        };
    }
    match argument_values.first().as_ref().map(|v| v.view()) {
        Some(crate::ValueView::Object(object)) if symbol::is_symbol_primitive(object) => {
            Ok(symbol::boxed_symbol(object, env))
        }
        Some(
            crate::ValueView::Array(_)
            | crate::ValueView::Function(_)
            | crate::ValueView::Map(_)
            | crate::ValueView::Set(_)
            | crate::ValueView::Object(_)
            | crate::ValueView::Proxy(_),
        ) => Ok(argument_values[0].clone()),
        Some(crate::ValueView::Boolean(value)) => Ok(boxed_boolean(value, env)),
        Some(crate::ValueView::BigInt(value)) => Ok(boxed_bigint(value.as_ref().clone(), env)),
        Some(crate::ValueView::Number(value)) => Ok(boxed_number(value, env)),
        Some(crate::ValueView::String(value)) => Ok(boxed_string(value, env)),
        _ => Ok(Value::object(ObjectRef::with_prototype(
            HashMap::new(),
            env.realm()
                .object_prototype()
                .or_else(|| function_prototype(function)),
            env.realm().atoms(),
        ))),
    }
}

pub(crate) fn boxed_primitive(value: Value, env: &crate::context::Context<'_>) -> Option<Value> {
    match value.into_owned() {
        crate::ValueOwned::Boolean(value) => Some(boxed_boolean(value, env)),
        crate::ValueOwned::BigInt(value) => Some(boxed_bigint(value.unwrap_or_clone(), env)),
        crate::ValueOwned::Number(value) => Some(boxed_number(value, env)),
        crate::ValueOwned::String(value) => Some(boxed_string(&value, env)),
        crate::ValueOwned::Object(object) if symbol::is_symbol_primitive(&object) => {
            Some(symbol::boxed_symbol(&object, env))
        }
        _ => None,
    }
}

fn boxed_bigint(value: num_bigint::BigInt, env: &crate::context::Context<'_>) -> Value {
    let object = ObjectRef::with_prototype(
        HashMap::new(),
        constructor_prototype("BigInt", env),
        env.realm().atoms(),
    );
    object.set_bigint_data(crate::value::BigIntRef::new(value));
    Value::object(object)
}

fn boxed_boolean(value: bool, env: &crate::context::Context<'_>) -> Value {
    let object = ObjectRef::with_prototype(
        HashMap::new(),
        constructor_prototype("Boolean", env),
        env.realm().atoms(),
    );
    object.set_boolean_data(value);
    Value::object(object)
}

fn boxed_number(value: f64, env: &crate::context::Context<'_>) -> Value {
    let object = ObjectRef::with_prototype(
        HashMap::new(),
        constructor_prototype("Number", env),
        env.realm().atoms(),
    );
    object.set_number_data(value);
    Value::object(object)
}

fn boxed_string(value: &crate::JsString, env: &crate::context::Context<'_>) -> Value {
    let object = ObjectRef::with_prototype(
        HashMap::new(),
        constructor_prototype("String", env),
        env.realm().atoms(),
    );
    string::define_string_data(&object, value, env);
    Value::object(object)
}

fn constructor_prototype(name: &str, env: &crate::context::Context<'_>) -> Option<ObjectRef> {
    env.primitive_prototype(name)
}

pub(crate) fn native_object_create(
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let object = match argument_values.first().as_ref().map(|v| v.view()) {
        Some(crate::ValueView::Object(prototype)) => Value::object(ObjectRef::with_prototype_slot(
            HashMap::new(),
            Some(crate::Prototype::Object(prototype.clone())),
            env.realm().atoms(),
        )),
        Some(crate::ValueView::Function(prototype)) => {
            Value::object(ObjectRef::with_prototype_slot(
                HashMap::new(),
                Some(crate::Prototype::Function(prototype.clone())),
                env.realm().atoms(),
            ))
        }
        Some(crate::ValueView::Proxy(prototype)) => Value::object(ObjectRef::with_prototype_slot(
            HashMap::new(),
            Some(crate::Prototype::Proxy(prototype.clone())),
            env.realm().atoms(),
        )),
        Some(crate::ValueView::Array(prototype)) => Value::object(ObjectRef::with_prototype_slot(
            HashMap::new(),
            Some(crate::array_as_prototype_slot(prototype, env)),
            env.realm().atoms(),
        )),
        Some(crate::ValueView::Map(prototype)) => Value::object(ObjectRef::with_prototype_slot(
            HashMap::new(),
            Some(crate::Prototype::Map(prototype.clone())),
            env.realm().atoms(),
        )),
        Some(crate::ValueView::Set(prototype)) => Value::object(ObjectRef::with_prototype_slot(
            HashMap::new(),
            Some(crate::Prototype::Set(prototype.clone())),
            env.realm().atoms(),
        )),
        Some(crate::ValueView::Null) => {
            Value::object(ObjectRef::new(HashMap::new(), env.realm().atoms()))
        }
        _ => {
            return Err(RuntimeError {
                thrown: None,
                message: "Object.create prototype must be an object or null".to_owned(),
            });
        }
    };

    if !matches!(
        argument_values.get(1).as_ref().map(|v| v.view()),
        None | Some(crate::ValueView::Undefined)
    ) {
        native_object_define_properties(
            &[
                object.clone(),
                argument_values
                    .get(1)
                    .cloned()
                    .unwrap_or(Value::undefined()),
            ],
            env,
        )?;
    }
    Ok(object)
}

pub(crate) fn native_object_is(argument_values: &[Value]) -> Result<Value, RuntimeError> {
    let left = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    let right = argument_values
        .get(1)
        .cloned()
        .unwrap_or(Value::undefined());
    Ok(Value::boolean(left.same_value(&right)))
}

fn assign_property(
    target: Value,
    key: PropertyKey,
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<(), RuntimeError> {
    if crate::reflect::ordinary_set(target.clone(), &key, value, target, env)? {
        return Ok(());
    }
    let key = match key {
        PropertyKey::Index(idx) => idx.to_string(),
        PropertyKey::String(key) => key.to_utf8_lossy(),
        PropertyKey::Symbol(_) => "[symbol]".to_owned(),
    };
    Err(RuntimeError {
        thrown: None,
        message: format!("Object.assign could not set property `{key}`"),
    })
}
