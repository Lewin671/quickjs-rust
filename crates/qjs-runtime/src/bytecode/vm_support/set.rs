//! The full `[[Set]]`: `set_property` and `set_property_key` for every
//! receiver kind, including primitives, functions, arrays, Proxies and
//! setters found on the prototype chain.
//!
//! Fast paths stay inline here; recursive/exotic `[[Set]]` delegates down to
//! [`crate::property::ordinary_set`].

use crate::property::{SetStep, apply_set_step, ordinary_set};
use crate::{
    JsString, ObjectRef, Property, PropertyKey, RuntimeError, Value, array_prototype,
    function_own_js_property_descriptor, function_prototype_chain_js_descriptor,
    object::define_array_length_value, value::OwnDataPropertyWrite,
};

use crate::bytecode::vm_props::{
    ProxyInChain, ordinary_chain_property, ordinary_chain_symbol_property,
    prototype_chain_has_typed_array, prototype_chain_needs_recursive_set,
};

pub(crate) fn set_property(
    object: Value,
    key: String,
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<bool, RuntimeError> {
    set_js_property(object, JsString::from_utf8_string(key), value, env)
}

fn primitive_constructor_name(value: &Value) -> Option<&'static str> {
    match value.view() {
        crate::ValueView::Object(obj) if crate::symbol::is_symbol_primitive(obj) => Some("Symbol"),
        crate::ValueView::Number(_) => Some("Number"),
        crate::ValueView::Boolean(_) => Some("Boolean"),
        crate::ValueView::BigInt(_) => Some("BigInt"),
        crate::ValueView::String(_) => Some("String"),
        _ => None,
    }
}

