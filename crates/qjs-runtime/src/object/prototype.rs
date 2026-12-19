use crate::{
    PropertyKey, RuntimeError, Value, array_as_prototype_slot, array_has_own_js_property,
    array_prototype, bigint, boolean, call_function, date, error,
    function_own_js_property_descriptor, number, object, property_value, property_value_key,
    regexp, string, symbol, to_property_key_value, value_prototype_slot,
};

use super::descriptor::own_property_descriptor_key;
use crate::Property;
use crate::object::PropertyDescriptor;

pub(crate) fn native_object_get_prototype_of(
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    if let Some(crate::ValueView::Proxy(proxy)) = argument_values.first().as_ref().map(|v| v.view())
    {
        return crate::proxy::proxy_get_prototype_of(proxy.clone(), env);
    }
    match argument_values.first().as_ref().map(|v| v.view()) {
        Some(crate::ValueView::Object(object)) if symbol::is_symbol_primitive(object) => {
            Ok(constructor_prototype_value("Symbol", env))
        }
        Some(crate::ValueView::Object(object)) => Ok(object
            .prototype_slot()
            .map(|prototype| prototype.to_value())
            .unwrap_or(Value::null())),
        Some(crate::ValueView::Map(map)) => Ok(map
            .object()
            .prototype_slot()
            .map(|prototype| prototype.to_value())
            .unwrap_or(Value::null())),
        Some(crate::ValueView::Set(set)) => Ok(set
            .object()
            .prototype_slot()
            .map(|prototype| prototype.to_value())
            .unwrap_or(Value::null())),
        Some(crate::ValueView::Array(elements)) => Ok(match elements.prototype_slot_override() {
            Some(slot) => slot
                .map(|prototype| prototype.to_value())
                .unwrap_or(Value::null()),
            None => array_prototype(env)
                .map(Value::object)
                .unwrap_or(Value::null()),
        }),
        Some(crate::ValueView::Function(function)) => {
            Ok(value_prototype_slot(Value::function(function.clone()), env)
                .map(|prototype| prototype.to_value())
                .unwrap_or(Value::null()))
        }
        Some(crate::ValueView::Boolean(_)) => Ok(constructor_prototype_value("Boolean", env)),
        Some(crate::ValueView::BigInt(_)) => Ok(constructor_prototype_value("BigInt", env)),
        Some(crate::ValueView::Number(_)) => Ok(constructor_prototype_value("Number", env)),
        Some(crate::ValueView::String(_)) => Ok(constructor_prototype_value("String", env)),
        _ => Err(RuntimeError {
            thrown: None,
            message: "Object.getPrototypeOf target must be an object".to_owned(),
        }),
    }
}

/// Converts a JavaScript prototype value (object or null) into a `Prototype`
/// slot, erroring on anything that is not an object or null.
fn prototype_slot_from_value(
    prototype: Value,
    operation: &str,
    env: &crate::context::Context<'_>,
) -> Result<Option<crate::Prototype>, RuntimeError> {
    match prototype.into_owned() {
        crate::ValueOwned::Object(prototype) if symbol::is_symbol_primitive(&prototype) => {
            Err(RuntimeError {
                thrown: None,
                message: format!("{operation} prototype must be an object or null"),
            })
        }
        crate::ValueOwned::Object(prototype) => Ok(Some(crate::Prototype::Object(prototype))),
        crate::ValueOwned::Array(array) => Ok(Some(array_as_prototype_slot(&array, env))),
        crate::ValueOwned::Function(function) => Ok(Some(crate::Prototype::Function(function))),
        crate::ValueOwned::Proxy(proxy) => Ok(Some(crate::Prototype::Proxy(proxy))),
        crate::ValueOwned::Map(map) => Ok(Some(crate::Prototype::Map(map))),
        crate::ValueOwned::Set(set) => Ok(Some(crate::Prototype::Set(set))),
        crate::ValueOwned::Null => Ok(None),
        _ => Err(RuntimeError {
            thrown: None,
            message: format!("{operation} prototype must be an object or null"),
        }),
    }
}

