use crate::{
    ObjectRef, RuntimeError, Value, call_function,
    module::ImportErrorKind,
    value::{PromiseReaction, PromiseReactionTarget, PromiseState},
};

use super::{is_promise_object, resolve_promise, resolving_function_pair, settle_promise};

#[derive(Clone)]
pub(crate) enum PromiseJob {
    Reaction {
        reaction: PromiseReaction,
        argument: Value,
    },
    Thenable {
        capability: ObjectRef,
        thenable: Value,
        then: Value,
    },
    DynamicImport {
        resolve: Value,
        reject: Value,
        specifier: crate::JsString,
        module_type: Option<String>,
    },
    AsyncDisposeSettle {
        result_promise: ObjectRef,
        rejection: Option<Value>,
    },
    FinalizationCleanup {
        registry: crate::value::ObjectWeakRef,
    },
}

impl PromiseJob {
    pub(crate) fn defer_children(self, pending: &mut Vec<Value>) {
        use crate::value::teardown::{defer_if_last, defer_object_if_last};
        match self {
            Self::Reaction {
                mut reaction,
                mut argument,
            } => {
                defer_if_last(&mut reaction.handler, pending);
                match reaction.target {
                    PromiseReactionTarget::NativePromise(promise) => {
                        defer_object_if_last(promise, pending);
                    }
                    PromiseReactionTarget::Functions {
                        mut resolve,
                        mut reject,
                    } => {
                        defer_if_last(&mut resolve, pending);
                        defer_if_last(&mut reject, pending);
                    }
                }
                defer_if_last(&mut argument, pending);
            }
            Self::Thenable {
                capability,
                mut thenable,
                mut then,
            } => {
                defer_object_if_last(capability, pending);
                defer_if_last(&mut thenable, pending);
                defer_if_last(&mut then, pending);
            }
            Self::DynamicImport {
                mut resolve,
                mut reject,
                ..
            } => {
                defer_if_last(&mut resolve, pending);
                defer_if_last(&mut reject, pending);
            }
            Self::AsyncDisposeSettle {
                result_promise,
                mut rejection,
            } => {
                defer_object_if_last(result_promise, pending);
                if let Some(rejection) = &mut rejection {
                    defer_if_last(rejection, pending);
                }
            }
            Self::FinalizationCleanup { .. } => {}
        }
    }
}

pub(super) fn enqueue_promise_reaction_job(
    env: &mut crate::context::Context<'_>,
    reaction: PromiseReaction,
    argument: Value,
) {
    env.runtime
        .group
        .push_promise_job(PromiseJob::Reaction { reaction, argument });
}

pub(super) fn enqueue_promise_thenable_job(
    env: &mut crate::context::Context<'_>,
    promise: ObjectRef,
    thenable: Value,
    then: Value,
) {
    env.runtime.group.push_promise_job(PromiseJob::Thenable {
        capability: promise,
        thenable,
        then,
    });
}

/// Schedules a dynamic-`import()` load job. When drained it consults the
/// realm's module host to load/link/evaluate `specifier`, then settles the
/// capability through its `resolve`/`reject` functions — so any `.then` handler
/// attached to the import promise runs only after the current job, matching the
/// host-job ordering of `import()`.
pub(super) fn enqueue_dynamic_import_job(
    env: &mut crate::context::Context<'_>,
    resolve: Value,
    reject: Value,
    specifier: crate::JsString,
    module_type: Option<String>,
) {
    env.runtime
        .group
        .push_promise_job(PromiseJob::DynamicImport {
            resolve,
            reject,
            specifier,
            module_type,
        });
}

pub(crate) fn enqueue_async_dispose_settle_job(
    env: &mut crate::context::Context<'_>,
    result_promise: ObjectRef,
    rejection: Option<Value>,
) {
    env.runtime
        .group
        .push_promise_job(PromiseJob::AsyncDisposeSettle {
            result_promise,
            rejection,
        });
}

enum DrainMode {
    All,
    StopBeforeDynamicImport,
}

pub(crate) fn drain_promise_jobs(
    env: &mut crate::context::Context<'_>,
) -> Result<(), RuntimeError> {
    drain_promise_jobs_with_mode(env, DrainMode::All)
}

