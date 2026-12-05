use std::cell::RefMut;
use std::collections::HashMap;

use crate::{
    Function, NativeFunction, ObjectRef, Property, PropertyKey, RuntimeError, Value,
    construct_function, ensure_constructor, property_value, property_value_key, symbol,
    to_number_with_env,
};

#[cfg(feature = "agents")]
mod shared_backing;
#[cfg(feature = "agents")]
pub(crate) use shared::{
    backing_parts as shared_array_buffer_backing_parts,
    from_backing as shared_array_buffer_from_backing,
};
#[cfg(feature = "agents")]
pub(crate) use shared_backing::{SharedBacking, SharedBackingRef, WaitOutcome};

mod shared;
pub(crate) use shared::{
    buffer_bytes as shared_array_buffer_bytes, install_shared_array_buffer,
    is_object as is_shared_array_buffer_object, native_shared_array_buffer,
    native_shared_array_buffer_prototype_byte_length, native_shared_array_buffer_prototype_grow,
    native_shared_array_buffer_prototype_growable,
    native_shared_array_buffer_prototype_max_byte_length,
    native_shared_array_buffer_prototype_slice, set_bytes as set_shared_array_buffer_bytes,
};

const MAX_ARRAY_BUFFER_LENGTH: usize = 1_000_000;
const MAX_SAFE_INTEGER_LENGTH: usize = 9_007_199_254_740_991;

