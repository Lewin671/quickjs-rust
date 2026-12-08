//! Pure own-slot probes and live data-slot access. Shared guards own a layout
//! or key lease, so recycling a numeric KeyId cannot validate a stale slot.
//!
//! All property-store accesses go through [`FastStoreCell`], which enforces
//! drop-outside-borrow at the API level and keeps flat-header `fast_layout_id`
//! and `fast_domain` coherent with `NamedStore`.
use super::{MutStore, ObjectRef, OwnDataPropertyRead};
use crate::Value;
use crate::property::atom::AtomDomain;
#[cfg(test)]
use crate::value::layout::Layout;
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
        self.0.properties.with_ref(|s| s.own_data_read(key))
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
        self.0.properties.with_ref(|store| {
            let Some(key) = key.property_key_lease(store.domain()) else {
                return OwnDataPropertyRead::Missing;
            };
            store.read_data_slot(&key).0
        })
    }
    pub(crate) fn own_data_slot(&self, key: &str) -> Option<usize> {
        if self.0.flag(super::flags::MODULE_NAMESPACE) || self.virtual_index_property(key).is_some()
        {
            return None;
        }
        self.0.properties.with_ref(|store| {
            store
                .data_slot(&store.domain().find(key)?)
                .expect("own domain")
        })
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
        self.0.properties.with_ref(|store| {
            let slot = store
                .data_slot(&store.domain().find(key)?)
                .expect("own domain")?;
            // A dictionary is private and versioned; it must never enter the
            // immutable shared-layout arm without its edit version.
            (!store.is_dictionary()).then(|| (store.layout().clone(), slot))
        })
    }
    #[cfg(test)]
    pub(crate) fn layout_data_slot_value(&self, layout: &Rc<Layout>, slot: usize) -> Option<Value> {
        if self.0.flag(super::flags::MODULE_NAMESPACE) {
            return None;
        }
        self.0.properties.with_ref(|store| {
            (Rc::ptr_eq(store.layout(), layout) && !store.is_dictionary())
                .then(|| store.load_data(slot))
                .flatten()
        })
    }
}

impl ObjectRef {
    pub(crate) fn layout_matches(&self, version: &crate::value::layout::LayoutVersion) -> bool {
        self.0.properties.with_ref(|s| s.matches_version(version))
    }
    #[inline(always)]
    pub(crate) fn with_named<R>(
        &self,
        read: impl FnOnce(&super::super::layout::NamedStore) -> R,
    ) -> R {
        self.0.properties.with_ref(read)
    }
    #[inline(always)]
    pub(crate) fn with_named_mut_store<R>(&self, write: impl FnOnce(&mut MutStore<'_>) -> R) -> R {
        self.0.properties.with_mut(write)
    }
    #[inline(always)]
    pub(crate) fn materialize_layout(&self) {
        self.0.properties.with_mut(|m| m.materialize_layout());
    }
    pub(crate) fn enter_prototype_mode_local(
        &self,
    ) -> (
        Rc<crate::value::layout::PrototypeState>,
        Option<super::Prototype>,
    ) {
        self.0
            .properties
            .with_mut(|m| (m.prototype_mode(), m.prototype()))
    }

    /// Acquires a prototype-chain dependency token strictly outside any
    /// `FastStoreCell` borrow (`prototype_slot()` clones the head prototype
    /// and releases the borrow before `enter_prototype_mode()` runs).
    pub(crate) fn chain_dependency(&self) -> Option<crate::value::layout::StructuralDependency> {
        self.prototype_slot()?.enter_prototype_mode()?.token()
    }

    /// Fast check for monomorphic prototype-constant ICs: verifies this
    /// ordinary object's published shared `LayoutId` within `domain`, which
    /// implies its exact `[[Prototype]]` and own-property shape.
    #[inline(always)]
    pub(crate) fn matches_shared_layout_id(&self, domain: &AtomDomain, expected_id: u64) -> bool {
        self.0
            .properties
            .matches_shared_layout_id(domain, expected_id)
    }

    /// Direct monomorphic own-shared slot load keyed by flat-header
    /// `fast_layout_id` + `fast_domain`.
    #[cfg_attr(debug_assertions, inline(never))]
    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn load_shared_slot_by_id_into(
        &self,
        domain: &AtomDomain,
        expected_id: u64,
        slot: usize,
        dst: &mut Value,
    ) -> bool {
        self.0
            .properties
            .load_shared_slot_by_id_into(domain, expected_id, slot, dst)
    }

    /// Direct monomorphic own-data slot load guarded by `LayoutVersion`
    /// (covering dictionary ordinary objects in `get_slow_into`).
    #[inline(always)]
    pub(crate) fn load_own_version_slot_into(
        &self,
        expected: &crate::value::layout::LayoutVersion,
        slot: usize,
        dst: &mut Value,
    ) -> bool {
        self.0
            .properties
            .load_own_version_slot_into(expected, slot, dst)
    }

    /// Direct monomorphic own-shared numeric slot load keyed by flat-header
    /// `fast_layout_id` + `fast_domain`.
    #[inline(always)]
    pub(crate) fn load_shared_number_by_id(
        &self,
        domain: &AtomDomain,
        expected_id: u64,
        slot: usize,
    ) -> Option<f64> {
        self.0
            .properties
            .load_shared_number_by_id(domain, expected_id, slot)
    }

    /// Direct 4-way polymorphic shared lookup matching never-reused `LayoutId`s
    /// against flat-header `fast_layout_id` + `fast_domain`.
    #[inline(always)]
    pub(crate) fn load_poly_shared_by_id_into(
        &self,
        domain: &AtomDomain,
        layout_ids: &[u64; 4],
        slots: &[u32; 4],
        dst: &mut Value,
    ) -> PolySharedMatch {
        self.0
            .properties
            .load_poly_shared_by_id_into(domain, layout_ids, slots, dst)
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
        self.0
            .properties
            .write_poly_shared_slot_by_id_ref(domain, layout_ids, slots, value)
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
        self.0
            .properties
            .write_poly_shared_slot_by_id_owned(domain, layout_ids, slots, value)
    }

    /// Direct monomorphic own-shared writable slot overwrite moving `value`.
    #[inline(always)]
    pub(crate) fn write_shared_slot_by_id_owned(
        &self,
        domain: &AtomDomain,
        expected_id: u64,
        slot: usize,
        value: Value,
    ) -> Result<(), Value> {
        self.0
            .properties
            .write_shared_slot_by_id_owned(domain, expected_id, slot, value)
    }

    /// Direct monomorphic own-shared writable slot overwrite from `&Value`.
    #[inline(always)]
    pub(crate) fn write_shared_slot_by_id_ref(
        &self,
        domain: &AtomDomain,
        expected_id: u64,
        slot: usize,
        value: &Value,
    ) -> bool {
        self.0
            .properties
            .write_shared_slot_by_id_ref(domain, expected_id, slot, value)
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
