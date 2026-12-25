use crate::property::{prevent_extensions, value_is_extensible};
use crate::reflect::target::ensure_reflect_object_target;
use crate::{RuntimeError, Value};

pub(crate) fn native_reflect_is_extensible(
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let target = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    ensure_reflect_object_target(&target, "Reflect.isExtensible")?;
    Ok(Value::boolean(value_is_extensible(&target, env)?))
}

pub(crate) fn native_reflect_prevent_extensions(
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let target = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    ensure_reflect_object_target(&target, "Reflect.preventExtensions")?;
    Ok(Value::boolean(prevent_extensions(&target, env)?))
}
