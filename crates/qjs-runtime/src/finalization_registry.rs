use std::collections::HashMap;

use crate::{
    Function, NativeFunction, ObjectRef, Property, RuntimeError, Value, call_function, symbol,
    value::{FinalizationRegistryCell, ObjectWeakRef, WeakTarget, teardown},
};

pub(crate) fn install_finalization_registry(
    env: &mut crate::context::Context<'_>,
    global_this: &Value,
    object_prototype: ObjectRef,
) {
    let prototype =
        ObjectRef::with_prototype(HashMap::new(), Some(object_prototype), env.realm().atoms());
    prototype.set_to_string_tag("FinalizationRegistry");
    symbol::define_well_known_to_string_tag(env, &prototype, "FinalizationRegistry");
    let function = Function::new_native(
        Some("FinalizationRegistry"),
        1,
        NativeFunction::FinalizationRegistry,
        true,
        env.realm(),
    );
    prototype.define_non_enumerable("constructor".to_owned(), Value::function(function.clone()));
    define_finalization_registry_prototype_function(
        env.realm(),
        &prototype,
        "register",
        2,
        NativeFunction::FinalizationRegistryPrototypeRegister,
    );
    define_finalization_registry_prototype_function(
        env.realm(),
        &prototype,
        "unregister",
        1,
        NativeFunction::FinalizationRegistryPrototypeUnregister,
    );
    env.realm().initialize_constructor_prototype(
        crate::context::ConstructorIntrinsic::FinalizationRegistry,
        prototype.clone(),
    );
    function.define_property(
        "prototype".to_owned(),
        Property::fixed_non_enumerable(Value::object(prototype)),
    );

    let value = Value::function(function);
    env.insert_realm("FinalizationRegistry".to_owned(), value.clone());
    if let crate::ValueView::Object(global_object) = global_this.view() {
        global_object.define_non_enumerable("FinalizationRegistry".to_owned(), value);
    }
}

pub(crate) fn native_finalization_registry(
    function: &Function,
    argument_values: &[Value],
    is_construct: bool,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    if !is_construct {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: Constructor FinalizationRegistry requires 'new'".to_owned(),
        });
    }
    let cleanup_callback = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    let crate::ValueView::Function(cleanup_callback) = cleanup_callback.view() else {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: FinalizationRegistry cleanup callback must be callable".to_owned(),
        });
    };
    let object = ObjectRef::with_prototype_slot(
        HashMap::new(),
        crate::native_construct_prototype_slot(function, env)?,
        env.realm().atoms(),
    );
    object.set_to_string_tag("FinalizationRegistry");
    object.init_finalization_registry(cleanup_callback.clone());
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
    let target = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    if !can_be_held_weakly(&target, env) {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: FinalizationRegistry target cannot be held weakly".to_owned(),
        });
    }

    let holdings = argument_values
        .get(1)
        .cloned()
        .unwrap_or(Value::undefined());
    if target.same_value(&holdings) {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: FinalizationRegistry holdings must differ from target".to_owned(),
        });
    }

    let unregister_token = argument_values
        .get(2)
        .cloned()
        .unwrap_or(Value::undefined());
    let weak_token = if matches!(unregister_token.view(), crate::ValueView::Undefined) {
        None
    } else if can_be_held_weakly(&unregister_token, env) {
        WeakTarget::from_value(&unregister_token)
    } else {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: FinalizationRegistry unregister token cannot be held weakly"
                .to_owned(),
        });
    };

    let weak_target =
        WeakTarget::from_value(&target).expect("CanBeHeldWeakly guarantees WeakTarget");
    env.realm().atoms().gc().bump_debt();
    match target.view() {
        crate::ValueView::Object(obj) => obj.ensure_gc_registered(),
        crate::ValueView::Array(arr) => arr.ensure_gc_registered(),
        _ => {}
    }
    finalization_registry_register(&object, weak_target, holdings, weak_token)?;
    Ok(Value::undefined())
}

pub(crate) fn native_finalization_registry_prototype_unregister(
    this_value: Value,
    argument_values: &[Value],
    env: &crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let object = finalization_registry_object(&this_value)?;
    let unregister_token = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    if !can_be_held_weakly(&unregister_token, env) {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: FinalizationRegistry unregister token cannot be held weakly"
                .to_owned(),
        });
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
        let result = call_function(
            Value::function(callback),
            Value::undefined(),
            vec![holdings],
            env,
            false,
        );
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
        .ok_or_else(|| RuntimeError {
            thrown: None,
            message: "FinalizationRegistry is missing internal state".to_owned(),
        })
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
        .ok_or_else(|| RuntimeError {
            thrown: None,
            message: "FinalizationRegistry is missing internal state".to_owned(),
        })?;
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
    RuntimeError {
        thrown: None,
        message: "TypeError: incompatible FinalizationRegistry receiver".to_owned(),
    }
}

fn define_finalization_registry_prototype_function(
    realm: &crate::function::Realm,
    prototype: &ObjectRef,
    key: &str,
    length: usize,
    native: NativeFunction,
) {
    prototype.define_non_enumerable(
        key.to_owned(),
        Value::function(Function::new_native(
            Some(key),
            length,
            native,
            false,
            realm,
        )),
    );
}
