//! Zero-copy in-place native call fast paths for `Vm::dispatch`.
//!
//! Pure and dense callback-free native builtins borrow `this` and the caller's
//! contiguous argument register slice directly in place, avoiding stack buffer
//! copies, `Vec<Value>` allocations, `Context` setup, and frame-exit overhead.
//!
//! # Invariants
//!
//! 1. **Zero JS VM re-entry**: every native admitted to
//!    [`eval_fast_native_in_place`] must compute purely natively or return `None`
//!    (falling through to the slow path without mutating `args` or observable
//!    state). `run_frame_dispatch::<false>` stays inside `'segment` across
//!    [`try_fast_native_slice_call_in_regs`] without materializing fast frames
//!    or re-running `must_use_slow_dispatch`, so any admitted native that ran
//!    user JS, getters, or Proxy traps would violate segment-boundary soundness.
//! 2. **`Function.prototype.call` forwarding dependency**:
//!    `NativeFunction::FunctionPrototypeCall` inside [`eval_fast_native_in_place`]
//!    forwards any plain, non-bound, non-constructor, same-realm native target
//!    directly back through [`eval_fast_native_in_place`]'s own whitelist (at
//!    most once; nested `FunctionPrototypeCall` bails). Widening
//!    [`eval_fast_native_in_place`] therefore widens `Function.prototype.call`
//!    in-dispatch forwarding automatically; every variant in that whitelist must
//!    preserve Invariant 1 under arbitrary `this_val` and `args`.
//! 3. **Same-realm admission (fail-closed)**: every admitted native may read
//!    realm-derived state (`primitive_prototype`, `function_prototype`,
//!    well-known symbols, intrinsic prototypes). Admission into
//!    [`eval_fast_native_in_place`] therefore requires the callee function's
//!    creation realm to be `Some(callee_realm)` with
//!    `Rc::ptr_eq(callee_realm, frame_realm)` (enforced via [`AdmittedNative`],
//!    constructed only by [`admit_fast_native_callee`]). Any cross-realm or
//!    realm-less callee bails (`None`) to the ordinary call path, so a new
//!    whitelisted native needs no further realm reasoning because of this
//!    admission check.

use crate::function::Realm;
use crate::{JsString, NativeFunction, Value};

use super::frame_bank::store_slot;
use super::vm::Vm;

/// Proof token that a native callee passed [`admit_fast_native_callee`] (plain,
/// non-bound, non-constructor, `native_entry.is_some()`, and creation realm
/// matches the frame's [`Realm`] by `Rc::ptr_eq`).
#[derive(Clone, Copy)]
struct AdmittedNative(NativeFunction);

/// Fail-closed admission check for [`eval_fast_native_in_place`].
#[inline(always)]
fn admit_fast_native_callee(func: &crate::Function, realm: &Realm) -> Option<AdmittedNative> {
    if func.bound.is_some() || func.is_class_constructor || func.native_entry.is_none() {
        return None;
    }
    let callee_realm = func.realm()?;
    if !std::rc::Rc::ptr_eq(callee_realm, realm) {
        return None;
    }
    func.native.map(AdmittedNative)
}

#[inline]
pub(super) fn try_fast_native_slice_call_in_regs(
    regs: &mut [Value],
    realm: &Realm,
    dst: u16,
    this_reg: Option<u16>,
    callee_reg: u16,
    arg_start: u16,
    argc: usize,
) -> bool {
    let result = {
        let start = arg_start as usize;
        let (head, tail) = regs.split_at_mut(start);
        let Some(args) = tail.get_mut(..argc) else {
            return false;
        };
        let Some(func) = (head[callee_reg as usize]).as_function() else {
            return false;
        };
        let Some(admitted) = admit_fast_native_callee(func, realm) else {
            return false;
        };
        let this_val: &Value = match this_reg {
            Some(r) => &head[r as usize],
            None => const { &Value::undefined() },
        };
        let Some(result) = eval_fast_native_in_place(admitted, realm, this_val, args) else {
            return false;
        };
        if let Some(r) = this_reg {
            store_slot(&mut head[r as usize], Value::undefined());
        }
        store_slot(&mut head[callee_reg as usize], Value::undefined());
        for slot in args {
            store_slot(slot, Value::undefined());
        }
        result
    };
    crate::diagnostics::count!(native_calls);
    if dst != super::reg_code::NO_REG {
        store_slot(&mut regs[dst as usize], result);
    }
    true
}

#[inline]
pub(super) fn try_fast_native_borrowed_args_values(
    realm: &Realm,
    func: &crate::Function,
    args: &mut [Value],
) -> Option<Value> {
    let admitted = admit_fast_native_callee(func, realm)?;
    let result = eval_fast_native_in_place(admitted, realm, const { &Value::undefined() }, args)?;
    crate::diagnostics::count!(native_calls);
    Some(result)
}

impl Vm<'_, '_> {
    #[inline]
    pub(super) fn try_fast_native_slice_call(
        &mut self,
        dst: u16,
        this_reg: Option<u16>,
        callee_reg: u16,
        arg_start: u16,
        argc: usize,
    ) -> bool {
        let top = self.runtime.active_storage.frames.len() - 1;
        let base = self.runtime.active_storage.frames[top].service.base as usize;
        let width = self.runtime.active_storage.frames[top].width as usize;
        let (before_frame, frame_tail) = self.runtime.active_storage.registers.split_at_mut(base);
        let prefix = &before_frame[base - super::frame_bank::PREFIX..base];
        let header = &self.runtime.active_storage.frames[top];
        let realm = super::vm::frame_access::resolve_frame_realm(
            top == self.boundary_depth,
            header.flags,
            self.root_env.as_deref(),
            prefix,
            header.service.owner.get().map(|b| &**b),
        );
        try_fast_native_slice_call_in_regs(
            &mut frame_tail[..width],
            realm,
            dst,
            this_reg,
            callee_reg,
            arg_start,
            argc,
        )
    }

    #[inline]
    pub(super) fn try_fast_native_borrowed_args(
        &mut self,
        dst: u16,
        func: &crate::Function,
        arg0_slot: u16,
        arg1_slot: u16,
        argc: usize,
    ) -> bool {
        let Some(admitted) = admit_fast_native_callee(func, self.realm()) else {
            return false;
        };
        let mut buf = [Value::undefined(), Value::undefined()];
        {
            let regs = self.regs();
            if argc >= 1 {
                buf[0] = super::vm_bindings::clone_local_value(&regs[arg0_slot as usize]);
            }
            if argc >= 2 {
                buf[1] = super::vm_bindings::clone_local_value(&regs[arg1_slot as usize]);
            }
        }
        let Some(result) = eval_fast_native_in_place(
            admitted,
            self.realm(),
            const { &Value::undefined() },
            &mut buf[..argc],
        ) else {
            return false;
        };
        crate::diagnostics::count!(native_calls);
        if dst != super::reg_code::NO_REG {
            self.write_reg(dst, result);
        }
        true
    }
}

#[inline(always)]
fn num_or_undef(value: Option<&Value>) -> Option<f64> {
    match value.as_ref().map(|v| v.view()) {
        Some(crate::ValueView::Number(number)) => Some(number),
        None | Some(crate::ValueView::Undefined) => Some(f64::NAN),
        _ => None,
    }
}

