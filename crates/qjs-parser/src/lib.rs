//! Parser for a small JavaScript subset.

mod cursor;
mod expression;
mod helpers;
mod statement;

use qjs_ast::{Script, Span};
use qjs_lexer::{LexOptions, lex_borrowed_with_options};

pub(crate) type Token<'src> = qjs_lexer::BorrowedToken<'src>;
pub(crate) type TokenKind<'src> = qjs_lexer::BorrowedTokenKind<'src>;

/// Error message emitted when the parser reaches its native stack ceiling.
pub const STACK_OVERFLOW_PARSE_MESSAGE: &str = "maximum parser stack size exceeded";

/// A parse error.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ParseError {
    /// Human-readable message.
    pub message: String,
    /// Source span.
    pub span: Span,
}

impl ParseError {
    /// Returns true when parsing aborted due to native stack headroom exhaustion.
    #[must_use]
    pub fn is_stack_overflow(&self) -> bool {
        self.message == STACK_OVERFLOW_PARSE_MESSAGE
    }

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
    pub(crate) fn concat_parts(parts: &[&str], span: Span) -> Self {
        let len = parts.iter().map(|part| part.len()).sum();
        let mut message = String::with_capacity(len);
        for part in parts {
            message.push_str(part);
        }
        Self { message, span }
    }
}

/// Caller-provided native stack budget window inherited from a host runtime.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct StackWindow {
    /// Approximate stack address captured at outermost host entry.
    pub anchor: usize,
    /// Maximum native stack bytes allowed relative to `anchor`.
    pub max_bytes: usize,
}

/// Grammar goal and lexer mode for [`parse_with_options`].
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub enum ParseMode {
    /// Standard UTF-8 Script goal.
    #[default]
    Script,
    /// WTF-16 indirect eval Script goal.
    EvalScript,
    /// WTF-16 dynamic `Function` constructor body (no leading hashbang).
    DynamicFunctionWtf16,
    /// WTF-16 direct eval Script goal with caller syntactic context.
    DirectEvalWtf16(EvalParseContext),
    /// ECMAScript Module goal.
    Module,
}

/// Options accepted by [`parse_with_options`].
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ParseOptions {
    /// Grammar goal and lexer mode.
    pub mode: ParseMode,
    /// Optional caller-provided native stack window.
    pub stack_window: Option<StackWindow>,
}

/// Parses source text according to [`ParseOptions`].
///
/// # Errors
///
/// Returns a structured error for lexing or parsing failures, or stack
/// headroom exhaustion (`ParseError::is_stack_overflow`).
pub fn parse_with_options(source: &str, options: ParseOptions) -> Result<Script, ParseError> {
    match options.mode {
        ParseMode::Script => {
            parse_script_internal(source, LexOptions::default(), options.stack_window)
        }
        ParseMode::EvalScript => parse_script_internal(
            source,
            LexOptions {
                wtf16_source: true,
                ..LexOptions::default()
            },
            options.stack_window,
        ),
        ParseMode::DynamicFunctionWtf16 => parse_script_internal(
            source,
            LexOptions {
                hashbang: false,
                wtf16_source: true,
                ..LexOptions::default()
            },
            options.stack_window,
        ),
        ParseMode::DirectEvalWtf16(context) => {
            parse_direct_eval_script_internal(source, context, true, options.stack_window)
        }
        ParseMode::Module => parse_module_internal(source, options.stack_window),
    }
}

/// Parses source text into a script AST.
///
/// # Errors
///
/// Returns a structured error for lexing or parsing failures.
pub fn parse_script(source: &str) -> Result<Script, ParseError> {
    parse_script_internal(source, LexOptions::default(), None)
}

/// Parses Script source held in a JavaScript String using the runtime's
/// canonical WTF-16 sentinel representation.
///
/// # Errors
///
/// Returns a structured error for lexing or parsing failures.
pub fn parse_eval_script(source: &str) -> Result<Script, ParseError> {
    parse_with_options(
        source,
        ParseOptions {
            mode: ParseMode::EvalScript,
            stack_window: None,
        },
    )
}

/// Parses dynamically-created function source.
///
/// Function constructor source is parsed through a synthetic function
/// declaration, but its source text is a function body, not Script or Module
/// source text. In particular, it must not accept a leading hashbang comment.
///
/// # Errors
///
/// Returns a structured error for lexing or parsing failures.
pub fn parse_dynamic_function_script(source: &str) -> Result<Script, ParseError> {
    parse_script_internal(
        source,
        LexOptions {
            hashbang: false,
            ..LexOptions::default()
        },
        None,
    )
}

/// Parses dynamically-created function source assembled from JavaScript String
/// values using the runtime's canonical WTF-16 sentinel representation.
///
/// # Errors
///
/// Returns a structured error for lexing or parsing failures.
pub fn parse_dynamic_function_wtf16_script(source: &str) -> Result<Script, ParseError> {
    parse_with_options(
        source,
        ParseOptions {
            mode: ParseMode::DynamicFunctionWtf16,
            stack_window: None,
        },
    )
}

