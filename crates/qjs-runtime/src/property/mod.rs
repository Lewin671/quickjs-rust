use crate::{Property, RuntimeError, Value, call_function};

mod array;
pub(crate) mod atom;
mod function;
pub(crate) mod indexed;
mod key;
pub(crate) mod mega_cache;
mod prototype;

pub(crate) use array::{
    array_has_own_js_property, array_own_js_property_descriptor, array_own_property_descriptor,
    array_own_property_keys, array_own_property_names,
};
pub(crate) use function::{
    function_delete_own_js_property, function_delete_own_symbol_property,
    function_own_js_property_descriptor, function_own_property_keys, function_own_property_names,
    function_own_property_symbols, function_own_symbol_property_descriptor,
};
pub(crate) use indexed::{
    create_index_data_property, get_present_index_property, property_index_value,
    set_index_property,
};
pub(crate) use key::{PropertyKey, to_property_key_value, try_to_property_key_without_coercion};
pub(crate) use prototype::{
    array_as_prototype_slot, array_prototype, constructor_named_prototype,
    function_constructor_as_prototype_slot, function_intrinsic_prototype_slot, function_prototype,
    function_prototype_chain_js_descriptor, get_function_realm, get_prototype_from_constructor,
    inherited_primitive_prototype_js_descriptor, inherited_primitive_prototype_symbol_descriptor,
    native_construct_prototype_slot, object_prototype, prototype_value_to_slot, string_prototype,
    value_prototype_slot,
};

pub(crate) fn has_property(
    value: Value,
    env: &mut crate::context::Context<'_>,
    key: &str,
) -> Result<bool, RuntimeError> {
    has_property_key(value, env, &PropertyKey::String(crate::JsString::from(key)))
}

pub(crate) fn has_property_key(
    value: Value,
    env: &mut crate::context::Context<'_>,
    property_key: &PropertyKey,
) -> Result<bool, RuntimeError> {
    let PropertyKey::String(key) = property_key else {
        return has_symbol_property(value, env, property_key);
    };
    match value.into_owned() {
        crate::ValueOwned::Object(object) => object_has_property(&object, env, key),
        crate::ValueOwned::Map(map) => object_has_property(&map.object(), env, key),
        crate::ValueOwned::Set(set) => object_has_property(&set.object(), env, key),
        crate::ValueOwned::Proxy(proxy) => {
            let proxy_env = &mut *env;
            crate::proxy::proxy_has(proxy, property_key, proxy_env)
        }
        crate::ValueOwned::Array(elements) => {
            if array_has_own_js_property(&elements, key) {
                return Ok(true);
            }
            match elements.prototype_slot_override() {
                Some(prototype) => prototype_has_property(prototype, env, key),
                None => prototype_has_property(
                    array_prototype(env).map(crate::Prototype::Object),
                    env,
                    key,
                ),
            }
        }
        crate::ValueOwned::Function(function) => function_has_property(&function, env, key),
        crate::ValueOwned::String(_)
        | crate::ValueOwned::Number(_)
        | crate::ValueOwned::BigInt(_)
        | crate::ValueOwned::Boolean(_)
        | crate::ValueOwned::Null
        | crate::ValueOwned::Undefined => Err(RuntimeError {
            thrown: None,
            message: "property target must be an object".to_owned(),
        }),
    }
}

fn object_has_property(
    object: &crate::ObjectRef,
    env: &mut crate::context::Context<'_>,
    key: &crate::JsString,
) -> Result<bool, RuntimeError> {
    if crate::typed_array::is_typed_array_object(object)
        && let Some(ascii) = key.as_ascii()
    {
        return match crate::typed_array::indexed_element_value(object, ascii) {
            crate::typed_array::IndexedRead::Present(_) => Ok(true),
            crate::typed_array::IndexedRead::Missing => Ok(false),
            crate::typed_array::IndexedRead::NotIndexed => {
                if object.has_own_property_js(key) {
                    Ok(true)
                } else {
                    prototype_has_property(object.prototype_slot(), env, key)
                }
            }
        };
    }
    if object.has_own_property_js(key) {
        return Ok(true);
    }
    prototype_has_property(object.prototype_slot(), env, key)
}