/// Ordinary `[[SetPrototypeOf]]` over a value (forwarding through a Proxy to its
/// target), returning whether the assignment succeeded. Does not invoke traps.
pub(crate) fn ordinary_set_prototype_of(
    target: &Value,
    prototype: Value,
    env: &crate::context::Context<'_>,
) -> Result<bool, RuntimeError> {
    let prototype = prototype_slot_from_value(prototype, "Object.setPrototypeOf", env)?;
    let mut current = target.clone();
    loop {
        match current.into_owned() {
            crate::ValueOwned::Object(object) if symbol::is_symbol_primitive(&object) => {
                return Ok(true);
            }
            crate::ValueOwned::Object(object) => {
                return Ok(object.set_prototype_slot(prototype).is_ok());
            }
            crate::ValueOwned::Map(map) => {
                return Ok(map.object_ref().set_prototype_slot(prototype).is_ok());
            }
            crate::ValueOwned::Set(set) => {
                return Ok(set.object_ref().set_prototype_slot(prototype).is_ok());
            }
            crate::ValueOwned::Proxy(proxy) => {
                current = proxy.target();
            }
            crate::ValueOwned::Array(elements) => {
                return Ok(elements.set_prototype_slot(prototype).is_ok());
            }
            crate::ValueOwned::Function(function) => {
                return Ok(function.set_internal_prototype_slot(prototype).is_ok());
            }
            crate::ValueOwned::String(_)
            | crate::ValueOwned::Number(_)
            | crate::ValueOwned::BigInt(_)
            | crate::ValueOwned::Boolean(_)
            | crate::ValueOwned::Null
            | crate::ValueOwned::Undefined => return Ok(true),
        }
    }
}

pub(crate) fn native_object_set_prototype_of(
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let target = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    let prototype_value = argument_values
        .get(1)
        .cloned()
        .unwrap_or(Value::undefined());
    // Validate the prototype value shape eagerly (matches spec ordering).
    let _ = prototype_slot_from_value(prototype_value.clone(), "Object.setPrototypeOf", env)?;

    let failed = || RuntimeError {
        thrown: None,
        message: "Object.setPrototypeOf failed".to_owned(),
    };
    match (target).view() {
        crate::ValueView::Proxy(proxy) => {
            if !crate::proxy::proxy_set_prototype_of(proxy.clone(), prototype_value, env)? {
                return Err(failed());
            }
        }
        crate::ValueView::Null | crate::ValueView::Undefined => {
            return Err(RuntimeError {
                thrown: None,
                message: "Object.setPrototypeOf target must not be null or undefined".to_owned(),
            });
        }
        _ => {
            if !ordinary_set_prototype_of(&target, prototype_value, env)? {
                return Err(failed());
            }
        }
    }
    Ok(target)
}

/// `get Object.prototype.__proto__`: B.2.2.1.1.
///
/// `let O = ToObject(RequireObjectCoercible(this)); return O.[[GetPrototypeOf]]()`.
pub(crate) fn native_object_prototype_get_proto(
    this_value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    match this_value.into_owned() {
        crate::ValueOwned::Null | crate::ValueOwned::Undefined => Err(RuntimeError {
            thrown: None,
            message: "Object.prototype.__proto__ called on null or undefined".to_owned(),
        }),
        // ToObject never fails for the remaining primitive/object cases; the
        // existing getPrototypeOf logic walks the same prototype slots.
        this_value => {
            let this_value = this_value.into_value();
            native_object_get_prototype_of(std::slice::from_ref(&this_value), env)
        }
    }
}

/// `set Object.prototype.__proto__`: B.2.2.1.2.
///
/// `RequireObjectCoercible(this)`; if the value is neither Object nor Null, or
/// `this` is not an Object, this is a no-op returning `undefined`; otherwise
/// `this.[[SetPrototypeOf]](value)` and throw on failure.
pub(crate) fn native_object_prototype_set_proto(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    if matches!(
        this_value.view(),
        crate::ValueView::Null | crate::ValueView::Undefined
    ) {
        return Err(RuntimeError {
            thrown: None,
            message: "Object.prototype.__proto__ called on null or undefined".to_owned(),
        });
    }
    let proto = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    // Only Object or Null proto values are honored; anything else is ignored.
    let proto_is_object_or_null = match (proto).view() {
        crate::ValueView::Object(object) => !symbol::is_symbol_primitive(object),
        crate::ValueView::Array(_)
        | crate::ValueView::Function(_)
        | crate::ValueView::Map(_)
        | crate::ValueView::Set(_)
        | crate::ValueView::Proxy(_)
        | crate::ValueView::Null => true,
        _ => false,
    };
    if !proto_is_object_or_null {
        return Ok(Value::undefined());
    }
    // [[SetPrototypeOf]] only applies to objects; primitive `this` is a no-op.
    if !matches!(
        this_value.view(),
        crate::ValueView::Object(_)
            | crate::ValueView::Array(_)
            | crate::ValueView::Function(_)
            | crate::ValueView::Map(_)
            | crate::ValueView::Set(_)
            | crate::ValueView::Proxy(_)
    ) {
        return Ok(Value::undefined());
    }
    native_object_set_prototype_of(&[this_value, proto], env)?;
    Ok(Value::undefined())
}

