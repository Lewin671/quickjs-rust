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
