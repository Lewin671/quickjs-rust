//! The bytecode compiler: its state, scope bookkeeping, and statements.
//!
//! `Compiler` turns one script, eval body, module or function body into a
//! `Bytecode`. The `compiler_*.rs` files are further `impl Compiler` blocks
//! split by syntax family; this file owns slot allocation, hoisting, and the
//! loop, label and `try` context stacks.
//!
//! - Every local binding resolves to a slot index at compile time.
//!   Global-scope `var` and function declarations live in the realm instead
//!   (`global_hoisted`), and free names compile to name-keyed global
//!   operations.
//! - Jumps are absolute and patched after emission. A peephole that rewrites
//!   the tail of `code` must respect `highest_jump_target`.
//! - Completion values are threaded only where they are observable (script,
//!   eval and module code, not function bodies), through one completion
//!   register per scope; see `Compiler::completion`.

pub(in crate::bytecode) mod arguments;
pub(in crate::bytecode) mod assign;
pub(in crate::bytecode) mod binding;
pub(in crate::bytecode) mod binding_boundaries;
#[cfg(test)]
mod binding_boundaries_tests;
pub(in crate::bytecode) mod binding_captures;
pub(in crate::bytecode) mod binding_metadata;
pub(in crate::bytecode) mod binding_plan;
pub(in crate::bytecode) mod binding_writes;
#[cfg(test)]
mod binding_writes_tests;
pub(in crate::bytecode) mod capture_scan;
pub(in crate::bytecode) mod class;
pub(in crate::bytecode) mod control;
pub(in crate::bytecode) mod expr;
pub(in crate::bytecode) mod function;
pub(in crate::bytecode) mod lexical;
pub(in crate::bytecode) mod params;
pub(in crate::bytecode) mod pattern;
pub(in crate::bytecode) mod reference_admission;
pub(in crate::bytecode) mod reference_plan;
pub(in crate::bytecode) mod references;
pub(in crate::bytecode) mod regions;
pub(in crate::bytecode) mod try_regions;
pub(in crate::bytecode) mod try_stmt;
pub(in crate::bytecode) mod upvalue_resolver;
pub(in crate::bytecode) mod util;
pub(in crate::bytecode) mod values;

use crate::value::name_hash::{NameMap, NameSet};

use qjs_ast::{ForInLeft, ForInit, FunctionParams, Script, Stmt, VarKind};

use crate::{
    RuntimeError, Value,
    function::{is_strict_function_body, parameter_binding_name, rest_parameter_binding_name},
};

use super::compiler_lexical::{
    catch_param_annex_b_blocked_names, for_in_left_lexical_names, for_init_lexical_names,
    function_body_annex_b_blocked_names, function_param_names, lexical_declared_names,
    switch_lexical_declared_names,
};
use super::compiler_try::block_has_using;
use super::ir::{Bytecode, CompletionSlots, Finalizer, Local, Op};
use super::util::stmt_accepts_pending_label;

pub(super) struct Compiler {
    /// The furthest instruction index any emitted jump can land on.
    ///
    /// Peepholes that rewrite the tail of `code` consult this: an instruction
    /// at or after it is reachable by a jump whose target was already fixed,
    /// so removing it silently moves that landing point.
    pub(super) highest_jump_target: usize,
    pub(super) constants: Vec<Value>,
    pub(super) locals: Vec<Local>,
    pub(super) local_slots: NameMap<String, usize>,
    pub(super) lexical_scopes: Vec<NameMap<String, usize>>,
    pub(super) scope_plan: crate::binding::ScopePlanBuilder,
    pub(super) code: Vec<Op>,
    loop_stack: Vec<LoopContext>,
    pending_labels: Vec<String>,
    next_temp: usize,
    pub(super) next_template_site: usize,
    pub(super) strict: bool,
    pub(super) global_scope: bool,
    pub(super) arguments_owner: bool,
    /// Whether `this` may be uninitialized on entry (derived class constructors
    /// before `super()`, arrow functions inheriting a lexical `this`, or direct
    /// eval inside one).
    pub(super) maybe_uninitialized_this: bool,
    pub(super) arguments_body_copy: Option<(usize, usize)>,
    pub(super) references: Vec<super::reference_plan::ReferenceDraft>,
    body_var_split: bool,
    parameter_copies: Vec<(usize, usize)>,
    /// Direct-eval source can introduce/delete function-environment `var` and
    /// Annex B bindings dynamically. These declarations use the explicit
    /// name-to-cell deopt map; ordinary lexical captures remain slot-indexed.
    pub(super) direct_eval_source: bool,
    /// Names of `var`/function declarations hoisted at global script scope.
    /// They live in the realm (and on `globalThis`), not frame slots, so
    /// closures, direct eval, and promise jobs all observe one binding.
    pub(super) global_hoisted: NameSet<String>,
    annex_b_blocked_function_names: Vec<Vec<String>>,
    /// Count of `with` scopes currently open around the code being compiled.
    /// Runtime protected regions own exits; this count selects lexical
    /// identifier resolution while compiling their bodies.
    pub(super) with_depth: usize,
    /// `with` scopes captured from an enclosing function-creation environment;
    /// present when the frame starts and retained by its lexical owner.
    pub(super) with_base_depth: usize,
    /// Set when an invalid `/.../` regexp literal aborted compilation (a
    /// parse-phase error, not a generic early error).
    pub(super) regexp_literal_error: bool,
    /// Set when compilation aborted due to native stack headroom exhaustion,
    /// so callers classify it as a runtime `RangeError` without string matching.
    pub(super) stack_overflow_error: bool,
    /// Whether the current function body is a sync or async generator.
    /// Generators retain `RegOp::FunctionPrologueEnd` so `start_suspended_at_body`
    /// can pause cleanly at the parameter/body boundary.
    pub(super) is_generator: bool,
    /// Whether the current function body is an async generator. `yield*` uses
    /// the async iterator protocol only in this context.
    pub(super) async_generator_body: bool,
    /// The completion register of the statement being compiled: the slot
    /// that holds the running completion value (ES2025 §14, UpdateEmpty in
    /// §6.2.4.1) of the innermost scope whose value is observable, or `None`
    /// where nothing can observe it.
    ///
    /// Script, eval and module code own one register for the whole statement
    /// list. Statements never leave a value on the operand stack: an
    /// expression statement stores its value here, and a statement that
    /// completes empty stores nothing, so the previous value survives exactly
    /// as UpdateEmpty requires. Blocks and labelled statements share the
    /// register. `if`, `with`, `try`/`catch`, loops and `switch`, whose
    /// completions are UpdateEmpty(..., undefined) or start from V =
    /// undefined, reset it to `undefined` on entry (unless their first action
    /// overwrites it) and then share it. Only a `finally` block, whose normal
    /// completion must not replace the protected block's value, gets a
    /// register of its own; a `break`/`continue` leaving it carries that value
    /// to its target (`LoopContext::carried_breaks`).
    ///
    /// A function body's completion value is never observable -- `[[Call]]`
    /// yields `undefined` or the explicit `return` argument -- so function
    /// bodies have no register and pay no completion bookkeeping at all.
    pub(super) completion: Option<usize>,
    /// Open `using` disposal scopes around the code being compiled. A `using`
    /// initializer emits `RegisterDisposable` only when this is non-zero (i.e.
    /// its block opened a disposal scope), so contexts not yet wired for
    /// disposal never emit an unmatched register.
    pub(super) disposable_scope_depth: usize,
    /// The original source text being compiled, shared across nested function
    /// compilations. `Function.prototype.toString` slices it by a function's
    /// source span to return the original text; empty when the source is
    /// unavailable (e.g. internally synthesized bodies), which falls back to the
    /// `[native code]` form.
    pub(super) source: std::rc::Rc<str>,
    /// Mirrors `Script::source_is_wtf16` for nested source-text slices.
    pub(super) source_is_wtf16: bool,
    /// Precomputed once when `source` is installed: `true` if `source` is empty
    /// or contains `"eval"` or `"\\u"`. Avoids rescanning the full script text
    /// on every nested function compilation.
    pub(super) source_may_contain_eval: bool,
    /// Conservative static upper bound: `false` only when no lexically
    /// enclosing scope can attach a runtime `ScopeCursor` (`with`, direct
    /// `eval` source, or an enclosing non-global function with direct `eval`).
    pub(super) enclosing_dynamic_scope: bool,
    /// Optional [`qjs_parser::StackWindow`] from an active runtime `StackPolicy`.
    pub(super) stack_window: Option<qjs_parser::StackWindow>,
    /// Approximate stack address captured at compiler creation when no active
    /// runtime `StackPolicy` window is supplied.
    pub(super) compile_anchor: usize,
    /// Current AST recursion depth inside `compile_expr` / `compile_stmt`.
    pub(super) compile_depth: u32,
}

