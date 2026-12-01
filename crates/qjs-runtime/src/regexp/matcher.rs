use std::collections::HashMap;

use super::validation::pattern_units;
use crate::JsString;
use crate::value::StringUnits;

mod backreferences;
mod classes;
mod escapes;
mod fast_scan;
mod first;
mod groups;
mod lookaround;
mod repeat_visited;
mod repetition;
mod start_filter;
#[cfg(test)]
mod tests;

use backreferences::{match_unicode_backreference_forward, match_unicode_backreference_reverse};
use classes::class_match;
use escapes::{
    ParsedEscape, ParsedPropertyEscape, PropertyCache, chars_equal, control_letter_escape,
    hex_escape, is_ascii_digit, legacy_octal_escape, property_escape, regexp_control_escape,
    regexp_whitespace, regexp_word_char, to_digit, u, unicode_escape,
};
use first::FirstMatcher;
use groups::{group_alternatives, is_non_capturing_group, named_backreference, named_group_index};
use repetition::{match_group, match_group_reverse, repeat_atom, repeat_atom_reverse};
use start_filter::StartFilter;

pub(super) use groups::regexp_group_names;

#[derive(Clone)]
pub(super) struct RegexpMatch {
    pub(super) start: usize,
    pub(super) end: usize,
    pub(super) captures: Vec<Option<(usize, usize)>>,
}

#[derive(Clone)]
struct MatchState {
    index: usize,
    captures: Vec<Option<(usize, usize)>>,
}

#[derive(Clone, Copy)]
struct Quantifier {
    min: usize,
    max: Option<usize>,
    next_pc: usize,
    greedy: bool,
}

pub(super) const MAX_MATCHER_RECURSION: usize = 512;
pub(super) const MAX_MATCHER_STACK_BYTES: usize = 768 * 1024;

#[derive(Clone, Copy)]
struct MatchOptions {
    ignore_case: bool,
    unicode: bool,
    dot_all: bool,
    multiline: bool,
    reverse_captures: bool,
    depth: u16,
    stack_anchor: usize,
}

impl MatchOptions {
    fn enter_nested(mut self) -> Option<Self> {
        let next_depth = usize::from(self.depth) + 1;
        if next_depth > MAX_MATCHER_RECURSION {
            return None;
        }
        if self.stack_anchor != 0
            && (next_depth & 7) == 0
            && self
                .stack_anchor
                .abs_diff(crate::stack_policy::current_stack_addr())
                >= MAX_MATCHER_STACK_BYTES
        {
            return None;
        }
        self.depth = next_depth as u16;
        Some(self)
    }
}

pub(super) struct PreparedRegexp {
    pattern: Vec<u32>,
    group_indices: HashMap<usize, usize>,
    properties: PropertyCache,
    alternatives: Vec<(usize, usize)>,
    start_filter: Option<StartFilter>,
    options: MatchOptions,
}

impl PreparedRegexp {
    pub(super) fn new(
        source: &JsString,
        ignore_case: bool,
        unicode: bool,
        dot_all: bool,
        multiline: bool,
    ) -> Self {
        let pattern = pattern_units(source, unicode);
        let options = MatchOptions {
            ignore_case,
            unicode,
            dot_all,
            multiline,
            reverse_captures: false,
            depth: 0,
            stack_anchor: 0,
        };
        let group_indices = capture_group_indices(&pattern);
        let properties = PropertyCache::build(&pattern);
        let alternatives: Vec<_> = group_alternatives(&pattern, 0, pattern.len()).collect();
        let start_filter = StartFilter::analyze(&pattern, &alternatives, &properties, options);
        Self {
            pattern,
            group_indices,
            properties,
            alternatives,
            start_filter,
            options,
        }
    }

    pub(super) fn match_range(&self, input: &JsString, start_index: usize) -> Option<RegexpMatch> {
        self.match_input(input.units(), start_index, false)
    }

    pub(super) fn match_at(&self, input: &JsString, start_index: usize) -> Option<RegexpMatch> {
        self.match_input(input.units(), start_index, true)
    }

