use std::collections::HashMap;

use crate::{
    Function, NativeFunction, ObjectRef, RuntimeError, Value,
    array::for_each_iterable_value_with_env,
    call_function, property_value, symbol,
    value::{WeakTarget, teardown},
};

#[cold]
#[inline(never)]
fn defer_and_release_value(mut value: Value) {
    let mut pending = Vec::new();
    teardown::defer_if_last(&mut value, &mut pending);
    if !pending.is_empty() {
        teardown::release(pending);
    }
}

#[derive(Clone, Copy)]
pub(crate) enum WeakCollectionKind {
    Map,
    Set,
}

impl WeakCollectionKind {
    fn type_name(self) -> &'static str {
        match self {
            Self::Map => "WeakMap",
            Self::Set => "WeakSet",
        }
    }

    fn adder_name(self) -> &'static str {
        match self {
            Self::Map => "set",
            Self::Set => "add",
        }
    }

    fn key_label(self) -> &'static str {
        match self {
            Self::Map => "WeakMap key",
            Self::Set => "WeakSet value",
        }
    }
}

#[cold]
#[inline(never)]
pub(crate) fn incompatible_weak_receiver(kind: WeakCollectionKind) -> RuntimeError {
    RuntimeError {
        thrown: None,
        message: format!("TypeError: incompatible {} receiver", kind.type_name()),
    }
}

pub(crate) fn require_weak_target(
    value: &Value,
    kind: WeakCollectionKind,
    env: &crate::context::Context<'_>,
) -> Result<WeakTarget, RuntimeError> {
    if !crate::finalization_registry::can_be_held_weakly(value, env) {
        return Err(RuntimeError {
            thrown: None,
            message: format!("TypeError: {} must be an object", kind.key_label()),
        });
    }
    Ok(WeakTarget::from_value(value).expect("CanBeHeldWeakly guarantees WeakTarget"))
}

/// Shared constructor core for `new WeakMap([iterable])` and `new WeakSet([iterable])`.
/// Non-generic so `for_each_iterable_value_with_env` is instantiated once for both.
pub(crate) fn construct_weak_collection(
    kind: WeakCollectionKind,
    function: &Function,
    argument_values: &[Value],
    is_construct: bool,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let name = kind.type_name();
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
    match kind {
        WeakCollectionKind::Map => {
            object.init_weak_map();
            env.realm().atoms().gc().register_weak_map(&object);
        }
        WeakCollectionKind::Set => {
            object.init_weak_set();
            env.realm().atoms().gc().register_weak_set(&object);
        }
    }
    let collection = Value::object(object);

    if let Some(iterable) = argument_values.first().cloned()
        && !matches!(
            iterable.view(),
            crate::ValueView::Undefined | crate::ValueView::Null
        )
    {
        let adder_name = kind.adder_name();
        let adder = property_value(collection.clone(), adder_name, env)?;
        if !crate::function::is_callable_value(&adder) {
            return Err(RuntimeError {
                thrown: None,
                message: format!(
                    "TypeError: {name} constructor {adder_name} adder must be callable"
                ),
            });
        }
        let context_label = match kind {
            WeakCollectionKind::Map => "WeakMap constructor",
            WeakCollectionKind::Set => "WeakSet constructor",
        };
        for_each_iterable_value_with_env(iterable, context_label, env, |item, env| {
            let args = match kind {
                WeakCollectionKind::Map => {
                    let (key, value) = weak_map_entry(item, env)?;
                    vec![key, value]
                }
                WeakCollectionKind::Set => vec![item],
            };
            call_function(adder.clone(), collection.clone(), args, env, false)?;
            Ok(())
        })?;
    }

    Ok(collection)
}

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
            if let Some((_, dead_value)) = self.entries.remove(&id) {
                defer_and_release_value(dead_value);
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
            if let Some((_, dead_value)) = self.entries.remove(&id) {
                defer_and_release_value(dead_value);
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
        if let Some((_, previous)) = self.entries.insert(target.identity(), (target, value)) {
            defer_and_release_value(previous);
        }
    }

    pub(crate) fn delete(&mut self, key: &Value) -> bool {
        let Some(id) = WeakTarget::value_identity(key) else {
            return false;
        };
        let Some((target, value)) = self.entries.remove(&id) else {
            return false;
        };
        let matched = target.matches_value(key);
        defer_and_release_value(value);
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
        self.sweep_with_predicate(|_| true, pending);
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
    construct_weak_collection(
        WeakCollectionKind::Map,
        function,
        argument_values,
        is_construct,
        env,
    )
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
    let key = arg_or_undef(argument_values, 0);
    let target = require_weak_target(&key, WeakCollectionKind::Map, env)?;
    if let Some(value) = object.with_weak_map_mut(|slots| slots.get(&key)).flatten() {
        return Ok(value);
    }
    let value = arg_or_undef(argument_values, 1);
    set_weak_target(&object, target, value.clone())?;
    Ok(value)
}

pub(crate) fn native_weak_map_prototype_get_or_insert_computed(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let object = weak_map_object(&this_value)?;
    let key = arg_or_undef(argument_values, 0);
    let callback = arg_or_undef(argument_values, 1);
    if !crate::function::is_callable_value(&callback) {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: WeakMap.prototype.getOrInsertComputed callback must be callable"
                .to_owned(),
        });
    }
    let target = require_weak_target(&key, WeakCollectionKind::Map, env)?;
    if let Some(value) = object.with_weak_map_mut(|slots| slots.get(&key)).flatten() {
        return Ok(value);
    }
    let value = call_function(callback, Value::undefined(), vec![key], env, false)?;
    set_weak_target(&object, target, value.clone())?;
    Ok(value)
}

pub(crate) fn native_weak_map_prototype_has(
    this_value: Value,
    argument_values: &[Value],
) -> Result<Value, RuntimeError> {
    let object = weak_map_object(&this_value)?;
    let key = arg_or_undef(argument_values, 0);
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
    let key = arg_or_undef(argument_values, 0);
    let value = arg_or_undef(argument_values, 1);
    let target = require_weak_target(&key, WeakCollectionKind::Map, env)?;
    set_weak_target(&object, target, value)?;
    Ok(this_value)
}

#[inline]
fn arg_or_undef(argument_values: &[Value], index: usize) -> Value {
    argument_values
        .get(index)
        .cloned()
        .unwrap_or(Value::undefined())
}

fn weak_map_object(value: &Value) -> Result<ObjectRef, RuntimeError> {
    match value.view() {
        crate::ValueView::Object(object) if object.is_weak_map() => Ok(object.clone()),
        _ => Err(incompatible_weak_receiver(WeakCollectionKind::Map)),
    }
}

fn set_weak_target(
    object: &ObjectRef,
    target: WeakTarget,
    value: Value,
) -> Result<(), RuntimeError> {
    object
        .with_weak_map_mut(|slots| slots.set(target, value))
        .ok_or_else(|| incompatible_weak_receiver(WeakCollectionKind::Map))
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
