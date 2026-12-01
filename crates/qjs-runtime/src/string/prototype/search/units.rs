//! Direct UTF-16 code-unit search, split, and replacement over [`JsString`]
//! (`Latin1(&[u8]) | Wide(&[u16])`) without allocating temporary subject buffers.

use super::kmp::UnitPattern;
use super::{JsString, Replacement, RuntimeError, StringMatch, Value};
use crate::{StringUnits, value::JsStringBuilder};

pub(super) fn starts_with(input: &JsString, search: &JsString, start: usize) -> bool {
    let search_len = search.len_units();
    if search_len == 0 {
        return start <= input.len_units();
    }
    let Some(end) = start.checked_add(search_len) else {
        return false;
    };
    match (input.units(), search.units()) {
        (StringUnits::Latin1(hay), StringUnits::Latin1(needle)) => {
            hay.get(start..end) == Some(needle)
        }
        // Canonical encoding invariant: Wide contains at least one unit > 0xFF.
        (StringUnits::Latin1(_), StringUnits::Wide(_)) => false,
        (StringUnits::Wide(hay), StringUnits::Wide(needle)) => hay.get(start..end) == Some(needle),
        (StringUnits::Wide(hay), StringUnits::Latin1(needle)) => {
            hay.get(start..end).is_some_and(|slice| {
                slice
                    .iter()
                    .copied()
                    .eq(needle.iter().map(|&b| u16::from(b)))
            })
        }
    }
}

pub(super) fn ends_with(input: &JsString, search: &JsString, end: usize) -> bool {
    end.checked_sub(search.len_units())
        .is_some_and(|start| starts_with(input, search, start))
}

pub(super) fn find(input: &JsString, search: &JsString, start: usize) -> Option<usize> {
    let input_len = input.len_units();
    let search_len = search.len_units();
    if search_len == 0 {
        return (start <= input_len).then_some(start);
    }
    if start
        .checked_add(search_len)
        .is_none_or(|end| end > input_len)
    {
        return None;
    }
    if matches!(
        (input.units(), search.units()),
        (StringUnits::Latin1(_), StringUnits::Wide(_))
    ) {
        return None;
    }
    if search_len == 1 {
        let needle = search.unit_at(0).expect("length 1");
        return match input.units() {
            StringUnits::Latin1(hay) => hay[start..]
                .iter()
                .position(|&b| u16::from(b) == needle)
                .map(|offset| start + offset),
            StringUnits::Wide(hay) => hay[start..]
                .iter()
                .position(|&u| u == needle)
                .map(|offset| start + offset),
        };
    }
    if let (Some(hay), Some(needle)) = (input.as_ascii(), search.as_ascii()) {
        return hay[start..].find(needle).map(|offset| start + offset);
    }
    UnitPattern::from_js_string(search).find_in_units(input.units(), start, false)
}

pub(super) fn rfind(input: &JsString, search: &JsString, position: usize) -> Option<usize> {
    let input_len = input.len_units();
    let pos = position.min(input_len);
    let search_len = search.len_units();
    if search_len == 0 {
        return Some(pos);
    }
    if search_len > input_len {
        return None;
    }
    if matches!(
        (input.units(), search.units()),
        (StringUnits::Latin1(_), StringUnits::Wide(_))
    ) {
        return None;
    }
    let end = pos.saturating_add(search_len).min(input_len);
    if search_len == 1 {
        let needle = search.unit_at(0).expect("length 1");
        return match input.units() {
            StringUnits::Latin1(hay) => hay[..end].iter().rposition(|&b| u16::from(b) == needle),
            StringUnits::Wide(hay) => hay[..end].iter().rposition(|&u| u == needle),
        };
    }
    if let (Some(hay), Some(needle)) = (input.as_ascii(), search.as_ascii()) {
        return hay[..end].rfind(needle);
    }
    UnitPattern::from_js_string(search).find_in_units(input.units().subslice(0, end), 0, true)
}

