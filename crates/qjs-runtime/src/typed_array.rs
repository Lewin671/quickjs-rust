use std::collections::HashMap;

use crate::{
    Function, NativeFunction, ObjectRef, Property, PropertyKey, Prototype, RuntimeError, Value,
    array_buffer, construct_function, ensure_constructor, property_value, property_value_key,
    symbol, to_number_with_env,
};

mod base64;
mod construct;
mod element;
mod iteration;
mod ordering;

pub(crate) use base64::*;
pub(crate) use construct::{native_typed_array, native_typed_array_from, native_typed_array_of};
pub(crate) use element::{
    IndexedDefine, IndexedDelete, IndexedRead, IndexedWrite, canonical_index_is_valid,
    canonical_numeric_index, define_indexed_element_value, define_indexed_property_descriptor,
    delete_indexed_element, get_view_element, indexed_element_value, integer_indexed_value,
    read_view_elements, set_indexed_element, set_integer_indexed_element, set_view_elements,
    try_set_integer_indexed_primitive_element,
};
#[cfg(feature = "agents")]
pub(crate) use element::{read_element, write_element};
pub(crate) use iteration::*;
pub(crate) use ordering::*;

const MAX_TYPED_ARRAY_LENGTH: usize = 1_000_000;

#[derive(Clone)]
pub(crate) struct TypedArraySlots {
    kind: NativeFunction,
    buffer: ObjectRef,
    byte_offset: usize,
    fixed_length: usize,
    length_tracking: bool,
}

impl TypedArraySlots {
    pub(crate) fn new(
        kind: NativeFunction,
        buffer: ObjectRef,
        byte_offset: usize,
        fixed_length: usize,
        length_tracking: bool,
    ) -> Self {
        Self {
            kind,
            buffer,
            byte_offset,
            fixed_length,
            length_tracking,
        }
    }

    pub(crate) fn buffer_ref(&self) -> &ObjectRef {
        &self.buffer
    }
}

/// Cached geometry for a fixed-length Number TypedArray over an ordinary fixed
/// ArrayBuffer. The byte range is revalidated against the leased backing before
/// optimized execution starts.
#[derive(Clone)]
pub(crate) struct FixedNumberTypedArrayView {
    pub(crate) kind: NativeFunction,
    pub(crate) buffer: ObjectRef,
    pub(crate) byte_offset: usize,
    pub(crate) length: usize,
}

