//! Async generators and `for await ... of` (ES2023 27.6, 14.7.5.6).
//!
//! Calling an `async function*` returns an async generator object. Its
//! `next`/`return`/`throw` methods each return a promise of an iterator result.
//! The body reuses the generator suspend/resume machinery (`vm_generator`): a
//! suspension is tagged either as an `await` (resumed by a promise reaction) or
//! as a consumer-facing `yield` (resumed by the next/return/throw request).
//!
//! Per spec each async generator keeps a FIFO queue of pending requests
//! (AsyncGeneratorEnqueue). Overlapping `next()` calls are served in order: only
//! the front request drives the body at a time, and resolving it dequeues and
//! drains the next. `yield v` awaits `v` first (an implicit await), then
//! suspends delivering `{ value, done: false }`; `await` suspends on the job
//! queue like an async function; a return completion resolves the request with
//! `{ value, done: true }`; an exception rejects the pending request and
//! completes the generator.

use crate::function::NativeCaptures;
use std::collections::HashMap;

use crate::{
    Function, NativeFunction, ObjectRef, Property, RuntimeError, Value,
    bytecode::{
        GeneratorOutcome, GeneratorState, Resume, SuspendedActivation, is_suspended_at_plain_yield,
        resume_generator,
    },
    call_function, function_constructor_as_prototype_slot, function_intrinsic_prototype_slot,
    is_truthy, object_prototype, promise, property_value, symbol,
};

/// How a pending async-generator request was requested.
#[derive(Clone)]
enum RequestKind {
    Next(Value),
    Return(Value),
    Throw(Value),
}

/// One queued request: the resume to run and the promise capability to settle.
struct AsyncGeneratorRequest {
    kind: RequestKind,
    capability: ObjectRef,
}

/// The async generator object's internal state: its request queue plus a
/// draining flag so a reaction that fires while the queue is being served does
/// not re-enter the drain loop (re-entrancy guard).
pub(crate) struct AsyncGeneratorInternal {
    queue: Vec<AsyncGeneratorRequest>,
    draining: bool,
}

/// Installs `%AsyncGeneratorPrototype%` (with `next`/`return`/`throw`,
/// `Symbol.asyncIterator`, and the "AsyncGenerator" toStringTag) and
/// `%AsyncGeneratorFunction.prototype%`, recording both under intrinsic
/// bindings. `%AsyncGeneratorFunction%` is created only for prototype-chain
/// consistency and is not exposed as a global binding.
#[cold]
#[inline(never)]
pub(crate) fn install_async_generator(
    env: &mut crate::context::Context<'_>,
    _global_this: &Value,
    object_prototype: ObjectRef,
) {
    let realm = env.realm();
    let async_iterator_prototype = ObjectRef::with_prototype(
        HashMap::new(),
        Some(object_prototype.clone()),
        realm.atoms(),
    );
    let async_iterator_symbol = symbol::async_iterator_symbol(env);
    if let Some(async_iterator) = async_iterator_symbol.clone() {
        async_iterator_prototype.define_symbol_property(
            async_iterator,
            Property::non_enumerable(Value::function(Function::new_native_static(
                Some("[Symbol.asyncIterator]"),
                0,
                NativeFunction::AsyncGeneratorPrototypeAsyncIterator,
                false,
                realm,
            ))),
        );
    }
    if let Some(async_dispose) = symbol::async_dispose_symbol(env) {
        async_iterator_prototype.define_symbol_property(
            async_dispose,
            Property::non_enumerable(Value::function(Function::new_native_static(
                Some("[Symbol.asyncDispose]"),
                0,
                NativeFunction::AsyncIteratorPrototypeAsyncDispose,
                false,
                realm,
            ))),
        );
    }

    let async_generator_prototype = ObjectRef::with_prototype(
        HashMap::new(),
        Some(async_iterator_prototype.clone()),
        realm.atoms(),
    );
    let async_generator_function_prototype = ObjectRef::with_prototype_slot(
        HashMap::new(),
        function_intrinsic_prototype_slot(env).or(Some(crate::Prototype::Object(object_prototype))),
        realm.atoms(),
    );
    let async_generator_function = Function::new_native_constructor_with_prototype(
        "AsyncGeneratorFunction",
        1,
        NativeFunction::AsyncGeneratorFunction,
        Property::fixed_non_enumerable(Value::object(async_generator_function_prototype.clone())),
        realm,
    );
    let _ = async_generator_function
        .set_internal_prototype_slot(function_constructor_as_prototype_slot(env));

    let mut proto_entries = Vec::with_capacity(4);
    for (name, native) in [
        ("next", NativeFunction::AsyncGeneratorPrototypeNext),
        ("return", NativeFunction::AsyncGeneratorPrototypeReturn),
        ("throw", NativeFunction::AsyncGeneratorPrototypeThrow),
    ] {
        proto_entries.push((
            name,
            Property::non_enumerable(Value::function(Function::new_native_static(
                Some(name),
                1,
                native,
                false,
                realm,
            ))),
        ));
    }
    proto_entries.push((
        "constructor",
        Property::data(
            Value::object(async_generator_function_prototype.clone()),
            false,
            false,
            true,
        ),
    ));
    async_generator_prototype.define_builtin_properties(proto_entries);
    if let Some(async_iterator) = async_iterator_symbol {
        async_generator_prototype.define_symbol_property(
            async_iterator,
            Property::non_enumerable(Value::function(Function::new_native_static(
                Some("[Symbol.asyncIterator]"),
                0,
                NativeFunction::AsyncGeneratorPrototypeAsyncIterator,
                false,
                realm,
            ))),
        );
    }
    async_generator_prototype.set_to_string_tag("AsyncGenerator");
    symbol::define_well_known_to_string_tag(env, &async_generator_prototype, "AsyncGenerator");

    async_generator_function_prototype.set_to_string_tag("AsyncGeneratorFunction");
    symbol::define_well_known_to_string_tag(
        env,
        &async_generator_function_prototype,
        "AsyncGeneratorFunction",
    );
    async_generator_function_prototype.define_builtin_properties(vec![
        (
            "prototype",
            Property::data(
                Value::object(async_generator_prototype.clone()),
                false,
                false,
                true,
            ),
        ),
        (
            "constructor",
            Property::data(
                Value::function(async_generator_function),
                false,
                false,
                true,
            ),
        ),
    ]);

    realm.initialize_constructor_prototype(
        crate::context::ConstructorIntrinsic::AsyncGeneratorFunction,
        async_generator_function_prototype,
    );
    realm.initialize_realm_prototype(
        crate::context::RealmPrototypeIntrinsic::AsyncIterator,
        async_iterator_prototype,
    );
    realm.initialize_realm_prototype(
        crate::context::RealmPrototypeIntrinsic::AsyncGenerator,
        async_generator_prototype,
    );
}

