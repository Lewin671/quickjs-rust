use qjs_ast::{ArrayElement, CallArgument, Expr, Literal, Span};
use qjs_lexer::{TemplateSegment, TokenKind};

use crate::expression::{has_legacy_octal_escape, is_legacy_octal_or_non_octal_decimal_literal};
use crate::{ParseError, Parser};

impl Parser {
    pub(crate) fn primary(&mut self) -> Result<Expr, ParseError> {
        // `async function ...` is an async function expression. `async` is
        // contextual; with no `function` immediately after it is a plain
        // identifier (and `async ... =>` arrow forms are handled earlier in the
        // assignment parser).
        if let Some(error) = self.escaped_async_function_keyword_error() {
            return Err(error);
        }
        if self.at_async_function_keyword() {
            let async_token = self.advance();
            self.expect(&TokenKind::Function)?;
            return self.with_depth(|parser| {
                parser.function_expression_with_async(async_token.span.start, true)
            });
        }
        // `import(...)` dynamic import and `import.meta` meta-property. `import`
        // is a contextual keyword (lexed as an identifier); a following `(` or
        // `.` selects these expression forms rather than a plain reference.
        if self.at_import_expression() {
            return self.import_expression();
        }
        let token = self.advance();
        match token.kind {
            TokenKind::Identifier(name) => {
                if crate::helpers::is_reserved_identifier_name(&name) {
                    return Err(ParseError {
                        message: format!("`{name}` is a reserved word"),
                        span: token.span,
                    });
                }
                // `import`/`export` are reserved words; the bare keyword forms
                // (`import(...)`, `import.meta`, module `import`/`export`) are
                // handled before reaching here, so an identifier spelled
                // `import`/`export` only arrives via an escape sequence
                // (`import`), which is an early error.
                if name == "import" || name == "export" {
                    return Err(ParseError {
                        message: format!("`{name}` is a reserved word"),
                        span: token.span,
                    });
                }
                if (self.strict || self.in_generator) && name == "yield" {
                    return Err(ParseError {
                        message: "`yield` may not be used as an identifier here".to_owned(),
                        span: token.span,
                    });
                }
                if self.in_static_block && matches!(name.as_str(), "arguments" | "await" | "yield")
                {
                    return Err(ParseError {
                        message: format!("`{name}` is not allowed in a class static block"),
                        span: token.span,
                    });
                }
                if self.in_field_initializer && name == "arguments" {
                    return Err(ParseError {
                        message: "'arguments' is not allowed in a class field initializer"
                            .to_owned(),
                        span: token.span,
                    });
                }
                Ok(Expr::Identifier {
                    name,
                    span: token.span,
                })
            }
            TokenKind::Let => Ok(Expr::Identifier {
                name: "let".to_owned(),
                span: token.span,
            }),
            TokenKind::Number(raw) => {
                self.reject_strict_legacy_numeric_literal(&raw, token.span)?;
                Ok(Expr::Literal(Literal::Number {
                    raw,
                    span: token.span,
                }))
            }
            TokenKind::BigInt(raw) => Ok(Expr::Literal(Literal::BigInt {
                raw,
                span: token.span,
            })),
            TokenKind::String(value) => {
                self.reject_strict_legacy_octal_escape(
                    &self.source[token.span.start..token.span.end],
                    token.span,
                )?;
                Ok(Expr::Literal(Literal::String {
                    value,
                    span: token.span,
                }))
            }
            TokenKind::TemplateNoSubstitution(segment) => {
                self.reject_template_legacy_octal_escape(&segment.raw, token.span)?;
                let value = self.require_template_cooked(segment.cooked, token.span)?;
                Ok(Expr::Literal(Literal::String {
                    value,
                    span: token.span,
                }))
            }
            TokenKind::TemplateHead(segment) => {
                self.with_depth(|parser| parser.template_literal(segment, token.span.start))
            }
            TokenKind::True => Ok(Expr::Literal(Literal::Boolean {
                value: true,
                span: token.span,
            })),
            TokenKind::False => Ok(Expr::Literal(Literal::Boolean {
                value: false,
                span: token.span,
            })),
            TokenKind::Null => Ok(Expr::Literal(Literal::Null { span: token.span })),
            TokenKind::This => Ok(Expr::This { span: token.span }),
            TokenKind::Super => self.super_expression(token.span),
            TokenKind::Function => {
                self.with_depth(|parser| parser.function_expression(token.span.start))
            }
            TokenKind::Class => self.with_depth(|parser| parser.class_expression(token.span.start)),
            TokenKind::RegularExpression { pattern, flags } => {
                Ok(regexp_constructor_expr(token.span, pattern, flags))
            }
            TokenKind::Slash => self.regexp_literal(token.span.start),
            TokenKind::LeftBracket => {
                self.with_depth(|parser| parser.array_literal(token.span.start))
            }
            TokenKind::LeftBrace => {
                self.with_depth(|parser| parser.object_literal(token.span.start))
            }
            TokenKind::LeftParen => self.with_depth(|parser| {
                let expr = parser.expression()?;
                parser.expect(&TokenKind::RightParen)?;
                Ok(expr)
            }),
            _ => Err(ParseError {
                message: "expected expression".to_owned(),
                span: token.span,
            }),
        }
    }

