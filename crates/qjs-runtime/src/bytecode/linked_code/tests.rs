use std::rc::Rc;

use qjs_parser::{parse_module, parse_script};

use super::{LinkedName, MAX_FOREIGN_LINKS, PropertyNameId};
use crate::Value;
use crate::bytecode::compile_script;
use crate::bytecode::ir::Bytecode;
use crate::bytecode::vm::Vm;
use crate::property::atom::AtomDomain;

fn compile(source: &str) -> Bytecode {
    compile_script(&parse_script(source).expect("parses")).expect("compiles")
}

fn named_operands(bytecode: &Bytecode) -> Vec<(Rc<str>, PropertyNameId)> {
    bytecode
        .reg_code
        .named_get_sites
        .iter()
        .map(|site| (Rc::clone(&site.key), site.name))
        .chain(
            bytecode
                .reg_code
                .named_set_sites
                .iter()
                .map(|site| (Rc::clone(&site.key), site.name)),
        )
        .collect()
}

fn nested_function_bytecode(bytecode: &Bytecode) -> Rc<Bytecode> {
    Rc::clone(
        &bytecode
            .reg_code
            .functions
            .first()
            .expect("a nested function")
            .bytecode,
    )
}

/// Runs `source` as an independent root and returns its completion value and
/// how many atoms its domain created.
fn run_counting_atoms(source: &str) -> (Value, u64) {
    let bytecode = compile(source);
    let (mut vm_services, vm_activation) = crate::context::HostRoot::script().into_parts();
    let mut vm = Vm::new(&bytecode, &mut vm_services, vm_activation).expect("root frame");
    let value = vm.run().expect("runs");
    let created = vm.realm().atoms().created_count();
    (value, created)
}

#[test]
fn the_pool_holds_each_distinct_name_once() {
    let bytecode = compile("var o = {}, p = {}; o.a; o.b = 1; o.a = 2; p.a; p['c'];");
    let pool = bytecode.property_name_pool();
    let mut names: Vec<&str> = pool.iter().map(AsRef::as_ref).collect();
    names.sort_unstable();
    assert_eq!(names, ["a", "b"]);
    for (key, name) in named_operands(&bytecode) {
        assert_ne!(name, PropertyNameId::UNASSIGNED);
        assert_eq!(pool[name.index()].as_ref(), key.as_ref());
    }
}

#[test]
fn a_body_links_once_per_domain() {
    let bytecode = compile("var o = {}; o.x = 1; o.y = o.x;");
    let domain = AtomDomain::new();
    let operands = named_operands(&bytecode);
    for (key, name) in &operands {
        let atom = bytecode
            .linked_property_name(&domain, *name)
            .expect("links");
        assert!(matches!(atom, LinkedName::Primary(_)));
        assert!(atom.belongs_to(&domain));
        assert!(atom.js_string().eq_str(key.as_ref()));
    }
    let created = domain.created_count();
    assert_eq!(created, 2);
    for _ in 0..100 {
        for (_, name) in &operands {
            bytecode
                .linked_property_name(&domain, *name)
                .expect("links");
        }
    }
    assert_eq!(
        domain.created_count(),
        created,
        "dispatch must not re-intern"
    );
    assert_eq!(bytecode.linked_domain_count(), 1);
}

#[test]
fn a_foreign_domain_reinterns_by_content() {
    let bytecode = compile("var o = {}; o.x = 1; o.x;");
    let (_, name) = named_operands(&bytecode)[0].clone();
    let home = AtomDomain::new();
    let foreign = AtomDomain::new();
    let home_atom = bytecode
        .linked_property_name(&home, name)
        .expect("links")
        .clone();
    let foreign_atom = bytecode
        .linked_property_name(&foreign, name)
        .expect("links");
    assert!(matches!(foreign_atom, LinkedName::Foreign(_)));
    assert!(foreign_atom.belongs_to(&foreign));
    assert!(!foreign_atom.belongs_to(&home));
    assert_ne!(*foreign_atom, home_atom);
    assert!(foreign_atom.js_string().eq_str("x"));
    drop(foreign_atom);
    // Both links stay cached: neither domain interns again.
    for _ in 0..10 {
        assert!(
            bytecode
                .linked_property_name(&home, name)
                .expect("links")
                .belongs_to(&home)
        );
        assert!(
            bytecode
                .linked_property_name(&foreign, name)
                .expect("links")
                .belongs_to(&foreign)
        );
    }
    assert_eq!(home.created_count(), 1);
    assert_eq!(foreign.created_count(), 1);
    assert_eq!(bytecode.linked_domain_count(), 2);
}

