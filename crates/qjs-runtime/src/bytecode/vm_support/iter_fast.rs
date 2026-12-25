//! Shared zero-allocation fast paths for the synchronous iteration protocol
//! (`IteratorStep`, `GetIterator`, `IteratorClose`, spread, and iterator result
//! extraction).
//!
//! Every fast path verifies the exact ES2025 structural preconditions (native
//! iterator `next` identity, dense own storage or internal collection slot,
//! unmodified `[Symbol.iterator]` / `return` prototype chain) and falls back
//! without mutating registers or iterator state whenever any guard fails.

use std::collections::HashMap;

use crate::{
    ArrayRef, JsString, NativeFunction, ObjectRef, Prototype, Value, ValueView,
    context::{ConstructorIntrinsic, RealmPrototypeIntrinsic},
    function::Realm,
    property::atom::{AtomDomain, KeyLease},
    value::{
        ArrayIteratorKind, ArrayIteratorSlots, MapIteratorKind, MapIteratorSlots, SetIteratorKind,
        SetIteratorSlots, StringIteratorSlots,
    },
};

use crate::bytecode::frame_bank::{clear_slot, clone_value_fast, store_bool_slot, store_slot};
use crate::bytecode::reg_code::RegInst;

/// Outcome of attempting to advance a built-in iterator directly without
/// invoking `call_function` or allocating a `{ value, done }` result object.
pub(crate) enum FastStepOutcome {
    Value(Value),
    Done,
    Fallback,
}

#[inline(always)]
fn own_key_is_native_fn(obj: &ObjectRef, key: &KeyLease, expected: NativeFunction) -> bool {
    obj.with_named(|store| {
        if !key.belongs_to(store.domain()) {
            return false;
        }
        match store.probe_slot(key) {
            crate::value::named::Probe::Data { slot, .. } => store
                .slot_value(slot as usize)
                .and_then(Value::as_function)
                .is_some_and(|f| f.native_kind() == Some(expected)),
            _ => false,
        }
    })
}

#[inline(always)]
fn object_chain_lacks_key(obj: &ObjectRef, key: &KeyLease, remaining_hops: usize) -> bool {
    if !matches!(obj.named_kind(), Some(0 | 2)) {
        return false;
    }
    obj.with_named(|store| {
        if !key.belongs_to(store.domain())
            || !matches!(store.probe_slot(key), crate::value::named::Probe::Missing)
        {
            return false;
        }
        match store.prototype_ref() {
            None => true,
            Some(Prototype::Object(proto)) if remaining_hops > 0 => {
                object_chain_lacks_key(proto, key, remaining_hops - 1)
            }
            _ => false,
        }
    })
}

#[inline(always)]
fn realm_iterator_symbol_key(realm: &Realm) -> Option<KeyLease> {
    let sym = realm.well_known_symbol_ref(crate::symbol::ITERATOR_SYMBOL_INDEX)?;
    realm.atoms().find_symbol(sym)
}

#[inline]
pub(crate) fn array_symbol_iterator_is_native(realm: &Realm) -> bool {
    let Some(key) = realm_iterator_symbol_key(realm) else {
        return false;
    };
    let Some(proto) = realm.array_prototype_ref() else {
        return false;
    };
    own_key_is_native_fn(proto, &key, NativeFunction::ArrayPrototypeValues)
}

#[inline]
pub(crate) fn array_iterator_next_is_native(realm: &Realm) -> bool {
    let Some(proto) = realm.realm_prototype_ref(RealmPrototypeIntrinsic::ArrayIterator) else {
        return false;
    };
    own_key_is_native_fn(
        proto,
        &realm.atoms().iter_keys().next,
        NativeFunction::ArrayIteratorPrototypeNext,
    )
}

#[inline]
pub(crate) fn string_symbol_iterator_is_native(realm: &Realm) -> bool {
    let Some(key) = realm_iterator_symbol_key(realm) else {
        return false;
    };
    let Some(proto) = realm.string_prototype_ref() else {
        return false;
    };
    own_key_is_native_fn(proto, &key, NativeFunction::StringPrototypeIterator)
}