    /// Parses a `super` keyword reference, validating that it appears in a
    /// legal context. `super.x`/`super[x]` require a method or accessor body;
    /// `super(...)` requires a derived-class constructor body. A bare `super`
    /// (not followed by `.`, `[`, or `(`) is always a syntax error.
    fn super_expression(&mut self, span: Span) -> Result<Expr, ParseError> {
        match self.peek().map(|token| &token.kind) {
            Some(TokenKind::Dot | TokenKind::LeftBracket) => {
                if !self.in_method {
                    return Err(ParseError {
                        message: "'super' property access is only allowed in methods".to_owned(),
                        span,
                    });
                }
            }
            Some(TokenKind::LeftParen) => {
                if !self.in_derived_constructor {
                    return Err(ParseError {
                        message: "'super' calls are only allowed in derived class constructors"
                            .to_owned(),
                        span,
                    });
                }
            }
            _ => {
                return Err(ParseError {
                    message: "'super' must be followed by '.', '[', or '('".to_owned(),
                    span,
                });
            }
        }
        Ok(Expr::Super { span })
    }

    fn regexp_literal(&mut self, start: usize) -> Result<Expr, ParseError> {
        let mut pattern = String::new();
        let mut previous_end = start + 1;
        loop {
            let token = self.advance();
            if token.span.start > previous_end {
                pattern.push_str(&self.source[previous_end..token.span.start]);
            }
            match token.kind {
                TokenKind::Slash => {
                    let end = token.span.end;
                    let mut arguments = vec![CallArgument::Expr(Expr::Literal(Literal::String {
                        value: pattern,
                        span: Span::new(start, end),
                    }))];
                    if let Some(flags) = self.regexp_flags() {
                        arguments.push(CallArgument::Expr(Expr::Literal(Literal::String {
                            span: flags.span,
                            value: flags.value,
                        })));
                    }
                    let span_end = arguments
                        .last()
                        .map_or(end, |argument| call_argument_span(argument).end);
                    return Ok(Expr::New {
                        callee: Box::new(Expr::Identifier {
                            name: "RegExp".to_owned(),
                            span: Span::new(start, start + 1),
                        }),
                        span: Span::new(start, span_end),
                        arguments,
                    });
                }
                TokenKind::Dot => pattern.push('.'),
                TokenKind::Backslash => {
                    pattern.push('\\');
                    let escaped = self.advance();
                    if escaped.kind == TokenKind::Eof {
                        return Err(ParseError {
                            message: "unterminated regular expression literal".to_owned(),
                            span: escaped.span,
                        });
                    }
                    match escaped.kind {
                        TokenKind::Identifier(text)
                        | TokenKind::Number(text)
                        | TokenKind::String(text) => pattern.push_str(&text),
                        kind => pattern.push_str(regexp_token_text(&kind).ok_or(ParseError {
                            message: "unsupported regular expression escape".to_owned(),
                            span: escaped.span,
                        })?),
                    }
                    previous_end = escaped.span.end;
                    continue;
                }
                TokenKind::Identifier(text) | TokenKind::Number(text) | TokenKind::String(text) => {
                    pattern.push_str(&text);
                }
                TokenKind::Eof => {
                    return Err(ParseError {
                        message: "unterminated regular expression literal".to_owned(),
                        span: token.span,
                    });
                }
                kind => pattern.push_str(regexp_token_text(&kind).ok_or(ParseError {
                    message: "unsupported regular expression literal".to_owned(),
                    span: token.span,
                })?),
            }
            previous_end = token.span.end;
        }
    }

