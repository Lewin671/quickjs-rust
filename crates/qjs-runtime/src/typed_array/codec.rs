//! Shared binary element codec for `TypedArray`, `DataView`, and `Atomics`.
//!
//! Owns the single primitive byte-encoding, byte-decoding, endianness-swapping,
//! numeric coercion, and 64-bit `BigInt` bit-extraction logic for all 12
//! ECMAScript binary element types (`Int8`..`BigUint64` plus `Float16`).
//!
//! Invariant: hot VM numeric TypedArray paths (`read_hot_numeric_cell` /
//! `write_hot_numeric_cells` in `element.rs`) keep their 6-kind inline fast
//! paths on `&[Cell<u8>]` via [`read_cell_chunk`] / [`write_cell_chunk`], while
//! all general/cold reads, writes, `DataView`, and `Atomics` delegate here so
//! the full element switch exists only once in generated machine code.

use std::cell::Cell;

use num_bigint::{BigInt, Sign};

use crate::{NativeFunction, Value};

use super::{TypedArrayKind, clamp_uint8_u8};

/// All 12 ECMAScript binary buffer element types shared across `TypedArray`,
/// `DataView`, and `Atomics`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum ElementCodec {
    Int8,
    Uint8,
    Uint8Clamped,
    Int16,
    Uint16,
    Int32,
    Uint32,
    Float16,
    Float32,
    Float64,
    BigInt64,
    BigUint64,
}

impl ElementCodec {
    #[inline(always)]
    pub(crate) const fn from_typed_array_kind(kind: TypedArrayKind) -> Self {
        match kind {
            TypedArrayKind::Int8 => Self::Int8,
            TypedArrayKind::Uint8 => Self::Uint8,
            TypedArrayKind::Uint8Clamped => Self::Uint8Clamped,
            TypedArrayKind::Int16 => Self::Int16,
            TypedArrayKind::Uint16 => Self::Uint16,
            TypedArrayKind::Int32 => Self::Int32,
            TypedArrayKind::Uint32 => Self::Uint32,
            TypedArrayKind::Float32 => Self::Float32,
            TypedArrayKind::Float64 => Self::Float64,
            TypedArrayKind::BigInt64 => Self::BigInt64,
            TypedArrayKind::BigUint64 => Self::BigUint64,
        }
    }

    #[inline(always)]
    pub(crate) const fn from_typed_array_native(native: NativeFunction) -> Option<Self> {
        Some(match native {
            NativeFunction::Int8Array => Self::Int8,
            NativeFunction::Uint8Array => Self::Uint8,
            NativeFunction::Uint8ClampedArray => Self::Uint8Clamped,
            NativeFunction::Int16Array => Self::Int16,
            NativeFunction::Uint16Array => Self::Uint16,
            NativeFunction::Int32Array => Self::Int32,
            NativeFunction::Uint32Array => Self::Uint32,
            NativeFunction::Float32Array => Self::Float32,
            NativeFunction::Float64Array => Self::Float64,
            NativeFunction::BigInt64Array => Self::BigInt64,
            NativeFunction::BigUint64Array => Self::BigUint64,
            _ => return None,
        })
    }

    pub(crate) fn from_data_view_native(native: NativeFunction) -> Self {
        match native {
            NativeFunction::DataViewPrototypeGetInt8 | NativeFunction::DataViewPrototypeSetInt8 => {
                Self::Int8
            }
            NativeFunction::DataViewPrototypeGetUint8
            | NativeFunction::DataViewPrototypeSetUint8 => Self::Uint8,
            NativeFunction::DataViewPrototypeGetInt16
            | NativeFunction::DataViewPrototypeSetInt16 => Self::Int16,
            NativeFunction::DataViewPrototypeGetUint16
            | NativeFunction::DataViewPrototypeSetUint16 => Self::Uint16,
            NativeFunction::DataViewPrototypeGetInt32
            | NativeFunction::DataViewPrototypeSetInt32 => Self::Int32,
            NativeFunction::DataViewPrototypeGetUint32
            | NativeFunction::DataViewPrototypeSetUint32 => Self::Uint32,
            NativeFunction::DataViewPrototypeGetFloat16
            | NativeFunction::DataViewPrototypeSetFloat16 => Self::Float16,
            NativeFunction::DataViewPrototypeGetFloat32
            | NativeFunction::DataViewPrototypeSetFloat32 => Self::Float32,
            NativeFunction::DataViewPrototypeGetFloat64
            | NativeFunction::DataViewPrototypeSetFloat64 => Self::Float64,
            NativeFunction::DataViewPrototypeGetBigInt64
            | NativeFunction::DataViewPrototypeSetBigInt64 => Self::BigInt64,
            NativeFunction::DataViewPrototypeGetBigUint64
            | NativeFunction::DataViewPrototypeSetBigUint64 => Self::BigUint64,
            _ => unreachable!("data view get/set native expected"),
        }
    }

