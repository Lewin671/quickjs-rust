use super::*;

#[test]
fn symbol_primitive_does_not_hit_null_prototype_missing_property_ic() {
    assert_eq!(
        crate::eval(
            "const f = x => x.toString;\
             const g = (o) => { const y = o; return y.valueOf; };\
             function readThis() { 'use strict'; return this.toString; }\
             const a = f(Object.create(null)) === undefined;\
             const b = f(Symbol('s')) === Symbol.prototype.toString;\
             const c = g(Object.create(null)) === undefined;\
             const d = g(Symbol('t')) === Symbol.prototype.valueOf;\
             const e = readThis.call(Object.create(null)) === undefined;\
             const h = readThis.call(Symbol('u')) === Symbol.prototype.toString;\
             a && b && c && d && e && h;"
        ),
        Ok(Value::boolean(true))
    );
}

#[test]
fn all_locals_fast_preserves_const_tdz_capture_and_direct_eval() {
    assert_eq!(
        crate::eval(
            "function mixed(a, b) {\
                 const c = a + b;\
                 let sum = 0;\
                 for (let i = 0; i < 5; i++) sum += c + i;\
                 let constErr = false;\
                 try { c = 99; } catch (e) { constErr = e instanceof TypeError; }\
                 let tdzErr = false;\
                 { try { tdzErr = (typeof late); } catch (e) { tdzErr = e instanceof ReferenceError; } let late = 7; }\
                 let cap = 1;\
                 const inc = () => { cap += 2; return cap; };\
                 const r1 = inc();\
                 const r2 = inc();\
                 let ev = 10;\
                 eval('ev = 42');\
                 return sum === 60 && constErr && tdzErr && r1 === 3 && r2 === 5 && cap === 5 && ev === 42;\
             }\
             mixed(4, 6);"
        ),
        Ok(Value::boolean(true))
    );
}

#[test]
fn equality_fast_paths_preserve_nan_signed_zero_bigint_string_and_is_html_dda() {
    assert_eq!(
        crate::eval_test262(
            "function cmp(a, b) {\
                 let r = 0;\
                 if (a === b) r |= 1;\
                 if (a !== b) r |= 2;\
                 if (a == b) r |= 4;\
                 if (a != b) r |= 8;\
                 return r;\
             }\
             const o1 = {}, o2 = {};\
             const s1 = 'ab' + 'c', s2 = 'a' + 'bc', s3 = 'abd';\
             const dda = __quickjsRustIsHTMLDDA;\
             const sym1 = Symbol('x'), sym2 = Symbol('x');\
             const boxedSym = Object(sym1);\
             const ok = [\
                 cmp(NaN, NaN) === (2 | 8),\
                 cmp(+0, -0) === (1 | 4),\
                 cmp(1n, 1n) === (1 | 4),\
                 cmp(1n, 2n) === (2 | 8),\
                 cmp(1n, 1) === (2 | 4),\
                 cmp(s1, s2) === (1 | 4),\
                 cmp(s1, s3) === (2 | 8),\
                 cmp(o1, o1) === (1 | 4),\
                 cmp(o1, o2) === (2 | 8),\
                 cmp(o1, null) === (2 | 8),\
                 cmp(null, o1) === (2 | 8),\
                 cmp(o1, undefined) === (2 | 8),\
                 cmp(null, undefined) === (2 | 4),\
                 cmp(undefined, undefined) === (1 | 4),\
                 cmp(null, null) === (1 | 4),\
                 cmp(true, false) === (2 | 8),\
                 cmp(true, true) === (1 | 4),\
                 cmp(dda, null) === (2 | 4),\
                 cmp(null, dda) === (2 | 4),\
                 cmp(dda, undefined) === (2 | 4),\
                 cmp(undefined, dda) === (2 | 4),\
                 cmp(sym1, sym1) === (1 | 4),\
                 cmp(sym1, sym2) === (2 | 8),\
                 cmp(sym1, null) === (2 | 8),\
                 cmp(sym1, boxedSym) === (2 | 4),\
                 cmp(boxedSym, sym1) === (2 | 4),\
             ];\
             ok.every(Boolean);"
        ),
        Ok(Value::boolean(true))
    );
}

