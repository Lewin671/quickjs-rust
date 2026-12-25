use crate::date::iso::{
    utc_civil_from_millis, utc_day_from_millis, utc_hours_from_millis,
    utc_milliseconds_from_millis, utc_minutes_from_millis, utc_seconds_from_millis,
};
use crate::{ObjectRef, RuntimeError, Value};

use super::value::date_value;

#[derive(Clone, Copy)]
pub(super) enum DateGetter {
    Time,
    TimezoneOffset,
    Year,
    UtcDate,
    UtcDay,
    UtcFullYear,
    UtcHours,
    UtcMilliseconds,
    UtcMinutes,
    UtcMonth,
    UtcSeconds,
}

#[inline(always)]
fn eval_date_getter(millis: f64, getter: DateGetter) -> f64 {
    if matches!(getter, DateGetter::Time) {
        return millis;
    }
    if !millis.is_finite() {
        return f64::NAN;
    }
    match getter {
        DateGetter::Time => unreachable!(),
        DateGetter::TimezoneOffset => 0.0,
        DateGetter::Year => f64::from(utc_civil_from_millis(millis).0 - 1900),
        DateGetter::UtcDate => f64::from(utc_civil_from_millis(millis).2),
        DateGetter::UtcDay => f64::from(utc_day_from_millis(millis)),
        DateGetter::UtcFullYear => f64::from(utc_civil_from_millis(millis).0),
        DateGetter::UtcHours => f64::from(utc_hours_from_millis(millis)),
        DateGetter::UtcMilliseconds => f64::from(utc_milliseconds_from_millis(millis)),
        DateGetter::UtcMinutes => f64::from(utc_minutes_from_millis(millis)),
        DateGetter::UtcMonth => f64::from(utc_civil_from_millis(millis).1),
        DateGetter::UtcSeconds => f64::from(utc_seconds_from_millis(millis)),
    }
}

#[inline]
pub(super) fn fast_date_get(object: &ObjectRef, getter: DateGetter) -> Option<Value> {
    Some(Value::number(eval_date_getter(
        object.date_value()?,
        getter,
    )))
}

fn native_date_get(this_value: Value, getter: DateGetter) -> Result<Value, RuntimeError> {
    Ok(Value::number(eval_date_getter(
        date_value(this_value)?,
        getter,
    )))
}

macro_rules! define_native_date_getters {
    ($(($name:ident, $getter:ident)),* $(,)?) => {
        $(
            pub(crate) fn $name(this_value: Value) -> Result<Value, RuntimeError> {
                native_date_get(this_value, DateGetter::$getter)
            }
        )*
    };
}

define_native_date_getters!(
    (native_date_prototype_get_time, Time),
    (native_date_prototype_get_timezone_offset, TimezoneOffset),
    (native_date_prototype_get_year, Year),
    (native_date_prototype_get_utc_date, UtcDate),
    (native_date_prototype_get_utc_day, UtcDay),
    (native_date_prototype_get_utc_full_year, UtcFullYear),
    (native_date_prototype_get_utc_hours, UtcHours),
    (native_date_prototype_get_utc_milliseconds, UtcMilliseconds),
    (native_date_prototype_get_utc_minutes, UtcMinutes),
    (native_date_prototype_get_utc_month, UtcMonth),
    (native_date_prototype_get_utc_seconds, UtcSeconds),
    (native_date_prototype_value_of, Time),
);
