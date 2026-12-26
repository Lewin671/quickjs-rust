use qjs_lexer::{Token, TokenKind};

use crate::{ParseError, Parser};

#[inline(never)]
fn current_stack_addr() -> usize {
    let marker = 0u8;
    std::hint::black_box(std::ptr::from_ref(&marker) as usize)
}

impl Parser {
    pub(crate) fn new(tokens: Vec<Token>, source: String, source_is_wtf16: bool) -> Self {
        let closers = matching_closers(&tokens);
        let bracket_depths = bracket_depths(&tokens);
        Self {
            source,
            source_is_wtf16,
            tokens,
            closers,
            cursor: 0,
            local_stack_anchor: current_stack_addr(),
            external_stack_window: None,
            depth: 0,
            depth_exceeded: false,
            goal: crate::Goal::Script,
            strict: false,
            allow_in: true,
            no_in_depth: 0,
            bracket_depths,
            in_method: false,
            in_derived_constructor: false,
            in_field_initializer: false,
            in_function: false,
            allow_return: false,
            in_static_block: false,
            in_generator: false,
            in_generator_params: false,
            in_async: false,
            in_async_params: false,
            private_scopes: Vec::new(),
            next_private_scope_id: 0,
            pending_private_refs: Vec::new(),
        }
    }

    pub(crate) fn with_stack_window(mut self, window: Option<crate::StackWindow>) -> Self {
        self.external_stack_window = window;
        self
    }

    /// Whether `in` is a relational operator at the cursor (`no_in_depth`).
    pub(crate) fn in_allowed(&self) -> bool {
        self.allow_in
            || self
                .bracket_depths
                .get(self.cursor)
                .is_some_and(|&depth| depth > self.no_in_depth)
    }

    pub(crate) fn bracket_depth(&self) -> u32 {
        self.bracket_depths.get(self.cursor).copied().unwrap_or(0)
    }

    pub(crate) fn at(&self, kind: &TokenKind) -> bool {
        // Every precedence level asks this about each of its operators for
        // every operand, and nearly every answer is no: comparing the variant
        // first answers those without the out-of-line derived comparison.
        self.peek().is_some_and(|token| {
            std::mem::discriminant(&token.kind) == std::mem::discriminant(kind)
                && token.kind == *kind
        })
    }

    pub(crate) fn match_kind(&mut self, kind: &TokenKind) -> bool {
        if self.at(kind) {
            self.cursor += 1;
            return true;
        }
        false
    }

    pub(crate) fn match_contextual_keyword(&mut self, keyword: &str) -> bool {
        // A contextual keyword written with a Unicode escape (e.g. `\u{6f}f`)
        // does not play its syntactic role: per ECMA-262 a keyword's meaning
        // requires its literal spelling, so an escaped spelling stays a plain
        // identifier here.
        if matches!(
            self.peek(),
            Some(Token { kind: TokenKind::Identifier(name), had_escape: false, .. }) if name == keyword
        ) {
            self.cursor += 1;
            return true;
        }
        false
    }

    pub(crate) fn expect(&mut self, kind: &TokenKind) -> Result<(), ParseError> {
        if self.match_kind(kind) {
            Ok(())
        } else {
            Err(self.expected_token_error(kind))
        }
    }

    #[cold]
    #[inline(never)]
    fn expected_token_error(&self, kind: &TokenKind) -> ParseError {
        let token = self.peek().expect("parser should always have eof token");
        ParseError::concat_parts(&["expected `", kind.label(), "`"], token.span)
    }

    pub(crate) fn peek(&self) -> Option<&Token> {
        self.tokens.get(self.cursor)
    }

    pub(crate) fn peek_nth(&self, offset: usize) -> Option<&Token> {
        self.tokens.get(self.cursor + offset)
    }

    /// Advances past the current token without cloning it, returning its span.
    #[inline]
    pub(crate) fn bump(&mut self) -> qjs_ast::Span {
        let span = self
            .peek()
            .expect("parser should always have eof token")
            .span;
        self.cursor += 1;
        span
    }

    /// Advances past the current token and returns a reference to it without cloning.
    #[inline]
    pub(crate) fn advance_ref(&mut self) -> &Token {
        let index = self.cursor;
        self.cursor += 1;
        self.tokens
            .get(index)
            .expect("parser should always have eof token")
    }

    #[cold]
    #[inline(never)]
    fn check_depth_slow(&mut self) -> Result<(), ParseError> {
        if self.depth >= crate::MAX_PARSE_DEPTH
            || (self.depth >= 64
                && self.local_stack_anchor.abs_diff(current_stack_addr())
                    >= crate::MAX_PARSER_STACK_BYTES)
        {
            self.depth_exceeded = true;
            let span = self
                .peek()
                .map_or_else(|| qjs_ast::Span::new(0, 0), |token| token.span);
            return Err(ParseError::new(
                "maximum parser nesting depth exceeded",
                span,
            ));
        }
        if let Some(window) = self.external_stack_window
            && window.anchor.abs_diff(current_stack_addr()) >= window.max_bytes
        {
            self.depth_exceeded = true;
            let span = self
                .peek()
                .map_or_else(|| qjs_ast::Span::new(0, 0), |token| token.span);
            return Err(ParseError::new(crate::STACK_OVERFLOW_PARSE_MESSAGE, span));
        }
        Ok(())
    }

    #[inline]
    pub(crate) fn with_depth<T>(
        &mut self,
        f: impl FnOnce(&mut Self) -> Result<T, ParseError>,
    ) -> Result<T, ParseError> {
        if self.depth >= crate::MAX_PARSE_DEPTH
            || ((self.depth & 7) == 0 && (self.depth >= 64 || self.external_stack_window.is_some()))
        {
            self.check_depth_slow()?;
        }
        self.depth += 1;
        let result = f(self);
        self.depth -= 1;
        result
    }
}

/// Marks a token that closes nothing, or an opener without a closer.
pub(crate) const NO_CLOSER: u32 = u32::MAX;

/// The index of the token closing each bracket token, found in one pass.
/// The number of brackets (and template substitutions) open at each token;
/// a closing token counts at the depth it returns to.
fn bracket_depths(tokens: &[Token]) -> Vec<u32> {
    let mut depth = 0_u32;
    tokens
        .iter()
        .map(|token| match token.kind {
            TokenKind::LeftParen
            | TokenKind::LeftBracket
            | TokenKind::LeftBrace
            | TokenKind::TemplateHead(_) => {
                depth += 1;
                depth - 1
            }
            TokenKind::RightParen
            | TokenKind::RightBracket
            | TokenKind::RightBrace
            | TokenKind::TemplateTail(_) => {
                depth = depth.saturating_sub(1);
                depth
            }
            _ => depth,
        })
        .collect()
}

fn matching_closers(tokens: &[Token]) -> Vec<u32> {
    let mut closers = vec![NO_CLOSER; tokens.len()];
    let mut open: Vec<usize> = Vec::new();
    for (index, token) in tokens.iter().enumerate() {
        let opener = match token.kind {
            TokenKind::LeftParen | TokenKind::LeftBracket | TokenKind::LeftBrace => {
                open.push(index);
                continue;
            }
            TokenKind::RightParen => TokenKind::LeftParen,
            TokenKind::RightBracket => TokenKind::LeftBracket,
            TokenKind::RightBrace => TokenKind::LeftBrace,
            _ => continue,
        };
        if let Some(&start) = open.last()
            && tokens[start].kind == opener
        {
            open.pop();
            if let Ok(close) = u32::try_from(index) {
                closers[start] = close;
            }
        }
    }
    closers
}
