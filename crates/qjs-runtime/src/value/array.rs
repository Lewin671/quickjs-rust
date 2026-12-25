//! Array storage: `ArrayRef`.
//!
//! Indexed elements live in a dense Vec with separate logical length. Holes
//! stay cold; a realm-shared empty seed owns the explicit prototype/layout.
//! Named mutation moves the authority cold; holes alone keep their own payload.
//! Pure probes allocate nothing, and dense
//! reads must exclude holes.

mod holes;
mod named;
mod properties;
mod state;
use holes::HoleSet;
use named::SeedRead;
use state::PackedState;

use std::{
    cell::{Cell, OnceCell, Ref, RefCell, RefMut},
    fmt,
    rc::Rc,
};

use super::{
    ObjectRef, Property, Prototype, Value,
    heap_rc::{HeapRc, HeapWeak},
};

pub(crate) const MAX_DENSE_STORAGE_LENGTH: usize = 1_000_000;
const MAX_PREALLOC_ARRAY_CAPACITY: usize = 8192;
const MAX_ARRAY_INDEX: usize = u32::MAX as usize - 1;

/// Array storage reference.
#[repr(transparent)]
#[derive(Clone)]
pub struct ArrayRef(HeapRc<ArrayData>);

/// A non-owning handle to an [`ArrayRef`], for caches.
#[derive(Clone)]
pub(crate) struct ArrayWeakRef(HeapWeak<ArrayData>);

impl ArrayWeakRef {
    pub(crate) fn address(&self) -> usize {
        self.0.as_ptr() as usize
    }

    pub(crate) fn upgrade(&self) -> Option<ArrayRef> {
        self.0.upgrade().map(ArrayRef)
    }

    #[inline]
    pub(crate) fn strong_count(&self) -> usize {
        self.0.strong_count()
    }

    #[inline]
    pub(crate) fn is_alive(&self) -> bool {
        self.0.strong_count() > 0
    }

    #[inline]
    pub(crate) fn ptr_eq(&self, other: &Self) -> bool {
        HeapWeak::ptr_eq(&self.0, &other.0)
    }

    #[inline(always)]
    pub(crate) fn gc_slot(&self) -> u32 {
        self.0.gc_slot()
    }
}

impl std::fmt::Debug for ArrayWeakRef {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("ArrayWeakRef(..)")
    }
}

impl ArrayRef {
    #[inline(always)]
    #[allow(dead_code)]
    pub(crate) fn into_heap_rc(self) -> HeapRc<ArrayData> {
        self.0
    }

    #[inline(always)]
    #[allow(dead_code)]
    pub(crate) fn from_heap_rc(inner: HeapRc<ArrayData>) -> Self {
        Self(inner)
    }

    pub(crate) fn downgrade(&self) -> ArrayWeakRef {
        ArrayWeakRef(HeapRc::downgrade(&self.0))
    }
}

pub(crate) struct ArrayData {
    seed: Cell<Option<Rc<super::layout::NamedStorage>>>,
    elements: RefCell<Vec<Value>>,
    state: PackedState,
    cold: OnceCell<Box<ArrayColdData>>,
}

// An array's side of `value::teardown`: its elements are the children a
// nested chain runs through.
impl ArrayRef {
    pub(crate) fn is_last_reference(&self) -> bool {
        HeapRc::strong_count(&self.0) == 1
    }

    /// Drops this reference; when it was the last, the array's own
    /// children go onto `pending` first.
    pub(super) fn release_into(self, pending: &mut Vec<Value>) {
        if let Some(mut data) = HeapRc::into_inner(self.0) {
            defer_children(data.elements.get_mut(), pending);
            data.defer_named_children(pending);
        }
    }
}

fn defer_children(elements: &mut [Value], pending: &mut Vec<Value>) {
    for element in elements {
        super::teardown::defer_if_last(element, pending);
    }
}

impl ArrayData {
    #[cold]
    #[inline(never)]
    fn drop_orphaned(&mut self) {
        let mut pending = Vec::new();
        let domain = self
            .cold
            .get_mut()
            .and_then(|cold| cold.named.get_mut())
            .map(|named| named.get_mut().domain().clone())
            .or_else(|| {
                self.seed
                    .get_mut()
                    .as_ref()
                    .and_then(|seed| seed.try_domain().cloned())
            });
        let elements = self.elements.get_mut();
        defer_children(elements, &mut pending);
        elements.clear();
        if let Some(cold) = self.cold.get_mut() {
            if let Some(named) = cold.named.get_mut() {
                named.get_mut().clear_cycle_edges(&mut pending);
            }
            if let Some(private) = cold.private.take() {
                private.release_into(&mut pending);
            }
        }
        if let Some(seed) = self.seed.get_mut().take() {
            crate::diagnostics::count!(property_array_seed_releases);
            if let Some(mut seed) = Rc::into_inner(seed) {
                seed.defer_children(&mut pending);
            }
        }
        if !pending.is_empty() {
            super::teardown::release(pending);
        }
        if let Some(domain) = domain {
            crate::gc::sweep_orphaned_domain(&domain);
        }
    }
}

impl Drop for ArrayData {
    fn drop(&mut self) {
        if self.state.orphan_sweep() {
            self.drop_orphaned();
            return;
        }
        let mut pending = Vec::new();
        defer_children(self.elements.get_mut(), &mut pending);
        self.defer_named_children(&mut pending);
        if !pending.is_empty() {
            super::teardown::release(pending);
        }
    }
}

#[derive(Default)]
struct ArrayColdData {
    named: OnceCell<Box<RefCell<super::layout::NamedStore>>>,
    holes: RefCell<HoleSet>,
    /// Private names of a class that extends `Array`, or that got the array
    /// from its superclass constructor.
    private: OnceCell<crate::private::PrivateStorage>,
}

