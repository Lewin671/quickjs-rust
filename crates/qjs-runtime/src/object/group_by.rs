use std::collections::HashMap;

use crate::{
    ArrayRef, ObjectRef, Property, PropertyKey, RuntimeError, Value,
    array::iterable_values_with_env, to_property_key_value,
};

pub(crate) fn native_object_group_by(
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let items = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    let callback = argument_values
        .get(1)
        .cloned()
        .unwrap_or(Value::undefined());
    if !matches!(callback.view(), crate::ValueView::Function(_)) {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: Object.groupBy callback must be callable".to_owned(),
        });
    }

    let result = ObjectRef::with_prototype(HashMap::new(), None, env.realm().atoms());
    for (index, value) in iterable_values_with_env(items, "Object.groupBy", env)?
        .into_iter()
        .enumerate()
    {
        let key = crate::call_function(
            callback.clone(),
            Value::undefined(),
            vec![value.clone(), Value::number(index as f64)],
            env,
            false,
        )?;
        let key = to_property_key_value(key, env)?;
        append_group(env.realm(), &result, key, value);
    }

    Ok(Value::object(result))
}

fn append_group(
    realm: &crate::function::Realm,
    result: &ObjectRef,
    key: PropertyKey,
    value: Value,
) {
    match key {
        PropertyKey::Index(idx) => {
            match result
                .own_index_property(idx)
                .map(|property| property.value)
                .map(crate::Value::into_owned)
            {
                Some(crate::ValueOwned::Array(group)) => {
                    let _ = group.set(group.len(), value);
                }
                _ => result.define_index_property(
                    idx,
                    Property::enumerable(group_array(realm, value, &result.domain())),
                ),
            }
        }
        PropertyKey::String(key) => {
            match result
                .own_property_js(&key)
                .map(|property| property.value)
                .map(crate::Value::into_owned)
            {
                Some(crate::ValueOwned::Array(group)) => {
                    let _ = group.set(group.len(), value);
                }
                _ => result.define_js_property(
                    &key,
                    Property::enumerable(group_array(realm, value, &result.domain())),
                ),
            }
        }
        PropertyKey::Symbol(symbol) => {
            match (result
                .own_symbol_property(&symbol)
                .map(|property| property.value))
            .map(crate::Value::into_owned)
            {
                Some(crate::ValueOwned::Array(group)) => {
                    let _ = group.set(group.len(), value);
                }
                _ => result.define_symbol_property(
                    symbol,
                    Property::enumerable(group_array(realm, value, &result.domain())),
                ),
            }
        }
    }
}

fn group_array(
    realm: &crate::function::Realm,
    value: Value,
    _domain: &crate::property::atom::AtomDomain,
) -> Value {
    Value::array(ArrayRef::new(realm, vec![value]))
}
