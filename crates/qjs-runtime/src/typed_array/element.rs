use num_bigint::BigInt;

use crate::{
    NativeFunction, ObjectRef, RuntimeError, Value, array_buffer, bigint,
    object::PropertyDescriptor, to_number_with_env,
};

use super::{
    bytes_per_element, bytes_per_element_shift, clamp_uint8, is_big_int_kind, modulo_integer,
    signed_integer, typed_array_byte_offset, typed_array_kind, typed_array_length,
    typed_array_length_for_buffer_byte_length,
};

/// Coerces an arbitrary value to the canonical element value for `native`,
/// applying the per-type numeric conversion (wrapping for integers, clamping
/// for `Uint8Clamped`, BigInt wrapping for the 64-bit kinds). The stored value
/// is always a `Number` (or `BigInt` for BigInt arrays).
pub(crate) fn coerce_element(
    native: NativeFunction,
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    if is_big_int_kind(native) {
        return coerce_big_int_element(native, value, env);
    }

    let number = to_number_with_env(value, env)?;
    Ok(coerce_number_element(native, number))
}

fn coerce_number_element(native: NativeFunction, number: f64) -> Value {
    Value::number(
        coerce_number_for_storage(native, number).expect("non-bigint typed array native expected"),
    )
}

/// Applies the exact Number TypedArray storage conversion without consulting a
/// JavaScript environment. Dense numeric loops only admit Number registers, so
/// this is both the conversion guard and the converted value that subsequent
/// same-iteration loads must observe.
fn coerce_number_for_storage(native: NativeFunction, number: f64) -> Option<f64> {
    Some(match native {
        NativeFunction::Uint8Array => modulo_integer(number, 256.0),
        NativeFunction::Int8Array => signed_integer(number, 8),
        NativeFunction::Uint8ClampedArray => clamp_uint8(number),
        NativeFunction::Uint16Array => modulo_integer(number, 65_536.0),
        NativeFunction::Int16Array => signed_integer(number, 16),
        NativeFunction::Uint32Array => modulo_integer(number, 4_294_967_296.0),
        NativeFunction::Int32Array => signed_integer(number, 32),
        NativeFunction::Float32Array => f32_round(number),
        NativeFunction::Float64Array => number,
        _ => return None,
    })
}

fn coerce_big_int_element(
    native: NativeFunction,
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let big = bigint::to_bigint(value, env)?;
    Ok(Value::bigint(wrap_big_int(native, big)))
}

fn wrap_big_int(native: NativeFunction, value: BigInt) -> BigInt {
    let modulo = BigInt::from(1u64) << 64;
    let mut wrapped = ((value % &modulo) + &modulo) % &modulo;
    if matches!(native, NativeFunction::BigInt64Array) {
        let sign = BigInt::from(1u64) << 63;
        if wrapped >= sign {
            wrapped -= &modulo;
        }
    }
    wrapped
}

/// Rounds a number to `f32` precision then back to `f64`, matching the storage
/// semantics of `Float32Array`.
fn f32_round(number: f64) -> f64 {
    f64::from(number as f32)
}

/// The neutral element for `native` (zero, BigInt zero for the 64-bit kinds).
pub(crate) fn zero_value(native: NativeFunction) -> Value {
    if is_big_int_kind(native) {
        Value::bigint(BigInt::from(0))
    } else {
        Value::number(0.0)
    }
}

// --- byte <-> element encoding ----------------------------------------------

#[inline]
pub(crate) fn read_element(native: NativeFunction, bytes: &[u8], byte_index: usize) -> Value {
    let element = bytes_per_element(native);
    let slice = bytes.get(byte_index..byte_index + element);
    let Some(slice) = slice else {
        return zero_value(native);
    };
    match native {
        NativeFunction::Uint8Array | NativeFunction::Uint8ClampedArray => {
            Value::number(slice[0] as f64)
        }
        NativeFunction::Int8Array => Value::number(slice[0] as i8 as f64),
        NativeFunction::Uint16Array => {
            Value::number(u16::from_le_bytes([slice[0], slice[1]]) as f64)
        }
        NativeFunction::Int16Array => {
            Value::number(i16::from_le_bytes([slice[0], slice[1]]) as f64)
        }
        NativeFunction::Uint32Array => {
            Value::number(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]) as f64)
        }
        NativeFunction::Int32Array => {
            Value::number(i32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]) as f64)
        }
        NativeFunction::Float32Array => Value::number(f64::from(f32::from_le_bytes([
            slice[0], slice[1], slice[2], slice[3],
        ]))),
        NativeFunction::Float64Array => {
            let mut buf = [0u8; 8];
            buf.copy_from_slice(slice);
            Value::number(f64::from_le_bytes(buf))
        }
        NativeFunction::BigInt64Array | NativeFunction::BigUint64Array => {
            read_bigint_element_cold(native, slice)
        }
        _ => zero_value(native),
    }
}

