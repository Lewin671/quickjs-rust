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
pub(super) fn fast_date_set_time(object: &ObjectRef, argument_values: &[Value]) -> Option<Value> {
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
pub(super) fn fast_date_set_year(object: &ObjectRef, argument_values: &[Value]) -> Option<Value> {
    let millis = object.date_value()?;
    let year = argument_values.first()?.as_number()?;
    Some(Value::number(apply_set_year(object, millis, year)))
}

#[inline]
pub(super) fn fast_set_utc_date_fields(
    object: &ObjectRef,
    argument_values: &[Value],
    first_field: usize,
) -> Option<Value> {
    let millis = object.date_value()?;
    if argument_values.is_empty() {
        return None;
    }
    let count = argument_values.len().min(3 - first_field);
    let mut parsed = [0.0; 3];
    for (slot, argument) in parsed.iter_mut().zip(argument_values.iter().take(count)) {
        *slot = argument.as_number()?;
    }
    if first_field != 0 && !millis.is_finite() {
        return Some(Value::number(f64::NAN));
    }
    let base = if millis.is_finite() { millis } else { 0.0 };
    let components = utc_date_time(base);
    let mut fields = [
        f64::from(components.year),
        f64::from(components.month),
        f64::from(components.date),
    ];
    for (offset, value) in parsed.iter().take(count).enumerate() {
        fields[first_field + offset] = *value;
    }
    let updated = time_clip(utc_time_from_components(
        fields[0],
        fields[1],
        fields[2],
        time_within_day(base),
    ));
    define_date_value(object, updated);
    Some(Value::number(updated))
}

pub(super) fn fast_set_utc_time_fields(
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
    set_utc_date_fields(this_value, argument_values, 0, env)
}

pub(crate) fn native_date_prototype_set_utc_month(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    set_utc_date_fields(this_value, argument_values, 1, env)
}

pub(crate) fn native_date_prototype_set_utc_date(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    set_utc_date_fields(this_value, argument_values, 2, env)
}

pub(crate) fn native_date_prototype_set_utc_hours(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    set_utc_time_fields(this_value, argument_values, 0, env)
}

pub(crate) fn native_date_prototype_set_utc_minutes(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    set_utc_time_fields(this_value, argument_values, 1, env)
}

pub(crate) fn native_date_prototype_set_utc_seconds(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    set_utc_time_fields(this_value, argument_values, 2, env)
}

pub(crate) fn native_date_prototype_set_utc_milliseconds(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    set_utc_time_fields(this_value, argument_values, 3, env)
}

fn set_utc_date_fields(
    this_value: Value,
    argument_values: &[Value],
    first_field: usize,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let object = date_object(this_value)?;
    let millis = date_value_from_object(&object)?;
    let base = if millis.is_finite() { millis } else { 0.0 };
    let components = utc_date_time(base);
    let mut fields = [
        f64::from(components.year),
        f64::from(components.month),
        f64::from(components.date),
    ];
    fields[first_field] = to_number_with_env(
        argument_values
            .first()
            .cloned()
            .unwrap_or(Value::undefined()),
        env,
    )?;
    for offset in 1..(3 - first_field) {
        if let Some(argument) = argument_values.get(offset) {
            fields[first_field + offset] = to_number_with_env(argument.clone(), env)?;
        }
    }
    if first_field != 0 && !millis.is_finite() {
        return Ok(Value::number(f64::NAN));
    }
    let updated = time_clip(utc_time_from_components(
        fields[0],
        fields[1],
        fields[2],
        time_within_day(base),
    ));
    define_date_value(&object, updated);
    Ok(Value::number(updated))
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