    pub(crate) fn template_literal(
        &mut self,
        head: TemplateSegment,
        start: usize,
    ) -> Result<Expr, ParseError> {
        self.reject_template_legacy_octal_escape(&head.raw, Span::new(start, start))?;
        let mut parts = vec![self.require_template_cooked(head.cooked, Span::new(start, start))?];
        let mut expressions = Vec::new();
        loop {
            expressions.push(self.assignment()?);
            let token = self.advance();
            match token.kind {
                TokenKind::TemplateMiddle(segment) => {
                    self.reject_template_legacy_octal_escape(&segment.raw, token.span)?;
                    parts.push(self.require_template_cooked(segment.cooked, token.span)?);
                }
                TokenKind::TemplateTail(segment) => {
                    self.reject_template_legacy_octal_escape(&segment.raw, token.span)?;
                    parts.push(self.require_template_cooked(segment.cooked, token.span)?);
                    return Ok(Expr::Template {
                        parts,
                        expressions,
                        span: Span::new(start, token.span.end),
                    });
                }
                _ => {
                    return Err(ParseError {
                        message: "expected template literal segment".to_owned(),
                        span: token.span,
                    });
                }
            }
        }
    }

    pub(crate) fn at_template_literal(&self) -> bool {
        matches!(
            self.peek().map(|token| &token.kind),
            Some(TokenKind::TemplateNoSubstitution(_) | TokenKind::TemplateHead(_))
        )
    }

    fn require_template_cooked(
        &self,
        cooked: Option<String>,
        span: Span,
    ) -> Result<String, ParseError> {
        cooked.ok_or_else(|| ParseError {
            message: "invalid escape sequence in template literal".to_owned(),
            span,
        })
    }

    pub(crate) fn finish_tagged_template_literal(&mut self, tag: Expr) -> Result<Expr, ParseError> {
        let token = self
            .peek()
            .cloned()
            .expect("parser should always have eof token");
        match token.kind {
            TokenKind::TemplateNoSubstitution(segment) => {
                self.advance();
                let span = Span::new(tag.span().start, token.span.end);
                Ok(Expr::TaggedTemplate {
                    tag: Box::new(tag),
                    cooked: vec![segment.cooked],
                    raw: vec![segment.raw],
                    expressions: Vec::new(),
                    span,
                })
            }
            TokenKind::TemplateHead(segment) => {
                let start = tag.span().start;
                self.advance();
                let mut cooked = vec![segment.cooked];
                let mut raw = vec![segment.raw];
                let mut expressions = Vec::new();
                loop {
                    expressions.push(self.assignment()?);
                    let token = self.advance();
                    match token.kind {
                        TokenKind::TemplateMiddle(segment) => {
                            cooked.push(segment.cooked);
                            raw.push(segment.raw);
                        }
                        TokenKind::TemplateTail(segment) => {
                            cooked.push(segment.cooked);
                            raw.push(segment.raw);
                            return Ok(Expr::TaggedTemplate {
                                tag: Box::new(tag),
                                cooked,
                                raw,
                                expressions,
                                span: Span::new(start, token.span.end),
                            });
                        }
                        _ => {
                            return Err(ParseError {
                                message: "expected template literal segment".to_owned(),
                                span: token.span,
                            });
                        }
                    }
                }
            }
            _ => Err(ParseError {
                message: "expected template literal".to_owned(),
                span: token.span,
            }),
        }
    }

