//! Linear-scan fast path for quantified single-code-point regexp atoms.

use super::escapes::{
    self, chars_equal, control_letter_escape, hex_escape, is_ascii_digit, legacy_octal_escape,
    regexp_control_escape, regexp_whitespace, regexp_word_char, to_digit, u, unicode_escape,
};
use super::groups::{named_backreference, named_group_index};
use super::{
    MatchOptions, MatchState, PropertyCache, Quantifier, class_end, class_match,
    is_line_terminator, regexp_step_at,
};
use crate::value::StringUnits;

pub(super) enum SimpleAtom<'a> {
    AnyChar,
    Literal(u32),
    Class { class: &'a [u32], base: usize },
    Escape(u32),
    UnicodeEscape(u32),
    Property(escapes::ParsedPropertyEscape),
}

pub(super) fn simple_atom_matcher<'a>(
    pattern: &'a [u32],
    atom_pc: usize,
    properties: &PropertyCache,
    options: MatchOptions,
) -> Option<SimpleAtom<'a>> {
    match pattern[atom_pc] {
        0x002E => Some(SimpleAtom::AnyChar),
        0x005B => {
            let class_end = class_end(pattern, atom_pc)?;
            Some(SimpleAtom::Class {
                class: &pattern[atom_pc + 1..class_end],
                base: atom_pc + 1,
            })
        }
        0x005C => {
            let escaped = *pattern.get(atom_pc + 1)?;
            if to_digit(escaped, 10).is_some_and(|value| value >= 1) {
                return None;
            }
            if escaped == u('k')
                && named_backreference(pattern, atom_pc)
                    .as_ref()
                    .is_some_and(|(name, _)| named_group_index(pattern, name).is_some())
            {
                return None;
            }
            if matches!(escaped, 0x0062 | 0x0042) {
                return None;
            }
            if options.unicode
                && matches!(escaped, 0x0070 | 0x0050)
                && let Some(escape) = properties.get(atom_pc)
            {
                return Some(SimpleAtom::Property(escape));
            }
            if escaped == u('u')
                && let Some(escape) = unicode_escape(pattern, atom_pc, options.unicode)
            {
                return Some(SimpleAtom::UnicodeEscape(escape.value));
            }
            if let Some(escape) = control_letter_escape(pattern, atom_pc) {
                return Some(SimpleAtom::UnicodeEscape(escape.value));
            }
            if let Some(escape) = hex_escape(pattern, atom_pc) {
                return Some(SimpleAtom::UnicodeEscape(escape.value));
            }
            if !options.unicode
                && escaped == u('0')
                && let Some(escape) = legacy_octal_escape(pattern, atom_pc)
            {
                return Some(SimpleAtom::UnicodeEscape(escape.value));
            }
            if options.unicode
                && escaped == u('0')
                && !pattern
                    .get(atom_pc + 2)
                    .copied()
                    .is_some_and(is_ascii_digit)
            {
                return Some(SimpleAtom::UnicodeEscape(0));
            }
            if !options.unicode && escaped == u('c') {
                return Some(SimpleAtom::Literal(u('\\')));
            }
            Some(SimpleAtom::Escape(escaped))
        }
        0x0028 | 0x0029 | 0x005E | 0x0024 | 0x007C => None,
        literal => Some(SimpleAtom::Literal(literal)),
    }
}

