//! Quantified-atom and group backtracking engines for the RegExp matcher.

use std::collections::{HashMap, HashSet};

use super::escapes::PropertyCache;
use super::fast_scan::{repeat_simple_atom, simple_atom_matcher};
use super::groups::{GroupKind, closing_group, group_alternatives, group_kind};
use super::lookaround::match_lookaround;
use super::repeat_visited::RepeatVisited;
use super::{
    MatchOptions, MatchState, Quantifier, atom_end, match_atom, match_atom_reverse, match_pattern,
    match_pattern_reverse, quantifier,
};
use crate::value::StringUnits;

struct RepeatAtom<'a> {
    pattern: &'a [u32],
    text: StringUnits<'a>,
    atom_pc: usize,
    quantifier: Quantifier,
    atom_captures: Vec<usize>,
    group_indices: &'a HashMap<usize, usize>,
    properties: &'a PropertyCache,
    options: MatchOptions,
}

pub(super) enum RepeatWork {
    Expand(MatchState, usize),
    Accept(MatchState, usize),
}

pub(super) enum CaptureFreeRepeatWork {
    Expand(usize, usize),
    Accept(usize),
}

#[derive(Default)]
pub(super) struct RepeatScratch {
    work: Vec<RepeatWork>,
    expanded: RepeatVisited,
}

impl RepeatScratch {
    pub(super) fn is_empty(&self) -> bool {
        self.work.is_empty() && self.expanded.is_empty()
    }
}

#[derive(Default)]
pub(super) struct CaptureFreeRepeatScratch {
    pub(super) work: Vec<CaptureFreeRepeatWork>,
    pub(super) expanded: RepeatVisited,
}

impl CaptureFreeRepeatScratch {
    pub(super) fn is_empty(&self) -> bool {
        self.work.is_empty() && self.expanded.is_empty()
    }
}

#[allow(clippy::too_many_arguments)]
pub(super) fn repeat_atom(
    pattern: &[u32],
    text: StringUnits<'_>,
    atom_pc: usize,
    quantifier: Quantifier,
    state: MatchState,
    group_indices: &HashMap<usize, usize>,
    properties: &PropertyCache,
    options: MatchOptions,
) -> Vec<MatchState> {
    let atom_captures =
        atom_capture_indices(pattern, atom_pc, group_indices, properties, options.unicode);

    if atom_captures.is_empty()
        && let Some(matcher) = simple_atom_matcher(pattern, atom_pc, properties, options)
    {
        return repeat_simple_atom(text, &matcher, quantifier, state, properties, options);
    }

    let mut current = vec![state];
    for _ in 0..quantifier.min {
        current = current
            .into_iter()
            .flat_map(|state| {
                match_atom(
                    pattern,
                    text,
                    atom_pc,
                    state,
                    group_indices,
                    properties,
                    options,
                )
            })
            .map(|(_, state)| state)
            .collect();
        if current.is_empty() {
            return Vec::new();
        }
    }

    if quantifier.max == Some(quantifier.min) {
        return current;
    }

    let repeat = RepeatAtom {
        pattern,
        text,
        atom_pc,
        quantifier,
        atom_captures,
        group_indices,
        properties,
        options,
    };
    let mut results = Vec::new();
    for state in current {
        repeat_atom_from(&repeat, state, quantifier.min, &mut results);
    }
    results
}

