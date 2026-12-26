//! Binding-pattern destructuring compilation shared by declarations,
//! function parameters, loop heads, and catch parameters.

use std::rc::Rc;

use qjs_ast::{BinaryOp, BindingPattern, ObjectBindingPropertyKey, VarKind};

use crate::{RuntimeError, Value};

use crate::bytecode::compiler::Compiler;
use crate::bytecode::ir::{EnterTryOp, NamedPropertyCache, ObjectRestExclusion, Op, WithIdentOp};
use crate::bytecode::linked_code::PropertyNameId;

/// Compiler state for one protected array-destructuring region driven by a
/// lazily stepped iterator.
pub(in crate::bytecode) struct ArrayDestructuring {
    iterator_slot: usize,
    next_slot: usize,
    done_slot: usize,
    enter: usize,
}

struct PreparedBindingTarget {
    name: String,
    slot: Option<usize>,
    object_slot: Option<usize>,
    reference: Option<crate::bytecode::reference_plan::ReferenceId>,
}

impl Compiler {
    pub(in crate::bytecode) fn resolve_var_initializer_with_target(
        &mut self,
        pattern: &BindingPattern,
        kind: VarKind,
    ) -> Option<(String, Option<usize>, usize)> {
        if kind != VarKind::Var {
            return None;
        }
        let BindingPattern::Identifier { name, .. } = pattern else {
            return None;
        };
        let slot = self.resolve_local_slot(name);
        if !(self.identifier_needs_with_resolution(slot) || self.direct_eval_source && !self.strict)
        {
            return None;
        }
        let object_slot = self.temp_local("with_var_initializer_object");
        self.emit(Op::ResolveIdentWith(Box::new(WithIdentOp {
            name: name.clone(),
            slot,
            object_slot,
            is_strict: false,
        })));
        Some((name.clone(), slot, object_slot))
    }

    /// Compiles a declaration initializer, applying NamedEvaluation when the
    /// binding is a single identifier and the initializer is an anonymous
    /// function or class. Destructuring patterns never name their values, so
    /// they fall back to the ordinary expression path.
    pub(in crate::bytecode) fn compile_declaration_init(
        &mut self,
        pattern: &BindingPattern,
        init: &qjs_ast::Expr,
    ) -> Result<(), RuntimeError> {
        if let BindingPattern::Identifier { name, .. } = pattern {
            self.compile_named_expr(init, name)
        } else {
            self.compile_expr(init)
        }
    }

    pub(in crate::bytecode) fn compile_binding_initializer(
        &mut self,
        pattern: &BindingPattern,
        kind: VarKind,
    ) -> Result<(), RuntimeError> {
        self.compile_binding_initializer_with_target(pattern, kind, None)
    }

