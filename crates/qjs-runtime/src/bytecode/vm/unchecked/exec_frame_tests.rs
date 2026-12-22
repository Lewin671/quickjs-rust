//! Unit and Miri tests for [`super`] (`exec_frame`), verifying unified 64-byte
//! `ExecFrame` on `FrameStorage::frames`, Invariant B7 (`frames`/`registers`
//! capacity overflow + Phase-2 reallocation), cross-segment R0 returns,
//! `EXEC_ENTRY_FRAME` pop+re-push identity, exception unwind / `RangeError`,
//! `PROMOTED_GLOBALS`/`PROMOTED_RO_UPVALUES` demotion, and generator interleaving.

use super::super::SegmentTag;
use super::*;
use crate::bytecode::frame_bank::{FrameStorage, ROOT_FULL_ENV};
use crate::bytecode::reg_code::RegOp;
use crate::context::HostRoot;

fn minimal_root() -> HostRoot {
    let atoms = crate::property::atom::AtomDomain::new();
    let global = Value::object(crate::ObjectRef::new(
        std::collections::HashMap::new(),
        &atoms,
    ));
    let mut values = std::collections::HashMap::new();
    values.insert(crate::GLOBAL_THIS_BINDING.into(), global);
    values.insert("undefined".into(), Value::undefined());
    HostRoot::new(crate::context::new_realm_sharing_atoms(values, atoms))
}

fn eval_under_miri(
    src: &str,
    max_js_frames: usize,
) -> (Result<Value, crate::RuntimeError>, usize, usize) {
    let root = minimal_root();
    let program = qjs_parser::parse_script(src).expect("parse");
    let bc = crate::compile_script(&program).expect("compile");
    let (mut runtime, activation) = root.into_parts();
    runtime.stack_policy = std::rc::Rc::new(crate::stack_policy::StackPolicy::new(
        crate::RuntimeOptions {
            max_js_frames,
            #[cfg(miri)]
            native_stack_bytes: usize::MAX,
            ..crate::RuntimeOptions::default()
        },
    ));
    let mut vm = crate::bytecode::vm::Vm::new(&bc, &mut runtime, activation).expect("vm");
    let res = vm.run();
    let frames_cap = vm.runtime.active_storage.frames.capacity();
    let regs_len = vm.runtime.active_storage.registers.len();
    drop(vm);
    (res, frames_cap, regs_len)
}

#[test]
fn enter_fast_segment_depth0_and_active_access_under_miri() {
    let root = minimal_root();
    let program = qjs_parser::parse_script("1 + 2;").expect("parse");
    let bc = crate::compile_script(&program).expect("compile");
    let width = usize::from(bc.reg_code.num_registers).max(4);
    let mut storage = FrameStorage::default();
    storage
        .push(
            Value::undefined(),
            Value::undefined(),
            None,
            width,
            0,
            NO_REG,
            ROOT_FULL_ENV,
        )
        .expect("push root frame");
    let mut vm_active = ActiveFrameCache::default();

    struct Depth0Probe;
    impl<'r, 'c> FastSegmentRunner<'r, 'c> for Depth0Probe {
        type Output = (usize, SegmentTag, RegInst, usize);
        fn run<'s>(
            self,
            ctx: &ExecCtx<'c>,
            frame: ExecFrameRef<'s, 'c>,
            regs: RegWindow<'s, 'r>,
            active: ActiveRef<'s, 'c>,
            entry_pc: Pc<'s>,
        ) -> Self::Output {
            assert!(frame.is_root());
            assert_eq!(ctx.frame_index(frame), 0);
            // Depth 0 (`EXEC_ENTRY_FRAME`) must yield ActiveAccess::Unique and mutate vm_active cleanly.
            {
                let mut access = frame.active_access();
                assert!(access.get_mut().is_some());
                access.get_mut().unwrap().local_init_mask = 0x55;
            }
            assert_eq!(active.get().local_init_mask, 0x55);
            let code = frame.code_ref();
            let _tables = frame.tables();
            let _ = regs;
            (
                code.pc_index(entry_pc),
                SegmentTag::Miss,
                RegInst::new(RegOp::Return),
                0,
            )
        }
    }

    let stack_policy = crate::stack_policy::StackPolicy::new(crate::stack_policy::RuntimeOptions {
        max_js_frames: 64,
        ..crate::stack_policy::RuntimeOptions::default()
    });
    let outcome = enter_fast_segment(
        &mut storage,
        0,
        0,
        &mut vm_active,
        Some(&bc),
        Some(&root.activation),
        true,
        &stack_policy,
        true,
        0,
        Depth0Probe,
    );
    assert_eq!(outcome.pc, 0);
    assert_eq!(outcome.tag, SegmentTag::Miss);
    assert_eq!(outcome.end_idx, 0);
    assert!(outcome.still_entry);
    assert!(outcome.entry_survived);
    assert_eq!(vm_active.local_init_mask, 0x55);
    assert_eq!(storage.frames.len(), 1);
    assert_eq!(
        storage.frames[0].flags & crate::bytecode::frame_bank::EXEC_TRANSIENT_FLAGS,
        0,
        "transient Phase-1 flags must be cleared on exit"
    );
    storage.unwind();
}

#[test]
fn invariant_b7_repeated_frames_and_registers_overflow_reallocation_under_miri() {
    // Forces repeated `frames` capacity overflow (>32 -> >64 -> >96) AND
    // `registers` reallocation mid-recursion (wideCallee at multiple depths),
    // followed by cross-segment R0 returns after Phase-2 reallocation, self-overwrite,
    // all call trampolines, exception unwind, and RangeError overflow.
    let src = r#"
        function addGlobal(a, b) {
            return a + b;
        }
        function wideCallee(x) {
            var a0=x,a1=1,a2=2,a3=3,a4=4,a5=5,a6=6,a7=7,a8=8,a9=9,
                b0=0,b1=1,b2=2,b3=3,b4=4,b5=5,b6=6,b7=7,b8=8,b9=9,
                c0=0,c1=1,c2=2,c3=3,c4=4,c5=5,c6=6,c7=7,c8=8,c9=9,
                d0=0,d1=1,d2=2,d3=3,d4=4,d5=5,d6=6,d7=7,d8=8,d9=9;
            return a0 + a9 + b9 + c9 + d9;
        }
        function runAll() {
            // 1. CallLocal + f = f() self-overwrite.
            var f = function(v) { return { out: v + 5 }; };
            f = f(10);
            var r1 = f.out;

            // 2. CallGlobal + Call (extra args discarded).
            var s = 0;
            for (var i = 0; i < 4; i++) {
                s += addGlobal(i, 2);
            }
            var dyn = [addGlobal];
            var r2 = s + dyn[0](1, 2, 99, 100);

            // 3. CallResolved with sloppy and strict object receivers.
            var obj = {
                base: 7,
                inc: function(v) { return this.base + v; },
                strictInc: function(v) { "use strict"; return typeof this + ":" + (this.base + v); },
            };
            var r3 = obj.inc(3) + "|" + obj.strictInc(1);

            // 4. Deep recursion past 32 -> 64 -> 96 frames AND calling wideCallee
            //    to force multiple Phase-2 `frames` and `registers` reallocations.
            var wide = wideCallee;
            function rec(selfFn, wideFn, n) {
                if (n <= 0) return wideFn(4);
                return 1 + selfFn(selfFn, wideFn, n - 1);
            }
            var warmup = rec(rec, wide, 1);
            var first72 = rec(rec, wide, 72);
            var r4 = rec(rec, wide, 72) + (first72 - 112) + (warmup - 41);

            // 5. Nested chain throw + finally unwind.
            var fin = "";
            function boom(selfFn, n) {
                if (n <= 0) throw "nested";
                return selfFn(selfFn, n - 1);
            }
            try {
                try {
                    boom(boom, 5);
                } finally {
                    fin += "inner,";
                }
            } catch (e) {
                fin += e;
            }

            return r1 + ";" + r2 + ";" + r3 + ";" + r4 + ";" + fin;
        }
        runAll();
    "#;
    let (res, frames_cap, regs_len) = eval_under_miri(src, 256);
    assert_eq!(
        res.expect("eval"),
        Value::string_from_utf8("15;17;10|object:8;112;inner,nested")
    );
    assert!(
        frames_cap > 32,
        "expected storage.frames capacity to grow past 32 during depth-72 recursion, got {frames_cap}"
    );
    assert!(
        regs_len > 256,
        "expected storage.registers to grow past initial 256 headroom, got {regs_len}"
    );
}

