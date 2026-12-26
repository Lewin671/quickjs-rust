//! Zero-exit in-place fast paths for String and dense-Array builtins called
//! from [`super::eval_fast_native_in_place`].
//!
//! # Invariant
//!
//! Every helper here upholds `vm_fast_native.rs` Invariant 1: zero JS VM
//! re-entry, zero observable side effects on bailout (`None`), and strict
//! admission of directly convertible primitives / dense own-element arrays.
//! Per ES2025 `String.prototype.split` step 2 (`If separator is an Object`),
//! primitive string separators never consult `Symbol.split`, while object
//! separators (including boxed `new String(...)`, RegExp, and Proxy) bail to
//! the full slow path.

use crate::function::Realm;
use crate::value::{JsStringBuilder, StringUnits};
use crate::{ArrayRef, JsString, Value, ValueView};

/// Maximum string length, matching `string::prototype::MAX_STRING_LENGTH` (`2^30 - 1`).
const MAX_STRING_LENGTH: usize = (1 << 30) - 1;

#[inline(always)]
fn push_primitive_number(out: &mut JsStringBuilder, number: f64) {
    if number == 0.0 {
        out.push_ascii_byte(b'0');
    } else if number.is_nan() {
        out.push_str("NaN");
    } else if number == f64::INFINITY {
        out.push_str("Infinity");
    } else if number == f64::NEG_INFINITY {
        out.push_str("-Infinity");
    } else {
        crate::number::push_number_to_builder(out, number);
    }
}

/// Evaluates non-construct `String(value)` without VM re-entry for primitive
/// arguments (including `Symbol`, which returns `SymbolDescriptiveString`).
#[inline(never)]
pub(super) fn fast_string_call(args: &[Value]) -> Option<Value> {
    let Some(arg) = args.first() else {
        return Some(Value::string(JsString::default()));
    };
    match arg.view() {
        ValueView::String(s) => Some(Value::string(s.clone())),
        ValueView::Number(n) => {
            let mut builder = JsStringBuilder::new();
            push_primitive_number(&mut builder, n);
            Some(Value::string(builder.finish()))
        }
        ValueView::Boolean(true) => Some(Value::string(JsString::from("true"))),
        ValueView::Boolean(false) => Some(Value::string(JsString::from("false"))),
        ValueView::Null => Some(Value::string(JsString::from("null"))),
        ValueView::Undefined => Some(Value::string(JsString::from("undefined"))),
        ValueView::BigInt(bi) => Some(Value::string(JsString::from(bi.to_string()))),
        ValueView::Object(sym) if crate::symbol::is_symbol_primitive(sym) => {
            Some(Value::string(crate::symbol::symbol_descriptive_string(sym)))
        }
        _ => None,
    }
}

#[inline(always)]
fn push_js_string_units_wide(out: &mut Vec<u16>, text: &JsString) {
    match text.units() {
        StringUnits::Latin1(bytes) => out.extend(bytes.iter().map(|&b| u16::from(b))),
        StringUnits::Wide(units) => out.extend_from_slice(units),
    }
}

#[inline(always)]
fn push_ascii_wide(out: &mut Vec<u16>, text: &str) {
    out.extend(text.bytes().map(u16::from));
}

#[inline]
fn concat_two_strings(head: &JsString, tail: &JsString, total: usize) -> JsString {
    if matches!(head.units(), StringUnits::Wide(_)) || matches!(tail.units(), StringUnits::Wide(_))
    {
        let mut units = Vec::with_capacity(total);
        push_js_string_units_wide(&mut units, head);
        push_js_string_units_wide(&mut units, tail);
        return JsString::from_u16_vec(units);
    }
    let mut builder = JsStringBuilder::with_capacity(total);
    builder.push_js_string(head);
    builder.push_js_string(tail);
    builder.finish()
}

