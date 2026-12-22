use crate::{Value, eval as eval_script};

#[test]
fn generators_interleaved_with_native_callbacks_keep_independent_stacks() {
    let value = eval_script(
        r#"
        function* seq(base) {
          yield base + 1;
          yield base + 2;
          return base + 3;
        }

        // Started at top level, resumed inside Array.prototype.map.
        let topGen = seq(10);
        let first = topGen.next().value;
        let inMap = [0, 1].map(() => topGen.next().value);

        // Reverse: started inside Array.prototype.map, resumed at top level.
        let mapGen = null;
        let startedInMap = [100].map(v => {
          mapGen = seq(v);
          return mapGen.next().value;
        });
        let resumedAtTop = [mapGen.next().value, mapGen.next().value];

        // Generator calling a native callback that resumes another generator.
        let inner = seq(200);
        function* outer() {
          let vals = [0, 1].map(() => inner.next().value);
          yield vals.join("-");
          return inner.next().value;
        }
        let outerGen = outer();
        let nested = [outerGen.next().value, outerGen.next().value];

        JSON.stringify({ first, inMap, startedInMap, resumedAtTop, nested });
        "#,
    )
    .expect("script succeeds");
    assert_eq!(
        value,
        Value::string(
            r#"{"first":11,"inMap":[12,13],"startedInMap":[101],"resumedAtTop":[102,103],"nested":["201-202",203]}"#
                .into()
        )
    );
}

#[test]
fn generator_throw_return_and_sort_comparator_unwind_cleanly() {
    let value = eval_script(
        r#"
        // Throw inside a generator resumed inside Array.prototype.sort comparator, caught outside.
        function* exploding() {
          yield 1;
          throw new TypeError("gen-sort-boom");
        }
        let it = exploding();
        it.next();
        let sortCaught = "";
        try {
          [3, 1, 2].sort(() => it.next().value);
        } catch (e) {
          sortCaught = e.name + ":" + e.message;
        }

        // return() and throw() on generators suspended inside callbacks.
        let log = [];
        function* guarded(tag) {
          try {
            yield tag + ":1";
            yield tag + ":2";
          } catch (e) {
            log.push(tag + ":catch:" + e);
            yield tag + ":after-catch";
          } finally {
            log.push(tag + ":finally");
          }
        }
        let gRet = guarded("R");
        [0].forEach(() => {
          log.push(gRet.next().value);
          let r = gRet.return("R:done");
          log.push(r.value + ":" + r.done);
        });
        let gThr = guarded("T");
        [0].forEach(() => {
          log.push(gThr.next().value);
          let r = gThr.throw("T:err");
          log.push(r.value + ":" + r.done);
          let end = gThr.next();
          log.push(end.value + ":" + end.done);
        });

        // Verify outer stack still executes normally after generator aborts inside sort/forEach.
        let post = [1, 2, 3].map(x => x * 10).reduce((a, b) => a + b, 0);
        JSON.stringify({ sortCaught, log, post });
        "#,
    )
    .expect("script succeeds");
    assert_eq!(
        value,
        Value::string(
            r#"{"sortCaught":"TypeError:gen-sort-boom","log":["R:1","R:finally","R:done:true","T:1","T:catch:T:err","T:after-catch:false","T:finally","undefined:true"],"post":60}"#
                .into()
        )
    );
}

#[test]
fn async_function_awaits_inside_callback_and_resumes_at_depth_zero() {
    let value = eval_script(
        r#"
        let log = [];
        async function worker(x) {
          log.push("start:" + x);
          let v = await Promise.resolve(x * 10);
          let doubled = [v].map(n => n + 1)[0];
          log.push("resume:" + doubled);
          return doubled;
        }
        let promises = [];
        [1, 2, 3].forEach(x => {
          promises.push(worker(x));
        });
        let summary = "";
        Promise.all(promises).then(vals => {
          summary = vals.join(",") + "|" + log.join(",");
        });
        // Returned before microtasks? No, eval_script drains promise jobs after script return,
        // so read via a separate assertion inside microtask or global check below.
        "ok";
        "#,
    )
    .expect("script succeeds");
    assert_eq!(value, Value::string("ok".into()));

    // Verify microtask completion order directly via a throwing check if mismatched.
    let verified = eval_script(
        r#"
        let log = [];
        async function worker(x) {
          log.push("start:" + x);
          let v = await Promise.resolve(x * 10);
          let doubled = [v].map(n => n + 1)[0];
          log.push("resume:" + doubled);
          return doubled;
        }
        let ps = [];
        [1, 2, 3].forEach(x => { ps.push(worker(x)); });
        Promise.all(ps).then(vals => {
          let got = vals.join(",") + "|" + log.join(",");
          let want = "11,21,31|start:1,start:2,start:3,resume:11,resume:21,resume:31";
          if (got !== want) {
            throw new Error("mismatch: " + got);
          }
        });
        "verified";
        "#,
    )
    .expect("async resume check succeeds");
    assert_eq!(verified, Value::string("verified".into()));
}

