//! Relocation proof and observable selected-base/scope behavior.
use super::{compiler, ir::Bytecode, reg_code::RegOp};
use crate::{Value, eval};

fn body(source: &str) -> Bytecode {
    let script = qjs_parser::parse_script(source).unwrap();
    compiler::compile_script(&script)
        .unwrap()
        .reg_code
        .functions
        .first()
        .expect("expected function template")
        .bytecode
        .as_ref()
        .clone()
}

#[test]
fn empty_joined_scopes_do_not_obstruct_a_private_numeric_region() {
    let code = body("function f(a,n){var s=0;for(var i=0;i<n;i++){s+=a[i];}return s}");
    assert!(
        !code
            .reg_code
            .insts
            .iter()
            .any(|inst| inst.op == RegOp::BindingBoundary)
    );
    assert!(code.binding_plan.pc_scopes.iter().all(|id| id.0 == 0));
}

#[test]
fn every_pc_owner_is_relocated_before_a_tier_can_build_its_maps() {
    let code = body(
        "async function f(a=eval('1')){let n=0;try{for(let i=0;i<2;i++){missing=(await i,n++);}}catch(e){return n;}finally{n=3;}return n;}",
    );
    let plan = &code.binding_plan;
    let insts = &code.reg_code.insts;
    assert_eq!(plan.pc_scopes.len(), insts.len());
    assert_eq!(
        insts[plan.prologue_end.unwrap()].op,
        RegOp::FunctionPrologueEnd
    );
    assert!(!plan.exposure.sites.is_empty());
    for site in &plan.exposure.sites {
        assert!(matches!(
            insts[site.pc].op,
            RegOp::CallDirectEval | RegOp::CallDirectEvalSpread
        ));
    }
    for (index, event) in plan.references.events.iter().enumerate() {
        let boundary = insts[event.pc - 1];
        assert_eq!(boundary.op, RegOp::BindingBoundary);
        assert_ne!(boundary.flags & 2, 0);
        assert_eq!(boundary.imm as usize, index);
        assert_ne!(insts[event.pc].op, RegOp::BindingBoundary);
    }
    assert!(!plan.references.lifetimes.is_empty());
    for life in &plan.references.lifetimes {
        assert_eq!(insts[life.start].op, RegOp::BindingBoundary);
        assert_eq!(insts[life.end].op, RegOp::BindingBoundary);
    }
    for (pc, inst) in insts.iter().enumerate() {
        match inst.op {
            RegOp::Jump
            | RegOp::JumpIfFalse
            | RegOp::JumpIfTrue
            | RegOp::JumpIfNotNullish
            | RegOp::CompareJumpFalse
            | RegOp::CmpLtJumpFalse
            | RegOp::CompareConstJumpFalse
            | RegOp::CmpConstStrictEqJumpFalse
            | RegOp::CompareGlobalConstJumpFalse
            | RegOp::AbruptJump => {
                let target = inst.imm as usize;
                let leaves = plan.references.lifetimes.iter().any(|life| {
                    pc >= life.start
                        && pc < life.end
                        && !(target >= life.start && target < life.end)
                });
                if plan.pc_scopes[pc] != plan.pc_scopes[target] || leaves {
                    assert_eq!(insts[target].op, RegOp::BindingBoundary);
                }
            }
            RegOp::EnterTry => {
                let handler = &code.reg_code.try_handlers[inst.imm as usize];
                for &target in handler.catch.iter().chain(handler.finally.iter()) {
                    assert_eq!(insts[target].op, RegOp::BindingBoundary);
                }
            }
            RegOp::Yield | RegOp::Await | RegOp::YieldDelegate => {
                assert_eq!(insts[pc + 1].op, RegOp::BindingBoundary);
            }
            _ => {}
        }
    }
}

#[test]
fn a_tier_releases_a_selected_reference_at_its_explicit_end() {
    let code = body("function f(){__boundaryMissing=1}");
    let plan = &code.binding_plan.references;
    let event = plan
        .events
        .iter()
        .position(|event| !event.starts.is_empty())
        .unwrap();
    let life = &plan.lifetimes[plan.sites[plan.events[event].starts[0]].lifetime];
    let mut root = crate::context::HostRoot::script();
    let mut context = root.context();
    plan.select_checked_starts(event, &mut context).unwrap();
    assert!(
        context
            .activation
            .has_saved_references(&context.runtime.active_storage)
    );
    plan.cleanup_checked(life.start, &mut context);
    assert!(
        context
            .activation
            .has_saved_references(&context.runtime.active_storage)
    );
    plan.cleanup_checked(life.end, &mut context);
    assert!(
        !context
            .activation
            .has_saved_references(&context.runtime.active_storage)
    );
}

