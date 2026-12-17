//! Array logical length and eight flags share one scalar word.
//! Low 8 flag bits leave a shift-only length read; host overflow is rejected.
use std::cell::Cell;

const SHIFT: u32 = 8;
const LENGTH: u64 = (1 << 56) - 1;
const FLAGS: u64 = 0xFF;
const WRITABLE: u64 = 1 << 0;
const EXTENSIBLE: u64 = 1 << 1;
const SEALED: u64 = 1 << 2;
const FROZEN: u64 = 1 << 3;
const ORPHAN_SWEEP: u64 = 1 << 4;
const HAS_HOLES: u64 = 1 << 5;
const HAS_INDEXED_NAMED: u64 = 1 << 6;
const NAMED_MATERIALIZED: u64 = 1 << 7;

pub(super) struct PackedState(Cell<u64>);

impl PackedState {
    pub(super) fn new(length: usize) -> Self {
        assert!(
            (length as u64) <= LENGTH,
            "array host length exceeds representation"
        );
        Self(Cell::new(
            ((length as u64) << SHIFT) | WRITABLE | EXTENSIBLE,
        ))
    }

    #[inline(always)]
    pub(super) fn length(&self) -> usize {
        (self.0.get() >> SHIFT) as usize
    }

    #[inline(always)]
    pub(super) fn set_length(&self, length: usize) {
        assert!(
            (length as u64) <= LENGTH,
            "array host length exceeds representation"
        );
        self.0
            .set((self.0.get() & FLAGS) | ((length as u64) << SHIFT));
    }

    #[inline(always)]
    fn set(&self, bit: u64, value: bool) {
        self.0.set(if value {
            self.0.get() | bit
        } else {
            self.0.get() & !bit
        });
    }

    #[inline(always)]
    pub(super) fn length_writable(&self) -> bool {
        self.0.get() & WRITABLE != 0
    }

    #[inline(always)]
    pub(super) fn extensible(&self) -> bool {
        self.0.get() & EXTENSIBLE != 0
    }

    #[inline(always)]
    pub(super) fn sealed(&self) -> bool {
        self.0.get() & SEALED != 0
    }

    #[inline(always)]
    pub(super) fn frozen(&self) -> bool {
        self.0.get() & FROZEN != 0
    }

    #[inline(always)]
    pub(super) fn orphan_sweep(&self) -> bool {
        self.0.get() & ORPHAN_SWEEP != 0
    }

    #[inline(always)]
    pub(super) fn has_holes(&self) -> bool {
        self.0.get() & HAS_HOLES != 0
    }

    #[inline(always)]
    pub(super) fn has_indexed_named(&self) -> bool {
        self.0.get() & HAS_INDEXED_NAMED != 0
    }

    #[inline(always)]
    pub(super) fn named_materialized(&self) -> bool {
        self.0.get() & NAMED_MATERIALIZED != 0
    }

    #[inline(always)]
    pub(super) fn has_holes_or_indexed_named(&self) -> bool {
        self.0.get() & (HAS_HOLES | HAS_INDEXED_NAMED) != 0
    }

    /// Single-load check for dense indexed reads: no holes, no indexed named
    /// descriptors, and `index < length`.
    #[inline(always)]
    pub(super) fn can_fast_read_dense(&self, index: usize) -> bool {
        let raw = self.0.get();
        (raw & (HAS_HOLES | HAS_INDEXED_NAMED)) == 0 && (index as u64) < (raw >> SHIFT)
    }

    /// Single-load check for dense indexed overwrites: not frozen, no holes,
    /// no indexed named descriptors, and `index < length`.
    #[inline(always)]
    pub(super) fn can_fast_overwrite_dense(&self, index: usize) -> bool {
        let raw = self.0.get();
        (raw & (FROZEN | HAS_HOLES | HAS_INDEXED_NAMED)) == 0 && (index as u64) < (raw >> SHIFT)
    }

    /// Single-load check for plain dense `CreateDataProperty` appends/fills:
    /// extensible, length writable, neither sealed nor frozen, and no holes
    /// or indexed named descriptors.
    #[inline(always)]
    pub(super) fn can_fast_define_plain_dense(&self) -> bool {
        const REQUIRED: u64 = WRITABLE | EXTENSIBLE;
        const MASK: u64 = WRITABLE | EXTENSIBLE | SEALED | FROZEN | HAS_HOLES | HAS_INDEXED_NAMED;
        (self.0.get() & MASK) == REQUIRED
    }

    pub(super) fn set_length_writable(&self, value: bool) {
        self.set(WRITABLE, value);
    }

    pub(super) fn set_extensible(&self, value: bool) {
        self.set(EXTENSIBLE, value);
    }

    pub(super) fn set_sealed(&self, value: bool) {
        self.set(SEALED, value);
    }

    pub(super) fn set_frozen(&self, value: bool) {
        self.set(FROZEN, value);
    }

    pub(super) fn set_orphan_sweep(&self, value: bool) {
        self.set(ORPHAN_SWEEP, value);
    }

    #[inline(always)]
    pub(super) fn set_has_holes(&self, value: bool) {
        self.set(HAS_HOLES, value);
    }

    #[inline(always)]
    pub(super) fn set_has_indexed_named(&self, value: bool) {
        self.set(HAS_INDEXED_NAMED, value);
    }

    #[inline(always)]
    pub(super) fn set_named_materialized(&self, value: bool) {
        self.set(NAMED_MATERIALIZED, value);
    }
}

#[cfg(all(test, target_pointer_width = "64"))]
mod tests {
    use super::*;
    #[test]
    fn host_lengths_and_integrity_flags_are_independent_at_every_boundary() {
        for length in [
            0,
            1,
            15,
            16,
            u32::MAX as usize,
            1_usize << 40,
            LENGTH as usize,
        ] {
            let state = PackedState::new(length);
            for flags in 0..128 {
                state.set_length_writable(flags & 1 != 0);
                state.set_extensible(flags & 2 != 0);
                state.set_sealed(flags & 4 != 0);
                state.set_frozen(flags & 8 != 0);
                state.set_has_holes(flags & 16 != 0);
                state.set_has_indexed_named(flags & 32 != 0);
                state.set_named_materialized(flags & 64 != 0);
                assert_eq!(state.length(), length);
                state.set_length(7);
                assert_eq!(state.length(), 7);
                assert_eq!(state.length_writable(), flags & 1 != 0);
                assert_eq!(state.extensible(), flags & 2 != 0);
                assert_eq!(state.sealed(), flags & 4 != 0);
                assert_eq!(state.frozen(), flags & 8 != 0);
                assert_eq!(state.has_holes(), flags & 16 != 0);
                assert_eq!(state.has_indexed_named(), flags & 32 != 0);
                assert_eq!(state.named_materialized(), flags & 64 != 0);
                state.set_length(length);
            }
        }
    }
    #[test]
    #[should_panic(expected = "array host length exceeds representation")]
    fn host_overflow_is_rejected_without_truncation() {
        PackedState::new(usize::MAX);
    }
}
