//! Backreference matching helpers whose cursor width depends on RegExp mode.

use super::chars_equal;
use crate::value::StringUnits;

pub(super) fn match_unicode_backreference_forward(
    text: StringUnits<'_>,
    capture_start: usize,
    capture_end: usize,
    candidate: usize,
    ignore_case: bool,
) -> Option<usize> {
    if text.is_trailing_surrogate_at(capture_start)
        || text.is_trailing_surrogate_at(capture_end)
        || text.is_trailing_surrogate_at(candidate)
    {
        return None;
    }
    let mut capture_index = capture_start;
    let mut candidate_index = candidate;
    while capture_index < capture_end {
        let (captured, next_capture) = text.code_point_step_at(capture_index)?;
        if next_capture > capture_end {
            return None;
        }
        let (current, next_candidate) = text.code_point_step_at(candidate_index)?;
        if !chars_equal(current, captured, ignore_case, true) {
            return None;
        }
        capture_index = next_capture;
        candidate_index = next_candidate;
    }
    (capture_index == capture_end && !text.is_trailing_surrogate_at(candidate_index))
        .then_some(candidate_index)
}

pub(super) fn match_unicode_backreference_reverse(
    text: StringUnits<'_>,
    capture_start: usize,
    capture_end: usize,
    candidate_end: usize,
    ignore_case: bool,
) -> Option<usize> {
    if text.is_trailing_surrogate_at(capture_start)
        || text.is_trailing_surrogate_at(capture_end)
        || text.is_trailing_surrogate_at(candidate_end)
    {
        return None;
    }
    let mut capture_index = capture_end;
    let mut candidate_index = candidate_end;
    while capture_index > capture_start {
        let (captured, previous_capture) = text.code_point_step_before(capture_index)?;
        if previous_capture < capture_start {
            return None;
        }
        let (current, previous_candidate) = text.code_point_step_before(candidate_index)?;
        if !chars_equal(current, captured, ignore_case, true) {
            return None;
        }
        capture_index = previous_capture;
        candidate_index = previous_candidate;
    }
    (capture_index == capture_start && !text.is_trailing_surrogate_at(candidate_index))
        .then_some(candidate_index)
}
