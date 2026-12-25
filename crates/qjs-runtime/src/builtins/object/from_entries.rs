use std::collections::HashMap;

use crate::conversion::arg;
use crate::property::is_object_value;
use crate::{
    ObjectRef, Property, PropertyKey, RuntimeError, Value, object_prototype, property_value_key,
    symbol, to_property_key_value,
};

/// `Object.fromEntries ( iterable )` -- ES2025 20.1.2.8
///
/// Drives synchronous iteration via `for_each_sync_iterable_with_method`, which
/// takes the dense array fast path when the iterable is an ordinary `Array`
/// using the native array iterator and falls back to the full iterator
/// protocol (including `IteratorClose` on abrupt completion) otherwise.
pub(crate) fn native_object_from_entries(
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let iterable = arg(argument_values, 0);

    let Some(iterator_symbol) = symbol::iterator_symbol(env) else {
        return Err(RuntimeError::msg(
            "Object.fromEntries iterator symbol is unavailable",
        ));
    };
    let iterator_method =
        property_value_key(iterable.clone(), &PropertyKey::Symbol(iterator_symbol), env)?;
    if !crate::function::is_callable_value(&iterator_method) {
        return Err(RuntimeError::type_error(
            "Object.fromEntries requires an iterable argument",
        ));
    }

    let result =
        ObjectRef::with_prototype(HashMap::new(), object_prototype(env), env.realm().atoms());

    crate::iterator::for_each_sync_iterable_with_method(
        iterable,
        iterator_method,
        env,
        |_index, entry, env| {
            if !is_object_value(&entry) {
                return Err(RuntimeError::type_error(
                    "Object.fromEntries entry must be an object",
                ));
            }
            let raw_key = crate::property::property_index_value(entry.clone(), 0, env)?;
            let value = crate::property::property_index_value(entry, 1, env)?;
            match to_property_key_value(raw_key, env)? {
                PropertyKey::Index(idx) => {
                    result.define_index_property(idx, Property::enumerable(value));
                }
                PropertyKey::String(key) => {
                    result.define_js_property(&key, Property::enumerable(value));
                }
                PropertyKey::Symbol(symbol) => {
                    result.define_symbol_property(symbol, Property::enumerable(value));
                }
            }
            Ok(())
        },
    )?;

    Ok(Value::object(result))
}