#[cold]
#[inline(never)]
fn read_bigint_element_cold(native: NativeFunction, slice: &[u8]) -> Value {
    let mut buf = [0u8; 8];
    buf.copy_from_slice(slice);
    match native {
        NativeFunction::BigInt64Array => Value::bigint(BigInt::from(i64::from_le_bytes(buf))),
        NativeFunction::BigUint64Array => Value::bigint(BigInt::from(u64::from_le_bytes(buf))),
        _ => zero_value(native),
    }
}

pub(crate) fn write_element(
    native: NativeFunction,
    bytes: &mut [u8],
    byte_index: usize,
    value: &Value,
) {
    let element = bytes_per_element(native);
    if byte_index + element > bytes.len() {
        return;
    }
    match native {
        NativeFunction::Uint8Array | NativeFunction::Uint8ClampedArray => {
            bytes[byte_index] = number_of(value) as u8;
        }
        NativeFunction::Int8Array => {
            bytes[byte_index] = (number_of(value) as i64 as i8) as u8;
        }
        NativeFunction::Uint16Array => bytes[byte_index..byte_index + element]
            .copy_from_slice(&(number_of(value) as i64 as u16).to_le_bytes()),
        NativeFunction::Int16Array => bytes[byte_index..byte_index + element]
            .copy_from_slice(&(number_of(value) as i64 as i16).to_le_bytes()),
        NativeFunction::Uint32Array => bytes[byte_index..byte_index + element]
            .copy_from_slice(&(number_of(value) as i64 as u32).to_le_bytes()),
        NativeFunction::Int32Array => bytes[byte_index..byte_index + element]
            .copy_from_slice(&(number_of(value) as i64 as i32).to_le_bytes()),
        NativeFunction::Float32Array => bytes[byte_index..byte_index + element]
            .copy_from_slice(&(number_of(value) as f32).to_le_bytes()),
        NativeFunction::Float64Array => {
            bytes[byte_index..byte_index + element].copy_from_slice(&number_of(value).to_le_bytes())
        }
        NativeFunction::BigInt64Array => bytes[byte_index..byte_index + element]
            .copy_from_slice(&big_int_of(value).to_le_bytes()),
        NativeFunction::BigUint64Array => bytes[byte_index..byte_index + element]
            .copy_from_slice(&(big_int_of(value) as u64).to_le_bytes()),
        _ => {}
    }
}

fn number_of(value: &Value) -> f64 {
    match value.view() {
        crate::ValueView::Number(number) => number,
        _ => 0.0,
    }
}

fn big_int_of(value: &Value) -> i64 {
    use num_traits::ToPrimitive;
    match value.view() {
        crate::ValueView::BigInt(big) => {
            // Take the low 64 bits.
            let modulo = BigInt::from(1u128 << 64);
            let wrapped = ((big.as_ref() % &modulo) + &modulo) % &modulo;
            wrapped.to_u64().map(|value| value as i64).unwrap_or(0)
        }
        _ => 0,
    }
}

/// Whether `key` is a CanonicalNumericIndexString: the string form of a Number
/// such that `String(ToNumber(key)) === key`. These are the keys that a typed
/// array treats as integer-indexed exotic slots (so writes to them never create
/// ordinary properties), e.g. `"0"`, `"-0"`, `"1.5"`, `"Infinity"`, `"NaN"`.
/// Returns the numeric value when `key` is canonical.
pub(crate) fn canonical_numeric_index(key: &str) -> Option<f64> {
    if key == "-0" {
        return Some(-0.0);
    }
    let number: f64 = key.parse().ok()?;
    // Reparse round-trips through Rust formatting which differs from JS for some
    // inputs; require the JS-style string form to match exactly.
    if crate::number::number_to_js_string(number) == key {
        Some(number)
    } else {
        None
    }
}

