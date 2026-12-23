//! Execution-counter behavior for the unified register VM and explicit heap
//! JS activation stack.

#![cfg(feature = "perf-counters")]

use crate::{Value, counters, eval, reset_counters};

fn counted(source: &str) -> (Value, crate::Counters) {
    reset_counters();
    let value = eval(source).expect("source must evaluate");
    (
        value,
        counters().expect("perf-counters build exposes counters"),
    )
}

#[test]
fn dispatched_opcode_families_partition_the_register_loop() {
    let (_, counters) = counted(
        "function calculate(value) {
             let local = value + 1;
             if (local > 2) { local = local * 3; }
             return { result: local }.result;
         }
         calculate(4);",
    );
    let partitioned = counters.dispatched_load_const_ops
        + counters.dispatched_local_binding_ops
        + counters.dispatched_global_binding_ops
        + counters.dispatched_named_property_ops
        + counters.dispatched_computed_property_ops
        + counters.dispatched_call_construct_ops
        + counters.dispatched_stack_ops
        + counters.dispatched_numeric_ops
        + counters.dispatched_branch_return_ops
        + counters.dispatched_general_ops;
    assert!(counters.executed_ops > 0);
    assert_eq!(partitioned, counters.executed_ops);
    assert!(counters.dispatched_local_binding_ops > 0);
    assert_eq!(
        counters.dispatched_load_local_ops
            + counters.dispatched_store_local_ops
            + counters.dispatched_assign_local_ops,
        counters.dispatched_local_binding_ops
    );
    assert!(counters.dispatched_numeric_ops > 0);
    assert!(counters.dispatched_branch_return_ops > 0);
}

#[test]
fn recursion_reports_one_call_attempt_and_runs_on_single_vm_frame_stack() {
    let (value, counters) = counted(
        "function tree(depth, value) {
             if (depth <= 0) { return value + 1; }
             var left = tree(depth - 1, value);
             var right = tree(depth - 1, value);
             return left + right - (value + 1);
         }
         tree(4, 10);",
    );
    assert_eq!(value, Value::number(11.0));
    assert_eq!(counters.ordinary_call_attempts, 31);
    assert_eq!(counters.same_vm_frame_entries, 31);
    assert_eq!(counters.nested_vm_constructions, 1);
}

#[test]
fn every_call_attempt_is_attributed_to_exactly_one_frame_shape() {
    // A rest array next to an `arguments` object still needs a generic frame.
    let (_, counters) = counted(
        "function leaf(value) { return value + 1; }
         function withBoth(value, ...rest) { return leaf(value) + rest.length + arguments.length; }
         var total = 0;
         for (var i = 0; i < 20; i++) { total += withBoth(i, 1); }
         total;",
    );
    let attributed = counters.direct_leaf_frames + counters.generic_call_frames;
    assert_eq!(
        counters.ordinary_call_attempts, attributed,
        "a bytecode call must be counted as either direct-leaf or generic"
    );
    assert_eq!(counters.direct_leaf_frames, 20);
    assert_eq!(counters.generic_call_frames, 20);
    assert_eq!(counters.same_vm_frame_entries, 40);
    assert_eq!(counters.nested_vm_constructions, 1);

    // Non-simple parameters alone do not: they are slots of a direct frame.
    let (total, parameter_counters) = counted(
        "function leaf(value) { return value + 1; }
         function withRest(value, { step = 1 }, ...rest) { return leaf(value) + step + rest.length; }
         var total = 0;
         for (var i = 0; i < 20; i++) { total += withRest(i, {}, 1, 2); }
         total;",
    );
    assert_eq!(total, Value::number(270.0));
    assert_eq!(parameter_counters.ordinary_call_attempts, 40);
    assert_eq!(parameter_counters.direct_leaf_frames, 40);
    assert_eq!(parameter_counters.generic_call_frames, 0);
    assert_eq!(parameter_counters.same_vm_frame_entries, 40);

    // Stage B2: functions referencing `arguments` now run on `FrameTemplate`
    // via the lazy `arguments` sentinel rather than falling back to generic frames.
    let (args_total, args_counters) = counted(
        "function leaf(value) { return value + 1; }
         function withArgs(value) { return leaf(value) + arguments.length; }
         var total = 0;
         for (var i = 0; i < 20; i++) { total += withArgs(i); }
         total;",
    );
    assert_eq!(args_total, Value::number(230.0));
    assert_eq!(args_counters.ordinary_call_attempts, 40);
    assert_eq!(args_counters.direct_leaf_frames, 40);
    assert_eq!(args_counters.generic_call_frames, 0);
    assert_eq!(args_counters.same_vm_frame_entries, 40);
}

