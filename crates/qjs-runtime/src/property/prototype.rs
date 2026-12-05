use crate::{ArrayRef, Function, ObjectRef, Property, Value, symbol};
use crate::{NativeFunction, RuntimeError};

/// ECMA-262 `GetFunctionRealm ( obj )`.
pub(crate) fn get_function_realm(
    value: &Value,
    env: &crate::context::Context<'_>,
) -> Result<crate::context::Realm, RuntimeError> {
    match value.view() {
        crate::ValueView::Function(function) => {
            if let Some(bound) = &function.bound {
                return get_function_realm(&bound.target, env);
            }
            Ok(function
                .creation
                .as_ref()
                .map(|creation| creation.realm.clone())
                .unwrap_or_else(|| env.realm().clone()))
        }
        crate::ValueView::Proxy(proxy) => {
            let target = proxy.target_result()?;
            get_function_realm(&target, env)
        }
        _ => Ok(env.realm().clone()),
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
    match value.into_owned() {
        crate::ValueOwned::Object(object) => object.prototype_slot(),
        crate::ValueOwned::Map(map) => map.object().prototype_slot(),
        crate::ValueOwned::Set(set) => set.object().prototype_slot(),
        crate::ValueOwned::Array(elements) => elements.effective_prototype_slot(env),
        crate::ValueOwned::Function(function) => match function.internal_prototype_slot() {
            Some(slot) => slot,
            None => function_intrinsic_prototype_slot(env),
        },
        crate::ValueOwned::Proxy(proxy) => value_prototype_slot(proxy.target(), env),
        crate::ValueOwned::String(_)
        | crate::ValueOwned::Number(_)
        | crate::ValueOwned::BigInt(_)
        | crate::ValueOwned::Boolean(_) => None,
        crate::ValueOwned::Null | crate::ValueOwned::Undefined => None,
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

pub(crate) fn inherited_primitive_prototype_symbol_descriptor(
    env: &crate::context::Context<'_>,
    constructor_name: &str,
    symbol: &ObjectRef,
) -> Option<Property> {
    constructor_named_prototype(env, constructor_name)
        .and_then(|prototype| prototype.symbol_property(symbol))
        .or_else(|| object_prototype(env).and_then(|prototype| prototype.symbol_property(symbol)))
}
