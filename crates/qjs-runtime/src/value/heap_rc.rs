//! Custom single-threaded intrusive reference-counted pointer (`HeapRc<T>` /
//! `HeapWeak<T>`) backed by a uniform 12-byte [`HeapHeader`] for the eight
//! JavaScript heap value payload types.
//!
//! # Invariants
//! - Every allocation is a `#[repr(C, align(8))]` [`HeapBox<T>`] whose first
//!   field at byte offset `0` is [`HeapHeader`], so its base address is always
//!   8-byte aligned (`(addr & 7) == 0`) and on supported 48-bit-VA hosts fits
//!   in the low 48 bits (`(addr >> 48) == 0`), verified once at allocation.
//! - `HeapHeader` holds `strong: Cell<u32>`, `weak: Cell<u32>`,
//!   `kind: HeapKind`, `flags: Cell<u8>`, and `_pad: u16` (`12 B` total,
//!   padded to `16 B` only when `T` requires 8-byte alignment — matching
//!   `std::rc::Rc`'s header overhead with zero per-object memory penalty).
//! - All live strong handles collectively hold one implicit weak count (`weak`
//!   starts at `1` on allocation). When `strong` drops `1 -> 0`, `T` is
//!   dropped while the implicit weak count keeps the `HeapBox<T>` allocation
//!   alive (so any `HeapWeak` touched during `T::drop` observes `strong == 0`
//!   and cannot free the box underneath `T::drop`). An unwind guard then
//!   decrements the implicit weak count and frees the `HeapBox<T>` if `weak`
//!   reaches `0`.
//! - Untyped teardown ([`drop_erased_header`]) dispatches exhaustively on
//!   `header.kind` rather than storing an 8-byte `drop_fn` pointer per object.
//! - `HeapRc<T>` and `HeapWeak<T>` are `#[repr(transparent)]` over
//!   `NonNull<HeapHeader>` (`8 B`, non-null niche, `!Send`, `!Sync`).

#![allow(unsafe_code)]

use std::{
    cell::Cell,
    cmp::Ordering,
    fmt,
    hash::{Hash, Hasher},
    marker::PhantomData,
    mem::ManuallyDrop,
    ops::Deref,
    ptr::{self, NonNull},
};

use num_bigint::BigInt;

use crate::{
    function::FunctionData,
    proxy::ProxyData,
    value::{
        array::ArrayData, js_string::StringData, map::MapData, object::ObjectData, set::SetData,
    },
};

/// Discriminant identifying the concrete payload type stored inside a
/// [`HeapBox`]. Stored directly in [`HeapHeader`] so untyped drop and
/// NaN-boxed value decoding dispatch on `kind` without an inline `drop_fn`
/// pointer.
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum HeapKind {
    String = 0,
    Object = 1,
    Array = 2,
    Function = 3,
    Map = 4,
    Set = 5,
    Proxy = 6,
    BigInt = 7,
}

/// Sentinel `HeapHeader::gc_slot` value indicating a node is not currently
/// present in an active GC snapshot.
pub(crate) const GC_SLOT_UNVISITED: u32 = u32::MAX;

/// Uniform 16-byte intrusive header placed at byte offset `0` of every
/// [`HeapBox<T>`]. Uses the 4 bytes of alignment padding before 8-byte-aligned
/// payloads to carry `gc_slot` at zero per-object size cost.
#[repr(C)]
pub(crate) struct HeapHeader {
    strong: Cell<u32>,
    weak: Cell<u32>,
    kind: HeapKind,
    flags: Cell<u8>,
    _pad: u16,
    gc_slot: Cell<u32>,
}

impl HeapHeader {
    /// Returns the concrete payload kind stored after this header.
    #[inline(always)]
    #[allow(dead_code)]
    pub(crate) fn kind(&self) -> HeapKind {
        self.kind
    }

    /// Returns the current strong reference count.
    #[inline(always)]
    #[allow(dead_code)]
    pub(crate) fn strong_count(&self) -> u32 {
        self.strong.get()
    }

    /// Returns the reserved per-object metadata flags byte.
    #[inline(always)]
    #[allow(dead_code)]
    pub(crate) fn flags(&self) -> u8 {
        self.flags.get()
    }

    /// Updates the reserved per-object metadata flags byte.
    #[inline(always)]
    #[allow(dead_code)]
    pub(crate) fn set_flags(&self, flags: u8) {
        self.flags.set(flags);
    }
}

/// Heap allocation layout pairing a [`HeapHeader`] at offset `0` with a
/// `ManuallyDrop<T>` payload. `align(8)` guarantees `(addr & 7) == 0` for
/// every allocation regardless of `align_of::<T>()`.
#[repr(C, align(8))]
struct HeapBox<T> {
    header: HeapHeader,
    payload: ManuallyDrop<T>,
}

/// Marker trait associating a concrete JS heap payload type with its unique
/// [`HeapKind`] tag.
///
/// # Safety
/// Every distinct `HeapKind` variant must correspond to exactly one concrete
/// production payload type `T` matching the exhaustive dispatch in
/// [`drop_erased_header`]. Implementing `HeapPayload` for a mismatched type
/// would cause [`drop_erased_header`] or [`HeapRc::borrow_from_header`] to
/// interpret a `HeapBox` at the wrong type.
pub(crate) unsafe trait HeapPayload: Sized {
    const KIND: HeapKind;
}