#[allow(clippy::too_many_arguments)]
#[inline(never)]
pub(super) fn match_repeated_atom_first(
    pattern: &[u32],
    text: StringUnits<'_>,
    atom_pc: usize,
    quantifier: Quantifier,
    state: MatchState,
    group_indices: &HashMap<usize, usize>,
    properties: &PropertyCache,
    options: MatchOptions,
    scratch: &mut RepeatScratch,
    mut accept: impl FnMut(&mut MatchState) -> bool,
) -> Option<MatchState> {
    debug_assert!(scratch.is_empty());
    if quantifier.is_exactly_one() {
        for (_, mut candidate) in match_atom(
            pattern,
            text,
            atom_pc,
            state,
            group_indices,
            properties,
            options,
        ) {
            if accept(&mut candidate) {
                return Some(candidate);
            }
        }
        return None;
    }
    let atom_captures =
        atom_capture_indices(pattern, atom_pc, group_indices, properties, options.unicode);
    let repeat = RepeatAtom {
        pattern,
        text,
        atom_pc,
        quantifier,
        atom_captures,
        group_indices,
        properties,
        options,
    };
    scratch.work.push(RepeatWork::Expand(state, 0));

    let mut matched = None;
    while let Some(work) = scratch.work.pop() {
        match work {
            RepeatWork::Accept(state, count) => {
                let mut candidate = repeat_accept_state(state, count, &repeat.atom_captures);
                if accept(&mut candidate) {
                    matched = Some(candidate);
                    break;
                }
            }
            RepeatWork::Expand(state, count) => {
                if count >= quantifier.min
                    && !scratch.expanded.insert(state.index, count, &state.captures)
                {
                    continue;
                }

                if count >= quantifier.min {
                    if quantifier.greedy {
                        scratch.work.push(RepeatWork::Accept(state.clone(), count));
                    } else {
                        let mut candidate =
                            repeat_accept_state(state.clone(), count, &repeat.atom_captures);
                        if accept(&mut candidate) {
                            matched = Some(candidate);
                            break;
                        }
                    }
                }

                if quantifier.max.is_some_and(|max| count >= max) {
                    continue;
                }
                let mut children: Vec<MatchState> = match_atom(
                    pattern,
                    text,
                    atom_pc,
                    state.clone(),
                    group_indices,
                    properties,
                    options,
                )
                .into_iter()
                .filter_map(|(_, next_state)| {
                    (count < quantifier.min || next_state.index != state.index)
                        .then_some(next_state)
                })
                .collect();
                dedup_match_states(&mut children);
                children.reverse();
                for next_state in children {
                    scratch.work.push(RepeatWork::Expand(next_state, count + 1));
                }
            }
        }
    }
    scratch.work.clear();
    scratch.expanded.clear();
    matched
}

#[allow(clippy::too_many_arguments)]
pub(super) fn repeat_atom_reverse(
    pattern: &[u32],
    text: StringUnits<'_>,
    atom_pc: usize,
    quantifier: Quantifier,
    state: MatchState,
    group_indices: &HashMap<usize, usize>,
    properties: &PropertyCache,
    options: MatchOptions,
) -> Vec<MatchState> {
    let max_count = quantifier.max.unwrap_or(text.len() + 1);
    if quantifier.min == max_count {
        let mut current = vec![state];
        for _ in 0..quantifier.min {
            current = current
                .into_iter()
                .flat_map(|state| {
                    match_atom_reverse(
                        pattern,
                        text,
                        atom_pc,
                        state,
                        group_indices,
                        properties,
                        options,
                    )
                })
                .collect();
            if current.is_empty() {
                break;
            }
        }
        return current;
    }
    let mut levels: Vec<Vec<MatchState>> = vec![vec![state]];
    for count in 0..max_count {
        let mut next = Vec::new();
        for current in &levels[count] {
            next.extend(
                match_atom_reverse(
                    pattern,
                    text,
                    atom_pc,
                    current.clone(),
                    group_indices,
                    properties,
                    options,
                )
                .into_iter()
                .filter(|matched| matched.index != current.index),
            );
        }
        if next.is_empty() {
            break;
        }
        levels.push(next);
    }

    let mut counts: Vec<_> = (quantifier.min..levels.len()).collect();
    if quantifier.greedy {
        counts.reverse();
    }
    counts
        .into_iter()
        .flat_map(|count| {
            levels[count]
                .iter()
                .cloned()
                .map(move |state| repeat_accept_state(state, count, &[]))
        })
        .collect()
}

fn repeat_atom_from(
    repeat: &RepeatAtom<'_>,
    state: MatchState,
    count: usize,
    results: &mut Vec<MatchState>,
) {
    let mut stack = vec![RepeatWork::Expand(state, count)];
    let mut expanded = HashSet::new();
    while let Some(work) = stack.pop() {
        match work {
            RepeatWork::Accept(state, count) => {
                results.push(repeat_accept_state(state, count, &repeat.atom_captures));
            }
            RepeatWork::Expand(state, count) => {
                if !expanded.insert((state.index, count, state.captures.clone())) {
                    continue;
                }
                if repeat.quantifier.greedy {
                    stack.push(RepeatWork::Accept(state.clone(), count));
                } else {
                    results.push(repeat_accept_state(
                        state.clone(),
                        count,
                        &repeat.atom_captures,
                    ));
                }

                if repeat.quantifier.max.is_none_or(|max| count < max) {
                    let mut children: Vec<MatchState> = match_atom(
                        repeat.pattern,
                        repeat.text,
                        repeat.atom_pc,
                        state.clone(),
                        repeat.group_indices,
                        repeat.properties,
                        repeat.options,
                    )
                    .into_iter()
                    .filter_map(|(_, next_state)| {
                        (next_state.index != state.index).then_some(next_state)
                    })
                    .collect();
                    dedup_match_states(&mut children);
                    children.reverse();
                    for next_state in children {
                        stack.push(RepeatWork::Expand(next_state, count + 1));
                    }
                }
            }
        }
    }
}

