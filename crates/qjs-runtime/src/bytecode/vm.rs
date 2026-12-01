//! Single register-bytecode VM: `Vm`, `FrameState`, and the dispatch loop.
//!
//! `Bytecode` lowers to verified `RegCode` at compile time, and synchronous
//! JS->JS calls push `SuspendedFrame` activations onto `Vm::callers` so pure
//! JS recursion uses O(1) Rust stack space.

use super::DirectCallSlots;
use super::frame_program::{FrameBytecode, FrameProgramView};
use super::frame_stack::FrameExit;
use super::ir::{Bytecode, NamedPropertyCache};
use super::reg_code::{
    NO_REG, RegInst, RegOp, decode_binary_op, decode_unary_op, decode_update_op,
};
use super::vm_props::{
    array_index_from_number, array_index_from_string, get_property, get_property_key,
};
use super::vm_result::{Completion, FunctionBytecodeResult, ResumeMode};
use super::vm_set::set_property_key;
use super::vm_try::TryFrame;
use crate::{
    Function, ObjectRef, PropertyKey, RuntimeError, Value,
    function::{BindingCell, Realm},
    is_truthy,
    property::try_to_property_key_without_coercion,
    to_property_key_value,
    value::OwnDataPropertyWrite,
};
use std::{
    cell::RefCell,
    ops::{Deref, DerefMut},
};

mod general_ops;
mod inline_data;
mod prop_ops;
mod rare_ops;

pub(super) fn eval_bytecode(bytecode: &Bytecode) -> Result<Value, RuntimeError> {
    let (mut runtime, activation) = crate::context::HostRoot::script().into_parts();
    let stack_policy = std::rc::Rc::clone(&runtime.stack_policy);
    let _host = stack_policy.enter_host();
    let mut vm = Vm::new(bytecode, &mut runtime, activation)?;
    let value = vm.run()?;
    vm.drain_promise_jobs()?;
    Ok(value)
}

pub(super) fn eval_bytecode_in_realm(
    bytecode: &Bytecode,
    realm: &crate::function::Realm,
    runtime: &mut crate::context::RuntimeServices,
    module_host: Option<crate::module::ModuleHostRef>,
) -> Result<Value, RuntimeError> {
    let stack_policy = std::rc::Rc::clone(&runtime.stack_policy);
    let _host = stack_policy.enter_host();
    let mut activation = crate::context::ActivationContext::new(
        crate::context::CreationContext::root(realm.clone()),
        crate::context::ExecutionMode::Script,
    );
    if let Some(host) = module_host {
        activation.set_module_host(host);
    }
    let mut vm = Vm::new(bytecode, runtime, activation)?;
    let value = vm.run()?;
    vm.drain_promise_jobs()?;
    Ok(value)
}

#[allow(clippy::too_many_arguments)]
pub(super) fn eval_function_bytecode(
    bytecode: &Bytecode,
    env: crate::context::ActivationContext,
    runtime: &mut crate::context::RuntimeServices,
    upvalues: Vec<BindingCell>,
    with_stack: Vec<Value>,
    persist_global_lexicals: bool,
    call_inputs: Option<crate::function::CallInputs<'_>>,
) -> FunctionBytecodeResult {
    let _ = persist_global_lexicals;
    let mut vm = Vm::with_frame_bytecode(
        FrameBytecode::Borrowed(bytecode),
        runtime,
        env,
        upvalues,
        with_stack,
        None,
        call_inputs,
    );
    vm.direct_eval_with_stack = false;
    let value = vm.run();
    let bound_this = vm.env.derived_this_cell().and_then(|cell| cell.read().ok());
    FunctionBytecodeResult { value, bound_this }
}

pub(super) fn eval_call_bytecode(
    bytecode: &Bytecode,
    env: crate::context::ActivationContext,
    runtime: &mut crate::context::RuntimeServices,
    upvalues: Vec<BindingCell>,
    with_stack: Vec<Value>,
    call_inputs: Option<crate::function::CallInputs<'_>>,
) -> Result<Value, RuntimeError> {
    let mut vm = Vm::with_frame_bytecode(
        FrameBytecode::Borrowed(bytecode),
        runtime,
        env,
        upvalues,
        with_stack,
        None,
        call_inputs,
    );
    vm.direct_eval_with_stack = false;
    vm.run()
}

#[inline(always)]
pub(super) fn eval_direct_call_bytecode(
    bytecode: &Bytecode,
    env: &mut Option<crate::context::ActivationContext>,
    runtime: &mut crate::context::RuntimeServices,
    slots: &mut Option<DirectCallSlots<'_>>,
) -> Result<Value, RuntimeError> {
    eval_direct_call_fallback(bytecode, env, runtime, slots)
}

#[inline(never)]
fn eval_direct_call_fallback(
    bytecode: &Bytecode,
    entry: &mut Option<crate::context::ActivationContext>,
    runtime: &mut crate::context::RuntimeServices,
    slots: &mut Option<DirectCallSlots<'_>>,
) -> Result<Value, RuntimeError> {
    let env = entry.take().expect("prepared callee activation");
    let direct_call_slots = slots.take().expect("prepared positional inputs");
    let mut vm = Vm::new_with_globals_upvalues_with_stack_and_direct_call_slots(
        bytecode,
        runtime,
        env,
        Vec::new(),
        Vec::new(),
        Some(direct_call_slots),
    );
    vm.run()
}

pub(super) const SLOW_SCOPES: u8 = 1;
pub(super) const SLOW_AUTHORITY: u8 = 1 << 1;
pub(super) const NO_BINDING_SCOPE: u16 = u16::MAX;

#[derive(Default)]
pub(super) struct ExtendedFrameState {
    pub(super) scope_instances: RefCell<Option<Box<super::vm_scopes::ScopeInstances>>>,
    pub(super) local_init_extra: Box<[bool]>,
    pub(super) upvalues: Box<[BindingCell]>,
}

pub(super) struct FrameState<'a> {
    pub(super) slow_flags: u8,
    pub(super) reference_hooks: bool,
    pub(super) stop_at_prologue: bool,
    pub(super) direct_eval_with_stack: bool,
    pub(super) active_reference_count: u16,
    pub(super) binding_scope_raw: u16,
    pub(super) ip: usize,
    pub(super) bytecode: FrameBytecode<'a>,
    pub(super) pool: Option<std::rc::Rc<super::frame_pool::GeneralPool>>,
    pub(super) regs: Vec<Value>,
    pub(super) local_init_mask: u128,
    pub(super) fast_read_locals: u128,
    pub(super) fast_store_locals: u128,
    pub(super) fast_assign_locals: u128,
    pub(super) local_upvalues: Box<[Option<BindingCell>]>,
    pub(super) initialized_mutable_slots: u128,
    pub(super) direct_readonly_upvalue_owner: Option<Function>,
    pub(super) authoritative_slots: u128,
    pub(super) realm_binding_slots: u128,
    pub(super) realm_binding_generation: u64,
    pub(super) env: crate::context::ActivationContext,
    pub(super) ext: Option<Box<ExtendedFrameState>>,
    pub(super) cold: Option<Box<ColdFrame>>,
}

