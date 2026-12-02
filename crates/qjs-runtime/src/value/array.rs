//! Array storage: `ArrayRef`.
//!
//! Indexed elements live in a dense Vec with separate logical length. Holes
//! stay cold; a realm-shared empty seed owns the explicit prototype/layout.
//! Named mutation moves the authority cold; holes alone keep their own payload.
//! Pure probes allocate nothing, and dense
//! reads must exclude holes.

mod named;
mod state;
use named::SeedRead;
use state::PackedState;

use std::{
    cell::{Cell, OnceCell, Ref, RefCell, RefMut},
    collections::BTreeSet,
    fmt,
    rc::Rc,
};

use super::{ObjectRef, Property, Prototype, Value};

pub(crate) const MAX_DENSE_STORAGE_LENGTH: usize = 1_000_000;
const MAX_ARRAY_INDEX: usize = u32::MAX as usize - 1;

/// Result of [`ArrayRef::direct_dense_index_fast`], kept split between `f64`
/// and generic `Value` so numeric array reads avoid 15-byte overlapping stores.
pub(crate) enum DenseIndexRead {
    Number(f64),
    Other(Value),
}

/// Array storage reference.
#[derive(Clone)]
pub struct ArrayRef(Rc<ArrayData>);

/// A non-owning handle to an [`ArrayRef`], for caches.
#[derive(Clone)]
pub(crate) struct ArrayWeakRef(std::rc::Weak<ArrayData>);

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
        std::rc::Weak::ptr_eq(&self.0, &other.0)
    }
}

impl std::fmt::Debug for ArrayWeakRef {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("ArrayWeakRef(..)")
    }
}

impl ArrayRef {
    pub(crate) fn downgrade(&self) -> ArrayWeakRef {
        ArrayWeakRef(Rc::downgrade(&self.0))
    }
}

struct ArrayData {
    seed: Cell<Option<Rc<super::layout::NamedStorage>>>,
    elements: RefCell<Vec<Value>>,
    state: PackedState,
    cold: OnceCell<Box<ArrayColdData>>,
}

// An array's side of `value::teardown`: its elements are the children a
// nested chain runs through.
impl ArrayRef {
    pub(crate) fn is_last_reference(&self) -> bool {
        Rc::strong_count(&self.0) == 1
    }

