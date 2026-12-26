//! Folded parameterized native families and cold host/builtin dispatchers.
//!
//! Built-in families that only differ by a small tag (error subclasses,
//! DataView getters/setters, TypedArray constructors, unary `Math.*`,
//! `Atomics` read-modify-write ops, `RegExp.prototype` flag getters, Annex B
//! `String.prototype` HTML wrappers, and `padStart`/`padEnd`) share one
//! `NativeEntry` dispatching from `info.callee.native_kind()`, eliminating
//! ~95 redundant forwarding wrappers and jump-table slots. Cold host hooks and
//! rare prototype families share one dispatcher per family so receiver cloning
//! and entry prologues are not duplicated per method.

use super::CallInfo;
use crate::{
    NativeFunction, RuntimeError, Value, array_buffer, atomics, bigint, data_view,
    disposable_stack, error, global, math, number, regexp, string, typed_array,
};

pub(super) fn uninitialized_lexical(
    _env: &mut crate::context::Context<'_>,
    _info: CallInfo<'_>,
    _args: &[Value],
) -> Result<Value, RuntimeError> {
    Err(RuntimeError {
        thrown: None,
        message: "ReferenceError: uninitialized lexical binding".to_owned(),
    })
}

pub(super) fn return_this(
    _env: &mut crate::context::Context<'_>,
    info: CallInfo<'_>,
    _args: &[Value],
) -> Result<Value, RuntimeError> {
    Ok(info.this_value.clone())
}

pub(super) fn return_undefined(
    _env: &mut crate::context::Context<'_>,
    _info: CallInfo<'_>,
    _args: &[Value],
) -> Result<Value, RuntimeError> {
    Ok(Value::undefined())
}

/// Shared entry for `Error`, `EvalError`, `RangeError`, `ReferenceError`,
/// `SyntaxError`, `TypeError`, and `URIError`.
pub(super) fn error_ctor(
    env: &mut crate::context::Context<'_>,
    info: CallInfo<'_>,
    args: &[Value],
) -> Result<Value, RuntimeError> {
    error::native_error(
        info.callee,
        info.this_value.clone(),
        args,
        info.is_construct,
        env,
    )
}

/// Shared entry for all 11 `DataView.prototype.get*` methods.
pub(super) fn data_view_get(
    env: &mut crate::context::Context<'_>,
    info: CallInfo<'_>,
    args: &[Value],
) -> Result<Value, RuntimeError> {
    let kind = info.callee.native_kind().expect("DataView getter kind");
    data_view::native_data_view_prototype_get(kind, info.this_value.clone(), args, env)
}

/// Shared entry for all 11 `DataView.prototype.set*` methods.
pub(super) fn data_view_set(
    env: &mut crate::context::Context<'_>,
    info: CallInfo<'_>,
    args: &[Value],
) -> Result<Value, RuntimeError> {
    let kind = info.callee.native_kind().expect("DataView setter kind");
    data_view::native_data_view_prototype_set(kind, info.this_value.clone(), args, env)
}

/// Shared entry for `%TypedArray%` and all 11 concrete TypedArray constructors.
pub(super) fn typed_array_ctor(
    env: &mut crate::context::Context<'_>,
    info: CallInfo<'_>,
    args: &[Value],
) -> Result<Value, RuntimeError> {
    let kind = info
        .callee
        .native_kind()
        .expect("TypedArray constructor kind");
    typed_array::native_typed_array(
        info.callee,
        kind,
        info.this_value.clone(),
        args,
        info.is_construct,
        env,
    )
}

/// Shared entry for `Atomics.{add, and, exchange, or, sub, xor}`.
pub(super) fn atomics_rmw(
    env: &mut crate::context::Context<'_>,
    info: CallInfo<'_>,
    args: &[Value],
) -> Result<Value, RuntimeError> {
    let op = match info.callee.native_kind() {
        Some(NativeFunction::AtomicsAdd) => atomics::AtomicOp::Add,
        Some(NativeFunction::AtomicsAnd) => atomics::AtomicOp::And,
        Some(NativeFunction::AtomicsExchange) => atomics::AtomicOp::Exchange,
        Some(NativeFunction::AtomicsOr) => atomics::AtomicOp::Or,
        Some(NativeFunction::AtomicsSub) => atomics::AtomicOp::Sub,
        Some(NativeFunction::AtomicsXor) => atomics::AtomicOp::Xor,
        _ => unreachable!("unexpected Atomics RMW native kind"),
    };
    atomics::native_atomics_read_modify_write(args, op, env)
}

