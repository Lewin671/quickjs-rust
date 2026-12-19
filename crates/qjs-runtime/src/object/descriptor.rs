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
    let mut current = value;
    let mut hops: u32 = 0;
    loop {
        if hops != 0 && (hops & 0xff) == 0 {
            env.poll_interrupt()?;
        }
        match current.into_owned() {
            crate::ValueOwned::Object(object)
                if crate::typed_array::is_typed_array_object(&object) =>
            {
                return Ok(match key {
                    PropertyKey::Index(idx) => {
                        crate::typed_array::typed_array_own_index_property_descriptor(
                            &object,
                            *idx as usize,
                        )
                    }
                    PropertyKey::String(key) => {
                        crate::typed_array::typed_array_own_js_property_descriptor(&object, key)
                    }
                    PropertyKey::Symbol(symbol) => object.own_symbol_property(symbol),
                });
            }
            crate::ValueOwned::Object(object) => {
                return Ok(match key {
                    PropertyKey::Index(idx) => {
                        if object.is_module_namespace_exotic() {
                            let key = PropertyKey::index_to_js_string(*idx);
                            if let Some(property) =
                                module_namespace_export_descriptor(&object, &key)?
                            {
                                return Ok(Some(property));
                            }
                        }
                        mapped_argument_external_descriptor(object.own_index_property(*idx), env)?
                    }
                    PropertyKey::String(key) => {
                        match module_namespace_export_descriptor(&object, key)? {
                            Some(property) => Some(property),
                            None => mapped_argument_external_descriptor(
                                object.own_property_js(key),
                                env,
                            )?,
                        }
                    }
                    PropertyKey::Symbol(symbol) => object.own_symbol_property(symbol),
                });
            }
            crate::ValueOwned::Map(map) => {
                let object = map.object_ref();
                return Ok(match key {
                    PropertyKey::Index(idx) => object.own_index_property(*idx),
                    PropertyKey::String(key) => object.own_property_js(key),
                    PropertyKey::Symbol(symbol) => object.own_symbol_property(symbol),
                });
            }
            crate::ValueOwned::Set(set) => {
                let object = set.object_ref();
                return Ok(match key {
                    PropertyKey::Index(idx) => object.own_index_property(*idx),
                    PropertyKey::String(key) => object.own_property_js(key),
                    PropertyKey::Symbol(symbol) => object.own_symbol_property(symbol),
                });
            }
            crate::ValueOwned::Proxy(proxy) => {
                current = proxy.target();
                hops = hops.wrapping_add(1);
            }
            crate::ValueOwned::Function(function) => {
                return Ok(match key {
                    PropertyKey::Index(idx) => {
                        let key = PropertyKey::index_to_js_string(*idx);
                        function_own_js_property_descriptor(&function, &key)
                    }
                    PropertyKey::String(key) => function_own_js_property_descriptor(&function, key),
                    PropertyKey::Symbol(symbol) => {
                        function_own_symbol_property_descriptor(&function, symbol)
                    }
                });
            }
            crate::ValueOwned::Array(elements) => {
                return Ok(match key {
                    PropertyKey::Index(idx) => {
                        crate::property::array_own_index_property_descriptor(
                            &elements,
                            *idx as usize,
                        )
                    }
                    PropertyKey::String(key) => {
                        crate::array_own_js_property_descriptor(&elements, key)
                    }
                    PropertyKey::Symbol(symbol) => elements.own_symbol_property(symbol),
                });
            }
            crate::ValueOwned::String(value) => {
                return Ok(match key {
                    PropertyKey::Index(idx) => value.unit_at(*idx as usize).map(|unit| {
                        Property::data(
                            Value::string(JsString::from_code_unit(unit)),
                            true,
                            false,
                            false,
                        )
                    }),
                    PropertyKey::String(key) => {
                        crate::string::string_own_js_property_descriptor(&value, key)
                    }
                    PropertyKey::Symbol(_) => None,
                });
            }
            crate::ValueOwned::Number(_)
            | crate::ValueOwned::BigInt(_)
            | crate::ValueOwned::Boolean(_)
            | crate::ValueOwned::Null
            | crate::ValueOwned::Undefined => return Ok(None),
        }
    }
}

