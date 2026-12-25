use qjs_ast::{Expr, ObjectProperty, ObjectPropertyKey, ObjectPropertyKind, Span};
use qjs_lexer::TokenKind;

use crate::expression::keyword_property_name;
use crate::{ParseError, Parser};

#[derive(Clone, Copy)]
enum ObjectMethodKind {
    Method,
    Getter,
    Setter,
}

impl Parser {
    pub(super) fn object_literal(&mut self, start: usize) -> Result<Expr, ParseError> {
        let mut properties = Vec::new();
        let mut seen_proto_setter = false;
        if !self.at(&TokenKind::RightBrace) {
            loop {
                let property = if self.at(&TokenKind::DotDotDot) {
                    let spread_token = self.advance();
                    let argument = self.assignment()?;
                    ObjectProperty {
                        key: ObjectPropertyKey::Literal(String::new()),
                        kind: ObjectPropertyKind::Spread,
                        is_proto_setter: false,
                        span: Span::new(spread_token.span.start, argument.span().end),
                        value: argument,
                    }
                } else if self.at(&TokenKind::Star) {
                    self.object_modifier_method(true, false, None)?
                } else if self.at_async_method_prefix() {
                    // `async m() {}` / `async *m() {}` async methods. `async` is a
                    // modifier only when it is followed (no line terminator) by a
                    // method-name start; otherwise it is a property name.
                    let async_token = self.advance();
                    let is_generator = self.at(&TokenKind::Star);
                    self.object_modifier_method(is_generator, true, Some(async_token.span.start))?
                } else {
                    self.object_named_property(&mut seen_proto_setter)?
                };
                properties.push(property);
                if !self.match_kind(&TokenKind::Comma) || self.at(&TokenKind::RightBrace) {
                    break;
                }
            }
        }
        let end = self
            .peek()
            .expect("parser should always have eof token")
            .span
            .end;
        self.expect(&TokenKind::RightBrace)?;
        Ok(Expr::Object {
            properties,
            span: Span::new(start, end),
        })
    }

    fn object_named_property(
        &mut self,
        seen_proto_setter: &mut bool,
    ) -> Result<ObjectProperty, ParseError> {
        let key_token = self.advance();
        let key_span = key_token.span;
        // A `\u`-escaped `get`/`set` is never the accessor keyword (12.7.2):
        // it is treated as an ordinary property name, which makes `get m() {}`
        // a SyntaxError.
        let accessor_kind = if !key_token.had_escape
            && !self.at(&TokenKind::Colon)
            && !self.at(&TokenKind::Comma)
            && !self.at(&TokenKind::LeftParen)
            && !self.at(&TokenKind::RightBrace)
        {
            match &key_token.kind {
                TokenKind::Identifier(name) if name == "get" => Some(ObjectMethodKind::Getter),
                TokenKind::Identifier(name) if name == "set" => Some(ObjectMethodKind::Setter),
                _ => None,
            }
        } else {
            None
        };

        let (key, kind, is_proto_setter, value) = if let Some(method_kind) = accessor_kind {
            let prop_token = self.advance();
            let prop_span = prop_token.span;
            let (key, _) = self.object_property_key(prop_token)?;
            let value = self.parse_object_method(
                key_span.start,
                prop_span,
                &key,
                false,
                false,
                method_kind,
            )?;
            let prop_kind = match method_kind {
                ObjectMethodKind::Getter => ObjectPropertyKind::Getter,
                ObjectMethodKind::Setter => ObjectPropertyKind::Setter,
                ObjectMethodKind::Method => unreachable!(),
            };
            (key, prop_kind, false, value)
        } else {
            let (key, shorthand_value) = self.object_property_key(key_token)?;
            let (value, is_colon_data) =
                self.object_property_value(key_span, &key, shorthand_value)?;
            // `{ __proto__: expr }` sets [[Prototype]] only for the
            // literal-key colon data form, not shorthand/computed/method.
            let is_proto_setter = is_colon_data
                && matches!(&key, ObjectPropertyKey::Literal(name) if name == "__proto__");
            if is_proto_setter {
                if *seen_proto_setter {
                    return Err(ParseError {
                        message: "duplicate __proto__ property in object literal".to_owned(),
                        span: key_span,
                    });
                }
                *seen_proto_setter = true;
            }
            (key, ObjectPropertyKind::Data, is_proto_setter, value)
        };
        let span = Span::new(key_span.start, value.span().end);
        Ok(ObjectProperty {
            key,
            kind,
            is_proto_setter,
            value,
            span,
        })
    }

