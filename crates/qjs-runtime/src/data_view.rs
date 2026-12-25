use std::collections::HashMap;

use crate::builtins::install::{BuiltinMethod, install_global_binding};
use crate::typed_array::codec::{self, ElementCodec};
use crate::value::{DataViewSlots, FIXED_BACKING_HEADER_LEN};
use crate::{
    Function, NativeFunction, ObjectRef, Property, RuntimeError, Value, array_buffer, symbol,
    to_number_with_env,
};

const DATA_VIEW_PROTOTYPE_ACCESSORS: &[(&str, &str, NativeFunction)] = &[
    (
        "buffer",
        "get buffer",
        NativeFunction::DataViewPrototypeBuffer,
    ),
    (
        "byteLength",
        "get byteLength",
        NativeFunction::DataViewPrototypeByteLength,
    ),
    (
        "byteOffset",
        "get byteOffset",
        NativeFunction::DataViewPrototypeByteOffset,
    ),
];

const DATA_VIEW_PROTOTYPE_METHODS: &[BuiltinMethod] = &[
    BuiltinMethod::new("getInt8", 1, NativeFunction::DataViewPrototypeGetInt8),
    BuiltinMethod::new("getUint8", 1, NativeFunction::DataViewPrototypeGetUint8),
    BuiltinMethod::new("getInt16", 1, NativeFunction::DataViewPrototypeGetInt16),
    BuiltinMethod::new("getUint16", 1, NativeFunction::DataViewPrototypeGetUint16),
    BuiltinMethod::new("getInt32", 1, NativeFunction::DataViewPrototypeGetInt32),
    BuiltinMethod::new("getUint32", 1, NativeFunction::DataViewPrototypeGetUint32),
    BuiltinMethod::new("getFloat16", 1, NativeFunction::DataViewPrototypeGetFloat16),
    BuiltinMethod::new("getFloat32", 1, NativeFunction::DataViewPrototypeGetFloat32),
    BuiltinMethod::new("getFloat64", 1, NativeFunction::DataViewPrototypeGetFloat64),
    BuiltinMethod::new(
        "getBigInt64",
        1,
        NativeFunction::DataViewPrototypeGetBigInt64,
    ),
    BuiltinMethod::new(
        "getBigUint64",
        1,
        NativeFunction::DataViewPrototypeGetBigUint64,
    ),
    BuiltinMethod::new("setInt8", 2, NativeFunction::DataViewPrototypeSetInt8),
    BuiltinMethod::new("setUint8", 2, NativeFunction::DataViewPrototypeSetUint8),
    BuiltinMethod::new("setInt16", 2, NativeFunction::DataViewPrototypeSetInt16),
    BuiltinMethod::new("setUint16", 2, NativeFunction::DataViewPrototypeSetUint16),
    BuiltinMethod::new("setInt32", 2, NativeFunction::DataViewPrototypeSetInt32),
    BuiltinMethod::new("setUint32", 2, NativeFunction::DataViewPrototypeSetUint32),
    BuiltinMethod::new("setFloat16", 2, NativeFunction::DataViewPrototypeSetFloat16),
    BuiltinMethod::new("setFloat32", 2, NativeFunction::DataViewPrototypeSetFloat32),
    BuiltinMethod::new("setFloat64", 2, NativeFunction::DataViewPrototypeSetFloat64),
    BuiltinMethod::new(
        "setBigInt64",
        2,
        NativeFunction::DataViewPrototypeSetBigInt64,
    ),
    BuiltinMethod::new(
        "setBigUint64",
        2,
        NativeFunction::DataViewPrototypeSetBigUint64,
    ),
];

