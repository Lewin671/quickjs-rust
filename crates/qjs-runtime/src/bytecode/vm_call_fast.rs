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
    vm::Vm,
    vm_bindings::clone_local_value,
};

pub(super) const FAST_CALL_UNKNOWN: u8 = 0;
pub(super) const FAST_CALL_INELIGIBLE: u8 = 1;
pub(super) const FAST_CALL_NO_UPVALUES: u8 = 2;
pub(super) const FAST_CALL_READONLY_UPVALUES: u8 = 3;
pub(super) const FAST_CALL_DIRECT_MUTABLE_UPVALUES: u8 = 4;
pub(super) const FAST_CALL_SLOPPY_DIRECT: u8 = 5;
pub(super) const FAST_CALL_KIND_MASK: u8 = 0x3f;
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
            FAST_CALL_DIRECT_MUTABLE_UPVALUES => {
                func.has_initialized_mutable_upvalues() || tpl.initialized_mutable_cells == 0
            }
            _ => false,
        }
    {
        raw |= FAST_CALL_CLEAN_SIMPLE;
    }
    Some(raw)
}

#[cold]
#[inline(never)]
fn non_identity_two_param_slots(param_slots: &[u16], copy_count: usize) -> (usize, usize) {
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

#[cold]
#[inline(never)]
pub(super) fn stage_non_identity_direct_leaf_args(
    registers: &mut [Value],
    caller_arg_start: usize,
    callee_base: usize,
    copy_count: usize,
) {
    let (callers, callee_region) = registers.split_at_mut(callee_base - PREFIX);
    let (prefix, callee_tail) = callee_region.split_at_mut(PREFIX);
    let crate::ValueView::Function(callee_fn) = (prefix[0]).view() else {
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

#[cold]
#[inline(never)]
pub(super) fn clear_caller_arg_tail(registers: &mut [Value], start: usize, count: usize) {
    for slot in &mut registers[start..start + count] {
        clear_slot(slot);
    }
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
        classify_direct_leaf_kind(func, bytecode, tpl).unwrap_or(FAST_CALL_INELIGIBLE)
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

enum BorrowedCalleeAction {
    NotFast,
    Native(Function),
    JsLeaf { func: Function, kind: u8 },
}

#[inline(always)]
fn classify_borrowed_callee(callee: &Value) -> BorrowedCalleeAction {
    let crate::ValueView::Function(func) = callee.view() else {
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
        {
            return cell
                .with_value(classify_borrowed_callee)
                .unwrap_or(BorrowedCalleeAction::NotFast);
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
        let crate::ValueView::Function(func) =
            (self.runtime.active_storage.registers[callee_reg]).view()
        else {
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
        let mut arg_mask = 0_u128;
        if argc >= 1 {
            if arg0_slot >= 128 {
                return Ok(None);
            }
            arg_mask |= 1_u128 << arg0_slot;
        }
        if argc >= 2 {
            if arg1_slot >= 128 {
                return Ok(None);
            }
            arg_mask |= 1_u128 << arg1_slot;
        }
        if (self.active.fast_read_locals & arg_mask) != arg_mask {
            return Ok(None);
        }

        let effective_dst = if discard { NO_REG } else { dst };

        let (func, kind) =
            if callee_slot < 128 && (self.active.fast_read_locals & (1_u128 << callee_slot)) != 0 {
                let reg_idx = self.top_base() + callee_slot as usize;
                let crate::ValueView::Function(func) =
                    (self.runtime.active_storage.registers[reg_idx]).view()
                else {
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
                && (callee_slot as usize) < crate::bytecode::frame_bank::CLEAN_SIMPLE_INIT_MASK_BITS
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
        let mut arg_mask = 0_u128;
        let args_fast = if argc >= 1 {
            if arg0_slot >= 128 {
                false
            } else {
                arg_mask |= 1_u128 << arg0_slot;
                if argc >= 2 {
                    if arg1_slot >= 128 {
                        false
                    } else {
                        arg_mask |= 1_u128 << arg1_slot;
                        (self.active.fast_read_locals & arg_mask) == arg_mask
                    }
                } else {
                    (self.active.fast_read_locals & arg_mask) == arg_mask
                }
            }
        } else {
            true
        };

        if args_fast {
            let action = {
                let bc = self.current_bytecode();
                let cache = &bc.reg_code.global_caches[str_idx];
                if self.can_fast_read_global(cache) {
                    cache.with_loaded_value(self.realm(), classify_borrowed_callee)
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
            &reg_code.global_caches[str_idx],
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
            let (d0, d1) = if tpl.param_slots_are_identity {
                (0_usize, 1_usize)
            } else {
                non_identity_two_param_slots(&tpl.param_slots, copy_count)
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
            let crate::ValueView::Function(func) = self.peek_reg(base).view() else {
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
            let crate::ValueView::Function(func) = self.peek_reg(base).view() else {
                unreachable!()
            };
            func.direct_instance_receiver(atoms)
        }) else {
            return Ok(None);
        };

        let crate::ValueOwned::Function(func) = self.take_reg(base).into_owned() else {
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
        let (width, lexical_this, param_count, identity_params, clean_meta) = {
            let bc = func.bytecode.as_deref().expect("checked bytecode");
            let tpl = bc
                .direct_leaf_template()
                .expect("checked direct leaf template");
            let clean_meta = self.install_clean_direct_leaf_active(&func, tpl, kind, forcing);
            (
                usize::from(tpl.num_registers),
                func.lexical_this,
                tpl.param_slots.len(),
                tpl.param_slots_are_identity,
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
            if identity_params {
                let (callers, callee_tail) = self
                    .runtime
                    .active_storage
                    .registers
                    .split_at_mut(callee_base);
                for (i, dst_slot) in callee_tail.iter_mut().take(copy_count).enumerate() {
                    let val = std::mem::replace(&mut callers[arg_start + i], Value::undefined());
                    // Fresh callee window is guaranteed `Value::Undefined` by `push_clean_direct_leaf`,
                    // and identity parameter slots `0..copy_count` are pairwise distinct.
                    store_into_undefined_slot(dst_slot, val);
                }
            } else {
                stage_non_identity_direct_leaf_args(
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
