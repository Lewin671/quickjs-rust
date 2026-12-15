//! Lazily allocated, strictly bounded megamorphic named-property cache owned
//! per [`AtomDomain`].
//!
//! # Invariants
//! - Keyed strictly by `(LayoutId, epoch, KeyId[, key_recycle_gen])` within one
//!   [`AtomDomain`] — **never** by raw `Rc` address.
//! - `LayoutId` is strictly monotonic and never reused within its domain;
//!   `epoch` is `0` for published immutable shared layouts and `>= 1` (bumped
//!   on every structural edit, with fresh `LayoutId` on rollover/dissociation)
//!   for dictionary layouts.
//! - Only ordinary objects (`is_ordinary_named()`) with published layouts
//!   belonging to this domain are admitted or matched.
//! - Never admits accessors, virtual properties, exotics, Proxies, or outcomes
//!   over untrackable prototype chains (`chain_dependency().is_none()`).
//! - Pins NO JS object, key lease, or layout: entries carry only numeric IDs,
//!   a `StructuralDependency` (`Rc<Cell<bool>>`), and weak-only [`Constant`]s.
//! - Hot entry metadata (`layout_id`, `epoch`, `key_id`, `slot_and_kind`) lives
//!   in `Cell`-backed 24-byte slots with zero `RefCell` borrowing on `OwnData`
//!   hits and misses; prototype-chain metadata (`Missing` / `InheritedConstant`)
//!   lives in a lazily allocated `chains` side table.
//! - Every `RefCell` borrow (`ObjectData::properties` and `chains`) is released
//!   **before** writing `dst`, so `drop_heap_value_cold(old)` never runs under
//!   any borrow.

use std::cell::{Cell, OnceCell, RefCell};

use crate::bytecode::named_property_cache::Constant;
use crate::property::atom::{AtomDomain, KeyId, LayoutId};
use crate::value::layout::StructuralDependency;
use crate::{ObjectRef, Value};

/// Fixed direct-mapped table capacity per `AtomDomain` (power of two).
pub(crate) const MEGA_TABLE_LEN: usize = 1024;

const MEGA_KIND_SHIFT: u32 = 30;
const MEGA_WRITABLE_BIT: u32 = 1 << 29;
const MEGA_SLOT_MASK: u32 = (1 << 29) - 1;
const MEGA_KIND_OWN_DATA: u32 = 1;
const MEGA_KIND_MISSING: u32 = 2;
const MEGA_KIND_INHERITED_CONSTANT: u32 = 3;
const MEGA_OWN_WRITABLE_TAG: u32 = (MEGA_KIND_OWN_DATA << MEGA_KIND_SHIFT) | MEGA_WRITABLE_BIT;
const _: () = assert!(crate::value::layout::MAX_LAYOUT_SLOT <= MEGA_SLOT_MASK);

#[derive(Default)]
struct MegaHotEntry {
    layout_id: Cell<u64>,
    epoch: Cell<u64>,
    key_id: Cell<u32>,
    /// Top 2 bits = kind (`0 = Empty`, `1 = OwnData`, `2 = Missing`,
    /// `3 = InheritedConstant`); bit 29 = `MEGA_WRITABLE_BIT` (ordinary
    /// non-global writable own data); low 29 bits = own-data slot index.
    slot_and_kind: Cell<u32>,
}

const _: () = assert!(std::mem::size_of::<MegaHotEntry>() == 24);

#[derive(Default)]
struct MegaChainEntry {
    key_recycle_gen: u32,
    validity: Option<StructuralDependency>,
    constant: Option<Constant>,
}

pub(crate) struct MegaTable {
    hot: [MegaHotEntry; MEGA_TABLE_LEN],
    chains: OnceCell<RefCell<Box<[MegaChainEntry; MEGA_TABLE_LEN]>>>,
}

impl Default for MegaTable {
    fn default() -> Self {
        Self {
            hot: std::array::from_fn(|_| MegaHotEntry::default()),
            chains: OnceCell::new(),
        }
    }
}

