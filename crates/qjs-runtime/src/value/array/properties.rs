//! Named, symbol, descriptor, length, and prototype mutations on [`ArrayRef`].
//!
//! Keeps storage invariants inside `ArrayRef`: ordinary dense-equivalent indexed
//! definitions stay in `elements` (even recovering from prior cold descriptors),
//! `set_len` leaves newly grown slots as an implicit tail instead of allocating
//! holes, and `PackedState` flags (`HAS_HOLES`, `HAS_INDEXED_NAMED`) stay exact.

#[cfg(test)]
use super::array_index_property_key;
use super::{
    ArrayRef, MAX_DENSE_STORAGE_LENGTH, ObjectRef, Property, Prototype, Value,
    array_index_property_key_js,
};

impl ArrayRef {
    pub(crate) fn set_property(&self, key: String, value: Value) -> bool {
        self.set_js_property(&crate::JsString::from(key), value)
    }

    #[must_use]
    pub(crate) fn set_js_property(&self, key: &crate::JsString, value: Value) -> bool {
        if key.eq_str("length") {
            return false;
        }
        if let Some(index) = array_index_property_key_js(key) {
            return self.set(index, value);
        }
        if !self.0.state.named_materialized() && !self.0.state.extensible() {
            return false;
        }
        let mut properties = self.0.named_store_mut();
        match properties.write_existing_js_data(key, &value, |_| true) {
            crate::value::OwnDataPropertyWrite::Written => return true,
            crate::value::OwnDataPropertyWrite::ReadOnly => return false,
            crate::value::OwnDataPropertyWrite::NeedsSlowPath => {}
        }
        if properties.get_js_string(key).is_none() && self.0.state.extensible() {
            properties.insert_js_string(key, Property::enumerable(value));
            return true;
        }
        false
    }

    pub(crate) fn define_property(&self, key: String, property: Property) {
        self.define_js_property(&crate::JsString::from(key), property);
    }

    pub(crate) fn define_index_property(&self, index: usize, property: Property) {
        debug_assert!(index < u32::MAX as usize);
        let is_existing = self.has_index(index) || self.0.has_property_at_index(index);
        if !is_existing && !self.0.state.extensible() {
            return;
        }
        let grows_length = index >= self.0.state.length();
        if grows_length && !self.0.state.length_writable() {
            return;
        }
        let dense_default_attrs = !property.is_accessor()
            && property.enumerable
            && property.writable != self.0.state.frozen()
            && property.configurable != self.0.state.sealed();
        if index < MAX_DENSE_STORAGE_LENGTH && dense_default_attrs {
            let mut removed_named = None;
            if self.0.state.has_indexed_named()
                && let Some(named) = self.0.materialized_named()
            {
                let mut digits = [0_u8; std::mem::size_of::<usize>() * 3];
                let key = super::format_array_index(index, &mut digits);
                let mut properties = named.borrow_mut();
                removed_named = properties.remove_text(key);
                if removed_named.is_some() {
                    self.0
                        .state
                        .set_has_indexed_named(properties.has_any_array_index());
                }
            }
            drop(removed_named);
            let displaced = {
                let mut elements = self.0.elements.borrow_mut();
                let displaced = if index >= elements.len() {
                    let old_len = elements.len();
                    elements.resize(index + 1, Value::undefined());
                    if old_len < index {
                        self.0
                            .cold()
                            .holes
                            .borrow_mut()
                            .extend_range(old_len, index);
                        self.0.state.set_has_holes(true);
                    }
                    None
                } else {
                    if self.0.state.has_holes()
                        && let Some(cold) = self.0.cold_if_present()
                    {
                        let mut holes = cold.holes.borrow_mut();
                        if holes.remove(index) && holes.is_empty() {
                            self.0.state.set_has_holes(false);
                        }
                    }
                    Some(std::mem::replace(&mut elements[index], Value::undefined()))
                };
                elements[index] = property.value;
                displaced
            };
            drop(displaced);
            if grows_length {
                self.0.state.set_length(index + 1);
            }
            #[cfg(debug_assertions)]
            self.0.debug_assert_state_invariants();
            return;
        }
        let key = crate::PropertyKey::index_to_js_string(index as u32);
        self.define_indexed_property(index, &key, property);
    }

    pub(crate) fn define_js_property(&self, key: &crate::JsString, property: Property) {
        if key.eq_str("length") {
            debug_assert!(
                false,
                "array length must be defined via define_array_length_property"
            );
            return;
        }
        if let Some(index) = array_index_property_key_js(key) {
            self.define_indexed_property(index, key, property);
            return;
        }
        {
            self.0.named_store_mut().insert_js_string(key, property);
        }
        #[cfg(debug_assertions)]
        self.0.debug_assert_state_invariants();
    }

