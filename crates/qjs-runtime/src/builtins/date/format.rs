use crate::{
    JsString, ObjectRef, PreferredType, RuntimeError, Value, call_function,
    date::iso::{
        format_date_string, format_iso_string, format_local_string, format_time_string,
        format_utc_string,
    },
    ordinary_to_primitive,
};

use super::value::date_value;

#[inline]
pub(crate) fn fast_date_to_iso_string(object: &ObjectRef) -> Option<Value> {
    let millis = object.date_value()?;
    if !millis.is_finite() {
        return None;
    }
    Some(Value::string(format_iso_string(millis)))
}

#[inline]
pub(crate) fn fast_date_to_utc_string(object: &ObjectRef) -> Option<Value> {
    fast_format_date_object(object, format_utc_string)
}

#[inline]
pub(crate) fn fast_date_to_date_string(object: &ObjectRef) -> Option<Value> {
    fast_format_date_object(object, format_date_string)
}

#[inline]
pub(crate) fn fast_date_to_string(object: &ObjectRef) -> Option<Value> {
    fast_format_date_object(object, format_local_string)
}

#[inline]
pub(crate) fn fast_date_to_time_string(object: &ObjectRef) -> Option<Value> {
    fast_format_date_object(object, format_time_string)
}

#[inline(always)]
fn fast_format_date_object(
    object: &ObjectRef,
    formatter: impl FnOnce(f64) -> JsString,
) -> Option<Value> {
    let millis = object.date_value()?;
    if !millis.is_finite() {
        return Some(Value::string(JsString::from_utf8_str("Invalid Date")));
    }
    Some(Value::string(formatter(millis)))
}

pub(crate) fn native_date_prototype_to_iso_string(
    this_value: Value,
) -> Result<Value, RuntimeError> {
    let millis = date_value(this_value)?;
    if !millis.is_finite() {
        return Err(RuntimeError::range_error("Invalid time value"));
    }
    Ok(Value::string(format_iso_string(millis)))
}

#[derive(Clone, Copy)]
pub(crate) enum DateFormatKind {
    Iso,
    Utc,
    Date,
    Local,
    Time,
}

pub(crate) fn native_date_format(
    this_value: Value,
    kind: DateFormatKind,
) -> Result<Value, RuntimeError> {
    match kind {
        DateFormatKind::Iso => native_date_prototype_to_iso_string(this_value),
        DateFormatKind::Utc => format_date_value(this_value, format_utc_string),
        DateFormatKind::Date => format_date_value(this_value, format_date_string),
        DateFormatKind::Local => format_date_value(this_value, format_local_string),
        DateFormatKind::Time => format_date_value(this_value, format_time_string),
    }
}

pub(crate) fn native_date_prototype_to_json(
    this_value: Value,
    _key: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let tv = crate::to_primitive_with_hint(
        this_value.clone(),
        crate::conversion::PreferredType::Number,
        env,
    )?;
    if let crate::ValueView::Number(n) = (tv).view() {
        if n.is_nan() || n.is_infinite() {
            return Ok(Value::null());
        }
    }

    let to_iso_string = crate::property_value(this_value.clone(), "toISOString", env)?;
    match to_iso_string.into_owned() {
        crate::ValueOwned::Function(f) => {
            call_function(Value::function(f), this_value, vec![], env, false)
        }
        _ => Err(RuntimeError::type_error(
            "toJSON receiver does not have a toISOString method",
        )),
    }
}

pub(crate) fn native_date_prototype_to_primitive(
    this_value: Value,
    hint: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    if !crate::conversion::is_object_like(&this_value) {
        return Err(RuntimeError::type_error(
            "Date.prototype[Symbol.toPrimitive] receiver must be an object",
        ));
    }

    let hint = match hint.into_owned() {
        crate::ValueOwned::String(hint) if hint.eq_str("string") || hint.eq_str("default") => {
            PreferredType::String
        }
        crate::ValueOwned::String(hint) if hint.eq_str("number") => PreferredType::Number,
        _ => {
            return Err(RuntimeError::type_error(
                "invalid Date.prototype[Symbol.toPrimitive] hint",
            ));
        }
    };
    ordinary_to_primitive(this_value, hint, env)
}

fn format_date_value(
    this_value: Value,
    formatter: fn(f64) -> JsString,
) -> Result<Value, RuntimeError> {
    let millis = date_value(this_value)?;
    if !millis.is_finite() {
        return Ok(Value::string(JsString::from_utf8_str("Invalid Date")));
    }
    Ok(Value::string(formatter(millis)))
}
