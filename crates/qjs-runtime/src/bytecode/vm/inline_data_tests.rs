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

    // 2. Structural invariant: demote_clean_simple_to_cold() clears CLEAN_SIMPLE
    //    while preserving FAST_CAPTURED_CELLS (which only clears on scope/with/eval).
    let script = qjs_parser::parse_script("let x = 1;").unwrap();
    let bytecode = crate::bytecode::compile_script(&script).unwrap();
    let (mut runtime, activation) = crate::context::HostRoot::script().into_parts();
    let mut vm = Vm::new(&bytecode, &mut runtime, activation).unwrap();
    // Simulate a CLEAN_SIMPLE frame carrying FAST_CAPTURED_CELLS on top of the stack.
    let top = vm.top_index();
    vm.runtime.active_storage.set_frame_cold(top, None);
    vm.top_header_mut().flags |= CLEAN_SIMPLE | FAST_CAPTURED_CELLS;
    vm.demote_clean_simple_to_cold();
    assert_eq!(vm.top_header().flags & CLEAN_SIMPLE, 0);
    assert_ne!(vm.top_header().flags & FAST_CAPTURED_CELLS, 0);

    // Setting a binding scope directly on a CLEAN_SIMPLE | FAST_CAPTURED_CELLS frame
    // MUST clear FAST_CAPTURED_CELLS as well as CLEAN_SIMPLE.
    vm.runtime.active_storage.set_frame_cold(top, None);
    vm.top_header_mut().flags |= CLEAN_SIMPLE | FAST_CAPTURED_CELLS;
    vm.set_binding_scope(Some(crate::binding::ScopeId(0)));
    assert_eq!(vm.top_header().flags & CLEAN_SIMPLE, 0);
    assert_eq!(vm.top_header().flags & FAST_CAPTURED_CELLS, 0);

    // Setting a binding scope or direct-eval with-stack on a cold frame also clears FAST_CAPTURED_CELLS.
    vm.top_header_mut().flags |= FAST_CAPTURED_CELLS;
    vm.set_binding_scope(Some(crate::binding::ScopeId(0)));
    assert_eq!(vm.top_header().flags & FAST_CAPTURED_CELLS, 0);

    vm.top_header_mut().flags |= FAST_CAPTURED_CELLS;
    vm.set_direct_eval_with_stack(true);
    assert_eq!(vm.top_header().flags & FAST_CAPTURED_CELLS, 0);
}

#[test]
fn non_clean_simple_fast_captured_cells_indexed_cells_and_lazy_arguments_stay_sound() {
    assert_eq!(
        crate::eval(
            r#"
            // 1. Outer function with promoted indexed_cell_slots used in numeric ops & comparisons.
            function outerIndexed(n) {
                let acc = 0;
                let step = 2;
                const bump = () => { step += 1; return acc; };
                for (let i = 0; i < n; i++) {
                    if (acc < 100) acc += step;
                }
                const before = bump();
                return `${before}:${step}:${acc + step}`;
            }

            // 2. Non-CLEAN_SIMPLE (>32 dynamic locals) closure reading received upvalues.
            let capturedOuter = 11;
            function bigClosure() {
                let v0 = 0, v1 = 1, v2 = 2, v3 = 3, v4 = 4, v5 = 5, v6 = 6, v7 = 7;
                let v8 = 8, v9 = 9, v10 = 10, v11 = 11, v12 = 12, v13 = 13, v14 = 14, v15 = 15;
                let v16 = 16, v17 = 17, v18 = 18, v19 = 19, v20 = 20, v21 = 21, v22 = 22, v23 = 23;
                let v24 = 24, v25 = 25, v26 = 26, v27 = 27, v28 = 28, v29 = 29, v30 = 30, v31 = 31;
                let v32 = 32, v33 = 33, v34 = 34, v35 = 35;
                let total = 0;
                for (let k = 0; k < 5; k++) {
                    total += capturedOuter + v35 - v34;
                }
                return total + v0 + v1 + v2 + v3 + v4 + v5 + v6 + v7 + v8 + v9
                    + v10 + v11 + v12 + v13 + v14 + v15 + v16 + v17 + v18 + v19
                    + v20 + v21 + v22 + v23 + v24 + v25 + v26 + v27 + v28 + v29
                    + v30 + v31 + v32 + v33;
            }

            // 3. LazyArguments materialized via captured BindingCell::copy_value_into.
            function lazyArgsCapture(a, b) {
                const readArgs = () => arguments[0] + arguments[1] + arguments.length;
                return readArgs();
            }

            `${outerIndexed(10)}|${bigClosure()}|${lazyArgsCapture(10, 20)}`;
            "#
        ),
        Ok(Value::string("20:3:23|621|32".into()))
    );

    // 4. ActivationBorrow::ensure_mut clears FAST_CAPTURED_CELLS on materialization.
    let func_val = crate::eval("function f() { return 1; } f").expect("compiled function value");
    let (mut runtime, _activation) = crate::context::HostRoot::script().into_parts();
    runtime
        .active_storage
        .push(
            func_val,
            Value::undefined(),
            None,
            4,
            0,
            0,
            crate::bytecode::frame_bank::FAST_CAPTURED_CELLS,
        )
        .expect("push function frame");
    let top_idx = runtime.active_storage.frames.len() - 1;
    let mut borrow = crate::context::ActivationBorrow::Frame(top_idx);
    let _ = borrow.ensure_mut(&mut runtime.active_storage);
    assert_eq!(
        runtime.active_storage.frames[top_idx].flags
            & crate::bytecode::frame_bank::FAST_CAPTURED_CELLS,
        0
    );
}

