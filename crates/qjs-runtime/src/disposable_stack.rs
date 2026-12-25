use std::collections::HashMap;

use crate::{
    Function, NativeFunction, ObjectRef, Property, PropertyKey, RuntimeError, Value,
    builtins::install::install_global_binding,
    call_function, property_value_key, symbol,
    value::{DisposableResource, DisposableResourceKind},
};

struct StackInstallSpec {
    name: &'static str,
    ctor_native: NativeFunction,
    intrinsic: crate::context::ConstructorIntrinsic,
    disposed_native: NativeFunction,
    adopt_native: NativeFunction,
    defer_native: NativeFunction,
    dispose_name: &'static str,
    dispose_native: NativeFunction,
    is_async: bool,
    move_native: NativeFunction,
    use_native: NativeFunction,
}

const ASYNC_DISPOSABLE_STACK_SPEC: StackInstallSpec = StackInstallSpec {
    name: "AsyncDisposableStack",
    ctor_native: NativeFunction::AsyncDisposableStack,
    intrinsic: crate::context::ConstructorIntrinsic::AsyncDisposableStack,
    disposed_native: NativeFunction::AsyncDisposableStackPrototypeDisposed,
    adopt_native: NativeFunction::AsyncDisposableStackPrototypeAdopt,
    defer_native: NativeFunction::AsyncDisposableStackPrototypeDefer,
    dispose_name: "disposeAsync",
    dispose_native: NativeFunction::AsyncDisposableStackPrototypeDisposeAsync,
    is_async: true,
    move_native: NativeFunction::AsyncDisposableStackPrototypeMove,
    use_native: NativeFunction::AsyncDisposableStackPrototypeUse,
};

const DISPOSABLE_STACK_SPEC: StackInstallSpec = StackInstallSpec {
    name: "DisposableStack",
    ctor_native: NativeFunction::DisposableStack,
    intrinsic: crate::context::ConstructorIntrinsic::DisposableStack,
    disposed_native: NativeFunction::DisposableStackPrototypeDisposed,
    adopt_native: NativeFunction::DisposableStackPrototypeAdopt,
    defer_native: NativeFunction::DisposableStackPrototypeDefer,
    dispose_name: "dispose",
    dispose_native: NativeFunction::DisposableStackPrototypeDispose,
    is_async: false,
    move_native: NativeFunction::DisposableStackPrototypeMove,
    use_native: NativeFunction::DisposableStackPrototypeUse,
};

#[cold]
#[inline(never)]
pub(crate) fn install_disposable_stack(
    env: &mut crate::context::Context<'_>,
    global_this: &Value,
    object_prototype: ObjectRef,
) {
    install_stack_intrinsic(
        env,
        global_this,
        object_prototype.clone(),
        &ASYNC_DISPOSABLE_STACK_SPEC,
    );
    install_stack_intrinsic(env, global_this, object_prototype, &DISPOSABLE_STACK_SPEC);
}

