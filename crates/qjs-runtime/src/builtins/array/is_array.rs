use crate::{RuntimeError, Value};

pub(crate) fn native_array_is_array(
    argument_values: &[Value],
    _env: &crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    Ok(Value::boolean(
        argument_values.first().map_or(Ok(false), is_array)?,
    ))
}

/// ES2025 7.2.2 `IsArray ( argument )`.
///
/// Realm-agnostic check recognizing ordinary Arrays, exotic `Array.prototype`
/// objects from any realm, and Proxies wrapping an Array (throwing `TypeError`
/// on revoked Proxies).
pub(crate) fn is_array(value: &Value) -> Result<bool, RuntimeError> {
    match value.view() {
        crate::ValueView::Array(_) => Ok(true),
        crate::ValueView::Object(object) => Ok(object.is_array_prototype_exotic()),
        crate::ValueView::Proxy(proxy) => crate::proxy::proxy_target_is_array_result(proxy),
        _ => Ok(false),
    }
}
