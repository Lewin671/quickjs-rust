//! Outlined warm captured-cell and realm-lexical helpers for `inline_data`.
//!
//! Keeps realm-lexical mask checks, module-import/eval guards, and cold lexical
//! cell writes out of the hot captured-cell helper functions so every
//! captured-cell helper stays compact while `FAST_CAPTURED_CELLS` and
//! `read_captured_number_inline` keep their inline fast paths.

use super::super::super::frame_bank::{
    DIRECT_EVAL_WITH_STACK, DIRECT_MUTABLE_UPVALUES, HAS_GLOBAL_ROOT, HAS_INLINE_CELLS,
    HAS_MODULE_IMPORTS, HAS_REALM_LEXICALS, READONLY_UPVALUES, STRICT, store_slot,
};
use super::super::super::ir::Bytecode;
use super::super::ActiveFrameCache;
use super::FrameMeta;
use crate::{Value, function::BindingCell};

/// Single shared guard predicate for warm captured-cell access, reused by
/// `try_captured_cell_load_slow`, `read_captured_number_inline`, and
/// `with_captured_local_ref` so their invariants cannot drift.
/// Resolves a captured local cell without re-checking `FAST_CAPTURED_CELLS`.
/// Checks the direct `local_upvalue_cell` fast path before `cold.indexed_cell_slots`
/// so frames without a binding scope avoid an extra `ColdFrame` pointer chase
/// and `u128` mask on every load.
#[inline(always)]
pub(super) fn warm_captured_cell_core_inline<'r, const CHECK_REALM_LEXICAL: bool>(
    active: &ActiveFrameCache,
    meta: FrameMeta<'r>,
    slot: usize,
    flags: u32,
    check_indexed_fallback: bool,
) -> Option<&'r BindingCell> {
    if slot >= 128 || (flags & DIRECT_EVAL_WITH_STACK) != 0 {
        return None;
    }
    let bit = 1_u128 << slot;
    if !active.has_binding_scope()
        && !meta.bytecode().contains_direct_eval()
        && meta.scope_cursor_is_none()
        && (((flags & HAS_GLOBAL_ROOT) == 0
            && (flags & (READONLY_UPVALUES | DIRECT_MUTABLE_UPVALUES | HAS_INLINE_CELLS)) != 0)
            || (active.initialized_mutable_slots & bit) != 0
            || ((active.realm_binding_slots & bit) != 0
                && meta.realm().binding_cells().generation() == active.realm_binding_generation))
    {
        return meta.local_upvalue_cell(slot);
    }
    if check_indexed_fallback && (meta.indexed_cell_slots() & bit) != 0 {
        return meta.local_upvalue_cell(slot);
    }
    if CHECK_REALM_LEXICAL && (flags & HAS_REALM_LEXICALS) != 0 {
        return realm_lexical_cell_inline(active, meta, slot, flags);
    }
    None
}

#[inline(never)]
pub(super) fn warm_captured_cell_core<'r>(
    active: &ActiveFrameCache,
    meta: FrameMeta<'r>,
    slot: usize,
    flags: u32,
    check_indexed_fallback: bool,
) -> Option<&'r BindingCell> {
    warm_captured_cell_core_inline::<true>(active, meta, slot, flags, check_indexed_fallback)
}

#[inline(always)]
fn realm_lexical_cell_inline<'r>(
    active: &ActiveFrameCache,
    meta: FrameMeta<'r>,
    slot: usize,
    flags: u32,
) -> Option<&'r BindingCell> {
    if slot < 128
        && (flags & (DIRECT_EVAL_WITH_STACK | HAS_MODULE_IMPORTS)) == 0
        && !active.has_binding_scope()
        && meta.scope_cursor_is_none()
        && (meta.bytecode().binding_plan.realm_lexical_mask & (1_u128 << slot)) != 0
        && !meta.bytecode().contains_direct_eval()
        && !meta.bytecode().is_direct_eval_code()
        && let Some(cell) = meta.local_upvalue_cell(slot)
        && cell.metadata().kind == crate::binding::BindingKind::Lexical
    {
        return Some(cell);
    }
    None
}

#[inline(never)]
pub(super) fn try_load_realm_lexical(
    regs: &mut [Value],
    active: &ActiveFrameCache,
    meta: FrameMeta<'_>,
    dst: u16,
    slot: usize,
    flags: u32,
) -> Option<bool> {
    let cell = realm_lexical_cell_inline(active, meta, slot, flags)?;
    Some(cell.copy_value_into(&mut regs[dst as usize]))
}