// SAFETY: Each of the eight JS value heap payload types maps 1-to-1 to its
// unique `HeapKind` variant and matches the corresponding arm in
// `drop_erased_header`.
unsafe impl HeapPayload for StringData {
    const KIND: HeapKind = HeapKind::String;
}
// SAFETY: Unique 1-to-1 mapping matching `drop_erased_header`.
unsafe impl HeapPayload for ObjectData {
    const KIND: HeapKind = HeapKind::Object;
}
// SAFETY: Unique 1-to-1 mapping matching `drop_erased_header`.
unsafe impl HeapPayload for ArrayData {
    const KIND: HeapKind = HeapKind::Array;
}
// SAFETY: Unique 1-to-1 mapping matching `drop_erased_header`.
unsafe impl HeapPayload for FunctionData {
    const KIND: HeapKind = HeapKind::Function;
}
// SAFETY: Unique 1-to-1 mapping matching `drop_erased_header`.
unsafe impl HeapPayload for MapData {
    const KIND: HeapKind = HeapKind::Map;
}
// SAFETY: Unique 1-to-1 mapping matching `drop_erased_header`.
unsafe impl HeapPayload for SetData {
    const KIND: HeapKind = HeapKind::Set;
}
// SAFETY: Unique 1-to-1 mapping matching `drop_erased_header`.
unsafe impl HeapPayload for ProxyData {
    const KIND: HeapKind = HeapKind::Proxy;
}
// SAFETY: Unique 1-to-1 mapping matching `drop_erased_header`.
unsafe impl HeapPayload for BigInt {
    const KIND: HeapKind = HeapKind::BigInt;
}

const _: () = {
    assert!(std::mem::size_of::<HeapHeader>() == 16);
    assert!(std::mem::align_of::<HeapHeader>() == 4);
    assert!(std::mem::align_of::<HeapBox<u8>>() == 8);
    assert!(std::mem::size_of::<HeapBox<ObjectData>>() == 16 + std::mem::size_of::<ObjectData>());
    assert!(std::mem::size_of::<HeapRc<BigInt>>() == 8);
    assert!(std::mem::size_of::<Option<HeapRc<BigInt>>>() == 8);
    assert!(std::mem::size_of::<HeapWeak<BigInt>>() == 8);
    assert!(std::mem::size_of::<Option<HeapWeak<BigInt>>>() == 8);
};

/// Single-threaded intrusive reference-counted pointer to a `HeapBox<T>`.
#[repr(transparent)]
pub(crate) struct HeapRc<T: HeapPayload> {
    ptr: NonNull<HeapHeader>,
    _marker: PhantomData<T>,
}

/// Non-owning weak pointer to a `HeapBox<T>` allocation.
#[repr(transparent)]
pub(crate) struct HeapWeak<T: HeapPayload> {
    ptr: NonNull<HeapHeader>,
    _marker: PhantomData<T>,
}

#[inline]
fn check_heap_address(addr: usize) -> Result<(), usize> {
    if (addr >> 48) == 0 && (addr & 7) == 0 {
        Ok(())
    } else {
        Err(addr)
    }
}

#[cold]
#[inline(never)]
fn abort_refcount_overflow() -> ! {
    std::process::abort()
}

#[cold]
#[inline(never)]
fn abort_invalid_heap_address(_addr: usize) -> ! {
    std::process::abort()
}

/// Releases the implicit weak count held by live strong references and frees
/// the [`HeapBox<T>`] if `weak` reaches `0`. Used as an unwind guard around
/// `ManuallyDrop::drop` so a panicking `T::drop` never leaks the box.
struct ImplicitWeakGuard<T> {
    ptr: NonNull<HeapHeader>,
    _marker: PhantomData<T>,
}

impl<T> Drop for ImplicitWeakGuard<T> {
    #[inline]
    fn drop(&mut self) {
        // SAFETY: `self.ptr` points to a live `HeapBox<T>` whose implicit weak
        // count (`>= 1`) is exclusively owned by this guard. Decrementing it
        // touches only `header.weak`; if the count reaches `0`, no `HeapRc` or
        // `HeapWeak` remains anywhere, so freeing the `HeapBox<T>` is sound.
        unsafe {
            let header = self.ptr.as_ref();
            let weak = header.weak.get();
            debug_assert!(weak >= 1, "HeapHeader implicit weak ref underflow");
            let next = weak - 1;
            header.weak.set(next);
            if next == 0 {
                dealloc_box_after_weak_zero::<T>(self.ptr);
            }
        }
    }
}

/// Deallocates a tombstoned [`HeapBox<T>`] whose payload has already been
/// dropped or moved out and whose weak count just reached `0`.
///
/// # Safety
/// - `ptr` must have been produced by `Box::into_raw(Box::new(HeapBox<T>))`
///   cast to `NonNull<HeapHeader>`.
/// - Both `strong` and `weak` must be `0`, and `payload` must already have
///   been dropped or moved out.
/// - No references or pointers to the allocation may be used after this call.
#[cold]
#[inline(never)]
unsafe fn dealloc_box_after_weak_zero<T>(ptr: NonNull<HeapHeader>) {
    // SAFETY: Caller guarantees `ptr` came from `Box::into_raw` of a
    // `HeapBox<T>`, `strong == 0`, `weak == 0`, and no aliases remain.
    // `ManuallyDrop<T>` has a no-op `Drop`, so `Box::from_raw` frees the
    // memory with the exact matching layout without double-dropping `T`.
    unsafe {
        debug_assert_eq!(ptr.as_ref().strong.get(), 0);
        debug_assert_eq!(ptr.as_ref().weak.get(), 0);
        let box_ptr = ptr.as_ptr().cast::<HeapBox<T>>();
        drop(Box::from_raw(box_ptr));
    }
}

