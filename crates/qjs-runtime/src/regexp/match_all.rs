use std::collections::HashMap;

use crate::{
    Function, JsString, NativeFunction, ObjectRef, Property, PropertyKey, RuntimeError, Value,
    call_function, construct_function, property_value, reflect, symbol,
    to_js_string_value_with_env, to_js_string_with_env, to_length_with_env,
    value::RegExpStringIteratorSlots,
};

pub(crate) fn install_regexp_prototype_match_all(
    env: &crate::context::Context<'_>,
    prototype: &ObjectRef,
) {
    if let Some(symbol) = symbol::match_all_symbol(env) {
        prototype.define_symbol_property(
            symbol,
            Property::non_enumerable(Value::Function(Function::new_native(
                Some("[Symbol.matchAll]"),
                1,
                NativeFunction::RegExpPrototypeMatchAll,
                false,
                env.realm(),
            ))),
        );
    }
}

pub(crate) fn native_regexp_prototype_match_all(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    if !is_object_value(&this_value) {
        return Err(RuntimeError {
            thrown: None,
            message: "RegExp.prototype[Symbol.matchAll] requires an object receiver".to_owned(),
        });
    }

    // The iterator keeps this shared subject and passes the same handle to
    // every exec, so the matcher view is built once per subject.
    let input = to_js_string_value_with_env(
        argument_values.first().cloned().unwrap_or(Value::Undefined),
        env,
    )?;
    // C = SpeciesConstructor(R, %RegExp%) is resolved before reading R's flags,
    // matching the spec's observable order (@@species lookup, then Get(R, flags)).
    let constructor = super::regexp_species_constructor(this_value.clone(), env)?;
    let flags = to_js_string_with_env(property_value(this_value.clone(), "flags", env)?, env)?;
    let global = flags.contains('g');
    let unicode = flags.contains('u') || flags.contains('v');
    let matcher = construct_function(
        constructor.clone(),
        constructor,
        vec![this_value.clone(), Value::String(flags.into())],
        env,
    )?;
    // lastIndex = ToLength(? Get(R, "lastIndex")) — the coercion is observable
    // (a throwing valueOf must propagate) and runs before the matcher copy is set.
    let last_index = to_length_with_env(property_value(this_value, "lastIndex", env)?, env)?;
    set_last_index(matcher.clone(), Value::Number(last_index as f64), env)?;

    let prototype = crate::iterator::builtin_iterator_prototype(
        env,
        crate::iterator::BuiltinIteratorKind::RegExpString,
    );
    let iterator = ObjectRef::with_prototype(HashMap::new(), prototype, env.realm().atoms());
    iterator.set_regexp_string_iterator_slots(RegExpStringIteratorSlots {
        regexp: matcher,
        string: input,
        global,
        unicode,
        done: false,
    });
    Ok(Value::Object(iterator))
}

pub(crate) fn native_regexp_string_iterator_next(
    this_value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let Value::Object(iterator) = this_value else {
        return Err(RuntimeError {
            thrown: None,
            message: "RegExp String iterator next called on non-object".to_owned(),
        });
    };
    let Some(slots) = iterator.regexp_string_iterator_slots() else {
        return Err(RuntimeError {
            thrown: None,
            message: "RegExp String iterator is missing internal state".to_owned(),
        });
    };
    if slots.done {
        return Ok(iterator_result(Value::Undefined, true, env.realm().atoms()));
    }

    let result = regexp_exec(slots.regexp.clone(), &slots.string, env)?;
    if matches!(result, Value::Null) {
        iterator.mark_regexp_string_iterator_done();
        return Ok(iterator_result(Value::Undefined, true, env.realm().atoms()));
    }

    let match_result = ensure_exec_result_object(result)?;
    if !slots.global {
        iterator.mark_regexp_string_iterator_done();
        return Ok(iterator_result(match_result, false, env.realm().atoms()));
    }

    let match_string = match_result_value(match_result.clone(), env)?;
    if match_string.is_empty() {
        let last_index =
            to_length_with_env(property_value(slots.regexp.clone(), "lastIndex", env)?, env)?;
        let next_index = advance_string_index(&slots.string, last_index, slots.unicode);
        set_last_index(slots.regexp, Value::Number(next_index as f64), env)?;
    }
    Ok(iterator_result(match_result, false, env.realm().atoms()))
}

fn regexp_exec(
    regexp: Value,
    input: &JsString,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let exec = property_value(regexp.clone(), "exec", env)?;
    if !matches!(exec, Value::Function(_)) {
        return super::native_regexp_prototype_exec(regexp, &[Value::String(input.clone())], env);
    }
    call_function(exec, regexp, vec![Value::String(input.clone())], env, false)
}

fn ensure_exec_result_object(value: Value) -> Result<Value, RuntimeError> {
    if is_object_value(&value)
        && !matches!(&value, Value::Object(object) if symbol::is_symbol_primitive(object))
    {
        Ok(value)
    } else {
        Err(RuntimeError {
            thrown: None,
            message: "TypeError: RegExp exec must return an object or null".to_owned(),
        })
    }
}

fn match_result_value(
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<JsString, RuntimeError> {
    to_js_string_value_with_env(property_value(value, "0", env)?, env)
}

fn set_last_index(
    receiver: Value,
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<(), RuntimeError> {
    if reflect::ordinary_set(
        receiver.clone(),
        &PropertyKey::String("lastIndex".to_owned()),
        value,
        receiver,
        env,
    )? {
        Ok(())
    } else {
        Err(RuntimeError {
            thrown: None,
            message: "TypeError: RegExp.prototype[Symbol.matchAll] cannot set lastIndex".to_owned(),
        })
    }
}

fn advance_string_index(input: &JsString, index: usize, unicode: bool) -> usize {
    crate::string::advance_js_string_index(input, index, unicode)
}

fn iterator_result(value: Value, done: bool, domain: &crate::property::atom::AtomDomain) -> Value {
    let properties = vec![
        ("value".to_owned(), value),
        ("done".to_owned(), Value::Boolean(done)),
    ];
    Value::Object(ObjectRef::new_ordered(properties, domain))
}

fn is_object_value(value: &Value) -> bool {
    matches!(
        value,
        Value::Object(_) | Value::Array(_) | Value::Function(_) | Value::Map(_) | Value::Set(_)
    )
}
