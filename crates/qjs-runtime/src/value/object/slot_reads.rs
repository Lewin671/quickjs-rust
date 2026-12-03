//! Pure own-slot probes and live data-slot access. Shared guards own a layout
//! or key lease, so recycling a numeric KeyId cannot validate a stale slot.
use super::{ObjectRef, OwnDataPropertyRead};
use crate::Value;
use crate::property::atom::AtomDomain;
#[cfg(test)]
use crate::value::layout::Layout;
#[cfg(test)]
use std::rc::Rc;

impl ObjectRef {
    pub(crate) fn own_data_property_read(&self, key: &str) -> OwnDataPropertyRead {
        if self.0.flag(super::flags::MODULE_NAMESPACE) {
            return OwnDataPropertyRead::NeedsSlowPath;
        }
        if self.0.flag(super::flags::STRING_INDICES)
            && let Some(property) = self.virtual_index_property(key)
        {
            return OwnDataPropertyRead::Data(property.value);
        }
        self.0.properties.borrow().own_data_read(key)
    }
    pub(crate) fn own_data_property_read_string(
        &self,
        key: &crate::JsString,
    ) -> OwnDataPropertyRead {
        if self.is_module_namespace_exotic() {
            return OwnDataPropertyRead::NeedsSlowPath;
        }
        if self.0.flag(super::flags::STRING_INDICES)
            && let Some(property) = self.virtual_index_property_js(key)
        {
            return OwnDataPropertyRead::Data(property.value);
        }
        let store = self.0.properties.borrow();
        let Some(key) = key.property_key_lease(store.domain()) else {
            return OwnDataPropertyRead::Missing;
        };
        store.read_data_slot(&key).0
    }
    pub(crate) fn own_data_slot(&self, key: &str) -> Option<usize> {
        if self.0.flag(super::flags::MODULE_NAMESPACE) || self.virtual_index_property(key).is_some()
        {
            return None;
        }
        let store = self.0.properties.borrow();
        store
            .data_slot(&store.domain().find(key)?)
            .expect("own domain")
    }
    pub(crate) fn any_storage_data_slot(&self, key: &str) -> Option<usize> {
        self.own_data_slot(key)
    }
    #[cfg(test)]
    pub(crate) fn layout_data_slot(&self, key: &str) -> Option<(Rc<Layout>, usize)> {
        if self.0.flag(super::flags::MODULE_NAMESPACE) || self.virtual_index_property(key).is_some()
        {
            return None;
        }
        let store = self.0.properties.borrow();
        let slot = store
            .data_slot(&store.domain().find(key)?)
            .expect("own domain")?;
        // A dictionary is private and versioned; it must never enter the
        // immutable shared-layout arm without its edit version.
        (!store.is_dictionary()).then(|| (store.layout().clone(), slot))
    }
    #[cfg(test)]
    pub(crate) fn layout_data_slot_value(&self, layout: &Rc<Layout>, slot: usize) -> Option<Value> {
        if self.0.flag(super::flags::MODULE_NAMESPACE) {
            return None;
        }
        let store = self.0.properties.borrow();
        (Rc::ptr_eq(store.layout(), layout) && !store.is_dictionary())
            .then(|| store.load_data(slot))
            .flatten()
    }
}

impl ObjectRef {
    pub(crate) fn layout_matches(&self, version: &crate::value::layout::LayoutVersion) -> bool {
        self.0.properties.borrow().matches_version(version)
    }
    #[inline(always)]
    pub(crate) fn with_named<R>(
        &self,
        read: impl FnOnce(&super::super::layout::NamedStore) -> R,
    ) -> R {
        read(&self.0.properties.borrow())
    }
    #[inline(always)]
    pub(crate) fn with_named_mut<R>(
        &self,
        write: impl FnOnce(&mut super::super::layout::NamedStore) -> R,
    ) -> R {
        write(&mut self.0.properties.borrow_mut())
    }

    /// Fast check for monomorphic prototype-constant ICs: verifies this
    /// ordinary object's published shared `LayoutId` within `domain`, which
    /// implies its exact `[[Prototype]]` and own-property shape.
    #[inline(always)]
    pub(crate) fn matches_shared_layout_id(&self, domain: &AtomDomain, expected_id: u64) -> bool {
        self.0
            .properties
            .borrow()
            .matches_shared_layout_id(domain, expected_id)
    }

    /// Direct monomorphic own-shared slot load keyed by never-reused `LayoutId`
    /// plus live `AtomDomain` identity. Writes directly into `dst` with zero
    /// closure calls or `Option<Value>` `sret` copies, releasing the `RefCell`
    /// borrow before dropping any overwritten value in `dst`.
    #[cfg_attr(debug_assertions, inline(never))]
    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn load_shared_slot_by_id_into(
        &self,
        domain: &AtomDomain,
        expected_id: u64,
        slot: usize,
        dst: &mut Value,
    ) -> bool {
        let store = self.0.properties.borrow();
        if store.layout_id().get() != expected_id || !store.domain().ptr_eq(domain) {
            return false;
        }
        let Some(value) = store.slot_value(slot) else {
            return false;
        };
        match value {
            Value::Number(number) => {
                let number = *number;
                drop(store);
                crate::bytecode::frame_bank::store_number_slot(dst, number);
            }
            Value::Boolean(boolean) => {
                let boolean = *boolean;
                drop(store);
                crate::bytecode::frame_bank::store_bool_slot(dst, boolean);
            }
            Value::Null => {
                drop(store);
                crate::bytecode::frame_bank::store_slot(dst, Value::Null);
            }
            Value::Undefined => {
                drop(store);
                crate::bytecode::frame_bank::clear_slot(dst);
            }
            heap => {
                let cloned = crate::bytecode::frame_bank::clone_heap_value_cold(heap);
                drop(store);
                crate::bytecode::frame_bank::store_slot(dst, cloned);
            }
        }
        true
    }

