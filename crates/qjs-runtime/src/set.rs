use std::collections::HashMap;

use crate::{
    ArrayRef, Function, NativeFunction, ObjectRef, Property, RuntimeError, SetRef, Value,
    array::for_each_iterable_value_with_env,
    bytecode::{CallbackArguments, CallbackLoop, CallbackTarget, LoopStep, run_callback_loop},
    call_function, property_value, symbol,
    value::{SetIteratorKind, SetIteratorSlots},
};

mod composition;
use composition::SetRecord;

pub(crate) fn install_set(
    env: &mut crate::context::Context<'_>,
    global_this: &Value,
    object_prototype: ObjectRef,
) {
    let set_prototype =
        ObjectRef::with_prototype(HashMap::new(), Some(object_prototype), env.realm().atoms());
    set_prototype.set_to_string_tag("Set");
    symbol::define_well_known_to_string_tag(env, &set_prototype, "Set");
    let set_function = Function::new_native(Some("Set"), 0, NativeFunction::Set, true, env.realm());
    set_prototype.define_non_enumerable(
        "constructor".to_owned(),
        Value::function(set_function.clone()),
    );
    set_prototype.define_property(
        "size".to_owned(),
        Property::accessor(
            Some(Value::function(Function::new_native(
                Some("get size"),
                0,
                NativeFunction::SetPrototypeSize,
                false,
                env.realm(),
            ))),
            None,
            false,
            true,
        ),
    );
    define_set_prototype_function(
        env.realm(),
        &set_prototype,
        "add",
        1,
        NativeFunction::SetPrototypeAdd,
    );
    define_set_prototype_function(
        env.realm(),
        &set_prototype,
        "clear",
        0,
        NativeFunction::SetPrototypeClear,
    );
    define_set_prototype_function(
        env.realm(),
        &set_prototype,
        "delete",
        1,
        NativeFunction::SetPrototypeDelete,
    );
    define_set_prototype_function(
        env.realm(),
        &set_prototype,
        "difference",
        1,
        NativeFunction::SetPrototypeDifference,
    );
    define_set_prototype_function(
        env.realm(),
        &set_prototype,
        "entries",
        0,
        NativeFunction::SetPrototypeEntries,
    );
    define_set_prototype_function(
        env.realm(),
        &set_prototype,
        "forEach",
        1,
        NativeFunction::SetPrototypeForEach,
    );
    define_set_prototype_function(
        env.realm(),
        &set_prototype,
        "has",
        1,
        NativeFunction::SetPrototypeHas,
    );
    define_set_prototype_function(
        env.realm(),
        &set_prototype,
        "intersection",
        1,
        NativeFunction::SetPrototypeIntersection,
    );
    define_set_prototype_function(
        env.realm(),
        &set_prototype,
        "isDisjointFrom",
        1,
        NativeFunction::SetPrototypeIsDisjointFrom,
    );
    define_set_prototype_function(
        env.realm(),
        &set_prototype,
        "isSubsetOf",
        1,
        NativeFunction::SetPrototypeIsSubsetOf,
    );
    define_set_prototype_function(
        env.realm(),
        &set_prototype,
        "isSupersetOf",
        1,
        NativeFunction::SetPrototypeIsSupersetOf,
    );
    let values_function = Value::function(Function::new_native(
        Some("values"),
        0,
        NativeFunction::SetPrototypeValues,
        false,
        env.realm(),
    ));
    set_prototype.define_non_enumerable("keys".to_owned(), values_function.clone());
    define_set_prototype_function(
        env.realm(),
        &set_prototype,
        "symmetricDifference",
        1,
        NativeFunction::SetPrototypeSymmetricDifference,
    );
    define_set_prototype_function(
        env.realm(),
        &set_prototype,
        "union",
        1,
        NativeFunction::SetPrototypeUnion,
    );
    set_prototype.define_non_enumerable("values".to_owned(), values_function);
    symbol::define_well_known_iterator_alias(env, &set_prototype, "values");
    env.realm().initialize_constructor_prototype(
        crate::context::ConstructorIntrinsic::Set,
        set_prototype.clone(),
    );
    set_function.define_property(
        "prototype".to_owned(),
        Property::fixed_non_enumerable(Value::object(set_prototype)),
    );
    symbol::define_species_accessor(env, &set_function);

    let value = Value::function(set_function);
    env.insert_realm("Set".to_owned(), value.clone());
    if let crate::ValueView::Object(global_object) = global_this.view() {
        global_object.define_non_enumerable("Set".to_owned(), value);
    }
}

