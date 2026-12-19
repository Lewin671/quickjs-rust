use crate::value::JsStringBuilder;
use crate::{JsString, RuntimeError};
use qjs_unicode as unicode;

pub(crate) fn validate_regexp_init(
    source: &JsString,
    flags: &JsString,
) -> Result<(), RuntimeError> {
    validate_regexp_init_with_stack_window(source, flags, None)
}

pub(crate) fn validate_regexp_init_with_stack_window(
    source: &JsString,
    flags: &JsString,
    stack_window: Option<(usize, usize)>,
) -> Result<(), RuntimeError> {
    validate_regexp_flags(flags)?;
    if flags.is_empty() && is_fast_non_unicode_bmp_literal_source(source) {
        return Ok(());
    }
    let unicode_sets = flags.contains_ascii(b'v');
    validate_regexp_pattern(
        source,
        flags.contains_ascii(b'u') || unicode_sets,
        unicode_sets,
        stack_window,
    )
}

pub(super) fn pattern_units(source: &JsString, unicode: bool) -> Vec<u32> {
    let units = source.units();
    if !unicode {
        return units.iter().map(u32::from).collect();
    }
    let mut out = Vec::with_capacity(units.len());
    let mut index = 0;
    while let Some((cp, next)) = units.code_point_step_at(index) {
        out.push(cp);
        index = next;
    }
    out
}

#[inline]
const fn u(ch: char) -> u32 {
    ch as u32
}

#[inline]
fn to_digit(cp: u32, radix: u32) -> Option<u32> {
    char::from_u32(cp)?.to_digit(radix)
}

#[inline]
fn is_ascii_digit(cp: u32) -> bool {
    (u('0')..=u('9')).contains(&cp)
}

#[inline]
fn is_ascii_hexdigit(cp: u32) -> bool {
    is_ascii_digit(cp) || (u('a')..=u('f')).contains(&cp) || (u('A')..=u('F')).contains(&cp)
}

#[inline]
fn is_ascii_alphabetic(cp: u32) -> bool {
    (u('a')..=u('z')).contains(&cp) || (u('A')..=u('Z')).contains(&cp)
}

fn is_fast_non_unicode_bmp_literal_source(source: &JsString) -> bool {
    let mut iter = source.units().iter();
    let Some(first) = iter.next() else {
        return false;
    };
    match (
        first,
        iter.next(),
        iter.next(),
        iter.next(),
        iter.next(),
        iter.next(),
    ) {
        (unit, None, None, None, None, None) => is_fast_single_regexp_atom(unit),
        (0x005C, Some(unit), None, None, None, None) => is_fast_escaped_regexp_atom(unit),
        (0x0061, Some(0x005C), Some(unit), None, None, None) => is_fast_escaped_regexp_atom(unit),
        (0x006E, Some(0x006E), Some(0x006E), Some(0x006E), Some(unit), None) => {
            is_fast_single_regexp_atom(unit)
        }
        _ => false,
    }
}

fn is_fast_single_regexp_atom(unit: u16) -> bool {
    !matches!(
        unit,
        0x000A
            | 0x000D
            | 0x2028
            | 0x2029
            | 0x002A
            | 0x002F
            | 0x005C
            | 0x002B
            | 0x003F
            | 0x0028
            | 0x0029
            | 0x005B
            | 0x005D
            | 0x007B
            | 0x007D
    )
}

fn is_fast_escaped_regexp_atom(unit: u16) -> bool {
    !matches!(unit, 0x000A | 0x000D | 0x2028 | 0x2029)
}

fn validate_regexp_flags(flags: &JsString) -> Result<(), RuntimeError> {
    let mut seen = 0u8;
    for unit in flags.units().iter() {
        let bit = match unit {
            0x0064 => 1 << 0, // d
            0x0067 => 1 << 1, // g
            0x0069 => 1 << 2, // i
            0x006D => 1 << 3, // m
            0x0073 => 1 << 4, // s
            0x0075 => 1 << 5, // u
            0x0076 => 1 << 6, // v
            0x0079 => 1 << 7, // y
            _ => return Err(regexp_syntax_error("invalid regular expression flags")),
        };
        if (seen & bit) != 0 {
            return Err(regexp_syntax_error("invalid regular expression flags"));
        }
        seen |= bit;
    }
    const U_AND_V: u8 = (1 << 5) | (1 << 6);
    if (seen & U_AND_V) == U_AND_V {
        return Err(regexp_syntax_error("invalid regular expression flags"));
    }
    Ok(())
}

const MAX_REGEXP_DEPTH: usize = 512;

fn validate_regexp_pattern(
    source: &JsString,
    unicode: bool,
    unicode_sets: bool,
    stack_window: Option<(usize, usize)>,
) -> Result<(), RuntimeError> {
    let pattern = pattern_units(source, unicode);
    validate_nesting_depth(&pattern)?;
    let capture_count = regexp_capture_count(&pattern);
    if capture_count > super::compiler::MAX_CAPTURES {
        return Err(regexp_syntax_error("too many capturing groups"));
    }
    validate_named_group_definitions(&pattern)?;
    validate_named_group_references(&pattern, unicode)?;
    validate_pattern_range(
        &pattern,
        0,
        pattern.len(),
        unicode,
        unicode_sets,
        capture_count,
        0,
        stack_window,
    )
}

