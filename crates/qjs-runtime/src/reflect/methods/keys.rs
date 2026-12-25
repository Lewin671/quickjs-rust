use crate::conversion::arg;
use crate::property::own_property_keys_all;
use crate::reflect::target::ensure_reflect_object_target;
use crate::{PropertyKey, RuntimeError, Value};

pub(crate) fn native_reflect_own_keys(
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let target = arg(argument_values, 0);
    ensure_reflect_object_target(&target, "Reflect.ownKeys")?;

    let keys = own_property_keys_all(target, env)?;
    Ok(Value::array(crate::ArrayRef::new(
        env.realm(),
        keys.into_iter().map(PropertyKey::into_value).collect(),
    )))
}
