use crate::{Value, eval};

#[test]
fn evaluates_error_builtins() {
    assert_eq!(
        eval("typeof Error;"),
        Ok(Value::string("function".to_owned().into()))
    );
    assert_eq!(eval("Error.length;"), Ok(Value::number(1.0)));
    assert_eq!(eval("Error.isError.length;"), Ok(Value::number(1.0)));
    assert_eq!(
        eval("Error.isError.name;"),
        Ok(Value::string("isError".to_owned().into()))
    );
    assert_eq!(
        eval("Error.prototype.constructor === Error;"),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval("Error.prototype.name;"),
        Ok(Value::string("Error".to_owned().into()))
    );
    assert_eq!(
        eval("Error.prototype.message;"),
        Ok(Value::string(crate::JsString::default()))
    );
    assert_eq!(
        eval("Error.prototype.toString.length;"),
        Ok(Value::number(0.0))
    );
    assert_eq!(
        eval("let error = new Error('boom'); error.message;"),
        Ok(Value::string("boom".to_owned().into()))
    );
    assert_eq!(
        eval("let error = new Error('boom'); error.constructor === Error;"),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval("new Error('boom').toString();"),
        Ok(Value::string("Error: boom".to_owned().into()))
    );
    assert_eq!(
        eval("Error('boom').toString();"),
        Ok(Value::string("Error: boom".to_owned().into()))
    );
    assert!(
        eval("Error(Symbol('boom'));")
            .expect_err("Symbol message conversion should throw")
            .message
            .contains("TypeError")
    );
    assert_eq!(
        eval("new Error().toString();"),
        Ok(Value::string("Error".to_owned().into()))
    );
    assert_eq!(
        eval("let error = new Error('boom'); error.name = 'Custom'; error.toString();"),
        Ok(Value::string("Custom: boom".to_owned().into()))
    );
    assert_eq!(
        eval(
            "[
                undefined,
                null,
                1,
                true,
                'string',
                Symbol()
             ].map(function (value) {
                try {
                    Error.prototype.toString.call(value);
                    return 'ok';
                } catch (error) {
                    return error instanceof TypeError;
                }
             }).join('|');"
        ),
        Ok(Value::string(
            "true|true|true|true|true|true".to_owned().into()
        ))
    );
    assert!(
        eval("Error.prototype.toString.call({ get name() { throw new Error('name'); } });")
            .expect_err("name getter abrupt completion should be propagated")
            .message
            .contains("Error: name")
    );
    assert!(
        eval("Error.prototype.toString.call({ get message() { throw new Error('message'); } });")
            .expect_err("message getter abrupt completion should be propagated")
            .message
            .contains("Error: message")
    );
    assert_eq!(
        eval("Error.prototype.toString.call(Object(Symbol('boxed')));"),
        Ok(Value::string("Error".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let fn = function named() {}; fn.message = 'callable'; Error.prototype.toString.call(fn);"
        ),
        Ok(Value::string("named: callable".to_owned().into()))
    );
    assert_eq!(
        eval("Object.prototype.toString.call(new Error('boom'));"),
        Ok(Value::string("[object Error]".to_owned().into()))
    );
    assert_eq!(
        eval("Error.isError(new Error('boom'));"),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval("Error.isError(Error('boom'));"),
        Ok(Value::boolean(true))
    );
    assert_eq!(eval("Error.isError({});"), Ok(Value::boolean(false)));
    assert_eq!(eval("Error.isError(Error);"), Ok(Value::boolean(false)));
    assert_eq!(eval("Error.isError();"), Ok(Value::boolean(false)));
    assert_eq!(eval("Error.isError('boom');"), Ok(Value::boolean(false)));
    assert!(
        eval("throw new Error('boom');")
            .expect_err("throwing an Error should fail evaluation")
            .message
            .contains("Error: boom")
    );
}

