//! Replacement substitutions count and select UTF-16 code units directly,
//! including half-surrogate matches and captures.

use crate::{JsString, StringUnits, Value, value::JsStringBuilder};

pub(super) fn substitution_length(
    replacement: &JsString,
    matched: &JsString,
    position: usize,
    input_len: usize,
    captures: &[Value],
) -> Option<usize> {
    let mut length = 0usize;
    let matched_len = matched.len_units();
    let suffix_len = input_len.saturating_sub(position + matched_len);
    let capture_lengths: Vec<_> = captures
        .iter()
        .map(|capture| match capture.view() {
            crate::ValueView::String(capture) => capture.len_units(),
            _ => 0,
        })
        .collect();
    let rep_units = replacement.units();
    let rep_len = rep_units.len();
    let mut index = 0usize;
    while index < rep_len {
        let unit = rep_units.unit_at(index).unwrap();
        index += 1;
        if unit != u16::from(b'$') {
            length = length.checked_add(1)?;
            continue;
        }
        let Some(next) = rep_units.unit_at(index) else {
            length = length.checked_add(1)?;
            break;
        };
        index += 1;
        match next {
            0x0024 /* '$' */ => length = length.checked_add(1)?,
            0x0026 /* '&' */ => length = length.checked_add(matched_len)?,
            0x0060 /* '`' */ => length = length.checked_add(position.min(input_len))?,
            0x0027 /* '\'' */ => length = length.checked_add(suffix_len)?,
            0x0030..=0x0039 => {
                length = length.checked_add(capture_substitution_length(
                    rep_units,
                    &mut index,
                    &capture_lengths,
                    (next - 0x0030) as usize,
                )?)?;
            }
            _ => length = length.checked_add(2)?,
        }
    }
    Some(length)
}

pub(super) fn push_substitution(
    builder: &mut JsStringBuilder,
    replacement: &JsString,
    matched: &JsString,
    position: usize,
    input_units: StringUnits<'_>,
    input_len: usize,
    captures: &[Value],
) {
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
            _ => {
                builder.push_ascii_byte(b'$');
                builder.push_unit(next);
            }
        }
    }
}

fn capture_substitution_length(
    rep_units: StringUnits<'_>,
    index: &mut usize,
    capture_lengths: &[usize],
    first: usize,
) -> Option<usize> {
    if let Some(second_unit) = rep_units.unit_at(*index)
        && (0x0030..=0x0039).contains(&second_unit)
    {
        let second = (second_unit - 0x0030) as usize;
        let two_digit = first * 10 + second;
        if (1..=capture_lengths.len()).contains(&two_digit) {
            *index += 1;
            return capture_lengths.get(two_digit - 1).copied();
        }
        if first == 0 {
            *index += 1;
            return Some(3);
        }
    }
    if (1..=capture_lengths.len()).contains(&first) {
        capture_lengths.get(first - 1).copied()
    } else {
        Some(2)
    }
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
            substitution_length(&replacement, &matched, 0, matched.len_units(), &captures),
            Some(1usize << 31)
        );
    }
}
