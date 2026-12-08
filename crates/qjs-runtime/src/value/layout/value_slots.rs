//! Owning value slots, inline through width four. Descriptor/key/order metadata
//! remains exclusively in Layout. Moving between Inline and Heap preserves
//! ownership and slot order; heap stores keep capacity after removals to avoid
//! churn.
use crate::Value;
use std::ops::{Deref, DerefMut};

const INLINE_CAP: usize = 4;

pub(super) enum ValueSlots {
    Inline { len: u8, slots: [Value; INLINE_CAP] },
    Heap(Vec<Value>),
}

impl ValueSlots {
    #[inline(always)]
    pub(super) const fn empty() -> Self {
        Self::Inline {
            len: 0,
            slots: [
                Value::undefined(),
                Value::undefined(),
                Value::undefined(),
                Value::undefined(),
            ],
        }
    }

    pub(super) fn from_vec(mut values: Vec<Value>) -> Self {
        let len = values.len();
        if len > INLINE_CAP {
            return Self::Heap(values);
        }
        let mut slots = [
            Value::undefined(),
            Value::undefined(),
            Value::undefined(),
            Value::undefined(),
        ];
        for i in (0..len).rev() {
            slots[i] = values.pop().expect("inline slot");
        }
        Self::Inline {
            len: len as u8,
            slots,
        }
    }

    #[inline(always)]
    pub(super) fn one(value: Value) -> Self {
        Self::Inline {
            len: 1,
            slots: [
                value,
                Value::undefined(),
                Value::undefined(),
                Value::undefined(),
            ],
        }
    }

    #[inline(always)]
    pub(super) fn pair(values: [Value; 2]) -> Self {
        let [first, second] = values;
        Self::Inline {
            len: 2,
            slots: [first, second, Value::undefined(), Value::undefined()],
        }
    }

    pub(super) fn reserve(&mut self, additional: usize) {
        let needed = self
            .len()
            .checked_add(additional)
            .expect("slot capacity overflow");
        if needed <= self.capacity() {
            return;
        }
        match self {
            Self::Heap(values) => values.reserve(additional),
            Self::Inline { len, slots } => {
                let count = usize::from(*len);
                let mut values = Vec::with_capacity(needed);
                for slot in slots.iter_mut().take(count) {
                    values.push(std::mem::replace(slot, Value::undefined()));
                }
                *self = Self::Heap(values);
            }
        }
    }

    pub(super) fn extend(&mut self, values: impl ExactSizeIterator<Item = Value>) {
        self.reserve(values.len());
        match self {
            Self::Heap(slots) => slots.extend(values),
            Self::Inline { len, slots } => {
                let mut cursor = usize::from(*len);
                for value in values {
                    debug_assert!(cursor < INLINE_CAP);
                    slots[cursor] = value;
                    cursor += 1;
                }
                *len = cursor as u8;
            }
        }
    }

    #[inline]
    pub(super) fn push(&mut self, value: Value) {
        match self {
            Self::Inline { len, slots } if usize::from(*len) < INLINE_CAP => {
                let idx = usize::from(*len);
                slots[idx] = value;
                *len = (idx + 1) as u8;
            }
            Self::Inline { slots, .. } => {
                let mut values = Vec::with_capacity(8);
                for slot in slots.iter_mut() {
                    values.push(std::mem::replace(slot, Value::undefined()));
                }
                values.push(value);
                *self = Self::Heap(values);
            }
            Self::Heap(values) => values.push(value),
        }
    }

    pub(super) fn pop(&mut self) -> Option<Value> {
        match self {
            Self::Inline { len, slots } => {
                if *len == 0 {
                    return None;
                }
                let idx = usize::from(*len) - 1;
                *len = idx as u8;
                Some(std::mem::replace(&mut slots[idx], Value::undefined()))
            }
            Self::Heap(values) => values.pop(),
        }
    }

    pub(super) fn swap_remove(&mut self, index: usize) -> Value {
        match self {
            Self::Heap(values) => values.swap_remove(index),
            Self::Inline { len, slots } => {
                let count = usize::from(*len);
                assert!(index < count, "valid slot swap_remove");
                let last = count - 1;
                *len = last as u8;
                if index == last {
                    std::mem::replace(&mut slots[last], Value::undefined())
                } else {
                    let tail = std::mem::replace(&mut slots[last], Value::undefined());
                    std::mem::replace(&mut slots[index], tail)
                }
            }
        }
    }

    pub(super) fn remove(&mut self, index: usize) -> Value {
        match self {
            Self::Heap(values) => values.remove(index),
            Self::Inline { len, slots } => {
                let count = usize::from(*len);
                assert!(index < count, "valid slot removal");
                let removed = std::mem::replace(&mut slots[index], Value::undefined());
                for i in index..count - 1 {
                    slots[i] = std::mem::replace(&mut slots[i + 1], Value::undefined());
                }
                *len = (count - 1) as u8;
                removed
            }
        }
    }

    #[inline(always)]
    pub(super) fn capacity(&self) -> usize {
        match self {
            Self::Heap(values) => values.capacity(),
            Self::Inline { .. } => INLINE_CAP,
        }
    }

    #[inline(always)]
    pub(super) fn get_slot(&self, index: usize) -> Option<&Value> {
        match self {
            Self::Inline { len, slots } => {
                if index < usize::from(*len) {
                    slots.get(index)
                } else {
                    None
                }
            }
            Self::Heap(values) => values.get(index),
        }
    }

    #[inline(always)]
    pub(super) fn get_slot_mut(&mut self, index: usize) -> Option<&mut Value> {
        match self {
            Self::Inline { len, slots } => {
                if index < usize::from(*len) {
                    slots.get_mut(index)
                } else {
                    None
                }
            }
            Self::Heap(values) => values.get_mut(index),
        }
    }
}

impl Deref for ValueSlots {
    type Target = [Value];
    #[inline(always)]
    fn deref(&self) -> &[Value] {
        match self {
            Self::Inline { len, slots } => &slots[..usize::from(*len)],
            Self::Heap(values) => values,
        }
    }
}

impl DerefMut for ValueSlots {
    #[inline(always)]
    fn deref_mut(&mut self) -> &mut [Value] {
        match self {
            Self::Inline { len, slots } => &mut slots[..usize::from(*len)],
            Self::Heap(values) => values,
        }
    }
}

impl<'a> IntoIterator for &'a mut ValueSlots {
    type Item = &'a mut Value;
    type IntoIter = std::slice::IterMut<'a, Value>;
    fn into_iter(self) -> Self::IntoIter {
        self.iter_mut()
    }
}

#[cfg(all(target_pointer_width = "64", not(feature = "portable-value")))]
const _: () = assert!(std::mem::size_of::<ValueSlots>() == 40);
#[cfg(any(not(target_pointer_width = "64"), feature = "portable-value"))]
const _: () = assert!(std::mem::size_of::<ValueSlots>() == 72);
