//! Callback-free inline and Tier B named/computed property IC fast paths for
//! `Vm::dispatch`.
//!
//! All helpers accept `regs: &mut [Value]`, `active: &ActiveFrameCache`, and
//! read-only `&FrameMeta` so `regs` and `code` never escape into a stack struct.

use super::inline_data::{FrameMeta, with_captured_local_ref};
use super::unchecked::{GetNamedInst, GetNamedTarget, OpInst, Reg, RegWindow, VerifiedTables};
use super::*;
use crate::bytecode::frame_bank::{
    clear_slot, clear_slot_cold, copy_value_into_slot, store_number_slot, store_slot,
};
use crate::bytecode::reg_code::{
    FLAG_DST_ASSIGN_LOCAL, FLAG_GET_NAMED_STATIC, FLAG_GET_PROP_STATIC, FLAG_SET_DISCARD,
    FLAG_SET_KEY_LOCAL, FLAG_SET_NAMED_OBJ_LOCAL, FLAG_SET_NAMED_OBJ_THIS, FLAG_SET_NAMED_STATIC,
    FLAG_SET_NAMED_VAL_LOCAL, FLAG_SET_OBJ_LOCAL, FLAG_SET_PROP_STATIC, FLAG_SET_VAL_LOCAL,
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

/// Cold helper for `dst == obj_reg` (e.g. `x = x.next` or in-place temp reuse)
/// so the common `dst != obj_reg` fast path writes directly into `&mut regs[dst]`
/// with zero intermediate `Value` moves. Checks monomorphic own-shared object
/// hits first with a single `regs[reg]` bounds check (skipping `site.is_length`
/// on the 89.6% own-shared object hits) and outlines `.length` / non-object /
/// slow IC states.
#[inline(never)]
fn try_fast_get_named_same_reg(
    regs: &mut [Value],
    meta: FrameMeta<'_>,
    reg: usize,
    site: &NamedGetSite,
) -> bool {
    let slot = &mut regs[reg];
    if let crate::ValueView::Object(receiver) = slot.view()
        && !receiver.is_typed_array_exotic()
        && !crate::symbol::is_symbol_primitive(receiver)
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
            try_fast_get_named_same_reg(regs, meta, dst, site)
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

#[cold]
#[inline(never)]
fn try_fast_get_named_non_mono_same_reg(
    slot: &mut Value,
    meta: FrameMeta<'_>,
    site: &NamedGetSite,
) -> bool {
    let Some(receiver) = slot.as_object() else {
        return false;
    };
    let mut out = Value::undefined();
    if site.cache.get_slow_into(
        meta.domain(),
        Some(meta.bytecode()),
        Some(site.name),
        receiver,
        &mut out,
    ) {
        store_slot(slot, out);
        return true;
    }
    false
}

/// Outlined destination-slot fast path for non-monomorphic `ObjectRef` sites
/// (`SharedPoly`, prototype, megamorphic) when the receiver lives in a
/// register. Re-derives the split register borrow inside its own frame and
/// inlines `CacheData::get_slow_into_inline` so polymorphic reads pay a single
/// call frame and zero `Option<Value>` temp round trips while keeping
/// `run_frame_dispatch` free of split borrows.
#[inline(never)]
fn try_fast_get_named_non_mono_reg<'s>(
    regs: &mut RegWindow<'s, '_>,
    meta: FrameMeta<'_>,
    src: Reg<'s>,
    dst: Reg<'s>,
    clear_src: bool,
    site: &NamedGetSite,
) -> bool {
    let Some((obj_ref, dst_slot)) = regs.get_src_dst_mut(src, dst) else {
        return try_fast_get_named_non_mono_same_reg(regs.get_mut(dst), meta, site);
    };
    let Some(receiver) = obj_ref.as_object() else {
        return false;
    };
    let ok = site.cache.get_slow_into_inline(
        meta.domain(),
        || (Some(meta.bytecode()), Some(site.name)),
        receiver,
        dst_slot,
    );
    if ok && clear_src {
        clear_slot_cold(regs.get_mut(src));
    }
    ok
}

/// Outlined destination-slot fast path for non-object heap receivers (`Array`,
/// `Function`, `Map`, `Set`, `String`) and non-monomorphic `This` object
/// receivers in `GetPropNamed`/`GetThisPropNamed`, keeping those paths out of
/// `run_frame_dispatch`.
#[cold]
#[inline(never)]
fn try_fast_get_named_other_op<'s>(
    regs: &mut RegWindow<'s, '_>,
    meta: FrameMeta<'_>,
    inst: GetNamedInst<'s, '_>,
    site: &NamedGetSite,
) -> bool {
    let dst = inst.reg_a();
    let assign_dst = (inst.flags() & FLAG_DST_ASSIGN_LOCAL) != 0;
    let realm = meta.realm();
    let domain = realm.atoms();
    let bytecode = meta.bytecode();
    let hit = match inst.target() {
        GetNamedTarget::Local(slot) => {
            if let Some((obj_ref, dst_slot)) = regs.get_src_dst_mut(slot, dst) {
                fast_get_named_non_object_into(realm, domain, bytecode, obj_ref, site, dst_slot)
            } else {
                let mut out = Value::undefined();
                let ok = fast_get_named_non_object_into(
                    realm,
                    domain,
                    bytecode,
                    regs.get(slot),
                    site,
                    &mut out,
                );
                if ok {
                    store_slot(regs.get_mut(dst), out);
                }
                ok
            }
        }
        GetNamedTarget::Obj(obj_reg) => {
            if let Some((obj_ref, dst_slot)) = regs.get_src_dst_mut(obj_reg, dst) {
                let ok = fast_get_named_non_object_into(
                    realm, domain, bytecode, obj_ref, site, dst_slot,
                );
                if ok {
                    clear_slot_cold(regs.get_mut(obj_reg));
                }
                ok
            } else {
                let mut out = Value::undefined();
                let ok = fast_get_named_non_object_into(
                    realm,
                    domain,
                    bytecode,
                    regs.get(obj_reg),
                    site,
                    &mut out,
                );
                if ok {
                    store_slot(regs.get_mut(dst), out);
                }
                ok
            }
        }
        GetNamedTarget::This => {
            let Some(receiver) = meta.initialized_receiver() else {
                return false;
            };
            if let Some(obj) = receiver.as_object() {
                if !obj.is_typed_array_exotic() && !crate::symbol::is_symbol_primitive(obj) {
                    site.cache.get_slow_into_inline(
                        domain,
                        || (Some(bytecode), Some(site.name)),
                        obj,
                        regs.get_mut(dst),
                    )
                } else {
                    false
                }
            } else {
                fast_get_named_non_object_into(
                    realm,
                    domain,
                    bytecode,
                    receiver,
                    site,
                    regs.get_mut(dst),
                )
            }
        }
    };
    if hit && assign_dst {
        crate::diagnostics::count!(authoritative_assign_local_hits);
    }
    hit
}