/// Evaluates `String.prototype.concat` without VM re-entry.
///
/// Admits `String`, `Number`, and `Boolean` receivers (bailing on `null` and
/// `undefined` so the slow path throws `TypeError`, and on objects/symbols/
/// BigInts), and admits `String`, `Number`, `Boolean`, `Undefined`, and `Null`
/// arguments. Bails on length overflow above `MAX_STRING_LENGTH`.
pub(super) fn fast_string_concat(this_val: &Value, args: &[Value]) -> Option<Value> {
    if let Some(head) = this_val.as_js_string() {
        if args.is_empty() {
            return Some(Value::string(head.clone()));
        }
        if let [arg0] = args
            && let Some(tail) = arg0.as_js_string()
        {
            if head.is_empty() {
                return Some(Value::string(tail.clone()));
            }
            if tail.is_empty() {
                return Some(Value::string(head.clone()));
            }
            let total = head.len_units().checked_add(tail.len_units())?;
            if total > MAX_STRING_LENGTH {
                return None;
            }
            return Some(Value::string(concat_two_strings(head, tail, total)));
        }
    } else if !matches!(
        this_val.view(),
        ValueView::Number(_) | ValueView::Boolean(_)
    ) {
        return None;
    }

    let mut known_len: usize = match this_val.view() {
        ValueView::String(s) => s.len_units(),
        ValueView::Boolean(b) => {
            if b {
                4
            } else {
                5
            }
        }
        ValueView::Number(_) => 0,
        _ => return None,
    };
    let mut num_count: usize = usize::from(this_val.is_number());
    let mut any_wide = matches!(
        this_val.as_js_string().map(JsString::units),
        Some(StringUnits::Wide(_))
    );

    for arg in args {
        match arg.view() {
            ValueView::String(s) => {
                known_len = known_len.checked_add(s.len_units())?;
                if matches!(s.units(), StringUnits::Wide(_)) {
                    any_wide = true;
                }
            }
            ValueView::Number(_) => {
                num_count += 1;
            }
            ValueView::Boolean(b) => {
                known_len = known_len.checked_add(if b { 4 } else { 5 })?;
            }
            ValueView::Undefined => {
                known_len = known_len.checked_add(9)?;
            }
            ValueView::Null => {
                known_len = known_len.checked_add(4)?;
            }
            _ => return None,
        }
    }
    if known_len > MAX_STRING_LENGTH {
        return None;
    }

    if any_wide && num_count == 0 {
        let mut units = Vec::with_capacity(known_len);
        match this_val.view() {
            ValueView::String(s) => push_js_string_units_wide(&mut units, s),
            ValueView::Boolean(true) => push_ascii_wide(&mut units, "true"),
            ValueView::Boolean(false) => push_ascii_wide(&mut units, "false"),
            _ => unreachable!("verified receiver without numbers"),
        }
        for arg in args {
            match arg.view() {
                ValueView::String(s) => push_js_string_units_wide(&mut units, s),
                ValueView::Boolean(true) => push_ascii_wide(&mut units, "true"),
                ValueView::Boolean(false) => push_ascii_wide(&mut units, "false"),
                ValueView::Undefined => push_ascii_wide(&mut units, "undefined"),
                ValueView::Null => push_ascii_wide(&mut units, "null"),
                _ => unreachable!("verified primitive arg without numbers"),
            }
        }
        return Some(Value::string(JsString::from_u16_vec(units)));
    }

    let capacity = known_len
        .saturating_add(num_count.saturating_mul(8))
        .min(MAX_STRING_LENGTH);
    let mut builder = JsStringBuilder::with_capacity(capacity);
    match this_val.view() {
        ValueView::String(s) => builder.push_js_string(s),
        ValueView::Number(n) => push_primitive_number(&mut builder, n),
        ValueView::Boolean(true) => builder.push_str("true"),
        ValueView::Boolean(false) => builder.push_str("false"),
        _ => unreachable!("verified receiver"),
    }
    for arg in args {
        match arg.view() {
            ValueView::String(s) => builder.push_js_string(s),
            ValueView::Number(n) => push_primitive_number(&mut builder, n),
            ValueView::Boolean(true) => builder.push_str("true"),
            ValueView::Boolean(false) => builder.push_str("false"),
            ValueView::Undefined => builder.push_str("undefined"),
            ValueView::Null => builder.push_str("null"),
            _ => unreachable!("verified primitive arg"),
        }
        if num_count > 0 && builder.len_units() > MAX_STRING_LENGTH {
            return None;
        }
    }
    Some(Value::string(builder.finish()))
}