    fn object_modifier_method(
        &mut self,
        is_generator: bool,
        is_async: bool,
        async_start: Option<usize>,
    ) -> Result<ObjectProperty, ParseError> {
        let start = if is_generator {
            let star = self.advance();
            async_start.unwrap_or(star.span.start)
        } else {
            async_start.expect("async method requires start offset")
        };
        let key_token = self.advance();
        let key_span = key_token.span;
        let (key, _) = self.object_property_key(key_token)?;
        if is_async && !is_generator && !self.at(&TokenKind::LeftParen) {
            return Err(ParseError {
                message: "expected `(` after async method name".to_owned(),
                span: key_span,
            });
        }
        let value = self.parse_object_method(
            start,
            key_span,
            &key,
            is_generator,
            is_async,
            ObjectMethodKind::Method,
        )?;
        let span = Span::new(start, value.span().end);
        Ok(ObjectProperty {
            key,
            kind: ObjectPropertyKind::Data,
            is_proto_setter: false,
            value,
            span,
        })
    }

    fn object_property_key(
        &mut self,
        key_token: qjs_lexer::Token,
    ) -> Result<(ObjectPropertyKey, Option<Expr>), ParseError> {
        match key_token.kind {
            TokenKind::Identifier(name) => {
                let value = Expr::Identifier {
                    name: name.clone(),
                    span: key_token.span,
                };
                Ok((ObjectPropertyKey::Literal(name), Some(value)))
            }
            TokenKind::Let => {
                // `let` is a contextual keyword with a dedicated token. As an
                // object shorthand it is an `IdentifierReference` (legal in
                // sloppy mode, rejected in strict mode by the shorthand
                // validator), while it stays a valid property/method name
                // (`{ let: 1 }`, `{ let() {} }`) through its literal key.
                let value = Expr::Identifier {
                    name: "let".to_owned(),
                    span: key_token.span,
                };
                Ok((ObjectPropertyKey::Literal("let".to_owned()), Some(value)))
            }
            TokenKind::String(name) => Ok((ObjectPropertyKey::Literal(name), None)),
            TokenKind::Number(raw) => {
                self.reject_strict_legacy_numeric_literal(&raw, key_token.span)?;
                Ok((
                    ObjectPropertyKey::Literal(crate::helpers::numeric_property_key(&raw)),
                    None,
                ))
            }
            TokenKind::BigInt(raw) => Ok((
                ObjectPropertyKey::Literal(crate::helpers::bigint_property_key(&raw)),
                None,
            )),
            TokenKind::True => Ok((ObjectPropertyKey::Literal("true".to_owned()), None)),
            TokenKind::False => Ok((ObjectPropertyKey::Literal("false".to_owned()), None)),
            TokenKind::Null => Ok((ObjectPropertyKey::Literal("null".to_owned()), None)),
            TokenKind::LeftBracket => {
                let name = self.assignment_allow_in()?;
                self.expect(&TokenKind::RightBracket)?;
                Ok((ObjectPropertyKey::Computed(name), None))
            }
            kind => {
                if let Some(name) = keyword_property_name(&kind) {
                    Ok((ObjectPropertyKey::Literal(name.to_owned()), None))
                } else {
                    Err(ParseError {
                        message: "expected property name".to_owned(),
                        span: key_token.span,
                    })
                }
            }
        }
    }

    /// Validates an object-literal shorthand `IdentifierReference` (`{ x }`).
    /// A shorthand reads the binding `x`, so the name must be a legal identifier
    /// reference in the current context. A shorthand reads its key token
    /// directly, bypassing the validation a parsed identifier expression
    /// receives, so the same strict-mode reserved-word and context-restricted
    /// (`await`/`arguments`/`yield`) early errors are applied here.
    fn validate_object_shorthand_identifier(
        &self,
        name: &str,
        span: Span,
    ) -> Result<(), ParseError> {
        if (self.strict || self.in_generator) && name == "yield" {
            return Err(ParseError {
                message: "`yield` may not be used as an identifier here".to_owned(),
                span,
            });
        }
        if self.strict && crate::statement::is_strict_reserved_word(name) {
            return Err(ParseError {
                message: format!("`{name}` is a reserved word in strict mode"),
                span,
            });
        }
        if (self.in_async || self.in_static_block) && name == "await" {
            return Err(ParseError {
                message: format!("`{name}` is not allowed as an identifier here"),
                span,
            });
        }
        if self.in_static_block && matches!(name, "arguments" | "yield") {
            return Err(ParseError {
                message: format!("`{name}` is not allowed in a class static block"),
                span,
            });
        }
        Ok(())
    }

    /// Parses an object property value. The returned flag is `true` only for
    /// the plain colon data form (`PropertyName : AssignmentExpression`), which
    /// is the only shape eligible for the `__proto__` prototype special form.
    fn object_property_value(
        &mut self,
        key_span: Span,
        key: &ObjectPropertyKey,
        shorthand_value: Option<Expr>,
    ) -> Result<(Expr, bool), ParseError> {
        if self.at(&TokenKind::LeftParen) {
            let func = self.parse_object_method(
                key_span.start,
                key_span,
                key,
                false,
                false,
                ObjectMethodKind::Method,
            )?;
            return Ok((func, false));
        }

        if self.match_kind(&TokenKind::Colon) {
            return Ok((self.assignment()?, true));
        }

        if let Some(value) = shorthand_value {
            if let Expr::Identifier { name, span } = &value {
                self.validate_object_shorthand_identifier(name, *span)?;
            }
            return Ok((value, false));
        }

        Err(ParseError {
            message: "expected `:` after property name".to_owned(),
            span: match key {
                ObjectPropertyKey::Literal(_) => key_span,
                ObjectPropertyKey::Computed(expr) => expr.span(),
            },
        })
    }

