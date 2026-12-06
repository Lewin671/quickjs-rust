//! Iterative backtracking bytecode VM for compiled regular expressions.
//!
//! Zero native recursion: execution runs in a single flat dispatch loop using
//! explicit realm-reused scratch buffers (`RegexpScratch`) with a combined
//! memory budget (`MAX_BACKTRACK_STACK_BYTES = 256 MiB`) and fallible
//! reservation, polling `StackPolicy::poll_interrupt()` periodically so
//! pathological backtracking respects host interrupts.

use super::bytecode::{CompiledRegexp, SearchHint};
use crate::stack_policy::StackPolicy;
use crate::value::StringUnits;
use crate::{JsString, RuntimeError};

mod latin1;
mod wide;

#[cfg(test)]
mod tests;

use latin1::exec_at_latin1;
use wide::{exec_at_wide, is_trailing_surrogate_at, wide_step_at};

/// Sentinel value in `captures: Vec<u32>` indicating an unmatched capture boundary.
pub(crate) const UNSET: u32 = u32::MAX;

/// Combined memory cap for the explicit backtrack and undo stacks (256 MiB).
/// At 20 bytes per `BacktrackFrame` and 8 bytes per `UndoEntry`, this comfortably
/// accommodates multi-million-character capture-star inputs (`4 * 10^6` chars)
/// that `main` and QuickJS-NG match, while preventing unbounded OOM.
const MAX_BACKTRACK_STACK_BYTES: usize = 256 * 1024 * 1024;

/// Oversized scratch buffers beyond this byte threshold are shrunk back to
/// `STEADY_SCRATCH_CAP` after a match finishes so peak RSS does not stick.
const SHRINK_THRESHOLD_BYTES: usize = 64 * 1024;
const STEADY_BT_CAP: usize = 128;
const STEADY_UNDO_CAP: usize = 256;

/// Interrupt-polling stride (in VM backward jumps / loops / backtracks).
const INTERRUPT_POLL_STRIDE: u16 = 1024;

pub(super) const UNDO_REG_PUSH: u16 = 0xFFFD;
pub(super) const UNDO_REG_POP: u16 = 0xFFFE;
pub(super) const UNDO_REG_DEC: u16 = 0xFFFF;

/// Completed RegExp match coordinates (UTF-16 code-unit offsets).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RegexpMatch {
    pub(crate) start: usize,
    pub(crate) end: usize,
    pub(crate) captures: Vec<Option<(usize, usize)>>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum FrameKind {
    Split,
    LookaroundPos,
    LookaroundNeg,
    GreedyAtom,
    LazyAtom,
}

#[derive(Clone, Copy)]
pub(super) struct BacktrackFrame {
    /// Target PC (`after_pc` for lookaround; `RepeatAtom*` opcode PC for greedy/lazy atom).
    pub(super) pc: u32,
    /// Input code-unit position.
    pub(super) pos: u32,
    /// Checkpoint into `undo_stack`.
    pub(super) undo_len: u32,
    /// Remaining backtrack/advance iterations for `GreedyAtom` / `LazyAtom`.
    pub(super) aux: u32,
    pub(super) kind: FrameKind,
}

#[derive(Clone, Copy)]
struct UndoEntry {
    /// `0..0xFFFD`: capture boundary slot; `0xFFFD..=0xFFFF`: `reg_stack` undo ops.
    tag: u16,
    val: u32,
}

/// Realm-owned reusable scratch storage for RegExp VM execution.
/// Eliminates all per-match heap allocations on steady-state workloads.
#[derive(Default)]
pub(crate) struct RegexpScratch {
    bt_stack: Vec<BacktrackFrame>,
    undo_stack: Vec<UndoEntry>,
    reg_stack: Vec<u32>,
    captures: Vec<u32>,
}

impl RegexpScratch {
    #[inline]
    fn prepare(&mut self, capture_count: usize, max_reg_stack: usize) {
        self.bt_stack.clear();
        self.undo_stack.clear();
        self.reg_stack.clear();
        let needed_caps = capture_count * 2;
        self.captures.clear();
        self.captures.resize(needed_caps, UNSET);
        if self.reg_stack.capacity() < max_reg_stack {
            self.reg_stack
                .reserve(max_reg_stack - self.reg_stack.capacity());
        }
    }

