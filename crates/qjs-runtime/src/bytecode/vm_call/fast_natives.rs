use crate::{NativeFunction, RuntimeError, Value, to_int32_number};

pub(in crate::bytecode) fn math_unary(native: NativeFunction, argument: f64) -> Option<f64> {
    let value = match native {
        NativeFunction::MathAbs => argument.abs(),
        NativeFunction::MathSqrt => argument.sqrt(),
        NativeFunction::MathFloor => argument.floor(),
        NativeFunction::MathCeil => argument.ceil(),
        NativeFunction::MathTrunc => argument.trunc(),
        NativeFunction::MathRound => crate::math::round_number(argument),
        NativeFunction::MathSin => argument.sin(),
        NativeFunction::MathCos => argument.cos(),
        NativeFunction::MathTan => argument.tan(),
        NativeFunction::MathExp => argument.exp(),
        NativeFunction::MathLog => argument.ln(),
        NativeFunction::MathAcos => argument.acos(),
        NativeFunction::MathAcosh => argument.acosh(),
        NativeFunction::MathAsin => argument.asin(),
        NativeFunction::MathAsinh => argument.asinh(),
        NativeFunction::MathAtan => argument.atan(),
        NativeFunction::MathAtanh => argument.atanh(),
        NativeFunction::MathCbrt => argument.cbrt(),
        NativeFunction::MathCosh => argument.cosh(),
        NativeFunction::MathExpm1 => argument.exp_m1(),
        NativeFunction::MathLog1p => argument.ln_1p(),
        NativeFunction::MathLog10 => argument.log10(),
        NativeFunction::MathLog2 => argument.log2(),
        NativeFunction::MathSinh => argument.sinh(),
        NativeFunction::MathTanh => argument.tanh(),
        NativeFunction::MathSign => {
            if argument.is_nan() || argument == 0.0 {
                argument
            } else if argument.is_sign_negative() {
                -1.0
            } else {
                1.0
            }
        }
        NativeFunction::MathFround => f64::from(argument as f32),
        _ => return None,
    };
    Some(value)
}