    fn match_input(
        &self,
        text: StringUnits<'_>,
        start_index: usize,
        exact_start: bool,
    ) -> Option<RegexpMatch> {
        match match_anchored_property_repetition(&self.pattern, text, start_index, self.options) {
            AnchoredPropertyResult::Matched(match_result) => return Some(match_result),
            AnchoredPropertyResult::NoMatch => return None,
            AnchoredPropertyResult::NotAnchored => {}
        }
        let text_len = text.len();
        if start_index > text_len {
            return None;
        }
        let final_start = if exact_start { start_index } else { text_len };
        let run_options = MatchOptions {
            stack_anchor: crate::stack_policy::current_stack_addr(),
            ..self.options
        };
        let mut matcher = FirstMatcher::new(
            &self.pattern,
            text,
            &self.group_indices,
            &self.properties,
            run_options,
        );
        let mut state = MatchState {
            index: start_index,
            captures: vec![None; self.group_indices.len()],
        };
        let start_atoms = self
            .start_filter
            .as_ref()
            .map(|filter| filter.atoms(&self.pattern, &self.properties, self.options));
        for start in start_index..=final_start {
            if self.options.unicode && text.is_trailing_surrogate_at(start) {
                continue;
            }
            if let (Some(filter), Some(atoms)) = (&self.start_filter, &start_atoms)
                && !filter.admits(atoms, text, start, &self.properties, self.options)
            {
                if atoms.is_empty() {
                    break;
                }
                continue;
            }
            state.index = start;
            state.captures.fill(None);
            for &(alternative_start, alternative_end) in &self.alternatives {
                if matcher.match_pattern_first(alternative_start, alternative_end, &mut state) {
                    return Some(RegexpMatch {
                        start,
                        end: state.index,
                        captures: std::mem::take(&mut state.captures),
                    });
                }
            }
        }
        None
    }
}

#[derive(Clone, Copy)]
struct AtomStep {
    pc: usize,
    quantifier: Quantifier,
}

enum AnchoredPropertyResult {
    NotAnchored,
    NoMatch,
    Matched(RegexpMatch),
}

fn match_anchored_property_repetition(
    pattern: &[u32],
    text: StringUnits<'_>,
    start_index: usize,
    options: MatchOptions,
) -> AnchoredPropertyResult {
    if start_index != 0 || options.ignore_case || !options.unicode || options.multiline {
        return AnchoredPropertyResult::NotAnchored;
    }
    let Some(escape) = anchored_property_repetition_escape(pattern) else {
        return AnchoredPropertyResult::NotAnchored;
    };
    if matches!(escape, AnchoredPropertyRepetition::RgiEmoji) {
        return if is_rgi_emoji_concatenation(text) {
            AnchoredPropertyResult::Matched(RegexpMatch {
                start: 0,
                end: text.len(),
                captures: Vec::new(),
            })
        } else {
            AnchoredPropertyResult::NoMatch
        };
    }
    let AnchoredPropertyRepetition::CodePoint(escape) = escape else {
        return AnchoredPropertyResult::NotAnchored;
    };
    let mut index = 0;
    let mut matched = false;
    while let Some((code_point, next)) = text.code_point_step_at(index) {
        if escape.set.contains(code_point) == escape.negated {
            return AnchoredPropertyResult::NoMatch;
        }
        index = next;
        matched = true;
    }
    if matched {
        AnchoredPropertyResult::Matched(RegexpMatch {
            start: 0,
            end: index,
            captures: Vec::new(),
        })
    } else {
        AnchoredPropertyResult::NoMatch
    }
}

enum AnchoredPropertyRepetition {
    CodePoint(ParsedPropertyEscape),
    RgiEmoji,
}

fn anchored_property_repetition_escape(pattern: &[u32]) -> Option<AnchoredPropertyRepetition> {
    if pattern.first() != Some(&u('^')) {
        return None;
    }
    if matches_rgi_emoji_repetition(pattern) {
        return Some(AnchoredPropertyRepetition::RgiEmoji);
    }
    let escape = property_escape(pattern, 1)?;
    if pattern.get(escape.next_pc) == Some(&u('+'))
        && pattern.get(escape.next_pc + 1) == Some(&u('$'))
        && escape.next_pc + 2 == pattern.len()
    {
        return Some(AnchoredPropertyRepetition::CodePoint(escape));
    }
    None
}

fn matches_rgi_emoji_repetition(pattern: &[u32]) -> bool {
    const BODY: [u32; 16] = [
        u('^'),
        u('\\'),
        u('p'),
        u('{'),
        u('R'),
        u('G'),
        u('I'),
        u('_'),
        u('E'),
        u('m'),
        u('o'),
        u('j'),
        u('i'),
        u('}'),
        u('+'),
        u('$'),
    ];
    pattern == BODY
}

