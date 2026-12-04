//! The JavaScript value representation.
//!
//! `Value` is one enum. Numbers, booleans, `null` and `undefined` are
//! inline; strings, BigInts and every object kind are `Rc` handles, so a
//! clone is at most a reference-count bump and object identity is handle
//! identity (`ptr_eq`).
//!
//! Strings are immutable to JavaScript and stored in canonical `Latin1 | Wide`
//! UTF-16 code units; host UTF-8 enters through `Value::string_from_utf8` or
//! `JsString::from`.

use std::fmt;
use std::rc::Rc;

use num_bigint::BigInt;

mod access;
mod array;
mod collection_key;
mod js_string;
pub(crate) mod layout;
mod map;
pub(crate) mod name_hash;
mod object;
mod property;
mod set;
pub(crate) mod teardown;
mod weak_target;

pub use access::ValueKind;
pub use array::ArrayRef;
pub(crate) use array::{
    ArrayWeakRef, DenseIndexRead, MAX_DENSE_STORAGE_LENGTH, array_index_from_latin1_bytes,
    array_index_property_key, array_index_property_key_js,
};
pub(crate) use collection_key::CollectionKey;
pub use js_string::{JsString, StringUnits};
pub(crate) use js_string::{JsStringBuilder, WeakJsString};
pub use map::MapRef;
pub(crate) use map::MapWeakRef;
pub use object::ObjectRef;
pub(crate) use object::Prototype;
pub(crate) use object::{
    ArrayIteratorKind, ArrayIteratorSlots, DataViewSlots, DisposableResource,
    DisposableResourceKind, FinalizationRegistryCell, IteratorHelperSlots, IteratorHelperState,
    MapIteratorKind, MapIteratorSlots, ModuleNamespaceBindings, NamespaceAliasMap, ObjectWeakRef,
    OwnDataPropertyRead, OwnDataPropertyWrite, PromiseReaction, PromiseReactionTarget,
    PromiseState, RegExpStringIteratorSlots, SetIteratorKind, SetIteratorSlots,
    StringIteratorSlots, WrapForValidIteratorSlots,
};
pub(crate) use object::{
    ObjectLiteralShape, OrderedDataPropertyBuilder, POLY_MISSING_BIT, POLY_NON_OWN_BIT,
    POLY_READONLY_BIT, POLY_SLOT_MASK, POLY_WRITABLE_BIT, PolySharedMatch,
};
pub(crate) use property::{AccessorState, Property, WeakAccessorState};
pub use set::SetRef;
pub(crate) use set::SetWeakRef;
pub(crate) use weak_target::WeakTarget;

use crate::{Function, proxy::ProxyRef};

pub(crate) const VALUE_TAG_NUMBER: u8 = 0;
pub(crate) const VALUE_TAG_BOOLEAN: u8 = 1;
pub(crate) const VALUE_TAG_NULL: u8 = 2;
pub(crate) const VALUE_TAG_UNDEFINED: u8 = 3;

/// A JavaScript value supported by the current runtime.
///
/// The four non-owning inline primitive variants (`Number`, `Boolean`, `Null`,
/// `Undefined`) occupy contiguous discriminants `0..=3` so
/// [`Value::is_primitive`] lowers to a single unsigned tag compare (`tag < 4`).
#[repr(u8)]
#[derive(Clone)]
#[allow(clippy::large_enum_variant)]
pub enum Value {
    /// Number value.
    Number(f64) = VALUE_TAG_NUMBER,
    /// Boolean value.
    Boolean(bool) = VALUE_TAG_BOOLEAN,
    /// Null value.
    Null = VALUE_TAG_NULL,
    /// Undefined value.
    Undefined = VALUE_TAG_UNDEFINED,
    /// String value backed by canonical Latin-1 / UTF-16 code units.
    String(JsString) = 4,
    /// Object value.
    Object(ObjectRef) = 5,
    /// Array object value.
    Array(ArrayRef) = 6,
    /// User-defined or native function.
    Function(Function) = 7,
    /// Map object value.
    Map(MapRef) = 8,
    /// Set object value.
    Set(SetRef) = 9,
    /// Proxy exotic object value.
    Proxy(ProxyRef) = 10,
    /// BigInt value.
    BigInt(Rc<BigInt>) = 11,
}

const _: () = {
    assert!(VALUE_TAG_NUMBER == 0);
    assert!(VALUE_TAG_BOOLEAN == 1);
    assert!(VALUE_TAG_NULL == 2);
    assert!(VALUE_TAG_UNDEFINED == 3);
    assert!(std::mem::size_of::<Value>() == 16);
    assert!(std::mem::size_of::<Option<Value>>() == 16);
};

impl fmt::Debug for Value {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Number(value) => formatter.debug_tuple("Number").field(value).finish(),
            Self::BigInt(value) => formatter.debug_tuple("BigInt").field(value).finish(),
            Self::String(value) => formatter
                .debug_tuple("String")
                .field(&value.to_utf8_lossy())
                .finish(),
            Self::Boolean(value) => formatter.debug_tuple("Boolean").field(value).finish(),
            Self::Null => formatter.write_str("Null"),
            Self::Undefined => formatter.write_str("Undefined"),
            Self::Function(function) => formatter.debug_tuple("Function").field(function).finish(),
            Self::Array(elements) => formatter.debug_tuple("Array").field(elements).finish(),
            Self::Object(object) => formatter.debug_tuple("Object").field(object).finish(),
            Self::Proxy(proxy) => formatter.debug_tuple("Proxy").field(proxy).finish(),
            Self::Map(map) => formatter.debug_tuple("Map").field(map).finish(),
            Self::Set(set) => formatter.debug_tuple("Set").field(set).finish(),
        }
    }
}