#[inline(never)]
pub(super) fn can_write_lexical_cell_raw(bytecode: &Bytecode, flags: u32, slot: usize) -> bool {
    ((flags & HAS_GLOBAL_ROOT) == 0
        || ((flags & HAS_REALM_LEXICALS) != 0
            && (bytecode.binding_plan.realm_lexical_mask & (1_u128 << slot)) != 0))
        && (flags & HAS_MODULE_IMPORTS) == 0
        && !bytecode.contains_direct_eval()
        && !bytecode.is_direct_eval_code()
}

#[inline(never)]
pub(super) fn try_store_local_global_cache(
    regs: &mut [Value],
    active: &ActiveFrameCache,
    meta: FrameMeta<'_>,
    slot: usize,
    src: u16,
) -> bool {
    if (meta.header_flags() & crate::bytecode::frame_bank::PROMOTED_GLOBALS) != 0 {
        return false;
    }
    if meta.has_global_binding_root()
        && meta.fast_global_guards(active)
        && meta
            .bytecode()
            .reg_code
            .local_global_caches
            .get(slot)
            .is_some_and(Option::is_some)
    {
        let value = std::mem::replace(&mut regs[src as usize], Value::undefined());
        let cache = meta.bytecode().reg_code.local_global_caches[slot]
            .as_ref()
            .expect("verified local global cache");
        match cache.try_store_in_realm(meta.realm(), value) {
            Ok(()) => return true,
            Err(restored) => {
                regs[src as usize] = restored;
            }
        }
    }
    false
}

#[cold]
#[inline(never)]
pub(super) fn try_captured_cell_assign_slow(
    regs: &mut [Value],
    active: &ActiveFrameCache,
    meta: FrameMeta<'_>,
    slot: usize,
    src: u16,
    hf: u32,
) -> bool {
    let bit = 1_u128 << slot;
    if (active.fast_assign_locals & bit) != 0 {
        let value = std::mem::replace(&mut regs[src as usize], Value::undefined());
        store_slot(&mut regs[slot], value);
        crate::diagnostics::count!(authoritative_assign_local_hits);
        return true;
    }
    if (hf & HAS_GLOBAL_ROOT) != 0 && try_store_local_global_cache(regs, active, meta, slot, src) {
        return true;
    }
    if !meta.direct_eval_with_stack() && !active.has_binding_scope() && meta.scope_cursor_is_none()
    {
        if (active.initialized_mutable_slots & bit) != 0 {
            let value = std::mem::replace(&mut regs[src as usize], Value::undefined());
            if let Some(cell) = meta.local_upvalue_cell(slot) {
                cell.replace_initialized_mutable(value);
                return true;
            }
            regs[src as usize] = value;
        } else if can_write_lexical_cell_raw(meta.bytecode(), hf, slot) {
            let value = std::mem::replace(&mut regs[src as usize], Value::undefined());
            if let Some(cell) = meta.local_upvalue_cell(slot) {
                match cell.try_replace_initialized_lexical(value) {
                    Ok(()) => return true,
                    Err(restored) => {
                        regs[src as usize] = restored;
                    }
                }
            } else {
                regs[src as usize] = value;
            }
        }
    }
    false
}

#[inline(never)]
pub(super) fn try_store_const_local_global_cache(
    active: &ActiveFrameCache,
    meta: FrameMeta<'_>,
    constants: &[Value],
    slot: usize,
    const_idx: usize,
) -> bool {
    if (meta.header_flags() & crate::bytecode::frame_bank::PROMOTED_GLOBALS) != 0 {
        return false;
    }
    if meta.has_global_binding_root()
        && meta.fast_global_guards(active)
        && let Some(Some(cache)) = meta.bytecode().reg_code.local_global_caches.get(slot)
        && let Some(constant) = constants.get(const_idx)
    {
        let value = crate::bytecode::vm_bindings::clone_local_value(constant);
        return cache.try_store_in_realm(meta.realm(), value).is_ok();
    }
    false
}

