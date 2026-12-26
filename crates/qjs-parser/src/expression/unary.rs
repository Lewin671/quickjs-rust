use qjs_ast::{AssignmentTarget, Expr, Span, UnaryOp, UpdateOp};
use qjs_lexer::TokenKind;

use crate::helpers::assignment_target;
use crate::{ParseError, Parser};

impl Parser {
    pub(crate) fn unary(&mut self) -> Result<Expr, ParseError> {
        let token = self.peek().expect("parser should always have eof token");
        let token_span = token.span;
        if let TokenKind::PrivateName(name) = &token.kind {
            let name = name.clone();
            return self.private_in_expression(name, token_span);
        }
        // `await UnaryExpression` is only a keyword inside an async function
        // body. In an async parameter list it is an early error; an ordinary
        // nested function resets the async context, so `await` is an identifier
        // there again.
        if self.in_async && matches!(&token.kind, TokenKind::Identifier(name) if name == "await") {
            if token.had_escape {
                return Err(ParseError::new(
                    "`await` keyword may not contain escapes",
                    token_span,
                ));
            }
            return self.with_depth(|parser| parser.await_expression(token_span));
        }
        if matches!(token.kind, TokenKind::PlusPlus | TokenKind::MinusMinus) {
            let update_op = if token.kind == TokenKind::PlusPlus {
                UpdateOp::Increment
            } else {
                UpdateOp::Decrement
            };
            self.bump();
            let operand = self.with_depth(Self::unary)?;
            let target = assignment_target(operand, false, self.strict, true)?;
            if self.strict {
                if let AssignmentTarget::Identifier { name, span, .. } = &target {
                    if matches!(name.as_str(), "eval" | "arguments") {
                        return Err(ParseError::concat_parts(
                            &[
                                "`",
                                &name,
                                "` may not be an assignment target in strict mode",
                            ],
                            *span,
                        ));
                    }
                }
            }
            let span = Span::new(token_span.start, target.span().end);
            return Ok(Expr::Update {
                target,
                op: update_op,
                prefix: true,
                span,
            });
        }

        let op = match token.kind {
            TokenKind::Plus => UnaryOp::Plus,
            TokenKind::Minus => UnaryOp::Minus,
            TokenKind::Bang => UnaryOp::Not,
            TokenKind::Tilde => UnaryOp::BitwiseNot,
            TokenKind::Typeof => UnaryOp::Typeof,
            TokenKind::Void => UnaryOp::Void,
            TokenKind::Delete => UnaryOp::Delete,
            TokenKind::New => {
                return self.with_depth(|parser| parser.new_expression(token_span.start));
            }
            _ => return self.postfix(),
        };
        if op == UnaryOp::Typeof
            && matches!(self.peek_nth(1), Some(next) if matches!(&next.kind, TokenKind::Identifier(name) if name == "import") && !next.had_escape)
            && !matches!(
                self.peek_nth(2).map(|next| &next.kind),
                Some(TokenKind::LeftParen | TokenKind::Dot)
            )
        {
            let import_span = self.peek_nth(1).expect("checked import token").span;
            return Err(ParseError::new(
                "`import` must be followed by `(` or `.` after `typeof`",
                import_span,
            ));
        }
        self.bump();
        let argument = self.with_depth(Self::unary)?;
        if op == UnaryOp::Delete {
            // `delete obj.#x` (a private member reference) is a syntax error.
            if matches!(
                &argument,
                Expr::Member {
                    property: qjs_ast::MemberProperty::Private(_),
                    ..
                }
            ) {
                return Err(ParseError::new(
                    "cannot delete a private member",
                    Span::new(token_span.start, argument.span().end),
                ));
            }
            // In strict mode, `delete identifier` is a SyntaxError.
            if self.strict && matches!(&argument, Expr::Identifier { .. }) {
                return Err(ParseError::new(
                    "cannot delete an unqualified identifier in strict mode",
                    Span::new(token_span.start, argument.span().end),
                ));
            }
        }
        let span = Span::new(token_span.start, argument.span().end);
        Ok(Expr::Unary {
            op,
            argument: Box::new(argument),
            span,
        })
    }

    /// Parses an `await UnaryExpression` expression. The caller has confirmed
    /// an async context and an `await` token, which is the current token.
    fn await_expression(&mut self, await_span: Span) -> Result<Expr, ParseError> {
        // `await` is an early error in an async function's parameter list.
        if self.in_async_params {
            return Err(ParseError::new(
                "`await` is not allowed in async function parameters",
                await_span,
            ));
        }
        self.bump();
        let argument = self.unary()?;
        let span = Span::new(await_span.start, argument.span().end);
        Ok(Expr::Await {
            argument: Box::new(argument),
            span,
        })
    }

