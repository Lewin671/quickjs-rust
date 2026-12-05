use crate::{JsString, Property, Value};

use super::indexing::canonical_string_index;

pub(crate) fn string_property(value: &JsString, key: &str) -> Option<Value> {
    let index = canonical_string_index(key)?;
    value
        .unit_at(index)
        .map(|code_unit| Value::string(JsString::from_code_unit(code_unit)))
}

pub(crate) fn string_has_own_property(value: &JsString, key: &str) -> bool {
    key == "length" || canonical_string_index(key).is_some_and(|index| index < value.len_units())
}

pub(crate) fn string_has_own_js_property(value: &JsString, key: &JsString) -> bool {
    key.as_ascii()
        .is_some_and(|ascii| string_has_own_property(value, ascii))
}

pub(crate) fn string_own_property_descriptor(value: &JsString, key: &str) -> Option<Property> {
    if key == "length" {
        return Some(Property::data(
            Value::number(value.len_units() as f64),
            false,
            false,
            false,
        ));
    }
    string_property(value, key).map(|value| Property::data(value, true, false, false))
}

pub(crate) fn string_own_js_property_descriptor(
    value: &JsString,
    key: &JsString,
) -> Option<Property> {
    key.as_ascii()
        .and_then(|ascii| string_own_property_descriptor(value, ascii))
}

pub(crate) fn string_own_property_keys(value: &JsString) -> Vec<JsString> {
    (0..value.len_units())
        .map(|index| JsString::from(index.to_string()))
        .collect()
}

pub(crate) fn string_own_property_names(value: &JsString) -> Vec<JsString> {
    let mut names = string_own_property_keys(value);
    names.push(JsString::from("length"));
    names
}
