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

/// Number::exponentiate (the `**` operator and `Math.pow`). A NaN exponent, or
/// a base whose magnitude is exactly 1 raised to an infinite exponent, both
/// yield NaN; every other case follows IEEE 754 `pow`. The two NaN cases differ
/// from Rust's `f64::powf`, which returns 1 for `1.powf(±∞)` and `1.powf(NaN)`.
pub(crate) fn number_exponentiate(base: f64, exponent: f64) -> f64 {
    if exponent.is_nan() {
        return f64::NAN;
    }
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
/// and needs no environment: strict equality always, loose equality between
/// same-kind primitives/objects or `null`/`undefined`, string relational
/// comparisons, pure primitive string concatenation, and callback-free
/// `instanceof` against ordinary functions with default `Symbol.hasInstance`.
/// `None` sends the caller down `eval_binary`.
#[inline(never)]
pub(crate) fn eval_binary_without_env(left: &Value, op: BinaryOp, right: &Value) -> Option<Value> {
    if op == BinaryOp::Add && (left.is_string() || right.is_string()) {
        return crate::bytecode::concat_primitives(left.clone(), right.clone()).ok();
    }
    if op == BinaryOp::Instanceof {
        return eval_instanceof_without_env(left, right).map(Value::boolean);
    }
    if let (
        BinaryOp::Lt | BinaryOp::Le | BinaryOp::Gt | BinaryOp::Ge,
        crate::ValueView::String(left),
        crate::ValueView::String(right),
    ) = (op, left.view(), right.view())
    {
        // Two strings compare by code units; no conversion can run.
        let ordering = left.cmp(right);
        return Some(Value::boolean(match op {
            BinaryOp::Lt => ordering.is_lt(),
            BinaryOp::Le => ordering.is_le(),
            BinaryOp::Gt => ordering.is_gt(),
            _ => ordering.is_ge(),
        }));
    }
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
            // Handle `Value::Function` directly using read-only `is_html_dda`
            // so Annex B `IsHTMLDDA == null/undefined` stays exact without
            // bouncing ordinary `fn == null` checks through `abstract_eq`.
            (
                crate::ValueView::Function(_),
                crate::ValueView::Null | crate::ValueView::Undefined,
            ) => crate::html_dda::is_html_dda(left),
            (
                crate::ValueView::Null | crate::ValueView::Undefined,
                crate::ValueView::Function(_),
            ) => crate::html_dda::is_html_dda(right),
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

fn eval_instanceof(
    left: Value,
    right: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    if matches!(
        (right).view(),
        crate::ValueView::Function(function) if function.native.is_some_and(error::is_native_error)
    ) {
        return ordinary_has_instance(left, right, env).map(Value::boolean);
    }

    if let Some(symbol) = symbol::has_instance_symbol(env) {
        // An ordinary function with no own @@hasInstance whose [[Prototype]]
        // is %Function.prototype% inherits that object's method, which is
        // non-writable and non-configurable: OrdinaryHasInstance.
        if let crate::ValueView::Function(function) = (right).view()
            && function.bound.is_none()
            && !function.is_generator
            && !function.is_async
            && function.internal_prototype_slot().is_none()
            && function.own_symbol_property(&symbol).is_none()
        {
            return ordinary_has_instance(left, right, env).map(Value::boolean);
        }
        let method = crate::property_value_key(right.clone(), &PropertyKey::Symbol(symbol), env)?;
        // `Function.prototype[Symbol.hasInstance]` is OrdinaryHasInstance, so
        // invoking it observably does nothing the direct call does not. Skipping
        // the call keeps the whole operation off the native-call path.
        if matches!(
            (method).view(),
            crate::ValueView::Function(function)
                if function.native == Some(crate::function::NativeFunction::FunctionPrototypeHasInstance)
        ) {
            return ordinary_has_instance(left, right, env).map(Value::boolean);
        }
        if !matches!(
            method.view(),
            crate::ValueView::Undefined | crate::ValueView::Null
        ) {
            let crate::ValueView::Function(_) = method.view() else {
                return Err(RuntimeError {
                    thrown: None,
                    message: "TypeError: Symbol.hasInstance method is not callable".to_owned(),
                });
            };
            let result = call_function(method, right, vec![left], env, false)?;
            return Ok(Value::boolean(is_truthy(&result)));
        }
    }

    ordinary_has_instance(left, right, env).map(Value::boolean)
}

pub(crate) fn ordinary_has_instance(
    left: Value,
    right: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<bool, RuntimeError> {
    let crate::ValueOwned::Function(constructor) = right.into_owned() else {
        return Err(RuntimeError {
            thrown: None,
            message: "right-hand side of instanceof is not callable".to_owned(),
        });
    };
    if let Some(bound) = &constructor.bound {
        return ordinary_has_instance(left, bound.target.clone(), env);
    }
    // OrdinaryHasInstance step 3: a non-object operand is never an instance
    // (checked before reading the constructor's `prototype`).
    if !instanceof_prototype_is_object(&left) {
        return Ok(false);
    }
    let prototype = property_value(Value::function(constructor), "prototype", env)?;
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
    loop {
        match (value_get_prototype_of(current, env)?).into_owned() {
            crate::ValueOwned::Null => return Ok(false),
            proto => {
                let proto = proto.into_value();
                if proto.same_value(&prototype) {
                    return Ok(true);
                }
                current = proto;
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

fn eval_instanceof_without_env(left: &Value, right: &Value) -> Option<bool> {
    let crate::ValueView::Function(function) = right.view() else {
        return None;
    };
    if function.bound.is_some()
        || function.is_generator
        || function.is_async
        || function.internal_prototype_slot().is_some()
    {
        return None;
    }
    let realm = function.realm()?;
    let symbol = crate::symbol::has_instance_symbol_in_realm(realm)?;
    if function.own_symbol_property(&symbol).is_some() {
        return None;
    }
    // OrdinaryHasInstance step 3: a non-object operand is never an instance
    // (checked before reading `right.prototype`).
    if !instanceof_prototype_is_object(left) {
        return Some(false);
    }
    // OrdinaryHasInstance steps 4–6 for ordinary objects whose `right.prototype`
    // is an own data property holding an ordinary object and whose prototype
    // chain contains only ordinary objects (no Proxy/accessor can run).
    let prop = function.own_property("prototype")?;
    if prop.is_accessor() {
        return None;
    }
    let crate::ValueView::Object(target_proto) = prop.value.view() else {
        return None;
    };
    if crate::symbol::is_symbol_primitive(target_proto) {
        return None;
    }
    let mut proto = match left.view() {
        crate::ValueView::Object(object) => object.prototype_slot(),
        crate::ValueView::Map(map) => map.object().prototype_slot(),
        crate::ValueView::Set(set) => set.object().prototype_slot(),
        _ => return None,
    };
    while let Some(current) = proto {
        match current {
            crate::Prototype::Object(obj) => {
                if obj.ptr_eq(target_proto) {
                    return Some(true);
                }
                proto = obj.prototype_slot();
            }
            _ => return None,
        }
    }
    Some(false)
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
}
