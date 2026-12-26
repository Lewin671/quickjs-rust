use qjs_ast::{BindingPattern, CatchClause, Stmt, VarKind};

use crate::{RuntimeError, Value};

use crate::bytecode::compiler::Compiler;
use crate::bytecode::compiler_lexical::{annex_b_blocked_names, catch_param_annex_b_blocked_names};
use crate::bytecode::ir::{CompletionSlots, EnterTryOp, Finalizer, Op};
use crate::bytecode::util::{stmts_contain_break_or_continue, stmts_write_completion_first};

/// Whether a block directly declares a `using`/`await using` resource (so its
/// scope needs an implicit disposal try/finally).
pub(in crate::bytecode) fn block_has_using(body: &[Stmt]) -> bool {
    body.iter().any(|stmt| {
        matches!(
            stmt,
            Stmt::VarDecl {
                kind: VarKind::Using | VarKind::AwaitUsing,
                ..
            }
        )
    })
}

pub(in crate::bytecode) fn block_has_await_using(body: &[Stmt]) -> bool {
    body.iter().any(|stmt| {
        matches!(
            stmt,
            Stmt::VarDecl {
                kind: VarKind::AwaitUsing,
                ..
            }
        )
    })
}

impl Compiler {
    pub(in crate::bytecode) fn finish_try(&mut self, enter: usize, region_end: usize) {
        if let Op::EnterTry(try_op) = &mut self.code[enter] {
            try_op.end = region_end;
        }
    }

    /// Compiles a block body in its own lexical scope. A block shares the
    /// enclosing completion register, so an empty block (or one of only
    /// declarations) leaves the previous statement's value in place.
    pub(in crate::bytecode) fn compile_block_body(
        &mut self,
        body: &[Stmt],
    ) -> Result<(), RuntimeError> {
        self.with_lexical_scope(|compiler| {
            let blocked = annex_b_blocked_names(body, compiler.strict);
            compiler.with_annex_b_blocked_function_names(&blocked, |compiler| {
                compiler.instantiate_block_declarations(body, &blocked)?;
                compiler.compile_statement_slice(body)?;
                for slot in compiler.current_lexical_slots_for_names(&blocked) {
                    compiler.emit(Op::ClearLocal(slot));
                }
                Ok(())
            })
        })
    }

    /// Each entry creates fresh lexical locations, even if an abrupt jump
    /// skipped the previous instance's normal-exit cleanup. Emit this at the
    /// block entry, before any reference/closure or function initialization;
    /// clearing on continue itself would incorrectly precede finally handlers.
    fn instantiate_block_declarations(
        &mut self,
        body: &[Stmt],
        names: &[String],
    ) -> Result<(), RuntimeError> {
        self.predeclare_current_scope_lexicals(body);
        for stmt in body {
            if let Stmt::FunctionDecl { name, .. } = stmt {
                self.declare_lexical_slot(name, true);
            }
        }
        for slot in self.current_lexical_slots_for_names(names) {
            self.emit(Op::ClearLocal(slot));
        }
        self.compile_hoisted_function_decls(body)
    }

    /// Compiles a block that declares `using` resources: opens a disposal scope,
    /// runs the body inside an implicit try whose finally disposes the
    /// resources LIFO on every completion path.
    pub(in crate::bytecode) fn compile_disposable_block(
        &mut self,
        body: &[Stmt],
    ) -> Result<(), RuntimeError> {
        self.compile_disposal_region(block_has_await_using(body), |compiler| {
            compiler.compile_block_body(body)
        })
    }

    /// Compiles a statement list (a script or function body -- no new lexical
    /// scope) wrapped in a disposal try/finally so its top-level `using`
    /// resources are disposed when the body exits on any path.
    pub(in crate::bytecode) fn compile_statements_with_disposal(
        &mut self,
        body: &[Stmt],
    ) -> Result<(), RuntimeError> {
        self.compile_disposal_region(block_has_await_using(body), |compiler| {
            body.iter().try_for_each(|stmt| compiler.compile_stmt(stmt))
        })
    }

