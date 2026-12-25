//! Canonical ES2025 `[[Set]]` internal method (`OrdinarySet` / `OrdinarySetWithOwnDescriptor`).
//!
//! Owns the full recursive property-write semantics across plain objects,
//! `Map`/`Set` wrappers, `Array`, `Function`, `TypedArray`, module namespace
//! exotics, `Array.prototype` exotic length handling, and `Proxy` targets/receivers.
//!
//! Layering invariant: `property/set.rs` sits below `bytecode/vm_set.rs`,
//! `object/`, and `reflect/`; all higher layers delegate here rather than
//! `bytecode` calling up into `reflect`.

use crate::object::{
    PropertyDescriptor, define_property_descriptor_on_value_key, own_property_descriptor_key,
};
use crate::{ObjectRef, Property, PropertyKey, RuntimeError, Value, call_function};

use super::observable_own_property_descriptor;

/// Result of inspecting the resolved (own or inherited) descriptor in the first
/// part of `OrdinarySet`.
pub(crate) enum SetStep {
    /// Operation finished: a setter ran (`true`) or a non-writable data
    /// property / getter-only accessor rejected the write (`false`).
    Done(bool),
    /// Caller should create or overwrite an own data property on the receiver.
    WriteData,
}

/// Evaluates the accessor / writability prelude of `OrdinarySet` for a resolved
/// own-or-inherited `property`.
pub(crate) fn apply_set_step(
    property: Option<Property>,
    receiver: Value,
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<SetStep, RuntimeError> {
    let Some(property) = property else {
        return Ok(SetStep::WriteData);
    };
    if property.is_accessor() {
        let (_, setter) = property
            .into_accessor_parts()
            .expect("accessor properties have accessor state");
        return match setter {
            Some(setter) => {
                env.check_call_entry()?;
                call_function(setter, receiver, vec![value], env, false)?;
                Ok(SetStep::Done(true))
            }
            None => Ok(SetStep::Done(false)),
        };
    }
    if !property.writable {
        return Ok(SetStep::Done(false));
    }
    Ok(SetStep::WriteData)
}

/// Canonical ES2025 `target.[[Set]](key, value, receiver)`.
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

        // Module namespace exotic [[Set]] returns false for every property key
        // and receiver without consulting virtual writable export descriptors.
        if matches!(current.view(), crate::ValueView::Object(object) if object.is_module_namespace_exotic())
        {
            return Ok(false);
        }

        if let crate::ValueView::Object(object) = current.view()
            && crate::typed_array::is_typed_array_object(object)
            && let Some(result) = try_typed_array_exotic_set(object, key, &value, &receiver, env)?
        {
            return Ok(result);
        }

        if let Some(property) = own_property_descriptor_key(current.clone(), key, env)? {
            return match apply_set_step(Some(property), receiver.clone(), value.clone(), env)? {
                SetStep::Done(ok) => Ok(ok),
                SetStep::WriteData => set_receiver_data_property(receiver, key, value, env),
            };
        }

        // OrdinarySet with no own descriptor: forward to the parent's [[Set]]
        // via [[Prototype]] so a Proxy in the chain runs its `set` trap with
        // the original receiver and function prototypes are walked too.
        let Some(prototype) = crate::value_prototype_slot(current, env) else {
            return set_receiver_data_property(receiver, key, value, env);
        };
        current = prototype.into_value();
        hops = hops.wrapping_add(1);
    }
}

