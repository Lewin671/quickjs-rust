use std::{cell::Cell, cell::RefCell, collections::HashMap, fmt};

use super::{
    CollectionKey, ObjectRef, Prototype, Value,
    heap_rc::{HeapRc, HeapWeak},
};

/// Map storage reference.
#[repr(transparent)]
#[derive(Clone)]
pub struct MapRef(HeapRc<MapData>);

/// Insertion-ordered entries plus a key index.
///
/// A `Map` must iterate in insertion order, so the entries stay in a vector;
/// a deleted entry becomes a hole rather than shifting every later index. The
/// index answers `get`/`has`/`set`/`delete` in constant time — the vector alone
/// made every operation a scan, so filling a map was quadratic.
#[derive(Clone)]
pub(crate) struct MapWeakRef(HeapWeak<MapData>);
impl MapWeakRef {
    pub(crate) fn upgrade(&self) -> Option<MapRef> {
        self.0.upgrade().map(MapRef)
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
        HeapWeak::ptr_eq(&self.0, &other.0)
    }
    #[inline(always)]
    pub(crate) fn gc_slot(&self) -> u32 {
        self.0.gc_slot()
    }
}
impl std::fmt::Debug for MapWeakRef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("MapWeakRef(..)")
    }
}

pub(crate) struct MapData {
    entries: RefCell<Vec<Option<(Value, Value)>>>,
    index: RefCell<HashMap<CollectionKey, usize>>,
    live: Cell<usize>,
    /// Storage positions dropped from the front of `entries`. An iteration's
    /// position counts them, so it stays ahead of entries added after the
    /// collection was emptied.
    released: Cell<usize>,
    object: ObjectRef,
    orphan_sweep: Cell<bool>,
}

impl MapData {
    #[cold]
    #[inline(never)]
    fn drop_orphaned(&mut self) {
        let mut pending = Vec::new();
        self.index.get_mut().clear();
        for (mut key, mut value) in self.entries.get_mut().drain(..).flatten() {
            super::teardown::defer_if_last(&mut key, &mut pending);
            super::teardown::defer_if_last(&mut value, &mut pending);
        }
        let domain = self.object.domain();
        self.object.clear_cycle_edges(&mut pending);
        if !pending.is_empty() {
            super::teardown::release(pending);
        }
        crate::gc::sweep_orphaned_domain(&domain);
    }
}

impl Drop for MapData {
    fn drop(&mut self) {
        if self.orphan_sweep.get() {
            self.drop_orphaned();
            return;
        }
        let mut pending = Vec::new();
        self.index.get_mut().clear();
        for (mut key, mut value) in self.entries.get_mut().drain(..).flatten() {
            super::teardown::defer_if_last(&mut key, &mut pending);
            super::teardown::defer_if_last(&mut value, &mut pending);
        }
        if !pending.is_empty() {
            super::teardown::release(pending);
        }
    }
}

impl MapRef {
    pub(crate) fn new(
        prototype: Option<ObjectRef>,
        domain: &crate::property::atom::AtomDomain,
    ) -> Self {
        Self::with_prototype_slot(prototype.map(Prototype::Object), domain)
    }

    pub(crate) fn with_prototype_slot(
        prototype: Option<Prototype>,
        domain: &crate::property::atom::AtomDomain,
    ) -> Self {
        let object = ObjectRef::with_prototype_slot(HashMap::new(), prototype, domain);
        object.set_to_string_tag("Map");
        let map = Self(HeapRc::new(MapData {
            entries: RefCell::new(Vec::new()),
            index: RefCell::new(HashMap::new()),
            live: Cell::new(0),
            released: Cell::new(0),
            object,
            orphan_sweep: Cell::new(false),
        }));
        domain.gc().register_map(&map);
        map
    }

    #[inline(always)]
    #[allow(dead_code)]
    pub(crate) fn into_heap_rc(self) -> HeapRc<MapData> {
        self.0
    }