/// Returns `%AsyncGeneratorFunction.prototype%` from the current realm.
pub(crate) fn async_generator_function_prototype(
    env: &crate::context::Context<'_>,
) -> Option<ObjectRef> {
    env.realm()
        .constructor_prototype(crate::context::ConstructorIntrinsic::AsyncGeneratorFunction)
}

/// Returns `%AsyncGeneratorPrototype%` from the current realm.
pub(crate) fn async_generator_prototype(env: &crate::context::Context<'_>) -> Option<ObjectRef> {
    env.realm()
        .realm_prototype(crate::context::RealmPrototypeIntrinsic::AsyncGenerator)
}

/// Builds the async generator object returned by calling an `async function*`:
/// an ordinary object whose [[Prototype]] is the function's own `prototype`
/// (when an object) or `%AsyncGeneratorPrototype%`, plus an empty request queue.
/// The parameter prologue runs synchronously here, so a binding error throws at
/// the call before the object exists; the object then carries the body-start
/// state for the first resume.
pub(crate) fn make_async_generator_object(
    function: &Function,
    start: SuspendedActivation,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let state = crate::bytecode::start_suspended_at_body(start, env.runtime)?;
    let prototype = async_generator_object_prototype_slot(function, env)?;
    let generator = ObjectRef::with_prototype_slot(HashMap::new(), prototype, env.realm().atoms());
    *generator.generator_state().borrow_mut() = Some(state);
    *generator.async_generator_state().borrow_mut() = Some(AsyncGeneratorInternal {
        queue: Vec::new(),
        draining: false,
    });
    Ok(Value::object(generator))
}

fn async_generator_object_prototype_slot(
    function: &Function,
    env: &mut crate::context::Context<'_>,
) -> Result<Option<crate::Prototype>, RuntimeError> {
    let proto_value = crate::property_value(Value::function(function.clone()), "prototype", env)?;
    if let Some(slot) = crate::property::prototype_value_to_slot(proto_value, env) {
        return Ok(Some(slot));
    }
    let fallback = function
        .creation_realm()
        .realm_prototype(crate::context::RealmPrototypeIntrinsic::AsyncGenerator)
        .or_else(|| async_generator_prototype(env));
    Ok(fallback.map(crate::Prototype::Object))
}

#[inline]
fn arg0(argument_values: &[Value]) -> Value {
    argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined())
}

/// Operation entries for `%AsyncGeneratorPrototype%`; each method enqueues a request
/// and returns a promise of the eventual iterator result.
pub(crate) fn async_generator_prototype_next(
    env: &mut crate::context::Context<'_>,
    info: crate::native::CallInfo<'_>,
    argument_values: &[Value],
) -> Result<Value, RuntimeError> {
    request_method(
        info.this_value,
        RequestKind::Next(arg0(argument_values)),
        env,
    )
}

pub(crate) fn async_generator_prototype_return(
    env: &mut crate::context::Context<'_>,
    info: crate::native::CallInfo<'_>,
    argument_values: &[Value],
) -> Result<Value, RuntimeError> {
    request_method(
        info.this_value,
        RequestKind::Return(arg0(argument_values)),
        env,
    )
}

pub(crate) fn async_generator_prototype_throw(
    env: &mut crate::context::Context<'_>,
    info: crate::native::CallInfo<'_>,
    argument_values: &[Value],
) -> Result<Value, RuntimeError> {
    request_method(
        info.this_value,
        RequestKind::Throw(arg0(argument_values)),
        env,
    )
}