#[test]
fn a_global_reference_keeps_its_selected_base_across_yield() {
    assert_eq!(
        crate::eval_test262(
            "var ES=__quickjsRustEvalScript;function* g(){__boundaryName=(yield 1,ES('let __boundaryName=0;'),9);}var it=g();it.next();it.next();''+globalThis.__boundaryName+':'+__boundaryName"
        ),
        Ok(Value::string("9:0".into()))
    );
    assert_eq!(
        eval(
            "function f(){var a=[];for(let x=0;x<2;x++){a.push(()=>x);}return a.map(g=>g()).join(',');}f()"
        ),
        Ok(Value::string("0,1".into()))
    );
}

#[test]
fn non_captured_non_dynamic_scopes_elide_binding_boundaries_while_keeping_tdz() {
    let code = body(
        "function f(n){let sum=0;for(let i=0;i<n;i++){let x=i+1;if(x>0){const y=x*2;sum+=y;}}return sum;}",
    );
    assert!(
        !code
            .reg_code
            .insts
            .iter()
            .any(|inst| inst.op == RegOp::BindingBoundary),
        "non-captured, non-dynamic lexical blocks/loops should emit no BindingBoundary"
    );
    assert!(code.binding_plan.pc_scopes.iter().all(|id| id.0 == 0));

    // Captured lexical block still retains BindingBoundary checkpoints.
    let captured =
        body("function f(){let a=[];for(let i=0;i<2;i++){let x=i;a.push(()=>x);}return a;}");
    assert!(
        captured
            .reg_code
            .insts
            .iter()
            .any(|inst| inst.op == RegOp::BindingBoundary)
    );

    // 1. Loop re-entry TDZ: second iteration must throw ReferenceError before `let b`.
    assert_eq!(
        eval(
            "function f() {\
                let seen = [];\
                for (let i = 0; i < 2; i++) {\
                    try { if (i) seen.push(b); } catch (e) { seen.push(e.name); }\
                    let b = i + 10;\
                    seen.push(b);\
                }\
                return seen.join(',');\
            } f();"
        ),
        Ok(Value::string("10,ReferenceError,11".into()))
    );

    // 2. Switch case-block lexical TDZ (including loop `continue` skipping normal switch exit).
    assert_eq!(
        eval(
            "function f() {\
                let out = [];\
                for (let i = 0; i < 2; i++) {\
                    switch (i) {\
                        case 0: { let s = 1; }\
                            let x = 42;\
                            out.push(x);\
                            continue;\
                        case 1:\
                            try { out.push(x); } catch (e) { out.push(e.name); }\
                            break;\
                    }\
                }\
                return out.join(',');\
            } f();"
        ),
        Ok(Value::string("42,ReferenceError".into()))
    );

    // 3. Catch parameter shadowing and re-entry isolation.
    assert_eq!(
        eval(
            "function f() {\
                let e = 'outer';\
                let out = [];\
                for (let i = 0; i < 2; i++) {\
                    try { throw 'err' + i; }\
                    catch (e) {\
                        out.push(e);\
                        e = 'mut' + i;\
                        { try { out.push(inner); } catch (err) { out.push(err.name); } let inner = e; out.push(inner); }\
                    }\
                    out.push(e);\
                }\
                return out.join(',');\
            } f();"
        ),
        Ok(Value::string(
            "err0,ReferenceError,mut0,outer,err1,ReferenceError,mut1,outer".into()
        ))
    );

    // 4. Labelled `continue` re-entering a loop scope with `let` must re-establish TDZ.
    assert_eq!(
        eval(
            "function f() {\
                let out = [];\
                outer: for (let i = 0; i < 2; i++) {\
                    for (let j = 0; j < 2; j++) {\
                        try { if (i > 0) out.push(v); } catch (e) { out.push(e.name); }\
                        let v = i * 10 + j;\
                        out.push(v);\
                        if (j === 0) continue outer;\
                    }\
                }\
                return out.join(',');\
            } f();"
        ),
        Ok(Value::string("0,ReferenceError,10".into()))
    );
}

