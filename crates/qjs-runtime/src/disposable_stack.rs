use std::collections::HashMap;

use crate::{
    Function, NativeFunction, ObjectRef, Property, PropertyKey, RuntimeError, Value, call_function,
    property_value_key, symbol,
    value::{DisposableResource, DisposableResourceKind},
};

pub(crate) fn install_disposable_stack(
    env: &mut crate::context::Context<'_>,
    global_this: &Value,
    object_prototype: ObjectRef,
) {
    install_async_disposable_stack(env, global_this, object_prototype.clone());

    let prototype =
        ObjectRef::with_prototype(HashMap::new(), Some(object_prototype), env.realm().atoms());
    prototype.set_to_string_tag("DisposableStack");
    symbol::define_well_known_to_string_tag(env, &prototype, "DisposableStack");

    let function = Function::new_native(
        Some("DisposableStack"),
        0,
        NativeFunction::DisposableStack,
        true,
        env.realm(),
    );
    prototype.define_non_enumerable("constructor".to_owned(), Value::function(function.clone()));
    prototype.define_property(
        "disposed".to_owned(),
        Property::accessor(
            Some(Value::function(Function::new_native(
                Some("get disposed"),
                0,
                NativeFunction::DisposableStackPrototypeDisposed,
                false,
                env.realm(),
            ))),
            None,
            false,
            true,
        ),
    );

    define_prototype_method(
        env.realm(),
        &prototype,
        "adopt",
        2,
        NativeFunction::DisposableStackPrototypeAdopt,
    );
    define_prototype_method(
        env.realm(),
        &prototype,
        "defer",
        1,
        NativeFunction::DisposableStackPrototypeDefer,
    );
    let dispose = Function::new_native(
        Some("dispose"),
        0,
        NativeFunction::DisposableStackPrototypeDispose,
        false,
        env.realm(),
    );
    let dispose_value = Value::function(dispose);
    prototype.define_non_enumerable("dispose".to_owned(), dispose_value.clone());
    if let Some(dispose_symbol) = symbol::dispose_symbol(env) {
        prototype.define_symbol_property(dispose_symbol, Property::non_enumerable(dispose_value));
    }
    define_prototype_method(
        env.realm(),
        &prototype,
        "move",
        0,
        NativeFunction::DisposableStackPrototypeMove,
    );
    define_prototype_method(
        env.realm(),
        &prototype,
        "use",
        1,
        NativeFunction::DisposableStackPrototypeUse,
    );

    env.realm().initialize_constructor_prototype(
        crate::context::ConstructorIntrinsic::DisposableStack,
        prototype.clone(),
    );
    function.define_property(
        "prototype".to_owned(),
        Property::fixed_non_enumerable(Value::object(prototype)),
    );

    let value = Value::function(function);
    env.insert_realm("DisposableStack".to_owned(), value.clone());
    if let crate::ValueView::Object(global_object) = global_this.view() {
        global_object.define_non_enumerable("DisposableStack".to_owned(), value);
    }
}

