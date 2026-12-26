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
        const SPECIAL_MASK: u16 = super::flags::MODULE_NAMESPACE
            | super::flags::STRING_INDICES
            | super::flags::LAZY_BUILTINS;
        if (self.0.flags.get() & SPECIAL_MASK) != 0
            && let Some(special) = self.check_special_own_data_read(key)
        {
            return special;
        }
        self.0.properties.borrow().own_data_read(key)
    }

    #[cold]
    #[inline(never)]
    fn check_special_own_data_read(&self, key: &str) -> Option<OwnDataPropertyRead> {
        if self.0.flag(super::flags::LAZY_BUILTINS) {
            self.ensure_lazy_builtin_key_fast(key);
        }
        if self.0.flag(super::flags::MODULE_NAMESPACE) {
            return Some(OwnDataPropertyRead::NeedsSlowPath);
        }
        if self.0.flag(super::flags::STRING_INDICES)
            && let Some(property) = self.virtual_index_property(key)
        {
            return Some(OwnDataPropertyRead::Data(property.value));
        }
        None
    }

    #[inline]
    pub(crate) fn own_data_property_read_string(
        &self,
        key: &crate::JsString,
    ) -> OwnDataPropertyRead {
        const SPECIAL_MASK: u16 = super::flags::MODULE_NAMESPACE
            | super::flags::STRING_INDICES
            | super::flags::LAZY_BUILTINS;
        if (self.0.flags.get() & SPECIAL_MASK) != 0
            && let Some(special) = self.check_special_own_data_read_string(key)
        {
            return special;
        }
        let store = self.0.properties.borrow();
        if store.is_empty() {
            return OwnDataPropertyRead::Missing;
        }
        let Some(key_id) = key.property_key_id(store.domain()) else {
            return OwnDataPropertyRead::Missing;
        };
        store.read_data_slot_by_id(key_id).0
    }

    #[cold]
    #[inline(never)]
    fn check_special_own_data_read_string(
        &self,
        key: &crate::JsString,
    ) -> Option<OwnDataPropertyRead> {
        if self.0.flag(super::flags::LAZY_BUILTINS) {
            self.ensure_lazy_builtin_js_key_fast(key);
        }
        if self.0.flag(super::flags::MODULE_NAMESPACE) {
            return Some(OwnDataPropertyRead::NeedsSlowPath);
        }
        if self.0.flag(super::flags::STRING_INDICES)
            && let Some(property) = self.virtual_index_property_js(key)
        {
            return Some(OwnDataPropertyRead::Data(property.value));
        }
        None
    }

    #[cold]
    #[inline(never)]
    fn read_string_wrapper_index_cold(&self, key: &crate::JsString) -> Option<Value> {
        self.virtual_index_property_js(key)
            .map(|property| property.value)
    }

    /// Computed string property read for ordinary objects (and own hits on
    /// String wrapper objects), returning own data hits or proven-missing
    /// `Value::undefined()` in registers after releasing all `RefCell` borrows.
    ///
    /// Declines (`None`) exotics, primitive symbols, temporarily promoted
    /// `globalThis`, accessors, and missing properties on objects with
    /// non-trivial prototype chains so the full slow path handles them.
    #[inline]
    pub(crate) fn read_computed_string_prop_fast(&self, key: &crate::JsString) -> Option<Value> {
        const SYMBOL_PRIMITIVE_BIT: u16 = 1 << 7;
        const DECLINE_MASK: u16 = super::flags::TYPED_ARRAY
            | super::flags::GLOBAL_PROMOTED
            | SYMBOL_PRIMITIVE_BIT
            | super::flags::MODULE_NAMESPACE;
        const FAST_ORDINARY_MASK: u16 = DECLINE_MASK | super::flags::STRING_INDICES;
        debug_assert_eq!(
            self.is_symbol_primitive(),
            (self.0.flags.get() & SYMBOL_PRIMITIVE_BIT) != 0
        );
        let flags = self.0.flags.get();
        if (flags & FAST_ORDINARY_MASK) != 0 {
            if (flags & DECLINE_MASK) != 0 {
                return None;
            }
            if let Some(value) = self.read_string_wrapper_index_cold(key) {
                return Some(value);
            }
        }
        let store = self.0.properties.borrow();
        if !store.is_empty()
            && let Some(key_id) = key.property_key_id(store.domain())
        {
            match store.read_data_slot_by_id(key_id).0 {
                OwnDataPropertyRead::Data(value) => {
                    drop(store);
                    return Some(value);
                }
                OwnDataPropertyRead::NeedsSlowPath => return None,
                OwnDataPropertyRead::Missing => {}
            }
        }
        if self.has_string_data() || self.has_lazy_builtins() {
            return None;
        }
        match store.prototype_ref() {
            None => {
                drop(store);
                Some(Value::undefined())
            }
            Some(crate::Prototype::Object(_)) => read_computed_string_prop_proto_chain(store, key),
            Some(_) => None,
        }
    }

    /// Fast overwrite of an existing own writable data property on an ordinary
    /// non-global object, releasing the store borrow before dropping any
    /// displaced heap value. Declines (`false`) exotics, symbols, `globalThis`,
    /// String wrappers (`STRING_INDICES`), missing keys, accessors, and
    /// read-only properties so callers fall back to full computed-property
    /// semantics.
    #[inline]
    pub(crate) fn try_overwrite_ordinary_string_prop_fast(
        &self,
        key: &crate::JsString,
        value: &Value,
    ) -> bool {
        const SYMBOL_PRIMITIVE_BIT: u16 = 1 << 7;
        const DECLINE_MASK: u16 = super::flags::GLOBAL_OBJECT
            | super::flags::GLOBAL_PROMOTED
            | super::flags::ARRAY_PROTOTYPE
            | super::flags::TYPED_ARRAY
            | super::flags::MODULE_NAMESPACE
            | super::flags::STRING_INDICES
            | SYMBOL_PRIMITIVE_BIT;
        if (self.0.flags.get() & DECLINE_MASK) != 0 {
            return false;
        }
        let mut store = self.0.properties.borrow_mut();
        let Some(key_id) = key.property_key_id(store.domain()) else {
            return false;
        };
        let Some(slot) = store.writable_own_data_slot_by_id(key_id) else {
            return false;
        };
        store.prepare_guarded_write();
        let Some(target) = store.slot_value_mut(slot) else {
            return false;
        };
        let cloned = crate::bytecode::frame_bank::clone_value_fast(value);
        let is_heap = cloned.is_heap_value();
        let old = std::mem::replace(target, cloned);
        if is_heap && !self.0.flag(super::flags::GC_REGISTERED) {
            self.maybe_register_gc_heap_cold_in(value, store.domain());
        }
        if !old.is_heap_value() {
            std::mem::forget(old);
            return true;
        }
        drop(store);
        crate::bytecode::frame_bank::drop_heap_value_cold(old);
        true
    }
    pub(crate) fn own_data_slot(&self, key: &str) -> Option<usize> {
        const PRE_SPECIAL_MASK: u16 = super::flags::MODULE_NAMESPACE | super::flags::STRING_INDICES;
        if (self.0.flags.get() & PRE_SPECIAL_MASK) != 0 && self.decline_special_own_data_slot(key) {
            return None;
        }
        loop {
            let res = {
                let store = self.0.properties.borrow();
                store
                    .domain()
                    .find(key)
                    .and_then(|lease| store.data_slot(&lease).expect("own domain"))
            };
            if res.is_none()
                && self.0.flag(super::flags::LAZY_BUILTINS)
                && self.ensure_lazy_builtin_key_fast(key)
            {
                continue;
            }
            return res;
        }
    }

    #[cold]
    #[inline(never)]
    fn decline_special_own_data_slot(&self, key: &str) -> bool {
        self.0.flag(super::flags::MODULE_NAMESPACE) || self.virtual_index_property(key).is_some()
    }
    pub(crate) fn any_storage_data_slot(&self, key: &str) -> Option<usize> {
        self.own_data_slot(key)
    }
    #[cfg(test)]
    pub(crate) fn layout_data_slot(&self, key: &str) -> Option<(Rc<Layout>, usize)> {
        if self.0.flag(super::flags::LAZY_BUILTINS) {
            self.ensure_lazy_if_absent(key);
        }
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
        let mut store = self.0.properties.borrow_mut();
        let before_len = store.len();
        let result = write(&mut store);
        if !self.0.flag(super::flags::GC_REGISTERED) {
            self.maybe_register_gc_after_mut(&store, before_len);
        }
        result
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
    /// plus live `AtomDomain` identity, returning `Option<Value>` in a single
    /// register without requiring a stack `dst: &mut Value` slot.
    #[cfg_attr(debug_assertions, inline(never))]
    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn load_shared_slot_by_id(
        &self,
        domain: &AtomDomain,
        expected_id: u64,
        slot: usize,
    ) -> Option<Value> {
        let store = self.0.properties.borrow();
        if store.layout_id().get() != expected_id || !store.domain().ptr_eq(domain) {
            return None;
        }
        store.slot_value(slot).cloned()
    }

    /// Direct monomorphic own-data slot load guarded by `layout_id`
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
        let cloned = crate::bytecode::frame_bank::clone_value_fast(value);
        drop(store);
        crate::bytecode::frame_bank::store_slot(dst, cloned);
        true
    }

    /// Direct monomorphic own-data slot load guarded by `LayoutVersion`
    /// (covering dictionary ordinary objects in `get_slow_into`). Releases the
    /// `RefCell` borrow before dropping any overwritten value in `dst`.
    #[inline(always)]
    pub(crate) fn load_own_version_slot_into(
        &self,
        expected: &crate::value::layout::LayoutVersion,
        slot: usize,
        dst: &mut Value,
    ) -> bool {
        let store = self.0.properties.borrow();
        if !store.matches_own_version(expected) {
            return false;
        }
        let Some(value) = store.slot_value(slot) else {
            return false;
        };
        let cloned = crate::bytecode::frame_bank::clone_value_fast(value);
        drop(store);
        crate::bytecode::frame_bank::store_slot(dst, cloned);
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
        store.slot_value(slot).and_then(Value::as_number)
    }

    /// Zero-clone check that a monomorphic own-shared slot still holds an
    /// `ObjectRef` at `expected_addr` under `expected_id` and `domain`.
    #[inline(always)]
    pub(crate) fn shared_slot_matches_object_addr(
        &self,
        domain: &AtomDomain,
        expected_id: u64,
        slot: usize,
        expected_addr: usize,
    ) -> bool {
        let store = self.0.properties.borrow();
        if store.layout_id().get() != expected_id || !store.domain().ptr_eq(domain) {
            return false;
        }
        store
            .slot_value(slot)
            .and_then(Value::as_object)
            .is_some_and(|obj| obj.address() == expected_addr)
    }

    /// Zero-clone check for `eval_instanceof_without_env` walking up to 4
    /// ordinary `Prototype::Object` links from `self` without cloning any
    /// `ObjectRef`. Returns `None` on exotics, non-`Object` prototypes, or
    /// chains deeper than 4 hops so the caller falls back to the general loop.
    #[inline]
    pub(crate) fn has_object_prototype_in_short_chain(&self, target_addr: usize) -> Option<bool> {
        const SYMBOL_PRIMITIVE_BIT: u16 = 1 << 7;
        const BLOCK_MASK: u16 =
            super::flags::MODULE_NAMESPACE | super::flags::TYPED_ARRAY | SYMBOL_PRIMITIVE_BIT;
        if (self.0.flags.get() & (super::flags::MODULE_NAMESPACE | super::flags::TYPED_ARRAY)) != 0
        {
            return None;
        }
        let s0 = self.0.properties.try_borrow().ok()?;
        let p1 = match s0.prototype_ref() {
            None => return Some(false),
            Some(crate::Prototype::Object(p)) => p,
            Some(_) => return None,
        };
        if (p1.0.flags.get() & BLOCK_MASK) != 0 {
            return None;
        }
        if p1.address() == target_addr {
            return Some(true);
        }
        let s1 = p1.0.properties.try_borrow().ok()?;
        let p2 = match s1.prototype_ref() {
            None => return Some(false),
            Some(crate::Prototype::Object(p)) => p,
            Some(_) => return None,
        };
        if (p2.0.flags.get() & BLOCK_MASK) != 0 {
            return None;
        }
        if p2.address() == target_addr {
            return Some(true);
        }
        let s2 = p2.0.properties.try_borrow().ok()?;
        let p3 = match s2.prototype_ref() {
            None => return Some(false),
            Some(crate::Prototype::Object(p)) => p,
            Some(_) => return None,
        };
        if (p3.0.flags.get() & BLOCK_MASK) != 0 {
            return None;
        }
        if p3.address() == target_addr {
            return Some(true);
        }
        let s3 = p3.0.properties.try_borrow().ok()?;
        let p4 = match s3.prototype_ref() {
            None => return Some(false),
            Some(crate::Prototype::Object(p)) => p,
            Some(_) => return None,
        };
        if (p4.0.flags.get() & BLOCK_MASK) != 0 {
            return None;
        }
        if p4.address() == target_addr {
            return Some(true);
        }
        let s4 = p4.0.properties.try_borrow().ok()?;
        match s4.prototype_ref() {
            None => Some(false),
            Some(_) => None,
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
            let cloned = crate::bytecode::frame_bank::clone_value_fast(value);
            drop(store);
            crate::bytecode::frame_bank::store_slot(dst, cloned);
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
            let slot = (raw & POLY_SLOT_MASK) as usize;
            let target = store.slot_value_mut(slot)?;
            let is_heap = value.is_heap_value();
            let cloned = crate::bytecode::frame_bank::clone_value_fast(value);
            let old = std::mem::replace(target, cloned);
            drop(store);
            if is_heap && !self.0.flag(super::flags::GC_REGISTERED) {
                self.maybe_register_gc_value_cold(value);
            }
            if !old.is_heap_value() {
                std::mem::forget(old);
                return Some(crate::value::OwnDataPropertyWrite::Written);
            }
            crate::bytecode::frame_bank::drop_heap_value_cold(old);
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
        let slot = (raw & POLY_SLOT_MASK) as usize;
        let Some(target) = store.slot_value_mut(slot) else {
            return Err(value);
        };
        let is_heap = value.is_heap_value();
        let old = std::mem::replace(target, value);
        drop(store);
        if is_heap && !self.0.flag(super::flags::GC_REGISTERED) {
            self.maybe_register_gc_slot_cold(slot);
        }
        if !old.is_heap_value() {
            std::mem::forget(old);
            return Ok(());
        }
        crate::bytecode::frame_bank::drop_heap_value_cold(old);
        Ok(())
    }

    /// Direct monomorphic own-shared writable slot overwrite moving `value`
    /// without closure indirection or holding `RefMut` across `drop_heap_value_cold(old)`.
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
        let is_heap = value.is_heap_value();
        let old = std::mem::replace(target, value);
        drop(store);
        if is_heap && !self.0.flag(super::flags::GC_REGISTERED) {
            self.maybe_register_gc_slot_cold(slot);
        }
        if !old.is_heap_value() {
            std::mem::forget(old);
            return Ok(());
        }
        crate::bytecode::frame_bank::drop_heap_value_cold(old);
        Ok(())
    }

    /// Direct monomorphic own-shared writable slot overwrite from `&Value`,
    /// avoiding `Value::clone` on miss or drop glue on primitive overwrites.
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
        let is_heap = value.is_heap_value();
        let cloned = crate::bytecode::frame_bank::clone_value_fast(value);
        let old = std::mem::replace(target, cloned);
        drop(store);
        if is_heap && !self.0.flag(super::flags::GC_REGISTERED) {
            self.maybe_register_gc_value_cold(value);
        }
        if !old.is_heap_value() {
            std::mem::forget(old);
            return true;
        }
        crate::bytecode::frame_bank::drop_heap_value_cold(old);
        true
    }

    /// Direct monomorphic own-shared numeric slot overwrite keyed by `LayoutId`
    /// plus `AtomDomain` identity, avoiding `Value::clone` and drop glue.
    #[inline(always)]
    pub(crate) fn write_shared_number_by_id(
        &self,
        domain: &AtomDomain,
        expected_id: u64,
        slot: usize,
        number: f64,
    ) -> bool {
        let mut store = self.0.properties.borrow_mut();
        if store.layout_id().get() != expected_id || !store.domain().ptr_eq(domain) {
            return false;
        }
        store.overwrite_guarded_number(slot, number)
    }
}

