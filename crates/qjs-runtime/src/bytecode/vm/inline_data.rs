//! Callback-free inline register, numeric, and global/cell fast paths for
//! `Vm::dispatch`.
//!
//! Hot Tier A helpers take `regs: &mut [Value]` and `active: &mut ActiveFrameCache`
//! directly (never packaged into a stack-escaped `&mut` struct) so `regs`,
//! `code`, and `pc` remain register-resident across `'dispatch`. Immutable
//! frame metadata lives in [`FrameMeta`] and is passed by shared reference
//! only to out-of-line Tier B helpers.

use super::*;
use crate::bytecode::frame_bank::{
    CLEAN_SIMPLE, CLEAN_SIMPLE_INIT_MASK_BITS, DIRECT_EVAL_WITH_STACK, DIRECT_MUTABLE_UPVALUES,
    FrameHeader, HAS_GLOBAL_ROOT, HAS_MODULE_IMPORTS, READONLY_UPVALUES, clear_slot,
    copy_reg_slot_fast, copy_value_into_slot, store_bool_slot, store_number_slot, store_slot,
};
use crate::bytecode::global_binding_cache::GlobalBindingCache;
use crate::bytecode::reg_code::{
    FLAG_BIN_ASSIGN_DST, FLAG_BIN_LHS_LOCAL, FLAG_BIN_RHS_LOCAL, FLAG_CMP_LHS_LOCAL,
    FLAG_CMP_OP_MASK, FLAG_CMP_POP_FALLTHROUGH, FLAG_CMP_RHS_LOCAL, FLAG_DST_ASSIGN_LOCAL,
    FLAG_SRC_LOCAL, FLAG_UNARY_OP_MASK, FLAG_UNARY_SRC_LOCAL, FLAG_UPDATE_OP_MASK,
    FLAG_UPDATE_POSTFIX, FLAG_UPDATE_PRODUCE_VALUE, RegCode, decode_unary_op,
};
use crate::bytecode::vm::frame_access::{
    resolve_frame_initialized_receiver, resolve_frame_scope_cursor, resolve_is_local_initialized,
    resolve_local_upvalue_cell,
};

/// Read-only frame metadata passed by `&FrameMeta` only to out-of-line Tier B
/// helpers. Deliberately excludes `regs`, `active`, `code`, and `pc` so taking
/// `&FrameMeta` never aliases or forces spills of hot dispatch state.
#[derive(Clone, Copy)]
pub(super) struct FrameMeta<'r> {
    pub(super) prefix: &'r [Value],
    pub(super) header: &'r FrameHeader,
    pub(super) bytecode: &'r Bytecode,
    pub(super) realm: &'r Realm,
    pub(super) domain: &'r crate::property::atom::AtomDomain,
    pub(super) root_env: Option<&'r crate::context::ActivationContext>,
    pub(super) is_root: bool,
}

impl<'r> FrameMeta<'r> {
    #[inline(always)]
    pub(super) fn direct_eval_with_stack(&self) -> bool {
        (self.header.flags & DIRECT_EVAL_WITH_STACK) != 0
    }

    #[inline(always)]
    pub(super) fn has_global_binding_root(&self) -> bool {
        (self.header.flags & HAS_GLOBAL_ROOT) != 0
    }

    #[inline(always)]
    pub(super) fn has_module_imports(&self) -> bool {
        (self.header.flags & HAS_MODULE_IMPORTS) != 0
    }

    #[inline(always)]
    pub(super) fn scope_cursor_is_none(&self) -> bool {
        resolve_frame_scope_cursor(self.is_root, self.header.flags, self.root_env, self.header)
            .is_none()
    }

    #[inline(always)]
    pub(super) fn indexed_cell_slots(&self) -> u128 {
        if self.has_global_binding_root() {
            0
        } else {
            self.bytecode.binding_plan.indexed_cells
        }
    }

    #[inline(always)]
    pub(super) fn local_upvalue_cell(&self, slot: usize) -> Option<&'r BindingCell> {
        resolve_local_upvalue_cell(self.prefix, self.header, self.bytecode, slot)
    }

    #[inline(always)]
    pub(super) fn is_local_initialized(&self, active: &ActiveFrameCache, slot: usize) -> bool {
        resolve_is_local_initialized(active, self.header, slot)
    }

    #[inline(always)]
    pub(super) fn is_global_object(&self, object: &Value) -> bool {
        matches!(object.view(), crate::ValueView::Object(obj) if self.realm.is_global_object(obj))
    }

    #[inline(always)]
    pub(super) fn initialized_receiver(&self) -> Option<&'r Value> {
        resolve_frame_initialized_receiver(
            self.is_root,
            self.header.flags,
            self.root_env,
            self.prefix,
            self.header,
        )
    }

    #[inline(always)]
    pub(super) fn fast_global_guards(&self, active: &ActiveFrameCache) -> bool {
        !active.has_binding_scope()
            && active.active_reference_count == 0
            && !self.direct_eval_with_stack()
            && self.scope_cursor_is_none()
            && !self.has_module_imports()
    }

    #[inline(always)]
    pub(super) fn can_fast_read_global(
        &self,
        active: &ActiveFrameCache,
        cache: &GlobalBindingCache,
    ) -> bool {
        if !self.fast_global_guards(active) {
            return false;
        }
        if !self.has_global_binding_root() {
            if cache.sloppy_fallback_slot != NO_REG
                && self.is_local_initialized(active, cache.sloppy_fallback_slot as usize)
            {
                return false;
            }
            if cache.has_global_hoist_slot {
                return false;
            }
        }
        true
    }
}

#[inline(always)]
fn set_local_under_128(
    regs: &mut [Value],
    active: &mut ActiveFrameCache,
    meta: &FrameMeta<'_>,
    slot: usize,
    value: Value,
) {
    debug_assert!(slot < 128);
    store_slot(&mut regs[slot], value);
    let bit = 1_u128 << slot;
    if (active.local_init_mask & bit) == 0 {
        debug_assert!(
            slot < CLEAN_SIMPLE_INIT_MASK_BITS || (meta.header.flags & CLEAN_SIMPLE) == 0,
            "CLEAN_SIMPLE frame must not dynamically initialize slot >= CLEAN_SIMPLE_INIT_MASK_BITS"
        );
        active.local_init_mask |= bit;
        active.recompute_fast_local_masks(
            meta.bytecode.mutable_mask(),
            meta.bytecode.locals.len(),
            meta.direct_eval_with_stack(),
        );
    }
}