pub(crate) fn set_js_property(
    object: Value,
    key: JsString,
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<bool, RuntimeError> {
    if let Some(constructor_name) = primitive_constructor_name(&object) {
        return set_primitive_property(constructor_name, object, key, value, env);
    }
    match object.into_owned() {
        crate::ValueOwned::Object(object) => {
            if object.is_array_prototype_exotic() && key.eq_str("length") {
                return crate::object::set_array_prototype_length(&object, value, env);
            }
            // Integer-indexed writes on a typed array route through the
            // per-kind numeric conversion and the backing buffer
            // (IntegerIndexedElementSet) before the ordinary property path.
            if crate::typed_array::is_typed_array_object(&object)
                && let Some(ascii) = key.as_ascii()
                && let crate::typed_array::IndexedWrite::Handled(written) =
                    crate::typed_array::set_indexed_element(&object, ascii, value.clone(), env)?
            {
                return Ok(written);
            }
            match object.write_existing_own_data_property_js(&key, &value) {
                OwnDataPropertyWrite::Written => return Ok(true),
                OwnDataPropertyWrite::ReadOnly => return Ok(false),
                OwnDataPropertyWrite::NeedsSlowPath => {}
            }
            let receiver = Value::object(object.clone());
            ordinary_set_object(&object, receiver, key, value, env)
        }
        crate::ValueOwned::Function(function) => {
            let receiver = Value::function(function.clone());
            let prototype = match function.internal_prototype_slot() {
                Some(prototype) => prototype,
                None => crate::function_intrinsic_prototype_slot(env),
            };
            if (key
                .as_ascii()
                .and_then(crate::typed_array::canonical_numeric_index)
                .is_some()
                && prototype_chain_has_typed_array(prototype.clone()))
                || prototype_chain_needs_recursive_set(prototype)
            {
                return ordinary_set(
                    receiver.clone(),
                    &PropertyKey::String(key),
                    value,
                    receiver,
                    env,
                );
            }
            let inherited = function_property_for_set(&function, env, &key);
            let is_new = inherited.is_none();
            match apply_set_step(inherited, receiver, value.clone(), env)? {
                SetStep::Done(ok) => Ok(ok),
                SetStep::WriteData => {
                    if is_new {
                        if function.is_extensible() {
                            function.define_js_property(&key, Property::enumerable(value));
                        }
                    } else {
                        function.set_js_property(&key, value);
                    }
                    Ok(true)
                }
            }
        }
        crate::ValueOwned::Array(elements) => {
            if key.eq_str("length") {
                if !elements.is_length_writable() {
                    return Ok(false);
                }
                return define_array_length_value(&elements, value, env);
            }
            let receiver = Value::array(elements.clone());
            let property = match crate::array_own_js_property_descriptor(&elements, &key) {
                Some(property) => Some(property),
                None => {
                    let prototype_slot = elements
                        .prototype_slot_override()
                        .unwrap_or_else(|| array_prototype(env).map(crate::Prototype::Object));
                    let needs_recursive = (key
                        .as_ascii()
                        .and_then(crate::typed_array::canonical_numeric_index)
                        .is_some()
                        && prototype_chain_has_typed_array(prototype_slot.clone()))
                        || prototype_chain_needs_recursive_set(prototype_slot.clone())
                        || matches!(&prototype_slot, Some(crate::Prototype::Function(_)));
                    if needs_recursive {
                        return ordinary_set(
                            Value::array(elements),
                            &PropertyKey::String(key),
                            value,
                            receiver,
                            env,
                        );
                    }
                    let proto_object = match prototype_slot {
                        Some(crate::Prototype::Object(prototype)) => Some(prototype),
                        Some(crate::Prototype::Map(carrier)) => Some(carrier.object()),
                        Some(crate::Prototype::Set(carrier)) => Some(carrier.object()),
                        None => None,
                        Some(
                            crate::Prototype::Array(_)
                            | crate::Prototype::Function(_)
                            | crate::Prototype::Proxy(_),
                        ) => unreachable!("special prototype routed through OrdinarySet"),
                    };
                    match proto_object {
                        Some(prototype) => match ordinary_chain_property(&prototype, &key) {
                            Ok(property) => property,
                            Err(ProxyInChain) => {
                                return ordinary_set(
                                    Value::array(elements),
                                    &PropertyKey::String(key),
                                    value,
                                    receiver,
                                    env,
                                );
                            }
                        },
                        None => None,
                    }
                }
            };
            match apply_set_step(property, receiver, value.clone(), env)? {
                SetStep::Done(ok) => Ok(ok),
                SetStep::WriteData => {
                    if let Some(index) = key.as_ascii().and_then(crate::array_index_property_key) {
                        Ok(elements.set(index, value))
                    } else {
                        Ok(elements.set_js_property(&key, value))
                    }
                }
            }
        }
        crate::ValueOwned::Map(map) => {
            let receiver = Value::map(map.clone());
            ordinary_set_object(&map.object(), receiver, key, value, env)
        }
        crate::ValueOwned::Set(set) => {
            let receiver = Value::set(set.clone());
            ordinary_set_object(&set.object(), receiver, key, value, env)
        }
        crate::ValueOwned::Proxy(proxy) => ordinary_set(
            Value::proxy(proxy.clone()),
            &PropertyKey::String(key),
            value,
            Value::proxy(proxy),
            env,
        ),
        crate::ValueOwned::Null | crate::ValueOwned::Undefined => Err(RuntimeError {
            thrown: None,
            message: "member assignment target is not an object".to_owned(),
        }),
        crate::ValueOwned::Number(_)
        | crate::ValueOwned::Boolean(_)
        | crate::ValueOwned::BigInt(_)
        | crate::ValueOwned::String(_) => unreachable!("primitive handled above"),
    }
}

/// OrdinarySet for a primitive base. Resolves the governing descriptor through
/// the primitive wrapper's prototype chain (proxy-aware), running any setter or
/// Proxy `set` trap against the original primitive as the receiver.
fn set_primitive_property(
    constructor_name: &str,
    receiver: Value,
    key: JsString,
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<bool, RuntimeError> {
    let Some(prototype) = primitive_constructor_prototype(env, constructor_name) else {
        return Ok(false);
    };
    match ordinary_chain_property(&prototype, &key) {
        Err(ProxyInChain) => ordinary_set(
            Value::object(prototype),
            &PropertyKey::String(key),
            value,
            receiver,
            env,
        ),
        Ok(descriptor) => match apply_set_step(descriptor, receiver, value, env)? {
            SetStep::Done(ok) => Ok(ok),
            SetStep::WriteData => Ok(false),
        },
    }
}

fn primitive_constructor_prototype(
    env: &crate::context::Context<'_>,
    constructor_name: &str,
) -> Option<ObjectRef> {
    crate::constructor_named_prototype(env, constructor_name)
}

pub(crate) fn set_property_key(
    object: Value,
    key: PropertyKey,
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<bool, RuntimeError> {
    match key {
        PropertyKey::Index(idx) => {
            let index = idx as usize;
            match object.view() {
                crate::ValueView::Array(elements)
                    if elements.dense_index_store_eligible(index)
                        && (elements.has_index(index)
                            || !elements.prototype_chain_intercepts_index_write(env)) =>
                {
                    return Ok(elements.set(index, value));
                }
                crate::ValueView::Object(obj) if crate::typed_array::is_typed_array_object(obj) => {
                    return crate::typed_array::set_integer_indexed_element(obj, index, value, env);
                }
                crate::ValueView::String(text) if index < text.len_units() => {
                    return Ok(false);
                }
                crate::ValueView::Null | crate::ValueView::Undefined => {
                    return Err(RuntimeError {
                        thrown: None,
                        message: "member assignment target is not an object".to_owned(),
                    });
                }
                _ => {}
            }
            if let Some(constructor_name) = primitive_constructor_name(&object) {
                return set_primitive_property(
                    constructor_name,
                    object,
                    PropertyKey::index_to_js_string(idx),
                    value,
                    env,
                );
            }
            let key = PropertyKey::Index(idx);
            ordinary_set(object.clone(), &key, value, object, env)
        }
        PropertyKey::String(key) => set_js_property(object, key, value, env),
        PropertyKey::Symbol(symbol) => set_symbol_property(object, symbol, value, env),
    }
}

fn set_symbol_property(
    object: Value,
    symbol: ObjectRef,
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<bool, RuntimeError> {
    if let Some(constructor_name) = primitive_constructor_name(&object) {
        return set_primitive_symbol_property(constructor_name, object, symbol, value, env);
    }
    match object.into_owned() {
        crate::ValueOwned::Object(object) => {
            set_object_symbol_property(object.clone(), Value::object(object), symbol, value, env)
        }
        crate::ValueOwned::Map(map) => {
            set_object_symbol_property(map.object(), Value::map(map), symbol, value, env)
        }
        crate::ValueOwned::Set(set) => {
            set_object_symbol_property(set.object(), Value::set(set), symbol, value, env)
        }
        target @ (crate::ValueOwned::Proxy(_)
        | crate::ValueOwned::Function(_)
        | crate::ValueOwned::Array(_)) => {
            let target = target.into_value();
            ordinary_set(
                target.clone(),
                &PropertyKey::Symbol(symbol),
                value,
                target,
                env,
            )
        }
        crate::ValueOwned::Null | crate::ValueOwned::Undefined => Err(RuntimeError {
            thrown: None,
            message: "member assignment target is not an object".to_owned(),
        }),
        crate::ValueOwned::Number(_)
        | crate::ValueOwned::Boolean(_)
        | crate::ValueOwned::BigInt(_)
        | crate::ValueOwned::String(_) => unreachable!("primitive handled above"),
    }
}

fn set_primitive_symbol_property(
    constructor_name: &str,
    receiver: Value,
    symbol: ObjectRef,
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<bool, RuntimeError> {
    let Some(prototype) = primitive_constructor_prototype(env, constructor_name) else {
        return Ok(false);
    };
    match ordinary_chain_symbol_property(&prototype, &symbol) {
        Err(ProxyInChain) => ordinary_set(
            Value::object(prototype),
            &PropertyKey::Symbol(symbol),
            value,
            receiver,
            env,
        ),
        Ok(descriptor) => match apply_set_step(descriptor, receiver, value, env)? {
            SetStep::Done(ok) => Ok(ok),
            SetStep::WriteData => Ok(false),
        },
    }
}

fn set_object_symbol_property(
    object: ObjectRef,
    receiver: Value,
    symbol: ObjectRef,
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<bool, RuntimeError> {
    let inherited = match ordinary_chain_symbol_property(&object, &symbol) {
        Err(ProxyInChain) => {
            return ordinary_set(
                Value::object(object),
                &PropertyKey::Symbol(symbol),
                value,
                receiver,
                env,
            );
        }
        Ok(property) => property,
    };
    match apply_set_step(inherited, receiver, value.clone(), env)? {
        SetStep::Done(ok) => return Ok(ok),
        SetStep::WriteData => {}
    }
    let descriptor = match object.own_symbol_property(&symbol) {
        Some(existing) => Property::data(
            value,
            existing.enumerable,
            existing.writable,
            existing.configurable,
        ),
        None if !object.is_extensible() => return Ok(false),
        None => Property::enumerable(value),
    };
    object.define_symbol_property(symbol, descriptor);
    Ok(true)
}

/// OrdinarySet for objects backed by an [`ObjectRef`] (plain objects, Map, Set
/// exotic wrappers). Honors own and inherited non-writable data properties and
/// accessors, returning the `[[Set]]` success boolean.
fn ordinary_set_object(
    object: &ObjectRef,
    receiver: Value,
    key: JsString,
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<bool, RuntimeError> {
    if key
        .as_ascii()
        .and_then(crate::typed_array::canonical_numeric_index)
        .is_some()
        && prototype_chain_has_typed_array(object.prototype_slot())
    {
        return ordinary_set(
            Value::object(object.clone()),
            &PropertyKey::String(key),
            value,
            receiver,
            env,
        );
    }

    let descriptor = match ordinary_chain_property(object, &key) {
        Err(ProxyInChain) => {
            return ordinary_set(
                Value::object(object.clone()),
                &PropertyKey::String(key),
                value,
                receiver,
                env,
            );
        }
        Ok(descriptor) => descriptor,
    };
    match apply_set_step(descriptor, receiver, value.clone(), env)? {
        SetStep::Done(ok) => Ok(ok),
        SetStep::WriteData => {
            if object.own_property_js(&key).is_none() && !object.is_extensible() {
                return Ok(false);
            }
            if object.is_array_prototype_exotic() {
                return crate::object::define_array_prototype_property(
                    object,
                    &key,
                    if object.has_own_property_js(&key) {
                        crate::object::PropertyDescriptor::data_value(value)
                    } else {
                        crate::object::PropertyDescriptor::data(value, true, true, true)
                    },
                    env,
                );
            }
            object.set_js_string(&key, value);
            env.sync_realm_global_object_js_property(object, &key);
            Ok(true)
        }
    }
}

pub(in crate::bytecode) fn property_set_uses_setter(
    object: &Value,
    key: &PropertyKey,
    env: &crate::context::Context<'_>,
) -> bool {
    property_for_set(object, key, env).is_some_and(|property| property.setter().is_some())
}

fn property_for_set(
    object: &Value,
    key: &PropertyKey,
    env: &crate::context::Context<'_>,
) -> Option<Property> {
    let owned_key;
    let key = match key {
        PropertyKey::String(key) => key,
        PropertyKey::Index(idx) => {
            if let crate::ValueView::Array(elements) = object.view()
                && !elements.has_property_at_index(*idx as usize)
                && !elements.prototype_chain_intercepts_index_write(env)
            {
                return None;
            }
            owned_key = PropertyKey::index_to_js_string(*idx);
            &owned_key
        }
        PropertyKey::Symbol(_) => return symbol_property_for_set(object, key, env),
    };
    match object.view() {
        crate::ValueView::Object(object) if crate::symbol::is_symbol_primitive(object) => {
            crate::inherited_primitive_prototype_js_descriptor(env, "Symbol", key)
        }
        crate::ValueView::Object(object) => object.property_js(key),
        crate::ValueView::Function(function) => function_property_for_set(function, env, key),
        crate::ValueView::Array(elements) => elements.property_js(key).or_else(|| {
            elements
                .effective_prototype_slot(env)
                .and_then(|prototype| prototype.property_js(key))
        }),
        crate::ValueView::Map(map) => map.object().property_js(key),
        crate::ValueView::Set(set) => set.object().property_js(key),
        _ => None,
    }
}

fn function_property_for_set(
    function: &crate::Function,
    env: &crate::context::Context<'_>,
    key: &JsString,
) -> Option<Property> {
    function_own_js_property_descriptor(function, key)
        .or_else(|| function_prototype_chain_js_descriptor(function, env, key))
}

fn symbol_property_for_set(
    object: &Value,
    key: &PropertyKey,
    env: &crate::context::Context<'_>,
) -> Option<Property> {
    let PropertyKey::Symbol(symbol) = key else {
        unreachable!("symbol property helper should only receive symbol keys");
    };
    match object.view() {
        crate::ValueView::Object(object) if crate::symbol::is_symbol_primitive(object) => env
            .primitive_prototype("Symbol")
            .and_then(|prototype| prototype.symbol_property(symbol)),
        crate::ValueView::Object(object) => object.symbol_property(symbol),
        crate::ValueView::Function(function) => function.symbol_property(symbol, env),
        crate::ValueView::Map(map) => map.object().symbol_property(symbol),
        crate::ValueView::Set(set) => set.object().symbol_property(symbol),
        crate::ValueView::Array(elements) => elements.symbol_property(symbol).or_else(|| {
            elements
                .effective_prototype_slot(env)
                .and_then(|prototype| prototype.symbol_property(symbol))
        }),
        _ => None,
    }
}
