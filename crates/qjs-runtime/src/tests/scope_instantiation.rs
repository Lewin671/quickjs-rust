//! Declaration instantiation and capture boundaries of lexical statement scopes.
use crate::{Value, eval};

#[test]
fn try_and_finally_instantiate_function_declarations_before_statements() {
    for strict in ["", "'use strict';"] {
        let source = format!(
            "{strict}var seen=[];function t(){{try{{return f();function f(){{return 7;}}}} \
            finally{{seen.push(g());function g(){{return 8;}}}}}}t()+':'+seen.join();"
        );
        assert_eq!(eval(&source), Ok(Value::string("7:8".into())), "{source}");
    }
    assert_eq!(
        eval("var f;try{function f(){return 1;}}finally{}f();"),
        Ok(Value::number(1.0))
    );
    assert_eq!(
        eval("'use strict';try{function f(){return 1;}}finally{}typeof f;"),
        Ok(Value::string("undefined".into()))
    );
}

#[test]
fn inner_block_shadows_do_not_hide_captures_outside_the_block() {
    for shadow in [
        "{let z='block';}",
        "{const z='block';}",
        "for(let z=0;z<1;z++){}",
        "try{throw 0;}catch(z){}",
    ] {
        for write in [false, true] {
            let use_z = if write { "z=1;return z;" } else { "return z;" };
            let source = format!(
                "function outer(){{var z='outer';function inner(){{{shadow}{use_z}}}return inner()+':'+z;}}outer();"
            );
            let expected = if write { "1:1" } else { "outer:outer" };
            assert_eq!(
                eval(&source),
                Ok(Value::string(expected.into())),
                "{source}"
            );
        }
    }
}

#[test]
fn named_expression_self_scope_precedes_an_outer_homonym_despite_inner_shadow() {
    assert_eq!(
        eval("var nf='outer';(function nf(){{let nf='block';}return typeof nf;})()"),
        Ok(Value::string("function".into()))
    );
}

#[test]
fn global_identifier_lookup_reaches_inherited_data_and_getters() {
    assert_eq!(
        eval("Object.prototype.protoG='fromProto';protoG+':'+typeof protoG;"),
        Ok(Value::string("fromProto:string".into()))
    );
    for read in [
        "protoG",
        "(function(){return protoG;})()",
        "(function nf(){nf;return protoG;})()",
        "eval('protoG')",
    ] {
        let source = format!(
            "var reads=0;Object.defineProperty(Object.prototype,'protoG',{{configurable:true,get(){{reads++;return this===globalThis?42:-1;}}}});var r={read};r+':'+reads;"
        );
        assert_eq!(eval(&source), Ok(Value::string("42:1".into())), "{source}");
    }
}

#[test]
fn inherited_global_getters_are_not_probed_or_folded_by_loop_plans() {
    assert_eq!(
        eval(
            "var reads=0;Object.defineProperty(Object.prototype,'protoG',{get(){reads++;return 1;}}); \
        function run(){function h(x){return protoG+x;}var s=0;for(var i=0;i<100;i++)s+=h(i);return s;} \
        run()+':'+reads;"
        ),
        Ok(Value::string("5050:100".into()))
    );
}

#[test]
fn with_tagged_and_optional_calls_preserve_the_selected_receiver() {
    for call in ["f`x`", "f?.()", "f?.(...[])"] {
        let source = format!(
            "var o={{v:7,f:function(){{return this===o?this.v:-1;}}}},r;with(o){{r={call};}}r;"
        );
        assert_eq!(eval(&source), Ok(Value::number(7.0)), "{source}");
        let source = format!(
            "var o={{v:7,f:function(){{return this.v;}}}},g;with(o){{g=function(){{return {call};}};}}g();"
        );
        assert_eq!(eval(&source), Ok(Value::number(7.0)), "{source}");
    }
    assert_eq!(
        eval("var n=0,r;with({f:null}){r=f?.(n++);}typeof r+':'+n;"),
        Ok(Value::string("undefined:0".into()))
    );
    assert_eq!(
        eval("var o={f(){return this===o;}};with(o){f?.(delete o.f);}"),
        Ok(Value::boolean(true))
    );
}

#[test]
fn labeled_continue_reenters_nested_lexicals_in_tdz() {
    for loop_head in ["outer:for(var i=0;i<2;i++)", "var i=0;outer:while(i++<2)"] {
        let source = format!(
            "var out=[];{loop_head}{{{{try{{out.push(x);}}catch(e){{out.push(e.name);}}let x=1;continue outer;}}}}out.join(':');"
        );
        assert_eq!(
            eval(&source),
            Ok(Value::string("ReferenceError:ReferenceError".into())),
            "{source}"
        );
    }
    assert_eq!(
        eval(
            "var f=[];outer:for(var i=0;i<3;i++){{let x=i;f.push(()=>x);continue outer;}}f.map(g=>g()).join();"
        ),
        Ok(Value::string("0,1,2".into()))
    );
}

