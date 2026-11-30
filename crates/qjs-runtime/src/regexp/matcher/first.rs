//! Failure-atomic first-match traversal.
//!
//! Top-level RegExp execution only observes the first successful state. This
//! path therefore mutates one state in place and restores it before returning
//! failure. Ordinary exact-once groups and lookahead assertions use a capture
//! undo journal; remaining compatibility atoms and lookbehind still bridge to
//! the all-state matcher until the explicit choice-stack stages replace them.

mod capture_repeat;

use std::collections::HashMap;

use self::capture_repeat::{CaptureRepeatScratch, CaptureRepeatWork, CaptureStatePool};
use super::escapes::PropertyCache;
use super::fast_scan::{simple_atom_boundaries_into, simple_atom_matcher, simple_atom_max_count};
use super::groups::{GroupKind, closing_group, group_alternatives, group_kind};
use super::{
    CaptureFreeRepeatScratch, CaptureFreeRepeatWork, MatchOptions, MatchState, RepeatScratch,
    at_line_end, at_line_start, atom_capture_indices, atom_end, match_repeated_atom_first,
    quantifier, regexp_word_char, repeat_accept_state,
};

type Capture = Option<(usize, usize)>;

#[derive(Clone, Copy)]
struct CaptureEnd {
    slot: usize,
    start: usize,
}

#[derive(Clone, Copy)]
enum ContinuationTarget {
    Pattern { pc: usize, end_pc: usize },
    CollectRepeatedGroup { slot: usize },
    CollectCaptureFreeRepeatedGroup { slot: usize },
}

#[derive(Clone, Copy)]
struct Continuation {
    parent: Option<usize>,
    target: ContinuationTarget,
    capture: Option<CaptureEnd>,
    reject_empty_from: Option<usize>,
}

struct CaptureUndo {
    slot: usize,
    previous: Capture,
}

pub(super) struct FirstMatcher<'a> {
    pattern: &'a [char],
    text: &'a [char],
    group_indices: &'a HashMap<usize, usize>,
    properties: &'a PropertyCache,
    options: MatchOptions,
    continuations: Vec<Continuation>,
    capture_undo: Vec<CaptureUndo>,
    repeat_scratch: RepeatScratch,
    simple_boundary_scratch: Vec<Vec<usize>>,
    simple_boundary_depth: usize,
    capture_repeat_scratch: Vec<CaptureRepeatScratch>,
    capture_repeat_depth: usize,
    capture_state_pool: CaptureStatePool,
    repeated_group_results: Vec<Vec<usize>>,
    repeated_group_result_depth: usize,
    capture_free_repeat_scratch: CaptureFreeRepeatScratch,
    capture_free_repeated_group_results: Vec<Vec<usize>>,
    capture_free_repeated_group_result_depth: usize,
    recursion_depth: usize,
    stack_anchor: usize,
}

impl<'a> FirstMatcher<'a> {
    pub(super) fn new(
        pattern: &'a [char],
        text: &'a [char],
        group_indices: &'a HashMap<usize, usize>,
        properties: &'a PropertyCache,
        options: MatchOptions,
    ) -> Self {
        Self {
            pattern,
            text,
            group_indices,
            properties,
            options,
            continuations: Vec::new(),
            capture_undo: Vec::new(),
            repeat_scratch: RepeatScratch::default(),
            simple_boundary_scratch: Vec::new(),
            simple_boundary_depth: 0,
            capture_repeat_scratch: Vec::new(),
            capture_repeat_depth: 0,
            capture_state_pool: CaptureStatePool::default(),
            repeated_group_results: Vec::new(),
            repeated_group_result_depth: 0,
            capture_free_repeat_scratch: CaptureFreeRepeatScratch::default(),
            capture_free_repeated_group_results: Vec::new(),
            capture_free_repeated_group_result_depth: 0,
            recursion_depth: 0,
            stack_anchor: crate::stack_policy::current_stack_addr(),
        }
    }