#[test]
fn a_dead_domain_is_never_matched_and_its_links_are_bounded() {
    let bytecode = compile("var o = {}; o.x;");
    let (_, name) = named_operands(&bytecode)[0].clone();
    {
        let first = AtomDomain::new();
        bytecode.linked_property_name(&first, name).expect("links");
    }
    for _ in 0..(3 * MAX_FOREIGN_LINKS) {
        let later = AtomDomain::new();
        let atom = bytecode.linked_property_name(&later, name).expect("links");
        assert!(atom.belongs_to(&later));
        assert_eq!(later.created_count(), 1);
    }
    assert!(bytecode.linked_domain_count() <= 1 + MAX_FOREIGN_LINKS);
}

#[test]
fn function_and_module_bodies_carry_their_own_pools() {
    let script = compile("function f(o) { return o.inner; } f({ inner: 1 }).outer;");
    let nested = nested_function_bytecode(&script);
    assert_eq!(
        script
            .property_name_pool()
            .iter()
            .map(AsRef::as_ref)
            .collect::<Vec<_>>(),
        ["outer"]
    );
    assert_eq!(
        nested
            .property_name_pool()
            .iter()
            .map(AsRef::as_ref)
            .collect::<Vec<_>>(),
        ["inner"]
    );
    let module = crate::bytecode::compile_module(
        &parse_module("const o = { m: 1 }; const v = o.m;").expect("parses"),
    )
    .expect("compiles");
    assert_eq!(
        module
            .property_name_pool()
            .iter()
            .map(AsRef::as_ref)
            .collect::<Vec<_>>(),
        ["m"]
    );
}

#[test]
fn steady_state_named_access_creates_no_atoms() {
    let source = |iterations: u32| {
        format!(
            "var o = {{ a: 1 }}; var total = 0;
             for (var i = 0; i < {iterations}; i++) {{ o.b = o.a + i; total += o.b; }}
             total;"
        )
    };
    let (_, few) = run_counting_atoms(&source(2));
    let (_, many) = run_counting_atoms(&source(500));
    assert_eq!(few, many);
}

#[test]
fn repeated_eval_and_function_bodies_reuse_their_links() {
    let eval_source = |iterations: u32| {
        format!(
            "var o = {{ p: 1, q: 2 }}; var total = 0;
             for (var i = 0; i < {iterations}; i++) total += eval('o.p + o.q');
             total;"
        )
    };
    let (value, few) = run_counting_atoms(&eval_source(2));
    assert_eq!(value, Value::number(6.0));
    let (value, many) = run_counting_atoms(&eval_source(200));
    assert_eq!(value, Value::number(600.0));
    assert_eq!(few, many);

    let function_source = |iterations: u32| {
        format!(
            "var f = new Function('o', 'o.seen = o.base + 1; return o.seen;');
             var o = {{ base: 1 }}; var total = 0;
             for (var i = 0; i < {iterations}; i++) total += f(o);
             total;"
        )
    };
    let (value, few) = run_counting_atoms(&function_source(2));
    assert_eq!(value, Value::number(4.0));
    let (value, many) = run_counting_atoms(&function_source(200));
    assert_eq!(value, Value::number(400.0));
    assert_eq!(few, many);
}

#[test]
fn one_body_runs_under_two_independent_roots() {
    let bytecode = compile("var o = {}; o.k = 20; o.k + 1;");
    let first_result = {
        let (mut vm_services, vm_activation) = crate::context::HostRoot::script().into_parts();
        let mut vm = Vm::new(&bytecode, &mut vm_services, vm_activation).expect("first root");
        vm.run().expect("runs")
    };
    let (mut second_services, second_activation) = crate::context::HostRoot::script().into_parts();
    let mut second =
        Vm::new(&bytecode, &mut second_services, second_activation).expect("second root");
    assert_eq!(second.run().expect("runs"), first_result);
    assert_eq!(first_result, Value::number(21.0));
    let (_, name) = named_operands(&bytecode)[0].clone();
    assert!(
        bytecode
            .linked_property_name(second.realm().atoms(), name)
            .expect("links")
            .belongs_to(second.realm().atoms())
    );
}

