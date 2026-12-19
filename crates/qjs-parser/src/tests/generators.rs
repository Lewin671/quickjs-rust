use qjs_ast::{ClassElement, Expr, MethodKind, ObjectPropertyKind, Stmt};

use crate::parse_script;

/// Extracts the single function declaration from a parsed script.
fn sole_function_decl(source: &str) -> (bool, Vec<Stmt>) {
    let script = parse_script(source).expect("source should parse");
    let [
        Stmt::FunctionDecl {
            is_generator, body, ..
        },
    ] = script.body.as_slice()
    else {
        panic!("expected a single function declaration");
    };
    (*is_generator, body.clone())
}

/// Extracts the single expression statement's expression.
fn sole_expr(source: &str) -> Expr {
    let script = parse_script(source).expect("source should parse");
    let [Stmt::Expr(expr)] = script.body.as_slice() else {
        panic!("expected a single expression statement");
    };
    expr.clone()
}

#[test]
fn parses_generator_declaration() {
    let (is_generator, body) = sole_function_decl("function* gen() { yield 1; }");
    assert!(is_generator);
    assert!(matches!(
        body.as_slice(),
        [Stmt::Expr(Expr::Yield {
            delegate: false,
            argument: Some(_),
            ..
        })]
    ));
}

#[test]
fn non_generator_declaration_flag_is_false() {
    let (is_generator, _) = sole_function_decl("function plain() { return 1; }");
    assert!(!is_generator);
}

#[test]
fn parses_named_generator_expression() {
    let expr = sole_expr("(function* gen() { yield 1; });");
    let Expr::Function {
        is_generator,
        constructable,
        name,
        ..
    } = &expr
    else {
        panic!("expected generator function expression");
    };
    assert!(*is_generator);
    assert!(!*constructable, "generators are not constructable");
    assert_eq!(name.as_deref(), Some("gen"));
}

#[test]
fn parses_anonymous_generator_expression() {
    let expr = sole_expr("(function* () { yield; });");
    let Expr::Function {
        is_generator, name, ..
    } = &expr
    else {
        panic!("expected generator function expression");
    };
    assert!(*is_generator);
    assert_eq!(name.as_deref(), None);
}

#[test]
fn parses_object_generator_method() {
    let expr = sole_expr("({ *gen() { yield 1; } });");
    let Expr::Object { properties, .. } = &expr else {
        panic!("expected object literal");
    };
    assert_eq!(properties.len(), 1);
    assert_eq!(properties[0].kind, ObjectPropertyKind::Data);
    let Expr::Function { is_generator, .. } = &properties[0].value else {
        panic!("expected method value to be a function");
    };
    assert!(*is_generator);
}

#[test]
fn parses_class_generator_methods() {
    let script =
        parse_script("class C { *m() { yield 1; } static *s() { yield 2; } *#p() { yield 3; } }")
            .expect("source should parse");
    let [Stmt::ClassDecl { body, .. }] = script.body.as_slice() else {
        panic!("expected class declaration");
    };
    let generators: Vec<bool> = body
        .elements
        .iter()
        .filter_map(|element| match element {
            ClassElement::Method(member) => {
                let Expr::Function { is_generator, .. } = &member.value else {
                    panic!("expected method function value");
                };
                assert_eq!(member.kind, MethodKind::Method);
                Some(*is_generator)
            }
            ClassElement::Field(_) | ClassElement::StaticBlock(_) => None,
        })
        .collect();
    assert_eq!(generators, [true, true, true]);
}

#[test]
fn yield_precedence_forms() {
    // Bare yield with no operand before the closing brace.
    let (_, body) = sole_function_decl("function* g() { yield; }");
    assert!(matches!(
        body.as_slice(),
        [Stmt::Expr(Expr::Yield {
            argument: None,
            delegate: false,
            ..
        })]
    ));

    // yield with an operand.
    let (_, body) = sole_function_decl("function* g() { yield x; }");
    assert!(matches!(
        body.as_slice(),
        [Stmt::Expr(Expr::Yield {
            argument: Some(_),
            delegate: false,
            ..
        })]
    ));

    // yield* delegation always carries an operand.
    let (_, body) = sole_function_decl("function* g() { yield* x; }");
    assert!(matches!(
        body.as_slice(),
        [Stmt::Expr(Expr::Yield {
            argument: Some(_),
            delegate: true,
            ..
        })]
    ));
}