    /// Find the first match in ECMAScript backtracking priority order.
    ///
    /// Returning `false` leaves `state` exactly as it was on entry and both
    /// scratch journals empty. The invariant lets one matcher reuse its
    /// allocated storage across candidate boundaries and alternatives.
    pub(super) fn match_pattern_first(
        &mut self,
        pc: usize,
        end_pc: usize,
        state: &mut MatchState,
    ) -> bool {
        debug_assert!(self.continuations.is_empty());
        debug_assert!(self.capture_undo.is_empty());
        debug_assert!(self.repeat_scratch.is_empty());
        debug_assert_eq!(self.simple_boundary_depth, 0);
        debug_assert!(self.simple_boundary_scratch.iter().all(Vec::is_empty));
        debug_assert_eq!(self.capture_repeat_depth, 0);
        debug_assert!(
            self.capture_repeat_scratch
                .iter()
                .all(CaptureRepeatScratch::is_empty)
        );
        debug_assert!(self.capture_state_pool.is_clear());
        debug_assert_eq!(self.repeated_group_result_depth, 0);
        debug_assert!(self.repeated_group_results.iter().all(Vec::is_empty));
        debug_assert!(self.capture_free_repeat_scratch.is_empty());
        debug_assert_eq!(self.capture_free_repeated_group_result_depth, 0);
        debug_assert!(
            self.capture_free_repeated_group_results
                .iter()
                .all(Vec::is_empty)
        );
        let matched = self.match_pattern(pc, end_pc, state, None);
        debug_assert!(matched || self.continuations.is_empty());
        debug_assert!(matched || self.capture_undo.is_empty());
        debug_assert!(self.repeat_scratch.is_empty());
        debug_assert_eq!(self.simple_boundary_depth, 0);
        debug_assert!(self.simple_boundary_scratch.iter().all(Vec::is_empty));
        debug_assert_eq!(self.capture_repeat_depth, 0);
        debug_assert!(
            self.capture_repeat_scratch
                .iter()
                .all(CaptureRepeatScratch::is_empty)
        );
        debug_assert!(self.capture_state_pool.is_clear());
        debug_assert_eq!(self.repeated_group_result_depth, 0);
        debug_assert!(self.repeated_group_results.iter().all(Vec::is_empty));
        debug_assert!(self.capture_free_repeat_scratch.is_empty());
        debug_assert_eq!(self.capture_free_repeated_group_result_depth, 0);
        debug_assert!(
            self.capture_free_repeated_group_results
                .iter()
                .all(Vec::is_empty)
        );
        matched
    }

    /// Every recursive entry is a rollback boundary. Continuation frames are
    /// append-only so a nested attempt cannot overwrite a parent frame that a
    /// later alternative still needs.
    fn match_pattern(
        &mut self,
        pc: usize,
        end_pc: usize,
        state: &mut MatchState,
        continuation: Option<usize>,
    ) -> bool {
        let stack_exhausted = self.recursion_depth >= 32
            && (self.recursion_depth & 7) == 0
            && self
                .stack_anchor
                .abs_diff(crate::stack_policy::current_stack_addr())
                >= super::MAX_MATCHER_STACK_BYTES;
        if self.recursion_depth >= super::MAX_MATCHER_RECURSION || stack_exhausted {
            return false;
        }
        self.recursion_depth += 1;
        let entry_index = state.index;
        let undo_checkpoint = self.capture_undo.len();
        let continuation_checkpoint = self.continuations.len();
        let matched = self.match_pattern_inner(pc, end_pc, state, continuation);
        self.recursion_depth -= 1;
        if matched {
            return true;
        }
        state.index = entry_index;
        self.rollback_captures(state, undo_checkpoint);
        self.continuations.truncate(continuation_checkpoint);
        false
    }

