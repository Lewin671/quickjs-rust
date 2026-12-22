use std::cmp::Ordering;

use num_bigint::{BigInt, Sign};
use num_traits::{ToPrimitive, Zero};
use qjs_ast::{BinaryOp, UnaryOp};

use crate::{
    PreferredType, PropertyKey, RuntimeError, Value, call_function, error, has_property_key,
    is_truthy, property_value, symbol, to_int32_number, to_js_string_with_env, to_number_with_env,
    to_primitive_with_env, to_primitive_with_hint, to_property_key_value, to_uint32_number,
    value_prototype_slot,
};

pub(crate) fn eval_unary(
    op: UnaryOp,
    argument: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    match op {
        UnaryOp::Not => Ok(Value::boolean(!is_truthy(&argument))),
        UnaryOp::Plus => Ok(Value::number(to_number_with_env(argument, env)?)),
        // Unary `-` and `~` coerce with ToNumeric, so an operand that becomes a
        // BigInt (including a wrapper object or a Symbol.toPrimitive that
        // returns a BigInt) uses the BigInt operation rather than ToNumber,
        // which would throw.
        UnaryOp::Minus => match (to_numeric_with_env(argument, env)?).into_owned() {
            crate::ValueOwned::BigInt(value) => Ok(Value::bigint(-value.unwrap_or_clone())),
            crate::ValueOwned::Number(value) => Ok(Value::number(-value)),
            _ => unreachable!("ToNumeric yields a Number or BigInt"),
        },
        UnaryOp::BitwiseNot => match (to_numeric_with_env(argument, env)?).into_owned() {
            crate::ValueOwned::BigInt(value) => Ok(Value::bigint(!value.unwrap_or_clone())),
            crate::ValueOwned::Number(value) => {
                Ok(Value::number(f64::from(!to_int32_number(value))))
            }
            _ => unreachable!("ToNumeric yields a Number or BigInt"),
        },
        UnaryOp::Void => Ok(Value::undefined()),
        UnaryOp::Typeof | UnaryOp::Delete => {
            unreachable!("operator requires unevaluated operand handling")
        }
    }
}

pub(crate) fn eval_binary(
    left: Value,
    op: BinaryOp,
    right: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    if op == BinaryOp::In {
        return eval_in(left, right, env);
    }
    if op == BinaryOp::Instanceof {
        return eval_instanceof(left, right, env);
    }

    match op {
        BinaryOp::Eq => return Ok(Value::boolean(abstract_eq(&left, &right, env)?)),
        BinaryOp::Ne => return Ok(Value::boolean(!abstract_eq(&left, &right, env)?)),
        BinaryOp::StrictEq => return Ok(Value::boolean(strict_eq(&left, &right))),
        BinaryOp::StrictNe => return Ok(Value::boolean(!strict_eq(&left, &right))),
        BinaryOp::Add => {
            let left = to_primitive_with_env(left, env)?;
            let right = to_primitive_with_env(right, env)?;
            let (left, right) = match crate::bytecode::concat_primitives(left, right) {
                Ok(concatenated) => return Ok(concatenated),
                Err(operands) => operands,
            };
            if matches!(left.view(), crate::ValueView::String(_))
                || matches!(right.view(), crate::ValueView::String(_))
            {
                let mut accumulator = to_js_string_with_env(left, env)?;
                let suffix = to_js_string_with_env(right, env)?;
                accumulator.append_in_place(&suffix);
                return Ok(Value::string(accumulator));
            }
            if matches!(left.view(), crate::ValueView::BigInt(_))
                || matches!(right.view(), crate::ValueView::BigInt(_))
            {
                return eval_bigint_binary(left, op, right);
            }
            return Ok(Value::number(
                to_number_with_env(left, env)? + to_number_with_env(right, env)?,
            ));
        }
        BinaryOp::Lt | BinaryOp::Le | BinaryOp::Gt | BinaryOp::Ge => {
            return eval_relational(left, op, right, env);
        }
        _ => {}
    }

    let left = to_numeric_with_env(left, env)?;
    let right = to_numeric_with_env(right, env)?;

    if matches!(left.view(), crate::ValueView::BigInt(_))
        || matches!(right.view(), crate::ValueView::BigInt(_))
    {
        return eval_bigint_binary(left, op, right);
    }

    let (crate::ValueView::Number(left), crate::ValueView::Number(right)) =
        (left.view(), right.view())
    else {
        unreachable!("ToNumeric should return either Number or BigInt")
    };

    let value = match op {
        BinaryOp::Add => left + right,
        BinaryOp::Sub => left - right,
        BinaryOp::Mul => left * right,
        BinaryOp::Pow => number_exponentiate(left, right),
        BinaryOp::Div => left / right,
        BinaryOp::Rem => number_remainder(left, right),
        BinaryOp::Shl => {
            return Ok(Value::number(f64::from(
                to_int32_number(left) << (to_uint32_number(right) & 0x1f),
            )));
        }
        BinaryOp::Shr => {
            return Ok(Value::number(f64::from(
                to_int32_number(left) >> (to_uint32_number(right) & 0x1f),
            )));
        }
        BinaryOp::UShr => {
            return Ok(Value::number(f64::from(
                to_uint32_number(left) >> (to_uint32_number(right) & 0x1f),
            )));
        }
        BinaryOp::BitwiseAnd => {
            return Ok(Value::number(f64::from(
                to_int32_number(left) & to_int32_number(right),
            )));
        }
        BinaryOp::BitwiseXor => {
            return Ok(Value::number(f64::from(
                to_int32_number(left) ^ to_int32_number(right),
            )));
        }
        BinaryOp::BitwiseOr => {
            return Ok(Value::number(f64::from(
                to_int32_number(left) | to_int32_number(right),
            )));
        }
        BinaryOp::Eq
        | BinaryOp::StrictEq
        | BinaryOp::Ne
        | BinaryOp::StrictNe
        | BinaryOp::Lt
        | BinaryOp::Le
        | BinaryOp::Gt
        | BinaryOp::Ge
        | BinaryOp::In
        | BinaryOp::Instanceof
        | BinaryOp::LogicalAnd
        | BinaryOp::LogicalOr
        | BinaryOp::NullishCoalescing => unreachable!("handled before numeric binary evaluation"),
    };
    Ok(Value::number(value))
}

/// Number::remainder (the `%` operator). Integer-valued operands take the
/// hardware integer remainder instead of a libm `fmod` call, which costs a
/// function call plus a full IEEE reduction loop even for small operands.
/// The results agree exactly: for integers representable in `i32`, `fmod`
/// returns the truncated remainder, which is what `i32::wrapping_rem`
/// computes. The one place the two disagree is the sign of a zero result —
/// `(-4) % 2` is `-0` — so a zero result keeps the dividend's sign.
#[inline]
pub(crate) fn number_remainder(left: f64, right: f64) -> f64 {
    let left_int = left as i32;
    let right_int = right as i32;
    if f64::from(left_int) == left
        && f64::from(right_int) == right
        && right_int != 0
        && !(left_int == i32::MIN && right_int == -1)
    {
        let remainder = left_int % right_int;
        if remainder == 0 {
            // JavaScript keeps the dividend's sign on a zero remainder, and
            // `f64::from(0i32)` cannot express `-0`.
            return if left.is_sign_negative() { -0.0 } else { 0.0 };
        }
        return f64::from(remainder);
    }
    left % right
}

/// Number::exponentiate (the `**` operator and `Math.pow`).
///
/// Exact ECMA-262 §6.1.6.1.3 algebraic exponents (`±0`, `1`, `-1`, `2`, `0.5`,
/// `-0.5`) resolve inline via hardware arithmetic / `sqrt` without calling
/// `libm::pow`. A NaN exponent, or a base whose magnitude is exactly 1 raised
/// to an infinite exponent, both yield NaN; every other case follows IEEE 754
/// `pow`.
#[inline]
pub(crate) fn number_exponentiate(base: f64, exponent: f64) -> f64 {
    if exponent == 0.0 {
        return 1.0;
    }
    if base.is_nan() || exponent.is_nan() {
        return f64::NAN;
    }
    if exponent == 1.0 {
        return base;
    }
    if exponent == -1.0 {
        return 1.0 / base;
    }
    if exponent == 2.0 {
        return base * base;
    }
    if exponent == 0.5 {
        if base == 0.0 {
            return 0.0;
        }
        if base == f64::NEG_INFINITY {
            return f64::INFINITY;
        }
        if base < 0.0 {
            return f64::NAN;
        }
        return base.sqrt();
    }
    if exponent == -0.5 {
        if base == 0.0 {
            return f64::INFINITY;
        }
        if base.is_infinite() {
            return 0.0;
        }
        if base < 0.0 {
            return f64::NAN;
        }
        return 1.0 / base.sqrt();
    }
    number_exponentiate_powf(base, exponent)
}

