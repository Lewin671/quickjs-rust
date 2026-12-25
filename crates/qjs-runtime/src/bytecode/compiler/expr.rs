//! Expression lowering (`compile_expr`), optional chains, and the `if`,
//! `while`, `do`-`while` and `for` statements.
//!
//! A loop opens a fresh per-iteration scope only when its body both
//! declares a lexical binding and creates a closure that could capture it;
//! every other loop keeps one environment.

use std::rc::Rc;

use qjs_ast::{AssignmentOp, BinaryOp, Expr, ForInit, Literal, Stmt, UnaryOp, VarKind};

use crate::{
    JsString, RuntimeError, Value,
    function::{collect_function_local_names, is_strict_function_body},
};

use crate::bytecode::compiler::Compiler;
use crate::bytecode::compiler_lexical::{for_init_lexical_names, stmt_declares_capturable_lexical};
use crate::bytecode::ir::{Op, PropertyNameId};
use crate::bytecode::util::{parse_number_literal, stmt_writes_completion_first};

enum PostfixChainStep<'a> {
    Member(&'a qjs_ast::MemberProperty),
    Call(&'a [qjs_ast::CallArgument]),
    TaggedTemplate {
        cooked: &'a [Option<String>],
        raw: &'a [String],
        expressions: &'a [Expr],
    },
}

struct PostfixChainEntry<'a> {
    kind: PostfixChainStep<'a>,
    optional: bool,
}

impl Compiler {
    pub(in crate::bytecode) fn compile_if(
        &mut self,
        test: &Expr,
        consequent: &Stmt,
        alternate: Option<&Stmt>,
    ) -> Result<(), RuntimeError> {
        self.compile_expr(test)?;
        let else_jump = self.emit(Op::JumpIfFalse(usize::MAX));
        self.emit(Op::Pop);
        self.compile_if_clause_stmt(consequent)?;
        let end_jump = self.emit(Op::Jump(usize::MAX));
        let else_target = self.code.len();
        self.patch_jump(else_jump, else_target);
        self.emit(Op::Pop);
        match alternate {
            Some(alternate) => self.compile_if_clause_stmt(alternate)?,
            // A false test without an else completes with `undefined`.
            None => self.reset_completion(),
        }
        let end_target = self.code.len();
        self.patch_jump(end_jump, end_target);
        Ok(())
    }

    /// Compiles one `if` arm, whose completion is UpdateEmpty(C, undefined).
    fn compile_if_clause_stmt(&mut self, stmt: &Stmt) -> Result<(), RuntimeError> {
        if !stmt_writes_completion_first(stmt) {
            self.reset_completion();
        }
        if let Stmt::FunctionDecl { name, .. } = stmt {
            if self.annex_b_function_name_blocked(name) {
                return Ok(());
            }
            return self.with_scope_kind(crate::binding::ScopeKind::Block, |compiler| {
                compiler.with_annex_b_blocked_function_names(
                    std::slice::from_ref(name),
                    |compiler| {
                        compiler.compile_function_decl(stmt)?;
                        compiler.emit_annex_b_function_copy(stmt);
                        Ok(())
                    },
                )
            });
        }
        self.compile_stmt(stmt)
    }

    pub(in crate::bytecode) fn compile_while(
        &mut self,
        test: &Expr,
        body: &Stmt,
    ) -> Result<(), RuntimeError> {
        self.reset_completion();
        let loop_start = self.code.len();
        self.compile_expr(test)?;
        let exit_jump = self.emit(Op::JumpIfFalse(usize::MAX));
        self.emit(Op::Pop);
        self.push_loop();
        let body_start = self.code.len();
        self.compile_stmt(body)?;
        let context = self.pop_loop();
        // A `continue` (and the fall-through after the body) must pass through
        // the per-iteration environment refresh, so the refresh — when needed —
        // becomes the continue target rather than the loop top.
        let continue_target = self.emit_loop_iteration_scope(body, body_start, loop_start);
        self.emit(Op::Jump(loop_start));
        self.land_continues(&context, continue_target);
        let exit = self.code.len();
        self.patch_jump(exit_jump, exit);
        self.emit(Op::Pop);
        self.land_breaks(&context);
        Ok(())
    }

    /// Emits a per-iteration captured-environment refresh for `while`/`do`-`while`
    /// loops whose body declares lexical bindings captured by a closure, so each
    /// iteration's closures capture that iteration's bindings. Returns the
    /// continue target: the refresh instruction when one is emitted, otherwise
    /// `fallback` (the loop's normal continue point). `for`-head loops re-home
    /// their head slots through the existing `iteration_slots` path instead.
    fn emit_loop_iteration_scope(
        &mut self,
        body: &Stmt,
        body_start: usize,
        fallback: usize,
    ) -> usize {
        if !self.loop_body_needs_iteration_scope(body, body_start) {
            return fallback;
        }
        let target = self.code.len();
        self.emit(Op::FreshIterationScope(Vec::new()));
        target
    }

    /// Whether each iteration of a loop with the given `body` (compiled from
    /// `body_start` onward in `self.code`) needs a fresh captured environment:
    /// the body both declares a lexical binding and creates a closure that
    /// could capture it. Loops that create no closure, or whose body declares
    /// no lexical, keep the single shared environment to avoid a per-iteration
    /// clone on the hot path.
    fn loop_body_needs_iteration_scope(&self, body: &Stmt, body_start: usize) -> bool {
        stmt_declares_capturable_lexical(body)
            && self.code[body_start..].iter().any(|op| {
                matches!(
                    op,
                    Op::NewFunction { .. }
                        | Op::NewClass { .. }
                        | Op::CallDirectEval { .. }
                        | Op::CallDirectEvalSpread { .. }
                )
            })
    }

    pub(in crate::bytecode) fn compile_do_while(
        &mut self,
        body: &Stmt,
        test: &Expr,
    ) -> Result<(), RuntimeError> {
        self.reset_completion();
        let loop_start = self.code.len();
        self.push_loop();
        let body_start = self.code.len();
        self.compile_stmt(body)?;
        let context = self.pop_loop();
        // The refresh (when needed) sits before the test so both the
        // fall-through and a `continue` (which targets the test) run it.
        let test_start = self.code.len();
        let continue_target = self.emit_loop_iteration_scope(body, body_start, test_start);
        self.compile_expr(test)?;
        let exit_jump = self.emit(Op::JumpIfFalse(usize::MAX));
        self.emit(Op::Pop);
        self.emit(Op::Jump(loop_start));
        self.land_continues(&context, continue_target);
        let exit = self.code.len();
        self.patch_jump(exit_jump, exit);
        self.emit(Op::Pop);
        self.land_breaks(&context);
        Ok(())
    }

    pub(in crate::bytecode) fn compile_for(
        &mut self,
        init: Option<&ForInit>,
        test: Option<&Expr>,
        update: Option<&Expr>,
        body: &Stmt,
    ) -> Result<(), RuntimeError> {
        if matches!(
            init,
            Some(ForInit::VarDecl {
                kind: VarKind::Let | VarKind::Const | VarKind::Using | VarKind::AwaitUsing,
                ..
            })
        ) {
            return self.with_scope_kind(crate::binding::ScopeKind::Loop, |compiler| {
                compiler.compile_for_scoped(init, test, update, body)
            });
        }
        self.compile_for_scoped(init, test, update, body)
    }

