//! Zero-copy in-place native call fast paths for `Vm::dispatch`.
//!
//! Pure and dense callback-free native builtins borrow `this` and the caller's
//! contiguous argument register slice directly in place, avoiding stack buffer
//! copies, `Vec<Value>` allocations, `Context` setup, and frame-exit overhead.

use crate::function::Realm;
use crate::{JsString, NativeFunction, Value};

use super::frame_bank::store_slot;
use super::vm::{Vm, VmFrame};

impl<'a, F: VmFrame<'a>> Vm<'a, '_, F> {
    #[inline]
    pub(super) fn try_fast_native_slice_call(
        &mut self,
        dst: u16,
        this_reg: Option<u16>,
        callee_reg: u16,
        arg_start: u16,
        argc: usize,
    ) -> bool {
        let result = {
            let frame = &mut *self.current;
            let start = arg_start as usize;
            let (head, tail) = frame.regs.split_at_mut(start);
            let Some(args) = tail.get_mut(..argc) else {
                return false;
            };
            let Value::Function(func) = &head[callee_reg as usize] else {
                return false;
            };
            if func.bound.is_some() || func.is_class_constructor || func.native_entry.is_none() {
                return false;
            }
            let Some(native) = func.native else {
                return false;
            };
            let this_val: &Value = match this_reg {
                Some(r) => &head[r as usize],
                None => &Value::Undefined,
            };
            let realm = frame.env.realm();
            let Some(result) = eval_fast_native_in_place(native, realm, this_val, args) else {
                return false;
            };
            if let Some(r) = this_reg {
                store_slot(&mut head[r as usize], Value::Undefined);
            }
            store_slot(&mut head[callee_reg as usize], Value::Undefined);
            for slot in args {
                store_slot(slot, Value::Undefined);
            }
            result
        };
        crate::diagnostics::count!(native_calls);
        self.current.write_reg(dst, result);
        true
    }
}

#[inline(always)]
fn num_or_undef(value: Option<&Value>) -> Option<f64> {
    match value {
        Some(Value::Number(number)) => Some(*number),
        None | Some(Value::Undefined) => Some(f64::NAN),
        _ => None,
    }
}

