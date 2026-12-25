//! Shared insertion-ordered hash table core backing [`super::MapRef`] and
//! [`super::SetRef`].
//!
//! Both collections preserve ECMAScript insertion order via a vector of
//! optional slots (deleted entries leave holes rather than shifting live
//! indices) paired with a `HashMap<CollectionKey, usize>` index for O(1)
//! lookup. Non-generic cold helpers keep teardown and `HashMap` operations
//! shared across both collection kinds without extra indirection on hot paths.

use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
};

use super::{CollectionKey, ObjectRef, Value, teardown};

/// Entry payload stored in an [`OrderedTable`] slot (`(Value, Value)` for
/// `Map`, `Value` for `Set`).
pub(super) trait OrderedEntry {
    fn defer_children(self, pending: &mut Vec<Value>);
    fn visit_gc_edges(&self, visitor: &mut crate::gc::GcVisitor<'_>);
}

impl OrderedEntry for (Value, Value) {
    #[inline]
    fn defer_children(mut self, pending: &mut Vec<Value>) {
        teardown::defer_if_last(&mut self.0, pending);
        teardown::defer_if_last(&mut self.1, pending);
    }

    #[inline]
    fn visit_gc_edges(&self, visitor: &mut crate::gc::GcVisitor<'_>) {
        visitor.visit_value(&self.0);
        visitor.visit_value(&self.1);
    }
}

impl OrderedEntry for Value {
    #[inline]
    fn defer_children(mut self, pending: &mut Vec<Value>) {
        teardown::defer_if_last(&mut self, pending);
    }

    #[inline]
    fn visit_gc_edges(&self, visitor: &mut crate::gc::GcVisitor<'_>) {
        visitor.visit_value(self);
    }
}

/// Normalizes `-0.0` to `+0.0` per ECMAScript `CanonicalizeKeyedCollectionKey`.
#[inline(always)]
pub(super) fn canonical_collection_key(value: Value) -> Value {
    if matches!(value.view(), crate::ValueView::Number(number) if number == 0.0) {
        Value::number(0.0)
    } else {
        value
    }
}

#[cold]
#[inline(never)]
fn release_pending(pending: Vec<Value>) {
    if !pending.is_empty() {
        teardown::release(pending);
    }
}

#[cold]
#[inline(never)]
fn drop_orphaned_tail(object: &mut ObjectRef, mut pending: Vec<Value>) {
    let domain = object.domain();
    object.clear_cycle_edges(&mut pending);
    release_pending(pending);
    crate::gc::sweep_orphaned_domain(&domain);
}

fn visit_index_gc_edges(
    index: &RefCell<HashMap<CollectionKey, usize>>,
    visitor: &mut crate::gc::GcVisitor<'_>,
) {
    if let Ok(index) = index.try_borrow() {
        for key in index.keys() {
            visitor.visit_value(key.value());
        }
    }
}

/// Insertion-ordered entry storage plus O(1) `CollectionKey` index.
pub(super) struct OrderedTable<E: OrderedEntry> {
    pub(super) entries: RefCell<Vec<Option<E>>>,
    pub(super) index: RefCell<HashMap<CollectionKey, usize>>,
    pub(super) live: Cell<usize>,
    /// Storage positions dropped from the front of `entries`. An iteration's
    /// position counts them, so it stays ahead of entries added after the
    /// collection was emptied.
    pub(super) released: Cell<usize>,
    pub(super) object: ObjectRef,
    pub(super) orphan_sweep: Cell<bool>,
}

impl<E: OrderedEntry> OrderedTable<E> {
    pub(super) fn new(object: ObjectRef) -> Self {
        Self {
            entries: RefCell::new(Vec::new()),
            index: RefCell::new(HashMap::new()),
            live: Cell::new(0),
            released: Cell::new(0),
            object,
            orphan_sweep: Cell::new(false),
        }
    }

    #[inline]
    pub(super) fn len(&self) -> usize {
        self.live.get()
    }

    #[inline]
    pub(super) fn has(&self, key: &Value) -> bool {
        self.index.borrow().contains_key(&CollectionKey::new(key))
    }

    #[inline]
    pub(super) fn delete(&self, key: &Value) -> bool {
        let mut index = self.index.borrow_mut();
        let Some(position) = index.remove(&CollectionKey::new(key)) else {
            return false;
        };
        self.entries.borrow_mut()[position] = None;
        self.live.set(self.live.get() - 1);
        drop(index);
        self.compact_if_sparse();
        true
    }

