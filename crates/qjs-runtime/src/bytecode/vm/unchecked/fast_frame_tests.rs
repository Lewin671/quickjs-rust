//! Unit and Miri tests for [`super`] (`fast_frame`), verifying branded
//! segment entry, lazy materialization, buffer growth (Invariant 7),
//! borrowed-callee overwrite parity (Amendment 2), owned `fast_actives`,
//! and S14.3 widening.

use super::*;
use crate::bytecode::frame_bank::CLEAN_SIMPLE;
use crate::context::HostRoot;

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
            crate::bytecode::frame_bank::ROOT_FULL_ENV,
        )
        .expect("push root frame");
    let mut vm_active = ActiveFrameCache::default();
    let js_frames = Cell::new(1);
    let interrupt_state = Cell::new(0);

    struct Depth0Probe;
    impl<'r, 'c> FastSegmentRunner<'r, 'c> for Depth0Probe {
        type Output = (usize, SegmentTag, RegInst, usize);
        fn run<'s>(
            self,
            ctx: &FastCtx<'c>,
            frame: FrameRef<'s, 'c>,
            regs: RegWindow<'s, 'r>,
            active: ActiveRef<'s, 'c>,
            entry_pc: Pc<'s>,
        ) -> Self::Output {
            assert!(frame.is_root());
            assert_eq!(ctx.fast_depth(frame), 0);
            // Depth 0 must yield ActiveAccess::Unique and mutate vm_active cleanly.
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

    let (pc, tag, _, depth) = enter_fast_segment(
        &mut storage,
        0,
        &mut vm_active,
        Some(&bc),
        Some(&root.activation),
        true,
        &js_frames,
        64,
        &interrupt_state,
        true,
        Depth0Probe,
    );
    assert_eq!(pc, 0);
    assert_eq!(tag, SegmentTag::Miss);
    assert_eq!(depth, 0);
    assert_eq!(vm_active.local_init_mask, 0x55);
}

#[test]
fn materialize_fast_frames_clones_borrowed_callee_and_sets_pcs_under_miri() {
    let mut root = minimal_root();
    let program = qjs_parser::parse_script("function f(x) { return x + 1; } f;").expect("parse");
    let bc = crate::compile_script(&program).expect("compile");
    let func_val = crate::bytecode::eval_bytecode_in_realm(
        &bc,
        root.activation.realm(),
        &mut root.runtime,
        None,
    )
    .expect("eval");
    let func = func_val.as_function().expect("function");
    let callee_bc = func.bytecode.as_deref().expect("bytecode");
    let tpl = callee_bc.direct_leaf_template().expect("tpl");

    let mut storage = FrameStorage::default();
    storage
        .push(
            Value::undefined(),
            Value::undefined(),
            None,
            4,
            0,
            NO_REG,
            CLEAN_SIMPLE,
        )
        .expect("push depth0");
    let needed = PREFIX + 4 + PREFIX + usize::from(tpl.num_registers);
    storage.reserve(needed).expect("reserve");
    let d0_base = storage.frames[0].service.base as usize;
    storage.registers[d0_base] = func_val.clone();
    let d1_base = d0_base + 4 + PREFIX;

    storage.fast_frames.resize(4, FastFrame::zeroed());
    let d0_code = bc.reg_code.insts.as_ptr();
    let d1_code = callee_bc.reg_code.insts.as_ptr();
    // SAFETY: `d0_base`, `d1_base` are within `storage.registers` and `bc.reg_code.insts.len() >= 2`.
    let (d0_regs_ptr, d1_regs_ptr, d0_callee_ptr, d0_resume_pc) = unsafe {
        (
            storage.registers.as_mut_ptr().add(d0_base),
            storage.registers.as_mut_ptr().add(d1_base),
            storage.registers.as_ptr().add(d0_base),
            d0_code.add(1),
        )
    };
    storage.fast_frames[0] = FastFrame {
        regs_ptr: d0_regs_ptr,
        active_ptr: std::ptr::null_mut(),
        resume_pc: d0_resume_pc,
        bytecode: &bc,
        realm: root.activation.realm(),
        header: &storage.frames[0],
        root_env: &root.activation,
        callee_val_ptr: std::ptr::null(),
        regs_base_idx: d0_base as u32,
        callee_source_slot: 0,
        header_flags: CLEAN_SIMPLE,
        argc: 0,
        written_ranges: [(0, 0), (0, 0)],
        width: 4,
        dst: NO_REG,
        written_range_count: 0,
        fast_flags: FAST_IS_ROOT | FAST_OWNED_ACTIVE | FAST_DEPTH_ZERO,
    };
    storage.fast_frames[1] = FastFrame {
        regs_ptr: d1_regs_ptr,
        active_ptr: std::ptr::from_ref(&tpl.clean_active).cast_mut(),
        resume_pc: d1_code,
        bytecode: callee_bc,
        realm: func.creation_realm(),
        header: std::ptr::null(),
        root_env: std::ptr::null(),
        callee_val_ptr: d0_callee_ptr,
        regs_base_idx: d1_base as u32,
        callee_source_slot: d0_base as u32,
        header_flags: CLEAN_SIMPLE,
        argc: 1,
        written_ranges: tpl.written_ranges_inline,
        width: tpl.num_registers,
        dst: 2,
        written_range_count: tpl.written_range_count,
        fast_flags: FAST_BORROWED_CALLEE,
    };

    let mut vm_active = ActiveFrameCache::default();
    materialize_fast_frames(&mut storage, 0, 1, 0, &mut vm_active);

    assert_eq!(storage.frames.len(), 2);
    assert_eq!(storage.frames[0].pc, 1);
    assert_eq!(storage.frames[1].pc, 0);
    assert_eq!(storage.frames[1].dst, 2);
    assert!(storage.registers[d1_base - PREFIX].as_function().is_some());
    assert_eq!(vm_active.local_init_mask, tpl.clean_active.local_init_mask);
    // Clean up registers before dropping storage.
    storage.unwind();
}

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

