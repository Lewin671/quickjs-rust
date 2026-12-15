//! Unified `FrameTemplate` + `FrameCallPlan` classification, T1 outer JS call /
//! construct pushes, inline cell initialization, and lazy `arguments` staging.

use crate::{
    Function, RuntimeError, Value,
    binding::BindingCell,
    function::{
        class_has_only_direct_public_fields, has_only_constant_public_fields,
        lexical_scope_admits_entry,
    },
};

use super::{
    frame_bank::{
        CONSTRUCT, DIRECT_MUTABLE_UPVALUES, EXEC_STATIC_ACTIVE, FAST_CAPTURED_CELLS, FrameStorage,
        HAS_INLINE_CELLS, LAZY_ARGUMENTS, LEXICAL_THIS, PREFIX, READONLY_UPVALUES, clear_slot,
        receiver_for_used_this, store_into_undefined_slot, store_number_slot,
    },
    frame_stack::FrameExit,
    ir::{
        Bytecode, FrameTemplate, TPL_CAN_SKIP_REFERENCES, TPL_CREATES_CAPTURING_CLOSURES,
        TPL_DIRECT_SEEDABLE_PARAMS, TPL_GLOBAL_ISOLATED, TPL_HAS_DYNAMIC_HIGH_LOCALS,
        TPL_HAS_DYNAMIC_SCOPE, TPL_HAS_SLOPPY_GLOBAL_FALLBACK, TPL_HAS_SUPER,
        TPL_ONLY_UPVALUE_CAPTURES, TPL_PROMOTE_EXTRA_GLOBALS,
    },
    reg_code::{
        FLAG_CALL_ARG0_TEMP, FLAG_CALL_ARG1_TEMP, FLAG_MATH_BIN_OP_MASK, GuardedMathBinaryOp,
        NO_REG, RegInst,
    },
    vm::{ActiveFrameCache, Vm, frame_access::ALL_LOCALS_FAST_READ},
    vm_bindings::clone_local_value,
};

pub(super) const PLAN_UNKNOWN: u16 = 0;
pub(super) const PLAN_INELIGIBLE: u16 = 1;
pub(super) const PLAN_NO_UPVALUES: u16 = 2;
pub(super) const PLAN_READONLY_UPVALUES: u16 = 3;
pub(super) const PLAN_DIRECT_MUTABLE_UPVALUES: u16 = 4;
pub(super) const PLAN_SLOPPY_DIRECT: u16 = 5;
pub(super) const PLAN_UPVALUE_KIND_MASK: u16 = 0x0007;

/// Function has no upvalues, no `this`, is in-dispatch eligible, and its
/// bytecode contains only pure local/const/arithmetic/branch/return ops that
/// can never read or mutate `globalThis` or call arbitrary JS. Safe to call
/// in-dispatch even while the caller holds `PROMOTED_GLOBALS`.
pub(super) const PLAN_GLOBAL_ISOLATED: u16 = 1 << 3;
/// Callee body does not observe `this`.
pub(super) const PLAN_NO_THIS: u16 = 1 << 4;
/// Admitted for Phase-1 in-dispatch ordinary call push (`CallLocal`/`CallGlobal`/
/// `Call`/`CallResolved`). Never set for class constructors.
pub(super) const PLAN_IN_DISPATCH: u16 = 1 << 5;
/// Admitted for `CLEAN_SIMPLE` (`HAS_AUX == 0`) execution.
pub(super) const PLAN_CLEAN_SIMPLE: u16 = 1 << 6;
/// Requires dynamic reference-admission hooks (`REFERENCE_HOOKS`).
pub(super) const PLAN_NEEDS_REF_HOOKS: u16 = 1 << 7;
/// Pre-allocates own Scope-0 captured `BindingCell`s into `FrameStorage::cells`.
pub(super) const PLAN_HAS_INLINE_CELLS: u16 = 1 << 8;
/// Preserves raw call arguments in `regs[num_regs..num_regs + argc]` and lazily
/// materializes the `arguments` object only on demand.
pub(super) const PLAN_LAZY_ARGUMENTS: u16 = 1 << 9;
/// Single-bit ultra-hot guard for no-receiver plain calls (`CallLocal`/`CallGlobal`/
/// `Call`): `PLAN_IN_DISPATCH`, neither inline cells nor lazy arguments, and
/// `this` is either unused or strict non-lexical (`undefined`).
pub(super) const PLAN_PLAIN_NO_RECV_FAST: u16 = 1 << 10;
/// Admitted for Phase-1 in-dispatch `RegOp::New` (ordinary constructor or base
/// class constructor with zero or constant-only public fields).
pub(super) const PLAN_CONSTRUCT_IN_DISPATCH: u16 = 1 << 11;
/// Base class constructor carries >= 1 constant-only public field requiring
/// `try_install_constant_public_fields` before pushing the `ExecFrame`.
pub(super) const PLAN_CONSTRUCT_CONST_FIELDS: u16 = 1 << 12;
/// Admitted for ordinary calls via `FrameTemplate` (Phase 1, T1, or T4).
/// Never set for class constructors.
pub(super) const PLAN_CALL_ADMITTED: u16 = 1 << 13;
/// Admitted for `new` construction via `FrameTemplate` (Phase 1, T1, or T4).
pub(super) const PLAN_CONSTRUCT_ADMITTED: u16 = 1 << 14;

#[inline]
fn classify_frame_call_plan(
    func: &Function,
    bytecode: &Bytecode,
    tpl: &FrameTemplate,
) -> Option<u16> {
    if func.bound.is_some()
        || func.native_entry.is_some()
        || func.is_generator
        || func.is_async
        || func.has_name_binding
        || !func.creation_context().imports().is_empty()
        || tpl.has_flag(TPL_HAS_DYNAMIC_SCOPE)
        || tpl.has_flag(TPL_HAS_SUPER)
        || !tpl.has_flag(TPL_DIRECT_SEEDABLE_PARAMS)
        || (func.lexical_this && (tpl.uses_this() || tpl.reads_new_target()))
        || (func.lexical_arguments && bytecode.reads_arguments())
        || (tpl.creates_closures() && func.lexical_scope().is_some())
        || (bytecode.needs_arguments_object() && !tpl.has_lazy_arguments())
        || (tpl.has_flag(TPL_CREATES_CAPTURING_CLOSURES)
            && !tpl.has_inline_cells()
            && !tpl.has_flag(TPL_ONLY_UPVALUE_CAPTURES))
    {
        return None;
    }

    if func.is_class_constructor
        && (!func.constructable
            || func.is_derived_constructor
            || !class_has_only_direct_public_fields(func))
    {
        return None;
    }

    let base_kind = if !bytecode.has_direct_local_upvalue_routes() {
        PLAN_NO_UPVALUES
    } else if bytecode.direct_readonly_received_upvalue_slots().is_some()
        && func.upvalues.len() == tpl.received_upvalues.len()
    {
        PLAN_READONLY_UPVALUES
    } else if func.upvalues.len() == tpl.received_upvalues.len() {
        if tpl.has_flag(TPL_HAS_SLOPPY_GLOBAL_FALLBACK) {
            PLAN_SLOPPY_DIRECT
        } else {
            PLAN_DIRECT_MUTABLE_UPVALUES
        }
    } else {
        return None;
    };

    // `func.creation_context()`, `func.has_initialized_mutable_upvalues()`, and
    // `FrameTemplate` are immutable for the function's lifetime, so both
    // reference-hook and `CLEAN_SIMPLE` eligibility can be memoized once here.
    let needs_ref_hooks = !tpl.has_flag(TPL_CAN_SKIP_REFERENCES)
        && !bytecode.binding_plan.references.can_skip(
            super::reference_admission::AdmissionContext {
                creation: func.creation_context(),
                has_scope_cursor: false,
                has_global_root: false,
            },
        );
    let clean_simple = !needs_ref_hooks
        && !tpl.has_flag(TPL_HAS_DYNAMIC_HIGH_LOCALS)
        && match base_kind {
            PLAN_NO_UPVALUES | PLAN_READONLY_UPVALUES => true,
            PLAN_DIRECT_MUTABLE_UPVALUES | PLAN_SLOPPY_DIRECT => {
                func.has_initialized_mutable_upvalues() || tpl.initialized_mutable_cells == 0
            }
            _ => false,
        };

    // Inline cells and lazy `arguments` rely on `CLEAN_SIMPLE` frame invariants.
    if !clean_simple && (tpl.has_inline_cells() || tpl.has_lazy_arguments()) {
        return None;
    }

    let mut raw = base_kind;
    if needs_ref_hooks {
        raw |= PLAN_NEEDS_REF_HOOKS;
    }
    if clean_simple {
        raw |= PLAN_CLEAN_SIMPLE;
    }
    if !tpl.uses_this() {
        raw |= PLAN_NO_THIS;
    }
    if tpl.has_inline_cells() {
        raw |= PLAN_HAS_INLINE_CELLS;
    }
    if tpl.has_lazy_arguments() {
        raw |= PLAN_LAZY_ARGUMENTS;
    }

    let in_dispatch_base = clean_simple
        && func.lexical_scope_proof.get() == 0
        && tpl.contiguous_param_base != NO_REG
        && !bytecode.reg_code.insts.is_empty()
        && (!func.lexical_this || !tpl.uses_this())
        && !tpl.has_flag(TPL_PROMOTE_EXTRA_GLOBALS);

    if !func.is_class_constructor {
        raw |= PLAN_CALL_ADMITTED;
        if in_dispatch_base {
            raw |= PLAN_IN_DISPATCH;
            if base_kind == PLAN_NO_UPVALUES
                && (raw & (PLAN_NO_THIS | PLAN_HAS_INLINE_CELLS | PLAN_LAZY_ARGUMENTS))
                    == PLAN_NO_THIS
                && tpl.has_flag(TPL_GLOBAL_ISOLATED)
            {
                raw |= PLAN_GLOBAL_ISOLATED;
            }
            if (raw & (PLAN_HAS_INLINE_CELLS | PLAN_LAZY_ARGUMENTS)) == 0
                && ((raw & PLAN_NO_THIS) != 0 || (func.is_strict && !func.lexical_this))
            {
                raw |= PLAN_PLAIN_NO_RECV_FAST;
            }
        }
        if func.constructable && !func.is_derived_constructor {
            raw |= PLAN_CONSTRUCT_ADMITTED;
            if in_dispatch_base && !tpl.reads_new_target() && !func.lexical_this {
                raw |= PLAN_CONSTRUCT_IN_DISPATCH;
            }
        }
    } else {
        raw |= PLAN_CONSTRUCT_ADMITTED;
        if in_dispatch_base && !tpl.reads_new_target() {
            if !func.has_instance_elements() {
                raw |= PLAN_CONSTRUCT_IN_DISPATCH;
            } else if has_only_constant_public_fields(func) {
                raw |= PLAN_CONSTRUCT_IN_DISPATCH | PLAN_CONSTRUCT_CONST_FIELDS;
            }
        }
    }

    Some(raw)
}