#[derive(Default)]
pub(super) struct ColdFrame {
    pub(super) class_regions: Vec<super::vm_class_region::ClassKeyContinuation>,
    pub(super) active_reference_lifetimes: Vec<usize>,
    pub(super) resolved_bindings: Vec<Option<crate::binding::ResolvedReference>>,
    pub(super) sloppy_global_names: Vec<String>,
    pub(super) try_stack: Vec<TryFrame>,
    pub(super) finally_stack: Vec<super::vm_try::FinallyFrame>,
    pub(super) pending_abrupt: Option<super::vm_try::PendingAbrupt>,
    pub(super) resume_mode: Option<ResumeMode>,
    pub(super) resume_dst: u16,
    pub(super) with_stack: Vec<Value>,
    pub(super) disposable_scopes: Vec<super::vm_dispose::DisposableScope>,
}

impl ColdFrame {
    pub(super) fn retained_bytes(&self) -> usize {
        size_of::<Self>()
            .saturating_add(
                self.class_regions.capacity()
                    * size_of::<super::vm_class_region::ClassKeyContinuation>(),
            )
            .saturating_add(self.active_reference_lifetimes.capacity() * size_of::<usize>())
            .saturating_add(
                self.resolved_bindings.capacity()
                    * size_of::<Option<crate::binding::ResolvedReference>>(),
            )
            .saturating_add(self.sloppy_global_names.capacity() * size_of::<String>())
            .saturating_add(self.try_stack.capacity() * size_of::<TryFrame>())
            .saturating_add(
                self.finally_stack.capacity() * size_of::<super::vm_try::FinallyFrame>(),
            )
            .saturating_add(self.with_stack.capacity() * size_of::<Value>())
            .saturating_add(
                self.disposable_scopes.capacity() * size_of::<super::vm_dispose::DisposableScope>(),
            )
    }

    pub(super) fn reset(&mut self) {
        self.class_regions.clear();
        self.resolved_bindings.clear();
        self.active_reference_lifetimes.clear();
        self.sloppy_global_names.clear();
        self.try_stack.clear();
        self.finally_stack.clear();
        self.pending_abrupt = None;
        self.resume_mode = None;
        self.resume_dst = 0;
        self.with_stack.clear();
        self.disposable_scopes.clear();
    }
}

impl<'a> FrameState<'a> {
    #[inline(always)]
    pub(super) fn realm(&self) -> &Realm {
        self.env.realm()
    }

    #[inline(always)]
    pub(super) fn has_binding_scope(&self) -> bool {
        self.binding_scope_raw != NO_BINDING_SCOPE
    }

    #[inline(always)]
    pub(super) fn binding_scope(&self) -> Option<crate::binding::ScopeId> {
        (self.binding_scope_raw != NO_BINDING_SCOPE)
            .then_some(crate::binding::ScopeId(self.binding_scope_raw as usize))
    }

    #[inline(always)]
    pub(super) fn set_binding_scope(&mut self, scope: Option<crate::binding::ScopeId>) {
        self.binding_scope_raw = scope.map_or(NO_BINDING_SCOPE, |s| {
            u16::try_from(s.0).expect("scope id fits in u16")
        });
    }

    #[inline(always)]
    pub(super) fn indexed_cell_slots(&self) -> u128 {
        if self.env.has_global_binding_root() {
            0
        } else {
            self.bytecode.binding_plan.indexed_cells
        }
    }

    #[inline(always)]
    pub(super) fn direct_readonly_upvalue_slots(&self) -> u128 {
        if self.direct_readonly_upvalue_owner.is_some() {
            self.bytecode.direct_leaf_template().map_or_else(
                || {
                    self.bytecode
                        .direct_readonly_received_upvalue_slots()
                        .unwrap_or(0)
                },
                |tpl| tpl.received_upvalue_mask,
            )
        } else {
            0
        }
    }

    #[inline(always)]
    pub(super) fn local_init_extra(&self) -> &[bool] {
        self.ext.as_deref().map_or(&[], |ext| &ext.local_init_extra)
    }

    #[inline(always)]
    pub(super) fn local_init_extra_mut(&mut self) -> &mut [bool] {
        self.ext
            .as_deref_mut()
            .map_or(&mut [], |ext| &mut ext.local_init_extra)
    }

    #[inline(always)]
    pub(super) fn upvalues(&self) -> &[BindingCell] {
        self.ext.as_deref().map_or(&[], |ext| &ext.upvalues)
    }

    #[inline]
    pub(super) fn ext_mut(&mut self) -> &mut ExtendedFrameState {
        self.ext.get_or_insert_with(Box::default)
    }

    #[inline]
    pub(super) fn cold(&self) -> Option<&ColdFrame> {
        self.cold.as_deref()
    }

    #[inline]
    pub(super) fn cold_mut(&mut self) -> &mut ColdFrame {
        if self.cold.is_none() {
            self.materialize_cold();
        }
        self.cold
            .as_deref_mut()
            .unwrap_or_else(|| unreachable!("cold frame was just materialized"))
    }

    #[cold]
    #[inline(never)]
    fn materialize_cold(&mut self) {
        self.cold = Some(
            self.pool
                .as_ref()
                .map_or_else(Box::default, |pool| pool.take_cold()),
        );
    }

    #[inline]
    pub(super) fn with_stack(&self) -> &[Value] {
        self.cold
            .as_deref()
            .map_or(&[], |cold| cold.with_stack.as_slice())
    }

    #[inline]
    pub(super) fn sloppy_global_names(&self) -> &[String] {
        self.cold
            .as_deref()
            .map_or(&[], |cold| cold.sloppy_global_names.as_slice())
    }

    #[inline]
    pub(super) fn try_stack_is_empty(&self) -> bool {
        self.cold
            .as_deref()
            .is_none_or(|cold| cold.try_stack.is_empty())
    }

    #[inline]
    pub(super) fn take_resume_mode(&mut self) -> Option<ResumeMode> {
        self.cold
            .as_deref_mut()
            .and_then(|cold| cold.resume_mode.take())
    }

    #[inline(always)]
    pub(super) fn num_locals(&self) -> usize {
        usize::from(self.bytecode.reg_code.num_locals)
    }

