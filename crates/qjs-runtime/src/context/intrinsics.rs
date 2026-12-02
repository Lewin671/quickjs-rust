//! Stable prototype identities used by primitive boxing and constructor fallback.
//! Public constructor bindings are mutable; these semantic identities are not.
use crate::{Function, NativeFunction, ObjectRef};

#[derive(Clone, Copy)]
pub(crate) enum PrimitiveIntrinsic {
    Boolean,
    Number,
    String,
    BigInt,
    Symbol,
}
impl PrimitiveIntrinsic {
    pub(crate) fn from_name(name: &str) -> Option<Self> {
        match name {
            "Boolean" => Some(Self::Boolean),
            "Number" => Some(Self::Number),
            "String" => Some(Self::String),
            "BigInt" => Some(Self::BigInt),
            "Symbol" => Some(Self::Symbol),
            _ => None,
        }
    }
}

/// Stable intrinsic prototypes for constructible built-ins whose default
/// prototype is an ordinary `ObjectRef` not already held in a dedicated
/// `RealmState` cell.
#[derive(Clone, Copy, Debug)]
pub(crate) enum ConstructorIntrinsic {
    GeneratorFunction,
    AsyncFunction,
    AsyncGeneratorFunction,
    Date,
    RegExp,
    Map,
    Set,
    WeakMap,
    WeakSet,
    Promise,
    ArrayBuffer,
    SharedArrayBuffer,
    DataView,
    TypedArray,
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
    WeakRef,
    FinalizationRegistry,
    DisposableStack,
    AsyncDisposableStack,
    Iterator,
}

impl ConstructorIntrinsic {
    pub(crate) const COUNT: usize = 30;

    pub(crate) fn index(self) -> usize {
        self as usize
    }

    pub(crate) fn from_native(native: NativeFunction) -> Option<Self> {
        Some(match native {
            NativeFunction::GeneratorFunction => Self::GeneratorFunction,
            NativeFunction::AsyncFunction => Self::AsyncFunction,
            NativeFunction::AsyncGeneratorFunction => Self::AsyncGeneratorFunction,
            NativeFunction::Date => Self::Date,
            NativeFunction::RegExp => Self::RegExp,
            NativeFunction::Map => Self::Map,
            NativeFunction::Set => Self::Set,
            NativeFunction::WeakMap => Self::WeakMap,
            NativeFunction::WeakSet => Self::WeakSet,
            NativeFunction::Promise => Self::Promise,
            NativeFunction::ArrayBuffer => Self::ArrayBuffer,
            NativeFunction::SharedArrayBuffer => Self::SharedArrayBuffer,
            NativeFunction::DataView => Self::DataView,
            NativeFunction::TypedArray => Self::TypedArray,
            NativeFunction::Uint8Array => Self::Uint8Array,
            NativeFunction::Int8Array => Self::Int8Array,
            NativeFunction::Uint8ClampedArray => Self::Uint8ClampedArray,
            NativeFunction::Uint16Array => Self::Uint16Array,
            NativeFunction::Int16Array => Self::Int16Array,
            NativeFunction::Uint32Array => Self::Uint32Array,
            NativeFunction::Int32Array => Self::Int32Array,
            NativeFunction::Float32Array => Self::Float32Array,
            NativeFunction::Float64Array => Self::Float64Array,
            NativeFunction::BigInt64Array => Self::BigInt64Array,
            NativeFunction::BigUint64Array => Self::BigUint64Array,
            NativeFunction::WeakRef => Self::WeakRef,
            NativeFunction::FinalizationRegistry => Self::FinalizationRegistry,
            NativeFunction::DisposableStack => Self::DisposableStack,
            NativeFunction::AsyncDisposableStack => Self::AsyncDisposableStack,
            NativeFunction::Iterator => Self::Iterator,
            _ => return None,
        })
    }
}

