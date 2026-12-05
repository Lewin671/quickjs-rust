use crate::{
    JsString, RuntimeError, Value, string_prototype, to_js_string_with_env, to_number_with_env,
};

/// The receiver coerced as String.prototype methods do, as a shared string
/// value: a primitive or a String wrapper's data is the same handle, never a
/// copy. Any other receiver goes through the ordinary ToString hooks.
pub(super) fn this_js_string_value(
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<JsString, RuntimeError> {
    match value.into_owned() {
        crate::ValueOwned::String(value) => Ok(value),
        crate::ValueOwned::Object(object) => {
            if let Some(value) = object.string_data() {
                Ok(value)
            } else if string_prototype(env).is_some_and(|prototype| object.ptr_eq(&prototype)) {
                Ok(JsString::default())
            } else {
                to_js_string_with_env(Value::object(object), env)
            }
        }
        crate::ValueOwned::Null | crate::ValueOwned::Undefined => Err(RuntimeError {
            thrown: None,
            message: "String.prototype method called on null or undefined".to_owned(),
        }),
        value => {
            let value = value.into_value();
            to_js_string_with_env(value, env)
        }
    }
}

pub(super) fn to_string_position(
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<usize, RuntimeError> {
    let number = to_number_with_env(value, env)?;
    if number.is_nan() || number <= 0.0 {
        Ok(0)
    } else if number.is_infinite() {
        Ok(usize::MAX)
    } else {
        Ok(number.trunc() as usize)
    }
}

pub(super) fn to_char_code_position(
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<f64, RuntimeError> {
    let number = to_number_with_env(value, env)?;
    if number.is_nan() {
        Ok(0.0)
    } else {
        Ok(number.trunc())
    }
}

pub(super) fn relative_string_code_unit_index(
    length: usize,
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Option<usize>, RuntimeError> {
    let number = match value.into_owned() {
        crate::ValueOwned::Undefined => 0.0,
        value => {
            let value = value.into_value();
            to_number_with_env(value, env)?
        }
    };
    let integer = if number.is_nan() { 0.0 } else { number.trunc() };
    let index = if integer < 0.0 {
        length as f64 + integer
    } else {
        integer
    };
    if index < 0.0 || index >= length as f64 {
        Ok(None)
    } else {
        Ok(Some(index as usize))
    }
}

pub(super) fn string_search_start(
    length: usize,
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<usize, RuntimeError> {
    Ok(to_string_position(value, env)?.min(length))
}

pub(super) fn string_last_search_position(
    length: usize,
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<usize, RuntimeError> {
    if matches!(value.view(), crate::ValueView::Undefined) {
        return Ok(length);
    }
    let number = to_number_with_env(value, env)?;
    if number.is_nan() {
        Ok(length)
    } else if number <= 0.0 {
        Ok(0)
    } else if number.is_infinite() {
        Ok(length)
    } else {
        Ok((number.trunc() as usize).min(length))
    }
}

pub(super) fn string_end_position(
    length: usize,
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<usize, RuntimeError> {
    if matches!(value.view(), crate::ValueView::Undefined) {
        return Ok(length);
    }
    Ok(to_string_position(value, env)?.min(length))
}

pub(super) fn string_slice_index(
    length: usize,
    value: Value,
    default: usize,
    env: &mut crate::context::Context<'_>,
) -> Result<usize, RuntimeError> {
    if matches!(value.view(), crate::ValueView::Undefined) {
        return Ok(default);
    }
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

pub(super) fn string_substring_index(
    length: usize,
    value: Value,
    default: usize,
    env: &mut crate::context::Context<'_>,
) -> Result<usize, RuntimeError> {
    if matches!(value.view(), crate::ValueView::Undefined) {
        return Ok(default);
    }
    let number = to_number_with_env(value, env)?;
    if number.is_nan() || number <= 0.0 {
        Ok(0)
    } else {
        Ok(number.trunc().min(length as f64) as usize)
    }
}

pub(crate) fn canonical_string_index(key: &str) -> Option<usize> {
    let bytes = key.as_bytes();
    if bytes.is_empty() || (bytes[0] == b'0' && bytes.len() > 1) {
        return None;
    }
    if !bytes.iter().all(u8::is_ascii_digit) {
        return None;
    }
    key.parse::<usize>().ok()
}
