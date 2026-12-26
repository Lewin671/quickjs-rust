//! Ordinary string and symbol operations over one NamedStore. Borrowed storage
//! never survives an observable callback. Property is a cold descriptor result.
use super::*;
use crate::property::atom::KeyLease;

impl ObjectRef {
    fn define_key(&self, key: &KeyLease, property: Property) {
        let needs_gc = !self.0.flag(super::flags::GC_REGISTERED)
            && super::is_cycle_capable_property(&property);
        let mut store = self.0.properties.borrow_mut();
        let lookup = store
            .lookup(key)
            .expect("key normalized to receiver domain");
        let added = lookup.descriptor().is_none();
        lookup.define(property);
        if added && key.array_index().is_some() {
            self.0
                .index_property_count
                .set(self.0.index_property_count.get() + 1);
        }
        if needs_gc {
            self.register_gc_cold_in(store.domain());
        }
        drop(store);
    }
    pub(crate) fn set(&self, key: String, value: Value) {
        if self.0.flag(super::flags::LAZY_BUILTINS) {
            self.ensure_lazy_if_absent(&key);
        }
        if self.virtual_index_property(&key).is_some() {
            return;
        }
        let domain = self.domain();
        let lease = domain.find(&key).unwrap_or_else(|| domain.intern(&key));
        self.set_lease(&lease, value);
    }
    #[cfg(test)]
    pub(crate) fn set_shared_key(&self, key: Rc<str>, value: Value) {
        if self.0.flag(super::flags::LAZY_BUILTINS) {
            self.ensure_lazy_if_absent(&key);
        }
        if self.virtual_index_property(&key).is_some() {
            return;
        }
        let domain = self.domain();
        let lease = domain.find(&key).unwrap_or_else(|| domain.intern(&key));
        self.set_lease(&lease, value);
    }
    pub(crate) fn set_js_string(&self, key: &crate::JsString, value: Value) {
        if self.0.flag(super::flags::LAZY_BUILTINS) {
            self.ensure_lazy_if_absent_js(key);
        }
        if self.virtual_index_property_js(key).is_some() {
            return;
        }
        let domain = self.domain();
        let lease = key.intern_property_key_lease(&domain);
        self.set_lease(&lease, value);
    }
    fn set_lease(&self, lease: &KeyLease, value: Value) {
        let needs_gc =
            !self.0.flag(super::flags::GC_REGISTERED) && super::is_cycle_capable_value(&value);
        let mut store = self.0.properties.borrow_mut();
        let lookup = store.lookup(lease).expect("own domain");
        let property = match lookup.descriptor() {
            Some(mut property) => {
                if property.is_accessor() || !property.writable {
                    return;
                }
                property.value = value;
                property
            }
            None => {
                if !self.is_extensible() {
                    return;
                }
                if lease.array_index().is_some() {
                    self.0
                        .index_property_count
                        .set(self.0.index_property_count.get() + 1);
                }
                Property::enumerable(value)
            }
        };
        lookup.define(property);
        if needs_gc {
            self.register_gc_cold_in(store.domain());
        }
    }
    #[inline(never)]
    pub(crate) fn define_property(&self, key: String, property: Property) {
        if self.0.flag(super::flags::LAZY_BUILTINS) {
            self.ensure_lazy_if_absent(&key);
        }
        let lease = self
            .domain()
            .find(&key)
            .unwrap_or_else(|| self.domain().intern(&key));
        self.define_key(&lease, property);
    }
    pub(crate) fn define_js_property(&self, key: &crate::JsString, property: Property) {
        if self.0.flag(super::flags::LAZY_BUILTINS) {
            self.ensure_lazy_if_absent_js(key);
        }
        let domain = self.domain();
        let lease = key.intern_property_key_lease(&domain);
        self.define_key(&lease, property);
    }
    pub(crate) fn define_shared_property(&self, key: Rc<str>, property: Property) {
        if self.0.flag(super::flags::LAZY_BUILTINS) {
            self.ensure_lazy_if_absent(&key);
        }
        let lease = self
            .domain()
            .find(&key)
            .unwrap_or_else(|| self.domain().intern(&key));
        self.define_key(&lease, property);
    }
    pub(crate) fn define_symbol_property(&self, symbol: ObjectRef, property: Property) {
        let lease = self
            .domain()
            .find_symbol(&symbol)
            .unwrap_or_else(|| self.domain().intern_symbol(&symbol));
        self.define_key(&lease, property);
    }
    #[cold]
    #[inline(never)]
    pub(crate) fn define_non_enumerable(&self, key: String, value: Value) {
        self.define_property(key, Property::non_enumerable(value));
    }
    pub(crate) fn has_own_property(&self, key: &str) -> bool {
        self.own_property(key).is_some()
    }
    pub(crate) fn has_own_property_js(&self, key: &crate::JsString) -> bool {
        self.own_property_js(key).is_some()
    }
    pub(crate) fn has_own_symbol_property(&self, symbol: &ObjectRef) -> bool {
        self.own_symbol_property(symbol).is_some()
    }
    pub(crate) fn is_extensible(&self) -> bool {
        self.0.flag(super::flags::EXTENSIBLE)
    }
    pub(crate) fn prevent_extensions(&self) {
        if self.0.flag(super::flags::LAZY_BUILTINS) {
            self.ensure_all_lazy_builtins();
        }
        self.0.set_flag(super::flags::EXTENSIBLE, false);
    }
    pub(crate) fn seal(&self) {
        self.prevent_extensions();
        self.0.properties.borrow_mut().transform_descriptors(false);
    }
    pub(crate) fn freeze(&self) {
        self.prevent_extensions();
        self.0.properties.borrow_mut().transform_descriptors(true);
    }
    pub(crate) fn is_sealed(&self) -> bool {
        if self.is_extensible() {
            return false;
        }
        if self.0.flag(super::flags::LAZY_BUILTINS) {
            self.ensure_all_lazy_builtins();
        }
        self.0
            .properties
            .borrow()
            .descriptors()
            .all(|p| !p.configurable)
    }
    pub(crate) fn is_frozen(&self) -> bool {
        if self.is_extensible() {
            return false;
        }
        if self.0.flag(super::flags::LAZY_BUILTINS) {
            self.ensure_all_lazy_builtins();
        }
        self.0
            .properties
            .borrow()
            .descriptors()
            .all(|p| !p.configurable && !p.writable)
    }
    pub(crate) fn append_string_property(
        &self,
        key: &str,
        suffix: &crate::JsString,
    ) -> Option<Value> {
        if self.0.flag(super::flags::STRING_INDICES) && self.virtual_index_property(key).is_some() {
            return None;
        }
        let mut store = self.0.properties.borrow_mut();
        let lease = store.domain().find(key)?;
        let slot = store.data_slot(&lease).expect("own domain")?;
        let text = (store.data_value_mut(slot)?).as_js_string_mut()?;
        text.append_in_place(suffix);
        let result = Value::string(text.clone());

        Some(result)
    }
    pub(crate) fn own_property(&self, key: &str) -> Option<Property> {
        const PRE_SPECIAL_MASK: u16 = super::flags::MODULE_NAMESPACE | super::flags::STRING_INDICES;
        if (self.0.flags.get() & PRE_SPECIAL_MASK) != 0 {
            return self.own_property_special(key);
        }
        let res = self.0.properties.borrow().get_text(key);
        if res.is_none() && self.0.flag(super::flags::LAZY_BUILTINS) {
            return self.own_property_lazy_miss(key);
        }
        res
    }

