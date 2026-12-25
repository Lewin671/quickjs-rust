//! Tier-B lazy built-in realization registry.
//!
//! Tier-A intrinsics (`Object`, `Function`, `Symbol`, and core globals
//! `NaN`/`Infinity`/`undefined`/`globalThis`) are installed eagerly on realm
//! creation. All remaining 30 built-in families are deferred behind a single
//! 32-bit pending bitmask on `RealmState` and realized at most once on first
//! global-name or intrinsic-handle access.

use crate::{
    ObjectRef, Value, array, array_buffer, async_function, async_generator, atomics, bigint,
    boolean,
    context::{
        ConstructorIntrinsic, Context, IntrinsicConstructor, PrimitiveIntrinsic,
        RealmPrototypeIntrinsic,
    },
    data_view, date, disposable_stack, error, finalization_registry, generator, global, iterator,
    json, map, math, number, promise, proxy, reflect, regexp, set, string, typed_array, weak_map,
    weak_ref, weak_set,
};

#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum LazyBuiltinFamily {
    GlobalFunctions = 0,
    Iterator = 1,
    Array = 2,
    String = 3,
    Number = 4,
    Boolean = 5,
    BigInt = 6,
    Math = 7,
    Error = 8,
    Date = 9,
    RegExp = 10,
    Json = 11,
    Promise = 12,
    Proxy = 13,
    Reflect = 14,
    Map = 15,
    Set = 16,
    WeakMap = 17,
    WeakSet = 18,
    WeakRef = 19,
    FinalizationRegistry = 20,
    ArrayBuffer = 21,
    SharedArrayBuffer = 22,
    DataView = 23,
    TypedArrays = 24,
    Atomics = 25,
    DisposableStack = 26,
    AsyncFunction = 27,
    AsyncGenerator = 28,
    Generator = 29,
}

impl LazyBuiltinFamily {
    pub(crate) const COUNT: usize = 30;
    pub(crate) const ALL_MASK: u32 = (1_u32 << Self::COUNT) - 1;

    pub(crate) const ALL: [Self; Self::COUNT] = [
        Self::GlobalFunctions,
        Self::Iterator,
        Self::Array,
        Self::String,
        Self::Number,
        Self::Boolean,
        Self::BigInt,
        Self::Math,
        Self::Error,
        Self::Date,
        Self::RegExp,
        Self::Json,
        Self::Promise,
        Self::Proxy,
        Self::Reflect,
        Self::Map,
        Self::Set,
        Self::WeakMap,
        Self::WeakSet,
        Self::WeakRef,
        Self::FinalizationRegistry,
        Self::ArrayBuffer,
        Self::SharedArrayBuffer,
        Self::DataView,
        Self::TypedArrays,
        Self::Atomics,
        Self::DisposableStack,
        Self::AsyncFunction,
        Self::AsyncGenerator,
        Self::Generator,
    ];

    #[inline(always)]
    pub(crate) const fn bit(self) -> u32 {
        1_u32 << (self as u32)
    }

    #[inline(always)]
    pub(crate) const fn prereq(self) -> Option<Self> {
        match self {
            Self::Generator => Some(Self::Iterator),
            Self::TypedArrays => Some(Self::Array),
            _ => None,
        }
    }
}

