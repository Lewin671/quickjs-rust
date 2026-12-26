use std::collections::HashMap;

use crate::builtins::install::{BuiltinMethod, install_global_binding};
use crate::conversion::arg;
use crate::{
    Function, NativeFunction, ObjectRef, Property, RuntimeError, Value, construct_function, symbol,
};

use super::{
    ensure_array_buffer_allocation_length, resizable_max_byte_length, slice_index,
    species_constructor, to_index, to_index_unbounded,
};

const SHARED_ARRAY_BUFFER_ACCESSORS: &[(&str, &str, NativeFunction)] = &[
    (
        "byteLength",
        "get byteLength",
        NativeFunction::SharedArrayBufferPrototypeByteLength,
    ),
    (
        "maxByteLength",
        "get maxByteLength",
        NativeFunction::SharedArrayBufferPrototypeMaxByteLength,
    ),
    (
        "growable",
        "get growable",
        NativeFunction::SharedArrayBufferPrototypeGrowable,
    ),
];

const SHARED_ARRAY_BUFFER_METHODS: &[BuiltinMethod] = &[
    BuiltinMethod::new("grow", 1, NativeFunction::SharedArrayBufferPrototypeGrow),
    BuiltinMethod::new("slice", 2, NativeFunction::SharedArrayBufferPrototypeSlice),
];

