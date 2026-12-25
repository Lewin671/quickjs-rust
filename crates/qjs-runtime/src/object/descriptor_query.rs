use std::collections::HashMap;

use crate::property::{observable_own_property_descriptor, own_property_keys_all};
use crate::{
    ObjectRef, Property, PropertyKey, RuntimeError, Value, object_prototype, to_property_key_value,
};

use super::{
    descriptor_record::property_descriptor_object, enumeration::require_object_coercible_arg,
};

pub(crate) fn native_object_get_own_property_descriptor(
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let target = require_object_coercible_arg(argument_values, "Object.getOwnPropertyDescriptor")?;
    let key = to_property_key_value(
        argument_values
            .get(1)
            .cloned()
            .unwrap_or(Value::undefined()),
        env,
    )?;
    let Some(property) = observable_own_property_descriptor(target, &key, env)? else {
        return Ok(Value::undefined());
    };
    Ok(Value::object(property_descriptor_object(
        property,
        object_prototype(env),
        env.realm().atoms(),
    )))
}

pub(crate) fn native_object_get_own_property_descriptors(
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let target = require_object_coercible_arg(argument_values, "Object.getOwnPropertyDescriptors")?;
    let prototype = object_prototype(env);
    let result = ObjectRef::with_prototype(HashMap::new(), prototype.clone(), env.realm().atoms());
    let keys = own_property_keys_all(target.clone(), env)?;
    for key in keys {
        let Some(property) = observable_own_property_descriptor(target.clone(), &key, env)? else {
            continue;
        };
        let descriptor = Value::object(property_descriptor_object(
            property,
            prototype.clone(),
            env.realm().atoms(),
        ));
        match key {
            PropertyKey::Index(idx) => {
                result.define_index_property(idx, Property::enumerable(descriptor));
            }
            PropertyKey::String(name) => {
                result.define_js_property(&name, Property::enumerable(descriptor));
            }
            PropertyKey::Symbol(symbol) => {
                result.define_symbol_property(symbol, Property::enumerable(descriptor));
            }
        }
    }
    Ok(Value::object(result))
}
