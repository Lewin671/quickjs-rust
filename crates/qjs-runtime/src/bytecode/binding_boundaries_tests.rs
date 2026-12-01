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
            | RegOp::CompareLocalsJumpFalse
            | RegOp::CompareLocalConstJumpFalse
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
    assert!(context.activation.has_saved_references());
    plan.cleanup_checked(life.start, &mut context);
    assert!(context.activation.has_saved_references());
    plan.cleanup_checked(life.end, &mut context);
    assert!(!context.activation.has_saved_references());
}

#[test]
fn a_global_reference_keeps_its_selected_base_across_yield() {
    assert_eq!(
        crate::eval_test262(
            "var ES=__quickjsRustEvalScript;function* g(){__boundaryName=(yield 1,ES('let __boundaryName=0;'),9);}var it=g();it.next();it.next();''+globalThis.__boundaryName+':'+__boundaryName"
        ),
        Ok(Value::String("9:0".into()))
    );
    assert_eq!(
        eval(
            "function f(){var a=[];for(let x=0;x<2;x++){a.push(()=>x);}return a.map(g=>g()).join(',');}f()"
        ),
        Ok(Value::String("0,1".into()))
    );
}
