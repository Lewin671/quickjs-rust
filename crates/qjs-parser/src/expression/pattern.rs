//! Destructuring assignment patterns: the ObjectLiteral / ArrayLiteral
//! cover grammar reparsed as assignment targets.

use crate::expression::keyword_property_name;
use crate::helpers::assignment_target;
use crate::{ParseError, Parser, TokenKind};
use qjs_ast::{
    AssignmentOp, AssignmentTarget, AssignmentTargetElement, AssignmentTargetProperty,
    AssignmentTargetPropertyKey, Expr, Span,
};

impl Parser<'_> {
    /// Attempts to parse a destructuring assignment starting at `{` or `[`.
    ///
    /// This is the cover-grammar reparse: the tokens are speculatively read
    /// as an assignment pattern, and when they do not form a pattern
    /// followed by `=`, the cursor rewinds so the caller parses them as an
    /// ordinary literal expression instead.
    pub(crate) fn try_destructuring_assignment(&mut self) -> Result<Option<Expr>, ParseError> {
        if !self.at(&TokenKind::LeftBrace) && !self.at(&TokenKind::LeftBracket) {
            return Ok(None);
        }
        self.ensure_closers();
        // A destructuring assignment's pattern is followed by `=`. Checking the
        // token after the matching closer first keeps an array or object
        // literal from being parsed twice -- once as a pattern -- at every
        // level of its nesting.
        let followed_by_equal = self
            .closers
            .get(self.cursor)
            .filter(|&&close| close != crate::cursor::NO_CLOSER)
            .and_then(|&close| self.tokens.get(close as usize + 1))
            .is_some_and(|token| token.kind == TokenKind::Equal);
        if !followed_by_equal {
            return Ok(None);
        }
        let start_cursor = self.cursor;
        let target = match self.assignment_pattern() {
            Ok(target) => target,
            Err(err) if self.depth_exceeded => return Err(err),
            Err(_) => {
                self.cursor = start_cursor;
                return Ok(None);
            }
        };
        if !self.match_kind(&TokenKind::Equal) {
            self.cursor = start_cursor;
            return Ok(None);
        }
        let value = self.assignment()?;
        let span = Span::new(target.span().start, value.span().end);
        Ok(Some(Expr::Assignment {
            target,
            op: AssignmentOp::Assign,
            value: Box::new(value),
            span,
        }))
    }

    /// Parses a destructuring assignment target: a nested pattern or a
    /// simple identifier / member reference.
    pub(crate) fn assignment_pattern(&mut self) -> Result<AssignmentTarget, ParseError> {
        if self.at(&TokenKind::LeftBracket) || self.at(&TokenKind::LeftBrace) {
            let start_cursor = self.cursor;
            let nested = if self.at(&TokenKind::LeftBracket) {
                self.with_depth(Self::array_assignment_pattern)
            } else {
                self.with_depth(Self::object_assignment_pattern)
            };
            // A literal followed by a member or call continuation is a
            // LeftHandSideExpression target, not a nested pattern
            // (e.g. `[ {}[key()] ] = value`).
            match nested {
                Ok(pattern) if !self.at_member_continuation() => return Ok(pattern),
                Err(err) if self.depth_exceeded => return Err(err),
                Ok(_) | Err(_) => self.cursor = start_cursor,
            }
        }
        self.simple_assignment_target()
    }

    fn at_member_continuation(&self) -> bool {
        matches!(
            self.peek().map(|token| &token.kind),
            Some(TokenKind::Dot | TokenKind::LeftBracket | TokenKind::LeftParen)
        ) || self.at_template_literal()
    }

    fn simple_assignment_target(&mut self) -> Result<AssignmentTarget, ParseError> {
        let expr = self.call()?;
        let parenthesized = self
            .tokens
            .get(self.cursor.saturating_sub(1))
            .is_some_and(|token| token.kind == TokenKind::RightParen);
        let target = assignment_target(expr, parenthesized, self.strict, true)?;
        // Strict mode: `eval` and `arguments` are not valid simple assignment
        // targets, including inside a destructuring pattern.
        if self.strict
            && let AssignmentTarget::Identifier { name, span, .. } = &target
            && matches!(name.as_str(), "eval" | "arguments")
        {
            return Err(ParseError::concat_parts(
                &[
                    "`",
                    name,
                    "` may not be a destructuring target in strict mode",
                ],
                *span,
            ));
        }
        Ok(target)
    }

    fn array_assignment_pattern(&mut self) -> Result<AssignmentTarget, ParseError> {
        let start = self.bump().start;
        let mut elements = Vec::new();
        let mut rest = None;
        while !self.at(&TokenKind::RightBracket) {
            if self.match_kind(&TokenKind::Comma) {
                elements.push(None);
                continue;
            }
            if self.match_kind(&TokenKind::DotDotDot) {
                let target = self.assignment_pattern()?;
                if self.at(&TokenKind::Equal) {
                    return Err(ParseError::new(
                        "rest element must not have a default",
                        target.span(),
                    ));
                }
                rest = Some(Box::new(target));
                break;
            }

            let target = self.assignment_pattern()?;
            let default = if self.match_kind(&TokenKind::Equal) {
                Some(self.assignment()?)
            } else {
                None
            };
            let end = default
                .as_ref()
                .map_or(target.span().end, |expr| expr.span().end);
            let span = Span::new(target.span().start, end);
            elements.push(Some(AssignmentTargetElement {
                target,
                default,
                span,
            }));
            if !self.match_kind(&TokenKind::Comma) {
                break;
            }
        }
        self.expect(&TokenKind::RightBracket)?;
        let end = self.tokens[self.cursor - 1].span.end;
        Ok(AssignmentTarget::ArrayPattern {
            elements,
            rest,
            span: Span::new(start, end),
        })
    }

    fn object_assignment_pattern(&mut self) -> Result<AssignmentTarget, ParseError> {
        let start = self.bump().start;
        let mut properties = Vec::new();
        let mut rest = None;
        while !self.at(&TokenKind::RightBrace) {
            if self.match_kind(&TokenKind::DotDotDot) {
                // Rest targets must be simple references, not nested patterns.
                rest = Some(Box::new(self.simple_assignment_target()?));
                break;
            }

            let key_idx = self.cursor;
            let key_span = self.bump();
            let shorthand = matches!(self.tokens[key_idx].kind, TokenKind::Identifier(_));
            let key = match &self.tokens[key_idx].kind {
                TokenKind::LeftBracket => {
                    let expr = self.assignment_allow_in()?;
                    self.expect(&TokenKind::RightBracket)?;
                    AssignmentTargetPropertyKey::Computed(expr)
                }
                TokenKind::Identifier(key) | TokenKind::String(key) => {
                    AssignmentTargetPropertyKey::Literal(key.as_ref().to_owned())
                }
                TokenKind::Number(key) => {
                    let key = *key;
                    self.reject_strict_legacy_numeric_literal(key, key_span)?;
                    AssignmentTargetPropertyKey::Literal(crate::helpers::numeric_property_key(key))
                }
                TokenKind::BigInt(key) => {
                    AssignmentTargetPropertyKey::Literal(crate::helpers::bigint_property_key(key))
                }
                kind => keyword_property_name(kind)
                    .map(str::to_owned)
                    .map(AssignmentTargetPropertyKey::Literal)
                    .ok_or_else(|| {
                        ParseError::new("expected assignment property name", key_span)
                    })?,
            };

            let target = if self.match_kind(&TokenKind::Colon) {
                self.assignment_pattern()?
            } else if shorthand {
                let name = key
                    .as_literal()
                    .expect("shorthand keys are always literal")
                    .to_owned();
                self.validate_shorthand_assignment_target(&name, key_span)?;
                AssignmentTarget::Identifier {
                    name,
                    span: key_span,
                    parenthesized: false,
                }
            } else {
                return Err(ParseError::new(
                    "expected `:` after assignment property name",
                    key_span,
                ));
            };
            let default = if self.match_kind(&TokenKind::Equal) {
                Some(self.assignment()?)
            } else {
                None
            };
            let end = default
                .as_ref()
                .map_or(target.span().end, |expr| expr.span().end);
            properties.push(AssignmentTargetProperty {
                key,
                target,
                default,
                span: Span::new(key_span.start, end),
            });
            if !self.match_kind(&TokenKind::Comma) {
                break;
            }
        }
        self.expect(&TokenKind::RightBrace)?;
        let end = self.tokens[self.cursor - 1].span.end;
        Ok(AssignmentTarget::ObjectPattern {
            properties,
            rest,
            span: Span::new(start, end),
        })
    }

    fn validate_shorthand_assignment_target(
        &self,
        name: &str,
        span: Span,
    ) -> Result<(), ParseError> {
        if crate::helpers::is_reserved_identifier_name(name) || matches!(name, "export" | "import")
        {
            return Err(ParseError::concat_parts(
                &["`", name, "` is a reserved word"],
                span,
            ));
        }
        if (self.strict || self.in_generator) && name == "yield" {
            return Err(ParseError::new(
                "`yield` may not be used as an identifier here",
                span,
            ));
        }
        if self.strict && matches!(name, "eval" | "arguments") {
            return Err(ParseError::concat_parts(
                &[
                    "`",
                    name,
                    "` may not be a destructuring target in strict mode",
                ],
                span,
            ));
        }
        if self.strict && (name == "let" || is_strict_assignment_reserved_word(name)) {
            return Err(ParseError::concat_parts(
                &["`", name, "` is a reserved word in strict mode"],
                span,
            ));
        }
        Ok(())
    }
}

fn is_strict_assignment_reserved_word(name: &str) -> bool {
    matches!(
        name,
        "implements" | "interface" | "package" | "private" | "protected" | "public" | "static"
    )
}