impl ArrayData {
    fn cold(&self) -> &ArrayColdData {
        self.cold.get_or_init(|| {
            crate::diagnostics::count!(property_array_cold_stores);
            Box::default()
        })
    }
    fn materialized_named(&self) -> Option<&RefCell<super::layout::NamedStore>> {
        self.cold.get()?.named.get().map(Box::as_ref)
    }
    fn named_store(&self) -> Option<Ref<'_, super::layout::NamedStore>> {
        self.materialized_named().map(RefCell::borrow)
    }
    fn named_js_keys(&self) -> Vec<crate::JsString> {
        self.named_store()
            .map_or_else(Vec::new, |store| store.js_string_keys())
    }
    fn named_store_mut(&self) -> RefMut<'_, super::layout::NamedStore> {
        self.cold()
            .named
            .get_or_init(|| {
                let seed = self.seed.take().expect("array seed before named mutation");
                crate::diagnostics::count!(property_array_seed_releases);
                crate::diagnostics::count!(property_array_named_materializations);
                self.state.set_named_materialized(true);
                Box::new(RefCell::new(seed.fork_empty_store()))
            })
            .borrow_mut()
    }
    #[cfg(debug_assertions)]
    fn debug_assert_state_invariants(&self) {
        let cold_has_holes = self
            .cold_if_present()
            .and_then(|cold| cold.holes.try_borrow().ok().map(|h| !h.is_empty()))
            .unwrap_or(false);
        debug_assert_eq!(
            self.state.has_holes(),
            cold_has_holes,
            "ArrayRef PackedState::HAS_HOLES out of sync with cold.holes"
        );
        let named_mat = self.materialized_named().is_some();
        debug_assert_eq!(
            self.state.named_materialized(),
            named_mat,
            "ArrayRef PackedState::NAMED_MATERIALIZED out of sync with cold.named"
        );
        let cold_has_indexed = self
            .materialized_named()
            .and_then(|named| named.try_borrow().ok().map(|s| s.has_any_array_index()))
            .unwrap_or(false);
        debug_assert_eq!(
            self.state.has_indexed_named(),
            cold_has_indexed,
            "ArrayRef PackedState::HAS_INDEXED_NAMED out of sync with cold.named"
        );
    }
    fn defer_named_children(&mut self, pending: &mut Vec<Value>) {
        if let Some(cold) = self.cold.get_mut() {
            if let Some(named) = cold.named.get_mut() {
                named.get_mut().defer_children(pending);
            }
            if let Some(private) = cold.private.take() {
                private.release_into(pending);
            }
        }
        if let Some(seed) = self.seed.get_mut().take() {
            crate::diagnostics::count!(property_array_seed_releases);
            if let Some(mut seed) = Rc::into_inner(seed) {
                seed.defer_children(pending);
            }
        }
    }
    /// Pure callbacks only. Moving the owner avoids refcount churn; Drop restores it.
    fn with_seed<R>(&self, read: impl FnOnce(&super::layout::NamedStorage) -> R) -> R {
        let guard = SeedRead {
            cell: &self.seed,
            value: self.seed.take(),
        };
        read(guard.value.as_deref().expect("empty array seed"))
    }
    fn cold_if_present(&self) -> Option<&ArrayColdData> {
        self.cold.get().map(Box::as_ref)
    }

    #[inline(always)]
    fn has_hole(&self, index: usize) -> bool {
        self.state.has_holes()
            && self
                .cold_if_present()
                .is_some_and(|cold| cold.holes.borrow().contains(index))
    }

    fn properties_are_empty(&self) -> bool {
        self.named_store().is_none_or(|store| store.is_empty())
    }

    #[inline(always)]
    fn has_property_at_index(&self, index: usize) -> bool {
        self.state.has_indexed_named() && self.named_property_at_index(index)
    }

    #[inline(never)]
    fn named_property_at_index(&self, index: usize) -> bool {
        self.named_store().is_some_and(|properties| {
            let mut digits = [0_u8; std::mem::size_of::<usize>() * 3];
            properties.contains_text(format_array_index(index, &mut digits))
        })
    }

    fn prototype_override(&self) -> Option<Option<Prototype>> {
        Some(if let Some(named) = self.materialized_named() {
            named.borrow().prototype()
        } else {
            self.with_seed(|seed| seed.prototype())
        })
    }
}

impl ArrayRef {
    pub(crate) fn new(realm: &crate::function::Realm, elements: Vec<Value>) -> Self {
        let length = elements.len();
        Self::with_dense_storage(realm.array_named_seed(), elements, length)
    }
    pub(crate) fn new_with_length(realm: &crate::function::Realm, length: usize) -> Self {
        let elements = if length > 0 && length <= MAX_PREALLOC_ARRAY_CAPACITY {
            Vec::with_capacity(length)
        } else {
            Vec::new()
        };
        Self::with_dense_storage(realm.array_named_seed(), elements, length)
    }
    pub(crate) fn new_sparse(
        realm: &crate::function::Realm,
        elements: Vec<Value>,
        holes: Vec<usize>,
    ) -> Self {
        Self::sparse_with_seed(realm.array_named_seed(), elements, holes)
    }
    pub(crate) fn push_literal_value(&self, value: Value) {
        let idx = self.0.state.length();
        let mut elements = self.0.elements.borrow_mut();
        if idx == elements.len() && idx < MAX_DENSE_STORAGE_LENGTH {
            elements.push(value);
            self.0.state.set_length(idx + 1);
            return;
        }
        drop(elements);
        let _ = self.set(idx, value);
    }
    pub(crate) fn push_literal_hole(&self) {
        let idx = self.0.state.length();
        if idx <= MAX_ARRAY_INDEX {
            self.0.state.set_length(idx + 1);
        }
    }
    #[cfg(test)]
    pub(crate) fn new_in_domain(
        domain: &crate::property::atom::AtomDomain,
        elements: Vec<Value>,
    ) -> Self {
        let length = elements.len();
        Self::with_dense_storage(
            Rc::new(super::layout::NamedStorage::new(domain, None, 4)),
            elements,
            length,
        )
    }
    #[cfg(test)]
    pub(crate) fn new_with_length_in_domain(
        domain: &crate::property::atom::AtomDomain,
        length: usize,
    ) -> Self {
        let elements = if length > 0 && length <= MAX_PREALLOC_ARRAY_CAPACITY {
            Vec::with_capacity(length)
        } else {
            Vec::new()
        };
        Self::with_dense_storage(
            Rc::new(super::layout::NamedStorage::new(domain, None, 4)),
            elements,
            length,
        )
    }
    #[cfg(test)]
    pub(crate) fn new_sparse_in_domain(
        domain: &crate::property::atom::AtomDomain,
        elements: Vec<Value>,
        holes: Vec<usize>,
    ) -> Self {
        Self::sparse_with_seed(
            Rc::new(super::layout::NamedStorage::new(domain, None, 4)),
            elements,
            holes,
        )
    }
    fn sparse_with_seed(
        seed: Rc<super::layout::NamedStorage>,
        elements: Vec<Value>,
        holes: Vec<usize>,
    ) -> Self {
        let length = elements.len();
        if holes.is_empty() {
            return Self::with_dense_storage(seed, elements, length);
        }
        let holes = HoleSet::from_vec(holes);
        let all_holes = holes.len() == length && (0..length).all(|i| holes.contains(i));
        if all_holes {
            let empty = if length > 0 && length <= MAX_PREALLOC_ARRAY_CAPACITY {
                Vec::with_capacity(length)
            } else {
                Vec::new()
            };
            return Self::with_dense_storage(seed, empty, length);
        }
        Self::with_storage(seed, elements, length, holes)
    }
    fn with_dense_storage(
        seed: Rc<super::layout::NamedStorage>,
        elements: Vec<Value>,
        length: usize,
    ) -> Self {
        let domain = seed.domain().clone();
        let data = ArrayData {
            seed: Cell::new(Some(seed)),
            elements: RefCell::new(elements),
            state: PackedState::new(length),
            cold: OnceCell::new(),
        };
        crate::diagnostics::count!(property_array_seed_headers);
        let array = Self(HeapRc::new(data));
        domain.gc().register_array(&array);
        array
    }
    #[cold]
    #[inline(never)]
    fn with_storage(
        seed: Rc<super::layout::NamedStorage>,
        elements: Vec<Value>,
        length: usize,
        holes: HoleSet,
    ) -> Self {
        let domain = seed.domain().clone();
        let data = ArrayData {
            seed: Cell::new(Some(seed)),
            elements: RefCell::new(elements),
            state: PackedState::new(length),
            cold: OnceCell::new(),
        };
        if !holes.is_empty() {
            *data.cold().holes.borrow_mut() = holes;
            data.state.set_has_holes(true);
        }
        crate::diagnostics::count!(property_array_seed_headers);
        let array = Self(HeapRc::new(data));
        domain.gc().register_array(&array);
        array
    }

