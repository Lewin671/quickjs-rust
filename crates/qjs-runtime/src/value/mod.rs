//! The JavaScript value representation.
//!
//! `Value` is one enum. Numbers, booleans, `null` and `undefined` are
//! inline; strings, BigInts and every object kind are `Rc` handles, so a
//! clone is at most a reference-count bump and object identity is handle
//! identity (`ptr_eq`).
//!
//! Strings are immutable to JavaScript and stored in canonical `Latin1 | Wide`
//! UTF-16 code units; host UTF-8 enters through `Value::string_from_utf8` or
//! `JsString::from`.

use std::fmt;

use num_bigint::BigInt;

mod access;
mod array;
mod bigint_ref;
mod collection_key;
pub(crate) mod heap_rc;
mod js_string;
pub(crate) mod layout;
mod map;
pub(crate) mod name_hash;
mod object;
mod property;
mod set;
pub(crate) mod teardown;
mod weak_target;

pub use access::ValueKind;
pub(crate) use access::{ValueOwned, ValueView};
pub use array::ArrayRef;
pub(crate) use array::{
    ArrayWeakRef, DenseIndexRead, MAX_DENSE_STORAGE_LENGTH, array_index_from_latin1_bytes,
    array_index_property_key, array_index_property_key_js,
};
pub(crate) use bigint_ref::{BigIntRef, BigIntWeakRef};
pub(crate) use collection_key::CollectionKey;
pub use js_string::{JsString, StringUnits};
pub(crate) use js_string::{JsStringBuilder, WeakJsString};
pub use map::MapRef;
pub(crate) use map::MapWeakRef;
pub use object::ObjectRef;
pub(crate) use object::Prototype;
pub(crate) use object::{
    ArrayIteratorKind, ArrayIteratorSlots, DataViewSlots, DisposableResource,
    DisposableResourceKind, FinalizationRegistryCell, IteratorHelperSlots, IteratorHelperState,
    MapIteratorKind, MapIteratorSlots, ModuleNamespaceBindings, NamespaceAliasMap, ObjectWeakRef,
    OwnDataPropertyRead, OwnDataPropertyWrite, PromiseReaction, PromiseReactionTarget,
    PromiseState, RegExpStringIteratorSlots, SetIteratorKind, SetIteratorSlots,
    StringIteratorSlots, WrapForValidIteratorSlots,
};
pub(crate) use object::{
    ObjectLiteralShape, OrderedDataPropertyBuilder, POLY_MISSING_BIT, POLY_NON_OWN_BIT,
    POLY_READONLY_BIT, POLY_SLOT_MASK, POLY_WRITABLE_BIT, PolySharedMatch,
};
pub(crate) use property::{AccessorState, Property, WeakAccessorState};
pub use set::SetRef;
pub(crate) use set::SetWeakRef;
pub(crate) use weak_target::WeakTarget;

use crate::{Function, proxy::ProxyRef};

pub(crate) const VALUE_TAG_NUMBER: u8 = 0;
pub(crate) const VALUE_TAG_BOOLEAN: u8 = 1;
pub(crate) const VALUE_TAG_NULL: u8 = 2;
pub(crate) const VALUE_TAG_UNDEFINED: u8 = 3;

/// A JavaScript value supported by the current runtime.
///
/// The four non-owning inline primitive variants (`Number`, `Boolean`, `Null`,
/// `Undefined`) occupy contiguous discriminants `0..=3` so
/// [`Value::is_primitive`] lowers to a single unsigned tag compare (`tag < 4`).
#[repr(u8)]
#[derive(Clone)]
#[allow(clippy::large_enum_variant)]
pub enum Value {
    /// Number value.
    Number(f64) = VALUE_TAG_NUMBER,
    /// Boolean value.
    Boolean(bool) = VALUE_TAG_BOOLEAN,
    /// Null value.
    Null = VALUE_TAG_NULL,
    /// Undefined value.
    Undefined = VALUE_TAG_UNDEFINED,
    /// String value backed by canonical Latin-1 / UTF-16 code units.
    String(JsString) = 4,
    /// Object value.
    Object(ObjectRef) = 5,
    /// Array object value.
    Array(ArrayRef) = 6,
    /// User-defined or native function.
    Function(Function) = 7,
    /// Map object value.
    Map(MapRef) = 8,
    /// Set object value.
    Set(SetRef) = 9,
    /// Proxy exotic object value.
    Proxy(ProxyRef) = 10,
    /// BigInt value.
    BigInt(BigIntRef) = 11,
}

