//! Out-of-line Tier-B handlers for global binding cache operations
//! (`try_fast_global_op`) and `RegOp::BindingBoundary` elision
//! (`try_elide_binding_boundary`).

use super::{
    FrameMeta, has_realm_slot_bit, read_captured_number_inline, try_assign_captured_value,
};
use crate::Value;
use crate::bytecode::frame_bank::{
    CLEAN_GLOBAL_SCRIPT, HAS_GLOBAL_ROOT, PROMOTED_GLOBALS, PROMOTED_RO_UPVALUES,
    copy_reg_slot_fast, store_number_slot_pinned, store_slot,
};
use crate::bytecode::reference_admission::AdmissionContext;
use crate::bytecode::reg_code::{NO_REG, RegInst, RegOp, decode_binary_op, decode_update_op};
use crate::bytecode::vm::ActiveFrameCache;
use crate::bytecode::vm::frame_access::{resolve_frame_creation, resolve_frame_scope_cursor};
use crate::bytecode::vm::promoted_globals::promoted_slots_mask;
use crate::bytecode::vm::unchecked::{FrameRef, NonTermInst, RegWindow};

/// Out-of-line 2-pointer handler for `RegOp::BindingBoundary` elision when
/// `SLOW || (header_flags & REFERENCE_HOOKS) != 0`. Keeps x86_64 SysV ABI at
/// zero stack arguments and avoids reloading `active` in `run_frame_dispatch`.
#[inline(never)]
pub(in crate::bytecode::vm) fn try_elide_binding_boundary<'s, 'c>(
    frame: FrameRef<'s, 'c>,
    raw: &RegInst,
) -> bool {
    let active = frame.active_ref().get();
    if active.has_binding_scope() || active.active_reference_count != 0 {
        return false;
    }
    if (raw.flags & 2) == 0 {
        return true;
    }
    let hf = frame.header_flags();
    let event_idx = raw.imm as usize;
    if (hf & PROMOTED_GLOBALS) != 0
        && let Some(p) = frame.cold().and_then(|c| c.promoted_globals.as_deref())
        && frame
            .bytecode()
            .binding_plan
            .references
            .try_elide_promoted_global_start_fast(
                event_idx,
                frame.realm().uid(),
                p.realm_generation(),
                p.global_layout_id(),
            )
    {
        return true;
    }
    if (hf & CLEAN_GLOBAL_SCRIPT) != 0
        && frame
            .bytecode()
            .binding_plan
            .references
            .try_elide_global_start_fast(event_idx, frame.realm())
    {
        return true;
    }
    try_elide_binding_boundary_cold(frame, hf, event_idx)
}

#[cold]
#[inline(never)]
fn try_elide_binding_boundary_cold<'s, 'c>(
    frame: FrameRef<'s, 'c>,
    hf: u32,
    event_idx: usize,
) -> bool {
    let is_root = frame.is_root();
    let root_env = frame.root_env();
    let owner = frame.owner();
    let admission = AdmissionContext {
        creation: resolve_frame_creation(is_root, hf, root_env, frame.prefix(), owner),
        has_scope_cursor: resolve_frame_scope_cursor(is_root, hf, root_env, owner).is_some(),
        has_global_root: (hf & HAS_GLOBAL_ROOT) != 0,
    };
    frame
        .bytecode()
        .binding_plan
        .references
        .try_elide_event_inline(event_idx, admission)
}

/// Tier B out-of-line handler for all callback-free global binding cache ops
/// (`LoadGlobal`, `StoreGlobalStrict`, `StoreGlobalSloppy`,
/// `StoreLocalOrGlobalSloppy`, `UpdateGlobal`, `BinaryGlobal`).
/// Takes 3 pointer-sized arguments by value (`regs`, `frame`, `inst`) so x86_64
/// SysV emits zero stack spills and never takes `&mut regs` in `run_frame_dispatch`.
///
/// Zero-push 3-arg trampoline dispatching promoted vs unpromoted global ops via
/// tail-calls so promoted loops (`PROMOTED_GLOBALS`) never pay callee-save
/// prologue saves before branching.
#[inline(never)]
pub(in crate::bytecode::vm) fn try_fast_global_op<'s, 'c>(
    regs: RegWindow<'s, '_>,
    frame: FrameRef<'s, 'c>,
    inst: NonTermInst<'s, 'c>,
) -> bool {
    if (frame.header_flags() & (PROMOTED_GLOBALS | PROMOTED_RO_UPVALUES)) != 0 {
        return try_fast_global_op_promoted(regs, frame, inst);
    }
    if inst.raw().op == RegOp::LoadGlobal {
        return try_fast_load_global_unpromoted(regs, frame, inst);
    }
    try_fast_global_op_unpromoted(regs, frame, inst)
}