fn install_async_disposable_stack(
    env: &mut crate::context::Context<'_>,
    global_this: &Value,
    object_prototype: ObjectRef,
) {
    let prototype =
        ObjectRef::with_prototype(HashMap::new(), Some(object_prototype), env.realm().atoms());
    prototype.set_to_string_tag("AsyncDisposableStack");
    symbol::define_well_known_to_string_tag(env, &prototype, "AsyncDisposableStack");

    let function = Function::new_native(
        Some("AsyncDisposableStack"),
        0,
        NativeFunction::AsyncDisposableStack,
        true,
        env.realm(),
    );
    prototype.define_non_enumerable("constructor".to_owned(), Value::function(function.clone()));
    prototype.define_property(
        "disposed".to_owned(),
        Property::accessor(
            Some(Value::function(Function::new_native(
                Some("get disposed"),
                0,
                NativeFunction::AsyncDisposableStackPrototypeDisposed,
                false,
                env.realm(),
            ))),
            None,
            false,
            true,
        ),
    );
    define_prototype_method(
        env.realm(),
        &prototype,
        "adopt",
        2,
        NativeFunction::AsyncDisposableStackPrototypeAdopt,
    );
    define_prototype_method(
        env.realm(),
        &prototype,
        "defer",
        1,
        NativeFunction::AsyncDisposableStackPrototypeDefer,
    );
    let dispose_async = Function::new_native(
        Some("disposeAsync"),
        0,
        NativeFunction::AsyncDisposableStackPrototypeDisposeAsync,
        false,
        env.realm(),
    );
    let dispose_async_value = Value::function(dispose_async);
    prototype.define_non_enumerable("disposeAsync".to_owned(), dispose_async_value.clone());
    if let Some(async_dispose_symbol) = symbol::async_dispose_symbol(env) {
        prototype.define_symbol_property(
            async_dispose_symbol,
            Property::non_enumerable(dispose_async_value),
        );
    }
    define_prototype_method(
        env.realm(),
        &prototype,
        "move",
        0,
        NativeFunction::AsyncDisposableStackPrototypeMove,
    );
    define_prototype_method(
        env.realm(),
        &prototype,
        "use",
        1,
        NativeFunction::AsyncDisposableStackPrototypeUse,
    );
    env.realm().initialize_constructor_prototype(
        crate::context::ConstructorIntrinsic::AsyncDisposableStack,
        prototype.clone(),
    );
    function.define_property(
        "prototype".to_owned(),
        Property::fixed_non_enumerable(Value::object(prototype)),
    );

    let value = Value::function(function);
    env.insert_realm("AsyncDisposableStack".to_owned(), value.clone());
    if let crate::ValueView::Object(global_object) = global_this.view() {
        global_object.define_non_enumerable("AsyncDisposableStack".to_owned(), value);
    }
}

pub(crate) fn native_async_disposable_stack(
    function: &Function,
    is_construct: bool,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    if !is_construct {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: Constructor AsyncDisposableStack requires 'new'".to_owned(),
        });
    }
    let object = ObjectRef::with_prototype_slot(
        HashMap::new(),
        crate::native_construct_prototype_slot(function, env)?,
        env.realm().atoms(),
    );
    object.set_to_string_tag("AsyncDisposableStack");
    object.init_disposable_stack(true, Vec::new());
    Ok(Value::object(object))
}

pub(crate) fn native_disposable_stack(
    function: &Function,
    is_construct: bool,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    if !is_construct {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: Constructor DisposableStack requires 'new'".to_owned(),
        });
    }
    let object = ObjectRef::with_prototype_slot(
        HashMap::new(),
        crate::native_construct_prototype_slot(function, env)?,
        env.realm().atoms(),
    );
    object.set_to_string_tag("DisposableStack");
    object.init_disposable_stack(false, Vec::new());
    Ok(Value::object(object))
}

pub(crate) fn native_async_disposable_stack_prototype_adopt(
    this_value: Value,
    argument_values: &[Value],
) -> Result<Value, RuntimeError> {
    let object = async_disposable_stack_object(&this_value)?;
    ensure_async_pending(&object)?;
    let value = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    let on_dispose = argument_values
        .get(1)
        .cloned()
        .unwrap_or(Value::undefined());
    if !is_callable(&on_dispose) {
        return Err(not_callable_error(
            "AsyncDisposableStack.prototype.adopt disposer",
        ));
    }
    push_resource(
        &object,
        true,
        DisposableResourceKind::Adopt,
        value.clone(),
        on_dispose,
    )?;
    Ok(value)
}

pub(crate) fn native_async_disposable_stack_prototype_defer(
    this_value: Value,
    argument_values: &[Value],
) -> Result<Value, RuntimeError> {
    let object = async_disposable_stack_object(&this_value)?;
    ensure_async_pending(&object)?;
    let on_dispose = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    if !is_callable(&on_dispose) {
        return Err(not_callable_error(
            "AsyncDisposableStack.prototype.defer disposer",
        ));
    }
    push_resource(
        &object,
        true,
        DisposableResourceKind::Defer,
        Value::undefined(),
        on_dispose,
    )?;
    Ok(Value::undefined())
}

pub(crate) fn native_async_disposable_stack_prototype_disposed(
    this_value: Value,
) -> Result<Value, RuntimeError> {
    let object = async_disposable_stack_object(&this_value)?;
    Ok(Value::boolean(is_async_disposed(&object)))
}

