use crate::property::ordinary_set;
use crate::reflect::target::ensure_reflect_object_target;
use crate::{RuntimeError, Value};

pub(crate) fn native_reflect_set(
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let target = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    ensure_reflect_object_target(&target, "Reflect.set")?;
    let key = crate::to_property_key_value(
        argument_values
            .get(1)
            .cloned()
            .unwrap_or(Value::undefined()),
        env,
    )?;
    let value = argument_values
        .get(2)
        .cloned()
        .unwrap_or(Value::undefined());
    let receiver = argument_values
        .get(3)
        .cloned()
        .unwrap_or_else(|| target.clone());

    Ok(Value::boolean(ordinary_set(
        target, &key, value, receiver, env,
    )?))
}