/// Tier B out-of-line handler for all callback-free global binding cache ops
/// (`LoadGlobal`, `StoreGlobalStrict`, `StoreGlobalSloppy`,
/// `StoreLocalOrGlobalSloppy`, `UpdateGlobal`, `BinaryGlobal`).
#[inline(never)]
pub(super) fn try_fast_global_op(
    regs: &mut [Value],
    active: &mut ActiveFrameCache,
    meta: &FrameMeta<'_>,
    inst: &RegInst,
    reg_code: &RegCode,
    constants: &[Value],
) -> bool {
    match inst.op {
        RegOp::LoadGlobal => {
            let cache = &reg_code.global_caches[inst.imm as usize];
            if !meta.can_fast_read_global(active, cache) {
                return false;
            }
            cache.try_load_into(meta.realm, &mut regs[inst.a as usize])
        }
        RegOp::StoreGlobalStrict => {
            let cache = &reg_code.global_caches[inst.imm as usize];
            if !meta.fast_global_guards(active) {
                return false;
            }
            cache.try_store(
                regs,
                active,
                meta.header,
                meta.bytecode,
                meta.realm,
                inst.a,
                cache.mirror_slot,
            )
        }
        RegOp::StoreGlobalSloppy => {
            let cache = &reg_code.global_caches[inst.imm as usize];
            if !meta.fast_global_guards(active) {
                return false;
            }
            cache.try_store(
                regs,
                active,
                meta.header,
                meta.bytecode,
                meta.realm,
                inst.a,
                inst.b,
            )
        }
        RegOp::StoreLocalOrGlobalSloppy => {
            let cache = &reg_code.global_caches[inst.imm as usize];
            let slot = inst.b;
            if !meta.fast_global_guards(active)
                || cache.sloppy_fallback_slot != slot
                || meta.is_local_initialized(active, slot as usize)
            {
                return false;
            }
            cache.try_store(
                regs,
                active,
                meta.header,
                meta.bytecode,
                meta.realm,
                inst.a,
                NO_REG,
            )
        }
        RegOp::UpdateGlobal => {
            let cache = &reg_code.global_caches[inst.imm as usize];
            if !meta.fast_global_guards(active) {
                return false;
            }
            if !meta.has_global_binding_root() {
                if cache.sloppy_fallback_slot != NO_REG
                    && meta.is_local_initialized(active, cache.sloppy_fallback_slot as usize)
                {
                    return false;
                }
                if cache.has_global_hoist_slot {
                    return false;
                }
            }
            let op = decode_update_op(inst.flags & 0x03);
            let kind = inst.flags >> 2;
            let slot = inst.b;
            let mirror_slot = match kind {
                0 => cache.mirror_slot,
                1 => slot,
                _ => {
                    if cache.sloppy_fallback_slot != slot
                        || meta.is_local_initialized(active, slot as usize)
                    {
                        return false;
                    }
                    NO_REG
                }
            };
            cache.try_update_number(
                regs,
                active,
                meta.header,
                meta.bytecode,
                meta.realm,
                op,
                mirror_slot,
            )
        }
        RegOp::BinaryGlobal => {
            let op = decode_binary_op(inst.flags & 0x1f);
            let rhs_kind = inst.flags >> 5;
            let lhs_cache = &reg_code.global_caches[inst.b as usize];
            if !meta.can_fast_read_global(active, lhs_cache) {
                return false;
            }
            let Some(left) = lhs_cache.try_load_number(meta.realm) else {
                return false;
            };
            let rhs_idx = inst.c as usize;
            let right = match rhs_kind {
                0 => {
                    let rhs_cache = &reg_code.global_caches[rhs_idx];
                    if !meta.can_fast_read_global(active, rhs_cache) {
                        return false;
                    }
                    let Some(n) = rhs_cache.try_load_number(meta.realm) else {
                        return false;
                    };
                    n
                }
                1 => {
                    if (active.fast_read_locals & (1_u128 << rhs_idx)) != 0 {
                        let crate::ValueView::Number(n) = regs[rhs_idx].view() else {
                            return false;
                        };
                        n
                    } else {
                        let Some(n) = read_captured_number_inline(active, meta, rhs_idx) else {
                            return false;
                        };
                        n
                    }
                }
                _ => {
                    let Some(crate::ValueView::Number(n)) =
                        constants.get(rhs_idx).as_ref().map(|v| v.view())
                    else {
                        return false;
                    };
                    n
                }
            };
            let Some(value) =
                crate::bytecode::vm_props::fast_number_binary_numbers(left, op, right)
            else {
                return false;
            };
            store_slot(&mut regs[inst.a as usize], value);
            true
        }
        _ => false,
    }
}

#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
pub(super) fn try_private_load(
    regs: &mut [Value],
    active: &ActiveFrameCache,
    meta: &FrameMeta<'_>,
    dst: u16,
    slot: usize,
) -> bool {
    if active.fast_read_slot_hot(slot) {
        copy_reg_slot_fast(regs, dst as usize, slot);
        crate::diagnostics::count!(authoritative_load_local_hits);
        return true;
    }
    if slot < 128 {
        return try_captured_cell_load(regs, active, meta, dst, slot);
    }
    false
}

/// Single shared guard predicate for warm captured-cell access, reused by
/// `try_captured_cell_load`, `read_captured_number_inline`, and
/// `with_captured_local_ref` so their invariants cannot drift.
#[inline(always)]
fn warm_captured_cell<'r>(
    active: &ActiveFrameCache,
    meta: &FrameMeta<'r>,
    slot: usize,
) -> Option<&'r BindingCell> {
    if slot >= 128 {
        return None;
    }
    let flags = meta.header.flags;
    if (flags & DIRECT_EVAL_WITH_STACK) != 0
        || active.has_binding_scope()
        || meta.bytecode.contains_direct_eval()
        || !meta.scope_cursor_is_none()
    {
        return None;
    }
    if ((flags & HAS_GLOBAL_ROOT) == 0
        && (flags & (READONLY_UPVALUES | DIRECT_MUTABLE_UPVALUES)) != 0)
        || (active.initialized_mutable_slots & (1_u128 << slot)) != 0
        || ((active.realm_binding_slots & (1_u128 << slot)) != 0
            && meta.realm.binding_cells().generation() == active.realm_binding_generation)
    {
        return meta.local_upvalue_cell(slot);
    }
    None
}

/// Shared Tier-B helper for borrowing a captured local's value without cloning
/// or bouncing through `handle_segment_miss`.
///
/// Reuses `warm_captured_cell` (the exact predicate `try_captured_cell_load`
/// uses). `f` must be callback-free and must not overwrite registers that could
/// run `drop_value_cold` while the `BindingCell` borrow is held.
#[inline(always)]
pub(super) fn with_captured_local_ref<R>(
    active: &ActiveFrameCache,
    meta: &FrameMeta<'_>,
    slot: usize,
    f: impl FnOnce(&Value) -> Option<R>,
) -> Option<R> {
    let cell = warm_captured_cell(active, meta, slot)?;
    cell.with_value(f).flatten()
}

#[inline(never)]
fn try_captured_cell_load(
    regs: &mut [Value],
    active: &ActiveFrameCache,
    meta: &FrameMeta<'_>,
    dst: u16,
    slot: usize,
) -> bool {
    let flags = meta.header.flags;
    if (flags & CLEAN_SIMPLE) != 0
        && (flags & (READONLY_UPVALUES | DIRECT_MUTABLE_UPVALUES)) != 0
        && slot < CLEAN_SIMPLE_INIT_MASK_BITS
    {
        debug_assert!(
            !active.has_binding_scope()
                && !meta.bytecode.contains_direct_eval()
                && meta.scope_cursor_is_none()
                && (flags & (HAS_GLOBAL_ROOT | DIRECT_EVAL_WITH_STACK)) == 0,
            "CLEAN_SIMPLE captured-cell load invariant violated"
        );
        let idx = meta.bytecode.fast_received_index[slot];
        if idx != u8::MAX
            && let crate::ValueView::Function(owner) = (meta.prefix[0]).view()
            && let Some(cell) = owner.upvalues.get(idx as usize)
        {
            if cell.copy_value_into(&mut regs[dst as usize]) {
                #[cfg(feature = "perf-counters")]
                if (meta.indexed_cell_slots() & (1_u128 << slot)) != 0 {
                    crate::diagnostics::count!(indexed_cell_reads);
                }
                return true;
            }
            return false;
        }
    }
    try_captured_cell_load_slow(regs, active, meta, dst, slot, flags)
}

#[inline(never)]
fn try_captured_cell_load_slow(
    regs: &mut [Value],
    active: &ActiveFrameCache,
    meta: &FrameMeta<'_>,
    dst: u16,
    slot: usize,
    flags: u32,
) -> bool {
    if slot >= 64 && (((active.fast_read_locals >> 64) as u64) & (1_u64 << (slot - 64))) != 0 {
        copy_reg_slot_fast(regs, dst as usize, slot);
        crate::diagnostics::count!(authoritative_load_local_hits);
        return true;
    }
    if (flags & HAS_GLOBAL_ROOT) != 0 {
        if meta.fast_global_guards(active)
            && let Some(Some(cache)) = meta.bytecode.reg_code.local_global_caches.get(slot)
            && cache.try_load_into(meta.realm, &mut regs[dst as usize])
        {
            return true;
        }
    } else if let Some(cell) = warm_captured_cell(active, meta, slot) {
        if cell.copy_value_into(&mut regs[dst as usize]) {
            #[cfg(feature = "perf-counters")]
            if (meta.indexed_cell_slots() & (1_u128 << slot)) != 0 {
                crate::diagnostics::count!(indexed_cell_reads);
            }
            return true;
        }
        return false;
    }
    try_captured_cell_load_cold(regs, active, meta, dst, slot, flags)
}

