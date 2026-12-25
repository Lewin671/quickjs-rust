use crate::{ArrayRef, Function, ObjectRef, Property, Value, symbol};
use crate::{NativeFunction, RuntimeError};

/// ECMA-262 `GetFunctionRealm ( obj )`.
pub(crate) fn get_function_realm(
    value: &Value,
    env: &crate::context::Context<'_>,
) -> Result<crate::context::Realm, RuntimeError> {
    let mut current = value.clone();
    loop {
        match current.into_owned() {
            crate::ValueOwned::Function(function) => {
                if let Some(bound) = &function.bound {
                    current = bound.target.clone();
                    continue;
                }
                return Ok(function
                    .creation
                    .as_ref()
                    .map(|creation| creation.realm.clone())
                    .unwrap_or_else(|| env.realm().clone()));
            }
            crate::ValueOwned::Proxy(proxy) => {
                current = proxy.target_result()?;
            }
            _ => return Ok(env.realm().clone()),
        }
    }
}

/// ECMA-262 `GetPrototypeFromConstructor ( constructor, intrinsicDefaultProto )`.
///
/// 1. `let proto = Get(new_target, "prototype")?;`
/// 2. If `proto` is an Object, return `Some(proto)` immediately without
///    inspecting `GetFunctionRealm(new_target)`.
/// 3. Otherwise, `let realm = GetFunctionRealm(new_target, env)?;` and return
///    `realm`'s intrinsic default prototype for `target_native`.
pub(crate) fn get_prototype_from_constructor(
    new_target: &Value,
    target_native: Option<NativeFunction>,
    fallback_function: Option<&Function>,
    env: &mut crate::context::Context<'_>,
) -> Result<Option<crate::Prototype>, RuntimeError> {
    let cached = match new_target.view() {
        crate::ValueView::Function(function) => function.constructor_prototype_data(),
        _ => None,
    };
    let proto = match cached {
        Some(value) => value,
        None => crate::property_value(new_target.clone(), "prototype", env)?,
    };
    if let Some(slot) = prototype_value_to_slot(proto, env) {
        return Ok(Some(slot));
    }
    let realm = get_function_realm(new_target, env)?;
    Ok(realm
        .intrinsic_default_prototype(target_native)
        .or_else(|| fallback_function.and_then(function_own_prototype_slot)))
}

pub(crate) fn native_construct_prototype_slot(
    function: &Function,
    env: &mut crate::context::Context<'_>,
) -> Result<Option<crate::Prototype>, RuntimeError> {
    let Some(new_target) = env.construct_target() else {
        return Ok(function
            .creation_realm()
            .intrinsic_default_prototype(function.native)
            .or_else(|| function_own_prototype_slot(function)));
    };
    get_prototype_from_constructor(&new_target, function.native, Some(function), env)
}

fn function_own_prototype_slot(function: &Function) -> Option<crate::Prototype> {
    match (function.own_property("prototype")?.value).into_owned() {
        crate::ValueOwned::Object(prototype) if !symbol::is_symbol_primitive(&prototype) => {
            Some(crate::Prototype::Object(prototype))
        }
        crate::ValueOwned::Function(prototype) => Some(crate::Prototype::Function(prototype)),
        _ => None,
    }
}