fn prototype_has_property(
    prototype: Option<crate::Prototype>,
    env: &mut crate::context::Context<'_>,
    key: &crate::JsString,
) -> Result<bool, RuntimeError> {
    match prototype {
        Some(crate::Prototype::Object(object)) => object_has_property(&object, env, key),
        Some(crate::Prototype::Array(array)) => has_property_key(
            Value::array(array.array()),
            env,
            &PropertyKey::String(key.clone()),
        ),
        Some(crate::Prototype::Function(function)) => function_has_property(&function, env, key),
        Some(crate::Prototype::Proxy(proxy)) => {
            let proxy_env = &mut *env;
            crate::proxy::proxy_has(proxy, &PropertyKey::String(key.clone()), proxy_env)
        }
        None => Ok(false),

        Some(crate::Prototype::Map(_carrier)) => {
            let object = _carrier.object();
            object_has_property(&object, env, key)
        }

        Some(crate::Prototype::Set(_carrier)) => {
            let object = _carrier.object();
            object_has_property(&object, env, key)
        }
    }
}

fn function_has_property(
    function: &crate::Function,
    env: &mut crate::context::Context<'_>,
    key: &crate::JsString,
) -> Result<bool, RuntimeError> {
    if function_own_js_property_descriptor(function, key).is_some() {
        return Ok(true);
    }
    match function.internal_prototype_slot() {
        Some(slot) => prototype_has_property(slot, env, key),
        None => prototype_has_property(function_intrinsic_prototype_slot(env), env, key),
    }
}

pub(crate) fn own_or_inherited_descriptor(value: Value, key: &str) -> Option<Property> {
    own_or_inherited_js_descriptor(value, &crate::JsString::from(key))
}

pub(crate) fn own_or_inherited_js_descriptor(
    value: Value,
    key: &crate::JsString,
) -> Option<Property> {
    match value.into_owned() {
        crate::ValueOwned::Object(object) if crate::typed_array::is_typed_array_object(&object) => {
            if let Some(ascii) = key.as_ascii() {
                match crate::typed_array::typed_array_own_property_descriptor(&object, ascii) {
                    Some(property) => return Some(property),
                    None if crate::typed_array::canonical_numeric_index(ascii).is_some() => {
                        return None;
                    }
                    None => {}
                }
            }
            object.property_js(key)
        }
        crate::ValueOwned::Object(object) => object.property_js(key),
        crate::ValueOwned::Map(map) => map.object().property_js(key),
        crate::ValueOwned::Set(set) => set.object().property_js(key),
        crate::ValueOwned::Array(elements) => {
            crate::array_own_js_property_descriptor(&elements, key).or_else(|| {
                elements
                    .prototype_slot_override()
                    .and_then(|slot| slot)
                    .and_then(|prototype| prototype_descriptor_without_traps(prototype, key))
            })
        }
        crate::ValueOwned::Function(function) => function.chain_property_js(key),
        crate::ValueOwned::Proxy(proxy) => proxy
            .target_result()
            .ok()
            .and_then(|target| own_or_inherited_js_descriptor(target, key)),
        crate::ValueOwned::String(value) => key
            .as_ascii()
            .and_then(|ascii| crate::string::string_own_property_descriptor(&value, ascii)),
        crate::ValueOwned::Number(_)
        | crate::ValueOwned::BigInt(_)
        | crate::ValueOwned::Boolean(_)
        | crate::ValueOwned::Null
        | crate::ValueOwned::Undefined => None,
    }
}

