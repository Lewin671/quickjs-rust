use crate::JsString;
use crate::value::JsStringBuilder;

pub(crate) fn escape_regexp_source(source: &JsString) -> JsString {
    if source.is_empty() {
        return JsString::from("(?:)");
    }
    let mut escaped = JsStringBuilder::with_capacity(source.len_units());
    for unit in source.units().iter() {
        match unit {
            0x002F => escaped.push_str("\\/"),
            0x000A => escaped.push_str("\\n"),
            0x000D => escaped.push_str("\\r"),
            0x2028 => escaped.push_str("\\u2028"),
            0x2029 => escaped.push_str("\\u2029"),
            other => escaped.push_unit(other),
        }
    }
    escaped.finish()
}

pub(super) fn canonical_regexp_flags(flags: &JsString) -> JsString {
    let mut out = Vec::with_capacity(8);
    for &flag in b"dgimsuvy" {
        if flags.contains_ascii(flag) {
            out.push(flag);
        }
    }
    JsString::from_latin1(out)
}
