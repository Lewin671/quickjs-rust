//! Lowering for array and object literals, member reads, `delete`, calls,
//! `new`, and function declarations.
//!
//! Call lowering selects among the plain, resolved, guarded-`Math` and
//! direct-`eval` call opcodes from the callee's syntactic form alone, so a
//! guarded opcode must re-check its guard at run time and fall back.

use std::rc::Rc;

use qjs_ast::{
    ArrayElement, CallArgument, Expr, Literal, MemberProperty, ObjectProperty, ObjectPropertyKey,
    ObjectPropertyKind, Span, Stmt, VarKind,
};

use crate::{
    JsString, RuntimeError, Value,
    function::{collect_function_local_names, is_strict_function_body},
    module::DEFAULT_BINDING,
    value::{JsStringBuilder, ObjectLiteralShape},
};

use crate::bytecode::compiler::Compiler;
use crate::bytecode::ir::{
    ArrayElementKind, ComputedNameKind, NewFunctionOp, ObjectPropertyMeta, Op, PropertyNameId,
    WithIdentOp, encode_index_receiver,
};
use crate::bytecode::util::{
    compile_error, parse_number_literal, super_private_error, unsupported_stmt,
};

#[cold]
#[inline(never)]
fn private_member_key_error(name: &str) -> RuntimeError {
    RuntimeError {
        thrown: None,
        message: format!("private member #{name} used as an ordinary property key"),
    }
}

#[cold]
#[inline(never)]
fn strict_delete_identifier_error(name: &str) -> RuntimeError {
    RuntimeError {
        thrown: None,
        message: format!("SyntaxError: cannot delete identifier `{name}` in strict mode"),
    }
}
use crate::bytecode::vm_props::array_index_from_number;

const ARRAY_LITERAL_CHUNK: usize = 512;
const OBJECT_DATA_LITERAL_LIMIT: usize = 512;
pub(in crate::bytecode) const MAX_INLINE_CALL_ARGUMENTS: usize = 32_767;

fn try_const_array_element(element: &ArrayElement) -> Result<Option<Value>, RuntimeError> {
    let ArrayElement::Expr(expr) = element else {
        return Ok(None);
    };
    match expr {
        Expr::Literal(Literal::Number { raw, .. }) => {
            Ok(Some(Value::number(parse_number_literal(raw)?)))
        }
        Expr::Literal(Literal::BigInt { raw, .. }) => Ok(Some(Value::bigint(
            crate::bigint::parse_bigint_literal(raw)?,
        ))),
        Expr::Literal(Literal::String { value, .. }) => Ok(Some(Value::string(
            crate::bytecode::util::typeof_name_atom(value)
                .unwrap_or_else(|| JsString::from_lexer_wtf16(value)),
        ))),
        Expr::Literal(Literal::Boolean { value, .. }) => Ok(Some(Value::boolean(*value))),
        Expr::Literal(Literal::Null { .. }) => Ok(Some(Value::null())),
        Expr::Unary {
            op: qjs_ast::UnaryOp::Minus,
            argument,
            ..
        } if matches!(argument.as_ref(), Expr::Literal(Literal::Number { .. })) => {
            let Expr::Literal(Literal::Number { raw, .. }) = argument.as_ref() else {
                unreachable!("checked literal number");
            };
            Ok(Some(Value::number(-parse_number_literal(raw)?)))
        }
        Expr::Unary {
            op: qjs_ast::UnaryOp::Plus,
            argument,
            ..
        } if matches!(argument.as_ref(), Expr::Literal(Literal::Number { .. })) => {
            let Expr::Literal(Literal::Number { raw, .. }) = argument.as_ref() else {
                unreachable!("checked literal number");
            };
            Ok(Some(Value::number(parse_number_literal(raw)?)))
        }
        _ => Ok(None),
    }
}

impl Compiler {
    pub(in crate::bytecode) fn compile_hoisted_function_decls(
        &mut self,
        body: &[Stmt],
    ) -> Result<(), RuntimeError> {
        for stmt in body {
            if let Stmt::FunctionDecl { .. } = stmt {
                self.compile_function_decl(stmt)?;
            }
        }
        Ok(())
    }