#[test]
fn invariant_b7_cross_segment_r0_entry_pop_repush_and_dynamic_locals_under_miri() {
    // Tests:
    // 1. Cross-segment R0 returns after mid-chain `new` / property miss / reallocation
    // 2. Entry frame popped by R0 then a DIFFERENT callee pushed at the same `entry_idx`
    //    which itself exits Phase 1 (`EXEC_ENTRY_FRAME` identity!).
    // 3. Dynamic `let`/TDZ frames (`!static_active_base`) calling both static and
    //    dynamic callees across segment boundaries and throwing mid-chain.
    // 4. `DIRECT_MUTABLE_UPVALUES` zero-copy static active + deep recursion past 64.
    let src = r#"
        function Ctor(v) { this.v = v; }
        function leafA(x) { return x + 1; }
        function leafB(x) {
            // Forces a Phase-2 exit via `new` at the exact same stack slot as `leafA`!
            var o = new Ctor(x * 2);
            return o.v;
        }
        function callerPopRepush(x) {
            // Segment 1 pushes `midExit` -> `new` exits -> Segment 2 starts at `midExit`
            // -> `midExit` returns via R0 to `callerPopRepush` (popping entry_frame!)
            // -> `callerPopRepush` immediately calls `leafB` at the SAME frame index
            // -> `leafB` exits via `new`!
            var a = midExit(x);
            var b = leafB(a);
            return a + b;
        }
        function midExit(x) {
            var o = new Ctor(x + 3);
            return leafA(o.v);
        }

        function recLet(n) {
            let base = 1;
            if (n <= 0) return base;
            let prev = recLet(n - 1);
            return base + prev;
        }
        var topSum = 0;
        for (var i = 0; i < 4; i++) {
            topSum += recLet(i);
        }

        function testDynamicAndMutable() {
            let acc = 0;
            function mutRec(n) {
                let step = 1;
                acc += step;
                if (n <= 0) return acc;
                return mutRec(n - 1);
            }
            mutRec(1);
            mutRec(70);
            let rMut = mutRec(70);

            function matLet(n) {
                let before = n * 2;
                if (n <= 0) throw before;
                let after = matLet(n - 1);
                return before + after;
            }
            let rCaught = -1;
            try {
                matLet(5);
            } catch (e) {
                rCaught = e;
            }

            // Dynamic let frame calling static frame that exits on `new`, then returning via R0!
            function dynCaller(n) {
                let before = n + 10;
                let mid = n === 0 ? leafB(before) : dynCaller(n - 1);
                let after = before + mid;
                return after;
            }
            let rDyn = dynCaller(3);

            return rMut + "|" + rCaught + "|" + rDyn;
        }

        // Top-level hoisted function reassigned mid-loop (`realm_binding_slots` guard).
        function topStep(x) { return x + 1; }
        var topReassign = 0;
        for (var j = 0; j < 4; j++) {
            if (j === 2) topStep = function(x) { return x + 10; };
            topReassign += topStep(j);
        }

        callerPopRepush(5) + ";" + topSum + ";" + testDynamicAndMutable() + ";" + topReassign;
    "#;
    // midExit(5) = leafA(8) = 9; leafB(9) = 18; callerPopRepush(5) = 27.
    // dynCaller(0): before=10, mid=leafB(10)=20, after=30
    // dynCaller(1): before=11, mid=30, after=41
    // dynCaller(2): before=12, mid=41, after=53
    // dynCaller(3): before=13, mid=53, after=66
    let (res, frames_cap, _) = eval_under_miri(src, 256);
    assert_eq!(
        res.expect("eval"),
        Value::string_from_utf8("27;10;144|0|66;28")
    );
    assert!(frames_cap > 32);
}

#[test]
fn invariant_b7_recursion_limit_range_error_and_unwind_under_miri() {
    let src = r#"
        function inf(n) {
            var a = { k: n };
            return inf(n + 1) + a.k;
        }
        var caught = false;
        try {
            inf(0);
        } catch (e) {
            caught = true;
        }
        caught;
    "#;
    let (res, _, _) = eval_under_miri(src, 48);
    assert_eq!(res.expect("caught overflow"), Value::boolean(true));
}

#[test]
fn invariant_b7_promoted_globals_ro_upvalues_and_generators_under_miri() {
    // Exercises PROMOTED_GLOBALS, nested PROMOTED_RO_UPVALUES (both normal R0
    // return and mid-segment miss/demotion), and generator warm_fast_frame +
    // mid-generator nested call exit under Miri!
    let src = r#"
        function addOne(x) { return x + 1; }
        var gTotal = 0;
        for (var i = 0; i < 12; i++) {
            gTotal += addOne(i);
        }

        var gShared = 1;
        function bumpShared() { gShared += 2; }
        function roLoopClean(n) {
            var s = 0;
            for (var k = 0; k < n; k++) {
                s += gShared;
            }
            return s;
        }
        function roLoopWithMiss(n) {
            var s = 0;
            for (var k = 0; k < n; k++) {
                s += gShared;
                bumpShared();
            }
            return s;
        }
        function callRoNested() {
            // Calls both clean R0-returning RO-promoted loop and miss-demoting RO loop
            // from inside a Phase-1 segment.
            var a = roLoopClean(5);
            var b = roLoopWithMiss(4);
            var c = roLoopClean(3);
            return a + b + c;
        }
        var rRo = callRoNested();

        // Generator with warm_fast_frame + helper call + miss inside helper + promoted loop.
        function helper(x) { return x * 2; }
        function Ctor(v) { this.v = v; }
        function helperMiss(x) { return (new Ctor(x + 1)).v; }
        function* gen(n) {
            for (var k = 0; k < n; k++) {
                gShared += 1;
                var h = k === 2 ? helperMiss(k) : helper(k);
                yield h + gShared;
            }
            return gTotal + "|" + rRo;
        }
        gen(5);
    "#;
    // gTotal = sum(1..=12) = 78.
    // gShared starts 1:
    // roLoopClean(5) = 5*1 = 5
    // roLoopWithMiss(4): 1+3+5+7 = 16, gShared becomes 9
    // roLoopClean(3) = 3*9 = 27
    // rRo = 5 + 16 + 27 = 48
    // gen(5) starting from gShared = 9:
    // k=0: gShared=10, h=0, yield 10
    // k=1: gShared=11, h=2, yield 13
    // k=2: gShared=12, h=3, yield 15
    // k=3: gShared=13, h=6, yield 19
    // k=4: gShared=14, h=8, yield 22
    // return "78|48"
    let mut root = minimal_root();
    let program = qjs_parser::parse_script(src).expect("parse");
    let bc = crate::compile_script(&program).expect("compile");
    let gen_val = {
        root.runtime.stack_policy = std::rc::Rc::new(crate::stack_policy::StackPolicy::new(
            crate::RuntimeOptions {
                max_js_frames: 128,
                #[cfg(miri)]
                native_stack_bytes: usize::MAX,
                ..crate::RuntimeOptions::default()
            },
        ));
        let eval_activation = crate::context::ActivationContext::new(
            root.activation.creation_context_ref().clone(),
            crate::context::ExecutionMode::Script,
        );
        let mut vm =
            crate::bytecode::vm::Vm::new(&bc, &mut root.runtime, eval_activation).expect("vm");
        vm.run().expect("eval")
    };
    let crate::ValueOwned::Object(generator) = gen_val.into_owned() else {
        panic!("expected generator object");
    };
    let mut yielded = Vec::new();
    let mut ctx = root.context();
    let final_val = loop {
        match crate::bytecode::vm_generator::resume_generator(
            &generator,
            crate::bytecode::vm_generator::Resume::Next(Value::undefined()),
            &mut ctx,
        )
        .expect("resume generator")
        {
            crate::bytecode::vm_generator::GeneratorOutcome::Yield(v) => {
                yielded.push(v.as_number().expect("yield number"));
            }
            crate::bytecode::vm_generator::GeneratorOutcome::Return(v) => {
                break v;
            }
            _ => panic!("unexpected generator outcome"),
        }
    };
    assert_eq!(yielded, vec![10.0, 13.0, 15.0, 19.0, 22.0]);
    assert_eq!(final_val, Value::string_from_utf8("78|48"));
}

#[test]
fn invariant_b7_construct_owner_and_cold_caller_r0_under_miri() {
    // Exercises cross-segment R0 returns across:
    // - `CONSTRUCT` callees returning primitive (`this` fallback) vs object override,
    // - `HAS_OWNER | CLEAN_SIMPLE` callees and callers (`OwnerChunk` clear + `EntryColdEnv`),
    // - `HAS_AUX | HAS_OWNER` capturing callers (nested closure + re-push after R0),
    // - top-level script `HAS_GLOBAL_ROOT` caller receiving R0 returns,
    // - borrowed-callee `READONLY_UPVALUES` / `DIRECT_MUTABLE_UPVALUES` `CallLocal`.
    let src = r#"
        var gAcc = 0;
        function PrimCtor(a) {
            this.a = a;
            return 42;
        }
        function ObjCtor(a) {
            this.a = a;
            return { a: a * 10 };
        }
        function leafRo(x) {
            return x + gAcc;
        }
        function leafMut(x) {
            gAcc += x;
            return gAcc;
        }
        function ownerFrame(n) {
            // Forces `HAS_OWNER` via closure/object miss inside a `CLEAN_SIMPLE` frame,
            // then calls both `CONSTRUCT` and borrowed-callee upvalue helpers.
            var p = new PrimCtor(n);
            var o = new ObjCtor(n);
            var r1 = leafMut(p.a);
            var r2 = leafRo(o.a);
            return r1 + r2;
        }
        function capturingColdCaller(base) {
            var captured = base;
            function readCaptured() { return captured; }
            var total = 0;
            for (var i = 1; i <= 4; i++) {
                var inner = ownerFrame(i);
                captured += inner;
                total += readCaptured();
                // Also re-push a `CLEAN_SIMPLE` callee directly from `HAS_AUX | HAS_OWNER`
                // after an R0 return re-attached `EntryColdEnv`.
                total += leafRo(i);
            }
            return total;
        }
        var topA = ownerFrame(2);
        var topB = capturingColdCaller(3);
        var topC = (new PrimCtor(5)).a + (new ObjCtor(5)).a;
        topA + "|" + topB + "|" + topC;
    "#;
    // topA: gAcc 0->2, r1=2, r2=20+2=22, topA=24.
    // capturingColdCaller(3):
    //   i=1: gAcc 2->3, inner=3+(10+3)=16, captured=19, readCaptured=19, leafRo(1)=4 -> total=23
    //   i=2: gAcc 3->5, inner=5+(20+5)=30, captured=49, readCaptured=49, leafRo(2)=7 -> total=79
    //   i=3: gAcc 5->8, inner=8+(30+8)=46, captured=95, readCaptured=95, leafRo(3)=11 -> total=185
    //   i=4: gAcc 8->12, inner=12+(40+12)=64, captured=159, readCaptured=159, leafRo(4)=16 -> total=360
    // topC: 5 + 50 = 55.
    let (res, _, _) = eval_under_miri(src, 128);
    assert_eq!(
        res.expect("eval succeeds"),
        Value::string_from_utf8("24|360|55")
    );
}