/// A break/continue target: an iteration, a `switch`, or a labelled
/// statement.
#[derive(Default)]
pub(super) struct LoopContext {
    /// The completion register live where the target statement runs, which
    /// is also the register its completion value lands in.
    register: Option<usize>,
    allows_continue: bool,
    allows_unlabeled_break: bool,
    labels: Vec<String>,
    /// Jumps whose completion value is already in `register`.
    breaks: Vec<usize>,
    continues: Vec<usize>,
    /// Jumps leaving a `finally` block inside the target, as (the finally
    /// block's register, jump). Their value is copied into `register` at the
    /// landing, after every finalizer on the way has run: a finalizer that
    /// overrides the jump, or that throws, must leave `register` untouched.
    carried_breaks: Vec<(usize, usize)>,
    carried_continues: Vec<(usize, usize)>,
}

/// Live iterator state for a `for-of` loop that must be closed when an
/// abrupt completion leaves the loop.
#[derive(Clone, Copy)]
pub(super) struct LoopIterator {
    pub(super) iterator_slot: usize,
    pub(super) done_slot: usize,
}

impl Default for Compiler {
    #[inline(never)]
    fn default() -> Self {
        Self {
            highest_jump_target: 0,
            constants: Vec::new(),
            locals: Vec::new(),
            local_slots: NameMap::default(),
            lexical_scopes: vec![NameMap::default()],
            scope_plan: crate::binding::ScopePlanBuilder::default(),
            code: Vec::new(),
            loop_stack: Vec::new(),
            pending_labels: Vec::new(),
            next_temp: 0,
            next_template_site: 0,
            strict: false,
            global_scope: true,
            arguments_owner: true,
            maybe_uninitialized_this: false,
            arguments_body_copy: None,
            references: Vec::new(),
            body_var_split: false,
            parameter_copies: Vec::new(),
            direct_eval_source: false,
            global_hoisted: NameSet::default(),
            annex_b_blocked_function_names: Vec::new(),
            with_depth: 0,
            with_base_depth: 0,
            regexp_literal_error: false,
            stack_overflow_error: false,
            is_generator: false,
            async_generator_body: false,
            completion: None,
            disposable_scope_depth: 0,
            source: std::rc::Rc::from(""),
            source_is_wtf16: true,
            source_may_contain_eval: true,
            enclosing_dynamic_scope: true,
            stack_window: None,
            compile_anchor: crate::stack_policy::current_stack_addr(),
            compile_depth: 0,
        }
    }
}

pub(super) fn compile_script(script: &Script) -> Result<Bytecode, super::CompileError> {
    compile_script_with_stack_window(script, None)
}

pub(super) fn compile_script_with_stack_window(
    script: &Script,
    stack_window: Option<qjs_parser::StackWindow>,
) -> Result<Bytecode, super::CompileError> {
    let mut compiler = Compiler {
        enclosing_dynamic_scope: false,
        stack_window,
        ..Compiler::default()
    };
    let result = compiler.compile_into(script);
    result.map_err(|error| super::CompileError {
        error,
        kind: compiler.classify_error(),
    })
}

pub(super) fn compile_direct_eval_script_with_stack_window(
    script: &Script,
    strict: bool,
    stack_window: Option<qjs_parser::StackWindow>,
) -> Result<Bytecode, RuntimeError> {
    let mut compiler = Compiler {
        global_scope: false,
        strict,
        direct_eval_source: true,
        arguments_owner: false,
        stack_window,
        ..Compiler::default()
    };
    let mut bytecode = compiler.compile_eval_into(script)?;
    bytecode.mark_direct_eval_code();
    Ok(bytecode)
}

/// Compiles a module body. Module code is always strict mode, regardless of a
/// leading directive prologue, and its top-level declarations are module-frame
/// bindings rather than properties on the module graph's `globalThis`. Top
/// level `await` still uses the older global-scope lowering until async module
/// evaluation has a full module-environment model.
pub(super) fn compile_module_with_stack_window(
    script: &Script,
    stack_window: Option<qjs_parser::StackWindow>,
) -> Result<Bytecode, super::CompileError> {
    let mut compiler = Compiler {
        strict: true,
        global_scope: false,
        arguments_owner: false,
        enclosing_dynamic_scope: false,
        stack_window,
        ..Compiler::default()
    };
    let result = compiler.compile_into_with_hoists(script, false);
    result.map_err(|error| super::CompileError {
        error,
        kind: compiler.classify_error(),
    })
}

pub(super) fn compile_module_function_hoists(script: &Script) -> Result<Bytecode, RuntimeError> {
    let mut compiler = Compiler {
        strict: true,
        global_scope: false,
        arguments_owner: false,
        enclosing_dynamic_scope: false,
        ..Compiler::default()
    };
    compiler.set_source(script.source.clone(), script.source_is_wtf16);
    compiler.collect_hoisted_locals(&script.body, false);
    compiler.predeclare_current_scope_lexicals(&script.body);
    let blocked = lexical_declared_names(&script.body);
    compiler.with_annex_b_blocked_function_names(&blocked, |compiler| {
        compiler.compile_hoisted_function_decls(&script.body)
    })?;
    let undef_slot = compiler.const_slot(Value::undefined());
    compiler.code.push(Op::LoadConst(undef_slot));
    compiler.code.push(Op::Return);
    compiler.scope_plan.scopes[0].kind = crate::binding::ScopeKind::Module;
    Ok(Bytecode::from_compiler(compiler, None, blocked))
}