    pub(in crate::bytecode) fn compile_array(
        &mut self,
        elements: &[ArrayElement],
    ) -> Result<(), RuntimeError> {
        if elements.len() >= 4 {
            let mut const_values = Vec::with_capacity(elements.len());
            let mut all_const = true;
            for element in elements {
                match try_const_array_element(element)? {
                    Some(value) => const_values.push(value),
                    None => {
                        all_const = false;
                        break;
                    }
                }
            }
            if all_const {
                self.emit(Op::NewConstArray(Rc::from(const_values)));
                return Ok(());
            }
        }

        if elements.len() <= ARRAY_LITERAL_CHUNK {
            let element_kinds = self.compile_array_chunk(elements)?;
            self.emit(Op::NewArray {
                elements: element_kinds,
            });
            return Ok(());
        }

        let mut chunks = elements.chunks(ARRAY_LITERAL_CHUNK);
        let first = chunks.next().expect("non-empty array chunks");
        let first_kinds = self.compile_array_chunk(first)?;
        self.emit(Op::NewArray {
            elements: first_kinds,
        });
        for chunk in chunks {
            let chunk_kinds = self.compile_array_chunk(chunk)?;
            self.emit(Op::ExtendArray {
                elements: chunk_kinds,
            });
        }
        Ok(())
    }

    fn compile_array_chunk(
        &mut self,
        elements: &[ArrayElement],
    ) -> Result<Vec<ArrayElementKind>, RuntimeError> {
        let mut element_kinds = Vec::with_capacity(elements.len());
        for element in elements {
            match element {
                ArrayElement::Expr(expr) => {
                    self.compile_expr(expr)?;
                    element_kinds.push(ArrayElementKind::Expr);
                }
                ArrayElement::Elision => {
                    element_kinds.push(ArrayElementKind::Elision);
                }
                ArrayElement::Spread(expr) => {
                    self.compile_expr(expr)?;
                    element_kinds.push(ArrayElementKind::Spread);
                }
            }
        }
        Ok(element_kinds)
    }

    pub(in crate::bytecode) fn compile_object(
        &mut self,
        properties: &[ObjectProperty],
    ) -> Result<(), RuntimeError> {
        if properties.len() <= OBJECT_DATA_LITERAL_LIMIT
            && properties.iter().all(|property| {
                matches!(property.kind, ObjectPropertyKind::Data)
                    && !property.is_proto_setter
                    && matches!(property.key, ObjectPropertyKey::Literal(_))
            })
        {
            let mut keys = Vec::with_capacity(properties.len());
            for property in properties {
                let ObjectPropertyKey::Literal(key) = &property.key else {
                    unreachable!("static object literal key checked above")
                };
                let key_js = JsString::from_lexer_wtf16(key);
                keys.push(key_js.clone());
                if let qjs_ast::Expr::Function {
                    name: Some(function_name),
                    constructable: false,
                    ..
                } = &property.value
                    && function_name == key
                {
                    self.compile_function_without_name_binding(&property.value, key_js)?;
                } else {
                    self.compile_named_js_expr(&property.value, &key_js)?;
                }
            }
            self.emit(Op::NewObjectDataLiteral {
                shape: ObjectLiteralShape::new(keys),
            });
            return Ok(());
        }

        self.emit(Op::NewObjectLiteral);
        for property in properties {
            if matches!(property.kind, ObjectPropertyKind::Spread) {
                self.compile_expr(&property.value)?;
                self.emit(Op::CopyObjectSpread);
                continue;
            }
            match &property.key {
                ObjectPropertyKey::Literal(key) => {
                    let key_js = JsString::from_lexer_wtf16(key);
                    let slot = self.const_slot(Value::string(key_js.clone()));
                    self.emit(Op::LoadConst(slot));
                    // `{ f: <anon> }` names a plain property value after the
                    // key via NamedEvaluation. Object method syntax also gets
                    // that display name, but without a function-body name
                    // binding.
                    if matches!(property.kind, ObjectPropertyKind::Data)
                        && !property.is_proto_setter
                    {
                        if let qjs_ast::Expr::Function {
                            name: Some(function_name),
                            constructable: false,
                            ..
                        } = &property.value
                            && function_name == key
                        {
                            self.compile_function_without_name_binding(&property.value, key_js)?;
                            self.emit(Op::DefineObjectProperty(ObjectPropertyMeta {
                                kind: property.kind,
                                is_proto_setter: property.is_proto_setter,
                            }));
                            continue;
                        }
                        self.compile_named_js_expr(&property.value, &key_js)?;
                        self.emit(Op::DefineObjectProperty(ObjectPropertyMeta {
                            kind: property.kind,
                            is_proto_setter: property.is_proto_setter,
                        }));
                        continue;
                    }
                    if matches!(
                        property.kind,
                        ObjectPropertyKind::Getter | ObjectPropertyKind::Setter
                    ) {
                        let prefix = match property.kind {
                            ObjectPropertyKind::Getter => "get ",
                            ObjectPropertyKind::Setter => "set ",
                            _ => unreachable!("accessor kind checked above"),
                        };
                        let mut display = JsStringBuilder::with_capacity(4 + key_js.len_units());
                        display.push_str(prefix);
                        display.push_js_string(&key_js);
                        self.compile_function_without_name_binding(
                            &property.value,
                            display.finish(),
                        )?;
                        self.emit(Op::DefineObjectProperty(ObjectPropertyMeta {
                            kind: property.kind,
                            is_proto_setter: property.is_proto_setter,
                        }));
                        continue;
                    }
                }
                ObjectPropertyKey::Computed(expr) => {
                    self.compile_expr(expr)?;
                    // ToPropertyKey is part of evaluating the PropertyName and
                    // must run before the value (a computed key's `toString` is
                    // observable before the value expression). The later
                    // SetComputedFunctionName / DefineObjectProperty re-key is
                    // idempotent on the resolved key.
                    self.emit(Op::ToPropertyKey);
                    self.compile_expr(&property.value)?;
                    // A computed key names an anonymous function/accessor value
                    // via SetFunctionName (a Symbol key becomes "[description]").
                    let name_kind = match property.kind {
                        ObjectPropertyKind::Getter => Some(ComputedNameKind::Getter),
                        ObjectPropertyKind::Setter => Some(ComputedNameKind::Setter),
                        ObjectPropertyKind::Data
                            if is_anonymous_function_definition(&property.value) =>
                        {
                            Some(ComputedNameKind::Plain)
                        }
                        _ => None,
                    };
                    if let Some(kind) = name_kind {
                        self.emit(Op::SetComputedFunctionName(kind));
                    }
                    self.emit(Op::DefineObjectProperty(ObjectPropertyMeta {
                        kind: property.kind,
                        is_proto_setter: property.is_proto_setter,
                    }));
                    continue;
                }
            }
            self.compile_expr(&property.value)?;
            self.emit(Op::DefineObjectProperty(ObjectPropertyMeta {
                kind: property.kind,
                is_proto_setter: property.is_proto_setter,
            }));
        }
        Ok(())
    }