    fn compile_for_scoped(
        &mut self,
        init: Option<&ForInit>,
        test: Option<&Expr>,
        update: Option<&Expr>,
        body: &Stmt,
    ) -> Result<(), RuntimeError> {
        if for_init_has_using(init) {
            // The loop's `using` resources are disposed when the loop exits.
            return self.compile_disposal_region(for_init_has_await_using(init), |compiler| {
                compiler.compile_for_from_init(init, test, update, body)
            });
        }
        self.compile_for_from_init(init, test, update, body)
    }

    fn compile_for_from_init(
        &mut self,
        init: Option<&ForInit>,
        test: Option<&Expr>,
        update: Option<&Expr>,
        body: &Stmt,
    ) -> Result<(), RuntimeError> {
        let mut init_created_closure = false;
        if let Some(init) = init {
            let init_start = self.code.len();
            self.compile_for_init(init)?;
            init_created_closure = self.code[init_start..].iter().any(|op| {
                matches!(
                    op,
                    Op::NewFunction { .. }
                        | Op::NewClass { .. }
                        | Op::CallDirectEval { .. }
                        | Op::CallDirectEvalSpread { .. }
                )
            });
            self.emit(Op::Pop);
        }
        self.compile_for_loop_after_init(init, test, update, body, init_created_closure)
    }

    /// Returns the numeric bound of a counted-loop test whose right operand is
    /// a plain numeric literal, e.g. `index < 1000`. The literal is invariant,
    /// so evaluating it once before the loop is observably identical.
    fn hoistable_numeric_loop_bound(&self, test: &Expr) -> Option<f64> {
        let Expr::Binary {
            left, op, right, ..
        } = test
        else {
            return None;
        };
        // Only the ascending `<` form is normalized; every other comparison
        // keeps its literal in place.
        if !matches!(op, BinaryOp::Lt) {
            return None;
        }
        let Expr::Identifier { name, .. } = left.as_ref() else {
            return None;
        };
        let slot = self.resolve_identifier_load_slot(name);
        if slot.is_none() || self.identifier_needs_with_resolution(slot) || self.inside_with() {
            return None;
        }
        let Expr::Literal(Literal::Number { raw, .. }) = right.as_ref() else {
            return None;
        };
        parse_number_literal(raw).ok()
    }

    fn compile_for_loop_after_init(
        &mut self,
        init: Option<&ForInit>,
        test: Option<&Expr>,
        update: Option<&Expr>,
        body: &Stmt,
        init_created_closure: bool,
    ) -> Result<(), RuntimeError> {
        self.reset_completion();
        let blocked = init.map_or_else(Vec::new, for_init_lexical_names);
        let iteration_slots: Vec<usize> = if matches!(
            init,
            Some(ForInit::VarDecl {
                kind: VarKind::Let | VarKind::Const | VarKind::Using | VarKind::AwaitUsing,
                ..
            })
        ) {
            blocked
                .iter()
                .filter_map(|name| self.resolve_local_slot(name))
                .collect()
        } else {
            Vec::new()
        };
        if !iteration_slots.is_empty() && init_created_closure {
            // `for (let ...; test; update)` creates the first per-iteration
            // environment after evaluating the initializer and before the
            // first test/body evaluation. Closures created by the initializer
            // keep the initializer environment; test/body/update closures use
            // this first iteration environment.
            self.emit(Op::FreshIterationScope(iteration_slots.clone()));
        }
        // A counted loop whose bound is a numeric literal reads that literal
        // out of the constant pool on every iteration. Materializing it into a
        // compiler temporary before the loop makes the bound a plain local
        // read: one fewer pool access per iteration, and the same header
        // bytecode as `i < limit`, which is the bound form the dense
        // numeric-mutation plan accepts (`DynamicLimit::LocalNumber`).
        let hoisted_limit_slot = test
            .and_then(|test| self.hoistable_numeric_loop_bound(test))
            .map(|bound| {
                let slot = self.temp_local("loop_limit");
                let constant = self.const_slot(Value::number(bound));
                self.emit(Op::LoadConst(constant));
                self.emit(Op::StoreLocal(slot));
                slot
            });
        let loop_start = self.code.len();
        let exit_jump = if let Some(test) = test {
            match (hoisted_limit_slot, test) {
                (Some(limit_slot), Expr::Binary { left, op, .. }) => {
                    self.compile_expr(left)?;
                    self.emit(Op::LoadLocal(limit_slot));
                    self.emit(Op::Binary(*op));
                }
                _ => self.compile_expr(test)?,
            }
            let jump = self.emit(Op::JumpIfFalse(usize::MAX));
            self.emit(Op::Pop);
            Some(jump)
        } else {
            None
        };
        let body_start = self.code.len();
        self.with_annex_b_blocked_function_names(&blocked, |compiler| {
            compiler.push_loop();
            compiler.compile_stmt(body)
        })?;
        let context = self.pop_loop();
        let update_start = self.code.len();
        if !iteration_slots.is_empty() {
            // A lexical for-head already refreshes the captured environment each
            // iteration, which also covers lexicals declared in the body.
            self.emit(Op::FreshIterationScope(iteration_slots));
        } else if self.loop_body_needs_iteration_scope(body, body_start) {
            // A non-lexical head (`for(var ...)`, `for(;;)`) still needs a fresh
            // environment when the body declares captured lexicals.
            self.emit(Op::FreshIterationScope(Vec::new()));
        }
        if let Some(update) = update {
            if !self.compile_discarded_expression(update)? {
                self.compile_expr(update)?;
                self.emit(Op::Pop);
            }
        }
        self.emit(Op::Jump(loop_start));
        self.land_continues(&context, update_start);
        let exit = self.code.len();
        if let Some(exit_jump) = exit_jump {
            self.patch_jump(exit_jump, exit);
            self.emit(Op::Pop);
        }
        let cleanup_slots = self.current_lexical_slots_for_names(&blocked);
        self.land_loop_exit(&cleanup_slots, &context);
        Ok(())
    }

    fn compile_for_init(&mut self, init: &ForInit) -> Result<(), RuntimeError> {
        match init {
            ForInit::Expr(expr) => self.compile_expr(expr),
            ForInit::VarDecl {
                kind, declarations, ..
            } => {
                for declaration in declarations {
                    for name in declaration.binding.names() {
                        let slot = self.declare_var_kind_slot(&name, *kind);
                        if matches!(
                            kind,
                            VarKind::Let | VarKind::Const | VarKind::Using | VarKind::AwaitUsing
                        ) {
                            self.emit(Op::ClearLocal(slot));
                        }
                    }
                    if let Some(init) = &declaration.init {
                        if let Some((name, slot, object_slot)) =
                            self.resolve_var_initializer_with_target(&declaration.binding, *kind)
                        {
                            self.compile_declaration_init(&declaration.binding, init)?;
                            self.emit(Op::StoreResolvedIdentWith {
                                name,
                                slot,
                                object_slot,
                                is_strict: self.strict,
                            });
                            continue;
                        }
                        let reference = if *kind == VarKind::Var {
                            if let qjs_ast::BindingPattern::Identifier { name, .. } =
                                &declaration.binding
                            {
                                Some(self.begin_reference(name))
                            } else {
                                None
                            }
                        } else {
                            None
                        };
                        self.compile_declaration_init(&declaration.binding, init)?;
                        if self.disposable_scope_depth > 0 {
                            match kind {
                                VarKind::Using => {
                                    self.emit(Op::RegisterDisposable);
                                }
                                VarKind::AwaitUsing => {
                                    self.emit(Op::RegisterAsyncDisposable);
                                }
                                _ => {}
                            }
                        }
                        self.compile_binding_initializer(&declaration.binding, *kind)?;
                        if let Some(reference) = reference {
                            self.finish_reference(reference, None, self.code.len() - 1);
                        }
                    } else {
                        self.compile_binding_uninitialized(&declaration.binding, *kind)?;
                    }
                }
                self.emit_load_undefined();
                Ok(())
            }
        }
    }

