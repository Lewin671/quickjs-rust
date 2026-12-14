//! Representation seam for [`crate::Value`].
//!
//! On 64-bit targets without `--features portable-value`, [`RawValue`] is an
//! 8-byte JSC-style NaN-boxed word ([`packed`]) with `size_of::<RawValue>() == 8`
//! and `size_of::<Option<RawValue>>() == 8` (zero niche). On non-64-bit targets
//! or when `--features portable-value` is enabled, [`RawValue`] falls back to a
//! safe 16-byte enum ([`portable`]) with identical JS semantics (including NaN
//! canonicalization).

#[cfg(all(target_pointer_width = "64", not(feature = "portable-value")))]
mod packed;
#[cfg(all(target_pointer_width = "64", not(feature = "portable-value")))]
pub(crate) use packed::{DoubleOffset, EncodedNumber, RawValue};

#[cfg(any(not(target_pointer_width = "64"), feature = "portable-value"))]
mod portable;
#[cfg(any(not(target_pointer_width = "64"), feature = "portable-value"))]
pub(crate) use portable::{DoubleOffset, EncodedNumber, RawValue};

#[cfg(test)]
mod number_matrix_tests;
