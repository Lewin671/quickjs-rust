//! Abrupt completions unwind protected regions only when their destination exits
//! the region. Each running finalizer owns a separate completion, so nested
//! catches/finalizers and suspension cannot consume or overwrite an outer one.
use crate::{RuntimeError, Value, error_value};

use crate::bytecode::{
    ir::{CompletionSlots, Finalizer},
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
pub(in crate::bytecode) struct TryFrame {
    region: CodeRegion,
    /// `None` once a thrown value has taken the catch.
    catch: Option<usize>,
    finally: Option<Finalizer>,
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

/// The kind stored in a finalizer's completion slots: a truthy value, or
/// `false` when the finalizer was entered normally. Every entry stores it, so a
/// completion that an exit from the finalizer superseded is overwritten before
/// it could be read. The slots are ordinary registers: they are traced,
/// suspended and released with the frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(in crate::bytecode) enum CompletionKind {
    Throw,
    Return,
    Jump(usize),
}

impl CompletionKind {
    pub(in crate::bytecode) fn to_value(self) -> Value {
        match self {
            Self::Return => Value::boolean(true),
            Self::Throw => Value::number(1.0),
            Self::Jump(target) => Value::number(target as f64 + 2.0),
        }
    }

    fn from_value(value: &Value) -> Option<Self> {
        if let Some(is_return) = value.as_boolean() {
            return is_return.then_some(Self::Return);
        }
        Some(match value.as_number()? {
            1.0 => Self::Throw,
            target => Self::Jump(target as usize - 2),
        })
    }
}

impl Vm<'_, '_> {
    /// Opens a protected region on the run-time stack. Only code that keeps
    /// its handler stack at run time (see `RegCode::positional_try`) executes
    /// `EnterTry`; positional code has no such instruction.
    pub(in crate::bytecode) fn enter_try(
        &mut self,
        base_reg: u16,
        catch: Option<usize>,
        finally: Option<Finalizer>,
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
    pub(in crate::bytecode) fn exit_try(&mut self) {
        self.cold_mut().try_stack.pop();
    }

    /// Whether an error raised at the current instruction has a live handler.
    pub(in crate::bytecode) fn has_try_handler(&self) -> bool {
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
                *id = self.current_bytecode().reg_code.try_spans()[*id as usize].parent;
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

    /// Enters `finalizer` with an abrupt completion for its `EndFinally`.
    fn enter_finalizer(
        &mut self,
        finalizer: Finalizer,
        kind: CompletionKind,
        value: Value,
    ) -> Result<(), RuntimeError> {
        self.store_completion(finalizer.completion, kind, value)?;
        self.set_ip(finalizer.target);
        Ok(())
    }

    pub(in crate::bytecode) fn store_completion(
        &mut self,
        slots: CompletionSlots,
        kind: CompletionKind,
        value: Value,
    ) -> Result<(), RuntimeError> {
        self.store_local(slots.kind(), kind.to_value())?;
        self.store_local(slots.value(), value)
    }

    pub(in crate::bytecode) fn completion_kind(
        &mut self,
        slots: CompletionSlots,
    ) -> Result<Option<CompletionKind>, RuntimeError> {
        Ok(CompletionKind::from_value(&self.load_local(slots.kind())?))
    }

    /// Takes the pending completion out of `slots`; `None` if the finalizer
    /// was entered normally.
    fn take_completion(
        &mut self,
        slots: CompletionSlots,
    ) -> Result<Option<(CompletionKind, Value)>, RuntimeError> {
        let Some(kind) = self.completion_kind(slots)? else {
            return Ok(None);
        };
        let value = self.load_local(slots.value())?;
        self.store_local(slots.value(), Value::undefined())?;
        Ok(Some((kind, value)))
    }

    /// Routes `value` to the innermost handler's catch, else through its
    /// finalizer, else to the next handler out.
    pub(in crate::bytecode) fn throw_value(&mut self, value: Value) -> Result<(), RuntimeError> {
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
                self.set_ip(catch);
                return Ok(());
            }
            self.leave_handler(&mut cursor, &frame);
            if let Some(finally) = frame.finally {
                self.enter_finalizer(finally, CompletionKind::Throw, value)?;
                return Ok(());
            }
        }
        self.clear_temp_regs();
        Err(RuntimeError {
            thrown: Some(Box::new(value.clone())),
            message: format!("throw statement executed: {}", error_value(value)),
        })
    }

    pub(in crate::bytecode) fn return_value(
        &mut self,
        value: Value,
    ) -> Result<Option<Value>, RuntimeError> {
        let mut cursor = self.handler_cursor();
        while let Some(frame) = self.innermost_handler(cursor) {
            self.leave_handler(&mut cursor, &frame);
            if let Some(finally) = frame.finally {
                self.enter_finalizer(finally, CompletionKind::Return, value)?;
                return Ok(None);
            }
        }
        self.clear_temp_regs();
        Ok(Some(value))
    }

    /// Resume jumps through every exited region, retaining enclosing regions
    /// whose body/catch still contains the target (e.g. a loop inside a try).
    pub(in crate::bytecode) fn abrupt_jump(&mut self, target: usize) -> Result<(), RuntimeError> {
        let mut cursor = self.handler_cursor();
        while let Some(frame) = self.innermost_handler(cursor)
            && !frame.region.contains(target)
        {
            self.leave_handler(&mut cursor, &frame);
            if let Some(finally) = frame.finally {
                self.enter_finalizer(finally, CompletionKind::Jump(target), Value::undefined())?;
                return Ok(());
            }
        }
        self.set_ip(target);
        Ok(())
    }

    /// Continues the completion the finalizer interrupted, from the position of
    /// its `EndFinally`.
    pub(in crate::bytecode) fn end_finally(
        &mut self,
        slots: CompletionSlots,
    ) -> Result<Option<Value>, RuntimeError> {
        match self.take_completion(slots)? {
            Some((CompletionKind::Throw, value)) => self.throw_value(value)?,
            Some((CompletionKind::Return, value)) => return self.return_value(value),
            Some((CompletionKind::Jump(target), _)) => self.abrupt_jump(target)?,
            None => {}
        }
        Ok(None)
    }
}

fn positional_frame(reg_code: &RegCode, id: u32) -> TryFrame {
    let span = &reg_code.try_spans()[id as usize];
    let handler = &reg_code.try_handlers()[span.handler as usize];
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