fn eval_fast_native_in_place(
    native: NativeFunction,
    realm: &Realm,
    this_val: &Value,
    args: &mut [Value],
) -> Option<Value> {
    match native {
        NativeFunction::MathAbs
        | NativeFunction::MathSqrt
        | NativeFunction::MathFloor
        | NativeFunction::MathCeil
        | NativeFunction::MathTrunc
        | NativeFunction::MathRound
        | NativeFunction::MathSin
        | NativeFunction::MathCos
        | NativeFunction::MathTan
        | NativeFunction::MathExp
        | NativeFunction::MathLog
        | NativeFunction::MathAcos
        | NativeFunction::MathAcosh
        | NativeFunction::MathAsin
        | NativeFunction::MathAsinh
        | NativeFunction::MathAtan
        | NativeFunction::MathAtanh
        | NativeFunction::MathCbrt
        | NativeFunction::MathCosh
        | NativeFunction::MathExpm1
        | NativeFunction::MathLog1p
        | NativeFunction::MathLog10
        | NativeFunction::MathLog2
        | NativeFunction::MathSinh
        | NativeFunction::MathTanh
        | NativeFunction::MathSign
        | NativeFunction::MathFround => {
            let x = num_or_undef(args.first())?;
            Some(Value::Number(super::vm_call::math_unary(native, x)?))
        }
        NativeFunction::MathPow => {
            let base = num_or_undef(args.first())?;
            let exp = num_or_undef(args.get(1))?;
            Some(Value::Number(crate::operations::number_exponentiate(
                base, exp,
            )))
        }
        NativeFunction::MathAtan2 => {
            let y = num_or_undef(args.first())?;
            let x = num_or_undef(args.get(1))?;
            Some(Value::Number(y.atan2(x)))
        }
        NativeFunction::MathImul => {
            let left = num_or_undef(args.first())?;
            let right = num_or_undef(args.get(1))?;
            let product =
                crate::to_uint32_number(left).wrapping_mul(crate::to_uint32_number(right));
            Some(Value::Number(f64::from(product as i32)))
        }
        NativeFunction::MathClz32 => {
            let x = num_or_undef(args.first())?;
            Some(Value::Number(f64::from(
                crate::to_uint32_number(x).leading_zeros(),
            )))
        }
        NativeFunction::MathMin => {
            if !args.iter().all(|v| matches!(v, Value::Number(_))) {
                return None;
            }
            let mut minimum = f64::INFINITY;
            for arg in args.iter() {
                let Value::Number(number) = arg else {
                    unreachable!("verified Number slice");
                };
                let number = *number;
                if number.is_nan() {
                    return Some(Value::Number(f64::NAN));
                }
                if number < minimum
                    || (number == 0.0 && minimum == 0.0 && number.is_sign_negative())
                {
                    minimum = number;
                }
            }
            Some(Value::Number(minimum))
        }
        NativeFunction::MathMax => {
            if !args.iter().all(|v| matches!(v, Value::Number(_))) {
                return None;
            }
            let mut maximum = f64::NEG_INFINITY;
            for arg in args.iter() {
                let Value::Number(number) = arg else {
                    unreachable!("verified Number slice");
                };
                let number = *number;
                if number.is_nan() {
                    return Some(Value::Number(f64::NAN));
                }
                if number > maximum
                    || (number == 0.0 && maximum == 0.0 && number.is_sign_positive())
                {
                    maximum = number;
                }
            }
            Some(Value::Number(maximum))
        }
        NativeFunction::MathRandom => crate::math::native_math_random().ok(),
        NativeFunction::StringFromCharCode => {
            if let [Value::Number(number)] = &*args {
                let code_unit = crate::to_uint32_number(*number) as u16;
                return Some(Value::String(JsString::from_code_unit(code_unit)));
            }
            super::vm_call::fast_string_from_char_code_primitives(args)?
                .ok()
                .map(Value::String)
        }
        NativeFunction::ParseInt => {
            let radix = match args.get(1) {
                None | Some(Value::Undefined) => 0,
                Some(Value::Number(number)) => crate::to_int32_number(*number),
                _ => return None,
            };
            match args.first() {
                Some(Value::String(source)) => {
                    let prefix = source.units().trim_start_ecmascript().ascii_prefix_cow();
                    Some(Value::Number(crate::number::parse_int_string(
                        &prefix, radix,
                    )))
                }
                None | Some(Value::Undefined) => Some(Value::Number(
                    crate::number::parse_int_string("undefined", radix),
                )),
                _ => None,
            }
        }
        NativeFunction::ParseFloat => match args.first() {
            Some(Value::String(source)) => {
                let prefix = source.units().trim_start_ecmascript().ascii_prefix_cow();
                Some(Value::Number(crate::number::parse_float_string(&prefix)))
            }
            None | Some(Value::Undefined) => Some(Value::Number(
                crate::number::parse_float_string("undefined"),
            )),
            _ => None,
        },
        NativeFunction::DecodeUri
        | NativeFunction::DecodeUriComponent
        | NativeFunction::EncodeUri
        | NativeFunction::EncodeUriComponent => {
            let undef;
            let source = match args.first() {
                Some(Value::String(source)) => source,
                None | Some(Value::Undefined) => {
                    undef = JsString::from("undefined");
                    &undef
                }
                _ => return None,
            };
            let res = match native {
                NativeFunction::DecodeUri => crate::global::decode_uri_string(source),
                NativeFunction::DecodeUriComponent => {
                    crate::global::decode_uri_component_string(source)
                }
                NativeFunction::EncodeUri => crate::global::encode_uri_string(source),
                NativeFunction::EncodeUriComponent => {
                    crate::global::encode_uri_component_string(source)
                }
                _ => unreachable!("URI native matched above"),
            };
            res.ok().map(Value::String)
        }
        NativeFunction::StringPrototypeCharAt => {
            let Value::String(text) = this_val else {
                return None;
            };
            let position = match args.first() {
                None | Some(Value::Undefined) => 0.0,
                Some(Value::Number(number)) if number.is_nan() => 0.0,
                Some(Value::Number(number)) => number.trunc(),
                _ => return None,
            };
            let code_unit = if position < 0.0 || position >= usize::MAX as f64 {
                None
            } else {
                text.unit_at(position as usize)
            };
            Some(Value::String(match code_unit {
                Some(unit) => JsString::from_code_unit(unit),
                None => JsString::default(),
            }))
        }
        NativeFunction::StringPrototypeCharCodeAt => {
            let Value::String(text) = this_val else {
                return None;
            };
            let number = match args.first() {
                Some(Value::Number(number)) => *number,
                None | Some(Value::Undefined) => 0.0,
                _ => return None,
            };
            let position = if number.is_nan() { 0.0 } else { number.trunc() };
            let code_unit = if position < 0.0 || !position.is_finite() {
                None
            } else {
                text.unit_at(position as usize)
            };
            Some(Value::Number(code_unit.map_or(f64::NAN, f64::from)))
        }
        NativeFunction::StringPrototypeSlice => {
            let Value::String(text) = this_val else {
                return None;
            };
            let length = text.len_units();
            let start = fast_slice_index(length, args.first(), 0)?;
            let end = fast_slice_index(length, args.get(1), length)?;
            Some(Value::String(if end <= start {
                JsString::default()
            } else {
                text.slice_units(start, end)
            }))
        }
        NativeFunction::StringPrototypeSubstring => {
            let Value::String(text) = this_val else {
                return None;
            };
            let length = text.len_units();
            let start = fast_substring_index(length, args.first(), 0)?;
            let end = fast_substring_index(length, args.get(1), length)?;
            let (from, to) = if start <= end {
                (start, end)
            } else {
                (end, start)
            };
            Some(Value::String(text.slice_units(from, to)))
        }
        NativeFunction::StringPrototypeSubstr => {
            let Value::String(text) = this_val else {
                return None;
            };
            let length = text.len_units();
            let start = fast_slice_index(length, args.first(), 0)?;
            let remaining = length - start;
            let count = match args.get(1) {
                None | Some(Value::Undefined) => remaining,
                Some(Value::Number(n)) if n.is_nan() || *n <= 0.0 => 0,
                Some(Value::Number(n)) if n.is_infinite() => remaining,
                Some(Value::Number(n)) => (n.trunc() as usize).min(remaining),
                _ => return None,
            };
            Some(Value::String(text.slice_units(start, start + count)))
        }
        NativeFunction::StringPrototypeIndexOf => {
            let Value::String(haystack) = this_val else {
                return None;
            };
            let Some(Value::String(needle)) = args.first() else {
                return None;
            };
            let length = haystack.len_units();
            let start = match args.get(1) {
                None | Some(Value::Undefined) => 0,
                Some(Value::Number(n)) if n.is_nan() || *n <= 0.0 => 0,
                Some(Value::Number(n)) if n.is_infinite() => length,
                Some(Value::Number(n)) => (n.trunc() as usize).min(length),
                _ => return None,
            };
            Some(Value::Number(
                crate::string::find_code_units(haystack, needle, start)
                    .map_or(-1.0, |idx| idx as f64),
            ))
        }
        NativeFunction::NumberPrototypeToString => {
            let Value::Number(number) = this_val else {
                return None;
            };
            let radix = match args.first() {
                None | Some(Value::Undefined) => 10,
                Some(Value::Number(radix))
                    if radix.fract() == 0.0 && (2.0..=36.0).contains(radix) =>
                {
                    *radix as u32
                }
                _ => return None,
            };
            crate::number::number_to_radix_string(*number, radix)
                .ok()
                .map(|s| Value::String(s.into()))
        }
        NativeFunction::DatePrototypeGetTime => matches!(this_val, Value::Object(_))
            .then(|| crate::date::native_date_prototype_get_time(this_val.clone()).ok())?,
        NativeFunction::DatePrototypeGetTimezoneOffset => matches!(this_val, Value::Object(_))
            .then(|| {
                crate::date::native_date_prototype_get_timezone_offset(this_val.clone()).ok()
            })?,
        NativeFunction::DatePrototypeGetYear => matches!(this_val, Value::Object(_))
            .then(|| crate::date::native_date_prototype_get_year(this_val.clone()).ok())?,
        NativeFunction::DatePrototypeGetUtcDate => matches!(this_val, Value::Object(_))
            .then(|| crate::date::native_date_prototype_get_utc_date(this_val.clone()).ok())?,
        NativeFunction::DatePrototypeGetUtcDay => matches!(this_val, Value::Object(_))
            .then(|| crate::date::native_date_prototype_get_utc_day(this_val.clone()).ok())?,
        NativeFunction::DatePrototypeGetUtcFullYear => matches!(this_val, Value::Object(_))
            .then(|| crate::date::native_date_prototype_get_utc_full_year(this_val.clone()).ok())?,
        NativeFunction::DatePrototypeGetUtcHours => matches!(this_val, Value::Object(_))
            .then(|| crate::date::native_date_prototype_get_utc_hours(this_val.clone()).ok())?,
        NativeFunction::DatePrototypeGetUtcMilliseconds => matches!(this_val, Value::Object(_))
            .then(|| {
                crate::date::native_date_prototype_get_utc_milliseconds(this_val.clone()).ok()
            })?,
        NativeFunction::DatePrototypeGetUtcMinutes => matches!(this_val, Value::Object(_))
            .then(|| crate::date::native_date_prototype_get_utc_minutes(this_val.clone()).ok())?,
        NativeFunction::DatePrototypeGetUtcMonth => matches!(this_val, Value::Object(_))
            .then(|| crate::date::native_date_prototype_get_utc_month(this_val.clone()).ok())?,
        NativeFunction::DatePrototypeGetUtcSeconds => matches!(this_val, Value::Object(_))
            .then(|| crate::date::native_date_prototype_get_utc_seconds(this_val.clone()).ok())?,
        NativeFunction::DatePrototypeValueOf => matches!(this_val, Value::Object(_))
            .then(|| crate::date::native_date_prototype_value_of(this_val.clone()).ok())?,
        NativeFunction::MapPrototypeGet => {
            let Value::Map(map) = this_val else {
                return None;
            };
            let key = args.first().unwrap_or(&Value::Undefined);
            Some(map.get(key).unwrap_or(Value::Undefined))
        }
        NativeFunction::MapPrototypeHas => {
            let Value::Map(map) = this_val else {
                return None;
            };
            let key = args.first().unwrap_or(&Value::Undefined);
            Some(Value::Boolean(map.has(key)))
        }
        NativeFunction::MapPrototypeDelete => {
            let Value::Map(map) = this_val else {
                return None;
            };
            let key = args.first().unwrap_or(&Value::Undefined);
            Some(Value::Boolean(map.delete(key)))
        }
        NativeFunction::MapPrototypeSet => {
            let Value::Map(map) = this_val else {
                return None;
            };
            let key = args
                .get_mut(0)
                .map_or(Value::Undefined, |s| std::mem::replace(s, Value::Undefined));
            let val = args
                .get_mut(1)
                .map_or(Value::Undefined, |s| std::mem::replace(s, Value::Undefined));
            map.set(key, val);
            Some(Value::Map(map.clone()))
        }
        NativeFunction::SetPrototypeHas => {
            let Value::Set(set) = this_val else {
                return None;
            };
            let val = args.first().unwrap_or(&Value::Undefined);
            Some(Value::Boolean(set.has(val)))
        }
        NativeFunction::SetPrototypeDelete => {
            let Value::Set(set) = this_val else {
                return None;
            };
            let val = args.first().unwrap_or(&Value::Undefined);
            Some(Value::Boolean(set.delete(val)))
        }
        NativeFunction::SetPrototypeAdd => {
            let Value::Set(set) = this_val else {
                return None;
            };
            let val = args
                .get_mut(0)
                .map_or(Value::Undefined, |s| std::mem::replace(s, Value::Undefined));
            set.add(val);
            Some(Value::Set(set.clone()))
        }
        NativeFunction::ArrayPrototypePush => {
            let Value::Array(arr) = this_val else {
                return None;
            };
            let new_len =
                arr.with_plain_dense_mutation_in_realm(realm, args.len(), |elements| {
                    elements.extend(
                        args.iter_mut()
                            .map(|slot| std::mem::replace(slot, Value::Undefined)),
                    );
                    elements.len()
                })?;
            Some(Value::Number(new_len as f64))
        }
        NativeFunction::ArrayPrototypePop => {
            let Value::Array(arr) = this_val else {
                return None;
            };
            let popped =
                arr.with_plain_dense_mutation_in_realm(realm, 0, |elements| elements.pop())?;
            Some(popped.unwrap_or(Value::Undefined))
        }
        NativeFunction::Test262AssertSameValue => {
            crate::global::native_test262_assert_same_value(args).ok()
        }
        _ => None,
    }
}