#[cold]
#[inline(never)]
fn try_captured_cell_load_cold(
    regs: &mut [Value],
    active: &ActiveFrameCache,
    meta: &FrameMeta<'_>,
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
            && !meta.bytecode.contains_direct_eval()
            && meta.scope_cursor_is_none()
        {
            if (active.initialized_mutable_slots & bit) != 0
                || ((active.realm_binding_slots & bit) != 0
                    && meta.realm.binding_cells().generation() == active.realm_binding_generation)
            {
                if let Some(cell) = meta.local_upvalue_cell(slot)
                    && cell.copy_value_into(&mut regs[dst as usize])
                {
                    return true;
                }
            } else if (flags & HAS_GLOBAL_ROOT) == 0
                && !meta.bytecode.is_direct_eval_code()
                && let Some(cell) = meta.local_upvalue_cell(slot)
                && let Some(local) = meta.bytecode.locals.get(slot)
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

#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
pub(super) fn try_private_store(
    regs: &mut [Value],
    active: &mut ActiveFrameCache,
    meta: &FrameMeta<'_>,
    slot: usize,
    src: u16,
    assign: bool,
    src_is_local: bool,
) -> bool {
    if active.fast_assign_slot_hot(slot) {
        if src_is_local {
            if active.fast_read_slot_hot(src as usize) {
                copy_reg_slot_fast(regs, slot, src as usize);
                if assign {
                    crate::diagnostics::count!(authoritative_assign_local_hits);
                } else {
                    crate::diagnostics::count!(authoritative_store_local_hits);
                }
                return true;
            }
            return try_private_store_local_src(regs, active, meta, slot, src, assign);
        }
        let value = std::mem::replace(&mut regs[src as usize], Value::undefined());
        store_slot(&mut regs[slot], value);
        if assign {
            crate::diagnostics::count!(authoritative_assign_local_hits);
        } else {
            crate::diagnostics::count!(authoritative_store_local_hits);
        }
        return true;
    }
    if src_is_local {
        return try_private_store_local_src(regs, active, meta, slot, src, assign);
    }
    if assign {
        if slot < 128 {
            return try_captured_cell_assign(regs, active, meta, slot, src);
        }
        return false;
    }
    if slot >= 128 {
        return false;
    }
    try_store_local_slow(regs, active, meta, slot, src)
}

#[inline(never)]
fn try_private_store_local_src(
    regs: &mut [Value],
    active: &mut ActiveFrameCache,
    meta: &FrameMeta<'_>,
    slot: usize,
    src: u16,
    assign: bool,
) -> bool {
    let src_idx = src as usize;
    if active.fast_read_slot_hot(src_idx) && active.fast_assign_slot_hot(slot) {
        copy_reg_slot_fast(regs, slot, src_idx);
        if assign {
            crate::diagnostics::count!(authoritative_assign_local_hits);
        } else {
            crate::diagnostics::count!(authoritative_store_local_hits);
        }
        return true;
    }
    if slot >= 128 || src_idx >= 128 || (active.fast_read_locals & (1_u128 << src_idx)) == 0 {
        return false;
    }
    let bit = 1_u128 << slot;
    if assign {
        if (active.fast_assign_locals & bit) != 0 {
            copy_reg_slot_fast(regs, slot, src_idx);
            crate::diagnostics::count!(authoritative_assign_local_hits);
            return true;
        }
        let value = crate::bytecode::vm_bindings::clone_local_value(&regs[src_idx]);
        return try_assign_captured_value(active, meta, slot, value);
    }
    if (active.fast_store_locals & bit) != 0
        || (!meta.has_global_binding_root()
            && (active.authoritative_slots & bit) != 0
            && (active.local_init_mask & bit) == 0
            && (slot < CLEAN_SIMPLE_INIT_MASK_BITS || (meta.header.flags & CLEAN_SIMPLE) == 0))
    {
        let value = crate::bytecode::vm_bindings::clone_local_value(&regs[src_idx]);
        set_local_under_128(regs, active, meta, slot, value);
        crate::diagnostics::count!(authoritative_store_local_hits);
        return true;
    }
    false
}

#[inline(never)]
fn try_store_local_slow(
    regs: &mut [Value],
    active: &mut ActiveFrameCache,
    meta: &FrameMeta<'_>,
    slot: usize,
    src: u16,
) -> bool {
    let bit = 1_u128 << slot;
    if (active.fast_store_locals & bit) != 0
        || (!meta.has_global_binding_root()
            && (active.authoritative_slots & bit) != 0
            && (active.local_init_mask & bit) == 0
            && (slot < CLEAN_SIMPLE_INIT_MASK_BITS || (meta.header.flags & CLEAN_SIMPLE) == 0))
    {
        let value = std::mem::replace(&mut regs[src as usize], Value::undefined());
        set_local_under_128(regs, active, meta, slot, value);
        crate::diagnostics::count!(authoritative_store_local_hits);
        return true;
    }
    try_store_local_global_cache(regs, active, meta, slot, src)
}

#[inline(never)]
fn try_store_local_global_cache(
    regs: &mut [Value],
    active: &ActiveFrameCache,
    meta: &FrameMeta<'_>,
    slot: usize,
    src: u16,
) -> bool {
    if meta.has_global_binding_root()
        && meta.fast_global_guards(active)
        && meta
            .bytecode
            .reg_code
            .local_global_caches
            .get(slot)
            .is_some_and(Option::is_some)
    {
        let value = std::mem::replace(&mut regs[src as usize], Value::undefined());
        let cache = meta.bytecode.reg_code.local_global_caches[slot]
            .as_ref()
            .expect("verified local global cache");
        match cache.try_store_in_realm(meta.realm, value) {
            Ok(()) => return true,
            Err(restored) => {
                regs[src as usize] = restored;
            }
        }
    }
    false
}

#[inline(never)]
fn try_captured_cell_assign(
    regs: &mut [Value],
    active: &ActiveFrameCache,
    meta: &FrameMeta<'_>,
    slot: usize,
    src: u16,
) -> bool {
    let bit = 1_u128 << slot;
    if (active.fast_assign_locals & bit) != 0 {
        let value = std::mem::replace(&mut regs[src as usize], Value::undefined());
        store_slot(&mut regs[slot], value);
        crate::diagnostics::count!(authoritative_assign_local_hits);
        return true;
    }
    if try_store_local_global_cache(regs, active, meta, slot, src) {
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
        } else if !meta.bytecode.contains_direct_eval()
            && !meta.has_global_binding_root()
            && !meta.has_module_imports()
            && !meta.bytecode.is_direct_eval_code()
        {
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

#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
pub(super) fn try_store_const_local(
    regs: &mut [Value],
    active: &mut ActiveFrameCache,
    meta: &FrameMeta<'_>,
    constants: &[Value],
    slot: usize,
    const_idx: usize,
    assign: bool,
) -> bool {
    debug_assert!(slot < 128);
    if active.fast_assign_slot_hot(slot)
        && let Some(constant) = constants.get(const_idx)
    {
        let value = crate::bytecode::vm_bindings::clone_local_value(constant);
        store_slot(&mut regs[slot], value);
        if assign {
            crate::diagnostics::count!(authoritative_assign_local_hits);
        } else {
            crate::diagnostics::count!(authoritative_store_local_hits);
        }
        return true;
    }
    try_store_const_local_slow(regs, active, meta, constants, slot, const_idx, assign)
}

#[inline(never)]
fn try_store_const_local_slow(
    regs: &mut [Value],
    active: &mut ActiveFrameCache,
    meta: &FrameMeta<'_>,
    constants: &[Value],
    slot: usize,
    const_idx: usize,
    assign: bool,
) -> bool {
    let bit = 1_u128 << slot;
    if assign {
        if (active.fast_assign_locals & bit) != 0
            && let Some(constant) = constants.get(const_idx)
        {
            let value = crate::bytecode::vm_bindings::clone_local_value(constant);
            store_slot(&mut regs[slot], value);
            crate::diagnostics::count!(authoritative_assign_local_hits);
            return true;
        }
        return try_store_const_captured_cell(active, meta, constants, slot, const_idx);
    }
    if ((active.fast_store_locals & bit) != 0
        || (!meta.has_global_binding_root()
            && (active.authoritative_slots & bit) != 0
            && (active.local_init_mask & bit) == 0
            && (slot < CLEAN_SIMPLE_INIT_MASK_BITS || (meta.header.flags & CLEAN_SIMPLE) == 0)))
        && let Some(constant) = constants.get(const_idx)
    {
        let value = crate::bytecode::vm_bindings::clone_local_value(constant);
        set_local_under_128(regs, active, meta, slot, value);
        crate::diagnostics::count!(authoritative_store_local_hits);
        return true;
    }
    try_store_const_local_global_cache(active, meta, constants, slot, const_idx)
}

#[inline(never)]
fn try_store_const_local_global_cache(
    active: &ActiveFrameCache,
    meta: &FrameMeta<'_>,
    constants: &[Value],
    slot: usize,
    const_idx: usize,
) -> bool {
    if meta.has_global_binding_root()
        && meta.fast_global_guards(active)
        && let Some(Some(cache)) = meta.bytecode.reg_code.local_global_caches.get(slot)
        && let Some(constant) = constants.get(const_idx)
    {
        let value = crate::bytecode::vm_bindings::clone_local_value(constant);
        return cache.try_store_in_realm(meta.realm, value).is_ok();
    }
    false
}

#[inline(never)]
fn try_store_const_captured_cell(
    active: &ActiveFrameCache,
    meta: &FrameMeta<'_>,
    constants: &[Value],
    slot: usize,
    const_idx: usize,
) -> bool {
    if try_store_const_local_global_cache(active, meta, constants, slot, const_idx) {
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
        } else if !meta.bytecode.contains_direct_eval()
            && !meta.has_global_binding_root()
            && !meta.has_module_imports()
            && !meta.bytecode.is_direct_eval_code()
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

#[inline(always)]
fn read_captured_number_inline(
    active: &ActiveFrameCache,
    meta: &FrameMeta<'_>,
    slot: usize,
) -> Option<f64> {
    let flags = meta.header.flags;
    if (flags & HAS_GLOBAL_ROOT) != 0 {
        if meta.fast_global_guards(active)
            && let Some(Some(cache)) = meta.bytecode.reg_code.local_global_caches.get(slot)
            && let Some(number) = cache.try_load_number(meta.realm)
        {
            return Some(number);
        }
    } else if let Some(cell) = warm_captured_cell(active, meta, slot) {
        return cell.number_if_active_object_route();
    }
    read_captured_number_cold(active, meta, slot, flags)
}

#[cold]
#[inline(never)]
fn read_captured_number_cold(
    active: &ActiveFrameCache,
    meta: &FrameMeta<'_>,
    slot: usize,
    flags: u32,
) -> Option<f64> {
    let bit = 1_u128 << slot;
    if (flags & DIRECT_EVAL_WITH_STACK) == 0 {
        if (meta.indexed_cell_slots() & bit) != 0 {
            return meta
                .local_upvalue_cell(slot)
                .and_then(|cell| cell.number_if_active_object_route());
        }
        if !active.has_binding_scope()
            && !meta.bytecode.contains_direct_eval()
            && meta.scope_cursor_is_none()
        {
            if (active.initialized_mutable_slots & bit) != 0
                || ((active.realm_binding_slots & bit) != 0
                    && meta.realm.binding_cells().generation() == active.realm_binding_generation)
            {
                return meta
                    .local_upvalue_cell(slot)
                    .and_then(|cell| cell.number_if_active_object_route());
            }
            if (flags & HAS_GLOBAL_ROOT) == 0
                && !meta.bytecode.is_direct_eval_code()
                && let Some(cell) = meta.local_upvalue_cell(slot)
                && let Some(local) = meta.bytecode.locals.get(slot)
                && !local.sloppy_global_fallback
                && local.name != "this"
            {
                return cell.number_if_active_object_route();
            }
        }
    }
    None
}

#[inline(never)]
pub(super) fn try_assign_captured_value(
    active: &ActiveFrameCache,
    meta: &FrameMeta<'_>,
    slot: usize,
    value: Value,
) -> bool {
    if meta.has_global_binding_root()
        && meta.fast_global_guards(active)
        && let Some(Some(cache)) = meta.bytecode.reg_code.local_global_caches.get(slot)
    {
        return cache.try_store_in_realm(meta.realm, value).is_ok();
    }
    let bit = 1_u128 << slot;
    if !meta.direct_eval_with_stack() && !active.has_binding_scope() && meta.scope_cursor_is_none()
    {
        if (active.initialized_mutable_slots & bit) != 0 {
            if let Some(cell) = meta.local_upvalue_cell(slot) {
                cell.replace_initialized_mutable(value);
                return true;
            }
        } else if !meta.bytecode.contains_direct_eval()
            && !meta.has_global_binding_root()
            && !meta.has_module_imports()
            && !meta.bytecode.is_direct_eval_code()
            && let Some(cell) = meta.local_upvalue_cell(slot)
        {
            return cell.try_replace_initialized_lexical(value).is_ok();
        }
    }
    false
}

#[allow(clippy::too_many_arguments)]
#[inline(never)]
pub(super) fn try_binary_slow(
    regs: &mut [Value],
    active: &ActiveFrameCache,
    meta: &FrameMeta<'_>,
    dst: u16,
    left_reg: u16,
    right_reg: u16,
    flags: u8,
) -> bool {
    let op_code = flags & FLAG_BIN_OP_MASK;
    let lhs_local = (flags & FLAG_BIN_LHS_LOCAL) != 0;
    let rhs_local = (flags & FLAG_BIN_RHS_LOCAL) != 0;
    let assign_dst = (flags & FLAG_BIN_ASSIGN_DST) != 0;
    let left = if !lhs_local
        || active.fast_read_slot_hot(left_reg as usize)
        || ((64..128).contains(&left_reg) && (active.fast_read_locals & (1_u128 << left_reg)) != 0)
    {
        let crate::ValueView::Number(n) = regs[left_reg as usize].view() else {
            return false;
        };
        n
    } else if left_reg < 128 {
        let Some(n) = read_captured_number_inline(active, meta, left_reg as usize) else {
            return false;
        };
        n
    } else {
        return false;
    };
    let right = if !rhs_local
        || active.fast_read_slot_hot(right_reg as usize)
        || ((64..128).contains(&right_reg)
            && (active.fast_read_locals & (1_u128 << right_reg)) != 0)
    {
        let crate::ValueView::Number(n) = regs[right_reg as usize].view() else {
            return false;
        };
        n
    } else if right_reg < 128 {
        let Some(n) = read_captured_number_inline(active, meta, right_reg as usize) else {
            return false;
        };
        n
    } else {
        return false;
    };
    let write_reg_in_place = !assign_dst
        || active.fast_assign_slot_hot(dst as usize)
        || ((64..128).contains(&dst) && (active.fast_assign_locals & (1_u128 << dst)) != 0);
    if write_reg_in_place {
        if !crate::bytecode::vm_props::eval_number_binary_code_into(
            &mut regs[dst as usize],
            left,
            op_code,
            right,
        ) {
            return false;
        }
        if assign_dst {
            crate::diagnostics::count!(authoritative_assign_local_hits);
        }
        return true;
    }
    let op = decode_binary_op(op_code);
    let Some(value) = crate::bytecode::vm_props::fast_number_binary_numbers(left, op, right) else {
        return false;
    };
    try_assign_captured_value(active, meta, dst as usize, value)
}

#[allow(clippy::too_many_arguments)]
#[inline(never)]
pub(super) fn try_binary_const_slow(
    regs: &mut [Value],
    active: &ActiveFrameCache,
    meta: &FrameMeta<'_>,
    constants: &[Value],
    dst: u16,
    left_reg: u16,
    const_idx: usize,
    flags: u8,
) -> bool {
    let op_code = flags & FLAG_BIN_OP_MASK;
    let lhs_local = (flags & FLAG_BIN_LHS_LOCAL) != 0;
    let assign_dst = (flags & FLAG_BIN_ASSIGN_DST) != 0;
    let Some(crate::ValueView::Number(right)) = constants.get(const_idx).as_ref().map(|v| v.view())
    else {
        return false;
    };
    let left = if !lhs_local
        || (left_reg < 128 && (active.fast_read_locals & (1_u128 << left_reg)) != 0)
    {
        let crate::ValueView::Number(l) = regs[left_reg as usize].view() else {
            return false;
        };
        l
    } else if left_reg < 128 {
        let Some(l) = read_captured_number_inline(active, meta, left_reg as usize) else {
            return false;
        };
        l
    } else {
        return false;
    };
    let op = decode_binary_op(op_code);
    let Some(value) = crate::bytecode::vm_props::fast_number_binary_numbers(left, op, right) else {
        return false;
    };
    if assign_dst {
        if dst < 128 && (active.fast_assign_locals & (1_u128 << dst)) != 0 {
            store_slot(&mut regs[dst as usize], value);
            crate::diagnostics::count!(authoritative_assign_local_hits);
            return true;
        }
        return try_assign_captured_value(active, meta, dst as usize, value);
    }
    store_slot(&mut regs[dst as usize], value);
    true
}

#[allow(clippy::too_many_arguments)]
#[inline(never)]
pub(super) fn try_non_number_binary_fast(
    regs: &mut [Value],
    dst: u16,
    left_reg: u16,
    right_reg: u16,
    flags: u8,
) -> bool {
    let op = decode_binary_op(flags & FLAG_BIN_OP_MASK);
    let lhs_local = (flags & FLAG_BIN_LHS_LOCAL) != 0;
    let rhs_local = (flags & FLAG_BIN_RHS_LOCAL) != 0;
    let assign_dst = (flags & FLAG_BIN_ASSIGN_DST) != 0;
    let Some(value) = crate::operations::eval_binary_without_env(
        &regs[left_reg as usize],
        op,
        &regs[right_reg as usize],
    ) else {
        return false;
    };
    if !rhs_local && dst != right_reg {
        clear_slot(&mut regs[right_reg as usize]);
    }
    if !lhs_local && dst != left_reg {
        clear_slot(&mut regs[left_reg as usize]);
    }
    if assign_dst {
        crate::diagnostics::count!(authoritative_assign_local_hits);
    }
    store_slot(&mut regs[dst as usize], value);
    true
}

#[allow(clippy::too_many_arguments)]
#[inline(never)]
pub(super) fn try_binary_const_non_number(
    regs: &mut [Value],
    constants: &[Value],
    dst: u16,
    left_reg: u16,
    const_idx: usize,
    flags: u8,
) -> bool {
    let op = decode_binary_op(flags & FLAG_BIN_OP_MASK);
    let lhs_local = (flags & FLAG_BIN_LHS_LOCAL) != 0;
    let assign_dst = (flags & FLAG_BIN_ASSIGN_DST) != 0;
    let Some(right) = constants.get(const_idx) else {
        return false;
    };
    let Some(value) =
        crate::operations::eval_binary_without_env(&regs[left_reg as usize], op, right)
    else {
        return false;
    };
    if !lhs_local && dst != left_reg {
        clear_slot(&mut regs[left_reg as usize]);
    }
    if assign_dst {
        crate::diagnostics::count!(authoritative_assign_local_hits);
    }
    store_slot(&mut regs[dst as usize], value);
    true
}

#[inline(always)]
pub(super) fn try_strict_eq_fast(left: &Value, right: &Value) -> Option<bool> {
    if std::mem::discriminant(left) != std::mem::discriminant(right) {
        return Some(false);
    }
    match (left.view(), right.view()) {
        (crate::ValueView::Number(l), crate::ValueView::Number(r)) => Some(l == r),
        (crate::ValueView::Boolean(l), crate::ValueView::Boolean(r)) => Some(l == r),
        (crate::ValueView::Null, crate::ValueView::Null)
        | (crate::ValueView::Undefined, crate::ValueView::Undefined) => Some(true),
        (crate::ValueView::String(l), crate::ValueView::String(r))
            if crate::JsString::ptr_eq(l, r) =>
        {
            Some(true)
        }
        (crate::ValueView::Object(l), crate::ValueView::Object(r)) => Some(l.ptr_eq(r)),
        (crate::ValueView::Array(l), crate::ValueView::Array(r)) => Some(l.ptr_eq(r)),
        (crate::ValueView::Function(l), crate::ValueView::Function(r)) => Some(l.ptr_eq(r)),
        _ => None,
    }
}

/// Shared out-of-line miss handler for specialized `Add`/`Sub`/`Mul` ops:
/// delegates directly to the existing generic `try_non_number_binary_fast` /
/// `try_binary_slow` helpers (and returns `false` to fall back to `op_binary`).
#[inline(never)]
pub(super) fn try_binary_miss(
    regs: &mut [Value],
    active: &ActiveFrameCache,
    meta: &FrameMeta<'_>,
    inst: &RegInst,
) -> bool {
    let flags = inst.flags;
    let lhs_local = (flags & FLAG_BIN_LHS_LOCAL) != 0;
    let rhs_local = (flags & FLAG_BIN_RHS_LOCAL) != 0;
    let assign_dst = (flags & FLAG_BIN_ASSIGN_DST) != 0;
    let fast_ok =
        active.fast_read_opt_two_hot(inst.b as usize, lhs_local, inst.c as usize, rhs_local)
            && (!assign_dst || active.fast_assign_slot_hot(inst.a as usize));
    if fast_ok {
        try_non_number_binary_fast(regs, inst.a, inst.b, inst.c, flags)
    } else {
        try_binary_slow(regs, active, meta, inst.a, inst.b, inst.c, flags)
    }
}

/// Shared out-of-line miss handler for specialized `AddConst`/`StrictEqConst`
/// ops: delegates directly to `try_binary_const_non_number` /
/// `try_binary_const_slow` (and returns `false` to fall back to
/// `op_binary_const`).
#[inline(never)]
pub(super) fn try_binary_const_miss(
    regs: &mut [Value],
    active: &ActiveFrameCache,
    meta: &FrameMeta<'_>,
    constants: &[Value],
    inst: &RegInst,
) -> bool {
    let flags = inst.flags;
    let lhs_local = (flags & FLAG_BIN_LHS_LOCAL) != 0;
    let assign_dst = (flags & FLAG_BIN_ASSIGN_DST) != 0;
    let fast_ok = (!lhs_local || active.fast_read_slot_hot(inst.b as usize))
        && (!assign_dst || active.fast_assign_slot_hot(inst.a as usize));
    if fast_ok {
        try_binary_const_non_number(regs, constants, inst.a, inst.b, inst.c as usize, flags)
    } else {
        try_binary_const_slow(
            regs,
            active,
            meta,
            constants,
            inst.a,
            inst.b,
            inst.c as usize,
            flags,
        )
    }
}

#[allow(clippy::too_many_arguments)]
#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
pub(super) fn try_compare_jump_false(
    regs: &mut [Value],
    active: &ActiveFrameCache,
    meta: &FrameMeta<'_>,
    dst: u16,
    left_reg: u16,
    right_reg: u16,
    flags: u8,
) -> Option<bool> {
    const HOT_LOCAL_CMP: u8 = FLAG_CMP_LHS_LOCAL | FLAG_CMP_RHS_LOCAL | FLAG_CMP_POP_FALLTHROUGH;
    const BOTH_LOCAL_CMP: u8 = FLAG_CMP_LHS_LOCAL | FLAG_CMP_RHS_LOCAL;
    if flags >= HOT_LOCAL_CMP {
        if active.fast_read_two_hot(left_reg as usize, right_reg as usize)
            && let (crate::ValueView::Number(l), crate::ValueView::Number(r)) = (
                (regs[left_reg as usize]).view(),
                (regs[right_reg as usize]).view(),
            )
        {
            let cond = eval_number_compare_code(l, r, flags & FLAG_CMP_OP_MASK)?;
            if !cond {
                store_bool_slot(&mut regs[dst as usize], false);
            }
            return Some(cond);
        }
    } else if (flags & BOTH_LOCAL_CMP) == BOTH_LOCAL_CMP
        && active.fast_read_two_hot(left_reg as usize, right_reg as usize)
        && let (crate::ValueView::Number(l), crate::ValueView::Number(r)) = (
            (regs[left_reg as usize]).view(),
            (regs[right_reg as usize]).view(),
        )
    {
        let cond = eval_number_compare_code(l, r, flags & FLAG_CMP_OP_MASK)?;
        store_bool_slot(&mut regs[dst as usize], cond);
        return Some(cond);
    }
    try_compare_jump_false_general(regs, active, meta, dst, left_reg, right_reg, flags)
}

#[inline(always)]
fn eval_non_number_compare_inline(left: &Value, right: &Value, op_code: u8) -> Option<bool> {
    match op_code {
        // StrictEq (10) / StrictNe (12)
        10 | 12 => {
            let eq = match (left.view(), right.view()) {
                (crate::ValueView::Object(l), crate::ValueView::Object(r)) => l.ptr_eq(r),
                (crate::ValueView::Array(l), crate::ValueView::Array(r)) => l.ptr_eq(r),
                (crate::ValueView::Function(l), crate::ValueView::Function(r)) => l.ptr_eq(r),
                (crate::ValueView::String(l), crate::ValueView::String(r)) => l == r,
                (crate::ValueView::Undefined, crate::ValueView::Undefined)
                | (crate::ValueView::Null, crate::ValueView::Null) => true,
                (crate::ValueView::Boolean(l), crate::ValueView::Boolean(r)) => l == r,
                (a, b) if std::mem::discriminant(&a) != std::mem::discriminant(&b) => false,
                _ => return eval_non_number_compare_values(left, right, decode_binary_op(op_code)),
            };
            Some(if op_code == 10 { eq } else { !eq })
        }
        // Eq (9) / Ne (11)
        9 | 11 => {
            let eq = match (left.view(), right.view()) {
                // Symbols are Value::Object internally; symbol == Object(sym) must run ToPrimitive.
                (crate::ValueView::Object(l), crate::ValueView::Object(r))
                    if crate::symbol::is_symbol_primitive(l)
                        == crate::symbol::is_symbol_primitive(r) =>
                {
                    l.ptr_eq(r)
                }
                (crate::ValueView::Array(l), crate::ValueView::Array(r)) => l.ptr_eq(r),
                (crate::ValueView::Function(l), crate::ValueView::Function(r)) => l.ptr_eq(r),
                (
                    crate::ValueView::Null | crate::ValueView::Undefined,
                    crate::ValueView::Null | crate::ValueView::Undefined,
                ) => true,
                (crate::ValueView::Boolean(l), crate::ValueView::Boolean(r)) => l == r,
                (
                    crate::ValueView::Null | crate::ValueView::Undefined,
                    crate::ValueView::Number(_)
                    | crate::ValueView::Boolean(_)
                    | crate::ValueView::String(_)
                    | crate::ValueView::BigInt(_)
                    | crate::ValueView::Object(_)
                    | crate::ValueView::Array(_)
                    | crate::ValueView::Map(_)
                    | crate::ValueView::Set(_)
                    | crate::ValueView::Proxy(_),
                )
                | (
                    crate::ValueView::Number(_)
                    | crate::ValueView::Boolean(_)
                    | crate::ValueView::String(_)
                    | crate::ValueView::BigInt(_)
                    | crate::ValueView::Object(_)
                    | crate::ValueView::Array(_)
                    | crate::ValueView::Map(_)
                    | crate::ValueView::Set(_)
                    | crate::ValueView::Proxy(_),
                    crate::ValueView::Null | crate::ValueView::Undefined,
                ) => false,
                _ => return eval_non_number_compare_values(left, right, decode_binary_op(op_code)),
            };
            Some(if op_code == 9 { eq } else { !eq })
        }
        _ => eval_non_number_compare_values(left, right, decode_binary_op(op_code)),
    }
}

#[allow(clippy::too_many_arguments)]
#[inline(never)]
pub(super) fn try_compare_jump_false_general(
    regs: &mut [Value],
    active: &ActiveFrameCache,
    meta: &FrameMeta<'_>,
    dst: u16,
    left_reg: u16,
    right_reg: u16,
    flags: u8,
) -> Option<bool> {
    let op_code = flags & FLAG_CMP_OP_MASK;
    let lhs_local = (flags & FLAG_CMP_LHS_LOCAL) != 0;
    let rhs_local = (flags & FLAG_CMP_RHS_LOCAL) != 0;
    let pop_fallthrough = (flags & FLAG_CMP_POP_FALLTHROUGH) != 0;
    let (cond, prim) = if active.fast_read_opt_two_hot(
        left_reg as usize,
        lhs_local,
        right_reg as usize,
        rhs_local,
    ) {
        let left = &regs[left_reg as usize];
        let right = &regs[right_reg as usize];
        if let (crate::ValueView::Number(l), crate::ValueView::Number(r)) =
            (left.view(), right.view())
        {
            (eval_number_compare_code(l, r, op_code)?, true)
        } else {
            (eval_non_number_compare_inline(left, right, op_code)?, false)
        }
    } else {
        (
            try_compare_numbers_slow(
                regs, active, meta, left_reg, right_reg, lhs_local, rhs_local, op_code,
            )?,
            true,
        )
    };
    let write_dst = !cond || !pop_fallthrough;
    if !prim {
        if !rhs_local && (!write_dst || dst != right_reg) {
            clear_slot(&mut regs[right_reg as usize]);
        }
        if !lhs_local && (!write_dst || dst != left_reg) {
            clear_slot(&mut regs[left_reg as usize]);
        }
    }
    if write_dst {
        store_bool_slot(&mut regs[dst as usize], cond);
    }
    Some(cond)
}

#[allow(clippy::too_many_arguments)]
#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
pub(super) fn try_compare_const_jump_false(
    regs: &mut [Value],
    active: &ActiveFrameCache,
    meta: &FrameMeta<'_>,
    constants: &[Value],
    dst: u16,
    left_reg: u16,
    const_idx: usize,
    flags: u8,
) -> Option<bool> {
    let pop_fallthrough = (flags & FLAG_CMP_POP_FALLTHROUGH) != 0;
    if pop_fallthrough {
        let lhs_local = (flags & FLAG_CMP_LHS_LOCAL) != 0;
        let lhs_ok = if lhs_local {
            active.fast_read_slot_hot(left_reg as usize)
        } else {
            true
        };
        if lhs_ok && let Some(right) = constants.get(const_idx) {
            let left = &regs[left_reg as usize];
            let op_code = flags & FLAG_CMP_OP_MASK;
            if let (crate::ValueView::Number(l), crate::ValueView::Number(r)) =
                (left.view(), right.view())
            {
                let cond = eval_number_compare_code(l, r, op_code)?;
                if !cond {
                    store_bool_slot(&mut regs[dst as usize], false);
                }
                return Some(cond);
            }
            if lhs_local
                && let Some(cond) =
                    eval_primitive_compare_fast(left, right, decode_binary_op(op_code))
            {
                if !cond {
                    store_bool_slot(&mut regs[dst as usize], false);
                }
                return Some(cond);
            }
        }
    }
    try_compare_const_jump_false_general(
        regs, active, meta, constants, dst, left_reg, const_idx, flags,
    )
}

#[allow(clippy::too_many_arguments)]
#[inline(never)]
pub(super) fn try_compare_const_jump_false_general(
    regs: &mut [Value],
    active: &ActiveFrameCache,
    meta: &FrameMeta<'_>,
    constants: &[Value],
    dst: u16,
    left_reg: u16,
    const_idx: usize,
    flags: u8,
) -> Option<bool> {
    let op_code = flags & FLAG_CMP_OP_MASK;
    let lhs_local = (flags & FLAG_CMP_LHS_LOCAL) != 0;
    let pop_fallthrough = (flags & FLAG_CMP_POP_FALLTHROUGH) != 0;
    let (cond, prim) = if !lhs_local || active.fast_read_slot_hot(left_reg as usize) {
        let right = constants.get(const_idx)?;
        let left = &regs[left_reg as usize];
        if let (crate::ValueView::Number(l), crate::ValueView::Number(r)) =
            (left.view(), right.view())
        {
            (eval_number_compare_code(l, r, op_code)?, true)
        } else {
            (eval_non_number_compare_inline(left, right, op_code)?, false)
        }
    } else {
        (
            try_compare_const_numbers_slow(
                regs,
                active,
                meta,
                constants,
                left_reg as usize,
                const_idx,
                op_code,
            )?,
            true,
        )
    };
    let write_dst = !cond || !pop_fallthrough;
    if !prim && !lhs_local && (!write_dst || dst != left_reg) {
        clear_slot(&mut regs[left_reg as usize]);
    }
    if write_dst {
        store_bool_slot(&mut regs[dst as usize], cond);
    }
    Some(cond)
}

#[allow(clippy::too_many_arguments)]
#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
pub(super) fn finish_num_bin_hot(
    regs: &mut [Value],
    num_left: f64,
    num_op_code: u8,
    num_right: f64,
    num_dst: u16,
    num_assign_dst: bool,
) -> bool {
    if !crate::bytecode::vm_props::eval_number_binary_code_into(
        &mut regs[num_dst as usize],
        num_left,
        num_op_code,
        num_right,
    ) {
        return false;
    }
    if num_assign_dst {
        crate::diagnostics::count!(authoritative_assign_local_hits);
    }
    true
}

#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
pub(super) fn try_update_local_number(
    regs: &mut [Value],
    active: &ActiveFrameCache,
    slot: usize,
    dst: u16,
    flags: u8,
) -> bool {
    if active.fast_assign_slot_hot(slot) {
        if let Some(old) = regs[slot].as_number() {
            let next = if (flags & FLAG_UPDATE_OP_MASK) == 0 {
                old + 1.0
            } else {
                old - 1.0
            };
            regs[slot].overwrite_if_number(next);
            if (flags & FLAG_UPDATE_PRODUCE_VALUE) != 0 {
                let out = if (flags & FLAG_UPDATE_POSTFIX) != 0 {
                    old
                } else {
                    next
                };
                store_number_slot(&mut regs[dst as usize], out);
            }
            return true;
        }
        return false;
    }
    false
}

#[allow(clippy::too_many_arguments)]
#[inline(never)]
fn try_compare_numbers_slow(
    regs: &[Value],
    active: &ActiveFrameCache,
    meta: &FrameMeta<'_>,
    left_reg: u16,
    right_reg: u16,
    lhs_local: bool,
    rhs_local: bool,
    op_code: u8,
) -> Option<bool> {
    let left = if !lhs_local
        || active.fast_read_slot_hot(left_reg as usize)
        || ((64..128).contains(&left_reg) && (active.fast_read_locals & (1_u128 << left_reg)) != 0)
    {
        let crate::ValueView::Number(n) = regs[left_reg as usize].view() else {
            return None;
        };
        n
    } else {
        read_captured_number_inline(active, meta, left_reg as usize)?
    };
    let right = if !rhs_local
        || active.fast_read_slot_hot(right_reg as usize)
        || ((64..128).contains(&right_reg)
            && (active.fast_read_locals & (1_u128 << right_reg)) != 0)
    {
        let crate::ValueView::Number(n) = regs[right_reg as usize].view() else {
            return None;
        };
        n
    } else {
        read_captured_number_inline(active, meta, right_reg as usize)?
    };
    eval_number_compare_code(left, right, op_code)
}

#[inline(always)]
fn try_compare_const_numbers_slow(
    regs: &[Value],
    active: &ActiveFrameCache,
    meta: &FrameMeta<'_>,
    constants: &[Value],
    lhs_slot: usize,
    const_idx: usize,
    op_code: u8,
) -> Option<bool> {
    let Some(crate::ValueView::Number(right)) = constants.get(const_idx).as_ref().map(|v| v.view())
    else {
        return None;
    };
    let left = if active.fast_read_slot_hot(lhs_slot)
        || (lhs_slot >= 64 && (active.fast_read_locals & (1_u128 << lhs_slot)) != 0)
    {
        let crate::ValueView::Number(n) = regs[lhs_slot].view() else {
            return None;
        };
        n
    } else {
        read_captured_number_inline(active, meta, lhs_slot)?
    };
    eval_number_compare_code(left, right, op_code)
}

#[inline(never)]
pub(super) fn try_compare_global_const_numbers(
    active: &ActiveFrameCache,
    meta: &FrameMeta<'_>,
    constants: &[Value],
    cache: &GlobalBindingCache,
    const_idx: usize,
    op: qjs_ast::BinaryOp,
) -> Option<bool> {
    if !meta.can_fast_read_global(active, cache) {
        return None;
    }
    let Some(crate::ValueView::Number(right)) = constants.get(const_idx).as_ref().map(|v| v.view())
    else {
        return None;
    };
    let left = cache.try_load_number(meta.realm)?;
    eval_number_compare(left, right, op)
}

#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
pub(super) fn try_number_unary(
    regs: &mut [Value],
    active: &ActiveFrameCache,
    dst: u16,
    src: u16,
    flags: u8,
) -> bool {
    let src_is_local = (flags & FLAG_UNARY_SRC_LOCAL) != 0;
    let assign_dst = (flags & FLAG_DST_ASSIGN_LOCAL) != 0;
    if (src_is_local && !active.fast_read_slot_hot(src as usize))
        || (assign_dst && !active.fast_assign_slot_hot(dst as usize))
    {
        return false;
    }
    let op = decode_unary_op(flags & FLAG_UNARY_OP_MASK);
    let ok = crate::bytecode::vm_props::eval_number_unary_into(regs, dst, src, op, src_is_local);
    if ok && assign_dst {
        crate::diagnostics::count!(authoritative_assign_local_hits);
    }
    ok
}

#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
pub(super) fn try_constant(
    regs: &mut [Value],
    constants: &[Value],
    dst: u16,
    index: usize,
) -> bool {
    if let Some(value) = constants.get(index) {
        copy_value_into_slot(&mut regs[dst as usize], value);
        return true;
    }
    false
}

#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
pub(super) fn inline_dup(regs: &mut [Value], dst: u16, src: u16) {
    copy_reg_slot_fast(regs, dst as usize, src as usize);
}

#[inline(never)]
pub(super) fn try_fast_clear_local(
    regs: &mut [Value],
    active: &mut ActiveFrameCache,
    header_flags: u32,
    slot: usize,
) -> bool {
    if slot < 128
        && (active.authoritative_slots & (1_u128 << slot)) != 0
        && (slot < CLEAN_SIMPLE_INIT_MASK_BITS || (header_flags & CLEAN_SIMPLE) == 0)
    {
        clear_slot(&mut regs[slot]);
        let clear = !(1_u128 << slot);
        active.local_init_mask &= clear;
        active.fast_read_locals &= clear;
        active.fast_assign_locals &= clear;
        active.fast_local_flags = 0;
        return true;
    }
    false
}

#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
pub(super) fn try_fast_to_property_key_for_access(
    regs: &mut [Value],
    active: &ActiveFrameCache,
    dst: u16,
    src: u16,
    flags: u8,
) -> bool {
    let src_is_local = (flags & FLAG_SRC_LOCAL) != 0;
    let assign_dst = (flags & FLAG_DST_ASSIGN_LOCAL) != 0;
    if (src_is_local && !active.fast_read_slot_hot(src as usize))
        || (assign_dst && !active.fast_assign_slot_hot(dst as usize))
    {
        return false;
    }
    let ok = match (regs[src as usize]).view() {
        crate::ValueView::Number(number) => {
            crate::bytecode::vm_props::array_index_from_number(number).is_some()
        }
        crate::ValueView::String(_) => true,
        _ => false,
    };
    if ok {
        if src_is_local {
            copy_reg_slot_fast(regs, dst as usize, src as usize);
        } else if dst != src {
            let value = std::mem::replace(&mut regs[src as usize], Value::undefined());
            store_slot(&mut regs[dst as usize], value);
        }
        if assign_dst {
            crate::diagnostics::count!(authoritative_assign_local_hits);
        }
        return true;
    }
    false
}

/// Runs pure in-segment general opcodes (`Typeof`, dense `NewArray`,
/// `NewConstArray`, `NewObjectLiteral`, `NewObjectDataLiteral`, and
/// ordinary `ForInKeyIsEnumerable`) directly over `regs` without exiting
/// `'segment` or cloning `Rc<Bytecode>`.
#[inline(never)]
pub(super) fn try_inline_general_op(
    regs: &mut [Value],
    realm: &Realm,
    inst: &RegInst,
    reg_code: &RegCode,
) -> bool {
    match inst.op {
        RegOp::Typeof => {
            let value = std::mem::replace(&mut regs[inst.b as usize], Value::undefined());
            store_slot(
                &mut regs[inst.a as usize],
                Value::string(crate::bytecode::util::typeof_value(value)),
            );
            true
        }
        RegOp::NewArray => crate::bytecode::vm_literals::try_new_dense_array_in_regs(
            regs,
            realm,
            inst.a,
            inst.b as usize,
            &reg_code.arrays[inst.imm as usize],
        ),
        RegOp::NewConstArray => {
            crate::bytecode::vm_literals::new_const_array_in_regs(
                regs,
                realm,
                inst.a,
                &reg_code.const_arrays[inst.imm as usize],
            );
            true
        }
        RegOp::NewObjectLiteral => {
            crate::bytecode::vm_literals::try_new_object_literal_in_regs(regs, realm, inst.a)
        }
        RegOp::NewObjectDataLiteral => {
            crate::bytecode::vm_literals::try_new_object_data_literal_in_regs(
                regs,
                realm,
                inst.a,
                inst.b as usize,
                &reg_code.object_shapes[inst.imm as usize],
            )
        }
        RegOp::ForInKeyIsEnumerable => {
            let crate::ValueView::String(key) = (regs[inst.c as usize]).view() else {
                return false;
            };
            let Some(enumerable) = crate::bytecode::vm_ops::for_in_ordinary_property_is_enumerable(
                &regs[inst.b as usize],
                key,
            ) else {
                return false;
            };
            clear_slot(&mut regs[inst.c as usize]);
            clear_slot(&mut regs[inst.b as usize]);
            store_slot(&mut regs[inst.a as usize], Value::boolean(enumerable));
            true
        }
        _ => false,
    }
}

impl Vm<'_, '_> {
    #[inline(always)]
    pub(in crate::bytecode) fn fast_global_guards(&self) -> bool {
        !self.active.has_binding_scope()
            && self.active.active_reference_count == 0
            && !self.direct_eval_with_stack()
            && self.scope_cursor().is_none()
            && !self.has_module_imports()
    }

    #[inline(always)]
    pub(in crate::bytecode) fn can_fast_read_global(&self, cache: &GlobalBindingCache) -> bool {
        if !self.fast_global_guards() {
            return false;
        }
        if !self.has_global_binding_root() {
            if cache.sloppy_fallback_slot != NO_REG
                && self.is_local_initialized(cache.sloppy_fallback_slot as usize)
            {
                return false;
            }
            if cache.has_global_hoist_slot {
                return false;
            }
        }
        true
    }

    #[inline(never)]
    pub(super) fn try_update_captured_number(
        &mut self,
        slot: usize,
        op: qjs_ast::UpdateOp,
    ) -> bool {
        if self.has_global_binding_root()
            && self.fast_global_guards()
            && let Some(Some(cache)) = self
                .current_bytecode()
                .reg_code
                .local_global_caches
                .get(slot)
            && cache.try_update_number_in_realm(self.realm(), op)
        {
            return true;
        }
        let bit = 1_u128 << slot;
        let delta = match op {
            qjs_ast::UpdateOp::Increment => 1.0,
            qjs_ast::UpdateOp::Decrement => -1.0,
        };
        if !self.direct_eval_with_stack()
            && !self.active.has_binding_scope()
            && self.scope_cursor().is_none()
        {
            if (self.active.initialized_mutable_slots & bit) != 0 {
                if let Some(cell) = self.local_upvalue_cell(slot) {
                    return cell.try_update_initialized_mutable_number(delta);
                }
            } else if !self.current_bytecode().contains_direct_eval()
                && !self.has_global_binding_root()
                && !self.has_module_imports()
                && !self.current_bytecode().is_direct_eval_code()
                && let Some(cell) = self.local_upvalue_cell(slot)
            {
                return cell.try_update_lexical_number(delta);
            }
        }
        false
    }

    #[cfg_attr(debug_assertions, inline(never))]
    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(super) fn inline_return(
        &mut self,
        reg: u16,
        src_is_local: bool,
    ) -> Result<Option<crate::bytecode::frame_stack::FrameExit>, RuntimeError> {
        Ok(self.op_return(reg, src_is_local)?.map(|value| {
            crate::bytecode::frame_stack::FrameExit::Completed(
                crate::bytecode::vm_result::Completion::Return(value),
            )
        }))
    }

    #[cfg(all(debug_assertions, test))]
    pub(super) fn verify_dispatch_interval<const SLOW: bool>(
        &self,
        authority_at_entry: u128,
        pc: usize,
        code: &[RegInst],
    ) {
        verify_dispatch_interval_inner::<SLOW>(
            &self.active,
            self.top_header(),
            self.current_bytecode(),
            authority_at_entry,
            pc,
            code,
        );
    }
}

#[cfg(debug_assertions)]
#[inline(never)]
pub(super) fn verify_dispatch_interval_inner<const SLOW: bool>(
    active: &ActiveFrameCache,
    header: &FrameHeader,
    bytecode: &Bytecode,
    authority_at_entry: u128,
    pc: usize,
    code: &[RegInst],
) {
    if SLOW
        && !matches!(code.get(pc), Some(inst) if inst.op == RegOp::BindingBoundary)
        && let Some(scope) = active.binding_scope()
        && let Some(expected) = bytecode.binding_plan.pc_scopes.get(pc)
    {
        debug_assert_eq!(scope, *expected, "missing binding checkpoint at pc {pc}");
    }
    debug_assert!(
        SLOW || (!active.has_binding_scope()
            && (header.flags & crate::bytecode::frame_bank::REFERENCE_HOOKS) == 0
            && active.authoritative_slots == authority_at_entry),
        "the fast dispatch loop outlived a slow-path change"
    );
}

#[inline(never)]
pub(super) fn eval_non_number_compare_values(
    left: &Value,
    right: &Value,
    op: qjs_ast::BinaryOp,
) -> Option<bool> {
    match (crate::operations::eval_binary_without_env(left, op, right)?).into_owned() {
        crate::ValueOwned::Boolean(cond) => Some(cond),
        _ => None,
    }
}

/// Compact inline fast path for non-number equality checks that cannot call
/// user code: `null`/`undefined` loose & strict equality (strictly excluding
/// `Value::Function` so Annex B `IsHTMLDDA` routes to `abstract_eq`), `Boolean`
/// equality, and cross-variant `===`/`!==`. Same-variant `String`, `BigInt`,
/// and object comparisons delegate to `eval_non_number_compare_values`.
#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
pub(super) fn eval_primitive_compare_fast(
    left: &Value,
    right: &Value,
    op: qjs_ast::BinaryOp,
) -> Option<bool> {
    match op {
        qjs_ast::BinaryOp::StrictEq | qjs_ast::BinaryOp::StrictNe => {
            let eq = match (left.view(), right.view()) {
                (crate::ValueView::Undefined, crate::ValueView::Undefined)
                | (crate::ValueView::Null, crate::ValueView::Null) => true,
                (crate::ValueView::Boolean(l), crate::ValueView::Boolean(r)) => l == r,
                (a, b) if std::mem::discriminant(&a) != std::mem::discriminant(&b) => false,
                _ => return None,
            };
            Some(if op == qjs_ast::BinaryOp::StrictEq {
                eq
            } else {
                !eq
            })
        }
        qjs_ast::BinaryOp::Eq | qjs_ast::BinaryOp::Ne => {
            let eq = match (left.view(), right.view()) {
                (
                    crate::ValueView::Null | crate::ValueView::Undefined,
                    crate::ValueView::Null | crate::ValueView::Undefined,
                ) => true,
                (crate::ValueView::Boolean(l), crate::ValueView::Boolean(r)) => l == r,
                (
                    crate::ValueView::Null | crate::ValueView::Undefined,
                    crate::ValueView::Number(_)
                    | crate::ValueView::Boolean(_)
                    | crate::ValueView::String(_)
                    | crate::ValueView::BigInt(_)
                    | crate::ValueView::Object(_)
                    | crate::ValueView::Array(_)
                    | crate::ValueView::Map(_)
                    | crate::ValueView::Set(_)
                    | crate::ValueView::Proxy(_),
                )
                | (
                    crate::ValueView::Number(_)
                    | crate::ValueView::Boolean(_)
                    | crate::ValueView::String(_)
                    | crate::ValueView::BigInt(_)
                    | crate::ValueView::Object(_)
                    | crate::ValueView::Array(_)
                    | crate::ValueView::Map(_)
                    | crate::ValueView::Set(_)
                    | crate::ValueView::Proxy(_),
                    crate::ValueView::Null | crate::ValueView::Undefined,
                ) => false,
                _ => return None,
            };
            Some(if op == qjs_ast::BinaryOp::Eq { eq } else { !eq })
        }
        _ => None,
    }
}

#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
pub(super) fn eval_number_compare_code(l: f64, r: f64, op_code: u8) -> Option<bool> {
    Some(match op_code {
        16 => l < r,
        17 => l <= r,
        18 => l > r,
        19 => l >= r,
        9 | 10 => l == r,
        11 | 12 => l != r,
        _ => return None,
    })
}

#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
pub(super) fn eval_number_compare(l: f64, r: f64, op: qjs_ast::BinaryOp) -> Option<bool> {
    eval_number_compare_code(l, r, crate::bytecode::reg_code::encode_binary_op(op))
}

#[cfg(test)]
#[path = "inline_data_tests.rs"]
mod tests;