    fn match_pattern_inner(
        &mut self,
        mut pc: usize,
        mut end_pc: usize,
        state: &mut MatchState,
        mut continuation: Option<usize>,
    ) -> bool {
        loop {
            if pc == end_pc {
                let Some(continuation_id) = continuation else {
                    return true;
                };
                let next_cont = self.continuations[continuation_id];
                if next_cont.reject_empty_from == Some(state.index) {
                    return false;
                }
                if let Some(capture) = next_cont.capture {
                    self.write_capture(state, capture.slot, Some((capture.start, state.index)));
                }
                match next_cont.target {
                    ContinuationTarget::Pattern {
                        pc: next_pc,
                        end_pc: next_end,
                    } => {
                        pc = next_pc;
                        end_pc = next_end;
                        continuation = next_cont.parent;
                        continue;
                    }
                    other => return self.continue_at(other, state, next_cont.parent),
                }
            }
            match self.pattern[pc] {
                '^' => {
                    if !at_line_start(self.text, state.index, self.options.multiline) {
                        return false;
                    }
                    pc += 1;
                }
                '$' => {
                    if !at_line_end(self.text, state.index, self.options.multiline) {
                        return false;
                    }
                    pc += 1;
                }
                '\\' if matches!(self.pattern.get(pc + 1), Some('b' | 'B')) => {
                    let before = state.index > 0 && regexp_word_char(self.text[state.index - 1]);
                    let after = self
                        .text
                        .get(state.index)
                        .copied()
                        .is_some_and(regexp_word_char);
                    let want_boundary = self.pattern[pc + 1] == 'b';
                    if (before != after) != want_boundary {
                        return false;
                    }
                    pc += 2;
                }
                _ => {
                    let Some(atom_end) =
                        atom_end(self.pattern, pc, self.properties, self.options.unicode)
                    else {
                        return false;
                    };
                    let quantifier = quantifier(self.pattern, atom_end);
                    if quantifier.is_exactly_one() {
                        if let Some(matcher) =
                            simple_atom_matcher(self.pattern, pc, self.properties, self.options)
                        {
                            let Some(next_index) =
                                matcher.step(self.text, state.index, self.properties, self.options)
                            else {
                                return false;
                            };
                            state.index = next_index;
                            pc = quantifier.next_pc;
                            continue;
                        }
                        if self.pattern[pc] == '('
                            && let Some((alt_start, alt_end, capture)) =
                                self.single_alternative_group(pc, state.index)
                        {
                            let continuation_id = self.continuations.len();
                            self.continuations.push(Continuation {
                                parent: continuation,
                                target: ContinuationTarget::Pattern {
                                    pc: quantifier.next_pc,
                                    end_pc,
                                },
                                capture,
                                reject_empty_from: None,
                            });
                            pc = alt_start;
                            end_pc = alt_end;
                            continuation = Some(continuation_id);
                            continue;
                        }
                    }
                    return self.match_atom_and_continuation(pc, end_pc, state, continuation);
                }
            }
        }
    }

    fn single_alternative_group(
        &self,
        pc: usize,
        start_index: usize,
    ) -> Option<(usize, usize, Option<CaptureEnd>)> {
        let end = closing_group(self.pattern, pc)?;
        let kind = group_kind(self.pattern, pc);
        let group_start = match kind {
            GroupKind::Capturing => pc + 1,
            GroupKind::NonCapturing => pc + 3,
            GroupKind::Named { body_offset } => pc + body_offset,
            GroupKind::Lookahead { .. } | GroupKind::Lookbehind { .. } => return None,
        };
        let mut alternatives = group_alternatives(self.pattern, group_start, end);
        let (alt_start, alt_end) = alternatives.next()?;
        if alternatives.next().is_some() {
            return None;
        }
        let capture = self.group_indices.get(&pc).copied().map(|slot| CaptureEnd {
            slot,
            start: start_index,
        });
        Some((alt_start, alt_end, capture))
    }

    fn continue_at(
        &mut self,
        target: ContinuationTarget,
        state: &mut MatchState,
        parent: Option<usize>,
    ) -> bool {
        match target {
            ContinuationTarget::Pattern { pc, end_pc } => {
                self.match_pattern(pc, end_pc, state, parent)
            }
            ContinuationTarget::CollectRepeatedGroup { slot } => {
                let state = self.capture_state_pool.acquire_clone(state);
                self.repeated_group_results[slot].push(state);
                false
            }
            ContinuationTarget::CollectCaptureFreeRepeatedGroup { slot } => {
                debug_assert!(state.captures.is_empty());
                self.capture_free_repeated_group_results[slot].push(state.index);
                false
            }
        }
    }

