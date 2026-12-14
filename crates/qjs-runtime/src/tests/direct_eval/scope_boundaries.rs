//! Live-scope and immutable-cell discriminators recovered from T071.

use crate::{Value, eval};

#[test]
fn inherited_eval_maps_observe_declarations_after_closure_creation() {
    for source in [
        "function outer(){ function inner(){ eval(''); return () => b; } var g = inner(); eval('var b = 5'); return g(); } outer();",
        "function outer(){ function inner(){ eval(''); return () => b(); } var g = inner(); eval('function b(){return 5}'); return g(); } outer();",
        "function outer(){ function* inner(){ eval(''); yield; return b; } var g = inner(); g.next(); eval('var b = 5'); return g.next().value; } outer();",
        "function outer(){ function* inner(){ eval(''); yield; return b(); } var g = inner(); g.next(); eval('function b(){return 5}'); return g.next().value; } outer();",
    ] {
        assert_eq!(eval(source), Ok(Value::number(5.0)), "{source}");
    }
}

#[test]
fn nested_eval_maps_share_later_rebindings() {
    assert_eq!(
        eval(
            "function a(){ var x = 1; return function b(){ eval(''); function c(){ eval(''); return () => x; } var f = c(); eval('var x = 2'); return [f(), x].join(','); } } a()();"
        ),
        Ok(Value::string("2,2".into()))
    );
}

#[test]
fn eval_only_assignment_does_not_mutate_an_outer_const_cell() {
    assert_eq!(
        eval(
            "function o(){ const t = 3; var f = function(){ eval('t = 4'); }; let threw = false; try { f() } catch (e) { threw = e instanceof TypeError; } return t === 3 && threw; } o();"
        ),
        Ok(Value::boolean(true))
    );
}

#[test]
fn eval_only_assignment_does_not_initialize_an_outer_tdz_cell() {
    assert_eq!(
        eval(
            "function o(){ var f = function(){ eval('t = 4'); }; let threw = false; try { f() } catch(e) { threw = e instanceof ReferenceError; } var result; try { t; result = false; } catch(e) { result = e instanceof ReferenceError; } let t = 3; return result && threw && t === 3; } o();"
        ),
        Ok(Value::boolean(true))
    );
}

#[test]
fn sloppy_eval_var_shadows_global_and_outer_in_sibling_closure() {
    assert_eq!(
        eval(
            r#"
            var outer = 1;
            function hostGlobal() {
                var readOuter = () => outer;
                var before = readOuter();
                eval("var outer = 99");
                var after = readOuter();
                return before + ":" + after + ":" + globalThis.outer;
            }
            function hostLexical() {
                var lex = 10;
                function inner() {
                    var readLex = () => lex;
                    var before = readLex();
                    eval("var lex = 77");
                    var after = readLex();
                    return before + ":" + after;
                }
                return inner() + ":" + lex;
            }
            hostGlobal() + "|" + hostLexical();
            "#
        ),
        Ok(Value::string("1:99:1|10:77:10".into()))
    );
}

#[test]
fn strict_eval_var_never_shadows_outer_in_sibling_closure() {
    assert_eq!(
        eval(
            r#"
            var outer = 1;
            function strictHost() {
                "use strict";
                var own = 5;
                var readOuter = () => outer;
                var readOwn = () => own;
                eval("var outer = 99; own = 42;");
                return readOuter() + ":" + readOwn() + ":" + outer;
            }
            function strictNested() {
                "use strict";
                let lex = 11;
                function inner() {
                    var readLex = () => lex;
                    eval("var lex = 88;");
                    return readLex();
                }
                return inner() + ":" + lex;
            }
            strictHost() + "|" + strictNested();
            "#
        ),
        Ok(Value::string("1:42:1|11:11".into()))
    );
}

#[test]
fn eval_updates_parent_declared_bindings_and_split_param_or_self_name_shadowing() {
    assert_eq!(
        eval(
            r#"
            function ownDeclared(arg) {
                var selfVal = arg;
                function helper() { return selfVal; }
                var closure = () => selfVal + helper();
                var before = closure();
                eval("selfVal = 20");
                var after = closure();
                return before + ":" + after;
            }
            function splitParams(p = 3) {
                var readP = () => p;
                var before = readP();
                eval("var p = 99");
                return before + ":" + readP() + ":" + p;
            }
            var namedExpr = function selfName(n) {
                if (n === 0) return 0;
                var readName = () => typeof selfName;
                var before = readName();
                eval("var selfName = 123");
                return before + ":" + readName() + ":" + selfName;
            };
            ownDeclared(5) + "|" + splitParams() + "|" + namedExpr(1);
            "#
        ),
        Ok(Value::string("10:40|3:99:99|function:number:123".into()))
    );
}