#[inline(never)]
fn number_exponentiate_powf(base: f64, exponent: f64) -> f64 {
    if base.abs() == 1.0 && exponent.is_infinite() {
        return f64::NAN;
    }
    base.powf(exponent)
}

fn to_numeric_with_env(
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let primitive = match value.into_owned() {
        value @ (crate::ValueOwned::Object(_)
        | crate::ValueOwned::Function(_)
        | crate::ValueOwned::Array(_)
        | crate::ValueOwned::Map(_)
        | crate::ValueOwned::Set(_)
        | crate::ValueOwned::Proxy(_)) => {
            to_primitive_with_hint(value.into_value(), PreferredType::Number, env)?
        }
        value => value.into_value(),
    };
    match primitive.into_owned() {
        crate::ValueOwned::BigInt(b) => Ok(Value::bigint_ref(b)),
        value => {
            let value = value.into_value();
            Ok(Value::number(to_number_with_env(value, env)?))
        }
    }
}

fn eval_bigint_binary(left: Value, op: BinaryOp, right: Value) -> Result<Value, RuntimeError> {
    let (crate::ValueOwned::BigInt(left), crate::ValueOwned::BigInt(right)) =
        (left.into_owned(), right.into_owned())
    else {
        return Err(bigint_mix_error());
    };
    let left = left.unwrap_or_clone();
    let right = right.unwrap_or_clone();
    let value = match op {
        BinaryOp::Add => left + right,
        BinaryOp::Sub => left - right,
        BinaryOp::Mul => left * right,
        BinaryOp::Div => {
            if right.is_zero() {
                return Err(bigint_division_by_zero_error());
            }
            left / right
        }
        BinaryOp::Rem => {
            if right.is_zero() {
                return Err(bigint_division_by_zero_error());
            }
            left % right
        }
        BinaryOp::Pow => {
            let Some(exponent) = right.to_u32() else {
                return Err(RuntimeError {
                    thrown: None,
                    message: "RangeError: BigInt exponent is too large".to_owned(),
                });
            };
            if right < BigInt::zero() {
                return Err(RuntimeError {
                    thrown: None,
                    message: "RangeError: BigInt exponent must be positive".to_owned(),
                });
            }
            left.pow(exponent)
        }
        BinaryOp::BitwiseAnd => left & right,
        BinaryOp::BitwiseXor => left ^ right,
        BinaryOp::BitwiseOr => left | right,
        BinaryOp::Shl => bigint_left_shift(left, right)?,
        BinaryOp::Shr => bigint_signed_right_shift(left, right)?,
        BinaryOp::UShr => {
            return Err(RuntimeError {
                thrown: None,
                message: "TypeError: BigInts have no unsigned right shift".to_owned(),
            });
        }
        _ => unreachable!("BigInt binary operator should be arithmetic or bitwise"),
    };
    Ok(Value::bigint(value))
}

fn bigint_left_shift(left: BigInt, right: BigInt) -> Result<BigInt, RuntimeError> {
    let (negative, amount) = bigint_shift_count(right)?;
    Ok(if negative {
        left >> amount
    } else {
        left << amount
    })
}

fn bigint_signed_right_shift(left: BigInt, right: BigInt) -> Result<BigInt, RuntimeError> {
    let (negative, amount) = bigint_shift_count(right)?;
    Ok(if negative {
        left << amount
    } else {
        left >> amount
    })
}

fn bigint_shift_count(value: BigInt) -> Result<(bool, usize), RuntimeError> {
    let negative = value.sign() == Sign::Minus;
    let magnitude = if negative { -value } else { value };
    let Some(amount) = magnitude.to_usize() else {
        return Err(RuntimeError {
            thrown: None,
            message: "RangeError: BigInt shift count is too large".to_owned(),
        });
    };
    Ok((negative, amount))
}

fn eval_relational(
    left: Value,
    op: BinaryOp,
    right: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let left = to_primitive_with_env(left, env)?;
    let right = to_primitive_with_env(right, env)?;
    if let (crate::ValueView::String(left), crate::ValueView::String(right)) =
        ((left).view(), (right).view())
    {
        let ordering = left.cmp(right);
        let value = match op {
            BinaryOp::Lt => ordering == Ordering::Less,
            BinaryOp::Le => ordering != Ordering::Greater,
            BinaryOp::Gt => ordering == Ordering::Greater,
            BinaryOp::Ge => ordering != Ordering::Less,
            _ => unreachable!("relational operator required"),
        };
        return Ok(Value::boolean(value));
    }
    if let (crate::ValueView::BigInt(left), crate::ValueView::BigInt(right)) =
        ((left).view(), (right).view())
    {
        let value = match op {
            BinaryOp::Lt => left < right,
            BinaryOp::Le => left <= right,
            BinaryOp::Gt => left > right,
            BinaryOp::Ge => left >= right,
            _ => unreachable!("relational operator required"),
        };
        return Ok(Value::boolean(value));
    }
    if matches!(left.view(), crate::ValueView::BigInt(_))
        || matches!(right.view(), crate::ValueView::BigInt(_))
    {
        return eval_bigint_mixed_relational(left, op, right, env);
    }

    let left = to_number_with_env(left, env)?;
    let right = to_number_with_env(right, env)?;
    let value = match op {
        BinaryOp::Lt => left < right,
        BinaryOp::Le => left <= right,
        BinaryOp::Gt => left > right,
        BinaryOp::Ge => left >= right,
        _ => unreachable!("relational operator required"),
    };
    Ok(Value::boolean(value))
}

fn strict_eq(left: &Value, right: &Value) -> bool {
    left == right
}

