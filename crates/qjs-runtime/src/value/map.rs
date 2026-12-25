use std::collections::HashMap;

use super::{
    CollectionKey, ObjectRef, Prototype, Value,
    heap_rc::HeapRc,
    ordered_table::{OrderedTable, canonical_collection_key, define_ordered_collection_ref},
};

define_ordered_collection_ref!(
    ref_doc = "Map storage reference.",
    weak_doc = "Weak reference to Map storage.",
    ref_type = MapRef,
    weak_type = MapWeakRef,
    data_type = MapData,
    entry_type = (Value, Value)
);

impl MapRef {
    pub(crate) fn with_prototype_slot(
        prototype: Option<Prototype>,
        domain: &crate::property::atom::AtomDomain,
    ) -> Self {
        let object = ObjectRef::with_prototype_slot(HashMap::new(), prototype, domain);
        object.set_to_string_tag("Map");
        let map = Self(HeapRc::new(MapData(OrderedTable::new(object))));
        domain.gc().register_map(&map);
        map
    }

    #[inline]
    pub(crate) fn get(&self, key: &Value) -> Option<Value> {
        let position = *self.0.0.index.borrow().get(&CollectionKey::new(key))?;
        self.0.0.entries.borrow()[position]
            .as_ref()
            .map(|(_, value)| value.clone())
    }

    #[inline]
    pub(crate) fn set(&self, key: Value, value: Value) {
        let key = canonical_collection_key(key);
        let mut index = self.0.0.index.borrow_mut();
        let mut entries = self.0.0.entries.borrow_mut();
        if let Some(position) = index.get(&CollectionKey::new(&key)) {
            if let Some(entry) = entries[*position].as_mut() {
                entry.1 = value;
                return;
            }
        }
        index.insert(CollectionKey::new(&key), entries.len());
        entries.push(Some((key, value)));
        self.0.0.live.set(self.0.0.live.get() + 1);
    }

    pub(crate) fn entries(&self) -> Vec<(Value, Value)> {
        self.0
            .0
            .entries
            .borrow()
            .iter()
            .flatten()
            .cloned()
            .collect()
    }

    /// Advances from storage position `position` in a single borrow of the
    /// backing entries, returning `Ok((key, value, next_position))` for the next
    /// live entry or `Err(end)` when exhausted.
    #[inline]
    pub(crate) fn step_from(&self, position: usize) -> Result<(Value, Value, usize), usize> {
        self.0
            .0
            .step_entry_from(position, |(key, value)| {
                (
                    crate::bytecode::frame_bank::clone_value_fast(key),
                    crate::bytecode::frame_bank::clone_value_fast(value),
                )
            })
            .map(|((key, value), next)| (key, value, next))
    }

    /// Advances from `position` returning only the live key (avoiding cloning
    /// the associated value when iterating `map.keys()`).
    #[inline]
    pub(crate) fn step_key_from(&self, position: usize) -> Result<(Value, usize), usize> {
        self.0.0.step_entry_from(position, |(key, _)| {
            crate::bytecode::frame_bank::clone_value_fast(key)
        })
    }

    /// Advances from `position` returning only the live value (avoiding cloning
    /// the associated key when iterating `map.values()`).
    #[inline]
    pub(crate) fn step_value_from(&self, position: usize) -> Result<(Value, usize), usize> {
        self.0.0.step_entry_from(position, |(_, value)| {
            crate::bytecode::frame_bank::clone_value_fast(value)
        })
    }
}
