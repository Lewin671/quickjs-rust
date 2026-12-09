use crate::{JsString, RuntimeError, Value, to_js_string_with_env, value::JsStringBuilder};
use unicode_normalization::UnicodeNormalization;

use super::super::indexing::this_js_string_value;

/// Case-maps an ASCII string receiver without decoding it: an ASCII
/// string maps to ASCII, and one with nothing to map is returned as it is.
pub(crate) fn ascii_case(this_value: &Value, upper: bool) -> Option<Value> {
    let crate::ValueView::String(text) = this_value.view() else {
        return None;
    };
    let ascii = text.as_ascii()?;
    let bytes = ascii.as_bytes();
    let changes = |byte: &u8| {
        if upper {
            byte.is_ascii_lowercase()
        } else {
            byte.is_ascii_uppercase()
        }
    };
    if !bytes.iter().any(changes) {
        return Some(this_value.clone());
    }
    let mapped: Vec<u8> = if upper {
        bytes.iter().map(u8::to_ascii_uppercase).collect()
    } else {
        bytes.iter().map(u8::to_ascii_lowercase).collect()
    };
    Some(Value::string(JsString::from_latin1(mapped)))
}

pub(crate) fn native_string_prototype_to_lower_case(
    this_value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    if let Some(value) = ascii_case(&this_value, false) {
        return Ok(value);
    }
    let text = this_js_string_value(this_value, env)?;
    Ok(Value::string(transform_scalar_runs(
        &text,
        str::to_lowercase,
    )))
}

pub(crate) fn native_string_prototype_to_upper_case(
    this_value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    if let Some(value) = ascii_case(&this_value, true) {
        return Ok(value);
    }
    let text = this_js_string_value(this_value, env)?;
    Ok(Value::string(transform_scalar_runs(
        &text,
        str::to_uppercase,
    )))
}

pub(crate) fn native_string_prototype_locale_compare(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let value = this_js_string_value(this_value, env)?;
    let that = to_js_string_with_env(
        argument_values
            .first()
            .cloned()
            .unwrap_or(Value::undefined()),
        env,
    )?;

    if let (Some(left), Some(right)) = (value.as_ascii(), that.as_ascii()) {
        let result = match left.cmp(right) {
            std::cmp::Ordering::Less => -1.0,
            std::cmp::Ordering::Equal => 0.0,
            std::cmp::Ordering::Greater => 1.0,
        };
        return Ok(Value::number(result));
    }

    let left = normalize_js_string(&value, |s| s.nfc().collect());
    let right = normalize_js_string(&that, |s| s.nfc().collect());
    // Compare by Unicode scalar / code point order on NFC-normalized sequences
    // (preserving lone surrogates distinctly).
    let ordering = iter_code_points(&left).cmp(iter_code_points(&right));
    let result = match ordering {
        std::cmp::Ordering::Less => -1.0,
        std::cmp::Ordering::Equal => 0.0,
        std::cmp::Ordering::Greater => 1.0,
    };
    Ok(Value::number(result))
}

pub(crate) fn native_string_prototype_normalize(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let value = this_js_string_value(this_value, env)?;
    let form = match argument_values.first().as_ref().map(|v| v.view()) {
        None | Some(crate::ValueView::Undefined) => JsString::from("NFC"),
        Some(value) => to_js_string_with_env(value.to_value(), env)?,
    };
    let normalized = match form.as_ascii() {
        Some("NFC") => normalize_js_string(&value, |s| s.nfc().collect()),
        Some("NFD") => normalize_js_string(&value, |s| s.nfd().collect()),
        Some("NFKC") => normalize_js_string(&value, |s| s.nfkc().collect()),
        Some("NFKD") => normalize_js_string(&value, |s| s.nfkd().collect()),
        _ => {
            return Err(RuntimeError {
                thrown: None,
                message: "RangeError: invalid normalization form".to_owned(),
            });
        }
    };
    Ok(Value::string(normalized))
}

fn normalize_js_string(value: &JsString, normalize: impl Fn(&str) -> String) -> JsString {
    if value.is_ascii() {
        return value.clone();
    }
    transform_scalar_runs(value, normalize)
}

