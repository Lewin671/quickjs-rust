use crate::{Property, RuntimeError, Value, call_function};

mod array;
pub(crate) mod atom;
mod delete;
mod function;
pub(crate) mod indexed;
mod integrity;
mod key;
pub(crate) mod mega_cache;
mod own_keys;
mod prototype;
mod set;

pub(crate) use array::{
    array_has_own_index_property, array_has_own_js_property, array_own_index_property_descriptor,
    array_own_js_property_descriptor, array_own_property_descriptor, array_own_property_keys,
    array_own_property_names,
};
pub(crate) use delete::delete_property_key;
pub(crate) use function::{
    function_delete_own_js_property, function_delete_own_symbol_property,
    function_own_js_property_descriptor, function_own_property_keys, function_own_property_names,
    function_own_property_symbols, function_own_symbol_property_descriptor,
};
pub(crate) use indexed::{
    create_index_data_property, delete_index_property, get_present_index_property,
    property_index_value, set_index_property,
};
pub(crate) use integrity::{
    ordinary_prevent_extensions, ordinary_value_is_extensible, prevent_extensions,
    prevent_extensions_typed_array_object, value_is_extensible,
};
pub(crate) use key::{PropertyKey, to_property_key_value, try_to_property_key_without_coercion};
pub(crate) use own_keys::{
    observable_own_property_descriptor, own_property_keys_all, own_property_keys_for_enumeration,
    own_property_names, own_property_symbols,
};
pub(crate) use prototype::{
    array_as_prototype_slot, array_prototype, constructor_named_prototype,
    function_constructor_as_prototype_slot, function_intrinsic_prototype_slot, function_prototype,
    function_prototype_chain_js_descriptor, get_function_realm, get_prototype_from_constructor,
    get_prototype_of_coerced, get_prototype_of_object, inherited_primitive_prototype_js_descriptor,
    is_object_value, native_construct_prototype_slot, object_prototype, ordinary_set_prototype_of,
    prototype_slot_from_value, prototype_value_to_slot, set_prototype_of, string_prototype,
    value_prototype_slot,
};
pub(crate) use set::{SetStep, apply_set_step, ordinary_set};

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
    let mut current = value;
    let mut hops: u32 = 0;
    loop {
        if hops != 0 && (hops & 0xff) == 0 {
            env.poll_interrupt()?;
        }
        let next_prototype = match current.into_owned() {
            crate::ValueOwned::Object(object) => {
                match object_has_own_property_step(&object, property_key) {
                    HasStep::Found(result) => return Ok(result),
                    HasStep::Continue => object.prototype_slot(),
                }
            }
            crate::ValueOwned::Map(map) => {
                let object = map.object_ref();
                match object_has_own_property_step(object, property_key) {
                    HasStep::Found(result) => return Ok(result),
                    HasStep::Continue => object.prototype_slot(),
                }
            }
            crate::ValueOwned::Set(set) => {
                let object = set.object_ref();
                match object_has_own_property_step(object, property_key) {
                    HasStep::Found(result) => return Ok(result),
                    HasStep::Continue => object.prototype_slot(),
                }
            }
            crate::ValueOwned::Proxy(proxy) => {
                return crate::proxy::proxy_has(proxy, property_key, env);
            }
            crate::ValueOwned::Array(elements) => {
                let own = match property_key {
                    PropertyKey::Index(idx) => {
                        array_has_own_index_property(&elements, *idx as usize)
                    }
                    PropertyKey::String(key) => array_has_own_js_property(&elements, key),
                    PropertyKey::Symbol(symbol) => elements.symbol_property(symbol).is_some(),
                };
                if own {
                    return Ok(true);
                }
                elements.effective_prototype_slot(env)
            }
            crate::ValueOwned::Function(function) => {
                let own = match property_key {
                    PropertyKey::Index(idx) => {
                        let key = PropertyKey::index_to_js_string(*idx);
                        function_own_js_property_descriptor(&function, &key).is_some()
                    }
                    PropertyKey::String(key) => {
                        function_own_js_property_descriptor(&function, key).is_some()
                    }
                    PropertyKey::Symbol(symbol) => function.has_own_symbol_property(symbol),
                };
                if own {
                    return Ok(true);
                }
                match function.internal_prototype_slot() {
                    Some(slot) => slot,
                    None => function_intrinsic_prototype_slot(env),
                }
            }
            crate::ValueOwned::String(_)
            | crate::ValueOwned::Number(_)
            | crate::ValueOwned::BigInt(_)
            | crate::ValueOwned::Boolean(_)
            | crate::ValueOwned::Null
            | crate::ValueOwned::Undefined => {
                return Err(RuntimeError {
                    thrown: None,
                    message: "property target must be an object".to_owned(),
                });
            }
        };
        let Some(prototype) = next_prototype else {
            return Ok(false);
        };
        current = prototype.into_value();
        hops = hops.wrapping_add(1);
    }
}