/// Shared entry for all 24 unary `f64 -> f64` `Math.*` functions.
pub(super) fn math_unary(
    env: &mut crate::context::Context<'_>,
    info: CallInfo<'_>,
    args: &[Value],
) -> Result<Value, RuntimeError> {
    let op: fn(f64) -> f64 = match info.callee.native_kind() {
        Some(NativeFunction::MathAbs) => f64::abs,
        Some(NativeFunction::MathAcos) => f64::acos,
        Some(NativeFunction::MathAcosh) => f64::acosh,
        Some(NativeFunction::MathAsin) => f64::asin,
        Some(NativeFunction::MathAsinh) => f64::asinh,
        Some(NativeFunction::MathAtan) => f64::atan,
        Some(NativeFunction::MathAtanh) => f64::atanh,
        Some(NativeFunction::MathCbrt) => f64::cbrt,
        Some(NativeFunction::MathCeil) => f64::ceil,
        Some(NativeFunction::MathCos) => f64::cos,
        Some(NativeFunction::MathCosh) => f64::cosh,
        Some(NativeFunction::MathExp) => f64::exp,
        Some(NativeFunction::MathExpm1) => f64::exp_m1,
        Some(NativeFunction::MathFloor) => f64::floor,
        Some(NativeFunction::MathLog) => f64::ln,
        Some(NativeFunction::MathLog1p) => f64::ln_1p,
        Some(NativeFunction::MathLog10) => f64::log10,
        Some(NativeFunction::MathLog2) => f64::log2,
        Some(NativeFunction::MathSin) => f64::sin,
        Some(NativeFunction::MathSinh) => f64::sinh,
        Some(NativeFunction::MathSqrt) => f64::sqrt,
        Some(NativeFunction::MathTan) => f64::tan,
        Some(NativeFunction::MathTanh) => f64::tanh,
        Some(NativeFunction::MathTrunc) => f64::trunc,
        _ => unreachable!("unexpected unary Math native kind"),
    };
    math::native_math_unary(args, op, env)
}

/// Shared entry for all 13 Annex B `String.prototype` HTML wrapper methods.
#[cold]
pub(super) fn string_html(
    env: &mut crate::context::Context<'_>,
    info: CallInfo<'_>,
    args: &[Value],
) -> Result<Value, RuntimeError> {
    let kind = match info.callee.native_kind() {
        Some(NativeFunction::StringPrototypeAnchor) => string::StringHtmlKind::Anchor,
        Some(NativeFunction::StringPrototypeBig) => string::StringHtmlKind::Big,
        Some(NativeFunction::StringPrototypeBlink) => string::StringHtmlKind::Blink,
        Some(NativeFunction::StringPrototypeBold) => string::StringHtmlKind::Bold,
        Some(NativeFunction::StringPrototypeFixed) => string::StringHtmlKind::Fixed,
        Some(NativeFunction::StringPrototypeFontcolor) => string::StringHtmlKind::Fontcolor,
        Some(NativeFunction::StringPrototypeFontsize) => string::StringHtmlKind::Fontsize,
        Some(NativeFunction::StringPrototypeItalics) => string::StringHtmlKind::Italics,
        Some(NativeFunction::StringPrototypeLink) => string::StringHtmlKind::Link,
        Some(NativeFunction::StringPrototypeSmall) => string::StringHtmlKind::Small,
        Some(NativeFunction::StringPrototypeStrike) => string::StringHtmlKind::Strike,
        Some(NativeFunction::StringPrototypeSub) => string::StringHtmlKind::Sub,
        Some(NativeFunction::StringPrototypeSup) => string::StringHtmlKind::Sup,
        _ => unreachable!("unexpected String HTML native kind"),
    };
    string::native_string_prototype_html(info.this_value.clone(), args, env, kind)
}

/// Shared entry for `String.prototype.{padStart, padEnd}`.
pub(super) fn string_pad(
    env: &mut crate::context::Context<'_>,
    info: CallInfo<'_>,
    args: &[Value],
) -> Result<Value, RuntimeError> {
    let kind = match info.callee.native_kind() {
        Some(NativeFunction::StringPrototypePadStart) => string::StringPadKind::Start,
        Some(NativeFunction::StringPrototypePadEnd) => string::StringPadKind::End,
        _ => unreachable!("unexpected String pad native kind"),
    };
    string::native_string_prototype_pad(info.this_value.clone(), args, env, kind)
}