    pub(in crate::bytecode) fn compile_member_key(
        &mut self,
        property: &MemberProperty,
    ) -> Result<(), RuntimeError> {
        match property {
            MemberProperty::Named(name) => {
                let slot = self.const_slot(Value::string(name.clone().into()));
                self.emit(Op::LoadConst(slot));
                Ok(())
            }
            MemberProperty::Computed(expr) => self.compile_expr(expr),
            // Private members never reach the ordinary key path; callers route
            // them to dedicated private ops. Reaching here is a compiler bug.
            MemberProperty::Private(name) => Err(private_member_key_error(name)),
        }
    }

    pub(in crate::bytecode) fn compile_member_get(
        &mut self,
        property: &MemberProperty,
    ) -> Result<(), RuntimeError> {
        match property {
            MemberProperty::Named(name) => {
                let cache = if let Some(Op::LoadLocal(slot)) = self.code.last()
                    && self.tail_is_fusable()
                {
                    let slot = *slot;
                    self.code.pop();
                    crate::bytecode::ir::NamedPropertyCache::for_local(slot)
                } else {
                    Default::default()
                };
                self.emit(Op::GetPropNamed {
                    key: Rc::from(name.as_str()),
                    name: PropertyNameId::UNASSIGNED,
                    cache,
                });
                return Ok(());
            }
            MemberProperty::Computed(expr) => {
                if let Expr::Literal(Literal::Number { raw, .. }) = expr.as_ref() {
                    let number = parse_number_literal(raw)?;
                    if let Some(index) = array_index_from_number(number) {
                        // Keep the hot `Op` layout unchanged by fusing a local
                        // receiver into the index word when the shared IR
                        // codec says the host representation can hold it.
                        let encoded = if let Some(Op::LoadLocal(slot)) = self.code.last()
                            && self.tail_is_fusable()
                            && let Some(encoded) = encode_index_receiver(index, Some(*slot))
                        {
                            self.code.pop();
                            encoded
                        } else {
                            encode_index_receiver(index, None)
                                .expect("an array index always fits without a fused receiver")
                        };
                        self.emit(Op::GetPropIndex(encoded));
                        return Ok(());
                    }
                }
            }
            MemberProperty::Private(_) => {}
        }
        self.compile_member_key(property)?;
        self.emit(Op::GetProp);
        Ok(())
    }

