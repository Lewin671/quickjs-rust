//! Declaration identities and positional routes, independent of live frames.

use super::*;
use crate::binding::{BindingKind, InitPolicy, ScopeKind};
use crate::bytecode::{binding_captures::CaptureRoute, compiler::compile_script};

fn compile(source: &str) -> Bytecode {
    compile_script(&qjs_parser::parse_script(source).unwrap()).unwrap()
}

fn functions(code: &Bytecode) -> Vec<&Bytecode> {
    code.reg_code
        .functions
        .iter()
        .map(|tpl| tpl.bytecode.as_ref())
        .collect()
}

#[test]
fn captures_follow_received_order_across_parent_local_and_received_cells() {
    let root = compile(
        "function outer(a) { let z = 1; return function middle(b) { return () => a + z + b; }; }",
    );
    let outer = functions(&root)[0];
    let middle = functions(outer)[0];
    let inner = functions(middle)[0];
    for (index, &slot) in middle.received_upvalue_slots().iter().enumerate() {
        let name = &middle.locals[slot].name;
        assert_eq!(
            middle.binding_plan.received[index],
            CaptureRoute::ParentLocal(crate::binding::LocalSlot(outer.local_slot(name).unwrap()))
        );
    }
    for (index, &slot) in inner.received_upvalue_slots().iter().enumerate() {
        let name = &inner.locals[slot].name;
        let parent = middle.local_slot(name).unwrap();
        let expected = middle.binding_plan.received_indices[parent].map_or(
            CaptureRoute::ParentLocal(crate::binding::LocalSlot(parent)),
            CaptureRoute::ParentUpvalue,
        );
        assert_eq!(inner.binding_plan.received[index], expected);
    }
}

#[test]
fn descriptors_keep_parameter_body_catch_loop_and_class_name_boundaries() {
    let root = compile(
        "function f(a = 1) { var x; let y; try {} catch (err) { let c; } for (let i = 0; i < 1; i++) { const v = i; } class C {} }",
    );
    let body = functions(&root)[0];
    let plan = &body.binding_plan;
    assert_eq!(plan.scopes[0].kind, ScopeKind::Parameters);
    assert_eq!(plan.scopes[1].kind, ScopeKind::FunctionBody);
    let parameter = plan.scopes[0].lookup["a"];
    assert_eq!(plan.bindings[parameter.0].kind, BindingKind::Parameter);
    let variable = plan.scopes[1].lookup["x"];
    assert_eq!(
        plan.bindings[variable.0].initialization,
        InitPolicy::Undefined
    );
    let lexical = plan.scopes[1].lookup["y"];
    assert_eq!(
        plan.bindings[lexical.0].initialization,
        InitPolicy::Uninitialized
    );
    for (kind, name) in [
        (ScopeKind::Catch, "err"),
        (ScopeKind::Loop, "i"),
        (ScopeKind::ClassName, "C"),
    ] {
        let scope = plan
            .scopes
            .iter()
            .find(|scope| scope.kind == kind && scope.lookup.contains_key(name))
            .unwrap();
        assert!(scope.parent.is_some());
        assert_ne!(scope.lookup[name], parameter);
    }
}

#[test]
fn closure_exposure_keeps_future_tdz_and_excludes_inactive_sibling_blocks() {
    let root = compile(
        "function f(value) { { let sibling = 1; } { let read = () => eval('future + value'); let future = 2; return read; } }",
    );
    let body = functions(&root)[0];
    assert!(body.has_dynamic_scope_tree());
    let site = body
        .binding_plan
        .exposure
        .sites
        .iter()
        .find(|site| {
            body.reg_code.insts[site.pc].op == crate::bytecode::reg_code::RegOp::NewFunction
        })
        .unwrap();
    let names: Vec<_> = site
        .scopes
        .iter()
        .flat_map(|scope| {
            body.binding_plan.scopes[scope.0]
                .lookup
                .keys()
                .map(String::as_str)
        })
        .collect();
    assert!(names.contains(&"value"));
    assert!(names.contains(&"future"));
    assert!(!names.contains(&"sibling"));
    let future = body
        .binding_plan
        .scopes
        .iter()
        .find_map(|scope| scope.lookup.get("future"))
        .unwrap();
    assert_eq!(
        body.binding_plan.bindings[future.0].initialization,
        InitPolicy::Uninitialized
    );
}