fn prototype_descriptor_without_traps(
    prototype: crate::Prototype,
    key: &crate::JsString,
) -> Option<Property> {
    match prototype {
        crate::Prototype::Object(object) => object.property_js(key),
        crate::Prototype::Array(array) => array.property_js(key),
        crate::Prototype::Function(function) => function.chain_property_js(key),
        crate::Prototype::Proxy(proxy) => proxy
            .target_result()
            .ok()
            .and_then(|target| own_or_inherited_js_descriptor(target, key)),

        crate::Prototype::Map(_carrier) => {
            let object = _carrier.object();
            object.property_js(key)
        }

        crate::Prototype::Set(_carrier) => {
            let object = _carrier.object();
            object.property_js(key)
        }
    }
}

pub(crate) fn own_or_inherited_symbol_descriptor(
    value: Value,
    symbol: &crate::ObjectRef,
) -> Option<Property> {
    match value.into_owned() {
        crate::ValueOwned::Object(object) => object.symbol_property(symbol),
        crate::ValueOwned::Map(map) => map.object().symbol_property(symbol),
        crate::ValueOwned::Set(set) => set.object().symbol_property(symbol),
        crate::ValueOwned::Array(elements) => elements.symbol_property(symbol).or_else(|| {
            elements
                .prototype_slot_override()
                .and_then(|slot| slot)
                .and_then(|prototype| prototype_symbol_descriptor_without_traps(prototype, symbol))
        }),
        crate::ValueOwned::Function(function) => function.chain_symbol_property(symbol),
        crate::ValueOwned::Proxy(proxy) => proxy
            .target_result()
            .ok()
            .and_then(|target| own_or_inherited_symbol_descriptor(target, symbol)),
        crate::ValueOwned::String(_)
        | crate::ValueOwned::Number(_)
        | crate::ValueOwned::BigInt(_)
        | crate::ValueOwned::Boolean(_)
        | crate::ValueOwned::Null
        | crate::ValueOwned::Undefined => None,
    }
}

fn prototype_symbol_descriptor_without_traps(
    prototype: crate::Prototype,
    symbol: &crate::ObjectRef,
) -> Option<Property> {
    match prototype {
        crate::Prototype::Object(object) => object.symbol_property(symbol),
        crate::Prototype::Array(array) => array.symbol_property(symbol),
        crate::Prototype::Function(function) => function.chain_symbol_property(symbol),
        crate::Prototype::Proxy(proxy) => proxy
            .target_result()
            .ok()
            .and_then(|target| own_or_inherited_symbol_descriptor(target, symbol)),

        crate::Prototype::Map(_carrier) => {
            let object = _carrier.object();
            object.symbol_property(symbol)
        }

        crate::Prototype::Set(_carrier) => {
            let object = _carrier.object();
            object.symbol_property(symbol)
        }
    }
}

fn has_symbol_property(
    value: Value,
    env: &mut crate::context::Context<'_>,
    key: &PropertyKey,
) -> Result<bool, RuntimeError> {
    let PropertyKey::Symbol(symbol) = key else {
        unreachable!("symbol property helper should only receive symbol keys");
    };
    match value.into_owned() {
        crate::ValueOwned::Object(object) => object_has_symbol_property(&object, env, symbol),
        crate::ValueOwned::Map(map) => object_has_symbol_property(&map.object(), env, symbol),
        crate::ValueOwned::Set(set) => object_has_symbol_property(&set.object(), env, symbol),
        crate::ValueOwned::Proxy(proxy) => {
            let proxy_env = &mut *env;
            crate::proxy::proxy_has(proxy, key, proxy_env)
        }
        crate::ValueOwned::Function(function) => {
            function_has_symbol_property(&function, env, symbol)
        }
        crate::ValueOwned::Array(elements) => {
            if elements.symbol_property(symbol).is_some() {
                Ok(true)
            } else {
                prototype_has_symbol_property(elements.effective_prototype_slot(env), env, symbol)
            }
        }
        crate::ValueOwned::String(_)
        | crate::ValueOwned::Number(_)
        | crate::ValueOwned::BigInt(_)
        | crate::ValueOwned::Boolean(_)
        | crate::ValueOwned::Null
        | crate::ValueOwned::Undefined => Err(RuntimeError {
            thrown: None,
            message: "property target must be an object".to_owned(),
        }),
    }
}

