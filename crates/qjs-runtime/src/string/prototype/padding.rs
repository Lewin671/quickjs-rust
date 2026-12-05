use crate::{
    JsString, RuntimeError, Value, to_js_string_with_env, to_length_with_env,
    value::JsStringBuilder,
};

use super::super::indexing::this_js_string_value;

#[derive(Clone, Copy)]
pub(crate) enum StringPadKind {
    Start,
    End,
}

pub(crate) fn native_string_prototype_pad(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
    kind: StringPadKind,
) -> Result<Value, RuntimeError> {
    let value = this_js_string_value(this_value, env)?;
    let max_length = to_length_with_env(
        argument_values
            .first()
            .cloned()
            .unwrap_or(Value::undefined()),
        env,
    )?;
    let string_length = value.len_units();
    if max_length <= string_length {
        return Ok(Value::string(value));
    }
    if max_length > super::MAX_STRING_LENGTH {
        return Err(RuntimeError {
            thrown: None,
            message: "RangeError: invalid string length".to_owned(),
        });
    }

    let fill_string = match argument_values
        .get(1)
        .cloned()
        .unwrap_or(Value::undefined())
        .into_owned()
    {
        crate::ValueOwned::Undefined => JsString::from(" "),
        value => {
            let value = value.into_value();
            to_js_string_with_env(value, env)?
        }
    };
    if fill_string.is_empty() {
        return Ok(Value::string(value));
    }

    let fill_length = max_length - string_length;
    let mut builder = JsStringBuilder::with_capacity(max_length);
    match kind {
        StringPadKind::Start => {
            push_repeated_prefix(&mut builder, &fill_string, fill_length);
            builder.push_js_string(&value);
        }
        StringPadKind::End => {
            builder.push_js_string(&value);
            push_repeated_prefix(&mut builder, &fill_string, fill_length);
        }
    }
    Ok(Value::string(builder.finish()))
}

fn push_repeated_prefix(builder: &mut JsStringBuilder, pattern: &JsString, length: usize) {
    let pat_len = pattern.len_units();
    let full_repeats = length / pat_len;
    let remainder = length % pat_len;
    for _ in 0..full_repeats {
        builder.push_js_string(pattern);
    }
    if remainder > 0 {
        builder.push_slice(pattern, 0, remainder);
    }
}
