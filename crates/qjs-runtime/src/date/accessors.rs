use crate::{ObjectRef, RuntimeError, Value, date::iso::utc_date_time};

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
    fast_utc_component(object, |components| components.year - 1900)
}

#[inline]
pub(crate) fn fast_date_get_utc_date(object: &ObjectRef) -> Option<Value> {
    fast_utc_component(object, |components| components.date)
}

#[inline]
pub(crate) fn fast_date_get_utc_day(object: &ObjectRef) -> Option<Value> {
    fast_utc_component(object, |components| components.day)
}

#[inline]
pub(crate) fn fast_date_get_utc_full_year(object: &ObjectRef) -> Option<Value> {
    fast_utc_component(object, |components| components.year)
}

#[inline]
pub(crate) fn fast_date_get_utc_hours(object: &ObjectRef) -> Option<Value> {
    fast_utc_component(object, |components| components.hours)
}

#[inline]
pub(crate) fn fast_date_get_utc_milliseconds(object: &ObjectRef) -> Option<Value> {
    fast_utc_component(object, |components| components.milliseconds)
}

#[inline]
pub(crate) fn fast_date_get_utc_minutes(object: &ObjectRef) -> Option<Value> {
    fast_utc_component(object, |components| components.minutes)
}

#[inline]
pub(crate) fn fast_date_get_utc_month(object: &ObjectRef) -> Option<Value> {
    fast_utc_component(object, |components| components.month)
}

#[inline]
pub(crate) fn fast_date_get_utc_seconds(object: &ObjectRef) -> Option<Value> {
    fast_utc_component(object, |components| components.seconds)
}

#[inline]
fn fast_utc_component(
    object: &ObjectRef,
    component: impl FnOnce(super::iso::UtcDateTime) -> i32,
) -> Option<Value> {
    let millis = object.date_value()?;
    if !millis.is_finite() {
        return Some(Value::number(f64::NAN));
    }
    Some(Value::number(f64::from(component(utc_date_time(millis)))))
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
    utc_component(this_value, |components| components.year - 1900)
}

pub(crate) fn native_date_prototype_get_utc_date(this_value: Value) -> Result<Value, RuntimeError> {
    utc_component(this_value, |components| components.date)
}

pub(crate) fn native_date_prototype_get_utc_day(this_value: Value) -> Result<Value, RuntimeError> {
    utc_component(this_value, |components| components.day)
}

pub(crate) fn native_date_prototype_get_utc_full_year(
    this_value: Value,
) -> Result<Value, RuntimeError> {
    utc_component(this_value, |components| components.year)
}

pub(crate) fn native_date_prototype_get_utc_hours(
    this_value: Value,
) -> Result<Value, RuntimeError> {
    utc_component(this_value, |components| components.hours)
}

pub(crate) fn native_date_prototype_get_utc_milliseconds(
    this_value: Value,
) -> Result<Value, RuntimeError> {
    utc_component(this_value, |components| components.milliseconds)
}

pub(crate) fn native_date_prototype_get_utc_minutes(
    this_value: Value,
) -> Result<Value, RuntimeError> {
    utc_component(this_value, |components| components.minutes)
}

pub(crate) fn native_date_prototype_get_utc_month(
    this_value: Value,
) -> Result<Value, RuntimeError> {
    utc_component(this_value, |components| components.month)
}

pub(crate) fn native_date_prototype_get_utc_seconds(
    this_value: Value,
) -> Result<Value, RuntimeError> {
    utc_component(this_value, |components| components.seconds)
}

pub(crate) fn native_date_prototype_value_of(this_value: Value) -> Result<Value, RuntimeError> {
    Ok(Value::number(date_value(this_value)?))
}

fn utc_component(
    this_value: Value,
    component: impl FnOnce(super::iso::UtcDateTime) -> i32,
) -> Result<Value, RuntimeError> {
    let millis = date_value(this_value)?;
    if !millis.is_finite() {
        return Ok(Value::number(f64::NAN));
    }
    Ok(Value::number(f64::from(component(utc_date_time(millis)))))
}
