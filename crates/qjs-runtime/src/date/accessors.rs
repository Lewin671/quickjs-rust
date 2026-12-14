use crate::date::iso::{
    utc_civil_from_millis, utc_day_from_millis, utc_hours_from_millis,
    utc_milliseconds_from_millis, utc_minutes_from_millis, utc_seconds_from_millis,
};
use crate::{ObjectRef, RuntimeError, Value};

use super::value::date_value;

#[inline]
pub(crate) fn fast_date_get_time(object: &ObjectRef) -> Option<Value> {
    object.date_value().map(Value::number)
}

#[inline]
pub(crate) fn fast_date_get_timezone_offset(object: &ObjectRef) -> Option<Value> {
    let millis = object.date_value()?;
    Some(Value::number(if millis.is_finite() {
        0.0
    } else {
        f64::NAN
    }))
}

#[inline]
pub(crate) fn fast_date_get_year(object: &ObjectRef) -> Option<Value> {
    fast_millis_component(object, |millis| utc_civil_from_millis(millis).0 - 1900)
}

#[inline]
pub(crate) fn fast_date_get_utc_date(object: &ObjectRef) -> Option<Value> {
    fast_millis_component(object, |millis| utc_civil_from_millis(millis).2)
}

#[inline]
pub(crate) fn fast_date_get_utc_day(object: &ObjectRef) -> Option<Value> {
    fast_millis_component(object, utc_day_from_millis)
}

#[inline]
pub(crate) fn fast_date_get_utc_full_year(object: &ObjectRef) -> Option<Value> {
    fast_millis_component(object, |millis| utc_civil_from_millis(millis).0)
}

#[inline]
pub(crate) fn fast_date_get_utc_hours(object: &ObjectRef) -> Option<Value> {
    fast_millis_component(object, utc_hours_from_millis)
}

#[inline]
pub(crate) fn fast_date_get_utc_milliseconds(object: &ObjectRef) -> Option<Value> {
    fast_millis_component(object, utc_milliseconds_from_millis)
}

#[inline]
pub(crate) fn fast_date_get_utc_minutes(object: &ObjectRef) -> Option<Value> {
    fast_millis_component(object, utc_minutes_from_millis)
}

#[inline]
pub(crate) fn fast_date_get_utc_month(object: &ObjectRef) -> Option<Value> {
    fast_millis_component(object, |millis| utc_civil_from_millis(millis).1)
}

#[inline]
pub(crate) fn fast_date_get_utc_seconds(object: &ObjectRef) -> Option<Value> {
    fast_millis_component(object, utc_seconds_from_millis)
}

#[inline(always)]
fn fast_millis_component(object: &ObjectRef, component: impl FnOnce(f64) -> i32) -> Option<Value> {
    let millis = object.date_value()?;
    if !millis.is_finite() {
        return Some(Value::number(f64::NAN));
    }
    Some(Value::number(f64::from(component(millis))))
}

pub(crate) fn native_date_prototype_get_time(this_value: Value) -> Result<Value, RuntimeError> {
    Ok(Value::number(date_value(this_value)?))
}

pub(crate) fn native_date_prototype_get_timezone_offset(
    this_value: Value,
) -> Result<Value, RuntimeError> {
    let millis = date_value(this_value)?;
    if !millis.is_finite() {
        return Ok(Value::number(f64::NAN));
    }
    Ok(Value::number(0.0))
}

pub(crate) fn native_date_prototype_get_year(this_value: Value) -> Result<Value, RuntimeError> {
    millis_component(this_value, |millis| utc_civil_from_millis(millis).0 - 1900)
}

pub(crate) fn native_date_prototype_get_utc_date(this_value: Value) -> Result<Value, RuntimeError> {
    millis_component(this_value, |millis| utc_civil_from_millis(millis).2)
}

pub(crate) fn native_date_prototype_get_utc_day(this_value: Value) -> Result<Value, RuntimeError> {
    millis_component(this_value, utc_day_from_millis)
}

pub(crate) fn native_date_prototype_get_utc_full_year(
    this_value: Value,
) -> Result<Value, RuntimeError> {
    millis_component(this_value, |millis| utc_civil_from_millis(millis).0)
}

pub(crate) fn native_date_prototype_get_utc_hours(
    this_value: Value,
) -> Result<Value, RuntimeError> {
    millis_component(this_value, utc_hours_from_millis)
}

pub(crate) fn native_date_prototype_get_utc_milliseconds(
    this_value: Value,
) -> Result<Value, RuntimeError> {
    millis_component(this_value, utc_milliseconds_from_millis)
}

pub(crate) fn native_date_prototype_get_utc_minutes(
    this_value: Value,
) -> Result<Value, RuntimeError> {
    millis_component(this_value, utc_minutes_from_millis)
}

pub(crate) fn native_date_prototype_get_utc_month(
    this_value: Value,
) -> Result<Value, RuntimeError> {
    millis_component(this_value, |millis| utc_civil_from_millis(millis).1)
}

pub(crate) fn native_date_prototype_get_utc_seconds(
    this_value: Value,
) -> Result<Value, RuntimeError> {
    millis_component(this_value, utc_seconds_from_millis)
}

pub(crate) fn native_date_prototype_value_of(this_value: Value) -> Result<Value, RuntimeError> {
    Ok(Value::number(date_value(this_value)?))
}

fn millis_component(
    this_value: Value,
    component: impl FnOnce(f64) -> i32,
) -> Result<Value, RuntimeError> {
    let millis = date_value(this_value)?;
    if !millis.is_finite() {
        return Ok(Value::number(f64::NAN));
    }
    Ok(Value::number(f64::from(component(millis))))
}