#[inline]
pub(crate) fn string_iterator_next_is_native(realm: &Realm) -> bool {
    let Some(proto) = realm.realm_prototype_ref(RealmPrototypeIntrinsic::StringIterator) else {
        return false;
    };
    own_key_is_native_fn(
        proto,
        &realm.atoms().iter_keys().next,
        NativeFunction::StringIteratorPrototypeNext,
    )
}

#[inline]
pub(crate) fn map_symbol_iterator_is_native(realm: &Realm) -> bool {
    let Some(key) = realm_iterator_symbol_key(realm) else {
        return false;
    };
    let Some(proto) = realm.constructor_prototype_ref(ConstructorIntrinsic::Map) else {
        return false;
    };
    own_key_is_native_fn(proto, &key, NativeFunction::MapPrototypeEntries)
}

#[inline]
pub(crate) fn set_symbol_iterator_is_native(realm: &Realm) -> bool {
    let Some(key) = realm_iterator_symbol_key(realm) else {
        return false;
    };
    let Some(proto) = realm.constructor_prototype_ref(ConstructorIntrinsic::Set) else {
        return false;
    };
    own_key_is_native_fn(proto, &key, NativeFunction::SetPrototypeValues)
}

#[inline]
pub(crate) fn set_iterator_next_is_native(realm: &Realm) -> bool {
    let Some(proto) = realm.realm_prototype_ref(RealmPrototypeIntrinsic::SetIterator) else {
        return false;
    };
    own_key_is_native_fn(
        proto,
        &realm.atoms().iter_keys().next,
        NativeFunction::SetIteratorPrototypeNext,
    )
}

#[inline(always)]
fn object_has_empty_store_and_proto(obj: &ObjectRef, expected_proto: &ObjectRef) -> bool {
    obj.with_named(|store| store.is_empty() && store.prototype_is_object(expected_proto))
}

/// Checks whether a built-in iterator instance (`obj`) inherits
/// `%Iterator.prototype%[Symbol.iterator]` unmodified (so `GetIterator(obj)`
/// returns `obj` unchanged with no observable side effects).
fn builtin_iterator_passthrough_is_native(
    realm: &Realm,
    obj: &ObjectRef,
    kind: RealmPrototypeIntrinsic,
) -> bool {
    let Some(iter_key) = realm_iterator_symbol_key(realm) else {
        return false;
    };
    let Some(kind_proto) = realm.realm_prototype_ref(kind) else {
        return false;
    };
    let Some(root_iter_proto) = realm.constructor_prototype_ref(ConstructorIntrinsic::Iterator)
    else {
        return false;
    };
    if !object_has_empty_store_and_proto(obj, kind_proto) {
        return false;
    }
    let kind_proto_ok = kind_proto.with_named(|store| {
        iter_key.belongs_to(store.domain())
            && matches!(
                store.probe_slot(&iter_key),
                crate::value::named::Probe::Missing
            )
            && store.prototype_is_object(root_iter_proto)
    });
    if !kind_proto_ok {
        return false;
    }
    own_key_is_native_fn(
        root_iter_proto,
        &iter_key,
        NativeFunction::IteratorPrototypeIterator,
    )
}

/// Advances a built-in iterator (`Array`, `TypedArray`, `Set`, `Map`, `String`)
/// directly in place when `next` is the unmodified native `next` method.
/// Returns `FastStepOutcome::Fallback` without mutating iterator state if the
/// iterator is custom, holey/exotic, detached/OOB, or otherwise needs the
/// generic protocol.
#[inline(always)]
pub(crate) fn try_step_builtin_iterator(
    iterator: &Value,
    next: &Value,
    realm: &Realm,
) -> FastStepOutcome {
    let Some(native_kind) = next.as_function().and_then(|f| f.native_kind()) else {
        return FastStepOutcome::Fallback;
    };
    let ValueView::Object(iter_obj) = iterator.view() else {
        return FastStepOutcome::Fallback;
    };
    match native_kind {
        NativeFunction::ArrayIteratorPrototypeNext => step_array_iterator(iter_obj, realm),
        NativeFunction::SetIteratorPrototypeNext => step_set_iterator(iter_obj, realm),
        NativeFunction::MapIteratorPrototypeNext => step_map_iterator(iter_obj, realm),
        NativeFunction::StringIteratorPrototypeNext => step_string_iterator(iter_obj),
        _ => FastStepOutcome::Fallback,
    }
}

