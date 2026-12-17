//! Callback-free inline and Tier B named/computed property IC fast paths for
//! `Vm::dispatch`.
//!
//! All helpers accept `regs: &mut [Value]`, `active: &ActiveFrameCache`, and
//! read-only `&FrameMeta` so `regs` and `code` never escape into a stack struct.

use super::inline_data::{FrameMeta, with_captured_local_ref};
use super::unchecked::{
    GetIndexTarget, GetNamedInst, GetNamedTarget, OpInst, Reg, RegWindow, VerifiedTables,
};
use super::*;
use crate::bytecode::frame_bank::{
    clear_slot, clear_slot_cold, copy_value_into_slot, store_number_slot, store_slot,
};
use crate::bytecode::reg_code::{
    FLAG_DST_ASSIGN_LOCAL, FLAG_GET_NAMED_STATIC, FLAG_GET_PROP_STATIC, FLAG_SET_DISCARD,
    FLAG_SET_KEY_LOCAL, FLAG_SET_NAMED_OBJ_LOCAL, FLAG_SET_NAMED_OBJ_THIS, FLAG_SET_NAMED_STATIC,
    FLAG_SET_NAMED_VAL_LOCAL, FLAG_SET_OBJ_LOCAL, FLAG_SET_PROP_STATIC, FLAG_SET_VAL_LOCAL,
    NamedGetSite,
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

#[inline(never)]
fn try_fast_get_named_same_reg_slow(
    slot: &mut Value,
    meta: FrameMeta<'_>,
    site: &NamedGetSite,
) -> bool {
    if site.is_length {
        let len = if let Some(array) = slot.as_array() {
            Some(array.len() as f64)
        } else {
            slot.as_js_string().map(|text| text.len_units() as f64)
        };
        if let Some(len) = len {
            store_number_slot(slot, len);
            return true;
        }
    }
    let mut out = Value::undefined();
    if fast_get_named_hot_into(
        meta.realm(),
        meta.domain(),
        meta.bytecode(),
        slot,
        site,
        &mut out,
    ) {
        store_slot(slot, out);
        return true;
    }
    false
}

/// Outlined `dst == obj_reg` handler checking monomorphic own-shared object hits first.
// SAFETY: `.qjs_hot.*` is an executable text section merged into `.text.qjs_hot`.
#[cfg_attr(
    all(target_os = "linux", not(debug_assertions), not(test)),
    allow(unsafe_code),
    unsafe(link_section = ".qjs_hot.240_get_named_same_reg")
)]
#[inline(never)]
fn try_fast_get_named_same_reg(slot: &mut Value, meta: FrameMeta<'_>, site: &NamedGetSite) -> bool {
    if let crate::ValueView::Object(receiver) = slot.view()
        && !receiver.blocks_inline_object_read()
    {
        let mut out = Value::undefined();
        if site.cache.get_hot_own_shared_into(
            meta.domain(),
            Some(meta.bytecode()),
            Some(site.name),
            receiver,
            &mut out,
        ) {
            store_slot(slot, out);
            return true;
        }
        return false;
    }
    try_fast_get_named_same_reg_slow(slot, meta, site)
}

#[cold]
#[inline(never)]
fn try_fast_get_named_captured_local(
    regs: &mut [Value],
    active: &ActiveFrameCache,
    meta: FrameMeta<'_>,
    dst: usize,
    slot: usize,
    assign_dst: bool,
    site: &NamedGetSite,
) -> bool {
    if (64..128).contains(&slot) && (active.fast_read_locals & (1_u128 << slot)) != 0 {
        let hit = if slot == dst {
            try_fast_get_named_same_reg(&mut regs[dst], meta, site)
        } else {
            let (obj_ref, dst_slot) = regs_src_dst_mut(regs, slot, dst);
            let mut hit = false;
            if site.is_length {
                let len = if let Some(array) = obj_ref.as_array() {
                    Some(array.len())
                } else {
                    obj_ref.as_js_string().map(crate::JsString::len_units)
                };
                if let Some(len) = len {
                    store_number_slot(dst_slot, len as f64);
                    hit = true;
                }
            }
            if !hit {
                hit = fast_get_named_hot_into(
                    meta.realm(),
                    meta.domain(),
                    meta.bytecode(),
                    obj_ref,
                    site,
                    dst_slot,
                );
            }
            hit
        };
        if hit && assign_dst {
            crate::diagnostics::count!(authoritative_assign_local_hits);
        }
        return hit;
    }
    let Some(out) = with_captured_local_ref(active, meta, slot, |obj_ref| {
        if site.is_length {
            if let Some(array) = obj_ref.as_array() {
                return Some(Value::number(array.len() as f64));
            }
            if let Some(text) = obj_ref.as_js_string() {
                return Some(Value::number(text.len_units() as f64));
            }
        }
        let mut out = Value::undefined();
        fast_get_named_hot_into(
            meta.realm(),
            meta.domain(),
            meta.bytecode(),
            obj_ref,
            site,
            &mut out,
        )
        .then_some(out)
    }) else {
        return false;
    };
    store_slot(&mut regs[dst], out);
    if assign_dst {
        crate::diagnostics::count!(authoritative_assign_local_hits);
    }
    true
}