pub(in crate::bytecode) fn try_fast_global_native_call(
    callee: &Value,
    this_value: &Value,
    arguments: &[Value],
    context: &mut crate::context::Context<'_>,
) -> Option<Result<Value, RuntimeError>> {
    let function = callee.as_function()?;
    let native = function.native?;
    let info = crate::native::CallInfo {
        callee: function,
        this_value,
        is_construct: false,
    };
    let native_site = crate::context::NativeSite {
        info: &info,
        target: None,
        direct_eval: None,
    };
    let mut site = context.with_native(&native_site);
    let context = &mut site;
    let result = match native {
        NativeFunction::DecodeUri
        | NativeFunction::DecodeUriComponent
        | NativeFunction::EncodeUri
        | NativeFunction::EncodeUriComponent => {
            let source = match arguments
                .first()
                .cloned()
                .unwrap_or(Value::undefined())
                .into_owned()
            {
                crate::ValueOwned::String(source) => source,
                crate::ValueOwned::Undefined => "undefined".to_owned().into(),
                _ => return None,
            };
            let result = match native {
                NativeFunction::DecodeUri => crate::global::decode_uri_string(&source),
                NativeFunction::DecodeUriComponent => {
                    crate::global::decode_uri_component_string(&source)
                }
                NativeFunction::EncodeUri => crate::global::encode_uri_string(&source),
                NativeFunction::EncodeUriComponent => {
                    crate::global::encode_uri_component_string(&source)
                }
                _ => unreachable!("URI native matched above"),
            };
            result.map(Value::string)
        }
        NativeFunction::StringFromCharCode => {
            if let [__qjs_v0] = arguments
                && let Some(number) = __qjs_v0.as_number()
            {
                let code_unit = crate::to_uint32_number(number) as u16;
                crate::diagnostics::count!(native_calls);
                return Some(Ok(Value::string(crate::JsString::from_code_unit(
                    code_unit,
                ))));
            }
            let result = fast_string_from_char_code_primitives(arguments)?;
            result.map(Value::string)
        }
        NativeFunction::ParseInt => {
            let source = match arguments
                .first()
                .cloned()
                .unwrap_or(Value::undefined())
                .into_owned()
            {
                crate::ValueOwned::String(source) => source,
                crate::ValueOwned::Undefined => "undefined".to_owned().into(),
                _ => return None,
            };
            let radix = match arguments
                .get(1)
                .cloned()
                .unwrap_or(Value::undefined())
                .into_owned()
            {
                crate::ValueOwned::Undefined => 0,
                crate::ValueOwned::Number(number) => to_int32_number(number),
                _ => return None,
            };
            let prefix = source.units().trim_start_ecmascript().ascii_prefix_cow();
            Ok(Value::number(crate::number::parse_int_string(
                &prefix, radix,
            )))
        }
        NativeFunction::ParseFloat => {
            let source = match arguments
                .first()
                .cloned()
                .unwrap_or(Value::undefined())
                .into_owned()
            {
                crate::ValueOwned::String(source) => source,
                crate::ValueOwned::Undefined => "undefined".to_owned().into(),
                _ => return None,
            };
            let prefix = source.units().trim_start_ecmascript().ascii_prefix_cow();
            Ok(Value::number(crate::number::parse_float_string(&prefix)))
        }
        NativeFunction::MathAbs
        | NativeFunction::MathAcos
        | NativeFunction::MathAcosh
        | NativeFunction::MathAsin
        | NativeFunction::MathAsinh
        | NativeFunction::MathAtan
        | NativeFunction::MathAtanh
        | NativeFunction::MathCbrt
        | NativeFunction::MathCeil
        | NativeFunction::MathCos
        | NativeFunction::MathCosh
        | NativeFunction::MathExp
        | NativeFunction::MathExpm1
        | NativeFunction::MathFloor
        | NativeFunction::MathLog
        | NativeFunction::MathLog1p
        | NativeFunction::MathLog10
        | NativeFunction::MathLog2
        | NativeFunction::MathSin
        | NativeFunction::MathSinh
        | NativeFunction::MathSqrt
        | NativeFunction::MathTan
        | NativeFunction::MathTanh
        | NativeFunction::MathTrunc => {
            Ok(Value::number(fast_primitive_unary_math(native, arguments)?))
        }
        NativeFunction::MathPow => Ok(Value::number(fast_primitive_math_pow(arguments)?)),
        NativeFunction::MathRandom if arguments.is_empty() => crate::math::native_math_random(),
        NativeFunction::ArrayPrototypeIndexOf => Ok(crate::array::fast_dense_array_index_of(
            this_value, arguments, context,
        )?),
        NativeFunction::Eval => {
            let source = arguments.first().and_then(crate::Value::as_js_string)?;
            if crate::global::eval_source_is_only_comments_and_whitespace(source) {
                crate::diagnostics::count!(native_calls);
                return Some(Ok(Value::undefined()));
            }
            match crate::global::try_eval_regexp_literal_source(source, context) {
                Ok(Some(value)) => Ok(value),
                Ok(None) => return None,
                Err(error) => Err(error),
            }
        }
        NativeFunction::NumberPrototypeToString => {
            let number = this_value.as_number()?;
            let radix = match arguments.first().as_ref().map(|v| v.view()) {
                None | Some(crate::ValueView::Undefined) => 10,
                Some(crate::ValueView::Number(radix)) if radix.fract() == 0.0 => {
                    if !(2.0..=36.0).contains(&radix) {
                        return None;
                    }
                    radix as u32
                }
                _ => return None,
            };
            crate::number::number_to_radix_string(number, radix).map(|s| Value::string(s.into()))
        }
        NativeFunction::StringPrototypeSlice
        | NativeFunction::StringPrototypeSubstr
        | NativeFunction::StringPrototypeSubstring => {
            fast_string_sequence_native(native, this_value, arguments, context)?
        }
        NativeFunction::StringPrototypeCharAt => {
            let text = this_value.as_js_string()?;
            let position = match arguments.first().as_ref().map(|v| v.view()) {
                None | Some(crate::ValueView::Undefined) => 0.0,
                Some(crate::ValueView::Number(number)) if number.is_nan() => 0.0,
                Some(crate::ValueView::Number(number)) => number.trunc(),
                _ => return None,
            };
            let code_unit = if position < 0.0 || position >= usize::MAX as f64 {
                None
            } else {
                text.unit_at(position as usize)
            };
            Ok(Value::string(match code_unit {
                Some(code_unit) => crate::JsString::from_code_unit(code_unit),
                None => crate::JsString::default(),
            }))
        }
        NativeFunction::StringPrototypeCharCodeAt => {
            Ok(fast_primitive_string_char_code_at(this_value, arguments)?)
        }
        NativeFunction::StringPrototypeConcat => {
            let _ = this_value.as_js_string()?;
            if !arguments.iter().all(|value| {
                matches!(
                    value.view(),
                    crate::ValueView::String(_) | crate::ValueView::Number(_)
                )
            }) {
                return None;
            }
            let env = &mut *context;
            crate::string::native_string_prototype_concat(this_value.clone(), arguments, env)
        }
        NativeFunction::RegExpPrototypeTest => {
            let obj = this_value.as_object()?;
            if !matches!(
                arguments.first().as_ref().map(|v| v.view()),
                Some(crate::ValueView::String(_))
            ) || !matches!(
                obj.own_data_property_read("lastIndex"),
                crate::value::OwnDataPropertyRead::Data(v) if v.is_number()
            ) {
                return None;
            }
            let env = &mut *context;
            crate::regexp::native_regexp_prototype_test(this_value.clone(), arguments, env)
        }
        NativeFunction::Test262AssertSameValue => {
            crate::global::native_test262_assert_same_value(arguments)
        }
        _ => Ok(crate::date::try_fast_date_native(
            native, this_value, arguments,
        )?),
    };
    crate::diagnostics::count!(native_calls);
    Some(result.map_err(|error| crate::error::capture_error_origin(error, context)))
}

