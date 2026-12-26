use crate::conversion::arg;
use crate::string::{
    advance_js_string_index, checked_string_length, push_substitution, substitution_length,
};
use crate::value::JsStringBuilder;
use crate::{
    JsString, ObjectRef, RuntimeError, Value, call_function, property_value,
    to_js_string_value_with_env, to_js_string_with_env, to_length_with_env,
};

pub(crate) fn native_regexp_prototype_replace(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    if !this_value.is_object() {
        return Err(RuntimeError::type_error(
            "RegExp.prototype[Symbol.replace] requires an object receiver",
        ));
    }

    let input = to_js_string_value_with_env(arg(argument_values, 0), env)?;
    let replace_value = arg(argument_values, 1);
    let replacement = if crate::function::is_callable_value(&replace_value) {
        Replacement::Function(Box::new(replace_value))
    } else {
        Replacement::String(to_js_string_with_env(replace_value, env)?)
    };

    if let Some((object, source, flags)) = super::unmodified_native_regexp(&this_value, env) {
        let global = flags.contains_ascii(b'g');
        let unicode = flags.contains_ascii(b'u') || flags.contains_ascii(b'v');
        if global {
            super::regexp_set_last_index_object(&object, 0, env)?;
        }
        let matches = prepared_native_matches(
            &this_value,
            &object,
            &source,
            &flags,
            &input,
            global,
            unicode,
            env,
        )?;
        return replace_matches(input, matches, replacement, env);
    }

    let flags = to_js_string_with_env(property_value(this_value.clone(), "flags", env)?, env)?;
    let global = flags.contains_ascii(b'g');
    let unicode = flags.contains_ascii(b'u') || flags.contains_ascii(b'v');
    if global {
        super::exec::set_last_index(this_value.clone(), Value::number(0.0), "replace", env)?;
    }

    let matches = collect_matches(this_value, &input, global, unicode, env)?;
    replace_matches(input, matches, replacement, env)
}

enum Replacement {
    Function(Box<Value>),
    String(JsString),
}

struct MatchRecord {
    start: usize,
    end: usize,
    matched: JsString,
    captures: Vec<Value>,
    groups: Value,
}

fn collect_matches(
    regexp: Value,
    input: &JsString,
    global: bool,
    unicode: bool,
    env: &mut crate::context::Context<'_>,
) -> Result<Vec<MatchRecord>, RuntimeError> {
    let mut matches = Vec::new();
    loop {
        let exec_result = super::exec::regexp_exec(regexp.clone(), input, env)?;
        if matches!(exec_result.view(), crate::ValueView::Null) {
            break;
        }
        let match_record = match_record(exec_result, input, env)?;
        let empty = match_record.matched.is_empty();
        matches.push(match_record);
        if !global {
            break;
        }
        if empty {
            let last_index =
                to_length_with_env(property_value(regexp.clone(), "lastIndex", env)?, env)?;
            let next_index = advance_js_string_index(input, last_index, unicode);
            super::exec::set_last_index(
                regexp.clone(),
                Value::number(next_index as f64),
                "replace",
                env,
            )?;
        }
    }
    Ok(matches)
}

fn native_match_record(
    input: &JsString,
    match_result: &super::vm::RegexpMatch,
    program: &super::bytecode::CompiledRegexp,
    domain: &crate::property::atom::AtomDomain,
) -> MatchRecord {
    let matched = input.slice_units(match_result.start, match_result.end);
    let captures = match_result
        .captures
        .iter()
        .map(|capture| {
            capture
                .map(|(s, e)| Value::string(input.slice_units(s, e)))
                .unwrap_or(Value::undefined())
        })
        .collect();
    let groups =
        super::regexp_groups_object(input, &match_result.captures, program.group_names(), domain);
    MatchRecord {
        start: match_result.start,
        end: match_result.end,
        matched,
        captures,
        groups,
    }
}

#[allow(clippy::too_many_arguments)]
fn prepared_native_matches(
    regexp: &Value,
    object: &ObjectRef,
    source: &JsString,
    flags: &JsString,
    input: &JsString,
    global: bool,
    unicode: bool,
    env: &mut crate::context::Context<'_>,
) -> Result<Vec<MatchRecord>, RuntimeError> {
    let compile_flags = super::bytecode::RegExpFlags::new(
        flags.contains_ascii(b'i'),
        flags.contains_ascii(b'm'),
        flags.contains_ascii(b's'),
        flags.contains_ascii(b'u'),
        flags.contains_ascii(b'v'),
    );
    let sticky = flags.contains_ascii(b'y');
    let stack_window = env.runtime.stack_policy().active_stack_window();
    let (program, mut scratch) = {
        let mut cache = env.realm().regexp_programs().borrow_mut();
        let program = cache.program(source, compile_flags, stack_window)?;
        let scratch = cache.take_scratch();
        (program, scratch)
    };
    let mut matches = Vec::new();
    let loop_result: Result<(), RuntimeError> = (|| {
        let mut start = if !global {
            let last_index = super::regexp_last_index(regexp, env)?;
            if sticky { last_index } else { 0 }
        } else {
            0usize
        };
        loop {
            let match_result = super::vm::exec_match(
                &program,
                input,
                start,
                sticky,
                &mut scratch,
                Some(env.runtime.stack_policy.as_ref()),
            )?;
            let Some(match_result) = match_result else {
                if global || sticky {
                    super::regexp_set_last_index_object(object, 0, env)?;
                }
                break;
            };
            let match_end = match_result.end;
            if global || sticky {
                super::regexp_set_last_index_object(object, match_end, env)?;
            }
            let record = native_match_record(input, &match_result, &program, env.realm().atoms());
            let empty = record.matched.is_empty();
            matches.push(record);
            if !global {
                break;
            }
            start = if empty {
                let next_index = advance_js_string_index(input, match_end, unicode);
                super::regexp_set_last_index_object(object, next_index, env)?;
                next_index
            } else {
                match_end
            };
        }
        Ok(())
    })();
    env.realm()
        .regexp_programs()
        .borrow_mut()
        .put_scratch(scratch);
    loop_result?;
    Ok(matches)
}

