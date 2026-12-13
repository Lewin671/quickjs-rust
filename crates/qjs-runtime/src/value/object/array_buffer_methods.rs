use std::{cell::Cell, rc::Rc};

use super::{ArrayBufferKind, ObjectRef};

/// Single-allocation backing for fixed-length non-resizable ordinary
/// `ArrayBuffer` objects: an 8-byte aligned header (`[0]` = state bitflags)
/// followed directly by the buffer's byte payload.
pub(crate) type FixedBufferBacking = Rc<[Cell<u8>]>;

/// Header size in bytes preceding payload bytes in [`FixedBufferBacking`].
/// Keeps element payloads 8-byte aligned for 64-bit TypedArray views.
pub(crate) const FIXED_BACKING_HEADER_LEN: usize = 8;
pub(crate) const FIXED_BACKING_DETACHED: u8 = 1 << 0;
pub(crate) const FIXED_BACKING_IMMUTABLE: u8 = 1 << 1;

fn new_fixed_backing(bytes: &[u8], state: u8) -> FixedBufferBacking {
    let mut storage = Vec::with_capacity(FIXED_BACKING_HEADER_LEN + bytes.len());
    storage.push(Cell::new(state));
    storage.extend(std::iter::repeat_n(0u8, FIXED_BACKING_HEADER_LEN - 1).map(Cell::new));
    storage.extend(bytes.iter().copied().map(Cell::new));
    Rc::from(storage)
}

fn snapshot_fixed_backing(backing: &[Cell<u8>]) -> Vec<u8> {
    backing
        .get(FIXED_BACKING_HEADER_LEN..)
        .unwrap_or_default()
        .iter()
        .map(Cell::get)
        .collect()
}

fn write_fixed_backing_in_place(backing: &[Cell<u8>], bytes: &[u8]) {
    if let Some(payload) = backing.get(FIXED_BACKING_HEADER_LEN..) {
        for (dst, &src) in payload.iter().zip(bytes.iter()) {
            dst.set(src);
        }
    }
}

impl ObjectRef {
    pub(crate) fn internal_bytes(&self) -> Option<Vec<u8>> {
        let cold = self.0.cold_if_present()?;
        if cold.array_buffer_detached.get() {
            return None;
        }
        if let Some(backing) = cold.fixed_backing.borrow().as_ref() {
            return Some(snapshot_fixed_backing(backing));
        }
        cold.internal_bytes.borrow().clone()
    }

    pub(crate) fn with_internal_bytes<T>(&self, f: impl FnOnce(Option<&[u8]>) -> T) -> T {
        let Some(cold) = self.0.cold_if_present() else {
            return f(None);
        };
        let fixed = cold.fixed_backing.borrow().clone();
        if let Some(backing) = fixed {
            if cold.array_buffer_detached.get()
                || backing
                    .first()
                    .is_some_and(|s| (s.get() & FIXED_BACKING_DETACHED) != 0)
            {
                return f(None);
            }
            let copy = snapshot_fixed_backing(&backing);
            return f(Some(&copy));
        }
        let bytes = cold.internal_bytes.borrow();
        f(bytes.as_deref())
    }

    pub(crate) fn set_internal_bytes(&self, bytes: Vec<u8>) {
        let cold = self.0.cold();
        if cold.array_buffer_kind.get() == ArrayBufferKind::Ordinary
            && cold.array_buffer_max_byte_length.get().is_none()
            && !cold.array_buffer_detached.get()
        {
            let mut fixed = cold.fixed_backing.borrow_mut();
            if let Some(existing) = fixed.as_ref()
                && existing.len() == FIXED_BACKING_HEADER_LEN + bytes.len()
            {
                write_fixed_backing_in_place(existing, &bytes);
                return;
            }
            let state = if cold.array_buffer_immutable.get() {
                FIXED_BACKING_IMMUTABLE
            } else {
                0
            };
            *fixed = Some(new_fixed_backing(&bytes, state));
            *cold.internal_bytes.borrow_mut() = None;
            return;
        }
        *cold.internal_bytes.borrow_mut() = Some(bytes);
    }

    pub(crate) fn clear_internal_bytes(&self) {
        if let Some(cold) = self.0.cold_if_present() {
            *cold.internal_bytes.borrow_mut() = None;
            if let Some(backing) = cold.fixed_backing.borrow_mut().take()
                && let Some(state) = backing.first()
            {
                state.set(state.get() | FIXED_BACKING_DETACHED);
            }
        }
    }

    pub(crate) fn mark_array_buffer_immutable(&self) {
        let cold = self.0.cold();
        cold.array_buffer_immutable.set(true);
        if let Some(backing) = cold.fixed_backing.borrow().as_ref()
            && let Some(state) = backing.first()
        {
            state.set(state.get() | FIXED_BACKING_IMMUTABLE);
        }
    }