fn is_rgi_emoji_concatenation(text: StringUnits<'_>) -> bool {
    if text.is_empty() {
        return false;
    }
    let mut index = 0;
    while let Some((cp, next)) = text.code_point_step_at(index) {
        if !is_rgi_emoji_component(cp) {
            return false;
        }
        index = next;
    }
    true
}

fn is_rgi_emoji_component(code: u32) -> bool {
    matches!(
        code,
        0x200D
            | 0xFE0F
            | 0x1F1E6..=0x1F1FF
            | 0x1F300..=0x1FAFF
            | 0x2600..=0x27BF
            | 0x2300..=0x23FF
            | 0x2B00..=0x2BFF
            | 0xE0020..=0xE007F
    )
}

fn capture_group_indices(pattern: &[u32]) -> HashMap<usize, usize> {
    let mut indices = HashMap::new();
    let mut escaped = false;
    let mut in_class = false;
    for (index, &cp) in pattern.iter().enumerate() {
        if escaped {
            escaped = false;
        } else if cp == u('\\') {
            escaped = true;
        } else if cp == u('[') {
            in_class = true;
        } else if cp == u(']') {
            in_class = false;
        } else if !in_class && cp == u('(') && !is_non_capturing_group(pattern, index) {
            indices.insert(index, indices.len());
        }
    }
    indices
}

#[allow(clippy::too_many_arguments)]
fn match_pattern(
    pattern: &[u32],
    text: StringUnits<'_>,
    mut pc: usize,
    end_pc: usize,
    state: MatchState,
    group_indices: &HashMap<usize, usize>,
    properties: &PropertyCache,
    options: MatchOptions,
) -> Vec<MatchState> {
    let mut states = vec![state];
    while pc < end_pc && !states.is_empty() {
        match pattern[pc] {
            0x005E => {
                states.retain(|s| at_line_start(text, s.index, options.multiline));
                pc += 1;
            }
            0x0024 => {
                states.retain(|s| at_line_end(text, s.index, options.multiline));
                pc += 1;
            }
            0x005C if matches!(pattern.get(pc + 1).copied(), Some(0x0062 | 0x0042)) => {
                let want_boundary = pattern[pc + 1] == u('b');
                states.retain(|s| {
                    let before = s.index > 0
                        && text
                            .unit_at(s.index - 1)
                            .is_some_and(|unit| regexp_word_char(u32::from(unit)));
                    let after = text
                        .unit_at(s.index)
                        .is_some_and(|unit| regexp_word_char(u32::from(unit)));
                    (before != after) == want_boundary
                });
                pc += 2;
            }
            _ => {
                let Some(atom_end) = atom_end(pattern, pc, properties, options.unicode) else {
                    return Vec::new();
                };
                let quantifier = quantifier(pattern, atom_end);
                states = states
                    .into_iter()
                    .flat_map(|s| {
                        repeat_atom(
                            pattern,
                            text,
                            pc,
                            quantifier,
                            s,
                            group_indices,
                            properties,
                            options,
                        )
                    })
                    .collect();
                pc = quantifier.next_pc;
            }
        }
    }
    states
}

#[allow(clippy::too_many_arguments)]
fn match_pattern_reverse(
    pattern: &[u32],
    text: StringUnits<'_>,
    pc: usize,
    end_pc: usize,
    state: MatchState,
    group_indices: &HashMap<usize, usize>,
    properties: &PropertyCache,
    options: MatchOptions,
) -> Vec<MatchState> {
    let Some(steps) = reverse_atom_steps(pattern, pc, end_pc, properties, options.unicode) else {
        return Vec::new();
    };
    match_reverse_steps(
        &steps,
        pattern,
        text,
        state,
        group_indices,
        properties,
        options,
    )
}

fn reverse_atom_steps(
    pattern: &[u32],
    start_pc: usize,
    end_pc: usize,
    properties: &PropertyCache,
    unicode: bool,
) -> Option<Vec<AtomStep>> {
    let mut steps = Vec::new();
    let mut pc = start_pc;
    while pc < end_pc {
        let atom_end = atom_end(pattern, pc, properties, unicode)?;
        let quantifier = quantifier(pattern, atom_end);
        if quantifier.next_pc > end_pc {
            return None;
        }
        steps.push(AtomStep { pc, quantifier });
        pc = quantifier.next_pc;
    }
    (pc == end_pc).then_some(steps)
}