    pub(in crate::bytecode) fn compile_delete(
        &mut self,
        argument: &Expr,
    ) -> Result<(), RuntimeError> {
        match argument {
            Expr::Member {
                object, property, ..
            } => {
                // Deleting a SuperReference is a runtime ReferenceError, thrown
                // before the property key is evaluated (so `delete super[expr]`
                // never runs `expr`). Emit the throw without compiling either
                // operand.
                if matches!(object.as_ref(), Expr::Super { .. }) {
                    self.emit(Op::ThrowReferenceError(
                        "Unsupported reference to 'super'".to_owned(),
                    ));
                    return Ok(());
                }
                self.compile_expr(object)?;
                self.compile_member_key(property)?;
                self.emit(Op::DeleteProp {
                    is_strict: self.strict,
                });
            }
            Expr::Identifier { name, .. } => {
                if self.strict {
                    return Err(strict_delete_identifier_error(name));
                }
                let slot = self.resolve_local_slot(name);
                if self.identifier_needs_with_resolution(slot) {
                    self.emit(Op::DeleteIdentWith(Box::new(WithIdentOp {
                        name: name.clone(),
                        slot,
                        object_slot: 0,
                        is_strict: false,
                    })));
                } else {
                    self.emit(Op::DeleteIdent(name.clone()));
                }
            }
            _ => {
                self.compile_expr(argument)?;
                self.emit(Op::Pop);
                let slot = self.const_slot(Value::boolean(true));
                self.emit(Op::LoadConst(slot));
            }
        }
        Ok(())
    }

    /// Preserve GetThisValue for an identifier selected through an object
    /// environment. Resolution and Get happen once, before argument effects.
    /// Leaves [receiver, callee], for ordinary/optional/tagged call forms.
    pub(in crate::bytecode) fn compile_with_callee_reference(&mut self, callee: &Expr) -> bool {
        let Expr::Identifier { name, .. } = callee else {
            return false;
        };
        let slot = self.resolve_local_slot(name);
        if !self.identifier_needs_with_resolution(slot) {
            return false;
        }
        let object_slot = self.temp_local("with_call_object");
        self.emit(Op::ResolveIdentWith(Box::new(WithIdentOp {
            name: name.clone(),
            slot,
            object_slot,
            is_strict: false,
        })));
        self.emit(Op::LoadLocal(object_slot));
        self.emit(Op::LoadResolvedIdentWith(Box::new(WithIdentOp {
            name: name.clone(),
            slot,
            object_slot,
            is_strict: self.strict,
        })));
        true
    }

    pub(in crate::bytecode) fn compile_call(
        &mut self,
        callee: &Expr,
        arguments: &[CallArgument],
    ) -> Result<(), RuntimeError> {
        let has_spread = arguments
            .iter()
            .any(|argument| matches!(argument, CallArgument::Spread(_)));
        if !has_spread && arguments.len() > MAX_INLINE_CALL_ARGUMENTS {
            return Err(compile_error("SyntaxError: too many call arguments"));
        }

        // `obj?.method(...)` / `a?.b.c(...)`: the callee is an optional member
        // chain, so the call must run inside that chain to short-circuit when a
        // link is nullish and to keep the member's object as `this`.
        if Self::member_chain_has_optional(callee) {
            return self.compile_optional_chain_call(callee, arguments);
        }

        // `super(...)` invokes the parent constructor.
        if matches!(callee, Expr::Super { .. }) {
            if has_spread {
                self.compile_argument_array(arguments)?;
                self.emit(Op::SuperCallSpread);
                return Ok(());
            }
            for argument in arguments {
                let CallArgument::Expr(argument) = argument else {
                    unreachable!("spread arguments are handled above");
                };
                self.compile_expr(argument)?;
            }
            self.emit(Op::SuperCall(arguments.len()));
            return Ok(());
        }

        // `super.x(...)` calls a parent-prototype method with the current
        // `this` as the receiver.
        if let Expr::Member {
            object, property, ..
        } = callee
            && matches!(object.as_ref(), Expr::Super { .. })
        {
            // Resolve the callee from the parent prototype; this leaves
            // `[this_value, callee]` on the stack.
            self.compile_super_method(property)?;
            if has_spread {
                self.compile_argument_array(arguments)?;
                self.emit(Op::CallResolvedSpread);
                return Ok(());
            }
            for argument in arguments {
                let CallArgument::Expr(argument) = argument else {
                    unreachable!("spread arguments are handled above");
                };
                self.compile_expr(argument)?;
            }
            self.emit(Op::CallResolved(arguments.len()));
            return Ok(());
        }

        // `obj.#m(...)` calls a private method with `obj` as the receiver.
        if let Expr::Member {
            object,
            property: MemberProperty::Private(name),
            ..
        } = callee
        {
            // Leave `[receiver, callee]` on the stack for `CallResolved`.
            self.compile_expr(object)?;
            self.emit(Op::Dup);
            self.emit(Op::GetPrivate(name.clone()));
            if has_spread {
                self.compile_argument_array(arguments)?;
                self.emit(Op::CallResolvedSpread);
                return Ok(());
            }
            for argument in arguments {
                let CallArgument::Expr(argument) = argument else {
                    unreachable!("spread arguments are handled above");
                };
                self.compile_expr(argument)?;
            }
            self.emit(Op::CallResolved(arguments.len()));
            return Ok(());
        }

        if let Expr::Member {
            object, property, ..
        } = callee
        {
            let guarded_math_unary = is_guarded_math_unary_call(callee, arguments);
            self.compile_expr(object)?;
            self.emit(Op::Dup);
            self.compile_member_get(property)?;
            if has_spread {
                self.compile_argument_array(arguments)?;
                self.emit(Op::CallResolvedSpread);
                return Ok(());
            }
            for argument in arguments {
                let CallArgument::Expr(argument) = argument else {
                    unreachable!("spread arguments are handled above");
                };
                self.compile_expr(argument)?;
            }
            if guarded_math_unary {
                self.emit(Op::CallResolvedGuardedMathUnary);
            } else {
                self.emit(Op::CallResolved(arguments.len()));
            }
            return Ok(());
        }

        // Direct eval retains its dedicated calling protocol.
        if !matches!(callee, Expr::Identifier { name, .. } if name == "eval")
            && self.compile_with_callee_reference(callee)
        {
            if has_spread {
                self.compile_argument_array(arguments)?;
                self.emit(Op::CallResolvedSpread);
                return Ok(());
            }
            for argument in arguments {
                let CallArgument::Expr(argument) = argument else {
                    unreachable!("spread arguments are handled above");
                };
                self.compile_expr(argument)?;
            }
            self.emit(Op::CallResolved(arguments.len()));
            return Ok(());
        }

        let direct_eval = matches!(callee, Expr::Identifier { name, .. } if name == "eval");
        self.compile_expr(callee)?;
        if has_spread {
            self.compile_argument_array(arguments)?;
            if direct_eval {
                self.emit(Op::CallDirectEvalSpread {
                    is_strict: self.strict,
                });
            } else {
                self.emit(Op::CallSpread);
            }
            return Ok(());
        }
        for argument in arguments {
            let CallArgument::Expr(argument) = argument else {
                unreachable!("spread arguments are handled above");
            };
            self.compile_expr(argument)?;
        }
        if direct_eval {
            self.emit(Op::CallDirectEval {
                argc: arguments.len(),
                is_strict: self.strict,
            });
        } else {
            self.emit(Op::Call(arguments.len()));
        }
        Ok(())
    }

