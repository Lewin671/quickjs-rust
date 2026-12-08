//! Typed private payloads keep spec-internal scalars out of named properties.
//! OnceCell payload kind never changes; optional general extensions stay stable.
use super::internal_slots::BuiltinSlot;
use super::*;
pub(super) enum ColdPayload {
    General(Box<ObjectColdData>),
    Date(Box<DateData>),
    String(Box<StringData>),
    Slot(Box<SlotData>),
}
pub(super) struct DateData {
    value: Cell<f64>,
    extra: OnceCell<Box<ObjectColdData>>,
}
pub(super) struct StringData {
    value: RefCell<crate::JsString>,
    extra: OnceCell<Box<ObjectColdData>>,
}
pub(super) struct SlotData {
    pub(super) slot: RefCell<BuiltinSlot>,
    extra: OnceCell<Box<ObjectColdData>>,
}
impl ColdPayload {
    pub(super) fn new_slot(slot: BuiltinSlot) -> Self {
        Self::Slot(Box::new(SlotData {
            slot: RefCell::new(slot),
            extra: OnceCell::new(),
        }))
    }
    pub(super) fn defer_children(&mut self, pending: &mut Vec<Value>) {
        match self {
            Self::General(cold) => {
                if let Some(slot) = cold.builtin_slot.get_mut() {
                    slot.defer_children(pending);
                }
            }
            Self::Date(data) => {
                if let Some(cold) = data.extra.get_mut()
                    && let Some(slot) = cold.builtin_slot.get_mut()
                {
                    slot.defer_children(pending);
                }
            }
            Self::String(data) => {
                if let Some(cold) = data.extra.get_mut()
                    && let Some(slot) = cold.builtin_slot.get_mut()
                {
                    slot.defer_children(pending);
                }
            }
            Self::Slot(data) => {
                data.slot.get_mut().defer_children(pending);
                if let Some(cold) = data.extra.get_mut()
                    && let Some(slot) = cold.builtin_slot.get_mut()
                {
                    slot.defer_children(pending);
                }
            }
        }
    }
    #[cfg(debug_assertions)]
    pub(super) fn may_hold_gc_edges(&self) -> bool {
        let cold_has_edges = |cold: &ObjectColdData| {
            cold.module_namespace_bindings
                .try_borrow()
                .is_ok_and(|v| v.is_some())
                || cold.generator_state.try_borrow().is_ok_and(|v| v.is_some())
                || cold
                    .async_generator_state
                    .try_borrow()
                    .is_ok_and(|v| v.is_some())
                || cold
                    .private_state
                    .try_borrow()
                    .is_ok_and(|p| p.storage.is_some() || p.environment.is_some())
                || cold.typed_array_slots.get().is_some()
                || cold.builtin_slot.try_borrow().is_ok_and(|v| v.is_some())
        };
        match self {
            Self::General(cold) => cold_has_edges(cold),
            Self::Date(data) => data.extra().is_some_and(cold_has_edges),
            Self::String(data) => data.extra().is_some_and(cold_has_edges),
            Self::Slot(_) => true,
        }
    }

    pub(super) fn visit_gc_edges(&self, visitor: &mut crate::gc::GcVisitor<'_>) {
        match self {
            Self::General(cold) => cold.visit_gc_edges(visitor),
            Self::Date(data) => {
                if let Some(cold) = data.extra() {
                    cold.visit_gc_edges(visitor);
                }
            }
            Self::String(data) => {
                if let Some(cold) = data.extra() {
                    cold.visit_gc_edges(visitor);
                }
            }
            Self::Slot(data) => {
                if let Ok(slot) = data.slot.try_borrow() {
                    slot.visit_gc_edges(visitor);
                }
                if let Some(cold) = data.extra.get() {
                    cold.visit_gc_edges(visitor);
                }
            }
        }
    }
    pub(super) fn clear_cycle_edges(&self, pending: &mut Vec<Value>) {
        match self {
            Self::General(cold) => cold.clear_cycle_edges(pending),
            Self::Date(data) => {
                if let Some(cold) = data.extra() {
                    cold.clear_cycle_edges(pending);
                }
            }
            Self::String(data) => {
                if let Some(cold) = data.extra() {
                    cold.clear_cycle_edges(pending);
                }
            }
            Self::Slot(data) => {
                if let Ok(mut slot) = data.slot.try_borrow_mut() {
                    slot.clear_cycle_edges(pending);
                }
                if let Some(cold) = data.extra.get() {
                    cold.clear_cycle_edges(pending);
                }
            }
        }
    }
}
impl DateData {
    pub(super) fn extra(&self) -> Option<&ObjectColdData> {
        self.extra.get().map(Box::as_ref)
    }
}
impl StringData {
    pub(super) fn extra(&self) -> Option<&ObjectColdData> {
        self.extra.get().map(Box::as_ref)
    }
}
impl ObjectData {
    pub(super) fn cold(&self) -> &ObjectColdData {
        match self
            .cold
            .get_or_init(|| ColdPayload::General(Box::default()))
        {
            ColdPayload::General(data) => data,
            ColdPayload::Date(data) => data.extra.get_or_init(Box::default),
            ColdPayload::String(data) => data.extra.get_or_init(Box::default),
            ColdPayload::Slot(data) => data.extra.get_or_init(Box::default),
        }
    }
    pub(super) fn cold_if_present(&self) -> Option<&ObjectColdData> {
        match self.cold.get()? {
            ColdPayload::General(data) => Some(data),
            ColdPayload::Date(data) => data.extra.get().map(Box::as_ref),
            ColdPayload::String(data) => data.extra.get().map(Box::as_ref),
            ColdPayload::Slot(data) => data.extra.get().map(Box::as_ref),
        }
    }
}
impl ObjectRef {
    pub(crate) fn set_date_value(&self, value: f64) {
        match self.0.cold.get_or_init(|| {
            ColdPayload::Date(Box::new(DateData {
                value: Cell::new(value),
                extra: OnceCell::new(),
            }))
        }) {
            ColdPayload::Date(data) => data.value.set(value),
            ColdPayload::General(_) | ColdPayload::String(_) | ColdPayload::Slot(_) => {
                panic!("Date branding requires a fresh receiver")
            }
        }
    }
    #[inline(always)]
    pub(crate) fn date_value(&self) -> Option<f64> {
        match self.0.cold.get()? {
            ColdPayload::Date(data) => Some(data.value.get()),
            ColdPayload::General(_) | ColdPayload::String(_) | ColdPayload::Slot(_) => None,
        }
    }
}

impl ObjectRef {
    /// Own private StringData never materializes indexed or general metadata.
    pub(crate) fn string_data(&self) -> Option<crate::JsString> {
        match self.0.cold.get()? {
            ColdPayload::String(data) => Some(data.value.borrow().clone()),
            _ => None,
        }
    }
    pub(crate) fn set_string_data(&self, text: crate::JsString) {
        match self.0.cold.get() {
            Some(ColdPayload::String(data)) => *data.value.borrow_mut() = text,
            Some(_) => panic!("String branding requires a fresh receiver"),
            None => assert!(
                self.0
                    .cold
                    .set(ColdPayload::String(Box::new(StringData {
                        value: RefCell::new(text),
                        extra: OnceCell::new(),
                    })))
                    .is_ok()
            ),
        }
    }
    /// The caller prepared the final String flavor and own length descriptor.
    pub(crate) fn from_string_named(properties: NamedStore, text: crate::JsString) -> Self {
        let object = Self::from_ready_named(properties, 0);
        object.set_string_data(text);
        object.0.set_flag(flags::STRING_INDICES, true);
        object
    }
}
