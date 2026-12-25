//! URI code-unit conversion and validation; no property or callback state.
use crate::value::{JsStringBuilder, StringUnits};
use crate::{JsString, RuntimeError};

#[derive(Clone, Copy)]
pub(super) enum UriEncodeKind {
    Uri,
    Component,
}

#[derive(Clone, Copy)]
pub(super) enum UriDecodeKind {
    Uri,
    Component,
}

pub(super) fn encode_uri(source: &JsString, kind: UriEncodeKind) -> Result<JsString, RuntimeError> {
    let len = source.len_units();
    let units = source.units();
    let mut output = Vec::with_capacity(len);
    let mut index = 0;
    while index < len {
        let unit = units.unit_at(index).expect("index < len");
        if is_low_surrogate(unit) {
            return malformed_uri();
        }
        let code_point = if is_high_surrogate(unit) {
            let Some(low) = units.unit_at(index + 1).filter(|&lo| is_low_surrogate(lo)) else {
                return malformed_uri();
            };
            index += 2;
            0x10000 + ((u32::from(unit - 0xD800)) << 10) + u32::from(low - 0xDC00)
        } else {
            index += 1;
            u32::from(unit)
        };
        encode_uri_code_point(&mut output, code_point, kind)?;
    }
    Ok(JsString::from_latin1(output))
}

fn encode_uri_code_point(
    output: &mut Vec<u8>,
    code_point: u32,
    kind: UriEncodeKind,
) -> Result<(), RuntimeError> {
    let character = char::from_u32(code_point).ok_or_else(uri_error)?;
    if is_uri_unescaped(character, kind) {
        output.push(character as u8);
    } else {
        let mut buffer = [0; 4];
        for &byte in character.encode_utf8(&mut buffer).as_bytes() {
            output.push(b'%');
            output.push(hex_upper_byte(byte >> 4));
            output.push(hex_upper_byte(byte & 0x0F));
        }
    }
    Ok(())
}

pub(super) fn decode_uri(source: &JsString, kind: UriDecodeKind) -> Result<JsString, RuntimeError> {
    if !source.contains_ascii(b'%') {
        return Ok(source.clone());
    }

    let units = source.units();
    let len = units.len();
    let mut output = JsStringBuilder::with_capacity(len);
    let mut index = 0;
    while index < len {
        let unit = units.unit_at(index).expect("index < len");
        if unit != u16::from(b'%') {
            output.push_unit(unit);
            index += 1;
            continue;
        }

        let escape_start = index;
        let first_byte = unit_percent_byte(units, index)?;
        index += 3;

        let expected_len = utf8_sequence_len(first_byte)?;
        let mut decoded_bytes = [0u8; 4];
        decoded_bytes[0] = first_byte;
        for slot in decoded_bytes.iter_mut().take(expected_len).skip(1) {
            if units.unit_at(index) != Some(u16::from(b'%')) {
                return malformed_uri();
            }
            *slot = unit_percent_byte(units, index)?;
            index += 3;
        }

        let decoded =
            std::str::from_utf8(&decoded_bytes[..expected_len]).map_err(|_| uri_error())?;
        if matches!(kind, UriDecodeKind::Uri) && decoded.chars().all(is_uri_reserved) {
            output.push_units(units.subslice(escape_start, index));
        } else {
            output.push_str(decoded);
        }
    }
    Ok(output.finish())
}

fn unit_percent_byte(units: StringUnits<'_>, index: usize) -> Result<u8, RuntimeError> {
    let Some(high) = units.unit_at(index + 1).and_then(unit_hex_digit) else {
        return malformed_uri();
    };
    let Some(low) = units.unit_at(index + 2).and_then(unit_hex_digit) else {
        return malformed_uri();
    };
    Ok((high << 4) | low)
}

fn unit_hex_digit(unit: u16) -> Option<u8> {
    match unit {
        0x30..=0x39 => Some((unit - 0x30) as u8),
        0x61..=0x66 => Some((unit - 0x61 + 10) as u8),
        0x41..=0x46 => Some((unit - 0x41 + 10) as u8),
        _ => None,
    }
}

fn is_uri_unescaped(character: char, kind: UriEncodeKind) -> bool {
    character.is_ascii_alphanumeric()
        || matches!(
            character,
            '-' | '_' | '.' | '!' | '~' | '*' | '\'' | '(' | ')'
        )
        || (matches!(kind, UriEncodeKind::Uri) && is_uri_reserved(character))
}

fn is_uri_reserved(character: char) -> bool {
    matches!(
        character,
        ';' | '/' | '?' | ':' | '@' | '&' | '=' | '+' | '$' | ',' | '#'
    )
}

fn is_high_surrogate(code_unit: u16) -> bool {
    (0xD800..=0xDBFF).contains(&code_unit)
}

fn is_low_surrogate(code_unit: u16) -> bool {
    (0xDC00..=0xDFFF).contains(&code_unit)
}

fn utf8_sequence_len(first_byte: u8) -> Result<usize, RuntimeError> {
    match first_byte {
        0x00..=0x7F => Ok(1),
        0xC2..=0xDF => Ok(2),
        0xE0..=0xEF => Ok(3),
        0xF0..=0xF4 => Ok(4),
        _ => malformed_uri(),
    }
}

fn hex_upper_byte(nibble: u8) -> u8 {
    match nibble {
        0..=9 => b'0' + nibble,
        10..=15 => b'A' + nibble - 10,
        _ => unreachable!("nibble must be in 0..16"),
    }
}

fn malformed_uri<T>() -> Result<T, RuntimeError> {
    Err(uri_error())
}

fn uri_error() -> RuntimeError {
    RuntimeError {
        thrown: None,
        message: "URIError: malformed URI sequence".to_owned(),
    }
}
