//! Cached direct-leaf JS call, local/global fused call, and in-dispatch construct
//! fast paths pushing 64-byte [`FrameHeader`]s directly onto [`FrameStorage`].

use crate::{
    Function, RuntimeError, Value,
    function::{is_direct_construct_class, is_direct_leaf_fn, lexical_scope_admits_entry},
};

use super::{
    frame_bank::{
        CONSTRUCT, DIRECT_MUTABLE_UPVALUES, PREFIX, READONLY_UPVALUES, clear_slot,
        receiver_for_used_this, store_into_undefined_slot,
    },
    frame_stack::FrameExit,
    reg_code::NO_REG,
    vm::{ActiveFrameCache, Vm, frame_access::ALL_LOCALS_FAST_READ},
    vm_bindings::clone_local_value,
};

pub(super) const FAST_CALL_UNKNOWN: u8 = 0;
pub(super) const FAST_CALL_INELIGIBLE: u8 = 1;
pub(super) const FAST_CALL_NO_UPVALUES: u8 = 2;
pub(super) const FAST_CALL_READONLY_UPVALUES: u8 = 3;
pub(super) const FAST_CALL_DIRECT_MUTABLE_UPVALUES: u8 = 4;
pub(super) const FAST_CALL_SLOPPY_DIRECT: u8 = 5;
pub(super) const FAST_CALL_KIND_MASK: u8 = 0x07;
/// Function has no upvalues, no `this`, is in-dispatch eligible, and its
/// bytecode contains only pure local/const/arithmetic/branch/return ops that
/// can never read or mutate `globalThis` or call arbitrary JS. Safe to call
/// in-dispatch even while the caller holds `PROMOTED_GLOBALS`.
pub(super) const FAST_CALL_GLOBAL_ISOLATED: u8 = 0x08;
pub(super) const FAST_CALL_NO_THIS: u8 = 0x10;
pub(super) const FAST_CALL_IN_DISPATCH: u8 = 0x20;
pub(super) const FAST_CALL_CLEAN_SIMPLE: u8 = 0x40;
pub(super) const FAST_CALL_NEEDS_REF_HOOKS: u8 = 0x80;

