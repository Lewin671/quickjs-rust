//! Single-threaded, drop-outside-borrow interior-mutability cell for
//! [`ObjectData`](crate::value::object::ObjectData)'s [`NamedStore`], paired
//! with flat-header `fast_layout_id` and `fast_domain` mirrors in cache line 0.
//!
//! # Safety Invariants
//! 1. `!Send` and `!Sync`: enforced structurally by `PhantomData<*mut ()>`,
//!    matching the single-threaded JS heap (`HeapRc` / `NamedStore`).
//! 2. No overlapping borrows:
//!    - Under `#[cfg(debug_assertions)]`, every access goes through
//!      `RefCell<NamedStore>`, so any dynamic re-entry panics immediately.
//!    - Under `#[cfg(not(debug_assertions))]`, `UnsafeCell<NamedStore>` removes
//!      the per-access borrow counter. Soundness rests on four API-enforced
//!      guarantees:
//!      - (a) No raw `&mut NamedStore` or `&mut Value` is ever exposed outside
//!        `value::layout`; every mutation goes through [`MutStore`] or one
//!        of the dedicated single-slot fast-path methods below.
//!      - (b) Every displaced `Value`, `Property`, `Prototype`, `AccessorState`,
//!        or replaced `NamedStore` is moved into [`DeferredDrops`] (or
//!        returned by value out of the borrow scope) and dropped strictly
//!        **after** the borrow ends, so a cascading `Drop` (such as an
//!        orphan-domain cycle-GC sweep) can never re-enter an active borrow.
//!      - (c) Prototype-mode reparenting (`Prototype::enter_prototype_mode`,
//!        which mutably borrows other objects' stores) is likewise deferred
//!        into [`DeferredDrops`] and executed strictly **after** this cell's
//!        exclusive borrow ends.
//!      - (d) No closure passed to [`FastStoreCell::with_ref`] or
//!        [`FastStoreCell::with_mut`] executes JS, invokes getters/setters/
//!        Proxy traps, allocates a GC-triggering root, or borrows another
//!        object's `FastStoreCell`.
//! 3. Flat-header coherence: `fast_layout_id` always equals
//!    `store.layout_id().get()`, updated at the end of every exclusive borrow
//!    and checked by `debug_assert!`. `fast_domain` is set once from
//!    `store.domain().identity_raw_ptr()` and stays valid for the lifetime of
//!    the cell because `NamedStore` owns `layout: Rc<Layout>` -> `AtomDomain`.

#![allow(unsafe_code)]

use std::cell::Cell;
#[cfg(debug_assertions)]
use std::cell::RefCell;
#[cfg(not(debug_assertions))]
use std::cell::UnsafeCell;
use std::marker::PhantomData;
use std::rc::Rc;

use crate::property::atom::AtomDomain;
use crate::value::OwnDataPropertyWrite;
use crate::value::object::{
    POLY_NON_OWN_BIT, POLY_READONLY_BIT, POLY_SLOT_MASK, POLY_WRITABLE_BIT, PolySharedMatch,
};
use crate::value::property::AccessorState;
use crate::{Property, Prototype, Value};

use super::mut_store::MutStore;
use super::{LayoutVersion, NamedStore, PrototypeState};

/// Cold overflow storage for [`DeferredDrops`] when a mutation displaces a
/// `Property`, `Prototype`, `AccessorState`, replaced `NamedStore`, deferred
/// `PrototypeState::reparent`, or multiple `Value`s.
#[derive(Default)]
pub(super) struct DeferredOverflow {
    vals: Vec<Value>,
    props: Vec<Property>,
    protos: Vec<Prototype>,
    accs: Vec<Rc<AccessorState>>,
    old_store: Option<NamedStore>,
    reparent: Option<(Rc<PrototypeState>, Option<Prototype>)>,
}

/// Compact 16-byte deferred drop sink drained strictly after an exclusive
/// [`FastStoreCell`] borrow ends. Zero heap allocation and single-word stack
/// init for the common 0-or-1-`Value` mutation case.
#[derive(Default)]
pub(super) enum DeferredDrops {
    #[default]
    Empty,
    Value(Value),
    Many(Box<DeferredOverflow>),
}

#[cfg(all(target_pointer_width = "64", not(feature = "portable-value")))]
const _: () = assert!(std::mem::size_of::<DeferredDrops>() == 16);