    #[inline(always)]
    #[allow(dead_code)]
    pub(crate) fn from_heap_rc(inner: HeapRc<MapData>) -> Self {
        Self(inner)
    }

    pub(crate) fn downgrade(&self) -> MapWeakRef {
        MapWeakRef(HeapRc::downgrade(&self.0))
    }
    pub(crate) fn strong_count(&self) -> usize {
        HeapRc::strong_count(&self.0)
    }
    pub(crate) fn is_last_reference(&self) -> bool {
        HeapRc::strong_count(&self.0) == 1
    }
    pub(super) fn release_into(self, pending: &mut Vec<Value>) {
        if let Some(mut data) = HeapRc::into_inner(self.0) {
            data.index.get_mut().clear();
            for (mut key, mut value) in data.entries.get_mut().drain(..).flatten() {
                super::teardown::defer_if_last(&mut key, pending);
                super::teardown::defer_if_last(&mut value, pending);
            }
            if !data.orphan_sweep.get() && data.object.is_last_reference() {
                pending.push(Value::object(data.object.clone()));
            }
        }
    }

    pub(crate) fn arm_orphan_sweep(&self) {
        self.0.orphan_sweep.set(true);
    }

    #[inline]
    pub(crate) fn is_in_domain(&self, domain: &crate::property::atom::AtomDomain) -> bool {
        self.0.object.is_in_domain(domain)
    }

    #[cold]
    pub(crate) fn atom_domain(&self) -> Option<crate::property::atom::AtomDomain> {
        self.0.object.atom_domain()
    }

