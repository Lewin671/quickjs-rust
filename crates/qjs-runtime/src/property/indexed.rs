//! Index-keyed property operations (`Get`, `HasProperty`, `Set`,
//! `CreateDataProperty`, `Delete`) built on [`PropertyKey::from_index`] so
//! canonical array indices (`< u32::MAX`) avoid heap string allocation across
//! both fast (`Array` / `TypedArray`) and generic (`Object` / `String` /
//! prototype-chain) paths.

use crate::{
    PropertyKey, RuntimeError, Value, has_property_key,
    object::{PropertyDescriptor, define_property_descriptor_on_value_key},
    property::delete_property_key,
    property_value_key,
    reflect::ordinary_set,
    typed_array,
};

/// Reads own or inherited property `index`, taking the direct dense `Array`
/// and `TypedArray` fast paths before falling back to `PropertyKey::Index`.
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
    let key = PropertyKey::from_index(index);
    property_value_key(target, &key, env)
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
            if typed_array::is_valid_integer_index(object, index) {
                return Ok(Some(typed_array::get_view_element(object, index)));
            }
            return Ok(None);
        }
        _ => {}
    }
    let key = PropertyKey::from_index(index);
    if has_property_key(target.clone(), env, &key)? {
        Ok(Some(property_value_key(target.clone(), &key, env)?))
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
    let key = PropertyKey::from_index(index);
    ordinary_set(target.clone(), &key, value, target, env)
}

/// Performs `CreateDataProperty(target, index, value)` without formatting the
/// index when `target` is a dense-eligible `Array` or via `PropertyKey::Index`.
#[inline]
pub(crate) fn create_index_data_property(
    target: Value,
    index: usize,
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<bool, RuntimeError> {
    let value = if let crate::ValueView::Array(array) = target.view() {
        match array.try_define_plain_dense_index(index, value) {
            Ok(()) => return Ok(true),
            Err(value) => {
                if array.dense_data_property_eligible(index) {
                    return Ok(array.set(index, value));
                }
                value
            }
        }
    } else {
        value
    };
    let key = PropertyKey::from_index(index);
    let descriptor = PropertyDescriptor::data(value, true, true, true);
    define_property_descriptor_on_value_key(target, key, descriptor, env)
}

/// Performs `target.[[Delete]](index)` without heap string allocation.
#[inline]
pub(crate) fn delete_index_property(
    target: Value,
    index: usize,
    env: &mut crate::context::Context<'_>,
) -> Result<bool, RuntimeError> {
    let key = PropertyKey::from_index(index);
    delete_property_key(target, &key, env)
}
