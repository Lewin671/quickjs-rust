//! Cached direct-leaf JS call, local/global fused call, and in-dispatch construct fast paths.

use std::rc::Rc;

use crate::{
    Bytecode, Function, RuntimeError, Value,
    binding::BindingCell,
    function::{is_direct_construct_class, is_direct_leaf_fn, lexical_scope_admits_entry},
};

use super::{
    frame_bank::store_slot,
    frame_program::FrameBytecode,
    frame_stack::{FrameContinuation, FrameExit},
    global_binding_cache::GlobalBindingCache,
    reg_code::NO_REG,
    vm::{FrameState, NO_BINDING_SCOPE, Vm, VmFrame},
    vm_bindings::clone_local_value,
};

pub(super) const FAST_CALL_UNKNOWN: u8 = 0;
pub(super) const FAST_CALL_INELIGIBLE: u8 = 1;
pub(super) const FAST_CALL_NO_UPVALUES: u8 = 2;
pub(super) const FAST_CALL_READONLY_UPVALUES: u8 = 3;
pub(super) const FAST_CALL_DIRECT_MUTABLE_UPVALUES: u8 = 4;
pub(super) const FAST_CALL_BOXED_MUTABLE_UPVALUES: u8 = 5;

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
        if !bytecode.has_direct_local_upvalue_routes() {
            FAST_CALL_NO_UPVALUES
        } else if bytecode.direct_readonly_received_upvalue_slots().is_some()
            && func.upvalues.len() == tpl.received_upvalues.len()
        {
            FAST_CALL_READONLY_UPVALUES
        } else if !tpl.has_sloppy_global_fallback
            && func.upvalues.len() == tpl.received_upvalues.len()
        {
            if (func.realm_upvalue_slots & tpl.received_upvalue_mask) == 0 {
                FAST_CALL_DIRECT_MUTABLE_UPVALUES
            } else {
                FAST_CALL_BOXED_MUTABLE_UPVALUES
            }
        } else {
            FAST_CALL_INELIGIBLE
        }
    };
    func.fast_call_kind.set(kind);
    kind
}

#[inline(always)]
pub(super) fn fast_call_kind_if_admitted(func: &Function) -> Option<u8> {
    let kind = match func.fast_call_kind.get() {
        FAST_CALL_UNKNOWN => resolve_fast_call_kind(func),
        cached => cached,
    };
    if kind >= FAST_CALL_NO_UPVALUES && lexical_scope_admits_entry(func) {
        Some(kind)
    } else {
        None
    }
}

pub(super) struct PreparedUpvalueState {
    pub(super) local_upvalues: Box<[Option<BindingCell>]>,
    pub(super) realm_binding_slots: u128,
    pub(super) initialized_mutable_slots: u128,
    pub(super) direct_readonly_upvalue_owner: Option<Function>,
}

pub(super) enum CalleeHandle<'f> {
    Borrowed(&'f Function),
    Owned(Function),
}

impl CalleeHandle<'_> {
    #[inline(always)]
    fn as_ref(&self) -> &Function {
        match self {
            Self::Borrowed(f) => f,
            Self::Owned(f) => f,
        }
    }

    #[inline(always)]
    fn into_owned(self) -> Function {
        match self {
            Self::Borrowed(f) => f.clone(),
            Self::Owned(f) => f,
        }
    }
}

