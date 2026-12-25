//! Append-only descriptor arrays shared by prefix shapes. A tail append updates
//! the shared index once; prefix lookup rejects positions outside its own length.
//! Branches copy only their prefix. Private edits always detach the array first.
use super::*;
use std::cell::{Cell, Ref};

pub(super) const LINEAR_WIDTH: usize = 4;

#[derive(Clone, Default)]
pub(super) struct Budget(Rc<Cell<usize>>);
impl Budget {
    pub(super) fn add(&self, bytes: usize) {
        self.0.set(self.0.get() + bytes);
    }
    pub(super) fn sub(&self, bytes: usize) {
        self.0.set(self.0.get() - bytes);
    }
    pub(super) fn bytes(&self) -> usize {
        self.0.get()
    }
}

pub(super) struct LayoutData {
    budget: Budget,
    key_bytes: usize,
    pub(super) next_order: u32,
    pub(super) index_count: u32,
    pub(super) entries: Vec<ShapeEntry>,
    pub(super) keys: Vec<KeyLease>,
    pub(super) index: IdIndex,
}
impl LayoutData {
    pub(super) fn new(budget: Budget) -> Self {
        let data = Self {
            budget,
            key_bytes: 0,
            next_order: 0,
            index_count: 0,
            entries: Vec::new(),
            keys: Vec::new(),
            index: IdIndex::unallocated(),
        };
        data.budget.add(data.bytes());
        data
    }
    pub(super) fn from_parts(
        budget: Budget,
        entries: Vec<ShapeEntry>,
        keys: Vec<KeyLease>,
        index: IdIndex,
        index_count: u32,
        key_bytes: usize,
    ) -> Self {
        let next_order = entries.len() as u32;
        let data = Self {
            budget,
            key_bytes,
            next_order,
            index_count,
            entries,
            keys,
            index,
        };
        data.budget.add(data.bytes());
        data
    }
    pub(super) fn prefix(&self, len: usize) -> Self {
        for _ in 0..len {
            crate::diagnostics::count!(property_shape_field_copies);
        }
        let index = if len == self.entries.len() {
            self.index.clone()
        } else if len <= LINEAR_WIDTH {
            IdIndex::unallocated()
        } else {
            let mut index = IdIndex::with_capacity(len);
            for (position, entry) in self.entries[..len].iter().enumerate() {
                index.insert_unique_unchecked(entry.key, position);
            }
            index
        };
        let index_count = if len == self.keys.len() {
            self.index_count
        } else {
            self.keys[..len]
                .iter()
                .filter(|key| key.array_index().is_some())
                .count() as u32
        };
        let data = Self {
            budget: self.budget.clone(),
            key_bytes: self.keys[..len].iter().map(Self::key_bytes).sum(),
            next_order: if len == self.entries.len() {
                self.next_order
            } else {
                len as u32
            },
            index_count,
            entries: self.entries[..len].to_vec(),
            keys: self.keys[..len].to_vec(),
            index,
        };
        data.budget.add(data.bytes());
        data
    }
    pub(super) fn bytes(&self) -> usize {
        size_of::<Self>()
            + self.entries.capacity() * size_of::<ShapeEntry>()
            + self.keys.capacity() * size_of::<KeyLease>()
            + self.index.bytes()
            + self.key_bytes
    }
    pub(super) fn key_bytes(key: &KeyLease) -> usize {
        let string_bytes = match key.string().map(crate::JsString::units) {
            Some(crate::StringUnits::Latin1(bytes)) => bytes.len(),
            Some(crate::StringUnits::Wide(units)) => units.len() * 2,
            None => 0,
        };
        string_bytes + 64
    }
    pub(super) fn probe(&self, key: KeyId, counted: bool) -> IdProbe {
        if counted {
            crate::diagnostics::count!(property_id_probes);
        }
        if self.index.allocated() {
            return self.index.probe_uncounted(key);
        }
        IdProbe::linear(key, self.entries.iter().position(|entry| entry.key == key))
    }
    pub(super) fn append(&mut self, key: &KeyLease, attrs: Attributes, mut proof: IdProbe) {
        let before = self.bytes();
        if !self.index.allocated() && self.entries.len() >= LINEAR_WIDTH {
            self.index = IdIndex::new();
            for (position, entry) in self.entries.iter().enumerate() {
                self.index
                    .insert_at(self.index.probe_uncounted(entry.key), position);
            }
            proof = self.index.probe_uncounted(key.id());
        }
        assert!(
            self.entries.len() <= MAX_LAYOUT_SLOT as usize,
            "layout slot index exceeds MAX_LAYOUT_SLOT"
        );
        let slot = self.entries.len() as u32;
        self.entries.push(ShapeEntry {
            key: key.id(),
            slot,
            order: slot,
            attrs,
            reserved: 0,
        });
        self.keys.push(key.clone());
        if key.array_index().is_some() {
            self.index_count += 1;
        }
        self.key_bytes += Self::key_bytes(key);
        if self.index.allocated() {
            self.index.insert_at(proof, slot as usize);
        }
        self.next_order = self.next_order.max(self.entries.len() as u32);
        self.budget.add(self.bytes() - before);
    }
    pub(super) fn reaccount(&mut self, before: usize) {
        self.index_count = self
            .keys
            .iter()
            .filter(|key| key.array_index().is_some())
            .count() as u32;
        self.key_bytes = self.keys.iter().map(Self::key_bytes).sum();
        self.budget.sub(before);
        self.budget.add(self.bytes());
    }
    pub(super) fn edit(&mut self, edit: impl FnOnce(&mut Self)) {
        let before = self.bytes();
        edit(self);
        self.index_count = self
            .keys
            .iter()
            .filter(|key| key.array_index().is_some())
            .count() as u32;
        self.key_bytes = self.keys.iter().map(Self::key_bytes).sum();
        self.budget.sub(before);
        self.budget.add(self.bytes());
    }
}
impl Drop for LayoutData {
    fn drop(&mut self) {
        self.budget.sub(self.bytes());
    }
}
impl Layout {
    /// Number of descriptors in this immutable prefix.
    pub(crate) fn width(&self) -> usize {
        self.len
    }
    pub(super) fn entries(&self) -> Ref<'_, [ShapeEntry]> {
        Ref::map(self.data.borrow(), |data| &data.entries[..self.len])
    }
    pub(super) fn keys(&self) -> Ref<'_, [KeyLease]> {
        Ref::map(self.data.borrow(), |data| &data.keys[..self.len])
    }
    pub(super) fn entry(&self, position: usize) -> ShapeEntry {
        self.entries()[position]
    }
    pub(super) fn entry_at(&self, position: usize) -> Option<ShapeEntry> {
        self.entries().get(position).copied()
    }
    pub(super) fn probe(&self, key: KeyId) -> IdProbe {
        let mut proof = self.data.borrow().probe(key, true);
        proof.position = proof.position.filter(|&position| position < self.len);
        proof
    }
    #[inline(always)]
    pub(super) fn entry_for_key(&self, key: KeyId) -> Option<ShapeEntry> {
        let data = self.data.borrow();
        crate::diagnostics::count!(property_id_probes);
        // A shared tail can be wider than this receiver. Choose the read path
        // by its visible prefix, never by another shape's future fields.
        if self.len <= LINEAR_WIDTH {
            return data.entries[..self.len]
                .iter()
                .find(|entry| entry.key == key)
                .copied();
        }
        debug_assert!(data.index.allocated());
        let position = data.index.find_position(key)?;
        (position < self.len).then(|| data.entries[position])
    }
    #[cfg(any(test, debug_assertions))]
    pub(super) fn verify_position(&self, key: KeyId) -> Option<usize> {
        self.data
            .borrow()
            .probe(key, false)
            .position
            .filter(|&position| position < self.len)
    }
    pub(super) fn private_data(&mut self) -> &mut LayoutData {
        Rc::get_mut(&mut self.data)
            .expect("detached edit data")
            .get_mut()
    }
}
