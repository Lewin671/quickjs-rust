//! Monomorphized UTF-16 (`&[u16]`) bytecode interpreter for compiled RegExps.
//!
//! Parameterized on `const UNICODE: bool` so BMP code-unit mode (`false`) and
//! full Unicode / `unicodeSets` surrogate-pair mode (`true`) compile to tight
//! specialized loops without per-step flag checks.

use qjs_unicode::regexp_canonicalize;

use super::super::bytecode::{
    CompiledClass, CompiledRegexp, SimpleRepeatAtom, is_line_terminator, is_word_char, read_i32,
    read_u16, read_u32,
};
use super::{
    BacktrackFrame, FrameKind, RegexpScratch, UNDO_REG_DEC, UNDO_REG_POP, UNDO_REG_PUSH, UNSET,
    poll_interrupt,
};
use crate::RuntimeError;
use crate::stack_policy::StackPolicy;

// ---------------------------------------------------------------------------
// Wide UTF-16 (`&[u16]`) interpreter (monomorphized on `UNICODE`)
// ---------------------------------------------------------------------------

#[inline(always)]
pub(super) fn is_trailing_surrogate_at(units: &[u16], index: usize) -> bool {
    index > 0
        && index < units.len()
        && (0xD800..=0xDBFF).contains(&units[index - 1])
        && (0xDC00..=0xDFFF).contains(&units[index])
}

#[inline(always)]
pub(super) fn wide_step_at<const UNICODE: bool>(units: &[u16], pos: usize) -> Option<(u32, usize)> {
    let first = *units.get(pos)?;
    if UNICODE
        && (0xD800..=0xDBFF).contains(&first)
        && let Some(&second) = units.get(pos + 1)
        && (0xDC00..=0xDFFF).contains(&second)
    {
        let cp = 0x10000 + ((u32::from(first) - 0xD800) << 10) + (u32::from(second) - 0xDC00);
        return Some((cp, pos + 2));
    }
    Some((u32::from(first), pos + 1))
}

#[inline(always)]
fn wide_step_before<const UNICODE: bool>(units: &[u16], pos: usize) -> Option<(u32, usize)> {
    let prev = pos.checked_sub(1)?;
    let last = units[prev];
    if UNICODE
        && (0xDC00..=0xDFFF).contains(&last)
        && prev > 0
        && (0xD800..=0xDBFF).contains(&units[prev - 1])
    {
        let high = units[prev - 1];
        let cp = 0x10000 + ((u32::from(high) - 0xD800) << 10) + (u32::from(last) - 0xDC00);
        return Some((cp, prev - 1));
    }
    Some((u32::from(last), prev))
}

#[inline(always)]
fn match_simple_atom_cp(
    cp: u32,
    atom: SimpleRepeatAtom,
    arg: u16,
    classes: &[CompiledClass],
) -> bool {
    match atom {
        SimpleRepeatAtom::Char8 => cp == u32::from(arg),
        SimpleRepeatAtom::Char8ICase => cp < 128 && (cp as u8).to_ascii_lowercase() == arg as u8,
        SimpleRepeatAtom::Dot => !is_line_terminator(cp),
        SimpleRepeatAtom::Any => true,
        SimpleRepeatAtom::Class => classes[usize::from(arg)].matches(cp),
    }
}

