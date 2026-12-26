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
        self.ensure_gc_registered();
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
        self.ensure_gc_registered();
        self.0.set_flag(super::flags::GLOBAL_OBJECT, true);
    }

    #[inline(always)]
    pub(crate) fn is_global_object_flagged(&self) -> bool {
        self.0.flag(super::flags::GLOBAL_OBJECT)
    }

    #[inline(always)]
    pub(crate) fn mark_lazy_builtins(&self, enabled: bool) {
        self.0.set_flag(super::flags::LAZY_BUILTINS, enabled);
    }

    #[inline(always)]
    pub(crate) fn has_lazy_builtins(&self) -> bool {
        self.0.flag(super::flags::LAZY_BUILTINS)
    }

    #[cold]
    #[inline(never)]
    fn lazy_global_realm(&self) -> Option<crate::context::Realm> {
        let group = self.domain().runtime_group().borrow().upgrade()?;
        crate::context::RuntimeGroup::from_state(group).global_realm(self)
    }

    #[cold]
    #[inline(never)]
    pub(super) fn ensure_lazy_builtin_key(&self, key: &str) -> bool {
        let Some(family) = crate::builtins::lazy::family_for_global_name(key) else {
            return false;
        };
        self.lazy_global_realm()
            .is_some_and(|realm| realm.ensure_lazy_family_if_pending(family))
    }

    #[inline(always)]
    pub(super) fn ensure_lazy_builtin_key_fast(&self, key: &str) -> bool {
        crate::builtins::lazy::may_be_lazy_global_name(key) && self.ensure_lazy_builtin_key(key)
    }

    #[inline(always)]
    pub(super) fn ensure_lazy_builtin_js_key_fast(&self, key: &crate::JsString) -> bool {
        key.as_ascii()
            .is_some_and(|ascii| self.ensure_lazy_builtin_key_fast(ascii))
    }

    #[inline(always)]
    pub(super) fn ensure_lazy_if_absent(&self, key: &str) {
        self.ensure_lazy_builtin_key_fast(key);
    }

    #[inline(always)]
    pub(super) fn ensure_lazy_if_absent_js(&self, key: &crate::JsString) {
        self.ensure_lazy_builtin_js_key_fast(key);
    }

    #[cold]
    #[inline(never)]
    pub(crate) fn ensure_all_lazy_builtins(&self) {
        if let Some(realm) = self.lazy_global_realm() {
            realm.realize_all_lazy_families();
        }
    }

    /// Realizes all pending lazy built-ins before installing an object as
    /// another object's `[[Prototype]]`, guaranteeing no `LAZY_BUILTINS`
    /// object ever sits inside a prototype chain.
    #[inline(always)]
    pub(crate) fn realize_lazy_prototype(prototype: Option<&super::Prototype>) {
        if let Some(super::Prototype::Object(proto)) = prototype
            && proto.has_lazy_builtins()
        {
            proto.ensure_all_lazy_builtins();
        }
    }

    #[cold]
    #[inline(never)]
    pub(super) fn ensure_lazy_array_for_promotion(&self) -> bool {
        self.lazy_global_realm()
            .is_some_and(|realm| realm.ensure_lazy_array_if_pending())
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
    ///
    /// `LAZY_BUILTINS` is intentionally excluded: positive own-data IC hits on
    /// `globalThis` are always already-realized properties, while non-own and
    /// negative IC entries decline `has_lazy_builtins()` on the cold side.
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
