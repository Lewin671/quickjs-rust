//! Own-property descriptor semantics, including mapped-arguments alias transitions.
use crate::{
    JsString, NativeFunction, ObjectRef, Property, PropertyKey, RuntimeError, Value, call_function,
    function_own_js_property_descriptor, function_own_symbol_property_descriptor,
    to_property_key_value,
};

use super::{
    boxed_primitive,
    descriptor_record::{
        PropertyDescriptor, resolve_property_definition, to_property_descriptor_record,
    },
    enumeration::enumerable_property_entries_with_symbols,
};

pub(crate) fn native_object_define_property(
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let target = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    let key = to_property_key_value(
        argument_values
            .get(1)
            .cloned()
            .unwrap_or(Value::undefined()),
        env,
    )?;
    let descriptor = to_property_descriptor_record(
        argument_values
            .get(2)
            .cloned()
            .unwrap_or(Value::undefined()),
        env,
    )?;
    if !define_property_descriptor_on_value_key(target.clone(), key, descriptor, env)? {
        return Err(RuntimeError {
            thrown: None,
            message: "Object.defineProperty failed".to_owned(),
        });
    }
    Ok(target)
}

pub(crate) fn native_object_define_properties(
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let target = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    ensure_define_property_target(&target)?;
    let descriptors = to_object_for_define_properties(
        argument_values
            .get(1)
            .cloned()
            .unwrap_or(Value::undefined()),
        env,
    )?;
    // ObjectDefineProperties walks props.[[OwnPropertyKeys]] (string and symbol)
    // in order, reading each enumerable descriptor through [[GetOwnProperty]];
    // for a Proxy source that runs its ownKeys/getOwnPropertyDescriptor traps.
    for (key, descriptor_value) in enumerable_property_entries_with_symbols(descriptors, env)? {
        let descriptor = to_property_descriptor_record(descriptor_value, env)?;
        if !define_property_descriptor_on_value_key(target.clone(), key, descriptor, env)? {
            return Err(RuntimeError {
                thrown: None,
                message: "Object.defineProperties failed".to_owned(),
            });
        }
    }
    Ok(target)
}

fn to_object_for_define_properties(
    value: Value,
    env: &crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    match value.into_owned() {
        value @ (crate::ValueOwned::Array(_)
        | crate::ValueOwned::Object(_)
        | crate::ValueOwned::Function(_)
        | crate::ValueOwned::Map(_)
        | crate::ValueOwned::Set(_)
        | crate::ValueOwned::Proxy(_)) => {
            let value = value.into_value();
            Ok(value)
        }
        value @ (crate::ValueOwned::String(_)
        | crate::ValueOwned::Number(_)
        | crate::ValueOwned::BigInt(_)
        | crate::ValueOwned::Boolean(_)) => {
            let value = value.into_value();
            Ok(boxed_primitive(value, env).expect("primitive value should box"))
        }
        crate::ValueOwned::Null | crate::ValueOwned::Undefined => Err(RuntimeError {
            thrown: None,
            message: "property descriptors must be an object".to_owned(),
        }),
    }
}

