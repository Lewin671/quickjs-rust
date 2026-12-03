//! Callback-free inline and Tier B named/computed property IC fast paths for
//! `Vm::dispatch`.
//!
//! All helpers accept `regs: &mut [Value]`, `active: &ActiveFrameCache`, and
//! read-only `&FrameMeta` so `regs` and `code` never escape into a stack struct.

use super::inline_data::FrameMeta;
use super::*;
use crate::bytecode::frame_bank::{
    clear_primitive_slot, clear_slot, copy_value_into_slot, discard, store_number_slot, store_slot,
};
use crate::bytecode::reg_code::{
    FLAG_DST_ASSIGN_LOCAL, FLAG_SET_DISCARD, FLAG_SET_KEY_LOCAL, FLAG_SET_NAMED_OBJ_LOCAL,
    FLAG_SET_NAMED_OBJ_THIS, FLAG_SET_NAMED_VAL_LOCAL, FLAG_SET_OBJ_LOCAL, FLAG_SET_VAL_LOCAL,
    NamedGetSite, NamedSetSite,
};

#[inline(always)]
fn regs_src_dst_mut(regs: &mut [Value], src: usize, dst: usize) -> (&Value, &mut Value) {
    debug_assert_ne!(src, dst);
    if src < dst {
        let (head, tail) = regs.split_at_mut(dst);
        (&head[src], &mut tail[0])
    } else {
        let (head, tail) = regs.split_at_mut(src);
        (&tail[0], &mut head[dst])
    }
}

/// Cold helper for `dst == obj_reg` (e.g. `x = x.next` or in-place temp reuse)
/// so the common `dst != obj_reg` fast path writes directly into `&mut regs[dst]`
/// with zero intermediate `Value` moves.
#[inline(never)]
fn try_fast_get_named_same_reg(
    regs: &mut [Value],
    meta: &FrameMeta<'_>,
    reg: usize,
    site: &NamedGetSite,
    consume_src: bool,
) -> bool {
    if site.is_length {
        let len = match &regs[reg] {
            Value::Array(array) => Some(array.len() as f64),
            Value::String(text) => Some(text.len_units() as f64),
            _ => None,
        };
        if let Some(len) = len {
            store_number_slot(&mut regs[reg], len);
            return true;
        }
    }
    if consume_src {
        let obj = std::mem::replace(&mut regs[reg], Value::Undefined);
        if fast_get_named_hot_into(meta.realm, meta.bytecode, &obj, site, &mut regs[reg]) {
            discard(obj);
            return true;
        }
        regs[reg] = obj;
        return false;
    }
    let obj = crate::bytecode::frame_bank::clone_value_fast(&regs[reg]);
    let hit = fast_get_named_hot_into(meta.realm, meta.bytecode, &obj, site, &mut regs[reg]);
    discard(obj);
    hit
}

/// Single shared inline named-read fast path used by `GetPropNamed` and
/// `GetThisPropNamed`. Keeps only `.length` and monomorphic own-shared
/// `ObjectRef` slot hits inline, writing directly into `&mut regs[dst]`
/// without closure calls or `Option<Value>` `sret` copies.
#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
pub(super) fn try_fast_get_named_op(
    regs: &mut [Value],
    active: &ActiveFrameCache,
    meta: &FrameMeta<'_>,
    header_flags: u32,
    inst: &RegInst,
    site: &NamedGetSite,
) -> bool {
    let dst = inst.a as usize;
    let assign_dst = (inst.flags & FLAG_DST_ASSIGN_LOCAL) != 0;
    if assign_dst && !active.fast_assign_slot_hot(dst) {
        return false;
    }
    let (obj_ref, dst_slot, clear_reg): (&Value, &mut Value, u16) =
        if inst.op == RegOp::GetPropNamed {
            if inst.b == NO_REG {
                let slot = inst.c as usize;
                if !active.fast_read_slot_hot(slot) {
                    return false;
                }
                if dst == slot {
                    let hit = try_fast_get_named_same_reg(regs, meta, dst, site, false);
                    if hit && assign_dst {
                        crate::diagnostics::count!(authoritative_assign_local_hits);
                    }
                    return hit;
                }
                let (obj_ref, dst_slot) = regs_src_dst_mut(regs, slot, dst);
                (obj_ref, dst_slot, NO_REG)
            } else {
                let obj_reg = inst.b as usize;
                if dst == obj_reg {
                    let hit = try_fast_get_named_same_reg(regs, meta, dst, site, true);
                    if hit && assign_dst {
                        crate::diagnostics::count!(authoritative_assign_local_hits);
                    }
                    return hit;
                }
                let (obj_ref, dst_slot) = regs_src_dst_mut(regs, obj_reg, dst);
                (obj_ref, dst_slot, inst.b)
            }
        } else {
            if (header_flags & DIRECT_EVAL_WITH_STACK) != 0 {
                return false;
            }
            let Some(receiver) = meta.initialized_receiver() else {
                return false;
            };
            (receiver, &mut regs[dst], NO_REG)
        };
    if site.is_length {
        let len = match obj_ref {
            Value::Array(array) => Some(array.len() as f64),
            Value::String(text) => Some(text.len_units() as f64),
            _ => None,
        };
        if let Some(len) = len {
            store_number_slot(dst_slot, len);
            if clear_reg != NO_REG {
                clear_slot(&mut regs[clear_reg as usize]);
            }
            if assign_dst {
                crate::diagnostics::count!(authoritative_assign_local_hits);
            }
            return true;
        }
    }
    if !fast_get_named_hot_into(meta.realm, meta.bytecode, obj_ref, site, dst_slot) {
        return false;
    }
    if clear_reg != NO_REG {
        clear_slot(&mut regs[clear_reg as usize]);
    }
    if assign_dst {
        crate::diagnostics::count!(authoritative_assign_local_hits);
    }
    true
}