#[test]
fn fast_chain_growth_self_overwrite_and_all_trampolines_under_miri() {
    let root = minimal_root();
    // Pre-size registers tightly before entering to force mid-chain register headroom growth
    // alongside mid-chain `fast_frames` growth past the initial 32-entry buffer (Amendment 1).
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
            // 1. CallLocal (borrowed local) + f = f() self-overwrite (Amendment 2).
            var f = function(v) { return { out: v + 5 }; };
            f = f(10);
            var r1 = f.out;

            // 2. CallGlobal (0/1/2 args) + Call (extra args discarded, missing args undefined).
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

            // 4. Deep recursion past 32 fast_frames AND calling wideCallee at depth > 64
            //    (forces both `fast_frames` and `registers` Vec growth outside 'segment, Amendment 1).
            var wide = wideCallee;
            function rec(selfFn, wideFn, n) {
                if (n <= 0) return wideFn(4);
                return 1 + selfFn(selfFn, wideFn, n - 1);
            }
            var warmup = rec(rec, wide, 1);
            var first72 = rec(rec, wide, 72);
            var r4 = rec(rec, wide, 72) + (first72 - 112) + (warmup - 41);

            // 5. Nested fast chain throw + finally unwind.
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
    let program = qjs_parser::parse_script(src).expect("parse");
    let bc = crate::compile_script(&program).expect("compile");
    let (mut runtime, activation) = root.into_parts();
    // Miri assigns independent synthetic addresses to each stack allocation,
    // so `anchor.abs_diff(current_stack_addr())` is meaningless under Miri.
    #[cfg(miri)]
    {
        runtime.stack_policy = std::rc::Rc::new(crate::stack_policy::StackPolicy::new(
            crate::RuntimeOptions {
                native_stack_bytes: usize::MAX,
                ..crate::RuntimeOptions::default()
            },
        ));
    }
    let mut vm = crate::bytecode::vm::Vm::new(&bc, &mut runtime, activation).expect("vm");
    let out = vm.run().expect("eval");
    assert_eq!(
        out,
        Value::string_from_utf8("15;17;10|object:8;112;inner,nested")
    );
    let fast_enabled = !vm.runtime.binding_debug.forcing() && !vm.runtime.active_storage.poison;
    let ff_len = vm.runtime.active_storage.fast_frames.len();
    let reg_len = vm.runtime.active_storage.registers.len();
    drop(vm);
    if fast_enabled {
        assert!(
            ff_len > 32,
            "expected fast_frames to grow past initial 32 during depth-72 recursion, got {ff_len}"
        );
        assert!(
            reg_len > 256,
            "expected registers to grow past initial headroom, got {reg_len}"
        );
    }
}