#[test]
fn counted_loop_and_prototype_methods_execute_on_single_vm_without_nested_vms() {
    let (value, loop_counts) = counted(
        "function addOne(value) { return value + 1; }
         var checksum = 0;
         for (var i = 0; i < 5000; i++) { checksum += addOne(i); }
         checksum;",
    );
    assert_eq!(value, Value::number(12_502_500.0));
    assert_eq!(loop_counts.ordinary_call_attempts, 5000);
    assert_eq!(loop_counts.same_vm_frame_entries, 5000);
    assert_eq!(loop_counts.nested_vm_constructions, 1);
    assert_eq!(loop_counts.loop_backedges, 5000);

    let (value, methods) = counted(
        "function Stepper(step) { this.step = step; }
         Stepper.prototype.advance = function (value) { return value + this.step; };
         var pool = [];
         for (var i = 0; i < 4; i++) { pool.push(new Stepper(1)); }
         var checksum = 0;
         for (var j = 0; j < 40; j++) { checksum += pool[j & 3].advance(j); }
         checksum;",
    );
    assert_eq!(value, Value::number(820.0));
    assert_eq!(methods.ordinary_call_attempts, 44);
    assert_eq!(methods.direct_leaf_frames, 44);
    assert_eq!(methods.generic_call_frames, 0);
    assert_eq!(methods.same_vm_frame_entries, 44);
    assert_eq!(methods.nested_vm_constructions, 1);
}

#[test]
fn base_and_derived_class_constructions_push_onto_same_vm_frame_stack() {
    let (base_val, base_counts) = counted(
        "class C { x = 0; y = null; z = 'z'; constructor(a) { this.a = a; } }
         var s = 0;
         for (var i = 0; i < 10; i++) { s += new C(i).a; }
         s;",
    );
    assert_eq!(base_val, Value::number(45.0));
    assert_eq!(base_counts.direct_leaf_frames, 10);
    assert_eq!(base_counts.same_vm_frame_entries, 10);
    assert_eq!(base_counts.nested_vm_constructions, 1);

    let (static_val, static_counts) = counted(
        "class V {
           constructor(x) { this.x = x; }
           static sub(a, b) { return new V(a.x - b.x); }
         }
         var acc = 0;
         for (var i = 0; i < 20; i++) { acc += V.sub(new V(i), new V(1)).x; }
         acc;",
    );
    assert_eq!(static_val, Value::number(170.0));
    assert_eq!(static_counts.generic_call_frames, 0);
    assert_eq!(static_counts.direct_leaf_frames, 80);
    assert_eq!(static_counts.same_vm_frame_entries, 80);
    assert_eq!(static_counts.nested_vm_constructions, 1);
}

#[test]
fn forwarding_builtins_call_apply_and_reflect_route_onto_same_vm_frame_stack() {
    let (value, counters) = counted(
        "function leaf(a, b) { return this.base + a + b; }
         var ctx = { base: 10 };
         var bound = leaf.bind(ctx, 2);
         var a = leaf.call(ctx, 1, 3);
         var b = leaf.apply(ctx, [4, 5]);
         var c = Reflect.apply(leaf, ctx, [6, 7]);
         var d = bound(8);
         a + b + c + d;",
    );
    assert_eq!(value, Value::number(76.0));
    assert_eq!(counters.ordinary_call_attempts, 4);
    assert_eq!(counters.same_vm_frame_entries, 4);
    assert_eq!(counters.nested_vm_constructions, 1);
}

#[test]
fn ordinary_calls_and_proxy_callbacks_run_without_eval_marker_scrubs() {
    let (_, counters) = counted(
        "function inner(value) { return value + 1; }
         function outer(value) { return inner(value) + 1; }
         var total = 0;
         for (var i = 0; i < 30; i++) { total += outer(i); }
         total;",
    );
    assert_eq!(counters.ordinary_call_attempts, 60);
    assert_eq!(counters.call_env_marker_scrubs, 0);

    let (value, counters) = counted(
        "var proxied = new Proxy(function (value) { return value; }, {});
         function caller(value) {
             var captured = value;
             var closure = function () { return captured + eval('0'); };
             return proxied(value) + closure();
         }
         var total = 0;
         for (var i = 0; i < 5; i++) { total += caller(i); }
         total;",
    );
    assert_eq!(value, Value::number(20.0));
    assert_eq!(counters.call_env_marker_scrubs, 0);
}

#[test]
fn direct_eval_reaches_its_typed_caller_scope_and_nested_calls_stay_isolated() {
    let (value, _) = counted(
        "function run(start) {
             var local = start;
             eval('local = local + 41;');
             return local;
         }
         run(1);",
    );
    assert_eq!(value, Value::number(42.0));

    let (value, _) = counted(
        "var probe = 1;
         function plain() { return probe; }
         function withEval() {
             var probe = 100;
             eval('probe = probe + 1;');
             return plain() * 1000 + probe;
         }
         withEval();",
    );
    assert_eq!(value, Value::number(1101.0));
}

