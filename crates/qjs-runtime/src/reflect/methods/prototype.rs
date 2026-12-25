use crate::property::{get_prototype_of_object, set_prototype_of};
use crate::reflect::target::ensure_reflect_object_target;
use crate::{RuntimeError, Value};

pub(crate) fn native_reflect_get_prototype_of(
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let target = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    ensure_reflect_object_target(&target, "Reflect.getPrototypeOf")?;
    get_prototype_of_object(&target, env)
}

pub(crate) fn native_reflect_set_prototype_of(
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let target = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    ensure_reflect_object_target(&target, "Reflect.setPrototypeOf")?;
    let prototype_value = argument_values
        .get(1)
        .cloned()
        .unwrap_or(Value::undefined());
    let success = set_prototype_of(&target, prototype_value, "Reflect.setPrototypeOf", env)?;
    Ok(Value::boolean(success))
}