#[test]
fn sloppy_global_fallback_never_uses_static_active_across_nested_calls() {
    // A sloppy function assigning to an undeclared identifier has a
    // `sloppy_global_fallback` slot whose `local_init_mask` bit starts at 0
    // and flips to 1 at runtime. It must NOT be marked `EXEC_STATIC_ACTIVE`
    // (which would wipe the bit when reloading `&tpl.clean_active` after nested
    // in-dispatch calls, and would trip the `EXEC_STATIC_ACTIVE == 0` debug assert).
    let src = r#"
        function bump(x) { return x + 1; }
        function sloppyWriter(seed) {
            undeclaredAcc = seed;
            var a = bump(undeclaredAcc);
            undeclaredAcc = a + bump(undeclaredAcc);
            var b = undeclaredAcc;
            delete undeclaredAcc;
            undeclaredAcc = b + 10;
            return bump(undeclaredAcc);
        }
        var r1 = sloppyWriter(5);
        var r2 = sloppyWriter(r1);
        r1 + "|" + r2 + "|" + undeclaredAcc;
    "#;
    // r1: undeclaredAcc=5 -> a=6 -> undeclaredAcc=6+6=12 -> b=12 -> delete -> undeclaredAcc=22 -> r1=23
    // r2: undeclaredAcc=23 -> a=24 -> undeclaredAcc=24+24=48 -> b=48 -> delete -> undeclaredAcc=58 -> r2=59
    let (res, _, _) = eval_under_miri(src, 128);
    assert_eq!(
        res.expect("sloppy fallback succeeds"),
        Value::string_from_utf8("23|59|58")
    );

    // Also assert directly on the compiled DirectLeafTemplate (if present) that
    // `static_active_base` is `false` for `sloppy_global_fallback` functions.
    let program = qjs_parser::parse_script("function f(x) { g = x; return g; }").unwrap();
    let bc = crate::bytecode::compile_script(&program).unwrap();
    let fn_bc = &bc.reg_code.functions[0].bytecode;
    if let Some(tpl) = fn_bc.frame_template() {
        assert!(tpl.has_flag(crate::bytecode::ir::TPL_HAS_SLOPPY_GLOBAL_FALLBACK));
        assert!(
            !tpl.static_active_base(),
            "sloppy_global_fallback function must not set static_active_base"
        );
    }
}

#[test]
fn stage_b2_in_dispatch_new_and_const_class_fields_under_miri() {
    let src = r#"
        function Point(x, y) {
            this.x = x;
            this.y = y;
        }
        function PrimRet(v) {
            this.v = v;
            return 999;
        }
        function ObjRet(v) {
            this.ignored = v;
            return { ok: v * 3 };
        }
        function ThrowCtor(n) {
            this.n = n;
            if (n === 0) throw "boom-ctor";
            return new ThrowCtor(n - 1);
        }
        function CtorWithArgs(a) {
            this.sum = a + arguments.length;
        }
        function CtorWithClosure(base) {
            let acc = base;
            this.inc = function(d) { acc += d; return acc; };
        }
        function run() {
            let sum = 0;
            for (let i = 0; i < 12; i++) {
                const p = new Point(i, i + 1);
                const pr = new PrimRet(i);
                const or = new ObjRet(i);
                sum += p.x + p.y + pr.v + or.ok;
            }
            let caught = "";
            try {
                new ThrowCtor(5);
            } catch (e) {
                caught = e;
            }
            const ca = new CtorWithArgs(10, 20, 30);
            const cc = new CtorWithClosure(5);
            return sum + "|" + caught + "|" + ca.sum + "|" + cc.inc(3) + "|" + cc.inc(4);
        }
        run();
    "#;
    // sum: for i=0..12: i + (i+1) + i + 3*i = 6*i + 1 -> 6*(66) + 12 = 408
    let (res, _, _) = eval_under_miri(src, 128);
    assert_eq!(
        res.expect("in-dispatch new succeeds"),
        Value::string_from_utf8("408|boom-ctor|13|8|12")
    );
}

#[test]
fn stage_b2_inline_cells_capturing_closures_and_overflow_under_miri() {
    // Exercises `HAS_INLINE_CELLS` across:
    // - Scope-0 captured param, var, let, const, and `ParentUpvalue` forwarding,
    // - `storage.cells` overflow & reallocation past `MIN_CELL_HEADROOM = 64` (depth > 40 with 2 cells/frame),
    // - TDZ ReferenceError & const TypeError fallback without losing inline cells,
    // - throw/unwind across nested `HAS_INLINE_CELLS` frames verifying escaped closures survive.
    let src = r#"
        function makeCounter(start) {
            var v = start;
            let l = start + 1;
            const c = 10;
            return function step(d) {
                v += d;
                l += d * 2;
                return function read() {
                    return v + l + c;
                };
            };
        }
        function deepCells(n, acc) {
            let a = n;
            const b = acc;
            const f = function() { return a + b; };
            if (n <= 0) return f();
            return deepCells(n - 1, f() - n + 1);
        }
        function unwindCells(n, out) {
            let tag = n;
            out.saved = function() { return tag; };
            if (n === 0) throw "unwind-cells";
            return unwindCells(n - 1, out);
        }
        function tdzCheck() {
            let ok = 0;
            try {
                let r = x;
                ok += r;
            } catch (e) {
                ok += 1;
            }
            let x = 7;
            const fn = () => x;
            try {
                const k = 1;
                const kf = () => k;
                k = 2;
                ok += kf();
            } catch (e) {
                ok += 10;
            }
            return ok + fn();
        }
        const s = makeCounter(1);
        const r1 = s(2)();
        const r2 = s(3)();
        const d = deepCells(42, 0);
        const box = { saved: null };
        let caught = "";
        try {
            unwindCells(10, box);
        } catch (e) {
            caught = e;
        }
        r1 + "|" + r2 + "|" + d + "|" + caught + ":" + box.saved() + "|" + tdzCheck();
    "#;
    // makeCounter(1): v=1, l=2, c=10
    //   s(2): v=3, l=6 -> 3+6+10 = 19
    //   s(3): v=6, l=12 -> 6+12+10 = 28
    // deepCells(42, 0): each step acc -> (n + acc) - n + 1 = acc + 1 -> at n=0: 0 + 42 = 42
    // unwindCells(10, box): box.saved() at n=0 returns 0
    // tdzCheck(): 1 + 10 + 7 = 18
    let (res, _, _) = eval_under_miri(src, 128);
    assert_eq!(
        res.expect("inline cells succeed"),
        Value::string_from_utf8("19|28|42|unwind-cells:0|18")
    );
}

#[test]
fn stage_b2_lazy_arguments_mapped_strict_and_materialization_under_miri() {
    let src = r#"
        function unusedArgs(x, y) {
            if (x < 0) return arguments.length;
            return x + y;
        }
        function sloppyMapped(a, b) {
            var before = arguments[0] + ":" + arguments[1] + ":" + arguments[2] + ":" + arguments.length;
            a = 99;
            var after = arguments[0] + ":" + arguments[1];
            return before + "/" + after;
        }
        function strictUnmapped(a, b) {
            "use strict";
            var before = arguments[0] + ":" + arguments[2] + ":" + arguments.length;
            a = 99;
            return before + "/" + arguments[0] + ":" + a;
        }
        function materializeAndReassign(a) {
            var t = typeof arguments;
            var obj = arguments;
            obj[0] = 55;
            var mapped = a;
            arguments = 7;
            return t + ":" + mapped + ":" + arguments;
        }
        function loopArgs() {
            var s = 0;
            for (var i = 0; i < arguments.length; i++) {
                s += arguments[i];
            }
            return s;
        }
        function throwLazy(a) {
            if (a === 0) throw "lazy-boom:" + arguments.length;
            return throwLazy(a - 1, a);
        }
        var caught = "";
        try {
            throwLazy(3, 10, 20);
        } catch (e) {
            caught = e;
        }
        unusedArgs(3, 4, 5, 6) + "|" +
        sloppyMapped(1, 2, 3) + "|" +
        strictUnmapped(1, 2, 3) + "|" +
        materializeAndReassign(4) + "|" +
        loopArgs(1, 2, 3, 4, 5) + "|" +
        caught;
    "#;
    let (res, _, _) = eval_under_miri(src, 128);
    assert_eq!(
        res.expect("lazy arguments succeed"),
        Value::string_from_utf8("7|1:2:3:3/99:2|1:3:3/1:99|object:55:7|15|lazy-boom:2")
    );
}