    pub(in crate::bytecode) fn compile_new(
        &mut self,
        callee: &Expr,
        arguments: &[CallArgument],
        span: Span,
    ) -> Result<(), RuntimeError> {
        if let Some((pattern, flags)) = extract_regexp_literal_new(callee, arguments, span) {
            if let Err(error) = crate::regexp::validate_regexp_literal(&pattern, &flags) {
                self.regexp_literal_error = true;
                return Err(error);
            }
            self.emit(Op::NewRegExp { pattern, flags });
            return Ok(());
        }
        self.compile_expr(callee)?;
        if arguments
            .iter()
            .any(|argument| matches!(argument, CallArgument::Spread(_)))
        {
            self.compile_argument_array(arguments)?;
            self.emit(Op::NewSpread);
            return Ok(());
        }
        if arguments.len() > MAX_INLINE_CALL_ARGUMENTS {
            return Err(compile_error("SyntaxError: too many constructor arguments"));
        }
        for argument in arguments {
            let CallArgument::Expr(argument) = argument else {
                unreachable!("spread arguments are handled above");
            };
            self.compile_expr(argument)?;
        }
        self.emit(Op::New(arguments.len()));
        Ok(())
    }

    /// Resolves a `super.m` / `super[expr]` method, leaving `[this, callee]`
    /// on the stack for a following `CallResolved`.
    pub(in crate::bytecode) fn compile_super_method(
        &mut self,
        property: &MemberProperty,
    ) -> Result<(), RuntimeError> {
        match property {
            MemberProperty::Named(name) => {
                self.emit(Op::SuperMethod {
                    key: Rc::from(name.as_str()),
                    name: PropertyNameId::UNASSIGNED,
                });
            }
            MemberProperty::Computed(expr) => {
                self.emit(Op::SuperReference);
                self.compile_expr(expr)?;
                self.emit(Op::SuperMethodComputed);
            }
            MemberProperty::Private(name) => {
                return Err(super_private_error(name));
            }
        }
        Ok(())
    }

    fn compile_argument_chunk(
        &mut self,
        chunk: &[CallArgument],
    ) -> Result<Vec<ArrayElementKind>, RuntimeError> {
        let mut kinds = Vec::with_capacity(chunk.len());
        for argument in chunk {
            match argument {
                CallArgument::Expr(expr) => {
                    self.compile_expr(expr)?;
                    kinds.push(ArrayElementKind::Expr);
                }
                CallArgument::Spread(expr) => {
                    self.compile_expr(expr)?;
                    kinds.push(ArrayElementKind::Spread);
                }
            }
        }
        Ok(kinds)
    }