    fn match_atom_and_continuation(
        &mut self,
        pc: usize,
        end_pc: usize,
        state: &mut MatchState,
        continuation: Option<usize>,
    ) -> bool {
        let Some(atom_end) = atom_end(self.pattern, pc, self.properties, self.options.unicode)
        else {
            return false;
        };
        let quantifier = quantifier(self.pattern, atom_end);
        if let Some(matcher) = simple_atom_matcher(self.pattern, pc, self.properties, self.options)
        {
            if quantifier.is_exactly_one() {
                let Some(next_index) =
                    matcher.step(self.text, state.index, self.properties, self.options)
                else {
                    return false;
                };
                state.index = next_index;
                return self.match_pattern(quantifier.next_pc, end_pc, state, continuation);
            }

            if !quantifier.greedy {
                return self.match_lazy_simple_atom(
                    &matcher,
                    quantifier,
                    end_pc,
                    state,
                    continuation,
                );
            }

            if matcher.has_fixed_width_one(self.options) {
                let entry_index = state.index;
                let Some(highest) = simple_atom_max_count(
                    self.text,
                    &matcher,
                    quantifier,
                    entry_index,
                    self.properties,
                    self.options,
                ) else {
                    return false;
                };
                for count in (quantifier.min..=highest).rev() {
                    state.index = entry_index + count;
                    if self.match_pattern(quantifier.next_pc, end_pc, state, continuation) {
                        return true;
                    }
                }
                return false;
            }

            let boundary_slot = self.simple_boundary_depth;
            self.simple_boundary_depth += 1;
            if boundary_slot == self.simple_boundary_scratch.len() {
                self.simple_boundary_scratch.push(Vec::new());
            }
            debug_assert!(self.simple_boundary_scratch[boundary_slot].is_empty());
            let entry_index = state.index;
            if !simple_atom_boundaries_into(
                self.text,
                &matcher,
                quantifier,
                entry_index,
                self.properties,
                self.options,
                &mut self.simple_boundary_scratch[boundary_slot],
            ) {
                self.simple_boundary_depth -= 1;
                return false;
            }
            let lowest = quantifier.min;
            let highest = self.simple_boundary_scratch[boundary_slot].len() - 1;
            let mut matched = false;
            for count in (lowest..=highest).rev() {
                state.index = self.simple_boundary_scratch[boundary_slot][count];
                if self.match_pattern(quantifier.next_pc, end_pc, state, continuation) {
                    matched = true;
                    break;
                }
            }
            self.simple_boundary_depth -= 1;
            self.simple_boundary_scratch[boundary_slot].clear();
            return matched;
        }

        if self.pattern[pc] == '(' {
            if quantifier.max == Some(1) && quantifier.min <= 1 {
                if let Some(matched) = self.match_group(pc, quantifier, end_pc, state, continuation)
                {
                    return matched;
                }
            } else if let Some(matched) =
                self.match_repeated_group(pc, quantifier, end_pc, state, continuation)
            {
                return matched;
            }
        }

        // The migration bridge still owns each candidate state, so a failed
        // continuation cannot mutate the caller. It now streams ordered
        // choices and reuses its work storage rather than building every
        // result before the first continuation attempt.
        let pattern = self.pattern;
        let text = self.text;
        let group_indices = self.group_indices;
        let properties = self.properties;
        let options = self.options;
        let mut scratch = std::mem::take(&mut self.repeat_scratch);
        let matched = match_repeated_atom_first(
            pattern,
            text,
            pc,
            quantifier,
            state.clone(),
            group_indices,
            properties,
            options,
            &mut scratch,
            |candidate| self.match_pattern(quantifier.next_pc, end_pc, candidate, continuation),
        );
        self.repeat_scratch = scratch;
        if let Some(candidate) = matched {
            *state = candidate;
            return true;
        }
        false
    }

