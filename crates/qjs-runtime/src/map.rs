use std::collections::HashMap;

use crate::{
    ArrayRef, Function, MapRef, NativeFunction, ObjectRef, Property, RuntimeError, Value,
    array::{for_each_iterable_value_with_env, iterable_values_with_env},
    builtins::install::{
        BuiltinMethod, install_function_methods_with_extras, install_global_binding,
    },
    bytecode::{CallbackArguments, CallbackLoop, CallbackTarget, LoopStep, run_callback_loop},
    property_value, symbol,
    value::{MapIteratorKind, MapIteratorSlots},
};

const MAP_PROTOTYPE_METHODS: &[BuiltinMethod] = &[
    BuiltinMethod::new("clear", 0, NativeFunction::MapPrototypeClear),
    BuiltinMethod::new("delete", 1, NativeFunction::MapPrototypeDelete),
    BuiltinMethod::new("entries", 0, NativeFunction::MapPrototypeEntries),
    BuiltinMethod::new("forEach", 1, NativeFunction::MapPrototypeForEach),
    BuiltinMethod::new("get", 1, NativeFunction::MapPrototypeGet),
    BuiltinMethod::new("getOrInsert", 2, NativeFunction::MapPrototypeGetOrInsert),
    BuiltinMethod::new(
        "getOrInsertComputed",
        2,
        NativeFunction::MapPrototypeGetOrInsertComputed,
    ),
    BuiltinMethod::new("has", 1, NativeFunction::MapPrototypeHas),
    BuiltinMethod::new("keys", 0, NativeFunction::MapPrototypeKeys),
    BuiltinMethod::new("set", 2, NativeFunction::MapPrototypeSet),
    BuiltinMethod::new("values", 0, NativeFunction::MapPrototypeValues),
];

const MAP_STATIC_METHODS: &[BuiltinMethod] =
    &[BuiltinMethod::new("groupBy", 2, NativeFunction::MapGroupBy)];

#[cold]
#[inline(never)]
pub(crate) fn install_map(
    env: &mut crate::context::Context<'_>,
    global_this: &Value,
    object_prototype: ObjectRef,
) {
    let realm = env.realm();
    let map_prototype =
        ObjectRef::with_prototype(HashMap::new(), Some(object_prototype), realm.atoms());
    map_prototype.set_to_string_tag("Map");
    symbol::define_well_known_to_string_tag(env, &map_prototype, "Map");
    let map_function = Function::new_native_constructor_with_prototype(
        "Map",
        0,
        NativeFunction::Map,
        Property::fixed_non_enumerable(Value::object(map_prototype.clone())),
        realm,
    );
    install_function_methods_with_extras(
        &map_function,
        Vec::new(),
        MAP_STATIC_METHODS,
        Vec::new(),
        realm,
    );

    let mut proto_entries = Vec::with_capacity(MAP_PROTOTYPE_METHODS.len() + 2);
    proto_entries.push((
        "constructor",
        Property::non_enumerable(Value::function(map_function.clone())),
    ));
    proto_entries.push((
        "size",
        Property::accessor(
            Some(Value::function(Function::new_native_static(
                Some("get size"),
                0,
                NativeFunction::MapPrototypeSize,
                false,
                realm,
            ))),
            None,
            false,
            true,
        ),
    ));
    for method in MAP_PROTOTYPE_METHODS {
        proto_entries.push((
            method.name,
            Property::non_enumerable(Value::function(Function::new_native_static(
                Some(method.name),
                usize::from(method.length),
                method.native,
                false,
                realm,
            ))),
        ));
    }
    map_prototype.define_builtin_properties(proto_entries);
    symbol::define_well_known_iterator_alias(env, &map_prototype, "entries");
    realm
        .initialize_constructor_prototype(crate::context::ConstructorIntrinsic::Map, map_prototype);
    symbol::define_species_accessor(env, &map_function);

    install_global_binding(env, global_this, "Map", Value::function(map_function));
}

pub(crate) fn native_map(
    function: &Function,
    argument_values: &[Value],
    is_construct: bool,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    if !is_construct {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: Constructor Map requires 'new'".to_owned(),
        });
    }
    let map = MapRef::with_prototype_slot(
        crate::native_construct_prototype_slot(function, env)?,
        env.realm().atoms(),
    );
    let map_value = Value::map(map);
    if let Some(iterable) = argument_values.first().cloned()
        && !matches!(
            iterable.view(),
            crate::ValueView::Undefined | crate::ValueView::Null
        )
    {
        let adder = property_value(map_value.clone(), "set", env)?;
        if !crate::function::is_callable_value(&adder) {
            return Err(RuntimeError {
                thrown: None,
                message: "TypeError: Map constructor set adder must be callable".to_owned(),
            });
        }
        for_each_iterable_value_with_env(iterable, "Map constructor", env, |entry, env| {
            let (key, value) = map_entry(entry, env)?;
            crate::function::call_function_slice(&adder, map_value.clone(), &[key, value], env)?;
            Ok(())
        })?;
    }
    Ok(map_value)
}