const _: () = {
    assert!(VALUE_TAG_NUMBER == 0);
    assert!(VALUE_TAG_BOOLEAN == 1);
    assert!(VALUE_TAG_NULL == 2);
    assert!(VALUE_TAG_UNDEFINED == 3);
    assert!(std::mem::size_of::<Value>() == 16);
    assert!(std::mem::size_of::<Option<Value>>() == 16);
};

impl fmt::Debug for Value {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Number(value) => formatter.debug_tuple("Number").field(value).finish(),
            Self::BigInt(value) => formatter.debug_tuple("BigInt").field(value).finish(),
            Self::String(value) => formatter
                .debug_tuple("String")
                .field(&value.to_utf8_lossy())
                .finish(),
            Self::Boolean(value) => formatter.debug_tuple("Boolean").field(value).finish(),
            Self::Null => formatter.write_str("Null"),
            Self::Undefined => formatter.write_str("Undefined"),
            Self::Function(function) => formatter.debug_tuple("Function").field(function).finish(),
            Self::Array(elements) => formatter.debug_tuple("Array").field(elements).finish(),
            Self::Object(object) => formatter.debug_tuple("Object").field(object).finish(),
            Self::Proxy(proxy) => formatter.debug_tuple("Proxy").field(proxy).finish(),
            Self::Map(map) => formatter.debug_tuple("Map").field(map).finish(),
            Self::Set(set) => formatter.debug_tuple("Set").field(set).finish(),
        }
    }
}

impl PartialEq for Value {
    fn eq(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Number(left), Self::Number(right)) => left == right,
            (Self::BigInt(left), Self::BigInt(right)) => left == right,
            (Self::String(left), Self::String(right)) => left == right,
            (Self::Boolean(left), Self::Boolean(right)) => left == right,
            (Self::Null, Self::Null) | (Self::Undefined, Self::Undefined) => true,
            (Self::Function(left), Self::Function(right)) => left == right,
            (Self::Array(left), Self::Array(right)) => left.ptr_eq(right),
            (Self::Object(left), Self::Object(right)) => left.ptr_eq(right),
            (Self::Proxy(left), Self::Proxy(right)) => left.ptr_eq(right),
            (Self::Map(left), Self::Map(right)) => left.ptr_eq(right),
            (Self::Set(left), Self::Set(right)) => left.ptr_eq(right),
            _ => false,
        }
    }
}

impl Value {
    /// Returns `true` for the four non-owning inline primitive variants
    /// (`Number`, `Boolean`, `Null`, `Undefined`) that occupy contiguous
    /// discriminants `0..=3` and have trivial no-op drop semantics.
    #[inline(always)]
    #[must_use]
    pub(crate) const fn is_primitive(&self) -> bool {
        matches!(
            self,
            Self::Number(_) | Self::Boolean(_) | Self::Null | Self::Undefined
        )
    }

    /// Constructs a JavaScript String from host UTF-8 scalar text.
    pub fn string_from_utf8(value: &str) -> Self {
        Self::String(JsString::from_utf8_str(value))
    }

    /// Returns a host UTF-8 view of a JavaScript String. Valid surrogate pairs
    /// are recombined and isolated surrogates are replaced with U+FFFD.
    #[must_use]
    pub fn string_to_utf8_lossy(&self) -> Option<String> {
        match self {
            Self::String(value) => Some(value.to_utf8_lossy()),
            _ => None,
        }
    }