    pub(in crate::bytecode) fn compile_expr(&mut self, expr: &Expr) -> Result<(), RuntimeError> {
        self.with_compile_depth(|this| this.compile_expr_inner(expr))
    }

    fn compile_expr_inner(&mut self, expr: &Expr) -> Result<(), RuntimeError> {
        match expr {
            Expr::Literal(literal) => self.compile_literal(literal),
            Expr::Identifier { name, .. } => {
                let reference_slot = self.resolve_local_slot(name);
                let load_slot = self.resolve_identifier_load_slot(name);
                if self.identifier_needs_with_resolution(reference_slot) {
                    self.emit(Op::LoadIdentWith {
                        name: name.clone(),
                        slot: load_slot,
                        is_strict: self.strict,
                    });
                } else if let Some(slot) = load_slot {
                    self.emit(Op::LoadLocal(slot));
                } else {
                    self.emit(Op::LoadGlobal(name.clone()));
                }
                Ok(())
            }
            Expr::This { .. } => {
                self.emit(Op::LoadThis);
                Ok(())
            }
            Expr::Sequence { expressions, .. } => self.compile_sequence(expressions),
            Expr::Unary {
                op: UnaryOp::Typeof,
                argument,
                ..
            } => self.compile_typeof(argument),
            Expr::Unary {
                op: UnaryOp::Delete,
                argument,
                ..
            } => self.compile_delete(argument),
            Expr::Unary { op, argument, .. } => {
                if let Some(value) = try_eval_const_expr(expr)? {
                    let slot = self.const_slot(value);
                    self.emit(Op::LoadConst(slot));
                    return Ok(());
                }
                self.compile_expr(argument)?;
                self.emit(Op::Unary(*op));
                Ok(())
            }
            Expr::Binary {
                left, op, right, ..
            } => self.compile_binary(left, *op, right),
            Expr::Template {
                parts, expressions, ..
            } => self.compile_template(parts, expressions),
            Expr::TaggedTemplate {
                tag,
                cooked,
                raw,
                expressions,
                ..
            } => {
                if Self::postfix_chain_needs_flattening(tag) {
                    self.compile_postfix_chain(expr)
                } else {
                    self.compile_tagged_template(tag, cooked, raw, expressions)
                }
            }
            Expr::Conditional {
                test,
                consequent,
                alternate,
                ..
            } => self.compile_conditional(test, consequent, alternate),
            Expr::Assignment {
                target,
                op: AssignmentOp::Assign,
                value,
                ..
            } => self.compile_assign(target, value),
            Expr::Assignment {
                target, op, value, ..
            } => self.compile_compound_assign(target, *op, value),
            Expr::Update {
                target, op, prefix, ..
            } => self.compile_update(target, *op, *prefix),
            Expr::Array { elements, .. } => self.compile_array(elements),
            Expr::Object { properties, .. } => self.compile_object(properties),
            Expr::Call {
                callee, arguments, ..
            } => {
                if Self::postfix_chain_needs_flattening(callee) {
                    self.compile_postfix_chain(expr)
                } else {
                    self.compile_call(callee, arguments)
                }
            }
            Expr::New {
                callee,
                arguments,
                span,
            } => self.compile_new(callee, arguments, *span),
            Expr::NewTarget { .. } => {
                self.emit(Op::LoadNewTarget);
                Ok(())
            }
            Expr::Function {
                name,
                params,
                body,
                constructable,
                lexical_this,
                lexical_arguments,
                is_generator,
                is_async,
                span,
                ..
            } => {
                let source_text = self.function_source_text(*span);
                let is_strict = self.strict || is_strict_function_body(body);
                let local_names =
                    collect_function_local_names(name.as_ref(), params, body, !lexical_arguments);
                let (mut bytecode, lexical_captures) = self.compile_nested_function_body(
                    params,
                    body,
                    is_strict,
                    *is_generator,
                    *is_async,
                    &local_names,
                    !*lexical_arguments,
                    name.as_deref(),
                )?;

                // A self binding is retained for a direct/static descendant
                // reference or potential dynamic resolution. Merely creating
                // an unrelated closure does not expose that name.
                let needs_name_binding = name.as_deref().is_some_and(|name| {
                    bytecode.has_dynamic_scope_tree()
                        || bytecode.uses_local_binding(name)
                        || bytecode.references_free_name_tree(name)
                });
                if needs_name_binding {
                    bytecode.binding_plan.self_name = name
                        .as_ref()
                        .map(|name| crate::binding::FunctionNamePlan::compile(name.clone()));
                }
                self.emit(Op::NewFunction {
                    name: name.as_deref().map(JsString::from),
                    has_name_binding: needs_name_binding,
                    params: Rc::new(params.clone()),
                    local_names: Rc::new(local_names),
                    lexical_captures,
                    bytecode: Rc::new(bytecode),
                    // A generator or async function is never constructable.
                    constructable: *constructable && !*is_generator && !*is_async,
                    is_strict,
                    lexical_this: *lexical_this,
                    lexical_arguments: *lexical_arguments,
                    is_generator: *is_generator,
                    is_async: *is_async,
                    source_text,
                });
                Ok(())
            }
            Expr::Class { name, body, .. } => self.compile_class_expression(name.as_deref(), body),
            Expr::Member {
                object, property, ..
            } => {
                if Self::is_postfix_chain_node(object) {
                    return self.compile_postfix_chain(expr);
                }
                if matches!(object.as_ref(), Expr::Super { .. }) {
                    return self.compile_super_member(property);
                }
                self.compile_expr(object)?;
                if let qjs_ast::MemberProperty::Private(name) = property {
                    self.emit(Op::GetPrivate(name.clone()));
                } else {
                    self.compile_member_get(property)?;
                }
                Ok(())
            }
            Expr::OptionalMember { .. } | Expr::OptionalCall { .. } => {
                self.compile_postfix_chain(expr)
            }
            Expr::PrivateIn { name, object, .. } => {
                self.compile_expr(object)?;
                self.emit(Op::PrivateIn(name.clone()));
                Ok(())
            }
            Expr::Yield {
                argument, delegate, ..
            } => {
                if *delegate {
                    // `yield* expr` delegates to the iterable produced by
                    // `expr` (ES2023 14.4.14). The whole delegation algorithm
                    // (iterator-get, next/return/throw forwarding, and outer
                    // suspension on each inner result) lives in the VM op so
                    // the suspend/resume snapshot stays a plain re-entry point.
                    match argument {
                        Some(argument) => self.compile_expr(argument)?,
                        None => self.emit_load_undefined(),
                    }
                    let iterator_slot = self.temp_local("yield_delegate_iterator");
                    let next_slot = self.temp_local("yield_delegate_next");
                    self.emit(Op::YieldDelegate {
                        iterator_slot,
                        next_slot,
                        async_delegate: self.async_generator_body,
                    });
                    return Ok(());
                }
                match argument {
                    Some(argument) => self.compile_expr(argument)?,
                    None => self.emit_load_undefined(),
                }
                self.emit(Op::Yield);
                Ok(())
            }
            Expr::Await { argument, .. } => {
                // `await expr` suspends the async function (or async generator)
                // body at a dedicated `Op::Await`. The driver resolves the
                // awaited value and resumes the body via the job queue with the
                // fulfillment value or an injected throw. Keeping `Await`
                // distinct from `Yield` lets an async generator route an await
                // suspension to a promise reaction and a `yield` suspension to
                // its consumer.
                self.compile_expr(argument)?;
                self.emit(Op::Await);
                Ok(())
            }
            Expr::ImportCall {
                specifier, options, ..
            } => {
                // Per EvaluateImportCall the specifier is evaluated before the
                // options argument; emit the specifier first so it sits below
                // the options on the stack for the op.
                self.compile_expr(specifier)?;
                if let Some(options) = options {
                    self.compile_expr(options)?;
                }
                self.emit(Op::ImportCall {
                    has_options: options.is_some(),
                });
                Ok(())
            }
            Expr::ImportMeta { .. } => {
                self.emit(Op::ImportMeta);
                Ok(())
            }
            Expr::Super { span } => Err(RuntimeError {
                thrown: None,
                message: format!(
                    "SyntaxError: 'super' keyword unexpected at byte {}",
                    span.start
                ),
            }),
        }
    }