#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
pub(super) fn try_fast_get_prop_dense_hot(
    regs: &mut [Value],
    active: &ActiveFrameCache,
    inst: &RegInst,
) -> bool {
    let flags = inst.flags;
    let obj_is_local = (flags & 0x01) != 0;
    let key_is_local = (flags & 0x02) != 0;
    let assign_dst = (flags & 0x80) != 0;
    if active.fast_read_opt_two_hot(inst.b as usize, obj_is_local, inst.c as usize, key_is_local)
        && (!assign_dst || active.fast_assign_slot_hot(inst.a as usize))
        && let (Value::Array(elements), Value::Number(number)) =
            (&regs[inst.b as usize], &regs[inst.c as usize])
        && let Some(index) = array_index_from_number(*number)
        && let Some(read) = elements.direct_dense_index_fast(index)
    {
        if !key_is_local && inst.a != inst.c {
            clear_primitive_slot(&mut regs[inst.c as usize]);
        }
        if !obj_is_local && inst.a != inst.b {
            clear_slot(&mut regs[inst.b as usize]);
        }
        if assign_dst {
            crate::diagnostics::count!(authoritative_assign_local_hits);
        }
        match read {
            crate::value::DenseIndexRead::Number(number) => {
                store_number_slot(&mut regs[inst.a as usize], number);
            }
            crate::value::DenseIndexRead::Other(value) => {
                store_slot(&mut regs[inst.a as usize], value);
            }
        }
        return true;
    }
    try_fast_get_prop(regs, active, inst.a, inst.b, inst.c, flags)
}

#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
pub(super) fn try_fast_set_prop_dense_hot(
    regs: &mut [Value],
    active: &ActiveFrameCache,
    realm: &Realm,
    inst: &RegInst,
) -> bool {
    let flags = inst.flags;
    if (flags & FLAG_SET_DISCARD) != 0 {
        let obj_is_local = (flags & FLAG_SET_OBJ_LOCAL) != 0;
        let key_is_local = (flags & FLAG_SET_KEY_LOCAL) != 0;
        let val_is_local = (flags & FLAG_SET_VAL_LOCAL) != 0;
        let obj_reg = if obj_is_local {
            (inst.imm & 0xffff) as u16
        } else {
            inst.a
        };
        let key_reg = if key_is_local {
            (inst.imm >> 16) as u16
        } else {
            inst.b
        };
        let locals_ok = active.fast_read_opt_three_hot(
            obj_reg as usize,
            obj_is_local,
            key_reg as usize,
            key_is_local,
            inst.c as usize,
            val_is_local,
        );
        if locals_ok
            && let (Value::Array(elements), Value::Number(number)) =
                (&regs[obj_reg as usize], &regs[key_reg as usize])
            && let Some(index) = array_index_from_number(*number)
            && elements.try_overwrite_dense_index_fast(index, &regs[inst.c as usize])
        {
            if !val_is_local {
                clear_slot(&mut regs[inst.c as usize]);
            }
            if !key_is_local {
                clear_primitive_slot(&mut regs[key_reg as usize]);
            }
            if !obj_is_local {
                clear_slot(&mut regs[obj_reg as usize]);
            }
            return true;
        }
    }
    try_fast_set_prop(regs, active, realm, inst.a, inst.b, inst.c, inst.imm, flags)
}

#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
pub(super) fn fast_get_named_hot_into(
    realm: &Realm,
    bytecode: &Bytecode,
    object: &Value,
    site: &NamedGetSite,
    dst: &mut Value,
) -> bool {
    match object {
        Value::Object(receiver)
            if !receiver.is_typed_array_exotic()
                && !crate::symbol::is_symbol_primitive(receiver) =>
        {
            site.cache.get_hot_own_shared_into(
                realm.atoms(),
                Some(bytecode),
                Some(site.name),
                receiver,
                dst,
            )
        }
        Value::Array(_) | Value::Function(_) | Value::Map(_) | Value::Set(_) | Value::String(_) => {
            fast_get_named_non_object_into(realm, object, site, dst)
        }
        _ => false,
    }
}