#[inline(never)]
fn try_fast_load_global_unpromoted<'s, 'c>(
    mut regs: RegWindow<'s, '_>,
    frame: FrameRef<'s, 'c>,
    inst: NonTermInst<'s, 'c>,
) -> bool {
    let tables = frame.tables();
    let regs = regs.as_slice_mut(&tables);
    let active = frame.active_ref().get();
    let meta = frame.meta();
    let raw = inst.raw();
    let cache = &frame.bytecode().reg_code.global_caches()[raw.imm as usize];
    if !meta.can_fast_read_global(active, cache) {
        return false;
    }
    cache.try_load_into(meta.realm(), &mut regs[raw.a as usize])
}

#[inline(never)]
fn try_fast_global_op_unpromoted<'s, 'c>(
    mut regs: RegWindow<'s, '_>,
    frame: FrameRef<'s, 'c>,
    inst: NonTermInst<'s, 'c>,
) -> bool {
    let tables = frame.tables();
    let regs = regs.as_slice_mut(&tables);
    let mut active = frame.active_access();
    let meta = frame.meta();
    let raw = inst.raw();
    let reg_code = &frame.bytecode().reg_code;
    if raw.op == RegOp::BinaryGlobal {
        if raw.imm >= 2 {
            return try_binary_global_inplace(
                regs,
                active.get(),
                meta,
                reg_code,
                tables.constants(),
                raw,
            );
        }
        return try_binary_global_op(regs, active.get(), meta, reg_code, tables.constants(), raw);
    }
    match raw.op {
        RegOp::StoreGlobalStrict | RegOp::StoreGlobalSloppy | RegOp::StoreLocalOrGlobalSloppy => {
            let cache = &reg_code.global_caches()[raw.imm as usize];
            if !meta.fast_global_guards(active.get()) {
                return false;
            }
            let mirror_slot = match raw.op {
                RegOp::StoreGlobalStrict => cache.mirror_slot,
                RegOp::StoreGlobalSloppy => raw.b,
                _ => {
                    let slot = raw.b;
                    if cache.sloppy_fallback_slot != slot
                        || meta.is_local_initialized(active.get(), slot as usize)
                    {
                        return false;
                    }
                    NO_REG
                }
            };
            let hf = meta.header_flags();
            let realm = meta.realm();
            let realm_gen = realm.binding_cells().generation();
            let active_ref = active.get();
            let realm_cell = if (hf & CLEAN_GLOBAL_SCRIPT) != 0
                && mirror_slot != NO_REG
                && active_ref.realm_binding_generation == realm_gen
                && has_realm_slot_bit(active_ref.realm_binding_slots, mirror_slot as usize)
            {
                meta.cold_local_upvalues()
                    .and_then(|u| u.get(mirror_slot as usize))
                    .and_then(Option::as_ref)
            } else {
                None
            };
            cache.try_store(
                regs,
                active.get_mut(),
                hf,
                meta.bytecode(),
                realm,
                realm_gen,
                raw.a,
                mirror_slot,
                realm_cell,
            )
        }
        RegOp::UpdateGlobal => {
            let cache = &reg_code.global_caches()[raw.imm as usize];
            if !meta.fast_global_guards(active.get()) {
                return false;
            }
            if !meta.has_global_binding_root() {
                if cache.sloppy_fallback_slot != NO_REG
                    && meta.is_local_initialized(active.get(), cache.sloppy_fallback_slot as usize)
                {
                    return false;
                }
                if cache.has_global_hoist_slot {
                    return false;
                }
            }
            let op = decode_update_op(raw.flags & 0x03);
            let kind = raw.flags >> 2;
            let slot = raw.b;
            let mirror_slot = match kind {
                0 => cache.mirror_slot,
                1 => slot,
                _ => {
                    if cache.sloppy_fallback_slot != slot
                        || meta.is_local_initialized(active.get(), slot as usize)
                    {
                        return false;
                    }
                    NO_REG
                }
            };
            let hf = meta.header_flags();
            let realm = meta.realm();
            let realm_gen = realm.binding_cells().generation();
            let active_ref = active.get();
            let realm_cell = if (hf & CLEAN_GLOBAL_SCRIPT) != 0
                && mirror_slot != NO_REG
                && active_ref.realm_binding_generation == realm_gen
                && has_realm_slot_bit(active_ref.realm_binding_slots, mirror_slot as usize)
            {
                meta.cold_local_upvalues()
                    .and_then(|u| u.get(mirror_slot as usize))
                    .and_then(Option::as_ref)
            } else {
                None
            };
            cache.try_update_number(
                regs,
                active.get_mut(),
                hf,
                meta.bytecode(),
                realm,
                realm_gen,
                op,
                mirror_slot,
                realm_cell,
            )
        }
        _ => false,
    }
}

const _: () = {
    assert!(matches!(decode_binary_op(0), qjs_ast::BinaryOp::Add));
    assert!(matches!(decode_binary_op(1), qjs_ast::BinaryOp::Sub));
    assert!(matches!(decode_binary_op(2), qjs_ast::BinaryOp::Mul));
    assert!(matches!(decode_binary_op(3), qjs_ast::BinaryOp::Div));
    assert!(matches!(decode_binary_op(6), qjs_ast::BinaryOp::Shl));
    assert!(matches!(decode_binary_op(7), qjs_ast::BinaryOp::Shr));
    assert!(matches!(decode_binary_op(8), qjs_ast::BinaryOp::UShr));
    assert!(matches!(
        decode_binary_op(13),
        qjs_ast::BinaryOp::BitwiseAnd
    ));
    assert!(matches!(
        decode_binary_op(14),
        qjs_ast::BinaryOp::BitwiseXor
    ));
    assert!(matches!(decode_binary_op(15), qjs_ast::BinaryOp::BitwiseOr));
};