fn object_has_symbol_property(
    object: &crate::ObjectRef,
    env: &mut crate::context::Context<'_>,
    symbol: &crate::ObjectRef,
) -> Result<bool, RuntimeError> {
    if object.has_own_symbol_property(symbol) {
        return Ok(true);
    }
    prototype_has_symbol_property(object.prototype_slot(), env, symbol)
}

fn function_has_symbol_property(
    function: &crate::Function,
    env: &mut crate::context::Context<'_>,
    symbol: &crate::ObjectRef,
) -> Result<bool, RuntimeError> {
    if function.has_own_symbol_property(symbol) {
        return Ok(true);
    }
    let prototype = match function.internal_prototype_slot() {
        Some(slot) => slot,
        None => function_intrinsic_prototype_slot(env),
    };
    prototype_has_symbol_property(prototype, env, symbol)
}

fn prototype_has_symbol_property(
    prototype: Option<crate::Prototype>,
    env: &mut crate::context::Context<'_>,
    symbol: &crate::ObjectRef,
) -> Result<bool, RuntimeError> {
    match prototype {
        Some(crate::Prototype::Object(object)) => object_has_symbol_property(&object, env, symbol),
        Some(crate::Prototype::Array(array)) => has_symbol_property(
            Value::array(array.array()),
            env,
            &PropertyKey::Symbol(symbol.clone()),
        ),
        Some(crate::Prototype::Function(function)) => {
            function_has_symbol_property(&function, env, symbol)
        }
        Some(crate::Prototype::Proxy(proxy)) => {
            let proxy_env = &mut *env;
            crate::proxy::proxy_has(proxy, &PropertyKey::Symbol(symbol.clone()), proxy_env)
        }
        None => Ok(false),

        Some(crate::Prototype::Map(_carrier)) => {
            let object = _carrier.object();
            object_has_symbol_property(&object, env, symbol)
        }

        Some(crate::Prototype::Set(_carrier)) => {
            let object = _carrier.object();
            object_has_symbol_property(&object, env, symbol)
        }
    }
}

pub(crate) fn property_value(
    receiver: Value,
    key: &str,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    property_value_key(
        receiver,
        &PropertyKey::String(crate::JsString::from(key)),
        env,
    )
}

pub(crate) fn property_value_key(
    receiver: Value,
    key: &PropertyKey,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    property_value_key_with_receiver(receiver.clone(), key, receiver, env)
}

