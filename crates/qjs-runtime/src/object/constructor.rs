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
    let target = match argument_values.first().cloned().unwrap_or(Value::Undefined) {
        Value::Object(object) if symbol::is_symbol_primitive(&object) => {
            symbol::boxed_symbol(&object, env)
        }
        value @ (Value::Array(_)
        | Value::Object(_)
        | Value::Function(_)
        | Value::Map(_)
        | Value::Set(_)
        | Value::Proxy(_)) => value,
        Value::Null | Value::Undefined => {
            return Err(RuntimeError {
                thrown: None,
                message: "Object.assign target must not be null or undefined".to_owned(),
            });
        }
        value @ (Value::String(_) | Value::Number(_) | Value::BigInt(_) | Value::Boolean(_)) => {
            boxed_primitive(value, env).expect("primitive value should box")
        }
    };

    for source in argument_values.iter().skip(1).cloned() {
        if matches!(source, Value::Null | Value::Undefined) {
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
        && !matches!(new_target, Value::Function(target) if target.ptr_eq(function))
    {
        return match this_value {
            Value::Object(_) => Ok(this_value),
            _ => Ok(Value::Object(ObjectRef::with_prototype_slot(
                HashMap::new(),
                crate::native_construct_prototype_slot(function, env)?,
                env.realm().atoms(),
            ))),
        };
    }
    match argument_values.first() {
        Some(Value::Object(object)) if symbol::is_symbol_primitive(object) => {
            Ok(symbol::boxed_symbol(object, env))
        }
        Some(
            Value::Array(_)
            | Value::Function(_)
            | Value::Map(_)
            | Value::Set(_)
            | Value::Object(_)
            | Value::Proxy(_),
        ) => Ok(argument_values[0].clone()),
        Some(Value::Boolean(value)) => Ok(boxed_boolean(*value, env)),
        Some(Value::BigInt(value)) => Ok(boxed_bigint(value.as_ref().clone(), env)),
        Some(Value::Number(value)) => Ok(boxed_number(*value, env)),
        Some(Value::String(value)) => Ok(boxed_string(value, env)),
        _ => Ok(Value::Object(ObjectRef::with_prototype(
            HashMap::new(),
            env.realm()
                .object_prototype()
                .or_else(|| function_prototype(function)),
            env.realm().atoms(),
        ))),
    }
}

pub(crate) fn boxed_primitive(value: Value, env: &crate::context::Context<'_>) -> Option<Value> {
    match value {
        Value::Boolean(value) => Some(boxed_boolean(value, env)),
        Value::BigInt(value) => Some(boxed_bigint(std::rc::Rc::unwrap_or_clone(value), env)),
        Value::Number(value) => Some(boxed_number(value, env)),
        Value::String(value) => Some(boxed_string(&value, env)),
        Value::Object(object) if symbol::is_symbol_primitive(&object) => {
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
    object.set_bigint_data(std::rc::Rc::new(value));
    Value::Object(object)
}

fn boxed_boolean(value: bool, env: &crate::context::Context<'_>) -> Value {
    let object = ObjectRef::with_prototype(
        HashMap::new(),
        constructor_prototype("Boolean", env),
        env.realm().atoms(),
    );
    object.set_boolean_data(value);
    Value::Object(object)
}

fn boxed_number(value: f64, env: &crate::context::Context<'_>) -> Value {
    let object = ObjectRef::with_prototype(
        HashMap::new(),
        constructor_prototype("Number", env),
        env.realm().atoms(),
    );
    object.set_number_data(value);
    Value::Object(object)
}

fn boxed_string(value: &crate::JsString, env: &crate::context::Context<'_>) -> Value {
    let object = ObjectRef::with_prototype(
        HashMap::new(),
        constructor_prototype("String", env),
        env.realm().atoms(),
    );
    string::define_string_data(&object, value, env);
    Value::Object(object)
}

fn constructor_prototype(name: &str, env: &crate::context::Context<'_>) -> Option<ObjectRef> {
    env.primitive_prototype(name)
}

pub(crate) fn native_object_create(
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let object = match argument_values.first() {
        Some(Value::Object(prototype)) => Value::Object(ObjectRef::with_prototype_slot(
            HashMap::new(),
            Some(crate::Prototype::Object(prototype.clone())),
            env.realm().atoms(),
        )),
        Some(Value::Function(prototype)) => Value::Object(ObjectRef::with_prototype_slot(
            HashMap::new(),
            Some(crate::Prototype::Function(prototype.clone())),
            env.realm().atoms(),
        )),
        Some(Value::Proxy(prototype)) => Value::Object(ObjectRef::with_prototype_slot(
            HashMap::new(),
            Some(crate::Prototype::Proxy(prototype.clone())),
            env.realm().atoms(),
        )),
        Some(Value::Array(prototype)) => Value::Object(ObjectRef::with_prototype_slot(
            HashMap::new(),
            Some(crate::array_as_prototype_slot(prototype, env)),
            env.realm().atoms(),
        )),
        Some(Value::Map(prototype)) => Value::Object(ObjectRef::with_prototype_slot(
            HashMap::new(),
            Some(crate::Prototype::Map(prototype.clone())),
            env.realm().atoms(),
        )),
        Some(Value::Set(prototype)) => Value::Object(ObjectRef::with_prototype_slot(
            HashMap::new(),
            Some(crate::Prototype::Set(prototype.clone())),
            env.realm().atoms(),
        )),
        Some(Value::Null) => Value::Object(ObjectRef::new(HashMap::new(), env.realm().atoms())),
        _ => {
            return Err(RuntimeError {
                thrown: None,
                message: "Object.create prototype must be an object or null".to_owned(),
            });
        }
    };

    if !matches!(argument_values.get(1), None | Some(Value::Undefined)) {
        native_object_define_properties(
            &[
                object.clone(),
                argument_values.get(1).cloned().unwrap_or(Value::Undefined),
            ],
            env,
        )?;
    }
    Ok(object)
}

pub(crate) fn native_object_is(argument_values: &[Value]) -> Result<Value, RuntimeError> {
    let left = argument_values.first().cloned().unwrap_or(Value::Undefined);
    let right = argument_values.get(1).cloned().unwrap_or(Value::Undefined);
    Ok(Value::Boolean(left.same_value(&right)))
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
        PropertyKey::String(key) => key.to_utf8_lossy(),
        PropertyKey::Symbol(_) => "[symbol]".to_owned(),
    };
    Err(RuntimeError {
        thrown: None,
        message: format!("Object.assign could not set property `{key}`"),
    })
}