fn constructor_prototype_value(name: &str, env: &crate::context::Context<'_>) -> Value {
    env.primitive_prototype(name)
        .map(Value::object)
        .unwrap_or(Value::null())
}

/// A value's own property descriptor (`[[GetOwnProperty]]`), dispatching a
/// Proxy's `getOwnPropertyDescriptor` trap. Used by the predicates that follow
/// the spec's "let desc be ? O.[[GetOwnProperty]](P)" step.
fn value_own_property_descriptor(
    value: Value,
    key: &PropertyKey,
    env: &mut crate::context::Context<'_>,
) -> Result<Option<Property>, RuntimeError> {
    if let crate::ValueView::Proxy(proxy) = (value).view() {
        crate::proxy::proxy_get_own_property_descriptor(proxy.clone(), key, env, |target, env| {
            own_property_descriptor_key(target, key, env)
        })
    } else {
        own_property_descriptor_key(value, key, env)
    }
}

pub(crate) fn native_object_prototype_has_own_property(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let key = to_property_key_value(
        argument_values
            .first()
            .cloned()
            .unwrap_or(Value::undefined()),
        env,
    )?;
    match (this_value.into_owned(), key) {
        (crate::ValueOwned::Object(object), key) if object.is_module_namespace_exotic() => {
            Ok(Value::boolean(
                value_own_property_descriptor(Value::object(object), &key, env)?.is_some(),
            ))
        }
        (crate::ValueOwned::Object(object), crate::PropertyKey::Index(idx))
            if crate::typed_array::is_typed_array_object(&object) =>
        {
            Ok(Value::boolean(crate::typed_array::is_valid_integer_index(
                &object,
                idx as usize,
            )))
        }
        (crate::ValueOwned::Object(object), crate::PropertyKey::String(key))
            if crate::typed_array::is_typed_array_object(&object) =>
        {
            Ok(Value::boolean(
                crate::typed_array::typed_array_own_js_property_descriptor(&object, &key).is_some(),
            ))
        }
        (crate::ValueOwned::Object(object), crate::PropertyKey::Index(idx)) => {
            Ok(Value::boolean(object.has_own_index_property_at(idx)))
        }
        (crate::ValueOwned::Object(object), crate::PropertyKey::String(key)) => {
            Ok(Value::boolean(object.has_own_property_js(&key)))
        }
        (crate::ValueOwned::Object(object), crate::PropertyKey::Symbol(symbol)) => {
            Ok(Value::boolean(object.has_own_symbol_property(&symbol)))
        }
        (crate::ValueOwned::Map(map), crate::PropertyKey::Index(idx)) => {
            Ok(Value::boolean(map.object().has_own_index_property_at(idx)))
        }
        (crate::ValueOwned::Map(map), crate::PropertyKey::String(key)) => {
            Ok(Value::boolean(map.object().has_own_property_js(&key)))
        }
        (crate::ValueOwned::Map(map), crate::PropertyKey::Symbol(symbol)) => Ok(Value::boolean(
            map.object().has_own_symbol_property(&symbol),
        )),
        (crate::ValueOwned::Set(set), crate::PropertyKey::Index(idx)) => {
            Ok(Value::boolean(set.object().has_own_index_property_at(idx)))
        }
        (crate::ValueOwned::Set(set), crate::PropertyKey::String(key)) => {
            Ok(Value::boolean(set.object().has_own_property_js(&key)))
        }
        (crate::ValueOwned::Set(set), crate::PropertyKey::Symbol(symbol)) => Ok(Value::boolean(
            set.object().has_own_symbol_property(&symbol),
        )),
        (crate::ValueOwned::Proxy(proxy), key) => Ok(Value::boolean(
            value_own_property_descriptor(Value::proxy(proxy), &key, env)?.is_some(),
        )),
        (crate::ValueOwned::Function(function), crate::PropertyKey::Index(idx)) => {
            Ok(Value::boolean(
                function_own_js_property_descriptor(
                    &function,
                    &crate::PropertyKey::index_to_js_string(idx),
                )
                .is_some(),
            ))
        }
        (crate::ValueOwned::Function(function), crate::PropertyKey::String(key)) => Ok(
            Value::boolean(function_own_js_property_descriptor(&function, &key).is_some()),
        ),
        (crate::ValueOwned::Function(function), crate::PropertyKey::Symbol(symbol)) => {
            Ok(Value::boolean(
                crate::function_own_symbol_property_descriptor(&function, &symbol).is_some(),
            ))
        }
        (crate::ValueOwned::Array(elements), crate::PropertyKey::Index(idx)) => Ok(Value::boolean(
            crate::property::array_has_own_index_property(&elements, idx as usize),
        )),
        (crate::ValueOwned::Array(elements), crate::PropertyKey::String(key)) => {
            Ok(Value::boolean(array_has_own_js_property(&elements, &key)))
        }
        (crate::ValueOwned::Array(array), crate::PropertyKey::Symbol(symbol)) => {
            Ok(Value::boolean(array.has_own_symbol_property(&symbol)))
        }
        (crate::ValueOwned::String(value), crate::PropertyKey::Index(idx)) => {
            Ok(Value::boolean((idx as usize) < value.len_units()))
        }
        (crate::ValueOwned::String(value), crate::PropertyKey::String(key)) => Ok(Value::boolean(
            crate::string::string_has_own_js_property(&value, &key),
        )),
        (crate::ValueOwned::String(_), crate::PropertyKey::Symbol(_)) => Ok(Value::boolean(false)),
        (crate::ValueOwned::Null, _) | (crate::ValueOwned::Undefined, _) => Err(RuntimeError {
            thrown: None,
            message: "hasOwnProperty called on null or undefined".to_owned(),
        }),
        (crate::ValueOwned::Number(_), _)
        | (crate::ValueOwned::BigInt(_), _)
        | (crate::ValueOwned::Boolean(_), _) => Ok(Value::boolean(false)),
    }
}