#[inline(always)]
fn mask_has_slot(mask: u64, slot: usize) -> bool {
    slot < 64 && (mask & (1_u64 << slot)) != 0
}

#[inline(always)]
fn is_promoted_mirror_slot(active: &ActiveFrameCache, slot: usize) -> bool {
    mask_has_slot(promoted_slots_mask(active), slot)
}

#[inline(always)]
fn fast_binary_global_number(op_code: u8, left: f64, right: f64) -> Option<f64> {
    use crate::bytecode::vm::unchecked::to_int32_fast;
    match op_code {
        0 => Some(left + right),
        1 => Some(left - right),
        2 => Some(left * right),
        3 => Some(left / right),
        6 => Some(f64::from(
            to_int32_fast(left).wrapping_shl((to_int32_fast(right) as u32) & 31),
        )),
        7 => Some(f64::from(
            to_int32_fast(left).wrapping_shr((to_int32_fast(right) as u32) & 31),
        )),
        8 => Some(f64::from(
            (to_int32_fast(left) as u32).wrapping_shr((to_int32_fast(right) as u32) & 31),
        )),
        13 => Some(f64::from(to_int32_fast(left) & to_int32_fast(right))),
        14 => Some(f64::from(to_int32_fast(left) ^ to_int32_fast(right))),
        15 => Some(f64::from(to_int32_fast(left) | to_int32_fast(right))),
        _ => None,
    }
}

#[inline(never)]
fn try_fast_global_op_promoted<'s, 'c>(
    mut regs: RegWindow<'s, '_>,
    frame: FrameRef<'s, 'c>,
    inst: NonTermInst<'s, 'c>,
) -> bool {
    if (frame.header_flags() & PROMOTED_GLOBALS) != 0 {
        let active = frame.active_ref().get();
        let mask = promoted_slots_mask(active);
        if mask != 0 {
            let raw = inst.raw();
            let tables = frame.tables();
            let regs_slice = regs.as_slice_mut(&tables);
            let num_off = crate::value::DoubleOffset::pinned();
            let caches = frame.bytecode().reg_code.global_caches();
            match raw.op {
                RegOp::BinaryGlobal => {
                    let op_code = raw.flags & 0x1f;
                    let rhs_kind = raw.flags >> 5;
                    if raw.imm >= 2 {
                        let store_mode = raw.imm as u8;
                        let slot = if store_mode == 3 {
                            usize::from(raw.a)
                        } else if store_mode == 2 {
                            usize::from(caches[usize::from(raw.b)].mirror_slot)
                        } else {
                            usize::from(NO_REG)
                        };
                        if mask_has_slot(mask, slot)
                            && let Some(left) = regs_slice[slot].as_number_pinned(num_off)
                        {
                            let rhs_idx = usize::from(raw.c);
                            let right = match rhs_kind {
                                1 if active.fast_read_slot_hot(rhs_idx) => {
                                    regs_slice[rhs_idx].as_number_pinned(num_off)
                                }
                                2 => tables
                                    .constants()
                                    .get(rhs_idx)
                                    .and_then(|v| v.as_number_pinned(num_off)),
                                0 => {
                                    let rslot = usize::from(caches[rhs_idx].mirror_slot);
                                    if mask_has_slot(mask, rslot) {
                                        regs_slice[rslot].as_number_pinned(num_off)
                                    } else {
                                        None
                                    }
                                }
                                _ => None,
                            };
                            if let Some(right) = right
                                && let Some(n) = fast_binary_global_number(op_code, left, right)
                            {
                                store_number_slot_pinned(&mut regs_slice[slot], n, num_off);
                                return true;
                            }
                        }
                    } else {
                        let dst = usize::from(raw.a);
                        if raw.imm == 0 || active.fast_assign_slot_hot(dst) {
                            let pair = if rhs_kind == 3 {
                                let lhs_idx = usize::from(raw.b);
                                let rslot = usize::from(caches[usize::from(raw.c)].mirror_slot);
                                if active.fast_read_slot_hot(lhs_idx) && mask_has_slot(mask, rslot)
                                {
                                    regs_slice[lhs_idx]
                                        .as_number_pinned(num_off)
                                        .zip(regs_slice[rslot].as_number_pinned(num_off))
                                } else {
                                    None
                                }
                            } else {
                                let lslot = usize::from(caches[usize::from(raw.b)].mirror_slot);
                                if mask_has_slot(mask, lslot)
                                    && let Some(left) = regs_slice[lslot].as_number_pinned(num_off)
                                {
                                    let rhs_idx = usize::from(raw.c);
                                    let right = match rhs_kind {
                                        0 => {
                                            let rslot = usize::from(caches[rhs_idx].mirror_slot);
                                            if mask_has_slot(mask, rslot) {
                                                regs_slice[rslot].as_number_pinned(num_off)
                                            } else {
                                                None
                                            }
                                        }
                                        1 if active.fast_read_slot_hot(rhs_idx) => {
                                            regs_slice[rhs_idx].as_number_pinned(num_off)
                                        }
                                        2 => tables
                                            .constants()
                                            .get(rhs_idx)
                                            .and_then(|v| v.as_number_pinned(num_off)),
                                        _ => None,
                                    };
                                    right.map(|right| (left, right))
                                } else {
                                    None
                                }
                            };
                            if let Some((left, right)) = pair
                                && let Some(n) = fast_binary_global_number(op_code, left, right)
                            {
                                store_number_slot_pinned(&mut regs_slice[dst], n, num_off);
                                return true;
                            }
                        }
                    }
                }
                RegOp::UpdateGlobal => {
                    let kind = raw.flags >> 2;
                    let slot = if kind == 1 {
                        usize::from(raw.b)
                    } else if kind == 0 {
                        usize::from(caches[raw.imm as usize].mirror_slot)
                    } else {
                        usize::from(NO_REG)
                    };
                    if mask_has_slot(mask, slot)
                        && let Some(cur) = regs_slice[slot].as_number_pinned(num_off)
                    {
                        let delta = match decode_update_op(raw.flags & 0x03) {
                            qjs_ast::UpdateOp::Increment => 1.0,
                            qjs_ast::UpdateOp::Decrement => -1.0,
                        };
                        store_number_slot_pinned(&mut regs_slice[slot], cur + delta, num_off);
                        return true;
                    }
                }
                RegOp::StoreGlobalSloppy | RegOp::StoreGlobalStrict => {
                    let slot = if raw.op == RegOp::StoreGlobalSloppy {
                        usize::from(raw.b)
                    } else {
                        usize::from(caches[raw.imm as usize].mirror_slot)
                    };
                    if mask_has_slot(mask, slot) {
                        let src = usize::from(raw.a);
                        if let Some(n) = regs_slice[src].as_number_pinned(num_off) {
                            store_number_slot_pinned(&mut regs_slice[slot], n, num_off);
                            return true;
                        }
                        if src != slot {
                            let val = std::mem::replace(&mut regs_slice[src], Value::undefined());
                            store_slot(&mut regs_slice[slot], val);
                        }
                        return true;
                    }
                }
                RegOp::LoadGlobal => {
                    let slot = usize::from(caches[raw.imm as usize].mirror_slot);
                    if mask_has_slot(mask, slot) {
                        copy_reg_slot_fast(regs_slice, usize::from(raw.a), slot);
                        return true;
                    }
                }
                _ => {}
            }
        }
    }
    try_fast_global_op_promoted_slow(regs, frame, inst)
}