pub(super) fn compile_function_body_with_strict(
    params: &FunctionParams,
    body: &[Stmt],
    parent_strict: bool,
) -> Result<Bytecode, RuntimeError> {
    Compiler {
        strict: parent_strict,
        ..Compiler::default()
    }
    .compile_function(params, body)
}

impl Compiler {
    const DEFAULT_MAX_COMPILE_STACK_BYTES: usize = 768 * 1024;

    pub(super) fn classify_error(&self) -> super::CompileErrorKind {
        if self.stack_overflow_error {
            super::CompileErrorKind::StackOverflow
        } else if self.regexp_literal_error {
            super::CompileErrorKind::Parse
        } else {
            super::CompileErrorKind::Early
        }
    }

    #[cold]
    #[inline(never)]
    fn compile_stack_overflow(&mut self) -> RuntimeError {
        self.stack_overflow_error = true;
        let mut message = String::from("RangeError: ");
        message.push_str(crate::stack_policy::STACK_OVERFLOW_MESSAGE);
        RuntimeError {
            thrown: None,
            message,
        }
    }

    #[inline(never)]
    fn check_compile_stack(&mut self) -> Result<(), RuntimeError> {
        let exceeded = match self.stack_window {
            Some(window) => {
                window
                    .anchor
                    .abs_diff(crate::stack_policy::current_stack_addr())
                    >= window.max_bytes
            }
            None => {
                self.compile_depth >= 64
                    && self
                        .compile_anchor
                        .abs_diff(crate::stack_policy::current_stack_addr())
                        >= Self::DEFAULT_MAX_COMPILE_STACK_BYTES
            }
        };
        if exceeded {
            return Err(self.compile_stack_overflow());
        }
        Ok(())
    }

    #[inline(always)]
    pub(super) fn with_compile_depth<T>(
        &mut self,
        f: impl FnOnce(&mut Self) -> Result<T, RuntimeError>,
    ) -> Result<T, RuntimeError> {
        if (self.compile_depth & 7) == 0 {
            self.check_compile_stack()?;
        }
        self.compile_depth = self.compile_depth.saturating_add(1);
        let result = f(self);
        self.compile_depth = self.compile_depth.saturating_sub(1);
        result
    }

    pub(super) fn set_source(&mut self, source: std::rc::Rc<str>, source_is_wtf16: bool) {
        self.source_may_contain_eval =
            source.is_empty() || source.contains("eval") || source.contains("\\u");
        self.source = source;
        self.source_is_wtf16 = source_is_wtf16;
    }

    pub(super) fn strict_function_compiler() -> Self {
        Self {
            strict: true,
            global_scope: false,
            ..Self::default()
        }
    }

    pub(super) fn function_compiler(strict: bool, async_generator_body: bool) -> Self {
        Self {
            strict,
            async_generator_body,
            ..Self::default()
        }
    }

    pub(super) fn function_compiler_with_base_with_depth(
        strict: bool,
        async_generator_body: bool,
        with_base_depth: usize,
    ) -> Self {
        Self {
            strict,
            async_generator_body,
            with_depth: with_base_depth,
            with_base_depth,
            ..Self::default()
        }
    }

    fn compile_into(&mut self, script: &Script) -> Result<Bytecode, RuntimeError> {
        self.compile_into_with_hoists(script, true)
    }

    fn compile_into_with_hoists(
        &mut self,
        script: &Script,
        instantiate_hoisted_functions: bool,
    ) -> Result<Bytecode, RuntimeError> {
        self.scope_plan.scopes[0].kind = if self.direct_eval_source {
            crate::binding::ScopeKind::Eval
        } else if self.global_scope {
            crate::binding::ScopeKind::Script
        } else {
            crate::binding::ScopeKind::Module
        };
        self.set_source(script.source.clone(), script.source_is_wtf16);
        self.strict = self.strict || is_strict_function_body(&script.body);
        self.collect_hoisted_locals(&script.body, false);
        self.predeclare_current_scope_lexicals(&script.body);
        let blocked = lexical_declared_names(&script.body);
        let global_lexical_names = blocked.clone();
        self.with_annex_b_blocked_function_names(&blocked, |compiler| {
            if instantiate_hoisted_functions {
                compiler.compile_hoisted_function_decls(&script.body)?;
            }
            compiler.compile_script_statement_list(&script.body)?;
            Ok(())
        })?;
        self.code.push(Op::Return);
        Ok(Bytecode::from_compiler(
            std::mem::take(self),
            None,
            global_lexical_names,
        ))
    }

    fn compile_eval_into(&mut self, script: &Script) -> Result<Bytecode, RuntimeError> {
        self.compile_into_with_hoists(script, true)
    }

    pub(super) fn compile_function(
        self,
        params: &FunctionParams,
        body: &[Stmt],
    ) -> Result<Bytecode, RuntimeError> {
        self.compile_function_classified(params, body)
            .map_err(|error| error.error)
    }

    pub(super) fn compile_function_classified(
        mut self,
        params: &FunctionParams,
        body: &[Stmt],
    ) -> Result<Bytecode, super::CompileError> {
        match self.compile_function_inner(params, body) {
            Ok(direct_parameter_slots) => Ok(Bytecode::from_compiler(
                self,
                Some((direct_parameter_slots, params)),
                Vec::new(),
            )),
            Err(error) => Err(super::CompileError {
                error,
                kind: self.classify_error(),
            }),
        }
    }

