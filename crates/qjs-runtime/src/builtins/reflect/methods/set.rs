use crate::conversion::arg;
use crate::property::ordinary_set;
use crate::reflect::target::ensure_reflect_object_target;
use crate::{RuntimeError, Value};

pub(crate) fn native_reflect_set(
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let target = arg(argument_values, 0);
    ensure_reflect_object_target(&target, "Reflect.set")?;
    let key = crate::to_property_key_value(arg(argument_values, 1), env)?;
    let value = arg(argument_values, 2);
    let receiver = argument_values
        .get(3)
        .cloned()
        .unwrap_or_else(|| target.clone());

    Ok(Value::boolean(ordinary_set(
        target, &key, value, receiver, env,
    )?))
}
