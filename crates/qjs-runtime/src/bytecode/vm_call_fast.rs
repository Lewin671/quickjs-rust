//! Cached direct-leaf JS call, local/global fused call, and in-dispatch construct
//! fast paths pushing 64-byte [`FrameHeader`]s directly onto [`FrameStorage`].

use crate::{
    Function, RuntimeError, Value,
    function::{is_direct_construct_class, is_direct_leaf_fn, lexical_scope_admits_entry},
};

use super::{
    frame_bank::{CONSTRUCT, DIRECT_MUTABLE_UPVALUES, READONLY_UPVALUES, receiver, store_slot},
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
pub(super) const FAST_CALL_KIND_MASK: u8 = 0x7f;
pub(super) const FAST_CALL_NEEDS_REF_HOOKS: u8 = 0x80;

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
            break 'classify FAST_CALL_INELIGIBLE;
        };
        // `func.creation_context()` is immutable for the function's lifetime,
        // so reference-hook eligibility is memoized once per function instance.
        let needs_ref_hooks = !tpl.can_skip_references
            && !bytecode.binding_plan.references.can_skip(
                super::reference_admission::AdmissionContext {
                    creation: func.creation_context(),
                    has_scope_cursor: false,
                    has_global_root: false,
                },
            );
        if needs_ref_hooks {
            base_kind | FAST_CALL_NEEDS_REF_HOOKS
        } else {
            base_kind
        }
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
    let needs_ref_hooks = !tpl.can_skip_references
        && !bytecode.binding_plan.references.can_skip(
            super::reference_admission::AdmissionContext {
                creation: func.creation_context(),
                has_scope_cursor: false,
                has_global_root: false,
            },
        );
    Some(if needs_ref_hooks {
        base_kind | FAST_CALL_NEEDS_REF_HOOKS
    } else {
        base_kind
    })
}

enum BorrowedCalleeAction {
    NotFast,
    Native(Function),
    JsLeaf { func: Function, kind: u8 },
}