#[inline(never)]
fn try_fast_global_op_promoted_slow<'s, 'c>(
    mut regs: RegWindow<'s, '_>,
    frame: FrameRef<'s, 'c>,
    inst: NonTermInst<'s, 'c>,
) -> bool {
    let raw = inst.raw();
    if (frame.header_flags() & PROMOTED_GLOBALS) == 0 {
        // `PROMOTED_RO_UPVALUES`: reads cannot mutate any upvalue cell; global
        // writes must exit the segment so RO upvalues are demoted before
        // `globalThis` is mutated.
        let tables = frame.tables();
        let regs_slice = regs.as_slice_mut(&tables);
        let active = frame.active_ref().get();
        let meta = frame.meta();
        let reg_code = &frame.bytecode().reg_code;
        return match raw.op {
            RegOp::LoadGlobal => {
                let cache = &reg_code.global_caches()[raw.imm as usize];
                if !meta.can_fast_read_global(active, cache) {
                    return false;
                }
                cache.try_load_into(meta.realm(), &mut regs_slice[raw.a as usize])
            }
            RegOp::BinaryGlobal if raw.imm < 2 => {
                try_binary_global_op(regs_slice, active, meta, reg_code, tables.constants(), raw)
            }
            _ => false,
        };
    }
    let active = frame.active_ref().get();
    let tables = frame.tables();
    let regs_slice = regs.as_slice_mut(&tables);
    let promoted_cache = frame.cold().and_then(|c| c.promoted_globals.as_deref());
    if raw.op == RegOp::BinaryGlobal {
        return try_binary_global_promoted(
            regs_slice,
            active,
            &frame.bytecode().reg_code,
            frame.realm(),
            tables.constants(),
            promoted_cache,
            raw,
        );
    }
    match raw.op {
        RegOp::StoreGlobalSloppy => {
            let slot = usize::from(raw.b);
            if is_promoted_mirror_slot(active, slot) {
                let src = usize::from(raw.a);
                if let Some(n) = regs_slice[src].as_number() {
                    if !regs_slice[slot].overwrite_if_number(n) {
                        store_slot(&mut regs_slice[slot], Value::number(n));
                    }
                    return true;
                }
                if src != slot {
                    let val = std::mem::replace(&mut regs_slice[src], Value::undefined());
                    store_slot(&mut regs_slice[slot], val);
                }
                return true;
            }
            if let Some(cell_bits) = promoted_cache.and_then(|p| p.extra_slot(raw.imm as usize))
                && let Some(n) = regs_slice[usize::from(raw.a)].as_number()
            {
                cell_bits.set(n.to_bits());
                return true;
            }
            false
        }
        RegOp::StoreLocalOrGlobalSloppy => {
            let cidx = raw.imm as usize;
            let cache = &frame.bytecode().reg_code.global_caches()[cidx];
            let fslot = raw.b;
            if cache.sloppy_fallback_slot != fslot
                || usize::from(fslot) >= 128
                || (active.local_init_mask & (1_u128 << fslot)) != 0
            {
                return false;
            }
            if let Some(cell_bits) = promoted_cache.and_then(|p| p.extra_slot(cidx))
                && let Some(n) = regs_slice[usize::from(raw.a)].as_number()
            {
                cell_bits.set(n.to_bits());
                return true;
            }
            false
        }
        RegOp::UpdateGlobal => {
            let cidx = raw.imm as usize;
            let cache = &frame.bytecode().reg_code.global_caches()[cidx];
            let kind = raw.flags >> 2;
            let slot = if kind == 1 {
                usize::from(raw.b)
            } else if kind == 0 {
                usize::from(cache.mirror_slot)
            } else {
                let fslot = raw.b;
                if cache.sloppy_fallback_slot != fslot
                    || usize::from(fslot) >= 128
                    || (active.local_init_mask & (1_u128 << fslot)) != 0
                {
                    return false;
                }
                usize::from(NO_REG)
            };
            if is_promoted_mirror_slot(active, slot)
                && let Some(cur) = regs_slice[slot].as_number()
            {
                let delta = match decode_update_op(raw.flags & 0x03) {
                    qjs_ast::UpdateOp::Increment => 1.0,
                    qjs_ast::UpdateOp::Decrement => -1.0,
                };
                regs_slice[slot].overwrite_if_number(cur + delta);
                return true;
            }
            if let Some(cell_bits) = promoted_cache.and_then(|p| p.extra_slot(cidx)) {
                let delta = match decode_update_op(raw.flags & 0x03) {
                    qjs_ast::UpdateOp::Increment => 1.0,
                    qjs_ast::UpdateOp::Decrement => -1.0,
                };
                cell_bits.set((f64::from_bits(cell_bits.get()) + delta).to_bits());
                return true;
            }
            false
        }
        RegOp::StoreGlobalStrict => {
            let slot = usize::from(
                frame.bytecode().reg_code.global_caches()[raw.imm as usize].mirror_slot,
            );
            if is_promoted_mirror_slot(active, slot) {
                let src = usize::from(raw.a);
                if let Some(n) = regs_slice[src].as_number() {
                    if !regs_slice[slot].overwrite_if_number(n) {
                        store_slot(&mut regs_slice[slot], Value::number(n));
                    }
                    return true;
                }
                if src != slot {
                    let val = std::mem::replace(&mut regs_slice[src], Value::undefined());
                    store_slot(&mut regs_slice[slot], val);
                }
                return true;
            }
            if let Some(cell_bits) = promoted_cache.and_then(|p| p.extra_slot(raw.imm as usize))
                && let Some(n) = regs_slice[usize::from(raw.a)].as_number()
            {
                cell_bits.set(n.to_bits());
                return true;
            }
            false
        }
        RegOp::LoadGlobal => {
            let cache = &frame.bytecode().reg_code.global_caches()[raw.imm as usize];
            let slot = usize::from(cache.mirror_slot);
            if is_promoted_mirror_slot(active, slot) {
                copy_reg_slot_fast(regs_slice, usize::from(raw.a), slot);
                return true;
            }
            if let Some(cell_bits) = promoted_cache.and_then(|p| p.extra_slot(raw.imm as usize)) {
                let n = f64::from_bits(cell_bits.get());
                let dst = usize::from(raw.a);
                if !regs_slice[dst].overwrite_if_number(n) {
                    store_slot(&mut regs_slice[dst], Value::number(n));
                }
                return true;
            }
            if !frame.meta().can_fast_read_global(active, cache) {
                return false;
            }
            cache.try_load_into(frame.realm(), &mut regs_slice[usize::from(raw.a)])
        }
        _ => false,
    }
}

