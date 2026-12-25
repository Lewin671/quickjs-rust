//! UTF-16 (`&[u16]`) input adapter for the unified RegExp bytecode interpreter.
//!
//! Uses a single runtime `unicode: bool` specialization in `exec_at_wide_impl`
//! with outlined cold surrogate-pair decoding so BMP and full-Unicode execution
//! share one interpreter body instead of duplicating ~42 KiB in `.text`.

use qjs_unicode::regexp_canonicalize;

use super::super::bytecode::{CompiledClass, CompiledRegexp, SimpleRepeatAtom};
use super::RegexpScratch;
use super::latin1::{RegexpInput, exec_at, match_simple_atom_cp};
use crate::RuntimeError;
use crate::stack_policy::StackPolicy;

#[inline(always)]
pub(super) fn is_trailing_surrogate_at(units: &[u16], index: usize) -> bool {
    index > 0
        && index < units.len()
        && (0xD800..=0xDBFF).contains(&units[index - 1])
        && (0xDC00..=0xDFFF).contains(&units[index])
}

#[cold]
#[inline(never)]
fn decode_surrogate_forward(units: &[u16], pos: usize, first: u16) -> (u32, usize) {
    if let Some(&second) = units.get(pos + 1)
        && (0xDC00..=0xDFFF).contains(&second)
    {
        let cp = 0x10000 + ((u32::from(first) - 0xD800) << 10) + (u32::from(second) - 0xDC00);
        return (cp, pos + 2);
    }
    (u32::from(first), pos + 1)
}

#[cold]
#[inline(never)]
fn decode_surrogate_backward(units: &[u16], prev: usize, last: u16) -> (u32, usize) {
    if prev > 0 && (0xD800..=0xDBFF).contains(&units[prev - 1]) {
        let high = units[prev - 1];
        let cp = 0x10000 + ((u32::from(high) - 0xD800) << 10) + (u32::from(last) - 0xDC00);
        return (cp, prev - 1);
    }
    (u32::from(last), prev)
}

#[inline(always)]
pub(super) fn wide_step_at<const UNICODE: bool>(units: &[u16], pos: usize) -> Option<(u32, usize)> {
    step_at_wide(units, pos, UNICODE)
}

#[inline(always)]
fn step_at_wide(units: &[u16], pos: usize, unicode: bool) -> Option<(u32, usize)> {
    let first = *units.get(pos)?;
    if unicode && (first & 0xFC00) == 0xD800 {
        return Some(decode_surrogate_forward(units, pos, first));
    }
    Some((u32::from(first), pos + 1))
}

#[inline(always)]
fn step_before_wide(units: &[u16], pos: usize, unicode: bool) -> Option<(u32, usize)> {
    let prev = pos.checked_sub(1)?;
    let last = units[prev];
    if unicode && (last & 0xFC00) == 0xDC00 {
        return Some(decode_surrogate_backward(units, prev, last));
    }
    Some((u32::from(last), prev))
}

#[derive(Clone, Copy)]
struct WideInput<'a> {
    units: &'a [u16],
    unicode: bool,
}

