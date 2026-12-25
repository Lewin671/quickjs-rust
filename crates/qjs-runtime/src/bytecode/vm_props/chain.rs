use crate::value::OwnDataPropertyRead;
use crate::{
    JsString, ObjectRef, Property, PropertyKey, RuntimeError, Value,
    function_own_js_property_descriptor, property_value_key, property_value_key_with_receiver,
    string,
};

/// Signals that an inline [[Prototype]]-chain walk reached a node whose
/// internal methods or virtual descriptors must remain observable. The VM fast
/// paths defer Proxies and module namespaces to the generic path.
pub(in crate::bytecode) struct ProxyInChain;

pub(in crate::bytecode) enum DirectPropertyRead {
    Missing,
    Data(Value),
    NeedsSlowPath,
}

/// Walks an ordinary object's string-keyed prototype chain for the VM get fast
/// path. Ordinary data properties copy only their value from the HashMap;
/// accessors and other observable special cases signal a slow-path fallback.
pub(in crate::bytecode) fn ordinary_chain_data_value(
    object: &ObjectRef,
    key: &JsString,
) -> Result<DirectPropertyRead, ProxyInChain> {
    if object.is_typed_array_exotic()
        && let Some(ascii_key) = key.as_ascii()
    {
        match crate::typed_array::indexed_element_value(object, ascii_key) {
            crate::typed_array::IndexedRead::Present(v) => {
                return Ok(DirectPropertyRead::Data(*v));
            }
            crate::typed_array::IndexedRead::Missing => return Ok(DirectPropertyRead::Missing),
            crate::typed_array::IndexedRead::NotIndexed => {}
        }
    }
    match object.own_data_property_read_string(key) {
        OwnDataPropertyRead::Data(value) => return Ok(DirectPropertyRead::Data(value)),
        OwnDataPropertyRead::NeedsSlowPath => return Ok(DirectPropertyRead::NeedsSlowPath),
        OwnDataPropertyRead::Missing => {}
    }
    let mut current = match object.prototype_slot() {
        Some(crate::Prototype::Object(next)) => next,
        Some(crate::Prototype::Map(carrier)) => carrier.object(),
        Some(crate::Prototype::Set(carrier)) => carrier.object(),
        Some(crate::Prototype::Array(_)) | Some(crate::Prototype::Function(_)) => {
            return Ok(DirectPropertyRead::NeedsSlowPath);
        }
        Some(crate::Prototype::Proxy(_)) => return Err(ProxyInChain),
        None => return Ok(DirectPropertyRead::Missing),
    };
    loop {
        if current.is_typed_array_exotic()
            && let Some(ascii_key) = key.as_ascii()
        {
            match crate::typed_array::indexed_element_value(&current, ascii_key) {
                crate::typed_array::IndexedRead::Present(v) => {
                    return Ok(DirectPropertyRead::Data(*v));
                }
                crate::typed_array::IndexedRead::Missing => return Ok(DirectPropertyRead::Missing),
                crate::typed_array::IndexedRead::NotIndexed => {}
            }
        }
        match current.own_data_property_read_string(key) {
            OwnDataPropertyRead::Data(value) => return Ok(DirectPropertyRead::Data(value)),
            OwnDataPropertyRead::NeedsSlowPath => {
                return Ok(DirectPropertyRead::NeedsSlowPath);
            }
            OwnDataPropertyRead::Missing => {}
        }
        match current.prototype_slot() {
            Some(crate::Prototype::Object(next)) => current = next,
            Some(crate::Prototype::Array(_)) => {
                return Ok(DirectPropertyRead::NeedsSlowPath);
            }
            Some(crate::Prototype::Function(_)) => {
                return Ok(DirectPropertyRead::NeedsSlowPath);
            }
            Some(crate::Prototype::Proxy(_)) => return Err(ProxyInChain),
            None => return Ok(DirectPropertyRead::Missing),

            Some(crate::Prototype::Map(_carrier)) => {
                let next = _carrier.object();
                current = next
            }

            Some(crate::Prototype::Set(_carrier)) => {
                let next = _carrier.object();
                current = next
            }
        }
    }
}

/// The accessor property `key` resolves to on `object`, if the whole chain up
/// to it is ordinary.
pub(in crate::bytecode) fn ordinary_chain_accessor(
    object: &ObjectRef,
    key: &JsString,
) -> Option<Property> {
    ordinary_chain_property(object, key)
        .ok()
        .flatten()
        .filter(Property::is_accessor)
}