/// Lexicographically sorted Tier-B global property lookup table. Kept as a
/// compact static slice + binary search rather than a 57-arm string match so
/// `.text` stays tiny (~160 B instead of ~2.5 KiB).
const LAZY_GLOBAL_NAMES: &[(&str, LazyBuiltinFamily)] = {
    use LazyBuiltinFamily as F;
    &[
        ("AggregateError", F::Error),
        ("Array", F::Array),
        ("ArrayBuffer", F::ArrayBuffer),
        ("AsyncDisposableStack", F::DisposableStack),
        ("Atomics", F::Atomics),
        ("BigInt", F::BigInt),
        ("BigInt64Array", F::TypedArrays),
        ("BigUint64Array", F::TypedArrays),
        ("Boolean", F::Boolean),
        ("DataView", F::DataView),
        ("Date", F::Date),
        ("DisposableStack", F::DisposableStack),
        ("Error", F::Error),
        ("EvalError", F::Error),
        ("FinalizationRegistry", F::FinalizationRegistry),
        ("Float32Array", F::TypedArrays),
        ("Float64Array", F::TypedArrays),
        ("Int16Array", F::TypedArrays),
        ("Int32Array", F::TypedArrays),
        ("Int8Array", F::TypedArrays),
        ("Iterator", F::Iterator),
        ("JSON", F::Json),
        ("Map", F::Map),
        ("Math", F::Math),
        ("Number", F::Number),
        ("Promise", F::Promise),
        ("Proxy", F::Proxy),
        ("RangeError", F::Error),
        ("ReferenceError", F::Error),
        ("Reflect", F::Reflect),
        ("RegExp", F::RegExp),
        ("Set", F::Set),
        ("SharedArrayBuffer", F::SharedArrayBuffer),
        ("String", F::String),
        ("SuppressedError", F::Error),
        ("SyntaxError", F::Error),
        ("TypeError", F::Error),
        ("URIError", F::Error),
        ("Uint16Array", F::TypedArrays),
        ("Uint32Array", F::TypedArrays),
        ("Uint8Array", F::TypedArrays),
        ("Uint8ClampedArray", F::TypedArrays),
        ("WeakMap", F::WeakMap),
        ("WeakRef", F::WeakRef),
        ("WeakSet", F::WeakSet),
        ("decodeURI", F::GlobalFunctions),
        ("decodeURIComponent", F::GlobalFunctions),
        ("encodeURI", F::GlobalFunctions),
        ("encodeURIComponent", F::GlobalFunctions),
        ("escape", F::GlobalFunctions),
        ("eval", F::GlobalFunctions),
        ("isFinite", F::GlobalFunctions),
        ("isNaN", F::GlobalFunctions),
        ("parseFloat", F::Number),
        ("parseInt", F::Number),
        ("print", F::GlobalFunctions),
        ("unescape", F::GlobalFunctions),
    ]
};

const LAZY_NAME_MIN_LEN: usize = {
    let mut min = usize::MAX;
    let mut i = 0;
    while i < LAZY_GLOBAL_NAMES.len() {
        let len = LAZY_GLOBAL_NAMES[i].0.len();
        if len < min {
            min = len;
        }
        i += 1;
    }
    min
};

const LAZY_NAME_MAX_LEN: usize = {
    let mut max = 0;
    let mut i = 0;
    while i < LAZY_GLOBAL_NAMES.len() {
        let len = LAZY_GLOBAL_NAMES[i].0.len();
        if len > max {
            max = len;
        }
        i += 1;
    }
    max
};

/// 64-bit bitmap of valid starting bytes (`b - b'A'`) across all Tier-B lazy
/// global names (`'A'..='z'` spans 58 values `< 64`), letting non-candidate
/// identifier misses reject inline in 3 instructions without a cold call or
/// binary search.
const LAZY_FIRST_BYTE_MASK: u64 = {
    let mut mask = 0u64;
    let mut i = 0;
    while i < LAZY_GLOBAL_NAMES.len() {
        let b = LAZY_GLOBAL_NAMES[i].0.as_bytes()[0];
        let idx = b.wrapping_sub(b'A');
        assert!(
            idx < 64,
            "Tier-B lazy global name must start with ASCII A..=z"
        );
        mask |= 1u64 << idx;
        i += 1;
    }
    mask
};

/// Compile-time multiplicative hash constant producing a collision-free
/// 256-slot table over all Tier-B lazy global names (`LAZY_GLOBAL_NAMES`).
const LAZY_HASH_MUL: u32 = 0x9e9b_7a79;

/// Constant-time 32-bit hash over `(b[0], b[1], b[2], b[(len-1)>>1], b[len-1], len)`.
/// Caller guarantees `bytes.len() >= LAZY_NAME_MIN_LEN` (3), so every index is
/// proven in-bounds with zero loops and zero bounds checks.
#[inline(always)]
const fn lazy_name_hash(bytes: &[u8]) -> u32 {
    let len = bytes.len();
    let mid = (len - 1) >> 1;
    let packed = (bytes[0] as u32)
        | ((bytes[1] as u32) << 8)
        | ((bytes[mid] as u32) << 16)
        | ((bytes[len - 1] as u32) << 24);
    let mixed = packed ^ (((bytes[2] as u32) << 5) | (len as u32));
    mixed.wrapping_mul(LAZY_HASH_MUL)
}