#[inline(always)]
fn mega_index(layout_id: u64, key_id: u32) -> usize {
    let h = layout_id.wrapping_mul(0x9e37_79b9_7f4a_7c15)
        ^ u64::from(key_id).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    ((h ^ (h >> 32)) >> 54) as usize
}

/// Outcome admitted into [`MegaTable`]; strictly excludes accessors, virtuals,
/// exotics, proxies, and untrackable prototype chains.
pub(crate) enum MegaAdmission {
    OwnData {
        slot: u32,
        writable: bool,
    },
    Missing {
        validity: Option<StructuralDependency>,
    },
    InheritedConstant {
        validity: StructuralDependency,
        constant: Constant,
    },
}

impl MegaTable {
    pub(crate) fn insert(
        &self,
        layout_id: LayoutId,
        epoch: u64,
        key_id: KeyId,
        key_recycle_gen: u32,
        admission: MegaAdmission,
    ) {
        let lid = layout_id.get();
        let kid = key_id.get();
        let idx = mega_index(lid, kid);
        let entry = &self.hot[idx];
        let prev_packed = entry.slot_and_kind.get();
        let prev_kind = prev_packed >> MEGA_KIND_SHIFT;
        if prev_packed != 0
            && (entry.layout_id.get() != lid
                || entry.epoch.get() != epoch
                || entry.key_id.get() != kid)
        {
            crate::diagnostics::count!(ic_mega_insert_evictions);
        }
        entry.slot_and_kind.set(0);
        match admission {
            MegaAdmission::OwnData { slot, writable } => {
                debug_assert!(slot <= MEGA_SLOT_MASK);
                if prev_kind >= MEGA_KIND_MISSING
                    && let Some(chains) = self.chains.get()
                    && let Ok(mut chains) = chains.try_borrow_mut()
                {
                    chains[idx] = MegaChainEntry::default();
                }
                entry.layout_id.set(lid);
                entry.epoch.set(epoch);
                entry.key_id.set(kid);
                let packed = (MEGA_KIND_OWN_DATA << MEGA_KIND_SHIFT)
                    | if writable { MEGA_WRITABLE_BIT } else { 0 }
                    | (slot & MEGA_SLOT_MASK);
                entry.slot_and_kind.set(packed);
            }
            MegaAdmission::Missing { validity } => {
                let chains = self.chains.get_or_init(|| {
                    RefCell::new(Box::new(std::array::from_fn(|_| MegaChainEntry::default())))
                });
                if let Ok(mut chains) = chains.try_borrow_mut() {
                    chains[idx] = MegaChainEntry {
                        key_recycle_gen,
                        validity,
                        constant: None,
                    };
                    entry.layout_id.set(lid);
                    entry.epoch.set(epoch);
                    entry.key_id.set(kid);
                    entry
                        .slot_and_kind
                        .set(MEGA_KIND_MISSING << MEGA_KIND_SHIFT);
                }
            }
            MegaAdmission::InheritedConstant { validity, constant } => {
                let chains = self.chains.get_or_init(|| {
                    RefCell::new(Box::new(std::array::from_fn(|_| MegaChainEntry::default())))
                });
                if let Ok(mut chains) = chains.try_borrow_mut() {
                    chains[idx] = MegaChainEntry {
                        key_recycle_gen,
                        validity: Some(validity),
                        constant: Some(constant),
                    };
                    entry.layout_id.set(lid);
                    entry.epoch.set(epoch);
                    entry.key_id.set(kid);
                    entry
                        .slot_and_kind
                        .set(MEGA_KIND_INHERITED_CONSTANT << MEGA_KIND_SHIFT);
                }
            }
        }
    }