#[inline(always)]
fn step_array_iterator(iter_obj: &ObjectRef, realm: &Realm) -> FastStepOutcome {
    iter_obj
        .with_array_iterator_slots_mut(|slots| {
            if slots.done {
                return FastStepOutcome::Done;
            }
            match slots.target.view() {
                ValueView::Array(array) => {
                    let index = slots.next_index;
                    if index >= array.len() {
                        slots.done = true;
                        return FastStepOutcome::Done;
                    }
                    match slots.kind {
                        ArrayIteratorKind::Value => {
                            let Some(val) = array.direct_dense_index_fast(index) else {
                                return FastStepOutcome::Fallback;
                            };
                            slots.next_index = index + 1;
                            FastStepOutcome::Value(val)
                        }
                        ArrayIteratorKind::Key => {
                            slots.next_index = index + 1;
                            FastStepOutcome::Value(Value::number(index as f64))
                        }
                        ArrayIteratorKind::KeyValue => {
                            let Some(val) = array.direct_dense_index_fast(index) else {
                                return FastStepOutcome::Fallback;
                            };
                            slots.next_index = index + 1;
                            FastStepOutcome::Value(Value::array(ArrayRef::new(
                                realm,
                                vec![Value::number(index as f64), val],
                            )))
                        }
                    }
                }
                ValueView::Object(ta) if crate::typed_array::is_typed_array_object(ta) => {
                    if crate::typed_array::typed_array_buffer_detached(ta)
                        || crate::typed_array::typed_array_is_out_of_bounds(ta)
                    {
                        return FastStepOutcome::Fallback;
                    }
                    let index = slots.next_index;
                    if index >= crate::typed_array::typed_array_length(ta) {
                        slots.done = true;
                        return FastStepOutcome::Done;
                    }
                    slots.next_index = index + 1;
                    match slots.kind {
                        ArrayIteratorKind::Key => {
                            FastStepOutcome::Value(Value::number(index as f64))
                        }
                        ArrayIteratorKind::Value => FastStepOutcome::Value(
                            crate::typed_array::integer_indexed_value(ta, index),
                        ),
                        ArrayIteratorKind::KeyValue => {
                            let val = crate::typed_array::integer_indexed_value(ta, index);
                            FastStepOutcome::Value(Value::array(ArrayRef::new(
                                realm,
                                vec![Value::number(index as f64), val],
                            )))
                        }
                    }
                }
                _ => FastStepOutcome::Fallback,
            }
        })
        .unwrap_or(FastStepOutcome::Fallback)
}

#[inline(always)]
fn step_set_iterator(iter_obj: &ObjectRef, realm: &Realm) -> FastStepOutcome {
    iter_obj
        .with_set_iterator_slots_mut(|slots| {
            if slots.done {
                return FastStepOutcome::Done;
            }
            match slots.set.step_from(slots.next_index) {
                Ok((val, next_pos)) => {
                    slots.next_index = next_pos;
                    let item = match slots.kind {
                        SetIteratorKind::Value => val,
                        SetIteratorKind::KeyValue => {
                            Value::array(ArrayRef::new(realm, vec![clone_value_fast(&val), val]))
                        }
                    };
                    FastStepOutcome::Value(item)
                }
                Err(end_pos) => {
                    slots.done = true;
                    slots.next_index = end_pos;
                    FastStepOutcome::Done
                }
            }
        })
        .unwrap_or(FastStepOutcome::Fallback)
}