/// Walks `object`'s own property then its [[Prototype]] chain for `key`,
/// matching `ObjectRef::property` for an all-ordinary chain. Returns
/// `Err(ProxyInChain)` when a Proxy is reached so the caller defers to the
/// proxy-aware slow path.
pub(in crate::bytecode) fn ordinary_chain_property(
    object: &ObjectRef,
    key: &JsString,
) -> Result<Option<Property>, ProxyInChain> {
    prototype_chain_property(Some(crate::Prototype::Object(object.clone())), key, None)
}

/// Walks a first-class prototype chain without flattening observable exotic
/// nodes. `function_env` preserves the realm used to resolve implicit
/// `%Function.prototype%` links when a function is the original receiver.
pub(super) fn prototype_chain_property(
    mut current: Option<crate::Prototype>,
    key: &JsString,
    function_env: Option<&crate::context::Context<'_>>,
) -> Result<Option<Property>, ProxyInChain> {
    let ascii = key.as_ascii();
    loop {
        match current {
            Some(crate::Prototype::Object(object)) => {
                // Namespace descriptors are virtual: their value is live and
                // their reported writable attribute differs from the backing
                // descriptor. Keep them on the observable path.
                if object.is_module_namespace_exotic() {
                    return Err(ProxyInChain);
                }
                if object.is_typed_array_exotic()
                    && let Some(ascii_key) = ascii
                    && crate::typed_array::canonical_numeric_index(ascii_key).is_some()
                {
                    return Ok(crate::typed_array::typed_array_own_property_descriptor(
                        &object, ascii_key,
                    ));
                }
                if let Some(property) = object.own_property_js(key) {
                    return Ok(Some(property));
                }
                current = object.prototype_slot();
            }
            Some(crate::Prototype::Array(array)) => {
                // A live array may later route through an exotic Proxy or
                // integer-indexed TypedArray. Function direct reads must keep
                // that entire node receiver-aware rather than flattening its
                // current descriptor chain.
                if function_env.is_some() {
                    return Err(ProxyInChain);
                }
                if let Some(property) = crate::array_own_js_property_descriptor(&array.array(), key)
                {
                    return Ok(Some(property));
                }
                current = array.effective_prototype_slot();
            }
            Some(crate::Prototype::Function(function)) => {
                if let Some(property) = function_own_js_property_descriptor(&function, key) {
                    return Ok(Some(property));
                }
                current = match function.internal_prototype_slot() {
                    Some(prototype) => prototype,
                    None => function_env
                        .and_then(crate::function_intrinsic_prototype_slot)
                        .or_else(|| function.effective_internal_prototype()),
                };
            }
            Some(crate::Prototype::Proxy(_)) => return Err(ProxyInChain),
            None => return Ok(None),

            Some(crate::Prototype::Map(_carrier)) => {
                let object = _carrier.object();

                // Namespace descriptors are virtual: their value is live and
                // their reported writable attribute differs from the backing
                // descriptor. Keep them on the observable path.
                if object.is_module_namespace_exotic() {
                    return Err(ProxyInChain);
                }
                if object.is_typed_array_exotic()
                    && let Some(ascii_key) = ascii
                    && crate::typed_array::canonical_numeric_index(ascii_key).is_some()
                {
                    return Ok(crate::typed_array::typed_array_own_property_descriptor(
                        &object, ascii_key,
                    ));
                }
                if let Some(property) = object.own_property_js(key) {
                    return Ok(Some(property));
                }
                current = object.prototype_slot();
            }

            Some(crate::Prototype::Set(_carrier)) => {
                let object = _carrier.object();

                // Namespace descriptors are virtual: their value is live and
                // their reported writable attribute differs from the backing
                // descriptor. Keep them on the observable path.
                if object.is_module_namespace_exotic() {
                    return Err(ProxyInChain);
                }
                if object.is_typed_array_exotic()
                    && let Some(ascii_key) = ascii
                    && crate::typed_array::canonical_numeric_index(ascii_key).is_some()
                {
                    return Ok(crate::typed_array::typed_array_own_property_descriptor(
                        &object, ascii_key,
                    ));
                }
                if let Some(property) = object.own_property_js(key) {
                    return Ok(Some(property));
                }
                current = object.prototype_slot();
            }
        }
    }
}

