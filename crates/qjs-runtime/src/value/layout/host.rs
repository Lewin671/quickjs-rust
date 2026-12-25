//! Host text boundaries and bulk construction; the layout remains the only
//! ID index. Prelinked callers use the lease APIs directly.
use super::*;
use crate::value::{OwnDataPropertyRead, OwnDataPropertyWrite};

impl NamedStore {
    /// Shared construction metadata; a retaining caller must own its symbol lifetime.
    pub(crate) fn shared_layout(&self) -> Option<&Rc<Layout>> {
        (!self.layout.dictionary).then(|| self.guard_layout())
    }

    /// Construction caches retain only an empty layout; the new store owns its edge.
    pub(crate) fn empty_cached(
        cache: &mut Option<Rc<Layout>>,
        domain: &AtomDomain,
        prototype: Option<crate::Prototype>,
    ) -> Self {
        let mut store = if let Some(layout) = cache.as_ref().filter(|layout| {
            layout.domain.ptr_eq(domain) && layout.matches_prototype(prototype.as_ref(), 0)
        }) {
            Self {
                layout: layout.clone(),
                values: ValueSlots::Empty,
                cold: ColdStorage::default(),
                prototype,
            }
        } else {
            let mut store = Self::empty_with_prototype(domain, prototype, 0);
            store.materialize_layout();
            *cache = Some(store.layout.clone());
            store
        };
        store.reserve(usize::from(store.layout.capacity_hint.get()));
        store
    }
    pub(crate) fn empty(domain: &AtomDomain) -> Self {
        PropertyOwner::new(domain.clone()).empty_store()
    }
    pub(crate) fn reserve(&mut self, capacity: usize) {
        self.values.reserve(capacity);
    }
    pub(crate) fn from_data_layout(
        layout: Rc<Layout>,
        values: Vec<Value>,
        prototype: Option<crate::Prototype>,
    ) -> Self {
        Self::from_slot_parts(layout, ValueSlots::from_vec(values), None, prototype)
    }
    /// Unique two-key input is already in slot order and needs no Vec allocation.
    pub(crate) fn from_data_pair(
        layout: Rc<Layout>,
        values: [Value; 2],
        prototype: Option<crate::Prototype>,
    ) -> Self {
        Self::from_slot_parts(layout, ValueSlots::pair(values), None, prototype)
    }
    /// A live builder can move its already-owned prototype into the receiver.
    /// The caller has already matched this edge to the layout.
    pub(super) fn from_slot_parts(
        layout: Rc<Layout>,
        values: ValueSlots,
        accessors: Option<Box<AccessorSlots>>,
        prototype: Option<crate::Prototype>,
    ) -> Self {
        let layout = if layout.dictionary {
            let copy = layout.copied(true);
            copy.epoch.set(1);
            Rc::new(copy)
        } else {
            debug_assert_eq!(layout.epoch.get(), 0);
            layout
        };
        let store = Self {
            layout,
            values,
            cold: accessors.into(),
            prototype,
        };
        store.verify();
        store
    }
    pub(crate) fn insert_text(&mut self, key: &str, property: Property) -> bool {
        let key = self
            .domain()
            .find(key)
            .unwrap_or_else(|| self.domain().intern(key));
        let lookup = self.lookup(&key).expect("own domain");
        let added = lookup.position.is_none();
        lookup.define(property);
        added
    }
    pub(crate) fn insert_latin1(&mut self, key: &[u8], property: Property) -> bool {
        let key = self
            .domain()
            .find_latin1(key)
            .unwrap_or_else(|| self.domain().intern_latin1(key));
        let lookup = self.lookup(&key).expect("own domain");
        let added = lookup.position.is_none();
        lookup.define(property);
        added
    }
    pub(crate) fn insert_js_string(&mut self, key: &crate::JsString, property: Property) -> bool {
        let key = key.intern_property_key_lease(self.domain());
        let lookup = self.lookup(&key).expect("own domain");
        let added = lookup.position.is_none();
        lookup.define(property);
        added
    }

