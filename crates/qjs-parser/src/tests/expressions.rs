use qjs_ast::{
    AssignmentOp, AssignmentTarget, AssignmentTargetPropertyKey, BinaryOp, CallArgument, Expr,
    Stmt, UnaryOp, UpdateOp,
};

use crate::parse_script;

#[test]
fn parses_binary_precedence() {
    let script = parse_script("1 + 2 * 3;").expect("source should parse");
    let [Stmt::Expr(Expr::Binary { op, .. })] = script.body.as_slice() else {
        panic!("expected one binary expression statement");
    };
    assert_eq!(*op, BinaryOp::Add);
}

#[test]
fn parses_comparison_before_equality() {
    let script = parse_script("1 + 2 >= 3 === true;").expect("source should parse");
    let [Stmt::Expr(Expr::Binary { op, left, .. })] = script.body.as_slice() else {
        panic!("expected one binary expression statement");
    };
    assert_eq!(*op, BinaryOp::StrictEq);
    let Expr::Binary { op: left_op, .. } = left.as_ref() else {
        panic!("expected comparison on left side");
    };
    assert_eq!(*left_op, BinaryOp::Ge);

    let script = parse_script("'x' in object;").expect("source should parse");
    let [Stmt::Expr(Expr::Binary { op, .. })] = script.body.as_slice() else {
        panic!("expected one binary expression statement");
    };
    assert_eq!(*op, BinaryOp::In);

    let script = parse_script("object instanceof Constructor;").expect("source should parse");
    let [Stmt::Expr(Expr::Binary { op, .. })] = script.body.as_slice() else {
        panic!("expected one binary expression statement");
    };
    assert_eq!(*op, BinaryOp::Instanceof);
}

#[test]
fn parses_shift_and_bitwise_precedence() {
    let script = parse_script("1 | 2 ^ 3 & 4 === 4;").expect("source should parse");
    let [Stmt::Expr(Expr::Binary { op, right, .. })] = script.body.as_slice() else {
        panic!("expected one binary expression statement");
    };
    assert_eq!(*op, BinaryOp::BitwiseOr);
    let Expr::Binary { op: right_op, .. } = right.as_ref() else {
        panic!("expected bitwise xor on right side");
    };
    assert_eq!(*right_op, BinaryOp::BitwiseXor);

    let script = parse_script("1 + 2 << 3 < 30;").expect("source should parse");
    let [Stmt::Expr(Expr::Binary { op, left, .. })] = script.body.as_slice() else {
        panic!("expected one comparison expression statement");
    };
    assert_eq!(*op, BinaryOp::Lt);
    assert!(matches!(
        left.as_ref(),
        Expr::Binary {
            op: BinaryOp::Shl,
            ..
        }
    ));
}

#[test]
fn parses_exponentiation_as_right_associative() {
    let script = parse_script("2 ** 3 ** 2;").expect("source should parse");
    let [Stmt::Expr(Expr::Binary { op, right, .. })] = script.body.as_slice() else {
        panic!("expected one binary expression statement");
    };
    assert_eq!(*op, BinaryOp::Pow);
    assert!(matches!(
        right.as_ref(),
        Expr::Binary {
            op: BinaryOp::Pow,
            ..
        }
    ));
}

#[test]
fn parses_logical_precedence() {
    let script = parse_script("true || false && false;").expect("source should parse");
    let [Stmt::Expr(Expr::Binary { op, right, .. })] = script.body.as_slice() else {
        panic!("expected one binary expression statement");
    };
    assert_eq!(*op, BinaryOp::LogicalOr);
    let Expr::Binary { op: right_op, .. } = right.as_ref() else {
        panic!("expected logical and on right side");
    };
    assert_eq!(*right_op, BinaryOp::LogicalAnd);
}

