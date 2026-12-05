//! NamedEvaluation (ES2023 §8.3.4 and the SetFunctionName call sites): an
//! anonymous function, arrow, generator, async function, or class expression
//! takes its `name` from the binding, assignment, property, default, or field
//! that supplies its value. A named function/class expression keeps its own
//! name, and a value stored through a member reference (`obj.x = fn`) gets none.

use crate::{Value, eval};

fn name_of(source: &str) -> String {
    match eval(source).map(crate::Value::into_owned) {
        Ok(crate::ValueOwned::String(name)) => name.to_string(),
        other => {
            let other = other.map(crate::ValueOwned::into_value);
            panic!("expected a string name, got {other:?}")
        }
    }
}

// --- Variable declarations -------------------------------------------------

#[test]
fn var_declaration_names_function() {
    assert_eq!(name_of("var f = function () {}; f.name"), "f");
}

#[test]
fn let_declaration_names_function() {
    assert_eq!(name_of("let f = function () {}; f.name"), "f");
}

#[test]
fn const_declaration_names_arrow() {
    assert_eq!(name_of("const f = () => {}; f.name"), "f");
}

#[test]
fn let_declaration_names_class() {
    assert_eq!(name_of("let D = class {}; D.name"), "D");
}

#[test]
fn declaration_names_generator_async_and_async_generator() {
    assert_eq!(name_of("let g = function* () {}; g.name"), "g");
    assert_eq!(name_of("let a = async function () {}; a.name"), "a");
    assert_eq!(name_of("let ag = async function* () {}; ag.name"), "ag");
    assert_eq!(name_of("let af = async () => {}; af.name"), "af");
}

// --- Simple assignment -----------------------------------------------------

#[test]
fn assignment_to_identifier_names_function() {
    assert_eq!(name_of("let f; f = function () {}; f.name"), "f");
}

#[test]
fn assignment_to_identifier_names_class_and_arrow() {
    assert_eq!(name_of("let D; D = class {}; D.name"), "D");
    assert_eq!(name_of("let a; a = () => {}; a.name"), "a");
}

#[test]
fn assignment_to_member_does_not_name() {
    // `obj.x = <anon>` is NOT NamedEvaluation; the name stays empty.
    assert_eq!(name_of("let o = {}; o.x = function () {}; o.x.name"), "");
    assert_eq!(name_of("let o = {}; o.x = class {}; o.x.name"), "");
}

#[test]
fn parenthesized_assignment_target_does_not_name() {
    assert_eq!(name_of("let f; (f) = function () {}; f.name"), "");
}

// --- Object literal properties ---------------------------------------------

#[test]
fn object_property_value_names_function_arrow_and_class() {
    assert_eq!(name_of("({ f: function () {} }).f.name"), "f");
    assert_eq!(name_of("({ f: () => {} }).f.name"), "f");
    assert_eq!(name_of("({ f: class {} }).f.name"), "f");
}

#[test]
fn object_method_shorthand_keeps_its_name() {
    assert_eq!(name_of("({ m() {} }).m.name"), "m");
}

#[test]
fn computed_object_property_value_is_named_from_key() {
    // A computed key names an anonymous function value via SetFunctionName,
    // resolved at runtime from the evaluated key.
    assert_eq!(
        name_of("let k = 'c'; ({ [k]: function () {} }).c.name"),
        "c"
    );
    // A named function expression keeps its own name.
    assert_eq!(
        name_of("let k = 'c'; ({ [k]: function foo() {} }).c.name"),
        "foo"
    );
    // A Symbol key yields a bracketed description (empty when undescribed).
    assert_eq!(
        name_of("let s = Symbol('d'); ({ [s]() {} })[s].name"),
        "[d]"
    );
    assert_eq!(name_of("let s = Symbol(); ({ [s]() {} })[s].name"), "");
}

// --- Default values --------------------------------------------------------

#[test]
fn function_parameter_default_names_value() {
    assert_eq!(
        name_of("function g(f = function () {}) { return f.name; } g()"),
        "f"
    );
    assert_eq!(
        name_of("function g(f = () => {}) { return f.name; } g()"),
        "f"
    );
    assert_eq!(
        name_of("function g(f = class {}) { return f.name; } g()"),
        "f"
    );
}

#[test]
fn object_destructuring_default_names_value() {
    assert_eq!(name_of("const { f = function () {} } = {}; f.name"), "f");
    assert_eq!(name_of("const { f = () => {} } = {}; f.name"), "f");
}

#[test]
fn array_destructuring_default_names_value() {
    assert_eq!(name_of("const [f = function () {}] = []; f.name"), "f");
    assert_eq!(name_of("const [f = class {}] = []; f.name"), "f");
}

#[test]
fn assignment_destructuring_default_names_value() {
    assert_eq!(name_of("let f; ({ f = function () {} } = {}); f.name"), "f");
    assert_eq!(name_of("let f; [f = () => {}] = []; f.name"), "f");
}

// --- Class fields ----------------------------------------------------------

#[test]
fn instance_field_names_value() {
    assert_eq!(
        name_of("class C { f = function () {}; } new C().f.name"),
        "f"
    );
    assert_eq!(name_of("class C { f = () => {}; } new C().f.name"), "f");
    assert_eq!(name_of("class C { f = class {}; } new C().f.name"), "f");
}

#[test]
fn static_field_names_value() {
    assert_eq!(
        name_of("class C { static f = function () {}; } C.f.name"),
        "f"
    );
}