#[cold]
#[inline(never)]
pub(crate) fn install_shared_array_buffer(
    env: &mut crate::context::Context<'_>,
    global_this: &Value,
    object_prototype: ObjectRef,
) {
    let realm = env.realm();
    let prototype =
        ObjectRef::with_prototype(HashMap::new(), Some(object_prototype), realm.atoms());
    prototype.set_to_string_tag("SharedArrayBuffer");
    symbol::define_well_known_to_string_tag(env, &prototype, "SharedArrayBuffer");
    let realm = env.realm();
    let function = Function::new_native_constructor_with_prototype(
        "SharedArrayBuffer",
        1,
        NativeFunction::SharedArrayBuffer,
        Property::fixed_non_enumerable(Value::object(prototype.clone())),
        realm,
    );
    let mut entries = Vec::with_capacity(
        1 + SHARED_ARRAY_BUFFER_ACCESSORS.len() + SHARED_ARRAY_BUFFER_METHODS.len(),
    );
    entries.push((
        "constructor",
        Property::non_enumerable(Value::function(function.clone())),
    ));
    for &(name, getter_name, native) in SHARED_ARRAY_BUFFER_ACCESSORS {
        entries.push((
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
    for method in SHARED_ARRAY_BUFFER_METHODS {
        entries.push((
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
    prototype.define_builtin_properties(entries);
    realm.initialize_constructor_prototype(
        crate::context::ConstructorIntrinsic::SharedArrayBuffer,
        prototype,
    );
    symbol::define_species_accessor(env, &function);
    env.realm().initialize_intrinsic_constructor(
        crate::context::IntrinsicConstructor::SharedArrayBuffer,
        function.clone(),
    );
    install_global_binding(
        env,
        global_this,
        "SharedArrayBuffer",
        Value::function(function),
    );
}

pub(crate) fn native_shared_array_buffer(
    function: &Function,
    argument_values: &[Value],
    is_construct: bool,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    if !is_construct {
        return Err(RuntimeError::type_error(
            "Constructor SharedArrayBuffer requires 'new'",
        ));
    }
    let length = to_index_unbounded(arg(argument_values, 0), env)?;
    let max_byte_length = resizable_max_byte_length(argument_values.get(1).cloned(), env)?;
    if max_byte_length.is_some_and(|max| max < length) {
        return Err(RuntimeError::range_error(
            "maxByteLength is smaller than SharedArrayBuffer length",
        ));
    }
    let object = ObjectRef::with_prototype_slot(
        HashMap::new(),
        crate::native_construct_prototype_slot(function, env)?,
        env.realm().atoms(),
    );
    ensure_array_buffer_allocation_length(length)?;
    if let Some(max) = max_byte_length {
        ensure_array_buffer_allocation_length(max)?;
    }
    define_data(&object, vec![0; length]);
    if let Some(max) = max_byte_length {
        define_max_byte_length(&object, max);
    }
    Ok(Value::object(object))
}

pub(crate) fn native_shared_array_buffer_prototype_byte_length(
    this_value: Value,
) -> Result<Value, RuntimeError> {
    let object = object(&this_value)?;
    Ok(Value::number(buffer_bytes(&object).len() as f64))
}

pub(crate) fn native_shared_array_buffer_prototype_max_byte_length(
    this_value: Value,
) -> Result<Value, RuntimeError> {
    let object = object(&this_value)?;
    Ok(Value::number(
        max_byte_length(&object).unwrap_or_else(|| buffer_bytes(&object).len()) as f64,
    ))
}

pub(crate) fn native_shared_array_buffer_prototype_growable(
    this_value: Value,
) -> Result<Value, RuntimeError> {
    let object = object(&this_value)?;
    Ok(Value::boolean(max_byte_length(&object).is_some()))
}

pub(crate) fn native_shared_array_buffer_prototype_grow(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let object = object(&this_value)?;
    let Some(max_byte_length) = max_byte_length(&object) else {
        return Err(RuntimeError::type_error(
            "SharedArrayBuffer is not growable",
        ));
    };
    let new_length = to_index(arg(argument_values, 0), env)?;
    let current_length = buffer_bytes(&object).len();
    if new_length < current_length {
        return Err(RuntimeError::range_error("SharedArrayBuffer cannot shrink"));
    }
    if new_length > max_byte_length {
        return Err(RuntimeError::range_error(
            "SharedArrayBuffer grow length exceeds maxByteLength",
        ));
    }
    let mut bytes = buffer_bytes(&object);
    bytes.resize(new_length, 0);
    set_bytes(&object, bytes);
    Ok(Value::undefined())
}

pub(crate) fn native_shared_array_buffer_prototype_slice(
    this_value: Value,
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let source_object = object(&this_value)?;
    let length = buffer_bytes(&source_object).len();
    let start = slice_index(arg(argument_values, 0), length, 0, env)?;
    let end = slice_index(arg(argument_values, 1), length, length, env)?;
    let new_length = end.saturating_sub(start);
    let default_constructor = env
        .realm()
        .intrinsic_constructor(crate::context::IntrinsicConstructor::SharedArrayBuffer)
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
        return Err(RuntimeError::type_error(
            "SharedArrayBuffer species returned the receiver",
        ));
    }
    let result = object(&result_value)?;
    if buffer_bytes(&result).len() < new_length {
        return Err(RuntimeError::type_error(
            "SharedArrayBuffer species result is too small",
        ));
    }
    let bytes = buffer_bytes(&source_object);
    let slice = bytes
        .get(start..start + new_length)
        .map(<[u8]>::to_vec)
        .unwrap_or_default();
    let mut result_bytes = buffer_bytes(&result);
    result_bytes[..new_length].copy_from_slice(&slice);
    set_bytes(&result, result_bytes);
    Ok(Value::object(result))
}

fn define_data(object: &ObjectRef, bytes: Vec<u8>) {
    // Under the agents harness a SharedArrayBuffer's bytes live in the
    // cross-thread backing so worker agents share one memory region; otherwise
    // they live in the per-object `internal_bytes` slot.
    #[cfg(feature = "agents")]
    object.set_shared_backing(crate::array_buffer::SharedBacking::new(bytes));
    #[cfg(not(feature = "agents"))]
    object.set_internal_bytes(bytes);
    object.install_shared_array_buffer_state(None);
    object.set_to_string_tag("SharedArrayBuffer");
}

fn define_max_byte_length(object: &ObjectRef, max_byte_length: usize) {
    object.set_array_buffer_max_byte_length(max_byte_length);
}

pub(crate) fn set_bytes(object: &ObjectRef, bytes: Vec<u8>) {
    #[cfg(feature = "agents")]
    if let Some(backing) = object.shared_backing() {
        backing.set(bytes);
    } else {
        object.set_internal_bytes(bytes);
    }
    #[cfg(not(feature = "agents"))]
    object.set_internal_bytes(bytes);
}

pub(crate) fn buffer_bytes(object: &ObjectRef) -> Vec<u8> {
    #[cfg(feature = "agents")]
    if let Some(backing) = object.shared_backing() {
        return backing.snapshot();
    }
    object.internal_bytes().unwrap_or_default()
}

/// The cross-thread backing and resizable maximum of a `SharedArrayBuffer`, for
/// `$262.agent.broadcast`. Returns `None` for a non-shared or backing-less
/// object.
#[cfg(feature = "agents")]
pub(crate) fn backing_parts(
    object: &ObjectRef,
) -> Option<(crate::array_buffer::SharedBackingRef, Option<usize>)> {
    let backing = object.shared_backing()?;
    Some((backing, max_byte_length(object)))
}

/// Builds a `SharedArrayBuffer` in `env`'s realm that wraps an existing shared
/// `backing` (received over a broadcast), so a worker agent observes the same
/// memory the main agent shared. `max` makes the buffer growable.
#[cfg(feature = "agents")]
pub(crate) fn from_backing(
    env: &crate::context::Context<'_>,
    backing: crate::array_buffer::SharedBackingRef,
    max: Option<usize>,
) -> ObjectRef {
    let prototype = env
        .realm()
        .constructor_prototype(crate::context::ConstructorIntrinsic::SharedArrayBuffer)
        .map(crate::Prototype::Object);
    let object = ObjectRef::with_prototype_slot(HashMap::new(), prototype, env.realm().atoms());
    object.set_shared_backing(backing);
    object.install_shared_array_buffer_state(max);
    object.set_to_string_tag("SharedArrayBuffer");
    object
}

fn max_byte_length(object: &ObjectRef) -> Option<usize> {
    object.array_buffer_max_byte_length()
}

pub(crate) fn is_object(object: &ObjectRef) -> bool {
    object.is_shared_array_buffer_object()
}

fn object(value: &Value) -> Result<ObjectRef, RuntimeError> {
    match value.view() {
        crate::ValueView::Object(object) if is_object(object) => Ok(object.clone()),
        _ => Err(RuntimeError::type_error(
            "SharedArrayBuffer method called on incompatible receiver",
        )),
    }
}
