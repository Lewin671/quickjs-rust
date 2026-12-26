use std::collections::HashMap;

use crate::{
    Function, NativeFunction, ObjectRef, RuntimeError, Value,
    builtins::install::{BuiltinMethod, install_standard_constructor},
    value::WeakTarget,
};

const WEAK_REF_PROTOTYPE_METHODS: &[BuiltinMethod] = &[BuiltinMethod::new(
    "deref",
    0,
    NativeFunction::WeakRefPrototypeDeref,
)];

#[cold]
#[inline(never)]
pub(crate) fn install_weak_ref(
    env: &mut crate::context::Context<'_>,
    global_this: &Value,
    object_prototype: ObjectRef,
) {
    install_standard_constructor(
        env,
        global_this,
        object_prototype,
        "WeakRef",
        1,
        NativeFunction::WeakRef,
        crate::context::ConstructorIntrinsic::WeakRef,
        WEAK_REF_PROTOTYPE_METHODS,
    );
}

pub(crate) fn native_weak_ref(
    function: &Function,
    argument_values: &[Value],
    is_construct: bool,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    if !is_construct {
        return Err(RuntimeError::type_error(
            "Constructor WeakRef requires 'new'",
        ));
    }
    // CanBeHeldWeakly: an object, or a non-registered symbol (ES2023).
    let target = crate::conversion::arg(argument_values, 0);
    if !crate::finalization_registry::can_be_held_weakly(&target, env) {
        return Err(RuntimeError::type_error(
            "WeakRef target must be an object or an unregistered symbol",
        ));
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
    RuntimeError::type_error("WeakRef method called on incompatible receiver")
}