pub(crate) fn async_generator_prototype_async_iterator(
    _env: &mut crate::context::Context<'_>,
    info: crate::native::CallInfo<'_>,
    _argument_values: &[Value],
) -> Result<Value, RuntimeError> {
    Ok(info.this_value.clone())
}

pub(crate) fn async_iterator_prototype_async_dispose(
    env: &mut crate::context::Context<'_>,
    info: crate::native::CallInfo<'_>,
    _argument_values: &[Value],
) -> Result<Value, RuntimeError> {
    promise::async_iterator_async_dispose(info.this_value.clone(), env)
}

pub(crate) fn async_dispose_return_undefined(
    _env: &mut crate::context::Context<'_>,
    _info: crate::native::CallInfo<'_>,
    _argument_values: &[Value],
) -> Result<Value, RuntimeError> {
    Ok(Value::undefined())
}

fn request_method(
    this_value: &Value,
    kind: RequestKind,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let capability = promise::new_pending_promise(env);
    let crate::ValueView::Object(generator) = this_value.view() else {
        let reason = not_an_async_generator_value(env);
        promise::reject_promise_capability(&capability, reason, env);
        return Ok(Value::object(capability));
    };
    if generator.async_generator_state().borrow().is_none() {
        let reason = not_an_async_generator_value(env);
        promise::reject_promise_capability(&capability, reason, env);
        return Ok(Value::object(capability));
    }

    enqueue(generator, kind, capability.clone(), env);
    Ok(Value::object(capability))
}

/// AsyncGeneratorEnqueue: appends a request and, unless the queue is already
/// being drained, starts draining.
fn enqueue(
    generator: &ObjectRef,
    kind: RequestKind,
    capability: ObjectRef,
    env: &mut crate::context::Context<'_>,
) {
    {
        let mut slot = generator.async_generator_state().borrow_mut();
        let Some(state) = slot.as_mut() else { return };
        state.queue.push(AsyncGeneratorRequest { kind, capability });
        if state.draining {
            return;
        }
        state.draining = true;
    }
    drain(generator, env);
}

/// Serves the front request: resumes the body once and dispatches on the
/// outcome. Each path either re-enters `drain` synchronously (when the request
/// settles without an await) or schedules a reaction that re-enters it later.
fn drain(generator: &ObjectRef, env: &mut crate::context::Context<'_>) {
    loop {
        // If the generator has completed, settle any queued requests directly.
        if matches!(
            generator.generator_state().borrow().as_ref(),
            Some(GeneratorState::Completed) | None
        ) {
            if !settle_completed_front(generator, env) {
                set_draining(generator, false);
                return;
            }
            continue;
        }
        let Some(resume) = front_resume(generator) else {
            set_draining(generator, false);
            return;
        };
        if matches!(resume, Resume::Return(_))
            && is_suspended_at_plain_yield(generator)
            && let Resume::Return(value) = resume
        {
            schedule_reaction_await(
                generator,
                value,
                NativeFunction::AsyncGeneratorReturnResumeFulfilled,
                NativeFunction::AsyncGeneratorReturnResumeRejected,
                env,
            );
            return;
        }
        if !handle_resume_outcome(generator, resume_generator(generator, resume, env), env) {
            return;
        }
    }
}

/// Processes a single generator resumption outcome. Returns `true` when the
/// front request settled synchronously and draining should continue; returns
/// `false` when execution suspended on a promise await reaction.
fn handle_resume_outcome(
    generator: &ObjectRef,
    outcome: Result<GeneratorOutcome, RuntimeError>,
    env: &mut crate::context::Context<'_>,
) -> bool {
    match outcome {
        Ok(GeneratorOutcome::Await(awaited)) => {
            schedule_reaction_await(
                generator,
                awaited,
                NativeFunction::AsyncGeneratorAwaitFulfilled,
                NativeFunction::AsyncGeneratorAwaitRejected,
                env,
            );
            false
        }
        Ok(GeneratorOutcome::Yield(value)) => {
            // `yield v` awaits `v` first (implicit), then suspends
            // delivering `{ value, done: false }`.
            schedule_reaction_await(
                generator,
                value,
                NativeFunction::AsyncGeneratorYieldFulfilled,
                NativeFunction::AsyncGeneratorYieldRejected,
                env,
            );
            false
        }
        Ok(GeneratorOutcome::YieldDelegate(result)) => {
            // `yield*` suspended on an inner result object; deliver it to
            // the consumer (its value/done already shaped by the inner
            // iterator). Awaiting the inner result happens inside the
            // delegation; surface the result object directly.
            resolve_front_with_result(generator, result, env);
            true
        }
        Ok(GeneratorOutcome::Return(value)) => {
            if front_is_return_request(generator) {
                schedule_return_await(generator, value, env);
                return false;
            }
            resolve_front(generator, value, true, env);
            true
        }
        Ok(GeneratorOutcome::ReturnAlreadyAwaited(value)) => {
            resolve_front(generator, value, true, env);
            true
        }
        Err(error) => {
            let reason = crate::error::runtime_error_to_value(error, env);
            reject_front(generator, reason, env);
            true
        }
    }
}

