//! Canonical ES2025 `[[OwnPropertyKeys]]` and observable `[[GetOwnProperty]]`.
//!
//! Provides a single shared implementation consumed by `Object.*` enumeration
//! and descriptor queries, `Reflect.ownKeys`, `Proxy` invariant enforcement,
//! and `property/set.rs`.

use crate::object::own_property_descriptor_key;
use crate::{
    JsString, ObjectRef, Property, PropertyKey, RuntimeError, Value, array_own_property_keys,
    array_own_property_names, function_own_property_keys, function_own_property_names,
    function_own_property_symbols,
};

/// Canonical `O.[[GetOwnProperty]](key)`, dispatching a `Proxy`'s
/// `getOwnPropertyDescriptor` trap when `value` is a `Proxy`.
pub(crate) fn observable_own_property_descriptor(
    value: Value,
    key: &PropertyKey,
    env: &mut crate::context::Context<'_>,
) -> Result<Option<Property>, RuntimeError> {
    if let crate::ValueView::Proxy(proxy) = value.view() {
        return crate::proxy::proxy_get_own_property_descriptor(
            proxy.clone(),
            key,
            env,
            |target, env| own_property_descriptor_key(target, key, env),
        );
    }

    own_property_descriptor_key(value, key, env)
}

/// Canonical ES2025 `O.[[OwnPropertyKeys]]()` returning all own string and
/// symbol keys in spec order, dispatching `Proxy`'s `ownKeys` trap when exotic.
pub(crate) fn own_property_keys_all(
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Vec<PropertyKey>, RuntimeError> {
    if let crate::ValueView::Proxy(proxy) = value.view() {
        return crate::proxy::proxy_own_keys(proxy.clone(), env);
    }
    Ok(own_property_names(value.clone())
        .into_iter()
        .map(PropertyKey::String)
        .chain(
            own_property_symbols(value)
                .into_iter()
                .map(PropertyKey::Symbol),
        )
        .collect())
}

/// Own keys for enumerable-property operations (`Object.keys`/`values`/`entries`,
/// `Object.assign`, object rest): dispatches `Proxy`'s `ownKeys` trap and
/// otherwise collects enumerable string keys plus optional symbol keys.
pub(crate) fn own_property_keys_for_enumeration(
    value: Value,
    include_symbols: bool,
    env: &mut crate::context::Context<'_>,
) -> Result<Vec<PropertyKey>, RuntimeError> {
    if let crate::ValueView::Proxy(proxy) = value.view() {
        return Ok(crate::proxy::proxy_own_keys(proxy.clone(), env)?
            .into_iter()
            .filter(|key| {
                include_symbols || matches!(key, PropertyKey::String(_) | PropertyKey::Index(_))
            })
            .collect());
    }

    let string_keys = own_property_keys(value.clone())
        .into_iter()
        .map(PropertyKey::String);
    if !include_symbols {
        return Ok(string_keys.collect());
    }

    Ok(string_keys
        .chain(
            own_property_symbols(value)
                .into_iter()
                .map(PropertyKey::Symbol),
        )
        .collect())
}

/// Enumerable own string keys (non-Proxy; unwraps Proxy targets for invariant checks).
fn own_property_keys(value: Value) -> Vec<JsString> {
    let mut current = value;
    loop {
        match current.into_owned() {
            crate::ValueOwned::Object(object)
                if crate::typed_array::is_typed_array_object(&object) =>
            {
                return crate::typed_array::typed_array_own_property_keys(&object);
            }
            crate::ValueOwned::Object(object) => return object.own_property_keys(),
            crate::ValueOwned::Map(map) => return map.object_ref().own_property_keys(),
            crate::ValueOwned::Set(set) => return set.object_ref().own_property_keys(),
            crate::ValueOwned::Proxy(proxy) => current = proxy.target(),
            crate::ValueOwned::Array(elements) => return array_own_property_keys(&elements),
            crate::ValueOwned::Function(function) => return function_own_property_keys(&function),
            crate::ValueOwned::String(value) => {
                return crate::string::string_own_property_keys(&value);
            }
            crate::ValueOwned::Number(_)
            | crate::ValueOwned::BigInt(_)
            | crate::ValueOwned::Boolean(_)
            | crate::ValueOwned::Null
            | crate::ValueOwned::Undefined => return Vec::new(),
        }
    }
}

/// All own string keys (non-Proxy; unwraps Proxy targets for invariant checks).
pub(crate) fn own_property_names(value: Value) -> Vec<JsString> {
    let mut current = value;
    loop {
        match current.into_owned() {
            crate::ValueOwned::Object(object)
                if crate::typed_array::is_typed_array_object(&object) =>
            {
                return crate::typed_array::typed_array_own_property_names(&object);
            }
            crate::ValueOwned::Object(object) => return object.own_property_names(),
            crate::ValueOwned::Map(map) => return map.object_ref().own_property_names(),
            crate::ValueOwned::Set(set) => return set.object_ref().own_property_names(),
            crate::ValueOwned::Proxy(proxy) => current = proxy.target(),
            crate::ValueOwned::Array(elements) => return array_own_property_names(&elements),
            crate::ValueOwned::Function(function) => return function_own_property_names(&function),
            crate::ValueOwned::String(value) => {
                return crate::string::string_own_property_names(&value);
            }
            crate::ValueOwned::Number(_)
            | crate::ValueOwned::BigInt(_)
            | crate::ValueOwned::Boolean(_)
            | crate::ValueOwned::Null
            | crate::ValueOwned::Undefined => return Vec::new(),
        }
    }
}

/// All own symbol keys (non-Proxy; unwraps Proxy targets for invariant checks).
pub(crate) fn own_property_symbols(value: Value) -> Vec<ObjectRef> {
    let mut current = value;
    loop {
        match current.into_owned() {
            crate::ValueOwned::Object(object) => return object.own_property_symbols(),
            crate::ValueOwned::Map(map) => return map.object_ref().own_property_symbols(),
            crate::ValueOwned::Set(set) => return set.object_ref().own_property_symbols(),
            crate::ValueOwned::Proxy(proxy) => current = proxy.target(),
            crate::ValueOwned::Function(function) => {
                return function_own_property_symbols(&function);
            }
            crate::ValueOwned::Array(elements) => return elements.own_property_symbols(),
            crate::ValueOwned::String(_)
            | crate::ValueOwned::Number(_)
            | crate::ValueOwned::BigInt(_)
            | crate::ValueOwned::Boolean(_)
            | crate::ValueOwned::Null
            | crate::ValueOwned::Undefined => return Vec::new(),
        }
    }
}
