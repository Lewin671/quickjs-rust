use std::borrow::Cow;

use qjs_ast::Span;

use crate::{BorrowedTokenKind, LexError, TemplateSegment};

use super::{
    Lexer, TemplateState,
    char_class::{is_ascii_id_cont, is_identifier_continue, is_identifier_start},
    keywords::identifier_or_keyword,
    push_js_code_unit, push_js_scalar, surrogate_escape_code_unit,
};

#[derive(Clone, Copy, PartialEq, Eq)]
enum EscapeMode {
    String,
    Template,
}

#[derive(Clone, Copy)]
enum StringCharacter {
    Scalar(char),
    CodeUnit(u16),
}

impl StringCharacter {
    fn from_code_point(value: u32) -> Option<Self> {
        if (0xD800..=0xDFFF).contains(&value) {
            Some(Self::CodeUnit(value as u16))
        } else {
            char::from_u32(value).map(Self::Scalar)
        }
    }

    fn push_to(self, result: &mut String) {
        match self {
            Self::Scalar(character) => push_js_scalar(result, character),
            Self::CodeUnit(code_unit) => push_js_code_unit(result, code_unit),
        }
    }
}

impl Lexer<'_> {
    fn string_character_from_source(&self, character: char) -> StringCharacter {
        if self.options.wtf16_source
            && let Some(code_unit) = surrogate_escape_code_unit(character)
        {
            StringCharacter::CodeUnit(code_unit)
        } else {
            StringCharacter::Scalar(character)
        }
    }

    #[inline]
    pub(super) fn identifier_ascii(&mut self) -> Result<(), LexError> {
        let start = self.cursor;
        let bytes = self.source.as_bytes();
        let mut i = start + 1;
        while i < bytes.len() && is_ascii_id_cont(bytes[i]) {
            i += 1;
        }
        if i < bytes.len() && (bytes[i] == b'\\' || bytes[i] >= 0x80) {
            return self.identifier_slow(start);
        }
        self.cursor = i;
        let kind = identifier_or_keyword(&self.source[start..i]);
        self.push(kind, start);
        Ok(())
    }

    #[cold]
    #[inline(never)]
    fn identifier_slow(&mut self, start: usize) -> Result<(), LexError> {
        self.cursor = start;
        self.identifier()
    }

    pub(super) fn identifier(&mut self) -> Result<(), LexError> {
        let start = self.cursor;
        let (name, had_escape) = self.identifier_name_from(start)?;

        let kind = match name {
            Some(value) => BorrowedTokenKind::Identifier(Cow::Owned(value)),
            None => identifier_or_keyword(&self.source[start..self.cursor]),
        };
        self.push_with_escape(kind, start, had_escape);
        Ok(())
    }

    /// Scans an `IdentifierName` from `start`, returning a decoded value only
    /// if the source used Unicode escapes. When no escapes are present, callers
    /// can borrow `source[start..cursor]` to preserve the fast path and keyword
    /// classification.
    fn identifier_name_from(&mut self, start: usize) -> Result<(Option<String>, bool), LexError> {
        let mut had_escape = false;
        let mut decoded: Option<String> = None;
        let mut first = true;

        loop {
            match self.peek() {
                Some('\\') if self.peek_nth(1) == Some('u') => {
                    had_escape = true;
                    let buffer =
                        decoded.get_or_insert_with(|| self.source[start..self.cursor].to_owned());
                    let escape_start = self.cursor;
                    self.advance(); // backslash
                    self.advance(); // `u`
                    let code_point = self.identifier_unicode_escape(escape_start)?;
                    let valid = if first {
                        is_identifier_start(code_point)
                    } else {
                        is_identifier_continue(code_point)
                    };
                    if !valid {
                        return Err(LexError::new(
                            "escaped code point is not a valid identifier character",
                            Span::new(escape_start, self.cursor),
                        ));
                    }
                    buffer.push(code_point);
                }
                Some(ch)
                    if (first && is_identifier_start(ch))
                        || (!first && is_identifier_continue(ch)) =>
                {
                    if let Some(buffer) = decoded.as_mut() {
                        buffer.push(ch);
                    }
                    self.advance();
                }
                _ => break,
            }
            first = false;
        }

        Ok((decoded, had_escape))
    }

    /// Decodes the `UnicodeEscapeSequence` body of an identifier escape. The
    /// leading `\u` has already been consumed. Unlike string-literal escapes,
    /// a lone surrogate is invalid here (it cannot name an identifier
    /// character), so this rejects `D800..=DFFF` rather than producing the
    /// surrogate sentinel.
    #[cold]
    #[inline(never)]
    fn identifier_unicode_escape(&mut self, escape_start: usize) -> Result<char, LexError> {
        let value = if self.peek() == Some('{') {
            self.advance();
            let digits_start = self.cursor;
            while matches!(self.peek(), Some(ch) if ch.is_ascii_hexdigit()) {
                self.advance();
            }
            if self.cursor == digits_start || self.peek() != Some('}') {
                return Err(self.invalid_identifier_escape(escape_start));
            }
            let value = u32::from_str_radix(&self.source[digits_start..self.cursor], 16)
                .map_err(|_| self.invalid_identifier_escape(escape_start))?;
            self.advance(); // `}`
            value
        } else {
            let digits_start = self.cursor;
            for _ in 0..4 {
                if !matches!(self.peek(), Some(ch) if ch.is_ascii_hexdigit()) {
                    return Err(self.invalid_identifier_escape(escape_start));
                }
                self.advance();
            }
            u32::from_str_radix(&self.source[digits_start..self.cursor], 16)
                .map_err(|_| self.invalid_identifier_escape(escape_start))?
        };
        char::from_u32(value).ok_or_else(|| self.invalid_identifier_escape(escape_start))
    }

    #[cold]
    #[inline(never)]
    fn invalid_identifier_escape(&self, escape_start: usize) -> LexError {
        LexError::new(
            "invalid Unicode escape sequence in identifier",
            Span::new(escape_start, self.cursor),
        )
    }

    pub(super) fn private_name(&mut self) -> Result<(), LexError> {
        let start = self.cursor;
        // Consume the leading `#`.
        self.cursor += 1;
        let name_start = self.cursor;
        let bytes = self.source.as_bytes();
        if let Some(&b) = bytes.get(name_start)
            && super::char_class::is_ascii_id_start(b)
        {
            let mut i = name_start + 1;
            while i < bytes.len() && is_ascii_id_cont(bytes[i]) {
                i += 1;
            }
            if i == bytes.len() || (bytes[i] != b'\\' && bytes[i] < 0x80) {
                self.cursor = i;
                self.push(
                    BorrowedTokenKind::PrivateName(Cow::Borrowed(&self.source[name_start..i])),
                    start,
                );
                return Ok(());
            }
        }
        let starts_private_name = matches!(self.peek(), Some(ch) if is_identifier_start(ch))
            || (self.peek() == Some('\\') && self.peek_nth(1) == Some('u'));
        if !starts_private_name {
            return Err(LexError::new(
                "`#` must be followed by a private name identifier",
                Span::new(start, self.cursor),
            ));
        }
        let (decoded, had_escape) = self.identifier_name_from(name_start)?;
        let name = match decoded {
            Some(value) => Cow::Owned(value),
            None => Cow::Borrowed(&self.source[name_start..self.cursor]),
        };
        self.push_with_escape(BorrowedTokenKind::PrivateName(name), start, had_escape);
        Ok(())
    }

    pub(super) fn number(&mut self) -> Result<(), LexError> {
        let start = self.cursor;
        let bytes = self.source.as_bytes();
        let first = bytes[start];
        // Fast path for plain ASCII decimal integer literals (e.g. `0`, `1`, `42`)
        // with no leading-zero multi-digit form, separator, dot, exponent, BigInt,
        // or invalid trailing identifier char.
        if first != b'0' {
            let mut i = start + 1;
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
            if i == bytes.len()
                || (bytes[i] < 0x80
                    && !matches!(bytes[i], b'_' | b'.' | b'e' | b'E' | b'n' | b'\\')
                    && !is_ascii_id_cont(bytes[i]))
            {
                self.cursor = i;
                self.push(BorrowedTokenKind::Number(&self.source[start..i]), start);
                return Ok(());
            }
        } else {
            let i = start + 1;
            if i == bytes.len()
                || (bytes[i] < 0x80
                    && !matches!(bytes[i], b'_' | b'.' | b'\\')
                    && !is_ascii_id_cont(bytes[i]))
            {
                self.cursor = i;
                self.push(BorrowedTokenKind::Number(&self.source[start..i]), start);
                return Ok(());
            }
        }
        self.number_slow(start)
    }

    #[inline(never)]
    fn number_slow(&mut self, start: usize) -> Result<(), LexError> {
        if self.peek_byte() == Some(b'0') {
            if let Some(radix) = self.prefixed_number_radix() {
                self.cursor += 2;
                let digits_start = self.cursor;
                while matches!(self.peek(), Some(ch) if is_digit_for_radix(ch, radix) || ch == '_')
                {
                    self.advance();
                }
                let digits = &self.source[digits_start..self.cursor];
                if digits.is_empty() {
                    return Err(LexError::new(
                        "expected digits after numeric literal prefix",
                        Span::new(start, self.cursor),
                    ));
                }
                validate_numeric_separators(digits, start + 2, radix)?;
                if self.peek_byte() == Some(b'n') {
                    self.cursor += 1;
                    self.push(
                        BorrowedTokenKind::BigInt(&self.source[start..self.cursor - 1]),
                        start,
                    );
                    return Ok(());
                }
                if matches!(self.peek(), Some(ch) if is_identifier_continue(ch)) {
                    return Err(LexError::new(
                        "invalid digit in numeric literal",
                        Span::new(start, self.cursor + self.peek().map_or(0, char::len_utf8)),
                    ));
                }
                self.push(
                    BorrowedTokenKind::Number(&self.source[start..self.cursor]),
                    start,
                );
                return Ok(());
            }
        }

        while matches!(self.peek_byte(), Some(b'0'..=b'9' | b'_')) {
            self.cursor += 1;
        }
        if self.peek_byte() == Some(b'n') {
            let digits = &self.source[start..self.cursor];
            validate_decimal_bigint_literal(digits, start)?;
            self.cursor += 1;
            self.push(BorrowedTokenKind::BigInt(digits), start);
            return Ok(());
        }
        validate_decimal_number_integer_part(&self.source[start..self.cursor], start)?;
        if self.peek_byte() == Some(b'.') {
            self.cursor += 1;
            let fraction_start = self.cursor;
            while matches!(self.peek_byte(), Some(b'0'..=b'9' | b'_')) {
                self.cursor += 1;
            }
            let fraction = &self.source[fraction_start..self.cursor];
            if !fraction.is_empty() {
                validate_numeric_separators(fraction, fraction_start, 10)?;
            }
        }
        self.exponent_part(start)?;
        self.reject_identifier_continue_after_number(start)?;
        self.push(
            BorrowedTokenKind::Number(&self.source[start..self.cursor]),
            start,
        );
        Ok(())
    }

    pub(super) fn number_starting_with_dot(&mut self) -> Result<(), LexError> {
        let start = self.cursor;
        self.cursor += 1;
        let digits_start = self.cursor;
        while matches!(self.peek_byte(), Some(b'0'..=b'9' | b'_')) {
            self.cursor += 1;
        }
        validate_numeric_separators(&self.source[digits_start..self.cursor], digits_start, 10)?;
        self.exponent_part(start)?;
        self.reject_identifier_continue_after_number(start)?;
        self.push(
            BorrowedTokenKind::Number(&self.source[start..self.cursor]),
            start,
        );
        Ok(())
    }

    fn prefixed_number_radix(&self) -> Option<u32> {
        match (self.peek(), self.peek_nth(1)) {
            (Some('0'), Some('x' | 'X')) => Some(16),
            (Some('0'), Some('b' | 'B')) => Some(2),
            (Some('0'), Some('o' | 'O')) => Some(8),
            _ => None,
        }
    }

    fn exponent_part(&mut self, start: usize) -> Result<(), LexError> {
        if !matches!(self.peek(), Some('e' | 'E')) {
            return Ok(());
        }
        self.advance();
        if matches!(self.peek(), Some('+' | '-')) {
            self.advance();
        }
        let digits_start = self.cursor;
        while matches!(self.peek(), Some(ch) if ch.is_ascii_digit() || ch == '_') {
            self.advance();
        }
        if self.cursor == digits_start {
            return Err(LexError::new(
                "expected digits in numeric literal exponent",
                Span::new(start, self.cursor),
            ));
        }
        validate_numeric_separators(&self.source[digits_start..self.cursor], digits_start, 10)?;
        Ok(())
    }

    fn reject_identifier_continue_after_number(&self, start: usize) -> Result<(), LexError> {
        if matches!(self.peek(), Some(ch) if is_identifier_continue(ch))
            || (self.peek() == Some('\\') && self.peek_nth(1) == Some('u'))
        {
            return Err(LexError::new(
                "invalid identifier after numeric literal",
                Span::new(start, self.cursor + self.peek().map_or(0, char::len_utf8)),
            ));
        }
        Ok(())
    }

    pub(super) fn string(&mut self, quote: u8) -> Result<(), LexError> {
        let start = self.cursor;
        let bytes = self.source.as_bytes();
        let mut i = start + 1;
        // Fast path: plain ASCII string literal with no escapes or line breaks
        // slices straight into `source` with zero allocation.
        while i < bytes.len() {
            let b = bytes[i];
            if b == quote {
                self.cursor = i + 1;
                self.push(
                    BorrowedTokenKind::String(Cow::Borrowed(&self.source[start + 1..i])),
                    start,
                );
                return Ok(());
            }
            if b == b'\\' || b == b'\n' || b == b'\r' || b >= 0x80 {
                return self.string_slow(start, i, quote);
            }
            i += 1;
        }
        self.cursor = bytes.len();
        Err(LexError::new(
            "unterminated string literal",
            Span::new(start, self.cursor),
        ))
    }

    #[inline(never)]
    fn string_slow(&mut self, start: usize, resume: usize, quote_byte: u8) -> Result<(), LexError> {
        let quote = char::from(quote_byte);
        let mut value = String::from(&self.source[start + 1..resume]);
        self.cursor = resume;
        while let Some(ch) = self.peek() {
            if ch == quote {
                self.cursor += 1;
                self.push(BorrowedTokenKind::String(Cow::Owned(value)), start);
                return Ok(());
            }
            if ch == '\\' {
                if let Some(escaped) = self.scan_escape_sequence(start, EscapeMode::String)? {
                    escaped.push_to(&mut value);
                }
                continue;
            }
            if matches!(ch, '\n' | '\r') {
                return Err(LexError::new(
                    "unterminated string literal",
                    Span::new(start, self.cursor),
                ));
            }
            self.push_source_character(&mut value, ch);
            self.advance();
        }

        Err(LexError::new(
            "unterminated string literal",
            Span::new(start, self.cursor),
        ))
    }

    pub(super) fn template_literal(&mut self) -> Result<(), LexError> {
        self.scan_template_segment(true)
    }

    pub(super) fn template_after_substitution(&mut self) -> Result<(), LexError> {
        self.scan_template_segment(false)
    }

    #[inline(never)]
    fn scan_template_segment(&mut self, is_head: bool) -> Result<(), LexError> {
        let start = self.cursor;
        self.advance();
        let mut value = Some(String::new());
        let mut raw = String::new();
        while let Some(ch) = self.peek() {
            if ch == '`' {
                self.advance();
                let segment = Box::new(TemplateSegment { cooked: value, raw });
                let kind = if is_head {
                    BorrowedTokenKind::TemplateNoSubstitution(segment)
                } else {
                    self.template_stack.pop();
                    BorrowedTokenKind::TemplateTail(segment)
                };
                self.push(kind, start);
                return Ok(());
            }
            if ch == '$' && self.peek_nth(1) == Some('{') {
                self.advance();
                self.advance();
                let segment = Box::new(TemplateSegment { cooked: value, raw });
                let kind = if is_head {
                    self.template_stack.push(TemplateState { brace_depth: 0 });
                    BorrowedTokenKind::TemplateHead(segment)
                } else {
                    BorrowedTokenKind::TemplateMiddle(segment)
                };
                self.push(kind, start);
                return Ok(());
            }
            if ch == '\\' {
                if self.template_line_continuation(&mut raw) {
                    continue;
                }
                let escape_start = self.cursor;
                match self.scan_escape_sequence(start, EscapeMode::Template)? {
                    Some(escaped) => {
                        if let Some(value) = &mut value {
                            escaped.push_to(value);
                        }
                    }
                    None => value = None,
                }
                self.push_source_str(&mut raw, &self.source[escape_start..self.cursor]);
                continue;
            }
            if Self::is_line_terminator(ch) {
                self.template_line_terminator(&mut value, &mut raw);
                continue;
            }
            self.push_source_character(&mut raw, ch);
            if let Some(value) = &mut value {
                self.push_source_character(value, ch);
            }
            self.advance();
        }

        Err(LexError::new(
            "unterminated template literal",
            Span::new(start, self.cursor),
        ))
    }

    fn template_line_continuation(&mut self, raw: &mut String) -> bool {
        if self.peek() != Some('\\')
            || !matches!(self.peek_nth(1), Some(ch) if Self::is_line_terminator(ch))
        {
            return false;
        }
        self.advance();
        raw.push('\\');
        self.template_raw_line_terminator(raw);
        true
    }

    fn template_line_terminator(&mut self, cooked: &mut Option<String>, raw: &mut String) {
        let terminator = self.template_raw_line_terminator(raw);
        if let Some(cooked) = cooked {
            cooked.push(terminator);
        }
    }

    fn template_raw_line_terminator(&mut self, raw: &mut String) -> char {
        match self.advance().expect("line terminator should be present") {
            '\r' => {
                if self.peek() == Some('\n') {
                    self.advance();
                }
                raw.push('\n');
                '\n'
            }
            ch => {
                raw.push(ch);
                ch
            }
        }
    }

    fn is_line_terminator(ch: char) -> bool {
        matches!(ch, '\n' | '\r' | '\u{2028}' | '\u{2029}')
    }

    fn scan_escape_sequence(
        &mut self,
        literal_start: usize,
        mode: EscapeMode,
    ) -> Result<Option<StringCharacter>, LexError> {
        self.advance();
        let Some(ch) = self.advance() else {
            return Err(LexError::new(
                "unterminated escape sequence",
                Span::new(literal_start, self.cursor),
            ));
        };

        let escaped = match ch {
            '\'' => Some(StringCharacter::Scalar('\'')),
            '"' => Some(StringCharacter::Scalar('"')),
            '`' => Some(StringCharacter::Scalar('`')),
            '\\' => Some(StringCharacter::Scalar('\\')),
            'b' => Some(StringCharacter::Scalar('\u{0008}')),
            'f' => Some(StringCharacter::Scalar('\u{000c}')),
            'n' => Some(StringCharacter::Scalar('\n')),
            'r' => Some(StringCharacter::Scalar('\r')),
            't' => Some(StringCharacter::Scalar('\t')),
            'v' => Some(StringCharacter::Scalar('\u{000b}')),
            '0' if !matches!(self.peek(), Some(next) if next.is_ascii_digit()) => {
                Some(StringCharacter::Scalar('\0'))
            }
            '0'..='7' => {
                let value = self.scan_legacy_octal_value(ch);
                match mode {
                    EscapeMode::String => {
                        let ch = char::from_u32(value).ok_or_else(|| {
                            LexError::new(
                                "invalid legacy octal escape sequence",
                                Span::new(literal_start, self.cursor),
                            )
                        })?;
                        Some(StringCharacter::Scalar(ch))
                    }
                    EscapeMode::Template => None,
                }
            }
            // `\8` / `\9` (NonOctalDecimalEscapeSequence) cook to the literal
            // digit in sloppy string literals (strict mode rejects them in the
            // parser via `has_legacy_octal_escape`), and are invalid in templates.
            '8' | '9' => (mode == EscapeMode::String).then_some(StringCharacter::Scalar(ch)),
            'x' => self.scan_fixed_hex_escape(literal_start, 2, mode)?,
            'u' => self.scan_unicode_escape(literal_start, mode)?,
            '\n' | '\u{2028}' | '\u{2029}' => None,
            '\r' => {
                if self.peek() == Some('\n') {
                    self.advance();
                }
                None
            }
            other => Some(self.string_character_from_source(other)),
        };
        Ok(escaped)
    }

    fn scan_legacy_octal_value(&mut self, first_digit: char) -> u32 {
        let max_digits = if matches!(first_digit, '0'..='3') {
            3
        } else {
            2
        };
        let mut value = (first_digit as u32) - ('0' as u32);
        let mut digits = 1;
        while digits < max_digits {
            let Some(next) = self.peek() else {
                break;
            };
            if !matches!(next, '0'..='7') {
                break;
            }
            self.advance();
            value = value * 8 + ((next as u32) - ('0' as u32));
            digits += 1;
        }
        value
    }

    fn scan_unicode_escape(
        &mut self,
        literal_start: usize,
        mode: EscapeMode,
    ) -> Result<Option<StringCharacter>, LexError> {
        if self.peek() == Some('{') {
            self.advance();
            let digits_start = self.cursor;
            while matches!(self.peek(), Some(ch) if ch.is_ascii_hexdigit()) {
                self.advance();
            }
            match mode {
                EscapeMode::String => {
                    if self.cursor == digits_start || self.peek() != Some('}') {
                        return Err(LexError::new(
                            "invalid unicode escape sequence",
                            Span::new(literal_start, self.cursor),
                        ));
                    }
                    let value = u32::from_str_radix(&self.source[digits_start..self.cursor], 16)
                        .map_err(|_| {
                            LexError::new(
                                "invalid unicode escape sequence",
                                Span::new(literal_start, self.cursor),
                            )
                        })?;
                    self.advance();
                    return StringCharacter::from_code_point(value)
                        .map(Some)
                        .ok_or_else(|| {
                            LexError::new(
                                "invalid unicode escape sequence",
                                Span::new(literal_start, self.cursor),
                            )
                        });
                }
                EscapeMode::Template => {
                    if self.peek() == Some('}') {
                        let value =
                            u32::from_str_radix(&self.source[digits_start..self.cursor], 16).ok();
                        self.advance();
                        return Ok(value.and_then(StringCharacter::from_code_point));
                    }
                    if matches!(self.peek(), Some(ch) if !Self::template_escape_boundary(ch)) {
                        self.advance();
                    }
                    return Ok(None);
                }
            }
        }

        self.scan_fixed_hex_escape(literal_start, 4, mode)
    }

    fn scan_fixed_hex_escape(
        &mut self,
        literal_start: usize,
        digits: usize,
        mode: EscapeMode,
    ) -> Result<Option<StringCharacter>, LexError> {
        let digits_start = self.cursor;
        for _ in 0..digits {
            match self.peek() {
                Some(ch) if ch.is_ascii_hexdigit() => {
                    self.advance();
                }
                other => match mode {
                    EscapeMode::String => {
                        return Err(LexError::new(
                            "invalid escape sequence",
                            Span::new(literal_start, self.cursor),
                        ));
                    }
                    EscapeMode::Template => {
                        if matches!(other, Some(ch) if !Self::template_escape_boundary(ch)) {
                            self.advance();
                        }
                        return Ok(None);
                    }
                },
            }
        }
        let parsed = u32::from_str_radix(&self.source[digits_start..self.cursor], 16)
            .ok()
            .and_then(StringCharacter::from_code_point);
        match (mode, parsed) {
            (_, Some(ch)) => Ok(Some(ch)),
            (EscapeMode::Template, None) => Ok(None),
            (EscapeMode::String, None) => Err(LexError::new(
                "invalid escape sequence",
                Span::new(literal_start, self.cursor),
            )),
        }
    }

    fn template_escape_boundary(ch: char) -> bool {
        matches!(ch, '`' | '$' | '\n' | '\r' | '\u{2028}' | '\u{2029}')
    }
}

