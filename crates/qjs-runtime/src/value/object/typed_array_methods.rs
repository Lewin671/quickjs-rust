use super::ObjectRef;

impl ObjectRef {
    fn mark_typed_array_exotic(&self) {
        self.0.set_flag(super::flags::TYPED_ARRAY, true);
        self.refresh_named_flavor();
    }

    pub(crate) fn install_typed_array_slots(&self, slots: crate::typed_array::TypedArraySlots) {
        self.mark_typed_array_exotic();
        let installed = self.0.cold().typed_array_slots.set(slots);
        debug_assert!(
            installed.is_ok(),
            "TypedArray internal slots must only be installed once"
        );
    }

    pub(crate) fn typed_array_slots(&self) -> Option<&crate::typed_array::TypedArraySlots> {
        self.0
            .cold_if_present()
            .and_then(|cold| cold.typed_array_slots.get())
    }

    #[inline(always)]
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

    /// True when inline object property ICs must decline this receiver
    /// (`TYPED_ARRAY` exotic indexing or temporarily promoted `globalThis`).
    #[inline(always)]
    pub(crate) fn blocks_inline_object_props(&self) -> bool {
        (self.0.flags.get() & (super::flags::TYPED_ARRAY | super::flags::GLOBAL_PROMOTED)) != 0
    }
}