/// Drops the payload of a [`HeapBox<T>`] whose strong count just transitioned
/// `1 -> 0`, then releases the implicit weak count (freeing the allocation if
/// no external [`HeapWeak`] remains).
///
/// # Safety
/// - `ptr` must point to a live `HeapBox<T>` whose `header.kind == T::KIND`.
/// - `header.strong` must have just been decremented to `0` by the caller, and
///   the implicit weak count (`header.weak >= 1`) must still be held.
#[cold]
#[inline(never)]
unsafe fn drop_box_after_strong_zero<T: HeapPayload>(ptr: NonNull<HeapHeader>) {
    // SAFETY: Caller guarantees `strong == 0` with the implicit weak ref still
    // held (`weak >= 1`) and `header.kind == T::KIND`. Taking `addr_of_mut!`
    // to `payload` borrows only the payload bytes, keeping `header` disjoint
    // so any `HeapWeak` inspected or dropped inside `T::drop` stays sound
    // under Tree Borrows. `_guard` guarantees the implicit weak ref is
    // released even if `T::drop` unwinds.
    unsafe {
        debug_assert_eq!(ptr.as_ref().strong.get(), 0);
        debug_assert!(ptr.as_ref().weak.get() >= 1);
        debug_assert_eq!(ptr.as_ref().kind, T::KIND);
        let _guard = ImplicitWeakGuard::<T> {
            ptr,
            _marker: PhantomData,
        };
        let box_ptr = ptr.as_ptr().cast::<HeapBox<T>>();
        let payload_ptr = ptr::addr_of_mut!((*box_ptr).payload);
        ManuallyDrop::drop(&mut *payload_ptr);
    }
}

/// Untyped cold drop entry point for an erased `NonNull<HeapHeader>` whose
/// strong count just reached `0`. Dispatches exhaustively on `header.kind` so
/// [`HeapHeader`] carries no per-object `drop_fn` pointer.
///
/// # Safety
/// - `ptr` must point to a live `HeapBox<T>` for the unique production payload
///   type `T` corresponding to `ptr.as_ref().kind`.
/// - `header.strong` must have just transitioned `1 -> 0`, with the implicit
///   weak ref (`header.weak >= 1`) still held.
#[cold]
#[inline(never)]
#[allow(dead_code)]
pub(crate) unsafe fn drop_erased_header(ptr: NonNull<HeapHeader>) {
    // SAFETY: `ptr` points to a live `HeapHeader` (implicit weak ref held).
    let kind = unsafe { ptr.as_ref().kind };
    // SAFETY: Each `HeapKind` maps 1-to-1 to its unique `HeapPayload` type.
    unsafe {
        match kind {
            HeapKind::String => drop_box_after_strong_zero::<StringData>(ptr),
            HeapKind::Object => drop_box_after_strong_zero::<ObjectData>(ptr),
            HeapKind::Array => drop_box_after_strong_zero::<ArrayData>(ptr),
            HeapKind::Function => drop_box_after_strong_zero::<FunctionData>(ptr),
            HeapKind::Map => drop_box_after_strong_zero::<MapData>(ptr),
            HeapKind::Set => drop_box_after_strong_zero::<SetData>(ptr),
            HeapKind::Proxy => drop_box_after_strong_zero::<ProxyData>(ptr),
            HeapKind::BigInt => drop_box_after_strong_zero::<BigInt>(ptr),
        }
    }
}

/// Increments the strong reference count on an erased live `HeapHeader`.
///
/// # Safety
/// `ptr` must point to a live `HeapBox` with `strong >= 1`.
#[inline(always)]
#[allow(dead_code)]
pub(crate) unsafe fn clone_header(ptr: NonNull<HeapHeader>) {
    // SAFETY: Caller guarantees `ptr` points to a live `HeapHeader` with
    // `strong >= 1`.
    let header = unsafe { ptr.as_ref() };
    let strong = header.strong.get();
    debug_assert!(strong >= 1, "clone_header called on dead HeapHeader");
    let Some(next) = strong.checked_add(1) else {
        abort_refcount_overflow();
    };
    header.strong.set(next);
}

/// Decrements the strong reference count on an erased live `HeapHeader`,
/// calling [`drop_erased_header`] if it reaches `0`.
///
/// # Safety
/// - `ptr` must point to a live `HeapBox` owned by one strong reference
///   (`strong >= 1`) whose concrete payload matches `header.kind`.
/// - The caller relinquishes ownership of one strong reference.
#[inline(always)]
#[allow(dead_code)]
pub(crate) unsafe fn drop_header(ptr: NonNull<HeapHeader>) {
    // SAFETY: Caller guarantees `ptr` points to a live `HeapHeader` with
    // `strong >= 1` and transfers one strong reference to this call.
    let header = unsafe { ptr.as_ref() };
    let strong = header.strong.get();
    debug_assert!(strong >= 1, "drop_header called on dead HeapHeader");
    let next = strong - 1;
    header.strong.set(next);
    if next == 0 {
        // SAFETY: `strong` just transitioned `1 -> 0` and the implicit weak
        // count is still held.
        unsafe { drop_erased_header(ptr) };
    }
}