impl RegexpInput for WideInput<'_> {
    #[inline(always)]
    fn len(self) -> usize {
        self.units.len()
    }

    #[inline(always)]
    fn step_at(self, pos: usize) -> Option<(u32, usize)> {
        step_at_wide(self.units, pos, self.unicode)
    }

    #[inline(always)]
    fn step_before(self, pos: usize) -> Option<(u32, usize)> {
        step_before_wide(self.units, pos, self.unicode)
    }

    #[inline(always)]
    fn step_back_pos(self, pos: usize) -> usize {
        step_before_wide(self.units, pos, self.unicode)
            .expect("greedy backtrack pos > 0")
            .1
    }

    #[inline(always)]
    fn match_char8(self, pos: usize, expected: u8) -> Option<usize> {
        (pos < self.units.len() && self.units[pos] == u16::from(expected)).then_some(pos + 1)
    }

    #[inline(always)]
    fn match_char8_icase(self, pos: usize, expected_lower: u8) -> Option<usize> {
        let u = *self.units.get(pos)?;
        let ok = if u < 128 {
            (u as u8).to_ascii_lowercase() == expected_lower
        } else {
            self.unicode
                && ((expected_lower == b'k' && u == 0x212A)
                    || (expected_lower == b's' && u == 0x017F))
        };
        ok.then_some(pos + 1)
    }

    #[inline(always)]
    fn match_literal_ascii(self, pos: usize, lit: &[u8], icase: bool) -> Option<usize> {
        let slice = self.units.get(pos..pos + lit.len())?;
        let ok = if icase {
            slice
                .iter()
                .zip(lit.iter())
                .all(|(&u, &b)| u < 128 && (u as u8).to_ascii_lowercase() == b)
        } else {
            slice
                .iter()
                .zip(lit.iter())
                .all(|(&u, &b)| u == u16::from(b))
        };
        ok.then_some(pos + lit.len())
    }

    #[cold]
    #[inline(never)]
    fn match_backref(
        self,
        pos: usize,
        cap_s: usize,
        cap_e: usize,
        ignore_case: bool,
        _unicode: bool,
        backward: bool,
    ) -> Option<usize> {
        let mut ci = if backward { cap_e } else { cap_s };
        let mut ti = pos;
        while if backward { ci > cap_s } else { ci < cap_e } {
            let (c1, nc) = if backward {
                let (c, p) = self.step_before(ci)?;
                if p < cap_s {
                    return None;
                }
                (c, p)
            } else {
                let (c, n) = self.step_at(ci)?;
                if n > cap_e {
                    return None;
                }
                (c, n)
            };
            let (c2, nt) = if backward {
                self.step_before(ti)?
            } else {
                self.step_at(ti)?
            };
            let eq = if ignore_case {
                c1 == c2
                    || regexp_canonicalize(c1, self.unicode)
                        == regexp_canonicalize(c2, self.unicode)
            } else {
                c1 == c2
            };
            if !eq {
                return None;
            }
            ci = nc;
            ti = nt;
        }
        (!self.unicode || !is_trailing_surrogate_at(self.units, ti)).then_some(ti)
    }

    #[inline(always)]
    fn scan_atom(
        self,
        pos: usize,
        min: usize,
        max_raw: u32,
        greedy: bool,
        atom: SimpleRepeatAtom,
        arg: u16,
        classes: &[CompiledClass],
    ) -> Option<(usize, usize, usize, u32)> {
        let max = if max_raw == u32::MAX {
            usize::MAX
        } else {
            max_raw as usize
        };
        let limit = if greedy { max } else { min };
        let mut cur = pos;
        let mut prev = pos;
        let mut count = 0usize;
        while count < limit {
            let Some((cp, next)) = self.step_at(cur) else {
                break;
            };
            if !match_simple_atom_cp(cp, atom, arg, classes) {
                break;
            }
            prev = cur;
            cur = next;
            count += 1;
        }
        if count < min {
            return None;
        }
        let aux = if greedy {
            (count - min) as u32
        } else if max == usize::MAX {
            u32::MAX
        } else {
            (max - min).min(u32::MAX as usize) as u32
        };
        Some((cur, prev, count, aux))
    }

    #[inline(always)]
    fn dec_lazy_rem(rem: u32) -> u32 {
        if rem == u32::MAX { u32::MAX } else { rem - 1 }
    }
}

#[inline(never)]
fn exec_at_wide_impl(
    program: &CompiledRegexp,
    units: &[u16],
    start_pos: usize,
    unicode: bool,
    scratch: &mut RegexpScratch,
    stack_policy: Option<&StackPolicy>,
    poll_countdown: &mut u16,
) -> Result<Option<usize>, RuntimeError> {
    exec_at(
        program,
        WideInput { units, unicode },
        start_pos,
        scratch,
        stack_policy,
        poll_countdown,
    )
}

#[inline(always)]
pub(super) fn exec_at_wide<const UNICODE: bool>(
    program: &CompiledRegexp,
    units: &[u16],
    start_pos: usize,
    scratch: &mut RegexpScratch,
    stack_policy: Option<&StackPolicy>,
    poll_countdown: &mut u16,
) -> Result<Option<usize>, RuntimeError> {
    exec_at_wide_impl(
        program,
        units,
        start_pos,
        UNICODE,
        scratch,
        stack_policy,
        poll_countdown,
    )
}