    fn compile_function_inner(
        &mut self,
        params: &FunctionParams,
        body: &[Stmt],
    ) -> Result<Vec<usize>, RuntimeError> {
        self.global_scope = false;
        self.scope_plan.scopes[0].kind = crate::binding::ScopeKind::Parameters;
        self.completion = None;
        self.strict = self.strict || is_strict_function_body(body);
        let est_ops = (body.len().saturating_mul(8) + params.positional.len() * 2 + 4).min(256);
        self.code.reserve(est_ops);
        let mut direct_parameter_slots = Vec::with_capacity(params.positional.len());
        for (index, element) in params.positional.iter().enumerate() {
            let binding_name = parameter_binding_name(&element.binding, index);
            let slot = self.parameter_slot(&binding_name);
            // Only the last occurrence may receive a visible binding value.
            // Earlier inputs remain positional but go to private scratch slots:
            // tiers may skip missing arguments after pre-seeding undefined.
            let shadowed = params.positional[index + 1..].iter().any(|later| {
                matches!(&later.binding, qjs_ast::BindingPattern::Identifier { name, .. } if name == &binding_name)
            });
            direct_parameter_slots.push(if shadowed {
                self.temp_local("shadowed_parameter")
            } else {
                slot
            });
        }
        if let Some(rest) = &params.rest {
            let binding_name = rest_parameter_binding_name(rest);
            let slot = self.parameter_slot(&binding_name);
            self.emit(Op::LoadRestArguments);
            self.emit(Op::StoreLocal(slot));
        }
        let non_simple_params = !params.is_simple();
        if non_simple_params {
            for name in params.names() {
                self.parameter_slot(&name);
            }
        }
        let snapshot = non_simple_params && self.initializer_may_read_unbound_parameter(params);
        if snapshot {
            self.snapshot_parameter_arguments(params)?;
        }
        self.compile_parameter_bindings(params, snapshot)?;
        #[cfg(debug_assertions)]
        if !snapshot {
            self.assert_parameters_bound_before_use(params);
        }
        // Mark the end of parameter instantiation: generators run the prologue
        // synchronously at the call and suspend here; others skip past it.
        self.emit(Op::FunctionPrologueEnd);
        let parameter_expressions = super::compiler_params::contains_expressions(params);
        self.scope_plan.enter_function_body(parameter_expressions);
        // Parameter-created closures retain the enclosing/parameter scope.
        // Body declarations get their own lookup layer, so a body var/let
        // cannot reuse or outrank a captured outer cell during initialization.
        self.lexical_scopes.push(NameMap::default());
        self.body_var_split = parameter_expressions;
        let param_blocked = function_param_names(params);
        self.with_annex_b_blocked_function_names(&param_blocked, |compiler| {
            compiler.collect_hoisted_locals(body, false);
            Ok(())
        })?;
        let body_bindings = self
            .local_slots
            .iter()
            .filter(|&(_, &slot)| {
                self.locals[slot].hoisted && !self.locals[slot].compiler_temporary
            })
            .map(|(name, &slot)| (name.clone(), slot))
            .collect::<Vec<_>>();
        self.lexical_scopes
            .last_mut()
            .expect("body scope")
            .extend(body_bindings);
        if parameter_expressions
            && self.arguments_owner
            && !params.names().iter().any(|name| name == "arguments")
            && let Some(body) = self.local_slots.get("arguments").copied()
            && self.locals[body].hoisted
            && !self.locals[body].hoisted_function
        {
            let source = self.ensure_implicit_arguments();
            self.arguments_body_copy = Some((source, body));
            self.parameter_copies
                .retain(|&(from, to)| from != source || to != body);
        }
        for (parameter, body) in std::mem::take(&mut self.parameter_copies) {
            self.emit(Op::LoadLocal(parameter));
            self.emit(Op::StoreLocal(body));
        }
        let blocked = function_body_annex_b_blocked_names(params, body);
        self.with_annex_b_blocked_function_names(&blocked, |compiler| {
            compiler.predeclare_current_scope_lexicals(body);
            compiler.compile_hoisted_function_decls(body)?;
            if block_has_using(body) {
                compiler.compile_statements_with_disposal(body)?;
            } else {
                for stmt in body {
                    compiler.compile_function_body_statement(stmt)?;
                }
            }
            Ok(())
        })?;
        let argument_demand = self.arguments_demand();
        if self.arguments_owner
            && !params.names().iter().any(|name| name == "arguments")
            && self.scope_plan.implicit_arguments.is_none()
            && argument_demand
        {
            self.ensure_implicit_arguments();
        }
        self.wire_arguments_slot();
        self.emit_load_undefined();
        self.code.push(Op::Return);
        Ok(direct_parameter_slots)
    }

    /// `nested` is true once recursion descends below the top level of the body
    /// (into a block, `if`, loop, `switch` case, `try`, `with`, or label) --
    /// where a function declaration is only Annex B sloppy-mode hoistable. The
    /// top-level entry points pass `false`.
    fn collect_hoisted_locals(&mut self, body: &[Stmt], nested: bool) {
        let blocked = lexical_declared_names(body);
        let pushed_blocked = !blocked.is_empty();
        if pushed_blocked {
            self.annex_b_blocked_function_names.push(blocked);
        }
        for stmt in body {
            match stmt {
                Stmt::Block { body, .. } => self.collect_hoisted_locals(body, true),
                Stmt::If {
                    consequent,
                    alternate,
                    ..
                } => {
                    self.collect_hoisted_locals(std::slice::from_ref(consequent), true);
                    if let Some(alternate) = alternate {
                        self.collect_hoisted_locals(std::slice::from_ref(alternate), true);
                    }
                }
                Stmt::While { body, .. } | Stmt::DoWhile { body, .. } => {
                    self.collect_hoisted_locals(std::slice::from_ref(body), true);
                }
                Stmt::For { init, body, .. } => {
                    if let Some(ForInit::VarDecl {
                        declarations, kind, ..
                    }) = init
                    {
                        for declaration in declarations {
                            if *kind == VarKind::Var {
                                for name in declaration.binding.names() {
                                    self.local_slot(&name, true);
                                }
                            }
                        }
                    }
                    let blocked = init.as_ref().map_or_else(Vec::new, for_init_lexical_names);
                    self.with_annex_b_blocked_function_names(&blocked, |compiler| {
                        compiler.collect_hoisted_locals(std::slice::from_ref(body), true);
                        Ok(())
                    })
                    .expect("hoisted local collection should not fail");
                }
                Stmt::ForIn { left, body, .. } | Stmt::ForOf { left, body, .. } => {
                    if let ForInLeft::VarDecl {
                        binding,
                        kind: VarKind::Var,
                        ..
                    } = left
                    {
                        for name in binding.names() {
                            self.local_slot(&name, true);
                        }
                    }
                    let blocked = for_in_left_lexical_names(left);
                    self.with_annex_b_blocked_function_names(&blocked, |compiler| {
                        compiler.collect_hoisted_locals(std::slice::from_ref(body), true);
                        Ok(())
                    })
                    .expect("hoisted local collection should not fail");
                }
                Stmt::FunctionDecl { name, .. } => {
                    // Nested-block functions hoist to the var scope only under
                    // Annex B (sloppy mode); strict code keeps them block-scoped.
                    if (!nested || !self.strict) && !self.annex_b_function_name_blocked(name) {
                        if nested {
                            self.local_slot(name, true);
                        } else {
                            self.hoisted_function_slot(name);
                        }
                    }
                }
                Stmt::Labelled { body, .. } | Stmt::With { body, .. } => {
                    self.collect_hoisted_locals(std::slice::from_ref(body), true);
                }
                Stmt::VarDecl {
                    kind: VarKind::Var,
                    declarations,
                    ..
                } => {
                    for declaration in declarations {
                        for name in declaration.binding.names() {
                            self.local_slot(&name, true);
                        }
                    }
                }
                Stmt::Switch { cases, .. } => {
                    let blocked = switch_lexical_declared_names(cases, self.strict);
                    let pushed_switch_blocked = !blocked.is_empty();
                    if pushed_switch_blocked {
                        self.annex_b_blocked_function_names.push(blocked);
                    }
                    for case in cases {
                        self.collect_hoisted_locals(&case.consequent, true);
                    }
                    if pushed_switch_blocked {
                        self.annex_b_blocked_function_names
                            .pop()
                            .expect("Annex B function blocklist stack should be balanced");
                    }
                }
                Stmt::Try {
                    block,
                    handler,
                    finalizer,
                    ..
                } => {
                    self.collect_hoisted_locals(block, true);
                    if let Some(handler) = handler {
                        let blocked = catch_param_annex_b_blocked_names(handler.param.as_ref());
                        self.with_annex_b_blocked_function_names(&blocked, |compiler| {
                            compiler.collect_hoisted_locals(&handler.body, true);
                            Ok(())
                        })
                        .expect("hoisted local collection should not fail");
                    }
                    if let Some(finalizer) = finalizer {
                        self.collect_hoisted_locals(finalizer, true);
                    }
                }
                Stmt::Expr(_)
                | Stmt::Return { .. }
                | Stmt::Throw { .. }
                | Stmt::Debugger { .. }
                | Stmt::Break { .. }
                | Stmt::Continue { .. }
                | Stmt::VarDecl { .. }
                | Stmt::ClassDecl { .. }
                | Stmt::ModuleDecl(_)
                | Stmt::Empty => {}
            }
        }
        if pushed_blocked {
            self.annex_b_blocked_function_names
                .pop()
                .expect("Annex B function blocklist stack should be balanced");
        }
    }

