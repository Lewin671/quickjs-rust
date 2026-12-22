//! Abrupt completions unwind protected regions only when their destination exits
//! the region. Each running finalizer owns a separate completion, so nested
//! catches/finalizers and suspension cannot consume or overwrite an outer one.
use crate::{RuntimeError, Value, error_value};

use super::{ir::CatchScope, vm::Vm};

#[derive(Clone)]
struct CodeRegion {
    start: usize,
    end: usize,
}

impl CodeRegion {
    fn contains(&self, target: usize) -> bool {
        self.start <= target && target < self.end
    }
}

#[derive(Clone)]
pub(super) struct TryFrame {
    region: CodeRegion,
    catch: Option<usize>,
    finally: Option<usize>,
    catch_scope: Option<CatchScope>,
    cleanup_slots: Vec<usize>,
    catch_scope_active: bool,
    base_reg: u16,
    /// Depth of the with-object stack when this try region was entered, so an
    /// exception unwinds any `with` scopes opened inside the protected region.
    with_depth: usize,
    class_depth: usize,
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
        catch_scope: Option<CatchScope>,
        cleanup_slots: Vec<usize>,
    ) {
        debug_assert!(end != usize::MAX, "unpatched protected region");
        let start = self.ip();
        let cold = self.cold_mut();
        let with_depth = cold.with_stack.len();
        let class_depth = cold.class_regions.len();
        cold.try_stack.push(TryFrame {
            region: CodeRegion { start, end },
            catch,
            finally,
            catch_scope,
            cleanup_slots,
            catch_scope_active: false,
            base_reg,
            with_depth,
            class_depth,
        });
    }

    /// Leaves the innermost run-time region. A catch parameter is cleared by
    /// the `ClearLocal`s the compiler emits after this marker.
    pub(super) fn exit_try(&mut self) {
        self.cold_mut().try_stack.pop();
    }

    /// Whether an error raised at the current instruction has a live handler.
    pub(super) fn has_try_handler(&self) -> bool {
        let reg_code = &self.current_bytecode().reg_code;
        if reg_code.positional_try {
            return self
                .ip()
                .checked_sub(1)
                .is_some_and(|pc| reg_code.innermost_try_span(pc).is_some());
        }
        !self.try_stack_is_empty()
    }

    /// The live handler frames, outermost first. Positional code rebuilds them
    /// from the span table at the instruction that just ran (`ip` is committed
    /// past it, including for a popped callee and a resumed `yield`); the
    /// unwind consumes them and nothing is stored. Otherwise they are the
    /// run-time stack, which [`Self::restore_try_frames`] puts back.
    fn take_try_frames(&mut self) -> Vec<TryFrame> {
        let reg_code = &self.current_bytecode().reg_code;
        if !reg_code.positional_try {
            return self
                .cold_opt_mut()
                .map(|cold| std::mem::take(&mut cold.try_stack))
                .unwrap_or_default();
        }
        let Some(pc) = self.ip().checked_sub(1) else {
            return Vec::new();
        };
        let mut span = reg_code.innermost_try_span(pc);
        let (with_depth, class_depth) = self.cold().map_or((0, 0), |cold| {
            (cold.with_stack.len(), cold.class_regions.len())
        });
        let mut frames = Vec::new();
        while let Some(id) = span {
            let entry = reg_code.try_spans[id];
            let handler = &reg_code.try_handlers[entry.handler as usize];
            frames.push(TryFrame {
                region: CodeRegion {
                    start: handler.start,
                    end: handler.end,
                },
                catch: if entry.catch_active {
                    None
                } else {
                    handler.catch
                },
                finally: handler.finally,
                catch_scope: handler.catch_scope.clone(),
                cleanup_slots: handler.cleanup_slots.to_vec(),
                catch_scope_active: entry.catch_active,
                base_reg: handler.base_reg,
                with_depth,
                class_depth,
            });
            span = (entry.parent != crate::bytecode::reg_code::NO_TRY_SPAN)
                .then_some(entry.parent as usize);
        }
        frames.reverse();
        frames
    }

    fn restore_try_frames(&mut self, frames: Vec<TryFrame>) {
        if self.current_bytecode().reg_code.positional_try {
            return;
        }
        if frames.is_empty() && self.cold().is_none() {
            return;
        }
        self.cold_mut().try_stack = frames;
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

    /// Releases what leaving `frame` abruptly owns: its operand registers,
    /// `with` scopes and class regions opened inside it, its lexical
    /// bindings, and a catch parameter that was bound.
    fn leave_frame(&mut self, frame: &TryFrame) -> Result<(), RuntimeError> {
        self.clear_regs_from(frame.base_reg as usize);
        if let Some(cold) = self.cold_opt_mut() {
            cold.with_stack.truncate(frame.with_depth);
        }
        self.restore_class_depth(frame.class_depth);
        self.cleanup_slots(&frame.cleanup_slots)?;
        self.cleanup_catch_scope(frame.catch_scope_active, frame.catch_scope.clone())
    }

    pub(super) fn throw_value(&mut self, value: Value) -> Result<(), RuntimeError> {
        let mut frames = self.take_try_frames();
        let result = self.throw_through(&mut frames, value);
        self.restore_try_frames(frames);
        result
    }

    /// Routes `value` to the innermost frame's catch, else through its
    /// finalizer, else to the next frame out. Fresh abrupt state is staged
    /// separately from active finalizers; only routing outside a finalizer
    /// discards its saved completion.
    fn throw_through(
        &mut self,
        frames: &mut Vec<TryFrame>,
        value: Value,
    ) -> Result<(), RuntimeError> {
        loop {
            let Some(frame) = frames.last_mut() else {
                self.clear_temp_regs();
                self.discard_finalizers();
                return Err(RuntimeError {
                    thrown: Some(Box::new(value.clone())),
                    message: format!("throw statement executed: {}", error_value(value)),
                });
            };
            let catch = frame.catch.take();
            if catch.is_some() {
                frame.catch_scope_active = true;
            }
            let base_reg = frame.base_reg;
            let with_depth = frame.with_depth;
            let class_depth = frame.class_depth;
            let cleanup_slots = catch.is_some().then(|| frame.cleanup_slots.clone());
            self.clear_regs_from(base_reg as usize);
            self.restore_class_depth(class_depth);
            if let Some(catch) = catch {
                if let Some(cold) = self.cold_opt_mut() {
                    cold.with_stack.truncate(with_depth);
                }
                self.cleanup_slots(
                    cleanup_slots
                        .as_deref()
                        .expect("catch frames must retain their cleanup slots"),
                )?;
                self.write_reg(base_reg, value);
                self.unwind_finalizers(catch);
                self.set_ip(catch);
                return Ok(());
            }

            let frame = frames.pop().expect("frame just inspected");
            self.leave_frame(&frame)?;
            if let Some(finally) = frame.finally {
                self.stage_abrupt(PendingAbrupt::Throw(value));
                self.unwind_finalizers(finally);
                self.set_ip(finally);
                return Ok(());
            }
        }
    }

    pub(super) fn return_value(&mut self, value: Value) -> Result<Option<Value>, RuntimeError> {
        let mut frames = self.take_try_frames();
        let result = self.return_through(&mut frames, value);
        self.restore_try_frames(frames);
        result
    }

    fn return_through(
        &mut self,
        frames: &mut Vec<TryFrame>,
        value: Value,
    ) -> Result<Option<Value>, RuntimeError> {
        while let Some(frame) = frames.pop() {
            self.leave_frame(&frame)?;
            if let Some(finally) = frame.finally {
                self.stage_abrupt(PendingAbrupt::Return(value));
                self.unwind_finalizers(finally);
                self.set_ip(finally);
                return Ok(None);
            }
        }
        self.clear_temp_regs();
        self.discard_finalizers();
        Ok(Some(value))
    }

    /// A `return` no handler's finalizer can observe: positional code emits
    /// plain `Return` only where the live frames have no finalizer, so there
    /// is nothing to unwind and the frame's teardown releases its bindings.
    pub(super) fn return_unobserved(&mut self, value: Value) -> Value {
        self.clear_temp_regs();
        self.discard_finalizers();
        value
    }

    /// Resume jumps through every exited region, retaining enclosing regions
    /// whose body/catch still contains the target (e.g. a loop inside a try).
    pub(super) fn abrupt_jump(&mut self, target: usize) -> Result<(), RuntimeError> {
        let mut frames = self.take_try_frames();
        let result = self.jump_through(&mut frames, target);
        self.restore_try_frames(frames);
        result
    }

    fn jump_through(
        &mut self,
        frames: &mut Vec<TryFrame>,
        target: usize,
    ) -> Result<(), RuntimeError> {
        while frames
            .last()
            .is_some_and(|frame| !frame.region.contains(target))
        {
            let frame = frames.pop().expect("exited region");
            self.leave_frame(&frame)?;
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

    fn cleanup_catch_scope(
        &mut self,
        active: bool,
        scope: Option<CatchScope>,
    ) -> Result<(), RuntimeError> {
        if !active {
            return Ok(());
        }
        match scope {
            Some(CatchScope::Clear { slots }) => {
                for slot in slots {
                    self.clear_local(slot)?;
                }
                Ok(())
            }
            None => Ok(()),
        }
    }

    fn cleanup_slots(&mut self, slots: &[usize]) -> Result<(), RuntimeError> {
        for slot in slots {
            self.clear_local(*slot)?;
        }
        Ok(())
    }
}
