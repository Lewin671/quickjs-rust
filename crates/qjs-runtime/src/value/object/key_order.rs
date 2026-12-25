//! Numeric indices first, then strings and symbols in insertion order. Virtual
//! String indices participate without materializing a named key or descriptor.
use super::ObjectRef;
use std::collections::BTreeMap;
impl ObjectRef {
    pub(crate) fn own_property_keys(&self) -> Vec<crate::JsString> {
        if !self.0.flag(super::flags::STRING_INDICES) {
            return self.0.properties.borrow().own_enumerable_string_keys();
        }
        self.own_string_keys_with_enumerability()
            .into_iter()
            .filter(|(_, enumerable)| *enumerable)
            .map(|(key, _)| key)
            .collect()
    }
    pub(crate) fn own_enumerable_string_values(&self) -> Vec<crate::Value> {
        if !self.0.flag(super::flags::STRING_INDICES) {
            return self.0.properties.borrow().own_enumerable_string_values();
        }
        self.own_property_keys()
            .into_iter()
            .map(crate::Value::string)
            .collect()
    }
    pub(crate) fn own_property_names(&self) -> Vec<crate::JsString> {
        if self.0.flag(super::flags::LAZY_BUILTINS) {
            self.ensure_all_lazy_builtins();
        }
        if !self.0.flag(super::flags::STRING_INDICES) {
            let store = self.0.properties.borrow();
            let mut out = Vec::with_capacity(store.len());
            store.for_each_own_string_key_ordered(|_, text, _| out.push(text.clone()));
            return out;
        }
        self.own_string_keys_with_enumerability()
            .into_iter()
            .map(|(key, _)| key)
            .collect()
    }
    pub(crate) fn own_string_keys_with_enumerability(&self) -> Vec<(crate::JsString, bool)> {
        if self.0.flag(super::flags::LAZY_BUILTINS) {
            self.ensure_all_lazy_builtins();
        }
        let virtual_len = if self.0.flag(super::flags::STRING_INDICES) {
            self.string_data().map_or(0, |text| text.len_units())
        } else {
            0
        };
        if virtual_len == 0 {
            let store = self.0.properties.borrow();
            let mut out = Vec::with_capacity(store.len());
            store.for_each_own_string_key_ordered(|_, text, enumerable| {
                out.push((text.clone(), enumerable));
            });
            return out;
        }
        let store = self.0.properties.borrow();
        let mut indices = BTreeMap::new();
        let mut strings = Vec::new();
        for (key, enumerable) in store.key_enumerability() {
            let Some(text) = key.string() else {
                continue;
            };
            if let Some(index) = key.array_index() {
                indices.insert(index as usize, (text.clone(), enumerable));
            } else if text
                .as_ascii()
                .and_then(crate::string::canonical_string_index)
                .is_none_or(|index| index >= virtual_len)
            {
                strings.push((text.clone(), enumerable));
            }
        }
        drop(store);
        for index in 0..virtual_len {
            indices.insert(index, (crate::JsString::from(index.to_string()), true));
        }
        indices.into_values().chain(strings).collect()
    }
}