#[test]
fn yield_is_assignment_expression() {
    // `x = yield`: the yield is the assigned value, not vice versa.
    let (_, body) = sole_function_decl("function* g() { x = yield; }");
    let [Stmt::Expr(Expr::Assignment { value, .. })] = body.as_slice() else {
        panic!("expected assignment with yield value");
    };
    assert!(matches!(value.as_ref(), Expr::Yield { argument: None, .. }));
}

#[test]
fn yield_is_valid_in_object_spread_expression() {
    let (_, body) = sole_function_decl("function* g() { return { ...yield }; }");
    let [
        Stmt::Return {
            argument: Some(Expr::Object { properties, .. }),
            ..
        },
    ] = body.as_slice()
    else {
        panic!("expected return of object literal");
    };
    assert_eq!(properties[0].kind, ObjectPropertyKind::Spread);
    assert!(matches!(properties[0].value, Expr::Yield { .. }));
}

#[test]
fn yield_nests_right_associatively() {
    // `yield yield 1` parses as `yield (yield 1)`.
    let (_, body) = sole_function_decl("function* g() { yield yield 1; }");
    let [
        Stmt::Expr(Expr::Yield {
            argument: Some(inner),
            delegate: false,
            ..
        }),
    ] = body.as_slice()
    else {
        panic!("expected nested yield");
    };
    assert!(matches!(
        inner.as_ref(),
        Expr::Yield {
            argument: Some(_),
            delegate: false,
            ..
        }
    ));
}

#[test]
fn yield_no_line_terminator_before_star() {
    // A line terminator between `yield` and `*` is a syntax error.
    assert!(parse_script("function* g() { yield\n* x; }").is_err());
}

#[test]
fn yield_before_newline_has_no_operand() {
    // ASI-like rule: a line terminator after `yield` ends the operand-less form,
    // so the following expression is a separate statement.
    let (_, body) = sole_function_decl("function* g() { yield\nx; }");
    assert!(matches!(
        body.as_slice(),
        [
            Stmt::Expr(Expr::Yield { argument: None, .. }),
            Stmt::Expr(Expr::Identifier { .. }),
        ]
    ));
}

#[test]
fn yield_is_identifier_in_sloppy_non_generator_code() {
    // Outside a generator, in sloppy mode, `yield` is a normal identifier.
    let script = parse_script("var yield = 1; yield;").expect("sloppy yield identifier parses");
    let [
        Stmt::VarDecl { .. },
        Stmt::Expr(Expr::Identifier { name, .. }),
    ] = script.body.as_slice()
    else {
        panic!("expected var declaration then yield identifier reference");
    };
    assert_eq!(name, "yield");

    // Inside a non-generator function nested in a generator, `yield` is again an
    // identifier (the inner function resets the yield context).
    let script = parse_script("function* g() { function inner() { return yield; } }")
        .expect("nested non-generator function should reset yield context");
    assert!(matches!(
        script.body.as_slice(),
        [Stmt::FunctionDecl { .. }]
    ));
}

#[test]
fn function_expression_named_yield_is_allowed_inside_generator() {
    // A non-generator function expression's own-name binding is in the
    // `[~Yield]` context, so `yield` is a legal name even when the expression
    // appears inside a generator body.
    parse_script("function* g() { (function yield() {}); }")
        .expect("function-expression name `yield` is valid inside a generator");
    // The enclosing generator still rejects a generator-function *declaration*
    // named `yield`, which is checked in the enclosing (`[+Yield]`) context.
    assert!(
        parse_script("function* g() { function yield() {} }").is_err(),
        "function declaration named `yield` is rejected inside a generator"
    );
}

