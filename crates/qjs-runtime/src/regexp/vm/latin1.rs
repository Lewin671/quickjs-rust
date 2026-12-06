//! Monomorphized Latin-1 (`&[u8]`) bytecode interpreter for compiled RegExps.
//!
//! Operates directly on single-byte slices with zero UTF-16 decoding overhead.

use qjs_unicode::regexp_canonicalize;

use super::super::bytecode::{
    CompiledClass, CompiledRegexp, NonAsciiSet, SimpleRepeatAtom, read_i32, read_u16, read_u32,
};
use super::{BacktrackFrame, FrameKind, RegexpScratch, UNSET, poll_interrupt};
use crate::RuntimeError;
use crate::stack_policy::StackPolicy;

// ---------------------------------------------------------------------------
// Monomorphized Latin-1 (1 byte/char) hot interpreter
// ---------------------------------------------------------------------------

pub(super) fn exec_at_latin1(
    program: &CompiledRegexp,
    bytes: &[u8],
    start_pos: usize,
    scratch: &mut RegexpScratch,
    stack_policy: Option<&StackPolicy>,
    poll_countdown: &mut u16,
) -> Result<Option<usize>, RuntimeError> {
    let code = &program.code;
    let classes = &program.classes;
    let ascii_literals = &program.ascii_literals;
    let ignore_case = program.flags.ignore_case();
    let unicode = program.flags.unicode_mode();
    let len = bytes.len();

    let mut pc = 0usize;
    let mut pos = start_pos;
    let mut lookaround_depth = 0u32;

    loop {
        let op = code[pc];
        pc += 1;
        let failed = match op {
            // Match = 0
            0 => {
                if lookaround_depth == 0 {
                    return Ok(Some(pos));
                }
                lookaround_depth -= 1;
                let mut resolved_outer_fail = false;
                while let Some(frame) = scratch.pop_bt() {
                    match frame.kind() {
                        FrameKind::LookaroundPos => {
                            pos = frame.pos as usize;
                            pc = frame.pc();
                            break;
                        }
                        FrameKind::LookaroundNeg => {
                            scratch.unwind_undo(frame.undo_len as usize);
                            resolved_outer_fail = true;
                            break;
                        }
                        FrameKind::Split
                        | FrameKind::GreedyAtom
                        | FrameKind::LazyAtom
                        | FrameKind::GreedyCaptureAtom
                        | FrameKind::LazyCaptureAtom => {}
                    }
                }
                if !resolved_outer_fail {
                    continue;
                }
                true
            }
            // Jump = 1
            1 => {
                let rel = read_i32(code, pc);
                pc = (pc + 4).wrapping_add_signed(rel as isize);
                if rel < 0 {
                    poll_interrupt(stack_policy, poll_countdown)?;
                }
                false
            }
            // SplitNextFirst = 2
            2 => {
                let rel = read_i32(code, pc);
                let next_pc = pc + 4;
                let target = next_pc.wrapping_add_signed(rel as isize);
                scratch.push_bt(BacktrackFrame::new(
                    FrameKind::Split,
                    target,
                    pos,
                    scratch.undo_stack.len(),
                ))?;
                pc = next_pc;
                false
            }
            // SplitJumpFirst = 3
            3 => {
                let rel = read_i32(code, pc);
                let next_pc = pc + 4;
                let target = next_pc.wrapping_add_signed(rel as isize);
                scratch.push_bt(BacktrackFrame::new(
                    FrameKind::Split,
                    next_pc,
                    pos,
                    scratch.undo_stack.len(),
                ))?;
                pc = target;
                false
            }
            // Char8 = 4
            4 => {
                let expected = code[pc];
                pc += 1;
                if pos < len && bytes[pos] == expected {
                    pos += 1;
                    false
                } else {
                    true
                }
            }
            // Char8ICase = 5
            5 => {
                let expected_lower = code[pc];
                pc += 1;
                if pos < len && bytes[pos].to_ascii_lowercase() == expected_lower {
                    pos += 1;
                    false
                } else {
                    true
                }
            }
            // Char32 = 6
            6 => {
                let expected = read_u32(code, pc);
                pc += 4;
                if pos < len {
                    let b = u32::from(bytes[pos]);
                    let c = if ignore_case {
                        regexp_canonicalize(b, unicode)
                    } else {
                        b
                    };
                    if c == expected {
                        pos += 1;
                        false
                    } else {
                        true
                    }
                } else {
                    true
                }
            }
            // LiteralAscii = 7
            7 => {
                let off = usize::from(read_u16(code, pc));
                let l = usize::from(read_u16(code, pc + 2));
                pc += 4;
                let lit = &ascii_literals[off..off + l];
                if bytes.get(pos..pos + l) == Some(lit) {
                    pos += l;
                    false
                } else {
                    true
                }
            }
            // LiteralAsciiICase = 8
            8 => {
                let off = usize::from(read_u16(code, pc));
                let l = usize::from(read_u16(code, pc + 2));
                pc += 4;
                let lit = &ascii_literals[off..off + l];
                if let Some(slice) = bytes.get(pos..pos + l)
                    && slice
                        .iter()
                        .zip(lit.iter())
                        .all(|(&a, &b)| a.to_ascii_lowercase() == b)
                {
                    pos += l;
                    false
                } else {
                    true
                }
            }
            // Dot = 9
            9 => {
                if pos < len {
                    let b = bytes[pos];
                    if b != b'\n' && b != b'\r' {
                        pos += 1;
                        false
                    } else {
                        true
                    }
                } else {
                    true
                }
            }
            // Any = 10
            10 => {
                if pos < len {
                    pos += 1;
                    false
                } else {
                    true
                }
            }
            // Class = 11
            11 => {
                let idx = usize::from(read_u16(code, pc));
                pc += 2;
                if pos < len {
                    let b = bytes[pos];
                    let cls = &classes[idx];
                    let ok = if b < 128 {
                        ((cls.ascii_mask >> b) & 1) != 0
                    } else {
                        cls.non_ascii.contains(u32::from(b))
                    };
                    if ok {
                        pos += 1;
                        false
                    } else {
                        true
                    }
                } else {
                    true
                }
            }
            // Prev = 12
            12 => {
                if pos > 0 {
                    pos -= 1;
                    false
                } else {
                    true
                }
            }
            // LineStart = 13
            13 => pos != 0,
            // LineStartM = 14
            14 => !(pos == 0 || matches!(bytes[pos - 1], b'\n' | b'\r')),
            // LineEnd = 15
            15 => pos != len,
            // LineEndM = 16
            16 => !(pos == len || matches!(bytes[pos], b'\n' | b'\r')),
            // WordBoundary = 17
            17 => {
                let before = pos > 0 && is_word_byte_latin1(bytes[pos - 1]);
                let after = pos < len && is_word_byte_latin1(bytes[pos]);
                before == after
            }
            // NotWordBoundary = 18
            18 => {
                let before = pos > 0 && is_word_byte_latin1(bytes[pos - 1]);
                let after = pos < len && is_word_byte_latin1(bytes[pos]);
                before != after
            }
            // SaveStart = 19
            19 => {
                let slot = usize::from(read_u16(code, pc)) * 2;
                pc += 2;
                let new_val = pos as u32;
                let old = scratch.captures[slot];
                if old != new_val {
                    scratch.push_undo_capture(slot, old)?;
                    scratch.captures[slot] = new_val;
                }
                false
            }
            // SaveEnd = 20
            20 => {
                let slot = usize::from(read_u16(code, pc)) * 2 + 1;
                pc += 2;
                let new_val = pos as u32;
                let old = scratch.captures[slot];
                if old != new_val {
                    scratch.push_undo_capture(slot, old)?;
                    scratch.captures[slot] = new_val;
                }
                false
            }
            // ResetCaptures = 21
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
                            scratch.push_undo_capture(s, old_s)?;
                        }
                        scratch.captures[s] = UNSET;
                    }
                    let e = s + 1;
                    let old_e = scratch.captures[e];
                    if old_e != UNSET {
                        if log {
                            scratch.push_undo_capture(e, old_e)?;
                        }
                        scratch.captures[e] = UNSET;
                    }
                }
                false
            }
            // Backref = 22
            22 => {
                let slot = usize::from(read_u16(code, pc)) * 2;
                pc += 2;
                let cap_s = scratch.captures[slot];
                let cap_e = scratch.captures[slot + 1];
                if cap_s == UNSET || cap_e == UNSET {
                    false
                } else {
                    let cs = cap_s as usize;
                    let ce = cap_e as usize;
                    let clen = ce - cs;
                    if pos + clen > len {
                        true
                    } else if !ignore_case {
                        if bytes[pos..pos + clen] == bytes[cs..ce] {
                            pos += clen;
                            false
                        } else {
                            true
                        }
                    } else {
                        let ok = bytes[pos..pos + clen].iter().zip(bytes[cs..ce].iter()).all(
                            |(&a, &b)| {
                                a == b
                                    || regexp_canonicalize(u32::from(a), unicode)
                                        == regexp_canonicalize(u32::from(b), unicode)
                            },
                        );
                        if ok {
                            pos += clen;
                            false
                        } else {
                            true
                        }
                    }
                }
            }
            // BackrefBack = 23
            23 => {
                let slot = usize::from(read_u16(code, pc)) * 2;
                pc += 2;
                let cap_s = scratch.captures[slot];
                let cap_e = scratch.captures[slot + 1];
                if cap_s == UNSET || cap_e == UNSET {
                    false
                } else {
                    let cs = cap_s as usize;
                    let ce = cap_e as usize;
                    let clen = ce - cs;
                    if pos < clen {
                        true
                    } else {
                        let begin = pos - clen;
                        let ok = if !ignore_case {
                            bytes[begin..pos] == bytes[cs..ce]
                        } else {
                            bytes[begin..pos]
                                .iter()
                                .zip(bytes[cs..ce].iter())
                                .all(|(&a, &b)| {
                                    a == b
                                        || regexp_canonicalize(u32::from(a), unicode)
                                            == regexp_canonicalize(u32::from(b), unicode)
                                })
                        };
                        if ok {
                            pos = begin;
                            false
                        } else {
                            true
                        }
                    }
                }
            }
            // PushCounter = 24
            24 => {
                let n = read_u32(code, pc);
                pc += 4;
                scratch.reg_stack.push(n);
                scratch.push_undo_reg_push()?;
                false
            }
            // DecLoop = 25
            25 => {
                let rel = read_i32(code, pc);
                let next_pc = pc + 4;
                let top = scratch.reg_stack.last_mut().expect("reg_stack non-empty");
                let old = *top;
                let new_val = old.saturating_sub(1);
                *top = new_val;
                scratch.push_undo_reg_set(old)?;
                if new_val != 0 {
                    pc = next_pc.wrapping_add_signed(rel as isize);
                    poll_interrupt(stack_policy, poll_countdown)?;
                } else {
                    pc = next_pc;
                }
                false
            }
            // PopReg = 26
            26 => {
                let popped = scratch.reg_stack.pop().expect("reg_stack non-empty");
                scratch.push_undo_reg_pop(popped)?;
                false
            }
            // PushPos = 27
            27 => {
                scratch.reg_stack.push(pos as u32);
                scratch.push_undo_reg_push()?;
                false
            }
            // CheckAdvance = 28
            28 => {
                let saved = scratch.reg_stack.pop().expect("reg_stack non-empty");
                scratch.push_undo_reg_pop(saved)?;
                saved == pos as u32
            }
            // RepeatAtomGreedy = 29
            29 => {
                let op_pc = pc - 1;
                let atom = SimpleRepeatAtom::from_byte(code[pc]);
                let arg = read_u16(code, pc + 1);
                let min = read_u32(code, pc + 3) as usize;
                let max_raw = read_u32(code, pc + 7);
                pc += 11;
                let max = if max_raw == u32::MAX {
                    len - pos
                } else {
                    (max_raw as usize).min(len - pos)
                };
                if max < min {
                    true
                } else {
                    let matched = scan_simple_atom_latin1(bytes, pos, max, atom, arg, classes);
                    if matched < min {
                        true
                    } else {
                        pos += matched;
                        let extra = matched - min;
                        if extra > 0 {
                            scratch.push_bt_atom(
                                BacktrackFrame::new(
                                    FrameKind::GreedyAtom,
                                    op_pc,
                                    pos,
                                    scratch.undo_stack.len(),
                                ),
                                extra as u32,
                            )?;
                        }
                        false
                    }
                }
            }
            // RepeatAtomLazy = 30
            30 => {
                let op_pc = pc - 1;
                let atom = SimpleRepeatAtom::from_byte(code[pc]);
                let arg = read_u16(code, pc + 1);
                let min = read_u32(code, pc + 3) as usize;
                let max_raw = read_u32(code, pc + 7);
                pc += 11;
                let max = if max_raw == u32::MAX {
                    len - pos
                } else {
                    (max_raw as usize).min(len - pos)
                };
                if max < min {
                    true
                } else {
                    let matched = if min == 0 {
                        0
                    } else {
                        scan_simple_atom_latin1(bytes, pos, min, atom, arg, classes)
                    };
                    if matched < min {
                        true
                    } else {
                        pos += matched;
                        let remaining = max - min;
                        if remaining > 0 {
                            scratch.push_bt_atom(
                                BacktrackFrame::new(
                                    FrameKind::LazyAtom,
                                    op_pc,
                                    pos,
                                    scratch.undo_stack.len(),
                                ),
                                remaining as u32,
                            )?;
                        }
                        false
                    }
                }
            }
            // LookaheadPos = 31 | LookaheadNeg = 32
            31 | 32 => {
                let rel = read_i32(code, pc);
                let next_pc = pc + 4;
                let after = next_pc.wrapping_add_signed(rel as isize);
                scratch.push_bt(BacktrackFrame::new(
                    if op == 31 {
                        FrameKind::LookaroundPos
                    } else {
                        FrameKind::LookaroundNeg
                    },
                    after,
                    pos,
                    scratch.undo_stack.len(),
                ))?;
                lookaround_depth += 1;
                pc = next_pc;
                false
            }
            // Class32 = 33
            33 => {
                let idx = read_u32(code, pc) as usize;
                pc += 4;
                if pos < len {
                    let b = bytes[pos];
                    let cls = &classes[idx];
                    let matched = if b < 128 {
                        ((cls.ascii_mask >> b) & 1) != 0
                    } else {
                        cls.non_ascii.contains(u32::from(b))
                    };
                    if matched {
                        pos += 1;
                        false
                    } else {
                        true
                    }
                } else {
                    true
                }
            }
            // RepeatHeadGreedy = 34 | RepeatHeadLazy = 35
            34 | 35 => {
                let min = read_u32(code, pc);
                let max = read_u32(code, pc + 4);
                let rel = read_i32(code, pc + 8);
                let next_pc = pc + 12;
                let after = next_pc.wrapping_add_signed(rel as isize);
                let r = *scratch.reg_stack.last().expect("reg_stack non-empty");
                if r < min {
                    pc = next_pc;
                } else if max != u32::MAX && r >= max {
                    pc = after;
                } else if op == 34 {
                    scratch.push_bt(BacktrackFrame::new(
                        FrameKind::Split,
                        after,
                        pos,
                        scratch.undo_stack.len(),
                    ))?;
                    pc = next_pc;
                } else {
                    scratch.push_bt(BacktrackFrame::new(
                        FrameKind::Split,
                        next_pc,
                        pos,
                        scratch.undo_stack.len(),
                    ))?;
                    pc = after;
                }
                false
            }
            // RepeatInc = 36
            36 => {
                let min = read_u32(code, pc);
                let max = read_u32(code, pc + 4);
                let rel = read_i32(code, pc + 8);
                let next_pc = pc + 12;
                let top = scratch.reg_stack.last_mut().expect("reg_stack non-empty");
                let old = *top;
                if max != u32::MAX || old < min {
                    *top = old + 1;
                    scratch.push_undo_reg_set(old)?;
                }
                pc = next_pc.wrapping_add_signed(rel as isize);
                poll_interrupt(stack_policy, poll_countdown)?;
                false
            }
            // CheckAdvanceMin = 37
            37 => {
                let min = read_u32(code, pc);
                pc += 4;
                let saved = scratch.reg_stack.pop().expect("reg_stack non-empty");
                scratch.push_undo_reg_pop(saved)?;
                let r = *scratch.reg_stack.last().expect("reg_stack non-empty");
                r >= min && saved == pos as u32
            }
            // RepeatCaptureAtomGreedy = 38
            38 => {
                let op_pc = pc - 1;
                let group = usize::from(read_u16(code, pc));
                let atom = SimpleRepeatAtom::from_byte(code[pc + 2]);
                let arg = read_u16(code, pc + 3);
                let min = read_u32(code, pc + 5) as usize;
                let max_raw = read_u32(code, pc + 9);
                pc += 13;
                let max = if max_raw == u32::MAX {
                    len - pos
                } else {
                    (max_raw as usize).min(len - pos)
                };
                if max < min {
                    true
                } else {
                    let matched = scan_simple_atom_latin1(bytes, pos, max, atom, arg, classes);
                    if matched < min {
                        true
                    } else {
                        pos += matched;
                        let extra = matched - min;
                        let undo_before = scratch.undo_stack.len();
                        if extra > 0 {
                            scratch.push_bt_atom(
                                BacktrackFrame::new(
                                    FrameKind::GreedyCaptureAtom,
                                    op_pc,
                                    pos,
                                    undo_before,
                                ),
                                extra as u32,
                            )?;
                        }
                        if matched > 0 {
                            let s = group * 2;
                            let old_s = scratch.captures[s];
                            let old_e = scratch.captures[s + 1];
                            let new_s = (pos - 1) as u32;
                            let new_e = pos as u32;
                            if old_s != new_s {
                                scratch.push_undo_capture(s, old_s)?;
                                scratch.captures[s] = new_s;
                            }
                            if old_e != new_e {
                                scratch.push_undo_capture(s + 1, old_e)?;
                                scratch.captures[s + 1] = new_e;
                            }
                        }
                        false
                    }
                }
            }
            // RepeatCaptureAtomLazy = 39
            39 => {
                let op_pc = pc - 1;
                let group = usize::from(read_u16(code, pc));
                let atom = SimpleRepeatAtom::from_byte(code[pc + 2]);
                let arg = read_u16(code, pc + 3);
                let min = read_u32(code, pc + 5) as usize;
                let max_raw = read_u32(code, pc + 9);
                pc += 13;
                let max = if max_raw == u32::MAX {
                    len - pos
                } else {
                    (max_raw as usize).min(len - pos)
                };
                if max < min {
                    true
                } else {
                    let matched = if min == 0 {
                        0
                    } else {
                        scan_simple_atom_latin1(bytes, pos, min, atom, arg, classes)
                    };
                    if matched < min {
                        true
                    } else {
                        pos += matched;
                        if matched > 0 {
                            let s = group * 2;
                            let old_s = scratch.captures[s];
                            let old_e = scratch.captures[s + 1];
                            let new_s = (pos - 1) as u32;
                            let new_e = pos as u32;
                            if old_s != new_s {
                                scratch.push_undo_capture(s, old_s)?;
                                scratch.captures[s] = new_s;
                            }
                            if old_e != new_e {
                                scratch.push_undo_capture(s + 1, old_e)?;
                                scratch.captures[s + 1] = new_e;
                            }
                        }
                        let remaining = max - min;
                        if remaining > 0 {
                            scratch.push_bt_atom(
                                BacktrackFrame::new(
                                    FrameKind::LazyCaptureAtom,
                                    op_pc,
                                    pos,
                                    scratch.undo_stack.len(),
                                ),
                                remaining as u32,
                            )?;
                        }
                        false
                    }
                }
            }
            _ => unreachable!("invalid regexp opcode"),
        };

        if failed {
            // Backtrack loop
            loop {
                poll_interrupt(stack_policy, poll_countdown)?;
                let Some(top_idx) = scratch.bt_stack.len().checked_sub(1) else {
                    return Ok(None);
                };
                let frame = scratch.bt_stack[top_idx];
                match frame.kind() {
                    FrameKind::Split => {
                        scratch.pop_bt();
                        scratch.unwind_undo(frame.undo_len as usize);
                        pc = frame.pc();
                        pos = frame.pos as usize;
                        break;
                    }
                    FrameKind::GreedyAtom => {
                        scratch.unwind_undo(frame.undo_len as usize);
                        let new_pos = (frame.pos as usize) - 1;
                        let new_rem = scratch.top_atom_aux() - 1;
                        let resume_pc = frame.pc() + 12;
                        if new_rem == 0 {
                            scratch.pop_bt();
                        } else {
                            scratch.bt_stack[top_idx].pos = new_pos as u32;
                            scratch.set_top_atom_aux(new_rem);
                        }
                        pos = new_pos;
                        pc = resume_pc;
                        break;
                    }
                    FrameKind::LazyAtom => {
                        scratch.unwind_undo(frame.undo_len as usize);
                        let op_pc = frame.pc();
                        let cur_pos = frame.pos as usize;
                        let atom = SimpleRepeatAtom::from_byte(code[op_pc + 1]);
                        let arg = read_u16(code, op_pc + 2);
                        if cur_pos < len
                            && match_simple_atom_byte_latin1(bytes[cur_pos], atom, arg, classes)
                        {
                            let new_pos = cur_pos + 1;
                            let new_rem = scratch.top_atom_aux() - 1;
                            let resume_pc = op_pc + 12;
                            if new_rem == 0 {
                                scratch.pop_bt();
                            } else {
                                scratch.bt_stack[top_idx].pos = new_pos as u32;
                                scratch.set_top_atom_aux(new_rem);
                            }
                            pos = new_pos;
                            pc = resume_pc;
                            break;
                        } else {
                            scratch.pop_bt();
                        }
                    }
                    FrameKind::GreedyCaptureAtom => {
                        scratch.unwind_undo(frame.undo_len as usize);
                        let op_pc = frame.pc();
                        let new_pos = (frame.pos as usize) - 1;
                        let new_rem = scratch.top_atom_aux() - 1;
                        let group = usize::from(read_u16(code, op_pc + 1));
                        let min = read_u32(code, op_pc + 6);
                        let new_count = min + new_rem;
                        let resume_pc = op_pc + 14;
                        if new_rem == 0 {
                            scratch.pop_bt();
                        } else {
                            scratch.bt_stack[top_idx].pos = new_pos as u32;
                            scratch.set_top_atom_aux(new_rem);
                        }
                        if new_count > 0 {
                            let s = group * 2;
                            let old_s = scratch.captures[s];
                            let old_e = scratch.captures[s + 1];
                            let new_s = (new_pos - 1) as u32;
                            let new_e = new_pos as u32;
                            if old_s != new_s {
                                scratch.push_undo_capture(s, old_s)?;
                                scratch.captures[s] = new_s;
                            }
                            if old_e != new_e {
                                scratch.push_undo_capture(s + 1, old_e)?;
                                scratch.captures[s + 1] = new_e;
                            }
                        }
                        pos = new_pos;
                        pc = resume_pc;
                        break;
                    }
                    FrameKind::LazyCaptureAtom => {
                        scratch.unwind_undo(frame.undo_len as usize);
                        let op_pc = frame.pc();
                        let cur_pos = frame.pos as usize;
                        let group = usize::from(read_u16(code, op_pc + 1));
                        let atom = SimpleRepeatAtom::from_byte(code[op_pc + 3]);
                        let arg = read_u16(code, op_pc + 4);
                        if cur_pos < len
                            && match_simple_atom_byte_latin1(bytes[cur_pos], atom, arg, classes)
                        {
                            let new_pos = cur_pos + 1;
                            let new_rem = scratch.top_atom_aux() - 1;
                            let resume_pc = op_pc + 14;
                            if new_rem == 0 {
                                scratch.pop_bt();
                            } else {
                                scratch.bt_stack[top_idx].pos = new_pos as u32;
                                scratch.set_top_atom_aux(new_rem);
                            }
                            let s = group * 2;
                            let old_s = scratch.captures[s];
                            let old_e = scratch.captures[s + 1];
                            let new_s = cur_pos as u32;
                            let new_e = new_pos as u32;
                            if old_s != new_s {
                                scratch.push_undo_capture(s, old_s)?;
                                scratch.captures[s] = new_s;
                            }
                            if old_e != new_e {
                                scratch.push_undo_capture(s + 1, old_e)?;
                                scratch.captures[s + 1] = new_e;
                            }
                            pos = new_pos;
                            pc = resume_pc;
                            break;
                        } else {
                            scratch.pop_bt();
                        }
                    }
                    FrameKind::LookaroundPos => {
                        scratch.pop_bt();
                        scratch.unwind_undo(frame.undo_len as usize);
                        lookaround_depth -= 1;
                        // Positive lookaround failed -> continue backtracking outer!
                    }
                    FrameKind::LookaroundNeg => {
                        scratch.pop_bt();
                        scratch.unwind_undo(frame.undo_len as usize);
                        lookaround_depth -= 1;
                        // Negative lookaround body failed -> lookaround SUCCEEDS!
                        pc = frame.pc();
                        pos = frame.pos as usize;
                        break;
                    }
                }
            }
        }
    }
}