    pub(super) fn clear(&self) {
        self.index.borrow_mut().clear();
        self.count_released();
        let mut pending = Vec::new();
        for entry in self.entries.borrow_mut().drain(..).flatten() {
            entry.defer_children(&mut pending);
        }
        self.live.set(0);
        release_pending(pending);
    }

    /// Advances from storage position `position` in a single borrow of the
    /// backing entries, projecting the first live slot through `project`.
    ///
    /// Iteration walks positions rather than a filtered copy, because the
    /// specification requires it to observe entries added during the walk and
    /// to skip ones deleted during it. A position therefore never changes: a
    /// hole is not reused, and storage released once the collection is empty
    /// still counts.
    #[inline]
    pub(super) fn step_entry_from<R>(
        &self,
        position: usize,
        project: impl FnOnce(&E) -> R,
    ) -> Result<(R, usize), usize> {
        let entries = self.entries.borrow();
        let released = self.released.get();
        let mut slot = position.saturating_sub(released);
        while slot < entries.len() {
            if let Some(entry) = &entries[slot] {
                return Ok((project(entry), released + slot + 1));
            }
            slot += 1;
        }
        Err(released + entries.len())
    }

    pub(super) fn visit_gc_edges(&self, visitor: &mut crate::gc::GcVisitor<'_>) {
        visitor.visit_object(&self.object);
        if let Ok(entries) = self.entries.try_borrow() {
            for entry in entries.iter().flatten() {
                entry.visit_gc_edges(visitor);
            }
        }
        visit_index_gc_edges(&self.index, visitor);
    }

    pub(super) fn clear_cycle_edges(&self, pending: &mut Vec<Value>) {
        self.orphan_sweep.set(false);
        if let Ok(mut index) = self.index.try_borrow_mut() {
            index.clear();
        }
        if let Ok(mut entries) = self.entries.try_borrow_mut() {
            for entry in entries.drain(..).flatten() {
                entry.defer_children(pending);
            }
        }
        self.live.set(0);
    }

    pub(super) fn release_into_pending(&mut self, pending: &mut Vec<Value>) {
        self.drain_entries_into(pending);
        if !self.orphan_sweep.get() && self.object.is_last_reference() {
            pending.push(Value::object(self.object.clone()));
        }
    }

    fn drain_entries_into(&mut self, pending: &mut Vec<Value>) {
        self.index.get_mut().clear();
        for entry in self.entries.get_mut().drain(..).flatten() {
            entry.defer_children(pending);
        }
    }

    #[cold]
    #[inline(never)]
    fn drop_orphaned(&mut self) {
        let mut pending = Vec::new();
        self.drain_entries_into(&mut pending);
        drop_orphaned_tail(&mut self.object, pending);
    }

    /// Releases the storage once nothing is left to keep a position stable for.
    fn compact_if_sparse(&self) {
        if self.live.get() != 0 {
            return;
        }
        self.count_released();
        self.entries.borrow_mut().clear();
        self.index.borrow_mut().clear();
    }