fn fast_primitive_unary_math(native: NativeFunction, arguments: &[Value]) -> Option<f64> {
    let number = match arguments.first().as_ref().map(|v| v.view()) {
        Some(crate::ValueView::Number(number)) => number,
        None | Some(crate::ValueView::Undefined) => f64::NAN,
        _ => return None,
    };
    let result = match native {
        NativeFunction::MathAbs => number.abs(),
        NativeFunction::MathAcos => number.acos(),
        NativeFunction::MathAcosh => number.acosh(),
        NativeFunction::MathAsin => number.asin(),
        NativeFunction::MathAsinh => number.asinh(),
        NativeFunction::MathAtan => number.atan(),
        NativeFunction::MathAtanh => number.atanh(),
        NativeFunction::MathCbrt => number.cbrt(),
        NativeFunction::MathCeil => number.ceil(),
        NativeFunction::MathCos => number.cos(),
        NativeFunction::MathCosh => number.cosh(),
        NativeFunction::MathExp => number.exp(),
        NativeFunction::MathExpm1 => number.exp_m1(),
        NativeFunction::MathFloor => number.floor(),
        NativeFunction::MathLog => number.ln(),
        NativeFunction::MathLog1p => number.ln_1p(),
        NativeFunction::MathLog10 => number.log10(),
        NativeFunction::MathLog2 => number.log2(),
        NativeFunction::MathSin => number.sin(),
        NativeFunction::MathSinh => number.sinh(),
        NativeFunction::MathSqrt => number.sqrt(),
        NativeFunction::MathTan => number.tan(),
        NativeFunction::MathTanh => number.tanh(),
        NativeFunction::MathTrunc => number.trunc(),
        _ => return None,
    };
    Some(result)
}

fn fast_primitive_math_pow(arguments: &[Value]) -> Option<f64> {
    let primitive_number = |value: Option<&Value>| match value.as_ref().map(|v| v.view()) {
        Some(crate::ValueView::Number(number)) => Some(number),
        None | Some(crate::ValueView::Undefined) => Some(f64::NAN),
        _ => None,
    };
    let base = primitive_number(arguments.first())?;
    let exponent = primitive_number(arguments.get(1))?;
    Some(crate::operations::number_exponentiate(base, exponent))
}