/// Result of attempting a typed-array integer-indexed write
/// (IntegerIndexedElementSet, ES2024 10.4.5.16).
pub(crate) enum IndexedWrite {
    /// `key` was a canonical numeric index; the write was fully handled here
    /// (value coerced and, when in range with an attached mutable buffer,
    /// stored). Immutable storage reports `false` before coercion. The ordinary
    /// property path must not run.
    Handled(bool),
    /// `key` is not a canonical numeric index; the caller should fall back to
    /// the ordinary property-set path.
    NotIndexed,
}

/// Result of attempting a receiver-side typed-array indexed data definition.
pub(crate) enum IndexedDefine {
    /// `key` was a canonical numeric index and the define operation succeeded.
    Defined,
    /// `key` was a canonical numeric index but cannot be defined on this view.
    Rejected,
    /// `key` is not a canonical numeric index; use ordinary property definition.
    NotIndexed,
}

/// Result of attempting a typed-array integer-indexed delete operation.
pub(crate) enum IndexedDelete {
    /// `key` was a canonical numeric index and the delete result was handled.
    Handled(bool),
    /// `key` is not a canonical numeric index.
    NotIndexed,
}

/// Result of resolving a typed-array integer-indexed read/existence query.
pub(crate) enum IndexedRead {
    /// `key` was a canonical numeric index and the element exists.
    Present(Box<Value>),
    /// `key` was a canonical numeric index but not a valid element index.
    Missing,
    /// `key` is not a canonical numeric index; use ordinary property lookup.
    NotIndexed,
}

pub(crate) fn indexed_element_value(object: &ObjectRef, key: &str) -> IndexedRead {
    let Some(number) = canonical_numeric_index(key) else {
        return IndexedRead::NotIndexed;
    };
    let Some(index) = valid_integer_index(object, number) else {
        return IndexedRead::Missing;
    };
    IndexedRead::Present(Box::new(get_view_element(object, index)))
}

/// Direct numeric TypedArray storage write without libm `fmod` on in-range
/// finite values (`|number| < 2^52`) and without intermediate `Value` boxing.
/// Preserves exact ECMA-262 wrapping/clamping/rounding for all 9 numeric kinds,
/// including `NaN`, `±Infinity`, negative numbers, and `|number| >= 2^52`.
#[inline]
fn write_coerced_number_element(
    native: NativeFunction,
    bytes: &mut [u8],
    byte_index: usize,
    number: f64,
) {
    const EXACT_INT_BOUND: f64 = 4_503_599_627_370_496.0; // 2^52
    #[cold]
    #[inline(never)]
    fn modulo_integer_i64_cold(number: f64, modulo: f64) -> i64 {
        modulo_integer(number, modulo) as i64
    }
    #[inline(always)]
    fn to_int64_mod(number: f64, modulo: f64) -> i64 {
        if number.abs() < EXACT_INT_BOUND {
            number as i64
        } else {
            modulo_integer_i64_cold(number, modulo)
        }
    }
    match native {
        NativeFunction::Uint8Array => {
            if let Some(slot) = bytes.get_mut(byte_index) {
                *slot = to_int64_mod(number, 256.0) as u8;
            }
        }
        NativeFunction::Int8Array => {
            if let Some(slot) = bytes.get_mut(byte_index) {
                *slot = (to_int64_mod(number, 256.0) as i8) as u8;
            }
        }
        NativeFunction::Uint8ClampedArray => {
            if let Some(slot) = bytes.get_mut(byte_index) {
                *slot = clamp_uint8(number) as u8;
            }
        }
        NativeFunction::Uint16Array => {
            if let Some(slice) = bytes.get_mut(byte_index..byte_index + 2) {
                slice.copy_from_slice(&(to_int64_mod(number, 65_536.0) as u16).to_le_bytes());
            }
        }
        NativeFunction::Int16Array => {
            if let Some(slice) = bytes.get_mut(byte_index..byte_index + 2) {
                slice.copy_from_slice(&(to_int64_mod(number, 65_536.0) as i16).to_le_bytes());
            }
        }
        NativeFunction::Uint32Array => {
            if let Some(slice) = bytes.get_mut(byte_index..byte_index + 4) {
                slice
                    .copy_from_slice(&(to_int64_mod(number, 4_294_967_296.0) as u32).to_le_bytes());
            }
        }
        NativeFunction::Int32Array => {
            if let Some(slice) = bytes.get_mut(byte_index..byte_index + 4) {
                slice
                    .copy_from_slice(&(to_int64_mod(number, 4_294_967_296.0) as i32).to_le_bytes());
            }
        }
        NativeFunction::Float32Array => {
            if let Some(slice) = bytes.get_mut(byte_index..byte_index + 4) {
                slice.copy_from_slice(&(number as f32).to_le_bytes());
            }
        }
        NativeFunction::Float64Array => {
            if let Some(slice) = bytes.get_mut(byte_index..byte_index + 8) {
                slice.copy_from_slice(&number.to_le_bytes());
            }
        }
        _ => {}
    }
}