#[test]
fn evaluates_native_error_builtins() {
    for name in [
        "EvalError",
        "RangeError",
        "ReferenceError",
        "SyntaxError",
        "TypeError",
        "URIError",
    ] {
        assert_eq!(
            eval(&format!("typeof {name};")),
            Ok(Value::string("function".to_owned().into()))
        );
        assert_eq!(eval(&format!("{name}.length;")), Ok(Value::number(1.0)));
        assert_eq!(
            eval(&format!("{name}.name;")),
            Ok(Value::string(name.to_owned().into()))
        );
        assert_eq!(
            eval(&format!("{name}.prototype.name;")),
            Ok(Value::string(name.to_owned().into()))
        );
        assert_eq!(
            eval(&format!("{name}.prototype.message;")),
            Ok(Value::string(crate::JsString::default()))
        );
        assert_eq!(
            eval(&format!("{name}.prototype.constructor === {name};")),
            Ok(Value::boolean(true))
        );
        assert_eq!(
            eval(&format!("Object.getPrototypeOf({name}) === Error;")),
            Ok(Value::boolean(true))
        );
        assert_eq!(
            eval(&format!("Reflect.getPrototypeOf({name}) === Error;")),
            Ok(Value::boolean(true))
        );
        assert_eq!(
            eval(&format!("{name}.isError === Error.isError;")),
            Ok(Value::boolean(true))
        );
        assert_eq!(
            eval(&format!("let error = new {name}('boom'); error.message;")),
            Ok(Value::string("boom".to_owned().into()))
        );
        assert_eq!(
            eval(&format!("new {name}('boom') instanceof {name};")),
            Ok(Value::boolean(true))
        );
        assert_eq!(
            eval(&format!("new {name}('boom') instanceof Error;")),
            Ok(Value::boolean(true))
        );
        assert_eq!(
            eval(&format!("{name}('boom').toString();")),
            Ok(Value::string(format!("{name}: boom").into()))
        );
        assert_eq!(
            eval(&format!(
                "Object.prototype.toString.call(new {name}('boom'));"
            )),
            Ok(Value::string("[object Error]".to_owned().into()))
        );
        assert_eq!(
            eval(&format!("Error.isError(new {name}('boom'));")),
            Ok(Value::boolean(true))
        );
    }
}

#[test]
fn native_error_constructor_explicit_prototype_overrides_realm_error_parent() {
    assert_eq!(
        eval(
            "let prototype = []; prototype.marker = 'array'; \
             Reflect.setPrototypeOf(TypeError, prototype); \
             [Reflect.getPrototypeOf(TypeError) === prototype, \
              Object.getPrototypeOf(TypeError) === prototype, \
              TypeError.__proto__ === prototype, \
              TypeError.marker === 'array', \
              TypeError.isError === undefined, \
              !('isError' in TypeError)].join(':');"
        ),
        Ok(Value::string(
            "true:true:true:true:true:true".to_owned().into()
        ))
    );
}

#[test]
fn native_error_constructors_keep_their_realm_error_parent_after_rebinding() {
    assert_eq!(
        eval(
            "let original = Error; Error = function FakeError() {}; \
             [EvalError, RangeError, ReferenceError, SyntaxError, TypeError, URIError, AggregateError, SuppressedError] \
                 .map(function(constructor) { return Object.getPrototypeOf(constructor) === original; }) \
                 .join(':');"
        ),
        Ok(Value::string(
            "true:true:true:true:true:true:true:true".to_owned().into()
        ))
    );
}

#[test]
fn native_error_constructor_named_set_walks_realm_error_parent() {
    assert_eq!(
        eval(
            "let seen = 0, receiverOk = false; \
             Object.defineProperty(Error, 'x', { \
                 get: function() { return 3; }, \
                 set: function(value) { seen = value; receiverOk = this === TypeError; }, \
                 configurable: true \
             }); \
             TypeError.x = 7; \
             seen + ':' + receiverOk + ':' + TypeError.hasOwnProperty('x') + ':' + TypeError.x;"
        ),
        Ok(Value::string("7:true:false:3".to_owned().into()))
    );
}

