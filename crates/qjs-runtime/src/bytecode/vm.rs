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
use super::frame_bank::{DIRECT_EVAL_WITH_STACK, HAS_GLOBAL_ROOT, PREFIX, REFERENCE_HOOKS};
use super::frame_program::{FrameBytecode, FrameProgramView};
use super::frame_stack::FrameExit;
use super::ir::{Bytecode, NamedPropertyCache};
use super::reference_admission::AdmissionContext;
use super::reg_code::{
    FLAG_BIN_ASSIGN_DST, FLAG_BIN_LHS_LOCAL, FLAG_BIN_OP_MASK, FLAG_BIN_RHS_LOCAL, FLAG_SRC_LOCAL,
    NO_REG, RegInst, RegOp, decode_binary_op, decode_object_property_meta, decode_update_op,
};
use super::verified_code::{
    FetchStep, PcIdx, RegIdx, VerifiedCursor, VerifiedRegs, VerifiedTables,
};
use super::vm_props::{array_index_from_number, get_property, get_property_key};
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
mod inline_specialized;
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
    let mut vm = match Vm::try_with_frame_bytecode(
        FrameBytecode::Borrowed(bytecode),
        runtime,
        env,
        upvalues,
        with_stack,
        None,
        call_inputs,
    ) {
        Ok(vm) => vm,
        Err(err) => {
            return FunctionBytecodeResult {
                value: Err(err),
                bound_this: None,
            };
        }
    };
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
    direct_call_slots: Option<DirectCallSlots<'_>>,
    call_inputs: Option<crate::function::CallInputs<'_>>,
) -> Result<Value, RuntimeError> {
    let mut vm = Vm::try_with_frame_bytecode(
        FrameBytecode::Borrowed(bytecode),
        runtime,
        env,
        upvalues,
        with_stack,
        direct_call_slots,
        call_inputs,
    )?;
    vm.set_direct_eval_with_stack(false);
    vm.run()
}

/// Executes an admitted direct-leaf JS function (or direct-construct class/fn)
/// on the parked shared `FrameStorage` when active, or on a pooled
/// `FrameStorage` at depth 0 for host entry — using the same `CLEAN_SIMPLE`
/// frame push as JS->JS calls with zero `ActivationContext`, `DirectCallSlots`,
/// or `ColdFrame` allocation.
#[inline]
pub(super) fn eval_shared_stack_direct_leaf(
    callee: Value,
    this_value: Value,
    target: Option<Value>,
    arguments: &[Value],
    runtime: &mut crate::context::RuntimeServices,
    raw_kind: u8,
    is_construct: bool,
) -> Result<Value, RuntimeError> {
    let mut vm = push_shared_stack_direct_leaf(
        callee,
        this_value,
        target,
        arguments,
        runtime,
        raw_kind,
        is_construct,
    )?;
    let result = vm.run();
    if result.is_ok() {
        finish_shared_stack_direct_leaf(&mut vm);
    }
    result
}

#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline)]
fn push_shared_stack_direct_leaf<'s>(
    callee: Value,
    this_value: Value,
    target: Option<Value>,
    arguments: &[Value],
    runtime: &'s mut crate::context::RuntimeServices,
    raw_kind: u8,
    is_construct: bool,
) -> Result<Vm<'static, 's>, RuntimeError> {
    let Value::Function(ref func) = callee else {
        unreachable!("eval_shared_stack_direct_leaf requires a Function callee");
    };
    let (width, uses_this, lexical_this, copy_count, identity_params) = {
        let bc = func
            .bytecode
            .as_deref()
            .expect("checked direct-leaf bytecode");
        let tpl = bc
            .direct_leaf_template()
            .expect("checked direct-leaf template");
        (
            usize::from(tpl.num_registers),
            tpl.uses_this,
            func.lexical_this,
            arguments.len().min(tpl.param_slots.len()),
            tpl.param_slots_are_identity,
        )
    };
    let recv = if is_construct {
        this_value
    } else {
        super::frame_bank::receiver(func, Some(this_value), uses_this, runtime)
    };
    let boundary_depth = Vm::prepare_active_storage(runtime);
    let base_flags = if is_construct {
        super::frame_bank::CONSTRUCT
    } else {
        0
    };
    let callee_base = match runtime.active_storage.push_clean_direct_leaf(
        callee,
        recv,
        target,
        width,
        arguments.len(),
        NO_REG,
        base_flags,
        0,
        lexical_this,
    ) {
        Ok(base) => base,
        Err(err) => {
            if boundary_depth == 0 {
                let storage = std::mem::take(&mut runtime.active_storage);
                runtime.frame_stacks.put(storage);
            }
            return Err(err);
        }
    };
    if copy_count > 0 {
        if identity_params {
            let callee_regs =
                &mut runtime.active_storage.registers[callee_base..callee_base + copy_count];
            for (dst_slot, arg) in callee_regs.iter_mut().zip(arguments.iter()) {
                // Fresh callee window is guaranteed `Value::Undefined` by `push_clean_direct_leaf`,
                // and identity parameter slots `0..copy_count` are pairwise distinct.
                super::frame_bank::store_into_undefined_slot(
                    dst_slot,
                    super::vm_bindings::clone_local_value(arg),
                );
            }
        } else {
            let (before, callee_tail) = runtime.active_storage.registers.split_at_mut(callee_base);
            let Value::Function(callee_fn) = &before[callee_base - PREFIX] else {
                unreachable!("pushed direct-leaf callee");
            };
            let param_slots = &callee_fn
                .bytecode
                .as_deref()
                .expect("checked bytecode")
                .direct_leaf_template()
                .expect("checked template")
                .param_slots;
            for (slot, arg) in param_slots.iter().take(copy_count).zip(arguments.iter()) {
                // Fresh callee window is guaranteed `Value::Undefined` by `push_clean_direct_leaf`,
                // and `compute_direct_leaf_template` rejects duplicate parameter slots.
                super::frame_bank::store_into_undefined_slot(
                    &mut callee_tail[*slot as usize],
                    super::vm_bindings::clone_local_value(arg),
                );
            }
        }
    }
    let mut vm = Vm {
        runtime,
        root_bytecode: None,
        root_env: None,
        active: ActiveFrameCache::default(),
        boundary_depth,
    };
    vm.finalize_direct_leaf_push_from_top(raw_kind);
    Ok(vm)
}

