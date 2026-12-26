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
    Err(RuntimeError::msg(
        "ReferenceError: uninitialized lexical binding",
    ))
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

pub(super) fn bigint_cold(
    env: &mut crate::context::Context<'_>,
    info: CallInfo<'_>,
    args: &[Value],
) -> Result<Value, RuntimeError> {
    match info.callee.native_kind() {
        Some(NativeFunction::BigIntAsIntN) => bigint::native_bigint_as_int_n(args, env),
        Some(NativeFunction::BigIntAsUintN) => bigint::native_bigint_as_uint_n(args, env),
        Some(NativeFunction::BigIntPrototypeToLocaleString) => {
            bigint::native_bigint_prototype_to_string(info.this_value.clone(), &[], env)
        }
        Some(NativeFunction::BigIntPrototypeToString) => {
            bigint::native_bigint_prototype_to_string(info.this_value.clone(), args, env)
        }
        Some(NativeFunction::BigIntPrototypeValueOf) => {
            bigint::native_bigint_prototype_value_of(info.this_value.clone())
        }
        _ => unreachable!("unexpected BigInt native kind"),
    }
}

#[cold]
pub(super) fn boolean_cold(
    _env: &mut crate::context::Context<'_>,
    info: CallInfo<'_>,
    _args: &[Value],
) -> Result<Value, RuntimeError> {
    match info.callee.native_kind() {
        Some(NativeFunction::BooleanPrototypeToString) => {
            crate::boolean::native_boolean_prototype_to_string(info.this_value.clone())
        }
        Some(NativeFunction::BooleanPrototypeValueOf) => {
            crate::boolean::native_boolean_prototype_value_of(info.this_value.clone())
        }
        _ => unreachable!("unexpected Boolean native kind"),
    }
}

pub(super) fn number_predicates(
    _env: &mut crate::context::Context<'_>,
    info: CallInfo<'_>,
    args: &[Value],
) -> Result<Value, RuntimeError> {
    match info.callee.native_kind() {
        Some(NativeFunction::NumberIsFinite) => number::native_number_is_finite(args),
        Some(NativeFunction::NumberIsInteger) => number::native_number_is_integer(args),
        Some(NativeFunction::NumberIsNaN) => number::native_number_is_nan(args),
        Some(NativeFunction::NumberIsSafeInteger) => number::native_number_is_safe_integer(args),
        _ => unreachable!("unexpected Number predicate native kind"),
    }
}

#[cold]
pub(super) fn symbol_cold(
    env: &mut crate::context::Context<'_>,
    info: CallInfo<'_>,
    args: &[Value],
) -> Result<Value, RuntimeError> {
    use crate::symbol;
    match info.callee.native_kind() {
        Some(NativeFunction::SymbolFor) => symbol::native_symbol_for(args, env),
        Some(NativeFunction::SymbolKeyFor) => symbol::native_symbol_key_for(args, env),
        Some(NativeFunction::SymbolPrototypeDescription) => {
            symbol::native_symbol_prototype_description(info.this_value.clone())
        }
        Some(NativeFunction::SymbolPrototypeToPrimitive) => {
            symbol::native_symbol_prototype_to_primitive(info.this_value.clone())
        }
        Some(NativeFunction::SymbolPrototypeToString) => {
            symbol::native_symbol_prototype_to_string(info.this_value.clone())
        }
        Some(NativeFunction::SymbolPrototypeValueOf) => {
            symbol::native_symbol_prototype_value_of(info.this_value.clone())
        }
        _ => unreachable!("unexpected Symbol native kind"),
    }
}