    fn reject_template_legacy_octal_escape(&self, raw: &str, span: Span) -> Result<(), ParseError> {
        if !has_legacy_octal_escape(raw) {
            return Ok(());
        }
        Err(ParseError {
            message: "legacy octal escape sequence is not allowed in template literals".to_owned(),
            span,
        })
    }

    fn reject_strict_legacy_octal_escape(&self, raw: &str, span: Span) -> Result<(), ParseError> {
        if !self.strict || !has_legacy_octal_escape(raw) {
            return Ok(());
        }
        Err(ParseError {
            message: "legacy octal escape sequence is not allowed in strict mode".to_owned(),
            span,
        })
    }

    pub(crate) fn reject_strict_legacy_numeric_literal(
        &self,
        raw: &str,
        span: Span,
    ) -> Result<(), ParseError> {
        if !self.strict || !is_legacy_octal_or_non_octal_decimal_literal(raw) {
            return Ok(());
        }
        Err(ParseError {
            message: "legacy numeric literal is not allowed in strict mode".to_owned(),
            span,
        })
    }

    fn regexp_flags(&mut self) -> Option<RegexpFlags> {
        let token = self.peek()?;
        let TokenKind::Identifier(value) = &token.kind else {
            return None;
        };
        let flags = RegexpFlags {
            value: value.clone(),
            span: token.span,
        };
        self.advance();
        Some(flags)
    }

    fn array_literal(&mut self, start: usize) -> Result<Expr, ParseError> {
        let mut elements = Vec::new();
        if !self.at(&TokenKind::RightBracket) {
            loop {
                if self.at(&TokenKind::Comma) {
                    elements.push(ArrayElement::Elision);
                    self.advance();
                    if self.at(&TokenKind::RightBracket) {
                        break;
                    }
                    continue;
                }
                if self.match_kind(&TokenKind::DotDotDot) {
                    elements.push(ArrayElement::Spread(self.assignment()?));
                } else {
                    elements.push(ArrayElement::Expr(self.assignment()?));
                }
                if !self.match_kind(&TokenKind::Comma) || self.at(&TokenKind::RightBracket) {
                    break;
                }
            }
        }
        let end = self
            .peek()
            .expect("parser should always have eof token")
            .span
            .end;
        self.expect(&TokenKind::RightBracket)?;
        Ok(Expr::Array {
            elements,
            span: Span::new(start, end),
        })
    }
}

fn regexp_constructor_expr(span: Span, pattern: String, flags: String) -> Expr {
    let closing_slash = span.end - flags.len() - 1;
    let mut arguments = vec![CallArgument::Expr(Expr::Literal(Literal::String {
        value: pattern,
        span: Span::new(span.start, closing_slash + 1),
    }))];
    if !flags.is_empty() {
        arguments.push(CallArgument::Expr(Expr::Literal(Literal::String {
            value: flags,
            span: Span::new(closing_slash + 1, span.end),
        })));
    }

    Expr::New {
        callee: Box::new(Expr::Identifier {
            name: "RegExp".to_owned(),
            span: Span::new(span.start, span.start + 1),
        }),
        span,
        arguments,
    }
}

fn call_argument_span(argument: &CallArgument) -> Span {
    match argument {
        CallArgument::Expr(expr) | CallArgument::Spread(expr) => expr.span(),
    }
}

struct RegexpFlags {
    value: String,
    span: Span,
}

fn regexp_token_text(kind: &TokenKind) -> Option<&'static str> {
    match kind {
        TokenKind::Star => Some("*"),
        TokenKind::Plus => Some("+"),
        TokenKind::Minus => Some("-"),
        TokenKind::Question => Some("?"),
        TokenKind::Slash => Some("/"),
        TokenKind::Backslash => Some("\\"),
        TokenKind::LeftParen => Some("("),
        TokenKind::RightParen => Some(")"),
        TokenKind::LeftBracket => Some("["),
        TokenKind::RightBracket => Some("]"),
        TokenKind::LeftBrace => Some("{"),
        TokenKind::RightBrace => Some("}"),
        TokenKind::Comma => Some(","),
        TokenKind::Colon => Some(":"),
        TokenKind::Pipe => Some("|"),
        TokenKind::Caret => Some("^"),
        _ => None,
    }
}