    /// Lazy repetition of a single-code-point atom in priority order.
    ///
    /// The minimum repetitions are stepped first; a short run fails without
    /// trying the continuation. Each further repetition is stepped only after
    /// the continuation failed at the previous count, so the scan never reads
    /// past the returned match's last repetition plus one atom test. Greedy
    /// repetition still needs the longest run first and stays on the scans
    /// above.
    fn match_lazy_simple_atom(
        &mut self,
        matcher: &super::fast_scan::SimpleAtom<'_>,
        quantifier: super::Quantifier,
        end_pc: usize,
        state: &mut MatchState,
        continuation: Option<usize>,
    ) -> bool {
        debug_assert!(!quantifier.greedy);
        let entry_index = state.index;
        let mut index = entry_index;
        for _ in 0..quantifier.min {
            match matcher.step(self.text, index, self.properties, self.options) {
                Some(next) if next != index => index = next,
                _ => return false,
            }
        }
        let max = quantifier.max.unwrap_or(usize::MAX);
        let mut count = quantifier.min;
        loop {
            state.index = index;
            if self.match_pattern(quantifier.next_pc, end_pc, state, continuation) {
                return true;
            }
            if count >= max {
                break;
            }
            match matcher.step(self.text, index, self.properties, self.options) {
                Some(next) if next != index => index = next,
                _ => break,
            }
            count += 1;
        }
        state.index = entry_index;
        false
    }

    fn match_group(
        &mut self,
        pc: usize,
        quantifier: super::Quantifier,
        end_pc: usize,
        state: &mut MatchState,
        continuation: Option<usize>,
    ) -> Option<bool> {
        if matches!(group_kind(self.pattern, pc), GroupKind::Lookbehind { .. }) {
            return None;
        }
        if quantifier.is_exactly_one() {
            return self.match_group_once(
                pc,
                quantifier.next_pc,
                end_pc,
                state,
                continuation,
                false,
            );
        }

        let captures = atom_capture_indices(
            self.pattern,
            pc,
            self.group_indices,
            self.properties,
            self.options.unicode,
        );
        if quantifier.greedy {
            if self.match_group_once(
                pc,
                quantifier.next_pc,
                end_pc,
                state,
                continuation,
                quantifier.min == 0,
            )? {
                return Some(true);
            }
            return Some(self.match_group_zero(
                &captures,
                quantifier.next_pc,
                end_pc,
                state,
                continuation,
            ));
        }
        if self.match_group_zero(&captures, quantifier.next_pc, end_pc, state, continuation) {
            return Some(true);
        }
        self.match_group_once(
            pc,
            quantifier.next_pc,
            end_pc,
            state,
            continuation,
            quantifier.min == 0,
        )
    }