/// Single shared inline named-read fast path used by `GetPropNamed` and
/// `GetThisPropNamed`. Resolves `(obj_ref, dst_slot)` in the caller (outlining
/// `src == dst` to `try_fast_get_named_same_reg`), keeps `.length` and
/// monomorphic own-shared `ObjectRef` hits inline with a tail-merged
/// `store_slot`, and calls `CacheData::get_slow_into` /
/// `fast_get_named_non_object_into` directly with at most 6 register arguments
/// and zero stack spills.
#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
pub(super) fn try_fast_get_named_op<'s, const SLOW: bool>(
    regs: &mut RegWindow<'s, '_>,
    tables: &VerifiedTables<'s, '_>,
    active: &ActiveFrameCache,
    meta: FrameMeta<'_>,
    domain: &crate::property::atom::AtomDomain,
    inst: GetNamedInst<'s, '_>,
    site: &NamedGetSite,
) -> bool {
    use crate::bytecode::named_property_cache::MonoOwnSharedGet;

    let dst = inst.reg_a();
    let flags = inst.flags();
    let assign_dst = (flags & FLAG_DST_ASSIGN_LOCAL) != 0;
    let is_static = !SLOW && (flags & FLAG_GET_NAMED_STATIC) != 0;
    if is_static {
        #[cfg(debug_assertions)]
        active.debug_assert_segment_authority_intact();
        if assign_dst {
            debug_assert!(active.debug_fast_assign_slot(dst.idx()));
        }
    } else if assign_dst {
        cold_if_fast::<SLOW>();
        if !active.fast_assign_slot_hot(dst.idx()) {
            return false;
        }
    }
    let clear_reg: Option<Reg<'s>>;
    let (obj_ref, dst_slot): (&Value, &mut Value) = match inst.target() {
        GetNamedTarget::Local(slot) => {
            if is_static {
                debug_assert!(active.debug_fast_read_slot(slot.idx()));
            } else {
                cold_if_fast::<SLOW>();
                if !active.fast_read_slot_hot(slot.idx()) {
                    return try_fast_get_named_captured_local(
                        regs.as_slice_mut(tables),
                        active,
                        meta,
                        dst.idx(),
                        slot.idx(),
                        assign_dst,
                        site,
                    );
                }
            }
            let Some(pair) = regs.get_src_dst_mut(slot, dst) else {
                let hit = try_fast_get_named_same_reg(regs.get_mut(dst), meta, site);
                if hit && assign_dst {
                    crate::diagnostics::count!(authoritative_assign_local_hits);
                }
                return hit;
            };
            clear_reg = None;
            pair
        }
        GetNamedTarget::Obj(obj_reg) => {
            let Some(pair) = regs.get_src_dst_mut(obj_reg, dst) else {
                let hit = try_fast_get_named_same_reg(regs.get_mut(dst), meta, site);
                if hit && assign_dst {
                    crate::diagnostics::count!(authoritative_assign_local_hits);
                }
                return hit;
            };
            clear_reg = Some(obj_reg);
            pair
        }
        GetNamedTarget::This => {
            // Promoted `globalThis` already carries `flags::GLOBAL_PROMOTED`,
            // so `receiver.blocks_inline_object_props()` below declines it
            // without widening the per-read `header_flags` bitmask check.
            if (meta.header_flags() & DIRECT_EVAL_WITH_STACK) != 0 {
                return false;
            }
            let Some(receiver) = meta.initialized_receiver() else {
                return false;
            };
            clear_reg = None;
            (receiver, regs.get_mut(dst))
        }
    };
    let written = 'written: {
        let out = 'hit: {
            if site.is_length {
                if let Some(array) = obj_ref.as_array() {
                    break 'hit Value::number(array.len() as f64);
                }
                if let Some(text) = obj_ref.as_js_string() {
                    break 'hit Value::number(text.len_units() as f64);
                }
            }
            if let Some(receiver) = obj_ref.as_object() {
                if !receiver.blocks_inline_object_read() {
                    match site.cache.get_mono_own_shared(domain, receiver) {
                        MonoOwnSharedGet::Hit(v) => break 'hit v,
                        MonoOwnSharedGet::MonoMiss => return false,
                        MonoOwnSharedGet::NonMono => {
                            break 'written site.cache.get_slow_into(
                                domain,
                                Some(meta.bytecode()),
                                Some(site.name),
                                receiver,
                                dst_slot,
                            );
                        }
                    }
                }
                break 'written crate::bytecode::vm_props::fast_get_named_blocked_object_into(
                    meta.realm(),
                    meta.bytecode(),
                    obj_ref,
                    site,
                    dst_slot,
                );
            }
            if obj_ref.is_heap_value() {
                break 'written fast_get_named_non_object_into(
                    meta.realm(),
                    domain,
                    meta.bytecode(),
                    obj_ref,
                    site,
                    dst_slot,
                );
            }
            return false;
        };
        if let Some(clear_reg) = clear_reg {
            clear_slot_cold(regs.get_mut(clear_reg));
        }
        if assign_dst {
            crate::diagnostics::count!(authoritative_assign_local_hits);
        }
        store_slot(regs.get_mut(dst), out);
        return true;
    };
    if !written {
        return false;
    }
    if let Some(clear_reg) = clear_reg {
        clear_slot_cold(regs.get_mut(clear_reg));
    }
    if assign_dst {
        crate::diagnostics::count!(authoritative_assign_local_hits);
    }
    true
}

#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
pub(super) fn try_fast_get_prop_dense_hot<'s, const SLOW: bool>(
    regs: &mut RegWindow<'s, '_>,
    active: &ActiveFrameCache,
    inst: OpInst<'s, '_, { RegOp::GetProp as u8 }>,
) -> bool {
    let flags = inst.flags();
    let dst = inst.reg_a();
    let obj_reg = inst.reg_b();
    let key_reg = inst.reg_c();
    let obj_is_local = (flags & 0x01) != 0;
    let key_is_local = (flags & 0x02) != 0;
    let assign_dst = (flags & 0x80) != 0;
    let fast_ok = if !SLOW && (flags & FLAG_GET_PROP_STATIC) != 0 {
        #[cfg(debug_assertions)]
        active.debug_assert_segment_authority_intact();
        if obj_is_local {
            debug_assert!(active.debug_fast_read_slot(obj_reg.idx()));
        }
        if key_is_local {
            debug_assert!(active.debug_fast_read_slot(key_reg.idx()));
        }
        if assign_dst {
            debug_assert!(active.debug_fast_assign_slot(dst.idx()));
        }
        true
    } else {
        cold_if_fast::<SLOW>();
        active.fast_read_opt_two_hot(obj_reg.idx(), obj_is_local, key_reg.idx(), key_is_local)
            && (!assign_dst || active.fast_assign_slot_hot(dst.idx()))
    };
    if fast_ok
        && let (Some(elements), Some(number)) =
            (regs.get(obj_reg).as_array(), regs.get(key_reg).as_number())
        && let Some(index) = array_index_from_number(number)
        && let Some(read) = elements.direct_dense_index_fast(index)
    {
        if !obj_is_local && dst != obj_reg {
            clear_slot_cold(regs.get_mut(obj_reg));
        }
        if assign_dst {
            crate::diagnostics::count!(authoritative_assign_local_hits);
        }
        store_slot(regs.get_mut(dst), read);
        return true;
    }
    false
}

#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
pub(super) fn try_fast_set_prop_dense_hot<'s, const SLOW: bool>(
    regs: &mut RegWindow<'s, '_>,
    active: &ActiveFrameCache,
    inst: OpInst<'s, '_, { RegOp::SetProp as u8 }>,
) -> bool {
    let flags = inst.flags();
    if (flags & FLAG_SET_DISCARD) != 0 {
        let obj_is_local = (flags & FLAG_SET_OBJ_LOCAL) != 0;
        let key_is_local = (flags & FLAG_SET_KEY_LOCAL) != 0;
        let val_is_local = (flags & FLAG_SET_VAL_LOCAL) != 0;
        let obj_reg = inst.set_prop_obj_reg();
        let key_reg = inst.set_prop_key_reg();
        let val_reg = inst.reg_c();
        let locals_ok = if !SLOW && (flags & FLAG_SET_PROP_STATIC) != 0 {
            #[cfg(debug_assertions)]
            active.debug_assert_segment_authority_intact();
            if obj_is_local {
                debug_assert!(active.debug_fast_read_slot(obj_reg.idx()));
            }
            if key_is_local {
                debug_assert!(active.debug_fast_read_slot(key_reg.idx()));
            }
            if val_is_local {
                debug_assert!(active.debug_fast_read_slot(val_reg.idx()));
            }
            true
        } else {
            cold_if_fast::<SLOW>();
            active.fast_read_opt_three_hot(
                obj_reg.idx(),
                obj_is_local,
                key_reg.idx(),
                key_is_local,
                val_reg.idx(),
                val_is_local,
            )
        };
        if locals_ok
            && let (Some(elements), Some(number)) =
                (regs.get(obj_reg).as_array(), regs.get(key_reg).as_number())
            && let Some(index) = array_index_from_number(number)
            && elements.try_overwrite_dense_index_fast(index, regs.get(val_reg))
        {
            if !val_is_local {
                clear_slot_cold(regs.get_mut(val_reg));
            }
            if !obj_is_local {
                clear_slot_cold(regs.get_mut(obj_reg));
            }
            return true;
        }
    }
    false
}