pub(crate) fn own_property_descriptor_key(
    value: Value,
    key: &PropertyKey,
    env: &mut crate::context::Context<'_>,
) -> Result<Option<Property>, RuntimeError> {
    match value.into_owned() {
        crate::ValueOwned::Object(object)
            if matches!(key, PropertyKey::String(_))
                && crate::typed_array::is_typed_array_object(&object) =>
        {
            let PropertyKey::String(key) = key else {
                unreachable!("typed-array descriptor guard accepts only string keys");
            };
            Ok(crate::typed_array::typed_array_own_js_property_descriptor(
                &object, key,
            ))
        }
        crate::ValueOwned::Object(object) => Ok(match key {
            PropertyKey::String(key) => match module_namespace_export_descriptor(&object, key)? {
                Some(property) => Some(property),
                None => mapped_argument_external_descriptor(object.own_property_js(key), env)?,
            },
            PropertyKey::Symbol(symbol) => object.own_symbol_property(symbol),
        }),
        crate::ValueOwned::Map(map) => Ok(match key {
            PropertyKey::String(key) => map.object().own_property_js(key),
            PropertyKey::Symbol(symbol) => map.object().own_symbol_property(symbol),
        }),
        crate::ValueOwned::Set(set) => Ok(match key {
            PropertyKey::String(key) => set.object().own_property_js(key),
            PropertyKey::Symbol(symbol) => set.object().own_symbol_property(symbol),
        }),
        crate::ValueOwned::Proxy(proxy) => own_property_descriptor_key(proxy.target(), key, env),
        crate::ValueOwned::Function(function) => Ok(match key {
            PropertyKey::String(key) => function_own_js_property_descriptor(&function, key),
            PropertyKey::Symbol(symbol) => {
                function_own_symbol_property_descriptor(&function, symbol)
            }
        }),
        crate::ValueOwned::Array(elements) => Ok(match key {
            PropertyKey::String(key) => crate::array_own_js_property_descriptor(&elements, key),
            PropertyKey::Symbol(symbol) => elements.own_symbol_property(symbol),
        }),
        crate::ValueOwned::String(value) => Ok(match key {
            PropertyKey::String(key) => {
                crate::string::string_own_js_property_descriptor(&value, key)
            }
            PropertyKey::Symbol(_) => None,
        }),
        crate::ValueOwned::Number(_)
        | crate::ValueOwned::BigInt(_)
        | crate::ValueOwned::Boolean(_)
        | crate::ValueOwned::Null
        | crate::ValueOwned::Undefined => Ok(None),
    }
}