#[allow(clippy::too_many_arguments)]
fn match_reverse_steps(
    steps: &[AtomStep],
    pattern: &[u32],
    text: StringUnits<'_>,
    state: MatchState,
    group_indices: &HashMap<usize, usize>,
    properties: &PropertyCache,
    options: MatchOptions,
) -> Vec<MatchState> {
    let mut states = vec![state];
    for step in steps.iter().rev() {
        if states.is_empty() {
            break;
        }
        states = states
            .into_iter()
            .flat_map(|s| {
                repeat_atom_reverse(
                    pattern,
                    text,
                    step.pc,
                    step.quantifier,
                    s,
                    group_indices,
                    properties,
                    options,
                )
            })
            .collect();
    }
    states
}

fn atom_end(
    pattern: &[u32],
    pc: usize,
    properties: &PropertyCache,
    unicode: bool,
) -> Option<usize> {
    match *pattern.get(pc)? {
        0x005C if unicode_escape(pattern, pc, unicode).is_some() => {
            unicode_escape(pattern, pc, unicode).map(|escape| escape.next_pc)
        }
        0x005C if unicode && properties.get(pc).is_some() => {
            properties.get(pc).map(|escape| escape.next_pc)
        }
        0x005C if control_letter_escape(pattern, pc).is_some() => {
            control_letter_escape(pattern, pc).map(|escape| escape.next_pc)
        }
        0x005C if hex_escape(pattern, pc).is_some() => {
            hex_escape(pattern, pc).map(|escape| escape.next_pc)
        }
        0x005C if !unicode && pattern.get(pc + 1) == Some(&u('c')) => Some(pc + 1),
        0x005C if !unicode && legacy_octal_escape(pattern, pc).is_some() => {
            legacy_octal_escape(pattern, pc).map(|escape| escape.next_pc)
        }
        0x005C
            if pattern.get(pc + 1) == Some(&u('k'))
                && named_backreference(pattern, pc)
                    .as_ref()
                    .is_some_and(|(name, _)| named_group_index(pattern, name).is_some()) =>
        {
            named_backreference(pattern, pc).map(|(_, next_pc)| next_pc)
        }
        0x005C => Some(pc + 2),
        0x005B => class_end(pattern, pc).map(|end| end + 1),
        0x0028 => groups::closing_group(pattern, pc).map(|end| end + 1),
        _ => Some(pc + 1),
    }
}

fn match_atom(
    pattern: &[u32],
    text: StringUnits<'_>,
    pc: usize,
    state: MatchState,
    group_indices: &HashMap<usize, usize>,
    properties: &PropertyCache,
    options: MatchOptions,
) -> Vec<(usize, MatchState)> {
    match pattern[pc] {
        0x005C => match_escape(pattern, text, pc, state, properties, options),
        0x005B => match_class(pattern, text, pc, state, properties, options),
        0x0028 => match_group(pattern, text, pc, state, group_indices, properties, options),
        0x002E => match_any(text, pc + 1, state, options),
        literal => match_literal(
            text,
            pc + 1,
            state,
            literal,
            options.ignore_case,
            options.unicode,
        ),
    }
}

#[allow(clippy::too_many_arguments)]
fn match_atom_reverse(
    pattern: &[u32],
    text: StringUnits<'_>,
    pc: usize,
    state: MatchState,
    group_indices: &HashMap<usize, usize>,
    properties: &PropertyCache,
    options: MatchOptions,
) -> Vec<MatchState> {
    match pattern[pc] {
        0x005E => {
            if at_line_start(text, state.index, options.multiline) {
                vec![state]
            } else {
                Vec::new()
            }
        }
        0x0024 => {
            if at_line_end(text, state.index, options.multiline) {
                vec![state]
            } else {
                Vec::new()
            }
        }
        0x005C if matches!(pattern.get(pc + 1).copied(), Some(0x0062 | 0x0042)) => {
            let before = state.index > 0
                && text
                    .unit_at(state.index - 1)
                    .is_some_and(|unit| regexp_word_char(u32::from(unit)));
            let after = text
                .unit_at(state.index)
                .is_some_and(|unit| regexp_word_char(u32::from(unit)));
            let want_boundary = pattern[pc + 1] == u('b');
            if (before != after) == want_boundary {
                vec![state]
            } else {
                Vec::new()
            }
        }
        0x005C => match_escape_reverse(pattern, text, pc, state, properties, options),
        0x005B => match_class_reverse(pattern, text, pc, state, properties, options),
        0x0028 => match_group_reverse(pattern, text, pc, state, group_indices, properties, options),
        0x002E => match_any_reverse(text, state, options),
        literal => {
            match_literal_reverse(text, state, literal, options.ignore_case, options.unicode)
        }
    }
}

