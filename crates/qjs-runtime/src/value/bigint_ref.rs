//! Reference-counted handle wrapper for JavaScript `BigInt` values backed by
//! [`HeapRc<BigInt>`].
//!
//! `BigIntRef` is `#[repr(transparent)]` over `HeapRc<BigInt>` (which is
//! `#[repr(transparent)]` over `NonNull<HeapHeader>`), matching the uniform
//! 8-byte layout of the other seven JS heap value handles.

use std::{
    cmp::Ordering,
    fmt,
    hash::{Hash, Hasher},
    ops::Deref,
};

use num_bigint::BigInt;

use crate::value::heap_rc::{HeapRc, HeapWeak};

/// Owned handle to a heap-allocated JavaScript `BigInt` value.
#[repr(transparent)]
#[derive(Clone)]
pub struct BigIntRef(HeapRc<BigInt>);

/// Non-owning weak handle to a heap-allocated JavaScript `BigInt` value (used
/// by IC constant caches).
#[derive(Clone, Debug)]
pub(crate) struct BigIntWeakRef(HeapWeak<BigInt>);

impl BigIntRef {
    #[inline]
    pub(crate) fn new(value: BigInt) -> Self {
        Self(HeapRc::new(value))
    }

    #[inline]
    pub(crate) fn downgrade(&self) -> BigIntWeakRef {
        BigIntWeakRef(HeapRc::downgrade(&self.0))
    }

    #[inline]
    pub(crate) fn unwrap_or_clone(self) -> BigInt {
        HeapRc::unwrap_or_clone(self.0)
    }

    #[inline(always)]
    #[allow(dead_code)]
    pub(crate) fn into_heap_rc(self) -> HeapRc<BigInt> {
        self.0
    }

    #[inline(always)]
    #[allow(dead_code)]
    pub(crate) fn from_heap_rc(inner: HeapRc<BigInt>) -> Self {
        Self(inner)
    }
}

impl BigIntWeakRef {
    #[inline]
    pub(crate) fn upgrade(&self) -> Option<BigIntRef> {
        self.0.upgrade().map(BigIntRef)
    }

    #[cfg(test)]
    #[inline]
    pub(crate) fn strong_count(&self) -> usize {
        self.0.strong_count()
    }
}

impl Deref for BigIntRef {
    type Target = BigInt;

    #[inline(always)]
    fn deref(&self) -> &BigInt {
        &self.0
    }
}

impl AsRef<BigInt> for BigIntRef {
    #[inline(always)]
    fn as_ref(&self) -> &BigInt {
        &self.0
    }
}

impl fmt::Debug for BigIntRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&*self.0, f)
    }
}

impl fmt::Display for BigIntRef {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&*self.0, f)
    }
}

impl PartialEq for BigIntRef {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}

impl Eq for BigIntRef {}

impl PartialOrd for BigIntRef {
    #[inline]
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for BigIntRef {
    #[inline]
    fn cmp(&self, other: &Self) -> Ordering {
        self.0.cmp(&other.0)
    }
}

impl Hash for BigIntRef {
    #[inline]
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.0.hash(state);
    }
}