    pub(crate) fn install_array_buffer_state(&self, max_byte_length: Option<usize>) {
        let cold = self.0.cold();
        cold.array_buffer_kind.set(ArrayBufferKind::Ordinary);
        cold.array_buffer_detached.set(false);
        cold.array_buffer_immutable.set(false);
        cold.array_buffer_max_byte_length.set(max_byte_length);
        *cold.fixed_backing.borrow_mut() = None;
    }

    pub(crate) fn install_shared_array_buffer_state(&self, max_byte_length: Option<usize>) {
        let cold = self.0.cold();
        cold.array_buffer_kind.set(ArrayBufferKind::Shared);
        cold.array_buffer_detached.set(false);
        cold.array_buffer_max_byte_length.set(max_byte_length);
        *cold.fixed_backing.borrow_mut() = None;
    }

    pub(crate) fn is_array_buffer_object(&self) -> bool {
        self.0
            .cold_if_present()
            .is_some_and(|cold| cold.array_buffer_kind.get() == ArrayBufferKind::Ordinary)
    }

    pub(crate) fn is_shared_array_buffer_object(&self) -> bool {
        self.0
            .cold_if_present()
            .is_some_and(|cold| cold.array_buffer_kind.get() == ArrayBufferKind::Shared)
    }

    pub(crate) fn mark_array_buffer_detached(&self) {
        if let Some(cold) = self.0.cold_if_present()
            && cold.array_buffer_kind.get() == ArrayBufferKind::Ordinary
        {
            cold.array_buffer_detached.set(true);
            if let Some(backing) = cold.fixed_backing.borrow_mut().take()
                && let Some(state) = backing.first()
            {
                state.set(state.get() | FIXED_BACKING_DETACHED);
            }
        }
    }

    pub(crate) fn is_array_buffer_detached(&self) -> bool {
        self.0.cold_if_present().is_some_and(|cold| {
            cold.array_buffer_kind.get() == ArrayBufferKind::Ordinary
                && cold.array_buffer_detached.get()
        })
    }

    pub(crate) fn array_buffer_max_byte_length(&self) -> Option<usize> {
        self.0
            .cold_if_present()
            .and_then(|cold| cold.array_buffer_max_byte_length.get())
    }

    pub(crate) fn set_array_buffer_max_byte_length(&self, max_byte_length: usize) {
        let cold = self.0.cold();
        cold.array_buffer_max_byte_length.set(Some(max_byte_length));
        if let Some(backing) = cold.fixed_backing.borrow_mut().take() {
            *cold.internal_bytes.borrow_mut() = Some(snapshot_fixed_backing(&backing));
        }
    }

    pub(crate) fn is_array_buffer_immutable(&self) -> bool {
        self.0
            .cold_if_present()
            .is_some_and(|cold| cold.array_buffer_immutable.get())
    }

    /// Returns a cloned handle to this ordinary ArrayBuffer's fixed-length
    /// backing when it is non-resizable, non-shared, and currently attached.
    pub(crate) fn fixed_ordinary_buffer_backing(&self) -> Option<FixedBufferBacking> {
        let cold = self.0.cold_if_present()?;
        if cold.array_buffer_kind.get() != ArrayBufferKind::Ordinary
            || cold.array_buffer_max_byte_length.get().is_some()
            || cold.array_buffer_detached.get()
        {
            return None;
        }
        cold.fixed_backing.borrow().clone()
    }

    /// O(1) attached byte length without copying fixed backing storage.
    #[inline]
    pub(crate) fn attached_buffer_byte_length(&self) -> Option<usize> {
        let cold = self.0.cold_if_present()?;
        match cold.array_buffer_kind.get() {
            ArrayBufferKind::Ordinary => {
                if cold.array_buffer_detached.get() {
                    return None;
                }
                if let Some(backing) = cold.fixed_backing.borrow().as_ref() {
                    return Some(backing.len().saturating_sub(FIXED_BACKING_HEADER_LEN));
                }
                Some(cold.internal_bytes.borrow().as_ref().map_or(0, Vec::len))
            }
            ArrayBufferKind::Shared => Some(self.with_shared_buffer_bytes_cold(cold, <[u8]>::len)),
            ArrayBufferKind::None => None,
        }
    }

