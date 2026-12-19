use crate::reflect::target::ensure_reflect_object_target;
use crate::{
    ObjectRef, Property, PropertyKey, RuntimeError, Value, call_function,
    object::{
        PropertyDescriptor, define_property_descriptor_on_value_key, own_property_descriptor_key,
    },
};

pub(crate) fn native_reflect_set(
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let target = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    ensure_reflect_object_target(&target, "Reflect.set")?;
    let key = crate::to_property_key_value(
        argument_values
            .get(1)
            .cloned()
            .unwrap_or(Value::undefined()),
        env,
    )?;
    let value = argument_values
        .get(2)
        .cloned()
        .unwrap_or(Value::undefined());
    let receiver = argument_values
        .get(3)
        .cloned()
        .unwrap_or_else(|| target.clone());

    Ok(Value::boolean(ordinary_set(
        target, &key, value, receiver, env,
    )?))
}

pub(crate) fn ordinary_set(
    target: Value,
    key: &PropertyKey,
    value: Value,
    receiver: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<bool, RuntimeError> {
    let mut current = target;
    let mut hops: u32 = 0;
    loop {
        if hops != 0 && (hops & 0xff) == 0 {
            env.poll_interrupt()?;
        }
        if let crate::ValueView::Proxy(proxy) = current.view() {
            return crate::proxy::proxy_set(proxy.clone(), key, value, receiver, env);
        }

        // Module namespace exotic [[Set]] returns false for every property key and
        // receiver. Do not expose its virtual writable export descriptors to
        // OrdinarySetWithOwnDescriptor: those descriptors exist for reflection,
        // but they never make assignment through the namespace succeed.
        if matches!(current.view(), crate::ValueView::Object(object) if object.is_module_namespace_exotic())
        {
            return Ok(false);
        }

        if let crate::ValueView::Object(object) = current.view()
            && crate::typed_array::is_typed_array_object(object)
        {
            match key {
                PropertyKey::Index(idx) => {
                    if crate::typed_array::typed_array_buffer(object)
                        .is_some_and(|buffer| crate::array_buffer::is_immutable(&buffer))
                    {
                        return Ok(false);
                    }
                    let index = *idx as usize;
                    let same_receiver =
                        matches!(receiver.view(), crate::ValueView::Object(r) if object.ptr_eq(r));
                    if same_receiver {
                        return crate::typed_array::set_integer_indexed_element(
                            object, index, value, env,
                        );
                    }
                    if !crate::typed_array::is_valid_integer_index(object, index) {
                        return Ok(true);
                    }
                }
                PropertyKey::String(key) => {
                    if let Some(ascii) = key.as_ascii() {
                        if crate::typed_array::canonical_numeric_index(ascii).is_some()
                            && crate::typed_array::typed_array_buffer(object)
                                .is_some_and(|buffer| crate::array_buffer::is_immutable(&buffer))
                        {
                            return Ok(false);
                        }
                        if let Some(index_valid) =
                            crate::typed_array::canonical_index_is_valid(object, ascii)
                        {
                            let same_receiver = matches!(receiver.view(), crate::ValueView::Object(r) if object.ptr_eq(r));
                            if same_receiver {
                                let crate::typed_array::IndexedWrite::Handled(written) =
                                    crate::typed_array::set_indexed_element(
                                        object,
                                        ascii,
                                        value.clone(),
                                        env,
                                    )?
                                else {
                                    unreachable!("canonical numeric key must be handled");
                                };
                                return Ok(written);
                            }
                            if !index_valid {
                                return Ok(true);
                            }
                        }
                    }
                }
                PropertyKey::Symbol(_) => {}
            }
        }

        if let Some(property) = own_property_descriptor_key(current.clone(), key, env)? {
            return ordinary_set_with_descriptor(property, key, value, receiver, env);
        }

        // OrdinarySet with no own descriptor: forward to the parent's [[Set]] via
        // the [[Prototype]] slot so a Proxy in the chain dispatches its `set` trap
        // with the original receiver, and a function prototype is walked too.
        let Some(prototype) = crate::value_prototype_slot(current, env) else {
            return set_receiver_data_property(receiver, key, value, env);
        };
        current = prototype.into_value();
        hops = hops.wrapping_add(1);
    }
}

fn ordinary_set_with_descriptor(
    property: Property,
    key: &PropertyKey,
    value: Value,
    receiver: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<bool, RuntimeError> {
    if property.is_accessor() {
        let (_, setter) = property
            .into_accessor_parts()
            .expect("accessor properties have accessor state");
        let Some(setter) = setter else {
            return Ok(false);
        };
        env.check_call_entry()?;
        call_function(setter, receiver, vec![value], env, false)?;
        return Ok(true);
    }
    if !property.writable {
        return Ok(false);
    }
    set_receiver_data_property(receiver, key, value, env)
}

fn set_receiver_data_property(
    receiver: Value,
    property_key: &PropertyKey,
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<bool, RuntimeError> {
    if matches!(property_key, PropertyKey::Symbol(_)) {
        return set_receiver_symbol_data_property(receiver, property_key, value, env);
    }
    if let PropertyKey::Index(idx) = *property_key {
        return set_receiver_index_data_property(receiver, idx, value, env);
    }
    let PropertyKey::String(key) = property_key else {
        unreachable!("handled Symbol and Index variants above");
    };
    match receiver.into_owned() {
        crate::ValueOwned::Object(object) => {
            if crate::symbol::is_symbol_primitive(&object) {
                return Ok(false);
            }
            if object.is_module_namespace_exotic() {
                let _ = own_property_descriptor_key(Value::object(object), property_key, env)?;
                return Ok(false);
            }
            if crate::typed_array::is_typed_array_object(&object)
                && let Some(ascii) = key.as_ascii()
            {
                match crate::typed_array::define_indexed_element_value(
                    &object,
                    ascii,
                    value.clone(),
                    env,
                )? {
                    crate::typed_array::IndexedDefine::Defined => return Ok(true),
                    crate::typed_array::IndexedDefine::Rejected => return Ok(false),
                    crate::typed_array::IndexedDefine::NotIndexed => {}
                }
            }
            if object.is_array_prototype_exotic() {
                let descriptor = match object.own_property_js(key) {
                    Some(existing) if existing.is_accessor() || !existing.writable => {
                        return Ok(false);
                    }
                    Some(_) => PropertyDescriptor::data_value(value),
                    None => PropertyDescriptor::data(value, true, true, true),
                };
                return crate::object::define_array_prototype_property(
                    &object, key, descriptor, env,
                );
            }
            let descriptor = match object.own_property_js(key) {
                Some(existing) if crate::object::is_mapped_argument_property(&existing) => {
                    return define_property_descriptor_on_value_key(
                        Value::object(object),
                        property_key.clone(),
                        PropertyDescriptor::data_value(value),
                        env,
                    );
                }
                Some(existing) if existing.is_accessor() || !existing.writable => return Ok(false),
                Some(existing) => Property::data(
                    value,
                    existing.enumerable,
                    existing.writable,
                    existing.configurable,
                ),
                None if !object.is_extensible() => return Ok(false),
                None => Property::enumerable(value),
            };
            object.define_js_property(key, descriptor);
            env.sync_realm_global_object_js_property(&object, key);
            Ok(true)
        }
        crate::ValueOwned::Array(elements) => {
            // OrdinarySetWithOwnDescriptor must inspect the Receiver's own
            // descriptor before defining through it. In particular, a writable
            // data property on the original target may not overwrite an
            // accessor or non-writable property already owned by an Array
            // receiver. Route the accepted write through Array
            // [[DefineOwnProperty]] so index/length invariants remain intact.
            let receiver = Value::array(elements);
            let descriptor = match own_property_descriptor_key(receiver.clone(), property_key, env)?
            {
                Some(existing) if existing.is_accessor() || !existing.writable => {
                    return Ok(false);
                }
                Some(existing) => PropertyDescriptor::data(
                    value,
                    existing.writable,
                    existing.enumerable,
                    existing.configurable,
                ),
                None => PropertyDescriptor::data(value, true, true, true),
            };
            define_property_descriptor_on_value_key(receiver, property_key.clone(), descriptor, env)
        }
        crate::ValueOwned::Function(function) => {
            let descriptor = match crate::function_own_js_property_descriptor(&function, key) {
                Some(existing) if !existing.writable => return Ok(false),
                Some(existing) => Property::data(
                    value,
                    existing.enumerable,
                    existing.writable,
                    existing.configurable,
                ),
                None if !function.is_extensible() => return Ok(false),
                None => Property::enumerable(value),
            };
            function.define_js_property(key, descriptor);
            Ok(true)
        }
        crate::ValueOwned::Map(map) => {
            let object = map.object();
            let descriptor = match object.own_property_js(key) {
                Some(existing) if existing.is_accessor() || !existing.writable => return Ok(false),
                Some(existing) => Property::data(
                    value,
                    existing.enumerable,
                    existing.writable,
                    existing.configurable,
                ),
                None if !object.is_extensible() => return Ok(false),
                None => Property::enumerable(value),
            };
            object.define_js_property(key, descriptor);
            Ok(true)
        }
        crate::ValueOwned::Set(set) => {
            let object = set.object();
            let descriptor = match object.own_property_js(key) {
                Some(existing) if existing.is_accessor() || !existing.writable => return Ok(false),
                Some(existing) => Property::data(
                    value,
                    existing.enumerable,
                    existing.writable,
                    existing.configurable,
                ),
                None if !object.is_extensible() => return Ok(false),
                None => Property::enumerable(value),
            };
            object.define_js_property(key, descriptor);
            Ok(true)
        }
        crate::ValueOwned::Proxy(proxy) => {
            set_proxy_receiver_data_property(proxy, property_key.clone(), value, env)
        }
        crate::ValueOwned::String(_)
        | crate::ValueOwned::Number(_)
        | crate::ValueOwned::BigInt(_)
        | crate::ValueOwned::Boolean(_)
        | crate::ValueOwned::Null
        | crate::ValueOwned::Undefined => Ok(false),
    }
}

fn set_receiver_index_data_property(
    receiver: Value,
    idx: u32,
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<bool, RuntimeError> {
    let property_key = PropertyKey::Index(idx);
    match receiver.into_owned() {
        crate::ValueOwned::Object(object) => {
            if crate::symbol::is_symbol_primitive(&object) {
                return Ok(false);
            }
            if object.is_module_namespace_exotic() {
                let _ = own_property_descriptor_key(Value::object(object), &property_key, env)?;
                return Ok(false);
            }
            if crate::typed_array::is_typed_array_object(&object) {
                return crate::typed_array::define_integer_indexed_element_value(
                    &object,
                    idx as usize,
                    value,
                    env,
                );
            }
            if object.is_array_prototype_exotic() {
                let key = PropertyKey::index_to_js_string(idx);
                let descriptor = match object.own_index_property(idx) {
                    Some(existing) if existing.is_accessor() || !existing.writable => {
                        return Ok(false);
                    }
                    Some(_) => PropertyDescriptor::data_value(value),
                    None => PropertyDescriptor::data(value, true, true, true),
                };
                return crate::object::define_array_prototype_property(
                    &object, &key, descriptor, env,
                );
            }
            let descriptor = match object.own_index_property(idx) {
                Some(existing) if crate::object::is_mapped_argument_property(&existing) => {
                    return define_property_descriptor_on_value_key(
                        Value::object(object),
                        property_key,
                        PropertyDescriptor::data_value(value),
                        env,
                    );
                }
                Some(existing) if existing.is_accessor() || !existing.writable => return Ok(false),
                Some(existing) => Property::data(
                    value,
                    existing.enumerable,
                    existing.writable,
                    existing.configurable,
                ),
                None if !object.is_extensible() => return Ok(false),
                None => Property::enumerable(value),
            };
            object.define_index_property(idx, descriptor);
            Ok(true)
        }
        crate::ValueOwned::Array(elements) => {
            let receiver = Value::array(elements);
            let descriptor =
                match own_property_descriptor_key(receiver.clone(), &property_key, env)? {
                    Some(existing) if existing.is_accessor() || !existing.writable => {
                        return Ok(false);
                    }
                    Some(existing) => PropertyDescriptor::data(
                        value,
                        existing.writable,
                        existing.enumerable,
                        existing.configurable,
                    ),
                    None => PropertyDescriptor::data(value, true, true, true),
                };
            define_property_descriptor_on_value_key(receiver, property_key, descriptor, env)
        }
        crate::ValueOwned::Function(function) => {
            let key = PropertyKey::index_to_js_string(idx);
            let descriptor = match crate::function_own_js_property_descriptor(&function, &key) {
                Some(existing) if !existing.writable => return Ok(false),
                Some(existing) => Property::data(
                    value,
                    existing.enumerable,
                    existing.writable,
                    existing.configurable,
                ),
                None if !function.is_extensible() => return Ok(false),
                None => Property::enumerable(value),
            };
            function.define_js_property(&key, descriptor);
            Ok(true)
        }
        crate::ValueOwned::Map(map) => {
            let object = map.object();
            let descriptor = match object.own_index_property(idx) {
                Some(existing) if existing.is_accessor() || !existing.writable => return Ok(false),
                Some(existing) => Property::data(
                    value,
                    existing.enumerable,
                    existing.writable,
                    existing.configurable,
                ),
                None if !object.is_extensible() => return Ok(false),
                None => Property::enumerable(value),
            };
            object.define_index_property(idx, descriptor);
            Ok(true)
        }
        crate::ValueOwned::Set(set) => {
            let object = set.object();
            let descriptor = match object.own_index_property(idx) {
                Some(existing) if existing.is_accessor() || !existing.writable => return Ok(false),
                Some(existing) => Property::data(
                    value,
                    existing.enumerable,
                    existing.writable,
                    existing.configurable,
                ),
                None if !object.is_extensible() => return Ok(false),
                None => Property::enumerable(value),
            };
            object.define_index_property(idx, descriptor);
            Ok(true)
        }
        crate::ValueOwned::Proxy(proxy) => {
            set_proxy_receiver_data_property(proxy, property_key, value, env)
        }
        crate::ValueOwned::String(_)
        | crate::ValueOwned::Number(_)
        | crate::ValueOwned::BigInt(_)
        | crate::ValueOwned::Boolean(_)
        | crate::ValueOwned::Null
        | crate::ValueOwned::Undefined => Ok(false),
    }
}

fn set_receiver_symbol_data_property(
    receiver: Value,
    key: &PropertyKey,
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<bool, RuntimeError> {
    let PropertyKey::Symbol(symbol) = key else {
        unreachable!("symbol set helper should only receive symbol keys");
    };
    match receiver.into_owned() {
        crate::ValueOwned::Object(object) => {
            if crate::symbol::is_symbol_primitive(&object) {
                return Ok(false);
            }
            set_object_symbol_data_property(object, symbol.clone(), value)
        }
        crate::ValueOwned::Map(map) => {
            set_object_symbol_data_property(map.object(), symbol.clone(), value)
        }
        crate::ValueOwned::Set(set) => {
            set_object_symbol_data_property(set.object(), symbol.clone(), value)
        }
        crate::ValueOwned::Function(function) => {
            let descriptor = match function.own_symbol_property(symbol) {
                Some(existing) if !existing.writable => return Ok(false),
                Some(existing) => Property::data(
                    value,
                    existing.enumerable,
                    existing.writable,
                    existing.configurable,
                ),
                None if !function.is_extensible() => return Ok(false),
                None => Property::enumerable(value),
            };
            function.define_symbol_property(symbol.clone(), descriptor);
            Ok(true)
        }
        crate::ValueOwned::Array(elements) => {
            let descriptor = match elements.own_symbol_property(symbol) {
                Some(existing) if !existing.writable => return Ok(false),
                Some(existing) => Property::data(
                    value,
                    existing.enumerable,
                    existing.writable,
                    existing.configurable,
                ),
                None if !elements.is_extensible() => return Ok(false),
                None => Property::enumerable(value),
            };
            elements.define_symbol_property(symbol.clone(), descriptor);
            Ok(true)
        }
        crate::ValueOwned::Proxy(proxy) => {
            set_proxy_receiver_data_property(proxy, PropertyKey::Symbol(symbol.clone()), value, env)
        }
        crate::ValueOwned::String(_)
        | crate::ValueOwned::Number(_)
        | crate::ValueOwned::BigInt(_)
        | crate::ValueOwned::Boolean(_)
        | crate::ValueOwned::Null
        | crate::ValueOwned::Undefined => Ok(false),
    }
}

/// OrdinarySetWithOwnDescriptor's receiver update for an exotic Proxy.
/// `[[GetOwnProperty]]` and `[[DefineOwnProperty]]` must both dispatch through
/// the receiver, and updating an existing data property exposes a value-only
/// descriptor to the `defineProperty` trap.
fn set_proxy_receiver_data_property(
    proxy: crate::proxy::ProxyRef,
    key: PropertyKey,
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<bool, RuntimeError> {
    let receiver = Value::proxy(proxy.clone());
    let existing =
        crate::proxy::proxy_get_own_property_descriptor(proxy, &key, env, |target, env| {
            crate::object::own_property_descriptor_key(target, &key, env)
        })?;
    let descriptor = match existing {
        Some(existing) if existing.is_accessor() || !existing.writable => return Ok(false),
        Some(_) => PropertyDescriptor::data_value(value),
        None => PropertyDescriptor::data(value, true, true, true),
    };
    define_property_descriptor_on_value_key(receiver, key, descriptor, env)
}

fn set_object_symbol_data_property(
    object: ObjectRef,
    symbol: ObjectRef,
    value: Value,
) -> Result<bool, RuntimeError> {
    let descriptor = match object.own_symbol_property(&symbol) {
        Some(existing) if !existing.writable => return Ok(false),
        Some(existing) => Property::data(
            value,
            existing.enumerable,
            existing.writable,
            existing.configurable,
        ),
        None if !object.is_extensible() => return Ok(false),
        None => Property::enumerable(value),
    };
    object.define_symbol_property(symbol, descriptor);
    Ok(true)
}