    /// Compiles an expression that supplies a value to a named binding,
    /// assignment, or property, applying NamedEvaluation (ES2023 §8.3.4): an
    /// anonymous function, arrow, generator, async, or class expression takes
    /// `name` as its `name` property. Any other expression (including a *named*
    /// function/class expression, which keeps its own name) compiles exactly
    /// like `compile_expr`.
    pub(in crate::bytecode) fn compile_named_expr(
        &mut self,
        expr: &Expr,
        name: &str,
    ) -> Result<(), RuntimeError> {
        self.compile_named_js_expr(expr, &JsString::from(name))
    }

    pub(in crate::bytecode) fn compile_named_js_expr(
        &mut self,
        expr: &Expr,
        name: &JsString,
    ) -> Result<(), RuntimeError> {
        match expr {
            Expr::Function {
                name: None,
                params,
                body,
                constructable,
                lexical_this,
                lexical_arguments,
                is_generator,
                is_async,
                span,
                ..
            } => {
                let source_text = self.function_source_text(*span);
                let is_strict = self.strict || is_strict_function_body(body);
                let local_names =
                    collect_function_local_names(None, params, body, !lexical_arguments);
                let (bytecode, lexical_captures) = self.compile_nested_function_body(
                    params,
                    body,
                    is_strict,
                    *is_generator,
                    *is_async,
                    &local_names,
                    !*lexical_arguments,
                    None,
                )?;

                self.emit(Op::NewFunction {
                    name: Some(name.clone()),
                    has_name_binding: false,
                    params: Rc::new(params.clone()),
                    local_names: Rc::new(local_names),
                    lexical_captures,
                    bytecode: Rc::new(bytecode),
                    constructable: *constructable && !*is_generator && !*is_async,
                    is_strict,
                    lexical_this: *lexical_this,
                    lexical_arguments: *lexical_arguments,
                    is_generator: *is_generator,
                    is_async: *is_async,
                    source_text,
                });
                Ok(())
            }
            Expr::Class {
                name: None, body, ..
            } => self.compile_class(Some(name), body),
            _ => self.compile_expr(expr),
        }
    }

    pub(in crate::bytecode) fn compile_function_without_name_binding(
        &mut self,
        expr: &Expr,
        display_name: JsString,
    ) -> Result<(), RuntimeError> {
        let Expr::Function {
            params,
            body,
            constructable,
            lexical_this,
            lexical_arguments,
            is_generator,
            is_async,
            span,
            ..
        } = expr
        else {
            return self.compile_expr(expr);
        };
        let source_text = self.function_source_text(*span);
        let is_strict = self.strict || is_strict_function_body(body);
        let local_names = collect_function_local_names(None, params, body, !lexical_arguments);
        let (bytecode, lexical_captures) = self.compile_nested_function_body(
            params,
            body,
            is_strict,
            *is_generator,
            *is_async,
            &local_names,
            !*lexical_arguments,
            None,
        )?;

        self.emit(Op::NewFunction {
            name: Some(display_name),
            has_name_binding: false,
            params: Rc::new(params.clone()),
            local_names: Rc::new(local_names),
            lexical_captures,
            bytecode: Rc::new(bytecode),
            constructable: *constructable && !*is_generator && !*is_async,
            is_strict,
            lexical_this: *lexical_this,
            lexical_arguments: *lexical_arguments,
            is_generator: *is_generator,
            is_async: *is_async,
            source_text,
        });
        Ok(())
    }

    /// Compiles `super.x` / `super[expr]` property reads.
    fn compile_super_member(
        &mut self,
        property: &qjs_ast::MemberProperty,
    ) -> Result<(), RuntimeError> {
        match property {
            qjs_ast::MemberProperty::Named(name) => {
                self.emit(Op::SuperGet {
                    key: Rc::from(name.as_str()),
                    name: PropertyNameId::UNASSIGNED,
                });
            }
            qjs_ast::MemberProperty::Computed(expr) => {
                self.emit(Op::SuperReference);
                self.compile_expr(expr)?;
                self.emit(Op::SuperGetComputed);
            }
            qjs_ast::MemberProperty::Private(name) => {
                return Err(RuntimeError {
                    thrown: None,
                    message: format!("SyntaxError: super.#{name} is not allowed"),
                });
            }
        }
        Ok(())
    }

    #[inline]
    fn is_postfix_chain_node(expr: &Expr) -> bool {
        matches!(
            expr,
            Expr::Member { .. }
                | Expr::OptionalMember { .. }
                | Expr::Call { .. }
                | Expr::OptionalCall { .. }
                | Expr::TaggedTemplate { .. }
        )
    }

    #[inline]
    fn postfix_chain_needs_flattening(callee_or_tag: &Expr) -> bool {
        match callee_or_tag {
            Expr::OptionalMember { .. }
            | Expr::OptionalCall { .. }
            | Expr::Call { .. }
            | Expr::TaggedTemplate { .. } => true,
            Expr::Member { object, .. } => Self::is_postfix_chain_node(object),
            _ => false,
        }
    }