impl<T: HeapPayload> HeapRc<T> {
    /// Allocates a new `HeapBox<T>` initialized with `strong = 1`, `weak = 1`,
    /// and `kind = T::KIND`, verifying 48-bit address fit and 8-byte alignment.
    #[inline]
    pub(crate) fn new(value: T) -> Self {
        let raw = Box::into_raw(Box::new(HeapBox {
            header: HeapHeader {
                strong: Cell::new(1),
                weak: Cell::new(1),
                kind: T::KIND,
                flags: Cell::new(0),
                _pad: 0,
                gc_slot: Cell::new(GC_SLOT_UNVISITED),
            },
            payload: ManuallyDrop::new(value),
        }));
        // SAFETY: `Box::into_raw` returns a non-null, 8-byte-aligned pointer
        // to the freshly allocated `HeapBox<T>`, whose first `#[repr(C)]`
        // field is `HeapHeader` at offset `0`.
        let ptr = unsafe { NonNull::new_unchecked(raw.cast::<HeapHeader>()) };
        let addr = ptr.addr().get();
        if let Err(bad) = check_heap_address(addr) {
            // SAFETY: Allocation is uniquely owned here; drop payload and free
            // before aborting.
            unsafe {
                let mut boxed = Box::from_raw(raw);
                ManuallyDrop::drop(&mut boxed.payload);
            }
            abort_invalid_heap_address(bad);
        }
        Self {
            ptr,
            _marker: PhantomData,
        }
    }

    #[inline(always)]
    fn header(&self) -> &HeapHeader {
        // SAFETY: Every live `HeapRc<T>` holds `strong >= 1`, keeping the
        // `HeapBox<T>` and its `HeapHeader` at offset `0` alive.
        unsafe { self.ptr.as_ref() }
    }

    /// Returns the raw pointer to the payload `T` (matching `HeapWeak::as_ptr`
    /// for handle identity comparisons).
    #[inline(always)]
    pub(crate) fn as_ptr(this: &Self) -> *const T {
        let box_ptr = this.ptr.as_ptr().cast::<HeapBox<T>>();
        // SAFETY: `this.ptr` points to a live `HeapBox<T>`; `addr_of!`
        // computes the in-bounds payload address without creating a reference.
        unsafe { ptr::addr_of!((*box_ptr).payload).cast::<T>() }
    }

    /// Returns the non-null `HeapHeader` pointer for this allocation.
    #[inline(always)]
    #[allow(dead_code)]
    pub(crate) fn as_header_ptr(this: &Self) -> NonNull<HeapHeader> {
        this.ptr
    }

    /// Consumes this `HeapRc<T>` without decrementing its strong count,
    /// returning the raw `NonNull<HeapHeader>`.
    #[inline(always)]
    #[allow(dead_code)]
    pub(crate) fn into_raw_header(this: Self) -> NonNull<HeapHeader> {
        let ptr = this.ptr;
        std::mem::forget(this);
        ptr
    }

    /// Reconstructs a `HeapRc<T>` from a raw `NonNull<HeapHeader>` previously
    /// obtained from [`HeapRc::into_raw_header`].
    ///
    /// # Safety
    /// - `ptr` must point to a live `HeapBox<T>` with `header.kind == T::KIND`
    ///   and `strong >= 1`.
    /// - Ownership of one strong reference transfers to the returned `HeapRc`.
    #[inline(always)]
    #[allow(dead_code)]
    pub(crate) unsafe fn from_raw_header(ptr: NonNull<HeapHeader>) -> Self {
        // SAFETY: Caller guarantees `ptr` is live and has `kind == T::KIND`
        // with `strong >= 1`.
        unsafe {
            debug_assert_eq!(ptr.as_ref().kind, T::KIND);
            debug_assert!(ptr.as_ref().strong.get() >= 1);
        }
        Self {
            ptr,
            _marker: PhantomData,
        }
    }

    /// Borrows a `&HeapRc<T>` view directly from a stored `&NonNull<HeapHeader>`
    /// slot after verifying `header.kind == T::KIND`.
    ///
    /// # Safety
    /// - `*slot` must point to a live `HeapBox` with `strong >= 1` whose
    ///   allocation outlives `'a`.
    /// - The caller must only invoke this when the slot holds a valid live
    ///   header pointer; this function itself verifies `header.kind == T::KIND`
    ///   before punning the `#[repr(transparent)]` slot to `&HeapRc<T>`.
    #[inline(always)]
    #[allow(dead_code)]
    pub(crate) unsafe fn borrow_from_header(slot: &NonNull<HeapHeader>) -> Option<&Self> {
        // SAFETY: Caller guarantees `*slot` points to a live `HeapHeader` for
        // `'a`.
        let header = unsafe { slot.as_ref() };
        if header.kind != T::KIND {
            return None;
        }
        // SAFETY: We just checked `header.kind == T::KIND` (which uniquely
        // determines payload type `T` by `HeapPayload`'s safety contract),
        // `strong >= 1` keeps the payload alive for `'a`, and `HeapRc<T>` is
        // `#[repr(transparent)]` over `NonNull<HeapHeader>`.
        unsafe {
            debug_assert_eq!(slot.as_ref().kind, T::KIND);
            debug_assert!(slot.as_ref().strong.get() >= 1);
            Some(&*ptr::from_ref(slot).cast::<Self>())
        }
    }

    /// Returns the number of strong references to this allocation.
    #[inline(always)]
    pub(crate) fn strong_count(this: &Self) -> usize {
        this.header().strong.get() as usize
    }

    /// Returns this allocation's transient GC snapshot index (`GC_SLOT_UNVISITED`
    /// when outside an active GC pass).
    #[inline(always)]
    pub(crate) fn gc_slot(this: &Self) -> u32 {
        this.header().gc_slot.get()
    }

    /// Updates this allocation's transient GC snapshot index.
    #[inline(always)]
    pub(crate) fn set_gc_slot(this: &Self, slot: u32) {
        this.header().gc_slot.set(slot);
    }

    /// Returns the number of external weak references (excluding the implicit
    /// weak reference held collectively by live strong references).
    #[inline(always)]
    pub(crate) fn weak_count(this: &Self) -> usize {
        let weak = this.header().weak.get();
        debug_assert!(weak >= 1, "live HeapRc must hold implicit weak ref");
        (weak - 1) as usize
    }