/// Collision-free direct-mapped perfect hash table over `LAZY_GLOBAL_NAMES`
/// (512 B in `.rodata`). Slot `0` is empty; occupied slots encode
/// `(tag8 << 8) | (index + 1)` where `tag8 = (h >> 16) as u8` and `index`
/// indexes `LAZY_GLOBAL_NAMES` directly in O(1) without binary search.
const LAZY_HASH_TABLE: [u16; 256] = {
    let mut table = [0u16; 256];
    let mut i = 0;
    while i < LAZY_GLOBAL_NAMES.len() {
        let bytes = LAZY_GLOBAL_NAMES[i].0.as_bytes();
        assert!(
            bytes.len() >= LAZY_NAME_MIN_LEN && bytes.len() <= LAZY_NAME_MAX_LEN,
            "Tier-B lazy global name length out of range"
        );
        let h = lazy_name_hash(bytes);
        let slot = (h >> 24) as usize;
        assert!(
            table[slot] == 0,
            "LAZY_HASH_TABLE slot collision; choose a new LAZY_HASH_MUL"
        );
        let tag = ((h >> 16) & 0xff) as u16;
        table[slot] = (tag << 8) | ((i + 1) as u16);
        i += 1;
    }
    table
};

/// Fast inline pre-filter returning the matched `LAZY_HASH_TABLE` entry if
/// `name` matches a Tier-B lazy global's length bounds, starting-byte bitmap,
/// perfect-hash slot, and 8-bit tag (~0.04% false-positive rate).
#[inline(always)]
fn lazy_hash_entry(name: &str) -> Option<u16> {
    let bytes = name.as_bytes();
    let len = bytes.len();
    if !(LAZY_NAME_MIN_LEN..=LAZY_NAME_MAX_LEN).contains(&len) {
        return None;
    }
    let idx = bytes[0].wrapping_sub(b'A');
    if idx >= 64 || ((LAZY_FIRST_BYTE_MASK >> idx) & 1) == 0 {
        return None;
    }
    let h = lazy_name_hash(bytes);
    let entry = LAZY_HASH_TABLE[(h >> 24) as usize];
    (entry != 0 && (entry >> 8) as u8 == (h >> 16) as u8).then_some(entry)
}

/// Fast inline pre-filter: returns `false` immediately if `name` cannot match
/// any Tier-B lazy global name by length, starting byte, or perfect-hash tag.
#[inline(always)]
pub(crate) fn may_be_lazy_global_name(name: &str) -> bool {
    lazy_hash_entry(name).is_some()
}

/// Maps a Tier-B global property name to the lazy built-in family that defines
/// it in O(1), returning `None` immediately for non-built-in or Tier-A names.
#[cold]
#[inline(never)]
pub(crate) fn family_for_global_name(name: &str) -> Option<LazyBuiltinFamily> {
    let entry = lazy_hash_entry(name)?;
    let (key, family) = LAZY_GLOBAL_NAMES.get((entry & 0xff) as usize - 1)?;
    (*key == name).then_some(*family)
}

#[inline]
pub(crate) const fn family_for_constructor_intrinsic(
    kind: ConstructorIntrinsic,
) -> LazyBuiltinFamily {
    use ConstructorIntrinsic as C;
    use LazyBuiltinFamily as F;
    match kind {
        C::GeneratorFunction => F::Generator,
        C::AsyncFunction => F::AsyncFunction,
        C::AsyncGeneratorFunction => F::AsyncGenerator,
        C::Date => F::Date,
        C::RegExp => F::RegExp,
        C::Map => F::Map,
        C::Set => F::Set,
        C::WeakMap => F::WeakMap,
        C::WeakSet => F::WeakSet,
        C::Promise => F::Promise,
        C::ArrayBuffer => F::ArrayBuffer,
        C::SharedArrayBuffer => F::SharedArrayBuffer,
        C::DataView => F::DataView,
        C::TypedArray
        | C::Uint8Array
        | C::Int8Array
        | C::Uint8ClampedArray
        | C::Uint16Array
        | C::Int16Array
        | C::Uint32Array
        | C::Int32Array
        | C::Float32Array
        | C::Float64Array
        | C::BigInt64Array
        | C::BigUint64Array => F::TypedArrays,
        C::WeakRef => F::WeakRef,
        C::FinalizationRegistry => F::FinalizationRegistry,
        C::DisposableStack | C::AsyncDisposableStack => F::DisposableStack,
        C::Iterator => F::Iterator,
    }
}

#[inline]
pub(crate) const fn family_for_realm_prototype(kind: RealmPrototypeIntrinsic) -> LazyBuiltinFamily {
    use LazyBuiltinFamily as F;
    use RealmPrototypeIntrinsic as R;
    match kind {
        R::Generator => F::Generator,
        R::AsyncGenerator | R::AsyncIterator => F::AsyncGenerator,
        R::IteratorHelper
        | R::WrapForValidIterator
        | R::ArrayIterator
        | R::StringIterator
        | R::MapIterator
        | R::SetIterator
        | R::RegExpStringIterator => F::Iterator,
    }
}

