//! Callback-free primitive and non-number value comparison helpers for
//! `Vm::dispatch` fast paths.
//!
//! Invariant: every helper here returns `None` rather than invoking user JS
//! (`ToPrimitive`, `valueOf`, `toString`, `IsHTMLDDA`, or Proxy traps), so
//! callers in `run_frame_dispatch::<false>` may invoke them without breaking
//! segment closure or `BindingBoundary` ordering.

use crate::Value;
use crate::bytecode::reg_code::decode_binary_op;

#[inline(never)]
pub(super) fn eval_non_number_compare_values(
    left: &Value,
    right: &Value,
    op: qjs_ast::BinaryOp,
) -> Option<bool> {
    match (crate::operations::eval_binary_without_env(left, op, right)?).into_owned() {
        crate::ValueOwned::Boolean(cond) => Some(cond),
        _ => None,
    }
}

#[inline(always)]
pub(super) fn eval_non_number_compare_inline(
    left: &Value,
    right: &Value,
    op_code: u8,
) -> Option<bool> {
    match op_code {
        // StrictEq (10) / StrictNe (12)
        10 | 12 => {
            let eq = left.strict_eq(right);
            Some(if op_code == 10 { eq } else { !eq })
        }
        // Eq (9) / Ne (11)
        9 | 11 => {
            let eq = match (left.view(), right.view()) {
                // Symbols are Value::Object internally; symbol == Object(sym) must run ToPrimitive.
                (crate::ValueView::Object(l), crate::ValueView::Object(r))
                    if crate::symbol::is_symbol_primitive(l)
                        == crate::symbol::is_symbol_primitive(r) =>
                {
                    l.ptr_eq(r)
                }
                (crate::ValueView::Array(l), crate::ValueView::Array(r)) => l.ptr_eq(r),
                (crate::ValueView::Function(l), crate::ValueView::Function(r)) => l.ptr_eq(r),
                (
                    crate::ValueView::Null | crate::ValueView::Undefined,
                    crate::ValueView::Null | crate::ValueView::Undefined,
                ) => true,
                (crate::ValueView::Boolean(l), crate::ValueView::Boolean(r)) => l == r,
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
                _ => return eval_non_number_compare_values(left, right, decode_binary_op(op_code)),
            };
            Some(if op_code == 9 { eq } else { !eq })
        }
        _ => eval_non_number_compare_values(left, right, decode_binary_op(op_code)),
    }
}

/// Compact inline fast path for non-number equality checks that cannot call
/// user code: `null`/`undefined` loose & strict equality (strictly excluding
/// `Value::Function` so Annex B `IsHTMLDDA` routes to `abstract_eq`), `Boolean`
/// equality, and cross-variant `===`/`!==`. Same-variant `String`, `BigInt`,
/// and object comparisons delegate to `eval_non_number_compare_values`.
#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
pub(super) fn eval_primitive_compare_fast(
    left: &Value,
    right: &Value,
    op: qjs_ast::BinaryOp,
) -> Option<bool> {
    match op {
        qjs_ast::BinaryOp::StrictEq | qjs_ast::BinaryOp::StrictNe => {
            let eq = left.strict_eq(right);
            Some(if op == qjs_ast::BinaryOp::StrictEq {
                eq
            } else {
                !eq
            })
        }
        qjs_ast::BinaryOp::Eq | qjs_ast::BinaryOp::Ne => {
            let eq = match (left.view(), right.view()) {
                (
                    crate::ValueView::Null | crate::ValueView::Undefined,
                    crate::ValueView::Null | crate::ValueView::Undefined,
                ) => true,
                (crate::ValueView::Boolean(l), crate::ValueView::Boolean(r)) => l == r,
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
            };
            Some(if op == qjs_ast::BinaryOp::Eq { eq } else { !eq })
        }
        _ => None,
    }
}

#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
pub(super) fn eval_number_compare_code(l: f64, r: f64, op_code: u8) -> Option<bool> {
    Some(match op_code {
        16 => l < r,
        17 => l <= r,
        18 => l > r,
        19 => l >= r,
        9 | 10 => l == r,
        11 | 12 => l != r,
        _ => return None,
    })
}

#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
pub(super) fn eval_number_compare(l: f64, r: f64, op: qjs_ast::BinaryOp) -> Option<bool> {
    eval_number_compare_code(l, r, crate::bytecode::reg_code::encode_binary_op(op))
}