/// Resolves and dequeues every request that should observe a completed
/// generator: a queued `next`/`return` yields `{ value: undefined, done: true }`
/// (or `{ value, done: true }` for a `return(v)`), while a `throw` rejects.
/// Returns whether a request was served (so the caller keeps draining).
fn settle_completed_front(generator: &ObjectRef, env: &mut crate::context::Context<'_>) -> bool {
    let kind = {
        let slot = generator.async_generator_state().borrow();
        let Some(state) = slot.as_ref() else {
            return false;
        };
        let Some(request) = state.queue.first() else {
            return false;
        };
        request.kind.clone()
    };
    match kind {
        RequestKind::Next(_) => {
            if let Some(request) = dequeue_front(generator) {
                settle_resolve(&request.capability, Value::undefined(), true, env);
            }
        }
        RequestKind::Return(value) => {
            schedule_return_await(generator, value, env);
            return false;
        }
        RequestKind::Throw(value) => {
            if let Some(request) = dequeue_front(generator) {
                promise::reject_promise_capability(&request.capability, value, env);
            }
        }
    }
    true
}

/// The resume kind for the front request, leaving it on the queue (it is
/// dequeued only when it settles).
fn front_resume(generator: &ObjectRef) -> Option<Resume> {
    let slot = generator.async_generator_state().borrow();
    let state = slot.as_ref()?;
    let request = state.queue.first()?;
    Some(match &request.kind {
        RequestKind::Next(value) => Resume::Next(value.clone()),
        RequestKind::Return(value) => Resume::Return(value.clone()),
        RequestKind::Throw(value) => Resume::Throw(value.clone()),
    })
}

fn front_is_return_request(generator: &ObjectRef) -> bool {
    let slot = generator.async_generator_state().borrow();
    let Some(state) = slot.as_ref() else {
        return false;
    };
    state
        .queue
        .first()
        .is_some_and(|request| matches!(request.kind, RequestKind::Return(_)))
}

fn set_draining(generator: &ObjectRef, value: bool) {
    if let Some(state) = generator.async_generator_state().borrow_mut().as_mut() {
        state.draining = value;
    }
}

/// Resolves the front request with `{ value, done }`, dequeues it.
fn resolve_front(
    generator: &ObjectRef,
    value: Value,
    done: bool,
    env: &mut crate::context::Context<'_>,
) {
    if let Some(request) = dequeue_front(generator) {
        settle_resolve(&request.capability, value, done, env);
    }
}

/// Resolves the front request with an already-built iterator result object.
fn resolve_front_with_result(
    generator: &ObjectRef,
    result: Value,
    env: &mut crate::context::Context<'_>,
) {
    if let Some(request) = dequeue_front(generator) {
        promise::resolve_promise_capability(&request.capability, result, env);
    }
}

fn reject_front(generator: &ObjectRef, reason: Value, env: &mut crate::context::Context<'_>) {
    if let Some(request) = dequeue_front(generator) {
        promise::reject_promise_capability(&request.capability, reason, env);
    }
}

fn dequeue_front(generator: &ObjectRef) -> Option<AsyncGeneratorRequest> {
    let mut slot = generator.async_generator_state().borrow_mut();
    let state = slot.as_mut()?;
    if state.queue.is_empty() {
        None
    } else {
        Some(state.queue.remove(0))
    }
}

/// Settles a capability with an iterator result `{ value, done }`.
fn settle_resolve(
    capability: &ObjectRef,
    value: Value,
    done: bool,
    env: &mut crate::context::Context<'_>,
) {
    let result = iterator_result(value, done, env, env.realm().atoms());
    promise::resolve_promise_capability(capability, result, env);
}

/// Schedules an await reaction pair bound to `generator`.
fn schedule_reaction_await(
    generator: &ObjectRef,
    value: Value,
    on_fulfilled: NativeFunction,
    on_rejected: NativeFunction,
    env: &mut crate::context::Context<'_>,
) {
    let on_fulfilled = reaction(env.realm(), on_fulfilled, generator);
    let on_rejected = reaction(env.realm(), on_rejected, generator);
    promise::perform_await(value, on_fulfilled, on_rejected, env);
}

/// Schedules the `AsyncGeneratorResolve(..., done = true)` unwrapping step.
/// The front request remains queued until the fulfillment/rejection reaction
/// settles it, preserving request order while `return(value)` awaits `value`.
fn schedule_return_await(
    generator: &ObjectRef,
    value: Value,
    env: &mut crate::context::Context<'_>,
) {
    schedule_reaction_await(
        generator,
        value,
        NativeFunction::AsyncGeneratorReturnFulfilled,
        NativeFunction::AsyncGeneratorReturnRejected,
        env,
    );
}

/// Builds a reaction native carrying the async generator object.
fn reaction(
    realm: &crate::function::Realm,
    native: NativeFunction,
    generator: &ObjectRef,
) -> Value {
    let mut function = Function::new_native(None, 1, native, false, realm);
    function.set_native_captures(NativeCaptures::AsyncGenerator(generator.clone()));
    Value::function(function)
}

fn reaction_generator(callee: &Function) -> Result<ObjectRef, RuntimeError> {
    let NativeCaptures::AsyncGenerator(generator) = callee.native_captures() else {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: missing async generator reaction context".to_owned(),
        });
    };
    Ok(generator.clone())
}

