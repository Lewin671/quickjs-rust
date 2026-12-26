use crate::function::NativeCaptures;
use crate::function::PromisePrototypeCaptures;
use std::collections::HashMap;

use crate::builtins::install::{BuiltinMethod, install_global_binding};
use crate::{
    Function, NativeFunction, ObjectRef, Property, PropertyKey, RuntimeError, Value,
    call_function_slice, ensure_constructor, property_value, property_value_key, symbol,
    value::{PromiseReaction, PromiseReactionTarget, PromiseState},
};

mod all;
pub(crate) mod all_settled;
pub(crate) mod any;
mod capability;
mod jobs;
mod perform;
mod race;
pub(crate) mod r#try;
pub(crate) mod with_resolvers;

pub(crate) use all::{native_promise_all, native_promise_all_resolve_element};
pub(crate) use capability::native_get_capabilities_executor;
pub(crate) use jobs::{
    PromiseJob, drain_promise_jobs, drain_promise_jobs_until_dynamic_import,
    enqueue_async_dispose_settle_job,
};
use jobs::{enqueue_async_resume_job, enqueue_promise_reaction_job, enqueue_promise_thenable_job};
pub(crate) use race::native_promise_race;

const PROMISE_FULFILLED: &str = "fulfilled";
const PROMISE_REJECTED: &str = "rejected";

const PROMISE_PROTOTYPE_METHODS: &[BuiltinMethod] = &[
    BuiltinMethod::new("catch", 1, NativeFunction::PromisePrototypeCatch),
    BuiltinMethod::new("finally", 1, NativeFunction::PromisePrototypeFinally),
    BuiltinMethod::new("then", 2, NativeFunction::PromisePrototypeThen),
];

const PROMISE_STATIC_METHODS: &[BuiltinMethod] = &[
    BuiltinMethod::new("all", 1, NativeFunction::PromiseAll),
    BuiltinMethod::new("any", 1, NativeFunction::PromiseAny),
    BuiltinMethod::new("allSettled", 1, NativeFunction::PromiseAllSettled),
    BuiltinMethod::new("race", 1, NativeFunction::PromiseRace),
    BuiltinMethod::new("try", 1, NativeFunction::PromiseTry),
    BuiltinMethod::new("withResolvers", 0, NativeFunction::PromiseWithResolvers),
    BuiltinMethod::new("resolve", 1, NativeFunction::PromiseResolve),
    BuiltinMethod::new("reject", 1, NativeFunction::PromiseReject),
];

#[cold]
#[inline(never)]
pub(crate) fn install_promise(
    env: &mut crate::context::Context<'_>,
    global_this: &Value,
    object_prototype: ObjectRef,
) {
    let realm = env.realm();
    let promise_prototype = ObjectRef::with_ordered_prototype(
        Vec::new(),
        Some(object_prototype.clone()),
        realm.atoms(),
    );
    promise_prototype.set_to_string_tag("Promise");
    symbol::define_well_known_to_string_tag(env, &promise_prototype, "Promise");
    let promise_function = Function::new_native_constructor_with_prototype(
        "Promise",
        1,
        NativeFunction::Promise,
        Property::fixed_non_enumerable(Value::object(promise_prototype.clone())),
        realm,
    );

    let mut proto_entries = Vec::with_capacity(1 + PROMISE_PROTOTYPE_METHODS.len());
    proto_entries.push((
        "constructor",
        Property::non_enumerable(Value::function(promise_function.clone())),
    ));
    append_promise_methods(
        &mut proto_entries,
        realm,
        PROMISE_PROTOTYPE_METHODS,
        &promise_prototype,
        None,
    );
    promise_prototype.define_builtin_properties(proto_entries);

    symbol::define_species_accessor(env, &promise_function);
    let mut static_entries = Vec::with_capacity(PROMISE_STATIC_METHODS.len());
    append_promise_methods(
        &mut static_entries,
        realm,
        PROMISE_STATIC_METHODS,
        &promise_prototype,
        Some(&object_prototype),
    );
    promise_function.define_builtin_properties(static_entries);

    // Record `%Promise.prototype%` and `%Promise%` on the realm so internal
    // promises (e.g. `await`, `import(...)`, `SpeciesConstructor`) keep using
    // the realm intrinsics even after `globalThis.Promise` is reassigned or
    // deleted.
    realm.initialize_constructor_prototype(
        crate::context::ConstructorIntrinsic::Promise,
        promise_prototype,
    );
    realm.initialize_intrinsic_constructor(
        crate::context::IntrinsicConstructor::Promise,
        promise_function.clone(),
    );
    install_global_binding(
        env,
        global_this,
        "Promise",
        Value::function(promise_function),
    );
}