    /// Direct 4-way polymorphic own-shared slot load matching never-reused
    /// `LayoutId`s in parallel under a single `RefCell` borrow. Returns the
    /// matched way index (`0..4`) on hit after releasing the borrow.
    #[inline(always)]
    pub(crate) fn load_poly_shared_slot_by_id_into(
        &self,
        domain: &AtomDomain,
        layout_ids: &[u64; 4],
        slots: &[u32; 4],
        dst: &mut Value,
    ) -> Option<usize> {
        let store = self.0.properties.borrow();
        if !store.domain().ptr_eq(domain) {
            return None;
        }
        let id = store.layout_id().get();
        let mask = u32::from(layout_ids[0] == id)
            | (u32::from(layout_ids[1] == id) << 1)
            | (u32::from(layout_ids[2] == id) << 2)
            | (u32::from(layout_ids[3] == id) << 3);
        if mask == 0 {
            return None;
        }
        let way = mask.trailing_zeros() as usize;
        let value = store.slot_value(slots[way] as usize)?;
        match value {
            Value::Number(number) => {
                let number = *number;
                drop(store);
                crate::bytecode::frame_bank::store_number_slot(dst, number);
            }
            Value::Boolean(boolean) => {
                let boolean = *boolean;
                drop(store);
                crate::bytecode::frame_bank::store_bool_slot(dst, boolean);
            }
            Value::Null => {
                drop(store);
                crate::bytecode::frame_bank::store_slot(dst, Value::Null);
            }
            Value::Undefined => {
                drop(store);
                crate::bytecode::frame_bank::clear_slot(dst);
            }
            heap => {
                let cloned = crate::bytecode::frame_bank::clone_heap_value_cold(heap);
                drop(store);
                crate::bytecode::frame_bank::store_slot(dst, cloned);
            }
        }
        Some(way)
    }

    /// Direct monomorphic own-shared writable slot overwrite moving `value`
    /// without closure indirection or holding `RefMut` across `discard(old)`.
    #[inline(always)]
    pub(crate) fn write_shared_slot_by_id_owned(
        &self,
        domain: &AtomDomain,
        expected_id: u64,
        slot: usize,
        value: Value,
    ) -> Result<(), Value> {
        let mut store = self.0.properties.borrow_mut();
        if store.layout_id().get() != expected_id || !store.domain().ptr_eq(domain) {
            return Err(value);
        }
        store.prepare_guarded_write();
        let Some(target) = store.slot_value_mut(slot) else {
            return Err(value);
        };
        if let (Value::Number(dst_n), Value::Number(src_n)) = (&mut *target, &value) {
            *dst_n = *src_n;
            return Ok(());
        }
        let old = std::mem::replace(target, value);
        drop(store);
        crate::bytecode::frame_bank::discard(old);
        Ok(())
    }

    /// Direct monomorphic own-shared writable slot overwrite from `&Value`,
    /// avoiding `Value::clone` on miss or primitive-to-primitive overwrite.
    #[inline(always)]
    pub(crate) fn write_shared_slot_by_id_ref(
        &self,
        domain: &AtomDomain,
        expected_id: u64,
        slot: usize,
        value: &Value,
    ) -> bool {
        let mut store = self.0.properties.borrow_mut();
        if store.layout_id().get() != expected_id || !store.domain().ptr_eq(domain) {
            return false;
        }
        store.prepare_guarded_write();
        let Some(target) = store.slot_value_mut(slot) else {
            return false;
        };
        let old = match value {
            Value::Number(n) => {
                if let Value::Number(dst_n) = target {
                    *dst_n = *n;
                    return true;
                }
                std::mem::replace(target, Value::Number(*n))
            }
            Value::Boolean(b) => {
                if let Value::Boolean(dst_b) = target {
                    *dst_b = *b;
                    return true;
                }
                std::mem::replace(target, Value::Boolean(*b))
            }
            Value::Null => std::mem::replace(target, Value::Null),
            Value::Undefined => std::mem::replace(target, Value::Undefined),
            heap => {
                let cloned = crate::bytecode::frame_bank::clone_heap_value_cold(heap);
                std::mem::replace(target, cloned)
            }
        };
        drop(store);
        crate::bytecode::frame_bank::discard(old);
        true
    }
}

impl ObjectRef {
    #[inline(always)]
    pub(crate) fn named_kind(&self) -> Option<u8> {
        if self.is_module_namespace_exotic() || self.is_symbol_primitive() {
            return None;
        }
        Some(if self.is_typed_array_exotic() {
            1
        } else if self.is_array_prototype_exotic() {
            2
        } else if self.0.flag(super::flags::STRING_INDICES) {
            3
        } else {
            0
        })
    }
}