#[test]
fn top_level_reference_elision_respects_cross_script_global_mutations() {
    // 1. Second script adds a global `let` shadowing a global object property read by script 1's function.
    {
        let runtime = crate::Runtime::new();
        let realm = runtime.main_realm();
        realm
            .eval("globalThis.shadowed = 10; function bump() { shadowed += 5; return shadowed; }")
            .unwrap();
        assert_eq!(realm.eval("bump()"), Ok(Value::number(15.0)));
        realm.eval("let shadowed = 100;").unwrap();
        assert_eq!(realm.eval("bump()"), Ok(Value::number(105.0)));
        assert_eq!(realm.eval("globalThis.shadowed"), Ok(Value::number(15.0)));
    }

    // 2. Second script deletes a configurable global property read/updated by script 1.
    {
        let runtime = crate::Runtime::new();
        let realm = runtime.main_realm();
        realm
            .eval("globalThis.cfg = 7; function incCfg() { cfg++; return cfg; }")
            .unwrap();
        assert_eq!(realm.eval("incCfg()"), Ok(Value::number(8.0)));
        realm.eval("delete globalThis.cfg;").unwrap();
        assert_eq!(
            realm.eval("try { incCfg(); 'ok'; } catch (e) { e.name; }"),
            Ok(Value::string("ReferenceError".into()))
        );
    }

    // 3. Second script redefines a global property as an accessor via Object.defineProperty on globalThis,
    //    and redefining a non-configurable global `var` as an accessor still rejects properly.
    {
        let runtime = crate::Runtime::new();
        let realm = runtime.main_realm();
        realm
            .eval(
                "globalThis.acc = 1; var fixedVar = 2; function incAcc() { acc += 3; return acc; }",
            )
            .unwrap();
        assert_eq!(realm.eval("incAcc()"), Ok(Value::number(4.0)));
        realm
            .eval(
                "var gets = 0, sets = 0, backing = 20;\
                 Object.defineProperty(globalThis, 'acc', {\
                     get() { gets++; return backing; },\
                     set(v) { sets++; backing = v; },\
                     configurable: true\
                 });",
            )
            .unwrap();
        assert_eq!(
            realm.eval("incAcc() + ':' + gets + ':' + sets + ':' + backing"),
            Ok(Value::string("23:2:1:23".into()))
        );
        // Re-running a top-level compound update in a second script observes the accessor too.
        assert_eq!(
            realm.eval("acc++; acc + ':' + gets + ':' + sets + ':' + backing"),
            Ok(Value::string("24:4:2:24".into()))
        );
        // Non-configurable global `var` cannot be redefined as an accessor.
        assert_eq!(
            realm.eval(
                "try { Object.defineProperty(globalThis, 'fixedVar', { get() { return 9; } }); 'ok'; } catch (e) { e.name; }"
            ),
            Ok(Value::string("TypeError".into()))
        );
    }
}

#[test]
fn wave13b_lazy_function_prologue_end_preserves_split_scope_eval_and_generator_semantics() {
    let out = eval(
        r#"
        function defNoEval(a = 1, b = a + 2) {
            var x = a * 10 + b;
            return x;
        }
        let sum = 0;
        for (let i = 0; i < 20; i++) {
            sum += defNoEval(i);
        }
        function bodyEvalShadowsParam(a = 1, readParam = () => a) {
            var inner = eval("var a = 99; a");
            return inner + ":" + a + ":" + readParam();
        }
        function paramEvalStaysInParamScope(a = eval("var y = 7; y"), readZ = () => typeof z) {
            eval("var z = 8");
            return a + ":" + typeof y + ":" + eval("typeof y") + ":" + readZ() + ":" + z;
        }
        function* genDefault(a = 3, b = a + 4) {
            yield a;
            yield b;
            return a + b;
        }
        let g = genDefault();
        let g1 = g.next().value;
        let g2 = g.next().value;
        let g3 = g.next().value;
        [
            sum,
            bodyEvalShadowsParam(),
            bodyEvalShadowsParam(5),
            paramEvalStaysInParamScope(),
            g1 + "," + g2 + "," + g3,
        ].join("|");
        "#,
    );
    assert_eq!(
        out,
        Ok(Value::string(
            "2130|99:99:1|99:99:5|7:number:number:undefined:8|3,7,10".into()
        ))
    );
}