    /// Returns `true` if both `HeapRc` handles point to the same allocation.
    #[inline(always)]
    pub(crate) fn ptr_eq(this: &Self, other: &Self) -> bool {
        this.ptr == other.ptr
    }

    /// Creates a new [`HeapWeak<T>`] referencing the same allocation.
    #[inline]
    pub(crate) fn downgrade(this: &Self) -> HeapWeak<T> {
        let header = this.header();
        let weak = header.weak.get();
        let Some(next) = weak.checked_add(1) else {
            abort_refcount_overflow();
        };
        header.weak.set(next);
        HeapWeak {
            ptr: this.ptr,
            _marker: PhantomData,
        }
    }

    /// Returns a mutable reference to the inner `T` iff there are no other
    /// strong references AND no external weak references (`strong == 1 && weak == 1`).
    #[inline]
    pub(crate) fn get_mut(this: &mut Self) -> Option<&mut T> {
        let header = this.header();
        if header.strong.get() != 1 || header.weak.get() != 1 {
            return None;
        }
        let box_ptr = this.ptr.as_ptr().cast::<HeapBox<T>>();
        // SAFETY: `strong == 1` and `weak == 1` (zero external weak refs) and
        // we hold `&mut Self`, so this handle has exclusive access to `payload`
        // for the lifetime of `this`. Using `addr_of_mut!` borrows only the
        // payload field.
        unsafe {
            debug_assert_eq!(this.ptr.as_ref().strong.get(), 1);
            debug_assert_eq!(this.ptr.as_ref().weak.get(), 1);
            Some(&mut *ptr::addr_of_mut!((*box_ptr).payload).cast::<T>())
        }
    }

    /// Makes a mutable reference into the given `HeapRc<T>`, cloning the
    /// payload into a fresh allocation if shared by other strong or weak refs.
    #[inline]
    pub(crate) fn make_mut(this: &mut Self) -> &mut T
    where
        T: Clone,
    {
        if Self::strong_count(this) != 1 || Self::weak_count(this) != 0 {
            let cloned = (**this).clone();
            *this = Self::new(cloned);
        }
        Self::get_mut(this).expect("fresh or unique HeapRc must allow mutable access")
    }

    /// Returns the inner value if this `HeapRc<T>` is the sole strong owner;
    /// otherwise decrements the strong count and returns `None`.
    #[inline]
    pub(crate) fn into_inner(this: Self) -> Option<T> {
        if this.header().strong.get() != 1 {
            drop(this);
            return None;
        }
        let ptr = this.ptr;
        std::mem::forget(this);
        // SAFETY: `strong` was `1` and we consumed the sole `HeapRc<T>`, so no
        // other strong handles exist and setting `strong = 0` prevents any
        // `HeapWeak::upgrade` from succeeding. Moving `T` out via `ptr::read`
        // leaves `ManuallyDrop<T>` in place (no double drop), and `_guard`
        // releases the implicit weak count (freeing the box if no external
        // weak refs exist).
        unsafe {
            ptr.as_ref().strong.set(0);
            let _guard = ImplicitWeakGuard::<T> {
                ptr,
                _marker: PhantomData,
            };
            let box_ptr = ptr.as_ptr().cast::<HeapBox<T>>();
            let payload_ptr = ptr::addr_of!((*box_ptr).payload).cast::<T>();
            Some(ptr::read(payload_ptr))
        }
    }

    /// Returns the inner value by move if uniquely owned, or clones it
    /// otherwise.
    #[inline]
    pub(crate) fn unwrap_or_clone(this: Self) -> T
    where
        T: Clone,
    {
        if Self::strong_count(&this) == 1 {
            Self::into_inner(this).expect("sole HeapRc owner must unwrap")
        } else {
            (*this).clone()
        }
    }
}

impl<T: HeapPayload> Deref for HeapRc<T> {
    type Target = T;

    #[inline(always)]
    fn deref(&self) -> &T {
        let box_ptr = self.ptr.as_ptr().cast::<HeapBox<T>>();
        // SAFETY: Every live `HeapRc<T>` guarantees `strong >= 1` and
        // `header.kind == T::KIND`, so `payload` is initialized and immutable
        // (except via interior mutability inside `T`) for the duration of
        // `&self`. Using `addr_of!` accesses only the payload bytes.
        unsafe {
            debug_assert!(self.ptr.as_ref().strong.get() >= 1);
            debug_assert_eq!(self.ptr.as_ref().kind, T::KIND);
            &*ptr::addr_of!((*box_ptr).payload).cast::<T>()
        }
    }
}

impl<T: HeapPayload> AsRef<T> for HeapRc<T> {
    #[inline(always)]
    fn as_ref(&self) -> &T {
        self
    }
}

impl<T: HeapPayload> Clone for HeapRc<T> {
    #[inline]
    fn clone(&self) -> Self {
        let header = self.header();
        let strong = header.strong.get();
        debug_assert!(strong >= 1, "HeapRc::clone on dead header");
        let Some(next) = strong.checked_add(1) else {
            abort_refcount_overflow();
        };
        header.strong.set(next);
        Self {
            ptr: self.ptr,
            _marker: PhantomData,
        }
    }
}

impl<T: HeapPayload> Drop for HeapRc<T> {
    #[inline]
    fn drop(&mut self) {
        let header = self.header();
        let strong = header.strong.get();
        debug_assert!(strong >= 1, "HeapRc::drop strong count underflow");
        let next = strong - 1;
        header.strong.set(next);
        if next == 0 {
            // SAFETY: `strong` just transitioned `1 -> 0` and the implicit
            // weak ref is still held (`weak >= 1`).
            unsafe { drop_box_after_strong_zero::<T>(self.ptr) };
        }
    }
}