    pub(in crate::bytecode) fn compile_argument_array(
        &mut self,
        arguments: &[CallArgument],
    ) -> Result<(), RuntimeError> {
        if arguments.len() <= ARRAY_LITERAL_CHUNK {
            let elements = self.compile_argument_chunk(arguments)?;
            self.emit(Op::NewArray { elements });
            return Ok(());
        }
        let mut chunks = arguments.chunks(ARRAY_LITERAL_CHUNK);
        let first = chunks.next().expect("non-empty argument chunks");
        let elements = self.compile_argument_chunk(first)?;
        self.emit(Op::NewArray { elements });
        for chunk in chunks {
            let elements = self.compile_argument_chunk(chunk)?;
            self.emit(Op::ExtendArray { elements });
        }
        Ok(())
    }

    pub(in crate::bytecode) fn compile_function_decl(
        &mut self,
        stmt: &Stmt,
    ) -> Result<(), RuntimeError> {
        let Stmt::FunctionDecl {
            name,
            params,
            body,
            is_generator,
            is_async,
            span,
            ..
        } = stmt
        else {
            return Err(unsupported_stmt(stmt));
        };
        let source_text = self.function_source_text(*span);
        let blocked_arguments = self.annex_b_arguments_function_name_blocked(name);
        if self.annex_b_function_name_blocked(name) && !blocked_arguments {
            return self.compile_block_scoped_function_decl(
                name,
                params,
                body,
                *is_generator,
                *is_async,
            );
        }
        let is_strict = self.strict || is_strict_function_body(body);
        let is_anonymous_default_export = name == DEFAULT_BINDING;
        let function_name = if is_anonymous_default_export {
            "default"
        } else {
            name
        };
        // A FunctionDeclaration's name belongs to the surrounding declaration
        // environment. References from its body must therefore capture that
        // outer binding (which is also what makes an exported declaration a
        // live binding), rather than creating a separate function-name cell.
        // Named FunctionExpressions pass their name here instead and retain
        // their distinct inner immutable binding.
        let local_names = collect_function_local_names(None, params, body, true);
        let (bytecode, lexical_captures) = self.compile_nested_function_body(
            params,
            body,
            is_strict,
            *is_generator,
            *is_async,
            &local_names,
            true,
            None,
        )?;
        self.emit(Op::NewFunction(Box::new(NewFunctionOp {
            name: Some(JsString::from(function_name)),
            has_name_binding: false,
            params: Rc::new(params.clone()),
            local_names: Rc::new(local_names),
            lexical_captures,
            bytecode: Rc::new(bytecode),
            // A generator or async function is never constructable.
            constructable: !*is_generator && !*is_async,
            is_strict,
            lexical_this: false,
            lexical_arguments: false,
            is_generator: *is_generator,
            is_async: *is_async,
            source_text,
        })));
        if blocked_arguments {
            let slot = self.declare_lexical_slot(name, true);
            self.emit(Op::StoreLocal(slot));
        } else if self.global_scope {
            let slot = self.local_slot(name, true);
            self.emit_store_var_binding(slot, name, VarKind::Var);
        } else {
            let slot = self.local_slot(name, true);
            self.emit(Op::StoreLocal(slot));
        }
        Ok(())
    }

    pub(in crate::bytecode) fn emit_annex_b_function_copy(&mut self, stmt: &Stmt) {
        let Stmt::FunctionDecl {
            name,
            is_generator: false,
            is_async: false,
            ..
        } = stmt
        else {
            return;
        };
        let scope = *self.scope_plan.active.last().expect("declaration scope");
        if self.strict
            || self.scope_plan.scopes[scope.0].kind != crate::binding::ScopeKind::Block
            || !self.annex_b_function_name_blocked(name)
            || self.annex_b_function_name_blocked_by_outer_scope(name)
            || self.annex_b_arguments_function_name_blocked(name)
        {
            return;
        }
        let lexical = self
            .resolve_local_slot(name)
            .expect("instantiated block function");
        let variable = self.local_slot(name, true);
        self.emit(Op::LoadLocal(lexical));
        self.emit_store_var_binding(variable, name, VarKind::Var);
    }

