use crate::reflect::target::ensure_reflect_object_target;
use crate::{RuntimeError, Value, object};

pub(crate) fn native_reflect_define_property(
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let target = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    ensure_reflect_object_target(&target, "Reflect.defineProperty")?;
    let key = crate::to_property_key_value(
        argument_values
            .get(1)
            .cloned()
            .unwrap_or(Value::undefined()),
        env,
    )?;
    let descriptor = object::to_property_descriptor_record(
        argument_values
            .get(2)
            .cloned()
            .unwrap_or(Value::undefined()),
        env,
    )?;

    Ok(Value::boolean(
        object::define_property_descriptor_on_value_key(target, key, descriptor, env)?,
    ))
}

pub(crate) fn native_reflect_delete_property(
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let target = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    ensure_reflect_object_target(&target, "Reflect.deleteProperty")?;
    let key = crate::to_property_key_value(
        argument_values
            .get(1)
            .cloned()
            .unwrap_or(Value::undefined()),
        env,
    )?;

    let success = crate::property::delete_property_key(target, &key, env)?;
    Ok(Value::boolean(success))
}

pub(crate) fn native_reflect_get_own_property_descriptor(
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let target = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    ensure_reflect_object_target(&target, "Reflect.getOwnPropertyDescriptor")?;
    object::native_object_get_own_property_descriptor(argument_values, env)
}