#[test]
fn native_error_constructor_get_and_has_walk_full_error_parent_chain() {
    assert_eq!(
        eval(
            "let key = Symbol('key'); Error[key] = 4; \
             Reflect.setPrototypeOf(Error, new Proxy({ x: 2 }, {})); \
             TypeError[key] + ':' + (key in TypeError) + ':' + TypeError.x + ':' + ('x' in TypeError);"
        ),
        Ok(Value::string("4:true:2:true".to_owned().into()))
    );
}

#[test]
fn for_in_walks_native_error_constructor_parent() {
    assert_eq!(
        eval(
            "Error.enumProp = 1; let keys = ''; \
             for (let key in TypeError) keys += key; keys;"
        ),
        Ok(Value::string("enumProp".to_owned().into()))
    );
}

#[test]
fn error_constructors_use_new_target_realm_default_prototype() {
    assert_eq!(
        crate::eval_test262(
            "let other = __quickjsRustCreateRealm().global; \
             let realmPrototype = other.Error.prototype; \
             let C = other.eval('(function() {})'); \
             C.prototype = undefined; \
             delete other.Error; \
             Object.getPrototypeOf(Reflect.construct(Error, [], C)) === realmPrototype;"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        crate::eval_test262(
            "let other = __quickjsRustCreateRealm().global; \
             let realmPrototype = other.SuppressedError.prototype; \
             let C = other.eval('(function() {})'); \
             C.prototype = null; \
             delete other.SuppressedError; \
             Object.getPrototypeOf(Reflect.construct(SuppressedError, ['error', 'suppressed'], C)) === realmPrototype;"
        ),
        Ok(Value::boolean(true))
    );
    for name in [
        "EvalError",
        "RangeError",
        "ReferenceError",
        "SyntaxError",
        "TypeError",
        "URIError",
    ] {
        assert_eq!(
            crate::eval_test262(&format!(
                "let other = __quickjsRustCreateRealm().global; \
                 let realmPrototype = other.{name}.prototype; \
                 let C = other.eval('(function() {{}})'); \
                 C.prototype = null; \
                 delete other.{name}; \
                 Object.getPrototypeOf(Reflect.construct({name}, [], C)) === realmPrototype;"
            )),
            Ok(Value::boolean(true)),
            "{name} should use newTarget's realm prototype"
        );
    }
}

#[test]
fn evaluates_aggregate_error_builtin() {
    assert_eq!(
        eval("typeof AggregateError;"),
        Ok(Value::string("function".to_owned().into()))
    );
    assert_eq!(eval("AggregateError.length;"), Ok(Value::number(2.0)));
    assert_eq!(
        eval("AggregateError.prototype.name;"),
        Ok(Value::string("AggregateError".to_owned().into()))
    );
    assert_eq!(
        eval("AggregateError.prototype.constructor === AggregateError;"),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval("Object.getPrototypeOf(AggregateError) === Error;"),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(
            "function scanGlobal() { for (var key in this) {} } \
             scanGlobal(); \
             Object.getOwnPropertyDescriptor(this, 'AggregateError').enumerable;"
        ),
        Ok(Value::boolean(false))
    );
    assert_eq!(
        eval("let error = new AggregateError([1, 2], 'boom'); error.message;"),
        Ok(Value::string("boom".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let error = new AggregateError([1, 2], 'boom'); error.errors.length + ':' + error.errors[0] + ':' + error.errors[1];"
        ),
        Ok(Value::string("2:1:2".to_owned().into()))
    );
    assert_eq!(
        eval("new AggregateError([], 'boom') instanceof AggregateError;"),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval("new AggregateError([], 'boom') instanceof Error;"),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval("new AggregateError([], 'boom').toString();"),
        Ok(Value::string("AggregateError: boom".to_owned().into()))
    );
    assert_eq!(
        eval("Object.prototype.toString.call(new AggregateError([], 'boom'));"),
        Ok(Value::string("[object Error]".to_owned().into()))
    );
    assert_eq!(
        eval("Error.isError(new AggregateError([], 'boom'));"),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(
            "let cause = { message: 'root' }; let error = new AggregateError([], 'boom', { cause: cause }); let desc = Object.getOwnPropertyDescriptor(error, 'cause'); (desc.value === cause) + ':' + desc.writable + ':' + desc.enumerable + ':' + desc.configurable;"
        ),
        Ok(Value::string("true:true:false:true".to_owned().into()))
    );
    assert_eq!(
        eval("Object.hasOwn(new AggregateError([], 'boom', { cause: undefined }), 'cause');"),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval("Object.hasOwn(new AggregateError([], 'boom'), 'cause');"),
        Ok(Value::boolean(false))
    );
    assert_eq!(
        eval(
            "let marker = {}; let message = { toString: function() { throw marker; } }; let caught = false; try { new AggregateError([], message); } catch (error) { caught = error === marker; } caught;"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(
            "let source = {}; source[Symbol.iterator] = function() { let index = 0; return { next: function() { index = index + 1; return index > 2 ? { done: true } : { value: index, done: false }; } }; }; let error = new AggregateError(source, 'boom'); error.errors.join();"
        ),
        Ok(Value::string("1,2".to_owned().into()))
    );
    assert!(eval("new AggregateError();").is_err());
    assert!(eval("new AggregateError(null);").is_err());
    assert!(eval("new AggregateError(1);").is_err());
}

#[test]
fn aggregate_error_uses_new_target_prototype() {
    assert_eq!(
        eval(
            "let custom = { x: 42 }; \
             let newTarget = new Proxy(function() {}, { \
               get: function(target, key) { \
                 if (key === 'prototype') { return custom; } \
                 return target[key]; \
               } \
             }); \
             let error = Reflect.construct(AggregateError, [[]], newTarget); \
             Object.getPrototypeOf(error) === custom && error.x;"
        ),
        Ok(Value::number(42.0))
    );
    assert_eq!(
        eval(
            "let values = [undefined, null, 42, false, true, Symbol(), 'string']; \
             let NewTarget = new Function(); \
             values.every(function(value) { \
               let NewTargetProxy = new Proxy(NewTarget, { \
                 get: function(target, key) { \
                   if (key === 'prototype') { return value; } \
                   return target[key]; \
                 } \
               }); \
               let error = Reflect.construct(AggregateError, [[]], NewTargetProxy); \
               return Object.getPrototypeOf(error) === AggregateError.prototype; \
             });"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        crate::eval_test262(
            "let other = __quickjsRustCreateRealm().global; \
             let realmPrototype = other.AggregateError.prototype; \
             let C = other.eval('(function() {})'); \
             C.prototype = undefined; \
             delete other.AggregateError; \
             Object.getPrototypeOf(Reflect.construct(AggregateError, [[]], C)) === realmPrototype;"
        ),
        Ok(Value::boolean(true))
    );
}

#[test]
fn aggregate_error_evaluates_message_before_errors() {
    assert_eq!(
        eval(
            "let sequence = []; \
             let message = { toString: function() { sequence.push(1); return ''; } }; \
             let errors = {}; \
             errors[Symbol.iterator] = function() { \
               sequence.push(2); \
               return { next: function() { sequence.push(3); return { done: true }; } }; \
             }; \
             new AggregateError(errors, message); \
             sequence.join(',');"
        ),
        Ok(Value::string("1,2,3".to_owned().into()))
    );
}

#[test]
fn suppressed_error_defines_message_before_error_properties() {
    assert_eq!(
        eval(
            "let messageStringified = false; \
             let message = { toString: function() { messageStringified = true; return ''; } }; \
             let error = {}; \
             let suppressed = {}; \
             let e = new SuppressedError(error, suppressed, message); \
             let keys = Object.getOwnPropertyNames(e); \
             messageStringified + ':' + keys.indexOf('message') + ':' + keys.indexOf('error') + ':' + keys.indexOf('suppressed');"
        ),
        Ok(Value::string("true:0:1:2".to_owned().into()))
    );
}

#[test]
fn error_cause_property() {
    // Basic cause on Error
    assert_eq!(
        eval("var e = new Error('msg', { cause: 'the cause' }); e.cause;"),
        Ok(Value::string("the cause".to_owned().into()))
    );
    // cause property descriptor: non-enumerable, writable, configurable
    assert_eq!(
        eval(
            "var e = new Error('msg', { cause: 42 }); \
             var desc = Object.getOwnPropertyDescriptor(e, 'cause'); \
             desc.value + ':' + desc.writable + ':' + desc.enumerable + ':' + desc.configurable;"
        ),
        Ok(Value::string("42:true:false:true".to_owned().into()))
    );
    // cause is undefined value but present when options has cause: undefined
    assert_eq!(
        eval("Object.hasOwn(new Error('msg', { cause: undefined }), 'cause');"),
        Ok(Value::boolean(true))
    );
    // no cause when no options
    assert_eq!(
        eval("Object.hasOwn(new Error('msg'), 'cause');"),
        Ok(Value::boolean(false))
    );
    // no cause when options is not an object
    assert_eq!(
        eval("Object.hasOwn(new Error('msg', 42), 'cause');"),
        Ok(Value::boolean(false))
    );
    assert_eq!(
        eval("Object.hasOwn(new Error('msg', Symbol()), 'cause');"),
        Ok(Value::boolean(false))
    );
    // no cause when options object has no cause property
    assert_eq!(
        eval("Object.hasOwn(new Error('msg', {}), 'cause');"),
        Ok(Value::boolean(false))
    );
    // cause works on all native error types
    for name in [
        "EvalError",
        "RangeError",
        "ReferenceError",
        "SyntaxError",
        "TypeError",
        "URIError",
    ] {
        assert_eq!(
            eval(&format!("new {name}('msg', {{ cause: 'root' }}).cause;")),
            Ok(Value::string("root".to_owned().into())),
            "{name} should support cause"
        );
        assert_eq!(
            eval(&format!(
                "Object.hasOwn(new {name}('msg', {{ cause: undefined }}), 'cause');"
            )),
            Ok(Value::boolean(true)),
            "{name} should have cause when cause is undefined"
        );
        assert_eq!(
            eval(&format!("Object.hasOwn(new {name}('msg'), 'cause');")),
            Ok(Value::boolean(false)),
            "{name} should not have cause when no options"
        );
    }
    // cause getter that throws should propagate the error
    assert_eq!(
        eval(
            "var marker = {}; \
             var caught = false; \
             try { \
               new Error('msg', { get cause() { throw marker; } }); \
             } catch (e) { \
               caught = e === marker; \
             } \
             caught;"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(
            "var marker = {}; \
             var options = new Proxy({}, { \
               has: function(target, key) { \
                 if (key === 'cause') throw marker; \
                 return key in target; \
               } \
             }); \
             var caught = false; \
             try { \
               new Error('msg', options); \
             } catch (e) { \
               caught = e === marker; \
             } \
             caught;"
        ),
        Ok(Value::boolean(true))
    );
    // Error() called as function also supports cause
    assert_eq!(
        eval("Error('msg', { cause: 'fn cause' }).cause;"),
        Ok(Value::string("fn cause".to_owned().into()))
    );
}

#[test]
fn method_call_on_null_or_undefined_is_catchable_type_error() {
    assert_eq!(
        eval("try { null.foo(); } catch (e) { e instanceof TypeError; }").expect("eval"),
        Value::boolean(true)
    );
    assert_eq!(
        eval("var u; try { u.bar(1, 2); } catch (e) { e instanceof TypeError; }").expect("eval"),
        Value::boolean(true)
    );
    assert_eq!(
        eval("try { undefined.baz; } catch (e) { e.message; }").expect("eval"),
        Value::string(
            "Cannot read properties of undefined (reading 'baz')"
                .to_owned()
                .into()
        )
    );
}

#[test]
fn spread_iterator_errors_are_catchable_at_top_level() {
    // A throw raised while evaluating a spread must unwind through an enclosing
    // try/catch in the global script frame, not escape the VM loop. Covers array
    // literal, call, new, and object spread.
    let throwing_iterable = "var bad = { [Symbol.iterator]() { return { next() { throw new TypeError('boom'); } }; } };";
    assert_eq!(
        eval(&format!(
            "{throwing_iterable} var c = ''; try {{ [...bad]; }} catch (e) {{ c = e.name; }} c;"
        )),
        Ok(Value::string("TypeError".to_owned().into()))
    );
    assert_eq!(
        eval(&format!(
            "{throwing_iterable} var c = ''; try {{ Math.max(...bad); }} catch (e) {{ c = e.name; }} c;"
        )),
        Ok(Value::string("TypeError".to_owned().into()))
    );
    assert_eq!(
        eval(&format!(
            "{throwing_iterable} var c = ''; try {{ new (class {{}})(...bad); }} catch (e) {{ c = e.name; }} c;"
        )),
        Ok(Value::string("TypeError".to_owned().into()))
    );
    // Object spread invokes getters; a throwing getter is catchable too.
    assert_eq!(
        eval(
            "var c = ''; try { var o = { ...{ get x() { throw new TypeError('g'); } } }; } catch (e) { c = e.name; } c;"
        ),
        Ok(Value::string("TypeError".to_owned().into()))
    );
}

#[test]
fn template_literal_tostring_errors_are_catchable() {
    // A throw raised while coercing a substitution to string in a template
    // literal must unwind to an enclosing try/catch, not escape the VM loop.
    assert_eq!(
        eval(
            "var bad = { toString() { throw new TypeError('x'); } };
             var c = ''; try { `${bad}`; } catch (e) { c = e.name; } c;"
        ),
        Ok(Value::string("TypeError".to_owned().into()))
    );
    // Coercing a Symbol in a template is a catchable TypeError too.
    assert_eq!(
        eval("var c = ''; try { `${Symbol()}`; } catch (e) { c = e.name; } c;"),
        Ok(Value::string("TypeError".to_owned().into()))
    );
}

#[test]
fn internal_errors_use_stable_intrinsics_after_global_constructor_rebinding() {
    assert_eq!(
        eval(include_str!(
            "../../../../tests/fixtures/compare-qjs/s3b-scope-error-intrinsics.js"
        )),
        Ok(Value::string("true:true:true:true:true:true:true:0".into()))
    );
}

#[cfg(feature = "perf-counters")]
#[test]
fn internal_rejection_error_materialization_constructs_no_execution_context() {
    let crate::ValueOwned::Function(function) =
        (eval("(function retained() {})").unwrap()).into_owned()
    else {
        panic!("ordinary function");
    };
    let creation = function.creation_context();
    let expected = creation
        .realm
        .error_prototype(crate::context::ErrorKind::TypeError)
        .unwrap();
    let mut root = crate::context::HostRoot::new(creation.realm.clone());
    let env = root.context();
    env.insert_realm("TypeError".into(), Value::undefined());
    crate::reset_counters();
    let error = crate::RuntimeError {
        thrown: None,
        message: "TypeError: retained intrinsic".into(),
    };
    let crate::ValueOwned::Object(value) =
        (crate::error::runtime_error_to_value(error, &env)).into_owned()
    else {
        panic!("intrinsic error object");
    };
    assert!(
        matches!(value.prototype_slot(), Some(crate::Prototype::Object(prototype)) if prototype.ptr_eq(&expected))
    );
    assert_eq!(
        value.own_property("message").unwrap().value,
        Value::string("retained intrinsic".into())
    );
    assert!(crate::error::is_error_object(&value));
    let counts = crate::counters().unwrap();
    assert_eq!(counts.call_env_constructions, 0);
    assert_eq!(counts.call_env_clones, 0);
}
