use crate::{Function, JsString, ObjectRef, Property, Value};

pub(crate) fn function_own_property_keys(function: &Function) -> Vec<JsString> {
    function.own_property_keys()
}

pub(crate) fn function_own_js_property_descriptor(
    function: &Function,
    key: &JsString,
) -> Option<Property> {
    if let Some(prop) = function.own_property_js(key) {
        return Some(prop);
    }
    // Only sloppy-mode constructable functions (traditional `function` declarations
    // and expressions) expose `caller` and `arguments` as own data properties.
    // Strict functions, arrows, generators, async functions, concise methods,
    // and bound functions inherit the throwing prototype accessors.
    if !function.is_strict
        && function.constructable
        && function.bound.is_none()
        && !function.is_generator
        && !function.is_async
        && (key.eq_str("caller") || key.eq_str("arguments"))
    {
        let value = if key.eq_str("caller") {
            Value::undefined()
        } else {
            Value::null()
        };
        return Some(Property::data(value, false, false, true));
    }
    None
}

pub(crate) fn function_delete_own_js_property(function: &Function, key: &JsString) -> bool {
    function.delete_own_js_property(key)
}

pub(crate) fn function_own_symbol_property_descriptor(
    function: &Function,
    symbol: &ObjectRef,
) -> Option<Property> {
    function.own_symbol_property(symbol)
}

pub(crate) fn function_delete_own_symbol_property(function: &Function, symbol: &ObjectRef) -> bool {
    function.delete_own_symbol_property(symbol)
}

pub(crate) fn function_own_property_names(function: &Function) -> Vec<JsString> {
    function.own_property_names()
}

pub(crate) fn function_own_property_symbols(function: &Function) -> Vec<ObjectRef> {
    function.own_property_symbols()
}
