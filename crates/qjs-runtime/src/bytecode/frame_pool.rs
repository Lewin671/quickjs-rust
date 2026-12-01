//! Cleared general-frame register storage and the common free-capacity budget.
//! Active frames retain only this data-only handle, never RuntimeServices.
//! Resource teardown precedes bin borrows; pooled capacities contain no cells,
//! Context, code, handlers or pending completion identities.
use std::cell::{Cell, RefCell};

use super::{
    frame_bank::{FrameStorage, store_slot},
    vm::{ColdFrame, FrameState},
};
use crate::Value;

pub(super) const MAX_RECORDS: usize = 64;
pub(super) const MAX_BYTES: usize = 256 * 1024;
pub(super) const MAX_RECORD_BYTES: usize = 16 * 1024;
const MAX_VECTORS: usize = 48;
const MAX_LOCAL_VECTORS: usize = 16;
const MAX_COLD: usize = 8;
const MAX_CAPACITY: usize = 256;

pub(super) struct LocalRegPool {
    buffers: Vec<Vec<Value>>,
    pool: std::rc::Rc<GeneralPool>,
}

impl LocalRegPool {
    #[inline]
    pub(super) fn new(pool: std::rc::Rc<GeneralPool>) -> Self {
        Self {
            buffers: Vec::new(),
            pool,
        }
    }

    #[cfg(debug_assertions)]
    #[inline]
    pub(super) fn set_poison(&self, poison: bool) {
        self.pool.set_poison(poison);
    }

    #[inline]
    pub(super) fn recycle_cold(&self, cold: Box<ColdFrame>) {
        self.pool.put_cold(cold);
    }

    #[inline(always)]
    pub(super) fn take(&mut self, len: usize) -> Vec<Value> {
        if !self.pool.is_poisoning()
            && let Some(mut values) = self.buffers.pop()
        {
            crate::diagnostics::count!(local_slot_pool_requests);
            if values.len() != len {
                if values.capacity() < len {
                    crate::diagnostics::count!(local_slot_allocations);
                }
                values.resize(len, Value::Undefined);
            }
            return values;
        }
        self.pool.take_registers(len)
    }

    #[inline(always)]
    pub(super) fn recycle(&mut self, mut values: Vec<Value>) {
        let cap = values.capacity();
        if cap == 0 || cap > MAX_CAPACITY {
            return;
        }
        if self.pool.is_poisoning() {
            self.pool.put_registers(values);
            return;
        }
        for slot in &mut values {
            store_slot(slot, Value::Undefined);
        }
        if self.buffers.len() < MAX_LOCAL_VECTORS {
            self.buffers.push(values);
        } else {
            self.pool.put_registers_cleared(values);
        }
    }
}

impl Drop for LocalRegPool {
    fn drop(&mut self) {
        for values in self.buffers.drain(..) {
            self.pool.put_registers_cleared(values);
        }
    }
}

struct FreeRegisters {
    values: Vec<Value>,
    poisoned: bool,
}

pub(super) struct GeneralPool {
    bytes: Cell<usize>,
    count: Cell<usize>,
    poison: Cell<bool>,
    registers: RefCell<Vec<FreeRegisters>>,
    // Retain the actual box allocation, not another by-value cold record.
    #[allow(clippy::vec_box)]
    cold: RefCell<Vec<Box<ColdFrame>>>,
}

impl GeneralPool {
    // Conservatively charge every directory's maximum allocation, including
    // headers and the Rc allocation. Vec capacities cannot exceed these caps.
    const DIRECTORY_BYTES: usize = MAX_RECORDS * size_of::<FrameStorage>()
        + MAX_VECTORS * size_of::<FreeRegisters>()
        + MAX_COLD * size_of::<Box<ColdFrame>>()
        + size_of::<Self>()
        + 2 * size_of::<usize>()
        + size_of::<super::frame_bank::StackPool>();