fn dedup_match_states(states: &mut Vec<MatchState>) {
    let mut seen = HashSet::new();
    states.retain(|state| seen.insert((state.index, state.captures.clone())));
}

pub(super) fn repeat_accept_state(
    mut state: MatchState,
    count: usize,
    atom_captures: &[usize],
) -> MatchState {
    if count == 0 {
        for capture in atom_captures {
            state.captures[*capture] = None;
        }
    }
    state
}

pub(super) fn atom_capture_indices(
    pattern: &[u32],
    atom_pc: usize,
    group_indices: &HashMap<usize, usize>,
    properties: &PropertyCache,
    unicode: bool,
) -> Vec<usize> {
    let Some(atom_end) = atom_end(pattern, atom_pc, properties, unicode) else {
        return Vec::new();
    };
    let mut indices: Vec<_> = group_indices
        .iter()
        .filter_map(|(group_pc, index)| {
            (atom_pc <= *group_pc && *group_pc < atom_end).then_some(*index)
        })
        .collect();
    indices.sort_unstable();
    indices
}

#[allow(clippy::too_many_arguments)]
pub(super) fn match_group(
    pattern: &[u32],
    text: StringUnits<'_>,
    pc: usize,
    state: MatchState,
    group_indices: &HashMap<usize, usize>,
    properties: &PropertyCache,
    options: MatchOptions,
) -> Vec<(usize, MatchState)> {
    let Some(nested_options) = options.enter_nested() else {
        return Vec::new();
    };
    let Some(end) = closing_group(pattern, pc) else {
        return Vec::new();
    };
    let kind = group_kind(pattern, pc);
    if let GroupKind::Lookahead { negative } = kind {
        return match_lookaround(
            pattern,
            text,
            pc + 3,
            end,
            state,
            group_indices,
            properties,
            nested_options,
            negative,
            false,
        );
    }
    if let GroupKind::Lookbehind { negative } = kind {
        return match_lookaround(
            pattern,
            text,
            pc + 4,
            end,
            state,
            group_indices,
            properties,
            nested_options,
            negative,
            true,
        );
    }
    let group_index = group_indices.get(&pc).copied();
    let group_start = match kind {
        GroupKind::Named { body_offset } => pc + body_offset,
        GroupKind::NonCapturing => pc + 3,
        _ => pc + 1,
    };
    let mut matches = Vec::new();
    for (start, end) in group_alternatives(pattern, group_start, end) {
        matches.extend(match_pattern(
            pattern,
            text,
            start,
            end,
            state.clone(),
            group_indices,
            properties,
            nested_options,
        ));
    }
    matches
        .into_iter()
        .map(|mut matched| {
            if let Some(group_index) = group_index {
                let capture = Some((state.index, matched.index));
                let group_is_repeated = quantifier(pattern, end + 1).next_pc != end + 1;
                if !options.reverse_captures
                    || !group_is_repeated
                    || matched.captures[group_index].is_none()
                {
                    matched.captures[group_index] = capture;
                }
            }
            (end + 1, matched)
        })
        .collect()
}

#[allow(clippy::too_many_arguments)]
pub(super) fn match_group_reverse(
    pattern: &[u32],
    text: StringUnits<'_>,
    pc: usize,
    state: MatchState,
    group_indices: &HashMap<usize, usize>,
    properties: &PropertyCache,
    options: MatchOptions,
) -> Vec<MatchState> {
    let Some(nested_options) = options.enter_nested() else {
        return Vec::new();
    };
    let Some(end) = closing_group(pattern, pc) else {
        return Vec::new();
    };
    let kind = group_kind(pattern, pc);
    if matches!(
        kind,
        GroupKind::Lookahead { .. } | GroupKind::Lookbehind { .. }
    ) {
        return Vec::new();
    }

    let group_index = group_indices.get(&pc).copied();
    let group_start = match kind {
        GroupKind::Named { body_offset } => pc + body_offset,
        GroupKind::NonCapturing => pc + 3,
        _ => pc + 1,
    };
    let mut matches = Vec::new();
    for (start, end) in group_alternatives(pattern, group_start, end) {
        matches.extend(match_pattern_reverse(
            pattern,
            text,
            start,
            end,
            state.clone(),
            group_indices,
            properties,
            nested_options,
        ));
    }
    matches
        .into_iter()
        .map(|mut matched| {
            if let Some(group_index) = group_index {
                matched.captures[group_index] = Some((matched.index, state.index));
            }
            matched
        })
        .collect()
}