    fn local_slot_with_kind(
        &mut self,
        name: &str,
        hoisted: bool,
        compiler_temporary: bool,
    ) -> usize {
        if hoisted && self.global_scope && !compiler_temporary {
            self.global_hoisted.insert(name.to_owned());
        }
        // An unresolved reference in a parameter expression is not a body
        // declaration. Keep its fallback slot separate from a later own var.
        if hoisted
            && self.body_var_split
            && !compiler_temporary
            && self
                .local_slots
                .get(name)
                .is_some_and(|&slot| self.locals[slot].sloppy_global_fallback)
        {
            self.local_slots.remove(name);
        }
        let parameter_copy = self.local_slots.get(name).copied().filter(|&slot| {
            hoisted
                && !compiler_temporary
                && self.body_var_split
                && (self.locals[slot].parameter
                    || self
                        .scope_plan
                        .implicit_arguments
                        .is_some_and(|implicit| implicit.0 == slot))
        });
        if parameter_copy.is_some() {
            self.local_slots.remove(name);
        }
        if let Some(slot) = self.local_slots.get(name) {
            if hoisted {
                self.locals[*slot].hoisted = true;
            }
            if compiler_temporary {
                self.locals[*slot].compiler_temporary = true;
            }
            return *slot;
        }
        let slot = self.locals.len();
        if !compiler_temporary && name != "this" && !name.starts_with('\0') {
            self.scope_plan.declare(name, slot, false);
        }
        self.locals.push(Local {
            name: name.to_owned(),
            compiler_temporary,
            hoisted,
            hoisted_function: false,
            parameter: false,
            catch_binding: false,
            mutable: true,
            from_env: true,
            sloppy_global_fallback: false,
        });
        self.local_slots.insert(name.to_owned(), slot);
        if let Some(parameter) = parameter_copy {
            self.parameter_copies.push((parameter, slot));
        }
        slot
    }

    pub(super) fn local_slot(&mut self, name: &str, hoisted: bool) -> usize {
        self.local_slot_with_kind(name, hoisted, false)
    }

    pub(super) fn compiler_temporary_slot(&mut self, name: &str, hoisted: bool) -> usize {
        self.local_slot_with_kind(name, hoisted, true)
    }

    /// Materializes an own `arguments` slot so a nested arrow can
    /// capture it. The declaring function receives the value from call setup,
    /// not from its parent's indexed-upvalue vector; the arrow's corresponding
    /// captured slot is independently marked `from_env` when it is recompiled.
    pub(super) fn own_call_frame_slot(&mut self, name: &str) -> usize {
        if name == "arguments"
            && let Some(slot) = self.resolve_local_slot(name)
        {
            return slot;
        }
        let slot = self.local_slot(name, false);
        self.locals[slot].from_env = false;
        if name == "arguments" {
            if let Some(index) = self
                .scope_plan
                .declaration_by_slot
                .get(slot)
                .copied()
                .flatten()
            {
                self.scope_plan.declarations[index].2 = crate::binding::ScopeId(0);
            }
            self.scope_plan.implicit_arguments = Some(crate::binding::LocalSlot(slot));
        }
        slot
    }

    fn hoisted_function_slot(&mut self, name: &str) -> usize {
        let slot = self.local_slot(name, true);
        self.locals[slot].hoisted_function = true;
        slot
    }

    pub(super) fn parameter_slot(&mut self, name: &str) -> usize {
        let slot = self.local_slot(name, true);
        self.locals[slot].parameter = true;
        slot
    }

    #[inline(never)]
    fn push_annex_b_blocked(&mut self, names: &[String]) -> bool {
        if names.is_empty() {
            return false;
        }
        self.annex_b_blocked_function_names.push(names.to_vec());
        true
    }

    #[inline(never)]
    fn pop_annex_b_blocked(&mut self) {
        self.annex_b_blocked_function_names
            .pop()
            .expect("Annex B function blocklist stack should be balanced");
    }

    #[inline(always)]
    pub(super) fn with_annex_b_blocked_function_names<T>(
        &mut self,
        names: &[String],
        compile: impl FnOnce(&mut Self) -> Result<T, RuntimeError>,
    ) -> Result<T, RuntimeError> {
        let pushed = self.push_annex_b_blocked(names);
        let result = compile(self);
        if pushed {
            self.pop_annex_b_blocked();
        }
        result
    }

    pub(super) fn annex_b_function_name_blocked(&self, name: &str) -> bool {
        self.annex_b_blocked_function_names
            .iter()
            .rev()
            .any(|names| names.iter().any(|blocked| blocked == name))
    }

    pub(super) fn annex_b_function_name_blocked_by_outer_scope(&self, name: &str) -> bool {
        self.annex_b_blocked_function_names
            .iter()
            .rev()
            .skip(1)
            .any(|names| names.iter().any(|blocked| blocked == name))
    }

    pub(super) fn annex_b_arguments_function_name_blocked(&self, name: &str) -> bool {
        name == "arguments" && self.annex_b_function_name_blocked(name)
    }

    #[inline(never)]
    pub(super) fn const_slot(&mut self, value: Value) -> usize {
        self.constants.push(value);
        self.constants.len() - 1
    }

    pub(super) fn emit(&mut self, op: Op) -> usize {
        self.scope_plan.record_pc(self.code.len());
        if matches!(
            op,
            Op::NewFunction { .. }
                | Op::NewClass { .. }
                | Op::CallDirectEval { .. }
                | Op::CallDirectEvalSpread { .. }
        ) {
            self.scope_plan.exposure_site(self.code.len());
        }
        self.code.push(op);
        self.code.len() - 1
    }

    /// Whether the last emitted instruction may be rewritten or removed.
    ///
    /// It may not if any jump can land on it or after it: the target was fixed
    /// against the current indices, and removing an instruction shifts every
    /// later one down while the target stays put. `(cond ? a : b).x` is the
    /// case that exposed this -- the conditional's `Jump` had already been
    /// patched past the `LoadLocal` that the named-property peephole then
    /// removed, so the true branch jumped over the property read entirely and
    /// the expression evaluated to the object itself.
    pub(super) fn tail_is_fusable(&self) -> bool {
        self.code
            .len()
            .checked_sub(1)
            .is_some_and(|last| self.highest_jump_target <= last)
    }

