//! String search and replacement protocols (`includes`, `indexOf`,
//! `lastIndexOf`, `startsWith`, `endsWith`, `match`, `matchAll`, `replace`,
//! `replaceAll`, `search`) operating directly on UTF-16 code units.

use crate::{
    JsString, PropertyKey, RuntimeError, Value, call_function, construct_function, property_value,
    property_value_key, regexp, symbol, to_js_string_with_env,
};

use super::super::indexing::{
    string_end_position, string_last_search_position, string_search_start, this_js_string_value,
};

mod errors;
mod kmp;
mod substitution;
mod symbol_method;
mod units;
use errors::{replace_all_regexp_flags_error, string_method_null_error};
use substitution::{push_substitution, substitution_length};
use symbol_method::{
    symbol_match_all_method, symbol_match_method, symbol_replace_method, symbol_search_method,
};
pub(super) use units::split_code_units;

#[inline]
pub(crate) fn find_code_units(input: &JsString, search: &JsString, start: usize) -> Option<usize> {
    units::find(input, search, start)
}

#[inline]
pub(crate) fn starts_with_code_units(input: &JsString, search: &JsString, start: usize) -> bool {
    units::starts_with(input, search, start)
}

#[inline]
pub(crate) fn ends_with_code_units(input: &JsString, search: &JsString, end: usize) -> bool {
    units::ends_with(input, search, end)
}

use super::MAX_STRING_LENGTH;

pub(crate) fn native_string_prototype_ends_with(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let value = this_js_string_value(this_value, env)?;
    let search_value = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    reject_regexp_search_value(search_value.clone(), "String.prototype.endsWith", env)?;
    let search = to_js_string_with_env(search_value, env)?;
    let end = string_end_position(
        value.len_units(),
        argument_values
            .get(1)
            .cloned()
            .unwrap_or(Value::undefined()),
        env,
    )?;
    Ok(Value::boolean(units::ends_with(&value, &search, end)))
}

pub(crate) fn native_string_prototype_includes(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let value = this_js_string_value(this_value, env)?;
    let search_value = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    reject_regexp_search_value(search_value.clone(), "String.prototype.includes", env)?;
    let search = to_js_string_with_env(search_value, env)?;
    let start = string_search_start(
        value.len_units(),
        argument_values
            .get(1)
            .cloned()
            .unwrap_or(Value::undefined()),
        env,
    )?;
    Ok(Value::boolean(
        units::find(&value, &search, start).is_some(),
    ))
}

pub(crate) fn native_string_prototype_index_of(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let value = this_js_string_value(this_value, env)?;
    let search = to_js_string_with_env(
        argument_values
            .first()
            .cloned()
            .unwrap_or(Value::undefined()),
        env,
    )?;
    let start = string_search_start(
        value.len_units(),
        argument_values
            .get(1)
            .cloned()
            .unwrap_or(Value::undefined()),
        env,
    )?;
    Ok(Value::number(
        units::find(&value, &search, start).map_or(-1.0, |index| index as f64),
    ))
}

pub(crate) fn native_string_prototype_last_index_of(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let value = this_js_string_value(this_value, env)?;
    let search = to_js_string_with_env(
        argument_values
            .first()
            .cloned()
            .unwrap_or(Value::undefined()),
        env,
    )?;
    let position = string_last_search_position(
        value.len_units(),
        argument_values
            .get(1)
            .cloned()
            .unwrap_or(Value::undefined()),
        env,
    )?;
    Ok(Value::number(
        units::rfind(&value, &search, position).map_or(-1.0, |index| index as f64),
    ))
}

pub(crate) fn native_string_prototype_match(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    if matches!(
        this_value.view(),
        crate::ValueView::Null | crate::ValueView::Undefined
    ) {
        return Err(string_method_null_error());
    }
    let pattern = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    if !matches!(
        pattern.view(),
        crate::ValueView::Null | crate::ValueView::Undefined
    ) {
        if let Some(matcher) = symbol_match_method(pattern.clone(), env)?.method {
            return call_function(matcher, pattern, vec![this_value], env, false);
        }
    }
    let input = this_js_string_value(this_value, env)?;
    let regexp = regexp_value(pattern, env)?;
    if let Some(matcher) = symbol_match_method(regexp.clone(), env)?.method {
        return call_function(matcher, regexp, vec![Value::string(input)], env, false);
    }
    if regexp::regexp_is_global(&regexp) {
        return regexp::native_regexp_global_match(regexp, &input, env);
    }
    let exec = property_value(regexp.clone(), "exec", env)?;
    call_function(exec, regexp, vec![Value::string(input)], env, false)
}

