use std::collections::HashMap;

use crate::{
    Function, NativeFunction, ObjectRef, Property, RuntimeError, Value,
    builtins::install::install_global_binding,
    call_function,
    conversion::arg,
    symbol,
    value::{FinalizationRegistryCell, ObjectWeakRef, WeakTarget, teardown},
};

#[cold]
#[inline(never)]
pub(crate) fn install_finalization_registry(
    env: &mut crate::context::Context<'_>,
    global_this: &Value,
    object_prototype: ObjectRef,
) {
    let realm = env.realm();
    let prototype =
        ObjectRef::with_prototype(HashMap::new(), Some(object_prototype), realm.atoms());
    prototype.set_to_string_tag("FinalizationRegistry");
    symbol::define_well_known_to_string_tag(env, &prototype, "FinalizationRegistry");
    let function = Function::new_native_constructor_with_prototype(
        "FinalizationRegistry",
        1,
        NativeFunction::FinalizationRegistry,
        Property::fixed_non_enumerable(Value::object(prototype.clone())),
        realm,
    );
    prototype.define_builtin_properties(vec![
        (
            "constructor",
            Property::non_enumerable(Value::function(function.clone())),
        ),
        (
            "register",
            Property::non_enumerable(Value::function(Function::new_native_static(
                Some("register"),
                2,
                NativeFunction::FinalizationRegistryPrototypeRegister,
                false,
                realm,
            ))),
        ),
        (
            "unregister",
            Property::non_enumerable(Value::function(Function::new_native_static(
                Some("unregister"),
                1,
                NativeFunction::FinalizationRegistryPrototypeUnregister,
                false,
                realm,
            ))),
        ),
    ]);
    realm.initialize_constructor_prototype(
        crate::context::ConstructorIntrinsic::FinalizationRegistry,
        prototype,
    );

    install_global_binding(
        env,
        global_this,
        "FinalizationRegistry",
        Value::function(function),
    );
}

pub(crate) fn native_finalization_registry(
    function: &Function,
    argument_values: &[Value],
    is_construct: bool,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    if !is_construct {
        return Err(RuntimeError::type_error(
            "Constructor FinalizationRegistry requires 'new'",
        ));
    }
    let cleanup_callback = arg(argument_values, 0);
    if !crate::function::is_callable_value(&cleanup_callback) {
        return Err(RuntimeError::type_error(
            "FinalizationRegistry cleanup callback must be callable",
        ));
    }
    let object = ObjectRef::with_prototype_slot(
        HashMap::new(),
        crate::native_construct_prototype_slot(function, env)?,
        env.realm().atoms(),
    );
    object.set_to_string_tag("FinalizationRegistry");
    object.init_finalization_registry(cleanup_callback);
    env.realm()
        .atoms()
        .gc()
        .register_finalization_registry(&object);
    Ok(Value::object(object))
}

pub(crate) fn native_finalization_registry_prototype_register(
    this_value: Value,
    argument_values: &[Value],
    env: &crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let object = finalization_registry_object(&this_value)?;
    let target = arg(argument_values, 0);
    if !can_be_held_weakly(&target, env) {
        return Err(RuntimeError::type_error(
            "FinalizationRegistry target cannot be held weakly",
        ));
    }

    let holdings = arg(argument_values, 1);
    if target.same_value(&holdings) {
        return Err(RuntimeError::type_error(
            "FinalizationRegistry holdings must differ from target",
        ));
    }

    let unregister_token = arg(argument_values, 2);
    let weak_token = if matches!(unregister_token.view(), crate::ValueView::Undefined) {
        None
    } else if can_be_held_weakly(&unregister_token, env) {
        WeakTarget::from_value(&unregister_token)
    } else {
        return Err(RuntimeError::type_error(
            "FinalizationRegistry unregister token cannot be held weakly",
        ));
    };

    let weak_target =
        WeakTarget::from_value(&target).expect("CanBeHeldWeakly guarantees WeakTarget");
    finalization_registry_register(&object, weak_target, holdings, weak_token)?;
    Ok(Value::undefined())
}

pub(crate) fn native_finalization_registry_prototype_unregister(
    this_value: Value,
    argument_values: &[Value],
    env: &crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let object = finalization_registry_object(&this_value)?;
    let unregister_token = arg(argument_values, 0);
    if !can_be_held_weakly(&unregister_token, env) {
        return Err(RuntimeError::type_error(
            "FinalizationRegistry unregister token cannot be held weakly",
        ));
    }
    Ok(Value::boolean(finalization_registry_unregister(
        &object,
        &unregister_token,
    )?))
}

