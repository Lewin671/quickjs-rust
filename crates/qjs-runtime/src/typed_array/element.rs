use std::cell::Cell;

use num_bigint::BigInt;

use crate::value::{FIXED_BACKING_DETACHED, FIXED_BACKING_IMMUTABLE};
use crate::{
    NativeFunction, ObjectRef, RuntimeError, Value, array_buffer, bigint,
    object::PropertyDescriptor, to_number_with_env,
};

use super::{
    TypedArrayKind, TypedArraySlots, bytes_per_element, clamp_uint8, clamp_uint8_u8,
    is_big_int_kind, modulo_integer, signed_integer, typed_array_byte_offset, typed_array_kind,
    typed_array_length, typed_array_length_for_buffer_byte_length,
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

#[inline(always)]
fn to_i32_exact_or_mod(number: f64) -> i32 {
    crate::bytecode::to_int32_fast(number)
}

#[inline(always)]
fn to_u32_exact_or_mod(number: f64) -> u32 {
    crate::bytecode::to_int32_fast(number) as u32
}

#[inline(always)]
fn to_u16_exact_or_mod(number: f64) -> u16 {
    crate::bytecode::to_int32_fast(number) as u16
}

#[inline(always)]
fn to_i16_exact_or_mod(number: f64) -> i16 {
    crate::bytecode::to_int32_fast(number) as i16
}

#[inline(always)]
fn to_u8_exact_or_mod(number: f64) -> u8 {
    crate::bytecode::to_int32_fast(number) as u8
}

#[inline(always)]
fn to_i8_exact_or_mod(number: f64) -> i8 {
    crate::bytecode::to_int32_fast(number) as i8
}

/// Decodes one non-BigInt numeric element from a fixed-backing `Cell<u8>` slice.
/// Returns `None` for BigInt views or out-of-range offsets.
#[inline(always)]
fn read_fixed_numeric_cell(
    kind: TypedArrayKind,
    backing: &[Cell<u8>],
    base: usize,
    index: usize,
) -> Option<f64> {
    match kind {
        TypedArrayKind::Float64 => {
            let off = base + (index << 3);
            let [b0, b1, b2, b3, b4, b5, b6, b7] = backing.get(off..)?.first_chunk::<8>()?;
            Some(f64::from_le_bytes([
                b0.get(),
                b1.get(),
                b2.get(),
                b3.get(),
                b4.get(),
                b5.get(),
                b6.get(),
                b7.get(),
            ]))
        }
        TypedArrayKind::Int32 => {
            let off = base + (index << 2);
            let [b0, b1, b2, b3] = backing.get(off..)?.first_chunk::<4>()?;
            Some(f64::from(i32::from_le_bytes([
                b0.get(),
                b1.get(),
                b2.get(),
                b3.get(),
            ])))
        }
        TypedArrayKind::Uint32 => {
            let off = base + (index << 2);
            let [b0, b1, b2, b3] = backing.get(off..)?.first_chunk::<4>()?;
            Some(f64::from(u32::from_le_bytes([
                b0.get(),
                b1.get(),
                b2.get(),
                b3.get(),
            ])))
        }
        TypedArrayKind::Uint8 | TypedArrayKind::Uint8Clamped => {
            Some(f64::from(backing.get(base + index)?.get()))
        }
        TypedArrayKind::Float32 => {
            let off = base + (index << 2);
            let [b0, b1, b2, b3] = backing.get(off..)?.first_chunk::<4>()?;
            Some(f64::from(f32::from_le_bytes([
                b0.get(),
                b1.get(),
                b2.get(),
                b3.get(),
            ])))
        }
        TypedArrayKind::Uint16 => {
            let off = base + (index << 1);
            let [b0, b1] = backing.get(off..)?.first_chunk::<2>()?;
            Some(f64::from(u16::from_le_bytes([b0.get(), b1.get()])))
        }
        TypedArrayKind::Int16 => {
            let off = base + (index << 1);
            let [b0, b1] = backing.get(off..)?.first_chunk::<2>()?;
            Some(f64::from(i16::from_le_bytes([b0.get(), b1.get()])))
        }
        TypedArrayKind::Int8 => Some(f64::from(backing.get(base + index)?.get() as i8)),
        TypedArrayKind::BigInt64 | TypedArrayKind::BigUint64 => None,
    }
}

/// Decodes one of the 6 hot numeric TypedArray kinds (`Float64`, `Int32`,
/// `Uint32`, `Uint8`, `Uint8Clamped`, `Float32`) inline from a fixed-backing
/// `Cell<u8>` slice. Returns `None` for the remaining kinds (`Uint16`, `Int16`,
/// `Int8`, `BigInt64`, `BigUint64`) so callers keep hot VM functions compact.
#[inline(always)]
fn read_hot_numeric_cell(
    kind: TypedArrayKind,
    backing: &[Cell<u8>],
    base: usize,
    index: usize,
) -> Option<f64> {
    match kind {
        TypedArrayKind::Float64 => {
            let off = base + (index << 3);
            let [b0, b1, b2, b3, b4, b5, b6, b7] = backing.get(off..)?.first_chunk::<8>()?;
            Some(f64::from_le_bytes([
                b0.get(),
                b1.get(),
                b2.get(),
                b3.get(),
                b4.get(),
                b5.get(),
                b6.get(),
                b7.get(),
            ]))
        }
        TypedArrayKind::Int32 => {
            let off = base + (index << 2);
            let [b0, b1, b2, b3] = backing.get(off..)?.first_chunk::<4>()?;
            Some(f64::from(i32::from_le_bytes([
                b0.get(),
                b1.get(),
                b2.get(),
                b3.get(),
            ])))
        }
        TypedArrayKind::Uint32 => {
            let off = base + (index << 2);
            let [b0, b1, b2, b3] = backing.get(off..)?.first_chunk::<4>()?;
            Some(f64::from(u32::from_le_bytes([
                b0.get(),
                b1.get(),
                b2.get(),
                b3.get(),
            ])))
        }
        TypedArrayKind::Uint8 | TypedArrayKind::Uint8Clamped => {
            Some(f64::from(backing.get(base + index)?.get()))
        }
        TypedArrayKind::Float32 => {
            let off = base + (index << 2);
            let [b0, b1, b2, b3] = backing.get(off..)?.first_chunk::<4>()?;
            Some(f64::from(f32::from_le_bytes([
                b0.get(),
                b1.get(),
                b2.get(),
                b3.get(),
            ])))
        }
        _ => None,
    }
}

/// Compact inline TypedArray element read for VM computed/indexed reads
/// (`GetProp` / `GetPropIndex`), returning `None` if `object` is not a
/// TypedArray and `Some(value)` otherwise. Decodes the 6 hottest numeric kinds
/// inline from fixed-length ordinary ArrayBuffer backings and delegates rarer
/// kinds (`Uint16`/`Int16`/`Int8`/`BigInt*`) and resizable/SAB views to cold
/// out-of-line helpers.
#[inline(always)]
pub(crate) fn try_read_index_value_fast(object: &ObjectRef, index: usize) -> Option<Value> {
    let slots = object.typed_array_slots()?;
    debug_assert!(object.is_typed_array_exotic());
    if let Some(backing) = slots.fixed_backing() {
        if backing
            .first()
            .is_none_or(|state| (state.get() & FIXED_BACKING_DETACHED) != 0)
            || index >= slots.fixed_length
        {
            return Some(Value::undefined());
        }
        if let Some(num) =
            read_hot_numeric_cell(slots.kind, backing, slots.byte_offset_plus_hdr, index)
        {
            return Some(Value::number(num));
        }
        return Some(read_fixed_other_value_cold(slots, backing, index));
    }
    Some(read_index_value_slow(slots, index))
}

#[cold]
#[inline(never)]
fn read_fixed_other_value_cold(
    slots: &TypedArraySlots,
    backing: &[Cell<u8>],
    index: usize,
) -> Value {
    read_cell_element_all_kinds(
        slots.kind,
        slots.native,
        backing,
        slots.byte_offset_plus_hdr,
        index,
    )
}

#[cold]
#[inline(never)]
fn read_index_value_slow(slots: &TypedArraySlots, index: usize) -> Value {
    let native = slots.native;
    let shift = slots.kind.shift();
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

/// Safe, zero-RefCell TypedArray element read fast path for fixed-length
/// non-resizable ordinary ArrayBuffer views of non-BigInt kinds.
///
/// Fetches `TypedArraySlots` once and reads directly from the shared
/// `[state_hdr, payload...]` `Cell<u8>` slice. Returns `Some(Value::undefined())`
/// for detached or out-of-bounds indices (never consulting prototypes), and
/// returns `None` for BigInt, resizable, length-tracking, or SharedArrayBuffer
/// views so the caller falls through to `get_view_element`.
#[inline(always)]
pub(crate) fn try_read_index_fast(object: &ObjectRef, index: usize) -> Option<Value> {
    let slots = object.typed_array_slots()?;
    let backing = slots.fixed_backing()?;
    if (backing.first()?.get() & FIXED_BACKING_DETACHED) != 0 {
        return Some(Value::undefined());
    }
    if index >= slots.fixed_length {
        return Some(Value::undefined());
    }
    read_fixed_numeric_cell(slots.kind, backing, slots.byte_offset_plus_hdr, index)
        .map(Value::number)
}

#[inline]
fn read_cell_element_all_kinds(
    kind: TypedArrayKind,
    native: NativeFunction,
    backing: &[Cell<u8>],
    base: usize,
    index: usize,
) -> Value {
    if kind.is_big_int() {
        return read_bigint_cell_cold(native, backing, base + (index << 3));
    }
    Value::number(read_fixed_numeric_cell(kind, backing, base, index).unwrap_or(0.0))
}

#[cold]
#[inline(never)]
fn read_bigint_cell_cold(native: NativeFunction, backing: &[Cell<u8>], off: usize) -> Value {
    let Some([b0, b1, b2, b3, b4, b5, b6, b7]) =
        backing.get(off..).and_then(<[Cell<u8>]>::first_chunk::<8>)
    else {
        return zero_value(native);
    };
    let buf = [
        b0.get(),
        b1.get(),
        b2.get(),
        b3.get(),
        b4.get(),
        b5.get(),
        b6.get(),
        b7.get(),
    ];
    match native {
        NativeFunction::BigInt64Array => Value::bigint(BigInt::from(i64::from_le_bytes(buf))),
        NativeFunction::BigUint64Array => Value::bigint(BigInt::from(u64::from_le_bytes(buf))),
        _ => zero_value(native),
    }
}

#[inline(always)]
fn write_cells_2(backing: &[Cell<u8>], off: usize, bytes: [u8; 2]) {
    if let Some([b0, b1]) = backing.get(off..).and_then(<[Cell<u8>]>::first_chunk::<2>) {
        b0.set(bytes[0]);
        b1.set(bytes[1]);
    }
}

#[inline(always)]
fn write_cells_4(backing: &[Cell<u8>], off: usize, bytes: [u8; 4]) {
    if let Some([b0, b1, b2, b3]) = backing.get(off..).and_then(<[Cell<u8>]>::first_chunk::<4>) {
        b0.set(bytes[0]);
        b1.set(bytes[1]);
        b2.set(bytes[2]);
        b3.set(bytes[3]);
    }
}

#[inline(always)]
fn write_cells_8(backing: &[Cell<u8>], off: usize, bytes: [u8; 8]) {
    if let Some([b0, b1, b2, b3, b4, b5, b6, b7]) =
        backing.get(off..).and_then(<[Cell<u8>]>::first_chunk::<8>)
    {
        b0.set(bytes[0]);
        b1.set(bytes[1]);
        b2.set(bytes[2]);
        b3.set(bytes[3]);
        b4.set(bytes[4]);
        b5.set(bytes[5]);
        b6.set(bytes[6]);
        b7.set(bytes[7]);
    }
}

#[inline(always)]
fn write_coerced_number_cells(
    kind: TypedArrayKind,
    backing: &[Cell<u8>],
    base: usize,
    index: usize,
    number: f64,
) {
    match kind {
        TypedArrayKind::Float64 => {
            write_cells_8(backing, base + (index << 3), number.to_le_bytes());
        }
        TypedArrayKind::Int32 => {
            write_cells_4(
                backing,
                base + (index << 2),
                to_i32_exact_or_mod(number).to_le_bytes(),
            );
        }
        TypedArrayKind::Uint32 => {
            write_cells_4(
                backing,
                base + (index << 2),
                to_u32_exact_or_mod(number).to_le_bytes(),
            );
        }
        TypedArrayKind::Uint8 => {
            if let Some(slot) = backing.get(base + index) {
                slot.set(to_u8_exact_or_mod(number));
            }
        }
        TypedArrayKind::Float32 => {
            write_cells_4(backing, base + (index << 2), (number as f32).to_le_bytes());
        }
        TypedArrayKind::Uint8Clamped => {
            if let Some(slot) = backing.get(base + index) {
                slot.set(clamp_uint8_u8(number));
            }
        }
        TypedArrayKind::Uint16 => {
            write_cells_2(
                backing,
                base + (index << 1),
                to_u16_exact_or_mod(number).to_le_bytes(),
            );
        }
        TypedArrayKind::Int16 => {
            write_cells_2(
                backing,
                base + (index << 1),
                to_i16_exact_or_mod(number).to_le_bytes(),
            );
        }
        TypedArrayKind::Int8 => {
            if let Some(slot) = backing.get(base + index) {
                slot.set(to_i8_exact_or_mod(number) as u8);
            }
        }
        TypedArrayKind::BigInt64 | TypedArrayKind::BigUint64 => {}
    }
}

fn write_cell_element_all_kinds(
    kind: TypedArrayKind,
    backing: &[Cell<u8>],
    base: usize,
    index: usize,
    value: &Value,
) {
    match kind {
        TypedArrayKind::Uint8 | TypedArrayKind::Uint8Clamped => {
            if let Some(slot) = backing.get(base + index) {
                slot.set(number_of(value) as u8);
            }
        }
        TypedArrayKind::Int8 => {
            if let Some(slot) = backing.get(base + index) {
                slot.set((number_of(value) as i64 as i8) as u8);
            }
        }
        TypedArrayKind::Uint16 => {
            write_cells_2(
                backing,
                base + (index << 1),
                (number_of(value) as i64 as u16).to_le_bytes(),
            );
        }
        TypedArrayKind::Int16 => {
            write_cells_2(
                backing,
                base + (index << 1),
                (number_of(value) as i64 as i16).to_le_bytes(),
            );
        }
        TypedArrayKind::Uint32 => {
            write_cells_4(
                backing,
                base + (index << 2),
                (number_of(value) as i64 as u32).to_le_bytes(),
            );
        }
        TypedArrayKind::Int32 => {
            write_cells_4(
                backing,
                base + (index << 2),
                (number_of(value) as i64 as i32).to_le_bytes(),
            );
        }
        TypedArrayKind::Float32 => {
            write_cells_4(
                backing,
                base + (index << 2),
                (number_of(value) as f32).to_le_bytes(),
            );
        }
        TypedArrayKind::Float64 => {
            write_cells_8(backing, base + (index << 3), number_of(value).to_le_bytes());
        }
        TypedArrayKind::BigInt64 => {
            write_cells_8(
                backing,
                base + (index << 3),
                big_int_of(value).to_le_bytes(),
            );
        }
        TypedArrayKind::BigUint64 => {
            write_cells_8(
                backing,
                base + (index << 3),
                (big_int_of(value) as u64).to_le_bytes(),
            );
        }
    }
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
    match native {
        NativeFunction::Uint8Array => {
            if let Some(slot) = bytes.get_mut(byte_index) {
                *slot = to_u8_exact_or_mod(number);
            }
        }
        NativeFunction::Int8Array => {
            if let Some(slot) = bytes.get_mut(byte_index) {
                *slot = to_i8_exact_or_mod(number) as u8;
            }
        }
        NativeFunction::Uint8ClampedArray => {
            if let Some(slot) = bytes.get_mut(byte_index) {
                *slot = clamp_uint8_u8(number);
            }
        }
        NativeFunction::Uint16Array => {
            if let Some(slice) = bytes.get_mut(byte_index..byte_index + 2) {
                slice.copy_from_slice(&to_u16_exact_or_mod(number).to_le_bytes());
            }
        }
        NativeFunction::Int16Array => {
            if let Some(slice) = bytes.get_mut(byte_index..byte_index + 2) {
                slice.copy_from_slice(&to_i16_exact_or_mod(number).to_le_bytes());
            }
        }
        NativeFunction::Uint32Array => {
            if let Some(slice) = bytes.get_mut(byte_index..byte_index + 4) {
                slice.copy_from_slice(&to_u32_exact_or_mod(number).to_le_bytes());
            }
        }
        NativeFunction::Int32Array => {
            if let Some(slice) = bytes.get_mut(byte_index..byte_index + 4) {
                slice.copy_from_slice(&to_i32_exact_or_mod(number).to_le_bytes());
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

/// Out-of-line TypedArray indexed read helper used by `integer_indexed_value`
/// and unit tests, taking the lock-free `try_read_index_fast` path for
/// fixed-length ordinary numeric views before falling back to `get_view_element`.
#[inline(never)]
pub(crate) fn read_index_value(object: &ObjectRef, index: usize) -> Value {
    try_read_index_fast(object, index).unwrap_or_else(|| get_view_element(object, index))
}

/// IntegerIndexedElementGet by a `usize` index, skipping the string round-trip
/// of `canonical_numeric_index` and resolving slots + buffer in a single lookup
/// with zero `Rc` clones. A typed array's integer index is owned by the exotic
/// `[[Get]]`, so an out-of-range or detached read yields `undefined` (never a
/// prototype lookup). Used by the VM's integer-index fast path.
#[inline]
pub(crate) fn integer_indexed_value(object: &ObjectRef, index: usize) -> Value {
    read_index_value(object, index)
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

/// Writes one of the 6 hot numeric TypedArray kinds (`Float64`, `Int32`,
/// `Uint32`, `Uint8`, `Float32`, `Uint8Clamped`) inline into a fixed-backing
/// `Cell<u8>` slice. Returns `false` for rarer kinds (`Uint16`, `Int16`,
/// `Int8`, `BigInt64`, `BigUint64`) so the caller falls through to the cold
/// helper without bloating hot VM functions.
#[inline(always)]
fn write_hot_numeric_cells(
    kind: TypedArrayKind,
    backing: &[Cell<u8>],
    base: usize,
    index: usize,
    number: f64,
) -> bool {
    match kind {
        TypedArrayKind::Float64 => {
            write_cells_8(backing, base + (index << 3), number.to_le_bytes());
            true
        }
        TypedArrayKind::Int32 => {
            write_cells_4(
                backing,
                base + (index << 2),
                to_i32_exact_or_mod(number).to_le_bytes(),
            );
            true
        }
        TypedArrayKind::Uint32 => {
            write_cells_4(
                backing,
                base + (index << 2),
                to_u32_exact_or_mod(number).to_le_bytes(),
            );
            true
        }
        TypedArrayKind::Uint8 => {
            if let Some(slot) = backing.get(base + index) {
                slot.set(to_u8_exact_or_mod(number));
            }
            true
        }
        TypedArrayKind::Float32 => {
            write_cells_4(backing, base + (index << 2), (number as f32).to_le_bytes());
            true
        }
        TypedArrayKind::Uint8Clamped => {
            if let Some(slot) = backing.get(base + index) {
                slot.set(clamp_uint8_u8(number));
            }
            true
        }
        _ => false,
    }
}

/// Inlineable fast path for `IntegerIndexedElementSet` with primitive values
/// on fixed-length non-resizable ordinary ArrayBuffer views. Rejects immutable
/// buffers before coercion, handles detached/OOB no-ops, and writes the 6 hot
/// numeric kinds directly to the shared `Cell<u8>` backing without `RefCell`
/// borrowing.
#[inline(always)]
pub(crate) fn try_set_integer_indexed_primitive_element_fast(
    object: &ObjectRef,
    index: usize,
    value: &Value,
) -> Option<bool> {
    let slots = object.typed_array_slots()?;
    if let Some(backing) = slots.fixed_backing() {
        let state = backing.first()?.get();
        if state == 0
            && let Some(number) = value.as_number()
        {
            if index < slots.fixed_length {
                if write_hot_numeric_cells(
                    slots.kind,
                    backing,
                    slots.byte_offset_plus_hdr,
                    index,
                    number,
                ) {
                    return Some(true);
                }
            } else if !slots.kind.is_big_int() {
                return Some(true);
            }
        }
        return try_set_fixed_backing_other_cold(slots, backing, state, index, value);
    }
    try_set_integer_indexed_primitive_element_slow(slots, index, value)
}

#[cold]
#[inline(never)]
fn try_set_fixed_backing_other_cold(
    slots: &TypedArraySlots,
    backing: &[Cell<u8>],
    state: u8,
    index: usize,
    value: &Value,
) -> Option<bool> {
    if (state & FIXED_BACKING_IMMUTABLE) != 0 {
        return Some(false);
    }
    if slots.kind.is_big_int() {
        return try_set_bigint_fixed_backing_cold(slots, backing, state, index, value);
    }
    let number = match value.view() {
        crate::ValueView::Number(number) => number,
        crate::ValueView::Boolean(b) => f64::from(b),
        crate::ValueView::Null => 0.0,
        crate::ValueView::Undefined => f64::NAN,
        crate::ValueView::String(text) => parse_string_primitive_number_cold(text)?,
        _ => return None,
    };
    if (state & FIXED_BACKING_DETACHED) != 0 || index >= slots.fixed_length {
        return Some(true);
    }
    write_coerced_number_cells(
        slots.kind,
        backing,
        slots.byte_offset_plus_hdr,
        index,
        number,
    );
    Some(true)
}

/// Attempts IntegerIndexedElementSet for primitive values that need no
/// environment-backed coercion. `None` means the caller must use the generic
/// path so objects and cross-kind BigInt/Number errors keep their observable
/// conversion behavior; `Some(false)` is an immutable-storage rejection.
pub(crate) fn try_set_integer_indexed_primitive_element(
    object: &ObjectRef,
    index: usize,
    value: &Value,
) -> Option<bool> {
    try_set_integer_indexed_primitive_element_fast(object, index, value)
}

#[cold]
#[inline(never)]
fn try_set_bigint_fixed_backing_cold(
    slots: &TypedArraySlots,
    backing: &[Cell<u8>],
    state: u8,
    index: usize,
    value: &Value,
) -> Option<bool> {
    let crate::ValueView::BigInt(big) = value.view() else {
        return None;
    };
    if (state & FIXED_BACKING_DETACHED) != 0 || index >= slots.fixed_length {
        return Some(true);
    }
    let coerced = Value::bigint(wrap_big_int(slots.native, big.as_ref().clone()));
    write_cell_element_all_kinds(
        slots.kind,
        backing,
        slots.byte_offset_plus_hdr,
        index,
        &coerced,
    );
    Some(true)
}

#[cold]
#[inline(never)]
fn try_set_integer_indexed_primitive_element_slow(
    slots: &TypedArraySlots,
    index: usize,
    value: &Value,
) -> Option<bool> {
    let buffer = slots.buffer_ref();
    let native = slots.native;
    if slots.kind.is_big_int() {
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
    let shift = slots.kind.shift();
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
    slots: &TypedArraySlots,
    index: usize,
    value: &Value,
) -> Option<bool> {
    let buffer = slots.buffer_ref();
    let crate::ValueView::BigInt(big) = value.view() else {
        return array_buffer::is_immutable(buffer).then_some(false);
    };
    let native = slots.native;
    let coerced = Value::bigint(wrap_big_int(native, big.as_ref().clone()));
    let shift = slots.kind.shift();
    let written = buffer.with_attached_mutable_buffer_bytes(|bytes| {
        if index < slots.effective_length(bytes.len(), shift) {
            let byte_index = slots.byte_offset + (index << shift);
            write_element(native, bytes, byte_index, &coerced);
        }
    });
    Some(written)
}

/// Direct integer-index counterpart to [`define_indexed_element_value`]
/// without string parsing (`index` is already a canonical array index `< 2^32 - 1`).
pub(crate) fn define_integer_indexed_element_value(
    object: &ObjectRef,
    index: usize,
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<bool, RuntimeError> {
    if super::typed_array_buffer(object).is_some_and(|buffer| array_buffer::is_immutable(&buffer)) {
        return Ok(false);
    }
    if !is_valid_integer_index(object, index) {
        return Ok(false);
    }
    let native = typed_array_kind(object);
    let coerced = coerce_element(native, value, env)?;
    set_view_element(object, index, coerced);
    Ok(true)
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

/// Direct integer-index counterpart to [`define_indexed_property_descriptor`]
/// without string parsing.
pub(crate) fn define_integer_indexed_property_descriptor(
    object: &ObjectRef,
    index: usize,
    descriptor: &PropertyDescriptor,
    env: &mut crate::context::Context<'_>,
) -> Result<bool, RuntimeError> {
    if !is_valid_integer_index(object, index) {
        return Ok(false);
    }
    if super::typed_array_buffer(object).is_some_and(|buffer| array_buffer::is_immutable(&buffer)) {
        if descriptor.is_accessor_descriptor()
            || descriptor.configurable_field() == Some(true)
            || descriptor.enumerable_field() == Some(false)
            || descriptor.writable_field() == Some(true)
            || descriptor
                .value_field()
                .is_some_and(|value| !value.same_value(&get_view_element(object, index)))
        {
            return Ok(false);
        }
        return Ok(true);
    }
    if descriptor.is_accessor_descriptor()
        || descriptor.configurable_field() == Some(false)
        || descriptor.enumerable_field() == Some(false)
        || descriptor.writable_field() == Some(false)
    {
        return Ok(false);
    }
    if let Some(value) = descriptor.value_field() {
        if !set_integer_indexed_element(object, index, value.clone(), env)? {
            return Ok(false);
        }
    }
    Ok(true)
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
    if define_integer_indexed_property_descriptor(object, index, descriptor, env)? {
        Ok(IndexedDefine::Defined)
    } else {
        Ok(IndexedDefine::Rejected)
    }
}

/// Direct integer-index counterpart to [`delete_indexed_element`].
#[inline]
pub(crate) fn delete_integer_indexed_element(object: &ObjectRef, index: usize) -> bool {
    !is_valid_integer_index(object, index)
}

/// Implements the integer-indexed branch of TypedArray [[Delete]].
pub(crate) fn delete_indexed_element(object: &ObjectRef, key: &str) -> IndexedDelete {
    let Some(number) = canonical_numeric_index(key) else {
        return IndexedDelete::NotIndexed;
    };
    IndexedDelete::Handled(valid_integer_index(object, number).is_none())
}

/// Whether non-negative integer `index` is currently a valid element index of
/// `object` (attached buffer and `index < typed_array_length(object)`).
#[inline]
pub(crate) fn is_valid_integer_index(object: &ObjectRef, index: usize) -> bool {
    !super::typed_array_buffer_detached(object) && index < typed_array_length(object)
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
    if let Some(backing) = slots.fixed_backing() {
        if backing
            .first()
            .is_none_or(|state| (state.get() & FIXED_BACKING_DETACHED) != 0)
            || index >= slots.fixed_length
        {
            return Value::undefined();
        }
        return read_cell_element_all_kinds(
            slots.kind,
            slots.native,
            backing,
            slots.byte_offset_plus_hdr,
            index,
        );
    }
    let native = slots.native;
    let shift = slots.kind.shift();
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
    if let Some(slots) = object.typed_array_slots()
        && let Some(backing) = slots.fixed_backing()
    {
        if backing
            .first()
            .is_none_or(|state| (state.get() & FIXED_BACKING_DETACHED) != 0)
        {
            return std::iter::repeat_n(zero_value(slots.native), count).collect();
        }
        let length = slots.fixed_length;
        return (0..count)
            .map(|offset| {
                let index = start + offset;
                if index < length {
                    read_cell_element_all_kinds(
                        slots.kind,
                        slots.native,
                        backing,
                        slots.byte_offset_plus_hdr,
                        index,
                    )
                } else {
                    zero_value(slots.native)
                }
            })
            .collect();
    }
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
    if let Some(slots) = object.typed_array_slots()
        && let Some(backing) = slots.fixed_backing()
    {
        if backing.first().is_none_or(|state| {
            (state.get() & (FIXED_BACKING_IMMUTABLE | FIXED_BACKING_DETACHED)) != 0
        }) {
            for _ in values {}
            return;
        }
        let length = slots.fixed_length;
        for (offset, value) in values.into_iter().enumerate() {
            let index = start + offset;
            if index >= length {
                continue;
            }
            write_cell_element_all_kinds(
                slots.kind,
                backing,
                slots.byte_offset_plus_hdr,
                index,
                &value,
            );
        }
        return;
    }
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
    if let Some(backing) = slots.fixed_backing() {
        let Some(state) = backing.first() else {
            return;
        };
        if (state.get() & (FIXED_BACKING_IMMUTABLE | FIXED_BACKING_DETACHED)) != 0
            || index >= slots.fixed_length
        {
            return;
        }
        write_cell_element_all_kinds(
            slots.kind,
            backing,
            slots.byte_offset_plus_hdr,
            index,
            &value,
        );
        return;
    }
    let native = slots.native;
    let shift = slots.kind.shift();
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
#[path = "element_tests.rs"]
mod tests;