    /// Probes the table under a single `NamedStore` borrow on `object` (zero
    /// `RefCell` borrow on `MegaTable` for own-data hits and misses) and writes
    /// the hit directly into `dst` after releasing all borrows.
    #[inline]
    pub(crate) fn probe_into(
        &self,
        domain: &AtomDomain,
        object: &ObjectRef,
        key_id: u32,
        dst: &mut Value,
    ) -> bool {
        enum ProbeStep {
            Miss,
            OwnValue(Value),
            CheckMissing(usize),
            CheckInherited(usize),
        }
        let step = object.with_named(|store| {
            if !store.domain().ptr_eq(domain) || !store.is_published() {
                crate::diagnostics::count!(ic_mega_misses_invalid);
                return ProbeStep::Miss;
            }
            let layout_id = store.layout_id().get();
            let idx = mega_index(layout_id, key_id);
            let entry = &self.hot[idx];
            let packed = entry.slot_and_kind.get();
            if packed == 0 {
                crate::diagnostics::count!(ic_mega_misses_empty);
                return ProbeStep::Miss;
            }
            if entry.layout_id.get() != layout_id
                || entry.key_id.get() != key_id
                || entry.epoch.get() != store.mega_epoch()
            {
                crate::diagnostics::count!(ic_mega_misses_conflict);
                return ProbeStep::Miss;
            }
            match packed >> MEGA_KIND_SHIFT {
                MEGA_KIND_OWN_DATA => {
                    let slot = (packed & MEGA_SLOT_MASK) as usize;
                    if let Some(value) = store.slot_value(slot) {
                        ProbeStep::OwnValue(crate::bytecode::frame_bank::clone_value_fast(value))
                    } else {
                        crate::diagnostics::count!(ic_mega_misses_invalid);
                        ProbeStep::Miss
                    }
                }
                MEGA_KIND_MISSING => ProbeStep::CheckMissing(idx),
                MEGA_KIND_INHERITED_CONSTANT => ProbeStep::CheckInherited(idx),
                _ => ProbeStep::Miss,
            }
        });
        match step {
            ProbeStep::OwnValue(value) => {
                crate::diagnostics::count!(ic_mega_hits);
                crate::bytecode::frame_bank::store_slot(dst, value);
                true
            }
            ProbeStep::CheckMissing(idx) => self.probe_missing_into_cold(domain, idx, dst),
            ProbeStep::CheckInherited(idx) => self.probe_inherited_into_cold(domain, idx, dst),
            ProbeStep::Miss => false,
        }
    }

    #[cold]
    #[inline(never)]
    fn probe_missing_into_cold(&self, domain: &AtomDomain, idx: usize, dst: &mut Value) -> bool {
        let Some(chains) = self.chains.get() else {
            crate::diagnostics::count!(ic_mega_misses_invalid);
            return false;
        };
        let valid = {
            let Ok(chains) = chains.try_borrow() else {
                crate::diagnostics::count!(ic_mega_misses_invalid);
                return false;
            };
            let chain = &chains[idx];
            chain.key_recycle_gen == domain.key_recycle_gen()
                && chain
                    .validity
                    .as_ref()
                    .is_none_or(StructuralDependency::is_valid)
        };
        if !valid {
            crate::diagnostics::count!(ic_mega_misses_invalid);
            return false;
        }
        crate::diagnostics::count!(ic_mega_hits);
        crate::bytecode::frame_bank::clear_slot(dst);
        true
    }

    #[cold]
    #[inline(never)]
    fn probe_inherited_into_cold(&self, domain: &AtomDomain, idx: usize, dst: &mut Value) -> bool {
        let Some(chains) = self.chains.get() else {
            crate::diagnostics::count!(ic_mega_misses_invalid);
            return false;
        };
        let value = {
            let Ok(chains) = chains.try_borrow() else {
                crate::diagnostics::count!(ic_mega_misses_invalid);
                return false;
            };
            let chain = &chains[idx];
            if chain.key_recycle_gen != domain.key_recycle_gen()
                || !chain
                    .validity
                    .as_ref()
                    .is_some_and(StructuralDependency::is_valid)
            {
                crate::diagnostics::count!(ic_mega_misses_invalid);
                return false;
            }
            match chain.constant.as_ref().and_then(Constant::data) {
                Some(v) => v,
                None => {
                    crate::diagnostics::count!(ic_mega_misses_invalid);
                    return false;
                }
            }
        };
        crate::diagnostics::count!(ic_mega_hits);
        crate::bytecode::frame_bank::store_slot(dst, value);
        true
    }

