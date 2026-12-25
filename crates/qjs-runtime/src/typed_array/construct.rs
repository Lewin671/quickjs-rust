use std::collections::HashMap;

use crate::{
    Function, NativeFunction, ObjectRef, RuntimeError, Value, array, array_buffer, symbol,
    to_number_with_env,
};

use super::element::{set_view_elements, write_uint8_view_bytes};
use super::{
    MAX_TYPED_ARRAY_LENGTH, TypedArraySlots, bytes_per_element, coerce_element, is_big_int_kind,
    is_typed_array_object, to_typed_array_length, typed_array_kind, typed_array_name,
};

pub(crate) fn native_typed_array(
    function: &Function,
    native: NativeFunction,
    this_value: Value,
    argument_values: &[Value],
    is_construct: bool,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    // %TypedArray% itself is abstract: never callable or constructable.
    if matches!(native, NativeFunction::TypedArray) {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: %TypedArray% is not directly constructable".to_owned(),
        });
    }

    if !is_construct {
        return Err(RuntimeError {
            thrown: None,
            message: format!(
                "TypeError: Constructor {} requires 'new'",
                typed_array_name(native)
            ),
        });
    }

    match argument_values
        .first()
        .cloned()
        .map(crate::Value::into_owned)
    {
        None | Some(crate::ValueOwned::Undefined) => {
            let object = typed_array_allocation_object(function, this_value, env)?;
            initialize_from_length(&object, native, 0, env)?;
            Ok(Value::object(object))
        }
        Some(crate::ValueOwned::Object(source)) if symbol::is_symbol_primitive(&source) => {
            let length = to_typed_array_length(Value::object(source), env)?;
            let object = typed_array_allocation_object(function, this_value, env)?;
            initialize_from_length(&object, native, length, env)?;
            Ok(Value::object(object))
        }
        Some(crate::ValueOwned::Object(source)) if is_typed_array_object(&source) => {
            let object = typed_array_allocation_object(function, this_value, env)?;
            initialize_from_typed_array(&object, native, &source, env)?;
            Ok(Value::object(object))
        }
        Some(crate::ValueOwned::Object(source))
            if array_buffer::is_array_buffer_or_shared_array_buffer_object(&source) =>
        {
            let object = typed_array_allocation_object(function, this_value, env)?;
            initialize_from_buffer(&object, native, source, argument_values, env)?;
            Ok(Value::object(object))
        }
        Some(
            source @ (crate::ValueOwned::Object(_)
            | crate::ValueOwned::Array(_)
            | crate::ValueOwned::Function(_)
            | crate::ValueOwned::Map(_)
            | crate::ValueOwned::Set(_)
            | crate::ValueOwned::Proxy(_)),
        ) => {
            let source = source.into_value();
            let object = typed_array_allocation_object(function, this_value, env)?;
            initialize_from_object(&object, native, source, env)?;
            Ok(Value::object(object))
        }
        Some(other) => {
            let other = other.into_value();
            let length = to_typed_array_length(other, env)?;
            let object = typed_array_allocation_object(function, this_value, env)?;
            initialize_from_length(&object, native, length, env)?;
            Ok(Value::object(object))
        }
    }
}

fn typed_array_allocation_object(
    function: &Function,
    this_value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<ObjectRef, RuntimeError> {
    match this_value.into_owned() {
        crate::ValueOwned::Object(object) => Ok(object),
        _ => Ok(ObjectRef::with_prototype_slot(
            HashMap::new(),
            crate::native_construct_prototype_slot(function, env)?,
            env.realm().atoms(),
        )),
    }
}

/// `new TA(length)` and `new TA()`: a fresh zero-filled buffer.
fn initialize_from_length(
    object: &ObjectRef,
    native: NativeFunction,
    length: usize,
    env: &crate::context::Context<'_>,
) -> Result<(), RuntimeError> {
    let element = bytes_per_element(native);
    let byte_length = length
        .checked_mul(element)
        .ok_or_else(invalid_length_error)?;
    let buffer = array_buffer_for(byte_length, env);
    // `array_buffer_for` zero-fills `byte_length` bytes, which is already the
    // exact little-endian bit representation of `0` / `+0.0` / `0n` for every
    // TypedArray element kind.
    install_view_slots(object, native, buffer, 0, length, false);
    Ok(())
}

/// `new TA(typedArray)`: element-by-element conversion into a new buffer.
fn initialize_from_typed_array(
    object: &ObjectRef,
    native: NativeFunction,
    source: &ObjectRef,
    env: &mut crate::context::Context<'_>,
) -> Result<(), RuntimeError> {
    let (_, length) = super::validate_typed_array(&Value::object(source.clone()))?;
    let source_kind = typed_array_kind(source);
    // Cross-kind BigInt/Number conversion is forbidden by ToBigInt/ToNumber.
    if is_big_int_kind(native) != is_big_int_kind(source_kind) {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: cannot mix BigInt and Number typed arrays".to_owned(),
        });
    }
    let mut values = Vec::with_capacity(length);
    for index in 0..length {
        let element =
            crate::property::property_index_value(Value::object(source.clone()), index, env)?;
        values.push(coerce_element(native, element, env)?);
    }
    let buffer = array_buffer_for(length * bytes_per_element(native), env);
    install_view(object, native, buffer, 0, length, false, values);
    Ok(())
}