#[cold]
#[inline(never)]
fn append_promise_methods(
    entries: &mut Vec<(&'static str, Property)>,
    realm: &crate::function::Realm,
    methods: &[BuiltinMethod],
    promise_prototype: &ObjectRef,
    object_prototype: Option<&ObjectRef>,
) {
    for method in methods {
        let mut function = Function::new_native_static(
            Some(method.name),
            usize::from(method.length),
            method.native,
            false,
            realm,
        );
        function.set_native_captures(NativeCaptures::PromisePrototypes(
            PromisePrototypeCaptures {
                promise: promise_prototype.clone(),
                object: object_prototype.cloned(),
                aggregate_error: (object_prototype.is_some()
                    && matches!(method.native, NativeFunction::PromiseAny))
                .then(|| {
                    realm
                        .error_constructor(crate::context::ErrorKind::AggregateError)
                        .map(Value::function)
                })
                .flatten(),
            },
        ));
        entries.push((
            method.name,
            Property::non_enumerable(Value::function(function)),
        ));
    }
}

pub(crate) fn native_promise(
    function: &Function,
    this_value: Value,
    argument_values: &[Value],
    is_construct: bool,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    if !is_construct {
        return Err(RuntimeError::type_error(
            "Constructor Promise requires 'new'",
        ));
    }
    let executor = crate::conversion::arg(argument_values, 0);
    if !crate::function::is_callable_value(&executor) {
        return Err(RuntimeError::type_error(
            "Promise resolver must be callable",
        ));
    }
    let object = match this_value.into_owned() {
        crate::ValueOwned::Object(object) => object,
        _ => ObjectRef::with_prototype_slot(
            HashMap::new(),
            crate::native_construct_prototype_slot(function, env)?,
            env.realm().atoms(),
        ),
    };
    initialize_promise(&object);
    let promise = Value::object(object.clone());
    // The resolve/reject functions are anonymous built-in functions (name "")
    // sharing one alreadyResolved guard.
    let (resolve, reject) = resolving_function_pair(env.realm(), promise, env.realm().atoms());
    if let Err(error) = call_function_slice(
        &executor,
        Value::undefined(),
        &[resolve, reject.clone()],
        env,
    ) {
        // A throw from the executor rejects via the reject function so its
        // alreadyResolved guard suppresses the rejection when resolve/reject was
        // already called (e.g. `resolve(x); throw e;`).
        let reason = crate::error::runtime_error_to_value(error, env);
        call_function_slice(&reject, Value::undefined(), &[reason], env)?;
    }
    Ok(Value::object(object))
}

pub(crate) fn native_promise_resolve(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    // 1. Let C be the this value. 2. If Type(C) is not Object, throw TypeError.
    if !crate::conversion::is_object_like(&this_value) {
        return Err(promise_receiver_not_object_error());
    }
    promise_resolve(&this_value, crate::conversion::arg(argument_values, 0), env)
}

pub(crate) fn native_promise_reject(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    if !crate::conversion::is_object_like(&this_value) {
        return Err(promise_receiver_not_object_error());
    }
    let reason = crate::conversion::arg(argument_values, 0);
    if capability::is_native_promise_constructor(&this_value, env) {
        let promise = new_pending_promise(env);
        settle_promise(&promise, PromiseState::Rejected, reason, env);
        return Ok(Value::object(promise));
    }
    let capability = capability::new_promise_capability(&this_value, env)?;
    capability::capability_reject(&capability, reason, env)?;
    Ok(capability.promise)
}

/// `PromiseResolve(C, x)` (ES2023 27.2.4.7.1): returns `x` if it is already a
/// promise built by `C`, otherwise wraps it in a freshly resolved capability.
pub(crate) fn promise_resolve(
    c: &Value,
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let is_native_c = capability::is_native_promise_constructor(c, env);
    if let crate::ValueView::Object(promise) = value.view()
        && is_promise_object(promise)
    {
        if is_native_c && is_unmodified_native_promise(promise, env.realm()) {
            return Ok(value);
        }
        let constructor = property_value(value.clone(), "constructor", env)?;
        if constructor.same_value(c) {
            return Ok(value);
        }
    }
    if is_native_c {
        let promise = new_pending_promise(env);
        resolve_promise(&promise, value, env);
        return Ok(Value::object(promise));
    }
    let capability = capability::new_promise_capability(c, env)?;
    capability::capability_resolve(&capability, value, env)?;
    Ok(capability.promise)
}

pub(crate) fn native_promise_then(
    function: &Function,
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let crate::ValueOwned::Object(promise) = this_value.into_owned() else {
        return Err(not_a_promise_error());
    };
    if !is_promise_object(&promise) {
        return Err(not_a_promise_error());
    }
    let on_fulfilled = callable_or_undefined(argument_values.first());
    let on_rejected = callable_or_undefined(argument_values.get(1));

    // Fast path for unmodified native `%Promise%`: skips `SpeciesConstructor`
    // property lookups, `resolving_function_pair` (`already_resolved` + 2 JS
    // `Function`s + 2 `NativeCaptures`), and settles the child `Promise`
    // directly via `PromiseReactionTarget::NativePromise`.
    let native_fast = if is_unmodified_native_promise_species(&promise, env) {
        true
    } else {
        let species = species_constructor(&promise, function, env)?;
        if capability::is_native_promise_constructor(&species, env) {
            true
        } else {
            let capability = capability::new_promise_capability(&species, env)?;
            let fulfill_reaction = promise_reaction_for_capability(on_fulfilled, &capability, true);
            let reject_reaction = promise_reaction_for_capability(on_rejected, &capability, false);
            return attach_or_enqueue_then_reactions(
                &promise,
                fulfill_reaction,
                reject_reaction,
                capability.promise,
                env,
            );
        }
    };
    debug_assert!(native_fast);
    let result_promise = new_pending_promise(env);
    let fulfill_reaction = promise_reaction(on_fulfilled, result_promise.clone(), true);
    let reject_reaction = promise_reaction(on_rejected, result_promise.clone(), false);
    attach_or_enqueue_then_reactions(
        &promise,
        fulfill_reaction,
        reject_reaction,
        Value::object(result_promise),
        env,
    )
}

fn attach_or_enqueue_then_reactions(
    promise: &ObjectRef,
    fulfill_reaction: PromiseReaction,
    reject_reaction: PromiseReaction,
    result: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    match promise.promise_state_and_result() {
        Some((PromiseState::Pending, _)) => {
            promise.add_promise_reaction(fulfill_reaction);
            promise.add_promise_reaction(reject_reaction);
        }
        Some((PromiseState::Fulfilled, value)) => {
            enqueue_promise_reaction_job(env, fulfill_reaction, value);
        }
        Some((PromiseState::Rejected, reason)) => {
            enqueue_promise_reaction_job(env, reject_reaction, reason);
        }
        None => return Err(not_a_promise_error()),
    }
    Ok(result)
}

/// True when `promise` has no own `"constructor"`, inherits directly from the
/// realm's `%Promise.prototype%`, and `%Promise.prototype%.constructor` is
/// still an own data property equal to `realm_ctor`. Under those invariants
/// `Get(promise, "constructor")` is guaranteed to evaluate to `realm_ctor`
/// with zero observable side effects.
#[inline(never)]
fn is_unmodified_native_promise_with_ctor(
    promise: &ObjectRef,
    realm: &crate::function::Realm,
    realm_ctor: &Function,
) -> bool {
    let Some(realm_proto) =
        realm.constructor_prototype_ref(crate::context::ConstructorIntrinsic::Promise)
    else {
        return false;
    };
    if !promise.prototype_is_object_ptr(realm_proto) {
        return false;
    }
    if !promise.with_named(|store| store.is_empty()) && promise.has_own_property("constructor") {
        return false;
    }
    realm_proto.with_named(|store| {
        let Some(key) = store.domain().find("constructor") else {
            return false;
        };
        let Ok(Some(slot)) = store.data_slot(&key) else {
            return false;
        };
        store.slot_value(slot).is_some_and(|value| {
            matches!(
                value.view(),
                crate::ValueView::Function(f) if f.ptr_eq(realm_ctor)
            )
        })
    })
}

#[inline(never)]
fn is_unmodified_native_promise(promise: &ObjectRef, realm: &crate::function::Realm) -> bool {
    let Some(realm_ctor) =
        realm.intrinsic_constructor(crate::context::IntrinsicConstructor::Promise)
    else {
        return false;
    };
    is_unmodified_native_promise_with_ctor(promise, realm, &realm_ctor)
}

/// True when `SpeciesConstructor(promise, %Promise%)` is guaranteed to return
/// the current realm's `%Promise%` with zero observable property side effects.
#[inline(never)]
fn is_unmodified_native_promise_species(
    promise: &ObjectRef,
    env: &crate::context::Context<'_>,
) -> bool {
    let realm = env.realm();
    let Some(realm_ctor) =
        realm.intrinsic_constructor(crate::context::IntrinsicConstructor::Promise)
    else {
        return false;
    };
    if !is_unmodified_native_promise_with_ctor(promise, realm, &realm_ctor) {
        return false;
    }
    let Some(species_sym) = symbol::species_symbol(env) else {
        return false;
    };
    let Some(species_prop) = realm_ctor.own_symbol_property(&species_sym) else {
        return false;
    };
    species_prop.is_accessor()
        && species_prop.getter().is_some_and(|getter| {
            matches!(
                getter.view(),
                crate::ValueView::Function(f) if f.native == Some(NativeFunction::SpeciesGetter)
            )
        })
}

/// `SpeciesConstructor(O, defaultConstructor)` (ES2023 7.3.22) specialised to
/// promises: reads `O.constructor`, then `constructor[Symbol.species]`, falling
/// back to the realm `%Promise%` when either is undefined/null.
fn species_constructor(
    object: &ObjectRef,
    promise_function: &Function,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    species_constructor_of(Value::object(object.clone()), promise_function, env)
}

/// Like [`species_constructor`] but for any object-typed receiver (including a
/// Proxy), as `Promise.prototype.finally` permits.
fn species_constructor_of(
    object: Value,
    promise_function: &Function,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let default = default_promise_constructor(promise_function, env);
    let constructor = property_value(object, "constructor", env)?;
    if matches!(constructor.view(), crate::ValueView::Undefined) {
        return Ok(default);
    }
    if !crate::conversion::is_object_like(&constructor) {
        return Err(RuntimeError::type_error(
            "constructor property is not an object",
        ));
    }
    let species = match symbol::species_symbol(env) {
        Some(symbol) => property_value_key(constructor, &PropertyKey::Symbol(symbol), env)?,
        None => return Ok(default),
    };
    if matches!(
        species.view(),
        crate::ValueView::Undefined | crate::ValueView::Null
    ) {
        return Ok(default);
    }
    ensure_constructor(&species)?;
    Ok(species)
}

/// Resolves the realm `%Promise%` constructor that serves as the default in
/// SpeciesConstructor and NewPromiseCapability fallbacks.
fn default_promise_constructor(
    promise_function: &Function,
    env: &crate::context::Context<'_>,
) -> Value {
    promise_function
        .creation_realm()
        .intrinsic_constructor(crate::context::IntrinsicConstructor::Promise)
        .or_else(|| {
            env.realm()
                .intrinsic_constructor(crate::context::IntrinsicConstructor::Promise)
        })
        .map(Value::function)
        .unwrap_or(Value::undefined())
}

pub(crate) fn native_promise_catch(
    _function: &Function,
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let on_rejected = crate::conversion::arg(argument_values, 0);
    call_promise_then(this_value, &[Value::undefined(), on_rejected], env)
}

pub(crate) fn native_promise_finally(
    function: &Function,
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    // 1. Let promise be the this value. 2. If Type(promise) is not Object, throw.
    if !crate::conversion::is_object_like(&this_value) {
        return Err(promise_receiver_not_object_error());
    }
    // 3. Let C be SpeciesConstructor(promise, %Promise%).
    let constructor = species_constructor_of(this_value.clone(), function, env)?;
    let on_finally = crate::conversion::arg(argument_values, 0);
    let (on_fulfilled, on_rejected) = if crate::function::is_callable_value(&on_finally) {
        (
            finally_reaction_function(
                env.realm(),
                NativeFunction::PromisePrototypeFinallyFulfilled,
                on_finally.clone(),
                constructor.clone(),
                env.realm().atoms(),
            ),
            finally_reaction_function(
                env.realm(),
                NativeFunction::PromisePrototypeFinallyRejected,
                on_finally,
                constructor,
                env.realm().atoms(),
            ),
        )
    } else {
        (on_finally.clone(), on_finally)
    };
    call_promise_then(this_value, &[on_fulfilled, on_rejected], env)
}

/// Shared `thenFinally`/`catchFinally` reaction (ES2023 27.2.5.3.1–2).
pub(crate) fn native_promise_finally_reaction(
    function: &Function,
    argument_values: &[Value],
    reject: bool,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let value = crate::conversion::arg(argument_values, 0);
    let result = call_finally_handler(function, env)?;
    let constructor = finally_constructor(function);
    let promise = promise_resolve(&constructor, result, env)?;
    let thunk = finally_thunk(
        env.realm(),
        if reject {
            NativeFunction::PromisePrototypeFinallyThrowerThunk
        } else {
            NativeFunction::PromisePrototypeFinallyValueThunk
        },
        value,
        env.realm().atoms(),
    );
    call_promise_then(promise, &[thunk], env)
}

/// Value thunk `() => value` returned by `thenFinally`.
pub(crate) fn native_promise_finally_value_thunk(
    function: &Function,
) -> Result<Value, RuntimeError> {
    Ok(match function.native_captures() {
        NativeCaptures::PromiseFinallyValue(value) => value.clone(),
        _ => Value::undefined(),
    })
}

/// Thrower thunk `() => { throw reason; }` returned by `catchFinally`.
pub(crate) fn native_promise_finally_thrower_thunk(
    function: &Function,
) -> Result<Value, RuntimeError> {
    let reason = match function.native_captures() {
        NativeCaptures::PromiseFinallyValue(value) => value.clone(),
        _ => Value::undefined(),
    };
    Err(RuntimeError {
        thrown: Some(Box::new(reason)),
        message: "Promise finally rejected".to_owned(),
    })
}

pub(crate) fn native_promise_resolve_function(
    function: &Function,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    if resolving_function_already_resolved(function) {
        return Ok(Value::undefined());
    }
    let promise = promise_from_resolving_function(function)?;
    resolve_promise(&promise, crate::conversion::arg(argument_values, 0), env);
    Ok(Value::undefined())
}

pub(crate) fn native_promise_reject_function(
    function: &Function,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    if resolving_function_already_resolved(function) {
        return Ok(Value::undefined());
    }
    let promise = promise_from_resolving_function(function)?;
    settle_promise(
        &promise,
        PromiseState::Rejected,
        crate::conversion::arg(argument_values, 0),
        env,
    );
    Ok(Value::undefined())
}

pub(crate) fn is_promise_object(object: &ObjectRef) -> bool {
    object.is_promise_object()
}

/// Creates a fresh pending promise (a "promise capability" in spec terms) whose
/// `[[Prototype]]` is `%Promise.prototype%`. Used by the async-function driver
/// for the promise it returns to the caller.
pub(crate) fn new_pending_promise(env: &crate::context::Context<'_>) -> ObjectRef {
    new_pending_promise_in_realm(env.realm())
}

pub(crate) fn new_pending_promise_in_realm(realm: &crate::function::Realm) -> ObjectRef {
    let prototype = realm.constructor_prototype(crate::context::ConstructorIntrinsic::Promise);
    let promise = ObjectRef::with_ordered_prototype(Vec::new(), prototype, realm.atoms());
    initialize_promise(&promise);
    promise
}

/// Runtime semantics of `import(specifier)` (ES2023 13.3.10.1). Builds a fresh
/// `%Promise%` capability (always the realm's native Promise, independent of any
/// reassigned global `Promise`), coerces `specifier` to a string, and — unless
/// that coercion throws (in which case the promise rejects, never the call) —
/// schedules a host load job that settles the promise with the module namespace
/// or a load/link/evaluate error. Returns the capability's promise.
pub(crate) fn dynamic_import(
    specifier: Value,
    options: Option<Value>,
    env: &mut crate::context::Context<'_>,
) -> Value {
    let promise = new_pending_promise(env);
    let (resolve, reject) = resolving_function_pair(
        env.realm(),
        Value::object(promise.clone()),
        env.realm().atoms(),
    );
    let specifier_string = match crate::to_js_string_with_env(specifier, env) {
        Ok(string) => string,
        Err(error) => {
            // IfAbruptRejectPromise: a ToString failure rejects the promise.
            let reason = crate::error::runtime_error_to_value(error, env);
            let _ = call_function_slice(&reject, Value::undefined(), &[reason], env);
            return Value::object(promise);
        }
    };
    // EvaluateImportCall validates the options/attributes after ToString of the
    // specifier; any violation rejects the promise. Attributes are otherwise
    // unused for resolution here.
    let module_type = match options {
        Some(options) => match validate_import_options(options, env) {
            Ok(module_type) => module_type,
            Err(error) => {
                let reason = crate::error::runtime_error_to_value(error, env);
                let _ = call_function_slice(&reject, Value::undefined(), &[reason], env);
                return Value::object(promise);
            }
        },
        None => None,
    };
    jobs::enqueue_dynamic_import_job(env, resolve, reject, specifier_string, module_type);
    Value::object(promise)
}

/// Validates the second argument to `import(...)` (an options object whose
/// `with` property holds the import-attributes record): `undefined` is allowed,
/// a non-object options or non-object `with` is a TypeError, and every own
/// enumerable attribute value must be a String (EvaluateImportCall).
fn validate_import_options(
    options: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Option<String>, RuntimeError> {
    if matches!(options.view(), crate::ValueView::Undefined) {
        return Ok(None);
    }
    if !crate::conversion::is_object_like(&options) {
        return Err(RuntimeError::type_error("import options must be an object"));
    }
    let attributes = property_value(options, "with", env)?;
    if matches!(attributes.view(), crate::ValueView::Undefined) {
        return Ok(None);
    }
    if !crate::conversion::is_object_like(&attributes) {
        return Err(RuntimeError::type_error(
            "import 'with' attributes must be an object",
        ));
    }
    let mut module_type = None;
    for (key, value) in crate::object::enumerable_property_entries(attributes, env)? {
        if !matches!(value.view(), crate::ValueView::String(_)) {
            return Err(RuntimeError::type_error(
                "import attribute value must be a string",
            ));
        }
        if key.eq_str("type")
            && let crate::ValueOwned::String(value) = value.into_owned()
        {
            module_type = Some(
                value
                    .to_utf8_strict()
                    .unwrap_or_else(|_| "\0invalid-utf16-module-type".to_owned()),
            );
        }
    }
    Ok(module_type)
}

/// Resolves a promise capability with `value` (running the
/// thenable-unwrapping resolution algorithm). Used to settle an async
/// function's returned promise with the body's return value.
pub(crate) fn resolve_promise_capability(
    promise: &ObjectRef,
    value: Value,
    env: &mut crate::context::Context<'_>,
) {
    resolve_promise(promise, value, env);
}

/// Rejects a promise capability with `reason`. Used to settle an async
/// function's returned promise when its body throws.
pub(crate) fn reject_promise_capability(
    promise: &ObjectRef,
    reason: Value,
    env: &mut crate::context::Context<'_>,
) {
    settle_promise(promise, PromiseState::Rejected, reason, env);
}

/// `%AsyncIteratorPrototype% [ @@asyncDispose ] ()`
/// (proposal-explicit-resource-management).
pub(crate) fn async_iterator_async_dispose(
    this_value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let capability = new_pending_promise(env);
    let outcome: Result<Option<Value>, RuntimeError> = (|| {
        let return_method = property_value(this_value.clone(), "return", env)?;
        if matches!(
            return_method.view(),
            crate::ValueView::Undefined | crate::ValueView::Null
        ) {
            return Ok(None);
        }
        if !crate::function::is_callable_value(&return_method) {
            return Err(RuntimeError::type_error("return method is not callable"));
        }
        let result = call_function_slice(&return_method, this_value, &[], env)?;
        let promise_constructor = env
            .realm()
            .intrinsic_constructor(crate::context::IntrinsicConstructor::Promise)
            .map(Value::function)
            .unwrap_or(Value::undefined());
        promise_resolve(&promise_constructor, result, env).map(Some)
    })();
    match outcome {
        Ok(None) => resolve_promise_capability(&capability, Value::undefined(), env),
        Ok(Some(result_wrapper)) => {
            let unwrap = Value::function(Function::new_native(
                Some(""),
                1,
                NativeFunction::AsyncDisposeReturnUndefined,
                false,
                env.realm(),
            ));
            let chained = call_promise_then(result_wrapper, &[unwrap, Value::undefined()], env)?;
            resolve_promise_capability(&capability, chained, env);
        }
        Err(error) => {
            let reason = crate::error::runtime_error_to_value(error, env);
            reject_promise_capability(&capability, reason, env);
        }
    }
    Ok(Value::object(capability))
}

/// Zero-closure, zero-throwaway `Await(value)` driver for async functions and
/// async modules (ES2025 27.7.5.3).
///
/// - Primitive or non-thenable objects and already-settled unmodified native
///   `%Promise%` instances enqueue `PromiseJob::AsyncResume` directly with the
///   moved `SuspendedActivation` (zero `Function`, `NativeCaptures`, wrapper
///   `Promise`, or context `ObjectRef` allocations).
/// - Pending native `%Promise%` instances and custom thenables store the
///   activation on `reusable_context` (allocating one `ObjectRef` only if none
///   is supplied) and attach two GC-traced zero-closure `PromiseReaction`s.
#[inline(never)]
pub(crate) fn perform_async_await(
    value: Value,
    activation: crate::bytecode::SuspendedActivation,
    reusable_context: Option<ObjectRef>,
    result_promise: ObjectRef,
    env: &mut crate::context::Context<'_>,
) {
    // 1. Primitive values cannot be promises or thenables: `PromiseResolve(%Promise%, v)`
    //    synchronously fulfills an unobservable wrapper and enqueues 1 microtask.
    if !crate::conversion::is_object_like(&value) {
        enqueue_async_resume_job(env, activation, result_promise, value, false);
        return;
    }

    // 2. Native `%Promise%` value: check `Get(value, "constructor") === %Promise%`.
    if let crate::ValueView::Object(promise) = value.view()
        && is_promise_object(promise)
    {
        let same_constructor = if is_unmodified_native_promise(promise, env.realm()) {
            true
        } else {
            let realm_ctor = env
                .realm()
                .intrinsic_constructor(crate::context::IntrinsicConstructor::Promise)
                .map(Value::function)
                .unwrap_or(Value::undefined());
            match property_value(value.clone(), "constructor", env) {
                Ok(constructor) => constructor.same_value(&realm_ctor),
                Err(error) => {
                    let reason = crate::error::runtime_error_to_value(error, env);
                    enqueue_async_resume_job(env, activation, result_promise, reason, true);
                    return;
                }
            }
        };
        if same_constructor {
            match promise.promise_state_and_result() {
                Some((PromiseState::Fulfilled, result)) => {
                    enqueue_async_resume_job(env, activation, result_promise, result, false);
                }
                Some((PromiseState::Rejected, reason)) => {
                    enqueue_async_resume_job(env, activation, result_promise, reason, true);
                }
                Some((PromiseState::Pending, _)) => {
                    attach_async_await_reactions(
                        promise,
                        activation,
                        reusable_context,
                        result_promise,
                        env,
                    );
                }
                None => {}
            }
            return;
        }
    }

    // 3. Non-Promise object (or Promise with overridden `.constructor`):
    //    `PromiseResolve(%Promise%, value)` creates an internal `%Promise%` and
    //    runs `resolve(value)`, which synchronously performs `Get(value, "then")`.
    match promise_thenable_then(value.clone(), env) {
        Ok(None) => {
            enqueue_async_resume_job(env, activation, result_promise, value, false);
        }
        Err(error) => {
            let reason = crate::error::runtime_error_to_value(error, env);
            enqueue_async_resume_job(env, activation, result_promise, reason, true);
        }
        Ok(Some(then)) => {
            let wrapper = new_pending_promise(env);
            attach_async_await_reactions(
                &wrapper,
                activation,
                reusable_context,
                result_promise,
                env,
            );
            enqueue_promise_thenable_job(env, wrapper, value, then);
        }
    }
}

#[inline(never)]
fn attach_async_await_reactions(
    promise: &ObjectRef,
    activation: crate::bytecode::SuspendedActivation,
    reusable_context: Option<ObjectRef>,
    result_promise: ObjectRef,
    env: &crate::context::Context<'_>,
) {
    let context =
        reusable_context.unwrap_or_else(|| ObjectRef::new_ordered(Vec::new(), env.realm().atoms()));
    crate::bytecode::store_suspended_activation(&context, activation);
    promise.add_promise_reaction(PromiseReaction {
        handler: Value::object(context.clone()),
        target: PromiseReactionTarget::NativePromise(result_promise.clone()),
        fulfill: true,
    });
    promise.add_promise_reaction(PromiseReaction {
        handler: Value::object(context),
        target: PromiseReactionTarget::NativePromise(result_promise),
        fulfill: false,
    });
}

/// Implements the `await` plumbing: resolves `value` to a promise via
/// `PromiseResolve(%Promise%, value)`, then schedules `on_fulfilled` /
/// `on_rejected` as promise reactions whose handlers resume the suspended async
/// function through the job queue (spec 27.7.5.3 Await). The reactions feed a
/// throwaway capability promise; only their side effect (resuming the async
/// state) matters.
pub(crate) fn perform_await(
    value: Value,
    on_fulfilled: Value,
    on_rejected: Value,
    env: &mut crate::context::Context<'_>,
) {
    // The reactions need a result capability to satisfy the reaction-job
    // contract; the async driver ignores its eventual settlement.
    let throwaway = new_pending_promise(env);
    let fulfill_reaction = promise_reaction(on_fulfilled, throwaway.clone(), true);
    let reject_reaction = promise_reaction(on_rejected, throwaway, false);

    let promise_constructor = env
        .realm()
        .intrinsic_constructor(crate::context::IntrinsicConstructor::Promise)
        .map(Value::function)
        .unwrap_or(Value::undefined());
    let promise =
        match promise_resolve(&promise_constructor, value, env).map(crate::Value::into_owned) {
            Ok(crate::ValueOwned::Object(promise)) => promise,
            Ok(_) => return,
            Err(error) => {
                let reason = crate::error::runtime_error_to_value(error, env);
                enqueue_promise_reaction_job(env, reject_reaction, reason);
                return;
            }
        };

    perform_await_reactions_on_promise(promise, fulfill_reaction, reject_reaction, env);
}

/// Schedules `await` reactions for a promise that has already been produced by
/// `PromiseResolve`. Callers that need to handle `PromiseResolve` abrupt
/// completions synchronously can do that before reaching this helper.
pub(crate) fn perform_await_on_promise(
    promise: ObjectRef,
    on_fulfilled: Value,
    on_rejected: Value,
    env: &mut crate::context::Context<'_>,
) {
    // The reactions need a result capability to satisfy the reaction-job
    // contract; the async driver ignores its eventual settlement.
    let throwaway = new_pending_promise(env);
    let fulfill_reaction = promise_reaction(on_fulfilled, throwaway.clone(), true);
    let reject_reaction = promise_reaction(on_rejected, throwaway, false);

    perform_await_reactions_on_promise(promise, fulfill_reaction, reject_reaction, env);
}

fn perform_await_reactions_on_promise(
    promise: ObjectRef,
    fulfill_reaction: PromiseReaction,
    reject_reaction: PromiseReaction,
    env: &mut crate::context::Context<'_>,
) {
    match promise.promise_state_and_result() {
        Some((PromiseState::Pending, _)) => {
            promise.add_promise_reaction(fulfill_reaction);
            promise.add_promise_reaction(reject_reaction);
        }
        Some((PromiseState::Fulfilled, result)) => {
            enqueue_promise_reaction_job(env, fulfill_reaction, result);
        }
        Some((PromiseState::Rejected, result)) => {
            enqueue_promise_reaction_job(env, reject_reaction, result);
        }
        None => {}
    }
}

/// Brands `object` with `[[PromiseState]]` via the compact `ColdPayload::Slot`
/// layout (`%Promise.prototype%[Symbol.toStringTag]` supplies `"Promise"`).
fn initialize_promise(object: &ObjectRef) {
    object.init_promise_if_absent();
}

fn settle_promise(
    object: &ObjectRef,
    state: PromiseState,
    result: Value,
    env: &mut crate::context::Context<'_>,
) {
    let Some(reactions) = object.settle_promise_slots(state, result.clone()) else {
        return;
    };
    for reaction in reactions {
        if reaction.fulfill == (state == PromiseState::Fulfilled) {
            enqueue_promise_reaction_job(env, reaction, result.clone());
        }
    }
}

fn resolve_promise(object: &ObjectRef, value: Value, env: &mut crate::context::Context<'_>) {
    if matches!((value).view(), crate::ValueView::Object(value_object) if value_object.ptr_eq(object))
    {
        let reason = crate::error::runtime_error_to_value(
            RuntimeError::type_error("Chaining cycle detected for promise"),
            env,
        );
        settle_promise(object, PromiseState::Rejected, reason, env);
        return;
    }
    let then = match promise_thenable_then(value.clone(), env) {
        Ok(Some(then)) => then,
        Ok(None) => {
            settle_promise(object, PromiseState::Fulfilled, value, env);
            return;
        }
        Err(error) => {
            let reason = crate::error::runtime_error_to_value(error, env);
            settle_promise(object, PromiseState::Rejected, reason, env);
            return;
        }
    };
    enqueue_promise_thenable_job(env, object.clone(), value, then);
}

/// Builds the `(resolve, reject)` pair for `promise` sharing one
/// `alreadyResolved` cell, matching CreateResolvingFunctions (ES2023 27.2.1.3):
/// only the first of resolve/reject to run settles the promise. Both are
/// anonymous built-in functions (name "", length 1).
fn resolving_function_pair(
    realm: &crate::function::Realm,
    promise: Value,
    domain: &crate::property::atom::AtomDomain,
) -> (Value, Value) {
    let already_resolved = ObjectRef::new_ordered(Vec::new(), domain);
    let mut resolve = Function::new_native(
        None,
        1,
        NativeFunction::PromiseResolveFunction,
        false,
        realm,
    );
    resolve.set_native_captures(NativeCaptures::PromiseResolving {
        promise: promise.clone(),
        already_resolved: already_resolved.clone(),
    });
    let mut reject =
        Function::new_native(None, 1, NativeFunction::PromiseRejectFunction, false, realm);
    reject.set_native_captures(NativeCaptures::PromiseResolving {
        promise,
        already_resolved,
    });
    (Value::function(resolve), Value::function(reject))
}

/// Reads-and-sets the shared single-settlement guard on a resolving function,
/// returning whether it had already fired.
fn resolving_function_already_resolved(function: &Function) -> bool {
    let NativeCaptures::PromiseResolving {
        already_resolved: cell,
        ..
    } = function.native_captures()
    else {
        return false;
    };
    if cell.own_property("resolved").is_some() {
        return true;
    }
    cell.define_non_enumerable("resolved".to_owned(), Value::boolean(true));
    false
}

/// Builds an anonymous `thenFinally`/`catchFinally` function carrying the
/// `onFinally` handler and the species constructor `C`.
fn finally_reaction_function(
    realm: &crate::function::Realm,
    native: NativeFunction,
    handler: Value,
    constructor: Value,
    _domain: &crate::property::atom::AtomDomain,
) -> Value {
    let mut function = Function::new_native(None, 1, native, false, realm);
    function.set_native_captures(NativeCaptures::PromiseFinally {
        handler,
        constructor,
    });
    Value::function(function)
}

/// Builds an anonymous value/thrower thunk capturing the original outcome.
fn finally_thunk(
    realm: &crate::function::Realm,
    native: NativeFunction,
    value: Value,
    _domain: &crate::property::atom::AtomDomain,
) -> Value {
    let mut function = Function::new_native(None, 0, native, false, realm);
    function.set_native_captures(NativeCaptures::PromiseFinallyValue(value));
    Value::function(function)
}

fn finally_constructor(function: &Function) -> Value {
    match function.native_captures() {
        NativeCaptures::PromiseFinally { constructor, .. } => constructor.clone(),
        _ => Value::undefined(),
    }
}

fn call_finally_handler(
    function: &Function,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let handler = match function.native_captures() {
        NativeCaptures::PromiseFinally { handler, .. } => handler.clone(),
        _ => Value::undefined(),
    };
    call_function_slice(&handler, Value::undefined(), &[], env)
}

fn call_promise_then(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let then = property_value(this_value.clone(), "then", env)?;
    call_function_slice(&then, this_value, argument_values, env)
}

fn promise_from_resolving_function(function: &Function) -> Result<ObjectRef, RuntimeError> {
    if let NativeCaptures::PromiseResolving { promise, .. } = function.native_captures()
        && let Some(object) = promise.as_object()
        && is_promise_object(object)
    {
        return Ok(object.clone());
    }
    Err(RuntimeError::msg(
        "Promise resolving function is missing its promise",
    ))
}

#[cold]
#[inline(never)]
fn promise_receiver_not_object_error() -> RuntimeError {
    RuntimeError::type_error("Promise static method called on a non-object")
}

#[cold]
#[inline(never)]
fn not_a_promise_error() -> RuntimeError {
    RuntimeError::type_error("Promise.prototype.then called on incompatible receiver")
}

fn callable_or_undefined(value: Option<&Value>) -> Value {
    match value {
        Some(value) if crate::function::is_callable_value(value) => value.clone(),
        _ => Value::undefined(),
    }
}

fn promise_reaction(handler: Value, capability: ObjectRef, fulfill: bool) -> PromiseReaction {
    PromiseReaction {
        handler,
        target: PromiseReactionTarget::NativePromise(capability),
        fulfill,
    }
}

/// Builds a reaction whose result capability may be an arbitrary (non-native)
/// promise: the resolve/reject functions are stored so the reaction job calls
/// them directly instead of settling a native promise object.
fn promise_reaction_for_capability(
    handler: Value,
    capability: &capability::PromiseCapability,
    fulfill: bool,
) -> PromiseReaction {
    PromiseReaction {
        handler,
        target: PromiseReactionTarget::Functions {
            resolve: capability.resolve.clone(),
            reject: capability.reject.clone(),
        },
        fulfill,
    }
}

/// The settled outcome of `promise`, for the module top-level-await driver: a
/// rejection reason once the promise is rejected, the fulfillment value once it
/// is fulfilled, or `None` while it is still pending (or not a promise).
pub(crate) fn settled_outcome(promise: &ObjectRef) -> Option<Result<Value, Value>> {
    match promise.promise_state_and_result()? {
        (PromiseState::Fulfilled, result) => Some(Ok(result)),
        (PromiseState::Rejected, result) => Some(Err(result)),
        (PromiseState::Pending, _) => None,
    }
}

#[cfg(test)]
pub(crate) fn promise_debug_state_result(value: &Value) -> Option<(String, Value)> {
    let crate::ValueView::Object(object) = value.view() else {
        return None;
    };
    let (state, result) = object.promise_state_and_result()?;
    Some((state.as_str().to_owned(), result))
}

fn promise_thenable_then(
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Option<Value>, RuntimeError> {
    if !crate::conversion::is_object_like(&value) {
        return Ok(None);
    }
    let then = property_value(value, "then", env)?;
    if crate::function::is_callable_value(&then) {
        Ok(Some(then))
    } else {
        Ok(None)
    }
}
