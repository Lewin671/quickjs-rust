//! Bytecode emission and register-stack depth verification for compiled RegExps.

use qjs_unicode::regexp_canonicalize;

use super::super::bytecode::{CompiledClass, ReOp, RegExpFlags, SimpleRepeatAtom, write_i32};
use super::{
    MAX_BYTECODE_BYTES, MAX_REG_STACK, Node, compile_error, effective_reset_span, may_match_empty,
};
use crate::RuntimeError;

// ---------------------------------------------------------------------------
// Bytecode Emitter
// ---------------------------------------------------------------------------

pub(super) struct Emitter {
    pub(super) code: Vec<u8>,
    pub(super) classes: Vec<CompiledClass>,
    pub(super) ascii_literals: Vec<u8>,
    pub(super) flags: RegExpFlags,
    pub(super) stack_window: Option<qjs_parser::StackWindow>,
    pub(super) depth: usize,
}

impl Emitter {
    fn check_size(&self) -> Result<(), RuntimeError> {
        if self.code.len() > MAX_BYTECODE_BYTES {
            return Err(RuntimeError {
                thrown: None,
                message: "InternalError: out of memory in regexp execution".to_owned(),
            });
        }
        Ok(())
    }

    pub(super) fn emit_op(&mut self, op: ReOp) -> Result<(), RuntimeError> {
        self.code.push(op as u8);
        self.check_size()
    }

    fn emit_u8(&mut self, v: u8) {
        self.code.push(v);
    }

    fn emit_u16(&mut self, v: u16) {
        self.code.extend_from_slice(&v.to_le_bytes());
    }

    fn emit_u32(&mut self, v: u32) {
        self.code.extend_from_slice(&v.to_le_bytes());
    }

    fn emit_jump_placeholder(&mut self, op: ReOp) -> Result<usize, RuntimeError> {
        self.emit_op(op)?;
        let patch_pos = self.code.len();
        self.emit_u32(0);
        Ok(patch_pos)
    }

    fn emit_jump_to(&mut self, op: ReOp, target: usize) -> Result<(), RuntimeError> {
        self.emit_op(op)?;
        let next_pc = self.code.len() + 4;
        let rel = (target as isize - next_pc as isize) as i32;
        self.code.extend_from_slice(&rel.to_le_bytes());
        Ok(())
    }

    fn patch_jump(&mut self, patch_pos: usize, target: usize) {
        let next_pc = patch_pos + 4;
        let rel = (target as isize - next_pc as isize) as i32;
        write_i32(&mut self.code, patch_pos, rel);
    }

    fn add_class(&mut self, cls: CompiledClass) -> Result<u32, RuntimeError> {
        let idx = self.classes.len();
        if idx >= u32::MAX as usize {
            return Err(RuntimeError {
                thrown: None,
                message: "InternalError: out of memory in regexp execution".to_owned(),
            });
        }
        self.classes.push(cls);
        Ok(idx as u32)
    }

    fn emit_class(&mut self, cls: CompiledClass) -> Result<(), RuntimeError> {
        if cls.is_universal() {
            return self.emit_op(ReOp::Any);
        }
        let idx = self.add_class(cls)?;
        if let Ok(idx16) = u16::try_from(idx) {
            self.emit_op(ReOp::Class)?;
            self.emit_u16(idx16);
        } else {
            self.emit_op(ReOp::Class32)?;
            self.emit_u32(idx);
        }
        Ok(())
    }

    pub(super) fn emit(&mut self, node: &Node, backward: bool) -> Result<(), RuntimeError> {
        if let Some(window) = self.stack_window
            && (self.depth & 7) == 0
            && window
                .anchor
                .abs_diff(crate::stack_policy::current_stack_addr())
                >= window.max_bytes
        {
            return Err(RuntimeError {
                thrown: None,
                message: format!(
                    "RangeError: {}",
                    crate::stack_policy::STACK_OVERFLOW_MESSAGE
                ),
            });
        }
        self.depth += 1;
        let result = self.emit_inner(node, backward);
        self.depth -= 1;
        result
    }