fn fast_primitive_string_char_code_at(this_value: &Value, arguments: &[Value]) -> Option<Value> {
    let value = this_value.as_js_string()?;
    let number = match arguments.first().as_ref().map(|v| v.view()) {
        Some(crate::ValueView::Number(number)) => number,
        None | Some(crate::ValueView::Undefined) => 0.0,
        _ => return None,
    };
    let position = if number.is_nan() { 0.0 } else { number.trunc() };
    let code_unit = if position < 0.0 || !position.is_finite() {
        None
    } else {
        value.unit_at(position as usize)
    };
    Some(Value::number(code_unit.map_or(f64::NAN, f64::from)))
}

fn fast_string_sequence_native(
    native: NativeFunction,
    this_value: &Value,
    arguments: &[Value],
    context: &mut crate::context::Context<'_>,
) -> Option<Result<Value, RuntimeError>> {
    if !this_value.is_string() {
        return None;
    }
    if !arguments.iter().all(|value| {
        matches!(
            value.view(),
            crate::ValueView::Number(_) | crate::ValueView::Undefined
        )
    }) {
        return None;
    }
    let env = &mut *context;
    let result = match native {
        NativeFunction::StringPrototypeSlice => {
            crate::string::native_string_prototype_slice(this_value.clone(), arguments, env)
        }
        NativeFunction::StringPrototypeSubstr => {
            crate::string::native_string_prototype_substr(this_value.clone(), arguments, env)
        }
        NativeFunction::StringPrototypeSubstring => {
            crate::string::native_string_prototype_substring(this_value.clone(), arguments, env)
        }
        _ => unreachable!("string sequence native fast path only accepts sequence natives"),
    };
    Some(result)
}

fn fast_string_from_char_code_numbers(arguments: &[Value]) -> crate::JsString {
    let mut result = crate::value::JsStringBuilder::with_capacity(arguments.len());
    for value in arguments {
        let code_unit = match value.view() {
            crate::ValueView::Number(number) if number.is_finite() && number != 0.0 => {
                number.trunc().rem_euclid(65_536.0) as u16
            }
            crate::ValueView::Number(_) => 0,
            _ => unreachable!("fast path only accepts numeric arguments"),
        };
        result.push_unit(code_unit);
    }
    result.finish()
}

pub(in crate::bytecode) fn fast_string_from_char_code_primitives(
    arguments: &[Value],
) -> Option<Result<crate::JsString, RuntimeError>> {
    if arguments.iter().all(|value| value.is_number()) {
        return Some(Ok(fast_string_from_char_code_numbers(arguments)));
    }

    let mut result = crate::value::JsStringBuilder::with_capacity(arguments.len());
    for value in arguments {
        let number = match value.view() {
            crate::ValueView::Number(number) => number,
            crate::ValueView::String(source) => {
                match crate::conversion::js_string_to_number(source) {
                    Ok(number) => number,
                    Err(error) => return Some(Err(error)),
                }
            }
            crate::ValueView::Boolean(true) => 1.0,
            crate::ValueView::Boolean(false) | crate::ValueView::Null => 0.0,
            crate::ValueView::Undefined => f64::NAN,
            crate::ValueView::BigInt(_) => {
                return Some(Err(RuntimeError::type_error(
                    "cannot convert BigInt to number",
                )));
            }
            crate::ValueView::Object(_)
            | crate::ValueView::Function(_)
            | crate::ValueView::Array(_)
            | crate::ValueView::Map(_)
            | crate::ValueView::Set(_)
            | crate::ValueView::Proxy(_) => return None,
        };
        let code_unit = if number.is_finite() && number != 0.0 {
            number.trunc().rem_euclid(65_536.0) as u16
        } else {
            0
        };
        result.push_unit(code_unit);
    }
    Some(Ok(result.finish()))
}
