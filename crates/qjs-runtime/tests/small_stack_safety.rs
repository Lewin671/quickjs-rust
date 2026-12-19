//! Small-stack (2 MiB) embedder safety regression tests for native recursion
//! and teardown chains (T085).
//!
//! Every test runs inside an explicit 2 MiB OS worker thread (no reliance on
//! the CLI's 16 MiB stack and no wall-clock timeouts) to prove that deep JS
//! structures either complete iteratively or raise a catchable JS error via
//! `StackPolicy` instead of aborting the process.

use qjs_runtime::{MapResolver, Realm, Runtime, RuntimeOptions, Value};

const SMALL_STACK_BYTES: usize = 2 * 1024 * 1024;

fn run_on_small_stack<F>(name: &str, f: F)
where
    F: FnOnce() + Send + 'static,
{
    let handle = std::thread::Builder::new()
        .name(name.to_owned())
        .stack_size(SMALL_STACK_BYTES)
        .spawn(f)
        .expect("spawn 2 MiB worker thread");
    if let Err(payload) = handle.join() {
        std::panic::resume_unwind(payload);
    }
}

fn realm_2mb() -> (Runtime, Realm) {
    let rt = Runtime::with_options(RuntimeOptions {
        native_stack_bytes: 512 * 1024,
        emergency_stack_bytes: 128 * 1024,
        max_js_frames: 200_000,
    })
    .expect("valid runtime options");
    let realm = rt.create_realm();
    (rt, realm)
}

#[test]
fn repro1_array_join_to_string_throws_catchable_range_error() {
    run_on_small_stack("repro1_join", || {
        let (_rt, realm) = realm_2mb();
        let val = realm
            .eval(
                "var a = [];\n\
                 for (var i = 0; i < 100000; i++) a = [a];\n\
                 var caught = 'none';\n\
                 try { String(a); } catch (e) { caught = e.name; }\n\
                 caught;",
            )
            .expect("should catch RangeError");
        assert_eq!(val, Value::string_from_utf8("RangeError"));
    });
}

#[test]
fn repro2_array_flat_infinity_throws_catchable_range_error() {
    run_on_small_stack("repro2_flat", || {
        let (_rt, realm) = realm_2mb();
        let val = realm
            .eval(
                "var a = [];\n\
                 for (var i = 0; i < 100000; i++) a = [a];\n\
                 var caught = 'none';\n\
                 try { a.flat(Infinity); } catch (e) { caught = e.name; }\n\
                 caught;",
            )
            .expect("should catch RangeError");
        assert_eq!(val, Value::string_from_utf8("RangeError"));
    });
}

#[test]
fn repro3_deep_closure_upvalue_chain_drops_without_overflow() {
    run_on_small_stack("repro3_closure_drop", || {
        let (_rt, realm) = realm_2mb();
        let val = realm
            .eval(
                "var f = null;\n\
                 for (var i = 0; i < 100000; i++) {\n\
                   let g = f;\n\
                   f = function() { return g; };\n\
                 }\n\
                 f = null;\n\
                 'ok';",
            )
            .expect("closure chain drop should succeed");
        assert_eq!(val, Value::string_from_utf8("ok"));
    });
}

#[test]
fn repro4_deep_bound_function_chain_drops_and_invokes_without_overflow() {
    run_on_small_stack("repro4_bound_drop", || {
        let (_rt, realm) = realm_2mb();
        let val = realm
            .eval(
                "var f = function(x) { return x + 1; };\n\
                 for (var i = 0; i < 200000; i++) {\n\
                   f = f.bind(null);\n\
                   Object.defineProperty(f, 'name', { value: '' });\n\
                 }\n\
                 var res = f(41);\n\
                 f = null;\n\
                 res;",
            )
            .expect("bound chain invoke and drop should succeed");
        assert_eq!(val, Value::number(42.0));
    });
}

#[test]
fn repro5_deep_prototype_chain_operations_are_iterative() {
    run_on_small_stack("repro5_proto_chain", || {
        let (_rt, realm) = realm_2mb();
        let val = realm
            .eval(
                "function Root() {}\n\
                 var root = new Root();\n\
                 var o = root;\n\
                 for (var i = 0; i < 100000; i++) o = Object.create(o);\n\
                 var hasMissing = ('x' in o);\n\
                 var getMissing = (o.x === undefined);\n\
                 o.x = 7;\n\
                 var getOwn = o.x;\n\
                 var inst = (o instanceof Root);\n\
                 var isProto = Root.prototype.isPrototypeOf(o);\n\
                 o = null;\n\
                 [hasMissing, getMissing, getOwn, inst, isProto].join(',');",
            )
            .expect("deep prototype chain operations should succeed");
        assert_eq!(val, Value::string_from_utf8("false,true,7,true,true"));
    });
}

