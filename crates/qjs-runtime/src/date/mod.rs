mod accessors;
mod constructor;
mod format;
mod install;
mod iso;
mod legacy;
mod mutation;
mod value;

pub(crate) use accessors::{
    fast_date_get_time, fast_date_get_timezone_offset, fast_date_get_utc_date,
    fast_date_get_utc_day, fast_date_get_utc_full_year, fast_date_get_utc_hours,
    fast_date_get_utc_milliseconds, fast_date_get_utc_minutes, fast_date_get_utc_month,
    fast_date_get_utc_seconds, fast_date_get_year, native_date_prototype_get_time,
    native_date_prototype_get_timezone_offset, native_date_prototype_get_utc_date,
    native_date_prototype_get_utc_day, native_date_prototype_get_utc_full_year,
    native_date_prototype_get_utc_hours, native_date_prototype_get_utc_milliseconds,
    native_date_prototype_get_utc_minutes, native_date_prototype_get_utc_month,
    native_date_prototype_get_utc_seconds, native_date_prototype_get_year,
    native_date_prototype_value_of,
};
pub(crate) use constructor::{
    fast_construct_date_from_number, fast_date_utc, native_date, native_date_now,
    native_date_parse, native_date_utc,
};
pub(crate) use format::{
    fast_date_to_date_string, fast_date_to_iso_string, fast_date_to_string,
    fast_date_to_time_string, fast_date_to_utc_string, native_date_prototype_to_date_string,
    native_date_prototype_to_iso_string, native_date_prototype_to_json,
    native_date_prototype_to_primitive, native_date_prototype_to_string,
    native_date_prototype_to_time_string, native_date_prototype_to_utc_string,
};
pub(crate) use install::install_date;
pub(crate) use mutation::{
    fast_date_set_time, fast_date_set_utc_date, fast_date_set_utc_full_year,
    fast_date_set_utc_hours, fast_date_set_utc_milliseconds, fast_date_set_utc_minutes,
    fast_date_set_utc_month, fast_date_set_utc_seconds, fast_date_set_year,
    native_date_prototype_set_time, native_date_prototype_set_utc_date,
    native_date_prototype_set_utc_full_year, native_date_prototype_set_utc_hours,
    native_date_prototype_set_utc_milliseconds, native_date_prototype_set_utc_minutes,
    native_date_prototype_set_utc_month, native_date_prototype_set_utc_seconds,
    native_date_prototype_set_year,
};
pub(crate) use value::is_date_object;

/// Pure zero-JS-reentry fast path for `Date` static and prototype methods.
///
/// Soundness invariant: returns `None` without mutating observable state for
/// non-Date receivers, non-`Number` coerced arguments, or unrecognized natives,
/// deferring `TypeError`s and `ToNumber` side effects to the full native path.
#[inline(always)]
pub(crate) fn try_fast_date_native(
    native: crate::NativeFunction,
    this_value: &crate::Value,
    argument_values: &[crate::Value],
) -> Option<crate::Value> {
    use crate::NativeFunction;
    match native {
        NativeFunction::DateNow => native_date_now().ok(),
        NativeFunction::DateUtc => fast_date_utc(argument_values),
        NativeFunction::DatePrototypeGetTime | NativeFunction::DatePrototypeValueOf => {
            fast_date_get_time(this_value.as_object()?)
        }
        NativeFunction::DatePrototypeGetTimezoneOffset => {
            fast_date_get_timezone_offset(this_value.as_object()?)
        }
        NativeFunction::DatePrototypeGetYear => fast_date_get_year(this_value.as_object()?),
        NativeFunction::DatePrototypeGetUtcDate => fast_date_get_utc_date(this_value.as_object()?),
        NativeFunction::DatePrototypeGetUtcDay => fast_date_get_utc_day(this_value.as_object()?),
        NativeFunction::DatePrototypeGetUtcFullYear => {
            fast_date_get_utc_full_year(this_value.as_object()?)
        }
        NativeFunction::DatePrototypeGetUtcHours => {
            fast_date_get_utc_hours(this_value.as_object()?)
        }
        NativeFunction::DatePrototypeGetUtcMilliseconds => {
            fast_date_get_utc_milliseconds(this_value.as_object()?)
        }
        NativeFunction::DatePrototypeGetUtcMinutes => {
            fast_date_get_utc_minutes(this_value.as_object()?)
        }
        NativeFunction::DatePrototypeGetUtcMonth => {
            fast_date_get_utc_month(this_value.as_object()?)
        }
        NativeFunction::DatePrototypeGetUtcSeconds => {
            fast_date_get_utc_seconds(this_value.as_object()?)
        }
        NativeFunction::DatePrototypeSetTime => {
            fast_date_set_time(this_value.as_object()?, argument_values)
        }
        NativeFunction::DatePrototypeSetYear => {
            fast_date_set_year(this_value.as_object()?, argument_values)
        }
        NativeFunction::DatePrototypeSetUtcFullYear => {
            fast_date_set_utc_full_year(this_value.as_object()?, argument_values)
        }
        NativeFunction::DatePrototypeSetUtcMonth => {
            fast_date_set_utc_month(this_value.as_object()?, argument_values)
        }
        NativeFunction::DatePrototypeSetUtcDate => {
            fast_date_set_utc_date(this_value.as_object()?, argument_values)
        }
        NativeFunction::DatePrototypeSetUtcHours => {
            fast_date_set_utc_hours(this_value.as_object()?, argument_values)
        }
        NativeFunction::DatePrototypeSetUtcMinutes => {
            fast_date_set_utc_minutes(this_value.as_object()?, argument_values)
        }
        NativeFunction::DatePrototypeSetUtcSeconds => {
            fast_date_set_utc_seconds(this_value.as_object()?, argument_values)
        }
        NativeFunction::DatePrototypeSetUtcMilliseconds => {
            fast_date_set_utc_milliseconds(this_value.as_object()?, argument_values)
        }
        NativeFunction::DatePrototypeToISOString => {
            fast_date_to_iso_string(this_value.as_object()?)
        }
        NativeFunction::DatePrototypeToUtcString => {
            fast_date_to_utc_string(this_value.as_object()?)
        }
        NativeFunction::DatePrototypeToDateString => {
            fast_date_to_date_string(this_value.as_object()?)
        }
        NativeFunction::DatePrototypeToString => fast_date_to_string(this_value.as_object()?),
        NativeFunction::DatePrototypeToTimeString => {
            fast_date_to_time_string(this_value.as_object()?)
        }
        _ => None,
    }
}

const MS_PER_DAY: f64 = 86_400_000.0;
const MS_PER_HOUR: f64 = 3_600_000.0;
const MS_PER_MINUTE: f64 = 60_000.0;
const MS_PER_SECOND: f64 = 1_000.0;