pub(crate) fn install_array_buffer(
    env: &mut crate::context::Context<'_>,
    global_this: &Value,
    object_prototype: ObjectRef,
) {
    let array_buffer_prototype =
        ObjectRef::with_prototype(HashMap::new(), Some(object_prototype), env.realm().atoms());
    array_buffer_prototype.set_to_string_tag("ArrayBuffer");
    symbol::define_well_known_to_string_tag(env, &array_buffer_prototype, "ArrayBuffer");
    let array_buffer_function = Function::new_native(
        Some("ArrayBuffer"),
        1,
        NativeFunction::ArrayBuffer,
        true,
        env.realm(),
    );
    array_buffer_prototype.define_non_enumerable(
        "constructor".to_owned(),
        Value::function(array_buffer_function.clone()),
    );
    array_buffer_prototype.define_property(
        "byteLength".to_owned(),
        Property::accessor(
            Some(Value::function(Function::new_native(
                Some("get byteLength"),
                0,
                NativeFunction::ArrayBufferPrototypeByteLength,
                false,
                env.realm(),
            ))),
            None,
            false,
            true,
        ),
    );
    for (name, native) in [
        (
            "maxByteLength",
            NativeFunction::ArrayBufferPrototypeMaxByteLength,
        ),
        ("resizable", NativeFunction::ArrayBufferPrototypeResizable),
        ("detached", NativeFunction::ArrayBufferPrototypeDetached),
        ("immutable", NativeFunction::ArrayBufferPrototypeImmutable),
    ] {
        array_buffer_prototype.define_property(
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
    array_buffer_prototype.define_non_enumerable(
        "resize".to_owned(),
        Value::function(Function::new_native(
            Some("resize"),
            1,
            NativeFunction::ArrayBufferPrototypeResize,
            false,
            env.realm(),
        )),
    );
    array_buffer_prototype.define_non_enumerable(
        "slice".to_owned(),
        Value::function(Function::new_native(
            Some("slice"),
            2,
            NativeFunction::ArrayBufferPrototypeSlice,
            false,
            env.realm(),
        )),
    );
    array_buffer_prototype.define_non_enumerable(
        "sliceToImmutable".to_owned(),
        Value::function(Function::new_native(
            Some("sliceToImmutable"),
            2,
            NativeFunction::ArrayBufferPrototypeSliceToImmutable,
            false,
            env.realm(),
        )),
    );
    array_buffer_prototype.define_non_enumerable(
        "transfer".to_owned(),
        Value::function(Function::new_native(
            Some("transfer"),
            0,
            NativeFunction::ArrayBufferPrototypeTransfer,
            false,
            env.realm(),
        )),
    );
    array_buffer_prototype.define_non_enumerable(
        "transferToFixedLength".to_owned(),
        Value::function(Function::new_native(
            Some("transferToFixedLength"),
            0,
            NativeFunction::ArrayBufferPrototypeTransferToFixedLength,
            false,
            env.realm(),
        )),
    );
    array_buffer_prototype.define_non_enumerable(
        "transferToImmutable".to_owned(),
        Value::function(Function::new_native(
            Some("transferToImmutable"),
            0,
            NativeFunction::ArrayBufferPrototypeTransferToImmutable,
            false,
            env.realm(),
        )),
    );
    env.realm().initialize_constructor_prototype(
        crate::context::ConstructorIntrinsic::ArrayBuffer,
        array_buffer_prototype.clone(),
    );
    array_buffer_function.define_property(
        "prototype".to_owned(),
        Property::fixed_non_enumerable(Value::object(array_buffer_prototype)),
    );
    array_buffer_function.define_property(
        "isView".to_owned(),
        Property::non_enumerable(Value::function(Function::new_native(
            Some("isView"),
            1,
            NativeFunction::ArrayBufferIsView,
            false,
            env.realm(),
        ))),
    );
    symbol::define_species_accessor(env, &array_buffer_function);

    env.realm().initialize_intrinsic_constructor(
        crate::context::IntrinsicConstructor::ArrayBuffer,
        array_buffer_function.clone(),
    );
    let array_buffer_value = Value::function(array_buffer_function);
    env.insert_realm("ArrayBuffer".to_owned(), array_buffer_value.clone());
    if let crate::ValueView::Object(global_object) = global_this.view() {
        global_object.define_non_enumerable("ArrayBuffer".to_owned(), array_buffer_value);
    }
}

pub(crate) fn native_array_buffer(
    function: &Function,
    this_value: Value,
    argument_values: &[Value],
    is_construct: bool,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    if !is_construct {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: Constructor ArrayBuffer requires 'new'".to_owned(),
        });
    }
    let length = to_index_unbounded(
        argument_values
            .first()
            .cloned()
            .unwrap_or(Value::undefined()),
        env,
    )?;
    let max_byte_length = resizable_max_byte_length(argument_values.get(1).cloned(), env)?;
    if max_byte_length.is_some_and(|max| max < length) {
        return Err(RuntimeError {
            thrown: None,
            message: "RangeError: maxByteLength is smaller than ArrayBuffer length".to_owned(),
        });
    }
    let object = match this_value.into_owned() {
        crate::ValueOwned::Object(object) => object,
        _ => ObjectRef::with_prototype_slot(
            HashMap::new(),
            crate::native_construct_prototype_slot(function, env)?,
            env.realm().atoms(),
        ),
    };
    ensure_array_buffer_allocation_length(length)?;
    if let Some(max) = max_byte_length {
        ensure_array_buffer_allocation_length(max)?;
    }
    define_array_buffer_data(&object, vec![0; length]);
    if let Some(max) = max_byte_length {
        define_array_buffer_max_byte_length(&object, max);
    }
    Ok(Value::object(object))
}

pub(crate) fn native_array_buffer_is_view(
    argument_values: &[Value],
) -> Result<Value, RuntimeError> {
    let is_view = matches!(
        argument_values.first().as_ref().map(|v| v.view()),
        Some(crate::ValueView::Object(object))
            if crate::typed_array::is_typed_array_object(object)
                || crate::data_view::is_data_view_object(object)
    );
    Ok(Value::boolean(is_view))
}

pub(crate) fn native_array_buffer_prototype_byte_length(
    this_value: Value,
) -> Result<Value, RuntimeError> {
    let object = array_buffer_object(&this_value)?;
    // A detached buffer reports a byte length of 0 rather than throwing.
    if is_detached(&object) {
        return Ok(Value::number(0.0));
    }
    Ok(Value::number(array_buffer_bytes(&object).len() as f64))
}

