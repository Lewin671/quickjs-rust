//! Exhaustive installation-time binding; no operation selection occurs on call.
//!
//! Hot built-in methods bind directly to concrete `NativeEntry` functions via
//! `adapt!`; parameterized families and cold host/prototype groups bind to
//! shared dispatchers in `families.rs`.

use super::{CallInfo, NativeEntry, families};
use crate::{
    NativeFunction as N, RuntimeError, Value, array, array_buffer, atomics, bigint, boolean,
    data_view, date, disposable_stack, error, finalization_registry, function, global, json, map,
    math, number, object, promise, proxy, reflect, regexp, set, string, symbol, typed_array,
    weak_map, weak_ref, weak_set,
};

macro_rules! adapt {
    (this_args_env, $f:path) => {{
        fn e(
            env: &mut crate::context::Context<'_>,
            info: CallInfo<'_>,
            args: &[Value],
        ) -> Result<Value, RuntimeError> {
            $f(info.this_value.clone(), args, env)
        }
        e as NativeEntry
    }};
    (this_env, $f:path) => {{
        fn e(
            env: &mut crate::context::Context<'_>,
            info: CallInfo<'_>,
            _args: &[Value],
        ) -> Result<Value, RuntimeError> {
            $f(info.this_value.clone(), env)
        }
        e as NativeEntry
    }};
    (this_args, $f:path) => {{
        fn e(
            _env: &mut crate::context::Context<'_>,
            info: CallInfo<'_>,
            args: &[Value],
        ) -> Result<Value, RuntimeError> {
            $f(info.this_value.clone(), args)
        }
        e as NativeEntry
    }};
    (this, $f:path) => {{
        fn e(
            _env: &mut crate::context::Context<'_>,
            info: CallInfo<'_>,
            _args: &[Value],
        ) -> Result<Value, RuntimeError> {
            $f(info.this_value.clone())
        }
        e as NativeEntry
    }};
    (args_env, $f:path) => {{
        fn e(
            env: &mut crate::context::Context<'_>,
            _info: CallInfo<'_>,
            args: &[Value],
        ) -> Result<Value, RuntimeError> {
            $f(args, env)
        }
        e as NativeEntry
    }};
    (args, $f:path) => {{
        fn e(
            _env: &mut crate::context::Context<'_>,
            _info: CallInfo<'_>,
            args: &[Value],
        ) -> Result<Value, RuntimeError> {
            $f(args)
        }
        e as NativeEntry
    }};
    (ctor_this_args, $f:path) => {{
        fn e(
            env: &mut crate::context::Context<'_>,
            info: CallInfo<'_>,
            args: &[Value],
        ) -> Result<Value, RuntimeError> {
            $f(
                info.callee,
                info.this_value.clone(),
                args,
                info.is_construct,
                env,
            )
        }
        e as NativeEntry
    }};
    (ctor_args, $f:path) => {{
        fn e(
            env: &mut crate::context::Context<'_>,
            info: CallInfo<'_>,
            args: &[Value],
        ) -> Result<Value, RuntimeError> {
            $f(info.callee, args, info.is_construct, env)
        }
        e as NativeEntry
    }};
    (ctor_no_args, $f:path) => {{
        fn e(
            env: &mut crate::context::Context<'_>,
            info: CallInfo<'_>,
            _args: &[Value],
        ) -> Result<Value, RuntimeError> {
            $f(info.callee, info.is_construct, env)
        }
        e as NativeEntry
    }};
    (args_ctor_env, $f:path) => {{
        fn e(
            env: &mut crate::context::Context<'_>,
            info: CallInfo<'_>,
            args: &[Value],
        ) -> Result<Value, RuntimeError> {
            $f(args, info.is_construct, env)
        }
        e as NativeEntry
    }};
    (args_ctor, $f:path) => {{
        fn e(
            _env: &mut crate::context::Context<'_>,
            info: CallInfo<'_>,
            args: &[Value],
        ) -> Result<Value, RuntimeError> {
            $f(args, info.is_construct)
        }
        e as NativeEntry
    }};
    (callee_this_args_env, $f:path) => {{
        fn e(
            env: &mut crate::context::Context<'_>,
            info: CallInfo<'_>,
            args: &[Value],
        ) -> Result<Value, RuntimeError> {
            $f(info.callee, info.this_value.clone(), args, env)
        }
        e as NativeEntry
    }};
    (callee_this_env, $f:path) => {{
        fn e(
            env: &mut crate::context::Context<'_>,
            info: CallInfo<'_>,
            _args: &[Value],
        ) -> Result<Value, RuntimeError> {
            $f(info.callee, info.this_value.clone(), env)
        }
        e as NativeEntry
    }};
    (callee_args_env, $f:path) => {{
        fn e(
            env: &mut crate::context::Context<'_>,
            info: CallInfo<'_>,
            args: &[Value],
        ) -> Result<Value, RuntimeError> {
            $f(info.callee, args, env)
        }
        e as NativeEntry
    }};
    (callee_args, $f:path) => {{
        fn e(
            _env: &mut crate::context::Context<'_>,
            info: CallInfo<'_>,
            args: &[Value],
        ) -> Result<Value, RuntimeError> {
            $f(info.callee, args)
        }
        e as NativeEntry
    }};
    (callee, $f:path) => {{
        fn e(
            _env: &mut crate::context::Context<'_>,
            info: CallInfo<'_>,
            _args: &[Value],
        ) -> Result<Value, RuntimeError> {
            $f(info.callee)
        }
        e as NativeEntry
    }};
    (unit, $f:path) => {{
        fn e(
            _env: &mut crate::context::Context<'_>,
            _info: CallInfo<'_>,
            _args: &[Value],
        ) -> Result<Value, RuntimeError> {
            $f()
        }
        e as NativeEntry
    }};
}