#[inline(always)]
fn step_map_iterator(iter_obj: &ObjectRef, realm: &Realm) -> FastStepOutcome {
    iter_obj
        .with_map_iterator_slots_mut(|slots| {
            if slots.done {
                return FastStepOutcome::Done;
            }
            match slots.kind {
                MapIteratorKind::Key => match slots.map.step_key_from(slots.next_index) {
                    Ok((key, next_pos)) => {
                        slots.next_index = next_pos;
                        FastStepOutcome::Value(key)
                    }
                    Err(end_pos) => {
                        slots.done = true;
                        slots.next_index = end_pos;
                        FastStepOutcome::Done
                    }
                },
                MapIteratorKind::Value => match slots.map.step_value_from(slots.next_index) {
                    Ok((val, next_pos)) => {
                        slots.next_index = next_pos;
                        FastStepOutcome::Value(val)
                    }
                    Err(end_pos) => {
                        slots.done = true;
                        slots.next_index = end_pos;
                        FastStepOutcome::Done
                    }
                },
                MapIteratorKind::KeyValue => match slots.map.step_from(slots.next_index) {
                    Ok((key, val, next_pos)) => {
                        slots.next_index = next_pos;
                        FastStepOutcome::Value(Value::array(ArrayRef::new(realm, vec![key, val])))
                    }
                    Err(end_pos) => {
                        slots.done = true;
                        slots.next_index = end_pos;
                        FastStepOutcome::Done
                    }
                },
            }
        })
        .unwrap_or(FastStepOutcome::Fallback)
}

#[inline(always)]
fn step_string_iterator(iter_obj: &ObjectRef) -> FastStepOutcome {
    iter_obj
        .with_string_iterator_slots_mut(|slots| {
            if slots.done {
                return FastStepOutcome::Done;
            }
            let Some((code_point, next_index)) =
                slots.string.units().code_point_step_at(slots.next_index)
            else {
                slots.done = true;
                return FastStepOutcome::Done;
            };
            slots.next_index = next_index;
            FastStepOutcome::Value(Value::string(JsString::from_code_point(code_point)))
        })
        .unwrap_or(FastStepOutcome::Fallback)
}

/// Executes `RegOp::IteratorStep` over `regs_slice` for built-in iterators and
/// suspended plain generators, reading `iterator_slot` (`raw.b`) and
/// `next_slot` (`raw.c`) directly in place without copying or clearing either
/// local slot.
#[inline(never)]
pub(in crate::bytecode) fn try_fast_iterator_step_in_regs(
    regs_slice: &mut [Value],
    active: &crate::bytecode::vm::ActiveFrameCache,
    realm: &Realm,
    raw: &RegInst,
    header_flags: u32,
) -> bool {
    let done_slot = raw.imm as usize;
    let iter_slot = raw.b as usize;
    let next_slot = raw.c as usize;
    let hot_ok = if (done_slot | iter_slot | next_slot) < 64 {
        let read_mask = (1_u64 << iter_slot) | (1_u64 << next_slot);
        ((active.fast_read_locals as u64) & read_mask) == read_mask
            && ((active.fast_assign_locals as u64) & (1_u64 << done_slot)) != 0
    } else {
        active.fast_assign_slot_hot(done_slot)
            && active.fast_read_slot_hot(iter_slot)
            && active.fast_read_slot_hot(next_slot)
    };
    if !hot_ok {
        return false;
    }
    let Some(native_kind) = regs_slice[next_slot]
        .as_function()
        .and_then(|f| f.native_kind())
    else {
        return false;
    };
    let Some(iter_obj) = regs_slice[iter_slot].as_object() else {
        return false;
    };
    let outcome = match native_kind {
        NativeFunction::ArrayIteratorPrototypeNext => step_array_iterator(iter_obj, realm),
        NativeFunction::GeneratorPrototypeNext => {
            if (header_flags
                & (crate::bytecode::frame_bank::PROMOTED_GLOBALS
                    | crate::bytecode::frame_bank::PROMOTED_RO_UPVALUES
                    | crate::bytecode::frame_bank::EXEC_ENTRY_FRAME))
                != crate::bytecode::frame_bank::EXEC_ENTRY_FRAME
            {
                return false;
            }
            crate::bytecode::vm_generator::try_fast_resume_generator_next(iter_obj)
        }
        NativeFunction::SetIteratorPrototypeNext => step_set_iterator(iter_obj, realm),
        NativeFunction::MapIteratorPrototypeNext => step_map_iterator(iter_obj, realm),
        NativeFunction::StringIteratorPrototypeNext => step_string_iterator(iter_obj),
        _ => return false,
    };
    let dst = raw.a as usize;
    match outcome {
        FastStepOutcome::Value(val) => {
            store_bool_slot(&mut regs_slice[done_slot], false);
            store_slot(&mut regs_slice[dst], val);
            true
        }
        FastStepOutcome::Done => {
            store_bool_slot(&mut regs_slice[done_slot], true);
            clear_slot(&mut regs_slice[dst]);
            true
        }
        FastStepOutcome::Fallback => false,
    }
}