#[cold]
#[inline(never)]
fn install_stack_intrinsic(
    env: &mut crate::context::Context<'_>,
    global_this: &Value,
    object_prototype: ObjectRef,
    spec: &StackInstallSpec,
) {
    let realm = env.realm();
    let prototype =
        ObjectRef::with_prototype(HashMap::new(), Some(object_prototype), realm.atoms());
    prototype.set_to_string_tag(spec.name);
    symbol::define_well_known_to_string_tag(env, &prototype, spec.name);

    let function = Function::new_native_constructor_with_prototype(
        spec.name,
        0,
        spec.ctor_native,
        Property::fixed_non_enumerable(Value::object(prototype.clone())),
        realm,
    );
    let dispose_value = Value::function(Function::new_native_static(
        Some(spec.dispose_name),
        0,
        spec.dispose_native,
        false,
        realm,
    ));
    let mut proto_entries = Vec::with_capacity(7);
    proto_entries.push((
        "constructor",
        Property::non_enumerable(Value::function(function.clone())),
    ));
    proto_entries.push((
        "disposed",
        Property::accessor(
            Some(Value::function(Function::new_native_static(
                Some("get disposed"),
                0,
                spec.disposed_native,
                false,
                realm,
            ))),
            None,
            false,
            true,
        ),
    ));
    for (name, length, native) in [
        ("adopt", 2usize, spec.adopt_native),
        ("defer", 1, spec.defer_native),
    ] {
        proto_entries.push((
            name,
            Property::non_enumerable(Value::function(Function::new_native_static(
                Some(name),
                length,
                native,
                false,
                realm,
            ))),
        ));
    }
    proto_entries.push((
        spec.dispose_name,
        Property::non_enumerable(dispose_value.clone()),
    ));
    for (name, length, native) in [
        ("move", 0usize, spec.move_native),
        ("use", 1, spec.use_native),
    ] {
        proto_entries.push((
            name,
            Property::non_enumerable(Value::function(Function::new_native_static(
                Some(name),
                length,
                native,
                false,
                realm,
            ))),
        ));
    }
    prototype.define_builtin_properties(proto_entries);
    let dispose_symbol = if spec.is_async {
        symbol::async_dispose_symbol(env)
    } else {
        symbol::dispose_symbol(env)
    };
    if let Some(dispose_symbol) = dispose_symbol {
        prototype.define_symbol_property(dispose_symbol, Property::non_enumerable(dispose_value));
    }

    realm.initialize_constructor_prototype(spec.intrinsic, prototype);
    install_global_binding(env, global_this, spec.name, Value::function(function));
}

pub(crate) fn native_async_disposable_stack(
    function: &Function,
    is_construct: bool,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    construct_stack(true, function, is_construct, env)
}

pub(crate) fn native_disposable_stack(
    function: &Function,
    is_construct: bool,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    construct_stack(false, function, is_construct, env)
}

pub(crate) fn native_async_disposable_stack_prototype_adopt(
    this_value: Value,
    argument_values: &[Value],
) -> Result<Value, RuntimeError> {
    stack_adopt(true, this_value, argument_values)
}

pub(crate) fn native_async_disposable_stack_prototype_defer(
    this_value: Value,
    argument_values: &[Value],
) -> Result<Value, RuntimeError> {
    stack_defer(true, this_value, argument_values)
}

pub(crate) fn native_async_disposable_stack_prototype_disposed(
    this_value: Value,
) -> Result<Value, RuntimeError> {
    stack_disposed(true, this_value)
}

pub(crate) fn native_async_disposable_stack_prototype_dispose_async(
    this_value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let promise = crate::promise::new_pending_promise(env);
    let object = match stack_object(&this_value, true) {
        Ok(object) => object,
        Err(error) => {
            let reason = crate::error::runtime_error_to_value(error, env);
            crate::promise::reject_promise_capability(&promise, reason, env);
            return Ok(Value::object(promise));
        }
    };
    if let Some(resources) = take_pending_resources(&object, true) {
        if resources.is_empty() {
            crate::promise::resolve_promise_capability(&promise, Value::undefined(), env);
        } else {
            let rejection = dispose_async_resources(resources, env)?
                .map(|error| crate::error::runtime_error_to_value(error, env));
            crate::promise::enqueue_async_dispose_settle_job(env, promise.clone(), rejection);
        }
    } else {
        crate::promise::resolve_promise_capability(&promise, Value::undefined(), env);
    }
    Ok(Value::object(promise))
}

pub(crate) fn native_async_disposable_stack_prototype_move(
    this_value: Value,
    env: &crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    stack_move(true, this_value, env)
}

pub(crate) fn native_async_disposable_stack_prototype_use(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    stack_use(true, this_value, argument_values, env)
}