    pub(crate) fn strong_count(&self) -> usize {
        HeapRc::strong_count(&self.0)
    }

    pub(crate) fn domain(&self) -> Option<crate::property::atom::AtomDomain> {
        if let Some(named) = self.0.materialized_named() {
            return named.try_borrow().ok().map(|s| s.domain().clone());
        }
        let seed = self.0.seed.take();
        let domain = seed.as_ref().map(|s| s.domain().clone());
        self.0.seed.set(seed);
        domain
    }

    pub(crate) fn arm_orphan_sweep(&self) {
        self.0.state.set_orphan_sweep(true);
    }

    #[inline]
    pub(crate) fn is_in_domain(&self, domain: &crate::property::atom::AtomDomain) -> bool {
        if let Some(cold) = self.0.cold.get()
            && let Some(named) = cold.named.get()
        {
            return named
                .try_borrow()
                .map_or(true, |store| store.domain().ptr_eq(domain));
        }
        let Some(seed) = self.0.seed.take() else {
            return true;
        };
        let matches = seed
            .try_domain()
            .is_none_or(|seed_domain| seed_domain.ptr_eq(domain));
        self.0.seed.set(Some(seed));
        matches
    }

    #[cold]
    pub(crate) fn atom_domain(&self) -> Option<crate::property::atom::AtomDomain> {
        if let Some(cold) = self.0.cold.get()
            && let Some(named) = cold.named.get()
        {
            return named.try_borrow().ok().map(|store| store.domain().clone());
        }
        let seed = self.0.seed.take()?;
        let domain = seed.try_domain().cloned();
        self.0.seed.set(Some(seed));
        domain
    }

    pub(crate) fn visit_gc_edges(&self, visitor: &mut crate::gc::GcVisitor<'_>) {
        if let Ok(elements) = self.0.elements.try_borrow() {
            for element in elements.iter() {
                visitor.visit_value(element);
            }
        }
        if let Some(private) = self.0.cold_if_present().and_then(|c| c.private.get()) {
            visitor.visit_private_storage(private);
        }
        if let Some(named) = self.0.materialized_named() {
            if let Ok(store) = named.try_borrow() {
                store.visit_gc_edges(visitor);
            }
        } else {
            let guard = SeedRead {
                cell: &self.0.seed,
                value: self.0.seed.take(),
            };
            if let Some(seed) = &guard.value {
                visitor.visit_named_storage(seed);
            }
        }
    }

    /// Returns the array's private-name storage, creating it on first use.
    pub(crate) fn private_storage(&self) -> crate::private::PrivateStorage {
        self.0
            .cold()
            .private
            .get_or_init(crate::private::PrivateStorage::new)
            .clone()
    }

    pub(crate) fn clear_cycle_edges(&self, pending: &mut Vec<Value>) {
        self.0.state.set_orphan_sweep(false);
        if let Ok(mut elements) = self.0.elements.try_borrow_mut() {
            defer_children(&mut elements, pending);
            elements.clear();
        }
        self.0.state.set_length(0);
        if let Some(cold) = self.0.cold_if_present() {
            if let Ok(mut holes) = cold.holes.try_borrow_mut() {
                holes.clear();
                self.0.state.set_has_holes(false);
            }
            if let Some(named) = self.0.materialized_named()
                && let Ok(mut store) = named.try_borrow_mut()
            {
                store.clear_cycle_edges(pending);
                self.0.state.set_has_indexed_named(false);
            }
            if let Some(private) = cold.private.get() {
                private.clear_cycle_edges(pending);
            }
        }
        if let Some(seed) = self.0.seed.take() {
            crate::diagnostics::count!(property_array_seed_releases);
            if let Some(mut seed) = Rc::into_inner(seed) {
                seed.defer_children(pending);
            }
        }
    }

    pub(crate) fn ptr_eq(&self, other: &Self) -> bool {
        HeapRc::ptr_eq(&self.0, &other.0)
    }

    /// Identity of the shared storage, for hashing this reference as a key.
    pub(crate) fn address(&self) -> usize {
        HeapRc::as_ptr(&self.0) as usize
    }

    #[inline(always)]
    pub(crate) fn gc_slot(&self) -> u32 {
        HeapRc::gc_slot(&self.0)
    }

    #[inline(always)]
    pub(crate) fn set_gc_slot(&self, slot: u32) {
        HeapRc::set_gc_slot(&self.0, slot);
    }

    pub(crate) fn len(&self) -> usize {
        self.0.state.length()
    }

    pub(crate) fn get(&self, index: usize) -> Option<Value> {
        if self.0.has_hole(index) {
            return None;
        }
        self.0.elements.borrow().get(index).cloned()
    }

    pub(crate) fn has_index(&self, index: usize) -> bool {
        index < self.0.elements.borrow().len() && !self.0.has_hole(index)
    }

    #[inline(always)]
    pub(crate) fn has_property_at_index(&self, index: usize) -> bool {
        self.0.has_property_at_index(index)
    }

    #[inline]
    pub(crate) fn property_at_index(&self, index: usize) -> Option<Property> {
        if !self.0.state.has_indexed_named() {
            return None;
        }
        let store = self.0.named_store()?;
        let mut digits = [0_u8; std::mem::size_of::<usize>() * 3];
        store.get_text(format_array_index(index, &mut digits))
    }

    pub(crate) fn present_indices(&self) -> Vec<usize> {
        let len = self.0.state.length();
        let dense_len = self.0.elements.borrow().len();
        let mut indices: Vec<_> = (0..dense_len)
            .filter(|index| !self.0.has_hole(*index))
            .collect();
        if let Some(_cold) = self.0.cold_if_present() {
            indices.extend(
                self.0
                    .named_js_keys()
                    .into_iter()
                    .filter_map(|key| key.as_ascii().and_then(array_index_property_key))
                    .filter(|index| *index < len),
            );
        }
        indices.sort_unstable();
        indices.dedup();
        indices
    }

    pub(crate) fn property(&self, key: &str) -> Option<Property> {
        self.with_named(|s| s.and_then(|s| s.get_text(key)))
    }

    pub(crate) fn property_js(&self, key: &crate::JsString) -> Option<Property> {
        self.with_named(|s| s.and_then(|s| s.get_js_string(key)))
    }

    pub(crate) fn symbol_property(&self, symbol: &ObjectRef) -> Option<Property> {
        self.own_symbol_property(symbol)
    }

    #[cfg(test)]
    pub(crate) fn to_vec(&self) -> Vec<Value> {
        self.0.elements.borrow().clone()
    }

    #[inline(always)]
    pub(crate) fn has_holes_or_indexed_named(&self) -> bool {
        self.0.state.has_holes_or_indexed_named()
    }

    /// Clones materialized prefix elements and pads with `undefined` up to
    /// `length` when the array has no holes or own indexed descriptors.
    pub(crate) fn clone_implicit_tail_values(&self, length: usize) -> Option<Vec<Value>> {
        if self.0.state.has_holes_or_indexed_named() || length > MAX_DENSE_STORAGE_LENGTH {
            return None;
        }
        let elements = self.0.elements.try_borrow().ok()?;
        let copy_len = elements.len().min(length);
        let mut out = Vec::with_capacity(length);
        for value in &elements[..copy_len] {
            out.push(crate::bytecode::frame_bank::clone_value_fast(value));
        }
        out.resize(length, Value::undefined());
        Some(out)
    }

