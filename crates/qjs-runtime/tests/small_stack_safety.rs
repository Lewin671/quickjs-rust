//! Small-stack (2 MiB) embedder safety regression tests for native recursion
//! and teardown chains (T085).
//!
//! Every test runs inside an explicit 2 MiB OS worker thread (no reliance on
//! the CLI's 16 MiB stack and no wall-clock timeouts) to prove that deep JS
//! structures either complete iteratively or raise a catchable `RangeError` via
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

fn default_realm() -> (Runtime, Realm) {
    let rt = Runtime::new();
    let realm = rt.create_realm();
    (rt, realm)
}

fn tight_realm() -> (Runtime, Realm) {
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
        let (_rt, realm) = default_realm();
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
        let (_rt, realm) = default_realm();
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
        let (_rt, realm) = default_realm();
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
        let (_rt, realm) = default_realm();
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
fn repro5_deep_300k_prototype_chain_operations_are_iterative() {
    run_on_small_stack("repro5_proto_300k", || {
        let (_rt, realm) = default_realm();
        let val = realm
            .eval(
                "function Root() {}\n\
                 var root = new Root();\n\
                 var o = root;\n\
                 for (var i = 0; i < 300000; i++) o = Object.create(o);\n\
                 var hasMissing = ('x' in o);\n\
                 var getMissing = (o.x === undefined);\n\
                 o.x = 7;\n\
                 var getOwn = o.x;\n\
                 var inst = (o instanceof Root);\n\
                 var isProto = Root.prototype.isPrototypeOf(o);\n\
                 o = null;\n\
                 [hasMissing, getMissing, getOwn, inst, isProto].join(',');",
            )
            .expect("300k deep prototype chain operations should succeed");
        assert_eq!(val, Value::string_from_utf8("false,true,7,true,true"));
    });
}

#[test]
fn deep_prototype_chain_reflect_json_tostring_super_with_and_global_lookup() {
    run_on_small_stack("deep_proto_ops", || {
        let (_rt, realm) = default_realm();
        let val = realm
            .eval(
                "var base = { inherited: 99, [Symbol.toStringTag]: 'DeepTag' };\n\
                 var chain = base;\n\
                 for (var i = 0; i < 60000; i++) chain = Object.create(chain);\n\
                 var refSetOk = Reflect.set(chain, 'ownVal', 123);\n\
                 var jsonStr = JSON.stringify(chain);\n\
                 var tagStr = Object.prototype.toString.call(chain);\n\
                 var strVal = String(chain);\n\
                 var child = { __proto__: chain, readSuper() { return super.inherited; } };\n\
                 var superVal = child.readSuper();\n\
                 var withVal;\n\
                 with (chain) { withVal = inherited; }\n\
                 var origGlobalProto = Object.getPrototypeOf(globalThis);\n\
                 var globalLookup;\n\
                 try {\n\
                   var gBase = Object.create(origGlobalProto);\n\
                   gBase.deepGlobalProp = 777;\n\
                   var gChain = gBase;\n\
                   for (var j = 0; j < 40000; j++) gChain = Object.create(gChain);\n\
                   Object.setPrototypeOf(globalThis, gChain);\n\
                   globalLookup = deepGlobalProp;\n\
                 } finally {\n\
                   Object.setPrototypeOf(globalThis, origGlobalProto);\n\
                 }\n\
                 chain = null; child = null;\n\
                 [refSetOk, jsonStr, tagStr, strVal, superVal, withVal, globalLookup].join('|');",
            )
            .expect("deep prototype chain Reflect/JSON/toString/super/with/global should succeed");
        assert_eq!(
            val,
            Value::string_from_utf8(
                "true|{\"ownVal\":123}|[object DeepTag]|[object DeepTag]|99|99|777"
            )
        );
    });
}

#[test]
fn bound_new_call_bind_forwarding_and_bound_proxy_alternating_chains() {
    run_on_small_stack("bound_variants", || {
        let (_rt, realm) = default_realm();
        let val = realm
            .eval(
                "// 1. Bound constructor chain with `new`\n\
                 function Box(v) { this.v = v; }\n\
                 var C = Box;\n\
                 for (var i = 0; i < 40000; i++) {\n\
                   C = C.bind(null);\n\
                   Object.defineProperty(C, 'name', { value: '' });\n\
                 }\n\
                 var boxed = new C(55).v;\n\
                 C = null;\n\
                 // 2. Function.prototype.call.bind forwarding chain\n\
                 var f = function(x) { return x * 2; };\n\
                 for (var j = 0; j < 2000; j++) {\n\
                   f = Function.prototype.call.bind(f);\n\
                   Object.defineProperty(f, 'name', { value: '' });\n\
                 }\n\
                 var callBindCaught = 'ok';\n\
                 try { f(null, 21); } catch (e) { callBindCaught = e.name; }\n\
                 // 3. Alternating bind and Proxy chain\n\
                 var bp = function(x) { return x; };\n\
                 for (var k = 0; k < 20000; k++) {\n\
                   bp = new Proxy(bp.bind(null), {});\n\
                 }\n\
                 var bpCaught = 'none';\n\
                 try { bp(1); } catch (e) { bpCaught = e.name; }\n\
                 bp = null;\n\
                 [boxed, callBindCaught, bpCaught].join('|');",
            )
            .expect("bound new, call.bind, and bind/Proxy chains must not abort");
        assert_eq!(val, Value::string_from_utf8("55|ok|RangeError"));
    });
}

#[test]
fn yield_star_and_iterator_flatmap_chains_do_not_overflow_native_stack() {
    run_on_small_stack("yield_star_and_flatmap", || {
        let (_rt, realm) = tight_realm();
        let val = realm
            .eval(
                "// 1. Deep yield* generator delegation chain\n\
                 function* base() { yield 1; }\n\
                 function* wrap(inner) { yield* inner; }\n\
                 var g = base();\n\
                 for (var i = 0; i < 20000; i++) g = wrap(g);\n\
                 var ys = 'none';\n\
                 try {\n\
                   ys = String(g.next().value);\n\
                 } catch (e) {\n\
                   ys = e.name;\n\
                 }\n\
                 g = null;\n\
                 // 2. Deep Iterator.prototype.flatMap chain\n\
                 var it = [7].values();\n\
                 for (var j = 0; j < 20000; j++) {\n\
                   it = it.flatMap(function(x) { return [x]; });\n\
                 }\n\
                 var fm = 'none';\n\
                 try {\n\
                   fm = String(it.next().value);\n\
                 } catch (e) {\n\
                   fm = e.name;\n\
                 }\n\
                 it = null;\n\
                 ys + '|' + fm;",
            )
            .expect("yield* and Iterator.prototype.flatMap chains must not abort");
        assert_eq!(val, Value::string_from_utf8("RangeError|RangeError"));
    });
}

#[test]
fn long_call_member_computed_and_tagged_template_chains_compile_and_run() {
    run_on_small_stack("long_postfix_chains_20k", || {
        let (_rt, realm) = default_realm();
        const N: usize = 20_000;

        // 1. Plain call chain: f()()()...
        let mut call_src = String::from("function f() { return f; } var r = f");
        for _ in 0..N {
            call_src.push_str("()");
        }
        call_src.push_str("; r === f;");
        assert_eq!(realm.eval(&call_src), Ok(Value::boolean(true)));
        let eval_call = format!("eval({})", serde_json_quote(&call_src));
        assert_eq!(realm.eval(&eval_call), Ok(Value::boolean(true)));

        // 2. Method call chain: o.f().f()...
        let mut method_src = String::from("var o = { f() { return o; } }; var r2 = o");
        for _ in 0..N {
            method_src.push_str(".f()");
        }
        method_src.push_str("; r2 === o;");
        assert_eq!(realm.eval(&method_src), Ok(Value::boolean(true)));
        let eval_method = format!("eval({})", serde_json_quote(&method_src));
        assert_eq!(realm.eval(&eval_method), Ok(Value::boolean(true)));

        // 3. Computed member call chain: a[0]()[0]()...
        let mut computed_src =
            String::from("var a = []; a[0] = function() { return a; }; var r3 = a");
        for _ in 0..N {
            computed_src.push_str("[0]()");
        }
        computed_src.push_str("; r3 === a;");
        assert_eq!(realm.eval(&computed_src), Ok(Value::boolean(true)));

        // 4. Tagged template chain: tag`a``a`...
        let mut tag_src = String::from("function tag() { return tag; } var r4 = tag");
        for _ in 0..N {
            tag_src.push_str("`a`");
        }
        tag_src.push_str("; r4 === tag;");
        assert_eq!(realm.eval(&tag_src), Ok(Value::boolean(true)));
    });
}

fn serde_json_quote(src: &str) -> String {
    let mut out = String::with_capacity(src.len() + 2);
    out.push('"');
    for ch in src.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            _ => out.push(ch),
        }
    }
    out.push('"');
    out
}