    #[cold]
    #[inline(never)]
    fn own_property_lazy_miss(&self, key: &str) -> Option<Property> {
        if self.ensure_lazy_builtin_key_fast(key) {
            self.0.properties.borrow().get_text(key)
        } else {
            None
        }
    }

    #[cold]
    #[inline(never)]
    fn own_property_special(&self, key: &str) -> Option<Property> {
        let mut property = if self.0.flag(super::flags::STRING_INDICES) {
            self.virtual_index_property(key)
                .or_else(|| self.0.properties.borrow().get_text(key))
        } else {
            self.0.properties.borrow().get_text(key)
        }?;
        if self.0.flag(super::flags::MODULE_NAMESPACE)
            && let Some(cold) = self.0.cold_if_present()
            && let Some(bindings) = cold.module_namespace_bindings.borrow().as_ref()
            && let Some(value) = bindings.value_for_export_str(key)
        {
            if let Ok(value) = value {
                property.value = value;
            }
        }
        Some(property)
    }

    pub(crate) fn own_property_js(&self, key: &crate::JsString) -> Option<Property> {
        const PRE_SPECIAL_MASK: u16 = super::flags::MODULE_NAMESPACE | super::flags::STRING_INDICES;
        if (self.0.flags.get() & PRE_SPECIAL_MASK) != 0 {
            return self.own_property_js_special(key);
        }
        let res = self.0.properties.borrow().get_js_string(key);
        if res.is_none() && self.0.flag(super::flags::LAZY_BUILTINS) {
            return self.own_property_js_lazy_miss(key);
        }
        res
    }