pub(crate) fn native_disposable_stack_prototype_adopt(
    this_value: Value,
    argument_values: &[Value],
) -> Result<Value, RuntimeError> {
    stack_adopt(false, this_value, argument_values)
}

pub(crate) fn native_disposable_stack_prototype_defer(
    this_value: Value,
    argument_values: &[Value],
) -> Result<Value, RuntimeError> {
    stack_defer(false, this_value, argument_values)
}

pub(crate) fn native_disposable_stack_prototype_disposed(
    this_value: Value,
) -> Result<Value, RuntimeError> {
    stack_disposed(false, this_value)
}

pub(crate) fn native_disposable_stack_prototype_dispose(
    this_value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let object = stack_object(&this_value, false)?;
    let Some(mut resources) = take_pending_resources(&object, false) else {
        return Ok(Value::undefined());
    };
    let mut completion: Option<RuntimeError> = None;
    while let Some(resource) = resources.pop() {
        if let Err(error) = dispose_resource(resource, env) {
            record_suppressed(&mut completion, error, env)?;
        }
    }
    if let Some(error) = completion {
        return Err(error);
    }
    Ok(Value::undefined())
}

pub(crate) fn native_disposable_stack_prototype_move(
    this_value: Value,
    env: &crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    stack_move(false, this_value, env)
}

pub(crate) fn native_disposable_stack_prototype_use(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    stack_use(false, this_value, argument_values, env)
}

fn stack_type_name(is_async: bool) -> &'static str {
    if is_async {
        "AsyncDisposableStack"
    } else {
        "DisposableStack"
    }
}

fn construct_stack(
    is_async: bool,
    function: &Function,
    is_construct: bool,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let name = stack_type_name(is_async);
    if !is_construct {
        return Err(RuntimeError {
            thrown: None,
            message: format!("TypeError: Constructor {name} requires 'new'"),
        });
    }
    let object = ObjectRef::with_prototype_slot(
        HashMap::new(),
        crate::native_construct_prototype_slot(function, env)?,
        env.realm().atoms(),
    );
    object.set_to_string_tag(name);
    object.init_disposable_stack(is_async, Vec::new());
    Ok(Value::object(object))
}

fn stack_adopt(
    is_async: bool,
    this_value: Value,
    argument_values: &[Value],
) -> Result<Value, RuntimeError> {
    let object = stack_object(&this_value, is_async)?;
    ensure_pending(&object, is_async)?;
    let value = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    let on_dispose = argument_values
        .get(1)
        .cloned()
        .unwrap_or(Value::undefined());
    if !is_callable(&on_dispose) {
        return Err(not_callable_error(if is_async {
            "AsyncDisposableStack.prototype.adopt disposer"
        } else {
            "DisposableStack.prototype.adopt disposer"
        }));
    }
    push_resource(
        &object,
        is_async,
        DisposableResourceKind::Adopt,
        value.clone(),
        on_dispose,
    )?;
    Ok(value)
}

fn stack_defer(
    is_async: bool,
    this_value: Value,
    argument_values: &[Value],
) -> Result<Value, RuntimeError> {
    let object = stack_object(&this_value, is_async)?;
    ensure_pending(&object, is_async)?;
    let on_dispose = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    if !is_callable(&on_dispose) {
        return Err(not_callable_error(if is_async {
            "AsyncDisposableStack.prototype.defer disposer"
        } else {
            "DisposableStack.prototype.defer disposer"
        }));
    }
    push_resource(
        &object,
        is_async,
        DisposableResourceKind::Defer,
        Value::undefined(),
        on_dispose,
    )?;
    Ok(Value::undefined())
}

fn stack_disposed(is_async: bool, this_value: Value) -> Result<Value, RuntimeError> {
    let object = stack_object(&this_value, is_async)?;
    Ok(Value::boolean(is_disposed(&object, is_async)))
}