pub(crate) fn native_array_buffer_prototype_max_byte_length(
    this_value: Value,
) -> Result<Value, RuntimeError> {
    let object = array_buffer_object(&this_value)?;
    if is_detached(&object) {
        return Ok(Value::number(0.0));
    }
    Ok(Value::number(
        array_buffer_max_byte_length(&object).unwrap_or_else(|| array_buffer_bytes(&object).len())
            as f64,
    ))
}

pub(crate) fn native_array_buffer_prototype_resizable(
    this_value: Value,
) -> Result<Value, RuntimeError> {
    let object = array_buffer_object(&this_value)?;
    Ok(Value::boolean(is_resizable(&object)))
}

pub(crate) fn native_array_buffer_prototype_detached(
    this_value: Value,
) -> Result<Value, RuntimeError> {
    let object = array_buffer_object(&this_value)?;
    Ok(Value::boolean(is_detached(&object)))
}

pub(crate) fn native_array_buffer_prototype_immutable(
    this_value: Value,
) -> Result<Value, RuntimeError> {
    let object = array_buffer_object(&this_value)?;
    Ok(Value::boolean(is_immutable(&object)))
}

pub(crate) fn native_array_buffer_prototype_resize(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let object = array_buffer_object(&this_value)?;
    if is_immutable(&object) {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: ArrayBuffer is immutable".to_owned(),
        });
    }
    let Some(max_byte_length) = array_buffer_max_byte_length(&object) else {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: ArrayBuffer is not resizable".to_owned(),
        });
    };
    let new_length = to_index(
        argument_values
            .first()
            .cloned()
            .unwrap_or(Value::undefined()),
        env,
    )?;
    if is_detached(&object) {
        return Err(detached_error());
    }
    if new_length > max_byte_length {
        return Err(RuntimeError {
            thrown: None,
            message: "RangeError: ArrayBuffer resize length exceeds maxByteLength".to_owned(),
        });
    }
    let mut bytes = array_buffer_bytes(&object);
    bytes.resize(new_length, 0);
    set_array_buffer_bytes(&object, bytes);
    Ok(Value::undefined())
}

pub(crate) fn native_array_buffer_prototype_slice(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let object = array_buffer_object(&this_value)?;
    if is_detached(&object) {
        return Err(detached_error());
    }
    let length = array_buffer_bytes(&object).len();
    let start = slice_index(
        argument_values
            .first()
            .cloned()
            .unwrap_or(Value::undefined()),
        length,
        0,
        env,
    )?;
    let end = slice_index(
        argument_values
            .get(1)
            .cloned()
            .unwrap_or(Value::undefined()),
        length,
        length,
        env,
    )?;
    let new_length = end.saturating_sub(start);
    let default_constructor = env
        .realm()
        .intrinsic_constructor(crate::context::IntrinsicConstructor::ArrayBuffer)
        .map(Value::function)
        .unwrap_or(Value::undefined());
    let constructor = species_constructor(this_value.clone(), default_constructor, env)?;
    let result_value = construct_function(
        constructor.clone(),
        constructor,
        vec![Value::number(new_length as f64)],
        env,
    )?;
    if result_value.same_value(&this_value) {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: ArrayBuffer species returned the receiver".to_owned(),
        });
    }
    let result = array_buffer_object(&result_value)?;
    if array_buffer_bytes(&result).len() < new_length {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: ArrayBuffer species result is too small".to_owned(),
        });
    }
    if is_immutable(&result) {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: ArrayBuffer species result is immutable".to_owned(),
        });
    }
    // Re-read the source after the user-observable index coercion above, which
    // could have detached it.
    if is_detached(&object) {
        return Err(detached_error());
    }
    let bytes = array_buffer_bytes(&object);
    let slice = bytes
        .get(start..start + new_length)
        .map(<[u8]>::to_vec)
        .unwrap_or_default();
    let mut result_bytes = array_buffer_bytes(&result);
    result_bytes[..new_length].copy_from_slice(&slice);
    set_array_buffer_bytes(&result, result_bytes);
    Ok(Value::object(result))
}

