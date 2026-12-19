//! `using` disposal for the bytecode VM (Explicit Resource Management).
//!
//! A block containing `using` declarations is compiled with an implicit
//! try/finally: `EnterDisposableScope` opens a scope, each `using`/`await using`
//! initializer is registered, and the finally disposes the resources LIFO on
//! every completion path. A sync scope runs `DisposeScope` once; an `await
//! using` scope loops over `DisposeAsyncStep`, awaiting each async dispose
//! before the next resource is touched (DisposeResources). A dispose failure
//! that overrides a pending throw is chained with `SuppressedError`.

use crate::{
    PropertyKey, RuntimeError, Value, call_function, error::create_suppressed_error,
    error::runtime_error_to_value, property_value_key, symbol,
};

use super::{
    reg_code::{RegInst, RegOp},
    vm::Vm,
    vm_try::PendingAbrupt,
};

/// A resource registered by a `using` declaration: the value and disposal
/// method resolved once at registration time.
pub(super) struct DisposeResource {
    pub(super) value: Value,
    pub(super) method: Value,
    hint: DisposeHint,
    /// An `await using` resource without `Symbol.asyncDispose` disposes
    /// through its `Symbol.dispose`, wrapped so the call's result is ignored
    /// and a throw surfaces only after the await (GetDisposeMethod).
    sync_fallback: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum DisposeHint {
    Sync,
    Async,
}

/// One open `using` scope: its resources in registration order, plus the
/// DisposeResources await bookkeeping an `await using` scope carries across
/// the suspensions of its disposal loop.
#[derive(Default)]
pub(super) struct DisposableScope {
    resources: Vec<DisposeResource>,
    /// A `null`/`undefined` `await using` was skipped; disposal still owes
    /// one await unless another resource already awaited.
    needs_await: bool,
    has_awaited: bool,
    /// A sync-fallback dispose threw; the error is chained once the await
    /// that the wrapper's rejected promise implies has resumed.
    deferred_error: Option<Value>,
}

impl DisposableScope {
    pub(super) fn visit_gc_edges(&self, visitor: &mut crate::gc::GcVisitor<'_>) {
        for resource in &self.resources {
            visitor.visit_value(&resource.value);
            visitor.visit_value(&resource.method);
        }
        if let Some(error) = &self.deferred_error {
            visitor.visit_value(error);
        }
    }

    pub(super) fn defer_children(&mut self, pending: &mut Vec<Value>) {
        for mut resource in self.resources.drain(..) {
            crate::value::teardown::defer_if_last(&mut resource.value, pending);
            crate::value::teardown::defer_if_last(&mut resource.method, pending);
        }
        if let Some(mut error) = self.deferred_error.take() {
            crate::value::teardown::defer_if_last(&mut error, pending);
        }
    }
}

impl Vm<'_, '_> {
    /// Dispatches the `using` disposal ops, routing register/dispose failures
    /// through the throw machinery so a `try` can catch them.
    pub(super) fn run_disposal_op(&mut self, inst: RegInst) -> Result<(), RuntimeError> {
        match inst.op {
            RegOp::EnterDisposableScope => {
                self.cold_mut()
                    .disposable_scopes
                    .push(DisposableScope::default());
                Ok(())
            }
            RegOp::RegisterDisposable => {
                let result = self.register_disposable(inst.a, DisposeHint::Sync);
                self.handle_runtime_result(result).map(|_| ())
            }
            RegOp::RegisterAsyncDisposable => {
                let result = self.register_disposable(inst.a, DisposeHint::Async);
                self.handle_runtime_result(result).map(|_| ())
            }
            RegOp::DisposeScope => {
                let result = self.dispose_scope();
                self.handle_runtime_result(result).map(|_| ())
            }
            RegOp::DisposeAsyncStep => {
                let result = self.dispose_async_step();
                if let Some(step) = self.handle_runtime_result(result)? {
                    match step {
                        Some(awaited) => {
                            self.write_reg(inst.a, awaited);
                            self.write_reg(inst.a + 1, Value::boolean(true));
                        }
                        None => {
                            self.write_reg(inst.a, Value::undefined());
                            self.write_reg(inst.a + 1, Value::boolean(false));
                        }
                    }
                }
                Ok(())
            }
            RegOp::DisposeAsyncRejected => {
                let error = self.take_reg(inst.a);
                let result = self.chain_dispose_error(error);
                self.handle_runtime_result(result).map(|_| ())
            }
            _ => Ok(()),
        }
    }

