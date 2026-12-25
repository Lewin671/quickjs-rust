use crate::object::PropertyDescriptor;
use crate::property::{
    get_prototype_of_coerced, get_prototype_of_object, is_object_value,
    observable_own_property_descriptor, set_prototype_of,
};
use crate::{
    Property, PropertyKey, RuntimeError, Value, array_has_own_js_property, bigint, boolean,
    call_function, date, error, function_own_js_property_descriptor, number, object,
    property_value, property_value_key, regexp, string, symbol, to_property_key_value,
};

pub(crate) fn native_object_get_prototype_of(
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let target = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    get_prototype_of_coerced(&target, "Object.getPrototypeOf", env)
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
    if matches!(
        target.view(),
        crate::ValueView::Null | crate::ValueView::Undefined
    ) {
        return Err(RuntimeError {
            thrown: None,
            message: "Object.setPrototypeOf target must not be null or undefined".to_owned(),
        });
    }
    if !set_prototype_of(&target, prototype_value, "Object.setPrototypeOf", env)? {
        return Err(RuntimeError {
            thrown: None,
            message: "Object.setPrototypeOf failed".to_owned(),
        });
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
    if matches!(
        this_value.view(),
        crate::ValueView::Null | crate::ValueView::Undefined
    ) {
        return Err(RuntimeError {
            thrown: None,
            message: "Object.prototype.__proto__ called on null or undefined".to_owned(),
        });
    }
    get_prototype_of_coerced(&this_value, "Object.getPrototypeOf", env)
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
    if !matches!(proto.view(), crate::ValueView::Null) && !is_object_value(&proto) {
        return Ok(Value::undefined());
    }
    // [[SetPrototypeOf]] only applies to objects; primitive `this` is a no-op.
    if !is_object_value(&this_value) {
        return Ok(Value::undefined());
    }
    if !set_prototype_of(&this_value, proto, "Object.setPrototypeOf", env)? {
        return Err(RuntimeError {
            thrown: None,
            message: "Object.setPrototypeOf failed".to_owned(),
        });
    }
    Ok(Value::undefined())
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
                observable_own_property_descriptor(Value::object(object), &key, env)?.is_some(),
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
            observable_own_property_descriptor(Value::proxy(proxy), &key, env)?.is_some(),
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
                observable_own_property_descriptor(value, &key, env)?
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
        if let Some(property) = observable_own_property_descriptor(value.clone(), &key, env)? {
            return Ok(lookup_accessor_half(property, half).unwrap_or(Value::undefined()));
        }
        match get_prototype_of_object(&value, env)?.into_owned() {
            crate::ValueOwned::Null => return Ok(Value::undefined()),
            prototype => value = prototype.into_value(),
        }
    }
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
    if !is_object_value(&target) {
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
        target = get_prototype_of_object(&target, env)?;
        if matches!(target.view(), crate::ValueView::Null) {
            return Ok(Value::boolean(false));
        }
        if target.same_value(&this_value) {
            return Ok(Value::boolean(true));
        }
        hops = hops.wrapping_add(1);
    }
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