#[inline]
pub(crate) const fn family_for_intrinsic_constructor(
    kind: IntrinsicConstructor,
) -> LazyBuiltinFamily {
    use IntrinsicConstructor as I;
    use LazyBuiltinFamily as F;
    match kind {
        I::Array => F::Array,
        I::RegExp => F::RegExp,
        I::Promise => F::Promise,
        I::ArrayBuffer => F::ArrayBuffer,
        I::SharedArrayBuffer => F::SharedArrayBuffer,
        I::Iterator => F::Iterator,
        I::Uint8Array
        | I::Int8Array
        | I::Uint8ClampedArray
        | I::Uint16Array
        | I::Int16Array
        | I::Uint32Array
        | I::Int32Array
        | I::Float32Array
        | I::Float64Array
        | I::BigInt64Array
        | I::BigUint64Array => F::TypedArrays,
    }
}

#[inline]
pub(crate) const fn family_for_primitive_intrinsic(
    kind: PrimitiveIntrinsic,
) -> Option<LazyBuiltinFamily> {
    use LazyBuiltinFamily as F;
    use PrimitiveIntrinsic as P;
    match kind {
        P::Boolean => Some(F::Boolean),
        P::Number => Some(F::Number),
        P::String => Some(F::String),
        P::BigInt => Some(F::BigInt),
        P::Symbol => None,
    }
}

/// Installs one Tier-B built-in family into `env`. Callers must ensure any
/// `family.prereq()` has already been installed and that this family's pending
/// bit has already been cleared to avoid re-entrancy loops.
#[cold]
#[inline(never)]
pub(crate) fn install_family(
    family: LazyBuiltinFamily,
    env: &mut Context<'_>,
    global_this: &Value,
    object_prototype: ObjectRef,
) {
    use LazyBuiltinFamily as F;
    match family {
        F::GlobalFunctions => global::install_global_functions_lazy(env, global_this),
        F::Iterator => iterator::install_iterator(env, global_this, object_prototype),
        F::Array => {
            array::install_array(env, global_this, object_prototype);
            // Snapshot `%Array.prototype.toString%` immediately before JS can
            // mutate `Array.prototype.toString`, so lazy TypedArray realization
            // always aliases the pristine intrinsic function per ES2025.
            if let Some(array_proto) = env.realm().array_prototype_ref()
                && let Some(to_string) = array_proto.own_property("toString")
                && let crate::ValueView::Function(to_string_fn) = to_string.value.view()
            {
                env.realm()
                    .initialize_array_proto_to_string(to_string_fn.clone());
            }
        }
        F::String => {
            string::install_string(env, global_this, object_prototype);
            string::install_string_well_known_symbols(env);
        }
        F::Number => number::install_number(env, global_this, object_prototype),
        F::Boolean => boolean::install_boolean(env, global_this, object_prototype),
        F::BigInt => {
            bigint::install_bigint(env, global_this, object_prototype);
            bigint::install_bigint_well_known_symbols(env);
        }
        F::Math => math::install_math(env, global_this, object_prototype),
        F::Error => error::install_error(env, global_this, object_prototype),
        F::Date => date::install_date(env, global_this, object_prototype),
        F::RegExp => regexp::install_regexp(env, global_this, object_prototype),
        F::Json => json::install_json(env, global_this, object_prototype),
        F::Promise => promise::install_promise(env, global_this, object_prototype),
        F::Proxy => proxy::install_proxy(env, global_this, object_prototype),
        F::Reflect => reflect::install_reflect(env, global_this, object_prototype),
        F::Map => map::install_map(env, global_this, object_prototype),
        F::Set => set::install_set(env, global_this, object_prototype),
        F::WeakMap => weak_map::install_weak_map(env, global_this, object_prototype),
        F::WeakSet => weak_set::install_weak_set(env, global_this, object_prototype),
        F::WeakRef => weak_ref::install_weak_ref(env, global_this, object_prototype),
        F::FinalizationRegistry => {
            finalization_registry::install_finalization_registry(
                env,
                global_this,
                object_prototype,
            );
        }
        F::ArrayBuffer => array_buffer::install_array_buffer(env, global_this, object_prototype),
        F::SharedArrayBuffer => {
            array_buffer::install_shared_array_buffer(env, global_this, object_prototype);
        }
        F::DataView => data_view::install_data_view(env, global_this, object_prototype),
        F::TypedArrays => {
            typed_array::install_typed_arrays(env, global_this, object_prototype);
            typed_array::alias_array_prototype_to_string(env);
            if let Some(saved) = env.realm().array_proto_to_string()
                && let Some(ta_proto) = env
                    .realm()
                    .constructor_prototype_ref(ConstructorIntrinsic::TypedArray)
            {
                ta_proto.define_non_enumerable("toString".to_owned(), Value::function(saved));
            }
        }
        F::Atomics => atomics::install_atomics(env, global_this, object_prototype),
        F::DisposableStack => {
            disposable_stack::install_disposable_stack(env, global_this, object_prototype);
        }
        F::AsyncFunction => {
            async_function::install_async_function(env, global_this, object_prototype);
        }
        F::AsyncGenerator => {
            async_generator::install_async_generator(env, global_this, object_prototype);
        }
        F::Generator => generator::install_generator(env, global_this, object_prototype),
    }
}

