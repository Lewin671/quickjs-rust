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

use std::rc::Rc;

use num_bigint::BigInt;

use crate::{Function, proxy::ProxyRef};

use super::{ArrayRef, JsString, MapRef, ObjectRef, SetRef, Value};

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
    BigInt(&'a Rc<BigInt>) = 11,
}

impl ValueView<'_> {
    /// Materializes an owned [`Value`] from this borrowed view.
    #[inline(always)]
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
    BigInt(Rc<BigInt>) = 11,
}

#[allow(dead_code)]
impl ValueOwned {
    /// Reconstructs a [`Value`] without altering any reference count.
    #[inline(always)]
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
    #[inline(always)]
    #[must_use]
    pub const fn undefined() -> Self {
        Self::Undefined
    }

    /// `null`.
    #[inline(always)]
    #[must_use]
    pub const fn null() -> Self {
        Self::Null
    }

    /// A Boolean.
    #[inline(always)]
    #[must_use]
    pub const fn boolean(value: bool) -> Self {
        Self::Boolean(value)
    }

    /// A Number.
    #[inline(always)]
    #[must_use]
    pub const fn number(value: f64) -> Self {
        Self::Number(value)
    }

    /// A String from an already canonical runtime string.
    #[inline(always)]
    #[must_use]
    pub fn string(value: JsString) -> Self {
        Self::String(value)
    }

    /// An ordinary or branded object handle.
    #[inline(always)]
    #[must_use]
    pub(crate) fn object(value: ObjectRef) -> Self {
        Self::Object(value)
    }

    /// An Array object handle.
    #[inline(always)]
    #[must_use]
    pub(crate) fn array(value: ArrayRef) -> Self {
        Self::Array(value)
    }

    /// A Function object handle.
    #[inline(always)]
    #[must_use]
    pub(crate) fn function(value: Function) -> Self {
        Self::Function(value)
    }

    /// A Map object handle.
    #[inline(always)]
    #[must_use]
    pub(crate) fn map(value: MapRef) -> Self {
        Self::Map(value)
    }

    /// A Set object handle.
    #[inline(always)]
    #[must_use]
    pub(crate) fn set(value: SetRef) -> Self {
        Self::Set(value)
    }

    /// A Proxy exotic object handle.
    #[inline(always)]
    #[must_use]
    pub(crate) fn proxy(value: ProxyRef) -> Self {
        Self::Proxy(value)
    }

    /// A BigInt from an existing shared handle.
    #[inline(always)]
    #[must_use]
    pub(crate) fn bigint_ref(value: Rc<BigInt>) -> Self {
        Self::BigInt(value)
    }

    /// The value's language type.
    #[inline(always)]
    #[must_use]
    pub fn kind(&self) -> ValueKind {
        match self {
            Self::Undefined => ValueKind::Undefined,
            Self::Null => ValueKind::Null,
            Self::Boolean(_) => ValueKind::Boolean,
            Self::String(_) => ValueKind::String,
            Self::Number(_) => ValueKind::Number,
            Self::BigInt(_) => ValueKind::BigInt,
            Self::Object(object) if object.is_symbol_primitive() => ValueKind::Symbol,
            Self::Function(_)
            | Self::Array(_)
            | Self::Object(_)
            | Self::Proxy(_)
            | Self::Map(_)
            | Self::Set(_) => ValueKind::Object,
        }
    }