#[test]
fn dense_and_sparse_array_fast_paths_respect_holes_frozen_and_proto_accessors() {
    assert_eq!(
        crate::eval(
            "function work() {\
                 const dense = [10, 20, 30];\
                 let sum = 0;\
                 for (let i = 0; i < dense.length; i++) {\
                     dense[i] = dense[i] + i;\
                     sum += dense[i];\
                 }\
                 const sparse = new Array(8);\
                 for (let i = 0; i < 8; i++) sparse[i] = i * 2;\
                 let ssum = 0;\
                 for (let i = 0; i < 8; i++) ssum += sparse[i];\
                 const holey = [1, , 3];\
                 const h1 = holey[1] === undefined;\
                 const frozen = Object.freeze([5, 6]);\
                 let frozenThrew = false;\
                 (function() { 'use strict'; try { frozen[0] = 9; } catch (e) { frozenThrew = e instanceof TypeError; } })();\
                 const proto = {};\
                 let setterHits = 0;\
                 Object.defineProperty(proto, '1', { get() { return 77; }, set() { setterHits++; } });\
                 const child = new Array(3);\
                 Object.setPrototypeOf(child, proto);\
                 const protoGet = child[1] === 77;\
                 child[1] = 123;\
                 return sum === 63 && ssum === 56 && h1 && frozen[0] === 5 && frozenThrew && protoGet && setterHits === 1;\
             }\
             work();"
        ),
        Ok(Value::boolean(true))
    );
}

#[cfg(debug_assertions)]
#[test]
#[should_panic(expected = "missing binding checkpoint")]
fn dispatch_verifier_rejects_a_scope_transfer_without_a_checkpoint() {
    let script = qjs_parser::parse_script("let a=1; {let b=2; (() => b)();}").unwrap();
    let bytecode = crate::bytecode::compile_script(&script).unwrap();
    let (mut runtime, activation) = crate::context::HostRoot::script().into_parts();
    let mut vm = Vm::new(&bytecode, &mut runtime, activation).unwrap();
    let pc = bytecode
        .binding_plan
        .pc_scopes
        .iter()
        .enumerate()
        .find(|(pc, scope)| {
            scope.0 != 0 && bytecode.reg_code.insts[*pc].op != RegOp::BindingBoundary
        })
        .map(|(pc, _)| pc)
        .expect("nested binding scope");
    vm.set_binding_scope(Some(crate::binding::ScopeId(0)));
    vm.verify_dispatch_interval::<true>(
        vm.active.authoritative_slots,
        pc,
        &bytecode.reg_code.insts,
    );
}

#[test]
fn fast_captured_cells_widens_to_64_slots_and_clears_on_demotion() {
    use crate::bytecode::frame_bank::{CLEAN_SIMPLE, FAST_CAPTURED_CELLS};

    // 1. Closure with > 32 local params/vars so captured upvalues occupy slots >= 32 and < 64.
    assert_eq!(
        crate::eval(
            r#"
            let mutCap = 5;
            const roCap = 100;
            const helperCap = (x) => x + 7;
            function outer() {
                return function inner(
                    p0, p1, p2, p3, p4, p5, p6, p7, p8, p9,
                    p10, p11, p12, p13, p14, p15, p16, p17, p18, p19,
                    p20, p21, p22, p23, p24, p25, p26, p27, p28, p29,
                    p30, p31, p32, p33, p34, p35
                ) {
                    let s = p0 + p35 + roCap + mutCap + helperCap(3);
                    mutCap += 2;
                    return s + mutCap;
                };
            }
            const f = outer();
            const r1 = f(1,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,2);
            const r2 = f(1,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,0,2);
            `${r1},${r2},${mutCap}`;
            "#
        ),
        Ok(Value::string("125,129,9".into()))
    );

    // 2. Structural invariant: demote_clean_simple_to_cold() clears FAST_CAPTURED_CELLS.
    let script = qjs_parser::parse_script("let x = 1;").unwrap();
    let bytecode = crate::bytecode::compile_script(&script).unwrap();
    let (mut runtime, activation) = crate::context::HostRoot::script().into_parts();
    let mut vm = Vm::new(&bytecode, &mut runtime, activation).unwrap();
    // Simulate a CLEAN_SIMPLE frame carrying FAST_CAPTURED_CELLS on top of the stack.
    vm.top_header_mut().cold = None;
    vm.top_header_mut().flags |= CLEAN_SIMPLE | FAST_CAPTURED_CELLS;
    vm.demote_clean_simple_to_cold();
    assert_eq!(vm.top_header().flags & CLEAN_SIMPLE, 0);
    assert_eq!(vm.top_header().flags & FAST_CAPTURED_CELLS, 0);

    // Setting a binding scope or direct-eval with-stack also clears FAST_CAPTURED_CELLS.
    vm.top_header_mut().flags |= FAST_CAPTURED_CELLS;
    vm.set_binding_scope(Some(crate::binding::ScopeId(0)));
    assert_eq!(vm.top_header().flags & FAST_CAPTURED_CELLS, 0);

    vm.top_header_mut().flags |= FAST_CAPTURED_CELLS;
    vm.set_direct_eval_with_stack(true);
    assert_eq!(vm.top_header().flags & FAST_CAPTURED_CELLS, 0);
}