#[inline]
fn split_code_units_fast(input: &JsString, separator: &JsString, limit: usize) -> Vec<Value> {
    if limit == 0 {
        return Vec::new();
    }
    if separator.is_empty() {
        return match input.units() {
            StringUnits::Latin1(bytes) => {
                let count = bytes.len().min(limit);
                let mut parts = Vec::with_capacity(count);
                for &b in &bytes[..count] {
                    parts.push(Value::string(JsString::from_code_unit(u16::from(b))));
                }
                parts
            }
            StringUnits::Wide(units) => {
                let count = units.len().min(limit);
                let mut parts = Vec::with_capacity(count);
                for &u in &units[..count] {
                    parts.push(Value::string(JsString::from_code_unit(u)));
                }
                parts
            }
        };
    }
    if let (StringUnits::Latin1(hay), StringUnits::Latin1(sep)) = (input.units(), separator.units())
        && sep.len() == 1
    {
        let delim = sep[0];
        let mut parts = Vec::new();
        let mut start = 0;
        while parts.len() < limit {
            let Some(offset) = hay[start..].iter().position(|&b| b == delim) else {
                break;
            };
            let position = start + offset;
            let piece = match position - start {
                0 => JsString::default(),
                1 => JsString::from_code_unit(u16::from(hay[start])),
                _ => input.slice_units(start, position),
            };
            parts.push(Value::string(piece));
            start = position + 1;
        }
        if parts.len() < limit {
            let piece = match hay.len() - start {
                0 => JsString::default(),
                1 => JsString::from_code_unit(u16::from(hay[start])),
                _ if start == 0 => input.clone(),
                _ => input.slice_units(start, hay.len()),
            };
            parts.push(Value::string(piece));
        }
        return parts;
    }
    let sep_len = separator.len_units();
    let input_len = input.len_units();
    let mut parts = Vec::new();
    let mut start = 0;
    while parts.len() < limit {
        let Some(position) = crate::string::find_code_units(input, separator, start) else {
            break;
        };
        parts.push(Value::string(input.slice_units(start, position)));
        start = position + sep_len;
    }
    if parts.len() < limit {
        let piece = if start == 0 {
            input.clone()
        } else {
            input.slice_units(start, input_len)
        };
        parts.push(Value::string(piece));
    }
    parts
}

/// Evaluates `String.prototype.replace(searchValue, replaceValue)` without VM
/// re-entry for plain primitive string search and replacement values.
///
/// Strict admission:
/// - Receiver must be a primitive `JsString` (`null`/`undefined` bail so the
///   slow path throws `TypeError`; objects bail so custom `toString`/`valueOf`
///   run).
/// - `searchValue` must be a primitive `JsString` (per ES2025 step 2,
///   `Symbol.replace` is only consulted when `searchValue` is an Object;
///   RegExps, boxed `String`, and other Objects bail cleanly).
/// - `replaceValue` must be a primitive `JsString` containing NO `'$'`
///   code unit (`0x24`); any `$` substitution pattern or function/object
///   replacer bails cleanly to the full spec implementation.
pub(super) fn fast_string_replace(this_val: &Value, args: &[Value]) -> Option<Value> {
    let input = this_val.as_js_string()?;
    let search = args.first()?.as_js_string()?;
    let replace = args.get(1)?.as_js_string()?;
    let has_dollar = match replace.units() {
        StringUnits::Latin1(bytes) => bytes.contains(&b'$'),
        StringUnits::Wide(units) => units.contains(&(b'$' as u16)),
    };
    if has_dollar {
        return None;
    }
    if search.is_empty() {
        if replace.is_empty() {
            return Some(Value::string(input.clone()));
        }
        if input.is_empty() {
            return Some(Value::string(replace.clone()));
        }
        let total = replace.len_units().checked_add(input.len_units())?;
        if total > MAX_STRING_LENGTH {
            return None;
        }
        return Some(Value::string(concat_two_strings(replace, input, total)));
    }
    let Some(pos) = crate::string::find_code_units(input, search, 0) else {
        return Some(Value::string(input.clone()));
    };
    let search_len = search.len_units();
    let end = pos + search_len;
    let input_len = input.len_units();
    let total = (input_len - search_len).checked_add(replace.len_units())?;
    if total > MAX_STRING_LENGTH {
        return None;
    }
    if total == 0 {
        return Some(Value::string(JsString::default()));
    }
    if pos == 0 && end == input_len {
        return Some(Value::string(replace.clone()));
    }
    if replace.is_empty() {
        if pos == 0 {
            return Some(Value::string(input.slice_units(end, input_len)));
        }
        if end == input_len {
            return Some(Value::string(input.slice_units(0, pos)));
        }
    }
    if let (StringUnits::Latin1(hay), StringUnits::Latin1(rep)) = (input.units(), replace.units()) {
        let mut out = Vec::with_capacity(total);
        out.extend_from_slice(&hay[..pos]);
        out.extend_from_slice(rep);
        out.extend_from_slice(&hay[end..]);
        return Some(Value::string(JsString::from_latin1(out)));
    }
    let mut units = Vec::with_capacity(total);
    match input.units() {
        StringUnits::Latin1(hay) => units.extend(hay[..pos].iter().map(|&b| u16::from(b))),
        StringUnits::Wide(hay) => units.extend_from_slice(&hay[..pos]),
    }
    push_js_string_units_wide(&mut units, replace);
    match input.units() {
        StringUnits::Latin1(hay) => units.extend(hay[end..].iter().map(|&b| u16::from(b))),
        StringUnits::Wide(hay) => units.extend_from_slice(&hay[end..]),
    }
    Some(Value::string(JsString::from_u16_vec(units)))
}

