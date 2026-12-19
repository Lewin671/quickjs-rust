use crate::{
    ArrayRef, JsString, Property, PropertyKey, RuntimeError, Value, array_own_property_keys,
    array_own_property_names, function_own_property_keys, function_own_property_names,
    function_own_property_symbols, property_value_key, to_property_key_value,
};

use super::descriptor::own_property_descriptor_key;

pub(crate) fn native_object_keys(
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let target = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    if matches!(
        target.view(),
        crate::ValueView::Null | crate::ValueView::Undefined
    ) {
        return Err(RuntimeError {
            thrown: None,
            message: "Object.keys target must not be null or undefined".to_owned(),
        });
    }

    let keys = enumerable_property_keys(target, env)?;
    Ok(Value::array(ArrayRef::new(
        env.realm(),
        keys.into_iter().map(Value::string).collect(),
    )))
}

pub(crate) fn native_object_values(
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let target = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    if matches!(
        target.view(),
        crate::ValueView::Null | crate::ValueView::Undefined
    ) {
        return Err(RuntimeError {
            thrown: None,
            message: "Object.values target must not be null or undefined".to_owned(),
        });
    }

    let entries = enumerable_property_entries(target, env)?;
    Ok(Value::array(ArrayRef::new(
        env.realm(),
        entries.into_iter().map(|(_, value)| value).collect(),
    )))
}

pub(crate) fn native_object_entries(
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let target = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    if matches!(
        target.view(),
        crate::ValueView::Null | crate::ValueView::Undefined
    ) {
        return Err(RuntimeError {
            thrown: None,
            message: "Object.entries target must not be null or undefined".to_owned(),
        });
    }

    let entries = enumerable_property_entries(target, env)?;
    Ok(Value::array(ArrayRef::new(
        env.realm(),
        entries
            .into_iter()
            .map(|(key, value)| {
                Value::array(ArrayRef::new(env.realm(), vec![Value::string(key), value]))
            })
            .collect(),
    )))
}

pub(crate) fn native_object_get_own_property_names(
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let target = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    if matches!(
        target.view(),
        crate::ValueView::Null | crate::ValueView::Undefined
    ) {
        return Err(RuntimeError {
            thrown: None,
            message: "Object.getOwnPropertyNames target must not be null or undefined".to_owned(),
        });
    }
    // GetOwnPropertyKeys runs O.[[OwnPropertyKeys]] (with the Proxy ownKeys
    // invariants over both string and symbol keys) and then filters to strings.
    let names = if let crate::ValueView::Proxy(proxy) = (target).view() {
        crate::proxy::proxy_own_keys(proxy.clone(), env)?
            .into_iter()
            .filter_map(|key| match key {
                PropertyKey::Index(idx) => {
                    Some(Value::string(PropertyKey::index_to_js_string(idx)))
                }
                PropertyKey::String(name) => Some(Value::string(name)),
                PropertyKey::Symbol(_) => None,
            })
            .collect()
    } else {
        own_property_names(target)
            .into_iter()
            .map(Value::string)
            .collect()
    };
    Ok(Value::array(ArrayRef::new(env.realm(), names)))
}

pub(crate) fn native_object_get_own_property_symbols(
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let target = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    if matches!(
        target.view(),
        crate::ValueView::Null | crate::ValueView::Undefined
    ) {
        return Err(RuntimeError {
            thrown: None,
            message: "Object.getOwnPropertySymbols target must not be null or undefined".to_owned(),
        });
    }
    let symbols = if let crate::ValueView::Proxy(proxy) = (target).view() {
        crate::proxy::proxy_own_keys(proxy.clone(), env)?
            .into_iter()
            .filter_map(|key| match key {
                PropertyKey::Symbol(symbol) => Some(Value::object(symbol)),
                PropertyKey::Index(_) | PropertyKey::String(_) => None,
            })
            .collect()
    } else {
        own_property_symbols(target)
            .into_iter()
            .map(Value::object)
            .collect()
    };
    Ok(Value::array(ArrayRef::new(env.realm(), symbols)))
}

pub(crate) fn native_object_has_own(
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let target = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    if matches!(
        target.view(),
        crate::ValueView::Null | crate::ValueView::Undefined
    ) {
        return Err(RuntimeError {
            thrown: None,
            message: "Object.hasOwn target must not be null or undefined".to_owned(),
        });
    }

    let key = to_property_key_value(
        argument_values
            .get(1)
            .cloned()
            .unwrap_or(Value::undefined()),
        env,
    )?;
    Ok(Value::boolean(
        observable_own_property_descriptor(target, &key, env)?.is_some(),
    ))
}