    pub(crate) fn bigint(value: BigInt) -> Self {
        Self::BigInt(BigIntRef::new(value))
    }

    pub(crate) fn is_uninitialized_lexical_marker(&self) -> bool {
        matches!(self, Self::Function(function) if function.is_uninitialized_lexical_marker())
    }

    pub(crate) fn same_value(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Number(left), Self::Number(right)) => {
                (left.is_nan() && right.is_nan()) || left.to_bits() == right.to_bits()
            }
            (Self::BigInt(left), Self::BigInt(right)) => left == right,
            (Self::String(left), Self::String(right)) => left == right,
            (Self::Boolean(left), Self::Boolean(right)) => left == right,
            (Self::Null, Self::Null) | (Self::Undefined, Self::Undefined) => true,
            (Self::Function(left), Self::Function(right)) => left == right,
            (Self::Array(left), Self::Array(right)) => left.ptr_eq(right),
            (Self::Object(left), Self::Object(right)) => left.ptr_eq(right),
            (Self::Proxy(left), Self::Proxy(right)) => left.ptr_eq(right),
            (Self::Map(left), Self::Map(right)) => left.ptr_eq(right),
            (Self::Set(left), Self::Set(right)) => left.ptr_eq(right),
            _ => false,
        }
    }

    pub(crate) fn same_value_zero(&self, other: &Self) -> bool {
        match (self, other) {
            (Self::Number(left), Self::Number(right)) => {
                (left.is_nan() && right.is_nan()) || left == right
            }
            _ => self.same_value(other),
        }
    }
}

#[cfg(test)]
mod layout_tests {
    use super::Value;

    #[test]
    fn value_stays_two_machine_words() {
        assert_eq!(std::mem::size_of::<Value>(), 16);
        assert_eq!(std::mem::size_of::<Option<Value>>(), 16);
    }

    #[test]
    fn is_primitive_covers_every_value_variant() {
        let samples = [
            (Value::Number(1.5), true),
            (Value::Number(f64::NAN), true),
            (Value::Number(-0.0), true),
            (Value::Boolean(true), true),
            (Value::Boolean(false), true),
            (Value::Null, true),
            (Value::Undefined, true),
            (Value::string_from_utf8("hello"), false),
            (crate::eval("({})").unwrap(), false),
            (crate::eval("([1, 2])").unwrap(), false),
            (crate::eval("(function() {})").unwrap(), false),
            (crate::eval("new Map()").unwrap(), false),
            (crate::eval("new Set()").unwrap(), false),
            (crate::eval("new Proxy({}, {})").unwrap(), false),
            (Value::bigint(42.into()), false),
        ];
        // Exhaustively track that every Value variant is exercised above.
        let mut seen = [false; 12];
        for (value, expected) in &samples {
            assert_eq!(
                value.is_primitive(),
                *expected,
                "unexpected is_primitive() for {value:?}"
            );
            let idx = match value {
                Value::Number(_) => 0,
                Value::Boolean(_) => 1,
                Value::Null => 2,
                Value::Undefined => 3,
                Value::String(_) => 4,
                Value::Object(_) => 5,
                Value::Array(_) => 6,
                Value::Function(_) => 7,
                Value::Map(_) => 8,
                Value::Set(_) => 9,
                Value::Proxy(_) => 10,
                Value::BigInt(_) => 11,
            };
            seen[idx] = true;
        }
        assert!(
            seen.into_iter().all(|flag| flag),
            "every Value variant must be tested by is_primitive_covers_every_value_variant"
        );
    }

    #[test]
    fn host_utf8_string_constructor_preserves_sentinel_range_scalars() {
        let Value::String(value) = Value::string_from_utf8("\u{F0000}") else {
            unreachable!("constructor must return a string");
        };
        assert_eq!(value.to_code_units(), vec![0xDB80, 0xDC00]);
    }