    #[inline(always)]
    pub(crate) const fn size(self) -> usize {
        match self {
            Self::Int8 | Self::Uint8 | Self::Uint8Clamped => 1,
            Self::Int16 | Self::Uint16 | Self::Float16 => 2,
            Self::Int32 | Self::Uint32 | Self::Float32 => 4,
            Self::Float64 | Self::BigInt64 | Self::BigUint64 => 8,
        }
    }

    #[inline(always)]
    pub(crate) const fn is_big_int(self) -> bool {
        matches!(self, Self::BigInt64 | Self::BigUint64)
    }

    pub(crate) fn zero_value(self) -> Value {
        if self.is_big_int() {
            Value::bigint(BigInt::from(0))
        } else {
            Value::number(0.0)
        }
    }
}

// --- scalar coercion and bit extraction -------------------------------------

/// Extracts the low 64 bits (modulo `2^64`) of a `BigInt` without allocating.
pub(crate) fn bigint_to_u64(value: &BigInt) -> u64 {
    let low = value.iter_u64_digits().next().unwrap_or(0);
    match value.sign() {
        Sign::Minus => low.wrapping_neg(),
        Sign::NoSign | Sign::Plus => low,
    }
}

/// Applies `ToBigInt64` (`BigInt64`) or `ToBigUint64` (`BigUint64`).
pub(crate) fn wrap_bigint(codec: ElementCodec, value: &BigInt) -> BigInt {
    let low = bigint_to_u64(value);
    if matches!(codec, ElementCodec::BigInt64) {
        BigInt::from(low as i64)
    } else {
        BigInt::from(low)
    }
}

/// Applies the exact ECMA-262 numeric storage coercion for `codec`.
pub(crate) fn coerce_number(codec: ElementCodec, number: f64) -> f64 {
    match codec {
        ElementCodec::Uint8 => f64::from(crate::bytecode::to_int32_fast(number) as u8),
        ElementCodec::Int8 => f64::from(crate::bytecode::to_int32_fast(number) as i8),
        ElementCodec::Uint8Clamped => f64::from(clamp_uint8_u8(number)),
        ElementCodec::Uint16 => f64::from(crate::bytecode::to_int32_fast(number) as u16),
        ElementCodec::Int16 => f64::from(crate::bytecode::to_int32_fast(number) as i16),
        ElementCodec::Uint32 => f64::from(crate::bytecode::to_int32_fast(number) as u32),
        ElementCodec::Int32 => f64::from(crate::bytecode::to_int32_fast(number)),
        ElementCodec::Float16 => f16_bits_to_f64(f64_to_f16_bits(number)),
        ElementCodec::Float32 => f64::from(number as f32),
        ElementCodec::Float64 => number,
        ElementCodec::BigInt64 | ElementCodec::BigUint64 => {
            unreachable!("non-bigint codec expected")
        }
    }
}

// --- raw byte storage helpers -----------------------------------------------

/// Reads `N` contiguous `Cell<u8>` bytes at `off` into a stack array.
/// Marked `#[inline(always)]` for the hot numeric TypedArray paths.
#[inline(always)]
pub(crate) fn read_cell_chunk<const N: usize>(backing: &[Cell<u8>], off: usize) -> Option<[u8; N]> {
    let chunk = backing.get(off..)?.first_chunk::<N>()?;
    Some(std::array::from_fn(|i| chunk[i].get()))
}

/// Writes `N` contiguous bytes into a `Cell<u8>` backing slice at `off`.
/// Marked `#[inline(always)]` for the hot numeric TypedArray paths.
#[inline(always)]
pub(crate) fn write_cell_chunk<const N: usize>(backing: &[Cell<u8>], off: usize, bytes: [u8; N]) {
    if let Some(chunk) = backing.get(off..).and_then(<[Cell<u8>]>::first_chunk::<N>) {
        for (cell, byte) in chunk.iter().zip(bytes) {
            cell.set(byte);
        }
    }
}