/// Single shared inline named-read fast path used by `GetPropNamed` and
/// `GetThisPropNamed`. Keeps `.length` and monomorphic own-shared `ObjectRef`
/// hits inline by register without split-borrowing `regs` (tail-merging the
/// destination overwrite drop), and outlines non-monomorphic `ObjectRef` sites
/// (`SharedPoly`, prototype, megamorphic) and non-object heap receivers to
/// destination-slot helpers.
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
    let src_reg: Option<Reg<'s>>;
    let clear_src: bool;
    let obj_ref: &Value = match inst.target() {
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
            src_reg = Some(slot);
            clear_src = false;
            regs.get(slot)
        }
        GetNamedTarget::Obj(obj_reg) => {
            src_reg = Some(obj_reg);
            clear_src = obj_reg != dst;
            regs.get(obj_reg)
        }
        GetNamedTarget::This => {
            if (meta.header_flags() & DIRECT_EVAL_WITH_STACK) != 0 {
                return false;
            }
            let Some(receiver) = meta.initialized_receiver() else {
                return false;
            };
            src_reg = None;
            clear_src = false;
            receiver
        }
    };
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
            if !receiver.is_typed_array_exotic() && !crate::symbol::is_symbol_primitive(receiver) {
                match site.cache.get_mono_own_shared(domain, receiver) {
                    MonoOwnSharedGet::Hit(v) => break 'hit v,
                    MonoOwnSharedGet::MonoMiss => return false,
                    MonoOwnSharedGet::NonMono => {
                        if let Some(src) = src_reg {
                            let hit = try_fast_get_named_non_mono_reg(
                                regs, meta, src, dst, clear_src, site,
                            );
                            if hit && assign_dst {
                                crate::diagnostics::count!(authoritative_assign_local_hits);
                            }
                            return hit;
                        }
                        return try_fast_get_named_other_op(regs, meta, inst, site);
                    }
                }
            }
            return false;
        }
        if obj_ref.is_heap_value() {
            return try_fast_get_named_other_op(regs, meta, inst, site);
        }
        return false;
    };
    if clear_src && let Some(clear_reg) = src_reg {
        clear_slot_cold(regs.get_mut(clear_reg));
    }
    if assign_dst {
        crate::diagnostics::count!(authoritative_assign_local_hits);
    }
    store_slot(regs.get_mut(dst), out);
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
        crate::ValueView::Object(receiver)
            if !receiver.is_typed_array_exotic()
                && !crate::symbol::is_symbol_primitive(receiver) =>
        {
            site.cache.get_hot_own_shared_into(
                domain,
                Some(bytecode),
                Some(site.name),
                receiver,
                dst,
            )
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
#[inline(never)]
pub(super) fn try_fast_get_this_method_named(
    regs: &mut [Value],
    meta: FrameMeta<'_>,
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
        meta.realm(),
        meta.domain(),
        meta.bytecode(),
        receiver,
        site,
        &mut regs[dst as usize + 1],
    ) {
        copy_value_into_slot(&mut regs[dst as usize], receiver);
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
#[allow(clippy::too_many_arguments)]
#[inline(never)]
pub(super) fn try_fast_get_method_named(
    regs: &mut [Value],
    active: &ActiveFrameCache,
    meta: FrameMeta<'_>,
    dst: u16,
    recv_reg: u16,
    local_slot_reg: u16,
    site: &NamedGetSite,
) -> bool {
    let dst_idx = dst as usize;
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
        if copy_recv_to_dst {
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
        crate::ValueView::Object(receiver)
            if !receiver.is_typed_array_exotic()
                && !crate::symbol::is_symbol_primitive(receiver) =>
        {
            receiver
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

#[inline(never)]
fn try_fast_set_named_this(
    regs: &mut [Value],
    meta: FrameMeta<'_>,
    dst: u16,
    val_reg: u16,
    cache: &NamedPropertyCache,
    discard_res: bool,
    val_is_local: bool,
) -> bool {
    if meta.direct_eval_with_stack() {
        return false;
    }
    let Some(receiver_val) = meta.initialized_receiver() else {
        return false;
    };
    let Some(receiver) = receiver_val.as_ordinary_object() else {
        return false;
    };
    if meta.realm().is_global_object(receiver) {
        return false;
    }
    if discard_res && !val_is_local {
        let value = std::mem::replace(&mut regs[val_reg as usize], Value::undefined());
        match cache.write_owned_in_domain(meta.domain(), receiver, value) {
            Ok(OwnDataPropertyWrite::Written) => return true,
            Ok(_) => unreachable!("write_owned only returns Written"),
            Err(restored) => {
                regs[val_reg as usize] = restored;
                return false;
            }
        }
    }
    if let Some(OwnDataPropertyWrite::Written) =
        cache.write_in_domain(meta.domain(), receiver, &regs[val_reg as usize])
    {
        if !discard_res {
            let out = if val_is_local {
                crate::bytecode::vm_bindings::clone_local_value(&regs[val_reg as usize])
            } else {
                std::mem::replace(&mut regs[val_reg as usize], Value::undefined())
            };
            store_slot(&mut regs[dst as usize], out);
        } else if !val_is_local {
            clear_slot(&mut regs[val_reg as usize]);
        }
        return true;
    }
    false
}

#[inline(always)]
fn fast_read_slot_128(active: &ActiveFrameCache, slot: u16) -> bool {
    if slot < 64 {
        ((active.fast_read_locals as u64) & (1_u64 << slot)) != 0
    } else {
        slot < 128 && (((active.fast_read_locals >> 64) as u64) & (1_u64 << (slot - 64))) != 0
    }
}

/// Single Tier-B out-of-line handler for `SetPropNamed` (ordinary + fused
/// `this`/local receiver and value variants).
#[inline(never)]
pub(super) fn try_fast_set_named<const SLOW: bool>(
    regs: &mut [Value],
    active: &ActiveFrameCache,
    meta: FrameMeta<'_>,
    inst: &RegInst,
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
    let obj_is_local = (flags & 0x02) != 0;
    let obj_is_this = (flags & 0x04) != 0;
    let val_is_local = (flags & 0x08) != 0;
    let is_static = !SLOW && (flags & FLAG_SET_NAMED_STATIC) != 0;
    if is_static {
        #[cfg(debug_assertions)]
        active.debug_assert_segment_authority_intact();
        if val_is_local {
            debug_assert!(active.debug_fast_read_slot(val_reg as usize));
        }
        if obj_is_local {
            debug_assert!(active.debug_fast_read_slot(obj_reg as usize));
        }
    } else if val_is_local {
        cold_if_fast::<SLOW>();
        if !fast_read_slot_128(active, val_reg) {
            return false;
        }
    }
    if obj_is_this {
        return try_fast_set_named_this(regs, meta, dst, val_reg, cache, discard_res, val_is_local);
    }
    if !is_static && obj_is_local {
        cold_if_fast::<SLOW>();
        if !fast_read_slot_128(active, obj_reg) {
            return try_fast_set_named_captured(
                regs, active, meta, dst, obj_reg, val_reg, cache, flags,
            );
        }
    }
    if discard_res && !val_is_local && obj_reg < val_reg {
        let (head, tail) = regs.split_at_mut(val_reg as usize);
        let Some(receiver) = head[obj_reg as usize].as_ordinary_object() else {
            return false;
        };
        if meta.realm().is_global_object(receiver) {
            return false;
        }
        let value = std::mem::replace(&mut tail[0], Value::undefined());
        match cache.write_owned_in_domain(meta.domain(), receiver, value) {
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
    let Some(receiver) = regs[obj_reg as usize].as_ordinary_object() else {
        return false;
    };
    if meta.realm().is_global_object(receiver) {
        return false;
    }
    if let Some(OwnDataPropertyWrite::Written) =
        cache.write_in_domain(meta.domain(), receiver, &regs[val_reg as usize])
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
#[inline(never)]
pub(super) fn try_fast_set_index(
    regs: &mut [Value],
    active: &ActiveFrameCache,
    meta: FrameMeta<'_>,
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
    match (regs[obj_reg as usize]).view() {
        crate::ValueView::Array(elements) => {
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
    cache: &crate::bytecode::named_property_cache::CacheData,
    flags: u8,
) -> bool {
    let val_is_local = (flags & FLAG_SET_NAMED_VAL_LOCAL) != 0;
    let discard_res = (flags & FLAG_SET_DISCARD) != 0;
    let wrote = with_captured_local_ref(active, meta, obj_reg as usize, |obj_val| {
        let receiver = obj_val.as_ordinary_object()?;
        if meta.realm().is_global_object(receiver) {
            return None;
        }
        matches!(
            cache.write_in_domain(meta.domain(), receiver, &regs[val_reg as usize]),
            Some(OwnDataPropertyWrite::Written)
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
                if elements.try_overwrite_dense_index(index, &regs[val_reg as usize]) {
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

#[allow(clippy::too_many_arguments)]
#[inline(never)]
pub(super) fn try_fast_set_prop(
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
    let obj_is_local = (flags & FLAG_SET_OBJ_LOCAL) != 0;
    let key_is_local = (flags & FLAG_SET_KEY_LOCAL) != 0;
    let val_is_local = (flags & FLAG_SET_VAL_LOCAL) != 0;
    let discard_res = (flags & FLAG_SET_DISCARD) != 0;
    let obj_reg = if obj_is_local {
        let o = (imm & 0xffff) as u16;
        if o >= 128 || (active.fast_read_locals & (1_u128 << o)) == 0 {
            return try_fast_set_prop_captured(
                regs,
                active,
                meta,
                dst,
                key_or_zero,
                val_reg,
                imm,
                flags,
            );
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
    let Some(number) = (regs[key_reg as usize]).as_number() else {
        return try_fast_set_string_prop(regs, realm, dst, obj_reg, key_reg, val_reg, flags);
    };
    let Some(index) = array_index_from_number(number) else {
        return false;
    };
    if index >= crate::value::MAX_DENSE_STORAGE_LENGTH {
        return false;
    }
    if discard_res && !val_is_local && obj_reg < val_reg {
        let (head, tail) = regs.split_at_mut(val_reg as usize);
        if let Some(elements) = (head[obj_reg as usize]).as_array() {
            let value = std::mem::replace(&mut tail[0], Value::undefined());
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
    match (regs[obj_reg as usize]).view() {
        crate::ValueView::Array(elements) => {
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
            try_fast_set_typed_array_prop(regs, dst, obj_reg, val_reg, index, flags)
        }
        _ => false,
    }
}

#[allow(clippy::too_many_arguments)]
#[inline(never)]
fn try_fast_set_string_prop(
    regs: &mut [Value],
    realm: &Realm,
    dst: u16,
    obj_reg: u16,
    key_reg: u16,
    val_reg: u16,
    flags: u8,
) -> bool {
    let Some(key) = regs[key_reg as usize].as_js_string() else {
        return false;
    };
    let Some(object) = regs[obj_reg as usize].as_object() else {
        return false;
    };
    if realm.is_global_object(object) {
        return false;
    }
    // Match `prop_ops::set_prop_values`: `write_or_create_computed_data_key`
    // routes newly created dynamic keys through `define_dynamic` (preventing
    // shared-layout fragmentation on prototype-inheriting objects) and checks
    // all exotic/prototype/extensibility invariants in one pass.
    let lease = key.intern_property_key_lease(realm.atoms());
    if !matches!(
        object
            .write_or_create_computed_data_key(&lease, &regs[val_reg as usize])
            .result,
        OwnDataPropertyWrite::Written
    ) {
        return false;
    }
    let obj_is_local = (flags & FLAG_SET_OBJ_LOCAL) != 0;
    let key_is_local = (flags & FLAG_SET_KEY_LOCAL) != 0;
    let val_is_local = (flags & FLAG_SET_VAL_LOCAL) != 0;
    let discard_res = (flags & FLAG_SET_DISCARD) != 0;
    if discard_res {
        if !val_is_local {
            clear_slot(&mut regs[val_reg as usize]);
        }
        if !key_is_local {
            clear_slot(&mut regs[key_reg as usize]);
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
        if !key_is_local && dst != key_reg {
            clear_slot(&mut regs[key_reg as usize]);
        }
        if !obj_is_local && dst != obj_reg {
            clear_slot(&mut regs[obj_reg as usize]);
        }
        store_slot(&mut regs[dst as usize], out);
    }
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
    if crate::typed_array::try_set_integer_indexed_primitive_element(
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
        let value = match (regs[slot]).view() {
            crate::ValueView::Array(elements) => elements.direct_dense_index_value(index),
            crate::ValueView::Object(object)
                if crate::typed_array::is_typed_array_object(object) =>
            {
                Some(crate::typed_array::integer_indexed_value(object, index))
            }
            crate::ValueView::String(text) => text
                .unit_at(index)
                .map(|u| Value::string(crate::JsString::from_code_unit(u))),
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
    let value = match (regs[obj_reg as usize]).view() {
        crate::ValueView::Array(elements) => elements.direct_dense_index_value(index),
        crate::ValueView::Object(object) if crate::typed_array::is_typed_array_object(object) => {
            Some(crate::typed_array::integer_indexed_value(object, index))
        }
        crate::ValueView::String(text) => text
            .unit_at(index)
            .map(|u| Value::string(crate::JsString::from_code_unit(u))),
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

#[inline(always)]
fn read_computed_prop_refs(obj_ref: &Value, key_ref: &Value) -> Option<Value> {
    match key_ref.view() {
        crate::ValueView::Number(number) => {
            let index = array_index_from_number(number)?;
            if index >= crate::value::MAX_DENSE_STORAGE_LENGTH {
                return None;
            }
            match obj_ref.view() {
                crate::ValueView::Array(elements) => elements.direct_dense_index_value(index),
                crate::ValueView::Object(object)
                    if crate::typed_array::is_typed_array_object(object) =>
                {
                    Some(crate::typed_array::integer_indexed_value(object, index))
                }
                crate::ValueView::String(text) => text
                    .unit_at(index)
                    .map(|u| Value::string(crate::JsString::from_code_unit(u))),
                _ => None,
            }
        }
        crate::ValueView::String(name) => match obj_ref.view() {
            crate::ValueView::Object(receiver)
                if !crate::symbol::is_symbol_primitive(receiver)
                    && !receiver.is_typed_array_exotic() =>
            {
                match receiver.own_data_property_read_string(name) {
                    crate::value::OwnDataPropertyRead::Data(value) => Some(value),
                    crate::value::OwnDataPropertyRead::Missing
                        if receiver.string_data().is_none()
                            && match receiver.prototype_slot() {
                                None => true,
                                Some(crate::Prototype::Object(proto)) => {
                                    proto.prototype_slot().is_none()
                                        && !proto.is_typed_array_exotic()
                                        && !proto.is_module_namespace_exotic()
                                        && proto.string_data().is_none()
                                        && matches!(
                                            proto.own_data_property_read_string(name),
                                            crate::value::OwnDataPropertyRead::Missing
                                        )
                                }
                                _ => false,
                            } =>
                    {
                        Some(Value::undefined())
                    }
                    _ => None,
                }
            }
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
            read_computed_prop_refs(obj_ref, &regs[key_reg as usize])
        })
    } else if !obj_captured && key_captured {
        with_captured_local_ref(active, meta, key_reg as usize, |key_ref| {
            read_computed_prop_refs(&regs[obj_reg as usize], key_ref)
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
pub(super) fn try_fast_get_prop(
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
    if assign_dst && (dst >= 128 || (active.fast_assign_locals & (1_u128 << dst)) == 0) {
        return false;
    }
    if (key_is_local && (key_reg >= 128 || (active.fast_read_locals & (1_u128 << key_reg)) == 0))
        || (obj_is_local
            && (obj_reg >= 128 || (active.fast_read_locals & (1_u128 << obj_reg)) == 0))
    {
        return try_fast_get_prop_captured(regs, active, meta, dst, obj_reg, key_reg, flags);
    }
    let Some(value) = read_computed_prop_refs(&regs[obj_reg as usize], &regs[key_reg as usize])
    else {
        return false;
    };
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