#[test]
fn abrupt_reentry_preserves_finally_reads_and_escaped_tdz_instances() {
    assert_eq!(
        eval(
            "var out=[];outer:for(var i=0;i<2;i++){let x=i;try{continue outer;}finally{out.push(x);}}out.join();"
        ),
        Ok(Value::string("0,1".into()))
    );
    assert_eq!(
        eval(
            "var fs=[];outer:for(var i=0;i<2;i++){{fs.push(()=>x);if(i===0)continue outer;let x=i;}}var r;try{fs[0]();}catch(e){r=e.name;}r+':'+fs[1]();"
        ),
        Ok(Value::string("ReferenceError:1".into()))
    );
}

#[test]
fn separate_scripts_reject_lexical_redeclaration_over_an_independent_property() {
    for declaration in ["let p=2;", "const p=2;", "class p{}"] {
        let source = format!(
            "globalThis.p=1;__quickjsRustEvalScript('let p=10;');var r; \
            try{{__quickjsRustEvalScript('var side;{declaration}');r='missed';}}catch(e){{r=e.name;}} \
            r+':'+p+':'+globalThis.p+':'+Object.prototype.hasOwnProperty.call(globalThis,'side');"
        );
        assert_eq!(
            crate::eval_test262(&source),
            Ok(Value::string("SyntaxError:10:1:false".into())),
            "{source}"
        );
    }
}

#[test]
fn annex_b_outer_var_copy_waits_for_the_declaration_statement() {
    for block in [
        "throw 0;function f(){return 1;}",
        "{throw 0;function f(){return 1;}}",
        "with({}){throw 0;function f(){return 1;}}",
    ] {
        let source = format!("var f;try{{{block}}}catch(e){{}}typeof f;");
        assert_eq!(
            eval(&source),
            Ok(Value::string("undefined".into())),
            "{source}"
        );
    }
    assert_eq!(
        eval(
            "var before,after;{before=typeof f;function f(){}after=typeof f;}before+':'+after+':'+typeof f;"
        ),
        Ok(Value::string("function:function:function".into()))
    );
    assert_eq!(
        eval("var f='outer',before;{before=f();function f(){return 'inner';}}before+':'+typeof f;"),
        Ok(Value::string("inner:function".into()))
    );
    assert_eq!(
        eval("var f='outer';try{throw 0;}catch(e){}finally{if(false){function f(){}}}f;"),
        Ok(Value::string("outer".into()))
    );
}

#[test]
fn block_instantiation_does_not_publish_annex_b_vars_before_their_statement() {
    assert_eq!(
        eval(
            "var f,before;function read(){return typeof f;} {before=read();function f(){}}before+':'+read();"
        ),
        Ok(Value::string("undefined:function".into()))
    );
}

#[test]
fn top_level_loop_and_switch_lexicals_shadow_without_global_conflict_direct_script() {
    let shapes = [
        (
            "var acc = [], fs = []; for (let x = 0; x < 2; x++) { acc.push(x); fs.push(() => x); }",
            "0,1|0,1",
        ),
        (
            "var acc = [], fs = []; for (const x = 5; acc.length < 1; ) { acc.push(x); fs.push(() => x); }",
            "5|5",
        ),
        (
            "var acc = [], fs = []; for (const x of [10, 20]) { acc.push(x); fs.push(() => x); }",
            "10,20|10,20",
        ),
        (
            "var acc = [], fs = []; for (let x of [10, 20]) { acc.push(x); fs.push(() => x); }",
            "10,20|10,20",
        ),
        (
            "var acc = [], fs = []; for (let x in { a: 1, b: 2 }) { acc.push(x); fs.push(() => x); }",
            "a,b|a,b",
        ),
        (
            "var acc = [], fs = []; for (const x in { a: 1, b: 2 }) { acc.push(x); fs.push(() => x); }",
            "a,b|a,b",
        ),
        (
            "var acc = [], fs = []; switch (1) { case 1: let x = 7; acc.push(x); fs.push(() => x); break; }",
            "7|7",
        ),
        (
            "var acc = [], fs = []; switch (1) { case 1: const x = 7; acc.push(x); fs.push(() => x); break; }",
            "7|7",
        ),
    ];

    for (shape, expected_inner) in shapes {
        // Without a prior top-level binding: `x` must not leak to the global scope.
        let standalone =
            format!("{shape} acc.join(',') + '|' + fs.map(f => f()).join(',') + '|' + typeof x;");
        assert_eq!(
            eval(&standalone),
            Ok(Value::string(format!("{expected_inner}|undefined").into())),
            "{standalone}"
        );

        // With a prior top-level `let` / `const` / `var` of the same name.
        for outer in ["let x = 100;", "const x = 100;", "var x = 100;"] {
            let source = format!(
                "{outer} {shape} acc.join(',') + '|' + fs.map(f => f()).join(',') + '|' + x;"
            );
            assert_eq!(
                eval(&source),
                Ok(Value::string(format!("{expected_inner}|100").into())),
                "{source}"
            );
        }
    }
}