#[test]
fn cyclic_flat_to_locale_string_and_apply_throw_catchable_range_error() {
    run_on_small_stack("cyclic_native_recursions", || {
        let (_rt, realm) = realm_2mb();
        let val = realm
            .eval(
                "var results = [];\n\
                 var cyc = []; cyc[0] = cyc;\n\
                 try { cyc.flat(Infinity); results.push('no'); } catch (e) { results.push(e.name); }\n\
                 var deep = [];\n\
                 for (var i = 0; i < 10000; i++) deep = [deep];\n\
                 try { deep.toLocaleString(); results.push('no'); } catch (e) { results.push(e.name); }\n\
                 var ap = Function.prototype.apply;\n\
                 var a = [ap, null]; a[1] = a;\n\
                 try { ap.apply(ap, a); results.push('no'); } catch (e) { results.push(e.name); }\n\
                 results.join(',');",
            )
            .expect("all cyclic native paths should catch RangeError");
        assert_eq!(
            val,
            Value::string_from_utf8("RangeError,RangeError,RangeError")
        );
    });
}

#[test]
fn deep_promise_chain_drops_without_overflow() {
    run_on_small_stack("promise_chain_drop", || {
        let (_rt, realm) = realm_2mb();
        let val = realm
            .eval(
                "var resolveRoot;\n\
                 var p = new Promise(function(r) { resolveRoot = r; });\n\
                 var cur = p;\n\
                 for (var i = 0; i < 60000; i++) {\n\
                   cur = cur.then(function(x) { return x; });\n\
                 }\n\
                 cur = null;\n\
                 p = null;\n\
                 resolveRoot = null;\n\
                 'ok';",
            )
            .expect("promise reaction chain drop should succeed");
        assert_eq!(val, Value::string_from_utf8("ok"));
    });
}

#[test]
fn deep_map_and_set_chains_drop_and_clear_without_overflow() {
    run_on_small_stack("map_set_drop", || {
        let (_rt, realm) = realm_2mb();
        let val = realm
            .eval(
                "var s = new Set();\n\
                 for (var i = 0; i < 60000; i++) { var next = new Set(); next.add(s); s = next; }\n\
                 s.clear();\n\
                 for (var i = 0; i < 60000; i++) { var next = new Set(); next.add(s); s = next; }\n\
                 s = null;\n\
                 var mk = new Map();\n\
                 for (var i = 0; i < 60000; i++) { var next = new Map(); next.set(mk, i); mk = next; }\n\
                 mk.clear();\n\
                 for (var i = 0; i < 60000; i++) { var next = new Map(); next.set(mk, i); mk = next; }\n\
                 mk = null;\n\
                 var mv = new Map();\n\
                 for (var i = 0; i < 60000; i++) { var next = new Map(); next.set('k', mv); mv = next; }\n\
                 mv = null;\n\
                 'ok';",
            )
            .expect("map and set chains should drop and clear safely");
        assert_eq!(val, Value::string_from_utf8("ok"));
    });
}

#[test]
fn deep_suspended_generator_chain_drops_without_overflow() {
    run_on_small_stack("generator_chain_drop", || {
        let (_rt, realm) = realm_2mb();
        let val = realm
            .eval(
                "function* make(prev) { yield prev; }\n\
                 var g = null;\n\
                 for (var i = 0; i < 30000; i++) {\n\
                   var next = make(g);\n\
                   next.next();\n\
                   g = next;\n\
                 }\n\
                 g = null;\n\
                 'ok';",
            )
            .expect("suspended generator chain drop should succeed");
        assert_eq!(val, Value::string_from_utf8("ok"));
    });
}

#[test]
fn deep_private_field_chain_drops_on_object_and_proxy() {
    run_on_small_stack("private_field_drop", || {
        let (_rt, realm) = realm_2mb();
        let val = realm
            .eval(
                "class Node {\n\
                   #next;\n\
                   constructor(next) { this.#next = next; }\n\
                 }\n\
                 var n = null;\n\
                 for (var i = 0; i < 60000; i++) n = new Node(n);\n\
                 n = null;\n\
                 class Base {\n\
                   constructor(target) { return target; }\n\
                 }\n\
                 class ProxyNode extends Base {\n\
                   #next;\n\
                   constructor(target, next) { super(target); this.#next = next; }\n\
                 }\n\
                 var p = null;\n\
                 for (var i = 0; i < 30000; i++) {\n\
                   p = new ProxyNode(new Proxy({}, {}), p);\n\
                 }\n\
                 p = null;\n\
                 'ok';",
            )
            .expect("private field chains on objects and proxies should drop safely");
        assert_eq!(val, Value::string_from_utf8("ok"));
    });
}

