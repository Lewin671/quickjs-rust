use crate::bytecode::compiler::compile_script;

#[test]
fn native_argument_borrows_preserve_reusable_register_capacity() {
    let script = qjs_parser::parse_script(&"Math.max(1, 2);".repeat(40)).unwrap();
    let code = compile_script(&script).unwrap();
    let (mut runtime, activation) = crate::context::HostRoot::script().into_parts();
    let creation = activation.creation_context();
    for _ in 0..2 {
        let activation = crate::context::ActivationContext::new(
            creation.clone(),
            crate::context::ExecutionMode::Script,
        );
        let mut vm = crate::bytecode::vm::Vm::new(&code, &mut runtime, activation).unwrap();
        assert_eq!(vm.run().unwrap(), crate::Value::number(2.0));
        drop(vm);
        let storage = runtime.frame_stacks.take(false);
        assert!(
            storage.registers.capacity() > 0,
            "native return discarded the caller's reusable stack storage"
        );
        runtime.frame_stacks.put(storage);
    }
}

#[test]
fn mutable_upvalue_direct_leaf_closures_update_shared_cells_and_preserve_errors() {
    assert_eq!(
        crate::eval(
            "function runLet() {\
                 let acc = 0;\
                 const add = (x, y) => { acc += x + y; return acc; };\
                 let last = 0;\
                 for (let i = 0; i < 1000; i++) { last = add(i, 1); }\
                 return acc + ':' + last;\
             }\
             function runVarAndMethod() {\
                 var total = 0;\
                 var obj = { step: 2, bump(v) { total += v + this.step; return total; } };\
                 for (var i = 0; i < 1000; i++) { obj.bump(i); }\
                 return total;\
             }\
             runLet() + '|' + runVarAndMethod();"
        ),
        Ok(crate::Value::string("500500:500500|501500".into()))
    );

    // TDZ on uninitialized outer `let` capture (both read and write).
    assert_eq!(
        crate::eval(
            "function checkTdz() {\
                 const readUninit = () => late;\
                 const writeUninit = () => { late = 9; };\
                 let rErr = false, wErr = false;\
                 try { readUninit(); } catch (e) { rErr = e instanceof ReferenceError; }\
                 try { writeUninit(); } catch (e) { wErr = e instanceof ReferenceError; }\
                 let late = 4;\
                 writeUninit();\
                 return rErr + ':' + wErr + ':' + readUninit();\
             }\
             checkTdz();"
        ),
        Ok(crate::Value::string("true:true:9".into()))
    );

    // `const` capture throws TypeError on write while leaving binding intact.
    assert_eq!(
        crate::eval(
            "function checkConst() {\
                 const fixed = 42;\
                 const mutate = (v) => { fixed = v; };\
                 let threw = false;\
                 try { mutate(99); } catch (e) { threw = e instanceof TypeError; }\
                 return threw + ':' + fixed;\
             }\
             checkConst();"
        ),
        Ok(crate::Value::string("true:42".into()))
    );

    // Stack-overflow unwinds cleanly and leaves subsequent calls functional.
    assert_eq!(
        crate::eval(
            "function checkOverflow() {\
                 let depth = 0;\
                 const dive = (a, b) => { depth += 1; return dive(a, b) + 1; };\
                 let caught = false;\
                 try { dive({ a: 1 }, { b: 2 }); } catch (e) { caught = e instanceof RangeError; }\
                 const after = ((x) => { depth += x; return depth; })(5);\
                 return caught && depth > 100 && after === depth;\
             }\
             checkOverflow();"
        ),
        Ok(crate::Value::boolean(true))
    );
}

#[cfg(feature = "perf-counters")]
#[test]
fn mutable_upvalue_closures_take_direct_leaf_frames_and_local_reg_pool() {
    crate::reset_counters();
    let val = crate::eval(
        "function driver() {\
             let acc = 0;\
             const add = (x, y) => { acc += x + y; return acc; };\
             for (let i = 0; i < 1000; i++) { add(i, 1); }\
             return acc;\
         }\
         driver();",
    )
    .unwrap();
    assert_eq!(val, crate::Value::number(500_500.0));
    let c = crate::counters().unwrap();
    // `driver` creates a capturing closure (1 generic frame); all 1,000 `add`
    // invocations enter as mutable-upvalue direct-leaf frames.
    assert_eq!(
        c.generic_call_frames, 1,
        "expected only driver generic: {c:?}"
    );
    assert_eq!(c.direct_leaf_frames, 1000);
    assert_eq!(c.local_slot_pool_requests, 1002);
    assert!(
        c.local_slot_allocations <= 3,
        "FrameStorage should reuse register storage without re-allocating: {}",
        c.local_slot_allocations
    );
}