    fn compile_binding_initializer_with_target(
        &mut self,
        pattern: &BindingPattern,
        kind: VarKind,
        prepared: Option<PreparedBindingTarget>,
    ) -> Result<(), RuntimeError> {
        match pattern {
            BindingPattern::Identifier { name, .. } => {
                if let Some(prepared) = prepared {
                    if let Some(object_slot) = prepared.object_slot {
                        self.emit(Op::StoreResolvedIdentWith(Box::new(WithIdentOp {
                            name: prepared.name,
                            slot: prepared.slot,
                            object_slot,
                            is_strict: self.strict,
                        })));
                    } else {
                        let slot = self.declare_var_kind_slot(name, kind);
                        self.emit_store_var_initializer(slot, name, kind);
                    }
                    if let Some(reference) = prepared.reference {
                        self.finish_reference(reference, None, self.code.len() - 1);
                    }
                } else {
                    let slot = self.declare_var_kind_slot(name, kind);
                    self.emit_store_var_initializer(slot, name, kind);
                }
            }
            BindingPattern::Array { elements, rest, .. } => {
                let destructuring = self.begin_array_destructuring();
                for element in elements {
                    let prepared = element
                        .as_ref()
                        .and_then(|element| self.prepare_binding_target(&element.binding, kind));
                    self.emit_iterator_step(&destructuring);
                    let Some(element) = element else {
                        self.emit(Op::Pop);
                        continue;
                    };
                    self.compile_binding_default(
                        element.default.as_ref(),
                        binding_inferred_name(&element.binding),
                    )?;
                    self.compile_binding_initializer_with_target(&element.binding, kind, prepared)?;
                }
                if let Some(rest) = rest {
                    let prepared = self.prepare_binding_target(rest, kind);
                    self.emit_iterator_rest(&destructuring);
                    self.compile_binding_initializer_with_target(rest, kind, prepared)?;
                }
                self.end_array_destructuring(&destructuring);
            }
            BindingPattern::Object {
                properties, rest, ..
            } => {
                self.emit(Op::RequireObjectCoercible);
                let source_slot = self.temp_local("object_binding_source");
                self.emit(Op::StoreLocal(source_slot));
                let mut excluded = Vec::with_capacity(properties.len());
                for property in properties {
                    let exclusion = self.compile_object_binding_key(&property.key)?;
                    excluded.push(exclusion);
                    let prepared = self.prepare_binding_target(&property.binding, kind);
                    let key = excluded.last().expect("the property's own key");
                    self.emit_pattern_property_get(source_slot, key);
                    self.compile_binding_default(
                        property.default.as_ref(),
                        binding_inferred_name(&property.binding),
                    )?;
                    self.compile_binding_initializer_with_target(
                        &property.binding,
                        kind,
                        prepared,
                    )?;
                }
                if let Some(rest) = rest {
                    let prepared = self.prepare_binding_target(rest, kind);
                    self.emit(Op::LoadLocal(source_slot));
                    self.emit(Op::ObjectRestExcluding { excluded });
                    self.compile_binding_initializer_with_target(rest, kind, prepared)?;
                }
            }
        }
        Ok(())
    }

    fn prepare_binding_target(
        &mut self,
        pattern: &BindingPattern,
        kind: VarKind,
    ) -> Option<PreparedBindingTarget> {
        if kind != VarKind::Var {
            return None;
        }
        let BindingPattern::Identifier { name, .. } = pattern else {
            return None;
        };
        let declared_slot = self.declare_var_kind_slot(name, kind);
        let slot = if self.global_scope {
            None
        } else {
            self.resolve_local_slot(name).or(Some(declared_slot))
        };
        if !(self.inside_current_with() || self.direct_eval_source && !self.strict) {
            return Some(PreparedBindingTarget {
                name: name.clone(),
                slot,
                object_slot: None,
                reference: Some(self.begin_reference(name)),
            });
        }
        let object_slot = self.temp_local("with_binding_target_object");
        self.emit(Op::ResolveIdentWith(Box::new(WithIdentOp {
            name: name.clone(),
            slot,
            object_slot,
            is_strict: false,
        })));
        Some(PreparedBindingTarget {
            name: name.clone(),
            slot,
            object_slot: Some(object_slot),
            reference: None,
        })
    }

    fn compile_object_binding_key(
        &mut self,
        key: &ObjectBindingPropertyKey,
    ) -> Result<ObjectRestExclusion, RuntimeError> {
        match key {
            ObjectBindingPropertyKey::Literal(key) => Ok(ObjectRestExclusion::Literal(
                crate::JsString::from_lexer_wtf16(key),
            )),
            ObjectBindingPropertyKey::Computed(expr) => {
                self.compile_expr(expr)?;
                self.emit(Op::ToPropertyKey);
                let slot = self.temp_local("object_binding_key");
                self.emit(Op::StoreLocal(slot));
                Ok(ObjectRestExclusion::Local(slot))
            }
        }
    }

