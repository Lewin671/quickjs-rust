use std::fmt::Write as _;

use crate::value::{JsStringBuilder, StringUnits};
use crate::{
    JsString, ObjectRef, Property, PropertyKey, RuntimeError, Value, call_function, number,
    property_value, property_value_key, to_js_string_with_env, to_number_with_env,
};

use super::raw_json_value;

pub(crate) fn native_json_stringify(
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let value = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    let replacer = argument_values
        .get(1)
        .cloned()
        .unwrap_or(Value::undefined());
    let space = argument_values
        .get(2)
        .cloned()
        .unwrap_or(Value::undefined());
    let property_list = build_property_list(replacer.clone(), env)?;
    let replacer_fn = if is_callable(&replacer) {
        Some(replacer)
    } else {
        None
    };
    let mut state = StringifyContext {
        property_list,
        replacer_fn,
        gap: stringify_gap(space, env)?,
        stack: Vec::new(),
        indent: JsStringBuilder::new(),
    };
    let wrapper = ObjectRef::with_ordered_prototype(
        vec![("".to_owned(), value)],
        crate::object_prototype(env),
        env.realm().atoms(),
    );
    let mut output = JsStringBuilder::new();
    if serialize_json_property_into(
        &JsString::default(),
        Value::object(wrapper),
        &mut state,
        env,
        &mut output,
    )? {
        Ok(Value::string(output.finish()))
    } else {
        Ok(Value::undefined())
    }
}

struct StringifyContext {
    property_list: Option<Vec<JsString>>,
    replacer_fn: Option<Value>,
    gap: JsString,
    stack: Vec<Value>,
    indent: JsStringBuilder,
}