#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
pub(super) fn fast_get_named_hot_into(
    realm: &Realm,
    domain: &crate::property::atom::AtomDomain,
    bytecode: &Bytecode,
    object: &Value,
    site: &NamedGetSite,
    dst: &mut Value,
) -> bool {
    match object.view() {
        crate::ValueView::Object(receiver) => {
            if !receiver.blocks_inline_object_read() {
                site.cache.get_hot_own_shared_into(
                    domain,
                    Some(bytecode),
                    Some(site.name),
                    receiver,
                    dst,
                )
            } else {
                crate::bytecode::vm_props::fast_get_named_blocked_object_into(
                    realm, bytecode, object, site, dst,
                )
            }
        }
        crate::ValueView::Array(_)
        | crate::ValueView::Function(_)
        | crate::ValueView::Map(_)
        | crate::ValueView::Set(_)
        | crate::ValueView::String(_) => {
            fast_get_named_non_object_into(realm, domain, bytecode, object, site, dst)
        }
        _ => false,
    }
}

/// Method lookup helper (`this.m(...)`): prototype methods almost always hit a
/// prototype constant or first-holder entry rather than own-shared slots, so
/// keeping this out-of-line avoids tripling inline IC code in `Vm::dispatch`.
// SAFETY: `.qjs_hot.*` is an executable text section merged into `.text.qjs_hot`.
#[cfg_attr(
    all(target_os = "linux", not(debug_assertions), not(test)),
    allow(unsafe_code),
    unsafe(link_section = ".qjs_hot.260_get_this_method_named")
)]
#[inline(never)]
pub(super) fn try_fast_get_this_method_named<'s, 'c>(
    mut regs: RegWindow<'s, '_>,
    frame: super::unchecked::FrameRef<'s, 'c>,
    inst: OpInst<'s, 'c, { RegOp::GetThisMethodNamed as u8 }>,
) -> bool {
    let meta = frame.meta();
    // Promoted `globalThis` already carries `flags::GLOBAL_PROMOTED`, which
    // `fast_get_named_method_into` rejects via `blocks_inline_object_props()`.
    if meta.direct_eval_with_stack() {
        return false;
    }
    let Some(receiver) = meta.initialized_receiver() else {
        return false;
    };
    let tables = frame.tables();
    let regs = regs.as_slice_mut(&tables);
    let site = tables.named_get_site_at(inst.named_get_site_imm());
    let dst = inst.reg_a().idx();
    if fast_get_named_method_into(
        meta.realm(),
        meta.domain(),
        meta.bytecode(),
        receiver,
        site,
        &mut regs[dst + 1],
    ) {
        copy_value_into_slot(&mut regs[dst], receiver);
        return true;
    }
    false
}

#[cold]
#[inline(never)]
fn try_fast_get_method_named_same_reg(
    regs: &mut [Value],
    realm: &Realm,
    domain: &crate::property::atom::AtomDomain,
    bytecode: &Bytecode,
    reg: usize,
    site: &NamedGetSite,
) -> bool {
    let mut out = Value::undefined();
    if fast_get_named_method_into(realm, domain, bytecode, &regs[reg], site, &mut out) {
        store_slot(&mut regs[reg], out);
        return true;
    }
    false
}

#[inline(never)]
fn try_fast_get_method_named_captured(
    regs: &mut [Value],
    active: &ActiveFrameCache,
    meta: FrameMeta<'_>,
    dst_idx: usize,
    slot: usize,
    site: &NamedGetSite,
) -> bool {
    let Some((recv, callee)) = with_captured_local_ref(active, meta, slot, |recv_ref| {
        let mut callee = Value::undefined();
        if fast_get_named_method_into(
            meta.realm(),
            meta.domain(),
            meta.bytecode(),
            recv_ref,
            site,
            &mut callee,
        ) {
            Some((
                crate::bytecode::frame_bank::clone_value_fast(recv_ref),
                callee,
            ))
        } else {
            None
        }
    }) else {
        return false;
    };
    store_slot(&mut regs[dst_idx], recv);
    store_slot(&mut regs[dst_idx + 1], callee);
    true
}

/// Method lookup helper (`obj.m(...)`): keeps prototype-method IC lookup
/// out-of-line in a single helper with one expansion of
/// `fast_get_named_method_into`.
// SAFETY: `.qjs_hot.*` is an executable text section merged into `.text.qjs_hot`.
#[cfg_attr(
    all(target_os = "linux", not(debug_assertions), not(test)),
    allow(unsafe_code),
    unsafe(link_section = ".qjs_hot.250_get_method_named")
)]
#[inline(never)]
pub(super) fn try_fast_get_method_named<'s, 'c>(
    mut regs: RegWindow<'s, '_>,
    frame: super::unchecked::FrameRef<'s, 'c>,
    inst: OpInst<'s, 'c, { RegOp::GetMethodNamed as u8 }>,
) -> bool {
    let tables = frame.tables();
    let regs = regs.as_slice_mut(&tables);
    let active = frame.active_ref().get();
    let meta = frame.meta();
    let site = tables.named_get_site_at(inst.named_get_site_imm());
    let raw = inst.raw();
    let dst_idx = raw.a as usize;
    let recv_reg = raw.b;
    let local_slot_reg = raw.c;
    let (recv_idx, out_idx, copy_recv_to_dst) = if local_slot_reg != NO_REG {
        let slot = local_slot_reg as usize;
        if !active.fast_read_slot_hot(slot) {
            return try_fast_get_method_named_captured(regs, active, meta, dst_idx, slot, site);
        }
        let callee_idx = dst_idx + 1;
        debug_assert_ne!(slot, callee_idx);
        (slot, callee_idx, true)
    } else {
        (recv_reg as usize, dst_idx, false)
    };
    if recv_idx == out_idx {
        return try_fast_get_method_named_same_reg(
            regs,
            meta.realm(),
            meta.domain(),
            meta.bytecode(),
            recv_idx,
            site,
        );
    }
    let (recv_ref, callee_slot) = regs_src_dst_mut(regs, recv_idx, out_idx);
    if fast_get_named_method_into(
        meta.realm(),
        meta.domain(),
        meta.bytecode(),
        recv_ref,
        site,
        callee_slot,
    ) {
        if copy_recv_to_dst && dst_idx != recv_idx {
            crate::bytecode::frame_bank::copy_reg_slot_fast(regs, dst_idx, recv_idx);
        }
        return true;
    }
    false
}

#[inline(always)]
fn fast_get_named_method_into(
    realm: &Realm,
    domain: &crate::property::atom::AtomDomain,
    bytecode: &Bytecode,
    object: &Value,
    site: &NamedGetSite,
    dst: &mut Value,
) -> bool {
    let receiver = match object.view() {
        crate::ValueView::Object(receiver) if !receiver.blocks_inline_object_read() => receiver,
        crate::ValueView::Object(receiver)
            if site.is_non_canonical_numeric
                && receiver.is_typed_array_exotic()
                && !receiver.is_global_promoted() =>
        {
            return site.cache.get_slow_into(
                domain,
                Some(bytecode),
                Some(site.name),
                receiver,
                dst,
            );
        }
        crate::ValueView::String(_) if site.is_non_index => {
            let Some(proto) = realm.string_prototype_ref() else {
                return false;
            };
            proto
        }
        crate::ValueView::Function(func) => {
            return site.cache.get_function_into(func, dst);
        }
        crate::ValueView::Array(_) | crate::ValueView::Map(_) | crate::ValueView::Set(_) => {
            return site.cache.get_value_into(object, dst);
        }
        _ => return false,
    };
    site.cache
        .get_hot_method_into(domain, Some(bytecode), Some(site.name), receiver, dst)
}

