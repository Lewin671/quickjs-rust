use std::cell::Cell;
use std::collections::HashMap;

use crate::value::{FIXED_BACKING_DETACHED, FIXED_BACKING_HEADER_LEN, FixedBufferBacking};
use crate::{
    Function, NativeFunction, ObjectRef, Property, PropertyKey, Prototype, RuntimeError, Value,
    array_buffer, construct_function, ensure_constructor, property_value, property_value_key,
    symbol, to_number_with_env,
};

mod base64;
pub(crate) mod codec;
mod construct;
mod element;
mod iteration;
mod ordering;

pub(crate) use base64::*;
pub(crate) use construct::{native_typed_array, native_typed_array_from, native_typed_array_of};
pub(crate) use element::{
    IndexedDefine, IndexedDelete, IndexedRead, IndexedWrite, canonical_index_is_valid,
    canonical_numeric_index, define_indexed_element_value, define_indexed_property_descriptor,
    define_integer_indexed_element_value, define_integer_indexed_property_descriptor,
    delete_indexed_element, delete_integer_indexed_element, get_view_element,
    indexed_element_value, integer_indexed_value, is_valid_integer_index, read_view_elements,
    set_indexed_element, set_integer_indexed_element, set_view_element, try_read_index_value_fast,
    try_set_integer_indexed_primitive_element, try_set_integer_indexed_primitive_element_fast,
};
#[cfg(feature = "agents")]
pub(crate) use element::{read_element, write_element};
pub(crate) use iteration::*;
pub(crate) use ordering::*;

const MAX_TYPED_ARRAY_LENGTH: usize = 1_000_000;

/// Compact 1-byte discriminant for the 11 concrete TypedArray element kinds,
/// ordered with the hottest numeric views first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub(crate) enum TypedArrayKind {
    Float64 = 0,
    Int32 = 1,
    Uint32 = 2,
    Uint8 = 3,
    Float32 = 4,
    Uint16 = 5,
    Int16 = 6,
    Int8 = 7,
    Uint8Clamped = 8,
    BigInt64 = 9,
    BigUint64 = 10,
}

impl TypedArrayKind {
    #[inline(always)]
    pub(crate) const fn from_native(native: NativeFunction) -> Self {
        match native {
            NativeFunction::Float64Array => Self::Float64,
            NativeFunction::Int32Array => Self::Int32,
            NativeFunction::Uint32Array => Self::Uint32,
            NativeFunction::Uint8Array => Self::Uint8,
            NativeFunction::Float32Array => Self::Float32,
            NativeFunction::Uint16Array => Self::Uint16,
            NativeFunction::Int16Array => Self::Int16,
            NativeFunction::Int8Array => Self::Int8,
            NativeFunction::Uint8ClampedArray => Self::Uint8Clamped,
            NativeFunction::BigInt64Array => Self::BigInt64,
            NativeFunction::BigUint64Array => Self::BigUint64,
            _ => unreachable!(),
        }
    }

    #[inline(always)]
    pub(crate) const fn is_big_int(self) -> bool {
        matches!(self, Self::BigInt64 | Self::BigUint64)
    }

    #[inline(always)]
    pub(crate) const fn shift(self) -> u32 {
        match self {
            Self::Uint8 | Self::Int8 | Self::Uint8Clamped => 0,
            Self::Uint16 | Self::Int16 => 1,
            Self::Int32 | Self::Uint32 | Self::Float32 => 2,
            Self::Float64 | Self::BigInt64 | Self::BigUint64 => 3,
        }
    }
}

#[derive(Clone)]
pub(crate) struct TypedArraySlots {
    /// Direct handle to a fixed-length non-resizable ordinary ArrayBuffer's
    /// `[state_hdr (8 B), payload...]` slice. `None` for resizable ordinary
    /// ArrayBuffers, length-tracking views, and SharedArrayBuffers.
    fixed_backing: Option<FixedBufferBacking>,
    /// `FIXED_BACKING_HEADER_LEN + byte_offset`, precomputed for fixed-backing
    /// indexing.
    byte_offset_plus_hdr: usize,
    fixed_length: usize,
    kind: TypedArrayKind,
    length_tracking: bool,
    native: NativeFunction,
    byte_offset: usize,
    buffer: ObjectRef,
}

impl TypedArraySlots {
    pub(crate) fn new(
        native: NativeFunction,
        buffer: ObjectRef,
        byte_offset: usize,
        fixed_length: usize,
        length_tracking: bool,
    ) -> Self {
        let kind = TypedArrayKind::from_native(native);
        let fixed_backing = if length_tracking {
            None
        } else {
            buffer.fixed_ordinary_buffer_backing()
        };
        let byte_offset_plus_hdr = FIXED_BACKING_HEADER_LEN + byte_offset;
        if let Some(ref backing) = fixed_backing {
            debug_assert!(
                backing.len() >= FIXED_BACKING_HEADER_LEN,
                "fixed backing must include header"
            );
            debug_assert!(
                fixed_length
                    .checked_mul(1usize << kind.shift())
                    .and_then(|byte_len| byte_offset_plus_hdr.checked_add(byte_len))
                    .is_some_and(|end| end <= backing.len()),
                "fixed-length view bounds must lie within fixed backing"
            );
        }
        Self {
            fixed_backing,
            byte_offset_plus_hdr,
            fixed_length,
            kind,
            length_tracking,
            native,
            byte_offset,
            buffer,
        }
    }

