//! Safe 16-byte enum fallback for [`crate::Value`] selected on non-64-bit
//! targets or when `--features portable-value` is enabled.
//!
//! Preserves exact behavioral parity with [`super::packed::RawValue`],
//! including IEEE-754 NaN canonicalization to `0x7ff8_0000_0000_0000` and
//! `DebugPoison` isolation.

use crate::{
    Function,
    proxy::ProxyRef,
    value::{
        ArrayRef, BigIntRef, JsString, MapRef, ObjectRef, SetRef, ValueOwned, ValueView,
        heap_rc::HeapKind,
    },
};

const CANON_NAN_BITS: u64 = 0x7ff8_0000_0000_0000;

#[cfg_attr(not(debug_assertions), inline(always))]
fn canonicalize_f64(value: f64) -> f64 {
    if value.is_nan() {
        f64::from_bits(CANON_NAN_BITS)
    } else {
        value
    }
}

/// Zero-sized placeholder mirroring [`super::packed::DoubleOffset`] under the
/// portable enum representation.
#[derive(Clone, Copy)]
pub(crate) struct DoubleOffset;

impl DoubleOffset {
    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) const fn pinned() -> Self {
        Self
    }
}

/// Canonicalized JS `Number` payload mirroring [`super::packed::EncodedNumber`]
/// under the portable enum representation.
#[derive(Clone, Copy)]
pub(crate) struct EncodedNumber(f64);