fn build_property_list(
    replacer: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Option<Vec<JsString>>, RuntimeError> {
    if is_callable(&replacer) || !is_array_like(&replacer, env)? {
        return Ok(None);
    }

    let length = crate::to_length_with_env(property_value(replacer.clone(), "length", env)?, env)?;
    let mut list = Vec::new();
    for index in 0..length {
        let item = property_value(replacer.clone(), &index.to_string(), env)?;
        let key = match item.into_owned() {
            crate::ValueOwned::String(value) => Some(value),
            crate::ValueOwned::Number(value) => {
                Some(JsString::from(number::number_to_js_string(value)))
            }
            crate::ValueOwned::Object(object)
                if wrapper_string_value(&object).is_some()
                    || wrapper_number_value(&object).is_some() =>
            {
                Some(to_js_string_with_env(Value::object(object), env)?)
            }
            _ => None,
        };
        if let Some(key) = key
            && !list.contains(&key)
        {
            list.push(key);
        }
    }
    Ok(Some(list))
}

fn stringify_gap(
    space: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<JsString, RuntimeError> {
    match space.into_owned() {
        crate::ValueOwned::Object(object) if wrapper_number_value(&object).is_some() => {
            let number = to_number_with_env(Value::object(object), env)?;
            Ok(number_gap(number))
        }
        crate::ValueOwned::Object(object) if wrapper_string_value(&object).is_some() => {
            let value = to_js_string_with_env(Value::object(object), env)?;
            Ok(value.slice_units(0, value.len_units().min(10)))
        }
        crate::ValueOwned::Number(number) => Ok(number_gap(number)),
        crate::ValueOwned::String(value) => Ok(value.slice_units(0, value.len_units().min(10))),
        _ => Ok(JsString::default()),
    }
}

fn number_gap(number: f64) -> JsString {
    if number.is_nan() || number <= 0.0 {
        return JsString::default();
    }
    let count = if number.is_infinite() {
        10
    } else {
        number.trunc().min(10.0) as usize
    };
    JsString::from_latin1(vec![b' '; count])
}

fn serialize_json_property_into(
    key: &JsString,
    holder: Value,
    ctx: &mut StringifyContext,
    env: &mut crate::context::Context<'_>,
    output: &mut JsStringBuilder,
) -> Result<bool, RuntimeError> {
    let value = property_value_key(holder.clone(), &PropertyKey::String(key.clone()), env)?;
    serialize_json_value_into(|| key.clone(), holder, value, ctx, env, output)
}

/// SerializeJSONProperty after the value is read: `key` is built only for a
/// `toJSON` method or a replacer, which receive it.
fn serialize_json_value_into(
    key: impl Fn() -> JsString,
    holder: Value,
    mut value: Value,
    ctx: &mut StringifyContext,
    env: &mut crate::context::Context<'_>,
    output: &mut JsStringBuilder,
) -> Result<bool, RuntimeError> {
    if matches!(
        value.view(),
        crate::ValueView::Array(_)
            | crate::ValueView::Object(_)
            | crate::ValueView::Function(_)
            | crate::ValueView::Proxy(_)
            | crate::ValueView::Map(_)
            | crate::ValueView::Set(_)
            | crate::ValueView::BigInt(_)
    ) {
        env.check_call_entry()?;
        let to_json = property_value(value.clone(), "toJSON", env)?;
        if is_callable(&to_json) {
            value = call_function(to_json, value, vec![Value::string(key())], env, false)?;
        }
    }
    if let Some(replacer) = &ctx.replacer_fn {
        env.check_call_entry()?;
        value = call_function(
            replacer.clone(),
            holder,
            vec![Value::string(key()), value],
            env,
            false,
        )?;
    }

    value = unbox_json_wrapper(value, env)?;
    match value.into_owned() {
        crate::ValueOwned::String(value) => {
            push_quoted_json_string(output, &value);
            Ok(true)
        }
        crate::ValueOwned::Number(value) if value.is_finite() => {
            number::push_number_to_builder(output, value);
            Ok(true)
        }
        crate::ValueOwned::Number(_) | crate::ValueOwned::Null => {
            output.push_str("null");
            Ok(true)
        }
        crate::ValueOwned::Boolean(true) => {
            output.push_str("true");
            Ok(true)
        }
        crate::ValueOwned::Boolean(false) => {
            output.push_str("false");
            Ok(true)
        }
        crate::ValueOwned::BigInt(_) => Err(RuntimeError {
            thrown: None,
            message: "TypeError: cannot serialize BigInt".to_owned(),
        }),
        value @ (crate::ValueOwned::Array(_) | crate::ValueOwned::Proxy(_)) => {
            let value = value.into_value();
            if is_array_like(&value, env)? {
                serialize_json_array_into(value, ctx, env, output)?;
            } else {
                serialize_json_object_into(value, ctx, env, output)?;
            }
            Ok(true)
        }
        crate::ValueOwned::Object(object) => {
            if crate::symbol::is_symbol_primitive(&object) {
                return Ok(false);
            }
            if let Some(raw_json) = raw_json_value(&object) {
                output.push_js_string(&raw_json);
                Ok(true)
            } else {
                serialize_json_object_into(Value::object(object), ctx, env, output)?;
                Ok(true)
            }
        }
        value @ (crate::ValueOwned::Map(_) | crate::ValueOwned::Set(_)) => {
            serialize_json_object_into(value.into_value(), ctx, env, output)?;
            Ok(true)
        }
        crate::ValueOwned::Function(_) | crate::ValueOwned::Undefined => Ok(false),
    }
}

fn serialize_json_array_into(
    value: Value,
    ctx: &mut StringifyContext,
    env: &mut crate::context::Context<'_>,
    output: &mut JsStringBuilder,
) -> Result<(), RuntimeError> {
    push_stack(value.clone(), ctx, env)?;
    let old_indent_len = ctx.indent.len_units();
    ctx.indent.push_js_string(&ctx.gap);
    let length = crate::to_length_with_env(property_value(value.clone(), "length", env)?, env)?;
    output.push_ascii_byte(b'[');
    for index in 0..length {
        if index > 0 {
            output.push_ascii_byte(b',');
        }
        if !ctx.gap.is_empty() {
            output.push_ascii_byte(b'\n');
            push_builder_contents(output, &ctx.indent);
        }
        // A present element of a plain array is read by index, without
        // formatting the index as a key.
        let element = match (value).view() {
            crate::ValueView::Array(elements) => elements.direct_dense_index_value(index),
            _ => None,
        };
        let written = match element {
            Some(element) => serialize_json_value_into(
                || JsString::from(index.to_string()),
                value.clone(),
                element,
                ctx,
                env,
                output,
            )?,
            None => {
                let index_key = JsString::from(index.to_string());
                serialize_json_property_into(&index_key, value.clone(), ctx, env, output)?
            }
        };
        if !written {
            output.push_str("null");
        }
    }
    ctx.indent.truncate(old_indent_len);
    if length > 0 && !ctx.gap.is_empty() {
        output.push_ascii_byte(b'\n');
        push_builder_contents(output, &ctx.indent);
    }
    output.push_ascii_byte(b']');
    ctx.stack.pop();
    Ok(())
}

fn serialize_json_object_into(
    value: Value,
    ctx: &mut StringifyContext,
    env: &mut crate::context::Context<'_>,
    output: &mut JsStringBuilder,
) -> Result<(), RuntimeError> {
    push_stack(value.clone(), ctx, env)?;
    let keys = if let Some(property_list) = &ctx.property_list {
        property_list.clone()
    } else {
        enumerable_own_string_keys(value.clone(), env)?
    };
    let old_indent_len = ctx.indent.len_units();
    ctx.indent.push_js_string(&ctx.gap);
    output.push_ascii_byte(b'{');
    let mut wrote_member = false;
    for key in keys {
        let member_start = output.len_units();
        if wrote_member {
            output.push_ascii_byte(b',');
        }
        if !ctx.gap.is_empty() {
            output.push_ascii_byte(b'\n');
            push_builder_contents(output, &ctx.indent);
        }
        push_quoted_json_string(output, &key);
        output.push_ascii_byte(b':');
        if !ctx.gap.is_empty() {
            output.push_ascii_byte(b' ');
        }
        if !serialize_json_property_into(&key, value.clone(), ctx, env, output)? {
            output.truncate(member_start);
            continue;
        }
        wrote_member = true;
    }
    ctx.indent.truncate(old_indent_len);
    if wrote_member && !ctx.gap.is_empty() {
        output.push_ascii_byte(b'\n');
        push_builder_contents(output, &ctx.indent);
    }
    output.push_ascii_byte(b'}');
    ctx.stack.pop();
    Ok(())
}

fn push_builder_contents(output: &mut JsStringBuilder, indent: &JsStringBuilder) {
    let snapshot = indent.clone().finish();
    output.push_js_string(&snapshot);
}

fn enumerable_own_string_keys(
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Vec<JsString>, RuntimeError> {
    let keys = own_property_keys(value.clone(), env)?;
    let mut strings = Vec::new();
    for key in keys {
        let PropertyKey::String(name) = key else {
            continue;
        };
        if own_property_descriptor(value.clone(), &PropertyKey::String(name.clone()), env)?
            .is_some_and(|property| property.enumerable)
        {
            strings.push(name);
        }
    }
    Ok(strings)
}

fn own_property_keys(
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Vec<PropertyKey>, RuntimeError> {
    match value.into_owned() {
        crate::ValueOwned::Proxy(proxy) => crate::proxy::proxy_own_keys(proxy, env),
        value @ (crate::ValueOwned::Object(_)
        | crate::ValueOwned::Map(_)
        | crate::ValueOwned::Set(_)
        | crate::ValueOwned::Function(_)
        | crate::ValueOwned::Array(_)) => Ok(crate::object::own_property_names(value.into_value())
            .into_iter()
            .map(PropertyKey::String)
            .collect()),
        crate::ValueOwned::String(value) => Ok(crate::string::string_own_property_keys(&value)
            .into_iter()
            .map(PropertyKey::String)
            .collect()),
        _ => Ok(Vec::new()),
    }
}

fn own_property_descriptor(
    value: Value,
    key: &PropertyKey,
    env: &mut crate::context::Context<'_>,
) -> Result<Option<Property>, RuntimeError> {
    match value.into_owned() {
        crate::ValueOwned::Proxy(proxy) => {
            crate::proxy::proxy_get_own_property_descriptor(proxy, key, env, |target, env| {
                crate::object::own_property_descriptor_key(target, key, env)
            })
        }
        value => {
            let value = value.into_value();
            crate::object::own_property_descriptor_key(value, key, env)
        }
    }
}

fn push_stack(
    value: Value,
    ctx: &mut StringifyContext,
    env: &crate::context::Context<'_>,
) -> Result<(), RuntimeError> {
    if ctx.stack.iter().any(|seen| same_json_object(seen, &value)) {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: cyclic object value".to_owned(),
        });
    }
    if ctx.stack.len() >= super::parser::MAX_JSON_DEPTH {
        return Err(env
            .runtime
            .stack_policy
            .stack_overflow_error(env.creation_context_ref()));
    }
    env.check_call_entry()?;
    ctx.stack.push(value);
    Ok(())
}

fn same_json_object(left: &Value, right: &Value) -> bool {
    match (left.view(), right.view()) {
        (crate::ValueView::Array(left), crate::ValueView::Array(right)) => left.ptr_eq(right),
        (crate::ValueView::Object(left), crate::ValueView::Object(right)) => left.ptr_eq(right),
        (crate::ValueView::Function(left), crate::ValueView::Function(right)) => left.ptr_eq(right),
        (crate::ValueView::Proxy(left), crate::ValueView::Proxy(right)) => left.ptr_eq(right),
        (crate::ValueView::Map(left), crate::ValueView::Map(right)) => left.ptr_eq(right),
        (crate::ValueView::Set(left), crate::ValueView::Set(right)) => left.ptr_eq(right),
        _ => false,
    }
}

fn unbox_json_wrapper(
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    match value.into_owned() {
        crate::ValueOwned::Object(object) if wrapper_number_value(&object).is_some() => Ok(
            Value::number(to_number_with_env(Value::object(object), env)?),
        ),
        crate::ValueOwned::Object(object) if wrapper_string_value(&object).is_some() => Ok(
            Value::string(to_js_string_with_env(Value::object(object), env)?),
        ),
        crate::ValueOwned::Object(object) => Ok(wrapper_boolean_value(&object)
            .map(Value::boolean)
            .or_else(|| wrapper_bigint_value(&object).map(Value::bigint))
            .unwrap_or(Value::object(object))),
        value => {
            let value = value.into_value();
            Ok(value)
        }
    }
}

fn wrapper_number_value(object: &ObjectRef) -> Option<f64> {
    object.number_data()
}

fn wrapper_string_value(object: &ObjectRef) -> Option<JsString> {
    crate::string_object_value(object)
}

fn wrapper_boolean_value(object: &ObjectRef) -> Option<bool> {
    object.boolean_data()
}

fn wrapper_bigint_value(object: &ObjectRef) -> Option<num_bigint::BigInt> {
    object.bigint_data().map(|value| value.as_ref().clone())
}

fn is_callable(value: &Value) -> bool {
    match value.view() {
        crate::ValueView::Function(_) => true,
        crate::ValueView::Proxy(proxy) => crate::proxy::proxy_is_callable(proxy),
        _ => false,
    }
}

fn is_array_like(
    value: &Value,
    env: &mut crate::context::Context<'_>,
) -> Result<bool, RuntimeError> {
    match value.view() {
        crate::ValueView::Array(_) => Ok(true),
        crate::ValueView::Proxy(proxy) => crate::proxy::proxy_target_is_array_result(proxy),
        crate::ValueView::Object(object) if crate::symbol::is_symbol_primitive(object) => Ok(false),
        crate::ValueView::Object(_)
        | crate::ValueView::Function(_)
        | crate::ValueView::Map(_)
        | crate::ValueView::Set(_) => Ok(false),
        crate::ValueView::String(_)
        | crate::ValueView::Number(_)
        | crate::ValueView::BigInt(_)
        | crate::ValueView::Boolean(_)
        | crate::ValueView::Null
        | crate::ValueView::Undefined => {
            let _ = env;
            Ok(false)
        }
    }
}

fn push_quoted_json_string(output: &mut JsStringBuilder, value: &JsString) {
    output.reserve(value.len_units() + 2);
    output.push_ascii_byte(b'"');
    match value.units() {
        StringUnits::Latin1(bytes) => {
            let mut run_start = 0;
            let mut index = 0;
            while index < bytes.len() {
                let byte = bytes[index];
                if byte >= 0x20 && byte != b'"' && byte != b'\\' {
                    index += 1;
                    continue;
                }
                if run_start < index {
                    output.push_units(StringUnits::Latin1(&bytes[run_start..index]));
                }
                push_json_unit_escape(output, u16::from(byte));
                index += 1;
                run_start = index;
            }
            if run_start < bytes.len() {
                output.push_units(StringUnits::Latin1(&bytes[run_start..]));
            }
        }
        StringUnits::Wide(units) => {
            let mut run_start = 0;
            let mut index = 0;
            while index < units.len() {
                let unit = units[index];
                if unit >= 0x20
                    && unit != 0x0022
                    && unit != 0x005C
                    && !(0xD800..=0xDFFF).contains(&unit)
                {
                    index += 1;
                    continue;
                }
                if (0xD800..=0xDBFF).contains(&unit)
                    && units
                        .get(index + 1)
                        .is_some_and(|&low| (0xDC00..=0xDFFF).contains(&low))
                {
                    index += 2;
                    continue;
                }
                if run_start < index {
                    output.push_units(StringUnits::Wide(&units[run_start..index]));
                }
                push_json_unit_escape(output, unit);
                index += 1;
                run_start = index;
            }
            if run_start < units.len() {
                output.push_units(StringUnits::Wide(&units[run_start..]));
            }
        }
    }
    output.push_ascii_byte(b'"');
}

fn push_json_unit_escape(output: &mut JsStringBuilder, code_unit: u16) {
    match code_unit {
        0x0022 => output.push_str("\\\""),
        0x005C => output.push_str("\\\\"),
        0x0008 => output.push_str("\\b"),
        0x000C => output.push_str("\\f"),
        0x000A => output.push_str("\\n"),
        0x000D => output.push_str("\\r"),
        0x0009 => output.push_str("\\t"),
        _ => {
            write!(output, "\\u{code_unit:04x}").expect("writing to JsStringBuilder cannot fail");
        }
    }
}
