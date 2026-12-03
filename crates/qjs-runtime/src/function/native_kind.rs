#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum NativeFunction {
    /// Internal marker used in closure capture maps for lexical bindings that
    /// exist but are still in the temporal dead zone.
    UninitializedLexical,
    Array,
    ArrayFrom,
    ArrayFromAsync,
    ArrayFromAsyncArrayLikeMappedFulfilled,
    ArrayFromAsyncArrayLikeValueFulfilled,
    ArrayFromAsyncIteratorMappedFulfilled,
    ArrayFromAsyncIteratorRejected,
    ArrayFromAsyncIteratorStepFulfilled,
    ArrayFromAsyncRejected,
    ArrayIsArray,
    ArrayOf,
    ArrayPrototypeAt,
    ArrayPrototypeConcat,
    ArrayPrototypeCopyWithin,
    ArrayPrototypeEntries,
    ArrayPrototypeEvery,
    ArrayPrototypeFill,
    ArrayPrototypeFlat,
    ArrayPrototypeFlatMap,
    ArrayPrototypeFilter,
    ArrayPrototypeFind,
    ArrayPrototypeFindIndex,
    ArrayPrototypeFindLast,
    ArrayPrototypeFindLastIndex,
    ArrayPrototypeForEach,
    ArrayPrototypeIncludes,
    ArrayPrototypeIndexOf,
    ArrayPrototypeKeys,
    ArrayPrototypeLastIndexOf,
    ArrayPrototypeJoin,
    ArrayPrototypeMap,
    ArrayPrototypePop,
    ArrayPrototypePush,
    ArrayPrototypeReduce,
    ArrayPrototypeReduceRight,
    ArrayPrototypeReverse,
    ArrayPrototypeShift,
    ArrayPrototypeSlice,
    ArrayPrototypeSome,
    ArrayPrototypeSort,
    ArrayPrototypeSplice,
    ArrayPrototypeToLocaleString,
    ArrayPrototypeToString,
    ArrayPrototypeToReversed,
    ArrayPrototypeToSpliced,
    ArrayPrototypeToSorted,
    ArrayPrototypeUnshift,
    ArrayPrototypeWith,
    ArrayPrototypeValues,
    ArrayIteratorPrototypeNext,
    ArrayBuffer,
    ArrayBufferIsView,
    ArrayBufferPrototypeByteLength,
    ArrayBufferPrototypeMaxByteLength,
    ArrayBufferPrototypeResizable,
    ArrayBufferPrototypeDetached,
    ArrayBufferPrototypeImmutable,
    ArrayBufferPrototypeResize,
    ArrayBufferPrototypeSlice,
    ArrayBufferPrototypeSliceToImmutable,
    ArrayBufferPrototypeTransfer,
    ArrayBufferPrototypeTransferToFixedLength,
    ArrayBufferPrototypeTransferToImmutable,
    SharedArrayBuffer,
    SharedArrayBufferPrototypeByteLength,
    SharedArrayBufferPrototypeMaxByteLength,
    SharedArrayBufferPrototypeGrowable,
    SharedArrayBufferPrototypeGrow,
    SharedArrayBufferPrototypeSlice,
    AtomicsAdd,
    AtomicsAnd,
    AtomicsCompareExchange,
    AtomicsExchange,
    AtomicsIsLockFree,
    AtomicsLoad,
    AtomicsNotify,
    AtomicsOr,
    AtomicsPause,
    AtomicsStore,
    AtomicsSub,
    AtomicsWait,
    AtomicsXor,
    // Test262 `$262.agent` multi-agent harness primitives (agents feature only).
    #[cfg(feature = "agents")]
    AgentStart,
    #[cfg(feature = "agents")]
    AgentBroadcast,
    #[cfg(feature = "agents")]
    AgentGetReport,
    #[cfg(feature = "agents")]
    AgentReport,
    #[cfg(feature = "agents")]
    AgentSleep,
    #[cfg(feature = "agents")]
    AgentMonotonicNow,
    #[cfg(feature = "agents")]
    AgentReceiveBroadcast,
    #[cfg(feature = "agents")]
    AgentLeaving,
    TypedArray,
    // %TypedArray% static methods.
    TypedArrayFrom,
    TypedArrayOf,
    TypedArrayPrototypeBuffer,
    TypedArrayPrototypeByteLength,
    TypedArrayPrototypeByteOffset,
    TypedArrayPrototypeLength,
    TypedArrayPrototypeToStringTag,
    // Batch 1: iteration / read family.
    TypedArrayPrototypeAt,
    TypedArrayPrototypeIndexOf,
    TypedArrayPrototypeLastIndexOf,
    TypedArrayPrototypeIncludes,
    TypedArrayPrototypeJoin,
    TypedArrayPrototypeKeys,
    TypedArrayPrototypeValues,
    TypedArrayPrototypeEntries,
    TypedArrayPrototypeForEach,
    TypedArrayPrototypeMap,
    TypedArrayPrototypeFilter,
    TypedArrayPrototypeReduce,
    TypedArrayPrototypeReduceRight,
    TypedArrayPrototypeSome,
    TypedArrayPrototypeEvery,
    TypedArrayPrototypeFind,
    TypedArrayPrototypeFindIndex,
    TypedArrayPrototypeFindLast,
    TypedArrayPrototypeFindLastIndex,
    TypedArrayPrototypeSlice,
    TypedArrayPrototypeSubarray,
    TypedArrayPrototypeToString,
    TypedArrayPrototypeToLocaleString,
    // Batch 2: write / order family.
    TypedArrayPrototypeSet,
    TypedArrayPrototypeFill,
    TypedArrayPrototypeCopyWithin,
    TypedArrayPrototypeReverse,
    TypedArrayPrototypeSort,
    TypedArrayPrototypeToReversed,
    TypedArrayPrototypeToSorted,
    TypedArrayPrototypeWith,
    Uint8ArrayFromBase64,
    Uint8ArrayFromHex,
    Uint8ArrayPrototypeToBase64,
    Uint8ArrayPrototypeToHex,
    Uint8ArrayPrototypeSetFromBase64,
    Uint8ArrayPrototypeSetFromHex,
    DataView,
    DataViewPrototypeBuffer,
    DataViewPrototypeByteLength,
    DataViewPrototypeByteOffset,
    DataViewPrototypeGetInt8,
    DataViewPrototypeGetUint8,
    DataViewPrototypeGetInt16,
    DataViewPrototypeGetUint16,
    DataViewPrototypeGetInt32,
    DataViewPrototypeGetUint32,
    DataViewPrototypeGetFloat16,
    DataViewPrototypeGetFloat32,
    DataViewPrototypeGetFloat64,
    DataViewPrototypeGetBigInt64,
    DataViewPrototypeGetBigUint64,
    DataViewPrototypeSetInt8,
    DataViewPrototypeSetUint8,
    DataViewPrototypeSetInt16,
    DataViewPrototypeSetUint16,
    DataViewPrototypeSetInt32,
    DataViewPrototypeSetUint32,
    DataViewPrototypeSetFloat16,
    DataViewPrototypeSetFloat32,
    DataViewPrototypeSetFloat64,
    DataViewPrototypeSetBigInt64,
    DataViewPrototypeSetBigUint64,
    AsyncDisposableStack,
    AsyncDisposableStackPrototypeAdopt,
    AsyncDisposableStackPrototypeDefer,
    AsyncDisposableStackPrototypeDisposed,
    AsyncDisposableStackPrototypeDisposeAsync,
    AsyncDisposableStackPrototypeMove,
    AsyncDisposableStackPrototypeUse,
    DisposableStack,
    DisposableStackPrototypeAdopt,
    DisposableStackPrototypeDefer,
    DisposableStackPrototypeDisposed,
    DisposableStackPrototypeDispose,
    DisposableStackPrototypeMove,
    DisposableStackPrototypeUse,
    Uint8Array,
    Int8Array,
    Uint8ClampedArray,
    Uint16Array,
    Int16Array,
    Uint32Array,
    Int32Array,
    Float32Array,
    Float64Array,
    BigInt64Array,
    BigUint64Array,
    IsHtmlDda,
    DetachArrayBuffer,
    EvalScript,
    IteratorPrototypeIterator,
    // %Iterator% intrinsic (ES2025 Iterator Helpers).
    Iterator,
    IteratorFrom,
    IteratorConcat,
    IteratorZip,
    IteratorZipKeyed,
    IteratorPrototypeToStringTagGet,
    IteratorPrototypeToStringTagSet,
    IteratorPrototypeConstructorGet,
    IteratorPrototypeConstructorSet,
    IteratorPrototypeMap,
    IteratorPrototypeFilter,
    IteratorPrototypeTake,
    IteratorPrototypeDrop,
    IteratorPrototypeFlatMap,
    IteratorPrototypeReduce,
    IteratorPrototypeToArray,
    IteratorPrototypeForEach,
    IteratorPrototypeSome,
    IteratorPrototypeEvery,
    IteratorPrototypeFind,
    IteratorPrototypeDispose,
    IteratorHelperPrototypeNext,
    IteratorHelperPrototypeReturn,
    WrapForValidIteratorPrototypeNext,
    WrapForValidIteratorPrototypeReturn,
    Boolean,
    BooleanPrototypeToString,
    BooleanPrototypeValueOf,
    Date,
    DateNow,
    DateParse,
    DatePrototypeGetTimezoneOffset,
    DatePrototypeGetYear,
    DatePrototypeGetUtcDate,
    DatePrototypeGetUtcDay,
    DatePrototypeGetUtcFullYear,
    DatePrototypeGetUtcHours,
    DatePrototypeGetUtcMilliseconds,
    DatePrototypeGetUtcMinutes,
    DatePrototypeGetUtcMonth,
    DatePrototypeGetUtcSeconds,
    DatePrototypeGetTime,
    DatePrototypeSetYear,
    DatePrototypeSetTime,
    DatePrototypeSetUtcDate,
    DatePrototypeSetUtcFullYear,
    DatePrototypeSetUtcHours,
    DatePrototypeSetUtcMilliseconds,
    DatePrototypeSetUtcMinutes,
    DatePrototypeSetUtcMonth,
    DatePrototypeSetUtcSeconds,
    DatePrototypeToDateString,
    DatePrototypeToISOString,
    DatePrototypeToJson,
    DatePrototypeToPrimitive,
    DatePrototypeToString,
    DatePrototypeToTimeString,
    DatePrototypeToUtcString,
    DatePrototypeValueOf,
    DateUtc,
    Error,
    ErrorIsError,
    ErrorPrototypeToString,
    AggregateError,
    SuppressedError,
    DecodeUri,
    DecodeUriComponent,
    EncodeUri,
    EncodeUriComponent,
    EvalError,
    Eval,
    Escape,
    MathAbs,
    MathAcos,
    MathAcosh,
    MathAsin,
    MathAsinh,
    MathAtan,
    MathAtan2,
    MathAtanh,
    MathCbrt,
    MathCeil,
    MathClz32,
    MathCos,
    MathCosh,
    MathExp,
    MathExpm1,
    MathF16round,
    MathFloor,
    MathFround,
    MathHypot,
    MathImul,
    MathLog,
    MathLog1p,
    MathLog10,
    MathLog2,
    MathMax,
    MathMin,
    MathPow,
    MathRandom,
    MathRound,
    MathSign,
    MathSin,
    MathSinh,
    MathSqrt,
    MathSumPrecise,
    MathTan,
    MathTanh,
    MathTrunc,
    /// `%Function.prototype%`: callable intrinsic that returns `undefined`.
    FunctionPrototype,
    /// `%GeneratorFunction%`: reachable through generator function
    /// `.constructor`, but not exposed as a global binding.
    GeneratorFunction,
    GeneratorPrototypeNext,
    GeneratorPrototypeReturn,
    GeneratorPrototypeThrow,
    /// `%AsyncFunction%`: reachable through async function `.constructor`, but
    /// not exposed as a global binding.
    AsyncFunction,
    /// `%AsyncGeneratorFunction%`: reachable through async generator function
    /// `.constructor`, but not exposed as a global binding.
    AsyncGeneratorFunction,
    /// Resumes a suspended async function with the fulfilled value of the
    /// awaited promise (`await` onFulfilled reaction).
    AsyncFunctionAwaitFulfilled,
    /// Resumes a suspended async function with a throw completion carrying the
    /// rejection reason of the awaited promise (`await` onRejected reaction).
    AsyncFunctionAwaitRejected,
    /// `%AsyncGeneratorPrototype%.next`: enqueues a resume-next request and
    /// returns a promise of the next iterator result.
    AsyncGeneratorPrototypeNext,
    /// `%AsyncGeneratorPrototype%.return`: enqueues a resume-return request.
    AsyncGeneratorPrototypeReturn,
    /// `%AsyncGeneratorPrototype%.throw`: enqueues a resume-throw request.
    AsyncGeneratorPrototypeThrow,
    /// `%AsyncGeneratorPrototype%[Symbol.asyncIterator]`: returns `this`.
    AsyncGeneratorPrototypeAsyncIterator,
    /// `%AsyncIteratorPrototype%[Symbol.asyncDispose]`: calls the iterator's
    /// `return` method (if any) and resolves the returned promise with undefined
    /// once it settles (proposal-explicit-resource-management).
    AsyncIteratorPrototypeAsyncDispose,
    /// Internal fulfillment reaction for `%AsyncIteratorPrototype%[Symbol
    /// .asyncDispose]`: the `unwrap` closure that discards the awaited `return`
    /// result and yields undefined.
    AsyncDisposeReturnUndefined,
    /// Internal `await` fulfillment reaction inside an async generator body:
    /// resumes the body with the fulfilled value and continues draining.
    AsyncGeneratorAwaitFulfilled,
    /// Internal `await` rejection reaction inside an async generator body:
    /// resumes the body with an injected throw and continues draining.
    AsyncGeneratorAwaitRejected,
    /// Fulfillment reaction for a `yield`'s implicit operand await: resolves the
    /// front request with `{ value, done: false }` and drains the next request.
    AsyncGeneratorYieldFulfilled,
    /// Rejection reaction for a `yield`'s implicit operand await: resumes the
    /// body with a throw at the yield site (per AsyncGeneratorYield).
    AsyncGeneratorYieldRejected,
    /// Fulfillment reaction for `.return(value)` while an async generator is
    /// suspended at a plain `yield`: resumes with a return completion.
    AsyncGeneratorReturnResumeFulfilled,
    /// Rejection reaction for `.return(value)` while an async generator is
    /// suspended at a plain `yield`: resumes with a throw completion at the
    /// yield site.
    AsyncGeneratorReturnResumeRejected,
    /// Fulfillment reaction for a completed async-generator `return(value)`:
    /// resolves the front request with `{ value, done: true }` after unwrapping.
    AsyncGeneratorReturnFulfilled,
    /// Rejection reaction for a completed async-generator `return(value)`:
    /// rejects the front request with the unwrapping rejection reason.
    AsyncGeneratorReturnRejected,
    /// Fulfillment reaction for `CreateAsyncFromSyncIterator`'s value await:
    /// resolves the wrapper promise with `{ value, done }`.
    AsyncFromSyncIteratorValueFulfilled,
    /// Rejection reaction for `CreateAsyncFromSyncIterator`'s value await:
    /// rejects the wrapper promise with the rejection reason.
    AsyncFromSyncIteratorValueRejected,
    /// The `next`/`return`/`throw` methods of a CreateAsyncFromSyncIterator
    /// wrapper object: forwards to the sync iterator and awaits each value.
    AsyncFromSyncIteratorNext,
    AsyncFromSyncIteratorReturn,
    AsyncFromSyncIteratorThrow,
    GlobalIsFinite,
    GlobalIsNaN,
    Test262AssertSameValue,
    Test262VerifyProperty,
    Test262BuildString,
    Test262ToNumbers,
    Test262CompareArray,
    Test262AssertIteratorResult,
    Test262AssertPackedArray,
    Test262AssertNullProtoMutableObject,
    Test262AssertNativeFn,
    Test262CreateRealm,
    Test262Gc,
    Print,
    Function,
    FunctionPrototypeApply,
    FunctionPrototypeBind,
    FunctionPrototypeCall,
    FunctionPrototypeHasInstance,
    FunctionPrototypeToString,
    MappedArgumentGet,
    MappedArgumentSet,
    ThrowTypeError,
    JsonParse,
    JsonRawJson,
    JsonIsRawJson,
    JsonStringify,
    Map,
    MapGroupBy,
    MapPrototypeClear,
    MapPrototypeDelete,
    MapPrototypeEntries,
    MapPrototypeForEach,
    MapPrototypeGet,
    MapPrototypeGetOrInsert,
    MapPrototypeGetOrInsertComputed,
    MapPrototypeHas,
    MapPrototypeKeys,
    MapPrototypeSet,
    MapPrototypeSize,
    MapPrototypeValues,
    MapIteratorPrototypeNext,
    WeakMap,
    WeakMapPrototypeDelete,
    WeakMapPrototypeGet,
    WeakMapPrototypeGetOrInsert,
    WeakMapPrototypeGetOrInsertComputed,
    WeakMapPrototypeHas,
    WeakMapPrototypeSet,
    FinalizationRegistry,
    FinalizationRegistryPrototypeRegister,
    FinalizationRegistryPrototypeUnregister,
    WeakRef,
    WeakRefPrototypeDeref,
    WeakSet,
    WeakSetPrototypeAdd,
    WeakSetPrototypeDelete,
    WeakSetPrototypeHas,
    Set,
    SetPrototypeAdd,
    SetPrototypeClear,
    SetPrototypeDelete,
    SetPrototypeDifference,
    SetPrototypeEntries,
    SetPrototypeForEach,
    SetPrototypeHas,
    SetPrototypeIntersection,
    SetPrototypeIsDisjointFrom,
    SetPrototypeIsSubsetOf,
    SetPrototypeIsSupersetOf,
    SetPrototypeSize,
    SetPrototypeSymmetricDifference,
    SetPrototypeUnion,
    SetPrototypeValues,
    SetIteratorPrototypeNext,
    SpeciesGetter,
    BigInt,
    BigIntAsIntN,
    BigIntAsUintN,
    BigIntPrototypeToLocaleString,
    BigIntPrototypeToString,
    BigIntPrototypeValueOf,
    Number,
    NumberIsFinite,
    NumberIsInteger,
    NumberIsNaN,
    NumberIsSafeInteger,
    NumberPrototypeToExponential,
    NumberPrototypeToFixed,
    NumberPrototypeToLocaleString,
    NumberPrototypeToPrecision,
    NumberPrototypeToString,
    NumberPrototypeValueOf,
    ParseFloat,
    ParseInt,
    Promise,
    PromiseAll,
    PromiseAny,
    PromiseAnyRejectElement,
    PromiseAllSettled,
    PromiseAllSettledRejectElement,
    PromiseAllSettledResolveElement,
    PromiseAllResolveElement,
    PromiseGetCapabilitiesExecutor,
    PromisePrototypeCatch,
    PromisePrototypeFinally,
    PromisePrototypeFinallyFulfilled,
    PromisePrototypeFinallyRejected,
    PromisePrototypeFinallyValueThunk,
    PromisePrototypeFinallyThrowerThunk,
    PromisePrototypeThen,
    PromiseRace,
    PromiseReject,
    PromiseResolve,
    PromiseRejectFunction,
    PromiseResolveFunction,
    PromiseTry,
    PromiseWithResolvers,
    Proxy,
    ProxyRevocable,
    ProxyRevoke,
    RangeError,
    ReferenceError,
    Object,
    ObjectAssign,
    ObjectCreate,
    ObjectDefineProperties,
    ObjectDefineProperty,
    ObjectGetOwnPropertyDescriptor,
    ObjectGetOwnPropertyDescriptors,
    ObjectGetPrototypeOf,
    ObjectGetOwnPropertyNames,
    ObjectGetOwnPropertySymbols,
    ObjectFromEntries,
    ObjectGroupBy,
    ObjectHasOwn,
    ObjectFreeze,
    ObjectIs,
    ObjectIsExtensible,
    ObjectIsFrozen,
    ObjectIsSealed,
    ObjectPreventExtensions,
    ObjectSeal,
    ObjectSetPrototypeOf,
    ObjectEntries,
    ObjectKeys,
    ObjectValues,
    ObjectPrototypeHasOwnProperty,
    ObjectPrototypeIsPrototypeOf,
    ObjectPrototypePropertyIsEnumerable,
    ObjectPrototypeToString,
    ObjectPrototypeToLocaleString,
    ObjectPrototypeValueOf,
    ObjectPrototypeGetProto,
    ObjectPrototypeSetProto,
    ObjectPrototypeDefineGetter,
    ObjectPrototypeDefineSetter,
    ObjectPrototypeLookupGetter,
    ObjectPrototypeLookupSetter,
    ReflectApply,
    ReflectConstruct,
    ReflectDefineProperty,
    ReflectDeleteProperty,
    ReflectGet,
    ReflectGetPrototypeOf,
    ReflectGetOwnPropertyDescriptor,
    ReflectHas,
    ReflectIsExtensible,
    ReflectOwnKeys,
    ReflectPreventExtensions,
    ReflectSet,
    ReflectSetPrototypeOf,
    RegExp,
    RegExpEscape,
    RegExpPrototypeCompile,
    RegExpPrototypeDotAll,
    RegExpPrototypeExec,
    RegExpPrototypeFlags,
    RegExpPrototypeGlobal,
    RegExpPrototypeHasIndices,
    RegExpPrototypeIgnoreCase,
    RegExpPrototypeMatch,
    RegExpPrototypeMatchAll,
    RegExpPrototypeMultiline,
    RegExpPrototypeReplace,
    RegExpPrototypeSearch,
    RegExpPrototypeSplit,
    RegExpPrototypeSource,
    RegExpPrototypeSticky,
    RegExpPrototypeTest,
    RegExpPrototypeToString,
    RegExpPrototypeUnicode,
    RegExpPrototypeUnicodeSets,
    RegExpStringIteratorPrototypeNext,
    String,
    StringFromCharCode,
    StringFromCodePoint,
    StringRaw,
    StringPrototypeAt,
    StringPrototypeAnchor,
    StringPrototypeBig,
    StringPrototypeBlink,
    StringPrototypeBold,
    StringPrototypeCharAt,
    StringPrototypeCharCodeAt,
    StringPrototypeCodePointAt,
    StringPrototypeConcat,
    StringPrototypeEndsWith,
    StringPrototypeFixed,
    StringPrototypeFontcolor,
    StringPrototypeFontsize,
    StringPrototypeIncludes,
    StringPrototypeIndexOf,
    StringPrototypeItalics,
    StringPrototypeIterator,
    StringPrototypeIsWellFormed,
    StringIteratorPrototypeNext,
    StringPrototypeLastIndexOf,
    StringPrototypeLink,
    StringPrototypeLocaleCompare,
    StringPrototypeMatch,
    StringPrototypeMatchAll,
    StringPrototypeNormalize,
    StringPrototypePadEnd,
    StringPrototypePadStart,
    StringPrototypeRepeat,
    StringPrototypeReplace,
    StringPrototypeReplaceAll,
    StringPrototypeSearch,
    StringPrototypeSlice,
    StringPrototypeSmall,
    StringPrototypeSplit,
    StringPrototypeStartsWith,
    StringPrototypeStrike,
    StringPrototypeSubstr,
    StringPrototypeSubstring,
    StringPrototypeSub,
    StringPrototypeSup,
    StringPrototypeToLowerCase,
    StringPrototypeToLocaleLowerCase,
    StringPrototypeToLocaleUpperCase,
    StringPrototypeTrim,
    StringPrototypeTrimEnd,
    StringPrototypeTrimStart,
    StringPrototypeToString,
    StringPrototypeToUpperCase,
    StringPrototypeToWellFormed,
    StringPrototypeValueOf,
    Symbol,
    SymbolFor,
    SymbolKeyFor,
    SymbolPrototypeDescription,
    SymbolPrototypeToPrimitive,
    SymbolPrototypeToString,
    SymbolPrototypeValueOf,
    SyntaxError,
    TypeError,
    Unescape,
    UriError,
}

