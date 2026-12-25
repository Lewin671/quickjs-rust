use crate::RuntimeError;

pub(super) fn string_method_null_error() -> RuntimeError {
    RuntimeError::msg("String.prototype method called on null or undefined")
}
