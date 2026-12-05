use std::collections::HashMap;

use num_bigint::BigInt;
use num_traits::ToPrimitive;

use crate::{
    Function, NativeFunction, ObjectRef, RuntimeError, Value, symbol, to_number_with_env,
    typed_array,
};

#[derive(Clone, Copy)]
pub(crate) enum AtomicOp {
    Add,
    And,
    Exchange,
    Or,
    Sub,
    Xor,
}

pub(crate) fn install_atomics(
    env: &mut crate::context::Context<'_>,
    global_this: &Value,
    object_prototype: ObjectRef,
) {
    let atomics =
        ObjectRef::with_prototype(HashMap::new(), Some(object_prototype), env.realm().atoms());
    atomics.set_to_string_tag("Atomics");
    symbol::define_well_known_to_string_tag(env, &atomics, "Atomics");
    for (name, length, native) in [
        ("add", 3, NativeFunction::AtomicsAdd),
        ("and", 3, NativeFunction::AtomicsAnd),
        ("compareExchange", 4, NativeFunction::AtomicsCompareExchange),
        ("exchange", 3, NativeFunction::AtomicsExchange),
        ("isLockFree", 1, NativeFunction::AtomicsIsLockFree),
        ("load", 2, NativeFunction::AtomicsLoad),
        ("notify", 3, NativeFunction::AtomicsNotify),
        ("or", 3, NativeFunction::AtomicsOr),
        ("pause", 0, NativeFunction::AtomicsPause),
        ("store", 3, NativeFunction::AtomicsStore),
        ("sub", 3, NativeFunction::AtomicsSub),
        ("wait", 4, NativeFunction::AtomicsWait),
        ("xor", 3, NativeFunction::AtomicsXor),
    ] {
        atomics.define_non_enumerable(
            name.to_owned(),
            Value::function(Function::new_native(
                Some(name),
                length,
                native,
                false,
                env.realm(),
            )),
        );
    }

    let value = Value::object(atomics);
    env.insert_realm("Atomics".to_owned(), value.clone());
    if let crate::ValueView::Object(global_object) = global_this.view() {
        global_object.define_non_enumerable("Atomics".to_owned(), value);
    }
}

pub(crate) fn native_atomics_is_lock_free(
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let size = to_number_with_env(
        argument_values
            .first()
            .cloned()
            .unwrap_or(Value::undefined()),
        env,
    )?;
    Ok(Value::boolean(
        size.fract() == 0.0 && matches!(size as usize, 1 | 2 | 4 | 8),
    ))
}

pub(crate) fn native_atomics_load(
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let access = validate_atomic_access(argument_values, AccessMode::Read, env)?;
    Ok(typed_array::get_view_element(&access.object, access.index))
}

pub(crate) fn native_atomics_store(
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let access = validate_atomic_access(argument_values, AccessMode::Write, env)?;
    let value = to_atomic_store_value(
        access.kind,
        argument_values
            .get(2)
            .cloned()
            .unwrap_or(Value::undefined()),
        env,
    )?;
    let stored = coerce_atomic_value(access.kind, value.clone(), env)?;
    typed_array::set_view_elements(&access.object, access.index, [stored]);
    Ok(value)
}

pub(crate) fn native_atomics_pause(argument_values: &[Value]) -> Result<Value, RuntimeError> {
    match argument_values.first().as_ref().map(|v| v.view()) {
        None | Some(crate::ValueView::Undefined) => Ok(Value::undefined()),
        Some(crate::ValueView::Number(number)) if number.is_finite() && number.fract() == 0.0 => {
            Ok(Value::undefined())
        }
        _ => Err(RuntimeError {
            thrown: None,
            message: "TypeError: Atomics.pause iterationNumber must be an integral Number"
                .to_owned(),
        }),
    }
}

