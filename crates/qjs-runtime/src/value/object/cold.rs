//! Typed private payloads keep spec-internal scalars out of named properties.
//! OnceCell payload kind never changes; optional general extensions stay stable.
use super::internal_slots::BuiltinSlot;
use super::*;
pub(super) enum ColdPayload {
    General(Box<ObjectColdData>),
    Date(Box<DateData>),
    String(Box<StringData>),
    Slot(Box<SlotData>),
    TypedArray(Box<TypedArrayColdData>),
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
pub(super) struct TypedArrayColdData {
    pub(super) slots: crate::typed_array::TypedArraySlots,
    pub(super) extra: OnceCell<Box<ObjectColdData>>,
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
            Self::TypedArray(data) => {
                if let Some(cold) = data.extra.get_mut()
                    && let Some(slot) = cold.builtin_slot.get_mut()
                {
                    slot.defer_children(pending);
                }
            }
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
            Self::TypedArray(data) => {
                visitor.visit_object(data.slots.buffer_ref());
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
            Self::TypedArray(data) => {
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
impl TypedArrayColdData {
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
            ColdPayload::TypedArray(data) => data.extra.get_or_init(Box::default),
        }
    }
    pub(super) fn cold_if_present(&self) -> Option<&ObjectColdData> {
        match self.cold.get()? {
            ColdPayload::General(data) => Some(data),
            ColdPayload::Date(data) => data.extra.get().map(Box::as_ref),
            ColdPayload::String(data) => data.extra.get().map(Box::as_ref),
            ColdPayload::Slot(data) => data.extra.get().map(Box::as_ref),
            ColdPayload::TypedArray(data) => data.extra.get().map(Box::as_ref),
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
            ColdPayload::General(_)
            | ColdPayload::String(_)
            | ColdPayload::Slot(_)
            | ColdPayload::TypedArray(_) => {
                panic!("Date branding requires a fresh receiver")
            }
        }
    }
    #[inline(always)]
    pub(crate) fn date_value(&self) -> Option<f64> {
        match self.0.cold.get()? {
            ColdPayload::Date(data) => Some(data.value.get()),
            ColdPayload::General(_)
            | ColdPayload::String(_)
            | ColdPayload::Slot(_)
            | ColdPayload::TypedArray(_) => None,
        }
    }

    /// Classifies an ordinary/built-in object's own `Object.prototype.toString`
    /// default tag in one `cold.get()` check.
    ///
    /// Returns `(default_tag, check_proto_arguments)`: when
    /// `check_proto_arguments` is `true`, no own brand or own `to_string_tag`
    /// settled the tag, so a caller walking the prototype chain must upgrade
    /// `default_tag` to `"[object Arguments]"` if the first prototype with a
    /// `to_string_tag` carries `"Arguments"`.
    pub(crate) fn fast_builtin_to_string_tag(&self) -> (&'static str, bool) {
        let cold_tag_from_extra = |extra: Option<&ObjectColdData>| -> (&'static str, bool) {
            if let Some(cold) = extra {
                if let Some(slot) = cold.builtin_slot.borrow().as_ref() {
                    match slot {
                        BuiltinSlot::Boolean(_) => return ("[object Boolean]", false),
                        BuiltinSlot::BigInt(_) => return ("[object Object]", false),
                        BuiltinSlot::Number(_) => return ("[object Number]", false),
                        BuiltinSlot::RegExp(_) => return ("[object RegExp]", false),
                        _ => {}
                    }
                }
                if self.is_error_object() {
                    return ("[object Error]", false);
                }
                if let Some(tag) = cold.to_string_tag.borrow().as_deref() {
                    return (
                        if tag == "Arguments" {
                            "[object Arguments]"
                        } else if self.is_array_prototype_exotic() {
                            "[object Array]"
                        } else {
                            "[object Object]"
                        },
                        false,
                    );
                }
            }
            if self.is_error_object() {
                ("[object Error]", false)
            } else if self.is_array_prototype_exotic() {
                ("[object Array]", false)
            } else {
                ("[object Object]", true)
            }
        };
        match self.0.cold.get() {
            None => {
                if self.is_error_object() {
                    ("[object Error]", false)
                } else if self.is_array_prototype_exotic() {
                    ("[object Array]", false)
                } else {
                    ("[object Object]", true)
                }
            }
            Some(ColdPayload::Date(_)) => ("[object Date]", false),
            Some(ColdPayload::String(_)) => ("[object String]", false),
            Some(ColdPayload::Slot(data)) => {
                match &*data.slot.borrow() {
                    BuiltinSlot::Boolean(_) => return ("[object Boolean]", false),
                    BuiltinSlot::BigInt(_) => return ("[object Object]", false),
                    BuiltinSlot::Number(_) => return ("[object Number]", false),
                    BuiltinSlot::RegExp(_) => return ("[object RegExp]", false),
                    _ => {}
                }
                cold_tag_from_extra(data.extra.get().map(Box::as_ref))
            }
            Some(ColdPayload::TypedArray(data)) => {
                if let Some(extra) = data.extra() {
                    if let Some(slot) = extra.builtin_slot.borrow().as_ref() {
                        match slot {
                            BuiltinSlot::Boolean(_) => return ("[object Boolean]", false),
                            BuiltinSlot::BigInt(_) => return ("[object Object]", false),
                            BuiltinSlot::Number(_) => return ("[object Number]", false),
                            BuiltinSlot::RegExp(_) => return ("[object RegExp]", false),
                            _ => {}
                        }
                    }
                    if extra.to_string_tag.borrow().as_deref() == Some("Arguments") {
                        return ("[object Arguments]", false);
                    }
                }
                if self.is_error_object() {
                    ("[object Error]", false)
                } else if self.is_array_prototype_exotic() {
                    ("[object Array]", false)
                } else {
                    ("[object Object]", false)
                }
            }
            Some(ColdPayload::General(cold)) => cold_tag_from_extra(Some(cold)),
        }
    }

    /// Checks whether this object carries an own `cold.to_string_tag`, returning
    /// `Some(true)` for `"Arguments"`, `Some(false)` for any other tag, or
    /// `None` if absent.
    #[inline]
    pub(crate) fn own_to_string_tag_is_arguments(&self) -> Option<bool> {
        if let Some(ColdPayload::TypedArray(data)) = self.0.cold.get() {
            if let Some(extra) = data.extra()
                && let Some(tag) = extra.to_string_tag.borrow().as_deref()
            {
                return Some(tag == "Arguments");
            }
            return Some(false);
        }
        let cold = self.0.cold_if_present()?;
        cold.to_string_tag
            .borrow()
            .as_deref()
            .map(|tag| tag == "Arguments")
    }
}

impl ObjectRef {
    /// Whether this object carries private `[[StringData]]` without borrowing or
    /// cloning the string payload.
    #[inline(always)]
    pub(crate) fn has_string_data(&self) -> bool {
        matches!(self.0.cold.get(), Some(ColdPayload::String(_)))
    }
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