#[test]
fn s143_widening_owned_actives_upvalues_and_global_call_under_miri() {
    let root = minimal_root();
    let src = r#"
        // 1. Top-level global-root script caller (`HAS_GLOBAL_ROOT` local_global_caches)
        //    calling a recursive function with `realm_upvalue_slots != 0` and `let`/TDZ.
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

        // 2. DIRECT_MUTABLE_UPVALUES + ClearLocal + deep owned fast_actives growth past 32.
        function testWidened() {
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

            // 3. Strict `this = undefined` on plain Call / CallLocal, and `this === arr` on CallResolved.
            function strictThis(x) {
                "use strict";
                return (this === undefined ? 10 : 0) + x;
            }
            let arr = [strictThis];
            let rStrict = strictThis(2) + (0, strictThis)(3) + arr[0](4);

            // 4. Mid-chain materialization of a `let`/TDZ frame with live mutated `fast_actives`.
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

            // 5. Dynamic string-key SetProp/GetProp, captured JumpIfFalse, LoadLocalOrUndefined,
            //    and zero-capture NewFunction created inside a fast frame.
            let flag = true;
            let dict = {};
            function dictStep(k, v) {
                let cur = dict[k];
                if (flag) {
                    dict[k] = cur === undefined ? v : cur + v;
                }
                let mk = function(z) { return z * 2; };
                return dict[k] + mk(1);
            }
            let rDict = dictStep("a", 3) + dictStep("a", 4) + dictStep("b", 5);
            return rMut + "|" + rStrict + "|" + rCaught + "|" + rDict;
        }
        // 6. Top-level hoisted function reassigned mid-loop (`realm_binding_slots` guard).
        function topStep(x) { return x + 1; }
        var topReassign = 0;
        for (var j = 0; j < 4; j++) {
            if (j === 2) topStep = function(x) { return x + 10; };
            topReassign += topStep(j);
        }
        topSum + ";" + testWidened() + ";" + topReassign;
    "#;
    let program = qjs_parser::parse_script(src).expect("parse");
    let bc = crate::compile_script(&program).expect("compile");
    let (mut runtime, activation) = root.into_parts();
    #[cfg(miri)]
    {
        runtime.stack_policy = std::rc::Rc::new(crate::stack_policy::StackPolicy::new(
            crate::RuntimeOptions {
                native_stack_bytes: usize::MAX,
                ..crate::RuntimeOptions::default()
            },
        ));
    }
    let mut vm = crate::bytecode::vm::Vm::new(&bc, &mut runtime, activation).expect("vm");
    let out = vm.run().expect("eval");
    assert_eq!(out, Value::string_from_utf8("10;144|29|0|21;28"));
    if !vm.runtime.binding_debug.forcing() && !vm.runtime.active_storage.poison {
        assert!(
            vm.runtime.active_storage.fast_actives.len() > 32,
            "expected fast_actives to grow alongside fast_frames past initial 32"
        );
    }
}

#[test]
fn end_to_end_run_frame_dispatch_chain_materialize_and_fast_return_under_miri() {
    let root = minimal_root();
    let src = r#"
        function gLeaf(a, b) { return a * 3 + b; }
        function Ctor(v) { this.v = v; }
        function driver() {
            let captured = 5;
            function addCap(x) { return x + captured; }
            function matThenFast(n) {
                let before = gLeaf(n, 1);
                let mid = n === 1 ? (new Ctor(before)).v : matThenFast(n - 1);
                return addCap(mid);
            }
            let obj = { k: 2, m(x) { return this.k + addCap(x); } };
            let selfFn = function(x) { return x + 100; };
            selfFn = selfFn(7);
            let caught = 0;
            try {
                (function outer(k) {
                    if (k === 0) throw 42;
                    return outer(k - 1);
                })(3);
            } catch (e) {
                caught = e;
            }
            return matThenFast(2) + "|" + obj.m(4) + "|" + selfFn + "|" + caught;
        }
        driver();
    "#;
    let program = qjs_parser::parse_script(src).expect("parse");
    let bc = crate::compile_script(&program).expect("compile");
    let (mut runtime, activation) = root.into_parts();
    #[cfg(miri)]
    {
        runtime.stack_policy = std::rc::Rc::new(crate::stack_policy::StackPolicy::new(
            crate::RuntimeOptions {
                native_stack_bytes: usize::MAX,
                ..crate::RuntimeOptions::default()
            },
        ));
    }
    let mut vm = crate::bytecode::vm::Vm::new(&bc, &mut runtime, activation).expect("vm");
    let out = vm.run().expect("eval");
    assert_eq!(out, Value::string_from_utf8("14|11|107|42"));
}

