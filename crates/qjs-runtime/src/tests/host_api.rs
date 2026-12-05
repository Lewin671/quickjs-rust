use crate::{EvalErrorKind, MapResolver, Runtime, Value, eval};

#[test]
fn default_runtime_and_eval_expose_zero_test262_globals() {
    assert_eq!(
        eval(
            "Object.getOwnPropertyNames(globalThis).filter(k => k.startsWith('__quickjsRust')).length"
        ),
        Ok(Value::number(0.0))
    );

    let runtime = Runtime::new();
    let realm = runtime.main_realm();
    assert_eq!(
        realm.eval("Object.getOwnPropertyNames(globalThis).filter(k => k.startsWith('__quickjsRust')).length"),
        Ok(Value::number(0.0))
    );

    realm.install_test262_host();
    assert_eq!(
        realm.eval("typeof __quickjsRustEvalScript === 'function' && typeof __quickjsRustDetachArrayBuffer === 'function'"),
        Ok(Value::boolean(true))
    );
}

#[test]
fn realm_persists_lexical_and_var_declarations_and_enforces_redeclaration_rules() {
    let runtime = Runtime::new();
    let realm = runtime.main_realm();

    assert_eq!(
        realm.eval("let count = 40; var base = 2;"),
        Ok(Value::undefined())
    );
    assert_eq!(realm.eval("count += base; count"), Ok(Value::number(42.0)));
    assert_eq!(realm.get_global("count"), Some(Value::number(42.0)));
    assert_eq!(realm.get_global("base"), Some(Value::number(2.0)));

    let redecl_let = realm.eval_classified("let count = 0;").unwrap_err();
    assert_eq!(redecl_let.kind, EvalErrorKind::Runtime);
    assert_eq!(redecl_let.error_type_name(), "SyntaxError");

    let redecl_var = realm.eval_classified("var count = 0;").unwrap_err();
    assert_eq!(redecl_var.kind, EvalErrorKind::Runtime);
    assert_eq!(redecl_var.error_type_name(), "SyntaxError");
}

#[test]
fn create_realm_produces_isolated_intrinsics_with_shared_object_exchange() {
    let runtime = Runtime::new();
    let main = runtime.main_realm();
    let other = runtime.create_realm();

    other.eval("globalThis.onlyInOther = 99;").unwrap();
    assert_eq!(
        main.eval("typeof onlyInOther"),
        Ok(Value::string_from_utf8("undefined"))
    );

    let foreign_array = other.eval("[10, 20, 30]").unwrap();
    main.define_global("foreignArray", foreign_array);
    assert_eq!(
        main.eval("Array.isArray(foreignArray) && !(foreignArray instanceof Array) && foreignArray[1] === 20"),
        Ok(Value::boolean(true))
    );
}

#[test]
fn realm_evaluates_modules_against_host_defined_globals() {
    let runtime = Runtime::new();
    let realm = runtime.main_realm();
    realm.define_global("HOST_SEED", Value::number(7.0));

    let resolver = MapResolver::new().with("./dep.mjs", "export const scale = 6;");
    let ns = realm
        .eval_module(
            None,
            "import { scale } from './dep.mjs'; globalThis.result = HOST_SEED * scale;",
            "/entry.mjs",
            Box::new(resolver),
        )
        .expect("module should evaluate in realm");
    assert!(matches!(ns.view(), crate::ValueView::Object(_)));
    assert_eq!(realm.get_global("result"), Some(Value::number(42.0)));
}
