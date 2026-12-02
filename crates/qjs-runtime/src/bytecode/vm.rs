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
use inline_data::SegmentFrame;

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

            let slow_inst: RegInst = 'segment: {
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
                let stack_policy = &self.runtime.stack_policy;
                let reg_code = &bytecode.reg_code;
                let code: &[RegInst] = &reg_code.insts;
                let constants: &[Value] = &bytecode.constants;
                let mut seg = SegmentFrame {
                    regs,
                    prefix,
                    header,
                    active: &mut self.active,
                    bytecode,
                    realm,
                    root_env,
                    is_root,
                };

                'dispatch: loop {
                    #[cfg(debug_assertions)]
                    inline_data::verify_dispatch_interval_inner::<SLOW>(
                        seg.active,
                        seg.header,
                        seg.bytecode,
                        authority_at_entry,
                        pc,
                        code,
                    );
                    let Some(&inst) = code.get(pc) else {
                        self.storage.frames[top_idx].pc = pc as u32;
                        return Err(RuntimeError {
                            thrown: None,
                            message: "bytecode instruction pointer out of bounds".to_owned(),
                        });
                    };
                    pc += 1;
                    #[cfg(feature = "perf-counters")]
                    crate::diagnostics::update(|c| c.executed_ops += 1);

                    match inst.op {
                        RegOp::BindingBoundary => {
                            crate::diagnostics::count!(binding_boundary_events);
                            crate::diagnostics::count!(dispatched_general_ops);
                            if SLOW {
                                let admission = AdmissionContext {
                                    creation: resolve_frame_creation(
                                        is_root,
                                        seg.header.flags,
                                        root_env,
                                        seg.prefix,
                                        seg.header.service.owner.get().map(|b| &**b),
                                    ),
                                    has_scope_cursor: resolve_frame_scope_cursor(
                                        is_root,
                                        seg.header.flags,
                                        root_env,
                                        seg.header,
                                    )
                                    .is_some(),
                                    has_global_root: (seg.header.flags & HAS_GLOBAL_ROOT) != 0,
                                };
                                if !seg.active.has_binding_scope()
                                    && seg.active.active_reference_count == 0
                                    && ((inst.flags & 2) == 0
                                        || bytecode
                                            .binding_plan
                                            .references
                                            .try_elide_event_inline(inst.imm as usize, admission))
                                {
                                    continue 'dispatch;
                                }
                                break 'segment inst;
                            }
                            continue 'dispatch;
                        }
                        RegOp::LoadConst => {
                            crate::diagnostics::count!(dispatched_load_const_ops);
                            let index = inst.imm as usize;
                            if seg.try_constant(constants, inst.a, index) {
                                continue 'dispatch;
                            }
                            break 'segment inst;
                        }
                        RegOp::Dup => {
                            crate::diagnostics::count!(dispatched_stack_ops);
                            seg.inline_dup(inst.a, inst.b);
                            continue 'dispatch;
                        }
                        RegOp::ClearReg => {
                            crate::diagnostics::count!(dispatched_stack_ops);
                            seg.write_reg(inst.a, Value::Undefined);
                            continue 'dispatch;
                        }
                        RegOp::ClearLocal => {
                            crate::diagnostics::count!(dispatched_general_ops);
                            if seg.try_fast_clear_local(inst.a as usize) {
                                continue 'dispatch;
                            }
                            break 'segment inst;
                        }
                        RegOp::LoadLocal => {
                            crate::diagnostics::count!(dispatched_local_binding_ops);
                            crate::diagnostics::count!(dispatched_load_local_ops);
                            let slot = inst.b as usize;
                            if seg.try_private_load(inst.a, slot) {
                                continue 'dispatch;
                            }
                            break 'segment inst;
                        }
                        RegOp::StoreLocal => {
                            crate::diagnostics::count!(dispatched_local_binding_ops);
                            crate::diagnostics::count!(dispatched_store_local_ops);
                            let slot = inst.a as usize;
                            if seg.try_private_store(slot, inst.b, false) {
                                continue 'dispatch;
                            }
                            break 'segment inst;
                        }
                        RegOp::AssignLocal => {
                            crate::diagnostics::count!(dispatched_local_binding_ops);
                            crate::diagnostics::count!(dispatched_assign_local_ops);
                            let slot = inst.a as usize;
                            if seg.try_private_store(slot, inst.b, true) {
                                continue 'dispatch;
                            }
                            break 'segment inst;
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
                            if seg.try_store_const_local(constants, slot, const_idx, assign) {
                                continue 'dispatch;
                            }
                            break 'segment inst;
                        }
                        RegOp::LoadThis => {
                            crate::diagnostics::count!(dispatched_global_binding_ops);
                            if (seg.header.flags & DIRECT_EVAL_WITH_STACK) == 0
                                && let Some(receiver) = seg.initialized_receiver()
                            {
                                let value =
                                    crate::bytecode::vm_bindings::clone_local_value(receiver);
                                seg.write_reg(inst.a, value);
                                continue 'dispatch;
                            }
                            break 'segment inst;
                        }
                        RegOp::LoadGlobal => {
                            crate::diagnostics::count!(dispatched_global_binding_ops);
                            let idx = inst.imm as usize;
                            if seg.try_fast_load_global(inst.a, &reg_code.global_caches[idx]) {
                                continue 'dispatch;
                            }
                            break 'segment inst;
                        }
                        RegOp::StoreGlobalStrict => {
                            crate::diagnostics::count!(dispatched_global_binding_ops);
                            let idx = inst.imm as usize;
                            if seg
                                .try_fast_store_global_strict(inst.a, &reg_code.global_caches[idx])
                            {
                                continue 'dispatch;
                            }
                            break 'segment inst;
                        }
                        RegOp::StoreGlobalSloppy => {
                            crate::diagnostics::count!(dispatched_global_binding_ops);
                            let idx = inst.imm as usize;
                            if seg.try_fast_store_global_sloppy(
                                inst.b,
                                inst.a,
                                &reg_code.global_caches[idx],
                            ) {
                                continue 'dispatch;
                            }
                            break 'segment inst;
                        }
                        RegOp::StoreLocalOrGlobalSloppy => {
                            crate::diagnostics::count!(dispatched_global_binding_ops);
                            let idx = inst.imm as usize;
                            if seg.try_fast_store_local_or_global_sloppy(
                                inst.b,
                                inst.a,
                                &reg_code.global_caches[idx],
                            ) {
                                continue 'dispatch;
                            }
                            break 'segment inst;
                        }
                        RegOp::UpdateGlobal => {
                            crate::diagnostics::count!(dispatched_global_binding_ops);
                            crate::diagnostics::count!(dispatched_numeric_ops);
                            let idx = inst.imm as usize;
                            let op = decode_update_op(inst.flags & 0x03);
                            let kind = inst.flags >> 2;
                            if seg.try_fast_update_global(
                                kind,
                                inst.b,
                                op,
                                &reg_code.global_caches[idx],
                            ) {
                                continue 'dispatch;
                            }
                            break 'segment inst;
                        }
                        RegOp::GetPropNamed => {
                            crate::diagnostics::count!(dispatched_named_property_ops);
                            crate::diagnostics::count!(named_property_reads);
                            let site = &reg_code.named_get_sites[inst.imm as usize];
                            if seg.try_fast_get_named(inst.a, inst.b, site) {
                                continue 'dispatch;
                            }
                            break 'segment inst;
                        }
                        RegOp::GetThisPropNamed => {
                            crate::diagnostics::count!(dispatched_named_property_ops);
                            crate::diagnostics::count!(named_property_reads);
                            let site = &reg_code.named_get_sites[inst.imm as usize];
                            if seg.try_fast_get_this_named(inst.a, site) {
                                continue 'dispatch;
                            }
                            break 'segment inst;
                        }
                        RegOp::GetThisMethodNamed => {
                            crate::diagnostics::count!(dispatched_named_property_ops);
                            crate::diagnostics::count!(named_property_reads);
                            let site = &reg_code.named_get_sites[inst.imm as usize];
                            if seg.try_fast_get_this_method_named(inst.a, site) {
                                continue 'dispatch;
                            }
                            break 'segment inst;
                        }
                        RegOp::GetMethodNamed => {
                            crate::diagnostics::count!(dispatched_named_property_ops);
                            crate::diagnostics::count!(named_property_reads);
                            let site = &reg_code.named_get_sites[inst.imm as usize];
                            if seg.try_fast_get_method_named(inst.a, inst.b, inst.c, site) {
                                continue 'dispatch;
                            }
                            break 'segment inst;
                        }
                        RegOp::SetPropNamed => {
                            crate::diagnostics::count!(dispatched_named_property_ops);
                            crate::diagnostics::count!(named_property_writes);
                            let site = &reg_code.named_set_sites[inst.imm as usize];
                            if seg.try_fast_set_named(inst.a, inst.b, inst.c, site, inst.flags) {
                                continue 'dispatch;
                            }
                            break 'segment inst;
                        }
                        RegOp::GetPropIndex => {
                            crate::diagnostics::count!(dispatched_computed_property_ops);
                            crate::diagnostics::count!(computed_property_reads);
                            let index = inst.imm as usize;
                            if seg.try_fast_get_index(inst.a, inst.b, inst.c, index) {
                                continue 'dispatch;
                            }
                            break 'segment inst;
                        }
                        RegOp::GetProp => {
                            crate::diagnostics::count!(dispatched_computed_property_ops);
                            crate::diagnostics::count!(computed_property_reads);
                            if seg.try_fast_get_prop(inst.a, inst.b, inst.c, inst.flags) {
                                continue 'dispatch;
                            }
                            break 'segment inst;
                        }
                        RegOp::SetProp => {
                            crate::diagnostics::count!(dispatched_computed_property_ops);
                            crate::diagnostics::count!(computed_property_writes);
                            if seg.try_fast_set_prop(inst.a, inst.b, inst.c, inst.imm, inst.flags) {
                                continue 'dispatch;
                            }
                            break 'segment inst;
                        }
                        RegOp::SetPropIndex => {
                            crate::diagnostics::count!(dispatched_computed_property_ops);
                            crate::diagnostics::count!(computed_property_writes);
                            let discard = (inst.flags & 0x80) != 0;
                            let index = inst.imm as usize;
                            if seg.try_fast_set_index(inst.a, inst.b, inst.c, index, discard) {
                                continue 'dispatch;
                            }
                            break 'segment inst;
                        }
                        RegOp::Call => {
                            crate::diagnostics::count!(dispatched_call_construct_ops);
                            let argc = inst.imm as usize;
                            let discard = (inst.flags & 0x40) != 0;
                            let eff_dst = if discard { NO_REG } else { inst.a };
                            if matches!(
                                seg.peek_reg(inst.b),
                                Value::Function(f) if f.native_entry.is_some()
                            ) && super::vm_fast_native::try_fast_native_slice_call_in_regs(
                                seg.regs,
                                seg.realm,
                                eff_dst,
                                None,
                                inst.b,
                                inst.b + 1,
                                argc,
                            ) {
                                continue 'dispatch;
                            }
                            break 'segment inst;
                        }
                        RegOp::CallLocal | RegOp::CallGlobal | RegOp::New => {
                            crate::diagnostics::count!(dispatched_call_construct_ops);
                            break 'segment inst;
                        }
                        RegOp::CallResolved => {
                            crate::diagnostics::count!(dispatched_call_construct_ops);
                            let argc = inst.imm as usize;
                            let discard = (inst.flags & 0x40) != 0;
                            let eff_dst = if discard { NO_REG } else { inst.a };
                            if matches!(
                                seg.peek_reg(inst.b + 1),
                                Value::Function(f) if f.native_entry.is_some()
                            ) && super::vm_fast_native::try_fast_native_slice_call_in_regs(
                                seg.regs,
                                seg.realm,
                                eff_dst,
                                Some(inst.b),
                                inst.b + 1,
                                inst.b + 2,
                                argc,
                            ) {
                                continue 'dispatch;
                            }
                            break 'segment inst;
                        }
                        RegOp::CallResolvedGuardedMathUnary => {
                            crate::diagnostics::count!(dispatched_call_construct_ops);
                            if super::vm_call::try_guarded_math_unary_in_regs(
                                seg.regs, inst.a, inst.b,
                            ) {
                                continue 'dispatch;
                            }
                            break 'segment inst;
                        }
                        RegOp::Unary => {
                            crate::diagnostics::count!(dispatched_numeric_ops);
                            let op = decode_unary_op(inst.flags);
                            if seg.try_number_unary(inst.a, inst.b, op) {
                                continue 'dispatch;
                            }
                            break 'segment inst;
                        }
                        RegOp::ToPropertyKeyForAccess => {
                            crate::diagnostics::count!(dispatched_computed_property_ops);
                            if seg.try_fast_to_property_key_for_access(inst.a, inst.b) {
                                continue 'dispatch;
                            }
                            break 'segment inst;
                        }
                        RegOp::ToNumeric => {
                            crate::diagnostics::count!(dispatched_numeric_ops);
                            if matches!(seg.peek_reg(inst.b), Value::Number(_)) {
                                if inst.a != inst.b {
                                    let v = seg.take_reg(inst.b);
                                    seg.write_reg(inst.a, v);
                                }
                                continue 'dispatch;
                            }
                            break 'segment inst;
                        }
                        RegOp::Update => {
                            crate::diagnostics::count!(dispatched_numeric_ops);
                            let op = decode_update_op(inst.flags);
                            if let Value::Number(number) = seg.peek_reg(inst.b) {
                                let next = match op {
                                    qjs_ast::UpdateOp::Increment => *number + 1.0,
                                    qjs_ast::UpdateOp::Decrement => *number - 1.0,
                                };
                                if inst.a != inst.b {
                                    let _ = seg.take_reg(inst.b);
                                }
                                seg.write_reg(inst.a, Value::Number(next));
                                continue 'dispatch;
                            }
                            break 'segment inst;
                        }
                        RegOp::UpdateLocal => {
                            crate::diagnostics::count!(dispatched_numeric_ops);
                            let slot = inst.a as usize;
                            let op = decode_update_op(inst.flags);
                            if seg.active.active_reference_count == 0
                                && seg.try_update_local_number(slot, op)
                            {
                                continue 'dispatch;
                            }
                            break 'segment inst;
                        }
                        RegOp::Binary => {
                            crate::diagnostics::count!(dispatched_numeric_ops);
                            let assign_dst = (inst.flags & 0x80) != 0;
                            let op = decode_binary_op(inst.flags & 0x7f);
                            if seg.try_number_binary(inst.a, inst.b, inst.c, op, assign_dst) {
                                continue 'dispatch;
                            }
                            break 'segment inst;
                        }
                        RegOp::BinaryLocals => {
                            crate::diagnostics::count!(dispatched_numeric_ops);
                            let assign_dst = (inst.flags & 0x80) != 0;
                            let op = decode_binary_op(inst.flags & 0x7f);
                            if seg.try_binary_locals(
                                inst.a,
                                inst.b as usize,
                                inst.c as usize,
                                op,
                                assign_dst,
                            ) {
                                continue 'dispatch;
                            }
                            break 'segment inst;
                        }
                        RegOp::BinaryLocalConst => {
                            crate::diagnostics::count!(dispatched_numeric_ops);
                            let assign_dst = (inst.flags & 0x80) != 0;
                            let op = decode_binary_op(inst.flags & 0x7f);
                            if seg.try_binary_local_const(
                                constants,
                                inst.a,
                                inst.b as usize,
                                inst.c as usize,
                                op,
                                assign_dst,
                            ) {
                                continue 'dispatch;
                            }
                            break 'segment inst;
                        }
                        RegOp::BinaryGlobal => {
                            crate::diagnostics::count!(dispatched_numeric_ops);
                            let op = decode_binary_op(inst.flags & 0x1f);
                            let rhs_kind = inst.flags >> 5;
                            if seg.try_binary_global(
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
                            break 'segment inst;
                        }
                        RegOp::CompareJumpFalse => {
                            crate::diagnostics::count!(dispatched_branch_return_ops);
                            let op = decode_binary_op(inst.flags);
                            let target = inst.imm as usize;
                            if let Some(cond) = seg.try_number_compare(inst.a, inst.b, inst.c, op) {
                                if !cond {
                                    if target < pc {
                                        crate::diagnostics::count!(loop_backedges);
                                        if let Err(err) = stack_policy.poll_interrupt() {
                                            self.storage.frames[top_idx].pc = pc as u32;
                                            return Err(err);
                                        }
                                    }
                                    pc = target;
                                }
                                continue 'dispatch;
                            }
                            break 'segment inst;
                        }
                        RegOp::CompareLocalsJumpFalse => {
                            crate::diagnostics::count!(dispatched_branch_return_ops);
                            let op = decode_binary_op(inst.flags);
                            let target = inst.imm as usize;
                            if let Some(cond) =
                                seg.try_compare_locals_numbers(inst.b as usize, inst.c as usize, op)
                            {
                                if !cond {
                                    seg.write_reg(inst.a, Value::Boolean(false));
                                    if target < pc {
                                        crate::diagnostics::count!(loop_backedges);
                                        if let Err(err) = stack_policy.poll_interrupt() {
                                            self.storage.frames[top_idx].pc = pc as u32;
                                            return Err(err);
                                        }
                                    }
                                    pc = target;
                                }
                                continue 'dispatch;
                            }
                            break 'segment inst;
                        }
                        RegOp::CompareLocalConstJumpFalse => {
                            crate::diagnostics::count!(dispatched_branch_return_ops);
                            let op = decode_binary_op(inst.flags);
                            let target = inst.imm as usize;
                            if let Some(cond) = seg.try_compare_local_const_numbers(
                                constants,
                                inst.b as usize,
                                inst.c as usize,
                                op,
                            ) {
                                if !cond {
                                    seg.write_reg(inst.a, Value::Boolean(false));
                                    if target < pc {
                                        crate::diagnostics::count!(loop_backedges);
                                        if let Err(err) = stack_policy.poll_interrupt() {
                                            self.storage.frames[top_idx].pc = pc as u32;
                                            return Err(err);
                                        }
                                    }
                                    pc = target;
                                }
                                continue 'dispatch;
                            }
                            break 'segment inst;
                        }
                        RegOp::CompareGlobalConstJumpFalse => {
                            crate::diagnostics::count!(dispatched_branch_return_ops);
                            let op = decode_binary_op(inst.flags);
                            let target = inst.imm as usize;
                            let str_idx = inst.b as usize;
                            if let Some(cond) = seg.try_compare_global_const_numbers(
                                constants,
                                &reg_code.global_caches[str_idx],
                                inst.c as usize,
                                op,
                            ) {
                                if !cond {
                                    seg.write_reg(inst.a, Value::Boolean(false));
                                    if target < pc {
                                        crate::diagnostics::count!(loop_backedges);
                                        if let Err(err) = stack_policy.poll_interrupt() {
                                            self.storage.frames[top_idx].pc = pc as u32;
                                            return Err(err);
                                        }
                                    }
                                    pc = target;
                                }
                                continue 'dispatch;
                            }
                            break 'segment inst;
                        }
                        RegOp::Jump => {
                            crate::diagnostics::count!(dispatched_branch_return_ops);
                            let target = inst.imm as usize;
                            if target >= pc {
                                pc = target;
                                continue 'dispatch;
                            }
                            crate::diagnostics::count!(loop_backedges);
                            if let Err(err) = stack_policy.poll_interrupt() {
                                self.storage.frames[top_idx].pc = pc as u32;
                                return Err(err);
                            }
                            pc = target;
                            continue 'dispatch;
                        }
                        RegOp::JumpIfFalse => {
                            crate::diagnostics::count!(dispatched_branch_return_ops);
                            if !is_truthy(seg.peek_reg(inst.a)) {
                                let target = inst.imm as usize;
                                if target < pc {
                                    crate::diagnostics::count!(loop_backedges);
                                    if let Err(err) = stack_policy.poll_interrupt() {
                                        self.storage.frames[top_idx].pc = pc as u32;
                                        return Err(err);
                                    }
                                }
                                pc = target;
                            }
                            continue 'dispatch;
                        }
                        RegOp::JumpIfTrue => {
                            crate::diagnostics::count!(dispatched_branch_return_ops);
                            if is_truthy(seg.peek_reg(inst.a)) {
                                let target = inst.imm as usize;
                                if target < pc {
                                    crate::diagnostics::count!(loop_backedges);
                                    if let Err(err) = stack_policy.poll_interrupt() {
                                        self.storage.frames[top_idx].pc = pc as u32;
                                        return Err(err);
                                    }
                                }
                                pc = target;
                            }
                            continue 'dispatch;
                        }
                        RegOp::JumpIfNotNullish => {
                            crate::diagnostics::count!(dispatched_branch_return_ops);
                            if !matches!(seg.peek_reg(inst.a), Value::Null | Value::Undefined) {
                                let target = inst.imm as usize;
                                if target < pc {
                                    crate::diagnostics::count!(loop_backedges);
                                    if let Err(err) = stack_policy.poll_interrupt() {
                                        self.storage.frames[top_idx].pc = pc as u32;
                                        return Err(err);
                                    }
                                }
                                pc = target;
                            }
                            continue 'dispatch;
                        }
                        RegOp::RequireObjectCoercible => {
                            crate::diagnostics::count!(dispatched_general_ops);
                            if !matches!(seg.peek_reg(inst.a), Value::Undefined | Value::Null) {
                                continue 'dispatch;
                            }
                            break 'segment inst;
                        }
                        RegOp::RequireCallable => {
                            crate::diagnostics::count!(dispatched_general_ops);
                            if matches!(seg.peek_reg(inst.a), Value::Function(_)) {
                                continue 'dispatch;
                            }
                            break 'segment inst;
                        }
                        RegOp::Typeof => {
                            crate::diagnostics::count!(dispatched_general_ops);
                            seg.inline_typeof(inst.a, inst.b);
                            continue 'dispatch;
                        }
                        RegOp::NewArray => {
                            crate::diagnostics::count!(dispatched_general_ops);
                            if super::vm_literals::try_new_dense_array_in_regs(
                                seg.regs,
                                seg.realm,
                                inst.a,
                                inst.b as usize,
                                &reg_code.arrays[inst.imm as usize],
                            ) {
                                continue 'dispatch;
                            }
                            break 'segment inst;
                        }
                        RegOp::NewConstArray => {
                            crate::diagnostics::count!(dispatched_general_ops);
                            super::vm_literals::new_const_array_in_regs(
                                seg.regs,
                                seg.realm,
                                inst.a,
                                &reg_code.const_arrays[inst.imm as usize],
                            );
                            continue 'dispatch;
                        }
                        RegOp::NewObjectLiteral => {
                            crate::diagnostics::count!(dispatched_general_ops);
                            if super::vm_literals::try_new_object_literal_in_regs(
                                seg.regs, seg.realm, inst.a,
                            ) {
                                continue 'dispatch;
                            }
                            break 'segment inst;
                        }
                        RegOp::NewObjectDataLiteral => {
                            crate::diagnostics::count!(dispatched_general_ops);
                            if super::vm_literals::try_new_object_data_literal_in_regs(
                                seg.regs,
                                seg.realm,
                                inst.a,
                                inst.b as usize,
                                &reg_code.object_shapes[inst.imm as usize],
                            ) {
                                continue 'dispatch;
                            }
                            break 'segment inst;
                        }
                        RegOp::ForInKeyIsEnumerable => {
                            crate::diagnostics::count!(dispatched_general_ops);
                            if seg.try_fast_for_in_key_is_enumerable(inst.a, inst.b, inst.c) {
                                continue 'dispatch;
                            }
                            break 'segment inst;
                        }
                        RegOp::Return => {
                            crate::diagnostics::count!(dispatched_branch_return_ops);
                            break 'segment inst;
                        }
                        _ => {
                            crate::diagnostics::count!(dispatched_general_ops);
                            break 'segment inst;
                        }
                    }
                }
            };

            // Outside `'segment`: `regs` borrow is ended; handle fast frame
            // transitions inline and route cold misses out-of-line so the
            // dispatch frame stays compact.
            self.storage.frames[top_idx].pc = pc as u32;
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