/// Evaluates `String.prototype.split(separator, limit)` without VM re-entry.
///
/// Admits a `JsString` receiver, `undefined` or primitive `JsString` separator
/// (per ES2025 step 2, `Symbol.split` is only consulted when `separator` is an
/// Object, so boxed `String`, `RegExp`, and `Proxy` separators bail cleanly),
/// and an omitted/`undefined`/`Number` limit.
pub(super) fn fast_string_split(realm: &Realm, this_val: &Value, args: &[Value]) -> Option<Value> {
    let input = this_val.as_js_string()?;
    let sep = match args.first().map(Value::view) {
        None | Some(ValueView::Undefined) => None,
        Some(ValueView::String(s)) => Some(s),
        _ => return None,
    };
    let limit = match args.get(1).map(Value::view) {
        None | Some(ValueView::Undefined) => u32::MAX as usize,
        Some(ValueView::Number(n)) => crate::to_uint32_number(n) as usize,
        _ => return None,
    };
    if limit == 0 {
        return Some(Value::array(ArrayRef::new(realm, Vec::new())));
    }
    let parts = match sep {
        None => vec![Value::string(input.clone())],
        Some(separator) => split_code_units_fast(input, separator, limit),
    };
    Some(Value::array(ArrayRef::new(realm, parts)))
}

/// Evaluates `String.prototype.repeat(count)` without VM re-entry.
pub(super) fn fast_string_repeat(this_val: &Value, args: &[Value]) -> Option<Value> {
    let text = this_val.as_js_string()?;
    let count = match args.first().map(Value::view) {
        None | Some(ValueView::Undefined) => return Some(Value::string(JsString::default())),
        Some(ValueView::Number(n)) => {
            if n.is_nan() {
                return Some(Value::string(JsString::default()));
            }
            if !n.is_finite() {
                return None;
            }
            let integer = n.trunc();
            if integer < 0.0 {
                return None;
            }
            if integer == 0.0 || text.is_empty() {
                return Some(Value::string(JsString::default()));
            }
            if integer > MAX_STRING_LENGTH as f64 {
                return None;
            }
            integer as usize
        }
        _ => return None,
    };
    if text
        .len_units()
        .checked_mul(count)
        .is_none_or(|len| len > MAX_STRING_LENGTH)
    {
        return None;
    }
    Some(Value::string(text.repeat_units(count)))
}