#[cold]
#[inline(never)]
pub(crate) fn install_data_view(
    env: &mut crate::context::Context<'_>,
    global_this: &Value,
    object_prototype: ObjectRef,
) {
    let realm = env.realm();
    let prototype =
        ObjectRef::with_prototype(HashMap::new(), Some(object_prototype), realm.atoms());
    let constructor = Function::new_native_constructor_with_prototype(
        "DataView",
        1,
        NativeFunction::DataView,
        Property::fixed_non_enumerable(Value::object(prototype.clone())),
        realm,
    );

    let mut proto_entries = Vec::with_capacity(
        1 + DATA_VIEW_PROTOTYPE_ACCESSORS.len() + DATA_VIEW_PROTOTYPE_METHODS.len(),
    );
    proto_entries.push((
        "constructor",
        Property::non_enumerable(Value::function(constructor.clone())),
    ));
    for &(name, getter_name, native) in DATA_VIEW_PROTOTYPE_ACCESSORS {
        proto_entries.push((
            name,
            Property::accessor(
                Some(Value::function(Function::new_native_static(
                    Some(getter_name),
                    0,
                    native,
                    false,
                    realm,
                ))),
                None,
                false,
                true,
            ),
        ));
    }
    for method in DATA_VIEW_PROTOTYPE_METHODS {
        proto_entries.push((
            method.name,
            Property::non_enumerable(Value::function(Function::new_native_static(
                Some(method.name),
                usize::from(method.length),
                method.native,
                false,
                realm,
            ))),
        ));
    }
    prototype.define_builtin_properties(proto_entries);

    // %DataView.prototype%[Symbol.toStringTag] is a plain data property
    // { value: "DataView", writable: false, enumerable: false, configurable: true }.
    symbol::define_well_known_to_string_tag(env, &prototype, "DataView");

    env.realm().initialize_constructor_prototype(
        crate::context::ConstructorIntrinsic::DataView,
        prototype,
    );
    install_global_binding(env, global_this, "DataView", Value::function(constructor));
}

/// `new DataView(buffer [, byteOffset [, byteLength]])` (ES2023 25.3.2.1).
pub(crate) fn native_data_view(
    function: &Function,
    this_value: Value,
    argument_values: &[Value],
    is_construct: bool,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    if !is_construct {
        return Err(type_error("Constructor DataView requires 'new'"));
    }

    // Step 2: buffer must be an ArrayBuffer or SharedArrayBuffer (brand check).
    let buffer = match argument_values.first().as_ref().map(|v| v.view()) {
        Some(crate::ValueView::Object(object))
            if array_buffer::is_array_buffer_or_shared_array_buffer_object(object) =>
        {
            object.clone()
        }
        _ => return Err(type_error("DataView buffer must be an ArrayBuffer")),
    };

    // Step 4: offset = ToIndex(byteOffset).
    let offset = to_index(
        argument_values
            .get(1)
            .cloned()
            .unwrap_or(Value::undefined()),
        env,
    )?;

    // Step 6: re-check detach after the (user-observable) ToIndex coercion.
    if data_block_detached(&buffer) {
        return Err(array_buffer::detached_error());
    }

    // Step 7: bufferByteLength = ArrayBufferByteLength.
    let buffer_byte_length = array_buffer::buffer_byte_length(&buffer);

    // Step 8: a present offset beyond the buffer is a RangeError.
    if offset > buffer_byte_length {
        return Err(range_error(
            "byteOffset is outside the bounds of the buffer",
        ));
    }

    // Steps 9-12: resolve the view byte length before prototype access.
    let length_arg = argument_values
        .get(2)
        .cloned()
        .unwrap_or(Value::undefined());
    let byte_length_tracking = matches!(length_arg.view(), crate::ValueView::Undefined)
        && array_buffer::is_resizable_or_growable(&buffer);
    let fixed_byte_length = if matches!(length_arg.view(), crate::ValueView::Undefined) {
        None
    } else {
        let length = to_index(length_arg, env)?;
        // ToIndex of byteLength can run user code; re-check detach (step 13).
        if data_block_detached(&buffer) {
            return Err(array_buffer::detached_error());
        }
        if offset
            .checked_add(length)
            .is_none_or(|end| end > array_buffer::buffer_byte_length(&buffer))
        {
            return Err(range_error("byteOffset + byteLength exceeds the buffer"));
        }
        Some(length)
    };

    // OrdinaryCreateFromConstructor reads `new.target.prototype`, which can run
    // user code that detaches or resizes the buffer. `DataView` therefore
    // allocates its receiver here instead of using the VM's early allocation.
    let object = match this_value.into_owned() {
        crate::ValueOwned::Object(object) => object,
        _ => ObjectRef::with_prototype_slot(
            HashMap::new(),
            crate::native_construct_prototype_slot(function, env)?,
            env.realm().atoms(),
        ),
    };

    // Steps 15-16: validate the buffer again after prototype access.
    if data_block_detached(&buffer) {
        return Err(array_buffer::detached_error());
    }
    let buffer_byte_length = array_buffer::buffer_byte_length(&buffer);
    if offset > buffer_byte_length {
        return Err(range_error(
            "byteOffset is outside the bounds of the buffer",
        ));
    }
    let view_byte_length = match fixed_byte_length {
        Some(length) => {
            if offset
                .checked_add(length)
                .is_none_or(|end| end > buffer_byte_length)
            {
                return Err(range_error("byteOffset + byteLength exceeds the buffer"));
            }
            length
        }
        None => buffer_byte_length - offset,
    };

    object.set_data_view_slots(DataViewSlots {
        buffer,
        byte_length: view_byte_length,
        byte_length_tracking,
        byte_offset: offset,
    });

    Ok(Value::object(object))
}