fn match_any(
    text: StringUnits<'_>,
    next_pc: usize,
    mut state: MatchState,
    options: MatchOptions,
) -> Vec<(usize, MatchState)> {
    let Some((value, next_index)) = regexp_step_at(text, state.index, options.unicode) else {
        return Vec::new();
    };
    if !options.dot_all && is_line_terminator(value) {
        return Vec::new();
    }
    state.index = next_index;
    vec![(next_pc, state)]
}

fn match_any_reverse(
    text: StringUnits<'_>,
    mut state: MatchState,
    options: MatchOptions,
) -> Vec<MatchState> {
    let Some((value, index)) = regexp_step_before(text, state.index, options.unicode) else {
        return Vec::new();
    };
    if !options.dot_all && is_line_terminator(value) {
        return Vec::new();
    }
    state.index = index;
    vec![state]
}

fn is_line_terminator(value: u32) -> bool {
    matches!(value, 0x000A | 0x000D | 0x2028 | 0x2029)
}

fn at_line_start(text: StringUnits<'_>, index: usize, multiline: bool) -> bool {
    if index == 0 {
        return true;
    }
    multiline
        && text
            .unit_at(index - 1)
            .is_some_and(|unit| is_line_terminator(u32::from(unit)))
}

fn at_line_end(text: StringUnits<'_>, index: usize, multiline: bool) -> bool {
    if index == text.len() {
        return true;
    }
    multiline
        && text
            .unit_at(index)
            .is_some_and(|unit| is_line_terminator(u32::from(unit)))
}

fn match_literal(
    text: StringUnits<'_>,
    next_pc: usize,
    mut state: MatchState,
    literal: u32,
    ignore_case: bool,
    unicode: bool,
) -> Vec<(usize, MatchState)> {
    let Some((value, next_index)) = regexp_step_at(text, state.index, unicode) else {
        return Vec::new();
    };
    if !chars_equal(value, literal, ignore_case, unicode) {
        return Vec::new();
    }
    state.index = next_index;
    vec![(next_pc, state)]
}

fn match_literal_reverse(
    text: StringUnits<'_>,
    mut state: MatchState,
    literal: u32,
    ignore_case: bool,
    unicode: bool,
) -> Vec<MatchState> {
    let Some((value, index)) = regexp_step_before(text, state.index, unicode) else {
        return Vec::new();
    };
    if !chars_equal(value, literal, ignore_case, unicode) {
        return Vec::new();
    }
    state.index = index;
    vec![state]
}

fn match_escape(
    pattern: &[u32],
    text: StringUnits<'_>,
    pc: usize,
    mut state: MatchState,
    properties: &PropertyCache,
    options: MatchOptions,
) -> Vec<(usize, MatchState)> {
    let Some(escaped) = pattern.get(pc + 1).copied() else {
        return Vec::new();
    };
    if let Some(index) = to_digit(escaped, 10).map(|value| value as usize)
        && (1..=state.captures.len()).contains(&index)
    {
        let capture = state.captures[index - 1];
        return match_backreference(text, state, capture, pc + 2, options);
    }
    if !options.unicode
        && is_ascii_digit(escaped)
        && let Some(escape) = legacy_octal_escape(pattern, pc)
    {
        return match_unicode_escape(
            text,
            state,
            escape.value,
            escape.next_pc,
            options.ignore_case,
            options.unicode,
        );
    }
    if options.unicode
        && matches!(escaped, 0x0070 | 0x0050)
        && let Some(escape) = properties.get(pc)
    {
        return match_property_escape(text, state, &escape);
    }
    if escaped == u('k')
        && let Some((name, next_pc)) = named_backreference(pattern, pc)
        && let Some(group_index) = named_group_index(pattern, &name)
    {
        let capture = state.captures.get(group_index).copied().flatten();
        return match_backreference(text, state, capture, next_pc, options);
    }
    if escaped == u('c') {
        if let Some(escape) = control_letter_escape(pattern, pc) {
            return match_unicode_escape(
                text,
                state,
                escape.value,
                escape.next_pc,
                options.ignore_case,
                options.unicode,
            );
        }
        return match_literal(
            text,
            pc + 1,
            state,
            u('\\'),
            options.ignore_case,
            options.unicode,
        );
    }
    if escaped == u('u') {
        let e = unicode_escape(pattern, pc, options.unicode);
        return match_code_unit_escape(text, state, e, u('u'), pc, options);
    }
    if escaped == u('x') {
        return match_code_unit_escape(text, state, hex_escape(pattern, pc), u('x'), pc, options);
    }
    let Some((value, next_index)) = regexp_step_at(text, state.index, options.unicode) else {
        return Vec::new();
    };
    let matched = match escaped {
        0x0064 => is_ascii_digit(value),
        0x0044 => !is_ascii_digit(value),
        0x0073 => regexp_whitespace(value),
        0x0053 => !regexp_whitespace(value),
        0x0077 => regexp_word_char(value),
        0x0057 => !regexp_word_char(value),
        0x0030 if options.unicode && !pattern.get(pc + 2).copied().is_some_and(is_ascii_digit) => {
            chars_equal(value, 0, options.ignore_case, options.unicode)
        }
        literal => chars_equal(
            value,
            regexp_control_escape(literal),
            options.ignore_case,
            options.unicode,
        ),
    };
    if !matched {
        return Vec::new();
    }
    state.index = next_index;
    vec![(pc + 2, state)]
}