/// Method lookup helper (`this.m(...)`): prototype methods almost always hit a
/// prototype constant or first-holder entry rather than own-shared slots, so
/// keeping this out-of-line avoids tripling inline IC code in `Vm::dispatch`.
#[inline(never)]
pub(super) fn try_fast_get_this_method_named(
    regs: &mut [Value],
    meta: &FrameMeta<'_>,
    dst: u16,
    site: &NamedGetSite,
) -> bool {
    if meta.direct_eval_with_stack() {
        return false;
    }
    let Some(receiver) = meta.initialized_receiver() else {
        return false;
    };
    if fast_get_named_method_into(
        meta.realm,
        meta.bytecode,
        receiver,
        site,
        &mut regs[dst as usize + 1],
    ) {
        copy_value_into_slot(&mut regs[dst as usize], receiver);
        return true;
    }
    false
}

/// Method lookup helper (`obj.m(...)`): keeps prototype-method IC lookup
/// out-of-line in a single helper.
#[allow(clippy::too_many_arguments)]
#[inline(never)]
pub(super) fn try_fast_get_method_named(
    regs: &mut [Value],
    active: &ActiveFrameCache,
    realm: &Realm,
    bytecode: &Bytecode,
    dst: u16,
    recv_reg: u16,
    local_slot_reg: u16,
    site: &NamedGetSite,
) -> bool {
    let dst_idx = dst as usize;
    if local_slot_reg != NO_REG {
        let slot = local_slot_reg as usize;
        if !active.fast_read_slot_hot(slot) {
            return false;
        }
        let callee_idx = dst_idx + 1;
        debug_assert_ne!(slot, callee_idx);
        let (recv_ref, callee_slot) = regs_src_dst_mut(regs, slot, callee_idx);
        if fast_get_named_method_into(realm, bytecode, recv_ref, site, callee_slot) {
            crate::bytecode::frame_bank::copy_reg_slot_fast(regs, dst_idx, slot);
            return true;
        }
        return false;
    }
    let recv_idx = recv_reg as usize;
    if dst_idx != recv_idx {
        let (recv_ref, callee_slot) = regs_src_dst_mut(regs, recv_idx, dst_idx);
        return fast_get_named_method_into(realm, bytecode, recv_ref, site, callee_slot);
    }
    if let Some(callee) = fast_get_named_method_value(realm, &regs[recv_idx], site) {
        store_slot(&mut regs[dst_idx], callee);
        return true;
    }
    false
}

#[inline(always)]
fn fast_get_named_method_into(
    realm: &Realm,
    bytecode: &Bytecode,
    object: &Value,
    site: &NamedGetSite,
    dst: &mut Value,
) -> bool {
    match object {
        Value::Object(receiver)
            if !receiver.is_typed_array_exotic()
                && !crate::symbol::is_symbol_primitive(receiver) =>
        {
            site.cache.get_hot_own_shared_into(
                realm.atoms(),
                Some(bytecode),
                Some(site.name),
                receiver,
                dst,
            )
        }
        Value::Array(_) | Value::Function(_) | Value::Map(_) | Value::Set(_) => {
            if let Some(value) = site.cache.get_value(object, None) {
                store_slot(dst, value);
                true
            } else {
                false
            }
        }
        Value::String(_) if site.is_non_index => {
            let Some(proto) = realm.string_prototype_ref() else {
                return false;
            };
            if let Some(value) = site.cache.get(proto) {
                store_slot(dst, value);
                true
            } else {
                false
            }
        }
        _ => false,
    }
}

#[inline(always)]
fn fast_get_named_method_value(
    realm: &Realm,
    object: &Value,
    site: &NamedGetSite,
) -> Option<Value> {
    match object {
        Value::Object(receiver)
            if !receiver.is_typed_array_exotic()
                && !crate::symbol::is_symbol_primitive(receiver) =>
        {
            site.cache.get(receiver)
        }
        Value::Array(_) | Value::Function(_) | Value::Map(_) | Value::Set(_) => {
            site.cache.get_value(object, None)
        }
        Value::String(_) if site.is_non_index => {
            let proto = realm.string_prototype_ref()?;
            site.cache.get(proto)
        }
        _ => None,
    }
}

#[inline(always)]
fn realm_array_has_no_index_hazard(realm: &Realm, elements: &crate::ArrayRef) -> bool {
    let (Some(array_prototype), Some(object_prototype)) =
        (realm.array_prototype_ref(), realm.object_prototype_ref())
    else {
        return false;
    };
    elements.uses_prototype_object(array_prototype)
        && matches!(
            array_prototype.prototype_slot(),
            Some(crate::Prototype::Object(ref prototype))
                if prototype.ptr_eq(object_prototype)
        )
        && object_prototype.prototype_slot().is_none()
        && !array_prototype.has_own_index_property()
        && !object_prototype.has_own_index_property()
}

