//! Authoritative ES2025 `[[Delete]]` internal method across all receivers.
//!
//! Used by the VM `delete` operator (`vm_props`), `Reflect.deleteProperty`,
//! `Proxy` fallback forwarding, and `JSON.parse` reviver property deletion so
//! exotic receivers (`TypedArray`, `Array`, `Function`, `String`, `Proxy`,
//! `globalThis`) cannot diverge across entry points.

use crate::{PropertyKey, RuntimeError, Value};

/// Executes `target.[[Delete]](key)` and returns whether the deletion succeeded.
///
/// Rejects `null` and `undefined` with a `TypeError`. Callers that require an
/// object target (e.g. `Reflect.deleteProperty`) validate the target beforehand.
pub(crate) fn delete_property_key(
    target: Value,
    key: &PropertyKey,
    env: &mut crate::context::Context<'_>,
) -> Result<bool, RuntimeError> {
    match target.into_owned() {
        crate::ValueOwned::Object(object) if crate::symbol::is_symbol_primitive(&object) => {
            Ok(true)
        }
        crate::ValueOwned::Object(object) => match key {
            PropertyKey::Index(idx) => {
                if crate::typed_array::is_typed_array_object(&object) {
                    return Ok(crate::typed_array::delete_integer_indexed_element(
                        &object,
                        *idx as usize,
                    ));
                }
                Ok(object.delete_own_index_property(*idx))
            }
            PropertyKey::String(key) => {
                if crate::typed_array::is_typed_array_object(&object)
                    && let Some(ascii) = key.as_ascii()
                    && let crate::typed_array::IndexedDelete::Handled(success) =
                        crate::typed_array::delete_indexed_element(&object, ascii)
                {
                    return Ok(success);
                }
                let deleted = object.delete_own_property_js(key);
                if deleted {
                    env.forget_deleted_global_object_js_property(&object, key);
                }
                Ok(deleted)
            }
            PropertyKey::Symbol(symbol) => Ok(object.delete_own_symbol_property(symbol)),
        },
        crate::ValueOwned::Proxy(proxy) => crate::proxy::proxy_delete_property(proxy, key, env),
        crate::ValueOwned::Map(map) => delete_property_key(Value::object(map.object()), key, env),
        crate::ValueOwned::Set(set) => delete_property_key(Value::object(set.object()), key, env),
        crate::ValueOwned::Array(elements) => Ok(match key {
            PropertyKey::Index(idx) => elements.delete_index(*idx as usize),
            PropertyKey::String(key) => elements.delete_js_property(key),
            PropertyKey::Symbol(symbol) => elements.delete_own_symbol_property(symbol),
        }),
        crate::ValueOwned::Function(function) => Ok(match key {
            PropertyKey::Index(idx) => {
                let name = PropertyKey::index_to_js_string(*idx);
                crate::function_delete_own_js_property(&function, &name)
            }
            PropertyKey::String(key) => crate::function_delete_own_js_property(&function, key),
            PropertyKey::Symbol(symbol) => {
                crate::function_delete_own_symbol_property(&function, symbol)
            }
        }),
        crate::ValueOwned::String(s) => match key {
            PropertyKey::Index(idx) => Ok((*idx as usize) >= s.len_units()),
            PropertyKey::String(key) => {
                // String exotic objects have non-configurable `length` and indexed characters.
                if key.eq_str("length") {
                    return Ok(false);
                }
                if let Some(index) = key.as_ascii().and_then(|ascii| {
                    (!ascii.is_empty()
                        && ascii.bytes().all(|b| b.is_ascii_digit())
                        && (ascii.len() == 1 || !ascii.starts_with('0')))
                    .then(|| ascii.parse::<usize>().ok())
                    .flatten()
                }) {
                    Ok(index >= s.len_units())
                } else {
                    Ok(true)
                }
            }
            PropertyKey::Symbol(_) => Ok(true),
        },
        crate::ValueOwned::Null | crate::ValueOwned::Undefined => Err(RuntimeError {
            thrown: None,
            message: "TypeError: cannot delete property of null or undefined".to_owned(),
        }),
        crate::ValueOwned::Boolean(_)
        | crate::ValueOwned::Number(_)
        | crate::ValueOwned::BigInt(_) => Ok(true),
    }
}
