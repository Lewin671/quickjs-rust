//! 8-byte JSC-style pure-IEEE-754 NaN-boxed [`RawValue`] representation.
//!
//! # Bit Layout (64-bit, 48-bit canonical user VA, 8-byte-aligned `HeapBox`)
//! - `0x0000_0000_0000_0000`: reserved niche for `Option<Value>::None` (never
//!   a valid `RawValue`, enforced by `NonNull<HeapHeader>`).
//! - `0x0000_0000_0000_0008 ..= 0x0000_ffff_ffff_fff8`: untagged
//!   `NonNull<HeapHeader>` pointer (`(addr >> 48) == 0 && (addr & 7) == 0`),
//!   preserving full `HeapBox<T>` allocation provenance under Strict Provenance
//!   and Tree Borrows.
//! - `0x0001_0000_0000_0000`: `Boolean(false)`
//! - `0x0001_0000_0000_0001`: `Boolean(true)`
//! - `0x0001_0000_0000_0002`: `Null`
//! - `0x0001_0000_0000_0003`: `Undefined`
//! - `0x0001_0000_0000_0004`: internal debug poison sentinel (used only by
//!   `frame_bank.rs` released-slot poisoning; never exposed to JS)
//! - `>= 0x0002_0000_0000_0000`: pure IEEE-754 `f64` encoded via
//!   `canonical_bits.wrapping_add(DOUBLE_OFFSET)`, where every NaN is
//!   canonicalized to `CANON_NAN_BITS = 0x7ff8_0000_0000_0000` (encoded
//!   `0x7ffa_0000_0000_0000`). Valid encoded number ranges are strictly:
//!   `(0x0002_0000_0000_0000..=0x7ff2_0000_0000_0000) | {0x7ffa_0000_0000_0000} |
//!   (0x8002_0000_0000_0000..=0xfff2_0000_0000_0000)`.
//!
//! # Safety Invariant for Guarded View Punning
//! Borrowing `&ObjectRef` / `&JsString` / `&ArrayRef` / `&Function` / `&MapRef`
//! / `&SetRef` / `&ProxyRef` / `&BigIntRef` from `&RawValue` is performed
//! exclusively through [`RawValue::as_heap_rc`], which verifies `self.is_heap()`
//! and `header.kind == Payload::KIND` (with a `debug_assert!` inside the
//! `unsafe` block) before casting `&HeapRc<Payload>` to the `#[repr(transparent)]`
//! handle wrapper.

#![allow(unsafe_code)]

use std::ptr::{self, NonNull};

use num_bigint::BigInt;

use crate::{
    Function,
    function::FunctionData,
    proxy::{ProxyData, ProxyRef},
    value::{
        ArrayRef, BigIntRef, JsString, MapRef, ObjectRef, SetRef, ValueOwned, ValueView,
        array::ArrayData,
        heap_rc::{HeapHeader, HeapKind, HeapPayload, HeapRc, clone_header, drop_header},
        js_string::StringData,
        map::MapData,
        object::ObjectData,
        set::SetData,
    },
};

pub(crate) const DOUBLE_OFFSET: u64 = 0x0002_0000_0000_0000;
pub(crate) const CANON_NAN_BITS: u64 = 0x7ff8_0000_0000_0000;
pub(crate) const ENCODED_CANON_NAN: u64 = CANON_NAN_BITS + DOUBLE_OFFSET; // 0x7ffa_0000_0000_0000
const TAG_IMM_BASE: u64 = 0x0001_0000_0000_0000;
const RAW_FALSE: u64 = TAG_IMM_BASE;
const RAW_TRUE: u64 = TAG_IMM_BASE + 1;
const RAW_NULL: u64 = TAG_IMM_BASE + 2;
const RAW_UNDEFINED: u64 = TAG_IMM_BASE + 3;
const RAW_DEBUG_POISON: u64 = TAG_IMM_BASE + 4;