    #[inline(always)]
    pub(crate) fn fixed_backing(&self) -> Option<&[Cell<u8>]> {
        self.fixed_backing.as_deref()
    }

    #[inline(always)]
    pub(crate) fn buffer_ref(&self) -> &ObjectRef {
        &self.buffer
    }

    #[inline(always)]
    pub(crate) fn into_buffer(self) -> ObjectRef {
        self.buffer
    }

    /// Current effective element count of this TypedArray view for a backing
    /// buffer of `buffer_byte_length` bytes (ECMA-262 TypedArrayLength).
    #[inline(always)]
    pub(crate) fn effective_length(&self, buffer_byte_length: usize, shift: u32) -> usize {
        if self.length_tracking {
            if self.byte_offset > buffer_byte_length {
                return 0;
            }
            return (buffer_byte_length - self.byte_offset) >> shift;
        }
        let Some(byte_length) = self.fixed_length.checked_mul(1usize << shift) else {
            return 0;
        };
        if self
            .byte_offset
            .checked_add(byte_length)
            .is_none_or(|end| end > buffer_byte_length)
        {
            0
        } else {
            self.fixed_length
        }
    }
}

/// Whether `object` carries the TypedArray brand.
pub(crate) fn is_typed_array_object(object: &ObjectRef) -> bool {
    object.is_typed_array_exotic()
}

/// The eleven concrete TypedArray kinds, in installation order.
const TYPED_ARRAY_KINDS: [(&str, NativeFunction); 11] = [
    ("Uint8Array", NativeFunction::Uint8Array),
    ("Int8Array", NativeFunction::Int8Array),
    ("Uint8ClampedArray", NativeFunction::Uint8ClampedArray),
    ("Uint16Array", NativeFunction::Uint16Array),
    ("Int16Array", NativeFunction::Int16Array),
    ("Uint32Array", NativeFunction::Uint32Array),
    ("Int32Array", NativeFunction::Int32Array),
    ("Float32Array", NativeFunction::Float32Array),
    ("Float64Array", NativeFunction::Float64Array),
    ("BigInt64Array", NativeFunction::BigInt64Array),
    ("BigUint64Array", NativeFunction::BigUint64Array),
];

pub(crate) fn install_typed_arrays(
    env: &mut crate::context::Context<'_>,
    global_this: &Value,
    object_prototype: ObjectRef,
) {
    // %TypedArray% intrinsic: the shared [[Prototype]] of every concrete
    // constructor, and the holder of %TypedArray.prototype%.
    let typed_array_prototype = ObjectRef::with_prototype(
        HashMap::new(),
        Some(object_prototype.clone()),
        env.realm().atoms(),
    );
    install_typed_array_prototype_accessors(env, &typed_array_prototype);
    install_typed_array_prototype_methods(env, &typed_array_prototype);

    let typed_array_intrinsic = Function::new_native(
        Some("TypedArray"),
        0,
        NativeFunction::TypedArray,
        true,
        env.realm(),
    );
    env.realm().initialize_constructor_prototype(
        crate::context::ConstructorIntrinsic::TypedArray,
        typed_array_prototype.clone(),
    );
    typed_array_intrinsic.define_property(
        "prototype".to_owned(),
        Property::fixed_non_enumerable(Value::object(typed_array_prototype.clone())),
    );
    typed_array_prototype.define_non_enumerable(
        "constructor".to_owned(),
        Value::function(typed_array_intrinsic.clone()),
    );
    symbol::define_species_accessor(env, &typed_array_intrinsic);
    install_typed_array_static_methods(&typed_array_intrinsic);

    for (name, native) in TYPED_ARRAY_KINDS {
        install_typed_array_constructor(
            env,
            global_this,
            typed_array_prototype.clone(),
            &typed_array_intrinsic,
            name,
            native,
        );
    }
}

/// ES specifies `%TypedArray%.prototype.toString` as the same function object
/// as `%Array.prototype.toString%`. Array is installed after TypedArray in this
/// runtime, so the alias is patched once both prototypes exist.
pub(crate) fn alias_array_prototype_to_string(env: &mut crate::context::Context<'_>) {
    let Some(array_prototype) = env.realm().array_prototype() else {
        return;
    };
    let Some(array_to_string) = array_prototype.own_property("toString") else {
        return;
    };
    let Some(typed_array_prototype) = env
        .realm()
        .constructor_prototype(crate::context::ConstructorIntrinsic::TypedArray)
    else {
        return;
    };
    typed_array_prototype.define_non_enumerable("toString".to_owned(), array_to_string.value);
}

