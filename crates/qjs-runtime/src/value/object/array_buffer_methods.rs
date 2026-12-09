use super::{ArrayBufferKind, ObjectRef};

impl ObjectRef {
    pub(crate) fn internal_bytes(&self) -> Option<Vec<u8>> {
        self.0
            .cold_if_present()
            .and_then(|cold| cold.internal_bytes.borrow().clone())
    }

    pub(crate) fn with_internal_bytes<T>(&self, f: impl FnOnce(Option<&[u8]>) -> T) -> T {
        let Some(cold) = self.0.cold_if_present() else {
            return f(None);
        };
        let bytes = cold.internal_bytes.borrow();
        f(bytes.as_deref())
    }

    pub(crate) fn set_internal_bytes(&self, bytes: Vec<u8>) {
        *self.0.cold().internal_bytes.borrow_mut() = Some(bytes);
    }

    pub(crate) fn clear_internal_bytes(&self) {
        if let Some(cold) = self.0.cold_if_present() {
            *cold.internal_bytes.borrow_mut() = None;
        }
    }

    pub(crate) fn mark_array_buffer_immutable(&self) {
        self.0.cold().array_buffer_immutable.set(true);
    }

    pub(crate) fn install_array_buffer_state(&self, max_byte_length: Option<usize>) {
        let cold = self.0.cold();
        cold.array_buffer_kind.set(ArrayBufferKind::Ordinary);
        cold.array_buffer_detached.set(false);
        cold.array_buffer_max_byte_length.set(max_byte_length);
    }

    pub(crate) fn install_shared_array_buffer_state(&self, max_byte_length: Option<usize>) {
        let cold = self.0.cold();
        cold.array_buffer_kind.set(ArrayBufferKind::Shared);
        cold.array_buffer_detached.set(false);
        cold.array_buffer_max_byte_length.set(max_byte_length);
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
        self.0
            .cold()
            .array_buffer_max_byte_length
            .set(Some(max_byte_length));
    }

    pub(crate) fn is_array_buffer_immutable(&self) -> bool {
        self.0
            .cold_if_present()
            .is_some_and(|cold| cold.array_buffer_immutable.get())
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
                    let mut bytes = cold.internal_bytes.borrow_mut();
                    if let Some(bytes) = bytes.as_deref_mut() {
                        f(bytes);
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