    /// Zero-cost borrowed classification of this value.
    #[inline(always)]
    #[must_use]
    pub(crate) fn view(&self) -> ValueView<'_> {
        match self {
            Self::Number(value) => ValueView::Number(*value),
            Self::Boolean(value) => ValueView::Boolean(*value),
            Self::Null => ValueView::Null,
            Self::Undefined => ValueView::Undefined,
            Self::String(value) => ValueView::String(value),
            Self::Object(value) => ValueView::Object(value),
            Self::Array(value) => ValueView::Array(value),
            Self::Function(value) => ValueView::Function(value),
            Self::Map(value) => ValueView::Map(value),
            Self::Set(value) => ValueView::Set(value),
            Self::Proxy(value) => ValueView::Proxy(value),
            Self::BigInt(value) => ValueView::BigInt(value),
        }
    }

    /// Consumes this value and returns its owned runtime payload without
    /// modifying reference counts.
    #[inline(always)]
    #[must_use]
    pub(crate) fn into_owned(self) -> ValueOwned {
        match self {
            Self::Number(value) => ValueOwned::Number(value),
            Self::Boolean(value) => ValueOwned::Boolean(value),
            Self::Null => ValueOwned::Null,
            Self::Undefined => ValueOwned::Undefined,
            Self::String(value) => ValueOwned::String(value),
            Self::Object(value) => ValueOwned::Object(value),
            Self::Array(value) => ValueOwned::Array(value),
            Self::Function(value) => ValueOwned::Function(value),
            Self::Map(value) => ValueOwned::Map(value),
            Self::Set(value) => ValueOwned::Set(value),
            Self::Proxy(value) => ValueOwned::Proxy(value),
            Self::BigInt(value) => ValueOwned::BigInt(value),
        }
    }

    /// Whether this is `undefined`.
    #[inline(always)]
    #[must_use]
    pub fn is_undefined(&self) -> bool {
        matches!(self, Self::Undefined)
    }

    /// Whether this is `null`.
    #[inline(always)]
    #[must_use]
    pub fn is_null(&self) -> bool {
        matches!(self, Self::Null)
    }

    /// Whether this is `undefined` or `null`.
    #[inline(always)]
    #[must_use]
    pub fn is_nullish(&self) -> bool {
        matches!(self, Self::Undefined | Self::Null)
    }

    /// Whether this is a Boolean.
    #[inline(always)]
    #[must_use]
    pub fn is_boolean(&self) -> bool {
        matches!(self, Self::Boolean(_))
    }

    /// Whether this is a Number.
    #[inline(always)]
    #[must_use]
    pub fn is_number(&self) -> bool {
        matches!(self, Self::Number(_))
    }

    /// Whether this is a String.
    #[inline(always)]
    #[must_use]
    pub fn is_string(&self) -> bool {
        matches!(self, Self::String(_))
    }

    /// Whether this is a BigInt.
    #[inline(always)]
    #[must_use]
    pub fn is_bigint(&self) -> bool {
        matches!(self, Self::BigInt(_))
    }

    /// Whether this is a Symbol.
    #[inline(always)]
    #[must_use]
    pub fn is_symbol(&self) -> bool {
        matches!(self, Self::Object(object) if object.is_symbol_primitive())
    }

    /// Whether this is an object of any kind (not a Symbol).
    #[inline(always)]
    #[must_use]
    pub fn is_object(&self) -> bool {
        self.kind() == ValueKind::Object
    }

    /// The Number, if this is one.
    #[inline(always)]
    #[must_use]
    pub fn as_number(&self) -> Option<f64> {
        match self {
            Self::Number(value) => Some(*value),
            _ => None,
        }
    }

    /// The Boolean, if this is one.
    #[inline(always)]
    #[must_use]
    pub fn as_boolean(&self) -> Option<bool> {
        match self {
            Self::Boolean(value) => Some(*value),
            _ => None,
        }
    }

    /// A borrowed view of the String, if this is one.
    #[inline(always)]
    #[must_use]
    pub fn as_js_string(&self) -> Option<&JsString> {
        match self {
            Self::String(value) => Some(value),
            _ => None,
        }
    }

    /// A mutable view of the String handle for in-place append, if this is one.
    #[inline(always)]
    #[must_use]
    pub(crate) fn as_js_string_mut(&mut self) -> Option<&mut JsString> {
        match self {
            Self::String(value) => Some(value),
            _ => None,
        }
    }

    /// Overwrites this slot in place if it currently holds a Number, returning
    /// `true` on hit and leaving the slot untouched on miss.
    #[inline(always)]
    pub(crate) fn overwrite_if_number(&mut self, value: f64) -> bool {
        if let Self::Number(dst) = self {
            *dst = value;
            true
        } else {
            false
        }
    }

    /// Adds `delta` in place if this slot currently holds a Number, returning
    /// `true` on hit and leaving the slot untouched on miss.
    #[inline(always)]
    pub(crate) fn add_if_number(&mut self, delta: f64) -> bool {
        if let Self::Number(dst) = self {
            *dst += delta;
            true
        } else {
            false
        }
    }

    /// Overwrites this slot in place if it currently holds a Boolean, returning
    /// `true` on hit and leaving the slot untouched on miss.
    #[inline(always)]
    pub(crate) fn overwrite_if_boolean(&mut self, value: bool) -> bool {
        if let Self::Boolean(dst) = self {
            *dst = value;
            true
        } else {
            false
        }
    }

    /// Consumes this value and returns its [`JsString`] if it is a String.
    #[inline(always)]
    #[must_use]
    pub fn into_js_string(self) -> Option<JsString> {
        match self {
            Self::String(value) => Some(value),
            _ => None,
        }
    }

    /// A borrowed view of the underlying `ObjectRef`, including Symbol handles.
    #[inline(always)]
    #[must_use]
    pub(crate) fn as_object(&self) -> Option<&ObjectRef> {
        match self {
            Self::Object(object) => Some(object),
            _ => None,
        }
    }

    /// A borrowed view of the ordinary-object handle, if this is one.
    /// Symbols are excluded: they are not objects to the language.
    #[inline(always)]
    pub(crate) fn as_ordinary_object(&self) -> Option<&ObjectRef> {
        match self {
            Self::Object(object) if !object.is_symbol_primitive() => Some(object),
            _ => None,
        }
    }

    /// A borrowed view of the Array handle, if this is one.
    #[inline(always)]
    #[must_use]
    pub(crate) fn as_array(&self) -> Option<&ArrayRef> {
        match self {
            Self::Array(array) => Some(array),
            _ => None,
        }
    }

    /// A borrowed view of the Function handle, if this is one.
    #[inline(always)]
    #[must_use]
    pub(crate) fn as_function(&self) -> Option<&Function> {
        match self {
            Self::Function(function) => Some(function),
            _ => None,
        }
    }

    /// A borrowed view of the Map handle, if this is one.
    #[inline(always)]
    #[must_use]
    pub(crate) fn as_map(&self) -> Option<&MapRef> {
        match self {
            Self::Map(map) => Some(map),
            _ => None,
        }
    }

    /// A borrowed view of the Set handle, if this is one.
    #[inline(always)]
    #[must_use]
    pub(crate) fn as_set(&self) -> Option<&SetRef> {
        match self {
            Self::Set(set) => Some(set),
            _ => None,
        }
    }

    /// A borrowed view of the Proxy handle, if this is one.
    #[inline(always)]
    #[must_use]
    pub(crate) fn as_proxy(&self) -> Option<&ProxyRef> {
        match self {
            Self::Proxy(proxy) => Some(proxy),
            _ => None,
        }
    }

    /// A borrowed view of the BigInt handle, if this is one.
    #[inline(always)]
    #[must_use]
    pub(crate) fn as_bigint(&self) -> Option<&Rc<BigInt>> {
        match self {
            Self::BigInt(bigint) => Some(bigint),
            _ => None,
        }
    }

    /// Consumes this value and returns its `JsString`, if it is a String.
    #[inline(always)]
    #[must_use]
    pub(crate) fn into_string(self) -> Option<JsString> {
        self.into_js_string()
    }

    /// Consumes this value and returns its `ObjectRef`, if it is an Object/Symbol.
    #[inline(always)]
    #[must_use]
    pub(crate) fn into_object(self) -> Option<ObjectRef> {
        match self {
            Self::Object(object) => Some(object),
            _ => None,
        }
    }

    /// Consumes this value and returns its `ArrayRef`, if it is an Array.
    #[inline(always)]
    #[must_use]
    pub(crate) fn into_array(self) -> Option<ArrayRef> {
        match self {
            Self::Array(array) => Some(array),
            _ => None,
        }
    }

    /// Consumes this value and returns its `Function`, if it is a Function.
    #[inline(always)]
    #[must_use]
    pub(crate) fn into_function(self) -> Option<Function> {
        match self {
            Self::Function(function) => Some(function),
            _ => None,
        }
    }

    /// Consumes this value and returns its `MapRef`, if it is a Map.
    #[inline(always)]
    #[must_use]
    pub(crate) fn into_map(self) -> Option<MapRef> {
        match self {
            Self::Map(map) => Some(map),
            _ => None,
        }
    }

    /// Consumes this value and returns its `SetRef`, if it is a Set.
    #[inline(always)]
    #[must_use]
    pub(crate) fn into_set(self) -> Option<SetRef> {
        match self {
            Self::Set(set) => Some(set),
            _ => None,
        }
    }

    /// Consumes this value and returns its `ProxyRef`, if it is a Proxy.
    #[inline(always)]
    #[must_use]
    pub(crate) fn into_proxy(self) -> Option<ProxyRef> {
        match self {
            Self::Proxy(proxy) => Some(proxy),
            _ => None,
        }
    }

    /// Consumes this value and returns its BigInt handle, if it is a BigInt.
    #[inline(always)]
    #[must_use]
    pub(crate) fn into_bigint(self) -> Option<Rc<BigInt>> {
        match self {
            Self::BigInt(bigint) => Some(bigint),
            _ => None,
        }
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
        // The view is the value's own handle, not a clone of it.
        assert!(std::ptr::eq(
            view,
            match &value {
                Value::Object(handle) => handle,
                _ => unreachable!(),
            }
        ));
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