/// Applies `transform` to each maximal run of well-formed Unicode scalar values
/// in `value`, preserving unpaired UTF-16 surrogates verbatim.
fn transform_scalar_runs(value: &JsString, transform: impl Fn(&str) -> String) -> JsString {
    if let Ok(utf8) = value.to_utf8_strict() {
        return JsString::from(transform(&utf8));
    }
    let units = value.units();
    let mut builder = JsStringBuilder::with_capacity(units.len());
    let mut run = String::new();
    let mut index = 0;
    while let Some((cp, next)) = units.code_point_step_at(index) {
        if let Some(ch) = char::from_u32(cp) {
            run.push(ch);
        } else {
            if !run.is_empty() {
                builder.push_str(&transform(&run));
                run.clear();
            }
            builder.push_unit(cp as u16);
        }
        index = next;
    }
    if !run.is_empty() {
        builder.push_str(&transform(&run));
    }
    builder.finish()
}

fn iter_code_points(value: &JsString) -> impl Iterator<Item = u32> + '_ {
    let units = value.units();
    let mut index = 0;
    std::iter::from_fn(move || {
        let (cp, next) = units.code_point_step_at(index)?;
        index = next;
        Some(cp)
    })
}

#[cfg(test)]
mod tests {
    use crate::{Value, eval};

    #[test]
    fn case_conversion_iterates_over_utf16_code_points() {
        assert_eq!(
            eval("'\\uD801\\uDC00'.toLowerCase() === '\\uD801\\uDC28';"),
            Ok(Value::boolean(true))
        );
        assert_eq!(
            eval("'\\uD801\\uDC28'.toUpperCase() === '\\uD801\\uDC00';"),
            Ok(Value::boolean(true))
        );
        assert_eq!(
            eval("'\\uD835\\uDCA2\\u03A3'.toLowerCase() === '\\uD835\\uDCA2\\u03C2';"),
            Ok(Value::boolean(true))
        );
        assert_eq!(
            eval("'A\\u03A3\\uD835\\uDCA2'.toLowerCase() === 'a\\u03C3\\uD835\\uDCA2';"),
            Ok(Value::boolean(true))
        );
    }

    #[test]
    fn locale_compare_returns_ordering_number() {
        assert_eq!(
            eval("'abc'.localeCompare('abc') === 0;"),
            Ok(Value::boolean(true))
        );
        assert_eq!(
            eval("'abc'.localeCompare('abd') < 0;"),
            Ok(Value::boolean(true))
        );
        assert_eq!(
            eval("'abd'.localeCompare('abc') > 0;"),
            Ok(Value::boolean(true))
        );
        assert_eq!(
            eval("'undefined'.localeCompare() === 0;"),
            Ok(Value::boolean(true))
        );
        assert_eq!(
            eval(r#"'o\u0308'.localeCompare('ö') === 0;"#),
            Ok(Value::boolean(true))
        );
        assert_eq!(
            eval(r#"'Å'.localeCompare('A\u030A') === 0;"#),
            Ok(Value::boolean(true))
        );
        assert_eq!(
            eval(r#"'가'.localeCompare('\u1100\u1161') === 0;"#),
            Ok(Value::boolean(true))
        );
    }

    #[test]
    fn normalize_supports_unicode_forms() {
        assert_eq!(
            eval(r#"'o\u0308'.normalize() === 'ö';"#),
            Ok(Value::boolean(true))
        );
        assert_eq!(
            eval(r#"'ö'.normalize('NFD') === 'o\u0308';"#),
            Ok(Value::boolean(true))
        );
        assert_eq!(
            eval(r#"'\uFB00'.normalize('NFKC') === 'ff';"#),
            Ok(Value::boolean(true))
        );
        assert_eq!(
            eval(r#"'\u1E9B\u0323'.normalize('NFKD') === 's\u0323\u0307';"#),
            Ok(Value::boolean(true))
        );
    }

    #[test]
    fn normalize_rejects_invalid_form() {
        assert_eq!(
            eval(
                "let caught = false; try { 'x'.normalize('bad'); } catch (error) { caught = error instanceof RangeError; } caught;"
            ),
            Ok(Value::boolean(true))
        );
    }
}