#[inline]
fn push_repeated_fill_builder(builder: &mut JsStringBuilder, fill: &JsString, fill_len: usize) {
    let pat_len = fill.len_units();
    if pat_len == 1
        && let Some(ascii) = fill.as_ascii()
    {
        let byte = ascii.as_bytes()[0];
        for _ in 0..fill_len {
            builder.push_ascii_byte(byte);
        }
        return;
    }
    let full = fill_len / pat_len;
    let rem = fill_len % pat_len;
    for _ in 0..full {
        builder.push_js_string(fill);
    }
    if rem > 0 {
        builder.push_slice(fill, 0, rem);
    }
}

#[inline]
fn push_repeated_fill_wide(units: &mut Vec<u16>, fill: &JsString, fill_len: usize) {
    let pat_len = fill.len_units();
    let full = fill_len / pat_len;
    let rem = fill_len % pat_len;
    for _ in 0..full {
        push_js_string_units_wide(units, fill);
    }
    if rem > 0 {
        match fill.units() {
            StringUnits::Latin1(bytes) => units.extend(bytes[..rem].iter().map(|&b| u16::from(b))),
            StringUnits::Wide(wide) => units.extend_from_slice(&wide[..rem]),
        }
    }
}

/// Evaluates `String.prototype.padStart` (`start == true`) and `padEnd`
/// (`start == false`) without VM re-entry.
pub(super) fn fast_string_pad(this_val: &Value, args: &[Value], start: bool) -> Option<Value> {
    let text = this_val.as_js_string()?;
    let max_length = match args.first().map(Value::view) {
        None | Some(ValueView::Undefined) => 0usize,
        Some(ValueView::Number(n)) if n.is_nan() || n <= 0.0 => 0usize,
        Some(ValueView::Number(n)) if !n.is_finite() || n > MAX_STRING_LENGTH as f64 => {
            return None;
        }
        Some(ValueView::Number(n)) => n.trunc() as usize,
        _ => return None,
    };
    let text_len = text.len_units();
    if max_length <= text_len {
        // ES2025 StringPad step 4 returns S before inspecting fillString.
        return Some(Value::string(text.clone()));
    }
    let fill_len = max_length - text_len;
    match args.get(1).map(Value::view) {
        None | Some(ValueView::Undefined) => {
            if matches!(text.units(), StringUnits::Wide(_)) {
                let mut units = Vec::with_capacity(max_length);
                if start {
                    units.resize(fill_len, u16::from(b' '));
                    push_js_string_units_wide(&mut units, text);
                } else {
                    push_js_string_units_wide(&mut units, text);
                    units.resize(max_length, u16::from(b' '));
                }
                return Some(Value::string(JsString::from_u16_vec(units)));
            }
            let mut builder = JsStringBuilder::with_capacity(max_length);
            if start {
                for _ in 0..fill_len {
                    builder.push_ascii_byte(b' ');
                }
                builder.push_js_string(text);
            } else {
                builder.push_js_string(text);
                for _ in 0..fill_len {
                    builder.push_ascii_byte(b' ');
                }
            }
            Some(Value::string(builder.finish()))
        }
        Some(ValueView::String(fill)) => {
            if fill.is_empty() {
                return Some(Value::string(text.clone()));
            }
            if matches!(text.units(), StringUnits::Wide(_))
                || matches!(fill.units(), StringUnits::Wide(_))
            {
                let mut units = Vec::with_capacity(max_length);
                if start {
                    push_repeated_fill_wide(&mut units, fill, fill_len);
                    push_js_string_units_wide(&mut units, text);
                } else {
                    push_js_string_units_wide(&mut units, text);
                    push_repeated_fill_wide(&mut units, fill, fill_len);
                }
                return Some(Value::string(JsString::from_u16_vec(units)));
            }
            let mut builder = JsStringBuilder::with_capacity(max_length);
            if start {
                push_repeated_fill_builder(&mut builder, fill, fill_len);
                builder.push_js_string(text);
            } else {
                builder.push_js_string(text);
                push_repeated_fill_builder(&mut builder, fill, fill_len);
            }
            Some(Value::string(builder.finish()))
        }
        _ => None,
    }
}