fn parse_script_internal(
    source: &str,
    options: LexOptions,
    stack_window: Option<StackWindow>,
) -> Result<Script, ParseError> {
    let source_is_wtf16 = options.wtf16_source;
    let tokens = lex_borrowed_with_options(source, options).map_err(|error| ParseError {
        message: error.message,
        span: error.span,
    })?;
    Parser::new(tokens, source, source_is_wtf16)
        .with_stack_window(stack_window)
        .parse_script()
}

/// Additional parser context for direct eval code.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct EvalParseContext {
    /// Whether eval source is parsed as strict mode code because the direct
    /// eval call occurs in strict code.
    pub strict: bool,
    /// Whether eval runs inside a function-like context, allowing
    /// `new.target`.
    pub in_function: bool,
    /// Whether eval runs inside a method-like context, allowing `super.x`.
    pub in_method: bool,
    /// Whether eval runs inside a derived constructor, allowing `super()`.
    pub in_derived_constructor: bool,
    /// Whether eval runs inside a class field initializer, where `arguments`
    /// is an early error.
    pub in_field_initializer: bool,
    /// Private names visible through the caller's active private environment,
    /// without the leading `#`.
    pub private_names: Vec<String>,
}

/// Parses direct-eval source text using the syntactic context of the eval call.
///
/// Indirect eval should continue to use [`parse_script`], because it parses as
/// global script code with no caller lexical context.
pub fn parse_direct_eval_script(
    source: &str,
    context: EvalParseContext,
) -> Result<Script, ParseError> {
    parse_direct_eval_script_internal(source, context, false, None)
}

/// Parses direct-eval source held in a JavaScript String using the runtime's
/// canonical WTF-16 sentinel representation.
///
/// # Errors
///
/// Returns a structured error for lexing or parsing failures.
pub fn parse_direct_eval_wtf16_script(
    source: &str,
    context: EvalParseContext,
) -> Result<Script, ParseError> {
    parse_direct_eval_script_internal(source, context, true, None)
}

fn parse_direct_eval_script_internal(
    source: &str,
    context: EvalParseContext,
    wtf16_source: bool,
    stack_window: Option<StackWindow>,
) -> Result<Script, ParseError> {
    let tokens = lex_borrowed_with_options(
        source,
        LexOptions {
            wtf16_source,
            ..LexOptions::default()
        },
    )
    .map_err(|error| ParseError {
        message: error.message,
        span: error.span,
    })?;
    let mut parser = Parser::new(tokens, source, wtf16_source).with_stack_window(stack_window);
    parser.strict = context.strict;
    parser.in_function = context.in_function;
    parser.in_method = context.in_method;
    parser.in_derived_constructor = context.in_derived_constructor;
    parser.in_field_initializer = context.in_field_initializer;
    if !context.private_names.is_empty() {
        let id = parser.next_private_scope_id;
        parser.next_private_scope_id += 1;
        parser.private_scopes.push(PrivateScope {
            id,
            declarations: context
                .private_names
                .into_iter()
                .map(|name| PrivateDeclaration {
                    name,
                    kind: PrivateDeclKind::Field,
                    is_static: false,
                })
                .collect(),
        });
    }
    parser.parse_script()
}

/// Parses source text as a module (the Module goal symbol).
///
/// Module source permits top-level `import` and `export` declarations and is
/// always strict mode. The returned [`Script`] body contains the module items
/// as [`qjs_ast::Stmt::ModuleDecl`] entries alongside ordinary statements.
///
/// # Errors
///
/// Returns a structured error for lexing or parsing failures.
pub fn parse_module(source: &str) -> Result<Script, ParseError> {
    parse_module_internal(source, None)
}

fn parse_module_internal(
    source: &str,
    stack_window: Option<StackWindow>,
) -> Result<Script, ParseError> {
    let tokens = lex_borrowed_with_options(
        source,
        LexOptions {
            html_comments: false,
            ..LexOptions::default()
        },
    )
    .map_err(|error| ParseError {
        message: error.message,
        span: error.span,
    })?;
    let mut parser = Parser::new(tokens, source, false).with_stack_window(stack_window);
    parser.goal = Goal::Module;
    parser.strict = true;
    // Under the Module goal the top level is an `[+Await]` context: `await expr`
    // is an AwaitExpression and `await` may not be used as an identifier or
    // binding. Ordinary (non-async) nested functions reset this context, so
    // `await` is an identifier again inside them. Reuse the async-await context
    // flag the rest of the parser already keys off.
    parser.in_async = true;
    parser.parse_script()
}

/// The grammar goal symbol the parser is operating under. Module source allows
/// top-level `import`/`export` and is implicitly strict; script source does
/// not and treats `import`/`export` identifiers as ordinary names.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Goal {
    Script,
    Module,
}

/// Maximum recursive nesting depth before returning a deterministic `ParseError`.
pub(crate) const MAX_PARSE_DEPTH: u32 = 512;
/// Native stack ceiling per parse invocation so unoptimized debug builds on
/// 2 MiB worker threads also return `ParseError` well before the guard page.
pub(crate) const MAX_PARSER_STACK_BYTES: usize = 768 * 1024;