pub(crate) fn native_async_disposable_stack_prototype_dispose_async(
    this_value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let promise = crate::promise::new_pending_promise(env);
    let object = match async_disposable_stack_object(&this_value) {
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
    let object = async_disposable_stack_object(&this_value)?;
    ensure_async_pending(&object)?;
    let moved_resources = take_pending_resources(&object, true).unwrap_or_default();

    let prototype = env
        .realm()
        .constructor_prototype(crate::context::ConstructorIntrinsic::AsyncDisposableStack)
        .map(crate::Prototype::Object);
    let new_stack = ObjectRef::with_prototype_slot(HashMap::new(), prototype, env.realm().atoms());
    new_stack.set_to_string_tag("AsyncDisposableStack");
    new_stack.init_disposable_stack(true, moved_resources);
    Ok(Value::object(new_stack))
}

pub(crate) fn native_async_disposable_stack_prototype_use(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let object = async_disposable_stack_object(&this_value)?;
    ensure_async_pending(&object)?;
    let value = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    if matches!(
        value.view(),
        crate::ValueView::Null | crate::ValueView::Undefined
    ) {
        push_resource(
            &object,
            true,
            DisposableResourceKind::Use,
            value.clone(),
            Value::undefined(),
        )?;
        return Ok(value);
    }
    if !is_object_like(&value) {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: AsyncDisposableStack.prototype.use value must be an object"
                .to_owned(),
        });
    }

    let Some(async_dispose_symbol) = symbol::async_dispose_symbol(env) else {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: Symbol.asyncDispose is not available".to_owned(),
        });
    };
    let async_dispose_method = property_value_key(
        value.clone(),
        &PropertyKey::Symbol(async_dispose_symbol),
        env,
    )?;
    let dispose_method = if matches!(
        async_dispose_method.view(),
        crate::ValueView::Null | crate::ValueView::Undefined
    ) {
        let Some(dispose_symbol) = symbol::dispose_symbol(env) else {
            return Err(RuntimeError {
                thrown: None,
                message: "TypeError: Symbol.dispose is not available".to_owned(),
            });
        };
        property_value_key(value.clone(), &PropertyKey::Symbol(dispose_symbol), env)?
    } else {
        async_dispose_method
    };
    if matches!(
        dispose_method.view(),
        crate::ValueView::Null | crate::ValueView::Undefined
    ) {
        return Err(RuntimeError {
            thrown: None,
            message:
                "TypeError: async disposable value is missing Symbol.asyncDispose or Symbol.dispose"
                    .to_owned(),
        });
    }
    if !is_callable(&dispose_method) {
        return Err(not_callable_error("Symbol.asyncDispose or Symbol.dispose"));
    }
    push_resource(
        &object,
        true,
        DisposableResourceKind::Use,
        value.clone(),
        dispose_method,
    )?;
    Ok(value)
}

pub(crate) fn native_disposable_stack_prototype_adopt(
    this_value: Value,
    argument_values: &[Value],
) -> Result<Value, RuntimeError> {
    let object = disposable_stack_object(&this_value)?;
    ensure_pending(&object)?;
    let value = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    let on_dispose = argument_values
        .get(1)
        .cloned()
        .unwrap_or(Value::undefined());
    if !is_callable(&on_dispose) {
        return Err(not_callable_error(
            "DisposableStack.prototype.adopt disposer",
        ));
    }
    push_resource(
        &object,
        false,
        DisposableResourceKind::Adopt,
        value.clone(),
        on_dispose,
    )?;
    Ok(value)
}

pub(crate) fn native_disposable_stack_prototype_defer(
    this_value: Value,
    argument_values: &[Value],
) -> Result<Value, RuntimeError> {
    let object = disposable_stack_object(&this_value)?;
    ensure_pending(&object)?;
    let on_dispose = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    if !is_callable(&on_dispose) {
        return Err(not_callable_error(
            "DisposableStack.prototype.defer disposer",
        ));
    }
    push_resource(
        &object,
        false,
        DisposableResourceKind::Defer,
        Value::undefined(),
        on_dispose,
    )?;
    Ok(Value::undefined())
}

pub(crate) fn native_disposable_stack_prototype_disposed(
    this_value: Value,
) -> Result<Value, RuntimeError> {
    let object = disposable_stack_object(&this_value)?;
    Ok(Value::boolean(is_disposed(&object)))
}

