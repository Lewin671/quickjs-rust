use crate::helpers::assignment_target;
use crate::{ParseError, Parser, TokenKind};
use qjs_ast::{
    ArrayElement, AssignmentOp, AssignmentTarget, AssignmentTargetProperty,
    AssignmentTargetPropertyKey, BindingElement, BindingPattern, CallArgument, Expr,
    FunctionParams, MemberProperty, ObjectBindingPropertyKey, ObjectPropertyKey, Span, Stmt,
};

impl Parser<'_> {
    pub(crate) fn assignment(&mut self) -> Result<Expr, ParseError> {
        self.with_depth(Self::assignment_inner)
    }

    fn assignment_inner(&mut self) -> Result<Expr, ParseError> {
        if let Some(first) = self.peek() {
            match &first.kind {
                TokenKind::Identifier(name) => {
                    if self.in_generator && name.as_ref() == "yield" {
                        return self.yield_expression();
                    }
                    if !first.had_escape && name.as_ref() == "async" {
                        if let Some(arrow) = self.async_arrow_function()? {
                            return Ok(arrow);
                        }
                    } else if self
                        .peek_nth(1)
                        .is_some_and(|token| token.kind == TokenKind::Arrow)
                    {
                        if let Some(arrow) = self.arrow_function()? {
                            return Ok(arrow);
                        }
                    }
                }
                TokenKind::LeftParen => {
                    if let Some(arrow) = self.arrow_function()? {
                        return Ok(arrow);
                    }
                }
                TokenKind::LeftBrace | TokenKind::LeftBracket => {
                    if let Some(destructuring) = self.try_destructuring_assignment()? {
                        return Ok(destructuring);
                    }
                }
                _ => {}
            }
        }

        let expr = self.conditional()?;
        let op = match self.peek().map(|token| &token.kind) {
            Some(TokenKind::Equal) => AssignmentOp::Assign,
            Some(TokenKind::PlusEqual) => AssignmentOp::AddAssign,
            Some(TokenKind::MinusEqual) => AssignmentOp::SubAssign,
            Some(TokenKind::StarEqual) => AssignmentOp::MulAssign,
            Some(TokenKind::StarStarEqual) => AssignmentOp::PowAssign,
            Some(TokenKind::SlashEqual) => AssignmentOp::DivAssign,
            Some(TokenKind::PercentEqual) => AssignmentOp::RemAssign,
            Some(TokenKind::LessLessEqual) => AssignmentOp::ShlAssign,
            Some(TokenKind::GreaterGreaterEqual) => AssignmentOp::ShrAssign,
            Some(TokenKind::GreaterGreaterGreaterEqual) => AssignmentOp::UShrAssign,
            Some(TokenKind::AmpersandEqual) => AssignmentOp::BitwiseAndAssign,
            Some(TokenKind::CaretEqual) => AssignmentOp::BitwiseXorAssign,
            Some(TokenKind::PipeEqual) => AssignmentOp::BitwiseOrAssign,
            Some(TokenKind::AmpersandAmpersandEqual) => AssignmentOp::LogicalAndAssign,
            Some(TokenKind::PipePipeEqual) => AssignmentOp::LogicalOrAssign,
            Some(TokenKind::QuestionQuestionEqual) => AssignmentOp::NullishAssign,
            _ => return Ok(expr),
        };
        let lhs_parenthesized = self
            .tokens
            .get(self.cursor.saturating_sub(1))
            .is_some_and(|token| token.kind == TokenKind::RightParen);
        self.cursor += 1;

        // Logical assignment (`&&=`/`||=`/`??=`) requires a ~simple~ target, so a
        // function-call LHS is an early SyntaxError even in sloppy mode; simple
        // and compound assignment accept the AnnexB ~web-compat~ call target.
        let allow_call_target = !matches!(
            op,
            AssignmentOp::LogicalAndAssign
                | AssignmentOp::LogicalOrAssign
                | AssignmentOp::NullishAssign
        );
        let target = assignment_target(expr, lhs_parenthesized, self.strict, allow_call_target)?;

        // Strict mode: assigning to restricted identifiers (simple or
        // compound) is an early SyntaxError.
        if self.strict
            && let qjs_ast::AssignmentTarget::Identifier { name, span, .. } = &target
        {
            if matches!(name.as_str(), "eval" | "arguments") {
                return Err(ParseError::concat_parts(
                    &["`", name, "` may not be assigned in strict mode"],
                    *span,
                ));
            }
            if crate::statement::is_strict_reserved_word(name) {
                return Err(ParseError::concat_parts(
                    &["`", name, "` is a reserved word in strict mode"],
                    *span,
                ));
            }
        }

        let value = self.assignment()?;
        let assignment_span = Span::new(target.span().start, value.span().end);
        Ok(Expr::Assignment {
            target,
            op,
            value: Box::new(value),
            span: assignment_span,
        })
    }

    fn arrow_function(&mut self) -> Result<Option<Expr>, ParseError> {
        let start = self
            .peek()
            .expect("parser should always have eof token")
            .span
            .start;
        let Some(params) = self.arrow_parameters()? else {
            return Ok(None);
        };
        self.expect(&TokenKind::Arrow)?;
        self.finish_arrow_function(start, params, false).map(Some)
    }

    /// Parses an async arrow function: `async x => body` or
    /// `async (params) => body`. `async` is contextual, so this uses
    /// cover-grammar lookahead — when the tokens after `async` do not form an
    /// arrow head, the cursor is rewound and `Ok(None)` lets the caller parse
    /// `async` as a plain identifier (e.g. the `async(x)` call expression).
    /// There must be no line terminator between `async` and the parameters.
    fn async_arrow_function(&mut self) -> Result<Option<Expr>, ParseError> {
        let Some(async_token) = self.peek() else {
            return Ok(None);
        };
        // The `async` of an async arrow is a keyword and must be written
        // verbatim: an escaped spelling (`async () => {}`) is not the
        // contextual keyword, so it never forms an async arrow head.
        if async_token.had_escape
            || !matches!(&async_token.kind, TokenKind::Identifier(name) if name == "async")
        {
            return Ok(None);
        }
        // A following line terminator disqualifies an async arrow head.
        let Some(next) = self.peek_nth(1) else {
            return Ok(None);
        };
        let async_end = async_token.span.end;
        let next_start = next.span.start;
        let next_is_ident = matches!(&next.kind, TokenKind::Identifier(_));
        let next_is_paren = next.kind == TokenKind::LeftParen;
        if (!next_is_ident && !next_is_paren)
            || self.has_line_terminator_between(async_end, next_start)
        {
            return Ok(None);
        }

        let start_cursor = self.cursor;
        let start = async_token.span.start;
        self.bump(); // consume `async`

        // Inside the parameter list and body, `await` is the keyword form.
        let previous_async = self.in_async;
        self.in_async = true;
        let parsed = self.async_arrow_head_and_body(start, start_cursor);
        self.in_async = previous_async;
        parsed
    }

    fn async_arrow_head_and_body(
        &mut self,
        start: usize,
        start_cursor: usize,
    ) -> Result<Option<Expr>, ParseError> {
        let params = if self.at(&TokenKind::LeftParen) {
            // `async (params) =>`: reuse the parenthesized cover grammar, which
            // rewinds on its own when the parentheses are not an arrow head.
            match self.parenthesized_arrow_parameters()? {
                Some(params) => params,
                None => {
                    self.cursor = start_cursor;
                    return Ok(None);
                }
            }
        } else {
            // `async ident =>`: a single identifier parameter, no line
            // terminator before the arrow.
            let (param, token_span) = {
                let token = self.advance_ref();
                let TokenKind::Identifier(param) = &token.kind else {
                    unreachable!("caller checked identifier");
                };
                (param.as_ref().to_owned(), token.span)
            };
            if !self.at(&TokenKind::Arrow) {
                self.cursor = start_cursor;
                return Ok(None);
            }
            self.reject_line_terminator_before_arrow(token_span)?;
            if param == "await" {
                return Err(ParseError::new(
                    "`await` is not allowed as an async arrow parameter",
                    token_span,
                ));
            }
            if self.strict && restricted_strict_arrow_parameter(&param) {
                return Err(ParseError::new(
                    "restricted arrow parameter name in strict mode",
                    token_span,
                ));
            }
            if reserved_arrow_parameter(&param, self.strict) {
                return Err(ParseError::new("reserved arrow parameter name", token_span));
            }
            FunctionParams::positional(vec![param])
        };
        self.expect(&TokenKind::Arrow)?;
        self.finish_arrow_function(start, params, true).map(Some)
    }

    /// Finishes an arrow function after its parameters and `=>` are consumed,
    /// parsing the body (with the async context already in effect for an async
    /// arrow) and assembling the function expression.
    fn finish_arrow_function(
        &mut self,
        start: usize,
        params: FunctionParams,
        is_async: bool,
    ) -> Result<Expr, ParseError> {
        self.with_depth(|parser| parser.finish_arrow_function_inner(start, params, is_async))
    }

    fn finish_arrow_function_inner(
        &mut self,
        start: usize,
        params: FunctionParams,
        is_async: bool,
    ) -> Result<Expr, ParseError> {
        let body_start = self
            .peek()
            .expect("parser should always have eof token")
            .span
            .start;
        let previous_static_block = self.in_static_block;
        let previous_allow_return = self.allow_return;
        self.in_static_block = false;
        self.allow_return = true;
        let body = if self.at(&TokenKind::LeftBrace) {
            self.block_body()
        } else {
            self.assignment().map(|expr| {
                let span = expr.span();
                vec![Stmt::Return {
                    argument: Some(expr),
                    span,
                }]
            })
        };
        self.in_static_block = previous_static_block;
        self.allow_return = previous_allow_return;
        let body = body?;
        // Arrow formals share the function early-error rules: a parameter may
        // not also be a lexically declared name in the body (`(bar) => { let
        // bar; }`), a strict directive may not follow non-simple parameters, and
        // strict mode rejects duplicate or restricted parameter names.
        self.reject_invalid_function_parameters(&params, &body, body_start)?;
        let end = self
            .tokens
            .get(self.cursor.saturating_sub(1))
            .expect("parser should always have eof token")
            .span
            .end;
        Ok(Expr::Function {
            name: None,
            params,
            body,
            constructable: false,
            lexical_this: true,
            lexical_arguments: true,
            is_generator: false,
            is_async,
            span: Span::new(start, end),
        })
    }

    fn arrow_parameters(&mut self) -> Result<Option<FunctionParams>, ParseError> {
        match self.peek().map(|token| &token.kind) {
            Some(TokenKind::Identifier(_))
                if self
                    .peek_nth(1)
                    .is_some_and(|token| token.kind == TokenKind::Arrow) =>
            {
                let (param, token_span) = {
                    let token = self.advance_ref();
                    let TokenKind::Identifier(param) = &token.kind else {
                        unreachable!("peek checked identifier");
                    };
                    (param.as_ref().to_owned(), token.span)
                };
                self.reject_line_terminator_before_arrow(token_span)?;
                if self.strict && restricted_strict_arrow_parameter(&param) {
                    return Err(ParseError::new(
                        "restricted arrow parameter name in strict mode",
                        token_span,
                    ));
                }
                if reserved_arrow_parameter(&param, self.strict) {
                    return Err(ParseError::new("reserved arrow parameter name", token_span));
                }
                // `await` is reserved as a binding name inside an async function
                // or a class static block, so `await => {}` is an early error
                // there (the parenthesized form is already rejected through the
                // binding-pattern path).
                if (self.in_async || self.in_static_block) && param == "await" {
                    return Err(ParseError::new(
                        "`await` may not be used as an arrow parameter here",
                        token_span,
                    ));
                }
                Ok(Some(FunctionParams::positional(vec![param])))
            }
            Some(TokenKind::LeftParen) => self.parenthesized_arrow_parameters(),
            _ => Ok(None),
        }
    }

    fn parenthesized_arrow_parameters(&mut self) -> Result<Option<FunctionParams>, ParseError> {
        let start_cursor = self.cursor;
        self.expect(&TokenKind::LeftParen)?;
        let previous_generator_params = self.in_generator_params;
        let previous_async_params = self.in_async_params;
        self.in_generator_params = self.in_generator;
        self.in_async_params = self.in_async;
        let parsed = self.parenthesized_arrow_parameters_after_left_paren(start_cursor);
        self.in_generator_params = previous_generator_params;
        self.in_async_params = previous_async_params;
        parsed
    }

    fn parenthesized_arrow_parameters_after_left_paren(
        &mut self,
        start_cursor: usize,
    ) -> Result<Option<FunctionParams>, ParseError> {
        let mut positional = Vec::new();
        let mut rest = None;
        if !self.at(&TokenKind::RightParen) {
            loop {
                if self.match_kind(&TokenKind::DotDotDot) {
                    let pattern = match self.binding_pattern() {
                        Ok(pattern) => pattern,
                        Err(err) if self.depth_exceeded => return Err(err),
                        Err(_) => {
                            self.cursor = start_cursor;
                            return Ok(None);
                        }
                    };
                    if self.at(&TokenKind::Equal) {
                        self.cursor = start_cursor;
                        return Ok(None);
                    }
                    rest = Some(pattern);
                    break;
                }
                let element = match self.binding_element() {
                    Ok(element) => element,
                    Err(err) if self.depth_exceeded => return Err(err),
                    Err(_) => {
                        self.cursor = start_cursor;
                        return Ok(None);
                    }
                };
                positional.push(element);
                if !self.match_kind(&TokenKind::Comma) {
                    break;
                }
                if self.at(&TokenKind::RightParen) {
                    break;
                }
            }
        }
        if !self.match_kind(&TokenKind::RightParen) {
            self.cursor = start_cursor;
            return Ok(None);
        }
        if !self.at(&TokenKind::Arrow) {
            self.cursor = start_cursor;
            return Ok(None);
        }
        let close_paren_span = self.tokens[self.cursor - 1].span;
        self.reject_line_terminator_before_arrow(close_paren_span)?;
        let params = FunctionParams::new(positional, rest);
        let named = params.named_spans();
        if let Some(span) = duplicate_arrow_parameter_span(&named) {
            return Err(ParseError::new("duplicate arrow parameter name", span));
        }
        if self.strict {
            for (name, span) in &named {
                if restricted_strict_arrow_parameter(name) {
                    return Err(ParseError::new(
                        "restricted arrow parameter name in strict mode",
                        *span,
                    ));
                }
            }
        }
        for (name, span) in &named {
            if reserved_arrow_parameter(name, self.strict) {
                return Err(ParseError::new("reserved arrow parameter name", *span));
            }
        }
        if self.in_generator && arrow_parameters_contain_yield(&params) {
            return Err(ParseError::new(
                "`yield` is not allowed in arrow parameters",
                close_paren_span,
            ));
        }
        Ok(Some(params))
    }

    fn reject_line_terminator_before_arrow(&self, previous_span: Span) -> Result<(), ParseError> {
        let arrow = self.peek().expect("arrow lookahead should be present");
        if self.source[previous_span.end..arrow.span.start]
            .chars()
            .any(is_line_terminator)
        {
            return Err(ParseError::new("line terminator before arrow", arrow.span));
        }
        Ok(())
    }

    /// Parses a `yield`, `yield AssignmentExpression`, or
    /// `yield* AssignmentExpression` expression. The caller has already
    /// confirmed a generator context and a `yield` token.
    fn yield_expression(&mut self) -> Result<Expr, ParseError> {
        let yield_span = self.bump();
        let start = yield_span.start;

        // A yield expression may not appear in a generator's parameter list.
        if self.in_generator_params {
            return Err(ParseError::new(
                "`yield` is not allowed in generator parameters",
                yield_span,
            ));
        }

        // `yield*` requires no line terminator between `yield` and `*`, and the
        // delegate form always has an operand.
        if self.at(&TokenKind::Star) {
            let star_span = self.peek().expect("star lookahead should be present").span;
            if self.has_line_terminator_between(yield_span.end, star_span.start) {
                return Err(ParseError::new(
                    "no line terminator allowed between `yield` and `*`",
                    star_span,
                ));
            }
            self.bump();
            let argument = self.assignment()?;
            let span = Span::new(start, argument.span().end);
            return Ok(Expr::Yield {
                argument: Some(Box::new(argument)),
                delegate: true,
                span,
            });
        }

        // A bare `yield` has no operand when a line terminator follows or the
        // next token cannot begin an AssignmentExpression.
        let next = self.peek().expect("parser should always have eof token");
        let no_operand = self.has_line_terminator_between(yield_span.end, next.span.start)
            || !token_can_begin_assignment(&next.kind);
        if no_operand {
            return Ok(Expr::Yield {
                argument: None,
                delegate: false,
                span: yield_span,
            });
        }

        let argument = self.assignment()?;
        let span = Span::new(start, argument.span().end);
        Ok(Expr::Yield {
            argument: Some(Box::new(argument)),
            delegate: false,
            span,
        })
    }

    pub(crate) fn conditional(&mut self) -> Result<Expr, ParseError> {
        let test = self.nullish_coalescing()?;
        if !matches!(
            self.peek().map(|token| &token.kind),
            Some(TokenKind::Question)
        ) {
            return Ok(test);
        }
        self.cursor += 1;

        // ConditionalExpression[In]'s consequent is AssignmentExpression[+In],
        // so `in` is allowed there even inside a `[~In]` context such as a
        // for-statement init (`for (a ? b in c : d; ;) ;`). The alternate keeps
        // the outer [?In] parameter.
        let consequent = self.assignment_allow_in()?;
        self.expect(&TokenKind::Colon)?;
        let alternate = self.assignment()?;
        let span = Span::new(test.span().start, alternate.span().end);
        Ok(Expr::Conditional {
            test: Box::new(test),
            consequent: Box::new(consequent),
            alternate: Box::new(alternate),
            span,
        })
    }
}

