use crate::{
    JsString, RuntimeError, Value, call_function, object, property_value, to_js_string_with_env,
    value::JsStringBuilder,
};

use super::array_like::{array_like_length, array_like_receiver};

pub(crate) fn native_array_prototype_join(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let array_like = array_like_length(this_value, "Array.prototype.join", env)?;
    let separator = match argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined())
        .into_owned()
    {
        crate::ValueOwned::Undefined => JsString::from(","),
        value => {
            let value = value.into_value();
            to_js_string_with_env(value, env)?
        }
    };
    Ok(Value::string(array_join_array_like(
        array_like, &separator, env,
    )?))
}

pub(crate) fn native_array_prototype_to_string(
    this_value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let receiver = match this_value.into_owned() {
        crate::ValueOwned::Null | crate::ValueOwned::Undefined => {
            return Err(RuntimeError {
                thrown: None,
                message: "Array.prototype.toString called on null or undefined".to_owned(),
            });
        }
        value => {
            let value = value.into_value();
            array_like_receiver(value, env)
        }
    };
    let join = property_value(receiver.clone(), "join", env)?;
    if matches!(join.view(), crate::ValueView::Function(_)) {
        return call_function(join, receiver, Vec::new(), env, false);
    }
    object::native_object_prototype_to_string(receiver, env)
}

pub(crate) fn native_array_prototype_to_locale_string(
    this_value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let array_like = array_like_length(this_value, "Array.prototype.toLocaleString", env)?;
    let mut parts = Vec::with_capacity(array_like.length);
    for index in 0..array_like.length {
        let element =
            crate::property::property_index_value(array_like.receiver.clone(), index, env)?;
        let part = match element.into_owned() {
            crate::ValueOwned::Null | crate::ValueOwned::Undefined => JsString::default(),
            value => {
                let value = value.into_value();
                let method = property_value(value.clone(), "toLocaleString", env)?;
                let localized = call_function(method, value, Vec::new(), env, false)?;
                to_js_string_with_env(localized, env)?
            }
        };
        parts.push(part);
    }
    Ok(Value::string(join_js_strings(&parts, &JsString::from(","))))
}

fn array_join_array_like(
    array_like: super::array_like::ArrayLikeLength,
    separator: &JsString,
    env: &mut crate::context::Context<'_>,
) -> Result<JsString, RuntimeError> {
    let mut seen = Vec::new();
    array_join_array_like_seen(array_like, separator, &mut seen, env)
}

fn array_join_array_like_seen(
    array_like: super::array_like::ArrayLikeLength,
    separator: &JsString,
    seen: &mut Vec<crate::ArrayRef>,
    env: &mut crate::context::Context<'_>,
) -> Result<JsString, RuntimeError> {
    env.check_call_entry()?;
    let pushed = if let Some(arr) = array_like.receiver.as_array() {
        if seen.iter().any(|prev| prev.ptr_eq(arr)) {
            return Ok(JsString::default());
        }
        seen.push(arr.clone());
        true
    } else {
        false
    };
    let result = (|| -> Result<JsString, RuntimeError> {
        let comma = JsString::from(",");
        let mut parts = Vec::with_capacity(array_like.length);
        for index in 0..array_like.length {
            let element =
                crate::property::property_index_value(array_like.receiver.clone(), index, env)?;
            let part = match element.into_owned() {
                crate::ValueOwned::Null | crate::ValueOwned::Undefined => JsString::default(),
                crate::ValueOwned::Array(a) => {
                    if seen.iter().any(|prev| prev.ptr_eq(&a)) {
                        JsString::default()
                    } else {
                        let nested =
                            array_like_length(Value::array(a), "Array.prototype.join", env)?;
                        array_join_array_like_seen(nested, &comma, seen, env)?
                    }
                }
                value => {
                    let value = value.into_value();
                    to_js_string_with_env(value, env)?
                }
            };
            parts.push(part);
        }
        Ok(join_js_strings(&parts, separator))
    })();
    if pushed {
        seen.pop();
    }
    result
}

fn join_js_strings(parts: &[JsString], separator: &JsString) -> JsString {
    let capacity = parts.iter().map(JsString::len_units).sum::<usize>()
        + separator.len_units() * parts.len().saturating_sub(1);
    let mut builder = JsStringBuilder::with_capacity(capacity);
    for (index, part) in parts.iter().enumerate() {
        if index != 0 {
            builder.push_js_string(separator);
        }
        builder.push_js_string(part);
    }
    builder.finish()
}