fn match_record(
    exec_result: Value,
    input: &JsString,
    env: &mut crate::context::Context<'_>,
) -> Result<MatchRecord, RuntimeError> {
    let matched = to_js_string_with_env(property_value(exec_result.clone(), "0", env)?, env)?;
    let position = to_length_with_env(property_value(exec_result.clone(), "index", env)?, env)?
        .min(input.len_units());
    let length = to_length_with_env(property_value(exec_result.clone(), "length", env)?, env)?;
    let mut captures = Vec::new();
    for index in 1..length {
        let capture = property_value(exec_result.clone(), &index.to_string(), env)?;
        captures.push(match capture.into_owned() {
            crate::ValueOwned::Undefined => Value::undefined(),
            value => {
                let value = value.into_value();
                Value::string(to_js_string_with_env(value, env)?)
            }
        });
    }
    let groups = property_value(exec_result, "groups", env)?;
    Ok(MatchRecord {
        start: position,
        end: position + matched.len_units(),
        matched,
        captures,
        groups,
    })
}

fn replace_matches(
    input: JsString,
    matches: Vec<MatchRecord>,
    replacement: Replacement,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let input_len = input.len_units();
    let mut result = JsStringBuilder::with_capacity(input_len);
    let mut result_len = 0usize;
    let mut copied_until = 0usize;
    for match_record in matches {
        if match_record.start < copied_until {
            continue;
        }
        result_len =
            checked_string_length(result_len, match_record.start.saturating_sub(copied_until))?;
        result.push_slice(&input, copied_until, match_record.start.min(input_len));
        match &replacement {
            Replacement::Function(function) => {
                let text = functional_replacement(
                    (**function).clone(),
                    &match_record,
                    input.clone(),
                    env,
                )?;
                result_len = checked_string_length(result_len, text.len_units())?;
                result.push_js_string(&text);
            }
            Replacement::String(replacement) => {
                let named_captures = coerce_named_captures(match_record.groups.clone())?;
                if !replacement.contains_ascii(b'$') {
                    result_len = checked_string_length(result_len, replacement.len_units())?;
                    result.push_js_string(replacement);
                } else {
                    let has_named = !matches!(named_captures.view(), crate::ValueView::Undefined);
                    let static_len = substitution_length(
                        replacement,
                        &match_record.matched,
                        match_record.start,
                        input_len,
                        &match_record.captures,
                        has_named,
                    )?;
                    if let Some(added) = static_len {
                        result_len = checked_string_length(result_len, added)?;
                    }
                    let before = result.len_units();
                    push_substitution(
                        &mut result,
                        replacement,
                        &match_record.matched,
                        match_record.start,
                        &input,
                        &match_record.captures,
                        Some((&named_captures, env)),
                    )?;
                    if static_len.is_none() {
                        result_len =
                            checked_string_length(result_len, result.len_units() - before)?;
                    }
                }
            }
        }
        copied_until = match_record.end;
    }
    checked_string_length(result_len, input_len.saturating_sub(copied_until))?;
    result.push_slice(&input, copied_until.min(input_len), input_len);
    Ok(Value::string(result.finish()))
}

fn coerce_named_captures(groups: Value) -> Result<Value, RuntimeError> {
    if matches!(groups.view(), crate::ValueView::Null) {
        return Err(RuntimeError::type_error(
            "Cannot convert null named captures to object",
        ));
    }
    Ok(groups)
}

fn functional_replacement(
    function: Value,
    match_record: &MatchRecord,
    input: JsString,
    env: &mut crate::context::Context<'_>,
) -> Result<JsString, RuntimeError> {
    let mut arguments = Vec::with_capacity(4 + match_record.captures.len());
    arguments.push(Value::string(match_record.matched.clone()));
    arguments.extend(match_record.captures.iter().cloned());
    arguments.push(Value::number(match_record.start as f64));
    arguments.push(Value::string(input));
    if !matches!(match_record.groups.view(), crate::ValueView::Undefined) {
        arguments.push(match_record.groups.clone());
    }
    let value = call_function(function, Value::undefined(), arguments, env, false)?;
    to_js_string_with_env(value, env)
}
