//! Cached plans retain code/parse facts; bindings and object identities stay live.
use crate::{Value, eval};
use std::collections::HashMap;

#[test]
fn repeated_declaration_free_direct_eval_uses_fresh_cached_blueprints() {
    let mut root = crate::context::HostRoot::new(crate::context::new_realm(HashMap::new()));
    let mut caller = root.context();
    let eval_function =
        crate::Function::new_native(None, 1, crate::NativeFunction::Eval, false, caller.realm());
    let receiver = Value::undefined();
    let info = crate::native::CallInfo {
        callee: &eval_function,
        this_value: &receiver,
        is_construct: false,
    };
    let site = crate::context::DirectEvalSite {
        strict: false,
        in_parameters: false,
        scope: None,
        private: None,
    };
    let native_site = crate::context::NativeSite {
        info: &info,
        target: None,
        direct_eval: Some(&site),
    };
    let mut env = caller.with_native(&native_site);
    env.insert_realm("value".to_owned(), Value::number(1.0));

    assert_eq!(
        crate::global::native_global_eval(
            &[Value::string("value + 1".to_owned().into())],
            &mut env,
        ),
        Ok(Value::number(2.0))
    );
    assert_eq!(env.direct_eval_cache_len(), 1);

    env.insert_realm("value".to_owned(), Value::number(41.0));
    assert_eq!(
        crate::global::native_global_eval(
            &[Value::string("value + 1".to_owned().into())],
            &mut env,
        ),
        Ok(Value::number(42.0))
    );
    assert_eq!(env.direct_eval_cache_len(), 1);

    let first_object =
        crate::global::native_global_eval(&[Value::string("({})".to_owned().into())], &mut env)
            .expect("first direct eval object literal should succeed");
    let second_object =
        crate::global::native_global_eval(&[Value::string("({})".to_owned().into())], &mut env)
            .expect("second direct eval object literal should succeed");
    match ((first_object).view(), (second_object).view()) {
        (crate::ValueView::Object(first), crate::ValueView::Object(second)) => {
            assert!(!first.ptr_eq(second))
        }
        _ => panic!("direct eval object literals should produce objects"),
    }
    assert_eq!(env.direct_eval_cache_len(), 2);

    assert_eq!(
        eval(
            "function cachedWriteback() { \
               let local = 1; \
               eval('local += 1'); \
               return eval('local += 1'); \
             } \
             cachedWriteback();"
        ),
        Ok(Value::number(3.0))
    );

    assert_eq!(
        crate::global::native_global_eval(
            &[Value::string(
                "var uncached = 1; uncached".to_owned().into()
            )],
            &mut env,
        ),
        Ok(Value::number(1.0))
    );
    assert_eq!(env.direct_eval_cache_len(), 2);
}

#[test]
fn cached_direct_eval_keeps_only_referenced_outer_bindings() {
    assert_eq!(
        eval(
            "var globalSelectedBinding = 100; \
             function selectedBindings(seed) { \
               var untouched = 23; \
               var selected = seed; \
               eval('selected += 1'); \
               var twice = eval('selected += 1'); \
               var firstThis = eval('this.offset + arguments[0]'); \
               var secondThis = eval('this.offset + arguments[0]'); \
               return twice + ':' + firstThis + ':' + secondThis + ':' + untouched + ':' + globalSelectedBinding; \
             } \
             selectedBindings.call({ offset: 4 }, 5);"
        ),
        Ok(Value::string("7:9:9:23:100".to_owned().into()))
    );

    // The declaration-bearing first eval must remain on the conservative
    // route, but its function-scope var is still a selected dynamic binding
    // when the repeated declaration-free source reaches the cache-hit route.
    assert_eq!(
        eval(
            "function readsPriorEvalBinding() { \
               eval('var introducedByPriorEval = 11'); \
               return eval('introducedByPriorEval') + eval('introducedByPriorEval'); \
             } \
             readsPriorEvalBinding();"
        ),
        Ok(Value::number(22.0))
    );
}

