use std::collections::HashMap;

use qjs_unicode::{self as unicode, PropertySet};

#[inline]
pub(super) const fn u(ch: char) -> u32 {
    ch as u32
}

#[inline]
pub(super) fn to_digit(cp: u32, radix: u32) -> Option<u32> {
    char::from_u32(cp)?.to_digit(radix)
}

#[inline]
pub(super) fn is_ascii_digit(cp: u32) -> bool {
    (u('0')..=u('9')).contains(&cp)
}

#[inline]
pub(super) fn is_ascii_alphabetic(cp: u32) -> bool {
    (u('a')..=u('z')).contains(&cp) || (u('A')..=u('Z')).contains(&cp)
}

/// Resolved `\p{...}` / `\P{...}` escapes for one pattern, keyed by the absolute
/// position of the leading backslash in the pattern's `u32` slice.
pub(super) struct PropertyCache {
    escapes: HashMap<usize, ParsedPropertyEscape>,
}

impl PropertyCache {
    pub(super) fn build(pattern: &[u32]) -> Self {
        let mut escapes = HashMap::new();
        let mut index = 0;
        while index < pattern.len() {
            if pattern[index] == u('\\') {
                if matches!(pattern.get(index + 1).copied(), Some(0x0070 | 0x0050))
                    && let Some(escape) = property_escape(pattern, index)
                {
                    let next = escape.next_pc;
                    escapes.insert(index, escape);
                    index = next;
                    continue;
                }
                index += 2;
                continue;
            }
            index += 1;
        }
        PropertyCache { escapes }
    }

    pub(super) fn get(&self, pc: usize) -> Option<ParsedPropertyEscape> {
        self.escapes.get(&pc).copied()
    }
}

#[derive(Clone, Copy)]
pub(super) struct ParsedPropertyEscape {
    pub(super) set: PropertySet,
    pub(super) negated: bool,
    pub(super) next_pc: usize,
}

pub(super) fn property_escape(pattern: &[u32], pc: usize) -> Option<ParsedPropertyEscape> {
    let negated = match pattern.get(pc + 1).copied()? {
        0x0070 => false,
        0x0050 => true,
        _ => return None,
    };
    if pattern.get(pc + 2) != Some(&u('{')) {
        return None;
    }
    let mut index = pc + 3;
    while pattern.get(index).is_some_and(|&value| value != u('}')) {
        index += 1;
    }
    if pattern.get(index) != Some(&u('}')) {
        return None;
    }
    let mut body = String::with_capacity(index - (pc + 3));
    for &cp in &pattern[pc + 3..index] {
        if cp >= 0x80 {
            return None;
        }
        body.push(cp as u8 as char);
    }
    let set = unicode::resolve_property(&body)?;
    Some(ParsedPropertyEscape {
        set,
        negated,
        next_pc: index + 1,
    })
}

pub(super) struct ParsedEscape {
    pub(super) value: u32,
    pub(super) next_pc: usize,
}

pub(super) fn regexp_control_escape(escaped: u32) -> u32 {
    match escaped {
        0x0066 => 0x000C,
        0x006E => u('\n'),
        0x0072 => u('\r'),
        0x0074 => u('\t'),
        0x0076 => 0x000B,
        _ => escaped,
    }
}

pub(super) fn control_letter_escape(pattern: &[u32], pc: usize) -> Option<ParsedEscape> {
    if pattern.get(pc + 1) != Some(&u('c')) {
        return None;
    }
    let escaped = *pattern.get(pc + 2)?;
    if !is_ascii_alphabetic(escaped) {
        return None;
    }
    Some(ParsedEscape {
        value: escaped % 32,
        next_pc: pc + 3,
    })
}

pub(super) fn hex_escape(pattern: &[u32], pc: usize) -> Option<ParsedEscape> {
    if pattern.get(pc + 1) != Some(&u('x')) {
        return None;
    }
    let high = to_digit(*pattern.get(pc + 2)?, 16)?;
    let low = to_digit(*pattern.get(pc + 3)?, 16)?;
    Some(ParsedEscape {
        value: high * 16 + low,
        next_pc: pc + 4,
    })
}