#[inline(always)]
fn try_binary_global_promoted(
    regs_slice: &mut [Value],
    active: &ActiveFrameCache,
    reg_code: &crate::bytecode::reg_code::RegCode,
    realm: &crate::context::Realm,
    constants: &[Value],
    promoted_cache: Option<&crate::bytecode::vm::promoted_globals::PromotedGlobalsCache>,
    raw: &RegInst,
) -> bool {
    let op_code = raw.flags & 0x1f;
    let rhs_kind = raw.flags >> 5;
    if raw.imm >= 2 {
        let store_mode = raw.imm as u8;
        let lhs_cidx = raw.b as usize;
        let lhs_cache = &reg_code.global_caches()[lhs_cidx];
        let slot = match store_mode {
            3 => usize::from(raw.a),
            2 => usize::from(lhs_cache.mirror_slot),
            4 => {
                let fslot = raw.a;
                if lhs_cache.sloppy_fallback_slot != fslot
                    || usize::from(fslot) >= 128
                    || (active.local_init_mask & (1_u128 << fslot)) != 0
                {
                    return false;
                }
                usize::from(NO_REG)
            }
            _ => return false,
        };
        let (left, extra_dst) = if is_promoted_mirror_slot(active, slot) {
            let Some(n) = regs_slice[slot].as_number() else {
                return false;
            };
            (n, None)
        } else if let Some(cell_bits) = promoted_cache.and_then(|p| p.extra_slot(lhs_cidx)) {
            (f64::from_bits(cell_bits.get()), Some(cell_bits))
        } else {
            return false;
        };
        let rhs_idx = usize::from(raw.c);
        let right = match rhs_kind {
            1 => {
                if !active.fast_read_slot_hot(rhs_idx) {
                    return false;
                }
                let Some(n) = regs_slice[rhs_idx].as_number() else {
                    return false;
                };
                n
            }
            2 => {
                let Some(n) = constants.get(rhs_idx).and_then(Value::as_number) else {
                    return false;
                };
                n
            }
            0 => {
                let rhs_cache = &reg_code.global_caches()[rhs_idx];
                let rslot = usize::from(rhs_cache.mirror_slot);
                if is_promoted_mirror_slot(active, rslot) {
                    let Some(n) = regs_slice[rslot].as_number() else {
                        return false;
                    };
                    n
                } else if let Some(cell_bits) = promoted_cache.and_then(|p| p.extra_slot(rhs_idx)) {
                    f64::from_bits(cell_bits.get())
                } else {
                    let Some(n) = rhs_cache.try_load_number(realm) else {
                        return false;
                    };
                    n
                }
            }
            _ => return false,
        };
        if let Some(n) = fast_binary_global_number(op_code, left, right) {
            if let Some(cell_bits) = extra_dst {
                cell_bits.set(n.to_bits());
            } else {
                regs_slice[slot].overwrite_if_number(n);
            }
            return true;
        }
        let op = decode_binary_op(op_code);
        if let Some(cell_bits) = extra_dst {
            let Some(val) = eval_binary_global_value_cold(op, left, right) else {
                return false;
            };
            let Some(n) = val.as_number() else {
                return false;
            };
            cell_bits.set(n.to_bits());
            return true;
        }
        let Some(val) = eval_binary_global_value_cold(op, left, right) else {
            return false;
        };
        store_slot(&mut regs_slice[slot], val);
        return true;
    }

    // Non-in-place `BinaryGlobal` while promoted: read any promoted operand
    // from `regs[mirror_slot]` / `extra_slots` so it never observes stale `globalThis`.
    let read_global = |idx: usize| -> Option<f64> {
        let cache = &reg_code.global_caches()[idx];
        let slot = usize::from(cache.mirror_slot);
        if is_promoted_mirror_slot(active, slot) {
            regs_slice[slot].as_number()
        } else if let Some(cell_bits) = promoted_cache.and_then(|p| p.extra_slot(idx)) {
            Some(f64::from_bits(cell_bits.get()))
        } else {
            cache.try_load_number(realm)
        }
    };
    let (left, right) = if rhs_kind == 3 {
        let lhs_idx = usize::from(raw.b);
        if !active.fast_read_slot_hot(lhs_idx) {
            return false;
        }
        let Some(l) = regs_slice[lhs_idx].as_number() else {
            return false;
        };
        let Some(r) = read_global(usize::from(raw.c)) else {
            return false;
        };
        (l, r)
    } else {
        let Some(l) = read_global(usize::from(raw.b)) else {
            return false;
        };
        let rhs_idx = usize::from(raw.c);
        let r = match rhs_kind {
            0 => {
                let Some(n) = read_global(rhs_idx) else {
                    return false;
                };
                n
            }
            1 => {
                if !active.fast_read_slot_hot(rhs_idx) {
                    return false;
                }
                let Some(n) = regs_slice[rhs_idx].as_number() else {
                    return false;
                };
                n
            }
            _ => {
                let Some(n) = constants.get(rhs_idx).and_then(Value::as_number) else {
                    return false;
                };
                n
            }
        };
        (l, r)
    };
    let dst = usize::from(raw.a);
    if raw.imm != 0 && !active.fast_assign_slot_hot(dst) {
        return false;
    }
    if let Some(n) = fast_binary_global_number(op_code, left, right) {
        if !regs_slice[dst].overwrite_if_number(n) {
            store_slot(&mut regs_slice[dst], Value::number(n));
        }
        return true;
    }
    let Some(val) = eval_binary_global_value_cold(decode_binary_op(op_code), left, right) else {
        return false;
    };
    store_slot(&mut regs_slice[dst], val);
    true
}

