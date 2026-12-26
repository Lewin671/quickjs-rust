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
//!    a module-private proof token sealed to `vm_fast_native` and constructed
//!    only by [`admit_fast_native_callee`]). Any cross-realm or realm-less
//!    callee bails (`None`) to the ordinary call path, so a new whitelisted
//!    native needs no further realm reasoning because of this admission check.

use crate::function::Realm;
use crate::{JsString, NativeFunction, Value};

use crate::bytecode::frame_bank::store_slot;
use crate::bytecode::vm::Vm;

#[path = "fast_native_string.rs"]
mod string_ops;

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

/// Keeps `try_fast_native_slice_call_in_regs` out-of-line (matching Q5's x86_64
/// layout) so `Call` and `CallResolved` do not inline ~1,360 B into
/// `run_frame_dispatch::<false>` and evict `regs_ptr` (`%r14`) and `NUMBER_MASK`
/// (`%r15`) to `(%rbp)` on x86_64.
#[inline(never)]
pub(in crate::bytecode) fn try_fast_native_slice_call_in_regs(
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
    if dst != crate::bytecode::reg_code::NO_REG {
        store_slot(&mut regs[dst as usize], result);
    }
    true
}

#[inline]
pub(in crate::bytecode) fn try_fast_native_borrowed_args_values(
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
    pub(in crate::bytecode) fn try_fast_native_slice_call(
        &mut self,
        dst: u16,
        this_reg: Option<u16>,
        callee_reg: u16,
        arg_start: u16,
        argc: usize,
    ) -> bool {
        let storage = &mut self.runtime.active_storage;
        let top = storage.frames.len() - 1;
        let base = storage.frames[top].base as usize;
        let width = usize::from(storage.frames[top].width);
        let flags = storage.frames[top].flags;
        let owner = crate::bytecode::frame_bank::owner_at_in(&storage.owners, top);
        let (before_frame, frame_tail) = storage.registers.split_at_mut(base);
        let prefix = &before_frame[base - crate::bytecode::frame_bank::PREFIX..base];
        let realm = crate::bytecode::vm::frame_access::resolve_frame_realm(
            top == self.boundary_depth,
            flags,
            self.root_env.as_deref(),
            prefix,
            owner,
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
    pub(in crate::bytecode) fn try_fast_native_borrowed_args(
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
                buf[0] = crate::bytecode::vm_bindings::clone_local_value(&regs[arg0_slot as usize]);
            }
            if argc >= 2 {
                buf[1] = crate::bytecode::vm_bindings::clone_local_value(&regs[arg1_slot as usize]);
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
        if dst != crate::bytecode::reg_code::NO_REG {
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
            NativeFunction::FunctionPrototypeBind => fast_function_bind(realm, this_val, args),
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
                Some(Value::number(crate::bytecode::vm_call::math_unary(
                    native, x,
                )?))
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
                crate::bytecode::vm_call::fast_string_from_char_code_primitives(args)?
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
                Some(crate::ValueView::Number(n)) => {
                    Some(Value::number(if n == 0.0 { 0.0 } else { n }))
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
            NativeFunction::StringPrototypeConcat => string_ops::fast_string_concat(this_val, args),
            NativeFunction::StringPrototypeReplace => {
                string_ops::fast_string_replace(this_val, args)
            }
            NativeFunction::StringPrototypeSplit => {
                string_ops::fast_string_split(realm, this_val, args)
            }
            NativeFunction::StringPrototypeRepeat => string_ops::fast_string_repeat(this_val, args),
            NativeFunction::StringPrototypePadStart => {
                string_ops::fast_string_pad(this_val, args, true)
            }
            NativeFunction::StringPrototypePadEnd => {
                string_ops::fast_string_pad(this_val, args, false)
            }
            NativeFunction::StringPrototypeToUpperCase => crate::string::ascii_case(this_val, true),
            NativeFunction::StringPrototypeToLowerCase => {
                crate::string::ascii_case(this_val, false)
            }
            NativeFunction::String => string_ops::fast_string_call(args),
            NativeFunction::Number => fast_number_call(args),
            NativeFunction::NumberPrototypeValueOf => this_val.as_number().map(Value::number),
            NativeFunction::BooleanPrototypeValueOf => this_val.as_boolean().map(Value::boolean),
            NativeFunction::SymbolFor => {
                let key = args.first().and_then(Value::as_js_string)?;
                let registry = realm.symbol_registry()?;
                registry.own_property_js(key).map(|prop| prop.value)
            }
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
                Some(Value::boolean(fast_has_own(this_val, args.first())?))
            }
            NativeFunction::ObjectHasOwn => {
                Some(Value::boolean(fast_has_own(args.first()?, args.get(1))?))
            }
            NativeFunction::ObjectKeys => fast_object_keys(realm, args.first()),
            NativeFunction::Object => fast_object_call(realm, args),
            NativeFunction::Array => fast_array_call(realm, args),
            NativeFunction::ArrayPrototypeReverse => {
                let arr = this_val.as_array()?;
                arr.with_plain_dense_mutation_in_realm(realm, 0, |elements| {
                    if elements.len() >= 2 {
                        elements.reverse();
                    }
                })?;
                Some(Value::array(arr.clone()))
            }
            NativeFunction::ArrayIsArray => match args.first().as_ref().map(|v| v.view()) {
                Some(crate::ValueView::Proxy(_)) => None,
                Some(crate::ValueView::Array(_)) => Some(Value::boolean(true)),
                Some(crate::ValueView::Object(object)) => {
                    Some(Value::boolean(object.is_array_prototype_exotic()))
                }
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
                        crate::bytecode::vm_bindings::clone_local_value(&elements[k as usize])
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
            NativeFunction::ArrayPrototypeJoin => string_ops::fast_array_join(this_val, args),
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
                            .map(crate::bytecode::vm_bindings::clone_local_value)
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
            _ => crate::date::try_fast_date_native(native, this_val, args),
        };
    }
}

#[derive(Clone, Copy)]
enum FastHasOwnKey<'a> {
    String(&'a JsString),
    Symbol(&'a crate::ObjectRef),
    Index(u32),
}

#[inline(always)]
fn fast_object_has_own_key(obj: &crate::ObjectRef, key: FastHasOwnKey<'_>) -> Option<bool> {
    if obj.is_symbol_primitive() {
        return Some(false);
    }
    if !matches!(obj.named_kind(), Some(0 | 2)) {
        return None;
    }
    Some(match key {
        FastHasOwnKey::String(s) => obj.own_property_enumerable_js(s).is_some(),
        FastHasOwnKey::Symbol(sym) => obj.has_own_symbol_property(sym),
        FastHasOwnKey::Index(idx) => obj.has_own_index_property_at(idx),
    })
}

/// Evaluates `Object.prototype.hasOwnProperty` / `Object.hasOwn` without VM
/// re-entry across objects, arrays, functions, maps, sets, and primitives for
/// primitive string, symbol, and non-negative u32 integer keys.
#[inline(never)]
fn fast_has_own(target: &Value, key_val: Option<&Value>) -> Option<bool> {
    let key = match key_val.map(Value::view) {
        Some(crate::ValueView::String(s)) => FastHasOwnKey::String(s),
        Some(crate::ValueView::Object(sym)) if sym.is_symbol_primitive() => {
            FastHasOwnKey::Symbol(sym)
        }
        Some(crate::ValueView::Number(n))
            if n.is_finite() && n.trunc() == n && (0.0..=(u32::MAX - 1) as f64).contains(&n) =>
        {
            FastHasOwnKey::Index(n as u32)
        }
        _ => return None,
    };
    match target.view() {
        crate::ValueView::Object(obj) => fast_object_has_own_key(obj, key),
        crate::ValueView::Array(arr) => Some(match key {
            FastHasOwnKey::String(s) => crate::property::array_has_own_js_property(arr, s),
            FastHasOwnKey::Symbol(sym) => arr.has_own_symbol_property(sym),
            FastHasOwnKey::Index(idx) => {
                crate::property::array_has_own_index_property(arr, idx as usize)
            }
        }),
        crate::ValueView::Function(func) => Some(match key {
            FastHasOwnKey::String(s) => {
                crate::function_own_js_property_descriptor(func, s).is_some()
            }
            FastHasOwnKey::Symbol(sym) => func.has_own_symbol_property(sym),
            FastHasOwnKey::Index(idx) => crate::function_own_js_property_descriptor(
                func,
                &crate::PropertyKey::index_to_js_string(idx),
            )
            .is_some(),
        }),
        crate::ValueView::Map(map) => fast_object_has_own_key(map.object_ref(), key),
        crate::ValueView::Set(set) => fast_object_has_own_key(set.object_ref(), key),
        crate::ValueView::String(text) => Some(match key {
            FastHasOwnKey::String(s) => crate::string::string_has_own_js_property(text, s),
            FastHasOwnKey::Index(idx) => (idx as usize) < text.len_units(),
            FastHasOwnKey::Symbol(_) => false,
        }),
        crate::ValueView::Number(_)
        | crate::ValueView::Boolean(_)
        | crate::ValueView::BigInt(_) => Some(false),
        crate::ValueView::Null | crate::ValueView::Undefined | crate::ValueView::Proxy(_) => None,
    }
}

#[inline(never)]
fn fast_object_keys(realm: &Realm, target: Option<&Value>) -> Option<Value> {
    let obj = target.and_then(Value::as_object)?;
    if obj.named_kind() != Some(0) {
        return None;
    }
    let keys: Vec<Value> = obj
        .own_property_keys()
        .into_iter()
        .map(Value::string)
        .collect();
    Some(Value::array(crate::ArrayRef::new(realm, keys)))
}

#[inline(never)]
fn fast_number_call(args: &[Value]) -> Option<Value> {
    match args.first().map(Value::view) {
        None => Some(Value::number(0.0)),
        Some(crate::ValueView::Number(n)) => Some(Value::number(n)),
        Some(crate::ValueView::Undefined) => Some(Value::number(f64::NAN)),
        Some(crate::ValueView::Null) => Some(Value::number(0.0)),
        Some(crate::ValueView::Boolean(b)) => Some(Value::number(f64::from(u8::from(b)))),
        Some(crate::ValueView::String(s)) => crate::conversion::js_string_to_number(s)
            .ok()
            .map(Value::number),
        _ => None,
    }
}

#[inline(never)]
fn fast_object_call(realm: &Realm, args: &[Value]) -> Option<Value> {
    match args.first().map(Value::view) {
        None | Some(crate::ValueView::Null | crate::ValueView::Undefined) => {
            let proto = realm.object_prototype()?;
            Some(Value::object(crate::ObjectRef::with_prototype(
                std::collections::HashMap::new(),
                Some(proto),
                realm.atoms(),
            )))
        }
        Some(crate::ValueView::Object(obj)) if !obj.is_symbol_primitive() => Some(args[0].clone()),
        Some(
            crate::ValueView::Array(_)
            | crate::ValueView::Function(_)
            | crate::ValueView::Map(_)
            | crate::ValueView::Set(_)
            | crate::ValueView::Proxy(_),
        ) => Some(args[0].clone()),
        _ => None,
    }
}

/// Evaluates `Function.prototype.bind(thisArg, ...args)` without VM re-entry
/// for same-realm ordinary functions whose `[[Prototype]]` is the default
/// `%Function.prototype%` and whose own `length` and string `name` properties
/// are plain data properties. Uses `Function::new_bound`'s implicit `length`/
/// `name` metadata directly, avoiding eager `NamedStore` allocation.
#[inline(never)]
fn fast_function_bind(realm: &Realm, this_val: &Value, args: &mut [Value]) -> Option<Value> {
    let func = this_val.as_function()?;
    if !func.realm().is_some_and(|r| std::rc::Rc::ptr_eq(r, realm)) {
        return None;
    }
    let func_proto = realm.function_prototype()?;
    if !func
        .effective_internal_prototype()
        .is_some_and(|proto| proto.ptr_eq(&func_proto))
    {
        return None;
    }
    let arg_count = args.len().saturating_sub(1);
    let bound_length = match func.own_property("length") {
        Some(prop) => {
            if prop.is_accessor() {
                return None;
            }
            match prop.value.view() {
                crate::ValueView::Number(n) if n.is_finite() => {
                    let int = n.trunc();
                    if int <= arg_count as f64 {
                        0
                    } else {
                        let diff = int - arg_count as f64;
                        if diff > u32::MAX as f64 {
                            return None;
                        }
                        diff as usize
                    }
                }
                crate::ValueView::Number(n) if n.is_nan() || n == f64::NEG_INFINITY => 0,
                crate::ValueView::Number(_) => return None,
                _ => 0,
            }
        }
        None => 0,
    };
    let name_prop = func.own_property("name")?;
    if name_prop.is_accessor() || !name_prop.value.is_string() {
        return None;
    }
    let (bound_this, bound_args) = match args.split_first_mut() {
        Some((first, rest)) => (
            std::mem::replace(first, Value::undefined()),
            rest.iter_mut()
                .map(|slot| std::mem::replace(slot, Value::undefined()))
                .collect(),
        ),
        None => (Value::undefined(), Vec::new()),
    };
    Some(Value::function(crate::Function::new_bound(
        this_val.clone(),
        bound_this,
        bound_args,
        bound_length,
        realm,
    )))
}

#[inline(never)]
fn fast_array_call(realm: &Realm, args: &mut [Value]) -> Option<Value> {
    if args.len() == 1
        && let Some(len) = args[0].as_number()
    {
        if !len.is_finite() || len.trunc() != len || !(0.0..=u32::MAX as f64).contains(&len) {
            return None;
        }
        return Some(Value::array(crate::ArrayRef::new_with_length(
            realm,
            len as u32 as usize,
        )));
    }
    let elements: Vec<Value> = args
        .iter_mut()
        .map(|slot| std::mem::replace(slot, Value::undefined()))
        .collect();
    Some(Value::array(crate::ArrayRef::new(realm, elements)))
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
    let (default_tag, mut proto) = match this_val.view() {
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
                ("[object Object]", Some(crate::Prototype::Object(sym_proto)))
            } else {
                let tag = obj.fast_builtin_to_string_tag();
                if let Some(prop) = obj.own_symbol_property(&tag_sym) {
                    if prop.is_accessor() {
                        return None;
                    }
                    return Some(format_to_string_tag(prop.value.as_js_string(), tag));
                }
                (tag, obj.prototype_slot())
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
            ("[object Array]", p)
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
            ("[object Function]", p)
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
            ("[object Object]", obj.prototype_slot())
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
            ("[object Object]", obj.prototype_slot())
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
                Some(crate::Prototype::Object(prim_proto)),
            )
        }
        crate::ValueView::Undefined | crate::ValueView::Null | crate::ValueView::Proxy(_) => {
            unreachable!("handled above")
        }
    };

    for _ in 0..64 {
        let Some(current) = proto else {
            return Some(format_to_string_tag(None, default_tag));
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
                if let Some(prop) = obj.own_symbol_property(&tag_sym) {
                    if prop.is_accessor() {
                        return None;
                    }
                    return Some(format_to_string_tag(prop.value.as_js_string(), default_tag));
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
                let arr_ref = arr.array_ref();
                if let Some(prop) = arr_ref.own_symbol_property(&tag_sym) {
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
                if let Some(prop) = func.own_symbol_property(&tag_sym) {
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
#[path = "fast_native_tests.rs"]
mod tests;