    fn compile_postfix_chain(&mut self, expr: &Expr) -> Result<(), RuntimeError> {
        let mut chain = Vec::new();
        let base = Self::collect_postfix_chain(expr, &mut chain);
        self.compile_postfix_chain_steps(base, &chain)
    }

    /// Compiles `callee(arguments)` where `callee` is (or contains) an optional
    /// member chain, e.g. `obj?.method()` or `a?.b.c()`. The trailing call is
    /// not itself optional, but it must run inside the chain so a short-circuited
    /// member yields `undefined` instead of calling, and a method call keeps the
    /// member's object as its `this`.
    pub(in crate::bytecode) fn compile_optional_chain_call<'a>(
        &mut self,
        callee: &'a Expr,
        arguments: &'a [qjs_ast::CallArgument],
    ) -> Result<(), RuntimeError> {
        let mut chain = Vec::new();
        let base = Self::collect_postfix_chain(callee, &mut chain);
        chain.push(PostfixChainEntry {
            kind: PostfixChainStep::Call(arguments),
            optional: false,
        });
        self.compile_postfix_chain_steps(base, &chain)
    }

    fn validate_inline_call_arguments(
        arguments: &[qjs_ast::CallArgument],
    ) -> Result<bool, RuntimeError> {
        let has_spread = arguments
            .iter()
            .any(|a| matches!(a, qjs_ast::CallArgument::Spread(_)));
        if !has_spread
            && arguments.len() > crate::bytecode::compiler_values::MAX_INLINE_CALL_ARGUMENTS
        {
            return Err(RuntimeError {
                thrown: None,
                message: "SyntaxError: too many call arguments".to_owned(),
            });
        }
        Ok(has_spread)
    }

    fn compile_tagged_template_call(
        &mut self,
        resolved: bool,
        cooked: &[Option<String>],
        raw: &[String],
        expressions: &[Expr],
    ) -> Result<(), RuntimeError> {
        let site = self.next_template_site;
        self.next_template_site += 1;
        let cooked_js: Vec<Option<JsString>> = cooked
            .iter()
            .map(|part| part.as_deref().map(JsString::from_lexer_wtf16))
            .collect();
        let raw_js: Vec<JsString> = raw
            .iter()
            .map(|part| JsString::from_lexer_wtf16(part))
            .collect();
        self.emit(Op::RequireCallable);
        self.emit(Op::NewTemplateObject {
            site,
            cooked: cooked_js,
            raw: raw_js,
        });
        for expression in expressions {
            self.compile_expr(expression)?;
        }
        self.emit(if resolved {
            Op::CallResolved(expressions.len() + 1)
        } else {
            Op::Call(expressions.len() + 1)
        });
        Ok(())
    }

    fn compile_postfix_chain_steps<'a>(
        &mut self,
        base: &Expr,
        chain: &[PostfixChainEntry<'a>],
    ) -> Result<(), RuntimeError> {
        let mut end_jumps = Vec::new();
        let mut index = 0;

        if let Expr::Member {
            object, property, ..
        } = base
            && matches!(object.as_ref(), Expr::Super { .. })
            && let Some(first) = chain.first()
        {
            match &first.kind {
                PostfixChainStep::Call(arguments) => {
                    self.compile_super_method(property)?;
                    self.compile_optional_resolved_call(first.optional, arguments, &mut end_jumps)?;
                    index = 1;
                }
                PostfixChainStep::TaggedTemplate {
                    cooked,
                    raw,
                    expressions,
                } => {
                    self.compile_super_method(property)?;
                    self.compile_tagged_template_call(true, cooked, raw, expressions)?;
                    index = 1;
                }
                PostfixChainStep::Member(_) => {
                    self.compile_expr(base)?;
                }
            }
        } else if let Expr::Identifier { name, .. } = base
            && name == "eval"
            && let Some(first) = chain.first()
            && !first.optional
            && let PostfixChainStep::Call(arguments) = &first.kind
        {
            let has_spread = Self::validate_inline_call_arguments(arguments)?;
            self.compile_expr(base)?;
            if has_spread {
                self.compile_argument_array(arguments)?;
                self.emit(Op::CallDirectEvalSpread {
                    is_strict: self.strict,
                });
            } else {
                for argument in *arguments {
                    let qjs_ast::CallArgument::Expr(argument) = argument else {
                        unreachable!("spread arguments are handled above");
                    };
                    self.compile_expr(argument)?;
                }
                self.emit(Op::CallDirectEval {
                    argc: arguments.len(),
                    is_strict: self.strict,
                });
            }
            index = 1;
        } else if let Some(first) = chain.first()
            && let PostfixChainStep::Call(arguments) = &first.kind
            && self.compile_with_callee_reference(base)
        {
            self.compile_optional_resolved_call(first.optional, arguments, &mut end_jumps)?;
            index = 1;
        } else if let Some(first) = chain.first()
            && let PostfixChainStep::TaggedTemplate {
                cooked,
                raw,
                expressions,
            } = &first.kind
        {
            let resolved = self.compile_with_callee_reference(base);
            if !resolved {
                self.compile_expr(base)?;
            }
            self.compile_tagged_template_call(resolved, cooked, raw, expressions)?;
            index = 1;
        } else {
            self.compile_expr(base)?;
        }

        while index < chain.len() {
            let step = &chain[index];
            if let PostfixChainStep::Member(property) = &step.kind
                && let Some(next) = chain.get(index + 1)
            {
                match &next.kind {
                    PostfixChainStep::Call(arguments) => {
                        self.compile_optional_method_call(
                            step.optional,
                            property,
                            next.optional,
                            arguments,
                            &mut end_jumps,
                        )?;
                        index += 2;
                        continue;
                    }
                    PostfixChainStep::TaggedTemplate {
                        cooked,
                        raw,
                        expressions,
                    } => {
                        if step.optional {
                            let access_jump = self.emit(Op::JumpIfNotNullish(usize::MAX));
                            self.emit(Op::Pop);
                            self.emit_load_undefined();
                            end_jumps.push(self.emit(Op::Jump(usize::MAX)));
                            let access_target = self.code.len();
                            self.patch_jump(access_jump, access_target);
                        }
                        self.emit(Op::Dup);
                        if let qjs_ast::MemberProperty::Private(name) = property {
                            self.emit(Op::GetPrivate(name.clone()));
                        } else {
                            self.compile_member_get(property)?;
                        }
                        self.compile_tagged_template_call(true, cooked, raw, expressions)?;
                        index += 2;
                        continue;
                    }
                    PostfixChainStep::Member(_) => {}
                }
            }
            if step.optional {
                let access_jump = self.emit(Op::JumpIfNotNullish(usize::MAX));
                self.emit(Op::Pop);
                self.emit_load_undefined();
                end_jumps.push(self.emit(Op::Jump(usize::MAX)));
                let access_target = self.code.len();
                self.patch_jump(access_jump, access_target);
            }
            match &step.kind {
                PostfixChainStep::Member(property) => {
                    self.compile_member_access_from_stack(property)?;
                }
                PostfixChainStep::Call(arguments) => {
                    self.compile_optional_call_from_stack(arguments)?;
                }
                PostfixChainStep::TaggedTemplate {
                    cooked,
                    raw,
                    expressions,
                } => {
                    self.compile_tagged_template_call(false, cooked, raw, expressions)?;
                }
            }
            index += 1;
        }

        let end_target = self.code.len();
        for jump in end_jumps {
            self.patch_jump(jump, end_target);
        }
        Ok(())
    }

    /// Emits a method call inside an optional chain, keeping the receiver as
    /// `this`. On entry the stack holds `[receiver]`; on exit `[result]`.
    /// `member_optional`/`call_optional` short-circuit the whole chain (pushing
    /// `undefined`) when the receiver or the resolved method is nullish.
    fn compile_optional_method_call(
        &mut self,
        member_optional: bool,
        property: &qjs_ast::MemberProperty,
        call_optional: bool,
        arguments: &[qjs_ast::CallArgument],
        end_jumps: &mut Vec<usize>,
    ) -> Result<(), RuntimeError> {
        if member_optional {
            let access_jump = self.emit(Op::JumpIfNotNullish(usize::MAX));
            self.emit(Op::Pop);
            self.emit_load_undefined();
            end_jumps.push(self.emit(Op::Jump(usize::MAX)));
            let access_target = self.code.len();
            self.patch_jump(access_jump, access_target);
        }
        // Resolve the method while keeping the receiver: [obj] -> [obj, method].
        self.emit(Op::Dup);
        if let qjs_ast::MemberProperty::Private(name) = property {
            self.emit(Op::GetPrivate(name.clone()));
        } else {
            self.compile_member_get(property)?;
        }
        self.compile_optional_resolved_call(call_optional, arguments, end_jumps)
    }

    /// Dispatches a call whose receiver and callee are already on the stack as
    /// `[receiver, callee]` (a resolved method or super method). When
    /// `call_optional`, a nullish callee short-circuits the chain, discarding
    /// both stack entries before yielding `undefined`.
    fn compile_optional_resolved_call(
        &mut self,
        call_optional: bool,
        arguments: &[qjs_ast::CallArgument],
        end_jumps: &mut Vec<usize>,
    ) -> Result<(), RuntimeError> {
        if call_optional {
            let call_jump = self.emit(Op::JumpIfNotNullish(usize::MAX));
            self.emit(Op::Pop);
            self.emit(Op::Pop);
            self.emit_load_undefined();
            end_jumps.push(self.emit(Op::Jump(usize::MAX)));
            let call_target = self.code.len();
            self.patch_jump(call_jump, call_target);
        }
        let has_spread = Self::validate_inline_call_arguments(arguments)?;
        if has_spread {
            self.compile_argument_array(arguments)?;
            self.emit(Op::CallResolvedSpread);
        } else {
            for argument in arguments {
                let qjs_ast::CallArgument::Expr(argument) = argument else {
                    unreachable!("spread arguments are handled above");
                };
                self.compile_expr(argument)?;
            }
            self.emit(Op::CallResolved(arguments.len()));
        }
        Ok(())
    }

    fn compile_optional_call_from_stack(
        &mut self,
        arguments: &[qjs_ast::CallArgument],
    ) -> Result<(), RuntimeError> {
        let has_spread = Self::validate_inline_call_arguments(arguments)?;
        if has_spread {
            self.compile_argument_array(arguments)?;
            self.emit(Op::CallSpread);
        } else {
            for argument in arguments {
                let qjs_ast::CallArgument::Expr(argument) = argument else {
                    unreachable!("spread arguments are handled above");
                };
                self.compile_expr(argument)?;
            }
            self.emit(Op::Call(arguments.len()));
        }
        Ok(())
    }

    pub(in crate::bytecode) fn member_chain_has_optional(mut expr: &Expr) -> bool {
        loop {
            match expr {
                Expr::OptionalMember { .. } | Expr::OptionalCall { .. } => return true,
                Expr::Member { object, .. } => expr = object,
                Expr::Call { callee, .. } => expr = callee,
                Expr::TaggedTemplate { tag, .. } => expr = tag,
                _ => return false,
            }
        }
    }

    fn collect_postfix_chain<'a>(
        mut expr: &'a Expr,
        chain: &mut Vec<PostfixChainEntry<'a>>,
    ) -> &'a Expr {
        let start = chain.len();
        let base = loop {
            match expr {
                Expr::Member { object, .. } if matches!(object.as_ref(), Expr::Super { .. }) => {
                    break expr;
                }
                Expr::Member {
                    object, property, ..
                } => {
                    chain.push(PostfixChainEntry {
                        kind: PostfixChainStep::Member(property),
                        optional: false,
                    });
                    expr = object;
                }
                Expr::OptionalMember {
                    object, property, ..
                } => {
                    chain.push(PostfixChainEntry {
                        kind: PostfixChainStep::Member(property),
                        optional: true,
                    });
                    expr = object;
                }
                Expr::OptionalCall {
                    callee, arguments, ..
                } => {
                    chain.push(PostfixChainEntry {
                        kind: PostfixChainStep::Call(arguments),
                        optional: true,
                    });
                    expr = callee;
                }
                Expr::Call { callee, .. } if matches!(callee.as_ref(), Expr::Super { .. }) => {
                    break expr;
                }
                Expr::Call {
                    callee, arguments, ..
                } => {
                    chain.push(PostfixChainEntry {
                        kind: PostfixChainStep::Call(arguments),
                        optional: false,
                    });
                    expr = callee;
                }
                Expr::TaggedTemplate {
                    tag,
                    cooked,
                    raw,
                    expressions,
                    ..
                } => {
                    chain.push(PostfixChainEntry {
                        kind: PostfixChainStep::TaggedTemplate {
                            cooked,
                            raw,
                            expressions,
                        },
                        optional: false,
                    });
                    expr = tag;
                }
                _ => break expr,
            }
        };
        chain[start..].reverse();
        base
    }

    fn compile_member_access_from_stack(
        &mut self,
        property: &qjs_ast::MemberProperty,
    ) -> Result<(), RuntimeError> {
        if let qjs_ast::MemberProperty::Private(name) = property {
            self.emit(Op::GetPrivate(name.clone()));
        } else {
            self.compile_member_get(property)?;
        }
        Ok(())
    }

    fn compile_literal(&mut self, literal: &Literal) -> Result<(), RuntimeError> {
        let value = match literal {
            Literal::Number { raw, .. } => Value::number(parse_number_literal(raw)?),
            Literal::BigInt { raw, .. } => Value::bigint(crate::bigint::parse_bigint_literal(raw)?),
            Literal::String { value, .. } => Value::string(
                crate::bytecode::util::typeof_name_atom(value)
                    .unwrap_or_else(|| JsString::from_lexer_wtf16(value)),
            ),
            Literal::Boolean { value, .. } => Value::boolean(*value),
            Literal::Null { .. } => Value::null(),
        };
        let slot = self.const_slot(value);
        self.emit(Op::LoadConst(slot));
        Ok(())
    }

    fn compile_sequence(&mut self, expressions: &[Expr]) -> Result<(), RuntimeError> {
        if expressions.is_empty() {
            self.emit_load_undefined();
            return Ok(());
        }
        for (index, expression) in expressions.iter().enumerate() {
            if index + 1 != expressions.len() {
                if !self.compile_discarded_expression(expression)? {
                    self.compile_expr(expression)?;
                    self.emit(Op::Pop);
                }
            } else {
                self.compile_expr(expression)?;
            }
        }
        Ok(())
    }

    fn compile_binary(
        &mut self,
        left: &Expr,
        op: BinaryOp,
        right: &Expr,
    ) -> Result<(), RuntimeError> {
        match op {
            BinaryOp::LogicalAnd => {
                self.compile_short_circuit_chain(left, right, BinaryOp::LogicalAnd, Op::JumpIfFalse)
            }
            BinaryOp::LogicalOr => {
                self.compile_short_circuit_chain(left, right, BinaryOp::LogicalOr, Op::JumpIfTrue)
            }
            BinaryOp::NullishCoalescing => self.compile_short_circuit_chain(
                left,
                right,
                BinaryOp::NullishCoalescing,
                Op::JumpIfNotNullish,
            ),
            _ => {
                if let Some(value) = try_eval_const_binary(left, op, right)? {
                    let slot = self.const_slot(value);
                    self.emit(Op::LoadConst(slot));
                    return Ok(());
                }
                let is_eager = |candidate: BinaryOp| {
                    !matches!(
                        candidate,
                        BinaryOp::LogicalAnd | BinaryOp::LogicalOr | BinaryOp::NullishCoalescing
                    )
                };
                if !matches!(left, Expr::Binary { op: inner_op, .. } if is_eager(*inner_op)) {
                    self.compile_expr(left)?;
                    self.compile_expr(right)?;
                    self.emit(Op::Binary(op));
                    return Ok(());
                }
                // Flatten left-associative eager binary chains iteratively while
                // preserving constant-prefix folding (e.g. `2 * 3 * x`, `"a" + "b" + x`).
                let mut spine: Vec<(BinaryOp, &Expr)> = vec![(op, right)];
                let mut base = left;
                while let Expr::Binary {
                    left: inner_left,
                    op: inner_op,
                    right: inner_right,
                    ..
                } = base
                {
                    if !is_eager(*inner_op) {
                        break;
                    }
                    spine.push((*inner_op, inner_right.as_ref()));
                    base = inner_left.as_ref();
                }
                let mut steps = spine.into_iter().rev().peekable();
                if let Some(mut acc) = try_eval_const_expr(base)? {
                    while let Some(&(step_op, step_right)) = steps.peek() {
                        if let Some(rval) = try_eval_const_expr(step_right)?
                            && let Some(next) = eval_const_binary_values(&acc, step_op, &rval)
                        {
                            acc = next;
                            steps.next();
                        } else {
                            break;
                        }
                    }
                    let slot = self.const_slot(acc);
                    self.emit(Op::LoadConst(slot));
                } else {
                    self.compile_expr(base)?;
                }
                for (step_op, step_right) in steps {
                    self.compile_expr(step_right)?;
                    self.emit(Op::Binary(step_op));
                }
                Ok(())
            }
        }
    }

    fn compile_template(
        &mut self,
        parts: &[String],
        expressions: &[Expr],
    ) -> Result<(), RuntimeError> {
        let first = self.const_slot(Value::string(
            parts
                .first()
                .map_or_else(JsString::default, |part| JsString::from_lexer_wtf16(part)),
        ));
        self.emit(Op::LoadConst(first));
        for (index, expression) in expressions.iter().enumerate() {
            self.compile_expr(expression)?;
            self.emit(Op::ToString);
            self.emit(Op::Binary(BinaryOp::Add));
            let part = self.const_slot(Value::string(
                parts
                    .get(index + 1)
                    .map_or_else(JsString::default, |part| JsString::from_lexer_wtf16(part)),
            ));
            self.emit(Op::LoadConst(part));
            self.emit(Op::Binary(BinaryOp::Add));
        }
        Ok(())
    }

    fn compile_tagged_template(
        &mut self,
        tag: &Expr,
        cooked: &[Option<String>],
        raw: &[String],
        expressions: &[Expr],
    ) -> Result<(), RuntimeError> {
        let site = self.next_template_site;
        self.next_template_site += 1;
        let cooked_js: Vec<Option<JsString>> = cooked
            .iter()
            .map(|part| part.as_deref().map(JsString::from_lexer_wtf16))
            .collect();
        let raw_js: Vec<JsString> = raw
            .iter()
            .map(|part| JsString::from_lexer_wtf16(part))
            .collect();
        if let Expr::Member {
            object, property, ..
        } = tag
        {
            self.compile_expr(object)?;
            self.emit(Op::Dup);
            self.compile_member_get(property)?;
            self.emit(Op::RequireCallable);
            self.emit(Op::NewTemplateObject {
                site,
                cooked: cooked_js,
                raw: raw_js,
            });
            for expression in expressions {
                self.compile_expr(expression)?;
            }
            self.emit(Op::CallResolved(expressions.len() + 1));
            return Ok(());
        }

        let resolved = self.compile_with_callee_reference(tag);
        if !resolved {
            self.compile_expr(tag)?;
        }
        self.emit(Op::RequireCallable);
        self.emit(Op::NewTemplateObject {
            site,
            cooked: cooked_js,
            raw: raw_js,
        });
        for expression in expressions {
            self.compile_expr(expression)?;
        }
        self.emit(if resolved {
            Op::CallResolved(expressions.len() + 1)
        } else {
            Op::Call(expressions.len() + 1)
        });
        Ok(())
    }

    fn compile_short_circuit_chain(
        &mut self,
        left: &Expr,
        right: &Expr,
        op: BinaryOp,
        jump: fn(usize) -> Op,
    ) -> Result<(), RuntimeError> {
        let mut rights = vec![right];
        let mut base = left;
        while let Expr::Binary {
            left: inner_left,
            op: inner_op,
            right: inner_right,
            ..
        } = base
        {
            if *inner_op != op {
                break;
            }
            rights.push(inner_right.as_ref());
            base = inner_left.as_ref();
        }
        self.compile_expr(base)?;
        let mut jumps = Vec::with_capacity(rights.len());
        for rhs in rights.into_iter().rev() {
            jumps.push(self.emit(jump(usize::MAX)));
            self.emit(Op::Pop);
            self.compile_expr(rhs)?;
        }
        let end = self.code.len();
        for patch in jumps {
            self.patch_jump(patch, end);
        }
        Ok(())
    }

    fn compile_conditional(
        &mut self,
        test: &Expr,
        consequent: &Expr,
        alternate: &Expr,
    ) -> Result<(), RuntimeError> {
        self.compile_expr(test)?;
        let else_jump = self.emit(Op::JumpIfFalse(usize::MAX));
        self.emit(Op::Pop);
        self.compile_expr(consequent)?;
        let end_jump = self.emit(Op::Jump(usize::MAX));
        let else_target = self.code.len();
        self.patch_jump(else_jump, else_target);
        self.emit(Op::Pop);
        self.compile_expr(alternate)?;
        let end = self.code.len();
        self.patch_jump(end_jump, end);
        Ok(())
    }
}

