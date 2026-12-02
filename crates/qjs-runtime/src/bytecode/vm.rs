//! Single register-bytecode VM: concrete `Vm<'a, 's>` backed by contiguous
//! [`FrameStorage`] and 64-byte [`FrameHeader`]s, and the single register
//! dispatch loop (`Vm::dispatch::<false>` and `Vm::dispatch::<true>`).
//!
//! Synchronous JS->JS calls push 64-byte `FrameHeader`s and register windows
//! directly onto `Vm::storage` in O(1) Rust stack space with zero per-call
//! `FrameState` copying or `LocalRegPool` traffic. Within each non-reentrant
//! segment, `Vm::dispatch` binds `regs: &mut [Value]` once so hot opcode arms
//! address `regs[r]` directly without recomputing `base + r` or reloading
//! `storage.frames.last()`.

use super::DirectCallSlots;
use super::frame_bank::{
    DIRECT_EVAL_WITH_STACK, FrameStorage, HAS_GLOBAL_ROOT, PREFIX, REFERENCE_HOOKS,
};
use super::frame_program::{FrameBytecode, FrameProgramView};
use super::frame_stack::FrameExit;
use super::ir::{Bytecode, NamedPropertyCache};
use super::reference_admission::AdmissionContext;
use super::reg_code::{
    NO_REG, RegInst, RegOp, decode_binary_op, decode_object_property_meta, decode_unary_op,
    decode_update_op,
};
use super::vm_props::{
    array_index_from_number, array_index_from_string, get_property, get_property_key,
};
use super::vm_result::{Completion, FunctionBytecodeResult};
use super::vm_set::set_property_key;
use crate::{
    ObjectRef, PropertyKey, RuntimeError, Value,
    function::{BindingCell, Realm},
    is_truthy,
    property::try_to_property_key_without_coercion,
    to_property_key_value,
    value::OwnDataPropertyWrite,
};

pub(super) mod frame_access;
mod general_ops;
mod inline_data;
mod inline_props;
mod prop_ops;
mod rare_ops;

pub(in crate::bytecode) use frame_access::{ActiveFrameCache, ColdFrame};
use frame_access::{
    resolve_frame_bytecode_and_realm, resolve_frame_creation, resolve_frame_scope_cursor,
};
use inline_data::FrameMeta;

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
    vm.set_direct_eval_with_stack(false);
    let value = vm.run();
    let bound_this = vm.derived_this_cell().and_then(|cell| cell.read().ok());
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
    vm.set_direct_eval_with_stack(false);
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

/// Single concrete register VM driving contiguous [`FrameStorage`].
pub(super) struct Vm<'a, 's> {
    pub(super) runtime: &'s mut crate::context::RuntimeServices,
    pub(super) storage: FrameStorage,
    pub(super) root_bytecode: Option<&'a Bytecode>,
    pub(super) root_env: Option<crate::context::ActivationContext>,
    pub(super) active: ActiveFrameCache,
}

impl Drop for Vm<'_, '_> {
    fn drop(&mut self) {
        if self.storage.registers.capacity() == 0 && self.storage.frames.capacity() == 0 {
            return;
        }
        let general = self.runtime.frame_stacks.general();
        for header in &mut self.storage.frames {
            if let Some(cold) = header.cold.take() {
                general.put_cold(cold);
            }
        }
        let storage = std::mem::take(&mut self.storage);
        self.runtime.frame_stacks.put(storage);
    }
}

