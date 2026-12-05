use crate::object::{ordinary_prevent_extensions, value_is_extensible};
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
    if let crate::ValueView::Proxy(proxy) = (target).view() {
        return Ok(Value::boolean(crate::proxy::proxy_prevent_extensions(
            proxy.clone(),
            env,
        )?));
    }
    Ok(Value::boolean(ordinary_prevent_extensions(&target)))
}