#[inline(never)]
fn non_contiguous_two_param_slots(param_slots: &[u16], copy_count: usize) -> (usize, usize) {
    (
        if copy_count >= 1 {
            param_slots[0] as usize
        } else {
            0
        },
        if copy_count >= 2 {
            param_slots[1] as usize
        } else {
            0
        },
    )
}

#[inline(never)]
pub(super) fn stage_non_contiguous_direct_leaf_args(
    registers: &mut [Value],
    caller_arg_start: usize,
    callee_base: usize,
    copy_count: usize,
) {
    let (callers, callee_region) = registers.split_at_mut(callee_base - PREFIX);
    let (prefix, callee_tail) = callee_region.split_at_mut(PREFIX);
    let Some(callee_fn) = (prefix[0]).as_function() else {
        unreachable!("pushed template callee");
    };
    let param_slots = &callee_fn
        .bytecode
        .as_deref()
        .expect("checked bytecode")
        .frame_template()
        .expect("checked frame template")
        .param_slots;
    for (i, &slot) in param_slots.iter().take(copy_count).enumerate() {
        let val = std::mem::replace(&mut callers[caller_arg_start + i], Value::undefined());
        // Fresh callee window is guaranteed `Value::Undefined` by `push_clean_direct_leaf`,
        // and `FrameTemplate::compute` rejects duplicate parameter slots.
        store_into_undefined_slot(&mut callee_tail[slot as usize], val);
    }
}

/// Allocates and initializes own Scope-0/FunctionBody captured `BindingCell`s
/// in `storage.cells` for a newly pushed `HAS_INLINE_CELLS` frame whose
/// positional parameters have already been staged into
/// `storage.registers[callee_base..]`.
///
/// Returns `true` if inline cells were installed (`cell_base` fits in the
/// 20-bit `prefix[3]` field). Returns `false` (clearing `HAS_INLINE_CELLS`,
/// `CLEAN_SIMPLE`, and `EXEC_STATIC_ACTIVE` without mutating `storage.cells` or
/// `prefix[3]`) when `cell_base > INLINE_CELL_BASE_MASK`, signalling the caller
/// to demote the frame to `ColdFrame` and populate cells via
/// [`populate_cold_cells_for_frame`].
#[inline(never)]
pub(super) fn populate_inline_cells_for_frame(
    storage: &mut FrameStorage,
    top: usize,
    callee_base: usize,
    tpl: &FrameTemplate,
    bc: &Bytecode,
) -> bool {
    let cell_count = tpl.cell_slots.len();
    debug_assert!(cell_count > 0);
    let cell_base = storage.cell_top;
    if (cell_base as u64) > super::frame_bank::INLINE_CELL_BASE_MASK {
        storage.frames[top].flags &=
            !(HAS_INLINE_CELLS | super::frame_bank::CLEAN_SIMPLE | EXEC_STATIC_ACTIVE);
        return false;
    }
    let needed = cell_base + cell_count;
    storage.reserve_cells(needed);
    storage.cell_top = needed;
    storage.registers[callee_base - PREFIX + 3] =
        super::frame_bank::pack_inline_cell_prefix3(cell_base, tpl.local_init_mask as u32);

    for (cidx, &slot_u16) in tpl.cell_slots.iter().enumerate() {
        let slot = usize::from(slot_u16);
        let bit = 1_u128 << slot;
        let initial = if (tpl.cell_param_mask & bit) != 0 {
            Some(std::mem::replace(
                &mut storage.registers[callee_base + slot],
                Value::undefined(),
            ))
        } else if (tpl.cell_hoisted_mask & bit) != 0 {
            Some(Value::undefined())
        } else {
            None
        };
        let meta = bc.binding_meta(slot).expect("inline cell binding metadata");
        storage.cells[cell_base + cidx] = Some(BindingCell::with_metadata(meta, initial));
    }
    storage.frames[top].flags |= HAS_INLINE_CELLS;
    true
}

/// Cold overflow fallback for [`populate_inline_cells_for_frame`] when
/// `storage.cell_top` exceeds the 20-bit `prefix[3]` limit: installs the
/// frame's own captured `BindingCell`s directly into `cold.local_upvalues`.
#[cold]
#[inline(never)]
pub(super) fn populate_cold_cells_for_frame(
    storage: &mut FrameStorage,
    cold: &mut super::vm::ColdFrame,
    callee_base: usize,
    tpl: &FrameTemplate,
    bc: &Bytecode,
) {
    if cold.local_upvalues.len() < bc.locals.len() {
        cold.local_upvalues.resize_with(bc.locals.len(), || None);
    }
    for &slot_u16 in tpl.cell_slots.iter() {
        let slot = usize::from(slot_u16);
        let bit = 1_u128 << slot;
        let initial = if (tpl.cell_param_mask & bit) != 0 {
            Some(std::mem::replace(
                &mut storage.registers[callee_base + slot],
                Value::undefined(),
            ))
        } else if (tpl.cell_hoisted_mask & bit) != 0 {
            Some(Value::undefined())
        } else {
            None
        };
        let meta = bc.binding_meta(slot).expect("inline cell binding metadata");
        cold.local_upvalues[slot] = Some(BindingCell::with_metadata(meta, initial));
    }
}

#[inline(always)]
fn fast_read_slot_high(active: &ActiveFrameCache, slot: u16) -> bool {
    slot < 128 && (((active.fast_read_locals >> 64) as u64) & (1_u64 << (slot - 64))) != 0
}

#[inline(always)]
fn fast_read_args(
    active: &ActiveFrameCache,
    arg0_slot: u16,
    arg1_slot: u16,
    argc: usize,
    temp_flags: u8,
) -> bool {
    let arg0_fast = argc < 1
        || (temp_flags & FLAG_CALL_ARG0_TEMP) != 0
        || fast_read_slot_any(active, arg0_slot);
    let arg1_fast = argc < 2
        || (temp_flags & FLAG_CALL_ARG1_TEMP) != 0
        || fast_read_slot_any(active, arg1_slot);
    arg0_fast && arg1_fast
}

#[inline(always)]
fn clear_temp_call_slots(
    regs: &mut [Value],
    caller_base: usize,
    arg0_slot: u16,
    arg1_slot: u16,
    argc: usize,
    temp_flags: u8,
    skip_dst: u16,
) {
    if temp_flags == 0 {
        return;
    }
    if argc >= 1 && (temp_flags & FLAG_CALL_ARG0_TEMP) != 0 && arg0_slot != skip_dst {
        clear_slot(&mut regs[caller_base + arg0_slot as usize]);
    }
    if argc >= 2 && (temp_flags & FLAG_CALL_ARG1_TEMP) != 0 && arg1_slot != skip_dst {
        clear_slot(&mut regs[caller_base + arg1_slot as usize]);
    }
}

#[inline(always)]
fn fast_read_slot_any(active: &ActiveFrameCache, slot: u16) -> bool {
    if slot < 64 {
        ((active.fast_read_locals as u64) & (1_u64 << slot)) != 0
    } else {
        fast_read_slot_high(active, slot)
    }
}

#[cold]
#[inline(never)]
pub(super) fn clear_caller_arg_tail(registers: &mut [Value], start: usize, count: usize) {
    for slot in &mut registers[start..start + count] {
        clear_slot(slot);
    }
}

