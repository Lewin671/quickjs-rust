//! Hybrid 64-bit bitmask + overflow `BTreeSet` hole storage for `ArrayColdData`.
//!
//! Indices `< 64` are tracked in an inline `u64` mask with zero heap allocation;
//! indices `>= 64` spill into a `BTreeSet<usize>`.

use std::collections::BTreeSet;

#[derive(Default, Debug)]
pub(super) struct HoleSet {
    low_mask: u64,
    // Intentionally boxed so `HoleSet` stays 16 B (`ArrayColdData` 32 B) in the
    // common case where no hole index is `>= 64`.
    #[allow(clippy::box_collection)]
    high: Option<Box<BTreeSet<usize>>>,
}

impl HoleSet {
    #[inline(always)]
    pub(super) fn is_empty(&self) -> bool {
        self.low_mask == 0 && self.high.as_deref().is_none_or(BTreeSet::is_empty)
    }

    #[inline(always)]
    pub(super) fn len(&self) -> usize {
        (self.low_mask.count_ones() as usize) + self.high.as_deref().map_or(0, BTreeSet::len)
    }

    #[inline(always)]
    pub(super) fn contains(&self, index: usize) -> bool {
        if index < 64 {
            (self.low_mask & (1_u64 << index)) != 0
        } else {
            self.high.as_deref().is_some_and(|h| h.contains(&index))
        }
    }

    #[inline(always)]
    pub(super) fn insert(&mut self, index: usize) -> bool {
        if index < 64 {
            let bit = 1_u64 << index;
            let inserted = (self.low_mask & bit) == 0;
            self.low_mask |= bit;
            inserted
        } else {
            self.high.get_or_insert_with(Box::default).insert(index)
        }
    }

    #[inline(always)]
    pub(super) fn remove(&mut self, index: usize) -> bool {
        if index < 64 {
            let bit = 1_u64 << index;
            let removed = (self.low_mask & bit) != 0;
            self.low_mask &= !bit;
            removed
        } else if let Some(high) = self.high.as_deref_mut() {
            high.remove(&index)
        } else {
            false
        }
    }

    #[inline(always)]
    pub(super) fn clear(&mut self) {
        self.low_mask = 0;
        self.high = None;
    }

    #[inline]
    pub(super) fn extend_range(&mut self, start: usize, end_exclusive: usize) {
        if start >= end_exclusive {
            return;
        }
        if start < 64 {
            let lo_end = end_exclusive.min(64);
            let count = lo_end - start;
            let bits = if count == 64 {
                u64::MAX
            } else {
                ((1_u64 << count) - 1) << start
            };
            self.low_mask |= bits;
        }
        if end_exclusive > 64 {
            self.high
                .get_or_insert_with(Box::default)
                .extend(start.max(64)..end_exclusive);
        }
    }

    #[inline]
    pub(super) fn retain_below(&mut self, limit: usize) {
        if limit == 0 {
            self.low_mask = 0;
            self.high = None;
        } else if limit < 64 {
            self.low_mask &= (1_u64 << limit) - 1;
            self.high = None;
        } else if let Some(high) = self.high.as_deref_mut() {
            high.retain(|&index| index < limit);
            if high.is_empty() {
                self.high = None;
            }
        }
    }

    #[cfg(test)]
    #[inline]
    pub(super) fn first_hole(&self) -> Option<usize> {
        if self.low_mask != 0 {
            Some(self.low_mask.trailing_zeros() as usize)
        } else {
            self.high.as_deref().and_then(|h| h.first().copied())
        }
    }

    pub(super) fn from_vec(indices: Vec<usize>) -> Self {
        let mut set = Self::default();
        for index in indices {
            set.insert(index);
        }
        set
    }
}