fn validate_decimal_bigint_literal(digits: &str, start: usize) -> Result<(), LexError> {
    validate_numeric_separators(digits, start, 10)?;
    if digits.len() > 1 && digits.starts_with('0') {
        return Err(LexError::new(
            "invalid BigInt literal with leading zero",
            Span::new(start, start + digits.len()),
        ));
    }
    Ok(())
}

fn validate_decimal_number_integer_part(digits: &str, start: usize) -> Result<(), LexError> {
    validate_numeric_separators(digits, start, 10)?;
    if digits.len() > 1
        && digits.starts_with('0')
        && let Some(offset) = digits.find('_')
    {
        return Err(invalid_numeric_separator(start + offset));
    }
    Ok(())
}

fn validate_numeric_separators(digits: &str, start: usize, radix: u32) -> Result<(), LexError> {
    let mut previous_separator = false;
    for (offset, ch) in digits.char_indices() {
        if ch == '_' {
            if offset == 0 || previous_separator {
                return Err(invalid_numeric_separator(start + offset));
            }
            previous_separator = true;
            continue;
        }
        if !is_digit_for_radix(ch, radix) {
            return Err(LexError::new(
                "invalid digit in numeric literal",
                Span::new(start + offset, start + offset + ch.len_utf8()),
            ));
        }
        previous_separator = false;
    }
    if previous_separator {
        return Err(invalid_numeric_separator(start + digits.len() - 1));
    }
    Ok(())
}

#[cold]
#[inline(never)]
fn invalid_numeric_separator(position: usize) -> LexError {
    LexError::new(
        "invalid numeric separator",
        Span::new(position, position + 1),
    )
}

fn is_digit_for_radix(ch: char, radix: u32) -> bool {
    ch.is_digit(radix)
}
