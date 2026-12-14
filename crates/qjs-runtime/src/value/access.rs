//! Typed access to a [`Value`] that does not depend on its representation.
//!
//! `Value` is opaque to code outside `value/`: callers classify a value, borrow
//! a payload, construct a value, or consume a value through this facade instead
//! of matching representation details directly.
//!
//! The invariant: every borrowed accessor (`view`, `as_*`) is a zero-cost view.
//! It borrows the value or copies an immediate (`f64`, `bool`, [`ValueKind`]);
//! none clones a handle, updates a reference count, allocates, or builds a
//! temporary owner. The constructors and consuming accessors (`into_*`,
//! `into_owned`) transfer ownership without changing reference counts.

use crate::{Function, proxy::ProxyRef};

use super::{
    ArrayRef, BigIntRef, JsString, MapRef, ObjectRef, SetRef, Value, heap_rc::HeapKind,
    repr::RawValue,
};

/// The ECMAScript language type of a value (ECMA-262 §6.1).
///
/// Every object kind (ordinary, array, function, Proxy, Map, Set) is
/// `Object`. Symbols are their own type even though the runtime stores them
/// as branded objects.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ValueKind {
    /// `undefined`.
    Undefined,
    /// `null`.
    Null,
    /// `true` or `false`.
    Boolean,
    /// A String.
    String,
    /// A Symbol.
    Symbol,
    /// A Number.
    Number,
    /// A BigInt.
    BigInt,
    /// Any object.
    Object,
}