/// Pattern and rest parameters are ordinary slots, so such functions are pushed
/// on clean frames; a rest parameter asks for the raw arguments behind it. Only
/// a function that needs both a rest array and an `arguments` object is not.
#[test]
fn pattern_and_rest_functions_take_clean_frames() {
    use crate::bytecode::vm_call_fast::{
        PLAN_CLEAN_SIMPLE, PLAN_HAS_INLINE_CELLS, PLAN_IN_DISPATCH, PLAN_LAZY_ARGUMENTS,
        frame_call_plan_if_admitted,
    };
    let plan = |source: &str| {
        let value = crate::eval(&format!("({source})")).expect("function");
        frame_call_plan_if_admitted(value.as_function().expect("function"))
    };
    let clean = PLAN_CLEAN_SIMPLE | PLAN_IN_DISPATCH;
    for (source, raw, cells) in [
        (
            "function ({ a, b = a }, [c]) { return a + b + c }",
            false,
            false,
        ),
        (
            "function (a = 1, { b } = {}) { return a + b }",
            false,
            false,
        ),
        ("function ({ a }) { return () => a }", false, true),
        ("function (...r) { return r }", true, false),
        ("(a, ...[b, c]) => a + b + c", true, false),
        ("function (a, ...r) { return () => r }", true, true),
    ] {
        let plan = plan(source).unwrap_or_else(|| panic!("not admitted: {source}"));
        assert_eq!(plan & clean, clean, "{source}");
        assert_eq!(plan & PLAN_LAZY_ARGUMENTS != 0, raw, "{source}");
        assert_eq!(plan & PLAN_HAS_INLINE_CELLS != 0, cells, "{source}");
    }
    assert!(plan("function (...r) { return arguments.length + r.length }").is_none());
}

/// A `PLAN_LAZY_ARGUMENTS` frame stages raw arguments after `num_registers`
/// within `ExecFrame::width` (`u16`), so admission must reject argument counts
/// that would overflow `u16::MAX` and let callers fall back to general setup.
#[test]
fn lazy_argument_plans_reject_argument_counts_exceeding_frame_width() {
    use crate::bytecode::{frame_call_plan_if_admitted, frame_construct_plan_if_admitted};

    let func_of = |source: &str| {
        let value = crate::eval(&format!("({source})")).expect("function");
        let func = value.as_function().expect("function").clone();
        let num_regs = usize::from(
            func.bytecode
                .as_deref()
                .expect("bytecode")
                .frame_template()
                .expect("frame template")
                .num_registers,
        );
        (func, num_regs)
    };

    for source in [
        "function (...r) { return r.length }",
        "function () { return arguments.length }",
    ] {
        let (func, num_regs) = func_of(source);
        let max_argc = usize::from(u16::MAX) - num_regs;
        assert!(
            frame_call_plan_if_admitted(&func, max_argc).is_some(),
            "{source}"
        );
        assert!(
            frame_call_plan_if_admitted(&func, max_argc + 1).is_none(),
            "{source}"
        );
        assert!(
            frame_call_plan_if_admitted(&func, usize::MAX).is_none(),
            "{source}"
        );
        assert!(
            frame_construct_plan_if_admitted(&func, max_argc).is_some(),
            "{source}"
        );
        assert!(
            frame_construct_plan_if_admitted(&func, max_argc + 1).is_none(),
            "{source}"
        );
        assert!(
            frame_construct_plan_if_admitted(&func, usize::MAX).is_none(),
            "{source}"
        );
    }

    let (class_ctor, class_regs) = func_of("class { constructor(...r) { this.len = r.length } }");
    let max_class_argc = usize::from(u16::MAX) - class_regs;
    assert!(frame_construct_plan_if_admitted(&class_ctor, max_class_argc).is_some());
    assert!(frame_construct_plan_if_admitted(&class_ctor, max_class_argc + 1).is_none());
    assert!(frame_construct_plan_if_admitted(&class_ctor, usize::MAX).is_none());

    let (plain, _) = func_of("function (a) { return a }");
    assert!(frame_call_plan_if_admitted(&plain, usize::from(u16::MAX) + 10).is_some());
}
