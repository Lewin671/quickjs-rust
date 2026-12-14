//! Direct UTF-16 code-unit search, split, and replacement over [`JsString`]
//! (`Latin1(&[u8]) | Wide(&[u16])`) without allocating temporary subject buffers
//! or running per-call whole-string UTF-8 validation.
//!
//! Invariant: Latin-1 × Latin-1 searches operate directly on `&[u8]` code units
//! (using first/last byte scans with a linear mismatch budget that hands
//! periodic inputs to KMP), so every search stays O(N) worst case with zero
//! `as_ascii()` / `from_utf8` scans.

use super::kmp::UnitPattern;
use super::{JsString, Replacement, RuntimeError, StringMatch, Value};
use crate::{StringUnits, value::JsStringBuilder};

/// Searches `hay` forward for the first occurrence of non-empty `needle`.
///
/// Uses auto-vectorized byte scans on first/last bytes and hands periodic
/// inputs to KMP once inner comparisons exceed `hay.len()`, keeping worst-case
/// work linear in `hay.len() + needle.len()` with zero `from_utf8` validation.
fn find_latin1_bytes(hay: &[u8], needle: &[u8]) -> Option<usize> {
    let n = needle.len();
    if n == 0 {
        return Some(0);
    }
    if n > hay.len() {
        return None;
    }
    if n == 1 {
        let b0 = needle[0];
        return hay.iter().position(|&b| b == b0);
    }
    if n == 2 {
        let (b0, b1) = (needle[0], needle[1]);
        let limit = hay.len() - 1;
        let mut pos = 0;
        while let Some(rel) = hay[pos..limit].iter().position(|&b| b == b0) {
            let idx = pos + rel;
            if hay[idx + 1] == b1 {
                return Some(idx);
            }
            pos = idx + 1;
        }
        return None;
    }
    let first = needle[0];
    let last = needle[n - 1];
    let mid = &needle[1..n - 1];
    let limit = hay.len() - n + 1;
    // Verification work is bounded by the distance scanned so far, not by the
    // haystack length: repeated calls over one haystack (split, replaceAll)
    // then stay linear in total, with KMP taking over for periodic inputs.
    let mut work = 0usize;
    let mut pos = 0;
    while let Some(rel) = hay[pos..limit].iter().position(|&b| b == first) {
        let idx = pos + rel;
        if hay[idx + n - 1] == last {
            if &hay[idx + 1..idx + n - 1] == mid {
                return Some(idx);
            }
            work = work.saturating_add(n - 2);
            if work > idx + n {
                let units: Vec<u16> = needle.iter().map(|&b| u16::from(b)).collect();
                return UnitPattern::from_units(units).find_in_units(
                    StringUnits::Latin1(hay),
                    idx + 1,
                    false,
                );
            }
        }
        pos = idx + 1;
    }
    None
}