    #[cold]
    #[inline(never)]
    fn own_property_js_lazy_miss(&self, key: &crate::JsString) -> Option<Property> {
        if self.ensure_lazy_builtin_js_key_fast(key) {
            self.0.properties.borrow().get_js_string(key)
        } else {
            None
        }
    }

    #[cold]
    #[inline(never)]
    fn own_property_js_special(&self, key: &crate::JsString) -> Option<Property> {
        let mut property = if self.0.flag(super::flags::STRING_INDICES) {
            self.virtual_index_property_js(key)
                .or_else(|| self.0.properties.borrow().get_js_string(key))
        } else {
            self.0.properties.borrow().get_js_string(key)
        }?;
        if self.0.flag(super::flags::MODULE_NAMESPACE)
            && let Some(cold) = self.0.cold_if_present()
            && let Some(bindings) = cold.module_namespace_bindings.borrow().as_ref()
            && let Some(value) = bindings.value_for_export(key)
        {
            if let Ok(value) = value {
                property.value = value;
            }
        }
        Some(property)
    }
    pub(crate) fn write_existing_own_data_property(
        &self,
        key: &str,
        value: &Value,
    ) -> OwnDataPropertyWrite {
        self.write_existing_own_data_property_if(key, value, |_| true)
    }
    pub(crate) fn write_existing_own_data_property_js(
        &self,
        key: &crate::JsString,
        value: &Value,
    ) -> OwnDataPropertyWrite {
        self.write_existing_own_data_property_js_if(key, value, |_| true)
    }
    #[cold]
    #[inline(never)]
    fn check_special_existing_write(&self, key: &str) -> Option<OwnDataPropertyWrite> {
        if self.0.flag(super::flags::LAZY_BUILTINS) {
            self.ensure_lazy_builtin_key_fast(key);
        }
        if self.0.flag(super::flags::MODULE_NAMESPACE) || self.is_array_prototype_exotic() {
            return Some(OwnDataPropertyWrite::NeedsSlowPath);
        }
        if self.0.flag(super::flags::STRING_INDICES) && self.virtual_index_property(key).is_some() {
            return Some(OwnDataPropertyWrite::ReadOnly);
        }
        None
    }

    #[cold]
    #[inline(never)]
    fn check_special_existing_write_js(
        &self,
        key: &crate::JsString,
    ) -> Option<OwnDataPropertyWrite> {
        if self.0.flag(super::flags::LAZY_BUILTINS) {
            self.ensure_lazy_builtin_js_key_fast(key);
        }
        if self.0.flag(super::flags::MODULE_NAMESPACE) || self.is_array_prototype_exotic() {
            return Some(OwnDataPropertyWrite::NeedsSlowPath);
        }
        if self.0.flag(super::flags::STRING_INDICES)
            && self.virtual_index_property_js(key).is_some()
        {
            return Some(OwnDataPropertyWrite::ReadOnly);
        }
        None
    }

    pub(crate) fn write_existing_own_data_property_if(
        &self,
        key: &str,
        value: &Value,
        guard: impl FnOnce(&Value) -> bool,
    ) -> OwnDataPropertyWrite {
        const SPECIAL_MASK: u16 = super::flags::LAZY_BUILTINS
            | super::flags::MODULE_NAMESPACE
            | super::flags::ARRAY_PROTOTYPE
            | super::flags::STRING_INDICES;
        let flags = self.0.flags.get();
        if (flags & SPECIAL_MASK) != 0
            && let Some(early) = self.check_special_existing_write(key)
        {
            return early;
        }
        if (flags & super::flags::GC_REGISTERED) == 0 && value.is_heap_value() {
            self.maybe_register_gc_value_cold(value);
        }
        self.0
            .properties
            .borrow_mut()
            .write_existing_data(key, value, guard)
    }