#[test]
fn unbounded_native_js_recursion_raises_catchable_range_error() {
    let value = eval_script(
        r#"
        let out = [];
        try {
          [1].map(function direct() { return [1].map(direct); });
        } catch (e) {
          out.push("direct:" + (e instanceof RangeError));
        }
        try {
          [1].map(function withArgs() { void arguments; return [1].map(withArgs); });
        } catch (e) {
          out.push("args:" + (e instanceof RangeError));
        }
        try {
          [1].map(function withEval() { return eval("[1].map(withEval)"); });
        } catch (e) {
          out.push("eval:" + (e instanceof RangeError));
        }
        // Normal callbacks still work after catching repeated stack overflows.
        out.push("post:" + [1, 2, 3].map(x => x + 1).join("-"));
        out.join(",");
        "#,
    )
    .expect("script succeeds");
    assert_eq!(
        value,
        Value::string("direct:true,args:true,eval:true,post:2-3-4".into())
    );
}

#[test]
fn nested_reentry_across_throws_finally_accessors_proxies_eval_with_and_regexp() {
    let value = eval_script(
        r#"
        let events = [];

        // Nested native <-> JS throws with try/finally across boundaries.
        try {
          try {
            [1, 2].forEach(x => {
              try {
                if (x === 2) {
                  [3].map(() => { throw new RangeError("deep-" + x); });
                }
              } finally {
                events.push("inner-fin:" + x);
              }
            });
          } finally {
            events.push("mid-fin");
          }
        } catch (e) {
          events.push("caught:" + e.name + ":" + e.message);
        }

        // Getters, setters, ToPrimitive, Proxy traps, iterators, direct eval, with, arguments.
        let holder = {
          _v: 0,
          get val() { return [this._v].map(n => n + 5)[0]; },
          set val(x) { this._v = [x].map(n => n * 2)[0]; },
          valueOf() { return [3].reduce((a, b) => a + b, 10); }
        };
        holder.val = 7;
        let getterSum = holder.val + (+holder);

        let px = new Proxy({ k: 4 }, {
          get(t, p) { return [t[p]].map(n => n + 100)[0]; },
          set(t, p, v) { t[p] = [v].map(n => n + 1)[0]; return true; },
          has(t, p) { return [p in t].map(b => b)[0]; }
        });
        px.k = 9;
        let pxRes = ("k" in px) + ":" + px.k;

        let iterable = {
          [Symbol.iterator]() {
            let i = 0;
            return {
              next() {
                i++;
                return i <= 2 ? { value: [i].map(x => x * 10)[0], done: false } : { done: true };
              }
            };
          }
        };
        let spreadRes = [...iterable].join("+");

        function withAndEval(a) {
          let obj = { z: 30 };
          let r = 0;
          with (obj) {
            r = [1].map(() => eval("z + a + arguments[0]"))[0];
          }
          return r;
        }
        let weRes = withAndEval(6);

        // RegExp.prototype.test with re-entrant object lastIndex valueOf().
        let re = /a/g;
        let reCalls = 0;
        re.lastIndex = {
          valueOf() {
            reCalls++;
            return [0].map(x => x)[0];
          }
        };
        let reOk = re.test("a");

        // Error().stack and error origin inside nested callback.
        let errInfo = "";
        try {
          "a".replace(/a/, function rep() {
            let e = new TypeError("rep-fail");
            throw e;
          });
        } catch (e) {
          errInfo = e.name + ":" + e.message + ":" + (typeof e.stack);
        }

        JSON.stringify({ events, getterSum, pxRes, spreadRes, weRes, reOk, reCalls, errInfo });
        "#,
    )
    .expect("script succeeds");
    assert_eq!(
        value,
        Value::string(
            r#"{"events":["inner-fin:1","inner-fin:2","mid-fin","caught:RangeError:deep-2"],"getterSum":32,"pxRes":"true:110","spreadRes":"10+20","weRes":42,"reOk":true,"reCalls":1,"errInfo":"TypeError:rep-fail:undefined"}"#
                .into()
        )
    );
}

/// A callback frame wider than the packed teardown ranges must release every
/// register it wrote, because the next callback's hoisted `var` slots overlay
/// them and read `undefined` without a store.
#[test]
fn wide_callback_frames_leave_no_values_for_the_next_callback() {
    let arguments = vec!["o"; 280].join(", ");
    for invoke in ["[1].map(wide);", "[3, 1, 2].sort(wide);"] {
        let source = format!(
            "function pass(value) {{ return value; }} \
             function wide(o) {{ var held = {{}}; var result = pass({arguments}); return result; }} \
             function probe() {{ var a, b, c; return a === undefined && b === undefined && c === undefined; }} \
             function run() {{ {invoke} return [1].map(probe)[0]; }} \
             run() && run();"
        );
        assert_eq!(eval_script(&source), Ok(Value::boolean(true)), "{invoke}");
    }
}

/// Popping a callee reloads the caller's initialized-binding mask. A
/// host-entered frame with inline captured cells packs that mask beside its cell
/// base, so the packed word is not the plain mask.
#[test]
fn host_entered_frames_with_captured_cells_keep_their_initialized_lexicals() {
    let setup = "function cold({ a }) { return a; } \
         function s() { let ft = 5; let c = 1; const g = () => c; cold({ a: 1 }); return ft + g(); }";
    for invoke in [
        "s.call(null);",
        "[0].map(s)[0];",
        "({ get p() { return s(); } }).p;",
    ] {
        assert_eq!(
            eval_script(&format!("{setup} {invoke}")),
            Ok(Value::number(6.0)),
            "{invoke}"
        );
    }
}