/// Tier B out-of-line handler for `SetPropNamed` (ordinary + fused `this`/local
/// receiver and value variants).
#[inline(never)]
pub(super) fn try_fast_set_named(
    regs: &mut [Value],
    active: &ActiveFrameCache,
    meta: &FrameMeta<'_>,
    inst: RegInst,
    site: &NamedSetSite,
) -> bool {
    let Some(cache) = site.cache.as_ref() else {
        return false;
    };
    let dst = inst.a;
    let obj_reg = inst.b;
    let val_reg = inst.c;
    let flags = inst.flags;
    let discard_res = (flags & 0x80) != 0;
    if (flags & 0x0e) != 0 {
        return try_fast_set_named_fused(
            regs, active, meta, dst, obj_reg, val_reg, site, cache, flags,
        );
    }
    if meta.is_global_object(&regs[obj_reg as usize]) {
        return false;
    }
    if discard_res && obj_reg < val_reg {
        let (head, tail) = regs.split_at_mut(val_reg as usize);
        let Some(receiver) = head[obj_reg as usize].as_ordinary_object() else {
            return false;
        };
        let value = std::mem::replace(&mut tail[0], Value::Undefined);
        match cache.write_owned_in_domain(meta.realm.atoms(), receiver, value) {
            Ok(OwnDataPropertyWrite::Written) => {
                clear_slot(&mut head[obj_reg as usize]);
                return true;
            }
            Ok(_) => unreachable!("write_owned only returns Written"),
            Err(restored) => {
                tail[0] = restored;
                return false;
            }
        }
    }
    if let Some(receiver) = regs[obj_reg as usize].as_ordinary_object()
        && let Some(OwnDataPropertyWrite::Written) =
            cache.write_in_domain(meta.realm.atoms(), receiver, &regs[val_reg as usize])
    {
        let value = std::mem::replace(&mut regs[val_reg as usize], Value::Undefined);
        if dst != obj_reg {
            clear_slot(&mut regs[obj_reg as usize]);
        }
        store_slot(&mut regs[dst as usize], value);
        return true;
    }
    false
}

#[allow(clippy::too_many_arguments)]
#[inline(never)]
fn try_fast_set_named_fused(
    regs: &mut [Value],
    active: &ActiveFrameCache,
    meta: &FrameMeta<'_>,
    dst: u16,
    obj_reg: u16,
    val_reg: u16,
    site: &NamedSetSite,
    cache: &crate::bytecode::ir::NamedPropertyCache,
    flags: u8,
) -> bool {
    let _ = site;
    let obj_is_local = (flags & 0x02) != 0;
    let obj_is_this = (flags & 0x04) != 0;
    let val_is_local = (flags & 0x08) != 0;
    let discard_res = (flags & 0x80) != 0;
    if val_is_local && (val_reg >= 128 || (active.fast_read_locals & (1_u128 << val_reg)) == 0) {
        return false;
    }
    if obj_is_this {
        if meta.direct_eval_with_stack() {
            return false;
        }
        let Some(receiver_val) = meta.initialized_receiver() else {
            return false;
        };
        let Some(receiver) = receiver_val.as_ordinary_object() else {
            return false;
        };
        if meta.realm.is_global_object(receiver) {
            return false;
        }
        let receiver = receiver.clone();
        if discard_res && !val_is_local {
            let value = std::mem::replace(&mut regs[val_reg as usize], Value::Undefined);
            match cache.write_owned_in_domain(meta.realm.atoms(), &receiver, value) {
                Ok(OwnDataPropertyWrite::Written) => return true,
                Ok(_) => unreachable!("write_owned only returns Written"),
                Err(restored) => {
                    regs[val_reg as usize] = restored;
                    return false;
                }
            }
        }
        if let Some(OwnDataPropertyWrite::Written) =
            cache.write_in_domain(meta.realm.atoms(), &receiver, &regs[val_reg as usize])
        {
            if !discard_res {
                let out = if val_is_local {
                    crate::bytecode::vm_bindings::clone_local_value(&regs[val_reg as usize])
                } else {
                    std::mem::replace(&mut regs[val_reg as usize], Value::Undefined)
                };
                store_slot(&mut regs[dst as usize], out);
            } else if !val_is_local {
                clear_slot(&mut regs[val_reg as usize]);
            }
            return true;
        }
        return false;
    }
    if obj_is_local && (obj_reg >= 128 || (active.fast_read_locals & (1_u128 << obj_reg)) == 0) {
        return false;
    }
    if meta.is_global_object(&regs[obj_reg as usize]) {
        return false;
    }
    if discard_res && !val_is_local && obj_reg < val_reg {
        let (head, tail) = regs.split_at_mut(val_reg as usize);
        let Some(receiver) = head[obj_reg as usize].as_ordinary_object() else {
            return false;
        };
        let value = std::mem::replace(&mut tail[0], Value::Undefined);
        match cache.write_owned_in_domain(meta.realm.atoms(), receiver, value) {
            Ok(OwnDataPropertyWrite::Written) => {
                if !obj_is_local {
                    clear_slot(&mut head[obj_reg as usize]);
                }
                return true;
            }
            Ok(_) => unreachable!("write_owned only returns Written"),
            Err(restored) => {
                tail[0] = restored;
                return false;
            }
        }
    }
    if let Some(receiver) = regs[obj_reg as usize].as_ordinary_object()
        && let Some(OwnDataPropertyWrite::Written) =
            cache.write_in_domain(meta.realm.atoms(), receiver, &regs[val_reg as usize])
    {
        if discard_res {
            if !val_is_local {
                clear_slot(&mut regs[val_reg as usize]);
            }
            if !obj_is_local {
                clear_slot(&mut regs[obj_reg as usize]);
            }
        } else {
            let out = if val_is_local {
                crate::bytecode::vm_bindings::clone_local_value(&regs[val_reg as usize])
            } else {
                std::mem::replace(&mut regs[val_reg as usize], Value::Undefined)
            };
            if !obj_is_local && dst != obj_reg {
                clear_slot(&mut regs[obj_reg as usize]);
            }
            store_slot(&mut regs[dst as usize], out);
        }
        return true;
    }
    false
}