    fn define_indexed_property(&self, index: usize, key: &crate::JsString, property: Property) {
        let is_existing = self.has_index(index) || self.0.has_property_at_index(index);
        if !is_existing && !self.0.state.extensible() {
            return;
        }
        let grows_length = index >= self.0.state.length();
        if grows_length && !self.0.state.length_writable() {
            return;
        }
        let dense_default_attrs = !property.is_accessor()
            && property.enumerable
            && property.writable != self.0.state.frozen()
            && property.configurable != self.0.state.sealed();
        if index < MAX_DENSE_STORAGE_LENGTH && dense_default_attrs {
            let mut removed_named = None;
            if self.0.state.has_indexed_named()
                && let Some(named) = self.0.materialized_named()
            {
                let mut properties = named.borrow_mut();
                removed_named = properties.remove_js_string(key);
                if removed_named.is_some() {
                    self.0
                        .state
                        .set_has_indexed_named(properties.has_any_array_index());
                }
            }
            drop(removed_named);
            let displaced = {
                let mut elements = self.0.elements.borrow_mut();
                let displaced = if index >= elements.len() {
                    let old_len = elements.len();
                    elements.resize(index + 1, Value::undefined());
                    if old_len < index {
                        self.0
                            .cold()
                            .holes
                            .borrow_mut()
                            .extend_range(old_len, index);
                        self.0.state.set_has_holes(true);
                    }
                    None
                } else {
                    if self.0.state.has_holes()
                        && let Some(cold) = self.0.cold_if_present()
                    {
                        let mut holes = cold.holes.borrow_mut();
                        if holes.remove(index) && holes.is_empty() {
                            self.0.state.set_has_holes(false);
                        }
                    }
                    Some(std::mem::replace(&mut elements[index], Value::undefined()))
                };
                elements[index] = property.value;
                displaced
            };
            drop(displaced);
            if grows_length {
                self.0.state.set_length(index + 1);
            }
            #[cfg(debug_assertions)]
            self.0.debug_assert_state_invariants();
            return;
        }

        if grows_length {
            self.0.state.set_length(index + 1);
        }
        if index < MAX_DENSE_STORAGE_LENGTH {
            let displaced = {
                let mut elements = self.0.elements.borrow_mut();
                let len = elements.len();
                if index < len {
                    let displaced = std::mem::replace(&mut elements[index], Value::undefined());
                    if index + 1 == len {
                        elements.pop();
                        if self.0.state.has_holes()
                            && let Some(cold) = self.0.cold_if_present()
                        {
                            let mut holes = cold.holes.borrow_mut();
                            holes.remove(index);
                            while let Some(last) = elements.len().checked_sub(1) {
                                if holes.remove(last) {
                                    elements.pop();
                                } else {
                                    break;
                                }
                            }
                            if holes.is_empty() {
                                self.0.state.set_has_holes(false);
                            }
                        }
                    } else {
                        self.0.cold().holes.borrow_mut().insert(index);
                        self.0.state.set_has_holes(true);
                    }
                    Some(displaced)
                } else {
                    None
                }
            };
            drop(displaced);
        }
        {
            let mut store = self.0.named_store_mut();
            store.insert_js_string(key, property);
            self.0.state.set_has_indexed_named(true);
        }
        #[cfg(debug_assertions)]
        self.0.debug_assert_state_invariants();
    }

    pub(crate) fn define_symbol_property(&self, symbol: ObjectRef, property: Property) {
        {
            let mut store = self.0.named_store_mut();
            let key = store.domain().intern_symbol(&symbol);
            store.define(&key, property).expect("own domain");
        }
        #[cfg(debug_assertions)]
        self.0.debug_assert_state_invariants();
    }

    #[cfg(test)]
    pub(crate) fn delete_property(&self, key: &str) -> bool {
        if key == "length" {
            return false;
        }
        if let Some(index) = array_index_property_key(key) {
            return self.delete_index(index);
        }
        let Some(named) = self.0.materialized_named() else {
            return true;
        };
        let removed = {
            let mut properties = named.borrow_mut();
            if properties
                .get_text(key)
                .is_some_and(|property| !property.configurable)
            {
                return false;
            }
            properties.remove_text(key)
        };
        drop(removed);
        true
    }