impl ObjectRef {
    /// Single-bitmask check equivalent to `self.named_kind() == Some(0)`.
    #[inline(always)]
    pub(crate) fn is_ordinary_named(&self) -> bool {
        const SYMBOL_PRIMITIVE_BIT: u16 = 1 << 7;
        const NON_ORDINARY_NAMED_MASK: u16 = super::flags::ARRAY_PROTOTYPE
            | super::flags::TYPED_ARRAY
            | super::flags::MODULE_NAMESPACE
            | super::flags::STRING_INDICES
            | SYMBOL_PRIMITIVE_BIT
            | super::flags::GLOBAL_PROMOTED
            | super::flags::LAZY_BUILTINS;
        let res = (self.0.flags.get() & NON_ORDINARY_NAMED_MASK) == 0;
        debug_assert_eq!(res, self.named_kind() == Some(0));
        res
    }

    /// Single-bitmask check equivalent to `matches!(self.named_kind(), Some(0 | 3))`
    /// (ordinary object or `String` wrapper/prototype; safe for read-only `MegaTable`
    /// lookups because `record_mega_resolution` only admits non-index, non-`"length"`
    /// keys for `named_kind() == Some(3)`).
    #[inline(always)]
    pub(crate) fn is_ordinary_or_string_wrapper_named(&self) -> bool {
        const SYMBOL_PRIMITIVE_BIT: u16 = 1 << 7;
        const NON_MEGA_READ_MASK: u16 = super::flags::ARRAY_PROTOTYPE
            | super::flags::TYPED_ARRAY
            | super::flags::MODULE_NAMESPACE
            | SYMBOL_PRIMITIVE_BIT
            | super::flags::GLOBAL_PROMOTED
            | super::flags::LAZY_BUILTINS;
        let res = (self.0.flags.get() & NON_MEGA_READ_MASK) == 0;
        debug_assert_eq!(res, matches!(self.named_kind(), Some(0 | 3)));
        res
    }