/// `left op right` for the operand pairs whose evaluation runs no user code
/// and needs no environment: strict equality always, and loose equality
/// between two strings, two booleans, or `null`/`undefined`. `None` sends
/// the caller down `eval_binary`. Executors that would otherwise build a
/// throwaway frame just to compare two strings use this first.
pub(crate) fn eval_binary_without_env(left: &Value, op: BinaryOp, right: &Value) -> Option<Value> {
    let equal = match op {
        BinaryOp::StrictEq => return Some(Value::boolean(strict_eq(left, right))),
        BinaryOp::StrictNe => return Some(Value::boolean(!strict_eq(left, right))),
        BinaryOp::Eq | BinaryOp::Ne => match (left.view(), right.view()) {
            (crate::ValueView::Number(left), crate::ValueView::Number(right)) => left == right,
            (crate::ValueView::String(left), crate::ValueView::String(right)) => left == right,
            (crate::ValueView::Boolean(left), crate::ValueView::Boolean(right)) => left == right,
            (crate::ValueView::BigInt(left), crate::ValueView::BigInt(right)) => left == right,
            // Symbols are represented as `Value::Object` internally, and
            // `symbol == Object(symbol)` must invoke `ToPrimitive` via `abstract_eq`.
            (crate::ValueView::Object(l), crate::ValueView::Object(r))
                if symbol::is_symbol_primitive(l) == symbol::is_symbol_primitive(r) =>
            {
                strict_eq(left, right)
            }
            (crate::ValueView::Array(_), crate::ValueView::Array(_))
            | (crate::ValueView::Function(_), crate::ValueView::Function(_))
            | (crate::ValueView::Map(_), crate::ValueView::Map(_))
            | (crate::ValueView::Set(_), crate::ValueView::Set(_))
            | (crate::ValueView::Proxy(_), crate::ValueView::Proxy(_)) => strict_eq(left, right),
            (
                crate::ValueView::Null | crate::ValueView::Undefined,
                crate::ValueView::Null | crate::ValueView::Undefined,
            ) => true,
            // Handle `Value::Function` directly using read-only `native_kind`
            // so Annex B `IsHTMLDDA == null/undefined` stays exact and inline
            // without bouncing ordinary `fn == null` checks through `abstract_eq`.
            (
                crate::ValueView::Function(function),
                crate::ValueView::Null | crate::ValueView::Undefined,
            ) => matches!(
                function.native_kind(),
                Some(crate::NativeFunction::IsHtmlDda)
            ),
            (
                crate::ValueView::Null | crate::ValueView::Undefined,
                crate::ValueView::Function(function),
            ) => matches!(
                function.native_kind(),
                Some(crate::NativeFunction::IsHtmlDda)
            ),
            (
                crate::ValueView::Null | crate::ValueView::Undefined,
                crate::ValueView::Number(_)
                | crate::ValueView::Boolean(_)
                | crate::ValueView::String(_)
                | crate::ValueView::BigInt(_)
                | crate::ValueView::Object(_)
                | crate::ValueView::Array(_)
                | crate::ValueView::Map(_)
                | crate::ValueView::Set(_)
                | crate::ValueView::Proxy(_),
            )
            | (
                crate::ValueView::Number(_)
                | crate::ValueView::Boolean(_)
                | crate::ValueView::String(_)
                | crate::ValueView::BigInt(_)
                | crate::ValueView::Object(_)
                | crate::ValueView::Array(_)
                | crate::ValueView::Map(_)
                | crate::ValueView::Set(_)
                | crate::ValueView::Proxy(_),
                crate::ValueView::Null | crate::ValueView::Undefined,
            ) => false,
            _ => return None,
        },
        BinaryOp::Lt | BinaryOp::Le | BinaryOp::Gt | BinaryOp::Ge => {
            let result = match (left.view(), right.view()) {
                (crate::ValueView::String(left), crate::ValueView::String(right)) => {
                    // Two strings compare by code units; no conversion can run.
                    let ordering = left.cmp(right);
                    match op {
                        BinaryOp::Lt => ordering.is_lt(),
                        BinaryOp::Le => ordering.is_le(),
                        BinaryOp::Gt => ordering.is_gt(),
                        _ => ordering.is_ge(),
                    }
                }
                (
                    crate::ValueView::Undefined,
                    crate::ValueView::Number(_)
                    | crate::ValueView::Boolean(_)
                    | crate::ValueView::Null
                    | crate::ValueView::Undefined
                    | crate::ValueView::String(_)
                    | crate::ValueView::BigInt(_),
                )
                | (
                    crate::ValueView::Number(_)
                    | crate::ValueView::Boolean(_)
                    | crate::ValueView::Null
                    | crate::ValueView::String(_)
                    | crate::ValueView::BigInt(_),
                    crate::ValueView::Undefined,
                ) => false,
                (left_view, right_view) => {
                    // Excludes `Object` (which also carries Symbol primitives)
                    // so `ToNumber(Symbol)` TypeError and `ToPrimitive` still
                    // route through `eval_relational`.
                    let l = match left_view {
                        crate::ValueView::Number(n) => n,
                        crate::ValueView::Boolean(b) => f64::from(u8::from(b)),
                        crate::ValueView::Null => 0.0,
                        _ => return None,
                    };
                    let r = match right_view {
                        crate::ValueView::Number(n) => n,
                        crate::ValueView::Boolean(b) => f64::from(u8::from(b)),
                        crate::ValueView::Null => 0.0,
                        _ => return None,
                    };
                    match op {
                        BinaryOp::Lt => l < r,
                        BinaryOp::Le => l <= r,
                        BinaryOp::Gt => l > r,
                        _ => l >= r,
                    }
                }
            };
            return Some(Value::boolean(result));
        }
        BinaryOp::Instanceof => {
            return eval_instanceof_without_env(left, right).map(Value::boolean);
        }
        BinaryOp::Add
        | BinaryOp::Sub
        | BinaryOp::Mul
        | BinaryOp::Div
        | BinaryOp::Rem
        | BinaryOp::Pow
        | BinaryOp::Shl
        | BinaryOp::Shr
        | BinaryOp::UShr
        | BinaryOp::BitwiseAnd
        | BinaryOp::BitwiseOr
        | BinaryOp::BitwiseXor => {
            // Only pure numeric/boolean/null/undefined primitives: excludes
            // `Object` (which carries Symbol primitives whose `ToNumber` throws
            // `TypeError` and objects with `ToPrimitive`), `BigInt`, and `String`.
            let l = match left.view() {
                crate::ValueView::Number(n) => n,
                crate::ValueView::Boolean(b) => f64::from(u8::from(b)),
                crate::ValueView::Null => 0.0,
                crate::ValueView::Undefined => f64::NAN,
                _ => return None,
            };
            let r = match right.view() {
                crate::ValueView::Number(n) => n,
                crate::ValueView::Boolean(b) => f64::from(u8::from(b)),
                crate::ValueView::Null => 0.0,
                crate::ValueView::Undefined => f64::NAN,
                _ => return None,
            };
            return crate::bytecode::fast_number_binary_numbers(l, op, r);
        }
        _ => return None,
    };
    Some(Value::boolean(if op == BinaryOp::Eq {
        equal
    } else {
        !equal
    }))
}

fn abstract_eq(
    left: &Value,
    right: &Value,
    env: &mut crate::context::Context<'_>,
) -> Result<bool, RuntimeError> {
    match (left.view(), right.view()) {
        (crate::ValueView::Null, crate::ValueView::Undefined)
        | (crate::ValueView::Undefined, crate::ValueView::Null) => Ok(true),
        (_, crate::ValueView::Null | crate::ValueView::Undefined)
            if crate::html_dda::is_html_dda(left) =>
        {
            Ok(true)
        }
        (crate::ValueView::Null | crate::ValueView::Undefined, _)
            if crate::html_dda::is_html_dda(right) =>
        {
            Ok(true)
        }
        (crate::ValueView::BigInt(left), crate::ValueView::String(right))
        | (crate::ValueView::String(right), crate::ValueView::BigInt(left)) => {
            Ok(crate::bigint::parse_bigint_js_string(right).is_some_and(|value| value == **left))
        }
        (crate::ValueView::BigInt(left), crate::ValueView::Number(right))
        | (crate::ValueView::Number(right), crate::ValueView::BigInt(left)) => {
            Ok(number_bigint_eq(right, left))
        }
        (crate::ValueView::Number(_), crate::ValueView::String(value)) => {
            Ok(left == &Value::number(to_number_with_env(Value::string(value.clone()), env)?))
        }
        (crate::ValueView::String(value), crate::ValueView::Number(_)) => {
            Ok(&Value::number(to_number_with_env(Value::string(value.clone()), env)?) == right)
        }
        (crate::ValueView::Boolean(value), _) => {
            abstract_eq(&Value::number(if value { 1.0 } else { 0.0 }), right, env)
        }
        (_, crate::ValueView::Boolean(value)) => {
            abstract_eq(left, &Value::number(if value { 1.0 } else { 0.0 }), env)
        }
        (_, _) if is_abstract_eq_object(left) && is_abstract_eq_primitive_for_object(right) => {
            let primitive = to_primitive_with_env(left.clone(), env)?;
            abstract_eq(&primitive, right, env)
        }
        (_, _) if is_abstract_eq_primitive_for_object(left) && is_abstract_eq_object(right) => {
            let primitive = to_primitive_with_env(right.clone(), env)?;
            abstract_eq(left, &primitive, env)
        }
        _ => Ok(strict_eq(left, right)),
    }
}

fn is_abstract_eq_primitive_for_object(value: &Value) -> bool {
    matches!(
        value.view(),
        crate::ValueView::String(_) | crate::ValueView::Number(_) | crate::ValueView::BigInt(_)
    ) || is_symbol_primitive_value(value)
}