pub(super) fn legacy_octal_escape(pattern: &[u32], pc: usize) -> Option<ParsedEscape> {
    let mut next_pc = pc + 1;
    let first = to_digit(*pattern.get(next_pc)?, 8)?;
    let max_digits = if first <= 3 { 3 } else { 2 };
    let mut value = 0u32;
    let mut digit_count = 0;
    while digit_count < max_digits {
        let Some(digit) = pattern.get(next_pc).and_then(|&cp| to_digit(cp, 8)) else {
            break;
        };
        value = value * 8 + digit;
        digit_count += 1;
        next_pc += 1;
    }

    Some(ParsedEscape { value, next_pc })
}

#[inline]
fn ascii_lowercase(value: u32) -> u32 {
    if (u('A')..=u('Z')).contains(&value) {
        value + 32
    } else {
        value
    }
}

pub(super) fn chars_equal(left: u32, right: u32, ignore_case: bool, unicode: bool) -> bool {
    if left == right {
        return true;
    }
    if !ignore_case {
        return false;
    }
    if ascii_lowercase(left) == ascii_lowercase(right) {
        return true;
    }
    unicode && unicode_canonicalize(left) == unicode_canonicalize(right)
}

fn unicode_canonicalize(value: u32) -> u32 {
    match value {
        0x1FD3 => 0x0390,
        0x1FE3 => 0x03B0,
        0x212A => u('k'),
        0xFB05 => 0xFB06,
        _ => ascii_lowercase(value),
    }
}

pub(super) fn class_range_contains(start: u32, end: u32, value: u32, ignore_case: bool) -> bool {
    if start <= value && value <= end {
        return true;
    }
    ignore_case && {
        let value = ascii_lowercase(value);
        ascii_lowercase(start) <= value && value <= ascii_lowercase(end)
    }
}

pub(super) fn regexp_word_char(value: u32) -> bool {
    is_ascii_alphabetic(value) || is_ascii_digit(value) || value == u('_')
}

pub(super) fn regexp_whitespace(value: u32) -> bool {
    matches!(
        value,
        0x0009 | 0x000a | 0x000b | 0x000c | 0x000d | 0x0020 | 0x00a0 | 0x1680 | 0x2000
            ..=0x200a | 0x2028 | 0x2029 | 0x202f | 0x205f | 0x3000 | 0xfeff
    )
}

pub(super) fn unicode_escape(pattern: &[u32], pc: usize, unicode: bool) -> Option<ParsedEscape> {
    if pattern.get(pc + 1) != Some(&u('u')) {
        return None;
    }
    if unicode && pattern.get(pc + 2) == Some(&u('{')) {
        return braced_unicode_escape(pattern, pc);
    }

    let first = fixed_unicode_code_unit(pattern, pc + 2)?;
    if unicode
        && (0xD800..=0xDBFF).contains(&first)
        && pattern.get(pc + 6) == Some(&u('\\'))
        && pattern.get(pc + 7) == Some(&u('u'))
        && let Some(second) = fixed_unicode_code_unit(pattern, pc + 8)
        && (0xDC00..=0xDFFF).contains(&second)
    {
        let code_point =
            ((u32::from(first) - 0xD800) << 10) + (u32::from(second) - 0xDC00) + 0x10000;
        return Some(ParsedEscape {
            value: code_point,
            next_pc: pc + 12,
        });
    }

    Some(ParsedEscape {
        value: u32::from(first),
        next_pc: pc + 6,
    })
}

fn braced_unicode_escape(pattern: &[u32], pc: usize) -> Option<ParsedEscape> {
    let mut value = 0u32;
    let mut index = pc + 3;
    let mut has_digit = false;
    while pattern.get(index).is_some_and(|&cp| cp != u('}')) {
        value = value
            .checked_mul(16)?
            .checked_add(to_digit(*pattern.get(index)?, 16)?)?;
        if value > 0x10_FFFF {
            return None;
        }
        has_digit = true;
        index += 1;
    }
    if !has_digit || pattern.get(index) != Some(&u('}')) {
        return None;
    }
    Some(ParsedEscape {
        value,
        next_pc: index + 1,
    })
}

fn fixed_unicode_code_unit(pattern: &[u32], start: usize) -> Option<u16> {
    let mut value = 0u32;
    for index in start..start + 4 {
        value = value * 16 + to_digit(*pattern.get(index)?, 16)?;
    }
    u16::try_from(value).ok()
}