#[test]
fn stage_b2_self_recursive_call_global_and_unwind_under_miri() {
    // Deep self-recursive `CallGlobal` exceeding `MIN_FRAME_HEADROOM = 32`
    // exercises `BORROWED_ANCESTOR_FLAG | delta` across segment exits and
    // `commit_switched_frames_cold` materialization + exception unwind.
    let src = r#"
        function sumDown(n) {
            if (n <= 0) return 0;
            return n + sumDown(n - 1);
        }
        function throwAtZero(n) {
            if (n <= 0) throw "rec-boom";
            return throwAtZero(n - 1);
        }
        var caught = "";
        try {
            throwAtZero(45);
        } catch (e) {
            caught = e;
        }
        sumDown(45) + "|" + caught;
    "#;
    // sumDown(45) = 45 * 46 / 2 = 1035
    let (res, _, _) = eval_under_miri(src, 128);
    assert_eq!(
        res.expect("self-recursive CallGlobal succeeds"),
        Value::string_from_utf8("1035|rec-boom")
    );
}

#[test]
fn stage_b2_t4_unified_single_segment_and_fallback_under_miri() {
    // Directly exercises `eval_shared_stack_direct_leaf` (T4) with an active
    // outer frame (`boundary_depth == 1`) for plain, capturing-closure
    // (`HAS_INLINE_CELLS`), lazy-`arguments` (`LAZY_ARGUMENTS`), and
    // multi-segment fallback callbacks under Miri.
    let root = minimal_root();
    let src = r#"
        [
            function(x) { return x * 2; },
            function(x) {
                let captured = x + 1;
                const inner = function() { return captured * 3; };
                return inner();
            },
            function(x) {
                return x + arguments.length + arguments[0];
            },
            function(x) {
                var obj = { v: x };
                return obj.v + 5;
            },
            function(...xs) { return xs.length * 10 + xs[0]; },
            function(x, ...xs) {
                const inner = () => xs.length + x;
                xs[0] = x;
                return inner();
            }
        ]
    "#;
    let program = qjs_parser::parse_script(src).expect("parse");
    let bc = crate::compile_script(&program).expect("compile");
    let (mut runtime, activation) = root.into_parts();
    runtime.stack_policy = std::rc::Rc::new(crate::stack_policy::StackPolicy::new(
        crate::RuntimeOptions {
            max_js_frames: 128,
            #[cfg(miri)]
            native_stack_bytes: usize::MAX,
            ..crate::RuntimeOptions::default()
        },
    ));
    let fns_val = {
        let mut vm = crate::bytecode::vm::Vm::new(&bc, &mut runtime, activation).expect("vm");
        vm.run().expect("compile callbacks")
    };
    let fns = fns_val.as_array().expect("callback array").to_vec();

    // Push a live outer frame onto `runtime.active_storage` so T4 runs with
    // `boundary_depth == 1` (the exact nested native-callback entry condition).
    runtime
        .active_storage
        .push(
            Value::undefined(),
            Value::undefined(),
            None,
            4,
            0,
            NO_REG,
            0,
        )
        .expect("outer frame");
    let expected = [6.0, 12.0, 11.0, 12.0, 14.0, 5.0];
    let inputs = [3.0, 3.0, 5.0, 7.0, 4.0, 4.0];
    for (idx, ((cb, &arg), &exp)) in fns.iter().zip(&inputs).zip(&expected).enumerate() {
        let func = cb.as_function().expect("cb function");
        let plan = crate::bytecode::frame_call_plan_if_admitted(func, 1).unwrap_or_else(|| {
            let bc = func.bytecode.as_deref().unwrap();
            panic!(
                "cb {idx} not admitted: tpl={:?} cell_slots={:?} escaping={:?} has_clear={:?} preinit={:#x} arg_slot={:?}",
                bc.frame_template().map(|t| (t.flags, t.static_active_base(), t.has_inline_cells(), t.has_lazy_arguments())),
                bc.binding_plan.cell_slots,
                bc.binding_plan.escaping_slots,
                bc.reg_code.insts.iter().any(|i| matches!(i.op, RegOp::ClearLocal)),
                bc.binding_plan.preinit_non_tdz_mask,
                bc.binding_plan.arguments_slot,
            )
        });
        let out = crate::bytecode::eval_shared_stack_direct_leaf(
            cb.clone(),
            Value::undefined(),
            None,
            &[Value::number(arg)],
            &mut runtime,
            plan,
            false,
        )
        .expect("T4 callback succeeds");
        assert_eq!(out, Value::number(exp));
        assert_eq!(runtime.active_storage.frames.len(), 1);
    }
    let _ = runtime.active_storage.pop();
    assert!(runtime.active_storage.frames.is_empty());
    assert_eq!(runtime.active_storage.cell_top, 0);
}

#[cfg(not(miri))]
#[test]
fn stage_b2_class_const_fields_symbol_return_and_array_t4_callbacks() {
    let out = crate::eval(
        r#"
        class Vec3 {
            x = 0;
            y = 1;
            z = 2;
            constructor(a, b) {
                this.x = a;
                this.y = b;
            }
        }
        class DynField {
            x = 1 + Math.abs(-2);
            constructor(v) { this.v = v; }
        }
        class Derived extends Vec3 {
            constructor(a, b) {
                super(a, b);
                this.extra = 9;
            }
        }
        function SymRet(v) {
            this.v = v;
            return Symbol("ignored");
        }
        const v = new Vec3(10, 20);
        const df = new DynField(4);
        const dv = new Derived(3, 4);
        const sr = new SymRet(7);
        const mapped = [1, 2, 3].map(function(n) {
            let k = n * 2;
            const fn = () => k + 1;
            return fn();
        });
        const lazyMapped = [10, 20].map(function(n) {
            return n + arguments.length + arguments[1];
        });
        [v.x, v.y, v.z, df.x, df.v, dv.x, dv.extra, sr.v, mapped.join(","), lazyMapped.join(",")].join("|");
        "#,
    );
    assert_eq!(
        out,
        Ok(Value::string_from_utf8("10|20|2|3|4|3|9|7|3,5,7|13,24"))
    );
}

#[test]
fn stage_b2_self_recursive_entry_frame_segment_exit_under_miri() {
    // Regression for P0-1: `GlobalCallTarget::SelfRecursive` must never copy
    // `EXEC_ENTRY_FRAME`'s stack-scoped `vm_active_ptr` into a child
    // `EXEC_STATIC_ACTIVE` frame. Exercise both T4 (`eval_shared_stack_direct_leaf`
    // at `boundary_depth == 1`) and `Vm::dispatch` where `recExit` enters as
    // `EXEC_ENTRY_FRAME` and a recursive child triggers a Phase-2 segment exit
    // (`delete o.a`) before resuming and returning.
    let root = minimal_root();
    let src = r#"
        function recExit(n) {
            if (n <= 0) {
                var o = { a: 1 };
                delete o.a;
                return 2;
            }
            var sub = recExit(n - 1);
            return sub + n;
        }
        recExit;
    "#;
    let program = qjs_parser::parse_script(src).expect("parse");
    let bc = crate::compile_script(&program).expect("compile");
    let (mut runtime, activation) = root.into_parts();
    runtime.stack_policy = std::rc::Rc::new(crate::stack_policy::StackPolicy::new(
        crate::RuntimeOptions {
            max_js_frames: 64,
            #[cfg(miri)]
            native_stack_bytes: usize::MAX,
            ..crate::RuntimeOptions::default()
        },
    ));
    let rec_val = {
        let mut vm = crate::bytecode::vm::Vm::new(&bc, &mut runtime, activation).expect("vm");
        vm.run().expect("define recExit")
    };
    let rec_fn = rec_val.as_function().expect("recExit function");
    let plan = crate::bytecode::frame_call_plan_if_admitted(rec_fn, 1).expect("recExit admitted");

    // Push an outer frame so T4 runs at `boundary_depth == 1` (`recExit` is
    // `EXEC_ENTRY_FRAME` with `EXEC_STATIC_ACTIVE` and calls itself via `CallGlobal`).
    runtime
        .active_storage
        .push(
            Value::undefined(),
            Value::undefined(),
            None,
            4,
            0,
            NO_REG,
            0,
        )
        .expect("outer frame");
    for &(input, expected) in &[(0.0, 2.0), (1.0, 3.0), (3.0, 8.0)] {
        let out = crate::bytecode::eval_shared_stack_direct_leaf(
            rec_val.clone(),
            Value::undefined(),
            None,
            &[Value::number(input)],
            &mut runtime,
            plan,
            false,
        )
        .expect("T4 self-recursive callback succeeds");
        assert_eq!(out, Value::number(expected));
        assert_eq!(runtime.active_storage.frames.len(), 1);
    }
    let _ = runtime.active_storage.pop();

    // Also exercise via `Vm::dispatch` (direct script invocation + recursive segment exit).
    let (direct_out, _, _) = eval_under_miri(
        r#"
        function recExit(n) {
            if (n <= 0) {
                var o = { a: 1 };
                delete o.a;
                return 2;
            }
            return recExit(n - 1) + n;
        }
        recExit(3) + recExit(2);
        "#,
        64,
    );
    assert_eq!(direct_out, Ok(Value::number(13.0)));
}