fn is_abstract_eq_object(value: &Value) -> bool {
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

fn is_symbol_primitive_value(value: &Value) -> bool {
    matches!(value.view(), crate::ValueView::Object(object) if symbol::is_symbol_primitive(object))
}

fn eval_bigint_mixed_relational(
    left: Value,
    op: BinaryOp,
    right: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let left = bigint_relational_operand(left, env)?;
    let right = bigint_relational_operand(right, env)?;
    Ok(Value::boolean(match op {
        BinaryOp::Lt => left.partial_cmp(&right) == Some(Ordering::Less),
        BinaryOp::Le => left
            .partial_cmp(&right)
            .is_some_and(|ordering| ordering != Ordering::Greater),
        BinaryOp::Gt => left.partial_cmp(&right) == Some(Ordering::Greater),
        BinaryOp::Ge => left
            .partial_cmp(&right)
            .is_some_and(|ordering| ordering != Ordering::Less),
        _ => unreachable!("relational operator required"),
    }))
}

fn bigint_relational_operand(
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<BigIntComparable, RuntimeError> {
    Ok(match value.into_owned() {
        crate::ValueOwned::BigInt(value) => BigIntComparable::BigInt(value),
        // A String operand uses StringToBigInt: an integer literal compares
        // exactly as a BigInt (no f64 precision loss); any other string is
        // undefined, modelled here by NaN so every comparison yields false.
        crate::ValueOwned::String(value) => match crate::bigint::parse_bigint_js_string(&value) {
            Some(parsed) => BigIntComparable::BigInt(crate::value::BigIntRef::new(parsed)),
            None => BigIntComparable::Number(f64::NAN),
        },
        value => {
            let value = value.into_value();
            BigIntComparable::Number(to_number_with_env(value, env)?)
        }
    })
}

enum BigIntComparable {
    BigInt(crate::value::BigIntRef),
    Number(f64),
}

impl BigIntComparable {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        match (self, other) {
            (Self::BigInt(left), Self::BigInt(right)) => Some(left.cmp(right)),
            (Self::Number(left), Self::Number(right)) => left.partial_cmp(right),
            (Self::Number(number), Self::BigInt(bigint)) => number_bigint_ordering(*number, bigint),
            (Self::BigInt(bigint), Self::Number(number)) => {
                number_bigint_ordering(*number, bigint).map(Ordering::reverse)
            }
        }
    }
}

fn number_bigint_eq(number: f64, bigint: &BigInt) -> bool {
    if !number.is_finite() {
        return false;
    }
    finite_number_to_integer_bigint(number).is_some_and(|integer| integer == *bigint)
}

fn number_bigint_ordering(number: f64, bigint: &BigInt) -> Option<Ordering> {
    if number.is_nan() {
        return None;
    }
    if number == f64::INFINITY {
        return Some(Ordering::Greater);
    }
    if number == f64::NEG_INFINITY {
        return Some(Ordering::Less);
    }
    if let Some(integer) = finite_number_to_integer_bigint(number) {
        return Some(integer.cmp(bigint));
    }
    if let Some(bigint_number) = bigint.to_f64() {
        return number.partial_cmp(&bigint_number);
    }
    Some(match bigint.sign() {
        Sign::Minus => Ordering::Greater,
        Sign::NoSign | Sign::Plus => Ordering::Less,
    })
}

fn finite_number_to_integer_bigint(number: f64) -> Option<BigInt> {
    if !number.is_finite() {
        return None;
    }
    if number == 0.0 {
        return Some(BigInt::zero());
    }

    let bits = number.to_bits();
    let is_negative = bits >> 63 != 0;
    let exponent_bits = ((bits >> 52) & 0x7ff) as i32;
    let fraction = bits & ((1u64 << 52) - 1);
    let (mantissa, exponent) = if exponent_bits == 0 {
        (fraction, -1074)
    } else {
        ((1u64 << 52) | fraction, exponent_bits - 1075)
    };

    let mut integer = if exponent >= 0 {
        BigInt::from(mantissa) << (exponent as usize)
    } else {
        let shift = (-exponent) as u32;
        if shift >= u64::BITS {
            return None;
        }
        let mask = (1u64 << shift) - 1;
        if mantissa & mask != 0 {
            return None;
        }
        BigInt::from(mantissa >> shift)
    };
    if is_negative {
        integer = -integer;
    }
    Some(integer)
}

fn bigint_mix_error() -> RuntimeError {
    RuntimeError {
        thrown: None,
        message: "TypeError: cannot mix BigInt and other types".to_owned(),
    }
}

fn bigint_division_by_zero_error() -> RuntimeError {
    RuntimeError {
        thrown: None,
        message: "RangeError: BigInt division by zero".to_owned(),
    }
}

/// Callback-free fast path for `left instanceof right` (`OrdinaryHasInstance`).
///
/// Soundness invariant:
/// - Returns `None` ("not handled, fall through to `eval_instanceof`"), never
///   `Some(false)`, on any bail condition.
/// - Bails (`None`) on non-functions, bound/generator/async functions, missing
///   creation realm or `Symbol.hasInstance`, any own or inherited
///   `Symbol.hasInstance` property on the RHS prototype chain, any Proxy,
///   module-namespace exotic, typed-array exotic, or non-object `.prototype`
///   on either chain walk, or any chain exceeding 64 links.
/// - Preserves ES2025 `OrdinaryHasInstance` step order: non-object `left`
///   returns `Some(false)` before reading `right.prototype`.
#[cold]
#[inline(never)]
pub(crate) fn eval_instanceof_without_env(left: &Value, right: &Value) -> Option<bool> {
    let crate::ValueView::Function(function) = right.view() else {
        return None;
    };
    if function.bound.is_some() || function.is_generator || function.is_async {
        return None;
    }
    // Fail-closed: creation realm, %Function.prototype%, and Symbol.hasInstance must resolve.
    let realm = function.realm()?;
    if !function.has_default_proto_and_no_has_instance(realm) {
        let func_proto = realm.function_prototype()?;
        let has_instance = symbol::realm_has_instance_symbol(realm)?;
        if function.own_symbol_property(&has_instance).is_some() {
            return None;
        }
        // Verify no custom Symbol.hasInstance exists on RHS's [[Prototype]] chain
        // before reaching %Function.prototype% (whose [@@hasInstance] is
        // non-writable, non-configurable OrdinaryHasInstance) or null.
        let mut proto_slot = function.effective_internal_prototype();
        let mut steps = 0usize;
        while let Some(proto) = proto_slot {
            if proto.ptr_eq(&func_proto) {
                break;
            }
            if steps >= 64 {
                return None;
            }
            steps += 1;
            match proto {
                crate::Prototype::Proxy(_) => return None,
                crate::Prototype::Object(obj) => {
                    if obj.is_module_namespace_exotic()
                        || obj.is_typed_array_exotic()
                        || symbol::is_symbol_primitive(&obj)
                    {
                        return None;
                    }
                    if let Some(prop) = obj.own_symbol_property(&has_instance) {
                        if !prop.is_accessor()
                            && matches!(
                                prop.value.view(),
                                crate::ValueView::Function(f)
                                    if f.native
                                        == Some(
                                            crate::function::NativeFunction::FunctionPrototypeHasInstance
                                        )
                            )
                        {
                            break;
                        }
                        return None;
                    }
                    proto_slot = obj.prototype_slot();
                }
                crate::Prototype::Map(map) => {
                    let obj = map.object();
                    if obj.is_module_namespace_exotic()
                        || obj.is_typed_array_exotic()
                        || symbol::is_symbol_primitive(&obj)
                    {
                        return None;
                    }
                    if obj.own_symbol_property(&has_instance).is_some() {
                        return None;
                    }
                    proto_slot = obj.prototype_slot();
                }
                crate::Prototype::Set(set) => {
                    let obj = set.object();
                    if obj.is_module_namespace_exotic()
                        || obj.is_typed_array_exotic()
                        || symbol::is_symbol_primitive(&obj)
                    {
                        return None;
                    }
                    if obj.own_symbol_property(&has_instance).is_some() {
                        return None;
                    }
                    proto_slot = obj.prototype_slot();
                }
                crate::Prototype::Array(array) => {
                    let arr = array.array_ref();
                    if arr.own_symbol_property(&has_instance).is_some() {
                        return None;
                    }
                    proto_slot = arr.prototype_slot();
                }
                crate::Prototype::Function(parent) => {
                    if let Some(prop) = parent.own_symbol_property(&has_instance) {
                        if !prop.is_accessor()
                            && matches!(
                                prop.value.view(),
                                crate::ValueView::Function(f)
                                    if f.native
                                        == Some(
                                            crate::function::NativeFunction::FunctionPrototypeHasInstance
                                        )
                            )
                        {
                            break;
                        }
                        return None;
                    }
                    proto_slot = parent.effective_internal_prototype();
                }
            }
        }
    }
    // OrdinaryHasInstance step 3: non-object LHS returns false before reading
    // `right.prototype` (observably skips any `.prototype` getter).
    if !instanceof_prototype_is_object(left) {
        return Some(false);
    }
    if let crate::ValueView::Object(obj) = left.view()
        && let Some(target_addr) = function.constructor_prototype_object_addr()
        && let Some(matched) = obj.has_object_prototype_in_short_chain(target_addr)
    {
        return Some(matched);
    }
    let mut current = match left.view() {
        crate::ValueView::Object(obj) => {
            if obj.is_module_namespace_exotic() || obj.is_typed_array_exotic() {
                return None;
            }
            obj.prototype_slot()
        }
        crate::ValueView::Map(map) => {
            let obj = map.object();
            if obj.is_module_namespace_exotic() || obj.is_typed_array_exotic() {
                return None;
            }
            obj.prototype_slot()
        }
        crate::ValueView::Set(set) => {
            let obj = set.object();
            if obj.is_module_namespace_exotic() || obj.is_typed_array_exotic() {
                return None;
            }
            obj.prototype_slot()
        }
        crate::ValueView::Array(arr) => arr.prototype_slot(),
        crate::ValueView::Function(func) => func.effective_internal_prototype(),
        crate::ValueView::Proxy(_) => return None,
        _ => unreachable!("non-object already returned Some(false)"),
    };
    let prototype = function.constructor_prototype_data()?;
    if !instanceof_prototype_is_object(&prototype)
        || matches!(prototype.view(), crate::ValueView::Proxy(_))
        || matches!(
            prototype.view(),
            crate::ValueView::Object(obj)
                if obj.is_module_namespace_exotic() || obj.is_typed_array_exotic()
        )
    {
        return None;
    }
    let mut steps = 0usize;
    while let Some(proto) = current {
        if steps >= 64 {
            return None;
        }
        steps += 1;
        match proto {
            crate::Prototype::Proxy(_) => return None,
            crate::Prototype::Object(obj) => {
                if obj.is_module_namespace_exotic()
                    || obj.is_typed_array_exotic()
                    || symbol::is_symbol_primitive(&obj)
                {
                    return None;
                }
                if matches!(prototype.view(), crate::ValueView::Object(target) if obj.ptr_eq(target))
                {
                    return Some(true);
                }
                current = obj.prototype_slot();
            }
            crate::Prototype::Map(map) => {
                let obj = map.object();
                if obj.is_module_namespace_exotic()
                    || obj.is_typed_array_exotic()
                    || symbol::is_symbol_primitive(&obj)
                {
                    return None;
                }
                if matches!(prototype.view(), crate::ValueView::Map(target) if map.ptr_eq(target)) {
                    return Some(true);
                }
                current = obj.prototype_slot();
            }
            crate::Prototype::Set(set) => {
                let obj = set.object();
                if obj.is_module_namespace_exotic()
                    || obj.is_typed_array_exotic()
                    || symbol::is_symbol_primitive(&obj)
                {
                    return None;
                }
                if matches!(prototype.view(), crate::ValueView::Set(target) if set.ptr_eq(target)) {
                    return Some(true);
                }
                current = obj.prototype_slot();
            }
            crate::Prototype::Array(array) => {
                let arr = array.array_ref();
                if matches!(prototype.view(), crate::ValueView::Array(target) if arr.ptr_eq(target))
                {
                    return Some(true);
                }
                current = arr.prototype_slot();
            }
            crate::Prototype::Function(func) => {
                if matches!(prototype.view(), crate::ValueView::Function(target) if func.ptr_eq(target))
                {
                    return Some(true);
                }
                current = func.effective_internal_prototype();
            }
        }
    }
    Some(false)
}

fn eval_instanceof(
    left: Value,
    right: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    instance_of(left, right, env).map(Value::boolean)
}

/// `InstanceofOperator`. A bound function defers to its target through the
/// whole operator, so the target's own `Symbol.hasInstance` decides; a chain of
/// bound functions is walked here instead of by recursion.
fn instance_of(
    left: Value,
    mut right: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<bool, RuntimeError> {
    let mut unwrap_hops: u32 = 0;
    loop {
        if unwrap_hops != 0 && (unwrap_hops & 0xff) == 0 {
            env.poll_interrupt()?;
        }
        if let Some(result) = custom_has_instance(&left, &right, env)? {
            return Ok(result);
        }
        let Some(target) = bound_target(&right) else {
            return unbound_has_instance(left, right, env);
        };
        right = target;
        unwrap_hops = unwrap_hops.wrapping_add(1);
    }
}

/// Calls the `Symbol.hasInstance` method of `right`. `None` means that there is
/// none, or that it is the intrinsic one, so OrdinaryHasInstance applies.
fn custom_has_instance(
    left: &Value,
    right: &Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Option<bool>, RuntimeError> {
    if matches!(
        right.view(),
        crate::ValueView::Function(function) if function.native.is_some_and(error::is_native_error)
    ) {
        return Ok(None);
    }
    let Some(symbol) = symbol::has_instance_symbol(env) else {
        return Ok(None);
    };
    // An ordinary function with no own @@hasInstance whose [[Prototype]]
    // is %Function.prototype% inherits that object's method, which is
    // non-writable and non-configurable: OrdinaryHasInstance.
    if let crate::ValueView::Function(function) = right.view()
        && function.bound.is_none()
        && !function.is_generator
        && !function.is_async
        && function.internal_prototype_slot().is_none()
        && function.own_symbol_property(&symbol).is_none()
    {
        return Ok(None);
    }
    let method = crate::property_value_key(right.clone(), &PropertyKey::Symbol(symbol), env)?;
    match method.view() {
        crate::ValueView::Undefined | crate::ValueView::Null => return Ok(None),
        // `Function.prototype[Symbol.hasInstance]` is OrdinaryHasInstance, so
        // invoking it observably does nothing the direct call does not. Skipping
        // the call keeps the whole operation off the native-call path.
        crate::ValueView::Function(function)
            if function.native
                == Some(crate::function::NativeFunction::FunctionPrototypeHasInstance) =>
        {
            return Ok(None);
        }
        _ => {}
    }
    if !crate::function::is_callable_value(&method) {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: Symbol.hasInstance method is not callable".to_owned(),
        });
    }
    let result = call_function(method, right.clone(), vec![left.clone()], env, false)?;
    Ok(Some(is_truthy(&result)))
}

fn bound_target(value: &Value) -> Option<Value> {
    let bound = value.as_function()?.bound.as_ref()?;
    Some(bound.target.clone())
}

pub(crate) fn ordinary_has_instance(
    left: Value,
    right: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<bool, RuntimeError> {
    match bound_target(&right) {
        Some(target) => instance_of(left, target, env),
        None => unbound_has_instance(left, right, env),
    }
}

/// OrdinaryHasInstance for a constructor that is not a bound function.
fn unbound_has_instance(
    left: Value,
    constructor: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<bool, RuntimeError> {
    if !crate::function::is_callable_value(&constructor) {
        return Err(RuntimeError {
            thrown: None,
            message: "right-hand side of instanceof is not callable".to_owned(),
        });
    }
    // OrdinaryHasInstance step 3: a non-object operand is never an instance
    // (checked before reading the constructor's `prototype`).
    if !instanceof_prototype_is_object(&left) {
        return Ok(false);
    }
    let prototype = property_value(constructor, "prototype", env)?;
    if !instanceof_prototype_is_object(&prototype) {
        return Err(RuntimeError {
            thrown: None,
            message: "function prototype is not an object".to_owned(),
        });
    }
    // Walk the operand's [[GetPrototypeOf]] chain so a Proxy's getPrototypeOf
    // trap participates (and its invariant checks can throw), instead of a
    // structural walk over the raw prototype slots.
    let mut current = left;
    let mut hops: u32 = 0;
    loop {
        if hops != 0 && (hops & 0xff) == 0 {
            env.poll_interrupt()?;
        }
        match (value_get_prototype_of(current, env)?).into_owned() {
            crate::ValueOwned::Null => return Ok(false),
            proto => {
                let proto = proto.into_value();
                if proto.same_value(&prototype) {
                    return Ok(true);
                }
                current = proto;
                hops = hops.wrapping_add(1);
            }
        }
    }
}

/// A value's `[[GetPrototypeOf]]` as a JavaScript value (object or null),
/// dispatching a Proxy's `getPrototypeOf` trap.
fn value_get_prototype_of(
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    match value.into_owned() {
        crate::ValueOwned::Proxy(proxy) => crate::proxy::proxy_get_prototype_of(proxy, env),
        other => {
            let other = other.into_value();
            Ok(value_prototype_slot(other, env)
                .map(|prototype| prototype.to_value())
                .unwrap_or(Value::null()))
        }
    }
}

fn instanceof_prototype_is_object(value: &Value) -> bool {
    match value.view() {
        // Symbol primitives are represented as `Value::Object` internally but
        // are not objects for the purposes of OrdinaryHasInstance.
        crate::ValueView::Object(object) => !crate::symbol::is_symbol_primitive(object),
        crate::ValueView::Array(_)
        | crate::ValueView::Function(_)
        | crate::ValueView::Map(_)
        | crate::ValueView::Set(_)
        | crate::ValueView::Proxy(_) => true,
        _ => false,
    }
}

fn eval_in(
    left: Value,
    right: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    // `in` requires an object right operand (checked before HasProperty), and
    // must propagate an abrupt completion from a Proxy `has` trap verbatim
    // rather than masking it as a "not an object" error.
    if !matches!(
        right.view(),
        crate::ValueView::Object(_)
            | crate::ValueView::Map(_)
            | crate::ValueView::Set(_)
            | crate::ValueView::Proxy(_)
            | crate::ValueView::Array(_)
            | crate::ValueView::Function(_)
    ) {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: right operand of in is not an object".to_owned(),
        });
    }
    let key = to_property_key_value(left, env)?;
    has_property_key(right, env, &key).map(Value::boolean)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::JsString;

    #[test]
    fn eval_binary_without_env_matches_strict_and_loose_equality_invariants() {
        let obj_a = crate::eval("({})").expect("obj a");
        let obj_b = crate::eval("({})").expect("obj b");
        let sym_a = crate::eval("Symbol('a')").expect("sym a");
        let sym_b = crate::eval("Symbol('b')").expect("sym b");
        let func = crate::eval("(function () {})").expect("fn");
        let html_dda = crate::eval_test262("__quickjsRustIsHTMLDDA").expect("html dda");

        // Strict equality: NaN, +0/-0, BigInt, strings, objects, cross-type.
        assert_eq!(
            eval_binary_without_env(
                &Value::number(f64::NAN),
                BinaryOp::StrictEq,
                &Value::number(f64::NAN)
            ),
            Some(Value::boolean(false))
        );
        assert_eq!(
            eval_binary_without_env(
                &Value::number(f64::NAN),
                BinaryOp::StrictNe,
                &Value::number(f64::NAN)
            ),
            Some(Value::boolean(true))
        );
        assert_eq!(
            eval_binary_without_env(
                &Value::number(0.0),
                BinaryOp::StrictEq,
                &Value::number(-0.0)
            ),
            Some(Value::boolean(true))
        );
        assert_eq!(
            eval_binary_without_env(
                &Value::bigint(BigInt::from(42)),
                BinaryOp::StrictEq,
                &Value::bigint(BigInt::from(42))
            ),
            Some(Value::boolean(true))
        );
        assert_eq!(
            eval_binary_without_env(
                &Value::bigint(BigInt::from(42)),
                BinaryOp::StrictEq,
                &Value::number(42.0)
            ),
            Some(Value::boolean(false))
        );
        assert_eq!(
            eval_binary_without_env(
                &Value::string(JsString::from("abc")),
                BinaryOp::StrictEq,
                &Value::string(JsString::from("abc"))
            ),
            Some(Value::boolean(true))
        );
        assert_eq!(
            eval_binary_without_env(
                &Value::string(JsString::from("abc")),
                BinaryOp::StrictEq,
                &Value::string(JsString::from("abd"))
            ),
            Some(Value::boolean(false))
        );

        // Loose equality vs null/undefined: non-Function returns false/true,
        // Function (including IsHTMLDDA) returns None so abstract_eq runs.
        assert_eq!(
            eval_binary_without_env(
                const { &Value::null() },
                BinaryOp::Eq,
                const { &Value::undefined() }
            ),
            Some(Value::boolean(true))
        );
        assert_eq!(
            eval_binary_without_env(&obj_a, BinaryOp::Eq, const { &Value::null() }),
            Some(Value::boolean(false))
        );
        assert_eq!(
            eval_binary_without_env(const { &Value::undefined() }, BinaryOp::Ne, &obj_a),
            Some(Value::boolean(true))
        );
        assert_eq!(
            eval_binary_without_env(&sym_a, BinaryOp::Eq, const { &Value::null() }),
            Some(Value::boolean(false))
        );
        assert_eq!(
            eval_binary_without_env(&func, BinaryOp::Eq, const { &Value::null() }),
            Some(Value::boolean(false))
        );
        assert_eq!(
            eval_binary_without_env(const { &Value::undefined() }, BinaryOp::Ne, &func),
            Some(Value::boolean(true))
        );
        assert_eq!(
            eval_binary_without_env(&html_dda, BinaryOp::Eq, const { &Value::null() }),
            Some(Value::boolean(true))
        );
        assert_eq!(
            eval_binary_without_env(const { &Value::null() }, BinaryOp::Eq, &html_dda),
            Some(Value::boolean(true))
        );
        assert_eq!(
            eval_binary_without_env(&html_dda, BinaryOp::Ne, const { &Value::undefined() }),
            Some(Value::boolean(false))
        );

        // Same-family object and symbol equality vs mixed symbol/object fallback.
        assert_eq!(
            eval_binary_without_env(&obj_a, BinaryOp::Eq, &obj_a),
            Some(Value::boolean(true))
        );
        assert_eq!(
            eval_binary_without_env(&obj_a, BinaryOp::Eq, &obj_b),
            Some(Value::boolean(false))
        );
        assert_eq!(
            eval_binary_without_env(&sym_a, BinaryOp::Eq, &sym_a),
            Some(Value::boolean(true))
        );
        assert_eq!(
            eval_binary_without_env(&sym_a, BinaryOp::Eq, &sym_b),
            Some(Value::boolean(false))
        );
        // Symbol vs non-symbol Object must fall back so `sym == Object(sym)` invokes ToPrimitive.
        assert_eq!(eval_binary_without_env(&sym_a, BinaryOp::Eq, &obj_a), None);
        assert_eq!(eval_binary_without_env(&obj_a, BinaryOp::Ne, &sym_a), None);
    }

    #[test]
    fn eval_instanceof_without_env_handles_ordinary_and_exotic_bails() {
        let runtime = crate::Runtime::new();
        let realm_handle = runtime.create_realm();
        let realm = realm_handle.raw_realm_for_test();
        let atoms = realm.atoms();

        let ctor = realm_handle
            .eval("function C() {}; C")
            .expect("constructor");
        let inst = realm_handle.eval("new C()").expect("instance");
        let plain = realm_handle.eval("({})").expect("plain object");
        let sub_ctor = realm_handle
            .eval("class Base {}; class Sub extends Base {}; Sub")
            .expect("subclass");
        let base_ctor = realm_handle.eval("Base").expect("base class");
        let sub_inst = realm_handle.eval("new Sub()").expect("sub instance");

        // Ordinary true/false and subclass chain.
        assert_eq!(eval_instanceof_without_env(&inst, &ctor), Some(true));
        assert_eq!(eval_instanceof_without_env(&plain, &ctor), Some(false));
        assert_eq!(
            eval_instanceof_without_env(&sub_inst, &sub_ctor),
            Some(true)
        );
        assert_eq!(
            eval_instanceof_without_env(&sub_inst, &base_ctor),
            Some(true)
        );
        assert_eq!(eval_instanceof_without_env(&plain, &sub_ctor), Some(false));

        // Non-object LHS returns Some(false) even when `.prototype` is missing/accessor.
        let arrow = realm_handle.eval("() => {}").expect("arrow");
        let sym = realm_handle.eval("Symbol('s')").expect("symbol");
        for prim in [
            Value::null(),
            Value::undefined(),
            Value::number(42.0),
            Value::boolean(true),
            Value::string("x".into()),
            sym,
        ] {
            assert_eq!(eval_instanceof_without_env(&prim, &arrow), Some(false));
        }
        // Object LHS against non-constructor arrow must bail (None) so slow path throws TypeError.
        assert_eq!(eval_instanceof_without_env(&plain, &arrow), None);

        // Non-function RHS, bound, generator, async, custom @@hasInstance, non-object prototype must bail (None).
        let bound = realm_handle.eval("C.bind(null)").expect("bound");
        let gen_fn = realm_handle.eval("function* g() {}; g").expect("gen");
        let async_fn = realm_handle
            .eval("async function a() {}; a")
            .expect("async");
        let custom_own = realm_handle
            .eval("function H() {}; Object.defineProperty(H, Symbol.hasInstance, { value: () => false }); H")
            .expect("custom own");
        let custom_inh = realm_handle
            .eval("const hp = { [Symbol.hasInstance]() { return true; } }; function HI() {}; Object.setPrototypeOf(HI, hp); HI")
            .expect("custom inherited");
        let non_obj_proto = realm_handle
            .eval("function NP() {}; NP.prototype = 123; NP")
            .expect("non-obj proto");
        assert_eq!(eval_instanceof_without_env(&plain, &plain), None);
        assert_eq!(eval_instanceof_without_env(&inst, &bound), None);
        assert_eq!(eval_instanceof_without_env(&plain, &gen_fn), None);
        assert_eq!(eval_instanceof_without_env(&plain, &async_fn), None);
        assert_eq!(eval_instanceof_without_env(&plain, &custom_own), None);
        assert_eq!(eval_instanceof_without_env(&plain, &custom_inh), None);
        assert_eq!(eval_instanceof_without_env(&plain, &non_obj_proto), None);

        // Same-realm and cross-realm Array/Date instances resolve accurately via seed prototypes.
        let arr = realm_handle.eval("[1, 2]").expect("array");
        let arr_ctor = realm_handle.eval("Array").expect("Array");
        assert_eq!(eval_instanceof_without_env(&arr, &arr_ctor), Some(true));

        let other_realm = runtime.create_realm();
        let other_arr = other_realm.eval("[1, 2]").expect("other Array inst");
        let other_arr_ctor = other_realm.eval("Array").expect("other Array ctor");
        assert_eq!(
            eval_instanceof_without_env(&other_arr, &arr_ctor),
            Some(false)
        );
        assert_eq!(
            eval_instanceof_without_env(&other_arr, &other_arr_ctor),
            Some(true)
        );
        let other_date = other_realm.eval("new Date()").expect("other Date inst");
        let other_date_ctor = other_realm.eval("Date").expect("other Date ctor");
        let date_ctor = realm_handle.eval("Date").expect("Date ctor");
        assert_eq!(
            eval_instanceof_without_env(&other_date, &date_ctor),
            Some(false)
        );
        assert_eq!(
            eval_instanceof_without_env(&other_date, &other_date_ctor),
            Some(true)
        );

        // Proxy in every position must bail (None).
        let proxy_lhs = realm_handle.eval("new Proxy({}, {})").expect("proxy lhs");
        let proxy_chain_lhs = realm_handle
            .eval("Object.create(new Proxy({}, {}))")
            .expect("proxy chain lhs");
        let proxy_rhs = realm_handle.eval("new Proxy(C, {})").expect("proxy rhs");
        let proxy_chain_rhs = realm_handle
            .eval("function PR() {}; Object.setPrototypeOf(PR, new Proxy({}, {})); PR")
            .expect("proxy chain rhs");
        let proxy_proto_rhs = realm_handle
            .eval("function PP() {}; PP.prototype = new Proxy({}, {}); PP")
            .expect("proxy proto rhs");
        assert_eq!(eval_instanceof_without_env(&proxy_lhs, &ctor), None);
        assert_eq!(eval_instanceof_without_env(&proxy_chain_lhs, &ctor), None);
        assert_eq!(eval_instanceof_without_env(&plain, &proxy_rhs), None);
        assert_eq!(eval_instanceof_without_env(&plain, &proxy_chain_rhs), None);
        assert_eq!(eval_instanceof_without_env(&plain, &proxy_proto_rhs), None);

        // Module namespace exotic in LHS, LHS chain, RHS chain, and `.prototype` must bail (None).
        let ns = crate::ObjectRef::new(std::collections::HashMap::new(), atoms);
        ns.mark_module_namespace_exotic();
        let sub_ns = crate::ObjectRef::with_prototype(
            std::collections::HashMap::new(),
            Some(ns.clone()),
            atoms,
        );
        assert_eq!(
            eval_instanceof_without_env(&Value::object(ns.clone()), &ctor),
            None
        );
        assert_eq!(
            eval_instanceof_without_env(&Value::object(sub_ns), &ctor),
            None
        );
        let ns_rhs = realm_handle.eval("function NSR() {}; NSR").expect("ns rhs");
        ns_rhs
            .as_function()
            .expect("function")
            .set_internal_prototype_slot(Some(crate::Prototype::Object(ns.clone())))
            .expect("set proto");
        assert_eq!(eval_instanceof_without_env(&plain, &ns_rhs), None);
        let ns_proto_rhs = realm_handle
            .eval("function NSP() {}; NSP")
            .expect("ns proto rhs");
        ns_proto_rhs
            .as_function()
            .expect("function")
            .define_property(
                "prototype".to_owned(),
                crate::Property::data(Value::object(ns), true, false, false),
            );
        assert_eq!(eval_instanceof_without_env(&plain, &ns_proto_rhs), None);

        // TypedArray exotic in LHS, LHS chain, RHS chain, and `.prototype` must bail (None).
        let ta_val = realm_handle.eval("new Uint8Array(2)").expect("typed array");
        let ta_obj = ta_val.as_object().expect("typed array object").clone();
        let sub_ta = crate::ObjectRef::with_prototype(
            std::collections::HashMap::new(),
            Some(ta_obj.clone()),
            atoms,
        );
        assert_eq!(eval_instanceof_without_env(&ta_val, &ctor), None);
        assert_eq!(
            eval_instanceof_without_env(&Value::object(sub_ta), &ctor),
            None
        );
        let ta_rhs = realm_handle.eval("function TAR() {}; TAR").expect("ta rhs");
        ta_rhs
            .as_function()
            .expect("function")
            .set_internal_prototype_slot(Some(crate::Prototype::Object(ta_obj.clone())))
            .expect("set proto");
        assert_eq!(eval_instanceof_without_env(&plain, &ta_rhs), None);
        let ta_proto_rhs = realm_handle
            .eval("function TAP() {}; TAP")
            .expect("ta proto rhs");
        ta_proto_rhs
            .as_function()
            .expect("function")
            .define_property(
                "prototype".to_owned(),
                crate::Property::data(Value::object(ta_obj), true, false, false),
            );
        assert_eq!(eval_instanceof_without_env(&plain, &ta_proto_rhs), None);
    }

    #[test]
    fn instanceof_fast_path_preserves_spec_order_proxies_and_custom_has_instance() {
        let out = crate::eval(
            r#"
            (function() {
                "use strict";
                let log = [];

                // 1. Primitive LHS must return false before reading `.prototype` getter.
                const ThrowProto = () => {};
                Object.defineProperty(ThrowProto, "prototype", {
                    get() { log.push("proto-get"); return {}; }
                });
                const primRes = [
                    null instanceof ThrowProto,
                    undefined instanceof ThrowProto,
                    1 instanceof ThrowProto,
                    "a" instanceof ThrowProto,
                    false instanceof ThrowProto,
                    1n instanceof ThrowProto,
                    Symbol() instanceof ThrowProto,
                ];
                if (log.length !== 0) throw new Error("prototype getter ran for primitive");

                // Object LHS must invoke `.prototype` getter.
                const objRes = ({}) instanceof ThrowProto;
                if (objRes !== false || log.join(",") !== "proto-get") {
                    throw new Error("prototype getter did not run for object");
                }

                // 2. Custom Symbol.hasInstance (own, inherited, getter, non-callable, null/undefined).
                function CustomOwn() {}
                Object.defineProperty(CustomOwn, Symbol.hasInstance, {
                    value(v) { log.push("own:" + typeof v); return v === 7; }
                });
                const ownHit = (7 instanceof CustomOwn) && !(8 instanceof CustomOwn);

                const protoWithGetter = {};
                Object.defineProperty(protoWithGetter, Symbol.hasInstance, {
                    get() {
                        log.push("inh-get");
                        return (v) => v === "ok";
                    }
                });
                function CustomInh() {}
                Object.setPrototypeOf(CustomInh, protoWithGetter);
                const inhHit = ("ok" instanceof CustomInh) && !("no" instanceof CustomInh);

                function NullProtoFn() {}
                Object.setPrototypeOf(NullProtoFn, null);
                const npInst = Object.create(NullProtoFn.prototype);
                const npHit = (npInst instanceof NullProtoFn) && !({} instanceof NullProtoFn);

                // 3. Proxy traps on LHS, LHS chain, RHS, RHS chain, and revoked proxies.
                let traps = 0;
                const pLhs = new Proxy({}, {
                    getPrototypeOf(t) { traps += 1; return Object.getPrototypeOf(t); }
                });
                const pChainLhs = Object.create(new Proxy({}, {
                    getPrototypeOf(t) { traps += 10; return Object.getPrototypeOf(t); }
                }));
                function Plain() {}
                const pRhs = new Proxy(Plain, {
                    get(t, k, r) {
                        if (k === Symbol.hasInstance) {
                            traps += 100;
                            return () => false;
                        }
                        return Reflect.get(t, k, r);
                    }
                });
                const pChainRhs = function() {};
                Object.setPrototypeOf(pChainRhs, new Proxy({}, {
                    get(t, k, r) {
                        if (k === Symbol.hasInstance) traps += 1000;
                        return Reflect.get(t, k, r);
                    }
                }));
                const pRes = [
                    pLhs instanceof Plain,
                    pChainLhs instanceof Plain,
                    ({}) instanceof pRhs,
                    ({}) instanceof pChainRhs,
                ];

                const rev = Proxy.revocable({}, {});
                rev.revoke();
                let revErr = 0;
                try { void (rev.proxy instanceof Plain); } catch (e) { if (e instanceof TypeError) revErr += 1; }
                try { void (Object.create(rev.proxy) instanceof Plain); } catch (e) { if (e instanceof TypeError) revErr += 10; }
                const revFn = Proxy.revocable(Plain, {});
                revFn.revoke();
                try { void (({}) instanceof revFn.proxy); } catch (e) { if (e instanceof TypeError) revErr += 100; }

                // 4. Deep prototype chain (> 64 links) still returns exact true/false.
                function Deep() {}
                let deepObj = Object.create(Deep.prototype);
                for (let i = 0; i < 80; i++) deepObj = Object.create(deepObj);
                const deepHit = deepObj instanceof Deep;

                return [
                    primRes.every(x => x === false),
                    ownHit,
                    inhHit,
                    npHit,
                    pRes.every(x => x === false),
                    traps,
                    revErr,
                    deepHit,
                    log.join("|"),
                ].join(":");
            })();
            "#,
        )
        .expect("instanceof spec test");
        assert_eq!(
            out,
            Value::string(
                "true:true:true:true:true:1111:111:true:proto-get|own:number|own:number|inh-get|inh-get"
                    .into()
            )
        );
    }

    #[test]
    fn eval_binary_without_env_primitive_relational_preserves_symbol_string_and_object_semantics() {
        use super::eval_binary_without_env;
        use qjs_ast::BinaryOp::{Ge, Gt, Le, Lt};

        let ops = [Lt, Le, Gt, Ge];
        let undef = Value::undefined();
        let non_object_prims = [
            Value::undefined(),
            Value::null(),
            Value::boolean(false),
            Value::boolean(true),
            Value::number(0.0),
            Value::number(f64::NAN),
            Value::string_from_utf8("1"),
            Value::bigint(num_bigint::BigInt::from(1)),
        ];
        for prim in &non_object_prims {
            for op in ops {
                assert_eq!(
                    eval_binary_without_env(&undef, op, prim),
                    Some(Value::boolean(false))
                );
                assert_eq!(
                    eval_binary_without_env(prim, op, &undef),
                    Some(Value::boolean(false))
                );
            }
        }

        // Number / Boolean / Null direct f64 relational comparison
        assert_eq!(
            eval_binary_without_env(&Value::null(), Lt, &Value::number(1.0)),
            Some(Value::boolean(true))
        );
        assert_eq!(
            eval_binary_without_env(&Value::null(), Le, &Value::number(0.0)),
            Some(Value::boolean(true))
        );
        assert_eq!(
            eval_binary_without_env(&Value::null(), Ge, &Value::number(-0.0)),
            Some(Value::boolean(true))
        );
        assert_eq!(
            eval_binary_without_env(&Value::boolean(true), Gt, &Value::boolean(false)),
            Some(Value::boolean(true))
        );
        assert_eq!(
            eval_binary_without_env(&Value::boolean(true), Ge, &Value::number(1.0)),
            Some(Value::boolean(true))
        );
        assert_eq!(
            eval_binary_without_env(&Value::number(f64::NAN), Le, &Value::null()),
            Some(Value::boolean(false))
        );
        assert_eq!(
            eval_binary_without_env(&Value::boolean(false), Gt, &Value::number(f64::NAN)),
            Some(Value::boolean(false))
        );

        // Both-operands-are-strings path stays intact
        assert_eq!(
            eval_binary_without_env(
                &Value::string_from_utf8("a"),
                Lt,
                &Value::string_from_utf8("b")
            ),
            Some(Value::boolean(true))
        );
        assert_eq!(
            eval_binary_without_env(
                &Value::string_from_utf8("10"),
                Lt,
                &Value::string_from_utf8("2")
            ),
            Some(Value::boolean(true))
        );
        assert_eq!(
            eval_binary_without_env(
                &Value::string_from_utf8("ab"),
                Ge,
                &Value::string_from_utf8("ab")
            ),
            Some(Value::boolean(true))
        );

        // Symbol primitives (represented as Object) and ordinary Objects MUST return None
        // so `ToNumber(Symbol)` TypeError and `ToPrimitive` run via `eval_relational`.
        let sym = crate::eval("Symbol('rel')").expect("symbol");
        let obj = crate::eval("({ valueOf() { return 1; } })").expect("object");
        for other in [
            &undef,
            &Value::number(1.0),
            &Value::null(),
            &Value::boolean(true),
            &Value::string_from_utf8("1"),
        ] {
            for op in ops {
                assert_eq!(eval_binary_without_env(&sym, op, other), None);
                assert_eq!(eval_binary_without_env(other, op, &sym), None);
                assert_eq!(eval_binary_without_env(&obj, op, other), None);
                assert_eq!(eval_binary_without_env(other, op, &obj), None);
            }
        }

        // End-to-end JS verification including TypeError on Symbol and ToPrimitive ordering with undefined.
        let out = crate::eval(
            r#"
            const results = [];
            results.push(1 < undefined, 1 <= undefined, 1 > undefined, 1 >= undefined);
            results.push(undefined < 1, undefined <= 1, undefined > 1, undefined >= 1);
            results.push(undefined < "1", "1" <= undefined, undefined < 1n, 1n >= undefined);
            results.push(null < 1, null <= 0, null >= 0, null > 0);
            results.push(true > false, true >= 1, false <= -0, NaN <= null, NaN >= true);
            results.push("a" < "b", "b" <= "b", "10" < "2", "z" > "a");

            let symThrows = 0;
            const s = Symbol("s");
            for (const fn of [
                () => s < undefined,
                () => undefined < s,
                () => s <= 0,
                () => 0 >= s,
                () => s > null,
                () => true < s,
                () => s < s,
            ]) {
                try { fn(); } catch (e) { if (e instanceof TypeError) symThrows++; }
            }

            let log = [];
            const probe = { valueOf() { log.push("v"); return 5; } };
            const p1 = undefined < probe;
            const p2 = probe < undefined;

            `${results.map(Number).join("")}|${symThrows}|${p1}:${p2}:${log.join("")}`;
            "#,
        )
        .expect("eval relational");
        assert_eq!(
            out,
            Value::string_from_utf8("0000000000001110111001111|7|false:false:vv")
        );
    }

    #[test]
    fn eval_binary_without_env_primitive_numeric_and_bitwise_preserves_symbol_bigint_object() {
        use BinaryOp::*;
        assert_eq!(
            eval_binary_without_env(&Value::boolean(true), BitwiseOr, &Value::number(0.0)),
            Some(Value::number(1.0))
        );
        assert_eq!(
            eval_binary_without_env(&Value::null(), Add, &Value::boolean(true)),
            Some(Value::number(1.0))
        );
        assert_eq!(
            eval_binary_without_env(&Value::undefined(), BitwiseOr, &Value::number(0.0)),
            Some(Value::number(0.0))
        );
        assert_eq!(
            eval_binary_without_env(&Value::boolean(false), Shl, &Value::number(1.0)),
            Some(Value::number(0.0))
        );
        let add_undef = eval_binary_without_env(&Value::undefined(), Add, &Value::number(1.0))
            .expect("undefined + 1 is NaN");
        assert!(add_undef.as_number().is_some_and(f64::is_nan));

        let sym = crate::eval("Symbol('num')").expect("symbol");
        let obj = crate::eval("({ valueOf() { return 2; } })").expect("object");
        let bi = crate::eval("1n").expect("bigint");
        let s = Value::string_from_utf8("2");
        for blocked in [&sym, &obj, &bi, &s] {
            for op in [Add, Sub, Mul, BitwiseOr, Shl] {
                assert_eq!(
                    eval_binary_without_env(blocked, op, &Value::number(1.0)),
                    None
                );
                assert_eq!(
                    eval_binary_without_env(&Value::number(1.0), op, blocked),
                    None
                );
            }
        }
    }
}