    pub(super) fn patch_jump(&mut self, at: usize, target: usize) {
        // Record the furthest instruction any jump can land on. A peephole that
        // rewrites the tail of `code` must not disturb an instruction at or
        // after this point: removing one shifts every later instruction down
        // while the recorded target stays put, so the jump lands past where it
        // meant to. See `Compiler::tail_is_fusable`.
        self.highest_jump_target = self.highest_jump_target.max(target);
        match &mut self.code[at] {
            Op::Jump(dest)
            | Op::JumpIfFalse(dest)
            | Op::JumpIfTrue(dest)
            | Op::JumpIfNotNullish(dest)
            | Op::AbruptJump(dest) => *dest = target,
            _ => unreachable!("attempted to patch a non-jump instruction"),
        }
    }

    /// Starts a finalizer that only abrupt completions enter: `for-of` and
    /// destructuring run their normal completion elsewhere.
    pub(super) fn begin_finalizer(&mut self) -> Finalizer {
        let kind = self.temp_local("completion_kind");
        let value = self.temp_local("completion_value");
        debug_assert_eq!(value, kind + 1, "completion slots must be adjacent");
        let target = self.code.len();
        self.highest_jump_target = self.highest_jump_target.max(target);
        Finalizer {
            target,
            completion: CompletionSlots(kind),
        }
    }

    pub(super) fn end_finalizer(&mut self, finalizer: Finalizer) {
        self.emit(Op::EndFinally(finalizer.completion));
        self.highest_jump_target = self.highest_jump_target.max(self.code.len());
    }

    pub(super) fn temp_local(&mut self, prefix: &str) -> usize {
        let name = format!("\0\0{prefix}_{}", self.next_temp);
        self.next_temp += 1;
        self.compiler_temporary_slot(&name, true)
    }

    pub(super) fn push_loop(&mut self) {
        let labels = self.take_pending_labels();
        self.loop_stack.push(LoopContext {
            register: self.completion,
            allows_continue: true,
            allows_unlabeled_break: true,
            labels,
            ..LoopContext::default()
        });
    }

    pub(super) fn push_breakable(&mut self, allows_unlabeled_break: bool) {
        let labels = self.take_pending_labels();
        self.loop_stack.push(LoopContext {
            register: self.completion,
            allows_continue: false,
            allows_unlabeled_break,
            labels,
            ..LoopContext::default()
        });
    }

    fn push_label(&mut self, label: String) {
        self.pending_labels.push(label);
    }

    fn take_pending_labels(&mut self) -> Vec<String> {
        std::mem::take(&mut self.pending_labels)
    }

    pub(super) fn pop_loop(&mut self) -> LoopContext {
        self.loop_stack
            .pop()
            .expect("loop context should be balanced")
    }

    /// Resets the completion register to `undefined`: the entry of a
    /// statement whose completion is UpdateEmpty(C, undefined) or whose
    /// accumulator V starts as `undefined`.
    pub(super) fn reset_completion(&mut self) {
        if let Some(register) = self.completion {
            self.emit_load_undefined();
            self.emit(Op::StoreLocal(register));
        }
    }

    /// Compiles `body` with `register` as the completion register.
    pub(super) fn with_completion<T>(
        &mut self,
        register: Option<usize>,
        body: impl FnOnce(&mut Self) -> Result<T, RuntimeError>,
    ) -> Result<T, RuntimeError> {
        let outer = std::mem::replace(&mut self.completion, register);
        let result = body(self);
        self.completion = outer;
        result
    }

    #[inline(never)]
    fn compile_loop_jump(
        &mut self,
        label: Option<&str>,
        is_continue: bool,
    ) -> Result<(), RuntimeError> {
        let index = if is_continue {
            self.continue_context_index(label)
        } else {
            self.break_context_index(label)
        };
        let Some(index) = index else {
            return Err(Self::invalid_jump_target_error(is_continue, label));
        };
        let jump = self.emit(Op::AbruptJump(usize::MAX));
        let carried = self.carried_completion(index);
        let context = &mut self.loop_stack[index];
        match (is_continue, carried) {
            (true, Some(source)) => context.carried_continues.push((source, jump)),
            (true, None) => context.continues.push(jump),
            (false, Some(source)) => context.carried_breaks.push((source, jump)),
            (false, None) => context.breaks.push(jump),
        }
        Ok(())
    }

    #[cold]
    #[inline(never)]
    fn invalid_jump_target_error(is_continue: bool, label: Option<&str>) -> RuntimeError {
        let kw = if is_continue { "continue" } else { "break" };
        let message = match label {
            Some(label) => format!("SyntaxError: undefined {kw} label: {label}"),
            None => format!("SyntaxError: Illegal {kw} statement"),
        };
        RuntimeError {
            thrown: None,
            message,
        }
    }

    pub(super) fn compile_break(&mut self, label: Option<&str>) -> Result<(), RuntimeError> {
        self.compile_loop_jump(label, false)
    }

    pub(super) fn compile_continue(&mut self, label: Option<&str>) -> Result<(), RuntimeError> {
        self.compile_loop_jump(label, true)
    }

    /// The register a jump to `loop_stack[index]` must carry its value from,
    /// when that is not the target's own register. The completion value of
    /// a break/continue is the running value of its innermost register (every
    /// statement between it and that register's owner has already applied its
    /// UpdateEmpty there), and only a `finally` block owns a register inside
    /// a target.
    fn carried_completion(&self, index: usize) -> Option<usize> {
        let target = self.loop_stack[index].register;
        debug_assert_eq!(
            self.completion.is_some(),
            target.is_some(),
            "a jump and its target observe completion values alike"
        );
        self.completion.filter(|&source| Some(source) != target)
    }

    fn break_context_index(&self, label: Option<&str>) -> Option<usize> {
        match label {
            Some(label) => self
                .loop_stack
                .iter()
                .rposition(|context| context.labels.iter().any(|item| item == label)),
            None => self
                .loop_stack
                .iter()
                .rposition(|context| context.allows_unlabeled_break),
        }
    }

    fn continue_context_index(&self, label: Option<&str>) -> Option<usize> {
        self.loop_stack.iter().rposition(|context| {
            context.allows_continue
                && label.is_none_or(|label| context.labels.iter().any(|item| item == label))
        })
    }

    /// Lands every break of `context` at the next instruction. A carried
    /// break first passes through a stub that publishes its value; the
    /// stubs sit behind a jump, so fall-through pays nothing when there are
    /// none.
    pub(super) fn land_breaks(&mut self, context: &LoopContext) {
        if !context.carried_breaks.is_empty() {
            let over = self.emit(Op::Jump(usize::MAX));
            let stubs = self.emit_carry_stubs(&context.carried_breaks, context.register);
            let done = self.code.len();
            self.patch_jump(over, done);
            for stub in stubs {
                self.patch_jump(stub, done);
            }
        }
        let done = self.code.len();
        for jump in &context.breaks {
            self.patch_jump(*jump, done);
        }
    }