#[test]
fn private_field_names_value_with_hash_prefix() {
    assert_eq!(
        name_of("class C { #f = function () {}; name() { return this.#f.name; } } new C().name()"),
        "#f"
    );
}

#[test]
fn computed_field_key_value_is_unnamed() {
    assert_eq!(
        name_of("let k = 'c'; class C { [k] = function () {}; } new C().c.name"),
        ""
    );
}

#[test]
fn class_method_names_use_property_keys_and_accessor_prefixes() {
    assert_eq!(
        name_of(
            "let anon = Symbol(); \
             let named = Symbol('test262'); \
             class C { \
               id() {} \
               *gen() {} \
               [anon]() {} \
               [named]() {} \
               get x() {} \
               set x(v) {} \
               static id() {} \
               static *gen() {} \
               static [anon]() {} \
               static [named]() {} \
               static get y() {} \
               static set y(v) {} \
             } \
             let px = Object.getOwnPropertyDescriptor(C.prototype, 'x'); \
             let cy = Object.getOwnPropertyDescriptor(C, 'y'); \
             [ \
               C.prototype.id.name, \
               C.prototype.gen.name, \
               C.prototype[anon].name, \
               C.prototype[named].name, \
               px.get.name, \
               px.set.name, \
               C.id.name, \
               C.gen.name, \
               C[anon].name, \
               C[named].name, \
               cy.get.name, \
               cy.set.name \
             ].join('|')"
        ),
        "id|gen||[test262]|get x|set x|id|gen||[test262]|get y|set y"
    );
}

// --- Logical assignment ----------------------------------------------------

#[test]
fn logical_assignment_names_value() {
    assert_eq!(name_of("let f; f ??= function () {}; f.name"), "f");
    assert_eq!(name_of("let f = 0; f ||= function () {}; f.name"), "f");
    assert_eq!(name_of("let f = 1; f &&= function () {}; f.name"), "f");
}

#[test]
fn arithmetic_compound_assignment_does_not_name() {
    // Only `&&=`, `||=`, and `??=` apply NamedEvaluation; `+=` and friends do
    // not (and would coerce the function to a string anyway).
    assert_eq!(
        name_of("let f = ''; f += function () { return 1; }; typeof f"),
        "string"
    );
}

// --- Counter-cases: named expressions keep their own name ------------------

#[test]
fn named_function_expression_keeps_its_name() {
    assert_eq!(name_of("let f = function bar() {}; f.name"), "bar");
}

#[test]
fn named_class_expression_keeps_its_name() {
    assert_eq!(name_of("let D = class Foo {}; D.name"), "Foo");
}

// --- Name property attributes ----------------------------------------------

#[test]
fn inferred_name_has_spec_attributes() {
    // The `name` property is non-writable, non-enumerable, configurable.
    assert_eq!(
        name_of(
            "let f = function () {}; \
             let d = Object.getOwnPropertyDescriptor(f, 'name'); \
             `${d.writable},${d.enumerable},${d.configurable},${d.value}`"
        ),
        "false,false,true,f"
    );
}

#[test]
fn anonymous_class_name_is_own_configurable_property() {
    assert_eq!(
        name_of(
            "let D = class {}; \
             let d = Object.getOwnPropertyDescriptor(D, 'name'); \
             `${d.writable},${d.enumerable},${d.configurable},${d.value}`"
        ),
        "false,false,true,D"
    );
}

#[test]
fn named_function_expression_binding_survives_every_use_route() {
    // The inner name binding of a named function expression is now emitted
    // only for a body that can reach the name. Every route by which a body
    // reaches it must still work, and the binding must stay immutable.
    assert_eq!(
        eval("var f = function g() { return typeof g; }; f();"),
        Ok(Value::string("function".to_owned().into()))
    );
    assert_eq!(
        eval("var f = function k(n) { return n <= 0 ? 0 : k(n - 1) + 1; }; f(3);"),
        Ok(Value::number(3.0))
    );
    // Sloppy assignment to the inner name is a silent no-op; strict throws.
    assert_eq!(
        eval("var f = function n() { n = 5; return typeof n; }; f();"),
        Ok(Value::string("function".to_owned().into()))
    );
    assert_eq!(
        eval(
            "var f = function s() { 'use strict'; try { s = 1; return 'no-throw'; } catch (e) { return e.constructor.name; } }; f();"
        ),
        Ok(Value::string("TypeError".to_owned().into()))
    );
    // Through a nested closure and through a direct eval.
    assert_eq!(
        eval(
            "var f = function g() { var inner = function () { return typeof g; }; return inner(); }; f();"
        ),
        Ok(Value::string("function".to_owned().into()))
    );
    assert_eq!(
        eval("var f = function g() { return eval('typeof g'); }; f();"),
        Ok(Value::string("function".to_owned().into()))
    );
    // A body-local declaration shadows the inner name.
    assert_eq!(
        eval("var f = function t() { var t = 9; return t; }; f();"),
        Ok(Value::number(9.0))
    );
    assert_eq!(
        eval("var f = function t(t) { return t; }; f(4);"),
        Ok(Value::number(4.0))
    );
    // The `name` property is independent of the inner binding.
    assert_eq!(
        eval("var f = function q() { return 1; }; f.name;"),
        Ok(Value::string("q".to_owned().into()))
    );
    assert_eq!(
        eval("var f = function q() { return q.name; }; f();"),
        Ok(Value::string("q".to_owned().into()))
    );
    // The common case: a body that never mentions the name still runs.
    assert_eq!(
        eval("var o = { v: 21 }; o.get = function named() { return this.v * 2; }; o.get();"),
        Ok(Value::number(42.0))
    );
}
