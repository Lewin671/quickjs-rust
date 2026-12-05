use crate::{RuntimeError, Value, symbol};

pub(super) fn ensure_reflect_object_target(
    target: &Value,
    method: &str,
) -> Result<(), RuntimeError> {
    match target.view() {
        crate::ValueView::Object(object) if symbol::is_symbol_primitive(object) => {
            Err(RuntimeError {
                thrown: None,
                message: format!("{method} target must be an object"),
            })
        }
        crate::ValueView::Object(_)
        | crate::ValueView::Array(_)
        | crate::ValueView::Function(_)
        | crate::ValueView::Map(_)
        | crate::ValueView::Set(_)
        | crate::ValueView::Proxy(_) => Ok(()),
        crate::ValueView::String(_)
        | crate::ValueView::Number(_)
        | crate::ValueView::BigInt(_)
        | crate::ValueView::Boolean(_)
        | crate::ValueView::Null
        | crate::ValueView::Undefined => Err(RuntimeError {
            thrown: None,
            message: format!("{method} target must be an object"),
        }),
    }
}
