use qjs_ast::{BinaryOp, UnaryOp};

use crate::Value;

pub(in crate::bytecode) fn fast_number_binary(
    left: &Value,
    op: BinaryOp,
    right: &Value,
) -> Option<Value> {
    let (Some(left), Some(right)) = (left.as_number(), right.as_number()) else {
        return None;
    };
    fast_number_binary_numbers(left, op, right)
}

#[inline(never)]
fn fast_number_rem_f64(left: f64, right: f64) -> f64 {
    let li = left as i32;
    let ri = right as i32;
    if li >= 0 && (li as f64).to_bits() == left.to_bits() && ri != 0 && (ri as f64) == right {
        let u = li as u32;
        let d = ri.unsigned_abs();
        if d.is_power_of_two() {
            f64::from(u & (d - 1))
        } else if d == 3 {
            f64::from(u % 3)
        } else {
            f64::from(u % d)
        }
    } else {
        number_remainder_cold(left, right)
    }
}

#[cold]
#[inline(never)]
fn number_remainder_cold(left: f64, right: f64) -> f64 {
    crate::operations::number_remainder(left, right)
}

#[cold]
#[inline(never)]
fn fast_number_pow_f64(left: f64, right: f64) -> f64 {
    crate::operations::number_exponentiate(left, right)
}

/// Evaluates a binary operation on two ECMAScript `Number`s and writes the
/// result directly into `dst` via typed `store_number_slot` / `store_bool_slot`
/// helpers. Keeping numeric and boolean writes separate prevents LLVM from
/// merging `Value::Number(f64)` and `Value::Boolean(bool)` into an overlapping
/// 15-byte unaligned store (`movq +8` + `movq +1`), and giving each bitwise op
/// its own arm avoids a second nested indirect jump table.
/// Evaluates a numeric binary op directly from its raw 5-bit `RegInst::flags`
/// encoding (matching `reg_code::encode_binary_op`), avoiding redundant enum
/// clamping (`decode_binary_op`) on the hot dispatch path.
#[inline(always)]
fn eval_number_binary_code_with(
    dst: &mut Value,
    left: f64,
    op_code: u8,
    right: f64,
    store_num: impl FnOnce(&mut Value, f64),
) -> bool {
    let num = match op_code {
        0 => left + right,
        1 => left - right,
        2 => left * right,
        3 => left / right,
        4 => fast_number_rem_f64(left, right),
        5 => fast_number_pow_f64(left, right),
        6 | 7 | 8 | 13 | 14 | 15 => {
            let l = crate::bytecode::vm::unchecked::to_int32_fast(left);
            let r = crate::bytecode::vm::unchecked::to_int32_fast(right);
            if op_code >= 13 {
                if op_code == 13 {
                    f64::from(l & r)
                } else if op_code == 14 {
                    f64::from(l ^ r)
                } else {
                    f64::from(l | r)
                }
            } else {
                let shift = (r as u32) & 0x1f;
                if op_code == 6 {
                    f64::from(l << shift)
                } else if op_code == 7 {
                    f64::from(l >> shift)
                } else {
                    f64::from((l as u32) >> shift)
                }
            }
        }
        9 | 10 => {
            crate::bytecode::frame_bank::store_bool_slot(dst, left == right);
            return true;
        }
        11 | 12 => {
            crate::bytecode::frame_bank::store_bool_slot(dst, left != right);
            return true;
        }
        16 => {
            crate::bytecode::frame_bank::store_bool_slot(dst, left < right);
            return true;
        }
        17 => {
            crate::bytecode::frame_bank::store_bool_slot(dst, left <= right);
            return true;
        }
        18 => {
            crate::bytecode::frame_bank::store_bool_slot(dst, left > right);
            return true;
        }
        19 => {
            crate::bytecode::frame_bank::store_bool_slot(dst, left >= right);
            return true;
        }
        _ => return false,
    };
    store_num(dst, num);
    true
}