#[test]
fn polymorphic_array_and_prototype_hazard_loops_preserve_exact_semantics() {
    let (value, _) = counted(
        "function sum(a) { var t = 0; for (var i = 0; i < a.length; i++) { t = t + a[i]; } return t; }
         var numbers = [1, 2, 3, 4];
         var total = 0;
         for (var k = 0; k < 100; k++) total += sum(numbers);
         total + ':' + sum([1, 2, 'x', 4]);",
    );
    assert_eq!(value, Value::string("1000:3x4".into()));

    let (value, counters) = counted(
        "function f(a, os, k, n) {
             var t = 0, p;
             for (var i = 0; i < n; i++) { t = t + (a[3] | 0); p = os[i]; p[k] = 9; }
             return t;
         }
         var plain = [{}, {}, {}, {}, {}, {}, {}, {}], sum = 0;
         for (var j = 0; j < 50; j++) sum += f(new Array(5), plain, 'x', 8);
         var r = f(new Array(5), [{}, {}, {}, Object.prototype, {}, {}, {}, {}], '3', 8);
         delete Object.prototype[3];
         sum + ':' + r;",
    );
    assert_eq!(value, Value::string("0:36".into()));
    assert_eq!(counters.nested_vm_constructions, 1);
}

#[test]
fn named_operands_link_once_per_body_and_domain() {
    let source = |iterations: u32| {
        format!(
            "function touch(o) {{ try {{ o.count = o.count + 1; }} finally {{}} return o.count; }}
             var o = {{ count: 0 }};
             for (var i = 0; i < {iterations}; i++) touch(o);
             o.count;"
        )
    };
    let (value, few) = counted(&source(3));
    assert_eq!(value, Value::number(3.0));
    let (value, many) = counted(&source(3000));
    assert_eq!(value, Value::number(3000.0));
    assert!(few.named_operand_links > 0);
    assert_eq!(many.named_operand_links, few.named_operand_links);
    assert_eq!(many.property_atoms_created, few.property_atoms_created);
    assert!(many.dispatched_named_property_ops >= 3 * 3000);
}

#[test]
fn fresh_class_chain_links_are_linear_and_existing_cycles_still_checked() {
    let (_, baseline) = counted("0;");
    for count in [32, 64, 128] {
        let (value, counts) = counted(&format!(
            "var Base = class {{}}; var Top = Base; \
             for (var i = 0; i < {count}; i++) Top = class extends Top {{}}; \
             Object.getPrototypeOf(Top) !== Base;"
        ));
        assert_eq!(value, Value::boolean(true));
        assert_eq!(counts.class_constructor_links, count);
        assert_eq!(
            counts.prototype_cycle_visits,
            baseline.prototype_cycle_visits
        );
    }
    let (value, counts) = counted(
        "class Base {} class Mid extends Base {} class Top extends Mid {} \
         var caught = false; try { Object.setPrototypeOf(Base, Top); } \
         catch (e) { caught = e instanceof TypeError; } caught;",
    );
    assert_eq!(value, Value::boolean(true));
    assert!(counts.prototype_cycle_visits >= baseline.prototype_cycle_visits + 3);
}

#[test]
fn unexposed_indexed_calls_do_not_materialize_context_per_entry() {
    for template in [
        "var x=0;function bump(v){x+=v;return x;}function run(n){var s=0;for(var i=0;i<n;i++)s+=bump(1);return s;}run(COUNT);",
        "function mk(){var x=0;return function(v){x+=v;return x;};}function run(n){var bump=mk(),s=0;for(var i=0;i<n;i++)s+=bump(1);return s;}run(COUNT);",
    ] {
        let mut observed = Vec::new();
        for n in [3, 3000] {
            crate::reset_counters();
            crate::eval(&template.replace("COUNT", &n.to_string())).unwrap();
            observed.push(crate::counters().unwrap().indexed_context_materializations);
        }
        assert_eq!(
            observed[0], observed[1],
            "one owner only on real service demand"
        );
        assert!(observed[1] < 10);
    }
}

/// Calls through a bound function take the frame a direct call takes.
#[test]
fn bound_calls_push_direct_frames() {
    let (total, counters) = counted(
        "function add(a, b, c) { return a + b + c; }
         function run(add2) { let total = 0; for (let i = 0; i < 20; i++) { total += add2(i); } return total; }
         run(add.bind(null, 1).bind(null, 2));",
    );
    assert_eq!(total, Value::number(250.0));
    assert_eq!(counters.ordinary_call_attempts, 21);
    assert_eq!(counters.direct_leaf_frames, 21);
    assert_eq!(counters.generic_call_frames, 0);
    assert_eq!(counters.same_vm_frame_entries, 21);
    assert_eq!(counters.nested_vm_constructions, 1);
}