    /// Lands every continue of `context` at `target`. Must be called where
    /// fall-through cannot reach (right after the loop's back edge) and inside
    /// the same protected regions as `target`, because a carried continue's
    /// stub is emitted here.
    pub(super) fn land_continues(&mut self, context: &LoopContext, target: usize) {
        for jump in &context.continues {
            self.patch_jump(*jump, target);
        }
        for stub in self.emit_carry_stubs(&context.carried_continues, context.register) {
            self.patch_jump(stub, target);
        }
    }

    /// Emits one `register = source` stub per carried jump, returning the
    /// stubs' unpatched exit jumps.
    fn emit_carry_stubs(
        &mut self,
        carried: &[(usize, usize)],
        register: Option<usize>,
    ) -> Vec<usize> {
        let Some(register) = register else {
            debug_assert!(carried.is_empty(), "carried value without a register");
            return Vec::new();
        };
        carried
            .iter()
            .map(|&(source, jump)| {
                let stub = self.code.len();
                self.patch_jump(jump, stub);
                self.emit(Op::LoadLocal(source));
                self.emit(Op::StoreLocal(register));
                self.emit(Op::Jump(usize::MAX))
            })
            .collect()
    }

    /// The exit of an iteration or `switch`: breaks land here, then the
    /// per-iteration lexical slots are cleared on every way out.
    pub(super) fn land_loop_exit(&mut self, cleanup_slots: &[usize], context: &LoopContext) {
        self.land_breaks(context);
        for slot in cleanup_slots {
            self.emit(Op::ClearLocal(*slot));
        }
    }

    /// Compiles one statement. A statement leaves nothing on the operand
    /// stack; its completion value, when it has one, goes to the completion
    /// register (`Compiler::completion`).
    pub(super) fn compile_stmt(&mut self, stmt: &Stmt) -> Result<(), RuntimeError> {
        self.with_compile_depth(|this| this.compile_stmt_inner(stmt))
    }

    fn compile_stmt_inner(&mut self, stmt: &Stmt) -> Result<(), RuntimeError> {
        match stmt {
            Stmt::Expr(expr) => self.compile_expression_statement(expr),
            Stmt::Block { body, .. } => {
                if block_has_using(body) {
                    self.compile_disposable_block(body)
                } else {
                    self.compile_block_body(body)
                }
            }
            Stmt::If {
                test,
                consequent,
                alternate,
                ..
            } => self.compile_if(test, consequent, alternate.as_deref()),
            Stmt::While { test, body, .. } => self.compile_while(test, body),
            Stmt::DoWhile { body, test, .. } => self.compile_do_while(body, test),
            Stmt::For {
                init,
                test,
                update,
                body,
                ..
            } => self.compile_for(init.as_ref(), test.as_ref(), update.as_ref(), body),
            Stmt::ForIn {
                left, right, body, ..
            } => self.compile_for_in(left, right, body),
            Stmt::ForOf {
                left,
                right,
                body,
                is_await,
                ..
            } => {
                if *is_await {
                    return self.compile_for_await_of(left, right, body);
                }
                self.compile_for_of(left, right, body)
            }
            Stmt::Return { argument, .. } => {
                if let Some(argument) = argument {
                    self.compile_expr(argument)?;
                    if self.async_generator_body {
                        self.emit(Op::Await);
                    }
                } else {
                    self.emit_load_undefined();
                }
                self.emit(Op::Return);
                Ok(())
            }
            Stmt::Throw { argument, .. } => {
                if let Some(argument) = argument {
                    self.compile_expr(argument)?;
                } else {
                    self.emit_load_undefined();
                }
                self.emit(Op::Throw);
                Ok(())
            }
            Stmt::Debugger { .. } | Stmt::Empty => Ok(()),
            Stmt::VarDecl {
                kind, declarations, ..
            } => self.compile_var_decl_bindings(*kind, declarations),
            Stmt::With { object, body, .. } => self.compile_with(object, body),
            Stmt::Labelled { label, body, .. } => self.compile_labelled(label, body),
            Stmt::Break { label, .. } => self.compile_break(label.as_deref()),
            Stmt::Continue { label, .. } => self.compile_continue(label.as_deref()),
            Stmt::Switch {
                discriminant,
                cases,
                ..
            } => self.compile_switch(discriminant, cases),
            Stmt::Try {
                block,
                handler,
                finalizer,
                ..
            } => self.compile_try(block, handler.as_ref(), finalizer.as_deref()),
            Stmt::FunctionDecl { .. } => {
                self.emit_annex_b_function_copy(stmt);
                Ok(())
            }
            Stmt::ClassDecl { name, body, .. } => {
                // Class declarations create a lexical (`let`-like) binding.
                let slot = self.declare_lexical_slot(name, true);
                self.emit(Op::ClearLocal(slot));
                self.with_scope_kind(crate::binding::ScopeKind::ClassName, |compiler| {
                    let storage_name =
                        format!("\0class_decl_inner:{}:{}", name, compiler.locals.len());
                    let inner_slot =
                        compiler.declare_lexical_slot_with_storage_name(name, &storage_name, false);
                    compiler.emit(Op::ClearLocal(inner_slot));
                    compiler.compile_bound_class(name, inner_slot, body)?;
                    Ok(())
                })?;
                self.emit(Op::StoreLocal(slot));
                Ok(())
            }
            Stmt::ModuleDecl(_) => Err(super::util::unsupported_module_item()),
        }
    }

    /// Compiles a statement slice, eliding completion bookkeeping for any
    /// statement whose normal completion value is unconditionally overwritten
    /// by a later statement in the same slice and cannot escape via
    /// `break`/`continue`.
    pub(super) fn compile_statement_slice(&mut self, body: &[Stmt]) -> Result<(), RuntimeError> {
        if self.completion.is_none() {
            for stmt in body {
                self.compile_stmt(stmt)?;
            }
            return Ok(());
        }
        let in_loop_or_label = !self.loop_stack.is_empty();
        let mut dead = vec![false; body.len()];
        let mut next_overwrites = false;
        for (idx, stmt) in body.iter().enumerate().rev() {
            let may_jump = in_loop_or_label && stmt_contains_break_or_continue(stmt);
            dead[idx] = next_overwrites && !may_jump;
            if may_jump {
                next_overwrites = false;
            } else if stmt_always_overwrites_completion(stmt) {
                next_overwrites = true;
            }
        }
        for (stmt, is_dead) in body.iter().zip(dead) {
            if is_dead {
                self.with_completion(None, |compiler| compiler.compile_stmt(stmt))?;
            } else {
                self.compile_stmt(stmt)?;
            }
        }
        Ok(())
    }