pub(crate) fn native_map_group_by(
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let items = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    let callback = argument_values
        .get(1)
        .cloned()
        .unwrap_or(Value::undefined());
    if !crate::function::is_callable_value(&callback) {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: Map.groupBy callback must be callable".to_owned(),
        });
    }

    let map = MapRef::new(map_prototype(env), env.realm().atoms());
    for (index, value) in iterable_values_with_env(items, "Map.groupBy", env)?
        .into_iter()
        .enumerate()
    {
        let key = crate::function::call_function_slice(
            &callback,
            Value::undefined(),
            &[value.clone(), Value::number(index as f64)],
            env,
        )?;
        append_map_group(env.realm(), &map, key, value);
    }

    Ok(Value::map(map))
}

fn map_entry(
    entry: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<(Value, Value), RuntimeError> {
    match entry.into_owned() {
        crate::ValueOwned::Object(object) if symbol::is_symbol_primitive(&object) => {
            Err(RuntimeError {
                thrown: None,
                message: "TypeError: Map constructor entry must be an object".to_owned(),
            })
        }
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
            message: "TypeError: Map constructor entry must be an object".to_owned(),
        }),
    }
}

pub(crate) fn native_map_prototype_size(this_value: Value) -> Result<Value, RuntimeError> {
    let map = this_map(this_value)?;
    Ok(Value::number(map.len() as f64))
}

pub(crate) fn native_map_prototype_clear(this_value: Value) -> Result<Value, RuntimeError> {
    let map = this_map(this_value)?;
    map.clear();
    Ok(Value::undefined())
}

pub(crate) fn native_map_prototype_delete(
    this_value: Value,
    argument_values: &[Value],
) -> Result<Value, RuntimeError> {
    let map = this_map(this_value)?;
    let key = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    Ok(Value::boolean(map.delete(&key)))
}

pub(crate) fn native_map_prototype_get(
    this_value: Value,
    argument_values: &[Value],
) -> Result<Value, RuntimeError> {
    let map = this_map(this_value)?;
    let key = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    Ok(map.get(&key).unwrap_or(Value::undefined()))
}

pub(crate) fn native_map_prototype_get_or_insert(
    this_value: Value,
    argument_values: &[Value],
) -> Result<Value, RuntimeError> {
    let map = this_map(this_value)?;
    let key = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    if let Some(value) = map.get(&key) {
        return Ok(value);
    }
    let value = argument_values
        .get(1)
        .cloned()
        .unwrap_or(Value::undefined());
    map.set(key, value.clone());
    Ok(value)
}

pub(crate) fn native_map_prototype_get_or_insert_computed(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let map = this_map(this_value)?;
    let key = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    let callback = argument_values
        .get(1)
        .cloned()
        .unwrap_or(Value::undefined());
    if !crate::function::is_callable_value(&callback) {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: Map.prototype.getOrInsertComputed callback must be callable"
                .to_owned(),
        });
    }
    if let Some(value) = map.get(&key) {
        return Ok(value);
    }
    let canonical_key = canonical_map_key_value(key);
    let value = crate::call_function(
        callback,
        Value::undefined(),
        vec![canonical_key.clone()],
        env,
        false,
    )?;
    map.delete(&canonical_key);
    map.set(canonical_key, value.clone());
    Ok(value)
}

pub(crate) fn native_map_prototype_entries(
    this_value: Value,
    env: &crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    map_iterator(this_value, env, MapIteratorKind::KeyValue)
}

pub(crate) fn native_map_prototype_for_each(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let map = this_map(this_value.clone())?;
    let callback = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    if !crate::function::is_callable_value(&callback) {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: Map.prototype.forEach callback must be callable".to_owned(),
        });
    }
    let this_arg = argument_values
        .get(1)
        .cloned()
        .unwrap_or(Value::undefined());
    let mut entries = MapEntries {
        map: &map,
        receiver: &this_value,
        position: 0,
    };
    run_callback_loop(
        &CallbackTarget::new(&callback, &this_arg, 3),
        &mut entries,
        env,
    )?;
    Ok(Value::undefined())
}

/// `forEach` walks storage positions: an entry added by the callback lands at
/// the end and is visited, one deleted by it becomes a hole and is skipped, and
/// a position never moves.
struct MapEntries<'a> {
    map: &'a MapRef,
    receiver: &'a Value,
    position: usize,
}