#[inline(never)]
pub(super) fn try_store_const_captured_cell(
    active: &ActiveFrameCache,
    meta: FrameMeta<'_>,
    constants: &[Value],
    slot: usize,
    const_idx: usize,
) -> bool {
    if (meta.header_flags() & HAS_GLOBAL_ROOT) != 0
        && try_store_const_local_global_cache(active, meta, constants, slot, const_idx)
    {
        return true;
    }
    let bit = 1_u128 << slot;
    if !meta.direct_eval_with_stack()
        && !active.has_binding_scope()
        && meta.scope_cursor_is_none()
        && let Some(constant) = constants.get(const_idx)
    {
        if (active.initialized_mutable_slots & bit) != 0 {
            if let Some(cell) = meta.local_upvalue_cell(slot) {
                let value = crate::bytecode::vm_bindings::clone_local_value(constant);
                cell.replace_initialized_mutable(value);
                return true;
            }
        } else if can_write_lexical_cell_raw(meta.bytecode(), meta.header_flags(), slot)
            && let Some(cell) = meta.local_upvalue_cell(slot)
        {
            let value = crate::bytecode::vm_bindings::clone_local_value(constant);
            if cell.try_replace_initialized_lexical(value).is_ok() {
                return true;
            }
        }
    }
    false
}

#[inline(never)]
pub(super) fn try_store_inline_cell_value(
    active: &ActiveFrameCache,
    meta: FrameMeta<'_>,
    slot: usize,
    value: Value,
) -> Result<(), Value> {
    let flags = meta.header_flags();
    if (flags & HAS_INLINE_CELLS) == 0 || slot >= 64 {
        return Err(value);
    }
    let Some(cell) = meta.inline_cell(slot) else {
        return Err(value);
    };
    if (active.initialized_mutable_slots & (1_u128 << slot)) != 0 {
        cell.replace_initialized_mutable(value);
        return Ok(());
    }
    if !cell.is_initialized() {
        return cell.try_initialize(value);
    }
    if cell.metadata().kind == crate::binding::BindingKind::Lexical {
        return cell.try_replace_initialized_lexical(value);
    }
    let strict = (flags & STRICT) != 0;
    if cell.check_assignment(strict).is_err() {
        return Err(value);
    }
    let res = cell.assign(value, strict);
    debug_assert!(res.is_ok());
    Ok(())
}

#[inline(never)]
pub(super) fn try_store_inline_cell_reg(
    regs: &mut [Value],
    active: &ActiveFrameCache,
    meta: FrameMeta<'_>,
    slot: usize,
    src: u16,
) -> bool {
    let flags = meta.header_flags();
    if (flags & HAS_INLINE_CELLS) == 0 || slot >= 64 {
        return false;
    }
    let Some(cell) = meta.inline_cell(slot) else {
        return false;
    };
    if (active.initialized_mutable_slots & (1_u128 << slot)) != 0 {
        let value = std::mem::replace(&mut regs[src as usize], Value::undefined());
        cell.replace_initialized_mutable(value);
        return true;
    }
    if !cell.is_initialized() {
        let value = std::mem::replace(&mut regs[src as usize], Value::undefined());
        match cell.try_initialize(value) {
            Ok(()) => return true,
            Err(restored) => {
                regs[src as usize] = restored;
                return false;
            }
        }
    }
    if cell.metadata().kind == crate::binding::BindingKind::Lexical {
        let value = std::mem::replace(&mut regs[src as usize], Value::undefined());
        match cell.try_replace_initialized_lexical(value) {
            Ok(()) => return true,
            Err(restored) => {
                regs[src as usize] = restored;
                return false;
            }
        }
    }
    let strict = (flags & STRICT) != 0;
    if cell.check_assignment(strict).is_err() {
        return false;
    }
    let value = std::mem::replace(&mut regs[src as usize], Value::undefined());
    let res = cell.assign(value, strict);
    debug_assert!(res.is_ok());
    true
}

#[inline(never)]
pub(super) fn try_store_const_inline_cell(
    active: &ActiveFrameCache,
    meta: FrameMeta<'_>,
    constants: &[Value],
    slot: usize,
    const_idx: usize,
) -> bool {
    if (meta.header_flags() & HAS_INLINE_CELLS) == 0 || slot >= 64 {
        return false;
    }
    let Some(constant) = constants.get(const_idx) else {
        return false;
    };
    let value = crate::bytecode::vm_bindings::clone_local_value(constant);
    try_store_inline_cell_value(active, meta, slot, value).is_ok()
}

