mod accessors;
mod constructor;
mod format;
mod install;
mod iso;
mod legacy;
mod mutation;
mod value;

use accessors::fast_date_get;
pub(crate) use accessors::{DateGetter, native_date_get};
pub(crate) use constructor::{
    fast_construct_date_from_number, fast_date_utc, native_date, native_date_now,
    native_date_parse, native_date_utc,
};
pub(crate) use format::{
    DateFormatKind, fast_date_to_date_string, fast_date_to_iso_string, fast_date_to_string,
    fast_date_to_time_string, fast_date_to_utc_string, native_date_format,
    native_date_prototype_to_json, native_date_prototype_to_primitive,
};
pub(crate) use install::install_date;
use mutation::{
    fast_date_set_time, fast_date_set_year, fast_set_utc_date_fields, fast_set_utc_time_fields,
};
pub(crate) use mutation::{
    native_date_prototype_set_time, native_date_prototype_set_year, set_utc_date_fields,
    set_utc_time_fields,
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
            fast_date_get(this_value.as_object()?, DateGetter::Time)
        }
        NativeFunction::DatePrototypeGetTimezoneOffset => {
            fast_date_get(this_value.as_object()?, DateGetter::TimezoneOffset)
        }
        NativeFunction::DatePrototypeGetYear => {
            fast_date_get(this_value.as_object()?, DateGetter::Year)
        }
        NativeFunction::DatePrototypeGetUtcDate => {
            fast_date_get(this_value.as_object()?, DateGetter::UtcDate)
        }
        NativeFunction::DatePrototypeGetUtcDay => {
            fast_date_get(this_value.as_object()?, DateGetter::UtcDay)
        }
        NativeFunction::DatePrototypeGetUtcFullYear => {
            fast_date_get(this_value.as_object()?, DateGetter::UtcFullYear)
        }
        NativeFunction::DatePrototypeGetUtcHours => {
            fast_date_get(this_value.as_object()?, DateGetter::UtcHours)
        }
        NativeFunction::DatePrototypeGetUtcMilliseconds => {
            fast_date_get(this_value.as_object()?, DateGetter::UtcMilliseconds)
        }
        NativeFunction::DatePrototypeGetUtcMinutes => {
            fast_date_get(this_value.as_object()?, DateGetter::UtcMinutes)
        }
        NativeFunction::DatePrototypeGetUtcMonth => {
            fast_date_get(this_value.as_object()?, DateGetter::UtcMonth)
        }
        NativeFunction::DatePrototypeGetUtcSeconds => {
            fast_date_get(this_value.as_object()?, DateGetter::UtcSeconds)
        }
        NativeFunction::DatePrototypeSetTime => {
            fast_date_set_time(this_value.as_object()?, argument_values)
        }
        NativeFunction::DatePrototypeSetYear => {
            fast_date_set_year(this_value.as_object()?, argument_values)
        }
        NativeFunction::DatePrototypeSetUtcFullYear => {
            fast_set_utc_date_fields(this_value.as_object()?, argument_values, 0)
        }
        NativeFunction::DatePrototypeSetUtcMonth => {
            fast_set_utc_date_fields(this_value.as_object()?, argument_values, 1)
        }
        NativeFunction::DatePrototypeSetUtcDate => {
            fast_set_utc_date_fields(this_value.as_object()?, argument_values, 2)
        }
        NativeFunction::DatePrototypeSetUtcHours => {
            fast_set_utc_time_fields(this_value.as_object()?, argument_values, 0)
        }
        NativeFunction::DatePrototypeSetUtcMinutes => {
            fast_set_utc_time_fields(this_value.as_object()?, argument_values, 1)
        }
        NativeFunction::DatePrototypeSetUtcSeconds => {
            fast_set_utc_time_fields(this_value.as_object()?, argument_values, 2)
        }
        NativeFunction::DatePrototypeSetUtcMilliseconds => {
            fast_set_utc_time_fields(this_value.as_object()?, argument_values, 3)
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