#[test]
fn top_level_loop_and_switch_lexicals_shadow_without_global_conflict_eval_script() {
    let shapes = [
        (
            "var acc = [], fs = []; for (let x = 0; x < 2; x++) { acc.push(x); fs.push(() => x); }",
            "0,1|0,1",
        ),
        (
            "var acc = [], fs = []; for (const x = 5; acc.length < 1; ) { acc.push(x); fs.push(() => x); }",
            "5|5",
        ),
        (
            "var acc = [], fs = []; for (const x of [10, 20]) { acc.push(x); fs.push(() => x); }",
            "10,20|10,20",
        ),
        (
            "var acc = [], fs = []; for (let x in { a: 1, b: 2 }) { acc.push(x); fs.push(() => x); }",
            "a,b|a,b",
        ),
        (
            "var acc = [], fs = []; switch (1) { case 1: let x = 7; acc.push(x); fs.push(() => x); break; }",
            "7|7",
        ),
        (
            "var acc = [], fs = []; switch (1) { case 1: const x = 7; acc.push(x); fs.push(() => x); break; }",
            "7|7",
        ),
    ];

    for (shape, expected_inner) in shapes {
        // Standalone `$262.evalScript` must not declare a global lexical `x`,
        // so a subsequent top-level `let x = 99;` in another script succeeds.
        let standalone = format!(
            "__quickjsRustEvalScript({shape:?}); \
             __quickjsRustEvalScript('let x = 99;'); \
             acc.join(',') + '|' + fs.map(f => f()).join(',') + '|' + x;"
        );
        assert_eq!(
            crate::eval_test262(&standalone),
            Ok(Value::string(format!("{expected_inner}|99").into())),
            "{standalone}"
        );

        // Prior top-level `let` / `const` / `var` followed by `$262.evalScript`.
        for outer in ["let x = 100;", "const x = 100;", "var x = 100;"] {
            let source = format!(
                "{outer} __quickjsRustEvalScript({shape:?}); \
                 acc.join(',') + '|' + fs.map(f => f()).join(',') + '|' + x;"
            );
            assert_eq!(
                crate::eval_test262(&source),
                Ok(Value::string(format!("{expected_inner}|100").into())),
                "{source}"
            );
        }
    }
}

#[test]
fn top_level_loop_and_switch_lexicals_shadow_without_global_conflict_multi_script_realm() {
    let shapes = [
        "var acc = []; for (let x = 0; x < 2; x++) { acc.push(x); }",
        "var acc = []; for (const x = 5; acc.length < 1; ) { acc.push(x); }",
        "var acc = []; for (const x of [10, 20]) { acc.push(x); }",
        "var acc = []; for (let x in { a: 1, b: 2 }) { acc.push(x); }",
        "var acc = []; switch (1) { case 1: let x = 7; acc.push(x); break; }",
        "var acc = []; switch (1) { case 1: const x = 7; acc.push(x); break; }",
    ];

    for shape in shapes {
        // Reverse order: loop/switch script first, then a real global `let x = 99;`.
        let host = crate::bytecode::new_module_host_root();
        let realm = host.activation.realm().clone();
        crate::bytecode::eval_prelude_script(shape, &realm)
            .unwrap_or_else(|e| panic!("first script `{shape}` failed: {e:?}"));
        crate::bytecode::eval_prelude_script("let x = 99; var observed = x;", &realm)
            .unwrap_or_else(|e| panic!("second script after `{shape}` failed: {e:?}"));
        assert_eq!(realm.get_value("observed"), Some(Value::number(99.0)));

        // Prior top-level `let` / `const` / `var` in Script 1, then loop/switch in Script 2.
        for outer in ["let x = 100;", "const x = 100;", "var x = 100;"] {
            let host = crate::bytecode::new_module_host_root();
            let realm = host.activation.realm().clone();
            crate::bytecode::eval_prelude_script(outer, &realm)
                .unwrap_or_else(|e| panic!("outer `{outer}` failed: {e:?}"));
            crate::bytecode::eval_prelude_script(shape, &realm)
                .unwrap_or_else(|e| panic!("inner `{shape}` after `{outer}` failed: {e:?}"));
            crate::bytecode::eval_prelude_script("var observed = x;", &realm)
                .unwrap_or_else(|e| panic!("readback after `{outer}` + `{shape}` failed: {e:?}"));
            assert_eq!(
                realm.get_value("observed"),
                Some(Value::number(100.0)),
                "{outer} + {shape}"
            );
        }
    }
}

