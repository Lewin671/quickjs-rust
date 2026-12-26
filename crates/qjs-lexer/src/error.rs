use qjs_ast::Span;

/// A lexer error.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LexError {
    /// Human-readable message.
    pub message: String,
    /// Source span.
    pub span: Span,
}

impl LexError {
    #[cold]
    #[inline(never)]
    pub(crate) fn new(message: &'static str, span: Span) -> Self {
        Self {
            message: message.to_owned(),
            span,
        }
    }

    #[cold]
    #[inline(never)]
    pub(crate) fn unsupported_char(ch: char, span: Span) -> Self {
        let mut message = String::with_capacity(28);
        message.push_str("unsupported character `");
        message.push(ch);
        message.push('`');
        Self { message, span }
    }
}
