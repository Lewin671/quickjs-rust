use super::escapes::{to_digit, u};
use crate::JsString;
use crate::regexp::validation::pattern_units;
use crate::value::JsStringBuilder;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum GroupKind {
    NonCapturing,
    Lookahead { negative: bool },
    Lookbehind { negative: bool },
    Named { body_offset: usize },
    Capturing,
}

pub(super) fn group_kind(pattern: &[u32], pc: usize) -> GroupKind {
    if pattern.get(pc + 1) != Some(&u('?')) {
        return GroupKind::Capturing;
    }
    match pattern.get(pc + 2).copied() {
        Some(0x003A) => GroupKind::NonCapturing,
        Some(0x003D) => GroupKind::Lookahead { negative: false },
        Some(0x0021) => GroupKind::Lookahead { negative: true },
        Some(0x003C) => match pattern.get(pc + 3).copied() {
            Some(0x003D) => GroupKind::Lookbehind { negative: false },
            Some(0x0021) => GroupKind::Lookbehind { negative: true },
            _ => named_group_body_offset(pattern, pc)
                .map(|body_offset| GroupKind::Named { body_offset })
                .unwrap_or(GroupKind::Capturing),
        },
        _ => GroupKind::Capturing,
    }
}

fn named_group_body_offset(pattern: &[u32], pc: usize) -> Option<usize> {
    let mut index = pc + 3;
    while pattern.get(index).is_some_and(|&value| value != u('>')) {
        index += 1;
    }
    if pattern.get(index) == Some(&u('>')) && index > pc + 3 {
        Some(index + 1 - pc)
    } else {
        None
    }
}

pub(super) fn named_group_name(pattern: &[u32], pc: usize) -> Option<JsString> {
    if !matches!(group_kind(pattern, pc), GroupKind::Named { .. }) {
        return None;
    }
    decode_group_name(pattern, pc + 3).map(|(name, _)| name)
}

fn decode_group_name(pattern: &[u32], start: usize) -> Option<(JsString, usize)> {
    let mut index = start;
    let mut name = JsStringBuilder::new();
    while let Some(&value) = pattern.get(index) {
        if value == u('>') {
            return Some((name.finish(), index));
        }
        if value == u('\\') {
            let (code_point, next) = decode_group_name_escape(pattern, index)?;
            name.push_code_point(code_point);
            index = next;
            continue;
        }
        if (0xD800..=0xDBFF).contains(&value)
            && let Some(&low) = pattern.get(index + 1)
            && (0xDC00..=0xDFFF).contains(&low)
        {
            let cp = 0x10000 + ((value - 0xD800) << 10) + (low - 0xDC00);
            name.push_code_point(cp);
            index += 2;
            continue;
        }
        name.push_code_point(value);
        index += 1;
    }
    None
}

fn decode_group_name_escape(pattern: &[u32], index: usize) -> Option<(u32, usize)> {
    if pattern.get(index + 1) != Some(&u('u')) {
        return None;
    }
    if pattern.get(index + 2) == Some(&u('{')) {
        let mut cursor = index + 3;
        let mut value: u32 = 0;
        while let Some(&cp) = pattern.get(cursor) {
            if cp == u('}') {
                break;
            }
            value = value.checked_mul(16)?.checked_add(to_digit(cp, 16)?)?;
            cursor += 1;
        }
        if pattern.get(cursor) != Some(&u('}')) || value > 0x10_FFFF {
            return None;
        }
        return Some((value, cursor + 1));
    }
    let high = read_four_hex(pattern, index + 2)?;
    if (0xd800..=0xdbff).contains(&high)
        && pattern.get(index + 6) == Some(&u('\\'))
        && pattern.get(index + 7) == Some(&u('u'))
        && let Some(low) = read_four_hex(pattern, index + 8)
        && (0xdc00..=0xdfff).contains(&low)
    {
        let code_point = 0x10000 + ((high - 0xd800) << 10) + (low - 0xdc00);
        return Some((code_point, index + 12));
    }
    Some((high, index + 6))
}

fn read_four_hex(pattern: &[u32], start: usize) -> Option<u32> {
    let mut value = 0u32;
    for offset in 0..4 {
        value = value * 16 + to_digit(*pattern.get(start + offset)?, 16)?;
    }
    Some(value)
}

pub(super) fn is_non_capturing_group(pattern: &[u32], pc: usize) -> bool {
    !matches!(
        group_kind(pattern, pc),
        GroupKind::Capturing | GroupKind::Named { .. }
    )
}

