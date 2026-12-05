use std::collections::HashMap;

use crate::{
    Function, NativeFunction, ObjectRef, Property, RuntimeError, Value, symbol, value::WeakTarget,
};

pub(crate) fn install_weak_ref(
    env: &mut crate::context::Context<'_>,
    global_this: &Value,
    object_prototype: ObjectRef,
) {
    let prototype =
        ObjectRef::with_prototype(HashMap::new(), Some(object_prototype), env.realm().atoms());
    prototype.set_to_string_tag("WeakRef");
    symbol::define_well_known_to_string_tag(env, &prototype, "WeakRef");
    let function = Function::new_native(
        Some("WeakRef"),
        1,
        NativeFunction::WeakRef,
        true,
        env.realm(),
    );
    prototype.define_non_enumerable("constructor".to_owned(), Value::function(function.clone()));
    prototype.define_non_enumerable(
        "deref".to_owned(),
        Value::function(Function::new_native(
            Some("deref"),
            0,
            NativeFunction::WeakRefPrototypeDeref,
            false,
            env.realm(),
        )),
    );
    env.realm().initialize_constructor_prototype(
        crate::context::ConstructorIntrinsic::WeakRef,
        prototype.clone(),
    );
    function.define_property(
        "prototype".to_owned(),
        Property::fixed_non_enumerable(Value::object(prototype)),
    );

    let value = Value::function(function);
    env.insert_realm("WeakRef".to_owned(), value.clone());
    if let crate::ValueView::Object(global_object) = global_this.view() {
        global_object.define_non_enumerable("WeakRef".to_owned(), value);
    }
}

pub(crate) fn native_weak_ref(
    function: &Function,
    argument_values: &[Value],
    is_construct: bool,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    if !is_construct {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: Constructor WeakRef requires 'new'".to_owned(),
        });
    }
    // CanBeHeldWeakly: an object, or a non-registered symbol (ES2023).
    let target = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    if !crate::finalization_registry::can_be_held_weakly(&target, env) {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: WeakRef target must be an object or an unregistered symbol"
                .to_owned(),
        });
    }
    let prototype_slot = crate::native_construct_prototype_slot(function, env)?;
    let object =
        ObjectRef::with_prototype_slot(HashMap::new(), prototype_slot, env.realm().atoms());
    object.set_to_string_tag("WeakRef");
    let weak_target =
        WeakTarget::from_value(&target).expect("CanBeHeldWeakly guarantees WeakTarget");
    env.runtime.group.keep_alive(target);
    object.set_weak_ref_target(weak_target);
    Ok(Value::object(object))
}

pub(crate) fn native_weak_ref_prototype_deref(
    this_value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let crate::ValueView::Object(object) = (this_value).view() else {
        return Err(incompatible_receiver());
    };
    let weak_target = object.weak_ref_target().ok_or_else(incompatible_receiver)?;
    if let Some(value) = weak_target.upgrade() {
        env.runtime.group.keep_alive(value.clone());
        Ok(value)
    } else {
        Ok(Value::undefined())
    }
}

fn incompatible_receiver() -> RuntimeError {
    RuntimeError {
        thrown: None,
        message: "TypeError: WeakRef method called on incompatible receiver".to_owned(),
    }
}
