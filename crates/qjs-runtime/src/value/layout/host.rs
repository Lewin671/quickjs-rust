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
                values: ValueSlots::empty(),
                layout: layout.clone(),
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
    pub(crate) fn read_data_slot(&self, key: &KeyLease) -> (OwnDataPropertyRead, Option<usize>) {
        assert!(key.belongs_to(self.domain()), "own domain");
        let Some(entry) = self.layout.entry_for_key(key.id()) else {
            return (OwnDataPropertyRead::Missing, None);
        };
        let position = entry.slot as usize;
        if entry.attrs.has(Attributes::ACCESSOR) {
            (OwnDataPropertyRead::NeedsSlowPath, None)
        } else {
            (
                OwnDataPropertyRead::Data(self.values[position].clone()),
                Some(position),
            )
        }
    }
    pub(crate) fn own_data_read(&self, key: &str) -> OwnDataPropertyRead {
        let Some(key) = self.domain().find(key) else {
            return OwnDataPropertyRead::Missing;
        };
        self.read_data_slot(&key).0
    }
    pub(super) fn write_existing_data_deferred(
        &mut self,
        key: &str,
        value: &Value,
        guard: impl FnOnce(&Value) -> bool,
        deferred: &mut fast_cell::DeferredDrops,
    ) -> OwnDataPropertyWrite {
        let Some(key) = self.domain().find(key) else {
            return OwnDataPropertyWrite::NeedsSlowPath;
        };
        self.write_existing_key_deferred(&key, value, guard, deferred)
    }
    pub(super) fn write_existing_js_data_deferred(
        &mut self,
        key: &crate::JsString,
        value: &Value,
        guard: impl FnOnce(&Value) -> bool,
        deferred: &mut fast_cell::DeferredDrops,
    ) -> OwnDataPropertyWrite {
        let Some(key) = key.property_key_lease(self.domain()) else {
            return OwnDataPropertyWrite::NeedsSlowPath;
        };
        self.write_existing_key_deferred(&key, value, guard, deferred)
    }
    pub(super) fn write_existing_key_deferred(
        &mut self,
        key: &KeyLease,
        value: &Value,
        guard: impl FnOnce(&Value) -> bool,
        deferred: &mut fast_cell::DeferredDrops,
    ) -> OwnDataPropertyWrite {
        assert!(key.belongs_to(self.domain()), "own domain");
        let Some(entry) = self.layout.entry_for_key(key.id()) else {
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
        self.overwrite_guarded_data_deferred(slot, value.clone(), deferred);
        self.verify_slot(slot);
        OwnDataPropertyWrite::Written
    }
    pub(crate) fn write_existing_data(
        &mut self,
        key: &str,
        value: &Value,
        guard: impl FnOnce(&Value) -> bool,
    ) -> OwnDataPropertyWrite {
        let mut deferred = fast_cell::DeferredDrops::default();
        let res = self.write_existing_data_deferred(key, value, guard, &mut deferred);
        deferred.finish();
        res
    }
    pub(crate) fn write_existing_js_data(
        &mut self,
        key: &crate::JsString,
        value: &Value,
        guard: impl FnOnce(&Value) -> bool,
    ) -> OwnDataPropertyWrite {
        let Some(key) = key.property_key_lease(self.domain()) else {
            return OwnDataPropertyWrite::NeedsSlowPath;
        };
        self.write_existing_key(&key, value, guard)
    }
    pub(crate) fn write_existing_key(
        &mut self,
        key: &KeyLease,
        value: &Value,
        guard: impl FnOnce(&Value) -> bool,
    ) -> OwnDataPropertyWrite {
        assert!(key.belongs_to(self.domain()), "own domain");
        let Some(entry) = self.layout.entry_for_key(key.id()) else {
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
        self.domain()
            .find(key)
            .is_some_and(|k| self.position(&k).expect("own domain").is_some())
    }
    pub(super) fn contains_js_string(&self, key: &crate::JsString) -> bool {
        key.property_key_lease(self.domain())
            .is_some_and(|k| self.position(&k).expect("own domain").is_some())
    }
    pub(super) fn any_non_configurable(&self) -> bool {
        self.layout
            .entries()
            .iter()
            .any(|entry| !entry.attrs.has(Attributes::CONFIGURABLE))
    }
    pub(crate) fn remove_text(&mut self, key: &str) -> Option<Property> {
        let key = self.domain().find(key)?;
        self.remove(&key).expect("own domain")
    }
    pub(crate) fn remove_js_string(&mut self, key: &crate::JsString) -> Option<Property> {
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
