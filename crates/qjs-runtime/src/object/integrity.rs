//! Object integrity levels; mapped arguments use descriptor semantics before bulk freezing.
use crate::{RuntimeError, Value};

/// `[[IsExtensible]]` over any value: ordinary objects report their slot, an
/// exotic Proxy consults its `isExtensible` trap (with the target-identity
/// invariant), and primitives are never extensible.
pub(crate) fn value_is_extensible(
    value: &Value,
    env: &mut crate::context::Context<'_>,
) -> Result<bool, RuntimeError> {
    Ok(match value.view() {
        crate::ValueView::Object(object) => object.is_extensible(),
        crate::ValueView::Map(map) => map.object().is_extensible(),
        crate::ValueView::Set(set) => set.object().is_extensible(),
        crate::ValueView::Array(elements) => elements.is_extensible(),
        crate::ValueView::Function(function) => function.is_extensible(),
        crate::ValueView::Proxy(proxy) => crate::proxy::proxy_is_extensible(proxy.clone(), env)?,
        crate::ValueView::String(_)
        | crate::ValueView::Number(_)
        | crate::ValueView::BigInt(_)
        | crate::ValueView::Boolean(_)
        | crate::ValueView::Null
        | crate::ValueView::Undefined => false,
    })
}

/// Ordinary `[[IsExtensible]]` that never invokes traps; used as the Proxy
/// `isExtensible` trap forward and for invariant checks against the target.
pub(crate) fn ordinary_value_is_extensible(value: &Value) -> bool {
    let mut current = value.clone();
    loop {
        match current.into_owned() {
            crate::ValueOwned::Object(object) => return object.is_extensible(),
            crate::ValueOwned::Map(map) => return map.object_ref().is_extensible(),
            crate::ValueOwned::Set(set) => return set.object_ref().is_extensible(),
            crate::ValueOwned::Array(elements) => return elements.is_extensible(),
            crate::ValueOwned::Function(function) => return function.is_extensible(),
            crate::ValueOwned::Proxy(proxy) => current = proxy.target(),
            crate::ValueOwned::String(_)
            | crate::ValueOwned::Number(_)
            | crate::ValueOwned::BigInt(_)
            | crate::ValueOwned::Boolean(_)
            | crate::ValueOwned::Null
            | crate::ValueOwned::Undefined => return false,
        }
    }
}

/// `[[PreventExtensions]]` over a non-Proxy value. Integer-indexed exotics can
/// reject the operation when their indexed property set can still change.
pub(crate) fn ordinary_prevent_extensions(value: &Value) -> bool {
    let mut current = value.clone();
    loop {
        match current.into_owned() {
            crate::ValueOwned::Object(object)
                if crate::typed_array::is_typed_array_object(&object) =>
            {
                return prevent_extensions_typed_array_object(&object);
            }
            crate::ValueOwned::Object(object) => {
                object.prevent_extensions();
                return true;
            }
            crate::ValueOwned::Map(map) => {
                map.object_ref().prevent_extensions();
                return true;
            }
            crate::ValueOwned::Set(set) => {
                set.object_ref().prevent_extensions();
                return true;
            }
            crate::ValueOwned::Array(elements) => {
                elements.prevent_extensions();
                return true;
            }
            crate::ValueOwned::Function(function) => {
                function.prevent_extensions();
                return true;
            }
            crate::ValueOwned::Proxy(proxy) => current = proxy.target(),
            _ => return true,
        }
    }
}

pub(crate) fn native_object_is_extensible(
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    Ok(Value::boolean(match argument_values.first() {
        Some(value) => value_is_extensible(value, env)?,
        None => false,
    }))
}

pub(crate) fn native_object_prevent_extensions(
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let target = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    if let crate::ValueView::Proxy(proxy) = (target).view() {
        if !crate::proxy::proxy_prevent_extensions(proxy.clone(), env)? {
            return Err(RuntimeError {
                thrown: None,
                message: "Object.preventExtensions failed".to_owned(),
            });
        }
        return Ok(target);
    }
    if !ordinary_prevent_extensions(&target) {
        return Err(RuntimeError {
            thrown: None,
            message: "Object.preventExtensions failed".to_owned(),
        });
    }
    Ok(target)
}

pub(crate) fn native_object_is_sealed(
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    Ok(Value::boolean(
        match argument_values.first().as_ref().map(|v| v.view()) {
            Some(crate::ValueView::Object(object))
                if crate::typed_array::is_typed_array_object(object) =>
            {
                typed_array_is_sealed(object)
            }
            Some(crate::ValueView::Object(object)) => object.is_sealed(),
            Some(crate::ValueView::Map(map)) => map.object().is_sealed(),
            Some(crate::ValueView::Set(set)) => set.object().is_sealed(),
            Some(crate::ValueView::Proxy(proxy)) => {
                test_integrity_level_on_proxy(proxy.clone(), IntegrityLevel::Sealed, env)?
            }
            Some(crate::ValueView::Array(elements)) => elements.is_sealed(),
            Some(crate::ValueView::Function(function)) => function.is_sealed(),
            Some(
                crate::ValueView::String(_)
                | crate::ValueView::Number(_)
                | crate::ValueView::BigInt(_)
                | crate::ValueView::Boolean(_)
                | crate::ValueView::Null,
            )
            | Some(crate::ValueView::Undefined)
            | None => true,
        },
    ))
}