    fn compile_block_scoped_function_decl(
        &mut self,
        name: &str,
        params: &qjs_ast::FunctionParams,
        body: &[Stmt],
        is_generator: bool,
        is_async: bool,
    ) -> Result<(), RuntimeError> {
        let lexical_slot = self.declare_lexical_slot(name, true);
        let is_strict = self.strict || is_strict_function_body(body);
        let local_names = collect_function_local_names(None, params, body, true);
        let (bytecode, lexical_captures) = self.compile_nested_function_body(
            params,
            body,
            is_strict,
            is_generator,
            is_async,
            &local_names,
            true,
            None,
        )?;
        self.emit(Op::NewFunction(Box::new(NewFunctionOp {
            name: Some(JsString::from(name)),
            has_name_binding: false,
            params: Rc::new(params.clone()),
            local_names: Rc::new(local_names),
            lexical_captures,
            bytecode: Rc::new(bytecode),
            constructable: !is_generator && !is_async,
            is_strict,
            lexical_this: false,
            lexical_arguments: false,
            is_generator,
            is_async,
            // The block-scoped Annex B path does not carry the source span;
            // toString falls back to the [native code] form.
            source_text: None,
        })));
        // BlockDeclarationInstantiation initializes only the lexical binding.
        // Annex B's outer-var copy belongs to evaluation of the declaration
        // statement, which may never be reached after an abrupt completion.
        self.emit(Op::StoreLocal(lexical_slot));
        Ok(())
    }
}

/// Reports a regexp literal whose pattern or flags are invalid as an early
/// (parse-phase) error.
///
/// The parser desugars a `/pattern/flags` literal into a `new RegExp(...)`
/// expression. Unlike a hand-written `new RegExp(...)` call, the literal must
/// fail at parse time, so its validity is checked statically here during
/// bytecode compilation instead of when the constructor runs. The desugared
/// shape is recognized by its single-character `RegExp` callee whose span
/// coincides with the start of the `new` expression (a real constructor call
/// would carry the six-character `RegExp` identifier span placed after `new`).
/// Recognizes a parser-desugared RegExp literal (`new RegExp(pattern, flags)`
/// whose single-character `RegExp` callee span coincides with the start of the
/// `new` expression — a real `new RegExp(...)` carries the six-character
/// identifier span placed after `new`), returning `(pattern, flags)` so the
/// compiler can validate it statically and emit `Op::NewRegExp` using the
/// realm's `%RegExp%` intrinsic instead of looking up the global `RegExp`.
fn extract_regexp_literal_new(
    callee: &Expr,
    arguments: &[CallArgument],
    span: Span,
) -> Option<(JsString, JsString)> {
    let Expr::Identifier {
        name,
        span: callee_span,
    } = callee
    else {
        return None;
    };
    if name != "RegExp" || callee_span.start != span.start || callee_span.end != span.start + 1 {
        return None;
    }
    let mut literals = arguments.iter().filter_map(|argument| match argument {
        CallArgument::Expr(Expr::Literal(Literal::String { value, .. })) => Some(value.as_str()),
        _ => None,
    });
    let pattern = literals.next()?;
    let flags = literals.next().unwrap_or("");
    Some((
        JsString::from_lexer_wtf16(pattern),
        JsString::from_lexer_wtf16(flags),
    ))
}

/// Whether `expr` is an anonymous function definition (an unnamed function,
/// arrow, or class) that participates in NamedEvaluation / SetFunctionName.
fn is_anonymous_function_definition(expr: &Expr) -> bool {
    matches!(
        expr,
        Expr::Function { name: None, .. } | Expr::Class { name: None, .. }
    )
}

fn is_guarded_math_unary_call(callee: &Expr, arguments: &[CallArgument]) -> bool {
    if !matches!(arguments, [CallArgument::Expr(_)]) {
        return false;
    }
    let Expr::Member {
        object, property, ..
    } = callee
    else {
        return false;
    };
    if !matches!(object.as_ref(), Expr::Identifier { name, .. } if name == "Math") {
        return false;
    }
    let MemberProperty::Named(name) = property else {
        return false;
    };
    matches!(
        name.as_str(),
        "abs"
            | "acos"
            | "acosh"
            | "asin"
            | "asinh"
            | "atan"
            | "atanh"
            | "cbrt"
            | "ceil"
            | "cos"
            | "cosh"
            | "exp"
            | "expm1"
            | "floor"
            | "log"
            | "log1p"
            | "log10"
            | "log2"
            | "sin"
            | "sinh"
            | "sqrt"
            | "tan"
            | "tanh"
            | "trunc"
    )
}

#[cfg(test)]
mod tests {
    use crate::bytecode::{
        compiler,
        vm_call::{guarded_math_unary_hits, reset_guarded_math_unary_hits},
    };
    use crate::{Value, eval};