#[test]
fn s153_fast_fn_proto_call_and_aliasing_under_miri() {
    let atoms = crate::property::atom::AtomDomain::new();
    let global_obj = crate::ObjectRef::new(std::collections::HashMap::new(), &atoms);
    let mut values = std::collections::HashMap::new();
    values.insert(
        crate::GLOBAL_THIS_BINDING.into(),
        Value::object(global_obj.clone()),
    );
    values.insert("undefined".into(), Value::undefined());
    let realm = crate::context::new_realm_sharing_atoms(values, atoms);
    let fn_call = Value::function(crate::Function::new_native(
        Some("call"),
        1,
        crate::NativeFunction::FunctionPrototypeCall,
        false,
        &realm,
    ));
    global_obj.define_property(
        "fnCall".to_owned(),
        crate::Property::data(fn_call, true, true, true),
    );
    let root = HostRoot::new(realm);

    let src = r#"
        function strictThis(a, b) {
            "use strict";
            return (this === null ? "null" : typeof this) + ":" + a + ":" + b;
        }
        function sloppyObj(a, b) {
            return this.v + a + b;
        }
        function noThis(a, b) {
            return a * 10 + (b === undefined ? 0 : b);
        }
        function strictRecurse(n) {
            "use strict";
            if (n <= 0) throw "boom:" + this;
            return strictRecurse.call(this, n - 1);
        }
        strictThis.call = this.fnCall;
        sloppyObj.call = this.fnCall;
        noThis.call = this.fnCall;
        strictRecurse.call = this.fnCall;

        function driver() {
            // Warm up fast_call_kind once each (1st call populates cache), then repeat in-dispatch.
            let rStrict = "";
            let rSloppy = 0;
            let rNoThis = 0;
            let rZero = "";
            let rExcess = 0;
            for (let i = 0; i < 3; i++) {
                rStrict = strictThis.call(null, 1, 2) + "," + strictThis.call(7, 3, 4);
                rSloppy = sloppyObj.call({ v: 10 }, 2, 3);
                rNoThis = noThis.call(null, 4, 5);
                rZero = strictThis.call();
                rExcess = noThis.call(undefined, 6, 7, 8, 9);
            }
            // Aliasing: x = fn.call(x, ...)
            let x = { v: 20 };
            x = sloppyObj.call(x, 1, 2);
            // Deep fast fn.call chain throwing -> triggers materialize_fast_frames.
            let caught = "";
            try {
                strictRecurse.call(42, 4);
            } catch (e) {
                caught = e;
            }
            return rStrict + "|" + rSloppy + "|" + rNoThis + "|" + rZero + "|" + rExcess + "|" + x + "|" + caught;
        }
        driver();
    "#;
    let program = qjs_parser::parse_script(src).expect("parse");
    let bc = crate::compile_script(&program).expect("compile");
    let (mut runtime, activation) = root.into_parts();
    #[cfg(miri)]
    {
        runtime.stack_policy = std::rc::Rc::new(crate::stack_policy::StackPolicy::new(
            crate::RuntimeOptions {
                native_stack_bytes: usize::MAX,
                ..crate::RuntimeOptions::default()
            },
        ));
    }
    let mut vm = crate::bytecode::vm::Vm::new(&bc, &mut runtime, activation).expect("vm");
    let out = vm.run().expect("eval");
    assert_eq!(
        out,
        Value::string_from_utf8(
            "null:1:2,number:3:4|15|45|undefined:undefined:undefined|67|23|boom:42"
        )
    );
}

#[cfg(not(miri))]
#[test]
fn s153_fast_fn_proto_call_sloppy_fallback_and_stack_parity() {
    assert_eq!(
        crate::eval(
            r#"
            function sloppyThis() { return this === globalThis ? "global" : typeof this; }
            function sloppyBox() { return typeof this + ":" + this.valueOf(); }
            function strictThis() { "use strict"; return this === null ? "null" : typeof this; }
            function boomCall(n) {
                if (n <= 0) throw new RangeError("call-boom");
                return boomCall.call(this, n - 1);
            }
            function boomDirect(n) {
                if (n <= 0) throw new RangeError("direct-boom");
                return boomDirect(n - 1);
            }
            function run() {
                let s1 = "", s2 = "", s3 = "", s4 = "", s5 = "";
                for (let i = 0; i < 3; i++) {
                    s1 = sloppyThis.call();
                    s2 = sloppyThis.call(null);
                    s3 = sloppyBox.call(9);
                    s4 = strictThis.call(null);
                    s5 = strictThis.call(9);
                }
                let callErr = "";
                let directErr = "";
                try { boomCall.call({}, 4); } catch (e) { callErr = e.name + ":" + e.message; }
                try { boomDirect(4); } catch (e) { directErr = e.name + ":" + e.message; }
                return [s1, s2, s3, s4, s5, callErr, directErr].join("|");
            }
            run();
            "#
        ),
        Ok(Value::string_from_utf8(
            "global|global|object:9|null|number|RangeError:call-boom|RangeError:direct-boom"
        ))
    );
}