/// Installs the `%TypedArray%.from` and `%TypedArray%.of` static methods on the
/// shared intrinsic; concrete constructors inherit them through the function
/// prototype chain.
fn install_typed_array_static_methods(intrinsic: &Function) {
    for (name, length, native) in [
        ("from", 1, NativeFunction::TypedArrayFrom),
        ("of", 0, NativeFunction::TypedArrayOf),
    ] {
        intrinsic.define_property(
            name.to_owned(),
            Property::non_enumerable(Value::function(Function::new_native(
                Some(name),
                length,
                native,
                false,
                intrinsic.creation_realm(),
            ))),
        );
    }
}

/// Installs `buffer`/`byteLength`/`byteOffset`/`length` accessors and the
/// `Symbol.toStringTag` accessor on `%TypedArray.prototype%`.
fn install_typed_array_prototype_accessors(
    env: &crate::context::Context<'_>,
    prototype: &ObjectRef,
) {
    for (name, native) in [
        ("buffer", NativeFunction::TypedArrayPrototypeBuffer),
        ("byteLength", NativeFunction::TypedArrayPrototypeByteLength),
        ("byteOffset", NativeFunction::TypedArrayPrototypeByteOffset),
        ("length", NativeFunction::TypedArrayPrototypeLength),
    ] {
        prototype.define_property(
            name.to_owned(),
            Property::accessor(
                Some(Value::function(Function::new_native(
                    Some(&format!("get {name}")),
                    0,
                    native,
                    false,
                    env.realm(),
                ))),
                None,
                false,
                true,
            ),
        );
    }
    // %TypedArray.prototype%[Symbol.toStringTag] is a configurable accessor with
    // no setter that returns the constructor name for a branded receiver.
    if let Some(symbol) = symbol::to_string_tag_symbol(env) {
        prototype.define_symbol_property(
            symbol,
            Property::accessor(
                Some(Value::function(Function::new_native(
                    Some("get [Symbol.toStringTag]"),
                    0,
                    NativeFunction::TypedArrayPrototypeToStringTag,
                    false,
                    env.realm(),
                ))),
                None,
                false,
                true,
            ),
        );
    }
}

/// Installs the shared `%TypedArray.prototype%` methods (ES2023 23.2.3),
/// brand-checked through their receiver.
fn install_typed_array_prototype_methods(env: &crate::context::Context<'_>, prototype: &ObjectRef) {
    for (name, length, native) in [
        ("at", 1, NativeFunction::TypedArrayPrototypeAt),
        ("indexOf", 1, NativeFunction::TypedArrayPrototypeIndexOf),
        (
            "lastIndexOf",
            1,
            NativeFunction::TypedArrayPrototypeLastIndexOf,
        ),
        ("includes", 1, NativeFunction::TypedArrayPrototypeIncludes),
        ("join", 1, NativeFunction::TypedArrayPrototypeJoin),
        ("keys", 0, NativeFunction::TypedArrayPrototypeKeys),
        ("values", 0, NativeFunction::TypedArrayPrototypeValues),
        ("entries", 0, NativeFunction::TypedArrayPrototypeEntries),
        ("forEach", 1, NativeFunction::TypedArrayPrototypeForEach),
        ("map", 1, NativeFunction::TypedArrayPrototypeMap),
        ("filter", 1, NativeFunction::TypedArrayPrototypeFilter),
        ("reduce", 1, NativeFunction::TypedArrayPrototypeReduce),
        (
            "reduceRight",
            1,
            NativeFunction::TypedArrayPrototypeReduceRight,
        ),
        ("some", 1, NativeFunction::TypedArrayPrototypeSome),
        ("every", 1, NativeFunction::TypedArrayPrototypeEvery),
        ("find", 1, NativeFunction::TypedArrayPrototypeFind),
        ("findIndex", 1, NativeFunction::TypedArrayPrototypeFindIndex),
        ("findLast", 1, NativeFunction::TypedArrayPrototypeFindLast),
        (
            "findLastIndex",
            1,
            NativeFunction::TypedArrayPrototypeFindLastIndex,
        ),
        ("slice", 2, NativeFunction::TypedArrayPrototypeSlice),
        ("subarray", 2, NativeFunction::TypedArrayPrototypeSubarray),
        ("toString", 0, NativeFunction::TypedArrayPrototypeToString),
        (
            "toLocaleString",
            0,
            NativeFunction::TypedArrayPrototypeToLocaleString,
        ),
        ("set", 1, NativeFunction::TypedArrayPrototypeSet),
        ("fill", 1, NativeFunction::TypedArrayPrototypeFill),
        (
            "copyWithin",
            2,
            NativeFunction::TypedArrayPrototypeCopyWithin,
        ),
        ("reverse", 0, NativeFunction::TypedArrayPrototypeReverse),
        ("sort", 1, NativeFunction::TypedArrayPrototypeSort),
        (
            "toReversed",
            0,
            NativeFunction::TypedArrayPrototypeToReversed,
        ),
        ("toSorted", 1, NativeFunction::TypedArrayPrototypeToSorted),
        ("with", 2, NativeFunction::TypedArrayPrototypeWith),
    ] {
        define_prototype_method(env.realm(), prototype, name, length, native);
    }
    // %TypedArray.prototype%[Symbol.iterator] is the same function object as
    // `values`.
    symbol::define_well_known_iterator_alias(env, prototype, "values");
}