#[inline(always)]
fn realm_array_has_no_index_hazard(realm: &Realm, elements: &crate::ArrayRef) -> bool {
    let (Some(array_prototype), Some(object_prototype)) =
        (realm.array_prototype_ref(), realm.object_prototype_ref())
    else {
        return false;
    };
    !array_prototype.has_own_index_property()
        && !object_prototype.has_own_index_property()
        && (elements.has_default_seed_no_own_props(realm)
            || elements.uses_prototype_object(array_prototype))
        && array_prototype.prototype_is_object_ptr(object_prototype)
        && object_prototype.prototype_is_none()
}

#[inline(always)]
fn fast_read_slot_128(active: &ActiveFrameCache, slot: u16) -> bool {
    if slot < 64 {
        ((active.fast_read_locals as u64) & (1_u64 << slot)) != 0
    } else {
        slot < 128 && (((active.fast_read_locals >> 64) as u64) & (1_u64 << (slot - 64))) != 0
    }
}

#[cold]
#[inline(never)]
fn finish_set_named_keep_result(
    regs: &mut [Value],
    dst: u16,
    obj_reg: u16,
    val_reg: u16,
    clear_obj: bool,
    val_is_local: bool,
) {
    let out = if val_is_local {
        crate::bytecode::vm_bindings::clone_local_value(&regs[val_reg as usize])
    } else {
        std::mem::replace(&mut regs[val_reg as usize], Value::undefined())
    };
    if clear_obj && dst != obj_reg {
        clear_slot(&mut regs[obj_reg as usize]);
    }
    store_slot(&mut regs[dst as usize], out);
}

/// Out-of-line 3-GPR helper for `SetPropNamed` with `FLAG_SET_NAMED_OBJ_THIS`
/// (`this.prop = val`), keeping the ordinary `try_fast_set_named` hot path
/// compact by avoiding a second inline `NamedPropertyCache` write expansion.
#[inline(never)]
fn try_fast_set_named_this<'s, 'c, const SLOW: bool>(
    mut regs: RegWindow<'s, '_>,
    frame: super::unchecked::FrameRef<'s, 'c>,
    inst: OpInst<'s, 'c, { RegOp::SetPropNamed as u8 }>,
) -> bool {
    let tables = frame.tables();
    let site = tables.named_set_site_at(inst.named_set_site_imm());
    let Some(cache) = site.cache.as_ref() else {
        return false;
    };
    let meta = frame.meta();
    if (meta.header_flags() & DIRECT_EVAL_WITH_STACK) != 0 {
        return false;
    }
    let Some(receiver_val) = meta.initialized_receiver() else {
        return false;
    };
    let Some(receiver) = receiver_val.as_object() else {
        return false;
    };
    if receiver.blocks_inline_object_write() {
        return false;
    }
    let raw = inst.raw();
    let dst = raw.a;
    let obj_reg = raw.b;
    let val_reg = inst.reg_c().raw_u16();
    let flags = raw.flags;
    let discard_res = (flags & FLAG_SET_DISCARD) != 0;
    let val_is_local = (flags & FLAG_SET_NAMED_VAL_LOCAL) != 0;
    if val_is_local {
        let active = frame.active_ref().get();
        if !SLOW && (flags & FLAG_SET_NAMED_STATIC) != 0 {
            #[cfg(debug_assertions)]
            {
                active.debug_assert_segment_authority_intact();
                debug_assert!(active.debug_fast_read_slot(val_reg as usize));
            }
        } else {
            cold_if_fast::<SLOW>();
            if !fast_read_slot_128(active, val_reg) {
                return false;
            }
        }
    }
    let val_is_heap = regs.get(inst.reg_c()).is_heap_value();
    let regs = regs.as_slice_mut(&tables);
    if discard_res && !val_is_local && val_is_heap {
        let value = std::mem::replace(&mut regs[val_reg as usize], Value::undefined());
        return match cache.write_non_global_owned_in_domain(
            meta.domain(),
            Some(frame.bytecode()),
            Some(site.name),
            receiver,
            value,
        ) {
            Ok(OwnDataPropertyWrite::Written) => true,
            Ok(_) => unreachable!("write_owned only returns Written"),
            Err(restored) => {
                regs[val_reg as usize] = restored;
                false
            }
        };
    }
    let domain = meta.domain();
    let val_ref = &regs[val_reg as usize];
    let written = match cache.try_write_mono_shared(domain, receiver, val_ref) {
        Some(hit) => hit,
        None => cache.write_slow_written_in_domain(
            domain,
            Some(frame.bytecode()),
            Some(site.name),
            receiver,
            val_ref,
        ),
    };
    if written {
        if !discard_res {
            finish_set_named_keep_result(regs, dst, obj_reg, val_reg, false, val_is_local);
        }
        return true;
    }
    false
}

/// Single Tier-B out-of-line handler for `SetPropNamed` (ordinary + fused
/// `this`/local receiver and value variants).
#[inline(never)]
pub(super) fn try_fast_set_named<'s, 'c, const SLOW: bool>(
    mut regs: RegWindow<'s, '_>,
    frame: super::unchecked::FrameRef<'s, 'c>,
    inst: OpInst<'s, 'c, { RegOp::SetPropNamed as u8 }>,
) -> bool {
    let raw = inst.raw();
    let flags = raw.flags;
    if (flags & FLAG_SET_NAMED_OBJ_THIS) != 0 {
        return try_fast_set_named_this::<SLOW>(regs, frame, inst);
    }
    let tables = frame.tables();
    let site = tables.named_set_site_at(inst.named_set_site_imm());
    let Some(cache) = site.cache.as_ref() else {
        return false;
    };
    if !SLOW
        && (flags & (FLAG_SET_NAMED_STATIC | FLAG_SET_DISCARD))
            == (FLAG_SET_NAMED_STATIC | FLAG_SET_DISCARD)
        && let Some(obj_reg_r) = inst.opt_reg_b()
    {
        let val_reg_r = inst.reg_c();
        let obj_is_local = (flags & FLAG_SET_NAMED_OBJ_LOCAL) != 0;
        let val_is_local = (flags & FLAG_SET_NAMED_VAL_LOCAL) != 0;
        #[cfg(debug_assertions)]
        {
            let active = frame.active_ref().get();
            active.debug_assert_segment_authority_intact();
            if val_is_local {
                debug_assert!(active.debug_fast_read_slot(val_reg_r.raw_u16() as usize));
            }
            if obj_is_local {
                debug_assert!(active.debug_fast_read_slot(obj_reg_r.raw_u16() as usize));
            }
        }
        let val_ref = regs.get(val_reg_r);
        if !val_ref.is_heap_value() || val_is_local {
            let Some(receiver) = regs.get(obj_reg_r).as_object() else {
                return false;
            };
            if receiver.blocks_inline_object_write() {
                return false;
            }
            let domain = frame.domain();
            let written = match cache.try_write_mono_shared(domain, receiver, val_ref) {
                Some(hit) => hit,
                None => cache.write_slow_written_in_domain(
                    domain,
                    Some(frame.bytecode()),
                    Some(site.name),
                    receiver,
                    val_ref,
                ),
            };
            if written {
                if !obj_is_local {
                    clear_slot_cold(regs.get_mut(obj_reg_r));
                }
                return true;
            }
            return false;
        }
        if obj_reg_r != val_reg_r {
            let value = std::mem::replace(regs.get_mut(val_reg_r), Value::undefined());
            let Some(receiver) = regs.get(obj_reg_r).as_object() else {
                *regs.get_mut(val_reg_r) = value;
                return false;
            };
            if receiver.blocks_inline_object_write() {
                *regs.get_mut(val_reg_r) = value;
                return false;
            }
            return match cache.write_non_global_owned_in_domain(
                frame.domain(),
                Some(frame.bytecode()),
                Some(site.name),
                receiver,
                value,
            ) {
                Ok(OwnDataPropertyWrite::Written) => {
                    if !obj_is_local {
                        clear_slot_cold(regs.get_mut(obj_reg_r));
                    }
                    true
                }
                Ok(_) => unreachable!("write_owned only returns Written"),
                Err(restored) => {
                    *regs.get_mut(val_reg_r) = restored;
                    false
                }
            };
        }
    }
    try_fast_set_named_general::<SLOW>(regs, frame, inst, site, cache)
}