    #[inline(always)]
    pub(super) fn slot_is_authoritative(&self, slot: usize) -> bool {
        slot < u128::BITS as usize && self.authoritative_slots & (1_u128 << slot) != 0
    }

    #[inline(always)]
    pub(super) fn recompute_fast_local_masks(&mut self) {
        let auth = self.authoritative_slots;
        let init = self.local_init_mask;
        let mutable = self.bytecode.mutable_mask();
        self.fast_store_locals = auth & mutable;
        if self.direct_eval_with_stack {
            self.fast_read_locals = 0;
            self.fast_assign_locals = 0;
        } else {
            self.fast_read_locals = auth & init;
            self.fast_assign_locals = auth & mutable & init;
        }
    }

    #[inline(always)]
    pub(super) fn is_local_initialized(&self, slot: usize) -> bool {
        if slot < 128 {
            (self.local_init_mask & (1_u128 << slot)) != 0
        } else {
            self.local_init_extra()
                .get(slot - 128)
                .copied()
                .unwrap_or(false)
        }
    }

    #[inline(always)]
    pub(super) fn get_local(&self, slot: usize) -> Option<&Value> {
        if slot < self.num_locals() && self.is_local_initialized(slot) {
            self.regs.get(slot)
        } else {
            None
        }
    }

    #[inline(always)]
    pub(super) fn get_local_mut(&mut self, slot: usize) -> Option<&mut Value> {
        if slot < self.num_locals() && self.is_local_initialized(slot) {
            self.regs.get_mut(slot)
        } else {
            None
        }
    }

    #[inline]
    pub(super) fn set_local(&mut self, slot: usize, value: Value) {
        debug_assert!(slot < self.num_locals());
        super::frame_bank::store_slot(&mut self.regs[slot], value);
        if slot < 128 {
            let bit = 1_u128 << slot;
            if (self.local_init_mask & bit) == 0 {
                self.local_init_mask |= bit;
                self.recompute_fast_local_masks();
            }
        } else {
            self.local_init_extra_mut()[slot - 128] = true;
        }
    }

    #[inline]
    pub(super) fn set_local_opt(&mut self, slot: usize, value: Option<Value>) {
        match value {
            Some(value) => self.set_local(slot, value),
            None => self.clear_local_slot(slot),
        }
    }

    #[inline]
    pub(super) fn clear_local_slot(&mut self, slot: usize) {
        debug_assert!(slot < self.num_locals());
        super::frame_bank::store_slot(&mut self.regs[slot], Value::Undefined);
        if slot < 128 {
            let bit = 1_u128 << slot;
            if (self.local_init_mask & bit) != 0 {
                self.local_init_mask &= !bit;
                self.recompute_fast_local_masks();
            }
        } else if let Some(flag) = self.local_init_extra_mut().get_mut(slot - 128) {
            *flag = false;
        }
    }

    #[inline]
    pub(super) fn take_local_slot(&mut self, slot: usize) -> Option<Value> {
        if slot < self.num_locals() && self.is_local_initialized(slot) {
            let value = std::mem::replace(&mut self.regs[slot], Value::Undefined);
            if slot < 128 {
                self.local_init_mask &= !(1_u128 << slot);
                self.recompute_fast_local_masks();
            } else if let Some(flag) = self.local_init_extra_mut().get_mut(slot - 128) {
                *flag = false;
            }
            Some(value)
        } else {
            None
        }
    }

    #[inline(always)]
    pub(super) fn take_reg(&mut self, reg: u16) -> Value {
        std::mem::replace(&mut self.regs[reg as usize], Value::Undefined)
    }

    #[inline(always)]
    pub(super) fn peek_reg(&self, reg: u16) -> &Value {
        &self.regs[reg as usize]
    }

    #[inline(always)]
    pub(super) fn write_reg(&mut self, reg: u16, value: Value) {
        super::frame_bank::store_slot(&mut self.regs[reg as usize], value);
    }

    #[inline]
    pub(super) fn clear_regs_from(&mut self, start_reg: usize) {
        if let Some(slice) = self.regs.get_mut(start_reg..) {
            for slot in slice {
                super::frame_bank::store_slot(slot, Value::Undefined);
            }
        }
    }

    #[inline]
    pub(super) fn clear_temp_regs(&mut self) {
        let nl = self.num_locals();
        self.clear_regs_from(nl);
    }
}

pub(super) use super::frame_owner::{InlineFrame, VmFrame};

pub(super) struct Vm<'a, 's, F: VmFrame<'a> = InlineFrame<'a>> {
    pub(super) runtime: &'s mut crate::context::RuntimeServices,
    pub(super) current: F,
    pub(super) frame_lifetime: std::marker::PhantomData<&'a ()>,
    pub(super) callers: Vec<super::frame_stack::SuspendedFrame<F>>,
    pub(super) pending_frame_entry: Option<(F, super::frame_stack::FrameContinuation)>,
    pub(super) local_regs: super::frame_pool::LocalRegPool,
}

impl<'a, 's, F: VmFrame<'a>> Vm<'a, 's, F> {
    pub(super) fn reset_segment(&mut self) {
        self.current.slow_flags = 0;
    }

    pub(super) fn into_frame(self) -> F {
        self.current
    }
}

impl<'a, 's, F: VmFrame<'a>> Deref for Vm<'a, 's, F> {
    type Target = FrameState<'a>;

    fn deref(&self) -> &Self::Target {
        &self.current
    }
}

impl<'a, F: VmFrame<'a>> DerefMut for Vm<'a, '_, F> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        &mut self.current
    }
}