    fn emit_inner(&mut self, node: &Node, backward: bool) -> Result<(), RuntimeError> {
        match node {
            Node::Empty => Ok(()),
            Node::Seq(items) => self.emit_seq(items, backward),
            Node::Alt(alts) => self.emit_alt(alts, backward),
            Node::Char(cp) => self.emit_char(*cp, backward),
            Node::Dot => {
                if backward {
                    self.emit_op(ReOp::Prev)?;
                }
                self.emit_op(if self.flags.dot_all() {
                    ReOp::Any
                } else {
                    ReOp::Dot
                })?;
                if backward {
                    self.emit_op(ReOp::Prev)?;
                }
                Ok(())
            }
            Node::Class(cls) => {
                if backward {
                    self.emit_op(ReOp::Prev)?;
                }
                self.emit_class((**cls).clone())?;
                if backward {
                    self.emit_op(ReOp::Prev)?;
                }
                Ok(())
            }
            Node::LineStart => self.emit_op(if self.flags.multiline() {
                ReOp::LineStartM
            } else {
                ReOp::LineStart
            }),
            Node::LineEnd => self.emit_op(if self.flags.multiline() {
                ReOp::LineEndM
            } else {
                ReOp::LineEnd
            }),
            Node::WordBoundary { negated } => self.emit_op(if *negated {
                ReOp::NotWordBoundary
            } else {
                ReOp::WordBoundary
            }),
            Node::Backref(slot) => {
                self.emit_op(if backward {
                    ReOp::BackrefBack
                } else {
                    ReOp::Backref
                })?;
                self.emit_u16(*slot);
                Ok(())
            }
            Node::Group { .. } => {
                let mut captures = Vec::new();
                let mut cur = node;
                while let Node::Group { capture, body } = cur {
                    if let Some(slot) = capture {
                        self.emit_op(if backward {
                            ReOp::SaveEnd
                        } else {
                            ReOp::SaveStart
                        })?;
                        self.emit_u16(*slot);
                        captures.push(*slot);
                    }
                    cur = body;
                }
                self.emit(cur, backward)?;
                for slot in captures.into_iter().rev() {
                    self.emit_op(if backward {
                        ReOp::SaveStart
                    } else {
                        ReOp::SaveEnd
                    })?;
                    self.emit_u16(slot);
                }
                Ok(())
            }
            Node::Lookaround {
                behind,
                positive,
                body,
            } => {
                let patch = self.emit_jump_placeholder(if *positive {
                    ReOp::LookaheadPos
                } else {
                    ReOp::LookaheadNeg
                })?;
                self.emit(body, *behind)?;
                self.emit_op(ReOp::Match)?;
                let after = self.code.len();
                self.patch_jump(patch, after);
                Ok(())
            }
            Node::Repeat {
                body,
                min,
                max,
                greedy,
            } => self.emit_repeat(body, *min, *max, *greedy, backward),
        }
    }

    fn emit_seq(&mut self, items: &[Node], backward: bool) -> Result<(), RuntimeError> {
        if backward {
            for item in items.iter().rev() {
                self.emit(item, true)?;
            }
            return Ok(());
        }

        let ignore_case = self.flags.ignore_case();
        let unicode = self.flags.unicode_mode();
        let mut i = 0usize;
        while i < items.len() {
            // Coalesce consecutive ASCII literal chars into a single LiteralAscii* op.
            if let Node::Char(cp) = items[i]
                && is_coalesceable_ascii(cp, ignore_case, unicode)
            {
                let run_start = i;
                while i < items.len() {
                    if let Node::Char(c) = items[i]
                        && is_coalesceable_ascii(c, ignore_case, unicode)
                    {
                        i += 1;
                    } else {
                        break;
                    }
                }
                let run_len = i - run_start;
                if run_len >= 2
                    && self.ascii_literals.len() + run_len <= u16::MAX as usize
                    && run_len <= u16::MAX as usize
                {
                    let off = self.ascii_literals.len() as u16;
                    for item in &items[run_start..i] {
                        let Node::Char(c) = *item else { unreachable!() };
                        let b = if ignore_case {
                            (c as u8).to_ascii_lowercase()
                        } else {
                            c as u8
                        };
                        self.ascii_literals.push(b);
                    }
                    self.emit_op(if ignore_case {
                        ReOp::LiteralAsciiICase
                    } else {
                        ReOp::LiteralAscii
                    })?;
                    self.emit_u16(off);
                    self.emit_u16(run_len as u16);
                    continue;
                }
                for item in &items[run_start..i] {
                    self.emit(item, false)?;
                }
                continue;
            }
            self.emit(&items[i], false)?;
            i += 1;
        }
        Ok(())
    }