impl<T: HeapPayload + fmt::Debug> fmt::Debug for HeapRc<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(&**self, f)
    }
}

impl<T: HeapPayload + fmt::Display> fmt::Display for HeapRc<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(&**self, f)
    }
}

impl<T: HeapPayload + PartialEq> PartialEq for HeapRc<T> {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        Self::ptr_eq(self, other) || **self == **other
    }
}

impl<T: HeapPayload + Eq> Eq for HeapRc<T> {}

impl<T: HeapPayload + PartialOrd> PartialOrd for HeapRc<T> {
    #[inline]
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        (**self).partial_cmp(&**other)
    }
}

impl<T: HeapPayload + Ord> Ord for HeapRc<T> {
    #[inline]
    fn cmp(&self, other: &Self) -> Ordering {
        (**self).cmp(&**other)
    }
}

impl<T: HeapPayload + Hash> Hash for HeapRc<T> {
    #[inline]
    fn hash<H: Hasher>(&self, state: &mut H) {
        (**self).hash(state);
    }
}

impl<T: HeapPayload> HeapWeak<T> {
    #[inline(always)]
    fn header(&self) -> &HeapHeader {
        // SAFETY: Every live `HeapWeak<T>` holds `weak >= 1`, keeping the
        // `HeapBox<T>` allocation and its `HeapHeader` at offset `0` alive
        // even after `payload` has been dropped (`strong == 0`).
        unsafe { self.ptr.as_ref() }
    }

    /// Returns this allocation's transient GC snapshot index when still alive
    /// (`strong > 0`), or [`GC_SLOT_UNVISITED`] otherwise.
    #[inline(always)]
    pub(crate) fn gc_slot(&self) -> u32 {
        let header = self.header();
        if header.strong.get() == 0 {
            GC_SLOT_UNVISITED
        } else {
            header.gc_slot.get()
        }
    }

    /// Attempts to upgrade this weak handle to a strong [`HeapRc<T>`].
    /// Returns `None` if all strong references have already been dropped.
    #[inline]
    pub(crate) fn upgrade(&self) -> Option<HeapRc<T>> {
        let header = self.header();
        let strong = header.strong.get();
        if strong == 0 {
            return None;
        }
        let Some(next) = strong.checked_add(1) else {
            abort_refcount_overflow();
        };
        header.strong.set(next);
        Some(HeapRc {
            ptr: self.ptr,
            _marker: PhantomData,
        })
    }

    /// Returns the raw payload pointer address (identical to [`HeapRc::as_ptr`]
    /// even when tombstoned, so weak-table identity keys remain stable).
    #[inline(always)]
    pub(crate) fn as_ptr(&self) -> *const T {
        let box_ptr = self.ptr.as_ptr().cast::<HeapBox<T>>();
        // SAFETY: `self.ptr` points to a live (possibly tombstoned) `HeapBox<T>`.
        // `addr_of!` only computes the in-bounds field address without
        // dereferencing the potentially-dropped payload.
        unsafe { ptr::addr_of!((*box_ptr).payload).cast::<T>() }
    }

    /// Returns the current strong reference count (`0` if tombstoned).
    #[inline(always)]
    pub(crate) fn strong_count(&self) -> usize {
        self.header().strong.get() as usize
    }

    /// Returns `true` if both weak handles point to the same allocation.
    #[inline(always)]
    pub(crate) fn ptr_eq(this: &Self, other: &Self) -> bool {
        this.ptr == other.ptr
    }
}

impl<T: HeapPayload> Clone for HeapWeak<T> {
    #[inline]
    fn clone(&self) -> Self {
        let header = self.header();
        let weak = header.weak.get();
        debug_assert!(weak >= 1, "HeapWeak::clone on dead header");
        let Some(next) = weak.checked_add(1) else {
            abort_refcount_overflow();
        };
        header.weak.set(next);
        Self {
            ptr: self.ptr,
            _marker: PhantomData,
        }
    }
}

impl<T: HeapPayload> Drop for HeapWeak<T> {
    #[inline]
    fn drop(&mut self) {
        let header = self.header();
        let weak = header.weak.get();
        debug_assert!(weak >= 1, "HeapWeak::drop weak count underflow");
        let next = weak - 1;
        header.weak.set(next);
        if next == 0 {
            // SAFETY: `weak` just hit `0`, which can only happen after
            // `strong == 0` already dropped `payload` and released the
            // implicit weak reference.
            unsafe { dealloc_box_after_weak_zero::<T>(self.ptr) };
        }
    }
}

impl<T: HeapPayload> fmt::Debug for HeapWeak<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("(HeapWeak)")
    }
}

#[cfg(test)]
mod tests {
    use std::{
        cell::{Cell, RefCell},
        panic::{AssertUnwindSafe, catch_unwind},
        rc::Rc,
    };

    use num_bigint::BigInt;

    use super::{
        HeapBox, HeapHeader, HeapKind, HeapPayload, HeapRc, HeapWeak, check_heap_address,
        clone_header, drop_header,
    };

    #[derive(Clone, Debug, PartialEq, Eq)]
    struct Tracked {
        id: u32,
        drops: Rc<Cell<usize>>,
    }

    impl Drop for Tracked {
        fn drop(&mut self) {
            self.drops.set(self.drops.get() + 1);
        }
    }