#[test]
fn transitive_eval_demand_includes_methods_fields_and_deferred_private_keys() {
    for source in [
        "function f(x) { return () => () => eval('x'); }",
        "function f(x) { return function () { return function () { return eval('x'); }; }; }",
        "function f(x) { return class { method() { return eval('x'); } }; }",
        "function f(x) { return class { field = eval('x'); }; }",
        "function f(x) { return class { #p; [(#p in {}, eval('x'))]() {} }; }",
    ] {
        let root = compile(source);
        let body = functions(&root)[0];
        assert!(body.has_dynamic_scope_tree(), "{source}");
        assert!(
            body.binding_plan
                .exposure
                .sites
                .iter()
                .any(|site| site.scopes.contains(&crate::binding::ScopeId(0))),
            "{source}"
        );
    }
    assert!(!functions(&compile("function f(x) { return () => x; }"))[0].has_dynamic_scope_tree());
}

#[test]
fn duplicate_parameter_routes_and_shadowed_declarations_keep_distinct_identities() {
    let root = compile("function f(a, a) { { let a; } return a; }");
    let body = functions(&root)[0];
    assert_eq!(body.parameter_slots().len(), 2);
    let inputs = body.parameter_slots();
    assert_ne!(inputs[0], inputs[1]);
    assert!(body.locals[inputs[0]].compiler_temporary);
    assert_eq!(body.locals[inputs[1]].name, "a");
    assert_eq!(
        &*body.binding_plan.parameters.mapped_slots,
        &[None, Some(inputs[1])]
    );
    let bindings: Vec<_> = body
        .binding_plan
        .bindings
        .iter()
        .filter(|meta| meta.name == "a")
        .collect();
    assert_eq!(bindings.len(), 2);
    assert_ne!(bindings[0].id, bindings[1].id);
    assert_ne!(bindings[0].slot, bindings[1].slot);
}

#[test]
fn with_scope_keeps_its_variable_target_and_ordered_parent() {
    let root = compile("function f(x) { with ({}) { eval('var x = 2'); } }");
    let body = functions(&root)[0];
    let site = body
        .binding_plan
        .exposure
        .sites
        .iter()
        .find(|site| {
            body.reg_code.insts[site.pc].op == crate::bytecode::reg_code::RegOp::CallDirectEval
        })
        .unwrap();
    let scopes: Vec<_> = site
        .scopes
        .iter()
        .map(|id| &body.binding_plan.scopes[id.0])
        .collect();
    let with = scopes
        .iter()
        .find(|scope| scope.kind == ScopeKind::With)
        .unwrap();
    assert_eq!(with.variable_target, crate::binding::ScopeId(0));
    assert_eq!(with.parent, Some(crate::binding::ScopeId(1)));
    assert_eq!(scopes.last().unwrap().parent, Some(with.id));
    assert!(with.declarations.is_empty());
}

#[test]
fn simple_parameters_share_the_variable_environment_with_body_vars() {
    for (source, target) in [
        ("function f(a) { var b; }", 0),
        ("function f(a = 1) { var b; }", 1),
    ] {
        let root = compile(source);
        let body = functions(&root)[0];
        assert_eq!(body.binding_plan.scopes[1].variable_target.0, target);
        let variable = body.binding_plan.scopes[target].lookup["b"];
        assert_eq!(
            body.binding_plan.bindings[variable.0].kind,
            BindingKind::Var
        );
    }
}

#[test]
fn eval_demand_owns_arguments_in_the_parameter_descriptor() {
    let root = compile("function f(x){eval('arguments[0]=2');return x}f(1);");
    let body = functions(&root)[0];
    let id = body.binding_plan.scopes[0].lookup["arguments"];
    let meta = &body.binding_plan.bindings[id.0];
    assert_eq!(meta.kind, BindingKind::Arguments);
    assert!(!body.locals[meta.slot.0].from_env);
    assert!(matches!(
        body.binding_plan.initial_slots[meta.slot.0],
        InitialSlot::Arguments
    ));
}

#[test]
fn variable_boundary_splits_only_for_parameter_expressions() {
    for params in ["c,...rest", "{c}", "[c]", "...c"] {
        let root = compile(&format!("function f({params}){{eval('var c;');return c;}}"));
        let f = functions(&root)[0];
        assert_eq!(
            f.binding_plan.scopes[1].variable_target,
            crate::binding::ScopeId(0),
            "{params}"
        );
    }
    for params in ["c=1", "{c=1}", "[c=1]", "{['c']:c}", "...[c=1]"] {
        let root = compile(&format!("function f({params}){{eval('var c;');return c;}}"));
        let f = functions(&root)[0];
        assert_eq!(
            f.binding_plan.scopes[1].variable_target,
            crate::binding::ScopeId(1),
            "{params}"
        );
    }
}