pub(super) fn exec_at_wide<const UNICODE: bool>(
    program: &CompiledRegexp,
    units: &[u16],
    start_pos: usize,
    scratch: &mut RegexpScratch,
    stack_policy: Option<&StackPolicy>,
    poll_countdown: &mut u16,
) -> Result<Option<usize>, RuntimeError> {
    let code = &program.code;
    let classes = &program.classes;
    let ascii_literals = &program.ascii_literals;
    let ignore_case = program.flags.ignore_case();
    let len = units.len();

    let mut pc = 0usize;
    let mut pos = start_pos;
    let mut lookaround_depth = 0u32;

    loop {
        let op = code[pc];
        pc += 1;
        let failed = match op {
            0 => {
                if lookaround_depth == 0 {
                    return Ok(Some(pos));
                }
                lookaround_depth -= 1;
                let mut resolved_outer_fail = false;
                while let Some(frame) = scratch.bt_stack.pop() {
                    match frame.kind {
                        FrameKind::LookaroundPos => {
                            pos = frame.pos as usize;
                            pc = frame.pc as usize;
                            break;
                        }
                        FrameKind::LookaroundNeg => {
                            scratch.unwind_undo(frame.undo_len as usize);
                            resolved_outer_fail = true;
                            break;
                        }
                        FrameKind::Split | FrameKind::GreedyAtom | FrameKind::LazyAtom => {}
                    }
                }
                if !resolved_outer_fail {
                    continue;
                }
                true
            }
            1 => {
                let rel = read_i32(code, pc);
                pc = (pc + 4).wrapping_add_signed(rel as isize);
                if rel < 0 {
                    poll_interrupt(stack_policy, poll_countdown)?;
                }
                false
            }
            2 => {
                let rel = read_i32(code, pc);
                let next_pc = pc + 4;
                let target = next_pc.wrapping_add_signed(rel as isize);
                scratch.push_bt(BacktrackFrame {
                    pc: target as u32,
                    pos: pos as u32,
                    undo_len: scratch.undo_stack.len() as u32,
                    aux: 0,
                    kind: FrameKind::Split,
                })?;
                pc = next_pc;
                false
            }
            3 => {
                let rel = read_i32(code, pc);
                let next_pc = pc + 4;
                let target = next_pc.wrapping_add_signed(rel as isize);
                scratch.push_bt(BacktrackFrame {
                    pc: next_pc as u32,
                    pos: pos as u32,
                    undo_len: scratch.undo_stack.len() as u32,
                    aux: 0,
                    kind: FrameKind::Split,
                })?;
                pc = target;
                false
            }
            4 => {
                let expected = u32::from(code[pc]);
                pc += 1;
                if let Some((cp, next)) = wide_step_at::<UNICODE>(units, pos)
                    && cp == expected
                {
                    pos = next;
                    false
                } else {
                    true
                }
            }
            5 => {
                let expected_lower = code[pc];
                pc += 1;
                if let Some((cp, next)) = wide_step_at::<UNICODE>(units, pos) {
                    let ok = if cp < 128 {
                        (cp as u8).to_ascii_lowercase() == expected_lower
                    } else {
                        UNICODE
                            && ((expected_lower == b'k' && cp == 0x212A)
                                || (expected_lower == b's' && cp == 0x017F))
                    };
                    if ok {
                        pos = next;
                        false
                    } else {
                        true
                    }
                } else {
                    true
                }
            }
            6 => {
                let expected = read_u32(code, pc);
                pc += 4;
                if let Some((cp, next)) = wide_step_at::<UNICODE>(units, pos) {
                    let c = if ignore_case {
                        regexp_canonicalize(cp, UNICODE)
                    } else {
                        cp
                    };
                    if c == expected {
                        pos = next;
                        false
                    } else {
                        true
                    }
                } else {
                    true
                }
            }
            7 => {
                let off = usize::from(read_u16(code, pc));
                let l = usize::from(read_u16(code, pc + 2));
                pc += 4;
                let lit = &ascii_literals[off..off + l];
                if let Some(slice) = units.get(pos..pos + l)
                    && slice
                        .iter()
                        .zip(lit.iter())
                        .all(|(&u, &b)| u == u16::from(b))
                {
                    pos += l;
                    false
                } else {
                    true
                }
            }
            8 => {
                let off = usize::from(read_u16(code, pc));
                let l = usize::from(read_u16(code, pc + 2));
                pc += 4;
                let lit = &ascii_literals[off..off + l];
                if let Some(slice) = units.get(pos..pos + l)
                    && slice
                        .iter()
                        .zip(lit.iter())
                        .all(|(&u, &b)| u < 128 && (u as u8).to_ascii_lowercase() == b)
                {
                    pos += l;
                    false
                } else {
                    true
                }
            }
            9 => {
                if let Some((cp, next)) = wide_step_at::<UNICODE>(units, pos)
                    && !is_line_terminator(cp)
                {
                    pos = next;
                    false
                } else {
                    true
                }
            }
            10 => {
                if let Some((_, next)) = wide_step_at::<UNICODE>(units, pos) {
                    pos = next;
                    false
                } else {
                    true
                }
            }
            11 => {
                let idx = usize::from(read_u16(code, pc));
                pc += 2;
                if let Some((cp, next)) = wide_step_at::<UNICODE>(units, pos)
                    && classes[idx].matches(cp)
                {
                    pos = next;
                    false
                } else {
                    true
                }
            }
            12 => {
                if let Some((_, prev)) = wide_step_before::<UNICODE>(units, pos) {
                    pos = prev;
                    false
                } else {
                    true
                }
            }
            13 => pos != 0,
            14 => !(pos == 0 || is_line_terminator(u32::from(units[pos - 1]))),
            15 => pos != len,
            16 => !(pos == len || is_line_terminator(u32::from(units[pos]))),
            17 => {
                let before = wide_step_before::<UNICODE>(units, pos)
                    .is_some_and(|(cp, _)| is_word_char(cp, ignore_case, UNICODE));
                let after = wide_step_at::<UNICODE>(units, pos)
                    .is_some_and(|(cp, _)| is_word_char(cp, ignore_case, UNICODE));
                before == after
            }
            18 => {
                let before = wide_step_before::<UNICODE>(units, pos)
                    .is_some_and(|(cp, _)| is_word_char(cp, ignore_case, UNICODE));
                let after = wide_step_at::<UNICODE>(units, pos)
                    .is_some_and(|(cp, _)| is_word_char(cp, ignore_case, UNICODE));
                before != after
            }
            19 => {
                let slot = usize::from(read_u16(code, pc)) * 2;
                pc += 2;
                let new_val = pos as u32;
                let old = scratch.captures[slot];
                if old != new_val {
                    if !scratch.bt_stack.is_empty() {
                        scratch.push_undo(slot as u16, old)?;
                    }
                    scratch.captures[slot] = new_val;
                }
                false
            }
            20 => {
                let slot = usize::from(read_u16(code, pc)) * 2 + 1;
                pc += 2;
                let new_val = pos as u32;
                let old = scratch.captures[slot];
                if old != new_val {
                    if !scratch.bt_stack.is_empty() {
                        scratch.push_undo(slot as u16, old)?;
                    }
                    scratch.captures[slot] = new_val;
                }
                false
            }
            21 => {
                let first = usize::from(read_u16(code, pc));
                let last = usize::from(read_u16(code, pc + 2));
                pc += 4;
                let log = !scratch.bt_stack.is_empty();
                for group in first..=last {
                    let s = group * 2;
                    let old_s = scratch.captures[s];
                    if old_s != UNSET {
                        if log {
                            scratch.push_undo(s as u16, old_s)?;
                        }
                        scratch.captures[s] = UNSET;
                    }
                    let e = s + 1;
                    let old_e = scratch.captures[e];
                    if old_e != UNSET {
                        if log {
                            scratch.push_undo(e as u16, old_e)?;
                        }
                        scratch.captures[e] = UNSET;
                    }
                }
                false
            }
            22 => {
                let slot = usize::from(read_u16(code, pc)) * 2;
                pc += 2;
                let cap_s = scratch.captures[slot];
                let cap_e = scratch.captures[slot + 1];
                if cap_s == UNSET || cap_e == UNSET {
                    false
                } else {
                    let mut ci = cap_s as usize;
                    let ce = cap_e as usize;
                    let mut ti = pos;
                    let mut ok = true;
                    while ci < ce {
                        let Some((c1, nc)) = wide_step_at::<UNICODE>(units, ci) else {
                            ok = false;
                            break;
                        };
                        if nc > ce {
                            ok = false;
                            break;
                        }
                        let Some((c2, nt)) = wide_step_at::<UNICODE>(units, ti) else {
                            ok = false;
                            break;
                        };
                        let eq = if ignore_case {
                            c1 == c2
                                || regexp_canonicalize(c1, UNICODE)
                                    == regexp_canonicalize(c2, UNICODE)
                        } else {
                            c1 == c2
                        };
                        if !eq {
                            ok = false;
                            break;
                        }
                        ci = nc;
                        ti = nt;
                    }
                    if ok && (!UNICODE || !is_trailing_surrogate_at(units, ti)) {
                        pos = ti;
                        false
                    } else {
                        true
                    }
                }
            }
            23 => {
                let slot = usize::from(read_u16(code, pc)) * 2;
                pc += 2;
                let cap_s = scratch.captures[slot];
                let cap_e = scratch.captures[slot + 1];
                if cap_s == UNSET || cap_e == UNSET {
                    false
                } else {
                    let cs = cap_s as usize;
                    let mut ci = cap_e as usize;
                    let mut ti = pos;
                    let mut ok = true;
                    while ci > cs {
                        let Some((c1, pc_idx)) = wide_step_before::<UNICODE>(units, ci) else {
                            ok = false;
                            break;
                        };
                        if pc_idx < cs {
                            ok = false;
                            break;
                        }
                        let Some((c2, pt_idx)) = wide_step_before::<UNICODE>(units, ti) else {
                            ok = false;
                            break;
                        };
                        let eq = if ignore_case {
                            c1 == c2
                                || regexp_canonicalize(c1, UNICODE)
                                    == regexp_canonicalize(c2, UNICODE)
                        } else {
                            c1 == c2
                        };
                        if !eq {
                            ok = false;
                            break;
                        }
                        ci = pc_idx;
                        ti = pt_idx;
                    }
                    if ok && (!UNICODE || !is_trailing_surrogate_at(units, ti)) {
                        pos = ti;
                        false
                    } else {
                        true
                    }
                }
            }
            24 => {
                let n = read_u32(code, pc);
                pc += 4;
                scratch.reg_stack.push(n);
                if !scratch.bt_stack.is_empty() {
                    scratch.push_undo(UNDO_REG_PUSH, 0)?;
                }
                false
            }
            25 => {
                let rel = read_i32(code, pc);
                let next_pc = pc + 4;
                let top = scratch.reg_stack.last_mut().expect("reg_stack non-empty");
                let old = *top;
                let new_val = old.saturating_sub(1);
                *top = new_val;
                if !scratch.bt_stack.is_empty() {
                    scratch.push_undo(UNDO_REG_DEC, old)?;
                }
                if new_val != 0 {
                    pc = next_pc.wrapping_add_signed(rel as isize);
                    poll_interrupt(stack_policy, poll_countdown)?;
                } else {
                    pc = next_pc;
                }
                false
            }
            26 => {
                let popped = scratch.reg_stack.pop().expect("reg_stack non-empty");
                if !scratch.bt_stack.is_empty() {
                    scratch.push_undo(UNDO_REG_POP, popped)?;
                }
                false
            }
            27 => {
                scratch.reg_stack.push(pos as u32);
                if !scratch.bt_stack.is_empty() {
                    scratch.push_undo(UNDO_REG_PUSH, 0)?;
                }
                false
            }
            28 => {
                let saved = scratch.reg_stack.pop().expect("reg_stack non-empty");
                if !scratch.bt_stack.is_empty() {
                    scratch.push_undo(UNDO_REG_POP, saved)?;
                }
                saved == pos as u32
            }
            29 => {
                let op_pc = pc - 1;
                let atom = SimpleRepeatAtom::from_byte(code[pc]);
                let arg = read_u16(code, pc + 1);
                let min = read_u32(code, pc + 3) as usize;
                let max_raw = read_u32(code, pc + 7);
                pc += 11;
                let max = if max_raw == u32::MAX {
                    usize::MAX
                } else {
                    max_raw as usize
                };
                let mut count = 0usize;
                while count < max {
                    let Some((cp, next)) = wide_step_at::<UNICODE>(units, pos) else {
                        break;
                    };
                    if !match_simple_atom_cp(cp, atom, arg, classes) {
                        break;
                    }
                    pos = next;
                    count += 1;
                }
                if count < min {
                    true
                } else {
                    let extra = count - min;
                    if extra > 0 {
                        scratch.push_bt(BacktrackFrame {
                            pc: op_pc as u32,
                            pos: pos as u32,
                            undo_len: scratch.undo_stack.len() as u32,
                            aux: extra as u32,
                            kind: FrameKind::GreedyAtom,
                        })?;
                    }
                    false
                }
            }
            30 => {
                let op_pc = pc - 1;
                let atom = SimpleRepeatAtom::from_byte(code[pc]);
                let arg = read_u16(code, pc + 1);
                let min = read_u32(code, pc + 3) as usize;
                let max_raw = read_u32(code, pc + 7);
                pc += 11;
                let max = if max_raw == u32::MAX {
                    usize::MAX
                } else {
                    max_raw as usize
                };
                let mut count = 0usize;
                while count < min {
                    let Some((cp, next)) = wide_step_at::<UNICODE>(units, pos) else {
                        break;
                    };
                    if !match_simple_atom_cp(cp, atom, arg, classes) {
                        break;
                    }
                    pos = next;
                    count += 1;
                }
                if count < min {
                    true
                } else {
                    let remaining = if max == usize::MAX {
                        u32::MAX
                    } else {
                        (max - min).min(u32::MAX as usize) as u32
                    };
                    if remaining > 0 {
                        scratch.push_bt(BacktrackFrame {
                            pc: op_pc as u32,
                            pos: pos as u32,
                            undo_len: scratch.undo_stack.len() as u32,
                            aux: remaining,
                            kind: FrameKind::LazyAtom,
                        })?;
                    }
                    false
                }
            }
            31 | 32 => {
                let rel = read_i32(code, pc);
                let next_pc = pc + 4;
                let after = next_pc.wrapping_add_signed(rel as isize);
                scratch.push_bt(BacktrackFrame {
                    pc: after as u32,
                    pos: pos as u32,
                    undo_len: scratch.undo_stack.len() as u32,
                    aux: 0,
                    kind: if op == 31 {
                        FrameKind::LookaroundPos
                    } else {
                        FrameKind::LookaroundNeg
                    },
                })?;
                lookaround_depth += 1;
                pc = next_pc;
                false
            }
            _ => unreachable!("invalid regexp opcode"),
        };

        if failed {
            loop {
                poll_interrupt(stack_policy, poll_countdown)?;
                let Some(top_idx) = scratch.bt_stack.len().checked_sub(1) else {
                    return Ok(None);
                };
                let frame = scratch.bt_stack[top_idx];
                match frame.kind {
                    FrameKind::Split => {
                        scratch.bt_stack.pop();
                        scratch.unwind_undo(frame.undo_len as usize);
                        pc = frame.pc as usize;
                        pos = frame.pos as usize;
                        break;
                    }
                    FrameKind::GreedyAtom => {
                        scratch.unwind_undo(frame.undo_len as usize);
                        let (_, new_pos) = wide_step_before::<UNICODE>(units, frame.pos as usize)
                            .expect("greedy backtrack pos > 0");
                        let new_rem = frame.aux - 1;
                        let resume_pc = (frame.pc as usize) + 12;
                        if new_rem == 0 {
                            scratch.bt_stack.pop();
                        } else {
                            let f = &mut scratch.bt_stack[top_idx];
                            f.pos = new_pos as u32;
                            f.aux = new_rem;
                        }
                        pos = new_pos;
                        pc = resume_pc;
                        break;
                    }
                    FrameKind::LazyAtom => {
                        scratch.unwind_undo(frame.undo_len as usize);
                        let op_pc = frame.pc as usize;
                        let cur_pos = frame.pos as usize;
                        let atom = SimpleRepeatAtom::from_byte(code[op_pc + 1]);
                        let arg = read_u16(code, op_pc + 2);
                        if let Some((cp, new_pos)) = wide_step_at::<UNICODE>(units, cur_pos)
                            && match_simple_atom_cp(cp, atom, arg, classes)
                        {
                            let new_rem = if frame.aux == u32::MAX {
                                u32::MAX
                            } else {
                                frame.aux - 1
                            };
                            let resume_pc = op_pc + 12;
                            if new_rem == 0 {
                                scratch.bt_stack.pop();
                            } else {
                                let f = &mut scratch.bt_stack[top_idx];
                                f.pos = new_pos as u32;
                                f.aux = new_rem;
                            }
                            pos = new_pos;
                            pc = resume_pc;
                            break;
                        } else {
                            scratch.bt_stack.pop();
                        }
                    }
                    FrameKind::LookaroundPos => {
                        scratch.bt_stack.pop();
                        scratch.unwind_undo(frame.undo_len as usize);
                        lookaround_depth -= 1;
                    }
                    FrameKind::LookaroundNeg => {
                        scratch.bt_stack.pop();
                        scratch.unwind_undo(frame.undo_len as usize);
                        lookaround_depth -= 1;
                        pc = frame.pc as usize;
                        pos = frame.pos as usize;
                        break;
                    }
                }
            }
        }
    }
}