pub(crate) fn native_array_buffer_prototype_slice_to_immutable(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let object = array_buffer_object(&this_value)?;
    if is_detached(&object) {
        return Err(detached_error());
    }
    let length = array_buffer_bytes(&object).len();
    let start = slice_index(
        argument_values
            .first()
            .cloned()
            .unwrap_or(Value::undefined()),
        length,
        0,
        env,
    )?;
    let end = slice_index(
        argument_values
            .get(1)
            .cloned()
            .unwrap_or(Value::undefined()),
        length,
        length,
        env,
    )?;
    let new_length = end.saturating_sub(start);
    if is_detached(&object) {
        return Err(detached_error());
    }
    let source = array_buffer_bytes(&object);
    if source.len() < end {
        return Err(RuntimeError {
            thrown: None,
            message: "RangeError: ArrayBuffer slice bounds exceed current length".to_owned(),
        });
    }
    let slice = source
        .get(start..start + new_length)
        .map(<[u8]>::to_vec)
        .unwrap_or_default();

    let prototype = env
        .realm()
        .constructor_prototype(crate::context::ConstructorIntrinsic::ArrayBuffer)
        .map(crate::Prototype::Object);
    let result = ObjectRef::with_prototype_slot(HashMap::new(), prototype, env.realm().atoms());
    define_array_buffer_data(&result, slice);
    define_array_buffer_immutable(&result);
    Ok(Value::object(result))
}

pub(crate) fn native_array_buffer_prototype_transfer(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    array_buffer_copy_and_detach(
        this_value,
        argument_values,
        env,
        TransferKind::PreserveResizable,
    )
}

pub(crate) fn native_array_buffer_prototype_transfer_to_fixed_length(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    array_buffer_copy_and_detach(this_value, argument_values, env, TransferKind::FixedLength)
}

pub(crate) fn native_array_buffer_prototype_transfer_to_immutable(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    array_buffer_copy_and_detach(this_value, argument_values, env, TransferKind::Immutable)
}

enum TransferKind {
    PreserveResizable,
    FixedLength,
    Immutable,
}

fn array_buffer_copy_and_detach(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
    kind: TransferKind,
) -> Result<Value, RuntimeError> {
    let object = array_buffer_object(&this_value)?;
    let new_length = match argument_values.first().as_ref().map(|v| v.view()) {
        Some(crate::ValueView::Undefined) | None => array_buffer_bytes(&object).len(),
        Some(value) => to_index(value.to_value(), env)?,
    };
    if is_detached(&object) {
        return Err(detached_error());
    }
    if is_immutable(&object) {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: ArrayBuffer is immutable".to_owned(),
        });
    }
    let source = array_buffer_bytes(&object);
    let copy_length = new_length.min(source.len());
    let mut bytes = vec![0; new_length];
    bytes[..copy_length].copy_from_slice(&source[..copy_length]);

    let prototype = env
        .realm()
        .constructor_prototype(crate::context::ConstructorIntrinsic::ArrayBuffer)
        .map(crate::Prototype::Object);
    let result = ObjectRef::with_prototype_slot(HashMap::new(), prototype, env.realm().atoms());
    define_array_buffer_data(&result, bytes);
    match kind {
        TransferKind::PreserveResizable => {
            if let Some(max_byte_length) = array_buffer_max_byte_length(&object) {
                if new_length > max_byte_length {
                    return Err(RuntimeError {
                        thrown: None,
                        message: "RangeError: ArrayBuffer transfer length exceeds maxByteLength"
                            .to_owned(),
                    });
                }
                define_array_buffer_max_byte_length(&result, max_byte_length);
            }
        }
        TransferKind::FixedLength => {}
        TransferKind::Immutable => define_array_buffer_immutable(&result),
    }
    detach(&object)?;
    Ok(Value::object(result))
}

