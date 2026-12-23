use crate::{Value, eval};

#[test]
fn evaluates_arithmetic() {
    assert_eq!(eval("1 + 2 * 3;"), Ok(Value::number(7.0)));
    assert_eq!(eval("0x10 + 0b11 + 0o7;"), Ok(Value::number(26.0)));
    assert_eq!(eval("0Xf + 0B10 + 0O10;"), Ok(Value::number(25.0)));
    assert_eq!(eval("1e3 + 1E+2 + 1e-1 + .5e1;"), Ok(Value::number(1105.1)));
    assert_eq!(
        eval("1_000 + 0x1_0 + 0b10_1 + 0o7_7 + 1_2.3_4 + 1e1_0;"),
        Ok(Value::number(10_000_001_096.34))
    );
    assert_eq!(eval("true + true;"), Ok(Value::number(2.0)));
    assert_eq!(eval("true * 2;"), Ok(Value::number(2.0)));
    assert_eq!(eval("2 ** 3;"), Ok(Value::number(8.0)));
    assert_eq!(eval("2 ** 3 ** 2;"), Ok(Value::number(512.0)));
    assert_eq!(eval("3 * 2 ** 3;"), Ok(Value::number(24.0)));
    assert_eq!(eval("2 ** -1 * 2;"), Ok(Value::number(1.0)));
}

#[test]
fn exponentiation_operator_handles_nan_and_unit_base_infinity() {
    // Number::exponentiate: a base of magnitude 1 with an infinite exponent,
    // or any NaN exponent, yields NaN even though IEEE pow would return 1.
    // The `**` operator's runtime fast path must match Math.pow here.
    assert_eq!(
        eval("Number.isNaN(1 ** Infinity);"),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval("Number.isNaN((-1) ** Infinity);"),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval("Number.isNaN(1 ** -Infinity);"),
        Ok(Value::boolean(true))
    );
    assert_eq!(eval("Number.isNaN(1 ** NaN);"), Ok(Value::boolean(true)));
    assert_eq!(
        eval("Number.isNaN(Math.pow(-1, Infinity));"),
        Ok(Value::boolean(true))
    );
    // Ordinary cases are unaffected.
    assert_eq!(eval("2 ** 10;"), Ok(Value::number(1024.0)));
    assert_eq!(
        eval("Math.pow(2, 0.5) === Math.SQRT2;"),
        Ok(Value::boolean(true))
    );
}

#[test]
fn evaluates_loose_equality_edge_cases() {
    assert_eq!(
        eval(
            "[
               0n == undefined,
               undefined == 0n,
               1n == null,
               null == 1n,
               0n == Symbol('1'),
               Symbol('1') == 0n
             ].join(':');"
        ),
        Ok(Value::string(
            "false:false:false:false:false:false".to_owned().into()
        ))
    );
    assert_eq!(
        eval(
            "[
               1n == Number.MAX_VALUE,
               Number.MAX_VALUE == 1n,
               0xfffffffffffff7ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffn == Number.MAX_VALUE,
               0xfffffffffffff800000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000n == Number.MAX_VALUE,
               Number.MAX_VALUE == 0xfffffffffffff800000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000000001n
             ].join(':');"
        ),
        Ok(Value::string("false:false:false:true:false".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let y = {};
             let retVal;
             y[Symbol.toPrimitive] = function() { return retVal; };
             retVal = 86;
             let a = [0 == y, 86 == y];
             retVal = 'str';
             a.push(0 == y, 'str' == y);
             retVal = Symbol.toPrimitive;
             a.push(0 == y, Symbol.toPrimitive == y);
             a.join(':');"
        ),
        Ok(Value::string(
            "false:true:false:true:false:true".to_owned().into()
        ))
    );
}

#[test]
fn binary_coercion_uses_callback_cells_and_shared_realm() {
    assert_eq!(
        eval(
            "var realmValue = 1; \
             function outer() { \
               let captured = 2; \
               let operand = { valueOf() { captured = 7; realmValue = 9; return 3; } }; \
               return (operand + 4) + ':' + captured + ':' + realmValue; \
             } \
             outer();"
        ),
        Ok(Value::string("7:7:9".to_owned().into()))
    );
}

#[test]
fn evaluates_bitwise_and_shift_expressions() {
    assert_eq!(eval("5 & 3;"), Ok(Value::number(1.0)));
    assert_eq!(eval("5 | 2;"), Ok(Value::number(7.0)));
    assert_eq!(eval("5 ^ 3;"), Ok(Value::number(6.0)));
    assert_eq!(eval("2 << 3;"), Ok(Value::number(16.0)));
    assert_eq!(eval("-8 >> 1;"), Ok(Value::number(-4.0)));
    assert_eq!(eval("-1 >>> 0;"), Ok(Value::number(4_294_967_295.0)));
    assert_eq!(eval("~false;"), Ok(Value::number(-1.0)));
    assert_eq!(eval("1 + 2 << 3;"), Ok(Value::number(24.0)));
    assert!(matches!(
        (eval("(function() { return 1; }) * {};")).as_ref().map(|v| v.view()),
        Ok(crate::ValueView::Number(value)) if value.is_nan()
    ));
    assert!(matches!(
        (eval("({}) * (function() { return 1; });")).as_ref().map(|v| v.view()),
        Ok(crate::ValueView::Number(value)) if value.is_nan()
    ));
}