/// Raw arguments staged on a frame with and without inline cells, taken by the
/// rest array; and finalizers entered normally, by `return` and by a throw.
#[test]
fn rest_and_finalizer_frames_under_miri() {
    let (out, _, _) = eval_under_miri(
        r#"
        function rest(...r) { return r.length + r[0].v; }
        function both(a, ...r) { const get = () => r[1].v + a; r[2] = 1; return get(); }
        function New(...r) { this.n = r[1].v; }
        function fin(x) { try { if (x.v === 2) throw x; return x; } finally { x.w = 1; } }
        function run(n) {
            let s = 0;
            const o = { m(a, ...r) { return () => r[0].v + a; } };
            for (let i = 0; i < n; i++) {
                const v = { v: i };
                s += rest(v, v) + both(i, v, { v: 1 }) + new New(v, v).n + o.m(1, v)();
                try { s += fin(v).w; } catch (e) { s += e.v * 100; }
            }
            return s;
        }
        run(4);
        "#,
        64,
    );
    // Per i: (2+i) + (1+i) + i + (i+1) + (1, or 200 for i == 2).
    assert_eq!(out, Ok(Value::number(243.0)));
}

#[test]
fn stage_b2_lazy_arguments_non_simple_default_params_unmapped_under_miri() {
    // Regression for P0-2: sloppy functions with non-simple (default)
    // parameters have unmapped `arguments` per ECMA-262 10.2.11.
    let (out, _, _) = eval_under_miri(
        r#"
        function fDefault(x = 10) {
            var idx = 0;
            return (arguments[0] === undefined ? "u" : "x") + ":" + (arguments[idx] === undefined ? "u" : "x") + ":" + x;
        }
        function fMutate(x, y = 1) {
            x = 99;
            var idx = 0;
            return arguments[0] + ":" + arguments[idx] + ":" + x + ":" + y;
        }
        function fReadThenMaterialize(x = 10) {
            var a = arguments[0];
            var o = arguments;
            return (a === undefined ? "u" : "x") + ":" + (o[0] === undefined ? "u" : "x") + ":" + x;
        }
        function fSimpleMapped(x) {
            x = 42;
            return arguments[0];
        }
        function fDupParams(a, a) {
            a = 7;
            return arguments[0] + ":" + arguments[1];
        }
        fDefault(undefined)
            + "|" + fMutate(1)
            + "|" + fReadThenMaterialize(undefined)
            + "|" + fSimpleMapped(1)
            + "|" + fDupParams(1, 2);
        "#,
        64,
    );
    assert_eq!(
        out,
        Ok(Value::string_from_utf8("u:u:10|1:1:99:1|u:u:10|42|1:7"))
    );
}

#[test]
fn stage_b2_inline_cell_store_fallback_preserves_src_register_under_miri() {
    // Regression for P1-4: failed inline-cell `StoreLocal` / `AssignLocal`
    // fallback on a `const` or TDZ inline cell must never clobber `regs[src]`
    // with `undefined` before Phase 2 / error handling runs.
    let (out, _, _) = eval_under_miri(
        r#"
        function testConstFallback() {
            const k = 10;
            const read = () => k;
            let rhs = 99;
            let caught = 0;
            try {
                k = rhs;
            } catch (e) {
                caught = 1;
            }
            return read() + ":" + rhs + ":" + caught;
        }
        function testTdzFallback() {
            let rhs = 77;
            let caught = 0;
            try {
                v = rhs;
            } catch (e) {
                caught = 1;
            }
            let v = 5;
            const read = () => v;
            return read() + ":" + rhs + ":" + caught;
        }
        function testStrictConstFallback() {
            "use strict";
            const c = 3;
            const read = () => c;
            let rhs = { tag: 55 };
            let caught = 0;
            try {
                c = rhs;
            } catch (e) {
                caught = 1;
            }
            return read() + ":" + rhs.tag + ":" + caught;
        }
        testConstFallback() + "|" + testTdzFallback() + "|" + testStrictConstFallback();
        "#,
        64,
    );
    assert_eq!(out, Ok(Value::string_from_utf8("10:99:1|5:77:1|3:55:1")));
}

#[cfg(not(miri))]
#[test]
fn stage_b2_review_regressions_full_runtime() {
    // Full-runtime companion covering P0-1 (`Array.prototype.map` T4 +
    // `Function.prototype.call`), P0-2 (non-simple default-parameter unmapped
    // `arguments`), and P1-4 (inline-cell fallback error types & register preservation).
    let out = crate::eval(
        r#"
        function recExit(n) {
            if (n <= 0) {
                return Object.keys({ a: 1, b: 2 }).length;
            }
            return recExit(n - 1) + n;
        }
        const p01 = [0, 1, 2, 3].map(recExit).join(",") + ":" + recExit.call(null, 3);

        const p02a = (function f(x = 10) { return arguments[0]; })(undefined);
        const p02b = (function f(x, y = 1) { x = 99; return arguments[0]; })(1);
        const p02c = (function f(x = 10) {
            const a = arguments[0];
            const o = arguments;
            return String(a) + "," + String(o[0]);
        })(undefined);

        const p14 = (function() {
            const k = 10;
            const read = () => k;
            let rhs = 99;
            let err1 = "none";
            try { k = rhs; } catch (e) { err1 = e.name; }
            let err2 = "none";
            try { tdz = rhs; } catch (e) { err2 = e.name; }
            let tdz = 4;
            const read2 = () => tdz;
            return read() + ":" + read2() + ":" + rhs + ":" + err1 + ":" + err2;
        })();

        [p01, String(p02a), p02b, p02c, p14].join("|");
        "#,
    );
    assert_eq!(
        out,
        Ok(Value::string_from_utf8(
            "2,3,5,8:8|undefined|1|undefined,undefined|10:4:99:TypeError:ReferenceError"
        ))
    );
}

#[test]
fn fast_arg_transfer_0_to_12_primitives_and_heap_under_miri() {
    let (out, _, _) = eval_under_miri(
        r#"
        function f0() { return 0; }
        function f5(a, b, c, d, e) { return a + b + c + d + e; }
        function f6(a, b, c, d, e, f) { return a + b + c + d + e + f; }
        function f7(a, b, c, d, e, f, g) { return ((a + b) | 0) + ((c ^ d) | 0) + e + f + g; }
        function f8(a, b, c, d, e, f, g, h) { return a + b + c + d + e + f + g + h; }
        function f10(a, b, c, d, e, f, g, h, i, j) {
            return a + b + c + d + e + f + g + h + i + j;
        }
        function heap7(a, b, c, d, e, f, g) {
            return a.v + b.v + c.v + d.v + e.v + f.v + g.v;
        }
        function under7(a, b, c, d, e, f, g) {
            return (a === 1) && (b === 2) && (c === 3) && (d === 4) && (e === 5)
                && (f === undefined) && (g === undefined);
        }
        function Box6(a, b, c, d, e, f) {
            this.sum = a + b + c + d + e + f;
        }
        var obj = {
            m7: function(a, b, c, d, e, f, g) {
                return this.base + a + b + c + d + e + f + g;
            },
            base: 100
        };
        var r0 = f0(1, 2, 3, 4, 5, 6);
        var r5 = f5(1, 2, 3, 4, 5);
        var r6 = f6(1, 2, 3, 4, 5, 6);
        var r7 = f7(1, 2, 3, 4, 5, 6, 7);
        var r8 = f8(1, 2, 3, 4, 5, 6, 7, 8);
        var r8Extra = f8(1, 2, 3, 4, 5, 6, 7, 8, { dropMe: 1 }, "extra", 99, 100);
        var r10 = f10(1, 2, 3, 4, 5, 6, 7, 8, 9, 10);
        var r10Extra = f10(1, 2, 3, 4, 5, 6, 7, 8, 9, 10, { x: 1 }, { y: 2 });
        var h7 = heap7({ v: 1 }, { v: 2 }, { v: 3 }, { v: 4 }, { v: 5 }, { v: 6 }, { v: 7 });
        var h7Extra = heap7(
            { v: 10 }, { v: 20 }, { v: 30 }, { v: 40 }, { v: 50 }, { v: 60 }, { v: 70 },
            { v: 999 }, "unused"
        );
        var u7 = under7(1, 2, 3, 4, 5);
        var m7 = obj.m7(1, 2, 3, 4, 5, 6, 7);
        var c6 = new Box6(1, 2, 3, 4, 5, 6).sum;
        r0 + ":" + r5 + ":" + r6 + ":" + r7 + ":" + r8 + ":" + r8Extra + ":" + r10 + ":" + r10Extra
            + ":" + h7 + ":" + h7Extra + ":" + u7 + ":" + m7 + ":" + c6;
        "#,
        64,
    );
    assert_eq!(
        out,
        Ok(Value::string_from_utf8(
            "0:15:21:28:36:36:55:55:28:280:true:128:21"
        ))
    );
}

#[test]
fn cold_table_reload_reentry_and_storage_growth_under_miri() {
    // Forces repeated Phase-1 -> Phase-2 COLD_TABLE bounces interleaved with
    // FrameStorage Vec growth (frames + registers capacity overflow) and
    // try/catch/finally unwinding.
    let (out, frames_cap, regs_len) = eval_under_miri(
        r#"
        function bounce(depth, acc) {
            var tmp = (acc << 1) | (depth & 1);
            if (depth <= 0) {
                try {
                    throw tmp;
                } catch (e) {
                    return e + 1;
                }
            }
            var obj = { k: depth };
            var sum = 0;
            for (var p in obj) {
                sum += obj[p];
            }
            return bounce(depth - 1, tmp) + sum;
        }
        bounce(40, 1);
        "#,
        128,
    );
    assert!(
        frames_cap >= 40,
        "expected FrameStorage::frames growth, got {frames_cap}"
    );
    assert!(
        regs_len >= 256,
        "expected FrameStorage::registers growth, got {regs_len}"
    );
    assert!(matches!(out, Ok(v) if v.as_number().is_some()));
}