pub(crate) fn native_object_prototype_property_is_enumerable(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let key = to_property_key_value(
        argument_values
            .first()
            .cloned()
            .unwrap_or(Value::undefined()),
        env,
    )?;
    match this_value.into_owned() {
        crate::ValueOwned::Null | crate::ValueOwned::Undefined => Err(RuntimeError {
            thrown: None,
            message: "propertyIsEnumerable called on null or undefined".to_owned(),
        }),
        value => {
            let value = value.into_value();
            Ok(Value::boolean(
                value_own_property_descriptor(value, &key, env)?
                    .is_some_and(|property| property.enumerable),
            ))
        }
    }
}

pub(crate) fn native_object_prototype_lookup_getter(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    object_prototype_lookup_accessor(this_value, argument_values, env, AccessorHalf::Getter)
}

pub(crate) fn native_object_prototype_lookup_setter(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    object_prototype_lookup_accessor(this_value, argument_values, env, AccessorHalf::Setter)
}

pub(crate) fn native_object_prototype_define_getter(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    object_prototype_define_accessor(this_value, argument_values, env, AccessorHalf::Getter)
}

pub(crate) fn native_object_prototype_define_setter(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    object_prototype_define_accessor(this_value, argument_values, env, AccessorHalf::Setter)
}

#[derive(Clone, Copy)]
enum AccessorHalf {
    Getter,
    Setter,
}

fn object_prototype_define_accessor(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
    half: AccessorHalf,
) -> Result<Value, RuntimeError> {
    if matches!(
        this_value.view(),
        crate::ValueView::Null | crate::ValueView::Undefined
    ) {
        return Err(RuntimeError {
            thrown: None,
            message: "Object.prototype define accessor called on null or undefined".to_owned(),
        });
    }
    let function = argument_values
        .get(1)
        .cloned()
        .unwrap_or(Value::undefined());
    if !is_callable_accessor(&function) {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: Object.prototype define accessor requires a callable".to_owned(),
        });
    }
    let key = to_property_key_value(
        argument_values
            .first()
            .cloned()
            .unwrap_or(Value::undefined()),
        env,
    )?;
    let target = super::boxed_primitive(this_value.clone(), env).unwrap_or(this_value);
    let descriptor = match half {
        AccessorHalf::Getter => PropertyDescriptor::accessor_get(function, true, true),
        AccessorHalf::Setter => PropertyDescriptor::accessor_set(function, true, true),
    };
    if !object::define_property_descriptor_on_value_key(target, key, descriptor, env)? {
        return Err(RuntimeError {
            thrown: None,
            message: "Object.prototype define accessor failed".to_owned(),
        });
    }
    Ok(Value::undefined())
}