fn duplicate_arrow_parameter_span(named: &[(String, Span)]) -> Option<Span> {
    for (index, (name, _)) in named.iter().enumerate() {
        for (candidate, span) in &named[index + 1..] {
            if candidate == name {
                return Some(*span);
            }
        }
    }
    None
}

fn arrow_parameters_contain_yield(params: &FunctionParams) -> bool {
    params.positional.iter().any(binding_element_contains_yield)
        || params
            .rest
            .as_deref()
            .is_some_and(binding_pattern_contains_yield)
}

fn binding_element_contains_yield(element: &BindingElement) -> bool {
    binding_pattern_contains_yield(&element.binding)
        || element.default.as_ref().is_some_and(expr_contains_yield)
}

fn binding_pattern_contains_yield(pattern: &BindingPattern) -> bool {
    match pattern {
        BindingPattern::Identifier { .. } => false,
        BindingPattern::Array { elements, rest, .. } => {
            elements
                .iter()
                .flatten()
                .any(binding_element_contains_yield)
                || rest.as_deref().is_some_and(binding_pattern_contains_yield)
        }
        BindingPattern::Object {
            properties, rest, ..
        } => {
            properties.iter().any(|property| {
                matches!(
                    &property.key,
                    ObjectBindingPropertyKey::Computed(expr) if expr_contains_yield(expr)
                ) || binding_pattern_contains_yield(&property.binding)
                    || property.default.as_ref().is_some_and(expr_contains_yield)
            }) || rest.as_deref().is_some_and(binding_pattern_contains_yield)
        }
    }
}