#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline)]
fn finish_shared_stack_direct_leaf(vm: &mut Vm<'_, '_>) {
    let boundary_depth = vm.boundary_depth;
    let storage = &mut vm.runtime.active_storage;
    if storage.frames.len() == boundary_depth + 1
        && (storage.frames[boundary_depth].flags & super::frame_bank::CLEAN_SIMPLE) != 0
    {
        let base = storage.frames[boundary_depth].service.base as usize;
        let frame_width = storage.frames[boundary_depth].width as usize;
        let (before_frame, frame_tail) = storage.registers.split_at_mut(base);
        let prefix = &before_frame[base - PREFIX..base];
        let bc = frame_access::resolve_frame_bytecode(
            false,
            None,
            prefix,
            storage.frames[boundary_depth].program.as_deref(),
        );
        super::frame_bank::clear_written(
            &mut frame_tail[..frame_width],
            &bc.reg_code.written_ranges,
            storage.poison,
        );
        let _ = storage.pop();
    }
}

pub(super) const SLOW_SCOPES: u8 = 1;
pub(super) const SLOW_AUTHORITY: u8 = 1 << 1;
pub(super) const NO_BINDING_SCOPE: u16 = u16::MAX;

/// Single concrete register VM driving `RuntimeServices::active_storage`.
pub(super) struct Vm<'a, 's> {
    pub(super) runtime: &'s mut crate::context::RuntimeServices,
    pub(super) root_bytecode: Option<&'a Bytecode>,
    pub(super) root_env: Option<Box<crate::context::ActivationContext>>,
    pub(super) active: ActiveFrameCache,
    pub(super) boundary_depth: usize,
}

