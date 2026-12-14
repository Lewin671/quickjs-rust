use std::cell::OnceCell;

use super::{ColdPayload, ObjectRef, TypedArrayColdData};

impl ObjectRef {
    fn mark_typed_array_exotic(&self) {
        self.0.set_flag(super::flags::TYPED_ARRAY, true);
        self.refresh_named_flavor();
    }

    /// Installs TypedArray internal slots directly into `ColdPayload::TypedArray`
    /// when the receiver has no prior cold payload, returning `true` on that
    /// dedicated path (so `to_string_tag` is served without allocating
    /// `ObjectColdData`). Falls back to `ObjectColdData::typed_array_slots` if
    /// cold metadata was already initialized.
    pub(crate) fn install_typed_array_slots(
        &self,
        slots: crate::typed_array::TypedArraySlots,
    ) -> bool {
        self.mark_typed_array_exotic();
        if self.0.cold.get().is_none() {
            let set = self
                .0
                .cold
                .set(ColdPayload::TypedArray(Box::new(TypedArrayColdData {
                    slots,
                    extra: OnceCell::new(),
                })));
            debug_assert!(set.is_ok(), "fresh cold payload must accept TypedArray");
            return true;
        }
        let installed = self.0.cold().typed_array_slots.set(slots);
        debug_assert!(
            installed.is_ok(),
            "TypedArray internal slots must only be installed once"
        );
        false
    }

    #[inline(always)]
    pub(crate) fn typed_array_slots(&self) -> Option<&crate::typed_array::TypedArraySlots> {
        match self.0.cold.get()? {
            ColdPayload::TypedArray(data) => Some(&data.slots),
            _ => self.typed_array_slots_cold(),
        }
    }

    #[cold]
    #[inline(never)]
    fn typed_array_slots_cold(&self) -> Option<&crate::typed_array::TypedArraySlots> {
        if !self.is_typed_array_exotic() {
            return None;
        }
        self.0
            .cold_if_present()
            .and_then(|cold| cold.typed_array_slots.get())
    }

    #[inline]
    pub(crate) fn is_typed_array_exotic(&self) -> bool {
        self.0.flag(super::flags::TYPED_ARRAY)
    }

    #[inline(always)]
    pub(crate) fn is_global_promoted(&self) -> bool {
        self.0.flag(super::flags::GLOBAL_PROMOTED)
    }

    #[inline(always)]
    pub(crate) fn set_global_promoted(&self, value: bool) {
        self.0.set_flag(super::flags::GLOBAL_PROMOTED, value);
    }

    /// Marks this object as a realm's global object. Never cleared; inline
    /// property write caches use this 1-bit flag to decline caching writes to
    /// any realm's global object without chasing `Realm`.
    #[inline(always)]
    pub(crate) fn mark_global_object(&self) {
        self.0.set_flag(super::flags::GLOBAL_OBJECT, true);
    }

    #[inline(always)]
    pub(crate) fn is_global_object_flagged(&self) -> bool {
        self.0.flag(super::flags::GLOBAL_OBJECT)
    }

    /// True when inline object property ICs must decline this receiver
    /// (`TYPED_ARRAY` exotic indexing or temporarily promoted `globalThis`).
    #[inline(always)]
    pub(crate) fn blocks_inline_object_props(&self) -> bool {
        (self.0.flags.get() & (super::flags::TYPED_ARRAY | super::flags::GLOBAL_PROMOTED)) != 0
    }

    /// True when inline object property read ICs must decline this receiver
    /// (`TYPED_ARRAY`, temporarily promoted `globalThis`, or primitive Symbol)
    /// in a single 16-bit flag load and bitmask test.
    #[inline(always)]
    pub(crate) fn blocks_inline_object_read(&self) -> bool {
        const SYMBOL_PRIMITIVE_BIT: u16 = 1 << 7;
        debug_assert_eq!(
            self.is_symbol_primitive(),
            (self.0.flags.get() & SYMBOL_PRIMITIVE_BIT) != 0
        );
        (self.0.flags.get()
            & (super::flags::TYPED_ARRAY | super::flags::GLOBAL_PROMOTED | SYMBOL_PRIMITIVE_BIT))
            != 0
    }

    /// True when inline object property write ICs must decline this receiver
    /// (`GLOBAL_OBJECT`, temporarily promoted `globalThis`, or primitive Symbol)
    /// in a single 16-bit flag load and bitmask test.
    #[inline(always)]
    pub(crate) fn blocks_inline_object_write(&self) -> bool {
        const SYMBOL_PRIMITIVE_BIT: u16 = 1 << 7;
        debug_assert_eq!(
            self.is_symbol_primitive(),
            (self.0.flags.get() & SYMBOL_PRIMITIVE_BIT) != 0
        );
        (self.0.flags.get()
            & (super::flags::GLOBAL_OBJECT | super::flags::GLOBAL_PROMOTED | SYMBOL_PRIMITIVE_BIT))
            != 0
    }
}