/// IntegerIndexedElementGet by a `usize` index, skipping the string round-trip
/// of `canonical_numeric_index` and resolving slots + buffer in a single borrow
/// with zero `Rc` clones. A typed array's integer index is owned by the exotic
/// `[[Get]]`, so an out-of-range or detached read yields `undefined` (never a
/// prototype lookup). Used by the VM's integer-index fast path.
pub(crate) fn integer_indexed_value(object: &ObjectRef, index: usize) -> Value {
    get_view_element(object, index)
}

/// Performs the integer-indexed write for `key = value` on a branded typed
/// array. Coercion of `value` always runs first (its observable side effects
/// must happen even for out-of-range or detached writes). When `key` names a
/// canonical numeric index, the write is handled here: stored into the backing
/// buffer and materialized property when the index is in range and the buffer
/// is attached, and silently dropped otherwise.
pub(crate) fn set_indexed_element(
    object: &ObjectRef,
    key: &str,
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<IndexedWrite, RuntimeError> {
    let Some(number) = canonical_numeric_index(key) else {
        return Ok(IndexedWrite::NotIndexed);
    };

    // Immutable ArrayBuffer integer-indexed [[Set]] rejects every canonical
    // numeric key before ToNumber/ToBigInt. Non-canonical keys remain ordinary
    // object properties and therefore do not take this branch.
    if super::typed_array_buffer(object).is_some_and(|buffer| array_buffer::is_immutable(&buffer)) {
        return Ok(IndexedWrite::Handled(false));
    }

    let native = typed_array_kind(object);
    // ToNumber/ToBigInt side effects run regardless of whether the slot is in
    // range; a coercion that throws propagates.
    let coerced = coerce_element(native, value, env)?;

    // Out-of-range, fractional, negative-zero, or non-integer indices, and
    // writes through a detached buffer, are all dropped without creating a
    // property — but only after the coercion above has run.
    if super::typed_array_buffer_detached(object) {
        return Ok(IndexedWrite::Handled(true));
    }
    let Some(index) = valid_integer_index(object, number) else {
        return Ok(IndexedWrite::Handled(true));
    };

    set_view_element(object, index, coerced);
    Ok(IndexedWrite::Handled(true))
}

/// IntegerIndexedElementSet by a `usize` index, skipping the string round-trip
/// and canonical numeric index parse when the VM has already classified a
/// numeric property key. Coercion still runs before detached/out-of-bounds
/// checks so observable `valueOf` effects match the generic path.
pub(crate) fn set_integer_indexed_element(
    object: &ObjectRef,
    index: usize,
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<bool, RuntimeError> {
    if super::typed_array_buffer(object).is_some_and(|buffer| array_buffer::is_immutable(&buffer)) {
        return Ok(false);
    }
    let native = typed_array_kind(object);
    let coerced = coerce_element(native, value, env)?;
    if super::typed_array_buffer_detached(object) || index >= typed_array_length(object) {
        return Ok(true);
    }
    set_view_element(object, index, coerced);
    Ok(true)
}

/// Attempts IntegerIndexedElementSet for primitive values that need no
/// environment-backed coercion. `None` means the caller must use the generic
/// path so objects and cross-kind BigInt/Number errors keep their observable
/// conversion behavior; `Some(false)` is an immutable-storage rejection.
///
/// Resolves `TypedArraySlots` once with zero `Rc<ObjectRef>` buffer clones and
/// borrows the backing buffer once.
pub(crate) fn try_set_integer_indexed_primitive_element(
    object: &ObjectRef,
    index: usize,
    value: &Value,
) -> Option<bool> {
    let slots = object.typed_array_slots()?;
    let buffer = slots.buffer_ref();
    let native = slots.kind;
    if is_big_int_kind(native) {
        return try_set_integer_indexed_bigint_primitive(slots, index, value);
    }
    let number = match value.view() {
        crate::ValueView::Number(number) => number,
        crate::ValueView::Boolean(b) => f64::from(b),
        crate::ValueView::Null => 0.0,
        crate::ValueView::Undefined => f64::NAN,
        crate::ValueView::String(text) => parse_string_primitive_number_cold(text)?,
        _ => {
            return array_buffer::is_immutable(buffer).then_some(false);
        }
    };
    let shift = bytes_per_element_shift(native);
    let written = buffer.with_attached_mutable_buffer_bytes(|bytes| {
        if index < slots.effective_length(bytes.len(), shift) {
            let byte_index = slots.byte_offset + (index << shift);
            write_coerced_number_element(native, bytes, byte_index, number);
        }
    });
    Some(written)
}

#[cold]
#[inline(never)]
fn parse_string_primitive_number_cold(text: &crate::JsString) -> Option<f64> {
    crate::js_string_to_number(text).ok()
}

#[cold]
#[inline(never)]
fn try_set_integer_indexed_bigint_primitive(
    slots: &super::TypedArraySlots,
    index: usize,
    value: &Value,
) -> Option<bool> {
    let buffer = slots.buffer_ref();
    let crate::ValueView::BigInt(big) = value.view() else {
        return array_buffer::is_immutable(buffer).then_some(false);
    };
    let native = slots.kind;
    let coerced = Value::bigint(wrap_big_int(native, big.as_ref().clone()));
    let shift = bytes_per_element_shift(native);
    let written = buffer.with_attached_mutable_buffer_bytes(|bytes| {
        if index < slots.effective_length(bytes.len(), shift) {
            let byte_index = slots.byte_offset + (index << shift);
            write_element(native, bytes, byte_index, &coerced);
        }
    });
    Some(written)
}

/// Defines the value descriptor used by OrdinarySet when a typed array is the
/// receiver rather than the original target. This follows the typed-array
/// [[DefineOwnProperty]] path, so invalid indices reject without running value
/// coercion.
pub(crate) fn define_indexed_element_value(
    object: &ObjectRef,
    key: &str,
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<IndexedDefine, RuntimeError> {
    let Some(number) = canonical_numeric_index(key) else {
        return Ok(IndexedDefine::NotIndexed);
    };
    if super::typed_array_buffer(object).is_some_and(|buffer| array_buffer::is_immutable(&buffer)) {
        return Ok(IndexedDefine::Rejected);
    }
    let Some(index) = valid_integer_index(object, number) else {
        return Ok(IndexedDefine::Rejected);
    };

    let native = typed_array_kind(object);
    let coerced = coerce_element(native, value, env)?;
    set_view_element(object, index, coerced);
    Ok(IndexedDefine::Defined)
}

/// Implements the integer-indexed branch of TypedArray [[DefineOwnProperty]].
pub(crate) fn define_indexed_property_descriptor(
    object: &ObjectRef,
    key: &str,
    descriptor: &PropertyDescriptor,
    env: &mut crate::context::Context<'_>,
) -> Result<IndexedDefine, RuntimeError> {
    let Some(number) = canonical_numeric_index(key) else {
        return Ok(IndexedDefine::NotIndexed);
    };
    let Some(index) = valid_integer_index(object, number) else {
        return Ok(IndexedDefine::Rejected);
    };
    if super::typed_array_buffer(object).is_some_and(|buffer| array_buffer::is_immutable(&buffer)) {
        if descriptor.is_accessor_descriptor()
            || descriptor.configurable_field() == Some(true)
            || descriptor.enumerable_field() == Some(false)
            || descriptor.writable_field() == Some(true)
            || descriptor
                .value_field()
                .is_some_and(|value| !value.same_value(&get_view_element(object, index)))
        {
            return Ok(IndexedDefine::Rejected);
        }
        return Ok(IndexedDefine::Defined);
    }
    if descriptor.is_accessor_descriptor()
        || descriptor.configurable_field() == Some(false)
        || descriptor.enumerable_field() == Some(false)
        || descriptor.writable_field() == Some(false)
    {
        return Ok(IndexedDefine::Rejected);
    }
    if let Some(value) = descriptor.value_field() {
        let IndexedWrite::Handled(written) = set_indexed_element(object, key, value.clone(), env)?
        else {
            unreachable!("canonical numeric index must be handled by typed-array setter");
        };
        if !written {
            return Ok(IndexedDefine::Rejected);
        }
    }
    Ok(IndexedDefine::Defined)
}

/// Implements the integer-indexed branch of TypedArray [[Delete]].
pub(crate) fn delete_indexed_element(object: &ObjectRef, key: &str) -> IndexedDelete {
    let Some(number) = canonical_numeric_index(key) else {
        return IndexedDelete::NotIndexed;
    };
    IndexedDelete::Handled(valid_integer_index(object, number).is_none())
}

/// For the typed-array `[[Set]]` with a receiver: `Some(true)` if `key` is a
/// CanonicalNumericIndexString that is a valid integer index of `object`,
/// `Some(false)` if it is canonical but invalid (out of range, fractional,
/// negative, or detached), and `None` if `key` is not a canonical numeric
/// index. Per IntegerIndexedExoticObject `[[Set]]`, a canonical-but-invalid
/// index returns `true` without writing or consulting the prototype/receiver.
pub(crate) fn canonical_index_is_valid(object: &ObjectRef, key: &str) -> Option<bool> {
    let number = canonical_numeric_index(key)?;
    Some(valid_integer_index(object, number).is_some())
}

fn valid_integer_index(object: &ObjectRef, number: f64) -> Option<usize> {
    if super::typed_array_buffer_detached(object)
        || !number.is_finite()
        || number.fract() != 0.0
        || number.is_sign_negative()
    {
        return None;
    }
    let index = number as usize;
    (index < typed_array_length(object)).then_some(index)
}

// --- view-level element access ----------------------------------------------

/// Reads element `index` of a branded typed-array view from its backing buffer,
/// implementing IntegerIndexedElementGet: a detached buffer or an index outside
/// the view's current bounds (e.g. after a resizable buffer shrank mid-loop)
/// yields `undefined`, not the neutral element. Callers that need the neutral
/// element for a valid index never hit these branches: the indexed-read path
/// and `at` resolve the bounds first.
pub(crate) fn get_view_element(object: &ObjectRef, index: usize) -> Value {
    let Some(slots) = object.typed_array_slots() else {
        return Value::undefined();
    };
    let native = slots.kind;
    let shift = bytes_per_element_shift(native);
    slots
        .buffer_ref()
        .with_attached_buffer_bytes(|bytes| {
            if index >= slots.effective_length(bytes.len(), shift) {
                return Value::undefined();
            }
            let byte_index = slots.byte_offset + (index << shift);
            read_element(native, bytes, byte_index)
        })
        .unwrap_or_else(Value::undefined)
}

/// Reads `count` elements of a branded typed-array view starting at `start`,
/// decoding the backing-buffer bytes exactly once. Returns neutral elements for
/// a detached or buffer-less view. This is the bulk counterpart to
/// [`get_view_element`]: a `(0..length).map(get_view_element)` snapshot would
/// re-decode the whole byte string per element (O(n^2)); this stays O(n).
pub(crate) fn read_view_elements(object: &ObjectRef, start: usize, count: usize) -> Vec<Value> {
    let native = typed_array_kind(object);
    let buffer =
        super::typed_array_buffer(object).filter(|buffer| !array_buffer::is_detached(buffer));
    let Some(buffer) = buffer else {
        return std::iter::repeat_n(zero_value(native), count).collect();
    };
    let element = bytes_per_element(native);
    let base = typed_array_byte_offset(object);
    array_buffer::with_buffer_bytes(&buffer, |bytes| {
        let length = typed_array_length_for_buffer_byte_length(object, bytes.len());
        (0..count)
            .map(|offset| {
                let index = start + offset;
                if index < length {
                    read_element(native, bytes, base + index * element)
                } else {
                    zero_value(native)
                }
            })
            .collect()
    })
}

/// Writes the already-coerced `values` into the contiguous element range
/// starting at `start`, persisting the backing buffer. Coercion must happen
/// first via [`coerce_element`]. Used by the write/order-family methods.
///
/// The backing-buffer bytes are decoded once, mutated in place, and re-encoded
/// once. This keeps fill/set/copyWithin/sort/reverse at O(n) total instead of
/// O(n) per element (the byte buffer is a string slot, so a per-element
/// read-modify-write round trip would be O(n^2)).
pub(crate) fn set_view_elements<I>(object: &ObjectRef, start: usize, values: I)
where
    I: IntoIterator<Item = Value>,
{
    let native = typed_array_kind(object);
    let element = bytes_per_element(native);
    let base = typed_array_byte_offset(object);
    let length = typed_array_length(object);

    let buffer =
        super::typed_array_buffer(object).filter(|buffer| !array_buffer::is_detached(buffer));

    match buffer {
        Some(buffer) => {
            let mut bytes = array_buffer::buffer_bytes(&buffer);
            for (offset, value) in values.into_iter().enumerate() {
                let index = start + offset;
                if index >= length {
                    continue;
                }
                write_element(native, &mut bytes, base + index * element, &value);
            }
            array_buffer::set_buffer_bytes(&buffer, bytes);
        }
        None => {
            // Detached or buffer-less: consume the iterator so callers keep the
            // same eager behavior, but do not create ordinary index properties.
            for _ in values {}
        }
    }
}

fn set_view_element(object: &ObjectRef, index: usize, value: Value) {
    let Some(slots) = object.typed_array_slots() else {
        return;
    };
    let native = slots.kind;
    let shift = bytes_per_element_shift(native);
    let _ = slots
        .buffer_ref()
        .with_attached_mutable_buffer_bytes(|bytes| {
            if index < slots.effective_length(bytes.len(), shift) {
                let byte_index = slots.byte_offset + (index << shift);
                write_element(native, bytes, byte_index, &value);
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fast_numeric_typed_array_write_matches_reference_coercion_for_all_edge_values() {
        let kinds = [
            NativeFunction::Uint8Array,
            NativeFunction::Int8Array,
            NativeFunction::Uint8ClampedArray,
            NativeFunction::Uint16Array,
            NativeFunction::Int16Array,
            NativeFunction::Uint32Array,
            NativeFunction::Int32Array,
            NativeFunction::Float32Array,
            NativeFunction::Float64Array,
        ];
        let values = [
            0.0,
            -0.0,
            0.4,
            0.5,
            1.5,
            2.5,
            254.5,
            255.5,
            -0.5,
            -1.0,
            -1.9,
            -128.0,
            -129.0,
            127.0,
            128.0,
            255.0,
            256.0,
            -32_768.0,
            32_767.0,
            65_535.0,
            65_536.0,
            -2_147_483_648.0,
            2_147_483_647.0,
            2_147_483_648.0,
            4_294_967_295.0,
            4_294_967_296.0,
            -4_294_967_296.0,
            4_503_599_627_370_495.0,
            4_503_599_627_370_496.0,
            -4_503_599_627_370_496.0,
            9_007_199_254_740_991.0,
            1e20,
            -1e20,
            f64::NAN,
            f64::INFINITY,
            f64::NEG_INFINITY,
        ];
        for native in kinds {
            for &num in &values {
                let mut ref_bytes = [0xAA_u8; 8];
                let mut fast_bytes = [0xAA_u8; 8];
                let coerced = coerce_number_element(native, num);
                write_element(native, &mut ref_bytes, 0, &coerced);
                write_coerced_number_element(native, &mut fast_bytes, 0, num);
                if num.is_nan()
                    && matches!(
                        native,
                        NativeFunction::Float32Array | NativeFunction::Float64Array
                    )
                {
                    let r = read_element(native, &ref_bytes, 0).as_number().unwrap();
                    let f = read_element(native, &fast_bytes, 0).as_number().unwrap();
                    assert!(r.is_nan() && f.is_nan(), "{native:?} NaN mismatch");
                } else {
                    assert_eq!(fast_bytes, ref_bytes, "mismatch for {native:?} value={num}");
                }
            }
        }
    }

    #[test]
    fn single_borrow_typed_array_read_write_preserves_resizable_immutable_oob_and_valueof_semantics()
     {
        assert_eq!(
            crate::eval(
                r#"
                // 1. All 11 kinds round-trip through VM computed GetProp / SetProp
                const u8 = new Uint8Array(4); u8[0] = -1; u8[1] = 257;
                const i8 = new Int8Array(4); i8[0] = 128; i8[1] = -129;
                const u8c = new Uint8ClampedArray(4); u8c[0] = 2.5; u8c[1] = 3.5; u8c[2] = -5; u8c[3] = 300;
                const u16 = new Uint16Array(2); u16[0] = -1;
                const i16 = new Int16Array(2); i16[0] = 32768;
                const u32 = new Uint32Array(2); u32[0] = -1; u32[1] = 4294967297;
                const i32 = new Int32Array(2); i32[0] = 2147483648;
                const f32 = new Float32Array(2); f32[0] = 1.25;
                const f64 = new Float64Array(2); f64[0] = 3.5;
                const bi64 = new BigInt64Array(2); bi64[0] = -5n;
                const bu64 = new BigUint64Array(2); bu64[0] = -1n;

                // 2. Resizable ArrayBuffer: fixed-length view goes OOB on shrink and recovers on regrow;
                //    length-tracking view tracks buffer byte length dynamically.
                const rab = new ArrayBuffer(16, { maxByteLength: 32 });
                const fixed = new Uint32Array(rab, 4, 2);
                const track = new Uint32Array(rab, 4);
                fixed[0] = 11; fixed[1] = 22;
                rab.resize(8); // fixed (needs bytes 4..12) is now OOB; track has length 1
                const shrunk = [fixed[0], track[0], track[1]];
                fixed[0] = 99; // OOB write silently dropped
                rab.resize(16);
                const regrown = [fixed[0], fixed[1], track[2]];

                // 3. valueOf side effect shrinking buffer mid-write
                let sideRan = 0;
                const rab2 = new ArrayBuffer(16, { maxByteLength: 16 });
                const v2 = new Uint32Array(rab2);
                v2[2] = { valueOf() { sideRan++; rab2.resize(4); return 77; } };
                rab2.resize(16);
                const afterShrinkWrite = [sideRan, v2[2]];

                // 4. Immutable ArrayBuffer rejects strict write before coercion
                //    (both object valueOf path and primitive Number fast path)
                let immSide = 0;
                const imm = new ArrayBuffer(8).sliceToImmutable();
                const iv = new Uint8Array(imm);
                let immObjThrew = false;
                let immPrimThrew = false;
                try {
                    (function() {
                        'use strict';
                        iv[0] = { valueOf() { immSide++; return 1; } };
                    })();
                } catch (e) {
                    immObjThrew = e instanceof TypeError;
                }
                try {
                    (function() {
                        'use strict';
                        iv[0] = 42;
                    })();
                } catch (e) {
                    immPrimThrew = e instanceof TypeError;
                }

                // 5. Cross-kind BigInt into numeric TypedArray throws TypeError
                let biThrew = false;
                try { u32[0] = 1n; } catch (e) { biThrew = e instanceof TypeError; }

                [
                    u8[0], u8[1], i8[0], i8[1], u8c[0], u8c[1], u8c[2], u8c[3],
                    u16[0], i16[0], u32[0], u32[1], i32[0], f32[0], f64[0],
                    String(bi64[0]), String(bu64[0]),
                    ...shrunk, ...regrown, ...afterShrinkWrite,
                    immSide, immObjThrew, immPrimThrew, iv[0], biThrew, u32[99]
                ].join(",");
                "#
            ),
            Ok(Value::string(
                "255,1,-128,127,2,4,0,255,65535,-32768,4294967295,1,-2147483648,1.25,3.5,-5,18446744073709551615,,11,,11,0,0,1,0,0,true,true,0,true,"
                    .into()
            ))
        );
    }

    #[test]
    fn mid_write_coercion_detach_grow_and_detached_read_semantics() {
        assert_eq!(
            crate::eval(
                r#"
                // 1. valueOf detaches buffer mid-write via transfer(): coercion runs,
                //    write is dropped, transferred bytes stay untouched, and detached
                //    reads yield undefined without consulting prototype getters.
                let detachSide = 0;
                let protoGetterRan = 0;
                const ab = new ArrayBuffer(8);
                const ta = new Uint32Array(ab);
                ta[0] = 123;
                let transferred = null;
                ta[0] = {
                    valueOf() {
                        detachSide++;
                        transferred = ab.transfer();
                        return 999;
                    }
                };
                const transferredView = new Uint32Array(transferred);
                Object.defineProperty(Uint32Array.prototype, "0", {
                    configurable: true,
                    get() { protoGetterRan++; return 777; }
                });
                const detachedRead = ta[0];
                const detachedReadDyn = ta[0 | 0];
                delete Uint32Array.prototype["0"];

                // 2. toString grows a length-tracking buffer mid-write: index 2 starts
                //    OOB (length 1), toString grows buffer to 16 bytes, post-coercion
                //    effective_length allows the store to land at index 2.
                let growSide = 0;
                const rab = new ArrayBuffer(4, { maxByteLength: 16 });
                const tracking = new Uint32Array(rab);
                tracking[2] = {
                    valueOf: null,
                    toString() {
                        growSide++;
                        rab.resize(16);
                        return "456";
                    }
                };

                // 3. Primitive write into detached view is silently dropped (no throw in strict mode).
                (function() {
                    'use strict';
                    ta[0] = 55;
                })();

                [
                    detachSide,
                    transferredView[0],
                    detachedRead,
                    detachedReadDyn,
                    protoGetterRan,
                    growSide,
                    tracking.length,
                    tracking[2],
                ].join(",");
                "#
            ),
            Ok(Value::string("1,123,,,0,1,4,456".into()))
        );
    }
}