// --- prototype accessors -----------------------------------------------------

/// `get DataView.prototype.buffer`.
pub(crate) fn native_data_view_prototype_buffer(this_value: Value) -> Result<Value, RuntimeError> {
    let slots = data_view_slots(&this_value)?;
    Ok(Value::object(slots.buffer))
}

/// `get DataView.prototype.byteLength`.
pub(crate) fn native_data_view_prototype_byte_length(
    this_value: Value,
) -> Result<Value, RuntimeError> {
    let (object, buffer) = validate_data_view_receiver(&this_value)?;
    Ok(Value::number(data_view_byte_length(&object, &buffer) as f64))
}

/// `get DataView.prototype.byteOffset`.
pub(crate) fn native_data_view_prototype_byte_offset(
    this_value: Value,
) -> Result<Value, RuntimeError> {
    let (object, _buffer) = validate_data_view_receiver(&this_value)?;
    Ok(Value::number(data_view_byte_offset(&object) as f64))
}

// --- get/set dispatch --------------------------------------------------------

pub(crate) fn native_data_view_prototype_get(
    native: NativeFunction,
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    get_view_value(
        this_value,
        argument_values
            .first()
            .cloned()
            .unwrap_or(Value::undefined()),
        argument_values
            .get(1)
            .cloned()
            .unwrap_or(Value::undefined()),
        ElementCodec::from_data_view_native(native),
        env,
    )
}

pub(crate) fn native_data_view_prototype_set(
    native: NativeFunction,
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    set_view_value(
        this_value,
        argument_values
            .first()
            .cloned()
            .unwrap_or(Value::undefined()),
        argument_values
            .get(1)
            .cloned()
            .unwrap_or(Value::undefined()),
        argument_values
            .get(2)
            .cloned()
            .unwrap_or(Value::undefined()),
        ElementCodec::from_data_view_native(native),
        env,
    )
}