#[allow(clippy::too_many_arguments)]
#[inline(never)]
pub(super) fn try_fast_set_index(
    regs: &mut [Value],
    active: &ActiveFrameCache,
    meta: &FrameMeta<'_>,
    dst: u16,
    obj_reg: u16,
    val_reg: u16,
    index: usize,
    flags: u8,
) -> bool {
    if index >= crate::value::MAX_DENSE_STORAGE_LENGTH {
        return false;
    }
    let obj_is_local = (flags & FLAG_SET_NAMED_OBJ_LOCAL) != 0;
    let obj_is_this = (flags & FLAG_SET_NAMED_OBJ_THIS) != 0;
    let val_is_local = (flags & FLAG_SET_NAMED_VAL_LOCAL) != 0;
    let discard_res = (flags & FLAG_SET_DISCARD) != 0;
    if obj_is_local && (obj_reg >= 128 || (active.fast_read_locals & (1_u128 << obj_reg)) == 0) {
        return false;
    }
    if val_is_local && (val_reg >= 128 || (active.fast_read_locals & (1_u128 << val_reg)) == 0) {
        return false;
    }
    if obj_is_this {
        if meta.direct_eval_with_stack() {
            return false;
        }
        let Some(receiver) = meta.initialized_receiver() else {
            return false;
        };
        return match receiver {
            Value::Array(elements)
                if elements.try_overwrite_dense_index(index, &regs[val_reg as usize]) =>
            {
                if discard_res {
                    if !val_is_local {
                        clear_slot(&mut regs[val_reg as usize]);
                    }
                } else {
                    let out = if val_is_local {
                        crate::bytecode::vm_bindings::clone_local_value(&regs[val_reg as usize])
                    } else {
                        std::mem::replace(&mut regs[val_reg as usize], Value::Undefined)
                    };
                    store_slot(&mut regs[dst as usize], out);
                }
                true
            }
            _ => false,
        };
    }
    let realm = meta.realm;
    if discard_res && !val_is_local && obj_reg < val_reg {
        let (head, tail) = regs.split_at_mut(val_reg as usize);
        if let Value::Array(elements) = &head[obj_reg as usize] {
            let value = std::mem::replace(&mut tail[0], Value::Undefined);
            match elements.try_overwrite_dense_index_owned(index, value) {
                Ok(()) => {
                    if !obj_is_local {
                        clear_slot(&mut head[obj_reg as usize]);
                    }
                    return true;
                }
                Err(restored) => {
                    tail[0] = restored;
                }
            }
        }
    }
    match &regs[obj_reg as usize] {
        Value::Array(elements) => {
            if elements.try_overwrite_dense_index(index, &regs[val_reg as usize]) {
                if discard_res {
                    if !val_is_local {
                        clear_slot(&mut regs[val_reg as usize]);
                    }
                    if !obj_is_local {
                        clear_slot(&mut regs[obj_reg as usize]);
                    }
                } else {
                    let out = if val_is_local {
                        crate::bytecode::vm_bindings::clone_local_value(&regs[val_reg as usize])
                    } else {
                        std::mem::replace(&mut regs[val_reg as usize], Value::Undefined)
                    };
                    if !obj_is_local && dst != obj_reg {
                        clear_slot(&mut regs[obj_reg as usize]);
                    }
                    store_slot(&mut regs[dst as usize], out);
                }
                return true;
            }
            if elements.dense_index_store_eligible(index)
                && realm_array_has_no_index_hazard(realm, elements)
            {
                let elements = elements.clone();
                if discard_res {
                    let value = if val_is_local {
                        crate::bytecode::vm_bindings::clone_local_value(&regs[val_reg as usize])
                    } else {
                        std::mem::replace(&mut regs[val_reg as usize], Value::Undefined)
                    };
                    let stored = elements.set(index, value);
                    debug_assert!(
                        stored,
                        "dense_index_store_eligible admitted a rejected index write"
                    );
                    if !obj_is_local {
                        clear_slot(&mut regs[obj_reg as usize]);
                    }
                } else {
                    let out = if val_is_local {
                        crate::bytecode::vm_bindings::clone_local_value(&regs[val_reg as usize])
                    } else {
                        std::mem::replace(&mut regs[val_reg as usize], Value::Undefined)
                    };
                    let stored =
                        elements.set(index, crate::bytecode::frame_bank::clone_value_fast(&out));
                    debug_assert!(
                        stored,
                        "dense_index_store_eligible admitted a rejected index write"
                    );
                    if !obj_is_local && dst != obj_reg {
                        clear_slot(&mut regs[obj_reg as usize]);
                    }
                    store_slot(&mut regs[dst as usize], out);
                }
                return true;
            }
            false
        }
        Value::Object(object) if object.is_typed_array_exotic() => {
            try_fast_set_typed_array_index(regs, dst, obj_reg, val_reg, index, flags)
        }
        _ => false,
    }
}

