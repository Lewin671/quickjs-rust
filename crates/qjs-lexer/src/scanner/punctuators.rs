use crate::BorrowedTokenKind;

use super::Lexer;

impl Lexer<'_> {
    pub(super) fn plus(&mut self) {
        let start = self.cursor;
        self.cursor += 1;
        let kind = match self.peek_byte() {
            Some(b'+') => {
                self.cursor += 1;
                BorrowedTokenKind::PlusPlus
            }
            Some(b'=') => {
                self.cursor += 1;
                BorrowedTokenKind::PlusEqual
            }
            _ => BorrowedTokenKind::Plus,
        };
        self.push(kind, start);
    }

    pub(super) fn minus(&mut self) {
        if self.html_close_comment() {
            return;
        }

        let start = self.cursor;
        self.cursor += 1;
        let kind = match self.peek_byte() {
            Some(b'-') => {
                self.cursor += 1;
                BorrowedTokenKind::MinusMinus
            }
            Some(b'=') => {
                self.cursor += 1;
                BorrowedTokenKind::MinusEqual
            }
            _ => BorrowedTokenKind::Minus,
        };
        self.push(kind, start);
    }

    pub(super) fn star(&mut self) {
        let start = self.cursor;
        self.cursor += 1;
        let kind = match self.peek_byte() {
            Some(b'*') => {
                self.cursor += 1;
                if self.peek_byte() == Some(b'=') {
                    self.cursor += 1;
                    BorrowedTokenKind::StarStarEqual
                } else {
                    BorrowedTokenKind::StarStar
                }
            }
            Some(b'=') => {
                self.cursor += 1;
                BorrowedTokenKind::StarEqual
            }
            _ => BorrowedTokenKind::Star,
        };
        self.push(kind, start);
    }

    pub(super) fn percent(&mut self) {
        let start = self.cursor;
        self.cursor += 1;
        let kind = if self.peek_byte() == Some(b'=') {
            self.cursor += 1;
            BorrowedTokenKind::PercentEqual
        } else {
            BorrowedTokenKind::Percent
        };
        self.push(kind, start);
    }

    pub(super) fn equal(&mut self) {
        let start = self.cursor;
        self.cursor += 1;
        let kind = match self.peek_byte() {
            Some(b'=') => {
                self.cursor += 1;
                if self.peek_byte() == Some(b'=') {
                    self.cursor += 1;
                    BorrowedTokenKind::EqualEqualEqual
                } else {
                    BorrowedTokenKind::EqualEqual
                }
            }
            Some(b'>') => {
                self.cursor += 1;
                BorrowedTokenKind::Arrow
            }
            _ => BorrowedTokenKind::Equal,
        };
        self.push(kind, start);
    }

    pub(super) fn bang(&mut self) {
        let start = self.cursor;
        self.cursor += 1;
        let kind = if self.peek_byte() == Some(b'=') {
            self.cursor += 1;
            if self.peek_byte() == Some(b'=') {
                self.cursor += 1;
                BorrowedTokenKind::BangEqualEqual
            } else {
                BorrowedTokenKind::BangEqual
            }
        } else {
            BorrowedTokenKind::Bang
        };
        self.push(kind, start);
    }

    pub(super) fn less(&mut self) {
        if self.html_open_comment() {
            return;
        }

        let start = self.cursor;
        self.cursor += 1;
        let kind = match self.peek_byte() {
            Some(b'<') => {
                self.cursor += 1;
                if self.peek_byte() == Some(b'=') {
                    self.cursor += 1;
                    BorrowedTokenKind::LessLessEqual
                } else {
                    BorrowedTokenKind::LessLess
                }
            }
            Some(b'=') => {
                self.cursor += 1;
                BorrowedTokenKind::LessEqual
            }
            _ => BorrowedTokenKind::Less,
        };
        self.push(kind, start);
    }

    pub(super) fn greater(&mut self) {
        let start = self.cursor;
        self.cursor += 1;
        let kind = match self.peek_byte() {
            Some(b'>') => {
                self.cursor += 1;
                if self.peek_byte() == Some(b'>') {
                    self.cursor += 1;
                    if self.peek_byte() == Some(b'=') {
                        self.cursor += 1;
                        BorrowedTokenKind::GreaterGreaterGreaterEqual
                    } else {
                        BorrowedTokenKind::GreaterGreaterGreater
                    }
                } else if self.peek_byte() == Some(b'=') {
                    self.cursor += 1;
                    BorrowedTokenKind::GreaterGreaterEqual
                } else {
                    BorrowedTokenKind::GreaterGreater
                }
            }
            Some(b'=') => {
                self.cursor += 1;
                BorrowedTokenKind::GreaterEqual
            }
            _ => BorrowedTokenKind::Greater,
        };
        self.push(kind, start);
    }

    pub(super) fn ampersand(&mut self) {
        let start = self.cursor;
        self.cursor += 1;
        let kind = match self.peek_byte() {
            Some(b'&') => {
                self.cursor += 1;
                if self.peek_byte() == Some(b'=') {
                    self.cursor += 1;
                    BorrowedTokenKind::AmpersandAmpersandEqual
                } else {
                    BorrowedTokenKind::AmpersandAmpersand
                }
            }
            Some(b'=') => {
                self.cursor += 1;
                BorrowedTokenKind::AmpersandEqual
            }
            _ => BorrowedTokenKind::Ampersand,
        };
        self.push(kind, start);
    }

    pub(super) fn pipe(&mut self) {
        let start = self.cursor;
        self.cursor += 1;
        let kind = match self.peek_byte() {
            Some(b'|') => {
                self.cursor += 1;
                if self.peek_byte() == Some(b'=') {
                    self.cursor += 1;
                    BorrowedTokenKind::PipePipeEqual
                } else {
                    BorrowedTokenKind::PipePipe
                }
            }
            Some(b'=') => {
                self.cursor += 1;
                BorrowedTokenKind::PipeEqual
            }
            _ => BorrowedTokenKind::Pipe,
        };
        self.push(kind, start);
    }

    pub(super) fn caret(&mut self) {
        let start = self.cursor;
        self.cursor += 1;
        let kind = if self.peek_byte() == Some(b'=') {
            self.cursor += 1;
            BorrowedTokenKind::CaretEqual
        } else {
            BorrowedTokenKind::Caret
        };
        self.push(kind, start);
    }

    pub(super) fn dot(&mut self) {
        let start = self.cursor;
        self.cursor += 1;
        let kind = if self.peek_byte() == Some(b'.') && self.peek_byte_nth(1) == Some(b'.') {
            self.cursor += 2;
            BorrowedTokenKind::DotDotDot
        } else {
            BorrowedTokenKind::Dot
        };
        self.push(kind, start);
    }

    pub(super) fn question(&mut self) {
        let start = self.cursor;
        self.cursor += 1;
        let kind = match self.peek_byte() {
            Some(b'?') => {
                self.cursor += 1;
                if self.peek_byte() == Some(b'=') {
                    self.cursor += 1;
                    BorrowedTokenKind::QuestionQuestionEqual
                } else {
                    BorrowedTokenKind::QuestionQuestion
                }
            }
            // `?.` is the optional-chaining punctuator only when not followed by
            // a decimal digit, so `x ?.3 : y` lexes as `?` `.3` (a ternary with
            // a fractional number) rather than an optional chain.
            Some(b'.') if !matches!(self.peek_byte_nth(1), Some(b'0'..=b'9')) => {
                self.cursor += 1;
                BorrowedTokenKind::QuestionDot
            }
            _ => BorrowedTokenKind::Question,
        };
        self.push(kind, start);
    }
}
