use std::time::{SystemTime, UNIX_EPOCH};

use crate::{
    ObjectRef, RuntimeError, Value,
    date::{
        MS_PER_DAY, MS_PER_HOUR, MS_PER_MINUTE, MS_PER_SECOND,
        iso::{days_from_civil, parse_formatted_string, parse_iso_string},
        legacy::parse_legacy_string,
    },
};

pub(super) fn define_date_value(object: &ObjectRef, value: f64) {
    object.set_date_value(value);
}

pub(crate) fn is_date_object(object: &ObjectRef) -> bool {
    object.date_value().is_some()
}

pub(super) fn parse_date_string(source: &crate::JsString) -> f64 {
    let parse_str = |text: &str| {
        parse_iso_string(text)
            .or_else(|| parse_formatted_string(text))
            .or_else(|| parse_legacy_string(text))
            .map(time_clip)
            .unwrap_or(f64::NAN)
    };
    if let Some(ascii) = source.as_ascii() {
        parse_str(ascii)
    } else {
        parse_str(&source.to_utf8_lossy())
    }
}

pub(super) fn date_value(this_value: Value) -> Result<f64, RuntimeError> {
    // One lookup of the time value, which is also the Date check.
    let crate::ValueView::Object(object) = (this_value).view() else {
        return Err(RuntimeError {
            thrown: None,
            message: "Date method receiver is not an object".to_owned(),
        });
    };
    date_value_from_object(object)
}

pub(super) fn date_value_from_object(object: &ObjectRef) -> Result<f64, RuntimeError> {
    match object.date_value() {
        Some(value) => Ok(value),
        _ => Err(RuntimeError {
            thrown: None,
            message: "Date method receiver is not a Date object".to_owned(),
        }),
    }
}

pub(super) fn date_object(this_value: Value) -> Result<ObjectRef, RuntimeError> {
    let crate::ValueOwned::Object(object) = this_value.into_owned() else {
        return Err(RuntimeError {
            thrown: None,
            message: "Date method receiver is not an object".to_owned(),
        });
    };
    if is_date_object(&object) {
        Ok(object)
    } else {
        Err(RuntimeError {
            thrown: None,
            message: "Date method receiver is not a Date object".to_owned(),
        })
    }
}

pub(super) fn time_clip(time: f64) -> f64 {
    if !time.is_finite() || time.abs() > 8_640_000_000_000_000.0 {
        f64::NAN
    } else {
        time.trunc() + 0.0
    }
}

pub(super) fn utc_time_from_components(
    year: f64,
    month: f64,
    date: f64,
    time_within_day: f64,
) -> f64 {
    if [year, month, date, time_within_day]
        .into_iter()
        .any(|value| !value.is_finite())
    {
        return f64::NAN;
    }
    let month_index = month.trunc() as i32;
    let year = year.trunc() as i32 + month_index.div_euclid(12);
    let month = month_index.rem_euclid(12) + 1;
    days_from_civil(year, month, date.trunc() as i32) as f64 * MS_PER_DAY + time_within_day
}

pub(super) fn time_within_day(time: f64) -> f64 {
    time - (time / MS_PER_DAY).floor() * MS_PER_DAY
}

pub(super) fn time_from_components(hours: f64, minutes: f64, seconds: f64, millis: f64) -> f64 {
    if [hours, minutes, seconds, millis]
        .into_iter()
        .any(|value| !value.is_finite())
    {
        return f64::NAN;
    }
    hours.trunc() * MS_PER_HOUR
        + minutes.trunc() * MS_PER_MINUTE
        + seconds.trunc() * MS_PER_SECOND
        + millis.trunc()
}

pub(super) fn current_time_ms() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as f64)
        .unwrap_or_else(|error| -(error.duration().as_millis() as f64))
}