fn define_prototype_method(
    realm: &crate::function::Realm,
    prototype: &ObjectRef,
    name: &str,
    length: usize,
    native: NativeFunction,
) {
    prototype.define_non_enumerable(
        name.to_owned(),
        Value::function(Function::new_native(
            Some(name),
            length,
            native,
            false,
            realm,
        )),
    );
}

fn install_typed_array_constructor(
    env: &mut crate::context::Context<'_>,
    global_this: &Value,
    typed_array_prototype: ObjectRef,
    typed_array_intrinsic: &Function,
    name: &str,
    native: NativeFunction,
) {
    // Each concrete prototype inherits from %TypedArray.prototype%.
    let prototype = ObjectRef::with_prototype(
        HashMap::new(),
        Some(typed_array_prototype),
        env.realm().atoms(),
    );
    let bytes = bytes_per_element(native) as f64;
    if native == NativeFunction::Uint8Array {
        install_uint8_array_prototype_methods(env.realm(), &prototype);
    }

    let constructor = Function::new_native(Some(name), 3, native, true, env.realm());
    if native == NativeFunction::Uint8Array {
        install_uint8_array_static_methods(&constructor);
    }
    // Concrete constructors inherit from %TypedArray% (a function prototype).
    let _ = constructor
        .set_internal_prototype_slot(Some(Prototype::Function(typed_array_intrinsic.clone())));
    constructor.define_property(
        "BYTES_PER_ELEMENT".to_owned(),
        Property::fixed_non_enumerable(Value::number(bytes)),
    );
    prototype.define_non_enumerable(
        "constructor".to_owned(),
        Value::function(constructor.clone()),
    );
    prototype.define_property(
        "BYTES_PER_ELEMENT".to_owned(),
        Property::fixed_non_enumerable(Value::number(bytes)),
    );
    if let Some(kind) = crate::context::ConstructorIntrinsic::from_native(native) {
        env.realm()
            .initialize_constructor_prototype(kind, prototype.clone());
    }
    if let Some(kind) = crate::context::IntrinsicConstructor::from_native(native) {
        env.realm()
            .initialize_intrinsic_constructor(kind, constructor.clone());
    }
    constructor.define_property(
        "prototype".to_owned(),
        Property::fixed_non_enumerable(Value::object(prototype)),
    );

    let value = Value::function(constructor);
    env.insert_realm(name.to_owned(), value.clone());
    if let crate::ValueView::Object(global_object) = global_this.view() {
        global_object.define_non_enumerable(name.to_owned(), value);
    }
}

fn install_uint8_array_prototype_methods(realm: &crate::function::Realm, prototype: &ObjectRef) {
    define_prototype_method(
        realm,
        prototype,
        "toBase64",
        0,
        NativeFunction::Uint8ArrayPrototypeToBase64,
    );
    define_prototype_method(
        realm,
        prototype,
        "setFromBase64",
        1,
        NativeFunction::Uint8ArrayPrototypeSetFromBase64,
    );
    define_prototype_method(
        realm,
        prototype,
        "toHex",
        0,
        NativeFunction::Uint8ArrayPrototypeToHex,
    );
    define_prototype_method(
        realm,
        prototype,
        "setFromHex",
        1,
        NativeFunction::Uint8ArrayPrototypeSetFromHex,
    );
}

fn install_uint8_array_static_methods(constructor: &Function) {
    constructor.define_property(
        "fromBase64".to_owned(),
        Property::non_enumerable(Value::function(Function::new_native(
            Some("fromBase64"),
            1,
            NativeFunction::Uint8ArrayFromBase64,
            false,
            constructor.creation_realm(),
        ))),
    );
    constructor.define_property(
        "fromHex".to_owned(),
        Property::non_enumerable(Value::function(Function::new_native(
            Some("fromHex"),
            1,
            NativeFunction::Uint8ArrayFromHex,
            false,
            constructor.creation_realm(),
        ))),
    );
}

// --- Prototype accessors ----------------------------------------------------

/// `get %TypedArray.prototype%.buffer`: the backing buffer object.
pub(crate) fn native_typed_array_prototype_buffer(
    this_value: Value,
) -> Result<Value, RuntimeError> {
    let object = typed_array_receiver(&this_value)?;
    Ok(typed_array_buffer(&object).map_or(Value::undefined(), Value::object))
}

