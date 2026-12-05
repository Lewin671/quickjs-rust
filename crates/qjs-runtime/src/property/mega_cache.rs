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
//! - Only ordinary objects (`named_kind() == Some(0)`) with published layouts
//!   belonging to this domain are admitted or matched.
//! - Never admits accessors, virtual properties, exotics, Proxies, or outcomes
//!   over untrackable prototype chains (`chain_dependency().is_none()`).
//! - Pins NO JS object, key lease, or layout: entries carry only numeric IDs,
//!   a `StructuralDependency` (`Rc<Cell<bool>>`), and weak-only [`Constant`]s.
//! - Every `RefCell` borrow (`ObjectData::properties` and `MegaTable`) is
//!   released **before** writing `dst`, so `drop_value_cold(old)` never runs
//!   under any borrow.

use crate::bytecode::named_property_cache::Constant;
use crate::property::atom::{AtomDomain, KeyId, KeyLease, LayoutId};
use crate::value::layout::StructuralDependency;
use crate::{ObjectRef, Value};

/// Fixed direct-mapped table capacity per `AtomDomain` (power of two).
pub(crate) const MEGA_TABLE_LEN: usize = 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
enum MegaKind {
    Empty = 0,
    OwnData = 1,
    Missing = 2,
    InheritedConstant = 3,
}

#[derive(Clone)]
struct MegaEntry {
    layout_id: u64,
    epoch: u64,
    key_id: u32,
    key_recycle_gen: u32,
    slot: u32,
    kind: MegaKind,
    validity: Option<StructuralDependency>,
    constant: Option<Constant>,
}

impl Default for MegaEntry {
    fn default() -> Self {
        Self {
            layout_id: 0,
            epoch: 0,
            key_id: 0,
            key_recycle_gen: 0,
            slot: 0,
            kind: MegaKind::Empty,
            validity: None,
            constant: None,
        }
    }
}

pub(crate) struct MegaTable {
    entries: [MegaEntry; MEGA_TABLE_LEN],
}

impl Default for MegaTable {
    fn default() -> Self {
        Self {
            entries: std::array::from_fn(|_| MegaEntry::default()),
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
    },
    Missing {
        validity: Option<StructuralDependency>,
    },
    InheritedConstant {
        validity: StructuralDependency,
        constant: Constant,
    },
}

/// Extracted hit payload returned after dropping both `NamedStore` and
/// `MegaTable` `RefCell` borrows, ensuring `drop_value_cold(old)` never runs
/// while any runtime table is borrowed.
pub(crate) enum MegaHit {
    Miss,
    Number(f64),
    Boolean(bool),
    Null,
    Undefined,
    Heap(Value),
}

impl MegaHit {
    #[inline(always)]
    pub(crate) fn write_into(self, dst: &mut Value) -> bool {
        match self {
            Self::Miss => false,
            Self::Number(n) => {
                crate::bytecode::frame_bank::store_number_slot(dst, n);
                true
            }
            Self::Boolean(b) => {
                crate::bytecode::frame_bank::store_bool_slot(dst, b);
                true
            }
            Self::Null => {
                crate::bytecode::frame_bank::store_slot(dst, Value::null());
                true
            }
            Self::Undefined => {
                crate::bytecode::frame_bank::clear_slot(dst);
                true
            }
            Self::Heap(v) => {
                crate::bytecode::frame_bank::store_slot(dst, v);
                true
            }
        }
    }
}

impl MegaTable {
    pub(crate) fn insert(
        &mut self,
        layout_id: LayoutId,
        epoch: u64,
        key_id: KeyId,
        key_recycle_gen: u32,
        admission: MegaAdmission,
    ) {
        let lid = layout_id.get();
        let kid = key_id.get();
        let idx = mega_index(lid, kid);
        let prev = &self.entries[idx];
        if prev.kind != MegaKind::Empty
            && (prev.layout_id != lid || prev.epoch != epoch || prev.key_id != kid)
        {
            crate::diagnostics::count!(ic_mega_insert_evictions);
        }
        let entry = match admission {
            MegaAdmission::OwnData { slot } => MegaEntry {
                layout_id: lid,
                epoch,
                key_id: kid,
                key_recycle_gen: 0,
                slot,
                kind: MegaKind::OwnData,
                validity: None,
                constant: None,
            },
            MegaAdmission::Missing { validity } => MegaEntry {
                layout_id: lid,
                epoch,
                key_id: kid,
                key_recycle_gen,
                slot: 0,
                kind: MegaKind::Missing,
                validity,
                constant: None,
            },
            MegaAdmission::InheritedConstant { validity, constant } => MegaEntry {
                layout_id: lid,
                epoch,
                key_id: kid,
                key_recycle_gen,
                slot: 0,
                kind: MegaKind::InheritedConstant,
                validity: Some(validity),
                constant: Some(constant),
            },
        };
        self.entries[idx] = entry;
    }

