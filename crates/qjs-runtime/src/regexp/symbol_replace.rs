use crate::string::advance_js_string_index;
use crate::value::{JsStringBuilder, StringUnits};
use crate::{
    Function, JsString, NativeFunction, ObjectRef, Property, PropertyKey, RuntimeError, Value,
    call_function, property_value, property_value_key, reflect, symbol,
    to_js_string_value_with_env, to_js_string_with_env, to_length_with_env,
};

const MAX_STRING_LENGTH: usize = (1 << 30) - 1;

pub(crate) fn install_regexp_prototype_replace(
    env: &crate::context::Context<'_>,
    prototype: &ObjectRef,
) {
    if let Some(symbol) = symbol::replace_symbol(env) {
        prototype.define_symbol_property(
            symbol,
            Property::non_enumerable(Value::function(Function::new_native(
                Some("[Symbol.replace]"),
                2,
                NativeFunction::RegExpPrototypeReplace,
                false,
                env.realm(),
            ))),
        );
    }
}

pub(crate) fn native_regexp_prototype_replace(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    if !is_object_value(&this_value) {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: RegExp.prototype[Symbol.replace] requires an object receiver"
                .to_owned(),
        });
    }

    let input = to_js_string_value_with_env(
        argument_values
            .first()
            .cloned()
            .unwrap_or(Value::undefined()),
        env,
    )?;
    let replace_value = argument_values
        .get(1)
        .cloned()
        .unwrap_or(Value::undefined());
    let replacement = if matches!(replace_value.view(), crate::ValueView::Function(_)) {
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
        set_last_index(this_value.clone(), Value::number(0.0), env)?;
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
        let exec_result = regexp_exec(regexp.clone(), input, env)?;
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
            set_last_index(regexp.clone(), Value::number(next_index as f64), env)?;
        }
    }
    Ok(matches)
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
    let (program, mut scratch) = {
        let mut cache = env.realm().regexp_programs().borrow_mut();
        let program = cache.program(source, compile_flags)?;
        let scratch = cache.take_scratch();
        (program, scratch)
    };
    let mut matches = Vec::new();
    let loop_result: Result<(), RuntimeError> = (|| {
        if !global {
            let last_index = super::regexp_last_index(regexp, env)?;
            let start = if sticky { last_index } else { 0 };
            let match_result = super::vm::exec_match(
                &program,
                input,
                start,
                sticky,
                &mut scratch,
                Some(env.runtime.stack_policy.as_ref()),
            )?;
            let Some(match_result) = match_result else {
                if sticky {
                    super::regexp_set_last_index_object(object, 0, env)?;
                }
                return Ok(());
            };
            if sticky {
                super::regexp_set_last_index_object(object, match_result.end, env)?;
            }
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
            let groups = super::regexp_groups_object(
                input,
                &match_result.captures,
                program.group_names(),
                env.realm().atoms(),
            );
            matches.push(MatchRecord {
                start: match_result.start,
                end: match_result.end,
                matched,
                captures,
                groups,
            });
            return Ok(());
        }

        let mut start = 0usize;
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
                super::regexp_set_last_index_object(object, 0, env)?;
                break;
            };

            let match_start = match_result.start;
            let match_end = match_result.end;
            super::regexp_set_last_index_object(object, match_end, env)?;

            let matched = input.slice_units(match_start, match_end);
            let captures = match_result
                .captures
                .iter()
                .map(|capture| {
                    capture
                        .map(|(s, e)| Value::string(input.slice_units(s, e)))
                        .unwrap_or(Value::undefined())
                })
                .collect();
            let groups = super::regexp_groups_object(
                input,
                &match_result.captures,
                program.group_names(),
                env.realm().atoms(),
            );
            let empty = matched.is_empty();
            matches.push(MatchRecord {
                start: match_start,
                end: match_end,
                matched,
                captures,
                groups,
            });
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

fn regexp_exec(
    regexp: Value,
    input: &JsString,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let exec = property_value(regexp.clone(), "exec", env)?;
    if !matches!(exec.view(), crate::ValueView::Function(_)) {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: RegExp exec method is not callable".to_owned(),
        });
    }
    let result = call_function(exec, regexp, vec![Value::string(input.clone())], env, false)?;
    if matches!(result.view(), crate::ValueView::Null) || is_object_value(&result) {
        Ok(result)
    } else {
        Err(RuntimeError {
            thrown: None,
            message: "TypeError: RegExp exec must return an object or null".to_owned(),
        })
    }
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
    let replacement_is_function = matches!(&replacement, Replacement::Function(_));
    let mut copied_until = 0usize;
    for match_record in matches {
        if match_record.start < copied_until {
            continue;
        }
        result_len =
            checked_string_length(result_len, match_record.start.saturating_sub(copied_until))?;
        result.push_slice(&input, copied_until, match_record.start.min(input_len));
        let replacement_string = match &replacement {
            Replacement::Function(function) => {
                functional_replacement((**function).clone(), &match_record, input.clone(), env)?
            }
            Replacement::String(replacement) => {
                let named_captures = coerce_named_captures(match_record.groups.clone())?;
                let replacement_length = substitution_length(
                    replacement,
                    &match_record.matched,
                    match_record.start,
                    input_len,
                    &match_record.captures,
                    &named_captures,
                );
                if let Some(length) = replacement_length {
                    result_len = checked_string_length(result_len, length)?;
                }
                let substitution = get_substitution(
                    replacement,
                    &match_record.matched,
                    match_record.start,
                    &input,
                    &match_record.captures,
                    &named_captures,
                    env,
                )?;
                if replacement_length.is_none() {
                    result_len = checked_string_length(result_len, substitution.len_units())?;
                }
                substitution
            }
        };
        if replacement_is_function {
            result_len = checked_string_length(result_len, replacement_string.len_units())?;
        }
        result.push_js_string(&replacement_string);
        copied_until = match_record.end;
    }
    checked_string_length(result_len, input_len.saturating_sub(copied_until))?;
    result.push_slice(&input, copied_until.min(input_len), input_len);
    Ok(Value::string(result.finish()))
}