/// `get %TypedArray.prototype%[Symbol.toStringTag]`: the kind name, or
/// `undefined` for a non-branded receiver (the accessor never throws).
pub(crate) fn native_typed_array_prototype_to_string_tag(
    this_value: Value,
) -> Result<Value, RuntimeError> {
    match this_value.into_owned() {
        crate::ValueOwned::Object(object) if is_typed_array_object(&object) => Ok(Value::string(
            typed_array_name(typed_array_kind(&object))
                .to_owned()
                .into(),
        )),
        _ => Ok(Value::undefined()),
    }
}

/// `get %TypedArray.prototype%.byteLength`.
pub(crate) fn native_typed_array_prototype_byte_length(
    this_value: Value,
) -> Result<Value, RuntimeError> {
    let object = typed_array_receiver(&this_value)?;
    if typed_array_buffer_detached(&object) {
        return Ok(Value::number(0.0));
    }
    let length = typed_array_length(&object);
    let element = bytes_per_element(typed_array_kind(&object)) as f64;
    Ok(Value::number(length as f64 * element))
}

/// `get %TypedArray.prototype%.byteOffset`.
pub(crate) fn native_typed_array_prototype_byte_offset(
    this_value: Value,
) -> Result<Value, RuntimeError> {
    let object = typed_array_receiver(&this_value)?;
    if typed_array_buffer_detached(&object) {
        return Ok(Value::number(0.0));
    }
    if typed_array_is_out_of_bounds(&object) {
        return Ok(Value::number(0.0));
    }
    Ok(Value::number(typed_array_byte_offset(&object) as f64))
}

/// `get %TypedArray.prototype%.length`.
pub(crate) fn native_typed_array_prototype_length(
    this_value: Value,
) -> Result<Value, RuntimeError> {
    let object = typed_array_receiver(&this_value)?;
    if typed_array_buffer_detached(&object) {
        return Ok(Value::number(0.0));
    }
    Ok(Value::number(typed_array_length(&object) as f64))
}

pub(crate) fn typed_array_receiver(value: &Value) -> Result<ObjectRef, RuntimeError> {
    match value.view() {
        crate::ValueView::Object(object) if is_typed_array_object(object) => Ok(object.clone()),
        _ => Err(typed_array_receiver_error()),
    }
}

pub(crate) fn typed_array_receiver_error() -> RuntimeError {
    RuntimeError {
        thrown: None,
        message: "TypeError: TypedArray method called on incompatible receiver".to_owned(),
    }
}

/// Brand-checks `value` as a typed array and validates its buffer is attached,
/// throwing `TypeError` otherwise. Returns the receiver and its current length.
pub(crate) fn validate_typed_array(value: &Value) -> Result<(ObjectRef, usize), RuntimeError> {
    let object = typed_array_receiver(value)?;
    if typed_array_buffer_detached(&object) {
        return Err(array_buffer::detached_error());
    }
    if typed_array_is_out_of_bounds(&object) {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: TypedArray is out of bounds".to_owned(),
        });
    }
    Ok((object.clone(), typed_array_length(&object)))
}

/// Brand-checks `value` as a writable typed array, rejecting immutable backing
/// buffers before argument coercion can run.
pub(crate) fn validate_typed_array_write(
    value: &Value,
) -> Result<(ObjectRef, usize), RuntimeError> {
    let (object, length) = validate_typed_array(value)?;
    if typed_array_buffer(&object).is_some_and(|buffer| array_buffer::is_immutable(&buffer)) {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: ArrayBuffer is immutable".to_owned(),
        });
    }
    Ok((object, length))
}

/// Builds a fresh typed array of `native`'s kind backed by a new buffer, with
/// the given already-coerced element values, materializing index reads. Used by
/// the methods that return a new typed array (`map`, `filter`, `slice`, …).
pub(crate) fn create_typed_array_of_kind(
    native: NativeFunction,
    values: Vec<Value>,
    env: &crate::context::Context<'_>,
) -> ObjectRef {
    construct::create_with_values(native, values, env)
}

/// Builds a `Uint8Array` backed by an immutable `ArrayBuffer` containing
/// `bytes`. Used by static import-bytes module records.
pub(crate) fn create_immutable_uint8_array(
    bytes: &[u8],
    env: &crate::context::Context<'_>,
) -> ObjectRef {
    let object = construct::create_uint8_from_bytes(bytes, env);
    if let Some(buffer) = typed_array_buffer(&object) {
        array_buffer::mark_immutable(&buffer);
    }
    object
}

