//! Callbacks of native loops: what one call may leave behind for the next, and
//! what ends the loop early. The array and collection semantics themselves are
//! compared with QuickJS-NG by the `native-iteration-*` and `native-sort-*`
//! fixtures.

use crate::{Runtime, RuntimeOptions, Value, eval as eval_script, eval_test262};

/// Every loop over a callback, as `run(callback)` over three elements.
const LOOPS: &str = r#"
    const LOOPS = {
        forEach: f => [1, 2, 3].forEach(f), map: f => [1, 2, 3].map(f), filter: f => [1, 2, 3].filter(f),
        some: f => [1, 2, 3].some(f), every: f => [1, 2, 3].every(v => { f(v); return true; }),
        find: f => [1, 2, 3].find(f), findIndex: f => [1, 2, 3].findIndex(f),
        findLast: f => [1, 2, 3].findLast(f), findLastIndex: f => [1, 2, 3].findLastIndex(f),
        flatMap: f => [1, 2, 3].flatMap(f), reduce: f => [1, 2, 3].reduce((_, v) => f(v), 0),
        reduceRight: f => [1, 2, 3].reduceRight((_, v) => f(v), 0), sort: f => [3, 2, 1].sort(f),
        toSorted: f => [3, 2, 1].toSorted(f), from: f => Array.from([1, 2, 3], f),
        fromLike: f => Array.from({ length: 3, 0: 1, 1: 2, 2: 3 }, f),
        typedForEach: f => new Int32Array([1, 2, 3]).forEach(f), typedMap: f => new Int32Array([1, 2, 3]).map(f),
        typedSort: f => new Int32Array([3, 2, 1]).sort(f), typedReduce: f => new Int32Array(3).reduce((_, v) => f(v), 0),
        mapForEach: f => new Map([[1, 1], [2, 2], [3, 3]]).forEach(f), setForEach: f => new Set([1, 2, 3]).forEach(f),
    };
"#;

#[test]
fn a_callback_starts_with_clean_locals_in_every_loop() {
    // `kept` is written by one call only; the next must not see it, and neither
    // may a call after one that threw.
    let source = format!(
        "{LOOPS}
        const wrong = [];
        for (const name in LOOPS) {{
            let calls = 0, stale = 0;
            const callback = function (value) {{
                if (kept !== undefined) stale++;
                var kept = {{ value }};
                var other = calls++;
                if (calls === 5) throw kept;
                return 0;
            }};
            for (let i = 0; i < 4; i++) try {{ LOOPS[name](callback); }} catch (e) {{ if (!e.value && e.value !== 0) wrong.push(name + e); }}
            if (stale !== 0 || calls < 6) wrong.push(name + stale + ':' + calls);
        }}
        wrong.join();"
    );
    assert_eq!(
        eval_script(&source),
        Ok(Value::string(String::new().into()))
    );
}

#[test]
fn runaway_recursion_through_every_loop_is_a_range_error() {
    let source = format!(
        "{LOOPS}
        const wrong = [];
        for (const name in LOOPS) {{
            let depth = 0, deepest = 0;
            const callback = () => {{ depth++; if (depth > deepest) deepest = depth; LOOPS[name](callback); depth--; }};
            try {{ callback(); wrong.push(name); }} catch (e) {{ if (!(e instanceof RangeError) || deepest < 20) wrong.push(name + e + deepest); }}
            depth = 0;
            let after = 0;
            LOOPS[name](() => {{ after++; return 0; }});
            if (after < 2) wrong.push(name + ' after ' + after);
        }}
        wrong.join();"
    );
    let runtime = Runtime::with_options(RuntimeOptions {
        max_js_frames: 200,
        ..RuntimeOptions::default()
    })
    .expect("runtime options");
    assert_eq!(
        runtime.create_realm().eval(&source),
        Ok(Value::string(String::new().into()))
    );
}