fn finish_resume_reaction(
    callee: &Function,
    resume: Resume,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let generator = reaction_generator(callee)?;
    resume_body(&generator, resume, env);
    Ok(Value::undefined())
}

fn finish_settle_reaction(
    callee: &Function,
    value: Value,
    reject: bool,
    done: bool,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let generator = reaction_generator(callee)?;
    if reject {
        reject_front(&generator, value, env);
    } else {
        resolve_front(&generator, value, done, env);
    }
    set_draining(&generator, true);
    drain(&generator, env);
    Ok(Value::undefined())
}

pub(crate) fn async_generator_await_fulfilled(
    env: &mut crate::context::Context<'_>,
    info: crate::native::CallInfo<'_>,
    argument_values: &[Value],
) -> Result<Value, RuntimeError> {
    finish_resume_reaction(info.callee, Resume::Next(arg0(argument_values)), env)
}

pub(crate) fn async_generator_await_rejected(
    env: &mut crate::context::Context<'_>,
    info: crate::native::CallInfo<'_>,
    argument_values: &[Value],
) -> Result<Value, RuntimeError> {
    finish_resume_reaction(info.callee, Resume::Throw(arg0(argument_values)), env)
}

pub(crate) fn async_generator_yield_fulfilled(
    env: &mut crate::context::Context<'_>,
    info: crate::native::CallInfo<'_>,
    argument_values: &[Value],
) -> Result<Value, RuntimeError> {
    // The implicit yield await fulfilled: resolve the consumer with the
    // resolved value and continue draining the next request.
    finish_settle_reaction(info.callee, arg0(argument_values), false, false, env)
}

pub(crate) fn async_generator_yield_rejected(
    env: &mut crate::context::Context<'_>,
    info: crate::native::CallInfo<'_>,
    argument_values: &[Value],
) -> Result<Value, RuntimeError> {
    // The implicit yield await rejected: throw at the yield site.
    finish_resume_reaction(info.callee, Resume::Throw(arg0(argument_values)), env)
}

pub(crate) fn async_generator_return_resume_fulfilled(
    env: &mut crate::context::Context<'_>,
    info: crate::native::CallInfo<'_>,
    argument_values: &[Value],
) -> Result<Value, RuntimeError> {
    finish_resume_reaction(
        info.callee,
        Resume::ReturnAlreadyAwaited(arg0(argument_values)),
        env,
    )
}

pub(crate) fn async_generator_return_resume_rejected(
    env: &mut crate::context::Context<'_>,
    info: crate::native::CallInfo<'_>,
    argument_values: &[Value],
) -> Result<Value, RuntimeError> {
    finish_resume_reaction(info.callee, Resume::Throw(arg0(argument_values)), env)
}

pub(crate) fn async_generator_return_fulfilled(
    env: &mut crate::context::Context<'_>,
    info: crate::native::CallInfo<'_>,
    argument_values: &[Value],
) -> Result<Value, RuntimeError> {
    finish_settle_reaction(info.callee, arg0(argument_values), false, true, env)
}

pub(crate) fn async_generator_return_rejected(
    env: &mut crate::context::Context<'_>,
    info: crate::native::CallInfo<'_>,
    argument_values: &[Value],
) -> Result<Value, RuntimeError> {
    finish_settle_reaction(info.callee, arg0(argument_values), true, true, env)
}

pub(crate) fn async_from_sync_iterator_value_fulfilled(
    env: &mut crate::context::Context<'_>,
    info: crate::native::CallInfo<'_>,
    argument_values: &[Value],
) -> Result<Value, RuntimeError> {
    async_from_sync_value_fulfilled(info.callee, arg0(argument_values), env);
    Ok(Value::undefined())
}

pub(crate) fn async_from_sync_iterator_value_rejected(
    env: &mut crate::context::Context<'_>,
    info: crate::native::CallInfo<'_>,
    argument_values: &[Value],
) -> Result<Value, RuntimeError> {
    async_from_sync_value_rejected(info.callee, arg0(argument_values), env);
    Ok(Value::undefined())
}

pub(crate) fn async_from_sync_iterator_next(
    env: &mut crate::context::Context<'_>,
    info: crate::native::CallInfo<'_>,
    argument_values: &[Value],
) -> Result<Value, RuntimeError> {
    Ok(async_from_sync_method(
        info.callee,
        NativeFunction::AsyncFromSyncIteratorNext,
        argument_values,
        env,
    ))
}

pub(crate) fn async_from_sync_iterator_return(
    env: &mut crate::context::Context<'_>,
    info: crate::native::CallInfo<'_>,
    argument_values: &[Value],
) -> Result<Value, RuntimeError> {
    Ok(async_from_sync_method(
        info.callee,
        NativeFunction::AsyncFromSyncIteratorReturn,
        argument_values,
        env,
    ))
}

pub(crate) fn async_from_sync_iterator_throw(
    env: &mut crate::context::Context<'_>,
    info: crate::native::CallInfo<'_>,
    argument_values: &[Value],
) -> Result<Value, RuntimeError> {
    Ok(async_from_sync_method(
        info.callee,
        NativeFunction::AsyncFromSyncIteratorThrow,
        argument_values,
        env,
    ))
}