    /// Reads one property of an object pattern's source. A key written as a
    /// name is a named read like `source.key`, inline cache included.
    pub(in crate::bytecode) fn emit_pattern_property_get(
        &mut self,
        source_slot: usize,
        key: &ObjectRestExclusion,
    ) {
        match key {
            ObjectRestExclusion::Literal(key) => {
                let name = key.as_ascii().filter(|name| {
                    name.starts_with(|c: char| !c.is_ascii_digit())
                        && name
                            .bytes()
                            .all(|c| c.is_ascii_alphanumeric() || c == b'_' || c == b'$')
                });
                if let Some(name) = name {
                    self.emit(Op::GetPropNamed {
                        key: Rc::from(name),
                        name: PropertyNameId::UNASSIGNED,
                        cache: NamedPropertyCache::for_local(source_slot),
                    });
                    return;
                }
                let key = self.const_slot(Value::string(key.clone()));
                self.emit(Op::LoadLocal(source_slot));
                self.emit(Op::LoadConst(key));
            }
            ObjectRestExclusion::Local(slot) => {
                self.emit(Op::LoadLocal(source_slot));
                self.emit(Op::LoadLocal(*slot));
            }
        }
        self.emit(Op::GetProp);
    }

    pub(in crate::bytecode) fn compile_binding_uninitialized(
        &mut self,
        pattern: &BindingPattern,
        kind: VarKind,
    ) -> Result<(), RuntimeError> {
        if kind == VarKind::Var {
            return Ok(());
        }
        for name in pattern.names() {
            let slot = self.declare_var_kind_slot(&name, kind);
            self.emit_load_undefined();
            self.emit_store_var_binding(slot, &name, kind);
        }
        Ok(())
    }

    /// Emits a variable declaration's binding stores, without the statement's
    /// own completion value.
    ///
    /// `compile_stmt` appends that value; a statement list that cannot observe
    /// it calls this directly, because in a function body every `var`, `let`,
    /// and `const` statement otherwise pushed an `undefined` that nothing ever
    /// read. In `callTree` that was three of the thirty-two instructions the
    /// non-leaf path dispatches.
    pub(in crate::bytecode) fn compile_var_decl_bindings(
        &mut self,
        kind: VarKind,
        declarations: &[qjs_ast::VarDeclarator],
    ) -> Result<(), RuntimeError> {
        for declaration in declarations {
            for name in declaration.binding.names() {
                let slot = self.declare_var_kind_slot(&name, kind);
                if kind.is_lexical() {
                    self.emit(Op::ClearLocal(slot));
                }
            }
            let has_init = declaration.init.is_some();
            let mut reference = None;
            if let Some(init) = &declaration.init {
                if let Some((name, slot, object_slot)) =
                    self.resolve_var_initializer_with_target(&declaration.binding, kind)
                {
                    self.compile_declaration_init(&declaration.binding, init)?;
                    self.emit(Op::StoreResolvedIdentWith(Box::new(WithIdentOp {
                        name,
                        slot,
                        object_slot,
                        is_strict: self.strict,
                    })));
                    continue;
                }
                if kind == VarKind::Var
                    && let BindingPattern::Identifier { name, .. } = &declaration.binding
                {
                    reference = Some(self.begin_reference(name));
                }
                self.compile_declaration_init(&declaration.binding, init)?;
            }
            // A `using`/`await using` registers its initializer value with the
            // enclosing disposal scope before the binding store consumes it
            // (register ops inspect the stack top).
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
            if has_init {
                self.compile_binding_initializer(&declaration.binding, kind)?;
                if let Some(reference) = reference {
                    self.finish_reference(reference, None, self.code.len() - 1);
                }
            } else {
                self.compile_binding_uninitialized(&declaration.binding, kind)?;
            }
        }
        Ok(())
    }

