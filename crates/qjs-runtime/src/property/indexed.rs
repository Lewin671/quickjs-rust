//! Index-keyed property operations (`Get`, `HasProperty`, `Set`,
//! `CreateDataProperty`, `Delete`) that stay on dense `Array` / `TypedArray`
//! storage without formatting `usize` indices into heap strings unless a slow
//! path (holes, prototype interception, non-dense descriptors, Proxy, or
//! ordinary objects) actually needs a string key.

use crate::{
    PropertyKey, RuntimeError, Value, has_property,
    object::{PropertyDescriptor, define_property_descriptor_on_value_key},
    property_value,
    reflect::ordinary_set,
    typed_array,
};

/// Reads own or inherited property `index`, taking the direct dense `Array`
/// and `TypedArray` fast paths before falling back to string-keyed lookup.
#[inline]
pub(crate) fn property_index_value(
    target: Value,
    index: usize,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    match target.view() {
        crate::ValueView::Array(array) => {
            if let Some(value) = array.direct_dense_index_fast(index) {
                return Ok(value);
            }
            if let Some(value) = array.direct_dense_index_value(index) {
                return Ok(value);
            }
        }
        crate::ValueView::Object(object) if typed_array::is_typed_array_object(object) => {
            if let Some(value) = typed_array::try_read_index_value_fast(object, index) {
                return Ok(value);
            }
        }
        _ => {}
    }
    property_value(target, &index.to_string(), env)
}

/// Performs `HasProperty(target, index)` + `Get(target, index)` in a single
/// lookup for dense `Array` and `TypedArray` receivers.
#[inline]
pub(crate) fn get_present_index_property(
    target: &Value,
    index: usize,
    env: &mut crate::context::Context<'_>,
) -> Result<Option<Value>, RuntimeError> {
    match target.view() {
        crate::ValueView::Array(array) => {
            if let Some(value) = array.direct_dense_index_fast(index) {
                return Ok(Some(value));
            }
            if let Some(value) = array.direct_dense_index_value(index) {
                return Ok(Some(value));
            }
        }
        crate::ValueView::Object(object) if typed_array::is_typed_array_object(object) => {
            if let Some(value) = typed_array::try_read_index_value_fast(object, index) {
                return Ok(Some(value));
            }
        }
        _ => {}
    }
    let key = index.to_string();
    if has_property(target.clone(), env, &key)? {
        Ok(Some(property_value(target.clone(), &key, env)?))
    } else {
        Ok(None)
    }
}

/// Performs `Set(target, index, value, Throw)` semantics, returning `Ok(true)`
/// on success and `Ok(false)` when ordinary set rejects the write.
#[inline]
pub(crate) fn set_index_property(
    target: Value,
    index: usize,
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<bool, RuntimeError> {
    match target.view() {
        crate::ValueView::Array(array)
            if array.dense_index_store_eligible(index)
                && (array.has_index(index)
                    || !array.prototype_chain_intercepts_index_write(env)) =>
        {
            return Ok(array.set(index, value));
        }
        crate::ValueView::Object(object) if typed_array::is_typed_array_object(object) => {
            return typed_array::set_integer_indexed_element(object, index, value, env);
        }
        _ => {}
    }
    let key = PropertyKey::from(index.to_string());
    ordinary_set(target.clone(), &key, value, target, env)
}

/// Performs `CreateDataProperty(target, index, value)` without formatting the
/// index when `target` is a dense-eligible `Array`.
#[inline]
pub(crate) fn create_index_data_property(
    target: Value,
    index: usize,
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<bool, RuntimeError> {
    if let crate::ValueView::Array(array) = target.view()
        && array.dense_data_property_eligible(index)
    {
        return Ok(array.set(index, value));
    }
    let key = PropertyKey::from(index.to_string());
    let descriptor = PropertyDescriptor::data(value, true, true, true);
    define_property_descriptor_on_value_key(target, key, descriptor, env)
}