impl SimpleAtom<'_> {
    pub(super) fn has_fixed_width_one(&self, options: MatchOptions) -> bool {
        !options.unicode && !matches!(self, Self::Property(_))
    }

    pub(super) fn step(
        &self,
        text: StringUnits<'_>,
        index: usize,
        properties: &PropertyCache,
        options: MatchOptions,
    ) -> Option<usize> {
        match self {
            SimpleAtom::AnyChar => {
                let (value, next_index) = regexp_step_at(text, index, options.unicode)?;
                if !options.dot_all && is_line_terminator(value) {
                    return None;
                }
                Some(next_index)
            }
            SimpleAtom::Literal(literal) => {
                let (value, next_index) = regexp_step_at(text, index, options.unicode)?;
                chars_equal(value, *literal, options.ignore_case, options.unicode)
                    .then_some(next_index)
            }
            SimpleAtom::Class { class, base } => {
                let (value, next_index) = regexp_step_at(text, index, options.unicode)?;
                class_match(class, *base, value, properties, options).then_some(next_index)
            }
            SimpleAtom::UnicodeEscape(value) => {
                let (current, next_index) = regexp_step_at(text, index, options.unicode)?;
                chars_equal(current, *value, options.ignore_case, options.unicode)
                    .then_some(next_index)
            }
            SimpleAtom::Property(escape) => {
                let (code_point, next_index) = text.code_point_step_at(index)?;
                (escape.set.contains(code_point) != escape.negated).then_some(next_index)
            }
            SimpleAtom::Escape(escaped) => {
                let (matched, next_index) = match *escaped {
                    0x0064 | 0x0044 | 0x0073 | 0x0053 | 0x0077 | 0x0057 => {
                        let (value, next_index) = regexp_step_at(text, index, options.unicode)?;
                        let matched = match *escaped {
                            0x0064 => is_ascii_digit(value),
                            0x0044 => !is_ascii_digit(value),
                            0x0073 => regexp_whitespace(value),
                            0x0053 => !regexp_whitespace(value),
                            0x0077 => regexp_word_char(value),
                            0x0057 => !regexp_word_char(value),
                            _ => unreachable!(),
                        };
                        (matched, next_index)
                    }
                    other => {
                        let (value, next_index) = regexp_step_at(text, index, options.unicode)?;
                        (
                            chars_equal(
                                value,
                                regexp_control_escape(other),
                                options.ignore_case,
                                options.unicode,
                            ),
                            next_index,
                        )
                    }
                };
                matched.then_some(next_index)
            }
        }
    }
}

pub(super) fn simple_atom_max_count(
    text: StringUnits<'_>,
    matcher: &SimpleAtom<'_>,
    quantifier: Quantifier,
    start: usize,
    properties: &PropertyCache,
    options: MatchOptions,
) -> Option<usize> {
    debug_assert!(matcher.has_fixed_width_one(options));
    let mut index = start;
    let mut count = 0;
    let max = quantifier.max.unwrap_or(usize::MAX);
    while count < max {
        let Some(next) = matcher.step(text, index, properties, options) else {
            break;
        };
        debug_assert_eq!(next, index + 1);
        index = next;
        count += 1;
    }
    (count >= quantifier.min).then_some(count)
}

pub(super) fn repeat_simple_atom(
    text: StringUnits<'_>,
    matcher: &SimpleAtom<'_>,
    quantifier: Quantifier,
    state: MatchState,
    properties: &PropertyCache,
    options: MatchOptions,
) -> Vec<MatchState> {
    if quantifier.is_exactly_one() {
        let Some(next_index) = matcher.step(text, state.index, properties, options) else {
            return Vec::new();
        };
        let mut accepted = state;
        accepted.index = next_index;
        return vec![accepted];
    }

    let Some(boundaries) =
        simple_atom_boundaries(text, matcher, quantifier, state.index, properties, options)
    else {
        return Vec::new();
    };
    let lowest = quantifier.min;
    let highest = boundaries.len() - 1;
    let order: Vec<usize> = if quantifier.greedy {
        (lowest..=highest).rev().collect()
    } else {
        (lowest..=highest).collect()
    };
    order
        .into_iter()
        .map(|count| {
            let mut accepted = state.clone();
            accepted.index = boundaries[count];
            accepted
        })
        .collect()
}

pub(super) fn simple_atom_boundaries(
    text: StringUnits<'_>,
    matcher: &SimpleAtom<'_>,
    quantifier: Quantifier,
    start: usize,
    properties: &PropertyCache,
    options: MatchOptions,
) -> Option<Vec<usize>> {
    let mut boundaries = Vec::new();
    simple_atom_boundaries_into(
        text,
        matcher,
        quantifier,
        start,
        properties,
        options,
        &mut boundaries,
    )
    .then_some(boundaries)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn simple_atom_boundaries_into(
    text: StringUnits<'_>,
    matcher: &SimpleAtom<'_>,
    quantifier: Quantifier,
    start: usize,
    properties: &PropertyCache,
    options: MatchOptions,
    boundaries: &mut Vec<usize>,
) -> bool {
    debug_assert!(boundaries.is_empty());
    boundaries.push(start);
    let mut index = start;
    let max = quantifier.max.unwrap_or(usize::MAX);
    while boundaries.len() - 1 < max {
        let Some(next) = matcher.step(text, index, properties, options) else {
            break;
        };
        if next == index {
            break;
        }
        index = next;
        boundaries.push(index);
    }
    if boundaries.len() <= quantifier.min {
        boundaries.clear();
        return false;
    }
    true
}