    fn register_disposable(&mut self, reg: u16, hint: DisposeHint) -> Result<(), RuntimeError> {
        let value = self.peek_reg(reg).clone();
        if value.is_nullish() {
            if hint == DisposeHint::Async {
                self.cold_mut()
                    .disposable_scopes
                    .last_mut()
                    .expect("a disposable scope is open while registering")
                    .resources
                    .push(DisposeResource {
                        value,
                        method: Value::undefined(),
                        hint,
                        sync_fallback: false,
                    });
            }
            return Ok(());
        }
        if !is_disposable_object(&value) {
            return Err(RuntimeError {
                thrown: None,
                message: "TypeError: `using` value is not an object".to_owned(),
            });
        }
        let (method, sync_fallback) =
            self.with_context(|env| resolve_dispose_method(value.clone(), hint, env))?;
        if method.is_nullish() {
            return Err(RuntimeError {
                thrown: None,
                message: missing_dispose_message(hint).to_owned(),
            });
        }
        if !is_callable(&method) {
            return Err(RuntimeError {
                thrown: None,
                message: not_callable_message(hint).to_owned(),
            });
        }
        self.cold_mut()
            .disposable_scopes
            .last_mut()
            .expect("a disposable scope is open while registering")
            .resources
            .push(DisposeResource {
                value,
                method,
                hint,
                sync_fallback,
            });
        Ok(())
    }

    /// Disposes a sync scope's resources LIFO without suspending.
    fn dispose_scope(&mut self) -> Result<(), RuntimeError> {
        let resources = self
            .cold_opt_mut()
            .and_then(|cold| cold.disposable_scopes.pop())
            .unwrap_or_default()
            .resources;
        // The current finalizer owns the block's throw; disposal can suppress it.
        let mut pending = self
            .cold_mut()
            .finally_stack
            .last_mut()
            .and_then(|frame| {
                frame
                    .completion
                    .take_if(|completion| matches!(completion, PendingAbrupt::Throw(_)))
            })
            .and_then(|completion| match completion {
                PendingAbrupt::Throw(value) => Some(value),
                _ => None,
            });
        for resource in resources.into_iter().rev() {
            debug_assert!(resource.hint == DisposeHint::Sync);
            let result = self.with_context(|env| {
                call_function(resource.method, resource.value, Vec::new(), env, false)
            });
            if let Err(error) = result {
                pending = Some(self.suppress_dispose_error(error, pending.take())?);
            }
        }
        if let Some(error) = pending {
            self.cold_mut()
                .finally_stack
                .last_mut()
                .expect("disposal runs inside a finalizer")
                .completion = Some(PendingAbrupt::Throw(error));
        }
        Ok(())
    }

    fn dispose_async_step(&mut self) -> Result<Option<Value>, RuntimeError> {
        loop {
            let scope = self.current_disposable_scope();
            if let Some(error) = scope.deferred_error.take() {
                self.chain_dispose_error(error)?;
                continue;
            }
            let Some(resource) = scope.resources.last() else {
                if scope.needs_await && !scope.has_awaited {
                    scope.needs_await = false;
                    return Ok(Some(Value::undefined()));
                }
                self.cold_mut().disposable_scopes.pop();
                return Ok(None);
            };
            if resource.hint == DisposeHint::Sync && scope.needs_await && !scope.has_awaited {
                scope.needs_await = false;
                return Ok(Some(Value::undefined()));
            }
            let resource = scope.resources.pop().expect("checked above");
            if resource.method.is_undefined() {
                scope.needs_await = true;
                continue;
            }
            let result = self.with_context(|env| {
                call_function(resource.method, resource.value, Vec::new(), env, false)
            });
            match result {
                Ok(_) if resource.hint == DisposeHint::Sync => {}
                Ok(value) => {
                    self.current_disposable_scope().has_awaited = true;
                    let awaited = if resource.sync_fallback {
                        Value::undefined()
                    } else {
                        value
                    };
                    return Ok(Some(awaited));
                }
                Err(error) if resource.sync_fallback => {
                    let env = self.context();
                    let error = runtime_error_to_value(error, &env);
                    let scope = self.current_disposable_scope();
                    scope.has_awaited = true;
                    scope.deferred_error = Some(error);
                    return Ok(Some(Value::undefined()));
                }
                Err(error) => {
                    let env = self.context();
                    let error = runtime_error_to_value(error, &env);
                    self.chain_dispose_error(error)?;
                }
            }
        }
    }