pub(crate) fn read_raw_slice(bytes: &[u8], offset: usize, size: usize) -> Option<[u8; 8]> {
    let end = offset.checked_add(size)?;
    let slice = bytes.get(offset..end)?;
    let mut raw = [0u8; 8];
    raw[..size].copy_from_slice(slice);
    Some(raw)
}

pub(crate) fn read_raw_cells(backing: &[Cell<u8>], offset: usize, size: usize) -> Option<[u8; 8]> {
    let end = offset.checked_add(size)?;
    let slice = backing.get(offset..end)?;
    let mut raw = [0u8; 8];
    for (dst, src) in raw[..size].iter_mut().zip(slice) {
        *dst = src.get();
    }
    Some(raw)
}

pub(crate) fn write_raw_slice(bytes: &mut [u8], offset: usize, raw: &[u8; 8], size: usize) {
    if let Some(end) = offset.checked_add(size)
        && let Some(dst) = bytes.get_mut(offset..end)
    {
        dst.copy_from_slice(&raw[..size]);
    }
}

pub(crate) fn write_raw_cells(backing: &[Cell<u8>], offset: usize, raw: &[u8; 8], size: usize) {
    if let Some(end) = offset.checked_add(size)
        && let Some(dst) = backing.get(offset..end)
    {
        for (cell, &byte) in dst.iter().zip(&raw[..size]) {
            cell.set(byte);
        }
    }
}

// --- primitive encode / decode ----------------------------------------------

/// Encodes a numeric `f64` into little-endian bytes placed in `result[..codec.size()]`.
///
/// All six two's-complement integer types (`Int8`, `Uint8`, `Int16`, `Uint16`,
/// `Int32`, `Uint32`) share the low bytes of `ToInt32(number)` because modular
/// reduction modulo `2^8` or `2^16` preserves the exact low bits of reduction
/// modulo `2^32`.
pub(crate) fn encode_number_le(codec: ElementCodec, number: f64) -> [u8; 8] {
    let mut raw = [0u8; 8];
    match codec {
        ElementCodec::Int8
        | ElementCodec::Uint8
        | ElementCodec::Int16
        | ElementCodec::Uint16
        | ElementCodec::Int32
        | ElementCodec::Uint32 => {
            let le = crate::bytecode::to_int32_fast(number).to_le_bytes();
            raw[..4].copy_from_slice(&le);
        }
        ElementCodec::Uint8Clamped => {
            raw[0] = clamp_uint8_u8(number);
        }
        ElementCodec::Float16 => {
            raw[..2].copy_from_slice(&f64_to_f16_bits(number).to_le_bytes());
        }
        ElementCodec::Float32 => {
            raw[..4].copy_from_slice(&(number as f32).to_le_bytes());
        }
        ElementCodec::Float64 => {
            raw = number.to_le_bytes();
        }
        ElementCodec::BigInt64 | ElementCodec::BigUint64 => {}
    }
    raw
}

/// Encodes a `BigInt` into little-endian two's-complement 64-bit bytes.
/// `BigInt64` and `BigUint64` share identical low-64-bit memory representation.
pub(crate) fn encode_bigint_le(value: &BigInt) -> [u8; 8] {
    bigint_to_u64(value).to_le_bytes()
}

/// Encodes a JS `Value` (already coerced or raw) into little-endian bytes for `codec`.
pub(crate) fn encode_value_le(codec: ElementCodec, value: &Value) -> [u8; 8] {
    if codec.is_big_int() {
        match value.view() {
            crate::ValueView::BigInt(big) => encode_bigint_le(big),
            _ => [0u8; 8],
        }
    } else {
        let number = match value.view() {
            crate::ValueView::Number(n) => n,
            _ => 0.0,
        };
        encode_number_le(codec, number)
    }
}

/// Reverses the active byte prefix `raw[..size]` when big-endian ordering is requested.
#[inline]
pub(crate) fn apply_endianness(raw: &mut [u8; 8], size: usize, little_endian: bool) {
    if !little_endian {
        raw[..size].reverse();
    }
}