#[inline(always)]
fn fast_slice_index(length: usize, value: Option<&Value>, default: usize) -> Option<usize> {
    match value {
        None | Some(Value::Undefined) => Some(default),
        Some(Value::Number(n)) if n.is_nan() => Some(0),
        Some(Value::Number(n)) => {
            let integer = n.trunc();
            Some(if integer < 0.0 {
                (length as f64 + integer).max(0.0) as usize
            } else {
                integer.min(length as f64) as usize
            })
        }
        _ => None,
    }
}

#[inline(always)]
fn fast_substring_index(length: usize, value: Option<&Value>, default: usize) -> Option<usize> {
    match value {
        None | Some(Value::Undefined) => Some(default),
        Some(Value::Number(n)) if n.is_nan() || *n <= 0.0 => Some(0),
        Some(Value::Number(n)) => Some(n.trunc().min(length as f64) as usize),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use crate::{Value, eval};

    #[test]
    fn fast_math_slice_calls_preserve_signed_zero_nan_and_coercion_order() {
        assert_eq!(
            eval(
                "let side = 0;\
                 const nanObj = Math.min(NaN, { valueOf() { side += 1; return 2; } });\
                 const nanMaxObj = Math.max(NaN, { valueOf() { side += 10; return 2; } });\
                 [\
                     1 / Math.min(-0, +0),\
                     1 / Math.min(+0, -0),\
                     1 / Math.min(+0, +0),\
                     1 / Math.max(-0, +0),\
                     1 / Math.max(+0, -0),\
                     1 / Math.max(-0, -0),\
                     Math.min(),\
                     Math.max(),\
                     Number.isNaN(Math.min(1, NaN, 3)),\
                     Number.isNaN(Math.max(1, NaN, 3)),\
                     Number.isNaN(nanObj),\
                     Number.isNaN(nanMaxObj),\
                     side,\
                     Math.imul(0xffffffff, 5),\
                     Math.clz32(1),\
                     Math.atan2(0, -0) > 3\
                 ].join(':');"
            ),
            Ok(Value::String(
                "-Infinity:-Infinity:Infinity:Infinity:Infinity:-Infinity:Infinity:-Infinity:true:true:true:true:11:-5:31:true".into()
            ))
        );
    }

    #[test]
    fn fast_map_and_set_slice_calls_canonicalize_negative_zero_and_chain_receivers() {
        assert_eq!(
            eval(
                "const m = new Map();\
                 const retM = m.set(-0, 'zero').set('k', 42);\
                 const keyZeroSign = 1 / [...m.keys()][0];\
                 const s = new Set();\
                 const retS = s.add(-0).add('x');\
                 const setZeroSign = 1 / [...s.values()][0];\
                 [\
                     retM === m,\
                     m.has(+0),\
                     m.has(-0),\
                     m.get(+0),\
                     m.get('missing') === undefined,\
                     keyZeroSign,\
                     m.delete(-0),\
                     m.has(0),\
                     retS === s,\
                     s.has(+0),\
                     s.has(-0),\
                     setZeroSign,\
                     s.delete(+0),\
                     s.has(-0)\
                 ].join(':');"
            ),
            Ok(Value::String(
                "true:true:true:zero:true:Infinity:true:false:true:true:true:Infinity:true:false"
                    .into()
            ))
        );
    }

    #[test]
    fn fast_array_push_and_pop_handle_dense_sparse_frozen_and_prototype_setters() {
        assert_eq!(
            eval(
                "const dense = [1, 2];\
                 const n1 = dense.push(3, 4);\
                 const p1 = dense.pop();\
                 const emptyPop = [].pop();\
                 const sparse = [1, , 3];\
                 const sparsePop = sparse.pop();\
                 const sparseHolePop = sparse.pop();\
                 const frozen = Object.freeze([10]);\
                 let frozenPushErr = false, frozenPopErr = false;\
                 try { frozen.push(20); } catch (e) { frozenPushErr = e instanceof TypeError; }\
                 try { frozen.pop(); } catch (e) { frozenPopErr = e instanceof TypeError; }\
                 const roLen = [5, 6];\
                 Object.defineProperty(roLen, 'length', { writable: false });\
                 let roPushErr = false, roPopErr = false;\
                 try { roLen.push(7); } catch (e) { roPushErr = e instanceof TypeError; }\
                 try { roLen.pop(); } catch (e) { roPopErr = e instanceof TypeError; }\
                 let intercepted = 0;\
                 const proto = Object.create(Array.prototype);\
                 Object.defineProperty(proto, '1', { set(v) { intercepted = v; }, configurable: true });\
                 const sub = [100];\
                 Object.setPrototypeOf(sub, proto);\
                 sub.push(99);\
                 [\
                     n1, p1, dense.join(','), emptyPop === undefined,\
                     sparsePop, sparseHolePop === undefined, sparse.length,\
                     frozenPushErr, frozenPopErr, roPushErr, roPopErr,\
                     intercepted, sub.length\
                 ].join(':');"
            ),
            Ok(Value::String(
                "4:4:1,2,3:true:3:true:1:true:true:true:true:99:2".into()
            ))
        );
    }

    #[test]
    fn fast_string_index_of_and_slicing_match_utf16_code_unit_semantics() {
        assert_eq!(
            eval(
                "const s = 'ab😀cd😀ef';\
                 [\
                     s.indexOf('😀'),\
                     s.indexOf('😀', 3),\
                     s.indexOf('😀', -2),\
                     s.indexOf('😀', Infinity),\
                     s.indexOf('', 99),\
                     s.indexOf('zz'),\
                     s.slice(2, 4) === '😀',\
                     s.substring(4, 2) === '😀',\
                     s.substr(-4, 2) === '😀'\
                 ].join(':');"
            ),
            Ok(Value::String("2:6:2:-1:10:-1:true:true:true".into()))
        );
    }
}
