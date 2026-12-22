//! Abrupt completions unwind protected regions only when their destination exits
//! the region. Each running finalizer owns a separate completion, so nested
//! catches/finalizers and suspension cannot consume or overwrite an outer one.
use crate::{RuntimeError, Value, error_value};

use super::{
    reg_code::{NO_TRY_SPAN, RegCode},
    vm::Vm,
};

#[derive(Clone, Copy)]
struct CodeRegion {
    start: usize,
    end: usize,
}

impl CodeRegion {
    fn contains(&self, target: usize) -> bool {
        self.start <= target && target < self.end
    }
}

/// One live handler. Leaving it abruptly releases its operand registers and
/// the `with` scopes and class regions opened inside it; its lexical bindings
/// need nothing, because every scope clears its bindings on entry.
#[derive(Clone, Copy)]
pub(super) struct TryFrame {
    region: CodeRegion,
    /// `None` once a thrown value has taken the catch.
    catch: Option<usize>,
    finally: Option<usize>,
    base_reg: u16,
    /// Depths of the `with` and class stacks when the region was entered;
    /// `None` in positional code, which opens neither.
    scope_depths: Option<(usize, usize)>,
}

/// Position in the handler chain of the current frame during one unwind.
#[derive(Clone, Copy)]
enum HandlerCursor {
    /// Innermost remaining entry of the span table.
    Span(u32),
    /// The run-time stack, consumed in place.
    Stack,
}

#[derive(Clone, Debug, PartialEq)]
pub(super) enum PendingAbrupt {
    Throw(Value),
    Return(Value),
    Jump(usize),
}

impl PendingAbrupt {
    pub(super) fn visit_gc_edges(&self, visitor: &mut crate::gc::GcVisitor<'_>) {
        match self {
            Self::Throw(value) | Self::Return(value) => visitor.visit_value(value),
            Self::Jump(_) => {}
        }
    }

    pub(super) fn defer_children(&mut self, pending: &mut Vec<Value>) {
        match self {
            Self::Throw(value) | Self::Return(value) => {
                crate::value::teardown::defer_if_last(value, pending);
            }
            Self::Jump(_) => {}
        }
    }
}

#[derive(Clone)]
pub(super) struct FinallyFrame {
    region: CodeRegion,
    pub(super) completion: Option<PendingAbrupt>,
}

impl FinallyFrame {
    pub(super) fn visit_gc_edges(&self, visitor: &mut crate::gc::GcVisitor<'_>) {
        if let Some(completion) = &self.completion {
            completion.visit_gc_edges(visitor);
        }
    }

    pub(super) fn defer_children(&mut self, pending: &mut Vec<Value>) {
        if let Some(completion) = &mut self.completion {
            completion.defer_children(pending);
        }
    }
}

impl Vm<'_, '_> {
    /// Opens a protected region on the run-time stack. Only code that keeps
    /// its handler stack at run time (see `RegCode::positional_try`) executes
    /// `EnterTry`; positional code has no such instruction.
    pub(super) fn enter_try(
        &mut self,
        base_reg: u16,
        catch: Option<usize>,
        finally: Option<usize>,
        end: usize,
    ) {
        debug_assert!(end != usize::MAX, "unpatched protected region");
        let start = self.ip();
        let cold = self.cold_mut();
        let scope_depths = Some((cold.with_stack.len(), cold.class_regions.len()));
        cold.try_stack.push(TryFrame {
            region: CodeRegion { start, end },
            catch,
            finally,
            base_reg,
            scope_depths,
        });
    }

    /// Leaves the innermost run-time region.
    pub(super) fn exit_try(&mut self) {
        self.cold_mut().try_stack.pop();
    }

    /// Whether an error raised at the current instruction has a live handler.
    pub(super) fn has_try_handler(&self) -> bool {
        self.innermost_handler(self.handler_cursor()).is_some()
    }

    /// Starts an unwind. Positional code looks up the instruction that just
    /// ran: `ip` is committed past it, also for a popped callee and a resumed
    /// `yield`.
    fn handler_cursor(&self) -> HandlerCursor {
        let reg_code = &self.current_bytecode().reg_code;
        if !reg_code.positional_try {
            return HandlerCursor::Stack;
        }
        HandlerCursor::Span(
            self.ip()
                .checked_sub(1)
                .map_or(NO_TRY_SPAN, |pc| reg_code.innermost_try_span(pc)),
        )
    }

    fn innermost_handler(&self, cursor: HandlerCursor) -> Option<TryFrame> {
        match cursor {
            HandlerCursor::Stack => self.cold().and_then(|cold| cold.try_stack.last().copied()),
            HandlerCursor::Span(NO_TRY_SPAN) => None,
            HandlerCursor::Span(id) => {
                Some(positional_frame(&self.current_bytecode().reg_code, id))
            }
        }
    }

    /// Releases what leaving `frame` abruptly owns and steps to the next
    /// handler out.
    fn leave_handler(&mut self, cursor: &mut HandlerCursor, frame: &TryFrame) {
        self.release_handler_scopes(frame);
        match cursor {
            HandlerCursor::Stack => {
                self.cold_mut().try_stack.pop();
            }
            HandlerCursor::Span(id) => {
                *id = self.current_bytecode().reg_code.try_spans[*id as usize].parent;
            }
        }
    }

    fn release_handler_scopes(&mut self, frame: &TryFrame) {
        self.clear_regs_from(frame.base_reg as usize);
        if let Some((with_depth, class_depth)) = frame.scope_depths {
            self.cold_mut().with_stack.truncate(with_depth);
            self.restore_class_depth(class_depth);
        }
    }