#[inline(never)]
fn try_fast_set_typed_array_index(
    regs: &mut [Value],
    dst: u16,
    obj_reg: u16,
    val_reg: u16,
    index: usize,
    flags: u8,
) -> bool {
    let Value::Object(object) = &regs[obj_reg as usize] else {
        return false;
    };
    if crate::typed_array::try_set_integer_indexed_primitive_element(
        object,
        index,
        &regs[val_reg as usize],
    ) == Some(true)
    {
        let obj_is_local = (flags & FLAG_SET_NAMED_OBJ_LOCAL) != 0;
        let val_is_local = (flags & FLAG_SET_NAMED_VAL_LOCAL) != 0;
        let discard_res = (flags & FLAG_SET_DISCARD) != 0;
        if discard_res {
            if !val_is_local {
                clear_slot(&mut regs[val_reg as usize]);
            }
            if !obj_is_local {
                clear_slot(&mut regs[obj_reg as usize]);
            }
        } else {
            let out = if val_is_local {
                crate::bytecode::vm_bindings::clone_local_value(&regs[val_reg as usize])
            } else {
                std::mem::replace(&mut regs[val_reg as usize], Value::Undefined)
            };
            if !obj_is_local && dst != obj_reg {
                clear_slot(&mut regs[obj_reg as usize]);
            }
            store_slot(&mut regs[dst as usize], out);
        }
        return true;
    }
    false
}

