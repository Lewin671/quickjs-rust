use crate::{ArrayRef, JsString, Property, Value};

pub(crate) fn array_has_own_js_property(elements: &ArrayRef, key: &JsString) -> bool {
    key.eq_str("length")
        || key
            .as_ascii()
            .and_then(crate::array_index_property_key)
            .is_some_and(|index| elements.has_index(index))
        || elements.property_js(key).is_some()
}

pub(crate) fn array_own_property_descriptor(elements: &ArrayRef, key: &str) -> Option<Property> {
    if key == "length" {
        return Some(Property::data(
            Value::Number(elements.len() as f64),
            false,
            elements.is_length_writable(),
            false,
        ));
    }
    if let Some(index) = crate::array_index_property_key(key)
        && let Some(value) = elements.get(index)
    {
        return Some(Property::data(
            value,
            true,
            !elements.is_frozen(),
            !elements.is_sealed(),
        ));
    }
    elements.property(key)
}

pub(crate) fn array_own_js_property_descriptor(
    elements: &ArrayRef,
    key: &JsString,
) -> Option<Property> {
    if key.eq_str("length") {
        return Some(Property::data(
            Value::Number(elements.len() as f64),
            false,
            elements.is_length_writable(),
            false,
        ));
    }
    if let Some(index) = key.as_ascii().and_then(crate::array_index_property_key)
        && let Some(value) = elements.get(index)
    {
        return Some(Property::data(
            value,
            true,
            !elements.is_frozen(),
            !elements.is_sealed(),
        ));
    }
    elements.property_js(key)
}

pub(crate) fn array_own_property_keys(elements: &ArrayRef) -> Vec<JsString> {
    let mut keys: Vec<_> = elements
        .present_indices()
        .into_iter()
        .filter_map(|index| {
            let key = index.to_string();
            array_own_property_descriptor(elements, &key)
                .is_some_and(|property| property.enumerable)
                .then(|| JsString::from(key))
        })
        .collect();
    keys.extend(elements.property_keys().into_iter().filter(|key| {
        key.as_ascii()
            .and_then(crate::array_index_property_key)
            .is_none()
    }));
    keys
}

pub(crate) fn array_own_property_names(elements: &ArrayRef) -> Vec<JsString> {
    let mut names: Vec<_> = elements
        .present_indices()
        .into_iter()
        .map(|index| JsString::from(index.to_string()))
        .collect();
    names.push(JsString::from("length"));
    names.extend(elements.property_names().into_iter().filter(|key| {
        key.as_ascii()
            .and_then(crate::array_index_property_key)
            .is_none()
    }));
    names
}