fn is_callable_accessor(value: &Value) -> bool {
    match value.view() {
        crate::ValueView::Function(_) => true,
        crate::ValueView::Proxy(proxy) => crate::proxy::proxy_is_callable(proxy),
        _ => false,
    }
}

fn object_prototype_lookup_accessor(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
    half: AccessorHalf,
) -> Result<Value, RuntimeError> {
    if matches!(
        this_value.view(),
        crate::ValueView::Null | crate::ValueView::Undefined
    ) {
        return Err(RuntimeError {
            thrown: None,
            message: "Object.prototype lookup accessor called on null or undefined".to_owned(),
        });
    }
    let key = to_property_key_value(
        argument_values
            .first()
            .cloned()
            .unwrap_or(Value::undefined()),
        env,
    )?;
    let mut value = super::boxed_primitive(this_value.clone(), env).unwrap_or(this_value);
    loop {
        if let Some(property) = lookup_own_property_descriptor(value.clone(), &key, env)? {
            return Ok(lookup_accessor_half(property, half).unwrap_or(Value::undefined()));
        }
        match (lookup_prototype_value(value, env)?).into_owned() {
            crate::ValueOwned::Null => return Ok(Value::undefined()),
            prototype => {
                let prototype = prototype.into_value();
                value = prototype
            }
        }
    }
}

fn lookup_own_property_descriptor(
    value: Value,
    key: &PropertyKey,
    env: &mut crate::context::Context<'_>,
) -> Result<Option<Property>, RuntimeError> {
    if let crate::ValueView::Proxy(proxy) = (value).view() {
        crate::proxy::proxy_get_own_property_descriptor(proxy.clone(), key, env, |target, env| {
            own_property_descriptor_key(target, key, env)
        })
    } else {
        own_property_descriptor_key(value, key, env)
    }
}

fn lookup_prototype_value(
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    if let crate::ValueView::Proxy(proxy) = value.view() {
        return crate::proxy::proxy_get_prototype_of(proxy.clone(), env);
    }
    Ok(value_prototype_slot(value, env)
        .map(|prototype| prototype.to_value())
        .unwrap_or(Value::null()))
}

fn lookup_accessor_half(property: Property, half: AccessorHalf) -> Option<Value> {
    let (get, set) = property.into_accessor_parts()?;
    match half {
        AccessorHalf::Getter => get,
        AccessorHalf::Setter => set,
    }
}

pub(crate) fn native_object_prototype_is_prototype_of(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let mut target = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    if !is_prototype_object(&target) {
        return Ok(Value::boolean(false));
    }
    if matches!(
        this_value.view(),
        crate::ValueView::Null | crate::ValueView::Undefined
    ) {
        return Err(RuntimeError {
            thrown: None,
            message: "isPrototypeOf called on non-object".to_owned(),
        });
    }
    let mut hops: u32 = 0;
    loop {
        if hops != 0 && (hops & 0xff) == 0 {
            env.poll_interrupt()?;
        }
        target = immediate_prototype_value(target, env)?;
        if matches!(target.view(), crate::ValueView::Null) {
            return Ok(Value::boolean(false));
        }
        if target.same_value(&this_value) {
            return Ok(Value::boolean(true));
        }
        hops = hops.wrapping_add(1);
    }
}

fn is_prototype_object(value: &Value) -> bool {
    match value.view() {
        crate::ValueView::Object(object) => !symbol::is_symbol_primitive(object),
        crate::ValueView::Array(_)
        | crate::ValueView::Function(_)
        | crate::ValueView::Map(_)
        | crate::ValueView::Set(_)
        | crate::ValueView::Proxy(_) => true,
        _ => false,
    }
}

fn immediate_prototype_value(
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    if let crate::ValueView::Proxy(proxy) = value.view() {
        return crate::proxy::proxy_get_prototype_of(proxy.clone(), env);
    }
    Ok(value_prototype_slot(value, env)
        .map(|prototype| prototype.to_value())
        .unwrap_or(Value::null()))
}