/// GetViewValue (ES2023 25.3.1.1).
fn get_view_value(
    this_value: Value,
    request_index: Value,
    is_little_endian: Value,
    element: ElementCodec,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    // Step 1-2: RequireInternalSlot.
    let object = data_view_receiver(&this_value)?;
    // Step 3: getIndex = ToIndex(requestIndex).
    let get_index = to_index(request_index, env)?;
    // Step 4: isLittleEndian = ToBoolean.
    let little_endian = crate::is_truthy(&is_little_endian);
    // Step 5-6: detached / out-of-bounds buffer.
    let buffer = validate_attached_in_bounds(&object)?;
    let element_size = element.size();
    let buffer_index = checked_buffer_index(&object, &buffer, get_index, element_size)?;
    let raw = if let Some(backing) = buffer.fixed_ordinary_buffer_backing() {
        codec::read_raw_cells(
            &backing,
            FIXED_BACKING_HEADER_LEN + buffer_index,
            element_size,
        )
    } else {
        buffer
            .with_attached_buffer_bytes(|bytes| {
                codec::read_raw_slice(bytes, buffer_index, element_size)
            })
            .flatten()
    };
    let Some(raw) = raw else {
        return Err(range_error("offset is outside the bounds of the DataView"));
    };
    Ok(codec::decode_endian(element, raw, little_endian))
}

/// SetViewValue (ES2023 25.3.1.2).
fn set_view_value(
    this_value: Value,
    request_index: Value,
    value: Value,
    is_little_endian: Value,
    element: ElementCodec,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    // Step 1-2: RequireInternalSlot.
    let object = data_view_receiver(&this_value)?;
    let Some(buffer) = data_view_buffer(&object) else {
        return Err(array_buffer::detached_error());
    };
    if array_buffer::is_immutable(&buffer) {
        return Err(type_error("DataView buffer is immutable"));
    }
    // Step 4: getIndex = ToIndex(requestIndex).
    let get_index = to_index(request_index, env)?;
    // Step 5-6: coerce the value BEFORE the detach / bounds checks (per spec the
    // numeric conversion observably runs first).
    let encoded_le = if element.is_big_int() {
        let big = crate::bigint::to_bigint(value, env)?;
        codec::encode_bigint_le(&big)
    } else {
        let number = to_number_with_env(value, env)?;
        codec::encode_number_le(element, number)
    };
    // Step 7: isLittleEndian = ToBoolean.
    let little_endian = crate::is_truthy(&is_little_endian);
    // Step 8-9: detached / out-of-bounds buffer.
    let buffer = validate_attached_in_bounds(&object)?;
    let element_size = element.size();
    let buffer_index = checked_buffer_index(&object, &buffer, get_index, element_size)?;
    let mut ordered = encoded_le;
    codec::apply_endianness(&mut ordered, element_size, little_endian);
    if let Some(backing) = buffer.fixed_ordinary_buffer_backing() {
        let off = FIXED_BACKING_HEADER_LEN + buffer_index;
        if off
            .checked_add(element_size)
            .is_none_or(|end| end > backing.len())
        {
            return Err(range_error("offset is outside the bounds of the DataView"));
        }
        codec::write_raw_cells(&backing, off, &ordered, element_size);
    } else {
        let mut bytes = array_buffer::buffer_bytes(&buffer);
        if buffer_index
            .checked_add(element_size)
            .is_none_or(|end| end > bytes.len())
        {
            return Err(range_error("offset is outside the bounds of the DataView"));
        }
        codec::write_raw_slice(&mut bytes, buffer_index, &ordered, element_size);
        array_buffer::set_buffer_bytes(&buffer, bytes);
    }
    Ok(Value::undefined())
}

// --- internal-slot helpers ---------------------------------------------------

fn validate_data_view_receiver(value: &Value) -> Result<(ObjectRef, ObjectRef), RuntimeError> {
    let object = data_view_receiver(value)?;
    let buffer = validate_attached_in_bounds(&object)?;
    Ok((object, buffer))
}

fn validate_attached_in_bounds(object: &ObjectRef) -> Result<ObjectRef, RuntimeError> {
    if data_view_buffer_detached(object) {
        return Err(array_buffer::detached_error());
    }
    let Some(buffer) = data_view_buffer(object) else {
        return Err(array_buffer::detached_error());
    };
    if data_view_out_of_bounds(object, &buffer) {
        return Err(type_error("DataView is out of bounds"));
    }
    Ok(buffer)
}