    pub(crate) fn pop(&self) -> Option<Value> {
        let mut removed_named = None;
        let popped = {
            let mut elements = self.0.elements.borrow_mut();
            let index = self.0.state.length().checked_sub(1)?;
            self.0.state.set_length(index);
            let was_hole = if self.0.state.has_holes()
                && let Some(cold) = self.0.cold_if_present()
            {
                let mut holes = cold.holes.borrow_mut();
                let removed = holes.remove(index);
                if removed && holes.is_empty() {
                    self.0.state.set_has_holes(false);
                }
                removed
            } else {
                false
            };
            if self.0.state.has_indexed_named()
                && let Some(named) = self.0.materialized_named()
            {
                let mut digits = [0_u8; std::mem::size_of::<usize>() * 3];
                let key = format_array_index(index, &mut digits);
                let mut store = named.borrow_mut();
                removed_named = store.remove_text(key);
                if removed_named.is_some() {
                    self.0
                        .state
                        .set_has_indexed_named(store.has_any_array_index());
                }
            }
            if index + 1 == elements.len() {
                let value = elements.pop();
                if self.0.state.has_holes()
                    && let Some(cold) = self.0.cold_if_present()
                {
                    let mut holes = cold.holes.borrow_mut();
                    while let Some(last) = elements.len().checked_sub(1) {
                        if holes.remove(last) {
                            elements.pop();
                        } else {
                            break;
                        }
                    }
                    if holes.is_empty() {
                        self.0.state.set_has_holes(false);
                    }
                }
                if was_hole { None } else { value }
            } else {
                None
            }
        };
        drop(removed_named);
        #[cfg(debug_assertions)]
        self.0.debug_assert_state_invariants();
        popped
    }

    /// Moves `values` directly into a fully dense, writable array's storage,
    /// releasing the `elements` `RefCell` borrow before dropping the displaced
    /// vector. Returns `Err(values)` unchanged if any descriptor or hole hazard
    /// prevents direct replacement.
    pub(crate) fn replace_dense_elements_owned(
        &self,
        values: Vec<Value>,
    ) -> Result<(), Vec<Value>> {
        if self.0.state.has_holes_or_indexed_named() || self.0.state.frozen() {
            return Err(values);
        }
        let Ok(mut elements) = self.0.elements.try_borrow_mut() else {
            return Err(values);
        };
        if elements.len() != self.0.state.length() || elements.len() != values.len() {
            return Err(values);
        }
        let old = std::mem::replace(&mut *elements, values);
        drop(elements);
        drop(old);
        Ok(())
    }

    /// Defines `values` as own data elements from index `start`, as
    /// CreateDataPropertyOrThrow at each index would, when nothing can
    /// intercept or refuse a definition: no recorded holes or own indexed
    /// descriptors (a definition never consults the prototype), extensible,
    /// and `start` at the dense end of storage or, for an array of only
    /// holes, at zero with `values` filling it. `false`, with the array
    /// unchanged, otherwise.
    pub(crate) fn define_plain_elements(&self, start: usize, values: &[Value]) -> bool {
        if !self.0.state.can_fast_define_plain_dense() {
            return false;
        }
        let Ok(mut elements) = self.0.elements.try_borrow_mut() else {
            return false;
        };
        let length = self.0.state.length();
        let appends = elements.len() == length && start == length;
        let fills = elements.is_empty() && start == 0 && length == values.len();
        if !appends && !fills {
            return false;
        }
        elements.extend_from_slice(values);
        self.0.state.set_length(elements.len());
        true
    }

    /// Whether the array carries no own properties beyond its dense
    /// elements, so a named read resolves on its prototype.
    pub(crate) fn has_no_own_named_properties(&self) -> bool {
        self.0.properties_are_empty()
    }

    /// Whether this array's explicit prototype slot names the supplied realm
    /// Array.prototype object. `new Array(...)` records the intrinsic object
    /// explicitly, while array literals normally use the implicit default
    /// slot; both representations have ordinary array prototype semantics.
    pub(crate) fn uses_prototype_object(&self, prototype: &ObjectRef) -> bool {
        if let Some(named) = self.0.materialized_named() {
            named.borrow().prototype_is_object(prototype)
        } else {
            self.0.with_seed(|seed| seed.prototype_is_object(prototype))
        }
    }

    /// Reads every element `0..length` directly out of dense storage as an
    /// argument list, returning `None` when a generic property lookup is needed
    /// instead. The fast path requires fully dense storage (length matches the
    /// element vector with no holes), no own indexed/length descriptors that
    /// could intercept the read, the default prototype, and that prototype owning
    /// no indexed property whose value an absent element would inherit.
    pub(crate) fn dense_argument_values(
        &self,
        env: &crate::context::Context<'_>,
    ) -> Option<Vec<Value>> {
        self.with_dense_argument_elements(env, |elements| elements.to_vec())
    }

    pub(crate) fn with_dense_argument_elements<R>(
        &self,
        _env: &crate::context::Context<'_>,
        read: impl FnOnce(&[Value]) -> R,
    ) -> Option<R> {
        self.with_plain_dense_elements(read)
    }

    /// Borrows elements `0..length` when reading each index is just a load:
    /// fully dense storage, no hole and no indexed descriptor.
    pub(crate) fn with_plain_dense_elements<R>(
        &self,
        read: impl FnOnce(&[Value]) -> R,
    ) -> Option<R> {
        if self.0.state.has_holes_or_indexed_named() {
            return None;
        }
        let elements = self.0.elements.borrow();
        if self.0.state.length() != elements.len() {
            return None;
        }
        Some(read(&elements))
    }

    /// Exposes the element vector for a structural mutation — `push`, `shift`,
    /// `unshift` — when nothing observable can intercept it.
    ///
    /// The generic algorithms those methods are specified with move elements
    /// one property at a time, formatting every index into a string. That is
    /// only observable for an exotic receiver: an array with fully dense
    /// storage, no own indexed or named descriptors, a writable length, an
    /// extensible body, and a prototype chain free of indexed properties
    /// behaves identically when its element vector is edited directly.
    ///
    /// `growth` is the largest number of elements the mutation may add; the
    /// fast path declines rather than growing past the dense-storage limit,
    /// and a growing mutation additionally requires a prototype chain that
    /// cannot intercept the new indexed properties.
    pub(crate) fn with_plain_dense_mutation<R>(
        &self,
        env: &crate::context::Context<'_>,
        growth: usize,
        mutate: impl FnOnce(&mut Vec<Value>) -> R,
    ) -> Option<R> {
        self.with_plain_dense_mutation_with_prototype(
            || crate::array_prototype(env),
            growth,
            mutate,
        )
    }

    pub(crate) fn with_plain_dense_mutation_in_realm<R>(
        &self,
        realm: &crate::function::Realm,
        growth: usize,
        mutate: impl FnOnce(&mut Vec<Value>) -> R,
    ) -> Option<R> {
        self.with_plain_dense_mutation_with_prototype(|| realm.array_prototype(), growth, mutate)
    }

    pub(crate) fn prototype_chain_intercepts_index_write(
        &self,
        env: &crate::context::Context<'_>,
    ) -> bool {
        self.prototype_chain_intercepts_index_write_with(|| crate::array_prototype(env))
    }