/// Whether `value` is an ECMAScript Object (excluding boxed-symbol primitives).
pub(crate) fn is_object_value(value: &Value) -> bool {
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

/// Converts a JavaScript prototype value (object or `null`) into a `Prototype`
/// slot, returning a `TypeError`-shaped message on any other value.
pub(crate) fn prototype_slot_from_value(
    prototype: Value,
    operation: &str,
    env: &crate::context::Context<'_>,
) -> Result<Option<crate::Prototype>, RuntimeError> {
    if matches!(prototype.view(), crate::ValueView::Null) {
        return Ok(None);
    }
    prototype_value_to_slot(prototype, env)
        .map(Some)
        .ok_or_else(|| RuntimeError {
            thrown: None,
            message: format!("{operation} prototype must be an object or null"),
        })
}

/// Canonical ES2025 `O.[[GetPrototypeOf]]()` for an object value, dispatching
/// a `Proxy`'s `getPrototypeOf` trap when `value` is a `Proxy`.
pub(crate) fn get_prototype_of_object(
    value: &Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    if let crate::ValueView::Proxy(proxy) = value.view() {
        return crate::proxy::proxy_get_prototype_of(proxy.clone(), env);
    }
    Ok(value_prototype_slot(value.clone(), env)
        .map(|prototype| prototype.to_value())
        .unwrap_or(Value::null()))
}

/// `Object.getPrototypeOf` semantics: coerces primitives (other than `null`/
/// `undefined`) to their wrapper prototype and dispatches `[[GetPrototypeOf]]`
/// on objects.
pub(crate) fn get_prototype_of_coerced(
    value: &Value,
    operation: &str,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    if is_object_value(value) {
        return get_prototype_of_object(value, env);
    }
    let primitive_name = match value.view() {
        crate::ValueView::Object(object) if symbol::is_symbol_primitive(object) => "Symbol",
        crate::ValueView::Boolean(_) => "Boolean",
        crate::ValueView::BigInt(_) => "BigInt",
        crate::ValueView::Number(_) => "Number",
        crate::ValueView::String(_) => "String",
        _ => {
            return Err(RuntimeError {
                thrown: None,
                message: format!("{operation} target must be an object"),
            });
        }
    };
    Ok(env
        .primitive_prototype(primitive_name)
        .map(Value::object)
        .unwrap_or(Value::null()))
}

/// Ordinary `[[SetPrototypeOf]]` over a value (forwarding through a `Proxy` to
/// its target), returning whether the assignment succeeded without running traps.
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

/// Canonical ES2025 `O.[[SetPrototypeOf]](prototype)` after validating that
/// `prototype` is an object or `null`, dispatching `Proxy`'s `setPrototypeOf`
/// trap when `target` is a `Proxy`.
pub(crate) fn set_prototype_of(
    target: &Value,
    prototype: Value,
    operation: &str,
    env: &mut crate::context::Context<'_>,
) -> Result<bool, RuntimeError> {
    if !matches!(prototype.view(), crate::ValueView::Null) && !is_object_value(&prototype) {
        return Err(RuntimeError {
            thrown: None,
            message: format!("{operation} prototype must be an object or null"),
        });
    }
    if let crate::ValueView::Proxy(proxy) = target.view() {
        return crate::proxy::proxy_set_prototype_of(proxy.clone(), prototype, env);
    }
    ordinary_set_prototype_of(target, prototype, env)
}

pub(crate) fn prototype_value_to_slot(
    value: Value,
    env: &crate::context::Context<'_>,
) -> Option<crate::Prototype> {
    match value.into_owned() {
        crate::ValueOwned::Object(prototype) if !symbol::is_symbol_primitive(&prototype) => {
            Some(crate::Prototype::Object(prototype))
        }
        crate::ValueOwned::Function(prototype) => Some(crate::Prototype::Function(prototype)),
        crate::ValueOwned::Array(array) => Some(array_as_prototype_slot(&array, env)),
        crate::ValueOwned::Proxy(prototype) => Some(crate::Prototype::Proxy(prototype)),
        crate::ValueOwned::Map(map) => Some(crate::Prototype::Map(map)),
        crate::ValueOwned::Set(set) => Some(crate::Prototype::Set(set)),
        _ => None,
    }
}

pub(crate) fn object_prototype(env: &crate::context::Context<'_>) -> Option<ObjectRef> {
    env.realm().object_prototype()
}

pub(crate) fn array_prototype(env: &crate::context::Context<'_>) -> Option<ObjectRef> {
    env.realm().array_prototype()
}

pub(crate) fn string_prototype(env: &crate::context::Context<'_>) -> Option<ObjectRef> {
    env.primitive_prototype("String")
}

/// The intrinsic `%Function%` constructor as a prototype slot. The
/// `%GeneratorFunction%`, `%AsyncFunction%`, and `%AsyncGeneratorFunction%`
/// constructors are subclasses of `Function`, so their `[[Prototype]]` is the
/// `Function` constructor itself (not `%Function.prototype%`).
pub(crate) fn function_constructor_as_prototype_slot(
    env: &crate::context::Context<'_>,
) -> Option<crate::Prototype> {
    env.realm()
        .function_constructor()
        .map(crate::Prototype::Function)
}
pub(crate) fn function_intrinsic_prototype_slot(
    env: &crate::context::Context<'_>,
) -> Option<crate::Prototype> {
    env.realm().function_prototype()
}

pub(crate) fn function_prototype(function: &Function) -> Option<ObjectRef> {
    function
        .own_property("prototype")
        .and_then(|property| property.value.into_object())
}

/// Preserve an array's live identity when it is installed in a [[Prototype]]
/// slot. The array retains its own explicit prototype; no contextual wrapper
/// or descriptor snapshot is created.
pub(crate) fn array_as_prototype_slot(
    array: &ArrayRef,
    _env: &crate::context::Context<'_>,
) -> crate::Prototype {
    crate::Prototype::array(array.clone())
}

/// The immediate [[Prototype]] slot of `value`, preserving a function
/// prototype. Falls back to the relevant intrinsic when a function or array has
/// no explicit override.
pub(crate) fn value_prototype_slot(
    value: Value,
    env: &crate::context::Context<'_>,
) -> Option<crate::Prototype> {
    let mut current = value;
    loop {
        match current.into_owned() {
            crate::ValueOwned::Object(object) => return object.prototype_slot(),
            crate::ValueOwned::Map(map) => return map.object_ref().prototype_slot(),
            crate::ValueOwned::Set(set) => return set.object_ref().prototype_slot(),
            crate::ValueOwned::Array(elements) => return elements.effective_prototype_slot(env),
            crate::ValueOwned::Function(function) => {
                return match function.internal_prototype_slot() {
                    Some(slot) => slot,
                    None => function_intrinsic_prototype_slot(env),
                };
            }
            crate::ValueOwned::Proxy(proxy) => {
                current = proxy.target();
            }
            crate::ValueOwned::String(_)
            | crate::ValueOwned::Number(_)
            | crate::ValueOwned::BigInt(_)
            | crate::ValueOwned::Boolean(_)
            | crate::ValueOwned::Null
            | crate::ValueOwned::Undefined => return None,
        }
    }
}

fn object_prototype_descriptor(env: &crate::context::Context<'_>, key: &str) -> Option<Property> {
    object_prototype(env).and_then(|prototype| prototype.property(key))
}

pub(crate) fn inherited_object_prototype_descriptor(
    env: &crate::context::Context<'_>,
    key: &str,
) -> Option<Property> {
    if matches!(
        key,
        "hasOwnProperty"
            | "isPrototypeOf"
            | "propertyIsEnumerable"
            | "__lookupGetter__"
            | "__lookupSetter__"
    ) {
        object_prototype_descriptor(env, key)
    } else {
        None
    }
}

/// Walks a function's [[Prototype]] chain (object or function) for the
/// descriptor `key`, resolving the implicit default to %Function.prototype%.
pub(crate) fn function_prototype_chain_js_descriptor(
    function: &Function,
    env: &crate::context::Context<'_>,
    key: &crate::JsString,
) -> Option<Property> {
    match function.internal_prototype_slot() {
        Some(Some(crate::Prototype::Object(prototype))) => prototype.property_js(key),
        Some(Some(crate::Prototype::Array(array))) => array.property_js(key),
        Some(Some(crate::Prototype::Function(parent))) => parent.chain_property_js(key),
        Some(Some(crate::Prototype::Proxy(proxy))) => proxy
            .target_result()
            .ok()
            .and_then(|target| crate::property::own_or_inherited_js_descriptor(target, key)),
        Some(None) => None,
        None => function_intrinsic_prototype_slot(env).and_then(|prototype| match prototype {
            crate::Prototype::Object(prototype) => prototype.property_js(key),
            crate::Prototype::Array(array) => array.property_js(key),
            crate::Prototype::Function(prototype) => prototype.chain_property_js(key),
            crate::Prototype::Proxy(proxy) => proxy
                .target_result()
                .ok()
                .and_then(|target| crate::property::own_or_inherited_js_descriptor(target, key)),
            crate::Prototype::Map(_carrier) => _carrier.object().property_js(key),
            crate::Prototype::Set(_carrier) => _carrier.object().property_js(key),
        }),
        Some(Some(crate::Prototype::Map(_carrier))) => _carrier.object().property_js(key),
        Some(Some(crate::Prototype::Set(_carrier))) => _carrier.object().property_js(key),
    }
}

pub(crate) fn constructor_named_prototype(
    env: &crate::context::Context<'_>,
    name: &str,
) -> Option<ObjectRef> {
    env.primitive_prototype(name)
}

pub(crate) fn inherited_primitive_prototype_js_descriptor(
    env: &crate::context::Context<'_>,
    constructor_name: &str,
    key: &crate::JsString,
) -> Option<Property> {
    constructor_named_prototype(env, constructor_name)
        .and_then(|prototype| prototype.property_js(key))
        .or_else(|| {
            key.as_ascii()
                .and_then(|ascii| inherited_object_prototype_descriptor(env, ascii))
        })
}
