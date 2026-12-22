use super::*;
use crate::Value;
use crate::bytecode::ir::Local;

fn test_local(name: &str) -> Local {
    Local {
        name: name.to_owned(),
        compiler_temporary: false,
        hoisted: true,
        hoisted_function: false,
        parameter: false,
        catch_binding: false,
        mutable: true,
        from_env: false,
        sloppy_global_fallback: false,
    }
}

#[test]
fn reg_inst_fits_compact_12_byte_budget() {
    assert_eq!(std::mem::size_of::<RegInst>(), 12);
    assert!(std::mem::size_of::<RegInst>() <= 16);
}

#[test]
#[should_panic(expected = "bytecode stack underflow")]
fn verifier_rejects_stack_underflow() {
    let mut plan = BindingPlan::default();
    verify_and_lower(
        vec![Op::Return],
        &mut plan,
        &[],
        false,
        Vec::new(),
        false,
        &StaticLocalProof::default(),
    );
}

#[test]
#[should_panic(expected = "bytecode stack depth mismatch at pc")]
fn verifier_rejects_inconsistent_join_depths() {
    let mut plan = BindingPlan::default();
    verify_and_lower(
        vec![
            Op::LoadConst(0),
            Op::JumpIfFalse(3),
            Op::LoadConst(0),
            Op::Return,
        ],
        &mut plan,
        &[],
        false,
        vec![Value::undefined()],
        false,
        &StaticLocalProof::default(),
    );
}

#[test]
fn verifier_maps_locals_and_temporaries_and_fuses_compare_jump() {
    let script = qjs_parser::parse_script(
        "function sum(n) { var t = 0; for (var i = 0; i < n; i++) { t += i; } return t; } \
         function cmp(a, b) { if (a.x < b.y) return 1; return 0; }",
    )
    .unwrap();
    let compiled = crate::bytecode::compile_script(&script).unwrap();
    let sum_bc = &compiled.reg_code.functions[0].bytecode;
    assert_eq!(usize::from(sum_bc.reg_code.num_locals), sum_bc.locals.len());
    assert!(sum_bc.reg_code.num_registers >= sum_bc.reg_code.num_locals + 2);
    assert!(sum_bc.reg_code.insts.iter().any(|inst| {
        inst.op == RegOp::CmpLtJumpFalse
            && (inst.flags & crate::bytecode::reg_code::FLAG_CMP_LHS_LOCAL) != 0
            && (inst.flags & crate::bytecode::reg_code::FLAG_CMP_RHS_LOCAL) != 0
    }));
    assert!(
        sum_bc
            .reg_code
            .insts
            .iter()
            .any(|inst| inst.op == RegOp::UpdateLocal)
    );
    let cmp_bc = &compiled.reg_code.functions[1].bytecode;
    assert!(
        cmp_bc
            .reg_code
            .insts
            .iter()
            .any(|inst| inst.op == RegOp::CmpLtJumpFalse)
    );
}

#[test]
fn async_disposal_loop_verifies_uniform_stack_depth() {
    let script =
        qjs_parser::parse_script("async function f() { await using x = null; return 1; }").unwrap();
    let compiled = crate::bytecode::compile_script(&script).unwrap();
    let f_bc = &compiled.reg_code.functions[0].bytecode;
    assert!(
        f_bc.reg_code
            .insts
            .iter()
            .any(|inst| inst.op == RegOp::DisposeAsyncStep)
    );
    let _ = test_local("unused");
    let _ = Value::undefined();
}

#[test]
fn peephole_update_and_compare_preserve_tdz_bigint_valueof_and_short_circuit() {
    assert_eq!(
        crate::eval(
            "function probe() {\
                let bi = 1n; bi++; ++bi; bi--;\
                let obj = { valueOf() { return 9; } }; obj++;\
                let captured = 5; const rd = () => captured; captured++; --captured;\
                let tdz = false; try { x++; let x = 1; } catch (e) { tdz = e instanceof ReferenceError; }\
                let cst = false; try { const c = 1; c++; } catch (e) { cst = e instanceof TypeError; }\
                let nan = NaN; let selfNe = (nan !== nan) && (bi > 1n);\
                let scFalse = (captured > 100) && 'unreachable';\
                let scLocalFalse = (captured < 2) && 'unreachable';\
                return [bi.toString(), obj, rd(), tdz, cst, selfNe, scFalse, scLocalFalse].join(':');\
            }\
            probe();"
        ),
        Ok(Value::string("2:10:5:true:true:true:false:false".into()))
    );
}

#[test]
fn fuses_three_address_local_ops_and_this_named_reads() {
    let script = qjs_parser::parse_script(
        "function compute(a, b) { let c = 10; c = a + b; let d = c * 3; return (a - b) + d + this.scale + this.helper(a) + b.toString(); }",
    )
    .unwrap();
    let compiled = crate::bytecode::compile_script(&script).unwrap();
    let insts = &compiled.reg_code.functions[0].bytecode.reg_code.insts;
    assert!(insts.iter().any(|i| {
        i.op == RegOp::StoreConstLocal
            && (i.flags & crate::bytecode::reg_code::FLAG_STORE_CONST_ASSIGN) == 0
    }));
    assert!(insts.iter().any(|i| {
        i.op == RegOp::Add
            && (i.flags & crate::bytecode::reg_code::FLAG_BIN_LHS_LOCAL) != 0
            && (i.flags & crate::bytecode::reg_code::FLAG_BIN_RHS_LOCAL) != 0
            && (i.flags & crate::bytecode::reg_code::FLAG_BIN_ASSIGN_DST) != 0
    }));
    assert!(insts.iter().any(|i| {
        i.op == RegOp::Sub
            && (i.flags & crate::bytecode::reg_code::FLAG_BIN_LHS_LOCAL) != 0
            && (i.flags & crate::bytecode::reg_code::FLAG_BIN_RHS_LOCAL) != 0
            && (i.flags & crate::bytecode::reg_code::FLAG_BIN_ASSIGN_DST) == 0
    }));
    assert!(insts.iter().any(|i| i.op == RegOp::BinaryConst));
    assert!(insts.iter().any(|i| i.op == RegOp::GetThisPropNamed));
    assert!(insts.iter().any(|i| i.op == RegOp::GetThisMethodNamed));
    assert!(insts.iter().any(|i| i.op == RegOp::GetMethodNamed));
}

#[test]
fn three_address_local_ops_preserve_nan_neg_zero_bigint_valueof_tdz_and_const() {
    assert_eq!(
        crate::eval(
            "function run() {\
                let pz = 0, nz = -0;\
                let sumNegZero = 1 / (nz + nz);\
                let mulNegZero = 1 / (nz * 1);\
                let nan = NaN, one = 1;\
                let nanChecks = [nan < one, nan <= one, nan > one, nan >= one, nan === nan, nan !== nan].join(',');\
                let biA = 10n, biB = 25n;\
                biA = biA + biB;\
                let mixErr = false;\
                try { let m = biA + one; } catch (e) { mixErr = e instanceof TypeError; }\
                let x = 10;\
                let mutator = { valueOf() { x = 99; return 5; } };\
                let y = x + mutator;\
                let z = 10;\
                let mut2 = { valueOf() { z = 77; return 4; } };\
                z = z + mut2;\
                let tdzSrc = false;\
                try { let r = uninit + 1; let uninit = 2; } catch (e) { tdzSrc = e instanceof ReferenceError; }\
                let tdzConstAssign = false;\
                try { uninit2 = 5; let uninit2 = 2; } catch (e) { tdzConstAssign = e instanceof ReferenceError; }\
                let rhsRan = 0, constErr = false;\
                try { const k = 1; let side = { valueOf() { rhsRan++; return 2; } }; k = k + side; } catch (e) { constErr = e instanceof TypeError; }\
                let constLitErr = false;\
                try { const k2 = 1; k2 = 9; } catch (e) { constLitErr = e instanceof TypeError; }\
                return [sumNegZero, mulNegZero, nanChecks, biA.toString(), mixErr, x, y, z, tdzSrc, tdzConstAssign, rhsRan, constErr, constLitErr].join('|');\
            }\
            run();"
        ),
        Ok(Value::string(
            "-Infinity|-Infinity|false,false,false,false,false,true|35|true|99|15|14|true|true|1|true|true".into()
        ))
    );
}

#[test]
fn inline_upvalues_and_this_named_ic_handle_tdz_sloppy_boxing_and_string_proto_mutation() {
    assert_eq!(
        crate::eval(
            "function upvalueSuite() {\
                let x = 0;\
                const incLet = () => { x = x + 1; return x; };\
                var v = 10;\
                const incVar = () => { v = v + 2; v = 50; return v; };\
                const k = 7;\
                function addReadonly(n) { return n + k; }\
                const readBefore = () => late;\
                let tdzCaught = false;\
                try { readBefore(); } catch (e) { tdzCaught = e instanceof ReferenceError; }\
                let late = 33;\
                return [incLet(), incLet(), incVar(), addReadonly(5), tdzCaught, readBefore()].join(':');\
            }\
            function sloppyThis() { return (typeof this) + ':' + (this instanceof Number) + ':' + this.valueOf(); }\
            class Base {}\
            class Sub extends Base {\
                constructor() {\
                    let preSuperTdz = false;\
                    try { void this.prop; } catch (e) { preSuperTdz = e instanceof ReferenceError; }\
                    super();\
                    this.prop = 19;\
                    this.ok = preSuperTdz && this.prop === 19;\
                }\
            }\
            const origSlice = String.prototype.slice;\
            function callSlice(s) { return s.slice(1, 3); }\
            const before = callSlice('abcd') + ',' + callSlice('wxyz');\
            String.prototype.slice = function() { 'use strict'; return 'patched:' + (typeof this) + ':' + this; };\
            const patched = callSlice('hi');\
            Object.defineProperty(String.prototype, 'slice', {\
                configurable: true,\
                get() { 'use strict'; return () => 'getter:' + (typeof this) + ':' + this; }\
            });\
            const viaGetter = callSlice('yo');\
            delete String.prototype.slice;\
            const afterDelete = typeof ('abc'.slice);\
            Object.defineProperty(String.prototype, 'slice', {\
                value: origSlice, writable: true, enumerable: false, configurable: true\
            });\
            const restored = callSlice('abcd');\
            [upvalueSuite(), sloppyThis.call(7), new Sub().ok, before, patched, viaGetter, afterDelete, restored].join('|');"
        ),
        Ok(Value::string(
            "1:2:50:12:true:33|object:true:7|true|bc,xy|patched:string:hi|getter:string:yo|undefined|bc".into()
        ))
    );
}

