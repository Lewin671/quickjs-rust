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
fn collects_cycles_through_private_fields_of_arrays_maps_and_sets() {
    let rt = new_gc_runtime();
    let realm = rt.main_realm();
    realm
        .eval(
            r#"
            var live = [], dead = [];
            (function () {
                for (const Base of [Array, Map, Set]) {
                    class C extends Base {
                        #self = [this];
                        get self() { return this.#self[0]; }
                    }
                    live.push(new C());
                    dead.push(new WeakRef(new C()));
                }
            })();
            "#,
        )
        .unwrap();
    rt.collect_garbage();
    assert_eq!(
        realm.eval("live.every(c => c.self === c)"),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        realm.eval("dead.every(ref => ref.deref() === undefined)"),
        Ok(Value::boolean(true))
    );
}

#[test]
fn deep_chain_through_private_fields_of_arrays_drops_without_stack_overflow() {
    let rt = new_gc_runtime();
    assert_eq!(
        rt.main_realm().eval(
            "class C extends Array { #next; constructor(next) { super(); this.#next = next; } } \
             let head = null; for (let i = 0; i < 100000; i++) head = new C(head); \
             head = null; 1;"
        ),
        Ok(Value::number(1.0))
    );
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
fn debt_threshold_grows_with_live_heap_and_shrinks_when_heap_drops() {
    let rt = new_gc_runtime();
    let realm = rt.main_realm();
    let atoms = realm.raw_realm_for_test().atoms().clone();

    assert_eq!(
        atoms.gc().debt_threshold(),
        crate::gc::AUTO_GC_MIN_DEBT_THRESHOLD,
        "fresh runtime must start at the minimum auto-GC debt threshold"
    );

    // Build a large live heap (~45,000 objects) that stays reachable across GC.
    realm
        .eval(
            r#"
            var liveHeap = [];
            for (let i = 0; i < 45000; i++) {
                liveHeap.push({ id: i });
            }
            "#,
        )
        .unwrap();

    rt.collect_garbage();
    let grown_threshold = atoms.gc().debt_threshold();
    assert!(
        grown_threshold >= 45_000 + 45_000 / 2,
        "expected live-proportional threshold >= 67,500 for 45,000 live objects, got {grown_threshold}"
    );
    assert_eq!(atoms.gc().allocation_debt(), 0);

    // Allocating 40,000 objects exceeds the old fixed 32,768 floor, but stays
    // below the grown live-proportional threshold (~69k), so subsequent turns
    // must NOT trigger an automatic GC.
    let collections_before = atoms.gc().normal_collection_count();
    realm
        .eval(
            r#"
            for (let i = 0; i < 40000; i++) {
                let tmp = { n: i };
            }
            "#,
        )
        .unwrap();
    realm.eval("liveHeap.length").unwrap();
    assert_eq!(
        atoms.gc().normal_collection_count(),
        collections_before,
        "debt below live-proportional threshold must not trigger auto-GC"
    );
    assert!(atoms.gc().allocation_debt() >= 40_000);

    // Dropping the large live heap and collecting must shrink the threshold
    // back down to the minimum floor (no sticky high-water mark).
    realm.eval("liveHeap = null;").unwrap();
    rt.collect_garbage();
    assert_eq!(
        atoms.gc().debt_threshold(),
        crate::gc::AUTO_GC_MIN_DEBT_THRESHOLD,
        "threshold must shrink back to floor after live heap is dropped"
    );
}

#[test]
fn cyclic_garbage_loops_and_child_realms_reclaim_under_proportional_threshold() {
    let rt = new_gc_runtime();
    let realm = rt.main_realm();
    let atoms = realm.raw_realm_for_test().atoms().clone();

    // Repeated cyclic garbage across turns must trigger automatic collection
    // while keeping the threshold at the floor (garbage does not inflate live).
    realm
        .eval(
            r#"
            var wrEarly;
            (function () {
                let a = {};
                a.self = a;
                wrEarly = new WeakRef(a);
            })();
            "#,
        )
        .unwrap();

    for _ in 0..3 {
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
    }

    assert_eq!(realm.eval("wrEarly.deref()"), Ok(Value::undefined()));
    assert!(
        atoms.gc().normal_collection_count() >= 2,
        "expected repeated cyclic garbage turns to trigger automatic collections, got {}",
        atoms.gc().normal_collection_count()
    );
    assert_eq!(
        atoms.gc().debt_threshold(),
        crate::gc::AUTO_GC_MIN_DEBT_THRESHOLD,
        "cyclic garbage must not inflate the surviving-live threshold"
    );

    // Chained microtasks allocating cyclic garbage within a single eval must
    // trigger inter-job GC (after ClearKeptObjects) so memory stays bounded.
    let microtask_collected = realm
        .eval(
            r#"
            var wrChain;
            var chainCollected = false;
            (function () {
                let cyc = {};
                cyc.self = cyc;
                wrChain = new WeakRef(cyc);
            })();
            Promise.resolve()
                .then(() => {
                    for (let i = 0; i < 35000; i++) {
                        let c = {};
                        c.self = c;
                    }
                })
                .then(() => {
                    chainCollected = wrChain.deref() === undefined;
                });
            true;
            "#,
        )
        .unwrap();
    assert_eq!(microtask_collected, Value::boolean(true));
    assert_eq!(realm.eval("chainCollected"), Ok(Value::boolean(true)));

    // Child-realm creation/drop loop with live sibling realms still reclaims
    // dropped child realms automatically via CHILD_REALM_DEBT.
    let live_child_a = rt.create_realm();
    let live_child_b = rt.create_realm();
    live_child_a.eval("var keepA = 1;").unwrap();
    live_child_b.eval("var keepB = 2;").unwrap();

    let mut dropped_realms = Vec::new();
    for _ in 0..24 {
        let child = rt.create_realm();
        dropped_realms.push(std::rc::Rc::downgrade(child.raw_realm_for_test()));
        child.eval("var c = {}; c.self = c;").unwrap();
        drop(child);
    }
    let reclaimed = dropped_realms
        .iter()
        .filter(|weak| weak.strong_count() == 0)
        .count();
    assert!(
        reclaimed > 0,
        "expected dropped child realms to be reclaimed automatically without explicit GC"
    );
    assert_eq!(live_child_a.eval("keepA"), Ok(Value::number(1.0)));
    assert_eq!(live_child_b.eval("keepB"), Ok(Value::number(2.0)));
}

#[test]
fn clean_single_eval_exit_avoids_redundant_double_full_heap_gc() {
    let rt = Runtime::new();
    let atoms = rt.main_realm().raw_realm_for_test().atoms().clone();
    let realm_weak = std::rc::Rc::downgrade(rt.main_realm().raw_realm_for_test());

    let result = rt
        .main_realm()
        .eval(
            r#"
            var ast = [];
            for (let i = 0; i < 45000; i++) {
                ast.push({ kind: "Node", id: i });
            }
            ast.length;
            "#,
        )
        .unwrap();
    assert_eq!(result, Value::number(45000.0));

    // Clean single eval with no live FinalizationRegistry must NOT run a futile
    // full-heap GC at the end of drain_promise_jobs right before Runtime drop.
    assert_eq!(
        atoms.gc().normal_collection_count(),
        0,
        "single eval without FinalizationRegistry must not run end-of-drain debt GC"
    );
    assert_eq!(atoms.gc().orphan_collection_count(), 0);

    drop(rt);

    // Dropping the runtime performs exactly one orphan teardown sweep, leaving
    // zero live RealmState allocations and zero redundant double GCs.
    assert_eq!(atoms.gc().normal_collection_count(), 0);
    assert_eq!(atoms.gc().orphan_collection_count(), 1);
    assert_eq!(atoms.gc().total_collection_count(), 1);
    assert_eq!(
        realm_weak.strong_count(),
        0,
        "clean exit orphan teardown must reclaim RealmState completely"
    );
}

#[test]
fn single_eval_and_multi_eval_preserve_finalization_registry_weak_ref_and_orphan_handles() {
    // 1. Single-eval with a live FinalizationRegistry and high debt (no explicit GC):
    //    end-of-drain debt GC MUST still run so cleanup callbacks execute before eval returns.
    {
        let rt = Runtime::new();
        let atoms = rt.main_realm().raw_realm_for_test().atoms().clone();
        rt.main_realm()
            .eval(
                r#"
                var singleEvalCleaned = false;
                var fr = new FinalizationRegistry((held) => {
                    singleEvalCleaned = held === "single-eval-target";
                });
                (function () {
                    let cyc = {};
                    cyc.self = cyc;
                    fr.register(cyc, "single-eval-target");
                })();
                for (let i = 0; i < 40000; i++) {
                    let tmp = { i };
                }
                "#,
            )
            .unwrap();
        assert_eq!(
            rt.main_realm().eval("singleEvalCleaned"),
            Ok(Value::boolean(true))
        );
        assert!(
            atoms.gc().normal_collection_count() >= 1,
            "live FinalizationRegistry with debt >= threshold must run end-of-drain GC"
        );
    }

    // 2. Multi-eval session: WeakRef ClearKeptObjects timing and FinalizationRegistry
    //    cleanup callbacks both work across turns without explicit collect_garbage().
    {
        let rt = new_gc_runtime();
        let realm = rt.main_realm();
        realm
            .eval(
                r#"
                var multiCleaned = [];
                var sameTurnKept = false;
                var frMulti = new FinalizationRegistry((held) => { multiCleaned.push(held); });
                var wrMulti;
                (function () {
                    let target = { tag: "multi" };
                    target.self = target;
                    wrMulti = new WeakRef(target);
                    frMulti.register(target, "multi-target");
                })();
                // Within the same turn, AddToKeptObjects keeps target alive even on explicit GC.
                __quickjsRustGc();
                sameTurnKept = wrMulti.deref() !== undefined && wrMulti.deref().tag === "multi";
                "#,
            )
            .unwrap();
        assert_eq!(realm.eval("sameTurnKept"), Ok(Value::boolean(true)));

        // Next turn exceeds debt threshold without calling GC: ClearKeptObjects
        // already cleared turn 1's kept target, so automatic GC collects it and
        // drains the FinalizationRegistry cleanup callback.
        realm
            .eval(
                r#"
                for (let i = 0; i < 40000; i++) {
                    let c = {};
                    c.self = c;
                }
                "#,
            )
            .unwrap();
        assert_eq!(realm.eval("wrMulti.deref()"), Ok(Value::undefined()));
        assert_eq!(
            realm.eval("multiCleaned.join(',')"),
            Ok(Value::string_from_utf8("multi-target"))
        );
    }

    // 3. Single-eval returning a host-held Value outliving Runtime: no double GC
    //    at exit, host-held Value stays valid, and dropping it reclaims the realm.
    {
        let rt = Runtime::new();
        let atoms = rt.main_realm().raw_realm_for_test().atoms().clone();
        let realm_weak = std::rc::Rc::downgrade(rt.main_realm().raw_realm_for_test());
        let escaped = rt
            .main_realm()
            .eval(
                r#"
                var ast = [];
                for (let i = 0; i < 40000; i++) {
                    ast.push({ n: i });
                }
                ({ answer: 42 })
                "#,
            )
            .unwrap();
        assert_eq!(atoms.gc().normal_collection_count(), 0);
        drop(rt);
        assert_eq!(atoms.gc().normal_collection_count(), 0);
        assert_eq!(atoms.gc().orphan_collection_count(), 1);
        if let crate::ValueView::Object(obj) = escaped.view() {
            assert_eq!(
                obj.own_property("answer").map(|p| p.value),
                Some(Value::number(42.0))
            );
        } else {
            panic!("expected escaped object");
        }
        drop(escaped);
        assert_eq!(
            realm_weak.strong_count(),
            0,
            "dropping final host-held Value must reclaim orphaned RealmState"
        );
    }
}

#[test]
fn nested_foreign_self_cycle_in_acyclic_global_reclaims_on_orphan_teardown() {
    let rt1 = Runtime::new();
    let rt1_realm = std::rc::Rc::downgrade(rt1.main_realm().raw_realm_for_test());
    let rt2 = Runtime::new();
    let rt2_realm = std::rc::Rc::downgrade(rt2.main_realm().raw_realm_for_test());

    let foreign = rt1.main_realm().eval("({ name: 'foreign' })").unwrap();
    rt2.main_realm().define_global("foreign", foreign);
    drop(rt1);

    // Nest the foreign object inside a multi-level acyclic local object graph
    // and turn the foreign object into a self-cycle after rt1 dropped.
    rt2.main_realm()
        .eval(
            r#"
            foreign.me = foreign;
            var carrier = { level1: { level2: [foreign] } };
            delete globalThis.foreign;
            "#,
        )
        .unwrap();
    drop(rt2);

    assert_eq!(
        rt2_realm.strong_count(),
        0,
        "rt2 must reclaim cleanly after early orphan global teardown"
    );
    assert_eq!(
        rt1_realm.strong_count(),
        0,
        "nested foreign self-cycle must still trigger orphaned foreign-domain sweep"
    );
}

#[test]
fn orphaned_foreign_self_cycles_reclaim_across_all_container_and_node_kinds() {
    // Run on a fresh thread so the thread-local orphaned-group counter starts
    // at 0 regardless of test scheduling order (including --test-threads=1).
    std::thread::spawn(|| {
        assert_eq!(crate::context::orphaned_live_group_count(), 0);

        let cases: &[(&str, &str, &str)] = &[
            (
                "map_key",
                "({ tag: 'map_key' })",
                "foreign.me = foreign; var holder = new Map([[foreign, 1]]); delete globalThis.foreign;",
            ),
            (
                "set_element",
                "({ tag: 'set_element' })",
                "foreign.me = foreign; var holder = new Set([foreign]); delete globalThis.foreign;",
            ),
            (
                "closure_upvalue",
                "({ tag: 'closure_upvalue' })",
                "foreign.me = foreign; var holder = ((f) => () => f)(foreign); delete globalThis.foreign;",
            ),
            (
                "bind_arg",
                "({ tag: 'bind_arg' })",
                "foreign.me = foreign; var holder = (function (x) { return x; }).bind(null, foreign); delete globalThis.foreign;",
            ),
            (
                "bind_this",
                "({ tag: 'bind_this' })",
                "foreign.me = foreign; var holder = (function () { return this; }).bind(foreign); delete globalThis.foreign;",
            ),
            (
                "eval_scope_lease",
                "({ tag: 'eval_scope_lease' })",
                "foreign.me = foreign; var holder = ((x) => { eval(''); return () => x; })(foreign); delete globalThis.foreign;",
            ),
            (
                "private_class_field",
                "({ tag: 'private_class_field' })",
                "foreign.me = foreign; class Box { #f; constructor(v) { this.#f = v; } } var holder = new Box(foreign); delete globalThis.foreign;",
            ),
            (
                "typed_array_buffer",
                "(function () { var ab = new ArrayBuffer(16); ab.me = ab; return ab; })()",
                "var holder = new Uint8Array(foreign); delete globalThis.foreign;",
            ),
            (
                "suspended_generator",
                "({ tag: 'suspended_generator' })",
                "foreign.me = foreign; function* gen(x) { yield 1; return x; } var holder = gen(foreign); holder.next(); delete globalThis.foreign;",
            ),
            (
                "iterator_helper",
                "({ tag: 'iterator_helper' })",
                "foreign.me = foreign; var holder = [foreign].values().map((x) => x); delete globalThis.foreign;",
            ),
        ];

        for &(label, origin_expr, holder_script) in cases {
            assert_eq!(
                crate::context::orphaned_live_group_count(),
                0,
                "{label}: orphaned group count must start at 0"
            );

            let rt1 = Runtime::new();
            let rt1_realm = std::rc::Rc::downgrade(rt1.main_realm().raw_realm_for_test());
            let rt2 = Runtime::new();
            let rt2_realm = std::rc::Rc::downgrade(rt2.main_realm().raw_realm_for_test());

            let foreign = rt1.main_realm().eval(origin_expr).unwrap();
            rt2.main_realm().define_global("foreign", foreign);
            drop(rt1);

            assert_eq!(
                crate::context::orphaned_live_group_count(),
                1,
                "{label}: dropping rt1 while rt2 holds foreign must register 1 orphaned group"
            );

            rt2.main_realm().eval(holder_script).unwrap();
            drop(rt2);

            assert_eq!(
                rt2_realm.strong_count(),
                0,
                "{label}: rt2 must reclaim cleanly on drop"
            );
            assert_eq!(
                rt1_realm.strong_count(),
                0,
                "{label}: orphaned foreign self-cycle in rt1 must reclaim on rt2 drop"
            );
            assert_eq!(
                crate::context::orphaned_live_group_count(),
                0,
                "{label}: orphaned group count must return to 0 after teardown"
            );
        }

        // Also verify a 3-runtime orphaned chain (rt2 -> rt1 -> rt0) drops cleanly
        // and restores the orphaned-group counter from 0 -> 1 -> 2 -> 0.
        let rt0 = Runtime::new();
        let rt0_realm = std::rc::Rc::downgrade(rt0.main_realm().raw_realm_for_test());
        let rt1 = Runtime::new();
        let rt1_realm = std::rc::Rc::downgrade(rt1.main_realm().raw_realm_for_test());
        let rt2 = Runtime::new();
        let rt2_realm = std::rc::Rc::downgrade(rt2.main_realm().raw_realm_for_test());

        let f0 = rt0.main_realm().eval("({ id: 0 })").unwrap();
        rt1.main_realm().define_global("f0", f0);
        drop(rt0);
        assert_eq!(crate::context::orphaned_live_group_count(), 1);

        let f1 = rt1
            .main_realm()
            .eval("f0.me = f0; var hold0 = new Map([[f0, 1]]); delete globalThis.f0; ({ hold0 })")
            .unwrap();
        rt2.main_realm().define_global("f1", f1);
        drop(rt1);
        assert_eq!(crate::context::orphaned_live_group_count(), 2);

        rt2.main_realm()
            .eval("f1.me = f1; var hold1 = new Set([f1]); delete globalThis.f1;")
            .unwrap();
        drop(rt2);

        assert_eq!(rt2_realm.strong_count(), 0);
        assert_eq!(rt1_realm.strong_count(), 0);
        assert_eq!(rt0_realm.strong_count(), 0);
        assert_eq!(crate::context::orphaned_live_group_count(), 0);
    })
    .join()
    .expect("orphan foreign-cycle test thread panicked");
}

#[test]
fn inline_gc_slot_resets_cleanly_across_repeated_cycles_and_weakmap_ephemerons() {
    let rt = new_gc_runtime();
    let realm = rt.main_realm();

    realm
        .eval(
            r#"
            var liveKey = { id: "live" };
            var wm = new WeakMap();
            var liveVal = { tag: "keep" };
            liveVal.self = liveVal;
            wm.set(liveKey, liveVal);
            liveVal = null;
            var liveValRef = new WeakRef(wm.get(liveKey));
            var deadRefs = [];
            "#,
        )
        .unwrap();

    for round in 0..4 {
        realm
            .eval(&format!(
                r#"
                (function () {{
                    var obj = {{ round: {round} }};
                    var arr = [obj];
                    var m = new Map([[obj, arr]]);
                    var s = new Set([m]);
                    var fn = function () {{ return obj.round + arr.length + m.size + s.size; }};
                    obj.fn = fn;
                    obj.arr = arr;
                    obj.m = m;
                    obj.s = s;
                    wm.set(obj, {{ cycleBack: obj, fn: fn }});
                    deadRefs.push(new WeakRef(obj), new WeakRef(arr), new WeakRef(fn), new WeakRef(m), new WeakRef(s));
                }})();
                "#
            ))
            .unwrap();
        rt.collect_garbage();
        assert_eq!(
            realm.eval("liveValRef.deref() !== undefined && wm.get(liveKey).tag === 'keep'"),
            Ok(Value::boolean(true)),
            "live ephemeron value must survive GC round {round}"
        );
        assert_eq!(
            realm.eval("deadRefs.every((r) => r.deref() === undefined)"),
            Ok(Value::boolean(true)),
            "cyclic Object/Array/Function/Map/Set/WeakMap nodes must reclaim in round {round}"
        );
    }
}