    #[inline(never)]
    fn begin_disposal_region(&mut self) -> usize {
        self.emit(Op::EnterDisposableScope);
        let enter = self.emit(Op::EnterTry(Box::new(EnterTryOp {
            catch: None,
            finally: None,
            end: usize::MAX,
        })));
        self.disposable_scope_depth += 1;
        enter
    }

    #[inline(never)]
    fn end_disposal_region(&mut self, enter: usize, await_async: bool) {
        self.emit(Op::ExitTry);
        let region_end = self.code.len();
        let finalizer = self.enter_finalizer_normally();
        if await_async {
            self.compile_async_disposal_loop(finalizer.completion);
        } else {
            self.emit(Op::DisposeScope(finalizer.completion));
        }
        self.end_finalizer(finalizer);
        if let Op::EnterTry(try_op) = &mut self.code[enter] {
            try_op.finally = Some(finalizer);
        }
        self.finish_try(enter, region_end);
    }

    /// Opens a disposal scope and runs `body` inside the protected region
    /// whose finally disposes the scope's resources.
    #[inline]
    pub(in crate::bytecode) fn compile_disposal_region(
        &mut self,
        await_async: bool,
        body: impl FnOnce(&mut Self) -> Result<(), RuntimeError>,
    ) -> Result<(), RuntimeError> {
        let enter = self.begin_disposal_region();
        let body_result = body(self);
        self.disposable_scope_depth -= 1;
        body_result?;
        self.end_disposal_region(enter, await_async);
        Ok(())
    }

    /// Starts a finalizer that the preceding code falls into: records the
    /// normal completion, then lands every abrupt entry.
    fn enter_finalizer_normally(&mut self) -> Finalizer {
        let normal = self.const_slot(Value::boolean(false));
        self.emit(Op::LoadConst(normal));
        let store = self.emit(Op::StoreLocal(usize::MAX));
        let finalizer = self.begin_finalizer();
        self.code[store] = Op::StoreLocal(finalizer.completion.kind());
        finalizer
    }

    /// Disposes an `await using` scope one await at a time: each async
    /// dispose result is awaited before the next resource is disposed, and
    /// the await sits in its own catch region so a rejection is chained into
    /// the finalizer's completion while disposal carries on.
    fn compile_async_disposal_loop(&mut self, completion: CompletionSlots) {
        let awaited = self.temp_local("dispose_awaited");
        let step = self.emit(Op::DisposeAsyncStep(completion));
        let done = self.emit(Op::JumpIfFalse(usize::MAX));
        self.emit(Op::Pop);
        self.emit(Op::StoreLocal(awaited));
        let enter = self.emit(Op::EnterTry(Box::new(EnterTryOp {
            catch: None,
            finally: None,
            end: usize::MAX,
        })));
        self.emit(Op::LoadLocal(awaited));
        self.emit(Op::Await);
        self.emit(Op::Pop);
        self.emit(Op::ExitTry);
        self.emit(Op::Jump(step));
        let catch_target = self.code.len();
        self.emit(Op::DisposeAsyncRejected(completion));
        self.emit(Op::ExitTry);
        self.emit(Op::Jump(step));
        let done_target = self.code.len();
        self.emit(Op::Pop);
        self.emit(Op::Pop);
        if let Op::EnterTry(try_op) = &mut self.code[enter] {
            try_op.catch = Some(catch_target);
        }
        self.finish_try(enter, done_target);
        self.patch_jump(done, done_target);
    }

