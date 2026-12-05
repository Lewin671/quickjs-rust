use std::collections::HashMap;

use crate::{
    Function, NativeFunction, ObjectRef, RuntimeError, Value,
    array::for_each_iterable_value_with_env, call_function, property_value, symbol,
    value::WeakTarget,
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

pub(crate) fn install_weak_set(
    env: &mut crate::context::Context<'_>,
    global_this: &Value,
    object_prototype: ObjectRef,
) {
    let weak_set_prototype =
        ObjectRef::with_prototype(HashMap::new(), Some(object_prototype), env.realm().atoms());
    weak_set_prototype.set_to_string_tag("WeakSet");
    symbol::define_well_known_to_string_tag(env, &weak_set_prototype, "WeakSet");
    let weak_set_function = Function::new_native(
        Some("WeakSet"),
        0,
        NativeFunction::WeakSet,
        true,
        env.realm(),
    );
    weak_set_prototype.define_non_enumerable(
        "constructor".to_owned(),
        Value::function(weak_set_function.clone()),
    );
    define_weak_set_prototype_function(
        env.realm(),
        &weak_set_prototype,
        "add",
        1,
        NativeFunction::WeakSetPrototypeAdd,
    );
    define_weak_set_prototype_function(
        env.realm(),
        &weak_set_prototype,
        "delete",
        1,
        NativeFunction::WeakSetPrototypeDelete,
    );
    define_weak_set_prototype_function(
        env.realm(),
        &weak_set_prototype,
        "has",
        1,
        NativeFunction::WeakSetPrototypeHas,
    );
    env.realm().initialize_constructor_prototype(
        crate::context::ConstructorIntrinsic::WeakSet,
        weak_set_prototype.clone(),
    );
    weak_set_function.define_property(
        "prototype".to_owned(),
        crate::Property::fixed_non_enumerable(Value::object(weak_set_prototype)),
    );

    let value = Value::function(weak_set_function);
    env.insert_realm("WeakSet".to_owned(), value.clone());
    if let crate::ValueView::Object(global_object) = global_this.view() {
        global_object.define_non_enumerable("WeakSet".to_owned(), value);
    }
}

pub(crate) fn native_weak_set(
    function: &Function,
    argument_values: &[Value],
    is_construct: bool,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    if !is_construct {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: Constructor WeakSet requires 'new'".to_owned(),
        });
    }

    let object = ObjectRef::with_prototype_slot(
        HashMap::new(),
        crate::native_construct_prototype_slot(function, env)?,
        env.realm().atoms(),
    );
    object.set_to_string_tag("WeakSet");
    object.init_weak_set();
    env.realm().atoms().gc().register_weak_set(&object);
    let weak_set = Value::object(object);

    if let Some(iterable) = argument_values.first().cloned()
        && !matches!(
            iterable.view(),
            crate::ValueView::Undefined | crate::ValueView::Null
        )
    {
        let adder = property_value(weak_set.clone(), "add", env)?;
        if !matches!(adder.view(), crate::ValueView::Function(_)) {
            return Err(RuntimeError {
                thrown: None,
                message: "TypeError: WeakSet constructor add adder must be callable".to_owned(),
            });
        }
        for_each_iterable_value_with_env(iterable, "WeakSet constructor", env, |value, env| {
            call_function(adder.clone(), weak_set.clone(), vec![value], env, false)?;
            Ok(())
        })?;
    }

    Ok(weak_set)
}

pub(crate) fn native_weak_set_prototype_add(
    this_value: Value,
    argument_values: &[Value],
    env: &crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let object = weak_set_object(&this_value)?;
    let value = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    weak_set_add(&object, &value, env)?;
    Ok(this_value)
}

pub(crate) fn native_weak_set_prototype_delete(
    this_value: Value,
    argument_values: &[Value],
) -> Result<Value, RuntimeError> {
    let object = weak_set_object(&this_value)?;
    let value = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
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
    let value = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    Ok(Value::boolean(
        object
            .with_weak_set_mut(|slots| slots.has(&value))
            .unwrap_or(false),
    ))
}

fn weak_set_object(value: &Value) -> Result<ObjectRef, RuntimeError> {
    let crate::ValueView::Object(object) = value.view() else {
        return Err(incompatible_receiver());
    };
    if object.is_weak_set() {
        Ok(object.clone())
    } else {
        Err(incompatible_receiver())
    }
}

fn weak_set_add(
    object: &ObjectRef,
    value: &Value,
    env: &crate::context::Context<'_>,
) -> Result<(), RuntimeError> {
    if !crate::finalization_registry::can_be_held_weakly(value, env) {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: WeakSet value must be an object".to_owned(),
        });
    }
    let target = WeakTarget::from_value(value).expect("CanBeHeldWeakly guarantees WeakTarget");
    object
        .with_weak_set_mut(|slots| slots.add(target))
        .ok_or_else(incompatible_receiver)
}

fn incompatible_receiver() -> RuntimeError {
    RuntimeError {
        thrown: None,
        message: "TypeError: incompatible WeakSet receiver".to_owned(),
    }
}

fn define_weak_set_prototype_function(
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
