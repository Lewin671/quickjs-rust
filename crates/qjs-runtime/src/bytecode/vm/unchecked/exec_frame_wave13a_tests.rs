//! Wave 13a Miri and runtime regression tests for orthogonal `LAZY_ARGUMENTS`
//! + `HAS_INLINE_CELLS` / `TPL_ONLY_UPVALUE_CAPTURES` frames and Phase-1 helpers.

use super::*;

#[test]
fn wave13a_lazy_arguments_orthogonal_inline_cells_and_phase1_helpers_under_miri() {
    let src = r#"
        function strictMix(a) {
            "use strict";
            let i = 0;
            let total = a;
            let reader = function() { return i + total; };
            while (i < arguments.length) {
                total += arguments[i];
                i++;
            }
            let pre = ++i;
            let post = i--;
            return reader() + ":" + arguments[0] + ":" + arguments.length + ":" + pre + ":" + post;
        }
        function sloppyUncapturedParam(a) {
            let acc = 0;
            let fn = function() { return acc; };
            a = a + 10;
            acc = arguments[0] + arguments[1] + arguments.length;
            return fn() + ":" + a;
        }
        function sloppyCapturedParam(a) {
            let fn = function() { return a; };
            a = 9;
            return fn() + ":" + arguments[0];
        }
        function arrowCapturesArguments(a) {
            return (() => arguments[0] + arguments.length)();
        }
        function demoteLazyAndInlineCells(flag) {
            let k = 10;
            let f = function() { return k; };
            let len = arguments.length;
            if (flag) {
                let obj = arguments;
                k += obj[1];
                return f() + ":" + obj.length;
            }
            return f() + ":" + len;
        }
        function oobFallback() {
            let c = 1;
            let f = () => c;
            return f() + ":" + (arguments[5] === undefined);
        }
        function capturedAssignDst() {
            "use strict";
            let len = 0, first = 0, elem = 0, i = 1, base = 0;
            let readAll = () => len + ":" + first + ":" + elem + ":" + i + ":" + base;
            len = arguments.length;
            first = arguments[0];
            elem = arguments[i];
            base = this.x;
            return readAll();
        }
        strictMix(2, 3, 4)
            + "|" + sloppyUncapturedParam(1, 5)
            + "|" + sloppyCapturedParam(1)
            + "|" + arrowCapturesArguments(8, 9)
            + "|" + demoteLazyAndInlineCells(false, 7)
            + "|" + demoteLazyAndInlineCells(true, 7)
            + "|" + oobFallback(7)
            + "|" + ({ x: 5, f: capturedAssignDst }).f(11, 22);
    "#;
    let (res, _, _) = eval_under_miri(src, 128);
    assert_eq!(
        res.expect("wave13a orthogonal lazy_arguments + inline_cells under Miri"),
        Value::string_from_utf8("14:2:3:4:4|18:11|9:9|10|10:2|17:2|1:true|2:11:22:1:5")
    );
}

#[cfg(not(miri))]
#[test]
fn wave13a_lazy_arguments_oob_preserves_object_prototype_lookup() {
    let out = crate::eval(
        r#"
        Object.prototype[5] = 42;
        function oobFallback() {
            "use strict";
            let c = 1;
            let f = () => c;
            return f() + arguments[5];
        }
        var r = oobFallback(7);
        delete Object.prototype[5];
        r;
        "#,
    );
    assert_eq!(out, Ok(Value::number(43.0)));
}

#[test]
fn wave13a_frame_template_orthogonality_and_t4_lazy_inline_cells_under_miri() {
    let root = minimal_root();
    let src = r#"
        [
            function(a) {
                "use strict";
                let acc = a;
                let g = () => acc;
                let i = 0;
                while (i < arguments.length) {
                    acc += arguments[i];
                    i++;
                }
                return g() + arguments[0];
            },
            function(a) {
                let g = () => a;
                a = 5;
                return g() + arguments[0];
            },
            function(a) {
                return (() => arguments[0])();
            },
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
        vm.run().expect("compile fns")
    };
    let fns = fns_val.as_array().expect("array").to_vec();

    // fn0: strict variadic + capturing closure -> BOTH LAZY_ARGUMENTS & HAS_INLINE_CELLS.
    let f0 = fns[0].as_function().expect("f0");
    let tpl0 = f0
        .bytecode
        .as_deref()
        .expect("bc0")
        .frame_template()
        .expect("tpl0");
    assert!(tpl0.has_lazy_arguments());
    assert!(tpl0.has_inline_cells());
    let plan0 = crate::bytecode::frame_call_plan_if_admitted(f0).expect("f0 admitted");
    assert_ne!(
        plan0 & crate::bytecode::vm_call_fast::PLAN_LAZY_ARGUMENTS,
        0
    );
    assert_ne!(
        plan0 & crate::bytecode::vm_call_fast::PLAN_HAS_INLINE_CELLS,
        0
    );

    // fn1: sloppy mapped parameter captured -> must NOT enable LAZY_ARGUMENTS.
    let f1 = fns[1].as_function().expect("f1");
    let tpl1 = f1
        .bytecode
        .as_deref()
        .expect("bc1")
        .frame_template()
        .expect("tpl1");
    assert!(!tpl1.has_lazy_arguments());

    // fn2: nested arrow captures `arguments` itself -> must NOT enable LAZY_ARGUMENTS.
    let f2 = fns[2].as_function().expect("f2");
    let tpl2 = f2
        .bytecode
        .as_deref()
        .expect("bc2")
        .frame_template()
        .expect("tpl2");
    assert!(!tpl2.has_lazy_arguments());

    // Execute fn0 through T4 shared-stack direct leaf with boundary_depth == 1.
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
    let out = crate::bytecode::eval_shared_stack_direct_leaf(
        fns[0].clone(),
        Value::undefined(),
        None,
        &[Value::number(3.0), Value::number(4.0)],
        &mut runtime,
        plan0,
        false,
    )
    .expect("T4 orthogonal lazy+inline succeeds");
    assert_eq!(out, Value::number(13.0));
    assert_eq!(runtime.active_storage.frames.len(), 1);
    let _ = runtime.active_storage.pop();
    assert!(runtime.active_storage.frames.is_empty());
    assert_eq!(runtime.active_storage.cell_top, 0);
}
