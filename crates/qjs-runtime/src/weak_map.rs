use std::collections::HashMap;

use crate::{
    Function, NativeFunction, ObjectRef, RuntimeError, Value,
    array::for_each_iterable_value_with_env,
    call_function, property_value, symbol,
    value::{WeakTarget, teardown},
};

#[derive(Default)]
pub(crate) struct WeakMapSlots {
    entries: HashMap<(u8, usize), (WeakTarget, Value)>,
    sweep_at: usize,
}

impl WeakMapSlots {
    pub(crate) fn get(&mut self, key: &Value) -> Option<Value> {
        let id = WeakTarget::value_identity(key)?;
        if let Some((target, value)) = self.entries.get(&id) {
            if target.matches_value(key) {
                return Some(value.clone());
            }
            if let Some((_, mut dead_value)) = self.entries.remove(&id) {
                let mut pending = Vec::new();
                teardown::defer_if_last(&mut dead_value, &mut pending);
                if !pending.is_empty() {
                    teardown::release(pending);
                }
            }
        }
        None
    }

    pub(crate) fn has(&mut self, key: &Value) -> bool {
        let Some(id) = WeakTarget::value_identity(key) else {
            return false;
        };
        if let Some((target, _)) = self.entries.get(&id) {
            if target.matches_value(key) {
                return true;
            }
            if let Some((_, mut dead_value)) = self.entries.remove(&id) {
                let mut pending = Vec::new();
                teardown::defer_if_last(&mut dead_value, &mut pending);
                if !pending.is_empty() {
                    teardown::release(pending);
                }
            }
        }
        false
    }

    pub(crate) fn set(&mut self, target: WeakTarget, value: Value) {
        if self.entries.len() >= self.sweep_at.max(32) {
            let mut pending = Vec::new();
            self.sweep_dead(&mut pending);
            if !pending.is_empty() {
                teardown::release(pending);
            }
        }
        if let Some((_, mut previous)) = self.entries.insert(target.identity(), (target, value)) {
            let mut pending = Vec::new();
            teardown::defer_if_last(&mut previous, &mut pending);
            if !pending.is_empty() {
                teardown::release(pending);
            }
        }
    }

    pub(crate) fn delete(&mut self, key: &Value) -> bool {
        let Some(id) = WeakTarget::value_identity(key) else {
            return false;
        };
        let Some((target, mut value)) = self.entries.remove(&id) else {
            return false;
        };
        let matched = target.matches_value(key);
        let mut pending = Vec::new();
        teardown::defer_if_last(&mut value, &mut pending);
        if !pending.is_empty() {
            teardown::release(pending);
        }
        matched
    }

    pub(crate) fn entries_iter(&self) -> impl Iterator<Item = &(WeakTarget, Value)> {
        self.entries.values()
    }

    pub(crate) fn defer_children(&mut self, pending: &mut Vec<Value>) {
        for (_, (_, mut value)) in self.entries.drain() {
            teardown::defer_if_last(&mut value, pending);
        }
        self.sweep_at = 0;
    }

    pub(crate) fn sweep_dead(&mut self, pending: &mut Vec<Value>) {
        self.entries.retain(|_, (target, value)| {
            if target.is_alive() {
                true
            } else {
                teardown::defer_if_last(value, pending);
                false
            }
        });
        self.sweep_at = self.entries.len().saturating_mul(2).max(32);
    }

    pub(crate) fn sweep_with_predicate(
        &mut self,
        mut keep_key: impl FnMut(&WeakTarget) -> bool,
        pending: &mut Vec<Value>,
    ) {
        self.entries.retain(|_, (target, value)| {
            if target.is_alive() && keep_key(target) {
                true
            } else {
                teardown::defer_if_last(value, pending);
                false
            }
        });
        self.sweep_at = self.entries.len().saturating_mul(2).max(32);
    }
}