#[test]
fn high_slot_named_get_and_distinct_string_strict_eq_stay_sound() {
    let mut decls = String::new();
    for i in 0..70 {
        decls.push_str(&format!("let v{i} = {i};\n"));
    }
    let src = format!(
        r#"
        function run() {{
            {decls}
            let obj = {{ x: 10, y: 20 }};
            let arr = [1, 2, 3, 4];
            let str = "abcd";
            let total = 0;
            for (let k = 0; k < 5; k++) {{
                total += obj.x + obj.y + arr.length + str.length;
                obj = obj;
            }}
            let s1 = "a" + "bc";
            let s2 = "a" + "bd";
            let s3 = "a" + "bc";
            let s4 = "x" + "bc";
            let eqs = `${{s1 === s3}}:${{s1 === s2}}:${{s1 === s4}}:${{s1 === "ab"}}:${{"" === "".slice(0)}}`;
            return `${{total + v0 + v69}}|${{eqs}}`;
        }}
        run();
        "#
    );
    assert_eq!(
        crate::eval(&src),
        Ok(Value::string("259|true:false:false:false:true".into()))
    );
}

#[test]
fn function_own_property_ic_and_borrowed_callee_upvalues_stay_sound() {
    assert_eq!(
        crate::eval(
            r#"
            // 1. Shared-layout and dictionary-layout Function own-property IC hits,
            //    mutations, deletion, getter reconfiguration, and prototype changes.
            function sharedFn() { return 1; }
            sharedFn.a = 10;
            sharedFn.mul = function(x) { return x * this.a; };
            function readShared(f) { return f.a + f.mul(2); }
            const s1 = readShared(sharedFn);
            const s2 = readShared(sharedFn);
            sharedFn.a = 15;
            const s3 = readShared(sharedFn);
            Object.defineProperty(sharedFn, "a", { get() { return 100; }, configurable: true });
            const s4 = readShared(sharedFn);
            delete sharedFn.a;
            const s5 = String(sharedFn.a);

            function dictFn() {}
            for (let i = 0; i < 45; i++) {
                dictFn["k" + i] = i;
            }
            dictFn.helper = function(v) { return v + this.k40; };
            function readDict(f) { return f.k0 + f.k40 + f.helper(5); }
            const d1 = readDict(dictFn);
            const d2 = readDict(dictFn);
            dictFn.k40 = 50;
            const d3 = readDict(dictFn);
            delete dictFn.k40;
            const d4 = String(dictFn.k40);

            // Prototype-constant IC on Function.prototype + invalidation on shadow.
            function callHelper(f, x) { return f.call(null, x); }
            const add1 = (x) => x + 1;
            const p1 = callHelper(add1, 4);
            const p2 = callHelper(add1, 5);
            add1.call = () => 999;
            const p3 = callHelper(add1, 6);

            // 2. Borrowed callee via received upvalue & global binding + READONLY / MUTABLE upvalues.
            function globalInc(x) { return x + 2; }
            function makeRunner() {
                const factor = 3;
                let acc = 0;
                const mul = (x) => x * factor;
                const bump = (x) => { acc += x; return acc; };
                return function run(n) {
                    let out = 0;
                    for (let i = 0; i < n; i++) {
                        out += mul(i) + bump(1) + globalInc(i);
                    }
                    return out;
                };
            }
            const runner = makeRunner();
            const c1 = runner(4);
            const c2 = runner(4);

            `${s1},${s2},${s3},${s4},${s5}|${d1},${d2},${d3},${d4}|${p1},${p2},${p3}|${c1},${c2}`;
            "#
        ),
        Ok(Value::string(
            "30,30,45,300,undefined|85,85,105,undefined|5,6,999|42,58".into()
        ))
    );
}