    /// Traverse quantified group choices without entering the all-state
    /// matcher. Each single-iteration body enumerates into a reusable nested
    /// result slot; the outer work stack preserves greedy/lazy priority and
    /// stops as soon as the surrounding continuation succeeds.
    #[inline(never)]
    fn match_repeated_group(
        &mut self,
        pc: usize,
        quantifier: super::Quantifier,
        end_pc: usize,
        state: &mut MatchState,
        continuation: Option<usize>,
    ) -> Option<bool> {
        if matches!(group_kind(self.pattern, pc), GroupKind::Lookbehind { .. }) {
            return None;
        }

        if state.captures.is_empty() {
            return self.match_capture_free_repeated_group(
                pc,
                quantifier,
                end_pc,
                state,
                continuation,
            );
        }

        let atom_captures = atom_capture_indices(
            self.pattern,
            pc,
            self.group_indices,
            self.properties,
            self.options.unicode,
        );
        let scratch_slot = self.capture_repeat_depth;
        self.capture_repeat_depth += 1;
        if scratch_slot == self.capture_repeat_scratch.len() {
            self.capture_repeat_scratch
                .push(CaptureRepeatScratch::default());
        }
        let mut scratch = std::mem::take(&mut self.capture_repeat_scratch[scratch_slot]);
        let initial_state = self.capture_state_pool.acquire_clone(state);
        scratch.work.push(CaptureRepeatWork::Expand {
            state: initial_state,
            count: 0,
        });
        let mut matched = false;

        while let Some(work) = scratch.work.pop() {
            match work {
                CaptureRepeatWork::Accept {
                    state: candidate_slot,
                    count,
                } => {
                    let candidate = self.capture_state_pool.take(candidate_slot);
                    let mut candidate = repeat_accept_state(candidate, count, &atom_captures);
                    if self.match_pattern(quantifier.next_pc, end_pc, &mut candidate, continuation)
                    {
                        std::mem::swap(state, &mut candidate);
                        self.capture_state_pool.put(candidate_slot, candidate);
                        self.capture_state_pool.release(candidate_slot);
                        self.capture_state_pool.release_work(&mut scratch.work);
                        matched = true;
                        break;
                    }
                    self.capture_state_pool.put(candidate_slot, candidate);
                    self.capture_state_pool.release(candidate_slot);
                }
                CaptureRepeatWork::Expand {
                    state: candidate_slot,
                    count,
                } => {
                    let mut candidate = self.capture_state_pool.take(candidate_slot);
                    if !scratch
                        .expanded
                        .insert(candidate.index, count, &candidate.captures)
                    {
                        self.capture_state_pool.put(candidate_slot, candidate);
                        self.capture_state_pool.release(candidate_slot);
                        continue;
                    }

                    if count >= quantifier.min {
                        let accepted_slot = self.capture_state_pool.acquire_clone(&candidate);
                        if quantifier.greedy {
                            scratch.work.push(CaptureRepeatWork::Accept {
                                state: accepted_slot,
                                count,
                            });
                        } else {
                            let accepted = self.capture_state_pool.take(accepted_slot);
                            let mut accepted = repeat_accept_state(accepted, count, &atom_captures);
                            if self.match_pattern(
                                quantifier.next_pc,
                                end_pc,
                                &mut accepted,
                                continuation,
                            ) {
                                std::mem::swap(state, &mut accepted);
                                self.capture_state_pool.put(accepted_slot, accepted);
                                self.capture_state_pool.release(accepted_slot);
                                self.capture_state_pool.put(candidate_slot, candidate);
                                self.capture_state_pool.release(candidate_slot);
                                self.capture_state_pool.release_work(&mut scratch.work);
                                matched = true;
                                break;
                            }
                            self.capture_state_pool.put(accepted_slot, accepted);
                            self.capture_state_pool.release(accepted_slot);
                        }
                    }

                    if quantifier.max.is_some_and(|max| count >= max) {
                        self.capture_state_pool.put(candidate_slot, candidate);
                        self.capture_state_pool.release(candidate_slot);
                        continue;
                    }

                    let result_slot = self.repeated_group_result_depth;
                    self.repeated_group_result_depth += 1;
                    if result_slot == self.repeated_group_results.len() {
                        self.repeated_group_results.push(Vec::new());
                    }
                    debug_assert!(self.repeated_group_results[result_slot].is_empty());
                    let collected = self.match_group_once_to(
                        pc,
                        ContinuationTarget::CollectRepeatedGroup { slot: result_slot },
                        &mut candidate,
                        None,
                        false,
                    );
                    self.repeated_group_result_depth -= 1;
                    let candidate_index = candidate.index;
                    self.capture_state_pool.put(candidate_slot, candidate);
                    self.capture_state_pool.release(candidate_slot);
                    if collected.is_none() {
                        for result in self.repeated_group_results[result_slot].drain(..) {
                            self.capture_state_pool.release(result);
                        }
                        self.capture_state_pool.release_work(&mut scratch.work);
                        scratch.expanded.clear();
                        self.capture_repeat_depth -= 1;
                        self.capture_repeat_scratch[scratch_slot] = scratch;
                        return None;
                    }
                    debug_assert_eq!(collected, Some(false));

                    for next_state in self.repeated_group_results[result_slot].drain(..).rev() {
                        if count < quantifier.min
                            || self.capture_state_pool.index(next_state) != candidate_index
                        {
                            scratch.work.push(CaptureRepeatWork::Expand {
                                state: next_state,
                                count: count + 1,
                            });
                        } else {
                            self.capture_state_pool.release(next_state);
                        }
                    }
                }
            }
        }

        self.capture_state_pool.release_work(&mut scratch.work);
        scratch.expanded.clear();
        self.capture_repeat_depth -= 1;
        self.capture_repeat_scratch[scratch_slot] = scratch;
        Some(matched)
    }