#[test]
fn cyclic_flat_to_locale_string_and_apply_throw_catchable_range_error() {
    run_on_small_stack("cyclic_native_recursions", || {
        let (_rt, realm) = default_realm();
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
        let (_rt, realm) = default_realm();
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
        let (_rt, realm) = default_realm();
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
        let (_rt, realm) = default_realm();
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
        let (_rt, realm) = default_realm();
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
        let (_rt, realm) = default_realm();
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
fn nested_eval_and_regexp_near_stack_limit_throw_range_error() {
    run_on_small_stack("nested_eval_and_regexp", || {
        let (_rt, realm) = tight_realm();
        let val = realm
            .eval(
                "var deepExpr = '('.repeat(300) + '1' + ')'.repeat(300);\n\
                 var deepRe = '('.repeat(300) + 'a' + ')'.repeat(300);\n\
                 var evalProxy = new Proxy(function(n) {\n\
                   if (n === 0) return eval(deepExpr);\n\
                   return evalProxy(n - 1);\n\
                 }, { apply(t, th, args) { return t.apply(th, args); } });\n\
                 var evalCaught = 'none';\n\
                 try {\n\
                   evalProxy(10000);\n\
                 } catch (e) {\n\
                   evalCaught = e.name;\n\
                 }\n\
                 var reProxy = new Proxy(function(n) {\n\
                   if (n === 0) return new RegExp(deepRe).test('a');\n\
                   return reProxy(n - 1);\n\
                 }, { apply(t, th, args) { return t.apply(th, args); } });\n\
                 var reCaught = 'none';\n\
                 try {\n\
                   reProxy(10000);\n\
                 } catch (e) {\n\
                   reCaught = e.name;\n\
                 }\n\
                 evalCaught + '|' + reCaught;",
            )
            .expect("nested native eval/regexp stack exhaustion must throw RangeError");
        assert_eq!(val, Value::string_from_utf8("RangeError|RangeError"));
    });
}

#[test]
fn deep_static_and_dynamic_module_graphs_throw_range_error() {
    run_on_small_stack("deep_module_graph", || {
        let (_rt, realm) = tight_realm();
        let depth = 20_000usize;
        let mut static_resolver = MapResolver::new();
        for i in 0..depth {
            let src = format!("export * from 'm{}';", i + 1);
            static_resolver = static_resolver.with(&format!("m{i}"), &src);
        }
        static_resolver = static_resolver.with(&format!("m{depth}"), "export const value = 42;");

        let err = realm
            .eval_module(
                None,
                "export * from 'm0';",
                "root",
                Box::new(static_resolver),
            )
            .expect_err("20k static import chain must fail with RangeError");
        assert_eq!(
            err.error_name.as_deref(),
            Some("RangeError"),
            "static module graph must report RangeError, got: {err:?}"
        );

        let mut dyn_resolver = MapResolver::new();
        for i in 0..depth {
            let src = format!("export * from 'm{}';", i + 1);
            dyn_resolver = dyn_resolver.with(&format!("m{i}"), &src);
        }
        dyn_resolver = dyn_resolver.with(&format!("m{depth}"), "export const value = 42;");
        realm
            .eval_with_resolver(
                "var errName = 'none';\n\
                 import('m0').then(() => { errName = 'ok'; }, e => { errName = e.name; });",
                "root",
                Box::new(dyn_resolver),
            )
            .expect("dynamic import script should evaluate and drain jobs");
        let dyn_val = realm.eval("errName;").expect("errName should be readable");
        assert_eq!(dyn_val, Value::string_from_utf8("RangeError"));
    });
}

#[test]
fn deep_scope_lease_and_settled_promise_jobs_drop_without_overflow() {
    run_on_small_stack("scope_lease_and_promise_jobs", || {
        let (_rt, realm) = default_realm();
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

        let outcome = qjs_runtime::eval_keep_jobs(
            "var p = Promise.resolve(1);\n\
             for (var i = 0; i < 30000; i++) p = p.then(function(x) { return x; });\n\
             p;",
        )
        .expect("eval_keep_jobs should succeed");
        drop(outcome);
    });
}
