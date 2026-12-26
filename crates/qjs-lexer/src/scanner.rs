use qjs_ast::Span;
use qjs_unicode::wtf16::{push_js_char, surrogate_escape_code_unit};

use crate::{BorrowedToken, BorrowedTokenKind, LexError, LexOptions};

mod char_class;
mod comments;
mod keywords;
mod literals;
mod punctuators;

use char_class::{
    is_ascii_id_start, is_ascii_ws, is_identifier_start, is_js_whitespace_or_line_terminator,
};

/// Runtime strings use real Rust scalar values except for lone UTF-16
/// surrogates, which occupy this private-use sentinel range. A real scalar in
/// the same range must therefore be expanded to its UTF-16 pair before it
/// enters a string token; otherwise it is indistinguishable from one lone
/// surrogate code unit.
const SURROGATE_ESCAPE_SENTINEL_BASE: u32 = 0xF0000;

pub(in crate::scanner) fn push_js_scalar(result: &mut String, character: char) {
    if (SURROGATE_ESCAPE_SENTINEL_BASE..SURROGATE_ESCAPE_SENTINEL_BASE + 0x800)
        .contains(&(character as u32))
    {
        let mut buffer = [0; 2];
        for code_unit in character.encode_utf16(&mut buffer) {
            push_js_code_unit(result, *code_unit);
        }
    } else {
        // This branch excludes every sentinel, so it cannot append a low
        // surrogate or create a new pair at the existing tail.
        result.push(character);
    }
}

pub(in crate::scanner) fn push_js_code_unit(result: &mut String, code_unit: u16) {
    if (0xD800..=0xDFFF).contains(&code_unit) {
        let character =
            char::from_u32(SURROGATE_ESCAPE_SENTINEL_BASE + u32::from(code_unit) - 0xD800)
                .expect("surrogate sentinel is a valid scalar value");
        push_js_char(result, character);
    } else {
        result.push(char::from_u32(u32::from(code_unit)).expect("BMP code unit is a valid scalar"));
    }
}

pub(crate) struct Lexer<'src> {
    pub(in crate::scanner) source: &'src str,
    pub(in crate::scanner) cursor: usize,
    pub(in crate::scanner) tokens: Vec<BorrowedToken<'src>>,
    pub(in crate::scanner) template_stack: Vec<TemplateState>,
    options: LexOptions,
}

pub(in crate::scanner) struct TemplateState {
    pub(in crate::scanner) brace_depth: usize,
}

impl<'src> Lexer<'src> {
    pub(crate) fn with_options(source: &'src str, options: LexOptions) -> Self {
        Self {
            source,
            cursor: 0,
            tokens: Vec::with_capacity((source.len() / 5).max(16)),
            template_stack: Vec::new(),
            options,
        }
    }

    pub(crate) fn lex(mut self) -> Result<Vec<BorrowedToken<'src>>, LexError> {
        let bytes = self.source.as_bytes();
        while self.cursor < bytes.len() {
            let b = bytes[self.cursor];
            if is_ascii_ws(b) {
                self.cursor += 1;
                while self.cursor < bytes.len() && is_ascii_ws(bytes[self.cursor]) {
                    self.cursor += 1;
                }
                continue;
            }
            if is_ascii_id_start(b) {
                self.identifier_ascii()?;
                continue;
            }
            match b {
                b'0'..=b'9' => self.number()?,
                b'"' | b'\'' => self.string(b)?,
                b'`' => self.template_literal()?,
                b'+' => self.plus(),
                b'-' => self.minus(),
                b'*' => self.star(),
                b'/' => self.slash_or_comment()?,
                b'%' => self.percent(),
                b'=' => self.equal(),
                b'!' => self.bang(),
                b'<' => self.less(),
                b'>' => self.greater(),
                b'&' => self.ampersand(),
                b'|' => self.pipe(),
                b'^' => self.caret(),
                b'~' => self.single_byte(BorrowedTokenKind::Tilde),
                b'\\' if self.peek_byte_nth(1) == Some(b'u') => self.identifier()?,
                b'\\' => self.single_byte(BorrowedTokenKind::Backslash),
                b'(' => self.single_byte(BorrowedTokenKind::LeftParen),
                b')' => self.single_byte(BorrowedTokenKind::RightParen),
                b'{' => self.left_brace(),
                b'}' if self.template_substitution_is_complete() => {
                    self.template_after_substitution()?;
                }
                b'}' => self.right_brace(),
                b'[' => self.single_byte(BorrowedTokenKind::LeftBracket),
                b']' => self.single_byte(BorrowedTokenKind::RightBracket),
                b',' => self.single_byte(BorrowedTokenKind::Comma),
                b'.' if matches!(self.peek_byte_nth(1), Some(b'0'..=b'9')) => {
                    self.number_starting_with_dot()?;
                }
                b'.' => self.dot(),
                b':' => self.single_byte(BorrowedTokenKind::Colon),
                b'?' => self.question(),
                b';' => self.single_byte(BorrowedTokenKind::Semicolon),
                b'#' if self.options.hashbang
                    && self.cursor == 0
                    && self.peek_byte_nth(1) == Some(b'!') =>
                {
                    self.hashbang_comment();
                }
                b'#' => self.private_name()?,
                0x80..=0xFF => self.lex_non_ascii()?,
                _ => {
                    let start = self.cursor;
                    let ch = char::from(b);
                    self.cursor += 1;
                    return Err(LexError::unsupported_char(
                        ch,
                        Span::new(start, self.cursor),
                    ));
                }
            }
        }