#[cold]
pub(super) fn global_codec_cold(
    env: &mut crate::context::Context<'_>,
    info: CallInfo<'_>,
    args: &[Value],
) -> Result<Value, RuntimeError> {
    use crate::global::{self, GlobalUriOp};
    match info.callee.native_kind() {
        Some(NativeFunction::DecodeUri) => {
            global::native_global_uri(GlobalUriOp::DecodeUri, args, env)
        }
        Some(NativeFunction::DecodeUriComponent) => {
            global::native_global_uri(GlobalUriOp::DecodeUriComponent, args, env)
        }
        Some(NativeFunction::EncodeUri) => {
            global::native_global_uri(GlobalUriOp::EncodeUri, args, env)
        }
        Some(NativeFunction::EncodeUriComponent) => {
            global::native_global_uri(GlobalUriOp::EncodeUriComponent, args, env)
        }
        Some(NativeFunction::Escape) => global::native_global_escape(args, env),
        Some(NativeFunction::Unescape) => global::native_global_unescape(args, env),
        _ => unreachable!("unexpected global codec native kind"),
    }
}

#[cold]
pub(super) fn array_from_async_cold(
    env: &mut crate::context::Context<'_>,
    info: CallInfo<'_>,
    args: &[Value],
) -> Result<Value, RuntimeError> {
    use crate::array;
    match info.callee.native_kind() {
        Some(NativeFunction::ArrayFromAsyncArrayLikeMappedFulfilled) => {
            array::native_array_from_async_array_like_mapped_fulfilled(info.callee, args, env)
        }
        Some(NativeFunction::ArrayFromAsyncArrayLikeValueFulfilled) => {
            array::native_array_from_async_array_like_value_fulfilled(info.callee, args, env)
        }
        Some(NativeFunction::ArrayFromAsyncIteratorMappedFulfilled) => {
            array::native_array_from_async_iterator_mapped_fulfilled(info.callee, args, env)
        }
        Some(NativeFunction::ArrayFromAsyncIteratorRejected) => {
            array::native_array_from_async_iterator_rejected(info.callee, args, env)
        }
        Some(NativeFunction::ArrayFromAsyncIteratorStepFulfilled) => {
            array::native_array_from_async_iterator_step_fulfilled(info.callee, args, env)
        }
        Some(NativeFunction::ArrayFromAsyncRejected) => {
            array::native_array_from_async_rejected(info.callee, args, env)
        }
        _ => unreachable!("unexpected Array.fromAsync native kind"),
    }
}

#[cold]
pub(super) fn promise_reaction_cold(
    env: &mut crate::context::Context<'_>,
    info: CallInfo<'_>,
    args: &[Value],
) -> Result<Value, RuntimeError> {
    use crate::promise;
    match info.callee.native_kind() {
        Some(NativeFunction::PromiseAllResolveElement) => {
            promise::native_promise_all_resolve_element(info.callee, args, env)
        }
        Some(NativeFunction::PromiseAnyRejectElement) => {
            promise::any::native_promise_any_reject_element(info.callee, args, env)
        }
        Some(NativeFunction::PromiseAllSettledRejectElement) => {
            promise::all_settled::native_promise_all_settled_reject_element(info.callee, args, env)
        }
        Some(NativeFunction::PromiseAllSettledResolveElement) => {
            promise::all_settled::native_promise_all_settled_resolve_element(info.callee, args, env)
        }
        Some(NativeFunction::PromiseGetCapabilitiesExecutor) => {
            promise::native_get_capabilities_executor(info.callee, args, env)
        }
        Some(NativeFunction::PromisePrototypeFinallyFulfilled) => {
            promise::native_promise_finally_reaction(info.callee, args, false, env)
        }
        Some(NativeFunction::PromisePrototypeFinallyRejected) => {
            promise::native_promise_finally_reaction(info.callee, args, true, env)
        }
        Some(NativeFunction::PromisePrototypeFinallyValueThunk) => {
            promise::native_promise_finally_value_thunk(info.callee)
        }
        Some(NativeFunction::PromisePrototypeFinallyThrowerThunk) => {
            promise::native_promise_finally_thrower_thunk(info.callee)
        }
        _ => unreachable!("unexpected Promise reaction native kind"),
    }
}