    #[inline]
    fn reset_attempt(&mut self) {
        self.bt_stack.clear();
        self.undo_stack.clear();
        self.reg_stack.clear();
        self.captures.fill(UNSET);
    }

    #[inline]
    fn trim_if_oversized(&mut self) {
        let bt_bytes = self.bt_stack.capacity() * std::mem::size_of::<BacktrackFrame>();
        let undo_bytes = self.undo_stack.capacity() * std::mem::size_of::<UndoEntry>();
        if bt_bytes > SHRINK_THRESHOLD_BYTES {
            self.bt_stack.clear();
            self.bt_stack.shrink_to(STEADY_BT_CAP);
        }
        if undo_bytes > SHRINK_THRESHOLD_BYTES {
            self.undo_stack.clear();
            self.undo_stack.shrink_to(STEADY_UNDO_CAP);
        }
        if self.captures.capacity() * std::mem::size_of::<u32>() > SHRINK_THRESHOLD_BYTES {
            self.captures.clear();
            self.captures.shrink_to(32);
        }
    }

    #[inline]
    fn check_memory_budget(&self) -> Result<(), RuntimeError> {
        let used = self.bt_stack.len() * std::mem::size_of::<BacktrackFrame>()
            + self.undo_stack.len() * std::mem::size_of::<UndoEntry>();
        if used >= MAX_BACKTRACK_STACK_BYTES {
            return Err(regexp_oom_error());
        }
        Ok(())
    }

    #[inline]
    pub(super) fn push_bt(&mut self, frame: BacktrackFrame) -> Result<(), RuntimeError> {
        if self.bt_stack.len() == self.bt_stack.capacity() {
            self.check_memory_budget()?;
            self.bt_stack
                .try_reserve(self.bt_stack.len().clamp(32, 65_536))
                .map_err(|_| regexp_oom_error())?;
        }
        self.bt_stack.push(frame);
        Ok(())
    }

    #[inline]
    pub(super) fn push_undo(&mut self, tag: u16, val: u32) -> Result<(), RuntimeError> {
        if self.undo_stack.len() == self.undo_stack.capacity() {
            self.check_memory_budget()?;
            self.undo_stack
                .try_reserve(self.undo_stack.len().clamp(64, 131_072))
                .map_err(|_| regexp_oom_error())?;
        }
        self.undo_stack.push(UndoEntry { tag, val });
        Ok(())
    }

    #[inline]
    pub(super) fn unwind_undo(&mut self, target_len: usize) {
        while self.undo_stack.len() > target_len {
            let entry = self.undo_stack.pop().expect("undo len checked");
            match entry.tag {
                UNDO_REG_PUSH => {
                    self.reg_stack.pop();
                }
                UNDO_REG_POP => {
                    self.reg_stack.push(entry.val);
                }
                UNDO_REG_DEC => {
                    if let Some(top) = self.reg_stack.last_mut() {
                        *top = entry.val;
                    }
                }
                slot => {
                    self.captures[slot as usize] = entry.val;
                }
            }
        }
    }
}

#[cold]
#[inline(never)]
fn regexp_oom_error() -> RuntimeError {
    RuntimeError {
        thrown: None,
        message: "InternalError: out of memory in regexp execution".to_owned(),
    }
}