#[test]
fn a_dynamic_function_reuses_its_creators_realm_and_domain() {
    let bytecode = compile("new Function('o', 'return o.shared;');");
    let (mut vm_services, vm_activation) = crate::context::HostRoot::script().into_parts();
    let mut vm = Vm::new(&bytecode, &mut vm_services, vm_activation).expect("root frame");
    let crate::ValueOwned::Function(created) = vm.run().expect("runs").into_owned() else {
        panic!("expected a function");
    };
    let creation_realm = created.realm().expect("a user function has a realm");
    assert!(
        Rc::ptr_eq(creation_realm, vm.realm()),
        "dynamic functions retain the callee creation realm"
    );
    assert!(creation_realm.atoms().ptr_eq(vm.realm().atoms()));
}

#[test]
fn shared_bytecode_resets_mono_poly_and_write_sites_across_domains() {
    // Compile once and run under independent domains whose freshly minted
    // LayoutIds start at 1 and collide across runs with different property
    // insertion orders. Covers monomorphic reads, 4-way SharedOwnPoly reads,
    // monomorphic writes, and inner-function IC sites.
    let bytecode = compile(
        r#"
        function readMono(o) { return o.q; }
        function readPoly(o) { return o.q; }
        function writeMono(o, v) { o.q = v; return o; }

        var phase = globalThis.__phase;
        var out;
        if (phase === 1) {
            // Domain A: mints layout id N for { q: slot 0 } and N+1 for { r: slot 0, q: slot 1 }.
            var m = {}; m.q = "a-mono";
            var p1 = {}; p1.q = "a-p1";
            var p2 = {}; p2.r = "x"; p2.q = "a-p2";
            var w = {}; w.q = "old";
            for (var i = 0; i < 4; i++) {
                readMono(m);
                readPoly(p1);
                readPoly(p2);
                writeMono(w, "a-written");
            }
            out = [readMono(m), readPoly(p1), readPoly(p2), w.q].join("|");
        } else {
            // Domain B: mints the same layout id N for { r: slot 0 } and N+1 for { r: slot 0, s: slot 1 }.
            var m = {}; m.r = "wrong-mono";
            var p1 = {}; p1.r = "wrong-p1";
            var p2 = {}; p2.r = "wrong-p2-r"; p2.s = "wrong-p2-s";
            var w = {}; w.r = "keep-r";
            writeMono(w, "b-written");
            out = [
                String(readMono(m)),
                String(readPoly(p1)),
                String(readPoly(p2)),
                w.r,
                w.q,
            ].join("|");
        }
        out;
        "#,
    );

    let run_phase = |phase: f64| -> Value {
        let (mut services, activation) = crate::context::HostRoot::script().into_parts();
        if let Some(global) = activation.realm().global_object() {
            global.set("__phase".into(), Value::number(phase));
        }
        let mut vm = Vm::new(&bytecode, &mut services, activation).expect("root");
        vm.run().expect("runs")
    };

    assert_eq!(
        run_phase(1.0),
        Value::string("a-mono|a-p1|a-p2|a-written".into())
    );
    assert_eq!(
        run_phase(2.0),
        Value::string("undefined|undefined|undefined|keep-r|b-written".into())
    );
    // Switching back to phase 1 under a third fresh domain also stays exact.
    assert_eq!(
        run_phase(1.0),
        Value::string("a-mono|a-p1|a-p2|a-written".into())
    );
}