/// Implements TypedArraySpeciesCreate for prototype methods that allocate a
/// length-sized result through the receiver's constructor / @@species hook.
/// The single-Number argument form additionally rejects an under-length
/// result, matching TypedArrayCreate.
pub(crate) fn typed_array_species_create(
    exemplar: &ObjectRef,
    length: usize,
    env: &mut crate::context::Context<'_>,
) -> Result<(Value, ObjectRef), RuntimeError> {
    let (result, object) = typed_array_species_create_read(exemplar, length, env)?;
    if typed_array_buffer(&object).is_some_and(|buffer| array_buffer::is_immutable(&buffer)) {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: ArrayBuffer is immutable".to_owned(),
        });
    }
    Ok((result, object))
}

pub(crate) fn typed_array_species_create_read(
    exemplar: &ObjectRef,
    length: usize,
    env: &mut crate::context::Context<'_>,
) -> Result<(Value, ObjectRef), RuntimeError> {
    let (result, object) =
        typed_array_species_create_with_args(exemplar, vec![Value::number(length as f64)], env)?;
    if typed_array_length(&object) < length {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: typed array species result is too short".to_owned(),
        });
    }
    Ok((result, object))
}

/// TypedArraySpeciesCreate with an explicit argument list, used by `subarray`
/// (`buffer`, `byteOffset`, `length`). No under-length check runs: that guard
/// only applies to the single-Number form.
pub(crate) fn typed_array_species_create_with_args(
    exemplar: &ObjectRef,
    args: Vec<Value>,
    env: &mut crate::context::Context<'_>,
) -> Result<(Value, ObjectRef), RuntimeError> {
    let default_constructor =
        crate::context::IntrinsicConstructor::from_native(typed_array_kind(exemplar))
            .and_then(|kind| env.realm().intrinsic_constructor(kind))
            .map(Value::function)
            .unwrap_or(Value::undefined());
    let constructor = typed_array_species_constructor(exemplar, default_constructor, env)?;
    ensure_constructor(&constructor).map_err(|_| RuntimeError {
        thrown: None,
        message: "TypeError: TypedArray species is not a constructor".to_owned(),
    })?;
    let result = construct_function(constructor.clone(), constructor, args, env)?;
    let (object, _actual_length) = validate_typed_array(&result)?;
    Ok((result, object))
}

fn typed_array_species_constructor(
    exemplar: &ObjectRef,
    default_constructor: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let constructor = property_value(Value::object(exemplar.clone()), "constructor", env)?;
    if matches!(constructor.view(), crate::ValueView::Undefined) {
        return Ok(default_constructor);
    }
    if !is_object_like(&constructor) {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: TypedArray constructor property is not an object".to_owned(),
        });
    }
    let species = match symbol::species_symbol(env) {
        Some(symbol) => property_value_key(constructor, &PropertyKey::Symbol(symbol), env)?,
        None => Value::undefined(),
    };
    if matches!(
        species.view(),
        crate::ValueView::Undefined | crate::ValueView::Null
    ) {
        return Ok(default_constructor);
    }
    Ok(species)
}

fn is_object_like(value: &Value) -> bool {
    if matches!(value.view(), crate::ValueView::Object(object) if symbol::is_symbol_primitive(object))
    {
        return false;
    }
    matches!(
        value.view(),
        crate::ValueView::Object(_)
            | crate::ValueView::Function(_)
            | crate::ValueView::Array(_)
            | crate::ValueView::Map(_)
            | crate::ValueView::Set(_)
    ) || matches!(value.view(), crate::ValueView::Proxy(_))
}

// --- Internal-slot helpers ---------------------------------------------------

pub(crate) fn typed_array_kind(object: &ObjectRef) -> NativeFunction {
    object
        .typed_array_slots()
        .map_or(NativeFunction::Uint8Array, |slots| slots.native)
}

#[inline(always)]
pub(crate) fn typed_array_length(object: &ObjectRef) -> usize {
    let Some(slots) = object.typed_array_slots() else {
        return 0;
    };
    if let Some(backing) = slots.fixed_backing() {
        return if backing
            .first()
            .is_some_and(|state| (state.get() & FIXED_BACKING_DETACHED) == 0)
        {
            slots.fixed_length
        } else {
            0
        };
    }
    typed_array_length_slow(slots)
}

#[cold]
#[inline(never)]
fn typed_array_length_slow(slots: &TypedArraySlots) -> usize {
    let shift = slots.kind.shift();
    slots
        .buffer
        .attached_buffer_byte_length()
        .map_or(0, |byte_len| slots.effective_length(byte_len, shift))
}

pub(crate) fn typed_array_is_length_tracking(object: &ObjectRef) -> bool {
    object
        .typed_array_slots()
        .is_some_and(|slots| slots.length_tracking)
}

/// ECMA-262 IsTypedArrayFixedLength. Views over a resizable ordinary
/// ArrayBuffer are never fixed because the buffer can shrink and regrow.
/// A growable SharedArrayBuffer cannot shrink, so only its omitted-length
/// (length-tracking) views remain variable-length.
pub(crate) fn typed_array_is_fixed_length(object: &ObjectRef) -> bool {
    let Some(slots) = object.typed_array_slots() else {
        return true;
    };
    if slots.fixed_backing.is_some() {
        return true;
    }
    let buffer = &slots.buffer;
    !(array_buffer::is_resizable(buffer)
        || (array_buffer::is_resizable_or_growable(buffer) && slots.length_tracking))
}