#[test]
fn update_global_discarded_sets_and_binary_assign_local_preserve_all_edge_semantics() {
    let rt = crate::Runtime::new();
    let realm = rt.main_realm();
    assert_eq!(
        realm.eval(
            "var gCount = 0;\
             let gLex = 10;\
             gUndecl = 100;\
             for (var idx = 0; idx < 50; idx++) { gCount++; gLex--; ++gUndecl; }\
             globalThis.delObj = { valueOf() { delete globalThis.delObj; return 7; } };\
             delObj++;\
             var strictDelThrew = false;\
             globalThis.strictDel = { valueOf() { delete globalThis.strictDel; return 3; } };\
             try { (function() { 'use strict'; strictDel++; })(); } catch (e) { strictDelThrew = e instanceof ReferenceError; }\
             function propAndArraySuite() {\
                 let obj = { a: 1, b: 2 };\
                 obj.a = 10;\
                 let exprRes = (obj.b = 20);\
                 let arr = [1, 2, 3];\
                 arr[0] = 9;\
                 let k = 1;\
                 arr[k] = 8;\
                 let kept = (arr[2] = 7);\
                 let ta = new Float64Array(3);\
                 ta[0] = 1.5;\
                 ta[k] = 2.5;\
                 let taKept = (ta[2] = 3.5);\
                 let protoHit = 0;\
                 let p = Object.defineProperty({}, '1', { set(v) { protoHit = v; } });\
                 let sparse = [1, , 3];\
                 Object.setPrototypeOf(sparse, p);\
                 sparse[1] = 42;\
                 let frozenThrew = false;\
                 let frz = Object.freeze({ x: 1 });\
                 try { 'use strict'; (function() { 'use strict'; frz.x = 2; })(); } catch (e) { frozenThrew = e instanceof TypeError; }\
                 let acc = 0;\
                 for (let j = 0; j < 5; j++) { acc += obj.a + arr[0]; }\
                 return [obj.a, obj.b, exprRes, arr.join(','), kept, ta[0] + ta[1] + taKept, protoHit, frozenThrew, acc].join(':');\
             }\
             [gCount, gLex, gUndecl, globalThis.delObj, strictDelThrew, propAndArraySuite()].join('|');"
        ),
        Ok(Value::string(
            "50|-40|150|8|true|10:20:20:9,8,7:7:7.5:42:true:95".into()
        ))
    );
}

#[test]
fn fused_calls_construct_captured_updates_and_global_ops_preserve_semantics() {
    let script = qjs_parser::parse_script(
        "gA = 0; gB = 3; while (gA < 10) { gA = gA + gB; }\
         function outer(n) {\
             let cap = 0;\
             const step = (d) => { cap++; cap = cap + d; return cap < n; };\
             function Pair(x, y) { this.x = x; this.y = y; }\
             let acc = 0;\
             for (let i = 0; i < 4; i++) {\
                 step(i);\
                 let p = new Pair(i, cap);\
                 acc += p.x + p.y;\
             }\
             return acc + ':' + cap;\
         }",
    )
    .expect("script should parse");
    let top = crate::bytecode::compiler::compile_script(&script).expect("script should compile");
    assert!(
        top.reg_code
            .insts
            .iter()
            .any(|i| i.op == RegOp::CompareGlobalConstJumpFalse)
    );
    assert!(
        top.reg_code
            .insts
            .iter()
            .any(|i| i.op == RegOp::BinaryGlobal)
    );
    let outer = &top.reg_code.functions[0].bytecode.reg_code.insts;
    assert!(outer.iter().any(|i| i.op == RegOp::CallLocal));

    let rt = crate::Runtime::new();
    let realm = rt.main_realm();
    assert_eq!(
        realm.eval(
            "var gA = 0; var gB = 3;\
             while (gA < 10) { gA = gA + gB; }\
             function add2(a, b) { return a + b; }\
             function outer(n) {\
                 let cap = 0;\
                 const step = (d) => { cap++; cap = cap + d; return cap < n; };\
                 function Pair(x, y) { this.x = x; this.y = y; }\
                 class Box { constructor(v) { this.v = v; } }\
                 let acc = 0;\
                 for (let i = 0; i < 4; i++) {\
                     step(i);\
                     let p = new Pair(i, cap);\
                     let b = new Box(add2(p.x, p.y));\
                     acc += b.v;\
                 }\
                 const constCap = 5;\
                 let constThrew = false;\
                 const badWrite = () => { constCap = constCap + 1; };\
                 try { badWrite(); } catch (e) { constThrew = e instanceof TypeError; }\
                 class BaseC {}\
                 class DerivedOk extends BaseC { constructor() { super(); } }\
                 class DerivedObj extends BaseC { constructor() { return { custom: 1 }; } }\
                 class DerivedNoSuper extends BaseC { constructor() {} }\
                 class DerivedPrim extends BaseC { constructor() { return 42; } }\
                 new DerivedOk();\
                 new DerivedObj();\
                 let noSuperErr = false, primErr = false;\
                 try { new DerivedNoSuper(); } catch (e) { noSuperErr = e instanceof ReferenceError; }\
                 try { new DerivedPrim(); } catch (e) { primErr = e instanceof TypeError; }\
                 return [gA, acc, cap, constThrew, noSuperErr, primErr].join(':');\
             }\
             outer(100);"
        ),
        Ok(Value::string("12:26:10:true:true:true".into()))
    );
}

#[test]
fn function_prologue_end_elision_matches_body_entry_and_generator_contracts() {
    let script = qjs_parser::parse_script(
        "function leaf(a, b) { return a + b; }\
         function noParamClosure() { let x = 1; return () => x; }\
         async function plainAsync(x) { return await x; }\
         function* emptyGen() {}\
         async function* asyncGen(x) { yield x; }\
         function splitDefault(a = 1) { var b = a + 1; return b; }\
         function splitEval(a = 1) { var b = a; return () => eval('b'); }\
         function capInitializer(a = 1, b = () => a) { var a = 2; return () => a + b(); }\
         function argBodyCopy(a = 1) { var arguments = 2; return arguments + a; }\
         function capParam(a) { return () => a; }\
         function capDestruct([a]) { return () => a; }\
         function capRest(...a) { return () => a.length; }\
         function capDefault(a = 1) { return () => a; }\
         function evalParam(a = eval('5')) { return a; }\
         class GenMethods { *m() {} async *am() {} }",
    )
    .expect("script should parse");
    let top = crate::bytecode::compiler::compile_script(&script).expect("script should compile");
    let has_prologue = |name: &str| -> bool {
        let tpl = top
            .reg_code
            .functions
            .iter()
            .find(|f| f.name.as_ref().is_some_and(|n| n.eq_str(name)))
            .unwrap_or_else(|| panic!("missing function {name}"));
        tpl.bytecode
            .reg_code
            .insts
            .iter()
            .any(|i| i.op == RegOp::FunctionPrologueEnd)
    };
    assert!(!has_prologue("leaf"));
    assert!(!has_prologue("noParamClosure"));
    assert!(!has_prologue("plainAsync"));
    assert!(has_prologue("emptyGen"));
    assert!(has_prologue("asyncGen"));
    // The body has its own variable environment, but only a dynamic scope
    // below it could tell.
    assert!(!has_prologue("splitDefault"));
    assert!(!has_prologue("capInitializer"));
    assert!(has_prologue("splitEval"));
    assert!(has_prologue("argBodyCopy"));
    // Simple parameter and plain identifier rest parameter with capturing closure
    // both have prologue_pc == 0: frame entry already ran link_frame_write_capabilities,
    // so FunctionPrologueEnd is elided.
    assert!(!has_prologue("capParam"));
    assert!(!has_prologue("capRest"));
    // Cells of a non-simple list never carry a write capability to link.
    assert!(!has_prologue("capDestruct"));
    assert!(!has_prologue("capDefault"));
    assert!(has_prologue("evalParam"));

    let class_def = &top.reg_code.classes[0];
    for element in &class_def.elements {
        if let crate::bytecode::ir_class::ClassElementDef::Method(m) = element {
            assert!(
                m.bytecode
                    .reg_code
                    .insts
                    .iter()
                    .any(|i| i.op == RegOp::FunctionPrologueEnd),
                "generator class method must retain FunctionPrologueEnd"
            );
        }
    }

    let rt = crate::Runtime::new();
    let realm = rt.main_realm();
    assert_eq!(
        realm.eval(
            "var log = [];\
             function* g(a = (log.push('param'), 10)) {\
                 log.push('body');\
                 yield a + 1;\
             }\
             var it = g();\
             var beforeNext = log.join(',');\
             var step1 = it.next().value;\
             var afterNext = log.join(',');\
             function* throwingParam(a = (() => { throw new RangeError('boom'); })()) {\
                 log.push('unreachable');\
                 yield a;\
             }\
             var syncErr = '';\
             try { throwingParam(); } catch (e) { syncErr = e.name; }\
             function splitEval(a = 3, f = () => a) {\
                 var a = 99;\
                 return f() + ':' + a;\
             }\
             function argCopy(a = 4) {\
                 var arguments = 10;\
                 return arguments + a;\
             }\
             function capParamMut(x) {\
                 var get = () => x;\
                 x = x + 5;\
                 return get();\
             }\
             class C { *m() { log.push('cm'); yield 7; } }\
             var cm = new C().m();\
             var cmBefore = log.length;\
             var cmVal = cm.next().value;\
             [beforeNext, step1, afterNext, syncErr, splitEval(), argCopy(), capParamMut(2), cmBefore, cmVal].join('|');"
        ),
        Ok(Value::string(
            "param|11|param,body|RangeError|3:99|14|7|2|7".into()
        ))
    );
}