#[test]
fn static_local_authority_sound_across_all_mid_frame_runtime_events() {
    // Amendment 1: trigger every mid-frame runtime authority event between two
    // reads of the same local slot, verifying exact semantics and 128-bit
    // debug_asserts on every statically flagged instruction.

    // Confirm a clean function actually receives static local flags.
    let script = qjs_parser::parse_script(
        "function clean(a, b) { let x = a + 1; let s = x + b; x = s + a; return x; }",
    )
    .expect("parse clean");
    let compiled = crate::bytecode::compile_script(&script).expect("compile clean");
    let clean_bc = &compiled.reg_code.functions[0].bytecode;
    let has_static = clean_bc.reg_code.insts.iter().any(|inst| {
        let bit = match inst.op {
            RegOp::LoadLocal | RegOp::StoreLocal | RegOp::AssignLocal | RegOp::StoreConstLocal => {
                crate::bytecode::reg_code::FLAG_LOCAL_OP_STATIC
            }
            RegOp::Add | RegOp::Sub | RegOp::Mul | RegOp::AddConst | RegOp::StrictEqConst => {
                crate::bytecode::reg_code::FLAG_SPEC_BIN_STATIC
            }
            _ => 0,
        };
        bit != 0 && (inst.flags & bit) != 0
    });
    assert!(has_static, "clean function must stamp FLAG_*_STATIC bits");

    assert_eq!(
        crate::eval(
            r#"
            // 1. Activation materialization & ensure_mut (Function.prototype.apply / Error /
            //    getter / Reflect / nested eval in callee) between two flagged reads of `x`.
            function triggerEnsureMut(cb) {
                let x = 10;
                const before = x + 1;
                cb();
                // Touch `this` / native call forcing activation materialization.
                const mid = (function() { return eval("1 + 2"); })();
                const after = x + mid;
                return `${before}:${after}`;
            }
            let side = 0;
            const r1 = triggerEnsureMut(() => { side += 5; });

            // 2. Closure capture of a sibling local `cap` mid-frame between two reads of
            //    statically flagged uncaptured local `x` (switches frame to SLOW=true).
            function captureSiblingBetweenReads(a) {
                let x = a + 2;
                let cap = 100;
                const rA = x + 1;
                const fn = () => { cap += 7; return cap; };
                const v = fn();
                const rB = x + v;
                return `${rA}:${rB}`;
            }
            const r2 = captureSiblingBetweenReads(5);

            // 3. `materialize_fast_frames` triggered mid-frame inside a deep fast-call chain
            //    between two statically flagged reads of `x`.
            function deepLeaf(k) {
                let x = k * 3;
                const a = x + 1;
                const o = new Date(0); // `New` forces materialize_fast_frames
                const b = x + o.getUTCFullYear();
                return `${a}:${b}`;
            }
            function deepChain(n, k) {
                let acc = k;
                const p1 = acc + 1;
                const res = n > 0 ? deepChain(n - 1, k + 1) : deepLeaf(k);
                const p2 = acc + 2;
                return n === 3 ? `${p1}:${p2}:${res}` : res;
            }
            const r3 = deepChain(3, 1);

            // 4. Generator & async suspend/resume (`next`, `throw`, `return`) between two
            //    flagged reads of `x`, plus `try/catch/finally` with `let` TDZ.
            function* genMidFrame(a) {
                let x = a + 4;
                const before = x + 1;
                try {
                    const y = yield before;
                    let inner = y + 10;
                    const mid = x + inner;
                    yield mid;
                } catch (e) {
                    return `caught:${e}:${x}`;
                } finally {
                    x = x + 100;
                }
                return `done:${x}`;
            }
            const g1 = genMidFrame(6);
            const g1a = g1.next().value;
            const g1b = g1.next(5).value;
            const g1c = g1.next().value;
            const g2 = genMidFrame(6);
            const g2a = g2.next().value;
            const g2b = g2.throw("boom").value;
            const g3 = genMidFrame(6);
            g3.next();
            const g3b = g3.return("ret").value;

            // 5. Exception handler + `for (let i...)` FreshIterationScope + non-simple
            //    default parameter `ClearLocal` TDZ.
            function tryAndLoopAndDefault(a = 3, b = a + 2) {
                let x = a + b;
                let sum = 0;
                for (let i = 0; i < 3; i++) {
                    sum += x + i;
                }
                let caught = "";
                try {
                    throw x;
                } catch (e) {
                    caught = `${e}:${x}`;
                }
                const tdzErr = (() => {
                    try {
                        function bad(p = q, q = 1) { return p + q; }
                        return bad();
                    } catch (e) {
                        return e.name;
                    }
                })();
                return `${sum}|${caught}|${tdzErr}`;
            }
            const r5 = tryAndLoopAndDefault();

            // 6. Sloppy mapped `arguments` + legacy `fn.arguments` / `fn.caller` access
            //    between two reads of a parameter slot.
            function sloppyMapped(p, q) {
                const before = p + q;
                arguments[0] = 99;
                const legacy = `${sloppyMapped.arguments}:${sloppyMapped.caller}`;
                const after = p + q;
                return `${before}:${after}:${legacy}`;
            }
            const r6 = sloppyMapped(1, 2);

            // 7. Derived constructor `this` cell + direct eval + `with` dynamic scopes.
            class BaseC { constructor(v) { this.v = v; } }
            class SubC extends BaseC {
                constructor(v) {
                    let x = v + 1;
                    const before = x;
                    super(v * 2);
                    const after = x + this.v;
                    this.res = `${before}:${after}`;
                }
            }
            const r7 = new SubC(4).res;
            function withAndEval(v) {
                let x = v;
                let out = x;
                with ({ x: 50 }) { out += x; }
                eval("x = 70");
                return `${out}:${x}`;
            }
            const r8 = withAndEval(5);

            // 8. Async function suspend/resume across `await` between flagged reads.
            let asyncOut = "";
            async function asyncMidFrame(a) {
                let x = a + 3;
                const before = x + 1;
                const awaited = await Promise.resolve(20);
                const after = x + awaited;
                asyncOut = `${before}:${after}`;
            }
            asyncMidFrame(7);

            // 9. Slots >= 64 (128-bit static authority & debug_assert coverage).
            function wideLocals(p) {
                let v0=1,v1=1,v2=1,v3=1,v4=1,v5=1,v6=1,v7=1,v8=1,v9=1;
                let v10=1,v11=1,v12=1,v13=1,v14=1,v15=1,v16=1,v17=1,v18=1,v19=1;
                let v20=1,v21=1,v22=1,v23=1,v24=1,v25=1,v26=1,v27=1,v28=1,v29=1;
                let v30=1,v31=1,v32=1,v33=1,v34=1,v35=1,v36=1,v37=1,v38=1,v39=1;
                let v40=1,v41=1,v42=1,v43=1,v44=1,v45=1,v46=1,v47=1,v48=1,v49=1;
                let v50=1,v51=1,v52=1,v53=1,v54=1,v55=1,v56=1,v57=1,v58=1,v59=1;
                let v60=1,v61=1,v62=1,v63=1,v64=p+1,v65=p+2,v66=p+3;
                v64 = v64 + v65;
                v66++;
                return v0 + v63 + v64 + v66;
            }
            const r9 = wideLocals(10);

            `${r1}|${r2}|${r3}|${g1a},${g1b},${g1c},${g2a},${g2b},${g3b}|${r5}|${r6}|${r7}|${r8}|${r9}`;
            "#
        ),
        Ok(Value::string(
            "11:13|8:114|2:3:13:1982|11,25,done:110,11,caught:boom:10,ret|27|8:8|ReferenceError|3:101:null:undefined|5:13|55:70|39".into()
        ))
    );
    let async_val = crate::eval(
        r#"
        const out = [];
        async function f(a) {
            let x = a + 3;
            const b = x + 1;
            const w = await Promise.resolve(20);
            out.push(`${b}:${x + w}`);
        }
        f(7);
        out;
        "#,
    )
    .expect("async test should succeed");
    let crate::ValueOwned::Array(arr) = async_val.into_owned() else {
        panic!("expected array");
    };
    assert_eq!(arr.to_vec(), vec![Value::string("11:30".into())]);
}