/// Shared entry for all 8 `RegExp.prototype` boolean flag getters.
pub(super) fn regexp_flag(
    env: &mut crate::context::Context<'_>,
    info: CallInfo<'_>,
    _args: &[Value],
) -> Result<Value, RuntimeError> {
    let flag = match info.callee.native_kind() {
        Some(NativeFunction::RegExpPrototypeDotAll) => 's',
        Some(NativeFunction::RegExpPrototypeGlobal) => 'g',
        Some(NativeFunction::RegExpPrototypeHasIndices) => 'd',
        Some(NativeFunction::RegExpPrototypeIgnoreCase) => 'i',
        Some(NativeFunction::RegExpPrototypeMultiline) => 'm',
        Some(NativeFunction::RegExpPrototypeSticky) => 'y',
        Some(NativeFunction::RegExpPrototypeUnicode) => 'u',
        Some(NativeFunction::RegExpPrototypeUnicodeSets) => 'v',
        _ => unreachable!("unexpected RegExp flag native kind"),
    };
    regexp::native_regexp_prototype_flag(info.callee, info.this_value.clone(), env, flag)
}

/// Shared cold dispatcher for `ArrayBuffer.prototype.*` and
/// `SharedArrayBuffer.prototype.*` methods.
#[cold]
pub(super) fn array_buffer_proto_cold(
    env: &mut crate::context::Context<'_>,
    info: CallInfo<'_>,
    args: &[Value],
) -> Result<Value, RuntimeError> {
    let this = info.this_value.clone();
    match info.callee.native_kind() {
        Some(NativeFunction::ArrayBufferPrototypeByteLength) => {
            array_buffer::native_array_buffer_prototype_byte_length(this)
        }
        Some(NativeFunction::ArrayBufferPrototypeMaxByteLength) => {
            array_buffer::native_array_buffer_prototype_max_byte_length(this)
        }
        Some(NativeFunction::ArrayBufferPrototypeResizable) => {
            array_buffer::native_array_buffer_prototype_resizable(this)
        }
        Some(NativeFunction::ArrayBufferPrototypeDetached) => {
            array_buffer::native_array_buffer_prototype_detached(this)
        }
        Some(NativeFunction::ArrayBufferPrototypeImmutable) => {
            array_buffer::native_array_buffer_prototype_immutable(this)
        }
        Some(NativeFunction::ArrayBufferPrototypeResize) => {
            array_buffer::native_array_buffer_prototype_resize(this, args, env)
        }
        Some(NativeFunction::ArrayBufferPrototypeSlice) => {
            array_buffer::native_array_buffer_prototype_slice(this, args, env)
        }
        Some(NativeFunction::ArrayBufferPrototypeSliceToImmutable) => {
            array_buffer::native_array_buffer_prototype_slice_to_immutable(this, args, env)
        }
        Some(NativeFunction::ArrayBufferPrototypeTransfer) => {
            array_buffer::native_array_buffer_prototype_transfer(this, args, env)
        }
        Some(NativeFunction::ArrayBufferPrototypeTransferToFixedLength) => {
            array_buffer::native_array_buffer_prototype_transfer_to_fixed_length(this, args, env)
        }
        Some(NativeFunction::ArrayBufferPrototypeTransferToImmutable) => {
            array_buffer::native_array_buffer_prototype_transfer_to_immutable(this, args, env)
        }
        Some(NativeFunction::SharedArrayBufferPrototypeByteLength) => {
            array_buffer::native_shared_array_buffer_prototype_byte_length(this)
        }
        Some(NativeFunction::SharedArrayBufferPrototypeMaxByteLength) => {
            array_buffer::native_shared_array_buffer_prototype_max_byte_length(this)
        }
        Some(NativeFunction::SharedArrayBufferPrototypeGrowable) => {
            array_buffer::native_shared_array_buffer_prototype_growable(this)
        }
        Some(NativeFunction::SharedArrayBufferPrototypeGrow) => {
            array_buffer::native_shared_array_buffer_prototype_grow(this, args, env)
        }
        Some(NativeFunction::SharedArrayBufferPrototypeSlice) => {
            array_buffer::native_shared_array_buffer_prototype_slice(this, args, env)
        }
        _ => unreachable!("unexpected ArrayBuffer prototype native kind"),
    }
}

