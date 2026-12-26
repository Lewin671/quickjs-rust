use std::collections::HashMap;

use crate::conversion::arg;
use crate::{
    JsString, ObjectRef, RuntimeError, Value, construct_function, property_value,
    to_js_string_value_with_env, to_js_string_with_env, to_length_with_env,
    value::RegExpStringIteratorSlots,
};

pub(crate) fn native_regexp_prototype_match_all(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    if !this_value.is_object() {
        return Err(RuntimeError::msg(
            "RegExp.prototype[Symbol.matchAll] requires an object receiver",
        ));
    }

    let input = to_js_string_value_with_env(arg(argument_values, 0), env)?;
    let constructor = super::regexp_species_constructor(this_value.clone(), env)?;
    let flags = to_js_string_with_env(property_value(this_value.clone(), "flags", env)?, env)?;
    let global = flags.contains_ascii(b'g');
    let unicode = flags.contains_ascii(b'u') || flags.contains_ascii(b'v');
    let matcher = construct_function(
        constructor.clone(),
        constructor,
        vec![this_value.clone(), Value::string(flags)],
        env,
    )?;
    let last_index = to_length_with_env(property_value(this_value, "lastIndex", env)?, env)?;
    super::exec::set_last_index(
        matcher.clone(),
        Value::number(last_index as f64),
        "matchAll",
        env,
    )?;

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
    Ok(Value::object(iterator))
}

pub(crate) fn native_regexp_string_iterator_next(
    this_value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let crate::ValueOwned::Object(iterator) = this_value.into_owned() else {
        return Err(RuntimeError::msg(
            "RegExp String iterator next called on non-object",
        ));
    };
    let Some(slots) = iterator.regexp_string_iterator_slots() else {
        return Err(RuntimeError::msg(
            "RegExp String iterator is missing internal state",
        ));
    };
    if slots.done {
        return Ok(iterator_result(
            Value::undefined(),
            true,
            env.realm().atoms(),
        ));
    }

    let match_result = super::exec::regexp_exec(slots.regexp.clone(), &slots.string, env)?;
    if matches!(match_result.view(), crate::ValueView::Null) {
        iterator.mark_regexp_string_iterator_done();
        return Ok(iterator_result(
            Value::undefined(),
            true,
            env.realm().atoms(),
        ));
    }

    if !slots.global {
        iterator.mark_regexp_string_iterator_done();
        return Ok(iterator_result(match_result, false, env.realm().atoms()));
    }

    let match_string = match_result_value(match_result.clone(), env)?;
    if match_string.is_empty() {
        let last_index =
            to_length_with_env(property_value(slots.regexp.clone(), "lastIndex", env)?, env)?;
        let next_index =
            crate::string::advance_js_string_index(&slots.string, last_index, slots.unicode);
        super::exec::set_last_index(
            slots.regexp,
            Value::number(next_index as f64),
            "matchAll",
            env,
        )?;
    }
    Ok(iterator_result(match_result, false, env.realm().atoms()))
}

fn match_result_value(
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<JsString, RuntimeError> {
    to_js_string_value_with_env(property_value(value, "0", env)?, env)
}

fn iterator_result(value: Value, done: bool, domain: &crate::property::atom::AtomDomain) -> Value {
    let properties = vec![
        ("value".to_owned(), value),
        ("done".to_owned(), Value::boolean(done)),
    ];
    Value::object(ObjectRef::new_ordered(properties, domain))
}
