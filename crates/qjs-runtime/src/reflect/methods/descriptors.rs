use crate::reflect::target::ensure_reflect_object_target;
use crate::{RuntimeError, Value, object};

pub(crate) fn native_reflect_define_property(
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let target = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    ensure_reflect_object_target(&target, "Reflect.defineProperty")?;
    let key = crate::to_property_key_value(
        argument_values
            .get(1)
            .cloned()
            .unwrap_or(Value::undefined()),
        env,
    )?;
    let descriptor = object::to_property_descriptor_record(
        argument_values
            .get(2)
            .cloned()
            .unwrap_or(Value::undefined()),
        env,
    )?;

    Ok(Value::boolean(
        object::define_property_descriptor_on_value_key(target, key, descriptor, env)?,
    ))
}

pub(crate) fn native_reflect_delete_property(
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let target = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    ensure_reflect_object_target(&target, "Reflect.deleteProperty")?;
    let key = crate::to_property_key_value(
        argument_values
            .get(1)
            .cloned()
            .unwrap_or(Value::undefined()),
        env,
    )?;

    let success = match target.into_owned() {
        crate::ValueOwned::Object(object) => {
            let deleted = delete_object_property(object.clone(), &key);
            if deleted && let crate::PropertyKey::String(name) = &key {
                env.forget_deleted_global_object_js_property(&object, name);
            }
            deleted
        }
        crate::ValueOwned::Proxy(proxy) => crate::proxy::proxy_delete_property(proxy, &key, env)?,
        crate::ValueOwned::Map(map) => delete_object_property(map.object(), &key),
        crate::ValueOwned::Set(set) => delete_object_property(set.object(), &key),
        crate::ValueOwned::Function(function) => match key {
            crate::PropertyKey::String(key) => {
                crate::function_delete_own_js_property(&function, &key)
            }
            crate::PropertyKey::Symbol(_) => true,
        },
        crate::ValueOwned::Array(elements) => match key {
            crate::PropertyKey::String(key) => {
                if key.eq_str("length") {
                    false
                } else if let Some(index) = key.as_ascii().and_then(crate::array_index_property_key)
                {
                    elements.delete_index(index)
                } else {
                    elements.delete_js_property(&key)
                }
            }
            crate::PropertyKey::Symbol(symbol) => elements.delete_own_symbol_property(&symbol),
        },
        crate::ValueOwned::String(_)
        | crate::ValueOwned::Number(_)
        | crate::ValueOwned::BigInt(_)
        | crate::ValueOwned::Boolean(_)
        | crate::ValueOwned::Null
        | crate::ValueOwned::Undefined => {
            unreachable!("target was validated before property deletion")
        }
    };

    Ok(Value::boolean(success))
}

fn delete_object_property(object: crate::ObjectRef, key: &crate::PropertyKey) -> bool {
    match key {
        crate::PropertyKey::String(key) => {
            if crate::typed_array::is_typed_array_object(&object)
                && let Some(ascii) = key.as_ascii()
                && let crate::typed_array::IndexedDelete::Handled(success) =
                    crate::typed_array::delete_indexed_element(&object, ascii)
            {
                return success;
            }
            object.delete_own_property_js(key)
        }
        crate::PropertyKey::Symbol(symbol) => object.delete_own_symbol_property(symbol),
    }
}

pub(crate) fn native_reflect_get_own_property_descriptor(
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let target = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    ensure_reflect_object_target(&target, "Reflect.getOwnPropertyDescriptor")?;
    object::native_object_get_own_property_descriptor(argument_values, env)
}