/// Resolves the structural portion of a dense TypedArray lease without
/// borrowing its bytes. Living views (RAB/length-tracking), SharedArrayBuffer,
/// detached buffers, and BigInt kinds remain on the generic path.
pub(crate) fn fixed_number_typed_array_view(
    object: &ObjectRef,
) -> Option<FixedNumberTypedArrayView> {
    let slots = object.typed_array_slots()?;
    if is_big_int_kind(slots.kind)
        || slots.length_tracking
        || !array_buffer::is_array_buffer_object(&slots.buffer)
        || array_buffer::is_shared_array_buffer_object(&slots.buffer)
        || array_buffer::is_detached(&slots.buffer)
        || array_buffer::is_resizable(&slots.buffer)
    {
        return None;
    }
    slots
        .fixed_length
        .checked_mul(bytes_per_element(slots.kind))?
        .checked_add(slots.byte_offset)?;
    Some(FixedNumberTypedArrayView {
        kind: slots.kind,
        buffer: slots.buffer.clone(),
        byte_offset: slots.byte_offset,
        length: slots.fixed_length,
    })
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
        Property::fixed_non_enumerable(Value::Object(typed_array_prototype.clone())),
    );
    typed_array_prototype.define_non_enumerable(
        "constructor".to_owned(),
        Value::Function(typed_array_intrinsic.clone()),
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
    let array_constructor = match env.get("Array") {
        Some(Value::Function(function)) => function,
        _ => return,
    };
    let array_prototype = match property_value(Value::Function(array_constructor), "prototype", env)
    {
        Ok(Value::Object(object)) => object,
        _ => return,
    };
    let array_to_string = match array_prototype.own_property("toString") {
        Some(property) => property.value,
        None => return,
    };

    let typed_array_constructor = match env.get("Uint8Array") {
        Some(Value::Function(function)) => function,
        _ => return,
    };
    let typed_array_intrinsic = match typed_array_constructor.internal_prototype_slot() {
        Some(Some(Prototype::Function(function))) => function,
        _ => return,
    };
    let typed_array_prototype = match typed_array_intrinsic.own_property("prototype") {
        Some(Property {
            value: Value::Object(object),
            ..
        }) => object.clone(),
        _ => return,
    };
    typed_array_prototype.define_non_enumerable("toString".to_owned(), array_to_string);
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
            Property::non_enumerable(Value::Function(Function::new_native(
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
                Some(Value::Function(Function::new_native(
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
                Some(Value::Function(Function::new_native(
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
        Value::Function(Function::new_native(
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
        Property::fixed_non_enumerable(Value::Number(bytes)),
    );
    prototype.define_non_enumerable(
        "constructor".to_owned(),
        Value::Function(constructor.clone()),
    );
    prototype.define_property(
        "BYTES_PER_ELEMENT".to_owned(),
        Property::fixed_non_enumerable(Value::Number(bytes)),
    );
    if let Some(kind) = crate::context::ConstructorIntrinsic::from_native(native) {
        env.realm()
            .initialize_constructor_prototype(kind, prototype.clone());
    }
    constructor.define_property(
        "prototype".to_owned(),
        Property::fixed_non_enumerable(Value::Object(prototype)),
    );

    let value = Value::Function(constructor);
    env.insert_realm(name.to_owned(), value.clone());
    if let Value::Object(global_object) = global_this {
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
        Property::non_enumerable(Value::Function(Function::new_native(
            Some("fromBase64"),
            1,
            NativeFunction::Uint8ArrayFromBase64,
            false,
            constructor.creation_realm(),
        ))),
    );
    constructor.define_property(
        "fromHex".to_owned(),
        Property::non_enumerable(Value::Function(Function::new_native(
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
    Ok(typed_array_buffer(&object).map_or(Value::Undefined, Value::Object))
}

/// `get %TypedArray.prototype%[Symbol.toStringTag]`: the kind name, or
/// `undefined` for a non-branded receiver (the accessor never throws).
pub(crate) fn native_typed_array_prototype_to_string_tag(
    this_value: Value,
) -> Result<Value, RuntimeError> {
    match this_value {
        Value::Object(object) if is_typed_array_object(&object) => Ok(Value::String(
            typed_array_name(typed_array_kind(&object))
                .to_owned()
                .into(),
        )),
        _ => Ok(Value::Undefined),
    }
}

/// `get %TypedArray.prototype%.byteLength`.
pub(crate) fn native_typed_array_prototype_byte_length(
    this_value: Value,
) -> Result<Value, RuntimeError> {
    let object = typed_array_receiver(&this_value)?;
    if typed_array_buffer_detached(&object) {
        return Ok(Value::Number(0.0));
    }
    let length = typed_array_length(&object);
    let element = bytes_per_element(typed_array_kind(&object)) as f64;
    Ok(Value::Number(length as f64 * element))
}

/// `get %TypedArray.prototype%.byteOffset`.
pub(crate) fn native_typed_array_prototype_byte_offset(
    this_value: Value,
) -> Result<Value, RuntimeError> {
    let object = typed_array_receiver(&this_value)?;
    if typed_array_buffer_detached(&object) {
        return Ok(Value::Number(0.0));
    }
    if typed_array_is_out_of_bounds(&object) {
        return Ok(Value::Number(0.0));
    }
    Ok(Value::Number(typed_array_byte_offset(&object) as f64))
}

/// `get %TypedArray.prototype%.length`.
pub(crate) fn native_typed_array_prototype_length(
    this_value: Value,
) -> Result<Value, RuntimeError> {
    let object = typed_array_receiver(&this_value)?;
    if typed_array_buffer_detached(&object) {
        return Ok(Value::Number(0.0));
    }
    Ok(Value::Number(typed_array_length(&object) as f64))
}

pub(crate) fn typed_array_receiver(value: &Value) -> Result<ObjectRef, RuntimeError> {
    match value {
        Value::Object(object) if is_typed_array_object(object) => Ok(object.clone()),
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
    let values = bytes
        .iter()
        .map(|byte| Value::Number(f64::from(*byte)))
        .collect();
    let object = construct::create_with_values(NativeFunction::Uint8Array, values, env);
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
        typed_array_species_create_with_args(exemplar, vec![Value::Number(length as f64)], env)?;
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
    let default_constructor = env
        .get(typed_array_name(typed_array_kind(exemplar)))
        .unwrap_or(Value::Undefined);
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
    let constructor = property_value(Value::Object(exemplar.clone()), "constructor", env)?;
    if matches!(constructor, Value::Undefined) {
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
        None => Value::Undefined,
    };
    if matches!(species, Value::Undefined | Value::Null) {
        return Ok(default_constructor);
    }
    Ok(species)
}

fn is_object_like(value: &Value) -> bool {
    if matches!(value, Value::Object(object) if symbol::is_symbol_primitive(object)) {
        return false;
    }
    matches!(
        value,
        Value::Object(_) | Value::Function(_) | Value::Array(_) | Value::Map(_) | Value::Set(_)
    ) || matches!(value, Value::Proxy(_))
}

// --- Internal-slot helpers ---------------------------------------------------

pub(crate) fn typed_array_kind(object: &ObjectRef) -> NativeFunction {
    object
        .typed_array_slots()
        .map_or(NativeFunction::Uint8Array, |slots| slots.kind)
}

pub(crate) fn typed_array_length(object: &ObjectRef) -> usize {
    let Some(buffer) = typed_array_buffer(object) else {
        return typed_array_fixed_length(object).unwrap_or(0);
    };
    if array_buffer::is_detached(&buffer) {
        return 0;
    }
    typed_array_length_for_buffer_byte_length(object, array_buffer::buffer_byte_length(&buffer))
}

pub(super) fn typed_array_length_for_buffer_byte_length(
    object: &ObjectRef,
    buffer_byte_length: usize,
) -> usize {
    let Some(slots) = object.typed_array_slots() else {
        return 0;
    };
    let fixed_length = slots.fixed_length;
    let offset = typed_array_byte_offset(object);
    let element = bytes_per_element(typed_array_kind(object));
    if typed_array_is_length_tracking(object) {
        if offset > buffer_byte_length {
            return 0;
        }
        return (buffer_byte_length - offset) / element;
    }
    let Some(byte_length) = fixed_length.checked_mul(element) else {
        return 0;
    };
    if offset
        .checked_add(byte_length)
        .is_none_or(|end| end > buffer_byte_length)
    {
        0
    } else {
        fixed_length
    }
}

fn typed_array_fixed_length(object: &ObjectRef) -> Option<usize> {
    object.typed_array_slots().map(|slots| slots.fixed_length)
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
    let Some(buffer) = typed_array_buffer(object) else {
        return true;
    };
    !(array_buffer::is_resizable(&buffer)
        || array_buffer::is_resizable_or_growable(&buffer)
            && typed_array_is_length_tracking(object))
}

pub(crate) fn typed_array_is_out_of_bounds(object: &ObjectRef) -> bool {
    let Some(buffer) = typed_array_buffer(object) else {
        return false;
    };
    if array_buffer::is_detached(&buffer) {
        return false;
    }
    let buffer_byte_length = array_buffer::buffer_byte_length(&buffer);
    if typed_array_is_length_tracking(object) {
        typed_array_byte_offset(object) > buffer_byte_length
    } else {
        let fixed_length = typed_array_fixed_length(object).unwrap_or(0);
        let element = bytes_per_element(typed_array_kind(object));
        let byte_length = fixed_length.checked_mul(element);
        byte_length.is_none_or(|byte_length| {
            typed_array_byte_offset(object)
                .checked_add(byte_length)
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
    typed_array_buffer(object).is_some_and(|buffer| array_buffer::is_detached(&buffer))
}

/// Integer-indexed exotic `[[OwnPropertyKeys]]` string-keyed portion. The
/// indexed keys are derived from the current effective view length so resizable
/// buffers can grow or shrink after the view was created; ordinary non-index
/// string properties keep the object's stored insertion order after those
/// indices.
pub(crate) fn typed_array_own_property_names(object: &ObjectRef) -> Vec<String> {
    typed_array_own_property_strings(object, false)
}

/// Enumerable string-keyed portion used by `Object.keys`/entries/values.
pub(crate) fn typed_array_own_property_keys(object: &ObjectRef) -> Vec<String> {
    typed_array_own_property_strings(object, true)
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

fn typed_array_own_property_strings(object: &ObjectRef, enumerable_only: bool) -> Vec<String> {
    let mut keys: Vec<String> = (0..typed_array_length(object))
        .map(|index| index.to_string())
        .collect();
    let stored = if enumerable_only {
        object.own_property_keys()
    } else {
        object.own_property_names()
    };
    keys.extend(
        stored
            .into_iter()
            .filter(|key| array_index_property_key(key).is_none()),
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

// --- Element coercion --------------------------------------------------------

pub(crate) use element::coerce_element;

pub(crate) fn modulo_integer(number: f64, modulo: f64) -> f64 {
    if !number.is_finite() || number == 0.0 {
        return 0.0;
    }
    let integer = number.trunc();
    ((integer % modulo) + modulo) % modulo
}

pub(crate) fn signed_integer(number: f64, bits: u32) -> f64 {
    let modulo = 2_f64.powi(bits as i32);
    let value = modulo_integer(number, modulo);
    let sign = 2_f64.powi(bits as i32 - 1);
    if value >= sign { value - modulo } else { value }
}

pub(crate) fn clamp_uint8(number: f64) -> f64 {
    if number.is_nan() || number <= 0.0 {
        0.0
    } else if number >= 255.0 {
        255.0
    } else {
        // Round half to even (per Uint8Clamped conversion).
        let floor = number.floor();
        let diff = number - floor;
        if diff < 0.5 {
            floor
        } else if diff > 0.5 {
            floor + 1.0
        } else if (floor as i64) % 2 == 0 {
            floor
        } else {
            floor + 1.0
        }
    }
}

pub(crate) fn is_big_int_kind(native: NativeFunction) -> bool {
    matches!(
        native,
        NativeFunction::BigInt64Array | NativeFunction::BigUint64Array
    )
}

pub(crate) fn bytes_per_element(native: NativeFunction) -> usize {
    match native {
        NativeFunction::Uint8Array
        | NativeFunction::Int8Array
        | NativeFunction::Uint8ClampedArray => 1,
        NativeFunction::Uint16Array | NativeFunction::Int16Array => 2,
        NativeFunction::Uint32Array | NativeFunction::Int32Array | NativeFunction::Float32Array => {
            4
        }
        NativeFunction::Float64Array
        | NativeFunction::BigInt64Array
        | NativeFunction::BigUint64Array => 8,
        _ => unreachable!("typed array native expected"),
    }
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