#[inline(always)]
fn is_non_reentrant_primitive(value: &crate::Value) -> bool {
    matches!(
        value,
        crate::Value::Undefined
            | crate::Value::Null
            | crate::Value::Boolean(_)
            | crate::Value::Number(_)
            | crate::Value::String(_)
    )
}

#[inline(always)]
fn is_ordinary_non_proxy(value: &crate::Value) -> bool {
    matches!(
        value,
        crate::Value::Object(_)
            | crate::Value::Array(_)
            | crate::Value::Function(_)
            | crate::Value::Map(_)
            | crate::Value::Set(_)
    )
}

impl NativeFunction {
    /// Returns `true` only when invoking this native built-in with `this_value`
    /// and `args` is statically guaranteed never to re-enter JavaScript (no user
    /// callbacks, `ToPrimitive`, Proxy traps, or accessor getters/setters).
    /// Such calls execute zero-copy without parking `Vm::storage`.
    #[inline]
    pub(crate) fn is_non_reentrant_call(
        self,
        this_value: &crate::Value,
        args: &[crate::Value],
        plain_dense_array: bool,
    ) -> bool {
        use crate::Value;
        match self {
            // Strictly pure built-ins: never invoke JS regardless of arguments.
            Self::ArrayIsArray
            | Self::ArrayBufferIsView
            | Self::Boolean
            | Self::BooleanPrototypeToString
            | Self::BooleanPrototypeValueOf
            | Self::DateNow
            | Self::DatePrototypeGetTimezoneOffset
            | Self::DatePrototypeGetYear
            | Self::DatePrototypeGetUtcDate
            | Self::DatePrototypeGetUtcDay
            | Self::DatePrototypeGetUtcFullYear
            | Self::DatePrototypeGetUtcHours
            | Self::DatePrototypeGetUtcMilliseconds
            | Self::DatePrototypeGetUtcMinutes
            | Self::DatePrototypeGetUtcMonth
            | Self::DatePrototypeGetUtcSeconds
            | Self::DatePrototypeGetTime
            | Self::DatePrototypeToDateString
            | Self::DatePrototypeToISOString
            | Self::DatePrototypeToString
            | Self::DatePrototypeToTimeString
            | Self::DatePrototypeToUtcString
            | Self::DatePrototypeValueOf
            | Self::ErrorIsError
            | Self::FunctionPrototype
            | Self::FunctionPrototypeToString
            | Self::JsonIsRawJson
            | Self::MapPrototypeClear
            | Self::MapPrototypeDelete
            | Self::MapPrototypeEntries
            | Self::MapPrototypeGet
            | Self::MapPrototypeGetOrInsert
            | Self::MapPrototypeHas
            | Self::MapPrototypeKeys
            | Self::MapPrototypeSet
            | Self::MapPrototypeSize
            | Self::MapPrototypeValues
            | Self::NumberIsFinite
            | Self::NumberIsInteger
            | Self::NumberIsNaN
            | Self::NumberIsSafeInteger
            | Self::NumberPrototypeValueOf
            | Self::ObjectIs
            | Self::ObjectPrototypeIsPrototypeOf
            | Self::SetPrototypeAdd
            | Self::SetPrototypeClear
            | Self::SetPrototypeDelete
            | Self::SetPrototypeEntries
            | Self::SetPrototypeHas
            | Self::SetPrototypeSize
            | Self::SetPrototypeValues
            | Self::StringPrototypeToString
            | Self::StringPrototypeValueOf
            | Self::WeakMapPrototypeDelete
            | Self::WeakMapPrototypeGet
            | Self::WeakMapPrototypeGetOrInsert
            | Self::WeakMapPrototypeHas
            | Self::WeakMapPrototypeSet
            | Self::WeakSetPrototypeAdd
            | Self::WeakSetPrototypeDelete
            | Self::WeakSetPrototypeHas
            | Self::WeakRefPrototypeDeref
            | Self::RegExpPrototypeDotAll
            | Self::RegExpPrototypeFlags
            | Self::RegExpPrototypeGlobal
            | Self::RegExpPrototypeHasIndices
            | Self::RegExpPrototypeIgnoreCase
            | Self::RegExpPrototypeMultiline
            | Self::RegExpPrototypeSource
            | Self::RegExpPrototypeSticky
            | Self::RegExpPrototypeUnicode
            | Self::RegExpPrototypeUnicodeSets
            | Self::TypedArrayPrototypeBuffer
            | Self::TypedArrayPrototypeByteLength
            | Self::TypedArrayPrototypeByteOffset
            | Self::TypedArrayPrototypeLength
            | Self::ArrayBufferPrototypeByteLength
            | Self::ArrayBufferPrototypeMaxByteLength
            | Self::ArrayBufferPrototypeResizable
            | Self::ArrayBufferPrototypeDetached
            | Self::ArrayBufferPrototypeImmutable
            | Self::ArrayIteratorPrototypeNext
            | Self::MapIteratorPrototypeNext
            | Self::SetIteratorPrototypeNext
            | Self::StringIteratorPrototypeNext => true,

            // Non-reentrant when all arguments are primitives (no ToPrimitive).
            Self::GlobalIsFinite
            | Self::GlobalIsNaN
            | Self::Number
            | Self::String
            | Self::ParseFloat
            | Self::ParseInt
            | Self::DecodeUri
            | Self::DecodeUriComponent
            | Self::EncodeUri
            | Self::EncodeUriComponent
            | Self::Escape
            | Self::Unescape
            | Self::DateParse
            | Self::DateUtc
            | Self::StringFromCharCode
            | Self::StringFromCodePoint
            | Self::MathAbs
            | Self::MathAcos
            | Self::MathAcosh
            | Self::MathAsin
            | Self::MathAsinh
            | Self::MathAtan
            | Self::MathAtan2
            | Self::MathAtanh
            | Self::MathCbrt
            | Self::MathCeil
            | Self::MathClz32
            | Self::MathCos
            | Self::MathCosh
            | Self::MathExp
            | Self::MathExpm1
            | Self::MathF16round
            | Self::MathFloor
            | Self::MathFround
            | Self::MathHypot
            | Self::MathImul
            | Self::MathLog
            | Self::MathLog1p
            | Self::MathLog10
            | Self::MathLog2
            | Self::MathMax
            | Self::MathMin
            | Self::MathPow
            | Self::MathRandom
            | Self::MathRound
            | Self::MathSign
            | Self::MathSin
            | Self::MathSinh
            | Self::MathSqrt
            | Self::MathTan
            | Self::MathTanh
            | Self::MathTrunc
            | Self::NumberPrototypeToExponential
            | Self::NumberPrototypeToFixed
            | Self::NumberPrototypeToPrecision
            | Self::NumberPrototypeToString
            | Self::DatePrototypeSetYear
            | Self::DatePrototypeSetTime
            | Self::DatePrototypeSetUtcDate
            | Self::DatePrototypeSetUtcFullYear
            | Self::DatePrototypeSetUtcHours
            | Self::DatePrototypeSetUtcMilliseconds
            | Self::DatePrototypeSetUtcMinutes
            | Self::DatePrototypeSetUtcMonth
            | Self::DatePrototypeSetUtcSeconds => args.iter().all(is_non_reentrant_primitive),

            // String methods on primitive String receiver with primitive args.
            Self::StringPrototypeAt
            | Self::StringPrototypeCharAt
            | Self::StringPrototypeCharCodeAt
            | Self::StringPrototypeCodePointAt
            | Self::StringPrototypeConcat
            | Self::StringPrototypeEndsWith
            | Self::StringPrototypeIncludes
            | Self::StringPrototypeIndexOf
            | Self::StringPrototypeIsWellFormed
            | Self::StringPrototypeLastIndexOf
            | Self::StringPrototypeLocaleCompare
            | Self::StringPrototypeNormalize
            | Self::StringPrototypePadEnd
            | Self::StringPrototypePadStart
            | Self::StringPrototypeRepeat
            | Self::StringPrototypeSlice
            | Self::StringPrototypeSplit
            | Self::StringPrototypeStartsWith
            | Self::StringPrototypeSubstr
            | Self::StringPrototypeSubstring
            | Self::StringPrototypeToLowerCase
            | Self::StringPrototypeToLocaleLowerCase
            | Self::StringPrototypeToLocaleUpperCase
            | Self::StringPrototypeToUpperCase
            | Self::StringPrototypeToWellFormed
            | Self::StringPrototypeTrim
            | Self::StringPrototypeTrimEnd
            | Self::StringPrototypeTrimStart
            | Self::StringPrototypeReplace
            | Self::StringPrototypeReplaceAll => {
                matches!(this_value, Value::String(_))
                    && args.iter().all(is_non_reentrant_primitive)
            }

            // Ordinary non-Proxy object inspection (never invokes Proxy traps or accessors).
            Self::ObjectPrototypeHasOwnProperty | Self::ObjectPrototypePropertyIsEnumerable => {
                is_ordinary_non_proxy(this_value)
                    && args.first().is_none_or(is_non_reentrant_primitive)
            }
            Self::ObjectHasOwn => {
                args.first().is_some_and(is_ordinary_non_proxy)
                    && args.get(1).is_none_or(is_non_reentrant_primitive)
            }
            Self::ObjectKeys
            | Self::ObjectGetOwnPropertyNames
            | Self::ObjectGetOwnPropertySymbols
            | Self::ObjectGetPrototypeOf
            | Self::ObjectIsExtensible
            | Self::ObjectIsFrozen
            | Self::ObjectIsSealed
            | Self::ObjectFreeze
            | Self::ObjectSeal
            | Self::ObjectPreventExtensions => args.first().is_some_and(is_ordinary_non_proxy),
            Self::ObjectPrototypeToString => is_non_reentrant_primitive(this_value),
            Self::ObjectCreate => {
                args.len() <= 1
                    && args
                        .first()
                        .is_none_or(|v| matches!(v, Value::Null) || is_ordinary_non_proxy(v))
            }

            // RegExp.prototype.exec on an ordinary RegExp with numeric own `lastIndex`.
            Self::RegExpPrototypeExec => {
                matches!(
                    this_value,
                    Value::Object(obj)
                        if matches!(
                            obj.own_data_property_read("lastIndex"),
                            crate::value::OwnDataPropertyRead::Data(Value::Number(_))
                        )
                ) && args.first().is_none_or(is_non_reentrant_primitive)
            }

            // Plain dense Array methods when Array.prototype has no index hazards.
            Self::ArrayPrototypePush
            | Self::ArrayPrototypePop
            | Self::ArrayPrototypeShift
            | Self::ArrayPrototypeUnshift
            | Self::ArrayPrototypeReverse => plain_dense_array,
            Self::ArrayPrototypeIndexOf
            | Self::ArrayPrototypeLastIndexOf
            | Self::ArrayPrototypeIncludes => {
                plain_dense_array && args.get(1).is_none_or(is_non_reentrant_primitive)
            }

            _ => false,
        }
    }
}