pub(crate) fn native_set(
    function: &Function,
    argument_values: &[Value],
    is_construct: bool,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    if !is_construct {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: Constructor Set requires 'new'".to_owned(),
        });
    }
    let set = SetRef::with_prototype_slot(
        crate::native_construct_prototype_slot(function, env)?,
        env.realm().atoms(),
    );
    let set_value = Value::set(set);
    if let Some(iterable) = argument_values.first().cloned()
        && !matches!(
            iterable.view(),
            crate::ValueView::Undefined | crate::ValueView::Null
        )
    {
        let adder = property_value(set_value.clone(), "add", env)?;
        if !crate::function::is_callable_value(&adder) {
            return Err(RuntimeError {
                thrown: None,
                message: "TypeError: Set constructor add adder must be callable".to_owned(),
            });
        }
        for_each_iterable_value_with_env(iterable, "Set constructor", env, |value, env| {
            call_function(adder.clone(), set_value.clone(), vec![value], env, false)?;
            Ok(())
        })?;
    }
    Ok(set_value)
}

pub(crate) fn native_set_prototype_size(this_value: Value) -> Result<Value, RuntimeError> {
    let set = this_set(this_value)?;
    Ok(Value::number(set.len() as f64))
}

pub(crate) fn native_set_prototype_add(
    this_value: Value,
    argument_values: &[Value],
) -> Result<Value, RuntimeError> {
    let set = this_set(this_value.clone())?;
    let value = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    set.add(value);
    Ok(this_value)
}

pub(crate) fn native_set_prototype_clear(this_value: Value) -> Result<Value, RuntimeError> {
    let set = this_set(this_value)?;
    set.clear();
    Ok(Value::undefined())
}

pub(crate) fn native_set_prototype_delete(
    this_value: Value,
    argument_values: &[Value],
) -> Result<Value, RuntimeError> {
    let set = this_set(this_value)?;
    let value = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    Ok(Value::boolean(set.delete(&value)))
}

pub(crate) fn native_set_prototype_entries(
    this_value: Value,
    env: &crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    set_iterator(this_value, env, SetIteratorKind::KeyValue)
}

pub(crate) fn native_set_prototype_union(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let set = this_set(this_value)?;
    let other = SetRecord::from_arguments(argument_values, env)?;
    let result = new_composition_result_set(env);
    for_each_live_set_value(&set, |value| {
        result.add(value);
        Ok(true)
    })?;
    for value in other.keys(env)? {
        result.add(value);
    }
    Ok(Value::set(result))
}

pub(crate) fn native_set_prototype_intersection(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let set = this_set(this_value)?;
    let other = SetRecord::from_arguments(argument_values, env)?;
    let result = new_composition_result_set(env);
    if (set.len() as f64) <= other.size() {
        for_each_live_set_value(&set, |value| {
            if other.has(&value, env)? {
                result.add(value);
            }
            Ok(true)
        })?;
    } else {
        for value in other.keys(env)? {
            if set.has(&value) {
                result.add(value);
            }
        }
    }
    Ok(Value::set(result))
}

pub(crate) fn native_set_prototype_difference(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let set = this_set(this_value)?;
    let other = SetRecord::from_arguments(argument_values, env)?;
    let result = new_composition_result_set(env);
    if (set.len() as f64) <= other.size() {
        for_each_live_set_value(&set, |value| {
            if !other.has(&value, env)? {
                result.add(value);
            }
            Ok(true)
        })?;
    } else {
        for_each_live_set_value(&set, |value| {
            result.add(value);
            Ok(true)
        })?;
        for value in other.keys(env)? {
            result.delete(&value);
        }
    }
    Ok(Value::set(result))
}

pub(crate) fn native_set_prototype_symmetric_difference(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let set = this_set(this_value)?;
    let other = SetRecord::from_arguments(argument_values, env)?;
    let result = new_composition_result_set(env);
    for_each_live_set_value(&set, |value| {
        result.add(value);
        Ok(true)
    })?;
    for value in other.keys(env)? {
        if set.has(&value) {
            result.delete(&value);
        } else {
            result.add(value);
        }
    }
    Ok(Value::set(result))
}

pub(crate) fn native_set_prototype_is_subset_of(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let set = this_set(this_value)?;
    let other = SetRecord::from_arguments(argument_values, env)?;
    if (set.len() as f64) > other.size() {
        return Ok(Value::boolean(false));
    }
    let all_present = for_each_live_set_value(&set, |value| {
        if !other.has(&value, env)? {
            return Ok(false);
        }
        Ok(true)
    })?;
    Ok(Value::boolean(all_present))
}

pub(crate) fn native_set_prototype_is_superset_of(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let set = this_set(this_value)?;
    let other = SetRecord::from_arguments(argument_values, env)?;
    if (set.len() as f64) < other.size() {
        return Ok(Value::boolean(false));
    }
    Ok(Value::boolean(other.all_in_set(&set, env)?))
}

pub(crate) fn native_set_prototype_is_disjoint_from(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let set = this_set(this_value)?;
    let other = SetRecord::from_arguments(argument_values, env)?;
    if (set.len() as f64) <= other.size() {
        let disjoint = for_each_live_set_value(&set, |value| {
            if other.has(&value, env)? {
                return Ok(false);
            }
            Ok(true)
        })?;
        if !disjoint {
            return Ok(Value::boolean(false));
        }
    } else {
        if other.has_any_in_set(&set, env)? {
            return Ok(Value::boolean(false));
        }
    }
    Ok(Value::boolean(true))
}