/// Precomputes `frame_call_plan` for zero-capture, no-scope-proof plain closures
/// whose reference admission is unconditionally skippable (`TPL_CAN_SKIP_REFERENCES`).
/// Returns `PLAN_UNKNOWN` when dynamic or realm-dependent classification is needed
/// so `resolve_frame_call_plan` runs on first call instead.
#[allow(clippy::too_many_arguments)]
pub(super) fn compute_static_no_capture_call_plan(
    bytecode: &Bytecode,
    has_name_binding: bool,
    constructable: bool,
    is_strict: bool,
    lexical_this: bool,
    lexical_arguments: bool,
    is_generator: bool,
    is_async: bool,
) -> u16 {
    if is_generator
        || is_async
        || has_name_binding
        || !bytecode.binding_plan.received.is_empty()
        || bytecode.has_direct_local_upvalue_routes()
        || (lexical_arguments && bytecode.reads_arguments())
    {
        return PLAN_UNKNOWN;
    }
    let Some(tpl) = bytecode.frame_template() else {
        return PLAN_UNKNOWN;
    };
    if !tpl.has_flag(TPL_CAN_SKIP_REFERENCES)
        || tpl.has_flag(TPL_HAS_DYNAMIC_SCOPE)
        || tpl.has_flag(TPL_HAS_SUPER)
        || !tpl.has_flag(TPL_DIRECT_SEEDABLE_PARAMS)
        || (lexical_this && (tpl.uses_this() || tpl.reads_new_target()))
        || (bytecode.needs_arguments_object() && !tpl.has_lazy_arguments())
        || (tpl.has_flag(TPL_CREATES_CAPTURING_CLOSURES)
            && !tpl.has_inline_cells()
            && !tpl.has_flag(TPL_ONLY_UPVALUE_CAPTURES))
    {
        return PLAN_UNKNOWN;
    }
    let clean_simple = !tpl.has_flag(TPL_HAS_DYNAMIC_HIGH_LOCALS);
    if !clean_simple && (tpl.has_inline_cells() || tpl.has_lazy_arguments()) {
        return PLAN_UNKNOWN;
    }
    let mut raw = PLAN_NO_UPVALUES | PLAN_CALL_ADMITTED;
    if clean_simple {
        raw |= PLAN_CLEAN_SIMPLE;
    }
    if !tpl.uses_this() {
        raw |= PLAN_NO_THIS;
    }
    if tpl.has_inline_cells() {
        raw |= PLAN_HAS_INLINE_CELLS;
    }
    if tpl.has_lazy_arguments() {
        raw |= PLAN_LAZY_ARGUMENTS;
    }
    let in_dispatch_base = clean_simple
        && tpl.contiguous_param_base != NO_REG
        && !bytecode.reg_code.insts.is_empty()
        && (!lexical_this || !tpl.uses_this())
        && !tpl.has_flag(TPL_PROMOTE_EXTRA_GLOBALS);
    if in_dispatch_base {
        raw |= PLAN_IN_DISPATCH;
        if (raw & (PLAN_NO_THIS | PLAN_HAS_INLINE_CELLS | PLAN_LAZY_ARGUMENTS)) == PLAN_NO_THIS
            && tpl.has_flag(TPL_GLOBAL_ISOLATED)
        {
            raw |= PLAN_GLOBAL_ISOLATED;
        }
        if (raw & (PLAN_HAS_INLINE_CELLS | PLAN_LAZY_ARGUMENTS)) == 0
            && ((raw & PLAN_NO_THIS) != 0 || (is_strict && !lexical_this))
        {
            raw |= PLAN_PLAIN_NO_RECV_FAST;
        }
    }
    if constructable {
        raw |= PLAN_CONSTRUCT_ADMITTED;
        if in_dispatch_base && !tpl.reads_new_target() && !lexical_this {
            raw |= PLAN_CONSTRUCT_IN_DISPATCH;
        }
    }
    raw
}

/// Populates `func.fast_exec_flags` and `func.fast_active_ptr` for an admitted
/// `PLAN_IN_DISPATCH` or `PLAN_CONSTRUCT_IN_DISPATCH` function. Called both from
/// `resolve_frame_call_plan` and when `try_fast_new_function` pre-seeds
/// `frame_call_plan`.
#[inline]
pub(super) fn seed_fast_exec_cache(func: &Function, plan: u16, tpl: &FrameTemplate) {
    if (plan & (PLAN_IN_DISPATCH | PLAN_CONSTRUCT_IN_DISPATCH)) == 0 {
        return;
    }
    let base_kind = plan & PLAN_UPVALUE_KIND_MASK;
    let kind_flag = if base_kind == PLAN_READONLY_UPVALUES {
        READONLY_UPVALUES | FAST_CAPTURED_CELLS
    } else if base_kind >= PLAN_DIRECT_MUTABLE_UPVALUES {
        DIRECT_MUTABLE_UPVALUES | FAST_CAPTURED_CELLS
    } else {
        0_u32
    };
    let mut exec_flags = tpl.base_exec_flags
        | kind_flag
        | if func.lexical_this { LEXICAL_THIS } else { 0 }
        | if (plan & PLAN_HAS_INLINE_CELLS) != 0 {
            HAS_INLINE_CELLS
        } else {
            0
        }
        | if (plan & PLAN_LAZY_ARGUMENTS) != 0 {
            LAZY_ARGUMENTS
        } else {
            0
        };
    if tpl.static_active_safe() {
        exec_flags |= EXEC_STATIC_ACTIVE;
        let act_ref = if base_kind >= PLAN_DIRECT_MUTABLE_UPVALUES
            && func.has_initialized_mutable_upvalues()
        {
            &tpl.clean_active_init_mutable
        } else {
            &tpl.clean_active
        };
        func.fast_active_ptr
            .set(std::ptr::from_ref(act_ref).cast_mut());
    }
    func.fast_exec_flags.set(exec_flags);
}

#[cold]
#[inline(never)]
pub(super) fn resolve_frame_call_plan(func: &Function) -> u16 {
    let plan = 'classify: {
        let Some(bytecode) = &func.bytecode else {
            break 'classify PLAN_INELIGIBLE;
        };
        let Some(tpl) = bytecode.frame_template() else {
            break 'classify PLAN_INELIGIBLE;
        };
        let Some(plan) = classify_frame_call_plan(func, bytecode, tpl) else {
            break 'classify PLAN_INELIGIBLE;
        };
        seed_fast_exec_cache(func, plan, tpl);
        plan
    };
    func.frame_call_plan.set(plan);
    plan
}

#[inline(always)]
pub(super) fn frame_call_plan_if_admitted(func: &Function) -> Option<u16> {
    let plan = match func.frame_call_plan.get() {
        PLAN_UNKNOWN => resolve_frame_call_plan(func),
        cached => cached,
    };
    if (plan & PLAN_CALL_ADMITTED) != 0 && lexical_scope_admits_entry(func) {
        Some(plan)
    } else {
        None
    }
}

/// Returns the `FrameCallPlan` for constructing a base class or ordinary
/// function through `FrameTemplate`.
#[inline(always)]
pub(super) fn frame_construct_plan_if_admitted(func: &Function) -> Option<u16> {
    let plan = match func.frame_call_plan.get() {
        PLAN_UNKNOWN => resolve_frame_call_plan(func),
        cached => cached,
    };
    if (plan & PLAN_CONSTRUCT_ADMITTED) != 0 && lexical_scope_admits_entry(func) {
        Some(plan)
    } else {
        None
    }
}

pub(super) enum BorrowedCalleeAction {
    NotFast,
    Native(Function),
    JsLeaf { func: Function, plan: u16 },
}

#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
pub(super) fn classify_borrowed_callee(callee: &Value) -> BorrowedCalleeAction {
    let Some(func) = callee.as_function() else {
        return BorrowedCalleeAction::NotFast;
    };
    if func.native_entry.is_some() {
        if func.bound.is_none() && !func.is_class_constructor && func.native.is_some() {
            return BorrowedCalleeAction::Native(func.clone());
        }
        return BorrowedCalleeAction::NotFast;
    }
    let Some(plan) = frame_call_plan_if_admitted(func) else {
        return BorrowedCalleeAction::NotFast;
    };
    BorrowedCalleeAction::JsLeaf {
        func: func.clone(),
        plan,
    }
}

impl Vm<'_, '_> {
    #[cfg_attr(debug_assertions, inline(never))]
    #[cfg_attr(not(debug_assertions), inline(always))]
    fn classify_borrowed_received_upvalue(&self, callee_slot: u16) -> BorrowedCalleeAction {
        let idx = self.current_bytecode().fast_received_index[callee_slot as usize];
        if idx != u8::MAX
            && let Some(owner) = self.direct_readonly_upvalue_owner()
            && let Some(cell) = owner.upvalues.get(idx as usize)
            && let crate::binding::BindingState::Initialized(callee) = &*cell.borrow_state()
        {
            return classify_borrowed_callee(callee);
        }
        BorrowedCalleeAction::NotFast
    }