    pub(crate) fn visit_gc_edges(&self, visitor: &mut crate::gc::GcVisitor<'_>) {
        visitor.visit_object(&self.0.object);
        if let Ok(entries) = self.0.entries.try_borrow() {
            for (key, value) in entries.iter().flatten() {
                visitor.visit_value(key);
                visitor.visit_value(value);
            }
        }
        if let Ok(index) = self.0.index.try_borrow() {
            for key in index.keys() {
                visitor.visit_value(key.value());
            }
        }
    }
    pub(crate) fn clear_cycle_edges(&self, pending: &mut Vec<Value>) {
        self.0.orphan_sweep.set(false);
        if let Ok(mut index) = self.0.index.try_borrow_mut() {
            index.clear();
        }
        if let Ok(mut entries) = self.0.entries.try_borrow_mut() {
            for (mut key, mut value) in entries.drain(..).flatten() {
                super::teardown::defer_if_last(&mut key, pending);
                super::teardown::defer_if_last(&mut value, pending);
            }
        }
        self.0.live.set(0);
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

    /// Borrow the ordinary named-property carrier without cloning its handle.
    pub(crate) fn object_ref(&self) -> &ObjectRef {
        &self.0.object
    }

    pub(crate) fn object(&self) -> ObjectRef {
        self.0.object.clone()
    }

    pub(crate) fn len(&self) -> usize {
        self.0.live.get()
    }

    pub(crate) fn get(&self, key: &Value) -> Option<Value> {
        let position = *self.0.index.borrow().get(&CollectionKey::new(key))?;
        self.0.entries.borrow()[position]
            .as_ref()
            .map(|(_, value)| value.clone())
    }

    pub(crate) fn has(&self, key: &Value) -> bool {
        self.0.index.borrow().contains_key(&CollectionKey::new(key))
    }

    pub(crate) fn set(&self, key: Value, value: Value) {
        let key = canonical_map_key(key);
        let mut index = self.0.index.borrow_mut();
        let mut entries = self.0.entries.borrow_mut();
        if let Some(position) = index.get(&CollectionKey::new(&key)) {
            if let Some(entry) = entries[*position].as_mut() {
                entry.1 = value;
                return;
            }
        }
        index.insert(CollectionKey::new(&key), entries.len());
        entries.push(Some((key, value)));
        self.0.live.set(self.0.live.get() + 1);
    }

    pub(crate) fn delete(&self, key: &Value) -> bool {
        let mut index = self.0.index.borrow_mut();
        let Some(position) = index.remove(&CollectionKey::new(key)) else {
            return false;
        };
        self.0.entries.borrow_mut()[position] = None;
        self.0.live.set(self.0.live.get() - 1);
        drop(index);
        self.compact_if_sparse();
        true
    }

    pub(crate) fn clear(&self) {
        self.0.index.borrow_mut().clear();
        self.count_released();
        let mut pending = Vec::new();
        for (mut key, mut value) in self.0.entries.borrow_mut().drain(..).flatten() {
            super::teardown::defer_if_last(&mut key, &mut pending);
            super::teardown::defer_if_last(&mut value, &mut pending);
        }
        self.0.live.set(0);
        if !pending.is_empty() {
            super::teardown::release(pending);
        }
    }

    pub(crate) fn entries(&self) -> Vec<(Value, Value)> {
        self.0.entries.borrow().iter().flatten().cloned().collect()
    }

    /// Advances from storage position `position` in a single borrow of the
    /// backing entries, returning `Ok((key, value, next_position))` for the next
    /// live entry or `Err(end)` when exhausted.
    ///
    /// Iteration walks positions rather than a filtered copy, because the
    /// specification requires it to observe entries added during the walk and
    /// to skip ones deleted during it. A position therefore never changes: a
    /// hole is not reused, and storage released once the map is empty still
    /// counts.
    #[inline]
    pub(crate) fn step_from(&self, position: usize) -> Result<(Value, Value, usize), usize> {
        let entries = self.0.entries.borrow();
        let released = self.0.released.get();
        let mut slot = position.saturating_sub(released);
        while slot < entries.len() {
            if let Some((key, value)) = &entries[slot] {
                return Ok((
                    crate::bytecode::frame_bank::clone_value_fast(key),
                    crate::bytecode::frame_bank::clone_value_fast(value),
                    released + slot + 1,
                ));
            }
            slot += 1;
        }
        Err(released + entries.len())
    }

    /// Advances from `position` returning only the live key (avoiding cloning
    /// the associated value when iterating `map.keys()`).
    #[inline]
    pub(crate) fn step_key_from(&self, position: usize) -> Result<(Value, usize), usize> {
        let entries = self.0.entries.borrow();
        let released = self.0.released.get();
        let mut slot = position.saturating_sub(released);
        while slot < entries.len() {
            if let Some((key, _)) = &entries[slot] {
                return Ok((
                    crate::bytecode::frame_bank::clone_value_fast(key),
                    released + slot + 1,
                ));
            }
            slot += 1;
        }
        Err(released + entries.len())
    }

    /// Advances from `position` returning only the live value (avoiding cloning
    /// the associated key when iterating `map.values()`).
    #[inline]
    pub(crate) fn step_value_from(&self, position: usize) -> Result<(Value, usize), usize> {
        let entries = self.0.entries.borrow();
        let released = self.0.released.get();
        let mut slot = position.saturating_sub(released);
        while slot < entries.len() {
            if let Some((_, value)) = &entries[slot] {
                return Ok((
                    crate::bytecode::frame_bank::clone_value_fast(value),
                    released + slot + 1,
                ));
            }
            slot += 1;
        }
        Err(released + entries.len())
    }

    /// Releases the storage once nothing is left to keep a position stable for.
    fn compact_if_sparse(&self) {
        if self.0.live.get() != 0 {
            return;
        }
        self.count_released();
        self.0.entries.borrow_mut().clear();
        self.0.index.borrow_mut().clear();
    }

    /// Accounts for the entries that are about to be dropped.
    fn count_released(&self) {
        let entries = self.0.entries.borrow().len();
        self.0.released.set(self.0.released.get() + entries);
    }
}

impl fmt::Debug for MapRef {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("MapRef")
            .field("len", &self.0.live.get())
            .finish()
    }
}

fn canonical_map_key(key: Value) -> Value {
    if matches!(key.view(), crate::ValueView::Number(value) if value == 0.0) {
        Value::number(0.0)
    } else {
        key
    }
}