#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
pub(in crate::bytecode) fn eval_number_binary_code_into(
    dst: &mut Value,
    left: f64,
    op_code: u8,
    right: f64,
) -> bool {
    eval_number_binary_code_with(
        dst,
        left,
        op_code,
        right,
        crate::bytecode::frame_bank::store_number_slot,
    )
}

#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
pub(in crate::bytecode) fn eval_number_binary_code_into_pinned(
    dst: &mut Value,
    left: f64,
    op_code: u8,
    right: f64,
    num_off: crate::value::DoubleOffset,
) -> bool {
    eval_number_binary_code_with(dst, left, op_code, right, |slot, num| {
        crate::bytecode::frame_bank::store_number_slot_pinned(slot, num, num_off);
    })
}

#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
fn eval_number_binary_into(dst: &mut Value, left: f64, op: BinaryOp, right: f64) -> bool {
    eval_number_binary_code_into(
        dst,
        left,
        crate::bytecode::reg_code::encode_binary_op(op),
        right,
    )
}

/// Evaluates a binary operation whose operands are already known to be
/// ECMAScript Numbers. Used by non-hot slow-path helpers.
pub(crate) fn fast_number_binary_numbers(left: f64, op: BinaryOp, right: f64) -> Option<Value> {
    let mut out = Value::undefined();
    if eval_number_binary_into(&mut out, left, op, right) {
        Some(out)
    } else {
        None
    }
}

#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
pub(in crate::bytecode) fn eval_number_unary_into<'s>(
    regs: &mut crate::bytecode::vm::unchecked::RegWindow<'s, '_>,
    dst: crate::bytecode::vm::unchecked::Reg<'s>,
    src: crate::bytecode::vm::unchecked::Reg<'s>,
    op: UnaryOp,
    src_is_local: bool,
    num_off: crate::value::DoubleOffset,
) -> bool {
    match op {
        UnaryOp::Not => {
            let result = !crate::is_truthy(regs.get(src));
            if !src_is_local && dst != src {
                crate::bytecode::frame_bank::clear_slot_cold(regs.get_mut(src));
            }
            crate::bytecode::frame_bank::store_bool_slot(regs.get_mut(dst), result);
            return true;
        }
        UnaryOp::Void => {
            if !src_is_local && dst != src {
                crate::bytecode::frame_bank::clear_slot_cold(regs.get_mut(src));
            }
            crate::bytecode::frame_bank::clear_slot(regs.get_mut(dst));
            return true;
        }
        _ => {}
    }
    let Some(number) = regs.get(src).as_number_pinned(num_off) else {
        return false;
    };
    let result = match op {
        UnaryOp::Plus => number,
        UnaryOp::Minus => -number,
        UnaryOp::BitwiseNot => f64::from(!crate::bytecode::vm::unchecked::to_int32_fast(number)),
        _ => return false,
    };
    crate::bytecode::frame_bank::store_number_slot_pinned(regs.get_mut(dst), result, num_off);
    true
}

#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
pub(in crate::bytecode) fn fast_number_unary(op: UnaryOp, argument: &Value) -> Option<Value> {
    match op {
        UnaryOp::Not => return Some(Value::boolean(!crate::is_truthy(argument))),
        UnaryOp::Void => return Some(Value::undefined()),
        _ => {}
    }
    let number = argument.as_number()?;
    let value = match op {
        UnaryOp::Plus => Value::number(number),
        UnaryOp::Minus => Value::number(-number),
        UnaryOp::BitwiseNot => Value::number(f64::from(
            !crate::bytecode::vm::unchecked::to_int32_fast(number),
        )),
        _ => return None,
    };
    Some(value)
}

/// Returns the value as an array index when it is a non-negative integer that
/// fits the array-index range (`< 2^32 - 1`). Used to take the dense-store fast
/// path for `array[i] = x` without round-tripping the index through a string.
#[inline(always)]
pub(in crate::bytecode) fn array_index_from_number(number: f64) -> Option<usize> {
    let idx = number as i64;
    if (idx as f64) == number && (idx as u64) < (u32::MAX as u64) {
        Some(idx as usize)
    } else {
        None
    }
}