#[test]
fn parses_nullish_coalescing_expression() {
    let script = parse_script("null ?? 1 ?? 2;").expect("source should parse");
    let [Stmt::Expr(Expr::Binary { op, left, .. })] = script.body.as_slice() else {
        panic!("expected one binary expression statement");
    };
    assert_eq!(*op, BinaryOp::NullishCoalescing);
    assert!(matches!(
        left.as_ref(),
        Expr::Binary {
            op: BinaryOp::NullishCoalescing,
            ..
        }
    ));
}

#[test]
fn rejects_unparenthesized_nullish_logical_mixing() {
    for source in [
        "0 && 0 ?? true;",
        "0 || 0 ?? true;",
        "0 ?? 0 && true;",
        "0 ?? 0 || true;",
        "(0) && 0 ?? true;",
        "0 ?? (0) || true;",
    ] {
        assert!(
            parse_script(source).is_err(),
            "source should be a syntax error: {source}"
        );
    }
}

#[test]
fn allows_parenthesized_nullish_logical_mixing() {
    for source in [
        "(0 && 0) ?? true;",
        "(0 || 0) ?? true;",
        "0 ?? (0 && true);",
        "0 ?? (0 || true);",
    ] {
        parse_script(source).expect("source should parse");
    }
}

#[test]
fn parses_conditional_expression_as_right_associative() {
    let script = parse_script("false ? 1 : true ? 2 : 3;").expect("source should parse");
    let [Stmt::Expr(Expr::Conditional { alternate, .. })] = script.body.as_slice() else {
        panic!("expected one conditional expression statement");
    };
    assert!(matches!(alternate.as_ref(), Expr::Conditional { .. }));
}

#[test]
fn allows_in_operator_in_conditional_consequent_within_for_init() {
    // A for-statement init is parsed [~In], but a conditional's consequent is
    // AssignmentExpression[+In], so `in` is allowed there.
    let script = parse_script("for (true ? 'x' in {} : 0; false; ) ;")
        .expect("conditional consequent should allow the `in` operator in a for init");
    let [Stmt::For { .. }] = script.body.as_slice() else {
        panic!("expected a for statement");
    };
}

#[test]
fn parses_sequence_expression() {
    let script = parse_script("a = 1, b = 2, b;").expect("source should parse");
    let [Stmt::Expr(Expr::Sequence { expressions, .. })] = script.body.as_slice() else {
        panic!("expected one sequence expression statement");
    };
    assert_eq!(expressions.len(), 3);
    assert!(matches!(expressions[0], Expr::Assignment { .. }));
    assert!(matches!(expressions[1], Expr::Assignment { .. }));
}
#[test]
fn parses_assignment_as_right_associative() {
    let script = parse_script("a = b = 1;").expect("source should parse");
    let [
        Stmt::Expr(Expr::Assignment {
            target, op, value, ..
        }),
    ] = script.body.as_slice()
    else {
        panic!("expected one assignment expression statement");
    };
    assert_eq!(*op, AssignmentOp::Assign);
    let AssignmentTarget::Identifier { name, .. } = target else {
        panic!("expected identifier assignment target");
    };
    assert_eq!(name, "a");
    let Expr::Assignment {
        target: inner_target,
        ..
    } = value.as_ref()
    else {
        panic!("expected nested assignment");
    };
    let AssignmentTarget::Identifier {
        name: inner_name, ..
    } = inner_target
    else {
        panic!("expected identifier assignment target");
    };
    assert_eq!(inner_name, "b");
}

#[test]
fn marks_parenthesized_identifier_assignment_targets() {
    let script = parse_script("(fn) = function() {};").expect("source should parse");
    let [
        Stmt::Expr(Expr::Assignment {
            target:
                AssignmentTarget::Identifier {
                    name,
                    parenthesized,
                    ..
                },
            ..
        }),
    ] = script.body.as_slice()
    else {
        panic!("expected parenthesized identifier assignment target");
    };
    assert_eq!(name, "fn");
    assert!(*parenthesized);
}

