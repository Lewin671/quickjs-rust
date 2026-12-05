use std::collections::HashMap;

use crate::{Function, NativeFunction, ObjectRef, Property, RuntimeError, Value, is_truthy};

pub(super) fn install_boolean(
    env: &mut crate::context::Context<'_>,
    global_this: &Value,
    object_prototype: ObjectRef,
) {
    let boolean_prototype =
        ObjectRef::with_prototype(HashMap::new(), Some(object_prototype), env.realm().atoms());
    env.realm().initialize_other_primitive_prototype(
        crate::context::PrimitiveIntrinsic::Boolean,
        boolean_prototype.clone(),
    );
    let boolean_function = Function::new_native(
        Some("Boolean"),
        1,
        NativeFunction::Boolean,
        true,
        env.realm(),
    );
    boolean_prototype.set_boolean_data(false);
    boolean_prototype.define_non_enumerable(
        "constructor".to_owned(),
        Value::function(boolean_function.clone()),
    );
    boolean_prototype.define_non_enumerable(
        "toString".to_owned(),
        Value::function(Function::new_native(
            Some("toString"),
            0,
            NativeFunction::BooleanPrototypeToString,
            false,
            env.realm(),
        )),
    );
    boolean_prototype.define_non_enumerable(
        "valueOf".to_owned(),
        Value::function(Function::new_native(
            Some("valueOf"),
            0,
            NativeFunction::BooleanPrototypeValueOf,
            false,
            env.realm(),
        )),
    );
    boolean_function.define_property(
        "prototype".to_owned(),
        Property::fixed_non_enumerable(Value::object(boolean_prototype)),
    );
    let boolean_value = Value::function(boolean_function);
    env.insert_realm("Boolean".to_owned(), boolean_value.clone());
    if let crate::ValueView::Object(global_object) = global_this.view() {
        global_object.define_non_enumerable("Boolean".to_owned(), boolean_value);
    }
}

pub(super) fn native_boolean(
    function: &Function,
    this_value: Value,
    argument_values: &[Value],
    is_construct: bool,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let value = argument_values.first().is_some_and(is_truthy);
    if !is_construct {
        return Ok(Value::boolean(value));
    }

    let object = match this_value.into_owned() {
        crate::ValueOwned::Object(object) => object,
        _ => ObjectRef::with_prototype_slot(
            HashMap::new(),
            crate::native_construct_prototype_slot(function, env)?,
            env.realm().atoms(),
        ),
    };
    object.set_boolean_data(value);
    Ok(Value::object(object))
}

pub(super) fn native_boolean_prototype_to_string(this_value: Value) -> Result<Value, RuntimeError> {
    Ok(Value::string(
        if this_boolean_value(this_value)? {
            "true".to_owned()
        } else {
            "false".to_owned()
        }
        .into(),
    ))
}

pub(super) fn native_boolean_prototype_value_of(this_value: Value) -> Result<Value, RuntimeError> {
    Ok(Value::boolean(this_boolean_value(this_value)?))
}

fn this_boolean_value(value: Value) -> Result<bool, RuntimeError> {
    match value.into_owned() {
        crate::ValueOwned::Boolean(value) => Ok(value),
        crate::ValueOwned::Object(object) => object.boolean_data().ok_or_else(|| RuntimeError {
            thrown: None,
            message: "Boolean.prototype method called on non-boolean object".to_owned(),
        }),
        _ => Err(RuntimeError {
            thrown: None,
            message: "Boolean.prototype method called on non-boolean".to_owned(),
        }),
    }
}

pub(super) fn is_boolean_object(object: &ObjectRef) -> bool {
    object.boolean_data().is_some()
}