pub(crate) fn native_atomics_notify(
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let target = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    let (object, length) = typed_array::validate_typed_array(&target)?;
    let kind = typed_array::typed_array_kind(&object);
    if !is_waitable_kind(kind) {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: Atomics.notify requires an Int32Array or BigInt64Array".to_owned(),
        });
    }
    let index = to_atomic_index(
        argument_values
            .get(1)
            .cloned()
            .unwrap_or(Value::undefined()),
        env,
    )?;
    if index >= length {
        return Err(RuntimeError {
            thrown: None,
            message: "RangeError: Atomics index is out of range".to_owned(),
        });
    }
    // ToIntegerOrInfinity(count) clamped to [0, +∞]; `None` means "wake all".
    let count = match argument_values.get(2).as_ref().map(|v| v.view()) {
        None | Some(crate::ValueView::Undefined) => None,
        Some(value) => {
            let number = to_number_with_env(value.to_value(), env)?;
            if number == f64::INFINITY {
                None
            } else {
                Some(number.trunc().max(0.0) as usize)
            }
        }
    };
    let Some(buffer) = typed_array::typed_array_buffer(&object) else {
        return Ok(Value::number(0.0));
    };
    if !crate::array_buffer::is_shared_array_buffer_object(&buffer) {
        return Ok(Value::number(0.0));
    }
    // With a real cross-thread backing, wake up to `count` agents waiting on this
    // location; without (single agent), there are never any waiters.
    #[cfg(feature = "agents")]
    if let Some(backing) = buffer.shared_backing() {
        let width = typed_array::bytes_per_element(kind);
        let byte_offset = typed_array::typed_array_byte_offset(&object) + index * width;
        return Ok(Value::number(backing.notify(byte_offset, count) as f64));
    }
    let _ = count;
    Ok(Value::number(0.0))
}

pub(crate) fn native_atomics_wait(
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let target = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    let (object, length) = typed_array::validate_typed_array(&target)?;
    let kind = typed_array::typed_array_kind(&object);
    if !is_waitable_kind(kind) {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: Atomics.wait requires an Int32Array or BigInt64Array".to_owned(),
        });
    }
    let Some(buffer) = typed_array::typed_array_buffer(&object) else {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: Atomics.wait requires a shared buffer".to_owned(),
        });
    };
    if !crate::array_buffer::is_shared_array_buffer_object(&buffer) {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: Atomics.wait requires a shared buffer".to_owned(),
        });
    }
    let index = to_atomic_index(
        argument_values
            .get(1)
            .cloned()
            .unwrap_or(Value::undefined()),
        env,
    )?;
    if index >= length {
        return Err(RuntimeError {
            thrown: None,
            message: "RangeError: Atomics index is out of range".to_owned(),
        });
    }
    let value = coerce_atomic_value(
        kind,
        argument_values
            .get(2)
            .cloned()
            .unwrap_or(Value::undefined()),
        env,
    )?;
    let timeout = match argument_values.get(3).as_ref().map(|v| v.view()) {
        None | Some(crate::ValueView::Undefined) => f64::INFINITY,
        Some(value) => {
            let number = to_number_with_env(value.to_value(), env)?;
            if number.is_nan() {
                f64::INFINITY
            } else {
                number.max(0.0)
            }
        }
    };
    // AgentCanSuspend(): a `CanBlockIsFalse`-flagged case runs in an agent whose
    // `[[CanBlock]]` is false, so `Atomics.wait` must throw a TypeError rather
    // than block. The check follows the spec order: after the typed-array,
    // index, value, and timeout coercions above.
    #[cfg(feature = "agents")]
    if env
        .agent_context()
        .is_some_and(|context| !context.can_block)
    {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: Atomics.wait cannot be used in an agent that cannot be suspended"
                .to_owned(),
        });
    }
    // With a real cross-thread backing (agents harness), block on it: compare
    // the value and park atomically, returning when another agent notifies this
    // waiter or the timeout elapses.
    #[cfg(feature = "agents")]
    if let Some(backing) = buffer.shared_backing() {
        let width = typed_array::bytes_per_element(kind);
        let byte_offset = typed_array::typed_array_byte_offset(&object) + index * width;
        let duration = if timeout.is_finite() {
            Some(std::time::Duration::from_secs_f64(timeout / 1000.0))
        } else {
            None
        };
        let comparand = value.clone();
        let outcome = backing.wait(byte_offset, duration, |bytes| {
            atomic_values_equal(
                &typed_array::read_element(kind, bytes, byte_offset),
                &comparand,
            )
        });
        let result = match outcome {
            crate::array_buffer::WaitOutcome::NotEqual => "not-equal",
            crate::array_buffer::WaitOutcome::Ok => "ok",
            crate::array_buffer::WaitOutcome::TimedOut => "timed-out",
        };
        return Ok(Value::string(result.to_owned().into()));
    }
    // Single-agent fallback (no worker threads can notify a waiter): if the value
    // matches, the wait reaches its timeout — "timed-out"; otherwise "not-equal".
    let _ = timeout;
    let current = typed_array::get_view_element(&object, index);
    let equal = atomic_values_equal(&current, &value);
    let result = if equal { "timed-out" } else { "not-equal" };
    Ok(Value::string(result.to_owned().into()))
}