fn stack_move(
    is_async: bool,
    this_value: Value,
    env: &crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let object = stack_object(&this_value, is_async)?;
    ensure_pending(&object, is_async)?;
    let moved_resources = take_pending_resources(&object, is_async).unwrap_or_default();

    let intrinsic = if is_async {
        crate::context::ConstructorIntrinsic::AsyncDisposableStack
    } else {
        crate::context::ConstructorIntrinsic::DisposableStack
    };
    let prototype = env
        .realm()
        .constructor_prototype(intrinsic)
        .map(crate::Prototype::Object);
    let new_stack = ObjectRef::with_prototype_slot(HashMap::new(), prototype, env.realm().atoms());
    new_stack.set_to_string_tag(stack_type_name(is_async));
    new_stack.init_disposable_stack(is_async, moved_resources);
    Ok(Value::object(new_stack))
}

fn stack_use(
    is_async: bool,
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let object = stack_object(&this_value, is_async)?;
    ensure_pending(&object, is_async)?;
    let value = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    if value.is_nullish() {
        if is_async {
            push_resource(
                &object,
                true,
                DisposableResourceKind::Use,
                value.clone(),
                Value::undefined(),
            )?;
        }
        return Ok(value);
    }
    if !is_object_like(&value) {
        return Err(RuntimeError {
            thrown: None,
            message: format!(
                "TypeError: {}.prototype.use value must be an object",
                stack_type_name(is_async)
            ),
        });
    }

    let dispose_method = lookup_dispose_method(&value, is_async, env)?;
    push_resource(
        &object,
        is_async,
        DisposableResourceKind::Use,
        value.clone(),
        dispose_method,
    )?;
    Ok(value)
}

fn lookup_dispose_method(
    value: &Value,
    is_async: bool,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let mut method = Value::undefined();
    if is_async {
        let Some(async_dispose_symbol) = symbol::async_dispose_symbol(env) else {
            return Err(RuntimeError {
                thrown: None,
                message: "TypeError: Symbol.asyncDispose is not available".to_owned(),
            });
        };
        method = property_value_key(
            value.clone(),
            &PropertyKey::Symbol(async_dispose_symbol),
            env,
        )?;
    }
    if method.is_nullish() {
        let Some(dispose_symbol) = symbol::dispose_symbol(env) else {
            return Err(RuntimeError {
                thrown: None,
                message: "TypeError: Symbol.dispose is not available".to_owned(),
            });
        };
        method = property_value_key(value.clone(), &PropertyKey::Symbol(dispose_symbol), env)?;
    }

    if method.is_nullish() {
        return Err(RuntimeError {
            thrown: None,
            message: if is_async {
                "TypeError: async disposable value is missing Symbol.asyncDispose or Symbol.dispose"
                    .to_owned()
            } else {
                "TypeError: disposable value is missing Symbol.dispose".to_owned()
            },
        });
    }
    if !is_callable(&method) {
        return Err(not_callable_error(if is_async {
            "Symbol.asyncDispose or Symbol.dispose"
        } else {
            "Symbol.dispose"
        }));
    }
    Ok(method)
}

fn stack_object(value: &Value, is_async: bool) -> Result<ObjectRef, RuntimeError> {
    match value.view() {
        crate::ValueView::Object(object)
            if object.with_disposable_stack(is_async, |_| ()).is_some() =>
        {
            Ok(object.clone())
        }
        _ => Err(incompatible_receiver()),
    }
}

fn ensure_pending(object: &ObjectRef, is_async: bool) -> Result<(), RuntimeError> {
    if is_disposed(object, is_async) {
        Err(RuntimeError {
            thrown: None,
            message: format!(
                "ReferenceError: {} is already disposed",
                stack_type_name(is_async)
            ),
        })
    } else {
        Ok(())
    }
}

fn is_disposed(object: &ObjectRef, is_async: bool) -> bool {
    object
        .with_disposable_stack(is_async, |slots| slots.disposed)
        .unwrap_or(false)
}