pub(crate) fn define_property_descriptor_on_value_key(
    target: Value,
    key: PropertyKey,
    descriptor: PropertyDescriptor,
    env: &mut crate::context::Context<'_>,
) -> Result<bool, RuntimeError> {
    let key = match key {
        PropertyKey::String(key) => key,
        PropertyKey::Symbol(symbol) => {
            return define_symbol_property_descriptor_on_value(target, symbol, descriptor, env);
        }
    };
    match (target).view() {
        crate::ValueView::Object(object) => {
            if object.is_array_prototype_exotic() {
                return super::define_array_prototype_property(object, &key, descriptor, env);
            }
            if crate::typed_array::is_typed_array_object(object)
                && let Some(ascii) = key.as_ascii()
            {
                match crate::typed_array::define_indexed_property_descriptor(
                    object,
                    ascii,
                    &descriptor,
                    env,
                )? {
                    crate::typed_array::IndexedDefine::Defined => return Ok(true),
                    crate::typed_array::IndexedDefine::Rejected => return Ok(false),
                    crate::typed_array::IndexedDefine::NotIndexed => {}
                }
            }
            if object.is_module_namespace_exotic()
                && let Some(existing) = object.own_property_js(&key)
            {
                return Ok(is_compatible_module_namespace_export_define(
                    &existing,
                    &descriptor,
                ));
            }
            let existing = object.own_property_js(&key);
            let defines_new_property = existing.is_none();
            let mapped_argument = mapped_argument_accessors(existing.as_ref());
            let original_descriptor = descriptor.clone();
            let descriptor = mapped_argument_descriptor(descriptor, mapped_argument.as_ref(), env)?;
            let property = if let (Some(existing), Some(_)) =
                (existing.as_ref(), mapped_argument.as_ref())
                && !original_descriptor.is_accessor_descriptor()
                && original_descriptor.writable == Some(false)
            {
                let Some(property) =
                    resolve_mapped_argument_non_writable_definition(existing, descriptor)
                else {
                    return Ok(false);
                };
                property
            } else {
                let Some(property) = resolve_property_definition(existing, descriptor) else {
                    return Ok(false);
                };
                property
            };
            if defines_new_property && !object.is_extensible() {
                return Ok(false);
            }
            if let Some(mapped_argument) = mapped_argument
                && let Some(value) = original_descriptor.value
            {
                set_mapped_argument_value(&mapped_argument, value, env)?;
            }
            object.define_js_property(&key, property);
            env.sync_realm_global_object_js_property(object, &key);
            Ok(true)
        }
        crate::ValueView::Map(map) => {
            let object = map.object();
            let existing = object.own_property_js(&key);
            let defines_new_property = existing.is_none();
            let Some(property) = resolve_property_definition(existing, descriptor) else {
                return Ok(false);
            };
            if defines_new_property && !object.is_extensible() {
                return Ok(false);
            }
            object.define_js_property(&key, property);
            Ok(true)
        }
        crate::ValueView::Set(set) => {
            let object = set.object();
            let existing = object.own_property_js(&key);
            let defines_new_property = existing.is_none();
            let Some(property) = resolve_property_definition(existing, descriptor) else {
                return Ok(false);
            };
            if defines_new_property && !object.is_extensible() {
                return Ok(false);
            }
            object.define_js_property(&key, property);
            Ok(true)
        }
        crate::ValueView::Function(function) => {
            let existing = function_own_js_property_descriptor(function, &key);
            let defines_new_property = existing.is_none();
            let Some(property) = resolve_property_definition(existing, descriptor) else {
                return Ok(false);
            };
            if defines_new_property && !function.is_extensible() {
                return Ok(false);
            }
            function.define_js_property(&key, property);
            Ok(true)
        }
        crate::ValueView::Array(elements) => {
            if key.eq_str("length") {
                return define_array_length_property(elements, descriptor, env);
            }
            let existing = crate::array_own_js_property_descriptor(elements, &key);
            let defines_new_property = existing.is_none();
            let Some(property) = resolve_property_definition(existing, descriptor.clone()) else {
                return Ok(false);
            };
            if defines_new_property && !elements.is_extensible() {
                return Ok(false);
            }
            if array_index_key(&key)
                .is_some_and(|index| index >= elements.len() && !elements.is_length_writable())
            {
                return Ok(false);
            }
            if !property.is_accessor()
                && property.enumerable
                && property.writable
                && property.configurable
                && let Some(index) = array_index_key(&key)
                && elements.dense_data_property_eligible(index)
            {
                return Ok(elements.set(index, property.value));
            }
            elements.define_js_property(&key, property);
            Ok(true)
        }
        crate::ValueView::Proxy(proxy) => {
            let proxy_key = PropertyKey::String(key);
            let forward_descriptor = descriptor.clone();
            let forward_key = proxy_key.clone();
            crate::proxy::proxy_define_property(
                proxy.clone(),
                &proxy_key,
                &descriptor,
                env,
                move |target, env| {
                    define_property_descriptor_on_value_key(
                        target,
                        forward_key,
                        forward_descriptor,
                        env,
                    )
                },
            )
        }
        _ => {
            ensure_define_property_target(&target)?;
            unreachable!("define property target validation should reject unsupported values")
        }
    }
}

fn define_array_length_property(
    elements: &crate::ArrayRef,
    descriptor: PropertyDescriptor,
    env: &mut crate::context::Context<'_>,
) -> Result<bool, RuntimeError> {
    let new_len = descriptor
        .value
        .clone()
        .map(|value| array_length_from_array_set_length_value(value, env))
        .transpose()?;
    if descriptor.configurable_field() == Some(true) || descriptor.enumerable_field() == Some(true)
    {
        return Ok(false);
    }
    if new_len.is_none() {
        let Some(property) =
            resolve_property_definition(Some(array_length_property(elements)), descriptor)
        else {
            return Ok(false);
        };
        elements.set_length_writable(property.writable);
        return Ok(true);
    }

    if let Some(new_len) = new_len {
        let old_len = elements.len();
        if !elements.is_length_writable() {
            if descriptor.writable == Some(true) || new_len != old_len {
                return Ok(false);
            }
            return Ok(true);
        }
        if new_len < old_len {
            if let Some(restored_len) = elements.delete_indices_from(new_len) {
                elements.set_len(restored_len);
                if descriptor.writable == Some(false) {
                    elements.set_length_writable(false);
                }
                return Ok(false);
            }
        }
        elements.set_len(new_len);
        if elements.len() != new_len {
            return Ok(false);
        }
    }
    if descriptor.writable == Some(true) && !elements.is_length_writable() {
        return Ok(false);
    }
    if let Some(writable) = descriptor.writable {
        elements.set_length_writable(writable);
    }
    Ok(true)
}