impl EncodedNumber {
    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn from_f64(value: f64) -> Self {
        Self(canonicalize_f64(value))
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn to_f64(self) -> f64 {
        self.0
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn into_raw_value(self) -> RawValue {
        RawValue::Number(self.0)
    }
}

/// Safe 16-byte enum representation used under `--features portable-value` or
/// non-64-bit targets.
#[repr(u8)]
#[derive(Clone)]
#[allow(clippy::large_enum_variant)]
pub(crate) enum RawValue {
    Number(f64) = 0,
    Boolean(bool) = 1,
    Null = 2,
    Undefined = 3,
    DebugPoison = 4,
    String(JsString) = 5,
    Object(ObjectRef) = 6,
    Array(ArrayRef) = 7,
    Function(Function) = 8,
    Map(MapRef) = 9,
    Set(SetRef) = 10,
    Proxy(ProxyRef) = 11,
    BigInt(BigIntRef) = 12,
}

const _: () = {
    assert!(std::mem::size_of::<RawValue>() == 16);
    assert!(std::mem::size_of::<Option<RawValue>>() == 16);
};

impl RawValue {
    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn as_encoded_number(&self) -> Option<EncodedNumber> {
        match *self {
            Self::Number(n) => Some(EncodedNumber::from_f64(n)),
            _ => None,
        }
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) const fn undefined() -> Self {
        Self::Undefined
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) const fn null() -> Self {
        Self::Null
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) const fn boolean(value: bool) -> Self {
        Self::Boolean(value)
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) const fn debug_poison() -> Self {
        Self::DebugPoison
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn number(value: f64) -> Self {
        Self::Number(canonicalize_f64(value))
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn number_pinned(value: f64, _off: DoubleOffset) -> Self {
        Self::number(value)
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn string(value: JsString) -> Self {
        Self::String(value)
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn object(value: ObjectRef) -> Self {
        Self::Object(value)
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn array(value: ArrayRef) -> Self {
        Self::Array(value)
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn function(value: Function) -> Self {
        Self::Function(value)
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn map(value: MapRef) -> Self {
        Self::Map(value)
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn set(value: SetRef) -> Self {
        Self::Set(value)
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn proxy(value: ProxyRef) -> Self {
        Self::Proxy(value)
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn bigint(value: BigIntRef) -> Self {
        Self::BigInt(value)
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn is_primitive(&self) -> bool {
        matches!(
            self,
            Self::Number(_) | Self::Boolean(_) | Self::Null | Self::Undefined | Self::DebugPoison
        )
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn is_undefined(&self) -> bool {
        matches!(self, Self::Undefined)
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn is_null(&self) -> bool {
        matches!(self, Self::Null)
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn is_nullish(&self) -> bool {
        matches!(self, Self::Null | Self::Undefined)
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn is_debug_poison(&self) -> bool {
        matches!(self, Self::DebugPoison)
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn is_number(&self) -> bool {
        matches!(self, Self::Number(_))
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn is_boolean(&self) -> bool {
        matches!(self, Self::Boolean(_))
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn heap_kind(&self) -> Option<HeapKind> {
        match self {
            Self::String(_) => Some(HeapKind::String),
            Self::Object(_) => Some(HeapKind::Object),
            Self::Array(_) => Some(HeapKind::Array),
            Self::Function(_) => Some(HeapKind::Function),
            Self::Map(_) => Some(HeapKind::Map),
            Self::Set(_) => Some(HeapKind::Set),
            Self::Proxy(_) => Some(HeapKind::Proxy),
            Self::BigInt(_) => Some(HeapKind::BigInt),
            _ => None,
        }
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn as_number(&self) -> Option<f64> {
        match self {
            Self::Number(n) => Some(*n),
            _ => None,
        }
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn as_number_pinned(&self, _off: DoubleOffset) -> Option<f64> {
        self.as_number()
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn as_boolean(&self) -> Option<bool> {
        match self {
            Self::Boolean(b) => Some(*b),
            _ => None,
        }
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn as_js_string(&self) -> Option<&JsString> {
        match self {
            Self::String(s) => Some(s),
            _ => None,
        }
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn as_js_string_mut(&mut self) -> Option<&mut JsString> {
        match self {
            Self::String(s) => Some(s),
            _ => None,
        }
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn as_object(&self) -> Option<&ObjectRef> {
        match self {
            Self::Object(o) => Some(o),
            _ => None,
        }
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn as_array(&self) -> Option<&ArrayRef> {
        match self {
            Self::Array(a) => Some(a),
            _ => None,
        }
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn as_function(&self) -> Option<&Function> {
        match self {
            Self::Function(f) => Some(f),
            _ => None,
        }
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn as_map(&self) -> Option<&MapRef> {
        match self {
            Self::Map(m) => Some(m),
            _ => None,
        }
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn as_set(&self) -> Option<&SetRef> {
        match self {
            Self::Set(s) => Some(s),
            _ => None,
        }
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn as_proxy(&self) -> Option<&ProxyRef> {
        match self {
            Self::Proxy(p) => Some(p),
            _ => None,
        }
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn as_bigint(&self) -> Option<&BigIntRef> {
        match self {
            Self::BigInt(b) => Some(b),
            _ => None,
        }
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn overwrite_if_number(&mut self, value: f64) -> bool {
        if let Self::Number(slot) = self {
            *slot = canonicalize_f64(value);
            true
        } else {
            false
        }
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn add_if_number(&mut self, delta: f64) -> bool {
        if let Self::Number(slot) = self {
            *slot = canonicalize_f64(*slot + delta);
            true
        } else {
            false
        }
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn overwrite_if_boolean(&mut self, value: bool) -> bool {
        if let Self::Boolean(slot) = self {
            *slot = value;
            true
        } else {
            false
        }
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn into_string(self) -> Option<JsString> {
        match self {
            Self::String(s) => Some(s),
            _ => None,
        }
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn into_object(self) -> Option<ObjectRef> {
        match self {
            Self::Object(o) => Some(o),
            _ => None,
        }
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn into_array(self) -> Option<ArrayRef> {
        match self {
            Self::Array(a) => Some(a),
            _ => None,
        }
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn into_function(self) -> Option<Function> {
        match self {
            Self::Function(f) => Some(f),
            _ => None,
        }
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn into_map(self) -> Option<MapRef> {
        match self {
            Self::Map(m) => Some(m),
            _ => None,
        }
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn into_set(self) -> Option<SetRef> {
        match self {
            Self::Set(s) => Some(s),
            _ => None,
        }
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn into_proxy(self) -> Option<ProxyRef> {
        match self {
            Self::Proxy(p) => Some(p),
            _ => None,
        }
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn into_bigint(self) -> Option<BigIntRef> {
        match self {
            Self::BigInt(b) => Some(b),
            _ => None,
        }
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn view(&self) -> ValueView<'_> {
        match self {
            Self::Number(n) => ValueView::Number(*n),
            Self::Boolean(b) => ValueView::Boolean(*b),
            Self::Null => ValueView::Null,
            Self::Undefined => ValueView::Undefined,
            Self::DebugPoison => {
                unreachable!("debug poison sentinel must never be observed as a JS value")
            }
            Self::String(s) => ValueView::String(s),
            Self::Object(o) => ValueView::Object(o),
            Self::Array(a) => ValueView::Array(a),
            Self::Function(f) => ValueView::Function(f),
            Self::Map(m) => ValueView::Map(m),
            Self::Set(s) => ValueView::Set(s),
            Self::Proxy(p) => ValueView::Proxy(p),
            Self::BigInt(b) => ValueView::BigInt(b),
        }
    }

    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn into_owned(self) -> ValueOwned {
        match self {
            Self::Number(n) => ValueOwned::Number(n),
            Self::Boolean(b) => ValueOwned::Boolean(b),
            Self::Null => ValueOwned::Null,
            Self::Undefined => ValueOwned::Undefined,
            Self::DebugPoison => {
                unreachable!("debug poison sentinel must never be observed as a JS value")
            }
            Self::String(s) => ValueOwned::String(s),
            Self::Object(o) => ValueOwned::Object(o),
            Self::Array(a) => ValueOwned::Array(a),
            Self::Function(f) => ValueOwned::Function(f),
            Self::Map(m) => ValueOwned::Map(m),
            Self::Set(s) => ValueOwned::Set(s),
            Self::Proxy(p) => ValueOwned::Proxy(p),
            Self::BigInt(b) => ValueOwned::BigInt(b),
        }
    }

    #[inline]
    pub(crate) fn strict_eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Number(left), Self::Number(right)) => left == right,
            (Self::BigInt(left), Self::BigInt(right)) => left == right,
            (Self::String(left), Self::String(right)) => left == right,
            (Self::Boolean(left), Self::Boolean(right)) => left == right,
            (Self::Null, Self::Null)
            | (Self::Undefined, Self::Undefined)
            | (Self::DebugPoison, Self::DebugPoison) => true,
            (Self::Function(left), Self::Function(right)) => left == right,
            (Self::Array(left), Self::Array(right)) => left.ptr_eq(right),
            (Self::Object(left), Self::Object(right)) => left.ptr_eq(right),
            (Self::Proxy(left), Self::Proxy(right)) => left.ptr_eq(right),
            (Self::Map(left), Self::Map(right)) => left.ptr_eq(right),
            (Self::Set(left), Self::Set(right)) => left.ptr_eq(right),
            _ => false,
        }
    }

    #[inline]
    pub(crate) fn same_value(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Number(left), Self::Number(right)) => {
                (left.is_nan() && right.is_nan()) || left.to_bits() == right.to_bits()
            }
            _ => self.strict_eq(other),
        }
    }

    #[inline]
    pub(crate) fn same_value_zero(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Number(left), Self::Number(right)) => {
                (left.is_nan() && right.is_nan()) || left == right
            }
            _ => self.strict_eq(other),
        }
    }
}
