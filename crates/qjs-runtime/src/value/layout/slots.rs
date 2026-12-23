//! Live data and cold accessor slots. Slot APIs require current layout validity.
use super::*;

impl NamedStore {
    pub(super) fn descriptor(&self, position: usize) -> Property {
        let entry = self.layout.entry(position);
        let attrs = entry.attrs;
        if attrs.has(Attributes::ACCESSOR) {
            let pair = &self.cold.as_deref().expect("accessor table")[&entry.slot];
            Property::from_shared_accessors(
                pair.clone(),
                attrs.has(Attributes::ENUMERABLE),
                attrs.has(Attributes::CONFIGURABLE),
            )
        } else {
            Property::data(
                self.values[position].clone(),
                attrs.has(Attributes::ENUMERABLE),
                attrs.has(Attributes::WRITABLE),
                attrs.has(Attributes::CONFIGURABLE),
            )
        }
    }
    pub(super) fn install(&mut self, position: usize, property: Property, existing: bool) {
        self.before_value_write(existing);
        if let Some(pair) = property.shared_accessors() {
            self.values[position] = Value::undefined();
            self.cold
                .get_or_insert_with(Box::default)
                .insert(position as u32, pair);
        } else {
            self.values[position] = property.value;
            if let Some(slots) = self.cold.as_mut() {
                slots.remove(&(position as u32));
                if slots.is_empty() {
                    self.cold.clear();
                }
            }
        }
    }
    pub(crate) fn data_slot(&self, key: &KeyLease) -> Result<Option<usize>, ForeignKey> {
        Ok(self
            .position(key)?
            .filter(|&position| !self.layout.entry(position).attrs.has(Attributes::ACCESSOR)))
    }
    /// Caller proved descriptor kind with a live shape/dictionary guard.
    pub(crate) fn probe_slot(&self, key: &KeyLease) -> crate::value::named::Probe {
        use crate::value::named::Probe;
        let Some(position) = self.position(key).expect("own domain") else {
            return Probe::Missing;
        };
        let entry = self.layout.entry(position);
        if entry.attrs.has(Attributes::ACCESSOR) {
            Probe::Accessor { slot: entry.slot }
        } else {
            Probe::Data {
                slot: entry.slot,
                writable: entry.attrs.has(Attributes::WRITABLE),
            }
        }
    }
    #[inline(always)]
    pub(crate) fn slot_value(&self, slot: usize) -> Option<&Value> {
        self.values.get_slot(slot)
    }
    #[inline(always)]
    pub(crate) fn slot_value_mut(&mut self, slot: usize) -> Option<&mut Value> {
        self.values.get_slot_mut(slot)
    }
    #[inline(always)]
    pub(crate) fn prepare_guarded_write(&mut self) {
        self.before_value_write(true);
    }
    #[inline(always)]
    pub(crate) fn overwrite_guarded_data(&mut self, slot: usize, value: Value) -> bool {
        if self.values.get_slot(slot).is_none() {
            return false;
        }
        self.before_value_write(true);
        let Some(target) = self.values.get_slot_mut(slot) else {
            return false;
        };
        crate::bytecode::frame_bank::store_slot(target, value);
        self.verify_slot(slot);
        true
    }
    #[inline(always)]
    pub(crate) fn load_guarded_data(&self, slot: usize) -> Option<Value> {
        let value = self.values.get_slot(slot)?;
        Some(match value.view() {
            crate::ValueView::Number(number) => Value::number(number),
            crate::ValueView::Boolean(b) => Value::boolean(b),
            crate::ValueView::Null => Value::null(),
            crate::ValueView::Undefined => Value::undefined(),
            other => other.to_value(),
        })
    }
    #[inline(always)]
    pub(crate) fn overwrite_guarded_number(&mut self, slot: usize, number: f64) -> bool {
        if slot >= self.values.len() {
            return false;
        }
        self.before_value_write(true);
        let target = &mut self.values[slot];
        if !target.overwrite_if_number(number) {
            *target = Value::number(number);
        }
        self.verify_slot(slot);
        true
    }
    #[inline(always)]
    pub(crate) fn load_guarded_number(&self, slot: usize) -> Option<f64> {
        match (self.values.get(slot)?).view() {
            crate::ValueView::Number(n) => Some(n),
            _ => None,
        }
    }
    /// One half of the accessor property in `slot`, which must be one.
    #[inline(always)]
    pub(crate) fn accessor_half_at(
        &self,
        slot: usize,
        half: crate::value::AccessorHalf,
    ) -> Option<crate::Function> {
        let entry = self.layout.entry_at(slot)?;
        if !entry.attrs.has(Attributes::ACCESSOR) {
            return None;
        }
        self.cold.as_deref()?.get(&entry.slot)?.half(half)
    }
    pub(crate) fn accessor_at(&self, slot: usize) -> Option<Property> {
        let entry = self.layout.entry_at(slot)?;
        entry
            .attrs
            .has(Attributes::ACCESSOR)
            .then(|| self.descriptor(slot))
    }
    #[cfg(test)]
    pub(crate) fn load_data(&self, slot: usize) -> Option<Value> {
        let entry = self.layout.entry_at(slot)?;
        (!entry.attrs.has(Attributes::ACCESSOR)).then(|| self.values[slot].clone())
    }
    /// None means accessor/missing; Some(false) is nonwritable own data.
    #[cfg(test)]
    pub(crate) fn replace_data(&mut self, slot: usize, value: Value) -> Option<bool> {
        let attrs = self.layout.entry_at(slot)?.attrs;
        if attrs.has(Attributes::ACCESSOR) {
            return None;
        }
        if !attrs.has(Attributes::WRITABLE) {
            return Some(false);
        }
        self.overwrite_guarded_data(slot, value);
        self.verify_slot(slot);
        Some(true)
    }
    pub(crate) fn data_value_mut(&mut self, slot: usize) -> Option<&mut Value> {
        let attrs = self.layout.entry_at(slot)?.attrs;
        if attrs.has(Attributes::ACCESSOR) || !attrs.has(Attributes::WRITABLE) {
            return None;
        }
        self.before_value_write(true);
        Some(&mut self.values[slot])
    }
    pub(crate) fn get_text(&self, key: &str) -> Option<Property> {
        if self.layout.len == 0 {
            return None;
        }
        self.get(&self.domain().find(key)?).expect("same domain")
    }
    pub(crate) fn get_js_string(&self, key: &crate::JsString) -> Option<Property> {
        if self.layout.len == 0 {
            return None;
        }
        let key_id = key.property_key_id(self.domain())?;
        let entry = self.layout.entry_for_key(key_id)?;
        Some(self.descriptor(entry.slot as usize))
    }
    /// Returns the `enumerable` flag of an own string-keyed property without
    /// cloning the property's value or upgrading `WeakKeyLease`.
    #[inline(always)]
    pub(crate) fn is_enumerable_js_string(&self, key: &crate::JsString) -> Option<bool> {
        if self.layout.len == 0 {
            return None;
        }
        let key_id = key.property_key_id(self.domain())?;
        let entry = self.layout.entry_for_key(key_id)?;
        Some(entry.attrs.has(Attributes::ENUMERABLE))
    }
    pub(crate) fn descriptors(&self) -> impl Iterator<Item = Property> + '_ {
        (0..self.len()).map(|slot| self.descriptor(slot))
    }
    pub(crate) fn defer_children(&mut self, pending: &mut Vec<Value>) {
        if let Some(prototype) = self.prototype.take() {
            let mut value = prototype.into_value();
            crate::value::teardown::defer_if_last(&mut value, pending);
        }
        for value in &mut self.values {
            crate::value::teardown::defer_if_last(value, pending);
        }
        if let Some(slots) = self.cold.as_mut() {
            for pair in slots.values_mut() {
                if let Some(pair) = Rc::get_mut(pair) {
                    pair.defer_children(pending);
                }
            }
        }
    }
    pub(crate) fn visit_gc_edges(&self, visitor: &mut crate::gc::GcVisitor<'_>) {
        if let Some(prototype) = &self.prototype {
            visitor.visit_prototype(prototype);
        }
        for slot in 0..self.values.len() {
            visitor.visit_value(&self.values[slot]);
        }
        if let Some(slots) = self.cold.as_deref() {
            for pair in slots.values() {
                visitor.visit_accessor(pair);
            }
        }
    }
    pub(crate) fn clear_cycle_edges(&mut self, pending: &mut Vec<Value>) {
        self.defer_children(pending);
        let empty = PropertyOwner::new(self.domain().clone()).empty_store();
        *self = empty;
    }
    pub(crate) fn clear_own_properties_preserving_prototype(&mut self, pending: &mut Vec<Value>) {
        let prototype = self.prototype.take();
        let flavor = self.layout.flavor;
        self.invalidate_dependencies();
        self.defer_children(pending);
        let owner = PropertyOwner::new(self.domain().clone());
        let mut empty = owner.empty_store();
        if prototype.is_some() || flavor != 0 {
            empty.rebase(prototype, flavor);
        }
        *self = empty;
    }
    #[cfg(test)]
    pub(crate) fn slot_matches(&self, slot: usize, key: &KeyLease) -> bool {
        self.layout.keys().get(slot) == Some(key)
    }
}