#[test]
fn wave5a_temp_arg_calls_self_rec_captured_and_alu_under_miri() {
    let (out, _, _) = eval_under_miri(
        r#"
        function outer() {
            function fib(n) {
                if (n <= 1) return n;
                return fib(n - 1) + fib(n - 2);
            }
            function pair(a, b) { return a.v + b; }
            function zero() { return 3; }
            var notFn = 42;
            var err = "";
            try { notFn({ a: 1 }, 2 + 3); } catch (e) { err = "caught"; }
            var rem = (7 % 3) + (3000000000 % -2147483648) + ((7 | 3) ^ (~2));
            return fib(7) + ":" + pair({ v: 10 }, 5 + 1) + ":" + zero({ drop: 1 }, { drop: 2 }) + ":" + err + ":" + rem;
        }
        function gCall(x, y) { return x + y; }
        outer() + "|" + gCall(20, 3);
        "#,
        64,
    );
    assert_eq!(
        out,
        Ok(Value::string_from_utf8("13:16:3:caught:852516347|23"))
    );
}

#[test]
fn wave6_mega_store_owned_temp_and_promoted_shifts_under_miri() {
    let (out, _, _) = eval_under_miri(
        r##"
        function outer() {
            var objs = [
                { a: 1, x: 0, child: null },
                { b: 1, x: 0, child: null },
                { c: 1, x: 0, child: null },
                { d: 1, x: 0, child: null },
                { e: 1, x: 0, child: null },
                { f: 1, x: 0, child: null },
            ];
            var megaSum = 0;
            var childSum = 0;
            for (var k = 0; k < 3; k++) {
                for (var idx = 0; idx < objs.length; idx++) {
                    objs[idx].x = k + idx;
                    objs[idx].child = { v: k * 10 + idx };
                    megaSum += objs[idx].x;
                    childSum += objs[idx].child.v;
                }
            }
            return megaSum + "|" + childSum;
        }
        var acc;
        for (var o = 0; o < 4; o++) {
            acc = 1;
            for (var i = 0; i < 8; i++) {
                acc = ((acc << 1) | 1) & 255;
            }
        }
        outer() + "#" + acc;
        "##,
        128,
    );
    assert_eq!(out, Ok(Value::string_from_utf8("63|225#255")));

    #[cfg(not(miri))]
    {
        let full = crate::eval(
            r#"
            (function() {
                var objs = [
                    { a: 1, x: 0, child: null }, { b: 1, x: 0, child: null },
                    { c: 1, x: 0, child: null }, { d: 1, x: 0, child: null },
                    { e: 1, x: 0, child: null }, { f: 1, x: 0, child: null },
                ];
                var ro = Object.defineProperty({ z: 1 }, "x", { value: 5, writable: false });
                objs.push(ro);
                for (var k = 0; k < 3; k++) {
                    for (var i = 0; i < objs.length; i++) {
                        objs[i].x = k + i;
                        objs[i].child = { v: k + i };
                    }
                }
                var nonObj = 42;
                var okNonObj = true;
                try { nonObj.child = { v: 1 }; } catch (e) { okNonObj = false; }
                return [ro.x, objs[5].child.v, okNonObj].join("|");
            })()
            "#,
        );
        assert_eq!(full, Ok(Value::string_from_utf8("5|7|true")));
    }
}

#[test]
fn wave7_borrowed_global_upvalue_calls_promoted_globals_and_getters_under_miri() {
    // 1. Borrowed `CallGlobal` (`BORROWED_GLOBAL_CACHE_FLAG`) + mid-call global
    //    rebind + Phase-1 unwind materialization + promoted global mirror ops +
    //    borrowed `FAST_CAPTURED_CELLS` `CallLocal` (`BORROWED_CALLER_UPVALUE_FLAG`)
    //    multi-frame unwind under Miri.
    let (out, _, _) = eval_under_miri(
        r##"
        function add2(a, b) {
            return (a + b) | 0;
        }
        function rol2(n, c) {
            return (n << c) | (n >>> (32 - c));
        }
        function callAdd(x) {
            return add2(x, 1);
        }
        function rebindAndThrow(flag) {
            if (flag) {
                rebindTarget = function() { return 999; };
                throw "rebound-boom";
            }
            return 7;
        }
        var rebindTarget = rebindAndThrow;
        function invokeRebind(f) {
            return rebindTarget(f);
        }
        var sum = 0;
        for (var i = 0; i < 6; i++) {
            sum = add2(sum, rol2(callAdd(i), 1));
        }
        // Warm `rebindTarget` pinned callee, then trigger mid-call rebind + throw.
        var r1 = invokeRebind(false);
        var r2 = invokeRebind(false);
        var caughtGlobal = "";
        try {
            invokeRebind(true);
        } catch (e) {
            caughtGlobal = e;
        }
        var r3 = invokeRebind(false);

        // 2. Borrowed `FAST_CAPTURED_CELLS` `CallLocal` sibling leaf helper + unwind.
        var iifeRes = (function() {
            function leaf(a, b) {
                if (a < 0) throw "leaf-boom";
                return a * 3 + b;
            }
            function mid(x) {
                return leaf(x, 2) + leaf(x + 1, 1);
            }
            var acc = 0;
            for (var k = 0; k < 5; k++) {
                acc += mid(k);
            }
            var caughtLeaf = "";
            try {
                mid(-1);
            } catch (e) {
                caughtLeaf = e;
            }
            return acc + ":" + caughtLeaf;
        })();

        // 3. Promoted global mirror ops (`BinaryGlobal`, `UpdateGlobal`, `LoadGlobal`, `StoreGlobal`).
        var pgA = 1;
        var pgB = 2;
        for (var p = 0; p < 8; p++) {
            pgA = pgA + pgB;
            pgB++;
        }

        // 4. Monomorphic & polymorphic getters, setter-only, throwing getter, and shape transition.
        function makeGetterObj(x, boom) {
            return {
                _x: x,
                _boom: boom,
                get val() {
                    if (this._boom) throw "get-boom";
                    return this._x * 2;
                },
                set setOnly(_v) {},
            };
        }
        var g1 = makeGetterObj(10, false);
        var g2 = makeGetterObj(20, false);
        var g3 = makeGetterObj(0, true);
        function readVal(o) { return o.val; }
        function readSetOnly(o) { return o.setOnly; }
        var gSum = readVal(g1) + readVal(g2) + readVal(g1);
        var setOnlyIsUndef = (readSetOnly(g1) === undefined) && (readSetOnly(g2) === undefined);
        var caughtGetter = "";
        try {
            readVal(g3);
        } catch (e) {
            caughtGetter = e;
        }
        // Shape transition at the same `GetPropNamed` site: getter object -> plain data object.
        var dataTransition = readVal({ val: 77 });

        sum + "|" + (r1 + r2) + "|" + caughtGlobal + "|" + r3 + "|" + iifeRes + "|" +
        pgA + ":" + pgB + "|" + gSum + "|" + setOnlyIsUndef + "|" + caughtGetter + "|" + dataTransition;
        "##,
        128,
    );
    assert_eq!(
        out,
        Ok(Value::string_from_utf8(
            "42|14|rebound-boom|999|90:leaf-boom|45:10|80|true|get-boom|77"
        ))
    );

    // Cycle-GC & teardown check with pinned `CallGlobal` callees + inherited prototype getters.
    #[cfg(not(miri))]
    {
        let rt = crate::Runtime::new();
        let realm = rt.main_realm();
        assert_eq!(
            realm.eval(
                "function f(a, b) { return a + b; }\
                 function driver(n) { var s = 0; for (var i = 0; i < n; i++) s = f(s, i); return s; }\
                 var proto = {};\
                 Object.defineProperty(proto, 'key', { get: function() { return this._k; } });\
                 var a = Object.create(proto); a._k = 11;\
                 var b = Object.create(proto); b._k = 22;\
                 function rk(o) { return o.key; }\
                 driver(20) + '|' + (rk(a) + rk(b) + rk(a) + rk({ key: 5 }));"
            ),
            Ok(Value::string_from_utf8("190|49"))
        );
        rt.collect_garbage();
        assert_eq!(realm.eval("driver(10);"), Ok(Value::number(45.0)));
        drop(rt);
    }
}