/// Runs `program` against `input` starting at `start_index` (unanchored if `!exact_start`,
/// sticky if `exact_start`), returning the full `RegexpMatch` with captures.
pub(crate) fn exec_match(
    program: &CompiledRegexp,
    input: &JsString,
    start_index: usize,
    exact_start: bool,
    scratch: &mut RegexpScratch,
    stack_policy: Option<&StackPolicy>,
) -> Result<Option<RegexpMatch>, RuntimeError> {
    let result = exec_core(
        program,
        input.units(),
        start_index,
        exact_start,
        scratch,
        stack_policy,
    );
    let out = match result {
        Ok(Some((start, end))) => {
            let cap_count = usize::from(program.capture_count);
            let mut captures = Vec::with_capacity(cap_count);
            for i in 0..cap_count {
                let s = scratch.captures[i * 2];
                let e = scratch.captures[i * 2 + 1];
                captures.push((s != UNSET && e != UNSET).then_some((s as usize, e as usize)));
            }
            Ok(Some(RegexpMatch {
                start,
                end,
                captures,
            }))
        }
        Ok(None) => Ok(None),
        Err(err) => Err(err),
    };
    scratch.trim_if_oversized();
    out
}

/// Runs `program` for `RegExp.prototype.test()`, returning only `(start, end)` without
/// allocating a capture vector.
pub(crate) fn exec_test(
    program: &CompiledRegexp,
    input: &JsString,
    start_index: usize,
    exact_start: bool,
    scratch: &mut RegexpScratch,
    stack_policy: Option<&StackPolicy>,
) -> Result<Option<(usize, usize)>, RuntimeError> {
    let out = exec_core(
        program,
        input.units(),
        start_index,
        exact_start,
        scratch,
        stack_policy,
    );
    scratch.trim_if_oversized();
    out
}

fn exec_core(
    program: &CompiledRegexp,
    text: StringUnits<'_>,
    start_index: usize,
    exact_start: bool,
    scratch: &mut RegexpScratch,
    stack_policy: Option<&StackPolicy>,
) -> Result<Option<(usize, usize)>, RuntimeError> {
    if start_index > text.len() {
        return Ok(None);
    }
    scratch.prepare(
        usize::from(program.capture_count),
        usize::from(program.max_reg_stack),
    );
    match text {
        StringUnits::Latin1(bytes) => exec_search_latin1(
            program,
            bytes,
            start_index,
            exact_start,
            scratch,
            stack_policy,
        ),
        StringUnits::Wide(units) => {
            if program.flags.unicode_mode() {
                exec_search_wide::<true>(
                    program,
                    units,
                    start_index,
                    exact_start,
                    scratch,
                    stack_policy,
                )
            } else {
                exec_search_wide::<false>(
                    program,
                    units,
                    start_index,
                    exact_start,
                    scratch,
                    stack_policy,
                )
            }
        }
    }
}

fn exec_search_latin1(
    program: &CompiledRegexp,
    bytes: &[u8],
    start_index: usize,
    exact_start: bool,
    scratch: &mut RegexpScratch,
    stack_policy: Option<&StackPolicy>,
) -> Result<Option<(usize, usize)>, RuntimeError> {
    let mut poll_countdown = INTERRUPT_POLL_STRIDE;
    if exact_start {
        if let Some(end) = exec_at_latin1(
            program,
            bytes,
            start_index,
            scratch,
            stack_policy,
            &mut poll_countdown,
        )? {
            return Ok(Some((start_index, end)));
        }
        return Ok(None);
    }

    match &program.search_hint {
        SearchHint::AnchoredStart => {
            if start_index != 0 {
                return Ok(None);
            }
            if let Some(end) = exec_at_latin1(
                program,
                bytes,
                0,
                scratch,
                stack_policy,
                &mut poll_countdown,
            )? {
                return Ok(Some((0, end)));
            }
            Ok(None)
        }
        SearchHint::AsciiByte(needle) => {
            let needle = *needle;
            let mut pos = start_index;
            while pos < bytes.len() {
                let Some(rel) = bytes[pos..].iter().position(|&b| b == needle) else {
                    break;
                };
                pos += rel;
                if pos > start_index {
                    scratch.reset_attempt();
                }
                if let Some(end) = exec_at_latin1(
                    program,
                    bytes,
                    pos,
                    scratch,
                    stack_policy,
                    &mut poll_countdown,
                )? {
                    return Ok(Some((pos, end)));
                }
                pos += 1;
            }
            Ok(None)
        }
        SearchHint::FirstChar {
            class: cls,
            also_at_start,
        } => {
            let ascii_mask = cls.ascii_mask;
            let also_at_start = *also_at_start;
            let mut pos = start_index;
            let len = bytes.len();
            if also_at_start && pos == 0 {
                if let Some(end) = exec_at_latin1(
                    program,
                    bytes,
                    0,
                    scratch,
                    stack_policy,
                    &mut poll_countdown,
                )? {
                    return Ok(Some((0, end)));
                }
                pos = 1;
            }
            while pos < len {
                let b = bytes[pos];
                let admitted = if b < 128 {
                    ((ascii_mask >> b) & 1) != 0
                } else {
                    cls.non_ascii.contains(u32::from(b))
                };
                if !admitted {
                    pos += 1;
                    continue;
                }
                if pos > start_index {
                    scratch.reset_attempt();
                }
                if let Some(end) = exec_at_latin1(
                    program,
                    bytes,
                    pos,
                    scratch,
                    stack_policy,
                    &mut poll_countdown,
                )? {
                    return Ok(Some((pos, end)));
                }
                pos += 1;
            }
            Ok(None)
        }
        SearchHint::None => {
            for pos in start_index..=bytes.len() {
                if pos > start_index {
                    scratch.reset_attempt();
                }
                if let Some(end) = exec_at_latin1(
                    program,
                    bytes,
                    pos,
                    scratch,
                    stack_policy,
                    &mut poll_countdown,
                )? {
                    return Ok(Some((pos, end)));
                }
            }
            Ok(None)
        }
    }
}

