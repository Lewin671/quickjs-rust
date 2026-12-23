//! Stable bottom-up merge sort whose comparisons call a JS comparator.
//!
//! The sort works on its own copy of the values and is written as a
//! [`CallbackLoop`]: each step uses the last comparison to place a value and
//! passes the next pair that needs comparing. It makes O(n log n) comparisons,
//! one per run where the runs already follow each other, and one per value when
//! the input is strictly descending.

use crate::{
    RuntimeError, Value,
    bytecode::{CallbackArguments, CallbackLoop, CallbackTarget, LoopStep, run_callback_loop},
    to_number_with_env,
};

struct ComparatorSort {
    /// Runs of `width` sorted values; the merged ones go to `merged`.
    values: Vec<Value>,
    merged: Vec<Value>,
    width: usize,
    /// The next value of the left run, `left..middle`.
    left: usize,
    middle: usize,
    /// The next value of the right run, `right..end`.
    right: usize,
    end: usize,
    /// While every value so far compared greater than the next one: the length
    /// of that prefix, `0` once it ended. Equal values end it, since reversing
    /// them would not be stable.
    descending: usize,
    /// Whether the last comparison was between the last value of the left run
    /// and the first of the right one, to see whether the runs need merging.
    probing: bool,
    /// That probe said "greater", so its pair needs no second comparison.
    overlaps: bool,
    /// A comparison result that is not a number yet.
    unconverted: Option<Value>,
}

impl ComparatorSort {
    fn new(values: Vec<Value>) -> Self {
        Self {
            merged: Vec::with_capacity(values.len()),
            values,
            width: 1,
            left: 0,
            middle: 0,
            right: 0,
            end: 0,
            descending: 1,
            probing: false,
            overlaps: false,
            unconverted: None,
        }
    }

    fn move_to_merged(&mut self, from: usize, to: usize) {
        for value in &mut self.values[from..to] {
            self.merged
                .push(std::mem::replace(value, Value::undefined()));
        }
    }

    /// Moves what is left of the current runs once they need no comparison.
    fn finish_runs(&mut self) {
        self.move_to_merged(self.left, self.middle);
        self.move_to_merged(self.right, self.end);
        self.left = self.end;
        self.middle = self.end;
        self.right = self.end;
    }

    #[inline(always)]
    fn take_right(&mut self) {
        self.move_to_merged(self.right, self.right + 1);
        self.right += 1;
    }

    /// Uses the order of the pair [`Self::next_pair`] returned last. Equal
    /// values keep their order: the right one goes first only when the left one
    /// compares greater.
    #[inline(always)]
    fn settle(&mut self, order: f64) {
        let greater = order > 0.0;
        if self.descending != 0 {
            self.settle_descending(greater);
        } else if std::mem::take(&mut self.probing) {
            if greater {
                self.overlaps = true;
            } else {
                self.finish_runs();
            }
        } else if greater {
            self.take_right();
        } else {
            self.move_to_merged(self.left, self.left + 1);
            self.left += 1;
        }
    }

    #[inline(never)]
    fn settle_descending(&mut self, greater: bool) {
        let length = self.values.len();
        if greater {
            self.descending += 1;
            if self.descending < length {
                return;
            }
            let descending = self.values.iter_mut().rev();
            self.merged
                .extend(descending.map(|value| std::mem::replace(value, Value::undefined())));
            self.width = length;
            (self.left, self.middle) = (length, length);
            (self.right, self.end) = (length, length);
            self.descending = 0;
            return;
        }
        // The first comparison is also the first one of the merge sort.
        let first_is_greater = self.descending > 1;
        self.descending = 0;
        self.start_runs();
        self.settle(f64::from(u8::from(first_is_greater)));
    }

    /// The indices of the next two values to compare; `None` when `values` is
    /// sorted.
    #[inline(always)]
    fn next_pair(&mut self) -> Option<(usize, usize)> {
        if self.descending != 0 {
            return Some((self.descending - 1, self.descending));
        }
        loop {
            if self.left < self.middle && self.right < self.end {
                if self.overlaps && self.left == self.middle - 1 {
                    // Nothing was taken from the right run yet: the probe's
                    // pair, unless the right run has advanced.
                    self.overlaps = false;
                    if self.right == self.middle {
                        self.take_right();
                        continue;
                    }
                }
                return Some((self.left, self.right));
            }
            self.finish_runs();
            if !self.start_runs() {
                return None;
            }
            if self.middle - self.left > 1 && self.right < self.end {
                self.probing = true;
                return Some((self.middle - 1, self.right));
            }
        }
    }

