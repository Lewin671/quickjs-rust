//! Replacement substitutions count and select UTF-16 code units directly,
//! including half-surrogate matches, captures, and optional named captures.

use crate::{
    JsString, PropertyKey, RuntimeError, StringUnits, Value, property_value_key,
    to_js_string_with_env, value::JsStringBuilder,
};

use super::super::MAX_STRING_LENGTH;

pub(crate) fn checked_string_length(current: usize, added: usize) -> Result<usize, RuntimeError> {
    let length = current
        .checked_add(added)
        .ok_or_else(invalid_string_length)?;
    if length > MAX_STRING_LENGTH {
        return Err(invalid_string_length());
    }
    Ok(length)
}

#[cold]
#[inline(never)]
pub(crate) fn invalid_string_length() -> RuntimeError {
    RuntimeError::range_error("invalid string length")
}

/// Computes the exact replacement length when it can be determined statically
/// without executing JS getters (`Ok(Some(len))`), returns `Ok(None)` when
/// named captures (`$<name>`) are active and must be evaluated dynamically, or
/// returns `Err(RangeError)` on length overflow.
pub(crate) fn substitution_length(
    replacement: &JsString,
    matched: &JsString,
    position: usize,
    input_len: usize,
    captures: &[Value],
    has_named_captures: bool,
) -> Result<Option<usize>, RuntimeError> {
    let mut length = 0usize;
    let matched_len = matched.len_units();
    let suffix_len = input_len.saturating_sub(position + matched_len);
    let rep_units = replacement.units();
    let rep_len = rep_units.len();
    let mut index = 0usize;
    while index < rep_len {
        let unit = rep_units.unit_at(index).unwrap();
        index += 1;
        if unit != u16::from(b'$') {
            length = length.checked_add(1).ok_or_else(invalid_string_length)?;
            continue;
        }
        let Some(next) = rep_units.unit_at(index) else {
            length = length.checked_add(1).ok_or_else(invalid_string_length)?;
            break;
        };
        index += 1;
        let added = match next {
            0x0024 /* '$' */ => 1,
            0x0026 /* '&' */ => matched_len,
            0x0060 /* '`' */ => position.min(input_len),
            0x0027 /* '\'' */ => suffix_len,
            0x0030..=0x0039 => capture_substitution_length(
                rep_units,
                &mut index,
                captures,
                (next - 0x0030) as usize,
            ),
            0x003C /* '<' */ if has_named_captures => return Ok(None),
            _ => 2,
        };
        length = length
            .checked_add(added)
            .ok_or_else(invalid_string_length)?;
    }
    Ok(Some(length))
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn push_substitution(
    builder: &mut JsStringBuilder,
    replacement: &JsString,
    matched: &JsString,
    position: usize,
    input: &JsString,
    captures: &[Value],
    mut named_captures: Option<(&Value, &mut crate::context::Context<'_>)>,
) -> Result<(), RuntimeError> {
    let input_units = input.units();
    let input_len = input_units.len();
    let matched_len = matched.len_units();
    let rep_units = replacement.units();
    let rep_len = rep_units.len();
    let mut index = 0usize;
    while index < rep_len {
        let unit = rep_units.unit_at(index).unwrap();
        index += 1;
        if unit != u16::from(b'$') {
            builder.push_unit(unit);
            continue;
        }
        let Some(next) = rep_units.unit_at(index) else {
            builder.push_ascii_byte(b'$');
            break;
        };
        index += 1;
        match next {
            0x0024 /* '$' */ => builder.push_ascii_byte(b'$'),
            0x0026 /* '&' */ => builder.push_js_string(matched),
            0x0060 /* '`' */ => builder.push_units_slice(input_units, 0, position.min(input_len)),
            0x0027 /* '\'' */ => {
                let tail_start = position.saturating_add(matched_len).min(input_len);
                builder.push_units_slice(input_units, tail_start, input_len);
            }
            0x0030..=0x0039 => {
                substitute_capture(builder, rep_units, &mut index, captures, next);
            }
            0x003C /* '<' */
                if let Some((groups, env)) = named_captures.as_mut()
                    && !matches!(groups.view(), crate::ValueView::Undefined) =>
            {
                index = substitute_named_capture(builder, replacement, index, groups, env)?;
            }
            _ => {
                builder.push_ascii_byte(b'$');
                builder.push_unit(next);
            }
        }
    }
    Ok(())
}

fn capture_len(captures: &[Value], index: usize) -> usize {
    match captures.get(index - 1).map(Value::view) {
        Some(crate::ValueView::String(capture)) => capture.len_units(),
        _ => 0,
    }
}

fn capture_substitution_length(
    rep_units: StringUnits<'_>,
    index: &mut usize,
    captures: &[Value],
    first: usize,
) -> usize {
    if let Some(second_unit) = rep_units.unit_at(*index)
        && (0x0030..=0x0039).contains(&second_unit)
    {
        let second = (second_unit - 0x0030) as usize;
        let two_digit = first * 10 + second;
        if (1..=captures.len()).contains(&two_digit) {
            *index += 1;
            return capture_len(captures, two_digit);
        }
        if first == 0 {
            *index += 1;
            return 3;
        }
    }
    if (1..=captures.len()).contains(&first) {
        capture_len(captures, first)
    } else {
        2
    }
}

#[cold]
#[inline(never)]
fn substitute_named_capture(
    result: &mut JsStringBuilder,
    replacement: &JsString,
    start: usize,
    named_captures: &Value,
    env: &mut crate::context::Context<'_>,
) -> Result<usize, RuntimeError> {
    let units = replacement.units();
    let len = units.len();
    let mut cursor = start;
    while cursor < len {
        if units.unit_at(cursor) == Some(u16::from(b'>')) {
            let name = replacement.slice_units(start, cursor);
            let capture =
                property_value_key(named_captures.clone(), &PropertyKey::String(name), env)?;
            if !matches!(capture.view(), crate::ValueView::Undefined) {
                result.push_js_string(&to_js_string_with_env(capture, env)?);
            }
            return Ok(cursor + 1);
        }
        cursor += 1;
    }
    result.push_str("$<");
    result.push_slice(replacement, start, len);
    Ok(len)
}

fn substitute_capture(
    builder: &mut JsStringBuilder,
    rep_units: StringUnits<'_>,
    index: &mut usize,
    captures: &[Value],
    first_unit: u16,
) {
    let first = (first_unit - 0x0030) as usize;
    if let Some(second_unit) = rep_units.unit_at(*index)
        && (0x0030..=0x0039).contains(&second_unit)
    {
        let second = (second_unit - 0x0030) as usize;
        let two_digit = first * 10 + second;
        if (1..=captures.len()).contains(&two_digit) {
            *index += 1;
            push_capture(builder, captures, two_digit);
            return;
        }
        if first == 0 {
            *index += 1;
            builder.push_ascii_byte(b'$');
            builder.push_unit(first_unit);
            builder.push_unit(second_unit);
            return;
        }
    }
    if (1..=captures.len()).contains(&first) {
        push_capture(builder, captures, first);
    } else {
        builder.push_ascii_byte(b'$');
        builder.push_unit(first_unit);
    }
}

fn push_capture(builder: &mut JsStringBuilder, captures: &[Value], index: usize) {
    if let Some(crate::ValueView::String(capture)) =
        captures.get(index - 1).as_ref().map(|v| v.view())
    {
        builder.push_js_string(capture);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn substitution_length_handles_large_capture_references_without_expansion() {
        let matched = JsString::from("1".repeat(1 << 15));
        let replacement = JsString::from("$1".repeat(1 << 16));
        let captures = [Value::string(matched.clone())];

        assert_eq!(
            substitution_length(
                &replacement,
                &matched,
                0,
                matched.len_units(),
                &captures,
                false,
            )
            .unwrap(),
            Some(1usize << 31)
        );
    }
}