    pub(in crate::bytecode) fn compile_binding_default(
        &mut self,
        default: Option<&qjs_ast::Expr>,
        inferred_name: Option<&str>,
    ) -> Result<(), RuntimeError> {
        let Some(default) = default else {
            return Ok(());
        };

        let value_slot = self.temp_local("binding_value");
        self.emit(Op::StoreLocal(value_slot));
        self.emit(Op::LoadLocal(value_slot));
        self.emit_load_undefined();
        self.emit(Op::Binary(BinaryOp::StrictEq));
        let keep_existing = self.emit(Op::JumpIfFalse(usize::MAX));
        self.emit(Op::Pop);
        // A default value bound to a single identifier (`{ f = function(){} }`,
        // `[f = () => {}]`, or a parameter default `g(f = class {})`) gets the
        // binding name via NamedEvaluation.
        if let Some(name) = inferred_name {
            self.compile_named_expr(default, name)?;
        } else {
            self.compile_expr(default)?;
        }
        let done = self.emit(Op::Jump(usize::MAX));
        let keep_existing_target = self.code.len();
        self.patch_jump(keep_existing, keep_existing_target);
        self.emit(Op::Pop);
        self.emit(Op::LoadLocal(value_slot));
        let done_target = self.code.len();
        self.patch_jump(done, done_target);
        Ok(())
    }

    /// Consumes the iterable on top of the stack, opens its iterator, caches
    /// the `next` method, and enters a protected region that closes the
    /// iterator on abrupt completion.
    pub(in crate::bytecode) fn begin_array_destructuring(&mut self) -> ArrayDestructuring {
        let iterator_slot = self.temp_local("array_pattern_iterator");
        let next_slot = self.temp_local("array_pattern_next");
        let done_slot = self.temp_local("array_pattern_done");
        self.emit(Op::GetIterator);
        self.emit(Op::StoreLocal(iterator_slot));
        self.emit(Op::GetPropNamed {
            key: Rc::from("next"),
            name: PropertyNameId::UNASSIGNED,
            cache: NamedPropertyCache::for_local(iterator_slot),
        });
        self.emit(Op::StoreLocal(next_slot));
        let false_slot = self.const_slot(Value::boolean(false));
        self.emit(Op::LoadConst(false_slot));
        self.emit(Op::StoreLocal(done_slot));
        let enter = self.emit(Op::EnterTry(Box::new(EnterTryOp {
            catch: None,
            finally: None,
            end: usize::MAX,
        })));
        ArrayDestructuring {
            iterator_slot,
            next_slot,
            done_slot,
            enter,
        }
    }

    /// Pushes the next iterator value, or undefined once exhausted.
    pub(in crate::bytecode) fn emit_iterator_step(&mut self, destructuring: &ArrayDestructuring) {
        self.emit(Op::IteratorStep {
            iterator_slot: destructuring.iterator_slot,
            next_slot: destructuring.next_slot,
            done_slot: destructuring.done_slot,
        });
    }

    /// Pushes an array holding the remaining iterator values.
    pub(in crate::bytecode) fn emit_iterator_rest(&mut self, destructuring: &ArrayDestructuring) {
        self.emit(Op::LoadLocal(destructuring.iterator_slot));
        self.emit(Op::LoadLocal(destructuring.next_slot));
        self.emit(Op::IteratorRest {
            done_slot: destructuring.done_slot,
        });
    }

    /// Ends the protected region. A normal completion closes an unfinished
    /// iterator and lets close errors propagate; a thrown completion closes it
    /// while swallowing close errors, then rethrows the original error. A
    /// generator `return()` completion is routed through the try-finally stack,
    /// so it closes the iterator and lets close errors override the return.
    pub(in crate::bytecode) fn end_array_destructuring(
        &mut self,
        destructuring: &ArrayDestructuring,
    ) {
        self.emit(Op::ExitTry);
        self.emit_close_unless_done(destructuring.iterator_slot, destructuring.done_slot, false);
        let over_catch = self.emit(Op::Jump(usize::MAX));

        let catch_target = self.code.len();
        self.emit(Op::ExitTry);
        self.emit_close_unless_done(destructuring.iterator_slot, destructuring.done_slot, true);
        self.emit(Op::Throw);

        let finalizer = self.begin_finalizer();
        self.emit_close_unless_done(destructuring.iterator_slot, destructuring.done_slot, false);
        self.end_finalizer(finalizer);

        let after = self.code.len();
        self.patch_jump(over_catch, after);
        self.finish_try(destructuring.enter, finalizer.target);
        if let Op::EnterTry(enter) = &mut self.code[destructuring.enter] {
            enter.catch = Some(catch_target);
            enter.finally = Some(finalizer);
        }
    }