impl Drop for Vm<'_, '_> {
    fn drop(&mut self) {
        if let Some(bc) = self.root_bytecode {
            bc.release_active_root();
        }
        if self.runtime.active_storage.frames.len() > self.boundary_depth {
            let general = self.runtime.frame_stacks.general();
            self.runtime
                .active_storage
                .unwind_to(self.boundary_depth, &general);
        }
        if self.boundary_depth == 0
            && (self.runtime.active_storage.registers.capacity() > 0
                || self.runtime.active_storage.frames.capacity() > 0)
        {
            debug_assert!(self.runtime.active_storage.frames.is_empty());
            let storage = std::mem::take(&mut self.runtime.active_storage);
            self.runtime.frame_stacks.put(storage);
        }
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
            let top_idx = self.runtime.active_storage.frames.len() - 1;
            let flags = self.runtime.active_storage.frames[top_idx].flags;
            if (self.active.has_binding_scope() || (flags & REFERENCE_HOOKS) != 0) != SLOW {
                return Ok(FrameExit::SwitchMode);
            }
            self.verify_binding_authority();
            let authority_at_entry = self.active.authoritative_slots;
            let header = &self.runtime.active_storage.frames[top_idx];
            let base = header.service.base as usize;
            let width = header.width as usize;
            let initial_pc = header.pc as usize;

            let (orig_len, segment_outcome): (usize, Option<(usize, bool, Option<RegInst>)>) = {
                let (before_frame, frame_tail) =
                    self.runtime.active_storage.registers.split_at_mut(base);
                let prefix: &[Value] = &before_frame[base - PREFIX..base];
                let regs: &mut [Value] = &mut frame_tail[..width];
                let is_root = top_idx == self.boundary_depth;
                let root_env = self.root_env.as_deref();
                let (bytecode, realm) = resolve_frame_bytecode_and_realm(
                    is_root,
                    self.root_bytecode,
                    root_env,
                    prefix,
                    header,
                );
                let domain = realm.atoms();
                let interrupt_state = self.runtime.stack_policy.interrupt_state_cell();
                let active = &mut self.active;
                let reg_code = &bytecode.reg_code;
                let orig_len = reg_code.insts().len();
                let constants: &[Value] = &bytecode.constants;
                let header_flags = header.flags;
                let meta = FrameMeta {
                    prefix,
                    header,
                    bytecode,
                    realm,
                    domain,
                    root_env,
                    is_root,
                };

                let outcome = super::verified_code::with_verified_frame_runner(
                    regs,
                    constants,
                    &reg_code.verified,
                    &reg_code.named_get_sites,
                    &reg_code.named_set_sites,
                    &reg_code.global_caches,
                    initial_pc,
                    DispatchSegmentRunner::<SLOW> {
                        active,
                        meta: &meta,
                        reg_code,
                        header_flags,
                        interrupt_state,
                        authority_at_entry,
                    },
                );
                (orig_len, outcome)
            };

            // Outside `'segment`: `regs` borrow and `'brand` scope have ended;
            // handle out-of-bounds sentinel, backedge interrupts, fast frame
            // transitions, and cold segment misses.
            let Some((exit_pc, is_terminal, segment_break)) = segment_outcome else {
                self.runtime.active_storage.frames[top_idx].pc = initial_pc as u32;
                return Err(RuntimeError {
                    thrown: None,
                    message: "bytecode instruction pointer out of bounds".to_owned(),
                });
            };
            if is_terminal && exit_pc > orig_len {
                self.runtime.active_storage.frames[top_idx].pc = orig_len as u32;
                return Err(RuntimeError {
                    thrown: None,
                    message: "bytecode instruction pointer out of bounds".to_owned(),
                });
            }
            self.runtime.active_storage.frames[top_idx].pc = exit_pc as u32;
            let Some(slow_inst) = segment_break else {
                self.runtime.stack_policy.poll_interrupt_slow()?;
                continue 'frame;
            };
            match slow_inst.op {
                RegOp::Return
                    if self.try_fast_return_to_caller(
                        slow_inst.a,
                        (slow_inst.flags & FLAG_SRC_LOCAL) != 0,
                    ) =>
                {
                    continue 'frame;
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
                    } else if let Some(exit) = self.handle_call_or_return_miss(slow_inst)? {
                        match exit {
                            FrameExit::PushedFrame => continue 'frame,
                            other => return Ok(other),
                        }
                    }
                }
                RegOp::Call
                | RegOp::CallResolved
                | RegOp::Return
                | RegOp::CallGlobal
                | RegOp::New => {
                    let res = match slow_inst.op {
                        RegOp::Call => self.call_with_discard(
                            slow_inst.a,
                            slow_inst.b,
                            slow_inst.imm as usize,
                            (slow_inst.flags & 0x40) != 0,
                        ),
                        RegOp::CallResolved => self.call_resolved_with_discard(
                            slow_inst.a,
                            slow_inst.b,
                            slow_inst.imm as usize,
                            (slow_inst.flags & 0x40) != 0,
                        ),
                        _ => self.handle_call_or_return_miss(slow_inst),
                    };
                    if let Some(exit) = res? {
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

    /// Tiny out-of-line call/return miss router kept separate from
    /// [`Self::handle_segment_miss`] so recursive native callbacks
    /// (`Array.prototype.forEach`/`map`/`reduce`) do not carry
    /// `handle_segment_miss`'s large debug stack frame across recursion.
    #[inline(never)]
    fn handle_call_or_return_miss(
        &mut self,
        inst: RegInst,
    ) -> Result<Option<FrameExit>, RuntimeError> {
        match inst.op {
            RegOp::Return => self.inline_return(inst.a, (inst.flags & FLAG_SRC_LOCAL) != 0),
            RegOp::CallLocal => {
                let argc = (inst.flags & 0x03) as usize;
                let discard = (inst.flags & 0x40) != 0;
                self.op_call_local(inst.a, inst.b, inst.c, inst.imm as u16, argc, discard)
            }
            RegOp::CallGlobal => {
                let argc = (inst.flags & 0x03) as usize;
                let discard = (inst.flags & 0x40) != 0;
                self.handle_call_global(inst.a, inst.imm as usize, inst.b, inst.c, argc, discard)
            }
            RegOp::New => {
                let discard = (inst.flags & 0x40) != 0;
                self.construct_with_discard(inst.a, inst.b, inst.imm as usize, discard)
            }
            _ => unreachable!("non-call/return routed to handle_call_or_return_miss"),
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
                self.op_store_local(inst.a as usize, inst.b, (inst.flags & FLAG_SRC_LOCAL) != 0)?;
                return Ok(None);
            }
            RegOp::AssignLocal => {
                self.op_assign_local(inst.a as usize, inst.b, (inst.flags & FLAG_SRC_LOCAL) != 0)?;
                return Ok(None);
            }
            RegOp::LoadThis => {
                self.op_load_this(inst.a)?;
                return Ok(None);
            }
            RegOp::GetPropIndex => {
                self.op_get_prop_index(inst.a, inst.b, inst.c, inst.imm as usize, inst.flags)?;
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
                self.op_set_prop_index(inst.a, inst.b, inst.c, inst.imm as usize, inst.flags)?;
                return Ok(None);
            }
            RegOp::CallResolvedGuardedMathUnary => {
                return self.call_resolved_guarded_math_unary(inst.a, inst.b);
            }
            RegOp::Unary => {
                self.op_unary(inst.a, inst.b, inst.flags)?;
                return Ok(None);
            }
            RegOp::ToPropertyKeyForAccess => {
                self.op_to_property_key_for_access(inst.a, inst.b, inst.flags)?;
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
                self.op_update_local(inst.a as usize, inst.b, inst.flags)?;
                return Ok(None);
            }
            RegOp::Binary | RegOp::Add | RegOp::Sub | RegOp::Mul => {
                let op = decode_binary_op(inst.flags & FLAG_BIN_OP_MASK);
                self.op_binary(inst.a, inst.b, inst.c, op, inst.flags)?;
                return Ok(None);
            }
            RegOp::CompareJumpFalse | RegOp::CmpLtJumpFalse => {
                self.op_compare_jump_false(inst.a, inst.b, inst.c, inst.flags, inst.imm as usize)?;
                return Ok(None);
            }
            RegOp::JumpIfFalse | RegOp::JumpIfTrue | RegOp::JumpIfNotNullish => {
                debug_assert!((inst.flags & FLAG_SRC_LOCAL) != 0);
                self.op_jump_if_local(inst.op, inst.a as usize, inst.imm as usize)?;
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
                self.op_require_object_coercible(inst.a, inst.flags)?;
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
                self.op_get_prop_named(program.bytecode, inst.a, inst.b, inst.c, site, inst.flags)?;
                return Ok(None);
            }
            RegOp::GetThisPropNamed => {
                let site = &reg_code.named_get_sites[inst.imm as usize];
                self.op_get_this_prop_named(program.bytecode, inst.a, site, inst.flags)?;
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
            RegOp::BinaryConst | RegOp::AddConst | RegOp::StrictEqConst => {
                let op = decode_binary_op(inst.flags & FLAG_BIN_OP_MASK);
                self.op_binary_const(constants, inst.a, inst.b, inst.c as usize, op, inst.flags)?;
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
            RegOp::CompareConstJumpFalse | RegOp::CmpConstStrictEqJumpFalse => {
                self.op_compare_const_jump_false(
                    constants,
                    inst.a,
                    inst.b,
                    inst.c as usize,
                    inst.flags,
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
        self.with_context(|env| crate::array::array_like_values_with_env(value, context, env))
    }
}

struct DispatchSegmentRunner<'a, 'c, const SLOW: bool> {
    active: &'a mut ActiveFrameCache,
    meta: &'a FrameMeta<'c>,
    reg_code: &'c super::reg_code::RegCode,
    header_flags: u32,
    interrupt_state: &'a std::cell::Cell<u8>,
    authority_at_entry: u128,
}

impl<'c, const SLOW: bool> super::verified_code::VerifiedSegmentRunner<'c>
    for DispatchSegmentRunner<'_, 'c, SLOW>
{
    type Output = (usize, bool, Option<RegInst>);

    #[cfg_attr(debug_assertions, inline(never))]
    #[cfg_attr(not(debug_assertions), inline(always))]
    fn run<'brand, 'local>(
        self,
        regs: VerifiedRegs<'brand, 'local>,
        cursor: VerifiedCursor<'brand, 'c>,
        tables: VerifiedTables<'brand, 'c>,
    ) -> Self::Output {
        dispatch_segment::<SLOW>(
            regs,
            cursor,
            tables,
            self.active,
            self.meta,
            self.reg_code,
            self.header_flags,
            self.interrupt_state,
            self.authority_at_entry,
        )
    }
}

#[allow(clippy::too_many_arguments)]
#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
fn dispatch_segment<'brand, 'local, 'c, const SLOW: bool>(
    mut regs: VerifiedRegs<'brand, 'local>,
    mut cursor: VerifiedCursor<'brand, 'c>,
    tables: VerifiedTables<'brand, 'c>,
    active: &mut ActiveFrameCache,
    meta: &FrameMeta<'c>,
    reg_code: &'c super::reg_code::RegCode,
    header_flags: u32,
    interrupt_state: &std::cell::Cell<u8>,
    authority_at_entry: u128,
) -> (usize, bool, Option<RegInst>) {
    let _ = authority_at_entry;
    let bytecode = meta.bytecode;
    let realm = meta.realm;
    let prefix = meta.prefix;
    let header = meta.header;
    let root_env = meta.root_env;
    let is_root = meta.is_root;

    let is_interrupt: bool = 'dispatch: loop {
        #[cfg(debug_assertions)]
        inline_data::verify_dispatch_interval_inner::<SLOW>(
            active,
            header,
            bytecode,
            authority_at_entry,
            cursor.pc(),
            reg_code.insts(),
        );
        let inst = match cursor.fetch() {
            FetchStep::Inst(next, inst) => {
                cursor = next;
                inst
            }
            FetchStep::Terminal(exit_pc) => {
                return (exit_pc, true, Some(RegInst::new(RegOp::Unreachable)));
            }
        };
        #[cfg(feature = "perf-counters")]
        crate::diagnostics::update(|c| c.executed_ops += 1);

        let target: PcIdx<'brand> = 'branch: {
            let (num_left, num_right, num_op, num_dst, num_assign_dst): (
                f64,
                f64,
                u8,
                RegIdx<'brand>,
                bool,
            ) = 'num_bin: {
                match inst.op() {
                    RegOp::BindingBoundary => {
                        crate::diagnostics::count!(binding_boundary_events);
                        crate::diagnostics::count!(dispatched_general_ops);
                        if SLOW {
                            let raw = inst.raw();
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
                                && ((raw.flags & 2) == 0
                                    || bytecode
                                        .binding_plan
                                        .references
                                        .try_elide_event_inline(raw.imm as usize, admission))
                            {
                                continue 'dispatch;
                            }
                            break 'dispatch false;
                        }
                        continue 'dispatch;
                    }
                    RegOp::LoadConst => {
                        crate::diagnostics::count!(dispatched_load_const_ops);
                        inline_data::try_constant(
                            &mut regs,
                            tables,
                            inst.reg_a(),
                            inst.const_imm(),
                        );
                        continue 'dispatch;
                    }
                    RegOp::Dup => {
                        crate::diagnostics::count!(dispatched_stack_ops);
                        inline_data::inline_dup(&mut regs, inst.reg_a(), inst.reg_b());
                        continue 'dispatch;
                    }
                    RegOp::ClearReg => {
                        crate::diagnostics::count!(dispatched_stack_ops);
                        super::frame_bank::clear_slot(regs.get_mut(inst.reg_a()));
                        continue 'dispatch;
                    }
                    RegOp::ClearLocal => {
                        crate::diagnostics::count!(dispatched_general_ops);
                        if inline_data::try_fast_clear_local(
                            regs.as_slice_mut(),
                            active,
                            header_flags,
                            inst.reg_a().index(),
                        ) {
                            continue 'dispatch;
                        }
                        break 'dispatch false;
                    }
                    RegOp::LoadLocal => {
                        crate::diagnostics::count!(dispatched_local_binding_ops);
                        crate::diagnostics::count!(dispatched_load_local_ops);
                        if inline_data::try_private_load(
                            &mut regs,
                            active,
                            meta,
                            inst.reg_a(),
                            inst.reg_b(),
                        ) {
                            continue 'dispatch;
                        }
                        break 'dispatch false;
                    }
                    RegOp::StoreLocal | RegOp::AssignLocal => {
                        crate::diagnostics::count!(dispatched_local_binding_ops);
                        let assign = inst.op() == RegOp::AssignLocal;
                        if assign {
                            crate::diagnostics::count!(dispatched_assign_local_ops);
                        } else {
                            crate::diagnostics::count!(dispatched_store_local_ops);
                        }
                        if inline_data::try_private_store(
                            &mut regs,
                            active,
                            meta,
                            inst.reg_a(),
                            inst.reg_b(),
                            assign,
                            (inst.flags() & FLAG_SRC_LOCAL) != 0,
                        ) {
                            continue 'dispatch;
                        }
                        break 'dispatch false;
                    }
                    RegOp::StoreConstLocal => {
                        crate::diagnostics::count!(dispatched_local_binding_ops);
                        let assign = inst.flags() != 0;
                        if assign {
                            crate::diagnostics::count!(dispatched_assign_local_ops);
                        } else {
                            crate::diagnostics::count!(dispatched_store_local_ops);
                        }
                        if inline_data::try_store_const_local(
                            &mut regs,
                            active,
                            meta,
                            tables,
                            inst.reg_a(),
                            inst.const_imm(),
                            assign,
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
                            super::frame_bank::copy_value_into_slot(
                                regs.get_mut(inst.reg_a()),
                                receiver,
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
                        let raw = inst.raw();
                        if raw.op == RegOp::BinaryGlobal {
                            crate::diagnostics::count!(dispatched_numeric_ops);
                        } else {
                            crate::diagnostics::count!(dispatched_global_binding_ops);
                            if raw.op == RegOp::UpdateGlobal {
                                crate::diagnostics::count!(dispatched_numeric_ops);
                            }
                        }
                        if inline_data::try_fast_global_op(
                            regs.as_slice_mut(),
                            active,
                            meta,
                            &raw,
                            reg_code,
                            tables.constants_slice(),
                        ) {
                            continue 'dispatch;
                        }
                        break 'dispatch false;
                    }
                    RegOp::GetPropNamed => {
                        crate::diagnostics::count!(dispatched_named_property_ops);
                        crate::diagnostics::count!(named_property_reads);
                        let site = tables.named_get_site(inst.named_get_imm());
                        if inline_props::try_fast_get_named_op(
                            &mut regs,
                            active,
                            meta,
                            header_flags,
                            inst.reg_a(),
                            Some(inst.get_prop_named_receiver()),
                            inst.flags(),
                            site,
                        ) {
                            continue 'dispatch;
                        }
                        break 'dispatch false;
                    }
                    RegOp::GetThisPropNamed => {
                        crate::diagnostics::count!(dispatched_named_property_ops);
                        crate::diagnostics::count!(named_property_reads);
                        let site = tables.named_get_site(inst.named_get_imm());
                        if inline_props::try_fast_get_named_op(
                            &mut regs,
                            active,
                            meta,
                            header_flags,
                            inst.reg_a(),
                            None,
                            inst.flags(),
                            site,
                        ) {
                            continue 'dispatch;
                        }
                        break 'dispatch false;
                    }
                    RegOp::GetThisMethodNamed => {
                        crate::diagnostics::count!(dispatched_named_property_ops);
                        crate::diagnostics::count!(named_property_reads);
                        let site = tables.named_get_site(inst.named_get_imm());
                        if inline_props::try_fast_get_this_method_named(
                            regs.as_slice_mut(),
                            meta,
                            inst.reg_a().raw(),
                            site,
                        ) {
                            continue 'dispatch;
                        }
                        break 'dispatch false;
                    }
                    RegOp::GetMethodNamed => {
                        crate::diagnostics::count!(dispatched_named_property_ops);
                        crate::diagnostics::count!(named_property_reads);
                        let raw = inst.raw();
                        let site = tables.named_get_site(inst.named_get_imm());
                        if inline_props::try_fast_get_method_named(
                            regs.as_slice_mut(),
                            active,
                            meta,
                            raw.a,
                            raw.b,
                            raw.c,
                            site,
                        ) {
                            continue 'dispatch;
                        }
                        break 'dispatch false;
                    }
                    RegOp::SetPropNamed => {
                        crate::diagnostics::count!(dispatched_named_property_ops);
                        crate::diagnostics::count!(named_property_writes);
                        let raw = inst.raw();
                        let site = tables.named_set_site(inst.named_set_imm());
                        if inline_props::try_fast_set_named(
                            regs.as_slice_mut(),
                            active,
                            meta,
                            &raw,
                            site,
                        ) {
                            continue 'dispatch;
                        }
                        break 'dispatch false;
                    }
                    RegOp::GetPropIndex => {
                        crate::diagnostics::count!(dispatched_computed_property_ops);
                        crate::diagnostics::count!(computed_property_reads);
                        let raw = inst.raw();
                        if inline_props::try_fast_get_index(
                            regs.as_slice_mut(),
                            active,
                            raw.a,
                            raw.b,
                            raw.c,
                            raw.imm as usize,
                            raw.flags,
                        ) {
                            continue 'dispatch;
                        }
                        break 'dispatch false;
                    }
                    RegOp::GetProp => {
                        crate::diagnostics::count!(dispatched_computed_property_ops);
                        crate::diagnostics::count!(computed_property_reads);
                        let dst = inst.reg_a();
                        let obj = inst.reg_b();
                        let key = inst.reg_c();
                        let flags = inst.flags();
                        if inline_props::try_fast_get_prop_dense_hot(
                            &mut regs, active, dst, obj, key, flags,
                        ) || inline_props::try_fast_get_prop(
                            regs.as_slice_mut(),
                            active,
                            meta,
                            dst.raw(),
                            obj.raw(),
                            key.raw(),
                            flags,
                        ) {
                            continue 'dispatch;
                        }
                        break 'dispatch false;
                    }
                    RegOp::SetProp => {
                        crate::diagnostics::count!(dispatched_computed_property_ops);
                        crate::diagnostics::count!(computed_property_writes);
                        let (obj, key, val) = inst.set_prop_operands();
                        let raw = inst.raw();
                        if inline_props::try_fast_set_prop_dense_hot(
                            &mut regs, active, obj, key, val, raw.flags,
                        ) || inline_props::try_fast_set_prop(
                            regs.as_slice_mut(),
                            active,
                            meta,
                            raw.a,
                            raw.b,
                            raw.c,
                            raw.imm,
                            raw.flags,
                        ) {
                            continue 'dispatch;
                        }
                        break 'dispatch false;
                    }
                    RegOp::SetPropIndex => {
                        crate::diagnostics::count!(dispatched_computed_property_ops);
                        crate::diagnostics::count!(computed_property_writes);
                        let raw = inst.raw();
                        if inline_props::try_fast_set_index(
                            regs.as_slice_mut(),
                            active,
                            meta,
                            raw.a,
                            raw.b,
                            raw.c,
                            raw.imm as usize,
                            raw.flags,
                        ) {
                            continue 'dispatch;
                        }
                        break 'dispatch false;
                    }
                    RegOp::Call => {
                        crate::diagnostics::count!(dispatched_call_construct_ops);
                        let raw = inst.raw();
                        let discard = (raw.flags & 0x40) != 0;
                        let eff_dst = if discard { NO_REG } else { raw.a };
                        if matches!(
                            regs.get(inst.call_callee()),
                            Value::Function(f) if f.native_entry.is_some()
                        ) && super::vm_fast_native::try_fast_native_slice_call_in_regs(
                            regs.as_slice_mut(),
                            realm,
                            eff_dst,
                            None,
                            raw.b,
                            raw.b + 1,
                            raw.imm as usize,
                        ) {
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
                        let raw = inst.raw();
                        let discard = (raw.flags & 0x40) != 0;
                        let eff_dst = if discard { NO_REG } else { raw.a };
                        if matches!(
                            regs.get(inst.call_callee()),
                            Value::Function(f) if f.native_entry.is_some()
                        ) && super::vm_fast_native::try_fast_native_slice_call_in_regs(
                            regs.as_slice_mut(),
                            realm,
                            eff_dst,
                            Some(raw.b),
                            raw.b + 1,
                            raw.b + 2,
                            raw.imm as usize,
                        ) {
                            continue 'dispatch;
                        }
                        break 'dispatch false;
                    }
                    RegOp::CallResolvedGuardedMathUnary => {
                        crate::diagnostics::count!(dispatched_call_construct_ops);
                        let raw = inst.raw();
                        if super::vm_call::try_guarded_math_unary_in_regs(
                            regs.as_slice_mut(),
                            raw.a,
                            raw.b,
                        ) {
                            continue 'dispatch;
                        }
                        break 'dispatch false;
                    }
                    RegOp::Unary => {
                        crate::diagnostics::count!(dispatched_numeric_ops);
                        if inline_data::try_number_unary(
                            &mut regs,
                            active,
                            inst.reg_a(),
                            inst.reg_b(),
                            inst.flags(),
                        ) {
                            continue 'dispatch;
                        }
                        break 'dispatch false;
                    }
                    RegOp::ToPropertyKeyForAccess => {
                        crate::diagnostics::count!(dispatched_computed_property_ops);
                        if inline_data::try_fast_to_property_key_for_access(
                            &mut regs,
                            active,
                            inst.reg_a(),
                            inst.reg_b(),
                            inst.flags(),
                        ) {
                            continue 'dispatch;
                        }
                        break 'dispatch false;
                    }
                    RegOp::ToNumeric => {
                        crate::diagnostics::count!(dispatched_numeric_ops);
                        let dst = inst.reg_a();
                        let src = inst.reg_b();
                        if let Value::Number(number) = *regs.get(src) {
                            if dst != src {
                                super::frame_bank::store_number_slot(regs.get_mut(dst), number);
                            }
                            continue 'dispatch;
                        }
                        break 'dispatch false;
                    }
                    RegOp::Update => {
                        crate::diagnostics::count!(dispatched_numeric_ops);
                        let op = decode_update_op(inst.flags());
                        if let Value::Number(number) = *regs.get(inst.reg_b()) {
                            let next = match op {
                                qjs_ast::UpdateOp::Increment => number + 1.0,
                                qjs_ast::UpdateOp::Decrement => number - 1.0,
                            };
                            super::frame_bank::store_number_slot(regs.get_mut(inst.reg_a()), next);
                            continue 'dispatch;
                        }
                        break 'dispatch false;
                    }
                    RegOp::UpdateLocal => {
                        crate::diagnostics::count!(dispatched_numeric_ops);
                        if active.active_reference_count == 0
                            && inline_data::try_update_local_number(
                                &mut regs,
                                active,
                                inst.reg_a(),
                                inst.update_local_dst(),
                                inst.flags(),
                            )
                        {
                            continue 'dispatch;
                        }
                        break 'dispatch false;
                    }
                    RegOp::Add => {
                        crate::diagnostics::count!(dispatched_numeric_ops);
                        if inline_specialized::try_add(
                            &mut regs,
                            active,
                            meta,
                            inst.reg_a(),
                            inst.reg_b(),
                            inst.reg_c(),
                            inst.flags(),
                        ) {
                            continue 'dispatch;
                        }
                        break 'dispatch false;
                    }
                    RegOp::Sub => {
                        crate::diagnostics::count!(dispatched_numeric_ops);
                        if inline_specialized::try_sub(
                            &mut regs,
                            active,
                            meta,
                            inst.reg_a(),
                            inst.reg_b(),
                            inst.reg_c(),
                            inst.flags(),
                        ) {
                            continue 'dispatch;
                        }
                        break 'dispatch false;
                    }
                    RegOp::Mul => {
                        crate::diagnostics::count!(dispatched_numeric_ops);
                        if inline_specialized::try_mul(
                            &mut regs,
                            active,
                            meta,
                            inst.reg_a(),
                            inst.reg_b(),
                            inst.reg_c(),
                            inst.flags(),
                        ) {
                            continue 'dispatch;
                        }
                        break 'dispatch false;
                    }
                    RegOp::AddConst => {
                        crate::diagnostics::count!(dispatched_numeric_ops);
                        if inline_specialized::try_add_const(
                            &mut regs,
                            active,
                            meta,
                            tables,
                            inst.reg_a(),
                            inst.reg_b(),
                            inst.const_c(),
                            inst.flags(),
                        ) {
                            continue 'dispatch;
                        }
                        break 'dispatch false;
                    }
                    RegOp::StrictEqConst => {
                        crate::diagnostics::count!(dispatched_numeric_ops);
                        if inline_specialized::try_strict_eq_const(
                            &mut regs,
                            active,
                            meta,
                            tables,
                            inst.reg_a(),
                            inst.reg_b(),
                            inst.const_c(),
                            inst.flags(),
                        ) {
                            continue 'dispatch;
                        }
                        break 'dispatch false;
                    }
                    RegOp::Binary => {
                        crate::diagnostics::count!(dispatched_numeric_ops);
                        const BOTH_LOCAL: u8 = FLAG_BIN_LHS_LOCAL | FLAG_BIN_RHS_LOCAL;
                        let flags = inst.flags();
                        let op_code = flags & FLAG_BIN_OP_MASK;
                        let dst = inst.reg_a();
                        let lhs = inst.reg_b();
                        let rhs = inst.reg_c();
                        let assign_dst = (flags & FLAG_BIN_ASSIGN_DST) != 0;
                        let both_local = (flags & BOTH_LOCAL) == BOTH_LOCAL;
                        let fast_ok = if both_local {
                            if assign_dst {
                                active.fast_read_two_and_assign_hot(
                                    lhs.index(),
                                    rhs.index(),
                                    dst.index(),
                                )
                            } else {
                                active.fast_read_two_hot(lhs.index(), rhs.index())
                            }
                        } else {
                            active.fast_read_opt_two_hot(
                                lhs.index(),
                                (flags & FLAG_BIN_LHS_LOCAL) != 0,
                                rhs.index(),
                                (flags & FLAG_BIN_RHS_LOCAL) != 0,
                            ) && (!assign_dst || active.fast_assign_slot_hot(dst.index()))
                        };
                        if fast_ok {
                            if let (Value::Number(left), Value::Number(right)) =
                                (regs.get(lhs), regs.get(rhs))
                            {
                                break 'num_bin (*left, *right, op_code, dst, assign_dst);
                            }
                            if inline_data::try_non_number_binary_fast(
                                regs.as_slice_mut(),
                                dst.raw(),
                                lhs.raw(),
                                rhs.raw(),
                                flags,
                            ) {
                                continue 'dispatch;
                            }
                            break 'dispatch false;
                        }
                        if inline_data::try_binary_slow(
                            regs.as_slice_mut(),
                            active,
                            meta,
                            dst.raw(),
                            lhs.raw(),
                            rhs.raw(),
                            flags,
                        ) {
                            continue 'dispatch;
                        }
                        break 'dispatch false;
                    }
                    RegOp::BinaryConst => {
                        crate::diagnostics::count!(dispatched_numeric_ops);
                        let flags = inst.flags();
                        let lhs_local = (flags & FLAG_BIN_LHS_LOCAL) != 0;
                        let assign_dst = (flags & FLAG_BIN_ASSIGN_DST) != 0;
                        let op_code = flags & FLAG_BIN_OP_MASK;
                        let dst = inst.reg_a();
                        let lhs = inst.reg_b();
                        let constant = inst.const_c();
                        let fast_ok = if lhs_local {
                            if assign_dst {
                                active.fast_read_one_and_assign_hot(lhs.index(), dst.index())
                            } else {
                                active.fast_read_slot_hot(lhs.index())
                            }
                        } else {
                            !assign_dst || active.fast_assign_slot_hot(dst.index())
                        };
                        if fast_ok {
                            if let (Value::Number(left), Value::Number(right)) =
                                (regs.get(lhs), tables.constant(constant))
                            {
                                break 'num_bin (*left, *right, op_code, dst, assign_dst);
                            }
                            if inline_data::try_binary_const_non_number(
                                regs.as_slice_mut(),
                                tables.constants_slice(),
                                dst.raw(),
                                lhs.raw(),
                                constant.index(),
                                flags,
                            ) {
                                continue 'dispatch;
                            }
                            break 'dispatch false;
                        }
                        if inline_data::try_binary_const_slow(
                            regs.as_slice_mut(),
                            active,
                            meta,
                            tables.constants_slice(),
                            dst.raw(),
                            lhs.raw(),
                            constant.index(),
                            flags,
                        ) {
                            continue 'dispatch;
                        }
                        break 'dispatch false;
                    }
                    RegOp::CmpLtJumpFalse => {
                        crate::diagnostics::count!(dispatched_branch_return_ops);
                        if let Some(cond) = inline_specialized::try_cmp_lt_jump_false(
                            &mut regs,
                            active,
                            meta,
                            inst.reg_a(),
                            inst.reg_b(),
                            inst.reg_c(),
                            inst.flags(),
                        ) {
                            if !cond {
                                break 'branch inst.jump_imm();
                            }
                            continue 'dispatch;
                        }
                        break 'dispatch false;
                    }
                    RegOp::CmpConstStrictEqJumpFalse => {
                        crate::diagnostics::count!(dispatched_branch_return_ops);
                        if let Some(cond) = inline_specialized::try_cmp_const_strict_eq_jump_false(
                            &mut regs,
                            active,
                            meta,
                            tables,
                            inst.reg_a(),
                            inst.reg_b(),
                            inst.const_c(),
                            inst.flags(),
                        ) {
                            if !cond {
                                break 'branch inst.jump_imm();
                            }
                            continue 'dispatch;
                        }
                        break 'dispatch false;
                    }
                    RegOp::CompareJumpFalse => {
                        crate::diagnostics::count!(dispatched_branch_return_ops);
                        if let Some(cond) = inline_data::try_compare_jump_false(
                            &mut regs,
                            active,
                            meta,
                            inst.reg_a(),
                            inst.reg_b(),
                            inst.reg_c(),
                            inst.flags(),
                        ) {
                            if !cond {
                                break 'branch inst.jump_imm();
                            }
                            continue 'dispatch;
                        }
                        break 'dispatch false;
                    }
                    RegOp::CompareConstJumpFalse => {
                        crate::diagnostics::count!(dispatched_branch_return_ops);
                        if let Some(cond) = inline_data::try_compare_const_jump_false(
                            &mut regs,
                            active,
                            meta,
                            tables,
                            inst.reg_a(),
                            inst.reg_b(),
                            inst.const_c(),
                            inst.flags(),
                        ) {
                            if !cond {
                                break 'branch inst.jump_imm();
                            }
                            continue 'dispatch;
                        }
                        break 'dispatch false;
                    }
                    RegOp::CompareGlobalConstJumpFalse => {
                        crate::diagnostics::count!(dispatched_branch_return_ops);
                        let op = decode_binary_op(inst.flags());
                        if let Some(cond) = inline_data::try_compare_global_const_numbers(
                            active,
                            meta,
                            tables.constants_slice(),
                            tables.global_cache(inst.global_cache_b()),
                            inst.const_c().index(),
                            op,
                        ) {
                            if !cond {
                                super::frame_bank::store_bool_slot(
                                    regs.get_mut(inst.reg_a()),
                                    false,
                                );
                                break 'branch inst.jump_imm();
                            }
                            continue 'dispatch;
                        }
                        break 'dispatch false;
                    }
                    RegOp::Jump => {
                        crate::diagnostics::count!(dispatched_branch_return_ops);
                        break 'branch inst.jump_imm();
                    }
                    RegOp::JumpIfFalse => {
                        crate::diagnostics::count!(dispatched_branch_return_ops);
                        let cond = inst.reg_a();
                        if (inst.flags() & FLAG_SRC_LOCAL) != 0
                            && !active.fast_read_slot_hot(cond.index())
                        {
                            break 'dispatch false;
                        }
                        if !is_truthy(regs.get(cond)) {
                            break 'branch inst.jump_imm();
                        }
                        continue 'dispatch;
                    }
                    RegOp::JumpIfTrue => {
                        crate::diagnostics::count!(dispatched_branch_return_ops);
                        let cond = inst.reg_a();
                        if (inst.flags() & FLAG_SRC_LOCAL) != 0
                            && !active.fast_read_slot_hot(cond.index())
                        {
                            break 'dispatch false;
                        }
                        if is_truthy(regs.get(cond)) {
                            break 'branch inst.jump_imm();
                        }
                        continue 'dispatch;
                    }
                    RegOp::JumpIfNotNullish => {
                        crate::diagnostics::count!(dispatched_branch_return_ops);
                        let cond = inst.reg_a();
                        if (inst.flags() & FLAG_SRC_LOCAL) != 0
                            && !active.fast_read_slot_hot(cond.index())
                        {
                            break 'dispatch false;
                        }
                        if !matches!(regs.get(cond), Value::Null | Value::Undefined) {
                            break 'branch inst.jump_imm();
                        }
                        continue 'dispatch;
                    }
                    RegOp::RequireObjectCoercible => {
                        crate::diagnostics::count!(dispatched_general_ops);
                        let val = inst.reg_a();
                        if (inst.flags() & FLAG_SRC_LOCAL) != 0
                            && !active.fast_read_slot_hot(val.index())
                        {
                            break 'dispatch false;
                        }
                        if !matches!(regs.get(val), Value::Undefined | Value::Null) {
                            continue 'dispatch;
                        }
                        break 'dispatch false;
                    }
                    RegOp::RequireCallable => {
                        crate::diagnostics::count!(dispatched_general_ops);
                        if matches!(regs.get(inst.reg_a()), Value::Function(_)) {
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
                        let raw = inst.raw();
                        if inline_data::try_inline_general_op(
                            regs.as_slice_mut(),
                            realm,
                            &raw,
                            reg_code,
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
            if !inline_data::finish_num_bin_hot(
                &mut regs,
                num_left,
                num_op,
                num_right,
                num_dst,
                num_assign_dst,
            ) {
                break 'dispatch false;
            }
            continue 'dispatch;
        };
        if target.index() < cursor.pc() {
            crate::diagnostics::count!(loop_backedges);
            if interrupt_state.get() != 0 {
                cursor.jump(target);
                break 'dispatch true;
            }
        }
        cursor.jump(target);
    };
    let exit_pc = cursor.pc();
    let break_inst = if is_interrupt {
        None
    } else {
        reg_code.insts().get(exit_pc.wrapping_sub(1)).copied()
    };
    (exit_pc, false, break_inst)
}