#[inline(always)]
pub(super) fn prepare_upvalues(
    kind: u8,
    handle: CalleeHandle<'_>,
    bytecode: &Bytecode,
    tpl: &super::ir::DirectLeafTemplate,
) -> PreparedUpvalueState {
    let func = handle.as_ref();
    match kind {
        FAST_CALL_NO_UPVALUES => PreparedUpvalueState {
            local_upvalues: Box::default(),
            realm_binding_slots: 0,
            initialized_mutable_slots: 0,
            direct_readonly_upvalue_owner: None,
        },
        FAST_CALL_READONLY_UPVALUES => {
            let ro_slots = bytecode
                .direct_readonly_received_upvalue_slots()
                .expect("verified readonly upvalue slots");
            let realm_binding_slots = func.realm_upvalue_slots & ro_slots;
            PreparedUpvalueState {
                local_upvalues: Box::default(),
                realm_binding_slots,
                initialized_mutable_slots: 0,
                direct_readonly_upvalue_owner: Some(handle.into_owned()),
            }
        }
        FAST_CALL_DIRECT_MUTABLE_UPVALUES => {
            let initialized_mutable_slots = if func.has_initialized_mutable_upvalues() {
                tpl.initialized_mutable_cells
            } else if tpl.initialized_mutable_cells != 0 {
                bytecode.link_direct_upvalue_write_capabilities(
                    &func.upvalues,
                    tpl.received_upvalue_mask,
                )
            } else {
                0
            };
            #[cfg(feature = "perf-counters")]
            crate::diagnostics::update(|c| {
                c.initialized_mutable_frame_routes +=
                    u64::from(initialized_mutable_slots.count_ones())
            });
            PreparedUpvalueState {
                local_upvalues: Box::default(),
                realm_binding_slots: 0,
                initialized_mutable_slots,
                direct_readonly_upvalue_owner: Some(handle.into_owned()),
            }
        }
        FAST_CALL_BOXED_MUTABLE_UPVALUES => {
            let mut local_upvalues =
                vec![None; usize::from(bytecode.reg_code.num_locals)].into_boxed_slice();
            for &(slot, idx) in &tpl.received_upvalues {
                local_upvalues[slot as usize] = Some(func.upvalues[idx as usize].clone());
            }
            let initialized_mutable_slots = bytecode.link_frame_write_capabilities(&local_upvalues);
            #[cfg(feature = "perf-counters")]
            crate::diagnostics::update(|c| {
                c.initialized_mutable_frame_routes +=
                    u64::from(initialized_mutable_slots.count_ones())
            });
            PreparedUpvalueState {
                local_upvalues,
                realm_binding_slots: func.realm_upvalue_slots & tpl.received_upvalue_mask,
                initialized_mutable_slots,
                direct_readonly_upvalue_owner: None,
            }
        }
        _ => unreachable!("verified fast call kind"),
    }
}

enum BorrowedCalleeAction {
    NotFast,
    Native(Function),
    JsLeaf {
        bytecode_rc: Rc<Bytecode>,
        realm_rc: crate::function::Realm,
        env_func: Option<Function>,
        upv: PreparedUpvalueState,
        non_full_creation: Option<(
            Rc<crate::context::CreationContext>,
            crate::context::OwnerKind,
            bool,
        )>,
    },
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
    let bytecode_rc = Rc::clone(func.bytecode.as_ref().expect("checked bytecode"));
    let tpl = bytecode_rc
        .direct_leaf_template()
        .expect("checked direct leaf template");
    let realm_rc = Rc::clone(func.creation_realm());
    let upv = prepare_upvalues(kind, CalleeHandle::Borrowed(func), &bytecode_rc, tpl);
    if tpl.needs_full_owner {
        BorrowedCalleeAction::JsLeaf {
            bytecode_rc,
            realm_rc,
            env_func: Some(func.clone()),
            upv,
            non_full_creation: None,
        }
    } else {
        BorrowedCalleeAction::JsLeaf {
            bytecode_rc,
            realm_rc,
            env_func: None,
            upv,
            non_full_creation: Some((
                func.creation_context().clone(),
                func.owner_kind,
                func.is_strict,
            )),
        }
    }
}

impl<'a, F: VmFrame<'a>> Vm<'a, '_, F> {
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
        if (self.current.fast_read_locals & arg_mask) != arg_mask {
            return Ok(None);
        }

        let effective_dst = if discard { NO_REG } else { dst };