pub(crate) fn property_value_key_with_receiver(
    target: Value,
    property_key: &PropertyKey,
    receiver: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let PropertyKey::String(key) = property_key else {
        return symbol_property_value_with_receiver(target, property_key, receiver, env);
    };
    match target.into_owned() {
        crate::ValueOwned::Object(object) if crate::symbol::is_symbol_primitive(&object) => {
            match env.primitive_prototype("Symbol") {
                Some(prototype) => property_value_key_with_receiver(
                    Value::object(prototype),
                    property_key,
                    receiver,
                    env,
                ),
                None => Ok(Value::undefined()),
            }
        }
        crate::ValueOwned::Object(object) => {
            if crate::typed_array::is_typed_array_object(&object)
                && let Some(ascii) = key.as_ascii()
            {
                match crate::typed_array::indexed_element_value(&object, ascii) {
                    crate::typed_array::IndexedRead::Present(value) => return Ok(*value),
                    crate::typed_array::IndexedRead::Missing => return Ok(Value::undefined()),
                    crate::typed_array::IndexedRead::NotIndexed => {}
                }
            }
            if object.is_module_namespace_exotic()
                && let Some(property) = object.module_namespace_export_property(key)?
            {
                return property_descriptor_value(Some(property), receiver, env);
            }
            // OrdinaryGet: resolve the own property, otherwise walk the
            // [[Prototype]] chain one slot at a time so a Proxy anywhere in the
            // chain dispatches its `get` trap with the original receiver.
            if let Some(property) = object.own_property_js(key) {
                return property_descriptor_value(Some(property), receiver, env);
            }
            match object.prototype_slot() {
                Some(slot) => {
                    property_value_key_with_receiver(slot.to_value(), property_key, receiver, env)
                }
                None => Ok(Value::undefined()),
            }
        }
        crate::ValueOwned::Map(map) => {
            ordinary_object_property_value(map.object(), property_key, receiver, env)
        }
        crate::ValueOwned::Set(set) => {
            ordinary_object_property_value(set.object(), property_key, receiver, env)
        }
        crate::ValueOwned::Proxy(proxy) => {
            crate::proxy::proxy_get(proxy, property_key, receiver, env)
        }
        crate::ValueOwned::Function(function) => {
            if let Some(property) = function_own_js_property_descriptor(&function, key) {
                return property_descriptor_value(Some(property), receiver, env);
            }
            let prototype = match function.internal_prototype_slot() {
                Some(prototype) => prototype,
                None => function_intrinsic_prototype_slot(env),
            };
            match prototype {
                Some(prototype) => property_value_key_with_receiver(
                    prototype.to_value(),
                    property_key,
                    receiver,
                    env,
                ),
                None => Ok(Value::undefined()),
            }
        }
        crate::ValueOwned::Array(elements) => {
            if key.eq_str("length") {
                Ok(Value::number(elements.len() as f64))
            } else {
                let descriptor = key
                    .as_ascii()
                    .and_then(crate::array_index_property_key)
                    .and_then(|index| elements.get(index).map(Property::enumerable))
                    .or_else(|| elements.property_js(key));
                if descriptor.is_some() {
                    property_descriptor_value(descriptor, receiver, env)
                } else {
                    match elements.effective_prototype_slot(env) {
                        Some(prototype) => property_value_key_with_receiver(
                            prototype.to_value(),
                            property_key,
                            receiver,
                            env,
                        ),
                        None => Ok(Value::undefined()),
                    }
                }
            }
        }
        crate::ValueOwned::String(value) => {
            if key.eq_str("length") {
                Ok(Value::number(value.len_units() as f64))
            } else {
                let descriptor = key
                    .as_ascii()
                    .and_then(|ascii| crate::string::string_property(&value, ascii))
                    .map(|value| Property::data(value, true, false, false))
                    .or_else(|| inherited_primitive_prototype_js_descriptor(env, "String", key));
                property_descriptor_value(descriptor, receiver, env)
            }
        }
        crate::ValueOwned::Boolean(_) => property_descriptor_value(
            inherited_primitive_prototype_js_descriptor(env, "Boolean", key),
            receiver,
            env,
        ),
        crate::ValueOwned::Number(_) => property_descriptor_value(
            inherited_primitive_prototype_js_descriptor(env, "Number", key),
            receiver,
            env,
        ),
        crate::ValueOwned::BigInt(_) => property_descriptor_value(
            inherited_primitive_prototype_js_descriptor(env, "BigInt", key),
            receiver,
            env,
        ),
        crate::ValueOwned::Null | crate::ValueOwned::Undefined => Ok(Value::undefined()),
    }
}

