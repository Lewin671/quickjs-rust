//! String sequence operations (`concat`, `repeat`, `slice`, `substring`,
//! `substr`, `split`) operating directly on UTF-16 code-unit coordinates.

use crate::JsString;
use crate::{
    ArrayRef, PropertyKey, RuntimeError, Value, call_function, property_value, property_value_key,
    regexp, symbol, to_js_string_with_env, to_number_with_env, to_uint32_number,
    to_uint32_with_env,
};

use super::super::indexing::{string_slice_index, string_substring_index, this_js_string_value};
use super::MAX_STRING_LENGTH;

pub(crate) fn native_string_prototype_concat(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let mut result = this_js_string_value(this_value, env)?;
    for value in argument_values.iter().cloned() {
        let suffix = to_js_string_with_env(value, env)?;
        if result
            .len_units()
            .checked_add(suffix.len_units())
            .is_none_or(|len| len > MAX_STRING_LENGTH)
        {
            return Err(RuntimeError {
                thrown: None,
                message: "RangeError: invalid string length".to_owned(),
            });
        }
        result.append_in_place(&suffix);
    }
    Ok(Value::string(result))
}

pub(crate) fn native_string_prototype_repeat(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let value = this_js_string_value(this_value, env)?;
    let raw_count = to_number_with_env(
        argument_values
            .first()
            .cloned()
            .unwrap_or(Value::undefined()),
        env,
    )?;
    let count = if raw_count.is_nan() {
        0.0
    } else {
        raw_count.trunc()
    };
    if count.is_infinite() || count < 0.0 {
        return Err(RuntimeError {
            thrown: None,
            message: "RangeError: repeat count must be a finite non-negative number".to_owned(),
        });
    }
    if count == 0.0 || value.is_empty() {
        return Ok(Value::string(JsString::default()));
    }
    if count > MAX_STRING_LENGTH as f64 {
        return Err(RuntimeError {
            thrown: None,
            message: "RangeError: invalid string length".to_owned(),
        });
    }

    let count = count as usize;
    let too_long = value
        .len_units()
        .checked_mul(count)
        .is_none_or(|len| len > MAX_STRING_LENGTH);
    if too_long {
        return Err(RuntimeError {
            thrown: None,
            message: "RangeError: invalid string length".to_owned(),
        });
    }
    Ok(Value::string(value.repeat_units(count)))
}

pub(crate) fn native_string_prototype_slice(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let value = this_js_string_value(this_value, env)?;
    let length = value.len_units();
    let start = string_slice_index(
        length,
        argument_values
            .first()
            .cloned()
            .unwrap_or(Value::undefined()),
        0,
        env,
    )?;
    let end = string_slice_index(
        length,
        argument_values
            .get(1)
            .cloned()
            .unwrap_or(Value::undefined()),
        length,
        env,
    )?;
    if end <= start {
        return Ok(Value::string(JsString::default()));
    }
    Ok(Value::string(value.slice_units(start, end)))
}

pub(crate) fn native_string_prototype_split(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let separator_value = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    let limit_value = argument_values
        .get(1)
        .cloned()
        .unwrap_or(Value::undefined());

    if matches!(
        this_value.view(),
        crate::ValueView::Null | crate::ValueView::Undefined
    ) {
        return Err(RuntimeError {
            thrown: None,
            message: "String.prototype method called on null or undefined".to_owned(),
        });
    }
    if !matches!(
        separator_value.view(),
        crate::ValueView::Null | crate::ValueView::Undefined
    ) {
        if let Some(splitter) = symbol_split_method(separator_value.clone(), env)? {
            return call_function(
                splitter,
                separator_value,
                vec![this_value, limit_value],
                env,
                false,
            );
        }
    }

    let value = this_js_string_value(this_value, env)?;
    let limit = string_split_limit(limit_value, env)?;

    if matches!(separator_value.view(), crate::ValueView::Undefined) {
        if limit == 0 {
            return Ok(Value::array(ArrayRef::new(env.realm(), Vec::new())));
        }
        return Ok(Value::array(ArrayRef::new(
            env.realm(),
            vec![Value::string(value)],
        )));
    }

    if regexp::regexp_is_regexp(&separator_value) {
        if limit == 0 {
            return Ok(Value::array(ArrayRef::new(env.realm(), Vec::new())));
        }
        return string_split_regexp(value, separator_value, limit, env);
    }

    let separator = to_js_string_with_env(separator_value, env)?;
    if limit == 0 {
        return Ok(Value::array(ArrayRef::new(env.realm(), Vec::new())));
    }
    Ok(Value::array(ArrayRef::new(
        env.realm(),
        super::search::split_code_units(&value, &separator, limit),
    )))
}

fn symbol_split_method(
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Option<Value>, RuntimeError> {
    if !is_object_value(&value) {
        return Ok(None);
    }
    let Some(split_symbol) = symbol::split_symbol(env) else {
        return Ok(None);
    };
    let key = PropertyKey::Symbol(split_symbol);
    let method = property_value_key(value, &key, env)?;
    if matches!(
        method.view(),
        crate::ValueView::Null | crate::ValueView::Undefined
    ) {
        return Ok(None);
    }
    if !crate::function::is_callable_value(&method) {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: Symbol.split method is not callable".to_owned(),
        });
    }
    Ok(Some(method))
}

