use crate::{JsString, ObjectRef, PropertyKey, RuntimeError, Value, function_own_property_names};

#[inline(always)]
fn is_fast_enumerable_ordinary(object: &ObjectRef) -> bool {
    !object.is_module_namespace_exotic()
        && !crate::typed_array::is_typed_array_object(object)
        && !crate::symbol::is_symbol_primitive(object)
        && !object.has_string_indices()
}

/// Fast path for `EnumerateObjectProperties` on ordinary objects whose
/// prototype chain contains only ordinary objects (no Proxy, TypedArray,
/// module namespace, Array, Function, or String wrapper).
///
/// - When every prototype above `object` has zero enumerable string keys
///   (e.g. `Object.prototype -> null` or `null`), returns `object`'s own
///   enumerable string keys directly without allocating `NameSet<JsString>`.
/// - When a prototype in the ordinary chain has enumerable string keys and all
///   layers share one `AtomDomain`, deduplicates by integer `KeyId`.
pub(in crate::bytecode) fn enumerable_keys_ordinary_fast(value: &Value) -> Option<Vec<Value>> {
    let object = value.as_object()?;
    if !is_fast_enumerable_ordinary(object) {
        return None;
    }
    let mut has_proto_enumerable = false;
    let mut current = object.prototype_slot();
    let mut depth = 0usize;
    while let Some(proto) = current {
        depth += 1;
        if depth > 64 {
            return None;
        }
        let crate::Prototype::Object(node) = proto else {
            return None;
        };
        if !is_fast_enumerable_ordinary(&node) {
            return None;
        }
        if node.has_any_enumerable_string_key() {
            has_proto_enumerable = true;
        }
        current = node.prototype_slot();
    }
    if !has_proto_enumerable {
        return Some(object.own_enumerable_string_values());
    }
    enumerable_keys_ordinary_chain_key_id(object)
}

#[cold]
#[inline(never)]
fn enumerable_keys_ordinary_chain_key_id(object: &ObjectRef) -> Option<Vec<Value>> {
    let domain = object.domain();
    let mut check = object.prototype_slot();
    while let Some(crate::Prototype::Object(node)) = check {
        if !node.with_named(|store| store.domain().ptr_eq(&domain)) {
            return None;
        }
        check = node.prototype_slot();
    }
    let mut keys: Vec<Value> = Vec::new();
    let mut seen: crate::value::name_hash::NameSet<crate::property::atom::KeyId> = <_>::default();
    let mut current = Some(object.clone());
    while let Some(node) = current {
        let next = match node.prototype_slot() {
            Some(crate::Prototype::Object(parent)) => Some(parent),
            None => None,
            Some(_) => return None,
        };
        if next.is_none() {
            if node.has_any_enumerable_string_key() {
                node.with_named(|store| {
                    store.for_each_own_string_key_ordered(|key_id, text, enumerable| {
                        if enumerable && !seen.contains(&key_id) {
                            keys.push(Value::string(text.clone()));
                        }
                    });
                });
            }
            break;
        }
        node.with_named(|store| {
            store.for_each_own_string_key_ordered(|key_id, text, enumerable| {
                if seen.insert(key_id) && enumerable {
                    keys.push(Value::string(text.clone()));
                }
            });
        });
        current = next;
    }
    Some(keys)
}