    /// True when this object has ordinary named storage suitable for
    /// `GlobalBindingCache` and promoted-global slot access (ignoring
    /// `LAZY_BUILTINS` because those paths operate only on already-resolved
    /// own slots and invalidate automatically when lazy realization changes
    /// `globalThis`'s layout).
    #[inline(always)]
    pub(crate) fn is_ordinary_global_storage(&self) -> bool {
        const SYMBOL_PRIMITIVE_BIT: u16 = 1 << 7;
        const NON_ORDINARY_GLOBAL_MASK: u16 = super::flags::ARRAY_PROTOTYPE
            | super::flags::TYPED_ARRAY
            | super::flags::MODULE_NAMESPACE
            | super::flags::STRING_INDICES
            | SYMBOL_PRIMITIVE_BIT
            | super::flags::GLOBAL_PROMOTED;
        (self.0.flags.get() & NON_ORDINARY_GLOBAL_MASK) == 0
    }

    #[inline(always)]
    pub(crate) fn named_kind(&self) -> Option<u8> {
        if self.is_module_namespace_exotic()
            || self.is_symbol_primitive()
            || self.is_global_promoted()
            || self.has_lazy_builtins()
        {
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

    /// Returns this object's published shared `LayoutId` iff it is a plain
    /// ordinary object with a shared layout, not currently promoted, and never
    /// used as a tracked prototype chain holder (`!has_prototype_mode()`).
    pub(crate) fn promotable_global_layout_id(&self) -> Option<u64> {
        if !self.is_ordinary_global_storage() {
            return None;
        }
        let store = self.0.properties.borrow();
        if store.is_dictionary() || store.has_prototype_mode() {
            return None;
        }
        let id = store.layout_id().get();
        (id != 0).then_some(id)
    }

    /// Probes an own writable data property slot on this object by UTF-8 name.
    pub(crate) fn probe_writable_own_data_slot(&self, name: &str) -> Option<u32> {
        let store = self.0.properties.borrow();
        let key = store.domain().find(name)?;
        match store.probe_slot(&key) {
            crate::value::named::Probe::Data {
                slot,
                writable: true,
            } => Some(slot),
            _ => None,
        }
    }

    /// Probes an own writable data property slot on this object by UTF-8 name,
    /// also returning whether its current value is a `Number`.
    pub(crate) fn probe_writable_own_data_slot_and_is_number(
        &self,
        name: &str,
    ) -> Option<(u32, bool)> {
        let store = self.0.properties.borrow();
        let key = store.domain().find(name)?;
        match store.probe_slot(&key) {
            crate::value::named::Probe::Data {
                slot,
                writable: true,
            } => Some((slot, store.load_guarded_number(slot as usize).is_some())),
            _ => None,
        }
    }

    /// Loads promoted own data slots into `regs` (and optional extra numeric
    /// global slots into `extra_slots`) under a single `RefCell` borrow after
    /// verifying `expected_layout_id` and `!has_prototype_mode()`.
    pub(crate) fn load_promoted_slots(
        &self,
        expected_layout_id: u64,
        pairs: &[(u16, u32)],
        extra_slots: &[crate::bytecode::PromotedExtraSlot],
        extra_values: &[std::cell::Cell<u64>],
        regs: &mut [Value],
    ) -> bool {
        if !self.is_ordinary_global_storage() {
            return false;
        }
        // `RegOp::NewArray` runs inside unchecked `PROMOTED_GLOBALS` segments
        // without exiting, so realize `Array` before locking `globalThis`'s
        // layout for promotion.
        if self.has_lazy_builtins() && self.ensure_lazy_array_for_promotion() {
            return false;
        }
        let store = self.0.properties.borrow();
        if store.layout_id().get() != expected_layout_id
            || store.is_dictionary()
            || store.has_prototype_mode()
        {
            return false;
        }
        for (slot, val_bits) in extra_slots.iter().zip(extra_values) {
            let Some(n) = store.load_guarded_number(slot.prop_slot as usize) else {
                return false;
            };
            val_bits.set(n.to_bits());
        }
        for &(local_slot, prop_slot) in pairs {
            let Some(val) = store.load_guarded_data(prop_slot as usize) else {
                return false;
            };
            crate::bytecode::frame_bank::store_slot(&mut regs[local_slot as usize], val);
        }
        true
    }

    /// Flushes promoted register values (and optional extra numeric global
    /// slots) back into this object's own writable data slots and corresponding
    /// `ObjectStorage` realm `BindingCell`s under a single `RefCell` mutable
    /// borrow, clearing each register slot to `Value::undefined()`.
    pub(crate) fn flush_promoted_slots(
        &self,
        expected_layout_id: u64,
        pairs: &[(u16, u32)],
        extra_slots: &[crate::bytecode::PromotedExtraSlot],
        extra_values: &[std::cell::Cell<u64>],
        regs: &mut [Value],
        upvalues: Option<&[Option<crate::binding::BindingCell>]>,
    ) {
        let mut dropped_old: Option<Vec<Value>> = None;
        let mut cell_updates: Option<Vec<(usize, Value)>> = None;
        {
            let mut store = self.0.properties.borrow_mut();
            debug_assert_eq!(
                store.layout_id().get(),
                expected_layout_id,
                "promoted globalThis layout must remain invariant during segment"
            );
            for (slot, val_bits) in extra_slots.iter().zip(extra_values) {
                let n = f64::from_bits(val_bits.get());
                let ok = store.overwrite_guarded_number(slot.prop_slot as usize, n);
                debug_assert!(ok, "promoted extra global slot must exist");
                if let Some(cell) = slot.cell.as_ref() {
                    cell.publish_object_number_unchecked(n);
                }
            }
            for &(local_slot, prop_slot) in pairs {
                let lslot = local_slot as usize;
                let pslot = prop_slot as usize;
                let val = std::mem::replace(&mut regs[lslot], Value::undefined());
                if let Some(n) = val.as_number() {
                    let ok = store.overwrite_guarded_number(pslot, n);
                    debug_assert!(ok, "promoted global slot must exist");
                    if let Some(cell) = upvalues.and_then(|u| u.get(lslot)).and_then(Option::as_ref)
                    {
                        cell.publish_object_number_unchecked(n);
                    }
                } else {
                    if upvalues
                        .and_then(|u| u.get(lslot))
                        .and_then(Option::as_ref)
                        .is_some()
                    {
                        cell_updates
                            .get_or_insert_with(Vec::new)
                            .push((lslot, crate::bytecode::frame_bank::clone_value_fast(&val)));
                    }
                    store.prepare_guarded_write();
                    self.maybe_register_gc_value_in(&val, store.domain());
                    if let Some(target) = store.slot_value_mut(pslot) {
                        let old = std::mem::replace(target, val);
                        if old.is_primitive() {
                            std::mem::forget(old);
                        } else {
                            dropped_old.get_or_insert_with(Vec::new).push(old);
                        }
                    } else {
                        debug_assert!(false, "promoted global slot must exist");
                        dropped_old.get_or_insert_with(Vec::new).push(val);
                    }
                }
            }
        }
        if let Some(updates) = cell_updates {
            for (lslot, val) in updates {
                if let Some(cell) = upvalues.and_then(|u| u.get(lslot)).and_then(Option::as_ref) {
                    cell.publish_object_value(val);
                }
            }
        }
        drop(dropped_old);
    }
}

#[inline(never)]
fn read_computed_string_prop_proto_chain(
    store: std::cell::Ref<'_, super::super::layout::NamedStore>,
    key: &crate::JsString,
) -> Option<Value> {
    const PROTO_BLOCK_MASK: u16 = super::flags::TYPED_ARRAY
        | super::flags::GLOBAL_PROMOTED
        | super::flags::MODULE_NAMESPACE
        | super::flags::STRING_INDICES;
    let Some(crate::Prototype::Object(proto)) = store.prototype_ref() else {
        unreachable!("caller matched Prototype::Object");
    };
    debug_assert!(!proto.has_lazy_builtins());
    if (proto.0.flags.get() & PROTO_BLOCK_MASK) != 0 || proto.has_string_data() {
        return None;
    }
    let Ok(proto_store) = proto.0.properties.try_borrow() else {
        return None;
    };
    if !proto_store.is_empty()
        && let Some(key_id) = key.property_key_id(proto_store.domain())
    {
        match proto_store.read_data_slot_by_id(key_id).0 {
            OwnDataPropertyRead::Data(value) => {
                drop(proto_store);
                drop(store);
                return Some(value);
            }
            OwnDataPropertyRead::NeedsSlowPath => return None,
            OwnDataPropertyRead::Missing => {}
        }
    }
    let next = match proto_store.prototype_ref() {
        None => {
            drop(proto_store);
            drop(store);
            return Some(Value::undefined());
        }
        Some(crate::Prototype::Object(next_proto)) => next_proto.clone(),
        Some(_) => return None,
    };
    drop(proto_store);
    drop(store);
    read_computed_string_prop_deep_chain(next, key)
}

#[cold]
#[inline(never)]
fn read_computed_string_prop_deep_chain(
    mut cur: ObjectRef,
    key: &crate::JsString,
) -> Option<Value> {
    const PROTO_BLOCK_MASK: u16 = super::flags::TYPED_ARRAY
        | super::flags::GLOBAL_PROMOTED
        | super::flags::MODULE_NAMESPACE
        | super::flags::STRING_INDICES;
    for _ in 0..7 {
        debug_assert!(!cur.has_lazy_builtins());
        if (cur.0.flags.get() & PROTO_BLOCK_MASK) != 0 || cur.has_string_data() {
            return None;
        }
        let Ok(cur_store) = cur.0.properties.try_borrow() else {
            return None;
        };
        if !cur_store.is_empty()
            && let Some(key_id) = key.property_key_id(cur_store.domain())
        {
            match cur_store.read_data_slot_by_id(key_id).0 {
                OwnDataPropertyRead::Data(value) => {
                    drop(cur_store);
                    return Some(value);
                }
                OwnDataPropertyRead::NeedsSlowPath => return None,
                OwnDataPropertyRead::Missing => {}
            }
        }
        let next = match cur_store.prototype_ref() {
            None => {
                drop(cur_store);
                return Some(Value::undefined());
            }
            Some(crate::Prototype::Object(next_proto)) => next_proto.clone(),
            Some(_) => return None,
        };
        drop(cur_store);
        cur = next;
    }
    None
}