/// Tight validity predicate for canonicalized `f64` encodings:
/// - `[+0.0 ..= +Infinity]`: `0x0002_0000_0000_0000..=0x7ff2_0000_0000_0000`
/// - canonical quiet NaN: `0x7ffa_0000_0000_0000`
/// - `[-0.0 ..= -Infinity]`: `0x8002_0000_0000_0000..=0xfff2_0000_0000_0000`
///
/// Rejects every non-canonical positive NaN, every negative NaN (starting at
/// `0xfff2_0000_0000_0001`, including x86_64 `-QNaN` `0xfffa_0000_0000_0000`),
/// and all immediate/heap/niche bit patterns.
#[cfg_attr(not(debug_assertions), inline(always))]
pub(crate) const fn is_valid_encoded_number(bits: u64) -> bool {
    (bits >= DOUBLE_OFFSET && bits <= 0x7ff2_0000_0000_0000)
        || bits == ENCODED_CANON_NAN
        || (bits >= 0x8002_0000_0000_0000 && bits <= 0xfff2_0000_0000_0000)
}

/// Packed 8-byte NaN-boxed value word. Storing `NonNull<HeapHeader>` preserves
/// full `HeapBox<T>` pointer provenance for heap values while encoding
/// immediates and `f64`s as provenance-free non-null addresses (`>= TAG_IMM_BASE`).
#[repr(transparent)]
pub(crate) struct RawValue(NonNull<HeapHeader>);

const _: () = {
    assert!(std::mem::size_of::<RawValue>() == 8);
    assert!(std::mem::align_of::<RawValue>() == 8);
    assert!(std::mem::size_of::<Option<RawValue>>() == 8);
    assert!(std::mem::size_of::<JsString>() == std::mem::size_of::<NonNull<HeapHeader>>());
    assert!(std::mem::size_of::<ObjectRef>() == std::mem::size_of::<NonNull<HeapHeader>>());
    assert!(std::mem::size_of::<ArrayRef>() == std::mem::size_of::<NonNull<HeapHeader>>());
    assert!(std::mem::size_of::<Function>() == std::mem::size_of::<NonNull<HeapHeader>>());
    assert!(std::mem::size_of::<MapRef>() == std::mem::size_of::<NonNull<HeapHeader>>());
    assert!(std::mem::size_of::<SetRef>() == std::mem::size_of::<NonNull<HeapHeader>>());
    assert!(std::mem::size_of::<ProxyRef>() == std::mem::size_of::<NonNull<HeapHeader>>());
    assert!(std::mem::size_of::<BigIntRef>() == std::mem::size_of::<NonNull<HeapHeader>>());
};

#[cfg_attr(not(debug_assertions), inline(always))]
const fn non_heap_ptr(bits: u64) -> NonNull<HeapHeader> {
    debug_assert!(bits >= TAG_IMM_BASE);
    // SAFETY: `bits >= TAG_IMM_BASE > 0`, so `without_provenance_mut(bits as usize)`
    // is guaranteed non-null. Immediate and number encodings are never
    // dereferenced as pointers.
    unsafe { NonNull::new_unchecked(ptr::without_provenance_mut(bits as usize)) }
}

#[cfg_attr(not(debug_assertions), inline(always))]
const fn non_heap_from_bits(bits: u64) -> RawValue {
    RawValue(non_heap_ptr(bits))
}

#[cold]
#[inline(never)]
fn encoded_canon_nan_cold() -> u64 {
    std::hint::black_box(ENCODED_CANON_NAN)
}

/// Opaque register-pinned copy of [`DOUBLE_OFFSET`] (`0x0002_0000_0000_0000`).
///
/// The private field ensures callers can only obtain it through
/// [`DoubleOffset::pinned`], keeping the `std::hint::black_box` barrier so
/// LLVM pins `DOUBLE_OFFSET` once in a callee-saved register across hot
/// dispatch loops instead of re-materializing 10-byte `movabsq` immediates in
/// every numeric arm.
#[derive(Clone, Copy)]
pub(crate) struct DoubleOffset(u64);

impl DoubleOffset {
    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn pinned() -> Self {
        Self(std::hint::black_box(DOUBLE_OFFSET))
    }
}

#[cfg_attr(not(debug_assertions), inline(always))]
fn encode_f64_bits_pinned(value: f64, off: DoubleOffset) -> u64 {
    debug_assert_eq!(off.0, DOUBLE_OFFSET);
    let encoded = if value.is_nan() {
        encoded_canon_nan_cold()
    } else {
        value.to_bits().wrapping_add(off.0)
    };
    debug_assert!(
        is_valid_encoded_number(encoded),
        "encoded f64 {encoded:#018x} outside canonical range"
    );
    encoded
}