/// `new TA(buffer [, byteOffset [, length]])`: a view over an existing buffer.
fn initialize_from_buffer(
    object: &ObjectRef,
    native: NativeFunction,
    buffer: ObjectRef,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<(), RuntimeError> {
    let element = bytes_per_element(native);
    let offset = to_index(
        argument_values
            .get(1)
            .cloned()
            .unwrap_or(Value::undefined()),
        env,
    )?;
    if offset % element != 0 {
        return Err(range_error("start offset is not aligned to element size"));
    }

    let length_arg = argument_values
        .get(2)
        .cloned()
        .unwrap_or(Value::undefined());
    let explicit_length = if matches!(length_arg.view(), crate::ValueView::Undefined) {
        None
    } else {
        Some(to_index(length_arg, env)?)
    };

    if array_buffer::is_detached(&buffer) {
        return Err(array_buffer::detached_error());
    }
    let buffer_byte_length = array_buffer::buffer_bytes(&buffer).len();

    let variable_length_buffer = array_buffer::is_resizable_or_growable(&buffer);
    let length_tracking = explicit_length.is_none() && variable_length_buffer;
    let (length, byte_length) = match explicit_length {
        Some(length) => {
            let byte_length = length
                .checked_mul(element)
                .ok_or_else(invalid_length_error)?;
            if offset
                .checked_add(byte_length)
                .ok_or_else(invalid_length_error)?
                > buffer_byte_length
            {
                return Err(range_error("invalid typed array length"));
            }
            (length, byte_length)
        }
        None => {
            if !variable_length_buffer && buffer_byte_length % element != 0 {
                return Err(range_error("buffer length is not aligned to element size"));
            }
            if offset > buffer_byte_length {
                return Err(range_error("start offset is outside the buffer bounds"));
            }
            let byte_length = buffer_byte_length - offset;
            (byte_length / element, byte_length)
        }
    };

    let _ = byte_length;
    install_view_slots(object, native, buffer, offset, length, length_tracking);
    Ok(())
}

/// `new TA(object)`: iterable (via `Symbol.iterator`) or array-like.
fn initialize_from_object(
    object: &ObjectRef,
    native: NativeFunction,
    source: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<(), RuntimeError> {
    let iterator_method = match crate::symbol::iterator_symbol(env) {
        Some(symbol) => {
            crate::property_value_key(source.clone(), &crate::PropertyKey::Symbol(symbol), env)?
        }
        None => Value::undefined(),
    };

    let raw_values = match iterator_method.view() {
        crate::ValueView::Undefined | crate::ValueView::Null => {
            let source = array::array_like_length(source, "TypedArray", env)?;
            if source.length > MAX_TYPED_ARRAY_LENGTH {
                return Err(invalid_length_error());
            }
            array::array_like_values_from_receiver(source.receiver, source.length, env)?
        }
        crate::ValueView::Function(function)
            if function.native_kind() == Some(NativeFunction::ArrayPrototypeValues)
                && array::array_iterator_next_is_native(env) =>
        {
            match (source).view() {
                crate::ValueView::Array(array) => match array.dense_argument_values(env) {
                    Some(values) => values,
                    None => array::iterable_values_with_env(source, "TypedArray", env)?,
                },
                _ => array::iterable_values_with_env(source, "TypedArray", env)?,
            }
        }
        _ if crate::function::is_callable_value(&iterator_method) => {
            array::iterable_values_with_env(source, "TypedArray", env)?
        }
        _ => {
            return Err(RuntimeError {
                thrown: None,
                message: "TypeError: TypedArray @@iterator method is not callable".to_owned(),
            });
        }
    };

    let mut values = Vec::with_capacity(raw_values.len());
    for value in raw_values {
        values.push(coerce_element(native, value, env)?);
    }
    let length = values.len();
    let buffer = array_buffer_for(length * bytes_per_element(native), env);
    install_view(object, native, buffer, 0, length, false, values);
    Ok(())
}

/// Allocates the backing buffer for a freshly created typed array, inheriting
/// `%ArrayBuffer.prototype%`.
fn array_buffer_for(byte_length: usize, env: &crate::context::Context<'_>) -> ObjectRef {
    array_buffer::new_array_buffer(env, byte_length)
}

/// Creates a fresh typed array of `native`'s kind, inheriting that kind's
/// concrete `%TA.prototype%`, backed by a new buffer holding the already-coerced
/// `values`. Index reads are materialized. Used by prototype methods that return
/// a new typed array (`map`, `filter`, `slice`, `toSorted`, `toReversed`, …).
pub(crate) fn create_with_values(
    native: NativeFunction,
    values: Vec<Value>,
    env: &crate::context::Context<'_>,
) -> ObjectRef {
    let prototype = concrete_prototype(native, env);
    let object = ObjectRef::with_prototype(HashMap::new(), prototype, env.realm().atoms());
    let length = values.len();
    let buffer = array_buffer_for(length * bytes_per_element(native), env);
    install_view(&object, native, buffer, 0, length, false, values);
    object
}

/// Creates a fresh `Uint8Array` backed by a new buffer containing raw `bytes`
/// without boxing each byte into a `Value`.
pub(crate) fn create_uint8_from_bytes(
    bytes: &[u8],
    env: &crate::context::Context<'_>,
) -> ObjectRef {
    let prototype = concrete_prototype(NativeFunction::Uint8Array, env);
    let object = ObjectRef::with_prototype(HashMap::new(), prototype, env.realm().atoms());
    let buffer = array_buffer_for(bytes.len(), env);
    install_view_slots(
        &object,
        NativeFunction::Uint8Array,
        buffer,
        0,
        bytes.len(),
        false,
    );
    write_uint8_view_bytes(&object, bytes);
    object
}

/// The `%TA.prototype%` object for `native`, looked up from the realm's
/// intrinsic constructor prototypes.
fn concrete_prototype(
    native: NativeFunction,
    env: &crate::context::Context<'_>,
) -> Option<ObjectRef> {
    let kind = crate::context::ConstructorIntrinsic::from_native(native)?;
    env.realm().constructor_prototype(kind)
}

/// Writes the internal slots and backing bytes. Integer-indexed reads,
/// descriptors, and own-key enumeration are handled by typed-array exotic
/// helpers, so elements are not duplicated into the ordinary property map.
fn install_view(
    object: &ObjectRef,
    native: NativeFunction,
    buffer: ObjectRef,
    byte_offset: usize,
    length: usize,
    length_tracking: bool,
    values: Vec<Value>,
) {
    install_view_slots(object, native, buffer, byte_offset, length, length_tracking);
    set_view_elements(object, 0, &values);
}

/// Writes the internal slots for a typed-array view over an existing backing
/// buffer without touching its bytes.
fn install_view_slots(
    object: &ObjectRef,
    native: NativeFunction,
    buffer: ObjectRef,
    byte_offset: usize,
    length: usize,
    length_tracking: bool,
) {
    let dedicated = object.install_typed_array_slots(TypedArraySlots::new(
        native,
        buffer,
        byte_offset,
        length,
        length_tracking,
    ));
    if !dedicated {
        object.set_to_string_tag(typed_array_name(native));
    }
}

// --- static methods (%TypedArray%.from / %TypedArray%.of) --------------------

/// `%TypedArray%.of(...items)` (ES2024 23.2.2.2): constructs `new this(len)` via
/// the `this` constructor and assigns each item through `[[Set]]`, applying the
/// per-kind conversion. `this` must be a constructor.
pub(crate) fn native_typed_array_of(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let length = argument_values.len();
    let result = typed_array_create(this_value, length, true, env)?;
    for (index, value) in argument_values.iter().enumerate() {
        set_result_element(&result, index, value.clone(), env)?;
    }
    Ok(result)
}

/// `%TypedArray%.from(source [, mapfn [, thisArg]])` (ES2024 23.2.2.1):
/// constructs `new this(len)` and assigns each (optionally mapped) source
/// element through `[[Set]]`. `this` must be a constructor; a present `mapfn`
/// must be callable.
pub(crate) fn native_typed_array_from(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    crate::ensure_constructor(&this_value)?;
    let source = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    let map_fn = argument_values
        .get(1)
        .cloned()
        .unwrap_or(Value::undefined());
    let this_arg = argument_values
        .get(2)
        .cloned()
        .unwrap_or(Value::undefined());

    let mapping = match (map_fn).view() {
        crate::ValueView::Undefined => false,
        _ if crate::function::is_callable_value(&map_fn) => true,
        _ => {
            return Err(RuntimeError {
                thrown: None,
                message: "TypeError: TypedArray.from mapfn is not callable".to_owned(),
            });
        }
    };

    // Iterable sources are collected before construction; array-like sources
    // construct after LengthOfArrayLike and before indexed element reads.
    let iterator_method = match crate::symbol::iterator_symbol(env) {
        Some(symbol) => {
            crate::property_value_key(source.clone(), &crate::PropertyKey::Symbol(symbol), env)?
        }
        None => Value::undefined(),
    };
    if crate::function::is_callable_value(&iterator_method) {
        let raw_values = crate::array::iterable_values_from_method_with_env(
            source,
            iterator_method,
            "TypedArray.from",
            env,
        )?;
        let length = raw_values.len();
        let result = typed_array_create(this_value, length, true, env)?;
        for (index, value) in raw_values.into_iter().enumerate() {
            let value =
                mapped_typed_array_from_value(value, index, mapping, &map_fn, &this_arg, env)?;
            set_result_element(&result, index, value, env)?;
        }
        Ok(result)
    } else {
        let source = crate::array::array_like_length(source, "TypedArray.from", env)?;
        let result = typed_array_create(this_value, source.length, true, env)?;
        for index in 0..source.length {
            let value = crate::property::property_index_value(source.receiver.clone(), index, env)?;
            let value =
                mapped_typed_array_from_value(value, index, mapping, &map_fn, &this_arg, env)?;
            set_result_element(&result, index, value, env)?;
        }
        Ok(result)
    }
}

fn mapped_typed_array_from_value(
    value: Value,
    index: usize,
    mapping: bool,
    map_fn: &Value,
    this_arg: &Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    if mapping {
        crate::call_function(
            map_fn.clone(),
            this_arg.clone(),
            vec![value, Value::number(index as f64)],
            env,
            false,
        )
    } else {
        Ok(value)
    }
}

fn typed_array_create(
    constructor: Value,
    length: usize,
    reject_immutable_buffer: bool,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    crate::ensure_constructor(&constructor)?;
    let result = crate::construct_function(
        constructor.clone(),
        constructor,
        vec![Value::number(length as f64)],
        env,
    )?;
    let (object, actual_length) = super::validate_typed_array(&result)?;
    if reject_immutable_buffer
        && super::typed_array_buffer(&object)
            .is_some_and(|buffer| array_buffer::is_immutable(&buffer))
    {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: ArrayBuffer is immutable".to_owned(),
        });
    }
    if actual_length < length {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: typed array constructor returned too few elements".to_owned(),
        });
    }
    Ok(result)
}

/// Assigns element `index = value` on the freshly constructed `from`/`of`
/// result through the ordinary `[[Set]]` path so a typed-array result applies
/// IntegerIndexedElementSet (and a custom-constructor result observes the set).
fn set_result_element(
    result: &Value,
    index: usize,
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<(), RuntimeError> {
    if !crate::property::set_index_property(result.clone(), index, value, env)? {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: cannot assign typed array element".to_owned(),
        });
    }
    Ok(())
}

// --- helpers -----------------------------------------------------------------

/// ToIndex: a non-negative integer, throwing RangeError otherwise.
fn to_index(value: Value, env: &mut crate::context::Context<'_>) -> Result<usize, RuntimeError> {
    let number = to_number_with_env(value, env)?;
    let integer = if number.is_nan() { 0.0 } else { number.trunc() };
    if integer < 0.0 || !integer.is_finite() {
        return Err(range_error("invalid index"));
    }
    Ok(integer as usize)
}

fn range_error(message: &str) -> RuntimeError {
    RuntimeError {
        thrown: None,
        message: format!("RangeError: {message}"),
    }
}

fn invalid_length_error() -> RuntimeError {
    range_error("invalid typed array length")
}