pub(crate) fn native_set_prototype_for_each(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let set = this_set(this_value.clone())?;
    let callback = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    if !crate::function::is_callable_value(&callback) {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: Set.prototype.forEach callback must be callable".to_owned(),
        });
    }
    let this_arg = argument_values
        .get(1)
        .cloned()
        .unwrap_or(Value::undefined());
    let mut values = SetValues {
        set: &set,
        receiver: &this_value,
        position: 0,
    };
    run_callback_loop(
        &CallbackTarget::new(&callback, &this_arg, 3),
        &mut values,
        env,
    )?;
    Ok(Value::undefined())
}

/// `forEach` walks storage positions, as that of `Map` does: a value added by
/// the callback is visited, one deleted by it is skipped, and a position never
/// moves.
struct SetValues<'a> {
    set: &'a SetRef,
    receiver: &'a Value,
    position: usize,
}

impl CallbackLoop for SetValues<'_> {
    fn step(&mut self, _result: Option<Value>, arguments: &mut CallbackArguments<'_>) -> LoopStep {
        let Ok((value, next)) = self.set.step_from(self.position) else {
            return LoopStep::Leave;
        };
        self.position = next;
        if arguments.wants(1) {
            arguments.put(1, value.clone());
        }
        if arguments.wants(2) {
            arguments.put(2, self.receiver.clone());
        }
        arguments.put(0, value);
        LoopStep::Call
    }
}

pub(crate) fn native_set_prototype_has(
    this_value: Value,
    argument_values: &[Value],
) -> Result<Value, RuntimeError> {
    let set = this_set(this_value)?;
    let value = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    Ok(Value::boolean(set.has(&value)))
}

pub(crate) fn native_set_prototype_values(
    this_value: Value,
    env: &crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    set_iterator(this_value, env, SetIteratorKind::Value)
}

pub(crate) fn native_set_iterator_next(
    realm: &crate::function::Realm,
    this_value: Value,
) -> Result<Value, RuntimeError> {
    let crate::ValueOwned::Object(iterator) = this_value.into_owned() else {
        return Err(RuntimeError {
            thrown: None,
            message: "Set iterator next called on non-object".to_owned(),
        });
    };
    let Some(slots) = iterator.set_iterator_slots() else {
        return Err(RuntimeError {
            thrown: None,
            message: "Set iterator is missing internal state".to_owned(),
        });
    };
    if slots.done {
        return Ok(iterator_result(
            Value::undefined(),
            true,
            &iterator.domain(),
        ));
    }

    // The cursor is a storage position, as in the Map iterator.
    let (value, next) = match slots.set.step_from(slots.next_index) {
        Ok(entry) => entry,
        Err(end) => {
            iterator.update_set_iterator_slots(|state| {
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
    iterator.update_set_iterator_slots(|state| state.next_index = next);

    let item = match slots.kind {
        SetIteratorKind::Value => value,
        SetIteratorKind::KeyValue => Value::array(ArrayRef::new(realm, vec![value.clone(), value])),
    };
    Ok(iterator_result(item, false, &iterator.domain()))
}

fn this_set(this_value: Value) -> Result<SetRef, RuntimeError> {
    match this_value.into_owned() {
        crate::ValueOwned::Set(set) => Ok(set),
        _ => Err(RuntimeError {
            thrown: None,
            message: "TypeError: incompatible Set receiver".to_owned(),
        }),
    }
}

fn new_composition_result_set(env: &crate::context::Context<'_>) -> SetRef {
    SetRef::new(set_prototype(env), env.realm().atoms())
}

fn set_prototype(env: &crate::context::Context<'_>) -> Option<ObjectRef> {
    env.realm()
        .constructor_prototype(crate::context::ConstructorIntrinsic::Set)
}

fn for_each_live_set_value<F>(set: &SetRef, mut visit: F) -> Result<bool, RuntimeError>
where
    F: FnMut(Value) -> Result<bool, RuntimeError>,
{
    let mut position = 0;
    while let Ok((value, next)) = set.step_from(position) {
        position = next;
        if !visit(value)? {
            return Ok(false);
        }
    }
    Ok(true)
}

fn set_iterator(
    this_value: Value,
    env: &crate::context::Context<'_>,
    kind: SetIteratorKind,
) -> Result<Value, RuntimeError> {
    let set = this_set(this_value)?;
    let prototype =
        crate::iterator::builtin_iterator_prototype(env, crate::iterator::BuiltinIteratorKind::Set);
    let iterator = ObjectRef::with_prototype(HashMap::new(), prototype, env.realm().atoms());
    iterator.set_set_iterator_slots(SetIteratorSlots {
        set,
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

fn define_set_prototype_function(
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