#[test]
fn s151_mid_frame_promotion_between_statically_flagged_reads_sloppy_and_strict() {
    use crate::bytecode::reg_code::{
        FLAG_LOCAL_OP_STATIC, FLAG_SPEC_BIN_STATIC, FLAG_UPDATE_STATIC, RegOp,
    };

    // Helper proving that for each lazy class-capture case, slot `x` has at least
    // one statically flagged read/update BEFORE `NewClass` and at least one
    // statically flagged read AFTER `FinishClass` (i.e., the promotion happens
    // between two statically flagged uses of the exact same slot).
    let assert_stamped_before_and_after_class = |src: &str, label: &str| {
        let program = qjs_parser::parse_script(src).expect("parse");
        let root_bc = crate::compile_script(&program).expect("compile");
        let fn_bc = &root_bc.reg_code.functions[0].bytecode;
        let x_slot = fn_bc
            .locals
            .iter()
            .position(|l| l.name == "x")
            .unwrap_or_else(|| panic!("{label}: expected local `x`"));
        let insts = &*fn_bc.reg_code.insts;
        let new_class_pc = insts
            .iter()
            .position(|i| i.op == RegOp::NewClass)
            .unwrap_or_else(|| panic!("{label}: expected NewClass"));
        let finish_class_pc = insts
            .iter()
            .position(|i| i.op == RegOp::FinishClass)
            .unwrap_or_else(|| panic!("{label}: expected FinishClass"));
        let touches_x_statically = |i: &crate::bytecode::reg_code::RegInst| -> bool {
            let x = x_slot as u16;
            match i.op {
                RegOp::LoadLocal | RegOp::StoreLocal | RegOp::AssignLocal => {
                    (i.flags & FLAG_LOCAL_OP_STATIC) != 0 && (i.a == x || i.b == x)
                }
                RegOp::StoreConstLocal => (i.flags & FLAG_LOCAL_OP_STATIC) != 0 && i.a == x,
                RegOp::UpdateLocal => (i.flags & FLAG_UPDATE_STATIC) != 0 && i.a == x,
                RegOp::Add | RegOp::Sub | RegOp::Mul | RegOp::AddConst | RegOp::StrictEqConst => {
                    (i.flags & FLAG_SPEC_BIN_STATIC) != 0 && (i.a == x || i.b == x || i.c == x)
                }
                _ => false,
            }
        };
        assert!(
            insts[..new_class_pc].iter().any(touches_x_statically),
            "{label}: expected a statically flagged access to `x` before NewClass"
        );
        assert!(
            insts[finish_class_pc + 1..]
                .iter()
                .any(touches_x_statically),
            "{label}: expected a statically flagged access to `x` after FinishClass"
        );
    };

    for (mode_label, directive) in [("sloppy", ""), ("strict", "'use strict';")] {
        assert_stamped_before_and_after_class(
            &format!(
                "function f() {{ {directive} var x = 1; x++; class C {{ m() {{ return x; }} }} var y = x + 0; x = 5; return y + ',' + new C().m(); }}"
            ),
            &format!("class-method-{mode_label}"),
        );
        assert_stamped_before_and_after_class(
            &format!(
                "function f() {{ {directive} var x = 2; var a = x + 1; class C {{ field = (x = x * 3); }} new C(); var b = x + 1; return a + ',' + b; }}"
            ),
            &format!("class-field-{mode_label}"),
        );
        assert_stamped_before_and_after_class(
            &format!(
                "function f() {{ {directive} var x = 4; var a = x + 1; class C {{ static {{ x = x + 20; }} }} var b = x + 1; return a + ',' + b; }}"
            ),
            &format!("static-block-{mode_label}"),
        );
        assert_stamped_before_and_after_class(
            &format!(
                "function f() {{ {directive} var x = 3; var a = x + 1; class C {{ #bump() {{ x += 30; return x; }} run() {{ return this.#bump(); }} }} var mid = new C().run(); var b = x + 1; return a + ',' + mid + ',' + b; }}"
            ),
            &format!("private-method-{mode_label}"),
        );
        assert_stamped_before_and_after_class(
            &format!(
                "function f() {{ {directive} var x = 6; var a = x + 1; class C {{ get #v() {{ x += 40; return x; }} set #v(n) {{ x = n; }} read() {{ return this.#v; }} write(n) {{ this.#v = n; }} }} var c = new C(); var r = c.read(); c.write(99); var b = x + 1; return a + ',' + r + ',' + b; }}"
            ),
            &format!("private-accessor-{mode_label}"),
        );
    }

    let expected = "2,5,15,16|3,7|5,25|4,33,34|7,46,100|10,12,77|5,12,9|2,5,15,16|3,7|5,25|4,33,34|7,46,100|10,10,77|5,12,9";
    assert_eq!(
        crate::eval(
            r#"
            function runSloppy() {
                // 1. Class method body (review's a5b probe + mutation through method).
                function a5b() {
                    var x = 1;
                    x++;
                    class C {
                        m() { return x; }
                        bump() { x += 10; return x; }
                    }
                    var y = x + 0;
                    x = 5;
                    var c = new C();
                    var m1 = c.m();
                    var m2 = c.bump();
                    var z = x + 1;
                    return y + "," + m1 + "," + m2 + "," + z;
                }
                // 2a. Class field initializer.
                function fieldInit() {
                    var x = 2;
                    var a = x + 1;
                    class C { f = (x = x * 3); }
                    new C();
                    var b = x + 1;
                    return a + "," + b;
                }
                // 2b. Class static block.
                function staticBlk() {
                    var x = 4;
                    var a = x + 1;
                    class C { static { x = x + 20; } }
                    var b = x + 1;
                    return a + "," + b;
                }
                // 3a. Private method.
                function privMeth() {
                    var x = 3;
                    var a = x + 1;
                    class C {
                        #bump() { x += 30; return x; }
                        run() { return this.#bump(); }
                    }
                    var mid = new C().run();
                    var b = x + 1;
                    return a + "," + mid + "," + b;
                }
                // 3b. Private getter / setter accessor.
                function privAcc() {
                    var x = 6;
                    var a = x + 1;
                    class C {
                        get #v() { x += 40; return x; }
                        set #v(n) { x = n; }
                        read() { return this.#v; }
                        write(n) { this.#v = n; }
                    }
                    var c = new C();
                    var r = c.read();
                    c.write(99);
                    var b = x + 1;
                    return a + "," + r + "," + b;
                }
                // 4. `with` block + direct `eval` dynamic scope mid-frame.
                function withEval() {
                    var x = 10;
                    var a = x + 0;
                    var obj = { x: 12 };
                    var mid = 0;
                    with (obj) { mid = x; }
                    eval("x = 77");
                    var b = x + 0;
                    return a + "," + mid + "," + b;
                }
                // 5. Nested `NewFunction` control (captured `x` + stamped sibling `k`).
                function nestedFn() {
                    var x = 5;
                    var k = 8;
                    var a = x + 0;
                    var k1 = k + 1;
                    var fn = function() { x += 7; return x; };
                    var mid = fn();
                    var b = k1;
                    return a + "," + mid + "," + b;
                }
                return [a5b(), fieldInit(), staticBlk(), privMeth(), privAcc(), withEval(), nestedFn()].join("|");
            }

            function runStrict() {
                "use strict";
                function a5b() {
                    let x = 1;
                    x++;
                    class C {
                        m() { return x; }
                        bump() { x += 10; return x; }
                    }
                    let y = x + 0;
                    x = 5;
                    let c = new C();
                    let m1 = c.m();
                    let m2 = c.bump();
                    let z = x + 1;
                    return y + "," + m1 + "," + m2 + "," + z;
                }
                function fieldInit() {
                    let x = 2;
                    let a = x + 1;
                    class C { f = (x = x * 3); }
                    new C();
                    let b = x + 1;
                    return a + "," + b;
                }
                function staticBlk() {
                    let x = 4;
                    let a = x + 1;
                    class C { static { x = x + 20; } }
                    let b = x + 1;
                    return a + "," + b;
                }
                function privMeth() {
                    let x = 3;
                    let a = x + 1;
                    class C {
                        #bump() { x += 30; return x; }
                        run() { return this.#bump(); }
                    }
                    let mid = new C().run();
                    let b = x + 1;
                    return a + "," + mid + "," + b;
                }
                function privAcc() {
                    let x = 6;
                    let a = x + 1;
                    class C {
                        get #v() { x += 40; return x; }
                        set #v(n) { x = n; }
                        read() { return this.#v; }
                        write(n) { this.#v = n; }
                    }
                    let c = new C();
                    let r = c.read();
                    c.write(99);
                    let b = x + 1;
                    return a + "," + r + "," + b;
                }
                function strictEval() {
                    let x = 10;
                    let a = x + 0;
                    let mid = eval("x");
                    eval("x = 77");
                    let b = x + 0;
                    return a + "," + mid + "," + b;
                }
                function nestedFn() {
                    let x = 5;
                    let k = 8;
                    let a = x + 0;
                    let k1 = k + 1;
                    let fn = function() { x += 7; return x; };
                    let mid = fn();
                    let b = k1;
                    return a + "," + mid + "," + b;
                }
                return [a5b(), fieldInit(), staticBlk(), privMeth(), privAcc(), strictEval(), nestedFn()].join("|");
            }

            runSloppy() + "|" + runStrict();
            "#
        ),
        Ok(Value::string(expected.into()))
    );
}

#[cfg(debug_assertions)]
#[test]
#[should_panic(expected = "slot authority changed during fast dispatch segment")]
fn s151_debug_latch_panics_on_in_segment_promotion() {
    let active = ActiveFrameCache {
        fast_read_locals: 1,
        authority_changed_in_segment: true,
        ..ActiveFrameCache::default()
    };
    let _ = active.debug_fast_read_slot(0);
}

#[test]
fn lexical_this_arrow_captures_and_loop_clear_local_preserve_binding_semantics() {
    assert_eq!(
        crate::eval(
            r#"
            'use strict';
            const worker = {
                bias: 10,
                scale(x) { return x + this.bias; },
                run(limit, step) {
                    const base = [1, 2, 3, 4, 5];
                    let total = 0;
                    let hits = 0;
                    const exec = () => {
                        for (let i = 0; i < limit; i += step) {
                            let cur;
                            const val = base[i % base.length];
                            cur = this.scale(val);
                            const bonus = cur * 2;
                            total += bonus;
                            hits++;
                        }
                        return total;
                    };
                    const a = exec();
                    const b = exec();
                    return `${a}:${b}:${hits}:${total}`;
                },
            };
            const r1 = worker.run(4, 1);

            // TDZ across loop iterations + const reassignment error after incremental init.
            function loopTdzAndConst() {
                let tdzCount = 0;
                for (let i = 0; i < 3; i++) {
                    if (i > 0) {
                        try {
                            void inner;
                        } catch (e) {
                            if (e instanceof ReferenceError) tdzCount++;
                        }
                    }
                    const inner = i + 5;
                    if (i === 2) {
                        try {
                            inner = 99;
                        } catch (e) {
                            if (e instanceof TypeError) tdzCount += 10;
                        }
                    }
                }
                return tdzCount;
            }
            const r2 = loopTdzAndConst();

            // High-slot (>= 64) ClearLocal + StoreLocal in a loop.
            function highSlotLoopClear(seed) {
                let a0=0,a1=0,a2=0,a3=0,a4=0,a5=0,a6=0,a7=0,a8=0,a9=0;
                let a10=0,a11=0,a12=0,a13=0,a14=0,a15=0,a16=0,a17=0,a18=0,a19=0;
                let a20=0,a21=0,a22=0,a23=0,a24=0,a25=0,a26=0,a27=0,a28=0,a29=0;
                let a30=0,a31=0,a32=0,a33=0,a34=0,a35=0,a36=0,a37=0,a38=0,a39=0;
                let a40=0,a41=0,a42=0,a43=0,a44=0,a45=0,a46=0,a47=0,a48=0,a49=0;
                let a50=0,a51=0,a52=0,a53=0,a54=0,a55=0,a56=0,a57=0,a58=0,a59=0;
                let a60=0,a61=0,a62=0,a63=0;
                let sum = a0 + a63;
                for (let k = 0; k < 4; k++) {
                    let hiLet = seed + k;
                    const hiConst = hiLet * 2;
                    sum += hiConst;
                }
                return sum;
            }
            const r3 = highSlotLoopClear(3);

            `${r1}|${r2}|${r3}`;
            "#
        ),
        Ok(Value::string("100:200:8:200|12|36".into()))
    );
}

#[test]
fn parameter_indexed_cells_admitted_without_dynamic_scope_and_excluded_with_eval_or_with() {
    let compile_fn = |src: &str| {
        let program = qjs_parser::parse_script(src).expect("parse");
        let root = crate::compile_script(&program).expect("compile");
        root.reg_code.functions[0].bytecode.clone()
    };

    let clean_bc = compile_fn("function f(p) { let c = () => p + 1; return c() + p; }");
    let p_clean = clean_bc.locals.iter().position(|l| l.name == "p").unwrap();
    assert_ne!(
        clean_bc.binding_plan.indexed_cells & (1_u128 << p_clean),
        0,
        "parameter in non-dynamic function must be eligible for indexed_cells"
    );

    let eval_bc = compile_fn("function f(p) { eval('var p = 9'); return () => p; }");
    let p_eval = eval_bc.locals.iter().position(|l| l.name == "p").unwrap();
    assert_eq!(
        eval_bc.binding_plan.indexed_cells & (1_u128 << p_eval),
        0,
        "parameter in direct-eval function must not be placed in indexed_cells"
    );

    let with_bc = compile_fn("function f(p, o) { with (o) { return p; } }");
    let p_with = with_bc.locals.iter().position(|l| l.name == "p").unwrap();
    assert_eq!(
        with_bc.binding_plan.indexed_cells & (1_u128 << p_with),
        0,
        "parameter in with-statement function must not be placed in indexed_cells"
    );

    assert_eq!(
        crate::eval(
            r#"
            function clean(p) {
                const inc = () => ++p;
                return `${p}:${inc()}:${p}`;
            }
            function withShadow(p, o) {
                const read = () => p;
                with (o) {
                    return `${p}:${read()}`;
                }
            }
            function evalDefault(p = 1) {
                eval("var p = 42;");
                const read = () => p;
                return `${p}:${read()}`;
            }
            `${clean(5)}|${withShadow(7, { p: 99 })}|${evalDefault(3)}`;
            "#
        ),
        Ok(Value::string("5:6:6|99:7|42:42".into()))
    );
}

#[test]
fn captured_parameters_preserve_mapped_and_unmapped_arguments_and_shared_cells() {
    assert_eq!(
        crate::eval(
            r#"
            // Sloppy mapped `arguments` + closure-captured parameter intersection.
            function sloppyArgToParam(a) { arguments[0] = 9; return a; }
            function sloppyParamToArg(a) { a = 7; return arguments[0]; }
            function sloppyMulti(a, b) { arguments[1] = 5; return `${a},${b}`; }
            function sloppyCapRead(a) { arguments[0] = 3; return (() => a)(); }
            function sloppyCapWrite(a) {
                const r = () => a;
                a = 11;
                return `${r()},${arguments[0]}`;
            }
            function sloppyCapArrowMut(a) {
                const w = () => { a = 15; };
                w();
                return `${a},${arguments[0]}`;
            }

            // Strict unmapped `arguments` + closure-captured parameter intersection.
            function strictArgNoAlias(a) { "use strict"; arguments[0] = 9; return a; }
            function strictCapRead(a) { "use strict"; arguments[0] = 3; return `${(() => a)()},${arguments[0]}`; }
            function strictCapWrite(a) {
                "use strict";
                const r = () => a;
                a = 11;
                return `${r()},${arguments[0]}`;
            }

            // Shared-cell invariant on full-frame `DIRECT_MUTABLE_UPVALUES` (lexical-`this` arrows):
            // sibling closures over one cell, nested arrow mutating a captured parameter, and
            // fresh per-iteration `let` capture + TDZ.
            const host = {
                base: 1,
                run(p) {
                    let shared = 0;
                    const incA = () => { shared += this.base; return shared; };
                    const incB = () => { shared += this.base; return shared; };
                    const a1 = incA();
                    const b1 = incB();
                    const bumpP = () => { p += this.base * 10; return p; };
                    const pAfter = bumpP();
                    const fns = [];
                    for (let i = 0; i < 3; i++) {
                        fns.push(() => i + this.base - 1);
                    }
                    const iterRes = fns.map((fn) => fn()).join("");
                    let tdzOk = false;
                    try {
                        const readEarly = () => { void this.base; return late; };
                        readEarly();
                    } catch (e) {
                        tdzOk = e instanceof ReferenceError;
                    }
                    let late = 42;
                    return `${a1},${b1}|${pAfter}:${p}|${iterRes}|${tdzOk}:${late}`;
                },
            };

            [
                sloppyArgToParam(1),
                sloppyParamToArg(1),
                sloppyMulti(1, 2),
                sloppyCapRead(1),
                sloppyCapWrite(1),
                sloppyCapArrowMut(1),
                strictArgNoAlias(1),
                strictCapRead(1),
                strictCapWrite(1),
                host.run(8),
            ].join(";");
            "#
        ),
        Ok(Value::string(
            "9;7;1,5;3;11,11;15,15;1;1,3;11,1;1,2|18:18|012|true:42".into()
        ))
    );
}

#[test]
fn realm_sentinels_revalidate_on_harmless_extensions_and_respect_values_stable() {
    let mut root = crate::context::HostRoot::script();
    let eval_in = |root: &mut crate::context::HostRoot, src: &str| -> Value {
        let parsed = qjs_parser::parse_script(src).expect("parses");
        let code = crate::compile_script(&parsed).expect("compiles");
        crate::bytecode::eval_bytecode_in_realm(
            &code,
            root.activation.realm(),
            &mut root.runtime,
            None,
        )
        .expect("evaluates")
    };

    // 1. Harmless extension on Math re-arms math_pristine.
    assert_eq!(
        eval_in(
            &mut root,
            "Math.TAU = 6.2831853; function f(x) { return Math.abs(x); } f(-5) + f(-3);",
        ),
        Value::number(8.0)
    );
    assert!(root.activation.realm().math_pristine_is_valid());

    // 2. Real override invalidates math_pristine and runs custom method.
    assert_eq!(
        eval_in(
            &mut root,
            "const __origAbs = Math.abs; Math.abs = () => 999; f(-5);",
        ),
        Value::number(999.0)
    );
    assert!(!root.activation.realm().math_pristine_is_valid());

    // 3. Restoring original method re-arms math_pristine (still values_stable).
    assert_eq!(
        eval_in(&mut root, "Math.abs = __origAbs; f(-7);"),
        Value::number(7.0)
    );
    assert!(root.activation.realm().math_pristine_is_valid());

    // 4. Exhausting prototype_values_stable() (>= 4 value writes) prevents stale caching:
    //    a subsequent Math.abs overwrite MUST still be observed.
    assert_eq!(
        eval_in(
            &mut root,
            "Math.counter = 0; for (let i = 1; i <= 5; i++) Math.counter = i; \
             const a = f(-4); \
             Math.abs = () => 777; \
             const b = f(-4); \
             `${a}:${b}`;",
        ),
        Value::string("4:777".into())
    );
    assert!(!root.activation.realm().math_pristine_is_valid());

    // 5. Harmless Array.prototype extension re-arms array_species_pristine;
    //    real constructor override invalidates; restoring re-arms.
    assert_eq!(
        eval_in(
            &mut root,
            "Array.prototype.myHelper = function() { return this.length; }; \
             [1, 2, 3].map(x => x * 2).join(',');",
        ),
        Value::string("2,4,6".into())
    );
    assert_eq!(
        root.activation.realm().array_species_pristine_cached(),
        Some(true)
    );
    assert_eq!(
        eval_in(
            &mut root,
            "class SubArr extends Array {} \
             const __origArrCtor = Array.prototype.constructor; \
             Array.prototype.constructor = SubArr; \
             const sub = [1, 2].map(x => x + 1); \
             sub instanceof SubArr;",
        ),
        Value::boolean(true)
    );
    assert_eq!(
        root.activation.realm().array_species_pristine_cached(),
        Some(false)
    );
    assert_eq!(
        eval_in(
            &mut root,
            "Array.prototype.constructor = __origArrCtor; \
             const plain = [1, 2].map(x => x + 1); \
             !(plain instanceof SubArr) && plain.join(',') === '2,3';",
        ),
        Value::boolean(true)
    );
    assert_eq!(
        root.activation.realm().array_species_pristine_cached(),
        Some(true)
    );
}

#[test]
fn cold_frame_preserves_lazy_arguments_and_fast_captured_cells_across_try_catch() {
    assert_eq!(
        crate::eval(
            r#"
            let shared = 10;
            function withTryAndLazyArgs(a, b) {
                let sum = 0;
                try {
                    sum += arguments.length + arguments[0] + arguments[1] + shared;
                    shared += 1;
                    if (a < 0) throw new Error("boom");
                } catch (e) {
                    sum += 100;
                }
                // Materialize lazily only when `b === 99`.
                if (b === 99) {
                    const obj = arguments;
                    return `${sum}:${obj.length}:${obj[0]}`;
                }
                return `${sum}:${arguments.length}`;
            }

            function unwindLazyArgs(x, y) {
                try {
                    if (x === 1) throw new RangeError("unwind");
                } finally {
                    void arguments.length;
                }
                return x + y;
            }
            let caught = false;
            try { unwindLazyArgs(1, 2, 3, 4); } catch (e) { caught = e instanceof RangeError; }

            `${withTryAndLazyArgs(2, 3, 4)}|${withTryAndLazyArgs(-1, 5)}|${withTryAndLazyArgs(7, 99)}|${caught}|${shared}`;
            "#
        ),
        Ok(Value::string("18:3|117:2|120:2:7|true|13".into()))
    );
}

#[test]
fn fn_apply_arguments_forwards_without_materializing_and_handles_edge_cases() {
    // 1. Verify lowered bytecode uses FLAG_CALL_RESOLVED_LAZY_ARGS.
    let script =
        qjs_parser::parse_script("function wrap(a, b) { return target.apply(this, arguments); }")
            .unwrap();
    let bc = crate::bytecode::compile_script(&script).unwrap();
    let wrap_bc = bc
        .reg_code
        .functions
        .iter()
        .find(|f| f.name.as_ref().is_some_and(|n| n.eq_str("wrap")))
        .expect("compiled wrap function");
    assert!(
        wrap_bc.bytecode.reg_code.insts.iter().any(|inst| {
            inst.op == crate::bytecode::reg_code::RegOp::CallResolvedSpread
                && (inst.flags & crate::bytecode::reg_code::FLAG_CALL_RESOLVED_LAZY_ARGS) != 0
        }),
        "expected wrap's target.apply(this, arguments) to emit FLAG_CALL_RESOLVED_LAZY_ARGS"
    );

    // 2. End-to-end semantics: <= 8 args, > 8 args, sloppy mapped mutation,
    //    strict no-aliasing, reassigned arguments, arguments as both thisArg and argArray,
    //    custom .apply override, and non-callable receiver TypeError.
    assert_eq!(
        crate::eval(
            r#"
            function sumAll() {
                let s = 0;
                for (let i = 0; i < arguments.length; i++) s += arguments[i];
                return `${this && this.tag ? this.tag : "none"}:${arguments.length}:${s}`;
            }
            function forward(a, b) {
                return sumAll.apply(this, arguments);
            }
            function sloppyMutate(a, b) {
                a = 50;
                return sumAll.apply(this, arguments);
            }
            function strictNoAlias(a, b) {
                "use strict";
                a = 50;
                return sumAll.apply(this, arguments);
            }
            function reassigned(a, b) {
                arguments = [7, 8, 9];
                return sumAll.apply(this, arguments);
            }
            function bothArgs(a, b) {
                return (function(x, y) { return `${this.length}:${x}:${y}`; }).apply(arguments, arguments);
            }
            const custom = {
                apply(thisArg, argObj) {
                    return `custom:${thisArg}:${argObj.length}:${argObj[0]}`;
                }
            };
            function callCustom(a, b) {
                return custom.apply("ctx", arguments);
            }
            const nonCallable = { apply: Function.prototype.apply };
            function callNonCallable(a) {
                try {
                    nonCallable.apply(null, arguments);
                    return "no-throw";
                } catch (e) {
                    return e instanceof TypeError ? "TypeError" : "other";
                }
            }
            const obj = { tag: "T", forward };
            function fastNativeMapSet(m) { m.set("k", arguments); return m.get("k").length; }
            function fastNativePush(a) { a.push(1, arguments); return a[1][1]; }
            function fastNativeObjectIs() { return Object.is(undefined, arguments); }
            function fastNativeCall() { return Array.isArray.call(null, arguments); }
            [
                obj.forward(1, 2, 3),
                forward(1, 2, 3, 4, 5, 6, 7, 8, 9, 10),
                sloppyMutate(1, 2, 3),
                strictNoAlias(1, 2, 3),
                reassigned(1, 2),
                bothArgs(4, 5),
                callCustom(11, 22),
                callNonCallable(1),
                fastNativeMapSet(new Map(), 10, 20),
                fastNativePush([], 42),
                fastNativeObjectIs(1),
                fastNativeCall(1),
            ].join("|");
            "#
        ),
        Ok(Value::string(
            "T:3:6|none:10:55|none:3:55|none:3:6|none:3:24|2:4:5|custom:ctx:2:11|TypeError|3|42|false|false".into()
        ))
    );
}

#[test]
fn ro_upvalue_demotes_recovers_after_clean_hot_loop_interrupt() {
    let script = qjs_parser::parse_script(
        r#"
        const factor = 3;
        function hotLoop(n) {
            let acc = 0;
            for (let i = 0; i < n; i++) {
                acc += factor;
            }
            return acc;
        }
        hotLoop;
        "#,
    )
    .unwrap();
    let code = crate::compile_script(&script).unwrap();
    let mut root = crate::context::HostRoot::script();
    let func_val = crate::bytecode::eval_bytecode_in_realm(
        &code,
        root.activation.realm(),
        &mut root.runtime,
        None,
    )
    .unwrap();
    let func = func_val.as_function().expect("hotLoop function");
    let tpl = func
        .bytecode
        .as_deref()
        .and_then(|bc| bc.frame_template())
        .expect("hotLoop has FrameTemplate");
    assert!(tpl.ro_upvalue_promotion_enabled());

    // Saturate ro_upvalue_demotes as if transient early writes occurred.
    tpl.note_ro_upvalue_demote(u8::MAX);
    assert!(!tpl.ro_upvalue_promotion_enabled());

    // Arm a benign interrupt handler so loop back-edges trigger SegmentTag::Interrupt,
    // exercising handle_segment_interrupt -> maybe_recover_ro_upvalue_demotes().
    root.runtime
        .stack_policy
        .set_interrupt_handler(Some(Box::new(|| false)));
    let call_parsed = qjs_parser::parse_script("hotLoop(2000);").unwrap();
    let call_code = crate::compile_script(&call_parsed).unwrap();
    let res = crate::bytecode::eval_bytecode_in_realm(
        &call_code,
        root.activation.realm(),
        &mut root.runtime,
        None,
    )
    .unwrap();
    root.runtime.stack_policy.set_interrupt_handler(None);
    assert_eq!(res, Value::number(6000.0));
    assert!(
        tpl.ro_upvalue_promotion_enabled(),
        "ro_upvalue_demotes should reset after a clean hot-loop segment interrupt"
    );
}