fn resume_body(generator: &ObjectRef, resume: Resume, env: &mut crate::context::Context<'_>) {
    // Mark draining so a reaction enqueued during the body run does not start a
    // second drain loop.
    set_draining(generator, true);
    if handle_resume_outcome(generator, resume_generator(generator, resume, env), env) {
        drain(generator, env);
    }
}

/// Wires a freshly created async generator function into the async-generator
/// intrinsic chain: its `[[Prototype]]` becomes
/// `%AsyncGeneratorFunction.prototype%` and its own `prototype` property's
/// `[[Prototype]]` becomes `%AsyncGeneratorPrototype%`.
pub(crate) fn wire_async_generator_function_intrinsics(
    function: &Function,
    env: &crate::context::Context<'_>,
) {
    if let Some(prototype) = async_generator_function_prototype(env) {
        let _ = function.set_internal_prototype_slot(Some(crate::Prototype::Object(prototype)));
    }
    if let Some(async_generator_prototype) = async_generator_prototype(env) {
        let prototype = ObjectRef::with_prototype(
            HashMap::new(),
            Some(async_generator_prototype),
            env.realm().atoms(),
        );
        function.define_property(
            "prototype".to_owned(),
            Property::data(Value::object(prototype), false, true, false),
        );
    }
}

fn iterator_result(
    value: Value,
    done: bool,
    env: &crate::context::Context<'_>,
    domain: &crate::property::atom::AtomDomain,
) -> Value {
    let object = ObjectRef::with_prototype(HashMap::new(), object_prototype(env), domain);
    object.define_property("value".to_owned(), Property::enumerable(value));
    object.define_property(
        "done".to_owned(),
        Property::enumerable(Value::boolean(done)),
    );
    Value::object(object)
}

fn not_an_async_generator_value(env: &mut crate::context::Context<'_>) -> Value {
    // A real TypeError object, not a bare string, so a rejection handler's
    // `e instanceof TypeError` check holds.
    crate::error::runtime_error_to_value(
        RuntimeError {
            thrown: None,
            message: "TypeError: method called on a non-async-generator object".to_owned(),
        },
        env,
    )
}

// ---------------------------------------------------------------------------
// for-await-of support: GetIterator(obj, async) and the async-from-sync wrapper.
// ---------------------------------------------------------------------------

/// GetIterator(obj, async): looks up `Symbol.asyncIterator`; if absent, gets the
/// sync iterator via `Symbol.iterator` and wraps it in a
/// CreateAsyncFromSyncIterator object. Returns the async iterator object.
pub(crate) fn get_async_iterator(
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    if matches!(
        value.view(),
        crate::ValueView::Undefined | crate::ValueView::Null
    ) {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: value is not async iterable".to_owned(),
        });
    }
    if let Some(async_iterator_symbol) = symbol::async_iterator_symbol(env) {
        let method = crate::property_value_key(
            value.clone(),
            &crate::PropertyKey::Symbol(async_iterator_symbol),
            env,
        )?;
        if crate::function::is_callable_value(&method) {
            let iterator = call_function(method, value, Vec::new(), env, false)?;
            if !iterator.is_object() {
                return Err(RuntimeError {
                    thrown: None,
                    message: "TypeError: async iterator method must return an object".to_owned(),
                });
            }
            return Ok(iterator);
        }
        if !matches!(
            method.view(),
            crate::ValueView::Undefined | crate::ValueView::Null
        ) {
            return Err(RuntimeError {
                thrown: None,
                message: "TypeError: Symbol.asyncIterator is not a function".to_owned(),
            });
        }
    }
    // No async iterator: get the sync iterator and wrap it.
    let sync_iterator = crate::bytecode::sync_iterator_for_value(value, env)?;
    create_async_from_sync_iterator(sync_iterator, env)
}

/// CreateAsyncFromSyncIterator: builds a wrapper object whose `next`/`return`/
/// `throw` forward to the sync iterator and await each result value.
pub(crate) fn create_async_from_sync_iterator(
    sync_iterator: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let next = property_value(sync_iterator.clone(), "next", env)?;
    let wrapper =
        ObjectRef::with_prototype(HashMap::new(), object_prototype(env), env.realm().atoms());
    for (name, native) in [
        ("next", NativeFunction::AsyncFromSyncIteratorNext),
        ("return", NativeFunction::AsyncFromSyncIteratorReturn),
        ("throw", NativeFunction::AsyncFromSyncIteratorThrow),
    ] {
        let mut method = Function::new_native(Some(name), 1, native, false, env.realm());
        method.set_native_captures(NativeCaptures::AsyncFromSync {
            iterator: sync_iterator.clone(),
            next: matches!(native, NativeFunction::AsyncFromSyncIteratorNext).then(|| next.clone()),
        });
        wrapper.define_non_enumerable(name.to_owned(), Value::function(method));
    }
    Ok(Value::object(wrapper))
}