pub(crate) fn native_atomics_read_modify_write(
    argument_values: &[Value],
    op: AtomicOp,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let access = validate_atomic_access(argument_values, AccessMode::Write, env)?;
    let value = coerce_atomic_value(
        access.kind,
        argument_values
            .get(2)
            .cloned()
            .unwrap_or(Value::undefined()),
        env,
    )?;
    // On a shared buffer the read-modify-write must be atomic: do it under one
    // backing lock so a concurrent agent cannot interleave and lose the update.
    #[cfg(feature = "agents")]
    if let Some((backing, byte_offset)) = shared_backing_and_offset(&access) {
        return Ok(backing.with_bytes_mut(|bytes| {
            let old = typed_array::read_element(access.kind, bytes, byte_offset);
            let new_value = apply_atomic_op(access.kind, &old, &value, op);
            typed_array::write_element(access.kind, bytes, byte_offset, &new_value);
            old
        }));
    }
    let old = typed_array::get_view_element(&access.object, access.index);
    let new_value = apply_atomic_op(access.kind, &old, &value, op);
    typed_array::set_view_elements(&access.object, access.index, [new_value]);
    Ok(old)
}

/// The shared backing and absolute byte offset of an atomic access, when the
/// view is over a cross-thread `SharedArrayBuffer` (agents harness). Used to
/// make read-modify-write atomic under a single lock.
#[cfg(feature = "agents")]
fn shared_backing_and_offset(
    access: &AtomicAccess,
) -> Option<(crate::array_buffer::SharedBackingRef, usize)> {
    let buffer = typed_array::typed_array_buffer(&access.object)?;
    let backing = buffer.shared_backing()?;
    let width = typed_array::bytes_per_element(access.kind);
    let byte_offset = typed_array::typed_array_byte_offset(&access.object) + access.index * width;
    Some((backing, byte_offset))
}

pub(crate) fn native_atomics_compare_exchange(
    argument_values: &[Value],
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    let access = validate_atomic_access(argument_values, AccessMode::Write, env)?;
    let expected = coerce_atomic_value(
        access.kind,
        argument_values
            .get(2)
            .cloned()
            .unwrap_or(Value::undefined()),
        env,
    )?;
    let replacement = coerce_atomic_value(
        access.kind,
        argument_values
            .get(3)
            .cloned()
            .unwrap_or(Value::undefined()),
        env,
    )?;
    // Atomic compare-exchange on a shared buffer: read, compare, and conditional
    // write under one backing lock so the value cannot change in between.
    #[cfg(feature = "agents")]
    if let Some((backing, byte_offset)) = shared_backing_and_offset(&access) {
        return Ok(backing.with_bytes_mut(|bytes| {
            let old = typed_array::read_element(access.kind, bytes, byte_offset);
            if atomic_values_equal(&old, &expected) {
                typed_array::write_element(access.kind, bytes, byte_offset, &replacement);
            }
            old
        }));
    }
    let old = typed_array::get_view_element(&access.object, access.index);
    if atomic_values_equal(&old, &expected) {
        typed_array::set_view_elements(&access.object, access.index, [replacement]);
    }
    Ok(old)
}

#[derive(Clone, Copy)]
enum AccessMode {
    Read,
    Write,
}

struct AtomicAccess {
    object: ObjectRef,
    kind: NativeFunction,
    index: usize,
}

fn validate_atomic_access(
    argument_values: &[Value],
    access_mode: AccessMode,
    env: &mut crate::context::Context<'_>,
) -> Result<AtomicAccess, RuntimeError> {
    let target = argument_values
        .first()
        .cloned()
        .unwrap_or(Value::undefined());
    let (object, length) = match access_mode {
        AccessMode::Read => typed_array::validate_typed_array(&target)?,
        AccessMode::Write => typed_array::validate_typed_array_write(&target)?,
    };
    let kind = typed_array::typed_array_kind(&object);
    if !is_atomic_integer_kind(kind) {
        return Err(RuntimeError {
            thrown: None,
            message: "TypeError: Atomics operation requires an integer TypedArray".to_owned(),
        });
    }
    let index = to_atomic_index(
        argument_values
            .get(1)
            .cloned()
            .unwrap_or(Value::undefined()),
        env,
    )?;
    if index >= length {
        return Err(RuntimeError {
            thrown: None,
            message: "RangeError: Atomics index is out of range".to_owned(),
        });
    }
    Ok(AtomicAccess {
        object,
        kind,
        index,
    })
}