    fn prototype_chain_intercepts_index_write_with(
        &self,
        fallback_prototype: impl FnOnce() -> Option<ObjectRef>,
    ) -> bool {
        match self.0.prototype_override() {
            Some(Some(Prototype::Object(prototype))) => prototype.chain_intercepts_index_write(),
            Some(Some(_)) => true,
            Some(None) => false,
            None => fallback_prototype()
                .is_none_or(|prototype| prototype.chain_intercepts_index_write()),
        }
    }

    /// Fills `start..end` in-place when the array is plain dense or has an
    /// implicit `new Array(n)` tail starting at or before `start`, keeping
    /// `cold` uninitialized.
    pub(crate) fn fill_plain_dense(
        &self,
        env: &crate::context::Context<'_>,
        start: usize,
        end: usize,
        value: &Value,
    ) -> bool {
        if start >= end {
            return true;
        }
        if !self.0.state.can_fast_define_plain_dense()
            || end > self.0.state.length()
            || end > MAX_DENSE_STORAGE_LENGTH
        {
            return false;
        }
        let Ok(mut elements) = self.0.elements.try_borrow_mut() else {
            return false;
        };
        let old_len = elements.len();
        if start > old_len {
            return false;
        }
        if end > old_len && self.prototype_chain_intercepts_index_write(env) {
            return false;
        }
        let overwrite_end = end.min(old_len);
        for slot in &mut elements[start..overwrite_end] {
            *slot = value.clone();
        }
        if end > old_len {
            elements.resize(end, value.clone());
        }
        true
    }

    fn with_plain_dense_mutation_with_prototype<R>(
        &self,
        fallback_prototype: impl FnOnce() -> Option<ObjectRef>,
        growth: usize,
        mutate: impl FnOnce(&mut Vec<Value>) -> R,
    ) -> Option<R> {
        if !self.0.state.can_fast_define_plain_dense() {
            return None;
        }
        if growth > 0 && self.prototype_chain_intercepts_index_write_with(fallback_prototype) {
            return None;
        }
        let mut elements = self.0.elements.try_borrow_mut().ok()?;
        if self.0.state.length() != elements.len()
            || elements.len().checked_add(growth)? > MAX_DENSE_STORAGE_LENGTH
        {
            return None;
        }
        let result = mutate(&mut elements);
        self.0.state.set_length(elements.len());
        Some(result)
    }

    /// Whether the array has no own element or indexed descriptor at `index`:
    /// a hole in its element storage, a position past that storage -- which
    /// `new Array(n)` leaves for all of `0..n` -- or one at or past the
    /// length. A read there is answered by the prototype chain.
    pub(crate) fn index_is_absent(&self, index: usize) -> bool {
        (index >= self.0.elements.borrow().len() || self.0.has_hole(index))
            && !self.0.has_property_at_index(index)
    }

    /// Reads a present dense element when ordinary `array[index]` lookup cannot
    /// observe a different value. Unlike absent-element reads, a present own
    /// dense element always wins over the prototype chain, so unrelated holes,
    /// descriptors, and prototype overrides do not block this target-specific
    /// read. An own special descriptor at `index` still takes the generic
    /// property path; the usual descriptor representation marks a dense hole,
    /// while the explicit target-key check also protects transitional storage
    /// states without making unrelated descriptors reject the read.
    /// `direct_dense_index_value` for the common array with no cold state
    /// -- no holes and no indexed descriptors -- where an element below the
    /// storage length is present by construction: one bounds check and an
    /// inlined primitive clone. Anything else takes the full check.
    #[inline]
    pub(crate) fn plain_dense_index_value(&self, index: usize) -> Option<Value> {
        if self.0.state.has_holes_or_indexed_named() {
            return self.direct_dense_index_value(index);
        }
        let elements = self.0.elements.borrow();
        let value = elements.get(index)?;
        Some(if let Some(number) = value.as_number() {
            Value::number(number)
        } else if let Some(boolean) = value.as_boolean() {
            Value::boolean(boolean)
        } else {
            value.clone()
        })
    }

    /// Thin inline fast path for dense arrays with no holes and no own indexed
    /// descriptors (non-indexed own named properties do not block this path).
    #[cfg_attr(debug_assertions, inline(never))]
    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn direct_dense_index_fast(&self, index: usize) -> Option<Value> {
        if self.0.state.can_fast_read_dense(index)
            && let Ok(elements) = self.0.elements.try_borrow()
            && let Some(value) = elements.get(index)
        {
            return Some(value.clone());
        }
        None
    }

    /// True iff this array has no holes, no materialized own named/symbol
    /// properties (untouched `%Array.prototype%` seed), its seed is `realm`'s
    /// canonical `%Array.prototype%` seed, and every index in `0..length` is
    /// stored densely.
    #[inline]
    pub(crate) fn is_plain_dense_in_realm(&self, realm: &crate::function::Realm) -> bool {
        if self.0.state.has_holes() || self.0.state.named_materialized() {
            return false;
        }
        let Some(realm_seed) = realm.array_named_seed_ref() else {
            return false;
        };
        self.0
            .with_seed(|mine| std::ptr::eq(mine, realm_seed.as_ref()))
            && self
                .0
                .elements
                .try_borrow()
                .is_ok_and(|elems| elems.len() == self.0.state.length())
    }

    /// True iff this array has no materialized own named/symbol properties and
    /// still uses `realm`'s canonical `%Array.prototype%` seed (holes permitted).
    #[inline]
    pub(crate) fn has_default_seed_no_own_props(&self, realm: &crate::function::Realm) -> bool {
        if self.0.state.named_materialized() {
            return false;
        }
        let Some(realm_seed) = realm.array_named_seed_ref() else {
            return false;
        };
        self.0
            .with_seed(|mine| std::ptr::eq(mine, realm_seed.as_ref()))
    }

    /// Appends all dense elements into `out` in a single borrow. Caller must have
    /// verified `is_plain_dense_in_realm` (or equivalent no-cold/dense check).
    #[inline]
    pub(crate) fn clone_dense_elements_into(&self, out: &mut Vec<Value>) {
        let elements = self.0.elements.borrow();
        out.reserve(elements.len());
        for value in elements.iter() {
            out.push(crate::bytecode::frame_bank::clone_value_fast(value));
        }
    }

    /// Extracts all elements from a dense array (no holes, no own indexed
    /// descriptors, and `elements.len() == length`). Moves the backing `Vec`
    /// in O(1) when this handle is the sole owner; otherwise clones the slice
    /// in one borrow.
    #[inline]
    pub(crate) fn try_take_plain_dense_elements(self) -> Result<Vec<Value>, Self> {
        if self.0.state.has_holes_or_indexed_named() {
            return Err(self);
        }
        let len = self.0.state.length();
        let taken = {
            let Ok(mut elements) = self.0.elements.try_borrow_mut() else {
                return Err(self);
            };
            if elements.len() != len {
                None
            } else if self.is_last_reference() {
                let taken = std::mem::take(&mut *elements);
                self.0.state.set_length(0);
                Some(taken)
            } else {
                let mut out = Vec::with_capacity(len);
                for value in elements.iter() {
                    out.push(crate::bytecode::frame_bank::clone_value_fast(value));
                }
                Some(out)
            }
        };
        match taken {
            Some(values) => Ok(values),
            None => Err(self),
        }
    }