/// Decodes little-endian bytes in `raw[..codec.size()]` into a JS `Value`.
pub(crate) fn decode_le(codec: ElementCodec, raw: [u8; 8]) -> Value {
    match codec {
        ElementCodec::Int8 => Value::number(f64::from(raw[0] as i8)),
        ElementCodec::Uint8 | ElementCodec::Uint8Clamped => Value::number(f64::from(raw[0])),
        ElementCodec::Int16 => Value::number(f64::from(i16::from_le_bytes([raw[0], raw[1]]))),
        ElementCodec::Uint16 => Value::number(f64::from(u16::from_le_bytes([raw[0], raw[1]]))),
        ElementCodec::Int32 => Value::number(f64::from(i32::from_le_bytes([
            raw[0], raw[1], raw[2], raw[3],
        ]))),
        ElementCodec::Uint32 => Value::number(f64::from(u32::from_le_bytes([
            raw[0], raw[1], raw[2], raw[3],
        ]))),
        ElementCodec::Float16 => {
            Value::number(f16_bits_to_f64(u16::from_le_bytes([raw[0], raw[1]])))
        }
        ElementCodec::Float32 => Value::number(f64::from(f32::from_le_bytes([
            raw[0], raw[1], raw[2], raw[3],
        ]))),
        ElementCodec::Float64 => Value::number(f64::from_le_bytes(raw)),
        ElementCodec::BigInt64 | ElementCodec::BigUint64 => decode_bigint_le_cold(codec, raw),
    }
}

#[cold]
#[inline(never)]
fn decode_bigint_le_cold(codec: ElementCodec, raw: [u8; 8]) -> Value {
    match codec {
        ElementCodec::BigInt64 => Value::bigint(BigInt::from(i64::from_le_bytes(raw))),
        ElementCodec::BigUint64 => Value::bigint(BigInt::from(u64::from_le_bytes(raw))),
        _ => Value::number(0.0),
    }
}

/// Decodes little-endian or big-endian bytes in `raw[..codec.size()]` into a JS `Value`.
pub(crate) fn decode_endian(codec: ElementCodec, mut raw: [u8; 8], little_endian: bool) -> Value {
    apply_endianness(&mut raw, codec.size(), little_endian);
    decode_le(codec, raw)
}

// --- slice & cell element entry points --------------------------------------

pub(crate) fn read_slice_element(codec: ElementCodec, bytes: &[u8], byte_index: usize) -> Value {
    match read_raw_slice(bytes, byte_index, codec.size()) {
        Some(raw) => decode_le(codec, raw),
        None => codec.zero_value(),
    }
}

pub(crate) fn write_slice_element(
    codec: ElementCodec,
    bytes: &mut [u8],
    byte_index: usize,
    value: &Value,
) {
    let raw = encode_value_le(codec, value);
    write_raw_slice(bytes, byte_index, &raw, codec.size());
}

pub(crate) fn write_slice_number(
    codec: ElementCodec,
    bytes: &mut [u8],
    byte_index: usize,
    number: f64,
) {
    let raw = encode_number_le(codec, number);
    write_raw_slice(bytes, byte_index, &raw, codec.size());
}

pub(crate) fn read_cell_element(
    codec: ElementCodec,
    backing: &[Cell<u8>],
    byte_index: usize,
) -> Value {
    match read_raw_cells(backing, byte_index, codec.size()) {
        Some(raw) => decode_le(codec, raw),
        None => codec.zero_value(),
    }
}

pub(crate) fn write_cell_element(
    codec: ElementCodec,
    backing: &[Cell<u8>],
    byte_index: usize,
    value: &Value,
) {
    let raw = encode_value_le(codec, value);
    write_raw_cells(backing, byte_index, &raw, codec.size());
}

pub(crate) fn write_cell_number(
    codec: ElementCodec,
    backing: &[Cell<u8>],
    byte_index: usize,
    number: f64,
) {
    let raw = encode_number_le(codec, number);
    write_raw_cells(backing, byte_index, &raw, codec.size());
}

// --- IEEE-754 binary16 (Float16) conversion ---------------------------------

fn f16_bits_to_f64(bits: u16) -> f64 {
    let sign = if bits & 0x8000 == 0 { 1.0 } else { -1.0 };
    let exponent = (bits >> 10) & 0x1f;
    let fraction = bits & 0x03ff;
    match exponent {
        0 => {
            if fraction == 0 {
                sign * 0.0
            } else {
                sign * f64::from(fraction) * 2f64.powi(-24)
            }
        }
        0x1f => {
            if fraction == 0 {
                sign * f64::INFINITY
            } else {
                f64::NAN
            }
        }
        _ => sign * (1.0 + f64::from(fraction) / 1024.0) * 2f64.powi(i32::from(exponent) - 15),
    }
}