/// Searches `hay` backward for the last occurrence of non-empty `needle`.
///
/// Mirrors [`find_latin1_bytes`] with a linear KMP fallback for periodic inputs.
fn rfind_latin1_bytes(hay: &[u8], needle: &[u8]) -> Option<usize> {
    let n = needle.len();
    if n == 0 {
        return Some(hay.len());
    }
    if n > hay.len() {
        return None;
    }
    if n == 1 {
        let b0 = needle[0];
        return hay.iter().rposition(|&b| b == b0);
    }
    if n == 2 {
        let (b0, b1) = (needle[0], needle[1]);
        let mut end = hay.len();
        while let Some(rel) = hay[1..end].iter().rposition(|&b| b == b1) {
            let idx = rel;
            if hay[idx] == b0 {
                return Some(idx);
            }
            end = idx + 1;
        }
        return None;
    }
    let first = needle[0];
    let last = needle[n - 1];
    let mid = &needle[1..n - 1];
    let budget = hay.len();
    let mut work = 0usize;
    let mut end = hay.len();
    while let Some(rel) = hay[n - 1..end].iter().rposition(|&b| b == last) {
        let idx = rel;
        if hay[idx] == first {
            if &hay[idx + 1..idx + n - 1] == mid {
                return Some(idx);
            }
            work = work.saturating_add(n - 2);
            if work > budget {
                let units: Vec<u16> = needle.iter().map(|&b| u16::from(b)).collect();
                return UnitPattern::from_units(units).find_in_units(
                    StringUnits::Latin1(&hay[..idx + n - 1]),
                    0,
                    true,
                );
            }
        }
        end = idx + n - 1;
    }
    None
}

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
    if let (StringUnits::Latin1(hay), StringUnits::Latin1(needle)) = (input.units(), search.units())
    {
        return find_latin1_bytes(&hay[start..], needle).map(|offset| start + offset);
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
    if let (StringUnits::Latin1(hay), StringUnits::Latin1(needle)) = (input.units(), search.units())
    {
        return rfind_latin1_bytes(&hay[..end], needle);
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
        return match input.units() {
            StringUnits::Latin1(bytes) => {
                let count = bytes.len().min(limit);
                let mut parts = Vec::with_capacity(count);
                for &b in &bytes[..count] {
                    parts.push(Value::string(JsString::from_code_unit(u16::from(b))));
                }
                parts
            }
            StringUnits::Wide(units) => {
                let count = units.len().min(limit);
                let mut parts = Vec::with_capacity(count);
                for &u in &units[..count] {
                    parts.push(Value::string(JsString::from_code_unit(u)));
                }
                parts
            }
        };
    }
    if let (StringUnits::Latin1(hay), StringUnits::Latin1(sep)) = (input.units(), separator.units())
    {
        if sep.len() == 1 {
            let delim = sep[0];
            let mut parts = Vec::new();
            let mut start = 0;
            while parts.len() < limit {
                let Some(offset) = hay[start..].iter().position(|&b| b == delim) else {
                    break;
                };
                let position = start + offset;
                let piece = match position - start {
                    0 => JsString::default(),
                    1 => JsString::from_code_unit(u16::from(hay[start])),
                    _ => input.slice_units(start, position),
                };
                parts.push(Value::string(piece));
                start = position + 1;
            }
            if parts.len() < limit {
                let piece = match hay.len() - start {
                    0 => JsString::default(),
                    1 => JsString::from_code_unit(u16::from(hay[start])),
                    _ if start == 0 => input.clone(),
                    _ => input.slice_units(start, hay.len()),
                };
                parts.push(Value::string(piece));
            }
            return parts;
        }
        let mut parts = Vec::new();
        let mut start = 0;
        while parts.len() < limit {
            let Some(offset) = find_latin1_bytes(&hay[start..], sep) else {
                break;
            };
            let position = start + offset;
            let piece = match position - start {
                0 => JsString::default(),
                1 => JsString::from_code_unit(u16::from(hay[start])),
                _ => input.slice_units(start, position),
            };
            parts.push(Value::string(piece));
            start = position + sep.len();
        }
        if parts.len() < limit {
            let piece = match hay.len() - start {
                0 => JsString::default(),
                1 => JsString::from_code_unit(u16::from(hay[start])),
                _ if start == 0 => input.clone(),
                _ => input.slice_units(start, hay.len()),
            };
            parts.push(Value::string(piece));
        }
        return parts;
    }
    if matches!(
        (input.units(), separator.units()),
        (StringUnits::Latin1(_), StringUnits::Wide(_))
    ) {
        return vec![Value::string(input.clone())];
    }
    let pattern = UnitPattern::from_js_string(separator);
    let mut parts = Vec::new();
    let mut start = 0;
    let input_units = input.units();
    while parts.len() < limit {
        let Some(position) = pattern.find_in_units(input_units, start, false) else {
            break;
        };
        parts.push(Value::string(input.slice_units(start, position)));
        start = position + pattern.units.len();
    }
    if parts.len() < limit {
        parts.push(Value::string(input.slice_units(start, input.len_units())));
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
    if let (StringUnits::Latin1(hay), StringUnits::Latin1(needle)) = (input.units(), search.units())
    {
        let mut matches = Vec::new();
        let mut start = 0;
        while let Some(offset) = find_latin1_bytes(&hay[start..], needle) {
            let position = start + offset;
            let end = position + needle.len();
            matches.push(StringMatch {
                start: position,
                end,
                matched: search.clone(),
                captures: Vec::new(),
            });
            start = end;
        }
        return matches;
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
        return Ok(Value::string(input));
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
    Ok(Value::string(builder.finish()))
}

#[cfg(test)]
#[path = "units_tests.rs"]
mod tests;