    #[cold]
    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    fn try_fast_native_local_slot_cold(
        &mut self,
        effective_dst: u16,
        callee_reg: usize,
        arg0_slot: u16,
        arg1_slot: u16,
        argc: usize,
        temp_flags: u8,
    ) -> Result<Option<Option<FrameExit>>, RuntimeError> {
        let Some(func) = (self.runtime.active_storage.registers[callee_reg]).as_function() else {
            return Ok(None);
        };
        if func.bound.is_some() || func.is_class_constructor || func.native.is_none() {
            return Ok(None);
        }
        let func = func.clone();
        if self.try_fast_native_borrowed_args(effective_dst, &func, arg0_slot, arg1_slot, argc) {
            let caller_base = self.top_base();
            clear_temp_call_slots(
                &mut self.runtime.active_storage.registers,
                caller_base,
                arg0_slot,
                arg1_slot,
                argc,
                temp_flags,
                effective_dst,
            );
            Ok(Some(None))
        } else {
            Ok(None)
        }
    }

    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    pub(super) fn try_fast_call_local(
        &mut self,
        dst: u16,
        callee_slot: u16,
        arg0_slot: u16,
        arg1_slot: u16,
        argc: usize,
        temp_flags: u8,
        discard: bool,
    ) -> Result<Option<Option<FrameExit>>, RuntimeError> {
        let all_fast_read = (self.active.fast_local_flags & ALL_LOCALS_FAST_READ) != 0;
        if !all_fast_read && !fast_read_args(&self.active, arg0_slot, arg1_slot, argc, temp_flags) {
            return Ok(None);
        }

        let effective_dst = if discard { NO_REG } else { dst };
        let (func, plan) = if all_fast_read || fast_read_slot_any(&self.active, callee_slot) {
            let reg_idx = self.top_base() + callee_slot as usize;
            let Some(func) = (self.runtime.active_storage.registers[reg_idx]).as_function() else {
                return Ok(None);
            };
            if func.native_entry.is_some() {
                return self.try_fast_native_local_slot_cold(
                    effective_dst,
                    reg_idx,
                    arg0_slot,
                    arg1_slot,
                    argc,
                    temp_flags,
                );
            }
            let Some(plan) = frame_call_plan_if_admitted(func) else {
                return Ok(None);
            };
            (func.clone(), plan)
        } else if !self.direct_eval_with_stack()
            && (callee_slot as usize) < crate::bytecode::frame_bank::FAST_RECEIVED_INDEX_BITS
            && (self.top_header().flags & (READONLY_UPVALUES | DIRECT_MUTABLE_UPVALUES)) != 0
        {
            match self.classify_borrowed_received_upvalue(callee_slot) {
                BorrowedCalleeAction::JsLeaf { func, plan } => (func, plan),
                BorrowedCalleeAction::Native(func) => {
                    return self.try_fast_native_borrowed_action_cold(
                        effective_dst,
                        func,
                        arg0_slot,
                        arg1_slot,
                        argc,
                        temp_flags,
                    );
                }
                BorrowedCalleeAction::NotFast => return Ok(None),
            }
        } else {
            return Ok(None);
        };

        self.push_borrowed_leaf_frame(
            effective_dst,
            func,
            plan,
            arg0_slot,
            arg1_slot,
            argc,
            temp_flags,
        )
    }

    #[inline]
    #[allow(clippy::too_many_arguments)]
    pub(super) fn handle_call_global(
        &mut self,
        dst: u16,
        str_idx: usize,
        arg0_slot: u16,
        arg1_slot: u16,
        argc: usize,
        temp_flags: u8,
        discard: bool,
    ) -> Result<Option<FrameExit>, RuntimeError> {
        let args_fast = (self.active.fast_local_flags & ALL_LOCALS_FAST_READ) != 0
            || fast_read_args(&self.active, arg0_slot, arg1_slot, argc, temp_flags);

        if args_fast {
            let action = {
                let bc = self.current_bytecode();
                let cache = &bc.reg_code.global_caches()[str_idx];
                if self.can_fast_read_global(cache) {
                    cache.load_borrowed_callee(self.realm())
                } else {
                    None
                }
            };
            if let Some(action) = action {
                let effective_dst = if discard { NO_REG } else { dst };
                if let Some(exit) = self.execute_borrowed_callee_action(
                    effective_dst,
                    action,
                    arg0_slot,
                    arg1_slot,
                    argc,
                    temp_flags,
                )? {
                    return Ok(exit);
                }
            }
        }

        let owner = self.clone_current_bytecode();
        let reg_code = &owner.reg_code;
        self.op_call_global(
            dst,
            &reg_code.strings[str_idx],
            &reg_code.global_caches()[str_idx],
            arg0_slot,
            arg1_slot,
            argc,
            temp_flags,
            discard,
        )
    }

    #[cold]
    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    fn try_fast_native_borrowed_action_cold(
        &mut self,
        effective_dst: u16,
        func: Function,
        arg0_slot: u16,
        arg1_slot: u16,
        argc: usize,
        temp_flags: u8,
    ) -> Result<Option<Option<FrameExit>>, RuntimeError> {
        if self.try_fast_native_borrowed_args(effective_dst, &func, arg0_slot, arg1_slot, argc) {
            let caller_base = self.top_base();
            clear_temp_call_slots(
                &mut self.runtime.active_storage.registers,
                caller_base,
                arg0_slot,
                arg1_slot,
                argc,
                temp_flags,
                effective_dst,
            );
            Ok(Some(None))
        } else {
            Ok(None)
        }
    }

    #[cold]
    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    fn fail_borrowed_leaf_overflow(
        &mut self,
        func: Function,
        arg0_slot: u16,
        arg1_slot: u16,
        argc: usize,
        temp_flags: u8,
        err: RuntimeError,
    ) -> Result<Option<Option<FrameExit>>, RuntimeError> {
        let caller_base = self.top_base();
        clear_temp_call_slots(
            &mut self.runtime.active_storage.registers,
            caller_base,
            arg0_slot,
            arg1_slot,
            argc,
            temp_flags,
            NO_REG,
        );
        drop(func);
        self.raise_in_current_frame(err)?;
        Ok(Some(None))
    }

    #[cold]
    #[inline(never)]
    fn fail_borrowed_leaf_push_err(
        &mut self,
        arg0_slot: u16,
        arg1_slot: u16,
        argc: usize,
        temp_flags: u8,
        err: RuntimeError,
    ) -> Result<Option<Option<FrameExit>>, RuntimeError> {
        self.load_active_from_top();
        let caller_base = self.top_base();
        clear_temp_call_slots(
            &mut self.runtime.active_storage.registers,
            caller_base,
            arg0_slot,
            arg1_slot,
            argc,
            temp_flags,
            NO_REG,
        );
        self.runtime.stack_policy.pop_js_frame();
        self.raise_in_current_frame(err)?;
        Ok(Some(None))
    }

    #[inline(always)]
    #[allow(clippy::too_many_arguments)]
    fn execute_borrowed_callee_action(
        &mut self,
        effective_dst: u16,
        action: BorrowedCalleeAction,
        arg0_slot: u16,
        arg1_slot: u16,
        argc: usize,
        temp_flags: u8,
    ) -> Result<Option<Option<FrameExit>>, RuntimeError> {
        match action {
            BorrowedCalleeAction::NotFast => Ok(None),
            BorrowedCalleeAction::Native(func) => self.try_fast_native_borrowed_action_cold(
                effective_dst,
                func,
                arg0_slot,
                arg1_slot,
                argc,
                temp_flags,
            ),
            BorrowedCalleeAction::JsLeaf { func, plan } => self.push_borrowed_leaf_frame(
                effective_dst,
                func,
                plan,
                arg0_slot,
                arg1_slot,
                argc,
                temp_flags,
            ),
        }
    }

    /// Populates inline cells (`PLAN_HAS_INLINE_CELLS`) for the newly pushed
    /// top frame after parameters have been staged. Returns `false` if
    /// `cell_base` exceeded the 20-bit `prefix[3]` limit and the caller must
    /// demote the frame to `ColdFrame`.
    #[inline(never)]
    pub(super) fn populate_top_inline_cells(&mut self) -> bool {
        let top = self.runtime.active_storage.frames.len() - 1;
        let callee_base = self.runtime.active_storage.frames[top].base as usize;
        let bc = {
            let func = self.runtime.active_storage.registers[callee_base - PREFIX]
                .as_function()
                .expect("checked callee function");
            std::rc::Rc::clone(func.bytecode.as_ref().expect("checked bytecode"))
        };
        let tpl = bc.frame_template().expect("checked frame template");
        populate_inline_cells_for_frame(
            &mut self.runtime.active_storage,
            top,
            callee_base,
            tpl,
            &bc,
        )
    }

