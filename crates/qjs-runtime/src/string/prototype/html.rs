use crate::{JsString, RuntimeError, Value, to_js_string_with_env, value::JsStringBuilder};

use super::super::indexing::this_js_string_value;

pub(crate) enum StringHtmlKind {
    Anchor,
    Big,
    Blink,
    Bold,
    Fixed,
    Fontcolor,
    Fontsize,
    Italics,
    Link,
    Small,
    Strike,
    Sub,
    Sup,
}

pub(crate) fn native_string_prototype_html(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
    kind: StringHtmlKind,
) -> Result<Value, RuntimeError> {
    let value = this_js_string_value(this_value, env)?;
    Ok(Value::string(match kind {
        StringHtmlKind::Anchor => html_with_attribute(
            "a",
            "name",
            argument_values
                .first()
                .cloned()
                .unwrap_or(Value::undefined()),
            &value,
            env,
        )?,
        StringHtmlKind::Big => html_tag("big", &value),
        StringHtmlKind::Blink => html_tag("blink", &value),
        StringHtmlKind::Bold => html_tag("b", &value),
        StringHtmlKind::Fixed => html_tag("tt", &value),
        StringHtmlKind::Fontcolor => html_with_attribute(
            "font",
            "color",
            argument_values
                .first()
                .cloned()
                .unwrap_or(Value::undefined()),
            &value,
            env,
        )?,
        StringHtmlKind::Fontsize => html_with_attribute(
            "font",
            "size",
            argument_values
                .first()
                .cloned()
                .unwrap_or(Value::undefined()),
            &value,
            env,
        )?,
        StringHtmlKind::Italics => html_tag("i", &value),
        StringHtmlKind::Link => html_with_attribute(
            "a",
            "href",
            argument_values
                .first()
                .cloned()
                .unwrap_or(Value::undefined()),
            &value,
            env,
        )?,
        StringHtmlKind::Small => html_tag("small", &value),
        StringHtmlKind::Strike => html_tag("strike", &value),
        StringHtmlKind::Sub => html_tag("sub", &value),
        StringHtmlKind::Sup => html_tag("sup", &value),
    }))
}

fn html_tag(tag: &str, value: &JsString) -> JsString {
    let mut builder = JsStringBuilder::with_capacity(tag.len() * 2 + 5 + value.len_units());
    builder.push_ascii_byte(b'<');
    builder.push_str(tag);
    builder.push_ascii_byte(b'>');
    builder.push_js_string(value);
    builder.push_str("</");
    builder.push_str(tag);
    builder.push_ascii_byte(b'>');
    builder.finish()
}

fn html_with_attribute(
    tag: &str,
    attribute_name: &str,
    attribute_value: Value,
    value: &JsString,
    env: &mut crate::context::Context<'_>,
) -> Result<JsString, RuntimeError> {
    let attribute_value = to_js_string_with_env(attribute_value, env)?;
    let mut builder = JsStringBuilder::with_capacity(
        tag.len() * 2 + attribute_name.len() + attribute_value.len_units() + value.len_units() + 9,
    );
    builder.push_ascii_byte(b'<');
    builder.push_str(tag);
    builder.push_ascii_byte(b' ');
    builder.push_str(attribute_name);
    builder.push_str("=\"");
    for unit in attribute_value.code_units_iter() {
        if unit == u16::from(b'"') {
            builder.push_str("&quot;");
        } else {
            builder.push_unit(unit);
        }
    }
    builder.push_str("\">");
    builder.push_js_string(value);
    builder.push_str("</");
    builder.push_str(tag);
    builder.push_ascii_byte(b'>');
    Ok(builder.finish())
}