#[test]
fn genuine_global_and_scoped_lexical_conflicts_still_throw_syntax_error() {
    // 1. Same-script conflicts.
    for invalid in [
        "let x = 1; let x = 2;",
        "var x = 1; let x = 2;",
        "let x = 1; var x = 2;",
        "for (let x = 0, x = 1; false; ) {}",
        "for (let x = 0; false; ) { var x = 1; }",
        "for (let x of [1]) { var x = 2; }",
        "for (let x in { a: 1 }) { var x = 2; }",
        "switch (1) { case 1: let x = 1; case 2: let x = 2; }",
        "switch (1) { case 1: let x = 1; case 2: var x = 2; }",
    ] {
        let err = eval(invalid).expect_err(&format!("expected SyntaxError for `{invalid}`"));
        assert!(
            err.message.contains("SyntaxError")
                || err.message.contains("duplicate")
                || err.message.contains("conflicts"),
            "unexpected error for `{invalid}`: {err:?}"
        );
    }

    // 2. `$262.evalScript` cross-script conflicts.
    for (first, second) in [
        ("let x = 1;", "let x = 2;"),
        ("let x = 1;", "const x = 2;"),
        ("let x = 1;", "class x {}"),
        ("let x = 1;", "var x = 2;"),
        ("const x = 1;", "let x = 2;"),
        ("var x = 1;", "let x = 2;"),
        ("var x = 1;", "const x = 2;"),
        ("", "for (let x = 0, x = 1; false; ) {}"),
        ("", "switch (1) { case 1: let x = 1; case 2: let x = 2; }"),
    ] {
        let source = format!(
            "{first} var caught = 'none'; \
             try {{ __quickjsRustEvalScript({second:?}); }} catch (e) {{ caught = e.name; }} \
             caught;"
        );
        assert_eq!(
            crate::eval_test262(&source),
            Ok(Value::string("SyntaxError".into())),
            "{first} + {second}"
        );
    }

    // 3. Multi-script `Realm` cross-script conflicts.
    for (first, second) in [
        ("let x = 1;", "let x = 2;"),
        ("let x = 1;", "const x = 2;"),
        ("let x = 1;", "var x = 2;"),
        ("const x = 1;", "let x = 2;"),
        ("var x = 1;", "let x = 2;"),
    ] {
        let host = crate::bytecode::new_module_host_root();
        let realm = host.activation.realm().clone();
        crate::bytecode::eval_prelude_script(first, &realm)
            .unwrap_or_else(|e| panic!("first `{first}` failed: {e:?}"));
        let err = crate::bytecode::eval_prelude_script(second, &realm)
            .expect_err(&format!("expected conflict for `{first}` + `{second}`"));
        assert!(
            err.message.contains("SyntaxError"),
            "expected SyntaxError for `{first}` + `{second}`, got {err:?}"
        );
    }
}

#[test]
fn sibling_loop_and_switch_lexicals_do_not_block_annex_b_hoisting_while_enclosing_ones_do() {
    // Sibling loop/switch lexical bindings do not block Annex B hoisting of a
    // block-level function declaration in the enclosing script or function.
    for sibling in [
        "for (let f = 0; f < 1; f++) {}",
        "for (const f of [1]) {}",
        "for (let f in { a: 1 }) {}",
        "switch (1) { case 1: let f = 2; break; }",
    ] {
        let script = format!("{{ function f() {{ return 1; }} }} {sibling} f();");
        assert_eq!(eval(&script), Ok(Value::number(1.0)), "{script}");
        let func = format!(
            "(function() {{ {{ function f() {{ return 1; }} }} {sibling} return f(); }})()"
        );
        assert_eq!(eval(&func), Ok(Value::number(1.0)), "{func}");
    }

    // Enclosing loop/switch lexical bindings DO block Annex B hoisting of an
    // inner block-level function declaration of the same name.
    for enclosing in [
        "for (let f = 0; f < 1; f++) { { function f() { return 1; } } }",
        "for (const f of [1]) { { function f() { return 1; } } }",
        "for (let f in { a: 1 }) { { function f() { return 1; } } }",
        "switch (1) { case 1: let f = 2; { function f() { return 1; } } break; }",
    ] {
        let script = format!("{enclosing} typeof f;");
        assert_eq!(
            eval(&script),
            Ok(Value::string("undefined".into())),
            "{script}"
        );
        let func = format!("(function() {{ {enclosing} return typeof f; }})()");
        assert_eq!(eval(&func), Ok(Value::string("undefined".into())), "{func}");
    }
}