#[test]
fn parses_update_and_compound_assignment() {
    let script = parse_script(
            "++i; i++; i += 2; obj.count--; a <<= b; c >>= d; e >>>= f; g &= h; i ^= j; k |= l; m &&= n; o ||= p; q ??= r;",
        )
            .expect("source should parse");
    let [
        Stmt::Expr(Expr::Update {
            op: UpdateOp::Increment,
            prefix: true,
            ..
        }),
        Stmt::Expr(Expr::Update {
            op: UpdateOp::Increment,
            prefix: false,
            ..
        }),
        Stmt::Expr(Expr::Assignment {
            op: AssignmentOp::AddAssign,
            ..
        }),
        Stmt::Expr(Expr::Update {
            op: UpdateOp::Decrement,
            prefix: false,
            ..
        }),
        Stmt::Expr(Expr::Assignment {
            op: AssignmentOp::ShlAssign,
            ..
        }),
        Stmt::Expr(Expr::Assignment {
            op: AssignmentOp::ShrAssign,
            ..
        }),
        Stmt::Expr(Expr::Assignment {
            op: AssignmentOp::UShrAssign,
            ..
        }),
        Stmt::Expr(Expr::Assignment {
            op: AssignmentOp::BitwiseAndAssign,
            ..
        }),
        Stmt::Expr(Expr::Assignment {
            op: AssignmentOp::BitwiseXorAssign,
            ..
        }),
        Stmt::Expr(Expr::Assignment {
            op: AssignmentOp::BitwiseOrAssign,
            ..
        }),
        Stmt::Expr(Expr::Assignment {
            op: AssignmentOp::LogicalAndAssign,
            ..
        }),
        Stmt::Expr(Expr::Assignment {
            op: AssignmentOp::LogicalOrAssign,
            ..
        }),
        Stmt::Expr(Expr::Assignment {
            op: AssignmentOp::NullishAssign,
            ..
        }),
    ] = script.body.as_slice()
    else {
        panic!("expected update, compound assignment, and logical assignment statements");
    };
}

#[test]
fn rejects_bare_dynamic_import_keyword_in_expression_position() {
    assert!(parse_script("typeof import;").is_err());
    assert!(parse_script("function f() { return typeof import; }").is_err());
    assert!(parse_script("let f = () => typeof import;").is_err());

    parse_script("typeof import('specifier');")
        .expect("dynamic import call remains valid after typeof");
}

#[test]
fn rejects_invalid_assignment_target() {
    let error = parse_script("(1 + 2) = 3;").expect_err("assignment target should fail");
    assert_eq!(error.message, "invalid assignment target");
}

#[test]
fn sloppy_call_target_allowed_for_simple_and_compound_not_logical() {
    // AnnexB web-compat: a CallExpression is a valid sloppy assignment/update
    // target for `=`, compound `op=`, and update operators (the runtime then
    // throws a ReferenceError).
    for source in ["f() = 1;", "f() += 1;", "f() **= 1;", "f()++;", "--f();"] {
        parse_script(source)
            .unwrap_or_else(|error| panic!("`{source}` should parse in sloppy mode: {error:?}"));
    }
    // Logical assignment requires a ~simple~ target, so a call LHS is an early
    // SyntaxError even in sloppy mode.
    for source in ["f() &&= 1;", "f() ||= 1;", "f() ??= 1;"] {
        let error = parse_script(source)
            .expect_err("logical assignment to a call expression should be a parse error");
        assert_eq!(error.message, "invalid assignment target");
    }
}
#[test]
fn parses_unary_before_multiplicative() {
    let script = parse_script("-1 * !false;").expect("source should parse");
    let [Stmt::Expr(Expr::Binary { left, right, .. })] = script.body.as_slice() else {
        panic!("expected one binary expression");
    };
    assert!(matches!(
        left.as_ref(),
        Expr::Unary {
            op: UnaryOp::Minus,
            ..
        }
    ));
    assert!(matches!(
        right.as_ref(),
        Expr::Unary {
            op: UnaryOp::Not,
            ..
        }
    ));

    let script = parse_script("typeof missing;").expect("source should parse");
    let [Stmt::Expr(Expr::Unary { op, .. })] = script.body.as_slice() else {
        panic!("expected one unary expression");
    };
    assert_eq!(*op, UnaryOp::Typeof);

    let script = parse_script("void sideEffect;").expect("source should parse");
    let [Stmt::Expr(Expr::Unary { op, .. })] = script.body.as_slice() else {
        panic!("expected one unary expression");
    };
    assert_eq!(*op, UnaryOp::Void);

    let script = parse_script("delete object.key;").expect("source should parse");
    let [Stmt::Expr(Expr::Unary { op, .. })] = script.body.as_slice() else {
        panic!("expected one unary expression");
    };
    assert_eq!(*op, UnaryOp::Delete);

    let script = parse_script("this.value;").expect("source should parse");
    let [Stmt::Expr(Expr::Member { object, .. })] = script.body.as_slice() else {
        panic!("expected one member expression");
    };
    assert!(matches!(object.as_ref(), Expr::This { .. }));
}

