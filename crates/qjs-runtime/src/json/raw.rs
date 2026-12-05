use std::collections::HashMap;

use crate::{JsString, ObjectRef, RuntimeError, Value, to_js_string_with_env};

use super::parser::parse_json_text;

const RAW_JSON_PROPERTY: &str = "rawJSON";

pub(crate) fn native_json_raw_json(
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let text = to_js_string_with_env(
        argument_values
            .first()
            .cloned()
            .unwrap_or(Value::undefined()),
        env,
    )?;
    reject_empty_or_padded_raw_json(&text)?;
    match (parse_json_text(&text, env)?).into_owned() {
        crate::ValueOwned::Array(_) | crate::ValueOwned::Object(_) => {
            return Err(RuntimeError {
                thrown: None,
                message: "SyntaxError: JSON.rawJSON cannot wrap arrays or objects".to_owned(),
            });
        }
        _ => {}
    }

    let object = ObjectRef::with_prototype(HashMap::new(), None, env.realm().atoms());
    object.set(RAW_JSON_PROPERTY.to_owned(), Value::string(text));
    object.mark_raw_json();
    object.freeze();
    Ok(Value::object(object))
}

fn reject_empty_or_padded_raw_json(text: &JsString) -> Result<(), RuntimeError> {
    let len = text.len_units();
    let Some(first) = text.unit_at(0) else {
        return Err(raw_json_syntax_error());
    };
    let last = text.unit_at(len - 1).expect("non-empty text has last unit");
    if is_forbidden_edge_unit(first) || is_forbidden_edge_unit(last) {
        return Err(raw_json_syntax_error());
    }
    Ok(())
}

fn is_forbidden_edge_unit(unit: u16) -> bool {
    matches!(unit, 0x09 | 0x0A | 0x0D | 0x20)
}

fn raw_json_syntax_error() -> RuntimeError {
    RuntimeError {
        thrown: None,
        message: "SyntaxError: invalid JSON.rawJSON text".to_owned(),
    }
}

pub(crate) fn native_json_is_raw_json(argument_values: &[Value]) -> Result<Value, RuntimeError> {
    Ok(Value::boolean(matches!(
        argument_values.first().as_ref().map(|v| v.view()),
        Some(crate::ValueView::Object(object)) if object.is_raw_json()
    )))
}

pub(crate) fn raw_json_value(object: &ObjectRef) -> Option<JsString> {
    if !object.is_raw_json() {
        return None;
    }
    match object.own_property(RAW_JSON_PROPERTY) {
        Some(property) => match property.value.into_owned() {
            crate::ValueOwned::String(value) => Some(value),
            _ => None,
        },
        None => None,
    }
}