pub(crate) fn define_property_descriptor_on_value_key(
    target: Value,
    key: PropertyKey,
    descriptor: PropertyDescriptor,
    env: &mut crate::context::Context<'_>,
) -> Result<bool, RuntimeError> {
    match target.view() {
        crate::ValueView::Object(object) => match key {
            PropertyKey::Index(idx) => {
                if object.is_array_prototype_exotic() {
                    let key = PropertyKey::index_to_js_string(idx);
                    return super::define_array_prototype_property(object, &key, descriptor, env);
                }
                if crate::typed_array::is_typed_array_object(object) {
                    return crate::typed_array::define_integer_indexed_property_descriptor(
                        object,
                        idx as usize,
                        &descriptor,
                        env,
                    );
                }
                if object.is_module_namespace_exotic()
                    && let Some(existing) = object.own_index_property(idx)
                {
                    return Ok(is_compatible_module_namespace_export_define(
                        &existing,
                        &descriptor,
                    ));
                }
                let existing = object.own_index_property(idx);
                let defines_new_property = existing.is_none();
                let mapped_argument = mapped_argument_accessors(existing.as_ref());
                let original_descriptor = descriptor.clone();
                let descriptor =
                    mapped_argument_descriptor(descriptor, mapped_argument.as_ref(), env)?;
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
                object.define_index_property(idx, property);
                Ok(true)
            }
            PropertyKey::String(key) => {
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
                let descriptor =
                    mapped_argument_descriptor(descriptor, mapped_argument.as_ref(), env)?;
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
            PropertyKey::Symbol(symbol) => {
                Ok(define_ordinary_object_symbol(object, symbol, descriptor))
            }
        },
        crate::ValueView::Map(map) => {
            Ok(define_ordinary_object_key(&map.object(), key, descriptor))
        }
        crate::ValueView::Set(set) => {
            Ok(define_ordinary_object_key(&set.object(), key, descriptor))
        }
        crate::ValueView::Function(function) => match key {
            PropertyKey::Index(idx) => {
                let key = PropertyKey::index_to_js_string(idx);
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
            PropertyKey::String(key) => {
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
            PropertyKey::Symbol(symbol) => {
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
        },
        crate::ValueView::Array(elements) => match key {
            PropertyKey::Index(idx) => {
                let index = idx as usize;
                let existing =
                    crate::property::array_own_index_property_descriptor(elements, index);
                let defines_new_property = existing.is_none();
                let Some(property) = resolve_property_definition(existing, descriptor) else {
                    return Ok(false);
                };
                if defines_new_property && !elements.is_extensible() {
                    return Ok(false);
                }
                if index >= elements.len() && !elements.is_length_writable() {
                    return Ok(false);
                }
                elements.define_index_property(index, property);
                Ok(true)
            }
            PropertyKey::String(key) => {
                if key.eq_str("length") {
                    return define_array_length_property(elements, descriptor, env);
                }
                let existing = crate::array_own_js_property_descriptor(elements, &key);
                let defines_new_property = existing.is_none();
                let Some(property) = resolve_property_definition(existing, descriptor) else {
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
                elements.define_js_property(&key, property);
                Ok(true)
            }
            PropertyKey::Symbol(symbol) => {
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
        },
        crate::ValueView::Proxy(proxy) => {
            let forward_descriptor = descriptor.clone();
            let forward_key = key.clone();
            crate::proxy::proxy_define_property(
                proxy.clone(),
                &key,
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

fn define_ordinary_object_key(
    object: &ObjectRef,
    key: PropertyKey,
    descriptor: PropertyDescriptor,
) -> bool {
    match key {
        PropertyKey::Index(idx) => {
            let existing = object.own_index_property(idx);
            let defines_new_property = existing.is_none();
            let Some(property) = resolve_property_definition(existing, descriptor) else {
                return false;
            };
            if defines_new_property && !object.is_extensible() {
                return false;
            }
            object.define_index_property(idx, property);
            true
        }
        PropertyKey::String(key) => {
            let existing = object.own_property_js(&key);
            let defines_new_property = existing.is_none();
            let Some(property) = resolve_property_definition(existing, descriptor) else {
                return false;
            };
            if defines_new_property && !object.is_extensible() {
                return false;
            }
            object.define_js_property(&key, property);
            true
        }
        PropertyKey::Symbol(symbol) => define_ordinary_object_symbol(object, symbol, descriptor),
    }
}

fn define_ordinary_object_symbol(
    object: &ObjectRef,
    symbol: ObjectRef,
    descriptor: PropertyDescriptor,
) -> bool {
    let existing = object.own_symbol_property(&symbol);
    let defines_new_property = existing.is_none();
    let Some(property) = resolve_property_definition(existing, descriptor) else {
        return false;
    };
    if defines_new_property && !object.is_extensible() {
        return false;
    }
    object.define_symbol_property(symbol, property);
    true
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

pub(crate) fn is_mapped_argument_property(property: &Property) -> bool {
    mapped_argument_accessors(Some(property)).is_some()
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
    define_property_descriptor_on_value_key(
        target,
        key,
        PropertyDescriptor::from_complete_property(descriptor),
        env,
    )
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

    #[test]
    fn unified_delete_and_define_preserve_exotic_semantics() {
        let out = crate::eval(
            r#"
            // 1. Reflect.deleteProperty on Function + Symbol (configurable vs non-configurable)
            function fnTarget() {}
            const sCfg = Symbol("cfg");
            const sFix = Symbol("fix");
            Object.defineProperty(fnTarget, sCfg, { value: 1, configurable: true });
            Object.defineProperty(fnTarget, sFix, { value: 2, configurable: false });
            const dCfg = Reflect.deleteProperty(fnTarget, sCfg);
            const dFix = Reflect.deleteProperty(fnTarget, sFix);
            const hasCfgAfter = sCfg in fnTarget;
            const hasFixAfter = sFix in fnTarget;

            // 2. Nested Proxy deleteProperty invokes inner trap and propagates revoked inner Proxy TypeError
            let innerCalls = 0;
            const innerObj = { a: 1 };
            const innerProxy = new Proxy(innerObj, {
                deleteProperty(t, k) {
                    innerCalls++;
                    return delete t[k];
                },
            });
            const outerProxy = new Proxy(innerProxy, {});
            const dNested = Reflect.deleteProperty(outerProxy, "a");

            const rev = Proxy.revocable({ b: 2 }, {});
            const wrapRev = new Proxy(rev.proxy, {});
            rev.revoke();
            let revThrew = false;
            try {
                Reflect.deleteProperty(wrapRev, "b");
            } catch (e) {
                revThrew = e instanceof TypeError;
            }

            // 3. Proxy around globalThis deletes global property and stays visible
            globalThis.__phase3_proxy_del = 42;
            const gProxy = new Proxy(globalThis, {});
            const dGlobal = delete gProxy.__phase3_proxy_del;
            const hasGlobal = "__phase3_proxy_del" in globalThis;

            // 4. JSON.parse reviver deleting Array element keeps Array semantics
            const parsed = JSON.parse("[10, 20, 30]", (k, v) => (k === "1" ? undefined : v));
            const jsonOk = parsed.length === 3 && parsed[0] === 10 && !(1 in parsed) && parsed[2] === 30;

            // 5. Array.prototype.concat custom species invokes length setter (ES2025 Set)
            let observedLen = -1;
            class CustomSpecies extends Array {
                constructor() {
                    super();
                    return {
                        set length(v) { observedLen = v; },
                    };
                }
            }
            const src = [1, 2];
            src.constructor = { [Symbol.species]: CustomSpecies };
            const concatted = src.concat([3]);

            // 6. Mapped arguments redefinition via class/computed property paths respects descriptor rules
            function mappedArgs(x) {
                Object.defineProperty(arguments, "0", { value: 99, writable: false });
                return x + ":" + arguments[0];
            }
            const mappedOk = mappedArgs(5);
            const delStrLen = delete "abc".length;

            [
                dCfg, dFix, hasCfgAfter, hasFixAfter,
                dNested, innerCalls, "a" in innerObj,
                revThrew, dGlobal, hasGlobal,
                jsonOk, observedLen, concatted[2], mappedOk, delStrLen,
            ].join("|");
            "#,
        )
        .expect("eval");
        assert_eq!(
            out,
            Value::string_from_utf8(
                "true|false|false|true|true|1|false|true|true|false|true|3|3|99:99|false"
            )
        );
    }
}
