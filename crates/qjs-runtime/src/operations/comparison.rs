use std::cmp::Ordering;

use qjs_ast::BinaryOp;

use crate::{RuntimeError, Value, symbol, to_number_with_env, to_primitive_with_env};

use super::bigint::{eval_bigint_mixed_relational, number_bigint_eq};

pub(super) fn eval_relational(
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

pub(super) fn strict_eq(left: &Value, right: &Value) -> bool {
    left == right
}

pub(super) fn abstract_eq(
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
        (_, _)
            if crate::conversion::is_object_like(left)
                && is_abstract_eq_primitive_for_object(right) =>
        {
            let primitive = to_primitive_with_env(left.clone(), env)?;
            abstract_eq(&primitive, right, env)
        }
        (_, _)
            if is_abstract_eq_primitive_for_object(left)
                && crate::conversion::is_object_like(right) =>
        {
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

fn is_symbol_primitive_value(value: &Value) -> bool {
    matches!(value.view(), crate::ValueView::Object(object) if symbol::is_symbol_primitive(object))
}
