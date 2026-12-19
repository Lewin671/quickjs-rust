//! Unified compile-time [`FrameTemplate`] driving `ExecFrame` creation,
//! in-dispatch `Call`/`New`/capturing-closure/lazy-`arguments` pushes, and T4
//! shared-stack callback entries without per-call metadata reconstruction.

use std::cell::Cell;

use crate::binding::{BindingKind, ScopeKind, WritePolicy};

use super::{Bytecode, slot_access};
use crate::bytecode::frame_bank::{
    CLEAN_SIMPLE, EXEC_IN_SEGMENT, STRICT, encode_written_range_count,
};
use crate::bytecode::reg_code::{NO_REG, RegOp};
use crate::bytecode::vm::ActiveFrameCache;
use crate::bytecode::vm::frame_access::{all_locals_mask, compute_fast_local_flags};

pub(in crate::bytecode) const RO_UPVALUE_DEMOTE_LIMIT: u8 = 8;

/// Maximum own Scope-0 captured slots initialized inline via `FrameStorage::cells`.
pub(in crate::bytecode) const MAX_INLINE_CELL_SLOTS: usize = 16;

pub(in crate::bytecode) const TPL_STRICT: u32 = 1 << 0;
pub(in crate::bytecode) const TPL_USES_THIS: u32 = 1 << 1;
pub(in crate::bytecode) const TPL_READS_NEW_TARGET: u32 = 1 << 2;
pub(in crate::bytecode) const TPL_CREATES_CLOSURES: u32 = 1 << 3;
pub(in crate::bytecode) const TPL_CREATES_CAPTURING_CLOSURES: u32 = 1 << 4;
pub(in crate::bytecode) const TPL_HAS_INLINE_CELLS: u32 = 1 << 5;
pub(in crate::bytecode) const TPL_ONLY_UPVALUE_CAPTURES: u32 = 1 << 6;
pub(in crate::bytecode) const TPL_LAZY_ARGUMENTS: u32 = 1 << 7;
pub(in crate::bytecode) const TPL_HAS_SLOPPY_GLOBAL_FALLBACK: u32 = 1 << 8;
pub(in crate::bytecode) const TPL_HAS_DYNAMIC_HIGH_LOCALS: u32 = 1 << 9;
pub(in crate::bytecode) const TPL_STATIC_ACTIVE_BASE: u32 = 1 << 10;
pub(in crate::bytecode) const TPL_STATIC_ACTIVE_SAFE: u32 = 1 << 11;
pub(in crate::bytecode) const TPL_CAN_SKIP_REFERENCES: u32 = 1 << 12;
pub(in crate::bytecode) const TPL_FULL_FRAME_DIRECT_MUTABLE: u32 = 1 << 13;
pub(in crate::bytecode) const TPL_GLOBAL_ISOLATED: u32 = 1 << 14;
pub(in crate::bytecode) const TPL_PROMOTE_RO_UPVALUES: u32 = 1 << 15;
pub(in crate::bytecode) const TPL_PROMOTE_EXTRA_GLOBALS: u32 = 1 << 16;
pub(in crate::bytecode) const TPL_HAS_DYNAMIC_SCOPE: u32 = 1 << 17;
pub(in crate::bytecode) const TPL_HAS_SUPER: u32 = 1 << 18;
pub(in crate::bytecode) const TPL_DIRECT_SEEDABLE_PARAMS: u32 = 1 << 19;

fn bytecode_needs_new_target_recursive(bc: &Bytecode) -> bool {
    bc.reads_new_target()
        || bc
            .reg_code
            .functions
            .iter()
            .any(|f| f.lexical_this && bytecode_needs_new_target_recursive(&f.bytecode))
}