#[test]
fn parses_destructuring_assignment_patterns() {
    let script = parse_script("[a, , b = 1, ...rest] = list;").expect("source should parse");
    let [Stmt::Expr(Expr::Assignment { target, op, .. })] = script.body.as_slice() else {
        panic!("expected one assignment expression statement");
    };
    assert_eq!(*op, AssignmentOp::Assign);
    let AssignmentTarget::ArrayPattern { elements, rest, .. } = target else {
        panic!("expected array assignment pattern");
    };
    assert_eq!(elements.len(), 3);
    assert!(elements[1].is_none(), "expected elision element");
    let element = elements[2].as_ref().expect("expected defaulted element");
    assert!(element.default.is_some(), "expected default initializer");
    assert!(
        matches!(
            rest.as_deref(),
            Some(AssignmentTarget::Identifier { name, .. }) if name == "rest"
        ),
        "expected identifier rest target"
    );

    let script = parse_script("({key, renamed: out.field, nested: {inner}, ...rest} = source);")
        .expect("source should parse");
    let [Stmt::Expr(Expr::Assignment { target, .. })] = script.body.as_slice() else {
        panic!("expected one assignment expression statement");
    };
    let AssignmentTarget::ObjectPattern {
        properties, rest, ..
    } = target
    else {
        panic!("expected object assignment pattern");
    };
    assert_eq!(properties.len(), 3);
    assert!(matches!(
        &properties[0].target,
        AssignmentTarget::Identifier { name, .. } if name == "key"
    ));
    assert!(matches!(
        &properties[1].target,
        AssignmentTarget::Member { .. }
    ));
    assert!(matches!(
        &properties[2].target,
        AssignmentTarget::ObjectPattern { .. }
    ));
    assert!(rest.is_some(), "expected object rest target");
}

#[test]
fn parses_computed_object_assignment_property_names() {
    let script = parse_script("({ [key()]: value, plain } = obj);").expect("source should parse");
    let [Stmt::Expr(Expr::Assignment { target, .. })] = script.body.as_slice() else {
        panic!("expected assignment expression");
    };
    let AssignmentTarget::ObjectPattern { properties, .. } = target else {
        panic!("expected object assignment pattern");
    };

    assert!(matches!(
        &properties[0].key,
        AssignmentTargetPropertyKey::Computed(Expr::Call { .. })
    ));
    assert_eq!(properties[1].key.as_literal(), Some("plain"));
}

#[test]
fn parses_in_inside_computed_object_accessor_names() {
    parse_script("for (obj = { get ['x' in empty]() { return 1; } }; ; ) break;")
        .expect("computed getter name may contain `in`");
    parse_script("for (obj = { set ['x' in empty](value) {} }; ; ) break;")
        .expect("computed setter name may contain `in`");
}