    /// Capture-free quantified groups need only input positions on their
    /// choice stack. This keeps the same explicit ordered traversal while
    /// avoiding owned `MatchState` copies for patterns with no capture slots.
    fn match_capture_free_repeated_group(
        &mut self,
        pc: usize,
        quantifier: super::Quantifier,
        end_pc: usize,
        state: &mut MatchState,
        continuation: Option<usize>,
    ) -> Option<bool> {
        debug_assert!(state.captures.is_empty());
        let entry_index = state.index;
        let mut scratch = std::mem::take(&mut self.capture_free_repeat_scratch);
        scratch
            .work
            .push(CaptureFreeRepeatWork::Expand(entry_index, 0));
        let mut matched = false;

        while let Some(work) = scratch.work.pop() {
            match work {
                CaptureFreeRepeatWork::Accept(index) => {
                    state.index = index;
                    if self.match_pattern(quantifier.next_pc, end_pc, state, continuation) {
                        matched = true;
                        break;
                    }
                }
                CaptureFreeRepeatWork::Expand(index, count) => {
                    if !scratch.expanded.insert(index, count, &[]) {
                        continue;
                    }

                    if count >= quantifier.min {
                        if quantifier.greedy {
                            scratch.work.push(CaptureFreeRepeatWork::Accept(index));
                        } else {
                            state.index = index;
                            if self.match_pattern(quantifier.next_pc, end_pc, state, continuation) {
                                matched = true;
                                break;
                            }
                        }
                    }

                    if quantifier.max.is_some_and(|max| count >= max) {
                        continue;
                    }

                    let result_slot = self.capture_free_repeated_group_result_depth;
                    self.capture_free_repeated_group_result_depth += 1;
                    if result_slot == self.capture_free_repeated_group_results.len() {
                        self.capture_free_repeated_group_results.push(Vec::new());
                    }
                    debug_assert!(self.capture_free_repeated_group_results[result_slot].is_empty());
                    state.index = index;
                    let collected = self.match_group_once_to(
                        pc,
                        ContinuationTarget::CollectCaptureFreeRepeatedGroup { slot: result_slot },
                        state,
                        None,
                        false,
                    );
                    self.capture_free_repeated_group_result_depth -= 1;
                    if collected.is_none() {
                        self.capture_free_repeated_group_results[result_slot].clear();
                        scratch.work.clear();
                        scratch.expanded.clear();
                        self.capture_free_repeat_scratch = scratch;
                        state.index = entry_index;
                        return None;
                    }
                    debug_assert_eq!(collected, Some(false));

                    for next_index in self.capture_free_repeated_group_results[result_slot]
                        .drain(..)
                        .rev()
                    {
                        if count < quantifier.min || next_index != index {
                            scratch
                                .work
                                .push(CaptureFreeRepeatWork::Expand(next_index, count + 1));
                        }
                    }
                }
            }
        }

        scratch.work.clear();
        scratch.expanded.clear();
        self.capture_free_repeat_scratch = scratch;
        if matched {
            Some(true)
        } else {
            state.index = entry_index;
            Some(false)
        }
    }

    fn match_group_zero(
        &mut self,
        captures: &[usize],
        next_pc: usize,
        end_pc: usize,
        state: &mut MatchState,
        continuation: Option<usize>,
    ) -> bool {
        let entry_index = state.index;
        let undo_checkpoint = self.capture_undo.len();
        let continuation_checkpoint = self.continuations.len();
        for capture in captures {
            self.write_capture(state, *capture, None);
        }
        if self.match_pattern(next_pc, end_pc, state, continuation) {
            return true;
        }
        state.index = entry_index;
        self.rollback_captures(state, undo_checkpoint);
        self.continuations.truncate(continuation_checkpoint);
        false
    }

