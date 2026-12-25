//! Canonical ES2025 `[[IsExtensible]]` and `[[PreventExtensions]]` MOP operations.
//!
//! Shared by `Object.isExtensible`/`preventExtensions`, `Reflect.isExtensible`/
//! `preventExtensions`, and `Proxy` invariant checks.

use crate::{ObjectRef, RuntimeError, Value};

/// `[[IsExtensible]]` over any value: ordinary objects report their slot, an
/// exotic `Proxy` consults its `isExtensible` trap, and primitives are never
/// extensible.
pub(crate) fn value_is_extensible(
    value: &Value,
    env: &mut crate::context::Context<'_>,
) -> Result<bool, RuntimeError> {
    Ok(match value.view() {
        crate::ValueView::Object(object) => object.is_extensible(),
        crate::ValueView::Map(map) => map.object().is_extensible(),
        crate::ValueView::Set(set) => set.object().is_extensible(),
        crate::ValueView::Array(elements) => elements.is_extensible(),
        crate::ValueView::Function(function) => function.is_extensible(),
        crate::ValueView::Proxy(proxy) => crate::proxy::proxy_is_extensible(proxy.clone(), env)?,
        crate::ValueView::String(_)
        | crate::ValueView::Number(_)
        | crate::ValueView::BigInt(_)
        | crate::ValueView::Boolean(_)
        | crate::ValueView::Null
        | crate::ValueView::Undefined => false,
    })
}

/// Ordinary `[[IsExtensible]]` that never invokes traps; used as the `Proxy`
/// `isExtensible` trap forward and for invariant checks against the target.
pub(crate) fn ordinary_value_is_extensible(value: &Value) -> bool {
    let mut current = value.clone();
    loop {
        match current.into_owned() {
            crate::ValueOwned::Object(object) => return object.is_extensible(),
            crate::ValueOwned::Map(map) => return map.object_ref().is_extensible(),
            crate::ValueOwned::Set(set) => return set.object_ref().is_extensible(),
            crate::ValueOwned::Array(elements) => return elements.is_extensible(),
            crate::ValueOwned::Function(function) => return function.is_extensible(),
            crate::ValueOwned::Proxy(proxy) => current = proxy.target(),
            crate::ValueOwned::String(_)
            | crate::ValueOwned::Number(_)
            | crate::ValueOwned::BigInt(_)
            | crate::ValueOwned::Boolean(_)
            | crate::ValueOwned::Null
            | crate::ValueOwned::Undefined => return false,
        }
    }
}

/// Canonical ES2025 `O.[[PreventExtensions]]()`, dispatching `Proxy`'s trap
/// when `value` is a `Proxy`.
pub(crate) fn prevent_extensions(
    value: &Value,
    env: &mut crate::context::Context<'_>,
) -> Result<bool, RuntimeError> {
    if let crate::ValueView::Proxy(proxy) = value.view() {
        return crate::proxy::proxy_prevent_extensions(proxy.clone(), env);
    }
    Ok(ordinary_prevent_extensions(value))
}

/// `[[PreventExtensions]]` over a non-Proxy value. Integer-indexed exotics
/// reject when their indexed property set is variable-length.
pub(crate) fn ordinary_prevent_extensions(value: &Value) -> bool {
    let mut current = value.clone();
    loop {
        match current.into_owned() {
            crate::ValueOwned::Object(object)
                if crate::typed_array::is_typed_array_object(&object) =>
            {
                return prevent_extensions_typed_array_object(&object);
            }
            crate::ValueOwned::Object(object) => {
                object.prevent_extensions();
                return true;
            }
            crate::ValueOwned::Map(map) => {
                map.object_ref().prevent_extensions();
                return true;
            }
            crate::ValueOwned::Set(set) => {
                set.object_ref().prevent_extensions();
                return true;
            }
            crate::ValueOwned::Array(elements) => {
                elements.prevent_extensions();
                return true;
            }
            crate::ValueOwned::Function(function) => {
                function.prevent_extensions();
                return true;
            }
            crate::ValueOwned::Proxy(proxy) => current = proxy.target(),
            _ => return true,
        }
    }
}

pub(crate) fn prevent_extensions_typed_array_object(object: &ObjectRef) -> bool {
    if !crate::typed_array::typed_array_is_fixed_length(object) {
        return false;
    }
    object.prevent_extensions();
    true
}
