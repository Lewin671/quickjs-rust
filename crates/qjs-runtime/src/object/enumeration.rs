use crate::property::{
    observable_own_property_descriptor, own_property_keys_for_enumeration, own_property_names,
    own_property_symbols,
};
use crate::{
    ArrayRef, JsString, Property, PropertyKey, RuntimeError, Value, property_value_key,
    to_property_key_value,
};

pub(super) fn require_object_coercible_arg(
    argument_values: &[Value],
    method: &str,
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
            message: format!("{method} target must not be null or undefined"),
        });
    }
    Ok(target)
}

pub(crate) fn native_object_keys(
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let target = require_object_coercible_arg(argument_values, "Object.keys")?;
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
    let target = require_object_coercible_arg(argument_values, "Object.values")?;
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
    let target = require_object_coercible_arg(argument_values, "Object.entries")?;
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
    let target = require_object_coercible_arg(argument_values, "Object.getOwnPropertyNames")?;
    // GetOwnPropertyKeys runs O.[[OwnPropertyKeys]] (with Proxy ownKeys
    // invariants over both string and symbol keys) and then filters to strings.
    let names = if let crate::ValueView::Proxy(proxy) = target.view() {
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
    let target = require_object_coercible_arg(argument_values, "Object.getOwnPropertySymbols")?;
    let symbols = if let crate::ValueView::Proxy(proxy) = target.view() {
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
    let target = require_object_coercible_arg(argument_values, "Object.hasOwn")?;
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
    enumerable_property_entries_excluding(value, &[], env)
}

/// Like [`enumerable_property_entries_with_symbols`], but for object-rest
/// destructuring (`{ ...rest }`): a key listed in `excluded` is skipped
/// *before* its `[[GetOwnProperty]]` is observed.
pub(crate) fn enumerable_property_entries_excluding(
    value: Value,
    excluded: &[PropertyKey],
    env: &mut crate::context::Context<'_>,
) -> Result<Vec<(PropertyKey, Value)>, RuntimeError> {
    let keys = own_property_keys_for_enumeration(value.clone(), true, env)?;
    let mut entries = Vec::with_capacity(keys.len());
    for key in keys {
        if !excluded.is_empty()
            && excluded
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
