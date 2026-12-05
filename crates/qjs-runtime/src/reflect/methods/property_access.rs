use crate::reflect::target::ensure_reflect_object_target;
use crate::{RuntimeError, Value, has_property_key, property_value_key_with_receiver};

pub(crate) fn native_reflect_get(
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let target = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    ensure_reflect_object_target(&target, "Reflect.get")?;
    let key = crate::to_property_key_value(
        argument_values
            .get(1)
            .cloned()
            .unwrap_or(Value::undefined()),
        env,
    )?;

    let receiver = argument_values
        .get(2)
        .cloned()
        .unwrap_or_else(|| target.clone());

    Ok(match target.into_owned() {
        target @ (crate::ValueOwned::Object(_)
        | crate::ValueOwned::Map(_)
        | crate::ValueOwned::Set(_)
        | crate::ValueOwned::Array(_)
        | crate::ValueOwned::Function(_)
        | crate::ValueOwned::Proxy(_)) => {
            property_value_key_with_receiver(target.into_value(), &key, receiver, env)?
        }
        crate::ValueOwned::String(_)
        | crate::ValueOwned::Number(_)
        | crate::ValueOwned::BigInt(_)
        | crate::ValueOwned::Boolean(_)
        | crate::ValueOwned::Null
        | crate::ValueOwned::Undefined => unreachable!("target was validated before property get"),
    })
}

pub(crate) fn native_reflect_has(
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let target = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    ensure_reflect_object_target(&target, "Reflect.has")?;
    let key = crate::to_property_key_value(
        argument_values
            .get(1)
            .cloned()
            .unwrap_or(Value::undefined()),
        env,
    )?;
    match target.into_owned() {
        target @ (crate::ValueOwned::Object(_)
        | crate::ValueOwned::Array(_)
        | crate::ValueOwned::Function(_)
        | crate::ValueOwned::Map(_)
        | crate::ValueOwned::Set(_)
        | crate::ValueOwned::Proxy(_)) => Ok(Value::boolean(has_property_key(
            target.into_value(),
            env,
            &key,
        )?)),
        crate::ValueOwned::String(_)
        | crate::ValueOwned::Number(_)
        | crate::ValueOwned::BigInt(_)
        | crate::ValueOwned::Boolean(_)
        | crate::ValueOwned::Null
        | crate::ValueOwned::Undefined => {
            unreachable!("target was validated before property lookup")
        }
    }
}