#[test]
fn to_property_key_for_access_and_clear_local_preserve_semantics() {
    let rt = crate::Runtime::new();
    let realm = rt.main_realm();
    assert_eq!(
        realm.eval(
            "var arr = [10, 20, 30];\
             arr[0] += 1;\
             arr[-0] += 2;\
             var obj = { '-1': 1, '1.5': 2, 'NaN': 3, 'Infinity': 4, '4294967295': 5, '4294967296': 6, 'caf\u{00E9}': 7, '\u{1F600}': 8 };\
             var sym = Symbol('k');\
             obj[sym] = 9;\
             var coerceCalls = 0;\
             var keyObj = { toString() { coerceCalls++; return 'dyn'; } };\
             obj.dyn = 10;\
             var keys = [-1, 1.5, NaN, Infinity, 4294967295, 4294967296, 'caf\u{00E9}', '\u{1F600}', sym, keyObj];\
             for (var i = 0; i < keys.length; i++) {\
                 obj[keys[i]] += 100;\
             }\
             var tdzErrors = 0;\
             for (var j = 0; j < 3; j++) {\
                 try { x; } catch (e) { if (e instanceof ReferenceError) tdzErrors++; }\
                 let x = j;\
             }\
             var fns = [];\
             for (var k = 0; k < 3; k++) {\
                 let c = k * 10;\
                 fns.push(() => c);\
             }\
             [\
                 arr[0],\
                 obj['-1'], obj['1.5'], obj['NaN'], obj['Infinity'],\
                 obj['4294967295'], obj['4294967296'], obj['caf\u{00E9}'], obj['\u{1F600}'],\
                 obj[sym], obj.dyn, coerceCalls,\
                 tdzErrors,\
                 fns.map(f => f()).join(',')\
             ].join('|');"
        ),
        Ok(Value::string(
            "13|101|102|103|104|105|106|107|108|109|110|1|3|0,10,20".into()
        ))
    );
}

#[test]
fn written_ranges_cover_locals_multi_reg_temps_and_skip_received_upvalue_holes() {
    let contains =
        |ranges: &[std::ops::Range<u16>], reg: u16| ranges.iter().any(|r| r.contains(&reg));

    let script = qjs_parser::parse_script(
        "function outer(x) {\
            let u1 = x + 1, u2 = x + 2;\
            return function inner(a) {\
                return u1 + u2 + a;\
            };\
         }\
         function calls(f, a, b) {\
            var r = f(a, b);\
            return this.m(r) + a.m(b);\
         }",
    )
    .unwrap();
    let compiled = crate::bytecode::compile_script(&script).unwrap();

    // Inner closure: received upvalues are omitted from written_ranges while parameter `a`
    // and temporary destinations are included.
    let outer_bc = &compiled.reg_code.functions[0].bytecode;
    let inner_bc = &outer_bc.reg_code.functions[0].bytecode;
    let inner_ranges = &inner_bc.reg_code.written_ranges;
    for (slot, local) in inner_bc.locals.iter().enumerate() {
        if local.is_received_upvalue() {
            assert!(
                !contains(inner_ranges, slot as u16),
                "received upvalue slot {slot} ({}) should not be marked written",
                local.name
            );
        } else if local.parameter {
            assert!(
                contains(inner_ranges, slot as u16),
                "parameter slot {slot} ({}) must be marked written",
                local.name
            );
        }
    }

    // Multi-register destinations (`CallLocal` scratch slots, `GetThisMethodNamed`,
    // `GetMethodNamed` with fused local receiver) must all be covered.
    let calls_bc = &compiled.reg_code.functions[1].bytecode;
    let calls_ranges = &calls_bc.reg_code.written_ranges;
    for &inst in &calls_bc.reg_code.insts {
        match inst.op {
            RegOp::CallLocal | RegOp::CallGlobal => {
                let argc_tag = inst.flags & 0x03;
                let argc = if argc_tag == crate::bytecode::reg_code::CALL_CONTIGUOUS_ARGS_TAG {
                    if inst.op == RegOp::CallLocal {
                        inst.imm as u16
                    } else {
                        inst.c
                    }
                } else {
                    u16::from(argc_tag)
                };
                for offset in 0..=argc {
                    assert!(
                        contains(calls_ranges, inst.a + offset),
                        "call scratch reg {} missing from written_ranges",
                        inst.a + offset
                    );
                }
            }
            RegOp::GetThisMethodNamed => {
                assert!(contains(calls_ranges, inst.a));
                assert!(contains(calls_ranges, inst.a + 1));
            }
            RegOp::GetMethodNamed if inst.c != NO_REG => {
                assert!(contains(calls_ranges, inst.a));
                assert!(contains(calls_ranges, inst.a + 1));
            }
            _ => {}
        }
    }
}

#[test]
fn await_resumed_evaluation_order_preserves_pre_suspension_operands() {
    let rt = crate::Runtime::new();
    let realm = rt.main_realm();
    realm
        .eval(
            "var results = [];\
             var shared = 1;\
             function collect(a, b, c) { return [a, b, c].join('/'); }\
             async function binAwait(a) {\
                 let x = a;\
                 let r = x + (await Promise.resolve((x = 50, 7))) + x + shared;\
                 results.push('bin:' + r);\
             }\
             async function callAwait(a) {\
                 let x = a;\
                 let r = collect(x, await Promise.resolve((x = 60, 8)), x + shared);\
                 results.push('call:' + r);\
             }\
             binAwait(3);\
             callAwait(4);\
             shared = 100;",
        )
        .expect("async eval should succeed");
    assert_eq!(
        realm.eval("results.join('|')"),
        Ok(Value::string("bin:160|call:4/8/160".into()))
    );
}

#[test]
fn value_producing_update_local_emits_single_op_and_preserves_semantics() {
    let script = qjs_parser::parse_script(
        "function loop(arr, n) {\
             let sum = 0;\
             let i = 0;\
             let p = n;\
             while (p--) {\
                 sum += arr[i++];\
                 sum += arr[--n];\
             }\
             return sum;\
         }",
    )
    .expect("parse");
    let compiled = crate::bytecode::compile_script(&script).expect("compile");
    let fn_bc = &compiled.reg_code.functions[0].bytecode;
    let value_updates = fn_bc
        .reg_code
        .insts
        .iter()
        .filter(|inst| {
            inst.op == RegOp::UpdateLocal
                && (inst.flags & crate::bytecode::reg_code::FLAG_UPDATE_PRODUCE_VALUE) != 0
        })
        .count();
    assert_eq!(
        value_updates, 3,
        "expected 3 value-producing UpdateLocal ops (p--, i++, --n)"
    );
    assert_eq!(
        crate::eval(
            "function loop(arr, n) {\
                 let sum = 0, i = 0, p = n;\
                 while (p--) { sum += arr[i++]; sum += arr[--n]; }\
                 return sum;\
             }\
             function edges() {\
                 let b = 10n;\
                 const pre = ++b, post = b++;\
                 let s = '5';\
                 const sPost = s++;\
                 const k = 1;\
                 let dst = 99;\
                 let constErr = false;\
                 try { dst = k++; } catch (e) { constErr = e instanceof TypeError; }\
                 return pre === 11n && post === 11n && b === 12n && sPost === 5 && s === 6 && dst === 99 && constErr;\
             }\
             loop([1, 2, 3, 4], 4) === 20 && edges();"
        ),
        Ok(Value::boolean(true))
    );
}

#[test]
fn destination_targeting_and_ctmp_forwarding_preserve_aliasing_and_throws() {
    let script = qjs_parser::parse_script(
        "function compound(r, bt, rl, obj) {\
             r[rl] -= bt[rl];\
             obj.x += 3;\
             let y = -rl;\
             let z = obj.x;\
             z = z.next;\
             let a = r[0];\
             a = a[0];\
             return y + z + a;\
         }",
    )
    .expect("parse");
    let compiled = crate::bytecode::compile_script(&script).expect("compile");
    let fn_bc = &compiled.reg_code.functions[0].bytecode;
    let store_locals = fn_bc
        .reg_code
        .insts
        .iter()
        .filter(|inst| inst.op == RegOp::StoreLocal)
        .count();
    assert!(
        store_locals <= 3,
        "expected ctmp copy forwarding + destination targeting to eliminate temp StoreLocals, got {store_locals}"
    );
    assert_eq!(
        crate::eval(
            "function testAll() {\
                 const r = [10, 20, 30];\
                 const bt = [1, 2, 3];\
                 let rl = 1;\
                 r[rl] -= bt[rl];\
                 let arr = [100, 200];\
                 const other = [5, 6];\
                 arr[0] += (arr = other, 7);\
                 let x = 1;\
                 const chain = (x = 2) + (x = 5) + x;\
                 let node = { v: 1, next: { v: 2, next: null } };\
                 node = node.next;\
                 let nested = [[42]];\
                 nested = nested[0];\
                 nested = nested[0];\
                 let n = 7;\
                 n = -n;\
                 let keep = 'orig';\
                 let boom = { get p() { throw new Error('boom'); } };\
                 let caught = false;\
                 try { keep = boom.p; } catch (e) { caught = e.message === 'boom'; }\
                 let keep2 = 'orig2';\
                 let caught2 = false;\
                 try { keep2 = null.p; } catch (e) { caught2 = e instanceof TypeError; }\
                 let loopSum = 0;\
                 for (let i = 0; i < 4; i++) { const c = i * 2; let l = c + 1; loopSum += l; }\
                 return r[1] === 18 && arr[0] === 5 && chain === 12 && node.v === 2 && nested === 42 && n === -7 && keep === 'orig' && caught && keep2 === 'orig2' && caught2 && loopSum === 16;\
             }\
             testAll();"
        ),
        Ok(Value::boolean(true))
    );
}