fn checked_string_length(current: usize, added: usize) -> Result<usize, RuntimeError> {
    let length = current
        .checked_add(added)
        .ok_or_else(invalid_string_length)?;
    if length > MAX_STRING_LENGTH {
        return Err(invalid_string_length());
    }
    Ok(length)
}

fn invalid_string_length() -> RuntimeError {
    RuntimeError {
        thrown: None,
        message: "RangeError: invalid string length".to_owned(),
    }
}

fn coerce_named_captures(groups: Value) -> Result<Value, RuntimeError> {
    if matches!(groups.view(), crate::ValueView::Null) {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: Cannot convert null named captures to object".to_owned(),
        });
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

#[allow(clippy::too_many_arguments)]
fn get_substitution(
    replacement: &JsString,
    matched: &JsString,
    position: usize,
    input: &JsString,
    captures: &[Value],
    named_captures: &Value,
    env: &mut crate::context::Context<'_>,
) -> Result<JsString, RuntimeError> {
    let units = replacement.units();
    let len = units.len();
    let input_len = input.len_units();
    let mut result = JsStringBuilder::with_capacity(len);
    let mut index = 0;
    while index < len {
        let unit = units.unit_at(index).expect("index < len");
        index += 1;
        if unit != u16::from(b'$') {
            result.push_unit(unit);
            continue;
        }
        let Some(next) = units.unit_at(index) else {
            result.push_ascii_byte(b'$');
            break;
        };
        index += 1;
        match next {
            0x0024 => result.push_ascii_byte(b'$'),
            0x0026 => result.push_js_string(matched),
            0x0060 => result.push_slice(input, 0, position.min(input_len)),
            0x0027 => result.push_slice(
                input,
                (position + matched.len_units()).min(input_len),
                input_len,
            ),
            0x0030..=0x0039 => {
                index =
                    substitute_capture(&mut result, units, index, captures, (next - 0x0030) as u8);
            }
            0x003C if !matches!(named_captures.view(), crate::ValueView::Undefined) => {
                index =
                    substitute_named_capture(&mut result, replacement, index, named_captures, env)?;
            }
            _ => {
                result.push_ascii_byte(b'$');
                result.push_unit(next);
            }
        }
    }
    Ok(result.finish())
}

