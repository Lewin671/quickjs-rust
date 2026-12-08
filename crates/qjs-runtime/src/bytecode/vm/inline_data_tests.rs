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
fn ool_captured_non_number_binary_compare_and_string_add_preserve_semantics() {
    assert_eq!(
        crate::eval(
            r#"
            function makeSuite() {
                let tag = "alpha";
                let obj = { k: 1 };
                let undef = undefined;
                function inner(other, n) {
                    const eq1 = tag === other;
                    const ne1 = tag !== other;
                    const selfEq = tag === tag;
                    const selfNe = tag !== tag;
                    const looseUndef = undef == null;
                    const objEq = obj === other;
                    let branch = 0;
                    if (tag === other) branch += 1;
                    if (tag !== "beta") branch += 2;
                    if (undef == null) branch += 4;
                    const cat1 = tag + "-" + n + "-" + true + "-" + null + "-" + undef;
                    const cat2 = n + ":" + tag;
                    let acc = "p";
                    for (let i = 0; i < 3; i++) {
                        acc = acc + i;
                    }
                    let shared = "x";
                    const alias = shared;
                    shared = shared + "y";
                    return `${eq1},${ne1},${selfEq},${selfNe},${looseUndef},${objEq},${branch}|${cat1}|${cat2}|${acc}|${alias}:${shared}`;
                }
                return function run() {
                    return inner("alpha", 7) + " || " + inner(obj, 9);
                };
            }
            const symErr = (() => {
                try {
                    return "" + Symbol("s");
                } catch (e) {
                    return e.name;
                }
            })();
            const objConcat = (() => {
                const o = { valueOf() { return "val"; } };
                return "pre:" + o;
            })();
            makeSuite()() + " || " + symErr + " || " + objConcat;
            "#
        ),
        Ok(Value::string(
            "true,false,true,false,true,false,7|alpha-7-true-null-undefined|7:alpha|p012|x:xy || false,true,true,false,true,true,6|alpha-9-true-null-undefined|9:alpha|p012|x:xy || TypeError || pre:val".into()
        ))
    );
}

#[test]
fn ool_instanceof_fast_path_and_edge_fallbacks() {
    assert_eq!(
        crate::eval(
            r#"
            function Box(v) { this.v = v; }
            class SubBox extends Box {}
            function check(lhs, rhs) { return lhs instanceof rhs; }

            const box = new Box(1);
            const sub = new SubBox(2);
            const plain = {};
            const nullProto = Object.create(null);

            const basic = [
                check(1, Box),
                check(null, Box),
                check(undefined, Box),
                check("s", Box),
                check(true, Box),
                check(Symbol("x"), Object),
                check(box, Box),
                check(sub, Box),
                check(plain, Box),
                check(nullProto, Box),
                check(1, () => {}),
            ].join(",");

            // Getter on Fn.prototype must NOT fire for primitive LHS, MUST fire for object LHS.
            let getterHits = 0;
            const WithGetter = () => {};
            Object.defineProperty(WithGetter, "prototype", {
                get() { getterHits++; return Box.prototype; },
                configurable: true,
            });
            const gPrim = check(42, WithGetter);
            const gAfterPrim = getterHits;
            const gObj = check(box, WithGetter);
            const gAfterObj = getterHits;

            // Custom Symbol.hasInstance on own function and via prototype chain (derived class).
            function Custom() {}
            Object.defineProperty(Custom, Symbol.hasInstance, {
                value(v) { return v === 1; },
            });
            class BaseHas {
                static [Symbol.hasInstance](v) { return v === 2; }
            }
            class DerivedHas extends BaseHas {}
            const customRes = [
                check(1, Custom),
                check(2, Custom),
                check(2, DerivedHas),
                check(3, DerivedHas),
            ].join(",");

            // Proxy on RHS and LHS.
            let proxyRhsHits = 0;
            const proxyRhs = new Proxy(Box, {
                get(t, k, r) {
                    if (k === Symbol.hasInstance) {
                        proxyRhsHits++;
                        return (v) => v === 1;
                    }
                    return Reflect.get(t, k, r);
                },
            });
            let proxyLhsHits = 0;
            const proxyLhs = new Proxy(box, {
                getPrototypeOf(t) {
                    proxyLhsHits++;
                    return Reflect.getPrototypeOf(t);
                },
            });
            const proxyRes = `${check(1, proxyRhs)}:${proxyRhsHits}:${check(proxyLhs, Box)}:${proxyLhsHits}`;

            // Non-callable RHS and non-object arrow prototype with object LHS must throw TypeError.
            const nonCallableErr = (() => {
                try { return check(1, {}); } catch (e) { return e.name; }
            })();
            const arrowObjErr = (() => {
                try { return check(plain, () => {}); } catch (e) { return e.name; }
            })();

            `${basic}|${gPrim}:${gAfterPrim}:${gObj}:${gAfterObj}|${customRes}|${proxyRes}|${nonCallableErr}:${arrowObjErr}`;
            "#
        ),
        Ok(Value::string(
            "false,false,false,false,false,false,true,true,false,false,false|false:0:true:1|true,false,true,false|true:1:true:1|TypeError:TypeError".into()
        ))
    );
}