impl Vm<'_, '_> {
    pub(super) fn reset_segment(&mut self) {
        self.active.slow_flags = 0;
    }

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
        self.active.slow_flags = 0;
        if self.active.has_binding_scope() || self.reference_hooks() {
            self.dispatch::<true>()
        } else {
            self.dispatch::<false>()
        }
    }

    #[inline(never)]
    fn dispatch<const SLOW: bool>(&mut self) -> Result<FrameExit, RuntimeError> {
        'frame: loop {
            self.active.slow_flags = 0;
            let top_idx = self.storage.frames.len() - 1;
            let flags = self.storage.frames[top_idx].flags;
            if (self.active.has_binding_scope() || (flags & REFERENCE_HOOKS) != 0) != SLOW {
                return Ok(FrameExit::SwitchMode);
            }
            self.verify_binding_authority();
            let authority_at_entry = self.active.authoritative_slots;
            let header = &self.storage.frames[top_idx];
            let base = header.service.base as usize;
            let width = header.width as usize;
            let mut pc = header.pc as usize;

            let segment_break: Option<RegInst> = {
                let (before_frame, frame_tail) = self.storage.registers.split_at_mut(base);
                let prefix: &[Value] = &before_frame[base - PREFIX..base];
                let regs: &mut [Value] = &mut frame_tail[..width];
                let is_root = top_idx == 0;
                let root_env = self.root_env.as_ref();
                let (bytecode, realm) = resolve_frame_bytecode_and_realm(
                    is_root,
                    self.root_bytecode,
                    root_env,
                    prefix,
                    header,
                );
                let interrupt_state = self.runtime.stack_policy.interrupt_state_cell();
                let active = &mut self.active;
                let reg_code = &bytecode.reg_code;
                let code: &[RegInst] = &reg_code.insts;
                let constants: &[Value] = &bytecode.constants;
                let header_flags = header.flags;
                let meta = FrameMeta {
                    prefix,
                    header,
                    bytecode,
                    realm,
                    root_env,
                    is_root,
                };

                let is_interrupt: bool = 'dispatch: loop {
                    #[cfg(debug_assertions)]
                    inline_data::verify_dispatch_interval_inner::<SLOW>(
                        active,
                        header,
                        bytecode,
                        authority_at_entry,
                        pc,
                        code,
                    );
                    let Some(inst) = code.get(pc) else {
                        self.storage.frames[top_idx].pc = pc as u32;
                        return Err(RuntimeError {
                            thrown: None,
                            message: "bytecode instruction pointer out of bounds".to_owned(),
                        });
                    };
                    pc += 1;
                    #[cfg(feature = "perf-counters")]
                    crate::diagnostics::update(|c| c.executed_ops += 1);

                    let target: usize = 'branch: {
                        let (
                            num_left,
                            num_right,
                            num_op,
                            num_dst,
                            clear_a,
                            clear_b,
                            num_assign_dst,
                        ): (
                            f64,
                            f64,
                            qjs_ast::BinaryOp,
                            u16,
                            u16,
                            u16,
                            bool,
                        ) = 'num_bin: {
                            match inst.op {
                                RegOp::BindingBoundary => {
                                    crate::diagnostics::count!(binding_boundary_events);
                                    crate::diagnostics::count!(dispatched_general_ops);
                                    if SLOW {
                                        let admission = AdmissionContext {
                                            creation: resolve_frame_creation(
                                                is_root,
                                                header_flags,
                                                root_env,
                                                prefix,
                                                header.service.owner.get().map(|b| &**b),
                                            ),
                                            has_scope_cursor: resolve_frame_scope_cursor(
                                                is_root,
                                                header_flags,
                                                root_env,
                                                header,
                                            )
                                            .is_some(),
                                            has_global_root: (header_flags & HAS_GLOBAL_ROOT) != 0,
                                        };
                                        if !active.has_binding_scope()
                                            && active.active_reference_count == 0
                                            && ((inst.flags & 2) == 0
                                                || bytecode
                                                    .binding_plan
                                                    .references
                                                    .try_elide_event_inline(
                                                        inst.imm as usize,
                                                        admission,
                                                    ))
                                        {
                                            continue 'dispatch;
                                        }
                                        break 'dispatch false;
                                    }
                                    continue 'dispatch;
                                }
                                RegOp::LoadConst => {
                                    crate::diagnostics::count!(dispatched_load_const_ops);
                                    let index = inst.imm as usize;
                                    if inline_data::try_constant(regs, constants, inst.a, index) {
                                        continue 'dispatch;
                                    }
                                    break 'dispatch false;
                                }
                                RegOp::Dup => {
                                    crate::diagnostics::count!(dispatched_stack_ops);
                                    inline_data::inline_dup(regs, inst.a, inst.b);
                                    continue 'dispatch;
                                }
                                RegOp::ClearReg => {
                                    crate::diagnostics::count!(dispatched_stack_ops);
                                    super::frame_bank::clear_slot(&mut regs[inst.a as usize]);
                                    continue 'dispatch;
                                }
                                RegOp::ClearLocal => {
                                    crate::diagnostics::count!(dispatched_general_ops);
                                    if inline_data::try_fast_clear_local(
                                        regs,
                                        active,
                                        header_flags,
                                        inst.a as usize,
                                    ) {
                                        continue 'dispatch;
                                    }
                                    break 'dispatch false;
                                }
                                RegOp::LoadLocal => {
                                    crate::diagnostics::count!(dispatched_local_binding_ops);
                                    crate::diagnostics::count!(dispatched_load_local_ops);
                                    let slot = inst.b as usize;
                                    if inline_data::try_private_load(
                                        regs, active, &meta, inst.a, slot,
                                    ) {
                                        continue 'dispatch;
                                    }
                                    break 'dispatch false;
                                }
                                RegOp::StoreLocal => {
                                    crate::diagnostics::count!(dispatched_local_binding_ops);
                                    crate::diagnostics::count!(dispatched_store_local_ops);
                                    let slot = inst.a as usize;
                                    if inline_data::try_private_store(
                                        regs, active, &meta, slot, inst.b, false,
                                    ) {
                                        continue 'dispatch;
                                    }
                                    break 'dispatch false;
                                }
                                RegOp::AssignLocal => {
                                    crate::diagnostics::count!(dispatched_local_binding_ops);
                                    crate::diagnostics::count!(dispatched_assign_local_ops);
                                    let slot = inst.a as usize;
                                    if inline_data::try_private_store(
                                        regs, active, &meta, slot, inst.b, true,
                                    ) {
                                        continue 'dispatch;
                                    }
                                    break 'dispatch false;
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
                                    if inline_data::try_store_const_local(
                                        regs, active, &meta, constants, slot, const_idx, assign,
                                    ) {
                                        continue 'dispatch;
                                    }
                                    break 'dispatch false;
                                }
                                RegOp::LoadThis => {
                                    crate::diagnostics::count!(dispatched_global_binding_ops);
                                    if (header_flags & DIRECT_EVAL_WITH_STACK) == 0
                                        && let Some(receiver) = meta.initialized_receiver()
                                    {
                                        let value = crate::bytecode::vm_bindings::clone_local_value(
                                            receiver,
                                        );
                                        super::frame_bank::store_slot(
                                            &mut regs[inst.a as usize],
                                            value,
                                        );
                                        continue 'dispatch;
                                    }
                                    break 'dispatch false;
                                }
                                RegOp::LoadGlobal
                                | RegOp::StoreGlobalStrict
                                | RegOp::StoreGlobalSloppy
                                | RegOp::StoreLocalOrGlobalSloppy
                                | RegOp::UpdateGlobal
                                | RegOp::BinaryGlobal => {
                                    if inst.op == RegOp::BinaryGlobal {
                                        crate::diagnostics::count!(dispatched_numeric_ops);
                                    } else {
                                        crate::diagnostics::count!(dispatched_global_binding_ops);
                                        if inst.op == RegOp::UpdateGlobal {
                                            crate::diagnostics::count!(dispatched_numeric_ops);
                                        }
                                    }
                                    if inline_data::try_fast_global_op(
                                        regs, active, &meta, *inst, reg_code, constants,
                                    ) {
                                        continue 'dispatch;
                                    }
                                    break 'dispatch false;
                                }
                                RegOp::GetPropNamed
                                | RegOp::GetThisPropNamed
                                | RegOp::GetThisMethodNamed
                                | RegOp::GetMethodNamed => {
                                    crate::diagnostics::count!(dispatched_named_property_ops);
                                    crate::diagnostics::count!(named_property_reads);
                                    let site = &reg_code.named_get_sites[inst.imm as usize];
                                    let (obj_ref, clear_reg, copy_recv_to_dst): (
                                        &Value,
                                        u16,
                                        bool,
                                    ) = match inst.op {
                                        RegOp::GetPropNamed => {
                                            if inst.b == NO_REG {
                                                let Some(slot) = site.cache.local_slot() else {
                                                    break 'dispatch false;
                                                };
                                                if !active.fast_read_slot_hot(slot) {
                                                    break 'dispatch false;
                                                }
                                                (&regs[slot], NO_REG, false)
                                            } else {
                                                let clear =
                                                    if inst.a != inst.b { inst.b } else { NO_REG };
                                                (&regs[inst.b as usize], clear, false)
                                            }
                                        }
                                        RegOp::GetThisPropNamed => {
                                            if (header_flags & DIRECT_EVAL_WITH_STACK) != 0 {
                                                break 'dispatch false;
                                            }
                                            let Some(receiver) = meta.initialized_receiver() else {
                                                break 'dispatch false;
                                            };
                                            (receiver, NO_REG, false)
                                        }
                                        RegOp::GetThisMethodNamed => {
                                            if (header_flags & DIRECT_EVAL_WITH_STACK) != 0 {
                                                break 'dispatch false;
                                            }
                                            let Some(receiver) = meta.initialized_receiver() else {
                                                break 'dispatch false;
                                            };
                                            (receiver, NO_REG, true)
                                        }
                                        _ => {
                                            if inst.c != NO_REG {
                                                let slot = inst.c as usize;
                                                if !active.fast_read_slot_hot(slot) {
                                                    break 'dispatch false;
                                                }
                                                (&regs[slot], NO_REG, true)
                                            } else {
                                                (&regs[inst.b as usize], NO_REG, false)
                                            }
                                        }
                                    };
                                    let Some(value) =
                                        inline_props::fast_get_named_hot(realm, obj_ref, site)
                                    else {
                                        break 'dispatch false;
                                    };
                                    if copy_recv_to_dst {
                                        let recv_val = super::frame_bank::clone_value_fast(obj_ref);
                                        super::frame_bank::store_slot(
                                            &mut regs[inst.a as usize],
                                            recv_val,
                                        );
                                        super::frame_bank::store_slot(
                                            &mut regs[inst.a as usize + 1],
                                            value,
                                        );
                                    } else {
                                        if clear_reg != NO_REG {
                                            super::frame_bank::clear_slot(
                                                &mut regs[clear_reg as usize],
                                            );
                                        }
                                        super::frame_bank::store_slot(
                                            &mut regs[inst.a as usize],
                                            value,
                                        );
                                    }
                                    continue 'dispatch;
                                }
                                RegOp::SetPropNamed => {
                                    crate::diagnostics::count!(dispatched_named_property_ops);
                                    crate::diagnostics::count!(named_property_writes);
                                    let site = &reg_code.named_set_sites[inst.imm as usize];
                                    if inline_props::try_fast_set_named(
                                        regs, active, &meta, *inst, site,
                                    ) {
                                        continue 'dispatch;
                                    }
                                    break 'dispatch false;
                                }
                                RegOp::GetPropIndex => {
                                    crate::diagnostics::count!(dispatched_computed_property_ops);
                                    crate::diagnostics::count!(computed_property_reads);
                                    let index = inst.imm as usize;
                                    if inline_props::try_fast_get_index(
                                        regs, active, inst.a, inst.b, inst.c, index,
                                    ) {
                                        continue 'dispatch;
                                    }
                                    break 'dispatch false;
                                }
                                RegOp::GetProp => {
                                    crate::diagnostics::count!(dispatched_computed_property_ops);
                                    crate::diagnostics::count!(computed_property_reads);
                                    let flags = inst.flags;
                                    let obj_is_local = (flags & 0x01) != 0;
                                    let key_is_local = (flags & 0x02) != 0;
                                    let assign_dst = (flags & 0x80) != 0;
                                    if (!obj_is_local || active.fast_read_slot_hot(inst.b as usize))
                                        && (!key_is_local
                                            || active.fast_read_slot_hot(inst.c as usize))
                                        && (!assign_dst
                                            || active.fast_assign_slot_hot(inst.a as usize))
                                        && let (Value::Array(elements), Value::Number(number)) =
                                            (&regs[inst.b as usize], &regs[inst.c as usize])
                                        && let Some(index) = array_index_from_number(*number)
                                        && let Some(value) = elements.direct_dense_index_fast(index)
                                    {
                                        if !key_is_local && inst.a != inst.c {
                                            super::frame_bank::clear_primitive_slot(
                                                &mut regs[inst.c as usize],
                                            );
                                        }
                                        if !obj_is_local && inst.a != inst.b {
                                            super::frame_bank::clear_slot(
                                                &mut regs[inst.b as usize],
                                            );
                                        }
                                        if assign_dst {
                                            crate::diagnostics::count!(
                                                authoritative_assign_local_hits
                                            );
                                        }
                                        super::frame_bank::store_slot(
                                            &mut regs[inst.a as usize],
                                            value,
                                        );
                                        continue 'dispatch;
                                    }
                                    if inline_props::try_fast_get_prop(
                                        regs, active, inst.a, inst.b, inst.c, flags,
                                    ) {
                                        continue 'dispatch;
                                    }
                                    break 'dispatch false;
                                }
                                RegOp::SetProp => {
                                    crate::diagnostics::count!(dispatched_computed_property_ops);
                                    crate::diagnostics::count!(computed_property_writes);
                                    let flags = inst.flags;
                                    let obj_key_locals = (flags & 0x02) != 0;
                                    let val_is_local = (flags & 0x04) != 0;
                                    let discard_res = (flags & 0x80) != 0;
                                    let (obj_reg, key_reg, locals_ok) = if obj_key_locals {
                                        let o = inst.imm as u16;
                                        let k = (inst.imm >> 16) as u16;
                                        (
                                            o,
                                            k,
                                            active.fast_read_two_slots_hot(o as usize, k as usize),
                                        )
                                    } else {
                                        (inst.a, inst.b, true)
                                    };
                                    if locals_ok
                                        && (!val_is_local
                                            || active.fast_read_slot_hot(inst.c as usize))
                                        && let (Value::Array(elements), Value::Number(number)) =
                                            (&regs[obj_reg as usize], &regs[key_reg as usize])
                                        && let Some(index) = array_index_from_number(*number)
                                        && elements.try_overwrite_dense_index_fast(
                                            index,
                                            &regs[inst.c as usize],
                                        )
                                    {
                                        if discard_res {
                                            if !val_is_local {
                                                super::frame_bank::clear_slot(
                                                    &mut regs[inst.c as usize],
                                                );
                                            }
                                            if !obj_key_locals {
                                                super::frame_bank::clear_primitive_slot(
                                                    &mut regs[key_reg as usize],
                                                );
                                                super::frame_bank::clear_slot(
                                                    &mut regs[obj_reg as usize],
                                                );
                                            }
                                        } else {
                                            let out = if val_is_local {
                                                super::frame_bank::clone_value_fast(
                                                    &regs[inst.c as usize],
                                                )
                                            } else {
                                                std::mem::replace(
                                                    &mut regs[inst.c as usize],
                                                    Value::Undefined,
                                                )
                                            };
                                            if !obj_key_locals {
                                                super::frame_bank::clear_primitive_slot(
                                                    &mut regs[key_reg as usize],
                                                );
                                                if inst.a != obj_reg {
                                                    super::frame_bank::clear_slot(
                                                        &mut regs[obj_reg as usize],
                                                    );
                                                }
                                            }
                                            super::frame_bank::store_slot(
                                                &mut regs[inst.a as usize],
                                                out,
                                            );
                                        }
                                        continue 'dispatch;
                                    }
                                    if inline_props::try_fast_set_prop(
                                        regs, active, realm, inst.a, inst.b, inst.c, inst.imm,
                                        flags,
                                    ) {
                                        continue 'dispatch;
                                    }
                                    break 'dispatch false;
                                }
                                RegOp::SetPropIndex => {
                                    crate::diagnostics::count!(dispatched_computed_property_ops);
                                    crate::diagnostics::count!(computed_property_writes);
                                    let discard = (inst.flags & 0x80) != 0;
                                    let index = inst.imm as usize;
                                    if inline_props::try_fast_set_index(
                                        regs, realm, inst.a, inst.b, inst.c, index, discard,
                                    ) {
                                        continue 'dispatch;
                                    }
                                    break 'dispatch false;
                                }
                                RegOp::Call => {
                                    crate::diagnostics::count!(dispatched_call_construct_ops);
                                    let argc = inst.imm as usize;
                                    let discard = (inst.flags & 0x40) != 0;
                                    let eff_dst = if discard { NO_REG } else { inst.a };
                                    if matches!(
                                        &regs[inst.b as usize],
                                        Value::Function(f) if f.native_entry.is_some()
                                    )
                                        && super::vm_fast_native::try_fast_native_slice_call_in_regs(
                                            regs,
                                            realm,
                                            eff_dst,
                                            None,
                                            inst.b,
                                            inst.b + 1,
                                            argc,
                                        )
                                    {
                                        continue 'dispatch;
                                    }
                                    break 'dispatch false;
                                }
                                RegOp::CallLocal | RegOp::CallGlobal | RegOp::New => {
                                    crate::diagnostics::count!(dispatched_call_construct_ops);
                                    break 'dispatch false;
                                }
                                RegOp::CallResolved => {
                                    crate::diagnostics::count!(dispatched_call_construct_ops);
                                    let argc = inst.imm as usize;
                                    let discard = (inst.flags & 0x40) != 0;
                                    let eff_dst = if discard { NO_REG } else { inst.a };
                                    if matches!(
                                        &regs[inst.b as usize + 1],
                                        Value::Function(f) if f.native_entry.is_some()
                                    )
                                        && super::vm_fast_native::try_fast_native_slice_call_in_regs(
                                            regs,
                                            realm,
                                            eff_dst,
                                            Some(inst.b),
                                            inst.b + 1,
                                            inst.b + 2,
                                            argc,
                                        )
                                    {
                                        continue 'dispatch;
                                    }
                                    break 'dispatch false;
                                }
                                RegOp::CallResolvedGuardedMathUnary => {
                                    crate::diagnostics::count!(dispatched_call_construct_ops);
                                    if super::vm_call::try_guarded_math_unary_in_regs(
                                        regs, inst.a, inst.b,
                                    ) {
                                        continue 'dispatch;
                                    }
                                    break 'dispatch false;
                                }
                                RegOp::Unary => {
                                    crate::diagnostics::count!(dispatched_numeric_ops);
                                    let op = decode_unary_op(inst.flags);
                                    if inline_data::try_number_unary(regs, inst.a, inst.b, op) {
                                        continue 'dispatch;
                                    }
                                    break 'dispatch false;
                                }
                                RegOp::ToPropertyKeyForAccess => {
                                    crate::diagnostics::count!(dispatched_computed_property_ops);
                                    if inline_data::try_fast_to_property_key_for_access(
                                        regs, inst.a, inst.b,
                                    ) {
                                        continue 'dispatch;
                                    }
                                    break 'dispatch false;
                                }
                                RegOp::ToNumeric => {
                                    crate::diagnostics::count!(dispatched_numeric_ops);
                                    if matches!(&regs[inst.b as usize], Value::Number(_)) {
                                        if inst.a != inst.b {
                                            let v = std::mem::replace(
                                                &mut regs[inst.b as usize],
                                                Value::Undefined,
                                            );
                                            super::frame_bank::store_slot(
                                                &mut regs[inst.a as usize],
                                                v,
                                            );
                                        }
                                        continue 'dispatch;
                                    }
                                    break 'dispatch false;
                                }
                                RegOp::Update => {
                                    crate::diagnostics::count!(dispatched_numeric_ops);
                                    let op = decode_update_op(inst.flags);
                                    if let Value::Number(number) = &regs[inst.b as usize] {
                                        let next = match op {
                                            qjs_ast::UpdateOp::Increment => *number + 1.0,
                                            qjs_ast::UpdateOp::Decrement => *number - 1.0,
                                        };
                                        if inst.a != inst.b {
                                            super::frame_bank::clear_primitive_slot(
                                                &mut regs[inst.b as usize],
                                            );
                                        }
                                        super::frame_bank::store_slot(
                                            &mut regs[inst.a as usize],
                                            Value::Number(next),
                                        );
                                        continue 'dispatch;
                                    }
                                    break 'dispatch false;
                                }
                                RegOp::UpdateLocal => {
                                    crate::diagnostics::count!(dispatched_numeric_ops);
                                    let slot = inst.a as usize;
                                    let op = decode_update_op(inst.flags);
                                    if active.active_reference_count == 0
                                        && inline_data::try_update_local_number(
                                            regs, active, slot, op,
                                        )
                                    {
                                        continue 'dispatch;
                                    }
                                    break 'dispatch false;
                                }
                                RegOp::Binary => {
                                    crate::diagnostics::count!(dispatched_numeric_ops);
                                    let assign_dst = (inst.flags & 0x80) != 0;
                                    let op = decode_binary_op(inst.flags & 0x7f);
                                    if let (Value::Number(left), Value::Number(right)) =
                                        (&regs[inst.b as usize], &regs[inst.c as usize])
                                    {
                                        if !assign_dst
                                            || active.fast_assign_slot_hot(inst.a as usize)
                                        {
                                            let clear_l =
                                                if inst.a != inst.b { inst.b } else { NO_REG };
                                            break 'num_bin (
                                                *left, *right, op, inst.a, inst.c, clear_l,
                                                assign_dst,
                                            );
                                        }
                                        if inline_data::try_binary_captured_assign_slow(
                                            regs, active, &meta, inst.a, inst.b, inst.c, op,
                                        ) {
                                            continue 'dispatch;
                                        }
                                        break 'dispatch false;
                                    }
                                    if inline_data::try_non_number_binary(
                                        regs, active, &meta, inst.a, inst.b, inst.c, op, assign_dst,
                                    ) {
                                        continue 'dispatch;
                                    }
                                    break 'dispatch false;
                                }
                                RegOp::BinaryLocals => {
                                    crate::diagnostics::count!(dispatched_numeric_ops);
                                    let assign_dst = (inst.flags & 0x80) != 0;
                                    let op = decode_binary_op(inst.flags & 0x7f);
                                    let lhs_slot = inst.b as usize;
                                    let rhs_slot = inst.c as usize;
                                    debug_assert!(lhs_slot < 128 && rhs_slot < 128);
                                    if active.fast_read_two_slots_hot(lhs_slot, rhs_slot)
                                        && (!assign_dst
                                            || active.fast_assign_slot_hot(inst.a as usize))
                                    {
                                        if let (Value::Number(left), Value::Number(right)) =
                                            (&regs[lhs_slot], &regs[rhs_slot])
                                        {
                                            break 'num_bin (
                                                *left, *right, op, inst.a, NO_REG, NO_REG,
                                                assign_dst,
                                            );
                                        }
                                        if inline_data::try_binary_locals_non_number(
                                            regs, inst.a, lhs_slot, rhs_slot, op, assign_dst,
                                        ) {
                                            continue 'dispatch;
                                        }
                                        break 'dispatch false;
                                    }
                                    if inline_data::try_binary_locals_slow(
                                        regs, active, &meta, inst.a, lhs_slot, rhs_slot, op,
                                        assign_dst,
                                    ) {
                                        continue 'dispatch;
                                    }
                                    break 'dispatch false;
                                }
                                RegOp::BinaryLocalConst => {
                                    crate::diagnostics::count!(dispatched_numeric_ops);
                                    let assign_dst = (inst.flags & 0x80) != 0;
                                    let op = decode_binary_op(inst.flags & 0x7f);
                                    let lhs_slot = inst.b as usize;
                                    let const_idx = inst.c as usize;
                                    debug_assert!(lhs_slot < 128);
                                    if active.fast_read_slot_hot(lhs_slot)
                                        && (!assign_dst
                                            || active.fast_assign_slot_hot(inst.a as usize))
                                    {
                                        if let (Value::Number(left), Some(Value::Number(right))) =
                                            (&regs[lhs_slot], constants.get(const_idx))
                                        {
                                            break 'num_bin (
                                                *left, *right, op, inst.a, NO_REG, NO_REG,
                                                assign_dst,
                                            );
                                        }
                                        if inline_data::try_binary_local_const_non_number(
                                            regs, constants, inst.a, lhs_slot, const_idx, op,
                                            assign_dst,
                                        ) {
                                            continue 'dispatch;
                                        }
                                        break 'dispatch false;
                                    }
                                    if inline_data::try_binary_local_const_slow(
                                        regs, active, &meta, constants, inst.a, lhs_slot,
                                        const_idx, op, assign_dst,
                                    ) {
                                        continue 'dispatch;
                                    }
                                    break 'dispatch false;
                                }
                                RegOp::CompareJumpFalse => {
                                    crate::diagnostics::count!(dispatched_branch_return_ops);
                                    let op = decode_binary_op(inst.flags);
                                    if let Some(cond) = inline_data::try_number_compare(
                                        regs, inst.a, inst.b, inst.c, op,
                                    ) {
                                        if !cond {
                                            break 'branch inst.imm as usize;
                                        }
                                        continue 'dispatch;
                                    }
                                    break 'dispatch false;
                                }
                                RegOp::CompareLocalsJumpFalse => {
                                    crate::diagnostics::count!(dispatched_branch_return_ops);
                                    let op = decode_binary_op(inst.flags);
                                    if let Some(cond) = inline_data::try_compare_locals_numbers(
                                        regs,
                                        active,
                                        &meta,
                                        inst.b as usize,
                                        inst.c as usize,
                                        op,
                                    ) {
                                        if !cond {
                                            super::frame_bank::store_slot(
                                                &mut regs[inst.a as usize],
                                                Value::Boolean(false),
                                            );
                                            break 'branch inst.imm as usize;
                                        }
                                        continue 'dispatch;
                                    }
                                    break 'dispatch false;
                                }
                                RegOp::CompareLocalConstJumpFalse => {
                                    crate::diagnostics::count!(dispatched_branch_return_ops);
                                    let op = decode_binary_op(inst.flags);
                                    if let Some(cond) = inline_data::try_compare_local_const_numbers(
                                        regs,
                                        active,
                                        &meta,
                                        constants,
                                        inst.b as usize,
                                        inst.c as usize,
                                        op,
                                    ) {
                                        if !cond {
                                            super::frame_bank::store_slot(
                                                &mut regs[inst.a as usize],
                                                Value::Boolean(false),
                                            );
                                            break 'branch inst.imm as usize;
                                        }
                                        continue 'dispatch;
                                    }
                                    break 'dispatch false;
                                }
                                RegOp::CompareGlobalConstJumpFalse => {
                                    crate::diagnostics::count!(dispatched_branch_return_ops);
                                    let op = decode_binary_op(inst.flags);
                                    let str_idx = inst.b as usize;
                                    if let Some(cond) =
                                        inline_data::try_compare_global_const_numbers(
                                            active,
                                            &meta,
                                            constants,
                                            &reg_code.global_caches[str_idx],
                                            inst.c as usize,
                                            op,
                                        )
                                    {
                                        if !cond {
                                            super::frame_bank::store_slot(
                                                &mut regs[inst.a as usize],
                                                Value::Boolean(false),
                                            );
                                            break 'branch inst.imm as usize;
                                        }
                                        continue 'dispatch;
                                    }
                                    break 'dispatch false;
                                }
                                RegOp::Jump => {
                                    crate::diagnostics::count!(dispatched_branch_return_ops);
                                    break 'branch inst.imm as usize;
                                }
                                RegOp::JumpIfFalse => {
                                    crate::diagnostics::count!(dispatched_branch_return_ops);
                                    if !is_truthy(&regs[inst.a as usize]) {
                                        break 'branch inst.imm as usize;
                                    }
                                    continue 'dispatch;
                                }
                                RegOp::JumpIfTrue => {
                                    crate::diagnostics::count!(dispatched_branch_return_ops);
                                    if is_truthy(&regs[inst.a as usize]) {
                                        break 'branch inst.imm as usize;
                                    }
                                    continue 'dispatch;
                                }
                                RegOp::JumpIfNotNullish => {
                                    crate::diagnostics::count!(dispatched_branch_return_ops);
                                    if !matches!(
                                        &regs[inst.a as usize],
                                        Value::Null | Value::Undefined
                                    ) {
                                        break 'branch inst.imm as usize;
                                    }
                                    continue 'dispatch;
                                }
                                RegOp::RequireObjectCoercible => {
                                    crate::diagnostics::count!(dispatched_general_ops);
                                    if !matches!(
                                        &regs[inst.a as usize],
                                        Value::Undefined | Value::Null
                                    ) {
                                        continue 'dispatch;
                                    }
                                    break 'dispatch false;
                                }
                                RegOp::RequireCallable => {
                                    crate::diagnostics::count!(dispatched_general_ops);
                                    if matches!(&regs[inst.a as usize], Value::Function(_)) {
                                        continue 'dispatch;
                                    }
                                    break 'dispatch false;
                                }
                                RegOp::Typeof
                                | RegOp::NewArray
                                | RegOp::NewConstArray
                                | RegOp::NewObjectLiteral
                                | RegOp::NewObjectDataLiteral
                                | RegOp::ForInKeyIsEnumerable => {
                                    crate::diagnostics::count!(dispatched_general_ops);
                                    if inline_data::try_inline_general_op(
                                        regs, realm, *inst, reg_code,
                                    ) {
                                        continue 'dispatch;
                                    }
                                    break 'dispatch false;
                                }
                                RegOp::Return => {
                                    crate::diagnostics::count!(dispatched_branch_return_ops);
                                    break 'dispatch false;
                                }
                                _ => {
                                    crate::diagnostics::count!(dispatched_general_ops);
                                    break 'dispatch false;
                                }
                            }
                        };
                        let Some(value) = crate::bytecode::vm_props::fast_number_binary_numbers(
                            num_left, num_op, num_right,
                        ) else {
                            break 'dispatch false;
                        };
                        if clear_a != NO_REG {
                            super::frame_bank::clear_primitive_slot(&mut regs[clear_a as usize]);
                        }
                        if clear_b != NO_REG {
                            super::frame_bank::clear_primitive_slot(&mut regs[clear_b as usize]);
                        }
                        if num_assign_dst {
                            crate::diagnostics::count!(authoritative_assign_local_hits);
                        }
                        super::frame_bank::store_slot(&mut regs[num_dst as usize], value);
                        continue 'dispatch;
                    };
                    if target < pc {
                        crate::diagnostics::count!(loop_backedges);
                        if interrupt_state.get() != 0 {
                            pc = target;
                            break 'dispatch true;
                        }
                    }
                    pc = target;
                };
                if is_interrupt {
                    None
                } else {
                    Some(code[pc - 1])
                }
            };

            // Outside `'segment`: `regs` borrow is ended; handle backedge
            // interrupt polls, fast frame transitions, and cold segment misses.
            self.storage.frames[top_idx].pc = pc as u32;
            let Some(slow_inst) = segment_break else {
                self.runtime.stack_policy.poll_interrupt_slow()?;
                continue 'frame;
            };
            match slow_inst.op {
                RegOp::Return => {
                    if self.try_fast_return_to_caller(slow_inst.a) {
                        continue 'frame;
                    }
                    if let Some(exit) = self.inline_return(slow_inst.a)? {
                        return Ok(exit);
                    }
                }
                RegOp::CallLocal => {
                    let argc = (slow_inst.flags & 0x03) as usize;
                    let discard = (slow_inst.flags & 0x40) != 0;
                    if let Some(exit) = self.try_fast_call_local(
                        slow_inst.a,
                        slow_inst.b,
                        slow_inst.c,
                        slow_inst.imm as u16,
                        argc,
                        discard,
                    )? {
                        match exit {
                            Some(FrameExit::PushedFrame) => continue 'frame,
                            Some(other) => return Ok(other),
                            None => {}
                        }
                    } else if let Some(exit) = self.op_call_local(
                        slow_inst.a,
                        slow_inst.b,
                        slow_inst.c,
                        slow_inst.imm as u16,
                        argc,
                        discard,
                    )? {
                        match exit {
                            FrameExit::PushedFrame => continue 'frame,
                            other => return Ok(other),
                        }
                    }
                }
                RegOp::CallGlobal => {
                    let argc = (slow_inst.flags & 0x03) as usize;
                    let discard = (slow_inst.flags & 0x40) != 0;
                    let str_idx = slow_inst.imm as usize;
                    if let Some(exit) = self.handle_call_global(
                        slow_inst.a,
                        str_idx,
                        slow_inst.b,
                        slow_inst.c,
                        argc,
                        discard,
                    )? {
                        match exit {
                            FrameExit::PushedFrame => continue 'frame,
                            other => return Ok(other),
                        }
                    }
                }
                RegOp::Call => {
                    let argc = slow_inst.imm as usize;
                    let discard = (slow_inst.flags & 0x40) != 0;
                    if let Some(exit) =
                        self.call_with_discard(slow_inst.a, slow_inst.b, argc, discard)?
                    {
                        match exit {
                            FrameExit::PushedFrame => continue 'frame,
                            other => return Ok(other),
                        }
                    }
                }
                RegOp::CallResolved => {
                    let argc = slow_inst.imm as usize;
                    let discard = (slow_inst.flags & 0x40) != 0;
                    if let Some(exit) =
                        self.call_resolved_with_discard(slow_inst.a, slow_inst.b, argc, discard)?
                    {
                        match exit {
                            FrameExit::PushedFrame => continue 'frame,
                            other => return Ok(other),
                        }
                    }
                }
                RegOp::New => {
                    let discard = (slow_inst.flags & 0x40) != 0;
                    if let Some(exit) = self.construct_with_discard(
                        slow_inst.a,
                        slow_inst.b,
                        slow_inst.imm as usize,
                        discard,
                    )? {
                        match exit {
                            FrameExit::PushedFrame => continue 'frame,
                            other => return Ok(other),
                        }
                    }
                }
                _ => {
                    if let Some(exit) =
                        self.handle_segment_miss::<SLOW>(slow_inst, authority_at_entry)?
                    {
                        match exit {
                            FrameExit::PushedFrame => continue 'frame,
                            other => return Ok(other),
                        }
                    }
                }
            }

            if !SLOW && self.active.slow_flags != 0 {
                if self.active.has_binding_scope()
                    || self.active.authoritative_slots != authority_at_entry
                {
                    return Ok(FrameExit::RefreshBindings);
                }
                self.active.slow_flags = 0;
            }
        }
    }

    #[inline(never)]
    fn handle_segment_miss<const SLOW: bool>(
        &mut self,
        inst: RegInst,
        authority_at_entry: u128,
    ) -> Result<Option<FrameExit>, RuntimeError> {
        // Dispatch opcodes that do not read `reg_code` or `constants` before
        // borrowing/cloning the frame's `Rc<Bytecode>`, avoiding `Rc` traffic
        // on every miss.
        match inst.op {
            RegOp::ClearLocal => {
                self.op_clear_local(inst.a as usize)?;
                return Ok(None);
            }
            RegOp::LoadLocal => {
                self.op_load_local(inst.a, inst.b as usize)?;
                return Ok(None);
            }
            RegOp::StoreLocal => {
                self.op_store_local(inst.a as usize, inst.b)?;
                return Ok(None);
            }
            RegOp::AssignLocal => {
                self.op_assign_local(inst.a as usize, inst.b)?;
                return Ok(None);
            }
            RegOp::LoadThis => {
                self.op_load_this(inst.a)?;
                return Ok(None);
            }
            RegOp::GetPropIndex => {
                self.op_get_prop_index(inst.a, inst.b, inst.c, inst.imm as usize)?;
                return Ok(None);
            }
            RegOp::GetProp => {
                self.op_get_prop(inst.a, inst.b, inst.c, inst.flags)?;
                return Ok(None);
            }
            RegOp::SetProp => {
                self.op_set_prop(inst.a, inst.b, inst.c, inst.imm, inst.flags)?;
                return Ok(None);
            }
            RegOp::SetPropIndex => {
                let discard = (inst.flags & 0x80) != 0;
                self.op_set_prop_index(
                    inst.a,
                    inst.b,
                    inst.c,
                    inst.imm as usize,
                    (inst.flags & 0x01) != 0,
                    discard,
                )?;
                return Ok(None);
            }
            RegOp::CallResolvedGuardedMathUnary => {
                return self.call_resolved_guarded_math_unary(inst.a, inst.b);
            }
            RegOp::Unary => {
                self.op_unary(inst.a, inst.b, decode_unary_op(inst.flags))?;
                return Ok(None);
            }
            RegOp::ToPropertyKeyForAccess => {
                self.op_to_property_key_for_access(inst.a, inst.b)?;
                return Ok(None);
            }
            RegOp::ToNumeric => {
                self.op_to_numeric(inst.a, inst.b)?;
                return Ok(None);
            }
            RegOp::Update => {
                self.op_update(inst.a, inst.b, decode_update_op(inst.flags))?;
                return Ok(None);
            }
            RegOp::UpdateLocal => {
                self.op_update_local(inst.a as usize, decode_update_op(inst.flags))?;
                return Ok(None);
            }
            RegOp::Binary => {
                let assign_dst = (inst.flags & 0x80) != 0;
                let op = decode_binary_op(inst.flags & 0x7f);
                self.op_binary(inst.a, inst.b, inst.c, op, assign_dst)?;
                return Ok(None);
            }
            RegOp::BinaryLocals => {
                let assign_dst = (inst.flags & 0x80) != 0;
                let op = decode_binary_op(inst.flags & 0x7f);
                self.op_binary_locals(inst.a, inst.b as usize, inst.c as usize, op, assign_dst)?;
                return Ok(None);
            }
            RegOp::CompareJumpFalse => {
                self.op_compare_jump_false(
                    inst.a,
                    inst.b,
                    inst.c,
                    decode_binary_op(inst.flags),
                    inst.imm as usize,
                )?;
                return Ok(None);
            }
            RegOp::CompareLocalsJumpFalse => {
                self.op_compare_locals_jump_false(
                    inst.a,
                    inst.b as usize,
                    inst.c as usize,
                    decode_binary_op(inst.flags),
                    inst.imm as usize,
                )?;
                return Ok(None);
            }
            RegOp::LoadLocalOrUndefined => {
                let value = self.load_local_or_undefined(inst.b as usize)?;
                self.write_reg(inst.a, value);
                return Ok(None);
            }
            RegOp::DefineObjectProperty => {
                self.define_object_property(
                    inst.a,
                    inst.b,
                    inst.c,
                    decode_object_property_meta(inst.flags),
                )?;
                return Ok(None);
            }
            RegOp::ForInKeyIsEnumerable => {
                self.for_in_key_is_enumerable(inst.a, inst.b, inst.c)?;
                return Ok(None);
            }
            RegOp::NewObjectLiteral => {
                self.new_object_literal(inst.a);
                return Ok(None);
            }
            RegOp::RequireObjectCoercible => {
                self.require_object_coercible(inst.a)?;
                return Ok(None);
            }
            _ => {}
        }
        let owner = self.clone_current_bytecode();
        let program = FrameProgramView::new(&owner);
        let reg_code = program.reg_code;
        let constants = &program.bytecode.constants;
        match inst.op {
            RegOp::BindingBoundary => {
                let cleanup = (inst.flags & 1) != 0;
                let event = ((inst.flags & 2) != 0).then_some(inst.imm as usize);
                return self.run_binding_boundary(&program, event, cleanup, authority_at_entry);
            }
            RegOp::StoreConstLocal => {
                self.op_store_const_local(
                    constants,
                    inst.a as usize,
                    inst.imm as usize,
                    inst.flags != 0,
                )?;
                return Ok(None);
            }
            RegOp::LoadGlobal => {
                let idx = inst.imm as usize;
                self.op_load_global(inst.a, &reg_code.strings[idx], &reg_code.global_caches[idx])?;
                return Ok(None);
            }
            RegOp::StoreGlobalStrict => {
                let idx = inst.imm as usize;
                self.op_store_global_strict(
                    inst.a,
                    &reg_code.strings[idx],
                    &reg_code.global_caches[idx],
                )?;
                return Ok(None);
            }
            RegOp::StoreGlobalSloppy => {
                let idx = inst.imm as usize;
                self.op_store_global_sloppy(
                    inst.b as usize,
                    inst.a,
                    &reg_code.strings[idx],
                    &reg_code.global_caches[idx],
                )?;
                return Ok(None);
            }
            RegOp::StoreLocalOrGlobalSloppy => {
                let idx = inst.imm as usize;
                self.op_store_local_or_global_sloppy(
                    inst.b as usize,
                    inst.a,
                    &reg_code.strings[idx],
                    &reg_code.global_caches[idx],
                )?;
                return Ok(None);
            }
            RegOp::UpdateGlobal => {
                let idx = inst.imm as usize;
                let op = decode_update_op(inst.flags & 0x03);
                let kind = inst.flags >> 2;
                self.op_update_global(
                    kind,
                    inst.b as usize,
                    op,
                    &reg_code.strings[idx],
                    &reg_code.global_caches[idx],
                )?;
                return Ok(None);
            }
            RegOp::GetPropNamed => {
                let site = &reg_code.named_get_sites[inst.imm as usize];
                self.op_get_prop_named(program.bytecode, inst.a, inst.b, site)?;
                return Ok(None);
            }
            RegOp::GetThisPropNamed => {
                let site = &reg_code.named_get_sites[inst.imm as usize];
                self.op_get_this_prop_named(program.bytecode, inst.a, site)?;
                return Ok(None);
            }
            RegOp::GetThisMethodNamed => {
                let site = &reg_code.named_get_sites[inst.imm as usize];
                self.op_get_this_method_named(program.bytecode, inst.a, site)?;
                return Ok(None);
            }
            RegOp::GetMethodNamed => {
                let site = &reg_code.named_get_sites[inst.imm as usize];
                self.op_get_method_named(program.bytecode, inst.a, inst.b, inst.c, site)?;
                return Ok(None);
            }
            RegOp::SetPropNamed => {
                let site = &reg_code.named_set_sites[inst.imm as usize];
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
                return Ok(None);
            }
            RegOp::BinaryLocalConst => {
                let assign_dst = (inst.flags & 0x80) != 0;
                let op = decode_binary_op(inst.flags & 0x7f);
                self.op_binary_local_const(
                    constants,
                    inst.a,
                    inst.b as usize,
                    inst.c as usize,
                    op,
                    assign_dst,
                )?;
                return Ok(None);
            }
            RegOp::BinaryGlobal => {
                let op = decode_binary_op(inst.flags & 0x1f);
                let rhs_kind = inst.flags >> 5;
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
                return Ok(None);
            }
            RegOp::CompareLocalConstJumpFalse => {
                self.op_compare_local_const_jump_false(
                    constants,
                    inst.a,
                    inst.b as usize,
                    inst.c as usize,
                    decode_binary_op(inst.flags),
                    inst.imm as usize,
                )?;
                return Ok(None);
            }
            RegOp::CompareGlobalConstJumpFalse => {
                let str_idx = inst.b as usize;
                self.op_compare_global_const_jump_false(
                    constants,
                    inst.a,
                    &reg_code.strings[str_idx],
                    &reg_code.global_caches[str_idx],
                    inst.c as usize,
                    decode_binary_op(inst.flags),
                    inst.imm as usize,
                )?;
                return Ok(None);
            }
            _ => {}
        }
        let exit = self.run_general_op(inst, &program)?;
        if exit.is_some() {
            return Ok(exit);
        }
        self.verify_binding_authority();
        if SLOW && self.active.authoritative_slots != authority_at_entry {
            return Ok(Some(FrameExit::RefreshBindings));
        }
        Ok(None)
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