#[inline(always)]
fn is_word_byte_latin1(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

#[inline(always)]
fn match_simple_atom_byte_latin1(
    b: u8,
    atom: SimpleRepeatAtom,
    arg: u16,
    classes: &[CompiledClass],
) -> bool {
    match atom {
        SimpleRepeatAtom::Char8 => b == arg as u8,
        SimpleRepeatAtom::Char8ICase => b.to_ascii_lowercase() == arg as u8,
        SimpleRepeatAtom::Dot => b != b'\n' && b != b'\r',
        SimpleRepeatAtom::Any => true,
        SimpleRepeatAtom::Class => {
            let cls = &classes[usize::from(arg)];
            if b < 128 {
                ((cls.ascii_mask >> b) & 1) != 0
            } else {
                cls.non_ascii.contains(u32::from(b))
            }
        }
    }
}

#[inline]
fn scan_simple_atom_latin1(
    bytes: &[u8],
    start: usize,
    max: usize,
    atom: SimpleRepeatAtom,
    arg: u16,
    classes: &[CompiledClass],
) -> usize {
    let slice = &bytes[start..start + max];
    match atom {
        SimpleRepeatAtom::Any => max,
        SimpleRepeatAtom::Dot => {
            let mut n = 0;
            while n < max {
                let b = slice[n];
                if b == b'\n' || b == b'\r' {
                    break;
                }
                n += 1;
            }
            n
        }
        SimpleRepeatAtom::Char8 => {
            let needle = arg as u8;
            let mut n = 0;
            while n < max && slice[n] == needle {
                n += 1;
            }
            n
        }
        SimpleRepeatAtom::Char8ICase => {
            let needle = arg as u8;
            let mut n = 0;
            while n < max && slice[n].to_ascii_lowercase() == needle {
                n += 1;
            }
            n
        }
        SimpleRepeatAtom::Class => {
            let cls = &classes[usize::from(arg)];
            let mask = cls.ascii_mask;
            match &cls.non_ascii {
                NonAsciiSet::Empty => {
                    let mut n = 0;
                    while n < max {
                        let b = slice[n];
                        if b >= 128 || ((mask >> b) & 1) == 0 {
                            break;
                        }
                        n += 1;
                    }
                    n
                }
                NonAsciiSet::All => {
                    let mut n = 0;
                    while n < max {
                        let b = slice[n];
                        if b < 128 && ((mask >> b) & 1) == 0 {
                            break;
                        }
                        n += 1;
                    }
                    n
                }
                _ => {
                    let mut n = 0;
                    while n < max {
                        let b = slice[n];
                        let ok = if b < 128 {
                            ((mask >> b) & 1) != 0
                        } else {
                            cls.non_ascii.contains(u32::from(b))
                        };
                        if !ok {
                            break;
                        }
                        n += 1;
                    }
                    n
                }
            }
        }
    }
}