fn match_escape_reverse(
    pattern: &[u32],
    text: StringUnits<'_>,
    pc: usize,
    state: MatchState,
    properties: &PropertyCache,
    options: MatchOptions,
) -> Vec<MatchState> {
    let Some(escaped) = pattern.get(pc + 1).copied() else {
        return Vec::new();
    };
    if let Some(index) = to_digit(escaped, 10).map(|value| value as usize)
        && (1..=state.captures.len()).contains(&index)
    {
        let capture = state.captures[index - 1];
        return match_backreference_reverse(text, state, capture, options);
    }
    if escaped == u('k')
        && let Some((name, _)) = named_backreference(pattern, pc)
        && let Some(group_index) = named_group_index(pattern, &name)
    {
        let capture = state.captures.get(group_index).copied().flatten();
        return match_backreference_reverse(text, state, capture, options);
    }
    if options.unicode
        && matches!(escaped, 0x0070 | 0x0050)
        && let Some(escape) = properties.get(pc)
    {
        return match_property_escape_reverse(text, state, &escape);
    }
    if escaped == u('c')
        && let Some(escape) = control_letter_escape(pattern, pc)
    {
        return match_unicode_escape_reverse(
            text,
            state,
            escape.value,
            options.ignore_case,
            options.unicode,
        );
    }
    if let Some(escape) = unicode_escape(pattern, pc, options.unicode) {
        return match_unicode_escape_reverse(
            text,
            state,
            escape.value,
            options.ignore_case,
            options.unicode,
        );
    }
    if let Some(escape) = hex_escape(pattern, pc) {
        return match_unicode_escape_reverse(
            text,
            state,
            escape.value,
            options.ignore_case,
            options.unicode,
        );
    }
    if !options.unicode
        && let Some(escape) = legacy_octal_escape(pattern, pc)
    {
        return match_unicode_escape_reverse(
            text,
            state,
            escape.value,
            options.ignore_case,
            options.unicode,
        );
    }
    let Some((value, index)) = regexp_step_before(text, state.index, options.unicode) else {
        return Vec::new();
    };
    let matched = match escaped {
        0x0064 => is_ascii_digit(value),
        0x0044 => !is_ascii_digit(value),
        0x0073 => regexp_whitespace(value),
        0x0053 => !regexp_whitespace(value),
        0x0077 => regexp_word_char(value),
        0x0057 => !regexp_word_char(value),
        0x0030 if options.unicode && !pattern.get(pc + 2).copied().is_some_and(is_ascii_digit) => {
            chars_equal(value, 0, options.ignore_case, options.unicode)
        }
        literal => chars_equal(
            value,
            regexp_control_escape(literal),
            options.ignore_case,
            options.unicode,
        ),
    };
    if !matched {
        return Vec::new();
    }
    let mut matched = state;
    matched.index = index;
    vec![matched]
}

