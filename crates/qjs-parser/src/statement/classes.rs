use crate::statement::duplicate_parameter_span;
use crate::statement::functions::is_strict_reserved_word;
use crate::{
    ParseError, Parser, PrivateDeclKind, PrivateDeclaration, PrivateScope, Token, TokenKind,
};
use qjs_ast::{
    ClassBody, ClassElement, ClassField, ClassMember, ClassMemberKey, Expr, ForInit,
    FunctionParams, MethodKind, Span, Stmt, VarKind,
};

impl Parser<'_> {
    /// Parses a `class Name { ... }` declaration.
    #[inline(never)]
    pub(super) fn class_declaration(&mut self) -> Result<Stmt, ParseError> {
        let start = self
            .peek()
            .expect("parser should always have eof token")
            .span
            .start;
        self.expect(&TokenKind::Class)?;
        let previous_strict = self.strict;
        self.strict = true;
        let result = (|| {
            let (name, name_span) = {
                let name_token = self.advance_ref();
                let TokenKind::Identifier(name) = &name_token.kind else {
                    return Err(ParseError::new("expected class name", name_token.span));
                };
                (name.as_ref().to_owned(), name_token.span)
            };
            self.validate_class_binding_name(&name, name_span)?;
            let heritage = self.class_heritage()?;
            let body = self.class_body(heritage)?;
            let span = Span::new(start, body.span.end);
            Ok(Stmt::ClassDecl { name, body, span })
        })();
        self.strict = previous_strict;
        result
    }

    /// Parses a `class` or `class Name` expression.
    #[inline(never)]
    pub(crate) fn class_expression(&mut self, start: usize) -> Result<Expr, ParseError> {
        let previous_strict = self.strict;
        self.strict = true;
        let result = (|| {
            let name = if let Some(Token {
                kind: TokenKind::Identifier(_),
                ..
            }) = self.peek()
            {
                let (name, span) = {
                    let token = self.advance_ref();
                    let TokenKind::Identifier(name) = &token.kind else {
                        unreachable!("peek checked identifier");
                    };
                    (name.as_ref().to_owned(), token.span)
                };
                self.validate_class_binding_name(&name, span)?;
                Some(name)
            } else {
                None
            };
            let heritage = self.class_heritage()?;
            let body = self.class_body(heritage)?;
            let span = Span::new(start, body.span.end);
            Ok(Expr::Class { name, body, span })
        })();
        self.strict = previous_strict;
        result
    }

    fn validate_class_binding_name(&self, name: &str, span: Span) -> Result<(), ParseError> {
        if matches!(name, "let" | "static" | "yield") || is_strict_reserved_word(name) {
            return Err(ParseError::concat_parts(
                &["`", name, "` is not allowed as a class binding name"],
                span,
            ));
        }
        if (self.in_async || self.in_static_block) && name == "await" {
            return Err(ParseError::new(
                "`await` is not allowed as a class binding name here",
                span,
            ));
        }
        Ok(())
    }

    /// Parses an optional `extends LeftHandSideExpression` heritage clause.
    fn class_heritage(&mut self) -> Result<Option<Box<Expr>>, ParseError> {
        if !self.match_kind(&TokenKind::Extends) {
            return Ok(None);
        }
        // The heritage is a LeftHandSideExpression: a member/call chain, with
        // `super` not permitted as the bare base.
        let heritage = self.without_super_context(Self::call)?;
        Ok(Some(Box::new(heritage)))
    }

    fn class_body(&mut self, heritage: Option<Box<Expr>>) -> Result<ClassBody, ParseError> {
        self.with_depth(|parser| parser.class_body_inner(heritage))
    }

    fn class_body_inner(&mut self, heritage: Option<Box<Expr>>) -> Result<ClassBody, ParseError> {
        let open = self
            .peek()
            .expect("parser should always have eof token")
            .span;
        self.expect(&TokenKind::LeftBrace)?;

        // Class definitions are strict-mode code. The surrounding class parser
        // sets this before the optional heritage; keep the body strict for
        // callers that may enter here directly in tests or future parser paths.
        let previous_strict = self.strict;
        self.strict = true;
        self.push_private_scope();
        let result = self.class_members(open.start, heritage);
        // Resolve private references seen inside this class body now that all
        // of its declarations are known; forward references within the same
        // class are legal, so resolution happens at class close.
        self.resolve_pending_private_refs();
        self.private_scopes.pop();
        self.strict = previous_strict;
        result
    }

    /// Drops any pending private-name reference that now resolves against a
    /// private scope currently on the stack. References that remain unresolved
    /// stay pending for an enclosing class (or the top-level final check).
    fn resolve_pending_private_refs(&mut self) {
        let scopes = &self.private_scopes;
        self.pending_private_refs.retain(|reference| {
            !scopes
                .iter()
                .filter(|scope| reference.visible_scope_ids.contains(&scope.id))
                .any(|scope| scope.declares(&reference.name))
        });
    }

    fn push_private_scope(&mut self) {
        let id = self.next_private_scope_id;
        self.next_private_scope_id += 1;
        self.private_scopes.push(PrivateScope {
            id,
            declarations: Vec::new(),
        });
    }

    /// Records a private-name reference (member access or `#x in obj`). If it
    /// does not resolve against any open class scope it is held pending until a
    /// class that declares it closes.
    pub(crate) fn note_private_reference(&mut self, name: &str, span: Span) {
        if self.private_scopes.iter().any(|scope| scope.declares(name)) {
            return;
        }
        self.pending_private_refs.push(crate::PendingPrivateRef {
            name: name.to_owned(),
            span,
            visible_scope_ids: self.private_scopes.iter().map(|scope| scope.id).collect(),
        });
    }

    /// Declares a private name in the innermost class scope, enforcing the
    /// duplicate rules: any non-accessor duplicate is an error, and a getter or
    /// setter may only pair with the matching accessor of the same static-ness.
    fn declare_private_name(
        &mut self,
        name: &str,
        kind: PrivateDeclKind,
        is_static: bool,
        span: Span,
    ) -> Result<(), ParseError> {
        let scope = self
            .private_scopes
            .last_mut()
            .expect("private declaration requires an open class scope");
        for existing in &scope.declarations {
            if existing.name != name {
                continue;
            }
            let pair_allowed = existing.is_static == is_static
                && matches!(
                    (existing.kind, kind),
                    (PrivateDeclKind::Getter, PrivateDeclKind::Setter)
                        | (PrivateDeclKind::Setter, PrivateDeclKind::Getter)
                );
            if !pair_allowed {
                return Err(ParseError::concat_parts(
                    &["duplicate private name `#", name, "`"],
                    span,
                ));
            }
        }
        scope.declarations.push(PrivateDeclaration {
            name: name.to_owned(),
            kind,
            is_static,
        });
        Ok(())
    }

    fn class_members(
        &mut self,
        start: usize,
        heritage: Option<Box<Expr>>,
    ) -> Result<ClassBody, ParseError> {
        let has_heritage = heritage.is_some();
        let mut elements = Vec::new();
        let mut seen_constructor = false;
        while !self.at(&TokenKind::RightBrace) && !self.at(&TokenKind::Eof) {
            // Empty members: bare semicolons are allowed between definitions.
            if self.match_kind(&TokenKind::Semicolon) {
                continue;
            }
            let element = self.class_element(has_heritage)?;
            if let ClassElement::Method(member) = &element
                && member.kind == MethodKind::Constructor
            {
                if seen_constructor {
                    return Err(ParseError::new(
                        "a class may only have one constructor",
                        member.span,
                    ));
                }
                seen_constructor = true;
            }
            elements.push(element);
        }
        let end = self
            .peek()
            .expect("parser should always have eof token")
            .span
            .end;
        self.expect(&TokenKind::RightBrace)?;
        Ok(ClassBody {
            heritage,
            elements,
            span: Span::new(start, end),
        })
    }

    fn class_element(&mut self, has_heritage: bool) -> Result<ClassElement, ParseError> {
        let (member_start, is_static_keyword) = {
            let start_token = self.peek().expect("parser should always have eof token");
            (
                start_token.span.start,
                !start_token.had_escape
                    && matches!(&start_token.kind, TokenKind::Identifier(name) if name == "static"),
            )
        };
        if is_static_keyword
            && matches!(
                self.peek_nth(1).map(|t| &t.kind),
                Some(TokenKind::LeftBrace)
            )
        {
            return self.static_block(member_start);
        }

        // `static` is a modifier only when it is followed by another member
        // start; `static() {}` or `static = 1` use `static` as the name.
        let is_static = is_static_keyword && self.token_starts_member_after_modifier(1);
        if is_static {
            self.bump();
        }

        // `async` marks an async method when followed (no line terminator) by a
        // method-name start or `*`; otherwise `async` is the member name.
        // Accessors may not be async (`get`/`set` cannot be async).
        let is_async = self.at_async_method_prefix();
        if is_async {
            self.bump();
        }

        // A leading `*` marks a generator method; `static *m() {}`,
        // `async *m() {}`, and `*#m() {}` are all valid. Accessors may not be
        // generators.
        let is_generator = self.match_kind(&TokenKind::Star);

        // `get`/`set` introduce an accessor only when followed by a member
        // name start; `get() {}` or `set = 1` use them as the name. A generator
        // or async marker rules out an accessor prefix.
        let accessor_kind = if is_generator || is_async {
            None
        } else {
            let candidate = {
                let accessor_token = self.peek().expect("parser should always have eof token");
                match &accessor_token.kind {
                    TokenKind::Identifier(name)
                        if !accessor_token.had_escape && (name == "get" || name == "set") =>
                    {
                        Some(if name == "get" {
                            MethodKind::Getter
                        } else {
                            MethodKind::Setter
                        })
                    }
                    _ => None,
                }
            };
            // An accessor's name is a PropertyName; a getter/setter can
            // never be a generator, so a following `*` means `get`/`set`
            // is itself the member name (`get \n *gen() {}` is a field
            // `get` plus a generator method, via ASI).
            if let Some(kind) = candidate
                && self.token_starts_member_after_modifier(1)
                && !matches!(
                    self.peek_nth(1).map(|token| &token.kind),
                    Some(TokenKind::Star)
                )
            {
                self.bump();
                Some(kind)
            } else {
                None
            }
        };

        let (key, key_text) = self.class_member_key()?;

        if !self.at(&TokenKind::LeftParen) {
            // No parameter list follows: this is a field, not a method. A real
            // `get`/`set` accessor prefix requires a method body, so a field
            // here would be a malformed accessor.
            if accessor_kind.is_some() {
                return Err(ParseError::new(
                    "expected `(` after accessor name",
                    Span::new(member_start, self.previous_end()),
                ));
            }
            if is_generator {
                return Err(ParseError::new(
                    "generator method requires a parameter list",
                    Span::new(member_start, self.previous_end()),
                ));
            }
            if is_async {
                return Err(ParseError::new(
                    "async method requires a parameter list",
                    Span::new(member_start, self.previous_end()),
                ));
            }
            return self.class_field(is_static, key, key_text.as_deref(), member_start);
        }

        let is_constructor = !is_static
            && accessor_kind.is_none()
            && matches!(key_text.as_deref(), Some("constructor"));
        if is_generator && is_constructor {
            return Err(ParseError::new(
                "class constructor may not be a generator",
                Span::new(member_start, self.previous_end()),
            ));
        }
        if is_async && is_constructor {
            return Err(ParseError::new(
                "class constructor may not be async",
                Span::new(member_start, self.previous_end()),
            ));
        }

        // Class method parameter initializers run in the method's home-object
        // context too, so `super.x` is valid there. `super(...)` remains gated
        // by the derived-constructor context and is intentionally not enabled
        // for ordinary methods.
        let previous_method = self.in_method;
        let previous_function = self.in_function;
        self.in_method = true;
        self.in_function = true;
        let params = self.function_parameters_with_context(true, is_async);
        self.in_method = previous_method;
        self.in_function = previous_function;
        let params = params?;
        reject_duplicate_method_parameters(&params)?;
        let body_start = self
            .peek()
            .expect("parser should always have eof token")
            .span
            .start;

        // Every class member body may use `super.x`; only a derived-class
        // constructor body may use `super(...)`. Methods reset whatever
        // surrounding context existed (e.g. a class nested in a method). The
        // yield/await context follows the generator/async markers.
        let previous_derived = self.in_derived_constructor;
        let previous_generator = self.in_generator;
        let previous_async = self.in_async;
        let previous_static_block = self.in_static_block;
        let previous_function = self.in_function;
        let previous_allow_return = self.allow_return;
        self.in_method = true;
        self.in_derived_constructor = is_constructor && has_heritage;
        self.in_generator = is_generator;
        self.in_async = is_async;
        self.in_static_block = false;
        self.in_function = true;
        self.allow_return = true;
        let body = self.block_body();
        self.in_method = previous_method;
        self.in_derived_constructor = previous_derived;
        self.in_generator = previous_generator;
        self.in_async = previous_async;
        self.in_static_block = previous_static_block;
        self.in_function = previous_function;
        self.allow_return = previous_allow_return;
        let body = body?;
        self.reject_invalid_function_parameters(&params, &body, body_start)?;
        let end = self.previous_end();

        let kind = match accessor_kind {
            Some(MethodKind::Getter) => {
                if !params.is_empty() {
                    return Err(ParseError::new(
                        "getter must not have parameters",
                        Span::new(member_start, end),
                    ));
                }
                MethodKind::Getter
            }
            Some(MethodKind::Setter) => {
                if params.positional.len() != 1 || params.rest.is_some() {
                    return Err(ParseError::new(
                        "setter must have exactly one parameter",
                        Span::new(member_start, end),
                    ));
                }
                MethodKind::Setter
            }
            _ if is_constructor => MethodKind::Constructor,
            _ => MethodKind::Method,
        };

        self.validate_member_restrictions(is_static, kind, key_text.as_deref(), member_start, end)?;

        if let ClassMemberKey::Private(name) = &key {
            let decl_kind = match kind {
                MethodKind::Getter => PrivateDeclKind::Getter,
                MethodKind::Setter => PrivateDeclKind::Setter,
                _ => PrivateDeclKind::Method,
            };
            self.declare_private_name(name, decl_kind, is_static, Span::new(member_start, end))?;
        }

        let value = Expr::Function {
            name: key_text.clone(),
            params,
            body,
            constructable: false,
            lexical_this: false,
            lexical_arguments: false,
            is_generator,
            is_async,
            span: Span::new(member_start, end),
        };
        Ok(ClassElement::Method(ClassMember {
            kind,
            key,
            is_static,
            value,
            span: Span::new(member_start, end),
        }))
    }

    /// Parses a `static { ... }` initialization block. The `static` keyword has
    /// not yet been consumed. The block body runs at class-definition time with
    /// `this` = constructor, so `super.x` is allowed (it is a method-like home
    /// context) but `super(...)` is not; `yield`/`await` are not the static
    /// block's own context.
    fn static_block(&mut self, member_start: usize) -> Result<ClassElement, ParseError> {
        self.expect(&TokenKind::Identifier(std::borrow::Cow::Borrowed("static")))?;
        let previous_method = self.in_method;
        let previous_derived = self.in_derived_constructor;
        let previous_generator = self.in_generator;
        let previous_async = self.in_async;
        let previous_static_block = self.in_static_block;
        let previous_function = self.in_function;
        self.in_method = true;
        self.in_derived_constructor = false;
        self.in_generator = false;
        self.in_async = false;
        self.in_static_block = true;
        self.in_function = true;
        let body = self.block_body();
        self.in_method = previous_method;
        self.in_derived_constructor = previous_derived;
        self.in_generator = previous_generator;
        self.in_async = previous_async;
        self.in_static_block = previous_static_block;
        self.in_function = previous_function;
        let body = body?;
        validate_static_block_statement_list(&body)?;
        let end = self.previous_end();
        Ok(ClassElement::StaticBlock(qjs_ast::StaticBlock {
            body,
            span: Span::new(member_start, end),
        }))
    }

    /// Parses a public class field after its key has been consumed:
    /// `= AssignmentExpression`, then ASI (a `;`, a `}`, EOF, or a preceding
    /// line terminator terminates the field).
    fn class_field(
        &mut self,
        is_static: bool,
        key: ClassMemberKey,
        key_text: Option<&str>,
        member_start: usize,
    ) -> Result<ClassElement, ParseError> {
        let key_end = self.previous_end();
        self.validate_field_restrictions(is_static, key_text, member_start, key_end)?;
        if let ClassMemberKey::Private(name) = &key {
            self.declare_private_name(
                name,
                PrivateDeclKind::Field,
                is_static,
                Span::new(member_start, key_end),
            )?;
        }

        let initializer = if self.match_kind(&TokenKind::Equal) {
            // Field initializers may use `super.x` but not `arguments`; they
            // form their own implicit method-like scope.
            let previous_method = self.in_method;
            let previous_field_initializer = self.in_field_initializer;
            let previous_function = self.in_function;
            self.in_method = true;
            self.in_field_initializer = true;
            self.in_function = true;
            let expr = self.assignment();
            self.in_method = previous_method;
            self.in_field_initializer = previous_field_initializer;
            self.in_function = previous_function;
            Some(expr?)
        } else {
            None
        };

        let end = self.previous_end();
        self.consume_field_terminator(end)?;
        Ok(ClassElement::Field(ClassField {
            key,
            initializer,
            is_static,
            span: Span::new(member_start, end),
        }))
    }

    /// Enforces the ASI rule for a field: the next token must be `;`, `}`,
    /// EOF, or separated from the field by a line terminator. A `;` is
    /// consumed; the others stay for the surrounding loop.
    fn consume_field_terminator(&mut self, field_end: usize) -> Result<(), ParseError> {
        if self.match_kind(&TokenKind::Semicolon) {
            return Ok(());
        }
        if self.at(&TokenKind::RightBrace) || self.at(&TokenKind::Eof) {
            return Ok(());
        }
        let next_span = self
            .peek()
            .expect("parser should always have eof token")
            .span;
        if self.has_line_terminator_between(field_end, next_span.start) {
            return Ok(());
        }
        Err(ParseError::new(
            "expected `;` or newline after class field",
            next_span,
        ))
    }

    /// Reports whether the source between two byte offsets contains a line
    /// terminator, used for class-field ASI and the `yield`/`*` no-line rule.
    pub(crate) fn has_line_terminator_between(&self, start: usize, end: usize) -> bool {
        self.source
            .get(start..end)
            .is_some_and(|slice| slice.chars().any(is_line_terminator))
    }

    /// Parses a class member key (literal name, `[expr]`, or `#name`), returning
    /// the key and its literal text when statically known. Private names report
    /// `None` text so the method/field machinery never treats `#x` as a magic
    /// public name like `constructor`.
    fn class_member_key(&mut self) -> Result<(ClassMemberKey, Option<String>), ParseError> {
        if self.at(&TokenKind::LeftBracket) {
            self.bump();
            let expr = self.assignment_allow_in()?;
            self.expect(&TokenKind::RightBracket)?;
            return Ok((ClassMemberKey::Computed(expr), None));
        }
        let token = self.peek().expect("parser should always have eof token");
        let span = token.span;
        if let TokenKind::PrivateName(name) = &token.kind {
            if name == "constructor" {
                return Err(ParseError::new(
                    "private name `#constructor` is not allowed",
                    span,
                ));
            }
            let name = name.as_ref().to_owned();
            self.bump();
            return Ok((ClassMemberKey::Private(name), None));
        }
        let name = class_member_name(&token.kind)
            .ok_or_else(|| ParseError::new("expected class member name", span))?;
        // A numeric-literal member key names the property `ToString(MV)`, so
        // `0b10() {}` defines the method `"2"`, matching object literals.
        let name = match &token.kind {
            TokenKind::Number(raw) => crate::helpers::numeric_property_key(raw),
            TokenKind::BigInt(raw) => crate::helpers::bigint_property_key(raw),
            _ => name.to_owned(),
        };
        self.bump();
        Ok((ClassMemberKey::Literal(name.clone()), Some(name)))
    }

    /// Reports whether the token `offset` ahead can begin a class member name,
    /// used to disambiguate `static`/`get`/`set` as modifiers versus names.
    fn token_starts_member_after_modifier(&self, offset: usize) -> bool {
        match self.peek_nth(offset).map(|token| &token.kind) {
            // A `*` after `static` begins a static generator method. `get`/`set`
            // never combine with `*`, so the star is only meaningful for the
            // `static` modifier; that is harmless here because accessors are
            // disambiguated separately.
            Some(TokenKind::LeftBracket | TokenKind::PrivateName(_) | TokenKind::Star) => true,
            Some(kind) => class_member_name(kind).is_some(),
            None => false,
        }
    }

    fn previous_end(&self) -> usize {
        self.tokens
            .get(self.cursor.saturating_sub(1))
            .expect("parser should always have eof token")
            .span
            .end
    }

    fn validate_member_restrictions(
        &self,
        is_static: bool,
        kind: MethodKind,
        key_text: Option<&str>,
        start: usize,
        end: usize,
    ) -> Result<(), ParseError> {
        let span = Span::new(start, end);
        match key_text {
            // A getter/setter named `constructor` is a syntax error; a
            // static member named `constructor` is allowed.
            Some("constructor")
                if !is_static && matches!(kind, MethodKind::Getter | MethodKind::Setter) =>
            {
                return Err(ParseError::new(
                    "class constructor may not be an accessor",
                    span,
                ));
            }
            Some("prototype") if is_static => {
                return Err(ParseError::new(
                    "classes may not have a static property named `prototype`",
                    span,
                ));
            }
            _ => {}
        }
        Ok(())
    }

    fn validate_field_restrictions(
        &self,
        is_static: bool,
        key_text: Option<&str>,
        start: usize,
        end: usize,
    ) -> Result<(), ParseError> {
        let span = Span::new(start, end);
        match key_text {
            // An instance field named `constructor` and a static field named
            // `prototype` are both syntax errors; a static `constructor` field
            // is likewise forbidden.
            Some("constructor") => {
                return Err(ParseError::new(
                    "class fields may not be named `constructor`",
                    span,
                ));
            }
            Some("prototype") if is_static => {
                return Err(ParseError::new(
                    "static class fields may not be named `prototype`",
                    span,
                ));
            }
            _ => {}
        }
        Ok(())
    }
}