/// Builds a `TypeError` value with the given message, suitable for rejecting a
/// promise capability (a real error object, not a bare string).
fn type_error_value(message: &str, env: &mut crate::context::Context<'_>) -> Value {
    crate::error::runtime_error_to_value(
        RuntimeError {
            thrown: None,
            message: format!("TypeError: {message}"),
        },
        env,
    )
}

/// `IteratorClose(syncIterator, NormalCompletion)` specialised to the
/// async-from-sync `throw`-without-throw path: calls the sync iterator's
/// `return` (if any) and discards its value. Returns `Some(reason)` carrying the
/// rejection value when the `return` lookup or call is abrupt, or when the
/// `return` result is not an object; `None` when the iterator closed cleanly.
fn close_sync_iterator(
    sync_iterator: &Value,
    env: &mut crate::context::Context<'_>,
) -> Option<Value> {
    let return_method = match property_value(sync_iterator.clone(), "return", env) {
        Ok(value) => value,
        Err(error) => return Some(crate::error::runtime_error_to_value(error, env)),
    };
    if matches!(
        return_method.view(),
        crate::ValueView::Undefined | crate::ValueView::Null
    ) {
        return None;
    }
    let result = match call_function(return_method, sync_iterator.clone(), Vec::new(), env, false) {
        Ok(value) => value,
        Err(error) => return Some(crate::error::runtime_error_to_value(error, env)),
    };
    if !matches!(
        result.view(),
        crate::ValueView::Object(_) | crate::ValueView::Array(_)
    ) {
        return Some(type_error_value(
            "iterator return result is not an object",
            env,
        ));
    }
    None
}