fn validate_nesting_depth(pattern: &[u32]) -> Result<(), RuntimeError> {
    let mut index = 0;
    let mut in_class = false;
    let mut group_depth = 0usize;
    while index < pattern.len() {
        match pattern[index] {
            0x005C => index += 2,
            0x005B if !in_class => {
                in_class = true;
                index += 1;
            }
            0x005D if in_class => {
                in_class = false;
                index += 1;
            }
            0x0028 if !in_class => {
                group_depth += 1;
                if group_depth > MAX_REGEXP_DEPTH {
                    return Err(regexp_syntax_error(
                        "regular expression group nesting depth exceeded",
                    ));
                }
                index += 1;
            }
            0x0029 if !in_class => {
                group_depth = group_depth.saturating_sub(1);
                index += 1;
            }
            _ => index += 1,
        }
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn validate_pattern_range(
    pattern: &[u32],
    start: usize,
    end: usize,
    unicode: bool,
    unicode_sets: bool,
    capture_count: usize,
    depth: usize,
    _stack_window: Option<(usize, usize)>,
) -> Result<(), RuntimeError> {
    let mut work = vec![(start, end, depth)];
    while let Some((range_start, range_end, range_depth)) = work.pop() {
        if range_depth > MAX_REGEXP_DEPTH {
            return Err(regexp_syntax_error(
                "regular expression group nesting depth exceeded",
            ));
        }
        validate_pattern_range_step(
            pattern,
            range_start,
            range_end,
            unicode,
            unicode_sets,
            capture_count,
            range_depth,
            &mut work,
        )?;
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn validate_pattern_range_step(
    pattern: &[u32],
    start: usize,
    end: usize,
    unicode: bool,
    unicode_sets: bool,
    capture_count: usize,
    depth: usize,
    work: &mut Vec<(usize, usize, usize)>,
) -> Result<(), RuntimeError> {
    let mut index = start;
    let mut has_atom = false;
    while index < end {
        match pattern[index] {
            0x005C => {
                if index + 1 >= end {
                    return Err(regexp_syntax_error("invalid regular expression pattern"));
                }
                if pattern[index + 1] == u('u') && pattern.get(index + 2) == Some(&u('{')) {
                    if unicode {
                        index = validate_braced_unicode_escape(pattern, index + 2)?;
                        has_atom = true;
                        continue;
                    }
                    if let Some(end) = braced_escape_end(pattern, index + 2) {
                        index = end + 1;
                        has_atom = true;
                        continue;
                    }
                }
                if unicode && matches!(pattern[index + 1], 0x0070 | 0x0050) {
                    let end = validate_property_escape(pattern, index, unicode_sets)?;
                    index = end;
                    has_atom = true;
                    continue;
                }
                if unicode
                    && let Some(next) =
                        validate_unicode_decimal_escape(pattern, index, capture_count, true)?
                {
                    index = next;
                    has_atom = true;
                    continue;
                }
                if unicode {
                    index = validate_unicode_escape(pattern, index, false)?;
                    has_atom = true;
                    continue;
                }
                index += 2;
                has_atom = true;
            }
            0x005B => {
                let Some(end) = class_end(pattern, index) else {
                    return Err(regexp_syntax_error("invalid regular expression pattern"));
                };
                validate_class_ranges(pattern, index + 1, end, unicode, unicode_sets)?;
                index = end + 1;
                has_atom = true;
            }
            0x005D if unicode => {
                return Err(regexp_syntax_error("invalid regular expression pattern"));
            }
            0x0028 => {
                let Some(end) = group_end(pattern, index) else {
                    return Err(regexp_syntax_error("invalid regular expression pattern"));
                };
                let body_start = group_body_start(pattern, index)?;
                work.push((body_start, end, depth + 1));
                if (is_lookbehind_group(pattern, index)
                    || (unicode && is_lookahead_group(pattern, index)))
                    && pattern
                        .get(end + 1)
                        .is_some_and(|&next| matches!(next, 0x002A | 0x002B | 0x003F | 0x007B))
                {
                    return Err(regexp_syntax_error("invalid regular expression pattern"));
                }
                index = end + 1;
                has_atom = true;
            }
            0x0029 if unicode => {
                return Err(regexp_syntax_error("invalid regular expression pattern"));
            }
            0x007D if unicode => {
                return Err(regexp_syntax_error("invalid regular expression pattern"));
            }
            0x003F | 0x002A | 0x002B if !has_atom => {
                return Err(regexp_syntax_error("invalid regular expression pattern"));
            }
            0x003F | 0x002A | 0x002B => {
                index += 1;
                if pattern.get(index) == Some(&u('?')) {
                    index += 1;
                }
                has_atom = false;
            }
            0x007B => match counted_quantifier_bounds(pattern, index) {
                Some((min, Some(max), _)) if min > max => {
                    return Err(regexp_syntax_error("invalid regular expression pattern"));
                }
                Some((_min, _max, next)) if has_atom => {
                    index = next;
                    if pattern.get(index) == Some(&u('?')) {
                        index += 1;
                    }
                    has_atom = false;
                }
                Some(_) => {
                    return Err(regexp_syntax_error("invalid regular expression pattern"));
                }
                None if unicode => {
                    return Err(regexp_syntax_error("invalid regular expression pattern"));
                }
                None => {
                    index += 1;
                    has_atom = true;
                }
            },
            _ => {
                index += 1;
                has_atom = true;
            }
        }
    }
    Ok(())
}

fn group_body_start(pattern: &[u32], start: usize) -> Result<usize, RuntimeError> {
    if pattern.get(start + 1) != Some(&u('?')) {
        return Ok(start + 1);
    }
    match pattern.get(start + 2).copied() {
        Some(0x003A | 0x003D | 0x0021) => Ok(start + 3),
        Some(0x003C) if matches!(pattern.get(start + 3).copied(), Some(0x003D | 0x0021)) => {
            Ok(start + 4)
        }
        Some(0x003C) => validate_group_name(pattern, start + 3).map(|(body_start, _)| body_start),
        _ => Ok(start + 1),
    }
}

fn regexp_capture_count(pattern: &[u32]) -> usize {
    let mut count = 0;
    let mut index = 0;
    while index < pattern.len() {
        match pattern[index] {
            0x005C => index += 2,
            0x005B => {
                index = class_end(pattern, index).map_or(pattern.len(), |end| end + 1);
            }
            0x0028 if is_capturing_group(pattern, index) => {
                count += 1;
                index += 1;
            }
            _ => index += 1,
        }
    }
    count
}

fn is_capturing_group(pattern: &[u32], index: usize) -> bool {
    if pattern.get(index + 1) != Some(&u('?')) {
        return true;
    }
    match pattern.get(index + 2).copied() {
        Some(0x003A | 0x003D | 0x0021) => false,
        Some(0x003C) => !matches!(pattern.get(index + 3).copied(), Some(0x003D | 0x0021)),
        _ => true,
    }
}

fn class_end(pattern: &[u32], start: usize) -> Option<usize> {
    let mut index = start + 1;
    while index < pattern.len() {
        match pattern[index] {
            0x005C => index += 2,
            0x005D => return Some(index),
            _ => index += 1,
        }
    }
    None
}

fn validate_class_ranges(
    pattern: &[u32],
    start: usize,
    end: usize,
    unicode: bool,
    unicode_sets: bool,
) -> Result<(), RuntimeError> {
    let mut index = start;
    while index < end {
        if unicode_sets
            && index + 1 < end
            && pattern[index] == pattern[index + 1]
            && is_unicode_sets_double_punctuator_char(pattern[index])
        {
            return Err(regexp_syntax_error("invalid regular expression pattern"));
        }

        let member = class_member(pattern, index, unicode, unicode_sets)?;

        if member.end < end && pattern[member.end] == u('-') && member.end + 1 < end {
            let range = class_member(pattern, member.end + 1, unicode, unicode_sets)?;
            match (member.value, range.value) {
                (Some(low), Some(high)) => {
                    if low > high {
                        return Err(regexp_syntax_error("invalid regular expression pattern"));
                    }
                    index = range.end;
                    continue;
                }
                _ if unicode => {
                    return Err(regexp_syntax_error("invalid regular expression pattern"));
                }
                _ => {}
            }
        }

        index = member.end;
    }
    Ok(())
}

struct ClassMember {
    end: usize,
    value: Option<u32>,
}

fn class_member(
    pattern: &[u32],
    index: usize,
    unicode: bool,
    unicode_sets: bool,
) -> Result<ClassMember, RuntimeError> {
    if pattern[index] != u('\\') {
        if unicode_sets && is_unicode_sets_reserved_class_char(pattern[index]) {
            return Err(regexp_syntax_error("invalid regular expression pattern"));
        }
        return Ok(ClassMember {
            end: index + 1,
            value: Some(pattern[index]),
        });
    }
    match pattern.get(index + 1).copied() {
        Some(0x0064 | 0x0044 | 0x0073 | 0x0053 | 0x0077 | 0x0057) => Ok(ClassMember {
            end: index + 2,
            value: None,
        }),
        Some(0x0070 | 0x0050) if unicode => {
            let end = validate_property_escape(pattern, index, unicode_sets)?;
            Ok(ClassMember { end, value: None })
        }
        _ => {
            let end = if unicode {
                validate_unicode_escape(pattern, index, true)?
            } else {
                class_escape_end(pattern, index)
            };
            Ok(ClassMember {
                end,
                value: class_escape_value(pattern, index, end, unicode),
            })
        }
    }
}

fn class_escape_value(pattern: &[u32], index: usize, end: usize, unicode: bool) -> Option<u32> {
    let escaped = *pattern.get(index + 1)?;
    match escaped {
        0x0062 => Some(0x08),
        0x0066 => Some(0x0c),
        0x006E => Some(0x0a),
        0x0072 => Some(0x0d),
        0x0074 => Some(0x09),
        0x0076 => Some(0x0b),
        0x0063 if end == index + 3 => pattern.get(index + 2).map(|&cp| cp % 32),
        0x0030 if end == index + 2 => Some(0),
        0x0078 if end == index + 4 => hex_code_units(pattern, index + 2, 2),
        0x0075 if unicode && pattern.get(index + 2) == Some(&u('{')) => {
            braced_code_point(pattern, index + 2)
        }
        0x0075 if unicode && end == index + 6 => {
            let first = hex_code_units(pattern, index + 2, 4)?;
            Some(first)
        }
        0x0075 if end == index + 6 => hex_code_units(pattern, index + 2, 4).or(Some(u('u'))),
        _ if !unicode && end > index + 2 => octal_code_units(pattern, index + 1, end),
        _ => Some(escaped),
    }
}

fn hex_code_units(pattern: &[u32], start: usize, digits: usize) -> Option<u32> {
    let mut value = 0u32;
    for offset in 0..digits {
        value = value * 16 + to_digit(*pattern.get(start + offset)?, 16)?;
    }
    Some(value)
}

fn braced_code_point(pattern: &[u32], brace: usize) -> Option<u32> {
    let mut value = 0u32;
    let mut index = brace + 1;
    while pattern.get(index).is_some_and(|&cp| cp != u('}')) {
        value = value
            .checked_mul(16)?
            .checked_add(to_digit(*pattern.get(index)?, 16)?)?;
        index += 1;
    }
    Some(value)
}

fn octal_code_units(pattern: &[u32], start: usize, end: usize) -> Option<u32> {
    let mut value = 0u32;
    for index in start..end {
        value = value * 8 + to_digit(*pattern.get(index)?, 8)?;
    }
    Some(value)
}

fn is_unicode_sets_reserved_class_char(cp: u32) -> bool {
    matches!(
        cp,
        0x0028 | 0x0029 | 0x005B | 0x005D | 0x007B | 0x007D | 0x002F | 0x002D | 0x007C
    )
}

fn is_unicode_sets_double_punctuator_char(cp: u32) -> bool {
    matches!(
        cp,
        0x0026
            | 0x0021
            | 0x0023
            | 0x0024
            | 0x0025
            | 0x002A
            | 0x002B
            | 0x002C
            | 0x002E
            | 0x003A
            | 0x003B
            | 0x003C
            | 0x003D
            | 0x003E
            | 0x003F
            | 0x0040
            | 0x005E
            | 0x0060
            | 0x007E
    )
}

fn validate_unicode_decimal_escape(
    pattern: &[u32],
    start: usize,
    capture_count: usize,
    allow_backreference: bool,
) -> Result<Option<usize>, RuntimeError> {
    let Some(&first) = pattern.get(start + 1) else {
        return Ok(None);
    };
    if !is_ascii_digit(first) {
        return Ok(None);
    }
    if first == u('0') {
        if pattern.get(start + 2).copied().is_some_and(is_ascii_digit) {
            return Err(regexp_syntax_error("invalid regular expression pattern"));
        }
        return Ok(Some(start + 2));
    }
    let mut index = start + 1;
    let mut value = 0usize;
    while let Some(digit) = pattern
        .get(index)
        .copied()
        .filter(|&cp| is_ascii_digit(cp))
        .and_then(|cp| to_digit(cp, 10))
    {
        value = value.saturating_mul(10).saturating_add(digit as usize);
        index += 1;
    }
    if allow_backreference && value <= capture_count {
        return Ok(Some(index));
    }
    Err(regexp_syntax_error("invalid regular expression pattern"))
}

fn validate_property_escape(
    pattern: &[u32],
    start: usize,
    unicode_sets: bool,
) -> Result<usize, RuntimeError> {
    if pattern.get(start + 2) != Some(&u('{')) {
        return Err(regexp_syntax_error("invalid regular expression pattern"));
    }
    let Some(close) = braced_escape_end(pattern, start + 2) else {
        return Err(regexp_syntax_error("invalid regular expression pattern"));
    };
    let mut body = String::with_capacity(close - (start + 3));
    for &cp in &pattern[start + 3..close] {
        if cp >= 0x80 {
            return Err(regexp_syntax_error("invalid regular expression pattern"));
        }
        body.push(cp as u8 as char);
    }
    if unicode_sets && pattern.get(start + 1) == Some(&u('p')) && body == "RGI_Emoji" {
        return Ok(close + 1);
    }
    if unicode::resolve_property(&body).is_none() {
        return Err(regexp_syntax_error("invalid regular expression pattern"));
    }
    Ok(close + 1)
}

fn class_escape_end(pattern: &[u32], start: usize) -> usize {
    if pattern.get(start + 1) == Some(&u('u')) {
        return (start + 6).min(pattern.len());
    }
    if pattern.get(start + 1) == Some(&u('x'))
        && pattern
            .get(start + 2)
            .copied()
            .is_some_and(is_ascii_hexdigit)
        && pattern
            .get(start + 3)
            .copied()
            .is_some_and(is_ascii_hexdigit)
    {
        return (start + 4).min(pattern.len());
    }
    if pattern.get(start + 1) == Some(&u('c'))
        && pattern
            .get(start + 2)
            .copied()
            .is_some_and(|cp| is_ascii_alphabetic(cp) || is_ascii_digit(cp) || cp == u('_'))
    {
        return (start + 3).min(pattern.len());
    }
    if let Some(first) = pattern.get(start + 1).and_then(|&cp| to_digit(cp, 8)) {
        let max_digits = if first <= 3 { 3 } else { 2 };
        let mut index = start + 1;
        let mut digit_count = 0;
        while digit_count < max_digits
            && pattern
                .get(index)
                .is_some_and(|&cp| to_digit(cp, 8).is_some())
        {
            index += 1;
            digit_count += 1;
        }
        return index;
    }
    (start + 2).min(pattern.len())
}

fn validate_braced_unicode_escape(
    pattern: &[u32],
    brace_index: usize,
) -> Result<usize, RuntimeError> {
    let mut cursor = brace_index + 1;
    let mut value: u32 = 0;
    let mut digits = 0;
    while let Some(&cp) = pattern.get(cursor) {
        if cp == u('}') {
            break;
        }
        let Some(digit) = to_digit(cp, 16) else {
            return Err(regexp_syntax_error(
                "invalid Unicode escape in regular expression",
            ));
        };
        value = value.saturating_mul(16).saturating_add(digit);
        if value > 0x10_FFFF {
            return Err(regexp_syntax_error(
                "invalid Unicode escape in regular expression",
            ));
        }
        digits += 1;
        cursor += 1;
    }
    if digits == 0 || pattern.get(cursor) != Some(&u('}')) {
        return Err(regexp_syntax_error(
            "invalid Unicode escape in regular expression",
        ));
    }
    Ok(cursor + 1)
}

fn braced_escape_end(pattern: &[u32], start: usize) -> Option<usize> {
    let mut index = start + 1;
    while index < pattern.len() {
        if pattern[index] == u('}') {
            return Some(index);
        }
        index += 1;
    }
    None
}

fn group_end(pattern: &[u32], start: usize) -> Option<usize> {
    let mut depth = 1;
    let mut index = start + 1;
    while index < pattern.len() {
        match pattern[index] {
            0x005C => index += 2,
            0x005B => index = class_end(pattern, index)? + 1,
            0x0028 => {
                depth += 1;
                index += 1;
            }
            0x0029 => {
                depth -= 1;
                if depth == 0 {
                    return Some(index);
                }
                index += 1;
            }
            _ => index += 1,
        }
    }
    None
}

fn counted_quantifier_bounds(
    pattern: &[u32],
    start: usize,
) -> Option<(usize, Option<usize>, usize)> {
    let mut index = start + 1;
    let mut min = 0usize;
    let mut has_min = false;
    while pattern.get(index).copied().is_some_and(is_ascii_digit) {
        min = min
            .checked_mul(10)?
            .checked_add(to_digit(pattern[index], 10)? as usize)?;
        has_min = true;
        index += 1;
    }
    if !has_min {
        return None;
    }
    if pattern.get(index) == Some(&u('}')) {
        return Some((min, Some(min), index + 1));
    }
    if pattern.get(index) != Some(&u(',')) {
        return None;
    }
    index += 1;
    let mut max = 0usize;
    let mut has_max = false;
    while pattern.get(index).copied().is_some_and(is_ascii_digit) {
        max = max
            .checked_mul(10)?
            .checked_add(to_digit(pattern[index], 10)? as usize)?;
        has_max = true;
        index += 1;
    }
    if pattern.get(index) != Some(&u('}')) {
        return None;
    }
    Some((min, has_max.then_some(max), index + 1))
}

fn is_lookbehind_group(pattern: &[u32], index: usize) -> bool {
    pattern.get(index + 1) == Some(&u('?'))
        && pattern.get(index + 2) == Some(&u('<'))
        && matches!(pattern.get(index + 3).copied(), Some(0x003D | 0x0021))
}

fn is_lookahead_group(pattern: &[u32], index: usize) -> bool {
    pattern.get(index + 1) == Some(&u('?'))
        && matches!(pattern.get(index + 2).copied(), Some(0x003D | 0x0021))
}

fn validate_unicode_escape(
    pattern: &[u32],
    index: usize,
    in_class: bool,
) -> Result<usize, RuntimeError> {
    match pattern.get(index + 1).copied() {
        Some(
            0x005E | 0x0024 | 0x005C | 0x002E | 0x002A | 0x002B | 0x003F | 0x0028 | 0x0029 | 0x005B
            | 0x005D | 0x007B | 0x007D | 0x007C | 0x002F,
        ) => Ok(index + 2),
        Some(0x002D) if in_class => Ok(index + 2),
        Some(
            0x0064 | 0x0044 | 0x0073 | 0x0053 | 0x0077 | 0x0057 | 0x0066 | 0x006E | 0x0072 | 0x0074
            | 0x0076 | 0x0062,
        ) => Ok(index + 2),
        Some(0x0042) if !in_class => Ok(index + 2),
        Some(0x0030) if !pattern.get(index + 2).copied().is_some_and(is_ascii_digit) => {
            Ok(index + 2)
        }
        Some(0x0063) => pattern
            .get(index + 2)
            .copied()
            .filter(|&cp| is_ascii_alphabetic(cp))
            .map(|_| index + 3)
            .ok_or_else(|| regexp_syntax_error("invalid regular expression pattern")),
        Some(0x0078) => {
            if pattern
                .get(index + 2)
                .copied()
                .is_some_and(is_ascii_hexdigit)
                && pattern
                    .get(index + 3)
                    .copied()
                    .is_some_and(is_ascii_hexdigit)
            {
                Ok(index + 4)
            } else {
                Err(regexp_syntax_error("invalid regular expression pattern"))
            }
        }
        Some(0x0075) if pattern.get(index + 2) == Some(&u('{')) => {
            validate_braced_unicode_escape(pattern, index + 2)
        }
        Some(0x0075) => {
            if (0..4).all(|offset| {
                pattern
                    .get(index + 2 + offset)
                    .copied()
                    .is_some_and(is_ascii_hexdigit)
            }) {
                Ok(index + 6)
            } else {
                Err(regexp_syntax_error("invalid regular expression pattern"))
            }
        }
        Some(0x006B) if !in_class => Ok(index + 2),
        _ => Err(regexp_syntax_error("invalid regular expression pattern")),
    }
}

fn validate_named_group_definitions(pattern: &[u32]) -> Result<(), RuntimeError> {
    let mut index = 0;
    let mut in_class = false;
    let mut seen_names: Vec<JsString> = Vec::new();
    while index < pattern.len() {
        match pattern[index] {
            0x005C => index += 2,
            0x005B => {
                in_class = true;
                index += 1;
            }
            0x005D => {
                in_class = false;
                index += 1;
            }
            0x0028
                if !in_class
                    && pattern.get(index + 1) == Some(&u('?'))
                    && pattern.get(index + 2) == Some(&u('<'))
                    && !matches!(pattern.get(index + 3).copied(), Some(0x003D | 0x0021)) =>
            {
                let (next, name) = validate_group_name(pattern, index + 3)?;
                if seen_names.contains(&name) {
                    return Err(invalid_group_name());
                }
                seen_names.push(name);
                index = next;
            }
            _ => index += 1,
        }
    }
    Ok(())
}

fn validate_group_name(pattern: &[u32], start: usize) -> Result<(usize, JsString), RuntimeError> {
    let mut index = start;
    let mut is_first = true;
    let mut name = JsStringBuilder::new();
    loop {
        match pattern.get(index).copied() {
            None => return Err(invalid_group_name()),
            Some(0x003E) if is_first => return Err(invalid_group_name()),
            Some(0x003E) => return Ok((index + 1, name.finish())),
            Some(0x005C) => {
                let (code_point, next) = group_name_unicode_escape(pattern, index)?;
                check_group_name_char(code_point, is_first)?;
                name.push_code_point(code_point);
                is_first = false;
                index = next;
            }
            Some(cp) => {
                let (code_point, next) = if (0xD800..=0xDBFF).contains(&cp)
                    && let Some(&low) = pattern.get(index + 1)
                    && (0xDC00..=0xDFFF).contains(&low)
                {
                    (0x10000 + ((cp - 0xD800) << 10) + (low - 0xDC00), index + 2)
                } else {
                    (cp, index + 1)
                };
                check_group_name_char(code_point, is_first)?;
                name.push_code_point(code_point);
                is_first = false;
                index = next;
            }
        }
    }
}

fn check_group_name_char(code_point: u32, is_first: bool) -> Result<(), RuntimeError> {
    const DOLLAR: u32 = 0x24;
    const UNDERSCORE: u32 = 0x5f;
    const ZWNJ: u32 = 0x200c;
    const ZWJ: u32 = 0x200d;
    let ok = if is_first {
        code_point == DOLLAR || code_point == UNDERSCORE || unicode::is_id_start(code_point)
    } else {
        code_point == DOLLAR
            || code_point == UNDERSCORE
            || code_point == ZWNJ
            || code_point == ZWJ
            || unicode::is_id_continue(code_point)
    };
    if ok {
        Ok(())
    } else {
        Err(invalid_group_name())
    }
}

fn group_name_unicode_escape(pattern: &[u32], index: usize) -> Result<(u32, usize), RuntimeError> {
    if pattern.get(index + 1) != Some(&u('u')) {
        return Err(invalid_group_name());
    }
    if pattern.get(index + 2) == Some(&u('{')) {
        let mut cursor = index + 3;
        let mut value: u32 = 0;
        let mut digits = 0;
        while let Some(&cp) = pattern.get(cursor) {
            if cp == u('}') {
                break;
            }
            let digit = to_digit(cp, 16).ok_or_else(invalid_group_name)?;
            value = value
                .checked_mul(16)
                .and_then(|value| value.checked_add(digit))
                .filter(|value| *value <= 0x10_ffff)
                .ok_or_else(invalid_group_name)?;
            digits += 1;
            cursor += 1;
        }
        if digits == 0 || pattern.get(cursor) != Some(&u('}')) {
            return Err(invalid_group_name());
        }
        return Ok((value, cursor + 1));
    }
    let high = read_four_hex(pattern, index + 2)?;
    if (0xd800..=0xdbff).contains(&high)
        && pattern.get(index + 6) == Some(&u('\\'))
        && pattern.get(index + 7) == Some(&u('u'))
        && let Ok(low) = read_four_hex(pattern, index + 8)
        && (0xdc00..=0xdfff).contains(&low)
    {
        let code_point = 0x10000 + ((high - 0xd800) << 10) + (low - 0xdc00);
        return Ok((code_point, index + 12));
    }
    Ok((high, index + 6))
}

fn read_four_hex(pattern: &[u32], start: usize) -> Result<u32, RuntimeError> {
    let mut value = 0u32;
    for offset in 0..4 {
        let digit = pattern
            .get(start + offset)
            .and_then(|&cp| to_digit(cp, 16))
            .ok_or_else(invalid_group_name)?;
        value = value * 16 + digit;
    }
    Ok(value)
}

fn invalid_group_name() -> RuntimeError {
    regexp_syntax_error("invalid regular expression group name")
}

fn validate_named_group_references(pattern: &[u32], unicode: bool) -> Result<(), RuntimeError> {
    let names = collect_named_group_names(pattern);
    let treat_k_as_reference = unicode || !names.is_empty();
    if !treat_k_as_reference {
        return Ok(());
    }

    let mut index = 0;
    let mut in_class = false;
    while index < pattern.len() {
        match pattern[index] {
            0x005C if !in_class && pattern.get(index + 1) == Some(&u('k')) => {
                if pattern.get(index + 2) != Some(&u('<')) {
                    return Err(regexp_syntax_error("invalid regular expression pattern"));
                }
                let (next, name) = validate_group_name(pattern, index + 3)
                    .map_err(|_| regexp_syntax_error("invalid regular expression pattern"))?;
                if !names.contains(&name) {
                    return Err(regexp_syntax_error("invalid regular expression pattern"));
                }
                index = next;
            }
            0x005C => index += 2,
            0x005B => {
                in_class = true;
                index += 1;
            }
            0x005D => {
                in_class = false;
                index += 1;
            }
            _ => index += 1,
        }
    }
    Ok(())
}

fn collect_named_group_names(pattern: &[u32]) -> Vec<JsString> {
    let mut names = Vec::new();
    let mut index = 0;
    let mut in_class = false;
    while index < pattern.len() {
        match pattern[index] {
            0x005C => index += 2,
            0x005B => {
                in_class = true;
                index += 1;
            }
            0x005D => {
                in_class = false;
                index += 1;
            }
            0x0028
                if !in_class
                    && pattern.get(index + 1) == Some(&u('?'))
                    && pattern.get(index + 2) == Some(&u('<'))
                    && !matches!(pattern.get(index + 3).copied(), Some(0x003D | 0x0021)) =>
            {
                if let Ok((next, name)) = validate_group_name(pattern, index + 3) {
                    names.push(name);
                    index = next;
                } else {
                    index += 1;
                }
            }
            _ => index += 1,
        }
    }
    names
}

fn regexp_syntax_error(message: &str) -> RuntimeError {
    RuntimeError {
        thrown: None,
        message: format!("SyntaxError: {message}"),
    }
}

#[cfg(test)]
mod tests {
    use super::validate_regexp_init;
    use crate::JsString;

    fn accepts(source: &str, flags: &str) {
        assert!(
            validate_regexp_init(&JsString::from(source), &JsString::from(flags)).is_ok(),
            "expected /{source}/{flags} to be valid"
        );
    }

    fn rejects(source: &str, flags: &str) {
        assert!(
            validate_regexp_init(&JsString::from(source), &JsString::from(flags)).is_err(),
            "expected /{source}/{flags} to be a SyntaxError"
        );
    }

    #[test]
    fn rejects_braced_quantifier_without_atom() {
        rejects("{2}", "");
        rejects("{2,}", "");
        rejects("{2,4}", "");
        rejects("{2}", "u");
        accepts("{", "");
        accepts("a{", "");
        accepts("x{2}", "");
        accepts("]", "");
        accepts(")", "");
        rejects("]", "u");
        rejects(")", "u");
    }

    #[test]
    fn rejects_quantified_lookbehind() {
        rejects(".(?<=.)?", "");
        rejects(".(?<=.)*", "");
        rejects(".(?<!.)+", "");
        rejects(".(?<=.){2}", "u");
        accepts(".(?=.)?", "");
        accepts("(?<=a)b", "");
    }

    #[test]
    fn rejects_invalid_unicode_identity_escapes() {
        rejects("\\M", "u");
        rejects("\\a", "u");
        rejects("\\c0", "u");
        rejects("\\c", "u");
        rejects("\\x", "u");
        rejects("\\x1", "u");
        rejects("\\u", "u");
        rejects("\\u1", "u");
        rejects("\\u12", "u");
        rejects("\\u123", "u");
        rejects("\\u{", "u");
        rejects("\\u{}", "u");
        rejects("[\\M]", "u");
        rejects("[\\a]", "u");
        rejects("[\\B]", "u");
        rejects("[\\c]", "u");
        rejects("[\\c0]", "u");
        rejects("[\\x]", "u");
        rejects("[\\x1]", "u");
        rejects("[\\u]", "u");
        rejects("[\\u1]", "u");
        rejects("[\\u12]", "u");
        rejects("[\\u123]", "u");
        rejects("[\\u{]", "u");
        rejects("[\\u{}]", "u");
        accepts("\\M", "");
        accepts("\\cA", "u");
        accepts("\\x41", "u");
        accepts("\\u0041", "u");
        accepts("\\u{41}", "u");
        accepts("\\d\\w\\s", "u");
        accepts("\\n\\t\\b", "u");
        accepts("\\^\\$\\.", "u");
        accepts("[\\-\\]\\b\\x41\\u0042\\u{43}]", "u");
        accepts("(?<a>x)\\k<a>", "u");
    }

    #[test]
    fn rejects_unicode_legacy_octal_and_invalid_decimal_escapes() {
        accepts("\\0", "u");
        accepts("[\\0]", "u");
        accepts("(a)\\1", "u");
        accepts("(a)(b)(c)(d)(e)(f)(g)(h)(i)\\9", "u");
        rejects("\\00", "u");
        rejects("\\01", "u");
        rejects("\\07", "u");
        rejects("\\08", "u");
        rejects("\\1", "u");
        rejects("(a)\\2", "u");
        rejects("[\\00]", "u");
        rejects("[\\01]", "u");
        rejects("[\\1]", "u");
        rejects("[\\9]", "u");
    }

    #[test]
    fn rejects_quantified_lookahead_in_unicode_mode() {
        rejects(".(?=.)?", "u");
        rejects(".(?!.)?", "u");
        rejects(".(?=.){2,3}", "u");
        rejects(".(?!.){2,3}", "u");
        accepts(".(?=.)?", "");
        accepts(".(?=.)", "u");
    }

    #[test]
    fn rejects_duplicate_named_groups() {
        rejects("(?<a>a)(?<a>a)", "");
        rejects("(?<a>a)(?<a>a)", "u");
        rejects("(?<a>x)|(?<a>y)", "");
        rejects("(?<a>a)(?<b>b)(?<a>c)", "");
        accepts("(?<a>a)(?<b>b)", "");
        accepts("(?<a>a)\\k<a>", "");
    }

    #[test]
    fn validates_braced_unicode_escape_in_unicode_mode() {
        rejects("\\u{110000}", "u");
        rejects("\\u{1,}", "u");
        rejects("\\u{1F_639}", "u");
        rejects("\\u{}", "u");
        accepts("\\u{1F639}", "u");
        accepts("\\u{10FFFF}", "u");
        accepts("\\u{0}", "u");
    }

    #[test]
    fn rejects_dangling_named_backreference() {
        rejects("(?<a>.)\\k<b>", "");
        rejects("(?<a>a)\\k<ab>", "");
        rejects("\\k<a>(?<b>x)", "");
        rejects("\\k<a>", "u");
        accepts("(?<a>.)\\k<a>", "");
        accepts("\\k<a>", "");
    }

    #[test]
    fn accepts_escaped_class_range_endpoints() {
        accepts("[\\x3a-\\x40]", "");
        accepts("[\\x2a-\\x2f]", "");
        accepts("[\\x3A-\\x40]", "");
        accepts("[\\u003a-\\u0040]", "");
        accepts("[\\x3a-\\x40]", "u");
        accepts("[\\x3a-\\x40]", "v");
        accepts("[\\u003a-\\u0040]", "u");
        accepts("[\\u{3a}-\\u{40}]", "u");
        accepts("[\\u{3a}-\\u{40}]", "v");
        accepts("[a-\\x62]", "");
        accepts("[\\x61-b]", "");
        accepts("[\\x61-\\x62]", "v");
        accepts("[\\0-\\u0001]", "u");
        accepts("[\\cA-\\x40]", "");
        accepts("[\\12-\\14]", "");
        accepts("[\\t-\\r]", "u");
    }

    #[test]
    fn rejects_descending_escaped_class_ranges() {
        rejects("[\\x40-\\x30]", "");
        rejects("[\\x40-\\x30]", "u");
        rejects("[\\x40-\\x30]", "v");
        rejects("[a-\\x40]", "");
        rejects("[\\u0041-\\u0030]", "u");
        rejects("[\\x62-\\x61]", "v");
    }

    #[test]
    fn rejects_set_escapes_as_unicode_range_endpoints() {
        rejects("[\\d-a]", "u");
        rejects("[a-\\d]", "u");
        rejects("[\\s-\\d]", "u");
        rejects("[%-\\d]", "u");
        rejects("[\\w-\\d]", "v");
        rejects("[\\uFFFF-\\p{Hex}]", "u");
        rejects("[\\p{L}-\\p{N}]", "v");
        accepts("[\\d-a]", "");
        accepts("[a-\\d]", "");
        accepts("[\\w-\\d]", "");
    }
}