pub(crate) fn typed_array_is_out_of_bounds(object: &ObjectRef) -> bool {
    let Some(slots) = object.typed_array_slots() else {
        return false;
    };
    if slots.fixed_backing.is_some() {
        return false;
    }
    let Some(buffer_byte_length) = slots.buffer.attached_buffer_byte_length() else {
        return false;
    };
    if slots.length_tracking {
        slots.byte_offset > buffer_byte_length
    } else {
        let shift = slots.kind.shift();
        slots
            .fixed_length
            .checked_mul(1usize << shift)
            .is_none_or(|byte_len| {
                slots
                    .byte_offset
                    .checked_add(byte_len)
                    .is_none_or(|end| end > buffer_byte_length)
            })
    }
}

pub(crate) fn typed_array_byte_offset(object: &ObjectRef) -> usize {
    object
        .typed_array_slots()
        .map_or(0, |slots| slots.byte_offset)
}

pub(crate) fn typed_array_buffer(object: &ObjectRef) -> Option<ObjectRef> {
    object.typed_array_slots().map(|slots| slots.buffer.clone())
}

pub(crate) fn typed_array_buffer_detached(object: &ObjectRef) -> bool {
    let Some(slots) = object.typed_array_slots() else {
        return false;
    };
    if let Some(backing) = slots.fixed_backing() {
        return backing
            .first()
            .is_some_and(|state| (state.get() & FIXED_BACKING_DETACHED) != 0);
    }
    array_buffer::is_detached(&slots.buffer)
}

/// Integer-indexed exotic `[[OwnPropertyKeys]]` string-keyed portion. The
/// indexed keys are derived from the current effective view length so resizable
/// buffers can grow or shrink after the view was created; ordinary non-index
/// string properties keep the object's stored insertion order after those
/// indices.
pub(crate) fn typed_array_own_property_names(object: &ObjectRef) -> Vec<crate::JsString> {
    typed_array_own_property_strings(object, false)
}

/// Enumerable string-keyed portion used by `Object.keys`/entries/values.
pub(crate) fn typed_array_own_property_keys(object: &ObjectRef) -> Vec<crate::JsString> {
    typed_array_own_property_strings(object, true)
}

pub(crate) fn typed_array_own_index_property_descriptor(
    object: &ObjectRef,
    index: usize,
) -> Option<Property> {
    if !is_valid_integer_index(object, index) {
        return None;
    }
    let value = get_view_element(object, index);
    let immutable =
        typed_array_buffer(object).is_some_and(|buffer| array_buffer::is_immutable(&buffer));
    Some(Property::data(value, true, !immutable, !immutable))
}

pub(crate) fn typed_array_own_property_descriptor(
    object: &ObjectRef,
    key: &str,
) -> Option<Property> {
    match indexed_element_value(object, key) {
        IndexedRead::Present(value) => {
            let immutable = typed_array_buffer(object)
                .is_some_and(|buffer| array_buffer::is_immutable(&buffer));
            Some(Property::data(*value, true, !immutable, !immutable))
        }
        IndexedRead::Missing => None,
        IndexedRead::NotIndexed => object.own_property(key),
    }
}

pub(crate) fn typed_array_own_js_property_descriptor(
    object: &ObjectRef,
    key: &crate::JsString,
) -> Option<Property> {
    if let Some(ascii) = key.as_ascii() {
        return typed_array_own_property_descriptor(object, ascii);
    }
    object.own_property_js(key)
}

fn typed_array_own_property_strings(
    object: &ObjectRef,
    enumerable_only: bool,
) -> Vec<crate::JsString> {
    let mut keys: Vec<crate::JsString> = (0..typed_array_length(object))
        .map(|index| crate::JsString::from(index.to_string()))
        .collect();
    let stored = if enumerable_only {
        object.own_property_keys()
    } else {
        object.own_property_names()
    };
    keys.extend(
        stored
            .into_iter()
            .filter(|key| key.as_ascii().and_then(array_index_property_key).is_none()),
    );
    keys
}

fn array_index_property_key(key: &str) -> Option<u32> {
    // Canonical decimal form: ASCII digits, no leading zero. Checking that
    // directly avoids formatting the parsed number back into a `String`.
    let bytes = key.as_bytes();
    if bytes.is_empty()
        || !bytes.iter().all(u8::is_ascii_digit)
        || (bytes[0] == b'0' && bytes.len() > 1)
    {
        return None;
    }
    key.parse::<u32>().ok().filter(|index| *index < u32::MAX)
}

// --- Element coercion & shared helpers ---------------------------------------

pub(crate) use element::coerce_element;