fn expr_contains_yield(expr: &Expr) -> bool {
    match expr {
        Expr::Yield { .. } => true,
        Expr::Literal(_)
        | Expr::NewTarget { .. }
        | Expr::Function { .. }
        | Expr::Class { .. }
        | Expr::ImportMeta { .. }
        | Expr::This { .. }
        | Expr::Super { .. }
        | Expr::Identifier { .. } => false,
        Expr::Array { elements, .. } => elements.iter().any(|element| match element {
            ArrayElement::Elision => false,
            ArrayElement::Expr(expr) | ArrayElement::Spread(expr) => expr_contains_yield(expr),
        }),
        Expr::Object { properties, .. } => properties.iter().any(|property| {
            matches!(
                &property.key,
                ObjectPropertyKey::Computed(expr) if expr_contains_yield(expr)
            ) || expr_contains_yield(&property.value)
        }),
        Expr::Sequence { expressions, .. } | Expr::Template { expressions, .. } => {
            expressions.iter().any(expr_contains_yield)
        }
        Expr::TaggedTemplate {
            tag, expressions, ..
        } => expr_contains_yield(tag) || expressions.iter().any(expr_contains_yield),
        Expr::Unary { argument, .. }
        | Expr::Await { argument, .. }
        | Expr::PrivateIn {
            object: argument, ..
        } => expr_contains_yield(argument),
        Expr::Binary { left, right, .. } => expr_contains_yield(left) || expr_contains_yield(right),
        Expr::Conditional {
            test,
            consequent,
            alternate,
            ..
        } => {
            expr_contains_yield(test)
                || expr_contains_yield(consequent)
                || expr_contains_yield(alternate)
        }
        Expr::Assignment { target, value, .. } => {
            assignment_target_contains_yield(target) || expr_contains_yield(value)
        }
        Expr::Update { target, .. } => assignment_target_contains_yield(target),
        Expr::Call {
            callee, arguments, ..
        }
        | Expr::New {
            callee, arguments, ..
        }
        | Expr::OptionalCall {
            callee, arguments, ..
        } => {
            expr_contains_yield(callee)
                || arguments.iter().any(|argument| match argument {
                    CallArgument::Expr(expr) | CallArgument::Spread(expr) => {
                        expr_contains_yield(expr)
                    }
                })
        }
        Expr::Member {
            object, property, ..
        }
        | Expr::OptionalMember {
            object, property, ..
        } => expr_contains_yield(object) || member_property_contains_yield(property),
        Expr::ImportCall {
            specifier, options, ..
        } => expr_contains_yield(specifier) || options.as_deref().is_some_and(expr_contains_yield),
    }
}