#[test]
fn yield_is_reserved_in_strict_nested_function_inside_class_generator_method() {
    assert!(
        parse_script("class C { *m() { function inner() { yield = 1; } } }").is_err(),
        "class method strictness makes yield a reserved identifier in nested functions"
    );
}

#[test]
fn yield_in_arrow_inside_generator_is_yield_expression() {
    // Arrows inherit the enclosing generator's yield context.
    let (_, body) = sole_function_decl("function* g() { var f = () => yield 1; }");
    let [Stmt::VarDecl { declarations, .. }] = body.as_slice() else {
        panic!("expected var declaration of arrow function");
    };
    let Some(Expr::Function {
        body: arrow_body,
        is_generator,
        ..
    }) = &declarations[0].init
    else {
        panic!("expected arrow function initializer");
    };
    assert!(!is_generator, "arrows are never generators themselves");
    assert!(matches!(
        arrow_body.as_slice(),
        [Stmt::Return {
            argument: Some(Expr::Yield {
                argument: Some(_),
                ..
            }),
            ..
        }]
    ));
}

#[test]
fn yield_in_generator_parameter_default_is_error() {
    assert!(
        parse_script("function* g(a = yield) {}").is_err(),
        "yield in a generator parameter default is an early error"
    );
}

#[test]
fn yield_in_arrow_parameter_default_inside_generator_is_error() {
    assert!(
        parse_script("function* g() { (x = yield) => {}; }").is_err(),
        "arrow parameters inherit the surrounding generator yield context"
    );
    parse_script("(x = yield) => x;").expect("yield is an identifier outside generators");
}

#[test]
fn yield_identifier_reference_in_generator_is_error() {
    assert!(parse_script("function* g() { void yield; }").is_err());
    assert!(parse_script("function* g() { void yi\\u0065ld; }").is_err());
    assert!(parse_script("class C { *#g() { void yield; } }").is_err());
    assert!(parse_script("class C { static *#g() { void yi\\u0065ld; } }").is_err());
}

#[test]
fn strict_generator_named_yield_is_error() {
    assert!(parse_script("\"use strict\"; function* yield() {}").is_err());
    assert!(parse_script("\"use strict\"; (function* yield() {});").is_err());
}

#[test]
fn generator_expression_named_yield_is_error_even_in_sloppy() {
    // A generator *expression*'s own name uses `[+Yield]`, so `yield` is never
    // a legal name regardless of strict mode.
    assert!(parse_script("(function* yield() {});").is_err());
}

#[test]
fn function_named_yield_nested_in_generator_is_error() {
    // The enclosing Yield context bans `yield` as a binding name, including for
    // nested ordinary function declarations.
    assert!(parse_script("function* g() { function yield() {} }").is_err());
}

#[test]
fn yield_as_label_in_generator_is_error() {
    assert!(parse_script("function* g() { yield: 1; }").is_err());
    // `yield` is also reserved as a label in strict mode.
    assert!(parse_script("\"use strict\"; yield: 1;").is_err());
    // In sloppy non-generator code, `yield` is a valid label.
    assert!(parse_script("yield: 1;").is_ok());
    assert!(parse_script("function f() { yield: 1; }").is_ok());
}

#[test]
fn class_constructor_may_not_be_generator() {
    assert!(parse_script("class C { *constructor() {} }").is_err());
}

#[test]
fn accessors_may_not_be_generators() {
    // `get`/`set` cannot be combined with a generator marker; `*get` treats
    // `get` as the method name, so this is a plain generator method named `get`.
    let script = parse_script("({ *get() { yield 1; } });").expect("source should parse");
    let [Stmt::Expr(Expr::Object { properties, .. })] = script.body.as_slice() else {
        panic!("expected object literal");
    };
    let Expr::Function {
        is_generator, name, ..
    } = &properties[0].value
    else {
        panic!("expected method function value");
    };
    assert!(*is_generator);
    assert_eq!(name.as_deref(), Some("get"));
}
