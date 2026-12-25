use std::collections::HashMap;

use super::{
    CollectionKey, ObjectRef, Prototype, Value,
    heap_rc::HeapRc,
    ordered_table::{OrderedTable, canonical_collection_key, define_ordered_collection_ref},
};

define_ordered_collection_ref!(
    ref_doc = "Set storage reference.",
    weak_doc = "Weak reference to Set storage.",
    ref_type = SetRef,
    weak_type = SetWeakRef,
    data_type = SetData,
    entry_type = Value
);

impl SetRef {
    pub(crate) fn with_prototype_slot(
        prototype: Option<Prototype>,
        domain: &crate::property::atom::AtomDomain,
    ) -> Self {
        let object = ObjectRef::with_prototype_slot(HashMap::new(), prototype, domain);
        object.set_to_string_tag("Set");
        let set = Self(HeapRc::new(SetData(OrderedTable::new(object))));
        domain.gc().register_set(&set);
        set
    }

    #[inline]
    pub(crate) fn add(&self, value: Value) {
        let value = canonical_collection_key(value);
        let key = CollectionKey::new(&value);
        let mut index = self.0.0.index.borrow_mut();
        if index.contains_key(&key) {
            return;
        }
        let mut entries = self.0.0.entries.borrow_mut();
        index.insert(key, entries.len());
        entries.push(Some(value));
        self.0.0.live.set(self.0.0.live.get() + 1);
    }

    pub(crate) fn values(&self) -> Vec<Value> {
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
    /// backing entries, returning `Ok((value, next_position))` for the next live
    /// entry or `Err(end)` when exhausted. See
    /// [`MapRef::step_from`](super::MapRef::step_from) for what a position is.
    #[inline]
    pub(crate) fn step_from(&self, position: usize) -> Result<(Value, usize), usize> {
        self.0
            .0
            .step_entry_from(position, crate::bytecode::frame_bank::clone_value_fast)
    }

    /// Appends every live element in insertion order into `out` in one borrow.
    pub(crate) fn clone_live_values_into(&self, out: &mut Vec<Value>) {
        let entries = self.0.0.entries.borrow();
        out.reserve(self.0.0.live.get());
        for value in entries.iter().flatten() {
            out.push(crate::bytecode::frame_bank::clone_value_fast(value));
        }
    }
}