    pub(super) fn new(poison: bool) -> Self {
        Self {
            bytes: Cell::new(0),
            count: Cell::new(0),
            poison: Cell::new(poison),
            registers: RefCell::default(),
            cold: RefCell::default(),
        }
    }
    #[cfg(debug_assertions)]
    pub(super) fn set_poison(&self, poison: bool) {
        self.poison.set(poison);
    }
    #[inline(always)]
    pub(super) fn is_poisoning(&self) -> bool {
        cfg!(debug_assertions) && self.poison.get()
    }
    pub(super) fn reserve(&self, bytes: usize) -> bool {
        let total = self.bytes.get().saturating_add(bytes);
        if bytes > MAX_RECORD_BYTES
            || self.count.get() >= MAX_RECORDS
            || total.saturating_add(Self::DIRECTORY_BYTES) > MAX_BYTES
        {
            return false;
        }
        self.bytes.set(total);
        self.count.set(self.count.get() + 1);
        true
    }
    pub(super) fn release(&self, bytes: usize) {
        self.bytes.set(
            self.bytes
                .get()
                .checked_sub(bytes)
                .expect("retained byte charge"),
        );
        self.count.set(
            self.count
                .get()
                .checked_sub(1)
                .expect("retained record charge"),
        );
    }
    pub(super) fn take_registers(&self, len: usize) -> Vec<Value> {
        crate::diagnostics::count!(local_slot_pool_requests);
        let storage = self.registers.borrow_mut().pop();
        let Some(FreeRegisters {
            mut values,
            poisoned,
        }) = storage
        else {
            if len != 0 {
                crate::diagnostics::count!(local_slot_allocations);
            }
            return vec![Value::Undefined; len];
        };
        self.release(values.capacity() * size_of::<Value>());
        if poisoned {
            for slot in &mut values {
                assert!(
                    matches!(slot, Value::Number(value) if value.is_nan()),
                    "released register poison changed"
                );
                *slot = Value::Undefined;
            }
        }
        if values.len() != len {
            if values.capacity() < len {
                crate::diagnostics::count!(local_slot_allocations);
            }
            values.resize(len, Value::Undefined);
        }
        values
    }
    pub(super) fn put_registers(&self, mut values: Vec<Value>) {
        if values.capacity() == 0 || values.capacity() > MAX_CAPACITY {
            return;
        }
        // A released Value can tear down another suspended frame using this
        // pool. Finish that work before borrowing any free-bin directory.
        let poison = cfg!(debug_assertions) && self.poison.get();
        if poison {
            for slot in &mut values {
                store_slot(slot, Value::Number(f64::NAN));
            }
        } else {
            for slot in &mut values {
                store_slot(slot, Value::Undefined);
            }
        }
        let mut bin = self.registers.borrow_mut();
        if bin.len() < MAX_VECTORS && self.reserve(values.capacity() * size_of::<Value>()) {
            bin.push(FreeRegisters {
                values,
                poisoned: poison,
            });
        }
    }
    fn put_registers_cleared(&self, values: Vec<Value>) {
        if values.capacity() == 0 || values.capacity() > MAX_CAPACITY {
            return;
        }
        if self.is_poisoning() {
            self.put_registers(values);
            return;
        }
        let mut bin = self.registers.borrow_mut();
        if bin.len() < MAX_VECTORS && self.reserve(values.capacity() * size_of::<Value>()) {
            bin.push(FreeRegisters {
                values,
                poisoned: false,
            });
        }
    }
    pub(super) fn take_cold(&self) -> Box<ColdFrame> {
        crate::diagnostics::count!(cold_frame_pool_requests);
        let storage = self.cold.borrow_mut().pop();
        storage.map_or_else(
            || {
                crate::diagnostics::count!(cold_frame_allocations);
                Box::default()
            },
            |cold| {
                self.release(cold.retained_bytes());
                cold
            },
        )
    }
    pub(super) fn put_cold(&self, mut cold: Box<ColdFrame>) {
        cold.reset();
        let bytes = cold.retained_bytes();
        let mut bin = self.cold.borrow_mut();
        if bin.len() < MAX_COLD && self.reserve(bytes) {
            bin.push(cold);
        }
    }
    pub(super) fn drain(&self) {
        let registers = std::mem::take(&mut *self.registers.borrow_mut());
        let cold = std::mem::take(&mut *self.cold.borrow_mut());
        for entry in registers {
            self.release(entry.values.capacity() * size_of::<Value>());
        }
        for value in cold {
            self.release(value.retained_bytes());
        }
    }
    #[cfg(test)]
    pub(super) fn retained_bytes(&self) -> usize {
        self.bytes.get() + Self::DIRECTORY_BYTES
    }
}

impl FrameState<'_> {
    #[cold]
    #[inline(never)]
    fn drop_slow(&mut self) {
        if let Some(pool) = &self.pool {
            pool.put_registers(std::mem::take(&mut self.regs));
            if let Some(cold) = self.cold.take() {
                pool.put_cold(cold);
            }
        }
    }
}

impl Drop for FrameState<'_> {
    #[inline]
    fn drop(&mut self) {
        if self.pool.is_some() && (self.regs.capacity() != 0 || self.cold.is_some()) {
            self.drop_slow();
        }
    }
}

#[cfg(test)]
mod tests;