pub(crate) fn native_string_prototype_match_all(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    if matches!(
        this_value.view(),
        crate::ValueView::Null | crate::ValueView::Undefined
    ) {
        return Err(string_method_null_error());
    }
    let input = this_js_string_value(this_value, env)?;
    let regexp = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    if !matches!(
        regexp.view(),
        crate::ValueView::Null | crate::ValueView::Undefined
    ) {
        let is_regexp = regexp::regexp_is_regexp_with_env(regexp.clone(), env)?;
        if is_regexp {
            let flags_value = property_value(regexp.clone(), "flags", env)?;
            if matches!(
                flags_value.view(),
                crate::ValueView::Null | crate::ValueView::Undefined
            ) {
                return Err(RuntimeError {
                    thrown: None,
                    message:
                        "TypeError: String.prototype.matchAll RegExp flags are null or undefined"
                            .to_owned(),
                });
            }
            let flags = to_js_string_with_env(flags_value, env)?;
            if !flags.contains_ascii(b'g') {
                return Err(RuntimeError {
                    thrown: None,
                    message: "TypeError: String.prototype.matchAll called with a non-global RegExp"
                        .to_owned(),
                });
            }
        }
        let match_all_method = symbol_match_all_method(regexp.clone(), env)?;
        if let Some(matcher) = match_all_method.method {
            return call_function(
                matcher,
                regexp.clone(),
                vec![Value::string(input)],
                env,
                false,
            );
        }
    }
    let rx = regexp_value_with_flags(regexp, "g", env)?;
    invoke_symbol_match_all(rx, input, env)
}

pub(crate) fn native_string_prototype_replace_all(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    if matches!(
        this_value.view(),
        crate::ValueView::Null | crate::ValueView::Undefined
    ) {
        return Err(string_method_null_error());
    }
    let search_value = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    let is_regexp = regexp::regexp_is_regexp_with_env(search_value.clone(), env)?;
    if is_regexp {
        let flags_value = property_value(search_value.clone(), "flags", env)?;
        if matches!(
            flags_value.view(),
            crate::ValueView::Null | crate::ValueView::Undefined
        ) {
            return Err(replace_all_regexp_flags_error());
        }
        let flags = to_js_string_with_env(flags_value, env)?;
        if !flags.contains_ascii(b'g') {
            return Err(RuntimeError {
                thrown: None,
                message: "TypeError: String.prototype.replaceAll called with a non-global RegExp"
                    .to_owned(),
            });
        }
    }
    let replace_method = symbol_replace_method(search_value.clone(), env)?;
    if let Some(replacer) = replace_method.method {
        return call_function(
            replacer,
            search_value,
            vec![
                this_value,
                argument_values
                    .get(1)
                    .cloned()
                    .unwrap_or(Value::undefined()),
            ],
            env,
            false,
        );
    }
    if is_regexp && regexp::regexp_is_regexp(&search_value) && !replace_method.present {
        let input = this_js_string_value(this_value, env)?;
        return regexp_replace_all(
            input,
            search_value,
            argument_values
                .get(1)
                .cloned()
                .unwrap_or(Value::undefined()),
            env,
        );
    }

    let input = this_js_string_value(this_value, env)?;
    let search = to_js_string_with_env(search_value, env)?;
    let replacement_value = argument_values
        .get(1)
        .cloned()
        .unwrap_or(Value::undefined());
    let replacement = if matches!(replacement_value.view(), crate::ValueView::Function(_)) {
        Replacement::Function(Box::new(replacement_value))
    } else {
        Replacement::String(to_js_string_with_env(replacement_value, env)?)
    };
    let matches = units::match_positions(&input, &search, false);
    units::replace_matches(input, matches, replacement, env)
}