#[cold]
#[inline(never)]
fn read_captured_number_slow(
    active: &ActiveFrameCache,
    meta: FrameMeta<'_>,
    slot: usize,
) -> Option<f64> {
    read_captured_number_inline(active, meta, slot)
}

#[cold]
#[inline(never)]
fn eval_binary_global_value_cold(op: qjs_ast::BinaryOp, left: f64, right: f64) -> Option<Value> {
    crate::bytecode::vm_props::fast_number_binary_numbers(left, op, right)
}

#[inline(never)]
fn try_binary_global_inplace(
    regs: &[Value],
    active: &ActiveFrameCache,
    meta: FrameMeta<'_>,
    reg_code: &crate::bytecode::reg_code::RegCode,
    constants: &[Value],
    raw: &RegInst,
) -> bool {
    let op = decode_binary_op(raw.flags & 0x1f);
    let rhs_kind = raw.flags >> 5;
    let store_mode = raw.imm as u8;
    let lhs_cache = &reg_code.global_caches()[raw.b as usize];
    if !meta.can_fast_read_global(active, lhs_cache) {
        return false;
    }
    let mirror_slot = match store_mode {
        2 => lhs_cache.mirror_slot,
        3 => raw.a,
        _ => {
            let slot = raw.a;
            if lhs_cache.sloppy_fallback_slot != slot
                || meta.is_local_initialized(active, slot as usize)
            {
                return false;
            }
            NO_REG
        }
    };
    let hf = meta.header_flags();
    let realm = meta.realm();
    let realm_gen = realm.binding_cells().generation();
    let rhs_idx = raw.c as usize;
    let right = match rhs_kind {
        0 => {
            let rhs_cache = &reg_code.global_caches()[rhs_idx];
            if !meta.can_fast_read_global(active, rhs_cache) {
                return false;
            }
            let Some(n) = rhs_cache.try_load_number(realm) else {
                return false;
            };
            n
        }
        1 => {
            if active.fast_read_slot_hot(rhs_idx) {
                let Some(n) = regs[rhs_idx].as_number() else {
                    return false;
                };
                n
            } else if (hf & CLEAN_GLOBAL_SCRIPT) != 0
                && !active.has_binding_scope()
                && active.realm_binding_generation == realm_gen
                && has_realm_slot_bit(active.realm_binding_slots, rhs_idx)
                && let Some(n) = meta
                    .cold_local_upvalues()
                    .and_then(|u| u.get(rhs_idx))
                    .and_then(Option::as_ref)
                    .and_then(crate::binding::BindingCell::number_if_active_object_route)
            {
                n
            } else {
                let Some(n) = read_captured_number_slow(active, meta, rhs_idx) else {
                    return false;
                };
                n
            }
        }
        _ => {
            let Some(n) = constants.get(rhs_idx).and_then(crate::Value::as_number) else {
                return false;
            };
            n
        }
    };
    let realm_cell = if (hf & CLEAN_GLOBAL_SCRIPT) != 0
        && mirror_slot != NO_REG
        && active.realm_binding_generation == realm_gen
        && has_realm_slot_bit(active.realm_binding_slots, mirror_slot as usize)
    {
        meta.cold_local_upvalues()
            .and_then(|u| u.get(mirror_slot as usize))
            .and_then(Option::as_ref)
    } else {
        None
    };
    lhs_cache.try_modify_number_inplace(hf, realm, realm_gen, mirror_slot, realm_cell, op, right)
}

