//! Safe exclusive mutation handle [`MutStore`] yielded by
//! [`FastStoreCell::with_mut`](super::FastStoreCell::with_mut) and
//! [`FastStoreCell::try_with_mut`](super::FastStoreCell::try_with_mut).
//!
//! Contains zero `unsafe` code. Intentionally never exposes `&mut NamedStore`
//! or `&mut Value`: every mutating method routes displaced values, properties,
//! prototypes, accessors, replaced stores, and prototype-mode reparenting work
//! into [`DeferredDrops`], enforcing drop-outside-borrow at the API level.

use std::rc::Rc;

use crate::property::atom::{AtomDomain, KeyLease};
use crate::value::OwnDataPropertyWrite;
use crate::{JsString, Property, Prototype, Value};

use super::append_batch::AppendBatchRecipe;
use super::fast_cell::DeferredDrops;
use super::{AppendRecipe, Attributes, LayoutVersion, NamedStore, PrototypeState};

pub(crate) struct MutStore<'a> {
    store: &'a mut NamedStore,
    deferred: &'a mut DeferredDrops,
}

impl<'a> MutStore<'a> {
    #[inline(always)]
    pub(super) fn new(store: &'a mut NamedStore, deferred: &'a mut DeferredDrops) -> Self {
        Self { store, deferred }
    }

    #[inline(always)]
    pub(crate) fn domain(&self) -> &AtomDomain {
        self.store.domain()
    }

    #[inline(always)]
    pub(crate) fn len(&self) -> usize {
        self.store.len()
    }

    #[inline(always)]
    pub(crate) fn version(&self) -> LayoutVersion {
        self.store.version()
    }

    #[inline(always)]
    pub(crate) fn matches_own_version(&self, expected: &LayoutVersion) -> bool {
        self.store.matches_own_version(expected)
    }

    #[inline(always)]
    pub(crate) fn prototype(&self) -> Option<Prototype> {
        self.store.prototype()
    }

    #[inline(always)]
    pub(crate) fn probe_slot(&self, key: &KeyLease) -> crate::value::named::Probe {
        self.store.probe_slot(key)
    }

    #[inline(always)]
    pub(crate) fn contains_js_string(&self, key: &JsString) -> bool {
        self.store.contains_js_string(key)
    }

    pub(crate) fn any_non_configurable(&self) -> bool {
        self.store.any_non_configurable()
    }

    #[inline(always)]
    pub(crate) fn materialize_layout(&mut self) {
        self.store.materialize_layout();
    }

    #[inline(always)]
    pub(crate) fn prototype_mode(&mut self) -> Rc<PrototypeState> {
        self.store.prototype_mode()
    }

    #[inline(always)]
    pub(crate) fn reserve(&mut self, additional: usize) {
        self.store.reserve(additional);
    }

    #[inline(always)]
    pub(crate) fn transform_descriptors(&mut self, frozen: bool) {
        self.store.transform_descriptors(frozen);
    }

    #[inline(always)]
    pub(crate) fn append_recipe(&self, before: LayoutVersion, slot: usize) -> Option<AppendRecipe> {
        self.store.append_recipe(before, slot)
    }

    #[inline(always)]
    pub(crate) fn append_batch_recipe(
        &self,
        before: LayoutVersion,
        start: usize,
        width: usize,
    ) -> Option<AppendBatchRecipe> {
        self.store.append_batch_recipe(before, start, width)
    }

    #[inline(always)]
    pub(crate) fn apply_append_recipe_owned(
        &mut self,
        recipe: &AppendRecipe,
        value: Value,
    ) -> Result<(), Value> {
        recipe.apply_owned(self.store, value)
    }

    #[inline(always)]
    pub(crate) fn apply_append_recipe_ref(&mut self, recipe: &AppendRecipe, value: &Value) -> bool {
        let cloned = crate::bytecode::frame_bank::clone_value_fast(value);
        match recipe.apply_owned(self.store, cloned) {
            Ok(()) => true,
            Err(unused) => {
                self.deferred.push_value(unused);
                false
            }
        }
    }