#[test]
fn unstable_lhs_materializes_before_impure_rhs_in_multi_operand_ops() {
    assert_eq!(
        crate::eval(
            "var log = [];\
             var px = new Proxy({ y: 17 }, {\
                 has(o, k) { if (typeof k === 'string') log.push('h' + k); return k in o; },\
                 get(o, k, r) { if (typeof k === 'string') log.push('g' + k); return Reflect.get(o, k, r); }\
             });\
             var a = undefined;\
             var f;\
             with (px) {\
                 class Q {\
                     static { f = () => (a + z); }\
                 }\
             }\
             try { f(); } catch (e) {}\
             log.join(' ');"
        ),
        Ok(Value::string("hf ha hz".into()))
    );
}

#[test]
fn pop_store_dup_flush_unstable_operands_below_left_to_right() {
    assert_eq!(
        crate::eval(
            "var log = [];\
             Object.defineProperty(globalThis, 'G1', { get() { log.push('G1'); return { p: 1 }; }, configurable: true });\
             Object.defineProperty(globalThis, 'G2', { get() { log.push('G2'); return 2; }, configurable: true });\
             var r1 = (function() { var y; return G2 + ({ p: y } = G1).p; })();\
             var s1 = log.join(',');\
             log = [];\
             var m2 = '';\
             try { (function() { return G1 + (c, 1); let c = 1; })(); } catch (e) { m2 = e.name + ':' + e.message; }\
             var s2 = log.join(',');\
             var m3 = '';\
             try { (function() { return a + (c, 1); let a = 1, c = 2; })(); } catch (e) { m3 = e.name + ':' + e.message; }\
             [r1, s1, s2, m2.includes('c'), m3.includes('a') && !m3.includes('`c`')].join('|');"
        ),
        Ok(Value::string("3|G2,G1|G1|true|true".into()))
    );
}

#[test]
fn caught_tdz_in_call_local_and_call_global_preserves_error_object() {
    assert_eq!(
        crate::eval(
            "function f() {}\
             var G1 = 1;\
             function run() {\
               var out = [];\
               (function() { try { f(d); } catch (e) { out.push(typeof e + ':' + e.name); } let d = 3; })();\
               (function() { var b = 1; try { f((b, d)); } catch (e) { out.push(typeof e + ':' + e.name); } let d = 3; })();\
               (function() { try { f((G1, d)); } catch (e) { out.push(typeof e + ':' + e.name); } let d = 3; })();\
               (function() { var b = 1; try { f(b, d); } catch (e) { out.push(typeof e + ':' + e.name); } let d = 3; })();\
               (function() { var g = f; try { g(d); } catch (e) { out.push(typeof e + ':' + e.name); } let d = 3; })();\
               (function() { var g = f, b = 1; try { g(b, d); } catch (e) { out.push(typeof e + ':' + e.name); } let d = 3; })();\
               return out.join('|');\
             }\
             run();"
        ),
        Ok(Value::string(
            "object:ReferenceError|object:ReferenceError|object:ReferenceError|object:ReferenceError|object:ReferenceError|object:ReferenceError"
                .into()
        ))
    );
}

#[test]
#[should_panic(expected = "non-materialization op")]
fn verify_reg_code_rejects_intervening_write_inside_assign_dst_window() {
    use crate::bytecode::reg_code::{
        FLAG_BIN_ASSIGN_DST, FLAG_BIN_LHS_LOCAL, FLAG_BIN_RHS_LOCAL, encode_binary_op,
    };
    let locals = vec![test_local("x"), test_local("y")];
    let tables = single_op::SideTables::default();
    let insts = vec![
        // Illegal write to local 0 inside the ASSIGN_DST emission window [0..1].
        RegInst::op_ab(RegOp::AssignLocal, 0, 2),
        RegInst::full(
            RegOp::Binary,
            encode_binary_op(BinaryOp::Add)
                | FLAG_BIN_LHS_LOCAL
                | FLAG_BIN_RHS_LOCAL
                | FLAG_BIN_ASSIGN_DST,
            0,
            0,
            1,
            0,
        ),
    ];
    verify_reg_code(
        &insts,
        &locals,
        2,
        3,
        0,
        &[Some(0)],
        &[0, 2],
        &tables,
        std::slice::from_ref(&(0..3)),
    );
}

#[test]
#[should_panic(expected = "sloppy-global-fallback")]
fn verify_reg_code_rejects_assign_dst_on_sloppy_global_local() {
    use crate::bytecode::reg_code::{
        FLAG_BIN_ASSIGN_DST, FLAG_BIN_LHS_LOCAL, FLAG_BIN_RHS_LOCAL, encode_binary_op,
    };
    let mut sloppy = test_local("x");
    sloppy.sloppy_global_fallback = true;
    let locals = vec![sloppy, test_local("y")];
    let tables = single_op::SideTables::default();
    let insts = vec![RegInst::full(
        RegOp::Binary,
        encode_binary_op(BinaryOp::Add)
            | FLAG_BIN_LHS_LOCAL
            | FLAG_BIN_RHS_LOCAL
            | FLAG_BIN_ASSIGN_DST,
        0,
        0,
        1,
        0,
    )];
    verify_reg_code(
        &insts,
        &locals,
        2,
        3,
        0,
        &[Some(0)],
        &[0, 1],
        &tables,
        std::slice::from_ref(&(0..3)),
    );
}

#[test]
#[should_panic(expected = "aliases local slot")]
fn verify_reg_code_rejects_temp_dst_aliasing_local_slot() {
    use crate::bytecode::reg_code::encode_binary_op;
    let locals = vec![test_local("x")];
    let tables = single_op::SideTables::default();
    let insts = vec![RegInst::full(
        RegOp::Binary,
        encode_binary_op(BinaryOp::Add),
        0, // temp dst < num_locals (1) without FLAG_BIN_ASSIGN_DST
        1,
        1,
        0,
    )];
    verify_reg_code(
        &insts,
        &locals,
        1,
        2,
        0,
        &[Some(0)],
        &[0, 1],
        &tables,
        std::slice::from_ref(&(0..2)),
    );
}

#[test]
#[should_panic(expected = "missing from written_ranges")]
fn verify_reg_code_rejects_missing_written_range_coverage() {
    use crate::bytecode::reg_code::encode_binary_op;
    let locals = vec![test_local("x")];
    let tables = single_op::SideTables::default();
    let insts = vec![RegInst::full(
        RegOp::Binary,
        encode_binary_op(BinaryOp::Add),
        1,
        1,
        1,
        0,
    )];
    verify_reg_code(
        &insts,
        &locals,
        1,
        2,
        0,
        &[Some(0)],
        &[0, 1],
        &tables,
        std::slice::from_ref(&(0..1)), // missing reg 1
    );
}

#[test]
fn late_op_selection_emits_all_seven_specialized_ops_and_preserves_semantics() {
    let script = qjs_parser::parse_script(
        "function ops(a, b, s) {\
            let sum = a + b;\
            let diff = a - b;\
            let prod = a * b;\
            let plus1 = a + 1;\
            let isZero = (a === 0);\
            let isStr = (s === 'hello');\
            let out = 0;\
            if (a < b) { out = sum + diff + prod + plus1; }\
            if (s === 'hello') { out += 100; }\
            return [out, isZero, isStr].join(':');\
        }",
    )
    .unwrap();
    let compiled = crate::bytecode::compile_script(&script).unwrap();
    let insts = &compiled.reg_code.functions[0].bytecode.reg_code.insts;
    for expected in [
        RegOp::Add,
        RegOp::Sub,
        RegOp::Mul,
        RegOp::AddConst,
        RegOp::StrictEqConst,
        RegOp::CmpLtJumpFalse,
        RegOp::CmpConstStrictEqJumpFalse,
    ] {
        assert!(
            insts.iter().any(|i| i.op == expected),
            "expected specialized op {expected:?} in lowered instructions: {insts:#?}"
        );
    }

    let result = crate::eval(
        "function check(a, b, s) {\
            let r1 = (a === 0);\
            let r2 = (s === 'ab');\
            let branch = (s === 'ab') ? 'hit' : 'miss';\
            let lt = (a < b) ? 'lt' : 'ge';\
            return [a + b, a - b, a * b, a + 1, r1, r2, branch, lt].join('|');\
        }\
        let dynStr = 'a' + 'b';\
        let symErr = false;\
        try { Symbol('x') + 1; } catch (e) { symErr = e instanceof TypeError; }\
        let biEq = (1n === 1);\
        let nanEq = (NaN === NaN);\
        let zeroEq = (-0 === 0);\
        let assignThrow = (() => {\
            let x = 7;\
            let bad = { valueOf() { throw new Error('boom'); } };\
            try { x = bad + 1; } catch (e) { return x; }\
            return -1;\
        })();\
        [check(2, 5, dynStr), check(-0, 0, 'xy'), check(NaN, 1, 'ab'), symErr, biEq, nanEq, zeroEq, assignThrow].join(' ; ');",
    )
    .expect("specialized ops semantics script evaluates");
    assert_eq!(
        result,
        Value::string_from_utf8(
            "7|-3|10|3|false|true|hit|lt ; 0|0|0|1|true|false|miss|ge ; NaN|NaN|NaN|NaN|false|true|hit|ge ; true ; false ; false ; true ; 7"
        )
    );
}