#[cold]
#[inline(never)]
fn try_binary_global_non_number_cold(
    regs: &mut [Value],
    active: &ActiveFrameCache,
    meta: FrameMeta<'_>,
    reg_code: &crate::bytecode::reg_code::RegCode,
    constants: &[Value],
    raw: &RegInst,
) -> bool {
    let op = decode_binary_op(raw.flags & 0x1f);
    let rhs_kind = raw.flags >> 5;
    let realm = meta.realm();
    let mut tmp_left = Value::undefined();
    let mut tmp_right = Value::undefined();
    let read_local = |slot: usize, dst: &mut Value| -> bool {
        if active.fast_read_slot_hot(slot) {
            store_slot(
                dst,
                crate::bytecode::frame_bank::clone_value_fast(&regs[slot]),
            );
            true
        } else if (meta.header_flags() & crate::bytecode::frame_bank::FAST_CAPTURED_CELLS) != 0
            && slot < crate::bytecode::frame_bank::FAST_RECEIVED_INDEX_BITS
        {
            let idx = meta.bytecode().fast_received_index[slot];
            idx != u8::MAX
                && meta
                    .callee_fn()
                    .and_then(|owner| owner.upvalues.get(usize::from(idx)))
                    .is_some_and(|cell| cell.copy_value_into(dst))
        } else {
            false
        }
    };
    let read_global = |idx: usize, dst: &mut Value| -> bool {
        let cache = &reg_code.global_caches()[idx];
        meta.can_fast_read_global(active, cache) && cache.try_load_into(realm, dst)
    };
    let loaded = if rhs_kind == 3 {
        read_local(raw.b as usize, &mut tmp_left) && read_global(raw.c as usize, &mut tmp_right)
    } else {
        read_global(raw.b as usize, &mut tmp_left)
            && match rhs_kind {
                0 => read_global(raw.c as usize, &mut tmp_right),
                1 => read_local(raw.c as usize, &mut tmp_right),
                _ => {
                    if let Some(c) = constants.get(raw.c as usize) {
                        store_slot(
                            &mut tmp_right,
                            crate::bytecode::frame_bank::clone_value_fast(c),
                        );
                        true
                    } else {
                        false
                    }
                }
            }
    };
    if !loaded {
        return false;
    }
    let Some(value) = crate::operations::eval_binary_without_env(&tmp_left, op, &tmp_right) else {
        return false;
    };
    let dst = raw.a as usize;
    if raw.imm != 0 {
        if active.fast_assign_slot_hot(dst) {
            store_slot(&mut regs[dst], value);
            true
        } else {
            try_assign_captured_value(active, meta, dst, value)
        }
    } else {
        store_slot(&mut regs[dst], value);
        true
    }
}