#[derive(Clone, Debug)]
pub(in crate::bytecode) struct FrameTemplate {
    pub(in crate::bytecode) num_registers: u16,
    pub(in crate::bytecode) param_count: u16,
    pub(in crate::bytecode) contiguous_param_base: u16,
    pub(in crate::bytecode) written_range_count: u8,
    pub(in crate::bytecode) fast_local_flags: u8,
    pub(in crate::bytecode) written_ranges_hi: u64,
    pub(in crate::bytecode) base_exec_flags: u32,
    pub(in crate::bytecode) flags: u32,
    pub(in crate::bytecode) param_slots: Box<[u16]>,
    pub(in crate::bytecode) cell_slots: Box<[u16]>,
    pub(in crate::bytecode) cell_hoisted_mask: u128,
    pub(in crate::bytecode) cell_param_mask: u128,
    pub(in crate::bytecode) cell_init_mutable_mask: u128,
    pub(in crate::bytecode) fast_cell_index: [u8; 64],
    pub(in crate::bytecode) received_upvalues: Box<[(u16, u16)]>,
    pub(in crate::bytecode) received_upvalue_mask: u128,
    pub(in crate::bytecode) initialized_mutable_cells: u128,
    pub(in crate::bytecode) local_init_mask: u128,
    pub(in crate::bytecode) fast_read_locals: u128,
    pub(in crate::bytecode) fast_store_locals: u128,
    pub(in crate::bytecode) fast_assign_locals: u128,
    pub(in crate::bytecode) base_authoritative_slots: u128,
    pub(in crate::bytecode) all_locals_mask: u128,
    pub(in crate::bytecode) ro_loop_min_pc: u32,
    pub(in crate::bytecode) ro_loop_max_pc: u32,
    pub(in crate::bytecode) ro_upvalue_demotes: Cell<u8>,
    pub(in crate::bytecode) clean_active: ActiveFrameCache,
    pub(in crate::bytecode) clean_active_init_mutable: ActiveFrameCache,
    pub(in crate::bytecode) clean_active_promoted_ro: ActiveFrameCache,
}

impl FrameTemplate {
    #[inline(always)]
    pub(in crate::bytecode) fn has_flag(&self, flag: u32) -> bool {
        (self.flags & flag) != 0
    }

    #[inline(always)]
    pub(in crate::bytecode) fn uses_this(&self) -> bool {
        self.has_flag(TPL_USES_THIS)
    }

    #[inline(always)]
    pub(in crate::bytecode) fn reads_new_target(&self) -> bool {
        self.has_flag(TPL_READS_NEW_TARGET)
    }

    #[inline(always)]
    pub(in crate::bytecode) fn creates_closures(&self) -> bool {
        self.has_flag(TPL_CREATES_CLOSURES)
    }

    #[inline(always)]
    pub(in crate::bytecode) fn has_inline_cells(&self) -> bool {
        self.has_flag(TPL_HAS_INLINE_CELLS)
    }

    #[inline(always)]
    pub(in crate::bytecode) fn has_lazy_arguments(&self) -> bool {
        self.has_flag(TPL_LAZY_ARGUMENTS)
    }

    #[inline(always)]
    pub(in crate::bytecode) fn static_active_base(&self) -> bool {
        self.has_flag(TPL_STATIC_ACTIVE_BASE)
    }

    #[inline(always)]
    pub(in crate::bytecode) fn static_active_safe(&self) -> bool {
        self.has_flag(TPL_STATIC_ACTIVE_SAFE)
    }

    #[inline(always)]
    pub(in crate::bytecode) fn ro_upvalue_promotion_enabled(&self) -> bool {
        self.has_flag(TPL_PROMOTE_RO_UPVALUES)
            && self.ro_upvalue_demotes.get() < RO_UPVALUE_DEMOTE_LIMIT
    }

    #[inline(always)]
    pub(in crate::bytecode) fn note_ro_upvalue_demote(&self, delta: u8) {
        let cur = self.ro_upvalue_demotes.get();
        if cur < RO_UPVALUE_DEMOTE_LIMIT {
            self.ro_upvalue_demotes
                .set(cur.saturating_add(delta).min(RO_UPVALUE_DEMOTE_LIMIT));
        }
    }

    #[inline(always)]
    pub(in crate::bytecode) fn reset_ro_upvalue_demotes(&self) {
        self.ro_upvalue_demotes.set(0);
    }