/// `apply` of a dense array or of `arguments` takes the frame a direct call takes.
#[test]
fn applied_lists_push_direct_frames() {
    let (total, counters) = counted(
        "function add(a, b) { return a + b; }
         function forward() { return add.apply(this, arguments); }
         function run(list) {
             let total = 0;
             for (let i = 0; i < 20; i++) { list[0] = i; total += add.apply(null, list) + forward(i, 1); }
             return total;
         }
         run([0, 1]);",
    );
    assert_eq!(total, Value::number(420.0));
    assert_eq!(counters.ordinary_call_attempts, 61);
    assert_eq!(counters.direct_leaf_frames, 61);
    assert_eq!(counters.generic_call_frames, 0);
    assert_eq!(counters.nested_vm_constructions, 1);
}

/// Accessors run on frames of the VM that uses the property, except where the
/// opcode still has work to do with the result.
#[test]
fn accessors_push_direct_frames() {
    let run = |body: &str| {
        let (_, counters) = counted(&format!(
            "class O {{ get x() {{ return this.v; }} set x(v) {{ this.v = v; }} }}
             function run(o) {{ var captured = 0; var read = () => captured; let s = 0;
                 for (let i = 0; i < 20; i++) {{ {body} }} return s + read(); }}
             run(new O());"
        ));
        assert_eq!(counters.generic_call_frames, 0, "{body}");
        (
            counters.direct_leaf_frames - 3,
            counters.nested_vm_constructions,
        )
    };
    assert_eq!(run("o.x = i; s += o.x;"), (40, 1));
    let (frames, nested) = run("s = (o.x = i);");
    assert_eq!(frames, 20);
    assert!(nested >= 1);
}

/// A method that uses `super` needs its receiver and home object, which a
/// direct frame already has.
#[test]
fn super_methods_run_on_direct_frames() {
    let (total, counters) = counted(
        "class A { m(v) { return v + 1; } get g() { return 1; } }
         class B extends A { m(v) { return super.m(v) + super.g; } }
         function run(o) { let total = 0; for (let i = 0; i < 20; i++) { total += o.m(i); } return total; }
         run(Object.create(B.prototype));",
    );
    assert_eq!(total, Value::number(230.0));
    assert_eq!(counters.direct_leaf_frames, 61);
    assert_eq!(counters.generic_call_frames, 0);
    assert_eq!(counters.nested_vm_constructions, 1);
}

/// `super(...)` runs an admitted base constructor on a direct frame. The
/// derived constructor itself still needs a prepared one: its `this` starts
/// uninitialised.
#[test]
fn parent_constructors_run_on_direct_frames() {
    let (total, counters) = counted(
        "class A { p = 1; constructor(v) { this.v = v + this.p; this.t = new.target; } }
         class B extends A { constructor(v) { super(v); } }
         function run() { let total = 0; for (let i = 0; i < 20; i++) { let b = new B(i); total += b.v + (b.t === B); } return total; }
         run();",
    );
    assert_eq!(total, Value::number(230.0));
    assert_eq!(counters.direct_leaf_frames, 21);
    assert_eq!(counters.generic_call_frames, 20);
}

#[test]
fn indirect_calls_and_member_functions_stay_in_the_dispatch_segment() {
    // One iteration must not add an exit, whatever the first ones cost.
    let setup = "'use strict';
         function add(a, b) { return a + b; }
         const bound = add.bind(null, 1), list = [1, 2], self = {};
         function own(a, b) { return add.apply(null, arguments); }
         class A { constructor() { this.v = 1; } m(a) { return a; } get g() { return this.v; } set s(x) { this.v = x; } }
         class B extends A {
             #f = 1; get #g() { return this.#f; } #m(a) { return a; }
             up(a) { return super.m(a); } read() { return super.g; }
             hidden(a) { this.#f = a; return this.#g + this.#m(a); }
         }
         const o = new B();";
    for form in [
        "bound(i)",
        "add.call(self, i, 1)",
        "add.apply(self, list)",
        "Reflect.apply(add, self, list)",
        "own(i, 1)",
        "o.g",
        "(o.s = i)",
        "o.up(i)",
        "o.read()",
        "o.hidden(i)",
    ] {
        let exits = |iterations: usize| {
            let (_, counters) = counted(&format!(
                "{setup} (function (n) {{ let r; for (let i = 0; i < n; i++) {{ r = {form}; }} return r; }})({iterations});"
            ));
            counters.fast_segment_miss_exits
        };
        assert_eq!(exits(40), exits(20), "{form}");
    }
}