impl CallbackLoop for MapEntries<'_> {
    fn step(&mut self, _result: Option<Value>, arguments: &mut CallbackArguments<'_>) -> LoopStep {
        let Ok((key, value, next)) = self.map.step_from(self.position) else {
            return LoopStep::Leave;
        };
        self.position = next;
        arguments.put(0, value);
        arguments.put(1, key);
        if arguments.wants(2) {
            arguments.put(2, self.receiver.clone());
        }
        LoopStep::Call
    }
}

pub(crate) fn native_map_prototype_has(
    this_value: Value,
    argument_values: &[Value],
) -> Result<Value, RuntimeError> {
    let map = this_map(this_value)?;
    let key = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    Ok(Value::boolean(map.has(&key)))
}

pub(crate) fn native_map_prototype_keys(
    this_value: Value,
    env: &crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    map_iterator(this_value, env, MapIteratorKind::Key)
}

pub(crate) fn native_map_prototype_set(
    this_value: Value,
    argument_values: &[Value],
) -> Result<Value, RuntimeError> {
    let map = this_map(this_value.clone())?;
    let key = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    let value = argument_values
        .get(1)
        .cloned()
        .unwrap_or(Value::undefined());
    map.set(key, value);
    Ok(this_value)
}

pub(crate) fn native_map_prototype_values(
    this_value: Value,
    env: &crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    map_iterator(this_value, env, MapIteratorKind::Value)
}

pub(crate) fn native_map_iterator_next(
    realm: &crate::function::Realm,
    this_value: Value,
) -> Result<Value, RuntimeError> {
    let crate::ValueOwned::Object(iterator) = this_value.into_owned() else {
        return Err(RuntimeError {
            thrown: None,
            message: "Map iterator next called on non-object".to_owned(),
        });
    };
    let Some(slots) = iterator.map_iterator_slots() else {
        return Err(RuntimeError {
            thrown: None,
            message: "Map iterator is missing internal state".to_owned(),
        });
    };
    if slots.done {
        return Ok(iterator_result(
            Value::undefined(),
            true,
            &iterator.domain(),
        ));
    }

    // The cursor is a storage position, so advancing costs one read instead of
    // a copy of every entry, and a hole left by a deletion is skipped.
    let (key, value, next) = match slots.map.step_from(slots.next_index) {
        Ok(entry) => entry,
        Err(end) => {
            iterator.update_map_iterator_slots(|state| {
                state.done = true;
                state.next_index = end;
            });
            return Ok(iterator_result(
                Value::undefined(),
                true,
                &iterator.domain(),
            ));
        }
    };
    iterator.update_map_iterator_slots(|state| state.next_index = next);
    let item = match slots.kind {
        MapIteratorKind::Key => key,
        MapIteratorKind::Value => value,
        MapIteratorKind::KeyValue => Value::array(ArrayRef::new(realm, vec![key, value])),
    };
    Ok(iterator_result(item, false, &iterator.domain()))
}

fn this_map(this_value: Value) -> Result<MapRef, RuntimeError> {
    match this_value.into_owned() {
        crate::ValueOwned::Map(map) => Ok(map),
        _ => Err(RuntimeError {
            thrown: None,
            message: "TypeError: incompatible Map receiver".to_owned(),
        }),
    }
}

fn map_iterator(
    this_value: Value,
    env: &crate::context::Context<'_>,
    kind: MapIteratorKind,
) -> Result<Value, RuntimeError> {
    let map = this_map(this_value)?;
    let prototype =
        crate::iterator::builtin_iterator_prototype(env, crate::iterator::BuiltinIteratorKind::Map);
    let iterator = ObjectRef::with_prototype(HashMap::new(), prototype, env.realm().atoms());
    iterator.set_map_iterator_slots(MapIteratorSlots {
        map,
        next_index: 0,
        done: false,
        kind,
    });
    Ok(Value::object(iterator))
}

fn iterator_result(value: Value, done: bool, domain: &crate::property::atom::AtomDomain) -> Value {
    let properties = vec![
        ("value".to_owned(), value),
        ("done".to_owned(), Value::boolean(done)),
    ];
    Value::object(ObjectRef::new_ordered(properties, domain))
}

fn canonical_map_key_value(key: Value) -> Value {
    if matches!(key.view(), crate::ValueView::Number(value) if value == 0.0) {
        Value::number(0.0)
    } else {
        key
    }
}

fn append_map_group(realm: &crate::function::Realm, map: &MapRef, key: Value, value: Value) {
    match map.get(&key).as_ref().map(|v| v.view()) {
        Some(crate::ValueView::Array(group)) => {
            let _ = group.set(group.len(), value);
        }
        _ => map.set(key, Value::array(ArrayRef::new(realm, vec![value]))),
    }
}

fn map_prototype(env: &crate::context::Context<'_>) -> Option<ObjectRef> {
    env.realm()
        .constructor_prototype(crate::context::ConstructorIntrinsic::Map)
}