pub(crate) fn native_object_is_frozen(
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    Ok(Value::boolean(
        match argument_values.first().as_ref().map(|v| v.view()) {
            Some(crate::ValueView::Object(object))
                if object.is_module_namespace_exotic()
                    && !object.own_property_names().is_empty() =>
            {
                false
            }
            Some(crate::ValueView::Object(object))
                if crate::typed_array::is_typed_array_object(object) =>
            {
                typed_array_is_frozen(object)
            }
            Some(crate::ValueView::Object(object)) => object.is_frozen(),
            Some(crate::ValueView::Map(map)) => map.object().is_frozen(),
            Some(crate::ValueView::Set(set)) => set.object().is_frozen(),
            Some(crate::ValueView::Proxy(proxy)) => {
                test_integrity_level_on_proxy(proxy.clone(), IntegrityLevel::Frozen, env)?
            }
            Some(crate::ValueView::Array(elements)) => elements.is_frozen(),
            Some(crate::ValueView::Function(function)) => function.is_frozen(),
            Some(
                crate::ValueView::String(_)
                | crate::ValueView::Number(_)
                | crate::ValueView::BigInt(_)
                | crate::ValueView::Boolean(_)
                | crate::ValueView::Null,
            )
            | Some(crate::ValueView::Undefined)
            | None => true,
        },
    ))
}

#[derive(Clone, Copy)]
enum IntegrityLevel {
    Sealed,
    Frozen,
}

pub(crate) fn native_object_seal(
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let target = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    if let crate::ValueView::Proxy(proxy) = (target).view() {
        if !set_integrity_level_on_proxy(proxy.clone(), &target, IntegrityLevel::Sealed, env)? {
            return Err(integrity_failed_error("Object.seal"));
        }
        return Ok(target);
    }
    match (target).view() {
        crate::ValueView::Object(object) if crate::typed_array::is_typed_array_object(object) => {
            seal_typed_array_object(object)?;
        }
        crate::ValueView::Object(object) => object.seal(),
        crate::ValueView::Map(map) => map.object().seal(),
        crate::ValueView::Set(set) => set.object().seal(),
        crate::ValueView::Array(elements) => elements.seal(),
        crate::ValueView::Function(function) => function.seal(),
        _ => {}
    }
    Ok(target)
}

pub(crate) fn native_object_freeze(
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let target = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    if let crate::ValueView::Proxy(proxy) = (target).view() {
        if !set_integrity_level_on_proxy(proxy.clone(), &target, IntegrityLevel::Frozen, env)? {
            return Err(integrity_failed_error("Object.freeze"));
        }
        return Ok(target);
    }
    match (target).view() {
        crate::ValueView::Object(object)
            if object.is_module_namespace_exotic() && !object.own_property_names().is_empty() =>
        {
            return Err(integrity_failed_error("Object.freeze"));
        }
        crate::ValueView::Object(object) if crate::typed_array::is_typed_array_object(object) => {
            freeze_typed_array_object(object.clone(), &target, env)?;
        }
        crate::ValueView::Object(object) => {
            if object.own_to_string_tag_is_arguments() == Some(true) {
                object.prevent_extensions();
                super::descriptor::freeze_mapped_argument_properties(object, env)?;
            }
            object.freeze();
        }
        crate::ValueView::Map(map) => map.object().freeze(),
        crate::ValueView::Set(set) => set.object().freeze(),
        crate::ValueView::Array(elements) => elements.freeze(),
        crate::ValueView::Function(function) => function.freeze(),
        _ => {}
    }
    Ok(target)
}

/// TypedArray integer indices are virtual rather than stored in `ObjectRef`.
/// Every live index has the same integrity attributes, so index zero is a
/// constant-time representative of the current effective view length.
fn typed_array_is_sealed(object: &crate::ObjectRef) -> bool {
    object.is_sealed()
        && crate::typed_array::typed_array_own_property_descriptor(object, "0")
            .is_none_or(|property| !property.configurable)
}

fn typed_array_is_frozen(object: &crate::ObjectRef) -> bool {
    object.is_frozen()
        && crate::typed_array::typed_array_own_property_descriptor(object, "0")
            .is_none_or(|property| !property.configurable && !property.writable)
}

fn prevent_extensions_typed_array_object(object: &crate::ObjectRef) -> bool {
    if !crate::typed_array::typed_array_is_fixed_length(object) {
        return false;
    }
    object.prevent_extensions();
    true
}