    pub(crate) fn write_existing_own_data_property_js_if(
        &self,
        key: &crate::JsString,
        value: &Value,
        guard: impl FnOnce(&Value) -> bool,
    ) -> OwnDataPropertyWrite {
        const SPECIAL_MASK: u16 = super::flags::LAZY_BUILTINS
            | super::flags::MODULE_NAMESPACE
            | super::flags::ARRAY_PROTOTYPE
            | super::flags::STRING_INDICES;
        let flags = self.0.flags.get();
        if (flags & SPECIAL_MASK) != 0
            && let Some(early) = self.check_special_existing_write_js(key)
        {
            return early;
        }
        if (flags & super::flags::GC_REGISTERED) == 0 && value.is_heap_value() {
            self.maybe_register_gc_value_cold(value);
        }
        self.0
            .properties
            .borrow_mut()
            .write_existing_js_data(key, value, guard)
    }
    pub(crate) fn own_symbol_property(&self, symbol: &ObjectRef) -> Option<Property> {
        let store = self.0.properties.borrow();
        let lease = store.domain().find_symbol(symbol)?;
        store.get(&lease).expect("own domain")
    }
    fn delete_key(&self, lease: &KeyLease) -> bool {
        let mut store = self.0.properties.borrow_mut();
        let lookup = store.lookup(lease).expect("own domain");
        if lookup.descriptor().is_some_and(|p| !p.configurable) {
            return false;
        }
        let removed = lookup.remove().is_some();
        drop(store);
        if removed && lease.array_index().is_some() {
            self.0
                .index_property_count
                .set(self.0.index_property_count.get() - 1);
        }
        true
    }
    pub(crate) fn delete_own_property(&self, key: &str) -> bool {
        const SPECIAL_MASK: u16 = super::flags::LAZY_BUILTINS | super::flags::STRING_INDICES;
        if (self.0.flags.get() & SPECIAL_MASK) != 0 && self.decline_special_delete(key) {
            return false;
        }
        let Some(lease) = self.domain().find(key) else {
            return true;
        };
        self.delete_key(&lease)
    }

    #[cold]
    #[inline(never)]
    fn decline_special_delete(&self, key: &str) -> bool {
        if self.0.flag(super::flags::LAZY_BUILTINS) {
            self.ensure_lazy_if_absent(key);
        }
        self.0.flag(super::flags::STRING_INDICES) && self.virtual_index_property(key).is_some()
    }

    pub(crate) fn delete_own_property_js(&self, key: &crate::JsString) -> bool {
        const SPECIAL_MASK: u16 = super::flags::LAZY_BUILTINS | super::flags::STRING_INDICES;
        if (self.0.flags.get() & SPECIAL_MASK) != 0 && self.decline_special_delete_js(key) {
            return false;
        }
        let Some(lease) = key.property_key_lease(&self.domain()) else {
            return true;
        };
        self.delete_key(&lease)
    }

    #[cold]
    #[inline(never)]
    fn decline_special_delete_js(&self, key: &crate::JsString) -> bool {
        if self.0.flag(super::flags::LAZY_BUILTINS) {
            self.ensure_lazy_if_absent_js(key);
        }
        self.0.flag(super::flags::STRING_INDICES) && self.virtual_index_property_js(key).is_some()
    }
    pub(crate) fn delete_own_symbol_property(&self, symbol: &ObjectRef) -> bool {
        let Some(lease) = self.domain().find_symbol(symbol) else {
            return true;
        };
        self.delete_key(&lease)
    }
    pub(crate) fn own_index_property(&self, index: u32) -> Option<Property> {
        if !self.has_own_index_property() {
            return None;
        }
        if self.0.flag(super::flags::STRING_INDICES)
            && let Some(s) = self.string_data()
            && let Some(unit) = s.unit_at(index as usize)
        {
            return Some(Property::data(
                Value::string(crate::JsString::from_code_unit(unit)),
                true,
                false,
                false,
            ));
        }
        let mut buf = [0_u8; 16];
        let text = crate::PropertyKey::format_u32_stack(index, &mut buf);
        self.own_property(text)
    }

    pub(crate) fn has_own_index_property_at(&self, index: u32) -> bool {
        if !self.has_own_index_property() {
            return false;
        }
        if self.0.flag(super::flags::STRING_INDICES)
            && self
                .string_data()
                .is_some_and(|s| (index as usize) < s.len_units())
        {
            return true;
        }
        let mut buf = [0_u8; 16];
        let text = crate::PropertyKey::format_u32_stack(index, &mut buf);
        self.has_own_property(text)
    }

    pub(crate) fn delete_own_index_property(&self, index: u32) -> bool {
        if self.0.flag(super::flags::STRING_INDICES)
            && self
                .string_data()
                .is_some_and(|s| (index as usize) < s.len_units())
        {
            return false;
        }
        if self.0.index_property_count.get() == 0 {
            return true;
        }
        let mut buf = [0_u8; 16];
        let text = crate::PropertyKey::format_u32_stack(index, &mut buf);
        self.delete_own_property(text)
    }