pub(crate) fn install_weak_map(
    env: &mut crate::context::Context<'_>,
    global_this: &Value,
    object_prototype: ObjectRef,
) {
    let weak_map_prototype =
        ObjectRef::with_prototype(HashMap::new(), Some(object_prototype), env.realm().atoms());
    weak_map_prototype.set_to_string_tag("WeakMap");
    symbol::define_well_known_to_string_tag(env, &weak_map_prototype, "WeakMap");
    let weak_map_function = Function::new_native(
        Some("WeakMap"),
        0,
        NativeFunction::WeakMap,
        true,
        env.realm(),
    );
    weak_map_prototype.define_non_enumerable(
        "constructor".to_owned(),
        Value::function(weak_map_function.clone()),
    );
    define_weak_map_prototype_function(
        env.realm(),
        &weak_map_prototype,
        "delete",
        1,
        NativeFunction::WeakMapPrototypeDelete,
    );
    define_weak_map_prototype_function(
        env.realm(),
        &weak_map_prototype,
        "get",
        1,
        NativeFunction::WeakMapPrototypeGet,
    );
    define_weak_map_prototype_function(
        env.realm(),
        &weak_map_prototype,
        "getOrInsert",
        2,
        NativeFunction::WeakMapPrototypeGetOrInsert,
    );
    define_weak_map_prototype_function(
        env.realm(),
        &weak_map_prototype,
        "getOrInsertComputed",
        2,
        NativeFunction::WeakMapPrototypeGetOrInsertComputed,
    );
    define_weak_map_prototype_function(
        env.realm(),
        &weak_map_prototype,
        "has",
        1,
        NativeFunction::WeakMapPrototypeHas,
    );
    define_weak_map_prototype_function(
        env.realm(),
        &weak_map_prototype,
        "set",
        2,
        NativeFunction::WeakMapPrototypeSet,
    );
    env.realm().initialize_constructor_prototype(
        crate::context::ConstructorIntrinsic::WeakMap,
        weak_map_prototype.clone(),
    );
    weak_map_function.define_property(
        "prototype".to_owned(),
        crate::Property::fixed_non_enumerable(Value::object(weak_map_prototype)),
    );

    let value = Value::function(weak_map_function);
    env.insert_realm("WeakMap".to_owned(), value.clone());
    if let crate::ValueView::Object(global_object) = global_this.view() {
        global_object.define_non_enumerable("WeakMap".to_owned(), value);
    }
}

pub(crate) fn native_weak_map(
    function: &Function,
    argument_values: &[Value],
    is_construct: bool,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    if !is_construct {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: Constructor WeakMap requires 'new'".to_owned(),
        });
    }

    let object = ObjectRef::with_prototype_slot(
        HashMap::new(),
        crate::native_construct_prototype_slot(function, env)?,
        env.realm().atoms(),
    );
    object.set_to_string_tag("WeakMap");
    object.init_weak_map();
    env.realm().atoms().gc().register_weak_map(&object);
    let weak_map = Value::object(object);

    if let Some(iterable) = argument_values.first().cloned()
        && !matches!(
            iterable.view(),
            crate::ValueView::Undefined | crate::ValueView::Null
        )
    {
        let adder = property_value(weak_map.clone(), "set", env)?;
        if !matches!(adder.view(), crate::ValueView::Function(_)) {
            return Err(RuntimeError {
                thrown: None,
                message: "TypeError: WeakMap constructor set adder must be callable".to_owned(),
            });
        }
        for_each_iterable_value_with_env(iterable, "WeakMap constructor", env, |entry, env| {
            let (key, value) = weak_map_entry(entry, env)?;
            call_function(
                adder.clone(),
                weak_map.clone(),
                vec![key, value],
                env,
                false,
            )?;
            Ok(())
        })?;
    }

    Ok(weak_map)
}