fn for_init_has_using(init: Option<&ForInit>) -> bool {
    matches!(
        init,
        Some(ForInit::VarDecl {
            kind: VarKind::Using | VarKind::AwaitUsing,
            ..
        })
    )
}

fn for_init_has_await_using(init: Option<&ForInit>) -> bool {
    matches!(
        init,
        Some(ForInit::VarDecl {
            kind: VarKind::AwaitUsing,
            ..
        })
    )
}

const MAX_CONST_FOLD_NODES: usize = 64;

fn try_eval_const_expr(expr: &Expr) -> Result<Option<Value>, RuntimeError> {
    let mut budget = MAX_CONST_FOLD_NODES;
    try_eval_const_expr_budget(expr, &mut budget)
}

fn try_eval_const_binary(
    left: &Expr,
    op: BinaryOp,
    right: &Expr,
) -> Result<Option<Value>, RuntimeError> {
    let mut budget = MAX_CONST_FOLD_NODES;
    try_eval_const_binary_budget(left, op, right, &mut budget)
}

fn const_to_number(value: &Value) -> Option<f64> {
    match value.view() {
        crate::ValueView::Number(n) => Some(n),
        crate::ValueView::Boolean(b) => Some(if b { 1.0 } else { 0.0 }),
        crate::ValueView::Null => Some(0.0),
        crate::ValueView::Undefined => Some(f64::NAN),
        _ => None,
    }
}

