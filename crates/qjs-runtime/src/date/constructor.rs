use std::collections::HashMap;

use crate::{
    Function, ObjectRef, PreferredType, RuntimeError, Value,
    date::{
        MS_PER_DAY,
        value::{
            current_time_ms, date_value_from_object, define_date_value, is_date_object,
            parse_date_string, time_clip, time_from_components,
        },
    },
    to_number_with_env, to_primitive_with_hint,
};

pub(crate) fn native_date(
    function: &Function,
    this_value: Value,
    argument_values: &[Value],
    is_construct: bool,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    if !is_construct {
        return Ok(Value::string(
            super::iso::format_local_string(current_time_ms()).into(),
        ));
    }

    let date_value = construct_date_value(argument_values, env)?;
    let object = match this_value.into_owned() {
        crate::ValueOwned::Object(object) => object,
        _ => ObjectRef::with_prototype_slot(
            HashMap::new(),
            crate::native_construct_prototype_slot(function, env)?,
            env.realm().atoms(),
        ),
    };
    define_date_value(&object, date_value);
    Ok(Value::object(object))
}

pub(crate) fn fast_construct_date_from_number(
    constructor: Value,
    date_value: f64,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let prototype = crate::property::get_prototype_from_constructor(
        &constructor,
        Some(crate::NativeFunction::Date),
        match (constructor).view() {
            crate::ValueView::Function(function) => Some(function),
            _ => None,
        },
        env,
    )?;
    let object = ObjectRef::with_prototype_slot(HashMap::new(), prototype, env.realm().atoms());
    define_date_value(&object, time_clip(date_value));
    Ok(Value::object(object))
}

pub(crate) fn native_date_now() -> Result<Value, RuntimeError> {
    Ok(Value::number(current_time_ms()))
}

pub(crate) fn native_date_parse(
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    match argument_values.first().as_ref().map(|v| v.view()) {
        Some(crate::ValueView::String(source)) => Ok(Value::number(parse_date_string(source))),
        Some(value) => Ok(Value::number(parse_date_string(
            &crate::to_js_string_with_env(value.to_value(), env)?,
        ))),
        None => Ok(Value::number(f64::NAN)),
    }
}

pub(crate) fn native_date_utc(
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    Ok(Value::number(time_clip(date_utc_from_arguments(
        argument_values,
        env,
    )?)))
}

fn construct_date_value(
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<f64, RuntimeError> {
    if argument_values.is_empty() {
        return Ok(current_time_ms());
    }
    if argument_values.len() == 1 {
        return match (argument_values[0]).view() {
            crate::ValueView::String(source) => Ok(parse_date_string(source)),
            // `new Date(dateObject)` copies the existing [[DateValue]] directly,
            // without invoking ToPrimitive/valueOf/toString on the argument.
            crate::ValueView::Object(object) if is_date_object(object) => {
                date_value_from_object(object).map(time_clip)
            }
            value => {
                let primitive =
                    to_primitive_with_hint(value.to_value(), PreferredType::Default, env)?;
                match primitive.into_owned() {
                    crate::ValueOwned::String(source) => Ok(parse_date_string(&source)),
                    value => {
                        let value = value.into_value();
                        to_number_with_env(value, env).map(time_clip)
                    }
                }
            }
        };
    }
    date_utc_from_arguments(argument_values, env).map(time_clip)
}

pub(crate) fn fast_date_utc(argument_values: &[Value]) -> Option<Value> {
    const DEFAULTS: [f64; 7] = [f64::NAN, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0];
    let mut values = DEFAULTS;
    for (slot, arg) in values.iter_mut().zip(argument_values.iter()) {
        *slot = match arg.view() {
            crate::ValueView::Number(n) => n,
            crate::ValueView::Undefined => f64::NAN,
            crate::ValueView::Null => 0.0,
            crate::ValueView::Boolean(b) => {
                if b {
                    1.0
                } else {
                    0.0
                }
            }
            _ => return None,
        };
    }
    Some(Value::number(time_clip(date_utc_from_numbers(values))))
}

fn date_utc_from_arguments(
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<f64, RuntimeError> {
    let values = [
        optional_utc_number(argument_values, 0, f64::NAN, env)?,
        optional_utc_number(argument_values, 1, 0.0, env)?,
        optional_utc_number(argument_values, 2, 1.0, env)?,
        optional_utc_number(argument_values, 3, 0.0, env)?,
        optional_utc_number(argument_values, 4, 0.0, env)?,
        optional_utc_number(argument_values, 5, 0.0, env)?,
        optional_utc_number(argument_values, 6, 0.0, env)?,
    ];
    Ok(date_utc_from_numbers(values))
}

fn date_utc_from_numbers(values: [f64; 7]) -> f64 {
    if values.into_iter().any(|value| !value.is_finite()) {
        return f64::NAN;
    }
    let [year, month, date, hours, minutes, seconds, millis] = values;

    let year_integer = year.trunc();
    let year = if (0.0..=99.0).contains(&year_integer) {
        year_integer + 1900.0
    } else {
        year
    };
    make_day(year, month, date) * MS_PER_DAY + time_from_components(hours, minutes, seconds, millis)
}

fn optional_utc_number(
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

fn make_day(year: f64, month: f64, date: f64) -> f64 {
    let month = month.trunc();
    let month_years = (month / 12.0).floor();
    let year = year.trunc() + month_years;
    let month = month - month_years * 12.0;
    days_from_civil_number(year, month + 1.0, 1.0) + date.trunc() - 1.0
}

fn days_from_civil_number(year: f64, month: f64, day: f64) -> f64 {
    let year = year - if month <= 2.0 { 1.0 } else { 0.0 };
    let era = (year / 400.0).floor();
    let year_of_era = year - era * 400.0;
    let month_for_year = month + if month > 2.0 { -3.0 } else { 9.0 };
    let day_of_year = ((153.0 * month_for_year + 2.0) / 5.0).floor() + day - 1.0;
    let day_of_era = year_of_era * 365.0 + (year_of_era / 4.0).floor()
        - (year_of_era / 100.0).floor()
        + day_of_year;
    era * 146_097.0 + day_of_era - 719_468.0
}
