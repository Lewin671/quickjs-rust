//! The JavaScript value representation.
//!
//! [`Value`] is an opaque handle backed by [`repr::RawValue`]:
//! - On 64-bit targets (default), `Value` is an 8-byte JSC-style pure-IEEE-754
//!   NaN-boxed word (`size_of::<Value>() == 8`, `size_of::<Option<Value>>() == 8`)
//!   storing untagged `NonNull<HeapHeader>` pointers for the 8 heap payload
//!   types (`JsString`, `ObjectRef`, `ArrayRef`, `Function`, `MapRef`, `SetRef`,
//!   `ProxyRef`, `BigIntRef`), immediate tags for `Boolean`/`Null`/`Undefined`,
//!   and canonicalized `f64` numbers offset by `0x0002_0000_0000_0000`.
//! - With `--features portable-value` (or on non-64-bit targets), `Value` falls
//!   back to a safe 16-byte enum with identical JS semantics.
//!
//! Callers construct and inspect values exclusively through the typed facade in
//! `value/access.rs` (`Value::undefined`, `Value::null`, `Value::boolean`,
//! `Value::number`, `Value::string`, `Value::string_from_utf8`, `Value::kind`,
//! `Value::is_*`, `Value::as_*`, `Value::string_to_utf8_lossy`).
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
mod repr;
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

use repr::RawValue;

/// An opaque JavaScript value supported by the current runtime.
///
/// Construct values with [`Value::undefined`], [`Value::null`],
/// [`Value::boolean`], [`Value::number`], [`Value::string`], or
/// [`Value::string_from_utf8`], and inspect them via [`Value::kind`],
/// [`Value::is_undefined`], [`Value::is_null`], [`Value::is_nullish`],
/// [`Value::is_boolean`], [`Value::is_number`], [`Value::is_string`],
/// [`Value::is_bigint`], [`Value::is_symbol`], [`Value::is_object`],
/// [`Value::as_number`], [`Value::as_boolean`], [`Value::as_js_string`],
/// [`Value::into_js_string`], and [`Value::string_to_utf8_lossy`].
#[repr(transparent)]
#[derive(Clone)]
pub struct Value(RawValue);

#[cfg(all(target_pointer_width = "64", not(feature = "portable-value")))]
const _: () = {
    assert!(std::mem::size_of::<Value>() == 8);
    assert!(std::mem::size_of::<Option<Value>>() == 8);
};

#[cfg(any(not(target_pointer_width = "64"), feature = "portable-value"))]
const _: () = {
    assert!(std::mem::size_of::<Value>() == 16);
    assert!(std::mem::size_of::<Option<Value>>() == 16);
};

impl fmt::Debug for Value {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        if self.0.is_debug_poison() {
            return formatter.write_str("DebugPoison");
        }
        match self.view() {
            ValueView::Number(value) => formatter.debug_tuple("Number").field(&value).finish(),
            ValueView::BigInt(value) => formatter.debug_tuple("BigInt").field(value).finish(),
            ValueView::String(value) => formatter
                .debug_tuple("String")
                .field(&value.to_utf8_lossy())
                .finish(),
            ValueView::Boolean(value) => formatter.debug_tuple("Boolean").field(&value).finish(),
            ValueView::Null => formatter.write_str("Null"),
            ValueView::Undefined => formatter.write_str("Undefined"),
            ValueView::Function(function) => {
                formatter.debug_tuple("Function").field(function).finish()
            }
            ValueView::Array(elements) => formatter.debug_tuple("Array").field(elements).finish(),
            ValueView::Object(object) => formatter.debug_tuple("Object").field(object).finish(),
            ValueView::Proxy(proxy) => formatter.debug_tuple("Proxy").field(proxy).finish(),
            ValueView::Map(map) => formatter.debug_tuple("Map").field(map).finish(),
            ValueView::Set(set) => formatter.debug_tuple("Set").field(set).finish(),
        }
    }
}

impl PartialEq for Value {
    fn eq(&self, other: &Self) -> bool {
        if self.0.is_debug_poison() || other.0.is_debug_poison() {
            return self.0.is_debug_poison() && other.0.is_debug_poison();
        }
        match (self.view(), other.view()) {
            (ValueView::Number(left), ValueView::Number(right)) => left == right,
            (ValueView::BigInt(left), ValueView::BigInt(right)) => left == right,
            (ValueView::String(left), ValueView::String(right)) => left == right,
            (ValueView::Boolean(left), ValueView::Boolean(right)) => left == right,
            (ValueView::Null, ValueView::Null) | (ValueView::Undefined, ValueView::Undefined) => {
                true
            }
            (ValueView::Function(left), ValueView::Function(right)) => left == right,
            (ValueView::Array(left), ValueView::Array(right)) => left.ptr_eq(right),
            (ValueView::Object(left), ValueView::Object(right)) => left.ptr_eq(right),
            (ValueView::Proxy(left), ValueView::Proxy(right)) => left.ptr_eq(right),
            (ValueView::Map(left), ValueView::Map(right)) => left.ptr_eq(right),
            (ValueView::Set(left), ValueView::Set(right)) => left.ptr_eq(right),
            _ => false,
        }
    }
}