pub(super) fn resizable_max_byte_length(
    options: Option<Value>,
    env: &mut crate::context::Context<'_>,
) -> Result<Option<usize>, RuntimeError> {
    let Some(options) = options else {
        return Ok(None);
    };
    if matches!(options.view(), crate::ValueView::Undefined) {
        return Ok(None);
    }
    if !is_object_value(&options) {
        return Ok(None);
    }
    let max = property_value(options, "maxByteLength", env)?;
    if matches!(max.view(), crate::ValueView::Undefined) {
        return Ok(None);
    }
    Ok(Some(to_index_unbounded(max, env)?))
}

pub(super) fn species_constructor(
    value: Value,
    default: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let constructor = property_value(value, "constructor", env)?;
    if matches!(constructor.view(), crate::ValueView::Undefined) {
        return Ok(default);
    }
    if !is_object_value(&constructor) {
        return Err(array_buffer_species_constructor_error());
    }
    let species = match symbol::species_symbol(env) {
        Some(symbol) => property_value_key(constructor, &PropertyKey::Symbol(symbol), env)?,
        None => return Ok(default),
    };
    if matches!(
        species.view(),
        crate::ValueView::Undefined | crate::ValueView::Null
    ) {
        return Ok(default);
    }
    ensure_constructor(&species).map_err(|_| array_buffer_species_constructor_error())?;
    Ok(species)
}

fn array_buffer_species_constructor_error() -> RuntimeError {
    RuntimeError {
        thrown: None,
        message: "TypeError: ArrayBuffer species constructor must be an object".to_owned(),
    }
}

fn is_object_value(value: &Value) -> bool {
    matches!(
        value.view(),
        crate::ValueView::Object(object) if !symbol::is_symbol_primitive(object)
    ) || matches!(
        value.view(),
        crate::ValueView::Array(_)
            | crate::ValueView::Function(_)
            | crate::ValueView::Map(_)
            | crate::ValueView::Set(_)
            | crate::ValueView::Proxy(_)
    )
}

fn define_array_buffer_data(object: &ObjectRef, bytes: Vec<u8>) {
    object.install_array_buffer_state(None);
    object.set_internal_bytes(bytes);
    object.set_to_string_tag("ArrayBuffer");
}

fn define_array_buffer_max_byte_length(object: &ObjectRef, max_byte_length: usize) {
    object.set_array_buffer_max_byte_length(max_byte_length);
}

fn define_array_buffer_immutable(object: &ObjectRef) {
    object.mark_array_buffer_immutable();
}

pub(crate) fn mark_immutable(object: &ObjectRef) {
    define_array_buffer_immutable(object);
}

/// Whether `object` carries the stable ordinary `ArrayBuffer` internal brand,
/// used for receiver checks and `ArrayBuffer.isView` consumers.
pub(crate) fn is_array_buffer_object(object: &ObjectRef) -> bool {
    object.is_array_buffer_object()
}

/// The `ArrayBuffer` receiver as an object, after a brand check.
pub(crate) fn array_buffer_object(value: &Value) -> Result<ObjectRef, RuntimeError> {
    match value.view() {
        crate::ValueView::Object(object) if is_array_buffer_object(object) => Ok(object.clone()),
        _ => Err(array_buffer_receiver_error()),
    }
}

pub(crate) fn is_array_buffer_or_shared_array_buffer_object(object: &ObjectRef) -> bool {
    is_array_buffer_object(object) || is_shared_array_buffer_object(object)
}

/// Whether `object` is a detached `ArrayBuffer`.
pub(crate) fn is_detached(object: &ObjectRef) -> bool {
    object.is_array_buffer_detached()
}

pub(crate) fn is_resizable(object: &ObjectRef) -> bool {
    object.is_array_buffer_object() && object.array_buffer_max_byte_length().is_some()
}