    /// Probes the table under a single `NamedStore` borrow on `object` and
    /// returns the extracted [`MegaHit`] so callers release all `RefCell`
    /// borrows before overwriting `dst`.
    #[inline]
    pub(crate) fn probe(&self, domain: &AtomDomain, object: &ObjectRef, key: &KeyLease) -> MegaHit {
        let key_id = key.id().get();
        object.with_named(|store| {
            if !store.domain().ptr_eq(domain) || !store.is_published() {
                crate::diagnostics::count!(ic_mega_misses_invalid);
                return MegaHit::Miss;
            }
            let layout_id = store.layout_id().get();
            let epoch = store.mega_epoch();
            let entry = &self.entries[mega_index(layout_id, key_id)];
            if entry.kind == MegaKind::Empty {
                crate::diagnostics::count!(ic_mega_misses_empty);
                return MegaHit::Miss;
            }
            if entry.layout_id != layout_id || entry.epoch != epoch || entry.key_id != key_id {
                crate::diagnostics::count!(ic_mega_misses_conflict);
                return MegaHit::Miss;
            }
            let hit = match entry.kind {
                MegaKind::Empty => MegaHit::Miss,
                MegaKind::OwnData => {
                    let Some(value) = store.slot_value(entry.slot as usize) else {
                        crate::diagnostics::count!(ic_mega_misses_invalid);
                        return MegaHit::Miss;
                    };
                    match value.view() {
                        crate::ValueView::Number(n) => MegaHit::Number(n),
                        crate::ValueView::Boolean(b) => MegaHit::Boolean(b),
                        crate::ValueView::Null => MegaHit::Null,
                        crate::ValueView::Undefined => MegaHit::Undefined,
                        _ => {
                            MegaHit::Heap(crate::bytecode::frame_bank::clone_heap_value_cold(value))
                        }
                    }
                }
                MegaKind::Missing => {
                    if entry.key_recycle_gen != domain.key_recycle_gen()
                        || !entry
                            .validity
                            .as_ref()
                            .is_none_or(StructuralDependency::is_valid)
                    {
                        crate::diagnostics::count!(ic_mega_misses_invalid);
                        return MegaHit::Miss;
                    }
                    MegaHit::Undefined
                }
                MegaKind::InheritedConstant => {
                    if entry.key_recycle_gen != domain.key_recycle_gen()
                        || !entry
                            .validity
                            .as_ref()
                            .is_some_and(StructuralDependency::is_valid)
                    {
                        crate::diagnostics::count!(ic_mega_misses_invalid);
                        return MegaHit::Miss;
                    }
                    match entry
                        .constant
                        .as_ref()
                        .and_then(Constant::data)
                        .map(crate::Value::into_owned)
                    {
                        Some(crate::ValueOwned::Number(n)) => MegaHit::Number(n),
                        Some(crate::ValueOwned::Boolean(b)) => MegaHit::Boolean(b),
                        Some(crate::ValueOwned::Null) => MegaHit::Null,
                        Some(crate::ValueOwned::Undefined) => MegaHit::Undefined,
                        Some(v) => {
                            let v = v.into_value();
                            MegaHit::Heap(v)
                        }
                        None => {
                            crate::diagnostics::count!(ic_mega_misses_invalid);
                            return MegaHit::Miss;
                        }
                    }
                }
            };
            crate::diagnostics::count!(ic_mega_hits);
            hit
        })
    }
}