    /// Moves on to the next two runs, of the next pass if need be.
    fn start_runs(&mut self) -> bool {
        let length = self.values.len();
        if self.end == length {
            std::mem::swap(&mut self.values, &mut self.merged);
            self.merged.clear();
            self.width *= 2;
            if self.width >= length {
                return false;
            }
            self.end = 0;
        }
        self.left = self.end;
        self.middle = (self.left + self.width).min(length);
        self.right = self.middle;
        self.end = (self.middle + self.width).min(length);
        self.overlaps = false;
        true
    }
}

impl CallbackLoop for ComparatorSort {
    fn step(&mut self, result: Option<Value>, arguments: &mut CallbackArguments<'_>) -> LoopStep {
        if let Some(result) = result {
            let Some(order) = result.as_number() else {
                self.unconverted = Some(result);
                return LoopStep::Leave;
            };
            self.settle(order);
        }
        let Some((left, right)) = self.next_pair() else {
            return LoopStep::Leave;
        };
        arguments.put(0, self.values[left].clone());
        arguments.put(1, self.values[right].clone());
        LoopStep::Call
    }
}

/// Sorts `values` by `comparator`, which must be callable.
pub(crate) fn sort_with_comparator(
    values: Vec<Value>,
    comparator: &Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Vec<Value>, RuntimeError> {
    if values.len() < 2 {
        return Ok(values);
    }
    let this_value = Value::undefined();
    let target = CallbackTarget::new(comparator, &this_value, 2);
    let mut sort = ComparatorSort::new(values);
    loop {
        run_callback_loop(&target, &mut sort, env)?;
        let Some(result) = sort.unconverted.take() else {
            return Ok(sort.values);
        };
        let order = to_number_with_env(result, env)?;
        sort.settle(order);
    }
}

#[cfg(test)]
mod tests {
    use super::ComparatorSort;
    use crate::Value;

    fn sorted(input: &[u32]) -> (Vec<(u32, usize)>, usize) {
        let mut sort = ComparatorSort::new(
            input
                .iter()
                .enumerate()
                .map(|(index, key)| Value::number(f64::from(*key) * 1000.0 + index as f64))
                .collect(),
        );
        let key = |value: &Value| {
            let number = value.as_number().expect("a number") as u32;
            (number / 1000, (number % 1000) as usize)
        };
        let mut comparisons = 0;
        if input.len() > 1 {
            while let Some((left, right)) = sort.next_pair() {
                comparisons += 1;
                let left = key(&sort.values[left]).0;
                let right = key(&sort.values[right]).0;
                sort.settle(f64::from(left) - f64::from(right));
            }
        }
        (sort.values.iter().map(key).collect(), comparisons)
    }

    #[test]
    fn sorts_every_length_stably() {
        let mut state = 7_u32;
        for length in 0..70 {
            for spread in [1, 3, 100] {
                let input: Vec<u32> = (0..length)
                    .map(|_| {
                        state = state.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                        (state >> 16) % spread
                    })
                    .collect();
                let mut expected: Vec<(u32, usize)> = input.iter().copied().zip(0..).collect();
                expected.sort();
                assert_eq!(sorted(&input).0, expected, "input {input:?}");
            }
        }
    }

    #[test]
    fn compares_sorted_runs_once() {
        let input: Vec<u32> = (0..64).collect();
        assert_eq!(sorted(&input).1, 63);
    }

    #[test]
    fn compares_a_descending_input_once() {
        let input: Vec<u32> = (0..64).rev().collect();
        assert_eq!(sorted(&input).1, 63);
        for rising in 1..64 {
            let mut input = input.clone();
            input[rising..].reverse();
            let mut expected = input.clone();
            expected.sort();
            let output: Vec<u32> = sorted(&input).0.iter().map(|value| value.0).collect();
            assert_eq!(output, expected);
        }
    }
}
