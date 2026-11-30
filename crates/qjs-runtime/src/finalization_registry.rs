use std::collections::HashMap;

use crate::{
    Function, NativeFunction, ObjectRef, Property, RuntimeError, Value, symbol,
    value::FinalizationRegistryCell,
};

pub(crate) fn install_finalization_registry(
    env: &mut crate::context::Context<'_>,
    global_this: &Value,
    object_prototype: ObjectRef,
) {
    let prototype =
        ObjectRef::with_prototype(HashMap::new(), Some(object_prototype), env.realm().atoms());
    prototype.set_to_string_tag("FinalizationRegistry");
    symbol::define_well_known_to_string_tag(env, &prototype, "FinalizationRegistry");
    let function = Function::new_native(
        Some("FinalizationRegistry"),
        1,
        NativeFunction::FinalizationRegistry,
        true,
        env.realm(),
    );
    prototype.define_non_enumerable("constructor".to_owned(), Value::Function(function.clone()));
    define_finalization_registry_prototype_function(
        env.realm(),
        &prototype,
        "register",
        2,
        NativeFunction::FinalizationRegistryPrototypeRegister,
    );
    define_finalization_registry_prototype_function(
        env.realm(),
        &prototype,
        "unregister",
        1,
        NativeFunction::FinalizationRegistryPrototypeUnregister,
    );
    env.realm().initialize_constructor_prototype(
        crate::context::ConstructorIntrinsic::FinalizationRegistry,
        prototype.clone(),
    );
    function.define_property(
        "prototype".to_owned(),
        Property::fixed_non_enumerable(Value::Object(prototype)),
    );

    let value = Value::Function(function);
    env.insert_realm("FinalizationRegistry".to_owned(), value.clone());
    if let Value::Object(global_object) = global_this {
        global_object.define_non_enumerable("FinalizationRegistry".to_owned(), value);
    }
}

pub(crate) fn native_finalization_registry(
    function: &Function,
    argument_values: &[Value],
    is_construct: bool,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    if !is_construct {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: Constructor FinalizationRegistry requires 'new'".to_owned(),
        });
    }
    let cleanup_callback = argument_values.first().cloned().unwrap_or(Value::Undefined);
    let Value::Function(cleanup_callback) = cleanup_callback else {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: FinalizationRegistry cleanup callback must be callable".to_owned(),
        });
    };
    let object = ObjectRef::with_prototype_slot(
        HashMap::new(),
        crate::native_construct_prototype_slot(function, env)?,
        env.realm().atoms(),
    );
    object.set_to_string_tag("FinalizationRegistry");
    object.init_finalization_registry(cleanup_callback);
    Ok(Value::Object(object))
}

pub(crate) fn native_finalization_registry_prototype_register(
    this_value: Value,
    argument_values: &[Value],
    env: &crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let object = finalization_registry_object(&this_value)?;
    let target = argument_values.first().cloned().unwrap_or(Value::Undefined);
    if !can_be_held_weakly(&target, env) {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: FinalizationRegistry target cannot be held weakly".to_owned(),
        });
    }

    let holdings = argument_values.get(1).cloned().unwrap_or(Value::Undefined);
    if target.same_value(&holdings) {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: FinalizationRegistry holdings must differ from target".to_owned(),
        });
    }

    let unregister_token = argument_values.get(2).cloned().unwrap_or(Value::Undefined);
    if !matches!(unregister_token, Value::Undefined) && !can_be_held_weakly(&unregister_token, env)
    {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: FinalizationRegistry unregister token cannot be held weakly"
                .to_owned(),
        });
    }

    finalization_registry_register(object, target, holdings, unregister_token)?;
    Ok(Value::Undefined)
}

pub(crate) fn native_finalization_registry_prototype_unregister(
    this_value: Value,
    argument_values: &[Value],
    env: &crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let object = finalization_registry_object(&this_value)?;
    let unregister_token = argument_values.first().cloned().unwrap_or(Value::Undefined);
    if !can_be_held_weakly(&unregister_token, env) {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: FinalizationRegistry unregister token cannot be held weakly"
                .to_owned(),
        });
    }
    Ok(Value::Boolean(finalization_registry_unregister(
        object,
        &unregister_token,
    )?))
}

fn finalization_registry_object(value: &Value) -> Result<ObjectRef, RuntimeError> {
    let Value::Object(object) = value else {
        return Err(incompatible_receiver());
    };
    if object.is_finalization_registry() {
        Ok(object.clone())
    } else {
        Err(incompatible_receiver())
    }
}

fn finalization_registry_register(
    object: ObjectRef,
    target: Value,
    holdings: Value,
    unregister_token: Value,
) -> Result<(), RuntimeError> {
    object
        .with_finalization_registry_mut(|slots| {
            slots.cells.push(FinalizationRegistryCell {
                target,
                holdings,
                unregister_token,
            });
        })
        .ok_or_else(|| RuntimeError {
            thrown: None,
            message: "FinalizationRegistry is missing internal state".to_owned(),
        })
}

fn finalization_registry_unregister(
    object: ObjectRef,
    unregister_token: &Value,
) -> Result<bool, RuntimeError> {
    object
        .with_finalization_registry_mut(|slots| {
            let original_len = slots.cells.len();
            slots
                .cells
                .retain(|cell| !cell.unregister_token.same_value(unregister_token));
            slots.cells.len() != original_len
        })
        .ok_or_else(|| RuntimeError {
            thrown: None,
            message: "FinalizationRegistry is missing internal state".to_owned(),
        })
}

pub(crate) fn can_be_held_weakly(value: &Value, env: &crate::context::Context<'_>) -> bool {
    match value {
        Value::Object(object) if symbol::is_symbol_primitive(object) => {
            !symbol::is_registered_symbol(object, env)
        }
        Value::Object(_)
        | Value::Array(_)
        | Value::Function(_)
        | Value::Map(_)
        | Value::Set(_)
        | Value::Proxy(_) => true,
        Value::Null
        | Value::Undefined
        | Value::String(_)
        | Value::Number(_)
        | Value::BigInt(_)
        | Value::Boolean(_) => false,
    }
}

fn incompatible_receiver() -> RuntimeError {
    RuntimeError {
        thrown: None,
        message: "TypeError: incompatible FinalizationRegistry receiver".to_owned(),
    }
}

fn define_finalization_registry_prototype_function(
    realm: &crate::function::Realm,
    prototype: &ObjectRef,
    key: &str,
    length: usize,
    native: NativeFunction,
) {
    prototype.define_non_enumerable(
        key.to_owned(),
        Value::Function(Function::new_native(
            Some(key),
            length,
            native,
            false,
            realm,
        )),
    );
}