/// Shared cold dispatcher for `DisposableStack.prototype.*` and
/// `AsyncDisposableStack.prototype.*` methods.
#[cold]
pub(super) fn disposable_stack_proto_cold(
    env: &mut crate::context::Context<'_>,
    info: CallInfo<'_>,
    args: &[Value],
) -> Result<Value, RuntimeError> {
    let this = info.this_value.clone();
    match info.callee.native_kind() {
        Some(NativeFunction::DisposableStackPrototypeAdopt) => {
            disposable_stack::native_disposable_stack_prototype_adopt(this, args)
        }
        Some(NativeFunction::DisposableStackPrototypeDefer) => {
            disposable_stack::native_disposable_stack_prototype_defer(this, args)
        }
        Some(NativeFunction::DisposableStackPrototypeDisposed) => {
            disposable_stack::native_disposable_stack_prototype_disposed(this)
        }
        Some(NativeFunction::DisposableStackPrototypeDispose) => {
            disposable_stack::native_disposable_stack_prototype_dispose(this, env)
        }
        Some(NativeFunction::DisposableStackPrototypeMove) => {
            disposable_stack::native_disposable_stack_prototype_move(this, env)
        }
        Some(NativeFunction::DisposableStackPrototypeUse) => {
            disposable_stack::native_disposable_stack_prototype_use(this, args, env)
        }
        Some(NativeFunction::AsyncDisposableStackPrototypeAdopt) => {
            disposable_stack::native_async_disposable_stack_prototype_adopt(this, args)
        }
        Some(NativeFunction::AsyncDisposableStackPrototypeDefer) => {
            disposable_stack::native_async_disposable_stack_prototype_defer(this, args)
        }
        Some(NativeFunction::AsyncDisposableStackPrototypeDisposed) => {
            disposable_stack::native_async_disposable_stack_prototype_disposed(this)
        }
        Some(NativeFunction::AsyncDisposableStackPrototypeDisposeAsync) => {
            disposable_stack::native_async_disposable_stack_prototype_dispose_async(this, env)
        }
        Some(NativeFunction::AsyncDisposableStackPrototypeMove) => {
            disposable_stack::native_async_disposable_stack_prototype_move(this, env)
        }
        Some(NativeFunction::AsyncDisposableStackPrototypeUse) => {
            disposable_stack::native_async_disposable_stack_prototype_use(this, args, env)
        }
        _ => unreachable!("unexpected DisposableStack prototype native kind"),
    }
}

/// Shared cold dispatcher for Test262 host shims (never installed in production realms).
#[cold]
pub(super) fn test262_host_cold(
    env: &mut crate::context::Context<'_>,
    info: CallInfo<'_>,
    args: &[Value],
) -> Result<Value, RuntimeError> {
    match info.callee.native_kind() {
        Some(NativeFunction::IsHtmlDda) => Ok(crate::html_dda::native_is_html_dda()),
        Some(NativeFunction::DetachArrayBuffer) => array_buffer::native_detach_array_buffer(args),
        Some(NativeFunction::EvalScript) => global::native_eval_script(args, env),
        Some(NativeFunction::Test262AssertSameValue) => {
            global::native_test262_assert_same_value(args)
        }
        Some(NativeFunction::Test262VerifyProperty) => {
            global::native_test262_verify_property(args, env)
        }
        Some(NativeFunction::Test262BuildString) => global::native_test262_build_string(args, env),
        Some(NativeFunction::Test262ToNumbers) => {
            global::native_test262_to_numbers(env.realm(), args)
        }
        Some(NativeFunction::Test262CompareArray) => {
            global::native_test262_compare_array(args, env)
        }
        Some(NativeFunction::Test262AssertIteratorResult) => {
            global::native_test262_assert_iterator_result(args, env)
        }
        Some(NativeFunction::Test262AssertPackedArray) => {
            global::native_test262_assert_packed_array(args, env)
        }
        Some(NativeFunction::Test262AssertNullProtoMutableObject) => {
            global::native_test262_assert_null_proto_mutable_object(args)
        }
        Some(NativeFunction::Test262AssertNativeFn) => {
            crate::test262_host::native_assert_native_function(args)
        }
        Some(NativeFunction::Test262CreateRealm) => crate::test262_host::native_create_realm(env),
        Some(NativeFunction::Test262Gc) => crate::test262_host::native_gc(env),
        _ => unreachable!("unexpected Test262 host native kind"),
    }
}

