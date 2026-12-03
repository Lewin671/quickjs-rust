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
    FrameHeader, HAS_GLOBAL_ROOT, HAS_MODULE_IMPORTS, READONLY_UPVALUES, clear_primitive_slot,
    clear_slot, copy_reg_slot_fast, copy_value_into_slot, store_bool_slot, store_number_slot,
    store_slot,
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
        matches!(object, Value::Object(obj) if self.realm.is_global_object(obj))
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
    inst: RegInst,
    reg_code: &RegCode,
    constants: &[Value],
) -> bool {
    match inst.op {
        RegOp::LoadGlobal => {
            let cache = &reg_code.global_caches[inst.imm as usize];
            if !meta.can_fast_read_global(active, cache) {
                return false;
            }
            if let Some(value) = cache.try_load(meta.realm) {
                store_slot(&mut regs[inst.a as usize], value);
                return true;
            }
            false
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
                        let Value::Number(n) = regs[rhs_idx] else {
                            return false;
                        };
                        n
                    } else {
                        let Some(n) = try_read_captured_number(active, meta, rhs_idx) else {
                            return false;
                        };
                        n
                    }
                }
                _ => {
                    let Some(Value::Number(n)) = constants.get(rhs_idx) else {
                        return false;
                    };
                    *n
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

#[inline(never)]
fn try_captured_cell_load(
    regs: &mut [Value],
    active: &ActiveFrameCache,
    meta: &FrameMeta<'_>,
    dst: u16,
    slot: usize,
) -> bool {
    if slot >= 64 && (((active.fast_read_locals >> 64) as u64) & (1_u64 << (slot - 64))) != 0 {
        copy_reg_slot_fast(regs, dst as usize, slot);
        crate::diagnostics::count!(authoritative_load_local_hits);
        return true;
    }
    let flags = meta.header.flags;
    // Common closure/recursive-function path: direct upvalue owner with no
    // global root, no direct eval, no active binding scope, and no scope cursor.
    if (flags & (DIRECT_EVAL_WITH_STACK | HAS_GLOBAL_ROOT)) == 0
        && (flags & (READONLY_UPVALUES | DIRECT_MUTABLE_UPVALUES)) != 0
        && !active.has_binding_scope()
        && !meta.bytecode.contains_direct_eval()
        && meta.scope_cursor_is_none()
    {
        if let Some(cell) = meta.local_upvalue_cell(slot)
            && cell.copy_value_into(&mut regs[dst as usize])
        {
            #[cfg(feature = "perf-counters")]
            if (meta.indexed_cell_slots() & (1_u128 << slot)) != 0 {
                crate::diagnostics::count!(indexed_cell_reads);
            }
            return true;
        }
        return false;
    }
    if (flags & HAS_GLOBAL_ROOT) != 0
        && meta.fast_global_guards(active)
        && let Some(Some(cache)) = meta.bytecode.reg_code.local_global_caches.get(slot)
        && let Some(value) = cache.try_load(meta.realm)
    {
        store_slot(&mut regs[dst as usize], value);
        return true;
    }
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
        let value = std::mem::replace(&mut regs[src as usize], Value::Undefined);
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
        let value = std::mem::replace(&mut regs[src as usize], Value::Undefined);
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
        let value = std::mem::replace(&mut regs[src as usize], Value::Undefined);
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
        let value = std::mem::replace(&mut regs[src as usize], Value::Undefined);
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
            let value = std::mem::replace(&mut regs[src as usize], Value::Undefined);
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
            let value = std::mem::replace(&mut regs[src as usize], Value::Undefined);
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

#[inline(never)]
fn try_read_captured_number(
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
    } else if (flags & DIRECT_EVAL_WITH_STACK) == 0
        && (flags & (READONLY_UPVALUES | DIRECT_MUTABLE_UPVALUES)) != 0
        && !active.has_binding_scope()
        && !meta.bytecode.contains_direct_eval()
        && meta.scope_cursor_is_none()
    {
        return meta
            .local_upvalue_cell(slot)
            .and_then(|cell| cell.number_if_active_object_route());
    }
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
    op: qjs_ast::BinaryOp,
    flags: u8,
) -> bool {
    let lhs_local = (flags & FLAG_BIN_LHS_LOCAL) != 0;
    let rhs_local = (flags & FLAG_BIN_RHS_LOCAL) != 0;
    let assign_dst = (flags & FLAG_BIN_ASSIGN_DST) != 0;
    let left = if !lhs_local
        || active.fast_read_slot_hot(left_reg as usize)
        || ((64..128).contains(&left_reg) && (active.fast_read_locals & (1_u128 << left_reg)) != 0)
    {
        let Value::Number(n) = regs[left_reg as usize] else {
            return false;
        };
        n
    } else if left_reg < 128 {
        let Some(n) = try_read_captured_number(active, meta, left_reg as usize) else {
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
        let Value::Number(n) = regs[right_reg as usize] else {
            return false;
        };
        n
    } else if right_reg < 128 {
        let Some(n) = try_read_captured_number(active, meta, right_reg as usize) else {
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
        if !crate::bytecode::vm_props::eval_number_binary_into(
            &mut regs[dst as usize],
            left,
            op,
            right,
        ) {
            return false;
        }
        if !rhs_local && dst != right_reg {
            clear_primitive_slot(&mut regs[right_reg as usize]);
        }
        if !lhs_local && dst != left_reg {
            clear_primitive_slot(&mut regs[left_reg as usize]);
        }
        if assign_dst {
            crate::diagnostics::count!(authoritative_assign_local_hits);
        }
        return true;
    }
    let Some(value) = crate::bytecode::vm_props::fast_number_binary_numbers(left, op, right) else {
        return false;
    };
    if !try_assign_captured_value(active, meta, dst as usize, value) {
        return false;
    }
    if !rhs_local {
        clear_primitive_slot(&mut regs[right_reg as usize]);
    }
    if !lhs_local {
        clear_primitive_slot(&mut regs[left_reg as usize]);
    }
    true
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
    op: qjs_ast::BinaryOp,
    flags: u8,
) -> bool {
    let lhs_local = (flags & FLAG_BIN_LHS_LOCAL) != 0;
    let assign_dst = (flags & FLAG_BIN_ASSIGN_DST) != 0;
    let Some(Value::Number(right)) = constants.get(const_idx) else {
        return false;
    };
    let left = if !lhs_local
        || (left_reg < 128 && (active.fast_read_locals & (1_u128 << left_reg)) != 0)
    {
        let Value::Number(l) = regs[left_reg as usize] else {
            return false;
        };
        l
    } else if left_reg < 128 {
        let Some(l) = try_read_captured_number(active, meta, left_reg as usize) else {
            return false;
        };
        l
    } else {
        return false;
    };
    let Some(value) = crate::bytecode::vm_props::fast_number_binary_numbers(left, op, *right)
    else {
        return false;
    };
    if assign_dst {
        if dst < 128 && (active.fast_assign_locals & (1_u128 << dst)) != 0 {
            if !lhs_local && dst != left_reg {
                clear_primitive_slot(&mut regs[left_reg as usize]);
            }
            store_slot(&mut regs[dst as usize], value);
            crate::diagnostics::count!(authoritative_assign_local_hits);
            return true;
        }
        if !try_assign_captured_value(active, meta, dst as usize, value) {
            return false;
        }
        if !lhs_local {
            clear_primitive_slot(&mut regs[left_reg as usize]);
        }
        return true;
    }
    if !lhs_local && dst != left_reg {
        clear_primitive_slot(&mut regs[left_reg as usize]);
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
    op: qjs_ast::BinaryOp,
    flags: u8,
) -> bool {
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
    op: qjs_ast::BinaryOp,
    flags: u8,
) -> bool {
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
            && let (Value::Number(l), Value::Number(r)) =
                (&regs[left_reg as usize], &regs[right_reg as usize])
        {
            let op = decode_binary_op(flags & FLAG_CMP_OP_MASK);
            let cond = eval_number_compare(*l, *r, op)?;
            if !cond {
                store_bool_slot(&mut regs[dst as usize], false);
            }
            return Some(cond);
        }
    } else if (flags & BOTH_LOCAL_CMP) == BOTH_LOCAL_CMP
        && active.fast_read_two_hot(left_reg as usize, right_reg as usize)
        && let (Value::Number(l), Value::Number(r)) =
            (&regs[left_reg as usize], &regs[right_reg as usize])
    {
        let op = decode_binary_op(flags & FLAG_CMP_OP_MASK);
        let cond = eval_number_compare(*l, *r, op)?;
        store_bool_slot(&mut regs[dst as usize], cond);
        return Some(cond);
    }
    try_compare_jump_false_general(regs, active, meta, dst, left_reg, right_reg, flags)
}

#[inline(never)]
fn eval_non_number_compare_general(
    left: &Value,
    right: &Value,
    op: qjs_ast::BinaryOp,
) -> Option<bool> {
    if let Some(c) = eval_primitive_compare_fast(left, right, op) {
        Some(c)
    } else {
        eval_non_number_compare_values(left, right, op)
    }
}

#[allow(clippy::too_many_arguments)]
#[inline(never)]
fn try_compare_jump_false_general(
    regs: &mut [Value],
    active: &ActiveFrameCache,
    meta: &FrameMeta<'_>,
    dst: u16,
    left_reg: u16,
    right_reg: u16,
    flags: u8,
) -> Option<bool> {
    let op = decode_binary_op(flags & FLAG_CMP_OP_MASK);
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
        if let (Value::Number(l), Value::Number(r)) = (left, right) {
            (eval_number_compare(*l, *r, op)?, true)
        } else {
            (eval_non_number_compare_general(left, right, op)?, false)
        }
    } else {
        (
            try_compare_numbers_slow(
                regs, active, meta, left_reg, right_reg, lhs_local, rhs_local, op,
            )?,
            true,
        )
    };
    let write_dst = !cond || !pop_fallthrough;
    if prim {
        if !rhs_local && (!write_dst || dst != right_reg) {
            clear_primitive_slot(&mut regs[right_reg as usize]);
        }
        if !lhs_local && (!write_dst || dst != left_reg) {
            clear_primitive_slot(&mut regs[left_reg as usize]);
        }
    } else {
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
    let lhs_local = (flags & FLAG_CMP_LHS_LOCAL) != 0;
    if pop_fallthrough
        && (!lhs_local || active.fast_read_slot_hot(left_reg as usize))
        && let Some(right) = constants.get(const_idx)
    {
        let left = &regs[left_reg as usize];
        let op = decode_binary_op(flags & FLAG_CMP_OP_MASK);
        if let (Value::Number(l), Value::Number(r)) = (left, right) {
            let cond = eval_number_compare(*l, *r, op)?;
            if !lhs_local && (cond || dst != left_reg) {
                clear_primitive_slot(&mut regs[left_reg as usize]);
            }
            if !cond {
                store_bool_slot(&mut regs[dst as usize], false);
            }
            return Some(cond);
        }
        if lhs_local && let Some(cond) = eval_primitive_compare_fast(left, right, op) {
            if !cond {
                store_bool_slot(&mut regs[dst as usize], false);
            }
            return Some(cond);
        }
    }
    try_compare_const_jump_false_general(
        regs, active, meta, constants, dst, left_reg, const_idx, flags,
    )
}

#[allow(clippy::too_many_arguments)]
#[inline(never)]
fn try_compare_const_jump_false_general(
    regs: &mut [Value],
    active: &ActiveFrameCache,
    meta: &FrameMeta<'_>,
    constants: &[Value],
    dst: u16,
    left_reg: u16,
    const_idx: usize,
    flags: u8,
) -> Option<bool> {
    let op = decode_binary_op(flags & FLAG_CMP_OP_MASK);
    let lhs_local = (flags & FLAG_CMP_LHS_LOCAL) != 0;
    let pop_fallthrough = (flags & FLAG_CMP_POP_FALLTHROUGH) != 0;
    let (cond, prim) = if !lhs_local || active.fast_read_slot_hot(left_reg as usize) {
        let right = constants.get(const_idx)?;
        let left = &regs[left_reg as usize];
        if let (Value::Number(l), Value::Number(r)) = (left, right) {
            (eval_number_compare(*l, *r, op)?, true)
        } else if let Some(c) = eval_primitive_compare_fast(left, right, op) {
            (c, false)
        } else {
            (eval_non_number_compare_values(left, right, op)?, false)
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
                op,
            )?,
            true,
        )
    };
    let write_dst = !cond || !pop_fallthrough;
    if !lhs_local && (!write_dst || dst != left_reg) {
        if prim {
            clear_primitive_slot(&mut regs[left_reg as usize]);
        } else {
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
pub(super) fn finish_num_bin_hot(
    regs: &mut [Value],
    num_left: f64,
    num_op: qjs_ast::BinaryOp,
    num_right: f64,
    num_dst: u16,
    clear_a: u16,
    clear_b: u16,
    num_assign_dst: bool,
) -> bool {
    if !crate::bytecode::vm_props::eval_number_binary_into(
        &mut regs[num_dst as usize],
        num_left,
        num_op,
        num_right,
    ) {
        return false;
    }
    if (clear_a & clear_b) != NO_REG {
        if clear_a != NO_REG {
            clear_primitive_slot(&mut regs[clear_a as usize]);
        }
        if clear_b != NO_REG {
            clear_primitive_slot(&mut regs[clear_b as usize]);
        }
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
        if let Value::Number(number) = &mut regs[slot] {
            let old = *number;
            let next = if (flags & FLAG_UPDATE_OP_MASK) == 0 {
                old + 1.0
            } else {
                old - 1.0
            };
            *number = next;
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
#[inline(always)]
fn try_compare_numbers_slow(
    regs: &[Value],
    active: &ActiveFrameCache,
    meta: &FrameMeta<'_>,
    left_reg: u16,
    right_reg: u16,
    lhs_local: bool,
    rhs_local: bool,
    op: qjs_ast::BinaryOp,
) -> Option<bool> {
    let left = if !lhs_local
        || active.fast_read_slot_hot(left_reg as usize)
        || ((64..128).contains(&left_reg) && (active.fast_read_locals & (1_u128 << left_reg)) != 0)
    {
        let Value::Number(n) = regs[left_reg as usize] else {
            return None;
        };
        n
    } else {
        try_read_captured_number(active, meta, left_reg as usize)?
    };
    let right = if !rhs_local
        || active.fast_read_slot_hot(right_reg as usize)
        || ((64..128).contains(&right_reg)
            && (active.fast_read_locals & (1_u128 << right_reg)) != 0)
    {
        let Value::Number(n) = regs[right_reg as usize] else {
            return None;
        };
        n
    } else {
        try_read_captured_number(active, meta, right_reg as usize)?
    };
    eval_number_compare(left, right, op)
}

#[inline(always)]
fn try_compare_const_numbers_slow(
    regs: &[Value],
    active: &ActiveFrameCache,
    meta: &FrameMeta<'_>,
    constants: &[Value],
    lhs_slot: usize,
    const_idx: usize,
    op: qjs_ast::BinaryOp,
) -> Option<bool> {
    let Some(Value::Number(right)) = constants.get(const_idx) else {
        return None;
    };
    let left = if active.fast_read_slot_hot(lhs_slot)
        || (lhs_slot >= 64 && (active.fast_read_locals & (1_u128 << lhs_slot)) != 0)
    {
        let Value::Number(n) = regs[lhs_slot] else {
            return None;
        };
        n
    } else {
        try_read_captured_number(active, meta, lhs_slot)?
    };
    eval_number_compare(left, *right, op)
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
    let Some(Value::Number(right)) = constants.get(const_idx) else {
        return None;
    };
    let left = cache.try_load_number(meta.realm)?;
    eval_number_compare(left, *right, op)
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
    let ok = match &regs[src as usize] {
        Value::Number(number) => {
            crate::bytecode::vm_props::array_index_from_number(*number).is_some()
        }
        Value::String(_) => true,
        _ => false,
    };
    if ok {
        if src_is_local {
            copy_reg_slot_fast(regs, dst as usize, src as usize);
        } else if dst != src {
            let value = std::mem::replace(&mut regs[src as usize], Value::Undefined);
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
    inst: RegInst,
    reg_code: &RegCode,
) -> bool {
    match inst.op {
        RegOp::Typeof => {
            let value = std::mem::replace(&mut regs[inst.b as usize], Value::Undefined);
            store_slot(
                &mut regs[inst.a as usize],
                Value::String(crate::bytecode::util::typeof_value(value)),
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
            let Value::String(key) = &regs[inst.c as usize] else {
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
            store_slot(&mut regs[inst.a as usize], Value::Boolean(enumerable));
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
    match crate::operations::eval_binary_without_env(left, op, right)? {
        Value::Boolean(cond) => Some(cond),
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
            let eq = match (left, right) {
                (Value::Undefined, Value::Undefined) | (Value::Null, Value::Null) => true,
                (Value::Boolean(l), Value::Boolean(r)) => *l == *r,
                (a, b) if std::mem::discriminant(a) != std::mem::discriminant(b) => false,
                _ => return None,
            };
            Some(if op == qjs_ast::BinaryOp::StrictEq {
                eq
            } else {
                !eq
            })
        }
        qjs_ast::BinaryOp::Eq | qjs_ast::BinaryOp::Ne => {
            let eq = match (left, right) {
                (Value::Null | Value::Undefined, Value::Null | Value::Undefined) => true,
                (Value::Boolean(l), Value::Boolean(r)) => *l == *r,
                (
                    Value::Null | Value::Undefined,
                    Value::Number(_)
                    | Value::Boolean(_)
                    | Value::String(_)
                    | Value::BigInt(_)
                    | Value::Object(_)
                    | Value::Array(_)
                    | Value::Map(_)
                    | Value::Set(_)
                    | Value::Proxy(_),
                )
                | (
                    Value::Number(_)
                    | Value::Boolean(_)
                    | Value::String(_)
                    | Value::BigInt(_)
                    | Value::Object(_)
                    | Value::Array(_)
                    | Value::Map(_)
                    | Value::Set(_)
                    | Value::Proxy(_),
                    Value::Null | Value::Undefined,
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
pub(super) fn eval_number_compare(l: f64, r: f64, op: qjs_ast::BinaryOp) -> Option<bool> {
    Some(match op {
        qjs_ast::BinaryOp::Lt => l < r,
        qjs_ast::BinaryOp::Le => l <= r,
        qjs_ast::BinaryOp::Gt => l > r,
        qjs_ast::BinaryOp::Ge => l >= r,
        qjs_ast::BinaryOp::Eq | qjs_ast::BinaryOp::StrictEq => l == r,
        qjs_ast::BinaryOp::Ne | qjs_ast::BinaryOp::StrictNe => l != r,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn symbol_primitive_does_not_hit_null_prototype_missing_property_ic() {
        assert_eq!(
            crate::eval(
                "const f = x => x.toString;\
                 const g = (o) => { const y = o; return y.valueOf; };\
                 function readThis() { 'use strict'; return this.toString; }\
                 const a = f(Object.create(null)) === undefined;\
                 const b = f(Symbol('s')) === Symbol.prototype.toString;\
                 const c = g(Object.create(null)) === undefined;\
                 const d = g(Symbol('t')) === Symbol.prototype.valueOf;\
                 const e = readThis.call(Object.create(null)) === undefined;\
                 const h = readThis.call(Symbol('u')) === Symbol.prototype.toString;\
                 a && b && c && d && e && h;"
            ),
            Ok(Value::Boolean(true))
        );
    }

    #[test]
    fn all_locals_fast_preserves_const_tdz_capture_and_direct_eval() {
        assert_eq!(
            crate::eval(
                "function mixed(a, b) {\
                     const c = a + b;\
                     let sum = 0;\
                     for (let i = 0; i < 5; i++) sum += c + i;\
                     let constErr = false;\
                     try { c = 99; } catch (e) { constErr = e instanceof TypeError; }\
                     let tdzErr = false;\
                     { try { tdzErr = (typeof late); } catch (e) { tdzErr = e instanceof ReferenceError; } let late = 7; }\
                     let cap = 1;\
                     const inc = () => { cap += 2; return cap; };\
                     const r1 = inc();\
                     const r2 = inc();\
                     let ev = 10;\
                     eval('ev = 42');\
                     return sum === 60 && constErr && tdzErr && r1 === 3 && r2 === 5 && cap === 5 && ev === 42;\
                 }\
                 mixed(4, 6);"
            ),
            Ok(Value::Boolean(true))
        );
    }

    #[test]
    fn equality_fast_paths_preserve_nan_signed_zero_bigint_string_and_is_html_dda() {
        assert_eq!(
            crate::eval_test262(
                "function cmp(a, b) {\
                     let r = 0;\
                     if (a === b) r |= 1;\
                     if (a !== b) r |= 2;\
                     if (a == b) r |= 4;\
                     if (a != b) r |= 8;\
                     return r;\
                 }\
                 const o1 = {}, o2 = {};\
                 const s1 = 'ab' + 'c', s2 = 'a' + 'bc', s3 = 'abd';\
                 const dda = __quickjsRustIsHTMLDDA;\
                 const sym1 = Symbol('x'), sym2 = Symbol('x');\
                 const ok = [\
                     cmp(NaN, NaN) === (2 | 8),\
                     cmp(+0, -0) === (1 | 4),\
                     cmp(1n, 1n) === (1 | 4),\
                     cmp(1n, 2n) === (2 | 8),\
                     cmp(1n, 1) === (2 | 4),\
                     cmp(s1, s2) === (1 | 4),\
                     cmp(s1, s3) === (2 | 8),\
                     cmp(o1, o1) === (1 | 4),\
                     cmp(o1, o2) === (2 | 8),\
                     cmp(o1, null) === (2 | 8),\
                     cmp(null, o1) === (2 | 8),\
                     cmp(o1, undefined) === (2 | 8),\
                     cmp(null, undefined) === (2 | 4),\
                     cmp(undefined, undefined) === (1 | 4),\
                     cmp(null, null) === (1 | 4),\
                     cmp(true, false) === (2 | 8),\
                     cmp(true, true) === (1 | 4),\
                     cmp(dda, null) === (2 | 4),\
                     cmp(null, dda) === (2 | 4),\
                     cmp(dda, undefined) === (2 | 4),\
                     cmp(undefined, dda) === (2 | 4),\
                     cmp(sym1, sym1) === (1 | 4),\
                     cmp(sym1, sym2) === (2 | 8),\
                     cmp(sym1, null) === (2 | 8),\
                 ];\
                 ok.every(Boolean);"
            ),
            Ok(Value::Boolean(true))
        );
    }

    #[test]
    fn dense_and_sparse_array_fast_paths_respect_holes_frozen_and_proto_accessors() {
        assert_eq!(
            crate::eval(
                "function work() {\
                     const dense = [10, 20, 30];\
                     let sum = 0;\
                     for (let i = 0; i < dense.length; i++) {\
                         dense[i] = dense[i] + i;\
                         sum += dense[i];\
                     }\
                     const sparse = new Array(8);\
                     for (let i = 0; i < 8; i++) sparse[i] = i * 2;\
                     let ssum = 0;\
                     for (let i = 0; i < 8; i++) ssum += sparse[i];\
                     const holey = [1, , 3];\
                     const h1 = holey[1] === undefined;\
                     const frozen = Object.freeze([5, 6]);\
                     let frozenThrew = false;\
                     (function() { 'use strict'; try { frozen[0] = 9; } catch (e) { frozenThrew = e instanceof TypeError; } })();\
                     const proto = {};\
                     let setterHits = 0;\
                     Object.defineProperty(proto, '1', { get() { return 77; }, set() { setterHits++; } });\
                     const child = new Array(3);\
                     Object.setPrototypeOf(child, proto);\
                     const protoGet = child[1] === 77;\
                     child[1] = 123;\
                     return sum === 63 && ssum === 56 && h1 && frozen[0] === 5 && frozenThrew && protoGet && setterHits === 1;\
                 }\
                 work();"
            ),
            Ok(Value::Boolean(true))
        );
    }

    #[cfg(debug_assertions)]
    #[test]
    #[should_panic(expected = "missing binding checkpoint")]
    fn dispatch_verifier_rejects_a_scope_transfer_without_a_checkpoint() {
        let script = qjs_parser::parse_script("let a=1; {let b=2; (() => b)();}").unwrap();
        let bytecode = crate::bytecode::compile_script(&script).unwrap();
        let (mut runtime, activation) = crate::context::HostRoot::script().into_parts();
        let mut vm = Vm::new(&bytecode, &mut runtime, activation).unwrap();
        let pc = bytecode
            .binding_plan
            .pc_scopes
            .iter()
            .enumerate()
            .find(|(pc, scope)| {
                scope.0 != 0 && bytecode.reg_code.insts[*pc].op != RegOp::BindingBoundary
            })
            .map(|(pc, _)| pc)
            .expect("nested binding scope");
        vm.set_binding_scope(Some(crate::binding::ScopeId(0)));
        vm.verify_dispatch_interval::<true>(
            vm.active.authoritative_slots,
            pc,
            &bytecode.reg_code.insts,
        );
    }
}
