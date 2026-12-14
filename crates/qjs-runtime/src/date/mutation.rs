use crate::{
    ObjectRef, RuntimeError, Value,
    date::{
        iso::utc_date_time,
        value::{
            date_object, date_value_from_object, define_date_value, is_date_object, time_clip,
            time_from_components, time_within_day, utc_time_from_components,
        },
    },
    to_number_with_env,
};

#[inline]
pub(crate) fn fast_date_set_time(object: &ObjectRef, argument_values: &[Value]) -> Option<Value> {
    if !is_date_object(object) {
        return None;
    }
    let time = match argument_values.first().map(Value::view) {
        None | Some(crate::ValueView::Undefined) => f64::NAN,
        Some(crate::ValueView::Number(number)) => number,
        _ => return None,
    };
    let clipped = time_clip(time);
    define_date_value(object, clipped);
    Some(Value::number(clipped))
}

#[inline]
pub(crate) fn fast_date_set_year(object: &ObjectRef, argument_values: &[Value]) -> Option<Value> {
    let millis = object.date_value()?;
    let year = argument_values.first()?.as_number()?;
    Some(Value::number(apply_set_year(object, millis, year)))
}

#[inline]
pub(crate) fn fast_date_set_utc_full_year(
    object: &ObjectRef,
    argument_values: &[Value],
) -> Option<Value> {
    let millis = object.date_value()?;
    let year = argument_values.first()?.as_number()?;
    let opt_month = match argument_values.get(1) {
        Some(value) => Some(value.as_number()?),
        None => None,
    };
    let opt_date = match argument_values.get(2) {
        Some(value) => Some(value.as_number()?),
        None => None,
    };
    let base = if millis.is_nan() { 0.0 } else { millis };
    let components = utc_date_time(base);
    let month = opt_month.unwrap_or_else(|| f64::from(components.month));
    let date = opt_date.unwrap_or_else(|| f64::from(components.date));
    let updated = time_clip(utc_time_from_components(
        year,
        month,
        date,
        time_within_day(base),
    ));
    define_date_value(object, updated);
    Some(Value::number(updated))
}

#[inline]
pub(crate) fn fast_date_set_utc_month(
    object: &ObjectRef,
    argument_values: &[Value],
) -> Option<Value> {
    let millis = object.date_value()?;
    let month = argument_values.first()?.as_number()?;
    let opt_date = match argument_values.get(1) {
        Some(value) => Some(value.as_number()?),
        None => None,
    };
    if !millis.is_finite() {
        return Some(Value::number(f64::NAN));
    }
    let components = utc_date_time(millis);
    let date = opt_date.unwrap_or_else(|| f64::from(components.date));
    let updated = time_clip(utc_time_from_components(
        f64::from(components.year),
        month,
        date,
        time_within_day(millis),
    ));
    define_date_value(object, updated);
    Some(Value::number(updated))
}

#[inline]
pub(crate) fn fast_date_set_utc_date(
    object: &ObjectRef,
    argument_values: &[Value],
) -> Option<Value> {
    let millis = object.date_value()?;
    let date = argument_values.first()?.as_number()?;
    if !millis.is_finite() {
        return Some(Value::number(f64::NAN));
    }
    let components = utc_date_time(millis);
    let updated = time_clip(utc_time_from_components(
        f64::from(components.year),
        f64::from(components.month),
        date,
        time_within_day(millis),
    ));
    define_date_value(object, updated);
    Some(Value::number(updated))
}

#[inline]
pub(crate) fn fast_date_set_utc_hours(
    object: &ObjectRef,
    argument_values: &[Value],
) -> Option<Value> {
    fast_set_utc_time_fields(object, argument_values, 0)
}

#[inline]
pub(crate) fn fast_date_set_utc_minutes(
    object: &ObjectRef,
    argument_values: &[Value],
) -> Option<Value> {
    fast_set_utc_time_fields(object, argument_values, 1)
}

#[inline]
pub(crate) fn fast_date_set_utc_seconds(
    object: &ObjectRef,
    argument_values: &[Value],
) -> Option<Value> {
    fast_set_utc_time_fields(object, argument_values, 2)
}

#[inline]
pub(crate) fn fast_date_set_utc_milliseconds(
    object: &ObjectRef,
    argument_values: &[Value],
) -> Option<Value> {
    fast_set_utc_time_fields(object, argument_values, 3)
}

fn fast_set_utc_time_fields(
    object: &ObjectRef,
    argument_values: &[Value],
    first_field: usize,
) -> Option<Value> {
    let millis = object.date_value()?;
    if argument_values.is_empty() {
        return None;
    }
    let count = argument_values.len().min(4 - first_field);
    let mut parsed = [0.0; 4];
    for (slot, argument) in parsed.iter_mut().zip(argument_values.iter().take(count)) {
        *slot = argument.as_number()?.trunc();
    }
    if !millis.is_finite() {
        return Some(Value::number(f64::NAN));
    }
    let components = utc_date_time(millis);
    let mut time_fields = [
        f64::from(components.hours),
        f64::from(components.minutes),
        f64::from(components.seconds),
        f64::from(components.milliseconds),
    ];
    for (offset, value) in parsed.iter().take(count).enumerate() {
        time_fields[first_field + offset] = *value;
    }
    let updated = time_clip(
        millis - time_within_day(millis)
            + time_from_components(
                time_fields[0],
                time_fields[1],
                time_fields[2],
                time_fields[3],
            ),
    );
    define_date_value(object, updated);
    Some(Value::number(updated))
}