#[test]
fn an_interrupt_stops_a_native_loop() {
    let source = format!(
        "{LOOPS}
        var finished = 0;
        const busy = () => {{ for (let i = 0; i < 1e9; i++); finished++; return 0; }};
        LOOPS[loop](busy);"
    );
    for name in ["forEach", "map", "reduce", "sort", "setForEach", "typedMap"] {
        let runtime = Runtime::new();
        let realm = runtime.create_realm();
        let mut polls = 0;
        runtime.set_interrupt_handler(Some(Box::new(move || {
            polls += 1;
            polls > 3
        })));
        let error = realm
            .eval(&format!("var loop = '{name}'; {source}"))
            .expect_err("interrupted");
        assert!(error.message.contains("interrupted"), "{error:?}");
        runtime.set_interrupt_handler(None);
        assert_eq!(
            realm.eval("finished + [1, 2].map(v => v + 1).join();"),
            Ok(Value::string("02,3".into()))
        );
    }
}

#[test]
fn callbacks_run_in_the_realm_that_created_them() {
    assert_eq!(
        eval_test262(
            r#"
            const other = __quickjsRustCreateRealm();
            other.evalScript("var tag = 'other'; var sloppy = function () { return this === globalThis && tag; };"
                + "var fail = function () { return missing; }; var list = [1, 2];");
            var tag = 'main';
            const g = other.global, seen = [];
            seen.push([1, 2].map(g.sloppy).join());
            seen.push([1, 2].map(g.sloppy) instanceof Array, g.list.map(v => v) instanceof Array);
            seen.push(g.Array.prototype.map.call([1], () => tag) instanceof Array);
            seen.push(g.list.map(() => tag).join());
            try { [1].forEach(g.fail); } catch (e) { seen.push(e instanceof g.ReferenceError); }
            try { g.list.forEach(1); } catch (e) { seen.push(e instanceof g.TypeError); }
            seen.push([2, 1].sort(g.evalFunction = other.evalScript("(a, b) => { tag += '!'; return a - b; }")).join(), g.tag, tag);
            seen.join("|");
            "#
        ),
        Ok(Value::string(
            "other,other|true|false|false|main,main|true|true|1,2|other!|main".into()
        ))
    );
}

#[test]
fn a_callback_released_by_its_own_loop_stays_callable() {
    assert_eq!(
        eval_script(
            r#"
            let log = [];
            let holder = { f(v) { holder = null; let own = { v }; log.push(own.v); return own; } };
            const out = [1, 2, 3].map(holder.f);
            let set = new Set([1, 2]);
            set.forEach(v => { set = null; log.push(v); });
            let list = [{ n: 1 }, { n: 2 }];
            list.forEach((v, i, all) => { list = null; all.length = 0; log.push(v.n); });
            out.map(o => o.v).join() + "|" + log.join();
            "#
        ),
        Ok(Value::string("1,2,3|1,2,3,1,2,1".into()))
    );
}

#[test]
fn late_function_and_scope_changes_reach_the_next_callback() {
    assert_eq!(
        eval_script(
            r#"
            var shared = 1;
            const seen = [];
            let late;
            [1, 2, 3].forEach(v => {
                seen.push(typeof added, shared, late === undefined);
                if (v === 1) { globalThis.added = v; late = v; shared = "text"; }
                if (v === 2) { delete globalThis.added; Object.defineProperty(globalThis, "shared", { value: 9 }); }
            });
            seen.join();
            "#
        ),
        Ok(Value::string(
            "undefined,1,true,number,text,false,undefined,9,false".into()
        ))
    );
}

/// One session serves all calls of a loop, and a call that leaves it starts
/// another.
#[cfg(feature = "perf-counters")]
#[test]
fn one_session_serves_a_whole_loop() {
    let sessions = |source: &str| {
        crate::reset_counters();
        eval_script(source).expect("source must evaluate");
        crate::counters()
            .expect("counters")
            .shared_stack_callback_entries
    };
    let list = "const list = Array.from({ length: 50 }, (_, i) => i);";
    let base = sessions(list);
    for call in [
        "list.forEach(v => v + 1);",
        "list.map(v => v + 1);",
        "list.reduce((s, v) => s + v, 0);",
        "list.filter(v => v % 2);",
        "list.sort((a, b) => b - a);",
        "new Set(list).forEach(v => v);",
        "new Float64Array(list).map(v => v * 2);",
        "const twice = v => v * 2; list.forEach(v => twice(v));",
    ] {
        assert_eq!(sessions(&format!("{list} {call}")) - base, 1, "{call}");
    }
    assert_eq!(sessions(&format!("{list} [].forEach(v => v);")) - base, 0);
}