    fn emit_alt(&mut self, alts: &[Node], backward: bool) -> Result<(), RuntimeError> {
        if alts.is_empty() {
            return Ok(());
        }
        if alts.len() == 1 {
            return self.emit(&alts[0], backward);
        }
        let mut end_jumps = Vec::with_capacity(alts.len() - 1);
        for (idx, alt) in alts.iter().enumerate() {
            let is_last = idx + 1 == alts.len();
            if is_last {
                self.emit(alt, backward)?;
            } else {
                let split_patch = self.emit_jump_placeholder(ReOp::SplitNextFirst)?;
                self.emit(alt, backward)?;
                let jump_patch = self.emit_jump_placeholder(ReOp::Jump)?;
                end_jumps.push(jump_patch);
                let next_alt = self.code.len();
                self.patch_jump(split_patch, next_alt);
            }
        }
        let after = self.code.len();
        for patch in end_jumps {
            self.patch_jump(patch, after);
        }
        Ok(())
    }

    fn emit_char(&mut self, cp: u32, backward: bool) -> Result<(), RuntimeError> {
        if backward {
            self.emit_op(ReOp::Prev)?;
        }
        let ignore_case = self.flags.ignore_case();
        let unicode = self.flags.unicode_mode();
        if cp < 128 {
            let b = cp as u8;
            if ignore_case && b.is_ascii_alphabetic() {
                self.emit_op(ReOp::Char8ICase)?;
                self.emit_u8(b.to_ascii_lowercase());
            } else {
                self.emit_op(ReOp::Char8)?;
                self.emit_u8(b);
            }
        } else {
            let val = if ignore_case {
                regexp_canonicalize(cp, unicode)
            } else {
                cp
            };
            self.emit_op(ReOp::Char32)?;
            self.emit_u32(val);
        }
        if backward {
            self.emit_op(ReOp::Prev)?;
        }
        Ok(())
    }

