use crate::{Runtime, Value};

fn new_gc_runtime() -> Runtime {
    let rt = Runtime::new();
    rt.main_realm().install_test262_host();
    rt
}

#[test]
fn collects_self_and_mutual_object_array_cycles() {
    let rt = new_gc_runtime();
    let realm = rt.main_realm();

    realm
        .eval(
            r#"
            var wrSelf, wrObj, wrArr;
            (function () {
                let a = {};
                a.self = a;
                wrSelf = new WeakRef(a);

                let x = {};
                let arr = [x];
                x.b = arr;
                wrObj = new WeakRef(x);
                wrArr = new WeakRef(arr);
            })();
            "#,
        )
        .unwrap();

    let reclaimed = rt.collect_garbage();
    assert!(
        reclaimed >= 3,
        "expected >= 3 cyclic nodes reclaimed, got {reclaimed}"
    );
    assert_eq!(realm.eval("wrSelf.deref()"), Ok(Value::undefined()));
    assert_eq!(realm.eval("wrObj.deref()"), Ok(Value::undefined()));
    assert_eq!(realm.eval("wrArr.deref()"), Ok(Value::undefined()));
}

#[test]
fn collects_closure_binding_cell_named_fn_arrow_this_and_private_class_cycles() {
    let rt = new_gc_runtime();
    let realm = rt.main_realm();

    realm
        .eval(
            r#"
            var wrClosure, wrNamed, wrArrowOwner, wrClass;
            (function () {
                function makeSelfClosure() {
                    let g = () => g;
                    return g;
                }
                let g = makeSelfClosure();
                wrClosure = new WeakRef(g);

                let named = function selfRef() { return selfRef; };
                wrNamed = new WeakRef(named);

                let holder = {
                    install() {
                        this.capture = () => this;
                    }
                };
                holder.install();
                wrArrowOwner = new WeakRef(holder);

                class Secret {
                    #self = this;
                    #method() { return Secret; }
                    read() { return this.#method(); }
                }
                let inst = new Secret();
                Secret.instance = inst;
                wrClass = new WeakRef(inst);
            })();
            "#,
        )
        .unwrap();

    let reclaimed = rt.collect_garbage();
    assert!(
        reclaimed >= 6,
        "expected >= 6 cyclic nodes reclaimed, got {reclaimed}"
    );
    assert_eq!(realm.eval("wrClosure.deref()"), Ok(Value::undefined()));
    assert_eq!(realm.eval("wrNamed.deref()"), Ok(Value::undefined()));
    assert_eq!(realm.eval("wrArrowOwner.deref()"), Ok(Value::undefined()));
    assert_eq!(realm.eval("wrClass.deref()"), Ok(Value::undefined()));
}

#[test]
fn collects_proxy_map_and_set_cycles() {
    let rt = new_gc_runtime();
    let realm = rt.main_realm();

    realm
        .eval(
            r#"
            var wrProxy, wrRevocable, wrMap, wrSet;
            (function () {
                let target = {};
                let handler = {};
                let p = new Proxy(target, handler);
                target.proxy = p;
                handler.proxy = p;
                wrProxy = new WeakRef(p);

                let rtTarget = {};
                let rev = Proxy.revocable(rtTarget, {});
                rtTarget.rev = rev;
                wrRevocable = new WeakRef(rev.proxy);

                let m = new Map();
                m.set(m, { map: m });
                wrMap = new WeakRef(m);

                let s = new Set();
                s.add(s);
                wrSet = new WeakRef(s);
            })();
            "#,
        )
        .unwrap();

    let reclaimed = rt.collect_garbage();
    assert!(
        reclaimed >= 6,
        "expected >= 6 cyclic nodes reclaimed, got {reclaimed}"
    );
    assert_eq!(realm.eval("wrProxy.deref()"), Ok(Value::undefined()));
    assert_eq!(realm.eval("wrRevocable.deref()"), Ok(Value::undefined()));
    assert_eq!(realm.eval("wrMap.deref()"), Ok(Value::undefined()));
    assert_eq!(realm.eval("wrSet.deref()"), Ok(Value::undefined()));
}

#[test]
fn ephemeron_chains_stay_alive_while_root_key_lives_and_collect_dead_key_cycles() {
    let rt = new_gc_runtime();
    let realm = rt.main_realm();

    realm
        .eval(
            r#"
            var wm = new WeakMap();
            var k1 = { name: "k1" };
            var wrK1, wrK2, wrBack;
            (function () {
                let k2 = { name: "k2" };
                let back = { back: k1, self: null };
                back.self = back;
                wm.set(k1, k2);
                wm.set(k2, back);
                wrK1 = new WeakRef(k1);
                wrK2 = new WeakRef(k2);
                wrBack = new WeakRef(back);
            })();
            "#,
        )
        .unwrap();

    // While `k1` is rooted globally, `k2` and `back` are reachable via `wm` ephemerons!
    rt.collect_garbage();
    assert_eq!(
        realm.eval("wm.get(wm.get(k1)).back === k1"),
        Ok(Value::boolean(true))
    );

    // Clear `k1` (and avoid deref keeping them alive across turns); now the entire
    // k1 -> k2 -> back -> k1 ephemeron cycle is unreachable and must be collected!
    realm.eval("k1 = null;").unwrap();
    let reclaimed = rt.collect_garbage();
    assert!(
        reclaimed >= 1,
        "expected ephemeron cycle reclaimed, got {reclaimed}"
    );
    assert_eq!(realm.eval("wrK1.deref()"), Ok(Value::undefined()));
    assert_eq!(realm.eval("wrK2.deref()"), Ok(Value::undefined()));
    assert_eq!(realm.eval("wrBack.deref()"), Ok(Value::undefined()));
}

#[test]
fn deep_ephemeron_chain_marks_and_reclaims_linearly_without_stack_overflow() {
    let rt = new_gc_runtime();
    let realm = rt.main_realm();

    realm
        .eval(
            r#"
            var deepWm = new WeakMap();
            var head = {};
            var wrTail;
            (function () {
                let cur = head;
                for (let i = 0; i < 5000; i++) {
                    let next = { depth: i + 1 };
                    deepWm.set(cur, next);
                    cur = next;
                }
                cur.back = head; // close a 5,000-step ephemeron cycle!
                wrTail = new WeakRef(cur);
            })();
            "#,
        )
        .unwrap();

    rt.collect_garbage();
    assert_eq!(
        realm.eval("wrTail.deref().depth"),
        Ok(Value::number(5000.0))
    );

    realm.eval("head = null;").unwrap();
    let reclaimed = rt.collect_garbage();
    assert!(
        reclaimed >= 5000,
        "expected >= 5000 ephemeron nodes reclaimed, got {reclaimed}"
    );
    assert_eq!(realm.eval("wrTail.deref()"), Ok(Value::undefined()));
}

#[test]
fn weak_ref_kept_alive_persists_within_turn_and_clears_across_microtasks() {
    let rt = new_gc_runtime();
    let realm = rt.main_realm();

    let result = realm
        .eval(
            r#"
            let sameTurnAlive = false;
            let microtask1KeptByDeref = false;
            let microtask2Collected = false;

            let wr = (function () {
                let cyclic = { tag: "kept" };
                cyclic.self = cyclic;
                return new WeakRef(cyclic);
            })();

            // Same synchronous turn: AddToKeptObjects from `new WeakRef` keeps `cyclic` alive!
            __quickjsRustGc();
            sameTurnAlive = wr.deref() !== undefined && wr.deref().tag === "kept";

            Promise.resolve()
                .then(() => {
                    // Calling deref() BEFORE gc in this microtask re-adds target to KeptAlive
                    // for the remainder of this microtask job!
                    let v = wr.deref();
                    __quickjsRustGc();
                    microtask1KeptByDeref = v !== undefined && wr.deref() === v;
                })
                .then(() => {
                    // New microtask job: previous job's KeptAlive was cleared by ClearKeptObjects()!
                    __quickjsRustGc();
                    microtask2Collected = wr.deref() === undefined;
                });

            true;
            "#,
        )
        .unwrap();
    assert_eq!(result, Value::boolean(true));
    assert_eq!(
        realm.eval("sameTurnAlive && microtask1KeptByDeref && microtask2Collected"),
        Ok(Value::boolean(true))
    );
}

#[test]
fn finalization_registry_runs_cleanup_in_microtask_and_honors_unregister() {
    let rt = new_gc_runtime();
    let realm = rt.main_realm();

    realm
        .eval(
            r#"
            var log = [];
            var syncRanEarly = false;
            var tokenKeep = {};
            var tokenCancelBeforeGc = {};
            var tokenCancelAfterGc = {};

            var fr = new FinalizationRegistry((held) => {
                log.push(held);
                if (held === "first") {
                    // Unregistering a sibling cell from inside cleanupCallback must prevent it!
                    fr.unregister(tokenKeep);
                }
            });

            (function () {
                let acyclic = {};
                let cyclic = {};
                cyclic.self = cyclic;
                let canceled1 = {};
                let canceled2 = {};
                let canceledInCb = {};

                fr.register(acyclic, "first");
                fr.register(cyclic, "cyclic");
                fr.register(canceled1, "canceled-before-gc", tokenCancelBeforeGc);
                fr.register(canceled2, "canceled-after-gc", tokenCancelAfterGc);
                fr.register(canceledInCb, "canceled-in-callback", tokenKeep);
            })();

            let removedBefore = fr.unregister(tokenCancelBeforeGc);
            __quickjsRustGc();
            // Cleanup must NEVER run synchronously inside $262.gc()!
            syncRanEarly = log.length !== 0;
            // Unregistering AFTER $262.gc() (before microtask runs) must still remove the cell!
            let removedAfter = fr.unregister(tokenCancelAfterGc);

            globalThis.checkFlags = removedBefore && removedAfter && !syncRanEarly;
            "#,
        )
        .unwrap();

    assert_eq!(
        realm.eval("globalThis.checkFlags"),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        realm.eval("log.slice().sort().join(',')"),
        Ok(Value::string_from_utf8("cyclic,first"))
    );
}

#[test]
fn unregistered_symbols_work_as_weak_targets_and_reclaim_after_dead_symbol_key_cycles() {
    let rt = new_gc_runtime();
    let realm = rt.main_realm();

    realm
        .eval(
            r#"
            var cleanedSym = false;
            var fr = new FinalizationRegistry((h) => { cleanedSym = h === "sym-dead"; });
            var ws = new WeakSet();
            var wm = new WeakMap();
            var wrSym;

            (function () {
                let sym = Symbol("ephemeral");
                wrSym = new WeakRef(sym);
                ws.add(sym);
                wm.set(sym, { payload: 123 });
                fr.register(sym, "sym-dead");

                let carrier = { [sym]: 99 };
                carrier.self = carrier;
            })();
            "#,
        )
        .unwrap();

    rt.collect_garbage();
    assert_eq!(realm.eval("wrSym.deref()"), Ok(Value::undefined()));
    // Trigger a microtask turn so the queued FinalizationCleanup job runs.
    assert_eq!(realm.eval("cleanedSym"), Ok(Value::boolean(true)));
}

#[test]
fn host_escaped_values_survive_collection_until_host_drops_them() {
    let rt = new_gc_runtime();
    let realm = rt.main_realm();

    let escaped = realm
        .eval(
            r#"
            var wrEscaped;
            (function () {
                let obj = { answer: 42, items: [10, 20, 30] };
                obj.self = obj;
                wrEscaped = new WeakRef(obj);
                return obj;
            })()
            "#,
        )
        .unwrap();

    // `escaped` is held by Rust host code on the stack; GC MUST preserve it!
    rt.collect_garbage();
    assert_eq!(
        realm.eval("wrEscaped.deref() !== undefined && wrEscaped.deref().answer === 42"),
        Ok(Value::boolean(true))
    );

    realm.define_global("reattached", escaped);
    assert_eq!(
        realm.eval("reattached.items[2] === 30 && reattached.self === reattached"),
        Ok(Value::boolean(true))
    );

    // Once detached from both globalThis and Rust host handles, GC reclaims it!
    realm.eval("delete globalThis.reattached;").unwrap();
    rt.collect_garbage();
    assert_eq!(realm.eval("wrEscaped.deref()"), Ok(Value::undefined()));
}

#[test]
fn weak_map_and_weak_set_have_zero_aba_false_positives_across_address_reuse() {
    let rt = new_gc_runtime();
    let realm = rt.main_realm();

    realm
        .eval(
            r#"
            var wm = new WeakMap();
            var ws = new WeakSet();
            for (let i = 0; i < 1000; i++) {
                let temp = { index: i };
                wm.set(temp, i);
                ws.add(temp);
            }
            "#,
        )
        .unwrap();

    // Check both before explicit GC (opportunistic pruning) and after explicit GC
    // (when Weak shells have been dropped and allocator addresses can be reused).
    assert_eq!(
        realm.eval(
            r#"
            let hitsBeforeGc = 0;
            for (let i = 0; i < 1000; i++) {
                let fresh = { index: i };
                if (wm.has(fresh) || ws.has(fresh) || wm.get(fresh) !== undefined) {
                    hitsBeforeGc++;
                }
            }
            hitsBeforeGc;
            "#,
        ),
        Ok(Value::number(0.0))
    );

    rt.collect_garbage();

    assert_eq!(
        realm.eval(
            r#"
            let hitsAfterGc = 0;
            for (let i = 0; i < 1000; i++) {
                let fresh = { index: i };
                if (wm.has(fresh) || ws.has(fresh) || wm.get(fresh) !== undefined) {
                    hitsAfterGc++;
                }
            }
            hitsAfterGc;
            "#,
        ),
        Ok(Value::number(0.0))
    );
}

#[test]
fn quiescent_allocation_debt_triggers_automatic_cycle_collection() {
    let rt = new_gc_runtime();
    let realm = rt.main_realm();

    // Turn 1: create one cyclic object and retain only a WeakRef to it.
    realm
        .eval(
            r#"
            var wrAuto;
            (function () {
                let leak = {};
                leak.self = leak;
                wrAuto = new WeakRef(leak);
            })();
            "#,
        )
        .unwrap();

    // Turn 2: exceed the 32,768-node allocation debt without calling collect_garbage()
    // or $262.gc(); end-of-turn quiescent drain must automatically collect cycles!
    realm
        .eval(
            r#"
            for (let i = 0; i < 35000; i++) {
                let c = {};
                c.self = c;
            }
            "#,
        )
        .unwrap();

    assert_eq!(realm.eval("wrAuto.deref()"), Ok(Value::undefined()));
}

#[test]
fn collects_accessor_bound_promise_iterator_helper_generator_and_eval_cycles() {
    let rt = new_gc_runtime();
    let realm = rt.main_realm();

    realm
        .eval(
            r#"
            var wrAcc, wrBound, wrPromise, wrHelper, wrGen, wrEval;
            (function () {
                let acc = {
                    get self() { return acc; },
                    set self(_v) {}
                };
                wrAcc = new WeakRef(acc);

                let boundObj = {};
                boundObj.fn = (function (x) { return x; }).bind(boundObj, boundObj);
                wrBound = new WeakRef(boundObj);

                let resolver;
                let p = new Promise((res) => { resolver = res; });
                p.resolver = resolver;
                p.chained = p.then(() => p);
                wrPromise = new WeakRef(p);

                let helper;
                helper = [1, 2, 3].values().map(() => helper);
                wrHelper = new WeakRef(helper);

                function* g() { yield 1; }
                let genObj = g();
                genObj.self = genObj;
                wrGen = new WeakRef(genObj);

                (function () {
                    eval("var dynFn = function() { return dynFn; }; wrEval = new WeakRef(dynFn);");
                })();
            })();
            "#,
        )
        .unwrap();

    let reclaimed = rt.collect_garbage();
    assert!(
        reclaimed >= 8,
        "expected >= 8 cyclic nodes reclaimed, got {reclaimed}"
    );
    assert_eq!(realm.eval("wrAcc.deref()"), Ok(Value::undefined()));
    assert_eq!(realm.eval("wrBound.deref()"), Ok(Value::undefined()));
    assert_eq!(realm.eval("wrPromise.deref()"), Ok(Value::undefined()));
    assert_eq!(realm.eval("wrHelper.deref()"), Ok(Value::undefined()));
    assert_eq!(realm.eval("wrGen.deref()"), Ok(Value::undefined()));
    assert_eq!(realm.eval("wrEval.deref()"), Ok(Value::undefined()));
}

#[test]
fn finalization_holdings_keep_target_alive_and_dead_registry_does_not_fire() {
    let rt = new_gc_runtime();
    let realm = rt.main_realm();

    realm
        .eval(
            r#"
            var deadRegistryFired = false;
            var liveHoldingsFired = false;
            var wrHeldTarget;

            var liveFr = new FinalizationRegistry(() => { liveHoldingsFired = true; });
            (function () {
                let target = { aliveViaHoldings: true };
                target.self = target;
                // Holdings indirectly retains `target`: target MUST stay alive!
                liveFr.register(target, { keep: target });
                wrHeldTarget = new WeakRef(target);

                // Unreachable cyclic FinalizationRegistry whose target also dies:
                let deadFr = new FinalizationRegistry(() => { deadRegistryFired = true; });
                deadFr.self = deadFr;
                let victim = {};
                deadFr.register(victim, "nope");
            })();
            "#,
        )
        .unwrap();

    rt.collect_garbage();
    assert_eq!(
        realm.eval("wrHeldTarget.deref() !== undefined && wrHeldTarget.deref().aliveViaHoldings"),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        realm.eval("!liveHoldingsFired && !deadRegistryFired"),
        Ok(Value::boolean(true))
    );
}

#[test]
fn deep_cyclic_ring_tears_down_iteratively_without_stack_overflow() {
    let rt = new_gc_runtime();
    let realm = rt.main_realm();

    realm
        .eval(
            r#"
            var wrRingHead;
            (function () {
                let head = { id: 0 };
                let cur = head;
                for (let i = 1; i < 25000; i++) {
                    let next = { id: i };
                    cur.next = next;
                    cur = next;
                }
                cur.next = head;
                wrRingHead = new WeakRef(head);
            })();
            "#,
        )
        .unwrap();

    let reclaimed = rt.collect_garbage();
    assert!(
        reclaimed >= 25000,
        "expected >= 25000 ring nodes reclaimed, got {reclaimed}"
    );
    assert_eq!(realm.eval("wrRingHead.deref()"), Ok(Value::undefined()));
}

#[test]
fn deferred_gc_registration_skips_primitive_containers_and_registers_on_first_cyclic_edge() {
    let rt = new_gc_runtime();
    let realm = rt.main_realm();

    let prim_obj = realm
        .eval("({ a: 1, b: 'text', c: true, d: null })")
        .unwrap();
    let prim_arr = realm.eval("([1, 2, 'three', false])").unwrap();
    assert!(!prim_obj.as_object().unwrap().is_gc_registered());
    assert!(!prim_arr.as_array().unwrap().is_gc_registered());

    // Dictionary transition with primitive-only properties stays unregistered.
    let dict_prim = realm
        .eval(
            "(() => { let o = {}; for (let i = 0; i < 140; i++) o['k' + i] = i; delete o.k0; return o; })()",
        )
        .unwrap();
    assert!(!dict_prim.as_object().unwrap().is_gc_registered());

    // First cycle-capable write via every mutation route registers immediately
    // and every resulting cycle is reclaimed by collect_garbage().
    realm
        .eval(
            r#"
            var wrs = [];
            (function () {
                // 1. Property set (mono/poly IC & dynamic)
                let a = { x: 1 };
                a.x = a;
                wrs.push(new WeakRef(a));

                // 2. Object.defineProperty data & accessor
                let b = { n: 2 };
                Object.defineProperty(b, 'self', { value: b, configurable: true });
                wrs.push(new WeakRef(b));

                let c = { n: 3 };
                Object.defineProperty(c, 'g', { get() { return c; }, configurable: true });
                wrs.push(new WeakRef(c));

                // 3. Object.setPrototypeOf + child back-edge
                let p = { tag: 1 };
                let ch = Object.create(p);
                p.child = ch;
                wrs.push(new WeakRef(p), new WeakRef(ch));

                let sp1 = { k: 1 };
                let sp2 = { k: 2 };
                Object.setPrototypeOf(sp2, sp1);
                sp1.back = sp2;
                wrs.push(new WeakRef(sp1), new WeakRef(sp2));

                // 4. Array dense overwrite, push, and splice
                let arr1 = [1, 2, 3];
                arr1[1] = arr1;
                wrs.push(new WeakRef(arr1));

                let arr2 = [1];
                arr2.push(arr2);
                wrs.push(new WeakRef(arr2));

                let arr3 = [1, 2];
                arr3.splice(0, 1, arr3);
                wrs.push(new WeakRef(arr3));

                // 5. Array named property / prototype
                let arr4 = [1, 2];
                arr4.selfRef = arr4;
                wrs.push(new WeakRef(arr4));

                // 6. Class field / private field
                class Box {
                    #p;
                    constructor() { this.#p = this; }
                }
                wrs.push(new WeakRef(new Box()));
            })();
            "#,
        )
        .unwrap();

    let reclaimed = rt.collect_garbage();
    assert!(
        reclaimed >= 11,
        "expected >= 11 cyclic objects/arrays reclaimed, got {reclaimed}"
    );
    assert_eq!(
        realm.eval("wrs.every((w) => w.deref() === undefined)"),
        Ok(Value::boolean(true))
    );

    // Registration transitions on direct inspection.
    let reg_obj = realm.eval("let o = { a: 1 }; o.b = {}; o").unwrap();
    let reg_arr = realm.eval("let a = [1, 2]; a[0] = {}; a").unwrap();
    assert!(reg_obj.as_object().unwrap().is_gc_registered());
    assert!(reg_arr.as_array().unwrap().is_gc_registered());
}

#[test]
fn host_held_unregistered_object_and_array_reclaim_orphaned_domain_on_drop() {
    let rt = new_gc_runtime();
    let realm = rt.main_realm();
    let obj = realm.eval("({ a: 1, b: 'ok' })").unwrap();
    let arr = realm.eval("([1, 2, 3])").unwrap();
    let domain_weak = obj.as_object().unwrap().domain().downgrade();
    assert!(!obj.as_object().unwrap().is_gc_registered());
    assert!(!arr.as_array().unwrap().is_gc_registered());
    drop(rt);
    // Still alive while host holds obj & arr.
    assert!(domain_weak.is_live());
    drop(obj);
    assert!(domain_weak.is_live());
    drop(arr);
    // Dropping final unregistered host handle triggers drop_orphaned() -> sweeps domain!
    assert!(
        !domain_weak.is_live(),
        "AtomDomain leaked after dropping last unregistered host-held object/array"
    );
}