pub(crate) fn native_string_prototype_replace(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    if matches!(
        this_value.view(),
        crate::ValueView::Null | crate::ValueView::Undefined
    ) {
        return Err(string_method_null_error());
    }
    let search_value = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    let replacement_value = argument_values
        .get(1)
        .cloned()
        .unwrap_or(Value::undefined());
    if !matches!(
        search_value.view(),
        crate::ValueView::Null | crate::ValueView::Undefined
    ) {
        if let Some(replacer) = symbol_replace_method(search_value.clone(), env)?.method {
            return call_function(
                replacer,
                search_value,
                vec![this_value, replacement_value],
                env,
                false,
            );
        }
    }
    let input = this_js_string_value(this_value, env)?;
    let matches = if regexp::regexp_is_regexp(&search_value) {
        if regexp::regexp_is_global(&search_value) {
            regexp_match_positions(&input, search_value, env)?
        } else {
            regexp_first_match_position(&input, search_value, env)?
                .into_iter()
                .collect()
        }
    } else {
        let search = to_js_string_with_env(search_value, env)?;
        units::match_positions(&input, &search, true)
    };
    let replacement = if matches!(replacement_value.view(), crate::ValueView::Function(_)) {
        Replacement::Function(Box::new(replacement_value))
    } else {
        Replacement::String(to_js_string_with_env(replacement_value, env)?)
    };
    units::replace_matches(input, matches, replacement, env)
}

pub(crate) fn native_string_prototype_search(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    if matches!(
        this_value.view(),
        crate::ValueView::Null | crate::ValueView::Undefined
    ) {
        return Err(string_method_null_error());
    }
    let search_value = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    if !matches!(
        search_value.view(),
        crate::ValueView::Null | crate::ValueView::Undefined
    ) {
        if let Some(searcher) = symbol_search_method(search_value.clone(), env)?.method {
            return call_function(searcher, search_value, vec![this_value], env, false);
        }
    }
    let input = this_js_string_value(this_value, env)?;
    let regexp = regexp_value(search_value, env)?;
    if let Some(searcher) = symbol_search_method(regexp.clone(), env)?.method {
        return call_function(searcher, regexp, vec![Value::string(input)], env, false);
    }
    let exec = property_value(regexp.clone(), "exec", env)?;
    match (call_function(exec, regexp, vec![Value::string(input)], env, false)?).into_owned() {
        crate::ValueOwned::Array(array) => property_value(Value::array(array), "index", env),
        crate::ValueOwned::Null => Ok(Value::number(-1.0)),
        _ => Ok(Value::number(-1.0)),
    }
}

pub(crate) fn native_string_prototype_starts_with(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let value = this_js_string_value(this_value, env)?;
    let search_value = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    reject_regexp_search_value(search_value.clone(), "String.prototype.startsWith", env)?;
    let search = to_js_string_with_env(search_value, env)?;
    let start = string_search_start(
        value.len_units(),
        argument_values
            .get(1)
            .cloned()
            .unwrap_or(Value::undefined()),
        env,
    )?;
    Ok(Value::boolean(units::starts_with(&value, &search, start)))
}

enum Replacement {
    Function(Box<Value>),
    String(JsString),
}

struct StringMatch {
    start: usize,
    end: usize,
    matched: JsString,
    captures: Vec<Value>,
}

fn regexp_replace_all(
    input: JsString,
    regexp: Value,
    replacement_value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let replacement = if matches!(replacement_value.view(), crate::ValueView::Function(_)) {
        Replacement::Function(Box::new(replacement_value))
    } else {
        Replacement::String(to_js_string_with_env(replacement_value, env)?)
    };
    let matches = regexp_match_positions(&input, regexp, env)?;
    units::replace_matches(input, matches, replacement, env)
}