fn seal_typed_array_object(object: &crate::ObjectRef) -> Result<(), RuntimeError> {
    if !prevent_extensions_typed_array_object(object) {
        return Err(integrity_failed_error("Object.seal"));
    }
    let backing = crate::typed_array::typed_array_buffer(object);
    let immutable_backing = backing
        .as_ref()
        .is_some_and(crate::array_buffer::is_immutable);
    if !immutable_backing
        && (backing
            .as_ref()
            .is_some_and(crate::array_buffer::is_resizable)
            || crate::typed_array::typed_array_length(object) > 0)
    {
        return Err(integrity_failed_error("Object.seal"));
    }
    object.seal();
    Ok(())
}

/// SetIntegrityLevel(O, level) for an exotic Proxy: it runs through the
/// `preventExtensions`, `ownKeys`, `getOwnPropertyDescriptor`, and
/// `defineProperty` traps instead of mutating the proxy target directly.
fn set_integrity_level_on_proxy(
    proxy: crate::proxy::ProxyRef,
    proxy_value: &Value,
    level: IntegrityLevel,
    env: &mut crate::context::Context<'_>,
) -> Result<bool, RuntimeError> {
    use crate::object::{PropertyDescriptor, define_property_descriptor_on_value_key};

    // 1. If ? O.[[PreventExtensions]]() is false, SetIntegrityLevel returns false.
    if !crate::proxy::proxy_prevent_extensions(proxy.clone(), env)? {
        return Ok(false);
    }
    // 2. keys = ? O.[[OwnPropertyKeys]]().
    let keys = crate::proxy::proxy_own_keys(proxy.clone(), env)?;
    // 3. For each key, DefinePropertyOrThrow with the integrity descriptor.
    for key in keys {
        let descriptor = match level {
            IntegrityLevel::Sealed => PropertyDescriptor::integrity_non_configurable(),
            IntegrityLevel::Frozen => {
                let current = crate::proxy::proxy_get_own_property_descriptor(
                    proxy.clone(),
                    &key,
                    env,
                    |target, env| crate::object::own_property_descriptor_key(target, &key, env),
                )?;
                let Some(property) = current else {
                    continue;
                };
                if property.is_accessor() {
                    PropertyDescriptor::integrity_non_configurable()
                } else {
                    PropertyDescriptor::integrity_frozen_data()
                }
            }
        };
        if !define_property_descriptor_on_value_key(proxy_value.clone(), key, descriptor, env)? {
            return Err(RuntimeError {
                thrown: None,
                message: "TypeError: Cannot redefine property during integrity level change"
                    .to_owned(),
            });
        }
    }
    Ok(true)
}

fn test_integrity_level_on_proxy(
    proxy: crate::proxy::ProxyRef,
    level: IntegrityLevel,
    env: &mut crate::context::Context<'_>,
) -> Result<bool, RuntimeError> {
    if crate::proxy::proxy_is_extensible(proxy.clone(), env)? {
        return Ok(false);
    }
    for key in crate::proxy::proxy_own_keys(proxy.clone(), env)? {
        let current = crate::proxy::proxy_get_own_property_descriptor(
            proxy.clone(),
            &key,
            env,
            |target, env| crate::object::own_property_descriptor_key(target, &key, env),
        )?;
        let Some(property) = current else {
            continue;
        };
        if property.configurable {
            return Ok(false);
        }
        if matches!(level, IntegrityLevel::Frozen) && !property.is_accessor() && property.writable {
            return Ok(false);
        }
    }
    Ok(true)
}

fn freeze_typed_array_object(
    object: crate::ObjectRef,
    target: &Value,
    env: &mut crate::context::Context<'_>,
) -> Result<(), RuntimeError> {
    use crate::object::{PropertyDescriptor, define_property_descriptor_on_value_key};

    if !prevent_extensions_typed_array_object(&object) {
        return Err(integrity_failed_error("Object.freeze"));
    }
    let backing = crate::typed_array::typed_array_buffer(&object);
    let immutable_backing = backing
        .as_ref()
        .is_some_and(crate::array_buffer::is_immutable);
    if !immutable_backing
        && (backing
            .as_ref()
            .is_some_and(crate::array_buffer::is_resizable)
            || crate::typed_array::typed_array_length(&object) > 0)
    {
        return Err(integrity_failed_error("Object.freeze"));
    }

    let string_keys = crate::typed_array::typed_array_own_property_names(&object)
        .into_iter()
        .map(crate::PropertyKey::String);
    let symbol_keys = object
        .own_property_symbols()
        .into_iter()
        .map(crate::PropertyKey::Symbol);
    for key in string_keys.chain(symbol_keys) {
        let current = crate::object::own_property_descriptor_key(target.clone(), &key, env)?;
        let Some(property) = current else {
            continue;
        };
        let descriptor = if property.is_accessor() {
            PropertyDescriptor::integrity_non_configurable()
        } else {
            PropertyDescriptor::integrity_frozen_data()
        };
        if !define_property_descriptor_on_value_key(target.clone(), key, descriptor, env)? {
            return Err(RuntimeError {
                thrown: None,
                message: "TypeError: Cannot freeze typed array property".to_owned(),
            });
        }
    }
    Ok(())
}

fn integrity_failed_error(method: &str) -> RuntimeError {
    RuntimeError {
        thrown: None,
        message: format!("TypeError: {method} could not prevent extensions on the object"),
    }
}