#[inline]
fn prototype_carrier_object(proto: &crate::Prototype) -> Option<&ObjectRef> {
    match proto {
        crate::Prototype::Object(object) => Some(object),
        crate::Prototype::Map(carrier) => Some(carrier.object_ref()),
        crate::Prototype::Set(carrier) => Some(carrier.object_ref()),
        _ => None,
    }
}

/// Whether any prototype reachable from `slot` is a Proxy, so that a set/get
/// over an ordinary chain must defer to the proxy-aware slow path.
pub(super) fn prototype_chain_has_proxy(slot: Option<crate::Prototype>) -> bool {
    let mut current = slot;
    while let Some(proto) = current {
        if let Some(object) = prototype_carrier_object(&proto) {
            current = object.prototype_slot();
            continue;
        }
        match proto {
            crate::Prototype::Proxy(_) => return true,
            crate::Prototype::Array(array) => current = array.effective_prototype_slot(),
            crate::Prototype::Function(function) => {
                current = function.effective_internal_prototype();
            }
            crate::Prototype::Object(_) | crate::Prototype::Map(_) | crate::Prototype::Set(_) => {
                unreachable!()
            }
        }
    }
    false
}

/// Whether descriptor flattening would skip an observable or newly first-class
/// prototype node. Ordinary object/function chains stay on the compact set
/// path; arrays, Proxies, and module namespaces use recursive OrdinarySet.
pub(in crate::bytecode) fn prototype_chain_needs_recursive_set(
    slot: Option<crate::Prototype>,
) -> bool {
    let mut current = slot;
    while let Some(proto) = current {
        if let Some(object) = prototype_carrier_object(&proto) {
            if object.is_module_namespace_exotic() {
                return true;
            }
            current = object.prototype_slot();
            continue;
        }
        match proto {
            crate::Prototype::Array(_) | crate::Prototype::Proxy(_) => return true,
            crate::Prototype::Function(function) => {
                current = function.effective_internal_prototype();
            }
            crate::Prototype::Object(_) | crate::Prototype::Map(_) | crate::Prototype::Set(_) => {
                unreachable!()
            }
        }
    }
    false
}

/// Whether any object in a non-standard prototype chain can affect an indexed
/// assignment. Ordinary objects expose an O(1) own-index count; unusual exotic
/// nodes fail closed so the caller uses the fully observable `[[Set]]` path.
pub(in crate::bytecode) fn prototype_chain_has_index_hazard(
    slot: Option<crate::Prototype>,
) -> bool {
    let mut current = slot;
    while let Some(proto) = current {
        let Some(object) = prototype_carrier_object(&proto) else {
            return true;
        };
        if object.is_module_namespace_exotic()
            || object.has_own_index_property()
            || crate::typed_array::is_typed_array_object(object)
        {
            return true;
        }
        current = object.prototype_slot();
    }
    false
}

/// Whether any prototype reachable from `slot` is a typed array. A typed array
/// in the chain owns canonical numeric indices through its exotic `[[Set]]`
/// (an invalid index returns true without writing or consulting the rest of the
/// chain), so an ordinary set must defer to the recursive OrdinarySet.
pub(in crate::bytecode) fn prototype_chain_has_typed_array(slot: Option<crate::Prototype>) -> bool {
    let mut current = slot;
    while let Some(proto) = current {
        if let Some(object) = prototype_carrier_object(&proto) {
            if crate::typed_array::is_typed_array_object(object) {
                return true;
            }
            current = object.prototype_slot();
            continue;
        }
        match proto {
            crate::Prototype::Array(array) => current = array.effective_prototype_slot(),
            crate::Prototype::Function(function) => {
                current = function.effective_internal_prototype();
            }
            crate::Prototype::Proxy(_) => return false,
            crate::Prototype::Object(_) | crate::Prototype::Map(_) | crate::Prototype::Set(_) => {
                unreachable!()
            }
        }
    }
    false
}