fn try_typed_array_exotic_set(
    object: &ObjectRef,
    key: &PropertyKey,
    value: &Value,
    receiver: &Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Option<bool>, RuntimeError> {
    let same_receiver = matches!(receiver.view(), crate::ValueView::Object(r) if object.ptr_eq(r));
    match key {
        PropertyKey::Index(idx) => {
            if crate::typed_array::typed_array_buffer(object)
                .is_some_and(|buffer| crate::array_buffer::is_immutable(&buffer))
            {
                return Ok(Some(false));
            }
            let index = *idx as usize;
            if same_receiver {
                return Ok(Some(crate::typed_array::set_integer_indexed_element(
                    object,
                    index,
                    value.clone(),
                    env,
                )?));
            }
            if !crate::typed_array::is_valid_integer_index(object, index) {
                return Ok(Some(true));
            }
            Ok(None)
        }
        PropertyKey::String(key) => {
            let Some(ascii) = key.as_ascii() else {
                return Ok(None);
            };
            if crate::typed_array::canonical_numeric_index(ascii).is_some()
                && crate::typed_array::typed_array_buffer(object)
                    .is_some_and(|buffer| crate::array_buffer::is_immutable(&buffer))
            {
                return Ok(Some(false));
            }
            let Some(index_valid) = crate::typed_array::canonical_index_is_valid(object, ascii)
            else {
                return Ok(None);
            };
            if same_receiver {
                let crate::typed_array::IndexedWrite::Handled(written) =
                    crate::typed_array::set_indexed_element(object, ascii, value.clone(), env)?
                else {
                    unreachable!("canonical numeric key must be handled");
                };
                return Ok(Some(written));
            }
            if !index_valid {
                return Ok(Some(true));
            }
            Ok(None)
        }
        PropertyKey::Symbol(_) => Ok(None),
    }
}

fn updated_data_property(
    existing: Option<Property>,
    value: Value,
    is_extensible: bool,
) -> Option<Property> {
    match existing {
        Some(existing) if existing.is_accessor() || !existing.writable => None,
        Some(existing) => Some(Property::data(
            value,
            existing.enumerable,
            existing.writable,
            existing.configurable,
        )),
        None if !is_extensible => None,
        None => Some(Property::enumerable(value)),
    }
}

fn set_plain_object_data_property(object: &ObjectRef, key: &PropertyKey, value: Value) -> bool {
    let existing = match key {
        PropertyKey::Index(idx) => object.own_index_property(*idx),
        PropertyKey::String(name) => object.own_property_js(name),
        PropertyKey::Symbol(symbol) => object.own_symbol_property(symbol),
    };
    let Some(descriptor) = updated_data_property(existing, value, object.is_extensible()) else {
        return false;
    };
    match key {
        PropertyKey::Index(idx) => object.define_index_property(*idx, descriptor),
        PropertyKey::String(name) => object.define_js_property(name, descriptor),
        PropertyKey::Symbol(symbol) => object.define_symbol_property(symbol.clone(), descriptor),
    }
    true
}

fn set_receiver_data_property(
    receiver: Value,
    property_key: &PropertyKey,
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<bool, RuntimeError> {
    match receiver.into_owned() {
        crate::ValueOwned::Object(object) => {
            if crate::symbol::is_symbol_primitive(&object) {
                return Ok(false);
            }
            if object.is_module_namespace_exotic() {
                if !matches!(property_key, PropertyKey::Symbol(_)) {
                    let _ = own_property_descriptor_key(Value::object(object), property_key, env)?;
                }
                return Ok(false);
            }
            if crate::typed_array::is_typed_array_object(&object) {
                match property_key {
                    PropertyKey::Index(idx) => {
                        return crate::typed_array::define_integer_indexed_element_value(
                            &object,
                            *idx as usize,
                            value,
                            env,
                        );
                    }
                    PropertyKey::String(name) => {
                        if let Some(ascii) = name.as_ascii() {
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
                    }
                    PropertyKey::Symbol(_) => {}
                }
            }
            if !matches!(property_key, PropertyKey::Symbol(_)) {
                let existing = match property_key {
                    PropertyKey::Index(idx) => object.own_index_property(*idx),
                    PropertyKey::String(name) => object.own_property_js(name),
                    PropertyKey::Symbol(_) => unreachable!(),
                };
                if object.is_array_prototype_exotic() {
                    let key_name = match property_key {
                        PropertyKey::Index(idx) => PropertyKey::index_to_js_string(*idx),
                        PropertyKey::String(name) => name.clone(),
                        PropertyKey::Symbol(_) => unreachable!(),
                    };
                    let descriptor = match existing {
                        Some(existing) if existing.is_accessor() || !existing.writable => {
                            return Ok(false);
                        }
                        Some(_) => PropertyDescriptor::data_value(value),
                        None => PropertyDescriptor::data(value, true, true, true),
                    };
                    return crate::object::define_array_prototype_property(
                        &object, &key_name, descriptor, env,
                    );
                }
                if existing
                    .as_ref()
                    .is_some_and(crate::object::is_mapped_argument_property)
                {
                    return define_property_descriptor_on_value_key(
                        Value::object(object),
                        property_key.clone(),
                        PropertyDescriptor::data_value(value),
                        env,
                    );
                }
            }
            if !set_plain_object_data_property(&object, property_key, value) {
                return Ok(false);
            }
            if let PropertyKey::String(name) = property_key {
                env.sync_realm_global_object_js_property(&object, name);
            }
            Ok(true)
        }
        crate::ValueOwned::Map(map) => Ok(set_plain_object_data_property(
            map.object_ref(),
            property_key,
            value,
        )),
        crate::ValueOwned::Set(set) => Ok(set_plain_object_data_property(
            set.object_ref(),
            property_key,
            value,
        )),
        crate::ValueOwned::Array(elements) => {
            if let PropertyKey::Symbol(symbol) = property_key {
                let Some(descriptor) = updated_data_property(
                    elements.own_symbol_property(symbol),
                    value,
                    elements.is_extensible(),
                ) else {
                    return Ok(false);
                };
                elements.define_symbol_property(symbol.clone(), descriptor);
                return Ok(true);
            }
            // OrdinarySetWithOwnDescriptor inspects the Receiver's own
            // descriptor and routes through Array [[DefineOwnProperty]] so
            // index/length invariants remain intact.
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
        crate::ValueOwned::Function(function) => match property_key {
            PropertyKey::Symbol(symbol) => {
                let Some(descriptor) = updated_data_property(
                    function.own_symbol_property(symbol),
                    value,
                    function.is_extensible(),
                ) else {
                    return Ok(false);
                };
                function.define_symbol_property(symbol.clone(), descriptor);
                Ok(true)
            }
            PropertyKey::Index(idx) => {
                let key = PropertyKey::index_to_js_string(*idx);
                let Some(descriptor) = updated_data_property(
                    crate::function_own_js_property_descriptor(&function, &key),
                    value,
                    function.is_extensible(),
                ) else {
                    return Ok(false);
                };
                function.define_js_property(&key, descriptor);
                Ok(true)
            }
            PropertyKey::String(name) => {
                let Some(descriptor) = updated_data_property(
                    crate::function_own_js_property_descriptor(&function, name),
                    value,
                    function.is_extensible(),
                ) else {
                    return Ok(false);
                };
                function.define_js_property(name, descriptor);
                Ok(true)
            }
        },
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

/// `OrdinarySetWithOwnDescriptor`'s receiver update for an exotic `Proxy`.
fn set_proxy_receiver_data_property(
    proxy: crate::proxy::ProxyRef,
    key: PropertyKey,
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<bool, RuntimeError> {
    let receiver = Value::proxy(proxy);
    let existing = observable_own_property_descriptor(receiver.clone(), &key, env)?;
    let descriptor = match existing {
        Some(existing) if existing.is_accessor() || !existing.writable => return Ok(false),
        Some(_) => PropertyDescriptor::data_value(value),
        None => PropertyDescriptor::data(value, true, true, true),
    };
    define_property_descriptor_on_value_key(receiver, key, descriptor, env)
}