    /// Confirms that user-space heap allocations on 64-bit x86_64/aarch64
    /// targets fit strictly within 48 bits and preserve 8-byte alignment for
    /// `>= 8`-aligned layouts — the foundational invariant for packed 8-byte
    /// `Value` encoding.
    #[test]
    #[cfg(all(
        target_pointer_width = "64",
        target_endian = "little",
        any(target_arch = "x86_64", target_arch = "aarch64")
    ))]
    fn host_allocations_fit_48_bits() {
        use std::rc::Rc;

        #[allow(dead_code)]
        #[repr(align(65536))]
        struct Page64K([u8; 65536]);

        #[allow(dead_code)]
        #[repr(align(16))]
        struct Block16([u8; 16]);

        #[allow(dead_code)]
        #[repr(align(64))]
        struct Block64([u8; 64]);

        #[allow(dead_code)]
        #[repr(align(512))]
        struct Block512([u8; 512]);

        #[allow(dead_code)]
        #[repr(align(8192))]
        struct Block8K([u8; 8192]);

        fn check_addr(addr: usize, label: &str) {
            assert_eq!(
                addr >> 48,
                0,
                "{label} allocation address {addr:#x} exceeds 48 bits"
            );
            assert_eq!(
                addr & 7,
                0,
                "{label} allocation address {addr:#x} is not 8-byte aligned"
            );
        }

        fn check_batch(label: &str) {
            let mut rcs = Vec::with_capacity(1024);
            for _ in 0..1024 {
                let item = Rc::new([0u64; 12]);
                check_addr(Rc::as_ptr(&item) as usize, label);
                rcs.push(item);
            }

            let mut b16 = Vec::with_capacity(512);
            let mut b64 = Vec::with_capacity(512);
            let mut b512 = Vec::with_capacity(256);
            let mut b8k = Vec::with_capacity(64);
            for _ in 0..512 {
                let x = Box::new(Block16([0; 16]));
                check_addr(std::ptr::from_ref(x.as_ref()) as usize, label);
                b16.push(x);
                let y = Box::new(Block64([0; 64]));
                check_addr(std::ptr::from_ref(y.as_ref()) as usize, label);
                b64.push(y);
            }
            for _ in 0..256 {
                let z = Box::new(Block512([0; 512]));
                check_addr(std::ptr::from_ref(z.as_ref()) as usize, label);
                b512.push(z);
            }
            for _ in 0..64 {
                let w = Box::new(Block8K([0; 8192]));
                check_addr(std::ptr::from_ref(w.as_ref()) as usize, label);
                b8k.push(w);
            }

            let mut pages = Vec::with_capacity(16);
            for _ in 0..16 {
                let page = Box::new(Page64K([0; 65536]));
                check_addr(std::ptr::from_ref(page.as_ref()) as usize, label);
                pages.push(page);
            }

            let mut large_vecs = Vec::new();
            for mb in [1usize, 4, 16, 32] {
                let v: Vec<u64> = vec![0; (mb * 1024 * 1024) / 8];
                check_addr(v.as_ptr() as usize, label);
                large_vecs.push(v);
            }

            // Keep all allocations live simultaneously before dropping.
            std::hint::black_box((&rcs, &b16, &b64, &b512, &b8k, &pages, &large_vecs));
        }

        check_batch("main-thread");

        // Mirror `qjs-cli`'s 16 MiB engine thread.
        std::thread::Builder::new()
            .name("qjs-addr-check".into())
            .stack_size(16 * 1024 * 1024)
            .spawn(move || {
                let stack_local = 0u64;
                let stack_addr = std::ptr::from_ref(&stack_local) as usize;
                assert_eq!(
                    stack_addr >> 48,
                    0,
                    "16 MiB thread stack address {stack_addr:#x} exceeds 48 bits"
                );
                check_batch("engine-thread");
            })
            .expect("spawn 16 MiB address-check thread")
            .join()
            .expect("address-check thread should succeed");
    }
}

pub(crate) mod named;