#[test]
fn non_escaping_for_let_elides_fresh_iteration_scope() {
    use crate::bytecode::reg_code::RegOp;

    for source in [
        "function f() { var s = 0; for (let i = 0; i < 10; i++) s += i; return s; }",
        "function f(a) { var s = 0; for (let x of a) s += x; return s; }",
        "function f(o) { var s = ''; for (let k in o) s += k; return s; }",
        "function f() { var s = 0; for (let i = 0; i < 3; i++) { let j = i; var g = () => j; s += g(); } return s; }",
    ] {
        let root = compile(source);
        let body = functions(&root)[0];
        assert!(
            body.reg_code
                .insts
                .iter()
                .all(|inst| inst.op != RegOp::FreshIterationScope),
            "expected FreshIterationScope elision for `{source}`"
        );
    }

    for source in [
        "function f() { var fs = []; for (let i = 0; i < 3; i++) fs.push(() => i); return fs; }",
        "function f() { var fs = []; for (let i = 0; (fs.push(() => i), i < 3); i++) {} return fs; }",
        "function f() { var fs = []; for (let i = 0; i < 3; (fs.push(() => i), i++)) {} return fs; }",
        "function f() { var fs = []; for (let i = 0; i < 3; i++) { function g() { return i; } fs.push(g); } return fs; }",
        "function f() { var cs = []; for (let i = 0; i < 3; i++) { class C { m() { return i; } } cs.push(new C()); } return cs; }",
        "function f() { var cs = []; for (let i = 0; i < 3; i++) { class C { v = i; } cs.push(new C()); } return cs; }",
        "function f() { var cs = []; for (let i = 0; i < 3; i++) { class C { static { cs.push(() => i); } } } return cs; }",
        "function f() { var fs = []; for (let i = 0; i < 3; i++) { eval('fs.push(() => i)'); } return fs; }",
        "function f(o) { var s = 0; for (let i = 0; i < 3; i++) { with (o) { s += i; } } return s; }",
    ] {
        let root = compile(source);
        let body = functions(&root)[0];
        assert!(
            body.reg_code
                .insts
                .iter()
                .any(|inst| inst.op == RegOp::FreshIterationScope),
            "expected FreshIterationScope retained for `{source}`"
        );
    }
}