    /// Match an ordinary group or lookahead without materializing its result
    /// states. Lookbehind retains the reverse matcher until that path can move
    /// as one semantic unit.
    fn match_group_once(
        &mut self,
        pc: usize,
        next_pc: usize,
        end_pc: usize,
        state: &mut MatchState,
        continuation: Option<usize>,
        reject_empty: bool,
    ) -> Option<bool> {
        self.match_group_once_to(
            pc,
            ContinuationTarget::Pattern {
                pc: next_pc,
                end_pc,
            },
            state,
            continuation,
            reject_empty,
        )
    }

    fn match_group_once_to(
        &mut self,
        pc: usize,
        target: ContinuationTarget,
        state: &mut MatchState,
        continuation: Option<usize>,
        reject_empty: bool,
    ) -> Option<bool> {
        let end = closing_group(self.pattern, pc)?;
        let kind = group_kind(self.pattern, pc);
        if let GroupKind::Lookahead { negative } = kind {
            return Some(self.match_lookahead(pc + 3, end, target, state, continuation, negative));
        }
        if matches!(kind, GroupKind::Lookbehind { .. }) {
            return None;
        }

        let capture = self.group_indices.get(&pc).copied().map(|slot| CaptureEnd {
            slot,
            start: state.index,
        });
        let group_start = match kind {
            GroupKind::Named { body_offset } => pc + body_offset,
            GroupKind::NonCapturing => pc + 3,
            _ => pc + 1,
        };
        for (alternative_start, alternative_end) in
            group_alternatives(self.pattern, group_start, end)
        {
            let continuation_id = self.continuations.len();
            self.continuations.push(Continuation {
                parent: continuation,
                target,
                capture,
                reject_empty_from: reject_empty.then_some(state.index),
            });
            if self.match_pattern(
                alternative_start,
                alternative_end,
                state,
                Some(continuation_id),
            ) {
                return Some(true);
            }
            self.continuations.truncate(continuation_id);
        }
        Some(false)
    }

    #[allow(clippy::too_many_arguments)]
    fn match_lookahead(
        &mut self,
        body_start: usize,
        body_end: usize,
        target: ContinuationTarget,
        state: &mut MatchState,
        continuation: Option<usize>,
        negative: bool,
    ) -> bool {
        let assertion_index = state.index;
        let undo_checkpoint = self.capture_undo.len();
        let continuation_checkpoint = self.continuations.len();
        let mut matched = false;
        for (alternative_start, alternative_end) in
            group_alternatives(self.pattern, body_start, body_end)
        {
            if self.match_pattern(alternative_start, alternative_end, state, None) {
                matched = true;
                break;
            }
        }
        self.continuations.truncate(continuation_checkpoint);

        if negative {
            state.index = assertion_index;
            self.rollback_captures(state, undo_checkpoint);
            return !matched && self.continue_at(target, state, continuation);
        }
        if !matched {
            return false;
        }
        // A positive lookahead is atomic: retain the captures from its first
        // body match, restore its zero-width index, and do not revisit the body
        // if the outer continuation later fails.
        state.index = assertion_index;
        self.continue_at(target, state, continuation)
    }

    fn write_capture(&mut self, state: &mut MatchState, slot: usize, value: Capture) {
        if state.captures[slot] == value {
            return;
        }
        self.capture_undo.push(CaptureUndo {
            slot,
            previous: state.captures[slot],
        });
        state.captures[slot] = value;
    }

    fn rollback_captures(&mut self, state: &mut MatchState, checkpoint: usize) {
        while self.capture_undo.len() > checkpoint {
            let undo = self.capture_undo.pop().expect("undo length checked");
            state.captures[undo.slot] = undo.previous;
        }
    }
}