fn symbol_property_value_with_receiver(
    target: Value,
    key: &PropertyKey,
    receiver: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let PropertyKey::Symbol(symbol) = key else {
        unreachable!("symbol property helper should only receive symbol keys");
    };
    match target.into_owned() {
        crate::ValueOwned::Object(object) if crate::symbol::is_symbol_primitive(&object) => {
            match env.primitive_prototype("Symbol") {
                Some(prototype) => symbol_property_value_with_receiver(
                    Value::object(prototype),
                    key,
                    receiver,
                    env,
                ),
                None => Ok(Value::undefined()),
            }
        }
        crate::ValueOwned::Object(object) => {
            // OrdinaryGet for a symbol key, walking the [[Prototype]] chain one
            // slot at a time so a Proxy in the chain dispatches its `get` trap.
            if let Some(property) = object.own_symbol_property(symbol) {
                return property_descriptor_value(Some(property), receiver, env);
            }
            match object.prototype_slot() {
                Some(slot) => {
                    symbol_property_value_with_receiver(slot.to_value(), key, receiver, env)
                }
                None => Ok(Value::undefined()),
            }
        }
        crate::ValueOwned::Proxy(proxy) => crate::proxy::proxy_get(proxy, key, receiver, env),
        crate::ValueOwned::Map(map) => {
            ordinary_object_symbol_value(map.object(), key, receiver, env)
        }
        crate::ValueOwned::Set(set) => {
            ordinary_object_symbol_value(set.object(), key, receiver, env)
        }
        crate::ValueOwned::Function(function) => {
            if let Some(property) = function.own_symbol_property(symbol) {
                return property_descriptor_value(Some(property), receiver, env);
            }
            let prototype = match function.internal_prototype_slot() {
                Some(prototype) => prototype,
                None => function_intrinsic_prototype_slot(env),
            };
            match prototype {
                Some(prototype) => {
                    symbol_property_value_with_receiver(prototype.to_value(), key, receiver, env)
                }
                None => Ok(Value::undefined()),
            }
        }
        crate::ValueOwned::Array(elements) => {
            if let Some(property) = elements.symbol_property(symbol) {
                property_descriptor_value(Some(property), receiver, env)
            } else {
                match elements.effective_prototype_slot(env) {
                    Some(prototype) => symbol_property_value_with_receiver(
                        prototype.to_value(),
                        key,
                        receiver,
                        env,
                    ),
                    None => Ok(Value::undefined()),
                }
            }
        }
        crate::ValueOwned::String(_) => property_descriptor_value(
            inherited_primitive_prototype_symbol_descriptor(env, "String", symbol),
            receiver,
            env,
        ),
        crate::ValueOwned::Number(_) => property_descriptor_value(
            inherited_primitive_prototype_symbol_descriptor(env, "Number", symbol),
            receiver,
            env,
        ),
        crate::ValueOwned::BigInt(_) => property_descriptor_value(
            inherited_primitive_prototype_symbol_descriptor(env, "BigInt", symbol),
            receiver,
            env,
        ),
        crate::ValueOwned::Boolean(_) => property_descriptor_value(
            inherited_primitive_prototype_symbol_descriptor(env, "Boolean", symbol),
            receiver,
            env,
        ),
        crate::ValueOwned::Null | crate::ValueOwned::Undefined => Ok(Value::undefined()),
    }
}

fn ordinary_object_property_value(
    object: crate::ObjectRef,
    property_key: &PropertyKey,
    receiver: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let PropertyKey::String(key) = property_key else {
        unreachable!("string property helper should only receive string keys");
    };
    if let Some(property) = object.own_property_js(key) {
        return property_descriptor_value(Some(property), receiver, env);
    }
    match object.prototype_slot() {
        Some(prototype) => {
            env.check_call_entry()?;
            property_value_key_with_receiver(prototype.to_value(), property_key, receiver, env)
        }
        None => Ok(Value::undefined()),
    }
}

fn ordinary_object_symbol_value(
    object: crate::ObjectRef,
    key: &PropertyKey,
    receiver: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let PropertyKey::Symbol(symbol) = key else {
        unreachable!("symbol property helper should only receive symbol keys");
    };
    if let Some(property) = object.own_symbol_property(symbol) {
        return property_descriptor_value(Some(property), receiver, env);
    }
    match object.prototype_slot() {
        Some(prototype) => {
            env.check_call_entry()?;
            symbol_property_value_with_receiver(prototype.to_value(), key, receiver, env)
        }
        None => Ok(Value::undefined()),
    }
}

pub(crate) fn property_descriptor_value(
    property: Option<Property>,
    receiver: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let Some(property) = property else {
        return Ok(Value::undefined());
    };
    if property.is_accessor() {
        let (get, _) = property
            .into_accessor_parts()
            .expect("accessor properties have accessor state");
        return match get {
            Some(getter) => {
                env.check_call_entry()?;
                call_function(getter, receiver, Vec::new(), env, false)
            }
            None => Ok(Value::undefined()),
        };
    }
    Ok(property.value)
}