pub(crate) fn native_object_prototype_to_string(
    this_value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    match this_value.view() {
        crate::ValueView::Undefined => return Ok(Value::string("[object Undefined]".into())),
        crate::ValueView::Null => return Ok(Value::string("[object Null]".into())),
        _ => {}
    }
    let object_this =
        super::constructor::boxed_primitive(this_value.clone(), env).unwrap_or(this_value);
    let default_tag = builtin_to_string_tag(object_this.clone())?;
    let custom_tag = match symbol::to_string_tag_symbol(env) {
        Some(symbol) => match (property_value_key(object_this, &PropertyKey::Symbol(symbol), env)?)
            .into_owned()
        {
            crate::ValueOwned::String(tag) => Some(tag),
            _ => None,
        },
        None => None,
    };
    if let Some(tag) = custom_tag {
        let mut builder = crate::value::JsStringBuilder::with_capacity(9 + tag.len_units());
        builder.push_str("[object ");
        builder.push_js_string(&tag);
        builder.push_ascii_byte(b']');
        return Ok(Value::string(builder.finish()));
    }
    Ok(Value::string(format!("[object {default_tag}]").into()))
}

fn builtin_to_string_tag(value: Value) -> Result<String, RuntimeError> {
    Ok(match value.into_owned() {
        crate::ValueOwned::Undefined => "Undefined".to_owned(),
        crate::ValueOwned::Null => "Null".to_owned(),
        crate::ValueOwned::Array(_) => "Array".to_owned(),
        crate::ValueOwned::Function(_) => "Function".to_owned(),
        crate::ValueOwned::Map(_) | crate::ValueOwned::Set(_) => "Object".to_owned(),
        crate::ValueOwned::Proxy(proxy) => {
            if crate::proxy::proxy_target_is_array_result(&proxy)? {
                "Array".to_owned()
            } else if crate::proxy::proxy_is_callable(&proxy) {
                "Function".to_owned()
            } else {
                "Object".to_owned()
            }
        }
        crate::ValueOwned::String(_) => "String".to_owned(),
        crate::ValueOwned::Number(_) => "Number".to_owned(),
        crate::ValueOwned::BigInt(_) => "Object".to_owned(),
        crate::ValueOwned::Boolean(_) => "Boolean".to_owned(),
        crate::ValueOwned::Object(object) => {
            if boolean::is_boolean_object(&object) {
                "Boolean".to_owned()
            } else if bigint::is_bigint_object(&object) {
                "Object".to_owned()
            } else if number::is_number_object(&object) {
                "Number".to_owned()
            } else if string::is_string_object(&object) {
                "String".to_owned()
            } else if date::is_date_object(&object) {
                "Date".to_owned()
            } else if regexp::regexp_is_regexp(&Value::object(object.clone())) {
                "RegExp".to_owned()
            } else if error::is_error_object(&object) {
                "Error".to_owned()
            } else if object.own_to_string_tag_is_arguments() == Some(true) {
                "Arguments".to_owned()
            } else if object.is_array_prototype_exotic() {
                "Array".to_owned()
            } else {
                "Object".to_owned()
            }
        }
    })
}

pub(crate) fn native_object_prototype_to_locale_string(
    this_value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    match this_value.into_owned() {
        crate::ValueOwned::Null | crate::ValueOwned::Undefined => Err(RuntimeError {
            thrown: None,
            message: "toLocaleString called on null or undefined".to_owned(),
        }),
        value => {
            let value = value.into_value();
            let to_string = property_value(value.clone(), "toString", env)?;
            call_function(to_string, value, Vec::new(), env, false)
        }
    }
}

pub(crate) fn native_object_prototype_value_of(
    this_value: Value,
    env: &crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    match this_value.into_owned() {
        crate::ValueOwned::Null | crate::ValueOwned::Undefined => Err(RuntimeError {
            thrown: None,
            message: "valueOf called on null or undefined".to_owned(),
        }),
        value @ (crate::ValueOwned::Boolean(_)
        | crate::ValueOwned::Number(_)
        | crate::ValueOwned::String(_)) => Ok(
            super::boxed_primitive(value.into_value(), env).expect("primitive value should box")
        ),
        other => Ok(other.into_value()),
    }
}
