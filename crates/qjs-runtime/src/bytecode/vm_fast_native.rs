//! Zero-copy in-place native call fast paths for `Vm::dispatch`.
//!
//! Pure and dense callback-free native builtins borrow `this` and the caller's
//! contiguous argument register slice directly in place, avoiding stack buffer
//! copies, `Vec<Value>` allocations, `Context` setup, and frame-exit overhead.

use crate::function::Realm;
use crate::{JsString, NativeFunction, Value};

use super::frame_bank::store_slot;
use super::vm::Vm;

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
        if func.bound.is_some() || func.is_class_constructor || func.native_entry.is_none() {
            return false;
        }
        let Some(native) = func.native else {
            return false;
        };
        let this_val: &Value = match this_reg {
            Some(r) => &head[r as usize],
            None => const { &Value::undefined() },
        };
        let Some(result) = eval_fast_native_in_place(native, realm, this_val, args) else {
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
    if func.bound.is_some() || func.is_class_constructor || func.native_entry.is_none() {
        return None;
    }
    let native = func.native?;
    let result = eval_fast_native_in_place(native, realm, const { &Value::undefined() }, args)?;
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
        if func.bound.is_some() || func.is_class_constructor || func.native_entry.is_none() {
            return false;
        }
        let Some(native) = func.native else {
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
            native,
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

#[inline(never)]
fn eval_fast_native_in_place(
    native: NativeFunction,
    realm: &Realm,
    this_val: &Value,
    args: &mut [Value],
) -> Option<Value> {
    if native == NativeFunction::FunctionPrototypeCall {
        return fast_function_prototype_call(realm, this_val, args);
    }
    eval_fast_native_core(native, realm, this_val, args)
}

#[cold]
#[inline(never)]
fn fast_function_prototype_call(
    realm: &Realm,
    this_val: &Value,
    args: &mut [Value],
) -> Option<Value> {
    let func = this_val.as_function()?;
    if func.bound.is_some() || func.is_class_constructor || func.native_entry.is_none() {
        return None;
    }
    let inner = func.native?;
    if inner == NativeFunction::FunctionPrototypeCall {
        return None;
    }
    let inner_realm = func.realm().unwrap_or(realm);
    let (call_this, call_args): (&Value, &mut [Value]) = match args.split_first_mut() {
        Some((call_this, call_args)) => (call_this, call_args),
        None => (const { &Value::undefined() }, &mut []),
    };
    if inner == NativeFunction::ObjectPrototypeToString {
        return fast_object_prototype_to_string(inner_realm, call_this, true);
    }
    eval_fast_native_core(inner, inner_realm, call_this, call_args)
}

#[inline(never)]
fn eval_fast_native_core(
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
                    if !crate::symbol::is_symbol_primitive(prototype) =>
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
                    && !crate::typed_array::is_typed_array_object(object) =>
            {
                Some(Value::boolean(object.is_frozen()))
            }
            Some(crate::ValueView::Map(map)) => Some(Value::boolean(map.object().is_frozen())),
            Some(crate::ValueView::Set(set)) => Some(Value::boolean(set.object().is_frozen())),
            Some(crate::ValueView::Array(elements)) => Some(Value::boolean(elements.is_frozen())),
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
        NativeFunction::ObjectPrototypeHasOwnProperty => {
            let obj = this_val.as_object()?;
            if obj.is_module_namespace_exotic()
                || obj.is_typed_array_exotic()
                || crate::symbol::is_symbol_primitive(obj)
            {
                return None;
            }
            let key = args.first().and_then(crate::Value::as_js_string)?;
            Some(Value::boolean(obj.has_own_property_js(key)))
        }
        NativeFunction::ObjectPrototypeToString => {
            fast_object_prototype_to_string(realm, this_val, false)
        }
        NativeFunction::ObjectHasOwn => {
            let obj = args.first().and_then(crate::Value::as_object)?;
            if obj.is_module_namespace_exotic()
                || obj.is_typed_array_exotic()
                || crate::symbol::is_symbol_primitive(obj)
            {
                return None;
            }
            let key = args.get(1).and_then(crate::Value::as_js_string)?;
            Some(Value::boolean(obj.has_own_property_js(key)))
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
            matches!(this_val.view(), crate::ValueView::Object(_))
                .then(|| crate::date::native_date_prototype_get_utc_date(this_val.clone()).ok())?
        }
        NativeFunction::DatePrototypeGetUtcDay => {
            matches!(this_val.view(), crate::ValueView::Object(_))
                .then(|| crate::date::native_date_prototype_get_utc_day(this_val.clone()).ok())?
        }
        NativeFunction::DatePrototypeGetUtcFullYear => {
            matches!(this_val.view(), crate::ValueView::Object(_)).then(|| {
                crate::date::native_date_prototype_get_utc_full_year(this_val.clone()).ok()
            })?
        }
        NativeFunction::DatePrototypeGetUtcHours => {
            matches!(this_val.view(), crate::ValueView::Object(_))
                .then(|| crate::date::native_date_prototype_get_utc_hours(this_val.clone()).ok())?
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
            matches!(this_val.view(), crate::ValueView::Object(_))
                .then(|| crate::date::native_date_prototype_get_utc_month(this_val.clone()).ok())?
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
    }
}

enum ToStringTagWalk {
    UseDefault,
    Custom(JsString),
    Fallback,
}

#[inline]
fn inspect_to_string_tag_prop(prop: crate::Property) -> ToStringTagWalk {
    if prop.is_accessor() {
        return ToStringTagWalk::Fallback;
    }
    match prop.value.as_js_string() {
        Some(tag) => ToStringTagWalk::Custom(tag.clone()),
        None => ToStringTagWalk::UseDefault,
    }
}

/// Walks the entire prototype chain from `start` looking for `@@toStringTag`.
/// Any accessor, Proxy, or exotic object anywhere on the chain returns
/// `ToStringTagWalk::Fallback` so the full native runs with observable traps.
fn walk_to_string_tag_chain(
    start: crate::Prototype,
    tag_sym: &crate::ObjectRef,
) -> ToStringTagWalk {
    let mut cur = Some(start);
    for _ in 0..64 {
        let Some(node) = cur else {
            return ToStringTagWalk::UseDefault;
        };
        match node {
            crate::Prototype::Proxy(_) => return ToStringTagWalk::Fallback,
            crate::Prototype::Object(obj) => {
                if obj.is_module_namespace_exotic()
                    || obj.is_typed_array_exotic()
                    || crate::symbol::is_symbol_primitive(&obj)
                    || obj.is_array_prototype_exotic()
                {
                    return ToStringTagWalk::Fallback;
                }
                if let Some(prop) = obj.own_symbol_property(tag_sym) {
                    return inspect_to_string_tag_prop(prop);
                }
                cur = obj.prototype_slot();
            }
            crate::Prototype::Array(arr) => {
                if let Some(prop) = arr.array_ref().own_symbol_property(tag_sym) {
                    return inspect_to_string_tag_prop(prop);
                }
                cur = arr.effective_prototype_slot();
            }
            crate::Prototype::Function(func) => {
                if let Some(prop) = func.own_symbol_property(tag_sym) {
                    return inspect_to_string_tag_prop(prop);
                }
                cur = func.effective_internal_prototype();
            }
            crate::Prototype::Map(map) => {
                let obj = map.object().clone();
                if let Some(prop) = obj.own_symbol_property(tag_sym) {
                    return inspect_to_string_tag_prop(prop);
                }
                cur = obj.prototype_slot();
            }
            crate::Prototype::Set(set) => {
                let obj = set.object().clone();
                if let Some(prop) = obj.own_symbol_property(tag_sym) {
                    return inspect_to_string_tag_prop(prop);
                }
                cur = obj.prototype_slot();
            }
        }
    }
    ToStringTagWalk::Fallback
}

#[inline(never)]
fn fast_object_prototype_to_string(
    realm: &Realm,
    this_val: &Value,
    callee_realm_verified: bool,
) -> Option<Value> {
    let (default_tag, start) = match this_val.view() {
        crate::ValueView::Undefined => return Some(Value::string("[object Undefined]".into())),
        crate::ValueView::Null => return Some(Value::string("[object Null]".into())),
        crate::ValueView::Number(_) if callee_realm_verified => (
            "[object Number]",
            crate::Prototype::Object(realm.number_prototype_ref()?.clone()),
        ),
        crate::ValueView::String(_) if callee_realm_verified => (
            "[object String]",
            crate::Prototype::Object(realm.string_prototype_ref()?.clone()),
        ),
        crate::ValueView::Boolean(_) if callee_realm_verified => (
            "[object Boolean]",
            crate::Prototype::Object(realm.boolean_prototype_ref()?.clone()),
        ),
        crate::ValueView::Number(_)
        | crate::ValueView::String(_)
        | crate::ValueView::Boolean(_) => {
            return None;
        }
        crate::ValueView::Array(arr) => ("[object Array]", crate::Prototype::array(arr.clone())),
        crate::ValueView::Function(func) => (
            "[object Function]",
            crate::Prototype::Function(func.clone()),
        ),
        crate::ValueView::Map(map) => ("[object Object]", crate::Prototype::Map(map.clone())),
        crate::ValueView::Set(set) => ("[object Object]", crate::Prototype::Set(set.clone())),
        crate::ValueView::Object(obj) => {
            if obj.is_module_namespace_exotic()
                || obj.is_typed_array_exotic()
                || crate::symbol::is_symbol_primitive(obj)
                || obj.is_array_prototype_exotic()
            {
                return None;
            }
            let tag = if crate::boolean::is_boolean_object(obj) {
                "[object Boolean]"
            } else if crate::bigint::is_bigint_object(obj) {
                "[object Object]"
            } else if crate::number::is_number_object(obj) {
                "[object Number]"
            } else if crate::string::is_string_object(obj) {
                "[object String]"
            } else if crate::date::is_date_object(obj) {
                "[object Date]"
            } else if obj.is_regexp_object() {
                "[object RegExp]"
            } else if crate::error::is_error_object(obj) {
                "[object Error]"
            } else if obj.to_string_tag().as_deref() == Some("Arguments") {
                "[object Arguments]"
            } else {
                "[object Object]"
            };
            (tag, crate::Prototype::Object(obj.clone()))
        }
        crate::ValueView::BigInt(_) | crate::ValueView::Proxy(_) => return None,
    };
    let tag_sym = crate::symbol::realm_to_string_tag_symbol_ref(realm)?;
    match walk_to_string_tag_chain(start, tag_sym) {
        ToStringTagWalk::UseDefault => Some(Value::string(default_tag.into())),
        ToStringTagWalk::Custom(tag) => {
            let mut builder = crate::value::JsStringBuilder::with_capacity(9 + tag.len_units());
            builder.push_str("[object ");
            builder.push_js_string(&tag);
            builder.push_ascii_byte(b']');
            Some(Value::string(builder.finish()))
        }
        ToStringTagWalk::Fallback => None,
    }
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
    fn fast_object_to_string_function_call_forwarding_and_number_to_string() {
        assert_eq!(
            eval(
                r#"
                function testAll() {
                    const toStr = Object.prototype.toString;
                    const hasOwn = Object.prototype.hasOwnProperty;
                    let getterCalls = 0;
                    const getterProto = {};
                    Object.defineProperty(getterProto, Symbol.toStringTag, {
                        get() { getterCalls += 1; return "DynTag"; }
                    });
                    const childOfGetter = Object.create(getterProto);
                    const dataProto = { [Symbol.toStringTag]: "DataTag" };
                    const childOfData = Object.create(dataProto);
                    const proxyProto = new Proxy({}, {
                        get(target, prop, recv) {
                            if (prop === Symbol.toStringTag) return "ProxyTag";
                            return Reflect.get(target, prop, recv);
                        }
                    });
                    const childOfProxy = Object.create(proxyProto);
                    const nullArr = [];
                    Object.setPrototypeOf(nullArr, null);
                    let hopNullErr = false;
                    try { hasOwn.call(null, "a"); } catch (e) { hopNullErr = e instanceof TypeError; }
                    let numToStrNullErr = false;
                    try { Number.prototype.toString.call(null); } catch (e) { numToStrNullErr = e instanceof TypeError; }
                    const n = 255;
                    const sliced = Array.prototype.slice.call([10, 20, 30], 1);
                    return [
                        toStr.call(undefined),
                        toStr.call(null),
                        toStr.call(42),
                        toStr.call("s"),
                        toStr.call(true),
                        toStr.call({}),
                        toStr.call([1, 2]),
                        toStr.call(nullArr),
                        toStr.call(function() {}),
                        toStr.call(new Map()),
                        toStr.call(new Set()),
                        toStr.call(new Date(0)),
                        toStr.call(/a/),
                        toStr.call(new Error("e")),
                        toStr.call(arguments),
                        toStr.call(childOfData),
                        toStr.call(childOfGetter),
                        getterCalls,
                        toStr.call(childOfProxy),
                        hasOwn.call({ a: 1 }, "a"),
                        hasOwn.call({ a: 1 }, "toString"),
                        hopNullErr,
                        numToStrNullErr,
                        n.toString(16),
                        (42).toString(),
                        Number.prototype.toString.call(255, 16),
                        sliced.join(",")
                    ].join("|");
                }
                testAll();
                "#
            ),
            Ok(Value::string(
                "[object Undefined]|[object Null]|[object Number]|[object String]|[object Boolean]|[object Object]|[object Array]|[object Array]|[object Function]|[object Map]|[object Set]|[object Date]|[object RegExp]|[object Error]|[object Arguments]|[object DataTag]|[object DynTag]|1|[object ProxyTag]|true|false|true|true|ff|42|ff|20,30"
                    .into()
            ))
        );
    }
}
