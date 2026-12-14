use crate::{
    PropertyKey, RuntimeError, Value, call_function, date, number, property_value,
    property_value_key, symbol,
};

#[derive(Clone, Copy)]
pub(crate) enum PreferredType {
    Default,
    String,
    Number,
}

pub(crate) fn to_js_string_with_env(
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<crate::JsString, RuntimeError> {
    match value.into_owned() {
        crate::ValueOwned::Number(number) => {
            Ok(crate::JsString::from(number::number_to_js_string(number)))
        }
        crate::ValueOwned::BigInt(value) => Ok(crate::JsString::from(value.to_string())),
        crate::ValueOwned::String(value) => Ok(value),
        crate::ValueOwned::Boolean(true) => Ok(crate::JsString::from("true")),
        crate::ValueOwned::Boolean(false) => Ok(crate::JsString::from("false")),
        crate::ValueOwned::Null => Ok(crate::JsString::from("null")),
        crate::ValueOwned::Undefined => Ok(crate::JsString::from("undefined")),
        crate::ValueOwned::Object(object) if symbol::is_symbol_primitive(&object) => {
            Err(symbol_to_string_error())
        }
        crate::ValueOwned::Object(object) => object_to_string(Value::object(object), env),
        // Route arrays through ToPrimitive so an overridden `toString` (or
        // `Array.prototype.toString`) is honored; the default still joins.
        crate::ValueOwned::Array(a) => object_to_string(Value::array(a), env),
        value @ (crate::ValueOwned::Function(_)
        | crate::ValueOwned::Map(_)
        | crate::ValueOwned::Set(_)
        | crate::ValueOwned::Proxy(_)) => object_to_string(value.into_value(), env),
    }
}

/// Alias for [`to_js_string_with_env`], which returns [`crate::JsString`] directly.
#[inline]
pub(crate) fn to_js_string_value_with_env(
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<crate::JsString, RuntimeError> {
    to_js_string_with_env(value, env)
}

fn symbol_to_string_error() -> RuntimeError {
    RuntimeError {
        thrown: None,
        message: "TypeError: cannot convert Symbol to string".to_owned(),
    }
}

fn symbol_to_number_error() -> RuntimeError {
    RuntimeError {
        thrown: None,
        message: "TypeError: cannot convert Symbol to number".to_owned(),
    }
}

pub(crate) fn error_value(value: Value) -> String {
    match value.into_owned() {
        crate::ValueOwned::Number(number) => number::number_to_js_string(number),
        crate::ValueOwned::BigInt(value) => value.to_string(),
        crate::ValueOwned::String(value) => value.to_string(),
        crate::ValueOwned::Boolean(true) => "true".to_owned(),
        crate::ValueOwned::Boolean(false) => "false".to_owned(),
        crate::ValueOwned::Null => "null".to_owned(),
        crate::ValueOwned::Undefined => "undefined".to_owned(),
        crate::ValueOwned::Function(_) => "function".to_owned(),
        crate::ValueOwned::Array(_) => "array".to_owned(),
        crate::ValueOwned::Map(_) | crate::ValueOwned::Set(_) | crate::ValueOwned::Proxy(_) => {
            "object".to_owned()
        }
        crate::ValueOwned::Object(object) => crate::error::error_object_to_string(&object)
            .or_else(|| object_constructor_name(&object))
            .unwrap_or_else(|| "object".to_owned()),
    }
}

fn object_constructor_name(object: &crate::ObjectRef) -> Option<String> {
    let Some(crate::ValueOwned::Function(function)) =
        object.get("constructor").map(crate::Value::into_owned)
    else {
        return None;
    };
    function
        .name
        .as_ref()
        .filter(|name| !name.is_empty())
        .map(crate::JsString::to_utf8_lossy)
}

pub(crate) fn to_number_with_env(
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<f64, RuntimeError> {
    match value.into_owned() {
        crate::ValueOwned::Number(number) => Ok(number),
        crate::ValueOwned::BigInt(_) => Err(RuntimeError {
            thrown: None,
            message: "TypeError: cannot convert BigInt to number".to_owned(),
        }),
        crate::ValueOwned::Boolean(true) => Ok(1.0),
        crate::ValueOwned::Boolean(false) | crate::ValueOwned::Null => Ok(0.0),
        crate::ValueOwned::String(value) => js_string_to_number(&value),
        crate::ValueOwned::Undefined => Ok(f64::NAN),
        crate::ValueOwned::Object(object) if symbol::is_symbol_primitive(&object) => {
            Err(symbol_to_number_error())
        }
        value @ (crate::ValueOwned::Object(_)
        | crate::ValueOwned::Function(_)
        | crate::ValueOwned::Map(_)
        | crate::ValueOwned::Set(_)
        | crate::ValueOwned::Array(_)
        | crate::ValueOwned::Proxy(_)) => object_to_number(value.into_value(), env),
    }
}

pub(crate) fn to_primitive_with_env(
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    match value.into_owned() {
        crate::ValueOwned::Object(object) if symbol::is_symbol_primitive(&object) => {
            Ok(Value::object(object))
        }
        value @ (crate::ValueOwned::Object(_)
        | crate::ValueOwned::Function(_)
        | crate::ValueOwned::Array(_)
        | crate::ValueOwned::Map(_)
        | crate::ValueOwned::Set(_)
        | crate::ValueOwned::Proxy(_)) => {
            to_primitive_with_hint(value.into_value(), PreferredType::Default, env)
        }
        value => {
            let value = value.into_value();
            Ok(value)
        }
    }
}

pub(crate) fn js_string_to_number(value: &crate::JsString) -> Result<f64, RuntimeError> {
    let trimmed = value.units().trim_ecmascript();
    if trimmed.is_empty() {
        return Ok(0.0);
    }
    let Some(ascii) = trimmed.as_ascii_cow() else {
        return Ok(f64::NAN);
    };
    string_to_number_trimmed(&ascii)
}

#[cfg(test)]
pub(crate) fn string_to_number(value: &str) -> Result<f64, RuntimeError> {
    js_string_to_number(&crate::JsString::from(value))
}

fn string_to_number_trimmed(trimmed: &str) -> Result<f64, RuntimeError> {
    if trimmed.is_empty() {
        return Ok(0.0);
    }
    if trimmed == "Infinity" || trimmed == "+Infinity" {
        return Ok(f64::INFINITY);
    }
    if trimmed == "-Infinity" {
        return Ok(f64::NEG_INFINITY);
    }
    if trimmed
        .strip_prefix(['+', '-'])
        .unwrap_or(trimmed)
        .eq_ignore_ascii_case("infinity")
    {
        return Ok(f64::NAN);
    }
    if let Some(hex) = trimmed
        .strip_prefix("0x")
        .or_else(|| trimmed.strip_prefix("0X"))
    {
        return Ok(parse_radix_string_number(hex, 16));
    }
    if let Some(binary) = trimmed
        .strip_prefix("0b")
        .or_else(|| trimmed.strip_prefix("0B"))
    {
        return Ok(parse_radix_string_number(binary, 2));
    }
    if let Some(octal) = trimmed
        .strip_prefix("0o")
        .or_else(|| trimmed.strip_prefix("0O"))
    {
        return Ok(parse_radix_string_number(octal, 8));
    }
    if let Some(number) = long_zero_fraction_number(trimmed) {
        return Ok(number);
    }
    Ok(trimmed.parse::<f64>().unwrap_or(f64::NAN))
}

fn long_zero_fraction_number(trimmed: &str) -> Option<f64> {
    let (sign, unsigned) = match trimmed.as_bytes().first() {
        Some(b'+') => (1.0, &trimmed[1..]),
        Some(b'-') => (-1.0, &trimmed[1..]),
        _ => (1.0, trimmed),
    };
    let (integer, fraction) = unsigned.split_once('.')?;
    if integer.is_empty()
        || fraction.len() < 20
        || !integer.bytes().all(|byte| byte.is_ascii_digit())
        || !integer.bytes().any(|byte| byte != b'0')
        || !fraction.bytes().all(|byte| byte.is_ascii_digit())
        || !fraction.as_bytes()[..20].iter().all(|byte| *byte == b'0')
    {
        return None;
    }
    Some(sign * integer.parse::<f64>().ok()?)
}

fn parse_radix_string_number(digits: &str, radix: u32) -> f64 {
    if digits.is_empty() {
        return f64::NAN;
    }
    let mut value = 0.0;
    for digit in digits.chars() {
        let Some(digit) = digit.to_digit(radix) else {
            return f64::NAN;
        };
        value = value * f64::from(radix) + f64::from(digit);
    }
    value
}

pub(crate) fn to_primitive_with_hint(
    value: Value,
    hint: PreferredType,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    // ToPrimitive step 1: a non-Object input is returned unchanged. (Symbol
    // primitives are stored as objects but excluded by `is_object_like`, so
    // they pass through here and are rejected later by ToNumber, per spec.)
    if !is_object_like(&value) {
        return Ok(value);
    }
    if let Some(symbol) = symbol::to_primitive_symbol(env)
        && !ordinary_chain_lacks_symbol(&value, &symbol)
    {
        let method = property_value_key(value.clone(), &PropertyKey::Symbol(symbol), env)?;
        if !matches!(
            method.view(),
            crate::ValueView::Undefined | crate::ValueView::Null
        ) {
            if !is_callable(&method) {
                return Err(RuntimeError {
                    thrown: None,
                    message: "TypeError: Symbol.toPrimitive method is not callable".to_owned(),
                });
            }
            let primitive = call_function(
                method,
                value.clone(),
                vec![Value::string(hint.name().to_owned().into())],
                env,
                false,
            )?;
            if !is_object_like(&primitive) {
                return Ok(primitive);
            }
            return Err(RuntimeError {
                thrown: None,
                message: "TypeError: Symbol.toPrimitive returned an object".to_owned(),
            });
        }
    }
    ordinary_to_primitive(value, hint, env)
}

/// Whether an ordinary object and every object on its prototype chain lack
/// an own `symbol` property, so reading it is `undefined` without running
/// code. `false` as soon as the chain leaves ordinary objects.
fn ordinary_chain_lacks_symbol(value: &Value, symbol: &crate::ObjectRef) -> bool {
    let crate::ValueView::Object(object) = value.view() else {
        return false;
    };
    let mut current = object.clone();
    loop {
        if current.own_symbol_property(symbol).is_some() {
            return false;
        }
        match current.prototype_slot() {
            None => return true,
            Some(crate::Prototype::Object(next)) => current = next,
            Some(_) => return false,
        }
    }
}

pub(crate) fn ordinary_to_primitive(
    value: Value,
    hint: PreferredType,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    if let Some(text) = intrinsic_string_wrapper_primitive(&value, hint) {
        return Ok(Value::string(text));
    }
    let methods = match hint {
        PreferredType::String => ["toString", "valueOf"],
        PreferredType::Number => ["valueOf", "toString"],
        PreferredType::Default => match (value).view() {
            crate::ValueView::Object(object) if date::is_date_object(object) => {
                ["toString", "valueOf"]
            }
            _ => ["valueOf", "toString"],
        },
    };
    for method in methods {
        let method_value = property_value(value.clone(), method, env)?;
        if is_callable(&method_value) {
            let primitive = call_function(method_value, value.clone(), Vec::new(), env, false)?;
            if !is_object_like(&primitive) {
                return Ok(primitive);
            }
        }
    }
    Err(RuntimeError {
        thrown: None,
        message: "TypeError: cannot convert object to primitive".to_owned(),
    })
}

/// A String wrapper's primitive when the method `OrdinaryToPrimitive` would
/// call first is `String.prototype.toString` or `valueOf` itself, read from
/// the wrapper's prototype: both answer the wrapper's [[StringData]], so the
/// call -- a frame and a copy of the whole string -- is skipped. `None` for
/// anything else, which takes the general path.
fn intrinsic_string_wrapper_primitive(
    value: &Value,
    hint: PreferredType,
) -> Option<crate::JsString> {
    let crate::ValueView::Object(object) = value.view() else {
        return None;
    };
    let text = object.string_data()?;
    let first = match hint {
        PreferredType::String => "toString",
        PreferredType::Number | PreferredType::Default => "valueOf",
    };
    if object.has_own_property(first) {
        return None;
    }
    let method = object.ordinary_prototype()?.own_property(first)?;
    let crate::ValueView::Function(function) = (method.value).view() else {
        return None;
    };
    (!method.is_accessor()
        && matches!(
            function.native,
            Some(
                crate::function::NativeFunction::StringPrototypeToString
                    | crate::function::NativeFunction::StringPrototypeValueOf
            )
        ))
    .then_some(text)
}

fn object_to_number(
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<f64, RuntimeError> {
    let primitive = to_primitive_with_hint(value, PreferredType::Number, env)?;
    to_number_with_env(primitive, env)
}

fn object_to_string(
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<crate::JsString, RuntimeError> {
    let primitive = to_primitive_with_hint(value, PreferredType::String, env)?;
    to_js_string_with_env(primitive, env)
}

fn is_object_like(value: &Value) -> bool {
    match value.view() {
        crate::ValueView::Object(object) => !symbol::is_symbol_primitive(object),
        crate::ValueView::Function(_)
        | crate::ValueView::Array(_)
        | crate::ValueView::Map(_)
        | crate::ValueView::Set(_)
        | crate::ValueView::Proxy(_) => true,
        _ => false,
    }
}

fn is_callable(value: &Value) -> bool {
    match value.view() {
        crate::ValueView::Function(_) => true,
        crate::ValueView::Proxy(proxy) => crate::proxy::proxy_is_callable(proxy),
        _ => false,
    }
}

impl PreferredType {
    fn name(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::String => "string",
            Self::Number => "number",
        }
    }
}

pub(crate) fn to_int32_with_env(
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<i32, RuntimeError> {
    to_number_with_env(value, env).map(to_int32_number)
}

pub(crate) fn to_uint32_with_env(
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<u32, RuntimeError> {
    to_number_with_env(value, env).map(to_uint32_number)
}

#[inline(always)]
pub(crate) fn to_int32_number(number: f64) -> i32 {
    const TWO_32: f64 = 4_294_967_296.0;
    if number.abs() < TWO_32 {
        return (number as i64) as i32;
    }
    to_uint32_number_modulo_cold(number) as i32
}

#[inline(always)]
pub(crate) fn to_uint32_number(number: f64) -> u32 {
    const TWO_32: f64 = 4_294_967_296.0;
    if number.abs() < TWO_32 {
        return (number as i64) as u32;
    }
    to_uint32_number_modulo_cold(number)
}

#[cold]
#[inline(never)]
fn to_uint32_number_modulo_cold(number: f64) -> u32 {
    const TWO_32: f64 = 4_294_967_296.0;
    if !number.is_finite() || number == 0.0 {
        return 0;
    }
    number.trunc().rem_euclid(TWO_32) as u32
}

pub(crate) fn to_uint16_with_env(
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<u16, RuntimeError> {
    let number = to_number_with_env(value, env)?;
    if !number.is_finite() || number == 0.0 {
        return Ok(0);
    }
    const TWO_16: f64 = 65_536.0;
    Ok(number.trunc().rem_euclid(TWO_16) as u16)
}

pub(crate) fn to_length_with_env(
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<usize, RuntimeError> {
    const MAX_SAFE_INTEGER_LENGTH: usize = 9_007_199_254_740_991;
    let number = to_number_with_env(value, env)?;
    if number.is_nan() || number <= 0.0 {
        return Ok(0);
    }
    if number.is_infinite() {
        return Ok(MAX_SAFE_INTEGER_LENGTH);
    }
    Ok(number.trunc().min(MAX_SAFE_INTEGER_LENGTH as f64) as usize)
}

#[cold]
#[inline(never)]
fn is_truthy_bigint_cold(value: &num_bigint::BigInt) -> bool {
    *value != num_bigint::BigInt::from(0)
}

#[inline]
pub(crate) fn is_truthy(value: &Value) -> bool {
    if let Some(boolean) = value.as_boolean() {
        return boolean;
    }
    if value.is_nullish() {
        return false;
    }
    if let Some(number) = value.as_number() {
        return number != 0.0 && !number.is_nan();
    }
    if let Some(text) = value.as_js_string() {
        return !text.is_empty();
    }
    if let Some(function) = value.as_function() {
        return !matches!(
            function.native_kind(),
            Some(crate::NativeFunction::IsHtmlDda)
        );
    }
    if let Some(bigint) = value.as_bigint() {
        return is_truthy_bigint_cold(bigint);
    }
    true
}

#[cfg(test)]
mod tests {
    use super::{string_to_number, to_int32_number, to_uint32_number};

    fn legacy_to_uint32_number(number: f64) -> u32 {
        if !number.is_finite() || number == 0.0 {
            return 0;
        }
        const TWO_32: f64 = 4_294_967_296.0;
        number.trunc().rem_euclid(TWO_32) as u32
    }

    #[test]
    fn string_to_number_fast_paths_long_zero_fraction() {
        assert_eq!(
            string_to_number("17.0000000000000000000000000000000000000000001"),
            Ok(17.0)
        );
        assert_eq!(
            string_to_number("-17.0000000000000000000000000000000000000000001"),
            Ok(-17.0)
        );
        assert_eq!(
            string_to_number("0.000000000000000000001"),
            Ok(0.000000000000000000001)
        );
    }

    #[test]
    fn to_uint32_number_preserves_ecmascript_boundaries() {
        const TWO_31: f64 = 2_147_483_648.0;
        const TWO_32: f64 = 4_294_967_296.0;
        const TWO_53: f64 = 9_007_199_254_740_992.0;

        let cases = [
            (f64::NAN, 0),
            (f64::INFINITY, 0),
            (f64::NEG_INFINITY, 0),
            (0.0, 0),
            (-0.0, 0),
            (0.25, 0),
            (0.999_999_999, 0),
            (1.25, 1),
            (-0.25, 0),
            (-0.999_999_999, 0),
            (-1.25, u32::MAX),
            (TWO_31 - 0.5, 0x7fff_ffff),
            (TWO_31, 0x8000_0000),
            (TWO_31 + 0.5, 0x8000_0000),
            (-TWO_31 - 0.5, 0x8000_0000),
            (-TWO_31, 0x8000_0000),
            (-TWO_31 + 0.5, 0x8000_0001),
            (f64::from_bits(TWO_32.to_bits() - 1), u32::MAX),
            (TWO_32 - 0.5, u32::MAX),
            (TWO_32, 0),
            (TWO_32 + 0.5, 0),
            (f64::from_bits(TWO_32.to_bits() + 1), 0),
            (f64::from_bits((-TWO_32).to_bits() + 1), 0),
            (-TWO_32 - 0.5, 0),
            (-TWO_32, 0),
            (-TWO_32 + 0.5, 1),
            (f64::from_bits((-TWO_32).to_bits() - 1), 1),
            (TWO_53 - 1.0, u32::MAX),
            (TWO_53, 0),
            (TWO_53 + 2.0, 2),
            (-TWO_53 + 1.0, 1),
            (-TWO_53, 0),
            (-TWO_53 - 2.0, u32::MAX - 1),
            (f64::MAX, 0),
            (f64::MIN, 0),
        ];

        for (number, expected) in cases {
            assert_eq!(
                to_uint32_number(number),
                expected,
                "input {number:?} (bits {:016x})",
                number.to_bits()
            );
        }
    }

    #[test]
    fn to_uint32_number_matches_legacy_formula_across_f64_values() {
        let mut state = 0xd1b5_4a32_d192_ed03_u64;
        for _ in 0..100_000 {
            // Xorshift64 deterministically samples the sign, exponent, and
            // fraction fields; the boundary table covers exact special values.
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            let number = f64::from_bits(state);
            assert_eq!(
                to_uint32_number(number),
                legacy_to_uint32_number(number),
                "input {number:?} (bits {state:016x})"
            );
            assert_eq!(
                to_int32_number(number),
                legacy_to_uint32_number(number) as i32,
                "to_int32 input {number:?} (bits {state:016x})"
            );
        }
    }

    #[test]
    fn to_int32_number_preserves_ecmascript_boundaries_and_fast_path_ranges() {
        const TWO_31: f64 = 2_147_483_648.0;
        const TWO_32: f64 = 4_294_967_296.0;
        const TWO_53: f64 = 9_007_199_254_740_992.0;

        let cases: &[(f64, i32)] = &[
            (f64::NAN, 0),
            (f64::INFINITY, 0),
            (f64::NEG_INFINITY, 0),
            (0.0, 0),
            (-0.0, 0),
            (39_796.93, 39_796),
            (-1.9, -1),
            (-0.999_999_999, 0),
            (0.999_999_999, 0),
            (f64::from(u32::MAX), -1),
            (TWO_31 - 1.0, i32::MAX),
            (TWO_31, i32::MIN),
            (TWO_31 + 0.9, i32::MIN),
            (TWO_31 + 1.0, i32::MIN + 1),
            (TWO_32 - 1.0, -1),
            (TWO_32 - 0.1, -1),
            (TWO_32, 0),
            (-TWO_31, i32::MIN),
            (-TWO_31 - 0.9, i32::MIN),
            (-TWO_31 - 1.0, i32::MAX),
            (-TWO_32 + 1.0, 1),
            (-TWO_32, 0),
            (TWO_53, 0),
            (TWO_53 - 1.0, -1),
            (-TWO_53, 0),
            (-TWO_53 + 1.0, 1),
            (f64::MAX, 0),
            (f64::MIN, 0),
        ];

        for &(number, expected) in cases {
            assert_eq!(
                to_int32_number(number),
                expected,
                "to_int32 input {number:?} (bits {:016x})",
                number.to_bits()
            );
            assert_eq!(
                to_uint32_number(number),
                expected as u32,
                "to_uint32 input {number:?} (bits {:016x})",
                number.to_bits()
            );
        }
    }
}