#[test]
fn validates_object_accessor_strict_bodies_and_parameters() {
    for source in [
        "void { get x() { \"use strict\"; public = 42; } };",
        "\"use strict\"; void { get x() { public = 42; } };",
        "void { set x(value) { \"use strict\"; public = 42; } };",
        "\"use strict\"; void { set x(value) { public = 42; } };",
        "void { set x(arguments) { \"use strict\"; } };",
        "void { set x(eval) { \"use strict\"; } };",
        "var o = { set m(a = 0) { \"use strict\"; } };",
    ] {
        parse_script(source).expect_err("object accessor strict early error should be rejected");
    }
}

#[test]
fn object_generator_method_resets_static_block_context() {
    parse_script(
        "var await = 0; class C { static { ({ *method(x = await) { return await; } }).method().next(); } }",
    )
    .expect("object generator methods are function boundaries inside static blocks");
}

#[test]
fn keeps_member_expressions_on_literal_starts_out_of_patterns() {
    let script = parse_script("[ {}[key] ] = value;").expect("source should parse");
    let [Stmt::Expr(Expr::Assignment { target, .. })] = script.body.as_slice() else {
        panic!("expected one assignment expression statement");
    };
    let AssignmentTarget::ArrayPattern { elements, .. } = target else {
        panic!("expected array assignment pattern");
    };
    let element = elements[0].as_ref().expect("expected member element");
    assert!(matches!(element.target, AssignmentTarget::Member { .. }));
}

#[test]
fn rejects_invalid_destructuring_assignments() {
    assert!(parse_script("[a, ...rest = 1] = list;").is_err());
    assert!(parse_script("[1] = list;").is_err());
    assert!(parse_script("({a} = source) , [b] += list;").is_err());
}

#[test]
fn rejects_strict_assignment_to_eval_or_arguments() {
    // Simple and compound assignment to `eval`/`arguments` is an early
    // SyntaxError in strict mode.
    assert!(parse_script("'use strict'; eval = 1;").is_err());
    assert!(parse_script("'use strict'; arguments = 1;").is_err());
    assert!(parse_script("'use strict'; eval += 1;").is_err());
    assert!(parse_script("'use strict'; arguments *= 2;").is_err());
    assert!(parse_script("'use strict'; public = 1;").is_err());
    assert!(parse_script("'use strict'; static += 1;").is_err());
    // Sloppy mode permits both.
    assert!(parse_script("eval = 1;").is_ok());
    assert!(parse_script("arguments += 1;").is_ok());
}

#[test]
fn rejects_strict_yield_identifier_references() {
    assert!(parse_script("'use strict'; yield;").is_err());
    assert!(parse_script("'use strict'; yield = 1;").is_err());
    assert!(parse_script("yield = 1;").is_ok());
}

#[test]
fn rejects_strict_destructuring_target_eval_or_arguments() {
    // `eval`/`arguments` are not valid simple targets inside a destructuring
    // assignment under strict mode.
    assert!(parse_script("'use strict'; [arguments] = [];").is_err());
    assert!(parse_script("'use strict'; [eval] = [];").is_err());
    assert!(parse_script("'use strict'; ({ a: arguments } = {});").is_err());
    assert!(parse_script("'use strict'; ({ arguments } = {});").is_err());
    assert!(parse_script("'use strict'; ({ eval = 1 } = {});").is_err());
    // Sloppy mode permits them.
    assert!(parse_script("[arguments] = [];").is_ok());
    assert!(parse_script("({ eval } = {});").is_ok());
}

#[test]
fn rejects_reserved_object_assignment_shorthand_targets() {
    assert!(parse_script("function* g() { 0, { yield } = {}; }").is_err());
    assert!(parse_script("'use strict'; 0, { yield } = {};").is_err());
    assert!(parse_script("var x = { bre\\u0061k } = { break: 42 };").is_err());
    assert!(parse_script("var x = { cl\\u0061ss = 1 } = { class: 42 };").is_err());
    assert!(parse_script("var x = { \\u0069mport } = { import: 42 };").is_err());
    assert!(parse_script("var x = { enum } = { enum: 42 };").is_err());
    assert!(parse_script("'use strict'; var x = { l\\u0065t } = { let: 42 };").is_err());
    assert!(
        parse_script("'use strict'; var x = { \\u0069mplements } = { implements: 42 };").is_err()
    );
    parse_script("var x = { l\\u0065t } = { let: 42 };")
        .expect("escaped let remains an identifier target in sloppy mode");
    parse_script("var target; ({ break: target } = { break: 42 });")
        .expect("reserved words remain valid explicit property names");
}