        self.push(BorrowedTokenKind::Eof, self.cursor);
        Ok(self.tokens)
    }

    #[cold]
    #[inline(never)]
    fn lex_non_ascii(&mut self) -> Result<(), LexError> {
        let ch = self.peek().expect("non-ascii byte implies char");
        if is_js_whitespace_or_line_terminator(ch) {
            self.cursor += ch.len_utf8();
            Ok(())
        } else if is_identifier_start(ch) {
            self.identifier()
        } else {
            let start = self.cursor;
            self.cursor += ch.len_utf8();
            Err(LexError::unsupported_char(
                ch,
                Span::new(start, self.cursor),
            ))
        }
    }

    #[inline(always)]
    pub(in crate::scanner) fn single_byte(&mut self, kind: BorrowedTokenKind<'src>) {
        let start = self.cursor;
        self.cursor += 1;
        self.push(kind, start);
    }

    #[inline]
    pub(in crate::scanner) fn push(&mut self, kind: BorrowedTokenKind<'src>, start: usize) {
        self.tokens.push(BorrowedToken {
            kind,
            span: Span::new(start, self.cursor),
            had_escape: false,
        });
    }

    #[inline]
    pub(in crate::scanner) fn push_with_escape(
        &mut self,
        kind: BorrowedTokenKind<'src>,
        start: usize,
        had_escape: bool,
    ) {
        self.tokens.push(BorrowedToken {
            kind,
            span: Span::new(start, self.cursor),
            had_escape,
        });
    }

    fn left_brace(&mut self) {
        if let Some(template) = self.template_stack.last_mut() {
            template.brace_depth += 1;
        }
        self.single_byte(BorrowedTokenKind::LeftBrace);
    }

    fn right_brace(&mut self) {
        if let Some(template) = self.template_stack.last_mut() {
            template.brace_depth = template.brace_depth.saturating_sub(1);
        }
        self.single_byte(BorrowedTokenKind::RightBrace);
    }

    fn template_substitution_is_complete(&self) -> bool {
        self.template_stack
            .last()
            .is_some_and(|template| template.brace_depth == 0)
    }

    #[inline(always)]
    pub(in crate::scanner) fn peek_byte(&self) -> Option<u8> {
        self.source.as_bytes().get(self.cursor).copied()
    }

    #[inline(always)]
    pub(in crate::scanner) fn peek_byte_nth(&self, n: usize) -> Option<u8> {
        self.source.as_bytes().get(self.cursor + n).copied()
    }

    pub(in crate::scanner) fn peek(&self) -> Option<char> {
        self.source[self.cursor..].chars().next()
    }

    pub(in crate::scanner) fn peek_nth(&self, n: usize) -> Option<char> {
        self.source[self.cursor..].chars().nth(n)
    }

    pub(in crate::scanner) fn advance(&mut self) -> Option<char> {
        let ch = self.peek()?;
        self.cursor += ch.len_utf8();
        Some(ch)
    }

    pub(in crate::scanner) fn push_source_character(&self, result: &mut String, character: char) {
        if self.options.wtf16_source && surrogate_escape_code_unit(character).is_some() {
            push_js_char(result, character);
        } else {
            push_js_scalar(result, character);
        }
    }

    pub(in crate::scanner) fn push_source_str(&self, result: &mut String, value: &str) {
        for character in value.chars() {
            self.push_source_character(result, character);
        }
    }
}