/// Error identities used by internal ThrowCompletion/rejection construction.
/// Mutable public constructor bindings never select these intrinsic prototypes.
#[derive(Clone, Copy, Debug)]
pub(crate) enum ErrorKind {
    Error,
    EvalError,
    RangeError,
    ReferenceError,
    SyntaxError,
    TypeError,
    UriError,
    AggregateError,
    SuppressedError,
}
impl ErrorKind {
    pub(crate) const ALL: [Self; 9] = [
        Self::Error,
        Self::EvalError,
        Self::RangeError,
        Self::ReferenceError,
        Self::SyntaxError,
        Self::TypeError,
        Self::UriError,
        Self::AggregateError,
        Self::SuppressedError,
    ];
    pub(crate) fn index(self) -> usize {
        self as usize
    }
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Error => "Error",
            Self::EvalError => "EvalError",
            Self::RangeError => "RangeError",
            Self::ReferenceError => "ReferenceError",
            Self::SyntaxError => "SyntaxError",
            Self::TypeError => "TypeError",
            Self::UriError => "URIError",
            Self::AggregateError => "AggregateError",
            Self::SuppressedError => "SuppressedError",
        }
    }
    pub(crate) fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|kind| kind.name() == name)
    }
    pub(crate) fn from_native(native: NativeFunction) -> Option<Self> {
        Some(match native {
            NativeFunction::Error => Self::Error,
            NativeFunction::EvalError => Self::EvalError,
            NativeFunction::RangeError => Self::RangeError,
            NativeFunction::ReferenceError => Self::ReferenceError,
            NativeFunction::SyntaxError => Self::SyntaxError,
            NativeFunction::TypeError => Self::TypeError,
            NativeFunction::UriError => Self::UriError,
            NativeFunction::AggregateError => Self::AggregateError,
            NativeFunction::SuppressedError => Self::SuppressedError,
            _ => return None,
        })
    }
}

pub(super) struct ErrorIntrinsic {
    pub(super) constructor: Function,
    pub(super) prototype: ObjectRef,
}

/// Stable intrinsic prototypes for non-constructor realm prototypes (generators,
/// async generators, iterators, and iterator helpers) that previously lived as
/// internal bindings in `RealmState.bindings`.
#[derive(Clone, Copy, Debug)]
pub(crate) enum RealmPrototypeIntrinsic {
    Generator,
    AsyncGenerator,
    AsyncIterator,
    IteratorHelper,
    WrapForValidIterator,
    ArrayIterator,
    StringIterator,
    MapIterator,
    SetIterator,
    RegExpStringIterator,
}

impl RealmPrototypeIntrinsic {
    pub(crate) const COUNT: usize = 10;

    pub(crate) fn index(self) -> usize {
        self as usize
    }
}

/// Stable intrinsic constructor functions referenced directly by ECMA-262
/// abstract operations (`RegExpCreate`, `PromiseResolve(%Promise%, ...)`,
/// `SpeciesConstructor`, `CreateArrayFromList`, `get Iterator.prototype.constructor`).
#[derive(Clone, Copy, Debug)]
pub(crate) enum IntrinsicConstructor {
    Array,
    RegExp,
    Promise,
    ArrayBuffer,
    SharedArrayBuffer,
    Iterator,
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
}

impl IntrinsicConstructor {
    pub(crate) const COUNT: usize = 17;

    pub(crate) fn index(self) -> usize {
        self as usize
    }

    pub(crate) fn from_native(native: NativeFunction) -> Option<Self> {
        Some(match native {
            NativeFunction::Array => Self::Array,
            NativeFunction::RegExp => Self::RegExp,
            NativeFunction::Promise => Self::Promise,
            NativeFunction::ArrayBuffer => Self::ArrayBuffer,
            NativeFunction::SharedArrayBuffer => Self::SharedArrayBuffer,
            NativeFunction::Iterator => Self::Iterator,
            NativeFunction::Uint8Array => Self::Uint8Array,
            NativeFunction::Int8Array => Self::Int8Array,
            NativeFunction::Uint8ClampedArray => Self::Uint8ClampedArray,
            NativeFunction::Uint16Array => Self::Uint16Array,
            NativeFunction::Int16Array => Self::Int16Array,
            NativeFunction::Uint32Array => Self::Uint32Array,
            NativeFunction::Int32Array => Self::Int32Array,
            NativeFunction::Float32Array => Self::Float32Array,
            NativeFunction::Float64Array => Self::Float64Array,
            NativeFunction::BigInt64Array => Self::BigInt64Array,
            NativeFunction::BigUint64Array => Self::BigUint64Array,
            _ => return None,
        })
    }
}
