use qjs_ast::{FunctionParams, Stmt};

use crate::RuntimeError;

use crate::bytecode::compiler::Compiler;
use crate::bytecode::compiler_lexical::LexicalCapture;
use crate::bytecode::ir::Bytecode;

#[allow(clippy::too_many_arguments)]
fn compile_with_captured_lexicals(
    params: &FunctionParams,
    body: &[Stmt],
    is_strict: bool,
    is_generator: bool,
    is_async: bool,
    with_base_depth: usize,
    captured_lexicals: &[(&str, &str, bool)],
    source: &std::rc::Rc<str>,
    source_is_wtf16: bool,
    source_may_contain_eval: bool,
    arguments_owner: bool,
    enclosing_dynamic_scope: bool,
) -> Result<Bytecode, RuntimeError> {
    let mut compiler = Compiler::function_compiler_with_base_with_depth(
        is_strict,
        is_generator && is_async,
        with_base_depth,
    );
    compiler.is_generator = is_generator;
    compiler.arguments_owner = arguments_owner;
    compiler.source = source.clone();
    compiler.source_is_wtf16 = source_is_wtf16;
    compiler.source_may_contain_eval = source_may_contain_eval;
    compiler.enclosing_dynamic_scope = enclosing_dynamic_scope;
    for (name, storage_name, mutable) in captured_lexicals {
        compiler.declare_captured_lexical_slot_with_storage_name(name, storage_name, *mutable);
    }
    compiler.compile_function(params, body)
}

fn runtime_lexical_captures(captures: Vec<LexicalCapture>) -> Vec<(String, usize)> {
    captures
        .into_iter()
        .map(|capture| (capture.storage_name, capture.slot))
        .collect()
}

impl Compiler {
    /// Slices the retained source text for a function whose source span is
    /// `span`, for `Function.prototype.toString`. Returns `None` when no source
    /// is available (synthesized bodies) or the span is out of range, falling
    /// back to the `[native code]` form.
    pub(in crate::bytecode) fn function_source_text(
        &self,
        span: qjs_ast::Span,
    ) -> Option<crate::JsString> {
        self.source
            .get(span.start..span.end)
            .map(|source| self.canonical_function_source(source))
    }

    pub(in crate::bytecode) fn canonical_function_source(&self, source: &str) -> crate::JsString {
        if self.source_is_wtf16 {
            crate::JsString::from_lexer_wtf16(source)
        } else {
            crate::JsString::from_utf8_str(source)
        }
    }

    /// Conservative proof matching `Vm::closure_scope_cursor`: returns `true`
    /// whenever a nested function compiled inside `self` might receive a
    /// runtime `ScopeCursor` from an enclosing `with`, direct `eval`, or
    /// dynamic ancestor.
    fn child_enclosing_dynamic_scope(&self) -> bool {
        if self.enclosing_dynamic_scope || self.inside_with() {
            return true;
        }
        if self.global_scope {
            return false;
        }
        // Outside `global_scope`, direct `eval` anywhere in this function's
        // body attaches a `ScopeCursor` to nested closures. `source_may_contain_eval`
        // is precomputed once per script/module instead of scanning per function.
        self.source_may_contain_eval
    }

    #[allow(clippy::too_many_arguments)]
    pub(in crate::bytecode) fn compile_nested_function_body(
        &mut self,
        params: &FunctionParams,
        body: &[Stmt],
        is_strict: bool,
        is_generator: bool,
        is_async: bool,
        local_names: &[String],
        arguments_owner: bool,
        self_name: Option<&str>,
    ) -> Result<(Bytecode, Vec<(String, usize)>), RuntimeError> {
        // A named function expression may attach `ScopeCursor::with_function_name`
        // (and propagate that cursor to nested closures), so mark it conservatively.
        let child_enclosing_dynamic = self.child_enclosing_dynamic_scope() || self_name.is_some();
        let mut bytecode = {
            // Inner functions are compiled by a fresh compiler; carry the source
            // text so their own nested functions can still slice it for
            // `Function.prototype.toString`.
            let mut compiler = if self.inside_with() {
                Compiler::function_compiler_with_base_with_depth(
                    is_strict,
                    is_generator && is_async,
                    self.with_depth,
                )
            } else {
                Compiler::function_compiler(is_strict, is_generator && is_async)
            };
            compiler.is_generator = is_generator;
            compiler.arguments_owner = arguments_owner;
            compiler.source = self.source.clone();
            compiler.source_is_wtf16 = self.source_is_wtf16;
            compiler.source_may_contain_eval = self.source_may_contain_eval;
            compiler.enclosing_dynamic_scope = child_enclosing_dynamic;
            compiler.stack_window = self.stack_window;
            compiler.compile_anchor = self.compile_anchor;
            compiler.compile_depth = self.compile_depth.saturating_add(1);
            match compiler.compile_function_classified(params, body) {
                Ok(bytecode) => bytecode,
                Err(err) => {
                    match err.kind {
                        crate::bytecode::CompileErrorKind::Parse => {
                            self.regexp_literal_error = true
                        }
                        crate::bytecode::CompileErrorKind::StackOverflow => {
                            self.stack_overflow_error = true
                        }
                        crate::bytecode::CompileErrorKind::Early => {}
                    }
                    return Err(err.error);
                }
            }
        };
        // An arrow inherits arguments only if its compiled operations can reach
        // that binding. Ordinary children establish their own arguments owner.
        if !arguments_owner
            && bytecode.binding_plan.needs_lexical_arguments
            && self.arguments_owner
            && !self.global_scope
        {
            self.own_call_frame_slot("arguments");
        }
        let mut lexical_captures = self.active_lexical_captures(&bytecode, local_names, self_name);
        if !lexical_captures.is_empty() {
            let captured_lexicals = lexical_captures
                .iter()
                .map(|capture| {
                    (
                        capture.name.as_str(),
                        capture.storage_name.as_str(),
                        self.locals[capture.slot].mutable,
                    )
                })
                .collect::<Vec<_>>();
            bytecode = compile_with_captured_lexicals(
                params,
                body,
                is_strict,
                is_generator,
                is_async,
                self.with_depth,
                &captured_lexicals,
                &self.source,
                self.source_is_wtf16,
                self.source_may_contain_eval,
                arguments_owner,
                child_enclosing_dynamic,
            )?;
            lexical_captures = self.active_lexical_captures(&bytecode, local_names, self_name);
        }
        Ok((bytecode, runtime_lexical_captures(lexical_captures)))
    }
}