#[test]
fn non_clean_simple_fast_captured_cells_preserve_closures_try_arguments_tdz_and_with() {
    use crate::bytecode::frame_bank::FAST_COLD_CAPTURED_CELLS;

    // Non-CLEAN_SIMPLE functions (try/catch, arguments, nested capturing closures,
    // default/rest params, direct-eval, and with blocks) reading readonly and mutable
    // captured upvalues plus captured arithmetic (Add/Sub/Mul without try_binary_miss).
    assert_eq!(
        crate::eval(
            r#"
            const roNum = 10;
            let mutNum = 3;
            const obj = { k: 5 };
            function factory(seed) {
                let ownCap = seed;
                // Non-leaf because it creates a capturing closure + uses try/catch + arguments.
                return function worker(a, b = 2) {
                    let sum = 0;
                    try {
                        const reader = () => ownCap + roNum + mutNum;
                        for (let i = 0; i < 4; i++) {
                            sum = sum + roNum + mutNum + obj.k + ownCap - 1;
                            mutNum = mutNum + 1;
                        }
                        sum += reader() + arguments.length + a * b;
                    } catch (e) {
                        return -1;
                    }
                    return sum;
                };
            }
            const w = factory(7);
            const r1 = w(4);
            // Direct eval and with-block must bypass fast captured cells and observe shadowed bindings.
            function withShadow(x) {
                let local = roNum;
                with ({ mutNum: 1000 }) {
                    local += mutNum + x;
                }
                return local;
            }
            function evalShadow() {
                eval("var roNum = 500;");
                return roNum + mutNum;
            }
            // TDZ captured binding must still throw ReferenceError.
            let tdzThrew = false;
            {
                const readBefore = () => {
                    try { return later + 1; } catch (e) { tdzThrew = e instanceof ReferenceError; return -9; }
                };
                readBefore();
                let later = 1;
            }
            `${r1},${withShadow(2)},${evalShadow()},${tdzThrew}`;
            "#
        ),
        Ok(Value::string("135,1012,507,true".into()))
    );

    // Structural invalidation of FAST_COLD_CAPTURED_CELLS on scope/direct-eval activation.
    let script = qjs_parser::parse_script("let x = 1;").unwrap();
    let bytecode = crate::bytecode::compile_script(&script).unwrap();
    let (mut runtime, activation) = crate::context::HostRoot::script().into_parts();
    let mut vm = Vm::new(&bytecode, &mut runtime, activation).unwrap();
    vm.top_header_mut().flags |= FAST_COLD_CAPTURED_CELLS;
    vm.set_binding_scope(Some(crate::binding::ScopeId(0)));
    assert_eq!(vm.top_header().flags & FAST_COLD_CAPTURED_CELLS, 0);

    vm.top_header_mut().flags |= FAST_COLD_CAPTURED_CELLS;
    vm.set_direct_eval_with_stack(true);
    assert_eq!(vm.top_header().flags & FAST_COLD_CAPTURED_CELLS, 0);
}
