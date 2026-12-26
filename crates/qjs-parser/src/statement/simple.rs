use crate::{ParseError, Parser, TokenKind};
use qjs_ast::{Span, Stmt};

impl Parser<'_> {
    pub(super) fn return_statement(&mut self) -> Result<Stmt, ParseError> {
        let start = self
            .peek()
            .expect("parser should always have eof token")
            .span
            .start;
        if self.in_static_block {
            return Err(ParseError::new(
                "`return` is not allowed in a class static block",
                Span::new(start, start + "return".len()),
            ));
        }
        if !self.allow_return {
            return Err(ParseError::new(
                "`return` is only allowed inside functions",
                Span::new(start, start + "return".len()),
            ));
        }
        let return_token_end = self
            .peek()
            .expect("parser should always have eof token")
            .span
            .end;
        self.expect(&TokenKind::Return)?;
        let next_start = self
            .peek()
            .map(|t| t.span.start)
            .unwrap_or(return_token_end);
        let has_newline = self.has_line_terminator_between(return_token_end, next_start);
        let argument = if has_newline
            || self.at(&TokenKind::Semicolon)
            || self.at(&TokenKind::RightBrace)
            || self.at(&TokenKind::Eof)
        {
            None
        } else {
            Some(self.expression()?)
        };
        self.match_kind(&TokenKind::Semicolon);
        let end = argument
            .as_ref()
            .map_or(start + "return".len(), |expr| expr.span().end);
        Ok(Stmt::Return {
            argument,
            span: Span::new(start, end),
        })
    }

    pub(super) fn throw_statement(&mut self) -> Result<Stmt, ParseError> {
        let start = self
            .peek()
            .expect("parser should always have eof token")
            .span
            .start;
        let throw_end = self
            .peek()
            .expect("parser should always have eof token")
            .span
            .end;
        self.expect(&TokenKind::Throw)?;
        let next_start = self.peek().map(|t| t.span.start).unwrap_or(throw_end);
        if self.has_line_terminator_between(throw_end, next_start) {
            return Err(ParseError::new(
                "no line terminator allowed after `throw`",
                Span::new(start, throw_end),
            ));
        }
        let argument = if self.at(&TokenKind::Semicolon)
            || self.at(&TokenKind::RightBrace)
            || self.at(&TokenKind::Eof)
        {
            None
        } else {
            Some(self.expression()?)
        };
        let mut end = argument
            .as_ref()
            .map_or(start + "throw".len(), |expr| expr.span().end);
        if self.match_kind(&TokenKind::Semicolon) {
            end = self.tokens[self.cursor - 1].span.end;
        }
        Ok(Stmt::Throw {
            argument,
            span: Span::new(start, end),
        })
    }

    pub(super) fn debugger_statement(&mut self) -> Stmt {
        let span_start = self.bump().start;
        self.match_kind(&TokenKind::Semicolon);
        let end = self.tokens[self.cursor.saturating_sub(1)].span.end;
        Stmt::Debugger {
            span: Span::new(span_start, end),
        }
    }

    pub(super) fn break_or_continue_statement(&mut self, kind: TokenKind<'_>) -> Stmt {
        let span_start = self.bump().start;
        let label = self.optional_label_identifier();
        self.match_kind(&TokenKind::Semicolon);
        let end = self.tokens[self.cursor.saturating_sub(1)].span.end;
        let span = Span::new(span_start, end);
        if kind == TokenKind::Break {
            Stmt::Break { label, span }
        } else {
            Stmt::Continue { label, span }
        }
    }

    fn optional_label_identifier(&mut self) -> Option<String> {
        match self.peek() {
            Some(token)
                if matches!(
                    token.kind,
                    TokenKind::Semicolon | TokenKind::RightBrace | TokenKind::Eof
                ) =>
            {
                None
            }
            Some(token) => {
                let TokenKind::Identifier(name) = &token.kind else {
                    return None;
                };
                let prev_end = self.tokens[self.cursor - 1].span.end;
                let next_start = token.span.start;
                let between = &self.source[prev_end..next_start];
                if between.contains('\n')
                    || between.contains('\r')
                    || between.contains('\u{2028}')
                    || between.contains('\u{2029}')
                {
                    return None;
                }
                let name = name.as_ref().to_owned();
                self.cursor += 1;
                Some(name)
            }
            None => None,
        }
    }
}