fn substitution_length(
    replacement: &JsString,
    matched: &JsString,
    position: usize,
    input_len: usize,
    captures: &[Value],
    named_captures: &Value,
) -> Option<usize> {
    let units = replacement.units();
    let len = units.len();
    let mut length = 0usize;
    let matched_len = matched.len_units();
    let suffix_len = input_len.saturating_sub(position + matched_len);
    let capture_lengths: Vec<_> = captures
        .iter()
        .map(|capture| match capture.view() {
            crate::ValueView::String(capture) => capture.len_units(),
            _ => 0,
        })
        .collect();
    let mut index = 0;
    while index < len {
        let unit = units.unit_at(index).expect("index < len");
        index += 1;
        if unit != u16::from(b'$') {
            length = length.checked_add(1)?;
            continue;
        }
        let Some(next) = units.unit_at(index) else {
            length = length.checked_add(1)?;
            break;
        };
        index += 1;
        match next {
            0x0024 => length = length.checked_add(1)?,
            0x0026 => length = length.checked_add(matched_len)?,
            0x0060 => length = length.checked_add(position.min(input_len))?,
            0x0027 => length = length.checked_add(suffix_len)?,
            0x0030..=0x0039 => {
                let (added, next_index) = capture_substitution_length(
                    units,
                    index,
                    &capture_lengths,
                    (next - 0x0030) as usize,
                )?;
                index = next_index;
                length = length.checked_add(added)?;
            }
            0x003C if !matches!(named_captures.view(), crate::ValueView::Undefined) => return None,
            _ => length = length.checked_add(2)?,
        }
    }
    Some(length)
}

fn capture_substitution_length(
    units: StringUnits<'_>,
    index: usize,
    capture_lengths: &[usize],
    first: usize,
) -> Option<(usize, usize)> {
    if let Some(second_unit) = units
        .unit_at(index)
        .filter(|&u| (0x0030..=0x0039).contains(&u))
    {
        let second = (second_unit - 0x0030) as usize;
        let two_digit = first * 10 + second;
        if (1..=capture_lengths.len()).contains(&two_digit) {
            return capture_lengths
                .get(two_digit - 1)
                .copied()
                .map(|len| (len, index + 1));
        }
        if first == 0 {
            return Some((3, index + 1));
        }
    }
    if (1..=capture_lengths.len()).contains(&first) {
        capture_lengths
            .get(first - 1)
            .copied()
            .map(|len| (len, index))
    } else {
        Some((2, index))
    }
}

fn substitute_named_capture(
    result: &mut JsStringBuilder,
    replacement: &JsString,
    start: usize,
    named_captures: &Value,
    env: &mut crate::context::Context<'_>,
) -> Result<usize, RuntimeError> {
    let units = replacement.units();
    let len = units.len();
    let mut cursor = start;
    while cursor < len {
        if units.unit_at(cursor) == Some(u16::from(b'>')) {
            let name = replacement.slice_units(start, cursor);
            let capture =
                property_value_key(named_captures.clone(), &PropertyKey::String(name), env)?;
            if !matches!(capture.view(), crate::ValueView::Undefined) {
                result.push_js_string(&to_js_string_with_env(capture, env)?);
            }
            return Ok(cursor + 1);
        }
        cursor += 1;
    }
    result.push_str("$<");
    result.push_slice(replacement, start, len);
    Ok(len)
}

fn substitute_capture(
    result: &mut JsStringBuilder,
    units: StringUnits<'_>,
    index: usize,
    captures: &[Value],
    first_digit: u8,
) -> usize {
    let first = usize::from(first_digit);
    if let Some(second_unit) = units
        .unit_at(index)
        .filter(|&u| (0x0030..=0x0039).contains(&u))
    {
        let second = (second_unit - 0x0030) as usize;
        let two_digit = first * 10 + second;
        if (1..=captures.len()).contains(&two_digit) {
            push_capture(result, captures, two_digit);
            return index + 1;
        }
        if first == 0 {
            result.push_ascii_byte(b'$');
            result.push_ascii_byte(b'0' + first_digit);
            result.push_ascii_byte(b'0' + (second as u8));
            return index + 1;
        }
    }
    if (1..=captures.len()).contains(&first) {
        push_capture(result, captures, first);
    } else {
        result.push_ascii_byte(b'$');
        result.push_ascii_byte(b'0' + first_digit);
    }
    index
}

fn push_capture(result: &mut JsStringBuilder, captures: &[Value], index: usize) {
    if let Some(crate::ValueView::String(capture)) =
        captures.get(index - 1).as_ref().map(|v| v.view())
    {
        result.push_js_string(capture);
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
            message: "TypeError: RegExp.prototype[Symbol.replace] cannot set lastIndex".to_owned(),
        })
    }
}

fn is_object_value(value: &Value) -> bool {
    matches!(
        value.view(),
        crate::ValueView::Object(_)
            | crate::ValueView::Array(_)
            | crate::ValueView::Function(_)
            | crate::ValueView::Map(_)
            | crate::ValueView::Set(_)
    )
}