    fn postfix(&mut self) -> Result<Expr, ParseError> {
        let expr = self.call()?;
        let Some(token) = self.peek() else {
            return Ok(expr);
        };
        let op = match token.kind {
            TokenKind::PlusPlus => UpdateOp::Increment,
            TokenKind::MinusMinus => UpdateOp::Decrement,
            _ => return Ok(expr),
        };
        let token_span = token.span;
        if self.has_line_terminator_between(expr.span().end, token_span.start) {
            return Ok(expr);
        }
        self.bump();
        let start = expr.span().start;
        let target = assignment_target(expr, false, self.strict, true)?;
        if self.strict {
            if let AssignmentTarget::Identifier { name, span, .. } = &target {
                if matches!(name.as_str(), "eval" | "arguments") {
                    return Err(ParseError::concat_parts(
                        &[
                            "`",
                            &name,
                            "` may not be an assignment target in strict mode",
                        ],
                        *span,
                    ));
                }
            }
        }
        Ok(Expr::Update {
            target,
            op,
            prefix: false,
            span: Span::new(start, token_span.end),
        })
    }

    /// Parses an ergonomic brand check `#name in ShiftExpression`. A private
    /// name in any other expression position is a syntax error.
    fn private_in_expression(&mut self, name: String, span: Span) -> Result<Expr, ParseError> {
        self.bump();
        if !self.in_allowed() || !self.at(&TokenKind::In) {
            return Err(ParseError::concat_parts(
                &[
                    "private name `#",
                    &name,
                    "` is only valid on the left of `in` or as a member \
                     access",
                ],
                span,
            ));
        }
        self.note_private_reference(&name, span);
        self.expect(&TokenKind::In)?;
        // The right operand is a ShiftExpression, which can never begin with a
        // private name, so `#a in #b in c` is a syntax error (a private name is
        // only valid on the left of `in`). A parenthesized `#a in (#b in c)` is
        // fine because the inner expression is a fresh relational context.
        if let Some(token) = self.peek()
            && let TokenKind::PrivateName(rhs) = &token.kind
        {
            return Err(ParseError::concat_parts(
                &[
                    "private name `#",
                    &rhs,
                    "` is only valid on the left of `in` or as a member access",
                ],
                token.span,
            ));
        }
        let object = self.shift_expression()?;
        let full = Span::new(span.start, object.span().end);
        Ok(Expr::PrivateIn {
            name,
            object: Box::new(object),
            span: full,
        })
    }

    fn new_expression(&mut self, start: usize) -> Result<Expr, ParseError> {
        self.expect(&TokenKind::New)?;
        if self.match_kind(&TokenKind::Dot) {
            let (is_target, property_span) = {
                let property = self.advance_ref();
                (
                    matches!(&property.kind, TokenKind::Identifier(name) if name == "target")
                        && !property.had_escape,
                    property.span,
                )
            };
            if !is_target {
                return Err(ParseError::new(
                    "only `new.target` is a valid `new.` meta-property",
                    property_span,
                ));
            }
            if !self.in_function {
                return Err(ParseError::new(
                    "`new.target` is only allowed inside functions",
                    Span::new(start, property_span.end),
                ));
            }
            // `new.target` is a MetaProperty, i.e. a MemberExpression head, so
            // it can be followed by member access, calls, and optional chains
            // (`new.target?.()`, `new.target?.a`).
            let new_target = Expr::NewTarget {
                span: Span::new(start, property_span.end),
            };
            return self.finish_call_member_chain(new_target);
        }
        let callee_parenthesized = self.at(&TokenKind::LeftParen);
        if self.in_async
            && matches!(self.peek().map(|token| &token.kind), Some(TokenKind::Identifier(name)) if name == "await")
        {
            let await_span = self.peek().expect("checked await token").span;
            return Err(ParseError::new(
                "`await` is not a valid direct `new` operand",
                await_span,
            ));
        }
        // `new NewExpression`: the operand of `new` may itself be a `new`
        // expression (`new new X`), which recurses rather than parsing as a
        // MemberExpression primary. Any `(args)` binds to the inner `new`.
        let callee = if self.at(&TokenKind::New) {
            let nested_start = self.peek().map_or(start, |token| token.span.start);
            self.with_depth(|parser| parser.new_expression(nested_start))?
        } else {
            let mut callee = self.member_chain()?;
            while self.at_template_literal() {
                callee = self.finish_tagged_template_literal(callee)?;
            }
            callee
        };
        // `import(...)` is a CallExpression; a direct `new import(...)` is a
        // syntax error, while `new (import(...))` is a covered expression and
        // reaches runtime. `import.meta` is a valid NewExpression operand and
        // fails later because the meta object is not a constructor.
        if matches!(callee, Expr::ImportCall { .. }) && !callee_parenthesized {
            return Err(ParseError::new(
                "`import` is not a valid `new` operand",
                callee.span(),
            ));
        }
        let mut expr = if self.match_kind(&TokenKind::LeftParen) {
            let mut call = self.finish_call(callee)?;
            let Expr::Call {
                callee,
                arguments,
                span,
            } = &mut call
            else {
                unreachable!("finish_call must produce a call expression");
            };
            let dummy = Box::new(Expr::This {
                span: Span::new(0, 0),
            });
            Expr::New {
                callee: std::mem::replace(callee, dummy),
                arguments: std::mem::take(arguments),
                span: Span::new(start, span.end),
            }
        } else {
            let end = callee.span().end;
            Expr::New {
                callee: Box::new(callee),
                arguments: Vec::new(),
                span: Span::new(start, end),
            }
        };
        expr = self.finish_call_member_chain(expr)?;
        Ok(expr)
    }
}