#[test]
#[should_panic(expected = "mismatched op_code")]
fn verify_reg_code_rejects_mismatched_specialized_op_code() {
    use crate::bytecode::reg_code::encode_binary_op;
    let locals = vec![test_local("x")];
    let tables = single_op::SideTables::default();
    let insts = vec![RegInst::full(
        RegOp::Add,
        encode_binary_op(BinaryOp::Sub), // wrong op_code for RegOp::Add
        1,
        1,
        1,
        0,
    )];
    verify_reg_code(
        &insts,
        &locals,
        1,
        2,
        0,
        &[Some(0)],
        &[0, 1],
        &tables,
        std::slice::from_ref(&(0..2)),
    );
}

#[test]
#[should_panic(expected = "sloppy-global-fallback")]
fn verify_reg_code_rejects_assign_dst_on_specialized_add_sloppy_local() {
    use crate::bytecode::reg_code::{
        FLAG_BIN_ASSIGN_DST, FLAG_BIN_LHS_LOCAL, FLAG_BIN_RHS_LOCAL, encode_binary_op,
    };
    let mut sloppy = test_local("x");
    sloppy.sloppy_global_fallback = true;
    let locals = vec![sloppy, test_local("y")];
    let tables = single_op::SideTables::default();
    let insts = vec![RegInst::full(
        RegOp::Add,
        encode_binary_op(BinaryOp::Add)
            | FLAG_BIN_LHS_LOCAL
            | FLAG_BIN_RHS_LOCAL
            | FLAG_BIN_ASSIGN_DST,
        0,
        0,
        1,
        0,
    )];
    verify_reg_code(
        &insts,
        &locals,
        2,
        3,
        0,
        &[Some(0)],
        &[0, 1],
        &tables,
        std::slice::from_ref(&(0..3)),
    );
}

#[test]
fn static_local_stamping_breaks_repeating_op_pair_branch_symmetry() {
    use crate::bytecode::reg_code::{
        FLAG_GET_NAMED_STATIC, FLAG_GET_PROP_STATIC, FLAG_SET_NAMED_STATIC, FLAG_SPEC_BIN_STATIC,
        FLAG_SPEC_CMP_STATIC,
    };

    let src = "
        function heteroSum(o, i) {
            return i + o.a + o.b + o.c;
        }
        function propAcc(o) {
            var s = 0;
            s += o.a;
            s += o.b;
            s += o.c;
            return s;
        }
        function dynPropAcc(o, k1, k2, k3) {
            var s = 0;
            s += o[k1];
            s += o[k2];
            s += o[k3];
            return s;
        }
        function copyNamed(dst, src) {
            dst.a = src.a;
            dst.b = src.b;
            dst.c = src.c;
            return dst.a + dst.b + dst.c;
        }
        function cmpChain(o) {
            if (o.a === 1) if (o.b === 2) if (o.c === 3) return 30;
            return 0;
        }
        function twoPairShort(o) {
            var s = 0;
            s += o.a;
            s += o.b;
            return s;
        }
        [
            heteroSum({ a: 1, b: 2, c: 3 }, 4),
            propAcc({ a: 1, b: 2, c: 3 }),
            dynPropAcc({ a: 1, b: 2, c: 3 }, 'a', 'b', 'c'),
            copyNamed({}, { a: 2, b: 3, c: 4 }),
            cmpChain({ a: 1, b: 2, c: 3 }),
            twoPairShort({ a: 5, b: 6 }),
        ].join(',');
    ";
    let script = qjs_parser::parse_script(src).expect("script should parse");
    let top = crate::bytecode::compiler::compile_script(&script).expect("script should compile");
    let fn_insts = |name: &str| -> &[RegInst] {
        &top.reg_code
            .functions
            .iter()
            .find(|f| f.name.as_ref().is_some_and(|n| n.eq_str(name)))
            .unwrap_or_else(|| panic!("missing function {name}"))
            .bytecode
            .reg_code
            .insts
    };

    // 1. heteroSum: (GetPropNamed, Add) x 3 -> middle Add (0 local checks) unstamped.
    let hetero_adds: Vec<bool> = fn_insts("heteroSum")
        .iter()
        .filter(|i| i.op == RegOp::Add)
        .map(|i| (i.flags & FLAG_SPEC_BIN_STATIC) != 0)
        .collect();
    assert_eq!(hetero_adds, vec![true, false, true]);

    // 2. propAcc: (GetPropNamed, Add) x 3 -> middle GetPropNamed (1 < 2 local checks) unstamped.
    let prop_gets: Vec<bool> = fn_insts("propAcc")
        .iter()
        .filter(|i| i.op == RegOp::GetPropNamed)
        .map(|i| (i.flags & FLAG_GET_NAMED_STATIC) != 0)
        .collect();
    assert_eq!(prop_gets, vec![true, false, true]);

    // 3. dynPropAcc: (GetProp, Add) x 3 -> alternating pair differs in static flag.
    let dyn_pairs: Vec<(bool, bool)> = fn_insts("dynPropAcc")
        .windows(2)
        .filter(|w| w[0].op == RegOp::GetProp && w[1].op == RegOp::Add)
        .map(|w| {
            (
                (w[0].flags & FLAG_GET_PROP_STATIC) != 0,
                (w[1].flags & FLAG_SPEC_BIN_STATIC) != 0,
            )
        })
        .collect();
    assert_eq!(dyn_pairs.len(), 3);
    assert_ne!(dyn_pairs[0], dyn_pairs[1]);
    assert_eq!(dyn_pairs[0], dyn_pairs[2]);

    // 4. copyNamed: (GetPropNamed, SetPropNamed) x 3 -> middle pair differs.
    let copy_pairs: Vec<(bool, bool)> = fn_insts("copyNamed")
        .windows(2)
        .filter(|w| w[0].op == RegOp::GetPropNamed && w[1].op == RegOp::SetPropNamed)
        .map(|w| {
            (
                (w[0].flags & FLAG_GET_NAMED_STATIC) != 0,
                (w[1].flags & FLAG_SET_NAMED_STATIC) != 0,
            )
        })
        .collect();
    assert_eq!(copy_pairs.len(), 3);
    assert_ne!(copy_pairs[0], copy_pairs[1]);
    assert_eq!(copy_pairs[0], copy_pairs[2]);

    // 5. cmpChain: (GetPropNamed, CmpConstStrictEqJumpFalse) x 3 contains a
    // conditional jump in every pair, so occurrences already diverge and MUST
    // stay fully stamped under the S16.0 repair rule.
    let cmp_pairs: Vec<(bool, bool)> = fn_insts("cmpChain")
        .windows(2)
        .filter(|w| w[0].op == RegOp::GetPropNamed && w[1].op == RegOp::CmpConstStrictEqJumpFalse)
        .map(|w| {
            (
                (w[0].flags & FLAG_GET_NAMED_STATIC) != 0,
                (w[1].flags & FLAG_SPEC_CMP_STATIC) != 0,
            )
        })
        .collect();
    assert_eq!(
        cmp_pairs.len(),
        3,
        "cmpChain must lower to 3 (GetPropNamed, CmpConstStrictEqJumpFalse) pairs: {:?}",
        fn_insts("cmpChain")
    );
    assert_eq!(cmp_pairs, vec![(true, true), (true, true), (true, true)]);

    // 6. twoPairShort: only 2 pairs -> stays fully stamped.
    let short_gets: Vec<bool> = fn_insts("twoPairShort")
        .iter()
        .filter(|i| i.op == RegOp::GetPropNamed)
        .map(|i| (i.flags & FLAG_GET_NAMED_STATIC) != 0)
        .collect();
    assert_eq!(short_gets, vec![true, true]);

    // Runtime execution & load-time verification parity.
    let rt = crate::Runtime::new();
    assert_eq!(
        rt.main_realm().eval(src),
        Ok(Value::string("10,6,6,9,30,11".into()))
    );
}

#[test]
fn op_spec_jump_target_imm_matches_legacy_ten_op_set() {
    use crate::bytecode::vm::unchecked::{ALL_REG_OPS, op_has_jump_target_imm};

    assert_eq!(ALL_REG_OPS.len(), (RegOp::Unreachable as usize) + 1);
    let mut matched = 0usize;
    for &op in ALL_REG_OPS {
        let legacy = matches!(
            op,
            RegOp::Jump
                | RegOp::AbruptJump
                | RegOp::JumpIfFalse
                | RegOp::JumpIfTrue
                | RegOp::JumpIfNotNullish
                | RegOp::CompareJumpFalse
                | RegOp::CmpLtJumpFalse
                | RegOp::CompareConstJumpFalse
                | RegOp::CmpConstStrictEqJumpFalse
                | RegOp::CompareGlobalConstJumpFalse
        );
        let derived = op_has_jump_target_imm(op);
        assert_eq!(
            derived, legacy,
            "op_has_jump_target_imm({op:?}) = {derived}, expected legacy {legacy}"
        );
        if derived {
            matched += 1;
        }
    }
    assert_eq!(matched, 10);
}