pub(crate) fn enumerable_property_entries(
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Vec<(JsString, Value)>, RuntimeError> {
    let keys = own_property_keys_for_enumeration(value.clone(), false, env)?;
    let mut entries = Vec::with_capacity(keys.len());
    for key in keys {
        let Some(name) = key.to_js_string() else {
            continue;
        };
        if let Some(Property {
            enumerable: true, ..
        }) = observable_own_property_descriptor(value.clone(), &key, env)?
        {
            let property = property_value_key(value.clone(), &key, env)?;
            entries.push((name, property));
        }
    }
    Ok(entries)
}

pub(crate) fn enumerable_property_entries_with_symbols(
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Vec<(PropertyKey, Value)>, RuntimeError> {
    let keys = own_property_keys_for_enumeration(value.clone(), true, env)?;
    let mut entries = Vec::with_capacity(keys.len());
    for key in keys {
        if let Some(Property { enumerable, .. }) =
            observable_own_property_descriptor(value.clone(), &key, env)?
            && enumerable
        {
            let property = property_value_key(value.clone(), &key, env)?;
            entries.push((key, property));
        }
    }
    Ok(entries)
}

/// Like [`enumerable_property_entries_with_symbols`], but for object-rest
/// destructuring (`{ ...rest }`): a key listed in `excluded` is skipped
/// *before* its `[[GetOwnProperty]]` is observed. CopyDataProperties (ES2023
/// 7.3.25 step 4) only invokes `[[GetOwnProperty]]` on keys not in the excluded
/// set, so a Proxy `getOwnPropertyDescriptor` trap (or an accessor) must not run
/// for an excluded key.
pub(crate) fn enumerable_property_entries_excluding(
    value: Value,
    excluded: &[PropertyKey],
    env: &mut crate::context::Context<'_>,
) -> Result<Vec<(PropertyKey, Value)>, RuntimeError> {
    let keys = own_property_keys_for_enumeration(value.clone(), true, env)?;
    let mut entries = Vec::with_capacity(keys.len());
    for key in keys {
        if excluded
            .iter()
            .any(|excluded_key| property_keys_equal(excluded_key, &key))
        {
            continue;
        }
        if let Some(Property { enumerable, .. }) =
            observable_own_property_descriptor(value.clone(), &key, env)?
            && enumerable
        {
            let property = property_value_key(value.clone(), &key, env)?;
            entries.push((key, property));
        }
    }
    Ok(entries)
}

fn property_keys_equal(left: &PropertyKey, right: &PropertyKey) -> bool {
    match (left, right) {
        (PropertyKey::Index(left), PropertyKey::Index(right)) => left == right,
        (PropertyKey::String(left), PropertyKey::String(right)) => left == right,
        (PropertyKey::Index(idx), PropertyKey::String(_)) => right.as_array_index() == Some(*idx),
        (PropertyKey::String(_), PropertyKey::Index(idx)) => left.as_array_index() == Some(*idx),
        (PropertyKey::Symbol(left), PropertyKey::Symbol(right)) => left.ptr_eq(right),
        _ => false,
    }
}

fn enumerable_property_keys(
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Vec<JsString>, RuntimeError> {
    if let crate::ValueView::Object(object) = value.view()
        && object.named_kind() == Some(0)
    {
        return Ok(object.own_property_keys());
    }
    let keys = own_property_keys_for_enumeration(value.clone(), false, env)?;
    let mut enumerable = Vec::with_capacity(keys.len());
    for key in keys {
        let Some(name) = key.to_js_string() else {
            continue;
        };
        if let Some(Property {
            enumerable: true, ..
        }) = observable_own_property_descriptor(value.clone(), &key, env)?
        {
            enumerable.push(name);
        }
    }
    Ok(enumerable)
}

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

pub(crate) fn observable_own_property_descriptor(
    value: Value,
    key: &PropertyKey,
    env: &mut crate::context::Context<'_>,
) -> Result<Option<Property>, RuntimeError> {
    if let crate::ValueView::Proxy(proxy) = (value).view() {
        return crate::proxy::proxy_get_own_property_descriptor(
            proxy.clone(),
            key,
            env,
            |target, env| own_property_descriptor_key(target, key, env),
        );
    }

    own_property_descriptor_key(value, key, env)
}

pub(crate) fn own_property_keys(value: Value) -> Vec<JsString> {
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

pub(crate) fn own_property_symbols(value: Value) -> Vec<crate::ObjectRef> {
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
