//! Releasing long ownership chains without recursion.
//!
//! Dropping the last reference to an object drops its property values, and
//! a value that was itself the last reference to an object drops that
//! object's values in turn: a linked list of `{ next }` nodes released from
//! its head recursed once per node and overflowed the native stack at about
//! 100,000 nodes. An object or array now moves each child it alone owns onto
//! a work list instead, and the list is drained by a loop.

use super::Value;

/// Moves `value` onto `pending` when it is the last strong reference to an
/// object or array, whose own children would otherwise be dropped from
/// inside this drop. Anything else stays for the ordinary drop.
#[inline]
pub(crate) fn defer_if_last(value: &mut Value, pending: &mut Vec<Value>) {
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