/// Symbol-keyed counterpart to [`ordinary_chain_property`].
pub(in crate::bytecode) fn ordinary_chain_symbol_property(
    object: &ObjectRef,
    symbol: &ObjectRef,
) -> Result<Option<Property>, ProxyInChain> {
    let mut current = Some(crate::Prototype::Object(object.clone()));
    while let Some(proto) = current {
        if let Some(object) = prototype_carrier_object(&proto) {
            // Module namespace [[Set]] rejects every property key, even an
            // absent Symbol. Descriptor flattening would lose that exotic
            // behavior and incorrectly create a property on the receiver.
            if object.is_module_namespace_exotic() {
                return Err(ProxyInChain);
            }
            if let Some(property) = object.own_symbol_property(symbol) {
                return Ok(Some(property));
            }
            current = object.prototype_slot();
            continue;
        }
        match proto {
            crate::Prototype::Array(array) => {
                if let Some(property) = array.array().own_symbol_property(symbol) {
                    return Ok(Some(property));
                }
                current = array.effective_prototype_slot();
            }
            crate::Prototype::Function(function) => {
                if let Some(property) = function.own_symbol_property(symbol) {
                    return Ok(Some(property));
                }
                current = function.effective_internal_prototype();
            }
            crate::Prototype::Proxy(_) => return Err(ProxyInChain),
            crate::Prototype::Object(_) | crate::Prototype::Map(_) | crate::Prototype::Set(_) => {
                unreachable!()
            }
        }
    }
    Ok(None)
}

pub(in crate::bytecode) fn get_property(
    object: Value,
    key: &JsString,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    match object.into_owned() {
        crate::ValueOwned::Array(elements) if key.eq_str("length") => {
            Ok(Value::number(elements.len() as f64))
        }
        crate::ValueOwned::Array(elements) => property_value_key(
            Value::array(elements),
            &PropertyKey::String(key.clone()),
            env,
        ),
        crate::ValueOwned::Function(function) => property_value_key(
            Value::function(function),
            &PropertyKey::String(key.clone()),
            env,
        ),
        crate::ValueOwned::String(value) if key.eq_str("length") => {
            Ok(Value::number(value.len_units() as f64))
        }
        crate::ValueOwned::String(value) => {
            if let Some(ascii) = key.as_ascii()
                && let Some(value) = string::string_property(&value, ascii)
            {
                return Ok(value);
            }
            let receiver = Value::string(value);
            property_value_key_with_receiver(
                receiver.clone(),
                &PropertyKey::String(key.clone()),
                receiver,
                env,
            )
        }
        object @ (crate::ValueOwned::Boolean(_)
        | crate::ValueOwned::Number(_)
        | crate::ValueOwned::BigInt(_)) => {
            let object = object.into_value();
            property_value_key_with_receiver(
                object.clone(),
                &PropertyKey::String(key.clone()),
                object,
                env,
            )
        }
        object @ (crate::ValueOwned::Map(_)
        | crate::ValueOwned::Set(_)
        | crate::ValueOwned::Proxy(_)
        | crate::ValueOwned::Object(_)) => {
            property_value_key(object.into_value(), &PropertyKey::String(key.clone()), env)
        }
        crate::ValueOwned::Undefined => Err(cannot_read_properties_of_nullish_str(false, key)),
        crate::ValueOwned::Null => Err(cannot_read_properties_of_nullish_str(true, key)),
    }
}

#[cold]
#[inline(never)]
fn cannot_read_properties_of_nullish_str(is_null: bool, key: &JsString) -> RuntimeError {
    let object_name = if is_null { "null" } else { "undefined" };
    RuntimeError::type_error_fmt(format_args!(
        "Cannot read properties of {object_name} (reading '{key}')"
    ))
}

#[cold]
#[inline(never)]
fn cannot_read_properties_of_nullish_key(is_null: bool, key: &PropertyKey) -> RuntimeError {
    let object_name = if is_null { "null" } else { "undefined" };
    match key {
        PropertyKey::Index(idx) => RuntimeError::type_error_fmt(format_args!(
            "Cannot read properties of {object_name} (reading '{idx}')"
        )),
        PropertyKey::String(key) => cannot_read_properties_of_nullish_str(is_null, key),
        PropertyKey::Symbol(_) => {
            RuntimeError::type_error_fmt(format_args!("Cannot read properties of {object_name}"))
        }
    }
}

pub(in crate::bytecode) fn get_property_key(
    object: Value,
    key: &PropertyKey,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    match key {
        PropertyKey::String(key) => get_property(object, key, env),
        PropertyKey::Index(_) | PropertyKey::Symbol(_) => {
            if object.is_nullish() {
                return Err(cannot_read_properties_of_nullish_key(object.is_null(), key));
            }
            property_value_key(object, key, env)
        }
    }
}

pub(in crate::bytecode) fn delete_property_key(
    object: Value,
    key: &PropertyKey,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    crate::property::delete_property_key(object, key, env).map(Value::boolean)
}