/// The `next`/`return`/`throw` of a CreateAsyncFromSyncIterator wrapper: invokes
/// the matching sync-iterator method, then awaits the result's `value` and
/// resolves a wrapper promise with `{ value: awaited, done }`. A `return`/`throw`
/// with no underlying method resolves/rejects directly per spec.
fn async_from_sync_method(
    function: &Function,
    native: NativeFunction,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Value {
    let capability = promise::new_pending_promise(env);
    if let Err(error) =
        async_from_sync_method_inner(function, native, argument_values, &capability, env)
    {
        let reason = crate::error::runtime_error_to_value(error, env);
        promise::reject_promise_capability(&capability, reason, env);
    }
    Value::object(capability)
}

fn async_from_sync_method_inner(
    function: &Function,
    native: NativeFunction,
    argument_values: &[Value],
    capability: &ObjectRef,
    env: &mut crate::context::Context<'_>,
) -> Result<(), RuntimeError> {
    let argument = arg0(argument_values);
    let NativeCaptures::AsyncFromSync {
        iterator: sync_iterator,
        next,
    } = function.native_captures()
    else {
        let reason = not_an_async_generator_value(env);
        promise::reject_promise_capability(capability, reason, env);
        return Ok(());
    };

    let sync_iterator = sync_iterator.clone();
    let method_name = match native {
        NativeFunction::AsyncFromSyncIteratorNext => "next",
        NativeFunction::AsyncFromSyncIteratorReturn => "return",
        NativeFunction::AsyncFromSyncIteratorThrow => "throw",
        _ => "next",
    };

    let method = if matches!(native, NativeFunction::AsyncFromSyncIteratorNext) {
        next.clone().unwrap_or(Value::undefined())
    } else {
        property_value(sync_iterator.clone(), method_name, env)?
    };

    if matches!(native, NativeFunction::AsyncFromSyncIteratorReturn) && method.is_nullish() {
        // No `return`: resolve with `{ value: argument, done: true }`.
        let result = iterator_result(argument, true, env, env.realm().atoms());
        promise::resolve_promise_capability(capability, result, env);
        return Ok(());
    }
    if matches!(native, NativeFunction::AsyncFromSyncIteratorThrow) && method.is_nullish() {
        // No `throw` method (GetMethod treats null as absent): close the sync
        // iterator, then reject with a TypeError. An abrupt close (a poisoned
        // `return` getter, or a `return` result that is not an object) rejects
        // with that completion instead (spec 27.1.6.2.3, step 7).
        let reason = close_sync_iterator(&sync_iterator, env).unwrap_or_else(|| {
            type_error_value("The iterator does not provide a throw method", env)
        });
        promise::reject_promise_capability(capability, reason, env);
        return Ok(());
    }

    // Keep the sync iterator for a possible AsyncIteratorClose on an abrupt
    // value-wrapping below; the call consumes its own clone.
    let sync_iterator_for_close = sync_iterator.clone();
    let result = call_function(method, sync_iterator, argument_values.to_vec(), env, false)?;
    if !matches!(
        result.view(),
        crate::ValueView::Object(_) | crate::ValueView::Array(_)
    ) {
        promise::reject_promise_capability(
            capability,
            type_error_value("iterator result is not an object", env),
            env,
        );
        return Ok(());
    }
    let done = is_truthy(&property_value(result.clone(), "done", env)?);
    let value = property_value(result, "value", env)?;

    // closeOnRejection is true for `next` and `throw` (not `return`): when the
    // value-wrapping is abrupt or the awaited value rejects, the sync iterator is
    // closed. `done` true never closes (the iterator already finished).
    let close_on_rejection = matches!(
        native,
        NativeFunction::AsyncFromSyncIteratorNext | NativeFunction::AsyncFromSyncIteratorThrow
    ) && !done;

    // AsyncFromSyncIteratorContinuation performs PromiseResolve before await.
    // If that throws, the wrapper promise is rejected immediately rather than
    // after an additional await-rejection job.
    let promise_constructor = env
        .realm()
        .intrinsic_constructor(crate::context::IntrinsicConstructor::Promise)
        .map(Value::function)
        .unwrap_or(Value::undefined());
    let value_wrapper = match promise::promise_resolve(&promise_constructor, value, env)
        .map(crate::Value::into_owned)
    {
        Ok(crate::ValueOwned::Object(promise)) => promise,
        Ok(_) => return Ok(()),
        Err(error) => {
            let reason = crate::error::runtime_error_to_value(error, env);
            // AsyncFromSyncIteratorContinuation step 6: an abrupt value-wrapping
            // with closeOnRejection closes the sync iterator. The original error
            // wins over the close outcome (IteratorClose with a throw).
            if close_on_rejection {
                let _ = close_sync_iterator(&sync_iterator_for_close, env);
            }
            promise::reject_promise_capability(capability, reason, env);
            return Ok(());
        }
    };

    // Await the value, then resolve the wrapper promise with `{ value, done }`.
    // The rejection reaction closes the sync iterator first when closeOnRejection.
    let on_fulfilled = value_await_reaction(
        env.realm(),
        NativeFunction::AsyncFromSyncIteratorValueFulfilled,
        capability,
        done,
        None,
    );
    let on_rejected = value_await_reaction(
        env.realm(),
        NativeFunction::AsyncFromSyncIteratorValueRejected,
        capability,
        done,
        close_on_rejection.then_some(&sync_iterator_for_close),
    );
    promise::perform_await_on_promise(value_wrapper, on_fulfilled, on_rejected, env);
    Ok(())
}

/// Builds an async-from-sync value-await reaction carrying the wrapper promise
/// and the recorded `done` flag. `close_sync` (the rejection reaction only)
/// carries the sync iterator to close when the awaited value rejects.
fn value_await_reaction(
    realm: &crate::function::Realm,
    native: NativeFunction,
    capability: &ObjectRef,
    done: bool,
    close_sync: Option<&Value>,
) -> Value {
    let mut function = Function::new_native(None, 1, native, false, realm);
    function.set_native_captures(NativeCaptures::AsyncFromSyncValue {
        capability: capability.clone(),
        done,
        close_iterator: close_sync.cloned(),
    });
    Value::function(function)
}

fn async_from_sync_value_rejected(
    function: &Function,
    reason: Value,
    env: &mut crate::context::Context<'_>,
) {
    let NativeCaptures::AsyncFromSyncValue {
        capability,
        close_iterator,
        ..
    } = function.native_captures()
    else {
        return;
    };
    let capability = capability.clone();
    // When the awaited value rejects under closeOnRejection, close the sync
    // iterator before rejecting; the original rejection reason is preserved.
    if let Some(sync_iterator) = close_iterator {
        let _ = close_sync_iterator(sync_iterator, env);
    }
    promise::reject_promise_capability(&capability, reason, env);
}

fn async_from_sync_value_fulfilled(
    function: &Function,
    value: Value,
    env: &mut crate::context::Context<'_>,
) {
    let NativeCaptures::AsyncFromSyncValue {
        capability, done, ..
    } = function.native_captures()
    else {
        return;
    };
    let capability = capability.clone();
    let done = *done;
    let result = iterator_result(value, done, env, env.realm().atoms());
    promise::resolve_promise_capability(&capability, result, env);
}

/// Wraps the captured-frame/Rc plumbing the caller path uses so it stays out of
/// `call.rs`. Mirrors the generator path but builds an async generator object.
pub(crate) fn call_async_generator_function(
    function: &Function,
    function_env: crate::context::ActivationContext,
    inputs: Option<crate::function::CallInputs<'_>>,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let bytecode = function
        .bytecode
        .clone()
        .expect("async generator has a bytecode body");
    make_async_generator_object(
        function,
        crate::bytecode::prepare_suspended_start(
            bytecode,
            function_env,
            function.upvalues.clone(),
            Vec::new(),
            inputs,
            env.runtime,
        ),
        env,
    )
}

impl AsyncGeneratorInternal {
    pub(crate) fn visit_gc_edges(&self, visitor: &mut crate::gc::GcVisitor<'_>) {
        for req in &self.queue {
            match &req.kind {
                RequestKind::Next(v) | RequestKind::Return(v) | RequestKind::Throw(v) => {
                    visitor.visit_value(v);
                }
            }
            visitor.visit_object(&req.capability);
        }
    }

    pub(crate) fn defer_children(&mut self, pending: &mut Vec<Value>) {
        for mut req in self.queue.drain(..) {
            match &mut req.kind {
                RequestKind::Next(v) | RequestKind::Return(v) | RequestKind::Throw(v) => {
                    crate::value::teardown::defer_if_last(v, pending);
                }
            }
            if req.capability.is_last_reference() {
                pending.push(Value::object(req.capability));
            }
        }
    }
}