    /// Accounts for the entries that are about to be dropped.
    fn count_released(&self) {
        let entries = self.entries.borrow().len();
        self.released.set(self.released.get() + entries);
    }
}

impl<E: OrderedEntry> Drop for OrderedTable<E> {
    fn drop(&mut self) {
        if self.orphan_sweep.get() {
            self.drop_orphaned();
            return;
        }
        let mut pending = Vec::new();
        self.drain_entries_into(&mut pending);
        release_pending(pending);
    }
}

/// Defines the opaque `HeapRc` / `HeapWeak` handle pair and common collection
/// methods for a `#[repr(transparent)]` wrapper around [`OrderedTable`].
macro_rules! define_ordered_collection_ref {
    (
        ref_doc = $ref_doc:literal,
        weak_doc = $weak_doc:literal,
        ref_type = $Ref:ident,
        weak_type = $Weak:ident,
        data_type = $Data:ident,
        entry_type = $Entry:ty
    ) => {
        #[doc = $ref_doc]
        #[repr(transparent)]
        #[derive(Clone)]
        pub struct $Ref(crate::value::heap_rc::HeapRc<$Data>);

        #[doc = $weak_doc]
        #[derive(Clone)]
        pub(crate) struct $Weak(crate::value::heap_rc::HeapWeak<$Data>);

        impl $Weak {
            pub(crate) fn upgrade(&self) -> Option<$Ref> {
                self.0.upgrade().map($Ref)
            }
            pub(crate) fn address(&self) -> usize {
                self.0.as_ptr() as usize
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
                crate::value::heap_rc::HeapWeak::ptr_eq(&self.0, &other.0)
            }
            #[inline(always)]
            pub(crate) fn gc_slot(&self) -> u32 {
                self.0.gc_slot()
            }
        }

        impl std::fmt::Debug for $Weak {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(concat!(stringify!($Weak), "(..)"))
            }
        }

        #[repr(transparent)]
        pub(crate) struct $Data(crate::value::ordered_table::OrderedTable<$Entry>);

        impl $Ref {
            pub(crate) fn new(
                prototype: Option<crate::value::ObjectRef>,
                domain: &crate::property::atom::AtomDomain,
            ) -> Self {
                Self::with_prototype_slot(prototype.map(crate::value::Prototype::Object), domain)
            }

            #[inline(always)]
            #[allow(dead_code)]
            pub(crate) fn into_heap_rc(self) -> crate::value::heap_rc::HeapRc<$Data> {
                self.0
            }

            #[inline(always)]
            #[allow(dead_code)]
            pub(crate) fn from_heap_rc(inner: crate::value::heap_rc::HeapRc<$Data>) -> Self {
                Self(inner)
            }

            pub(crate) fn downgrade(&self) -> $Weak {
                $Weak(crate::value::heap_rc::HeapRc::downgrade(&self.0))
            }

            pub(crate) fn strong_count(&self) -> usize {
                crate::value::heap_rc::HeapRc::strong_count(&self.0)
            }

            pub(crate) fn is_last_reference(&self) -> bool {
                crate::value::heap_rc::HeapRc::strong_count(&self.0) == 1
            }

            pub(super) fn release_into(self, pending: &mut Vec<crate::value::Value>) {
                if let Some(mut data) = crate::value::heap_rc::HeapRc::into_inner(self.0) {
                    data.0.release_into_pending(pending);
                }
            }

            pub(crate) fn arm_orphan_sweep(&self) {
                self.0.0.orphan_sweep.set(true);
            }

            #[inline]
            pub(crate) fn is_in_domain(&self, domain: &crate::property::atom::AtomDomain) -> bool {
                self.0.0.object.is_in_domain(domain)
            }

            #[cold]
            pub(crate) fn atom_domain(&self) -> Option<crate::property::atom::AtomDomain> {
                self.0.0.object.atom_domain()
            }

            pub(crate) fn visit_gc_edges(&self, visitor: &mut crate::gc::GcVisitor<'_>) {
                self.0.0.visit_gc_edges(visitor);
            }

            pub(crate) fn clear_cycle_edges(&self, pending: &mut Vec<crate::value::Value>) {
                self.0.0.clear_cycle_edges(pending);
            }

            pub(crate) fn ptr_eq(&self, other: &Self) -> bool {
                crate::value::heap_rc::HeapRc::ptr_eq(&self.0, &other.0)
            }

            /// Identity of the shared storage, for hashing this reference as a key.
            pub(crate) fn address(&self) -> usize {
                crate::value::heap_rc::HeapRc::as_ptr(&self.0) as usize
            }

            #[inline(always)]
            pub(crate) fn gc_slot(&self) -> u32 {
                crate::value::heap_rc::HeapRc::gc_slot(&self.0)
            }

            #[inline(always)]
            pub(crate) fn set_gc_slot(&self, slot: u32) {
                crate::value::heap_rc::HeapRc::set_gc_slot(&self.0, slot);
            }

            /// Borrow the ordinary named-property carrier without cloning its handle.
            pub(crate) fn object_ref(&self) -> &crate::value::ObjectRef {
                &self.0.0.object
            }

            pub(crate) fn object(&self) -> crate::value::ObjectRef {
                self.0.0.object.clone()
            }

            #[inline]
            pub(crate) fn len(&self) -> usize {
                self.0.0.len()
            }

            #[inline]
            pub(crate) fn has(&self, key: &crate::value::Value) -> bool {
                self.0.0.has(key)
            }

            #[inline]
            pub(crate) fn delete(&self, key: &crate::value::Value) -> bool {
                self.0.0.delete(key)
            }

            pub(crate) fn clear(&self) {
                self.0.0.clear();
            }
        }

        impl std::fmt::Debug for $Ref {
            fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter
                    .debug_struct(stringify!($Ref))
                    .field("len", &self.0.0.len())
                    .finish()
            }
        }
    };
}

pub(super) use define_ordered_collection_ref;
