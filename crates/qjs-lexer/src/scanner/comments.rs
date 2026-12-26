use qjs_ast::Span;

use crate::{BorrowedTokenKind, LexError, RegExpToken};

use super::{
    Lexer,
    char_class::{is_identifier_continue, is_js_whitespace_or_line_terminator},
};

impl Lexer<'_> {
    pub(super) fn hashbang_comment(&mut self) {
        debug_assert_eq!(self.cursor, 0);
        debug_assert_eq!(self.peek(), Some('#'));
        debug_assert_eq!(self.peek_nth(1), Some('!'));

        self.advance();
        self.advance();
        self.skip_line_comment_tail();
    }

    #[inline]
    pub(super) fn html_open_comment(&mut self) -> bool {
        if !self.options.html_comments || !self.source[self.cursor..].starts_with("<!--") {
            return false;
        }
        self.consume_html_open_comment();
        true
    }

    #[cold]
    #[inline(never)]
    fn consume_html_open_comment(&mut self) {
        self.cursor += 4;
        self.skip_line_comment_tail();
    }

    #[inline]
    pub(super) fn html_close_comment(&mut self) -> bool {
        if !self.options.html_comments || !self.source[self.cursor..].starts_with("-->") {
            return false;
        }
        self.try_consume_html_close_comment()
    }

    #[cold]
    #[inline(never)]
    fn try_consume_html_close_comment(&mut self) -> bool {
        if !self.html_close_comment_allowed() {
            return false;
        }
        self.cursor += 3;
        self.skip_line_comment_tail();
        true
    }

    pub(super) fn slash_or_comment(&mut self) -> Result<(), LexError> {
        let start = self.cursor;
        self.cursor += 1;

        match self.peek_byte() {
            Some(b'/') => {
                self.cursor += 1;
                self.skip_line_comment_tail();
                Ok(())
            }
            Some(b'*') => {
                self.cursor += 1;
                self.block_comment(start)
            }
            Some(b'=') => {
                self.cursor += 1;
                self.push(BorrowedTokenKind::SlashEqual, start);
                Ok(())
            }
            _ if self.slash_starts_regexp_literal() => self.regexp_literal(start),
            _ => {
                self.push(BorrowedTokenKind::Slash, start);
                Ok(())
            }
        }
    }

    fn slash_starts_regexp_literal(&self) -> bool {
        let Some(previous) = self.tokens.last() else {
            return true;
        };

        !matches!(
            previous.kind,
            BorrowedTokenKind::Identifier(_)
                | BorrowedTokenKind::PrivateName(_)
                | BorrowedTokenKind::Number(_)
                | BorrowedTokenKind::BigInt(_)
                | BorrowedTokenKind::String(_)
                | BorrowedTokenKind::TemplateNoSubstitution(_)
                | BorrowedTokenKind::TemplateTail(_)
                | BorrowedTokenKind::RegularExpression(_)
                | BorrowedTokenKind::True
                | BorrowedTokenKind::False
                | BorrowedTokenKind::Null
                | BorrowedTokenKind::This
                | BorrowedTokenKind::RightParen
                | BorrowedTokenKind::RightBracket
                | BorrowedTokenKind::RightBrace
        )
    }

    #[inline(never)]
    fn regexp_literal(&mut self, start: usize) -> Result<(), LexError> {
        let mut pattern = String::new();
        let mut escaped = false;
        let mut in_character_class = false;

        while let Some(ch) = self.peek() {
            if is_line_terminator(ch) {
                return Err(LexError::new(
                    "unterminated regular expression literal",
                    Span::new(start, self.cursor),
                ));
            }

            if escaped {
                self.push_source_character(&mut pattern, ch);
                self.advance();
                escaped = false;
                continue;
            }

            match ch {
                '\\' => {
                    pattern.push(ch);
                    self.advance();
                    escaped = true;
                }
                '[' => {
                    pattern.push(ch);
                    self.advance();
                    in_character_class = true;
                }
                ']' => {
                    pattern.push(ch);
                    self.advance();
                    in_character_class = false;
                }
                '/' if !in_character_class => {
                    self.advance();
                    let flags_start = self.cursor;
                    while matches!(self.peek(), Some(ch) if is_identifier_continue(ch)) {
                        self.advance();
                    }
                    let flags = self.source[flags_start..self.cursor].to_owned();
                    self.push(
                        BorrowedTokenKind::RegularExpression(Box::new(RegExpToken {
                            pattern,
                            flags,
                        })),
                        start,
                    );
                    return Ok(());
                }
                _ => {
                    self.push_source_character(&mut pattern, ch);
                    self.advance();
                }
            }
        }

        Err(LexError::new(
            "unterminated regular expression literal",
            Span::new(start, self.cursor),
        ))
    }

    #[inline(never)]
    fn block_comment(&mut self, start: usize) -> Result<(), LexError> {
        let bytes = self.source.as_bytes();
        let mut i = self.cursor;
        while i + 1 < bytes.len() {
            if bytes[i] == b'*' && bytes[i + 1] == b'/' {
                self.cursor = i + 2;
                return Ok(());
            }
            i += 1;
        }
        self.cursor = bytes.len();
        Err(LexError::new(
            "unterminated block comment",
            Span::new(start, self.cursor),
        ))
    }

    fn skip_line_comment_tail(&mut self) {
        let bytes = self.source.as_bytes();
        let mut i = self.cursor;
        while i < bytes.len() {
            let b = bytes[i];
            if b == b'\n' || b == b'\r' {
                break;
            }
            if b >= 0x80 {
                self.cursor = i;
                while let Some(ch) = self.peek() {
                    if is_line_terminator(ch) {
                        return;
                    }
                    self.cursor += ch.len_utf8();
                }
                return;
            }
            i += 1;
        }
        self.cursor = i;
    }

    fn html_close_comment_allowed(&self) -> bool {
        let mut index = self.cursor;
        loop {
            index = self.skip_html_close_prefix_whitespace(index);
            if index == 0 {
                return true;
            }

            let Some(previous) = self.source[..index].chars().next_back() else {
                return true;
            };
            if is_line_terminator(previous) {
                return true;
            }
            if self.source[..index].ends_with("*/")
                && let Some(start) = self.source[..index].rfind("/*")
            {
                if self.source[start..index].chars().any(is_line_terminator) {
                    return true;
                }
                index = start;
                continue;
            }
            return false;
        }
    }

    fn skip_html_close_prefix_whitespace(&self, mut index: usize) -> usize {
        while let Some(ch) = self.source[..index].chars().next_back() {
            if is_line_terminator(ch) || !is_js_whitespace_or_line_terminator(ch) {
                break;
            }
            index -= ch.len_utf8();
        }
        index
    }
}

fn is_line_terminator(ch: char) -> bool {
    matches!(ch, '\n' | '\r' | '\u{2028}' | '\u{2029}')
}