#[test]
fn wave9_r3_move_args_5_to_8_and_unwind_under_miri() {
    // Exercises under Miri:
    // 1. Unrolled `move_args_5_to_8` with 7-arg heap-string surplus temp args & negative folded constants
    // 2. Recursive calls, lazy arguments, inline cells, and exception unwind without leaks/UB
    // 3. `-0.0` literal folding preservation
    let src = r#"
        function mix4(a, b, c, d) {
            return (a * 3 + b * 5 + c * 7 + d) | 0;
        }
        function tak(x, y, z) {
            if (y >= x) return z;
            return tak(tak(x - 1, y, z), tak(y - 1, z, x), tak(z - 1, x, y));
        }
        function take2(a, b) {
            return a + ":" + b;
        }
        function withLazyArgs(a, b, c) {
            return arguments.length + ":" + arguments[2] + ":" + arguments[3];
        }
        function withInlineCell(a, b, c) {
            let cap = a + b + c;
            let fn = function() { return cap * 2; };
            return fn();
        }
        function thrower(a, b, c) {
            throw "plan-boom:" + a + ":" + c;
        }
        function run(xs) {
            var r1 = 0;
            for (var i = 0; i < 4; i++) {
                var a = i + 1, b = i + 2, c = i + 3, d = i + 4;
                r1 += mix4(a, b, c, d);
            }
            var r2 = tak(6, 3, 1);
            var s = "hi";
            var r3 = take2(s + "0", xs[0], s + "extra1", -680876936, s + "extra2", 7, -1);
            var fLazy = withLazyArgs;
            var r4 = fLazy(1, 2, 30, 40);
            var fCell = withInlineCell;
            var r5 = fCell(10, 20, 30);
            var caught = "";
            try {
                thrower(s + "A", xs[0], s + "C");
            } catch (e) {
                caught = e;
            }
            var negZero = (1 / (-0)) < 0 && (-0) === 0;
            return r1 + "|" + r2 + "|" + r3 + "|" + r4 + "|" + r5 + "|" + caught + "|" + negZero;
        }
        run(["ok"]);
    "#;
    let (res, _, _) = eval_under_miri(src, 128);
    assert_eq!(
        res.expect("wave9 r3 move_args_5_to_8 under Miri"),
        Value::string_from_utf8("248|3|hi0:ok|4:30:40|120|plan-boom:hiA:hiC|true")
    );
}

#[cfg(not(miri))]
#[test]
fn wave9_r2_fused_math_dense_append_and_array_iteration_semantics() {
    let out = crate::eval(
        r#"
        // 1. Fused global Math unary & binary + negative folded literal + clz32.
        function mathLoop(n) {
            let acc = 0;
            for (let k = 1; k <= n; k++) {
                acc += Math.sin(k) + Math.cos(k) + Math.pow(k, -0.5) + Math.clz32(k);
            }
            return Math.round(acc);
        }
        const m1 = mathLoop(10);

        // 2. Mutation / defineProperty invalidates pristine %Math% immediately.
        const origSin = Math.sin;
        Math.sin = function(x) { return x * 100; };
        function callSin(x) { return Math.sin(x); }
        const mMut = callSin(2) + ":" + callSin(3);
        Math.sin = origSin;

        // 3. `delete globalThis.Math` throws ReferenceError BEFORE object valueOf() runs.
        const savedMath = globalThis.Math;
        let valCalls = 0;
        const probe = { valueOf() { valCalls++; return 1; } };
        function callAbsProbe(p) { return Math.abs(p); }
        callAbsProbe(1); // warm cache
        delete globalThis.Math;
        let delErr = "none";
        try {
            callAbsProbe(probe);
        } catch (e) {
            delErr = e.name;
        }
        globalThis.Math = savedMath;

        // 4. Local lexical `Math` shadow does not fuse.
        function shadowMath(x) {
            const Math = { sin: v => v + 50 };
            return Math.sin(x);
        }

        // 5. Dense array append (`[]` and pre-sized `new Array(N)`) + non-extensible hazard.
        const a1 = [];
        for (let i = 0; i < 6; i++) a1[i] = i * 2;
        const a2 = new Array(4);
        for (let i = 0; i < 4; i++) a2[i] = i + 10;
        const frozen = Object.preventExtensions([1, 2]);
        frozen[2] = 99;

        // 6. Array.prototype.{some,every,map,filter,find,findIndex,reduce,reduceRight} + holes.
        const src = [1, 2, 3, 4];
        const sSome = src.some(v => v === 3);
        const sEvery = src.every(v => v > 0);
        const sMap = [1, , 3].map(v => v * 10);
        const sFilter = src.filter(v => (v & 1) === 1);
        const sFind = src.find(v => v > 2);
        const sRed = src.reduce((acc, v) => acc + v, 0);
        const sRedR = src.reduceRight((acc, v) => acc * 10 + v, 0);

        [
            m1,
            mMut,
            delErr + ":" + valCalls,
            shadowMath(7),
            a1.join(",") + "/" + a2.join(",") + "/" + frozen.length,
            sSome + ":" + sEvery + ":" + (1 in sMap) + ":" + sMap[2] + ":" + sFilter.join(",") + ":" + sFind + ":" + sRed + ":" + sRedR
        ].join("|");
        "#,
    );
    assert_eq!(
        out,
        Ok(Value::string_from_utf8(
            "296|200:300|ReferenceError:0|57|0,2,4,6,8,10/10,11,12,13/2|true:true:false:30:1,3:3:10:4321"
        ))
    );
}

#[test]
fn wave10_contiguous_call_local_and_global_miri() {
    let src = r#"
        // 1. Self-recursive 3-arg CallGlobal (`tak`)
        function tak(x, y, z) {
            if (y >= x) return z;
            return tak(tak(x - 1, y, z), tak(y - 1, z, x), tak(z - 1, x, y));
        }
        const rTak = tak(6, 4, 2);

        // 2. Pinned static leaf 3..10-arg CallGlobal + surplus/underflow args
        function sum6(a, b, c, d, e, f) {
            return (a | 0) + (b | 0) + (c | 0) + (d | 0) + (e | 0) + (f | 0);
        }
        function sum10(a, b, c, d, e, f, g, h, i, j) {
            return a + b + c + d + e + f + g + h + i + j;
        }
        let rGlobal = 0;
        for (let i = 0; i < 4; i++) {
            rGlobal += sum6(1, 2, 3, 4); // underflow
            rGlobal += sum6(1, 2, 3, 4, 5, 6, 7, 8); // surplus
            rGlobal += sum10(1, 2, 3, 4, 5, 6, 7, 8, 9, 10);
        }

        // 3. CallLocal: fast local, stable upvalue, LAZY_ARGUMENTS, HAS_INLINE_CELLS
        function outerLocal() {
            const add4 = (a, b, c, d) => a + b + c + d;
            function withArgs(a, b, c) { return arguments.length + a + b + c; }
            function withCell(a, b, c) {
                let x = a + b + c;
                const get = () => x;
                x += 1;
                return get();
            }
            let acc = 0;
            function inner() {
                // stable upvalue CallLocal (3+ args)
                return add4(1, 2, 3, 4) + withArgs(10, 20, 30, 40) + withCell(5, 6, 7);
            }
            for (let i = 0; i < 3; i++) {
                acc += add4(i, i + 1, i + 2, i + 3) + inner();
            }
            return acc;
        }
        const rLocal = outerLocal();

        // 4. Effectful arg mutating callee binding before call: callee MUST be read before args.
        function effectfulCalleeOrder() {
            let f = (a, b, c) => "first:" + (a + b + c);
            function swap() {
                f = (a, b, c) => "second:" + (a + b + c);
                return 20;
            }
            return f(10, swap(), 30) + "/" + f(1, 2, 3);
        }
        const rOrder = effectfulCalleeOrder();

        // 5. TDZ / missing-global error clears contiguous heap temp args cleanly in try/catch.
        function tdzAndMissingGlobal() {
            let e1 = 0, e2 = 0;
            try {
                tdzFn("a" + 1, { x: 1 }, [1, 2], "d" + 4);
                let tdzFn = () => 0;
            } catch (e) {
                e1 = 1;
            }
            try {
                noSuchGlobalFn("a" + 1, { x: 2 }, [3, 4], "d" + 5);
            } catch (e) {
                e2 = 1;
            }
            return e1 + ":" + e2;
        }
        const rErrs = tdzAndMissingGlobal();

        // 6. Mid-call global overwrite invalidates pinned CallGlobal immediately.
        function gTarget(a, b, c) { return a + b + c; }
        function callG(n) {
            let s = 0;
            for (let i = 0; i < n; i++) {
                if (i === 2) {
                    gTarget = function(a, b, c) { return a * b * c; };
                }
                s += gTarget(2, 3, 4);
            }
            return s;
        }
        const rOverwrite = callG(4);

        // 7. Immutable upvalue BorrowedStatic (hoisted fn & lexical const, 2-arg & 4-arg),
        //    owned capturing sibling helpers (2-arg & 4-arg), fresh BindingCells per outer
        //    activation, and lexical const TDZ before init.
        let rUpvCache = 0;
        let rConstTdz = 0;
        for (let iter = 1; iter <= 5; iter++) {
            const bias = iter * 10;
            function leaf2(x, y) { return x + y; }
            function leaf4(a, b, c, d) { return a + b + c + d; }
            function cap2(x, y) { return leaf2(x, y) + bias; }
            function cap4(a, b, c, d) { return leaf4(a, b, c, d) + bias; }
            function callBeforeConst() { return constLeaf(1, 2); }
            try { callBeforeConst(); } catch (e) { rConstTdz++; }
            const constLeaf = (x, y) => x * y + 1;
            const constLeaf4 = (a, b, c, d) => a + b * 2 + c * 3 + d * 4;
            function driver() {
                let s = 0;
                for (let k = 0; k < 3; k++) {
                    s += leaf2(k, iter) + leaf4(k, 1, 2, iter);
                    s += cap2(k, iter) + cap4(k, 1, 2, iter);
                    s += constLeaf(k, iter) + constLeaf4(k, 1, 2, iter);
                }
                return s;
            }
            rUpvCache += driver();
        }

        rTak + "|" + rGlobal + "|" + rLocal + "|" + rOrder + "|" + rErrs + "|" + rOverwrite + "|" + rUpvCache + ":" + rConstTdz;
        "#;
    let (res, _, _) = eval_under_miri(src, 128);
    assert_eq!(
        res.expect("wave10 contiguous call_local/call_global under Miri"),
        Value::string_from_utf8("3|344|309|first:60/second:6|1:1|66|1605:5")
    );
}