    #[inline(never)]
    fn emit_repeat(
        &mut self,
        body: &Node,
        min: u32,
        max: Option<u32>,
        greedy: bool,
        backward: bool,
    ) -> Result<(), RuntimeError> {
        if max == Some(0) {
            return Ok(());
        }

        // Fast single-atom quantifier opcode (forward-only, capture-free, non-nullable).
        if !backward && let Some((atom_tag, atom_arg)) = self.try_simple_repeat_atom(body)? {
            let encoded_max = max.map_or(u32::MAX, |m| m.min(u32::MAX - 1));
            self.emit_op(if greedy {
                ReOp::RepeatAtomGreedy
            } else {
                ReOp::RepeatAtomLazy
            })?;
            self.emit_u8(atom_tag as u8);
            self.emit_u16(atom_arg);
            self.emit_u32(min);
            self.emit_u32(encoded_max);
            return Ok(());
        }

        // Fast single-atom capturing quantifier (`(.)*`, `(a|b)*`, `([a-z])+`, ...):
        // O(1) backtrack stack space regardless of input length.
        if !backward
            && let Node::Group {
                capture: Some(group),
                body: inner,
            } = body
            && let Some((atom_tag, atom_arg)) = self.try_simple_repeat_atom(inner)?
        {
            let encoded_max = max.map_or(u32::MAX, |m| m.min(u32::MAX - 1));
            self.emit_op(if greedy {
                ReOp::RepeatCaptureAtomGreedy
            } else {
                ReOp::RepeatCaptureAtomLazy
            })?;
            self.emit_u16(*group);
            self.emit_u8(atom_tag as u8);
            self.emit_u16(atom_arg);
            self.emit_u32(min);
            self.emit_u32(encoded_max);
            return Ok(());
        }

        let reset_span = effective_reset_span(body);
        let needs_empty_check = may_match_empty(body);
        let split_op = if greedy {
            ReOp::SplitNextFirst
        } else {
            ReOp::SplitJumpFirst
        };

        // Case 1: min == 1, unbounded, non-nullable, capture-free (`(?:a|bc)+`)
        if min == 1 && max.is_none() && !needs_empty_check && reset_span.is_none() {
            let loop_start = self.code.len();
            self.emit(body, backward)?;
            self.emit_jump_to(
                if greedy {
                    ReOp::SplitJumpFirst
                } else {
                    ReOp::SplitNextFirst
                },
                loop_start,
            )?;
            return Ok(());
        }

        // Case 2: exact count `body{m}` (min >= 1, max == Some(min)) -> single copy of `body`
        if max == Some(min) {
            if min == 1 {
                return self.emit_body_iter(body, reset_span, false, backward);
            }
            self.emit_op(ReOp::PushCounter)?;
            self.emit_u32(min);
            let m_start = self.code.len();
            self.emit_body_iter(body, reset_span, false, backward)?;
            self.emit_jump_to(ReOp::DecLoop, m_start)?;
            self.emit_op(ReOp::PopReg)?;
            return Ok(());
        }

        // Case 3: min == 0 (`?`, `*`, `{0,m}`) -> single copy of `body`, no extra counter for `?`/`*`
        if min == 0 {
            return match max {
                Some(1) => {
                    let split_patch = self.emit_jump_placeholder(split_op)?;
                    self.emit_body_iter(body, reset_span, needs_empty_check, backward)?;
                    let after = self.code.len();
                    self.patch_jump(split_patch, after);
                    Ok(())
                }
                None => {
                    let loop_start = self.code.len();
                    let split_patch = self.emit_jump_placeholder(split_op)?;
                    self.emit_body_iter(body, reset_span, needs_empty_check, backward)?;
                    self.emit_jump_to(ReOp::Jump, loop_start)?;
                    let after = self.code.len();
                    self.patch_jump(split_patch, after);
                    Ok(())
                }
                Some(m) => {
                    self.emit_op(ReOp::PushCounter)?;
                    self.emit_u32(m);
                    let loop_start = self.code.len();
                    let split_patch = self.emit_jump_placeholder(split_op)?;
                    self.emit_body_iter(body, reset_span, needs_empty_check, backward)?;
                    self.emit_jump_to(ReOp::DecLoop, loop_start)?;
                    let after = self.code.len();
                    self.patch_jump(split_patch, after);
                    self.emit_op(ReOp::PopReg)?;
                    Ok(())
                }
            };
        }

        // Case 4: min >= 1 and max != Some(min) (`+`, `{m,}`, `{m,n}`) -> SINGLE-COPY
        // counted loop so nested counted quantifiers stay strictly linear in code size.
        let encoded_max = max.map_or(u32::MAX, |m| m.min(u32::MAX - 1));
        self.emit_op(ReOp::PushCounter)?;
        self.emit_u32(0);
        let loop_start = self.code.len();
        self.emit_op(if greedy {
            ReOp::RepeatHeadGreedy
        } else {
            ReOp::RepeatHeadLazy
        })?;
        self.emit_u32(min);
        self.emit_u32(encoded_max);
        let head_patch = self.code.len();
        self.emit_u32(0);
        if needs_empty_check {
            self.emit_op(ReOp::PushPos)?;
        }
        if let Some((lo, hi)) = reset_span {
            self.emit_op(ReOp::ResetCaptures)?;
            self.emit_u16(lo);
            self.emit_u16(hi);
        }
        self.emit(body, backward)?;
        if needs_empty_check {
            self.emit_op(ReOp::CheckAdvanceMin)?;
            self.emit_u32(min);
        }
        self.emit_op(ReOp::RepeatInc)?;
        self.emit_u32(min);
        self.emit_u32(encoded_max);
        let next_pc = self.code.len() + 4;
        let rel = (loop_start as isize - next_pc as isize) as i32;
        self.code.extend_from_slice(&rel.to_le_bytes());
        let after = self.code.len();
        self.patch_jump(head_patch, after);
        self.emit_op(ReOp::PopReg)?;
        Ok(())
    }

    fn emit_body_iter(
        &mut self,
        body: &Node,
        cap_span: Option<(u16, u16)>,
        check_empty: bool,
        backward: bool,
    ) -> Result<(), RuntimeError> {
        if check_empty {
            self.emit_op(ReOp::PushPos)?;
        }
        if let Some((lo, hi)) = cap_span {
            self.emit_op(ReOp::ResetCaptures)?;
            self.emit_u16(lo);
            self.emit_u16(hi);
        }
        self.emit(body, backward)?;
        if check_empty {
            self.emit_op(ReOp::CheckAdvance)?;
        }
        Ok(())
    }