#[inline(always)]
pub(crate) fn clamp_uint8_u8(number: f64) -> u8 {
    if number.is_nan() || number <= 0.0 {
        0
    } else if number >= 255.0 {
        255
    } else {
        number.round_ties_even() as u8
    }
}

pub(super) fn relative_index(
    value: Value,
    length: usize,
    default: i64,
    env: &mut crate::context::Context<'_>,
) -> Result<usize, RuntimeError> {
    let relative = relative_integer(value, default as f64, env)?;
    Ok(relative_index_from_integer(relative, length))
}

pub(super) fn relative_integer(
    value: Value,
    default: f64,
    env: &mut crate::context::Context<'_>,
) -> Result<f64, RuntimeError> {
    Ok(match value.into_owned() {
        crate::ValueOwned::Undefined => default,
        other => {
            let other = other.into_value();
            let number = to_number_with_env(other, env)?;
            if number.is_nan() { 0.0 } else { number.trunc() }
        }
    })
}

pub(super) fn relative_index_from_integer(relative: f64, length: usize) -> usize {
    let resolved = if relative < 0.0 {
        (length as f64 + relative).max(0.0)
    } else {
        relative.min(length as f64)
    };
    resolved as usize
}

pub(super) fn string_argument(value: Option<&Value>, method: &str) -> Result<String, RuntimeError> {
    match value.as_ref().map(|v| v.view()) {
        Some(crate::ValueView::String(source)) => Ok(source.clone().to_string()),
        _ => Err(RuntimeError {
            thrown: None,
            message: format!("TypeError: {method} requires a string"),
        }),
    }
}

pub(super) fn set_from_encoding_result(
    read: usize,
    written: usize,
    env: &crate::context::Context<'_>,
) -> Value {
    let result = ObjectRef::with_prototype(
        HashMap::new(),
        crate::object_prototype(env),
        env.realm().atoms(),
    );
    result.define_property(
        "read".to_owned(),
        Property::enumerable(Value::number(read as f64)),
    );
    result.define_property(
        "written".to_owned(),
        Property::enumerable(Value::number(written as f64)),
    );
    Value::object(result)
}

pub(super) fn syntax_error(message: &str) -> RuntimeError {
    RuntimeError {
        thrown: None,
        message: format!("SyntaxError: {message}"),
    }
}

pub(crate) fn is_big_int_kind(native: NativeFunction) -> bool {
    matches!(
        native,
        NativeFunction::BigInt64Array | NativeFunction::BigUint64Array
    )
}

#[inline(always)]
pub(crate) const fn bytes_per_element_shift(native: NativeFunction) -> u32 {
    match native {
        NativeFunction::Uint8Array
        | NativeFunction::Int8Array
        | NativeFunction::Uint8ClampedArray => 0,
        NativeFunction::Uint16Array | NativeFunction::Int16Array => 1,
        NativeFunction::Uint32Array | NativeFunction::Int32Array | NativeFunction::Float32Array => {
            2
        }
        NativeFunction::Float64Array
        | NativeFunction::BigInt64Array
        | NativeFunction::BigUint64Array => 3,
        _ => unreachable!(),
    }
}

#[inline(always)]
pub(crate) fn bytes_per_element(native: NativeFunction) -> usize {
    1_usize << bytes_per_element_shift(native)
}

pub(crate) fn to_typed_array_length(
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<usize, RuntimeError> {
    let number = to_number_with_env(value, env)?;
    let integer = if number.is_nan() { 0.0 } else { number.trunc() };
    if integer < 0.0 || !integer.is_finite() {
        return Err(RuntimeError {
            thrown: None,
            message: "RangeError: invalid typed array length".to_owned(),
        });
    }
    let length = integer as usize;
    if length > MAX_TYPED_ARRAY_LENGTH {
        return Err(RuntimeError {
            thrown: None,
            message: "RangeError: invalid typed array length".to_owned(),
        });
    }
    Ok(length)
}

pub(crate) fn typed_array_name(native: NativeFunction) -> &'static str {
    match native {
        NativeFunction::Uint8Array => "Uint8Array",
        NativeFunction::Int8Array => "Int8Array",
        NativeFunction::Uint8ClampedArray => "Uint8ClampedArray",
        NativeFunction::Uint16Array => "Uint16Array",
        NativeFunction::Int16Array => "Int16Array",
        NativeFunction::Uint32Array => "Uint32Array",
        NativeFunction::Int32Array => "Int32Array",
        NativeFunction::Float32Array => "Float32Array",
        NativeFunction::Float64Array => "Float64Array",
        NativeFunction::BigInt64Array => "BigInt64Array",
        NativeFunction::BigUint64Array => "BigUint64Array",
        _ => unreachable!("typed array native expected"),
    }
}

#[cfg(test)]
mod base64_tests;
#[cfg(test)]
mod hex_tests;
#[cfg(test)]
mod iteration_tests;
#[cfg(test)]
mod ordering_tests;
#[cfg(test)]
mod tests;