struct Parser<'src> {
    source: &'src str,
    source_is_wtf16: bool,
    tokens: Vec<Token<'src>>,
    /// For each `(`, `[` or `{` token, the index of the token that closes it
    /// (`NO_CLOSER` for any other token or an unbalanced opener). Computed lazily
    /// on the first destructuring-assignment probe.
    closers: Vec<u32>,
    cursor: usize,
    /// Approximate stack address captured at `Parser::new` for parser-local
    /// nesting protection.
    local_stack_anchor: usize,
    /// Optional caller-provided native stack window inherited from an active
    /// runtime `StackPolicy`, checked from depth 0.
    external_stack_window: Option<StackWindow>,
    /// Current recursive descent depth across statements, expressions, and patterns.
    depth: u32,
    /// Sticky flag once `MAX_PARSE_DEPTH` is hit so cover-grammar speculative
    /// parses abort immediately instead of rewinding and retrying exponentially.
    depth_exceeded: bool,
    /// The grammar goal symbol: script or module. Module source allows
    /// top-level `import`/`export` declarations.
    goal: Goal,
    strict: bool,
    /// The grammar's `[In]` parameter: cleared for a `for` head's
    /// initializer (`expression_no_in`), where `in` would start a for-in.
    allow_in: bool,
    /// The bracket depth `allow_in` was cleared at. Every bracketed
    /// production inside it -- parentheses, array and object literals,
    /// arguments, member brackets, template substitutions, function bodies --
    /// takes `[+In]` again, so `in` is only withheld at this depth.
    no_in_depth: u32,
    /// Each token's bracket nesting depth (`bracket_depths`), computed lazily
    /// on the first `[~In]` expression.
    bracket_depths: Vec<u16>,
    /// Whether `super.prop`/`super[expr]` member access is currently allowed,
    /// i.e. the parser is inside a method or accessor body (or an arrow nested
    /// in one).
    in_method: bool,
    /// Whether `super(...)` calls are currently allowed, i.e. the parser is
    /// inside a derived-class constructor body (or an arrow nested in one).
    in_derived_constructor: bool,
    /// Whether the parser is inside a class field initializer expression, where
    /// `arguments` is a syntax error.
    in_field_initializer: bool,
    /// Whether `new.target` is currently allowed. Function, method, static
    /// block, and field-initializer bodies are function-like contexts for this
    /// early error; arrow functions inherit the enclosing setting.
    in_function: bool,
    /// Whether a `return` statement is currently allowed. Direct eval may
    /// inherit the caller's `new.target` context without becoming a function
    /// body, so this is intentionally separate from `in_function`.
    allow_return: bool,
    /// Whether the parser is inside a class static block statement list. Static
    /// blocks have dedicated early errors for `return`, `await`, `yield`, and
    /// `arguments`; ordinary nested functions and methods reset this context.
    in_static_block: bool,
    /// Whether the parser is inside a generator function body (or an arrow
    /// nested in one), where `yield` is a keyword introducing a yield
    /// expression. Ordinary nested functions reset this; arrow functions
    /// inherit it.
    in_generator: bool,
    /// Whether the parser is inside a generator's formal parameter list, where
    /// a `yield` expression is an early syntax error.
    in_generator_params: bool,
    /// Whether the parser is inside an async function body (or an arrow nested
    /// in one), where `await` is a keyword introducing an await expression and
    /// `await` may not be used as an identifier. Ordinary nested functions
    /// reset this; arrow functions inherit it.
    in_async: bool,
    /// Whether the parser is inside an async function's formal parameter list,
    /// where an `await` expression is an early syntax error.
    in_async_params: bool,
    /// Stack of private-name scopes. Each entry holds the private names declared
    /// by one class body currently being parsed; the innermost class is last.
    /// A private reference resolves against any scope in the stack.
    private_scopes: Vec<PrivateScope>,
    /// Monotonic identity for private scopes so pending references only resolve
    /// against scopes that were visible when the reference was parsed, even if
    /// later classes reuse the same stack depth.
    next_private_scope_id: usize,
    /// Private-name references seen but not yet resolved to a declaring class.
    /// Each is retried as classes close; any left when the outermost class
    /// closes (or at top level) is a syntax error.
    pending_private_refs: Vec<PendingPrivateRef>,
}

/// The set of private names declared by one class body, plus accessor tracking
/// so a getter/setter pair for the same name is not flagged as a duplicate.
#[derive(Default)]
struct PrivateScope {
    id: usize,
    /// Declared private names and the kind of declaration, for duplicate
    /// detection.
    declarations: Vec<PrivateDeclaration>,
}

impl PrivateScope {
    fn declares(&self, name: &str) -> bool {
        self.declarations
            .iter()
            .any(|declaration| declaration.name == name)
    }
}

struct PrivateDeclaration {
    name: String,
    kind: PrivateDeclKind,
    is_static: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PrivateDeclKind {
    Field,
    Method,
    Getter,
    Setter,
}

struct PendingPrivateRef {
    name: String,
    span: qjs_ast::Span,
    visible_scope_ids: Vec<usize>,
}

#[cfg(test)]
mod tests;