#[allow(clippy::too_many_arguments)]
#[inline(never)]
pub(super) fn try_fast_set_prop(
    regs: &mut [Value],
    active: &ActiveFrameCache,
    realm: &Realm,
    dst: u16,
    key_or_zero: u16,
    val_reg: u16,
    imm: u32,
    flags: u8,
) -> bool {
    let obj_is_local = (flags & FLAG_SET_OBJ_LOCAL) != 0;
    let key_is_local = (flags & FLAG_SET_KEY_LOCAL) != 0;
    let val_is_local = (flags & FLAG_SET_VAL_LOCAL) != 0;
    let discard_res = (flags & FLAG_SET_DISCARD) != 0;
    let obj_reg = if obj_is_local {
        let o = (imm & 0xffff) as u16;
        if o >= 128 || (active.fast_read_locals & (1_u128 << o)) == 0 {
            return false;
        }
        o
    } else {
        dst
    };
    let key_reg = if key_is_local {
        let k = (imm >> 16) as u16;
        if k >= 128 || (active.fast_read_locals & (1_u128 << k)) == 0 {
            return false;
        }
        k
    } else {
        key_or_zero
    };
    if val_is_local && (val_reg >= 128 || (active.fast_read_locals & (1_u128 << val_reg)) == 0) {
        return false;
    }
    let Value::Number(number) = &regs[key_reg as usize] else {
        return false;
    };
    let Some(index) = array_index_from_number(*number) else {
        return false;
    };
    if index >= crate::value::MAX_DENSE_STORAGE_LENGTH {
        return false;
    }
    if discard_res && !val_is_local && obj_reg < val_reg {
        let (head, tail) = regs.split_at_mut(val_reg as usize);
        if let Value::Array(elements) = &head[obj_reg as usize] {
            let value = std::mem::replace(&mut tail[0], Value::Undefined);
            match elements.try_overwrite_dense_index_owned(index, value) {
                Ok(()) => {
                    if !obj_is_local {
                        clear_slot(&mut head[obj_reg as usize]);
                    }
                    if !key_is_local {
                        clear_primitive_slot(&mut regs[key_reg as usize]);
                    }
                    return true;
                }
                Err(restored) => {
                    tail[0] = restored;
                }
            }
        }
    }
    match &regs[obj_reg as usize] {
        Value::Array(elements) => {
            if elements.try_overwrite_dense_index(index, &regs[val_reg as usize]) {
                if discard_res {
                    if !val_is_local {
                        clear_slot(&mut regs[val_reg as usize]);
                    }
                    if !key_is_local {
                        clear_primitive_slot(&mut regs[key_reg as usize]);
                    }
                    if !obj_is_local {
                        clear_slot(&mut regs[obj_reg as usize]);
                    }
                } else {
                    let out = if val_is_local {
                        crate::bytecode::vm_bindings::clone_local_value(&regs[val_reg as usize])
                    } else {
                        std::mem::replace(&mut regs[val_reg as usize], Value::Undefined)
                    };
                    if !key_is_local {
                        clear_primitive_slot(&mut regs[key_reg as usize]);
                    }
                    if !obj_is_local && dst != obj_reg {
                        clear_slot(&mut regs[obj_reg as usize]);
                    }
                    store_slot(&mut regs[dst as usize], out);
                }
                return true;
            }
            if elements.dense_index_store_eligible(index)
                && realm_array_has_no_index_hazard(realm, elements)
            {
                let elements = elements.clone();
                if discard_res {
                    let value = if val_is_local {
                        crate::bytecode::vm_bindings::clone_local_value(&regs[val_reg as usize])
                    } else {
                        std::mem::replace(&mut regs[val_reg as usize], Value::Undefined)
                    };
                    let stored = elements.set(index, value);
                    debug_assert!(
                        stored,
                        "dense_index_store_eligible admitted a rejected index write"
                    );
                    if !key_is_local {
                        clear_primitive_slot(&mut regs[key_reg as usize]);
                    }
                    if !obj_is_local {
                        clear_slot(&mut regs[obj_reg as usize]);
                    }
                } else {
                    let out = if val_is_local {
                        crate::bytecode::vm_bindings::clone_local_value(&regs[val_reg as usize])
                    } else {
                        std::mem::replace(&mut regs[val_reg as usize], Value::Undefined)
                    };
                    let stored =
                        elements.set(index, crate::bytecode::frame_bank::clone_value_fast(&out));
                    debug_assert!(
                        stored,
                        "dense_index_store_eligible admitted a rejected index write"
                    );
                    if !key_is_local {
                        clear_primitive_slot(&mut regs[key_reg as usize]);
                    }
                    if !obj_is_local && dst != obj_reg {
                        clear_slot(&mut regs[obj_reg as usize]);
                    }
                    store_slot(&mut regs[dst as usize], out);
                }
                return true;
            }
            false
        }
        Value::Object(object) if object.is_typed_array_exotic() => {
            try_fast_set_typed_array_prop(regs, dst, obj_reg, key_reg, val_reg, index, flags)
        }
        _ => false,
    }
}

#[allow(clippy::too_many_arguments)]
#[inline(never)]
fn try_fast_set_typed_array_prop(
    regs: &mut [Value],
    dst: u16,
    obj_reg: u16,
    key_reg: u16,
    val_reg: u16,
    index: usize,
    flags: u8,
) -> bool {
    let Value::Object(object) = &regs[obj_reg as usize] else {
        return false;
    };
    if crate::typed_array::try_set_integer_indexed_primitive_element(
        object,
        index,
        &regs[val_reg as usize],
    ) == Some(true)
    {
        let obj_is_local = (flags & FLAG_SET_OBJ_LOCAL) != 0;
        let key_is_local = (flags & FLAG_SET_KEY_LOCAL) != 0;
        let val_is_local = (flags & FLAG_SET_VAL_LOCAL) != 0;
        let discard_res = (flags & FLAG_SET_DISCARD) != 0;
        if discard_res {
            if !val_is_local {
                clear_slot(&mut regs[val_reg as usize]);
            }
            if !key_is_local {
                clear_primitive_slot(&mut regs[key_reg as usize]);
            }
            if !obj_is_local {
                clear_slot(&mut regs[obj_reg as usize]);
            }
        } else {
            let out = if val_is_local {
                crate::bytecode::vm_bindings::clone_local_value(&regs[val_reg as usize])
            } else {
                std::mem::replace(&mut regs[val_reg as usize], Value::Undefined)
            };
            if !key_is_local {
                clear_primitive_slot(&mut regs[key_reg as usize]);
            }
            if !obj_is_local && dst != obj_reg {
                clear_slot(&mut regs[obj_reg as usize]);
            }
            store_slot(&mut regs[dst as usize], out);
        }
        return true;
    }
    false
}