enum HasStep {
    Found(bool),
    Continue,
}

fn object_has_own_property_step(object: &crate::ObjectRef, property_key: &PropertyKey) -> HasStep {
    match property_key {
        PropertyKey::Index(idx) => {
            if crate::typed_array::is_typed_array_object(object) {
                return HasStep::Found(crate::typed_array::is_valid_integer_index(
                    object,
                    *idx as usize,
                ));
            }
            if object.has_own_index_property_at(*idx) {
                return HasStep::Found(true);
            }
        }
        PropertyKey::String(key) => {
            if crate::typed_array::is_typed_array_object(object)
                && let Some(ascii) = key.as_ascii()
            {
                return match crate::typed_array::indexed_element_value(object, ascii) {
                    crate::typed_array::IndexedRead::Present(_) => HasStep::Found(true),
                    crate::typed_array::IndexedRead::Missing => HasStep::Found(false),
                    crate::typed_array::IndexedRead::NotIndexed => {
                        if object.has_own_property_js(key) {
                            HasStep::Found(true)
                        } else {
                            HasStep::Continue
                        }
                    }
                };
            }
            if object.has_own_property_js(key) {
                return HasStep::Found(true);
            }
        }
        PropertyKey::Symbol(symbol) => {
            if object.has_own_symbol_property(symbol) {
                return HasStep::Found(true);
            }
        }
    }
    HasStep::Continue
}