/// Out-of-line in-dispatch fast path for `RegOp::GetIterator`.
/// Handles unmodified built-in `Array`, `String`, `Map`, `Set`, and built-in
/// iterator passthrough without exiting the dispatch segment.
#[inline(never)]
pub(in crate::bytecode) fn try_fast_get_iterator(
    regs: &mut [Value],
    realm: &Realm,
    dst: u16,
    src: u16,
) -> bool {
    let dst = dst as usize;
    let src = src as usize;
    let iterator = match regs[src].view() {
        ValueView::Array(array) => {
            if !array.has_default_seed_no_own_props(realm)
                || !array_symbol_iterator_is_native(realm)
            {
                return false;
            }
            let Some(prototype) = realm.realm_prototype(RealmPrototypeIntrinsic::ArrayIterator)
            else {
                return false;
            };
            let iter = ObjectRef::with_prototype(HashMap::new(), Some(prototype), realm.atoms());
            iter.set_array_iterator_slots(ArrayIteratorSlots {
                target: Value::array(array.clone()),
                next_index: 0,
                done: false,
                kind: ArrayIteratorKind::Value,
            });
            Value::object(iter)
        }
        ValueView::String(s) => {
            if !string_symbol_iterator_is_native(realm) {
                return false;
            }
            let Some(prototype) = realm.realm_prototype(RealmPrototypeIntrinsic::StringIterator)
            else {
                return false;
            };
            let iter = ObjectRef::with_prototype(HashMap::new(), Some(prototype), realm.atoms());
            iter.set_string_iterator_slots(StringIteratorSlots {
                string: s.clone(),
                next_index: 0,
                done: false,
            });
            Value::object(iter)
        }
        ValueView::Map(map) => {
            let Some(map_proto) = realm.constructor_prototype_ref(ConstructorIntrinsic::Map) else {
                return false;
            };
            if !object_has_empty_store_and_proto(map.object_ref(), map_proto)
                || !map_symbol_iterator_is_native(realm)
            {
                return false;
            }
            let Some(prototype) = realm.realm_prototype(RealmPrototypeIntrinsic::MapIterator)
            else {
                return false;
            };
            let iter = ObjectRef::with_prototype(HashMap::new(), Some(prototype), realm.atoms());
            iter.set_map_iterator_slots(MapIteratorSlots {
                map: map.clone(),
                next_index: 0,
                done: false,
                kind: MapIteratorKind::KeyValue,
            });
            Value::object(iter)
        }
        ValueView::Set(set) => {
            let Some(set_proto) = realm.constructor_prototype_ref(ConstructorIntrinsic::Set) else {
                return false;
            };
            if !object_has_empty_store_and_proto(set.object_ref(), set_proto)
                || !set_symbol_iterator_is_native(realm)
            {
                return false;
            }
            let Some(prototype) = realm.realm_prototype(RealmPrototypeIntrinsic::SetIterator)
            else {
                return false;
            };
            let iter = ObjectRef::with_prototype(HashMap::new(), Some(prototype), realm.atoms());
            iter.set_set_iterator_slots(SetIteratorSlots {
                set: set.clone(),
                next_index: 0,
                done: false,
                kind: SetIteratorKind::Value,
            });
            Value::object(iter)
        }
        ValueView::Object(obj) => {
            let Some(kind) = obj.builtin_iterator_intrinsic() else {
                return false;
            };
            if !builtin_iterator_passthrough_is_native(realm, obj, kind) {
                return false;
            }
            if dst != src {
                let moved = std::mem::replace(&mut regs[src], Value::undefined());
                store_slot(&mut regs[dst], moved);
            }
            return true;
        }
        _ => return false,
    };
    if dst != src {
        clear_slot(&mut regs[src]);
    }
    store_slot(&mut regs[dst], iterator);
    true
}