pub(in crate::regexp) fn regexp_group_names(source: &JsString) -> Vec<Option<JsString>> {
    if !source.contains_ascii(b'(') || !source.contains_ascii(b'<') {
        return Vec::new();
    }
    let pattern = pattern_units(source, false);
    let mut names = Vec::new();
    scan_capturing_groups(&pattern, |pc| {
        names.push(named_group_name(&pattern, pc));
    });
    if names.iter().any(Option::is_some) {
        names
    } else {
        Vec::new()
    }
}

pub(super) fn named_backreference(pattern: &[u32], pc: usize) -> Option<(JsString, usize)> {
    if pattern.get(pc + 1) != Some(&u('k')) || pattern.get(pc + 2) != Some(&u('<')) {
        return None;
    }
    let (name, gt_index) = decode_group_name(pattern, pc + 3)?;
    if name.is_empty() {
        return None;
    }
    Some((name, gt_index + 1))
}

pub(super) fn named_group_index(pattern: &[u32], name: &JsString) -> Option<usize> {
    let mut capture_index = 0;
    let mut found = None;
    scan_capturing_groups(pattern, |pc| {
        if found.is_none() {
            if named_group_name(pattern, pc).as_ref() == Some(name) {
                found = Some(capture_index);
            }
            capture_index += 1;
        }
    });
    found
}

fn scan_capturing_groups(pattern: &[u32], mut visit: impl FnMut(usize)) {
    let mut escaped = false;
    let mut in_class = false;
    for index in 0..pattern.len() {
        let cp = pattern[index];
        if escaped {
            escaped = false;
        } else if cp == u('\\') {
            escaped = true;
        } else if cp == u('[') {
            in_class = true;
        } else if cp == u(']') {
            in_class = false;
        } else if !in_class && cp == u('(') && !is_non_capturing_group(pattern, index) {
            visit(index);
        }
    }
}

pub(super) fn closing_group(pattern: &[u32], pc: usize) -> Option<usize> {
    let mut escaped = false;
    let mut in_class = false;
    let mut depth = 0usize;
    for (offset, &cp) in pattern[pc + 1..].iter().enumerate() {
        if escaped {
            escaped = false;
        } else if cp == u('\\') {
            escaped = true;
        } else if cp == u('[') {
            in_class = true;
        } else if cp == u(']') {
            in_class = false;
        } else if !in_class && cp == u('(') {
            depth += 1;
        } else if !in_class && cp == u(')') && depth > 0 {
            depth -= 1;
        } else if !in_class && cp == u(')') {
            return Some(pc + 1 + offset);
        }
    }
    None
}

pub(super) fn group_alternatives(
    pattern: &[u32],
    start_pc: usize,
    end_pc: usize,
) -> GroupAlternatives<'_> {
    GroupAlternatives {
        pattern,
        cursor: start_pc,
        end: end_pc,
        finished: false,
    }
}

pub(super) struct GroupAlternatives<'a> {
    pattern: &'a [u32],
    cursor: usize,
    end: usize,
    finished: bool,
}

impl Iterator for GroupAlternatives<'_> {
    type Item = (usize, usize);

    fn next(&mut self) -> Option<Self::Item> {
        if self.finished {
            return None;
        }

        let start = self.cursor;
        let mut escaped = false;
        let mut in_class = false;
        let mut depth = 0usize;
        for index in self.cursor..self.end {
            let cp = self.pattern[index];
            if escaped {
                escaped = false;
            } else if cp == u('\\') {
                escaped = true;
            } else if cp == u('[') {
                in_class = true;
            } else if cp == u(']') {
                in_class = false;
            } else if !in_class && cp == u('(') {
                depth += 1;
            } else if !in_class && cp == u(')') && depth > 0 {
                depth -= 1;
            } else if !in_class && cp == u('|') && depth == 0 {
                self.cursor = index + 1;
                return Some((start, index));
            }
        }
        self.finished = true;
        Some((start, self.end))
    }
}

#[cfg(test)]
mod tests {
    use super::group_alternatives;

    #[test]
    fn alternatives_skip_nested_escaped_and_class_pipes_without_allocating() {
        let pattern: Vec<u32> = r"a|(b|c)|[d|e]|f\|g||h".chars().map(u32::from).collect();
        let alternatives: Vec<_> = group_alternatives(&pattern, 0, pattern.len()).collect();
        assert_eq!(
            alternatives,
            vec![(0, 1), (2, 7), (8, 13), (14, 18), (19, 19), (20, 21)]
        );
    }
}