#[cfg_attr(not(debug_assertions), inline(always))]
fn encode_f64_bits(value: f64) -> u64 {
    let encoded = if value.is_nan() {
        encoded_canon_nan_cold()
    } else {
        value.to_bits().wrapping_add(DOUBLE_OFFSET)
    };
    debug_assert!(
        is_valid_encoded_number(encoded),
        "encoded f64 {encoded:#018x} outside canonical range"
    );
    encoded
}

/// Pre-encoded canonical NaN-boxed JS `Number` payload stored in a
/// `NonZeroU64` so `Option<EncodedNumber>` has a zero niche (`8` bytes) and
/// converts into [`RawValue`] with zero floating-point/NaN checks.
#[derive(Clone, Copy)]
pub(crate) struct EncodedNumber(std::num::NonZeroU64);

impl EncodedNumber {
    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn from_f64(value: f64) -> Self {
        let bits = encode_f64_bits(value);
        debug_assert!(is_valid_encoded_number(bits) && bits != 0);
        // SAFETY: `encode_f64_bits` produces a canonical NaN-boxed number
        // `>= DOUBLE_OFFSET > 0`, so `bits` is guaranteed non-zero.
        Self(unsafe { std::num::NonZeroU64::new_unchecked(bits) })
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn to_f64(self) -> f64 {
        debug_assert!(is_valid_encoded_number(self.0.get()));
        f64::from_bits(self.0.get().wrapping_sub(DOUBLE_OFFSET))
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn into_raw_value(self) -> RawValue {
        debug_assert!(is_valid_encoded_number(self.0.get()));
        non_heap_from_bits(self.0.get())
    }
}

impl RawValue {
    #[cfg_attr(not(debug_assertions), inline(always))]
    fn raw_bits(&self) -> u64 {
        self.0.addr().get() as u64
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn as_encoded_number(&self) -> Option<EncodedNumber> {
        let bits = self.raw_bits();
        if (bits >> 49) != 0 {
            debug_assert!(is_valid_encoded_number(bits));
            // SAFETY: `(bits >> 49) != 0` guarantees `bits >= DOUBLE_OFFSET > 0`
            // and holds a canonical NaN-boxed `Number` payload.
            Some(EncodedNumber(unsafe {
                std::num::NonZeroU64::new_unchecked(bits)
            }))
        } else {
            None
        }
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) const fn undefined() -> Self {
        non_heap_from_bits(RAW_UNDEFINED)
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) const fn null() -> Self {
        non_heap_from_bits(RAW_NULL)
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) const fn boolean(value: bool) -> Self {
        non_heap_from_bits(if value { RAW_TRUE } else { RAW_FALSE })
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) const fn debug_poison() -> Self {
        non_heap_from_bits(RAW_DEBUG_POISON)
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn number(value: f64) -> Self {
        non_heap_from_bits(encode_f64_bits(value))
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn number_pinned(value: f64, off: DoubleOffset) -> Self {
        non_heap_from_bits(encode_f64_bits_pinned(value, off))
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    fn from_heap_rc<T: HeapPayload>(rc: HeapRc<T>) -> Self {
        let ptr = HeapRc::into_raw_header(rc);
        debug_assert!((ptr.addr().get() as u64) < TAG_IMM_BASE);
        debug_assert!((ptr.addr().get() & 7) == 0);
        Self(ptr)
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn string(value: JsString) -> Self {
        Self::from_heap_rc(value.into_heap_rc())
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn object(value: ObjectRef) -> Self {
        Self::from_heap_rc(value.into_heap_rc())
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn array(value: ArrayRef) -> Self {
        Self::from_heap_rc(value.into_heap_rc())
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn function(value: Function) -> Self {
        Self::from_heap_rc(value.into_heap_rc())
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn map(value: MapRef) -> Self {
        Self::from_heap_rc(value.into_heap_rc())
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn set(value: SetRef) -> Self {
        Self::from_heap_rc(value.into_heap_rc())
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn proxy(value: ProxyRef) -> Self {
        Self::from_heap_rc(value.into_heap_rc())
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn bigint(value: BigIntRef) -> Self {
        Self::from_heap_rc(value.into_heap_rc())
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn is_heap(&self) -> bool {
        (self.raw_bits() >> 48) == 0
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn is_primitive(&self) -> bool {
        (self.raw_bits() >> 48) != 0
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn is_undefined(&self) -> bool {
        self.raw_bits() == RAW_UNDEFINED
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn is_null(&self) -> bool {
        self.raw_bits() == RAW_NULL
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn is_nullish(&self) -> bool {
        (self.raw_bits() & !1) == RAW_NULL
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn is_debug_poison(&self) -> bool {
        self.raw_bits() == RAW_DEBUG_POISON
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn is_number(&self) -> bool {
        (self.raw_bits() >> 49) != 0
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn is_boolean(&self) -> bool {
        (self.raw_bits() & !1) == RAW_FALSE
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn heap_kind(&self) -> Option<HeapKind> {
        if !self.is_heap() {
            return None;
        }
        // SAFETY: `self.is_heap()` guarantees `self.0` is an untagged live
        // `NonNull<HeapHeader>` with `strong >= 1`.
        Some(unsafe {
            debug_assert!((self.0.addr().get() & 7) == 0);
            self.0.as_ref().kind()
        })
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn as_number(&self) -> Option<f64> {
        let bits = self.raw_bits();
        let decoded = bits.checked_sub(DOUBLE_OFFSET)?;
        debug_assert!(
            is_valid_encoded_number(bits),
            "corrupted encoded number {bits:#018x}"
        );
        Some(f64::from_bits(decoded))
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn as_number_pinned(&self, off: DoubleOffset) -> Option<f64> {
        debug_assert_eq!(off.0, DOUBLE_OFFSET);
        let bits = self.raw_bits();
        let decoded = bits.checked_sub(off.0)?;
        debug_assert!(
            is_valid_encoded_number(bits),
            "corrupted encoded number {bits:#018x}"
        );
        Some(f64::from_bits(decoded))
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn as_boolean(&self) -> Option<bool> {
        let bits = self.raw_bits();
        if (bits & !1) == RAW_FALSE {
            Some((bits & 1) != 0)
        } else {
            None
        }
    }

    /// Sole guarded entry point for borrowing a typed `&HeapRc<T>` view from a
    /// `RawValue` slot: requires `self.is_heap()` and `header.kind == T::KIND`.
    #[cfg_attr(not(debug_assertions), inline(always))]
    fn as_heap_rc<T: HeapPayload>(&self) -> Option<&HeapRc<T>> {
        if !self.is_heap() {
            return None;
        }
        // SAFETY: `self.is_heap()` guarantees `self.0` is a live
        // `NonNull<HeapHeader>` with `strong >= 1` for the lifetime of `&self`,
        // and `HeapRc::borrow_from_header` verifies `header.kind == T::KIND`
        // before punning `&NonNull<HeapHeader>` to `&HeapRc<T>`.
        unsafe { HeapRc::<T>::borrow_from_header(&self.0) }
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn as_js_string(&self) -> Option<&JsString> {
        let rc = self.as_heap_rc::<StringData>()?;
        // SAFETY: `as_heap_rc::<StringData>` verified `self.is_heap()` and
        // `header.kind == HeapKind::String`, and `JsString` is
        // `#[repr(transparent)]` over `HeapRc<StringData>`.
        unsafe {
            debug_assert_eq!(self.0.as_ref().kind(), HeapKind::String);
            Some(&*ptr::from_ref(rc).cast::<JsString>())
        }
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn as_js_string_mut(&mut self) -> Option<&mut JsString> {
        if !self.is_heap() {
            return None;
        }
        // SAFETY: `self.is_heap()` guarantees `self.0` points to a live
        // `HeapHeader`. Checking `kind == HeapKind::String` proves the slot
        // owns a `HeapRc<StringData>`; `JsString` is `#[repr(transparent)]`
        // over `HeapRc<StringData>` over `NonNull<HeapHeader>`, so mutating
        // the `NonNull<HeapHeader>` word through `&mut JsString` (e.g. via COW
        // `HeapRc::make_mut`) keeps the `RawValue` valid and properly owned.
        unsafe {
            if self.0.as_ref().kind() != HeapKind::String {
                return None;
            }
            debug_assert_eq!(self.0.as_ref().kind(), HeapKind::String);
            Some(&mut *ptr::from_mut(&mut self.0).cast::<JsString>())
        }
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn as_object(&self) -> Option<&ObjectRef> {
        let rc = self.as_heap_rc::<ObjectData>()?;
        // SAFETY: `as_heap_rc::<ObjectData>` verified `self.is_heap()` and
        // `header.kind == HeapKind::Object`, and `ObjectRef` is
        // `#[repr(transparent)]` over `HeapRc<ObjectData>`.
        unsafe {
            debug_assert_eq!(self.0.as_ref().kind(), HeapKind::Object);
            Some(&*ptr::from_ref(rc).cast::<ObjectRef>())
        }
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn as_array(&self) -> Option<&ArrayRef> {
        let rc = self.as_heap_rc::<ArrayData>()?;
        // SAFETY: `as_heap_rc::<ArrayData>` verified `self.is_heap()` and
        // `header.kind == HeapKind::Array`, and `ArrayRef` is
        // `#[repr(transparent)]` over `HeapRc<ArrayData>`.
        unsafe {
            debug_assert_eq!(self.0.as_ref().kind(), HeapKind::Array);
            Some(&*ptr::from_ref(rc).cast::<ArrayRef>())
        }
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn as_function(&self) -> Option<&Function> {
        let rc = self.as_heap_rc::<FunctionData>()?;
        // SAFETY: `as_heap_rc::<FunctionData>` verified `self.is_heap()` and
        // `header.kind == HeapKind::Function`, and `Function` is
        // `#[repr(transparent)]` over `HeapRc<FunctionData>`.
        unsafe {
            debug_assert_eq!(self.0.as_ref().kind(), HeapKind::Function);
            Some(&*ptr::from_ref(rc).cast::<Function>())
        }
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn as_map(&self) -> Option<&MapRef> {
        let rc = self.as_heap_rc::<MapData>()?;
        // SAFETY: `as_heap_rc::<MapData>` verified `self.is_heap()` and
        // `header.kind == HeapKind::Map`, and `MapRef` is
        // `#[repr(transparent)]` over `HeapRc<MapData>`.
        unsafe {
            debug_assert_eq!(self.0.as_ref().kind(), HeapKind::Map);
            Some(&*ptr::from_ref(rc).cast::<MapRef>())
        }
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn as_set(&self) -> Option<&SetRef> {
        let rc = self.as_heap_rc::<SetData>()?;
        // SAFETY: `as_heap_rc::<SetData>` verified `self.is_heap()` and
        // `header.kind == HeapKind::Set`, and `SetRef` is
        // `#[repr(transparent)]` over `HeapRc<SetData>`.
        unsafe {
            debug_assert_eq!(self.0.as_ref().kind(), HeapKind::Set);
            Some(&*ptr::from_ref(rc).cast::<SetRef>())
        }
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn as_proxy(&self) -> Option<&ProxyRef> {
        let rc = self.as_heap_rc::<ProxyData>()?;
        // SAFETY: `as_heap_rc::<ProxyData>` verified `self.is_heap()` and
        // `header.kind == HeapKind::Proxy`, and `ProxyRef` is
        // `#[repr(transparent)]` over `HeapRc<ProxyData>`.
        unsafe {
            debug_assert_eq!(self.0.as_ref().kind(), HeapKind::Proxy);
            Some(&*ptr::from_ref(rc).cast::<ProxyRef>())
        }
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn as_bigint(&self) -> Option<&BigIntRef> {
        let rc = self.as_heap_rc::<BigInt>()?;
        // SAFETY: `as_heap_rc::<BigInt>` verified `self.is_heap()` and
        // `header.kind == HeapKind::BigInt`, and `BigIntRef` is
        // `#[repr(transparent)]` over `HeapRc<BigInt>`.
        unsafe {
            debug_assert_eq!(self.0.as_ref().kind(), HeapKind::BigInt);
            Some(&*ptr::from_ref(rc).cast::<BigIntRef>())
        }
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn overwrite_if_number(&mut self, value: f64) -> bool {
        if self.is_number() {
            // Current slot holds a non-owning number word, so overwriting `self.0`
            // directly leaks nothing and skips `Drop`. Assign the raw pointer
            // directly instead of constructing a temporary `RawValue` (whose
            // `Drop` LLVM could not fold across `#[inline(never)]` NaN encoding).
            self.0 = non_heap_ptr(encode_f64_bits(value));
            true
        } else {
            false
        }
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn add_if_number(&mut self, delta: f64) -> bool {
        if let Some(current) = self.as_number() {
            self.0 = non_heap_ptr(encode_f64_bits(current + delta));
            true
        } else {
            false
        }
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn overwrite_if_boolean(&mut self, value: bool) -> bool {
        if self.is_boolean() {
            self.0 = non_heap_ptr(if value { RAW_TRUE } else { RAW_FALSE });
            true
        } else {
            false
        }
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    fn into_heap_rc<T: HeapPayload>(self) -> Option<HeapRc<T>> {
        if !self.is_heap() {
            return None;
        }
        // SAFETY: `self.is_heap()` guarantees `self.0` points to a live
        // `HeapHeader` owned by `self`.
        let matches = unsafe { self.0.as_ref().kind() == T::KIND };
        if !matches {
            return None;
        }
        let ptr = self.0;
        std::mem::forget(self);
        // SAFETY: `self` owned one strong reference to `ptr`, we verified
        // `header.kind == T::KIND`, and `mem::forget(self)` transfers that
        // strong reference to `HeapRc<T>`.
        Some(unsafe { HeapRc::<T>::from_raw_header(ptr) })
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn into_string(self) -> Option<JsString> {
        self.into_heap_rc::<StringData>()
            .map(JsString::from_heap_rc)
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn into_object(self) -> Option<ObjectRef> {
        self.into_heap_rc::<ObjectData>()
            .map(ObjectRef::from_heap_rc)
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn into_array(self) -> Option<ArrayRef> {
        self.into_heap_rc::<ArrayData>().map(ArrayRef::from_heap_rc)
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn into_function(self) -> Option<Function> {
        self.into_heap_rc::<FunctionData>()
            .map(Function::from_heap_rc)
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn into_map(self) -> Option<MapRef> {
        self.into_heap_rc::<MapData>().map(MapRef::from_heap_rc)
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn into_set(self) -> Option<SetRef> {
        self.into_heap_rc::<SetData>().map(SetRef::from_heap_rc)
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn into_proxy(self) -> Option<ProxyRef> {
        self.into_heap_rc::<ProxyData>().map(ProxyRef::from_heap_rc)
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn into_bigint(self) -> Option<BigIntRef> {
        self.into_heap_rc::<BigInt>().map(BigIntRef::from_heap_rc)
    }

    /// Guarded `#[repr(transparent)]` borrow used strictly inside the
    /// exhaustive `match self.0.as_ref().kind()` arm of [`RawValue::view`].
    ///
    /// # Safety
    /// - `self.is_heap()` must be `true` (`self.0` points to a live `HeapBox<T>`
    ///   with `strong >= 1`).
    /// - Caller must have just matched `self.0.as_ref().kind() == T::KIND`.
    /// - `W` must be `#[repr(transparent)]` over `HeapRc<T>` (hence over
    ///   `NonNull<HeapHeader>`).
    #[cfg_attr(not(debug_assertions), inline(always))]
    unsafe fn borrow_matched_heap_wrapper<T: HeapPayload, W>(&self) -> &W {
        // SAFETY: Caller just verified `self.is_heap()` and matched
        // `header.kind == T::KIND`, `strong >= 1` keeps the allocation alive
        // for `&self`, and `W` is `#[repr(transparent)]` over `HeapRc<T>` over
        // `NonNull<HeapHeader>`.
        unsafe {
            debug_assert!(self.is_heap());
            debug_assert_eq!(self.0.as_ref().kind(), T::KIND);
            debug_assert_eq!(
                std::mem::size_of::<W>(),
                std::mem::size_of::<NonNull<HeapHeader>>()
            );
            &*ptr::from_ref(&self.0).cast::<W>()
        }
    }

    #[inline]
    pub(crate) fn view(&self) -> ValueView<'_> {
        let bits = self.raw_bits();
        if (bits >> 49) != 0 {
            debug_assert!(is_valid_encoded_number(bits));
            return ValueView::Number(f64::from_bits(bits.wrapping_sub(DOUBLE_OFFSET)));
        }
        if (bits >> 48) != 0 {
            return match bits {
                RAW_FALSE => ValueView::Boolean(false),
                RAW_TRUE => ValueView::Boolean(true),
                RAW_NULL => ValueView::Null,
                RAW_UNDEFINED => ValueView::Undefined,
                RAW_DEBUG_POISON => {
                    unreachable!("debug poison sentinel must never be observed as a JS value")
                }
                _ => unreachable!("invalid immediate RawValue bits: {bits:#018x}"),
            };
        }
        // SAFETY: `(bits >> 48) == 0` guarantees `self.0` points to a live
        // `HeapHeader` owned by `self`. Matching `header.kind` selects the
        // unique `#[repr(transparent)]` wrapper type `W` for `borrow_matched_heap_wrapper`.
        unsafe {
            match self.0.as_ref().kind() {
                HeapKind::String => {
                    ValueView::String(self.borrow_matched_heap_wrapper::<StringData, JsString>())
                }
                HeapKind::Object => {
                    ValueView::Object(self.borrow_matched_heap_wrapper::<ObjectData, ObjectRef>())
                }
                HeapKind::Array => {
                    ValueView::Array(self.borrow_matched_heap_wrapper::<ArrayData, ArrayRef>())
                }
                HeapKind::Function => ValueView::Function(
                    self.borrow_matched_heap_wrapper::<FunctionData, Function>(),
                ),
                HeapKind::Map => {
                    ValueView::Map(self.borrow_matched_heap_wrapper::<MapData, MapRef>())
                }
                HeapKind::Set => {
                    ValueView::Set(self.borrow_matched_heap_wrapper::<SetData, SetRef>())
                }
                HeapKind::Proxy => {
                    ValueView::Proxy(self.borrow_matched_heap_wrapper::<ProxyData, ProxyRef>())
                }
                HeapKind::BigInt => {
                    ValueView::BigInt(self.borrow_matched_heap_wrapper::<BigInt, BigIntRef>())
                }
            }
        }
    }

    #[cold]
    #[inline(never)]
    fn strict_eq_distinct_bigint_cold(&self, other: &Self) -> bool {
        // SAFETY: Caller verified both headers have `kind == HeapKind::BigInt`.
        let l: &BigIntRef = unsafe { self.borrow_matched_heap_wrapper::<BigInt, _>() };
        // SAFETY: Caller verified both headers have `kind == HeapKind::BigInt`.
        let r: &BigIntRef = unsafe { other.borrow_matched_heap_wrapper::<BigInt, _>() };
        l == r
    }

    /// Cold value-equality check for two distinct heap pointers (only
    /// `JsString` and `BigInt` can be equal across distinct allocations).
    #[cold]
    #[inline(never)]
    fn strict_eq_distinct_heap_cold(&self, other: &Self) -> bool {
        debug_assert!(self.is_heap() && other.is_heap());
        debug_assert!(self.0 != other.0);
        // SAFETY: Both `self` and `other` are live heap pointers (`is_heap()`).
        let left_kind = unsafe { self.0.as_ref().kind() };
        // SAFETY: `other.is_heap()` guarantees `other.0` points to a live header.
        let right_kind = unsafe { other.0.as_ref().kind() };
        if left_kind != right_kind {
            return false;
        }
        if left_kind == HeapKind::String {
            // SAFETY: Both headers have `kind == HeapKind::String`.
            let l: &JsString = unsafe { self.borrow_matched_heap_wrapper::<StringData, _>() };
            // SAFETY: Both headers have `kind == HeapKind::String`.
            let r: &JsString = unsafe { other.borrow_matched_heap_wrapper::<StringData, _>() };
            return l.eq_distinct(r);
        }
        if left_kind == HeapKind::BigInt {
            return self.strict_eq_distinct_bigint_cold(other);
        }
        false
    }

    /// ECMAScript `IsStrictlyEqual` (`===`) directly on the 8-byte word.
    #[inline]
    pub(crate) fn strict_eq(&self, other: &Self) -> bool {
        let lb = self.raw_bits();
        let rb = other.raw_bits();
        if (lb >> 49) != 0 && (rb >> 49) != 0 {
            return f64::from_bits(lb.wrapping_sub(DOUBLE_OFFSET))
                == f64::from_bits(rb.wrapping_sub(DOUBLE_OFFSET));
        }
        if lb == rb {
            return true;
        }
        if ((lb | rb) >> 48) == 0 {
            self.strict_eq_distinct_heap_cold(other)
        } else {
            false
        }
    }

    /// ECMAScript `SameValue` (`Object.is`) directly on the 8-byte word.
    /// Because all NaNs canonicalize to `ENCODED_CANON_NAN` and `-0.0` != `+0.0`,
    /// bit equality is exact `SameValue` for every non-String/non-BigInt value.
    #[inline]
    pub(crate) fn same_value(&self, other: &Self) -> bool {
        let lb = self.raw_bits();
        let rb = other.raw_bits();
        if lb == rb {
            return true;
        }
        if ((lb | rb) >> 48) == 0 {
            self.strict_eq_distinct_heap_cold(other)
        } else {
            false
        }
    }

    /// ECMAScript `SameValueZero` directly on the 8-byte word.
    #[inline]
    pub(crate) fn same_value_zero(&self, other: &Self) -> bool {
        let lb = self.raw_bits();
        let rb = other.raw_bits();
        if lb == rb {
            return true;
        }
        if (lb >> 49) != 0 && (rb >> 49) != 0 {
            return f64::from_bits(lb.wrapping_sub(DOUBLE_OFFSET))
                == f64::from_bits(rb.wrapping_sub(DOUBLE_OFFSET));
        }
        if ((lb | rb) >> 48) == 0 {
            self.strict_eq_distinct_heap_cold(other)
        } else {
            false
        }
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn into_owned(self) -> ValueOwned {
        let bits = self.raw_bits();
        if bits >= DOUBLE_OFFSET {
            debug_assert!(is_valid_encoded_number(bits));
            std::mem::forget(self);
            return ValueOwned::Number(f64::from_bits(bits.wrapping_sub(DOUBLE_OFFSET)));
        }
        if bits >= TAG_IMM_BASE {
            std::mem::forget(self);
            return match bits {
                RAW_FALSE => ValueOwned::Boolean(false),
                RAW_TRUE => ValueOwned::Boolean(true),
                RAW_NULL => ValueOwned::Null,
                RAW_UNDEFINED => ValueOwned::Undefined,
                RAW_DEBUG_POISON => {
                    unreachable!("debug poison sentinel must never be observed as a JS value")
                }
                _ => unreachable!("invalid immediate RawValue bits: {bits:#018x}"),
            };
        }
        let ptr = self.0;
        std::mem::forget(self);
        // SAFETY: `self` owned one strong reference to `ptr` (`bits < TAG_IMM_BASE`)
        // and `mem::forget(self)` transfers that ownership into the matching
        // `HeapRc<T>` variant below.
        unsafe {
            match ptr.as_ref().kind() {
                HeapKind::String => {
                    ValueOwned::String(JsString::from_heap_rc(HeapRc::from_raw_header(ptr)))
                }
                HeapKind::Object => {
                    ValueOwned::Object(ObjectRef::from_heap_rc(HeapRc::from_raw_header(ptr)))
                }
                HeapKind::Array => {
                    ValueOwned::Array(ArrayRef::from_heap_rc(HeapRc::from_raw_header(ptr)))
                }
                HeapKind::Function => {
                    ValueOwned::Function(Function::from_heap_rc(HeapRc::from_raw_header(ptr)))
                }
                HeapKind::Map => {
                    ValueOwned::Map(MapRef::from_heap_rc(HeapRc::from_raw_header(ptr)))
                }
                HeapKind::Set => {
                    ValueOwned::Set(SetRef::from_heap_rc(HeapRc::from_raw_header(ptr)))
                }
                HeapKind::Proxy => {
                    ValueOwned::Proxy(ProxyRef::from_heap_rc(HeapRc::from_raw_header(ptr)))
                }
                HeapKind::BigInt => {
                    ValueOwned::BigInt(BigIntRef::from_heap_rc(HeapRc::from_raw_header(ptr)))
                }
            }
        }
    }
}

impl Clone for RawValue {
    #[inline]
    fn clone(&self) -> Self {
        if self.is_heap() {
            // SAFETY: `self.is_heap()` guarantees `self.0` points to a live
            // `HeapHeader` with `strong >= 1`.
            unsafe { clone_header(self.0) };
        }
        Self(self.0)
    }
}

impl Drop for RawValue {
    #[inline]
    fn drop(&mut self) {
        if self.is_heap() {
            // SAFETY: `self.is_heap()` guarantees `self.0` points to a live
            // `HeapHeader` for which this `RawValue` owns one strong reference.
            unsafe { drop_header(self.0) };
        }
    }
}