pub(crate) fn own_or_inherited_js_descriptor(
    value: Value,
    key: &crate::JsString,
) -> Option<Property> {
    let mut current = value;
    loop {
        match current.into_owned() {
            crate::ValueOwned::Object(object) => return object.property_js(key),
            crate::ValueOwned::Map(map) => return map.object_ref().property_js(key),
            crate::ValueOwned::Set(set) => return set.object_ref().property_js(key),
            crate::ValueOwned::Array(elements) => {
                return crate::array_own_js_property_descriptor(&elements, key).or_else(|| {
                    elements
                        .prototype_slot_override()
                        .and_then(|slot| slot)
                        .and_then(|prototype| prototype.property_js(key))
                });
            }
            crate::ValueOwned::Function(function) => return function.chain_property_js(key),
            crate::ValueOwned::Proxy(proxy) => {
                current = proxy.target_result().ok()?;
            }
            crate::ValueOwned::String(value) => {
                return key.as_ascii().and_then(|ascii| {
                    crate::string::string_own_property_descriptor(&value, ascii)
                });
            }
            crate::ValueOwned::Number(_)
            | crate::ValueOwned::BigInt(_)
            | crate::ValueOwned::Boolean(_)
            | crate::ValueOwned::Null
            | crate::ValueOwned::Undefined => return None,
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
    let mut current = target;
    let mut hops: u32 = 0;
    loop {
        if hops != 0 && (hops & 0xff) == 0 {
            env.poll_interrupt()?;
        }
        let next_prototype = match current.into_owned() {
            crate::ValueOwned::Object(object) if crate::symbol::is_symbol_primitive(&object) => {
                match env.primitive_prototype("Symbol") {
                    Some(prototype) => {
                        current = Value::object(prototype);
                        hops = hops.wrapping_add(1);
                        continue;
                    }
                    None => return Ok(Value::undefined()),
                }
            }
            crate::ValueOwned::Object(object) => {
                match property_key {
                    PropertyKey::Index(idx) => {
                        if crate::typed_array::is_typed_array_object(&object) {
                            return Ok(crate::typed_array::integer_indexed_value(
                                &object,
                                *idx as usize,
                            ));
                        }
                        if object.is_module_namespace_exotic() {
                            let key = PropertyKey::index_to_js_string(*idx);
                            if let Some(property) = object.module_namespace_export_property(&key)? {
                                return property_descriptor_value(Some(property), receiver, env);
                            }
                        }
                    }
                    PropertyKey::String(key) => {
                        if crate::typed_array::is_typed_array_object(&object)
                            && let Some(ascii) = key.as_ascii()
                        {
                            match crate::typed_array::indexed_element_value(&object, ascii) {
                                crate::typed_array::IndexedRead::Present(value) => {
                                    return Ok(*value);
                                }
                                crate::typed_array::IndexedRead::Missing => {
                                    return Ok(Value::undefined());
                                }
                                crate::typed_array::IndexedRead::NotIndexed => {}
                            }
                        }
                        if object.is_module_namespace_exotic()
                            && let Some(property) = object.module_namespace_export_property(key)?
                        {
                            return property_descriptor_value(Some(property), receiver, env);
                        }
                    }
                    PropertyKey::Symbol(_) => {}
                }
                let own = match property_key {
                    PropertyKey::Index(idx) => object.own_index_property(*idx),
                    PropertyKey::String(key) => object.own_property_js(key),
                    PropertyKey::Symbol(symbol) => object.own_symbol_property(symbol),
                };
                if own.is_some() {
                    return property_descriptor_value(own, receiver, env);
                }
                object.prototype_slot()
            }
            crate::ValueOwned::Map(map) => {
                let object = map.object_ref();
                let own = match property_key {
                    PropertyKey::Index(idx) => object.own_index_property(*idx),
                    PropertyKey::String(key) => object.own_property_js(key),
                    PropertyKey::Symbol(symbol) => object.own_symbol_property(symbol),
                };
                if own.is_some() {
                    return property_descriptor_value(own, receiver, env);
                }
                object.prototype_slot()
            }
            crate::ValueOwned::Set(set) => {
                let object = set.object_ref();
                let own = match property_key {
                    PropertyKey::Index(idx) => object.own_index_property(*idx),
                    PropertyKey::String(key) => object.own_property_js(key),
                    PropertyKey::Symbol(symbol) => object.own_symbol_property(symbol),
                };
                if own.is_some() {
                    return property_descriptor_value(own, receiver, env);
                }
                object.prototype_slot()
            }
            crate::ValueOwned::Proxy(proxy) => {
                return crate::proxy::proxy_get(proxy, property_key, receiver, env);
            }
            crate::ValueOwned::Function(function) => {
                let own = match property_key {
                    PropertyKey::Index(idx) => {
                        let key = PropertyKey::index_to_js_string(*idx);
                        function_own_js_property_descriptor(&function, &key)
                    }
                    PropertyKey::String(key) => function_own_js_property_descriptor(&function, key),
                    PropertyKey::Symbol(symbol) => function.own_symbol_property(symbol),
                };
                if own.is_some() {
                    return property_descriptor_value(own, receiver, env);
                }
                match function.internal_prototype_slot() {
                    Some(prototype) => prototype,
                    None => function_intrinsic_prototype_slot(env),
                }
            }
            crate::ValueOwned::Array(elements) => match property_key {
                PropertyKey::Index(idx) => {
                    let index = *idx as usize;
                    if let Some(value) = elements.direct_dense_index_fast(index) {
                        return Ok(value);
                    }
                    if let Some(value) = elements.get(index) {
                        return Ok(value);
                    }
                    if let Some(property) = elements.property_at_index(index) {
                        return property_descriptor_value(Some(property), receiver, env);
                    }
                    elements.effective_prototype_slot(env)
                }
                PropertyKey::String(key) => {
                    if key.eq_str("length") {
                        return Ok(Value::number(elements.len() as f64));
                    }
                    let descriptor = key
                        .as_ascii()
                        .and_then(crate::array_index_property_key)
                        .and_then(|index| elements.get(index).map(Property::enumerable))
                        .or_else(|| elements.property_js(key));
                    if descriptor.is_some() {
                        return property_descriptor_value(descriptor, receiver, env);
                    }
                    elements.effective_prototype_slot(env)
                }
                PropertyKey::Symbol(symbol) => {
                    if let Some(property) = elements.symbol_property(symbol) {
                        return property_descriptor_value(Some(property), receiver, env);
                    }
                    elements.effective_prototype_slot(env)
                }
            },
            crate::ValueOwned::String(value) => {
                return match property_key {
                    PropertyKey::Index(idx) => {
                        if let Some(unit) = value.unit_at(*idx as usize) {
                            return Ok(Value::string(crate::JsString::from_code_unit(unit)));
                        }
                        primitive_prototype_property_value("String", property_key, receiver, env)
                    }
                    PropertyKey::String(key) => {
                        if key.eq_str("length") {
                            Ok(Value::number(value.len_units() as f64))
                        } else if let Some(val) = key
                            .as_ascii()
                            .and_then(|ascii| crate::string::string_property(&value, ascii))
                        {
                            Ok(val)
                        } else {
                            primitive_prototype_property_value(
                                "String",
                                property_key,
                                receiver,
                                env,
                            )
                        }
                    }
                    PropertyKey::Symbol(_) => {
                        primitive_prototype_property_value("String", property_key, receiver, env)
                    }
                };
            }
            crate::ValueOwned::Boolean(_) => {
                return primitive_prototype_property_value("Boolean", property_key, receiver, env);
            }
            crate::ValueOwned::Number(_) => {
                return primitive_prototype_property_value("Number", property_key, receiver, env);
            }
            crate::ValueOwned::BigInt(_) => {
                return primitive_prototype_property_value("BigInt", property_key, receiver, env);
            }
            crate::ValueOwned::Null | crate::ValueOwned::Undefined => {
                return Ok(Value::undefined());
            }
        };
        let Some(prototype) = next_prototype else {
            return Ok(Value::undefined());
        };
        current = prototype.into_value();
        hops = hops.wrapping_add(1);
    }
}

fn primitive_prototype_property_value(
    name: &str,
    property_key: &PropertyKey,
    receiver: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    match env.primitive_prototype(name) {
        Some(prototype) => {
            property_value_key_with_receiver(Value::object(prototype), property_key, receiver, env)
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