        // Fast case 1: callee is an authoritative local in `self.current.regs` (zero `Function` Rc clone!).
        if callee_slot < 128 && (self.current.fast_read_locals & (1_u128 << callee_slot)) != 0 {
            let is_native = matches!(
                &self.current.regs[callee_slot as usize],
                Value::Function(f) if f.native_entry.is_some()
            );
            if is_native {
                let Value::Function(func) = self.current.regs[callee_slot as usize].clone() else {
                    unreachable!()
                };
                if self.try_fast_native_borrowed_args(
                    effective_dst,
                    &func,
                    arg0_slot,
                    arg1_slot,
                    argc,
                ) {
                    return Ok(Some(None));
                }
                return Ok(None);
            }

            let kind = {
                let Value::Function(func) = &self.current.regs[callee_slot as usize] else {
                    return Ok(None);
                };
                let Some(k) = fast_call_kind_if_admitted(func) else {
                    return Ok(None);
                };
                k
            };

            let (bytecode_rc, env, upv) = {
                let Value::Function(func) = &self.current.regs[callee_slot as usize] else {
                    unreachable!()
                };
                if let Err(overflow_error) = self
                    .runtime
                    .stack_policy
                    .try_push_js_frame(func.creation_realm())
                {
                    self.raise_in_current_frame(overflow_error)?;
                    return Ok(Some(None));
                }
                let bytecode_rc = Rc::clone(func.bytecode.as_ref().expect("checked bytecode"));
                let tpl = bytecode_rc
                    .direct_leaf_template()
                    .expect("checked direct leaf template");
                let env = crate::function::enter_fast_direct_leaf_activation(
                    func,
                    tpl.needs_full_owner,
                    tpl.uses_this,
                    Value::Undefined,
                    self.runtime,
                );
                let upv = prepare_upvalues(kind, CalleeHandle::Borrowed(func), &bytecode_rc, tpl);
                (bytecode_rc, env, upv)
            };

            let exit = self.finish_borrowed_leaf_frame(
                effective_dst,
                bytecode_rc,
                env,
                upv,
                arg0_slot,
                arg1_slot,
                argc,
            );
            return Ok(Some(Some(exit)));
        }

