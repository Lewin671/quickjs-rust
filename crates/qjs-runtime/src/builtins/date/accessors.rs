use crate::date::iso::{
    utc_civil_from_millis, utc_day_from_millis, utc_hours_from_millis,
    utc_milliseconds_from_millis, utc_minutes_from_millis, utc_seconds_from_millis,
};
use crate::{ObjectRef, RuntimeError, Value};

use super::value::date_value;

#[derive(Clone, Copy)]
pub(crate) enum DateGetter {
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
        DateGetter::Year | DateGetter::UtcDate | DateGetter::UtcFullYear | DateGetter::UtcMonth => {
            let (year, month, date) = utc_civil_from_millis(millis);
            f64::from(match getter {
                DateGetter::Year => year - 1900,
                DateGetter::UtcDate => date,
                DateGetter::UtcFullYear => year,
                DateGetter::UtcMonth => month,
                _ => unreachable!(),
            })
        }
        DateGetter::UtcDay => f64::from(utc_day_from_millis(millis)),
        DateGetter::UtcHours => f64::from(utc_hours_from_millis(millis)),
        DateGetter::UtcMilliseconds => f64::from(utc_milliseconds_from_millis(millis)),
        DateGetter::UtcMinutes => f64::from(utc_minutes_from_millis(millis)),
        DateGetter::UtcSeconds => f64::from(utc_seconds_from_millis(millis)),
    }
}

#[inline(never)]
pub(super) fn fast_date_get(object: &ObjectRef, getter: DateGetter) -> Option<Value> {
    Some(Value::number(eval_date_getter(
        object.date_value()?,
        getter,
    )))
}

#[inline(never)]
pub(crate) fn native_date_get(
    this_value: Value,
    getter: DateGetter,
) -> Result<Value, RuntimeError> {
    Ok(Value::number(eval_date_getter(
        date_value(this_value)?,
        getter,
    )))
}