/// Whether the backing can change length: a resizable ordinary ArrayBuffer or
/// a growable SharedArrayBuffer. Omitted-length TypedArray and DataView
/// constructors use this to select their length-tracking internal state.
pub(crate) fn is_resizable_or_growable(object: &ObjectRef) -> bool {
    (object.is_array_buffer_object() || object.is_shared_array_buffer_object())
        && object.array_buffer_max_byte_length().is_some()
}

pub(crate) fn is_immutable(object: &ObjectRef) -> bool {
    object.is_array_buffer_immutable()
}

pub(crate) fn array_buffer_max_byte_length(object: &ObjectRef) -> Option<usize> {
    object.array_buffer_max_byte_length()
}

/// The backing bytes of a (non-detached) `ArrayBuffer`.
pub(crate) fn array_buffer_bytes(object: &ObjectRef) -> Vec<u8> {
    object.internal_bytes().unwrap_or_default()
}

/// Borrows the backing bytes of a non-detached `ArrayBuffer` for the duration
/// of `f` through `ObjectRef`'s internal byte slot.
pub(crate) fn with_array_buffer_bytes<T>(object: &ObjectRef, f: impl FnOnce(&[u8]) -> T) -> T {
    object.with_internal_bytes(|bytes| f(bytes.unwrap_or_default()))
}

pub(crate) fn buffer_byte_length(object: &ObjectRef) -> usize {
    with_buffer_bytes(object, <[u8]>::len)
}

pub(crate) fn buffer_bytes(object: &ObjectRef) -> Vec<u8> {
    if is_shared_array_buffer_object(object) {
        shared_array_buffer_bytes(object)
    } else {
        array_buffer_bytes(object)
    }
}

pub(crate) fn with_buffer_bytes<T>(object: &ObjectRef, f: impl FnOnce(&[u8]) -> T) -> T {
    if is_shared_array_buffer_object(object) {
        // A SharedArrayBuffer created under the agents harness keeps its bytes in
        // the cross-thread backing; read them under its lock.
        #[cfg(feature = "agents")]
        if let Some(backing) = object.shared_backing() {
            return backing.with_bytes(f);
        }
        object.with_internal_bytes(|bytes| match bytes {
            Some(bytes) => f(bytes),
            None => {
                let bytes = shared_array_buffer_bytes(object);
                f(&bytes)
            }
        })
    } else {
        with_array_buffer_bytes(object, f)
    }
}

/// Replaces the backing bytes of an `ArrayBuffer` (used by typed-array writes).
pub(crate) fn set_array_buffer_bytes(object: &ObjectRef, bytes: Vec<u8>) {
    object.set_internal_bytes(bytes);
}

pub(crate) fn set_buffer_bytes(object: &ObjectRef, bytes: Vec<u8>) {
    if is_shared_array_buffer_object(object) {
        set_shared_array_buffer_bytes(object, bytes);
    } else {
        set_array_buffer_bytes(object, bytes);
    }
}

pub(crate) fn mutate_array_buffer_bytes<T>(
    object: &ObjectRef,
    f: impl FnOnce(&mut Vec<u8>) -> T,
) -> Option<T> {
    // A SharedArrayBuffer under the agents harness mutates its cross-thread
    // backing in place (single-element typed-array and Atomics writes).
    #[cfg(feature = "agents")]
    if let Some(backing) = object.shared_backing() {
        return Some(backing.with_bytes_mut(f));
    }
    object.with_internal_bytes_mut(f)
}

/// Tries to lease the in-place bytes of an attached, fixed, mutable ordinary
/// `ArrayBuffer`. Shared, resizable, and immutable storage deliberately stay on
/// their synchronization/resizing/read-only paths. Returning `None` also covers
/// an active `RefCell` borrow, allowing optimized callers to fall back without
/// panicking or copying.
pub(crate) fn try_borrow_fixed_array_buffer_bytes_mut(
    object: &ObjectRef,
) -> Option<RefMut<'_, Vec<u8>>> {
    if !is_array_buffer_object(object)
        || is_shared_array_buffer_object(object)
        || is_detached(object)
        || is_resizable(object)
        || is_immutable(object)
    {
        return None;
    }
    object.try_borrow_internal_bytes_mut()
}