impl<'a, 's, F: VmFrame<'a>> Vm<'a, 's, F> {
    pub(super) fn coerce_property_key(
        &mut self,
        value: Value,
    ) -> Result<PropertyKey, RuntimeError> {
        let value = match try_to_property_key_without_coercion(value) {
            Ok(key) => return Ok(key),
            Err(value) => value,
        };
        let mut key_env = self.context();
        to_property_key_value(value, &mut key_env)
    }

    pub(super) fn run(&mut self) -> Result<Value, RuntimeError> {
        if let Completion::Return(value) = self.run_completion()? {
            return Ok(value);
        }
        Err(RuntimeError {
            thrown: None,
            message: "yield evaluated outside a generator body".to_owned(),
        })
    }

    #[inline(never)]
    pub(super) fn run_current_activation(&mut self) -> Result<FrameExit, RuntimeError> {
        self.current.slow_flags = 0;
        if self.current.has_binding_scope() || self.current.reference_hooks {
            self.dispatch::<true>()
        } else {
            self.dispatch::<false>()
        }
    }

    #[inline(never)]
    fn dispatch<const SLOW: bool>(&mut self) -> Result<FrameExit, RuntimeError> {
        'frame: loop {
            self.current.slow_flags = 0;
            if (self.current.has_binding_scope() || self.current.reference_hooks) != SLOW {
                return Ok(FrameExit::SwitchMode);
            }
            self.verify_binding_authority();
            let owner = self.current.bytecode.clone();
            let authority_at_entry = self.current.authoritative_slots;
            let program = FrameProgramView::new(&owner);
            let code: &[RegInst] = program.insts;
            let reg_code = program.reg_code;
            let constants: &[Value] = &program.bytecode.constants;
            let mut pc = self.current.ip;
            'dispatch: loop {
                #[cfg(debug_assertions)]
                self.verify_dispatch_interval::<SLOW>(authority_at_entry, pc, code);
                let Some(&inst) = code.get(pc) else {
                    self.current.ip = pc;
                    return Err(RuntimeError {
                        thrown: None,
                        message: "bytecode instruction pointer out of bounds".to_owned(),
                    });
                };
                pc += 1;
                #[cfg(feature = "perf-counters")]
                crate::diagnostics::update(|c| c.executed_ops += 1);
                'out_of_line: {
                    match inst.op {
                        RegOp::BindingBoundary => {
                            crate::diagnostics::count!(binding_boundary_events);
                            crate::diagnostics::count!(dispatched_general_ops);
                            if SLOW {
                                if !self.current.has_binding_scope()
                                    && self.current.active_reference_count == 0
                                    && ((inst.flags & 2) == 0
                                        || program
                                            .bytecode
                                            .binding_plan
                                            .references
                                            .try_elide_event_inline(
                                                inst.imm as usize,
                                                &self.current.env,
                                            ))
                                {
                                    continue 'dispatch;
                                }
                                self.current.ip = pc;
                                let cleanup = (inst.flags & 1) != 0;
                                let event = ((inst.flags & 2) != 0).then_some(inst.imm as usize);
                                if let Some(exit) = self.run_binding_boundary(
                                    &program,
                                    event,
                                    cleanup,
                                    authority_at_entry,
                                )? {
                                    return Ok(exit);
                                }
                                pc = self.current.ip;
                            }
                            continue 'dispatch;
                        }
                        RegOp::LoadConst => {
                            crate::diagnostics::count!(dispatched_load_const_ops);
                            let index = inst.imm as usize;
                            if self.try_constant(constants, inst.a, index) {
                                continue 'dispatch;
                            }
                        }
                        RegOp::Dup => {
                            crate::diagnostics::count!(dispatched_stack_ops);
                            self.inline_dup(inst.a, inst.b);
                            continue 'dispatch;
                        }
                        RegOp::ClearReg => {
                            crate::diagnostics::count!(dispatched_stack_ops);
                            self.current.write_reg(inst.a, Value::Undefined);
                            continue 'dispatch;
                        }
                        RegOp::ClearLocal => {
                            crate::diagnostics::count!(dispatched_general_ops);
                            self.current.ip = pc;
                            self.op_clear_local(inst.a as usize)?;
                            pc = self.current.ip;
                            break 'out_of_line;
                        }
                        RegOp::LoadLocal => {
                            crate::diagnostics::count!(dispatched_local_binding_ops);
                            crate::diagnostics::count!(dispatched_load_local_ops);
                            let slot = inst.b as usize;
                            if self.try_private_load(inst.a, slot) {
                                continue 'dispatch;
                            }
                            self.current.ip = pc;
                            self.op_load_local(inst.a, slot)?;
                            pc = self.current.ip;
                            break 'out_of_line;
                        }
                        RegOp::StoreLocal => {
                            crate::diagnostics::count!(dispatched_local_binding_ops);
                            crate::diagnostics::count!(dispatched_store_local_ops);
                            let slot = inst.a as usize;
                            if self.try_private_store(slot, inst.b, false) {
                                continue 'dispatch;
                            }
                            self.current.ip = pc;
                            self.op_store_local(slot, inst.b)?;
                            pc = self.current.ip;
                            break 'out_of_line;
                        }
                        RegOp::AssignLocal => {
                            crate::diagnostics::count!(dispatched_local_binding_ops);
                            crate::diagnostics::count!(dispatched_assign_local_ops);
                            let slot = inst.a as usize;
                            if self.try_private_store(slot, inst.b, true) {
                                continue 'dispatch;
                            }
                            self.current.ip = pc;
                            self.op_assign_local(slot, inst.b)?;
                            pc = self.current.ip;
                            break 'out_of_line;
                        }
                        RegOp::StoreConstLocal => {
                            crate::diagnostics::count!(dispatched_local_binding_ops);
                            let assign = inst.flags != 0;
                            if assign {
                                crate::diagnostics::count!(dispatched_assign_local_ops);
                            } else {
                                crate::diagnostics::count!(dispatched_store_local_ops);
                            }
                            let slot = inst.a as usize;
                            let const_idx = inst.imm as usize;
                            if self.try_store_const_local(constants, slot, const_idx, assign) {
                                continue 'dispatch;
                            }
                            self.current.ip = pc;
                            self.op_store_const_local(constants, slot, const_idx, assign)?;
                            pc = self.current.ip;
                            break 'out_of_line;
                        }
                        RegOp::LoadThis => {
                            crate::diagnostics::count!(dispatched_global_binding_ops);
                            if !self.current.direct_eval_with_stack
                                && let Some(receiver) = self.current.env.initialized_receiver()
                            {
                                let value =
                                    crate::bytecode::vm_bindings::clone_local_value(receiver);
                                self.current.write_reg(inst.a, value);
                                continue 'dispatch;
                            }
                            self.current.ip = pc;
                            self.op_load_this(inst.a)?;
                            pc = self.current.ip;
                            break 'out_of_line;
                        }
                        RegOp::LoadGlobal => {
                            crate::diagnostics::count!(dispatched_global_binding_ops);
                            let idx = inst.imm as usize;
                            if self.try_fast_load_global(inst.a, &reg_code.global_caches[idx]) {
                                continue 'dispatch;
                            }
                            self.current.ip = pc;
                            self.op_load_global(
                                inst.a,
                                &reg_code.strings[idx],
                                &reg_code.global_caches[idx],
                            )?;
                            pc = self.current.ip;
                            break 'out_of_line;
                        }
                        RegOp::StoreGlobalStrict => {
                            crate::diagnostics::count!(dispatched_global_binding_ops);
                            let idx = inst.imm as usize;
                            if self
                                .try_fast_store_global_strict(inst.a, &reg_code.global_caches[idx])
                            {
                                continue 'dispatch;
                            }
                            self.current.ip = pc;
                            self.op_store_global_strict(
                                inst.a,
                                &reg_code.strings[idx],
                                &reg_code.global_caches[idx],
                            )?;
                            pc = self.current.ip;
                            break 'out_of_line;
                        }
                        RegOp::StoreGlobalSloppy => {
                            crate::diagnostics::count!(dispatched_global_binding_ops);
                            let idx = inst.imm as usize;
                            if self.try_fast_store_global_sloppy(
                                inst.b,
                                inst.a,
                                &reg_code.global_caches[idx],
                            ) {
                                continue 'dispatch;
                            }
                            self.current.ip = pc;
                            self.op_store_global_sloppy(
                                inst.b as usize,
                                inst.a,
                                &reg_code.strings[idx],
                                &reg_code.global_caches[idx],
                            )?;
                            pc = self.current.ip;
                            break 'out_of_line;
                        }
                        RegOp::StoreLocalOrGlobalSloppy => {
                            crate::diagnostics::count!(dispatched_global_binding_ops);
                            let idx = inst.imm as usize;
                            if self.try_fast_store_local_or_global_sloppy(
                                inst.b,
                                inst.a,
                                &reg_code.global_caches[idx],
                            ) {
                                continue 'dispatch;
                            }
                            self.current.ip = pc;
                            self.op_store_local_or_global_sloppy(
                                inst.b as usize,
                                inst.a,
                                &reg_code.strings[idx],
                                &reg_code.global_caches[idx],
                            )?;
                            pc = self.current.ip;
                            break 'out_of_line;
                        }
                        RegOp::UpdateGlobal => {
                            crate::diagnostics::count!(dispatched_global_binding_ops);
                            crate::diagnostics::count!(dispatched_numeric_ops);
                            let idx = inst.imm as usize;
                            let op = decode_update_op(inst.flags & 0x03);
                            let kind = inst.flags >> 2;
                            if self.try_fast_update_global(
                                kind,
                                inst.b,
                                op,
                                &reg_code.global_caches[idx],
                            ) {
                                continue 'dispatch;
                            }
                            self.current.ip = pc;
                            self.op_update_global(
                                kind,
                                inst.b as usize,
                                op,
                                &reg_code.strings[idx],
                                &reg_code.global_caches[idx],
                            )?;
                            pc = self.current.ip;
                            break 'out_of_line;
                        }
                        RegOp::GetPropNamed => {
                            crate::diagnostics::count!(dispatched_named_property_ops);
                            crate::diagnostics::count!(named_property_reads);
                            let site = &reg_code.named_get_sites[inst.imm as usize];
                            if self.try_fast_get_named(inst.a, inst.b, site) {
                                continue 'dispatch;
                            }
                            self.current.ip = pc;
                            self.op_get_prop_named(program.bytecode, inst.a, inst.b, site)?;
                            pc = self.current.ip;
                            break 'out_of_line;
                        }
                        RegOp::GetThisPropNamed => {
                            crate::diagnostics::count!(dispatched_named_property_ops);
                            crate::diagnostics::count!(named_property_reads);
                            let site = &reg_code.named_get_sites[inst.imm as usize];
                            if self.try_fast_get_this_named(inst.a, site) {
                                continue 'dispatch;
                            }
                            self.current.ip = pc;
                            self.op_get_this_prop_named(program.bytecode, inst.a, site)?;
                            pc = self.current.ip;
                            break 'out_of_line;
                        }
                        RegOp::GetThisMethodNamed => {
                            crate::diagnostics::count!(dispatched_named_property_ops);
                            crate::diagnostics::count!(named_property_reads);
                            let site = &reg_code.named_get_sites[inst.imm as usize];
                            if self.try_fast_get_this_method_named(inst.a, site) {
                                continue 'dispatch;
                            }
                            self.current.ip = pc;
                            self.op_get_this_method_named(program.bytecode, inst.a, site)?;
                            pc = self.current.ip;
                            break 'out_of_line;
                        }
                        RegOp::GetMethodNamed => {
                            crate::diagnostics::count!(dispatched_named_property_ops);
                            crate::diagnostics::count!(named_property_reads);
                            let site = &reg_code.named_get_sites[inst.imm as usize];
                            if self.try_fast_get_method_named(inst.a, inst.b, inst.c, site) {
                                continue 'dispatch;
                            }
                            self.current.ip = pc;
                            self.op_get_method_named(
                                program.bytecode,
                                inst.a,
                                inst.b,
                                inst.c,
                                site,
                            )?;
                            pc = self.current.ip;
                            break 'out_of_line;
                        }
                        RegOp::SetPropNamed => {
                            crate::diagnostics::count!(dispatched_named_property_ops);
                            crate::diagnostics::count!(named_property_writes);
                            let site = &reg_code.named_set_sites[inst.imm as usize];
                            if self.try_fast_set_named(inst.a, inst.b, inst.c, site, inst.flags) {
                                continue 'dispatch;
                            }
                            self.current.ip = pc;
                            self.op_set_prop_named(
                                program.bytecode,
                                inst.a,
                                inst.b,
                                inst.c,
                                &site.key,
                                site.name,
                                site.cache.as_ref(),
                                inst.flags,
                            )?;
                            pc = self.current.ip;
                            break 'out_of_line;
                        }
                        RegOp::GetPropIndex => {
                            crate::diagnostics::count!(dispatched_computed_property_ops);
                            crate::diagnostics::count!(computed_property_reads);
                            let index = inst.imm as usize;
                            if self.try_fast_get_index(inst.a, inst.b, inst.c, index) {
                                continue 'dispatch;
                            }
                            self.current.ip = pc;
                            self.op_get_prop_index(inst.a, inst.b, inst.c, index)?;
                            pc = self.current.ip;
                            break 'out_of_line;
                        }
                        RegOp::GetProp => {
                            crate::diagnostics::count!(dispatched_computed_property_ops);
                            crate::diagnostics::count!(computed_property_reads);
                            if self.try_fast_get_prop(inst.a, inst.b, inst.c, inst.flags) {
                                continue 'dispatch;
                            }
                            self.current.ip = pc;
                            self.op_get_prop(inst.a, inst.b, inst.c, inst.flags)?;
                            pc = self.current.ip;
                            break 'out_of_line;
                        }
                        RegOp::SetProp => {
                            crate::diagnostics::count!(dispatched_computed_property_ops);
                            crate::diagnostics::count!(computed_property_writes);
                            if self.try_fast_set_prop(inst.a, inst.b, inst.c, inst.imm, inst.flags)
                            {
                                continue 'dispatch;
                            }
                            self.current.ip = pc;
                            self.op_set_prop(inst.a, inst.b, inst.c, inst.imm, inst.flags)?;
                            pc = self.current.ip;
                            break 'out_of_line;
                        }
                        RegOp::SetPropIndex => {
                            crate::diagnostics::count!(dispatched_computed_property_ops);
                            crate::diagnostics::count!(computed_property_writes);
                            let discard = (inst.flags & 0x80) != 0;
                            let index = inst.imm as usize;
                            if self.try_fast_set_index(inst.a, inst.b, inst.c, index, discard) {
                                continue 'dispatch;
                            }
                            self.current.ip = pc;
                            self.op_set_prop_index(
                                inst.a,
                                inst.b,
                                inst.c,
                                index,
                                (inst.flags & 0x01) != 0,
                                discard,
                            )?;
                            pc = self.current.ip;
                            break 'out_of_line;
                        }
                        RegOp::Call => {
                            crate::diagnostics::count!(dispatched_call_construct_ops);
                            let argc = inst.imm as usize;
                            let discard = (inst.flags & 0x40) != 0;
                            let eff_dst = if discard { NO_REG } else { inst.a };
                            if matches!(
                                self.current.peek_reg(inst.b),
                                Value::Function(f) if f.native_entry.is_some()
                            ) && self.try_fast_native_slice_call(
                                eff_dst,
                                None,
                                inst.b,
                                inst.b + 1,
                                argc,
                            ) {
                                continue 'dispatch;
                            }
                            self.current.ip = pc;
                            if let Some(exit) =
                                self.call_with_discard(inst.a, inst.b, argc, discard)?
                            {
                                if matches!(exit, FrameExit::PushedFrame) {
                                    continue 'frame;
                                }
                                return Ok(exit);
                            }
                            pc = self.current.ip;
                            if !SLOW && self.current.slow_flags == 0 {
                                continue 'dispatch;
                            }
                            break 'out_of_line;
                        }
                        RegOp::CallLocal => {
                            crate::diagnostics::count!(dispatched_call_construct_ops);
                            let argc = (inst.flags & 0x03) as usize;
                            let discard = (inst.flags & 0x40) != 0;
                            self.current.ip = pc;
                            match self.try_fast_call_local(
                                inst.a,
                                inst.b,
                                inst.c,
                                inst.imm as u16,
                                argc,
                                discard,
                            )? {
                                Some(Some(FrameExit::PushedFrame)) => continue 'frame,
                                Some(Some(exit)) => return Ok(exit),
                                Some(None) => {
                                    pc = self.current.ip;
                                    if !SLOW && self.current.slow_flags == 0 {
                                        continue 'dispatch;
                                    }
                                    break 'out_of_line;
                                }
                                None => {}
                            }
                            if let Some(exit) = self.op_call_local(
                                inst.a,
                                inst.b,
                                inst.c,
                                inst.imm as u16,
                                argc,
                                discard,
                            )? {
                                if matches!(exit, FrameExit::PushedFrame) {
                                    continue 'frame;
                                }
                                return Ok(exit);
                            }
                            pc = self.current.ip;
                            if !SLOW && self.current.slow_flags == 0 {
                                continue 'dispatch;
                            }
                            break 'out_of_line;
                        }
                        RegOp::CallGlobal => {
                            crate::diagnostics::count!(dispatched_call_construct_ops);
                            let argc = (inst.flags & 0x03) as usize;
                            let discard = (inst.flags & 0x40) != 0;
                            let str_idx = inst.imm as usize;
                            let cache = &reg_code.global_caches[str_idx];
                            self.current.ip = pc;
                            match self.try_fast_call_global(
                                inst.a, cache, inst.b, inst.c, argc, discard,
                            )? {
                                Some(Some(FrameExit::PushedFrame)) => continue 'frame,
                                Some(Some(exit)) => return Ok(exit),
                                Some(None) => {
                                    pc = self.current.ip;
                                    if !SLOW && self.current.slow_flags == 0 {
                                        continue 'dispatch;
                                    }
                                    break 'out_of_line;
                                }
                                None => {}
                            }
                            let name = &reg_code.strings[str_idx];
                            if let Some(exit) = self.op_call_global(
                                inst.a, name, cache, inst.b, inst.c, argc, discard,
                            )? {
                                if matches!(exit, FrameExit::PushedFrame) {
                                    continue 'frame;
                                }
                                return Ok(exit);
                            }
                            pc = self.current.ip;
                            if !SLOW && self.current.slow_flags == 0 {
                                continue 'dispatch;
                            }
                            break 'out_of_line;
                        }
                        RegOp::CallResolved => {
                            crate::diagnostics::count!(dispatched_call_construct_ops);
                            let argc = inst.imm as usize;
                            let discard = (inst.flags & 0x40) != 0;
                            let eff_dst = if discard { NO_REG } else { inst.a };
                            if matches!(
                                self.current.peek_reg(inst.b + 1),
                                Value::Function(f) if f.native_entry.is_some()
                            ) && self.try_fast_native_slice_call(
                                eff_dst,
                                Some(inst.b),
                                inst.b + 1,
                                inst.b + 2,
                                argc,
                            ) {
                                continue 'dispatch;
                            }
                            self.current.ip = pc;
                            if let Some(exit) =
                                self.call_resolved_with_discard(inst.a, inst.b, argc, discard)?
                            {
                                if matches!(exit, FrameExit::PushedFrame) {
                                    continue 'frame;
                                }
                                return Ok(exit);
                            }
                            pc = self.current.ip;
                            if !SLOW && self.current.slow_flags == 0 {
                                continue 'dispatch;
                            }
                            break 'out_of_line;
                        }
                        RegOp::CallResolvedGuardedMathUnary => {
                            crate::diagnostics::count!(dispatched_call_construct_ops);
                            if self.try_guarded_math_unary(inst.a, inst.b) {
                                continue 'dispatch;
                            }
                            self.current.ip = pc;
                            if let Some(exit) =
                                self.call_resolved_guarded_math_unary(inst.a, inst.b)?
                            {
                                if matches!(exit, FrameExit::PushedFrame) {
                                    continue 'frame;
                                }
                                return Ok(exit);
                            }
                            pc = self.current.ip;
                            if !SLOW && self.current.slow_flags == 0 {
                                continue 'dispatch;
                            }
                            break 'out_of_line;
                        }
                        RegOp::New => {
                            crate::diagnostics::count!(dispatched_call_construct_ops);
                            let discard = (inst.flags & 0x40) != 0;
                            self.current.ip = pc;
                            if let Some(exit) = self.construct_with_discard(
                                inst.a,
                                inst.b,
                                inst.imm as usize,
                                discard,
                            )? {
                                if matches!(exit, FrameExit::PushedFrame) {
                                    continue 'frame;
                                }
                                return Ok(exit);
                            }
                            pc = self.current.ip;
                            if !SLOW && self.current.slow_flags == 0 {
                                continue 'dispatch;
                            }
                            break 'out_of_line;
                        }
                        RegOp::Unary => {
                            crate::diagnostics::count!(dispatched_numeric_ops);
                            let op = decode_unary_op(inst.flags);
                            if self.try_number_unary(inst.a, inst.b, op) {
                                continue 'dispatch;
                            }
                            self.current.ip = pc;
                            self.op_unary(inst.a, inst.b, op)?;
                            pc = self.current.ip;
                            break 'out_of_line;
                        }
                        RegOp::ToPropertyKeyForAccess => {
                            crate::diagnostics::count!(dispatched_computed_property_ops);
                            self.current.ip = pc;
                            self.op_to_property_key_for_access(inst.a, inst.b)?;
                            pc = self.current.ip;
                            break 'out_of_line;
                        }
                        RegOp::ToNumeric => {
                            crate::diagnostics::count!(dispatched_numeric_ops);
                            if matches!(self.current.peek_reg(inst.b), Value::Number(_)) {
                                if inst.a != inst.b {
                                    let v = self.current.take_reg(inst.b);
                                    self.current.write_reg(inst.a, v);
                                }
                                continue 'dispatch;
                            }
                            self.current.ip = pc;
                            self.op_to_numeric(inst.a, inst.b)?;
                            pc = self.current.ip;
                            break 'out_of_line;
                        }
                        RegOp::Update => {
                            crate::diagnostics::count!(dispatched_numeric_ops);
                            let op = decode_update_op(inst.flags);
                            if let Value::Number(number) = self.current.peek_reg(inst.b) {
                                let next = match op {
                                    qjs_ast::UpdateOp::Increment => *number + 1.0,
                                    qjs_ast::UpdateOp::Decrement => *number - 1.0,
                                };
                                if inst.a != inst.b {
                                    let _ = self.current.take_reg(inst.b);
                                }
                                self.current.write_reg(inst.a, Value::Number(next));
                                continue 'dispatch;
                            }
                            self.current.ip = pc;
                            self.op_update(inst.a, inst.b, op)?;
                            pc = self.current.ip;
                            break 'out_of_line;
                        }
                        RegOp::UpdateLocal => {
                            crate::diagnostics::count!(dispatched_numeric_ops);
                            let slot = inst.a as usize;
                            let op = decode_update_op(inst.flags);
                            if self.current.active_reference_count == 0
                                && self.try_update_local_number(slot, op)
                            {
                                continue 'dispatch;
                            }
                            self.current.ip = pc;
                            self.op_update_local(slot, op)?;
                            pc = self.current.ip;
                            break 'out_of_line;
                        }
                        RegOp::Binary => {
                            crate::diagnostics::count!(dispatched_numeric_ops);
                            let assign_dst = (inst.flags & 0x80) != 0;
                            let op = decode_binary_op(inst.flags & 0x7f);
                            if self.try_number_binary(inst.a, inst.b, inst.c, op, assign_dst) {
                                continue 'dispatch;
                            }
                            self.current.ip = pc;
                            self.op_binary(inst.a, inst.b, inst.c, op, assign_dst)?;
                            pc = self.current.ip;
                            break 'out_of_line;
                        }
                        RegOp::BinaryLocals => {
                            crate::diagnostics::count!(dispatched_numeric_ops);
                            let assign_dst = (inst.flags & 0x80) != 0;
                            let op = decode_binary_op(inst.flags & 0x7f);
                            if self.try_binary_locals(
                                inst.a,
                                inst.b as usize,
                                inst.c as usize,
                                op,
                                assign_dst,
                            ) {
                                continue 'dispatch;
                            }
                            self.current.ip = pc;
                            self.op_binary_locals(
                                inst.a,
                                inst.b as usize,
                                inst.c as usize,
                                op,
                                assign_dst,
                            )?;
                            pc = self.current.ip;
                            break 'out_of_line;
                        }
                        RegOp::BinaryLocalConst => {
                            crate::diagnostics::count!(dispatched_numeric_ops);
                            let assign_dst = (inst.flags & 0x80) != 0;
                            let op = decode_binary_op(inst.flags & 0x7f);
                            if self.try_binary_local_const(
                                constants,
                                inst.a,
                                inst.b as usize,
                                inst.c as usize,
                                op,
                                assign_dst,
                            ) {
                                continue 'dispatch;
                            }
                            self.current.ip = pc;
                            self.op_binary_local_const(
                                constants,
                                inst.a,
                                inst.b as usize,
                                inst.c as usize,
                                op,
                                assign_dst,
                            )?;
                            pc = self.current.ip;
                            break 'out_of_line;
                        }
                        RegOp::BinaryGlobal => {
                            crate::diagnostics::count!(dispatched_numeric_ops);
                            let op = decode_binary_op(inst.flags & 0x1f);
                            let rhs_kind = inst.flags >> 5;
                            if self.try_binary_global(
                                constants,
                                &reg_code.global_caches,
                                inst.a,
                                inst.b as usize,
                                inst.c as usize,
                                rhs_kind,
                                op,
                            ) {
                                continue 'dispatch;
                            }
                            self.current.ip = pc;
                            self.op_binary_global(
                                constants,
                                &reg_code.strings,
                                &reg_code.global_caches,
                                inst.a,
                                inst.b as usize,
                                inst.c as usize,
                                rhs_kind,
                                op,
                            )?;
                            pc = self.current.ip;
                            break 'out_of_line;
                        }
                        RegOp::CompareJumpFalse => {
                            crate::diagnostics::count!(dispatched_branch_return_ops);
                            let op = decode_binary_op(inst.flags);
                            let target = inst.imm as usize;
                            if let Some(cond) = self.try_number_compare(inst.a, inst.b, inst.c, op)
                            {
                                if !cond {
                                    if target < pc {
                                        crate::diagnostics::count!(loop_backedges);
                                        self.current.ip = pc;
                                        self.runtime.stack_policy.poll_interrupt()?;
                                    }
                                    pc = target;
                                }
                                continue 'dispatch;
                            }
                            self.current.ip = pc;
                            self.op_compare_jump_false(inst.a, inst.b, inst.c, op, target)?;
                            pc = self.current.ip;
                            break 'out_of_line;
                        }
                        RegOp::CompareLocalsJumpFalse => {
                            crate::diagnostics::count!(dispatched_branch_return_ops);
                            let op = decode_binary_op(inst.flags);
                            let target = inst.imm as usize;
                            if let Some(cond) = self.try_compare_locals_numbers(
                                inst.b as usize,
                                inst.c as usize,
                                op,
                            ) {
                                if !cond {
                                    self.current.write_reg(inst.a, Value::Boolean(false));
                                    if target < pc {
                                        crate::diagnostics::count!(loop_backedges);
                                        self.current.ip = pc;
                                        self.runtime.stack_policy.poll_interrupt()?;
                                    }
                                    pc = target;
                                }
                                continue 'dispatch;
                            }
                            self.current.ip = pc;
                            self.op_compare_locals_jump_false(
                                inst.a,
                                inst.b as usize,
                                inst.c as usize,
                                op,
                                target,
                            )?;
                            pc = self.current.ip;
                            break 'out_of_line;
                        }
                        RegOp::CompareLocalConstJumpFalse => {
                            crate::diagnostics::count!(dispatched_branch_return_ops);
                            let op = decode_binary_op(inst.flags);
                            let target = inst.imm as usize;
                            if let Some(cond) = self.try_compare_local_const_numbers(
                                constants,
                                inst.b as usize,
                                inst.c as usize,
                                op,
                            ) {
                                if !cond {
                                    self.current.write_reg(inst.a, Value::Boolean(false));
                                    if target < pc {
                                        crate::diagnostics::count!(loop_backedges);
                                        self.current.ip = pc;
                                        self.runtime.stack_policy.poll_interrupt()?;
                                    }
                                    pc = target;
                                }
                                continue 'dispatch;
                            }
                            self.current.ip = pc;
                            self.op_compare_local_const_jump_false(
                                constants,
                                inst.a,
                                inst.b as usize,
                                inst.c as usize,
                                op,
                                target,
                            )?;
                            pc = self.current.ip;
                            break 'out_of_line;
                        }
                        RegOp::CompareGlobalConstJumpFalse => {
                            crate::diagnostics::count!(dispatched_branch_return_ops);
                            let op = decode_binary_op(inst.flags);
                            let target = inst.imm as usize;
                            let str_idx = inst.b as usize;
                            if let Some(cond) = self.try_compare_global_const_numbers(
                                constants,
                                &reg_code.global_caches[str_idx],
                                inst.c as usize,
                                op,
                            ) {
                                if !cond {
                                    self.current.write_reg(inst.a, Value::Boolean(false));
                                    if target < pc {
                                        crate::diagnostics::count!(loop_backedges);
                                        self.current.ip = pc;
                                        self.runtime.stack_policy.poll_interrupt()?;
                                    }
                                    pc = target;
                                }
                                continue 'dispatch;
                            }
                            self.current.ip = pc;
                            self.op_compare_global_const_jump_false(
                                constants,
                                inst.a,
                                &reg_code.strings[str_idx],
                                &reg_code.global_caches[str_idx],
                                inst.c as usize,
                                op,
                                target,
                            )?;
                            pc = self.current.ip;
                            break 'out_of_line;
                        }
                        RegOp::Jump => {
                            crate::diagnostics::count!(dispatched_branch_return_ops);
                            let target = inst.imm as usize;
                            if target >= pc {
                                pc = target;
                                continue 'dispatch;
                            }
                            crate::diagnostics::count!(loop_backedges);
                            self.current.ip = pc;
                            self.runtime.stack_policy.poll_interrupt()?;
                            pc = target;
                            continue 'dispatch;
                        }
                        RegOp::JumpIfFalse => {
                            crate::diagnostics::count!(dispatched_branch_return_ops);
                            if !is_truthy(self.current.peek_reg(inst.a)) {
                                let target = inst.imm as usize;
                                if target < pc {
                                    crate::diagnostics::count!(loop_backedges);
                                    self.current.ip = pc;
                                    self.runtime.stack_policy.poll_interrupt()?;
                                }
                                pc = target;
                            }
                            continue 'dispatch;
                        }
                        RegOp::JumpIfTrue => {
                            crate::diagnostics::count!(dispatched_branch_return_ops);
                            if is_truthy(self.current.peek_reg(inst.a)) {
                                let target = inst.imm as usize;
                                if target < pc {
                                    crate::diagnostics::count!(loop_backedges);
                                    self.current.ip = pc;
                                    self.runtime.stack_policy.poll_interrupt()?;
                                }
                                pc = target;
                            }
                            continue 'dispatch;
                        }
                        RegOp::JumpIfNotNullish => {
                            crate::diagnostics::count!(dispatched_branch_return_ops);
                            if !matches!(
                                self.current.peek_reg(inst.a),
                                Value::Null | Value::Undefined
                            ) {
                                let target = inst.imm as usize;
                                if target < pc {
                                    crate::diagnostics::count!(loop_backedges);
                                    self.current.ip = pc;
                                    self.runtime.stack_policy.poll_interrupt()?;
                                }
                                pc = target;
                            }
                            continue 'dispatch;
                        }
                        RegOp::Return => {
                            crate::diagnostics::count!(dispatched_branch_return_ops);
                            if self.try_fast_return_to_caller(inst.a) {
                                continue 'frame;
                            }
                            self.current.ip = pc;
                            if let Some(exit) = self.inline_return(inst.a)? {
                                return Ok(exit);
                            }
                            pc = self.current.ip;
                            break 'out_of_line;
                        }
                        _ => {
                            crate::diagnostics::count!(dispatched_general_ops);
                        }
                    }
                    self.current.ip = pc;
                    match self.run_general_op(inst, &program)? {
                        Some(exit) => return Ok(exit),
                        None => pc = self.current.ip,
                    }
                    self.verify_binding_authority();
                    if SLOW && self.current.authoritative_slots != authority_at_entry {
                        return Ok(FrameExit::RefreshBindings);
                    }
                }
                if !SLOW && self.current.slow_flags != 0 {
                    if self.current.has_binding_scope()
                        || self.current.authoritative_slots != authority_at_entry
                    {
                        self.current.ip = pc;
                        return Ok(FrameExit::RefreshBindings);
                    }
                    self.current.slow_flags = 0;
                }
            }
        }
    }

    pub(super) fn pop_argument_regs(&mut self, base: u16, argc: usize) -> Vec<Value> {
        let mut arguments = Vec::with_capacity(argc);
        for i in 0..argc {
            arguments.push(self.take_reg(base + i as u16));
        }
        arguments
    }

    pub(super) fn pop_argument_array(
        &mut self,
        reg: u16,
        context: &str,
    ) -> Result<Vec<Value>, RuntimeError> {
        let value = self.take_reg(reg);
        let mut env = self.context();
        crate::array::array_like_values_with_env(value, context, &mut env)
    }
}