#[test]
fn for_let_per_iteration_semantics_hold_across_captures_eval_class_with_and_control_flow() {
    let result = crate::eval(
        r#"
        function run() {
            // 1. Nested for (let ...) with break/continue and body mutation.
            const out = [];
            for (let i = 0; i < 4; i++) {
                if (i === 1) continue;
                for (let j = 0; j < 3; j++) {
                    if (j === 2) break;
                    const capturedI = i;
                    out.push(() => `${i}:${j}:${capturedI}`);
                    j += 0;
                }
                i += 1;
            }
            const r1 = out.map(fn => fn()).join(",");

            // 2. Closure in test and update expressions.
            const testFns = [];
            const updFns = [];
            for (let i = 0; (testFns.push(() => i), i < 3); (updFns.push(() => i), i++)) {
                i += 10;
                i -= 10;
            }
            const r2 = testFns.map(f => f()).join(",") + "|" + updFns.map(f => f()).join(",");

            // 3. Class declaration, function declaration, direct eval, and with in loop body.
            const cls = [];
            const fns = [];
            const evs = [];
            for (let i = 0; i < 3; i++) {
                class C {
                    x = i;
                    #p() { return i * 10; }
                    read() { return this.x + this.#p(); }
                }
                cls.push(new C());
                function getI() { return i; }
                fns.push(getI);
                eval("evs.push(() => i)");
            }
            let withSum = 0;
            const obj = { a: 1 };
            for (let i = 0; i < 3; i++) {
                with (obj) { withSum += a + i; }
            }
            const r3 = [
                cls.map(c => c.read()).join(","),
                fns.map(f => f()).join(","),
                evs.map(f => f()).join(","),
                withSum,
            ].join("|");

            // 4. Non-escaping nested for (let ...) with mutation, break, continue.
            let plain = 0;
            for (let i = 0; i < 10; i++) {
                if (i === 3) continue;
                if (i === 8) break;
                for (let j = 0; j < 3; j++) {
                    plain += i * 10 + j;
                }
            }
            return `${r1}#${r2}#${r3}#${plain}`;
        }
        run();
        "#,
    )
    .expect("eval should succeed");
    assert_eq!(
        result.string_to_utf8_lossy().as_deref(),
        Some("1:0:0,1:1:0,3:0:2,3:1:2#0,1,2,3|1,2,3#0,11,22|0,1,2|0,1,2|6#771")
    );
}

#[test]
fn non_escaping_unconditional_const_elides_clear_local_and_keeps_static_store() {
    use crate::bytecode::reg_code::{FLAG_LOCAL_OP_STATIC, RegOp};

    let root = compile(
        "function f() { var s = 0; for (let i = 0; i < 10; i++) { const k = i; s += k; } return s; }",
    );
    let body = functions(&root)[0];
    assert!(
        body.reg_code
            .insts
            .iter()
            .all(|inst| inst.op != RegOp::ClearLocal),
        "expected ClearLocal elided for non-escaping TDZ-unobservable loop bindings"
    );
    let static_stores = body
        .reg_code
        .insts
        .iter()
        .filter(|inst| {
            matches!(inst.op, RegOp::StoreLocal | RegOp::StoreConstLocal)
                && (inst.flags & FLAG_LOCAL_OP_STATIC) != 0
        })
        .count();
    assert!(
        static_stores >= 2,
        "expected FLAG_LOCAL_OP_STATIC on pre-initialized loop let/const stores (got {static_stores})"
    );

    // Observable TDZ / const re-assignment must NOT pre-initialize and must retain ClearLocal
    // on reachable declarations.
    for tdz_src in [
        "function f(flag) { if (flag) return x; let x = 1; return x; }",
        "function f() { const k = k + 1; return k; }",
        "function f() { for (let i = 0; i < 3; i++) { if (i === 1) return k; const k = i; } }",
        "function f() { const c = 1; c = 2; return c; }",
    ] {
        let root = compile(tdz_src);
        let body = functions(&root)[0];
        assert!(
            body.reg_code
                .insts
                .iter()
                .any(|inst| inst.op == RegOp::ClearLocal),
            "expected ClearLocal retained for `{tdz_src}`"
        );
    }
    let unreach_root = compile("function f() { return x; let x = 1; }");
    assert_eq!(
        functions(&unreach_root)[0]
            .binding_plan
            .preinit_non_tdz_mask,
        0
    );
}

#[test]
fn tdz_and_const_assignment_errors_survive_clear_local_elision() {
    let result = crate::eval(
        r#"
        function run() {
            const errs = [];
            function catchName(fn) {
                try { fn(); return "ok"; } catch (e) { return e.name; }
            }
            // 1. Read before initialization in straight-line & self-init.
            errs.push(catchName(() => { let a = b; let b = 1; return a; }));
            errs.push(catchName(() => { const k = k + 1; return k; }));
            // 2. TDZ inside a loop body after continue on an earlier iteration.
            errs.push(catchName(() => {
                for (let i = 0; i < 3; i++) {
                    if (i === 0) { const k = 10; continue; }
                    if (i === 1) { return k; }
                    const k = i;
                }
            }));
            // 3. TDZ across switch cases.
            errs.push(catchName(() => {
                switch (2) {
                    case 1: let x = 1; break;
                    case 2: return x;
                }
            }));
            // 4. Assignment to const throws TypeError (including discarded & update).
            errs.push(catchName(() => { const c = 1; c = 2; }));
            errs.push(catchName(() => { const c = 1; c++; }));
            errs.push(catchName(() => { const c = 'a'; c += 'b'; }));
            // 5. Non-escaping loop const still evaluates accurately with continue/break.
            let sum = 0;
            for (let i = 0; i < 6; i++) {
                if (i === 2) continue;
                const k = i * 2;
                sum += k;
                if (i === 4) break;
            }
            errs.push(String(sum));
            return errs.join(",");
        }
        run();
        "#,
    )
    .expect("eval should succeed");
    assert_eq!(
        result.string_to_utf8_lossy().as_deref(),
        Some(
            "ReferenceError,ReferenceError,ReferenceError,ReferenceError,TypeError,TypeError,TypeError,16"
        )
    );
}

#[test]
fn global_block_lexicals_get_authoritative_and_static_flags_while_vars_and_realm_lexicals_stay_excluded()
 {
    use crate::bytecode::reg_code::{
        FLAG_SPEC_BIN_STATIC, FLAG_SPEC_CMP_STATIC, FLAG_UPDATE_STATIC, RegOp,
    };

    let block_root =
        compile("{ let c = 0; for (let i = 0; i < 10; i++) { const k = i + 1; c = c + k; } c; }");
    let clean = block_root.authoritative_mask_clean();
    for name in ["c", "i", "k"] {
        let slot = block_root
            .locals
            .iter()
            .position(|l| l.name == name)
            .unwrap_or_else(|| panic!("missing local `{name}`"));
        assert_ne!(
            clean & (1_u128 << slot),
            0,
            "top-level block lexical `{name}` should be authoritative"
        );
    }
    assert!(
        block_root
            .reg_code
            .insts
            .iter()
            .all(|i| !matches!(i.op, RegOp::ClearLocal | RegOp::FreshIterationScope)),
        "expected ClearLocal and FreshIterationScope elided in top-level block loop"
    );
    assert!(
        block_root
            .reg_code
            .insts
            .iter()
            .any(|i| i.op == RegOp::Add && (i.flags & FLAG_SPEC_BIN_STATIC) != 0),
        "expected FLAG_SPEC_BIN_STATIC on Add in top-level block loop"
    );
    assert!(
        block_root
            .reg_code
            .insts
            .iter()
            .any(|i| i.op == RegOp::CmpLtJumpFalse && (i.flags & FLAG_SPEC_CMP_STATIC) != 0),
        "expected FLAG_SPEC_CMP_STATIC on CmpLtJumpFalse in top-level block loop"
    );
    assert!(
        block_root
            .reg_code
            .insts
            .iter()
            .any(|i| i.op == RegOp::UpdateLocal && (i.flags & FLAG_UPDATE_STATIC) != 0),
        "expected FLAG_UPDATE_STATIC on UpdateLocal in top-level block loop"
    );

    let mixed_root =
        compile("var gv = 0; let gl = 1; const gc = 2; { let blk = 3; blk = blk + 1; }");
    let mixed_clean = mixed_root.authoritative_mask_clean();
    for excluded in ["gv", "gl", "gc"] {
        let slot = mixed_root
            .locals
            .iter()
            .position(|l| l.name == excluded)
            .unwrap_or_else(|| panic!("missing local `{excluded}`"));
        assert_eq!(
            mixed_clean & (1_u128 << slot),
            0,
            "top-level var/realm lexical `{excluded}` must NOT be authoritative"
        );
    }
    let blk_slot = mixed_root
        .locals
        .iter()
        .position(|l| l.name == "blk")
        .expect("missing local `blk`");
    assert_ne!(
        mixed_clean & (1_u128 << blk_slot),
        0,
        "block lexical `blk` inside global script must be authoritative"
    );
}

#[test]
fn global_block_and_cross_script_cross_realm_lexical_semantics_hold() {
    let rt = crate::Runtime::new();
    let realm1 = rt.main_realm();
    let v = realm1
        .eval("{ let c = 0; for (let i = 0; i < 10; i++) { const k = i; c = c + k; } c; }")
        .expect("top-level block loop should succeed");
    assert_eq!(v, crate::Value::number(45.0));

    // Lazy class capture & closure capture inside a global block.
    let v2 = realm1
        .eval(
            r#"
            {
                let x = 10;
                const a = x + 1;
                class C { m() { x += 5; return x; } }
                const b = new C().m();
                const c = x + 2;
                `${a}:${b}:${c}`;
            }
            "#,
        )
        .expect("global block class capture should succeed");
    assert_eq!(v2.string_to_utf8_lossy().as_deref(), Some("11:15:17"));

    // Cross-script top-level let/const visibility, mutability, const TypeError, and block isolation.
    realm1
        .eval("let sharedLet = 10; const sharedConst = 20; { let hidden = 99; }")
        .expect("script 1 should succeed");
    let sum = realm1
        .eval("sharedLet += 5; sharedLet + sharedConst;")
        .expect("script 2 should see script 1 lexicals");
    assert_eq!(sum, crate::Value::number(35.0));
    let err_const = realm1
        .eval("try { sharedConst = 1; 'ok'; } catch (e) { e.name; }")
        .expect("const assign catch");
    assert_eq!(
        err_const.string_to_utf8_lossy().as_deref(),
        Some("TypeError")
    );
    let err_hidden = realm1
        .eval("try { hidden; } catch (e) { e.name; }")
        .expect("hidden block let catch");
    assert_eq!(
        err_hidden.string_to_utf8_lossy().as_deref(),
        Some("ReferenceError")
    );

    // Cross-realm isolation: a second Realm in the same Runtime does not see realm1's lexicals.
    let realm2 = rt.create_realm();
    let iso = realm2
        .eval("try { sharedLet; } catch (e) { e.name; }")
        .expect("cross-realm check");
    assert_eq!(
        iso.string_to_utf8_lossy().as_deref(),
        Some("ReferenceError")
    );
}

#[test]
fn realm_lexical_inline_cell_paths_preserve_tdz_const_accessors_and_generation() {
    // 1. Top-level let accumulator with both `for (let i)` and `for (var i)` plus `c++` / `c = const`.
    let r1 = crate::eval(
        r#"
        let c = 0;
        for (let i = 0; i < 20; i++) { c = c + i; }
        for (var j = 0; j < 10; j++) { c = c + j; }
        c++;
        let d = c;
        d = 7;
        `${c}:${d}`;
        "#,
    )
    .expect("top-level let loop should succeed");
    assert_eq!(r1.string_to_utf8_lossy().as_deref(), Some("236:7"));

    // 2. Top-level const assignment / binary-assign / update still throws TypeError without mutating.
    let r2 = crate::eval(
        r#"
        const k = 10;
        const errs = [];
        try { k = 20; errs.push("ok1"); } catch (e) { errs.push(e.name); }
        try { k = k + 1; errs.push("ok2"); } catch (e) { errs.push(e.name); }
        try { k++; errs.push("ok3"); } catch (e) { errs.push(e.name); }
        errs.push(String(k));
        errs.join(",");
        "#,
    )
    .expect("top-level const checks should succeed");
    assert_eq!(
        r2.string_to_utf8_lossy().as_deref(),
        Some("TypeError,TypeError,TypeError,10")
    );

    // 3. Top-level TDZ still throws ReferenceError across read, binary, assign, and update.
    for src in [
        "let out = tdz + 1; let tdz = 2; out;",
        "tdz = 1; let tdz = 2;",
        "tdz = tdz + 1; let tdz = 2;",
        "tdz++; let tdz = 2;",
    ] {
        let err = crate::eval(src).expect_err(&format!("expected TDZ error for `{src}`"));
        assert!(
            err.message.contains("ReferenceError")
                || err
                    .thrown
                    .as_ref()
                    .is_some_and(|v| format!("{v:?}").contains("ReferenceError")),
            "expected ReferenceError for `{src}`, got {err:?}"
        );
    }

    // 4. globalThis property does not alias top-level let, while globalThis accessors & var stay synced.
    let rt_acc = crate::Runtime::new();
    let realm_acc = rt_acc.main_realm();
    let r4 = realm_acc
        .eval(
            r#"
            globalThis.c = 999;
            let c = 1;
            for (let i = 0; i < 5; i++) { c = c + i; }
            let gets = 0, sets = 0;
            Object.defineProperty(globalThis, "accG", {
                get() { gets++; return 10; },
                set(v) { sets += v; },
                configurable: true,
            });
            accG = accG + 5;
            var gData = 10;
            globalThis.gData = 20;
            gData = gData + 5;
            `${c}:${globalThis.c}:${gets}:${sets}:${gData}:${globalThis.gData}`;
            "#,
        )
        .expect("globalThis independence and accessor/var check should succeed");
    assert_eq!(
        r4.string_to_utf8_lossy().as_deref(),
        Some("11:999:1:15:25:25")
    );

    // 5. Cross-script generation bump mid-loop preserves top-level let updates.
    let rt = crate::Runtime::new();
    let realm = rt.main_realm();
    realm
        .eval("let acc = 0;")
        .expect("script 1 should declare acc");
    let r5 = realm
        .eval(
            r#"
            const indirect = eval;
            for (let i = 0; i < 6; i++) {
                if (i === 3) indirect("let bumped = 100;");
                acc = acc + i;
            }
            acc;
            "#,
        )
        .expect("script 2 across generation bump should succeed");
    assert_eq!(r5, crate::Value::number(15.0));
}

#[test]
fn fused_local_receiver_tdz_is_preserved_across_all_shapes() {
    use crate::bytecode::reg_code::RegOp;

    // 1. Direct preinit_non_tdz_mask checks: fused GetPropNamed (`q.length`) and
    //    fused GetPropIndex (`q[0]`) before initialization must NOT pre-initialize `q`.
    for src in [
        "function f() { q.length; let q = 'a'; }",
        "function f() { q[0]; let q = ['a']; }",
        "function f() { for (var i = 0; i < 2; i++) { switch (i) { case 0: let q = 'a'; break; case 1: q.length; } } }",
        "function f() { for (var i = 0; i < 2; i++) { switch (i) { case 0: const q = ['a']; break; case 1: q[0]; } } }",
    ] {
        let root = compile(src);
        let body = functions(&root)[0];
        let q_slot = body
            .locals
            .iter()
            .position(|l| l.name == "q")
            .unwrap_or_else(|| panic!("missing local `q` in `{src}`"));
        assert_eq!(
            body.binding_plan.preinit_non_tdz_mask & (1_u128 << q_slot),
            0,
            "fused receiver TDZ must exclude `q` from preinit_non_tdz_mask in `{src}`"
        );
        assert!(
            body.reg_code
                .insts
                .iter()
                .any(|inst| inst.op == RegOp::ClearLocal && inst.a as usize == q_slot),
            "expected ClearLocal retained for `q` in `{src}`"
        );
    }

    // Positive control: initialized-first `q` read only via fused receivers still elides ClearLocal.
    let ok_root = compile("function f() { let q = 'a'; return q.length + q[0].length; }");
    let ok_body = functions(&ok_root)[0];
    let ok_q = ok_body
        .locals
        .iter()
        .position(|l| l.name == "q")
        .expect("missing local `q`");
    assert_ne!(
        ok_body.binding_plan.preinit_non_tdz_mask & (1_u128 << ok_q),
        0,
        "initialized-first `q` with fused reads should stay pre-initialized"
    );

    // 2. Runtime semantics for every TDZ shape (let, const, class, GetPropNamed, GetPropIndex,
    //    typeof, nested member, new, class extends, loop/switch stale value, top-level block).
    let sync = crate::eval(
        r#"
        function catchCtor(fn) {
            try { return "NOERR:" + fn(); } catch (e) { return e.constructor.name; }
        }
        const results = [
            // Shape A: straight-line fused GetPropNamed (let, const, class)
            catchCtor(() => { q.length; let q = "a"; }),
            catchCtor(() => { q.length; const q = "a"; }),
            catchCtor(() => { q.prototype; class q {} }),
            // Shape B: loop + switch stale-value TDZ (let, const, class)
            catchCtor(() => {
                for (var i = 0; i < 2; i++) {
                    switch (i) { case 0: let q = "a"; break; case 1: q.length; }
                }
                return "no error";
            }),
            catchCtor(() => {
                for (var i = 0; i < 2; i++) {
                    switch (i) { case 0: const q = "a"; break; case 1: q.length; }
                }
                return "no error";
            }),
            catchCtor(() => {
                for (var i = 0; i < 2; i++) {
                    switch (i) { case 0: class q {} break; case 1: q.prototype; }
                }
                return "no error";
            }),
            // Fused GetPropIndex (`q[0]`) straight-line & loop/switch
            catchCtor(() => { q[0]; let q = ["a"]; }),
            catchCtor(() => {
                for (var i = 0; i < 2; i++) {
                    switch (i) { case 0: let q = ["a"]; break; case 1: q[0]; }
                }
                return "no error";
            }),
            // Compound / derived fused-receiver expressions
            catchCtor(() => { typeof q.x; let q = { x: 1 }; }),
            catchCtor(() => { q.x.y; let q = { x: { y: 1 } }; }),
            catchCtor(() => { new q.X(); let q = { X: function() {} }; }),
            catchCtor(() => { class X extends q.Y {} let q = { Y: class {} }; }),
        ];
        // Top-level block variants
        try { { q.length; let q = "a"; } results.push("NOERR"); } catch (e) { results.push(e.constructor.name); }
        try { { q[0]; let q = ["a"]; } results.push("NOERR"); } catch (e) { results.push(e.constructor.name); }
        results.join(",");
        "#,
    )
    .expect("sync fused-receiver TDZ suite should succeed");
    assert_eq!(
        sync.string_to_utf8_lossy().as_deref(),
        Some(
            "ReferenceError,ReferenceError,ReferenceError,ReferenceError,ReferenceError,ReferenceError,ReferenceError,ReferenceError,ReferenceError,ReferenceError,ReferenceError,ReferenceError,ReferenceError,ReferenceError"
        )
    );

    // 3. Async function variants (straight-line named/index + loop/switch stale value).
    let async_out = crate::eval(
        r#"
        const out = [];
        async function a1() { q.length; let q = "a"; }
        async function a2() { q[0]; let q = ["a"]; }
        async function a3() {
            for (var i = 0; i < 2; i++) {
                switch (i) { case 0: let q = "a"; break; case 1: q.length; }
            }
            return "no error";
        }
        async function a4() {
            await Promise.resolve();
            for (var i = 0; i < 2; i++) {
                switch (i) { case 0: const q = ["a"]; break; case 1: q[0]; }
            }
            return "no error";
        }
        a1().then(() => out.push("NOERR"), e => out.push(e.constructor.name));
        a2().then(() => out.push("NOERR"), e => out.push(e.constructor.name));
        a3().then(() => out.push("NOERR"), e => out.push(e.constructor.name));
        a4().then(() => out.push("NOERR"), e => out.push(e.constructor.name));
        out;
        "#,
    )
    .expect("async fused-receiver TDZ suite should succeed");
    let crate::ValueOwned::Array(arr) = async_out.into_owned() else {
        panic!("expected array");
    };
    assert_eq!(
        arr.to_vec(),
        vec![
            crate::Value::string("ReferenceError".into()),
            crate::Value::string("ReferenceError".into()),
            crate::Value::string("ReferenceError".into()),
            crate::Value::string("ReferenceError".into()),
        ]
    );
}

#[test]
fn top_level_loop_and_switch_lexicals_stay_out_of_global_lexicals_and_elide_fresh_iteration_scope()
{
    use crate::bytecode::reg_code::RegOp;

    for source in [
        "for (let x = 0; x < 2; x++) {}",
        "for (const x = 0; false; ) {}",
        "for (const x of [1, 2]) {}",
        "for (let x in { a: 1 }) {}",
        "switch (1) { case 1: let x = 1; break; }",
        "switch (1) { case 1: const x = 1; break; }",
    ] {
        let root = compile(source);
        assert!(
            !root.binding_plan.has_realm_lexicals,
            "expected no realm_lexical_slots for `{source}`"
        );
        assert!(
            root.reg_code
                .insts
                .iter()
                .all(|inst| inst.op != RegOp::FreshIterationScope),
            "expected FreshIterationScope elided for non-capturing top-level `{source}`"
        );
        assert!(
            root.global_lexical_names().is_empty(),
            "expected empty global_lexical_names for `{source}`, got {:?}",
            root.global_lexical_names()
        );
    }

    // Same check on the `$262.evalScript` compilation path (`compile_direct_eval_script`
    // + `mark_script_lexical_routes`).
    for source in [
        "for (let x = 0; x < 2; x++) {}",
        "for (const x of [1, 2]) {}",
        "for (let x in { a: 1 }) {}",
        "switch (1) { case 1: let x = 1; break; }",
    ] {
        let script = qjs_parser::parse_script(source).expect("parse");
        let mut eval_script =
            crate::bytecode::compile_direct_eval_script_with_stack_window(&script, false, None)
                .expect("compile");
        eval_script.mark_script_lexical_routes();
        assert!(
            !eval_script.binding_plan.has_realm_lexicals,
            "expected no realm_lexical_slots for evalScript `{source}`"
        );
        assert!(
            eval_script
                .reg_code
                .insts
                .iter()
                .all(|inst| inst.op != RegOp::FreshIterationScope),
            "expected FreshIterationScope elided for non-capturing evalScript `{source}`"
        );
        assert!(
            eval_script.global_lexical_names().is_empty(),
            "expected empty global_lexical_names for evalScript `{source}`, got {:?}",
            eval_script.global_lexical_names()
        );
    }

    // Capturing top-level `for (let ...)` MUST still retain `FreshIterationScope`.
    for source in [
        "var fs = []; for (let x = 0; x < 3; x++) fs.push(() => x);",
        "var fs = []; for (const x of [1, 2]) fs.push(() => x);",
        "var fs = []; for (let x in { a: 1 }) fs.push(() => x);",
    ] {
        let root = compile(source);
        assert!(
            root.reg_code
                .insts
                .iter()
                .any(|inst| inst.op == RegOp::FreshIterationScope),
            "expected FreshIterationScope retained for capturing top-level `{source}`"
        );
        assert!(
            root.global_lexical_names().is_empty(),
            "expected empty global_lexical_names for `{source}`, got {:?}",
            root.global_lexical_names()
        );
    }
}