#[inline(never)]
fn try_fast_set_named_general<'s, 'c, const SLOW: bool>(
    mut regs: RegWindow<'s, '_>,
    frame: super::unchecked::FrameRef<'s, 'c>,
    inst: OpInst<'s, 'c, { RegOp::SetPropNamed as u8 }>,
    site: &crate::bytecode::reg_code::NamedSetSite,
    cache: &crate::bytecode::named_property_cache::CacheData,
) -> bool {
    let tables = frame.tables();
    let active = frame.active_ref().get();
    let meta = frame.meta();
    let raw = inst.raw();
    let flags = raw.flags;
    let dst = raw.a;
    let obj_reg = raw.b;
    let val_reg_r = inst.reg_c();
    let val_reg = val_reg_r.raw_u16();
    let discard_res = (flags & FLAG_SET_DISCARD) != 0;
    let obj_is_local = (flags & FLAG_SET_NAMED_OBJ_LOCAL) != 0;
    let val_is_local = (flags & FLAG_SET_NAMED_VAL_LOCAL) != 0;
    if !SLOW && (flags & FLAG_SET_NAMED_STATIC) != 0 {
        #[cfg(debug_assertions)]
        {
            active.debug_assert_segment_authority_intact();
            if val_is_local {
                debug_assert!(active.debug_fast_read_slot(val_reg as usize));
            }
            if obj_is_local {
                debug_assert!(active.debug_fast_read_slot(obj_reg as usize));
            }
        }
    } else {
        if val_is_local {
            cold_if_fast::<SLOW>();
            if !fast_read_slot_128(active, val_reg) {
                return false;
            }
        }
        if obj_is_local {
            cold_if_fast::<SLOW>();
            if !fast_read_slot_128(active, obj_reg) {
                return try_fast_set_named_captured(
                    regs.as_slice_mut(&tables),
                    active,
                    meta,
                    dst,
                    obj_reg,
                    val_reg,
                    site,
                    cache,
                    flags,
                );
            }
        }
    }
    let val_is_heap = regs.get(val_reg_r).is_heap_value();
    let regs = regs.as_slice_mut(&tables);
    if discard_res && !val_is_local && val_is_heap && obj_reg != val_reg {
        let (obj_ref, val_slot) = regs_src_dst_mut(regs, obj_reg as usize, val_reg as usize);
        let Some(receiver) = obj_ref.as_object() else {
            return false;
        };
        if receiver.blocks_inline_object_write() {
            return false;
        }
        let value = std::mem::replace(val_slot, Value::undefined());
        return match cache.write_non_global_owned_in_domain(
            meta.domain(),
            Some(frame.bytecode()),
            Some(site.name),
            receiver,
            value,
        ) {
            Ok(OwnDataPropertyWrite::Written) => {
                if !obj_is_local {
                    clear_slot_cold(&mut regs[obj_reg as usize]);
                }
                true
            }
            Ok(_) => unreachable!("write_owned only returns Written"),
            Err(restored) => {
                regs[val_reg as usize] = restored;
                false
            }
        };
    }
    let Some(receiver) = regs[obj_reg as usize].as_object() else {
        return false;
    };
    if receiver.blocks_inline_object_write() {
        return false;
    }
    if cache.write_non_global_written_in_domain(
        meta.domain(),
        Some(frame.bytecode()),
        Some(site.name),
        receiver,
        &regs[val_reg as usize],
    ) {
        if discard_res {
            if !val_is_local && val_is_heap {
                clear_slot_cold(&mut regs[val_reg as usize]);
            }
            if !obj_is_local {
                clear_slot_cold(&mut regs[obj_reg as usize]);
            }
        } else {
            finish_set_named_keep_result(regs, dst, obj_reg, val_reg, !obj_is_local, val_is_local);
        }
        return true;
    }
    false
}

