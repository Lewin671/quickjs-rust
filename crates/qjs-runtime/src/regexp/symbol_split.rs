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
    let limit_arg = argument_values
        .get(1)
        .cloned()
        .unwrap_or(Value::undefined());
    let limit_is_pure_primitive = matches!(
        limit_arg.view(),
        crate::ValueView::Undefined
            | crate::ValueView::Null
            | crate::ValueView::Boolean(_)
            | crate::ValueView::Number(_)
            | crate::ValueView::String(_)
    );
    if limit_is_pure_primitive
        && let Some((_object, source, flags)) = super::unmodified_native_regexp(&this_value, env)
    {
        let limit = split_limit(limit_arg, env)?;
        return fast_native_split(&source, &flags, &input, limit, env);
    }

    let (splitter, unicode_matching) = split_regexp_clone(this_value, env)?;
    let limit = split_limit(limit_arg, env)?;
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

fn fast_native_split(
    source: &JsString,
    flags: &JsString,
    input: &JsString,
    limit: usize,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let mut parts = Vec::new();
    if limit == 0 {
        return Ok(Value::array(ArrayRef::new(env.realm(), parts)));
    }

    let unicode = flags.contains_ascii(b'u') || flags.contains_ascii(b'v');
    let compile_flags = super::bytecode::RegExpFlags::new(
        flags.contains_ascii(b'i'),
        flags.contains_ascii(b'm'),
        flags.contains_ascii(b's'),
        flags.contains_ascii(b'u'),
        flags.contains_ascii(b'v'),
    );
    let (program, mut scratch) = {
        let mut cache = env.realm().regexp_programs().borrow_mut();
        let program = cache.program(source, compile_flags)?;
        let scratch = cache.take_scratch();
        (program, scratch)
    };

    let input_len = input.len_units();
    let stack_policy = Some(env.runtime.stack_policy.as_ref());
    let loop_result: Result<(), RuntimeError> = (|| {
        if input_len == 0 {
            if super::vm::exec_test(&program, input, 0, true, &mut scratch, stack_policy)?.is_none()
            {
                parts.push(Value::string(JsString::default()));
            }
            return Ok(());
        }

        let mut segment_start = 0usize;
        let mut search_index = 0usize;
        if program.capture_count == 0 {
            while search_index < input_len {
                let Some((match_start, match_end)) = super::vm::exec_test(
                    &program,
                    input,
                    search_index,
                    false,
                    &mut scratch,
                    stack_policy,
                )?
                else {
                    break;
                };
                if match_start == input_len {
                    break;
                }
                if match_end == segment_start {
                    search_index = advance_js_string_index(input, match_start, unicode);
                    continue;
                }
                parts.push(Value::string(input.slice_units(segment_start, match_start)));
                if parts.len() == limit {
                    return Ok(());
                }
                segment_start = match_end;
                search_index = match_end;
            }
        } else {
            while search_index < input_len {
                let Some(match_result) = super::vm::exec_match(
                    &program,
                    input,
                    search_index,
                    false,
                    &mut scratch,
                    stack_policy,
                )?
                else {
                    break;
                };
                if match_result.start == input_len {
                    break;
                }
                if match_result.end == segment_start {
                    search_index = advance_js_string_index(input, match_result.start, unicode);
                    continue;
                }
                parts.push(Value::string(
                    input.slice_units(segment_start, match_result.start),
                ));
                if parts.len() == limit {
                    return Ok(());
                }
                for capture in &match_result.captures {
                    let val = capture
                        .map(|(s, e)| Value::string(input.slice_units(s, e)))
                        .unwrap_or(Value::undefined());
                    parts.push(val);
                    if parts.len() == limit {
                        return Ok(());
                    }
                }
                segment_start = match_result.end;
                search_index = match_result.end;
            }
        }
        parts.push(Value::string(input.slice_units(segment_start, input_len)));
        Ok(())
    })();

    env.realm()
        .regexp_programs()
        .borrow_mut()
        .put_scratch(scratch);
    loop_result?;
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