#[test]
fn branch_diversity_preserves_full_stamping_for_negative_cases() {
    use super::branch_diversity::preserve_repeating_pair_branch_diversity;
    use crate::bytecode::reg_code::{
        FLAG_BIN_ASSIGN_DST, FLAG_BIN_LHS_LOCAL, FLAG_GET_NAMED_STATIC, FLAG_SPEC_BIN_STATIC,
        NO_REG, TryHandlerDef,
    };

    let make_stamped_three_pairs = || -> Vec<RegInst> {
        let mut insts = Vec::new();
        for site in 0..3u32 {
            insts.push(RegInst::full(
                RegOp::GetPropNamed,
                FLAG_GET_NAMED_STATIC,
                2,
                NO_REG,
                0,
                site,
            ));
            insts.push(RegInst::full(
                RegOp::Add,
                FLAG_SPEC_BIN_STATIC | FLAG_BIN_LHS_LOCAL | FLAG_BIN_ASSIGN_DST,
                1,
                1,
                2,
                0,
            ));
        }
        insts
    };

    // Sanity check: unmodified 3-pair run IS diversified (middle GetPropNamed unstamped).
    let mut baseline = make_stamped_three_pairs();
    preserve_repeating_pair_branch_diversity(&mut baseline, &[]);
    let baseline_gets: Vec<bool> = baseline
        .iter()
        .filter(|i| i.op == RegOp::GetPropNamed)
        .map(|i| (i.flags & FLAG_GET_NAMED_STATIC) != 0)
        .collect();
    assert_eq!(baseline_gets, vec![true, false, true]);

    // 1. Interior jump target (pointing at pc 3 inside the 3-pair run, prefixed by a Jump
    //    at pc 0 so the 3-pair run starts at pc 1 and target 3 lands on pair 1's first op)
    //    must break the run and keep every instruction fully stamped.
    let mut with_jump = Vec::with_capacity(7);
    with_jump.push(RegInst::full(RegOp::JumpIfFalse, 0, 0, 0, 0, 3));
    with_jump.extend(make_stamped_three_pairs());
    preserve_repeating_pair_branch_diversity(&mut with_jump, &[]);
    assert!(
        with_jump
            .iter()
            .filter(|i| i.op == RegOp::GetPropNamed)
            .all(|i| (i.flags & FLAG_GET_NAMED_STATIC) != 0),
        "run crossing an interior jump target must stay fully stamped"
    );
    assert!(
        with_jump
            .iter()
            .filter(|i| i.op == RegOp::Add)
            .all(|i| (i.flags & FLAG_SPEC_BIN_STATIC) != 0),
        "run crossing an interior jump target must keep all Add static flags"
    );

    // 2a. Interior try-handler catch target inside the run keeps every op fully stamped.
    let mut with_catch = make_stamped_three_pairs();
    let catch_handler = [TryHandlerDef {
        end: 2,
        catch: Some(2),
        finally: None,
        start: 0,
        base_reg: 0,
    }];
    preserve_repeating_pair_branch_diversity(&mut with_catch, &catch_handler);
    assert!(
        with_catch
            .iter()
            .filter(|i| i.op == RegOp::GetPropNamed)
            .all(|i| (i.flags & FLAG_GET_NAMED_STATIC) != 0),
        "run containing a catch pc must stay fully stamped"
    );
    assert!(
        with_catch
            .iter()
            .filter(|i| i.op == RegOp::Add)
            .all(|i| (i.flags & FLAG_SPEC_BIN_STATIC) != 0),
    );

    // 2b. Interior try-handler finally target inside the run keeps every op fully stamped.
    let mut with_finally = make_stamped_three_pairs();
    let finally_handler = [TryHandlerDef {
        end: 3,
        catch: None,
        finally: Some(crate::bytecode::ir::Finalizer {
            target: 3,
            completion: crate::bytecode::ir::CompletionSlots(0),
        }),
        start: 0,
        base_reg: 0,
    }];
    preserve_repeating_pair_branch_diversity(&mut with_finally, &finally_handler);
    assert!(
        with_finally
            .iter()
            .filter(|i| i.op == RegOp::GetPropNamed)
            .all(|i| (i.flags & FLAG_GET_NAMED_STATIC) != 0),
        "run containing a finally pc must stay fully stamped"
    );
    assert!(
        with_finally
            .iter()
            .filter(|i| i.op == RegOp::Add)
            .all(|i| (i.flags & FLAG_SPEC_BIN_STATIC) != 0),
    );

    // 3. `allow_static_locals == false` (e.g. function containing direct `eval`):
    //    no FLAG_*_STATIC bit is stamped and branch_diversity is a no-op.
    let eval_src = "
        function withDirectEval(o) {
            var s = 0;
            if (false) eval('');
            s += o.a;
            s += o.b;
            s += o.c;
            return s;
        }
        function periodOneGets(o) {
            var x = o.a;
            var y = o.b;
            var z = o.c;
            return x + y + z;
        }
        [withDirectEval({ a: 1, b: 2, c: 3 }), periodOneGets({ a: 4, b: 5, c: 6 })].join(',');
    ";
    let script = qjs_parser::parse_script(eval_src).expect("script should parse");
    let top = crate::bytecode::compiler::compile_script(&script).expect("script should compile");
    let fn_bc = |name: &str| {
        &top.reg_code
            .functions
            .iter()
            .find(|f| f.name.as_ref().is_some_and(|n| n.eq_str(name)))
            .unwrap_or_else(|| panic!("missing function {name}"))
            .bytecode
    };

    let eval_fn = fn_bc("withDirectEval");
    let eval_insts = &eval_fn.reg_code.insts;
    let eval_gets: Vec<_> = eval_insts
        .iter()
        .filter(|i| i.op == RegOp::GetPropNamed)
        .collect();
    assert_eq!(eval_gets.len(), 3);
    assert!(
        eval_gets
            .iter()
            .all(|i| (i.flags & FLAG_GET_NAMED_STATIC) == 0),
        "allow_static_locals == false must leave all GetPropNamed unstamped"
    );
    assert!(
        eval_insts
            .iter()
            .filter(|i| i.op == RegOp::Add)
            .all(|i| (i.flags & FLAG_SPEC_BIN_STATIC) == 0),
        "allow_static_locals == false must leave all Add unstamped"
    );
    let mut after_pass = eval_insts.to_vec();
    preserve_repeating_pair_branch_diversity(&mut after_pass, eval_fn.reg_code.try_handlers());
    assert_eq!(
        after_pass.as_slice(),
        eval_insts.as_ref(),
        "branch_diversity must be a no-op when allow_static_locals == false"
    );

    // 4. Period-1 run (`op_a == op_b`): 3 consecutive GetPropNamed ops currently stay
    //    fully stamped (pins the current `op_a == op_b` exclusion; deferred to Stage 17).
    let p1_insts = &fn_bc("periodOneGets").reg_code.insts;
    let consecutive_gets = p1_insts
        .windows(3)
        .find(|w| {
            w[0].op == RegOp::GetPropNamed
                && w[1].op == RegOp::GetPropNamed
                && w[2].op == RegOp::GetPropNamed
        })
        .unwrap_or_else(|| {
            panic!("periodOneGets must lower to 3 consecutive GetPropNamed ops: {p1_insts:?}")
        });
    assert_eq!(
        [
            (consecutive_gets[0].flags & FLAG_GET_NAMED_STATIC) != 0,
            (consecutive_gets[1].flags & FLAG_GET_NAMED_STATIC) != 0,
            (consecutive_gets[2].flags & FLAG_GET_NAMED_STATIC) != 0,
        ],
        [true, true, true],
        "period-1 GetPropNamed run must stay fully stamped under Stage 16's op_a != op_b rule"
    );

    let rt = crate::Runtime::new();
    assert_eq!(
        rt.main_realm().eval(eval_src),
        Ok(Value::string("6,15".into()))
    );

    // 5. Mixed executed-path shapes: GetPropNamed differing in receiver kind
    //    (Local vs Obj) or SetPropNamed differing in value locality already
    //    follow distinct paths and must stay fully stamped.
    let mut mixed_recv = make_stamped_three_pairs();
    mixed_recv[2].b = 3; // pair 1 GetPropNamed uses Obj temp receiver instead of Local (NO_REG)
    preserve_repeating_pair_branch_diversity(&mut mixed_recv, &[]);
    assert!(
        mixed_recv
            .iter()
            .filter(|i| i.op == RegOp::GetPropNamed)
            .all(|i| (i.flags & FLAG_GET_NAMED_STATIC) != 0),
        "mixed Local/Obj GetPropNamed receiver kinds already diverge and must stay stamped"
    );
    assert!(
        mixed_recv
            .iter()
            .filter(|i| i.op == RegOp::Add)
            .all(|i| (i.flags & FLAG_SPEC_BIN_STATIC) != 0),
    );

    // 6. Generator suspension terminator (Yield) breaks an uninterrupted
    //    in-dispatch trajectory and keeps every GetPropNamed fully stamped.
    let mut yield_pairs = Vec::new();
    for site in 0..3u32 {
        yield_pairs.push(RegInst::full(
            RegOp::GetPropNamed,
            FLAG_GET_NAMED_STATIC,
            2,
            NO_REG,
            0,
            site,
        ));
        yield_pairs.push(RegInst::full(RegOp::Yield, 0, 2, 2, 0, 0));
    }
    preserve_repeating_pair_branch_diversity(&mut yield_pairs, &[]);
    assert!(
        yield_pairs
            .iter()
            .filter(|i| i.op == RegOp::GetPropNamed)
            .all(|i| (i.flags & FLAG_GET_NAMED_STATIC) != 0),
        "(GetPropNamed, Yield) x 3 exits dispatch on Yield and must stay fully stamped"
    );

    // 7. Honest cost model: withhold_cost never returns 0 for any stampable op
    //    (cold_if_fast base cost >= 1), and combined fast_read_opt_two_hot
    //    makes GetProp(obj+key local) cost 2 vs Add(lhs+assign local) cost 3.
    use super::branch_diversity::withhold_cost;
    use crate::bytecode::reg_code::{FLAG_GET_KEY_LOCAL, FLAG_GET_OBJ_LOCAL, FLAG_GET_PROP_STATIC};
    assert_eq!(
        withhold_cost(RegInst::full(RegOp::Add, FLAG_SPEC_BIN_STATIC, 1, 2, 3, 0)),
        1
    );
    assert_eq!(
        withhold_cost(RegInst::full(
            RegOp::GetProp,
            FLAG_GET_PROP_STATIC | FLAG_GET_OBJ_LOCAL | FLAG_GET_KEY_LOCAL,
            2,
            0,
            1,
            0
        )),
        2
    );
    assert_eq!(
        withhold_cost(RegInst::full(
            RegOp::Add,
            FLAG_SPEC_BIN_STATIC | FLAG_BIN_LHS_LOCAL | FLAG_BIN_ASSIGN_DST,
            1,
            1,
            2,
            0
        )),
        3
    );
}

