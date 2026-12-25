//! Generic RegExp bytecode interpreter (`exec_at`) parameterized over a
//! zero-cost [`RegexpInput`] trait, plus the hot Latin-1 (`&[u8]`)
//! specialization.
//!
//! Cold / input-independent operations (lookaround resolution, capture reset,
//! capture-pair recording, undo unwinding, and backreferences) are outlined
//! behind `#[inline(never)]` helpers so they are not duplicated across input
//! instantiations or bloated into the hot dispatch loop.

use qjs_unicode::regexp_canonicalize;

use super::super::bytecode::{
    CompiledClass, CompiledRegexp, NonAsciiSet, SimpleRepeatAtom, is_line_terminator, is_word_char,
    read_i32, read_u16, read_u32,
};
use super::{BacktrackFrame, FrameKind, RegexpScratch, UNSET, poll_interrupt};
use crate::RuntimeError;
use crate::stack_policy::StackPolicy;

// ---------------------------------------------------------------------------
// Zero-cost input abstraction
// ---------------------------------------------------------------------------

pub(super) trait RegexpInput: Copy {
    fn len(self) -> usize;
    fn step_at(self, pos: usize) -> Option<(u32, usize)>;
    fn step_before(self, pos: usize) -> Option<(u32, usize)>;
    /// Steps back one matched character from `pos > 0` without reading or bounds-checking
    /// the byte on Latin-1 inputs.
    fn step_back_pos(self, pos: usize) -> usize;
    fn match_char8(self, pos: usize, expected: u8) -> Option<usize>;
    fn match_char8_icase(self, pos: usize, expected_lower: u8) -> Option<usize>;
    fn match_literal_ascii(self, pos: usize, lit: &[u8], icase: bool) -> Option<usize>;
    fn match_backref(
        self,
        pos: usize,
        cap_s: usize,
        cap_e: usize,
        ignore_case: bool,
        unicode: bool,
        backward: bool,
    ) -> Option<usize>;
    /// Scans an atom run (greedy if `greedy`, lazy otherwise), requiring at
    /// least `min` matches out of `max_raw` (`u32::MAX` = unbounded). Returns
    /// `(new_pos, last_atom_start, count, bt_aux)`.
    #[allow(clippy::too_many_arguments)]
    fn scan_atom(
        self,
        pos: usize,
        min: usize,
        max_raw: u32,
        greedy: bool,
        atom: SimpleRepeatAtom,
        arg: u16,
        classes: &[CompiledClass],
    ) -> Option<(usize, usize, usize, u32)>;
    fn dec_lazy_rem(rem: u32) -> u32;
}