    /// Stages a fresh abrupt completion for the finalizer about to begin,
    /// which takes it in `BeginFinally`.
    fn stage_abrupt(&mut self, completion: PendingAbrupt) {
        let cold = self.cold_mut();
        debug_assert!(
            cold.pending_abrupt.is_none(),
            "an abrupt completion is already staged"
        );
        cold.pending_abrupt = Some(completion);
    }

    /// Routes `value` to the innermost handler's catch, else through its
    /// finalizer, else to the next handler out. Fresh abrupt state is staged
    /// separately from active finalizers; only routing outside a finalizer
    /// discards its saved completion.
    pub(super) fn throw_value(&mut self, value: Value) -> Result<(), RuntimeError> {
        let mut cursor = self.handler_cursor();
        while let Some(frame) = self.innermost_handler(cursor) {
            if let Some(catch) = frame.catch {
                self.release_handler_scopes(&frame);
                if matches!(cursor, HandlerCursor::Stack)
                    && let Some(live) = self.cold_mut().try_stack.last_mut()
                {
                    live.catch = None;
                }
                self.write_reg(frame.base_reg, value);
                self.unwind_finalizers(catch);
                self.set_ip(catch);
                return Ok(());
            }
            self.leave_handler(&mut cursor, &frame);
            if let Some(finally) = frame.finally {
                self.stage_abrupt(PendingAbrupt::Throw(value));
                self.unwind_finalizers(finally);
                self.set_ip(finally);
                return Ok(());
            }
        }
        self.clear_temp_regs();
        self.discard_finalizers();
        Err(RuntimeError {
            thrown: Some(Box::new(value.clone())),
            message: format!("throw statement executed: {}", error_value(value)),
        })
    }

    pub(super) fn return_value(&mut self, value: Value) -> Result<Option<Value>, RuntimeError> {
        let mut cursor = self.handler_cursor();
        while let Some(frame) = self.innermost_handler(cursor) {
            self.leave_handler(&mut cursor, &frame);
            if let Some(finally) = frame.finally {
                self.stage_abrupt(PendingAbrupt::Return(value));
                self.unwind_finalizers(finally);
                self.set_ip(finally);
                return Ok(None);
            }
        }
        Ok(Some(self.return_unobserved(value)))
    }

    /// A `return` no handler's finalizer can observe: positional code emits
    /// plain `Return` only where the live handlers have no finalizer, so there
    /// is nothing to unwind and the frame's teardown releases its bindings.
    pub(super) fn return_unobserved(&mut self, value: Value) -> Value {
        self.clear_temp_regs();
        self.discard_finalizers();
        value
    }

    /// Resume jumps through every exited region, retaining enclosing regions
    /// whose body/catch still contains the target (e.g. a loop inside a try).
    pub(super) fn abrupt_jump(&mut self, target: usize) -> Result<(), RuntimeError> {
        let mut cursor = self.handler_cursor();
        while let Some(frame) = self.innermost_handler(cursor)
            && !frame.region.contains(target)
        {
            self.leave_handler(&mut cursor, &frame);
            if let Some(finally) = frame.finally {
                self.stage_abrupt(PendingAbrupt::Jump(target));
                self.unwind_finalizers(finally);
                self.set_ip(finally);
                return Ok(());
            }
        }
        self.unwind_finalizers(target);
        self.set_ip(target);
        Ok(())
    }

    /// Drops the finalizers whose region does not contain `target`: their
    /// saved completions are superseded by the abrupt completion routed there.
    fn unwind_finalizers(&mut self, target: usize) {
        if let Some(cold) = self.cold_opt_mut() {
            while cold
                .finally_stack
                .last()
                .is_some_and(|frame| !frame.region.contains(target))
            {
                cold.finally_stack.pop();
            }
        }
    }

    /// Drops every running finalizer's saved completion: the abrupt
    /// completion leaves the frame.
    pub(super) fn discard_finalizers(&mut self) {
        if let Some(cold) = self.cold_opt_mut() {
            cold.finally_stack.clear();
        }
    }

    pub(super) fn begin_finally(&mut self, end: usize) {
        debug_assert!(end != usize::MAX, "unpatched finalizer region");
        let completion = self.cold_mut().pending_abrupt.take();
        let start = self.ip();
        self.cold_mut().finally_stack.push(FinallyFrame {
            region: CodeRegion { start, end },
            completion,
        });
    }

    pub(super) fn end_finally(&mut self) -> Result<Option<Value>, RuntimeError> {
        let completion = self
            .cold_mut()
            .finally_stack
            .pop()
            .and_then(|frame| frame.completion);
        match completion {
            Some(PendingAbrupt::Throw(value)) => self.throw_value(value)?,
            Some(PendingAbrupt::Return(value)) => return self.return_value(value),
            Some(PendingAbrupt::Jump(target)) => self.abrupt_jump(target)?,
            None => {}
        }
        Ok(None)
    }
}

fn positional_frame(reg_code: &RegCode, id: u32) -> TryFrame {
    let span = &reg_code.try_spans[id as usize];
    let handler = &reg_code.try_handlers[span.handler as usize];
    TryFrame {
        region: CodeRegion {
            start: handler.start,
            end: handler.end,
        },
        catch: handler.catch.filter(|_| !span.catch_active),
        finally: handler.finally,
        base_reg: handler.base_reg,
        scope_depths: None,
    }
}