#[test]
fn shared_bytecode_many_domains_alternating_shapes_never_aliases_layout_id() {
    let src = r#"
        var seed = (globalThis.__seed | 0) || 1;
        function rnd(n) {
            seed ^= seed << 13;
            seed ^= seed >>> 17;
            seed ^= seed << 5;
            return (seed >>> 0) % n;
        }
        var names = ["q", "r", "s", "t"];
        var k = rnd(5);
        for (var i = 0; i < k; i++) {
            var pre = {};
            pre["z" + i] = 1;
        }
        var objs = [];
        if ((globalThis.__seed & 1) === 0) {
            var o1 = { q: "a" };
            var o2 = {};
            o2.r = "x";
            o2.q = "b";
            objs = [o1, o2, o1, o2, o1, o2];
        } else {
            for (var i = 0; i < 6; i++) {
                var o = {};
                var n = 1 + rnd(3);
                for (var j = 0; j < n; j++) {
                    o[names[rnd(4)]] = "v" + i + j;
                }
                objs.push(o);
            }
        }
        var bad = 0;
        var res = [];
        for (var rep = 0; rep < 3; rep++) {
            for (var i = 0; i < objs.length; i++) {
                var got = objs[i].q;
                var exp = Object.prototype.hasOwnProperty.call(objs[i], "q")
                    ? Object.getOwnPropertyDescriptor(objs[i], "q").value
                    : undefined;
                if (got !== exp) {
                    bad++;
                    res.push(i + ":" + got + "!=" + exp);
                }
                objs[i].q = "w" + rep + "_" + i;
                if (Object.getOwnPropertyDescriptor(objs[i], "q").value !== "w" + rep + "_" + i) {
                    bad++;
                    res.push("w" + i);
                }
            }
        }
        bad + ":" + res.join(";");
    "#;
    let bc = compile(src);
    for run_idx in 1..=60 {
        let (mut services, activation) = crate::context::HostRoot::script().into_parts();
        if let Some(global) = activation.realm().global_object() {
            global.set("__seed".into(), Value::number(run_idx as f64));
        }
        let mut vm = Vm::new(&bc, &mut services, activation).expect("root");
        let value = vm.run().expect("runs");
        assert_eq!(
            value,
            Value::string("0:".into()),
            "cross-domain aliasing detected on run {run_idx}: {value:?}"
        );
    }
}

#[test]
fn concurrently_live_domains_get_independent_ic_sites_for_shared_bytecode() {
    let bc = compile(
        r#"
        function readQ(o) { return o.q; }
        function writeQ(o, v) { o.q = v; return o.q; }
        globalThis.readQ = readQ;
        globalThis.writeQ = writeQ;
        "#,
    );
    // Keep both domains alive simultaneously.
    let (mut services_a, act_a) = crate::context::HostRoot::script().into_parts();
    let creation_a = act_a.creation.clone();
    Vm::new(&bc, &mut services_a, act_a)
        .expect("root a")
        .run()
        .expect("installs a");

    let (mut services_b, act_b) = crate::context::HostRoot::script().into_parts();
    let creation_b = act_b.creation.clone();
    Vm::new(&bc, &mut services_b, act_b)
        .expect("root b")
        .run()
        .expect("installs b");

    // Populate conflicting layouts with identical numeric LayoutIds in A and B,
    // then interleave calls in A -> B -> A -> B.
    let call_a = compile(
        r#"
        var a1 = {}; a1.q = "a-ok";
        var a2 = {}; a2.r = "x"; a2.q = "a-poly";
        readQ(a1) + "|" + readQ(a2) + "|" + writeQ(a1, "a-w");
        "#,
    );
    let call_b = compile(
        r#"
        var b1 = {}; b1.r = "b-wrong";
        var b2 = {}; b2.r = "b-r"; b2.s = "b-s";
        String(readQ(b1)) + "|" + String(readQ(b2)) + "|" + writeQ(b1, "b-w") + "|" + b1.r;
        "#,
    );
    for _ in 0..4 {
        let act = crate::context::ActivationContext::new(
            Rc::clone(&creation_a),
            crate::context::ExecutionMode::Script,
        );
        let res_a = Vm::new(&call_a, &mut services_a, act)
            .expect("a")
            .run()
            .expect("runs a");
        assert_eq!(res_a, Value::string("a-ok|a-poly|a-w".into()));

        let act = crate::context::ActivationContext::new(
            Rc::clone(&creation_b),
            crate::context::ExecutionMode::Script,
        );
        let res_b = Vm::new(&call_b, &mut services_b, act)
            .expect("b")
            .run()
            .expect("runs b");
        assert_eq!(
            res_b,
            Value::string("undefined|undefined|b-w|b-wrong".into())
        );
    }
}

