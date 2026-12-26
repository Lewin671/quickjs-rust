use std::borrow::Cow;

use qjs_ast::Span;

/// A token with its source span.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Token {
    /// Token kind.
    pub kind: TokenKind,
    /// Source span.
    pub span: Span,
    /// Whether an `IdentifierName` token's spelling contained a
    /// `UnicodeEscapeSequence` (`\uXXXX` or `\u{CodePoint}`). Always `false`
    /// for non-identifier tokens. Per ECMA-262 11.6.2 a reserved word may not
    /// be written with escapes, so the parser uses this flag to refuse to
    /// treat an escaped spelling as a keyword or contextual keyword.
    pub had_escape: bool,
}

/// A borrowed token whose unescaped identifier, number, BigInt, private name,
/// and string payloads slice directly into the input source text without heap
/// allocation.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BorrowedToken<'src> {
    /// Borrowed token kind.
    pub kind: BorrowedTokenKind<'src>,
    /// Source span.
    pub span: Span,
    /// Whether an `IdentifierName` token's spelling contained a
    /// `UnicodeEscapeSequence`.
    pub had_escape: bool,
}

macro_rules! define_token_kinds {
    ($( $(#[$meta:meta])* $unit:ident => $label:literal ),* $(,)?) => {
        /// Token categories recognized by the lexer.
        #[derive(Clone, Debug, Eq, PartialEq)]
        pub enum TokenKind {
            /// Identifier text.
            Identifier(String),
            /// A private name token (`#x`); holds the name without the leading `#`.
            PrivateName(String),
            /// Number literal text.
            Number(String),
            /// BigInt literal text without the trailing `n`.
            BigInt(String),
            /// String literal value.
            String(String),
            /// Template literal without substitutions.
            TemplateNoSubstitution(Box<TemplateSegment>),
            /// Template literal head before the first substitution.
            TemplateHead(Box<TemplateSegment>),
            /// Template literal middle segment between substitutions.
            TemplateMiddle(Box<TemplateSegment>),
            /// Template literal tail after the last substitution.
            TemplateTail(Box<TemplateSegment>),
            /// Regular expression literal raw pattern and flags.
            RegularExpression(Box<RegExpToken>),
            $( $(#[$meta])* $unit, )*
        }

        /// Zero-copy token categories produced by [`crate::lex_borrowed_with_options`].
        #[derive(Clone, Debug, Eq, PartialEq)]
        pub enum BorrowedTokenKind<'src> {
            /// Identifier text (borrowed from source unless Unicode-escaped).
            Identifier(Cow<'src, str>),
            /// A private name token (`#x`); holds the name without the leading `#`.
            PrivateName(Cow<'src, str>),
            /// Number literal text sliced directly from source.
            Number(&'src str),
            /// BigInt literal text without the trailing `n`, sliced directly from source.
            BigInt(&'src str),
            /// String literal value (borrowed from source when plain unescaped ASCII).
            String(Cow<'src, str>),
            /// Template literal without substitutions.
            TemplateNoSubstitution(Box<TemplateSegment>),
            /// Template literal head before the first substitution.
            TemplateHead(Box<TemplateSegment>),
            /// Template literal middle segment between substitutions.
            TemplateMiddle(Box<TemplateSegment>),
            /// Template literal tail after the last substitution.
            TemplateTail(Box<TemplateSegment>),
            /// Regular expression literal raw pattern and flags.
            RegularExpression(Box<RegExpToken>),
            $( $(#[$meta])* $unit, )*
        }

        impl TokenKind {
            /// Human-readable static label for parser diagnostics without pulling in
            /// `fmt::Debug` implementations for `TokenKind` and its owned payloads.
            pub fn label(&self) -> &'static str {
                match self {
                    Self::Identifier(_) => "identifier",
                    Self::PrivateName(_) => "private name",
                    Self::Number(_) => "number",
                    Self::BigInt(_) => "BigInt",
                    Self::String(_) => "string",
                    Self::TemplateNoSubstitution(_)
                    | Self::TemplateHead(_)
                    | Self::TemplateMiddle(_)
                    | Self::TemplateTail(_) => "template literal",
                    Self::RegularExpression(_) => "regular expression",
                    $( Self::$unit => $label, )*
                }
            }
        }

        impl BorrowedTokenKind<'_> {
            /// Human-readable static label for parser diagnostics without pulling in
            /// `fmt::Debug`.
            pub fn label(&self) -> &'static str {
                match self {
                    Self::Identifier(_) => "identifier",
                    Self::PrivateName(_) => "private name",
                    Self::Number(_) => "number",
                    Self::BigInt(_) => "BigInt",
                    Self::String(_) => "string",
                    Self::TemplateNoSubstitution(_)
                    | Self::TemplateHead(_)
                    | Self::TemplateMiddle(_)
                    | Self::TemplateTail(_) => "template literal",
                    Self::RegularExpression(_) => "regular expression",
                    $( Self::$unit => $label, )*
                }
            }

            /// Converts this borrowed token kind into an owned [`TokenKind`].
            #[must_use]
            pub fn into_owned(self) -> TokenKind {
                match self {
                    Self::Identifier(s) => TokenKind::Identifier(s.into_owned()),
                    Self::PrivateName(s) => TokenKind::PrivateName(s.into_owned()),
                    Self::Number(s) => TokenKind::Number(s.to_owned()),
                    Self::BigInt(s) => TokenKind::BigInt(s.to_owned()),
                    Self::String(s) => TokenKind::String(s.into_owned()),
                    Self::TemplateNoSubstitution(b) => TokenKind::TemplateNoSubstitution(b),
                    Self::TemplateHead(b) => TokenKind::TemplateHead(b),
                    Self::TemplateMiddle(b) => TokenKind::TemplateMiddle(b),
                    Self::TemplateTail(b) => TokenKind::TemplateTail(b),
                    Self::RegularExpression(b) => TokenKind::RegularExpression(b),
                    $( Self::$unit => TokenKind::$unit, )*
                }
            }
        }
    };
}

impl BorrowedToken<'_> {
    /// Converts this borrowed token into an owned [`Token`].
    #[must_use]
    pub fn into_owned(self) -> Token {
        Token {
            kind: self.kind.into_owned(),
            span: self.span,
            had_escape: self.had_escape,
        }
    }
}

define_token_kinds! {
    /// `true`.
    True => "true",
    /// `false`.
    False => "false",
    /// `null`.
    Null => "null",
    /// `this`.
    This => "this",
    /// `var`.
    Var => "var",
    /// `let`.
    Let => "let",
    /// `const`.
    Const => "const",
    /// `if`.
    If => "if",
    /// `else`.
    Else => "else",
    /// `while`.
    While => "while",
    /// `do`.
    Do => "do",
    /// `for`.
    For => "for",
    /// `switch`.
    Switch => "switch",
    /// `case`.
    Case => "case",
    /// `default`.
    Default => "default",
    /// `try`.
    Try => "try",
    /// `catch`.
    Catch => "catch",
    /// `finally`.
    Finally => "finally",
    /// `break`.
    Break => "break",
    /// `continue`.
    Continue => "continue",
    /// `function`.
    Function => "function",
    /// `class`.
    Class => "class",
    /// `extends`.
    Extends => "extends",
    /// `super`.
    Super => "super",
    /// `return`.
    Return => "return",
    /// `throw`.
    Throw => "throw",
    /// `debugger`.
    Debugger => "debugger",
    /// `typeof`.
    Typeof => "typeof",
    /// `void`.
    Void => "void",
    /// `in`.
    In => "in",
    /// `with`.
    With => "with",
    /// `delete`.
    Delete => "delete",
    /// `new`.
    New => "new",
    /// `instanceof`.
    Instanceof => "instanceof",
    /// `+`.
    Plus => "+",
    /// `++`.
    PlusPlus => "++",
    /// `+=`.
    PlusEqual => "+=",
    /// `-`.
    Minus => "-",
    /// `--`.
    MinusMinus => "--",
    /// `-=`.
    MinusEqual => "-=",
    /// `=>`.
    Arrow => "=>",
    /// `*`.
    Star => "*",
    /// `**`.
    StarStar => "**",
    /// `*=`.
    StarEqual => "*=",
    /// `**=`.
    StarStarEqual => "**=",
    /// `/`.
    Slash => "/",
    /// `/=`.
    SlashEqual => "/=",
    /// `%`.
    Percent => "%",
    /// `%=`.
    PercentEqual => "%=",
    /// `=`.
    Equal => "=",
    /// `==`.
    EqualEqual => "==",
    /// `===`.
    EqualEqualEqual => "===",
    /// `!`.
    Bang => "!",
    /// `!=`.
    BangEqual => "!=",
    /// `!==`.
    BangEqualEqual => "!==",
    /// `<`.
    Less => "<",
    /// `<=`.
    LessEqual => "<=",
    /// `<<`.
    LessLess => "<<",
    /// `<<=`.
    LessLessEqual => "<<=",
    /// `>`.
    Greater => ">",
    /// `>=`.
    GreaterEqual => ">=",
    /// `>>`.
    GreaterGreater => ">>",
    /// `>>=`.
    GreaterGreaterEqual => ">>=",
    /// `>>>`.
    GreaterGreaterGreater => ">>>",
    /// `>>>=`.
    GreaterGreaterGreaterEqual => ">>>=",
    /// `&`.
    Ampersand => "&",
    /// `&&`.
    AmpersandAmpersand => "&&",
    /// `&=`.
    AmpersandEqual => "&=",
    /// `&&=`.
    AmpersandAmpersandEqual => "&&=",
    /// `|`.
    Pipe => "|",
    /// `||`.
    PipePipe => "||",
    /// `|=`.
    PipeEqual => "|=",
    /// `||=`.
    PipePipeEqual => "||=",
    /// `^`.
    Caret => "^",
    /// `^=`.
    CaretEqual => "^=",
    /// `~`.
    Tilde => "~",
    /// `\`.
    Backslash => "\\",
    /// `(`.
    LeftParen => "(",
    /// `)`.
    RightParen => ")",
    /// `{`.
    LeftBrace => "{",
    /// `}`.
    RightBrace => "}",
    /// `[`.
    LeftBracket => "[",
    /// `]`.
    RightBracket => "]",
    /// `,`.
    Comma => ",",
    /// `.`.
    Dot => ".",
    /// `...`.
    DotDotDot => "...",
    /// `:`.
    Colon => ":",
    /// `?`.
    Question => "?",
    /// `??`.
    QuestionQuestion => "??",
    /// `?.`.
    QuestionDot => "?.",
    /// `??=`.
    QuestionQuestionEqual => "??=",
    /// `;`.
    Semicolon => ";",
    /// End of input.
    Eof => "end of input",
}

/// Raw pattern and flags for a regular expression literal token.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RegExpToken {
    /// Raw pattern source between the delimiting slashes.
    pub pattern: String,
    /// Flags suffix immediately following the closing slash.
    pub flags: String,
}

/// Cooked and raw text for a template literal segment.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TemplateSegment {
    /// Cooked template value. Tagged templates use `None` for invalid escape
    /// sequences, where ECMAScript exposes `undefined` to the tag.
    pub cooked: Option<String>,
    /// Raw template value.
    pub raw: String,
}

#[cfg(target_pointer_width = "64")]
const _: () = {
    assert!(std::mem::size_of::<TokenKind>() <= 32);
    assert!(std::mem::size_of::<Token>() <= 56);
    assert!(std::mem::size_of::<BorrowedTokenKind<'_>>() <= 32);
    assert!(std::mem::size_of::<BorrowedToken<'_>>() <= 56);
};