#[test]
fn deep_left_spine_binary_and_member_chains_eval_and_drop_without_overflow() {
    run_on_small_stack("left_spine_ast", || {
        let (_rt, realm) = realm_2mb();
        let mut add_src = String::from("1");
        for _ in 0..25_000 {
            add_src.push_str(" + 1");
        }
        let sum = realm
            .eval(&add_src)
            .expect("long addition chain should eval");
        assert_eq!(sum, Value::number(25_001.0));

        let mut and_src = String::from("1");
        for _ in 0..10_000 {
            and_src.push_str(" && 1");
        }
        let and_val = realm.eval(&and_src).expect("long && chain should eval");
        assert_eq!(and_val, Value::number(1.0));

        let mut member_src = String::from("var o = {}; o.a = o; o");
        for _ in 0..10_000 {
            member_src.push_str(".a");
        }
        member_src.push_str(" === o;");
        let member_val = realm
            .eval(&member_src)
            .expect("long member chain should eval");
        assert_eq!(member_val, Value::boolean(true));
    });
}

#[test]
fn nested_eval_and_regexp_near_stack_limit_throw_catchable_error() {
    run_on_small_stack("nested_eval_and_regexp", || {
        let (_rt, realm) = realm_2mb();
        let val = realm
            .eval(
                "var deepExpr = '('.repeat(400) + '1' + ')'.repeat(400);\n\
                 var deepRe = '('.repeat(400) + 'a' + ')'.repeat(400);\n\
                 function recurseEval(n) {\n\
                   if (n === 0) return eval(deepExpr);\n\
                   return recurseEval(n - 1);\n\
                 }\n\
                 function recurseRe(n) {\n\
                   if (n === 0) return new RegExp(deepRe).test('a');\n\
                   return recurseRe(n - 1);\n\
                 }\n\
                 var evalOk = false;\n\
                 try {\n\
                   for (var d = 10; d <= 5000; d += 50) recurseEval(d);\n\
                   evalOk = true;\n\
                 } catch (e) {\n\
                   evalOk = (e.name === 'RangeError' || e.name === 'SyntaxError');\n\
                 }\n\
                 var reOk = false;\n\
                 try {\n\
                   for (var d = 10; d <= 5000; d += 50) recurseRe(d);\n\
                   reOk = true;\n\
                 } catch (e) {\n\
                   reOk = (e.name === 'RangeError' || e.name === 'SyntaxError');\n\
                 }\n\
                 evalOk && reOk;",
            )
            .expect("nested eval/regexp should either succeed or throw catchable error");
        assert_eq!(val, Value::boolean(true));
    });
}

#[test]
fn deep_module_graph_respects_stack_policy() {
    run_on_small_stack("deep_module_graph", || {
        let (_rt, realm) = realm_2mb();
        let depth = 2_000usize;
        let mut resolver = MapResolver::new();
        for i in 0..depth {
            let src = format!("export * from 'm{}';", i + 1);
            resolver = resolver.with(&format!("m{i}"), &src);
        }
        resolver = resolver.with(&format!("m{depth}"), "export const value = 42;");
        let result = realm.eval_module(None, "export * from 'm0';", "root", Box::new(resolver));
        match result {
            Ok(_) => {}
            Err(err) => {
                assert_eq!(
                    err.error_name.as_deref(),
                    Some("RangeError"),
                    "expected RangeError on deep module graph stack exhaustion, got: {err:?}"
                );
            }
        }
    });
}

#[test]
fn deep_scope_lease_and_settled_promise_jobs_drop_without_overflow() {
    run_on_small_stack("scope_lease_and_promise_jobs", || {
        let (_rt, realm) = realm_2mb();
        let val = realm
            .eval(
                "var f = null;\n\
                 for (var i = 0; i < 30000; i++) {\n\
                   with ({ x: i }) {\n\
                     let g = f;\n\
                     f = function() { return g; };\n\
                   }\n\
                 }\n\
                 f = null;\n\
                 'ok';",
            )
            .expect("ScopeLease with-chain drop should succeed");
        assert_eq!(val, Value::string_from_utf8("ok"));

        // Settled promise chain with pending jobs dropped on Runtime teardown.
        let outcome = qjs_runtime::eval_keep_jobs(
            "var p = Promise.resolve(1);\n\
             for (var i = 0; i < 30000; i++) p = p.then(function(x) { return x; });\n\
             p;",
        )
        .expect("eval_keep_jobs should succeed");
        drop(outcome);
    });
}

#[test]
fn default_runtime_options_safe_on_two_mib_thread() {
    run_on_small_stack("default_options_2mb", || {
        let rt = Runtime::new();
        let realm = rt.create_realm();
        let val = realm
            .eval(
                "var a = [];\n\
                 for (var i = 0; i < 50000; i++) a = [a];\n\
                 var c1 = '', c2 = '';\n\
                 try { String(a); } catch (e) { c1 = e.name; }\n\
                 try { a.flat(Infinity); } catch (e) { c2 = e.name; }\n\
                 c1 + ',' + c2;",
            )
            .expect("default Runtime::new() should catch RangeError on 2 MiB thread");
        assert_eq!(val, Value::string_from_utf8("RangeError,RangeError"));
    });
}