    pub(crate) fn delete_js_property(&self, key: &crate::JsString) -> bool {
        if key.eq_str("length") {
            return false;
        }
        if let Some(index) = array_index_property_key_js(key) {
            return self.delete_index(index);
        }
        let Some(named) = self.0.materialized_named() else {
            return true;
        };
        let removed = {
            let mut properties = named.borrow_mut();
            if properties
                .get_js_string(key)
                .is_some_and(|property| !property.configurable)
            {
                return false;
            }
            properties.remove_js_string(key)
        };
        drop(removed);
        true
    }

    pub(crate) fn delete_own_symbol_property(&self, symbol: &ObjectRef) -> bool {
        let Some(named) = self.0.materialized_named() else {
            return true;
        };
        let removed = {
            let mut store = named.borrow_mut();
            let Some(key) = store.domain().find_symbol(symbol) else {
                return true;
            };
            if store
                .get(&key)
                .expect("own domain")
                .is_some_and(|p| !p.configurable)
            {
                return false;
            }
            store.remove(&key).expect("own domain")
        };
        drop(removed);
        true
    }

    pub(crate) fn property_keys(&self) -> Vec<crate::JsString> {
        self.0.cold_if_present().map_or_else(Vec::new, |_cold| {
            self.0
                .named_store()
                .map(|store| store.key_enumerability())
                .unwrap_or_default()
                .into_iter()
                .filter(|(key, enumerable)| key.symbol().is_none() && *enumerable)
                .map(|(key, _)| key.js_string().clone())
                .collect()
        })
    }

    pub(crate) fn property_names(&self) -> Vec<crate::JsString> {
        self.0
            .cold_if_present()
            .map_or_else(Vec::new, |_cold| self.0.named_js_keys())
    }

    pub(crate) fn own_property_symbols(&self) -> Vec<ObjectRef> {
        self.0.cold_if_present().map_or_else(Vec::new, |_cold| {
            self.0
                .named_store()
                .map(|store| store.keys())
                .unwrap_or_default()
                .into_iter()
                .filter_map(|key| key.symbol().cloned())
                .collect()
        })
    }

    pub(crate) fn set_len(&self, length: usize) {
        if self.0.state.frozen() || !self.0.state.length_writable() {
            return;
        }
        let old_len = self.0.state.length();
        if length == old_len {
            return;
        }
        // When shrinking an array that may hold non-configurable elements
        // (sealed or cold indexed descriptors), delete strictly from high to
        // low before updating `length` or truncating dense storage so ES2025
        // 10.4.2.4 step 17 stops at the first non-configurable index.
        if length < old_len && (self.0.state.sealed() || self.0.state.has_indexed_named()) {
            let final_len = self.delete_indices_from(length).unwrap_or(length);
            self.0.state.set_length(final_len);
            #[cfg(debug_assertions)]
            self.0.debug_assert_state_invariants();
            return;
        }
        // ArraySetLength changes the existing non-configurable `length` data
        // property. Growing it leaves an implicit tail (`elements.len() < length`)
        // without allocating holes or initializing `cold`.
        let displaced = {
            let mut elements = self.0.elements.borrow_mut();
            self.0.state.set_length(length);
            let displaced = if length < elements.len() {
                elements.split_off(length)
            } else {
                Vec::new()
            };
            if self.0.state.has_holes()
                && let Some(cold) = self.0.cold_if_present()
            {
                let mut holes = cold.holes.borrow_mut();
                holes.retain_below(length);
                while let Some(last) = elements.len().checked_sub(1) {
                    if holes.remove(last) {
                        elements.pop();
                    } else {
                        break;
                    }
                }
                if holes.is_empty() {
                    self.0.state.set_has_holes(false);
                }
            }
            displaced
        };
        drop(displaced);
        #[cfg(debug_assertions)]
        self.0.debug_assert_state_invariants();
    }

    pub(crate) fn set_prototype_slot(&self, prototype: Option<Prototype>) -> Result<(), ()> {
        if matches!(
            self.0.prototype_override().as_ref(),
            Some(current) if same_prototype_slot(current.as_ref(), prototype.as_ref())
        ) {
            return Ok(());
        }
        if !self.0.state.extensible() {
            return Err(());
        }
        if prototype
            .as_ref()
            .is_some_and(|prototype| prototype.would_cycle_array(self))
        {
            return Err(());
        }
        crate::ObjectRef::realize_lazy_prototype(prototype.as_ref());
        {
            self.0.named_store_mut().set_prototype(prototype);
        }
        #[cfg(debug_assertions)]
        self.0.debug_assert_state_invariants();
        Ok(())
    }
}

fn same_prototype_slot(left: Option<&Prototype>, right: Option<&Prototype>) -> bool {
    match (left, right) {
        (None, None) => true,
        (Some(left), Some(right)) => left.ptr_eq(right),
        _ => false,
    }
}