    /// Defines a batch of properties onto this store in a single shared
    /// `Layout` build (when non-dictionary and within `DICTIONARY_WIDTH`),
    /// eliminating intermediate transition shapes and incremental `IdIndex`
    /// rebuilds. Returns the count of newly inserted array-index keys.
    pub(crate) fn define_batch_properties(&mut self, entries: Vec<(KeyLease, Property)>) -> usize {
        if entries.is_empty() {
            return 0;
        }
        let existing_len = self.layout.len;
        let max_total = existing_len.saturating_add(entries.len());
        if self.layout.dictionary || entries.len() == 1 || max_total > DICTIONARY_WIDTH {
            let mut added_indices = 0;
            for (key, property) in entries {
                let lookup = self.lookup(&key).expect("own domain");
                let added = lookup.position.is_none();
                lookup.define(property);
                if added && key.array_index().is_some() {
                    added_indices += 1;
                }
            }
            return added_indices;
        }

        let mut new_entries = Vec::with_capacity(max_total);
        let mut new_keys = Vec::with_capacity(max_total);
        let mut index = if max_total > storage::LINEAR_WIDTH {
            IdIndex::with_capacity(max_total)
        } else {
            IdIndex::unallocated()
        };
        let mut index_count = 0u32;
        let mut key_bytes = 0usize;

        if existing_len > 0 {
            let data = self.layout.data.borrow();
            for (pos, (entry, key)) in data.entries[..existing_len]
                .iter()
                .zip(data.keys[..existing_len].iter())
                .enumerate()
            {
                let slot = pos as u32;
                new_entries.push(ShapeEntry {
                    key: entry.key,
                    slot,
                    order: slot,
                    attrs: entry.attrs,
                    reserved: 0,
                });
                if key.array_index().is_some() {
                    index_count += 1;
                }
                key_bytes += storage::LayoutData::key_bytes(key);
                if index.allocated() {
                    index.insert_unique_unchecked(entry.key, pos);
                }
                new_keys.push(key.clone());
            }
        }

        self.invalidate_dependencies();
        self.cold.clear_guard();
        self.values.reserve(entries.len());

        let mut added_indices = 0usize;
        for (key, property) in entries {
            assert!(key.belongs_to(self.domain()), "own domain");
            let existing_pos = if index.allocated() {
                index.find_position(key.id())
            } else {
                new_entries.iter().position(|entry| entry.key == key.id())
            };
            let attrs = Attributes::of(&property);
            if let Some(pos) = existing_pos {
                new_entries[pos].attrs = attrs;
                if let Some(pair) = property.shared_accessors() {
                    self.values[pos] = Value::undefined();
                    self.cold
                        .get_or_insert_with(Box::default)
                        .insert(pos as u32, pair);
                } else {
                    self.values[pos] = property.value;
                    if let Some(slots) = self.cold.as_mut() {
                        slots.remove(&(pos as u32));
                        if slots.is_empty() {
                            self.cold.clear();
                        }
                    }
                }
            } else {
                let pos = new_entries.len();
                assert!(
                    pos <= MAX_LAYOUT_SLOT as usize,
                    "layout slot index exceeds MAX_LAYOUT_SLOT"
                );
                let slot = pos as u32;
                new_entries.push(ShapeEntry {
                    key: key.id(),
                    slot,
                    order: slot,
                    attrs,
                    reserved: 0,
                });
                if key.array_index().is_some() {
                    index_count += 1;
                    added_indices += 1;
                }
                key_bytes += storage::LayoutData::key_bytes(&key);
                if index.allocated() {
                    index.insert_unique_unchecked(key.id(), pos);
                }
                new_keys.push(key);
                if let Some(pair) = property.shared_accessors() {
                    self.values.push(Value::undefined());
                    self.cold
                        .get_or_insert_with(Box::default)
                        .insert(slot, pair);
                } else {
                    self.values.push(property.value);
                }
            }
        }

        let total_len = new_entries.len();
        if total_len <= storage::LINEAR_WIDTH && index.allocated() {
            index = IdIndex::unallocated();
        }
        let owner = PropertyOwner::new(self.domain().clone());
        let root = owner.root_for(self.prototype.as_ref(), self.layout.flavor);
        let data = storage::LayoutData::from_parts(
            root.budget.clone(),
            new_entries,
            new_keys,
            index,
            index_count,
            key_bytes,
        );
        root.budget.add(size_of::<Layout>());
        let mut next = Layout {
            budget: root.budget.clone(),
            domain: self.domain().clone(),
            id: self.domain().next_layout_id(),
            data: Rc::new(RefCell::new(data)),
            len: total_len,
            links: OnceCell::new(),
            dictionary: false,
            epoch: std::cell::Cell::new(0),
            deferred_seed: false,
            transient: false,
            edits: self.layout.edits,
            prototype: root.prototype.clone(),
            flavor: self.layout.flavor,
            capacity_hint: std::cell::Cell::new(0),
            append_misses: std::cell::Cell::new(0),
        };
        next.set_root(root);
        crate::diagnostics::count!(property_shape_nodes_created);
        self.layout = Rc::new(next);
        self.verify();
        added_indices
    }
    pub(crate) fn read_data_slot(&self, key: &KeyLease) -> (OwnDataPropertyRead, Option<usize>) {
        assert!(key.belongs_to(self.domain()), "own domain");
        self.read_data_slot_by_id(key.id())
    }
    #[inline(always)]
    pub(crate) fn read_data_slot_by_id(
        &self,
        key_id: KeyId,
    ) -> (OwnDataPropertyRead, Option<usize>) {
        let Some(entry) = self.layout.entry_for_key(key_id) else {
            return (OwnDataPropertyRead::Missing, None);
        };
        let position = entry.slot as usize;
        if entry.attrs.has(Attributes::ACCESSOR) {
            (OwnDataPropertyRead::NeedsSlowPath, None)
        } else {
            (
                OwnDataPropertyRead::Data(crate::bytecode::frame_bank::clone_value_fast(
                    &self.values[position],
                )),
                Some(position),
            )
        }
    }
    #[inline(always)]
    pub(crate) fn writable_own_data_slot_by_id(&self, key_id: KeyId) -> Option<usize> {
        if self.layout.len == 0 {
            return None;
        }
        let entry = self.layout.entry_for_key(key_id)?;
        ((entry.attrs.0 & (Attributes::ACCESSOR | Attributes::WRITABLE)) == Attributes::WRITABLE)
            .then_some(entry.slot as usize)
    }
    pub(crate) fn own_data_read(&self, key: &str) -> OwnDataPropertyRead {
        if self.layout.len == 0 {
            return OwnDataPropertyRead::Missing;
        }
        let Some(key) = self.domain().find(key) else {
            return OwnDataPropertyRead::Missing;
        };
        self.read_data_slot(&key).0
    }
    pub(crate) fn write_existing_data(
        &mut self,
        key: &str,
        value: &Value,
        guard: impl FnOnce(&Value) -> bool,
    ) -> OwnDataPropertyWrite {
        if self.layout.len == 0 {
            return OwnDataPropertyWrite::NeedsSlowPath;
        }
        let Some(key) = self.domain().find(key) else {
            return OwnDataPropertyWrite::NeedsSlowPath;
        };
        self.write_existing_key(&key, value, guard)
    }
    pub(crate) fn write_existing_js_data(
        &mut self,
        key: &crate::JsString,
        value: &Value,
        guard: impl FnOnce(&Value) -> bool,
    ) -> OwnDataPropertyWrite {
        if self.layout.len == 0 {
            return OwnDataPropertyWrite::NeedsSlowPath;
        }
        let Some(key_id) = key.property_key_id(self.domain()) else {
            return OwnDataPropertyWrite::NeedsSlowPath;
        };
        self.write_existing_key_id(key_id, value, guard)
    }
    pub(crate) fn write_existing_key(
        &mut self,
        key: &KeyLease,
        value: &Value,
        guard: impl FnOnce(&Value) -> bool,
    ) -> OwnDataPropertyWrite {
        assert!(key.belongs_to(self.domain()), "own domain");
        self.write_existing_key_id(key.id(), value, guard)
    }
    pub(crate) fn write_existing_key_id(
        &mut self,
        key_id: KeyId,
        value: &Value,
        guard: impl FnOnce(&Value) -> bool,
    ) -> OwnDataPropertyWrite {
        let Some(entry) = self.layout.entry_for_key(key_id) else {
            return OwnDataPropertyWrite::NeedsSlowPath;
        };
        if entry.attrs.has(Attributes::ACCESSOR) {
            return OwnDataPropertyWrite::NeedsSlowPath;
        }
        let slot = entry.slot as usize;
        if !guard(&self.values[slot]) {
            return OwnDataPropertyWrite::NeedsSlowPath;
        }
        if !entry.attrs.has(Attributes::WRITABLE) {
            return OwnDataPropertyWrite::ReadOnly;
        }
        self.overwrite_guarded_data(slot, value.clone());
        self.verify_slot(slot);
        OwnDataPropertyWrite::Written
    }
    pub(crate) fn transform_descriptors(&mut self, frozen: bool) {
        let source = self.layout.clone();
        let label = Transition::Integrity { frozen };
        if let Some(next) = source.transition(label) {
            crate::diagnostics::count!(property_transition_hits);
            self.invalidate_dependencies();
            self.layout = next;
            self.bump_epoch();
            return;
        }
        let change = |attrs: Attributes| {
            let mut next = Attributes(attrs.0 & !Attributes::CONFIGURABLE);
            if frozen && !attrs.has(Attributes::ACCESSOR) {
                next.0 &= !Attributes::WRITABLE;
            }
            next
        };
        if source
            .entries()
            .iter()
            .all(|entry| change(entry.attrs) == entry.attrs)
        {
            return;
        }
        let mut next = source.copied(source.dictionary);
        for entry in &mut next.private_data().entries {
            entry.attrs = change(entry.attrs);
        }
        if !source.dictionary {
            next.set_parent(source.clone(), label);
        }
        crate::diagnostics::count!(property_transition_misses);
        crate::diagnostics::count!(property_shape_nodes_created);
        let next = Rc::new(next);
        if !source.dictionary {
            source.cache(label, &next);
        }
        self.invalidate_dependencies();
        self.layout = next;
        self.bump_epoch();
        self.verify();
    }
}

impl std::fmt::Debug for Layout {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Layout")
            .field("entries", &self.len)
            .field("dictionary", &self.dictionary)
            .finish()
    }
}

impl NamedStore {
    pub(crate) fn is_empty(&self) -> bool {
        self.len() == 0
    }
    pub(crate) fn contains_text(&self, key: &str) -> bool {
        if self.layout.len == 0 {
            return false;
        }
        self.domain()
            .find(key)
            .is_some_and(|k| self.position(&k).expect("own domain").is_some())
    }
    pub(crate) fn remove_text(&mut self, key: &str) -> Option<Property> {
        if self.layout.len == 0 {
            return None;
        }
        let key = self.domain().find(key)?;
        self.remove(&key).expect("own domain")
    }
    pub(crate) fn remove_js_string(&mut self, key: &crate::JsString) -> Option<Property> {
        if self.layout.len == 0 {
            return None;
        }
        let key = key.property_key_lease(self.domain())?;
        self.remove(&key).expect("own domain")
    }
    pub(crate) fn js_string_keys(&self) -> Vec<crate::JsString> {
        self.keys()
            .into_iter()
            .filter(|key| key.symbol().is_none())
            .map(|key| key.js_string().clone())
            .collect()
    }
}