#[test]
fn for_let_fresh_iteration_scopes_inside_eval_function_remain_distinct() {
    assert_eq!(
        eval(
            r#"
            function loopWithEval() {
                var base = 100;
                var fns = [];
                var evalFns = [];
                for (let i = 0; i < 4; i++) {
                    eval("base += 1");
                    fns.push(() => i + base);
                    evalFns.push(() => eval("i"));
                }
                var a = fns.map(f => f()).join(",");
                var b = evalFns.map(f => f()).join(",");
                return a + "|" + b;
            }
            loopWithEval();
            "#
        ),
        Ok(Value::string("104,105,106,107|0,1,2,3".into()))
    );
}

#[cfg(feature = "perf-counters")]
#[test]
fn repeated_closures_in_sloppy_eval_function_reuse_cached_root_and_body_leases() {
    crate::reset_counters();
    let result = eval(
        r#"
        var g = 7;
        function manyClosures(a, b, c) {
            var v1 = a, v2 = b, v3 = c, v4 = 4, v5 = 5;
            eval("");
            var fns = [];
            for (var i = 0; i < 20; i++) {
                fns.push(() => g + v1 + v2 + v3 + v4 + v5);
            }
            return fns[0]() + fns[19]();
        }
        manyClosures(1, 2, 3);
        "#,
    );
    assert_eq!(result, Ok(Value::number(44.0)));
    let c = crate::counters().unwrap();
    // ScopeId(0) (Parameters) and ScopeId(1) (FunctionBody) are instantiated
    // once and reused in O(1) across all 20 closures.
    assert!(
        c.scope_lease_allocations <= 3,
        "expected cached root/body scope leases, got {} allocations",
        c.scope_lease_allocations
    );
}

#[test]
fn grandchild_closure_observes_parent_eval_shadowing_grandparent_and_global() {
    assert_eq!(
        eval(
            r#"
            var gx = 1;
            function grandparent() {
                var x = 10;
                function parent() {
                    var makeChild = () => () => [x, gx].join(":");
                    var grandchild = makeChild();
                    var before = grandchild();
                    eval("var x = 20; var gx = 2;");
                    var after = grandchild();
                    return before + "|" + after;
                }
                return parent() + "|" + x + ":" + gx;
            }
            grandparent();
            "#
        ),
        Ok(Value::string("10:1|20:2|10:1".into()))
    );
}

#[test]
fn sibling_closure_observes_eval_var_creation_and_subsequent_delete() {
    assert_eq!(
        eval(
            r#"
            var x = 100;
            function host() {
                var readX = () => x;
                var initial = readX();
                eval("var x = 1");
                var shadowed = readX();
                var deleted = eval("delete x");
                var restored = readX();
                return [initial, shadowed, deleted, restored].join(":");
            }
            function hostLexical() {
                let y = 50;
                function inner() {
                    var readY = () => y;
                    var initial = readY();
                    eval("var y = 7");
                    var shadowed = readY();
                    var deleted = eval("delete y");
                    var restored = readY();
                    return [initial, shadowed, deleted, restored].join(":");
                }
                return inner();
            }
            host() + "|" + hostLexical();
            "#
        ),
        Ok(Value::string("100:1:true:100|50:7:true:50".into()))
    );
}

#[test]
fn parent_eval_cannot_shadow_or_delete_own_param_or_hoisted_var_captured_by_closure() {
    assert_eq!(
        eval(
            r#"
            function parent(p) {
                var v = 10;
                var reader = () => p + ":" + v;
                var before = reader();
                var delRes = eval("var p = 30; var v = 20; [delete p, delete v].join(',')");
                var after = reader();
                return [before, delRes, after].join("|");
            }
            parent(5);
            "#
        ),
        Ok(Value::string("5:10|false,false|30:20".into()))
    );
}