#[inline]
fn classify_direct_leaf_kind(
    func: &Function,
    bytecode: &crate::Bytecode,
    tpl: &super::ir::DirectLeafTemplate,
) -> Option<u8> {
    let base_kind = if !bytecode.has_direct_local_upvalue_routes() {
        FAST_CALL_NO_UPVALUES
    } else if bytecode.direct_readonly_received_upvalue_slots().is_some()
        && func.upvalues.len() == tpl.received_upvalues.len()
    {
        FAST_CALL_READONLY_UPVALUES
    } else if func.upvalues.len() == tpl.received_upvalues.len() {
        if tpl.has_sloppy_global_fallback {
            FAST_CALL_SLOPPY_DIRECT
        } else {
            FAST_CALL_DIRECT_MUTABLE_UPVALUES
        }
    } else {
        return None;
    };
    // `func.creation_context()`, `func.has_initialized_mutable_upvalues()`, and
    // `DirectLeafTemplate` are immutable for the function's lifetime, so both
    // reference-hook and `CLEAN_SIMPLE` eligibility can be memoized once here.
    let needs_ref_hooks = !tpl.can_skip_references
        && !bytecode.binding_plan.references.can_skip(
            super::reference_admission::AdmissionContext {
                creation: func.creation_context(),
                has_scope_cursor: false,
                has_global_root: false,
            },
        );
    let mut raw = base_kind;
    if needs_ref_hooks {
        raw |= FAST_CALL_NEEDS_REF_HOOKS;
    } else if !tpl.has_dynamic_high_locals
        && match base_kind {
            FAST_CALL_NO_UPVALUES | FAST_CALL_READONLY_UPVALUES => true,
            FAST_CALL_DIRECT_MUTABLE_UPVALUES | FAST_CALL_SLOPPY_DIRECT => {
                func.has_initialized_mutable_upvalues() || tpl.initialized_mutable_cells == 0
            }
            _ => false,
        }
    {
        raw |= FAST_CALL_CLEAN_SIMPLE;
        if !tpl.uses_this {
            raw |= FAST_CALL_NO_THIS;
        }
        if matches!(
            base_kind,
            FAST_CALL_NO_UPVALUES
                | FAST_CALL_READONLY_UPVALUES
                | FAST_CALL_DIRECT_MUTABLE_UPVALUES
                | FAST_CALL_SLOPPY_DIRECT
        ) && tpl.contiguous_param_base != NO_REG
            && !bytecode.reg_code.insts.is_empty()
            && (!func.lexical_this || !tpl.uses_this)
            && !tpl.promote_extra_globals
        {
            raw |= FAST_CALL_IN_DISPATCH;
            if base_kind == FAST_CALL_NO_UPVALUES
                && (raw & FAST_CALL_NO_THIS) != 0
                && tpl.is_global_isolated
            {
                raw |= FAST_CALL_GLOBAL_ISOLATED;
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
        unreachable!("pushed direct leaf callee");
    };
    let param_slots = &callee_fn
        .bytecode
        .as_deref()
        .expect("checked bytecode")
        .direct_leaf_template()
        .expect("checked direct leaf template")
        .param_slots;
    for (i, &slot) in param_slots.iter().take(copy_count).enumerate() {
        let val = std::mem::replace(&mut callers[caller_arg_start + i], Value::undefined());
        // Fresh callee window is guaranteed `Value::Undefined` by `push_clean_direct_leaf`,
        // and `compute_direct_leaf_template` rejects duplicate parameter slots.
        store_into_undefined_slot(&mut callee_tail[slot as usize], val);
    }
}

#[inline(always)]
fn fast_read_slot_high(active: &ActiveFrameCache, slot: u16) -> bool {
    slot < 128 && (((active.fast_read_locals >> 64) as u64) & (1_u64 << (slot - 64))) != 0
}

#[inline(always)]
fn fast_read_args(active: &ActiveFrameCache, arg0_slot: u16, arg1_slot: u16, argc: usize) -> bool {
    let low = active.fast_read_locals as u64;
    match argc {
        0 => true,
        1 => {
            if arg0_slot < 64 {
                (low & (1_u64 << arg0_slot)) != 0
            } else {
                fast_read_slot_high(active, arg0_slot)
            }
        }
        _ => {
            if (arg0_slot | arg1_slot) < 64 {
                let mask = (1_u64 << arg0_slot) | (1_u64 << arg1_slot);
                (low & mask) == mask
            } else {
                (if arg0_slot < 64 {
                    (low & (1_u64 << arg0_slot)) != 0
                } else {
                    fast_read_slot_high(active, arg0_slot)
                }) && (if arg1_slot < 64 {
                    (low & (1_u64 << arg1_slot)) != 0
                } else {
                    fast_read_slot_high(active, arg1_slot)
                })
            }
        }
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

/// Precomputes `fast_call_kind` for zero-capture, no-scope-proof plain closures
/// whose reference admission is unconditionally skippable (`can_skip_references`).
/// Returns `FAST_CALL_UNKNOWN` when dynamic or realm-dependent classification
/// is needed so `resolve_fast_call_kind` runs on first call instead.
pub(super) fn compute_static_no_capture_fast_call_kind(
    bytecode: &crate::Bytecode,
    has_name_binding: bool,
    lexical_this: bool,
    lexical_arguments: bool,
    is_generator: bool,
    is_async: bool,
) -> u8 {
    if is_generator
        || is_async
        || has_name_binding
        || !bytecode.binding_plan.received.is_empty()
        || bytecode.has_direct_local_upvalue_routes()
        || (lexical_this && (bytecode.uses_lexical_this() || bytecode.reads_new_target()))
        || (lexical_arguments && bytecode.reads_arguments())
        || !bytecode.has_direct_seedable_parameters()
        || bytecode.needs_arguments_object()
        || bytecode.has_dynamic_scope_tree()
        || bytecode.contains_direct_eval()
        || bytecode.contains_with()
        || bytecode.contains_super_operation()
        || bytecode.creates_capturing_closures()
    {
        return FAST_CALL_UNKNOWN;
    }
    let Some(tpl) = bytecode.direct_leaf_template() else {
        return FAST_CALL_UNKNOWN;
    };
    if !tpl.can_skip_references {
        return FAST_CALL_UNKNOWN;
    }
    let mut raw = FAST_CALL_NO_UPVALUES;
    if !tpl.has_dynamic_high_locals {
        raw |= FAST_CALL_CLEAN_SIMPLE;
        if !tpl.uses_this {
            raw |= FAST_CALL_NO_THIS;
        }
        if tpl.contiguous_param_base != NO_REG
            && !bytecode.reg_code.insts.is_empty()
            && (!lexical_this || !tpl.uses_this)
            && !tpl.promote_extra_globals
        {
            raw |= FAST_CALL_IN_DISPATCH;
            if (raw & FAST_CALL_NO_THIS) != 0 && tpl.is_global_isolated {
                raw |= FAST_CALL_GLOBAL_ISOLATED;
            }
        }
    }
    raw
}

/// Populates `func.fast_exec_flags` and `func.fast_active_ptr` for an admitted
/// `FAST_CALL_IN_DISPATCH` function. Called both from `resolve_fast_call_kind`
/// and when `materialize_plain_closure_in_frame` pre-seeds `fast_call_kind`.
#[inline]
pub(super) fn seed_fast_exec_cache(func: &Function, kind: u8, tpl: &super::ir::DirectLeafTemplate) {
    if (kind & FAST_CALL_IN_DISPATCH) == 0 {
        return;
    }
    let base_kind = kind & FAST_CALL_KIND_MASK;
    let kind_flag = if base_kind == FAST_CALL_READONLY_UPVALUES {
        super::frame_bank::READONLY_UPVALUES | super::frame_bank::FAST_CAPTURED_CELLS
    } else if base_kind >= FAST_CALL_DIRECT_MUTABLE_UPVALUES {
        super::frame_bank::DIRECT_MUTABLE_UPVALUES | super::frame_bank::FAST_CAPTURED_CELLS
    } else {
        0_u32
    };
    let mut exec_flags = tpl.base_exec_flags
        | kind_flag
        | if func.lexical_this {
            super::frame_bank::LEXICAL_THIS
        } else {
            0
        };
    if tpl.static_active_safe {
        exec_flags |= super::frame_bank::EXEC_STATIC_ACTIVE;
        let act_ref = if base_kind >= FAST_CALL_DIRECT_MUTABLE_UPVALUES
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
pub(super) fn resolve_fast_call_kind(func: &Function) -> u8 {
    let kind = 'classify: {
        if func.bound.is_some()
            || func.is_class_constructor
            || func.native_entry.is_some()
            || func.is_generator
            || func.is_async
        {
            break 'classify FAST_CALL_INELIGIBLE;
        }
        let _ = is_direct_leaf_fn(func);
        if func.direct_leaf_call_eligible.get() != Some(true) {
            break 'classify FAST_CALL_INELIGIBLE;
        }
        let Some(bytecode) = &func.bytecode else {
            break 'classify FAST_CALL_INELIGIBLE;
        };
        let Some(tpl) = bytecode.direct_leaf_template() else {
            break 'classify FAST_CALL_INELIGIBLE;
        };
        if !func.creation_context().imports().is_empty() {
            break 'classify FAST_CALL_INELIGIBLE;
        }
        let kind = classify_direct_leaf_kind(func, bytecode, tpl).unwrap_or(FAST_CALL_INELIGIBLE);
        seed_fast_exec_cache(func, kind, tpl);
        kind
    };
    func.fast_call_kind.set(kind);
    kind
}

#[inline(always)]
pub(super) fn fast_call_kind_if_admitted(func: &Function) -> Option<u8> {
    let raw = match func.fast_call_kind.get() {
        FAST_CALL_UNKNOWN => resolve_fast_call_kind(func),
        cached => cached,
    };
    if (raw & FAST_CALL_KIND_MASK) >= FAST_CALL_NO_UPVALUES && lexical_scope_admits_entry(func) {
        Some(raw)
    } else {
        None
    }
}

/// Returns the direct-leaf `raw_kind` for constructing a base class or
/// ordinary direct-leaf function through `eval_shared_stack_direct_leaf`.
pub(super) fn fast_construct_kind_if_admitted(func: &Function) -> Option<u8> {
    if !func.is_class_constructor {
        return fast_call_kind_if_admitted(func);
    }
    if func.bound.is_some()
        || func.native_entry.is_some()
        || !func.constructable
        || func.is_derived_constructor
        || func.is_generator
        || func.is_async
        || !is_direct_construct_class(func)
        || !lexical_scope_admits_entry(func)
    {
        return None;
    }
    let bytecode = func.bytecode.as_ref()?;
    let tpl = bytecode.direct_leaf_template()?;
    if !func.creation_context().imports().is_empty() {
        return None;
    }
    classify_direct_leaf_kind(func, bytecode, tpl)
}

pub(super) enum BorrowedCalleeAction {
    NotFast,
    Native(Function),
    JsLeaf { func: Function, kind: u8 },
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
    let Some(kind) = fast_call_kind_if_admitted(func) else {
        return BorrowedCalleeAction::NotFast;
    };
    BorrowedCalleeAction::JsLeaf {
        func: func.clone(),
        kind,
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
    fn try_fast_native_local_slot_cold(
        &mut self,
        effective_dst: u16,
        callee_reg: usize,
        arg0_slot: u16,
        arg1_slot: u16,
        argc: usize,
    ) -> Result<Option<Option<FrameExit>>, RuntimeError> {
        let Some(func) = (self.runtime.active_storage.registers[callee_reg]).as_function() else {
            return Ok(None);
        };
        if func.bound.is_some() || func.is_class_constructor || func.native.is_none() {
            return Ok(None);
        }
        let func = func.clone();
        if self.try_fast_native_borrowed_args(effective_dst, &func, arg0_slot, arg1_slot, argc) {
            Ok(Some(None))
        } else {
            Ok(None)
        }
    }

    #[inline(never)]
    pub(super) fn try_fast_call_local(
        &mut self,
        dst: u16,
        callee_slot: u16,
        arg0_slot: u16,
        arg1_slot: u16,
        argc: usize,
        discard: bool,
    ) -> Result<Option<Option<FrameExit>>, RuntimeError> {
        let all_fast_read = (self.active.fast_local_flags & ALL_LOCALS_FAST_READ) != 0;
        if !all_fast_read && !fast_read_args(&self.active, arg0_slot, arg1_slot, argc) {
            return Ok(None);
        }

        let effective_dst = if discard { NO_REG } else { dst };

        let (func, kind) = if all_fast_read || fast_read_slot_any(&self.active, callee_slot) {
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
                );
            }
            let Some(kind) = fast_call_kind_if_admitted(func) else {
                return Ok(None);
            };
            (func.clone(), kind)
        } else if !self.direct_eval_with_stack()
            && (callee_slot as usize) < crate::bytecode::frame_bank::FAST_RECEIVED_INDEX_BITS
            && (self.top_header().flags & (READONLY_UPVALUES | DIRECT_MUTABLE_UPVALUES)) != 0
        {
            match self.classify_borrowed_received_upvalue(callee_slot) {
                BorrowedCalleeAction::JsLeaf { func, kind } => (func, kind),
                BorrowedCalleeAction::Native(func) => {
                    return self.try_fast_native_borrowed_action_cold(
                        effective_dst,
                        func,
                        arg0_slot,
                        arg1_slot,
                        argc,
                    );
                }
                BorrowedCalleeAction::NotFast => return Ok(None),
            }
        } else {
            return Ok(None);
        };

        self.push_borrowed_leaf_frame(effective_dst, func, kind, arg0_slot, arg1_slot, argc)
    }

    #[inline]
    pub(super) fn handle_call_global(
        &mut self,
        dst: u16,
        str_idx: usize,
        arg0_slot: u16,
        arg1_slot: u16,
        argc: usize,
        discard: bool,
    ) -> Result<Option<FrameExit>, RuntimeError> {
        let args_fast = (self.active.fast_local_flags & ALL_LOCALS_FAST_READ) != 0
            || fast_read_args(&self.active, arg0_slot, arg1_slot, argc);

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
            discard,
        )
    }

    #[cold]
    #[inline(never)]
    fn try_fast_native_borrowed_action_cold(
        &mut self,
        effective_dst: u16,
        func: Function,
        arg0_slot: u16,
        arg1_slot: u16,
        argc: usize,
    ) -> Result<Option<Option<FrameExit>>, RuntimeError> {
        if self.try_fast_native_borrowed_args(effective_dst, &func, arg0_slot, arg1_slot, argc) {
            Ok(Some(None))
        } else {
            Ok(None)
        }
    }

    #[cold]
    #[inline(never)]
    fn fail_borrowed_leaf_overflow(
        &mut self,
        func: Function,
        err: RuntimeError,
    ) -> Result<Option<Option<FrameExit>>, RuntimeError> {
        drop(func);
        self.raise_in_current_frame(err)?;
        Ok(Some(None))
    }

    #[cold]
    #[inline(never)]
    fn fail_borrowed_leaf_push_err(
        &mut self,
        err: RuntimeError,
    ) -> Result<Option<Option<FrameExit>>, RuntimeError> {
        self.load_active_from_top();
        self.runtime.stack_policy.pop_js_frame();
        self.raise_in_current_frame(err)?;
        Ok(Some(None))
    }

    #[inline(always)]
    fn execute_borrowed_callee_action(
        &mut self,
        effective_dst: u16,
        action: BorrowedCalleeAction,
        arg0_slot: u16,
        arg1_slot: u16,
        argc: usize,
    ) -> Result<Option<Option<FrameExit>>, RuntimeError> {
        match action {
            BorrowedCalleeAction::NotFast => Ok(None),
            BorrowedCalleeAction::Native(func) => self.try_fast_native_borrowed_action_cold(
                effective_dst,
                func,
                arg0_slot,
                arg1_slot,
                argc,
            ),
            BorrowedCalleeAction::JsLeaf { func, kind } => {
                self.push_borrowed_leaf_frame(effective_dst, func, kind, arg0_slot, arg1_slot, argc)
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    #[cfg_attr(debug_assertions, inline(never))]
    #[cfg_attr(not(debug_assertions), inline(always))]
    fn push_borrowed_leaf_frame(
        &mut self,
        effective_dst: u16,
        func: Function,
        kind: u8,
        arg0_slot: u16,
        arg1_slot: u16,
        argc: usize,
    ) -> Result<Option<Option<FrameExit>>, RuntimeError> {
        if let Err(overflow_error) = self
            .runtime
            .stack_policy
            .try_push_js_frame(func.creation_realm())
        {
            return self.fail_borrowed_leaf_overflow(func, overflow_error);
        }
        crate::diagnostics::count!(ordinary_call_attempts);
        crate::diagnostics::count!(direct_leaf_frames);
        let caller_base = self.top_base();
        // Flush caller's `self.active` first so `install_clean_direct_leaf_active`
        // can populate `self.active` in place with zero 136-byte stack copy.
        self.flush_active_to_top();
        let forcing = self.runtime.binding_debug.forcing();
        let (width, need_this, lexical_this, copy_count, dst0, dst1, clean_meta) = {
            let bc = func.bytecode.as_deref().expect("checked bytecode");
            let tpl = bc
                .direct_leaf_template()
                .expect("checked direct leaf template");
            let copy_count = argc.min(tpl.param_slots.len());
            let (d0, d1) = if tpl.contiguous_param_base != NO_REG {
                let base = usize::from(tpl.contiguous_param_base);
                (base, base + 1)
            } else {
                non_contiguous_two_param_slots(&tpl.param_slots, copy_count)
            };
            let clean_meta = self.install_clean_direct_leaf_active(&func, tpl, kind, forcing);
            (
                usize::from(tpl.num_registers),
                tpl.uses_this && !func.lexical_this,
                func.lexical_this,
                copy_count,
                d0,
                d1,
                clean_meta,
            )
        };

        let recv = if need_this {
            receiver_for_used_this(&func, None, self.runtime)
        } else {
            Value::undefined()
        };

        let (initial_flags, initial_written, is_clean) = match clean_meta {
            Some((flags, written)) => (flags, written, true),
            None => (0, 0, false),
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
            Err(err) => return self.fail_borrowed_leaf_push_err(err),
        };

        if copy_count > 0 {
            let (callers, callee_tail) = self
                .runtime
                .active_storage
                .registers
                .split_at_mut(callee_base);
            let srcs = [arg0_slot, arg1_slot];
            let dsts = [dst0, dst1];
            for i in 0..copy_count {
                let val = clone_local_value(&callers[caller_base + srcs[i] as usize]);
                // Fresh callee window is guaranteed `Value::Undefined` by `push_clean_direct_leaf`,
                // and `compute_direct_leaf_template` rejects duplicate parameter slots (`dst0 != dst1`).
                store_into_undefined_slot(&mut callee_tail[dsts[i]], val);
            }
        }

        self.finish_direct_leaf_push(is_clean, kind);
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
        let (has_fields, kind) = {
            let Some(func) = self.peek_reg(base).as_function() else {
                return Ok(None);
            };
            if func.bound.is_some()
                || func.native.is_some()
                || !func.constructable
                || func.is_derived_constructor
                || func.is_generator
                || func.is_async
            {
                return Ok(None);
            }
            let Some(bytecode) = &func.bytecode else {
                return Ok(None);
            };
            let Some(tpl) = bytecode.direct_leaf_template() else {
                return Ok(None);
            };
            if tpl.reads_new_target
                || tpl.creates_closures
                || bytecode.has_dynamic_scope_tree()
                || !func.creation_context().imports().is_empty()
            {
                return Ok(None);
            }
            if func.is_class_constructor {
                if !is_direct_construct_class(func) || !lexical_scope_admits_entry(func) {
                    return Ok(None);
                }
            } else if !is_direct_leaf_fn(func) {
                return Ok(None);
            }
            let Some(upv_kind) = classify_direct_leaf_kind(func, bytecode, tpl) else {
                return Ok(None);
            };
            (
                func.is_class_constructor && func.has_instance_elements(),
                upv_kind,
            )
        };

        let Some(instance) = ({
            let atoms = self.realm().atoms();
            let Some(func) = self.peek_reg(base).as_function() else {
                unreachable!()
            };
            func.direct_instance_receiver(atoms)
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

        let caller_base = self.top_base();
        let effective_dst = if discard { NO_REG } else { dst };
        self.flush_active_to_top();
        let forcing = self.runtime.binding_debug.forcing();
        let (width, lexical_this, param_count, contiguous_param_base, clean_meta) = {
            let bc = func.bytecode.as_deref().expect("checked bytecode");
            let tpl = bc
                .direct_leaf_template()
                .expect("checked direct leaf template");
            let clean_meta = self.install_clean_direct_leaf_active(&func, tpl, kind, forcing);
            (
                usize::from(tpl.num_registers),
                func.lexical_this,
                tpl.param_slots.len(),
                tpl.contiguous_param_base,
                clean_meta,
            )
        };

        let (initial_flags, initial_written, is_clean) = match clean_meta {
            Some((flags, written)) => (CONSTRUCT | flags, written, true),
            None => (CONSTRUCT, 0, false),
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
                    // Fresh callee window is guaranteed `Value::Undefined` by `push_clean_direct_leaf`,
                    // and contiguous parameter slots `param_base..param_base + copy_count` are pairwise distinct.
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

        self.finish_direct_leaf_push(is_clean, kind);
        crate::diagnostics::count!(same_vm_frame_entries);
        Ok(Some(Some(FrameExit::PushedFrame)))
    }
}

#[cfg(test)]
mod tests {
    use crate::{Value, eval};

    #[test]
    fn direct_leaf_contiguous_param_base_and_non_contiguous_fallback_preserve_call_semantics() {
        // Capturing closure has captured slots at 0..K and positional params at K..K+P
        // (contiguous_param_base == Some(K)), plus direct-leaf construct, CallLocal,
        // excess arguments, shadowed/duplicate sloppy parameters (non-contiguous fallback),
        // rest/default parameters, arguments, this coercion, eval exposure, and with blocks.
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

                // CallLocal with 0, 1, 2 args + ALL_LOCALS_FAST_READ and with >64 locals.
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

                // Duplicate/shadowed sloppy params exercise non-contiguous param_slots fallback.
                function dupParams(a, b, a) {
                    return a * 10 + b;
                }
                out.push(dupParams(1, 2, 3));
                out.push(dupParams(1, 2));

                // Capturing constructor with contiguous_param_base > 0.
                function makeCtor(tag) {
                    return function Box(x, y) {
                        this.v = tag + x * 10 + y * 100;
                    };
                }
                const Box = makeCtor(7);
                out.push(new Box(2, 3).v);

                // Rest, default, arguments, this coercion, eval, with.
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
            FAST_CALL_CLEAN_SIMPLE, FAST_CALL_IN_DISPATCH, FAST_CALL_NO_THIS,
            fast_call_kind_if_admitted,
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
        let plain_kind = fast_call_kind_if_admitted(&plain).expect("plain admitted");
        assert_eq!(
            plain_kind & (FAST_CALL_IN_DISPATCH | FAST_CALL_NO_THIS | FAST_CALL_CLEAN_SIMPLE),
            FAST_CALL_IN_DISPATCH | FAST_CALL_NO_THIS | FAST_CALL_CLEAN_SIMPLE
        );
        let plain_tpl = plain
            .bytecode
            .as_deref()
            .unwrap()
            .direct_leaf_template()
            .unwrap();
        assert!(plain_tpl.static_active_safe);
        assert_eq!(plain_tpl.param_count, 2);
        assert!(plain_tpl.written_range_count <= 2);
        assert_eq!(
            plain_tpl.clean_active.local_init_mask,
            plain_tpl.local_init_mask
        );

        let method = eval_fn(&mut root, "(function m(x) { return this.v + x; })");
        let method_kind = fast_call_kind_if_admitted(&method).expect("method admitted");
        assert_eq!(method_kind & FAST_CALL_IN_DISPATCH, FAST_CALL_IN_DISPATCH);
        assert_eq!(method_kind & FAST_CALL_NO_THIS, 0);

        // Non-escaping, TDZ-unobservable `let` is pre-initialized at entry so
        // `static_active_safe` holds; an observable TDZ `let` stays dynamic.
        let with_let = eval_fn(&mut root, "(function f(x) { let y = x + 1; return y; })");
        let with_let_tpl = with_let
            .bytecode
            .as_deref()
            .unwrap()
            .direct_leaf_template()
            .unwrap();
        assert!(with_let_tpl.static_active_safe);
        let with_let_kind = fast_call_kind_if_admitted(&with_let).expect("let admitted");
        assert_eq!(with_let_kind & FAST_CALL_IN_DISPATCH, FAST_CALL_IN_DISPATCH);

        let with_tdz_let = eval_fn(
            &mut root,
            "(function f(x) { if (x < 0) return y; let y = x + 1; return y; })",
        );
        let with_tdz_let_tpl = with_tdz_let
            .bytecode
            .as_deref()
            .unwrap()
            .direct_leaf_template()
            .unwrap();
        assert!(!with_tdz_let_tpl.static_active_safe);

        let with_mut_upval = eval_fn(
            &mut root,
            "(function() { let c = 0; return function inc(d) { c += d; return c; }; })()",
        );
        let mut_upval_kind =
            fast_call_kind_if_admitted(&with_mut_upval).expect("mutable upval admitted");
        assert_eq!(
            mut_upval_kind & FAST_CALL_IN_DISPATCH,
            FAST_CALL_IN_DISPATCH
        );

        let with_realm_upval = eval_fn(
            &mut root,
            "function recTest(n) { return n <= 0 ? 0 : recTest(n - 1); } recTest",
        );
        let realm_upval_kind =
            fast_call_kind_if_admitted(&with_realm_upval).expect("realm upval admitted");
        assert_eq!(
            realm_upval_kind & FAST_CALL_IN_DISPATCH,
            FAST_CALL_IN_DISPATCH
        );

        // Unbound sloppy global assignment requires reference hooks (`0x85`) and must stay off
        // CLEAN_SIMPLE / FAST_CALL_IN_DISPATCH so reference selection runs before RHS evaluation.
        let unbound_sloppy = eval_fn(
            &mut root,
            "(function() { let c = 0; return function f(x) { if (x < 0) { sloppyLeak = x; } c += x; return c; }; })()",
        );
        let unbound_sloppy_kind =
            fast_call_kind_if_admitted(&unbound_sloppy).expect("unbound sloppy admitted");
        assert_eq!(
            unbound_sloppy_kind & super::FAST_CALL_KIND_MASK,
            super::FAST_CALL_SLOPPY_DIRECT
        );
        assert_ne!(unbound_sloppy_kind & super::FAST_CALL_NEEDS_REF_HOOKS, 0);
        assert_eq!(
            unbound_sloppy_kind & (FAST_CALL_CLEAN_SIMPLE | FAST_CALL_IN_DISPATCH),
            0
        );

        // Bound global sloppy assignment skips reference hooks and is admitted to FAST_CALL_IN_DISPATCH.
        let sloppy_direct = eval_fn(
            &mut root,
            "var boundSloppy = 0; (function() { let c = 0; return function f(x) { if (x < 0) { boundSloppy = x; } c += x; return c; }; })()",
        );
        let sloppy_kind =
            fast_call_kind_if_admitted(&sloppy_direct).expect("sloppy direct admitted");
        assert_eq!(
            sloppy_kind & super::FAST_CALL_KIND_MASK,
            super::FAST_CALL_SLOPPY_DIRECT
        );
        assert_eq!(
            sloppy_kind & (FAST_CALL_CLEAN_SIMPLE | FAST_CALL_IN_DISPATCH),
            FAST_CALL_CLEAN_SIMPLE | FAST_CALL_IN_DISPATCH
        );

        // A sloppy_global_fallback slot >= 32 must set has_dynamic_high_locals and
        // stay off CLEAN_SIMPLE / FAST_CALL_IN_DISPATCH so header.written (u32) cannot truncate it.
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
        let high_sloppy_kind =
            fast_call_kind_if_admitted(&high_sloppy).expect("high sloppy direct admitted");
        assert_eq!(
            high_sloppy_kind & super::FAST_CALL_KIND_MASK,
            super::FAST_CALL_SLOPPY_DIRECT
        );
        assert_eq!(
            high_sloppy_kind & (FAST_CALL_CLEAN_SIMPLE | FAST_CALL_IN_DISPATCH),
            0
        );
    }

    #[test]
    fn fast_call_chain_observable_state_and_self_overwrite_drop_parity() {
        // 1. Sloppy fn.caller / fn.arguments / Error.stack parity + x = x(...) borrowed-callee overwrite.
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

        // 2. Exact RangeError depth parity under a bounded max_js_frames policy (past initial 64 fast_frames).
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
        use super::{
            FAST_CALL_UNKNOWN, compute_static_no_capture_fast_call_kind, resolve_fast_call_kind,
        };
        let mut root = crate::context::HostRoot::script();
        let cases = [
            "(function plain(a, b) { return a + b; })",
            "(function method(x) { return this.v + x; })",
            "((x) => x * 2)",
            "(function named(x) { return x > 0 ? named(x - 1) : 1; })",
            "(function usesArgs(x) { return x + arguments.length; })",
            "(function usesEval(x) { return eval('x + 1'); })",
            "(function usesWith(o) { with (o) { return x; } })",
            "(function usesSloppy(x) { undeclaredGlobalForSeedTest = x; return x; })",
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
            let seeded = compute_static_no_capture_fast_call_kind(
                bc,
                func.has_name_binding,
                func.lexical_this,
                func.lexical_arguments,
                func.is_generator,
                func.is_async,
            );
            func.fast_call_kind.set(FAST_CALL_UNKNOWN);
            let resolved = resolve_fast_call_kind(&func);
            if seeded != FAST_CALL_UNKNOWN {
                assert_eq!(
                    seeded, resolved,
                    "static seed diverged from resolve_fast_call_kind for {src}"
                );
            }
        }

        // Exercise first-call FAST_CALL_UNKNOWN resolution across CallLocal,
        // Call (3+ args), CallResolved (method), and freshly allocated closures.
        let out = eval(
            r#"
            function run() {
                let acc = 0;
                for (let i = 0; i < 8; i++) {
                    const f1 = function(x) { return x + 1; };
                    acc += f1(i);
                    const f3 = function(a, b, c) { return a + b + c; };
                    acc += f3(i, 1, 2);
                    const obj = { v: i, m: function(x) { return this.v + x; } };
                    acc += obj.m(3);
                    const captured = i * 2;
                    const capFn = function(x) { return captured + x; };
                    acc += capFn(1);
                }
                return acc;
            }
            run();
            "#,
        )
        .expect("eval");
        assert_eq!(out, Value::number(204.0));
    }
}
