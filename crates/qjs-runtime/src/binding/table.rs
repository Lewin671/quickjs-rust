//! Canonical realm/module binding tables. Name-to-cell mappings may change;
//! cells retain declaration authority. Mapping generations invalidate cell-route
//! caches, never values. Only diagnostics may snapshot the table's values.
use super::BindingCell;
use crate::Value;
use std::{cell::RefCell, collections::HashMap, rc::Rc};

#[derive(Clone, Default)]
pub(crate) struct DynamicBindings(Rc<DynamicBindingsInner>);

#[derive(Default)]
struct DynamicBindingsInner {
    map: RefCell<crate::value::name_hash::NameMap<String, BindingCell>>,
    /// Advanced by every change to which cell a name maps to -- a new name,
    /// a replaced or removed cell -- but not by writes through a cell. Equal
    /// generations mean every name still maps to the cell it did.
    generation: std::cell::Cell<u64>,
}

impl DynamicBindings {
    pub(crate) fn new() -> Self {
        Self::default()
    }

    /// The map for a change that may alter which cell a name maps to.
    fn mapping_mut(
        &self,
    ) -> std::cell::RefMut<'_, crate::value::name_hash::NameMap<String, BindingCell>> {
        self.0.generation.set(
            self.0
                .generation
                .get()
                .checked_add(1)
                .unwrap_or_else(|| std::process::abort()),
        );
        self.0.map.borrow_mut()
    }

    /// See `DynamicBindingsInner::generation`.
    pub(crate) fn generation(&self) -> u64 {
        self.0.generation.get()
    }

    /// Whether `other` is this same environment.
    pub(crate) fn ptr_eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }

    #[inline]
    pub(crate) fn address(&self) -> usize {
        Rc::as_ptr(&self.0) as usize
    }

    #[inline]
    pub(crate) fn strong_count(&self) -> usize {
        Rc::strong_count(&self.0)
    }

    pub(crate) fn release_into(self, pending: &mut Vec<Value>) {
        if let Some(inner) = Rc::into_inner(self.0) {
            for (_, cell) in inner.map.into_inner() {
                cell.release_into(pending);
            }
        }
    }

    pub(crate) fn visit_gc_edges(&self, visitor: &mut crate::gc::GcVisitor<'_>) {
        if let Ok(map) = self.0.map.try_borrow() {
            for cell in map.values() {
                visitor.visit_binding_cell(cell);
            }
        }
    }

    pub(crate) fn clear_cycle_edges(&self) {
        if let Ok(mut map) = self.0.map.try_borrow_mut() {
            map.clear();
        }
    }

    pub(crate) fn clear_and_invalidate(&self, pending: &mut Vec<Value>) {
        if let Ok(mut map) = self.0.map.try_borrow_mut() {
            if map.is_empty() {
                return;
            }
            self.0.generation.set(
                self.0
                    .generation
                    .get()
                    .checked_add(1)
                    .unwrap_or_else(|| std::process::abort()),
            );
            for (_, cell) in map.drain() {
                cell.invalidate_object_route();
                cell.clear_cycle_edges(pending);
            }
        }
    }

    pub(crate) fn from_values(values: HashMap<String, Value>) -> Self {
        Self::from_values_with_tag(values, 0)
    }

    pub(crate) fn from_realm_values(values: HashMap<String, Value>, realm_tag: u16) -> Self {
        debug_assert_ne!(realm_tag, 0);
        Self::from_values_with_tag(values, realm_tag)
    }

    fn from_values_with_tag(values: HashMap<String, Value>, realm_tag: u16) -> Self {
        Self(Rc::new(DynamicBindingsInner {
            map: RefCell::new(
                values
                    .into_iter()
                    .map(|(name, value)| {
                        (
                            name.clone(),
                            BindingCell::new_object_storage_with_tag(name, value, realm_tag),
                        )
                    })
                    .collect(),
            ),
            generation: std::cell::Cell::new(0),
        }))
    }

    pub(crate) fn get(&self, name: &str) -> Option<Value> {
        self.0
            .map
            .borrow()
            .get(name)
            .and_then(BindingCell::value_if_initialized)
    }

    pub(crate) fn cell(&self, name: &str) -> Option<BindingCell> {
        self.0.map.borrow().get(name).cloned()
    }

    /// Publishes object/host data only; existing declaratives keep their policy.
    pub(crate) fn insert(&self, name: String, value: Value) -> Option<Value> {
        self.insert_with_tag(name, value, 0)
    }

    /// Publishes object/host data in a realm table; existing declaratives keep
    /// their policy. Newly created cells carry `realm_tag` for O(1) `is_binding_cell`.
    pub(crate) fn insert_realm(&self, name: String, value: Value, realm_tag: u16) -> Option<Value> {
        debug_assert_ne!(realm_tag, 0);
        self.insert_with_tag(name, value, realm_tag)
    }

    fn insert_with_tag(&self, name: String, value: Value, realm_tag: u16) -> Option<Value> {
        if let Some(binding) = self.0.map.borrow().get(&name) {
            let previous = binding.value_if_initialized();
            binding.publish_object_value(value);
            return previous;
        }
        self.mapping_mut().insert(
            name.clone(),
            BindingCell::new_object_storage_with_tag(name, value, realm_tag),
        );
        None
    }

    /// Inserts a lazily-realized Tier-B built-in `ObjectStorage` binding
    /// without advancing `generation`.
    ///
    /// Soundness: every read/probe of a lazy built-in name realizes its family
    /// before observing absence or populating any cache, and existing lexical
    /// bindings are preserved (`publish_object_value` declines `Lexical`), so
    /// no live cell route or `realm_binding_generation` guard is invalidated.
    pub(crate) fn insert_lazy_builtin(
        &self,
        name: String,
        value: Value,
        realm_tag: u16,
    ) -> Option<Value> {
        let mut map = self.0.map.borrow_mut();
        if let Some(binding) = map.get(&name) {
            let previous = binding.value_if_initialized();
            binding.publish_object_value(value);
            return previous;
        }
        map.insert(
            name.clone(),
            BindingCell::new_realm_object_storage(name, value, realm_tag),
        );
        None
    }

    pub(crate) fn insert_cell(&self, name: String, upvalue: BindingCell) {
        self.mapping_mut().insert(name, upvalue);
    }

    pub(crate) fn remove(&self, name: &str) -> Option<Value> {
        self.mapping_mut()
            .remove(name)
            .and_then(|binding| binding.value_if_initialized())
    }

    pub(crate) fn contains_key(&self, name: &str) -> bool {
        self.0.map.borrow().contains_key(name)
    }

    pub(crate) fn snapshot(&self) -> HashMap<String, Value> {
        self.0
            .map
            .borrow()
            .iter()
            .filter_map(|(name, binding)| {
                binding
                    .value_if_initialized()
                    .map(|value| (name.clone(), value))
            })
            .collect()
    }
}