#[test]
fn object_shorthand_identifier_reference_rules() {
    // `let` is a contextual keyword: it is a valid shorthand IdentifierReference
    // in sloppy mode, and still works as a property/method name.
    parse_script("var let = 1; ({ let });").expect("`let` shorthand is valid in sloppy mode");
    parse_script("({ let: 1 });").expect("`let` stays a valid property name");
    parse_script("({ let() {} });").expect("`let` stays a valid method name");

    // A shorthand reads a binding, so a strict-mode reserved word as a shorthand
    // is an early SyntaxError (it would otherwise be a runtime ReferenceError).
    for name in [
        "implements",
        "interface",
        "package",
        "private",
        "protected",
        "public",
        "static",
    ] {
        assert!(
            parse_script(&format!("'use strict'; ({{ {name} }});")).is_err(),
            "strict-mode reserved `{name}` shorthand should be rejected"
        );
        // The same name stays valid as a sloppy shorthand and as a property name.
        parse_script(&format!("var {name} = 1; ({{ {name} }});"))
            .unwrap_or_else(|_| panic!("`{name}` shorthand is valid in sloppy mode"));
        parse_script(&format!("({{ {name}: 1 }});"))
            .unwrap_or_else(|_| panic!("`{name}` stays a valid property name"));
    }
    assert!(parse_script("'use strict'; ({ yield });").is_err());
    assert!(parse_script("'use strict'; ({ let });").is_err());
    assert!(parse_script("function* g() { ({ yield }); }").is_err());
    // A hard keyword is never a shorthand.
    assert!(parse_script("({ if });").is_err());
}

#[test]
fn rejects_tagged_template_in_optional_chain() {
    // A tagged template in the tail of an optional chain is a SyntaxError.
    assert!(parse_script("a?.b`t`;").is_err());
    assert!(parse_script("a?.b.c`t`;").is_err());
    assert!(parse_script("a?.b()`t`;").is_err());
    // Parentheses start a fresh chain, so the template is allowed; a chain with
    // no optional link is unaffected.
    assert!(parse_script("(a?.b)`t`;").is_ok());
    assert!(parse_script("a.b`t`;").is_ok());
}

#[test]
fn parses_nested_new_expression() {
    // `new NewExpression`: the operand of `new` may itself be a `new`.
    assert!(parse_script("new new F();").is_ok());
    assert!(parse_script("new new F;").is_ok());
    assert!(parse_script("new new B(1)(2);").is_ok());
}

#[test]
fn tagged_template_binds_inside_new_callee() {
    let script = parse_script("new tag`template`;").expect("source should parse");
    let [
        Stmt::Expr(Expr::New {
            callee, arguments, ..
        }),
    ] = script.body.as_slice()
    else {
        panic!("expected one new expression statement");
    };
    assert!(matches!(callee.as_ref(), Expr::TaggedTemplate { .. }));
    assert!(arguments.is_empty());

    let script = parse_script("new tag`template`(argument);").expect("source should parse");
    let [
        Stmt::Expr(Expr::New {
            callee, arguments, ..
        }),
    ] = script.body.as_slice()
    else {
        panic!("expected one new expression statement");
    };
    assert!(matches!(callee.as_ref(), Expr::TaggedTemplate { .. }));
    assert!(
        matches!(arguments.as_slice(), [CallArgument::Expr(Expr::Identifier { name, .. })] if name == "argument")
    );
}