enum FastSep<'a> {
    Empty,
    SingleAscii(u8),
    Ascii(&'static str),
    Js(&'a JsString),
    Owned(JsString),
}

impl FastSep<'_> {
    #[inline(always)]
    fn len_units(&self) -> usize {
        match self {
            Self::Empty => 0,
            Self::SingleAscii(_) => 1,
            Self::Ascii(s) => s.len(),
            Self::Js(s) => s.len_units(),
            Self::Owned(s) => s.len_units(),
        }
    }

    #[inline(always)]
    fn is_wide(&self) -> bool {
        match self {
            Self::Js(s) => matches!(s.units(), StringUnits::Wide(_)),
            Self::Owned(s) => matches!(s.units(), StringUnits::Wide(_)),
            _ => false,
        }
    }

    #[inline(always)]
    fn push_to_builder(&self, out: &mut JsStringBuilder) {
        match self {
            Self::Empty => {}
            Self::SingleAscii(b) => out.push_ascii_byte(*b),
            Self::Ascii(s) => out.push_str(s),
            Self::Js(s) => out.push_js_string(s),
            Self::Owned(s) => out.push_js_string(s),
        }
    }

    #[inline(always)]
    fn push_to_wide(&self, out: &mut Vec<u16>) {
        match self {
            Self::Empty => {}
            Self::SingleAscii(b) => out.push(u16::from(*b)),
            Self::Ascii(s) => push_ascii_wide(out, s),
            Self::Js(s) => push_js_string_units_wide(out, s),
            Self::Owned(s) => push_js_string_units_wide(out, s),
        }
    }
}

#[inline(always)]
fn push_join_elem_no_num_builder(out: &mut JsStringBuilder, elem: &Value) {
    match elem.view() {
        ValueView::String(s) => out.push_js_string(s),
        ValueView::Undefined | ValueView::Null => {}
        ValueView::Boolean(true) => out.push_str("true"),
        ValueView::Boolean(false) => out.push_str("false"),
        _ => unreachable!("verified non-numeric join primitive"),
    }
}

#[inline(always)]
fn push_join_elem_builder(out: &mut JsStringBuilder, elem: &Value) {
    match elem.view() {
        ValueView::String(s) => out.push_js_string(s),
        ValueView::Number(n) => push_primitive_number(out, n),
        ValueView::Undefined | ValueView::Null => {}
        ValueView::Boolean(true) => out.push_str("true"),
        ValueView::Boolean(false) => out.push_str("false"),
        _ => unreachable!("verified join primitive"),
    }
}