struct MappedArgumentAccessors {
    get: Value,
    set: Value,
}

/// Freezing mapped arguments must snapshot each mapped value and remove its
/// parameter alias using the same DefineOwnProperty route as writable:false.
/// Called only for the internal Arguments brand, before bulk descriptor freeze.
pub(super) fn freeze_mapped_argument_properties(
    object: &ObjectRef,
    env: &mut crate::context::Context<'_>,
) -> Result<(), RuntimeError> {
    for name in object.own_property_names() {
        if mapped_argument_accessors(object.own_property_js(&name).as_ref()).is_none() {
            continue;
        }
        if !define_property_descriptor_on_value_key(
            Value::object(object.clone()),
            PropertyKey::String(name),
            PropertyDescriptor::integrity_frozen_data(),
            env,
        )? {
            return Err(RuntimeError {
                thrown: None,
                message: "TypeError: Cannot freeze mapped argument".into(),
            });
        }
    }
    Ok(())
}

fn mapped_argument_accessors(property: Option<&Property>) -> Option<MappedArgumentAccessors> {
    let property = property?;
    if !property.is_accessor() {
        return None;
    }
    let get = property.getter()?;
    let set = property.setter()?;
    if is_mapped_argument_accessor(get, NativeFunction::MappedArgumentGet)
        && is_mapped_argument_accessor(set, NativeFunction::MappedArgumentSet)
    {
        Some(MappedArgumentAccessors {
            get: get.clone(),
            set: set.clone(),
        })
    } else {
        None
    }
}

fn is_mapped_argument_accessor(value: &Value, native: NativeFunction) -> bool {
    let crate::ValueView::Function(function) = value.view() else {
        return false;
    };
    if function.native == Some(native) {
        return true;
    }
    let Some(bound) = function.bound.as_ref() else {
        return false;
    };
    matches!((bound.target).view(), crate::ValueView::Function(target) if target.native == Some(native))
}

fn mapped_argument_descriptor(
    mut descriptor: PropertyDescriptor,
    mapped_argument: Option<&MappedArgumentAccessors>,
    env: &mut crate::context::Context<'_>,
) -> Result<PropertyDescriptor, RuntimeError> {
    if let Some(mapped_argument) = mapped_argument {
        if descriptor.is_accessor_descriptor() {
            descriptor.complete_accessor_halves();
        } else if descriptor.writable == Some(false) {
            if descriptor.value.is_none() {
                descriptor.value = Some(get_mapped_argument_value(mapped_argument, env)?);
            }
        } else {
            descriptor.value = None;
            if descriptor.writable == Some(true) {
                descriptor.writable = None;
            }
        }
    }
    Ok(descriptor)
}

fn mapped_argument_external_descriptor(
    property: Option<Property>,
    env: &mut crate::context::Context<'_>,
) -> Result<Option<Property>, RuntimeError> {
    let Some(property) = property else {
        return Ok(None);
    };
    let Some(mapped_argument) = mapped_argument_accessors(Some(&property)) else {
        return Ok(Some(property));
    };
    Ok(Some(Property::data(
        get_mapped_argument_value(&mapped_argument, env)?,
        property.enumerable,
        true,
        property.configurable,
    )))
}