impl DeferredDrops {
    #[cold]
    #[inline(never)]
    fn overflow_mut(&mut self) -> &mut DeferredOverflow {
        if !matches!(self, Self::Many(_)) {
            let prev = std::mem::replace(self, Self::Empty);
            let mut overflow = Box::new(DeferredOverflow::default());
            if let Self::Value(v) = prev {
                overflow.vals.push(v);
            }
            *self = Self::Many(overflow);
        }
        match self {
            Self::Many(b) => b,
            _ => unreachable!(),
        }
    }

    #[inline(always)]
    pub(super) fn push_value(&mut self, value: Value) {
        if !value.is_heap_allocated() {
            return;
        }
        if matches!(self, Self::Empty) {
            *self = Self::Value(value);
        } else {
            self.push_value_cold(value);
        }
    }

    #[cold]
    #[inline(never)]
    fn push_value_cold(&mut self, value: Value) {
        self.overflow_mut().vals.push(value);
    }

    #[cold]
    #[inline(never)]
    pub(super) fn push_property(&mut self, property: Property) {
        self.overflow_mut().props.push(property);
    }

    #[cold]
    #[inline(never)]
    pub(super) fn push_prototype(&mut self, proto: Prototype) {
        self.overflow_mut().protos.push(proto);
    }

    #[cold]
    #[inline(never)]
    pub(super) fn push_accessor(&mut self, acc: Rc<AccessorState>) {
        self.overflow_mut().accs.push(acc);
    }

    #[cold]
    #[inline(never)]
    pub(super) fn set_old_store(&mut self, store: NamedStore) {
        let slot = &mut self.overflow_mut().old_store;
        debug_assert!(slot.is_none());
        *slot = Some(store);
    }

    #[cold]
    #[inline(never)]
    pub(super) fn set_reparent(&mut self, mode: Rc<PrototypeState>, proto: Option<Prototype>) {
        let slot = &mut self.overflow_mut().reparent;
        debug_assert!(slot.is_none());
        *slot = Some((mode, proto));
    }

    /// Runs any deferred prototype-mode reparenting, then drops all displaced
    /// values/properties/prototypes/accessors/stores strictly outside any
    /// `FastStoreCell` borrow.
    #[inline(always)]
    pub(super) fn finish(self) {
        match self {
            Self::Empty => {}
            Self::Value(v) => crate::bytecode::frame_bank::discard(v),
            Self::Many(overflow) => Self::finish_many(overflow),
        }
    }

    #[cold]
    #[inline(never)]
    fn finish_many(mut overflow: Box<DeferredOverflow>) {
        if let Some((mode, prototype)) = overflow.reparent.take() {
            PrototypeState::reparent(
                &mode,
                prototype
                    .as_ref()
                    .and_then(Prototype::enter_prototype_mode)
                    .as_ref()
                    .map(Rc::downgrade)
                    .unwrap_or_default(),
                prototype.is_none() || !matches!(prototype, Some(Prototype::Proxy(_))),
            );
        }
        drop(overflow);
    }
}

/// Drop-outside-borrow interior-mutability cell for `ObjectData::properties`
/// with flat-header `fast_layout_id` and `fast_domain` mirrors.
#[repr(C)]
pub(crate) struct FastStoreCell {
    fast_layout_id: Cell<u64>,
    fast_domain: *const (),
    #[cfg(debug_assertions)]
    inner: RefCell<NamedStore>,
    #[cfg(not(debug_assertions))]
    inner: UnsafeCell<NamedStore>,
    _not_send_sync: PhantomData<*mut ()>,
}

#[cfg(all(
    target_pointer_width = "64",
    not(feature = "portable-value"),
    not(debug_assertions)
))]
const _: () = assert!(std::mem::size_of::<FastStoreCell>() == 72);

#[cfg(all(
    target_pointer_width = "64",
    not(feature = "portable-value"),
    debug_assertions
))]
const _: () = assert!(std::mem::size_of::<FastStoreCell>() == 80);

impl FastStoreCell {
    #[inline(always)]
    pub(crate) fn new(store: NamedStore) -> Self {
        let fast_layout_id = Cell::new(store.layout_id().get());
        let fast_domain = store.domain().identity_raw_ptr();
        Self {
            fast_layout_id,
            fast_domain,
            #[cfg(debug_assertions)]
            inner: RefCell::new(store),
            #[cfg(not(debug_assertions))]
            inner: UnsafeCell::new(store),
            _not_send_sync: PhantomData,
        }
    }