    #[allow(clippy::too_many_arguments)]
    #[cfg_attr(debug_assertions, inline(never))]
    #[cfg_attr(not(debug_assertions), inline(always))]
    fn push_borrowed_leaf_frame(
        &mut self,
        effective_dst: u16,
        func: Function,
        plan: u16,
        arg0_slot: u16,
        arg1_slot: u16,
        argc: usize,
        temp_flags: u8,
    ) -> Result<Option<Option<FrameExit>>, RuntimeError> {
        let lazy_args = (plan & PLAN_LAZY_ARGUMENTS) != 0;
        let has_inline_cells = (plan & PLAN_HAS_INLINE_CELLS) != 0;
        if let Err(overflow_error) = self
            .runtime
            .stack_policy
            .try_push_js_frame(func.creation_realm())
        {
            return self.fail_borrowed_leaf_overflow(
                func,
                arg0_slot,
                arg1_slot,
                argc,
                temp_flags,
                overflow_error,
            );
        }
        crate::diagnostics::count!(ordinary_call_attempts);
        crate::diagnostics::count!(direct_leaf_frames);
        let caller_base = self.top_base();
        self.flush_active_to_top();
        let forcing = self.runtime.binding_debug.forcing();
        let (num_regs, need_this, lexical_this, copy_count, dst0, dst1, clean_meta) = {
            let bc = func.bytecode.as_deref().expect("checked bytecode");
            let tpl = bc.frame_template().expect("checked frame template");
            let copy_count = argc.min(tpl.param_slots.len());
            let (d0, d1) = if tpl.contiguous_param_base != NO_REG {
                let base = usize::from(tpl.contiguous_param_base);
                (base, base + 1)
            } else {
                non_contiguous_two_param_slots(&tpl.param_slots, copy_count)
            };
            let clean_meta = self.install_clean_direct_leaf_active(&func, tpl, plan, forcing);
            (
                usize::from(tpl.num_registers),
                tpl.uses_this() && !func.lexical_this,
                func.lexical_this,
                copy_count,
                d0,
                d1,
                clean_meta,
            )
        };
        let width = if lazy_args { num_regs + argc } else { num_regs };
        if width > usize::from(u16::MAX) {
            self.load_active_from_top();
            self.runtime.stack_policy.pop_js_frame();
            return Ok(None);
        }

        let recv = if need_this {
            receiver_for_used_this(&func, None, self.runtime)
        } else {
            Value::undefined()
        };

        let (initial_flags, initial_written, is_clean) = match clean_meta {
            Some((flags, written)) => (flags, written, true),
            None => (if lazy_args { LAZY_ARGUMENTS } else { 0 }, 0, false),
        };
        let callee_base = match self.runtime.active_storage.push_clean_direct_leaf(
            Value::function(func),
            recv,
            None,
            width,
            argc,
            effective_dst,
            initial_flags,
            initial_written,
            lexical_this,
        ) {
            Ok(base) => base,
            Err(err) => {
                return self
                    .fail_borrowed_leaf_push_err(arg0_slot, arg1_slot, argc, temp_flags, err);
            }
        };

        let srcs = [arg0_slot, arg1_slot];
        let temps = [
            (temp_flags & FLAG_CALL_ARG0_TEMP) != 0,
            (temp_flags & FLAG_CALL_ARG1_TEMP) != 0,
        ];
        if lazy_args && argc > 0 {
            let (callers, callee_tail) = self
                .runtime
                .active_storage
                .registers
                .split_at_mut(callee_base);
            for (i, &src) in srcs.iter().take(argc).enumerate() {
                let val = clone_local_value(&callers[caller_base + src as usize]);
                store_into_undefined_slot(&mut callee_tail[num_regs + i], val);
            }
        }
        if copy_count > 0 || temp_flags != 0 {
            let (callers, callee_tail) = self
                .runtime
                .active_storage
                .registers
                .split_at_mut(callee_base);
            let dsts = [dst0, dst1];
            for i in 0..argc {
                let src_slot = &mut callers[caller_base + srcs[i] as usize];
                if i < copy_count {
                    let val = if temps[i] {
                        std::mem::replace(src_slot, Value::undefined())
                    } else {
                        clone_local_value(src_slot)
                    };
                    store_into_undefined_slot(&mut callee_tail[dsts[i]], val);
                } else if temps[i] {
                    clear_slot(src_slot);
                }
            }
        }
        let inline_ok = !has_inline_cells || self.populate_top_inline_cells();

        self.finish_direct_leaf_push(is_clean && inline_ok, plan);
        crate::diagnostics::count!(same_vm_frame_entries);
        Ok(Some(Some(FrameExit::PushedFrame)))
    }

    pub(super) fn try_fast_direct_construct(
        &mut self,
        dst: u16,
        base: u16,
        argc: usize,
        discard: bool,
    ) -> Result<Option<Option<FrameExit>>, RuntimeError> {
        let (has_fields, plan) = {
            let Some(func) = self.peek_reg(base).as_function() else {
                return Ok(None);
            };
            let Some(plan) = frame_construct_plan_if_admitted(func) else {
                return Ok(None);
            };
            let Some(bytecode) = &func.bytecode else {
                return Ok(None);
            };
            let Some(tpl) = bytecode.frame_template() else {
                return Ok(None);
            };
            if tpl.reads_new_target() {
                return Ok(None);
            }
            let lazy_args = (plan & PLAN_LAZY_ARGUMENTS) != 0;
            if lazy_args && usize::from(tpl.num_registers) + argc > usize::from(u16::MAX) {
                return Ok(None);
            }
            (
                func.is_class_constructor && func.has_instance_elements(),
                plan,
            )
        };

        let Some(instance) = ({
            let Some(func) = self.peek_reg(base).as_function() else {
                unreachable!()
            };
            func.direct_instance_receiver(func.creation_realm().atoms())
        }) else {
            return Ok(None);
        };

        let Some(func) = self.take_reg(base).into_function() else {
            unreachable!("verified direct construct function");
        };

        if has_fields {
            let elements = func.instance_elements();
            let init_res = self.with_context(|env| {
                crate::function::initialize_direct_instance_fields(&elements, &instance, env)
            });
            if let Err(err) = init_res {
                let caller_base = self.top_base();
                clear_caller_arg_tail(
                    &mut self.runtime.active_storage.registers,
                    caller_base + (base + 1) as usize,
                    argc,
                );
                drop(func);
                self.raise_in_current_frame(err)?;
                return Ok(Some(None));
            }
        }

        if let Err(overflow_error) = self
            .runtime
            .stack_policy
            .try_push_js_frame(func.creation_realm())
        {
            let caller_base = self.top_base();
            clear_caller_arg_tail(
                &mut self.runtime.active_storage.registers,
                caller_base + (base + 1) as usize,
                argc,
            );
            drop(func);
            self.raise_in_current_frame(overflow_error)?;
            return Ok(Some(None));
        }

        crate::diagnostics::count!(ordinary_call_attempts);
        crate::diagnostics::count!(direct_leaf_frames);

        let lazy_args = (plan & PLAN_LAZY_ARGUMENTS) != 0;
        let has_inline_cells = (plan & PLAN_HAS_INLINE_CELLS) != 0;
        let caller_base = self.top_base();
        let effective_dst = if discard { NO_REG } else { dst };
        self.flush_active_to_top();
        let forcing = self.runtime.binding_debug.forcing();
        let (num_regs, lexical_this, param_count, contiguous_param_base, clean_meta) = {
            let bc = func.bytecode.as_deref().expect("checked bytecode");
            let tpl = bc.frame_template().expect("checked frame template");
            let clean_meta = self.install_clean_direct_leaf_active(&func, tpl, plan, forcing);
            (
                usize::from(tpl.num_registers),
                func.lexical_this,
                tpl.param_slots.len(),
                tpl.contiguous_param_base,
                clean_meta,
            )
        };
        let width = if lazy_args { num_regs + argc } else { num_regs };

        let (initial_flags, initial_written, is_clean) = match clean_meta {
            Some((flags, written)) => (CONSTRUCT | flags, written, true),
            None => (
                CONSTRUCT | if lazy_args { LAZY_ARGUMENTS } else { 0 },
                0,
                false,
            ),
        };
        // Store `Value::Object(instance)` directly in `prefix[1]` with `CONSTRUCT`:
        // it serves as both `this` and the fallback return instance (zero ObjectRef clone).
        let callee_base = match self.runtime.active_storage.push_clean_direct_leaf(
            Value::function(func),
            Value::object(instance),
            None,
            width,
            argc,
            effective_dst,
            initial_flags,
            initial_written,
            lexical_this,
        ) {
            Ok(b) => b,
            Err(err) => {
                self.load_active_from_top();
                self.runtime.stack_policy.pop_js_frame();
                clear_caller_arg_tail(
                    &mut self.runtime.active_storage.registers,
                    caller_base + (base + 1) as usize,
                    argc,
                );
                self.raise_in_current_frame(err)?;
                return Ok(Some(None));
            }
        };

        let copy_count = argc.min(param_count);
        let arg_start = caller_base + (base + 1) as usize;
        if lazy_args && argc > 0 {
            let (callers, callee_tail) = self
                .runtime
                .active_storage
                .registers
                .split_at_mut(callee_base);
            for i in 0..argc {
                let val = clone_local_value(&callers[arg_start + i]);
                store_into_undefined_slot(&mut callee_tail[num_regs + i], val);
            }
        }
        if copy_count > 0 {
            if contiguous_param_base != NO_REG {
                let param_base = usize::from(contiguous_param_base);
                let (callers, callee_tail) = self
                    .runtime
                    .active_storage
                    .registers
                    .split_at_mut(callee_base);
                for (i, dst_slot) in callee_tail[param_base..param_base + copy_count]
                    .iter_mut()
                    .enumerate()
                {
                    let val = std::mem::replace(&mut callers[arg_start + i], Value::undefined());
                    store_into_undefined_slot(dst_slot, val);
                }
            } else {
                stage_non_contiguous_direct_leaf_args(
                    &mut self.runtime.active_storage.registers,
                    arg_start,
                    callee_base,
                    copy_count,
                );
            }
        }
        if argc > copy_count {
            clear_caller_arg_tail(
                &mut self.runtime.active_storage.registers,
                arg_start + copy_count,
                argc - copy_count,
            );
        }
        let inline_ok = !has_inline_cells || self.populate_top_inline_cells();

        self.finish_direct_leaf_push(is_clean && inline_ok, plan);
        crate::diagnostics::count!(same_vm_frame_entries);
        Ok(Some(Some(FrameExit::PushedFrame)))
    }
}