    /// Single-lookup read access to an attached ordinary or shared ArrayBuffer's
    /// byte backing, avoiding redundant `cold_if_present()` / `is_detached()` /
    /// `is_shared()` probes on hot TypedArray element reads.
    #[inline]
    pub(crate) fn with_attached_buffer_bytes<T>(&self, f: impl FnOnce(&[u8]) -> T) -> Option<T> {
        let cold = self.0.cold_if_present()?;
        match cold.array_buffer_kind.get() {
            ArrayBufferKind::Ordinary => {
                if cold.array_buffer_detached.get() {
                    return None;
                }
                let fixed = cold.fixed_backing.borrow().clone();
                if let Some(backing) = fixed {
                    let copy = snapshot_fixed_backing(&backing);
                    return Some(f(&copy));
                }
                let bytes = cold.internal_bytes.borrow();
                Some(f(bytes.as_deref().unwrap_or_default()))
            }
            ArrayBufferKind::Shared => Some(self.with_shared_buffer_bytes_cold(cold, f)),
            ArrayBufferKind::None => None,
        }
    }

    #[cold]
    #[inline(never)]
    fn with_shared_buffer_bytes_cold<T>(
        &self,
        cold: &super::ObjectColdData,
        f: impl FnOnce(&[u8]) -> T,
    ) -> T {
        #[cfg(feature = "agents")]
        if let Some(backing) = cold.shared_backing.borrow().clone() {
            return backing.with_bytes(f);
        }
        let bytes = cold.internal_bytes.borrow();
        match bytes.as_deref() {
            Some(bytes) => f(bytes),
            None => {
                drop(bytes);
                let bytes = crate::array_buffer::shared_array_buffer_bytes(self);
                f(&bytes)
            }
        }
    }

    /// Single-lookup mutable access to an attached, mutable ordinary or shared
    /// ArrayBuffer's byte backing, combining the immutable check, detach check,
    /// and byte-buffer borrow into one `cold_if_present()` dereference.
    ///
    /// Returns `false` if the buffer is immutable (leaving `f` uncalled) and
    /// `true` otherwise (running `f` when the buffer is attached and has byte
    /// storage, or silently skipping `f` when detached).
    #[inline]
    pub(crate) fn with_attached_mutable_buffer_bytes(&self, f: impl FnOnce(&mut [u8])) -> bool {
        let Some(cold) = self.0.cold_if_present() else {
            return true;
        };
        if cold.array_buffer_immutable.get() {
            return false;
        }
        match cold.array_buffer_kind.get() {
            ArrayBufferKind::Ordinary => {
                if !cold.array_buffer_detached.get() {
                    let fixed = cold.fixed_backing.borrow().clone();
                    if let Some(backing) = fixed {
                        let mut copy = snapshot_fixed_backing(&backing);
                        f(&mut copy);
                        write_fixed_backing_in_place(&backing, &copy);
                    } else {
                        let mut bytes = cold.internal_bytes.borrow_mut();
                        if let Some(bytes) = bytes.as_deref_mut() {
                            f(bytes);
                        }
                    }
                }
            }
            ArrayBufferKind::Shared => self.with_shared_buffer_bytes_mut_cold(cold, f),
            ArrayBufferKind::None => {}
        }
        true
    }

    #[cold]
    #[inline(never)]
    fn with_shared_buffer_bytes_mut_cold(
        &self,
        cold: &super::ObjectColdData,
        f: impl FnOnce(&mut [u8]),
    ) {
        #[cfg(feature = "agents")]
        if let Some(backing) = cold.shared_backing.borrow().clone() {
            backing.with_bytes_mut(|vec| f(vec.as_mut_slice()));
            return;
        }
        let mut bytes = cold.internal_bytes.borrow_mut();
        if let Some(bytes) = bytes.as_deref_mut() {
            f(bytes);
        }
    }

    /// Tries to lease the internal byte backing without panicking when another
    /// runtime subsystem already holds a borrow. Dense TypedArray loops keep
    /// several independent ArrayBuffer backings borrowed together, so a
    /// fallible borrow is required to fail closed on re-entrant test harnesses
    /// and embedding-side borrows.
    pub(crate) fn try_borrow_internal_bytes_mut(&self) -> Option<std::cell::RefMut<'_, Vec<u8>>> {
        let cold = self.0.cold_if_present()?;
        let bytes = cold.internal_bytes.try_borrow_mut().ok()?;
        std::cell::RefMut::filter_map(bytes, Option::as_mut).ok()
    }

    /// The cross-thread `SharedArrayBuffer` backing for this object, if one was
    /// installed (agents harness only).
    #[cfg(feature = "agents")]
    pub(crate) fn shared_backing(&self) -> Option<crate::array_buffer::SharedBackingRef> {
        self.0
            .cold_if_present()
            .and_then(|cold| cold.shared_backing.borrow().clone())
    }

    /// Installs the cross-thread `SharedArrayBuffer` backing for this object.
    #[cfg(feature = "agents")]
    pub(crate) fn set_shared_backing(&self, backing: crate::array_buffer::SharedBackingRef) {
        *self.0.cold().shared_backing.borrow_mut() = Some(backing);
    }
}