    /// Emits a close of the iterator unless the done flag is set. Both paths
    /// converge after the close; the rest of the stack stays untouched.
    pub(in crate::bytecode) fn emit_close_unless_done(
        &mut self,
        iterator_slot: usize,
        done_slot: usize,
        swallow: bool,
    ) {
        self.emit(Op::LoadLocal(done_slot));
        let skip_close = self.emit(Op::JumpIfTrue(usize::MAX));
        self.emit(Op::Pop);
        self.emit(Op::LoadLocal(iterator_slot));
        self.emit(Op::IteratorClose { swallow });
        let after = self.emit(Op::Jump(usize::MAX));
        let skip_target = self.code.len();
        self.patch_jump(skip_close, skip_target);
        self.emit(Op::Pop);
        let end = self.code.len();
        self.patch_jump(after, end);
    }
    pub(in crate::bytecode) fn declare_var_kind_slot(
        &mut self,
        name: &str,
        kind: VarKind,
    ) -> usize {
        match kind {
            VarKind::Var => self.local_slot(name, true),
            VarKind::Let => self.declare_lexical_slot(name, true),
            // `using`/`await using` are immutable, block-scoped bindings. Their
            // disposal semantics are layered on separately; the binding itself
            // behaves like `const`.
            VarKind::Const | VarKind::Using | VarKind::AwaitUsing => {
                self.declare_lexical_slot(name, false)
            }
        }
    }

    fn var_initializer_slot(&self, name: &str, declared_slot: usize, kind: VarKind) -> usize {
        if kind != VarKind::Var {
            return declared_slot;
        }
        self.resolve_local_slot(name).unwrap_or(declared_slot)
    }

    pub(in crate::bytecode) fn emit_store_var_initializer(
        &mut self,
        slot: usize,
        name: &str,
        kind: VarKind,
    ) {
        if self.direct_eval_source && !self.strict && kind == VarKind::Var {
            self.emit(Op::StoreGlobalSloppy {
                slot: slot as u32,
                name: name.to_owned(),
            });
            return;
        }
        if kind == VarKind::Var && self.inside_current_with() {
            // Inside a `with`, a `var` initializer assignment is an ordinary
            // PutValue on a reference resolved through the current lexical
            // chain, which includes the with object's environment record. The
            // binding is already hoisted to `slot`, so the with-aware store
            // falls back to it when the with object lacks the property.
            let local = self.resolve_local_slot(name);
            self.emit_store_identifier(name, local, None);
            return;
        }
        let store_slot = self.var_initializer_slot(name, slot, kind);
        if store_slot != slot && kind == VarKind::Var {
            self.emit(Op::StoreLocal(store_slot));
        } else {
            self.emit_store_var_binding(store_slot, name, kind);
        }
    }

    pub(in crate::bytecode) fn emit_store_var_binding(
        &mut self,
        slot: usize,
        name: &str,
        kind: VarKind,
    ) {
        if self.global_scope && kind == VarKind::Var {
            self.emit(Op::DefineGlobalVar(name.to_owned()));
        } else {
            self.emit(Op::StoreLocal(slot));
        }
    }
}

/// The NamedEvaluation name for a binding default, or `None` when the binding
/// is a nested pattern (which never names its default value).
pub(in crate::bytecode) fn binding_inferred_name(binding: &BindingPattern) -> Option<&str> {
    match binding {
        BindingPattern::Identifier { name, .. } => Some(name),
        BindingPattern::Array { .. } | BindingPattern::Object { .. } => None,
    }
}