/// Out-of-line in-dispatch fast path for `RegOp::IteratorClose`.
/// Succeeds (no-op) iff `regs[src]` is an ordinary object whose prototype chain
/// (up to 4 ordinary links ending at `null`) has no `"return"` property.
#[inline(never)]
pub(in crate::bytecode) fn try_fast_iterator_close(
    regs: &mut [Value],
    realm: &Realm,
    src: u16,
) -> bool {
    let src = src as usize;
    let ValueView::Object(obj) = regs[src].view() else {
        return false;
    };
    if obj.named_kind() != Some(0) {
        return false;
    }
    let ret_key = &realm.atoms().iter_keys().ret;
    if !object_chain_lacks_key(obj, ret_key, 4) {
        return false;
    }
    clear_slot(&mut regs[src]);
    true
}

/// Fast path for reading `{ done, value }` from an ordinary iterator result
/// object in a single `NamedStore` borrow using cached `AtomDomain` keys.
///
/// Returns:
/// - `Some(None)` if own data property `"done"` is truthy (`value` is not read)
/// - `Some(Some(val))` if own data `"done"` is falsy and own data `"value"` exists
/// - `None` if either property is missing (may be inherited), an accessor, or
///   the object is exotic/cross-domain (caller falls back to `property_value`).
#[inline]
pub(crate) fn try_read_ordinary_iter_result(
    result: &Value,
    domain: &AtomDomain,
) -> Option<Option<Value>> {
    let ValueView::Object(obj) = result.view() else {
        return None;
    };
    if obj.named_kind() != Some(0) {
        return None;
    }
    let keys = domain.iter_keys();
    obj.with_named(|store| {
        if !keys.done.belongs_to(store.domain()) {
            return None;
        }
        let done_slot = match store.probe_slot(&keys.done) {
            crate::value::named::Probe::Data { slot, .. } => slot as usize,
            _ => return None,
        };
        let done_val = store.slot_value(done_slot)?;
        if crate::is_truthy(done_val) {
            return Some(None);
        }
        let value_slot = match store.probe_slot(&keys.value) {
            crate::value::named::Probe::Data { slot, .. } => slot as usize,
            _ => return None,
        };
        let value = store.slot_value(value_slot)?;
        Some(Some(clone_value_fast(value)))
    })
}

/// Attempts a bulk copy of an iterable's values without allocating an iterator
/// object or stepping element by element when the iterable is a plain dense
/// `Array`, an ordinary `Set` with default prototype, or a primitive `String`
/// whose `[Symbol.iterator]` and built-in iterator `.next` are unmodified.
#[inline]
pub(crate) fn try_extend_fast_iterable(value: &Value, realm: &Realm, out: &mut Vec<Value>) -> bool {
    match value.view() {
        ValueView::Array(array) => {
            if !array.is_plain_dense_in_realm(realm)
                || !array_symbol_iterator_is_native(realm)
                || !array_iterator_next_is_native(realm)
            {
                return false;
            }
            array.clone_dense_elements_into(out);
            true
        }
        ValueView::Set(set) => {
            let Some(set_proto) = realm.constructor_prototype_ref(ConstructorIntrinsic::Set) else {
                return false;
            };
            if !object_has_empty_store_and_proto(set.object_ref(), set_proto)
                || !set_symbol_iterator_is_native(realm)
                || !set_iterator_next_is_native(realm)
            {
                return false;
            }
            set.clone_live_values_into(out);
            true
        }
        ValueView::String(s) => {
            if !string_symbol_iterator_is_native(realm) || !string_iterator_next_is_native(realm) {
                return false;
            }
            let units = s.units();
            out.reserve(units.len());
            let mut idx = 0;
            while let Some((cp, next_idx)) = units.code_point_step_at(idx) {
                out.push(Value::string(JsString::from_code_point(cp)));
                idx = next_idx;
            }
            true
        }
        _ => false,
    }
}