#[test]
fn branch_diversity_exhaustive_signature_and_withhold_cost_match_static_stamping() {
    use super::branch_diversity::{executed_path_signature, withhold_cost};
    use super::static_locals::{StaticMark, static_mark_for_op};
    use crate::bytecode::reg_code::BIN_STATIC_IMM;
    use crate::bytecode::vm::unchecked::{
        ALL_REG_OPS, is_dispatch_terminator, op_has_jump_target_imm,
    };

    assert_eq!(ALL_REG_OPS.len(), (RegOp::Unreachable as usize) + 1);
    let mut priced_count = 0_usize;
    for &op in ALL_REG_OPS {
        let mark = static_mark_for_op(op);
        let in_pair_eligible =
            mark.is_some() && !is_dispatch_terminator(op) && !op_has_jump_target_imm(op);
        let unstamped = RegInst::full(op, 0, 0, 1, 2, 0);
        let stamped = match mark {
            Some(StaticMark::Flag(bit)) => RegInst::full(op, bit, 0, 1, 2, 0),
            Some(StaticMark::BinaryImm) => RegInst::full(op, 0, 0, 1, 2, BIN_STATIC_IMM),
            None => unstamped,
        };
        let cost_unstamped = withhold_cost(unstamped);
        let cost_stamped = withhold_cost(stamped);
        if in_pair_eligible {
            priced_count += 1;
            assert!(
                (1..=3).contains(&cost_unstamped) && (1..=3).contains(&cost_stamped),
                "eligible stampable {op:?} must have finite non-zero withhold_cost (got {cost_unstamped}, {cost_stamped})"
            );
        } else {
            assert_eq!(
                cost_unstamped,
                u8::MAX,
                "non-eligible {op:?} must price as u8::MAX"
            );
            assert_eq!(
                cost_stamped,
                u8::MAX,
                "non-eligible {op:?} must price as u8::MAX"
            );
        }

        // Bit 15 of `executed_path_signature` tracks static-stamp polarity for every RegOp.
        assert_eq!(
            executed_path_signature(unstamped) >> 15,
            0,
            "{op:?} unstamped must clear bit 15"
        );
        assert_eq!(
            executed_path_signature(stamped) >> 15,
            u16::from(mark.is_some()),
            "{op:?} stamped must set bit 15 iff static_mark_for_op.is_some()"
        );
    }
    assert_eq!(
        priced_count, 21,
        "expected exactly 21 non-jump/non-terminator stampable RegOps"
    );
}

#[test]
fn static_local_stamping_covers_binary_binary_const_compare_const_and_unary() {
    use super::branch_diversity::preserve_repeating_pair_branch_diversity;
    use crate::bytecode::reg_code::{
        BIN_STATIC_IMM, FLAG_BIN_ASSIGN_DST, FLAG_BIN_CONST_STATIC, FLAG_BIN_LHS_LOCAL,
        FLAG_BIN_RHS_LOCAL, FLAG_CMP_CONST_STATIC, FLAG_DST_ASSIGN_LOCAL, FLAG_GET_NAMED_STATIC,
        FLAG_UNARY_SRC_LOCAL, FLAG_UNARY_STATIC, NO_REG, encode_binary_op,
    };

    let src = "
        function calc(a, b) {
            var x = a | b;
            var y = x & 255;
            var z = ~y;
            if (z <= 0) {
                return z + y;
            }
            return x;
        }
        function slowEval(a, b) {
            var x = a | b;
            var y = x & 255;
            var z = ~y;
            if (false) eval('');
            if (z <= 0) return z + y;
            return x;
        }
        function slowConst(a) {
            const c = a | 1;
            try {
                c = c & 3;
                return -1;
            } catch (e) {
                return c;
            }
        }
        function slowTdz() {
            try {
                return ~u;
            } catch (e) {
                let u = 7;
                return (~u) + (u <= 10 ? 100 : 0);
            }
        }
        function slowWith(obj) {
            var a = 5;
            with (obj) {
                var b = a | 2;
                var c = b & 15;
                if (c <= 10) return ~c;
            }
            return 0;
        }
        [calc(10, 5), slowEval(10, 5), slowConst(4), slowTdz(), slowWith({ a: 8 })].join(',');
    ";
    let script = qjs_parser::parse_script(src).expect("script should parse");
    let top = crate::bytecode::compiler::compile_script(&script).expect("script should compile");
    let fn_insts = |name: &str| -> &[RegInst] {
        &top.reg_code
            .functions
            .iter()
            .find(|f| f.name.as_ref().is_some_and(|n| n.eq_str(name)))
            .unwrap_or_else(|| panic!("missing function {name}"))
            .bytecode
            .reg_code
            .insts
    };

    let calc_insts = fn_insts("calc");
    assert!(
        calc_insts
            .iter()
            .any(|i| i.op == RegOp::Binary && i.imm == BIN_STATIC_IMM),
        "expected Binary to be statically stamped with BIN_STATIC_IMM: {calc_insts:?}"
    );
    assert!(
        calc_insts
            .iter()
            .any(|i| i.op == RegOp::BinaryConst && (i.flags & FLAG_BIN_CONST_STATIC) != 0),
        "expected BinaryConst to be statically stamped: {calc_insts:?}"
    );
    assert!(
        calc_insts
            .iter()
            .any(|i| i.op == RegOp::CompareConstJumpFalse && (i.flags & FLAG_CMP_CONST_STATIC) != 0),
        "expected CompareConstJumpFalse to be statically stamped: {calc_insts:?}"
    );
    assert!(
        calc_insts
            .iter()
            .any(|i| i.op == RegOp::Unary && (i.flags & FLAG_UNARY_STATIC) != 0),
        "expected Unary to be statically stamped: {calc_insts:?}"
    );

    // Function with direct `eval` must NOT stamp any of the 4 ops.
    let eval_insts = fn_insts("slowEval");
    assert!(
        eval_insts
            .iter()
            .filter(|i| i.op == RegOp::Binary)
            .all(|i| i.imm == 0)
    );
    assert!(
        eval_insts
            .iter()
            .filter(|i| i.op == RegOp::BinaryConst)
            .all(|i| (i.flags & FLAG_BIN_CONST_STATIC) == 0)
    );
    assert!(
        eval_insts
            .iter()
            .filter(|i| i.op == RegOp::CompareConstJumpFalse)
            .all(|i| (i.flags & FLAG_CMP_CONST_STATIC) == 0)
    );
    assert!(
        eval_insts
            .iter()
            .filter(|i| i.op == RegOp::Unary)
            .all(|i| (i.flags & FLAG_UNARY_STATIC) == 0)
    );

    // Branch diversity clears `Binary.imm = 0` on repeating `(GetPropNamed, Binary)` pairs
    // when Binary has lower withhold cost (0 local checks vs 1 on GetPropNamed).
    let mut bin_pairs = Vec::new();
    for site in 0..3u32 {
        bin_pairs.push(RegInst::full(
            RegOp::GetPropNamed,
            FLAG_GET_NAMED_STATIC,
            2,
            NO_REG,
            0,
            site,
        ));
        bin_pairs.push(RegInst::full(
            RegOp::Binary,
            encode_binary_op(qjs_ast::BinaryOp::BitwiseOr),
            3,
            3,
            2,
            BIN_STATIC_IMM,
        ));
    }
    preserve_repeating_pair_branch_diversity(&mut bin_pairs, &[]);
    let bin_imms: Vec<u32> = bin_pairs
        .iter()
        .filter(|i| i.op == RegOp::Binary)
        .map(|i| i.imm)
        .collect();
    assert_eq!(bin_imms, vec![BIN_STATIC_IMM, 0, BIN_STATIC_IMM]);

    // Check `Unary` with local flags and `Binary` with local flags execute accurately.
    let _ = (
        FLAG_BIN_LHS_LOCAL,
        FLAG_BIN_RHS_LOCAL,
        FLAG_BIN_ASSIGN_DST,
        FLAG_UNARY_SRC_LOCAL,
        FLAG_DST_ASSIGN_LOCAL,
    );
    let rt = crate::Runtime::new();
    assert_eq!(
        rt.main_realm().eval(src),
        Ok(Value::string("-1,-1,5,92,-11".into()))
    );
}

