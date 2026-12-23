//! Releasing long ownership chains without recursion.
//!
//! Dropping the last strong reference to a JS heap value drops its children,
//! and a child that was itself the last reference drops its own children in
//! turn: a linked chain of objects, arrays, closures/upvalues, bound
//! functions, scopes, private environments, builtin internal slots (Promise
//! reactions, iterators, typed arrays, etc.), maps/sets, proxies, or detached
//! generator frame storage released from its head would recurse once per node
//! and overflow the native stack. Each container's `Drop` instead moves
//! uniquely owned children onto an explicit work list that is drained
//! iteratively by [`release`].

use super::Value;

/// Moves `value` onto `pending` when it is the last strong reference to an
/// object or array, whose own children would otherwise be dropped from
/// inside this drop. Anything else stays for the ordinary drop.
#[inline]
pub(crate) fn defer_if_last(value: &mut Value, pending: &mut Vec<Value>) {
    if !value.is_heap_value() {
        return;
    }
    let last = match value.view() {
        crate::ValueView::Object(object) => object.is_last_reference(),
        crate::ValueView::Array(array) => array.is_last_reference(),
        crate::ValueView::Function(function) => function.is_last_reference(),
        crate::ValueView::Proxy(proxy) => proxy.is_last_reference(),
        crate::ValueView::Map(map) => map.is_last_reference(),
        crate::ValueView::Set(set) => set.is_last_reference(),
        _ => false,
    };
    if last {
        pending.push(std::mem::replace(value, Value::undefined()));
    }
}

#[inline]
pub(crate) fn defer_object_if_last(object: crate::ObjectRef, pending: &mut Vec<Value>) {
    if object.is_last_reference() {
        pending.push(Value::object(object));
    }
}

#[inline]
pub(crate) fn defer_array_if_last(array: crate::ArrayRef, pending: &mut Vec<Value>) {
    if array.is_last_reference() {
        pending.push(Value::array(array));
    }
}

#[inline]
pub(crate) fn defer_function_if_last(function: crate::Function, pending: &mut Vec<Value>) {
    if function.is_last_reference() {
        pending.push(Value::function(function));
    }
}

#[inline]
pub(crate) fn defer_map_if_last(map: crate::MapRef, pending: &mut Vec<Value>) {
    if map.is_last_reference() {
        pending.push(Value::map(map));
    }
}

#[inline]
pub(crate) fn defer_set_if_last(set: crate::SetRef, pending: &mut Vec<Value>) {
    if set.is_last_reference() {
        pending.push(Value::set(set));
    }
}

#[inline]
pub(crate) fn defer_prototype_if_last(proto: crate::Prototype, pending: &mut Vec<Value>) {
    match proto {
        crate::Prototype::Object(object) => defer_object_if_last(object, pending),
        crate::Prototype::Array(array) => defer_array_if_last(array.into_array(), pending),
        crate::Prototype::Function(function) => defer_function_if_last(function, pending),
        crate::Prototype::Proxy(proxy) => {
            if proxy.is_last_reference() {
                pending.push(Value::proxy(proxy));
            }
        }
        crate::Prototype::Map(map) => defer_map_if_last(map, pending),
        crate::Prototype::Set(set) => defer_set_if_last(set, pending),
    }
}

/// Drops every deferred value, deferring their own children onto the same
/// list, so the depth of the chain never reaches the native stack.
#[cold]
#[inline(never)]
pub(crate) fn release(mut pending: Vec<Value>) {
    while let Some(value) = pending.pop() {
        match value.into_owned() {
            crate::ValueOwned::Object(object) => object.release_into(&mut pending),
            crate::ValueOwned::Array(array) => array.release_into(&mut pending),
            crate::ValueOwned::Function(function) => function.release_into(&mut pending),
            crate::ValueOwned::Proxy(proxy) => proxy.release_into(&mut pending),
            crate::ValueOwned::Map(map) => map.release_into(&mut pending),
            crate::ValueOwned::Set(set) => set.release_into(&mut pending),
            _ => {}
        }
    }
}

/// Drop an owned slot without an out-of-line drop for non-owning primitives.
/// Resource variants always keep their ordinary destruction behavior.
#[inline(always)]
pub(crate) fn clear_value(value: &mut Value) {
    if value.is_primitive() {
        std::mem::forget(std::mem::replace(value, Value::undefined()));
    } else {
        clear_value_cold(value);
    }
}

#[cold]
#[inline(never)]
fn clear_value_cold(value: &mut Value) {
    let previous = std::mem::replace(value, Value::undefined());
    drop(previous);
}