#[inline(never)]
fn try_binary_global_op(
    regs: &mut [Value],
    active: &ActiveFrameCache,
    meta: FrameMeta<'_>,
    reg_code: &crate::bytecode::reg_code::RegCode,
    constants: &[Value],
    raw: &RegInst,
) -> bool {
    let op = decode_binary_op(raw.flags & 0x1f);
    let rhs_kind = raw.flags >> 5;
    let (left, right) = if rhs_kind == 3 {
        let lhs_idx = raw.b as usize;
        let left = if active.fast_read_slot_hot(lhs_idx) {
            let Some(n) = regs[lhs_idx].as_number() else {
                return try_binary_global_non_number_cold(
                    regs, active, meta, reg_code, constants, raw,
                );
            };
            n
        } else {
            let Some(n) = read_captured_number_slow(active, meta, lhs_idx) else {
                return try_binary_global_non_number_cold(
                    regs, active, meta, reg_code, constants, raw,
                );
            };
            n
        };
        let rhs_cache = &reg_code.global_caches()[raw.c as usize];
        if !meta.can_fast_read_global(active, rhs_cache) {
            return false;
        }
        let Some(right) = rhs_cache.try_load_number(meta.realm()) else {
            return try_binary_global_non_number_cold(regs, active, meta, reg_code, constants, raw);
        };
        (left, right)
    } else {
        let lhs_cache = &reg_code.global_caches()[raw.b as usize];
        if !meta.can_fast_read_global(active, lhs_cache) {
            return false;
        }
        let Some(left) = lhs_cache.try_load_number(meta.realm()) else {
            return try_binary_global_non_number_cold(regs, active, meta, reg_code, constants, raw);
        };
        let rhs_idx = raw.c as usize;
        let right = match rhs_kind {
            0 => {
                let rhs_cache = &reg_code.global_caches()[rhs_idx];
                if !meta.can_fast_read_global(active, rhs_cache) {
                    return false;
                }
                let Some(n) = rhs_cache.try_load_number(meta.realm()) else {
                    return try_binary_global_non_number_cold(
                        regs, active, meta, reg_code, constants, raw,
                    );
                };
                n
            }
            1 => {
                if active.fast_read_slot_hot(rhs_idx) {
                    let Some(n) = regs[rhs_idx].as_number() else {
                        return try_binary_global_non_number_cold(
                            regs, active, meta, reg_code, constants, raw,
                        );
                    };
                    n
                } else {
                    let Some(n) = read_captured_number_slow(active, meta, rhs_idx) else {
                        return try_binary_global_non_number_cold(
                            regs, active, meta, reg_code, constants, raw,
                        );
                    };
                    n
                }
            }
            _ => {
                let Some(n) = constants.get(rhs_idx).and_then(crate::Value::as_number) else {
                    return try_binary_global_non_number_cold(
                        regs, active, meta, reg_code, constants, raw,
                    );
                };
                n
            }
        };
        (left, right)
    };
    let value = match op {
        qjs_ast::BinaryOp::Add => Value::number(left + right),
        qjs_ast::BinaryOp::Sub => Value::number(left - right),
        qjs_ast::BinaryOp::Mul => Value::number(left * right),
        qjs_ast::BinaryOp::BitwiseAnd => Value::number(f64::from(
            crate::to_int32_number(left) & crate::to_int32_number(right),
        )),
        qjs_ast::BinaryOp::BitwiseOr => Value::number(f64::from(
            crate::to_int32_number(left) | crate::to_int32_number(right),
        )),
        qjs_ast::BinaryOp::BitwiseXor => Value::number(f64::from(
            crate::to_int32_number(left) ^ crate::to_int32_number(right),
        )),
        _ => {
            let Some(v) = eval_binary_global_value_cold(op, left, right) else {
                return false;
            };
            v
        }
    };
    let dst = raw.a as usize;
    if raw.imm != 0 {
        if dst < 128 && (active.fast_assign_locals & (1_u128 << dst)) != 0 {
            store_slot(&mut regs[dst], value);
            true
        } else {
            try_assign_captured_value(active, meta, dst, value)
        }
    } else {
        store_slot(&mut regs[dst], value);
        true
    }
}
