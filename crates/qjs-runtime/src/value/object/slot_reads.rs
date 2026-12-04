//! Pure own-slot probes and live data-slot access. Shared guards own a layout
//! or key lease, so recycling a numeric KeyId cannot validate a stale slot.
use super::{ObjectRef, OwnDataPropertyRead};
use crate::Value;
use crate::property::atom::AtomDomain;
#[cfg(test)]
use crate::value::layout::Layout;
#[cfg(test)]
use std::rc::Rc;

pub(crate) const POLY_KIND_EMPTY: u8 = 0;
pub(crate) const POLY_KIND_OWN_WRITABLE: u8 = 1;
pub(crate) const POLY_KIND_OWN_READONLY: u8 = 2;
pub(crate) const POLY_KIND_OWN_DATA_OTHER: u8 = 3;
pub(crate) const POLY_KIND_MISSING: u8 = 4;
pub(crate) const POLY_KIND_INHERITED_CONST: u8 = 5;

pub(crate) enum PolySharedMatch {
    Miss,
    Loaded(usize),
    CheckChain(usize),
}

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

    /// Direct monomorphic own-shared numeric slot load keyed by never-reused
    /// `LayoutId` plus live `AtomDomain` identity.
    #[inline(always)]
    pub(crate) fn load_shared_number_by_id(
        &self,
        domain: &AtomDomain,
        expected_id: u64,
        slot: usize,
    ) -> Option<f64> {
        let store = self.0.properties.borrow();
        if store.layout_id().get() != expected_id || !store.domain().ptr_eq(domain) {
            return None;
        }
        match store.slot_value(slot) {
            Some(Value::Number(number)) => Some(*number),
            _ => None,
        }
    }

    /// Direct 4-way polymorphic shared lookup matching never-reused `LayoutId`s
    /// in parallel under a single `RefCell` borrow.
    ///
    /// For own-data ways (`kinds[way] == POLY_KIND_OWN_DATA` or
    /// `POLY_KIND_OWN_WRITABLE`), loads directly into `dst` after dropping the
    /// borrow and returns `PolySharedMatch::Loaded(way)`. For `Missing` /
    /// `InheritedConstant` ways, drops the borrow and returns
    /// `PolySharedMatch::CheckChain(way)` so the caller verifies chain validity
    /// and copies any weak constant.
    #[inline(always)]
    pub(crate) fn load_poly_shared_by_id_into(
        &self,
        domain: &AtomDomain,
        layout_ids: &[u64; 4],
        slots: &[u32; 4],
        kinds: &[u8; 4],
        dst: &mut Value,
    ) -> PolySharedMatch {
        let store = self.0.properties.borrow();
        if !store.domain().ptr_eq(domain) {
            return PolySharedMatch::Miss;
        }
        let id = store.shared_guard_layout_id();
        if id == 0 {
            return PolySharedMatch::Miss;
        }
        let mask = u32::from(layout_ids[0] == id)
            | (u32::from(layout_ids[1] == id) << 1)
            | (u32::from(layout_ids[2] == id) << 2)
            | (u32::from(layout_ids[3] == id) << 3);
        if mask == 0 {
            return PolySharedMatch::Miss;
        }
        let way = mask.trailing_zeros() as usize;
        let kind = kinds[way];
        if kind == POLY_KIND_OWN_WRITABLE
            || kind == POLY_KIND_OWN_READONLY
            || kind == POLY_KIND_OWN_DATA_OTHER
        {
            let Some(value) = store.slot_value(slots[way] as usize) else {
                return PolySharedMatch::Miss;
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
            return PolySharedMatch::Loaded(way);
        }
        if kind == POLY_KIND_MISSING || kind == POLY_KIND_INHERITED_CONST {
            drop(store);
            return PolySharedMatch::CheckChain(way);
        }
        PolySharedMatch::Miss
    }

    /// Direct 4-way polymorphic own-shared writable slot overwrite from `&Value`.
    #[inline(always)]
    pub(crate) fn write_poly_shared_slot_by_id_ref(
        &self,
        domain: &AtomDomain,
        layout_ids: &[u64; 4],
        slots: &[u32; 4],
        kinds: &[u8; 4],
        value: &Value,
    ) -> Option<crate::value::OwnDataPropertyWrite> {
        let mut store = self.0.properties.borrow_mut();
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
        match kinds[way] {
            POLY_KIND_OWN_WRITABLE => {
                store.prepare_guarded_write();
                let target = store.slot_value_mut(slots[way] as usize)?;
                if let (Value::Number(dst_n), Value::Number(src_n)) = (&mut *target, value) {
                    *dst_n = *src_n;
                    return Some(crate::value::OwnDataPropertyWrite::Written);
                }
                let cloned = crate::bytecode::frame_bank::clone_value_fast(value);
                let old = std::mem::replace(target, cloned);
                drop(store);
                crate::bytecode::frame_bank::discard(old);
                Some(crate::value::OwnDataPropertyWrite::Written)
            }
            POLY_KIND_OWN_READONLY => Some(crate::value::OwnDataPropertyWrite::ReadOnly),
            _ => None,
        }
    }

    /// Direct 4-way polymorphic own-shared writable slot overwrite moving `value`.
    #[inline(always)]
    pub(crate) fn write_poly_shared_slot_by_id_owned(
        &self,
        domain: &AtomDomain,
        layout_ids: &[u64; 4],
        slots: &[u32; 4],
        kinds: &[u8; 4],
        value: Value,
    ) -> Result<(), Value> {
        let mut store = self.0.properties.borrow_mut();
        if !store.domain().ptr_eq(domain) {
            return Err(value);
        }
        let id = store.layout_id().get();
        let mask = u32::from(layout_ids[0] == id)
            | (u32::from(layout_ids[1] == id) << 1)
            | (u32::from(layout_ids[2] == id) << 2)
            | (u32::from(layout_ids[3] == id) << 3);
        if mask == 0 {
            return Err(value);
        }
        let way = mask.trailing_zeros() as usize;
        if kinds[way] != POLY_KIND_OWN_WRITABLE {
            return Err(value);
        }
        store.prepare_guarded_write();
        let Some(target) = store.slot_value_mut(slots[way] as usize) else {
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
