use std::collections::HashMap;

use crate::{
    Function, JsString, ObjectRef, Property, RuntimeError, Value, function_prototype,
    property_value, symbol, to_js_string_with_env, to_length_with_env, to_number_with_env,
    to_uint16_with_env, value::JsStringBuilder,
};

pub(crate) fn native_string(
    function: &Function,
    this_value: Value,
    argument_values: &[Value],
    is_construct: bool,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let value = match argument_values
        .first()
        .cloned()
        .map(crate::Value::into_owned)
    {
        // `String(symbol)` (non-construct) returns the descriptive string;
        // `new String(symbol)` falls through to ToString, which throws.
        Some(crate::ValueOwned::Object(object))
            if !is_construct && symbol::is_symbol_primitive(&object) =>
        {
            symbol::symbol_descriptive_string(&object)
        }
        Some(value) => {
            let value = value.into_value();
            to_js_string_with_env(value, env)?
        }
        None => JsString::default(),
    };
    if !is_construct {
        return Ok(Value::string(value));
    }

    let object = match this_value.into_owned() {
        crate::ValueOwned::Object(object) => object,
        _ => ObjectRef::with_prototype_slot(
            HashMap::new(),
            crate::native_construct_prototype_slot(function, env)?,
            env.realm().atoms(),
        ),
    };
    define_string_data(&object, &value, env);
    Ok(Value::object(object))
}

/// `new String(value)` for a string or number `value`, whose conversion
/// runs no user code, built directly (see
/// `function::construct_intrinsic_directly`).
pub(crate) fn construct_string_wrapper(
    function: &Function,
    argument_values: &[Value],
    _env: &crate::context::Context<'_>,
) -> Option<Value> {
    let text = match (argument_values.first()?).view() {
        crate::ValueView::String(text) => text.clone(),
        crate::ValueView::Number(number) => {
            JsString::from(crate::number::number_to_js_string(number))
        }
        _ => return None,
    };
    let length = text.len_units() as f64;
    let realm = function.creation_realm();
    let properties = realm.string_wrapper_store(
        realm
            .string_prototype()
            .or_else(|| function_prototype(function)),
        length,
    );
    let object = ObjectRef::from_string_named(properties, text);
    Some(Value::object(object))
}

pub(crate) fn native_string_from_char_code(
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    if argument_values.len() == 1 {
        let code_unit = to_uint16_with_env(argument_values[0].clone(), env)?;
        return Ok(Value::string(JsString::from_code_unit(code_unit)));
    }
    let mut builder = JsStringBuilder::with_capacity(argument_values.len());
    for value in argument_values.iter().cloned() {
        let code_unit = to_uint16_with_env(value, env)?;
        builder.push_unit(code_unit);
    }
    Ok(Value::string(builder.finish()))
}

pub(crate) fn native_string_from_code_point(
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    if let Some(result) = string_from_code_point_numbers(argument_values) {
        return result.map(Value::string);
    }

    let mut builder = JsStringBuilder::with_capacity(argument_values.len());
    for value in argument_values.iter().cloned() {
        let code_point = to_code_point(value, env)?;
        builder.push_code_point(code_point);
    }
    Ok(Value::string(builder.finish()))
}

pub(crate) fn string_from_code_point_numbers(
    argument_values: &[Value],
) -> Option<Result<JsString, RuntimeError>> {
    if !argument_values
        .iter()
        .all(|value| matches!(value.view(), crate::ValueView::Number(_)))
    {
        return None;
    }
    if argument_values.len() == 1 {
        let crate::ValueView::Number(number) = argument_values[0].view() else {
            unreachable!();
        };
        return Some(code_point_from_number(number).map(JsString::from_code_point));
    }
    let mut builder = JsStringBuilder::with_capacity(argument_values.len());
    for value in argument_values {
        let crate::ValueView::Number(number) = value.view() else {
            unreachable!("all values were checked as numbers");
        };
        match code_point_from_number(number) {
            Ok(code_point) => builder.push_code_point(code_point),
            Err(error) => return Some(Err(error)),
        }
    }
    Some(Ok(builder.finish()))
}

pub(crate) fn native_string_raw(
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let template = require_object_coercible(
        argument_values
            .first()
            .cloned()
            .unwrap_or(Value::undefined()),
        "String.raw template",
    )?;
    let raw = require_object_coercible(property_value(template, "raw", env)?, "String.raw raw")?;
    let raw_length = to_length_with_env(property_value(raw.clone(), "length", env)?, env)?;
    if raw_length == 0 {
        return Ok(Value::string(JsString::default()));
    }

    let mut builder = JsStringBuilder::with_capacity(raw_length * 4);
    for index in 0..raw_length {
        let raw_segment = property_value(raw.clone(), &index.to_string(), env)?;
        builder.push_js_string(&to_js_string_with_env(raw_segment, env)?);
        if index + 1 < raw_length
            && let Some(substitution) = argument_values.get(index + 1).cloned()
        {
            builder.push_js_string(&to_js_string_with_env(substitution, env)?);
        }
    }
    Ok(Value::string(builder.finish()))
}

fn to_code_point(value: Value, env: &mut crate::context::Context<'_>) -> Result<u32, RuntimeError> {
    let number = to_number_with_env(value, env)?;
    code_point_from_number(number)
}

fn code_point_from_number(number: f64) -> Result<u32, RuntimeError> {
    if !number.is_finite() || number < 0.0 || number > 0x10FFFF as f64 || number.trunc() != number {
        return Err(from_code_point_range_error());
    }
    Ok(number as u32)
}

fn from_code_point_range_error() -> RuntimeError {
    RuntimeError {
        thrown: None,
        message: "RangeError: String.fromCodePoint code point must be an integer in [0, 0x10FFFF]"
            .to_owned(),
    }
}

fn require_object_coercible(value: Value, context: &str) -> Result<Value, RuntimeError> {
    match value.into_owned() {
        crate::ValueOwned::Null | crate::ValueOwned::Undefined => Err(RuntimeError {
            thrown: None,
            message: format!("TypeError: {context} must be object coercible"),
        }),
        value => {
            let value = value.into_value();
            Ok(value)
        }
    }
}

/// Installs a String object's internal data and `length`, and defers its
/// ordinary non-writable index properties, one per UTF-16 code unit.
pub(crate) fn define_string_data(
    object: &ObjectRef,
    value: &JsString,
    env: &crate::context::Context<'_>,
) {
    let keys = env.realm().string_object_keys();
    object.set_string_data(value.clone());
    object.defer_string_indices();
    object.define_shared_property(
        keys.length(),
        Property::data(Value::number(value.len_units() as f64), false, false, false),
    );
}

pub(crate) fn string_object_value(object: &ObjectRef) -> Option<JsString> {
    object.string_data()
}

pub(crate) fn is_string_object(object: &ObjectRef) -> bool {
    object.string_data().is_some()
}