/// Borrowed runtime classification of a [`Value`].
///
/// Primitives are copied by value (`f64`, `bool`) and heap payloads are
/// borrowed directly without touching reference counts.
#[repr(u8)]
#[derive(Clone, Copy, Debug)]
pub(crate) enum ValueView<'a> {
    Number(f64) = 0,
    Boolean(bool) = 1,
    Null = 2,
    Undefined = 3,
    String(&'a JsString) = 4,
    Object(&'a ObjectRef) = 5,
    Array(&'a ArrayRef) = 6,
    Function(&'a Function) = 7,
    Map(&'a MapRef) = 8,
    Set(&'a SetRef) = 9,
    Proxy(&'a ProxyRef) = 10,
    BigInt(&'a BigIntRef) = 11,
}

impl ValueView<'_> {
    /// Materializes an owned [`Value`] from this borrowed view.
    #[cfg_attr(not(debug_assertions), inline(always))]
    #[must_use]
    pub(crate) fn to_value(self) -> Value {
        match self {
            Self::Number(value) => Value::number(value),
            Self::Boolean(value) => Value::boolean(value),
            Self::Null => Value::null(),
            Self::Undefined => Value::undefined(),
            Self::String(value) => Value::string(value.clone()),
            Self::Object(value) => Value::object(value.clone()),
            Self::Array(value) => Value::array(value.clone()),
            Self::Function(value) => Value::function(value.clone()),
            Self::Map(value) => Value::map(value.clone()),
            Self::Set(value) => Value::set(value.clone()),
            Self::Proxy(value) => Value::proxy(value.clone()),
            Self::BigInt(value) => Value::bigint_ref(value.clone()),
        }
    }
}

/// Owned runtime decomposition of a [`Value`].
///
/// Consumes a [`Value`] and moves out its payload with zero reference-count
/// traffic.
#[allow(dead_code)]
#[repr(u8)]
#[derive(Clone, Debug)]
pub(crate) enum ValueOwned {
    Number(f64) = 0,
    Boolean(bool) = 1,
    Null = 2,
    Undefined = 3,
    String(JsString) = 4,
    Object(ObjectRef) = 5,
    Array(ArrayRef) = 6,
    Function(Function) = 7,
    Map(MapRef) = 8,
    Set(SetRef) = 9,
    Proxy(ProxyRef) = 10,
    BigInt(BigIntRef) = 11,
}

#[allow(dead_code)]
impl ValueOwned {
    /// Reconstructs a [`Value`] without altering any reference count.
    #[cfg_attr(not(debug_assertions), inline(always))]
    #[must_use]
    pub(crate) fn into_value(self) -> Value {
        match self {
            Self::Number(value) => Value::number(value),
            Self::Boolean(value) => Value::boolean(value),
            Self::Null => Value::null(),
            Self::Undefined => Value::undefined(),
            Self::String(value) => Value::string(value),
            Self::Object(value) => Value::object(value),
            Self::Array(value) => Value::array(value),
            Self::Function(value) => Value::function(value),
            Self::Map(value) => Value::map(value),
            Self::Set(value) => Value::set(value),
            Self::Proxy(value) => Value::proxy(value),
            Self::BigInt(value) => Value::bigint_ref(value),
        }
    }
}

#[allow(dead_code)]
impl Value {
    /// `undefined`.
    #[cfg_attr(not(debug_assertions), inline(always))]
    #[must_use]
    pub const fn undefined() -> Self {
        Self(RawValue::undefined())
    }

    /// `null`.
    #[cfg_attr(not(debug_assertions), inline(always))]
    #[must_use]
    pub const fn null() -> Self {
        Self(RawValue::null())
    }

    /// A Boolean.
    #[cfg_attr(not(debug_assertions), inline(always))]
    #[must_use]
    pub const fn boolean(value: bool) -> Self {
        Self(RawValue::boolean(value))
    }

    /// A Number.
    #[cfg_attr(not(debug_assertions), inline(always))]
    #[must_use]
    pub fn number(value: f64) -> Self {
        Self(RawValue::number(value))
    }

    /// A Number constructed using a loop-pinned [`super::repr::DoubleOffset`].
    #[cfg_attr(not(debug_assertions), inline(always))]
    #[must_use]
    pub(crate) fn number_pinned(value: f64, off: super::repr::DoubleOffset) -> Self {
        Self(RawValue::number_pinned(value, off))
    }

    /// A Number constructed from a pre-encoded canonical [`super::repr::EncodedNumber`].
    #[cfg_attr(not(debug_assertions), inline(always))]
    #[must_use]
    pub(crate) fn from_encoded_number(encoded: super::repr::EncodedNumber) -> Self {
        Self(encoded.into_raw_value())
    }

    /// Extracts the pre-encoded canonical [`super::repr::EncodedNumber`] directly
    /// without unboxing/reboxing when this value is a JS `Number`.
    #[cfg_attr(not(debug_assertions), inline(always))]
    #[must_use]
    pub(crate) fn as_encoded_number(&self) -> Option<super::repr::EncodedNumber> {
        self.0.as_encoded_number()
    }

    /// Internal debug poison sentinel used by `frame_bank.rs` released-slot
    /// poisoning. Never exposed to JavaScript.
    #[cfg_attr(not(debug_assertions), inline(always))]
    #[must_use]
    pub(crate) const fn debug_poison() -> Self {
        Self(RawValue::debug_poison())
    }

    /// Returns `true` iff this slot holds [`Value::debug_poison`].
    #[cfg_attr(not(debug_assertions), inline(always))]
    #[must_use]
    pub(crate) fn is_debug_poison(&self) -> bool {
        self.0.is_debug_poison()
    }

    /// A String from an already canonical runtime string.
    #[cfg_attr(not(debug_assertions), inline(always))]
    #[must_use]
    pub fn string(value: JsString) -> Self {
        Self(RawValue::string(value))
    }

    /// An ordinary or branded object handle.
    #[cfg_attr(not(debug_assertions), inline(always))]
    #[must_use]
    pub(crate) fn object(value: ObjectRef) -> Self {
        Self(RawValue::object(value))
    }

    /// An Array object handle.
    #[cfg_attr(not(debug_assertions), inline(always))]
    #[must_use]
    pub(crate) fn array(value: ArrayRef) -> Self {
        Self(RawValue::array(value))
    }

    /// A Function object handle.
    #[cfg_attr(not(debug_assertions), inline(always))]
    #[must_use]
    pub(crate) fn function(value: Function) -> Self {
        Self(RawValue::function(value))
    }

    /// A Map object handle.
    #[cfg_attr(not(debug_assertions), inline(always))]
    #[must_use]
    pub(crate) fn map(value: MapRef) -> Self {
        Self(RawValue::map(value))
    }

    /// A Set object handle.
    #[cfg_attr(not(debug_assertions), inline(always))]
    #[must_use]
    pub(crate) fn set(value: SetRef) -> Self {
        Self(RawValue::set(value))
    }

    /// A Proxy exotic object handle.
    #[cfg_attr(not(debug_assertions), inline(always))]
    #[must_use]
    pub(crate) fn proxy(value: ProxyRef) -> Self {
        Self(RawValue::proxy(value))
    }

    /// A BigInt from an existing shared handle.
    #[cfg_attr(not(debug_assertions), inline(always))]
    #[must_use]
    pub(crate) fn bigint_ref(value: BigIntRef) -> Self {
        Self(RawValue::bigint(value))
    }

    /// The value's language type.
    #[cfg_attr(not(debug_assertions), inline(always))]
    #[must_use]
    pub fn kind(&self) -> ValueKind {
        match self.view() {
            ValueView::Undefined => ValueKind::Undefined,
            ValueView::Null => ValueKind::Null,
            ValueView::Boolean(_) => ValueKind::Boolean,
            ValueView::String(_) => ValueKind::String,
            ValueView::Number(_) => ValueKind::Number,
            ValueView::BigInt(_) => ValueKind::BigInt,
            ValueView::Object(object) if object.is_symbol_primitive() => ValueKind::Symbol,
            ValueView::Function(_)
            | ValueView::Array(_)
            | ValueView::Object(_)
            | ValueView::Proxy(_)
            | ValueView::Map(_)
            | ValueView::Set(_) => ValueKind::Object,
        }
    }

    /// Zero-cost borrowed classification of this value.
    #[cfg_attr(not(debug_assertions), inline(always))]
    #[must_use]
    pub(crate) fn view(&self) -> ValueView<'_> {
        self.0.view()
    }

    /// Consumes this value and returns its owned runtime payload without
    /// modifying reference counts.
    #[cfg_attr(not(debug_assertions), inline(always))]
    #[must_use]
    pub(crate) fn into_owned(self) -> ValueOwned {
        self.0.into_owned()
    }

    /// Whether this is `undefined`.
    #[cfg_attr(not(debug_assertions), inline(always))]
    #[must_use]
    pub fn is_undefined(&self) -> bool {
        self.0.is_undefined()
    }

    /// Whether this is `null`.
    #[cfg_attr(not(debug_assertions), inline(always))]
    #[must_use]
    pub fn is_null(&self) -> bool {
        self.0.is_null()
    }

    /// Whether this is `undefined` or `null`.
    #[cfg_attr(not(debug_assertions), inline(always))]
    #[must_use]
    pub fn is_nullish(&self) -> bool {
        self.0.is_nullish()
    }

    /// Whether this is a Boolean.
    #[cfg_attr(not(debug_assertions), inline(always))]
    #[must_use]
    pub fn is_boolean(&self) -> bool {
        self.0.is_boolean()
    }

    /// Whether this is a Number.
    #[cfg_attr(not(debug_assertions), inline(always))]
    #[must_use]
    pub fn is_number(&self) -> bool {
        self.0.is_number()
    }

    /// Whether this is a String.
    #[cfg_attr(not(debug_assertions), inline(always))]
    #[must_use]
    pub fn is_string(&self) -> bool {
        self.0.heap_kind() == Some(HeapKind::String)
    }

    /// Whether this is a BigInt.
    #[cfg_attr(not(debug_assertions), inline(always))]
    #[must_use]
    pub fn is_bigint(&self) -> bool {
        self.0.heap_kind() == Some(HeapKind::BigInt)
    }

    /// Whether this is a Symbol.
    #[cfg_attr(not(debug_assertions), inline(always))]
    #[must_use]
    pub fn is_symbol(&self) -> bool {
        self.as_object().is_some_and(ObjectRef::is_symbol_primitive)
    }

    /// Whether this is an object of any kind (not a Symbol).
    #[cfg_attr(not(debug_assertions), inline(always))]
    #[must_use]
    pub fn is_object(&self) -> bool {
        self.kind() == ValueKind::Object
    }

    /// The Number, if this is one.
    #[cfg_attr(not(debug_assertions), inline(always))]
    #[must_use]
    pub fn as_number(&self) -> Option<f64> {
        self.0.as_number()
    }

    /// The Number, decoded using a loop-pinned [`super::repr::DoubleOffset`].
    #[cfg_attr(not(debug_assertions), inline(always))]
    #[must_use]
    pub(crate) fn as_number_pinned(&self, off: super::repr::DoubleOffset) -> Option<f64> {
        self.0.as_number_pinned(off)
    }

    /// The Boolean, if this is one.
    #[cfg_attr(not(debug_assertions), inline(always))]
    #[must_use]
    pub fn as_boolean(&self) -> Option<bool> {
        self.0.as_boolean()
    }

    /// A borrowed view of the String, if this is one.
    #[cfg_attr(not(debug_assertions), inline(always))]
    #[must_use]
    pub fn as_js_string(&self) -> Option<&JsString> {
        self.0.as_js_string()
    }

    /// A mutable view of the String handle for in-place append, if this is one.
    #[cfg_attr(not(debug_assertions), inline(always))]
    #[must_use]
    pub(crate) fn as_js_string_mut(&mut self) -> Option<&mut JsString> {
        self.0.as_js_string_mut()
    }

    /// Returns `true` when this value owns a heap allocation that requires
    /// refcount decrement on drop (as opposed to a primitive immediate/number).
    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn is_heap_value(&self) -> bool {
        !self.0.is_primitive()
    }

    /// Overwrites this slot in place if it currently holds a Number, returning
    /// `true` on hit and leaving the slot untouched on miss.
    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn overwrite_if_number(&mut self, value: f64) -> bool {
        self.0.overwrite_if_number(value)
    }

    /// Adds `delta` in place if this slot currently holds a Number, returning
    /// `true` on hit and leaving the slot untouched on miss.
    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn add_if_number(&mut self, delta: f64) -> bool {
        self.0.add_if_number(delta)
    }

    /// Overwrites this slot in place if it currently holds a Boolean, returning
    /// `true` on hit and leaving the slot untouched on miss.
    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn overwrite_if_boolean(&mut self, value: bool) -> bool {
        self.0.overwrite_if_boolean(value)
    }

    /// Consumes this value and returns its [`JsString`] if it is a String.
    #[cfg_attr(not(debug_assertions), inline(always))]
    #[must_use]
    pub fn into_js_string(self) -> Option<JsString> {
        self.0.into_string()
    }

    /// A borrowed view of the underlying `ObjectRef`, including Symbol handles.
    #[cfg_attr(not(debug_assertions), inline(always))]
    #[must_use]
    pub(crate) fn as_object(&self) -> Option<&ObjectRef> {
        self.0.as_object()
    }

    /// A borrowed view of the ordinary-object handle, if this is one.
    /// Symbols are excluded: they are not objects to the language.
    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn as_ordinary_object(&self) -> Option<&ObjectRef> {
        self.as_object()
            .filter(|object| !object.is_symbol_primitive())
    }

    /// A borrowed view of the Array handle, if this is one.
    #[cfg_attr(not(debug_assertions), inline(always))]
    #[must_use]
    pub(crate) fn as_array(&self) -> Option<&ArrayRef> {
        self.0.as_array()
    }

    /// A borrowed view of the Function handle, if this is one.
    #[cfg_attr(not(debug_assertions), inline(always))]
    #[must_use]
    pub(crate) fn as_function(&self) -> Option<&Function> {
        self.0.as_function()
    }

    /// A borrowed view of the Map handle, if this is one.
    #[cfg_attr(not(debug_assertions), inline(always))]
    #[must_use]
    pub(crate) fn as_map(&self) -> Option<&MapRef> {
        self.0.as_map()
    }

    /// A borrowed view of the Set handle, if this is one.
    #[cfg_attr(not(debug_assertions), inline(always))]
    #[must_use]
    pub(crate) fn as_set(&self) -> Option<&SetRef> {
        self.0.as_set()
    }

    /// A borrowed view of the Proxy handle, if this is one.
    #[cfg_attr(not(debug_assertions), inline(always))]
    #[must_use]
    pub(crate) fn as_proxy(&self) -> Option<&ProxyRef> {
        self.0.as_proxy()
    }

    /// A borrowed view of the BigInt handle, if this is one.
    #[cfg_attr(not(debug_assertions), inline(always))]
    #[must_use]
    pub(crate) fn as_bigint(&self) -> Option<&BigIntRef> {
        self.0.as_bigint()
    }

    /// Consumes this value and returns its `JsString`, if it is a String.
    #[cfg_attr(not(debug_assertions), inline(always))]
    #[must_use]
    pub(crate) fn into_string(self) -> Option<JsString> {
        self.0.into_string()
    }

    /// Consumes this value and returns its `ObjectRef`, if it is an Object/Symbol.
    #[cfg_attr(not(debug_assertions), inline(always))]
    #[must_use]
    pub(crate) fn into_object(self) -> Option<ObjectRef> {
        self.0.into_object()
    }

    /// Consumes this value and returns its `ArrayRef`, if it is an Array.
    #[cfg_attr(not(debug_assertions), inline(always))]
    #[must_use]
    pub(crate) fn into_array(self) -> Option<ArrayRef> {
        self.0.into_array()
    }

    /// Consumes this value and returns its `Function`, if it is a Function.
    #[cfg_attr(not(debug_assertions), inline(always))]
    #[must_use]
    pub(crate) fn into_function(self) -> Option<Function> {
        self.0.into_function()
    }

    /// Consumes this value and returns its `MapRef`, if it is a Map.
    #[cfg_attr(not(debug_assertions), inline(always))]
    #[must_use]
    pub(crate) fn into_map(self) -> Option<MapRef> {
        self.0.into_map()
    }

    /// Consumes this value and returns its `SetRef`, if it is a Set.
    #[cfg_attr(not(debug_assertions), inline(always))]
    #[must_use]
    pub(crate) fn into_set(self) -> Option<SetRef> {
        self.0.into_set()
    }

    /// Consumes this value and returns its `ProxyRef`, if it is a Proxy.
    #[cfg_attr(not(debug_assertions), inline(always))]
    #[must_use]
    pub(crate) fn into_proxy(self) -> Option<ProxyRef> {
        self.0.into_proxy()
    }

    /// Consumes this value and returns its BigInt handle, if it is a BigInt.
    #[cfg_attr(not(debug_assertions), inline(always))]
    #[must_use]
    pub(crate) fn into_bigint(self) -> Option<BigIntRef> {
        self.0.into_bigint()
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::{Value, ValueKind};
    use crate::{JsString, ObjectRef};

    #[test]
    fn views_add_no_size_or_owner() {
        let domain = crate::property::atom::AtomDomain::new();
        #[cfg(all(target_pointer_width = "64", not(feature = "portable-value")))]
        assert_eq!(std::mem::size_of::<Value>(), 8);
        #[cfg(any(not(target_pointer_width = "64"), feature = "portable-value"))]
        assert_eq!(std::mem::size_of::<Value>(), 16);
        assert_eq!(std::mem::size_of::<ValueKind>(), 1);
        assert_eq!(std::mem::size_of::<Option<&JsString>>(), 8);
        let string = Value::string(JsString::from("unique"));
        let view = string.as_js_string().expect("a string");
        // Borrowing the payload took no second owner.
        assert!(view.is_unique());
        assert_eq!(string.kind(), ValueKind::String);
        let object = ObjectRef::new(HashMap::new(), &domain);
        let value = Value::object(object.clone());
        let view = value.as_ordinary_object().expect("an object");
        // Borrowing the payload took no extra strong count (still 2: `object` + `value`).
        assert_eq!(view.strong_count(), 2);
        assert!(view.ptr_eq(&object));
        assert_eq!(value.kind(), ValueKind::Object);
    }

    #[test]
    fn kinds_follow_language_types() {
        assert_eq!(Value::undefined().kind(), ValueKind::Undefined);
        assert_eq!(Value::null().kind(), ValueKind::Null);
        assert_eq!(Value::boolean(true).kind(), ValueKind::Boolean);
        assert_eq!(Value::number(-0.0).kind(), ValueKind::Number);
        assert_eq!(Value::bigint(7.into()).kind(), ValueKind::BigInt);
        assert!(Value::null().is_nullish() && Value::undefined().is_nullish());
        assert!(!Value::boolean(false).is_nullish());
        assert!(Value::boolean(false).is_boolean());
        assert!(Value::number(1.0).is_number());
        assert!(Value::string_from_utf8("x").is_string());
        assert!(Value::bigint(7.into()).is_bigint());
        assert_eq!(
            Value::number(-0.0).as_number().map(f64::to_bits),
            Some((-0.0f64).to_bits())
        );
        assert!(Value::number(f64::NAN).as_number().is_some_and(f64::is_nan));
        assert_eq!(Value::boolean(false).as_boolean(), Some(false));
        assert_eq!(Value::number(1.0).as_boolean(), None);
        let array = crate::eval("[]").expect("evaluates");
        let function = crate::eval("(function () {})").expect("evaluates");
        let map = crate::eval("new Map()").expect("evaluates");
        let proxy = crate::eval("new Proxy({}, {})").expect("evaluates");
        for object in [array, function, map, proxy] {
            assert_eq!(object.kind(), ValueKind::Object);
            assert!(object.is_object());
        }
    }

    #[test]
    fn symbols_are_not_objects() {
        let symbol = crate::eval("Symbol('s')").expect("evaluates");
        assert_eq!(symbol.kind(), ValueKind::Symbol);
        assert!(symbol.is_symbol());
        assert!(!symbol.is_object());
        assert!(symbol.as_ordinary_object().is_none());
        assert!(symbol.as_object().is_some());
        let object = crate::eval("({})").expect("evaluates");
        assert!(!object.is_symbol());
        assert!(object.as_ordinary_object().is_some());
    }
}