fn weak_map_entry(
    entry: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<(Value, Value), RuntimeError> {
    match entry.into_owned() {
        entry @ (crate::ValueOwned::Object(_)
        | crate::ValueOwned::Array(_)
        | crate::ValueOwned::Function(_)
        | crate::ValueOwned::Map(_)
        | crate::ValueOwned::Set(_)
        | crate::ValueOwned::Proxy(_)) => {
            let entry = entry.into_value();
            let key = property_value(entry.clone(), "0", env)?;
            let value = property_value(entry, "1", env)?;
            Ok((key, value))
        }
        crate::ValueOwned::Null
        | crate::ValueOwned::Undefined
        | crate::ValueOwned::String(_)
        | crate::ValueOwned::Number(_)
        | crate::ValueOwned::BigInt(_)
        | crate::ValueOwned::Boolean(_) => Err(RuntimeError {
            thrown: None,
            message: "TypeError: WeakMap constructor entry must be an object".to_owned(),
        }),
    }
}

pub(crate) fn native_weak_map_prototype_delete(
    this_value: Value,
    argument_values: &[Value],
) -> Result<Value, RuntimeError> {
    let object = weak_map_object(&this_value)?;
    let key = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    Ok(Value::boolean(
        object
            .with_weak_map_mut(|slots| slots.delete(&key))
            .unwrap_or(false),
    ))
}

pub(crate) fn native_weak_map_prototype_get(
    this_value: Value,
    argument_values: &[Value],
) -> Result<Value, RuntimeError> {
    let object = weak_map_object(&this_value)?;
    let key = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    Ok(object
        .with_weak_map_mut(|slots| slots.get(&key))
        .flatten()
        .unwrap_or(Value::undefined()))
}

pub(crate) fn native_weak_map_prototype_get_or_insert(
    this_value: Value,
    argument_values: &[Value],
    env: &crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let object = weak_map_object(&this_value)?;
    let key = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    if !crate::finalization_registry::can_be_held_weakly(&key, env) {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: WeakMap key must be an object".to_owned(),
        });
    }
    if let Some(value) = object.with_weak_map_mut(|slots| slots.get(&key)).flatten() {
        return Ok(value);
    }
    let value = argument_values
        .get(1)
        .cloned()
        .unwrap_or(Value::undefined());
    weak_map_set(&object, &key, value.clone(), env)?;
    Ok(value)
}

pub(crate) fn native_weak_map_prototype_get_or_insert_computed(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let object = weak_map_object(&this_value)?;
    let key = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    let callback = argument_values
        .get(1)
        .cloned()
        .unwrap_or(Value::undefined());
    if !matches!(callback.view(), crate::ValueView::Function(_)) {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: WeakMap.prototype.getOrInsertComputed callback must be callable"
                .to_owned(),
        });
    }
    if !crate::finalization_registry::can_be_held_weakly(&key, env) {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: WeakMap key must be an object".to_owned(),
        });
    }
    if let Some(value) = object.with_weak_map_mut(|slots| slots.get(&key)).flatten() {
        return Ok(value);
    }
    let value = crate::call_function(callback, Value::undefined(), vec![key.clone()], env, false)?;
    weak_map_set(&object, &key, value.clone(), env)?;
    Ok(value)
}

pub(crate) fn native_weak_map_prototype_has(
    this_value: Value,
    argument_values: &[Value],
) -> Result<Value, RuntimeError> {
    let object = weak_map_object(&this_value)?;
    let key = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    Ok(Value::boolean(
        object
            .with_weak_map_mut(|slots| slots.has(&key))
            .unwrap_or(false),
    ))
}

pub(crate) fn native_weak_map_prototype_set(
    this_value: Value,
    argument_values: &[Value],
    env: &crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let object = weak_map_object(&this_value)?;
    let key = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    let value = argument_values
        .get(1)
        .cloned()
        .unwrap_or(Value::undefined());
    weak_map_set(&object, &key, value, env)?;
    Ok(this_value)
}

fn weak_map_object(value: &Value) -> Result<ObjectRef, RuntimeError> {
    let crate::ValueView::Object(object) = value.view() else {
        return Err(incompatible_receiver());
    };
    if object.is_weak_map() {
        Ok(object.clone())
    } else {
        Err(incompatible_receiver())
    }
}

fn weak_map_set(
    object: &ObjectRef,
    key: &Value,
    value: Value,
    env: &crate::context::Context<'_>,
) -> Result<(), RuntimeError> {
    if !crate::finalization_registry::can_be_held_weakly(key, env) {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: WeakMap key must be an object".to_owned(),
        });
    }
    let target = WeakTarget::from_value(key).expect("CanBeHeldWeakly guarantees WeakTarget");
    object
        .with_weak_map_mut(|slots| slots.set(target, value))
        .ok_or_else(incompatible_receiver)
}

fn incompatible_receiver() -> RuntimeError {
    RuntimeError {
        thrown: None,
        message: "TypeError: incompatible WeakMap receiver".to_owned(),
    }
}

fn define_weak_map_prototype_function(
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