fn match_code_unit_escape(
    text: StringUnits<'_>,
    mut state: MatchState,
    escape: Option<ParsedEscape>,
    literal: u32,
    pc: usize,
    options: MatchOptions,
) -> Vec<(usize, MatchState)> {
    if let Some(escape) = escape {
        return match_unicode_escape(
            text,
            state,
            escape.value,
            escape.next_pc,
            options.ignore_case,
            options.unicode,
        );
    }
    match regexp_step_at(text, state.index, options.unicode) {
        Some((value, next_index))
            if chars_equal(value, literal, options.ignore_case, options.unicode) =>
        {
            state.index = next_index;
            vec![(pc + 2, state)]
        }
        _ => Vec::new(),
    }
}

fn match_backreference(
    text: StringUnits<'_>,
    mut state: MatchState,
    capture: Option<(usize, usize)>,
    next_pc: usize,
    options: MatchOptions,
) -> Vec<(usize, MatchState)> {
    let Some((start, end)) = capture else {
        return vec![(next_pc, state)];
    };
    if options.unicode {
        let Some(next_index) =
            match_unicode_backreference_forward(text, start, end, state.index, options.ignore_case)
        else {
            return Vec::new();
        };
        state.index = next_index;
        return vec![(next_pc, state)];
    }
    let capture_len = end - start;
    if state.index + capture_len > text.len() {
        return Vec::new();
    }
    let matched = (0..capture_len).all(|offset| {
        let left = u32::from(text.unit_at(state.index + offset).expect("checked bounds"));
        let right = u32::from(text.unit_at(start + offset).expect("valid capture"));
        chars_equal(left, right, options.ignore_case, false)
    });
    if !matched {
        return Vec::new();
    }
    state.index += capture_len;
    vec![(next_pc, state)]
}

fn match_backreference_reverse(
    text: StringUnits<'_>,
    mut state: MatchState,
    capture: Option<(usize, usize)>,
    options: MatchOptions,
) -> Vec<MatchState> {
    let Some((start, end)) = capture else {
        return vec![state];
    };
    if options.unicode {
        let Some(begin) =
            match_unicode_backreference_reverse(text, start, end, state.index, options.ignore_case)
        else {
            return Vec::new();
        };
        state.index = begin;
        return vec![state];
    }
    let capture_len = end - start;
    let Some(begin) = state.index.checked_sub(capture_len) else {
        return Vec::new();
    };
    let matched = (0..capture_len).all(|offset| {
        let left = u32::from(text.unit_at(begin + offset).expect("checked bounds"));
        let right = u32::from(text.unit_at(start + offset).expect("valid capture"));
        chars_equal(left, right, options.ignore_case, false)
    });
    if !matched {
        return Vec::new();
    }
    state.index = begin;
    vec![state]
}

fn match_unicode_escape(
    text: StringUnits<'_>,
    mut state: MatchState,
    value: u32,
    next_pc: usize,
    ignore_case: bool,
    unicode: bool,
) -> Vec<(usize, MatchState)> {
    let Some((current, next_index)) = regexp_step_at(text, state.index, unicode) else {
        return Vec::new();
    };
    if !chars_equal(current, value, ignore_case, unicode) {
        return Vec::new();
    }
    state.index = next_index;
    vec![(next_pc, state)]
}

fn match_unicode_escape_reverse(
    text: StringUnits<'_>,
    mut state: MatchState,
    value: u32,
    ignore_case: bool,
    unicode: bool,
) -> Vec<MatchState> {
    let Some((current, index)) = regexp_step_before(text, state.index, unicode) else {
        return Vec::new();
    };
    if !chars_equal(current, value, ignore_case, unicode) {
        return Vec::new();
    }
    state.index = index;
    vec![state]
}

fn match_property_escape(
    text: StringUnits<'_>,
    mut state: MatchState,
    escape: &escapes::ParsedPropertyEscape,
) -> Vec<(usize, MatchState)> {
    let Some((code_point, next_index)) = text.code_point_step_at(state.index) else {
        return Vec::new();
    };
    let matched = escape.set.contains(code_point);
    if matched == escape.negated {
        return Vec::new();
    }
    state.index = next_index;
    vec![(escape.next_pc, state)]
}

fn match_property_escape_reverse(
    text: StringUnits<'_>,
    mut state: MatchState,
    escape: &escapes::ParsedPropertyEscape,
) -> Vec<MatchState> {
    let Some((code_point, index)) = text.code_point_step_before(state.index) else {
        return Vec::new();
    };
    let matched = escape.set.contains(code_point);
    if matched == escape.negated {
        return Vec::new();
    }
    state.index = index;
    vec![state]
}