impl super::ArrayRef {
    /// Direct dense overwrite (`index < elements.len()`) or zero-clone
    /// sequential append / pre-sized fill (`index == elements.len()` with
    /// `cold == None`), avoiding `ArrayRef::clone`, `ArrayRef::set`, and
    /// `Vec::resize`.
    #[inline]
    pub(crate) fn try_write_or_append_dense_index_owned(
        &self,
        index: usize,
        value: crate::Value,
        can_append: impl FnOnce() -> bool,
    ) -> Result<(), crate::Value> {
        if index >= super::MAX_DENSE_STORAGE_LENGTH || self.0.state.frozen() {
            return Err(value);
        }
        if self.0.cold.get().is_none() {
            let Ok(mut elements) = self.0.elements.try_borrow_mut() else {
                return Err(value);
            };
            let len = elements.len();
            if index < len {
                let old = std::mem::replace(&mut elements[index], value);
                drop(elements);
                crate::bytecode::frame_bank::drop_value_cold_if_heap(old);
                return Ok(());
            }
            if index == len
                && self.0.state.extensible()
                && (index < self.0.state.length() || self.0.state.length_writable())
                && can_append()
            {
                elements.push(value);
                if index >= self.0.state.length() {
                    self.0.state.set_length(index + 1);
                }
                return Ok(());
            }
            return Err(value);
        }
        self.try_overwrite_dense_index_owned(index, value)
    }

    /// Borrowing counterpart to [`Self::try_write_or_append_dense_index_owned`].
    #[inline]
    pub(crate) fn try_write_or_append_dense_index(
        &self,
        index: usize,
        value: &crate::Value,
        can_append: impl FnOnce() -> bool,
    ) -> bool {
        if index >= super::MAX_DENSE_STORAGE_LENGTH || self.0.state.frozen() {
            return false;
        }
        if self.0.cold.get().is_none() {
            let Ok(mut elements) = self.0.elements.try_borrow_mut() else {
                return false;
            };
            let len = elements.len();
            if index < len {
                let cloned = crate::bytecode::frame_bank::clone_value_fast(value);
                let old = std::mem::replace(&mut elements[index], cloned);
                drop(elements);
                crate::bytecode::frame_bank::drop_value_cold_if_heap(old);
                return true;
            }
            if index == len
                && self.0.state.extensible()
                && (index < self.0.state.length() || self.0.state.length_writable())
                && can_append()
            {
                elements.push(crate::bytecode::frame_bank::clone_value_fast(value));
                if index >= self.0.state.length() {
                    self.0.state.set_length(index + 1);
                }
                return true;
            }
            return false;
        }
        self.try_overwrite_dense_index(index, value)
    }

    /// Defines a single dense element at `index` on a freshly created plain
    /// extensible array without consulting the prototype chain (exact
    /// `CreateDataProperty` semantics for `Array.prototype.map` / `filter`).
    #[inline]
    pub(crate) fn try_define_plain_dense_index(
        &self,
        index: usize,
        value: crate::Value,
    ) -> Result<(), crate::Value> {
        if index >= super::MAX_DENSE_STORAGE_LENGTH
            || self.0.cold.get().is_some()
            || !self.0.state.extensible()
            || self.0.state.sealed()
            || self.0.state.frozen()
            || !self.0.state.length_writable()
        {
            return Err(value);
        }
        let Ok(mut elements) = self.0.elements.try_borrow_mut() else {
            return Err(value);
        };
        if index != elements.len() {
            return Err(value);
        }
        elements.push(value);
        if index >= self.0.state.length() {
            self.0.state.set_length(index + 1);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::HoleSet;

    #[test]
    fn hole_set_low_high_ranges_and_truncation() {
        let mut set = HoleSet::default();
        assert!(set.is_empty());
        assert_eq!(set.len(), 0);
        assert_eq!(set.first_hole(), None);

        // Low-64 range (zero high allocation).
        set.extend_range(0, 64);
        assert_eq!(set.len(), 64);
        assert!(set.high.is_none());
        assert_eq!(set.first_hole(), Some(0));
        assert!(set.contains(0));
        assert!(set.contains(63));
        assert!(!set.contains(64));

        assert!(set.remove(0));
        assert!(!set.remove(0));
        assert_eq!(set.first_hole(), Some(1));
        assert_eq!(set.len(), 63);

        // Spanning 64 boundary.
        set.extend_range(60, 70);
        assert_eq!(set.len(), 69);
        assert!(set.contains(64));
        assert!(set.contains(69));
        assert!(!set.contains(70));

        // Retain below 66 keeps 64..66.
        set.retain_below(66);
        assert!(set.contains(65));
        assert!(!set.contains(66));
        assert_eq!(set.len(), 65);

        // Retain below 10 clears high and masks low.
        set.retain_below(10);
        assert!(set.high.is_none());
        assert!(set.contains(9));
        assert!(!set.contains(10));
        assert_eq!(set.len(), 9);

        // Retain below 0 empties completely.
        set.retain_below(0);
        assert!(set.is_empty());
        assert_eq!(set.first_hole(), None);
    }
}