    /// Megamorphic own-writable-data overwrite from `&Value` under a single
    /// `NamedStore` mutable borrow (zero `RefCell` borrow on `MegaTable`),
    /// dropping any displaced heap value only after releasing the store borrow.
    #[inline]
    pub(crate) fn write_shared_into(
        &self,
        domain: &AtomDomain,
        object: &ObjectRef,
        key_id: u32,
        value: &Value,
    ) -> bool {
        let mut wrote = false;
        let mut dropped = None;
        object.with_named_mut(|store| {
            if !store.domain().ptr_eq(domain) || !store.is_published() {
                crate::diagnostics::count!(ic_mega_misses_invalid);
                return;
            }
            let layout_id = store.layout_id().get();
            let idx = mega_index(layout_id, key_id);
            let entry = &self.hot[idx];
            let packed = entry.slot_and_kind.get();
            if packed == 0 {
                crate::diagnostics::count!(ic_mega_misses_empty);
                return;
            }
            if entry.layout_id.get() != layout_id
                || entry.key_id.get() != key_id
                || entry.epoch.get() != store.mega_epoch()
            {
                crate::diagnostics::count!(ic_mega_misses_conflict);
                return;
            }
            if (packed & !MEGA_SLOT_MASK) != MEGA_OWN_WRITABLE_TAG {
                crate::diagnostics::count!(ic_mega_misses_invalid);
                return;
            }
            let slot = (packed & MEGA_SLOT_MASK) as usize;
            store.prepare_guarded_write();
            let Some(target) = store.slot_value_mut(slot) else {
                crate::diagnostics::count!(ic_mega_misses_invalid);
                return;
            };
            let cloned = crate::bytecode::frame_bank::clone_value_fast(value);
            let old = std::mem::replace(target, cloned);
            if old.is_heap_value() {
                dropped = Some(old);
            } else {
                std::mem::forget(old);
            }
            wrote = true;
        });
        if let Some(old) = dropped {
            crate::bytecode::frame_bank::drop_heap_value_cold(old);
        }
        if wrote {
            crate::diagnostics::count!(ic_mega_hits);
        }
        wrote
    }

    /// Megamorphic own-writable-data overwrite moving `value` in without
    /// cloning, releasing the store borrow before dropping any displaced heap
    /// value. Returns `Err(value)` without mutation on miss.
    #[inline]
    pub(crate) fn write_owned_into(
        &self,
        domain: &AtomDomain,
        object: &ObjectRef,
        key_id: u32,
        value: Value,
    ) -> Result<(), Value> {
        let mut cell = Some(value);
        let mut dropped = None;
        object.with_named_mut(|store| {
            if !store.domain().ptr_eq(domain) || !store.is_published() {
                crate::diagnostics::count!(ic_mega_misses_invalid);
                return;
            }
            let layout_id = store.layout_id().get();
            let idx = mega_index(layout_id, key_id);
            let entry = &self.hot[idx];
            let packed = entry.slot_and_kind.get();
            if packed == 0 {
                crate::diagnostics::count!(ic_mega_misses_empty);
                return;
            }
            if entry.layout_id.get() != layout_id
                || entry.key_id.get() != key_id
                || entry.epoch.get() != store.mega_epoch()
            {
                crate::diagnostics::count!(ic_mega_misses_conflict);
                return;
            }
            if (packed & !MEGA_SLOT_MASK) != MEGA_OWN_WRITABLE_TAG {
                crate::diagnostics::count!(ic_mega_misses_invalid);
                return;
            }
            let slot = (packed & MEGA_SLOT_MASK) as usize;
            store.prepare_guarded_write();
            let Some(target) = store.slot_value_mut(slot) else {
                crate::diagnostics::count!(ic_mega_misses_invalid);
                return;
            };
            let new_val = cell.take().expect("owned mega write value");
            let old = std::mem::replace(target, new_val);
            if old.is_heap_value() {
                dropped = Some(old);
            } else {
                std::mem::forget(old);
            }
        });
        if let Some(old) = dropped {
            crate::bytecode::frame_bank::drop_heap_value_cold(old);
        }
        match cell {
            None => {
                crate::diagnostics::count!(ic_mega_hits);
                Ok(())
            }
            Some(restored) => Err(restored),
        }
    }
}