#[inline(always)]
fn classify_borrowed_callee(callee: &Value) -> BorrowedCalleeAction {
    let Value::Function(func) = callee else {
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
    #[inline]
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

        // Compute callee action once (authoritative local or direct received upvalue)
        // so `execute_borrowed_callee_action` is only inlined once in `try_fast_call_local`.
        let action =
            if callee_slot < 128 && (self.active.fast_read_locals & (1_u128 << callee_slot)) != 0 {
                let caller_base = self.top_base();
                classify_borrowed_callee(
                    &self.runtime.active_storage.registers[caller_base + callee_slot as usize],
                )
            } else if !self.direct_eval_with_stack()
                && (callee_slot as usize) < crate::bytecode::frame_bank::CLEAN_SIMPLE_INIT_MASK_BITS
                && (self.top_header().flags & (READONLY_UPVALUES | DIRECT_MUTABLE_UPVALUES)) != 0
            {
                let idx = self.current_bytecode().fast_received_index[callee_slot as usize];
                if idx != u8::MAX
                    && let Some(owner) = self.direct_readonly_upvalue_owner()
                    && let Some(cell) = owner.upvalues.get(idx as usize)
                {
                    cell.with_value(classify_borrowed_callee)
                        .unwrap_or(BorrowedCalleeAction::NotFast)
                } else {
                    BorrowedCalleeAction::NotFast
                }
            } else {
                BorrowedCalleeAction::NotFast
            };

        self.execute_borrowed_callee_action(effective_dst, action, arg0_slot, arg1_slot, argc)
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
            BorrowedCalleeAction::Native(func) => {
                if self.try_fast_native_borrowed_args(
                    effective_dst,
                    &func,
                    arg0_slot,
                    arg1_slot,
                    argc,
                ) {
                    Ok(Some(None))
                } else {
                    Ok(None)
                }
            }
            BorrowedCalleeAction::JsLeaf { func, kind } => {
                if let Err(overflow_error) = self
                    .runtime
                    .stack_policy
                    .try_push_js_frame(func.creation_realm())
                {
                    drop(func);
                    self.raise_in_current_frame(overflow_error)?;
                    return Ok(Some(None));
                }
                let exit = self.push_borrowed_leaf_frame(
                    effective_dst,
                    func,
                    kind,
                    arg0_slot,
                    arg1_slot,
                    argc,
                )?;
                Ok(Some(exit))
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    #[inline(always)]
    fn push_borrowed_leaf_frame(
        &mut self,
        effective_dst: u16,
        func: Function,
        kind: u8,
        arg0_slot: u16,
        arg1_slot: u16,
        argc: usize,
    ) -> Result<Option<FrameExit>, RuntimeError> {
        crate::diagnostics::count!(ordinary_call_attempts);
        crate::diagnostics::count!(direct_leaf_frames);
        let (width, uses_this, copy_count, dst0, dst1) = {
            let bc = func.bytecode.as_deref().expect("checked bytecode");
            let tpl = bc
                .direct_leaf_template()
                .expect("checked direct leaf template");
            let copy_count = argc.min(tpl.param_slots.len());
            let d0 = if copy_count >= 1 {
                if tpl.param_slots_are_identity {
                    0
                } else {
                    tpl.param_slots[0] as usize
                }
            } else {
                0
            };
            let d1 = if copy_count >= 2 {
                if tpl.param_slots_are_identity {
                    1
                } else {
                    tpl.param_slots[1] as usize
                }
            } else {
                0
            };
            (
                usize::from(tpl.num_registers),
                tpl.uses_this,
                copy_count,
                d0,
                d1,
            )
        };

        let recv = receiver(&func, None, uses_this, self.runtime);
        let caller_base = self.top_base();
        self.flush_active_to_top();

        if let Err(err) = self.runtime.active_storage.push(
            Value::Function(func),
            recv,
            None,
            width,
            argc,
            effective_dst,
            0,
        ) {
            self.runtime.stack_policy.pop_js_frame();
            self.raise_in_current_frame(err)?;
            return Ok(None);
        }

        let callee_base = self.top_base();
        if copy_count >= 1 {
            let (callers, callee_tail) = self
                .runtime
                .active_storage
                .registers
                .split_at_mut(callee_base);
            let val0 = clone_local_value(&callers[caller_base + arg0_slot as usize]);
            store_slot(&mut callee_tail[dst0], val0);
            if copy_count >= 2 {
                let val1 = clone_local_value(&callers[caller_base + arg1_slot as usize]);
                store_slot(&mut callee_tail[dst1], val1);
            }
        }

        self.finalize_direct_leaf_push_from_top(kind);
        crate::diagnostics::count!(same_vm_frame_entries);
        Ok(Some(FrameExit::PushedFrame))
    }

    pub(super) fn try_fast_direct_construct(
        &mut self,
        dst: u16,
        base: u16,
        argc: usize,
        discard: bool,
    ) -> Result<Option<Option<FrameExit>>, RuntimeError> {
        let (has_fields, kind) = {
            let Value::Function(func) = self.peek_reg(base) else {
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
            let upv_kind = if !bytecode.has_direct_local_upvalue_routes() {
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
                return Ok(None);
            };
            let needs_ref_hooks = !tpl.can_skip_references
                && !bytecode.binding_plan.references.can_skip(
                    super::reference_admission::AdmissionContext {
                        creation: func.creation_context(),
                        has_scope_cursor: false,
                        has_global_root: false,
                    },
                );
            let upv_kind = if needs_ref_hooks {
                upv_kind | FAST_CALL_NEEDS_REF_HOOKS
            } else {
                upv_kind
            };
            (
                func.is_class_constructor && func.has_instance_elements(),
                upv_kind,
            )
        };

        let Some(instance) = ({
            let atoms = self.realm().atoms();
            let Value::Function(func) = self.peek_reg(base) else {
                unreachable!()
            };
            func.direct_instance_receiver(atoms)
        }) else {
            return Ok(None);
        };

        let Value::Function(func) = self.take_reg(base) else {
            unreachable!("verified direct construct function");
        };

        if has_fields {
            let elements = func.instance_elements();
            let init_res = self.with_context(|env| {
                crate::function::initialize_direct_instance_fields(&elements, &instance, env)
            });
            if let Err(err) = init_res {
                let caller_base = self.top_base();
                let start = caller_base + (base + 1) as usize;
                for slot in &mut self.runtime.active_storage.registers[start..start + argc] {
                    store_slot(slot, Value::Undefined);
                }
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
            let start = caller_base + (base + 1) as usize;
            for slot in &mut self.runtime.active_storage.registers[start..start + argc] {
                store_slot(slot, Value::Undefined);
            }
            drop(func);
            self.raise_in_current_frame(overflow_error)?;
            return Ok(Some(None));
        }

        crate::diagnostics::count!(ordinary_call_attempts);
        crate::diagnostics::count!(direct_leaf_frames);

        let width = {
            let bc = func.bytecode.as_deref().expect("checked bytecode");
            usize::from(
                bc.direct_leaf_template()
                    .expect("checked direct leaf template")
                    .num_registers,
            )
        };

        let caller_base = self.top_base();
        let effective_dst = if discard { NO_REG } else { dst };
        self.flush_active_to_top();

        // Store `Value::Object(instance)` directly in `prefix[1]` with `CONSTRUCT`:
        // it serves as both `this` and the fallback return instance (zero ObjectRef clone).
        if let Err(err) = self.runtime.active_storage.push(
            Value::Function(func),
            Value::Object(instance),
            None,
            width,
            argc,
            effective_dst,
            CONSTRUCT,
        ) {
            self.runtime.stack_policy.pop_js_frame();
            let start = caller_base + (base + 1) as usize;
            for slot in &mut self.runtime.active_storage.registers[start..start + argc] {
                store_slot(slot, Value::Undefined);
            }
            self.raise_in_current_frame(err)?;
            return Ok(Some(None));
        }

        let callee_base = self.top_base();
        {
            let (callers, callee_region) = self
                .runtime
                .active_storage
                .registers
                .split_at_mut(callee_base - super::frame_bank::PREFIX);
            let (prefix, callee_tail) = callee_region.split_at_mut(super::frame_bank::PREFIX);
            let Value::Function(callee_fn) = &prefix[0] else {
                unreachable!("pushed construct callee");
            };
            let tpl = callee_fn
                .bytecode
                .as_deref()
                .expect("checked bytecode")
                .direct_leaf_template()
                .expect("checked template");
            let copy_count = argc.min(tpl.param_slots.len());
            let start = caller_base + (base + 1) as usize;
            if tpl.param_slots_are_identity {
                for (i, dst_slot) in callee_tail.iter_mut().take(copy_count).enumerate() {
                    let val = std::mem::replace(&mut callers[start + i], Value::Undefined);
                    store_slot(dst_slot, val);
                }
            } else {
                for i in 0..copy_count {
                    let val = std::mem::replace(&mut callers[start + i], Value::Undefined);
                    store_slot(&mut callee_tail[tpl.param_slots[i] as usize], val);
                }
            }
            for slot in &mut callers[start + copy_count..start + argc] {
                store_slot(slot, Value::Undefined);
            }
        }

        self.finalize_direct_leaf_push_from_top(kind);
        crate::diagnostics::count!(same_vm_frame_entries);
        Ok(Some(Some(FrameExit::PushedFrame)))
    }
}