// SAFETY: `.qjs_hot.*` is an executable text section merged into `.text.qjs_hot`.
#[cfg_attr(
    all(target_os = "linux", not(debug_assertions), not(test)),
    allow(unsafe_code),
    unsafe(link_section = ".qjs_hot.210_set_index")
)]
#[inline(never)]
pub(super) fn try_fast_set_index<'s, 'c>(
    mut regs: RegWindow<'s, '_>,
    frame: super::unchecked::FrameRef<'s, 'c>,
    inst: OpInst<'s, 'c, { RegOp::SetPropIndex as u8 }>,
) -> bool {
    let raw = inst.raw();
    let index = raw.imm as usize;
    if index >= crate::value::MAX_DENSE_STORAGE_LENGTH {
        return false;
    }
    let tables = frame.tables();
    let regs = regs.as_slice_mut(&tables);
    let active = frame.active_ref().get();
    let meta = frame.meta();
    let dst = raw.a;
    let obj_reg = raw.b;
    let val_reg = raw.c;
    let flags = raw.flags;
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
        return match receiver.view() {
            crate::ValueView::Array(elements)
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
                        std::mem::replace(&mut regs[val_reg as usize], Value::undefined())
                    };
                    store_slot(&mut regs[dst as usize], out);
                }
                true
            }
            _ => false,
        };
    }
    let realm = meta.realm();
    if discard_res && !val_is_local && obj_reg < val_reg {
        let (head, tail) = regs.split_at_mut(val_reg as usize);
        if let Some(elements) = (head[obj_reg as usize]).as_array() {
            let value = std::mem::replace(&mut tail[0], Value::undefined());
            match elements.try_write_or_append_dense_index_owned(index, value, || {
                realm_array_has_no_index_hazard(realm, elements)
            }) {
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
    match (regs[obj_reg as usize]).view() {
        crate::ValueView::Array(elements) => {
            if elements.try_write_or_append_dense_index(index, &regs[val_reg as usize], || {
                realm_array_has_no_index_hazard(realm, elements)
            }) {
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
                        std::mem::replace(&mut regs[val_reg as usize], Value::undefined())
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
                        std::mem::replace(&mut regs[val_reg as usize], Value::undefined())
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
                        std::mem::replace(&mut regs[val_reg as usize], Value::undefined())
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
        crate::ValueView::Object(object) if object.is_typed_array_exotic() => {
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
    let Some(object) = (regs[obj_reg as usize]).as_object() else {
        return false;
    };
    if crate::typed_array::try_set_integer_indexed_primitive_element_fast(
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
                std::mem::replace(&mut regs[val_reg as usize], Value::undefined())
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
#[cold]
#[inline(never)]
fn try_fast_set_named_captured(
    regs: &mut [Value],
    active: &ActiveFrameCache,
    meta: FrameMeta<'_>,
    dst: u16,
    obj_reg: u16,
    val_reg: u16,
    site: &crate::bytecode::reg_code::NamedSetSite,
    cache: &crate::bytecode::named_property_cache::CacheData,
    flags: u8,
) -> bool {
    let val_is_local = (flags & FLAG_SET_NAMED_VAL_LOCAL) != 0;
    let discard_res = (flags & FLAG_SET_DISCARD) != 0;
    let wrote = with_captured_local_ref(active, meta, obj_reg as usize, |obj_val| {
        let receiver = obj_val.as_object()?;
        if receiver.blocks_inline_object_write() {
            return None;
        }
        cache
            .write_non_global_written_in_domain(
                meta.domain(),
                Some(meta.bytecode()),
                Some(site.name),
                receiver,
                &regs[val_reg as usize],
            )
            .then_some(())
    })
    .is_some();
    if !wrote {
        return false;
    }
    if discard_res {
        if !val_is_local {
            clear_slot(&mut regs[val_reg as usize]);
        }
    } else {
        let out = if val_is_local {
            crate::bytecode::vm_bindings::clone_local_value(&regs[val_reg as usize])
        } else {
            std::mem::replace(&mut regs[val_reg as usize], Value::undefined())
        };
        store_slot(&mut regs[dst as usize], out);
    }
    true
}

#[allow(clippy::too_many_arguments)]
#[cold]
#[inline(never)]
fn try_fast_set_prop_captured(
    regs: &mut [Value],
    active: &ActiveFrameCache,
    meta: FrameMeta<'_>,
    dst: u16,
    key_or_zero: u16,
    val_reg: u16,
    imm: u32,
    flags: u8,
) -> bool {
    let realm = meta.realm();
    let key_is_local = (flags & FLAG_SET_KEY_LOCAL) != 0;
    let val_is_local = (flags & FLAG_SET_VAL_LOCAL) != 0;
    let discard_res = (flags & FLAG_SET_DISCARD) != 0;
    let obj_reg = (imm & 0xffff) as u16;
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
    let Some(number) = (regs[key_reg as usize]).as_number() else {
        return false;
    };
    let Some(index) = array_index_from_number(number) else {
        return false;
    };
    if index >= crate::value::MAX_DENSE_STORAGE_LENGTH {
        return false;
    }
    let wrote = with_captured_local_ref(active, meta, obj_reg as usize, |obj_val| {
        match obj_val.view() {
            crate::ValueView::Array(elements) => {
                if elements.try_write_or_append_dense_index(index, &regs[val_reg as usize], || {
                    realm_array_has_no_index_hazard(realm, elements)
                }) {
                    return Some(());
                }
                if elements.dense_index_store_eligible(index)
                    && realm_array_has_no_index_hazard(realm, elements)
                {
                    let stored = elements.set(
                        index,
                        crate::bytecode::frame_bank::clone_value_fast(&regs[val_reg as usize]),
                    );
                    debug_assert!(
                        stored,
                        "dense_index_store_eligible admitted a rejected index write"
                    );
                    return Some(());
                }
                None
            }
            crate::ValueView::Object(object) if object.is_typed_array_exotic() => {
                (crate::typed_array::try_set_integer_indexed_primitive_element(
                    object,
                    index,
                    &regs[val_reg as usize],
                ) == Some(true))
                .then_some(())
            }
            _ => None,
        }
    })
    .is_some();
    if !wrote {
        return false;
    }
    if discard_res {
        if !val_is_local {
            clear_slot(&mut regs[val_reg as usize]);
        }
    } else {
        let out = if val_is_local {
            crate::bytecode::vm_bindings::clone_local_value(&regs[val_reg as usize])
        } else {
            std::mem::replace(&mut regs[val_reg as usize], Value::undefined())
        };
        store_slot(&mut regs[dst as usize], out);
    }
    true
}

#[inline(never)]
pub(super) fn try_fast_set_prop<'s, 'c, const SLOW: bool>(
    mut regs: RegWindow<'s, '_>,
    frame: super::unchecked::FrameRef<'s, 'c>,
    inst: OpInst<'s, 'c, { RegOp::SetProp as u8 }>,
) -> bool {
    let flags = inst.flags();
    let obj_is_local = (flags & FLAG_SET_OBJ_LOCAL) != 0;
    let key_is_local = (flags & FLAG_SET_KEY_LOCAL) != 0;
    let val_is_local = (flags & FLAG_SET_VAL_LOCAL) != 0;
    let discard_res = (flags & FLAG_SET_DISCARD) != 0;
    let obj_reg = inst.set_prop_obj_reg();
    let key_reg = inst.set_prop_key_reg();
    let val_reg = inst.reg_c();
    let active = frame.active_ref().get();
    if !SLOW && (flags & FLAG_SET_PROP_STATIC) != 0 {
        #[cfg(debug_assertions)]
        {
            active.debug_assert_segment_authority_intact();
            if obj_is_local {
                debug_assert!(active.debug_fast_read_slot(obj_reg.idx()));
            }
            if key_is_local {
                debug_assert!(active.debug_fast_read_slot(key_reg.idx()));
            }
            if val_is_local {
                debug_assert!(active.debug_fast_read_slot(val_reg.idx()));
            }
        }
    } else {
        cold_if_fast::<SLOW>();
        if obj_is_local && !fast_read_slot_128(active, obj_reg.raw_u16()) {
            let raw = inst.raw();
            let tables = frame.tables();
            return try_fast_set_prop_captured(
                regs.as_slice_mut(&tables),
                active,
                frame.meta(),
                raw.a,
                raw.b,
                raw.c,
                raw.imm,
                flags,
            );
        }
        if key_is_local && !fast_read_slot_128(active, key_reg.raw_u16()) {
            return false;
        }
        if val_is_local && !fast_read_slot_128(active, val_reg.raw_u16()) {
            return false;
        }
    }
    let Some(number) = regs.get(key_reg).as_number() else {
        return try_fast_set_string_prop(regs, frame, inst);
    };
    let Some(index) = array_index_from_number(number) else {
        return false;
    };
    if index >= crate::value::MAX_DENSE_STORAGE_LENGTH {
        return false;
    }
    if discard_res && let Some(object) = regs.get(obj_reg).as_object() {
        if crate::typed_array::try_set_integer_indexed_primitive_element_fast(
            object,
            index,
            regs.get(val_reg),
        ) == Some(true)
        {
            if !val_is_local && regs.get(val_reg).is_heap_value() {
                clear_slot_cold(regs.get_mut(val_reg));
            }
            if !obj_is_local {
                clear_slot_cold(regs.get_mut(obj_reg));
            }
            return true;
        }
        return false;
    }
    let tables = frame.tables();
    let regs = regs.as_slice_mut(&tables);
    let realm = frame.meta().realm();
    let dst = inst.raw().a;
    let obj_reg = obj_reg.raw_u16();
    let val_reg = val_reg.raw_u16();
    if discard_res && !val_is_local && obj_reg < val_reg {
        let (head, tail) = regs.split_at_mut(val_reg as usize);
        if let Some(elements) = (head[obj_reg as usize]).as_array() {
            let value = std::mem::replace(&mut tail[0], Value::undefined());
            match elements.try_write_or_append_dense_index_owned(index, value, || {
                realm_array_has_no_index_hazard(realm, elements)
            }) {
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
    match (regs[obj_reg as usize]).view() {
        crate::ValueView::Array(elements) => {
            if elements.try_write_or_append_dense_index(index, &regs[val_reg as usize], || {
                realm_array_has_no_index_hazard(realm, elements)
            }) {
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
                        std::mem::replace(&mut regs[val_reg as usize], Value::undefined())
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
                        std::mem::replace(&mut regs[val_reg as usize], Value::undefined())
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
                        std::mem::replace(&mut regs[val_reg as usize], Value::undefined())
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
        crate::ValueView::Object(_) => {
            try_fast_set_typed_array_prop(regs, dst, obj_reg, val_reg, index, flags)
        }
        _ => false,
    }
}

#[cold]
#[inline(never)]
fn try_fast_set_string_prop_create_or_special(
    realm: &Realm,
    object: &crate::ObjectRef,
    key: &crate::JsString,
    value: &Value,
) -> bool {
    if object.is_global_object_flagged() {
        return false;
    }
    match object.write_existing_own_data_property_js(key, value) {
        OwnDataPropertyWrite::Written => return true,
        OwnDataPropertyWrite::ReadOnly => return false,
        OwnDataPropertyWrite::NeedsSlowPath => {}
    }
    let lease = key.intern_property_key_lease(realm.atoms());
    matches!(
        object
            .write_or_create_computed_data_key(&lease, value)
            .result,
        OwnDataPropertyWrite::Written
    )
}

#[inline(never)]
fn try_fast_set_string_prop<'s, 'c>(
    mut regs: RegWindow<'s, '_>,
    frame: super::unchecked::FrameRef<'s, 'c>,
    inst: OpInst<'s, 'c, { RegOp::SetProp as u8 }>,
) -> bool {
    let flags = inst.flags();
    let obj_reg = inst.set_prop_obj_reg();
    let key_reg = inst.set_prop_key_reg();
    let val_reg = inst.reg_c();
    let Some(key) = regs.get(key_reg).as_js_string() else {
        return false;
    };
    let Some(object) = regs.get(obj_reg).as_object() else {
        return false;
    };
    // Fast overwrite of an existing own writable data property on an ordinary
    // non-global object without materializing `tables` or `realm`. On miss,
    // creation, or special objects, fall back to the cold helper.
    if !object.try_overwrite_ordinary_string_prop_fast(key, regs.get(val_reg))
        && !try_fast_set_string_prop_create_or_special(
            frame.meta().realm(),
            object,
            key,
            regs.get(val_reg),
        )
    {
        return false;
    }
    let obj_is_local = (flags & FLAG_SET_OBJ_LOCAL) != 0;
    let key_is_local = (flags & FLAG_SET_KEY_LOCAL) != 0;
    let val_is_local = (flags & FLAG_SET_VAL_LOCAL) != 0;
    if (flags & FLAG_SET_DISCARD) != 0 {
        if !val_is_local && regs.get(val_reg).is_heap_value() {
            clear_slot_cold(regs.get_mut(val_reg));
        }
        if !key_is_local {
            clear_slot_cold(regs.get_mut(key_reg));
        }
        if !obj_is_local {
            clear_slot_cold(regs.get_mut(obj_reg));
        }
        return true;
    }
    let dst = inst.raw().a;
    let obj_reg = obj_reg.raw_u16();
    let key_reg = key_reg.raw_u16();
    let val_reg = val_reg.raw_u16();
    let tables = frame.tables();
    let regs = regs.as_slice_mut(&tables);
    let out = if val_is_local {
        crate::bytecode::vm_bindings::clone_local_value(&regs[val_reg as usize])
    } else {
        std::mem::replace(&mut regs[val_reg as usize], Value::undefined())
    };
    if !key_is_local && dst != key_reg {
        clear_slot(&mut regs[key_reg as usize]);
    }
    if !obj_is_local && dst != obj_reg {
        clear_slot(&mut regs[obj_reg as usize]);
    }
    store_slot(&mut regs[dst as usize], out);
    true
}

#[allow(clippy::too_many_arguments)]
#[inline(never)]
fn try_fast_set_typed_array_prop(
    regs: &mut [Value],
    dst: u16,
    obj_reg: u16,
    val_reg: u16,
    index: usize,
    flags: u8,
) -> bool {
    let Some(object) = (regs[obj_reg as usize]).as_object() else {
        return false;
    };
    if crate::typed_array::try_set_integer_indexed_primitive_element_fast(
        object,
        index,
        &regs[val_reg as usize],
    ) == Some(true)
    {
        let obj_is_local = (flags & FLAG_SET_OBJ_LOCAL) != 0;
        let val_is_local = (flags & FLAG_SET_VAL_LOCAL) != 0;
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
                std::mem::replace(&mut regs[val_reg as usize], Value::undefined())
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

#[inline(never)]
pub(super) fn try_fast_get_index<'s, const SLOW: bool>(
    regs: &mut RegWindow<'s, '_>,
    active: &ActiveFrameCache,
    inst: OpInst<'s, '_, { RegOp::GetPropIndex as u8 }>,
) -> bool {
    let index = inst.imm_usize();
    if index >= crate::value::MAX_DENSE_STORAGE_LENGTH {
        return false;
    }
    let dst = inst.reg_a();
    let flags = inst.flags();
    let assign_dst = (flags & FLAG_DST_ASSIGN_LOCAL) != 0;
    let is_static = !SLOW && (flags & FLAG_GET_NAMED_STATIC) != 0;
    if is_static {
        #[cfg(debug_assertions)]
        active.debug_assert_segment_authority_intact();
        if assign_dst {
            debug_assert!(active.debug_fast_assign_slot(dst.idx()));
        }
    } else if assign_dst {
        cold_if_fast::<SLOW>();
        if !active.fast_assign_slot_hot(dst.idx()) {
            return false;
        }
    }
    let (src_reg, clear_reg) = match inst.index_target() {
        GetIndexTarget::Local(slot) => {
            if is_static {
                debug_assert!(active.debug_fast_read_slot(slot.idx()));
            } else {
                cold_if_fast::<SLOW>();
                if !active.fast_read_slot_hot(slot.idx()) {
                    return false;
                }
            }
            (slot, None)
        }
        GetIndexTarget::Obj(obj_reg) => (obj_reg, (obj_reg != dst).then_some(obj_reg)),
    };
    let obj_ref = regs.get(src_reg);
    let value = if let Some(elements) = obj_ref.as_array() {
        let Some(value) = elements
            .direct_dense_index_fast(index)
            .or_else(|| elements.direct_dense_index_value(index))
        else {
            return false;
        };
        value
    } else if let Some(text) = obj_ref.as_js_string() {
        let Some(u) = text.unit_at(index) else {
            return false;
        };
        Value::string(crate::JsString::from_code_unit(u))
    } else if let Some(object) = obj_ref.as_object() {
        let Some(value) = crate::typed_array::try_read_index_value_fast(object, index) else {
            return false;
        };
        value
    } else {
        return false;
    };
    if let Some(clear_reg) = clear_reg {
        clear_slot_cold(regs.get_mut(clear_reg));
    }
    if assign_dst {
        crate::diagnostics::count!(authoritative_assign_local_hits);
    }
    store_slot(regs.get_mut(dst), value);
    true
}

#[cold]
#[inline(never)]
fn read_computed_number_prop_fallback(
    realm: &Realm,
    domain: &crate::property::atom::AtomDomain,
    obj_ref: &Value,
    index: usize,
) -> Option<Value> {
    match obj_ref.view() {
        crate::ValueView::Array(elements) => (elements.index_is_absent(index)
            && realm_array_has_no_index_hazard(realm, elements))
        .then_some(Value::undefined()),
        crate::ValueView::Object(object) => {
            if index <= crate::property::atom::SMALL_INT_KEY_MAX as usize
                && let Some(key_js) = domain.small_int_string(index as i32)
            {
                object.read_computed_string_prop_fast(&key_js)
            } else {
                None
            }
        }
        _ => None,
    }
}

#[inline(always)]
fn read_computed_prop_refs(
    realm: &Realm,
    domain: &crate::property::atom::AtomDomain,
    obj_ref: &Value,
    key_ref: &Value,
) -> Option<Value> {
    match key_ref.view() {
        crate::ValueView::Number(number) => {
            let index = array_index_from_number(number)?;
            if index >= crate::value::MAX_DENSE_STORAGE_LENGTH {
                return None;
            }
            match obj_ref.view() {
                crate::ValueView::Array(elements) => elements
                    .direct_dense_index_value(index)
                    .or_else(|| read_computed_number_prop_fallback(realm, domain, obj_ref, index)),
                crate::ValueView::Object(object) => {
                    crate::typed_array::try_read_index_value_fast(object, index).or_else(|| {
                        read_computed_number_prop_fallback(realm, domain, obj_ref, index)
                    })
                }
                crate::ValueView::String(text) => text
                    .unit_at(index)
                    .map(|u| Value::string(crate::JsString::from_code_unit(u))),
                _ => None,
            }
        }
        crate::ValueView::String(name) => match obj_ref.view() {
            crate::ValueView::Object(receiver) => receiver.read_computed_string_prop_fast(name),
            _ => None,
        },
        _ => None,
    }
}

#[cold]
#[inline(never)]
fn try_fast_get_prop_captured(
    regs: &mut [Value],
    active: &ActiveFrameCache,
    meta: FrameMeta<'_>,
    dst: u16,
    obj_reg: u16,
    key_reg: u16,
    flags: u8,
) -> bool {
    let obj_is_local = (flags & 0x01) != 0;
    let key_is_local = (flags & 0x02) != 0;
    let assign_dst = (flags & 0x80) != 0;
    let key_captured =
        key_is_local && (key_reg >= 128 || (active.fast_read_locals & (1_u128 << key_reg)) == 0);
    let obj_captured =
        obj_is_local && (obj_reg >= 128 || (active.fast_read_locals & (1_u128 << obj_reg)) == 0);
    let value = if obj_captured && !key_captured {
        with_captured_local_ref(active, meta, obj_reg as usize, |obj_ref| {
            read_computed_prop_refs(
                meta.realm(),
                meta.domain(),
                obj_ref,
                &regs[key_reg as usize],
            )
        })
    } else if !obj_captured && key_captured {
        with_captured_local_ref(active, meta, key_reg as usize, |key_ref| {
            read_computed_prop_refs(
                meta.realm(),
                meta.domain(),
                &regs[obj_reg as usize],
                key_ref,
            )
        })
    } else {
        None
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
pub(super) fn try_fast_get_prop<'s, 'c, const SLOW: bool>(
    mut regs: RegWindow<'s, '_>,
    frame: super::unchecked::FrameRef<'s, 'c>,
    inst: OpInst<'s, 'c, { RegOp::GetProp as u8 }>,
) -> bool {
    let dst = inst.reg_a();
    let obj_reg = inst.reg_b();
    let key_reg = inst.reg_c();
    let flags = inst.flags();
    let obj_is_local = (flags & 0x01) != 0;
    let key_is_local = (flags & 0x02) != 0;
    let assign_dst = (flags & 0x80) != 0;
    let active = frame.active_ref().get();
    if !SLOW && (flags & FLAG_GET_PROP_STATIC) != 0 {
        #[cfg(debug_assertions)]
        {
            active.debug_assert_segment_authority_intact();
            if obj_is_local {
                debug_assert!(active.debug_fast_read_slot(obj_reg.idx()));
            }
            if key_is_local {
                debug_assert!(active.debug_fast_read_slot(key_reg.idx()));
            }
            if assign_dst {
                debug_assert!(active.debug_fast_assign_slot(dst.idx()));
            }
        }
    } else {
        cold_if_fast::<SLOW>();
        if assign_dst
            && (dst.idx() >= 128 || (active.fast_assign_locals & (1_u128 << dst.idx())) == 0)
        {
            return false;
        }
        if (key_is_local && !fast_read_slot_128(active, key_reg.raw_u16()))
            || (obj_is_local && !fast_read_slot_128(active, obj_reg.raw_u16()))
        {
            let tables = frame.tables();
            return try_fast_get_prop_captured(
                regs.as_slice_mut(&tables),
                active,
                frame.meta(),
                dst.raw_u16(),
                obj_reg.raw_u16(),
                key_reg.raw_u16(),
                flags,
            );
        }
    }
    if let Some(number) = regs.get(key_reg).as_number() {
        let Some(index) = array_index_from_number(number) else {
            return false;
        };
        if index >= crate::value::MAX_DENSE_STORAGE_LENGTH {
            return false;
        }
        let obj_ref = regs.get(obj_reg);
        let value = if let Some(elements) = obj_ref.as_array() {
            if let Some(value) = elements.direct_dense_index_value(index) {
                value
            } else if let Some(value) =
                read_computed_number_prop_fallback(frame.realm(), frame.domain(), obj_ref, index)
            {
                value
            } else {
                return false;
            }
        } else if let Some(text) = obj_ref.as_js_string() {
            let Some(u) = text.unit_at(index) else {
                return false;
            };
            Value::string(crate::JsString::from_code_unit(u))
        } else if let Some(object) = obj_ref.as_object() {
            if let Some(value) = crate::typed_array::try_read_index_value_fast(object, index) {
                value
            } else if let Some(value) =
                read_computed_number_prop_fallback(frame.realm(), frame.domain(), obj_ref, index)
            {
                value
            } else {
                return false;
            }
        } else {
            return false;
        };
        // `key_reg` is already proven to be a non-heap `Number`, so skip
        // `clear_slot_cold(regs.get_mut(key_reg))`.
        if !obj_is_local && dst != obj_reg {
            clear_slot_cold(regs.get_mut(obj_reg));
        }
        if assign_dst {
            crate::diagnostics::count!(authoritative_assign_local_hits);
        }
        store_slot(regs.get_mut(dst), value);
        return true;
    }
    let Some(name) = regs.get(key_reg).as_js_string() else {
        return false;
    };
    let Some(receiver) = regs.get(obj_reg).as_object() else {
        return false;
    };
    let Some(value) = receiver.read_computed_string_prop_fast(name) else {
        return false;
    };
    if !key_is_local && dst != key_reg {
        clear_slot_cold(regs.get_mut(key_reg));
    }
    if !obj_is_local && dst != obj_reg {
        clear_slot_cold(regs.get_mut(obj_reg));
    }
    if assign_dst {
        crate::diagnostics::count!(authoritative_assign_local_hits);
    }
    store_slot(regs.get_mut(dst), value);
    true
}

#[inline(never)]
fn fast_get_named_non_object_into(
    realm: &Realm,
    domain: &crate::property::atom::AtomDomain,
    bytecode: &Bytecode,
    object: &Value,
    site: &NamedGetSite,
    dst: &mut Value,
) -> bool {
    match object.view() {
        crate::ValueView::Function(func) => site.cache.get_function_into(func, dst),
        crate::ValueView::Array(_) | crate::ValueView::Map(_) | crate::ValueView::Set(_) => {
            site.cache.get_value_into(object, dst)
        }
        crate::ValueView::String(_) if site.is_non_index => {
            let Some(proto) = realm.string_prototype_ref() else {
                return false;
            };
            site.cache
                .get_hot_own_shared_into(domain, Some(bytecode), Some(site.name), proto, dst)
        }
        _ => false,
    }
}