/// Shared cold dispatcher for `$262.agent` worker hooks.
#[cfg(feature = "agents")]
#[cold]
pub(super) fn agent_cold(
    env: &mut crate::context::Context<'_>,
    info: CallInfo<'_>,
    args: &[Value],
) -> Result<Value, RuntimeError> {
    use crate::agent;
    match info.callee.native_kind() {
        Some(NativeFunction::AgentStart) => agent::native_agent_start(args, env),
        Some(NativeFunction::AgentBroadcast) => agent::native_agent_broadcast(args, env),
        Some(NativeFunction::AgentGetReport) => agent::native_agent_get_report(env),
        Some(NativeFunction::AgentReport) => agent::native_agent_report(args, env),
        Some(NativeFunction::AgentSleep) => agent::native_agent_sleep(args, env),
        Some(NativeFunction::AgentMonotonicNow) => agent::native_agent_monotonic_now(env),
        Some(NativeFunction::AgentReceiveBroadcast) => {
            agent::native_agent_receive_broadcast(args, env)
        }
        Some(NativeFunction::AgentLeaving) => agent::native_agent_leaving(),
        _ => unreachable!("unexpected Agent native kind"),
    }
}

pub(super) fn bigint_to_locale_string(
    env: &mut crate::context::Context<'_>,
    info: CallInfo<'_>,
    _args: &[Value],
) -> Result<Value, RuntimeError> {
    bigint::native_bigint_prototype_to_string(info.this_value.clone(), &[], env)
}

pub(super) fn number_to_locale_string(
    env: &mut crate::context::Context<'_>,
    info: CallInfo<'_>,
    _args: &[Value],
) -> Result<Value, RuntimeError> {
    number::native_number_prototype_to_string(info.this_value.clone(), &[], env)
}

pub(super) fn string_to_lower(
    env: &mut crate::context::Context<'_>,
    info: CallInfo<'_>,
    _args: &[Value],
) -> Result<Value, RuntimeError> {
    string::native_string_prototype_to_lower_case(info.this_value.clone(), env)
}

pub(super) fn string_to_upper(
    env: &mut crate::context::Context<'_>,
    info: CallInfo<'_>,
    _args: &[Value],
) -> Result<Value, RuntimeError> {
    string::native_string_prototype_to_upper_case(info.this_value.clone(), env)
}

pub(super) fn string_to_string(
    env: &mut crate::context::Context<'_>,
    info: CallInfo<'_>,
    _args: &[Value],
) -> Result<Value, RuntimeError> {
    string::native_string_prototype_to_string(info.this_value.clone(), env)
}

pub(super) fn error_is_error(
    _env: &mut crate::context::Context<'_>,
    _info: CallInfo<'_>,
    args: &[Value],
) -> Result<Value, RuntimeError> {
    Ok(error::native_error_is_error(args))
}

pub(super) fn math_sum_precise(
    env: &mut crate::context::Context<'_>,
    _info: CallInfo<'_>,
    args: &[Value],
) -> Result<Value, RuntimeError> {
    math::native_math_sum_precise(args.first().cloned().unwrap_or(Value::undefined()), env)
}

pub(super) fn date_get(
    _env: &mut crate::context::Context<'_>,
    info: CallInfo<'_>,
    _args: &[Value],
) -> Result<Value, RuntimeError> {
    use crate::date::DateGetter;
    let getter = match info.callee.native_kind() {
        Some(NativeFunction::DatePrototypeGetTime | NativeFunction::DatePrototypeValueOf) => {
            DateGetter::Time
        }
        Some(NativeFunction::DatePrototypeGetTimezoneOffset) => DateGetter::TimezoneOffset,
        Some(NativeFunction::DatePrototypeGetYear) => DateGetter::Year,
        Some(NativeFunction::DatePrototypeGetUtcDate) => DateGetter::UtcDate,
        Some(NativeFunction::DatePrototypeGetUtcDay) => DateGetter::UtcDay,
        Some(NativeFunction::DatePrototypeGetUtcFullYear) => DateGetter::UtcFullYear,
        Some(NativeFunction::DatePrototypeGetUtcHours) => DateGetter::UtcHours,
        Some(NativeFunction::DatePrototypeGetUtcMilliseconds) => DateGetter::UtcMilliseconds,
        Some(NativeFunction::DatePrototypeGetUtcMinutes) => DateGetter::UtcMinutes,
        Some(NativeFunction::DatePrototypeGetUtcMonth) => DateGetter::UtcMonth,
        Some(NativeFunction::DatePrototypeGetUtcSeconds) => DateGetter::UtcSeconds,
        _ => unreachable!("unexpected Date getter native kind"),
    };
    crate::date::native_date_get(info.this_value.clone(), getter)
}