#[inline(always)]
pub(super) fn match_simple_atom_cp(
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

// ---------------------------------------------------------------------------
// Shared outlined cold helpers (non-generic — emitted once in `.text`)
// ---------------------------------------------------------------------------

enum LookaroundResolve {
    Resume { pc: usize, pos: usize },
    OuterFail,
}

#[cold]
#[inline(never)]
fn resolve_lookaround_match(scratch: &mut RegexpScratch) -> LookaroundResolve {
    while let Some(frame) = scratch.pop_bt() {
        match frame.kind() {
            FrameKind::LookaroundPos => {
                return LookaroundResolve::Resume {
                    pc: frame.pc(),
                    pos: frame.pos as usize,
                };
            }
            FrameKind::LookaroundNeg => {
                scratch.unwind_undo(frame.undo_len as usize);
                return LookaroundResolve::OuterFail;
            }
            FrameKind::Split
            | FrameKind::GreedyAtom
            | FrameKind::LazyAtom
            | FrameKind::GreedyCaptureAtom
            | FrameKind::LazyCaptureAtom => {}
        }
    }
    unreachable!("lookaround_depth > 0 requires matching lookaround frame")
}

#[cold]
#[inline(never)]
fn unwind_undo_cold(scratch: &mut RegexpScratch, target_len: usize) {
    scratch.unwind_undo(target_len);
}

#[cold]
#[inline(never)]
fn reset_captures(
    scratch: &mut RegexpScratch,
    first: usize,
    last: usize,
) -> Result<(), RuntimeError> {
    let log = !scratch.bt_stack.is_empty();
    for group in first..=last {
        for slot in [group * 2, group * 2 + 1] {
            let old = scratch.captures[slot];
            if old != UNSET {
                if log {
                    scratch.push_undo_capture(slot, old)?;
                }
                scratch.captures[slot] = UNSET;
            }
        }
    }
    Ok(())
}

#[inline]
fn record_capture_pair(
    scratch: &mut RegexpScratch,
    group: usize,
    new_s: u32,
    new_e: u32,
) -> Result<(), RuntimeError> {
    let s = group * 2;
    let old_s = scratch.captures[s];
    let old_e = scratch.captures[s + 1];
    if old_s != new_s {
        scratch.push_undo_capture(s, old_s)?;
        scratch.captures[s] = new_s;
    }
    if old_e != new_e {
        scratch.push_undo_capture(s + 1, old_e)?;
        scratch.captures[s + 1] = new_e;
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Unified bytecode dispatch loop
// ---------------------------------------------------------------------------

#[inline(always)]
pub(super) fn exec_at<I: RegexpInput>(
    program: &CompiledRegexp,
    input: I,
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
    let len = input.len();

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
                match resolve_lookaround_match(scratch) {
                    LookaroundResolve::Resume {
                        pc: next_pc,
                        pos: next_pos,
                    } => {
                        pc = next_pc;
                        pos = next_pos;
                        continue;
                    }
                    LookaroundResolve::OuterFail => true,
                }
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
                match input.match_char8(pos, expected) {
                    Some(next) => {
                        pos = next;
                        false
                    }
                    None => true,
                }
            }
            // Char8ICase = 5
            5 => {
                let expected_lower = code[pc];
                pc += 1;
                match input.match_char8_icase(pos, expected_lower) {
                    Some(next) => {
                        pos = next;
                        false
                    }
                    None => true,
                }
            }
            // Char32 = 6
            6 => {
                let expected = read_u32(code, pc);
                pc += 4;
                if let Some((cp, next)) = input.step_at(pos)
                    && (if ignore_case {
                        regexp_canonicalize(cp, unicode)
                    } else {
                        cp
                    }) == expected
                {
                    pos = next;
                    false
                } else {
                    true
                }
            }
            // LiteralAscii = 7
            7 => {
                let packed = read_u32(code, pc);
                let off = (packed & 0xFFFF) as usize;
                let l = (packed >> 16) as usize;
                pc += 4;
                match input.match_literal_ascii(pos, &ascii_literals[off..off + l], false) {
                    Some(next) => {
                        pos = next;
                        false
                    }
                    None => true,
                }
            }
            // LiteralAsciiICase = 8
            8 => {
                let packed = read_u32(code, pc);
                let off = (packed & 0xFFFF) as usize;
                let l = (packed >> 16) as usize;
                pc += 4;
                match input.match_literal_ascii(pos, &ascii_literals[off..off + l], true) {
                    Some(next) => {
                        pos = next;
                        false
                    }
                    None => true,
                }
            }
            // Dot = 9
            9 => {
                if let Some((cp, next)) = input.step_at(pos)
                    && !is_line_terminator(cp)
                {
                    pos = next;
                    false
                } else {
                    true
                }
            }
            // Any = 10
            10 => match input.step_at(pos) {
                Some((_, next)) => {
                    pos = next;
                    false
                }
                None => true,
            },
            // Class = 11
            11 => {
                let idx = usize::from(read_u16(code, pc));
                pc += 2;
                if let Some((cp, next)) = input.step_at(pos)
                    && classes[idx].matches(cp)
                {
                    pos = next;
                    false
                } else {
                    true
                }
            }
            // Class32 = 33
            33 => {
                let idx = read_u32(code, pc) as usize;
                pc += 4;
                if let Some((cp, next)) = input.step_at(pos)
                    && classes[idx].matches(cp)
                {
                    pos = next;
                    false
                } else {
                    true
                }
            }
            // Prev = 12
            12 => match input.step_before(pos) {
                Some((_, prev)) => {
                    pos = prev;
                    false
                }
                None => true,
            },
            // LineStart = 13
            13 => pos != 0,
            // LineStartM = 14
            14 => !input
                .step_before(pos)
                .is_none_or(|(cp, _)| is_line_terminator(cp)),
            // LineEnd = 15
            15 => pos != len,
            // LineEndM = 16
            16 => !input
                .step_at(pos)
                .is_none_or(|(cp, _)| is_line_terminator(cp)),
            // WordBoundary = 17 | NotWordBoundary = 18
            17 | 18 => {
                let before = input
                    .step_before(pos)
                    .is_some_and(|(cp, _)| is_word_char(cp, ignore_case, unicode));
                let after = input
                    .step_at(pos)
                    .is_some_and(|(cp, _)| is_word_char(cp, ignore_case, unicode));
                (before != after) == (op == 18)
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
                let packed = read_u32(code, pc);
                let first = (packed & 0xFFFF) as usize;
                let last = (packed >> 16) as usize;
                pc += 4;
                reset_captures(scratch, first, last)?;
                false
            }
            // Backref = 22 | BackrefBack = 23
            22 | 23 => {
                let slot = usize::from(read_u16(code, pc)) * 2;
                pc += 2;
                let cap_s = scratch.captures[slot];
                let cap_e = scratch.captures[slot + 1];
                if cap_s == UNSET || cap_e == UNSET {
                    false
                } else if let Some(next) = input.match_backref(
                    pos,
                    cap_s as usize,
                    cap_e as usize,
                    ignore_case,
                    unicode,
                    op == 23,
                ) {
                    pos = next;
                    false
                } else {
                    true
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
                if let Some((new_pos, _, _, extra)) =
                    input.scan_atom(pos, min, max_raw, true, atom, arg, classes)
                {
                    pos = new_pos;
                    if extra > 0 {
                        scratch.push_bt_atom(
                            BacktrackFrame::new(
                                FrameKind::GreedyAtom,
                                op_pc,
                                pos,
                                scratch.undo_stack.len(),
                            ),
                            extra,
                        )?;
                    }
                    false
                } else {
                    true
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
                if let Some((new_pos, _, _, remaining)) =
                    input.scan_atom(pos, min, max_raw, false, atom, arg, classes)
                {
                    pos = new_pos;
                    if remaining > 0 {
                        scratch.push_bt_atom(
                            BacktrackFrame::new(
                                FrameKind::LazyAtom,
                                op_pc,
                                pos,
                                scratch.undo_stack.len(),
                            ),
                            remaining,
                        )?;
                    }
                    false
                } else {
                    true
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
                } else {
                    let (push_pc, go_pc) = if op == 34 {
                        (after, next_pc)
                    } else {
                        (next_pc, after)
                    };
                    scratch.push_bt(BacktrackFrame::new(
                        FrameKind::Split,
                        push_pc,
                        pos,
                        scratch.undo_stack.len(),
                    ))?;
                    pc = go_pc;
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
            // RepeatCaptureAtomGreedy = 38 | RepeatCaptureAtomLazy = 39
            38 | 39 => {
                let greedy = op == 38;
                let op_pc = pc - 1;
                let group = usize::from(read_u16(code, pc));
                let atom = SimpleRepeatAtom::from_byte(code[pc + 2]);
                let arg = read_u16(code, pc + 3);
                let min = read_u32(code, pc + 5) as usize;
                let max_raw = read_u32(code, pc + 9);
                pc += 13;
                if let Some((new_pos, last_start, count, aux)) =
                    input.scan_atom(pos, min, max_raw, greedy, atom, arg, classes)
                {
                    pos = new_pos;
                    if greedy {
                        let undo_before = scratch.undo_stack.len();
                        if aux > 0 {
                            scratch.push_bt_atom(
                                BacktrackFrame::new(
                                    FrameKind::GreedyCaptureAtom,
                                    op_pc,
                                    pos,
                                    undo_before,
                                ),
                                aux,
                            )?;
                        }
                        if count > 0 {
                            record_capture_pair(scratch, group, last_start as u32, pos as u32)?;
                        }
                    } else {
                        if count > 0 {
                            record_capture_pair(scratch, group, last_start as u32, pos as u32)?;
                        }
                        if aux > 0 {
                            scratch.push_bt_atom(
                                BacktrackFrame::new(
                                    FrameKind::LazyCaptureAtom,
                                    op_pc,
                                    pos,
                                    scratch.undo_stack.len(),
                                ),
                                aux,
                            )?;
                        }
                    }
                    false
                } else {
                    true
                }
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
                // Fast path for Split (the dominant backtrack frame kind): pop
                // directly without `has_atom_aux` check and BEFORE `unwind_undo`
                // so LLVM keeps `bt_stack.len = top_idx` as a single store.
                if frame.kind() == FrameKind::Split {
                    scratch.bt_stack.truncate(top_idx);
                    scratch.unwind_undo(frame.undo_len as usize);
                    pc = frame.pc();
                    pos = frame.pos as usize;
                    break;
                }
                match frame.kind() {
                    FrameKind::Split => unreachable!(),
                    FrameKind::GreedyAtom => {
                        let new_pos = input.step_back_pos(frame.pos as usize);
                        let new_rem = scratch.top_atom_aux() - 1;
                        if new_rem == 0 {
                            scratch.bt_stack.truncate(top_idx);
                            scratch.atom_aux.pop();
                        } else {
                            scratch.bt_stack[top_idx].pos = new_pos as u32;
                            scratch.set_top_atom_aux(new_rem);
                        }
                        if scratch.undo_stack.len() > frame.undo_len as usize {
                            unwind_undo_cold(scratch, frame.undo_len as usize);
                        }
                        pos = new_pos;
                        pc = frame.pc() + 12;
                        break;
                    }
                    FrameKind::GreedyCaptureAtom => {
                        let op_pc = frame.pc();
                        let new_pos = input.step_back_pos(frame.pos as usize);
                        let new_rem = scratch.top_atom_aux() - 1;
                        if new_rem == 0 {
                            scratch.bt_stack.truncate(top_idx);
                            scratch.atom_aux.pop();
                        } else {
                            scratch.bt_stack[top_idx].pos = new_pos as u32;
                            scratch.set_top_atom_aux(new_rem);
                        }
                        if scratch.undo_stack.len() > frame.undo_len as usize {
                            unwind_undo_cold(scratch, frame.undo_len as usize);
                        }
                        let group = usize::from(read_u16(code, op_pc + 1));
                        let min = read_u32(code, op_pc + 6);
                        if min + new_rem > 0 {
                            let cap_start = input.step_back_pos(new_pos);
                            record_capture_pair(scratch, group, cap_start as u32, new_pos as u32)?;
                        }
                        pos = new_pos;
                        pc = op_pc + 14;
                        break;
                    }
                    FrameKind::LazyAtom => {
                        let op_pc = frame.pc();
                        let cur_pos = frame.pos as usize;
                        let atom = SimpleRepeatAtom::from_byte(code[op_pc + 1]);
                        let arg = read_u16(code, op_pc + 2);
                        if let Some((cp, new_pos)) = input.step_at(cur_pos)
                            && match_simple_atom_cp(cp, atom, arg, classes)
                        {
                            let new_rem = I::dec_lazy_rem(scratch.top_atom_aux());
                            if new_rem == 0 {
                                scratch.bt_stack.truncate(top_idx);
                                scratch.atom_aux.pop();
                            } else {
                                scratch.bt_stack[top_idx].pos = new_pos as u32;
                                scratch.set_top_atom_aux(new_rem);
                            }
                            if scratch.undo_stack.len() > frame.undo_len as usize {
                                unwind_undo_cold(scratch, frame.undo_len as usize);
                            }
                            pos = new_pos;
                            pc = op_pc + 12;
                            break;
                        } else {
                            scratch.bt_stack.truncate(top_idx);
                            scratch.atom_aux.pop();
                            if scratch.undo_stack.len() > frame.undo_len as usize {
                                unwind_undo_cold(scratch, frame.undo_len as usize);
                            }
                        }
                    }
                    FrameKind::LazyCaptureAtom => {
                        let op_pc = frame.pc();
                        let cur_pos = frame.pos as usize;
                        let group = usize::from(read_u16(code, op_pc + 1));
                        let atom = SimpleRepeatAtom::from_byte(code[op_pc + 3]);
                        let arg = read_u16(code, op_pc + 4);
                        if let Some((cp, new_pos)) = input.step_at(cur_pos)
                            && match_simple_atom_cp(cp, atom, arg, classes)
                        {
                            let new_rem = I::dec_lazy_rem(scratch.top_atom_aux());
                            if new_rem == 0 {
                                scratch.bt_stack.truncate(top_idx);
                                scratch.atom_aux.pop();
                            } else {
                                scratch.bt_stack[top_idx].pos = new_pos as u32;
                                scratch.set_top_atom_aux(new_rem);
                            }
                            if scratch.undo_stack.len() > frame.undo_len as usize {
                                unwind_undo_cold(scratch, frame.undo_len as usize);
                            }
                            record_capture_pair(scratch, group, cur_pos as u32, new_pos as u32)?;
                            pos = new_pos;
                            pc = op_pc + 14;
                            break;
                        } else {
                            scratch.bt_stack.truncate(top_idx);
                            scratch.atom_aux.pop();
                            if scratch.undo_stack.len() > frame.undo_len as usize {
                                unwind_undo_cold(scratch, frame.undo_len as usize);
                            }
                        }
                    }
                    FrameKind::LookaroundPos => {
                        scratch.bt_stack.truncate(top_idx);
                        if scratch.undo_stack.len() > frame.undo_len as usize {
                            unwind_undo_cold(scratch, frame.undo_len as usize);
                        }
                        lookaround_depth -= 1;
                    }
                    FrameKind::LookaroundNeg => {
                        scratch.bt_stack.truncate(top_idx);
                        if scratch.undo_stack.len() > frame.undo_len as usize {
                            unwind_undo_cold(scratch, frame.undo_len as usize);
                        }
                        lookaround_depth -= 1;
                        pc = frame.pc();
                        pos = frame.pos as usize;
                        break;
                    }
                }
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Monomorphized Latin-1 (1 byte/char) hot interpreter
// ---------------------------------------------------------------------------

#[derive(Clone, Copy)]
struct Latin1Input<'a>(&'a [u8]);

impl RegexpInput for Latin1Input<'_> {
    #[inline(always)]
    fn len(self) -> usize {
        self.0.len()
    }

    #[inline(always)]
    fn step_at(self, pos: usize) -> Option<(u32, usize)> {
        self.0.get(pos).map(|&b| (u32::from(b), pos + 1))
    }

    #[inline(always)]
    fn step_before(self, pos: usize) -> Option<(u32, usize)> {
        let prev = pos.checked_sub(1)?;
        Some((u32::from(self.0[prev]), prev))
    }

    #[inline(always)]
    fn step_back_pos(self, pos: usize) -> usize {
        pos - 1
    }

    #[inline(always)]
    fn match_char8(self, pos: usize, expected: u8) -> Option<usize> {
        (pos < self.0.len() && self.0[pos] == expected).then_some(pos + 1)
    }

    #[inline(always)]
    fn match_char8_icase(self, pos: usize, expected_lower: u8) -> Option<usize> {
        (pos < self.0.len() && self.0[pos].to_ascii_lowercase() == expected_lower)
            .then_some(pos + 1)
    }

    #[inline(always)]
    fn match_literal_ascii(self, pos: usize, lit: &[u8], icase: bool) -> Option<usize> {
        let slice = self.0.get(pos..pos + lit.len())?;
        let ok = if icase {
            slice
                .iter()
                .zip(lit.iter())
                .all(|(&a, &b)| a.to_ascii_lowercase() == b)
        } else {
            slice == lit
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
        unicode: bool,
        backward: bool,
    ) -> Option<usize> {
        let clen = cap_e - cap_s;
        let (target, next_pos) = if backward {
            let begin = pos.checked_sub(clen)?;
            (&self.0[begin..pos], begin)
        } else {
            if pos + clen > self.0.len() {
                return None;
            }
            (&self.0[pos..pos + clen], pos + clen)
        };
        let cap = &self.0[cap_s..cap_e];
        let ok = if !ignore_case {
            target == cap
        } else {
            target.iter().zip(cap.iter()).all(|(&a, &b)| {
                a == b
                    || regexp_canonicalize(u32::from(a), unicode)
                        == regexp_canonicalize(u32::from(b), unicode)
            })
        };
        ok.then_some(next_pos)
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
        let avail = self.0.len() - pos;
        let max = if max_raw == u32::MAX {
            avail
        } else {
            (max_raw as usize).min(avail)
        };
        if max < min {
            return None;
        }
        let limit = if greedy { max } else { min };
        let matched = if limit == 0 {
            0
        } else {
            scan_simple_atom_latin1(self.0, pos, limit, atom, arg, classes)
        };
        if matched < min {
            return None;
        }
        let new_pos = pos + matched;
        let aux = if greedy { matched - min } else { max - min } as u32;
        Some((new_pos, new_pos.wrapping_sub(1), matched, aux))
    }

    #[inline(always)]
    fn dec_lazy_rem(rem: u32) -> u32 {
        rem - 1
    }
}

#[inline(never)]
pub(super) fn exec_at_latin1(
    program: &CompiledRegexp,
    bytes: &[u8],
    start_pos: usize,
    scratch: &mut RegexpScratch,
    stack_policy: Option<&StackPolicy>,
    poll_countdown: &mut u16,
) -> Result<Option<usize>, RuntimeError> {
    exec_at(
        program,
        Latin1Input(bytes),
        start_pos,
        scratch,
        stack_policy,
        poll_countdown,
    )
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
                        if !cls.matches(u32::from(slice[n])) {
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
