//! `NewPromiseCapability(C)` (ES2023 27.2.1.5) and its GetCapabilitiesExecutor.
//!
//! A promise capability bundles a promise object with the `resolve`/`reject`
//! functions that settle it. The native `%Promise%` fast path builds these
//! directly; an arbitrary constructor `C` (e.g. a subclass or a plain function
//! passed via `Promise.all.call(C, ...)`) is invoked as `Construct(C, «executor»)`
//! where `executor` is a fresh GetCapabilitiesExecutor function that records the
//! resolve/reject arguments it is called with.

use crate::function::NativeCaptures;

use crate::{
    Function, NativeFunction, ObjectRef, RuntimeError, Value, call_function_slice,
    construct_function, ensure_constructor,
};

use super::{new_pending_promise, resolving_function_pair};

/// Internal slot on a GetCapabilitiesExecutor holding the shared capability
/// record it writes `resolve`/`reject` into.
const CAPABILITY_RESOLVE: &str = "resolve";
const CAPABILITY_REJECT: &str = "reject";

/// A resolved promise capability: the constructed promise plus its resolve and
/// reject functions.
pub(crate) struct PromiseCapability {
    pub(crate) promise: Value,
    pub(crate) resolve: Value,
    pub(crate) reject: Value,
}

/// `NewPromiseCapability(C)`.
///
/// When `c` is the realm's native `%Promise%` constructor we build the
/// capability directly (the common, fast path). Otherwise we run the generic
/// algorithm: construct `C` with a GetCapabilitiesExecutor and read back the
/// resolve/reject it captured, validating that both are callable.
pub(crate) fn new_promise_capability(
    c: &Value,
    env: &mut crate::context::Context<'_>,
) -> Result<PromiseCapability, RuntimeError> {
    ensure_constructor(c)?;

    if is_native_promise_constructor(c, env) {
        let promise = new_pending_promise(env);
        let (resolve, reject) = resolving_function_pair(
            env.realm(),
            Value::object(promise.clone()),
            env.realm().atoms(),
        );
        return Ok(PromiseCapability {
            promise: Value::object(promise),
            resolve,
            reject,
        });
    }

    // Generic path: the executor stashes resolve/reject into a shared record
    // object that we read after Construct(C, «executor»).
    let record = ObjectRef::new_ordered(Vec::new(), env.realm().atoms());
    let mut executor = Function::new_native(
        None,
        2,
        NativeFunction::PromiseGetCapabilitiesExecutor,
        false,
        env.realm(),
    );
    executor.set_native_captures(NativeCaptures::PromiseCapability(record.clone()));

    let promise = construct_function(c.clone(), c.clone(), vec![Value::function(executor)], env)?;

    let resolve = record
        .own_property(CAPABILITY_RESOLVE)
        .map(|property| property.value)
        .unwrap_or(Value::undefined());
    let reject = record
        .own_property(CAPABILITY_REJECT)
        .map(|property| property.value)
        .unwrap_or(Value::undefined());
    if !crate::function::is_callable_value(&resolve) || !crate::function::is_callable_value(&reject)
    {
        return Err(RuntimeError::type_error(
            "Promise resolve or reject function is not callable",
        ));
    }

    Ok(PromiseCapability {
        promise,
        resolve,
        reject,
    })
}

/// GetCapabilitiesExecutor function (ES2023 27.2.1.5.1). Throws if its
/// capability record already has resolve/reject set; otherwise stores them.
pub(crate) fn native_get_capabilities_executor(
    function: &Function,
    argument_values: &[Value],
    _env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let NativeCaptures::PromiseCapability(record) = function.native_captures() else {
        return Err(RuntimeError::msg(
            "Promise capability executor is missing its record",
        ));
    };
    // Per spec, the executor throws only if a previous call already stored a
    // *non-undefined* resolve or reject. A first call with undefined arguments
    // still "uses up" the slots but leaves them undefined, so a later call with
    // real functions is permitted.
    let stored_resolve = record
        .own_property(CAPABILITY_RESOLVE)
        .map(|property| property.value);
    let stored_reject = record
        .own_property(CAPABILITY_REJECT)
        .map(|property| property.value);
    if matches!(stored_resolve, Some(value) if !matches!(value.view(), crate::ValueView::Undefined))
        || matches!(stored_reject, Some(value) if !matches!(value.view(), crate::ValueView::Undefined))
    {
        return Err(RuntimeError::type_error(
            "Promise capability executor already invoked",
        ));
    }
    let resolve = crate::conversion::arg(argument_values, 0);
    let reject = crate::conversion::arg(argument_values, 1);
    record.define_non_enumerable(CAPABILITY_RESOLVE.to_owned(), resolve);
    record.define_non_enumerable(CAPABILITY_REJECT.to_owned(), reject);
    Ok(Value::undefined())
}

/// Returns true when `c` is the realm's own `%Promise%` constructor, so the
/// capability can be built without observable user code.
pub(super) fn is_native_promise_constructor(c: &Value, env: &crate::context::Context<'_>) -> bool {
    let crate::ValueView::Function(function) = c.view() else {
        return false;
    };
    if function.native != Some(NativeFunction::Promise) {
        return false;
    }
    // `%Promise%.prototype` is non-writable and non-configurable (ES2025 27.2.4.3),
    // so pointer identity with the realm's intrinsic constructor immediately proves
    // its prototype matches the realm prototype without an own-property lookup.
    if env
        .realm()
        .intrinsic_constructor(crate::context::IntrinsicConstructor::Promise)
        .is_some_and(|ctor| function.ptr_eq(&ctor))
    {
        return true;
    }
    is_native_promise_constructor_slow(function, env)
}

#[cold]
#[inline(never)]
fn is_native_promise_constructor_slow(
    function: &Function,
    env: &crate::context::Context<'_>,
) -> bool {
    let Some(realm_prototype) = env
        .realm()
        .constructor_prototype_ref(crate::context::ConstructorIntrinsic::Promise)
    else {
        return true;
    };
    match function
        .own_property("prototype")
        .map(|property| property.value)
        .map(crate::Value::into_owned)
    {
        Some(crate::ValueOwned::Object(prototype)) => prototype.ptr_eq(realm_prototype),
        _ => true,
    }
}

/// `IsPromise`-aware capability resolution helper exposed for combinators:
/// resolves the capability's promise with `value` by calling its resolve fn.
pub(crate) fn capability_resolve(
    capability: &PromiseCapability,
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    call_function_slice(&capability.resolve, Value::undefined(), &[value], env)
}

/// Calls the capability's reject function with `reason`.
pub(crate) fn capability_reject(
    capability: &PromiseCapability,
    reason: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    call_function_slice(&capability.reject, Value::undefined(), &[reason], env)
}