fn take_pending_resources(object: &ObjectRef, is_async: bool) -> Option<Vec<DisposableResource>> {
    object
        .with_disposable_stack_mut(is_async, |slots| {
            if slots.disposed {
                None
            } else {
                slots.disposed = true;
                Some(std::mem::take(&mut slots.resources))
            }
        })
        .flatten()
}

fn push_resource(
    object: &ObjectRef,
    is_async: bool,
    kind: DisposableResourceKind,
    value: Value,
    method: Value,
) -> Result<(), RuntimeError> {
    object
        .with_disposable_stack_mut(is_async, |slots| {
            slots.resources.push(DisposableResource {
                kind,
                value,
                method,
            });
        })
        .ok_or_else(incompatible_receiver)
}

fn dispose_resource(
    resource: DisposableResource,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    if matches!(resource.method.view(), crate::ValueView::Undefined) {
        return Ok(Value::undefined());
    }
    match resource.kind {
        DisposableResourceKind::Use => {
            call_function(resource.method, resource.value, Vec::new(), env, false)
        }
        DisposableResourceKind::Adopt => call_function(
            resource.method,
            Value::undefined(),
            vec![resource.value],
            env,
            false,
        ),
        DisposableResourceKind::Defer => {
            call_function(resource.method, Value::undefined(), Vec::new(), env, false)
        }
    }
}

fn dispose_async_resources(
    mut resources: Vec<DisposableResource>,
    env: &mut crate::context::Context<'_>,
) -> Result<Option<RuntimeError>, RuntimeError> {
    let mut completion: Option<RuntimeError> = None;
    while let Some(resource) = resources.pop() {
        let error = match dispose_resource(resource, env) {
            Ok(value) => async_dispose_rejection(value),
            Err(error) => Some(error),
        };
        if let Some(error) = error {
            record_suppressed(&mut completion, error, env)?;
        }
    }
    Ok(completion)
}

fn record_suppressed(
    completion: &mut Option<RuntimeError>,
    error: RuntimeError,
    env: &mut crate::context::Context<'_>,
) -> Result<(), RuntimeError> {
    *completion = Some(match completion.take() {
        Some(suppressed) => suppressed_error(error, suppressed, env)?,
        None => error,
    });
    Ok(())
}

fn async_dispose_rejection(value: Value) -> Option<RuntimeError> {
    let crate::ValueOwned::Object(promise) = value.into_owned() else {
        return None;
    };
    match crate::promise::settled_outcome(&promise) {
        Some(Err(reason)) => Some(RuntimeError {
            thrown: Some(Box::new(reason)),
            message: "throw statement executed".to_owned(),
        }),
        _ => None,
    }
}

fn suppressed_error(
    error: RuntimeError,
    suppressed: RuntimeError,
    env: &mut crate::context::Context<'_>,
) -> Result<RuntimeError, RuntimeError> {
    let error_value = crate::error::runtime_error_to_value(error, env);
    let suppressed_value = crate::error::runtime_error_to_value(suppressed, env);
    let thrown = crate::error::create_suppressed_error(error_value, suppressed_value, env)?;
    Ok(RuntimeError {
        thrown: Some(Box::new(thrown)),
        message: "throw statement executed: SuppressedError".to_owned(),
    })
}

fn is_callable(value: &Value) -> bool {
    match value.view() {
        crate::ValueView::Function(_) => true,
        crate::ValueView::Proxy(proxy) => crate::proxy::proxy_is_callable(proxy),
        _ => false,
    }
}

fn is_object_like(value: &Value) -> bool {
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

fn not_callable_error(label: &str) -> RuntimeError {
    RuntimeError {
        thrown: None,
        message: format!("TypeError: {label} must be callable"),
    }
}

fn incompatible_receiver() -> RuntimeError {
    RuntimeError {
        thrown: None,
        message: "TypeError: DisposableStack method called on incompatible receiver".to_owned(),
    }
}