/// Evaluates `Array.prototype.join(separator)` without VM re-entry for dense
/// hole-free arrays whose elements are primitive non-Symbol/non-BigInt values.
///
/// `ArrayRef::with_dense_readable_elements` guarantees zero holes and zero own
/// named/indexed descriptors, so every index in `0..length` is a present own
/// data property and prototype indices cannot intercept reads.
pub(super) fn fast_array_join(this_val: &Value, args: &[Value]) -> Option<Value> {
    let arr = this_val.as_array()?;
    // Validate separator before inspecting length: ES2025 converts separator
    // even when length is 0 (e.g., `[].join(Symbol())` throws TypeError).
    let sep = match args.first().map(Value::view) {
        None | Some(ValueView::Undefined) => FastSep::SingleAscii(b','),
        Some(ValueView::String(s)) => {
            if s.is_empty() {
                FastSep::Empty
            } else if s.len_units() == 1
                && let Some(ascii) = s.as_ascii()
            {
                FastSep::SingleAscii(ascii.as_bytes()[0])
            } else {
                FastSep::Js(s)
            }
        }
        Some(ValueView::Null) => FastSep::Ascii("null"),
        Some(ValueView::Boolean(true)) => FastSep::Ascii("true"),
        Some(ValueView::Boolean(false)) => FastSep::Ascii("false"),
        Some(ValueView::Number(n)) => {
            let mut b = JsStringBuilder::new();
            push_primitive_number(&mut b, n);
            FastSep::Owned(b.finish())
        }
        _ => return None,
    };

    arr.with_dense_readable_elements(|elements| -> Option<Value> {
        let len = elements.len();
        if len == 0 {
            return Some(Value::string(JsString::default()));
        }
        if len == 1 {
            return match elements[0].view() {
                ValueView::String(s) => Some(Value::string(s.clone())),
                ValueView::Undefined | ValueView::Null => Some(Value::string(JsString::default())),
                ValueView::Boolean(true) => Some(Value::string(JsString::from("true"))),
                ValueView::Boolean(false) => Some(Value::string(JsString::from("false"))),
                ValueView::Number(n) => {
                    let mut b = JsStringBuilder::new();
                    push_primitive_number(&mut b, n);
                    Some(Value::string(b.finish()))
                }
                _ => None,
            };
        }

        let mut known_len: usize = 0;
        let mut num_count: usize = 0;
        let mut any_wide = sep.is_wide();
        for elem in elements {
            match elem.view() {
                ValueView::String(s) => {
                    known_len = known_len.checked_add(s.len_units())?;
                    if matches!(s.units(), StringUnits::Wide(_)) {
                        any_wide = true;
                    }
                }
                ValueView::Number(_) => {
                    num_count += 1;
                }
                ValueView::Undefined | ValueView::Null => {}
                ValueView::Boolean(b) => {
                    known_len = known_len.checked_add(if b { 4 } else { 5 })?;
                }
                _ => return None,
            }
        }
        let sep_total = sep.len_units().checked_mul(len - 1)?;
        let base_total = known_len.checked_add(sep_total)?;
        if base_total > MAX_STRING_LENGTH {
            return None;
        }

        if !any_wide && num_count == 0 {
            if base_total == 0 {
                return Some(Value::string(JsString::default()));
            }
            let mut builder = JsStringBuilder::with_capacity(base_total);
            match sep {
                FastSep::Empty => {
                    for elem in elements {
                        push_join_elem_no_num_builder(&mut builder, elem);
                    }
                }
                FastSep::SingleAscii(byte) => {
                    push_join_elem_no_num_builder(&mut builder, &elements[0]);
                    for elem in &elements[1..] {
                        builder.push_ascii_byte(byte);
                        push_join_elem_no_num_builder(&mut builder, elem);
                    }
                }
                _ => {
                    push_join_elem_no_num_builder(&mut builder, &elements[0]);
                    for elem in &elements[1..] {
                        sep.push_to_builder(&mut builder);
                        push_join_elem_no_num_builder(&mut builder, elem);
                    }
                }
            }
            return Some(Value::string(builder.finish()));
        }

        if any_wide && num_count == 0 {
            let mut units = Vec::with_capacity(base_total);
            for (idx, elem) in elements.iter().enumerate() {
                if idx != 0 {
                    sep.push_to_wide(&mut units);
                }
                match elem.view() {
                    ValueView::String(s) => push_js_string_units_wide(&mut units, s),
                    ValueView::Undefined | ValueView::Null => {}
                    ValueView::Boolean(true) => push_ascii_wide(&mut units, "true"),
                    ValueView::Boolean(false) => push_ascii_wide(&mut units, "false"),
                    _ => unreachable!("verified non-numeric join primitive"),
                }
            }
            return Some(Value::string(JsString::from_u16_vec(units)));
        }

        let capacity = base_total
            .saturating_add(num_count.saturating_mul(4))
            .min(MAX_STRING_LENGTH);
        let mut builder = JsStringBuilder::with_capacity(capacity);
        match sep {
            FastSep::Empty => {
                for elem in elements {
                    push_join_elem_builder(&mut builder, elem);
                    if builder.len_units() > MAX_STRING_LENGTH {
                        return None;
                    }
                }
            }
            FastSep::SingleAscii(byte) => {
                push_join_elem_builder(&mut builder, &elements[0]);
                for elem in &elements[1..] {
                    builder.push_ascii_byte(byte);
                    push_join_elem_builder(&mut builder, elem);
                    if builder.len_units() > MAX_STRING_LENGTH {
                        return None;
                    }
                }
            }
            _ => {
                push_join_elem_builder(&mut builder, &elements[0]);
                for elem in &elements[1..] {
                    sep.push_to_builder(&mut builder);
                    push_join_elem_builder(&mut builder, elem);
                    if builder.len_units() > MAX_STRING_LENGTH {
                        return None;
                    }
                }
            }
        }
        Some(Value::string(builder.finish()))
    })?
}