    pub(crate) fn define_index_property(&self, index: u32, property: Property) {
        let mut buf = [0_u8; 16];
        let text = crate::PropertyKey::format_u32_stack(index, &mut buf);
        let domain = self.domain();
        let lease = domain.find(text).unwrap_or_else(|| domain.intern(text));
        self.define_key(&lease, property);
    }

    pub(crate) fn own_property_symbols(&self) -> Vec<ObjectRef> {
        self.0
            .properties
            .borrow()
            .keys()
            .iter()
            .filter_map(|key| key.symbol().cloned())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn existing_and_slot_writes_skip_gc_registration_for_primitives_and_register_for_objects() {
        let rt = crate::Runtime::new();
        let realm = rt.main_realm();
        let domain = realm.raw_realm_for_test().atoms().clone();

        let make_leaf = || {
            let v = realm.eval("({ a: 0, b: 1 })").unwrap();
            let obj = v.as_object().expect("leaf object").clone();
            assert!(!obj.is_gc_registered());
            obj
        };

        // 1. `write_existing_own_data_property` & `_js` skip registration for
        //    non-cycle-capable values and register on cycle-capable objects.
        let o1 = make_leaf();
        let key_a = crate::JsString::from("a");
        for prim in [
            Value::number(42.0),
            Value::boolean(true),
            Value::null(),
            Value::undefined(),
            Value::string_from_utf8("plain"),
            Value::bigint(7.into()),
        ] {
            assert!(matches!(
                o1.write_existing_own_data_property("a", &prim),
                OwnDataPropertyWrite::Written
            ));
            assert!(!o1.is_gc_registered());
            assert!(matches!(
                o1.write_existing_own_data_property_js(&key_a, &prim),
                OwnDataPropertyWrite::Written
            ));
            assert!(!o1.is_gc_registered());
        }
        let target = Value::object(make_leaf());
        assert!(matches!(
            o1.write_existing_own_data_property("a", &target),
            OwnDataPropertyWrite::Written
        ));
        assert!(o1.is_gc_registered());

        let o1_js = make_leaf();
        assert!(matches!(
            o1_js.write_existing_own_data_property_js(&key_a, &target),
            OwnDataPropertyWrite::Written
        ));
        assert!(o1_js.is_gc_registered());

        // 2. Shared/poly slot fast paths (ref & owned) keep leaf objects
        //    unregistered across primitive/string overwrites and lazily
        //    register once a cycle-capable object is stored.
        let o2 = make_leaf();
        let layout_id = o2.with_named(|s| s.layout_id().get());
        let layout_ids = [layout_id, 0, 0, 0];
        let slots = [POLY_WRITABLE_BIT, 0, 0, 0];

        assert!(o2.write_shared_slot_by_id_ref(&domain, layout_id, 0, &Value::number(9.0)));
        assert!(!o2.is_gc_registered());
        assert!(
            o2.write_shared_slot_by_id_owned(&domain, layout_id, 0, Value::string_from_utf8("s"))
                .is_ok()
        );
        assert!(!o2.is_gc_registered());
        assert!(matches!(
            o2.write_poly_shared_slot_by_id_ref(
                &domain,
                &layout_ids,
                &slots,
                &Value::boolean(false)
            ),
            Some(OwnDataPropertyWrite::Written)
        ));
        assert!(!o2.is_gc_registered());
        assert!(
            o2.write_poly_shared_slot_by_id_owned(&domain, &layout_ids, &slots, Value::null())
                .is_ok()
        );
        assert!(!o2.is_gc_registered());

        // Owned mono write with a cycle-capable value registers lazily and
        // forms a cycle that `Runtime::collect_garbage` reclaims cleanly.
        let o2_self = Value::object(o2.clone());
        assert!(
            o2.write_shared_slot_by_id_owned(&domain, layout_id, 0, o2_self)
                .is_ok()
        );
        assert!(o2.is_gc_registered());
        let o2_weak = o2.downgrade();
        drop(o2);
        let reclaimed = rt.collect_garbage();
        assert!(reclaimed >= 1);
        assert!(!o2_weak.is_alive());

        // Ref mono write with a cycle-capable value also registers lazily.
        let o3 = make_leaf();
        assert!(o3.write_shared_slot_by_id_ref(&domain, layout_id, 0, &target));
        assert!(o3.is_gc_registered());

        // Poly owned write with a cycle-capable value also registers lazily.
        let o4 = make_leaf();
        assert!(
            o4.write_poly_shared_slot_by_id_owned(&domain, &layout_ids, &slots, target)
                .is_ok()
        );
        assert!(o4.is_gc_registered());
    }
}