fn f64_to_f16_bits(number: f64) -> u16 {
    let sign = if number.is_sign_negative() { 0x8000 } else { 0 };
    let magnitude = number.abs();
    if magnitude.is_nan() {
        return sign | 0x7e00;
    }
    if magnitude.is_infinite() {
        return sign | 0x7c00;
    }
    if magnitude == 0.0 {
        return sign;
    }

    // Largest finite f16 value is 65504. The next representable value is
    // infinity, so ties at 65520 round to infinity under roundTiesToEven.
    if magnitude >= 65520.0 {
        return sign | 0x7c00;
    }

    if magnitude < 2f64.powi(-14) {
        let significand = round_ties_to_even(magnitude * 2f64.powi(24));
        if significand == 0 {
            return sign;
        }
        if significand == 1024 {
            return sign | 0x0400;
        }
        return sign | significand as u16;
    }

    let exponent = magnitude.log2().floor() as i32;
    let scaled = magnitude / 2f64.powi(exponent - 10);
    let mut significand = round_ties_to_even(scaled);
    let mut biased_exponent = exponent + 15;
    if significand == 2048 {
        significand = 1024;
        biased_exponent += 1;
    }
    if biased_exponent >= 31 {
        return sign | 0x7c00;
    }

    sign | ((biased_exponent as u16) << 10) | ((significand as u16) & 0x03ff)
}

fn round_ties_to_even(value: f64) -> u64 {
    let floor = value.floor();
    let fraction = value - floor;
    let rounded = if fraction > 0.5 {
        floor + 1.0
    } else if fraction < 0.5 || (floor as u64) & 1 == 0 {
        floor
    } else {
        floor + 1.0
    };
    rounded as u64
}

#[cfg(test)]
mod tests {
    use num_traits::ToPrimitive;

    use super::*;

    #[test]
    fn bigint_to_u64_matches_modulo_2_64_for_edge_and_wide_values() {
        let modulo = BigInt::from(1u128 << 64);
        let wide_plus: BigInt = (BigInt::from(1u64) << 128u32) + BigInt::from(0xdead_beef_u64);
        let samples = [
            BigInt::from(0),
            BigInt::from(1),
            BigInt::from(-1),
            BigInt::from(i64::MAX),
            BigInt::from(i64::MIN),
            BigInt::from(u64::MAX),
            -BigInt::from(u64::MAX),
            BigInt::from(1u128 << 64),
            -BigInt::from(1u128 << 64),
            BigInt::from((1u128 << 64) + 1),
            -BigInt::from((1u128 << 64) + 1),
            BigInt::from((1u128 << 64) + 42),
            -BigInt::from((1u128 << 64) + 42),
            wide_plus.clone(),
            -wide_plus,
            -(BigInt::from(1u64) << 128u32),
        ];
        for value in &samples {
            let expected = (((value % &modulo) + &modulo) % &modulo)
                .to_u64()
                .unwrap_or(0);
            assert_eq!(bigint_to_u64(value), expected, "mismatch for {value}");
        }
    }

    #[test]
    fn endian_encode_decode_round_trips_all_codecs() {
        for little_endian in [true, false] {
            let cases: &[(ElementCodec, f64, f64)] = &[
                (ElementCodec::Int8, -129.0, 127.0),
                (ElementCodec::Uint8, -1.0, 255.0),
                (ElementCodec::Uint8Clamped, 2.5, 2.0),
                (ElementCodec::Int16, 32768.0, -32768.0),
                (ElementCodec::Uint16, -2.0, 65534.0),
                (ElementCodec::Int32, 2_147_483_648.0, -2_147_483_648.0),
                (ElementCodec::Uint32, -1.0, 4_294_967_295.0),
                (ElementCodec::Float16, 1.5, 1.5),
                (ElementCodec::Float32, 1.25, 1.25),
                (ElementCodec::Float64, -123.456_789, -123.456_789),
            ];
            for &(codec, input, expected) in cases {
                let mut raw = encode_number_le(codec, input);
                apply_endianness(&mut raw, codec.size(), little_endian);
                let decoded = decode_endian(codec, raw, little_endian);
                assert_eq!(
                    decoded,
                    Value::number(expected),
                    "codec={codec:?} le={little_endian}"
                );
            }

            let bi = BigInt::from(-0x0123_4567_89ab_cdef_i64);
            let mut raw_bi = encode_bigint_le(&bi);
            apply_endianness(&mut raw_bi, 8, little_endian);
            assert_eq!(
                decode_endian(ElementCodec::BigInt64, raw_bi, little_endian),
                Value::bigint(bi.clone())
            );
            assert_eq!(
                decode_endian(ElementCodec::BigUint64, raw_bi, little_endian),
                Value::bigint(BigInt::from(bigint_to_u64(&bi)))
            );
        }
    }
}