    pub(crate) fn direct_dense_index_value(&self, index: usize) -> Option<Value> {
        if index >= self.0.state.length() {
            return None;
        }
        if self.0.state.has_holes() && self.0.has_hole(index) {
            return None;
        }
        if self.0.state.has_indexed_named() && self.0.named_property_at_index(index) {
            return None;
        }
        self.0
            .elements
            .borrow()
            .get(index)
            .map(crate::bytecode::frame_bank::clone_value_fast)
    }

    /// Temporarily exposes fully dense, writable indexed storage to a
    /// semantics-preserving numeric loop accelerator.
    ///
    /// The closure must not call back into JavaScript or access this array:
    /// `elements` is mutably borrowed for its whole duration. Prototype state
    /// is deliberately irrelevant because every index in `0..length` is a
    /// present own data property. Sealed/non-extensible arrays and arrays with
    /// a non-writable length still permit overwriting those existing elements;
    /// frozen arrays do not.
    pub(crate) fn with_dense_writable_elements<R>(
        &self,
        mutate: impl FnOnce(&mut [Value]) -> R,
    ) -> Option<R> {
        if self.0.state.frozen() || self.0.state.has_holes_or_indexed_named() {
            return None;
        }
        let mut elements = self.0.elements.try_borrow_mut().ok()?;
        if self.0.state.length() != elements.len() {
            return None;
        }
        Some(mutate(&mut elements))
    }