fn member_property_contains_yield(property: &MemberProperty) -> bool {
    matches!(property, MemberProperty::Computed(expr) if expr_contains_yield(expr))
}

fn assignment_target_contains_yield(target: &AssignmentTarget) -> bool {
    match target {
        AssignmentTarget::Identifier { .. } => false,
        AssignmentTarget::CallExpression { call, .. } => expr_contains_yield(call),
        AssignmentTarget::Member {
            object, property, ..
        } => expr_contains_yield(object) || member_property_contains_yield(property),
        AssignmentTarget::ArrayPattern { elements, rest, .. } => {
            elements.iter().flatten().any(|element| {
                assignment_target_contains_yield(&element.target)
                    || element.default.as_ref().is_some_and(expr_contains_yield)
            }) || rest
                .as_deref()
                .is_some_and(assignment_target_contains_yield)
        }
        AssignmentTarget::ObjectPattern {
            properties, rest, ..
        } => {
            properties
                .iter()
                .any(assignment_target_property_contains_yield)
                || rest
                    .as_deref()
                    .is_some_and(assignment_target_contains_yield)
        }
    }
}

fn assignment_target_property_contains_yield(property: &AssignmentTargetProperty) -> bool {
    matches!(
        &property.key,
        AssignmentTargetPropertyKey::Computed(expr) if expr_contains_yield(expr)
    ) || assignment_target_contains_yield(&property.target)
        || property.default.as_ref().is_some_and(expr_contains_yield)
}