#[test]
fn closure_clones_are_bounded_to_at_most_one_per_domain_and_zero_after_dead_domain() {
    // 1. Dead-domain rebind in place: zero clones when prior domain died.
    let child_only = compile("function f(o) { return o.p + o.q; } f;");
    let child_bc = nested_function_bytecode(&child_only);
    for _ in 0..8 {
        let domain = AtomDomain::new();
        assert!(
            child_bc.bind_ic_domain_for_function(&domain).is_none(),
            "dead prior domain must rebind in place without cloning"
        );
    }
    assert_eq!(child_bc.ic_domain_clone_count(), 0);
    assert_eq!(child_bc.foreign_ic_domain_count(), 0);

    // 2. Repeated eval_bytecode creating 1,000 closures per run: at most 1 clone
    // per foreign domain (never 1 per closure) and bounded foreign table.
    let bc = compile(
        r#"
        var arr = [];
        for (var i = 0; i < 1000; i++) {
            arr.push(function(o) { return o.p + o.q; });
        }
        arr.length;
        "#,
    );
    let inner_bc = nested_function_bytecode(&bc);
    for run in 0..6 {
        let v = crate::eval_bytecode(&bc).expect("eval_bytecode");
        assert_eq!(v, Value::number(1000.0));
        assert!(
            inner_bc.ic_domain_clone_count() <= run,
            "run {run}: expected at most 1 clone per foreign domain, got {}",
            inner_bc.ic_domain_clone_count()
        );
        // Each run's closures stay reachable from its (still live) realm, so
        // its clone is in use and stays cached: one entry per run, never one
        // per closure.
        assert!(inner_bc.foreign_ic_domain_count() <= run);
    }
}

#[test]
fn template_identity_across_closures_and_realm_prototype_after_domain_switch() {
    // 1. Per-site closure template identity & realm Array.prototype across repeated eval_bytecode.
    let closure_tmpl = compile(
        r#"
        function t(s) { return s; }
        var fs = [1, 2, 3].map(function() { return function() { return t`x`; }; });
        var a = fs[0]() === fs[1]();
        var b = fs[1]() === fs[2]();
        var proto = Object.getPrototypeOf(fs[0]()) === Array.prototype;
        "" + a + b + proto;
        "#,
    );
    for run in 0..3 {
        let v = crate::eval_bytecode(&closure_tmpl).expect("eval");
        assert_eq!(v, Value::string("truetruetrue".into()), "run {run}");
    }

    // 2. Root-level tagged template gets each run's realm Array.prototype.
    let root_tmpl = compile(
        r#"
        function t(s) { return s; }
        var r = t`y`;
        "" + (Object.getPrototypeOf(r) === Array.prototype) + Object.isFrozen(r);
        "#,
    );
    for run in 0..3 {
        let v = crate::eval_bytecode(&root_tmpl).expect("eval");
        assert_eq!(v, Value::string("truetrue".into()), "run {run}");
    }

    // 3. Concurrently live runtimes (both unpopulated and populated in A before B and C).
    let shared = compile(
        r#"
        function t(s) { return s; }
        globalThis.mkf = function() {
            return function() { var z = { q: 1 }; z.q; return t`x`; };
        };
        "#,
    );
    let eval_in = |services: &mut crate::context::RuntimeServices,
                   creation: &Rc<crate::context::CreationContext>,
                   code: &Bytecode|
     -> Value {
        let act = crate::context::ActivationContext::new(
            Rc::clone(creation),
            crate::context::ExecutionMode::Script,
        );
        Vm::new(code, services, act)
            .expect("vm")
            .run()
            .expect("run")
    };
    let check_bc = compile(
        r#"
        var f1 = mkf(), f2 = mkf();
        (f1() === f2()) + " " + (Object.getPrototypeOf(f1()) === Array.prototype);
        "#,
    );
    let (mut svc_a, act_a) = crate::context::HostRoot::script().into_parts();
    let cr_a = act_a.creation.clone();
    Vm::new(&shared, &mut svc_a, act_a).unwrap().run().unwrap();
    assert_eq!(
        eval_in(&mut svc_a, &cr_a, &check_bc),
        Value::string("true true".into())
    );

    let (mut svc_b, act_b) = crate::context::HostRoot::script().into_parts();
    let cr_b = act_b.creation.clone();
    Vm::new(&shared, &mut svc_b, act_b).unwrap().run().unwrap();
    assert_eq!(
        eval_in(&mut svc_b, &cr_b, &check_bc),
        Value::string("true true".into())
    );

    let (mut svc_c, act_c) = crate::context::HostRoot::script().into_parts();
    let cr_c = act_c.creation.clone();
    Vm::new(&shared, &mut svc_c, act_c).unwrap().run().unwrap();
    assert_eq!(
        eval_in(&mut svc_c, &cr_c, &check_bc),
        Value::string("true true".into())
    );

    // 4. Two realms sharing one AtomDomain respect per-(site, realm) template identity.
    let rt = crate::Runtime::new();
    let r1 = rt.main_realm().clone();
    let r2 = rt.create_realm();
    let shared_realm_tmpl = compile(
        r#"
        function t(s) { return s; }
        function getT() { return t`z`; }
        (getT() === getT()) + "|" + (Object.getPrototypeOf(getT()) === Array.prototype);
        "#,
    );
    let run_in_public_realm = |realm: &crate::Realm, bc: &Bytecode| -> Value {
        realm
            .eval_bytecode_for_test(bc)
            .expect("evaluates in realm")
    };
    assert_eq!(
        run_in_public_realm(&r1, &shared_realm_tmpl),
        Value::string("true|true".into())
    );
    assert_eq!(
        run_in_public_realm(&r2, &shared_realm_tmpl),
        Value::string("true|true".into())
    );
}