fn resolve_mapped_argument_non_writable_definition(
    existing: &Property,
    descriptor: PropertyDescriptor,
) -> Option<Property> {
    if !existing.configurable {
        if descriptor.configurable_field() == Some(true) {
            return None;
        }
        if let Some(enumerable) = descriptor.enumerable_field()
            && enumerable != existing.enumerable
        {
            return None;
        }
    }
    let enumerable = descriptor.enumerable_field().unwrap_or(existing.enumerable);
    let configurable = descriptor
        .configurable_field()
        .unwrap_or(existing.configurable);
    Some(Property::data(
        descriptor.value.unwrap_or(Value::undefined()),
        enumerable,
        false,
        configurable,
    ))
}

fn get_mapped_argument_value(
    mapped_argument: &MappedArgumentAccessors,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    call_function(
        mapped_argument.get.clone(),
        Value::undefined(),
        Vec::new(),
        env,
        false,
    )
}

fn set_mapped_argument_value(
    mapped_argument: &MappedArgumentAccessors,
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<(), RuntimeError> {
    call_function(
        mapped_argument.set.clone(),
        Value::undefined(),
        vec![value],
        env,
        false,
    )?;
    Ok(())
}

pub(crate) fn define_array_length_value(
    elements: &crate::ArrayRef,
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<bool, RuntimeError> {
    define_array_length_property(elements, PropertyDescriptor::data_value(value), env)
}

fn array_length_property(elements: &crate::ArrayRef) -> Property {
    Property::data(
        Value::number(elements.len() as f64),
        false,
        elements.is_length_writable(),
        false,
    )
}

pub(super) fn array_length_from_array_set_length_value(
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<usize, RuntimeError> {
    let length = crate::to_uint32_number(crate::to_number_with_env(value.clone(), env)?);
    let number = crate::to_number_with_env(value, env)?;
    if f64::from(length) != number {
        return Err(RuntimeError {
            thrown: None,
            message: "RangeError: invalid array length".to_owned(),
        });
    }
    Ok(length as usize)
}

pub(crate) fn array_length_from_descriptor_value(
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<usize, RuntimeError> {
    let number = crate::to_number_with_env(value, env)?;
    let length = crate::to_uint32_number(number);
    if f64::from(length) != number {
        return Err(RuntimeError {
            thrown: None,
            message: "RangeError: invalid array length".to_owned(),
        });
    }
    Ok(length as usize)
}

fn array_index_key(key: &JsString) -> Option<usize> {
    key.as_ascii().and_then(crate::array_index_property_key)
}

fn define_symbol_property_descriptor_on_value(
    target: Value,
    symbol: ObjectRef,
    descriptor: PropertyDescriptor,
    env: &mut crate::context::Context<'_>,
) -> Result<bool, RuntimeError> {
    match (target).view() {
        crate::ValueView::Object(object) => {
            let existing = object.own_symbol_property(&symbol);
            let defines_new_property = existing.is_none();
            let Some(property) = resolve_property_definition(existing, descriptor) else {
                return Ok(false);
            };
            if defines_new_property && !object.is_extensible() {
                return Ok(false);
            }
            object.define_symbol_property(symbol, property);
            Ok(true)
        }
        crate::ValueView::Map(map) => {
            let object = map.object();
            let existing = object.own_symbol_property(&symbol);
            let defines_new_property = existing.is_none();
            let Some(property) = resolve_property_definition(existing, descriptor) else {
                return Ok(false);
            };
            if defines_new_property && !object.is_extensible() {
                return Ok(false);
            }
            object.define_symbol_property(symbol, property);
            Ok(true)
        }
        crate::ValueView::Set(set) => {
            let object = set.object();
            let existing = object.own_symbol_property(&symbol);
            let defines_new_property = existing.is_none();
            let Some(property) = resolve_property_definition(existing, descriptor) else {
                return Ok(false);
            };
            if defines_new_property && !object.is_extensible() {
                return Ok(false);
            }
            object.define_symbol_property(symbol, property);
            Ok(true)
        }
        crate::ValueView::Function(function) => {
            let existing = function.own_symbol_property(&symbol);
            let defines_new_property = existing.is_none();
            let Some(property) = resolve_property_definition(existing, descriptor) else {
                return Ok(false);
            };
            if defines_new_property && !function.is_extensible() {
                return Ok(false);
            }
            function.define_symbol_property(symbol, property);
            Ok(true)
        }
        crate::ValueView::Array(elements) => {
            let existing = elements.own_symbol_property(&symbol);
            let defines_new_property = existing.is_none();
            let Some(property) = resolve_property_definition(existing, descriptor) else {
                return Ok(false);
            };
            if defines_new_property && !elements.is_extensible() {
                return Ok(false);
            }
            elements.define_symbol_property(symbol, property);
            Ok(true)
        }
        crate::ValueView::Proxy(proxy) => {
            let proxy_key = PropertyKey::Symbol(symbol.clone());
            let forward_descriptor = descriptor.clone();
            crate::proxy::proxy_define_property(
                proxy.clone(),
                &proxy_key,
                &descriptor,
                env,
                move |target, env| {
                    define_symbol_property_descriptor_on_value(
                        target,
                        symbol,
                        forward_descriptor,
                        env,
                    )
                },
            )
        }
        _ => {
            ensure_define_property_target(&target)?;
            Ok(false)
        }
    }
}

fn module_namespace_export_descriptor(
    object: &ObjectRef,
    key: &JsString,
) -> Result<Option<Property>, RuntimeError> {
    if !object.is_module_namespace_exotic() {
        return Ok(None);
    }
    let Some(mut property) = object.module_namespace_export_property(key)? else {
        return Ok(None);
    };
    property.writable = true;
    Ok(Some(property))
}

fn is_compatible_module_namespace_export_define(
    existing: &Property,
    descriptor: &PropertyDescriptor,
) -> bool {
    if descriptor.is_accessor_descriptor() {
        return false;
    }
    if descriptor.configurable_field() == Some(true) {
        return false;
    }
    if let Some(enumerable) = descriptor.enumerable_field()
        && !enumerable
    {
        return false;
    }
    if let Some(writable) = descriptor.writable_field()
        && !writable
    {
        return false;
    }
    if let Some(value) = descriptor.value_field()
        && !value.same_value(&existing.value)
    {
        return false;
    }
    true
}

pub(crate) fn define_property_on_value_key(
    target: Value,
    key: PropertyKey,
    descriptor: Property,
    env: &mut crate::context::Context<'_>,
) -> Result<bool, RuntimeError> {
    let key = match key {
        PropertyKey::String(key) => key,
        PropertyKey::Symbol(symbol) => {
            return define_symbol_property_on_value(target, symbol, descriptor, env);
        }
    };
    match (target).view() {
        crate::ValueView::Object(object) => {
            if crate::typed_array::is_typed_array_object(object)
                && let Some(ascii) = key.as_ascii()
            {
                let typed_array_descriptor =
                    PropertyDescriptor::from_complete_property(descriptor.clone());
                match crate::typed_array::define_indexed_property_descriptor(
                    object,
                    ascii,
                    &typed_array_descriptor,
                    env,
                )? {
                    crate::typed_array::IndexedDefine::Defined => return Ok(true),
                    crate::typed_array::IndexedDefine::Rejected => return Ok(false),
                    crate::typed_array::IndexedDefine::NotIndexed => {}
                }
            }
            if !object.has_own_property_js(&key) && !object.is_extensible() {
                return Ok(false);
            }
            if object
                .own_property_js(&key)
                .is_some_and(|property| !is_compatible_descriptor(&property, &descriptor))
            {
                return Ok(false);
            }
            object.define_js_property(&key, descriptor);
            env.sync_realm_global_object_js_property(object, &key);
            Ok(true)
        }
        crate::ValueView::Map(map) => {
            let object = map.object();
            if !object.has_own_property_js(&key) && !object.is_extensible() {
                return Ok(false);
            }
            if object
                .own_property_js(&key)
                .is_some_and(|property| !is_compatible_descriptor(&property, &descriptor))
            {
                return Ok(false);
            }
            object.define_js_property(&key, descriptor);
            Ok(true)
        }
        crate::ValueView::Set(set) => {
            let object = set.object();
            if !object.has_own_property_js(&key) && !object.is_extensible() {
                return Ok(false);
            }
            if object
                .own_property_js(&key)
                .is_some_and(|property| !is_compatible_descriptor(&property, &descriptor))
            {
                return Ok(false);
            }
            object.define_js_property(&key, descriptor);
            Ok(true)
        }
        crate::ValueView::Function(function) => {
            let existing = function_own_js_property_descriptor(function, &key);
            if existing.is_none() && !function.is_extensible() {
                return Ok(false);
            }
            if existing.is_some_and(|property| !is_compatible_descriptor(&property, &descriptor)) {
                return Ok(false);
            }
            function.define_js_property(&key, descriptor);
            Ok(true)
        }
        crate::ValueView::Array(elements) => {
            let existing = crate::array_own_js_property_descriptor(elements, &key);
            if existing.is_none() && !elements.is_extensible() {
                return Ok(false);
            }
            if existing.is_some_and(|property| !is_compatible_descriptor(&property, &descriptor)) {
                return Ok(false);
            }
            if key.eq_str("length") {
                if !matches!(descriptor.value.view(), crate::ValueView::Undefined) {
                    elements.set_len(crate::to_length_with_env(descriptor.value, env)?);
                }
                elements.set_length_writable(descriptor.writable);
            } else if array_index_key(&key)
                .is_some_and(|index| index >= elements.len() && !elements.is_length_writable())
            {
                return Ok(false);
            } else if !descriptor.is_accessor()
                && descriptor.enumerable
                && descriptor.writable
                && descriptor.configurable
                && let Some(index) = array_index_key(&key)
                && elements.dense_data_property_eligible(index)
            {
                return Ok(elements.set(index, descriptor.value));
            } else {
                elements.define_js_property(&key, descriptor);
            }
            Ok(true)
        }
        crate::ValueView::Proxy(proxy) => {
            let proxy_key = PropertyKey::String(key);
            let proxy_descriptor = PropertyDescriptor::from_complete_property(descriptor.clone());
            let forward_key = proxy_key.clone();
            crate::proxy::proxy_define_property(
                proxy.clone(),
                &proxy_key,
                &proxy_descriptor,
                env,
                move |target, env| {
                    define_property_on_value_key(target, forward_key, descriptor, env)
                },
            )
        }
        _ => {
            ensure_define_property_target(&target)?;
            unreachable!("define property target validation should reject unsupported values")
        }
    }
}

fn define_symbol_property_on_value(
    target: Value,
    symbol: ObjectRef,
    descriptor: Property,
    env: &mut crate::context::Context<'_>,
) -> Result<bool, RuntimeError> {
    match (target).view() {
        crate::ValueView::Object(object) => {
            if !object.has_own_symbol_property(&symbol) && !object.is_extensible() {
                return Ok(false);
            }
            if object
                .own_symbol_property(&symbol)
                .is_some_and(|property| !is_compatible_descriptor(&property, &descriptor))
            {
                return Ok(false);
            }
            object.define_symbol_property(symbol, descriptor);
            Ok(true)
        }
        crate::ValueView::Map(map) => {
            let object = map.object();
            if !object.has_own_symbol_property(&symbol) && !object.is_extensible() {
                return Ok(false);
            }
            if object
                .own_symbol_property(&symbol)
                .is_some_and(|property| !is_compatible_descriptor(&property, &descriptor))
            {
                return Ok(false);
            }
            object.define_symbol_property(symbol, descriptor);
            Ok(true)
        }
        crate::ValueView::Set(set) => {
            let object = set.object();
            if !object.has_own_symbol_property(&symbol) && !object.is_extensible() {
                return Ok(false);
            }
            if object
                .own_symbol_property(&symbol)
                .is_some_and(|property| !is_compatible_descriptor(&property, &descriptor))
            {
                return Ok(false);
            }
            object.define_symbol_property(symbol, descriptor);
            Ok(true)
        }
        crate::ValueView::Function(function) => {
            if !function.has_own_symbol_property(&symbol) && !function.is_extensible() {
                return Ok(false);
            }
            if function
                .own_symbol_property(&symbol)
                .is_some_and(|property| !is_compatible_descriptor(&property, &descriptor))
            {
                return Ok(false);
            }
            function.define_symbol_property(symbol, descriptor);
            Ok(true)
        }
        crate::ValueView::Array(elements) => {
            if !elements.has_own_symbol_property(&symbol) && !elements.is_extensible() {
                return Ok(false);
            }
            if elements
                .own_symbol_property(&symbol)
                .is_some_and(|property| !is_compatible_descriptor(&property, &descriptor))
            {
                return Ok(false);
            }
            elements.define_symbol_property(symbol, descriptor);
            Ok(true)
        }
        crate::ValueView::Proxy(proxy) => {
            let proxy_key = PropertyKey::Symbol(symbol.clone());
            let proxy_descriptor = PropertyDescriptor::from_complete_property(descriptor.clone());
            crate::proxy::proxy_define_property(
                proxy.clone(),
                &proxy_key,
                &proxy_descriptor,
                env,
                move |target, env| define_symbol_property_on_value(target, symbol, descriptor, env),
            )
        }
        _ => {
            ensure_define_property_target(&target)?;
            Ok(false)
        }
    }
}

fn is_compatible_descriptor(existing: &Property, descriptor: &Property) -> bool {
    if existing.configurable {
        return true;
    }
    if descriptor.configurable {
        return false;
    }
    existing.writable || !descriptor.writable
}

fn ensure_define_property_target(target: &Value) -> Result<(), RuntimeError> {
    match target.view() {
        crate::ValueView::Object(_)
        | crate::ValueView::Function(_)
        | crate::ValueView::Array(_)
        | crate::ValueView::Map(_)
        | crate::ValueView::Set(_)
        | crate::ValueView::Proxy(_) => Ok(()),
        crate::ValueView::String(_)
        | crate::ValueView::Number(_)
        | crate::ValueView::BigInt(_)
        | crate::ValueView::Boolean(_) => Err(RuntimeError {
            thrown: None,
            message: "Object.defineProperty primitive targets are not implemented".to_owned(),
        }),
        crate::ValueView::Null | crate::ValueView::Undefined => Err(RuntimeError {
            thrown: None,
            message: "Object.defineProperty target must be an object".to_owned(),
        }),
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::define_property_on_value_key;
    use crate::{ArrayRef, Property, PropertyKey, Value, function::new_realm};

    #[test]
    fn default_array_index_definitions_use_dense_storage() {
        let array =
            ArrayRef::new_with_length_in_domain(&crate::property::atom::AtomDomain::new(), 2);
        let mut env_root = crate::context::HostRoot::new(new_realm(HashMap::new()));
        let mut env = env_root.context();

        for (index, value) in [3.0, 5.0].into_iter().enumerate() {
            assert_eq!(
                define_property_on_value_key(
                    Value::array(array.clone()),
                    PropertyKey::String(index.to_string().into()),
                    Property::data(Value::number(value), true, true, true),
                    &mut env,
                ),
                Ok(true)
            );
        }

        assert_eq!(array.direct_dense_index_value(0), Some(Value::number(3.0)));
        assert_eq!(array.direct_dense_index_value(1), Some(Value::number(5.0)));
    }
}
