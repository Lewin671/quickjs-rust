use std::rc::{Rc, Weak};

use crate::{
    MapResolver, Runtime, Value,
    context::{HostRoot, RealmState},
    eval_keep_jobs, eval_module,
    function::FunctionWeakRef,
    property::atom::WeakAtomDomain,
    value::ObjectWeakRef,
};

struct RealmWatch {
    realm: Weak<RealmState>,
    atoms: WeakAtomDomain,
    global: ObjectWeakRef,
    object_proto: ObjectWeakRef,
    fn_ctor: FunctionWeakRef,
}

impl RealmWatch {
    fn from_realm(realm: &crate::context::Realm) -> Self {
        Self {
            realm: Rc::downgrade(realm),
            atoms: realm.atoms().downgrade(),
            global: realm.global_object().expect("global object").downgrade(),
            object_proto: realm
                .object_prototype()
                .expect("Object.prototype")
                .downgrade(),
            fn_ctor: realm
                .function_constructor()
                .expect("Function constructor")
                .downgrade(),
        }
    }

    fn is_realm_alive(&self) -> bool {
        self.realm.strong_count() > 0
    }

    fn is_atoms_alive(&self) -> bool {
        self.atoms.is_live()
    }

    fn assert_fully_reclaimed(&self, context: &str) {
        assert_eq!(
            self.realm.strong_count(),
            0,
            "{context}: RealmState still alive"
        );
        assert!(!self.atoms.is_live(), "{context}: AtomDomain still alive");
        assert_eq!(
            self.global.strong_count(),
            0,
            "{context}: globalThis still alive"
        );
        assert_eq!(
            self.object_proto.strong_count(),
            0,
            "{context}: Object.prototype still alive"
        );
        assert_eq!(
            self.fn_ctor.strong_count(),
            0,
            "{context}: Function constructor still alive"
        );
    }
}

#[test]
fn dropping_n_empty_runtimes_leaves_zero_live_realms_and_atom_domains() {
    let mut watches = Vec::with_capacity(50);
    for _ in 0..50 {
        let rt = Runtime::new();
        watches.push(RealmWatch::from_realm(rt.main_realm().raw_realm_for_test()));
        drop(rt);
    }
    let live_realms = watches.iter().filter(|w| w.is_realm_alive()).count();
    let live_atoms = watches.iter().filter(|w| w.is_atoms_alive()).count();
    assert_eq!(live_realms, 0, "expected 0 live RealmStates");
    assert_eq!(live_atoms, 0, "expected 0 live AtomDomains");
    for (idx, watch) in watches.iter().enumerate() {
        watch.assert_fully_reclaimed(&format!("empty runtime #{idx}"));
    }
}

#[test]
fn dropping_host_root_and_eval_keep_jobs_leaves_zero_live_realms() {
    let empty_root_watch = {
        let root = HostRoot::script();
        RealmWatch::from_realm(root.activation.realm())
    };
    empty_root_watch.assert_fully_reclaimed("empty HostRoot::script");

    let eval_root_watch = {
        let mut root = HostRoot::script();
        let watch = RealmWatch::from_realm(root.activation.realm());
        let bc = crate::compile_script(&qjs_parser::parse_script("").unwrap()).unwrap();
        let _ = crate::bytecode::eval_bytecode_in_realm(
            &bc,
            &root.activation.realm().clone(),
            &mut root.runtime,
            None,
        )
        .unwrap();
        watch
    };
    eval_root_watch.assert_fully_reclaimed("empty script on HostRoot::script");

    // eval_keep_jobs with pending un-drained promise jobs dropped without draining.
    for _ in 0..10 {
        let outcome =
            eval_keep_jobs("var p = Promise.resolve(1); var q = p.then(v => v + 1); 42;").unwrap();
        assert_eq!(outcome.value, Value::number(42.0));
        drop(outcome);
    }
}