    #[inline(always)]
    fn assert_coherent(&self, store: &NamedStore) {
        debug_assert_eq!(
            self.fast_layout_id.get(),
            store.layout_id().get(),
            "FastStoreCell::fast_layout_id drifted from NamedStore::layout_id"
        );
        debug_assert!(
            std::ptr::eq(self.fast_domain, store.domain().identity_raw_ptr()),
            "FastStoreCell::fast_domain drifted from NamedStore::domain"
        );
    }

    #[inline(always)]
    fn sync_fast_layout_id(&self, store: &NamedStore) {
        let id = store.layout_id().get();
        if self.fast_layout_id.get() != id {
            self.fast_layout_id.set(id);
        }
        debug_assert!(std::ptr::eq(
            self.fast_domain,
            store.domain().identity_raw_ptr()
        ));
    }

    #[cfg(test)]
    pub(super) fn fast_layout_id_raw(&self) -> u64 {
        self.fast_layout_id.get()
    }

    /// Unique `&mut NamedStore` access when caller holds `&mut Self` (teardown
    /// and `HeapRc::into_inner` only).
    #[inline(always)]
    pub(crate) fn get_mut(&mut self) -> &mut NamedStore {
        self.inner.get_mut()
    }

    /// Lock-free domain membership check using the flat-header `fast_domain`
    /// mirror; requires no borrow or `Rc<Layout>` dereference.
    #[inline(always)]
    pub(crate) fn is_in_domain(&self, domain: &AtomDomain) -> bool {
        std::ptr::eq(self.fast_domain, domain.identity_raw_ptr())
    }

    /// Shared read-only borrow. The closure must not re-enter `self` mutably,
    /// invoke JS, or trigger GC.
    #[inline(always)]
    pub(crate) fn with_ref<R>(&self, f: impl FnOnce(&NamedStore) -> R) -> R {
        #[cfg(debug_assertions)]
        {
            let store = self.inner.borrow();
            self.assert_coherent(&store);
            f(&store)
        }
        #[cfg(not(debug_assertions))]
        {
            // SAFETY: Single-threaded (`!Send + !Sync`), and every exclusive
            // borrow of `self.inner` is scoped strictly inside this module's
            // methods, which never invoke JS, never drop displaced values
            // inside the borrow, and never re-enter `self`.
            let store = unsafe { &*self.inner.get() };
            self.assert_coherent(store);
            f(store)
        }
    }

    /// GC-safe shared read-only borrow. In debug builds checks `try_borrow()`;
    /// in release builds delegates to `with_ref` because no exclusive borrow
    /// can ever be active when GC runs.
    #[inline(always)]
    pub(crate) fn try_with_ref<R>(&self, f: impl FnOnce(&NamedStore) -> R) -> Option<R> {
        #[cfg(debug_assertions)]
        {
            let store = self.inner.try_borrow().ok()?;
            self.assert_coherent(&store);
            Some(f(&store))
        }
        #[cfg(not(debug_assertions))]
        {
            Some(self.with_ref(f))
        }
    }

