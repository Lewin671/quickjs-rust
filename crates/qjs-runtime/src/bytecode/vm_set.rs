//! The full `[[Set]]`: `set_property` and `set_property_key` for every
//! receiver kind, including primitives, functions, arrays, Proxies and
//! setters found on the prototype chain.

use crate::{
    JsString, ObjectRef, Property, PropertyKey, RuntimeError, Value, array_prototype,
    call_function, function_own_js_property_descriptor, function_prototype_chain_js_descriptor,
    object::define_array_length_value, value::OwnDataPropertyWrite,
};

use super::vm_props::{
    ProxyInChain, ordinary_chain_property, ordinary_chain_symbol_property,
    prototype_chain_has_typed_array, prototype_chain_needs_recursive_set,
};

pub(crate) fn set_property(
    object: Value,
    key: String,
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<bool, RuntimeError> {
    set_js_property(object, JsString::from_utf8_string(key), value, env)
}

pub(crate) fn set_js_property(
    object: Value,
    key: JsString,
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<bool, RuntimeError> {
    match object.into_owned() {
        crate::ValueOwned::Object(object) => {
            if object.is_array_prototype_exotic() && key.eq_str("length") {
                return crate::object::set_array_prototype_length(&object, value, env);
            }
            if crate::symbol::is_symbol_primitive(&object) {
                return set_primitive_property("Symbol", Value::object(object), key, value, env);
            }
            // Integer-indexed writes on a typed array route through the
            // per-kind numeric conversion and the backing buffer
            // (IntegerIndexedElementSet) before the ordinary property path.
            if crate::typed_array::is_typed_array_object(&object)
                && let Some(ascii) = key.as_ascii()
                && let crate::typed_array::IndexedWrite::Handled(written) =
                    crate::typed_array::set_indexed_element(&object, ascii, value.clone(), env)?
            {
                return Ok(written);
            }
            match object.write_existing_own_data_property_js(&key, &value) {
                OwnDataPropertyWrite::Written => return Ok(true),
                OwnDataPropertyWrite::ReadOnly => return Ok(false),
                OwnDataPropertyWrite::NeedsSlowPath => {}
            }
            let receiver = Value::object(object.clone());
            ordinary_set_object(&object, receiver, key, value, env)
        }
        crate::ValueOwned::Function(function) => {
            let receiver = Value::function(function.clone());
            // A flat descriptor walk cannot preserve the [[Set]] semantics of
            // first-class array prototypes, Proxies, or namespace objects.
            // Keep ordinary function chains on the compact path, but recurse
            // when an observable prototype node is reachable.
            let prototype = match function.internal_prototype_slot() {
                Some(prototype) => prototype,
                None => crate::function_intrinsic_prototype_slot(env),
            };
            if key
                .as_ascii()
                .and_then(crate::typed_array::canonical_numeric_index)
                .is_some()
                && prototype_chain_has_typed_array(prototype.clone())
            {
                return crate::reflect::ordinary_set(
                    receiver.clone(),
                    &PropertyKey::String(key),
                    value,
                    receiver,
                    env,
                );
            }
            if prototype_chain_needs_recursive_set(prototype) {
                return crate::reflect::ordinary_set(
                    receiver.clone(),
                    &PropertyKey::String(key),
                    value,
                    receiver,
                    env,
                );
            }
            let inherited = function_property_for_set(&function, env, &key);
            let is_new = inherited.is_none();
            match apply_set_step(inherited, receiver, value.clone(), env)? {
                SetStep::Done(ok) => Ok(ok),
                SetStep::WriteData => {
                    if is_new {
                        if function.is_extensible() {
                            function.define_js_property(&key, Property::enumerable(value));
                        }
                    } else {
                        function.set_js_property(&key, value);
                    }
                    Ok(true)
                }
            }
        }
        crate::ValueOwned::Array(elements) => {
            if key.eq_str("length") {
                // Assignment uses OrdinarySetWithOwnDescriptor semantics: an
                // own non-writable length rejects before coercing the value,
                // even when the requested numeric length would be unchanged.
                if !elements.is_length_writable() {
                    return Ok(false);
                }
                define_array_length_value(&elements, value, env)
            } else {
                let receiver = Value::array(elements.clone());
                let property = match crate::array_own_js_property_descriptor(&elements, &key) {
                    Some(property) => Some(property),
                    None => {
                        let prototype_slot = elements
                            .prototype_slot_override()
                            .unwrap_or_else(|| array_prototype(env).map(crate::Prototype::Object));
                        // A typed array reachable as a prototype owns canonical
                        // numeric indices via its exotic [[Set]]; routing through
                        // recursive OrdinarySet stops an invalid index before the
                        // array's own [[DefineOwnProperty]] creates an element.
                        if key
                            .as_ascii()
                            .and_then(crate::typed_array::canonical_numeric_index)
                            .is_some()
                            && prototype_chain_has_typed_array(prototype_slot.clone())
                        {
                            return crate::reflect::ordinary_set(
                                Value::array(elements.clone()),
                                &PropertyKey::String(key),
                                value,
                                receiver,
                                env,
                            );
                        }
                        // No own element/property: Array, Proxy, and namespace
                        // nodes must retain their own [[Set]] behavior. An
                        // explicit function prototype also remains on the
                        // recursive path because native error constructors can
                        // have a realm-specific parent.
                        if prototype_chain_needs_recursive_set(prototype_slot.clone())
                            || matches!(&prototype_slot, Some(crate::Prototype::Function(_)))
                        {
                            return crate::reflect::ordinary_set(
                                Value::array(elements.clone()),
                                &PropertyKey::String(key),
                                value,
                                receiver,
                                env,
                            );
                        }
                        match prototype_slot {
                            Some(crate::Prototype::Object(prototype)) => {
                                match ordinary_chain_property(&prototype, &key) {
                                    Ok(property) => property,
                                    Err(ProxyInChain) => {
                                        return crate::reflect::ordinary_set(
                                            Value::array(elements.clone()),
                                            &PropertyKey::String(key),
                                            value,
                                            receiver,
                                            env,
                                        );
                                    }
                                }
                            }
                            Some(
                                crate::Prototype::Array(_)
                                | crate::Prototype::Function(_)
                                | crate::Prototype::Proxy(_),
                            ) => {
                                unreachable!("special prototype routed through OrdinarySet")
                            }
                            None => None,

                            Some(crate::Prototype::Map(_carrier)) => {
                                let prototype = _carrier.object();

                                match ordinary_chain_property(&prototype, &key) {
                                    Ok(property) => property,
                                    Err(ProxyInChain) => {
                                        return crate::reflect::ordinary_set(
                                            Value::array(elements.clone()),
                                            &PropertyKey::String(key),
                                            value,
                                            receiver,
                                            env,
                                        );
                                    }
                                }
                            }

                            Some(crate::Prototype::Set(_carrier)) => {
                                let prototype = _carrier.object();

                                match ordinary_chain_property(&prototype, &key) {
                                    Ok(property) => property,
                                    Err(ProxyInChain) => {
                                        return crate::reflect::ordinary_set(
                                            Value::array(elements.clone()),
                                            &PropertyKey::String(key),
                                            value,
                                            receiver,
                                            env,
                                        );
                                    }
                                }
                            }
                        }
                    }
                };
                match apply_set_step(property, receiver, value.clone(), env)? {
                    SetStep::Done(ok) => Ok(ok),
                    SetStep::WriteData => {
                        if let Some(index) =
                            key.as_ascii().and_then(crate::array_index_property_key)
                        {
                            Ok(elements.set(index, value))
                        } else {
                            Ok(elements.set_js_property(&key, value))
                        }
                    }
                }
            }
        }
        crate::ValueOwned::Map(map) => {
            let receiver = Value::map(map.clone());
            ordinary_set_object(&map.object(), receiver, key, value, env)
        }
        crate::ValueOwned::Set(set) => {
            let receiver = Value::set(set.clone());
            ordinary_set_object(&set.object(), receiver, key, value, env)
        }
        crate::ValueOwned::Proxy(proxy) => crate::reflect::ordinary_set(
            Value::proxy(proxy.clone()),
            &PropertyKey::String(key),
            value,
            Value::proxy(proxy),
            env,
        ),
        // PutValue with a primitive base (number/string/boolean/bigint):
        // ToObject coerces the primitive to its wrapper, then `[[Set]]` runs
        // with the original primitive as the receiver. A setter or a Proxy in
        // the wrapper's prototype chain therefore still fires.
        object @ crate::ValueOwned::Number(_) => {
            set_primitive_property("Number", object.into_value(), key, value, env)
        }
        object @ crate::ValueOwned::Boolean(_) => {
            set_primitive_property("Boolean", object.into_value(), key, value, env)
        }
        object @ crate::ValueOwned::BigInt(_) => {
            set_primitive_property("BigInt", object.into_value(), key, value, env)
        }
        object @ crate::ValueOwned::String(_) => {
            set_primitive_property("String", object.into_value(), key, value, env)
        }
        crate::ValueOwned::Null | crate::ValueOwned::Undefined => Err(RuntimeError {
            thrown: None,
            message: "member assignment target is not an object".to_owned(),
        }),
    }
}

/// OrdinarySet for a primitive base. Resolves the governing descriptor through
/// the primitive wrapper's prototype chain (proxy-aware), running any setter or
/// Proxy `set` trap against the original primitive as the receiver. A data
/// write resolves to `false`: ToObject yields a fresh wrapper and the receiver
/// is the primitive, so creating an own property is unobservable (a silent
/// no-op in sloppy mode; the caller raises the strict TypeError).
fn set_primitive_property(
    constructor_name: &str,
    receiver: Value,
    key: JsString,
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<bool, RuntimeError> {
    let Some(prototype) = primitive_constructor_prototype(env, constructor_name) else {
        return Ok(false);
    };
    match ordinary_chain_property(&prototype, &key) {
        Err(ProxyInChain) => crate::reflect::ordinary_set(
            Value::object(prototype),
            &PropertyKey::String(key),
            value,
            receiver,
            env,
        ),
        Ok(descriptor) => match apply_set_step(descriptor, receiver, value, env)? {
            SetStep::Done(ok) => Ok(ok),
            SetStep::WriteData => Ok(false),
        },
    }
}

fn primitive_constructor_prototype(
    env: &crate::context::Context<'_>,
    constructor_name: &str,
) -> Option<ObjectRef> {
    // A primitive's wrapper prototype belongs to the active execution realm,
    // not to a same-named lexical binding in the current frame.
    crate::constructor_named_prototype(env, constructor_name)
}

pub(crate) fn set_property_key(
    object: Value,
    key: PropertyKey,
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<bool, RuntimeError> {
    match key {
        PropertyKey::Index(idx) => {
            let index = idx as usize;
            match object.view() {
                crate::ValueView::Array(elements)
                    if elements.dense_index_store_eligible(index)
                        && (elements.has_index(index)
                            || !elements.prototype_chain_intercepts_index_write(env)) =>
                {
                    return Ok(elements.set(index, value));
                }
                crate::ValueView::Object(obj) if crate::typed_array::is_typed_array_object(obj) => {
                    return crate::typed_array::set_integer_indexed_element(obj, index, value, env);
                }
                crate::ValueView::Object(obj) if crate::symbol::is_symbol_primitive(obj) => {
                    return set_primitive_property(
                        "Symbol",
                        object,
                        PropertyKey::index_to_js_string(idx),
                        value,
                        env,
                    );
                }
                crate::ValueView::Number(_) => {
                    return set_primitive_property(
                        "Number",
                        object,
                        PropertyKey::index_to_js_string(idx),
                        value,
                        env,
                    );
                }
                crate::ValueView::Boolean(_) => {
                    return set_primitive_property(
                        "Boolean",
                        object,
                        PropertyKey::index_to_js_string(idx),
                        value,
                        env,
                    );
                }
                crate::ValueView::BigInt(_) => {
                    return set_primitive_property(
                        "BigInt",
                        object,
                        PropertyKey::index_to_js_string(idx),
                        value,
                        env,
                    );
                }
                crate::ValueView::String(text) => {
                    if index < text.len_units() {
                        return Ok(false);
                    }
                    return set_primitive_property(
                        "String",
                        object,
                        PropertyKey::index_to_js_string(idx),
                        value,
                        env,
                    );
                }
                crate::ValueView::Null | crate::ValueView::Undefined => {
                    return Err(RuntimeError {
                        thrown: None,
                        message: "member assignment target is not an object".to_owned(),
                    });
                }
                _ => {}
            }
            let key = PropertyKey::Index(idx);
            crate::reflect::ordinary_set(object.clone(), &key, value, object, env)
        }
        PropertyKey::String(key) => set_js_property(object, key, value, env),
        PropertyKey::Symbol(symbol) => set_symbol_property(object, symbol, value, env),
    }
}

fn set_symbol_property(
    object: Value,
    symbol: ObjectRef,
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<bool, RuntimeError> {
    match object.into_owned() {
        crate::ValueOwned::Object(object) if crate::symbol::is_symbol_primitive(&object) => {
            set_primitive_symbol_property("Symbol", Value::object(object), symbol, value, env)
        }
        crate::ValueOwned::Object(object) => {
            set_object_symbol_property(object.clone(), Value::object(object), symbol, value, env)
        }
        crate::ValueOwned::Map(map) => {
            set_object_symbol_property(map.object(), Value::map(map), symbol, value, env)
        }
        crate::ValueOwned::Set(set) => {
            set_object_symbol_property(set.object(), Value::set(set), symbol, value, env)
        }
        crate::ValueOwned::Proxy(proxy) => crate::reflect::ordinary_set(
            Value::proxy(proxy.clone()),
            &PropertyKey::Symbol(symbol),
            value,
            Value::proxy(proxy),
            env,
        ),
        crate::ValueOwned::Function(function) => set_function_symbol_property(
            function.clone(),
            Value::function(function),
            symbol,
            value,
            env,
        ),
        crate::ValueOwned::Array(elements) => {
            set_array_symbol_property(elements.clone(), Value::array(elements), symbol, value, env)
        }
        object @ crate::ValueOwned::Number(_) => {
            set_primitive_symbol_property("Number", object.into_value(), symbol, value, env)
        }
        object @ crate::ValueOwned::Boolean(_) => {
            set_primitive_symbol_property("Boolean", object.into_value(), symbol, value, env)
        }
        object @ crate::ValueOwned::BigInt(_) => {
            set_primitive_symbol_property("BigInt", object.into_value(), symbol, value, env)
        }
        object @ crate::ValueOwned::String(_) => {
            set_primitive_symbol_property("String", object.into_value(), symbol, value, env)
        }
        crate::ValueOwned::Null | crate::ValueOwned::Undefined => Err(RuntimeError {
            thrown: None,
            message: "member assignment target is not an object".to_owned(),
        }),
    }
}

fn set_primitive_symbol_property(
    constructor_name: &str,
    receiver: Value,
    symbol: ObjectRef,
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<bool, RuntimeError> {
    let Some(prototype) = primitive_constructor_prototype(env, constructor_name) else {
        return Ok(false);
    };
    match ordinary_chain_symbol_property(&prototype, &symbol) {
        Err(ProxyInChain) => crate::reflect::ordinary_set(
            Value::object(prototype),
            &PropertyKey::Symbol(symbol),
            value,
            receiver,
            env,
        ),
        Ok(descriptor) => match apply_set_step(descriptor, receiver, value, env)? {
            SetStep::Done(ok) => Ok(ok),
            SetStep::WriteData => Ok(false),
        },
    }
}

fn set_function_symbol_property(
    function: crate::Function,
    receiver: Value,
    symbol: ObjectRef,
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<bool, RuntimeError> {
    crate::reflect::ordinary_set(
        Value::function(function),
        &PropertyKey::Symbol(symbol),
        value,
        receiver,
        env,
    )
}

fn set_object_symbol_property(
    object: ObjectRef,
    receiver: Value,
    symbol: ObjectRef,
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<bool, RuntimeError> {
    let inherited = match ordinary_chain_symbol_property(&object, &symbol) {
        Err(ProxyInChain) => {
            return crate::reflect::ordinary_set(
                Value::object(object.clone()),
                &PropertyKey::Symbol(symbol),
                value,
                receiver,
                env,
            );
        }
        Ok(property) => property,
    };
    match apply_set_step(inherited, receiver, value.clone(), env)? {
        SetStep::Done(ok) => return Ok(ok),
        SetStep::WriteData => {}
    }
    let descriptor = match object.own_symbol_property(&symbol) {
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

fn set_array_symbol_property(
    array: crate::ArrayRef,
    receiver: Value,
    symbol: ObjectRef,
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<bool, RuntimeError> {
    crate::reflect::ordinary_set(
        Value::array(array),
        &PropertyKey::Symbol(symbol),
        value,
        receiver,
        env,
    )
}

/// Result of inspecting the resolved (own or inherited) property in the first
/// part of OrdinarySet. `Done(ok)` means the operation finished: a setter ran
/// (`true`), or it was rejected by a non-writable data property or a
/// getter-only accessor (`false`). `WriteData` means the caller should create
/// or overwrite an own data property and report success.
enum SetStep {
    Done(bool),
    WriteData,
}

/// Implements the property-inspection prelude of OrdinarySet for a resolved
/// own-or-inherited `property`. Returns whether `[[Set]]` succeeded, or signals
/// that a data write should follow.
fn apply_set_step(
    property: Option<Property>,
    receiver: Value,
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<SetStep, RuntimeError> {
    let Some(property) = property else {
        return Ok(SetStep::WriteData);
    };
    if property.is_accessor() {
        // Accessor property: succeed only when a setter exists.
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
    // Data property (own or inherited). A non-writable data property in the
    // chain rejects the write entirely; OrdinarySet otherwise falls through to
    // creating/overwriting an own data property.
    if !property.writable {
        return Ok(SetStep::Done(false));
    }
    Ok(SetStep::WriteData)
}

/// OrdinarySet for objects backed by an [`ObjectRef`] (plain objects, Map, Set
/// exotic wrappers). Honors own and inherited non-writable data properties and
/// accessors, returning the `[[Set]]` success boolean.
fn ordinary_set_object(
    object: &ObjectRef,
    receiver: Value,
    key: JsString,
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<bool, RuntimeError> {
    // A canonical numeric index whose chain reaches a typed array is governed by
    // that array's exotic [[Set]] (an invalid index returns true without writing
    // or consulting the prototype); the flat descriptor walk below would instead
    // find an accessor further up the chain. Defer to the recursive OrdinarySet.
    if key
        .as_ascii()
        .and_then(crate::typed_array::canonical_numeric_index)
        .is_some()
        && prototype_chain_has_typed_array(object.prototype_slot())
    {
        return crate::reflect::ordinary_set(
            Value::object(object.clone()),
            &PropertyKey::String(key),
            value,
            receiver,
            env,
        );
    }

    // Resolve the governing own/inherited descriptor with a single proxy-aware
    // walk. A Proxy in the chain defers to OrdinarySet so its `set` trap runs
    // against the original receiver.
    let descriptor = match ordinary_chain_property(object, &key) {
        Err(ProxyInChain) => {
            return crate::reflect::ordinary_set(
                Value::object(object.clone()),
                &PropertyKey::String(key),
                value,
                receiver,
                env,
            );
        }
        Ok(descriptor) => descriptor,
    };
    match apply_set_step(descriptor, receiver, value.clone(), env)? {
        SetStep::Done(ok) => Ok(ok),
        SetStep::WriteData => {
            // Creating an own property (the key is only inherited or absent)
            // requires an extensible receiver. An own writable data property is
            // overwritten in place regardless of extensibility.
            if object.own_property_js(&key).is_none() && !object.is_extensible() {
                return Ok(false);
            }
            if object.is_array_prototype_exotic() {
                return crate::object::define_array_prototype_property(
                    object,
                    &key,
                    if object.has_own_property_js(&key) {
                        crate::object::PropertyDescriptor::data_value(value)
                    } else {
                        crate::object::PropertyDescriptor::data(value, true, true, true)
                    },
                    env,
                );
            }
            object.set_js_string(&key, value);
            // A native [[Set]] on the global object (`Reflect.set`,
            // `Object.assign`) must be seen by the realm binding that the
            // name resolves through.
            env.sync_realm_global_object_js_property(object, &key);
            Ok(true)
        }
    }
}

pub(super) fn property_set_uses_setter(
    object: &Value,
    key: &PropertyKey,
    env: &crate::context::Context<'_>,
) -> bool {
    property_for_set(object, key, env).is_some_and(|property| property.setter().is_some())
}

fn property_for_set(
    object: &Value,
    key: &PropertyKey,
    env: &crate::context::Context<'_>,
) -> Option<Property> {
    let owned_key;
    let key = match key {
        PropertyKey::String(key) => key,
        PropertyKey::Index(idx) => {
            if let crate::ValueView::Array(elements) = object.view()
                && !elements.has_property_at_index(*idx as usize)
                && !elements.prototype_chain_intercepts_index_write(env)
            {
                return None;
            }
            owned_key = PropertyKey::index_to_js_string(*idx);
            &owned_key
        }
        PropertyKey::Symbol(_) => return symbol_property_for_set(object, key, env),
    };
    match object.view() {
        crate::ValueView::Object(object) if crate::symbol::is_symbol_primitive(object) => {
            crate::inherited_primitive_prototype_js_descriptor(env, "Symbol", key)
        }
        crate::ValueView::Object(object) => object.property_js(key),
        crate::ValueView::Function(function) => function_property_for_set(function, env, key),
        crate::ValueView::Array(elements) => elements.property_js(key).or_else(|| {
            elements
                .effective_prototype_slot(env)
                .and_then(|prototype| prototype.property_js(key))
        }),
        crate::ValueView::Map(map) => map.object().property_js(key),
        crate::ValueView::Set(set) => set.object().property_js(key),
        _ => None,
    }
}

fn function_property_for_set(
    function: &crate::Function,
    env: &crate::context::Context<'_>,
    key: &JsString,
) -> Option<Property> {
    function_own_js_property_descriptor(function, key)
        .or_else(|| function_prototype_chain_js_descriptor(function, env, key))
}

fn symbol_property_for_set(
    object: &Value,
    key: &PropertyKey,
    env: &crate::context::Context<'_>,
) -> Option<Property> {
    let PropertyKey::Symbol(symbol) = key else {
        unreachable!("symbol property helper should only receive symbol keys");
    };
    match object.view() {
        crate::ValueView::Object(object) if crate::symbol::is_symbol_primitive(object) => env
            .primitive_prototype("Symbol")
            .and_then(|prototype| prototype.symbol_property(symbol)),
        crate::ValueView::Object(object) => object.symbol_property(symbol),
        crate::ValueView::Function(function) => function.symbol_property(symbol, env),
        crate::ValueView::Map(map) => map.object().symbol_property(symbol),
        crate::ValueView::Set(set) => set.object().symbol_property(symbol),
        crate::ValueView::Array(elements) => elements.symbol_property(symbol).or_else(|| {
            elements
                .effective_prototype_slot(env)
                .and_then(|prototype| prototype.symbol_property(symbol))
        }),
        _ => None,
    }
}