fn checked_buffer_index(
    object: &ObjectRef,
    buffer: &ObjectRef,
    get_index: usize,
    element_size: usize,
) -> Result<usize, RuntimeError> {
    let view_offset = data_view_byte_offset(object);
    let view_size = data_view_byte_length(object, buffer);
    if get_index
        .checked_add(element_size)
        .is_none_or(|end| end > view_size)
    {
        return Err(range_error("offset is outside the bounds of the DataView"));
    }
    Ok(get_index + view_offset)
}

/// Whether `object` carries the `DataView` brand.
pub(crate) fn is_data_view_object(object: &ObjectRef) -> bool {
    object.is_data_view_object()
}

fn data_view_slots(value: &Value) -> Result<DataViewSlots, RuntimeError> {
    match value.view() {
        crate::ValueView::Object(object) => object
            .data_view_slots()
            .ok_or_else(|| type_error("DataView method called on incompatible receiver")),
        _ => Err(type_error(
            "DataView method called on incompatible receiver",
        )),
    }
}

fn data_view_receiver(value: &Value) -> Result<ObjectRef, RuntimeError> {
    match value.view() {
        crate::ValueView::Object(object) if is_data_view_object(object) => Ok(object.clone()),
        _ => Err(type_error(
            "DataView method called on incompatible receiver",
        )),
    }
}

fn data_view_buffer(object: &ObjectRef) -> Option<ObjectRef> {
    object.data_view_slots().map(|slots| slots.buffer)
}

fn data_view_buffer_detached(object: &ObjectRef) -> bool {
    data_view_buffer(object).is_some_and(|buffer| data_block_detached(&buffer))
}

fn data_block_detached(buffer: &ObjectRef) -> bool {
    array_buffer::is_array_buffer_object(buffer) && array_buffer::is_detached(buffer)
}

fn data_view_out_of_bounds(object: &ObjectRef, buffer: &ObjectRef) -> bool {
    let Some(slots) = object.data_view_slots() else {
        return true;
    };
    if slots.byte_length_tracking {
        return slots.byte_offset > array_buffer::buffer_byte_length(buffer);
    }
    slots
        .byte_offset
        .checked_add(slots.byte_length)
        .is_none_or(|end| end > array_buffer::buffer_byte_length(buffer))
}

fn data_view_byte_length(object: &ObjectRef, buffer: &ObjectRef) -> usize {
    let Some(slots) = object.data_view_slots() else {
        return 0;
    };
    if slots.byte_length_tracking {
        return array_buffer::buffer_byte_length(buffer).saturating_sub(slots.byte_offset);
    }
    slots.byte_length
}

fn data_view_byte_offset(object: &ObjectRef) -> usize {
    object
        .data_view_slots()
        .map_or(0, |slots| slots.byte_offset)
}

// --- ToIndex / errors --------------------------------------------------------

/// ToIndex: a non-negative integer in `[0, 2^53 - 1]`, RangeError otherwise.
fn to_index(value: Value, env: &mut crate::context::Context<'_>) -> Result<usize, RuntimeError> {
    let number = to_number_with_env(value, env)?;
    let integer = if number.is_nan() { 0.0 } else { number.trunc() };
    if integer < 0.0 || !integer.is_finite() || integer > 9_007_199_254_740_991.0 {
        return Err(range_error("invalid index"));
    }
    Ok(integer as usize)
}

fn type_error(message: &str) -> RuntimeError {
    RuntimeError {
        thrown: None,
        message: format!("TypeError: {message}"),
    }
}

fn range_error(message: &str) -> RuntimeError {
    RuntimeError {
        thrown: None,
        message: format!("RangeError: {message}"),
    }
}

#[cfg(test)]
mod tests;