#[test]
fn direct_eval_cache_lru_capacity_and_edge_cases() {
    let mut root = crate::context::HostRoot::new(crate::context::new_realm(HashMap::new()));
    let mut caller = root.context();
    let eval_function =
        crate::Function::new_native(None, 1, crate::NativeFunction::Eval, false, caller.realm());
    let receiver = Value::undefined();
    let info = crate::native::CallInfo {
        callee: &eval_function,
        this_value: &receiver,
        is_construct: false,
    };
    let site = crate::context::DirectEvalSite {
        strict: false,
        in_parameters: false,
        scope: None,
        private: None,
    };
    let native_site = crate::context::NativeSite {
        info: &info,
        target: None,
        direct_eval: Some(&site),
    };
    let mut env = caller.with_native(&native_site);

    // Populate 64 distinct cacheable direct eval expressions (capacity = 64).
    for i in 0..64 {
        let src = format!("{i} + 1");
        assert_eq!(
            crate::global::native_global_eval(&[Value::string(src.into())], &mut env),
            Ok(Value::number((i + 1) as f64))
        );
    }
    assert_eq!(env.direct_eval_cache_len(), 64);

    // Touch entry 0 so LRU promotes it above entry 1, then insert a 65th entry.
    let parse_ctx = crate::global::direct_eval_parse_context(&env);
    let hot_key = crate::JsString::from("0 + 1");
    let cold_key = crate::JsString::from("1 + 1");
    assert!(
        env.cached_direct_eval_bytecode(&hot_key, &parse_ctx)
            .is_some()
    );

    assert_eq!(
        crate::global::native_global_eval(&[Value::string("64 + 1".into())], &mut env),
        Ok(Value::number(65.0))
    );
    assert_eq!(env.direct_eval_cache_len(), 64);
    assert!(
        env.cached_direct_eval_bytecode(&hot_key, &parse_ctx)
            .is_some(),
        "LRU should retain recently accessed hot key"
    );
    assert!(
        env.cached_direct_eval_bytecode(&cold_key, &parse_ctx)
            .is_none(),
        "LRU should evict the least-recently-used key"
    );

    // Regexp literals and comment/whitespace-only sources are never cached.
    let cache_before = env.direct_eval_cache_len();
    assert_eq!(
        crate::global::native_global_eval(&[Value::string("  /* comment */ ".into())], &mut env),
        Ok(Value::undefined())
    );
    assert_eq!(
        crate::global::native_global_eval(&[Value::string("// only comment".into())], &mut env),
        Ok(Value::undefined())
    );
    assert_eq!(env.direct_eval_cache_len(), cache_before);

    // Strict-mode isolation, regexp fresh identity, 0-arg / non-string / multi-arg eval,
    // and caller-scope reuse across repeated cached expression evals.
    assert_eq!(
        eval(
            "(function () { \
                var r1 = eval('/ab/g'); \
                var r2 = eval('/ab/g'); \
                r1.lastIndex = 2; \
                var regexpFresh = r1 !== r2 && r2.lastIndex === 0; \
                var emptyRes = eval() === undefined && eval(42) === 42 && eval('1 + 2', 99) === 3; \
                var commentRes = eval('') === undefined && eval('   ') === undefined && eval('// hi') === undefined && eval('/* x */') === undefined; \
                var strictIsolated = (function () { \
                    'use strict'; \
                    var a = eval('var hidden = 10; hidden'); \
                    var b = eval('var hidden = 20; hidden'); \
                    return a === 10 && b === 20 && typeof hidden === 'undefined'; \
                })(); \
                var sharedScope = (function (seed) { \
                    var x = seed; \
                    var sum = 0; \
                    for (var i = 0; i < 10; i++) { \
                        sum += eval('x + i'); \
                    } \
                    eval('x = 100'); \
                    return sum + ':' + x + ':' + eval('arguments[0]'); \
                })(5); \
                return [regexpFresh, emptyRes, commentRes, strictIsolated, sharedScope].join('|'); \
            })();"
        ),
        Ok(Value::string("true|true|true|true|95:100:5".into()))
    );
}

#[cfg(feature = "perf-counters")]
#[test]
fn cached_sloppy_expression_direct_eval_reuses_caller_scope_lease() {
    crate::reset_counters();
    let result = eval(
        "(function () { \
            var x = 1; \
            var sum = 0; \
            for (var i = 0; i < 20; i++) { \
                sum += eval('x + i'); \
            } \
            return sum; \
        })();",
    );
    assert_eq!(result, Ok(Value::number(210.0)));
    let c = crate::counters().unwrap();
    // Only the outer function's own scope lease is created; the 20 sloppy
    // declaration-free direct evals reuse the caller's ScopeCursor.
    assert!(
        c.scope_lease_allocations <= 2,
        "expected cached expression direct evals to reuse caller ScopeCursor, got {} allocations",
        c.scope_lease_allocations
    );
}