    fn current_disposable_scope(&mut self) -> &mut DisposableScope {
        self.cold_mut()
            .disposable_scopes
            .last_mut()
            .expect("an `await using` scope is open while it is disposed")
    }

    fn chain_dispose_error(&mut self, error: Value) -> Result<(), RuntimeError> {
        let previous = self
            .cold_mut()
            .finally_stack
            .last_mut()
            .expect("disposal runs inside a finalizer")
            .completion
            .take();
        let error = match previous {
            Some(PendingAbrupt::Throw(previous)) => {
                self.with_context(|env| create_suppressed_error(error, previous, env))?
            }
            _ => error,
        };
        self.cold_mut()
            .finally_stack
            .last_mut()
            .expect("disposal runs inside a finalizer")
            .completion = Some(PendingAbrupt::Throw(error));
        Ok(())
    }

    fn suppress_dispose_error(
        &mut self,
        error: RuntimeError,
        pending: Option<Value>,
    ) -> Result<Value, RuntimeError> {
        let env = self.context();
        let thrown = runtime_error_to_value(error, &env);
        match pending {
            None => Ok(thrown),
            Some(previous) => {
                let suppressed =
                    self.with_context(|env| create_suppressed_error(thrown, previous, env))?;
                Ok(suppressed)
            }
        }
    }
}

fn resolve_dispose_method(
    value: Value,
    hint: DisposeHint,
    env: &mut crate::context::Context<'_>,
) -> Result<(Value, bool), RuntimeError> {
    if hint == DisposeHint::Async {
        let Some(async_dispose_symbol) = symbol::async_dispose_symbol(env) else {
            return Err(RuntimeError {
                thrown: None,
                message: "TypeError: Symbol.asyncDispose is not available".to_owned(),
            });
        };
        let method = property_value_key(
            value.clone(),
            &PropertyKey::Symbol(async_dispose_symbol),
            env,
        )?;
        if !method.is_nullish() {
            return Ok((method, false));
        }
    }
    let Some(dispose_symbol) = symbol::dispose_symbol(env) else {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: Symbol.dispose is not available".to_owned(),
        });
    };
    let method = property_value_key(value, &PropertyKey::Symbol(dispose_symbol), env)?;
    Ok((method, hint == DisposeHint::Async))
}

fn missing_dispose_message(hint: DisposeHint) -> &'static str {
    match hint {
        DisposeHint::Sync => "TypeError: `using` value is missing Symbol.dispose",
        DisposeHint::Async => {
            "TypeError: `await using` value is missing Symbol.asyncDispose or Symbol.dispose"
        }
    }
}

fn not_callable_message(hint: DisposeHint) -> &'static str {
    match hint {
        DisposeHint::Sync => "TypeError: Symbol.dispose is not callable",
        DisposeHint::Async => "TypeError: Symbol.asyncDispose or Symbol.dispose is not callable",
    }
}

fn is_disposable_object(value: &Value) -> bool {
    matches!(
        value.view(),
        crate::ValueView::Object(_)
            | crate::ValueView::Array(_)
            | crate::ValueView::Function(_)
            | crate::ValueView::Map(_)
            | crate::ValueView::Set(_)
            | crate::ValueView::Proxy(_)
    )
}

fn is_callable(value: &Value) -> bool {
    match value.view() {
        crate::ValueView::Function(_) => true,
        crate::ValueView::Proxy(proxy) => crate::proxy::proxy_is_callable(proxy),
        _ => false,
    }
}