fn restricted_strict_arrow_parameter(name: &str) -> bool {
    matches!(name, "arguments" | "eval" | "yield")
}

fn reserved_arrow_parameter(name: &str, strict: bool) -> bool {
    if name == "enum" {
        return true;
    }
    strict
        && matches!(
            name,
            "implements" | "interface" | "package" | "private" | "protected" | "public" | "static"
        )
}

fn is_line_terminator(ch: char) -> bool {
    matches!(ch, '\n' | '\r' | '\u{2028}' | '\u{2029}')
}

/// Reports whether a token can begin an AssignmentExpression, used to decide
/// whether a bare `yield` has an operand. The closing punctuators and
/// statement separators below cannot begin an expression.
fn token_can_begin_assignment(kind: &TokenKind) -> bool {
    !matches!(
        kind,
        TokenKind::RightParen
            | TokenKind::RightBracket
            | TokenKind::RightBrace
            | TokenKind::Comma
            | TokenKind::Semicolon
            | TokenKind::Colon
            | TokenKind::Eof
            // A TemplateMiddle/TemplateTail closes the substitution it follows
            // (`${ yield }3${ ... }`): it continues the enclosing template, so a
            // bare `yield` before one has no operand.
            | TokenKind::TemplateMiddle(_)
            | TokenKind::TemplateTail(_)
    )
}