impl PartialEq for Value {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Number(left), Self::Number(right)) => left == right,
            (Self::BigInt(left), Self::BigInt(right)) => left == right,
            (Self::String(left), Self::String(right)) => left == right,
            (Self::Boolean(left), Self::Boolean(right)) => left == right,
            (Self::Null, Self::Null) | (Self::Undefined, Self::Undefined) => true,
            (Self::Function(left), Self::Function(right)) => left == right,
            (Self::Array(left), Self::Array(right)) => left.ptr_eq(right),
            (Self::Object(left), Self::Object(right)) => left.ptr_eq(right),
            (Self::Proxy(left), Self::Proxy(right)) => left.ptr_eq(right),
            (Self::Map(left), Self::Map(right)) => left.ptr_eq(right),
            (Self::Set(left), Self::Set(right)) => left.ptr_eq(right),
            _ => false,
        }
    }
}

impl Value {
    /// Returns `true` for the four non-owning inline primitive variants
    /// (`Number`, `Boolean`, `Null`, `Undefined`) that occupy contiguous
    /// discriminants `0..=3` and have trivial no-op drop semantics.
    #[inline(always)]
    #[must_use]
    pub(crate) const fn is_primitive(&self) -> bool {
        matches!(
            self,
            Self::Number(_) | Self::Boolean(_) | Self::Null | Self::Undefined
        )
    }

    /// Constructs a JavaScript String from host UTF-8 scalar text.
    pub fn string_from_utf8(value: &str) -> Self {
        Self::String(JsString::from_utf8_str(value))
    }

    /// Returns a host UTF-8 view of a JavaScript String. Valid surrogate pairs
    /// are recombined and isolated surrogates are replaced with U+FFFD.
    #[must_use]
    pub fn string_to_utf8_lossy(&self) -> Option<String> {
        match self {
            Self::String(value) => Some(value.to_utf8_lossy()),
            _ => None,
        }
    }

    pub(crate) fn bigint(value: BigInt) -> Self {
        Self::BigInt(Rc::new(value))
    }

    pub(crate) fn is_uninitialized_lexical_marker(&self) -> bool {
        matches!(self, Self::Function(function) if function.is_uninitialized_lexical_marker())
    }

    pub(crate) fn same_value(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Number(left), Self::Number(right)) => {
                (left.is_nan() && right.is_nan()) || left.to_bits() == right.to_bits()
            }
            (Self::BigInt(left), Self::BigInt(right)) => left == right,
            (Self::String(left), Self::String(right)) => left == right,
            (Self::Boolean(left), Self::Boolean(right)) => left == right,
            (Self::Null, Self::Null) | (Self::Undefined, Self::Undefined) => true,
            (Self::Function(left), Self::Function(right)) => left == right,
            (Self::Array(left), Self::Array(right)) => left.ptr_eq(right),
            (Self::Object(left), Self::Object(right)) => left.ptr_eq(right),
            (Self::Proxy(left), Self::Proxy(right)) => left.ptr_eq(right),
            (Self::Map(left), Self::Map(right)) => left.ptr_eq(right),
            (Self::Set(left), Self::Set(right)) => left.ptr_eq(right),
            _ => false,
        }
    }

    pub(crate) fn same_value_zero(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Number(left), Self::Number(right)) => {
                (left.is_nan() && right.is_nan()) || left == right
            }
            _ => self.same_value(other),
        }
    }
}

#[cfg(test)]
mod layout_tests {
    use super::Value;

    #[test]
    fn value_stays_two_machine_words() {
        assert_eq!(std::mem::size_of::<Value>(), 16);
        assert_eq!(std::mem::size_of::<Option<Value>>(), 16);
    }

    #[test]
    fn is_primitive_covers_every_value_variant() {
        let samples = [
            (Value::Number(1.5), true),
            (Value::Number(f64::NAN), true),
            (Value::Number(-0.0), true),
            (Value::Boolean(true), true),
            (Value::Boolean(false), true),
            (Value::Null, true),
            (Value::Undefined, true),
            (Value::string_from_utf8("hello"), false),
            (crate::eval("({})").unwrap(), false),
            (crate::eval("([1, 2])").unwrap(), false),
            (crate::eval("(function() {})").unwrap(), false),
            (crate::eval("new Map()").unwrap(), false),
            (crate::eval("new Set()").unwrap(), false),
            (crate::eval("new Proxy({}, {})").unwrap(), false),
            (Value::bigint(42.into()), false),
        ];
        // Exhaustively track that every Value variant is exercised above.
        let mut seen = [false; 12];
        for (value, expected) in &samples {
            assert_eq!(
                value.is_primitive(),
                *expected,
                "unexpected is_primitive() for {value:?}"
            );
            let idx = match value {
                Value::Number(_) => 0,
                Value::Boolean(_) => 1,
                Value::Null => 2,
                Value::Undefined => 3,
                Value::String(_) => 4,
                Value::Object(_) => 5,
                Value::Array(_) => 6,
                Value::Function(_) => 7,
                Value::Map(_) => 8,
                Value::Set(_) => 9,
                Value::Proxy(_) => 10,
                Value::BigInt(_) => 11,
            };
            seen[idx] = true;
        }
        assert!(
            seen.into_iter().all(|flag| flag),
            "every Value variant must be tested by is_primitive_covers_every_value_variant"
        );
    }

    #[test]
    fn host_utf8_string_constructor_preserves_sentinel_range_scalars() {
        let Value::String(value) = Value::string_from_utf8("\u{F0000}") else {
            unreachable!("constructor must return a string");
        };
        assert_eq!(value.to_code_units(), vec![0xDB80, 0xDC00]);
    }
}

pub(crate) mod named;
