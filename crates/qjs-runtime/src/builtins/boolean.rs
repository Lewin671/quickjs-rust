use std::collections::HashMap;

use crate::builtins::install::install_global_binding;
use crate::{Function, NativeFunction, ObjectRef, Property, RuntimeError, Value, is_truthy};

#[cold]
#[inline(never)]
pub(crate) fn install_boolean(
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
    boolean_prototype.set_boolean_data(false);
    let boolean_function = Function::new_native_constructor_with_prototype(
        "Boolean",
        1,
        NativeFunction::Boolean,
        Property::fixed_non_enumerable(Value::object(boolean_prototype.clone())),
        env.realm(),
    );
    boolean_prototype.define_builtin_properties(vec![
        (
            "constructor",
            Property::non_enumerable(Value::function(boolean_function.clone())),
        ),
        (
            "toString",
            Property::non_enumerable(Value::function(Function::new_native_static(
                Some("toString"),
                0,
                NativeFunction::BooleanPrototypeToString,
                false,
                env.realm(),
            ))),
        ),
        (
            "valueOf",
            Property::non_enumerable(Value::function(Function::new_native_static(
                Some("valueOf"),
                0,
                NativeFunction::BooleanPrototypeValueOf,
                false,
                env.realm(),
            ))),
        ),
    ]);
    install_global_binding(
        env,
        global_this,
        "Boolean",
        Value::function(boolean_function),
    );
}

pub(crate) fn native_boolean(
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

pub(crate) fn native_boolean_prototype_to_string(this_value: Value) -> Result<Value, RuntimeError> {
    Ok(Value::string(
        if this_boolean_value(this_value)? {
            "true".to_owned()
        } else {
            "false".to_owned()
        }
        .into(),
    ))
}

pub(crate) fn native_boolean_prototype_value_of(this_value: Value) -> Result<Value, RuntimeError> {
    Ok(Value::boolean(this_boolean_value(this_value)?))
}

fn this_boolean_value(value: Value) -> Result<bool, RuntimeError> {
    match value.into_owned() {
        crate::ValueOwned::Boolean(value) => Ok(value),
        crate::ValueOwned::Object(object) => object.boolean_data().ok_or_else(|| {
            RuntimeError::msg("Boolean.prototype method called on non-boolean object")
        }),
        _ => Err(RuntimeError::msg(
            "Boolean.prototype method called on non-boolean",
        )),
    }
}

pub(crate) fn is_boolean_object(object: &ObjectRef) -> bool {
    object.boolean_data().is_some()
}