    /// Drops this reference; when it was the last, the array's own
    /// children go onto `pending` first.
    pub(super) fn release_into(self, pending: &mut Vec<Value>) {
        if let Some(mut data) = Rc::into_inner(self.0) {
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

impl Drop for ArrayData {
    fn drop(&mut self) {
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
    holes: RefCell<BTreeSet<usize>>,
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
                Box::new(RefCell::new(seed.fork_empty_store()))
            })
            .borrow_mut()
    }
    fn defer_named_children(&mut self, pending: &mut Vec<Value>) {
        if let Some(cold) = self.cold.get_mut() {
            if let Some(named) = cold.named.get_mut() {
                named.get_mut().defer_children(pending);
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

    fn has_hole(&self, index: usize) -> bool {
        self.cold_if_present()
            .is_some_and(|cold| cold.holes.borrow().contains(&index))
    }

    fn holes_are_empty(&self) -> bool {
        self.cold_if_present()
            .is_none_or(|cold| cold.holes.borrow().is_empty())
    }

    fn properties_are_empty(&self) -> bool {
        self.named_store().is_none_or(|store| store.is_empty())
    }

    #[inline(always)]
    fn has_property_at_index(&self, index: usize) -> bool {
        self.materialized_named().is_some() && self.named_property_at_index(index)
    }

    #[inline(never)]
    fn named_property_at_index(&self, index: usize) -> bool {
        self.named_store().is_some_and(|properties| {
            if properties.is_empty() {
                return false;
            }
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
        Self::with_storage(realm.array_named_seed(), elements, length, BTreeSet::new())
    }
    pub(crate) fn new_with_length(realm: &crate::function::Realm, length: usize) -> Self {
        Self::with_storage(
            realm.array_named_seed(),
            Vec::new(),
            length,
            BTreeSet::new(),
        )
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
        let mut elements = self.0.elements.borrow_mut();
        if idx == elements.len() && idx < MAX_DENSE_STORAGE_LENGTH {
            elements.push(Value::Undefined);
            self.0.cold().holes.borrow_mut().insert(idx);
            self.0.state.set_length(idx + 1);
            return;
        }
        drop(elements);
        if idx < MAX_ARRAY_INDEX {
            self.0.state.set_length(idx + 1);
        }
    }
    #[cfg(test)]
    pub(crate) fn new_in_domain(
        domain: &crate::property::atom::AtomDomain,
        elements: Vec<Value>,
    ) -> Self {
        let length = elements.len();
        Self::with_storage(
            Rc::new(super::layout::NamedStorage::new(domain, None, 4)),
            elements,
            length,
            BTreeSet::new(),
        )
    }
    #[cfg(test)]
    pub(crate) fn new_with_length_in_domain(
        domain: &crate::property::atom::AtomDomain,
        length: usize,
    ) -> Self {
        Self::with_storage(
            Rc::new(super::layout::NamedStorage::new(domain, None, 4)),
            Vec::new(),
            length,
            BTreeSet::new(),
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
        let holes: BTreeSet<_> = holes.into_iter().collect();
        let all_holes = holes.len() == length && (0..length).all(|i| holes.contains(&i));
        let (elements, holes) = if all_holes {
            (Vec::new(), BTreeSet::new())
        } else {
            (elements, holes)
        };
        Self::with_storage(seed, elements, length, holes)
    }
    fn with_storage(
        seed: Rc<super::layout::NamedStorage>,
        elements: Vec<Value>,
        length: usize,
        holes: BTreeSet<usize>,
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
        }
        crate::diagnostics::count!(property_array_seed_headers);
        let array = Self(Rc::new(data));
        domain.gc().register_array(&array);
        array
    }

    pub(crate) fn strong_count(&self) -> usize {
        Rc::strong_count(&self.0)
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

    pub(crate) fn visit_gc_edges(&self, visitor: &mut crate::gc::GcVisitor<'_>) {
        if let Ok(elements) = self.0.elements.try_borrow() {
            for element in elements.iter() {
                visitor.visit_value(element);
            }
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

    pub(crate) fn clear_cycle_edges(&self, pending: &mut Vec<Value>) {
        if let Ok(mut elements) = self.0.elements.try_borrow_mut() {
            defer_children(&mut elements, pending);
            elements.clear();
        }
        self.0.state.set_length(0);
        if let Some(cold) = self.0.cold_if_present() {
            if let Ok(mut holes) = cold.holes.try_borrow_mut() {
                holes.clear();
            }
            if let Some(named) = self.0.materialized_named()
                && let Ok(mut store) = named.try_borrow_mut()
            {
                store.clear_cycle_edges(pending);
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
        Rc::ptr_eq(&self.0, &other.0)
    }

    /// Identity of the shared storage, for hashing this reference as a key.
    pub(crate) fn address(&self) -> usize {
        Rc::as_ptr(&self.0) as usize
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

    pub(crate) fn to_vec(&self) -> Vec<Value> {
        self.0.elements.borrow().clone()
    }

    pub(crate) fn pop(&self) -> Option<Value> {
        let mut elements = self.0.elements.borrow_mut();
        let index = self.0.state.length().checked_sub(1)?;
        self.0.state.set_length(index);
        if let Some(cold) = self.0.cold_if_present() {
            cold.holes.borrow_mut().remove(&index);
            if let Some(named) = self.0.materialized_named() {
                named.borrow_mut().remove_text(&index.to_string());
            }
        }
        if index + 1 == elements.len() {
            elements.pop()
        } else {
            None
        }
    }

    /// Overwrites every element of a fully dense array with `values`, as
    /// Set at each index would, when each index is a writable own data
    /// element that no descriptor or setter intercepts: no holes, no own
    /// properties, not frozen, and `values` exactly as long. `false`, with the
    /// array unchanged, otherwise.
    pub(crate) fn replace_dense_elements(&self, values: &[Value]) -> bool {
        let plain_cold = self.0.cold_if_present().is_none_or(|cold| {
            cold.holes.try_borrow().is_ok_and(|holes| holes.is_empty())
                && self.0.properties_are_empty()
        });
        if !plain_cold || self.0.state.frozen() {
            return false;
        }
        let Ok(mut elements) = self.0.elements.try_borrow_mut() else {
            return false;
        };
        if elements.len() != self.0.state.length() || elements.len() != values.len() {
            return false;
        }
        elements.clone_from_slice(values);
        true
    }

    /// Defines `values` as own data elements from index `start`, as
    /// CreateDataPropertyOrThrow at each index would, when nothing can
    /// intercept or refuse a definition: no recorded holes or own
    /// properties (a definition never consults the prototype), extensible,
    /// and `start` at the dense end of storage or, for an array of only
    /// holes, at zero with `values` filling it. `false`, with the array
    /// unchanged, otherwise.
    pub(crate) fn define_plain_elements(&self, start: usize, values: &[Value]) -> bool {
        let plain_cold = self.0.cold_if_present().is_none_or(|cold| {
            cold.holes.try_borrow().is_ok_and(|holes| holes.is_empty())
                && self.0.properties_are_empty()
        });
        if !plain_cold
            || !self.0.state.extensible()
            || self.0.state.sealed()
            || self.0.state.frozen()
            || !self.0.state.length_writable()
        {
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
        let elements = self.0.elements.borrow();
        if self.0.state.length() != elements.len() || !self.0.holes_are_empty() {
            return None;
        }
        if !self.0.properties_are_empty() {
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

    fn with_plain_dense_mutation_with_prototype<R>(
        &self,
        fallback_prototype: impl FnOnce() -> Option<ObjectRef>,
        growth: usize,
        mutate: impl FnOnce(&mut Vec<Value>) -> R,
    ) -> Option<R> {
        if self.0.state.frozen()
            || self.0.state.sealed()
            || !self.0.state.extensible()
            || !self.0.state.length_writable()
            || !self.0.holes_are_empty()
            || !self.0.properties_are_empty()
        {
            return None;
        }
        if growth > 0 {
            match self.0.prototype_override() {
                Some(Some(Prototype::Object(prototype))) => {
                    if prototype.chain_intercepts_index_write() {
                        return None;
                    }
                }
                Some(Some(_)) => return None,
                Some(None) => {}
                None => {
                    if fallback_prototype()
                        .is_none_or(|prototype| prototype.chain_intercepts_index_write())
                    {
                        return None;
                    }
                }
            }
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
        if self.0.cold.get().is_some() {
            return self.direct_dense_index_value(index);
        }
        let elements = self.0.elements.borrow();
        Some(match elements.get(index)? {
            Value::Number(number) => Value::Number(*number),
            Value::Boolean(boolean) => Value::Boolean(*boolean),
            value => value.clone(),
        })
    }

    /// Thin inline fast path for dense arrays with no cold metadata (no holes
    /// and no materialized own named properties). Returns `None` for sparse,
    /// holey, out-of-bounds, or named-property arrays so the caller falls back
    /// to the full lookup path. Splits `Number` from other `Value`s so numeric
    /// array reads store via aligned `movsd` without 15-byte enum copies.
    #[cfg_attr(debug_assertions, inline(never))]
    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn direct_dense_index_fast(&self, index: usize) -> Option<DenseIndexRead> {
        if self.0.cold.get().is_none()
            && index < self.0.state.length()
            && let Ok(elements) = self.0.elements.try_borrow()
            && let Some(value) = elements.get(index)
        {
            return Some(match value {
                Value::Number(number) => DenseIndexRead::Number(*number),
                other => {
                    DenseIndexRead::Other(crate::bytecode::frame_bank::clone_value_fast(other))
                }
            });
        }
        None
    }

    pub(crate) fn direct_dense_index_value(&self, index: usize) -> Option<Value> {
        if index >= self.0.state.length()
            || self.0.has_hole(index)
            || self.0.has_property_at_index(index)
        {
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
        if self.0.state.frozen()
            || self.0.cold_if_present().is_some_and(|cold| {
                !cold.holes.try_borrow().is_ok_and(|holes| holes.is_empty())
                    || !self.0.properties_are_empty()
            })
        {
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
                || array.0.cold_if_present().is_some_and(|cold| {
                    !cold.holes.try_borrow().is_ok_and(|holes| holes.is_empty())
                        || !array.0.properties_are_empty()
                })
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
            || start_index >= MAX_DENSE_STORAGE_LENGTH
        {
            return None;
        }
        if writer.0.cold_if_present().is_some_and(|cold| {
            !cold.holes.try_borrow().is_ok_and(|holes| holes.is_empty())
                || !writer.0.properties_are_empty()
        }) {
            return None;
        }
        for (receiver, array) in arrays.iter().enumerate() {
            if receiver == writer_receiver {
                continue;
            }
            if array.0.cold_if_present().is_some_and(|cold| {
                !cold.holes.try_borrow().is_ok_and(|holes| holes.is_empty())
                    || !array.0.properties_are_empty()
            }) {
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
        if self.0.cold_if_present().is_some_and(|cold| {
            !cold.holes.try_borrow().is_ok_and(|holes| holes.is_empty())
                || !self.0.properties_are_empty()
        }) {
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
            if array.0.cold_if_present().is_some_and(|cold| {
                !cold.holes.try_borrow().is_ok_and(|holes| holes.is_empty())
                    || !array.0.properties_are_empty()
            }) {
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
    /// Thin inline overwrite for dense, non-frozen arrays with no cold metadata
    /// (no holes and no materialized own named properties).
    #[cfg_attr(debug_assertions, inline(never))]
    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn try_overwrite_dense_index_fast(&self, index: usize, value: &Value) -> bool {
        if !self.0.state.frozen()
            && self.0.cold.get().is_none()
            && index < self.0.state.length()
            && let Ok(mut elements) = self.0.elements.try_borrow_mut()
            && let Some(target) = elements.get_mut(index)
        {
            crate::bytecode::frame_bank::copy_value_into_slot(target, value);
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
        crate::bytecode::frame_bank::store_slot(target, cloned);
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
        crate::bytecode::frame_bank::store_slot(target, value);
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
        if let Some(named) = self.0.materialized_named() {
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
        let mut elements = self.0.elements.borrow_mut();
        if index < elements.len() && !self.0.has_hole(index) {
            if self.0.state.frozen() {
                return false;
            }
            elements[index] = value;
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
            self.0
                .named_store_mut()
                .insert_text(key, Property::enumerable(value));
            if grows_length {
                self.0.state.set_length(index + 1);
            }
            return true;
        }
        if index >= elements.len() {
            let old_len = elements.len();
            elements.resize(index + 1, Value::Undefined);
            if old_len < index {
                self.0.cold().holes.borrow_mut().extend(old_len..index);
            }
        } else if let Some(cold) = self.0.cold_if_present() {
            cold.holes.borrow_mut().remove(&index);
        }
        elements[index] = value;
        if grows_length {
            self.0.state.set_length(index + 1);
        }
        true
    }

    pub(crate) fn delete_index(&self, index: usize) -> bool {
        let key = index.to_string();
        if let Some(named) = self.0.materialized_named() {
            let mut properties = named.borrow_mut();
            if properties
                .get_text(&key)
                .is_some_and(|property| !property.configurable)
            {
                return false;
            }
            properties.remove_text(&key);
        }
        // A present dense element on a sealed/frozen array is non-configurable
        // (its descriptor is synthesized from these flags), so its deletion is
        // rejected even without a `properties` map entry.
        if self.0.state.sealed() && self.has_index(index) {
            return false;
        }
        if index < self.0.elements.borrow().len() {
            self.0.cold().holes.borrow_mut().insert(index);
        }
        true
    }

    pub(crate) fn delete_indices_from(&self, length: usize) -> Option<usize> {
        let dense_len = self.0.elements.borrow().len();
        if length < dense_len {
            for index in (length..dense_len).rev() {
                if !self.delete_index(index) {
                    return Some(index + 1);
                }
            }
        }

        let mut sparse_indices: Vec<_> = self.0.cold_if_present().map_or_else(Vec::new, |_cold| {
            self.0
                .named_js_keys()
                .into_iter()
                .filter_map(|key| key.as_ascii().and_then(array_index_property_key))
                .filter(|index| *index >= length && *index <= MAX_ARRAY_INDEX)
                .collect()
        });
        sparse_indices.sort_unstable_by(|left, right| right.cmp(left));
        for index in sparse_indices {
            if !self.delete_index(index) {
                return Some(index + 1);
            }
        }
        None
    }

    pub(crate) fn set_property(&self, key: String, value: Value) -> bool {
        self.set_js_property(&crate::JsString::from(key), value)
    }

    #[must_use]
    pub(crate) fn set_js_property(&self, key: &crate::JsString, value: Value) -> bool {
        if self.0.materialized_named().is_none() && !self.0.state.extensible() {
            return false;
        }
        let mut properties = self.0.named_store_mut();
        match properties.write_existing_js_data(key, &value, |_| true) {
            super::OwnDataPropertyWrite::Written => return true,
            super::OwnDataPropertyWrite::ReadOnly => return false,
            super::OwnDataPropertyWrite::NeedsSlowPath => {}
        }
        if properties.get_js_string(key).is_none() && self.0.state.extensible() {
            properties.insert_js_string(key, Property::enumerable(value));
            return true;
        }
        false
    }

    pub(crate) fn define_property(&self, key: String, property: Property) {
        self.define_js_property(&crate::JsString::from(key), property);
    }

    pub(crate) fn define_js_property(&self, key: &crate::JsString, property: Property) {
        if let Some(index) = key.as_ascii().and_then(array_index_property_key) {
            let is_existing = self.has_index(index) || self.0.has_property_at_index(index);
            if !is_existing && !self.0.state.extensible() {
                return;
            }
            let grows_length = index >= self.0.state.length();
            if grows_length && !self.0.state.length_writable() {
                return;
            }
            if grows_length {
                self.0.state.set_length(index + 1);
            }
            if index < MAX_DENSE_STORAGE_LENGTH {
                let mut elements = self.0.elements.borrow_mut();
                if index >= elements.len() {
                    let old_len = elements.len();
                    elements.resize(index + 1, Value::Undefined);
                    self.0.cold().holes.borrow_mut().extend(old_len..=index);
                } else {
                    self.0.cold().holes.borrow_mut().insert(index);
                }
            }
        }
        self.0.named_store_mut().insert_js_string(key, property);
    }

    pub(crate) fn define_symbol_property(&self, symbol: ObjectRef, property: Property) {
        let mut store = self.0.named_store_mut();
        let key = store.domain().intern_symbol(&symbol);
        store.define(&key, property).expect("own domain");
    }

    #[cfg(test)]
    pub(crate) fn delete_property(&self, key: &str) -> bool {
        if key == "length" {
            return false;
        }
        let Some(named) = self.0.materialized_named() else {
            return true;
        };
        let mut properties = named.borrow_mut();
        if properties
            .get_text(key)
            .is_some_and(|property| !property.configurable)
        {
            return false;
        }
        properties.remove_text(key);
        true
    }

    pub(crate) fn delete_js_property(&self, key: &crate::JsString) -> bool {
        if key.eq_str("length") {
            return false;
        }
        let Some(named) = self.0.materialized_named() else {
            return true;
        };
        let mut properties = named.borrow_mut();
        if properties
            .get_js_string(key)
            .is_some_and(|property| !property.configurable)
        {
            return false;
        }
        properties.remove_js_string(key);
        true
    }

    pub(crate) fn property_keys(&self) -> Vec<crate::JsString> {
        self.0.cold_if_present().map_or_else(Vec::new, |_cold| {
            self.0
                .named_store()
                .map(|store| store.key_enumerability())
                .unwrap_or_default()
                .into_iter()
                .filter(|(key, enumerable)| key.symbol().is_none() && *enumerable)
                .map(|(key, _)| key.js_string().clone())
                .collect()
        })
    }

    pub(crate) fn property_names(&self) -> Vec<crate::JsString> {
        self.0
            .cold_if_present()
            .map_or_else(Vec::new, |_cold| self.0.named_js_keys())
    }

    pub(crate) fn set_len(&self, length: usize) {
        let mut elements = self.0.elements.borrow_mut();
        if self.0.state.frozen() || !self.0.state.length_writable() {
            return;
        }
        let old_len = self.0.state.length();
        // ArraySetLength changes the existing non-configurable `length` data
        // property. Growing it creates holes, not indexed properties, so a
        // non-extensible array may still accept a larger writable length.
        self.0.state.set_length(length);
        if length < elements.len() {
            elements.truncate(length);
        } else if length <= MAX_DENSE_STORAGE_LENGTH {
            elements.resize(length, Value::Undefined);
        }
        let mut holes = self.0.cold().holes.borrow_mut();
        holes.retain(|index| *index < length);
        if length > old_len && length <= MAX_DENSE_STORAGE_LENGTH {
            holes.extend(old_len..length);
        }
        if length < old_len {
            let mut sparse_indices: Vec<_> =
                self.0.cold_if_present().map_or_else(Vec::new, |_cold| {
                    self.0
                        .named_js_keys()
                        .into_iter()
                        .filter_map(|key| key.as_ascii().and_then(array_index_property_key))
                        .filter(|index| *index >= length && *index <= MAX_ARRAY_INDEX)
                        .collect()
                });
            sparse_indices.sort_unstable_by(|left, right| right.cmp(left));
            let Some(named) = self.0.materialized_named() else {
                return;
            };
            let mut properties = named.borrow_mut();
            for index in sparse_indices {
                let key = index.to_string();
                if properties
                    .get_text(&key)
                    .is_some_and(|property| !property.configurable)
                {
                    self.0.state.set_length(index + 1);
                    return;
                }
                properties.remove_text(&key);
            }
        }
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

    pub(crate) fn delete_own_symbol_property(&self, symbol: &ObjectRef) -> bool {
        let Some(named) = self.0.materialized_named() else {
            return true;
        };
        let mut store = named.borrow_mut();
        let Some(key) = store.domain().find_symbol(symbol) else {
            return true;
        };
        if store
            .get(&key)
            .expect("own domain")
            .is_some_and(|p| !p.configurable)
        {
            return false;
        }
        store.remove(&key).expect("own domain");
        true
    }

    pub(crate) fn own_property_symbols(&self) -> Vec<ObjectRef> {
        self.0.cold_if_present().map_or_else(Vec::new, |_cold| {
            self.0
                .named_store()
                .map(|store| store.keys())
                .unwrap_or_default()
                .into_iter()
                .filter_map(|key| key.symbol().cloned())
                .collect()
        })
    }

    pub(crate) fn set_prototype_slot(&self, prototype: Option<Prototype>) -> Result<(), ()> {
        if matches!(
            self.0.prototype_override().as_ref(),
            Some(current) if same_prototype_slot(current.as_ref(), prototype.as_ref())
        ) {
            return Ok(());
        }
        if !self.0.state.extensible() {
            return Err(());
        }
        if prototype
            .as_ref()
            .is_some_and(|prototype| prototype.would_cycle_array(self))
        {
            return Err(());
        }
        self.0.named_store_mut().set_prototype(prototype);
        Ok(())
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

/// Parses an ECMAScript Array Index property key. Numeric-looking strings
/// such as `"01"`, `"1e0"`, and `"4294967295"` are ordinary string keys:
/// only the canonical decimal spelling of a uint32 below 2^32 - 1 is indexed.
pub(crate) fn array_index_property_key(key: &str) -> Option<usize> {
    // An array index is the canonical decimal form of its value, so the key
    // must be ASCII digits with no leading zero. Checking that directly avoids
    // formatting the parsed number back into a fresh `String` to compare --
    // an allocation this function used to pay on every string-keyed array
    // property access.
    let bytes = key.as_bytes();
    if bytes.is_empty()
        || !bytes.iter().all(u8::is_ascii_digit)
        || (bytes[0] == b'0' && bytes.len() > 1)
    {
        return None;
    }
    key.parse::<u32>()
        .ok()
        .filter(|index| *index < u32::MAX)
        .map(|index| index as usize)
}

impl fmt::Debug for ArrayRef {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("ArrayRef")
            .field("len", &self.0.state.length())
            .finish()
    }
}

fn same_prototype_slot(left: Option<&Prototype>, right: Option<&Prototype>) -> bool {
    match (left, right) {
        (None, None) => true,
        (Some(left), Some(right)) => left.ptr_eq(right),
        _ => false,
    }
}

#[cfg(target_pointer_width = "64")]
const _: () = {
    assert!(std::mem::size_of::<ArrayData>() == 56);
    assert!(std::mem::size_of::<ArrayColdData>() == 40);
};

#[cfg(test)]
mod tests {
    use std::{mem, rc::Rc};

    use super::{ArrayData, ArrayRef, MAX_DENSE_STORAGE_LENGTH};
    use crate::{Property, Value};

    #[test]
    fn cloned_array_is_a_pointer_sized_shared_handle() {
        eprintln!(
            "S2 sizes: ArrayData={} ArrayColdData={}",
            mem::size_of::<ArrayData>(),
            mem::size_of::<super::ArrayColdData>()
        );
        assert_eq!(mem::size_of::<ArrayData>(), 56);
        assert_eq!(mem::size_of::<super::ArrayColdData>(), 40);
        let array = ArrayRef::new_in_domain(&crate::property::atom::AtomDomain::new(), Vec::new());
        let cloned = array.clone();

        assert!(Rc::ptr_eq(&array.0, &cloned.0));
        assert!(array.ptr_eq(&cloned));
        assert_eq!(mem::size_of::<ArrayRef>(), mem::size_of::<Rc<ArrayData>>());
    }

    #[test]
    fn distinct_dense_write_leases_fail_closed_for_aliases_and_borrow_conflicts() {
        let first = ArrayRef::new_in_domain(
            &crate::property::atom::AtomDomain::new(),
            vec![Value::Number(1.0)],
        );
        let second = ArrayRef::new_in_domain(
            &crate::property::atom::AtomDomain::new(),
            vec![Value::Number(2.0)],
        );

        let mut invoked = false;
        assert!(
            ArrayRef::with_distinct_dense_writable_elements(
                &[first.clone(), first.clone()],
                |_| invoked = true,
            )
            .is_none()
        );
        assert!(!invoked);

        let held_lease = second.0.elements.borrow_mut();
        assert!(
            ArrayRef::with_distinct_dense_writable_elements(
                &[first.clone(), second.clone()],
                |_| invoked = true,
            )
            .is_none()
        );
        assert!(!invoked);
        drop(held_lease);
        assert!(first.0.elements.try_borrow_mut().is_ok());

        assert!(
            ArrayRef::with_distinct_dense_writable_elements(
                &[first.clone(), second.clone()],
                |elements| {
                    elements[0][0] = Value::Number(3.0);
                    elements[1][0] = Value::Number(5.0);
                },
            )
            .is_some()
        );
        assert_eq!(first.get(0), Some(Value::Number(3.0)));
        assert_eq!(second.get(0), Some(Value::Number(5.0)));
    }

    #[test]
    fn dense_read_leases_allow_aliases_and_fail_closed_on_mutable_borrows() {
        let first = ArrayRef::new_in_domain(
            &crate::property::atom::AtomDomain::new(),
            vec![Value::Number(1.0)],
        );
        let second = ArrayRef::new_in_domain(
            &crate::property::atom::AtomDomain::new(),
            vec![Value::Number(2.0)],
        );

        assert_eq!(
            ArrayRef::with_dense_readable_element_sets(
                &[first.clone(), first.clone()],
                |elements| elements[0][0].clone() == elements[1][0].clone(),
            ),
            Some(true)
        );

        let held_lease = second.0.elements.borrow_mut();
        let mut invoked = false;
        assert!(
            ArrayRef::with_dense_readable_element_sets(&[first.clone(), second.clone()], |_| {
                invoked = true
            },)
            .is_none()
        );
        assert!(!invoked);
        drop(held_lease);
        assert!(second.0.elements.try_borrow_mut().is_ok());
    }

    #[test]
    fn named_probes_leave_packed_arrays_without_cold_or_value_storage() {
        let array =
            ArrayRef::new_in_domain(&crate::property::atom::AtomDomain::new(), vec![Value::Null]);
        for _ in 0..1000 {
            assert!(array.with_named(|s| s.is_none()));
            let target = crate::value::named::NamedTarget::Array(&array);
            assert_eq!(
                target.probe("indexOf", None),
                crate::value::named::Probe::Missing
            );
        }
        assert!(array.0.cold.get().is_none());
        assert!(array.with_named(|store| store.is_none()));
    }

    #[test]
    fn dense_array_keeps_cold_state_out_of_line() {
        let array_data_size = mem::size_of::<ArrayData>();
        assert!(
            array_data_size <= 56,
            "dense array header grew to {array_data_size} bytes"
        );

        let array = ArrayRef::new_in_domain(
            &crate::property::atom::AtomDomain::new(),
            vec![Value::Number(1.0), Value::Number(2.0), Value::Number(3.0)],
        );
        assert!(array.0.cold.get().is_none());
        assert_eq!(array.get(2), Some(Value::Number(3.0)));
        assert!(
            array.0.cold.get().is_none(),
            "dense reads must not allocate cold array state"
        );

        let no_hole_literal = ArrayRef::new_sparse_in_domain(
            &crate::property::atom::AtomDomain::new(),
            vec![Value::Number(4.0)],
            Vec::new(),
        );
        assert_eq!(no_hole_literal.get(0), Some(Value::Number(4.0)));
        assert!(
            no_hole_literal.0.cold.get().is_none(),
            "an array literal with no holes stays on the dense constructor path"
        );

        assert!(array.delete_index(1));
        assert!(array.0.cold.get().is_some());
        assert_eq!(array.get(1), None);
    }

    #[test]
    fn direct_dense_index_read_only_checks_the_target_element() {
        let array = ArrayRef::new_in_domain(
            &crate::property::atom::AtomDomain::new(),
            vec![
                Value::Number(11.0),
                Value::Number(13.0),
                Value::Number(17.0),
            ],
        );

        assert!(array.delete_index(1));
        array.define_property(
            "2".to_owned(),
            Property::data(Value::Number(19.0), false, false, false),
        );
        assert!(!array.set(2, Value::Number(23.0)));
        // Even if a dense slot were present alongside a cold descriptor, the
        // target-key guard must still reject the direct dense read.
        array.0.cold().holes.borrow_mut().remove(&2);

        assert_eq!(array.direct_dense_index_value(0), Some(Value::Number(11.0)));
        assert_eq!(array.direct_dense_index_value(1), None);
        assert_eq!(array.direct_dense_index_value(2), None);
        assert_eq!(array.direct_dense_index_value(3), None);
    }

    #[test]
    fn dense_writable_lease_allows_existing_elements_on_sealed_arrays() {
        let array = ArrayRef::new_in_domain(
            &crate::property::atom::AtomDomain::new(),
            vec![Value::Number(1.0), Value::Number(2.0)],
        );
        array.seal();
        array.set_length_writable(false);

        assert_eq!(
            array.with_dense_writable_elements(|elements| {
                elements[1] = Value::Number(3.0);
                elements.len()
            }),
            Some(2)
        );
        assert_eq!(array.get(1), Some(Value::Number(3.0)));
    }

    #[test]
    fn dense_writable_lease_rejects_frozen_sparse_and_special_elements() {
        let frozen = ArrayRef::new_in_domain(
            &crate::property::atom::AtomDomain::new(),
            vec![Value::Number(1.0)],
        );
        frozen.freeze();
        assert!(frozen.with_dense_writable_elements(|_| ()).is_none());

        let sparse = ArrayRef::new_in_domain(
            &crate::property::atom::AtomDomain::new(),
            vec![Value::Number(1.0), Value::Number(2.0)],
        );
        assert!(sparse.delete_index(1));
        assert!(sparse.with_dense_writable_elements(|_| ()).is_none());

        let described = ArrayRef::new_in_domain(
            &crate::property::atom::AtomDomain::new(),
            vec![Value::Number(1.0)],
        );
        described.define_property(
            "0".to_owned(),
            Property::data(Value::Number(1.0), false, true, false),
        );
        assert!(described.with_dense_writable_elements(|_| ()).is_none());
    }

    #[test]
    fn dense_writable_lease_fails_closed_on_borrow_conflict() {
        let array = ArrayRef::new_in_domain(
            &crate::property::atom::AtomDomain::new(),
            vec![Value::Number(1.0)],
        );
        let outstanding_read = array.0.elements.borrow();
        assert!(array.with_dense_writable_elements(|_| ()).is_none());
        drop(outstanding_read);
        assert!(array.with_dense_writable_elements(|_| ()).is_some());

        let cold = array.0.cold();
        let outstanding_holes_write = cold.holes.borrow_mut();
        assert!(array.with_dense_writable_elements(|_| ()).is_none());
        drop(outstanding_holes_write);
    }

    #[test]
    fn dense_index_store_allows_holes_below_a_non_writable_length_only() {
        let array =
            ArrayRef::new_with_length_in_domain(&crate::property::atom::AtomDomain::new(), 2);
        array.set_length_writable(false);

        assert!(array.dense_index_store_eligible(0));
        assert!(array.dense_index_store_eligible(1));
        assert!(!array.dense_index_store_eligible(2));

        assert!(array.set(0, Value::Number(7.0)));
        assert!(!array.set(2, Value::Number(11.0)));
        assert_eq!(array.len(), 2);
        assert_eq!(array.get(0), Some(Value::Number(7.0)));
        assert_eq!(array.get(2), None);
    }

    #[test]
    fn hole_tail_append_lease_materializes_only_below_the_existing_length() {
        let writer =
            ArrayRef::new_with_length_in_domain(&crate::property::atom::AtomDomain::new(), 3);
        writer.set_length_writable(false);
        let source = ArrayRef::new_in_domain(
            &crate::property::atom::AtomDomain::new(),
            vec![Value::Number(2.0), Value::Number(3.0), Value::Number(5.0)],
        );

        assert_eq!(
            ArrayRef::with_dense_hole_tail_append_and_readable_elements(
                &[source.clone(), writer.clone()],
                1,
                0,
                |writer, readable, logical_length| {
                    assert_eq!(logical_length, 3);
                    writer.extend(readable[0].iter().cloned());
                    writer.len()
                },
            ),
            Some(3)
        );
        assert_eq!(writer.len(), 3);
        assert_eq!(writer.to_vec(), source.to_vec());
        assert!(!writer.is_length_writable());

        assert!(
            ArrayRef::with_dense_hole_tail_append_and_readable_elements(
                &[source, writer],
                1,
                3,
                |_, _, _| (),
            )
            .is_none()
        );
    }

    #[test]
    fn hole_tail_append_lease_rejects_integrity_shape_and_descriptor_hazards() {
        let readable = ArrayRef::new_in_domain(
            &crate::property::atom::AtomDomain::new(),
            vec![Value::Number(1.0)],
        );
        let invoke = |writer: ArrayRef, start_index| {
            let mut invoked = false;
            let result = ArrayRef::with_dense_hole_tail_append_and_readable_elements(
                &[readable.clone(), writer],
                1,
                start_index,
                |_, _, _| invoked = true,
            );
            (result, invoked)
        };

        let non_extensible =
            ArrayRef::new_with_length_in_domain(&crate::property::atom::AtomDomain::new(), 1);
        non_extensible.prevent_extensions();
        assert_eq!(invoke(non_extensible, 0), (None, false));

        let sealed =
            ArrayRef::new_with_length_in_domain(&crate::property::atom::AtomDomain::new(), 1);
        sealed.seal();
        assert_eq!(invoke(sealed, 0), (None, false));

        let frozen =
            ArrayRef::new_with_length_in_domain(&crate::property::atom::AtomDomain::new(), 1);
        frozen.freeze();
        assert_eq!(invoke(frozen, 0), (None, false));

        let sparse_prefix = ArrayRef::new_sparse_in_domain(
            &crate::property::atom::AtomDomain::new(),
            vec![Value::Number(1.0), Value::Undefined],
            vec![1],
        );
        sparse_prefix.set_len(3);
        assert_eq!(invoke(sparse_prefix, 2), (None, false));

        let described =
            ArrayRef::new_with_length_in_domain(&crate::property::atom::AtomDomain::new(), 1);
        described.define_property(
            "0".to_owned(),
            Property::data(Value::Number(7.0), true, true, true),
        );
        assert_eq!(invoke(described, 1), (None, false));

        let wrong_start =
            ArrayRef::new_with_length_in_domain(&crate::property::atom::AtomDomain::new(), 2);
        assert!(wrong_start.set(0, Value::Number(1.0)));
        assert_eq!(invoke(wrong_start, 0), (None, false));

        let oversized = ArrayRef::new_with_length_in_domain(
            &crate::property::atom::AtomDomain::new(),
            MAX_DENSE_STORAGE_LENGTH + 1,
        );
        assert_eq!(invoke(oversized, MAX_DENSE_STORAGE_LENGTH), (None, false));
    }

    #[test]
    fn hole_tail_append_lease_rejects_aliases_and_borrow_conflicts() {
        let writer =
            ArrayRef::new_with_length_in_domain(&crate::property::atom::AtomDomain::new(), 2);
        assert!(
            ArrayRef::with_dense_hole_tail_append_and_readable_elements(
                &[writer.clone(), writer.clone()],
                1,
                0,
                |_, _, _| (),
            )
            .is_none()
        );

        let readable = ArrayRef::new_in_domain(
            &crate::property::atom::AtomDomain::new(),
            vec![Value::Number(1.0)],
        );
        let held_writer_read = writer.0.elements.borrow();
        assert!(
            ArrayRef::with_dense_hole_tail_append_and_readable_elements(
                &[readable.clone(), writer.clone()],
                1,
                0,
                |_, _, _| (),
            )
            .is_none()
        );
        drop(held_writer_read);

        let held_readable_write = readable.0.elements.borrow_mut();
        assert!(
            ArrayRef::with_dense_hole_tail_append_and_readable_elements(
                &[readable.clone(), writer.clone()],
                1,
                0,
                |_, _, _| (),
            )
            .is_none()
        );
        drop(held_readable_write);

        let cold = writer.0.cold();
        let held_holes = cold.holes.borrow_mut();
        assert!(
            ArrayRef::with_dense_hole_tail_append_and_readable_elements(
                &[readable, writer.clone()],
                1,
                0,
                |_, _, _| (),
            )
            .is_none()
        );
        drop(held_holes);
    }
}

#[cfg(test)]
mod packed_length_tests {
    #[test]
    fn sparse_maximum_length_coexists_with_integrity_flags() {
        assert_eq!(
            crate::eval(
                "let a=new Array(4294967295);Object.defineProperty(a,'length',{writable:false});a[4294967294]=7;Object.freeze(a);a[4294967294]=8;a.length=1;a.length===4294967295 && a[4294967294]===7 && Object.isFrozen(a);"
            ),
            Ok(crate::Value::Boolean(true))
        );
    }
}

#[cfg(test)]
mod lazy_named_tests {
    use super::*;
    #[test]
    fn holes_keep_the_seed_and_named_mutation_alone_forks_the_authority() {
        let domain = crate::property::atom::AtomDomain::new();
        let array = ArrayRef::new_in_domain(&domain, Vec::new());
        array.set_len(5);
        assert!(array.set(2, Value::Number(2.0)));
        let cold = array.0.cold.get().unwrap();
        assert!(cold.named.get().is_none());
        assert!(
            array
                .0
                .seed
                .take()
                .map(|seed| {
                    array.0.seed.set(Some(seed));
                    true
                })
                .unwrap_or(false)
        );
        assert!(array.property("absent").is_none());
        assert!(array.own_property_symbols().is_empty());
        array.delete_property("absent");
        assert!(cold.named.get().is_none());
        assert!(array.try_overwrite_dense_index(2, &Value::Number(3.0)));
        assert!(!array.try_overwrite_dense_index(1, &Value::Number(4.0)));
        array.define_property("named".into(), Property::enumerable(Value::Boolean(true)));
        assert!(cold.named.get().is_some());
        assert!(array.0.seed.take().is_none());
        assert_eq!(array.get(2), Some(Value::Number(3.0)));
        assert_eq!(array.property("named").unwrap().value, Value::Boolean(true));
    }
    #[test]
    fn owned_dense_overwrites_ignore_other_holes_and_respect_live_descriptors() {
        let domain = crate::property::atom::AtomDomain::new();
        let array = ArrayRef::new_in_domain(&domain, vec![Value::Number(1.0), Value::Number(2.0)]);
        array.delete_index(0);
        array.prevent_extensions();
        assert!(array.try_overwrite_dense_index(1, &Value::Number(-0.0)));
        assert!(array.get(1).unwrap().same_value(&Value::Number(-0.0)));
        assert!(!array.try_overwrite_dense_index(0, &Value::Number(3.0)));
        array.freeze();
        assert!(!array.try_overwrite_dense_index(1, &Value::Number(4.0)));
        let other = ArrayRef::new_in_domain(&domain, vec![Value::Number(1.0)]);
        other.define_property(
            "0".into(),
            Property::data(Value::Number(5.0), true, false, true),
        );
        assert!(!other.try_overwrite_dense_index(0, &Value::Number(6.0)));
    }

    #[test]
    fn array_set_preserves_descriptors_and_reports_rejection() {
        let domain = crate::property::atom::AtomDomain::new();
        let array = ArrayRef::new_in_domain(
            &domain,
            vec![Value::Number(1.0), Value::Number(2.0), Value::Number(3.0)],
        );
        array.define_property(
            "1".into(),
            Property::data(Value::Number(20.0), false, true, false),
        );
        assert!(array.set(1, Value::Number(21.0)));
        assert_eq!(array.get(1), None);
        let desc = array
            .property("1")
            .expect("described index stays in named store");
        assert_eq!(desc.value, Value::Number(21.0));
        assert!(!desc.enumerable);
        assert!(desc.writable);
        assert!(!desc.configurable);

        array.define_property(
            "2".into(),
            Property::data(Value::Number(30.0), true, false, true),
        );
        assert!(!array.set(2, Value::Number(31.0)));
        assert_eq!(array.property("2").unwrap().value, Value::Number(30.0));

        array.set_length_writable(false);
        assert!(!array.set(3, Value::Number(4.0)));
        assert!(!array.set(MAX_DENSE_STORAGE_LENGTH + 5, Value::Number(5.0)));
        assert_eq!(array.len(), 3);

        let sparse = ArrayRef::new_in_domain(&domain, Vec::new());
        let sparse_idx = MAX_DENSE_STORAGE_LENGTH + 7;
        sparse.define_property(
            sparse_idx.to_string(),
            Property::data(Value::Number(1.0), false, true, false),
        );
        assert!(sparse.set(sparse_idx, Value::Number(2.0)));
        let sparse_desc = sparse.property(&sparse_idx.to_string()).unwrap();
        assert_eq!(sparse_desc.value, Value::Number(2.0));
        assert!(!sparse_desc.enumerable);
        assert!(!sparse_desc.configurable);

        sparse.prevent_extensions();
        assert!(sparse.set(sparse_idx, Value::Number(3.0)));
        sparse.define_property(
            sparse_idx.to_string(),
            Property::data(Value::Number(4.0), false, true, false),
        );
        assert_eq!(
            sparse.property(&sparse_idx.to_string()).unwrap().value,
            Value::Number(4.0)
        );
        assert!(!sparse.set(0, Value::Number(9.0)));
        assert!(!sparse.set(sparse_idx + 1, Value::Number(9.0)));
        assert_eq!(sparse.len(), sparse_idx + 1);
    }
}