#[cold]
pub(super) fn weak_collections_cold(
    env: &mut crate::context::Context<'_>,
    info: CallInfo<'_>,
    args: &[Value],
) -> Result<Value, RuntimeError> {
    use crate::{finalization_registry, weak_map, weak_ref, weak_set};
    let this = info.this_value.clone();
    match info.callee.native_kind() {
        Some(NativeFunction::WeakMapPrototypeDelete) => {
            weak_map::native_weak_map_prototype_delete(this, args)
        }
        Some(NativeFunction::WeakMapPrototypeGet) => {
            weak_map::native_weak_map_prototype_get(this, args)
        }
        Some(NativeFunction::WeakMapPrototypeGetOrInsert) => {
            weak_map::native_weak_map_prototype_get_or_insert(this, args, env)
        }
        Some(NativeFunction::WeakMapPrototypeGetOrInsertComputed) => {
            weak_map::native_weak_map_prototype_get_or_insert_computed(this, args, env)
        }
        Some(NativeFunction::WeakMapPrototypeHas) => {
            weak_map::native_weak_map_prototype_has(this, args)
        }
        Some(NativeFunction::WeakMapPrototypeSet) => {
            weak_map::native_weak_map_prototype_set(this, args, env)
        }
        Some(NativeFunction::WeakSetPrototypeAdd) => {
            weak_set::native_weak_set_prototype_add(this, args, env)
        }
        Some(NativeFunction::WeakSetPrototypeDelete) => {
            weak_set::native_weak_set_prototype_delete(this, args)
        }
        Some(NativeFunction::WeakSetPrototypeHas) => {
            weak_set::native_weak_set_prototype_has(this, args)
        }
        Some(NativeFunction::WeakRefPrototypeDeref) => {
            weak_ref::native_weak_ref_prototype_deref(this, env)
        }
        Some(NativeFunction::FinalizationRegistryPrototypeRegister) => {
            finalization_registry::native_finalization_registry_prototype_register(this, args, env)
        }
        Some(NativeFunction::FinalizationRegistryPrototypeUnregister) => {
            finalization_registry::native_finalization_registry_prototype_unregister(
                this, args, env,
            )
        }
        _ => unreachable!("unexpected weak collection native kind"),
    }
}

#[cold]
pub(super) fn reflect_cold(
    env: &mut crate::context::Context<'_>,
    info: CallInfo<'_>,
    args: &[Value],
) -> Result<Value, RuntimeError> {
    use crate::reflect;
    match info.callee.native_kind() {
        Some(NativeFunction::ReflectApply) => reflect::native_reflect_apply(args, env),
        Some(NativeFunction::ReflectConstruct) => reflect::native_reflect_construct(args, env),
        Some(NativeFunction::ReflectDefineProperty) => {
            reflect::native_reflect_define_property(args, env)
        }
        Some(NativeFunction::ReflectDeleteProperty) => {
            reflect::native_reflect_delete_property(args, env)
        }
        Some(NativeFunction::ReflectGet) => reflect::native_reflect_get(args, env),
        Some(NativeFunction::ReflectGetPrototypeOf) => {
            reflect::native_reflect_get_prototype_of(args, env)
        }
        Some(NativeFunction::ReflectGetOwnPropertyDescriptor) => {
            reflect::native_reflect_get_own_property_descriptor(args, env)
        }
        Some(NativeFunction::ReflectHas) => reflect::native_reflect_has(args, env),
        Some(NativeFunction::ReflectIsExtensible) => {
            reflect::native_reflect_is_extensible(args, env)
        }
        Some(NativeFunction::ReflectOwnKeys) => reflect::native_reflect_own_keys(args, env),
        Some(NativeFunction::ReflectPreventExtensions) => {
            reflect::native_reflect_prevent_extensions(args, env)
        }
        Some(NativeFunction::ReflectSet) => reflect::native_reflect_set(args, env),
        Some(NativeFunction::ReflectSetPrototypeOf) => {
            reflect::native_reflect_set_prototype_of(args, env)
        }
        _ => unreachable!("unexpected Reflect native kind"),
    }
}