fn match_class(
    pattern: &[u32],
    text: StringUnits<'_>,
    pc: usize,
    mut state: MatchState,
    properties: &PropertyCache,
    options: MatchOptions,
) -> Vec<(usize, MatchState)> {
    let Some(class_end) = class_end(pattern, pc) else {
        return Vec::new();
    };
    let class = &pattern[pc + 1..class_end];
    let Some((value, next_index)) = regexp_step_at(text, state.index, options.unicode) else {
        return Vec::new();
    };
    if !class_match(class, pc + 1, value, properties, options) {
        return Vec::new();
    }
    state.index = next_index;
    vec![(class_end + 1, state)]
}

fn match_class_reverse(
    pattern: &[u32],
    text: StringUnits<'_>,
    pc: usize,
    mut state: MatchState,
    properties: &PropertyCache,
    options: MatchOptions,
) -> Vec<MatchState> {
    let Some(class_end) = class_end(pattern, pc) else {
        return Vec::new();
    };
    let Some((value, index)) = regexp_step_before(text, state.index, options.unicode) else {
        return Vec::new();
    };
    if !class_match(
        &pattern[pc + 1..class_end],
        pc + 1,
        value,
        properties,
        options,
    ) {
        return Vec::new();
    }
    state.index = index;
    vec![state]
}

pub(super) fn class_end(pattern: &[u32], start: usize) -> Option<usize> {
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

#[inline]
pub(super) fn regexp_step_at(
    text: StringUnits<'_>,
    index: usize,
    unicode: bool,
) -> Option<(u32, usize)> {
    if unicode {
        text.code_point_step_at(index)
    } else {
        text.unit_at(index).map(|unit| (u32::from(unit), index + 1))
    }
}

#[inline]
pub(super) fn regexp_step_before(
    text: StringUnits<'_>,
    index: usize,
    unicode: bool,
) -> Option<(u32, usize)> {
    if unicode {
        text.code_point_step_before(index)
    } else {
        let previous = index.checked_sub(1)?;
        text.unit_at(previous)
            .map(|unit| (u32::from(unit), previous))
    }
}

fn quantifier(pattern: &[u32], pc: usize) -> Quantifier {
    match pattern.get(pc).copied() {
        Some(0x003F) => Quantifier {
            min: 0,
            max: Some(1),
            next_pc: pc + 1,
            greedy: true,
        }
        .with_lazy_suffix(pattern),
        Some(0x002A) => Quantifier {
            min: 0,
            max: None,
            next_pc: pc + 1,
            greedy: true,
        }
        .with_lazy_suffix(pattern),
        Some(0x002B) => Quantifier {
            min: 1,
            max: None,
            next_pc: pc + 1,
            greedy: true,
        }
        .with_lazy_suffix(pattern),
        Some(0x007B) => counted_quantifier(pattern, pc).unwrap_or(Quantifier {
            min: 1,
            max: Some(1),
            next_pc: pc,
            greedy: true,
        }),
        _ => Quantifier {
            min: 1,
            max: Some(1),
            next_pc: pc,
            greedy: true,
        },
    }
}

impl Quantifier {
    fn is_exactly_one(self) -> bool {
        self.min == 1 && self.max == Some(1)
    }

    fn with_lazy_suffix(mut self, pattern: &[u32]) -> Self {
        if pattern.get(self.next_pc) == Some(&u('?')) {
            self.greedy = false;
            self.next_pc += 1;
        }
        self
    }
}

fn counted_quantifier(pattern: &[u32], pc: usize) -> Option<Quantifier> {
    let mut index = pc + 1;
    let mut min = 0usize;
    while pattern.get(index).copied().is_some_and(is_ascii_digit) {
        min = min
            .checked_mul(10)?
            .checked_add(to_digit(pattern[index], 10)? as usize)?;
        index += 1;
    }
    if pattern.get(index) == Some(&u('}')) {
        return Some(
            Quantifier {
                min,
                max: Some(min),
                next_pc: index + 1,
                greedy: true,
            }
            .with_lazy_suffix(pattern),
        );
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
    Some(
        Quantifier {
            min,
            max: has_max.then_some(max),
            next_pc: index + 1,
            greedy: true,
        }
        .with_lazy_suffix(pattern),
    )
}
