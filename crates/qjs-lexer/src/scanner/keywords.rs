use std::borrow::Cow;

use crate::BorrowedTokenKind;

pub(super) fn identifier_or_keyword(text: &str) -> BorrowedTokenKind<'_> {
    match text {
        "true" => BorrowedTokenKind::True,
        "false" => BorrowedTokenKind::False,
        "null" => BorrowedTokenKind::Null,
        "this" => BorrowedTokenKind::This,
        "var" => BorrowedTokenKind::Var,
        "let" => BorrowedTokenKind::Let,
        "const" => BorrowedTokenKind::Const,
        "if" => BorrowedTokenKind::If,
        "else" => BorrowedTokenKind::Else,
        "while" => BorrowedTokenKind::While,
        "do" => BorrowedTokenKind::Do,
        "for" => BorrowedTokenKind::For,
        "switch" => BorrowedTokenKind::Switch,
        "case" => BorrowedTokenKind::Case,
        "default" => BorrowedTokenKind::Default,
        "try" => BorrowedTokenKind::Try,
        "catch" => BorrowedTokenKind::Catch,
        "finally" => BorrowedTokenKind::Finally,
        "break" => BorrowedTokenKind::Break,
        "continue" => BorrowedTokenKind::Continue,
        "function" => BorrowedTokenKind::Function,
        "class" => BorrowedTokenKind::Class,
        "extends" => BorrowedTokenKind::Extends,
        "super" => BorrowedTokenKind::Super,
        "return" => BorrowedTokenKind::Return,
        "throw" => BorrowedTokenKind::Throw,
        "debugger" => BorrowedTokenKind::Debugger,
        "typeof" => BorrowedTokenKind::Typeof,
        "void" => BorrowedTokenKind::Void,
        "in" => BorrowedTokenKind::In,
        "with" => BorrowedTokenKind::With,
        "delete" => BorrowedTokenKind::Delete,
        "new" => BorrowedTokenKind::New,
        "instanceof" => BorrowedTokenKind::Instanceof,
        _ => BorrowedTokenKind::Identifier(Cow::Borrowed(text)),
    }
}