    // SAFETY: Test-only payload used exclusively with typed `HeapRc<Tracked>`
    // / `HeapWeak<Tracked>` (never routed through `drop_erased_header`).
    unsafe impl HeapPayload for Tracked {
        const KIND: HeapKind = HeapKind::Object;
    }

    struct SelfWeakDropper {
        weak: RefCell<Option<HeapWeak<SelfWeakDropper>>>,
        observed_upgrade_was_none: Rc<Cell<bool>>,
        drops: Rc<Cell<usize>>,
    }

    impl Drop for SelfWeakDropper {
        fn drop(&mut self) {
            self.drops.set(self.drops.get() + 1);
            if let Some(weak) = self.weak.borrow_mut().take() {
                // Exercises Tree Borrows disjointness: `header.strong` and
                // `header.weak` are accessed while `&mut SelfWeakDropper` is
                // active in `Drop::drop`.
                let cloned = weak.clone();
                self.observed_upgrade_was_none
                    .set(cloned.upgrade().is_none() && cloned.strong_count() == 0);
                drop(cloned);
                drop(weak);
            }
        }
    }

    // SAFETY: Test-only payload used exclusively with typed `HeapRc`/`HeapWeak`.
    unsafe impl HeapPayload for SelfWeakDropper {
        const KIND: HeapKind = HeapKind::Object;
    }

    struct PanicOnDrop {
        drops: Rc<Cell<usize>>,
    }

    impl Drop for PanicOnDrop {
        fn drop(&mut self) {
            self.drops.set(self.drops.get() + 1);
            panic!("intentional drop panic");
        }
    }

    // SAFETY: Test-only payload used exclusively with typed `HeapRc`/`HeapWeak`.
    unsafe impl HeapPayload for PanicOnDrop {
        const KIND: HeapKind = HeapKind::Object;
    }

    struct ChainNode {
        next: RefCell<Option<HeapRc<ChainNode>>>,
    }

    // SAFETY: Test-only payload used exclusively with typed `HeapRc`/`HeapWeak`.
    unsafe impl HeapPayload for ChainNode {
        const KIND: HeapKind = HeapKind::Object;
    }

    #[test]
    fn layout_sizes_and_alignment() {
        assert_eq!(std::mem::size_of::<HeapHeader>(), 16);
        assert_eq!(std::mem::align_of::<HeapHeader>(), 4);
        assert_eq!(std::mem::align_of::<HeapBox<u8>>(), 8);
        assert_eq!(std::mem::size_of::<HeapBox<u64>>(), 24);
        assert_eq!(std::mem::size_of::<HeapRc<BigInt>>(), 8);
        assert_eq!(std::mem::size_of::<Option<HeapRc<BigInt>>>(), 8);
        assert_eq!(std::mem::size_of::<HeapWeak<BigInt>>(), 8);
        assert_eq!(std::mem::size_of::<Option<HeapWeak<BigInt>>>(), 8);
    }

    #[test]
    fn clone_drop_and_weak_tombstone_lifecycle() {
        let drops = Rc::new(Cell::new(0));
        let rc1 = HeapRc::new(Tracked {
            id: 42,
            drops: Rc::clone(&drops),
        });
        assert_eq!(HeapRc::strong_count(&rc1), 1);
        assert_eq!(HeapRc::weak_count(&rc1), 0);
        assert_eq!(rc1.id, 42);

        let rc2 = HeapRc::clone(&rc1);
        assert!(HeapRc::ptr_eq(&rc1, &rc2));
        assert_eq!(HeapRc::strong_count(&rc1), 2);

        let w1 = HeapRc::downgrade(&rc1);
        let w2 = w1.clone();
        assert_eq!(HeapRc::weak_count(&rc1), 2);
        assert!(HeapWeak::ptr_eq(&w1, &w2));
        assert_eq!(HeapRc::as_ptr(&rc1), w1.as_ptr());
        assert_eq!(w1.strong_count(), 2);

        let upgraded = w1.upgrade().expect("live upgrade");
        assert!(HeapRc::ptr_eq(&rc1, &upgraded));
        assert_eq!(HeapRc::strong_count(&rc1), 3);

        drop(upgraded);
        drop(rc2);
        assert_eq!(drops.get(), 0);
        drop(rc1);
        // Payload dropped while tombstone header survives for `w1` and `w2`.
        assert_eq!(drops.get(), 1);
        assert_eq!(w1.strong_count(), 0);
        assert!(w1.upgrade().is_none());
        assert!(w2.upgrade().is_none());

        drop(w1);
        assert!(w2.upgrade().is_none());
        drop(w2);
        assert_eq!(drops.get(), 1);
    }

    #[test]
    fn weak_accessed_during_payload_drop_is_sound() {
        let drops = Rc::new(Cell::new(0));
        let observed = Rc::new(Cell::new(false));
        let rc = HeapRc::new(SelfWeakDropper {
            weak: RefCell::new(None),
            observed_upgrade_was_none: Rc::clone(&observed),
            drops: Rc::clone(&drops),
        });
        let external_weak = HeapRc::downgrade(&rc);
        *rc.weak.borrow_mut() = Some(HeapRc::downgrade(&rc));

        drop(rc);
        assert_eq!(drops.get(), 1);
        assert!(observed.get());
        assert_eq!(external_weak.strong_count(), 0);
        assert!(external_weak.upgrade().is_none());
        drop(external_weak);
    }