#[test]
fn evaluates_string_addition() {
    assert_eq!(eval("'x' + 1;"), Ok(Value::string("x1".to_owned().into())));
    assert_eq!(eval("`x` + 1;"), Ok(Value::string("x1".to_owned().into())));
    assert_eq!(eval("`` + `x`;"), Ok(Value::string("x".to_owned().into())));
    assert_eq!(
        eval(r#""\x41" + "\u0042" + "\u{43}" + "\A";"#),
        Ok(Value::string("ABCA".to_owned().into()))
    );
    assert_eq!(
        eval("\"a\\\nb\";"),
        Ok(Value::string("ab".to_owned().into()))
    );
    assert_eq!(eval("1 + 'x';"), Ok(Value::string("1x".to_owned().into())));
    assert_eq!(
        eval("'x' + true;"),
        Ok(Value::string("xtrue".to_owned().into()))
    );
    assert_eq!(
        eval("'x' + null;"),
        Ok(Value::string("xnull".to_owned().into()))
    );
    assert_eq!(
        eval("'x' + undefined;"),
        Ok(Value::string("xundefined".to_owned().into()))
    );
    assert_eq!(
        eval("'x' + { valueOf: function() { return 2; } };"),
        Ok(Value::string("x2".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let object = {}; object[Symbol.toPrimitive] = function(hint) { return hint; }; String(object) + ':' + (+object) + ':' + (object + '');"
        ),
        Ok(Value::string("string:NaN:default".to_owned().into()))
    );
    assert!(
        eval(
            "let object = {}; object[Symbol.toPrimitive] = function() { return {}; }; object + '';"
        )
        .is_err()
    );
    assert!(eval("let object = {}; object[Symbol.toPrimitive] = 1; object + '';").is_err());
    assert_eq!(
        eval("({ valueOf: function() { return 2; } }) + 3;"),
        Ok(Value::number(5.0))
    );
    assert_eq!(
        eval("let date = new Date(0); date + 0 === date.toString() + '0';"),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(
            "let caught = false; try { 'str' + { valueOf: String.prototype.valueOf }; } catch (error) { caught = error instanceof TypeError; } caught;"
        ),
        Ok(Value::boolean(true))
    );
}

#[test]
fn accumulates_string_concatenation_in_place() {
    // The string `+` path appends the right operand onto the left operand's
    // buffer instead of allocating a fresh `len(left) + len(right)` string.
    // Exercise a `s += chunk` accumulation with mixed operand types to confirm
    // the reused buffer still produces the spec-correct result.
    assert_eq!(
        eval("let s = ''; for (let i = 0; i < 5; i++) { s += 'ab'; s += i; s += true; } s;"),
        Ok(Value::string(
            "ab0trueab1trueab2trueab3trueab4true".to_owned().into()
        ))
    );
    // A non-string left operand promoted by a string right operand must not be
    // corrupted by the in-place append.
    assert_eq!(
        eval("let s = 1; s = s + 'x'; s += 2; s;"),
        Ok(Value::string("1x2".to_owned().into()))
    );
    // A JavaScript alias must retain the immutable pre-assignment value even
    // when the binding itself can reuse its allocation.
    assert_eq!(
        eval("let s = 'a'; let old = s; s += 'b'; old + ':' + s;"),
        Ok(Value::string("a:ab".to_owned().into()))
    );
    // The compound-assignment reference and left value are fixed before the
    // RHS runs. If the RHS rebinds the target, the final store still uses the
    // original left value rather than appending to the intervening value.
    assert_eq!(
        eval(
            "let s = 'a'; function rhs() { s = 'changed'; return 'c'; } let result = s += rhs(); result + ':' + s;"
        ),
        Ok(Value::string("ac:ac".to_owned().into()))
    );
    // Captured global bindings and their global-object mirrors take the same
    // general append path; an old alias remains unchanged.
    assert_eq!(
        eval(
            "var s = 'a'; var old = s; function append(v) { return s += v; } var result = append('b'); old + ':' + result + ':' + s + ':' + globalThis.s;"
        ),
        Ok(Value::string("a:ab:ab:ab".to_owned().into()))
    );
    // Object operands retain ordinary ToPrimitive ordering and side effects.
    assert_eq!(
        eval(
            "let calls = 0; let s = 'a'; s += { toString() { calls++; return 'b'; } }; s + ':' + calls;"
        ),
        Ok(Value::string("ab:1".to_owned().into()))
    );
    // Failed or ignored stores must not leave a temporarily detached binding
    // behind. The RHS is still evaluated before const/read-only rejection.
    assert_eq!(
        eval(
            "let calls = 0; function suffix() { calls++; return 'b'; } const s = 'a'; let caught = false; try { s += suffix(); } catch (error) { caught = error instanceof TypeError; } caught + ':' + calls + ':' + s;"
        ),
        Ok(Value::string("true:1:a".to_owned().into()))
    );
    assert_eq!(
        eval(
            "var s = 'a'; Object.defineProperty(globalThis, 's', { writable: false }); function append(v) { return s += v; } var result = append('b'); result + ':' + s;"
        ),
        Ok(Value::string("ab:a".to_owned().into()))
    );
}

#[test]
fn discarded_compound_assignment_keeps_its_observable_effects() {
    // A compound assignment in statement position is compiled without its
    // value. The store, the coercion order, and every alias must still behave
    // exactly as they do where the value is used.
    assert_eq!(
        eval(
            "function run() { var s = ''; for (var i = 0; i < 4; i++) { s += 'ab'; } return s; } run();"
        ),
        Ok(Value::string("abababab".to_owned().into()))
    );
    assert_eq!(
        eval("function run() { var s = 'a'; var old = s; s += 'b'; return old + ':' + s; } run();"),
        Ok(Value::string("a:ab".to_owned().into()))
    );
    // The value is still produced where something reads it.
    assert_eq!(
        eval("function run() { var s = 1; var r = (s += 2); return r + ':' + s; } run();"),
        Ok(Value::string("3:3".to_owned().into()))
    );
    // Arithmetic compounds, coercion side effects, and error paths are
    // unchanged by dropping the value.
    assert_eq!(
        eval("function run() { var n = 10; n -= 3; n *= 2; n %= 9; n **= 2; return n; } run();"),
        Ok(Value::number(25.0))
    );
    assert_eq!(
        eval(
            "function run() { var calls = 0; var s = 'a'; s += { toString: function () { calls++; return 'b'; } }; return s + ':' + calls; } run();"
        ),
        Ok(Value::string("ab:1".to_owned().into()))
    );
    assert_eq!(
        eval(
            "function run() { const s = 'a'; try { s += 'b'; } catch (error) { return 'caught:' + s; } return 'none'; } run();"
        ),
        Ok(Value::string("caught:a".to_owned().into()))
    );
    // A closure over the target observes the assignment, and a captured alias
    // taken before it keeps the old string.
    assert_eq!(
        eval(
            "function run() { var s = 'a'; var read = function () { return s; }; var old = read(); s += 'b'; return old + ':' + read(); } run();"
        ),
        Ok(Value::string("a:ab".to_owned().into()))
    );
    // The short-circuiting compounds keep their existing lowering.
    assert_eq!(
        eval(
            "function run() { var a = 0; a ||= 5; var b = 1; b &&= 7; var c = null; c ??= 9; return a + ':' + b + ':' + c; } run();"
        ),
        Ok(Value::string("5:7:9".to_owned().into()))
    );
}

#[test]
fn evaluates_template_literal_substitutions() {
    assert_eq!(
        eval("let name = 'quickjs'; `hello ${name}`;"),
        Ok(Value::string("hello quickjs".to_owned().into()))
    );
    assert_eq!(
        eval("`${1 + 2}:${true}:${null}:${undefined}`;"),
        Ok(Value::string("3:true:null:undefined".to_owned().into()))
    );
    assert_eq!(
        eval("`${{ value: 7 }.value}`;"),
        Ok(Value::string("7".to_owned().into()))
    );
    assert_eq!(
        eval("`escaped \\${name}`;"),
        Ok(Value::string("escaped ${name}".to_owned().into()))
    );
}

#[test]
fn evaluates_legacy_octal_escapes_inside_template_expressions() {
    assert_eq!(
        eval("`${'\\07'}`;"),
        Ok(Value::string("\u{0007}".to_owned().into()))
    );
}

#[test]
fn evaluates_annex_b_numeric_literals() {
    assert_eq!(eval("00 + 01 + 07 + 010 + 077;"), Ok(Value::number(79.0)));
    assert_eq!(eval("08 + 09;"), Ok(Value::number(17.0)));
    assert!(eval("\"use strict\"; 010;").is_err());
    assert!(eval("\"use strict\"; 08;").is_err());
    assert!(eval("function f() { 'use strict'; return eval('010;'); } f();").is_err());
    assert_eq!(
        eval("function f() { 'use strict'; let indirect = eval; return indirect('010;'); } f();"),
        Ok(Value::number(8.0))
    );
}

#[test]
fn template_literal_substitutions_to_string_before_next_expression() {
    assert_eq!(
        eval(
            "let log = ''; let first = { toString: function() { log += 'a'; return 'A'; } }; let second = { toString: function() { log += 'b'; return 'B'; } }; `${first}${second}` + ':' + log;"
        ),
        Ok(Value::string("AB:ab".to_owned().into()))
    );
}

#[test]
fn evaluates_tagged_template_literals() {
    assert_eq!(
        eval(
            "function tag(strings, a, b) { return strings[0] + ':' + strings[1] + ':' + strings.raw[1] + ':' + a + ':' + b; } tag`a ${1 + 1} \\n${3} b`;"
        ),
        Ok(Value::string("a : \n: \\n:2:3".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let object = { prefix: 'p', tag: function(strings, value) { return this.prefix + ':' + strings[0] + ':' + strings.raw[0] + ':' + value; } }; object.tag`\\t${4}`;"
        ),
        Ok(Value::string("p:\t:\\t:4".to_owned().into()))
    );
    assert_eq!(
        eval("function tag(strings) { return strings[0] + ':' + strings.raw[0]; } tag`plain`;"),
        Ok(Value::string("plain:plain".to_owned().into()))
    );
}

#[test]
fn member_tagged_template_resolves_tag_before_substitutions() {
    assert_eq!(
        eval("let ran = false; let o = {}; try { o.m`${ran = true}`; } catch (e) {} ran;"),
        Ok(Value::boolean(false))
    );
}

#[test]
fn tagged_template_invalid_escape_sequences_have_undefined_cooked_segments() {
    assert_eq!(
        eval(
            r#"
            let log = [];
            function tag(strings) {
                log.push(strings[0] === undefined);
                log.push(strings.raw[0]);
            }
            tag`\01`;
            tag`\1`;
            tag`\8`;
            tag`\9`;
            tag`\xg`;
            tag`\xAg`;
            tag`\u0`;
            tag`\u0g`;
            tag`\u00g`;
            tag`\u000g`;
            tag`\u{g`;
            tag`\u{0`;
            tag`\u{10FFFFF}`;
            log.join('|');
            "#
        ),
        Ok(Value::string(
            "true|\\01|true|\\1|true|\\8|true|\\9|true|\\xg|true|\\xAg|true|\\u0|true|\\u0g|true|\\u00g|true|\\u000g|true|\\u{g|true|\\u{0|true|\\u{10FFFFF}"
                .to_owned()
                .into()
        ))
    );
    assert_eq!(
        eval(
            r#"
            ((strings, value) => [
                strings[0] === undefined,
                strings.raw[0],
                value,
                strings[1],
                strings.raw[1],
            ].join('|'))`\u{10FFFFF}${'inner'}right`;
            "#
        ),
        Ok(Value::string(
            "true|\\u{10FFFFF}|inner|right|right".to_owned().into()
        ))
    );
}

#[test]
fn tagged_template_objects_are_cached_by_site() {
    assert_eq!(
        eval(
            "let first, log = []; function tag(strings) { if (!first) first = strings; log.push(strings === first); } function sameSite(value) { tag`head${value}tail`; } sameSite(1); sameSite(2); tag`${1}`; sameSite(3); log.join(',');"
        ),
        Ok(Value::string("true,true,false,true".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let objects = []; function tag(strings) { objects.push(strings); } for (let i = 0; i < 2; i++) { eval(\"for (let j = 0; j < 2; j++) tag`${j}`;\"); } [objects[0] === objects[1], objects[1] === objects[2], objects[2] === objects[3]].join(',');"
        ),
        Ok(Value::string("true,false,true".to_owned().into()))
    );
}

#[test]
fn tagged_template_binds_before_new_invocation() {
    assert_eq!(
        eval(
            "function Constructor(x) { this.arg = x; } let templateObject; function tag(strings) { templateObject = strings; return Constructor; } let instance = new tag`first template`; [instance instanceof Constructor, templateObject[0], typeof instance.arg].join(',');"
        ),
        Ok(Value::string(
            "true,first template,undefined".to_owned().into()
        ))
    );
    assert_eq!(
        eval(
            "function Constructor(x) { this.arg = x; } let templateObject; function tag(strings) { templateObject = strings; return Constructor; } let instance = new tag`second template`('constructor argument'); [instance instanceof Constructor, templateObject[0], instance.arg].join(',');"
        ),
        Ok(Value::string(
            "true,second template,constructor argument"
                .to_owned()
                .into()
        ))
    );
}

#[test]
fn evaluates_comparison_and_equality() {
    assert_eq!(eval("1 + 2 * 3 >= 7;"), Ok(Value::boolean(true)));
    assert_eq!(eval("'2' < '10';"), Ok(Value::boolean(false)));
    assert_eq!(eval("'\\u{10000}' <= '\\uFFFF';"), Ok(Value::boolean(true)));
    assert_eq!(
        eval("'\\u{10000}' >= '\\uFFFF';"),
        Ok(Value::boolean(false))
    );
    assert_eq!(
        eval(
            "let object = { valueOf: function() { return -2; }, toString: function() { return '-2'; } }; '-1' < object;"
        ),
        Ok(Value::boolean(false))
    );
    assert_eq!(
        eval(
            "let object = { valueOf: function() { return '-2'; }, toString: function() { return -2; } }; object < '-1';"
        ),
        Ok(Value::boolean(false))
    );
    assert_eq!(eval("1 + 1 === 2;"), Ok(Value::boolean(true)));
    assert_eq!(eval("1 !== 2;"), Ok(Value::boolean(true)));
    assert_eq!(eval("null == undefined;"), Ok(Value::boolean(true)));
    assert_eq!(eval("null != undefined;"), Ok(Value::boolean(false)));
    assert_eq!(eval("'1' == 1;"), Ok(Value::boolean(true)));
    assert_eq!(eval("1 == '1';"), Ok(Value::boolean(true)));
    assert_eq!(eval("true == 1;"), Ok(Value::boolean(true)));
    assert_eq!(eval("false == 0;"), Ok(Value::boolean(true)));
    assert_eq!(eval("false == '';"), Ok(Value::boolean(true)));
    assert_eq!(eval("new Boolean(true) == true;"), Ok(Value::boolean(true)));
    assert_eq!(eval("true == new String('+1');"), Ok(Value::boolean(true)));
    assert_eq!(
        eval("({ valueOf: function() { return 1; } }) == true;"),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval("'+1' == { valueOf: function() { return 1; }, toString: function() { return {}; } };"),
        Ok(Value::boolean(true))
    );
    assert_eq!(eval("NaN == NaN;"), Ok(Value::boolean(false)));
    assert_eq!(eval("'x' == 1;"), Ok(Value::boolean(false)));
    assert_eq!(eval("'1' === 1;"), Ok(Value::boolean(false)));
    assert_eq!(
        eval("function C() {} let instance = new C(); instance instanceof C;"),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval("function C() {} function D() {} let instance = new C(); instance instanceof D;"),
        Ok(Value::boolean(false))
    );
    assert_eq!(
        eval("function C() {} 1 instanceof C;"),
        Ok(Value::boolean(false))
    );
    assert!(eval("let object = {}; object instanceof {};").is_err());
    assert!(
        eval("function C() {} C.prototype = 1; let object = {}; object instanceof C;").is_err()
    );
    // A Symbol-valued `prototype` is not an object: OrdinaryHasInstance throws.
    assert!(
        eval("function C() {} C.prototype = Symbol(); let object = {}; object instanceof C;")
            .is_err()
    );
    // A Symbol primitive operand is not an object, so it is never an instance.
    assert_eq!(
        eval("function C() {} Symbol() instanceof C;"),
        Ok(Value::boolean(false))
    );
    // ToObject boxes a Symbol receiver: Array.prototype.sort returns the
    // Symbol wrapper object, which is an instance of Symbol.
    assert_eq!(
        eval("[].sort.call(Symbol()) instanceof Symbol;"),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval("typeof [].sort.call(Symbol());"),
        Ok(Value::string("object".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let calls = 0; let F = {}; F[Symbol.hasInstance] = function(value) { calls = calls + (this === F ? 1 : 0); return value === 7; }; (7 instanceof F) + ':' + (8 instanceof F) + ':' + calls;"
        ),
        Ok(Value::string("true:false:2".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let F = {}; F[Symbol.hasInstance] = function(value) { return value === 1 ? 'yes' : ''; }; (1 instanceof F) + ':' + (2 instanceof F);"
        ),
        Ok(Value::string("true:false".to_owned().into()))
    );
    assert_eq!(
        eval(
            "function F() {} Object.defineProperty(F, Symbol.hasInstance, { value: function(value) { return value === 3; }, configurable: true }); (3 instanceof F) + ':' + (4 instanceof F);"
        ),
        Ok(Value::string("true:false".to_owned().into()))
    );
    assert_eq!(
        eval(
            "function F() {} F[Symbol.hasInstance] = function() { return true; }; let object = {}; object instanceof F;"
        ),
        Ok(Value::boolean(false))
    );
    assert!(
        eval("let F = {}; F[Symbol.hasInstance] = 1; let caught = false; try { 1 instanceof F; } catch (error) { caught = error instanceof TypeError; } caught;")
            .is_ok_and(|value| value == Value::boolean(true))
    );
}

#[test]
fn evaluates_logical_expressions() {
    assert_eq!(eval("0 || 5;"), Ok(Value::number(5.0)));
    assert_eq!(eval("1 && 7;"), Ok(Value::number(7.0)));
}

#[test]
fn evaluates_nullish_coalescing_expressions() {
    assert_eq!(eval("null ?? 42;"), Ok(Value::number(42.0)));
    assert_eq!(eval("undefined ?? 42;"), Ok(Value::number(42.0)));
    assert_eq!(eval("0 ?? 42;"), Ok(Value::number(0.0)));
    assert_eq!(eval("false ?? 42;"), Ok(Value::boolean(false)));
    assert_eq!(eval("42 ?? missing;"), Ok(Value::number(42.0)));
    assert_eq!(eval("null ?? 0 ?? 1;"), Ok(Value::number(0.0)));
}

#[test]
fn evaluates_conditional_expressions() {
    assert_eq!(eval("true ? 1 : 2;"), Ok(Value::number(1.0)));
    assert_eq!(eval("false ? 1 : 2;"), Ok(Value::number(2.0)));
    assert_eq!(
        eval("let x = true ? 'yes' : 'no'; x;"),
        Ok(Value::string("yes".to_owned().into()))
    );
    assert_eq!(eval("true ? 1 : missing;"), Ok(Value::number(1.0)));
    assert_eq!(eval("false ? missing : 2;"), Ok(Value::number(2.0)));
}

#[test]
fn evaluates_sequence_expressions() {
    assert_eq!(eval("1, 2;"), Ok(Value::number(2.0)));
    assert_eq!(
        eval("let x = 0; x = 1, x = x + 2, x;"),
        Ok(Value::number(3.0))
    );
    assert_eq!(
        eval("let x = 0; while ((x = x + 1, x < 3)) { } x;"),
        Ok(Value::number(3.0))
    );
}

#[test]
fn evaluates_assignment_expressions() {
    assert_eq!(eval("let x = 2; x = x + 3; x;"), Ok(Value::number(5.0)));
}

#[test]
fn evaluates_update_and_compound_assignment() {
    assert_eq!(eval("let x = 1; x++; x;"), Ok(Value::number(2.0)));
    assert_eq!(eval("let x = 1; ++x;"), Ok(Value::number(2.0)));
    assert_eq!(eval("let x = 1; x++;"), Ok(Value::number(1.0)));
    assert_eq!(eval("let x = false; x++;"), Ok(Value::number(0.0)));
    assert_eq!(eval("let x = 3; x--; x;"), Ok(Value::number(2.0)));
    assert_eq!(eval("let x = 1; x += 2; x;"), Ok(Value::number(3.0)));
    assert_eq!(eval("let x = -3; x **= 3; x;"), Ok(Value::number(-27.0)));
    assert_eq!(eval("let x = 2; x <<= 3; x;"), Ok(Value::number(16.0)));
    assert_eq!(eval("let x = -8; x >>= 1; x;"), Ok(Value::number(-4.0)));
    assert_eq!(
        eval("let x = -1; x >>>= 0; x;"),
        Ok(Value::number(4_294_967_295.0))
    );
    assert_eq!(eval("let x = 5; x &= 3; x;"), Ok(Value::number(1.0)));
    assert_eq!(eval("let x = 5; x ^= 3; x;"), Ok(Value::number(6.0)));
    assert_eq!(eval("let x = 5; x |= 2; x;"), Ok(Value::number(7.0)));
    assert_eq!(
        eval("let x = 'a'; x += 1; x;"),
        Ok(Value::string("a1".to_owned().into()))
    );
    assert_eq!(
        eval("let o = { count: 1 }; o.count++; o.count;"),
        Ok(Value::number(2.0))
    );
}

#[test]
fn evaluates_logical_assignment() {
    assert_eq!(eval("let x = 0; x &&= missing; x;"), Ok(Value::number(0.0)));
    assert_eq!(eval("let x = 2; x &&= 7; x;"), Ok(Value::number(7.0)));
    assert_eq!(eval("let x = 0; x ||= 7; x;"), Ok(Value::number(7.0)));
    assert_eq!(eval("let x = 2; x ||= missing; x;"), Ok(Value::number(2.0)));
    assert_eq!(eval("let x = null; x ??= 7; x;"), Ok(Value::number(7.0)));
    assert_eq!(
        eval("let x = undefined; x ??= 8; x;"),
        Ok(Value::number(8.0))
    );
    assert_eq!(
        eval("let x = false; x ??= missing; x;"),
        Ok(Value::boolean(false))
    );
    assert_eq!(
        eval("let o = { value: 0 }; o.value ||= 3; o.value;"),
        Ok(Value::number(3.0))
    );
}

#[test]
fn evaluates_unary_expressions() {
    assert_eq!(eval("-1 + 3;"), Ok(Value::number(2.0)));
    assert_eq!(eval("!0;"), Ok(Value::boolean(true)));
    assert_eq!(eval("+true;"), Ok(Value::number(1.0)));
    assert_eq!(eval("+'Infinity';"), Ok(Value::number(f64::INFINITY)));
    assert!(
        matches!(eval("+'INFINITY';").as_ref().map(|v| v.view()), Ok(crate::ValueView::Number(value)) if value.is_nan())
    );
    assert!(
        matches!(eval("+'infinity';").as_ref().map(|v| v.view()), Ok(crate::ValueView::Number(value)) if value.is_nan())
    );
    assert_eq!(eval("void 0;"), Ok(Value::undefined()));
    assert_eq!(eval("let x = 0; void (x = 1); x;"), Ok(Value::number(1.0)));
}

#[test]
fn evaluates_typeof_expressions() {
    assert_eq!(
        eval("typeof undefined;"),
        Ok(Value::string("undefined".to_owned().into()))
    );
    assert_eq!(
        eval("typeof neverDeclared;"),
        Ok(Value::string("undefined".to_owned().into()))
    );
    assert_eq!(
        eval("typeof true;"),
        Ok(Value::string("boolean".to_owned().into()))
    );
    assert_eq!(
        eval("typeof 1;"),
        Ok(Value::string("number".to_owned().into()))
    );
    assert_eq!(
        eval("typeof 'x';"),
        Ok(Value::string("string".to_owned().into()))
    );
    assert_eq!(
        eval("typeof null;"),
        Ok(Value::string("object".to_owned().into()))
    );
    assert_eq!(
        eval("typeof {};"),
        Ok(Value::string("object".to_owned().into()))
    );
    assert_eq!(
        eval("typeof this;"),
        Ok(Value::string("object".to_owned().into()))
    );
    assert_eq!(
        eval("function f() { return 1; } typeof f;"),
        Ok(Value::string("function".to_owned().into()))
    );
}

#[test]
fn evaluates_delete_operator() {
    assert_eq!(eval("let o = {}; delete o.x;"), Ok(Value::boolean(true)));
    assert_eq!(
        eval("let o = { red: 1 }; delete o.red; o.red;"),
        Ok(Value::undefined())
    );
    assert_eq!(
        eval("let o = { 2: 2 }; delete o[2]; o['2'];"),
        Ok(Value::undefined())
    );
    assert_eq!(
        eval("let key = Symbol(); let o = { [key]: 2 }; delete o[key] && o[key] === undefined;"),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval("let o = {}; Object.defineProperty(o, 'fixed', { value: 1 }); delete o.fixed;"),
        Ok(Value::boolean(false))
    );
}

#[test]
fn evaluates_in_operator() {
    assert_eq!(
        eval("'answer' in { answer: 42 };"),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval("'missing' in { answer: 42 };"),
        Ok(Value::boolean(false))
    );
    assert_eq!(
        eval("let object = {}; object.Infinity = 1; Infinity in object;"),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval("let symbol = Symbol(); let object = { [symbol]: 1 }; symbol in object;"),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(
            "let symbol = Symbol(); let other = Symbol(); let object = { [symbol]: 1 }; other in object;"
        ),
        Ok(Value::boolean(false))
    );
    assert_eq!(
        eval("let o = {}; o.present = undefined; 'present' in o;"),
        Ok(Value::boolean(true))
    );
    assert_eq!(eval("'length' in [1, 2];"), Ok(Value::boolean(true)));
    assert_eq!(eval("'call' in function f() {};"), Ok(Value::boolean(true)));
    assert_eq!(
        eval(
            "let proto = { marker: 1 }; let array = []; Object.setPrototypeOf(array, proto); 'marker' in array;"
        ),
        Ok(Value::boolean(true))
    );
    assert!(eval("'a' in 1;").is_err());
}

#[test]
fn evaluates_destructuring_assignment_expressions() {
    assert_eq!(
        eval("var a = 1, b = 2; [a, b] = [b, a]; a + ':' + b;"),
        Ok(Value::string("2:1".to_owned().into()))
    );
    assert_eq!(eval("var y; ({y = 9} = {}); y;"), Ok(Value::number(9.0)));
    assert_eq!(
        eval(
            "var out = {}; var y, rest; ({x: out.first, y, ...rest} = {x: 1, y: 2, z: 3});
             out.first + ':' + y + ':' + Object.keys(rest).join('|');"
        ),
        Ok(Value::string("1:2:z".to_owned().into()))
    );
    assert_eq!(
        eval("var x, y; [[x], {p: y = 7}] = [[5], {}]; x + y;"),
        Ok(Value::number(12.0))
    );
    assert_eq!(
        eval(
            "var source = {p: 42}; var p; var result = ({p} = source); (result === source) + ':' + p;"
        ),
        Ok(Value::string("true:42".to_owned().into()))
    );
    assert_eq!(
        eval(
            "var rest; var calls = []; var s = Symbol('foo');
             var o = { get z() { calls.push('z'); }, get a() { calls.push('a'); } };
             Object.defineProperty(o, 1, { get: function() { calls.push(1); }, enumerable: true });
             Object.defineProperty(o, s, { get: function() { calls.push('Symbol(foo)'); }, enumerable: true });
             var result = ({...rest} = o);
             calls.join('|') + ':' + Object.keys(rest).join('|') + ':' + (Object.getOwnPropertySymbols(rest)[0] === s) + ':' + (result === o);"
        ),
        Ok(Value::string("1|z|a|Symbol(foo):1|z|a:true:true".to_owned().into()))
    );
}

#[test]
fn assignment_in_with_uses_initial_reference() {
    assert_eq!(
        eval(
            "function testFunction() {
               var x = 0;
               var scope = {x: 1};
               with (scope) {
                 x = (delete scope.x, 2);
               }
               return scope.x + ':' + x;
             }
             testFunction();"
        ),
        Ok(Value::string("2:0".to_owned().into()))
    );
    assert_eq!(
        eval(
            "var x = 0;
             var scope = {x: 1};
             with (scope) {
               x = (delete scope.x, 2);
             }
             scope.x + ':' + x;"
        ),
        Ok(Value::string("2:0".to_owned().into()))
    );
    assert_eq!(
        eval(
            "var outerScope = {x: 0};
             var innerScope = {x: 1};
             with (outerScope) {
               with (innerScope) {
                 x = (delete innerScope.x, 2);
               }
             }
             innerScope.x + ':' + outerScope.x;"
        ),
        Ok(Value::string("2:0".to_owned().into()))
    );
    assert_eq!(
        eval(
            "function testAssignment() {
               var x = 0;
               var scope = {};
               with (scope) {
                 x = (scope.x = 2, 1);
               }
               return scope.x + ':' + x;
             }
             testAssignment();"
        ),
        Ok(Value::string("2:1".to_owned().into()))
    );
}

#[test]
fn strict_compound_assignment_rechecks_resolved_object_environment_binding() {
    assert_eq!(
        eval(
            "var count = 0;
             var scope = { get x() { delete this.x; return 2; } };
             with (scope) {
               (function() {
                 'use strict';
                 try { count++; x += 1; count++; }
                 catch (error) { count += error instanceof ReferenceError ? 1 : 100; }
               })();
             }
             count + ':' + ('x' in scope);"
        ),
        Ok(Value::string("2:false".to_owned().into()))
    );
    assert_eq!(
        eval(
            "var count = 0;
             Object.defineProperty(this, 'x', {
               configurable: true,
               get: function() { delete this.x; return 2; }
             });
             (function() {
               'use strict';
               try { count++; x ^= 3; count++; }
               catch (error) { count += error instanceof ReferenceError ? 1 : 100; }
             })();
             count + ':' + ('x' in this);"
        ),
        Ok(Value::string("2:false".to_owned().into()))
    );
}

#[test]
fn member_compound_assignment_evaluates_reference_before_rhs() {
    assert_eq!(
        eval(
            "var hits = '';
             var prop = function() { hits += 'prop'; throw 'key'; };
             var rhs = function() { hits += ':rhs'; return 1; };
             try { var base = null; base[prop()] *= rhs(); }
             catch (error) { hits += ':' + error; }
             hits;"
        ),
        Ok(Value::string("prop:key".to_owned().into()))
    );
    assert_eq!(
        eval(
            "var hits = '';
             var prop = { toString: function() { hits += ':toString'; return 'x'; } };
             var rhs = function() { hits += ':rhs'; return 1; };
             try { var base = null; base[prop] *= rhs(); }
             catch (error) { hits += error instanceof TypeError ? ':type' : ':other'; }
             hits;"
        ),
        Ok(Value::string(":type".to_owned().into()))
    );
    assert_eq!(
        eval(
            "var hits = 0;
             var base = {};
             var prop = { toString: function() { hits++; return 'x'; } };
             base[prop] *= 2;
             hits;"
        ),
        Ok(Value::number(1.0))
    );
}

#[test]
fn member_assignment_delays_put_value_checks_until_after_rhs() {
    assert_eq!(
        eval(
            "var hits = '';
             var prop = function() { hits += 'prop'; throw 'key'; };
             var rhs = function() { hits += ':rhs'; return 1; };
             try { var base = null; base[prop()] = rhs(); }
             catch (error) { hits += ':' + error; }
             hits;"
        ),
        Ok(Value::string("prop:key".to_owned().into()))
    );
    assert_eq!(
        eval(
            "var hits = '';
             var prop = { toString: function() { hits += ':toString'; throw 'key'; } };
             var rhs = function() { hits += ':rhs'; throw 'rhs'; };
             try { var base = null; base[prop] = rhs(); }
             catch (error) { hits += ':' + error; }
             hits;"
        ),
        Ok(Value::string(":rhs:rhs".to_owned().into()))
    );
    assert_eq!(
        eval(
            "var hits = 0;
             try { var base = null; base.x = (hits += 1); }
             catch (error) { hits += error instanceof TypeError ? 10 : 100; }
             hits;"
        ),
        Ok(Value::number(11.0))
    );
    assert_eq!(
        eval(
            "var hits = 0;
             try { var base = undefined; base.x = (hits += 1); }
             catch (error) { hits += error instanceof TypeError ? 10 : 100; }
             hits;"
        ),
        Ok(Value::number(11.0))
    );
}

#[test]
fn assignments_respect_lexical_tdz() {
    assert_eq!(
        eval(
            "var result = '';
             try { x = 1; result = 'no throw'; }
             catch (error) { result = error instanceof ReferenceError ? 'reference' : error.name; }
             let x;
             result;"
        ),
        Ok(Value::string("reference".to_owned().into()))
    );
    assert_eq!(
        eval(
            "var result = '';
             try { 0, [x] = []; result = 'no throw'; }
             catch (error) { result = error instanceof ReferenceError ? 'reference' : error.name; }
             let x;
             result;"
        ),
        Ok(Value::string("reference".to_owned().into()))
    );
    assert_eq!(
        eval(
            "var result = '';
             var x;
             try { 0, [x = y] = []; result = 'no throw'; }
             catch (error) { result = error instanceof ReferenceError ? 'reference' : error.name; }
             let y;
             result;"
        ),
        Ok(Value::string("reference".to_owned().into()))
    );
}

#[test]
fn nested_destructuring_assignments_capture_later_script_lexicals_tdz() {
    assert_eq!(
        eval(
            "var result = '';
             try { (function() { 0, [x] = []; })(); result = 'no throw'; }
             catch (error) { result = error instanceof ReferenceError ? 'reference' : error.name; }
             let x;
             result;"
        ),
        Ok(Value::string("reference".to_owned().into()))
    );
    assert_eq!(
        eval(
            "var x;
             var result = '';
             try { (function() { 0, [x = y] = []; })(); result = 'no throw'; }
             catch (error) { result = error instanceof ReferenceError ? 'reference' : error.name; }
             let y;
             result;"
        ),
        Ok(Value::string("reference".to_owned().into()))
    );
    assert_eq!(
        eval(
            "var result = '';
             try { (function() { 0, [...x] = []; })(); result = 'no throw'; }
             catch (error) { result = error instanceof ReferenceError ? 'reference' : error.name; }
             let x;
             result;"
        ),
        Ok(Value::string("reference".to_owned().into()))
    );
}

#[test]
fn typeof_respects_lexical_tdz() {
    assert_eq!(
        eval(
            "var result = '';
             try { typeof x; result = 'no throw'; }
             catch (error) { result = error instanceof ReferenceError ? 'reference' : error.name; }
             let x;
             result;"
        ),
        Ok(Value::string("reference".to_owned().into()))
    );
    assert_eq!(
        eval("typeof definitelyUnresolvable;"),
        Ok(Value::string("undefined".to_owned().into()))
    );
}

#[test]
fn typeof_reads_global_object_properties() {
    // `typeof name` for a bare global must consult properties added to
    // globalThis via assignment or defineProperty (invoking any getter), not
    // just declared bindings.
    assert_eq!(
        eval("Object.defineProperty(this, 'g', { value: 42 }); typeof g;"),
        Ok(Value::string("number".to_owned().into()))
    );
    assert_eq!(
        eval("Object.defineProperty(this, 'g', { get() { return 'hi'; } }); typeof g;"),
        Ok(Value::string("string".to_owned().into()))
    );
    // A throwing getter propagates rather than collapsing to "undefined".
    assert_eq!(
        eval(
            "Object.defineProperty(this, 'g', { get() { throw new TypeError('boom'); } });
             try { typeof g; 'no throw'; } catch (e) { e.name; }"
        ),
        Ok(Value::string("TypeError".to_owned().into()))
    );
}

#[test]
fn destructuring_assignment_evaluates_member_targets_before_value_reads() {
    assert_eq!(
        eval(
            "var order = []; var out = {};
             var target = function() { order.push('lref'); return out; };
             var source = {};
             Object.defineProperty(source, 'a', { get: function() { order.push('get'); return 1; } });
             ({a: target().x} = source);
             order.join(',') + '|' + out.x;"
        ),
        Ok(Value::string("lref,get|1".to_owned().into()))
    );
}

#[test]
fn destructuring_assignment_evaluates_computed_keys_before_member_targets() {
    assert_eq!(
        eval(
            "var order = [];
             var key = { toString: function() { order.push('key'); return 'a'; } };
             var target = function() {
               order.push('target');
               return { set x(value) { order.push('set:' + value); } };
             };
             var source = {};
             Object.defineProperty(source, 'a', { get: function() { order.push('get'); return 7; } });
             ({[key]: target().x} = source);
             order.join(',');"
        ),
        Ok(Value::string("key,target,get,set:7".to_owned().into()))
    );
}

#[test]
fn object_rest_skips_get_own_property_for_excluded_keys() {
    // CopyDataProperties invokes `[[GetOwnProperty]]` only on keys not in the
    // excluded set, so a Proxy `getOwnPropertyDescriptor` trap must not run for
    // a destructured-away key.
    assert_eq!(
        eval(
            "var seen = [];
             var p = new Proxy(
               { a: 1, b: 2, c: 3 },
               {
                 getOwnPropertyDescriptor: function (target, key) {
                   seen.push(key);
                   return Object.getOwnPropertyDescriptor(target, key);
                 },
               }
             );
             var { a, ...rest } = p;
             seen.join(',') + '|' + JSON.stringify(rest);"
        ),
        Ok(Value::string("b,c|{\"b\":2,\"c\":3}".to_owned().into()))
    );
}

#[test]
fn destructuring_assignment_closes_iterators() {
    assert_eq!(
        eval(
            "var returned = false; var iterable = {};
             iterable[Symbol.iterator] = function() {
               return {
                 next: function() { return { value: 1, done: false }; },
                 return: function() { returned = true; return {}; }
               };
             };
             var a; [a] = iterable; returned + ':' + a;"
        ),
        Ok(Value::string("true:1".to_owned().into()))
    );
    assert_eq!(
        eval(
            "var nextCount = 0; var returnCount = 0; var iterable = {};
             var iterator = {
               next: function() { nextCount += 1; return { done: true }; },
               return: function() { returnCount += 1; return {}; }
             };
             iterable[Symbol.iterator] = function() { return iterator; };
             var thrower = function() { throw new Error('key'); };
             var caught = false;
             try { 0, [ ({})[thrower()] ] = iterable; } catch (error) { caught = true; }
             caught + ':' + nextCount + ':' + returnCount;"
        ),
        Ok(Value::string("true:0:1".to_owned().into()))
    );
    assert_eq!(
        eval(
            "var returnCount = 0; var unreachable = 0; var iterator = {
               next: function() { return { done: false, value: undefined }; },
               return: function() { returnCount += 1; return {}; }
             };
             var iterable = {};
             iterable[Symbol.iterator] = function() { return iterator; };
             function* g() {
               var target;
               var vals = iterable;
               0, [target = yield] = vals;
               unreachable += 1;
             }
             var iter = g();
             iter.next();
             var result = iter.return(777);
             returnCount + ':' + unreachable + ':' + result.value + ':' + result.done;"
        ),
        Ok(Value::string("1:0:777:true".to_owned().into()))
    );
    assert_eq!(
        eval(
            "var returnCount = 0; var iterator = {
               next: function() { return { done: false, value: undefined }; },
               return: function() { returnCount += 1; throw new Error('close'); }
             };
             var iterable = {};
             iterable[Symbol.iterator] = function() { return iterator; };
             function* g() { var target; 0, [target = yield] = iterable; }
             var iter = g();
             iter.next();
             var caught = '';
             try { iter.return(777); } catch (error) { caught = error.message; }
             caught + ':' + returnCount;"
        ),
        Ok(Value::string("close:1".to_owned().into()))
    );
    assert_eq!(
        eval(
            "var returnCount = 0; var iterator = {
               next: function() { return { done: false, value: undefined }; },
               return: function() { returnCount += 1; return null; }
             };
             var iterable = {};
             iterable[Symbol.iterator] = function() { return iterator; };
             function* g() { var target; 0, [target = yield] = iterable; }
             var iter = g();
             iter.next();
             var caught = '';
             try { iter.return(777); } catch (error) { caught = error instanceof TypeError ? 'type' : error.name; }
             caught + ':' + returnCount;"
        ),
        Ok(Value::string("type:1".to_owned().into()))
    );
}

#[test]
fn optional_chaining_method_call_keeps_receiver_this() {
    // `obj.m?.()`, `obj?.m()`, and computed forms must call `m` with `this`
    // bound to `obj`, matching a normal method call.
    assert_eq!(
        eval("var o = { x: 7, m() { return this.x; } }; o.m?.();"),
        Ok(Value::number(7.0))
    );
    assert_eq!(
        eval("var o = { x: 7, m() { return this.x; } }; o?.m();"),
        Ok(Value::number(7.0))
    );
    assert_eq!(
        eval("var o = { x: 7, m() { return this.x; } }; o?.m?.();"),
        Ok(Value::number(7.0))
    );
    assert_eq!(
        eval("var o = { x: 7, m() { return this.x; } }; o['m']?.();"),
        Ok(Value::number(7.0))
    );
    // A nullish base short-circuits the whole call to undefined without
    // evaluating arguments or throwing.
    assert_eq!(
        eval("var n = null; var ran = false; var r = n?.m(ran = true); r + ':' + ran;"),
        Ok(Value::string("undefined:false".to_owned().into()))
    );
    // The receiver is evaluated exactly once.
    assert_eq!(
        eval(
            "var calls = 0;
             function get() { calls++; return { m() { return 1; } }; }
             get().m?.();
             calls;"
        ),
        Ok(Value::number(1.0))
    );
}

#[test]
fn method_call_resolves_callee_before_arguments() {
    assert_eq!(
        eval("let ran = false; let o = {}; try { o.m.n(ran = true); } catch (e) {} ran;"),
        Ok(Value::boolean(false))
    );
    assert_eq!(
        eval("let ran = false; let o = {}; try { o.m(ran = true); } catch (e) {} ran;"),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval("let o = { value: 3, m(x) { return this.value + x; } }; o.m(4);"),
        Ok(Value::number(7.0))
    );
}

#[test]
fn optional_chaining_short_circuits_through_calls() {
    // A nullish link short-circuits the entire chain, including a trailing
    // member after a call, without evaluating the call or its arguments.
    assert_eq!(
        eval("var a = undefined; var x = 1; a?.b.c(++x).d; x;"),
        Ok(Value::number(1.0))
    );
    assert_eq!(
        eval("var a = undefined; var x = 1; a?.[++x]; x;"),
        Ok(Value::number(1.0))
    );
    assert_eq!(
        eval("var o = null; var r = o?.m().n; typeof r;"),
        Ok(Value::string("undefined".to_owned().into()))
    );
    // A live chain still threads results and receivers correctly.
    assert_eq!(
        eval("var a = { b: { c(v) { return { d: v * 10 }; } } }; a?.b.c(5).d;"),
        Ok(Value::number(50.0))
    );
}

#[test]
fn optional_chaining_on_new_target_and_super() {
    // `new.target` is a MetaProperty and may head an optional chain.
    assert_eq!(
        eval("function f() { return new.target?.name; } f();"),
        Ok(Value::undefined())
    );
    assert_eq!(
        eval("function f() { return new.target?.name; } new f().wrapped ? 'x' : (new f(), 'ran');"),
        Ok(Value::string("ran".to_owned().into()))
    );
    // `super.x` heads an optional chain through the super-property path.
    assert_eq!(
        eval(
            "class B { get p() { return { q: 9 }; } }
             class A extends B { m() { return super.p?.q; } }
             new A().m();"
        ),
        Ok(Value::number(9.0))
    );
    assert_eq!(
        eval(
            "class B {}
             class A extends B { m() { return super.zzz?.q; } }
             new A().m();"
        ),
        Ok(Value::undefined())
    );
    assert_eq!(
        eval(
            "class B { a() { return { c: 5 }; } }
             class A extends B { m() { return super.a?.().c; } }
             new A().m();"
        ),
        Ok(Value::number(5.0))
    );
}

#[test]
fn optional_chaining_super_method_and_super_call() {
    // `super.m?.()` dispatches the super method and returns its result.
    assert_eq!(
        eval(
            "class B { m() { return 7; } }
             class F extends B { m() { return super.m?.(); } }
             new F().m();"
        ),
        Ok(Value::number(7.0))
    );
    // A missing super method short-circuits to undefined instead of throwing.
    assert_eq!(
        eval(
            "class B {}
             class F extends B { m() { return super.zzz?.(); } }
             new F().m();"
        ),
        Ok(Value::undefined())
    );
    // `super()` is a SuperCall that can head an optional chain in a derived
    // constructor (`super()?.x` parses and compiles).
    assert_eq!(
        eval(
            "class B {}
             class D extends B { constructor() { super()?.x; } }
             new D() instanceof D;"
        ),
        Ok(Value::boolean(true))
    );
}

#[test]
fn to_primitive_short_circuits_non_objects() {
    // `++`/`--` go through ToNumeric -> ToPrimitive; a non-object input is
    // returned unchanged rather than throwing.
    assert!(
        matches!(eval("var x; x++; x;").as_ref().map(|v| v.view()), Ok(crate::ValueView::Number(n)) if n.is_nan())
    );
    assert_eq!(eval("var x = null; x++; x;"), Ok(Value::number(1.0)));
    // A Symbol still throws when coerced to a number.
    assert!(eval("var s = Symbol(); s++;").is_err());
}

#[test]
fn string_coercion_of_array_honors_to_string() {
    assert_eq!(
        eval("String([1, 2, 3]);"),
        Ok(Value::string("1,2,3".to_owned().into()))
    );
    assert_eq!(
        eval(
            "Array.prototype.toString = function () { return 'X'; }; var r = String([1]); delete Array.prototype.toString; r;"
        ),
        Ok(Value::string("X".to_owned().into()))
    );
}

#[test]
fn non_octal_decimal_escapes_cook_in_sloppy_mode() {
    // \8 and \9 are NonOctalDecimalEscapeSequence: in sloppy code they cook to
    // the literal digit; strict mode rejects them.
    assert_eq!(eval(r"'\8';"), Ok(Value::string("8".to_owned().into())));
    assert_eq!(eval(r"'\9';"), Ok(Value::string("9".to_owned().into())));
    assert!(eval(r"'use strict'; '\8';").is_err());
    assert!(eval(r"'use strict'; '\9';").is_err());
}

#[test]
fn reference_and_string_comparisons_keep_their_spec_results() {
    // Object comparison is reference identity for both `===` and `==`, and an
    // object is never equal to a primitive under `===`.
    assert_eq!(
        eval(
            "var o = { a: 1 }, p = { a: 1 }, alias = o, fn = function () {}, arr = [1];\
             [o === alias, o === p, o == alias, o == p, arr === arr, fn === fn,\
              o === 1, o === 'x', o === null, arr === o].join(':');"
        ),
        Ok(Value::string(
            "true:false:true:false:true:true:false:false:false:false"
                .to_owned()
                .into()
        ))
    );
    // A boxed primitive is an object: identity, not the wrapped value.
    assert_eq!(
        eval("var n = new Number(1); [n === 1, n == 1, n === new Number(1)].join(':');"),
        Ok(Value::string("false:true:false".to_owned().into()))
    );
    // Symbols live in object storage but keep their own language type, so
    // `symbol == object` still coerces the object side.
    assert_eq!(
        eval(
            "var s = Symbol('t'); var box = {}; box[Symbol.toPrimitive] = function () { return s; };\
             [s === s, s == box, s === box, Symbol('a') === Symbol('a')].join(':');"
        ),
        Ok(Value::string("true:true:false:false".to_owned().into()))
    );
    // String comparison is by UTF-16 code unit. A supplementary scalar and the
    // matching lone-surrogate pair have different UTF-8 buffers but the same
    // code units, so they must still compare equal and order together.
    assert_eq!(
        eval(
            "var pair = '\\u{1F600}';\
             var halves = String.fromCharCode(0xD83D) + String.fromCharCode(0xDE00);\
             [pair === halves, pair == halves, pair < halves, pair > halves,\
              'abc' === 'abc', 'abc' === 'abd', 'abc' < 'abd', 'b' > 'a', '\\u00e9' > 'z'].join(':');"
        ),
        Ok(Value::string(
            "true:true:false:false:true:false:true:true:true"
                .to_owned()
                .into()
        ))
    );
}

#[test]
fn instanceof_respects_a_custom_has_instance() {
    // The intrinsic `Function.prototype[Symbol.hasInstance]` is skipped in
    // favour of OrdinaryHasInstance, but any replacement must still run.
    assert_eq!(
        eval(
            "function C() {} var c = new C();\
             var plain = c instanceof C;\
             function D() {}\
             Object.defineProperty(D, Symbol.hasInstance, { value: function () { return true; } });\
             var custom = ({}) instanceof D;\
             var Always = { [Symbol.hasInstance]: function () { return 'truthy'; } };\
             var object = 1 instanceof Always;\
             function E() {}\
             Object.defineProperty(E, Symbol.hasInstance, { value: function () { return false; } });\
             var forced = new E() instanceof E;\
             [plain, custom, object, forced].join(':');"
        ),
        Ok(Value::string("true:true:true:false".to_owned().into()))
    );
    // A non-callable `Symbol.hasInstance` is a TypeError; a bound function
    // still resolves through its target.
    assert_eq!(
        eval(
            // `Function.prototype[Symbol.hasInstance]` is non-writable, so the
            // sloppy assignment is ignored and the intrinsic still answers.
            "function F() {} F[Symbol.hasInstance] = 1; var threw = false;\
             try { ({}) instanceof F; } catch (error) { threw = error instanceof TypeError; }\
             var own = Object.getOwnPropertyDescriptor(F, Symbol.hasInstance) === undefined;\
             function H() {} Object.defineProperty(H, Symbol.hasInstance, { value: 1 });\
             var threwDefined = false;\
             try { ({}) instanceof H; } catch (error) { threwDefined = error instanceof TypeError; }\
             function G() {} var bound = G.bind(null);\
             [threw, own, threwDefined, new G() instanceof bound].join(':');"
        ),
        Ok(Value::string("false:true:true:true".to_owned().into()))
    );
    // The intrinsic method is non-configurable, so it cannot be replaced.
    assert_eq!(
        eval(
            "var threw = false;\
             try { Object.defineProperty(Function.prototype, Symbol.hasInstance, { value: 1, configurable: true }); }\
             catch (error) { threw = error instanceof TypeError; }\
             function H() {} threw + ':' + (new H() instanceof H);"
        ),
        Ok(Value::string("true:true".to_owned().into()))
    );
}

/// Every binary precedence level against its neighbours and left
/// associativity within a level, parsed by precedence climbing. Expected
/// values from V8.
#[test]
fn binary_operators_bind_by_precedence_and_associate_left() {
    let source = r#"var a = 5, b = 3, c = 12, d = 1, e = 2;
var o = { k: 1 };
var r = [];
r.push(a + b * c - d / e % 3);
r.push(a - b - c - d);
r.push(c / b / e);
r.push(a << d + e >> 1 >>> 0);
r.push(a < b == c > d);
r.push(a | b ^ c & d);
r.push(a & b | c ^ d);
r.push(a || b && 0 || c);
r.push(0 && a || b);
r.push(a == 5 === true != false);
r.push('k' in o && !('z' in o));
r.push(o instanceof Object == true);
r.push(2 ** 3 ** 2);
r.push(-(2 ** 2) + 3 * 2 ** 2);
r.push(a + b + '' + a + b);
r.push(null ?? (0 || 7));
for (var i = ('k' in o) ? 1 : 0, j = 0; j < 1; j++) r.push(i);
for (var q in { x: 1 }) r.push(q);
r.push(a > b ? c < d ? 1 : 2 : 3);
r.join(',');"#;
    assert_eq!(
        eval(source),
        Ok(Value::string(
            "40.5,-11,2,20,false,7,13,5,3,true,true,true,512,8,853,7,1,x,2"
                .to_owned()
                .into()
        ))
    );
}

#[test]
fn instanceof_a_bound_function_applies_the_whole_operator_to_its_target() {
    assert_eq!(
        eval(
            "class Always { static [Symbol.hasInstance]() { return this === Always; } }\
             function F() {}\
             var long = F; for (var i = 0; i < 5000; i++) long = Function.prototype.bind.call(long);\
             [({}) instanceof Always.bind(), ({}) instanceof Always.bind().bind(),\
              Function.prototype[Symbol.hasInstance].call(Always.bind(), 1),\
              new F() instanceof long, ({}) instanceof long].join();"
        ),
        Ok(Value::string_from_utf8("true,true,true,true,false"))
    );
}