#[inline(never)]
pub(super) fn try_fast_get_index(
    regs: &mut [Value],
    active: &ActiveFrameCache,
    dst: u16,
    obj_reg: u16,
    local_slot_reg: u16,
    index: usize,
    flags: u8,
) -> bool {
    if index >= crate::value::MAX_DENSE_STORAGE_LENGTH {
        return false;
    }
    let assign_dst = (flags & FLAG_DST_ASSIGN_LOCAL) != 0;
    if assign_dst && (dst >= 128 || (active.fast_assign_locals & (1_u128 << dst)) == 0) {
        return false;
    }
    if local_slot_reg != NO_REG {
        let slot = local_slot_reg as usize;
        if slot >= 128 || (active.fast_read_locals & (1_u128 << slot)) == 0 {
            return false;
        }
        let value = match &regs[slot] {
            Value::Array(elements) => elements.direct_dense_index_value(index),
            Value::Object(object) if crate::typed_array::is_typed_array_object(object) => {
                Some(crate::typed_array::integer_indexed_value(object, index))
            }
            Value::String(text) => text
                .unit_at(index)
                .map(|u| Value::String(crate::JsString::from_code_unit(u))),
            _ => None,
        };
        if let Some(value) = value {
            if assign_dst {
                crate::diagnostics::count!(authoritative_assign_local_hits);
            }
            store_slot(&mut regs[dst as usize], value);
            return true;
        }
        return false;
    }
    let value = match &regs[obj_reg as usize] {
        Value::Array(elements) => elements.direct_dense_index_value(index),
        Value::Object(object) if crate::typed_array::is_typed_array_object(object) => {
            Some(crate::typed_array::integer_indexed_value(object, index))
        }
        Value::String(text) => text
            .unit_at(index)
            .map(|u| Value::String(crate::JsString::from_code_unit(u))),
        _ => None,
    };
    if let Some(value) = value {
        if dst != obj_reg {
            clear_slot(&mut regs[obj_reg as usize]);
        }
        if assign_dst {
            crate::diagnostics::count!(authoritative_assign_local_hits);
        }
        store_slot(&mut regs[dst as usize], value);
        return true;
    }
    false
}

#[inline(never)]
pub(super) fn try_fast_get_prop(
    regs: &mut [Value],
    active: &ActiveFrameCache,
    dst: u16,
    obj_reg: u16,
    key_reg: u16,
    flags: u8,
) -> bool {
    let obj_is_local = (flags & 0x01) != 0;
    let key_is_local = (flags & 0x02) != 0;
    let assign_dst = (flags & 0x80) != 0;
    if assign_dst && (dst >= 128 || (active.fast_assign_locals & (1_u128 << dst)) == 0) {
        return false;
    }
    if key_is_local && (key_reg >= 128 || (active.fast_read_locals & (1_u128 << key_reg)) == 0) {
        return false;
    }
    if obj_is_local && (obj_reg >= 128 || (active.fast_read_locals & (1_u128 << obj_reg)) == 0) {
        return false;
    }
    let value = match &regs[key_reg as usize] {
        Value::Number(number) => {
            let Some(index) = array_index_from_number(*number) else {
                return false;
            };
            if index >= crate::value::MAX_DENSE_STORAGE_LENGTH {
                return false;
            }
            match &regs[obj_reg as usize] {
                Value::Array(elements) => elements.direct_dense_index_value(index),
                Value::Object(object) if crate::typed_array::is_typed_array_object(object) => {
                    Some(crate::typed_array::integer_indexed_value(object, index))
                }
                Value::String(text) => text
                    .unit_at(index)
                    .map(|u| Value::String(crate::JsString::from_code_unit(u))),
                _ => None,
            }
        }
        Value::String(name) => match &regs[obj_reg as usize] {
            Value::Object(receiver)
                if !crate::symbol::is_symbol_primitive(receiver)
                    && !receiver.is_typed_array_exotic() =>
            {
                match receiver.own_data_property_read_string(name) {
                    crate::value::OwnDataPropertyRead::Data(value) => Some(value),
                    crate::value::OwnDataPropertyRead::Missing
                        if receiver.prototype_slot().is_none() =>
                    {
                        Some(Value::Undefined)
                    }
                    _ => None,
                }
            }
            _ => None,
        },
        _ => None,
    };
    if let Some(value) = value {
        if !key_is_local && dst != key_reg {
            clear_slot(&mut regs[key_reg as usize]);
        }
        if !obj_is_local && dst != obj_reg {
            clear_slot(&mut regs[obj_reg as usize]);
        }
        if assign_dst {
            crate::diagnostics::count!(authoritative_assign_local_hits);
        }
        store_slot(&mut regs[dst as usize], value);
        return true;
    }
    false
}

#[inline(never)]
fn fast_get_named_non_object_into(
    realm: &Realm,
    object: &Value,
    site: &NamedGetSite,
    dst: &mut Value,
) -> bool {
    let value = match object {
        Value::Array(_) | Value::Function(_) | Value::Map(_) | Value::Set(_) => {
            site.cache.get_value(object, None)
        }
        Value::String(_) if site.is_non_index => realm
            .string_prototype_ref()
            .and_then(|proto| site.cache.get(proto)),
        _ => None,
    };
    if let Some(value) = value {
        store_slot(dst, value);
        true
    } else {
        false
    }
}