fn try_eval_const_expr_budget(
    expr: &Expr,
    budget: &mut usize,
) -> Result<Option<Value>, RuntimeError> {
    if *budget == 0 {
        return Ok(None);
    }
    *budget -= 1;
    match expr {
        Expr::Literal(Literal::Number { raw, .. }) => {
            Ok(Some(Value::number(parse_number_literal(raw)?)))
        }
        Expr::Literal(Literal::String { value, .. }) => Ok(Some(Value::string(
            crate::bytecode::util::typeof_name_atom(value)
                .unwrap_or_else(|| JsString::from_lexer_wtf16(value)),
        ))),
        Expr::Literal(Literal::Boolean { value, .. }) => Ok(Some(Value::boolean(*value))),
        Expr::Literal(Literal::Null { .. }) => Ok(Some(Value::null())),
        Expr::Unary { op, argument, .. } => match op {
            UnaryOp::Minus | UnaryOp::Plus | UnaryOp::BitwiseNot | UnaryOp::Not | UnaryOp::Void => {
                let Some(val) = try_eval_const_expr_budget(argument, budget)? else {
                    return Ok(None);
                };
                let folded = match op {
                    UnaryOp::Void => Value::undefined(),
                    UnaryOp::Not => Value::boolean(!crate::is_truthy(&val)),
                    UnaryOp::Plus => {
                        let Some(n) = const_to_number(&val) else {
                            return Ok(None);
                        };
                        Value::number(n)
                    }
                    UnaryOp::Minus => {
                        let Some(n) = const_to_number(&val) else {
                            return Ok(None);
                        };
                        Value::number(-n)
                    }
                    UnaryOp::BitwiseNot => {
                        let Some(n) = const_to_number(&val) else {
                            return Ok(None);
                        };
                        Value::number(f64::from(!crate::to_int32_number(n)))
                    }
                    UnaryOp::Typeof | UnaryOp::Delete => unreachable!(),
                };
                Ok(Some(folded))
            }
            UnaryOp::Typeof | UnaryOp::Delete => Ok(None),
        },
        Expr::Binary {
            left, op, right, ..
        } => try_eval_const_binary_budget(left, *op, right, budget),
        _ => Ok(None),
    }
}