#[cfg(test)]
thread_local! {
    static GUARDED_MATH_UNARY_HITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static GUARDED_MATH_BINARY_HITS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
pub(super) fn reset_guarded_math_unary_hits() {
    GUARDED_MATH_UNARY_HITS.with(|hits| hits.set(0));
}

#[cfg(test)]
pub(super) fn guarded_math_unary_hits() -> usize {
    GUARDED_MATH_UNARY_HITS.with(std::cell::Cell::get)
}

#[cfg(test)]
pub(super) fn reset_guarded_math_binary_hits() {
    GUARDED_MATH_BINARY_HITS.with(|hits| hits.set(0));
}

#[cfg(test)]
pub(super) fn guarded_math_binary_hits() -> usize {
    GUARDED_MATH_BINARY_HITS.with(std::cell::Cell::get)
}

#[inline]
pub(super) fn try_guarded_math_unary_in_regs(
    regs: &mut [Value],
    dst: u16,
    base: u16,
    discard: bool,
) -> bool {
    let b = usize::from(base);
    let Some([recv_slot, callee_slot, arg_slot]) = regs.get_mut(b..b + 3) else {
        return false;
    };
    if recv_slot.is_undefined() {
        let Some(code) = callee_slot.as_number() else {
            return false;
        };
        let Some(native) = super::reg_code::guarded_math_unary_from_code(code as u8) else {
            return false;
        };
        let Some(argument) = arg_slot.as_number() else {
            return false;
        };
        let Some(result) = super::vm_call::math_unary(native, argument) else {
            return false;
        };
        let old_arg = std::mem::replace(arg_slot, Value::undefined());
        debug_assert!(!old_arg.is_heap_value());
        std::mem::forget(old_arg);
        let old_callee = std::mem::replace(callee_slot, Value::undefined());
        debug_assert!(!old_callee.is_heap_value());
        std::mem::forget(old_callee);
        if !discard {
            if dst == base {
                let old_recv = std::mem::replace(recv_slot, Value::number(result));
                debug_assert!(!old_recv.is_heap_value());
                std::mem::forget(old_recv);
            } else {
                let dst_slot = &mut regs[usize::from(dst)];
                if !dst_slot.overwrite_if_number(result) {
                    store_number_slot(dst_slot, result);
                }
            }
        }
        #[cfg(test)]
        GUARDED_MATH_UNARY_HITS.with(|hits| hits.set(hits.get() + 1));
        return true;
    }
    if let Some(function) = callee_slot.as_function()
        && let Some(native) = function.native_kind()
        && let Some(argument) = arg_slot.as_number()
        && let Some(result) = super::vm_call::math_unary(native, argument)
    {
        let old_arg = std::mem::replace(arg_slot, Value::undefined());
        debug_assert!(!old_arg.is_heap_value());
        std::mem::forget(old_arg);
        clear_slot(callee_slot);
        if discard {
            clear_slot(recv_slot);
        } else if dst == base {
            store_number_slot(recv_slot, result);
        } else {
            clear_slot(recv_slot);
            let dst_slot = &mut regs[usize::from(dst)];
            if !dst_slot.overwrite_if_number(result) {
                store_number_slot(dst_slot, result);
            }
        }
        #[cfg(test)]
        GUARDED_MATH_UNARY_HITS.with(|hits| hits.set(hits.get() + 1));
        return true;
    }
    false
}

#[inline(always)]
fn eval_guarded_math_binary(op: GuardedMathBinaryOp, a: f64, b: f64) -> f64 {
    match op {
        GuardedMathBinaryOp::Pow => crate::operations::number_exponentiate(a, b),
        GuardedMathBinaryOp::Imul => f64::from(
            super::vm::unchecked::to_int32_fast(a)
                .wrapping_mul(super::vm::unchecked::to_int32_fast(b)),
        ),
        GuardedMathBinaryOp::Atan2 => a.atan2(b),
        GuardedMathBinaryOp::Min => {
            if a.is_nan() || b.is_nan() {
                f64::NAN
            } else if a < b || (a == b && a.is_sign_negative()) {
                a
            } else {
                b
            }
        }
        GuardedMathBinaryOp::Max => {
            if a.is_nan() || b.is_nan() {
                f64::NAN
            } else if a > b || (a == b && a.is_sign_positive()) {
                a
            } else {
                b
            }
        }
    }
}

/// Out-of-line fast path for 2-arg `RegOp::CallResolvedGuardedMathUnary`
/// (`imm == 2`), invoked via `vm_call::try_guarded_math_in_regs`.
#[inline(never)]
pub(super) fn try_guarded_math_binary_in_regs(regs: &mut [Value], inst: &RegInst) -> bool {
    let base = usize::from(inst.b);
    let Some([recv_slot, callee_slot, arg0_slot, arg1_slot]) = regs.get_mut(base..base + 4) else {
        return false;
    };
    if recv_slot.is_undefined() {
        let Some(code) = callee_slot.as_number() else {
            return false;
        };
        let Some(op) = GuardedMathBinaryOp::from_code(code as u8) else {
            return false;
        };
        let Some(a) = arg0_slot.as_number() else {
            return false;
        };
        let Some(b) = arg1_slot.as_number() else {
            return false;
        };
        let result = eval_guarded_math_binary(op, a, b);
        let old_b = std::mem::replace(arg1_slot, Value::undefined());
        debug_assert!(!old_b.is_heap_value());
        std::mem::forget(old_b);
        let old_a = std::mem::replace(arg0_slot, Value::undefined());
        debug_assert!(!old_a.is_heap_value());
        std::mem::forget(old_a);
        let old_callee = std::mem::replace(callee_slot, Value::undefined());
        debug_assert!(!old_callee.is_heap_value());
        std::mem::forget(old_callee);
        if (inst.flags & 0x40) == 0 {
            if inst.a == inst.b {
                let old_recv = std::mem::replace(recv_slot, Value::number(result));
                debug_assert!(!old_recv.is_heap_value());
                std::mem::forget(old_recv);
            } else {
                let dst_slot = &mut regs[usize::from(inst.a)];
                if !dst_slot.overwrite_if_number(result) {
                    store_number_slot(dst_slot, result);
                }
            }
        }
        #[cfg(test)]
        GUARDED_MATH_BINARY_HITS.with(|hits| hits.set(hits.get() + 1));
        return true;
    }
    let Some(op) = GuardedMathBinaryOp::from_code(inst.flags & FLAG_MATH_BIN_OP_MASK) else {
        return false;
    };
    let Some(function) = callee_slot.as_function() else {
        return false;
    };
    if function.bound.is_some() || function.native_kind() != Some(op.native_function()) {
        return false;
    }
    let Some(a) = arg0_slot.as_number() else {
        return false;
    };
    let Some(b) = arg1_slot.as_number() else {
        return false;
    };
    let result = eval_guarded_math_binary(op, a, b);
    let old_b = std::mem::replace(arg1_slot, Value::undefined());
    debug_assert!(!old_b.is_heap_value());
    std::mem::forget(old_b);
    let old_a = std::mem::replace(arg0_slot, Value::undefined());
    debug_assert!(!old_a.is_heap_value());
    std::mem::forget(old_a);
    clear_slot(callee_slot);
    if (inst.flags & 0x40) != 0 {
        clear_slot(recv_slot);
    } else if inst.a == inst.b {
        store_number_slot(recv_slot, result);
    } else {
        clear_slot(recv_slot);
        let dst_slot = &mut regs[usize::from(inst.a)];
        if !dst_slot.overwrite_if_number(result) {
            store_number_slot(dst_slot, result);
        }
    }
    #[cfg(test)]
    GUARDED_MATH_BINARY_HITS.with(|hits| hits.set(hits.get() + 1));
    true
}

impl Vm<'_, '_> {
    /// Slow coercion fallback when `GetMethodNamed(FLAG_GET_METHOD_GUARDED_MATH_*)`
    /// wrote a zero-refcount sentinel (`recv == undefined`, `callee == code`),
    /// preserving exact ECMA-262 left-to-right `ToNumber` order and exceptions.
    #[cold]
    #[inline(never)]
    pub(super) fn eval_guarded_math_sentinel(
        &mut self,
        inst: RegInst,
    ) -> Result<Option<FrameExit>, RuntimeError> {
        let base = inst.b;
        let discard = (inst.flags & 0x40) != 0;
        let tag = self.take_reg(base + 1);
        let code = tag.as_number().expect("guarded math sentinel tag") as u8;
        if inst.imm == 1 {
            let arg = self.take_reg(base + 2);
            let native = super::reg_code::guarded_math_unary_from_code(code)
                .expect("valid guarded math unary sentinel");
            let num_res = self.with_context(|env| crate::conversion::to_number_with_env(arg, env));
            let Some(num) = self.handle_runtime_result(num_res)? else {
                return Ok(None);
            };
            let result = super::vm_call::math_unary(native, num)
                .expect("guarded math unary sentinel must map to unary op");
            if !discard {
                self.write_reg(inst.a, Value::number(result));
            }
            return Ok(None);
        }
        let arg0 = self.take_reg(base + 2);
        let arg1 = self.take_reg(base + 3);
        let op = GuardedMathBinaryOp::from_code(code).expect("valid guarded math binary sentinel");
        let a_res = self.with_context(|env| crate::conversion::to_number_with_env(arg0, env));
        let Some(a) = self.handle_runtime_result(a_res)? else {
            return Ok(None);
        };
        let b_res = self.with_context(|env| crate::conversion::to_number_with_env(arg1, env));
        let Some(b) = self.handle_runtime_result(b_res)? else {
            return Ok(None);
        };
        let result = eval_guarded_math_binary(op, a, b);
        if !discard {
            self.write_reg(inst.a, Value::number(result));
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use crate::{Value, eval};

    #[test]
    fn direct_leaf_contiguous_param_base_and_non_contiguous_fallback_preserve_call_semantics() {
        assert_eq!(
            eval(
                r#"
                function makeAdder(a, b) {
                    return function(x, y, z) {
                        return a + b * 10 + x * 100 + y * 1000 + (z === undefined ? 0 : z * 10000);
                    };
                }
                const f = makeAdder(1, 2);
                let out = [];
                out.push(f(3, 4));
                out.push(f(3, 4, 5, 6, 7));

                function callLocalTwo(fn, p, q) {
                    return fn(p, q) + fn(q, p);
                }
                out.push(callLocalTwo(f, 2, 3));

                function manyLocalsCaller(fn) {
                    let v0=0,v1=1,v2=2,v3=3,v4=4,v5=5,v6=6,v7=7,v8=8,v9=9,
                        v10=10,v11=11,v12=12,v13=13,v14=14,v15=15,v16=16,v17=17,v18=18,v19=19,
                        v20=20,v21=21,v22=22,v23=23,v24=24,v25=25,v26=26,v27=27,v28=28,v29=29,
                        v30=30,v31=31,v32=32,v33=33,v34=34,v35=35,v36=36,v37=37,v38=38,v39=39,
                        v40=40,v41=41,v42=42,v43=43,v44=44,v45=45,v46=46,v47=47,v48=48,v49=49,
                        v50=50,v51=51,v52=52,v53=53,v54=54,v55=55,v56=56,v57=57,v58=58,v59=59,
                        v60=60,v61=61,v62=62,v63=63,v64=64,v65=65,v66=66,v67=67,v68=68,v69=69;
                    let captured = 1;
                    let inner = () => captured;
                    return fn(v65, v68) + v0 + v64 + v69 + inner();
                }
                out.push(manyLocalsCaller((a, b) => a * 100 + b));

                function dupParams(a, b, a) {
                    return a * 10 + b;
                }
                out.push(dupParams(1, 2, 3));
                out.push(dupParams(1, 2));

                function makeCtor(tag) {
                    return function Box(x, y) {
                        this.v = tag + x * 10 + y * 100;
                    };
                }
                const Box = makeCtor(7);
                out.push(new Box(2, 3).v);

                function restDef(a, b = 5, ...rest) { return a + b + rest.length; }
                out.push(restDef(1, undefined, 9, 8));
                function usesArgs(x) { return x + arguments.length; }
                out.push(usesArgs(10, 20, 30));
                function sloppyThis(x) { return (this === globalThis ? 1 : 0) + x; }
                out.push(sloppyThis(4));
                function withEval(x, y) { eval("x = x + 10"); return x + y; }
                out.push(withEval(2, 3));
                function withBlock(x, y) { with ({ x: 100 }) { return x + y; } }
                out.push(withBlock(2, 3));

                out.join(",");
                "#
            ),
            Ok(Value::string(
                "4321,54321,5542,6702,32,NaN,327,8,13,5,15,103".into()
            ))
        );
    }

    #[test]
    fn direct_leaf_template_fast_call_metadata_and_flags() {
        use super::{
            PLAN_CLEAN_SIMPLE, PLAN_IN_DISPATCH, PLAN_NEEDS_REF_HOOKS, PLAN_NO_THIS,
            PLAN_SLOPPY_DIRECT, PLAN_UPVALUE_KIND_MASK, frame_call_plan_if_admitted,
        };
        let mut root = crate::context::HostRoot::script();
        let eval_fn = |root: &mut crate::context::HostRoot, src: &str| {
            let program = qjs_parser::parse_script(src).expect("parse");
            let code = crate::compile_script(&program).expect("compile");
            let val = crate::bytecode::eval_bytecode_in_realm(
                &code,
                root.activation.realm(),
                &mut root.runtime,
                None,
            )
            .expect("eval");
            val.into_function().expect("function")
        };

        let plain = eval_fn(&mut root, "(function add(a, b) { return a + b; })");
        let plain_plan = frame_call_plan_if_admitted(&plain).expect("plain admitted");
        assert_eq!(
            plain_plan & (PLAN_IN_DISPATCH | PLAN_NO_THIS | PLAN_CLEAN_SIMPLE),
            PLAN_IN_DISPATCH | PLAN_NO_THIS | PLAN_CLEAN_SIMPLE
        );
        let plain_tpl = plain.bytecode.as_deref().unwrap().frame_template().unwrap();
        assert!(plain_tpl.static_active_safe());
        assert_eq!(plain_tpl.param_count, 2);
        assert!(plain_tpl.written_range_count <= 2);
        assert_eq!(
            plain_tpl.clean_active.local_init_mask,
            plain_tpl.local_init_mask
        );

        let method = eval_fn(&mut root, "(function m(x) { return this.v + x; })");
        let method_plan = frame_call_plan_if_admitted(&method).expect("method admitted");
        assert_eq!(method_plan & PLAN_IN_DISPATCH, PLAN_IN_DISPATCH);
        assert_eq!(method_plan & PLAN_NO_THIS, 0);

        let with_let = eval_fn(&mut root, "(function f(x) { let y = x + 1; return y; })");
        let with_let_tpl = with_let
            .bytecode
            .as_deref()
            .unwrap()
            .frame_template()
            .unwrap();
        assert!(with_let_tpl.static_active_safe());
        let with_let_plan = frame_call_plan_if_admitted(&with_let).expect("let admitted");
        assert_eq!(with_let_plan & PLAN_IN_DISPATCH, PLAN_IN_DISPATCH);

        let with_tdz_let = eval_fn(
            &mut root,
            "(function f(x) { if (x < 0) return y; let y = x + 1; return y; })",
        );
        let with_tdz_let_tpl = with_tdz_let
            .bytecode
            .as_deref()
            .unwrap()
            .frame_template()
            .unwrap();
        assert!(!with_tdz_let_tpl.static_active_safe());

        let with_mut_upval = eval_fn(
            &mut root,
            "(function() { let c = 0; return function inc(d) { c += d; return c; }; })()",
        );
        let mut_upval_plan =
            frame_call_plan_if_admitted(&with_mut_upval).expect("mutable upval admitted");
        assert_eq!(mut_upval_plan & PLAN_IN_DISPATCH, PLAN_IN_DISPATCH);

        let with_realm_upval = eval_fn(
            &mut root,
            "function recTest(n) { return n <= 0 ? 0 : recTest(n - 1); } recTest",
        );
        let realm_upval_plan =
            frame_call_plan_if_admitted(&with_realm_upval).expect("realm upval admitted");
        assert_eq!(realm_upval_plan & PLAN_IN_DISPATCH, PLAN_IN_DISPATCH);

        let unbound_sloppy = eval_fn(
            &mut root,
            "(function() { let c = 0; return function f(x) { if (x < 0) { sloppyLeak = x; } c += x; return c; }; })()",
        );
        let unbound_sloppy_plan =
            frame_call_plan_if_admitted(&unbound_sloppy).expect("unbound sloppy admitted");
        assert_eq!(
            unbound_sloppy_plan & PLAN_UPVALUE_KIND_MASK,
            PLAN_SLOPPY_DIRECT
        );
        assert_ne!(unbound_sloppy_plan & PLAN_NEEDS_REF_HOOKS, 0);
        assert_eq!(
            unbound_sloppy_plan & (PLAN_CLEAN_SIMPLE | PLAN_IN_DISPATCH),
            0
        );

        let sloppy_direct = eval_fn(
            &mut root,
            "var boundSloppy = 0; (function() { let c = 0; return function f(x) { if (x < 0) { boundSloppy = x; } c += x; return c; }; })()",
        );
        let sloppy_plan =
            frame_call_plan_if_admitted(&sloppy_direct).expect("sloppy direct admitted");
        assert_eq!(sloppy_plan & PLAN_UPVALUE_KIND_MASK, PLAN_SLOPPY_DIRECT);
        assert_eq!(
            sloppy_plan & (PLAN_CLEAN_SIMPLE | PLAN_IN_DISPATCH),
            PLAN_CLEAN_SIMPLE | PLAN_IN_DISPATCH
        );

        let mut high_sloppy_vars = String::new();
        for i in 0..35 {
            high_sloppy_vars.push_str(&format!("var v{i} = {i}; "));
        }
        let high_sloppy = eval_fn(
            &mut root,
            &format!(
                "var highBoundSloppy = 0; (function() {{ let c = 0; return function hf(x) {{ {high_sloppy_vars} if (x < 0) {{ highBoundSloppy = x; }} c += x + v34; return c; }}; }})()"
            ),
        );
        let high_sloppy_plan =
            frame_call_plan_if_admitted(&high_sloppy).expect("high sloppy direct admitted");
        assert_eq!(
            high_sloppy_plan & PLAN_UPVALUE_KIND_MASK,
            PLAN_SLOPPY_DIRECT
        );
        assert_eq!(high_sloppy_plan & (PLAN_CLEAN_SIMPLE | PLAN_IN_DISPATCH), 0);
    }

    #[test]
    fn fast_call_chain_observable_state_and_self_overwrite_drop_parity() {
        let src = r#"
            function sloppyInner(v) {
                return (sloppyInner.caller === undefined ? "u" : "x") + ":" +
                       (sloppyInner.arguments === null ? "n" : "x") + ":" +
                       (new Error("e").stack === undefined ? "s" : "x") + ":" + v;
            }
            function sloppyOuter(v) {
                return sloppyInner(v + 1);
            }
            function selfOverwriteBorrowed() {
                var f = function(a) { return { ans: a + 10 }; };
                f = f(32);
                return f.ans;
            }
            function overwriteHeapDst(holder) {
                var helper = function(x) { return x + 1; };
                var tmp = holder;
                tmp = helper(41);
                return tmp;
            }
            sloppyOuter(5) + "|" + selfOverwriteBorrowed() + "|" + overwriteHeapDst({ tag: 1 });
        "#;
        let program = qjs_parser::parse_script(src).expect("parse");
        let code = crate::compile_script(&program).expect("compile");
        let mut root = crate::context::HostRoot::script();
        let out = crate::bytecode::eval_bytecode_in_realm(
            &code,
            root.activation.realm(),
            &mut root.runtime,
            None,
        )
        .expect("eval");
        assert_eq!(out, Value::string_from_utf8("u:n:s:6|42|42"));

        let depth_src = r#"
            function rec(n) {
                if (n <= 0) return 0;
                return 1 + rec(n - 1);
            }
            function check(n) {
                try {
                    return "ok:" + rec(n);
                } catch (e) {
                    return "err:" + e.name;
                }
            }
            check(75) + "|" + check(95);
        "#;
        let depth_prog = qjs_parser::parse_script(depth_src).expect("parse");
        let depth_code = crate::compile_script(&depth_prog).expect("compile");
        let mut bounded_root = crate::context::HostRoot::script();
        bounded_root.runtime.stack_policy = std::rc::Rc::new(
            crate::stack_policy::StackPolicy::new(crate::RuntimeOptions {
                max_js_frames: 90,
                ..crate::RuntimeOptions::default()
            }),
        );
        let depth_out = crate::bytecode::eval_bytecode_in_realm(
            &depth_code,
            bounded_root.activation.realm(),
            &mut bounded_root.runtime,
            None,
        )
        .expect("eval bounded");
        assert_eq!(depth_out, Value::string_from_utf8("ok:75|err:RangeError"));
    }

    #[test]
    fn fast_call_unknown_resolves_in_dispatch_and_static_seed_matches_resolver() {
        use super::{PLAN_UNKNOWN, compute_static_no_capture_call_plan, resolve_frame_call_plan};
        let mut root = crate::context::HostRoot::script();
        let cases = [
            "(function plain(a, b) { return a + b; })",
            "(function method(x) { return this.v + x; })",
            "((x) => x * 2)",
            "(() => this)",
            "(function ctor() { return () => new.target; })",
            "(function named(x) { return x > 0 ? named(x - 1) : 1; })",
            "(function usesArgs(x) { return x + arguments.length; })",
            "(function usesEval(x) { return eval('x + 1'); })",
            "(function usesWith(o) { with (o) { return x; } })",
            "(function usesSloppy(x) { undeclaredGlobalForSeedTest = x; return x; })",
            "(function makesClosure(x) { let y = x + 1; return () => x + y; })",
        ];
        for src in cases {
            let program = qjs_parser::parse_script(src).expect("parse");
            let code = crate::compile_script(&program).expect("compile");
            let val = crate::bytecode::eval_bytecode_in_realm(
                &code,
                root.activation.realm(),
                &mut root.runtime,
                None,
            )
            .expect("eval");
            let func = val.into_function().expect("function");
            let bc = func.bytecode.as_deref().expect("bytecode");
            let seeded = compute_static_no_capture_call_plan(
                bc,
                func.has_name_binding,
                func.constructable,
                func.is_strict,
                func.lexical_this,
                func.lexical_arguments,
                func.is_generator,
                func.is_async,
            );
            func.frame_call_plan.set(PLAN_UNKNOWN);
            let resolved = resolve_frame_call_plan(&func);
            if seeded != PLAN_UNKNOWN {
                assert_eq!(
                    seeded, resolved,
                    "static seed diverged from resolve_frame_call_plan for {src}"
                );
            }
        }

        let out = eval(
            r#"
            function run() {
                let acc = 0;
                for (let i = 0; i < 8; i++) {
                    const f1 = function(x) { return x + 1; };
                    const f3 = function(a, b, c) { return a + b + c; };
                    const obj = { v: i, m(x) { return this.v + x; } };
                    acc += f1(i) + f3(i, 1, 2) + obj.m(3);
                }
                return acc;
            }
            run();
            "#,
        );
        assert_eq!(out, Ok(Value::number(140.0)));
    }

    #[test]
    fn populate_inline_cells_20bit_overflow_demotes_to_cold_without_truncation() {
        use crate::bytecode::frame_bank::{
            CLEAN_SIMPLE, EXEC_STATIC_ACTIVE, HAS_INLINE_CELLS, INLINE_CELL_BASE_MASK, PREFIX,
            ROOT_FULL_ENV,
        };

        let mut root = crate::context::HostRoot::script();
        // Push a dummy root frame so `Vm::new` reuses `runtime.active_storage`
        // (at `boundary_depth == 1`) with `cell_top` past the 20-bit `prefix[3]`
        // limit, genuinely exercising Phase-2 overflow demotion on T1 `Call`,
        // T1 `New`, and T4 (`Array.prototype.map`).
        let overflow_top = (INLINE_CELL_BASE_MASK as usize) + 1;
        root.runtime
            .active_storage
            .push(
                Value::undefined(),
                Value::undefined(),
                None,
                1,
                0,
                crate::bytecode::reg_code::NO_REG,
                ROOT_FULL_ENV,
            )
            .expect("sentinel root frame");
        root.runtime
            .active_storage
            .cells
            .resize_with(overflow_top, || None);
        root.runtime.active_storage.cell_top = overflow_top;

        let src = r#"
            function makeAdder(a) {
                let b = a + 10;
                const get = () => a + b;
                b += 5;
                return get();
            }
            function Box(v) {
                let extra = v * 2;
                this.read = () => v + extra;
                extra += 1;
            }
            const t1 = makeAdder(3);
            const t1New = new Box(4).read();
            const t4 = [1, 2].map(function(n) {
                let acc = n * 10;
                const fn = () => acc + n;
                acc += 1;
                return fn();
            });
            t1 + "|" + t1New + "|" + t4.join(",");
        "#;
        let program = qjs_parser::parse_script(src).expect("parse");
        let code = crate::compile_script(&program).expect("compile");
        let out = crate::bytecode::eval_bytecode_in_realm(
            &code,
            root.activation.realm(),
            &mut root.runtime,
            None,
        );
        assert_eq!(out, Ok(Value::string_from_utf8("21|13|12,23")));
        // Overflow demotion must never advance `cell_top` or truncate `prefix[3]`.
        assert_eq!(root.runtime.active_storage.cell_top, overflow_top);
        assert_eq!(root.runtime.active_storage.frames.len(), 1);

        // Also exercise `populate_inline_cells_for_frame` directly at overflow.
        let fn_prog =
            qjs_parser::parse_script("(function f(x) { let y = 1; return () => x + y; })")
                .expect("parse");
        let fn_code = crate::compile_script(&fn_prog).expect("compile");
        let func = crate::bytecode::eval_bytecode_in_realm(
            &fn_code,
            root.activation.realm(),
            &mut root.runtime,
            None,
        )
        .expect("eval")
        .into_function()
        .expect("function");
        let bc = std::rc::Rc::clone(func.bytecode.as_ref().expect("bc"));
        let tpl = bc.frame_template().expect("tpl");
        let base = root
            .runtime
            .active_storage
            .push_clean_direct_leaf(
                Value::function(func),
                Value::undefined(),
                None,
                usize::from(tpl.num_registers),
                0,
                crate::bytecode::reg_code::NO_REG,
                CLEAN_SIMPLE | EXEC_STATIC_ACTIVE | HAS_INLINE_CELLS,
                0,
                false,
            )
            .expect("push");
        let top = root.runtime.active_storage.frames.len() - 1;
        assert!(!super::populate_inline_cells_for_frame(
            &mut root.runtime.active_storage,
            top,
            base,
            tpl,
            &bc,
        ));
        assert_eq!(
            root.runtime.active_storage.frames[top].flags
                & (HAS_INLINE_CELLS | CLEAN_SIMPLE | EXEC_STATIC_ACTIVE),
            0
        );
        assert!(root.runtime.active_storage.registers[base - PREFIX + 3].is_undefined());
        assert_eq!(root.runtime.active_storage.cell_top, overflow_top);
        root.runtime.active_storage.unwind();
    }

    #[test]
    fn guarded_math_binary_hits_fast_path_and_skips_on_fallback() {
        super::reset_guarded_math_binary_hits();
        assert_eq!(
            eval(
                r#"
                function run() {
                    let s = 0;
                    for (let i = 1; i <= 4; i++) {
                        s += Math.pow(i, 2) + Math.imul(i, 3) + Math.min(i, 2) + Math.max(i, 2) + Math.round(Math.atan2(i, 1));
                    }
                    return s;
                }
                run();
                "#
            ),
            Ok(Value::number(82.0))
        );
        assert_eq!(super::guarded_math_binary_hits(), 20);
        super::reset_guarded_math_binary_hits();
        assert_eq!(
            eval("Math.pow({ valueOf() { return 2; } }, 3)"),
            Ok(Value::number(8.0))
        );
        assert_eq!(super::guarded_math_binary_hits(), 0);
    }
}