fn is_line_terminator(ch: char) -> bool {
    matches!(ch, '\n' | '\r' | '\u{2028}' | '\u{2029}')
}

fn class_member_name<'a>(kind: &'a TokenKind<'a>) -> Option<&'a str> {
    match kind {
        TokenKind::Identifier(name) | TokenKind::String(name) => Some(name.as_ref()),
        TokenKind::Number(name) | TokenKind::BigInt(name) => Some(name),
        _ => crate::expression::keyword_property_name(kind),
    }
}

fn validate_static_block_statement_list(body: &[Stmt]) -> Result<(), ParseError> {
    validate_static_block_declarations(body)?;
    let mut context = StaticBlockLabelContext::default();
    for stmt in body {
        validate_static_block_labels(stmt, &mut context)?;
    }
    Ok(())
}

fn validate_static_block_declarations(body: &[Stmt]) -> Result<(), ParseError> {
    let mut lexical_names: Vec<(String, Span)> = Vec::new();
    let mut var_names: Vec<(String, Span)> = Vec::new();
    for stmt in body {
        match stmt {
            Stmt::VarDecl {
                kind: VarKind::Let | VarKind::Const | VarKind::Using | VarKind::AwaitUsing,
                declarations,
                ..
            } => {
                for declarator in declarations {
                    lexical_names.extend(declarator.binding.named_spans());
                }
            }
            Stmt::VarDecl {
                kind: VarKind::Var,
                declarations,
                ..
            } => {
                for declarator in declarations {
                    var_names.extend(declarator.binding.named_spans());
                }
            }
            Stmt::ClassDecl { name, span, .. } => lexical_names.push((name.clone(), *span)),
            Stmt::FunctionDecl { name, span, .. } => var_names.push((name.clone(), *span)),
            _ => {}
        }
    }

    for (index, (name, _)) in lexical_names.iter().enumerate() {
        for (candidate, span) in &lexical_names[index + 1..] {
            if candidate == name {
                return Err(ParseError::concat_parts(
                    &[
                        "duplicate lexical declaration `",
                        name,
                        "` in class static block",
                    ],
                    *span,
                ));
            }
        }
    }

    for (lexical_name, _) in &lexical_names {
        for (var_name, span) in &var_names {
            if var_name == lexical_name {
                return Err(ParseError::concat_parts(
                    &[
                        "var declaration `",
                        var_name,
                        "` conflicts with a lexical declaration in class static block",
                    ],
                    *span,
                ));
            }
        }
    }

    Ok(())
}