#[test]
fn two_live_domains_each_share_warm_ics_across_closures_of_one_literal() {
    let shared = compile(
        r#"
        globalThis.mk = function() {
            return function(o) { return o.q; };
        };
        "#,
    );
    let mk_bc = nested_function_bytecode(&shared);
    let inner_bc = nested_function_bytecode(&mk_bc);

    let (mut svc_a, act_a) = crate::context::HostRoot::script().into_parts();
    let cr_a = act_a.creation.clone();
    Vm::new(&shared, &mut svc_a, act_a).unwrap().run().unwrap();

    let (mut svc_b, act_b) = crate::context::HostRoot::script().into_parts();
    let cr_b = act_b.creation.clone();
    Vm::new(&shared, &mut svc_b, act_b).unwrap().run().unwrap();

    let make_pair = compile("var f1 = mk(), f2 = mk(); [f1, f2];");
    let extract_pair = |svc: &mut crate::context::RuntimeServices,
                        cr: &Rc<crate::context::CreationContext>|
     -> (crate::Function, crate::Function) {
        let act = crate::context::ActivationContext::new(
            Rc::clone(cr),
            crate::context::ExecutionMode::Script,
        );
        let crate::ValueOwned::Array(arr) =
            (Vm::new(&make_pair, svc, act).unwrap().run().unwrap()).into_owned()
        else {
            panic!("expected array");
        };
        let crate::ValueOwned::Function(f1) = arr.get(0).unwrap().into_owned() else {
            panic!("f1");
        };
        let crate::ValueOwned::Function(f2) = arr.get(1).unwrap().into_owned() else {
            panic!("f2");
        };
        (f1, f2)
    };

    let (a1, a2) = extract_pair(&mut svc_a, &cr_a);
    let (b1, b2) = extract_pair(&mut svc_b, &cr_b);
    let a1_bc = a1.bytecode.as_ref().expect("a1 bc");
    let a2_bc = a2.bytecode.as_ref().expect("a2 bc");
    let b1_bc = b1.bytecode.as_ref().expect("b1 bc");
    let b2_bc = b2.bytecode.as_ref().expect("b2 bc");
    assert!(Rc::ptr_eq(a1_bc, a2_bc), "closures in A share one Bytecode");
    assert!(Rc::ptr_eq(b1_bc, b2_bc), "closures in B share one Bytecode");
    assert!(
        !Rc::ptr_eq(a1_bc, b1_bc),
        "live domains A and B keep distinct IC sites"
    );
    assert_eq!(
        inner_bc.ic_domain_clone_count(),
        1,
        "B created exactly one clone"
    );

    // Warm A via f1 and verify f2 shares the warmed IC; warm B via g1 with a
    // colliding shape and verify g2 shares B's warmed IC without aliasing A.
    let warm_a = compile("var o = {}; o.q = 'ok-a'; f1(o) + '|' + f2(o);");
    let warm_b = compile("var o = {}; o.r = 'wrong'; o.q = 'ok-b'; f1(o) + '|' + f2(o);");
    let act = crate::context::ActivationContext::new(
        Rc::clone(&cr_a),
        crate::context::ExecutionMode::Script,
    );
    assert_eq!(
        Vm::new(&warm_a, &mut svc_a, act).unwrap().run().unwrap(),
        Value::string("ok-a|ok-a".into())
    );
    let act = crate::context::ActivationContext::new(
        Rc::clone(&cr_b),
        crate::context::ExecutionMode::Script,
    );
    assert_eq!(
        Vm::new(&warm_b, &mut svc_b, act).unwrap().run().unwrap(),
        Value::string("ok-b|ok-b".into())
    );
    assert_ne!(
        a2_bc.reg_code.named_get_sites[0]
            .cache
            .mono_layout_id_for_test(),
        0
    );
    assert_ne!(
        b2_bc.reg_code.named_get_sites[0]
            .cache
            .mono_layout_id_for_test(),
        0
    );
}