pub(crate) fn drain_promise_jobs_until_dynamic_import(
    env: &mut crate::context::Context<'_>,
) -> Result<(), RuntimeError> {
    drain_promise_jobs_with_mode(env, DrainMode::StopBeforeDynamicImport)
}

fn drain_promise_jobs_with_mode(
    env: &mut crate::context::Context<'_>,
    mode: DrainMode,
) -> Result<(), RuntimeError> {
    if env.runtime.stack_policy.js_frames() == 0 {
        env.runtime.group.clear_kept_objects();
    }
    loop {
        if env.runtime.stack_policy.is_interrupted() {
            return Err(RuntimeError::interrupted());
        }
        let pending = env.runtime.group.take_promise_jobs();
        if pending.is_empty() {
            // Only collect at the very end of a quiescent drain when a live
            // FinalizationRegistry exists that may enqueue cleanup callbacks.
            // Otherwise defer debt collection until the next quiescent host or
            // microtask entry so single-eval runtimes do not perform a futile
            // full-heap GC right before `RuntimeServices::drop` teardown.
            if matches!(mode, DrainMode::All)
                && env.runtime.stack_policy.js_frames() == 0
                && env.runtime.group.should_collect_for_debt()
                && env.runtime.group.has_live_finalization_registries()
            {
                env.runtime.group.collect_garbage_from_host();
                if env.runtime.group.has_promise_jobs() {
                    continue;
                }
            }
            return Ok(());
        }
        let mut iter = pending.into_iter();
        while let Some(job) = iter.next() {
            env.runtime.stack_policy.poll_interrupt()?;
            if matches!(mode, DrainMode::All)
                && env.runtime.stack_policy.js_frames() == 0
                && env.runtime.group.should_collect_for_debt()
            {
                env.runtime.group.collect_garbage_from_host();
            }
            let job_result = match job {
                PromiseJob::DynamicImport {
                    resolve,
                    reject,
                    specifier,
                    module_type,
                } => {
                    if matches!(mode, DrainMode::StopBeforeDynamicImport) {
                        let mut remaining = Vec::with_capacity(iter.len() + 1);
                        remaining.push(PromiseJob::DynamicImport {
                            resolve,
                            reject,
                            specifier,
                            module_type,
                        });
                        remaining.extend(iter);
                        env.runtime.group.prepend_promise_jobs(remaining);
                        return Ok(());
                    }
                    run_dynamic_import_job(resolve, reject, &specifier, module_type.as_deref(), env)
                }
                PromiseJob::AsyncDisposeSettle {
                    result_promise,
                    rejection,
                } => run_async_dispose_settle_job(result_promise, rejection, env),
                PromiseJob::Thenable {
                    capability,
                    thenable,
                    then,
                } => run_promise_thenable_job(capability, thenable, then, env),
                PromiseJob::Reaction { reaction, argument } => {
                    run_promise_reaction_job(reaction, argument, env)
                }
                PromiseJob::FinalizationCleanup { registry } => {
                    crate::finalization_registry::run_finalization_cleanup_job(registry, env)
                }
            };
            if env.runtime.stack_policy.js_frames() == 0 {
                env.runtime.group.clear_kept_objects();
            }
            job_result?;
        }
    }
}

/// Performs one dynamic-import load job: resolves the specifier through the
/// realm module host and settles the capability with the module namespace or a
/// load error. A missing host (script evaluated without module support) rejects
/// with a TypeError.
fn run_dynamic_import_job(
    resolve: Value,
    reject: Value,
    specifier: &crate::JsString,
    module_type: Option<&str>,
    env: &mut crate::context::Context<'_>,
) -> Result<(), RuntimeError> {
    let outcome = match env.module_host() {
        Some(host) => host.borrow_mut().import(specifier, module_type),
        None => {
            let reason = error_reason(
                "TypeError: dynamic import is not supported in this context",
                env,
            );
            call_function(reject, Value::undefined(), vec![reason], env, false)?;
            return Ok(());
        }
    };
    match outcome {
        Ok(namespace) => {
            call_function(resolve, Value::undefined(), vec![namespace], env, false)?;
        }
        Err(error) => {
            let reason = match (error.kind, error.thrown) {
                (ImportErrorKind::Runtime, Some(thrown)) => *thrown,
                (ImportErrorKind::Syntax, _) => {
                    error_reason(&format!("SyntaxError: {}", error.message), env)
                }
                (ImportErrorKind::Runtime, None) => error_reason(&error.message, env),
            };
            call_function(reject, Value::undefined(), vec![reason], env, false)?;
        }
    }
    Ok(())
}