impl Value {
    /// Returns `true` for non-owning inline primitives (`Number`, `Boolean`,
    /// `Null`, `Undefined`, and internal debug poison) that have no-op drop
    /// semantics.
    #[inline(always)]
    #[must_use]
    pub(crate) fn is_primitive(&self) -> bool {
        self.0.is_primitive()
    }

    /// Constructs a JavaScript String from host UTF-8 scalar text.
    pub fn string_from_utf8(value: &str) -> Self {
        Self::string(JsString::from_utf8_str(value))
    }

    /// Returns a host UTF-8 view of a JavaScript String. Valid surrogate pairs
    /// are recombined and isolated surrogates are replaced with U+FFFD.
    #[must_use]
    pub fn string_to_utf8_lossy(&self) -> Option<String> {
        self.as_js_string().map(JsString::to_utf8_lossy)
    }

    pub(crate) fn bigint(value: BigInt) -> Self {
        Self::bigint_ref(BigIntRef::new(value))
    }

    pub(crate) fn is_uninitialized_lexical_marker(&self) -> bool {
        self.as_function()
            .is_some_and(crate::Function::is_uninitialized_lexical_marker)
    }

    pub(crate) fn same_value(&self, other: &Self) -> bool {
        match (self.view(), other.view()) {
            (ValueView::Number(left), ValueView::Number(right)) => {
                (left.is_nan() && right.is_nan()) || left.to_bits() == right.to_bits()
            }
            (ValueView::BigInt(left), ValueView::BigInt(right)) => left == right,
            (ValueView::String(left), ValueView::String(right)) => left == right,
            (ValueView::Boolean(left), ValueView::Boolean(right)) => left == right,
            (ValueView::Null, ValueView::Null) | (ValueView::Undefined, ValueView::Undefined) => {
                true
            }
            (ValueView::Function(left), ValueView::Function(right)) => left == right,
            (ValueView::Array(left), ValueView::Array(right)) => left.ptr_eq(right),
            (ValueView::Object(left), ValueView::Object(right)) => left.ptr_eq(right),
            (ValueView::Proxy(left), ValueView::Proxy(right)) => left.ptr_eq(right),
            (ValueView::Map(left), ValueView::Map(right)) => left.ptr_eq(right),
            (ValueView::Set(left), ValueView::Set(right)) => left.ptr_eq(right),
            _ => false,
        }
    }

    pub(crate) fn same_value_zero(&self, other: &Self) -> bool {
        if let (Some(left), Some(right)) = (self.as_number(), other.as_number()) {
            return (left.is_nan() && right.is_nan()) || left == right;
        }
        self.same_value(other)
    }
}

#[cfg(test)]
mod layout_tests {
    use super::{Value, ValueView};

    #[test]
    fn value_matches_target_representation_size() {
        #[cfg(all(target_pointer_width = "64", not(feature = "portable-value")))]
        {
            assert_eq!(std::mem::size_of::<Value>(), 8);
            assert_eq!(std::mem::size_of::<Option<Value>>(), 8);
        }
        #[cfg(any(not(target_pointer_width = "64"), feature = "portable-value"))]
        {
            assert_eq!(std::mem::size_of::<Value>(), 16);
            assert_eq!(std::mem::size_of::<Option<Value>>(), 16);
        }
    }

    #[test]
    fn is_primitive_covers_every_value_variant() {
        let samples = [
            (Value::number(1.5), true),
            (Value::number(f64::NAN), true),
            (Value::number(-0.0), true),
            (Value::boolean(true), true),
            (Value::boolean(false), true),
            (Value::null(), true),
            (Value::undefined(), true),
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
            let idx = match value.view() {
                ValueView::Number(_) => 0,
                ValueView::Boolean(_) => 1,
                ValueView::Null => 2,
                ValueView::Undefined => 3,
                ValueView::String(_) => 4,
                ValueView::Object(_) => 5,
                ValueView::Array(_) => 6,
                ValueView::Function(_) => 7,
                ValueView::Map(_) => 8,
                ValueView::Set(_) => 9,
                ValueView::Proxy(_) => 10,
                ValueView::BigInt(_) => 11,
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
        let value = Value::string_from_utf8("\u{F0000}")
            .into_js_string()
            .expect("constructor must return a string");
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
