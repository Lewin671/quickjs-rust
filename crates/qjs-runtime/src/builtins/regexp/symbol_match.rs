use crate::conversion::arg;
use crate::{
    ArrayRef, JsString, RuntimeError, Value, property_value, to_js_string_value_with_env,
    to_js_string_with_env, to_length_with_env,
};

pub(crate) fn native_regexp_prototype_match(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    if !this_value.is_object() {
        return Err(RuntimeError::type_error(
            "RegExp.prototype[Symbol.match] requires an object receiver",
        ));
    }

    let input = to_js_string_value_with_env(arg(argument_values, 0), env)?;
    let flags = to_js_string_with_env(property_value(this_value.clone(), "flags", env)?, env)?;
    let global = flags.contains_ascii(b'g');
    if !global {
        return super::exec::regexp_exec(this_value, &input, env);
    }

    let unicode = flags.contains_ascii(b'u') || flags.contains_ascii(b'v');
    super::exec::set_last_index(this_value.clone(), Value::number(0.0), "match", env)?;
    global_match(this_value, &input, unicode, env)
}

fn global_match(
    regexp: Value,
    input: &JsString,
    unicode: bool,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let mut matches = Vec::new();
    loop {
        let result = super::exec::regexp_exec(regexp.clone(), input, env)?;
        if matches!(result.view(), crate::ValueView::Null) {
            return if matches.is_empty() {
                Ok(Value::null())
            } else {
                Ok(Value::array(ArrayRef::new(env.realm(), matches)))
            };
        }

        let match_string = to_js_string_value_with_env(property_value(result, "0", env)?, env)?;
        let empty = match_string.is_empty();
        matches.push(Value::string(match_string));
        if empty {
            let last_index =
                to_length_with_env(property_value(regexp.clone(), "lastIndex", env)?, env)?;
            let next_index = crate::string::advance_js_string_index(input, last_index, unicode);
            super::exec::set_last_index(
                regexp.clone(),
                Value::number(next_index as f64),
                "match",
                env,
            )?;
        }
    }
}