pub(crate) fn native_disposable_stack_prototype_dispose(
    this_value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let object = disposable_stack_object(&this_value)?;
    let Some(mut resources) = take_pending_resources(&object, false) else {
        return Ok(Value::undefined());
    };
    let mut completion: Option<RuntimeError> = None;
    while let Some(resource) = resources.pop() {
        let error = dispose_resource(resource, env).err();
        if let Some(error) = error {
            completion = Some(match completion {
                Some(suppressed) => suppressed_error(error, suppressed, env)?,
                None => error,
            });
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
    let object = disposable_stack_object(&this_value)?;
    ensure_pending(&object)?;
    let moved_resources = take_pending_resources(&object, false).unwrap_or_default();

    let prototype = env
        .realm()
        .constructor_prototype(crate::context::ConstructorIntrinsic::DisposableStack)
        .map(crate::Prototype::Object);
    let new_stack = ObjectRef::with_prototype_slot(HashMap::new(), prototype, env.realm().atoms());
    new_stack.set_to_string_tag("DisposableStack");
    new_stack.init_disposable_stack(false, moved_resources);
    Ok(Value::object(new_stack))
}

pub(crate) fn native_disposable_stack_prototype_use(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let object = disposable_stack_object(&this_value)?;
    ensure_pending(&object)?;
    let value = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    if matches!(
        value.view(),
        crate::ValueView::Null | crate::ValueView::Undefined
    ) {
        return Ok(value);
    }
    if !is_object_like(&value) {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: DisposableStack.prototype.use value must be an object".to_owned(),
        });
    }
    let Some(dispose_symbol) = symbol::dispose_symbol(env) else {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: Symbol.dispose is not available".to_owned(),
        });
    };
    let dispose_method =
        property_value_key(value.clone(), &PropertyKey::Symbol(dispose_symbol), env)?;
    if matches!(
        dispose_method.view(),
        crate::ValueView::Null | crate::ValueView::Undefined
    ) {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: disposable value is missing Symbol.dispose".to_owned(),
        });
    }
    if !is_callable(&dispose_method) {
        return Err(not_callable_error("Symbol.dispose"));
    }
    push_resource(
        &object,
        false,
        DisposableResourceKind::Use,
        value.clone(),
        dispose_method,
    )?;
    Ok(value)
}

fn disposable_stack_object(value: &Value) -> Result<ObjectRef, RuntimeError> {
    let crate::ValueView::Object(object) = value.view() else {
        return Err(incompatible_receiver());
    };
    if object.with_disposable_stack(false, |_| ()).is_some() {
        Ok(object.clone())
    } else {
        Err(incompatible_receiver())
    }
}

fn async_disposable_stack_object(value: &Value) -> Result<ObjectRef, RuntimeError> {
    let crate::ValueView::Object(object) = value.view() else {
        return Err(incompatible_receiver());
    };
    if object.with_disposable_stack(true, |_| ()).is_some() {
        Ok(object.clone())
    } else {
        Err(incompatible_receiver())
    }
}

fn define_prototype_method(
    realm: &crate::function::Realm,
    prototype: &ObjectRef,
    name: &str,
    length: usize,
    native: NativeFunction,
) {
    prototype.define_non_enumerable(
        name.to_owned(),
        Value::function(Function::new_native(
            Some(name),
            length,
            native,
            false,
            realm,
        )),
    );
}

fn ensure_pending(object: &ObjectRef) -> Result<(), RuntimeError> {
    if is_disposed(object) {
        Err(RuntimeError {
            thrown: None,
            message: "ReferenceError: DisposableStack is already disposed".to_owned(),
        })
    } else {
        Ok(())
    }
}

fn ensure_async_pending(object: &ObjectRef) -> Result<(), RuntimeError> {
    if is_async_disposed(object) {
        Err(RuntimeError {
            thrown: None,
            message: "ReferenceError: AsyncDisposableStack is already disposed".to_owned(),
        })
    } else {
        Ok(())
    }
}

fn is_disposed(object: &ObjectRef) -> bool {
    object
        .with_disposable_stack(false, |slots| slots.disposed)
        .unwrap_or(false)
}

fn is_async_disposed(object: &ObjectRef) -> bool {
    object
        .with_disposable_stack(true, |slots| slots.disposed)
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
        match dispose_resource(resource, env) {
            Ok(value) => {
                if let Some(error) = async_dispose_rejection(value) {
                    completion = Some(match completion {
                        Some(suppressed) => suppressed_error(error, suppressed, env)?,
                        None => error,
                    });
                }
            }
            Err(error) => {
                completion = Some(match completion {
                    Some(suppressed) => suppressed_error(error, suppressed, env)?,
                    None => error,
                });
            }
        }
    }
    Ok(completion)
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