    pub(super) fn compute(bc: &Bytecode) -> Option<Box<Self>> {
        if bc.global_scope
            || bc.locals.len() > u128::BITS as usize
            || usize::from(bc.reg_code.num_locals) != bc.locals.len()
            || bc.binding_plan.has_realm_lexicals
            || bc
                .locals
                .iter()
                .any(|local| local.compiler_temporary && local.is_received_upvalue())
        {
            return None;
        }
        let mut all_param_mask = 0_u128;
        let mut param_slots = Vec::with_capacity(bc.parameter_slots.len());
        for &slot in &bc.parameter_slots {
            if slot >= u128::BITS as usize {
                return None;
            }
            let bit = 1_u128 << slot;
            if all_param_mask & bit != 0 {
                return None;
            }
            all_param_mask |= bit;
            param_slots.push(slot as u16);
        }
        let has_sloppy_global_fallback = bc.locals.iter().any(|local| local.sloppy_global_fallback);
        let mut received_upvalue_mask = 0_u128;
        let mut received_upvalues = Vec::with_capacity(bc.received_upvalue_slots.len());
        for (idx, &slot) in bc.received_upvalue_slots.iter().enumerate() {
            if slot >= u128::BITS as usize || idx > u16::MAX as usize {
                return None;
            }
            received_upvalue_mask |= 1_u128 << slot;
            received_upvalues.push((slot as u16, idx as u16));
        }
        if ((bc.cached_hoisted_mask | all_param_mask) & received_upvalue_mask) != 0 {
            return None;
        }

        let has_dynamic_scope = bc.cached_contains_direct_eval
            || bc.cached_contains_with
            || bc.binding_plan.dynamic_scope_tree
            || bc.direct_eval_code;
        let has_super = bc.cached_contains_super_operation;
        let creates_closures = bc.creates_closures();
        let creates_capturing = bc.creates_capturing_closures();
        let has_fresh_iter_scope = bc
            .reg_code
            .insts
            .iter()
            .any(|inst| inst.op == RegOp::FreshIterationScope);
        let has_clear_local = bc
            .reg_code
            .insts
            .iter()
            .any(|inst| inst.op == RegOp::ClearLocal);

        // Determine lazy-arguments eligibility (orthogonal to inline cells).
        // When `creates_capturing` is true, require that `arguments` itself is
        // not captured by a nested closure, and in sloppy mode (mapped
        // arguments) that no mapped formal parameter is captured into an inline cell.
        let lazy_arguments_slot = if bc.cached_needs_arguments_object
            && !has_dynamic_scope
            && !has_super
            && bc.has_direct_seedable_parameters()
            && bc.binding_plan.arguments_body_copy.is_none()
            && bc.binding_plan.prologue_end.is_none()
            && let Some(arg_slot) = bc.binding_plan.arguments_slot
            && arg_slot < u128::BITS as usize
            && !bc.binding_plan.closure_captured_slots.contains(&arg_slot)
            && (bc.is_strict()
                || bc
                    .binding_plan
                    .parameters
                    .mapped_slots
                    .iter()
                    .flatten()
                    .all(|ps| !bc.binding_plan.closure_captured_slots.contains(ps)))
        {
            Some(arg_slot as u16)
        } else {
            None
        };

        // Determine capturing-closure eligibility:
        //  - Case A (`only_upvalue_captures`): child closures only capture
        //    received upvalues (0 own escaping slots), needing 0 inline cells.
        //  - Case B (`has_inline_cells`): 1..=MAX_INLINE_CELL_SLOTS own Scope-0
        //    slots captured by nested `NewFunction`s, all `< 64`, initialized
        //    directly into `FrameStorage::cells`.
        let mut only_upvalue_captures = false;
        let mut cell_slots_vec: Vec<u16> = Vec::new();
        let mut cell_slot_mask = 0_u128;
        let mut cell_hoisted_mask = 0_u128;
        let mut cell_param_mask = 0_u128;
        let mut cell_init_mutable_mask = 0_u128;
        let mut fast_cell_index = [u8::MAX; 64];

        if creates_capturing
            && !has_dynamic_scope
            && !has_super
            && !has_fresh_iter_scope
            && (!bc.cached_needs_arguments_object || lazy_arguments_slot.is_some())
            && bc.binding_plan.prologue_end.is_none()
            && bc.has_direct_seedable_parameters()
        {
            let lazy_arg_usize = lazy_arguments_slot.map(usize::from);
            let is_uncaptured_lazy_mapped = |s: usize| {
                lazy_arg_usize.is_some()
                    && !bc.binding_plan.closure_captured_slots.contains(&s)
                    && bc.binding_plan.parameters.mapped_slots.contains(&Some(s))
            };
            let own_escaping: Vec<usize> = bc
                .binding_plan
                .escaping_slots
                .iter()
                .copied()
                .filter(|&s| {
                    lazy_arg_usize != Some(s)
                        && !is_uncaptured_lazy_mapped(s)
                        && bc.locals.get(s).is_some_and(|l| {
                            !l.compiler_temporary
                                && !l.is_received_upvalue()
                                && !l.sloppy_global_fallback
                        })
                })
                .collect();
            let own_cell_slots: Vec<usize> = bc
                .binding_plan
                .cell_slots
                .iter()
                .copied()
                .filter(|&s| lazy_arg_usize != Some(s))
                .collect();
            if own_escaping.is_empty() && own_cell_slots.is_empty() {
                only_upvalue_captures = true;
            } else if !has_sloppy_global_fallback
                && !own_escaping.is_empty()
                && own_escaping.len() <= MAX_INLINE_CELL_SLOTS
                && own_escaping.len() == own_cell_slots.len()
                && own_escaping
                    .iter()
                    .zip(&own_cell_slots)
                    .all(|(a, b)| a == b)
            {
                let all_scope0_ok = own_escaping.iter().all(|&s| {
                    s < 64
                        && bc
                            .binding_plan
                            .local_bindings
                            .get(s)
                            .copied()
                            .flatten()
                            .is_some_and(|bid| {
                                bc.binding_plan.scopes.iter().any(|sc| {
                                    matches!(
                                        sc.kind,
                                        ScopeKind::Script
                                            | ScopeKind::Parameters
                                            | ScopeKind::FunctionBody
                                            | ScopeKind::FunctionName
                                    ) && sc.declarations.contains(&bid)
                                })
                            })
                });
                if all_scope0_ok {
                    for (idx, &s) in own_escaping.iter().enumerate() {
                        let bit = 1_u128 << s;
                        cell_slots_vec.push(s as u16);
                        cell_slot_mask |= bit;
                        fast_cell_index[s] = idx as u8;
                        let local = &bc.locals[s];
                        if local.parameter {
                            cell_param_mask |= bit;
                            cell_hoisted_mask |= bit;
                        } else if local.hoisted {
                            cell_hoisted_mask |= bit;
                        }
                        if (cell_hoisted_mask & bit) != 0
                            && let Some(bid) = bc.binding_plan.local_bindings[s]
                        {
                            let meta = &bc.binding_plan.bindings[bid.0];
                            if meta.strict_write == WritePolicy::InitializedMutable
                                && !meta.deletable
                                && meta.mutable
                                && matches!(meta.kind, BindingKind::Var | BindingKind::Parameter)
                                && meta.name == local.name
                            {
                                cell_init_mutable_mask |= bit;
                            }
                        }
                    }
                }
            }
        }

        let excluded_special_mask =
            cell_slot_mask | lazy_arguments_slot.map_or(0_u128, |s| 1_u128 << usize::from(s));

        let base_authoritative_slots =
            bc.locals
                .iter()
                .enumerate()
                .fold(0_u128, |mask, (slot, local)| {
                    if local.sloppy_global_fallback || local.is_received_upvalue() {
                        mask
                    } else {
                        mask | (1_u128 << slot)
                    }
                })
                & !excluded_special_mask;

        let local_init_mask =
            (bc.cached_hoisted_mask | all_param_mask | bc.binding_plan.preinit_non_tdz_mask)
                & !excluded_special_mask;

        let static_active_base = (local_init_mask & base_authoritative_slots)
            == base_authoritative_slots
            && !has_clear_local
            && !has_sloppy_global_fallback;

        let has_inline_cells = !cell_slots_vec.is_empty();

        let can_skip_references =
            !bc.binding_plan.references.dynamic && bc.binding_plan.references.sites.is_empty();
        let reads_new_target = bytecode_needs_new_target_recursive(bc);
        let fast_store_locals = base_authoritative_slots & bc.cached_mutable_mask;
        let fast_read_locals = base_authoritative_slots & local_init_mask;
        let fast_assign_locals = fast_store_locals & local_init_mask;
        let all_locals_mask = all_locals_mask(bc.locals.len());
        let fast_local_flags =
            compute_fast_local_flags(all_locals_mask, fast_read_locals, fast_assign_locals);
        let contiguous_param_base = match param_slots.first().copied() {
            None => 0,
            Some(base)
                if param_slots
                    .iter()
                    .enumerate()
                    .all(|(idx, &slot)| usize::from(slot) == usize::from(base) + idx) =>
            {
                base
            }
            Some(_) => NO_REG,
        };
        let has_dynamic_high_locals = (32..bc.locals.len()).any(|slot| {
            ((base_authoritative_slots & (1_u128 << slot)) != 0
                || bc.locals[slot].sloppy_global_fallback)
                && (local_init_mask & (1_u128 << slot)) == 0
        });
        let (written_ranges_u8, written_range_count) = match bc.reg_code.written_ranges.as_ref() {
            [] => ([0, 0, 0, 0], 0_u8),
            [r0] if r0.end <= u16::from(u8::MAX) => ([r0.start as u8, r0.end as u8, 0, 0], 1_u8),
            [r0, r1] if r0.end <= u16::from(u8::MAX) && r1.end <= u16::from(u8::MAX) => (
                [r0.start as u8, r0.end as u8, r1.start as u8, r1.end as u8],
                2_u8,
            ),
            _ => ([0, 0, 0, 0], u8::MAX),
        };
        let written_ranges_hi = u64::from(u32::from_ne_bytes(written_ranges_u8)) << 32;
        let base_exec_flags = CLEAN_SIMPLE
            | EXEC_IN_SEGMENT
            | encode_written_range_count(written_range_count)
            | if bc.strict { STRICT } else { 0 };
        let param_count = param_slots.len() as u16;
        let initialized_mutable_cells =
            bc.binding_plan.initialized_mutable_cells & received_upvalue_mask;
        let clean_active = ActiveFrameCache {
            slow_flags: 0,
            fast_local_flags,
            active_reference_count: 0,
            binding_scope_raw: crate::bytecode::vm::NO_BINDING_SCOPE,
            local_init_mask,
            fast_read_locals,
            fast_store_locals,
            fast_assign_locals,
            authoritative_slots: base_authoritative_slots,
            initialized_mutable_slots: cell_init_mutable_mask,
            realm_binding_slots: 0,
            realm_binding_generation: u64::MAX,
            #[cfg(debug_assertions)]
            authority_changed_in_segment: false,
        };
        let mut clean_active_init_mutable = clean_active;
        clean_active_init_mutable.initialized_mutable_slots =
            cell_init_mutable_mask | initialized_mutable_cells;
        let mut clean_active_promoted_ro = clean_active;
        let promoted_read = fast_read_locals | received_upvalue_mask;
        clean_active_promoted_ro.fast_read_locals = promoted_read;
        clean_active_promoted_ro.fast_local_flags =
            compute_fast_local_flags(all_locals_mask, promoted_read, fast_assign_locals);
        let full_frame_direct_mutable_eligible = !has_sloppy_global_fallback
            && !creates_closures
            && !has_dynamic_scope
            && bc.binding_plan.cell_slots.is_empty()
            && bc.binding_plan.arguments_slot.is_none()
            && bc.binding_plan.sloppy_global_slots.is_empty()
            && bc.has_direct_local_upvalue_routes();
        let uses_this = bc.needs_call_receiver();
        let is_global_isolated = !creates_closures
            && !reads_new_target
            && !has_dynamic_scope
            && !has_inline_cells
            && lazy_arguments_slot.is_none()
            && slot_access::is_reg_code_global_isolated(&bc.reg_code.insts);
        let ro_loop_span = if !has_inline_cells && lazy_arguments_slot.is_none() {
            slot_access::compute_promote_ro_upvalues(
                &bc.reg_code.insts,
                received_upvalues.len(),
                received_upvalue_mask,
            )
        } else {
            None
        };
        let promote_ro_upvalues = ro_loop_span.is_some();
        let (ro_loop_min_pc, ro_loop_max_pc) = ro_loop_span.unwrap_or((u32::MAX, 0));
        let static_active_safe = static_active_base && !promote_ro_upvalues;
        let promote_extra_globals = !has_dynamic_scope
            && !has_inline_cells
            && lazy_arguments_slot.is_none()
            && slot_access::compute_promote_extra_globals(
                &bc.reg_code.insts,
                received_upvalues.len(),
            );

        let mut flags = 0_u32;
        if bc.strict {
            flags |= TPL_STRICT;
        }
        if uses_this {
            flags |= TPL_USES_THIS;
        }
        if reads_new_target {
            flags |= TPL_READS_NEW_TARGET;
        }
        if creates_closures {
            flags |= TPL_CREATES_CLOSURES;
        }
        if creates_capturing {
            flags |= TPL_CREATES_CAPTURING_CLOSURES;
        }
        if has_inline_cells {
            flags |= TPL_HAS_INLINE_CELLS;
        }
        if only_upvalue_captures {
            flags |= TPL_ONLY_UPVALUE_CAPTURES;
        }
        if lazy_arguments_slot.is_some() {
            flags |= TPL_LAZY_ARGUMENTS;
        }
        if has_sloppy_global_fallback {
            flags |= TPL_HAS_SLOPPY_GLOBAL_FALLBACK;
        }
        if has_dynamic_high_locals {
            flags |= TPL_HAS_DYNAMIC_HIGH_LOCALS;
        }
        if static_active_base {
            flags |= TPL_STATIC_ACTIVE_BASE;
        }
        if static_active_safe {
            flags |= TPL_STATIC_ACTIVE_SAFE;
        }
        if can_skip_references {
            flags |= TPL_CAN_SKIP_REFERENCES;
        }
        if full_frame_direct_mutable_eligible {
            flags |= TPL_FULL_FRAME_DIRECT_MUTABLE;
        }
        if is_global_isolated {
            flags |= TPL_GLOBAL_ISOLATED;
        }
        if promote_ro_upvalues {
            flags |= TPL_PROMOTE_RO_UPVALUES;
        }
        if promote_extra_globals {
            flags |= TPL_PROMOTE_EXTRA_GLOBALS;
        }
        if has_dynamic_scope {
            flags |= TPL_HAS_DYNAMIC_SCOPE;
        }
        if has_super {
            flags |= TPL_HAS_SUPER;
        }
        if bc.has_direct_seedable_parameters() {
            flags |= TPL_DIRECT_SEEDABLE_PARAMS;
        }

        Some(Box::new(Self {
            num_registers: bc.reg_code.num_registers,
            param_count,
            contiguous_param_base,
            written_range_count,
            fast_local_flags,
            written_ranges_hi,
            base_exec_flags,
            flags,
            param_slots: param_slots.into_boxed_slice(),
            cell_slots: cell_slots_vec.into_boxed_slice(),
            cell_hoisted_mask,
            cell_param_mask,
            cell_init_mutable_mask,
            fast_cell_index,
            received_upvalues: received_upvalues.into_boxed_slice(),
            received_upvalue_mask,
            initialized_mutable_cells,
            local_init_mask,
            fast_read_locals,
            fast_store_locals,
            fast_assign_locals,
            base_authoritative_slots,
            all_locals_mask,
            ro_loop_min_pc,
            ro_loop_max_pc,
            ro_upvalue_demotes: Cell::new(0),
            clean_active,
            clean_active_init_mutable,
            clean_active_promoted_ro,
        }))
    }
}