    fn parse_object_method(
        &mut self,
        start: usize,
        key_span: Span,
        key: &ObjectPropertyKey,
        is_generator: bool,
        is_async: bool,
        kind: ObjectMethodKind,
    ) -> Result<Expr, ParseError> {
        let previous_method = self.in_method;
        let previous_generator = self.in_generator;
        let previous_async = self.in_async;
        let previous_function = self.in_function;
        let previous_allow_return = self.allow_return;
        let previous_static_block = self.in_static_block;
        self.in_method = true;
        self.in_generator = is_generator;
        self.in_async = is_async;
        self.in_function = true;
        self.allow_return = true;
        // An object-literal method or accessor body is a function boundary: a
        // class static block's early errors do not reach into it.
        self.in_static_block = false;

        let parsed =
            (|| -> Result<(qjs_ast::FunctionParams, Vec<qjs_ast::Stmt>, usize), ParseError> {
                let params = self.function_parameters_with_context(is_generator, is_async)?;
                match kind {
                    ObjectMethodKind::Getter => {
                        if !params.is_empty() {
                            return Err(ParseError {
                                message: "getter must not have parameters".to_owned(),
                                span: key_span,
                            });
                        }
                    }
                    ObjectMethodKind::Setter => {
                        if params.positional.len() != 1 || params.rest.is_some() {
                            return Err(ParseError {
                                message: "setter must have exactly one parameter".to_owned(),
                                span: key_span,
                            });
                        }
                        reject_duplicate_method_parameters(&params)?;
                    }
                    ObjectMethodKind::Method => {
                        reject_duplicate_method_parameters(&params)?;
                    }
                }
                let body_start = self
                    .peek()
                    .expect("parser should always have eof token")
                    .span
                    .start;
                let body = self.block_body()?;
                Ok((params, body, body_start))
            })();

        self.in_method = previous_method;
        self.in_generator = previous_generator;
        self.in_async = previous_async;
        self.in_function = previous_function;
        self.allow_return = previous_allow_return;
        self.in_static_block = previous_static_block;

        let (params, body, body_start) = parsed?;
        self.reject_invalid_function_parameters(&params, &body, body_start)?;
        let end = self
            .tokens
            .get(self.cursor.saturating_sub(1))
            .expect("parser should always have eof token")
            .span
            .end;
        let name = match key {
            ObjectPropertyKey::Literal(name) => Some(name.clone()),
            ObjectPropertyKey::Computed(_) => None,
        };
        Ok(Expr::Function {
            name,
            params,
            body,
            constructable: false,
            lexical_this: false,
            lexical_arguments: false,
            is_generator,
            is_async,
            span: Span::new(start, end),
        })
    }

    /// Reports whether the parser is at an `async` method prefix in an object
    /// literal or class body: an `async` identifier with no following line
    /// terminator, followed by a token that begins a method name (or `*` for an
    /// async generator) rather than `(`, `:`, `,`, `}`, or `=` which would make
    /// `async` itself the property/field name.
    pub(crate) fn at_async_method_prefix(&self) -> bool {
        let Some(async_token) = self.peek() else {
            return false;
        };
        // A `\u`-escaped spelling of `async` is never the method modifier
        // keyword (12.7.2): `async m() {}` is a SyntaxError, not a method.
        if async_token.had_escape
            || !matches!(&async_token.kind, TokenKind::Identifier(name) if name == "async")
        {
            return false;
        }
        let Some(next) = self.peek_nth(1) else {
            return false;
        };
        if self.has_line_terminator_between(async_token.span.end, next.span.start) {
            return false;
        }
        token_starts_async_method_name(&next.kind)
    }
}

/// Reports whether a token can follow the `async` method modifier as the start
/// of a method name (or generator marker). Punctuators that would make `async`
/// a plain property name or field are excluded.
fn token_starts_async_method_name(kind: &TokenKind) -> bool {
    match kind {
        TokenKind::Star
        | TokenKind::Identifier(_)
        | TokenKind::PrivateName(_)
        | TokenKind::String(_)
        | TokenKind::Number(_)
        | TokenKind::BigInt(_)
        | TokenKind::LeftBracket => true,
        other => keyword_property_name(other).is_some(),
    }
}

fn reject_duplicate_method_parameters(params: &qjs_ast::FunctionParams) -> Result<(), ParseError> {
    if let Some(span) = crate::statement::duplicate_parameter_span(params) {
        return Err(ParseError {
            message: "duplicate parameter name".to_owned(),
            span,
        });
    }
    Ok(())
}
