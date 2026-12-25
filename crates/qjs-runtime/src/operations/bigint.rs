use std::cmp::Ordering;

use num_bigint::{BigInt, Sign};
use num_traits::{ToPrimitive, Zero};
use qjs_ast::BinaryOp;

use crate::{RuntimeError, Value, to_number_with_env};

pub(super) fn eval_bigint_binary(
    left: Value,
    op: BinaryOp,
    right: Value,
) -> Result<Value, RuntimeError> {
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
                return Err(RuntimeError::range_error("BigInt exponent is too large"));
            };
            if right < BigInt::zero() {
                return Err(RuntimeError::range_error(
                    "BigInt exponent must be positive",
                ));
            }
            left.pow(exponent)
        }
        BinaryOp::BitwiseAnd => left & right,
        BinaryOp::BitwiseXor => left ^ right,
        BinaryOp::BitwiseOr => left | right,
        BinaryOp::Shl => bigint_left_shift(left, right)?,
        BinaryOp::Shr => bigint_signed_right_shift(left, right)?,
        BinaryOp::UShr => {
            return Err(RuntimeError::type_error(
                "BigInts have no unsigned right shift",
            ));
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
        return Err(RuntimeError::range_error("BigInt shift count is too large"));
    };
    Ok((negative, amount))
}

pub(super) fn eval_bigint_mixed_relational(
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

pub(super) fn number_bigint_eq(number: f64, bigint: &BigInt) -> bool {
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
    RuntimeError::type_error("cannot mix BigInt and other types")
}

fn bigint_division_by_zero_error() -> RuntimeError {
    RuntimeError::range_error("BigInt division by zero")
}