pub(in super::super) fn split_code_units(
    input: &JsString,
    separator: &JsString,
    limit: usize,
) -> Vec<Value> {
    if limit == 0 {
        return Vec::new();
    }
    if separator.is_empty() {
        return input
            .code_units_iter()
            .take(limit)
            .map(|unit| Value::String(JsString::from_code_unit(unit)))
            .collect();
    }
    if let (Some(hay), Some(sep)) = (input.as_ascii(), separator.as_ascii()) {
        return hay
            .split(sep)
            .take(limit)
            .map(|part| Value::String(JsString::from(part)))
            .collect();
    }
    if matches!(
        (input.units(), separator.units()),
        (StringUnits::Latin1(_), StringUnits::Wide(_))
    ) {
        return vec![Value::String(input.clone())];
    }
    let pattern = UnitPattern::from_js_string(separator);
    let mut parts = Vec::new();
    let mut start = 0;
    let input_units = input.units();
    while parts.len() < limit {
        let Some(position) = pattern.find_in_units(input_units, start, false) else {
            break;
        };
        parts.push(Value::String(input.slice_units(start, position)));
        start = position + pattern.units.len();
    }
    if parts.len() < limit {
        parts.push(Value::String(input.slice_units(start, input.len_units())));
    }
    parts
}

pub(super) fn match_positions(
    input: &JsString,
    search: &JsString,
    first_only: bool,
) -> Vec<StringMatch> {
    let input_len = input.len_units();
    if search.is_empty() {
        let count = if first_only { 1 } else { input_len + 1 };
        return (0..count)
            .map(|position| StringMatch {
                start: position,
                end: position,
                matched: JsString::default(),
                captures: Vec::new(),
            })
            .collect();
    }
    if matches!(
        (input.units(), search.units()),
        (StringUnits::Latin1(_), StringUnits::Wide(_))
    ) {
        return Vec::new();
    }
    if first_only {
        return find(input, search, 0)
            .map(|start| StringMatch {
                start,
                end: start + search.len_units(),
                matched: search.clone(),
                captures: Vec::new(),
            })
            .into_iter()
            .collect();
    }
    if let (Some(hay), Some(needle)) = (input.as_ascii(), search.as_ascii()) {
        return hay
            .match_indices(needle)
            .map(|(start, _)| StringMatch {
                start,
                end: start + needle.len(),
                matched: search.clone(),
                captures: Vec::new(),
            })
            .collect();
    }
    let needle = UnitPattern::from_js_string(search);
    let mut matches = Vec::new();
    let mut start = 0;
    let input_units = input.units();
    while let Some(position) = needle.find_in_units(input_units, start, false) {
        let end = position + needle.units.len();
        matches.push(StringMatch {
            start: position,
            end,
            matched: search.clone(),
            captures: Vec::new(),
        });
        start = end;
    }
    matches
}

pub(super) fn replace_matches(
    input: JsString,
    matches: Vec<StringMatch>,
    replacement: Replacement,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let input_len = input.len_units();
    if matches.is_empty() {
        return Ok(Value::String(input));
    }
    let replacement_is_function = matches!(&replacement, Replacement::Function(_));
    if let Replacement::String(replacement) = &replacement
        && !replacement.contains_ascii(b'$')
    {
        super::preflight_literal_replacement_length(input_len, &matches, replacement)?;
    }
    let mut builder = JsStringBuilder::with_capacity(input_len);
    let mut length = 0usize;
    let mut copied_until = 0usize;
    let input_units = input.units();
    for matched in matches {
        // Generic exec results may report an out-of-range or overlapping index.
        let start = matched.start.min(input_len);
        let end = matched.end.min(input_len);
        if start < copied_until {
            continue;
        }
        length = super::checked_string_length(length, start - copied_until)?;
        builder.push_units_slice(input_units, copied_until, start);
        match &replacement {
            Replacement::Function(function) => {
                let text = super::functional_replacement(
                    (**function).clone(),
                    &matched,
                    input.clone(),
                    env,
                )?;
                if replacement_is_function {
                    length = super::checked_string_length(length, text.len_units())?;
                }
                builder.push_js_string(&text);
            }
            Replacement::String(replacement) => {
                if !replacement.contains_ascii(b'$') {
                    length = super::checked_string_length(length, replacement.len_units())?;
                    builder.push_js_string(replacement);
                } else {
                    let added = super::substitution_length(
                        replacement,
                        &matched.matched,
                        matched.start,
                        input_len,
                        &matched.captures,
                    )
                    .ok_or_else(super::invalid_string_length)?;
                    // Check before expanding potentially large prefix/suffix substitutions.
                    length = super::checked_string_length(length, added)?;
                    super::push_substitution(
                        &mut builder,
                        replacement,
                        &matched.matched,
                        matched.start,
                        input_units,
                        input_len,
                        &matched.captures,
                    );
                }
            }
        }
        copied_until = end;
    }
    super::checked_string_length(length, input_len - copied_until)?;
    builder.push_units_slice(input_units, copied_until, input_len);
    Ok(Value::String(builder.finish()))
}

#[cfg(test)]
#[path = "units_tests.rs"]
mod tests;
