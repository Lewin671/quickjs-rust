use qjs_ast::{BinaryOp, UnaryOp};

use crate::{
    PreferredType, RuntimeError, Value, is_truthy, symbol, to_int32_number, to_js_string_with_env,
    to_number_with_env, to_primitive_with_env, to_primitive_with_hint, to_uint32_number,
};

mod bigint;
mod comparison;
mod instanceof;
#[cfg(test)]
mod tests;

use bigint::eval_bigint_binary;
use comparison::{abstract_eq, eval_relational, strict_eq};
use instanceof::{eval_in, eval_instanceof};

pub(crate) use instanceof::{eval_instanceof_without_env, ordinary_has_instance};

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
