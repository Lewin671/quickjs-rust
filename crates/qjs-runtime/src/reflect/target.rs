use crate::property::is_object_value;
use crate::{RuntimeError, Value};

pub(super) fn ensure_reflect_object_target(
    target: &Value,
    method: &str,
) -> Result<(), RuntimeError> {
    if is_object_value(target) {
        return Ok(());
    }
    Err(RuntimeError {
        thrown: None,
        message: format!("{method} target must be an object"),
    })
}