/// Callback-free fast path for `LoadLocalOrUndefined` inside `run_frame_dispatch`.
#[inline(never)]
pub(in crate::bytecode::vm) fn try_load_local_or_undefined<'s, 'c>(
    mut regs: super::super::unchecked::RegWindow<'s, '_>,
    frame: super::super::unchecked::FrameRef<'s, 'c>,
    inst: super::super::unchecked::NonTermInst<'s, 'c>,
) -> bool {
    let tables = frame.tables();
    let regs = regs.as_slice_mut(&tables);
    let active = frame.active_ref().get();
    let meta = frame.meta();
    let raw = inst.raw();
    let dst = raw.a;
    let slot = raw.b as usize;
    if slot < 128 && (active.authoritative_slots & (1_u128 << slot)) != 0 {
        if (active.local_init_mask & (1_u128 << slot)) != 0 {
            crate::bytecode::frame_bank::copy_reg_slot_fast(regs, dst as usize, slot);
        } else {
            crate::bytecode::frame_bank::clear_slot(&mut regs[dst as usize]);
        }
        return true;
    }
    if let Some(cell) = super::warm_captured_cell::<false>(active, meta, slot, true) {
        if cell.copy_value_into(&mut regs[dst as usize]) {
            return true;
        }
        crate::bytecode::frame_bank::clear_slot(&mut regs[dst as usize]);
        return true;
    }
    false
}

#[inline(never)]
pub(super) fn try_assign_lexical_cell_value(
    meta: FrameMeta<'_>,
    slot: usize,
    value: Value,
) -> bool {
    if can_write_lexical_cell_raw(meta.bytecode(), meta.header_flags(), slot)
        && let Some(cell) = meta.local_upvalue_cell(slot)
    {
        return cell.try_replace_initialized_lexical(value).is_ok();
    }
    false
}

#[cold]
#[inline(never)]
pub(super) fn try_captured_cell_load_cold(
    regs: &mut [Value],
    active: &ActiveFrameCache,
    meta: FrameMeta<'_>,
    dst: u16,
    slot: usize,
    flags: u32,
) -> bool {
    if (flags & DIRECT_EVAL_WITH_STACK) == 0 {
        let bit = 1_u128 << slot;
        if (meta.indexed_cell_slots() & bit) != 0 {
            if let Some(cell) = meta.local_upvalue_cell(slot)
                && cell.copy_value_into(&mut regs[dst as usize])
            {
                crate::diagnostics::count!(indexed_cell_reads);
                return true;
            }
        } else if !active.has_binding_scope()
            && !meta.bytecode().contains_direct_eval()
            && meta.scope_cursor_is_none()
        {
            if (active.initialized_mutable_slots & bit) != 0
                || ((active.realm_binding_slots & bit) != 0
                    && meta.realm().binding_cells().generation() == active.realm_binding_generation)
            {
                if let Some(cell) = meta.local_upvalue_cell(slot)
                    && cell.copy_value_into(&mut regs[dst as usize])
                {
                    return true;
                }
            } else if (flags & HAS_GLOBAL_ROOT) == 0
                && !meta.bytecode().is_direct_eval_code()
                && let Some(cell) = meta.local_upvalue_cell(slot)
                && let Some(local) = meta.bytecode().locals.get(slot)
                && !local.sloppy_global_fallback
                && local.name != "this"
                && cell.copy_value_into(&mut regs[dst as usize])
            {
                return true;
            }
        }
    }
    false
}

#[inline(never)]
pub(super) fn read_captured_number_cold(
    active: &ActiveFrameCache,
    meta: FrameMeta<'_>,
    slot: usize,
    flags: u32,
) -> Option<f64> {
    if (flags & HAS_REALM_LEXICALS) != 0
        && let Some(cell) = realm_lexical_cell_inline(active, meta, slot, flags)
    {
        return cell.number_if_active_object_route();
    }
    if slot >= 128 {
        return None;
    }
    let bit = 1_u128 << slot;
    if (flags & DIRECT_EVAL_WITH_STACK) == 0 {
        if (meta.indexed_cell_slots() & bit) != 0 {
            return meta
                .local_upvalue_cell(slot)
                .and_then(|cell| cell.number_if_active_object_route());
        }
        if !active.has_binding_scope()
            && !meta.bytecode().contains_direct_eval()
            && meta.scope_cursor_is_none()
        {
            if (active.initialized_mutable_slots & bit) != 0
                || ((active.realm_binding_slots & bit) != 0
                    && meta.realm().binding_cells().generation() == active.realm_binding_generation)
            {
                return meta
                    .local_upvalue_cell(slot)
                    .and_then(|cell| cell.number_if_active_object_route());
            }
            if (flags & HAS_GLOBAL_ROOT) == 0
                && !meta.bytecode().is_direct_eval_code()
                && let Some(cell) = meta.local_upvalue_cell(slot)
                && let Some(local) = meta.bytecode().locals.get(slot)
                && !local.sloppy_global_fallback
                && local.name != "this"
            {
                return cell.number_if_active_object_route();
            }
        }
    }
    None
}