pub(super) fn view_getters(
    _env: &mut crate::context::Context<'_>,
    info: CallInfo<'_>,
    _args: &[Value],
) -> Result<Value, RuntimeError> {
    let this = info.this_value.clone();
    match info.callee.native_kind() {
        Some(NativeFunction::TypedArrayPrototypeBuffer) => {
            typed_array::native_typed_array_prototype_buffer(this)
        }
        Some(NativeFunction::TypedArrayPrototypeByteLength) => {
            typed_array::native_typed_array_prototype_byte_length(this)
        }
        Some(NativeFunction::TypedArrayPrototypeByteOffset) => {
            typed_array::native_typed_array_prototype_byte_offset(this)
        }
        Some(NativeFunction::TypedArrayPrototypeLength) => {
            typed_array::native_typed_array_prototype_length(this)
        }
        Some(NativeFunction::TypedArrayPrototypeToStringTag) => {
            typed_array::native_typed_array_prototype_to_string_tag(this)
        }
        Some(NativeFunction::DataViewPrototypeBuffer) => {
            data_view::native_data_view_prototype_buffer(this)
        }
        Some(NativeFunction::DataViewPrototypeByteLength) => {
            data_view::native_data_view_prototype_byte_length(this)
        }
        Some(NativeFunction::DataViewPrototypeByteOffset) => {
            data_view::native_data_view_prototype_byte_offset(this)
        }
        _ => unreachable!("unexpected view getter native kind"),
    }
}

#[cold]
pub(super) fn uint8_encoding_cold(
    env: &mut crate::context::Context<'_>,
    info: CallInfo<'_>,
    args: &[Value],
) -> Result<Value, RuntimeError> {
    match info.callee.native_kind() {
        Some(NativeFunction::Uint8ArrayFromBase64) => {
            typed_array::native_uint8_array_from_base64(args, env)
        }
        Some(NativeFunction::Uint8ArrayFromHex) => {
            typed_array::native_uint8_array_from_hex(args, env)
        }
        Some(NativeFunction::Uint8ArrayPrototypeToBase64) => {
            typed_array::native_uint8_array_prototype_to_base64(info.this_value.clone(), args, env)
        }
        Some(NativeFunction::Uint8ArrayPrototypeToHex) => {
            typed_array::native_uint8_array_prototype_to_hex(info.this_value.clone())
        }
        Some(NativeFunction::Uint8ArrayPrototypeSetFromBase64) => {
            typed_array::native_uint8_array_prototype_set_from_base64(
                info.this_value.clone(),
                args,
                env,
            )
        }
        Some(NativeFunction::Uint8ArrayPrototypeSetFromHex) => {
            typed_array::native_uint8_array_prototype_set_from_hex(
                info.this_value.clone(),
                args,
                env,
            )
        }
        _ => unreachable!("unexpected Uint8Array encoding native kind"),
    }
}