pub(super) fn date_set(
    env: &mut crate::context::Context<'_>,
    info: CallInfo<'_>,
    args: &[Value],
) -> Result<Value, RuntimeError> {
    let this = info.this_value.clone();
    match info.callee.native_kind() {
        Some(NativeFunction::DatePrototypeSetTime) => {
            crate::date::native_date_prototype_set_time(this, args, env)
        }
        Some(NativeFunction::DatePrototypeSetYear) => {
            crate::date::native_date_prototype_set_year(this, args, env)
        }
        Some(NativeFunction::DatePrototypeSetUtcFullYear) => {
            crate::date::set_utc_date_fields(this, args, 0, env)
        }
        Some(NativeFunction::DatePrototypeSetUtcMonth) => {
            crate::date::set_utc_date_fields(this, args, 1, env)
        }
        Some(NativeFunction::DatePrototypeSetUtcDate) => {
            crate::date::set_utc_date_fields(this, args, 2, env)
        }
        Some(NativeFunction::DatePrototypeSetUtcHours) => {
            crate::date::set_utc_time_fields(this, args, 0, env)
        }
        Some(NativeFunction::DatePrototypeSetUtcMinutes) => {
            crate::date::set_utc_time_fields(this, args, 1, env)
        }
        Some(NativeFunction::DatePrototypeSetUtcSeconds) => {
            crate::date::set_utc_time_fields(this, args, 2, env)
        }
        Some(NativeFunction::DatePrototypeSetUtcMilliseconds) => {
            crate::date::set_utc_time_fields(this, args, 3, env)
        }
        _ => unreachable!("unexpected Date setter native kind"),
    }
}

pub(super) fn date_format(
    _env: &mut crate::context::Context<'_>,
    info: CallInfo<'_>,
    _args: &[Value],
) -> Result<Value, RuntimeError> {
    use crate::date::DateFormatKind;
    let kind = match info.callee.native_kind() {
        Some(NativeFunction::DatePrototypeToISOString) => DateFormatKind::Iso,
        Some(NativeFunction::DatePrototypeToUtcString) => DateFormatKind::Utc,
        Some(NativeFunction::DatePrototypeToDateString) => DateFormatKind::Date,
        Some(NativeFunction::DatePrototypeToString) => DateFormatKind::Local,
        Some(NativeFunction::DatePrototypeToTimeString) => DateFormatKind::Time,
        _ => unreachable!("unexpected Date format native kind"),
    };
    crate::date::native_date_format(info.this_value.clone(), kind)
}

pub(super) fn date_to_json(
    env: &mut crate::context::Context<'_>,
    info: CallInfo<'_>,
    args: &[Value],
) -> Result<Value, RuntimeError> {
    crate::date::native_date_prototype_to_json(
        info.this_value.clone(),
        args.first().cloned().unwrap_or(Value::undefined()),
        env,
    )
}

pub(super) fn date_to_primitive(
    env: &mut crate::context::Context<'_>,
    info: CallInfo<'_>,
    args: &[Value],
) -> Result<Value, RuntimeError> {
    crate::date::native_date_prototype_to_primitive(
        info.this_value.clone(),
        args.first().cloned().unwrap_or(Value::undefined()),
        env,
    )
}

pub(super) fn map_iterator_next(
    env: &mut crate::context::Context<'_>,
    info: CallInfo<'_>,
    _args: &[Value],
) -> Result<Value, RuntimeError> {
    crate::map::native_map_iterator_next(env.realm(), info.this_value.clone())
}

pub(super) fn set_iterator_next(
    env: &mut crate::context::Context<'_>,
    info: CallInfo<'_>,
    _args: &[Value],
) -> Result<Value, RuntimeError> {
    crate::set::native_set_iterator_next(env.realm(), info.this_value.clone())
}

pub(super) fn proxy_revocable(
    env: &mut crate::context::Context<'_>,
    _info: CallInfo<'_>,
    args: &[Value],
) -> Result<Value, RuntimeError> {
    crate::proxy::native_proxy_revocable(env.realm(), args, env.realm().atoms())
}