fn exec_search_wide<const UNICODE: bool>(
    program: &CompiledRegexp,
    units: &[u16],
    start_index: usize,
    exact_start: bool,
    scratch: &mut RegexpScratch,
    stack_policy: Option<&StackPolicy>,
) -> Result<Option<(usize, usize)>, RuntimeError> {
    let mut poll_countdown = INTERRUPT_POLL_STRIDE;
    if exact_start {
        if UNICODE && is_trailing_surrogate_at(units, start_index) {
            return Ok(None);
        }
        if let Some(end) = exec_at_wide::<UNICODE>(
            program,
            units,
            start_index,
            scratch,
            stack_policy,
            &mut poll_countdown,
        )? {
            return Ok(Some((start_index, end)));
        }
        return Ok(None);
    }

    let final_start = match &program.search_hint {
        SearchHint::AnchoredStart => {
            if start_index != 0 {
                return Ok(None);
            }
            0
        }
        _ => units.len(),
    };

    let mut pos = start_index;
    while pos <= final_start {
        if UNICODE && is_trailing_surrogate_at(units, pos) {
            pos += 1;
            continue;
        }
        match &program.search_hint {
            SearchHint::AsciiByte(needle) => {
                if pos >= units.len() {
                    break;
                }
                if units[pos] != u16::from(*needle) {
                    pos += 1;
                    continue;
                }
            }
            SearchHint::FirstChar {
                class: cls,
                also_at_start,
            } => {
                if !(*also_at_start && pos == 0) {
                    let Some((cp, _)) = wide_step_at::<UNICODE>(units, pos) else {
                        break;
                    };
                    if !cls.matches(cp) {
                        pos += 1;
                        continue;
                    }
                }
            }
            SearchHint::AnchoredStart | SearchHint::None => {}
        }
        if pos > start_index {
            scratch.reset_attempt();
        }
        if let Some(end) = exec_at_wide::<UNICODE>(
            program,
            units,
            pos,
            scratch,
            stack_policy,
            &mut poll_countdown,
        )? {
            return Ok(Some((pos, end)));
        }
        pos += 1;
    }
    Ok(None)
}

#[inline(always)]
pub(super) fn poll_interrupt(
    stack_policy: Option<&StackPolicy>,
    countdown: &mut u16,
) -> Result<(), RuntimeError> {
    *countdown = countdown.wrapping_sub(1);
    if *countdown == 0 {
        *countdown = INTERRUPT_POLL_STRIDE;
        if let Some(policy) = stack_policy {
            policy.poll_interrupt()?;
        }
    }
    Ok(())
}