#[test]
fn dropping_runtimes_with_closures_global_ics_templates_classes_and_eval_leaves_zero_live() {
    let mut watches = Vec::new();
    for _ in 0..10 {
        let rt = Runtime::new();
        let realm = rt.main_realm();
        watches.push(RealmWatch::from_realm(realm.raw_realm_for_test()));
        realm
            .eval(
                r#"
                var selfGlobal = globalThis;
                function globalRecursive(n) {
                    return n <= 0 ? globalRecursive : globalRecursive(n - 1);
                }
                globalRecursive(3);

                let closureCycle = (function make() {
                    let f = () => f;
                    return f;
                })();

                let namedCycle = function selfNamed() { return selfNamed; };

                let arrowHolder = {
                    capture() { this.fn = () => this; }
                };
                arrowHolder.capture();

                function makeSloppyArgs(a) {
                    return function () { return arguments; };
                }
                var lazyArgs = makeSloppyArgs(1);

                function tag(strings) { return strings; }
                function useTemplate() { return tag`hello ${1} world`; }
                useTemplate();

                class Secret {
                    static inst;
                    #self = this;
                    #method() { return Secret; }
                    static { Secret.inst = new Secret(); }
                    read() { return this.#method(); }
                }
                Secret.inst.read();

                for (let i = 0; i < 5; i++) {
                    eval("1 + 2");
                }
                "#,
            )
            .unwrap();
        drop(rt);
    }
    for (idx, watch) in watches.iter().enumerate() {
        watch.assert_fully_reclaimed(&format!("closures/ICs/classes runtime #{idx}"));
    }
}

#[test]
fn dropping_runtimes_with_pending_and_settled_promises_leaves_zero_live() {
    let mut watches = Vec::new();
    for _ in 0..10 {
        let rt = Runtime::new();
        let realm = rt.main_realm();
        watches.push(RealmWatch::from_realm(realm.raw_realm_for_test()));
        realm
            .eval(
                r#"
                var settled = Promise.resolve(1).then(x => x + 1).finally(() => {});
                var rejected = Promise.reject(new Error("boom")).catch(e => e.message);

                var pendingHolder = {};
                var pending = new Promise((resolve, reject) => {
                    pendingHolder.resolve = resolve;
                    pendingHolder.reject = reject;
                });
                pendingHolder.promise = pending;
                var chainedPending = pending.then(v => [v, pending, pendingHolder]);

                async function suspendedAsync() {
                    let local = { pending };
                    local.self = local;
                    return await pending;
                }
                var asyncResult = suspendedAsync();

                var allPending = Promise.all([pending, settled]);
                var anyPending = Promise.any([pending]);
                var fromAsync = Array.fromAsync({
                    [Symbol.asyncIterator]() {
                        return { next() { return pending; } };
                    }
                });
                "#,
            )
            .unwrap();
        drop(rt);
    }
    for (idx, watch) in watches.iter().enumerate() {
        watch.assert_fully_reclaimed(&format!("promises runtime #{idx}"));
    }
}

#[test]
fn dropping_runtimes_with_generators_and_async_generators_leaves_zero_live() {
    let mut watches = Vec::new();
    for _ in 0..10 {
        let rt = Runtime::new();
        let realm = rt.main_realm();
        watches.push(RealmWatch::from_realm(realm.raw_realm_for_test()));
        realm
            .eval(
                r#"
                var gStart, gYield, gCompleted, agSuspended;
                function* gen(tag) {
                    let selfBox = { g: null };
                    try {
                        selfBox.g = gYield;
                        yield tag;
                        yield selfBox;
                    } finally {
                        selfBox.done = true;
                    }
                }
                gStart = gen("start");
                gYield = gen("yield");
                gYield.next();

                gCompleted = gen("done");
                gCompleted.next();
                gCompleted.return(99);

                async function* asyncGen() {
                    let box = { ag: agSuspended };
                    box.self = box;
                    yield 1;
                    await new Promise(() => {});
                    yield box;
                }
                agSuspended = asyncGen();
                agSuspended.next();
                agSuspended.next();
                "#,
            )
            .unwrap();
        drop(rt);
    }
    for (idx, watch) in watches.iter().enumerate() {
        watch.assert_fully_reclaimed(&format!("generators runtime #{idx}"));
    }
}

#[test]
fn dropping_runtimes_with_weak_refs_ephemerons_and_finalization_registries_leaves_zero_live() {
    let mut watches = Vec::new();
    for _ in 0..10 {
        let rt = Runtime::new();
        let realm = rt.main_realm();
        realm.install_test262_host();
        watches.push(RealmWatch::from_realm(realm.raw_realm_for_test()));
        realm
            .eval(
                r#"
                var wr = new WeakRef({ a: 1 });
                var derefed = wr.deref();

                var wm = new WeakMap();
                var ws = new WeakSet();
                var key = { id: 1 };
                var val = { back: key };
                val.self = val;
                wm.set(key, val);
                ws.add(key);

                var fr = new FinalizationRegistry((held) => {
                    globalThis.cleaned = held;
                });
                var token = {};
                fr.register(key, { registry: fr, key }, token);
                (function () {
                    let ephemeral = {};
                    ephemeral.self = ephemeral;
                    fr.register(ephemeral, { registry: fr });
                })();
                "#,
            )
            .unwrap();
        // Trigger a GC pass that enqueues a FinalizationCleanup job before dropping.
        rt.collect_garbage();
        drop(rt);
    }
    for (idx, watch) in watches.iter().enumerate() {
        watch.assert_fully_reclaimed(&format!("WeakRef/FR runtime #{idx}"));
    }
}

#[test]
fn dropping_runtimes_with_host_and_test262_realms_leaves_zero_live() {
    let mut watches = Vec::new();
    for _ in 0..10 {
        let rt = Runtime::new();
        let main = rt.main_realm();
        main.install_test262_host();
        let child = rt.create_realm();
        watches.push(RealmWatch::from_realm(main.raw_realm_for_test()));
        watches.push(RealmWatch::from_realm(child.raw_realm_for_test()));

        let child_fn = child.eval("(() => ({ fromChild: 1 }))").unwrap();
        main.define_global("childFn", child_fn);
        main.eval(
            r#"
            var r1 = __quickjsRustCreateRealm();
            var r2 = __quickjsRustCreateRealm();
            r1.global.peer = r2.global;
            r2.global.peer = r1.global;
            r1.global.mainFn = childFn;
            // Create an unreachable realm too:
            __quickjsRustCreateRealm();
            "#,
        )
        .unwrap();

        drop(child);
        drop(rt);
    }
    for (idx, watch) in watches.iter().enumerate() {
        watch.assert_fully_reclaimed(&format!("multi-realm #{idx}"));
    }
}

#[test]
fn unreachable_child_realm_is_collected_while_runtime_stays_alive() {
    let rt = Runtime::new();
    let main_watch = RealmWatch::from_realm(rt.main_realm().raw_realm_for_test());

    let child_watch = {
        let child = rt.create_realm();
        child.eval("var x = { a: 1 }; x.self = x;").unwrap();
        RealmWatch::from_realm(child.raw_realm_for_test())
    };
    assert!(
        child_watch.is_realm_alive(),
        "before GC, cyclic realm intrinsics keep dropped child realm alive"
    );

    rt.collect_garbage();
    assert_eq!(
        child_watch.realm.strong_count(),
        0,
        "dropped child RealmState should be collected while parent Runtime stays alive"
    );
    assert_eq!(child_watch.global.strong_count(), 0);
    assert!(main_watch.is_realm_alive());
    assert!(main_watch.is_atoms_alive());
    assert_eq!(rt.main_realm().eval("1 + 2"), Ok(Value::number(3.0)));

    drop(rt);
    main_watch.assert_fully_reclaimed("parent runtime after drop");
}

#[test]
fn dropping_runtimes_with_modules_dynamic_import_and_tla_leaves_zero_live() {
    let mut watches = Vec::new();
    for _ in 0..10 {
        let rt = Runtime::new();
        let realm = rt.main_realm();
        watches.push(RealmWatch::from_realm(realm.raw_realm_for_test()));

        let resolver = MapResolver::new()
            .with(
                "./b.mjs",
                r#"
                import { fromA } from "./a.mjs";
                export let count = 1;
                export function bump() {
                    count += 1;
                    return [count, fromA(), import.meta];
                }
                "#,
            )
            .with(
                "./a.mjs",
                r#"
                import * as b from "./b.mjs";
                export function fromA() { return b.count; }
                export const meta = import.meta;
                "#,
            )
            .with("./dyn.mjs", "export const loaded = 42;");

        let ns = realm
            .eval_module(
                None,
                r#"
                import * as a from "./a.mjs";
                import { bump } from "./b.mjs";
                const dyn = await import("./dyn.mjs");
                export const total = bump()[0] + dyn.loaded;
                export const meta = import.meta;
                export function keep() { return [a, meta, total]; }
                "#,
                "/entry.mjs",
                Box::new(resolver),
            )
            .unwrap();
        drop(ns);

        let script_resolver = MapResolver::new().with("./s.mjs", "export const v = 7;");
        realm
            .eval_with_resolver(
                "var dynPromise = import('./s.mjs').then(m => m.v);",
                "/script.js",
                Box::new(script_resolver),
            )
            .unwrap();

        drop(rt);
    }
    for (idx, watch) in watches.iter().enumerate() {
        watch.assert_fully_reclaimed(&format!("modules runtime #{idx}"));
    }
}

#[test]
fn dropping_runtimes_with_proxies_leaves_zero_live() {
    let mut watches = Vec::new();
    for _ in 0..10 {
        let rt = Runtime::new();
        let realm = rt.main_realm();
        watches.push(RealmWatch::from_realm(realm.raw_realm_for_test()));
        realm
            .eval(
                r#"
                var target = { x: 1 };
                var handler = {
                    get(t, k) { return t[k]; }
                };
                var p = new Proxy(target, handler);
                target.proxy = p;
                handler.proxy = p;

                var fnTarget = function () { return fnProxy; };
                var fnProxy = new Proxy(fnTarget, { apply(t, th, args) { return t(); } });
                fnProxy();

                var rev = Proxy.revocable({ a: 1 }, {});
                rev.proxy.self = rev;
                var rev2 = Proxy.revocable({ b: 2 }, {});
                rev2.revoke();
                "#,
            )
            .unwrap();
        drop(rt);
    }
    for (idx, watch) in watches.iter().enumerate() {
        watch.assert_fully_reclaimed(&format!("proxies runtime #{idx}"));
    }
}

#[test]
fn cloned_or_child_realm_outliving_runtime_stays_usable_and_frees_on_final_drop() {
    let (main_watch, main_clone) = {
        let rt = Runtime::new();
        let watch = RealmWatch::from_realm(rt.main_realm().raw_realm_for_test());
        let cloned = rt.main_realm().clone();
        (watch, cloned)
    };
    assert!(main_watch.is_realm_alive());
    assert_eq!(main_clone.eval("20 + 22"), Ok(Value::number(42.0)));
    drop(main_clone);
    main_watch.assert_fully_reclaimed("cloned main realm after final drop");

    let (main_watch, child_watch, child) = {
        let rt = Runtime::new();
        let main_watch = RealmWatch::from_realm(rt.main_realm().raw_realm_for_test());
        let child = rt.create_realm();
        let child_watch = RealmWatch::from_realm(child.raw_realm_for_test());
        (main_watch, child_watch, child)
    };
    assert!(child_watch.is_realm_alive());
    assert_eq!(child.eval("3 * 14"), Ok(Value::number(42.0)));
    drop(child);
    main_watch.assert_fully_reclaimed("main realm after child realm final drop");
    child_watch.assert_fully_reclaimed("child realm after final drop");
}

#[test]
fn host_held_values_outliving_runtime_stay_usable_and_reclaim_domain_when_dropped() {
    // 1. Primitive Value::String does not retain RealmState or AtomDomain.
    let (str_watch, s) = {
        let rt = Runtime::new();
        let watch = RealmWatch::from_realm(rt.main_realm().raw_realm_for_test());
        let s = rt.main_realm().eval("'hello' + ' world'").unwrap();
        (watch, s)
    };
    str_watch.assert_fully_reclaimed("runtime with surviving primitive string");
    assert_eq!(s.string_to_utf8_lossy().as_deref(), Some("hello world"));
    drop(s);

    // 2. All six heap Value kinds stay usable after Runtime::drop and free
    //    their RealmState and AtomDomain when the host drops them.
    let cases = [
        ("object", "({ a: 42 })"),
        ("array", "[1, 2, 3]"),
        ("function", "(function keepMe() { return 7; })"),
        ("proxy", "new Proxy({ a: 1 }, {})"),
        ("map", "new Map([['k', 1]])"),
        ("set", "new Set([1, 2])"),
    ];
    for (label, source) in cases {
        let (watch, val) = {
            let rt = Runtime::new();
            let watch = RealmWatch::from_realm(rt.main_realm().raw_realm_for_test());
            let val = rt.main_realm().eval(source).unwrap();
            (watch, val)
        };
        match (val).view() {
            crate::ValueView::Object(obj) => assert_eq!(obj.get("a"), Some(Value::number(42.0))),
            crate::ValueView::Array(arr) => assert!(arr.len() >= 3),
            crate::ValueView::Function(func) => {
                assert_eq!(
                    func.name.as_ref().map(|n| n.to_utf8_lossy()),
                    Some("keepMe".into())
                );
                assert!(func.creation_realm().object_prototype().is_some());
            }
            crate::ValueView::Proxy(_) => {}
            crate::ValueView::Map(map) => assert_eq!(map.len(), 1),
            crate::ValueView::Set(set) => assert_eq!(set.len(), 2),
            other => panic!("{label}: unexpected value kind {other:?}"),
        }
        drop(val);
        watch.assert_fully_reclaimed(&format!("host-held {label} dropped after runtime"));
    }

    // 2b. Self-cyclic values dropped before Runtime::drop reclaim cleanly;
    //     when extracted past Runtime::drop they remain valid and inspectable.
    let cyclic_cases = [
        ("cyclic_object", "var c = { a: 42 }; c.self = c; c"),
        ("cyclic_array", "var a = [1, 2, 3]; a.push(a); a"),
        (
            "cyclic_function",
            "var f = function keepMe() { return f; }; f",
        ),
        (
            "cyclic_proxy",
            "var t = {}; var p = new Proxy(t, {}); t.self = p; p",
        ),
        ("cyclic_map", "var m = new Map(); m.set('k', m); m"),
        ("cyclic_set", "var s = new Set([1]); s.add(s); s"),
    ];
    for (label, source) in cyclic_cases {
        let watch = {
            let rt = Runtime::new();
            let watch = RealmWatch::from_realm(rt.main_realm().raw_realm_for_test());
            let val = rt.main_realm().eval(source).unwrap();
            drop(val);
            drop(rt);
            watch
        };
        watch.assert_fully_reclaimed(&format!("{label} dropped before runtime"));
    }
    let cyclic_outliving = {
        let rt = Runtime::new();
        rt.main_realm()
            .eval("var c = { a: 42 }; c.self = c; c")
            .unwrap()
    };
    if let crate::ValueView::Object(obj) = (cyclic_outliving).view() {
        assert_eq!(obj.get("a"), Some(Value::number(42.0)));
    } else {
        panic!("expected cyclic object");
    }
    drop(cyclic_outliving);

    // 3. Multiple host-held values: dropping the first preserves the second;
    //    dropping the second reclaims the realm and AtomDomain.
    let (watch, v1, v2) = {
        let rt = Runtime::new();
        let watch = RealmWatch::from_realm(rt.main_realm().raw_realm_for_test());
        let v1 = rt.main_realm().eval("({ first: 1 })").unwrap();
        let v2 = rt.main_realm().eval("({ second: 2 })").unwrap();
        (watch, v1, v2)
    };
    drop(v1);
    assert!(
        watch.is_realm_alive(),
        "second host value still pins prototype/realm"
    );
    if let crate::ValueView::Object(obj) = (v2).view() {
        assert_eq!(obj.get("second"), Some(Value::number(2.0)));
    } else {
        panic!("expected object");
    }
    drop(v2);
    watch.assert_fully_reclaimed("multiple host-held values after last drop");

    // 4. Standalone eval_module returning a namespace object stays usable and
    //    reclaims cleanly once the namespace is dropped.
    let ns = eval_module(
        "export const answer = 42; export function f() { return answer; }",
        "/standalone.mjs",
        Box::new(MapResolver::new()),
    )
    .unwrap();
    let ns_weak = match (ns).view() {
        crate::ValueView::Object(obj) => {
            assert_eq!(obj.get("answer"), Some(Value::number(42.0)));
            obj.downgrade()
        }
        _ => panic!("expected module namespace object"),
    };
    drop(ns);
    assert_eq!(
        ns_weak.strong_count(),
        0,
        "standalone module namespace leaked"
    );
}

#[test]
fn shared_bytecode_across_runtimes_reclaims_each_dropped_runtime_without_disturbing_live_ones() {
    let shared = crate::compile_script(
        &qjs_parser::parse_script(
            r#"
            function tag(s) { return s; }
            globalThis.mk = function () {
                return function () {
                    var o = { a: 1, b: 2 };
                    return [o.a + o.b, tag`tmpl`];
                };
            };
            var f = mk();
            f()[0];
            "#,
        )
        .unwrap(),
    )
    .unwrap();

    let rt_a = Runtime::new();
    let rt_b = Runtime::new();
    let rt_c = Runtime::new();
    let watch_a = RealmWatch::from_realm(rt_a.main_realm().raw_realm_for_test());
    let watch_b = RealmWatch::from_realm(rt_b.main_realm().raw_realm_for_test());
    let watch_c = RealmWatch::from_realm(rt_c.main_realm().raw_realm_for_test());

    assert_eq!(
        rt_a.main_realm().eval_bytecode_for_test(&shared),
        Ok(Value::number(3.0))
    );
    assert_eq!(
        rt_b.main_realm().eval_bytecode_for_test(&shared),
        Ok(Value::number(3.0))
    );
    assert_eq!(
        rt_c.main_realm().eval_bytecode_for_test(&shared),
        Ok(Value::number(3.0))
    );

    // Drop C while A, B, and `shared` stay alive.
    drop(rt_c);
    watch_c.assert_fully_reclaimed("runtime C dropped while A, B, and shared Bytecode live");
    assert!(watch_a.is_realm_alive());
    assert!(watch_b.is_realm_alive());
    assert_eq!(rt_a.main_realm().eval("mk()()[0]"), Ok(Value::number(3.0)));
    assert_eq!(rt_b.main_realm().eval("mk()()[0]"), Ok(Value::number(3.0)));

    // Drop B while A and `shared` stay alive.
    drop(rt_b);
    watch_b.assert_fully_reclaimed("runtime B dropped while A and shared Bytecode live");
    assert!(watch_a.is_realm_alive());
    assert_eq!(rt_a.main_realm().eval("mk()()[0]"), Ok(Value::number(3.0)));

    // Drop A while `shared` stays alive, then drop `shared`.
    drop(rt_a);
    watch_a.assert_fully_reclaimed("runtime A dropped while shared Bytecode still lives");
    drop(shared);

    // Throwing `eval_bytecode_keep_jobs` on a reusable Bytecode also releases its dying domain.
    let throwing = crate::compile_script(
        &qjs_parser::parse_script("var g = { a: 1 }; throw new Error('boom');").unwrap(),
    )
    .unwrap();
    for _ in 0..5 {
        assert!(crate::eval_bytecode_keep_jobs(&throwing).is_err());
    }
    drop(throwing);
}

#[test]
fn dropping_many_host_held_values_and_clones_after_runtime_reclaims_cleanly() {
    // 1. Many distinct host-held objects dropped after Runtime.
    let (watch, vals) = {
        let rt = Runtime::new();
        let watch = RealmWatch::from_realm(rt.main_realm().raw_realm_for_test());
        let mut vals = Vec::with_capacity(200);
        for i in 0..200 {
            vals.push(rt.main_realm().eval(&format!("({{ idx: {i} }})")).unwrap());
        }
        (watch, vals)
    };
    assert!(watch.is_realm_alive());
    drop(vals);
    watch.assert_fully_reclaimed("200 distinct host-held values dropped after runtime");

    // 2. Many clones of a single host-held object dropped after Runtime.
    let (watch, clones) = {
        let rt = Runtime::new();
        let watch = RealmWatch::from_realm(rt.main_realm().raw_realm_for_test());
        let obj = rt.main_realm().eval("({ tag: 7 })").unwrap();
        let clones: Vec<Value> = (0..200).map(|_| obj.clone()).collect();
        drop(obj);
        (watch, clones)
    };
    assert!(watch.is_realm_alive());
    drop(clones);
    watch.assert_fully_reclaimed("200 clones of host-held object dropped after runtime");
}

#[test]
fn cross_runtime_stored_acyclic_value_reclaims_both_domains_in_either_drop_order() {
    // Order 1: drop holder runtime first, then origin runtime.
    let (origin_watch, holder_watch) = {
        let origin = Runtime::new();
        let holder = Runtime::new();
        let origin_watch = RealmWatch::from_realm(origin.main_realm().raw_realm_for_test());
        let holder_watch = RealmWatch::from_realm(holder.main_realm().raw_realm_for_test());
        let fn_val = origin
            .main_realm()
            .eval("(function foreignFn() { return 1; })")
            .unwrap();
        holder.main_realm().define_global("foreignFn", fn_val);
        drop(holder);
        holder_watch.assert_fully_reclaimed("holder dropped before origin");
        assert!(origin_watch.is_realm_alive());
        drop(origin);
        (origin_watch, holder_watch)
    };
    origin_watch.assert_fully_reclaimed("origin dropped after holder");
    holder_watch.assert_fully_reclaimed("holder stays reclaimed");

    // Order 2: drop origin runtime first while holder still retains a reference.
    let (origin_watch, holder_watch) = {
        let origin = Runtime::new();
        let holder = Runtime::new();
        let origin_watch = RealmWatch::from_realm(origin.main_realm().raw_realm_for_test());
        let holder_watch = RealmWatch::from_realm(holder.main_realm().raw_realm_for_test());
        let fn_val = origin
            .main_realm()
            .eval("(function foreignFn() { return 2; })")
            .unwrap();
        holder.main_realm().define_global("foreignFn", fn_val);
        drop(origin);
        assert!(
            origin_watch.is_realm_alive(),
            "holder's global still pins origin's foreignFn"
        );
        drop(holder);
        (origin_watch, holder_watch)
    };
    holder_watch.assert_fully_reclaimed("holder dropped after origin");
    origin_watch.assert_fully_reclaimed("origin reclaimed once holder released foreignFn");
}

#[test]
fn symbols_disposables_iterators_and_buffers_reclaim_cleanly() {
    let mut watches = Vec::new();
    for _ in 0..5 {
        let rt = Runtime::new();
        let realm = rt.main_realm();
        watches.push(RealmWatch::from_realm(realm.raw_realm_for_test()));
        realm
            .eval(
                r#"
                var sym = Symbol("local");
                var reg = Symbol.for("registered");
                var symObj = { [sym]: 1, [reg]: 2 };
                symObj.self = symObj;
                var wm = new WeakMap();
                wm.set(sym, symObj);

                var ab = new ArrayBuffer(16);
                var ta = new Uint8Array(ab);
                var dv = new DataView(ab);
                ab.ta = ta;
                ab.dv = dv;

                var ds = new DisposableStack();
                var res = { [Symbol.dispose]() {} };
                res.stack = ds;
                ds.use(res);

                var it = Iterator.from([1, 2, 3]).map(x => [x, it]).filter(Boolean);
                it.next();
                "#,
            )
            .unwrap();
        drop(rt);
    }
    for (idx, watch) in watches.iter().enumerate() {
        watch.assert_fully_reclaimed(&format!("symbols/disposables/iterators/buffers #{idx}"));
    }

    // Host-held primitive Symbol does not pin RealmState, and frees AtomDomain on drop.
    let (prim_watch, prim_sym) = {
        let rt = Runtime::new();
        let watch = RealmWatch::from_realm(rt.main_realm().raw_realm_for_test());
        let sym = rt.main_realm().eval("Symbol('host')").unwrap();
        (watch, sym)
    };
    assert_eq!(
        prim_watch.realm.strong_count(),
        0,
        "primitive Symbol should not pin RealmState"
    );
    drop(prim_sym);
    prim_watch.assert_fully_reclaimed("primitive Symbol dropped after runtime");

    // Host-held boxed Symbol stays usable and reclaims RealmState + AtomDomain on drop.
    let (boxed_watch, boxed_sym) = {
        let rt = Runtime::new();
        let watch = RealmWatch::from_realm(rt.main_realm().raw_realm_for_test());
        let sym = rt.main_realm().eval("Object(Symbol('boxed'))").unwrap();
        (watch, sym)
    };
    assert!(matches!(boxed_sym.view(), crate::ValueView::Object(_)));
    drop(boxed_sym);
    boxed_watch.assert_fully_reclaimed("boxed Symbol dropped after runtime");
}

#[test]
fn realm_teardown_reclaims_global_var_function_thrown_and_global_this_in_both_drop_orders() {
    // 1. `var o = { a: 1 }; o` — both drop orders.
    let (watch, val) = {
        let rt = Runtime::new();
        let watch = RealmWatch::from_realm(rt.main_realm().raw_realm_for_test());
        let val = rt.main_realm().eval("var o = { a: 1 }; o").unwrap();
        (watch, val)
    };
    if let crate::ValueView::Object(obj) = (val).view() {
        assert_eq!(obj.get("a"), Some(Value::number(1.0)));
        assert!(obj.prototype_slot().is_some());
    } else {
        panic!("expected object");
    }
    drop(val);
    watch.assert_fully_reclaimed("var object dropped after runtime");

    let watch = {
        let rt = Runtime::new();
        let watch = RealmWatch::from_realm(rt.main_realm().raw_realm_for_test());
        let val = rt.main_realm().eval("var o = { a: 1 }; o").unwrap();
        drop(val);
        drop(rt);
        watch
    };
    watch.assert_fully_reclaimed("var object dropped before runtime");

    // 2. `function f(){}; f` — both drop orders.
    let (watch, val) = {
        let rt = Runtime::new();
        let watch = RealmWatch::from_realm(rt.main_realm().raw_realm_for_test());
        let val = rt
            .main_realm()
            .eval("function f() { return 7; }; f")
            .unwrap();
        (watch, val)
    };
    assert!(matches!(val.view(), crate::ValueView::Function(_)));
    drop(val);
    watch.assert_fully_reclaimed("global function declaration dropped after runtime");

    let watch = {
        let rt = Runtime::new();
        let watch = RealmWatch::from_realm(rt.main_realm().raw_realm_for_test());
        let val = rt
            .main_realm()
            .eval("function f() { return 7; }; f")
            .unwrap();
        drop(val);
        drop(rt);
        watch
    };
    watch.assert_fully_reclaimed("global function declaration dropped before runtime");

    // 3. `var t = {}; throw t` — both drop orders.
    let (watch, err) = {
        let rt = Runtime::new();
        let watch = RealmWatch::from_realm(rt.main_realm().raw_realm_for_test());
        let err = rt
            .main_realm()
            .eval("var t = { tag: 9 }; throw t")
            .unwrap_err();
        (watch, err)
    };
    if let Some(crate::ValueView::Object(obj)) = err.thrown.as_deref().as_ref().map(|v| v.view()) {
        assert_eq!(obj.get("tag"), Some(Value::number(9.0)));
        assert!(obj.prototype_slot().is_some());
    } else {
        panic!("expected thrown object");
    }
    drop(err);
    watch.assert_fully_reclaimed("thrown global object dropped after runtime");

    let watch = {
        let rt = Runtime::new();
        let watch = RealmWatch::from_realm(rt.main_realm().raw_realm_for_test());
        let err = rt
            .main_realm()
            .eval("var t = { tag: 9 }; throw t")
            .unwrap_err();
        drop(err);
        drop(rt);
        watch
    };
    watch.assert_fully_reclaimed("thrown global object dropped before runtime");

    // 4. Held `Realm::global_this()` dropped before Runtime reclaims cleanly
    //    (outliving Runtime is a documented known limit tested below).
    let watch = {
        let rt = Runtime::new();
        let watch = RealmWatch::from_realm(rt.main_realm().raw_realm_for_test());
        let global_val = rt.main_realm().global_this();
        drop(global_val);
        drop(rt);
        watch
    };
    watch.assert_fully_reclaimed("held Realm::global_this() dropped before runtime");

    // 5. Free-function `crate::eval` for common global return shapes.
    let var_val = crate::eval("var o = { a: 1 }; o").unwrap();
    let var_weak = match (var_val).view() {
        crate::ValueView::Object(obj) => obj.downgrade(),
        _ => panic!("expected object"),
    };
    drop(var_val);
    assert_eq!(var_weak.strong_count(), 0, "eval var object leaked");

    let fn_val = crate::eval("function f() {}; f").unwrap();
    let fn_weak = match (fn_val).view() {
        crate::ValueView::Function(func) => func.downgrade(),
        _ => panic!("expected function"),
    };
    drop(fn_val);
    assert_eq!(fn_weak.strong_count(), 0, "eval function decl leaked");

    let err_val = crate::eval("var t = {}; throw t").unwrap_err();
    let err_weak = match err_val.thrown.as_deref().as_ref().map(|v| v.view()) {
        Some(crate::ValueView::Object(obj)) => obj.downgrade(),
        _ => panic!("expected thrown object"),
    };
    drop(err_val);
    assert_eq!(err_weak.strong_count(), 0, "eval thrown global leaked");

    // 6. Top-level global lexical closure `let f = () => f; f` breaks its
    //    realm-binding cell on teardown and reclaims once dropped.
    let (watch, lex_fn) = {
        let rt = Runtime::new();
        let watch = RealmWatch::from_realm(rt.main_realm().raw_realm_for_test());
        let val = rt.main_realm().eval("let f = () => f; f").unwrap();
        (watch, val)
    };
    drop(lex_fn);
    watch.assert_fully_reclaimed(
        "top-level global lexical self-referencing arrow dropped after runtime",
    );
}

#[test]
fn held_function_reading_global_observes_torn_down_realm_and_reclaims_on_drop() {
    let (origin_watch, read_var, read_let, pure_closure, syntax_fn) = {
        let origin = Runtime::new();
        let origin_watch = RealmWatch::from_realm(origin.main_realm().raw_realm_for_test());
        origin
            .main_realm()
            .eval(
                r#"
                var g = 42;
                let lg = 99;
                function readVar() { return g; }
                function readLet() { return lg; }
                function makePure() {
                    var local = 10;
                    return function () { return local + 5; };
                }
                var pureFn = makePure();
                function runSyntax() {
                    var spread = [...[1, 2]];
                    var sum = 0;
                    for (var x of [3, 4]) sum += x;
                    var [a, b] = [5, 6];
                    var reMatch = /a(b)/.exec("xaby")[1];
                    function* gen() { yield 7; yield 8; }
                    var genVals = [...gen()];
                    class Base { m() { return 1; } }
                    class Sub extends Base { m() { return super.m() + 1; } }
                    var tag = (s, v) => s[0] + v;
                    var tpl = tag`v=${9}`;
                    var asyncP = (async function () { return (await 20) + (await 22); })();
                    return [
                        spread.join(","),
                        sum,
                        a + ":" + b,
                        reMatch,
                        genVals.join(","),
                        new Sub().m(),
                        tpl,
                        typeof globalThis,
                        typeof asyncP.then,
                    ].join("|");
                }
                "#,
            )
            .unwrap();
        assert_eq!(
            origin.main_realm().eval("readVar()"),
            Ok(Value::number(42.0))
        );
        assert_eq!(
            origin.main_realm().eval("readLet()"),
            Ok(Value::number(99.0))
        );
        let read_var = origin.main_realm().eval("readVar").unwrap();
        let read_let = origin.main_realm().eval("readLet").unwrap();
        let pure_closure = origin.main_realm().eval("pureFn").unwrap();
        let syntax_fn = origin.main_realm().eval("runSyntax").unwrap();
        (origin_watch, read_var, read_let, pure_closure, syntax_fn)
    };

    // Invoke held functions from a second runtime after origin teardown.
    let caller = Runtime::new();
    let caller_watch = RealmWatch::from_realm(caller.main_realm().raw_realm_for_test());
    caller.main_realm().define_global("readVar", read_var);
    caller.main_realm().define_global("readLet", read_let);
    caller.main_realm().define_global("pureFn", pure_closure);
    caller.main_realm().define_global("runSyntax", syntax_fn);

    let err_var = caller
        .main_realm()
        .eval("readVar()")
        .expect_err("reading global var after teardown must throw");
    assert!(
        err_var.message.contains("ReferenceError"),
        "expected ReferenceError reading torn-down var global, got: {}",
        err_var.message
    );

    let err_let = caller
        .main_realm()
        .eval("readLet()")
        .expect_err("reading global let after teardown must throw");
    assert!(
        err_let.message.contains("ReferenceError"),
        "expected ReferenceError reading torn-down let global, got: {}",
        err_let.message
    );

    assert_eq!(
        caller.main_realm().eval("pureFn()"),
        Ok(Value::number(15.0)),
        "held closure without global lookups keeps its own captured data"
    );

    assert_eq!(
        caller.main_realm().eval("runSyntax()"),
        Ok(Value::string(
            "1,2|7|5:6|b|7,8|2|v=9|undefined|function".into()
        )),
        "held function keeps working on syntax and realm intrinsics after teardown"
    );

    drop(caller);
    drop(err_var);
    drop(err_let);
    caller_watch.assert_fully_reclaimed("caller runtime after invoking torn-down functions");
    origin_watch.assert_fully_reclaimed("origin runtime after caller released held functions");
}

#[test]
fn cross_runtime_foreign_self_cycle_reclaims_both_domains_in_either_drop_order() {
    // Order 1: rt2 creates foreign.me = foreign, drop rt1 then rt2.
    let (rt1_watch, rt2_watch) = {
        let rt1 = Runtime::new();
        let rt2 = Runtime::new();
        let rt1_watch = RealmWatch::from_realm(rt1.main_realm().raw_realm_for_test());
        let rt2_watch = RealmWatch::from_realm(rt2.main_realm().raw_realm_for_test());
        let foreign = rt1
            .main_realm()
            .eval("({ a: function () { return 1; }, b: [1, 2] })")
            .unwrap();
        rt2.main_realm().define_global("foreign", foreign);
        rt2.main_realm()
            .eval("foreign.me = foreign; var mm = new Map([[foreign, foreign]]);")
            .unwrap();
        drop(rt1);
        assert!(rt1_watch.is_realm_alive());
        drop(rt2);
        (rt1_watch, rt2_watch)
    };
    rt2_watch.assert_fully_reclaimed("rt2 dropped after rt1");
    rt1_watch.assert_fully_reclaimed("rt1 reclaimed after rt2 dropped foreign.me = foreign");

    // Order 2: rt2 creates foreign.me = foreign, drop rt2 then rt1.
    let (rt1_watch, rt2_watch) = {
        let rt1 = Runtime::new();
        let rt2 = Runtime::new();
        let rt1_watch = RealmWatch::from_realm(rt1.main_realm().raw_realm_for_test());
        let rt2_watch = RealmWatch::from_realm(rt2.main_realm().raw_realm_for_test());
        let foreign = rt1
            .main_realm()
            .eval("var G = { a: function () { return G; } }; G")
            .unwrap();
        rt2.main_realm().define_global("foreign", foreign);
        rt2.main_realm()
            .eval("foreign.me = foreign; var mm = new Map([[foreign, foreign]]);")
            .unwrap();
        drop(rt2);
        rt2_watch.assert_fully_reclaimed("rt2 dropped before rt1");
        assert!(rt1_watch.is_realm_alive());
        drop(rt1);
        (rt1_watch, rt2_watch)
    };
    rt1_watch.assert_fully_reclaimed("rt1 dropped after rt2");
    rt2_watch.assert_fully_reclaimed("rt2 stays reclaimed");

    // Order 3: drop rt1 first, THEN rt2 mutates foreign.me = foreign, then drop rt2.
    let (rt1_watch, rt2_watch) = {
        let rt1 = Runtime::new();
        let rt2 = Runtime::new();
        let rt1_watch = RealmWatch::from_realm(rt1.main_realm().raw_realm_for_test());
        let rt2_watch = RealmWatch::from_realm(rt2.main_realm().raw_realm_for_test());
        let foreign = rt1.main_realm().eval("({ a: 1 })").unwrap();
        rt2.main_realm().define_global("foreign", foreign);
        drop(rt1);
        rt2.main_realm().eval("foreign.me = foreign;").unwrap();
        drop(rt2);
        (rt1_watch, rt2_watch)
    };
    rt2_watch.assert_fully_reclaimed("rt2 dropped after post-teardown foreign self-cycle");
    rt1_watch.assert_fully_reclaimed("rt1 reclaimed after post-teardown foreign.me = foreign");
}

#[test]
fn cross_runtime_module_call_preserves_namespace_identity_across_teardown() {
    let (origin_watch, ns_b, imp_b, extra) = {
        let origin = Runtime::new();
        let origin_watch = RealmWatch::from_realm(origin.main_realm().raw_realm_for_test());
        let resolver = MapResolver::new().with("b", "export const v = 42;");
        let ns_main = origin
            .main_realm()
            .eval_module(
                None,
                r#"
                import * as nsB from 'b';
                export const cachedNs = nsB;
                export function impB() { return import('b'); }
                "#,
                "main",
                Box::new(resolver),
            )
            .unwrap();
        let crate::ValueOwned::Object(main_obj) = ns_main.into_owned() else {
            panic!("expected namespace object");
        };
        let ns_b = main_obj.get("cachedNs").expect("cachedNs export");
        let imp_b = main_obj.get("impB").expect("impB export");
        let extra = origin.main_realm().eval("({ extra: 1 })").unwrap();
        drop(main_obj);
        (origin_watch, ns_b, imp_b, extra)
    };

    let crate::ValueView::Object(ns_b_obj) = ns_b.view() else {
        panic!("expected namespace object for b");
    };
    let crate::ValueView::Function(imp_fn) = imp_b.view() else {
        panic!("expected impB function");
    };
    let host = imp_fn
        .creation_context()
        .referrer
        .host()
        .expect("module host")
        .clone();
    let ns_b_weak = ns_b_obj.downgrade();

    // Transfer the handles to a second runtime (cross-runtime module call scenario).
    let caller = Runtime::new();
    let caller_watch = RealmWatch::from_realm(caller.main_realm().raw_realm_for_test());
    caller.main_realm().define_global("nsB", ns_b);
    caller.main_realm().define_global("impB", imp_b);

    // After first teardown (`drop(origin)`), resolving 'b' yields the exact same namespace.
    let imported_1 = host
        .borrow_mut()
        .import(&crate::JsString::from("b"), None)
        .ok()
        .expect("import 'b' after first teardown");
    assert!(
        matches!((imported_1).view(), crate::ValueView::Object(obj) if ns_b_weak.upgrade().is_some_and(|orig| obj.ptr_eq(&orig))),
        "namespace identity must survive first orphan teardown"
    );
    drop(imported_1);

    // Trigger a second teardown pass on the already torn-down group.
    drop(extra);
    let imported_2 = host
        .borrow_mut()
        .import(&crate::JsString::from("b"), None)
        .ok()
        .expect("import 'b' after second teardown");
    assert!(
        matches!((imported_2).view(), crate::ValueView::Object(obj) if ns_b_weak.upgrade().is_some_and(|orig| obj.ptr_eq(&orig))),
        "namespace identity must survive repeated orphan teardowns"
    );
    drop(imported_2);
    drop(host);
    drop(caller);
    caller_watch.assert_fully_reclaimed("caller after cross-runtime module call");
    origin_watch
        .assert_fully_reclaimed("origin after caller released cross-runtime module handles");
}

#[test]
fn known_limit_host_held_self_cyclic_value_outliving_runtime_retains_domain() {
    // Documented known limit: a directly host-held value that is self-cyclic
    // without going through a global never reaches `*Data::drop` when dropped
    // after `Runtime::drop` (closing this would require `Drop` on the `Rc`
    // value wrappers, which regresses hot-path benchmarks). Dropping before
    // `Runtime::drop` reclaims cleanly.
    let cases = [
        (
            "non-global class",
            "(function () { class K { static s = K; } return K; })()",
        ),
        (
            "non-global self-cyclic object",
            "(function () { var o = {}; o.self = o; return o; })()",
        ),
    ];
    for (label, source) in cases {
        let watch_before = {
            let rt = Runtime::new();
            let watch = RealmWatch::from_realm(rt.main_realm().raw_realm_for_test());
            let v = rt.main_realm().eval(source).unwrap();
            drop(v);
            drop(rt);
            watch
        };
        watch_before.assert_fully_reclaimed(&format!("{label} dropped before runtime"));

        let (watch_after, val) = {
            let rt = Runtime::new();
            let watch = RealmWatch::from_realm(rt.main_realm().raw_realm_for_test());
            let v = rt.main_realm().eval(source).unwrap();
            (watch, v)
        };
        drop(val);
        assert!(
            watch_after.is_realm_alive(),
            "known limit for {label}: if this assertion fails, the self-cyclic orphan gap has been closed — update docs and flip this test"
        );
    }

    // Documented known limit: a `Realm::global_this()` handle held past
    // `Runtime::drop` has its own properties emptied and prototype preserved,
    // and keeps its domain alive through `global -> prototype -> intrinsics ->
    // RealmState -> global` (since `RealmState.global_this` stays a plain
    // `Option<ObjectRef>` without `RefCell`).
    let (global_watch, global_val) = {
        let rt = Runtime::new();
        let watch = RealmWatch::from_realm(rt.main_realm().raw_realm_for_test());
        rt.main_realm().eval("var marker = 123;").unwrap();
        let global_val = rt.main_realm().global_this();
        (watch, global_val)
    };
    if let crate::ValueView::Object(global_obj) = (global_val).view() {
        assert!(
            global_obj.own_property("marker").is_none(),
            "global object own properties must be emptied on realm teardown"
        );
        assert!(
            global_obj.prototype_slot().is_some(),
            "held globalThis must keep its prototype chain"
        );
    } else {
        panic!("expected globalThis object");
    }
    drop(global_val);
    assert!(
        global_watch.is_realm_alive(),
        "known limit for held Realm::global_this() outliving Runtime: if this assertion fails, update docs and flip this test"
    );
}

#[test]
fn child_realm_debt_collection_reclaims_dropped_realms_without_explicit_gc() {
    let rt = Runtime::new();
    let mut child_watches = Vec::new();
    for _ in 0..20 {
        let child = rt.create_realm();
        child_watches.push(RealmWatch::from_realm(child.raw_realm_for_test()));
        child
            .eval("var x = {}; x.self = x; Promise.resolve().then(() => {});")
            .unwrap();
        drop(child);
    }
    let reclaimed_count = child_watches
        .iter()
        .filter(|watch| !watch.is_realm_alive())
        .count();
    assert!(
        reclaimed_count > 0,
        "expected allocation-debt collection to reclaim earlier dropped child realms without explicit collect_garbage"
    );
    rt.collect_garbage();
    for (idx, watch) in child_watches.iter().enumerate() {
        assert!(
            !watch.is_realm_alive(),
            "child realm #{idx} survived explicit collect_garbage"
        );
    }
}

#[test]
fn dropping_runtimes_after_callback_heavy_and_abrupt_reentry_reclaims_all_realms() {
    let mut watches = Vec::with_capacity(10);
    for _ in 0..10 {
        let rt = Runtime::new();
        watches.push(RealmWatch::from_realm(rt.main_realm().raw_realm_for_test()));
        let result = rt.main_realm().eval(
            r#"
            let cyc = {};
            cyc.self = cyc;
            let mapped = [1, 2, 3, 4].map(x => {
              let o = { x, cyc };
              o.back = o;
              return o;
            });
            try {
              [1, 2].forEach(x => {
                if (x === 2) throw { cyc, mapped };
              });
            } catch (e) {
              void e;
            }
            function* gen() {
              let local = { cyc };
              local.self = local;
              yield local;
              yield 2;
            }
            let g = gen();
            [0].map(() => g.next().value);
            async function af() {
              await Promise.resolve(1);
              return [1, 2].reduce((a, b) => a + b, 0);
            }
            [0].forEach(() => { af(); });
            try { [1].map(function rec() { return [1].map(rec); }); } catch (_) {}
            mapped.length;
            "#,
        );
        assert_eq!(result.unwrap(), Value::number(4.0));
        drop(rt);
    }
    for (idx, watch) in watches.iter().enumerate() {
        watch.assert_fully_reclaimed(&format!("callback-heavy runtime #{idx}"));
    }
}