    /// Exclusive mutation through [`MutStore`]. Every displaced value,
    /// property, prototype, accessor, replaced store, and prototype-mode
    /// reparenting operation is deferred and drained strictly **after** the
    /// exclusive borrow ends.
    #[inline(always)]
    pub(crate) fn with_mut<R>(&self, f: impl FnOnce(&mut MutStore<'_>) -> R) -> R {
        let mut deferred = DeferredDrops::default();
        let out = {
            #[cfg(debug_assertions)]
            {
                let mut store = self.inner.borrow_mut();
                self.assert_coherent(&store);
                let mut handle = MutStore::new(&mut store, &mut deferred);
                let res = f(&mut handle);
                self.sync_fast_layout_id(&store);
                res
            }
            #[cfg(not(debug_assertions))]
            {
                // SAFETY: Single-threaded (`!Send + !Sync`). No shared or
                // exclusive reference to `self.inner` is alive on entry, and
                // `MutStore` neither exposes `&mut NamedStore` nor drops
                // displaced values or calls `enter_prototype_mode` until after
                // this block exits and `store` expires.
                let store = unsafe { &mut *self.inner.get() };
                self.assert_coherent(store);
                let mut handle = MutStore::new(store, &mut deferred);
                let res = f(&mut handle);
                self.sync_fast_layout_id(store);
                res
            }
        };
        deferred.finish();
        out
    }

    /// GC-safe exclusive mutation through [`MutStore`].
    #[inline(always)]
    pub(crate) fn try_with_mut<R>(&self, f: impl FnOnce(&mut MutStore<'_>) -> R) -> Option<R> {
        let mut deferred = DeferredDrops::default();
        let out = {
            #[cfg(debug_assertions)]
            {
                let Ok(mut store) = self.inner.try_borrow_mut() else {
                    return None;
                };
                self.assert_coherent(&store);
                let mut handle = MutStore::new(&mut store, &mut deferred);
                let res = f(&mut handle);
                self.sync_fast_layout_id(&store);
                Some(res)
            }
            #[cfg(not(debug_assertions))]
            {
                // SAFETY: Same non-re-entrancy contract as `with_mut`; GC
                // never runs while a `FastStoreCell` borrow is active.
                let store = unsafe { &mut *self.inner.get() };
                self.assert_coherent(store);
                let mut handle = MutStore::new(store, &mut deferred);
                let res = f(&mut handle);
                self.sync_fast_layout_id(store);
                Some(res)
            }
        };
        deferred.finish();
        out
    }

    /// Flat-header shared layout check for monomorphic prototype-constant ICs.
    #[inline(always)]
    pub(crate) fn matches_shared_layout_id(&self, domain: &AtomDomain, expected_id: u64) -> bool {
        if !self.is_in_domain(domain) {
            return false;
        }
        if self.fast_layout_id.get() == expected_id {
            #[cfg(debug_assertions)]
            self.with_ref(|store| {
                debug_assert!(store.matches_shared_layout_id(domain, expected_id));
            });
            return true;
        }
        self.matches_deferred_guard_cold(domain, expected_id)
    }

    #[cold]
    #[inline(never)]
    fn matches_deferred_guard_cold(&self, domain: &AtomDomain, expected_id: u64) -> bool {
        self.with_ref(|store| store.matches_shared_layout_id(domain, expected_id))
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
        if self.fast_layout_id.get() != expected_id || !self.is_in_domain(domain) {
            return false;
        }
        let cloned = self.with_ref(|store| store.slot_value(slot).cloned());
        let Some(cloned) = cloned else {
            return false;
        };
        *dst = cloned;
        true
    }

    /// Direct monomorphic own-data slot load guarded by `LayoutVersion`.
    #[inline(always)]
    pub(crate) fn load_own_version_slot_into(
        &self,
        expected: &LayoutVersion,
        slot: usize,
        dst: &mut Value,
    ) -> bool {
        let cloned = self.with_ref(|store| {
            if !store.matches_own_version(expected) {
                return None;
            }
            store
                .slot_value(slot)
                .map(crate::bytecode::frame_bank::clone_value_fast)
        });
        let Some(cloned) = cloned else {
            return false;
        };
        crate::bytecode::frame_bank::store_slot(dst, cloned);
        true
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
        if self.fast_layout_id.get() != expected_id || !self.is_in_domain(domain) {
            return None;
        }
        self.with_ref(|store| store.slot_value(slot).and_then(Value::as_number))
    }

    /// Direct 4-way polymorphic shared lookup matching never-reused `LayoutId`s
    /// directly against flat-header `fast_layout_id` + `fast_domain`.
    #[inline(always)]
    pub(crate) fn load_poly_shared_by_id_into(
        &self,
        domain: &AtomDomain,
        layout_ids: &[u64; 4],
        slots: &[u32; 4],
        dst: &mut Value,
    ) -> PolySharedMatch {
        if !self.is_in_domain(domain) {
            return PolySharedMatch::Miss;
        }
        let id = self.fast_layout_id.get();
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
            let slot = (raw & POLY_SLOT_MASK) as usize;
            let cloned = self.with_ref(|store| store.slot_value(slot).cloned());
            let Some(cloned) = cloned else {
                return PolySharedMatch::Miss;
            };
            *dst = cloned;
            return PolySharedMatch::Loaded(way);
        }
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
    ) -> Option<OwnDataPropertyWrite> {
        if !self.is_in_domain(domain) {
            return None;
        }
        let id = self.fast_layout_id.get();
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
            let slot = (raw & POLY_SLOT_MASK) as usize;
            let displaced = self.write_slot_data_only_ref(slot, value)?;
            if let Some(old) = displaced {
                crate::bytecode::frame_bank::discard(old);
            }
            return Some(OwnDataPropertyWrite::Written);
        }
        if (raw & POLY_READONLY_BIT) != 0 {
            return Some(OwnDataPropertyWrite::ReadOnly);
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
        if !self.is_in_domain(domain) {
            return Err(value);
        }
        let id = self.fast_layout_id.get();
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
        let slot = (raw & POLY_SLOT_MASK) as usize;
        let displaced = self.write_slot_data_only_owned(slot, value)?;
        if let Some(old) = displaced {
            crate::bytecode::frame_bank::discard(old);
        }
        Ok(())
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
        if self.fast_layout_id.get() != expected_id || !self.is_in_domain(domain) {
            return Err(value);
        }
        let displaced = self.write_slot_data_only_owned(slot, value)?;
        if let Some(old) = displaced {
            crate::bytecode::frame_bank::discard(old);
        }
        Ok(())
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
        if self.fast_layout_id.get() != expected_id || !self.is_in_domain(domain) {
            return false;
        }
        let Some(displaced) = self.write_slot_data_only_ref(slot, value) else {
            return false;
        };
        if let Some(old) = displaced {
            crate::bytecode::frame_bank::discard(old);
        }
        true
    }

    #[inline(always)]
    fn write_slot_data_only_owned(
        &self,
        slot: usize,
        value: Value,
    ) -> Result<Option<Value>, Value> {
        #[cfg(debug_assertions)]
        {
            let mut store = self.inner.borrow_mut();
            self.assert_coherent(&store);
            store.prepare_guarded_write();
            let Some(target) = store.slot_value_mut(slot) else {
                return Err(value);
            };
            if let Some(src_n) = value.as_number()
                && target.overwrite_if_number(src_n)
            {
                return Ok(None);
            }
            Ok(Some(std::mem::replace(target, value)))
        }
        #[cfg(not(debug_assertions))]
        {
            // SAFETY: Single-threaded (`!Send + !Sync`). No borrow of
            // `self.inner` is active on entry; `prepare_guarded_write` touches
            // only `PrototypeState`'s cells, `std::mem::replace` drops nothing,
            // and the displaced `old` is returned by value after `store` ends.
            let store = unsafe { &mut *self.inner.get() };
            self.assert_coherent(store);
            store.prepare_guarded_write();
            let Some(target) = store.slot_value_mut(slot) else {
                return Err(value);
            };
            if let Some(src_n) = value.as_number()
                && target.overwrite_if_number(src_n)
            {
                return Ok(None);
            }
            Ok(Some(std::mem::replace(target, value)))
        }
    }

    #[inline(always)]
    fn write_slot_data_only_ref(&self, slot: usize, value: &Value) -> Option<Option<Value>> {
        #[cfg(debug_assertions)]
        {
            let mut store = self.inner.borrow_mut();
            self.assert_coherent(&store);
            store.prepare_guarded_write();
            let target = store.slot_value_mut(slot)?;
            if let Some(src_n) = value.as_number()
                && target.overwrite_if_number(src_n)
            {
                return Some(None);
            }
            let cloned = crate::bytecode::frame_bank::clone_value_fast(value);
            Some(Some(std::mem::replace(target, cloned)))
        }
        #[cfg(not(debug_assertions))]
        {
            // SAFETY: Single-threaded (`!Send + !Sync`). `clone_value_fast`
            // only increments a refcount or copies inline bits (never drops or
            // runs JS), and the displaced `old` is returned out of the borrow.
            let store = unsafe { &mut *self.inner.get() };
            self.assert_coherent(store);
            store.prepare_guarded_write();
            let target = store.slot_value_mut(slot)?;
            if let Some(src_n) = value.as_number()
                && target.overwrite_if_number(src_n)
            {
                return Some(None);
            }
            let cloned = crate::bytecode::frame_bank::clone_value_fast(value);
            Some(Some(std::mem::replace(target, cloned)))
        }
    }
}