    pub(in crate::bytecode) fn compile_try(
        &mut self,
        block: &[Stmt],
        handler: Option<&CatchClause>,
        finalizer: Option<&[Stmt]>,
    ) -> Result<(), RuntimeError> {
        // The try statement's completion is UpdateEmpty(B or C, undefined)
        // (ES2025 14.15.3), so the protected block and the catch block share
        // the enclosing register after resetting it. Only the finally block,
        // whose normal completion must not replace that value, gets its own.
        if !stmts_write_completion_first(block) {
            self.reset_completion();
        }
        let enter = self.emit(Op::EnterTry(Box::new(EnterTryOp {
            catch: None,
            finally: None,
            end: usize::MAX,
        })));
        if block_has_using(block) {
            self.compile_disposable_block(block)?;
        } else {
            self.with_lexical_scope(|compiler| compiler.compile_try_body(block))?;
        }
        self.emit(Op::ExitTry);

        let normal_jump = self.emit(Op::Jump(usize::MAX));
        let catch_target = match handler {
            Some(handler) => Some(self.compile_catch(handler)?),
            None => None,
        };

        // The catch body falls into this point, and the protected block jumps
        // to it: the finalizer's normal entry, or the end of the statement.
        let completed = self.code.len();
        let finalizer = match finalizer {
            Some(finalizer) => Some(self.compile_finally(finalizer)?),
            None => None,
        };

        if let Op::EnterTry(try_op) = &mut self.code[enter] {
            try_op.catch = catch_target;
            try_op.finally = finalizer;
        }
        self.patch_jump(normal_jump, completed);
        self.finish_try(enter, completed);
        Ok(())
    }

    fn compile_try_body(&mut self, body: &[Stmt]) -> Result<(), RuntimeError> {
        let blocked = annex_b_blocked_names(body, self.strict);
        self.with_annex_b_blocked_function_names(&blocked, |compiler| {
            compiler.instantiate_block_declarations(body, &blocked)?;
            for stmt in body {
                compiler.compile_stmt(stmt)?;
            }
            Ok(())
        })
    }

    /// Compiles a catch clause and returns its entry. Like every other lexical
    /// scope, the clause clears its own bindings on entry, so no exit, normal
    /// or abrupt, has cleanup to do: a closure keeps the cell of its own entry
    /// and a pattern default cannot read the previous entry's values.
    fn compile_catch(&mut self, handler: &CatchClause) -> Result<usize, RuntimeError> {
        let target = self.code.len();
        // The catch block's completion replaces the protected block's, so
        // the shared register starts over from `undefined` once the thrown
        // value is bound.
        let reset = !stmts_write_completion_first(&handler.body);
        let Some(param) = &handler.param else {
            self.emit(Op::Pop);
            if reset {
                self.reset_completion();
            }
            self.compile_block_body(&handler.body)?;
            self.emit(Op::ExitTry);
            return Ok(target);
        };
        self.with_scope_kind(crate::binding::ScopeKind::Catch, |compiler| {
            compiler.compile_catch_param(param)?;
            if reset {
                compiler.reset_completion();
            }
            let blocked = catch_param_annex_b_blocked_names(Some(param));
            compiler.with_annex_b_blocked_function_names(&blocked, |compiler| {
                compiler.compile_block_body(&handler.body)
            })
        })?;
        self.emit(Op::ExitTry);
        Ok(target)
    }

    /// Binds the thrown value on the stack to the catch parameter pattern.
    fn compile_catch_param(&mut self, param: &BindingPattern) -> Result<(), RuntimeError> {
        for name in param.names() {
            let slot = self.declare_lexical_slot(&name, true);
            self.emit(Op::ClearLocal(slot));
        }
        if let BindingPattern::Identifier { name, .. } = param {
            let slot = self.declare_lexical_slot(name, true);
            self.locals[slot].catch_binding = true;
            self.emit(Op::StoreLocal(slot));
            return Ok(());
        }
        self.compile_binding_initializer(param, VarKind::Let)
    }

    fn compile_finally(&mut self, body: &[Stmt]) -> Result<Finalizer, RuntimeError> {
        // A finally block that completes normally yields the completion it
        // interrupted, so its statements must not touch the shared register.
        // Its own value matters only to a break/continue leaving it, which
        // carries it from a register of its own to the jump's target.
        let register = (self.completion.is_some() && stmts_contain_break_or_continue(body))
            .then(|| self.temp_local("finally_result"));
        let finalizer = self.enter_finalizer_normally();
        self.with_completion(register, |compiler| {
            // Every entry (normal, thrown, returned or jumped) starts over.
            compiler.reset_completion();
            compiler.with_lexical_scope(|compiler| compiler.compile_try_body(body))
        })?;
        self.end_finalizer(finalizer);
        Ok(finalizer)
    }
}