        // Fast case 2: callee is a direct received upvalue in `direct_readonly_upvalue_owner`.
        let action = if !self.current.direct_eval_with_stack && (callee_slot as usize) < 32 {
            let idx = self.current.bytecode.fast_received_index[callee_slot as usize];
            if idx != u8::MAX
                && let Some(owner) = &self.current.direct_readonly_upvalue_owner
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
    pub(super) fn try_fast_call_global(
        &mut self,
        dst: u16,
        cache: &GlobalBindingCache,
        arg0_slot: u16,
        arg1_slot: u16,
        argc: usize,
        discard: bool,
    ) -> Result<Option<Option<FrameExit>>, RuntimeError> {
        if !self.can_fast_read_global(cache) {
            return Ok(None);
        }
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
        if (self.current.fast_read_locals & arg_mask) != arg_mask {
            return Ok(None);
        }

        let Some(action) = cache.with_loaded_value(self.current.realm(), classify_borrowed_callee)
        else {
            return Ok(None);
        };
        let effective_dst = if discard { NO_REG } else { dst };
        self.execute_borrowed_callee_action(effective_dst, action, arg0_slot, arg1_slot, argc)
    }

    #[inline]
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
            BorrowedCalleeAction::JsLeaf {
                bytecode_rc,
                realm_rc,
                env_func,
                upv,
                non_full_creation,
            } => {
                if let Err(overflow_error) = self.runtime.stack_policy.try_push_js_frame(&realm_rc)
                {
                    drop(env_func);
                    drop(upv);
                    self.raise_in_current_frame(overflow_error)?;
                    return Ok(Some(None));
                }
                let tpl = bytecode_rc
                    .direct_leaf_template()
                    .expect("checked direct leaf template");
                let env = if let Some((creation, owner_kind, is_strict)) = non_full_creation {
                    crate::context::ActivationContext::for_call(
                        creation,
                        crate::context::LexicalCallContext::Inline(
                            crate::context::CallOwner::root(Value::Undefined, owner_kind),
                        ),
                        is_strict,
                    )
                } else {
                    let func = env_func.as_ref().expect("full owner func");
                    crate::function::enter_fast_direct_leaf_activation(
                        func,
                        true,
                        tpl.uses_this,
                        Value::Undefined,
                        self.runtime,
                    )
                };
                let exit = self.finish_borrowed_leaf_frame(
                    effective_dst,
                    bytecode_rc,
                    env,
                    upv,
                    arg0_slot,
                    arg1_slot,
                    argc,
                );
                Ok(Some(Some(exit)))
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    #[inline(always)]
    fn finish_borrowed_leaf_frame(
        &mut self,
        effective_dst: u16,
        bytecode_rc: Rc<Bytecode>,
        env: crate::context::ActivationContext,
        upv: PreparedUpvalueState,
        arg0_slot: u16,
        arg1_slot: u16,
        argc: usize,
    ) -> FrameExit {
        crate::diagnostics::count!(ordinary_call_attempts);
        crate::diagnostics::count!(direct_leaf_frames);
        let tpl = bytecode_rc
            .direct_leaf_template()
            .expect("checked direct leaf template");
        #[cfg(debug_assertions)]
        self.local_regs
            .set_poison(self.runtime.binding_debug.poisoning());
        let mut callee_regs = self.local_regs.take(usize::from(tpl.num_registers));
        let copy_count = argc.min(tpl.param_slots.len());
        if copy_count >= 1 {
            let val0 = clone_local_value(&self.current.regs[arg0_slot as usize]);
            let dst0 = if tpl.param_slots_are_identity {
                0
            } else {
                tpl.param_slots[0] as usize
            };
            store_slot(&mut callee_regs[dst0], val0);
        }
        if copy_count >= 2 {
            let val1 = clone_local_value(&self.current.regs[arg1_slot as usize]);
            let dst1 = if tpl.param_slots_are_identity {
                1
            } else {
                tpl.param_slots[1] as usize
            };
            store_slot(&mut callee_regs[dst1], val1);
        }

        let realm_binding_generation = env.realm().binding_cells().generation();
        let reference_hooks =
            !tpl.can_skip_references && !bytecode_rc.binding_plan.references.can_skip(&env);
        let local_init_mask = tpl.local_init_mask;
        let fast_read_locals = tpl.fast_read_locals;
        let fast_store_locals = tpl.fast_store_locals;
        let fast_assign_locals = tpl.fast_assign_locals;
        let authoritative_slots = tpl.base_authoritative_slots;
        let mut callee_frame = FrameState {
            slow_flags: 0,
            reference_hooks,
            stop_at_prologue: false,
            direct_eval_with_stack: false,
            active_reference_count: 0,
            binding_scope_raw: NO_BINDING_SCOPE,
            ip: 0,
            bytecode: FrameBytecode::Shared(bytecode_rc),
            pool: None,
            regs: callee_regs,
            local_init_mask,
            fast_read_locals,
            fast_store_locals,
            fast_assign_locals,
            local_upvalues: upv.local_upvalues,
            initialized_mutable_slots: upv.initialized_mutable_slots,
            direct_readonly_upvalue_owner: upv.direct_readonly_upvalue_owner,
            authoritative_slots,
            realm_binding_slots: upv.realm_binding_slots,
            realm_binding_generation,
            env,
            ext: None,
            cold: None,
        };
        if self.runtime.binding_debug.forcing() {
            let scope = callee_frame
                .bytecode
                .binding_plan
                .pc_scopes
                .first()
                .copied()
                .unwrap_or(crate::binding::ScopeId(0));
            callee_frame.force_binding_exposure(&self.runtime.binding_debug, scope);
        }
        callee_frame.verify_binding_authority(&self.runtime.binding_debug);

        crate::diagnostics::count!(same_vm_frame_entries);
        self.push_frame(
            F::from_callee_frame(callee_frame),
            FrameContinuation::PushResult { dst: effective_dst },
        );
        FrameExit::PushedFrame
    }

    pub(super) fn try_fast_direct_construct(
        &mut self,
        dst: u16,
        base: u16,
        argc: usize,
        discard: bool,
    ) -> Result<Option<Option<FrameExit>>, RuntimeError> {
        let (is_class, has_fields, kind) = {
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
            } else if !tpl.has_sloppy_global_fallback
                && func.upvalues.len() == tpl.received_upvalues.len()
            {
                if (func.realm_upvalue_slots & tpl.received_upvalue_mask) == 0 {
                    FAST_CALL_DIRECT_MUTABLE_UPVALUES
                } else {
                    FAST_CALL_BOXED_MUTABLE_UPVALUES
                }
            } else {
                return Ok(None);
            };
            (
                func.is_class_constructor,
                func.is_class_constructor && func.has_instance_elements(),
                upv_kind,
            )
        };

        let Some(receiver) = ({
            let Value::Function(func) = self.peek_reg(base) else {
                unreachable!()
            };
            func.direct_instance_receiver(self.current.env.realm().atoms())
        }) else {
            return Ok(None);
        };

        let Value::Function(func) = self.take_reg(base) else {
            unreachable!("verified direct construct function");
        };

        if has_fields {
            let elements = func.instance_elements();
            let init_res = crate::function::initialize_direct_instance_fields(
                &elements,
                &receiver,
                &mut self.context(),
            );
            if let Err(err) = init_res {
                let start = (base + 1) as usize;
                for slot in &mut self.current.regs[start..start + argc] {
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
            let start = (base + 1) as usize;
            for slot in &mut self.current.regs[start..start + argc] {
                store_slot(slot, Value::Undefined);
            }
            drop(func);
            self.raise_in_current_frame(overflow_error)?;
            return Ok(Some(None));
        }

        crate::diagnostics::count!(ordinary_call_attempts);
        crate::diagnostics::count!(direct_leaf_frames);

        let bytecode_rc = Rc::clone(func.bytecode.as_ref().expect("checked bytecode"));
        let tpl = bytecode_rc
            .direct_leaf_template()
            .expect("checked direct leaf template");

        #[cfg(debug_assertions)]
        self.local_regs
            .set_poison(self.runtime.binding_debug.poisoning());
        let mut callee_regs = self.local_regs.take(usize::from(tpl.num_registers));
        let copy_count = argc.min(tpl.param_slots.len());
        let start = (base + 1) as usize;
        {
            let caller_regs = &mut self.current.regs;
            if tpl.param_slots_are_identity {
                for (i, dst_slot) in callee_regs.iter_mut().take(copy_count).enumerate() {
                    let val = std::mem::replace(&mut caller_regs[start + i], Value::Undefined);
                    store_slot(dst_slot, val);
                }
            } else {
                for i in 0..copy_count {
                    let val = std::mem::replace(&mut caller_regs[start + i], Value::Undefined);
                    store_slot(&mut callee_regs[tpl.param_slots[i] as usize], val);
                }
            }
            for slot in &mut caller_regs[start + copy_count..start + argc] {
                store_slot(slot, Value::Undefined);
            }
        }

        let this_value = if tpl.uses_this {
            Value::Object(receiver.clone())
        } else {
            Value::Undefined
        };
        let env = crate::function::enter_fast_direct_leaf_activation(
            &func,
            tpl.needs_full_owner,
            tpl.uses_this,
            this_value,
            self.runtime,
        );
        let realm_binding_generation = env.realm().binding_cells().generation();
        let reference_hooks =
            !tpl.can_skip_references && !bytecode_rc.binding_plan.references.can_skip(&env);
        let local_init_mask = tpl.local_init_mask;
        let fast_read_locals = tpl.fast_read_locals;
        let fast_store_locals = tpl.fast_store_locals;
        let fast_assign_locals = tpl.fast_assign_locals;
        let authoritative_slots = tpl.base_authoritative_slots;
        let upv = prepare_upvalues(kind, CalleeHandle::Owned(func), &bytecode_rc, tpl);

        let mut callee_frame = FrameState {
            slow_flags: 0,
            reference_hooks,
            stop_at_prologue: false,
            direct_eval_with_stack: false,
            active_reference_count: 0,
            binding_scope_raw: NO_BINDING_SCOPE,
            ip: 0,
            bytecode: FrameBytecode::Shared(bytecode_rc),
            pool: None,
            regs: callee_regs,
            local_init_mask,
            fast_read_locals,
            fast_store_locals,
            fast_assign_locals,
            local_upvalues: upv.local_upvalues,
            initialized_mutable_slots: upv.initialized_mutable_slots,
            direct_readonly_upvalue_owner: upv.direct_readonly_upvalue_owner,
            authoritative_slots,
            realm_binding_slots: upv.realm_binding_slots,
            realm_binding_generation,
            env,
            ext: None,
            cold: None,
        };
        if self.runtime.binding_debug.forcing() {
            let scope = callee_frame
                .bytecode
                .binding_plan
                .pc_scopes
                .first()
                .copied()
                .unwrap_or(crate::binding::ScopeId(0));
            callee_frame.force_binding_exposure(&self.runtime.binding_debug, scope);
        }
        callee_frame.verify_binding_authority(&self.runtime.binding_debug);

        let effective_dst = if discard { NO_REG } else { dst };
        let continuation = if is_class {
            FrameContinuation::BaseClassConstruct {
                dst: effective_dst,
                instance: receiver,
            }
        } else {
            FrameContinuation::PlainConstruct {
                dst: effective_dst,
                instance: receiver,
            }
        };
        crate::diagnostics::count!(same_vm_frame_entries);
        self.push_frame(F::from_callee_frame(callee_frame), continuation);
        Ok(Some(Some(FrameExit::PushedFrame)))
    }
}
