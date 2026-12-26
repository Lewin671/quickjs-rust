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
    /// `true`.
    True,
    /// `false`.
    False,
    /// `null`.
    Null,
    /// `this`.
    This,
    /// `var`.
    Var,
    /// `let`.
    Let,
    /// `const`.
    Const,
    /// `if`.
    If,
    /// `else`.
    Else,
    /// `while`.
    While,
    /// `do`.
    Do,
    /// `for`.
    For,
    /// `switch`.
    Switch,
    /// `case`.
    Case,
    /// `default`.
    Default,
    /// `try`.
    Try,
    /// `catch`.
    Catch,
    /// `finally`.
    Finally,
    /// `break`.
    Break,
    /// `continue`.
    Continue,
    /// `function`.
    Function,
    /// `class`.
    Class,
    /// `extends`.
    Extends,
    /// `super`.
    Super,
    /// `return`.
    Return,
    /// `throw`.
    Throw,
    /// `debugger`.
    Debugger,
    /// `typeof`.
    Typeof,
    /// `void`.
    Void,
    /// `in`.
    In,
    /// `with`.
    With,
    /// `delete`.
    Delete,
    /// `new`.
    New,
    /// `instanceof`.
    Instanceof,
    /// `+`.
    Plus,
    /// `++`.
    PlusPlus,
    /// `+=`.
    PlusEqual,
    /// `-`.
    Minus,
    /// `--`.
    MinusMinus,
    /// `-=`.
    MinusEqual,
    /// `=>`.
    Arrow,
    /// `*`.
    Star,
    /// `**`.
    StarStar,
    /// `*=`.
    StarEqual,
    /// `**=`.
    StarStarEqual,
    /// `/`.
    Slash,
    /// `/=`.
    SlashEqual,
    /// `%`.
    Percent,
    /// `%=`.
    PercentEqual,
    /// `=`.
    Equal,
    /// `==`.
    EqualEqual,
    /// `===`.
    EqualEqualEqual,
    /// `!`.
    Bang,
    /// `!=`.
    BangEqual,
    /// `!==`.
    BangEqualEqual,
    /// `<`.
    Less,
    /// `<=`.
    LessEqual,
    /// `<<`.
    LessLess,
    /// `<<=`.
    LessLessEqual,
    /// `>`.
    Greater,
    /// `>=`.
    GreaterEqual,
    /// `>>`.
    GreaterGreater,
    /// `>>=`.
    GreaterGreaterEqual,
    /// `>>>`.
    GreaterGreaterGreater,
    /// `>>>=`.
    GreaterGreaterGreaterEqual,
    /// `&`.
    Ampersand,
    /// `&&`.
    AmpersandAmpersand,
    /// `&=`.
    AmpersandEqual,
    /// `&&=`.
    AmpersandAmpersandEqual,
    /// `|`.
    Pipe,
    /// `||`.
    PipePipe,
    /// `|=`.
    PipeEqual,
    /// `||=`.
    PipePipeEqual,
    /// `^`.
    Caret,
    /// `^=`.
    CaretEqual,
    /// `~`.
    Tilde,
    /// `\`.
    Backslash,
    /// `(`.
    LeftParen,
    /// `)`.
    RightParen,
    /// `{`.
    LeftBrace,
    /// `}`.
    RightBrace,
    /// `[`.
    LeftBracket,
    /// `]`.
    RightBracket,
    /// `,`.
    Comma,
    /// `.`.
    Dot,
    /// `...`.
    DotDotDot,
    /// `:`.
    Colon,
    /// `?`.
    Question,
    /// `??`.
    QuestionQuestion,
    /// `?.`.
    QuestionDot,
    /// `??=`.
    QuestionQuestionEqual,
    /// `;`.
    Semicolon,
    /// End of input.
    Eof,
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
            Self::True => "true",
            Self::False => "false",
            Self::Null => "null",
            Self::This => "this",
            Self::Var => "var",
            Self::Let => "let",
            Self::Const => "const",
            Self::If => "if",
            Self::Else => "else",
            Self::While => "while",
            Self::Do => "do",
            Self::For => "for",
            Self::Switch => "switch",
            Self::Case => "case",
            Self::Default => "default",
            Self::Try => "try",
            Self::Catch => "catch",
            Self::Finally => "finally",
            Self::Break => "break",
            Self::Continue => "continue",
            Self::Function => "function",
            Self::Class => "class",
            Self::Extends => "extends",
            Self::Super => "super",
            Self::Return => "return",
            Self::Throw => "throw",
            Self::Debugger => "debugger",
            Self::Typeof => "typeof",
            Self::Void => "void",
            Self::In => "in",
            Self::With => "with",
            Self::Delete => "delete",
            Self::New => "new",
            Self::Instanceof => "instanceof",
            Self::Plus => "+",
            Self::PlusPlus => "++",
            Self::PlusEqual => "+=",
            Self::Minus => "-",
            Self::MinusMinus => "--",
            Self::MinusEqual => "-=",
            Self::Arrow => "=>",
            Self::Star => "*",
            Self::StarStar => "**",
            Self::StarEqual => "*=",
            Self::StarStarEqual => "**=",
            Self::Slash => "/",
            Self::SlashEqual => "/=",
            Self::Percent => "%",
            Self::PercentEqual => "%=",
            Self::Equal => "=",
            Self::EqualEqual => "==",
            Self::EqualEqualEqual => "===",
            Self::Bang => "!",
            Self::BangEqual => "!=",
            Self::BangEqualEqual => "!==",
            Self::Less => "<",
            Self::LessEqual => "<=",
            Self::LessLess => "<<",
            Self::LessLessEqual => "<<=",
            Self::Greater => ">",
            Self::GreaterEqual => ">=",
            Self::GreaterGreater => ">>",
            Self::GreaterGreaterEqual => ">>=",
            Self::GreaterGreaterGreater => ">>>",
            Self::GreaterGreaterGreaterEqual => ">>>=",
            Self::Ampersand => "&",
            Self::AmpersandAmpersand => "&&",
            Self::AmpersandEqual => "&=",
            Self::AmpersandAmpersandEqual => "&&=",
            Self::Pipe => "|",
            Self::PipePipe => "||",
            Self::PipeEqual => "|=",
            Self::PipePipeEqual => "||=",
            Self::Caret => "^",
            Self::CaretEqual => "^=",
            Self::Tilde => "~",
            Self::Backslash => "\\",
            Self::LeftParen => "(",
            Self::RightParen => ")",
            Self::LeftBrace => "{",
            Self::RightBrace => "}",
            Self::LeftBracket => "[",
            Self::RightBracket => "]",
            Self::Comma => ",",
            Self::Dot => ".",
            Self::DotDotDot => "...",
            Self::Colon => ":",
            Self::Question => "?",
            Self::QuestionQuestion => "??",
            Self::QuestionDot => "?.",
            Self::QuestionQuestionEqual => "??=",
            Self::Semicolon => ";",
            Self::Eof => "end of input",
        }
    }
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
};
