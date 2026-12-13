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
    if let Some(tpl) = fn_bc.direct_leaf_template() {
        assert!(tpl.has_sloppy_global_fallback);
        assert!(
            !tpl.static_active_base,
            "sloppy_global_fallback function must not set static_active_base"
        );
    }
}