fn run_async_dispose_settle_job(
    result_promise: ObjectRef,
    rejection: Option<Value>,
    env: &mut crate::context::Context<'_>,
) -> Result<(), RuntimeError> {
    if !is_promise_object(&result_promise) {
        return Ok(());
    }
    if let Some(rejection) = rejection {
        settle_promise(&result_promise, PromiseState::Rejected, rejection, env);
    } else {
        resolve_promise(&result_promise, Value::undefined(), env);
    }
    Ok(())
}

/// Builds a thrown value for a `"TypeError: ..."`-style import-failure message,
/// constructing the matching native error object.
fn error_reason(message: &str, env: &crate::context::Context<'_>) -> Value {
    crate::error::runtime_error_to_value(
        RuntimeError {
            thrown: None,
            message: message.to_owned(),
        },
        env,
    )
}

fn run_promise_reaction_job(
    reaction: PromiseReaction,
    argument: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<(), RuntimeError> {
    // The handler completion produces a value or a thrown reason that is fed to
    // the result capability's resolve/reject. Missing handler => identity (for
    // fulfill) or thrower (for reject), per HandleRejection/HandleFulfillment.
    let completion = match reaction.handler.into_owned() {
        crate::ValueOwned::Function(handler) => call_function(
            Value::function(handler),
            Value::undefined(),
            vec![argument],
            env,
            false,
        ),
        _ if reaction.fulfill => Ok(argument),
        _ => Err(RuntimeError {
            thrown: Some(Box::new(argument)),
            message: "Promise reaction rejected".to_owned(),
        }),
    };

    settle_reaction_capability(reaction.target, completion, env)
}

/// Settles the reaction job's result capability with a handler completion,
/// preferring the stored resolve/reject functions (generic / species path) and
/// falling back to direct settlement of a native promise capability.
fn settle_reaction_capability(
    target: PromiseReactionTarget,
    completion: Result<Value, RuntimeError>,
    env: &mut crate::context::Context<'_>,
) -> Result<(), RuntimeError> {
    match target {
        PromiseReactionTarget::Functions { resolve, reject } => match completion {
            Ok(value) => {
                call_function(resolve, Value::undefined(), vec![value], env, false)?;
            }
            Err(error) => {
                let reason = crate::error::runtime_error_to_value(error, env);
                call_function(reject, Value::undefined(), vec![reason], env, false)?;
            }
        },
        PromiseReactionTarget::NativePromise(capability) => {
            if !is_promise_object(&capability) {
                return Ok(());
            }
            match completion {
                Ok(value) => resolve_promise(&capability, value, env),
                Err(error) => settle_promise(
                    &capability,
                    PromiseState::Rejected,
                    crate::error::runtime_error_to_value(error, env),
                    env,
                ),
            }
        }
    }
    Ok(())
}

fn run_promise_thenable_job(
    capability: ObjectRef,
    thenable: Value,
    then: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<(), RuntimeError> {
    if !is_promise_object(&capability) {
        return Ok(());
    }
    // resolve/reject share one alreadyResolved guard (CreateResolvingFunctions).
    let (resolve, reject) =
        resolving_function_pair(env.realm(), Value::object(capability), env.realm().atoms());
    if let Err(error) = call_function(then, thenable, vec![resolve, reject.clone()], env, false) {
        // A throw from `then` rejects through the reject function so its
        // alreadyResolved guard suppresses the rejection if the thenable already
        // resolved the promise.
        let reason = crate::error::runtime_error_to_value(error, env);
        call_function(reject, Value::undefined(), vec![reason], env, false)?;
    }
    Ok(())
}