#[test]
fn nested_literals_parse_once_and_patterns_still_need_their_equals() {
    // Every level of this literal used to be parsed as an assignment pattern
    // first, doubling the work per level of nesting.
    let depth = 12;
    let source = format!("var x = {}1{};", "[{a: ".repeat(depth), "}]".repeat(depth));
    let started = std::time::Instant::now();
    parse_script(&source).expect("a deeply nested literal parses");
    assert!(started.elapsed() < std::time::Duration::from_secs(2));

    for source in [
        "[a, [b, {c}]] = [1, [2, {c: 3}]];",
        "({a, b: [c]} = obj);",
        "[x.y, z[0]] = w;",
        "for (;;) [a] = b;",
    ] {
        let script = parse_script(source).expect(source);
        assert!(
            matches!(
                &script.body[0],
                Stmt::Expr(Expr::Assignment { target, .. })
                    if !matches!(target, AssignmentTarget::Identifier { .. })
            ) || source.starts_with("for"),
            "{source}"
        );
    }
    // A literal with a member continuation is a reference, not a pattern.
    let script = parse_script("[x][0] = 1;").expect("a member target parses");
    assert!(matches!(
        &script.body[0],
        Stmt::Expr(Expr::Assignment {
            target: AssignmentTarget::Member { .. },
            ..
        })
    ));
    // Comparing literals is not an assignment.
    assert!(matches!(
        &parse_script("[a] == [b];")
            .expect("a comparison parses")
            .body[0],
        Stmt::Expr(Expr::Binary { .. })
    ));
}

#[test]
fn pathological_nesting_returns_parse_error_without_stack_overflow() {
    let cases = [
        format!("{}1{}", "(".repeat(5000), ")".repeat(5000)),
        format!("{}{}", "[".repeat(5000), "]".repeat(5000)),
        format!("{}{}", "{".repeat(5000), "}".repeat(5000)),
        format!("({}1{})", "{a:".repeat(5000), "}".repeat(5000)),
        format!("{}0", "!".repeat(10000)),
        format!("{}1", "()=>".repeat(2000)),
        format!("let {}x{} = 1;", "[".repeat(2000), "]".repeat(2000)),
        format!("let {} = 1;", "{a:".repeat(2000) + "x" + &"}".repeat(2000)),
        format!("{}x{} = 1;", "[".repeat(2000), "]".repeat(2000)),
        format!("({} = 1);", "{a:".repeat(2000) + "x" + &"}".repeat(2000)),
        format!("({}{} => 1)", "[".repeat(2000), "]".repeat(2000)),
        format!("for ({}x{} of y) {{}}", "[".repeat(2000), "]".repeat(2000)),
        format!("{}1", "2**".repeat(2000)),
        format!("{};", "if(1)".repeat(2000)),
        format!("{}`x`{}", "`${".repeat(1500), "}`".repeat(1500)),
    ];

    for source in &cases {
        let error = parse_script(source).expect_err("deep nesting must fail cleanly");
        assert!(
            error.message.contains("nesting depth"),
            "unexpected error message: {}",
            error.message
        );
        assert!(crate::parse_eval_script(source).is_err());
        assert!(crate::parse_dynamic_function_script(source).is_err());
        assert!(crate::parse_module(source).is_err());
    }
}

#[test]
fn parse_with_options_respects_external_stack_window() {
    let marker = 0u8;
    let anchor = std::ptr::from_ref(&marker) as usize;
    let options = crate::ParseOptions {
        mode: crate::ParseMode::Script,
        stack_window: Some(crate::StackWindow {
            anchor,
            max_bytes: 1,
        }),
    };
    let error = crate::parse_with_options("((((1))))", options)
        .expect_err("tight external stack window must reject parsing");
    assert!(
        error.is_stack_overflow(),
        "expected is_stack_overflow(), got: {}",
        error.message
    );

    let module_error = crate::parse_with_options(
        "export const x = ((((1))));",
        crate::ParseOptions {
            mode: crate::ParseMode::Module,
            stack_window: Some(crate::StackWindow {
                anchor,
                max_bytes: 1,
            }),
        },
    )
    .expect_err("tight external stack window must reject module parsing");
    assert!(module_error.is_stack_overflow());
}