#[cold]
pub(super) fn atomics_misc_cold(
    env: &mut crate::context::Context<'_>,
    info: CallInfo<'_>,
    args: &[Value],
) -> Result<Value, RuntimeError> {
    match info.callee.native_kind() {
        Some(NativeFunction::AtomicsCompareExchange) => {
            atomics::native_atomics_compare_exchange(args, env)
        }
        Some(NativeFunction::AtomicsIsLockFree) => atomics::native_atomics_is_lock_free(args, env),
        Some(NativeFunction::AtomicsLoad) => atomics::native_atomics_load(args, env),
        Some(NativeFunction::AtomicsNotify) => atomics::native_atomics_notify(args, env),
        Some(NativeFunction::AtomicsPause) => atomics::native_atomics_pause(args),
        Some(NativeFunction::AtomicsStore) => atomics::native_atomics_store(args, env),
        Some(NativeFunction::AtomicsWait) => atomics::native_atomics_wait(args, env),
        _ => unreachable!("unexpected Atomics native kind"),
    }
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

#[cold]
pub(super) fn cold_ctors(
    env: &mut crate::context::Context<'_>,
    info: CallInfo<'_>,
    args: &[Value],
) -> Result<Value, RuntimeError> {
    use crate::{boolean, finalization_registry, function, weak_ref};
    match info.callee.native_kind() {
        Some(NativeFunction::SharedArrayBuffer) => {
            array_buffer::native_shared_array_buffer(info.callee, args, info.is_construct, env)
        }
        Some(NativeFunction::WeakRef) => {
            weak_ref::native_weak_ref(info.callee, args, info.is_construct, env)
        }
        Some(NativeFunction::FinalizationRegistry) => {
            finalization_registry::native_finalization_registry(
                info.callee,
                args,
                info.is_construct,
                env,
            )
        }
        Some(NativeFunction::DisposableStack) => {
            disposable_stack::native_disposable_stack(info.callee, info.is_construct, env)
        }
        Some(NativeFunction::AsyncDisposableStack) => {
            disposable_stack::native_async_disposable_stack(info.callee, info.is_construct, env)
        }
        Some(NativeFunction::AggregateError) => error::native_aggregate_error(
            info.callee,
            info.this_value.clone(),
            args,
            info.is_construct,
            env,
        ),
        Some(NativeFunction::SuppressedError) => error::native_suppressed_error(
            info.callee,
            info.this_value.clone(),
            args,
            info.is_construct,
            env,
        ),
        Some(NativeFunction::Boolean) => boolean::native_boolean(
            info.callee,
            info.this_value.clone(),
            args,
            info.is_construct,
            env,
        ),
        Some(NativeFunction::BigInt) => bigint::native_bigint(args, info.is_construct, env),
        Some(NativeFunction::GeneratorFunction) => {
            function::native_generator_function(info.callee, args, info.is_construct, env)
        }
        Some(NativeFunction::AsyncFunction) => {
            function::native_async_function_constructor(info.callee, args, info.is_construct, env)
        }
        Some(NativeFunction::AsyncGeneratorFunction) => {
            function::native_async_generator_function_constructor(
                info.callee,
                args,
                info.is_construct,
                env,
            )
        }
        _ => unreachable!("unexpected cold constructor native kind"),
    }
}

#[cold]
pub(super) fn object_cold(
    env: &mut crate::context::Context<'_>,
    info: CallInfo<'_>,
    args: &[Value],
) -> Result<Value, RuntimeError> {
    use crate::object;
    match info.callee.native_kind() {
        Some(NativeFunction::ObjectDefineProperties) => {
            object::native_object_define_properties(args, env)
        }
        Some(NativeFunction::ObjectGetOwnPropertyDescriptors) => {
            object::native_object_get_own_property_descriptors(args, env)
        }
        Some(NativeFunction::ObjectGetOwnPropertySymbols) => {
            object::native_object_get_own_property_symbols(args, env)
        }
        Some(NativeFunction::ObjectGroupBy) => object::native_object_group_by(args, env),
        Some(NativeFunction::ObjectIsExtensible) => object::native_object_is_extensible(args, env),
        Some(NativeFunction::ObjectIsFrozen) => object::native_object_is_frozen(args, env),
        Some(NativeFunction::ObjectIsSealed) => object::native_object_is_sealed(args, env),
        Some(NativeFunction::ObjectPreventExtensions) => {
            object::native_object_prevent_extensions(args, env)
        }
        Some(NativeFunction::ObjectSeal) => object::native_object_seal(args, env),
        Some(NativeFunction::ObjectSetPrototypeOf) => {
            object::native_object_set_prototype_of(args, env)
        }
        Some(NativeFunction::ObjectPrototypeToLocaleString) => {
            object::native_object_prototype_to_locale_string(info.this_value.clone(), env)
        }
        Some(NativeFunction::ObjectPrototypeGetProto) => {
            object::native_object_prototype_get_proto(info.this_value.clone(), env)
        }
        Some(NativeFunction::ObjectPrototypeSetProto) => {
            object::native_object_prototype_set_proto(info.this_value.clone(), args, env)
        }
        Some(NativeFunction::ObjectPrototypeDefineGetter) => {
            object::native_object_prototype_define_getter(info.this_value.clone(), args, env)
        }
        Some(NativeFunction::ObjectPrototypeDefineSetter) => {
            object::native_object_prototype_define_setter(info.this_value.clone(), args, env)
        }
        Some(NativeFunction::ObjectPrototypeLookupGetter) => {
            object::native_object_prototype_lookup_getter(info.this_value.clone(), args, env)
        }
        Some(NativeFunction::ObjectPrototypeLookupSetter) => {
            object::native_object_prototype_lookup_setter(info.this_value.clone(), args, env)
        }
        _ => unreachable!("unexpected cold Object native kind"),
    }
}

#[cold]
pub(super) fn set_composition_cold(
    env: &mut crate::context::Context<'_>,
    info: CallInfo<'_>,
    args: &[Value],
) -> Result<Value, RuntimeError> {
    use crate::set;
    let this = info.this_value.clone();
    match info.callee.native_kind() {
        Some(NativeFunction::SetPrototypeDifference) => {
            set::native_set_prototype_difference(this, args, env)
        }
        Some(NativeFunction::SetPrototypeIntersection) => {
            set::native_set_prototype_intersection(this, args, env)
        }
        Some(NativeFunction::SetPrototypeIsDisjointFrom) => {
            set::native_set_prototype_is_disjoint_from(this, args, env)
        }
        Some(NativeFunction::SetPrototypeIsSubsetOf) => {
            set::native_set_prototype_is_subset_of(this, args, env)
        }
        Some(NativeFunction::SetPrototypeIsSupersetOf) => {
            set::native_set_prototype_is_superset_of(this, args, env)
        }
        Some(NativeFunction::SetPrototypeSymmetricDifference) => {
            set::native_set_prototype_symmetric_difference(this, args, env)
        }
        Some(NativeFunction::SetPrototypeUnion) => set::native_set_prototype_union(this, args, env),
        _ => unreachable!("unexpected Set composition native kind"),
    }
}

#[cold]
pub(super) fn typed_array_cold(
    env: &mut crate::context::Context<'_>,
    info: CallInfo<'_>,
    args: &[Value],
) -> Result<Value, RuntimeError> {
    let this = info.this_value.clone();
    match info.callee.native_kind() {
        Some(NativeFunction::TypedArrayFrom) => {
            typed_array::native_typed_array_from(this, args, env)
        }
        Some(NativeFunction::TypedArrayOf) => typed_array::native_typed_array_of(this, args, env),
        Some(NativeFunction::TypedArrayPrototypeKeys) => {
            typed_array::native_typed_array_prototype_keys(this, env)
        }
        Some(NativeFunction::TypedArrayPrototypeValues) => {
            typed_array::native_typed_array_prototype_values(this, env)
        }
        Some(NativeFunction::TypedArrayPrototypeEntries) => {
            typed_array::native_typed_array_prototype_entries(this, env)
        }
        Some(NativeFunction::TypedArrayPrototypeToString) => {
            typed_array::native_typed_array_prototype_to_string(this, args, env)
        }
        Some(NativeFunction::TypedArrayPrototypeToLocaleString) => {
            typed_array::native_typed_array_prototype_to_locale_string(this, args, env)
        }
        Some(NativeFunction::TypedArrayPrototypeToReversed) => {
            typed_array::native_typed_array_prototype_to_reversed(this, args, env)
        }
        Some(NativeFunction::TypedArrayPrototypeToSorted) => {
            typed_array::native_typed_array_prototype_to_sorted(this, args, env)
        }
        Some(NativeFunction::TypedArrayPrototypeWith) => {
            typed_array::native_typed_array_prototype_with(this, args, env)
        }
        Some(NativeFunction::TypedArrayPrototypeFindLast) => {
            typed_array::native_typed_array_prototype_find_last(this, args, env)
        }
        Some(NativeFunction::TypedArrayPrototypeFindLastIndex) => {
            typed_array::native_typed_array_prototype_find_last_index(this, args, env)
        }
        Some(NativeFunction::TypedArrayPrototypeCopyWithin) => {
            typed_array::native_typed_array_prototype_copy_within(this, args, env)
        }
        Some(NativeFunction::TypedArrayPrototypeReduceRight) => {
            typed_array::native_typed_array_prototype_reduce_right(this, args, env)
        }
        _ => unreachable!("unexpected cold TypedArray native kind"),
    }
}

#[cold]
pub(super) fn array_cold(
    env: &mut crate::context::Context<'_>,
    info: CallInfo<'_>,
    args: &[Value],
) -> Result<Value, RuntimeError> {
    use crate::array;
    let this = info.this_value.clone();
    match info.callee.native_kind() {
        Some(NativeFunction::ArrayFromAsync) => array::native_array_from_async(this, args, env),
        Some(NativeFunction::ArrayPrototypeToReversed) => {
            array::native_array_prototype_to_reversed(this, env)
        }
        Some(NativeFunction::ArrayPrototypeToSpliced) => {
            array::native_array_prototype_to_spliced(this, args, env)
        }
        Some(NativeFunction::ArrayPrototypeToSorted) => {
            array::native_array_prototype_to_sorted(this, args, env)
        }
        Some(NativeFunction::ArrayPrototypeWith) => {
            array::native_array_prototype_with(this, args, env)
        }
        Some(NativeFunction::ArrayPrototypeToLocaleString) => {
            array::native_array_prototype_to_locale_string(this, env)
        }
        Some(NativeFunction::ArrayPrototypeFindLast) => {
            array::native_array_prototype_find_last(this, args, env)
        }
        Some(NativeFunction::ArrayPrototypeFindLastIndex) => {
            array::native_array_prototype_find_last_index(this, args, env)
        }
        Some(NativeFunction::ArrayPrototypeCopyWithin) => {
            array::native_array_prototype_copy_within(this, args, env)
        }
        Some(NativeFunction::ArrayPrototypeFlat) => {
            array::native_array_prototype_flat(this, args, env)
        }
        _ => unreachable!("unexpected cold Array native kind"),
    }
}

#[cold]
pub(super) fn string_cold(
    env: &mut crate::context::Context<'_>,
    info: CallInfo<'_>,
    args: &[Value],
) -> Result<Value, RuntimeError> {
    match info.callee.native_kind() {
        Some(NativeFunction::StringRaw) => string::native_string_raw(args, env),
        Some(NativeFunction::StringPrototypeNormalize) => {
            string::native_string_prototype_normalize(info.this_value.clone(), args, env)
        }
        Some(NativeFunction::StringPrototypeLocaleCompare) => {
            string::native_string_prototype_locale_compare(info.this_value.clone(), args, env)
        }
        Some(NativeFunction::StringPrototypeIsWellFormed) => {
            string::native_string_prototype_is_well_formed(info.this_value.clone(), env)
        }
        Some(NativeFunction::StringPrototypeToWellFormed) => {
            string::native_string_prototype_to_well_formed(info.this_value.clone(), env)
        }
        Some(NativeFunction::StringPrototypeMatchAll) => {
            string::native_string_prototype_match_all(info.this_value.clone(), args, env)
        }
        _ => unreachable!("unexpected cold String native kind"),
    }
}

#[cold]
pub(super) fn regexp_cold(
    env: &mut crate::context::Context<'_>,
    info: CallInfo<'_>,
    args: &[Value],
) -> Result<Value, RuntimeError> {
    match info.callee.native_kind() {
        Some(NativeFunction::RegExpEscape) => regexp::native_regexp_escape(args),
        Some(NativeFunction::RegExpPrototypeCompile) => {
            regexp::native_regexp_prototype_compile(info.this_value.clone(), args, env)
        }
        Some(NativeFunction::RegExpPrototypeToString) => {
            regexp::native_regexp_prototype_to_string(info.this_value.clone())
        }
        Some(NativeFunction::RegExpPrototypeMatchAll) => {
            regexp::native_regexp_prototype_match_all(info.this_value.clone(), args, env)
        }
        Some(NativeFunction::RegExpPrototypeFlags) => {
            regexp::native_regexp_prototype_flags(info.callee, info.this_value.clone(), env)
        }
        Some(NativeFunction::RegExpPrototypeSource) => {
            regexp::native_regexp_prototype_source(info.callee, info.this_value.clone(), env)
        }
        Some(NativeFunction::RegExpStringIteratorPrototypeNext) => {
            regexp::native_regexp_string_iterator_next(info.this_value.clone(), env)
        }
        _ => unreachable!("unexpected cold RegExp native kind"),
    }
}

#[cold]
pub(super) fn misc_cold(
    env: &mut crate::context::Context<'_>,
    info: CallInfo<'_>,
    args: &[Value],
) -> Result<Value, RuntimeError> {
    use crate::{function, json, map, proxy};
    match info.callee.native_kind() {
        Some(NativeFunction::ArrayBufferIsView) => array_buffer::native_array_buffer_is_view(args),
        Some(NativeFunction::ProxyRevocable) => {
            proxy::native_proxy_revocable(env.realm(), args, env.realm().atoms())
        }
        Some(NativeFunction::ProxyRevoke) => proxy::native_proxy_revoke(info.callee),
        Some(NativeFunction::ErrorPrototypeToString) => {
            error::native_error_prototype_to_string(info.this_value.clone(), env)
        }
        Some(NativeFunction::JsonRawJson) => json::native_json_raw_json(args, env),
        Some(NativeFunction::JsonIsRawJson) => json::native_json_is_raw_json(args),
        Some(NativeFunction::FunctionPrototypeToString) => {
            function::native_function_prototype_to_string(info.this_value.clone())
        }
        Some(NativeFunction::FunctionPrototypeHasInstance) => {
            function::native_function_prototype_has_instance(info.this_value.clone(), args, env)
        }
        Some(NativeFunction::MapGroupBy) => map::native_map_group_by(args, env),
        Some(NativeFunction::MapPrototypeGetOrInsert) => {
            map::native_map_prototype_get_or_insert(info.this_value.clone(), args)
        }
        Some(NativeFunction::MapPrototypeGetOrInsertComputed) => {
            map::native_map_prototype_get_or_insert_computed(info.this_value.clone(), args, env)
        }
        Some(NativeFunction::NumberPrototypeToExponential) => {
            number::native_number_prototype_to_exponential(info.this_value.clone(), args, env)
        }
        Some(NativeFunction::NumberPrototypeToFixed) => {
            number::native_number_prototype_to_fixed(info.this_value.clone(), args, env)
        }
        Some(NativeFunction::NumberPrototypeToPrecision) => {
            number::native_number_prototype_to_precision(info.this_value.clone(), args, env)
        }
        Some(NativeFunction::NumberPrototypeToLocaleString) => {
            number::native_number_prototype_to_string(info.this_value.clone(), &[], env)
        }
        Some(NativeFunction::NumberPrototypeValueOf) => {
            number::native_number_prototype_value_of(info.this_value.clone())
        }
        Some(NativeFunction::Print) => global::native_global_print(args, env),
        _ => unreachable!("unexpected misc cold native kind"),
    }
}
