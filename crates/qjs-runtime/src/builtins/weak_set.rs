use std::collections::HashMap;

use crate::{
    Function, NativeFunction, ObjectRef, RuntimeError, Value,
    value::WeakTarget,
    weak_map::{
        WeakCollectionKind, construct_weak_collection, incompatible_weak_receiver,
        require_weak_target,
    },
};

#[derive(Default)]
pub(crate) struct WeakSetSlots {
    entries: HashMap<(u8, usize), WeakTarget>,
    sweep_at: usize,
}

impl WeakSetSlots {
    pub(crate) fn has(&mut self, value: &Value) -> bool {
        let Some(id) = WeakTarget::value_identity(value) else {
            return false;
        };
        if let Some(target) = self.entries.get(&id) {
            if target.matches_value(value) {
                return true;
            }
            self.entries.remove(&id);
        }
        false
    }

    pub(crate) fn add(&mut self, target: WeakTarget) {
        if self.entries.len() >= self.sweep_at.max(32) {
            self.sweep_dead();
        }
        self.entries.insert(target.identity(), target);
    }

    pub(crate) fn delete(&mut self, value: &Value) -> bool {
        let Some(id) = WeakTarget::value_identity(value) else {
            return false;
        };
        self.entries
            .remove(&id)
            .is_some_and(|target| target.matches_value(value))
    }

    pub(crate) fn sweep_dead(&mut self) {
        self.entries.retain(|_, target| target.is_alive());
        self.sweep_at = self.entries.len().saturating_mul(2).max(32);
    }

    pub(crate) fn clear(&mut self) {
        self.entries.clear();
        self.sweep_at = 0;
    }
}

const WEAK_SET_PROTOTYPE_METHODS: &[crate::builtins::install::BuiltinMethod] = &[
    crate::builtins::install::BuiltinMethod::new("add", 1, NativeFunction::WeakSetPrototypeAdd),
    crate::builtins::install::BuiltinMethod::new(
        "delete",
        1,
        NativeFunction::WeakSetPrototypeDelete,
    ),
    crate::builtins::install::BuiltinMethod::new("has", 1, NativeFunction::WeakSetPrototypeHas),
];

#[cold]
#[inline(never)]
pub(crate) fn install_weak_set(
    env: &mut crate::context::Context<'_>,
    global_this: &Value,
    object_prototype: ObjectRef,
) {
    crate::builtins::install::install_standard_constructor(
        env,
        global_this,
        object_prototype,
        "WeakSet",
        0,
        NativeFunction::WeakSet,
        crate::context::ConstructorIntrinsic::WeakSet,
        WEAK_SET_PROTOTYPE_METHODS,
    );
}

pub(crate) fn native_weak_set(
    function: &Function,
    argument_values: &[Value],
    is_construct: bool,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    construct_weak_collection(
        WeakCollectionKind::Set,
        function,
        argument_values,
        is_construct,
        env,
    )
}

pub(crate) fn native_weak_set_prototype_add(
    this_value: Value,
    argument_values: &[Value],
    env: &crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let object = weak_set_object(&this_value)?;
    let value = crate::conversion::arg(argument_values, 0);
    let target = require_weak_target(&value, WeakCollectionKind::Set, env)?;
    object
        .with_weak_set_mut(|slots| slots.add(target))
        .ok_or_else(|| incompatible_weak_receiver(WeakCollectionKind::Set))?;
    Ok(this_value)
}

pub(crate) fn native_weak_set_prototype_delete(
    this_value: Value,
    argument_values: &[Value],
) -> Result<Value, RuntimeError> {
    let object = weak_set_object(&this_value)?;
    let value = crate::conversion::arg(argument_values, 0);
    Ok(Value::boolean(
        object
            .with_weak_set_mut(|slots| slots.delete(&value))
            .unwrap_or(false),
    ))
}

pub(crate) fn native_weak_set_prototype_has(
    this_value: Value,
    argument_values: &[Value],
) -> Result<Value, RuntimeError> {
    let object = weak_set_object(&this_value)?;
    let value = crate::conversion::arg(argument_values, 0);
    Ok(Value::boolean(
        object
            .with_weak_set_mut(|slots| slots.has(&value))
            .unwrap_or(false),
    ))
}

fn weak_set_object(value: &Value) -> Result<ObjectRef, RuntimeError> {
    match value.view() {
        crate::ValueView::Object(object) if object.is_weak_set() => Ok(object.clone()),
        _ => Err(incompatible_weak_receiver(WeakCollectionKind::Set)),
    }
}