pub(super) fn bind(native: N) -> NativeEntry {
    match native {
        N::UninitializedLexical => families::uninitialized_lexical,

        // Array
        N::Array => adapt!(ctor_args, array::native_array),
        N::ArrayFrom => adapt!(this_args_env, array::native_array_from),
        N::ArrayFromAsync => adapt!(this_args_env, array::native_array_from_async),
        N::ArrayFromAsyncArrayLikeMappedFulfilled => {
            adapt!(
                callee_args_env,
                array::native_array_from_async_array_like_mapped_fulfilled
            )
        }
        N::ArrayFromAsyncArrayLikeValueFulfilled => {
            adapt!(
                callee_args_env,
                array::native_array_from_async_array_like_value_fulfilled
            )
        }
        N::ArrayFromAsyncIteratorMappedFulfilled => {
            adapt!(
                callee_args_env,
                array::native_array_from_async_iterator_mapped_fulfilled
            )
        }
        N::ArrayFromAsyncIteratorRejected => {
            adapt!(
                callee_args_env,
                array::native_array_from_async_iterator_rejected
            )
        }
        N::ArrayFromAsyncIteratorStepFulfilled => {
            adapt!(
                callee_args_env,
                array::native_array_from_async_iterator_step_fulfilled
            )
        }
        N::ArrayFromAsyncRejected => {
            adapt!(callee_args_env, array::native_array_from_async_rejected)
        }
        N::ArrayIsArray => adapt!(args_env, array::native_array_is_array),
        N::ArrayOf => adapt!(this_args_env, array::native_array_of),
        N::ArrayPrototypeAt => adapt!(this_args_env, array::native_array_prototype_at),
        N::ArrayPrototypeConcat => adapt!(this_args_env, array::native_array_prototype_concat),
        N::ArrayPrototypeCopyWithin => {
            adapt!(this_args_env, array::native_array_prototype_copy_within)
        }
        N::ArrayPrototypeEntries => adapt!(this_env, array::native_array_prototype_entries),
        N::ArrayPrototypeEvery => adapt!(this_args_env, array::native_array_prototype_every),
        N::ArrayPrototypeFill => adapt!(this_args_env, array::native_array_prototype_fill),
        N::ArrayPrototypeFlat => adapt!(this_args_env, array::native_array_prototype_flat),
        N::ArrayPrototypeFlatMap => adapt!(this_args_env, array::native_array_prototype_flat_map),
        N::ArrayPrototypeFilter => adapt!(this_args_env, array::native_array_prototype_filter),
        N::ArrayPrototypeFind => adapt!(this_args_env, array::native_array_prototype_find),
        N::ArrayPrototypeFindIndex => {
            adapt!(this_args_env, array::native_array_prototype_find_index)
        }
        N::ArrayPrototypeFindLast => adapt!(this_args_env, array::native_array_prototype_find_last),
        N::ArrayPrototypeFindLastIndex => {
            adapt!(this_args_env, array::native_array_prototype_find_last_index)
        }
        N::ArrayPrototypeForEach => adapt!(this_args_env, array::native_array_prototype_for_each),
        N::ArrayPrototypeIncludes => adapt!(this_args_env, array::native_array_prototype_includes),
        N::ArrayPrototypeIndexOf => adapt!(this_args_env, array::native_array_prototype_index_of),
        N::ArrayPrototypeKeys => adapt!(this_env, array::native_array_prototype_keys),
        N::ArrayPrototypeLastIndexOf => {
            adapt!(this_args_env, array::native_array_prototype_last_index_of)
        }
        N::ArrayPrototypeJoin => adapt!(this_args_env, array::native_array_prototype_join),
        N::ArrayPrototypeMap => adapt!(this_args_env, array::native_array_prototype_map),
        N::ArrayPrototypePop => adapt!(this_env, array::native_array_prototype_pop),
        N::ArrayPrototypePush => adapt!(this_args_env, array::native_array_prototype_push),
        N::ArrayPrototypeReduce => adapt!(this_args_env, array::native_array_prototype_reduce),
        N::ArrayPrototypeReduceRight => {
            adapt!(this_args_env, array::native_array_prototype_reduce_right)
        }
        N::ArrayPrototypeReverse => adapt!(this_env, array::native_array_prototype_reverse),
        N::ArrayPrototypeShift => adapt!(this_env, array::native_array_prototype_shift),
        N::ArrayPrototypeSlice => adapt!(this_args_env, array::native_array_prototype_slice),
        N::ArrayPrototypeSome => adapt!(this_args_env, array::native_array_prototype_some),
        N::ArrayPrototypeSort => adapt!(this_args_env, array::native_array_prototype_sort),
        N::ArrayPrototypeSplice => adapt!(this_args_env, array::native_array_prototype_splice),
        N::ArrayPrototypeToLocaleString => {
            adapt!(this_env, array::native_array_prototype_to_locale_string)
        }
        N::ArrayPrototypeToString => adapt!(this_env, array::native_array_prototype_to_string),
        N::ArrayPrototypeToReversed => adapt!(this_env, array::native_array_prototype_to_reversed),
        N::ArrayPrototypeToSpliced => {
            adapt!(this_args_env, array::native_array_prototype_to_spliced)
        }
        N::ArrayPrototypeToSorted => adapt!(this_args_env, array::native_array_prototype_to_sorted),
        N::ArrayPrototypeUnshift => adapt!(this_args_env, array::native_array_prototype_unshift),
        N::ArrayPrototypeWith => adapt!(this_args_env, array::native_array_prototype_with),
        N::ArrayPrototypeValues => adapt!(this_env, array::native_array_prototype_values),
        N::ArrayIteratorPrototypeNext => adapt!(this_env, array::native_array_iterator_next),

        // ArrayBuffer / SharedArrayBuffer
        N::ArrayBuffer => adapt!(ctor_this_args, array_buffer::native_array_buffer),
        N::ArrayBufferIsView => adapt!(args, array_buffer::native_array_buffer_is_view),
        N::SharedArrayBuffer => adapt!(ctor_args, array_buffer::native_shared_array_buffer),
        N::ArrayBufferPrototypeByteLength
        | N::ArrayBufferPrototypeMaxByteLength
        | N::ArrayBufferPrototypeResizable
        | N::ArrayBufferPrototypeDetached
        | N::ArrayBufferPrototypeImmutable
        | N::ArrayBufferPrototypeResize
        | N::ArrayBufferPrototypeSlice
        | N::ArrayBufferPrototypeSliceToImmutable
        | N::ArrayBufferPrototypeTransfer
        | N::ArrayBufferPrototypeTransferToFixedLength
        | N::ArrayBufferPrototypeTransferToImmutable
        | N::SharedArrayBufferPrototypeByteLength
        | N::SharedArrayBufferPrototypeMaxByteLength
        | N::SharedArrayBufferPrototypeGrowable
        | N::SharedArrayBufferPrototypeGrow
        | N::SharedArrayBufferPrototypeSlice => families::array_buffer_proto_cold,

        // Atomics
        N::AtomicsAdd
        | N::AtomicsAnd
        | N::AtomicsExchange
        | N::AtomicsOr
        | N::AtomicsSub
        | N::AtomicsXor => families::atomics_rmw,
        N::AtomicsCompareExchange => adapt!(args_env, atomics::native_atomics_compare_exchange),
        N::AtomicsIsLockFree => adapt!(args_env, atomics::native_atomics_is_lock_free),
        N::AtomicsLoad => adapt!(args_env, atomics::native_atomics_load),
        N::AtomicsNotify => adapt!(args_env, atomics::native_atomics_notify),
        N::AtomicsPause => adapt!(args, atomics::native_atomics_pause),
        N::AtomicsStore => adapt!(args_env, atomics::native_atomics_store),
        N::AtomicsWait => adapt!(args_env, atomics::native_atomics_wait),

        // Test262 $262.agent
        #[cfg(feature = "agents")]
        N::AgentStart
        | N::AgentBroadcast
        | N::AgentGetReport
        | N::AgentReport
        | N::AgentSleep
        | N::AgentMonotonicNow
        | N::AgentReceiveBroadcast
        | N::AgentLeaving => families::agent_cold,

        // TypedArray
        N::TypedArray
        | N::Uint8Array
        | N::Int8Array
        | N::Uint8ClampedArray
        | N::Uint16Array
        | N::Int16Array
        | N::Uint32Array
        | N::Int32Array
        | N::Float32Array
        | N::Float64Array
        | N::BigInt64Array
        | N::BigUint64Array => families::typed_array_ctor,
        N::TypedArrayFrom => adapt!(this_args_env, typed_array::native_typed_array_from),
        N::TypedArrayOf => adapt!(this_args_env, typed_array::native_typed_array_of),
        N::TypedArrayPrototypeBuffer => {
            adapt!(this, typed_array::native_typed_array_prototype_buffer)
        }
        N::TypedArrayPrototypeByteLength => {
            adapt!(this, typed_array::native_typed_array_prototype_byte_length)
        }
        N::TypedArrayPrototypeByteOffset => {
            adapt!(this, typed_array::native_typed_array_prototype_byte_offset)
        }
        N::TypedArrayPrototypeLength => {
            adapt!(this, typed_array::native_typed_array_prototype_length)
        }
        N::TypedArrayPrototypeToStringTag => {
            adapt!(
                this,
                typed_array::native_typed_array_prototype_to_string_tag
            )
        }
        N::TypedArrayPrototypeAt => {
            adapt!(this_args_env, typed_array::native_typed_array_prototype_at)
        }
        N::TypedArrayPrototypeIndexOf => {
            adapt!(
                this_args_env,
                typed_array::native_typed_array_prototype_index_of
            )
        }
        N::TypedArrayPrototypeLastIndexOf => {
            adapt!(
                this_args_env,
                typed_array::native_typed_array_prototype_last_index_of
            )
        }
        N::TypedArrayPrototypeIncludes => {
            adapt!(
                this_args_env,
                typed_array::native_typed_array_prototype_includes
            )
        }
        N::TypedArrayPrototypeJoin => {
            adapt!(
                this_args_env,
                typed_array::native_typed_array_prototype_join
            )
        }
        N::TypedArrayPrototypeKeys => {
            adapt!(this_env, typed_array::native_typed_array_prototype_keys)
        }
        N::TypedArrayPrototypeValues => {
            adapt!(this_env, typed_array::native_typed_array_prototype_values)
        }
        N::TypedArrayPrototypeEntries => {
            adapt!(this_env, typed_array::native_typed_array_prototype_entries)
        }
        N::TypedArrayPrototypeForEach => {
            adapt!(
                this_args_env,
                typed_array::native_typed_array_prototype_for_each
            )
        }
        N::TypedArrayPrototypeMap => {
            adapt!(this_args_env, typed_array::native_typed_array_prototype_map)
        }
        N::TypedArrayPrototypeFilter => {
            adapt!(
                this_args_env,
                typed_array::native_typed_array_prototype_filter
            )
        }
        N::TypedArrayPrototypeReduce => {
            adapt!(
                this_args_env,
                typed_array::native_typed_array_prototype_reduce
            )
        }
        N::TypedArrayPrototypeReduceRight => {
            adapt!(
                this_args_env,
                typed_array::native_typed_array_prototype_reduce_right
            )
        }
        N::TypedArrayPrototypeSome => {
            adapt!(
                this_args_env,
                typed_array::native_typed_array_prototype_some
            )
        }
        N::TypedArrayPrototypeEvery => {
            adapt!(
                this_args_env,
                typed_array::native_typed_array_prototype_every
            )
        }
        N::TypedArrayPrototypeFind => {
            adapt!(
                this_args_env,
                typed_array::native_typed_array_prototype_find
            )
        }
        N::TypedArrayPrototypeFindIndex => {
            adapt!(
                this_args_env,
                typed_array::native_typed_array_prototype_find_index
            )
        }
        N::TypedArrayPrototypeFindLast => {
            adapt!(
                this_args_env,
                typed_array::native_typed_array_prototype_find_last
            )
        }
        N::TypedArrayPrototypeFindLastIndex => {
            adapt!(
                this_args_env,
                typed_array::native_typed_array_prototype_find_last_index
            )
        }
        N::TypedArrayPrototypeSlice => {
            adapt!(
                this_args_env,
                typed_array::native_typed_array_prototype_slice
            )
        }
        N::TypedArrayPrototypeSubarray => {
            adapt!(
                this_args_env,
                typed_array::native_typed_array_prototype_subarray
            )
        }
        N::TypedArrayPrototypeToString => {
            adapt!(
                this_args_env,
                typed_array::native_typed_array_prototype_to_string
            )
        }
        N::TypedArrayPrototypeToLocaleString => {
            adapt!(
                this_args_env,
                typed_array::native_typed_array_prototype_to_locale_string
            )
        }
        N::TypedArrayPrototypeSet => {
            adapt!(this_args_env, typed_array::native_typed_array_prototype_set)
        }
        N::TypedArrayPrototypeFill => {
            adapt!(
                this_args_env,
                typed_array::native_typed_array_prototype_fill
            )
        }
        N::TypedArrayPrototypeCopyWithin => {
            adapt!(
                this_args_env,
                typed_array::native_typed_array_prototype_copy_within
            )
        }
        N::TypedArrayPrototypeReverse => {
            adapt!(
                this_args_env,
                typed_array::native_typed_array_prototype_reverse
            )
        }
        N::TypedArrayPrototypeSort => {
            adapt!(
                this_args_env,
                typed_array::native_typed_array_prototype_sort
            )
        }
        N::TypedArrayPrototypeToReversed => {
            adapt!(
                this_args_env,
                typed_array::native_typed_array_prototype_to_reversed
            )
        }
        N::TypedArrayPrototypeToSorted => {
            adapt!(
                this_args_env,
                typed_array::native_typed_array_prototype_to_sorted
            )
        }
        N::TypedArrayPrototypeWith => {
            adapt!(
                this_args_env,
                typed_array::native_typed_array_prototype_with
            )
        }
        N::Uint8ArrayFromBase64 => adapt!(args_env, typed_array::native_uint8_array_from_base64),
        N::Uint8ArrayFromHex => adapt!(args_env, typed_array::native_uint8_array_from_hex),
        N::Uint8ArrayPrototypeToBase64 => {
            adapt!(
                this_args_env,
                typed_array::native_uint8_array_prototype_to_base64
            )
        }
        N::Uint8ArrayPrototypeToHex => {
            adapt!(this, typed_array::native_uint8_array_prototype_to_hex)
        }
        N::Uint8ArrayPrototypeSetFromBase64 => {
            adapt!(
                this_args_env,
                typed_array::native_uint8_array_prototype_set_from_base64
            )
        }
        N::Uint8ArrayPrototypeSetFromHex => {
            adapt!(
                this_args_env,
                typed_array::native_uint8_array_prototype_set_from_hex
            )
        }

        // DataView
        N::DataView => adapt!(ctor_this_args, data_view::native_data_view),
        N::DataViewPrototypeBuffer => adapt!(this, data_view::native_data_view_prototype_buffer),
        N::DataViewPrototypeByteLength => {
            adapt!(this, data_view::native_data_view_prototype_byte_length)
        }
        N::DataViewPrototypeByteOffset => {
            adapt!(this, data_view::native_data_view_prototype_byte_offset)
        }
        N::DataViewPrototypeGetInt8
        | N::DataViewPrototypeGetUint8
        | N::DataViewPrototypeGetInt16
        | N::DataViewPrototypeGetUint16
        | N::DataViewPrototypeGetInt32
        | N::DataViewPrototypeGetUint32
        | N::DataViewPrototypeGetFloat16
        | N::DataViewPrototypeGetFloat32
        | N::DataViewPrototypeGetFloat64
        | N::DataViewPrototypeGetBigInt64
        | N::DataViewPrototypeGetBigUint64 => families::data_view_get,
        N::DataViewPrototypeSetInt8
        | N::DataViewPrototypeSetUint8
        | N::DataViewPrototypeSetInt16
        | N::DataViewPrototypeSetUint16
        | N::DataViewPrototypeSetInt32
        | N::DataViewPrototypeSetUint32
        | N::DataViewPrototypeSetFloat16
        | N::DataViewPrototypeSetFloat32
        | N::DataViewPrototypeSetFloat64
        | N::DataViewPrototypeSetBigInt64
        | N::DataViewPrototypeSetBigUint64 => families::data_view_set,

        // DisposableStack / AsyncDisposableStack
        N::AsyncDisposableStack => {
            adapt!(
                ctor_no_args,
                disposable_stack::native_async_disposable_stack
            )
        }
        N::DisposableStack => adapt!(ctor_no_args, disposable_stack::native_disposable_stack),
        N::AsyncDisposableStackPrototypeAdopt
        | N::AsyncDisposableStackPrototypeDefer
        | N::AsyncDisposableStackPrototypeDisposed
        | N::AsyncDisposableStackPrototypeDisposeAsync
        | N::AsyncDisposableStackPrototypeMove
        | N::AsyncDisposableStackPrototypeUse
        | N::DisposableStackPrototypeAdopt
        | N::DisposableStackPrototypeDefer
        | N::DisposableStackPrototypeDisposed
        | N::DisposableStackPrototypeDispose
        | N::DisposableStackPrototypeMove
        | N::DisposableStackPrototypeUse => families::disposable_stack_proto_cold,

        // Test262 host shims
        N::IsHtmlDda
        | N::DetachArrayBuffer
        | N::EvalScript
        | N::Test262AssertSameValue
        | N::Test262VerifyProperty
        | N::Test262BuildString
        | N::Test262ToNumbers
        | N::Test262CompareArray
        | N::Test262AssertIteratorResult
        | N::Test262AssertPackedArray
        | N::Test262AssertNullProtoMutableObject
        | N::Test262AssertNativeFn
        | N::Test262CreateRealm
        | N::Test262Gc => families::test262_host_cold,

        // Shared identity getters
        N::IteratorPrototypeIterator | N::SpeciesGetter => families::return_this,

        // Iterator Helpers (direct NativeEntry implementations)
        N::Iterator => crate::iterator::iterator,
        N::IteratorFrom => crate::iterator::iterator_from,
        N::IteratorConcat => crate::iterator::iterator_concat,
        N::IteratorZip => crate::iterator::iterator_zip,
        N::IteratorZipKeyed => crate::iterator::iterator_zip_keyed,
        N::IteratorPrototypeToStringTagGet => crate::iterator::iterator_prototype_to_string_tag_get,
        N::IteratorPrototypeToStringTagSet => crate::iterator::iterator_prototype_to_string_tag_set,
        N::IteratorPrototypeConstructorGet => crate::iterator::iterator_prototype_constructor_get,
        N::IteratorPrototypeConstructorSet => crate::iterator::iterator_prototype_constructor_set,
        N::IteratorPrototypeMap => crate::iterator::iterator_prototype_map,
        N::IteratorPrototypeFilter => crate::iterator::iterator_prototype_filter,
        N::IteratorPrototypeTake => crate::iterator::iterator_prototype_take,
        N::IteratorPrototypeDrop => crate::iterator::iterator_prototype_drop,
        N::IteratorPrototypeFlatMap => crate::iterator::iterator_prototype_flat_map,
        N::IteratorPrototypeReduce => crate::iterator::iterator_prototype_reduce,
        N::IteratorPrototypeToArray => crate::iterator::iterator_prototype_to_array,
        N::IteratorPrototypeForEach => crate::iterator::iterator_prototype_for_each,
        N::IteratorPrototypeSome => crate::iterator::iterator_prototype_some,
        N::IteratorPrototypeEvery => crate::iterator::iterator_prototype_every,
        N::IteratorPrototypeFind => crate::iterator::iterator_prototype_find,
        N::IteratorPrototypeDispose => crate::iterator::iterator_prototype_dispose,
        N::IteratorHelperPrototypeNext => crate::iterator::iterator_helper_prototype_next,
        N::IteratorHelperPrototypeReturn => crate::iterator::iterator_helper_prototype_return,
        N::WrapForValidIteratorPrototypeNext => {
            crate::iterator::wrap_for_valid_iterator_prototype_next
        }
        N::WrapForValidIteratorPrototypeReturn => {
            crate::iterator::wrap_for_valid_iterator_prototype_return
        }

        // Boolean
        N::Boolean => adapt!(ctor_this_args, boolean::native_boolean),
        N::BooleanPrototypeToString => adapt!(this, boolean::native_boolean_prototype_to_string),
        N::BooleanPrototypeValueOf => adapt!(this, boolean::native_boolean_prototype_value_of),

        // Date
        N::Date => adapt!(ctor_this_args, date::native_date),
        N::DateNow => adapt!(unit, date::native_date_now),
        N::DateParse => adapt!(args_env, date::native_date_parse),
        N::DateUtc => adapt!(args_env, date::native_date_utc),
        N::DatePrototypeGetTimezoneOffset => {
            adapt!(this, date::native_date_prototype_get_timezone_offset)
        }
        N::DatePrototypeGetYear => adapt!(this, date::native_date_prototype_get_year),
        N::DatePrototypeGetUtcDate => adapt!(this, date::native_date_prototype_get_utc_date),
        N::DatePrototypeGetUtcDay => adapt!(this, date::native_date_prototype_get_utc_day),
        N::DatePrototypeGetUtcFullYear => {
            adapt!(this, date::native_date_prototype_get_utc_full_year)
        }
        N::DatePrototypeGetUtcHours => adapt!(this, date::native_date_prototype_get_utc_hours),
        N::DatePrototypeGetUtcMilliseconds => {
            adapt!(this, date::native_date_prototype_get_utc_milliseconds)
        }
        N::DatePrototypeGetUtcMinutes => adapt!(this, date::native_date_prototype_get_utc_minutes),
        N::DatePrototypeGetUtcMonth => adapt!(this, date::native_date_prototype_get_utc_month),
        N::DatePrototypeGetUtcSeconds => adapt!(this, date::native_date_prototype_get_utc_seconds),
        N::DatePrototypeGetTime => adapt!(this, date::native_date_prototype_get_time),
        N::DatePrototypeSetYear => adapt!(this_args_env, date::native_date_prototype_set_year),
        N::DatePrototypeSetTime => adapt!(this_args_env, date::native_date_prototype_set_time),
        N::DatePrototypeSetUtcDate => {
            adapt!(this_args_env, date::native_date_prototype_set_utc_date)
        }
        N::DatePrototypeSetUtcFullYear => {
            adapt!(this_args_env, date::native_date_prototype_set_utc_full_year)
        }
        N::DatePrototypeSetUtcHours => {
            adapt!(this_args_env, date::native_date_prototype_set_utc_hours)
        }
        N::DatePrototypeSetUtcMilliseconds => {
            adapt!(
                this_args_env,
                date::native_date_prototype_set_utc_milliseconds
            )
        }
        N::DatePrototypeSetUtcMinutes => {
            adapt!(this_args_env, date::native_date_prototype_set_utc_minutes)
        }
        N::DatePrototypeSetUtcMonth => {
            adapt!(this_args_env, date::native_date_prototype_set_utc_month)
        }
        N::DatePrototypeSetUtcSeconds => {
            adapt!(this_args_env, date::native_date_prototype_set_utc_seconds)
        }
        N::DatePrototypeToDateString => adapt!(this, date::native_date_prototype_to_date_string),
        N::DatePrototypeToISOString => adapt!(this, date::native_date_prototype_to_iso_string),
        N::DatePrototypeToJson => families::date_to_json,
        N::DatePrototypeToPrimitive => families::date_to_primitive,
        N::DatePrototypeToString => adapt!(this, date::native_date_prototype_to_string),
        N::DatePrototypeToTimeString => adapt!(this, date::native_date_prototype_to_time_string),
        N::DatePrototypeToUtcString => adapt!(this, date::native_date_prototype_to_utc_string),
        N::DatePrototypeValueOf => adapt!(this, date::native_date_prototype_value_of),

        // Error
        N::Error
        | N::EvalError
        | N::RangeError
        | N::ReferenceError
        | N::SyntaxError
        | N::TypeError
        | N::UriError => families::error_ctor,
        N::AggregateError => adapt!(ctor_this_args, error::native_aggregate_error),
        N::SuppressedError => adapt!(ctor_this_args, error::native_suppressed_error),
        N::ErrorIsError => families::error_is_error,
        N::ErrorPrototypeToString => adapt!(this_env, error::native_error_prototype_to_string),

        // Global functions
        N::DecodeUri => adapt!(args_env, global::native_global_decode_uri),
        N::DecodeUriComponent => adapt!(args_env, global::native_global_decode_uri_component),
        N::EncodeUri => adapt!(args_env, global::native_global_encode_uri),
        N::EncodeUriComponent => adapt!(args_env, global::native_global_encode_uri_component),
        N::Eval => adapt!(args_env, global::native_global_eval),
        N::Escape => adapt!(args_env, global::native_global_escape),
        N::Unescape => adapt!(args_env, global::native_global_unescape),
        N::GlobalIsFinite => adapt!(args_env, global::native_global_is_finite),
        N::GlobalIsNaN => adapt!(args_env, global::native_global_is_nan),
        N::Print => adapt!(args_env, global::native_global_print),

        // Math
        N::MathAbs
        | N::MathAcos
        | N::MathAcosh
        | N::MathAsin
        | N::MathAsinh
        | N::MathAtan
        | N::MathAtanh
        | N::MathCbrt
        | N::MathCeil
        | N::MathCos
        | N::MathCosh
        | N::MathExp
        | N::MathExpm1
        | N::MathFloor
        | N::MathLog
        | N::MathLog1p
        | N::MathLog10
        | N::MathLog2
        | N::MathSin
        | N::MathSinh
        | N::MathSqrt
        | N::MathTan
        | N::MathTanh
        | N::MathTrunc => families::math_unary,
        N::MathAtan2 => adapt!(args_env, math::native_math_atan2),
        N::MathClz32 => adapt!(args_env, math::native_math_clz32),
        N::MathF16round => adapt!(args_env, math::native_math_f16round),
        N::MathFround => adapt!(args_env, math::native_math_fround),
        N::MathHypot => adapt!(args_env, math::native_math_hypot),
        N::MathImul => adapt!(args_env, math::native_math_imul),
        N::MathMax => adapt!(args_env, math::native_math_max),
        N::MathMin => adapt!(args_env, math::native_math_min),
        N::MathPow => adapt!(args_env, math::native_math_pow),
        N::MathRandom => adapt!(unit, math::native_math_random),
        N::MathRound => adapt!(args_env, math::native_math_round),
        N::MathSign => adapt!(args_env, math::native_math_sign),
        N::MathSumPrecise => families::math_sum_precise,

        // Function / Generator / Async
        N::Function => adapt!(ctor_this_args, function::native_function),
        N::FunctionPrototype => families::return_undefined,
        N::GeneratorFunction => adapt!(ctor_args, function::native_generator_function),
        N::GeneratorPrototypeNext => crate::generator::generator_prototype_next,
        N::GeneratorPrototypeReturn => crate::generator::generator_prototype_return,
        N::GeneratorPrototypeThrow => crate::generator::generator_prototype_throw,
        N::AsyncFunction => adapt!(ctor_args, function::native_async_function_constructor),
        N::AsyncGeneratorFunction => {
            adapt!(
                ctor_args,
                function::native_async_generator_function_constructor
            )
        }
        N::AsyncFunctionAwaitFulfilled => crate::async_function::async_function_await_fulfilled,
        N::AsyncFunctionAwaitRejected => crate::async_function::async_function_await_rejected,
        N::AsyncGeneratorPrototypeNext => crate::async_generator::async_generator_prototype_next,
        N::AsyncGeneratorPrototypeReturn => {
            crate::async_generator::async_generator_prototype_return
        }
        N::AsyncGeneratorPrototypeThrow => crate::async_generator::async_generator_prototype_throw,
        N::AsyncGeneratorPrototypeAsyncIterator => {
            crate::async_generator::async_generator_prototype_async_iterator
        }
        N::AsyncIteratorPrototypeAsyncDispose => {
            crate::async_generator::async_iterator_prototype_async_dispose
        }
        N::AsyncDisposeReturnUndefined => crate::async_generator::async_dispose_return_undefined,
        N::AsyncGeneratorAwaitFulfilled => crate::async_generator::async_generator_await_fulfilled,
        N::AsyncGeneratorAwaitRejected => crate::async_generator::async_generator_await_rejected,
        N::AsyncGeneratorYieldFulfilled => crate::async_generator::async_generator_yield_fulfilled,
        N::AsyncGeneratorYieldRejected => crate::async_generator::async_generator_yield_rejected,
        N::AsyncGeneratorReturnResumeFulfilled => {
            crate::async_generator::async_generator_return_resume_fulfilled
        }
        N::AsyncGeneratorReturnResumeRejected => {
            crate::async_generator::async_generator_return_resume_rejected
        }
        N::AsyncGeneratorReturnFulfilled => {
            crate::async_generator::async_generator_return_fulfilled
        }
        N::AsyncGeneratorReturnRejected => crate::async_generator::async_generator_return_rejected,
        N::AsyncFromSyncIteratorValueFulfilled => {
            crate::async_generator::async_from_sync_iterator_value_fulfilled
        }
        N::AsyncFromSyncIteratorValueRejected => {
            crate::async_generator::async_from_sync_iterator_value_rejected
        }
        N::AsyncFromSyncIteratorNext => crate::async_generator::async_from_sync_iterator_next,
        N::AsyncFromSyncIteratorReturn => crate::async_generator::async_from_sync_iterator_return,
        N::AsyncFromSyncIteratorThrow => crate::async_generator::async_from_sync_iterator_throw,
        N::FunctionPrototypeApply => {
            adapt!(this_args_env, function::native_function_prototype_apply)
        }
        N::FunctionPrototypeBind => adapt!(this_args_env, function::native_function_prototype_bind),
        N::FunctionPrototypeCall => adapt!(this_args_env, function::native_function_prototype_call),
        N::FunctionPrototypeHasInstance => {
            adapt!(
                this_args_env,
                function::native_function_prototype_has_instance
            )
        }
        N::FunctionPrototypeToString => adapt!(this, function::native_function_prototype_to_string),
        N::MappedArgumentGet => adapt!(callee, function::native_mapped_argument_get),
        N::MappedArgumentSet => adapt!(callee_args, function::native_mapped_argument_set),
        N::ThrowTypeError => adapt!(unit, function::native_throw_type_error),

        // JSON
        N::JsonParse => adapt!(args_env, json::native_json_parse),
        N::JsonRawJson => adapt!(args_env, json::native_json_raw_json),
        N::JsonIsRawJson => adapt!(args, json::native_json_is_raw_json),
        N::JsonStringify => adapt!(args_env, json::native_json_stringify),

        // Map / Set / Weak collections / FinalizationRegistry
        N::Map => adapt!(ctor_args, map::native_map),
        N::MapGroupBy => adapt!(args_env, map::native_map_group_by),
        N::MapPrototypeClear => adapt!(this, map::native_map_prototype_clear),
        N::MapPrototypeDelete => adapt!(this_args, map::native_map_prototype_delete),
        N::MapPrototypeEntries => adapt!(this_env, map::native_map_prototype_entries),
        N::MapPrototypeForEach => adapt!(this_args_env, map::native_map_prototype_for_each),
        N::MapPrototypeGet => adapt!(this_args, map::native_map_prototype_get),
        N::MapPrototypeGetOrInsert => adapt!(this_args, map::native_map_prototype_get_or_insert),
        N::MapPrototypeGetOrInsertComputed => {
            adapt!(
                this_args_env,
                map::native_map_prototype_get_or_insert_computed
            )
        }
        N::MapPrototypeHas => adapt!(this_args, map::native_map_prototype_has),
        N::MapPrototypeKeys => adapt!(this_env, map::native_map_prototype_keys),
        N::MapPrototypeSet => adapt!(this_args, map::native_map_prototype_set),
        N::MapPrototypeSize => adapt!(this, map::native_map_prototype_size),
        N::MapPrototypeValues => adapt!(this_env, map::native_map_prototype_values),
        N::MapIteratorPrototypeNext => families::map_iterator_next,

        N::WeakMap => adapt!(ctor_args, weak_map::native_weak_map),
        N::WeakMapPrototypeDelete => adapt!(this_args, weak_map::native_weak_map_prototype_delete),
        N::WeakMapPrototypeGet => adapt!(this_args, weak_map::native_weak_map_prototype_get),
        N::WeakMapPrototypeGetOrInsert => {
            adapt!(
                this_args_env,
                weak_map::native_weak_map_prototype_get_or_insert
            )
        }
        N::WeakMapPrototypeGetOrInsertComputed => {
            adapt!(
                this_args_env,
                weak_map::native_weak_map_prototype_get_or_insert_computed
            )
        }
        N::WeakMapPrototypeHas => adapt!(this_args, weak_map::native_weak_map_prototype_has),
        N::WeakMapPrototypeSet => adapt!(this_args_env, weak_map::native_weak_map_prototype_set),

        N::FinalizationRegistry => {
            adapt!(
                ctor_args,
                finalization_registry::native_finalization_registry
            )
        }
        N::FinalizationRegistryPrototypeRegister => {
            adapt!(
                this_args_env,
                finalization_registry::native_finalization_registry_prototype_register
            )
        }
        N::FinalizationRegistryPrototypeUnregister => {
            adapt!(
                this_args_env,
                finalization_registry::native_finalization_registry_prototype_unregister
            )
        }

        N::WeakRef => adapt!(ctor_args, weak_ref::native_weak_ref),
        N::WeakRefPrototypeDeref => adapt!(this_env, weak_ref::native_weak_ref_prototype_deref),

        N::WeakSet => adapt!(ctor_args, weak_set::native_weak_set),
        N::WeakSetPrototypeAdd => adapt!(this_args_env, weak_set::native_weak_set_prototype_add),
        N::WeakSetPrototypeDelete => adapt!(this_args, weak_set::native_weak_set_prototype_delete),
        N::WeakSetPrototypeHas => adapt!(this_args, weak_set::native_weak_set_prototype_has),

        N::Set => adapt!(ctor_args, set::native_set),
        N::SetPrototypeAdd => adapt!(this_args, set::native_set_prototype_add),
        N::SetPrototypeClear => adapt!(this, set::native_set_prototype_clear),
        N::SetPrototypeDelete => adapt!(this_args, set::native_set_prototype_delete),
        N::SetPrototypeDifference => adapt!(this_args_env, set::native_set_prototype_difference),
        N::SetPrototypeEntries => adapt!(this_env, set::native_set_prototype_entries),
        N::SetPrototypeForEach => adapt!(this_args_env, set::native_set_prototype_for_each),
        N::SetPrototypeHas => adapt!(this_args, set::native_set_prototype_has),
        N::SetPrototypeIntersection => {
            adapt!(this_args_env, set::native_set_prototype_intersection)
        }
        N::SetPrototypeIsDisjointFrom => {
            adapt!(this_args_env, set::native_set_prototype_is_disjoint_from)
        }
        N::SetPrototypeIsSubsetOf => adapt!(this_args_env, set::native_set_prototype_is_subset_of),
        N::SetPrototypeIsSupersetOf => {
            adapt!(this_args_env, set::native_set_prototype_is_superset_of)
        }
        N::SetPrototypeSize => adapt!(this, set::native_set_prototype_size),
        N::SetPrototypeSymmetricDifference => {
            adapt!(
                this_args_env,
                set::native_set_prototype_symmetric_difference
            )
        }
        N::SetPrototypeUnion => adapt!(this_args_env, set::native_set_prototype_union),
        N::SetPrototypeValues => adapt!(this_env, set::native_set_prototype_values),
        N::SetIteratorPrototypeNext => families::set_iterator_next,

        // BigInt / Number
        N::BigInt => adapt!(args_ctor_env, bigint::native_bigint),
        N::BigIntAsIntN => adapt!(args_env, bigint::native_bigint_as_int_n),
        N::BigIntAsUintN => adapt!(args_env, bigint::native_bigint_as_uint_n),
        N::BigIntPrototypeToLocaleString => families::bigint_to_locale_string,
        N::BigIntPrototypeToString => {
            adapt!(this_args_env, bigint::native_bigint_prototype_to_string)
        }
        N::BigIntPrototypeValueOf => adapt!(this, bigint::native_bigint_prototype_value_of),

        N::Number => adapt!(ctor_this_args, number::native_number),
        N::NumberIsFinite => adapt!(args, number::native_number_is_finite),
        N::NumberIsInteger => adapt!(args, number::native_number_is_integer),
        N::NumberIsNaN => adapt!(args, number::native_number_is_nan),
        N::NumberIsSafeInteger => adapt!(args, number::native_number_is_safe_integer),
        N::NumberPrototypeToExponential => {
            adapt!(
                this_args_env,
                number::native_number_prototype_to_exponential
            )
        }
        N::NumberPrototypeToFixed => {
            adapt!(this_args_env, number::native_number_prototype_to_fixed)
        }
        N::NumberPrototypeToLocaleString => families::number_to_locale_string,
        N::NumberPrototypeToPrecision => {
            adapt!(this_args_env, number::native_number_prototype_to_precision)
        }
        N::NumberPrototypeToString => {
            adapt!(this_args_env, number::native_number_prototype_to_string)
        }
        N::NumberPrototypeValueOf => adapt!(this, number::native_number_prototype_value_of),
        N::ParseFloat => adapt!(args_env, number::native_parse_float),
        N::ParseInt => adapt!(args_env, number::native_parse_int),

        // Promise
        N::Promise => adapt!(ctor_this_args, promise::native_promise),
        N::PromiseAll => adapt!(this_args_env, promise::native_promise_all),
        N::PromiseAny => adapt!(callee_this_args_env, promise::any::native_promise_any),
        N::PromiseAnyRejectElement => {
            adapt!(
                callee_args_env,
                promise::any::native_promise_any_reject_element
            )
        }
        N::PromiseAllSettled => {
            adapt!(
                this_args_env,
                promise::all_settled::native_promise_all_settled
            )
        }
        N::PromiseAllSettledRejectElement => {
            adapt!(
                callee_args_env,
                promise::all_settled::native_promise_all_settled_reject_element
            )
        }
        N::PromiseAllSettledResolveElement => {
            adapt!(
                callee_args_env,
                promise::all_settled::native_promise_all_settled_resolve_element
            )
        }
        N::PromiseAllResolveElement => {
            adapt!(callee_args_env, promise::native_promise_all_resolve_element)
        }
        N::PromiseGetCapabilitiesExecutor => {
            adapt!(callee_args_env, promise::native_get_capabilities_executor)
        }
        N::PromisePrototypeCatch => adapt!(callee_this_args_env, promise::native_promise_catch),
        N::PromisePrototypeFinally => adapt!(callee_this_args_env, promise::native_promise_finally),
        N::PromisePrototypeFinallyFulfilled => {
            adapt!(callee_args_env, promise::native_promise_finally_fulfilled)
        }
        N::PromisePrototypeFinallyRejected => {
            adapt!(callee_args_env, promise::native_promise_finally_rejected)
        }
        N::PromisePrototypeFinallyValueThunk => {
            adapt!(callee, promise::native_promise_finally_value_thunk)
        }
        N::PromisePrototypeFinallyThrowerThunk => {
            adapt!(callee, promise::native_promise_finally_thrower_thunk)
        }
        N::PromisePrototypeThen => adapt!(callee_this_args_env, promise::native_promise_then),
        N::PromiseRace => adapt!(this_args_env, promise::native_promise_race),
        N::PromiseReject => adapt!(this_args_env, promise::native_promise_reject),
        N::PromiseResolve => adapt!(this_args_env, promise::native_promise_resolve),
        N::PromiseRejectFunction => {
            adapt!(callee_args_env, promise::native_promise_reject_function)
        }
        N::PromiseResolveFunction => {
            adapt!(callee_args_env, promise::native_promise_resolve_function)
        }
        N::PromiseTry => adapt!(callee_this_args_env, promise::r#try::native_promise_try),
        N::PromiseWithResolvers => {
            adapt!(
                callee_this_env,
                promise::with_resolvers::native_promise_with_resolvers
            )
        }

        // Proxy
        N::Proxy => adapt!(args_ctor, proxy::native_proxy),
        N::ProxyRevocable => families::proxy_revocable,
        N::ProxyRevoke => adapt!(callee, proxy::native_proxy_revoke),

        // Object
        N::Object => adapt!(ctor_this_args, object::native_object),
        N::ObjectAssign => adapt!(args_env, object::native_object_assign),
        N::ObjectCreate => adapt!(args_env, object::native_object_create),
        N::ObjectDefineProperties => adapt!(args_env, object::native_object_define_properties),
        N::ObjectDefineProperty => adapt!(args_env, object::native_object_define_property),
        N::ObjectGetOwnPropertyDescriptor => {
            adapt!(args_env, object::native_object_get_own_property_descriptor)
        }
        N::ObjectGetOwnPropertyDescriptors => {
            adapt!(args_env, object::native_object_get_own_property_descriptors)
        }
        N::ObjectGetPrototypeOf => adapt!(args_env, object::native_object_get_prototype_of),
        N::ObjectGetOwnPropertyNames => {
            adapt!(args_env, object::native_object_get_own_property_names)
        }
        N::ObjectGetOwnPropertySymbols => {
            adapt!(args_env, object::native_object_get_own_property_symbols)
        }
        N::ObjectFromEntries => adapt!(args_env, object::native_object_from_entries),
        N::ObjectGroupBy => adapt!(args_env, object::native_object_group_by),
        N::ObjectHasOwn => adapt!(args_env, object::native_object_has_own),
        N::ObjectFreeze => adapt!(args_env, object::native_object_freeze),
        N::ObjectIs => adapt!(args, object::native_object_is),
        N::ObjectIsExtensible => adapt!(args_env, object::native_object_is_extensible),
        N::ObjectIsFrozen => adapt!(args_env, object::native_object_is_frozen),
        N::ObjectIsSealed => adapt!(args_env, object::native_object_is_sealed),
        N::ObjectPreventExtensions => adapt!(args_env, object::native_object_prevent_extensions),
        N::ObjectSeal => adapt!(args_env, object::native_object_seal),
        N::ObjectSetPrototypeOf => adapt!(args_env, object::native_object_set_prototype_of),
        N::ObjectEntries => adapt!(args_env, object::native_object_entries),
        N::ObjectKeys => adapt!(args_env, object::native_object_keys),
        N::ObjectValues => adapt!(args_env, object::native_object_values),
        N::ObjectPrototypeHasOwnProperty => {
            adapt!(
                this_args_env,
                object::native_object_prototype_has_own_property
            )
        }
        N::ObjectPrototypeIsPrototypeOf => {
            adapt!(
                this_args_env,
                object::native_object_prototype_is_prototype_of
            )
        }
        N::ObjectPrototypePropertyIsEnumerable => {
            adapt!(
                this_args_env,
                object::native_object_prototype_property_is_enumerable
            )
        }
        N::ObjectPrototypeToString => adapt!(this_env, object::native_object_prototype_to_string),
        N::ObjectPrototypeToLocaleString => {
            adapt!(this_env, object::native_object_prototype_to_locale_string)
        }
        N::ObjectPrototypeValueOf => adapt!(this_env, object::native_object_prototype_value_of),
        N::ObjectPrototypeGetProto => adapt!(this_env, object::native_object_prototype_get_proto),
        N::ObjectPrototypeSetProto => {
            adapt!(this_args_env, object::native_object_prototype_set_proto)
        }
        N::ObjectPrototypeDefineGetter => {
            adapt!(this_args_env, object::native_object_prototype_define_getter)
        }
        N::ObjectPrototypeDefineSetter => {
            adapt!(this_args_env, object::native_object_prototype_define_setter)
        }
        N::ObjectPrototypeLookupGetter => {
            adapt!(this_args_env, object::native_object_prototype_lookup_getter)
        }
        N::ObjectPrototypeLookupSetter => {
            adapt!(this_args_env, object::native_object_prototype_lookup_setter)
        }

        // Reflect
        N::ReflectApply => adapt!(args_env, reflect::native_reflect_apply),
        N::ReflectConstruct => adapt!(args_env, reflect::native_reflect_construct),
        N::ReflectDefineProperty => adapt!(args_env, reflect::native_reflect_define_property),
        N::ReflectDeleteProperty => adapt!(args_env, reflect::native_reflect_delete_property),
        N::ReflectGet => adapt!(args_env, reflect::native_reflect_get),
        N::ReflectGetPrototypeOf => adapt!(args_env, reflect::native_reflect_get_prototype_of),
        N::ReflectGetOwnPropertyDescriptor => {
            adapt!(
                args_env,
                reflect::native_reflect_get_own_property_descriptor
            )
        }
        N::ReflectHas => adapt!(args_env, reflect::native_reflect_has),
        N::ReflectIsExtensible => adapt!(args_env, reflect::native_reflect_is_extensible),
        N::ReflectOwnKeys => adapt!(args_env, reflect::native_reflect_own_keys),
        N::ReflectPreventExtensions => adapt!(args_env, reflect::native_reflect_prevent_extensions),
        N::ReflectSet => adapt!(args_env, reflect::native_reflect_set),
        N::ReflectSetPrototypeOf => adapt!(args_env, reflect::native_reflect_set_prototype_of),

        // RegExp
        N::RegExp => adapt!(ctor_this_args, regexp::native_regexp),
        N::RegExpEscape => adapt!(args, regexp::native_regexp_escape),
        N::RegExpPrototypeCompile => adapt!(this_args_env, regexp::native_regexp_prototype_compile),
        N::RegExpPrototypeDotAll
        | N::RegExpPrototypeGlobal
        | N::RegExpPrototypeHasIndices
        | N::RegExpPrototypeIgnoreCase
        | N::RegExpPrototypeMultiline
        | N::RegExpPrototypeSticky
        | N::RegExpPrototypeUnicode
        | N::RegExpPrototypeUnicodeSets => families::regexp_flag,
        N::RegExpPrototypeExec => adapt!(this_args_env, regexp::native_regexp_prototype_exec),
        N::RegExpPrototypeFlags => adapt!(callee_this_env, regexp::native_regexp_prototype_flags),
        N::RegExpPrototypeMatch => adapt!(this_args_env, regexp::native_regexp_prototype_match),
        N::RegExpPrototypeMatchAll => {
            adapt!(this_args_env, regexp::native_regexp_prototype_match_all)
        }
        N::RegExpPrototypeReplace => adapt!(this_args_env, regexp::native_regexp_prototype_replace),
        N::RegExpPrototypeSearch => adapt!(this_args_env, regexp::native_regexp_prototype_search),
        N::RegExpPrototypeSplit => adapt!(this_args_env, regexp::native_regexp_prototype_split),
        N::RegExpPrototypeSource => adapt!(callee_this_env, regexp::native_regexp_prototype_source),
        N::RegExpPrototypeTest => adapt!(this_args_env, regexp::native_regexp_prototype_test),
        N::RegExpPrototypeToString => adapt!(this, regexp::native_regexp_prototype_to_string),
        N::RegExpStringIteratorPrototypeNext => {
            adapt!(this_env, regexp::native_regexp_string_iterator_next)
        }

        // String
        N::String => adapt!(ctor_this_args, string::native_string),
        N::StringFromCharCode => adapt!(args_env, string::native_string_from_char_code),
        N::StringFromCodePoint => adapt!(args_env, string::native_string_from_code_point),
        N::StringRaw => adapt!(args_env, string::native_string_raw),
        N::StringPrototypeAt => adapt!(this_args_env, string::native_string_prototype_at),
        N::StringPrototypeAnchor
        | N::StringPrototypeBig
        | N::StringPrototypeBlink
        | N::StringPrototypeBold
        | N::StringPrototypeFixed
        | N::StringPrototypeFontcolor
        | N::StringPrototypeFontsize
        | N::StringPrototypeItalics
        | N::StringPrototypeLink
        | N::StringPrototypeSmall
        | N::StringPrototypeStrike
        | N::StringPrototypeSub
        | N::StringPrototypeSup => families::string_html,
        N::StringPrototypeCharAt => adapt!(this_args_env, string::native_string_prototype_char_at),
        N::StringPrototypeCharCodeAt => {
            adapt!(this_args_env, string::native_string_prototype_char_code_at)
        }
        N::StringPrototypeCodePointAt => {
            adapt!(this_args_env, string::native_string_prototype_code_point_at)
        }
        N::StringPrototypeConcat => adapt!(this_args_env, string::native_string_prototype_concat),
        N::StringPrototypeEndsWith => {
            adapt!(this_args_env, string::native_string_prototype_ends_with)
        }
        N::StringPrototypeIncludes => {
            adapt!(this_args_env, string::native_string_prototype_includes)
        }
        N::StringPrototypeIndexOf => {
            adapt!(this_args_env, string::native_string_prototype_index_of)
        }
        N::StringPrototypeIterator => adapt!(this_env, string::native_string_prototype_iterator),
        N::StringPrototypeIsWellFormed => {
            adapt!(this_env, string::native_string_prototype_is_well_formed)
        }
        N::StringIteratorPrototypeNext => adapt!(this, string::native_string_iterator_next),
        N::StringPrototypeLastIndexOf => {
            adapt!(this_args_env, string::native_string_prototype_last_index_of)
        }
        N::StringPrototypeLocaleCompare => {
            adapt!(
                this_args_env,
                string::native_string_prototype_locale_compare
            )
        }
        N::StringPrototypeMatch => adapt!(this_args_env, string::native_string_prototype_match),
        N::StringPrototypeMatchAll => {
            adapt!(this_args_env, string::native_string_prototype_match_all)
        }
        N::StringPrototypeNormalize => {
            adapt!(this_args_env, string::native_string_prototype_normalize)
        }
        N::StringPrototypePadEnd | N::StringPrototypePadStart => families::string_pad,
        N::StringPrototypeRepeat => adapt!(this_args_env, string::native_string_prototype_repeat),
        N::StringPrototypeReplace => adapt!(this_args_env, string::native_string_prototype_replace),
        N::StringPrototypeReplaceAll => {
            adapt!(this_args_env, string::native_string_prototype_replace_all)
        }
        N::StringPrototypeSearch => adapt!(this_args_env, string::native_string_prototype_search),
        N::StringPrototypeSlice => adapt!(this_args_env, string::native_string_prototype_slice),
        N::StringPrototypeSplit => adapt!(this_args_env, string::native_string_prototype_split),
        N::StringPrototypeStartsWith => {
            adapt!(this_args_env, string::native_string_prototype_starts_with)
        }
        N::StringPrototypeSubstr => adapt!(this_args_env, string::native_string_prototype_substr),
        N::StringPrototypeSubstring => {
            adapt!(this_args_env, string::native_string_prototype_substring)
        }
        N::StringPrototypeToLowerCase | N::StringPrototypeToLocaleLowerCase => {
            families::string_to_lower
        }
        N::StringPrototypeToUpperCase | N::StringPrototypeToLocaleUpperCase => {
            families::string_to_upper
        }
        N::StringPrototypeToString | N::StringPrototypeValueOf => families::string_to_string,
        N::StringPrototypeTrim => adapt!(this_env, string::native_string_prototype_trim),
        N::StringPrototypeTrimEnd => adapt!(this_env, string::native_string_prototype_trim_end),
        N::StringPrototypeTrimStart => adapt!(this_env, string::native_string_prototype_trim_start),
        N::StringPrototypeToWellFormed => {
            adapt!(this_env, string::native_string_prototype_to_well_formed)
        }

        // Symbol
        N::Symbol => adapt!(ctor_args, symbol::native_symbol),
        N::SymbolFor => adapt!(args_env, symbol::native_symbol_for),
        N::SymbolKeyFor => adapt!(args_env, symbol::native_symbol_key_for),
        N::SymbolPrototypeDescription => adapt!(this, symbol::native_symbol_prototype_description),
        N::SymbolPrototypeToPrimitive => adapt!(this, symbol::native_symbol_prototype_to_primitive),
        N::SymbolPrototypeToString => adapt!(this, symbol::native_symbol_prototype_to_string),
        N::SymbolPrototypeValueOf => adapt!(this, symbol::native_symbol_prototype_value_of),
    }
}