    #[test]
    fn unwind_panic_during_drop_frees_without_leak() {
        let drops = Rc::new(Cell::new(0));
        let rc = HeapRc::new(PanicOnDrop {
            drops: Rc::clone(&drops),
        });
        let res = catch_unwind(AssertUnwindSafe(move || {
            drop(rc);
        }));
        assert!(res.is_err());
        assert_eq!(drops.get(), 1);

        // Also with an external weak surviving the panicking drop.
        let drops2 = Rc::new(Cell::new(0));
        let rc2 = HeapRc::new(PanicOnDrop {
            drops: Rc::clone(&drops2),
        });
        let weak2 = HeapRc::downgrade(&rc2);
        let res2 = catch_unwind(AssertUnwindSafe(move || {
            drop(rc2);
        }));
        assert!(res2.is_err());
        assert_eq!(drops2.get(), 1);
        assert_eq!(weak2.strong_count(), 0);
        assert!(weak2.upgrade().is_none());
        drop(weak2);
    }

    #[test]
    fn into_inner_with_and_without_weak_refs() {
        let drops = Rc::new(Cell::new(0));
        let rc1 = HeapRc::new(Tracked {
            id: 7,
            drops: Rc::clone(&drops),
        });
        let rc2 = HeapRc::clone(&rc1);
        assert!(HeapRc::into_inner(rc1).is_none());
        assert_eq!(drops.get(), 0);
        assert_eq!(HeapRc::strong_count(&rc2), 1);

        let weak = HeapRc::downgrade(&rc2);
        let inner = HeapRc::into_inner(rc2).expect("sole owner unwraps");
        assert_eq!(inner.id, 7);
        assert_eq!(drops.get(), 0);
        assert_eq!(weak.strong_count(), 0);
        assert!(weak.upgrade().is_none());
        drop(weak);
        drop(inner);
        assert_eq!(drops.get(), 1);
    }

    #[test]
    fn get_mut_make_mut_and_unwrap_or_clone() {
        let drops = Rc::new(Cell::new(0));
        let mut rc = HeapRc::new(Tracked {
            id: 1,
            drops: Rc::clone(&drops),
        });
        HeapRc::get_mut(&mut rc).expect("unique").id = 2;
        assert_eq!(rc.id, 2);

        // External weak blocks `get_mut` and forces `make_mut` to detach.
        let weak = HeapRc::downgrade(&rc);
        assert!(HeapRc::get_mut(&mut rc).is_none());
        HeapRc::make_mut(&mut rc).id = 3;
        assert_eq!(rc.id, 3);
        assert!(weak.upgrade().is_none());
        drop(weak);

        // Shared strong clone blocks `get_mut` and forces `make_mut` to clone.
        let rc_shared = HeapRc::clone(&rc);
        assert!(HeapRc::get_mut(&mut rc).is_none());
        HeapRc::make_mut(&mut rc).id = 4;
        assert_eq!(rc.id, 4);
        assert_eq!(rc_shared.id, 3);

        // `unwrap_or_clone`: shared clones, unique moves.
        let rc_shared2 = HeapRc::clone(&rc_shared);
        let cloned = HeapRc::unwrap_or_clone(rc_shared);
        assert_eq!(cloned.id, 3);
        let moved = HeapRc::unwrap_or_clone(rc_shared2);
        assert_eq!(moved.id, 3);
    }

    #[test]
    fn erased_header_clone_drop_and_guarded_borrow() {
        let rc = HeapRc::new(BigInt::from(123_456_789_i64));
        let raw = HeapRc::into_raw_header(rc);

        // SAFETY: `raw` points to a live `HeapBox<BigInt>` with `strong == 1`.
        unsafe {
            assert_eq!(raw.as_ref().kind(), HeapKind::BigInt);
            assert_eq!(raw.as_ref().strong_count(), 1);
            clone_header(raw);
            assert_eq!(raw.as_ref().strong_count(), 2);

            // Guarded borrow succeeds for `BigInt` and rejects mismatched kind.
            let borrowed = HeapRc::<BigInt>::borrow_from_header(&raw).expect("BigInt kind matches");
            assert_eq!(**borrowed, BigInt::from(123_456_789_i64));
            assert!(HeapRc::<super::StringData>::borrow_from_header(&raw).is_none());

            drop_header(raw);
            assert_eq!(raw.as_ref().strong_count(), 1);
            drop_header(raw);
        }
    }

    #[test]
    fn live_weak_cycle_severing_and_deep_iterative_drop() {
        // Build a 256-node chain, break links iteratively (mimicking
        // `teardown.rs`), and verify zero leaks under Miri.
        let mut head = HeapRc::new(ChainNode {
            next: RefCell::new(None),
        });
        let mut weaks = vec![HeapRc::downgrade(&head)];
        for _ in 0..256 {
            let next = HeapRc::new(ChainNode {
                next: RefCell::new(Some(head)),
            });
            weaks.push(HeapRc::downgrade(&next));
            head = next;
        }
        // Sever iteratively to avoid deep recursion.
        let mut cursor = Some(head);
        while let Some(node) = cursor {
            cursor = node.next.borrow_mut().take();
            drop(node);
        }
        for w in &weaks {
            assert!(w.upgrade().is_none());
        }
        drop(weaks);
    }

    #[test]
    fn check_heap_address_enforces_48bit_and_8byte_alignment() {
        assert!(check_heap_address(0x0000_0000_0000_0008).is_ok());
        assert!(check_heap_address(0x0000_7fff_ffff_fff8).is_ok());
        assert!(check_heap_address(0x0000_ffff_ffff_fff8).is_ok());
        // High-bit violations.
        assert!(check_heap_address(1usize << 48).is_err());
        assert!(check_heap_address(usize::MAX & !7).is_err());
        // Alignment violations.
        assert!(check_heap_address(0x1001).is_err());
        assert!(check_heap_address(0x1004).is_err());
    }
}