fn regexp_match_positions(
    input: &JsString,
    regexp: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Vec<StringMatch>, RuntimeError> {
    regexp::regexp_set_last_index(&regexp, 0);
    let mut matches = Vec::new();
    loop {
        let exec = property_value(regexp.clone(), "exec", env)?;
        let result = call_function(
            exec,
            regexp.clone(),
            vec![Value::string(input.clone())],
            env,
            false,
        )?;
        let crate::ValueOwned::Array(array) = result.into_owned() else {
            break;
        };
        let Some(crate::ValueOwned::String(matched)) = array.get(0).map(crate::Value::into_owned)
        else {
            break;
        };
        let start = regexp_match_index(&Value::array(array.clone()), env)?;
        let end = start + matched.len_units();
        let captures = (1..array.len())
            .map(|index| array.get(index).unwrap_or(Value::undefined()))
            .collect();
        let empty = matched.is_empty();
        matches.push(StringMatch {
            start,
            end,
            matched,
            captures,
        });
        if empty {
            regexp::regexp_set_last_index(&regexp, end.saturating_add(1));
        }
    }
    Ok(matches)
}

fn regexp_first_match_position(
    input: &JsString,
    regexp: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Option<StringMatch>, RuntimeError> {
    regexp::regexp_set_last_index(&regexp, 0);
    let exec = property_value(regexp.clone(), "exec", env)?;
    let result = call_function(
        exec,
        regexp.clone(),
        vec![Value::string(input.clone())],
        env,
        false,
    )?;
    let crate::ValueOwned::Array(array) = result.into_owned() else {
        return Ok(None);
    };
    let Some(crate::ValueOwned::String(matched)) = array.get(0).map(crate::Value::into_owned)
    else {
        return Ok(None);
    };
    let start = regexp_match_index(&Value::array(array.clone()), env)?;
    let end = start + matched.len_units();
    let captures = (1..array.len())
        .map(|index| array.get(index).unwrap_or(Value::undefined()))
        .collect();
    Ok(Some(StringMatch {
        start,
        end,
        matched,
        captures,
    }))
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

fn preflight_literal_replacement_length(
    input_len: usize,
    matches: &[StringMatch],
    replacement: &JsString,
) -> Result<(), RuntimeError> {
    let replacement_len = replacement.len_units();
    let matched_len = matches.iter().try_fold(0usize, |sum, string_match| {
        sum.checked_add(string_match.end.saturating_sub(string_match.start))
    });
    let matched_len = matched_len.ok_or_else(invalid_string_length)?;
    let kept_len = input_len.saturating_sub(matched_len);
    let replaced_len = replacement_len
        .checked_mul(matches.len())
        .ok_or_else(invalid_string_length)?;
    checked_string_length(kept_len, replaced_len)?;
    Ok(())
}

fn invalid_string_length() -> RuntimeError {
    RuntimeError {
        thrown: None,
        message: "RangeError: invalid string length".to_owned(),
    }
}

fn functional_replacement(
    function: Value,
    string_match: &StringMatch,
    input: JsString,
    env: &mut crate::context::Context<'_>,
) -> Result<JsString, RuntimeError> {
    let mut arguments = Vec::with_capacity(3 + string_match.captures.len());
    arguments.push(Value::string(string_match.matched.clone()));
    arguments.extend(string_match.captures.iter().cloned());
    arguments.push(Value::number(string_match.start as f64));
    arguments.push(Value::string(input));
    let value = call_function(function, Value::undefined(), arguments, env, false)?;
    to_js_string_with_env(value, env)
}

fn regexp_match_index(
    match_value: &Value,
    env: &mut crate::context::Context<'_>,
) -> Result<usize, RuntimeError> {
    let index = property_value(match_value.clone(), "index", env)?;
    match index.into_owned() {
        crate::ValueOwned::Number(number) if number.is_finite() && number > 0.0 => {
            Ok(number.trunc() as usize)
        }
        _ => Ok(0),
    }
}

fn regexp_value(
    pattern: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    if regexp::regexp_is_regexp(&pattern) {
        return Ok(pattern);
    }
    let constructor = env
        .realm()
        .intrinsic_constructor(crate::context::IntrinsicConstructor::RegExp)
        .map(Value::function)
        .ok_or_else(|| RuntimeError {
            thrown: None,
            message: "RegExp constructor is not available".to_owned(),
        })?;
    call_function(constructor, Value::undefined(), vec![pattern], env, false)
}

fn regexp_value_with_flags(
    pattern: Value,
    flags: &str,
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
    construct_function(
        constructor.clone(),
        constructor,
        vec![pattern, Value::string(JsString::from(flags))],
        env,
    )
}

fn invoke_symbol_match_all(
    regexp: Value,
    input: JsString,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let Some(match_all_symbol) = symbol::match_all_symbol(env) else {
        return Err(RuntimeError {
            thrown: None,
            message: "Symbol.matchAll is not available".to_owned(),
        });
    };
    let matcher = property_value_key(regexp.clone(), &PropertyKey::Symbol(match_all_symbol), env)?;
    if !matches!(matcher.view(), crate::ValueView::Function(_)) {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: Symbol.matchAll method is not callable".to_owned(),
        });
    }
    call_function(matcher, regexp, vec![Value::string(input)], env, false)
}

fn reject_regexp_search_value(
    value: Value,
    method: &str,
    env: &mut crate::context::Context<'_>,
) -> Result<(), RuntimeError> {
    if regexp::regexp_is_regexp_with_env(value, env)? {
        return Err(RuntimeError {
            thrown: None,
            message: format!("TypeError: {method} search string must not be a RegExp"),
        });
    }
    Ok(())
}