    #[inline(always)]
    pub(crate) fn apply_append_batch(
        &mut self,
        segment: &AppendBatchRecipe,
        values: impl ExactSizeIterator<Item = Value>,
    ) -> Option<usize> {
        segment.apply(self.store, values)
    }

    /// Defines or overwrites `key` with `property`, returning `true` when `key`
    /// was newly added. Displaced values/accessors drop after the borrow ends.
    pub(crate) fn define_key(&mut self, key: &KeyLease, property: Property, dynamic: bool) -> bool {
        let lookup = self
            .store
            .lookup(key)
            .expect("key normalized to receiver domain");
        let added = !lookup.is_present();
        if dynamic {
            lookup.define_dynamic_deferred(property, self.deferred);
        } else {
            lookup.define_deferred(property, self.deferred);
        }
        added
    }

    /// Sets an own writable data property or creates a new enumerable data
    /// property if `extensible`, returning `true` if a new property was added.
    pub(crate) fn set_key_if_allowed(
        &mut self,
        lease: &KeyLease,
        value: Value,
        extensible: bool,
    ) -> bool {
        let lookup = self.store.lookup(lease).expect("own domain");
        if let Some(pos) = lookup.position {
            let attrs = self.store.layout.entry(pos).attrs;
            if attrs.has(Attributes::ACCESSOR) || !attrs.has(Attributes::WRITABLE) {
                self.deferred.push_value(value);
                return false;
            }
            self.store
                .overwrite_guarded_data_deferred(pos, value, self.deferred);
            return false;
        }
        if !extensible {
            self.deferred.push_value(value);
            return false;
        }
        lookup.define_deferred(Property::enumerable(value), self.deferred);
        true
    }

    /// Attempts to overwrite an existing own data property at `key`, or
    /// creates it immediately in the same single lookup when `chain_proven` is
    /// true or the receiver has a null prototype (so no prototype walk is
    /// required). Returns `Err(proto)` only when `key` is absent and the
    /// caller must walk `proto` outside any `FastStoreCell` borrow.
    pub(crate) fn write_or_define_if_no_proto_walk(
        &mut self,
        key: &KeyLease,
        value: &Value,
        chain_proven: bool,
        dynamic: bool,
        create_index: bool,
        extensible: bool,
    ) -> Result<(OwnDataPropertyWrite, Option<usize>, bool), Option<Prototype>> {
        let normalized;
        let key = if key.belongs_to(self.store.domain()) {
            key
        } else {
            normalized = self.store.domain().intern_js_string(key.js_string());
            &normalized
        };
        let append_slot = self.store.len();
        let lookup = self.store.lookup(key).expect("normalized receiver key");
        let lookup = match lookup.write_existing_deferred(value, self.deferred) {
            Ok((result, slot)) => {
                let cache_slot = matches!(result, OwnDataPropertyWrite::Written).then_some(slot);
                return Ok((result, cache_slot, false));
            }
            Err(lookup) => lookup,
        };
        if !create_index && key.array_index().is_some() {
            return Ok((OwnDataPropertyWrite::NeedsSlowPath, None, false));
        }
        if !chain_proven && let Some(proto) = lookup.store.prototype() {
            return Err(Some(proto));
        }
        if !extensible {
            return Ok((OwnDataPropertyWrite::ReadOnly, None, false));
        }
        let prop = Property::enumerable(value.clone());
        if dynamic {
            lookup.define_dynamic_deferred(prop, self.deferred);
        } else {
            lookup.define_deferred(prop, self.deferred);
        }
        Ok((OwnDataPropertyWrite::Written, Some(append_slot), true))
    }