#[derive(Default)]
struct StaticBlockLabelContext {
    labels: Vec<StaticBlockLabel>,
    breakable_depth: usize,
    continuable_depth: usize,
}

struct StaticBlockLabel {
    name: String,
    is_continuable_target: bool,
}

impl StaticBlockLabelContext {
    fn label_visible(&self, label: &str) -> bool {
        self.labels.iter().any(|candidate| candidate.name == label)
    }

    fn label_is_continuable_target(&self, label: &str) -> bool {
        self.labels
            .iter()
            .any(|candidate| candidate.name == label && candidate.is_continuable_target)
    }
}

fn validate_static_block_labels(
    stmt: &Stmt,
    context: &mut StaticBlockLabelContext,
) -> Result<(), ParseError> {
    match stmt {
        Stmt::FunctionDecl { .. } | Stmt::ClassDecl { .. } => Ok(()),
        Stmt::Block { body, .. } => {
            for stmt in body {
                validate_static_block_labels(stmt, context)?;
            }
            Ok(())
        }
        Stmt::If {
            consequent,
            alternate,
            ..
        } => {
            validate_static_block_labels(consequent, context)?;
            if let Some(alternate) = alternate {
                validate_static_block_labels(alternate, context)?;
            }
            Ok(())
        }
        Stmt::While { body, .. } | Stmt::DoWhile { body, .. } => {
            context.breakable_depth += 1;
            context.continuable_depth += 1;
            let result = validate_static_block_labels(body, context);
            context.continuable_depth -= 1;
            context.breakable_depth -= 1;
            result
        }
        Stmt::For { init, body, .. } => {
            validate_static_block_for_init(init)?;
            context.breakable_depth += 1;
            context.continuable_depth += 1;
            let result = validate_static_block_labels(body, context);
            context.continuable_depth -= 1;
            context.breakable_depth -= 1;
            result
        }
        Stmt::ForIn { body, .. } | Stmt::ForOf { body, .. } => {
            context.breakable_depth += 1;
            context.continuable_depth += 1;
            let result = validate_static_block_labels(body, context);
            context.continuable_depth -= 1;
            context.breakable_depth -= 1;
            result
        }
        Stmt::Switch { cases, .. } => {
            context.breakable_depth += 1;
            let result = (|| {
                for case in cases {
                    for stmt in &case.consequent {
                        validate_static_block_labels(stmt, context)?;
                    }
                }
                Ok(())
            })();
            context.breakable_depth -= 1;
            result
        }
        Stmt::Try {
            block,
            handler,
            finalizer,
            ..
        } => {
            for stmt in block {
                validate_static_block_labels(stmt, context)?;
            }
            if let Some(handler) = handler {
                for stmt in &handler.body {
                    validate_static_block_labels(stmt, context)?;
                }
            }
            if let Some(finalizer) = finalizer {
                for stmt in finalizer {
                    validate_static_block_labels(stmt, context)?;
                }
            }
            Ok(())
        }
        Stmt::Labelled { label, body, span } => {
            if context.label_visible(label) {
                return Err(ParseError::concat_parts(
                    &["duplicate label `", label, "` in class static block"],
                    *span,
                ));
            }
            let is_continuable_target = stmt_is_iteration(body);
            context.labels.push(StaticBlockLabel {
                name: label.clone(),
                is_continuable_target,
            });
            let result = validate_static_block_labels(body, context);
            context.labels.pop();
            result
        }
        Stmt::Break { label, span } => {
            if let Some(label) = label {
                if !context.label_visible(label) {
                    return Err(ParseError::concat_parts(
                        &["undefined break label `", label, "` in class static block"],
                        *span,
                    ));
                }
            } else if context.breakable_depth == 0 {
                return Err(ParseError::new(
                    "`break` has no target in class static block",
                    *span,
                ));
            }
            Ok(())
        }
        Stmt::Continue { label, span } => {
            if let Some(label) = label {
                if !context.label_is_continuable_target(label) {
                    return Err(ParseError::concat_parts(
                        &[
                            "undefined continue label `",
                            label,
                            "` in class static block",
                        ],
                        *span,
                    ));
                }
            } else if context.continuable_depth == 0 {
                return Err(ParseError::new(
                    "`continue` has no target in class static block",
                    *span,
                ));
            }
            Ok(())
        }
        Stmt::With { body, .. } => validate_static_block_labels(body, context),
        _ => Ok(()),
    }
}