fn apply_set_year(object: &ObjectRef, millis: f64, year: f64) -> f64 {
    if year.is_nan() {
        define_date_value(object, f64::NAN);
        return f64::NAN;
    }
    let base = if millis.is_nan() { 0.0 } else { millis };
    let components = utc_date_time(base);
    let integer_year = year.trunc();
    let full_year = if (0.0..=99.0).contains(&integer_year) {
        integer_year + 1900.0
    } else {
        year
    };
    let updated = time_clip(utc_time_from_components(
        full_year,
        f64::from(components.month),
        f64::from(components.date),
        time_within_day(base),
    ));
    define_date_value(object, updated);
    updated
}

pub(crate) fn native_date_prototype_set_time(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let object = date_object(this_value)?;
    let time = to_number_with_env(
        argument_values
            .first()
            .cloned()
            .unwrap_or(Value::undefined()),
        env,
    )?;
    let clipped = time_clip(time);
    define_date_value(&object, clipped);
    Ok(Value::number(clipped))
}

pub(crate) fn native_date_prototype_set_year(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let object = date_object(this_value)?;
    let millis = date_value_from_object(&object)?;
    let year = to_number_with_env(
        argument_values
            .first()
            .cloned()
            .unwrap_or(Value::undefined()),
        env,
    )?;
    Ok(Value::number(apply_set_year(&object, millis, year)))
}

pub(crate) fn native_date_prototype_set_utc_full_year(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let object = date_object(this_value)?;
    let millis = date_value_from_object(&object)?;
    let base = if millis.is_nan() { 0.0 } else { millis };
    let components = utc_date_time(base);
    let year = to_number_with_env(
        argument_values
            .first()
            .cloned()
            .unwrap_or(Value::undefined()),
        env,
    )?;
    let month = optional_number(argument_values, 1, f64::from(components.month), env)?;
    let date = optional_number(argument_values, 2, f64::from(components.date), env)?;
    let updated = time_clip(utc_time_from_components(
        year,
        month,
        date,
        time_within_day(base),
    ));
    define_date_value(&object, updated);
    Ok(Value::number(updated))
}

pub(crate) fn native_date_prototype_set_utc_date(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let object = date_object(this_value)?;
    let millis = date_value_from_object(&object)?;
    let components = if millis.is_finite() {
        utc_date_time(millis)
    } else {
        utc_date_time(0.0)
    };
    let date = to_number_with_env(
        argument_values
            .first()
            .cloned()
            .unwrap_or(Value::undefined()),
        env,
    )?;
    if !millis.is_finite() {
        return Ok(Value::number(f64::NAN));
    }
    let updated = time_clip(utc_time_from_components(
        f64::from(components.year),
        f64::from(components.month),
        date,
        time_within_day(millis),
    ));
    define_date_value(&object, updated);
    Ok(Value::number(updated))
}

pub(crate) fn native_date_prototype_set_utc_hours(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    set_utc_time_fields(this_value, argument_values, 0, env)
}

pub(crate) fn native_date_prototype_set_utc_milliseconds(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    set_utc_time_fields(this_value, argument_values, 3, env)
}

pub(crate) fn native_date_prototype_set_utc_minutes(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    set_utc_time_fields(this_value, argument_values, 1, env)
}

pub(crate) fn native_date_prototype_set_utc_month(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let object = date_object(this_value)?;
    let millis = date_value_from_object(&object)?;
    let components = if millis.is_finite() {
        utc_date_time(millis)
    } else {
        utc_date_time(0.0)
    };
    let month = to_number_with_env(
        argument_values
            .first()
            .cloned()
            .unwrap_or(Value::undefined()),
        env,
    )?;
    let date = optional_number(argument_values, 1, f64::from(components.date), env)?;
    if !millis.is_finite() {
        return Ok(Value::number(f64::NAN));
    }
    let updated = time_clip(utc_time_from_components(
        f64::from(components.year),
        month,
        date,
        time_within_day(millis),
    ));
    define_date_value(&object, updated);
    Ok(Value::number(updated))
}

pub(crate) fn native_date_prototype_set_utc_seconds(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    set_utc_time_fields(this_value, argument_values, 2, env)
}

fn set_utc_time_fields(
    this_value: Value,
    argument_values: &[Value],
    first_field: usize,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let object = date_object(this_value)?;
    let millis = date_value_from_object(&object)?;
    let components = if millis.is_finite() {
        utc_date_time(millis)
    } else {
        utc_date_time(0.0)
    };
    let mut time_fields = [
        f64::from(components.hours),
        f64::from(components.minutes),
        f64::from(components.seconds),
        f64::from(components.milliseconds),
    ];
    for (offset, argument) in argument_values.iter().take(4 - first_field).enumerate() {
        time_fields[first_field + offset] = to_number_with_env(argument.clone(), env)?.trunc();
    }
    if argument_values.is_empty() {
        define_date_value(&object, f64::NAN);
        return Ok(Value::number(f64::NAN));
    }
    if !millis.is_finite() {
        return Ok(Value::number(f64::NAN));
    }
    let updated = time_clip(
        millis - time_within_day(millis)
            + time_from_components(
                time_fields[0],
                time_fields[1],
                time_fields[2],
                time_fields[3],
            ),
    );
    define_date_value(&object, updated);
    Ok(Value::number(updated))
}

fn optional_number(
    argument_values: &[Value],
    index: usize,
    default: f64,
    env: &mut crate::context::Context<'_>,
) -> Result<f64, RuntimeError> {
    argument_values
        .get(index)
        .cloned()
        .map(|value| to_number_with_env(value, env))
        .transpose()
        .map(|value| value.unwrap_or(default))
}