// JsString Eq/Hash depend solely on immutable code units, never on memoized caches.
#[allow(clippy::mutable_key_type)]
pub(in crate::bytecode) fn enumerable_keys(
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Vec<Value>, RuntimeError> {
    if let Some(fast) = enumerable_keys_ordinary_fast(&value) {
        return Ok(fast);
    }
    // EnumerateObjectProperties walks the prototype chain, collecting each
    // layer's enumerable own string keys (shadowing already-seen names). An
    // exotic Proxy in the chain is consulted through its ownKeys /
    // getOwnPropertyDescriptor / getPrototypeOf traps.
    let mut keys: Vec<JsString> = Vec::new();
    // Shadowing is decided per key, so the already-seen set is consulted once
    // per property of every layer. A linear scan made enumerating an object
    // quadratic in its property count.
    let mut seen: crate::value::name_hash::NameSet<JsString> = <_>::default();
    // ForIn/OfHeadEvaluation applies ToObject to anything but null and
    // undefined: `for (i in "ab")` visits the wrapper's index keys.
    let mut current = match value.into_owned() {
        value @ (crate::ValueOwned::String(_)
        | crate::ValueOwned::Number(_)
        | crate::ValueOwned::Boolean(_)
        | crate::ValueOwned::BigInt(_)) => {
            crate::object::boxed_primitive(value.into_value(), env).unwrap_or(Value::null())
        }
        crate::ValueOwned::Object(object) if crate::symbol::is_symbol_primitive(&object) => {
            crate::object::boxed_primitive(Value::object(object), env).unwrap_or(Value::null())
        }
        value => value.into_value(),
    };
    loop {
        let prototype = match (current).view() {
            crate::ValueView::Proxy(proxy) => {
                proxy_enumerable_layer(proxy.clone(), &mut keys, &mut seen, env)?
            }
            // An ordinary object's layer comes straight from its storage: its
            // own keys cannot change while they are read, and the enumerable
            // flag is all the walk needs from each descriptor. A prototype
            // with a library's methods on it (`Object.prototype.toJSONString`)
            // is walked for every object a `for-in` visits.
            crate::ValueView::Object(object)
                if !object.is_module_namespace_exotic()
                    && !crate::typed_array::is_typed_array_object(object) =>
            {
                for (key, enumerable) in object.own_string_keys_with_enumerability() {
                    if !seen.contains(&key) {
                        if enumerable {
                            keys.push(key.clone());
                        }
                        seen.insert(key);
                    }
                }
                crate::value_prototype_slot(current.clone(), env)
                    .map(|slot| slot.to_value())
                    .unwrap_or(Value::null())
            }
            crate::ValueView::Object(_)
            | crate::ValueView::Array(_)
            | crate::ValueView::Function(_)
            | crate::ValueView::Map(_)
            | crate::ValueView::Set(_) => {
                for key in own_string_keys(&current) {
                    if !seen.contains(&key) {
                        let property_key = PropertyKey::String(key.clone());
                        if let Some(property) = crate::object::own_property_descriptor_key(
                            current.clone(),
                            &property_key,
                            env,
                        )? {
                            if property.enumerable {
                                keys.push(key.clone());
                            }
                            seen.insert(key);
                        }
                    }
                }
                crate::value_prototype_slot(current.clone(), env)
                    .map(|slot| slot.to_value())
                    .unwrap_or(Value::null())
            }
            crate::ValueView::Null | crate::ValueView::Undefined => break,
            _ => {
                return Err(RuntimeError::msg("for-in target is not enumerable"));
            }
        };
        match prototype.into_owned() {
            crate::ValueOwned::Null | crate::ValueOwned::Undefined => break,
            next => {
                let next = next.into_value();
                current = next
            }
        }
    }
    Ok(keys.into_iter().map(Value::string).collect())
}

/// The ordinary own string key list for a prototype-chain layer. The caller
/// observes each key through `[[GetOwnProperty]]`, which matters for module
/// namespace TDZ bindings.
fn own_string_keys(value: &Value) -> Vec<JsString> {
    match value.view() {
        crate::ValueView::Object(object) => {
            if crate::typed_array::is_typed_array_object(object) {
                crate::typed_array::typed_array_own_property_names(object)
            } else {
                object.own_property_names()
            }
        }
        crate::ValueView::Array(elements) => {
            let mut keys: Vec<_> = (0..elements.len())
                .filter(|index| elements.has_index(*index))
                .map(|index| JsString::from(index.to_string()))
                .collect();
            keys.extend(elements.property_keys());
            keys
        }
        crate::ValueView::Function(function) => function_own_property_names(function),
        crate::ValueView::Map(map) => map.object().own_property_names(),
        crate::ValueView::Set(set) => set.object().own_property_names(),
        _ => Vec::new(),
    }
}

/// Collects a Proxy layer's enumerable own string keys via its ownKeys and
/// getOwnPropertyDescriptor traps, returning the proxy's [[GetPrototypeOf]] so
/// the caller can continue up the chain.
#[allow(clippy::mutable_key_type)]
fn proxy_enumerable_layer(
    proxy: crate::proxy::ProxyRef,
    keys: &mut Vec<JsString>,
    seen: &mut crate::value::name_hash::NameSet<JsString>,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    for key in crate::proxy::proxy_own_keys(proxy.clone(), env)? {
        let Some(name) = key.to_js_string() else {
            continue; // for-in ignores symbol keys.
        };
        let property_key = PropertyKey::String(name.clone());
        let descriptor = crate::proxy::proxy_get_own_property_descriptor(
            proxy.clone(),
            &property_key,
            env,
            |target, env| crate::object::own_property_descriptor_key(target, &property_key, env),
        )?;
        if let Some(property) = descriptor {
            if !seen.contains(&name) {
                if property.enumerable {
                    keys.push(name.clone());
                }
                seen.insert(name);
            }
        }
    }
    crate::proxy::proxy_get_prototype_of(proxy, env)
}
