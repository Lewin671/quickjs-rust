use crate::string::advance_js_string_index;
use crate::value::JsStringBuilder;
use crate::{
    ArrayRef, Function, JsString, NativeFunction, ObjectRef, Property, PropertyKey, RuntimeError,
    Value, call_function, construct_function, property_value, reflect, symbol,
    to_js_string_with_env, to_length_with_env, to_number_with_env, to_uint32_number,
    to_uint32_with_env,
};

pub(crate) fn install_regexp_prototype_split(
    env: &crate::context::Context<'_>,
    prototype: &ObjectRef,
) {
    if let Some(symbol) = symbol::split_symbol(env) {
        prototype.define_symbol_property(
            symbol,
            Property::non_enumerable(Value::function(Function::new_native(
                Some("[Symbol.split]"),
                2,
                NativeFunction::RegExpPrototypeSplit,
                false,
                env.realm(),
            ))),
        );
    }
}

pub(crate) fn native_regexp_prototype_split(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    if !is_object_value(&this_value) {
        return Err(RuntimeError {
            thrown: None,
            message: "RegExp.prototype[Symbol.split] requires an object receiver".to_owned(),
        });
    }

    let input = crate::to_js_string_value_with_env(
        argument_values
            .first()
            .cloned()
            .unwrap_or(Value::undefined()),
        env,
    )?;
    let (splitter, unicode_matching) = split_regexp_clone(this_value, env)?;
    let limit = split_limit(
        argument_values
            .get(1)
            .cloned()
            .unwrap_or(Value::undefined()),
        env,
    )?;
    let mut parts = Vec::new();
    if limit == 0 {
        return Ok(Value::array(ArrayRef::new(env.realm(), parts)));
    }

    let input_len = input.len_units();
    if input_len == 0 {
        set_last_index(splitter.clone(), Value::number(0.0), env)?;
        let result = regexp_exec(splitter, &input, env)?;
        if matches!(result.view(), crate::ValueView::Null) {
            parts.push(Value::string(JsString::default()));
        } else {
            ensure_exec_result_object(result)?;
        }
        return Ok(Value::array(ArrayRef::new(env.realm(), parts)));
    }

    let mut segment_start = 0usize;
    let mut search_index = 0usize;
    while search_index < input_len {
        set_last_index(splitter.clone(), Value::number(search_index as f64), env)?;
        let result = regexp_exec(splitter.clone(), &input, env)?;
        if matches!(result.view(), crate::ValueView::Null) {
            search_index = advance_js_string_index(&input, search_index, unicode_matching);
            continue;
        }

        let match_result = ensure_exec_result_object(result)?;
        let match_end = regexp_last_index(splitter.clone(), env)?.min(input_len);
        if match_end == segment_start {
            search_index = advance_js_string_index(&input, search_index, unicode_matching);
            continue;
        }

        parts.push(Value::string(
            input.slice_units(segment_start, search_index),
        ));
        if parts.len() == limit {
            return Ok(Value::array(ArrayRef::new(env.realm(), parts)));
        }

        append_captures(match_result, &mut parts, limit, env)?;
        if parts.len() == limit {
            return Ok(Value::array(ArrayRef::new(env.realm(), parts)));
        }

        segment_start = match_end;
        search_index = match_end;
    }

    parts.push(Value::string(input.slice_units(segment_start, input_len)));
    Ok(Value::array(ArrayRef::new(env.realm(), parts)))
}

fn split_regexp_clone(
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<(Value, bool), RuntimeError> {
    let constructor = super::regexp_species_constructor(value.clone(), env)?;
    let _ = super::regexp_is_regexp_with_env(value.clone(), env)?;
    let flags = to_js_string_with_env(property_value(value.clone(), "flags", env)?, env)?;
    let unicode_matching = flags.contains_ascii(b'u') || flags.contains_ascii(b'v');
    let split_flags = if flags.contains_ascii(b'y') {
        flags
    } else {
        let mut builder = JsStringBuilder::with_capacity(flags.len_units() + 1);
        builder.push_js_string(&flags);
        builder.push_ascii_byte(b'y');
        builder.finish()
    };
    let splitter = construct_function(
        constructor.clone(),
        constructor,
        vec![value, Value::string(split_flags)],
        env,
    )?;
    Ok((splitter, unicode_matching))
}

fn regexp_exec(
    splitter: Value,
    input: &JsString,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let exec = property_value(splitter.clone(), "exec", env)?;
    call_function(
        exec,
        splitter,
        vec![Value::string(input.clone())],
        env,
        false,
    )
}

fn append_captures(
    result: Value,
    parts: &mut Vec<Value>,
    limit: usize,
    env: &mut crate::context::Context<'_>,
) -> Result<(), RuntimeError> {
    let length = to_length_with_env(property_value(result.clone(), "length", env)?, env)?;
    for index in 1..length {
        parts.push(property_value(result.clone(), &index.to_string(), env)?);
        if parts.len() == limit {
            break;
        }
    }
    Ok(())
}

fn ensure_exec_result_object(value: Value) -> Result<Value, RuntimeError> {
    if is_object_value(&value) {
        Ok(value)
    } else {
        Err(RuntimeError {
            thrown: None,
            message: "TypeError: RegExp exec must return an object or null".to_owned(),
        })
    }
}

fn regexp_last_index(
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<usize, RuntimeError> {
    to_length_with_env(property_value(value, "lastIndex", env)?, env)
}

fn split_limit(value: Value, env: &mut crate::context::Context<'_>) -> Result<usize, RuntimeError> {
    if matches!(value.view(), crate::ValueView::Undefined) {
        return Ok(u32::MAX as usize);
    }
    match value.into_owned() {
        value @ (crate::ValueOwned::Object(_)
        | crate::ValueOwned::Function(_)
        | crate::ValueOwned::Array(_)) => {
            Ok(to_uint32_number(to_number_with_env(value.into_value(), env)?) as usize)
        }
        value => {
            let value = value.into_value();
            Ok(to_uint32_with_env(value, env)? as usize)
        }
    }
}

fn set_last_index(
    receiver: Value,
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<(), RuntimeError> {
    if reflect::ordinary_set(
        receiver.clone(),
        &PropertyKey::String(JsString::from("lastIndex")),
        value,
        receiver,
        env,
    )? {
        Ok(())
    } else {
        Err(RuntimeError {
            thrown: None,
            message: "TypeError: RegExp.prototype[Symbol.split] cannot set lastIndex".to_owned(),
        })
    }
}

fn is_object_value(value: &Value) -> bool {
    matches!(
        value.view(),
        crate::ValueView::Object(object) if !symbol::is_symbol_primitive(object)
    ) || matches!(
        value.view(),
        crate::ValueView::Array(_)
            | crate::ValueView::Function(_)
            | crate::ValueView::Map(_)
            | crate::ValueView::Set(_)
    )
}