    /// Compiles a script, eval or module statement list, leaving its
    /// completion value on the operand stack.
    fn compile_script_statement_list(&mut self, body: &[Stmt]) -> Result<(), RuntimeError> {
        let register = self.temp_local("script_result");
        self.emit_load_undefined();
        self.emit(Op::StoreLocal(register));
        self.with_completion(Some(register), |compiler| {
            if block_has_using(body) {
                compiler.compile_statements_with_disposal(body)
            } else {
                compiler.compile_statement_slice(body)
            }
        })?;
        self.emit(Op::LoadLocal(register));
        Ok(())
    }

    /// Compiles an expression statement: its value goes to the completion
    /// register, or is discarded where nothing observes it.
    fn compile_expression_statement(&mut self, expr: &qjs_ast::Expr) -> Result<(), RuntimeError> {
        if let Some(register) = self.completion {
            // Release any prior iteration's completion value before evaluating
            // `expr` so in-place string append (`s += ...`) sees a unique Rc
            // even when the loop is the final statement of a script/eval.
            self.emit_load_undefined();
            self.emit(Op::StoreLocal(register));
            self.compile_expr(expr)?;
            self.emit(Op::StoreLocal(register));
            return Ok(());
        }
        if !self.compile_discarded_expression(expr)? {
            self.compile_expr(expr)?;
            self.emit(Op::Pop);
        }
        Ok(())
    }

    /// A top-level statement of a function body. Like any statement where no
    /// completion is observable, except that an expression statement's value
    /// is left where it lands: the frame's operand stack is discarded when
    /// the body returns, and a `Pop` per statement would cost more
    /// instructions than it saves.
    fn compile_function_body_statement(&mut self, stmt: &Stmt) -> Result<(), RuntimeError> {
        debug_assert!(self.completion.is_none());
        if let Stmt::Expr(expr) = stmt {
            if !self.compile_discarded_expression(expr)? {
                self.compile_expr(expr)?;
                self.emit(Op::Pop);
            }
            return Ok(());
        }
        self.compile_stmt(stmt)
    }

    /// Compiles an expression whose value nothing uses without producing the
    /// value, when that saves work; returns whether it did. A plain identifier
    /// assignment -- the most frequent statement form in ordinary code --
    /// compiles to the store alone, dropping both the value duplication and
    /// the instruction that would discard it.
    pub(super) fn compile_discarded_expression(
        &mut self,
        expr: &qjs_ast::Expr,
    ) -> Result<bool, RuntimeError> {
        match expr {
            qjs_ast::Expr::Assignment {
                target: target @ qjs_ast::AssignmentTarget::Identifier { .. },
                op,
                value,
                ..
            } => {
                if *op == qjs_ast::AssignmentOp::Assign {
                    self.compile_assign_discarded(target, value)?;
                    return Ok(true);
                }
                // A compound assignment in statement position is the shape of
                // `sum += term` and `text += "literal"`. Producing its value costs a
                // duplication plus the instruction that discards it, and -- worse --
                // a held copy keeps a uniquely held string from being appended to in
                // place, making repeated `+=` quadratic.
                if Self::compound_assign_can_discard(target, *op) {
                    self.compile_compound_assign_discarded(target, *op, value)?;
                    return Ok(true);
                }
                Ok(false)
            }
            qjs_ast::Expr::Update {
                target: target @ qjs_ast::AssignmentTarget::Identifier { .. },
                op,
                prefix,
                ..
            } => {
                self.compile_update_discarded(target, *op, *prefix)?;
                Ok(true)
            }
            qjs_ast::Expr::Sequence { expressions, .. } if !expressions.is_empty() => {
                for sub in expressions {
                    if !self.compile_discarded_expression(sub)? {
                        self.compile_expr(sub)?;
                        self.emit(Op::Pop);
                    }
                }
                Ok(true)
            }
            _ => Ok(false),
        }
    }

    /// Whether the code currently being compiled is inside a `with` body, so
    /// identifier references must consult the with-object stack at runtime.
    pub(super) fn inside_with(&self) -> bool {
        self.with_depth > 0
    }

    pub(super) fn inside_current_with(&self) -> bool {
        self.with_depth > self.with_base_depth
    }

    pub(super) fn identifier_needs_with_resolution(&self, slot: Option<usize>) -> bool {
        self.inside_current_with()
            || (self.inside_with()
                && slot.is_none_or(|slot| self.locals[slot].is_received_upvalue()))
    }

    fn compile_labelled(&mut self, label: &str, body: &Stmt) -> Result<(), RuntimeError> {
        if stmt_accepts_pending_label(body) {
            self.push_label(label.to_owned());
            return self.compile_stmt(body);
        }

        // A labelled statement shares the enclosing completion register: a
        // `break` to it completes it normally with the break's value, which
        // may be empty (`1; L: break L;` is 1).
        self.push_label(label.to_owned());
        self.push_breakable(false);
        self.compile_stmt(body)?;
        let context = self.pop_loop();
        self.land_breaks(&context);
        Ok(())
    }
}

fn stmt_always_overwrites_completion(stmt: &Stmt) -> bool {
    matches!(
        stmt,
        Stmt::Expr(_)
            | Stmt::If { .. }
            | Stmt::While { .. }
            | Stmt::DoWhile { .. }
            | Stmt::For { .. }
            | Stmt::ForIn { .. }
            | Stmt::ForOf { .. }
            | Stmt::Switch { .. }
            | Stmt::Try { .. }
            | Stmt::With { .. }
    )
}

fn stmt_contains_break_or_continue(stmt: &Stmt) -> bool {
    match stmt {
        Stmt::Break { .. } | Stmt::Continue { .. } => true,
        Stmt::Block { body, .. } => body.iter().any(stmt_contains_break_or_continue),
        Stmt::If {
            consequent,
            alternate,
            ..
        } => {
            stmt_contains_break_or_continue(consequent)
                || alternate
                    .as_deref()
                    .is_some_and(stmt_contains_break_or_continue)
        }
        Stmt::While { body, .. }
        | Stmt::DoWhile { body, .. }
        | Stmt::For { body, .. }
        | Stmt::ForIn { body, .. }
        | Stmt::ForOf { body, .. }
        | Stmt::With { body, .. }
        | Stmt::Labelled { body, .. } => stmt_contains_break_or_continue(body),
        Stmt::Switch { cases, .. } => cases
            .iter()
            .any(|c| c.consequent.iter().any(stmt_contains_break_or_continue)),
        Stmt::Try {
            block,
            handler,
            finalizer,
            ..
        } => {
            block.iter().any(stmt_contains_break_or_continue)
                || handler
                    .as_ref()
                    .is_some_and(|h| h.body.iter().any(stmt_contains_break_or_continue))
                || finalizer
                    .as_ref()
                    .is_some_and(|f| f.iter().any(stmt_contains_break_or_continue))
        }
        Stmt::Expr(_)
        | Stmt::Return { .. }
        | Stmt::Throw { .. }
        | Stmt::Debugger { .. }
        | Stmt::Empty
        | Stmt::VarDecl { .. }
        | Stmt::FunctionDecl { .. }
        | Stmt::ClassDecl { .. }
        | Stmt::ModuleDecl(_) => false,
    }
}