fn validate_static_block_for_init(init: &Option<ForInit>) -> Result<(), ParseError> {
    if let Some(ForInit::VarDecl {
        kind: VarKind::Let | VarKind::Const | VarKind::Using | VarKind::AwaitUsing,
        declarations,
        ..
    }) = init
    {
        let mut names = Vec::new();
        for declarator in declarations {
            names.extend(declarator.binding.named_spans());
        }
        for (index, (name, _)) in names.iter().enumerate() {
            for (candidate, span) in &names[index + 1..] {
                if candidate == name {
                    return Err(ParseError::concat_parts(
                        &[
                            "duplicate lexical declaration `",
                            name,
                            "` in class static block",
                        ],
                        *span,
                    ));
                }
            }
        }
    }
    Ok(())
}

fn stmt_is_iteration(stmt: &Stmt) -> bool {
    matches!(
        stmt,
        Stmt::While { .. }
            | Stmt::DoWhile { .. }
            | Stmt::For { .. }
            | Stmt::ForIn { .. }
            | Stmt::ForOf { .. }
    )
}

fn reject_duplicate_method_parameters(params: &FunctionParams) -> Result<(), ParseError> {
    if let Some(span) = duplicate_parameter_span(params) {
        return Err(ParseError::new("duplicate parameter name", span));
    }
    Ok(())
}