#[test]
fn clear_all_domain_state_releases_old_domain_global_cells_and_append_recipes() {
    let bc = compile(
        r#"
        var g = 1;
        var o = {};
        o.x = g;
        g = 2;
        function t(s) { return s; }
        t`k`;
        o.x + g;
        "#,
    );
    let (mut svc, act) = crate::context::HostRoot::script().into_parts();
    assert_eq!(
        Vm::new(&bc, &mut svc, act).unwrap().run().unwrap(),
        Value::number(3.0)
    );
    // Verify clear_all_domain_state keeps only templates of live realms (they
    // are keyed by realm, not domain) and empties global and named add caches.
    assert!(!bc.template_objects.borrow().is_empty());
    bc.clear_all_domain_state();
    assert!(
        bc.template_objects
            .borrow()
            .iter()
            .all(|entry| entry.realm.strong_count() > 0)
    );
    for site in bc.reg_code.named_set_sites.iter() {
        if let Some(cache) = &site.cache {
            assert!(!cache.has_add_for_test());
        }
    }
    for cache in bc.reg_code.global_caches.iter() {
        assert!(cache.is_empty_for_test());
    }
    for cache in bc.reg_code.local_global_caches.iter().flatten() {
        assert!(cache.is_empty_for_test());
    }
    drop(svc);
    assert!(
        bc.template_objects.borrow().is_empty(),
        "orphan teardown clears dead-domain template cache entries on bound Bytecode"
    );
}

#[test]
fn a_dead_primary_keeps_serving_a_domain_from_its_existing_clone() {
    let script = compile("function f(o) { return o.p + o.q; } f;");
    let child_bc = nested_function_bytecode(&script);
    let first = AtomDomain::new();
    let second = AtomDomain::new();
    assert!(child_bc.bind_ic_domain_for_function(&first).is_none());
    let clone = child_bc
        .bind_ic_domain_for_function(&second)
        .expect("a live primary gives the second domain a clone");
    drop(first);
    let again = child_bc
        .bind_ic_domain_for_function(&second)
        .expect("the second domain keeps its clone after the primary dies");
    assert!(Rc::ptr_eq(&again, &clone));
    assert_eq!(child_bc.ic_domain_clone_count(), 1);
}

#[test]
fn clones_in_use_are_never_evicted_and_share_template_objects() {
    let script = compile("function f(o) { return o.p; } f;");
    let child_bc = nested_function_bytecode(&script);
    let home = AtomDomain::new();
    assert!(child_bc.bind_ic_domain_for_function(&home).is_none());
    let domains: Vec<AtomDomain> = (0..8).map(|_| AtomDomain::new()).collect();
    let clones: Vec<Rc<Bytecode>> = domains
        .iter()
        .map(|domain| {
            child_bc
                .bind_ic_domain_for_function(domain)
                .expect("a clone per live foreign domain")
        })
        .collect();
    for (domain, clone) in domains.iter().zip(&clones) {
        let again = child_bc
            .bind_ic_domain_for_function(domain)
            .expect("a live domain keeps its clone");
        assert!(Rc::ptr_eq(&again, clone), "an in-use clone was evicted");
        assert!(Rc::ptr_eq(
            &clone.template_objects,
            &child_bc.template_objects
        ));
    }
    assert_eq!(child_bc.ic_domain_clone_count(), domains.len());
}