#[cfg(not(miri))]
#[test]
fn wave10_species_function_seeds_instanceof_and_gc() {
    // 1. %Array%[@@species] pristine fast path + all 3 invalidation routes.
    let species_out = crate::eval(
        r#"
        const a = [1, 2, 3];
        const s0 = a.slice(1).join(",") + ":" + a.map(x => x * 2).join(",");

        // Invalidate via Array[Symbol.species]
        class Sub1 extends Array {}
        const origDesc = Object.getOwnPropertyDescriptor(Array, Symbol.species);
        Object.defineProperty(Array, Symbol.species, { get() { return Sub1; }, configurable: true });
        const s1 = ([1, 2].slice(0) instanceof Sub1);
        Object.defineProperty(Array, Symbol.species, origDesc);

        // After invalidation, fallback checks observable species cleanly (still Array).
        const s2 = ([1, 2].slice(0) instanceof Array) && !([1, 2].slice(0) instanceof Sub1);
        [s0, s1, s2].join("|");
        "#,
    );
    assert_eq!(
        species_out,
        Ok(Value::string_from_utf8("2,3:2,4,6|true|true"))
    );

    // Separate realm: invalidate via Array.prototype.constructor & setPrototypeOf.
    let proto_ctor_out = crate::eval(
        r#"
        function Custom(n) { this.len = n; }
        Custom[Symbol.species] = Custom;
        Array.prototype.constructor = Custom;
        const r1 = [1, 2, 3].slice(1);
        Array.prototype.constructor = Array;
        const r2 = [1, 2, 3].slice(1);
        (r1 instanceof Custom) + ":" + r1.len + ":" + (r2 instanceof Array) + ":" + r2.join(",");
        "#,
    );
    assert_eq!(
        proto_ctor_out,
        Ok(Value::string_from_utf8("true:2:true:2,3"))
    );

    // 2. function_named_seed isolation + GC collect_garbage + orphan teardown.
    {
        let runtime = crate::Runtime::new();
        let out = runtime
            .main_realm()
            .eval(
                r#"
                const f1 = () => 1;
                const f2 = () => 2;
                function f3(a, b) { return a + b; }
                function f4(a, b) { return a * b; }
                Object.setPrototypeOf(f1, null);
                f1.tag = "mutated";
                const f5 = () => 5;
                // Build a closure cycle to exercise GC in_degree exactness on shared seeds.
                for (let i = 0; i < 16; i++) {
                    const c = () => c;
                    c.self = c;
                }
                (Object.getPrototypeOf(f1) === null)
                    + ":" + (Object.getPrototypeOf(f2) === Function.prototype)
                    + ":" + (Object.getPrototypeOf(f5) === Function.prototype)
                    + ":" + (f2.tag === undefined)
                    + ":" + f3(2, 3) + ":" + f4(2, 3);
                "#,
            )
            .expect("function_named_seed isolation");
        assert_eq!(out, Value::string_from_utf8("true:true:true:true:5:6"));
        runtime.collect_garbage();
    } // triggers orphan teardown on Runtime::drop

    // 3. Zero-clone eval_instanceof_without_env: 1..5 hops, primitive LHS skipping getter,
    //    custom Symbol.hasInstance, and Symbol prototype throwing TypeError.
    let inst_out = crate::eval(
        r#"
        class A {}
        class B extends A {}
        class C extends B {}
        class D extends C {}
        class E extends D {}
        const e = new E();
        const hops = [e instanceof E, e instanceof D, e instanceof C, e instanceof B, e instanceof A, e instanceof Object, e instanceof Array].join(",");

        let getterCalls = 0;
        const WithGetter = () => {};
        Object.defineProperty(WithGetter, "prototype", {
            get() { getterCalls++; return Object.prototype; },
            configurable: true,
        });
        const primSkip = (42 instanceof WithGetter) + ":" + getterCalls;

        function CustomHas() {}
        Object.defineProperty(CustomHas, Symbol.hasInstance, { value: () => true });
        const customOwn = ({} instanceof CustomHas);

        const customProto = { [Symbol.hasInstance]() { return true; } };
        function InheritedHas() {}
        Object.setPrototypeOf(InheritedHas, customProto);
        const customInh = ({} instanceof InheritedHas);

        function SymProto() {}
        SymProto.prototype = Symbol("s");
        let symErr = "none";
        try { ({} instanceof SymProto); } catch (err) { symErr = err.name; }

        [hops, primSkip, customOwn, customInh, symErr].join("|");
        "#,
    );
    assert_eq!(
        inst_out,
        Ok(Value::string_from_utf8(
            "true,true,true,true,true,true,false|false:0|true|true|TypeError"
        ))
    );
}

#[test]
fn wave11_borrowed_isolated_and_promoted_extra_miri() {
    // 1. `PLAN_GLOBAL_ISOLATED` `BorrowedStatic` (`BORROWED_CALLER_UPVALUE_FLAG`)
    //    survives adversarial `valueOf()` mutating the captured cell mid-call,
    //    `wrc == 2` inlined `try_fast_return`, and promoted `extra_slot` ops.
    let src = r#"
        function isoAdd(x, y) { return (x + y) | 0; }
        function isoAdd4(a, b, c, d) {
            var s = (a + b) | 0;
            var t = (c + d) | 0;
            return (s + t) | 0;
        }
        function runIso(x, y) {
            return isoAdd(x, y) + isoAdd4(x, y, 1, 2);
        }
        var warm = runIso(3, 4);
        var mutated = false;
        var evil = {
            valueOf: function() {
                if (!mutated) {
                    mutated = true;
                    isoAdd = function() { return -999; };
                }
                return 10;
            }
        };
        // Inside `isoAdd(evil, 5)`, `evil.valueOf()` overwrites `isoAdd` after
        // Phase-1 exit must already have materialized `isoAdd` into `prefix[0]`.
        var afterMut = runIso(evil, 5);
        // Also cover mutable lexical capture (`FAST_CAPTURED_CELLS` + `BORROWED_CALLER_UPVALUE_FLAG`).
        var iifeMut = (function() {
            let isoMut = function(a, b) { return (a | 0) + (b | 0); };
            function callMut(x, y) { return isoMut(x, y); }
            var w = callMut(2, 3);
            var ev = { valueOf: function() { isoMut = null; return 10; } };
            return w + callMut(ev, 4);
        })();
        function extraLoop(n) {
            wg1 = 1;
            wg2 = 2;
            for (var k = 0; k < n; k++) {
                wg1 = wg1 + wg2;
                wg2 = wg2 + 1;
            }
            return wg1 + wg2;
        }
        warm + "|" + afterMut + "|" + iifeMut + "|" + extraLoop(5);
        "#;
    let (res, _, _) = eval_under_miri(src, 128);
    assert_eq!(
        res.expect("wave11 borrowed isolated and promoted extra under Miri"),
        Value::string_from_utf8("17|33|19|28")
    );
}

#[cfg(not(miri))]
#[test]
fn wave11_typed_array_phase1_and_t4_fast_path() {
    // TypedArray `.length` (mono + poly + shadowed + custom getter),
    // TypedArray methods (`subarray`), CanonicalNumericIndexString (`NaN`),
    // and T4 `Array.prototype.sort` callback.
    let ta_out = crate::eval(
        r#"
        var f64 = new Float64Array([1.5, 2.5, 3.5]);
        var u32 = new Uint32Array([10, 20, 30, 40]);
        var i32 = new Int32Array([-1, -2]);
        function lenMono(a) { return a.length; }
        function lenPoly(a) { return a.length; }
        function subLen(a, s, e) { return a.subarray(s, e).length; }
        function readIdx(a, i) { return a[i]; }
        var monoSum = 0;
        var polySum = 0;
        var subSum = 0;
        for (var i = 0; i < 6; i++) {
            monoSum += lenMono(f64) + readIdx(f64, i & 1);
            polySum += lenPoly(f64) + lenPoly(u32) + lenPoly(i32);
            subSum += subLen(u32, 1, 3);
        }
        Object.defineProperty(u32, "length", { value: 99, configurable: true });
        var shadowVal = lenPoly(u32);
        delete u32.length;
        var taProto = Object.getPrototypeOf(Uint32Array.prototype);
        var origDesc = Object.getOwnPropertyDescriptor(taProto, "length");
        var customCalls = 0;
        Object.defineProperty(taProto, "length", {
            get: function() { customCalls++; return 77; },
            configurable: true,
        });
        var customVal = lenMono(f64);
        Object.defineProperty(taProto, "length", origDesc);
        Object.prototype.NaN = 123;
        function readNaN(x) { return x.NaN; }
        var taNaN = readNaN(f64);
        delete Object.prototype.NaN;
        var sorted = [5, 1, 4, 2, 3].sort(function(a, b) { return a - b; }).join(",");
        [monoSum, polySum, subSum, shadowVal, customVal, customCalls, taNaN === undefined, sorted].join("|");
        "#,
    );
    assert_eq!(
        ta_out,
        Ok(Value::string_from_utf8("30|54|12|99|77|1|true|1,2,3,4,5"))
    );
}