/// Builds a fresh, zero-initialized `ArrayBuffer` inheriting from
/// `%ArrayBuffer.prototype%`. Used when a TypedArray allocates its own buffer.
pub(crate) fn new_array_buffer(env: &crate::context::Context<'_>, length: usize) -> ObjectRef {
    let prototype = env
        .realm()
        .constructor_prototype(crate::context::ConstructorIntrinsic::ArrayBuffer)
        .map(crate::Prototype::Object);
    let object = ObjectRef::with_prototype_slot(HashMap::new(), prototype, env.realm().atoms());
    define_array_buffer_data(&object, vec![0; length]);
    object
}

/// DetachArrayBuffer: clears the backing data and marks `object` detached.
/// Idempotent; a non-ArrayBuffer argument is ignored. Used by the Test262 host
/// `$262.detachArrayBuffer` hook.
pub(crate) fn detach(object: &ObjectRef) -> Result<(), RuntimeError> {
    if !is_array_buffer_object(object) {
        return Ok(());
    }
    if is_immutable(object) {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: immutable ArrayBuffer cannot be detached".to_owned(),
        });
    }
    object.clear_internal_bytes();
    object.mark_array_buffer_detached();
    Ok(())
}

/// Host hook backing `$262.detachArrayBuffer(buffer)`: detaches `buffer` when
/// it is an `ArrayBuffer`, returning `null` (the spec's DetachArrayBuffer
/// result) in all cases.
pub(crate) fn native_detach_array_buffer(argument_values: &[Value]) -> Result<Value, RuntimeError> {
    if let Some(crate::ValueView::Object(object)) =
        argument_values.first().as_ref().map(|v| v.view())
    {
        if is_array_buffer_object(object) {
            detach(object)?;
        }
    }
    Ok(Value::null())
}

pub(crate) fn detached_error() -> RuntimeError {
    RuntimeError {
        thrown: None,
        message: "TypeError: ArrayBuffer is detached".to_owned(),
    }
}

fn array_buffer_receiver_error() -> RuntimeError {
    RuntimeError {
        thrown: None,
        message: "TypeError: ArrayBuffer method called on incompatible receiver".to_owned(),
    }
}

pub(super) fn to_index(
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<usize, RuntimeError> {
    let index = to_index_unbounded(value, env)?;
    ensure_array_buffer_allocation_length(index)?;
    Ok(index)
}

pub(super) fn to_index_unbounded(
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<usize, RuntimeError> {
    let number = to_number_with_env(value, env)?;
    let integer = if number.is_nan() { 0.0 } else { number.trunc() };
    if integer < 0.0 || !integer.is_finite() || integer > MAX_SAFE_INTEGER_LENGTH as f64 {
        return Err(RuntimeError {
            thrown: None,
            message: "RangeError: invalid ArrayBuffer length".to_owned(),
        });
    }
    Ok(integer as usize)
}

pub(super) fn ensure_array_buffer_allocation_length(length: usize) -> Result<(), RuntimeError> {
    if length > MAX_ARRAY_BUFFER_LENGTH {
        return Err(RuntimeError {
            thrown: None,
            message: "RangeError: invalid ArrayBuffer length".to_owned(),
        });
    }
    Ok(())
}

pub(super) fn slice_index(
    value: Value,
    length: usize,
    default: usize,
    env: &mut crate::context::Context<'_>,
) -> Result<usize, RuntimeError> {
    if matches!(value.view(), crate::ValueView::Undefined) {
        return Ok(default);
    }
    let number = to_number_with_env(value, env)?;
    let integer = if number.is_nan() { 0.0 } else { number.trunc() };
    if integer < 0.0 {
        Ok((length as f64 + integer).max(0.0) as usize)
    } else {
        Ok(integer.min(length as f64) as usize)
    }
}

#[cfg(test)]
mod tests;