    #[test]
    fn direct_unary_math_calls_use_guarded_opcode() {
        use crate::bytecode::reg_code::{
            FUSED_GLOBAL_MATH_BIT, FUSED_GLOBAL_MATH_OP_MASK, FUSED_GLOBAL_MATH_OP_SHIFT,
            FusedMathOp, RegOp,
        };
        let script = qjs_parser::parse_script(
            "Math.abs(-1); Math.sqrt(4); Math.abs(); Math.abs(1, 2); Math['abs'](1); other.abs(1); Math.pow(2, 3); Math.abs(...[1]);",
        )
        .expect("source should parse");
        let bytecode = compiler::compile_script(&script).expect("source should compile");

        let unary_count = bytecode
            .reg_code
            .insts
            .iter()
            .filter(|inst| {
                inst.op == RegOp::CallResolvedGuardedMathUnary
                    && (inst.imm == 1
                        || ((inst.imm & FUSED_GLOBAL_MATH_BIT) != 0
                            && FusedMathOp::from_code(
                                ((inst.imm >> FUSED_GLOBAL_MATH_OP_SHIFT)
                                    & FUSED_GLOBAL_MATH_OP_MASK)
                                    as u8,
                            )
                            .is_some_and(|op| !op.is_binary())))
            })
            .count();
        assert_eq!(unary_count, 2, "{:?}", bytecode.reg_code.insts);
    }

    #[test]
    fn guarded_unary_math_call_preserves_fallback_semantics() {
        reset_guarded_math_unary_hits();
        assert_eq!(eval("Math.abs(-3);"), Ok(Value::number(3.0)));
        assert_eq!(guarded_math_unary_hits(), 1);

        reset_guarded_math_unary_hits();
        assert_eq!(
            eval(
                "var order = []; var Math = { get abs() { order.push('get'); return function (value) { order.push('call'); order.push(this === Math ? 'this' : 'bad-this'); return value + 1; }; } }; function argument() { order.push('arg'); return 2; } var result = Math.abs(argument()); order.join(',') + ':' + result;"
            ),
            Ok(Value::string("get,arg,call,this:3".to_owned().into()))
        );
        assert_eq!(guarded_math_unary_hits(), 0);

        reset_guarded_math_unary_hits();
        assert_eq!(
            eval(
                "var hits = 0; var argument = { valueOf() { hits++; return -4; } }; Math.abs(argument) + ':' + hits;"
            ),
            Ok(Value::string("4:1".to_owned().into()))
        );
        assert_eq!(guarded_math_unary_hits(), 0);
    }

    #[test]
    fn static_member_reads_use_named_property_op() {
        use crate::bytecode::reg_code::RegOp;
        let script = qjs_parser::parse_script(
            "let object = { value: 1 }; let key = 'value'; object.value; ({ value: 2 }).value; object[key];",
        )
        .expect("source should parse");
        let bytecode = compiler::compile_script(&script).expect("source should compile");

        assert_eq!(
            bytecode
                .reg_code
                .named_get_sites()
                .iter()
                .filter(|site| {
                    site.key.as_ref() == "value" && site.cache.local_slot().is_some()
                })
                .count(),
            1
        );
        assert_eq!(
            bytecode
                .reg_code
                .named_get_sites()
                .iter()
                .filter(|site| {
                    site.key.as_ref() == "value" && site.cache.local_slot().is_none()
                })
                .count(),
            1
        );
        assert_eq!(
            bytecode
                .reg_code
                .insts
                .iter()
                .filter(|inst| inst.op == RegOp::GetProp)
                .count(),
            1
        );
    }

    #[test]
    fn numeric_literal_member_reads_use_index_property_op() {
        use crate::bytecode::reg_code::{NO_REG, RegOp};
        let script = qjs_parser::parse_script(
            "let value = [1]; value[0]; value[0x1]; value[1.5]; value[-0]; value[key];",
        )
        .expect("source should parse");
        let bytecode = compiler::compile_script(&script).expect("source should compile");

        assert_eq!(
            bytecode
                .reg_code
                .insts
                .iter()
                .filter(|inst| inst.op == RegOp::GetPropIndex && inst.imm <= 1)
                .count(),
            2
        );
        if usize::BITS > u32::BITS {
            assert_eq!(
                bytecode
                    .reg_code
                    .insts
                    .iter()
                    .filter(|inst| inst.op == RegOp::GetPropIndex && inst.c != NO_REG)
                    .count(),
                2
            );
        }
        assert_eq!(
            bytecode
                .reg_code
                .insts
                .iter()
                .filter(|inst| inst.op == RegOp::GetProp)
                .count(),
            3
        );
    }

    #[test]
    fn static_data_object_literals_use_bulk_allocation_op() {
        use crate::bytecode::reg_code::RegOp;
        let script = qjs_parser::parse_script(
            "({ a: side(1), b: 2, a: 3 }); ({ [key]: 1 }); ({ __proto__: value }); ({ get x() {} }); ({ ...source });",
        )
        .expect("source should parse");
        let bytecode = compiler::compile_script(&script).expect("source should compile");

        assert_eq!(
            bytecode
                .reg_code
                .object_shapes
                .iter()
                .filter(|shape| shape.input_len() == 3)
                .count(),
            1
        );
        assert_eq!(
            bytecode
                .reg_code
                .insts
                .iter()
                .filter(|inst| inst.op == RegOp::NewObjectLiteral)
                .count(),
            4
        );
    }
}