fn try_eval_const_binary_budget(
    left: &Expr,
    op: BinaryOp,
    right: &Expr,
    budget: &mut usize,
) -> Result<Option<Value>, RuntimeError> {
    if !matches!(
        op,
        BinaryOp::Add
            | BinaryOp::Sub
            | BinaryOp::Mul
            | BinaryOp::Div
            | BinaryOp::Rem
            | BinaryOp::Pow
            | BinaryOp::BitwiseAnd
            | BinaryOp::BitwiseOr
            | BinaryOp::BitwiseXor
            | BinaryOp::Shl
            | BinaryOp::Shr
            | BinaryOp::UShr
            | BinaryOp::Lt
            | BinaryOp::Le
            | BinaryOp::Gt
            | BinaryOp::Ge
            | BinaryOp::Eq
            | BinaryOp::StrictEq
            | BinaryOp::Ne
            | BinaryOp::StrictNe
    ) {
        return Ok(None);
    }
    let Some(lval) = try_eval_const_expr_budget(left, budget)? else {
        return Ok(None);
    };
    let Some(rval) = try_eval_const_expr_budget(right, budget)? else {
        return Ok(None);
    };
    Ok(eval_const_binary_values(&lval, op, &rval))
}

const MAX_CONST_FOLD_STRING_LEN: usize = 1 << 20;

fn eval_const_binary_values(lval: &Value, op: BinaryOp, rval: &Value) -> Option<Value> {
    if op == BinaryOp::Add
        && let (Some(ls), Some(rs)) = (lval.as_js_string(), rval.as_js_string())
    {
        let total = ls.len_units().saturating_add(rs.len_units());
        if total <= MAX_CONST_FOLD_STRING_LEN {
            let mut out = crate::value::JsStringBuilder::with_capacity(total);
            out.push_js_string(ls);
            out.push_js_string(rs);
            return Some(Value::string(out.finish()));
        }
        return None;
    }
    let (Some(l), Some(r)) = (lval.as_number(), rval.as_number()) else {
        return None;
    };
    let out = match op {
        BinaryOp::Add => Value::number(l + r),
        BinaryOp::Sub => Value::number(l - r),
        BinaryOp::Mul => Value::number(l * r),
        BinaryOp::Div => Value::number(l / r),
        BinaryOp::Rem => Value::number(crate::operations::number_remainder(l, r)),
        BinaryOp::Pow => Value::number(crate::operations::number_exponentiate(l, r)),
        BinaryOp::BitwiseAnd => Value::number(f64::from(
            crate::to_int32_number(l) & crate::to_int32_number(r),
        )),
        BinaryOp::BitwiseOr => Value::number(f64::from(
            crate::to_int32_number(l) | crate::to_int32_number(r),
        )),
        BinaryOp::BitwiseXor => Value::number(f64::from(
            crate::to_int32_number(l) ^ crate::to_int32_number(r),
        )),
        BinaryOp::Shl => Value::number(f64::from(
            crate::to_int32_number(l) << (crate::to_uint32_number(r) & 0x1f),
        )),
        BinaryOp::Shr => Value::number(f64::from(
            crate::to_int32_number(l) >> (crate::to_uint32_number(r) & 0x1f),
        )),
        BinaryOp::UShr => Value::number(f64::from(
            crate::to_uint32_number(l) >> (crate::to_uint32_number(r) & 0x1f),
        )),
        BinaryOp::Lt => Value::boolean(l < r),
        BinaryOp::Le => Value::boolean(l <= r),
        BinaryOp::Gt => Value::boolean(l > r),
        BinaryOp::Ge => Value::boolean(l >= r),
        BinaryOp::Eq | BinaryOp::StrictEq => Value::boolean(l == r),
        BinaryOp::Ne | BinaryOp::StrictNe => Value::boolean(l != r),
        _ => return None,
    };
    Some(out)
}