fn to_atomic_index(
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<usize, RuntimeError> {
    let number = to_number_with_env(value, env)?;
    let integer = if number.is_nan() { 0.0 } else { number.trunc() };
    if integer < 0.0 || !integer.is_finite() || integer > usize::MAX as f64 {
        return Err(RuntimeError {
            thrown: None,
            message: "RangeError: invalid Atomics index".to_owned(),
        });
    }
    Ok(integer as usize)
}

fn is_atomic_integer_kind(kind: NativeFunction) -> bool {
    matches!(
        kind,
        NativeFunction::Int8Array
            | NativeFunction::Uint8Array
            | NativeFunction::Int16Array
            | NativeFunction::Uint16Array
            | NativeFunction::Int32Array
            | NativeFunction::Uint32Array
            | NativeFunction::BigInt64Array
            | NativeFunction::BigUint64Array
    )
}

fn is_waitable_kind(kind: NativeFunction) -> bool {
    matches!(
        kind,
        NativeFunction::Int32Array | NativeFunction::BigInt64Array
    )
}

fn coerce_atomic_value(
    kind: NativeFunction,
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    typed_array::coerce_element(kind, value, env)
}

fn to_atomic_store_value(
    kind: NativeFunction,
    value: Value,
    env: &mut crate::context::Context<'_>,
) -> Result<Value, RuntimeError> {
    if typed_array::is_big_int_kind(kind) {
        return crate::bigint::to_bigint(value, env).map(Value::bigint);
    }
    let number = to_number_with_env(value, env)?;
    let integer = if number.is_nan() {
        0.0
    } else {
        let integer = number.trunc();
        if integer == 0.0 { 0.0 } else { integer }
    };
    Ok(Value::number(integer))
}

fn apply_atomic_op(kind: NativeFunction, old: &Value, value: &Value, op: AtomicOp) -> Value {
    if typed_array::is_big_int_kind(kind) {
        return apply_big_int_atomic_op(kind, old, value, op);
    }

    let old = number_to_i64(old);
    let value = number_to_i64(value);
    let result = match op {
        AtomicOp::Add => old.wrapping_add(value),
        AtomicOp::And => old & value,
        AtomicOp::Exchange => value,
        AtomicOp::Or => old | value,
        AtomicOp::Sub => old.wrapping_sub(value),
        AtomicOp::Xor => old ^ value,
    };
    match kind {
        NativeFunction::Uint8Array => Value::number((result as u8) as f64),
        NativeFunction::Int8Array => Value::number((result as i8) as f64),
        NativeFunction::Uint16Array => Value::number((result as u16) as f64),
        NativeFunction::Int16Array => Value::number((result as i16) as f64),
        NativeFunction::Uint32Array => Value::number((result as u32) as f64),
        NativeFunction::Int32Array => Value::number((result as i32) as f64),
        _ => Value::number(result as f64),
    }
}

fn apply_big_int_atomic_op(
    kind: NativeFunction,
    old: &Value,
    value: &Value,
    op: AtomicOp,
) -> Value {
    let old = big_int_to_i64(old);
    let value = big_int_to_i64(value);
    let result = match op {
        AtomicOp::Add => old.wrapping_add(value),
        AtomicOp::And => old & value,
        AtomicOp::Exchange => value,
        AtomicOp::Or => old | value,
        AtomicOp::Sub => old.wrapping_sub(value),
        AtomicOp::Xor => old ^ value,
    };
    if matches!(kind, NativeFunction::BigUint64Array) {
        Value::bigint(BigInt::from(result as u64))
    } else {
        Value::bigint(BigInt::from(result))
    }
}

fn atomic_values_equal(left: &Value, right: &Value) -> bool {
    match (left.view(), right.view()) {
        (crate::ValueView::BigInt(left), crate::ValueView::BigInt(right)) => left == right,
        (crate::ValueView::Number(left), crate::ValueView::Number(right)) => left == right,
        _ => false,
    }
}

fn number_to_i64(value: &Value) -> i64 {
    match value.view() {
        crate::ValueView::Number(number) => number as i64,
        _ => 0,
    }
}

fn big_int_to_i64(value: &Value) -> i64 {
    match value.view() {
        crate::ValueView::BigInt(value) => {
            let modulo = BigInt::from(1u128 << 64);
            let wrapped = ((value.as_ref() % &modulo) + &modulo) % &modulo;
            wrapped.to_u64().map(|value| value as i64).unwrap_or(0)
        }
        _ => 0,
    }
}

#[cfg(test)]
mod tests;