fn eval_fast_native_in_place<'a>(
    admitted: AdmittedNative,
    realm: &Realm,
    mut this_val: &'a Value,
    mut args: &'a mut [Value],
) -> Option<Value> {
    let mut native = admitted.0;
    let mut forwarded = false;
    loop {
        return match native {
            NativeFunction::FunctionPrototypeCall => {
                if forwarded {
                    return None;
                }
                let target = this_val.as_function()?;
                native = admit_fast_native_callee(target, realm)?.0;
                match args.split_first_mut() {
                    Some((first, rest)) => {
                        this_val = first;
                        args = rest;
                    }
                    None => {
                        this_val = const { &Value::undefined() };
                        args = &mut [];
                    }
                }
                forwarded = true;
                continue;
            }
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
                Some(Value::number(super::vm_call::math_unary(native, x)?))
            }
            NativeFunction::MathPow => {
                let base = num_or_undef(args.first())?;
                let exp = num_or_undef(args.get(1))?;
                Some(Value::number(crate::operations::number_exponentiate(
                    base, exp,
                )))
            }
            NativeFunction::MathAtan2 => {
                let y = num_or_undef(args.first())?;
                let x = num_or_undef(args.get(1))?;
                Some(Value::number(y.atan2(x)))
            }
            NativeFunction::MathImul => {
                let left = num_or_undef(args.first())?;
                let right = num_or_undef(args.get(1))?;
                let product =
                    crate::to_uint32_number(left).wrapping_mul(crate::to_uint32_number(right));
                Some(Value::number(f64::from(product as i32)))
            }
            NativeFunction::MathClz32 => {
                let x = num_or_undef(args.first())?;
                Some(Value::number(f64::from(
                    crate::to_uint32_number(x).leading_zeros(),
                )))
            }
            NativeFunction::MathMin => {
                if !args.iter().all(|v| v.is_number()) {
                    return None;
                }
                let mut minimum = f64::INFINITY;
                for arg in args.iter() {
                    let Some(number) = arg.as_number() else {
                        unreachable!("verified Number slice");
                    };

                    if number.is_nan() {
                        return Some(Value::number(f64::NAN));
                    }
                    if number < minimum
                        || (number == 0.0 && minimum == 0.0 && number.is_sign_negative())
                    {
                        minimum = number;
                    }
                }
                Some(Value::number(minimum))
            }
            NativeFunction::MathMax => {
                if !args.iter().all(|v| v.is_number()) {
                    return None;
                }
                let mut maximum = f64::NEG_INFINITY;
                for arg in args.iter() {
                    let Some(number) = arg.as_number() else {
                        unreachable!("verified Number slice");
                    };

                    if number.is_nan() {
                        return Some(Value::number(f64::NAN));
                    }
                    if number > maximum
                        || (number == 0.0 && maximum == 0.0 && number.is_sign_positive())
                    {
                        maximum = number;
                    }
                }
                Some(Value::number(maximum))
            }
            NativeFunction::MathRandom => crate::math::native_math_random().ok(),
            NativeFunction::StringFromCharCode => {
                if let [__qjs_v0] = &*args
                    && let Some(number) = __qjs_v0.as_number()
                {
                    let code_unit = crate::to_uint32_number(number) as u16;
                    return Some(Value::string(JsString::from_code_unit(code_unit)));
                }
                super::vm_call::fast_string_from_char_code_primitives(args)?
                    .ok()
                    .map(Value::string)
            }
            NativeFunction::ParseInt => {
                let radix = match args.get(1).as_ref().map(|v| v.view()) {
                    None | Some(crate::ValueView::Undefined) => 0,
                    Some(crate::ValueView::Number(number)) => crate::to_int32_number(number),
                    _ => return None,
                };
                match args.first().as_ref().map(|v| v.view()) {
                    Some(crate::ValueView::String(source)) => {
                        let prefix = source.units().trim_start_ecmascript().ascii_prefix_cow();
                        Some(Value::number(crate::number::parse_int_string(
                            &prefix, radix,
                        )))
                    }
                    None | Some(crate::ValueView::Undefined) => Some(Value::number(
                        crate::number::parse_int_string("undefined", radix),
                    )),
                    _ => None,
                }
            }
            NativeFunction::ParseFloat => match args.first().as_ref().map(|v| v.view()) {
                Some(crate::ValueView::String(source)) => {
                    let prefix = source.units().trim_start_ecmascript().ascii_prefix_cow();
                    Some(Value::number(crate::number::parse_float_string(&prefix)))
                }
                None | Some(crate::ValueView::Undefined) => Some(Value::number(
                    crate::number::parse_float_string("undefined"),
                )),
                _ => None,
            },
            NativeFunction::DecodeUri
            | NativeFunction::DecodeUriComponent
            | NativeFunction::EncodeUri
            | NativeFunction::EncodeUriComponent => {
                let undef;
                let source = match args.first().as_ref().map(|v| v.view()) {
                    Some(crate::ValueView::String(source)) => source,
                    None | Some(crate::ValueView::Undefined) => {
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
                res.ok().map(Value::string)
            }
            NativeFunction::StringPrototypeCharAt => {
                let text = this_val.as_js_string()?;
                let position = match args.first().as_ref().map(|v| v.view()) {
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
                Some(Value::string(match code_unit {
                    Some(unit) => JsString::from_code_unit(unit),
                    None => JsString::default(),
                }))
            }
            NativeFunction::StringPrototypeCharCodeAt => {
                let text = this_val.as_js_string()?;
                let number = match args.first().as_ref().map(|v| v.view()) {
                    Some(crate::ValueView::Number(number)) => number,
                    None | Some(crate::ValueView::Undefined) => 0.0,
                    _ => return None,
                };
                let position = if number.is_nan() { 0.0 } else { number.trunc() };
                let code_unit = if position < 0.0 || !position.is_finite() {
                    None
                } else {
                    text.unit_at(position as usize)
                };
                Some(Value::number(code_unit.map_or(f64::NAN, f64::from)))
            }
            NativeFunction::StringPrototypeSlice => {
                let text = this_val.as_js_string()?;
                let length = text.len_units();
                let start = fast_slice_index(length, args.first(), 0)?;
                let end = fast_slice_index(length, args.get(1), length)?;
                Some(Value::string(if end <= start {
                    JsString::default()
                } else {
                    text.slice_units(start, end)
                }))
            }
            NativeFunction::StringPrototypeSubstring => {
                let text = this_val.as_js_string()?;
                let length = text.len_units();
                let start = fast_substring_index(length, args.first(), 0)?;
                let end = fast_substring_index(length, args.get(1), length)?;
                let (from, to) = if start <= end {
                    (start, end)
                } else {
                    (end, start)
                };
                Some(Value::string(text.slice_units(from, to)))
            }
            NativeFunction::StringPrototypeSubstr => {
                let text = this_val.as_js_string()?;
                let length = text.len_units();
                let start = fast_slice_index(length, args.first(), 0)?;
                let remaining = length - start;
                let count = match args.get(1).as_ref().map(|v| v.view()) {
                    None | Some(crate::ValueView::Undefined) => remaining,
                    Some(crate::ValueView::Number(n)) if n.is_nan() || n <= 0.0 => 0,
                    Some(crate::ValueView::Number(n)) if n.is_infinite() => remaining,
                    Some(crate::ValueView::Number(n)) => (n.trunc() as usize).min(remaining),
                    _ => return None,
                };
                Some(Value::string(text.slice_units(start, start + count)))
            }
            NativeFunction::StringPrototypeIndexOf => {
                let haystack = this_val.as_js_string()?;
                let needle = args.first().and_then(crate::Value::as_js_string)?;
                let length = haystack.len_units();
                let start = fast_substring_index(length, args.get(1), 0)?;
                Some(Value::number(
                    crate::string::find_code_units(haystack, needle, start)
                        .map_or(-1.0, |idx| idx as f64),
                ))
            }
            NativeFunction::StringPrototypeIncludes => {
                let haystack = this_val.as_js_string()?;
                let needle = args.first().and_then(crate::Value::as_js_string)?;
                let length = haystack.len_units();
                let start = fast_substring_index(length, args.get(1), 0)?;
                Some(Value::boolean(
                    crate::string::find_code_units(haystack, needle, start).is_some(),
                ))
            }
            NativeFunction::StringPrototypeStartsWith => {
                let haystack = this_val.as_js_string()?;
                let needle = args.first().and_then(crate::Value::as_js_string)?;
                let length = haystack.len_units();
                let start = fast_substring_index(length, args.get(1), 0)?;
                Some(Value::boolean(crate::string::starts_with_code_units(
                    haystack, needle, start,
                )))
            }
            NativeFunction::StringPrototypeEndsWith => {
                let haystack = this_val.as_js_string()?;
                let needle = args.first().and_then(crate::Value::as_js_string)?;
                let length = haystack.len_units();
                let end = fast_substring_index(length, args.get(1), length)?;
                Some(Value::boolean(crate::string::ends_with_code_units(
                    haystack, needle, end,
                )))
            }
            NativeFunction::StringPrototypeCodePointAt => {
                let text = this_val.as_js_string()?;
                let number = match args.first().as_ref().map(|v| v.view()) {
                    Some(crate::ValueView::Number(number)) => number,
                    None | Some(crate::ValueView::Undefined) => 0.0,
                    _ => return None,
                };
                let position = if number.is_nan() { 0.0 } else { number.trunc() };
                if position < 0.0 || !position.is_finite() {
                    return Some(Value::undefined());
                }
                Some(
                    text.code_point_at(position as usize)
                        .map_or(Value::undefined(), |cp| Value::number(f64::from(cp))),
                )
            }
            NativeFunction::StringPrototypeAt => {
                let text = this_val.as_js_string()?;
                let rel = match args.first().as_ref().map(|v| v.view()) {
                    None | Some(crate::ValueView::Undefined) => 0.0,
                    Some(crate::ValueView::Number(n)) if n.is_nan() => 0.0,
                    Some(crate::ValueView::Number(n)) => n.trunc(),
                    _ => return None,
                };
                let len = text.len_units() as f64;
                let k = if rel < 0.0 { len + rel } else { rel };
                if k < 0.0 || k >= len {
                    return Some(Value::undefined());
                }
                Some(text.unit_at(k as usize).map_or(Value::undefined(), |u| {
                    Value::string(JsString::from_code_unit(u))
                }))
            }
            NativeFunction::StringPrototypeTrim => {
                let text = this_val.as_js_string()?;
                let (start, end) = text.units().trim_range(true, true);
                Some(Value::string(text.slice_units(start, end)))
            }
            NativeFunction::StringPrototypeTrimStart => {
                let text = this_val.as_js_string()?;
                let (start, end) = text.units().trim_range(true, false);
                Some(Value::string(text.slice_units(start, end)))
            }
            NativeFunction::StringPrototypeTrimEnd => {
                let text = this_val.as_js_string()?;
                let (start, end) = text.units().trim_range(false, true);
                Some(Value::string(text.slice_units(start, end)))
            }
            NativeFunction::StringPrototypeToString | NativeFunction::StringPrototypeValueOf => {
                let text = this_val.as_js_string()?;
                Some(Value::string(text.clone()))
            }
            NativeFunction::StringPrototypeToUpperCase => crate::string::ascii_case(this_val, true),
            NativeFunction::StringPrototypeLocaleCompare => {
                let left = this_val.as_js_string()?.as_ascii()?;
                if args.len() > 1 && !args[1..].iter().all(Value::is_undefined) {
                    return None;
                }
                let right = match args.first().as_ref().map(|v| v.view()) {
                    None | Some(crate::ValueView::Undefined) => "undefined",
                    Some(crate::ValueView::String(s)) => s.as_ascii()?,
                    _ => return None,
                };
                let ordering = match left.cmp(right) {
                    std::cmp::Ordering::Less => -1.0,
                    std::cmp::Ordering::Equal => 0.0,
                    std::cmp::Ordering::Greater => 1.0,
                };
                Some(Value::number(ordering))
            }
            NativeFunction::Boolean => Some(Value::boolean(
                args.first().is_some_and(crate::conversion::is_truthy),
            )),
            NativeFunction::RegExpPrototypeTest => {
                crate::regexp::fast_regexp_prototype_test_in_realm(this_val, args, realm)
            }
            NativeFunction::ObjectCreate => {
                if !args.get(1).is_none_or(Value::is_undefined) {
                    return None;
                }
                match args.first().as_ref().map(|v| v.view()) {
                    Some(crate::ValueView::Null) => Some(Value::object(crate::ObjectRef::new(
                        std::collections::HashMap::new(),
                        realm.atoms(),
                    ))),
                    Some(crate::ValueView::Object(prototype))
                        if !crate::symbol::is_symbol_primitive(prototype)
                            && !prototype.is_global_promoted() =>
                    {
                        Some(Value::object(crate::ObjectRef::with_prototype_slot(
                            std::collections::HashMap::new(),
                            Some(crate::Prototype::Object(prototype.clone())),
                            realm.atoms(),
                        )))
                    }
                    Some(crate::ValueView::Function(prototype)) => {
                        Some(Value::object(crate::ObjectRef::with_prototype_slot(
                            std::collections::HashMap::new(),
                            Some(crate::Prototype::Function(prototype.clone())),
                            realm.atoms(),
                        )))
                    }
                    Some(crate::ValueView::Proxy(prototype)) => {
                        Some(Value::object(crate::ObjectRef::with_prototype_slot(
                            std::collections::HashMap::new(),
                            Some(crate::Prototype::Proxy(prototype.clone())),
                            realm.atoms(),
                        )))
                    }
                    Some(crate::ValueView::Map(prototype)) => {
                        Some(Value::object(crate::ObjectRef::with_prototype_slot(
                            std::collections::HashMap::new(),
                            Some(crate::Prototype::Map(prototype.clone())),
                            realm.atoms(),
                        )))
                    }
                    Some(crate::ValueView::Set(prototype)) => {
                        Some(Value::object(crate::ObjectRef::with_prototype_slot(
                            std::collections::HashMap::new(),
                            Some(crate::Prototype::Set(prototype.clone())),
                            realm.atoms(),
                        )))
                    }
                    _ => None,
                }
            }
            NativeFunction::ObjectIsFrozen => match args.first().as_ref().map(|v| v.view()) {
                Some(crate::ValueView::Object(object))
                    if !crate::symbol::is_symbol_primitive(object)
                        && !object.is_module_namespace_exotic()
                        && !object.blocks_inline_object_props() =>
                {
                    Some(Value::boolean(object.is_frozen()))
                }
                Some(crate::ValueView::Map(map)) => Some(Value::boolean(map.object().is_frozen())),
                Some(crate::ValueView::Set(set)) => Some(Value::boolean(set.object().is_frozen())),
                Some(crate::ValueView::Array(elements)) => {
                    Some(Value::boolean(elements.is_frozen()))
                }
                Some(crate::ValueView::Function(function)) => {
                    Some(Value::boolean(function.is_frozen()))
                }
                Some(
                    crate::ValueView::String(_)
                    | crate::ValueView::Number(_)
                    | crate::ValueView::BigInt(_)
                    | crate::ValueView::Boolean(_)
                    | crate::ValueView::Null
                    | crate::ValueView::Undefined,
                )
                | None => Some(Value::boolean(true)),
                _ => None,
            },
            NativeFunction::DateNow => crate::date::native_date_now().ok(),
            NativeFunction::DateUtc => crate::date::fast_date_utc(args),
            NativeFunction::NumberIsFinite => Some(Value::boolean(
                matches!(args.first().as_ref().map(|v| v.view()), Some(crate::ValueView::Number(n)) if n.is_finite()),
            )),
            NativeFunction::NumberIsNaN => Some(Value::boolean(
                matches!(args.first().as_ref().map(|v| v.view()), Some(crate::ValueView::Number(n)) if n.is_nan()),
            )),
            NativeFunction::NumberIsInteger => Some(Value::boolean(
                matches!(args.first().as_ref().map(|v| v.view()), Some(crate::ValueView::Number(n)) if n.is_finite() && n.trunc() == n),
            )),
            NativeFunction::NumberIsSafeInteger => Some(Value::boolean(matches!(
                args.first().as_ref().map(|v| v.view()),
                Some(crate::ValueView::Number(n))
                    if n.is_finite() && n.trunc() == n && n.abs() <= 9_007_199_254_740_991.0
            ))),
            NativeFunction::GlobalIsFinite => match args.first().as_ref().map(|v| v.view()) {
                Some(crate::ValueView::Number(n)) => Some(Value::boolean(n.is_finite())),
                None | Some(crate::ValueView::Undefined) => Some(Value::boolean(false)),
                _ => None,
            },
            NativeFunction::GlobalIsNaN => match args.first().as_ref().map(|v| v.view()) {
                Some(crate::ValueView::Number(n)) => Some(Value::boolean(n.is_nan())),
                None | Some(crate::ValueView::Undefined) => Some(Value::boolean(true)),
                _ => None,
            },
            NativeFunction::ObjectIs => {
                let a = args.first().unwrap_or(const { &Value::undefined() });
                let b = args.get(1).unwrap_or(const { &Value::undefined() });
                Some(Value::boolean(a.same_value(b)))
            }
            NativeFunction::ObjectPrototypeToString => {
                fast_object_prototype_to_string(this_val, realm)
            }
            NativeFunction::ObjectPrototypeHasOwnProperty => {
                let obj = this_val.as_object()?;
                Some(Value::boolean(fast_object_has_own(obj, args.first())?))
            }
            NativeFunction::ObjectHasOwn => {
                let obj = args.first().and_then(crate::Value::as_object)?;
                Some(Value::boolean(fast_object_has_own(obj, args.get(1))?))
            }
            NativeFunction::ArrayIsArray => match args.first().as_ref().map(|v| v.view()) {
                Some(crate::ValueView::Proxy(_)) => None,
                Some(crate::ValueView::Array(_)) => Some(Value::boolean(true)),
                Some(crate::ValueView::Object(object)) => realm
                    .array_prototype()
                    .map(|proto| Value::boolean(object.ptr_eq(&proto))),
                _ => Some(Value::boolean(false)),
            },
            NativeFunction::ArrayPrototypeAt => {
                let arr = this_val.as_array()?;
                let rel = match args.first().as_ref().map(|v| v.view()) {
                    None | Some(crate::ValueView::Undefined) => 0.0,
                    Some(crate::ValueView::Number(n)) if n.is_nan() => 0.0,
                    Some(crate::ValueView::Number(n)) => n.trunc(),
                    _ => return None,
                };
                arr.with_dense_readable_elements(|elements| {
                    let len = elements.len() as f64;
                    let k = if rel < 0.0 { len + rel } else { rel };
                    if k < 0.0 || k >= len {
                        Value::undefined()
                    } else {
                        super::vm_bindings::clone_local_value(&elements[k as usize])
                    }
                })
            }
            NativeFunction::ArrayPrototypeIndexOf => {
                let arr = this_val.as_array()?;
                let from_num = match args.get(1).as_ref().map(|v| v.view()) {
                    None | Some(crate::ValueView::Undefined) => 0.0,
                    Some(crate::ValueView::Number(n)) if n.is_nan() => 0.0,
                    Some(crate::ValueView::Number(n)) => n.trunc(),
                    _ => return None,
                };
                let search = args.first().unwrap_or(const { &Value::undefined() });
                arr.with_dense_readable_elements(|elements| {
                    let len = elements.len();
                    if len == 0 || from_num >= len as f64 {
                        return Value::number(-1.0);
                    }
                    let start = if from_num >= 0.0 {
                        from_num as usize
                    } else {
                        ((len as f64) + from_num).max(0.0) as usize
                    };
                    elements[start..]
                        .iter()
                        .position(|el| el == search)
                        .map_or(Value::number(-1.0), |off| {
                            Value::number((start + off) as f64)
                        })
                })
            }
            NativeFunction::ArrayPrototypeIncludes => {
                let arr = this_val.as_array()?;
                let from_num = match args.get(1).as_ref().map(|v| v.view()) {
                    None | Some(crate::ValueView::Undefined) => 0.0,
                    Some(crate::ValueView::Number(n)) if n.is_nan() => 0.0,
                    Some(crate::ValueView::Number(n)) => n.trunc(),
                    _ => return None,
                };
                let search = args.first().unwrap_or(const { &Value::undefined() });
                arr.with_dense_readable_elements(|elements| {
                    let len = elements.len();
                    if len == 0 || from_num >= len as f64 {
                        return Value::boolean(false);
                    }
                    let start = if from_num >= 0.0 {
                        from_num as usize
                    } else {
                        ((len as f64) + from_num).max(0.0) as usize
                    };
                    Value::boolean(
                        elements[start..]
                            .iter()
                            .any(|el| el.same_value_zero(search)),
                    )
                })
            }
            NativeFunction::ArrayPrototypeLastIndexOf => {
                let arr = this_val.as_array()?;
                let explicit_from = if args.len() >= 2 {
                    match (args[1]).view() {
                        crate::ValueView::Undefined | crate::ValueView::Number(_) => Some(&args[1]),
                        _ => return None,
                    }
                } else {
                    None
                };
                let search = args.first().unwrap_or(const { &Value::undefined() });
                arr.with_dense_readable_elements(|elements| {
                    let len = elements.len();
                    if len == 0 {
                        return Value::number(-1.0);
                    }
                    let end_inclusive = match explicit_from.as_ref().map(|v| v.view()) {
                        None => len - 1,
                        Some(crate::ValueView::Undefined) => 0,
                        Some(crate::ValueView::Number(n)) if n.is_nan() => 0,
                        Some(crate::ValueView::Number(n)) => {
                            let t = n.trunc();
                            if t >= 0.0 {
                                t.min((len - 1) as f64) as usize
                            } else {
                                let k = (len as f64) + t;
                                if k < 0.0 {
                                    return Value::number(-1.0);
                                }
                                k as usize
                            }
                        }
                        _ => unreachable!("verified explicit_from"),
                    };
                    elements[..=end_inclusive]
                        .iter()
                        .rposition(|el| el == search)
                        .map_or(Value::number(-1.0), |idx| Value::number(idx as f64))
                })
            }
            NativeFunction::ArrayPrototypeSlice => {
                let arr = this_val.as_array()?;
                if !crate::array::species_is_intrinsic_array_in_realm(arr, realm) {
                    return None;
                }
                let sliced = arr.with_dense_readable_elements(|elements| {
                    let len = elements.len();
                    let start = fast_slice_index(len, args.first(), 0)?;
                    let end = fast_slice_index(len, args.get(1), len)?;
                    Some(if end <= start {
                        Vec::new()
                    } else {
                        elements[start..end]
                            .iter()
                            .map(super::vm_bindings::clone_local_value)
                            .collect::<Vec<_>>()
                    })
                })??;
                Some(Value::array(crate::ArrayRef::new(realm, sliced)))
            }
            NativeFunction::NumberPrototypeToString => {
                let number = this_val.as_number()?;
                let radix = match args.first().as_ref().map(|v| v.view()) {
                    None | Some(crate::ValueView::Undefined) => 10,
                    Some(crate::ValueView::Number(radix))
                        if radix.fract() == 0.0 && (2.0..=36.0).contains(&radix) =>
                    {
                        radix as u32
                    }
                    _ => return None,
                };
                crate::number::number_to_radix_string(number, radix)
                    .ok()
                    .map(|s| Value::string(s.into()))
            }
            NativeFunction::DatePrototypeGetTime => {
                matches!(this_val.view(), crate::ValueView::Object(_))
                    .then(|| crate::date::native_date_prototype_get_time(this_val.clone()).ok())?
            }
            NativeFunction::DatePrototypeGetTimezoneOffset => {
                matches!(this_val.view(), crate::ValueView::Object(_)).then(|| {
                    crate::date::native_date_prototype_get_timezone_offset(this_val.clone()).ok()
                })?
            }
            NativeFunction::DatePrototypeGetYear => {
                matches!(this_val.view(), crate::ValueView::Object(_))
                    .then(|| crate::date::native_date_prototype_get_year(this_val.clone()).ok())?
            }
            NativeFunction::DatePrototypeGetUtcDate => {
                matches!(this_val.view(), crate::ValueView::Object(_)).then(|| {
                    crate::date::native_date_prototype_get_utc_date(this_val.clone()).ok()
                })?
            }
            NativeFunction::DatePrototypeGetUtcDay => {
                matches!(this_val.view(), crate::ValueView::Object(_)).then(|| {
                    crate::date::native_date_prototype_get_utc_day(this_val.clone()).ok()
                })?
            }
            NativeFunction::DatePrototypeGetUtcFullYear => {
                matches!(this_val.view(), crate::ValueView::Object(_)).then(|| {
                    crate::date::native_date_prototype_get_utc_full_year(this_val.clone()).ok()
                })?
            }
            NativeFunction::DatePrototypeGetUtcHours => {
                matches!(this_val.view(), crate::ValueView::Object(_)).then(|| {
                    crate::date::native_date_prototype_get_utc_hours(this_val.clone()).ok()
                })?
            }
            NativeFunction::DatePrototypeGetUtcMilliseconds => {
                matches!(this_val.view(), crate::ValueView::Object(_)).then(|| {
                    crate::date::native_date_prototype_get_utc_milliseconds(this_val.clone()).ok()
                })?
            }
            NativeFunction::DatePrototypeGetUtcMinutes => {
                matches!(this_val.view(), crate::ValueView::Object(_)).then(|| {
                    crate::date::native_date_prototype_get_utc_minutes(this_val.clone()).ok()
                })?
            }
            NativeFunction::DatePrototypeGetUtcMonth => {
                matches!(this_val.view(), crate::ValueView::Object(_)).then(|| {
                    crate::date::native_date_prototype_get_utc_month(this_val.clone()).ok()
                })?
            }
            NativeFunction::DatePrototypeGetUtcSeconds => {
                matches!(this_val.view(), crate::ValueView::Object(_)).then(|| {
                    crate::date::native_date_prototype_get_utc_seconds(this_val.clone()).ok()
                })?
            }
            NativeFunction::DatePrototypeValueOf => {
                matches!(this_val.view(), crate::ValueView::Object(_))
                    .then(|| crate::date::native_date_prototype_value_of(this_val.clone()).ok())?
            }
            NativeFunction::MapPrototypeGet => {
                let map = this_val.as_map()?;
                let key = args.first().unwrap_or(const { &Value::undefined() });
                Some(map.get(key).unwrap_or(Value::undefined()))
            }
            NativeFunction::MapPrototypeHas => {
                let map = this_val.as_map()?;
                let key = args.first().unwrap_or(const { &Value::undefined() });
                Some(Value::boolean(map.has(key)))
            }
            NativeFunction::MapPrototypeDelete => {
                let map = this_val.as_map()?;
                let key = args.first().unwrap_or(const { &Value::undefined() });
                Some(Value::boolean(map.delete(key)))
            }
            NativeFunction::MapPrototypeSet => {
                let map = this_val.as_map()?;
                let key = args.get_mut(0).map_or(Value::undefined(), |s| {
                    std::mem::replace(s, Value::undefined())
                });
                let val = args.get_mut(1).map_or(Value::undefined(), |s| {
                    std::mem::replace(s, Value::undefined())
                });
                map.set(key, val);
                Some(Value::map(map.clone()))
            }
            NativeFunction::SetPrototypeHas => {
                let set = this_val.as_set()?;
                let val = args.first().unwrap_or(const { &Value::undefined() });
                Some(Value::boolean(set.has(val)))
            }
            NativeFunction::SetPrototypeDelete => {
                let set = this_val.as_set()?;
                let val = args.first().unwrap_or(const { &Value::undefined() });
                Some(Value::boolean(set.delete(val)))
            }
            NativeFunction::SetPrototypeAdd => {
                let set = this_val.as_set()?;
                let val = args.get_mut(0).map_or(Value::undefined(), |s| {
                    std::mem::replace(s, Value::undefined())
                });
                set.add(val);
                Some(Value::set(set.clone()))
            }
            NativeFunction::ArrayPrototypePush => {
                let arr = this_val.as_array()?;
                let new_len =
                    arr.with_plain_dense_mutation_in_realm(realm, args.len(), |elements| {
                        elements.extend(
                            args.iter_mut()
                                .map(|slot| std::mem::replace(slot, Value::undefined())),
                        );
                        elements.len()
                    })?;
                Some(Value::number(new_len as f64))
            }
            NativeFunction::ArrayPrototypePop => {
                let arr = this_val.as_array()?;
                let popped =
                    arr.with_plain_dense_mutation_in_realm(realm, 0, |elements| elements.pop())?;
                Some(popped.unwrap_or(Value::undefined()))
            }
            NativeFunction::Test262AssertSameValue => {
                crate::global::native_test262_assert_same_value(args).ok()
            }
            _ => None,
        };
    }
}

#[inline]
fn fast_object_has_own(obj: &crate::ObjectRef, key_val: Option<&Value>) -> Option<bool> {
    if obj.is_module_namespace_exotic() || obj.blocks_inline_object_props() {
        return None;
    }
    match key_val.map(Value::view) {
        Some(crate::ValueView::String(key)) => Some(obj.has_own_property_js(key)),
        Some(crate::ValueView::Number(n))
            if n.is_finite() && n.trunc() == n && (0.0..=u32::MAX as f64).contains(&n) =>
        {
            let mut n_u32 = n as u32;
            let mut buf = [0u8; 10];
            let mut i = buf.len();
            loop {
                i -= 1;
                buf[i] = b'0' + (n_u32 % 10) as u8;
                n_u32 /= 10;
                if n_u32 == 0 {
                    break;
                }
            }
            let key = std::str::from_utf8(&buf[i..]).expect("ASCII digits");
            Some(obj.has_own_property(key))
        }
        _ => None,
    }
}

#[inline(always)]
fn format_to_string_tag(custom: Option<&JsString>, default_bracketed: &'static str) -> Value {
    match custom {
        Some(tag) => {
            let mut builder = crate::value::JsStringBuilder::with_capacity(9 + tag.len_units());
            builder.push_str("[object ");
            builder.push_js_string(tag);
            builder.push_ascii_byte(b']');
            Value::string(builder.finish())
        }
        None => Value::string(JsString::from(default_bracketed)),
    }
}

/// Evaluates `Object.prototype.toString` without VM re-entry.
///
/// Bails (`None`) on any `Proxy`, module namespace exotic, typed-array exotic,
/// accessor `Symbol.toStringTag`, mutated primitive prototype chain, or
/// excessive chain depth so the slow path runs any traps or getters.
fn fast_object_prototype_to_string(this_val: &Value, realm: &Realm) -> Option<Value> {
    match this_val.view() {
        crate::ValueView::Undefined => {
            return Some(Value::string(JsString::from("[object Undefined]")));
        }
        crate::ValueView::Null => {
            return Some(Value::string(JsString::from("[object Null]")));
        }
        crate::ValueView::Proxy(_) => return None,
        _ => {}
    }

    let tag_sym = crate::symbol::realm_to_string_tag_symbol(realm)?;
    let (mut default_tag, mut check_proto_arguments, mut proto) = match this_val.view() {
        crate::ValueView::Object(obj) => {
            if obj.is_module_namespace_exotic() || obj.blocks_inline_object_props() {
                return None;
            }
            if obj.is_symbol_primitive() {
                let sym_proto =
                    realm.primitive_prototype(crate::context::PrimitiveIntrinsic::Symbol)?;
                let obj_proto = realm.object_prototype()?;
                if !matches!(
                    sym_proto.prototype_slot(),
                    Some(crate::Prototype::Object(p)) if p.ptr_eq(&obj_proto)
                ) {
                    return None;
                }
                (
                    "[object Object]",
                    false,
                    Some(crate::Prototype::Object(sym_proto)),
                )
            } else {
                let (tag, check_args) = obj.fast_builtin_to_string_tag();
                if let Some(prop) = obj.own_symbol_property(&tag_sym) {
                    if prop.is_accessor() {
                        return None;
                    }
                    let effective_default = if check_args
                        && prop.value.as_js_string().is_none()
                        && obj.to_string_tag().as_deref() == Some("Arguments")
                    {
                        "[object Arguments]"
                    } else {
                        tag
                    };
                    return Some(format_to_string_tag(
                        prop.value.as_js_string(),
                        effective_default,
                    ));
                }
                (tag, check_args, obj.prototype_slot())
            }
        }
        crate::ValueView::Array(arr) => {
            if let Some(prop) = arr.own_symbol_property(&tag_sym) {
                if prop.is_accessor() {
                    return None;
                }
                return Some(format_to_string_tag(
                    prop.value.as_js_string(),
                    "[object Array]",
                ));
            }
            let p = match arr.prototype_slot_override() {
                Some(slot) => slot,
                None => realm.array_prototype().map(crate::Prototype::Object),
            };
            ("[object Array]", false, p)
        }
        crate::ValueView::Function(func) => {
            if let Some(prop) = func.own_symbol_property(&tag_sym) {
                if prop.is_accessor() {
                    return None;
                }
                return Some(format_to_string_tag(
                    prop.value.as_js_string(),
                    "[object Function]",
                ));
            }
            let p = match func.internal_prototype_slot() {
                Some(slot) => slot,
                None => realm.function_prototype(),
            };
            ("[object Function]", false, p)
        }
        crate::ValueView::Map(map) => {
            let obj = map.object();
            if obj.is_module_namespace_exotic() || obj.is_typed_array_exotic() {
                return None;
            }
            if let Some(prop) = obj.own_symbol_property(&tag_sym) {
                if prop.is_accessor() {
                    return None;
                }
                return Some(format_to_string_tag(
                    prop.value.as_js_string(),
                    "[object Object]",
                ));
            }
            ("[object Object]", false, obj.prototype_slot())
        }
        crate::ValueView::Set(set) => {
            let obj = set.object();
            if obj.is_module_namespace_exotic() || obj.is_typed_array_exotic() {
                return None;
            }
            if let Some(prop) = obj.own_symbol_property(&tag_sym) {
                if prop.is_accessor() {
                    return None;
                }
                return Some(format_to_string_tag(
                    prop.value.as_js_string(),
                    "[object Object]",
                ));
            }
            ("[object Object]", false, obj.prototype_slot())
        }
        crate::ValueView::String(_) => {
            let prim_proto =
                realm.primitive_prototype(crate::context::PrimitiveIntrinsic::String)?;
            let obj_proto = realm.object_prototype()?;
            if !matches!(
                prim_proto.prototype_slot(),
                Some(crate::Prototype::Object(p)) if p.ptr_eq(&obj_proto)
            ) {
                return None;
            }
            (
                "[object String]",
                false,
                Some(crate::Prototype::Object(prim_proto)),
            )
        }
        crate::ValueView::Number(_) => {
            let prim_proto =
                realm.primitive_prototype(crate::context::PrimitiveIntrinsic::Number)?;
            let obj_proto = realm.object_prototype()?;
            if !matches!(
                prim_proto.prototype_slot(),
                Some(crate::Prototype::Object(p)) if p.ptr_eq(&obj_proto)
            ) {
                return None;
            }
            (
                "[object Number]",
                false,
                Some(crate::Prototype::Object(prim_proto)),
            )
        }
        crate::ValueView::Boolean(_) => {
            let prim_proto =
                realm.primitive_prototype(crate::context::PrimitiveIntrinsic::Boolean)?;
            let obj_proto = realm.object_prototype()?;
            if !matches!(
                prim_proto.prototype_slot(),
                Some(crate::Prototype::Object(p)) if p.ptr_eq(&obj_proto)
            ) {
                return None;
            }
            (
                "[object Boolean]",
                false,
                Some(crate::Prototype::Object(prim_proto)),
            )
        }
        crate::ValueView::BigInt(_) => {
            let prim_proto =
                realm.primitive_prototype(crate::context::PrimitiveIntrinsic::BigInt)?;
            let obj_proto = realm.object_prototype()?;
            if !matches!(
                prim_proto.prototype_slot(),
                Some(crate::Prototype::Object(p)) if p.ptr_eq(&obj_proto)
            ) {
                return None;
            }
            (
                "[object Object]",
                false,
                Some(crate::Prototype::Object(prim_proto)),
            )
        }
        crate::ValueView::Undefined | crate::ValueView::Null | crate::ValueView::Proxy(_) => {
            unreachable!("handled above")
        }
    };

    let mut custom_tag: Option<Option<JsString>> = None;
    for _ in 0..64 {
        let Some(current) = proto else {
            return Some(format_to_string_tag(
                custom_tag.as_ref().and_then(Option::as_ref),
                default_tag,
            ));
        };
        match current {
            crate::Prototype::Proxy(_) => return None,
            crate::Prototype::Object(obj) => {
                if obj.is_module_namespace_exotic()
                    || obj.blocks_inline_object_props()
                    || obj.is_symbol_primitive()
                {
                    return None;
                }
                if check_proto_arguments && let Some(is_args) = obj.own_to_string_tag_is_arguments()
                {
                    if is_args {
                        default_tag = "[object Arguments]";
                    }
                    check_proto_arguments = false;
                }
                if custom_tag.is_none()
                    && let Some(prop) = obj.own_symbol_property(&tag_sym)
                {
                    if prop.is_accessor() {
                        return None;
                    }
                    let tag_val = prop.value.as_js_string().cloned();
                    if tag_val.is_some() || !check_proto_arguments {
                        return Some(format_to_string_tag(tag_val.as_ref(), default_tag));
                    }
                    custom_tag = Some(None);
                }
                proto = obj.prototype_slot();
            }
            crate::Prototype::Map(map) => {
                proto = Some(crate::Prototype::Object(map.object()));
            }
            crate::Prototype::Set(set) => {
                proto = Some(crate::Prototype::Object(set.object()));
            }
            crate::Prototype::Array(arr) => {
                check_proto_arguments = false;
                let arr_ref = arr.array_ref();
                if custom_tag.is_none()
                    && let Some(prop) = arr_ref.own_symbol_property(&tag_sym)
                {
                    if prop.is_accessor() {
                        return None;
                    }
                    return Some(format_to_string_tag(prop.value.as_js_string(), default_tag));
                }
                proto = match arr_ref.prototype_slot_override() {
                    Some(slot) => slot,
                    None => realm.array_prototype().map(crate::Prototype::Object),
                };
            }
            crate::Prototype::Function(func) => {
                check_proto_arguments = false;
                if custom_tag.is_none()
                    && let Some(prop) = func.own_symbol_property(&tag_sym)
                {
                    if prop.is_accessor() {
                        return None;
                    }
                    return Some(format_to_string_tag(prop.value.as_js_string(), default_tag));
                }
                proto = match func.internal_prototype_slot() {
                    Some(slot) => slot,
                    None => realm.function_prototype(),
                };
            }
        }
    }
    None
}

#[inline(always)]
fn fast_slice_index(length: usize, value: Option<&Value>, default: usize) -> Option<usize> {
    match value.as_ref().map(|v| v.view()) {
        None | Some(crate::ValueView::Undefined) => Some(default),
        Some(crate::ValueView::Number(n)) if n.is_nan() => Some(0),
        Some(crate::ValueView::Number(n)) => {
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
    match value.as_ref().map(|v| v.view()) {
        None | Some(crate::ValueView::Undefined) => Some(default),
        Some(crate::ValueView::Number(n)) if n.is_nan() || n <= 0.0 => Some(0),
        Some(crate::ValueView::Number(n)) => Some(n.trunc().min(length as f64) as usize),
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
            Ok(Value::string(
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
            Ok(Value::string(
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
            Ok(Value::string(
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
            Ok(Value::string("2:6:2:-1:10:-1:true:true:true".into()))
        );
    }

    #[test]
    fn fast_array_string_number_and_object_predicates_match_spec_edge_cases() {
        assert_eq!(
            eval(
                "const dense = [10, NaN, -0, 30, 10];\
                 const holey = [1, , 3];\
                 Object.defineProperty(Array.prototype, '1', { value: 99, configurable: true });\
                 const holeHas99 = holey.includes(99);\
                 const holeIdx99 = holey.indexOf(99);\
                 delete Array.prototype[1];\
                 Object.defineProperty(Array.prototype, '1', { value: undefined, configurable: true });\
                 const holeUndefInc = [1, , 3].includes(undefined);\
                 delete Array.prototype[1];\
                 let rxErr = false;\
                 try { 'abc'.startsWith(/a/); } catch (e) { rxErr = e instanceof TypeError; }\
                 const rev = Proxy.revocable([], {});\
                 const proxyIsArr = Array.isArray(rev.proxy);\
                 rev.revoke();\
                 let revErr = false;\
                 try { Array.isArray(rev.proxy); } catch (e) { revErr = e instanceof TypeError; }\
                 let speciesLog = 0;\
                 const spArr = [1, 2, 3];\
                 spArr.constructor = { [Symbol.species]: function(n) { speciesLog = n; return new Array(n); } };\
                 const spOut = spArr.slice(1);\
                 const plainSlice = dense.slice(1, 4);\
                 const obj = { own: 1 };\
                 [\
                     Array.isArray(dense),\
                     Array.isArray({}),\
                     proxyIsArr,\
                     revErr,\
                     dense.at(-2),\
                     dense.at(99) === undefined,\
                     [].at(NaN) === undefined,\
                     dense.indexOf(NaN),\
                     dense.includes(NaN),\
                     dense.indexOf(+0),\
                     dense.includes(+0),\
                     dense.lastIndexOf(10),\
                     dense.lastIndexOf(10, undefined),\
                     dense.lastIndexOf(10, -2),\
                     holeHas99,\
                     holeIdx99,\
                     holeUndefInc,\
                     speciesLog,\
                     spOut.join(','),\
                     plainSlice.length,\
                     'hello world'.startsWith('world', 6),\
                     'hello world'.endsWith('hello', 5),\
                     'hello world'.includes('lo wo'),\
                     '😀'.codePointAt(0),\
                     'abc'.at(-1),\
                     rxErr,\
                     Number.isInteger(42),\
                     Number.isInteger(42.5),\
                     Number.isInteger('42'),\
                     Number.isSafeInteger(9007199254740991),\
                     Number.isSafeInteger(9007199254740992),\
                     Number.isNaN(NaN),\
                     Number.isNaN('NaN'),\
                     isNaN(),\
                     isFinite(12),\
                     Object.is(-0, +0),\
                     Object.is(NaN, NaN),\
                     obj.hasOwnProperty('own'),\
                     obj.hasOwnProperty('toString'),\
                     Object.hasOwn(obj, 'own'),\
                     Object.hasOwn(obj, 'toString')\
                 ].join(':');"
            ),
            Ok(Value::string(
                "true:false:true:true:30:true:true:-1:true:2:true:4:0:0:true:1:true:2:2,3:3:true:true:true:128512:c:true:true:false:false:true:false:true:false:true:true:false:true:true:false:true:false"
                    .into()
            ))
        );
    }

    #[test]
    fn fast_regexp_test_object_create_trim_boolean_and_frozen_preserve_semantics() {
        assert_eq!(
            eval(
                r#"
                function inner() {
                    const re = /ab/g;
                    const t1 = re.test("xxabxxab");
                    const li1 = re.lastIndex;
                    const t2 = re.test("xxabxxab");
                    const li2 = re.lastIndex;
                    const t3 = re.test("xxabxxab");
                    const li3 = re.lastIndex;
                    const ro = /a/g;
                    Object.defineProperty(ro, "lastIndex", { value: 0, writable: false });
                    let roErr = false;
                    try { ro.test("a"); } catch (e) { roErr = e instanceof TypeError; }
                    const base = { k: 9 };
                    const c1 = Object.create(base);
                    const c0 = Object.create(null);
                    let primErr = false;
                    try { Object.create(123); } catch (e) { primErr = e instanceof TypeError; }
                    const fr = Object.freeze({ a: 1 });
                    const unfr = { a: 1 };
                    const trim = " \t hi \n ".trim();
                    const ts = "  hi  ".trimStart();
                    const te = "  hi  ".trimEnd();
                    const sv = "ok".valueOf() + "ok".toString();
                    const b = Boolean(0) + ":" + Boolean("x") + ":" + Boolean();
                    const nowOk = typeof Date.now() === "number" && Date.now() > 0;
                    return [
                        t1, li1, t2, li2, t3, li3, roErr,
                        c1.k, Object.getPrototypeOf(c0) === null, primErr,
                        Object.isFrozen(fr), Object.isFrozen(unfr), Object.isFrozen(42),
                        trim, ts, te, sv, b, nowOk
                    ].join("|");
                }
                inner();
                "#
            ),
            Ok(Value::string(
                "true|4|true|8|false|0|true|9|true|true|true|false|true|hi|hi  |  hi|okok|false:true:false|true"
                    .into()
            ))
        );
    }

    #[test]
    fn fast_function_prototype_call_forwards_whitelisted_natives_and_bails_safely() {
        assert_eq!(
            eval(
                r#"
                function run() {
                    const hasOwn = Object.prototype.hasOwnProperty;
                    const toStr = Object.prototype.toString;
                    const slice = Array.prototype.slice;
                    const push = Array.prototype.push;
                    const obj = { a: 1, 0: "zero", 42: "ans" };
                    const arr = [10, 20];
                    const pushedLen = push.call(arr, 30, 40);
                    const sliced = slice.call(arr, 1, 3).join(",");

                    // Bound target must bail to slow path and honor bound this/args.
                    const boundHasOwn = hasOwn.bind(obj, "a");
                    const boundRes = boundHasOwn.call({ a: 2 }, "missing");

                    // JS function target must bail to slow path.
                    function jsFn(x) { return this.v + x; }
                    const jsRes = jsFn.call({ v: 7 }, 5);

                    // Class constructor target must throw TypeError.
                    class C {}
                    let classErr = false;
                    try { C.call({}); } catch (e) { classErr = e instanceof TypeError; }

                    // Proxy callable and revoked proxy must bail to slow path.
                    let proxyCalls = 0;
                    const p = new Proxy(hasOwn, {
                        apply(target, thisArg, args) {
                            proxyCalls += 1;
                            return target.apply(thisArg, args);
                        }
                    });
                    const proxyRes = p.call(obj, "a");
                    const rev = Proxy.revocable(hasOwn, {});
                    rev.revoke();
                    let revErr = false;
                    try { rev.proxy.call(obj, "a"); } catch (e) { revErr = e instanceof TypeError; }

                    // Non-callable target must throw TypeError.
                    let nonCallErr = false;
                    try { Function.prototype.call.call(42, {}); } catch (e) { nonCallErr = e instanceof TypeError; }

                    // Nested Function.prototype.call.call must bail and still succeed.
                    const nested = Function.prototype.call.call(hasOwn, obj, "a");

                    // Zero-arg call passes undefined as thisArg.
                    const zeroArg = toStr.call();

                    // Push on non-array via .call must bail and handle object length.
                    const arrayLike = { 0: "x", length: 1 };
                    const likeLen = push.call(arrayLike, "y");

                    return [
                        hasOwn.call(obj, "a"),
                        hasOwn.call(obj, "toString"),
                        hasOwn.call(obj, 0),
                        hasOwn.call(obj, -0),
                        hasOwn.call(obj, 42),
                        hasOwn.call(obj, 99),
                        Object.hasOwn(obj, 42),
                        Object.hasOwn(obj, 99),
                        toStr.call(obj),
                        toStr.call(arr),
                        pushedLen,
                        sliced,
                        boundRes,
                        jsRes,
                        classErr,
                        proxyRes,
                        proxyCalls,
                        revErr,
                        nonCallErr,
                        nested,
                        zeroArg,
                        likeLen,
                        arrayLike[1]
                    ].join("|");
                }
                run();
                "#
            ),
            Ok(Value::string(
                "true|false|true|true|true|false|true|false|[object Object]|[object Array]|4|20,30|true|12|true|true|1|true|true|true|[object Undefined]|2|y"
                    .into()
            ))
        );
    }

    #[test]
    fn fast_object_prototype_to_string_handles_tags_exotics_and_proxy_chains() {
        assert_eq!(
            eval(
                r#"
                function run() {
                    const toStr = Object.prototype.toString;
                    function makeArgs() { return arguments; }
                    const argsObj = makeArgs(1, 2);
                    const subArgs = Object.create(argsObj);
                    const customOwn = { [Symbol.toStringTag]: "CustomOwn" };
                    const customProto = { [Symbol.toStringTag]: "CustomProto" };
                    const customInh = Object.create(customProto);
                    const shadowNonStr = Object.create(customProto);
                    shadowNonStr[Symbol.toStringTag] = 123;
                    const shadowArgs = Object.create(argsObj);
                    shadowArgs[Symbol.toStringTag] = 123;

                    // Getter on own and prototype must execute side effects.
                    let getterHits = 0;
                    const ownGetter = {};
                    Object.defineProperty(ownGetter, Symbol.toStringTag, {
                        get() { getterHits += 1; return "OwnGet"; }
                    });
                    const protoGetter = {};
                    Object.defineProperty(protoGetter, Symbol.toStringTag, {
                        get() { getterHits += 10; return "ProtoGet"; }
                    });
                    const inhGetter = Object.create(protoGetter);

                    // Proxy receiver and Proxy in prototype chain must invoke traps.
                    let proxyTrapHits = 0;
                    const proxyRecv = new Proxy({}, {
                        get(t, k, r) {
                            if (k === Symbol.toStringTag) { proxyTrapHits += 1; return "ProxyRecv"; }
                            return Reflect.get(t, k, r);
                        }
                    });
                    const proxyProto = new Proxy({}, {
                        get(t, k, r) {
                            if (k === Symbol.toStringTag) { proxyTrapHits += 10; return "ProxyProto"; }
                            return Reflect.get(t, k, r);
                        }
                    });
                    const inhProxy = Object.create(proxyProto);

                    // Revoked proxy receiver and prototype must throw TypeError.
                    const rev = Proxy.revocable({}, {});
                    rev.revoke();
                    let revRecvErr = false;
                    try { toStr.call(rev.proxy); } catch (e) { revRecvErr = e instanceof TypeError; }
                    const inhRev = Object.create(rev.proxy);
                    let revProtoErr = false;
                    try { toStr.call(inhRev); } catch (e) { revProtoErr = e instanceof TypeError; }

                    // TypedArray receiver and prototype must bail cleanly.
                    const ta = new Uint8Array(2);
                    const subTa = Object.create(ta);

                    return [
                        toStr.call(undefined),
                        toStr.call(null),
                        toStr.call(true),
                        toStr.call(42),
                        toStr.call("abc"),
                        toStr.call(Symbol("s")),
                        toStr.call(1n),
                        toStr.call({}),
                        toStr.call(Object.create(null)),
                        toStr.call([1]),
                        toStr.call(Array.prototype),
                        toStr.call(function () {}),
                        toStr.call(new Date(0)),
                        toStr.call(/a/),
                        toStr.call(new Error("e")),
                        toStr.call(argsObj),
                        toStr.call(subArgs),
                        toStr.call(new Map()),
                        toStr.call(new Set()),
                        toStr.call(new Boolean(false)),
                        toStr.call(new Number(1)),
                        toStr.call(new String("x")),
                        toStr.call(Object(1n)),
                        toStr.call(Object(Symbol("b"))),
                        toStr.call(customOwn),
                        toStr.call(customInh),
                        toStr.call(shadowNonStr),
                        toStr.call(shadowArgs),
                        toStr.call(ownGetter),
                        toStr.call(inhGetter),
                        getterHits,
                        toStr.call(proxyRecv),
                        toStr.call(inhProxy),
                        proxyTrapHits,
                        revRecvErr,
                        revProtoErr,
                        toStr.call(ta),
                        toStr.call(subTa)
                    ].join("|");
                }
                run();
                "#
            ),
            Ok(Value::string(
                "[object Undefined]|[object Null]|[object Boolean]|[object Number]|[object String]|[object Symbol]|[object BigInt]|[object Object]|[object Object]|[object Array]|[object Array]|[object Function]|[object Date]|[object RegExp]|[object Error]|[object Arguments]|[object Arguments]|[object Map]|[object Set]|[object Boolean]|[object Number]|[object String]|[object BigInt]|[object Symbol]|[object CustomOwn]|[object CustomProto]|[object Object]|[object Arguments]|[object OwnGet]|[object ProtoGet]|11|[object ProxyRecv]|[object ProxyProto]|11|true|true|[object Uint8Array]|[object Object]"
                    .into()
            ))
        );
    }

    #[test]
    fn fast_object_prototype_to_string_bails_on_module_namespace_and_typed_array_in_chain() {
        let runtime = crate::Runtime::new();
        let realm_handle = runtime.create_realm();
        let realm = realm_handle.raw_realm_for_test();
        let atoms = realm.atoms();

        // Module namespace exotic as receiver and in prototype chain must bail (None).
        let ns = crate::ObjectRef::new(std::collections::HashMap::new(), atoms);
        ns.mark_module_namespace_exotic();
        assert!(
            super::fast_object_prototype_to_string(&Value::object(ns.clone()), realm).is_none()
        );
        let sub_ns =
            crate::ObjectRef::with_prototype(std::collections::HashMap::new(), Some(ns), atoms);
        assert!(super::fast_object_prototype_to_string(&Value::object(sub_ns), realm).is_none());

        // TypedArray exotic as receiver and in prototype chain must bail (None).
        let ta_val = realm_handle
            .eval("new Uint8Array(2);")
            .expect("Uint8Array should construct");
        assert!(super::fast_object_prototype_to_string(&ta_val, realm).is_none());
        let ta_obj = ta_val.as_object().expect("Uint8Array is an object").clone();
        let sub_ta =
            crate::ObjectRef::with_prototype(std::collections::HashMap::new(), Some(ta_obj), atoms);
        assert!(super::fast_object_prototype_to_string(&Value::object(sub_ta), realm).is_none());

        // Cross-realm direct admission and Function.prototype.call forwarding must bail (None).
        let other_realm = runtime.create_realm();
        let other_has_own = other_realm
            .eval("Object.prototype.hasOwnProperty")
            .expect("other realm hasOwnProperty");
        let other_has_own_fn = other_has_own.as_function().expect("native function");
        assert!(super::admit_fast_native_callee(other_has_own_fn, realm).is_none());

        let call_val = realm_handle
            .eval("Function.prototype.call")
            .expect("same-realm Function.prototype.call");
        let call_fn = call_val.as_function().expect("native function");
        let admitted_call = super::admit_fast_native_callee(call_fn, realm)
            .expect("same-realm Function.prototype.call should be admitted");
        let obj = realm_handle.eval("({ k: 1 })").expect("object literal");
        let mut args = [obj, Value::string("k".into())];
        assert!(
            super::eval_fast_native_in_place(admitted_call, realm, &other_has_own, &mut args)
                .is_none()
        );
    }

    #[test]
    fn cross_realm_object_prototype_to_string_matches_direct_call_and_reflect() {
        let runtime = crate::Runtime::new();
        let realm_handle = runtime.create_realm();
        let other_realm = runtime.create_realm();
        realm_handle.define_global("other", other_realm.global_this());

        // Direct admission of another realm's Object.prototype.toString must bail (None).
        let other_to_string = other_realm
            .eval("Object.prototype.toString")
            .expect("other realm Object.prototype.toString");
        assert!(
            super::admit_fast_native_callee(
                other_to_string.as_function().expect("native function"),
                realm_handle.raw_realm_for_test(),
            )
            .is_none()
        );

        let result = realm_handle
            .eval(
                r#"
                Object.defineProperty(other.Number.prototype, Symbol.toStringTag, {
                    value: "OTHERNUM",
                    configurable: true,
                });
                Number.prototype.ts = other.Object.prototype.toString;
                function directCall() { return (1).ts(); }
                function dotCall() { return other.Object.prototype.toString.call(1); }
                function reflectCall() { return Reflect.apply(other.Object.prototype.toString, 1, []); }
                [directCall(), dotCall(), reflectCall()].join("|");
                "#,
            )
            .expect("cross-realm toString evaluation should succeed");
        assert_eq!(
            result,
            Value::string("[object OTHERNUM]|[object OTHERNUM]|[object OTHERNUM]".into())
        );
    }

    #[test]
    fn cross_realm_array_is_array_matches_direct_call_and_reflect() {
        let runtime = crate::Runtime::new();
        let realm_handle = runtime.create_realm();
        let other_realm = runtime.create_realm();
        realm_handle.define_global("other", other_realm.global_this());

        // Borrowed-args direct route must also bail (None) on cross-realm Array.isArray.
        let other_is_array = other_realm
            .eval("Array.isArray")
            .expect("other realm Array.isArray");
        let other_arr_proto = other_realm
            .eval("Array.prototype")
            .expect("other realm Array.prototype");
        let mut borrowed_args = [other_arr_proto];
        assert!(
            super::try_fast_native_borrowed_args_values(
                realm_handle.raw_realm_for_test(),
                other_is_array.as_function().expect("native function"),
                &mut borrowed_args,
            )
            .is_none()
        );

        let result = realm_handle
            .eval(
                r#"
                function directMethod() { return other.Array.isArray(other.Array.prototype); }
                function directLocal() {
                    const isArr = other.Array.isArray;
                    return isArr(other.Array.prototype);
                }
                function dotCall() { return other.Array.isArray.call(undefined, other.Array.prototype); }
                function reflectCall() { return Reflect.apply(other.Array.isArray, undefined, [other.Array.prototype]); }
                [directMethod(), directLocal(), dotCall(), reflectCall()].join("|");
                "#,
            )
            .expect("cross-realm Array.isArray evaluation should succeed");
        assert_eq!(result, Value::string("true|true|true|true".into()));
    }

    #[test]
    fn fast_locale_compare_to_upper_case_and_date_utc_match_spec_edge_cases() {
        assert_eq!(
            eval(
                r#"
                function run() {
                    let coerced = 0;
                    const lcObj = "b".localeCompare({ toString() { coerced += 1; return "a"; } });
                    const lcUndef = "undefined".localeCompare();
                    const lcUndefExplicit = "a".localeCompare(undefined);
                    const lcUtf = "é".localeCompare("e\u0301");
                    let lcNullErr = false;
                    try { String.prototype.localeCompare.call(null, "a"); } catch (e) { lcNullErr = e instanceof TypeError; }

                    const upAscii = "aBc123!".toUpperCase();
                    const upSame = "ABC".toUpperCase();
                    const upUnicode = "straße".toUpperCase();
                    const upObj = String.prototype.toUpperCase.call({ toString() { coerced += 10; return "hi"; } });
                    let upNullErr = false;
                    try { String.prototype.toUpperCase.call(undefined); } catch (e) { upNullErr = e instanceof TypeError; }

                    // Date.UTC: 0 args, 1 arg, two-digit years, coercion order, extra 8th arg not coerced, time clip.
                    let utcThrow = false;
                    try {
                        Date.UTC(undefined, { valueOf() { coerced += 100; throw new RangeError("boom"); } });
                    } catch (e) {
                        utcThrow = e instanceof RangeError;
                    }
                    let extraCoerced = false;
                    const utc7 = Date.UTC(2020, 0, 2, 3, 4, 5, 6, { valueOf() { extraCoerced = true; return 0; } });
                    const utcYear0 = Date.UTC(0, 0, 1);
                    const utcYear99 = Date.UTC(99, 0, 1);
                    const utcYear1970 = 1 / Date.UTC(1970, 0, 1, 0, 0, 0, -0);
                    const utcClip = Number.isNaN(Date.UTC(300000, 0, 1));
                    const utcEmpty = Number.isNaN(Date.UTC());
                    const utcUndefMonth = Number.isNaN(Date.UTC(2020, undefined));
                    const utcOneArg = Date.UTC(1970);

                    return [
                        "a".localeCompare("b"),
                        "b".localeCompare("b"),
                        "c".localeCompare("b"),
                        lcObj,
                        lcUndef,
                        lcUndefExplicit,
                        lcUtf,
                        lcNullErr,
                        upAscii,
                        upSame,
                        upUnicode,
                        upObj,
                        upNullErr,
                        utcThrow,
                        extraCoerced,
                        utc7,
                        utcYear0,
                        utcYear99,
                        utcYear1970,
                        utcClip,
                        utcEmpty,
                        utcUndefMonth,
                        utcOneArg,
                        coerced
                    ].join("|");
                }
                run();
                "#
            ),
            Ok(Value::string(
                "-1|0|1|1|0|-1|0|true|ABC123!|ABC|STRASSE|HI|true|true|false|1577934245006|-2208988800000|915148800000|Infinity|true|true|true|0|111"
                    .into()
            ))
        );
    }
}