/// Eagerly installs all Tier-B families in prerequisite-safe order. Used only
/// for synthetic test realms whose `global_this` is not registered as
/// `realm.global_object()`.
#[cold]
#[inline(never)]
pub(crate) fn install_all_families(
    env: &mut Context<'_>,
    global_this: &Value,
    object_prototype: ObjectRef,
) {
    for family in LazyBuiltinFamily::ALL {
        install_family(family, env, global_this, object_prototype.clone());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Runtime, Value};
    use std::collections::BTreeSet;

    #[test]
    fn lazy_global_names_table_is_strictly_sorted_and_complete() {
        for pair in LAZY_GLOBAL_NAMES.windows(2) {
            assert!(
                pair[0].0 < pair[1].0,
                "LAZY_GLOBAL_NAMES out of order: {:?} >= {:?}",
                pair[0].0,
                pair[1].0
            );
        }
        for &(name, family) in LAZY_GLOBAL_NAMES {
            assert_eq!(family_for_global_name(name), Some(family));
        }
        assert_eq!(family_for_global_name("Object"), None);
        assert_eq!(family_for_global_name("Function"), None);
        assert_eq!(family_for_global_name("Symbol"), None);
        assert_eq!(family_for_global_name("x"), None);
        for non_lazy in [
            "evaluate",
            "environment",
            "param",
            "part",
            "parse",
            "position",
            "input",
            "path",
            "data",
            "isFunction",
            "isNumeric",
            "JSONata",
            "decimal",
            "Evaluate",
            "enclosingEnvironment",
            "parent",
            "parser",
        ] {
            assert!(
                !may_be_lazy_global_name(non_lazy),
                "near-miss identifier `{non_lazy}` should be rejected inline"
            );
            assert_eq!(family_for_global_name(non_lazy), None);
        }
    }

    #[test]
    fn closure_capturing_shadowed_lazy_names_does_not_realize_builtins() {
        let runtime = Runtime::new();
        let realm = runtime.main_realm();
        let inner = realm.inner_realm();
        let result = realm
            .eval(
                "(function() { \
                     let Map = 40, Date = 2; \
                     async function read() { return Map + Date; } \
                     let p = read(); \
                     return typeof p; \
                 })()",
            )
            .expect("async closure reading shadowed lazy names");
        assert_eq!(result, Value::string("object".into()));
        let pending = inner.pending_lazy_mask();
        assert_ne!(
            pending & LazyBuiltinFamily::Map.bit(),
            0,
            "captured local named `Map` must not realize globalThis.Map"
        );
        assert_ne!(
            pending & LazyBuiltinFamily::Date.bit(),
            0,
            "captured local named `Date` must not realize globalThis.Date"
        );
    }

    #[test]
    fn fresh_realm_and_simple_eval_keep_all_tier_b_families_unrealized() {
        let runtime = Runtime::new();
        let realm = runtime.main_realm();
        let inner = realm.inner_realm();
        let global = inner.global_object().expect("globalThis");
        assert_eq!(inner.pending_lazy_mask(), LazyBuiltinFamily::ALL_MASK);
        assert!(global.has_lazy_builtins());

        assert_eq!(realm.eval("1 + 2"), Ok(Value::number(3.0)));
        assert_eq!(
            realm.eval("var x = 10; function add(a) { return a + 1; } add(x * 3)"),
            Ok(Value::number(31.0))
        );
        assert_eq!(
            realm.eval("typeof Object + ':' + typeof Function + ':' + typeof Symbol"),
            Ok(Value::string("function:function:function".into()))
        );
        assert_eq!(
            inner.pending_lazy_mask(),
            LazyBuiltinFamily::ALL_MASK,
            "simple scripts and Tier-A globals must not realize any Tier-B family"
        );
        assert!(global.has_lazy_builtins());
    }

    #[test]
    fn single_family_realization_triggers_only_expected_families() {
        let check = |src: &str, expected_cleared: &[LazyBuiltinFamily]| {
            let runtime = Runtime::new();
            let realm = runtime.main_realm();
            let inner = realm.inner_realm();
            realm.eval(src).unwrap_or_else(|e| panic!("{src}: {e:?}"));
            let mut expected_mask = LazyBuiltinFamily::ALL_MASK;
            for f in expected_cleared {
                expected_mask &= !f.bit();
            }
            assert_eq!(
                inner.pending_lazy_mask(),
                expected_mask,
                "unexpected pending mask after `{src}`"
            );
        };

        check("typeof Date", &[LazyBuiltinFamily::Date]);
        check("typeof globalThis.RegExp", &[LazyBuiltinFamily::RegExp]);
        check("typeof globalThis['Map']", &[LazyBuiltinFamily::Map]);
        check("typeof globalThis.Set", &[LazyBuiltinFamily::Set]);
        check("with (globalThis) { Math.PI }", &[LazyBuiltinFamily::Math]);
        check("parseInt('42')", &[LazyBuiltinFamily::Number]);
        check("eval('1 + 2')", &[LazyBuiltinFamily::GlobalFunctions]);
        check("/abc/.test('abc')", &[LazyBuiltinFamily::RegExp]);
        check("[1, 2].length", &[LazyBuiltinFamily::Array]);
        check("'abc'.toUpperCase()", &[LazyBuiltinFamily::String]);
        check("(1.5).toFixed(1)", &[LazyBuiltinFamily::Number]);
        check("true.toString()", &[LazyBuiltinFamily::Boolean]);
        check("(1n).toString()", &[LazyBuiltinFamily::BigInt]);
        check(
            "try { null.x } catch (e) { e instanceof TypeError }",
            &[LazyBuiltinFamily::Error],
        );
        check("async function f() {}", &[LazyBuiltinFamily::AsyncFunction]);
        check(
            "function* g() { yield 1; }",
            &[LazyBuiltinFamily::Generator, LazyBuiltinFamily::Iterator],
        );
        check(
            "async function* ag() { yield 1; }",
            &[LazyBuiltinFamily::AsyncGenerator],
        );
        check(
            "new Uint8Array(2).length",
            &[
                LazyBuiltinFamily::TypedArrays,
                LazyBuiltinFamily::Array,
                LazyBuiltinFamily::ArrayBuffer,
            ],
        );
    }

    #[test]
    fn delete_overwrite_define_property_lexical_and_for_in_preserve_es2025() {
        let runtime = Runtime::new();
        let realm = runtime.main_realm();

        assert_eq!(
            realm.eval(
                r#"
                const d1 = delete globalThis.Date;
                const d2 = typeof Date === "undefined";
                const d3 = !("Date" in globalThis);
                const d4 = !Object.getOwnPropertyNames(globalThis).includes("Date");
                d1 && d2 && d3 && d4
                "#
            ),
            Ok(Value::boolean(true))
        );

        let rt2 = Runtime::new();
        let r2 = rt2.main_realm();
        assert_eq!(
            r2.eval(
                r#"
                globalThis.RegExp = 42;
                const descR = Object.getOwnPropertyDescriptor(globalThis, "RegExp");
                Object.defineProperty(globalThis, "Map", { writable: false });
                const descM = Object.getOwnPropertyDescriptor(globalThis, "Map");
                let Set = 123;
                const lexOk = Set === 123 && typeof globalThis.Set === "function" && Set === 123;
                descR.value === 42 && descR.writable && !descR.enumerable && descR.configurable
                    && typeof descM.value === "function" && !descM.writable && !descM.enumerable && descM.configurable
                    && lexOk
                "#
            ),
            Ok(Value::boolean(true))
        );

        // Own non-enumerable unrealized global must shadow enumerable Object.prototype key in for..in.
        let rt3 = Runtime::new();
        let r3 = rt3.main_realm();
        assert_eq!(
            r3.eval(
                r#"
                Object.prototype.Date = 7;
                let sawDate = false;
                for (var k in globalThis) {
                    if (k === "Date") sawDate = true;
                }
                !sawDate
                "#
            ),
            Ok(Value::boolean(true))
        );
    }

    #[test]
    fn typed_array_to_string_aliases_pristine_array_prototype_to_string_after_mutation() {
        let runtime = Runtime::new();
        let realm = runtime.main_realm();
        assert_eq!(
            realm.eval(
                r#"
                const orig = Array.prototype.toString;
                Array.prototype.toString = function() { return "mutated"; };
                Uint8Array.prototype.toString === orig
                    && Uint8Array.prototype.toString !== Array.prototype.toString
                    && new Uint8Array([1, 2]).toString() === "1,2"
                "#
            ),
            Ok(Value::boolean(true))
        );
    }

    #[test]
    fn enumeration_and_integrity_realize_all_families_and_clear_flag() {
        let runtime = Runtime::new();
        let realm = runtime.main_realm();
        let inner = realm.inner_realm();
        let global = inner.global_object().expect("globalThis");
        assert!(global.has_lazy_builtins());

        let lazy_names: BTreeSet<String> = global
            .own_property_names()
            .into_iter()
            .map(|s| s.to_utf8_lossy())
            .collect();
        assert_eq!(inner.pending_lazy_mask(), 0);
        assert!(!global.has_lazy_builtins());

        // Compare against eagerly installed synthetic global object.
        let atoms = crate::property::atom::AtomDomain::new();
        let eager_global_obj = ObjectRef::new(std::collections::HashMap::new(), &atoms);
        let eager_global = Value::object(eager_global_obj.clone());
        let mut root = crate::context::HostRoot::new(crate::context::new_realm_sharing_atoms(
            std::collections::HashMap::new(),
            atoms,
        ));
        crate::initialize_builtins(&mut root.context(), &eager_global);
        let eager_names: BTreeSet<String> = eager_global_obj
            .own_property_names()
            .into_iter()
            .map(|s| s.to_utf8_lossy())
            .collect();
        assert_eq!(
            lazy_names, eager_names,
            "lazy and eager global property name sets must match exactly"
        );

        // Object.freeze on a fresh realm realizes all Tier-B globals before freezing.
        let rt2 = Runtime::new();
        let r2 = rt2.main_realm();
        assert_eq!(
            r2.eval(
                r#"
                Object.freeze(globalThis);
                const d = Object.getOwnPropertyDescriptor(globalThis, "Date");
                Object.isFrozen(globalThis) && typeof d.value === "function" && !d.writable && !d.configurable
                "#
            ),
            Ok(Value::boolean(true))
        );
    }

    #[test]
    fn orphan_teardown_never_resurrects_globals_while_intrinsics_still_work() {
        let closure = {
            let runtime = Runtime::new();
            let realm = runtime.main_realm();
            let inner = realm.inner_realm();
            let func = realm
                .eval(
                    r#"
                    (function () {
                        const arr = [1, 2, 3].map(x => x * 2);
                        let errName = "";
                        try { null.x; } catch (e) { errName = e.name; }
                        return arr.join(",") + "|" + errName + "|" + typeof Date + "|" + typeof globalThis;
                    })
                    "#,
                )
                .expect("closure");
            assert_eq!(inner.pending_lazy_mask(), LazyBuiltinFamily::ALL_MASK);
            func
        };

        let crate::ValueOwned::Function(func) = closure.into_owned() else {
            panic!("expected function");
        };
        let realm = func.creation_realm().clone();
        let mut root = crate::context::HostRoot::new(realm);
        let mut env = root.context();
        let result = crate::call_function(
            Value::function(func),
            Value::undefined(),
            Vec::new(),
            &mut env,
            false,
        )
        .expect("orphan closure call");
        assert_eq!(
            result,
            Value::string("2,4,6|TypeError|undefined|undefined".into())
        );
    }

    #[test]
    fn promoted_globals_and_math_fusion_work_with_lazy_realization() {
        let runtime = Runtime::new();
        let realm = runtime.main_realm();
        let res = realm
            .eval(
                r#"
                var total = 0;
                for (var i = 0; i < 200; i++) {
                    total += Math.abs(-i);
                    if (i === 100) {
                        total += [1, 2][1] + "ab".indexOf("b");
                    }
                }
                total
                "#,
            )
            .expect("promoted loop");
        assert_eq!(res, Value::number(19903.0));
        assert!(realm.inner_realm().math_pristine_is_valid());
    }

    #[test]
    fn lazy_global_ic_hits_own_properties_and_guards_layout_twins_and_prototypes() {
        // 1. Hot positive IC hits on `globalThis` own properties + delete/redefine
        //    while `LAZY_BUILTINS` remains active.
        let runtime = Runtime::new();
        let realm = runtime.main_realm();
        let res = realm
            .eval(
                r#"
                globalThis.hotVal = 10;
                function readHot(o) { return o.hotVal; }
                function readComp(o, k) { return o[k]; }
                let sum = 0;
                for (let i = 0; i < 64; i++) {
                    sum += readHot(globalThis) + readComp(globalThis, "hotVal");
                }
                const beforeDate = typeof readComp(globalThis, "Date");
                const delOk = delete globalThis.Date;
                const afterDel = typeof globalThis.Date + "|" + typeof readComp(globalThis, "Date");
                globalThis.Date = 77;
                const afterRedef = globalThis.Date + "|" + readComp(globalThis, "Date");
                sum + "|" + beforeDate + "|" + delOk + "|" + afterDel + "|" + afterRedef
                "#,
            )
            .expect("globalThis positive IC + delete/redefine");
        assert_eq!(
            res,
            Value::string("1280|function|true|undefined|undefined|77|77".into())
        );
        assert!(
            realm
                .inner_realm()
                .global_object()
                .expect("globalThis")
                .has_lazy_builtins(),
            "unrelated families must stay deferred"
        );

        // 2. Adversarial layout twin: a synthetic object with identical Tier-A
        //    properties/descriptors as `globalThis` + `Object.prototype.Date`
        //    must NEVER poison a monomorphic/method/missing IC read of `globalThis.Date`.
        let rt_twin = Runtime::new();
        let r_twin = rt_twin.main_realm();
        let twin_res = r_twin
            .eval(
                r#"
                Object.prototype.Date = function poisoned() { return "POISON"; };
                const fake = {};
                Object.defineProperty(fake, "Object", { value: Object, writable: true, enumerable: false, configurable: true });
                Object.defineProperty(fake, "Function", { value: Function, writable: true, enumerable: false, configurable: true });
                Object.defineProperty(fake, "Symbol", { value: Symbol, writable: true, enumerable: false, configurable: true });
                Object.defineProperty(fake, "NaN", { value: NaN, writable: false, enumerable: false, configurable: false });
                Object.defineProperty(fake, "Infinity", { value: Infinity, writable: false, enumerable: false, configurable: false });
                Object.defineProperty(fake, "undefined", { value: undefined, writable: false, enumerable: false, configurable: false });
                Object.defineProperty(fake, "globalThis", { value: fake, writable: true, enumerable: false, configurable: true });
                function getDateProp(o) { return o.Date; }
                function callDateMethod(o) { return typeof o.Date === "function" ? o.Date.name : "none"; }
                function getMissingRegExp(o) { return o.RegExp; }
                for (let i = 0; i < 32; i++) {
                    getDateProp(fake);
                    callDateMethod(fake);
                    getMissingRegExp(fake);
                }
                const gDate = getDateProp(globalThis);
                const gMethod = callDateMethod(globalThis);
                const gRegExp = getMissingRegExp(globalThis);
                (gDate !== Object.prototype.Date) + "|" + (gDate.name === "Date") + "|" + gMethod + "|" + (typeof gRegExp === "function")
                "#,
            )
            .expect("layout twin adversarial check");
        assert_eq!(
            twin_res,
            Value::string("true|true|Date|true".into()),
            "layout-twin non-own/missing ICs must not poison globalThis lazy builtins"
        );

        // 3. Installing `globalThis` as a `[[Prototype]]` (`Object.create`,
        //    `Object.setPrototypeOf`, `Array`, `Function`) realizes all pending
        //    lazy built-ins so prototype-chain fast paths remain sound.
        for script in [
            r#"
            const child = Object.create(globalThis);
            (typeof child.Date === "function") && (typeof child["RegExp"] === "function")
            "#,
            r#"
            const child = {};
            Object.setPrototypeOf(child, globalThis);
            (typeof child.Map === "function") && (typeof child["Set"] === "function")
            "#,
            r#"
            const arr = [];
            Object.setPrototypeOf(arr, globalThis);
            typeof arr.Promise === "function"
            "#,
            r#"
            function fn() {}
            Object.setPrototypeOf(fn, globalThis);
            typeof fn.WeakMap === "function"
            "#,
        ] {
            let rt = Runtime::new();
            let r = rt.main_realm();
            assert_eq!(r.eval(script), Ok(Value::boolean(true)), "{script}");
            assert!(
                !r.inner_realm()
                    .global_object()
                    .expect("globalThis")
                    .has_lazy_builtins(),
                "installing globalThis as [[Prototype]] must clear LAZY_BUILTINS: {script}"
            );
        }

        // 4. `PROMOTED_GLOBALS` + `Object.create(globalThis)` inside loop.
        let rt_promo = Runtime::new();
        let r_promo = rt_promo.main_realm();
        let promo_res = r_promo
            .eval(
                r#"
                var acc = 0;
                var child = null;
                for (var i = 0; i < 64; i++) {
                    acc += i;
                    if (i === 32) {
                        child = Object.create(globalThis);
                    }
                }
                acc + "|" + (typeof child.Date) + "|" + (typeof child.Map)
                "#,
            )
            .expect("promoted globals + Object.create(globalThis)");
        assert_eq!(promo_res, Value::string("2016|function|function".into()));
    }
}