#[test]
fn wave10_left_const_commutation_const_folding_and_fast_rem() {
    use crate::bytecode::reg_code::encode_binary_op;
    let compile_reg = |src: &str| {
        let program = qjs_parser::parse_script(src).expect("parse");
        crate::bytecode::compile_script(&program).expect("compile")
    };
    // 1. Left-const commutation lowers `3 & (0xe994 >> (b & 7) * 3)` using BinaryConst
    //    (with rhs `VirtualOp::Reg` aliased directly into `BinaryConst`) and commutes
    //    left-const comparisons into CompareConstJumpFalse / CompareGlobalConstJumpFalse.
    let fast3_src = r#"
        function fast3bitlookup(b) {
            let c, bi3b = 0xE994;
            c  = 3 & (bi3b >> ((b << 1) & 14));
            c += 3 & (bi3b >> ((b >> 2) & 14));
            c += 3 & (bi3b >> ((b >> 5) & 6));
            return c;
        }
        function cmpLeftConst(x) {
            let r = 0;
            if (10 < x) r += 1;
            if (10 <= x) r += 2;
            if (10 > x) r += 4;
            if (10 >= x) r += 8;
            if (0 === x) r += 16;
            if (0 !== x) r += 32;
            if (10 < gVal) r += 64;
            return r;
        }
        function addNotCommuted(s) { return 1 + s; }
    "#;
    let bc = compile_reg(fast3_src);
    let fast3_insts = &bc.reg_code.functions[0].bytecode.reg_code.insts;
    let bin_const_and_count = fast3_insts
        .iter()
        .filter(|i| {
            i.op == RegOp::BinaryConst
                && (i.flags & FLAG_BIN_OP_MASK) == encode_binary_op(qjs_ast::BinaryOp::BitwiseAnd)
        })
        .count();
    assert!(
        bin_const_and_count >= 6,
        "expected all 6 bitwise-and ops (3 inner + 3 left-const `3 & ...`) to lower to BinaryConst, got {bin_const_and_count}: {fast3_insts:?}"
    );
    let cmp_insts = &bc.reg_code.functions[1].bytecode.reg_code.insts;
    assert!(
        cmp_insts
            .iter()
            .any(|i| i.op == RegOp::CompareConstJumpFalse),
        "expected CompareConstJumpFalse for left-const comparisons: {cmp_insts:?}"
    );
    assert!(
        cmp_insts
            .iter()
            .any(|i| i.op == RegOp::CompareGlobalConstJumpFalse),
        "expected CompareGlobalConstJumpFalse for `10 < gVal`: {cmp_insts:?}"
    );
    let add_insts = &bc.reg_code.functions[2].bytecode.reg_code.insts;
    assert!(
        !add_insts
            .iter()
            .any(|i| matches!(i.op, RegOp::BinaryConst | RegOp::AddConst)),
        "1 + s must NOT be commuted into BinaryConst/AddConst: {add_insts:?}"
    );

    // 2. Recursive pure-literal constant folding collapses bitmask/unary trees into LoadConst.
    let fold_src = r#"
        function foldedMask(x) {
            return (x & (2 | 16 | 128 | 32 | 64)) === (2 | 16 | 128 | 32 | 64);
        }
        function foldedUnaries(x) {
            if (x === void 0) return !0;
            if (x === ~0) return !1;
            return -0;
        }
    "#;
    let fold_bc = compile_reg(fold_src);
    let mask_insts = &fold_bc.reg_code.functions[0].bytecode.reg_code.insts;
    assert!(
        !mask_insts.iter().any(|i| {
            i.op == RegOp::Binary
                && (i.flags & FLAG_BIN_OP_MASK) == encode_binary_op(qjs_ast::BinaryOp::BitwiseOr)
        }),
        "expected `2 | 16 | 128 | 32 | 64` to fold at compile time: {mask_insts:?}"
    );
    let unary_insts = &fold_bc.reg_code.functions[1].bytecode.reg_code.insts;
    assert!(
        !unary_insts.iter().any(|i| i.op == RegOp::Unary),
        "expected `void 0`, `!0`, `!1`, `~0`, `-0` to fold without RegOp::Unary: {unary_insts:?}"
    );

    // 3. Semantic edge cases for left-const commutation, constant folding, and fast_number_rem_f64.
    let eval_src = r#"
        function fast3bitlookup(b) {
            let c, bi3b = 0xE994;
            c  = 3 & (bi3b >> ((b << 1) & 14));
            c += 3 & (bi3b >> ((b >> 2) & 14));
            c += 3 & (bi3b >> ((b >> 5) & 6));
            return c;
        }
        let bitSum = 0;
        for (let b = 0; b < 256; b++) bitSum += fast3bitlookup(b);

        // Non-commutative Add + relational edge cases (Number, -0, NaN, BigInt, String, Symbol, valueOf)
        let addRes = (1 + "x") + ":" + ("x" + 1);
        let rel = [
            10 < 11, 10 < 10, 10 <= 10, 10 > 9, 10 >= 10,
            0 < -0, 0 <= -0, 0 > -0, 0 >= -0,
            10 < NaN, 10 <= NaN, 10 > NaN, 10 >= NaN,
            NaN < 10, NaN <= 10, NaN > 10, NaN >= 10,
            2 < "10", 10 < 11n, 10 >= 10n, NaN <= 1n,
        ].map(b => b ? "1" : "0").join("");

        let symErr = 0;
        try { if (1 < Symbol("s")) symErr = -1; } catch (e) { symErr += e.name === "TypeError" ? 1 : 0; }
        try { if (1 * Symbol("s")) symErr = -1; } catch (e) { symErr += e.name === "TypeError" ? 1 : 0; }
        try { let _ = 1 * 2n; } catch (e) { symErr += e.name === "TypeError" ? 1 : 0; }

        let log = "";
        let obj = { valueOf() { log += "v"; return 12; } };
        let voOk = (10 < obj) && (12 == obj) && (2 * obj === 24) && (3 & obj) === 0;
        // Heap temp rhs cleared cleanly when dst != lhs_reg
        let heapCmp = ("ab" === ("a" + "b")) && (null == ({ valueOf() { return 1; } })) === false;
        let dynEq = (10 < (obj.valueOf() + 1)) && ("xy" === ("x" + "y"));

        // Constant folding edge cases (including -0.0 preservation & non-folding of side effects)
        let side = 0;
        function bump() { side++; return 1; }
        let foldOk = ((2 | 16 | 128 | 32 | 64) === 242)
            && (void 0 === undefined)
            && (!0 === true)
            && (!1 === false)
            && (~0 === -1)
            && Object.is(-0, -0)
            && (1 / (-0) === -Infinity)
            && (void bump() === undefined)
            && (side === 1);

        // fast_number_rem_f64 edge cases (through a function parameter to prevent constant folding)
        function rem(a, b) { return a % b; }
        let remOk = Object.is(rem(-0, 3), -0)
            && Object.is(rem(0, 3), 0)
            && (rem(7, 3) === 1)
            && (rem(35, 32) === 3)
            && (rem(5, -4) === 1)
            && (rem(5, -2147483648) === 5)
            && Number.isNaN(rem(5, 0))
            && (rem(3000000000, 7) === 4)
            && (rem(-5, 3) === -2)
            && Object.is((-0) % 3, -0);

        [bitSum, addRes, rel, symErr, log, voOk, heapCmp, dynEq, foldOk, remOk].join("|");
    "#;
    let rt = crate::Runtime::new();
    assert_eq!(
        rt.main_realm().eval(eval_src),
        Ok(Value::string(
            "1024|1x:x1|101110101000000001110|3|vvvvv|true|true|true|true|true".into()
        ))
    );
}

#[test]
fn flattened_binary_chain_preserves_constant_prefix_folding() {
    use crate::bytecode::reg_code::encode_binary_op;
    let src = r#"
        function strPrefix(x) { return "a" + "b" + x; }
        function numPrefix(x) { return 2 * 3 * x; }
        function nestedPrefix(x) { return 1 + 2 + 3 + x; }
    "#;
    let program = qjs_parser::parse_script(src).expect("parse");
    let bc = crate::bytecode::compile_script(&program).expect("compile");

    let str_bc = &bc.reg_code.functions[0].bytecode;
    let str_fn = &str_bc.reg_code;
    assert!(
        str_bc.constants().contains(&Value::string("ab".into())),
        "expected folded \"ab\" constant in strPrefix, got {:?}",
        str_bc.constants()
    );
    assert!(
        !str_bc.constants().contains(&Value::string("a".into()))
            && !str_bc.constants().contains(&Value::string("b".into())),
        "expected \"a\" and \"b\" to be folded away, got {:?}",
        str_bc.constants()
    );
    let str_add_ops = str_fn
        .insts
        .iter()
        .filter(|i| {
            matches!(
                i.op,
                RegOp::Add | RegOp::AddConst | RegOp::Binary | RegOp::BinaryConst
            ) && (matches!(i.op, RegOp::Add | RegOp::AddConst)
                || (i.flags & FLAG_BIN_OP_MASK) == encode_binary_op(qjs_ast::BinaryOp::Add))
        })
        .count();
    assert_eq!(
        str_add_ops, 1,
        "expected a single runtime Add op in strPrefix, got {str_add_ops}: {:?}",
        str_fn.insts
    );

    let num_bc = &bc.reg_code.functions[1].bytecode;
    let num_fn = &num_bc.reg_code;
    assert!(
        num_bc.constants().contains(&Value::number(6.0)),
        "expected folded 6.0 constant in numPrefix, got {:?}",
        num_bc.constants()
    );
    let num_mul_ops = num_fn
        .insts
        .iter()
        .filter(|i| {
            matches!(i.op, RegOp::Mul | RegOp::Binary | RegOp::BinaryConst)
                && (i.op == RegOp::Mul
                    || (i.flags & FLAG_BIN_OP_MASK) == encode_binary_op(qjs_ast::BinaryOp::Mul))
        })
        .count();
    assert_eq!(
        num_mul_ops, 1,
        "expected a single runtime Mul op in numPrefix, got {num_mul_ops}: {:?}",
        num_fn.insts
    );

    let nested_bc = &bc.reg_code.functions[2].bytecode;
    assert!(
        nested_bc.constants().contains(&Value::number(6.0)),
        "expected folded 6.0 constant in nestedPrefix, got {:?}",
        nested_bc.constants()
    );
}