    /// Defines a new enumerable data property at `key` (or overwrites if
    /// present), returning `(slot, added)`.
    pub(crate) fn define_enumerable_data(
        &mut self,
        key: &KeyLease,
        value: &Value,
        dynamic: bool,
    ) -> (usize, bool) {
        let normalized;
        let key = if key.belongs_to(self.store.domain()) {
            key
        } else {
            normalized = self.store.domain().intern_js_string(key.js_string());
            &normalized
        };
        let append_slot = self.store.len();
        let lookup = self.store.lookup(key).expect("normalized receiver key");
        let added = !lookup.is_present();
        let prop = Property::enumerable(value.clone());
        if dynamic {
            lookup.define_dynamic_deferred(prop, self.deferred);
        } else {
            lookup.define_deferred(prop, self.deferred);
        }
        (append_slot, added)
    }

    pub(crate) fn write_existing_data(
        &mut self,
        key: &str,
        value: &Value,
        guard: impl FnOnce(&Value) -> bool,
    ) -> OwnDataPropertyWrite {
        self.store
            .write_existing_data_deferred(key, value, guard, self.deferred)
    }

    pub(crate) fn write_existing_js_data(
        &mut self,
        key: &JsString,
        value: &Value,
        guard: impl FnOnce(&Value) -> bool,
    ) -> OwnDataPropertyWrite {
        self.store
            .write_existing_js_data_deferred(key, value, guard, self.deferred)
    }

    #[inline(always)]
    pub(crate) fn overwrite_guarded_data(&mut self, slot: usize, value: Value) -> bool {
        self.store
            .overwrite_guarded_data_deferred(slot, value, self.deferred)
    }

    #[cfg(test)]
    #[inline(always)]
    pub(crate) fn overwrite_guarded_number(&mut self, slot: usize, number: f64) -> bool {
        self.store
            .overwrite_guarded_number_deferred(slot, number, self.deferred)
    }

    #[cfg(test)]
    pub(crate) fn replace_data(&mut self, slot: usize, value: Value) -> Option<bool> {
        let attrs = self.store.layout.entry_at(slot)?.attrs;
        if attrs.has(Attributes::ACCESSOR) {
            self.deferred.push_value(value);
            return None;
        }
        if !attrs.has(Attributes::WRITABLE) {
            self.deferred.push_value(value);
            return Some(false);
        }
        self.store
            .overwrite_guarded_data_deferred(slot, value, self.deferred);
        Some(true)
    }

    /// Deletes a configurable own property at `lease`, returning `(deleted_ok,
    /// was_present)`. The removed `Property` drops after the borrow ends.
    pub(crate) fn delete_key(&mut self, lease: &KeyLease) -> (bool, bool) {
        let lookup = self.store.lookup(lease).expect("own domain");
        if lookup.is_configurable() == Some(false) {
            return (false, false);
        }
        if let Some(removed) = lookup.remove() {
            self.deferred.push_property(removed);
            (true, true)
        } else {
            (true, false)
        }
    }

    /// In-place string concatenation on an existing writable own string data
    /// property. Mutates only `JsString`'s byte buffer.
    pub(crate) fn append_string_property(&mut self, key: &str, suffix: &JsString) -> Option<Value> {
        let lease = self.store.domain().find(key)?;
        let slot = self.store.data_slot(&lease).expect("own domain")?;
        let text = self.store.data_value_mut(slot)?.as_js_string_mut()?;
        text.append_in_place(suffix);
        Some(Value::string(text.clone()))
    }

    pub(crate) fn set_prototype(&mut self, prototype: Option<Prototype>) {
        self.store.set_prototype_deferred(prototype, self.deferred);
    }

    pub(crate) fn set_flavor(&mut self, flavor: u16) {
        self.store.set_flavor_deferred(flavor, self.deferred);
    }

    pub(crate) fn clear_cycle_edges(&mut self, pending: &mut Vec<Value>) {
        self.store
            .clear_cycle_edges_deferred(pending, self.deferred);
    }

    pub(crate) fn clear_own_properties_preserving_prototype(&mut self, pending: &mut Vec<Value>) {
        self.store
            .clear_own_properties_preserving_prototype_deferred(pending, self.deferred);
    }

    #[cfg(test)]
    pub(crate) fn test_set_epoch(&mut self, epoch: u64) {
        self.store.test_set_epoch(epoch);
    }
}