/// ECMA-262 9.9.4.1 `CleanupFinalizationRegistry ( finalizationRegistry )`.
pub(crate) fn run_finalization_cleanup_job(
    registry: ObjectWeakRef,
    env: &mut crate::context::Context<'_>,
) -> Result<(), RuntimeError> {
    let Some(fr) = registry.upgrade() else {
        return Ok(());
    };
    fr.with_finalization_registry_mut(|slots| {
        slots.cleanup_queued = false;
    });
    loop {
        let next_cleanup = fr.with_finalization_registry_mut(|slots| {
            let pos = slots.cells.iter().position(|cell| cell.target.is_none())?;
            let cell = slots.cells.remove(pos);
            Some((slots.cleanup_callback.clone(), cell.holdings))
        });
        let Some((callback, holdings)) = next_cleanup.flatten() else {
            break;
        };
        let result = call_function(callback, Value::undefined(), vec![holdings], env, false);
        if let Err(err) = result {
            let needs_requeue = fr
                .with_finalization_registry_mut(|slots| {
                    if slots.cells.iter().any(|c| c.target.is_none()) && !slots.cleanup_queued {
                        slots.cleanup_queued = true;
                        true
                    } else {
                        false
                    }
                })
                .unwrap_or(false);
            if needs_requeue {
                env.runtime.group.push_promise_job(
                    crate::promise::PromiseJob::FinalizationCleanup {
                        registry: fr.downgrade(),
                    },
                );
            }
            return Err(err);
        }
    }
    Ok(())
}

fn finalization_registry_object(value: &Value) -> Result<ObjectRef, RuntimeError> {
    let crate::ValueView::Object(object) = value.view() else {
        return Err(incompatible_receiver());
    };
    if object.is_finalization_registry() {
        Ok(object.clone())
    } else {
        Err(incompatible_receiver())
    }
}

fn finalization_registry_register(
    object: &ObjectRef,
    target: WeakTarget,
    holdings: Value,
    unregister_token: Option<WeakTarget>,
) -> Result<(), RuntimeError> {
    object
        .with_finalization_registry_mut(|slots| {
            slots.cells.push(FinalizationRegistryCell {
                target: Some(target),
                holdings,
                unregister_token,
            });
        })
        .ok_or_else(|| RuntimeError::msg("FinalizationRegistry is missing internal state"))
}

fn finalization_registry_unregister(
    object: &ObjectRef,
    unregister_token: &Value,
) -> Result<bool, RuntimeError> {
    let mut pending = Vec::new();
    let removed = object
        .with_finalization_registry_mut(|slots| {
            let mut any_removed = false;
            slots.cells.retain_mut(|cell| {
                if cell
                    .unregister_token
                    .as_ref()
                    .is_some_and(|token| token.matches_value(unregister_token))
                {
                    teardown::defer_if_last(&mut cell.holdings, &mut pending);
                    any_removed = true;
                    false
                } else {
                    true
                }
            });
            any_removed
        })
        .ok_or_else(|| RuntimeError::msg("FinalizationRegistry is missing internal state"))?;
    if !pending.is_empty() {
        teardown::release(pending);
    }
    Ok(removed)
}

pub(crate) fn can_be_held_weakly(value: &Value, env: &crate::context::Context<'_>) -> bool {
    match value.view() {
        crate::ValueView::Object(object) if symbol::is_symbol_primitive(object) => {
            !symbol::is_registered_symbol(object, env)
        }
        crate::ValueView::Object(_)
        | crate::ValueView::Array(_)
        | crate::ValueView::Function(_)
        | crate::ValueView::Map(_)
        | crate::ValueView::Set(_)
        | crate::ValueView::Proxy(_) => true,
        crate::ValueView::Null
        | crate::ValueView::Undefined
        | crate::ValueView::String(_)
        | crate::ValueView::Number(_)
        | crate::ValueView::BigInt(_)
        | crate::ValueView::Boolean(_) => false,
    }
}

fn incompatible_receiver() -> RuntimeError {
    RuntimeError::type_error("incompatible FinalizationRegistry receiver")
}
