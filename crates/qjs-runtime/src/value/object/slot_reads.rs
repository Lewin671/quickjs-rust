//! Pure own-slot probes and live data-slot access. Shared guards own a layout
//! or key lease, so recycling a numeric KeyId cannot validate a stale slot.
use super::{ObjectRef, OwnDataPropertyRead};
use crate::Value;
use crate::property::atom::AtomDomain;
#[cfg(test)]
use crate::value::layout::Layout;
#[cfg(test)]
use std::rc::Rc;

pub(crate) const POLY_SLOT_MASK: u32 = crate::value::layout::MAX_LAYOUT_SLOT;
pub(crate) const POLY_WRITABLE_BIT: u32 = 1 << 29;
pub(crate) const POLY_READONLY_BIT: u32 = 1 << 30;
pub(crate) const POLY_NON_OWN_BIT: u32 = 1 << 31;
/// Sub-flag under `POLY_NON_OWN_BIT`: `Missing` when set, `InheritedConstant` when clear.
pub(crate) const POLY_MISSING_BIT: u32 = 1 << 29;
const _: () = assert!(POLY_SLOT_MASK == 0x1fff_ffff);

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
        if let Value::Number(number) = value {
            let number = *number;
            drop(store);
            crate::bytecode::frame_bank::store_number_slot(dst, number);
        } else {
            let cloned = crate::bytecode::frame_bank::clone_non_number_value_cold(value);
            drop(store);
            crate::bytecode::frame_bank::store_slot(dst, cloned);
        }
        true
    }

    /// Direct monomorphic own slot load keyed by never-reused `(LayoutId, epoch)`
    /// plus live `AtomDomain` identity. Handles both shared (`epoch == 0`) and
    /// private dictionary (`epoch >= 1`) ordinary layouts (such as `globalThis`).
    #[cfg_attr(debug_assertions, inline(never))]
    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn load_slot_by_id_epoch_into(
        &self,
        domain: &AtomDomain,
        expected_id: u64,
        expected_epoch: u64,
        slot: usize,
        dst: &mut Value,
    ) -> bool {
        let store = self.0.properties.borrow();
        if store.layout_id().get() != expected_id
            || store.epoch() != expected_epoch
            || !store.domain().ptr_eq(domain)
        {
            return false;
        }
        let Some(value) = store.slot_value(slot) else {
            return false;
        };
        if let Value::Number(number) = value {
            let number = *number;
            drop(store);
            crate::bytecode::frame_bank::store_number_slot(dst, number);
        } else {
            let cloned = crate::bytecode::frame_bank::clone_non_number_value_cold(value);
            drop(store);
            crate::bytecode::frame_bank::store_slot(dst, cloned);
        }
        true
    }

    /// Direct monomorphic own numeric slot load keyed by never-reused
    /// `(LayoutId, epoch)` plus live `AtomDomain` identity (shared or dictionary).
    #[inline(always)]
    pub(crate) fn load_number_by_id_epoch(
        &self,
        domain: &AtomDomain,
        expected_id: u64,
        expected_epoch: u64,
        slot: usize,
    ) -> Option<f64> {
        let store = self.0.properties.borrow();
        if store.layout_id().get() != expected_id
            || store.epoch() != expected_epoch
            || !store.domain().ptr_eq(domain)
        {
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
    /// Each `slots[way]` packs the slot index in `POLY_SLOT_MASK` and kind bits
    /// in bits 29..31: sign bit `0` (`(raw as i32) >= 0`) is own-data and loads
    /// directly into `dst` after dropping the borrow; sign bit `1` is `Missing`
    /// or `InheritedConstant` and returns `PolySharedMatch::CheckChain(way)`.
    #[inline(always)]
    pub(crate) fn load_poly_shared_by_id_into(
        &self,
        domain: &AtomDomain,
        layout_ids: &[u64; 4],
        slots: &[u32; 4],
        dst: &mut Value,
    ) -> PolySharedMatch {
        let store = self.0.properties.borrow();
        if !store.domain().ptr_eq(domain) {
            return PolySharedMatch::Miss;
        }
        // `layout_ids` holds only non-zero shared ordinary `LayoutId`s minted
        // in `domain`, so a non-shared or non-ordinary store id can never match.
        let id = store.layout_id().get();
        let mask = u32::from(layout_ids[0] == id)
            | (u32::from(layout_ids[1] == id) << 1)
            | (u32::from(layout_ids[2] == id) << 2)
            | (u32::from(layout_ids[3] == id) << 3);
        if mask == 0 {
            return PolySharedMatch::Miss;
        }
        let way = mask.trailing_zeros() as usize;
        let raw = slots[way];
        if (raw as i32) >= 0 {
            let Some(value) = store.slot_value((raw & POLY_SLOT_MASK) as usize) else {
                return PolySharedMatch::Miss;
            };
            if let Value::Number(number) = value {
                let number = *number;
                drop(store);
                crate::bytecode::frame_bank::store_number_slot(dst, number);
            } else {
                let cloned = crate::bytecode::frame_bank::clone_non_number_value_cold(value);
                drop(store);
                crate::bytecode::frame_bank::store_slot(dst, cloned);
            }
            return PolySharedMatch::Loaded(way);
        }
        drop(store);
        PolySharedMatch::CheckChain(way)
    }

    /// Direct 4-way polymorphic own-shared writable slot overwrite from `&Value`.
    #[inline(always)]
    pub(crate) fn write_poly_shared_slot_by_id_ref(
        &self,
        domain: &AtomDomain,
        layout_ids: &[u64; 4],
        slots: &[u32; 4],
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
        let raw = slots[way];
        if (raw as i32) < 0 {
            return None;
        }
        if (raw & POLY_WRITABLE_BIT) != 0 {
            store.prepare_guarded_write();
            let target = store.slot_value_mut((raw & POLY_SLOT_MASK) as usize)?;
            if let (Value::Number(dst_n), Value::Number(src_n)) = (&mut *target, value) {
                *dst_n = *src_n;
                return Some(crate::value::OwnDataPropertyWrite::Written);
            }
            let cloned = crate::bytecode::frame_bank::clone_value_fast(value);
            let old = std::mem::replace(target, cloned);
            drop(store);
            crate::bytecode::frame_bank::discard(old);
            return Some(crate::value::OwnDataPropertyWrite::Written);
        }
        if (raw & POLY_READONLY_BIT) != 0 {
            return Some(crate::value::OwnDataPropertyWrite::ReadOnly);
        }
        None
    }

    /// Direct 4-way polymorphic own-shared writable slot overwrite moving `value`.
    #[inline(always)]
    pub(crate) fn write_poly_shared_slot_by_id_owned(
        &self,
        domain: &AtomDomain,
        layout_ids: &[u64; 4],
        slots: &[u32; 4],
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
        let raw = slots[way];
        if (raw & (POLY_NON_OWN_BIT | POLY_WRITABLE_BIT)) != POLY_WRITABLE_BIT {
            return Err(value);
        }
        store.prepare_guarded_write();
        let Some(target) = store.slot_value_mut((raw & POLY_SLOT_MASK) as usize) else {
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

    /// Direct monomorphic own writable numeric slot overwrite in place keyed by
    /// `(LayoutId, epoch)` plus live `AtomDomain` identity. Returns `true` only
    /// when the existing slot is already `Value::Number`, doing zero drop and
    /// zero re-entrancy so callers may hold another `RefMut` safely.
    #[inline(always)]
    pub(crate) fn write_number_in_place_by_id_epoch(
        &self,
        domain: &AtomDomain,
        expected_id: u64,
        expected_epoch: u64,
        slot: usize,
        number: f64,
    ) -> bool {
        let mut store = self.0.properties.borrow_mut();
        if store.layout_id().get() != expected_id
            || store.epoch() != expected_epoch
            || !store.domain().ptr_eq(domain)
        {
            return false;
        }
        store.prepare_guarded_write();
        if let Some(Value::Number(dst_n)) = store.slot_value_mut(slot) {
            *dst_n = number;
            return true;
        }
        false
    }

    /// Direct monomorphic own writable slot overwrite from `&Value` keyed by
    /// `(LayoutId, epoch)` plus live `AtomDomain` identity (shared or dictionary).
    #[inline(always)]
    pub(crate) fn write_slot_by_id_epoch_ref(
        &self,
        domain: &AtomDomain,
        expected_id: u64,
        expected_epoch: u64,
        slot: usize,
        value: &Value,
    ) -> bool {
        let mut store = self.0.properties.borrow_mut();
        if store.layout_id().get() != expected_id
            || store.epoch() != expected_epoch
            || !store.domain().ptr_eq(domain)
        {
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
            Value::Boolean(b) => std::mem::replace(target, Value::Boolean(*b)),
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