    fn try_simple_repeat_atom(
        &mut self,
        body: &Node,
    ) -> Result<Option<(SimpleRepeatAtom, u16)>, RuntimeError> {
        let ignore_case = self.flags.ignore_case();
        let unicode = self.flags.unicode_mode();
        match body {
            Node::Dot => Ok(Some((
                if self.flags.dot_all() {
                    SimpleRepeatAtom::Any
                } else {
                    SimpleRepeatAtom::Dot
                },
                0,
            ))),
            Node::Char(cp) if *cp < 128 => {
                let b = *cp as u8;
                if ignore_case && b.is_ascii_alphabetic() {
                    let lower = b.to_ascii_lowercase();
                    // In unicode mode, 'k' and 's' also match U+212A and U+017F;
                    // promote to a CompiledClass so the fast loop stays 100% exact!
                    if unicode && (lower == b'k' || lower == b's') {
                        if self.classes.len() >= u16::MAX as usize {
                            return Ok(None);
                        }
                        let cls = CompiledClass::from_ranges(vec![(*cp, *cp)], false, true, true);
                        let idx = self.add_class(cls)? as u16;
                        Ok(Some((SimpleRepeatAtom::Class, idx)))
                    } else {
                        Ok(Some((SimpleRepeatAtom::Char8ICase, u16::from(lower))))
                    }
                } else {
                    Ok(Some((SimpleRepeatAtom::Char8, u16::from(b))))
                }
            }
            Node::Class(cls) => {
                if cls.is_universal() {
                    Ok(Some((SimpleRepeatAtom::Any, 0)))
                } else if self.classes.len() < u16::MAX as usize {
                    let idx = self.add_class((**cls).clone())? as u16;
                    Ok(Some((SimpleRepeatAtom::Class, idx)))
                } else {
                    Ok(None)
                }
            }
            _ => Ok(None),
        }
    }
}

#[inline]
fn is_coalesceable_ascii(cp: u32, ignore_case: bool, unicode: bool) -> bool {
    if cp >= 128 {
        return false;
    }
    if ignore_case && unicode {
        let lo = (cp as u8).to_ascii_lowercase();
        if lo == b'k' || lo == b's' {
            return false;
        }
    }
    true
}

pub(super) fn compute_max_reg_stack(code: &[u8]) -> Result<u16, RuntimeError> {
    let mut pc = 0usize;
    let mut depth: i32 = 0;
    let mut max_depth: i32 = 0;
    while pc < code.len() {
        let Some(op) = ReOp::from_byte(code[pc]) else {
            return Err(compile_error("invalid regexp bytecode"));
        };
        let step = match op {
            ReOp::Match
            | ReOp::Dot
            | ReOp::Any
            | ReOp::Prev
            | ReOp::LineStart
            | ReOp::LineStartM
            | ReOp::LineEnd
            | ReOp::LineEndM
            | ReOp::WordBoundary
            | ReOp::NotWordBoundary => 1,
            ReOp::PushPos => {
                depth += 1;
                max_depth = max_depth.max(depth);
                1
            }
            ReOp::PopReg | ReOp::CheckAdvance => {
                depth = (depth - 1).max(0);
                1
            }
            ReOp::CheckAdvanceMin => {
                depth = (depth - 1).max(0);
                5
            }
            ReOp::Char8 | ReOp::Char8ICase => 2,
            ReOp::Class | ReOp::SaveStart | ReOp::SaveEnd | ReOp::Backref | ReOp::BackrefBack => 3,
            ReOp::Jump
            | ReOp::SplitNextFirst
            | ReOp::SplitJumpFirst
            | ReOp::Char32
            | ReOp::Class32
            | ReOp::LiteralAscii
            | ReOp::LiteralAsciiICase
            | ReOp::ResetCaptures
            | ReOp::DecLoop
            | ReOp::LookaheadPos
            | ReOp::LookaheadNeg => 5,
            ReOp::PushCounter => {
                depth += 1;
                max_depth = max_depth.max(depth);
                5
            }
            ReOp::RepeatAtomGreedy | ReOp::RepeatAtomLazy => 12,
            ReOp::RepeatHeadGreedy | ReOp::RepeatHeadLazy | ReOp::RepeatInc => 13,
            ReOp::RepeatCaptureAtomGreedy | ReOp::RepeatCaptureAtomLazy => 14,
        };
        if max_depth > i32::from(MAX_REG_STACK) {
            return Err(compile_error(
                "regular expression quantifier nesting too deep",
            ));
        }
        pc += step;
    }
    Ok(max_depth as u16)
}