    /// Temporarily exposes several distinct dense arrays to one numeric loop
    /// region. Every receiver is validated before any element borrow is
    /// returned, and duplicate object identities fail closed so the caller
    /// never has to account for cross-receiver aliasing. A borrow conflict on
    /// any receiver releases earlier leases without invoking `mutate`.
    pub(crate) fn with_distinct_dense_writable_elements<'a, R>(
        arrays: &'a [Self],
        mutate: impl FnOnce(&mut [RefMut<'a, Vec<Value>>]) -> R,
    ) -> Option<R> {
        for (index, array) in arrays.iter().enumerate() {
            if arrays[..index]
                .iter()
                .any(|existing| existing.ptr_eq(array))
                || array.0.state.frozen()
                || array.0.state.has_holes_or_indexed_named()
            {
                return None;
            }
        }

        let mut elements = Vec::with_capacity(arrays.len());
        for array in arrays {
            let lease = array.0.elements.try_borrow_mut().ok()?;
            if array.0.state.length() != lease.len() {
                return None;
            }
            elements.push(lease);
        }
        Some(mutate(&mut elements))
    }

    /// Temporarily leases one implicit hole tail for append-only writes and
    /// every other receiver for fully-dense reads.
    ///
    /// The writer must be an extensible ordinary Array whose materialized
    /// prefix has neither holes nor special indexed descriptors. `start_index`
    /// must equal that prefix length and remain below the array's existing
    /// logical length, so the closure can only materialize existing holes and
    /// must not change `length`. A non-writable length is therefore safe: an
    /// indexed property below the current length does not invoke
    /// ArraySetLength. The caller must separately guard the writer's effective
    /// prototype chain because that requires realm/VM state.
    ///
    /// The writer may not alias a readable receiver. Read/read aliases are
    /// allowed. All structural checks and element borrows finish before
    /// `mutate` runs; any conflict releases prior borrows and fails closed.
    pub(crate) fn with_dense_hole_tail_append_and_readable_elements<'a, R>(
        arrays: &'a [Self],
        writer_receiver: usize,
        start_index: usize,
        mutate: impl FnOnce(&mut Vec<Value>, &[Ref<'a, Vec<Value>>], usize) -> R,
    ) -> Option<R> {
        let writer = arrays.get(writer_receiver)?;
        if arrays
            .iter()
            .enumerate()
            .any(|(receiver, array)| receiver != writer_receiver && writer.ptr_eq(array))
            || !writer.0.state.extensible()
            || writer.0.state.frozen()
            || writer.0.state.has_holes_or_indexed_named()
            || start_index >= MAX_DENSE_STORAGE_LENGTH
        {
            return None;
        }
        for (receiver, array) in arrays.iter().enumerate() {
            if receiver == writer_receiver {
                continue;
            }
            if array.0.state.has_holes_or_indexed_named() {
                return None;
            }
        }

        let logical_length = writer.0.state.length();
        let mut writer_elements = writer.0.elements.try_borrow_mut().ok()?;
        if writer_elements.len() != start_index || start_index >= logical_length {
            return None;
        }

        let mut readable_elements = Vec::with_capacity(arrays.len().saturating_sub(1));
        for (receiver, array) in arrays.iter().enumerate() {
            if receiver == writer_receiver {
                continue;
            }
            let elements = array.0.elements.try_borrow().ok()?;
            if array.0.state.length() != elements.len() {
                return None;
            }
            readable_elements.push(elements);
        }

        let result = mutate(&mut writer_elements, &readable_elements, logical_length);
        debug_assert_eq!(writer.0.state.length(), logical_length);
        Some(result)
    }

    /// Temporarily exposes fully dense indexed storage to a pure read-only
    /// accelerator. The closure must not call back into JavaScript or access
    /// this array while the element borrow is live. Prototype state is
    /// deliberately irrelevant: every index in `0..length` is a present own
    /// data property, so an inherited getter cannot intercept these reads.
    pub(crate) fn with_dense_readable_elements<R>(
        &self,
        read: impl FnOnce(&[Value]) -> R,
    ) -> Option<R> {
        if self.0.state.has_holes_or_indexed_named() {
            return None;
        }
        let elements = self.0.elements.try_borrow().ok()?;
        if self.0.state.length() != elements.len() {
            return None;
        }
        Some(read(&elements))
    }

    /// Temporarily exposes several dense arrays to one pure read-only region.
    /// Receiver aliases are deliberately allowed because shared element
    /// borrows observe the same immutable storage safely. Every receiver is
    /// validated and borrowed before `read` runs; a mutable-borrow conflict on
    /// any receiver releases earlier leases and fails closed.
    pub(crate) fn with_dense_readable_element_sets<'a, R>(
        arrays: &'a [Self],
        read: impl FnOnce(&[Ref<'a, Vec<Value>>]) -> R,
    ) -> Option<R> {
        for array in arrays {
            if array.0.state.has_holes_or_indexed_named() {
                return None;
            }
        }

        let mut elements = Vec::with_capacity(arrays.len());
        for array in arrays {
            let lease = array.0.elements.try_borrow().ok()?;
            if array.0.state.length() != lease.len() {
                return None;
            }
            elements.push(lease);
        }
        Some(read(&elements))
    }

    /// An existing own dense writable data element shadows every prototype.
    /// A target hole or named indexed descriptor retains ordinary [[Set]].
    /// Thin inline overwrite for dense, non-frozen arrays with no holes and no
    /// own indexed descriptors (non-indexed own named properties are allowed).
    #[cfg_attr(debug_assertions, inline(never))]
    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn try_overwrite_dense_index_fast(&self, index: usize, value: &Value) -> bool {
        if self.0.state.can_fast_overwrite_dense(index)
            && let Ok(mut elements) = self.0.elements.try_borrow_mut()
            && let Some(target) = elements.get_mut(index)
        {
            let old = std::mem::replace(target, value.clone());
            drop(elements);
            crate::bytecode::frame_bank::drop_value_cold_if_heap(old);
            return true;
        }
        false
    }

    pub(crate) fn try_overwrite_dense_index(&self, index: usize, value: &Value) -> bool {
        if index > MAX_ARRAY_INDEX
            || self.0.state.frozen()
            || index >= self.0.state.length()
            || self.0.has_hole(index)
            || self.0.has_property_at_index(index)
        {
            return false;
        }
        let Ok(mut elements) = self.0.elements.try_borrow_mut() else {
            return false;
        };
        let Some(target) = elements.get_mut(index) else {
            return false;
        };
        let cloned = crate::bytecode::frame_bank::clone_value_fast(value);
        let old = std::mem::replace(target, cloned);
        drop(elements);
        crate::bytecode::frame_bank::drop_value_cold_if_heap(old);
        true
    }

    #[inline(always)]
    pub(crate) fn try_overwrite_dense_index_owned(
        &self,
        index: usize,
        value: Value,
    ) -> Result<(), Value> {
        if index > MAX_ARRAY_INDEX
            || self.0.state.frozen()
            || index >= self.0.state.length()
            || self.0.has_hole(index)
            || self.0.has_property_at_index(index)
        {
            return Err(value);
        }
        let Ok(mut elements) = self.0.elements.try_borrow_mut() else {
            return Err(value);
        };
        let Some(target) = elements.get_mut(index) else {
            return Err(value);
        };
        let old = std::mem::replace(target, value);
        drop(elements);
        crate::bytecode::frame_bank::drop_value_cold_if_heap(old);
        Ok(())
    }

    pub(crate) fn dense_index_store_eligible(&self, index: usize) -> bool {
        if index >= MAX_DENSE_STORAGE_LENGTH
            || self.0.state.frozen()
            || (index >= self.0.state.length() && !self.0.state.length_writable())
        {
            return false;
        }
        // A non-writable length blocks only stores that would extend the
        // array. Materializing a hole below the existing logical length leaves
        // the length descriptor untouched and remains an ordinary indexed set.
        // An index below `length` can still be a hole, and filling that hole
        // creates a new own property. Non-extensible arrays may overwrite an
        // existing dense element, but they may not materialize a hole merely
        // because dense storage has a placeholder at that position.
        if !self.0.state.extensible() && !self.has_index(index) {
            return false;
        }
        !self.0.has_property_at_index(index)
    }

    /// Whether `CreateDataProperty` for `index` can be represented as a dense
    /// element write. This is stricter than ordinary array assignment: it only
    /// accepts mutable, extensible arrays without own special descriptors at
    /// the target index, so callers can fall back to the generic descriptor
    /// path whenever a failure or descriptor-preserving overwrite is possible.
    pub(crate) fn dense_data_property_eligible(&self, index: usize) -> bool {
        if index > MAX_ARRAY_INDEX
            || index >= MAX_DENSE_STORAGE_LENGTH
            || self.0.state.frozen()
            || self.0.state.sealed()
            || !self.0.state.extensible()
            || !self.0.state.length_writable()
        {
            return false;
        }
        !self.0.has_property_at_index(index)
    }

    /// Writes `value` to own property `index`, preserving any existing
    /// descriptor attributes in cold named storage and enforcing extensibility,
    /// non-writable `length`, and frozen invariants. Returns whether the write
    /// succeeded.
    #[must_use]
    pub(crate) fn set(&self, index: usize, value: Value) -> bool {
        if index > MAX_ARRAY_INDEX {
            return self.set_property(index.to_string(), value);
        }
        if self.0.state.has_indexed_named()
            && let Some(named) = self.0.materialized_named()
        {
            let mut digits = [0_u8; std::mem::size_of::<usize>() * 3];
            let key = format_array_index(index, &mut digits);
            let mut properties = named.borrow_mut();
            match properties.write_existing_data(key, &value, |_| true) {
                super::OwnDataPropertyWrite::Written => return true,
                super::OwnDataPropertyWrite::ReadOnly => return false,
                super::OwnDataPropertyWrite::NeedsSlowPath => {
                    if properties.contains_text(key) {
                        return false;
                    }
                }
            }
        }
        let displaced = {
            let mut elements = self.0.elements.borrow_mut();
            if index < elements.len() && !self.0.has_hole(index) {
                if self.0.state.frozen() {
                    return false;
                }
                let old = std::mem::replace(&mut elements[index], value);
                drop(elements);
                crate::bytecode::frame_bank::drop_value_cold_if_heap(old);
                return true;
            }
            if !self.0.state.extensible() {
                return false;
            }
            let grows_length = index >= self.0.state.length();
            if grows_length && !self.0.state.length_writable() {
                return false;
            }
            if index >= MAX_DENSE_STORAGE_LENGTH {
                drop(elements);
                let mut digits = [0_u8; std::mem::size_of::<usize>() * 3];
                let key = format_array_index(index, &mut digits);
                {
                    let mut store = self.0.named_store_mut();
                    store.insert_text(key, Property::enumerable(value));
                    self.0.state.set_has_indexed_named(true);
                }
                if grows_length {
                    self.0.state.set_length(index + 1);
                }
                #[cfg(debug_assertions)]
                self.0.debug_assert_state_invariants();
                return true;
            }
            let displaced = if index >= elements.len() {
                let old_len = elements.len();
                elements.resize(index + 1, Value::undefined());
                if old_len < index {
                    self.0
                        .cold()
                        .holes
                        .borrow_mut()
                        .extend_range(old_len, index);
                    self.0.state.set_has_holes(true);
                }
                None
            } else {
                if self.0.state.has_holes()
                    && let Some(cold) = self.0.cold_if_present()
                {
                    let mut holes = cold.holes.borrow_mut();
                    if holes.remove(index) && holes.is_empty() {
                        self.0.state.set_has_holes(false);
                    }
                }
                Some(std::mem::replace(&mut elements[index], Value::undefined()))
            };
            elements[index] = value;
            if grows_length {
                self.0.state.set_length(index + 1);
            }
            displaced
        };
        drop(displaced);
        #[cfg(debug_assertions)]
        self.0.debug_assert_state_invariants();
        true
    }

    pub(crate) fn delete_index(&self, index: usize) -> bool {
        let mut removed_named = None;
        if self.0.state.has_indexed_named()
            && let Some(named) = self.0.materialized_named()
        {
            let mut digits = [0_u8; std::mem::size_of::<usize>() * 3];
            let key = format_array_index(index, &mut digits);
            let mut properties = named.borrow_mut();
            if properties
                .get_text(key)
                .is_some_and(|property| !property.configurable)
            {
                return false;
            }
            removed_named = properties.remove_text(key);
            if removed_named.is_some() {
                self.0
                    .state
                    .set_has_indexed_named(properties.has_any_array_index());
            }
        }
        drop(removed_named);
        // A present dense element on a sealed/frozen array is non-configurable
        // (its descriptor is synthesized from these flags), so its deletion is
        // rejected even without a `properties` map entry.
        if self.0.state.sealed() && self.has_index(index) {
            return false;
        }
        let displaced = {
            let mut elements = self.0.elements.borrow_mut();
            let len = elements.len();
            if index < len {
                if index + 1 == len {
                    let old = elements.pop();
                    if self.0.state.has_holes()
                        && let Some(cold) = self.0.cold_if_present()
                    {
                        let mut holes = cold.holes.borrow_mut();
                        holes.remove(index);
                        while let Some(last) = elements.len().checked_sub(1) {
                            if holes.remove(last) {
                                elements.pop();
                            } else {
                                break;
                            }
                        }
                        if holes.is_empty() {
                            self.0.state.set_has_holes(false);
                        }
                    }
                    old
                } else {
                    let old = std::mem::replace(&mut elements[index], Value::undefined());
                    self.0.cold().holes.borrow_mut().insert(index);
                    self.0.state.set_has_holes(true);
                    Some(old)
                }
            } else {
                None
            }
        };
        drop(displaced);
        #[cfg(debug_assertions)]
        self.0.debug_assert_state_invariants();
        true
    }

    pub(crate) fn delete_indices_from(&self, length: usize) -> Option<usize> {
        if !self.0.state.sealed() && !self.0.state.has_indexed_named() {
            let displaced = {
                let mut elements = self.0.elements.borrow_mut();
                let displaced = if length < elements.len() {
                    elements.split_off(length)
                } else {
                    Vec::new()
                };
                if self.0.state.has_holes()
                    && let Some(cold) = self.0.cold_if_present()
                {
                    let mut holes = cold.holes.borrow_mut();
                    holes.retain_below(length);
                    while let Some(last) = elements.len().checked_sub(1) {
                        if holes.remove(last) {
                            elements.pop();
                        } else {
                            break;
                        }
                    }
                    if holes.is_empty() {
                        self.0.state.set_has_holes(false);
                    }
                }
                displaced
            };
            drop(displaced);
            #[cfg(debug_assertions)]
            self.0.debug_assert_state_invariants();
            return None;
        }

        // ES2025 10.4.2.4 step 17 deletes indices in strictly descending order
        // and stops at the first non-configurable property. Visit cold named
        // indices `>= dense_len` first (highest down to `dense_len`), then walk
        // `(length..dense_len).rev()` which visits both dense and cold entries
        // below `dense_len` in exact descending order.
        let dense_len = self.0.elements.borrow().len();
        if self.0.state.has_indexed_named() {
            let min_above = length.max(dense_len);
            let mut high_sparse_indices: Vec<_> = self
                .0
                .named_js_keys()
                .into_iter()
                .filter_map(|key| key.as_ascii().and_then(array_index_property_key))
                .filter(|index| *index >= min_above && *index <= MAX_ARRAY_INDEX)
                .collect();
            high_sparse_indices.sort_unstable();
            high_sparse_indices.reverse();
            for index in high_sparse_indices {
                if !self.delete_index(index) {
                    return Some(index + 1);
                }
            }
        }
        if length < dense_len {
            for index in (length..dense_len).rev() {
                if !self.delete_index(index) {
                    return Some(index + 1);
                }
            }
        }
        None
    }

    pub(crate) fn is_extensible(&self) -> bool {
        self.0.state.extensible()
    }

    pub(crate) fn has_own_symbol_property(&self, symbol: &ObjectRef) -> bool {
        self.own_symbol_property(symbol).is_some()
    }

    pub(crate) fn is_length_writable(&self) -> bool {
        self.0.state.length_writable()
    }

    pub(crate) fn set_length_writable(&self, writable: bool) {
        self.0.state.set_length_writable(writable);
    }

    pub(crate) fn prevent_extensions(&self) {
        self.0.state.set_extensible(false);
    }

    pub(crate) fn seal(&self) {
        self.prevent_extensions();
        if let Some(named) = self.0.materialized_named() {
            named.borrow_mut().transform_descriptors(false);
        }
        self.0.state.set_sealed(true);
    }

    pub(crate) fn is_sealed(&self) -> bool {
        !self.0.state.extensible() && self.0.state.sealed()
    }

    pub(crate) fn freeze(&self) {
        self.seal();
        if let Some(named) = self.0.materialized_named() {
            named.borrow_mut().transform_descriptors(true);
        }
        self.0.state.set_frozen(true);
        self.0.state.set_length_writable(false);
    }

    pub(crate) fn is_frozen(&self) -> bool {
        !self.0.state.extensible() && self.0.state.sealed() && self.0.state.frozen()
    }

    pub(crate) fn prototype_slot_override(&self) -> Option<Option<Prototype>> {
        self.0.prototype_override()
    }

    /// The effective [[Prototype]] slot, preserving array/function/proxy
    /// identities and resolving the implicit realm Array.prototype only when
    /// no explicit override is present.
    pub(crate) fn effective_prototype_slot(
        &self,
        env: &crate::context::Context<'_>,
    ) -> Option<Prototype> {
        self.prototype_slot_override()
            .unwrap_or_else(|| crate::array_prototype(env).map(Prototype::Object))
    }

    pub(crate) fn own_symbol_property(&self, symbol: &ObjectRef) -> Option<Property> {
        let store = self.0.named_store()?;
        let key = store.domain().find_symbol(symbol)?;
        store.get(&key).expect("own domain")
    }
}

/// Formats the canonical decimal spelling of an array index into a stack buffer
/// so cold named-store probes and writes avoid a heap allocation.
fn format_array_index(index: usize, digits: &mut [u8; std::mem::size_of::<usize>() * 3]) -> &str {
    let mut cursor = digits.len();
    let mut remaining = index;
    loop {
        cursor -= 1;
        digits[cursor] = b'0' + (remaining % 10) as u8;
        remaining /= 10;
        if remaining == 0 {
            break;
        }
    }
    std::str::from_utf8(&digits[cursor..]).expect("decimal array indices are valid UTF-8")
}

/// Parses an ECMAScript Array Index property key directly from Latin-1 bytes
/// without UTF-8 validation or formatting.
#[inline]
pub(crate) fn array_index_from_latin1_bytes(bytes: &[u8]) -> Option<usize> {
    if bytes.is_empty() || bytes.len() > 10 || (bytes[0] == b'0' && bytes.len() > 1) {
        return None;
    }
    let mut index: u32 = 0;
    for &byte in bytes {
        let digit = byte.wrapping_sub(b'0');
        if digit > 9 {
            return None;
        }
        index = index.checked_mul(10)?.checked_add(u32::from(digit))?;
    }
    (index < u32::MAX).then_some(index as usize)
}

/// Parses an ECMAScript Array Index property key directly from a [`JsString`]
/// without running UTF-8 validation (`as_ascii()` / `from_utf8`).
#[inline]
pub(crate) fn array_index_property_key_js(key: &crate::JsString) -> Option<usize> {
    match key.units() {
        crate::value::StringUnits::Latin1(bytes) => array_index_from_latin1_bytes(bytes),
        crate::value::StringUnits::Wide(_) => None,
    }
}

/// Parses an ECMAScript Array Index property key. Numeric-looking strings
/// such as `"01"`, `"1e0"`, and `"4294967295"` are ordinary string keys:
/// only the canonical decimal spelling of a uint32 below 2^32 - 1 is indexed.
#[inline]
pub(crate) fn array_index_property_key(key: &str) -> Option<usize> {
    array_index_from_latin1_bytes(key.as_bytes())
}

impl fmt::Debug for ArrayRef {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ArrayRef")
            .field("len", &self.0.state.length())
            .finish()
    }
}

#[cfg(target_pointer_width = "64")]
const _: () = {
    assert!(std::mem::size_of::<ArrayData>() == 56);
    assert!(std::mem::size_of::<ArrayColdData>() == 40);
};

#[cfg(test)]
mod tests;