fn is_object_value(value: &Value) -> bool {
    match value.view() {
        crate::ValueView::Object(obj) => !symbol::is_symbol_primitive(obj),
        crate::ValueView::Array(_)
        | crate::ValueView::Function(_)
        | crate::ValueView::Map(_)
        | crate::ValueView::Set(_)
        | crate::ValueView::Proxy(_) => true,
        _ => false,
    }
}

fn string_split_regexp(
    input: JsString,
    separator: Value,
    limit: usize,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let regexp = string_split_regexp_clone(separator, env)?;
    let mut parts = Vec::new();
    let input_len = input.len_units();
    let mut next_search = 0usize;
    let mut segment_start = 0usize;
    let mut trailing_empty = true;

    while next_search <= input_len {
        regexp::regexp_set_last_index(&regexp, next_search);
        let exec = property_value(regexp.clone(), "exec", env)?;
        let result = call_function(
            exec,
            regexp.clone(),
            vec![Value::string(input.clone())],
            env,
            false,
        )?;
        let crate::ValueOwned::Array(match_array) = result.into_owned() else {
            break;
        };
        let Some(crate::ValueOwned::String(matched)) =
            match_array.get(0).map(crate::Value::into_owned)
        else {
            break;
        };
        let match_start = regexp_match_index(&Value::array(match_array.clone()), env)?;
        let match_len = matched.len_units();
        let match_end = match_start + match_len;
        if match_start < next_search {
            next_search += 1;
            trailing_empty = false;
            continue;
        }

        if match_start == match_end && match_start == segment_start {
            next_search += 1;
            continue;
        }

        parts.push(Value::string(
            input.slice_units(segment_start, match_start.min(input_len)),
        ));
        if parts.len() == limit {
            return Ok(Value::array(ArrayRef::new(env.realm(), parts)));
        }

        segment_start = match_end;
        next_search = if match_start == match_end {
            match_end + 1
        } else {
            match_end
        };
        trailing_empty = match_start == match_end && match_end == input_len;
    }

    if segment_start < input_len || !trailing_empty {
        parts.push(Value::string(
            input.slice_units(segment_start.min(input_len), input_len),
        ));
    }
    Ok(Value::array(ArrayRef::new(
        env.realm(),
        parts.into_iter().take(limit).collect(),
    )))
}

fn string_split_regexp_clone(
    separator: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let constructor = env
        .realm()
        .intrinsic_constructor(crate::context::IntrinsicConstructor::RegExp)
        .map(Value::function)
        .ok_or_else(|| RuntimeError {
            thrown: None,
            message: "RegExp constructor is not available".to_owned(),
        })?;
    call_function(
        constructor,
        Value::undefined(),
        vec![separator, Value::string(JsString::from("g"))],
        env,
        false,
    )
}

fn regexp_match_index(
    match_value: &Value,
    env: &mut crate::context::Context<'_>,
) -> Result<usize, RuntimeError> {
    let index = property_value(match_value.clone(), "index", env)?;
    let number = to_number_with_env(index, env)?;
    if number.is_nan() || number <= 0.0 {
        Ok(0)
    } else {
        Ok(number.trunc() as usize)
    }
}

fn string_split_limit(
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<usize, RuntimeError> {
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

pub(crate) fn native_string_prototype_substr(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let value = this_js_string_value(this_value, env)?;
    let length = value.len_units();
    let start = string_substr_start(
        length,
        argument_values
            .first()
            .cloned()
            .unwrap_or(Value::undefined()),
        env,
    )?;
    let count = string_substr_count(
        length,
        start,
        argument_values
            .get(1)
            .cloned()
            .unwrap_or(Value::undefined()),
        env,
    )?;
    Ok(Value::string(value.slice_units(start, start + count)))
}

pub(crate) fn native_string_prototype_substring(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let value = this_js_string_value(this_value, env)?;
    let length = value.len_units();
    let start = string_substring_index(
        length,
        argument_values
            .first()
            .cloned()
            .unwrap_or(Value::undefined()),
        0,
        env,
    )?;
    let end = string_substring_index(
        length,
        argument_values
            .get(1)
            .cloned()
            .unwrap_or(Value::undefined()),
        length,
        env,
    )?;
    let (from, to) = if start <= end {
        (start, end)
    } else {
        (end, start)
    };
    Ok(Value::string(value.slice_units(from, to)))
}

fn string_substr_start(
    length: usize,
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<usize, RuntimeError> {
    let number = to_number_with_env(value, env)?;
    if number.is_nan() {
        return Ok(0);
    }
    let integer = number.trunc();
    if integer < 0.0 {
        Ok((length as f64 + integer).max(0.0) as usize)
    } else {
        Ok(integer.min(length as f64) as usize)
    }
}

fn string_substr_count(
    length: usize,
    start: usize,
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<usize, RuntimeError> {
    let remaining = length - start;
    if matches!(value.view(), crate::ValueView::Undefined) {
        return Ok(remaining);
    }

    let number = to_number_with_env(value, env)?;
    if number.is_nan() || number <= 0.0 {
        return Ok(0);
    }
    if number.is_infinite() {
        return Ok(remaining);
    }
    Ok((number.trunc() as usize).min(remaining))
}
