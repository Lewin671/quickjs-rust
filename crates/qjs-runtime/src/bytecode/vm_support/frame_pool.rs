//! Cleared cold-frame storage and the common free-capacity budget shared with
//! [`StackPool`](crate::bytecode::frame_bank::StackPool).
//! Resource teardown precedes bin borrows; pooled capacities contain no cells,
//! Context, code, handlers or pending completion identities.
use std::cell::{Cell, RefCell};

use crate::bytecode::{frame_bank::FrameStorage, vm::ColdFrame};

pub(in crate::bytecode) const MAX_RECORDS: usize = 64;
pub(in crate::bytecode) const MAX_BYTES: usize = 256 * 1024;
pub(in crate::bytecode) const MAX_RECORD_BYTES: usize = 16 * 1024;
const MAX_COLD: usize = 32;

pub(in crate::bytecode) struct GeneralPool {
    bytes: Cell<usize>,
    count: Cell<usize>,
    /// Keep `Box<ColdFrame>` intact across pool check-in/out so recycling moves
    /// an 8-byte pointer without reallocating the `Box` or copying `ColdFrame`.
    #[allow(clippy::vec_box)]
    cold: RefCell<Vec<Box<ColdFrame>>>,
}

impl GeneralPool {
    // Conservatively charge every directory's maximum allocation, including
    // headers and the Rc allocation. Vec capacities cannot exceed these caps.
    const DIRECTORY_BYTES: usize = MAX_RECORDS * size_of::<FrameStorage>()
        + MAX_COLD * size_of::<Box<ColdFrame>>()
        + size_of::<Self>()
        + 2 * size_of::<usize>()
        + size_of::<crate::bytecode::frame_bank::StackPool>();

    pub(in crate::bytecode) fn new() -> Self {
        Self {
            bytes: Cell::new(0),
            count: Cell::new(0),
            cold: RefCell::default(),
        }
    }

    pub(in crate::bytecode) fn reserve(&self, bytes: usize) -> bool {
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

    pub(in crate::bytecode) fn release(&self, bytes: usize) {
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

    pub(in crate::bytecode) fn take_cold(&self) -> Box<ColdFrame> {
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

    pub(in crate::bytecode) fn put_cold(&self, mut cold: Box<ColdFrame>) {
        // Release all owned values before borrowing any free-bin directory so
        // nested teardowns (e.g. an abandoned generator) cannot re-borrow.
        cold.reset();
        let bytes = cold.retained_bytes();
        let mut bin = self.cold.borrow_mut();
        if bin.len() < MAX_COLD && self.reserve(bytes) {
            bin.push(cold);
        }
    }

    pub(in crate::bytecode) fn drain(&self) {
        let cold = std::mem::take(&mut *self.cold.borrow_mut());
        for value in cold {
            self.release(value.retained_bytes());
        }
    }

    #[cfg(test)]
    pub(in crate::bytecode) fn retained_bytes(&self) -> usize {
        self.bytes.get() + Self::DIRECTORY_BYTES
    }
}

#[cfg(test)]
mod tests;
