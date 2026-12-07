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
mod frame_meta;
mod general_ops;
mod inline_data;
mod inline_props;
mod inline_specialized;
mod prop_ops;
mod rare_ops;
pub(super) mod unchecked;

pub(in crate::bytecode) use frame_access::{ActiveFrameCache, ColdFrame};
use frame_access::{resolve_frame_creation, resolve_frame_scope_cursor};
use unchecked::{Pc, Reg};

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
    let Some(func) = callee.as_function() else {
        unreachable!("eval_shared_stack_direct_leaf requires a Function callee");
    };
    let (width, uses_this, lexical_this, copy_count, contiguous_param_base) = {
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
            tpl.contiguous_param_base,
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
        if contiguous_param_base != NO_REG {
            let param_base = usize::from(contiguous_param_base);
            let callee_regs = &mut runtime.active_storage.registers
                [callee_base + param_base..callee_base + param_base + copy_count];
            for (dst_slot, arg) in callee_regs.iter_mut().zip(arguments.iter()) {
                // Fresh callee window is guaranteed `Value::Undefined` by `push_clean_direct_leaf`,
                // and contiguous parameter slots `param_base..param_base + copy_count` are pairwise distinct.
                super::frame_bank::store_into_undefined_slot(
                    dst_slot,
                    super::vm_bindings::clone_local_value(arg),
                );
            }
        } else {
            let (before, callee_tail) = runtime.active_storage.registers.split_at_mut(callee_base);
            let Some(callee_fn) = (before[callee_base - PREFIX]).as_function() else {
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

    #[cold]
    #[inline(never)]
    pub(super) fn refine_segment_oob_error(&self, err: &mut RuntimeError) {
        if err.thrown.is_none()
            && err.message == "bytecode instruction pointer out of bounds"
            && let Some(top) = self.runtime.active_storage.frames.last()
            && (top.pc as usize) < self.current_bytecode().reg_code.insts.len()
        {
            err.message =
                "bytecode frame register window shorter than verified register count".to_owned();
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
            let is_root = top_idx == self.boundary_depth;
            let root_env = self.root_env.as_deref();
            let allow_fast_calls = !SLOW
                && !self.runtime.binding_debug.forcing()
                && !self.runtime.active_storage.poison;

            let (pc, exit_tag, slow_inst, fast_depth): (
                usize,
                unchecked::SegmentTag,
                RegInst,
                usize,
            ) = unchecked::enter_fast_segment(
                &mut self.runtime.active_storage,
                top_idx,
                &mut self.active,
                self.root_bytecode,
                root_env,
                is_root,
                self.runtime.stack_policy.js_frames_cell(),
                self.runtime.stack_policy.max_js_frames(),
                self.runtime.stack_policy.interrupt_state_cell(),
                allow_fast_calls,
                DispatchSegment::<SLOW> {
                    #[cfg(debug_assertions)]
                    authority_at_entry,
                },
            );

            // Outside `'segment`: `regs` borrow is ended; materialize any
            // pending in-dispatch frames before handling slow misses/interrupts.
            let authority_at_entry = if fast_depth == 0 {
                self.runtime.active_storage.frames[top_idx].pc = pc as u32;
                authority_at_entry
            } else {
                self.flush_active_to_top();
                unchecked::materialize_fast_frames(
                    &mut self.runtime.active_storage,
                    top_idx,
                    fast_depth,
                    pc,
                    &mut self.active,
                );
                // Invariant 7: grow `fast_frames` strictly outside `enter_fast_segment`
                // so no live `FrameRef` can dangle across reallocation.
                let cur_ff_len = self.runtime.active_storage.fast_frames.len();
                let max_ff = self.runtime.stack_policy.max_js_frames().min(512);
                if fast_depth + 1 >= cur_ff_len && cur_ff_len < max_ff {
                    let new_len = (cur_ff_len * 2).min(max_ff);
                    self.runtime
                        .active_storage
                        .fast_frames
                        .resize(new_len, unchecked::FastFrame::zeroed());
                }
                self.active.authoritative_slots
            };
            match exit_tag {
                unchecked::SegmentTag::OutOfBounds => {
                    return Err(RuntimeError {
                        thrown: None,
                        message: "bytecode instruction pointer out of bounds".to_owned(),
                    });
                }
                unchecked::SegmentTag::Interrupt => {
                    self.runtime.stack_policy.poll_interrupt_slow()?;
                    continue 'frame;
                }
                unchecked::SegmentTag::Miss => {}
            }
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
        let constants = program.bytecode.constants();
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
                self.op_load_global(
                    inst.a,
                    &reg_code.strings[idx],
                    &reg_code.global_caches()[idx],
                )?;
                return Ok(None);
            }
            RegOp::StoreGlobalStrict => {
                let idx = inst.imm as usize;
                self.op_store_global_strict(
                    inst.a,
                    &reg_code.strings[idx],
                    &reg_code.global_caches()[idx],
                )?;
                return Ok(None);
            }
            RegOp::StoreGlobalSloppy => {
                let idx = inst.imm as usize;
                self.op_store_global_sloppy(
                    inst.b as usize,
                    inst.a,
                    &reg_code.strings[idx],
                    &reg_code.global_caches()[idx],
                )?;
                return Ok(None);
            }
            RegOp::StoreLocalOrGlobalSloppy => {
                let idx = inst.imm as usize;
                self.op_store_local_or_global_sloppy(
                    inst.b as usize,
                    inst.a,
                    &reg_code.strings[idx],
                    &reg_code.global_caches()[idx],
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
                    &reg_code.global_caches()[idx],
                )?;
                return Ok(None);
            }
            RegOp::GetPropNamed => {
                let site = &reg_code.named_get_sites()[inst.imm as usize];
                self.op_get_prop_named(program.bytecode, inst.a, inst.b, inst.c, site, inst.flags)?;
                return Ok(None);
            }
            RegOp::GetThisPropNamed => {
                let site = &reg_code.named_get_sites()[inst.imm as usize];
                self.op_get_this_prop_named(program.bytecode, inst.a, site, inst.flags)?;
                return Ok(None);
            }
            RegOp::GetThisMethodNamed => {
                let site = &reg_code.named_get_sites()[inst.imm as usize];
                self.op_get_this_method_named(program.bytecode, inst.a, site)?;
                return Ok(None);
            }
            RegOp::GetMethodNamed => {
                let site = &reg_code.named_get_sites()[inst.imm as usize];
                self.op_get_method_named(program.bytecode, inst.a, inst.b, inst.c, site)?;
                return Ok(None);
            }
            RegOp::SetPropNamed => {
                let site = &reg_code.named_set_sites()[inst.imm as usize];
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
                    reg_code.global_caches(),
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
                    &reg_code.global_caches()[str_idx],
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

struct DispatchSegment<const SLOW: bool> {
    #[cfg(debug_assertions)]
    authority_at_entry: u128,
}

impl<'r, 'c, const SLOW: bool> unchecked::FastSegmentRunner<'r, 'c> for DispatchSegment<SLOW> {
    type Output = (usize, unchecked::SegmentTag, RegInst, usize);

    #[cfg_attr(debug_assertions, inline(never))]
    #[cfg_attr(not(debug_assertions), inline(always))]
    fn run<'s>(
        self,
        ctx: &unchecked::FastCtx<'c>,
        mut frame: unchecked::FrameRef<'s, 'c>,
        mut regs: unchecked::RegWindow<'s, 'r>,
        mut active_ref: unchecked::ActiveRef<'s, 'c>,
        mut pc: Pc<'s>,
    ) -> (usize, unchecked::SegmentTag, RegInst, usize) {
        let mut code = frame.code_ref();
        let mut tables = frame.tables();
        #[cfg(debug_assertions)]
        let mut authority_at_entry = self.authority_at_entry;
        let exit: unchecked::SegmentExit<'_> = 'dispatch: loop {
            let active = active_ref.get();
            let meta = frame.meta();
            #[cfg(debug_assertions)]
            inline_data::verify_dispatch_interval_inner::<SLOW>(
                active,
                frame.header_flags(),
                frame.bytecode(),
                authority_at_entry,
                code.pc_index(pc),
                code.as_slice(),
            );
            #[cfg(feature = "perf-counters")]
            crate::diagnostics::update(|c| c.executed_ops += 1);

            let fetched = code.fetch(pc);
            let after_pc = fetched.after_pc();
            let next_frame: unchecked::FrameRef<'_, '_> = 'switch: {
                let target: Pc<'_> = 'branch: {
                    let (num_left, num_right, num_op, num_dst, num_assign_dst, num_next_pc): (
                        f64,
                        f64,
                        u8,
                        Reg<'_>,
                        bool,
                        Pc<'_>,
                    ) = 'num_bin: {
                        match fetched.op() {
                            RegOp::BindingBoundary => {
                                let inst = fetched.narrow::<{ RegOp::BindingBoundary as u8 }>();
                                crate::diagnostics::count!(binding_boundary_events);
                                crate::diagnostics::count!(dispatched_general_ops);
                                if SLOW {
                                    let Some(header) = frame.header() else {
                                        break 'dispatch unchecked::SegmentExit::Miss(after_pc);
                                    };
                                    let hf = frame.header_flags();
                                    let is_root = frame.is_root();
                                    let root_env = frame.root_env();
                                    let admission = AdmissionContext {
                                        creation: resolve_frame_creation(
                                            is_root,
                                            hf,
                                            root_env,
                                            frame.prefix(),
                                            header.service.owner.get().map(|b| &**b),
                                        ),
                                        has_scope_cursor: resolve_frame_scope_cursor(
                                            is_root, hf, root_env, header,
                                        )
                                        .is_some(),
                                        has_global_root: (hf & HAS_GLOBAL_ROOT) != 0,
                                    };
                                    if !active.has_binding_scope()
                                        && active.active_reference_count == 0
                                        && ((inst.flags() & 2) == 0
                                            || frame
                                                .bytecode()
                                                .binding_plan
                                                .references
                                                .try_elide_event_inline(
                                                    inst.raw().imm as usize,
                                                    admission,
                                                ))
                                    {
                                        pc = inst.next_pc();
                                        continue 'dispatch;
                                    }
                                    break 'dispatch unchecked::SegmentExit::Miss(after_pc);
                                }
                                pc = inst.next_pc();
                                continue 'dispatch;
                            }
                            RegOp::LoadConst => {
                                let inst = fetched.narrow::<{ RegOp::LoadConst as u8 }>();
                                crate::diagnostics::count!(dispatched_load_const_ops);
                                super::frame_bank::copy_value_into_slot(
                                    regs.get_mut(inst.reg_a()),
                                    tables.const_at(inst.const_imm()),
                                );
                                pc = inst.next_pc();
                                continue 'dispatch;
                            }
                            RegOp::Dup => {
                                let inst = fetched.narrow::<{ RegOp::Dup as u8 }>();
                                crate::diagnostics::count!(dispatched_stack_ops);
                                regs.copy_slot(inst.reg_a(), inst.reg_b());
                                pc = inst.next_pc();
                                continue 'dispatch;
                            }
                            RegOp::ClearReg => {
                                let inst = fetched.narrow::<{ RegOp::ClearReg as u8 }>();
                                crate::diagnostics::count!(dispatched_stack_ops);
                                super::frame_bank::clear_slot(regs.get_mut(inst.reg_a()));
                                pc = inst.next_pc();
                                continue 'dispatch;
                            }
                            RegOp::ClearLocal => {
                                let inst = fetched.narrow::<{ RegOp::ClearLocal as u8 }>();
                                crate::diagnostics::count!(dispatched_general_ops);
                                if inline_data::try_fast_clear_local(
                                    regs.as_slice_mut(&tables),
                                    ctx.active_access(frame, active_ref),
                                    frame.header_flags(),
                                    inst.reg_a().idx(),
                                ) {
                                    pc = inst.next_pc();
                                    continue 'dispatch;
                                }
                                break 'dispatch unchecked::SegmentExit::Miss(after_pc);
                            }
                            RegOp::LoadLocal => {
                                let inst = fetched.narrow::<{ RegOp::LoadLocal as u8 }>();
                                crate::diagnostics::count!(dispatched_local_binding_ops);
                                crate::diagnostics::count!(dispatched_load_local_ops);
                                if inline_data::try_private_load(
                                    &mut regs,
                                    &tables,
                                    active,
                                    &meta,
                                    inst.reg_a(),
                                    inst.reg_b(),
                                ) {
                                    pc = inst.next_pc();
                                    continue 'dispatch;
                                }
                                break 'dispatch unchecked::SegmentExit::Miss(after_pc);
                            }
                            RegOp::StoreLocal | RegOp::AssignLocal => {
                                let inst = fetched.narrow_store_or_assign();
                                crate::diagnostics::count!(dispatched_local_binding_ops);
                                let assign = inst.assign();
                                if assign {
                                    crate::diagnostics::count!(dispatched_assign_local_ops);
                                } else {
                                    crate::diagnostics::count!(dispatched_store_local_ops);
                                }
                                if inline_data::try_private_store(
                                    &mut regs,
                                    &tables,
                                    ctx,
                                    frame,
                                    active_ref,
                                    &meta,
                                    inst.reg_a(),
                                    inst.reg_b(),
                                    assign,
                                    (inst.flags() & FLAG_SRC_LOCAL) != 0,
                                ) {
                                    pc = inst.next_pc();
                                    continue 'dispatch;
                                }
                                break 'dispatch unchecked::SegmentExit::Miss(after_pc);
                            }
                            RegOp::StoreConstLocal => {
                                let inst = fetched.narrow::<{ RegOp::StoreConstLocal as u8 }>();
                                crate::diagnostics::count!(dispatched_local_binding_ops);
                                let assign = inst.flags() != 0;
                                if assign {
                                    crate::diagnostics::count!(dispatched_assign_local_ops);
                                } else {
                                    crate::diagnostics::count!(dispatched_store_local_ops);
                                }
                                if inline_data::try_store_const_local(
                                    &mut regs,
                                    &tables,
                                    ctx,
                                    frame,
                                    active_ref,
                                    &meta,
                                    tables.constants(),
                                    inst.reg_a(),
                                    inst.const_imm(),
                                    assign,
                                ) {
                                    pc = inst.next_pc();
                                    continue 'dispatch;
                                }
                                break 'dispatch unchecked::SegmentExit::Miss(after_pc);
                            }
                            RegOp::LoadThis => {
                                let inst = fetched.narrow::<{ RegOp::LoadThis as u8 }>();
                                crate::diagnostics::count!(dispatched_global_binding_ops);
                                if (frame.header_flags() & DIRECT_EVAL_WITH_STACK) == 0
                                    && let Some(receiver) = meta.initialized_receiver()
                                {
                                    super::frame_bank::copy_value_into_slot(
                                        regs.get_mut(inst.reg_a()),
                                        receiver,
                                    );
                                    pc = inst.next_pc();
                                    continue 'dispatch;
                                }
                                break 'dispatch unchecked::SegmentExit::Miss(after_pc);
                            }
                            RegOp::LoadGlobal
                            | RegOp::StoreGlobalStrict
                            | RegOp::StoreGlobalSloppy
                            | RegOp::StoreLocalOrGlobalSloppy
                            | RegOp::UpdateGlobal
                            | RegOp::BinaryGlobal => {
                                let next_pc = fetched.next_pc_global_op();
                                let raw = fetched.raw();
                                if raw.op == RegOp::BinaryGlobal {
                                    crate::diagnostics::count!(dispatched_numeric_ops);
                                } else {
                                    crate::diagnostics::count!(dispatched_global_binding_ops);
                                    if raw.op == RegOp::UpdateGlobal {
                                        crate::diagnostics::count!(dispatched_numeric_ops);
                                    }
                                }
                                if inline_data::try_fast_global_op(
                                    regs.as_slice_mut(&tables),
                                    ctx.active_access(frame, active_ref),
                                    &meta,
                                    raw,
                                    &frame.bytecode().reg_code,
                                    tables.constants(),
                                ) {
                                    pc = next_pc;
                                    continue 'dispatch;
                                }
                                break 'dispatch unchecked::SegmentExit::Miss(after_pc);
                            }
                            RegOp::GetPropNamed | RegOp::GetThisPropNamed => {
                                let inst = fetched.narrow_get_named();
                                crate::diagnostics::count!(dispatched_named_property_ops);
                                crate::diagnostics::count!(named_property_reads);
                                let site = tables.named_get_site_at(inst.named_get_site_imm());
                                if inline_props::try_fast_get_named_op(
                                    &mut regs,
                                    &tables,
                                    active,
                                    &meta,
                                    frame.header_flags(),
                                    inst,
                                    site,
                                ) {
                                    pc = inst.next_pc();
                                    continue 'dispatch;
                                }
                                break 'dispatch unchecked::SegmentExit::Miss(after_pc);
                            }
                            RegOp::GetThisMethodNamed => {
                                let inst = fetched.narrow::<{ RegOp::GetThisMethodNamed as u8 }>();
                                crate::diagnostics::count!(dispatched_named_property_ops);
                                crate::diagnostics::count!(named_property_reads);
                                let site = tables.named_get_site_at(inst.named_get_site_imm());
                                if inline_props::try_fast_get_this_method_named(
                                    regs.as_slice_mut(&tables),
                                    &meta,
                                    inst.reg_a().raw_u16(),
                                    site,
                                ) {
                                    pc = inst.next_pc();
                                    continue 'dispatch;
                                }
                                break 'dispatch unchecked::SegmentExit::Miss(after_pc);
                            }
                            RegOp::GetMethodNamed => {
                                let inst = fetched.narrow::<{ RegOp::GetMethodNamed as u8 }>();
                                crate::diagnostics::count!(dispatched_named_property_ops);
                                crate::diagnostics::count!(named_property_reads);
                                let site = tables.named_get_site_at(inst.named_get_site_imm());
                                let raw = inst.raw();
                                if inline_props::try_fast_get_method_named(
                                    regs.as_slice_mut(&tables),
                                    active,
                                    &meta,
                                    raw.a,
                                    raw.b,
                                    raw.c,
                                    site,
                                ) {
                                    pc = inst.next_pc();
                                    continue 'dispatch;
                                }
                                break 'dispatch unchecked::SegmentExit::Miss(after_pc);
                            }
                            RegOp::SetPropNamed => {
                                let inst = fetched.narrow::<{ RegOp::SetPropNamed as u8 }>();
                                crate::diagnostics::count!(dispatched_named_property_ops);
                                crate::diagnostics::count!(named_property_writes);
                                let site = tables.named_set_site_at(inst.named_set_site_imm());
                                if inline_props::try_fast_set_named(
                                    regs.as_slice_mut(&tables),
                                    active,
                                    &meta,
                                    inst.raw(),
                                    site,
                                ) {
                                    pc = inst.next_pc();
                                    continue 'dispatch;
                                }
                                break 'dispatch unchecked::SegmentExit::Miss(after_pc);
                            }
                            RegOp::GetPropIndex => {
                                let inst = fetched.narrow::<{ RegOp::GetPropIndex as u8 }>();
                                crate::diagnostics::count!(dispatched_computed_property_ops);
                                crate::diagnostics::count!(computed_property_reads);
                                let raw = inst.raw();
                                if inline_props::try_fast_get_index(
                                    regs.as_slice_mut(&tables),
                                    active,
                                    raw.a,
                                    raw.b,
                                    raw.c,
                                    raw.imm as usize,
                                    raw.flags,
                                ) {
                                    pc = inst.next_pc();
                                    continue 'dispatch;
                                }
                                break 'dispatch unchecked::SegmentExit::Miss(after_pc);
                            }
                            RegOp::GetProp => {
                                let inst = fetched.narrow::<{ RegOp::GetProp as u8 }>();
                                crate::diagnostics::count!(dispatched_computed_property_ops);
                                crate::diagnostics::count!(computed_property_reads);
                                let raw = inst.raw();
                                if inline_props::try_fast_get_prop_dense_hot(
                                    &mut regs, active, inst,
                                ) || inline_props::try_fast_get_prop(
                                    regs.as_slice_mut(&tables),
                                    active,
                                    &meta,
                                    raw.a,
                                    raw.b,
                                    raw.c,
                                    raw.flags,
                                ) {
                                    pc = inst.next_pc();
                                    continue 'dispatch;
                                }
                                break 'dispatch unchecked::SegmentExit::Miss(after_pc);
                            }
                            RegOp::SetProp => {
                                let inst = fetched.narrow::<{ RegOp::SetProp as u8 }>();
                                crate::diagnostics::count!(dispatched_computed_property_ops);
                                crate::diagnostics::count!(computed_property_writes);
                                let raw = inst.raw();
                                if inline_props::try_fast_set_prop_dense_hot(
                                    &mut regs, active, inst,
                                ) || inline_props::try_fast_set_prop(
                                    regs.as_slice_mut(&tables),
                                    active,
                                    &meta,
                                    raw.a,
                                    raw.b,
                                    raw.c,
                                    raw.imm,
                                    raw.flags,
                                ) {
                                    pc = inst.next_pc();
                                    continue 'dispatch;
                                }
                                break 'dispatch unchecked::SegmentExit::Miss(after_pc);
                            }
                            RegOp::SetPropIndex => {
                                let inst = fetched.narrow::<{ RegOp::SetPropIndex as u8 }>();
                                crate::diagnostics::count!(dispatched_computed_property_ops);
                                crate::diagnostics::count!(computed_property_writes);
                                let raw = inst.raw();
                                if inline_props::try_fast_set_index(
                                    regs.as_slice_mut(&tables),
                                    active,
                                    &meta,
                                    raw.a,
                                    raw.b,
                                    raw.c,
                                    raw.imm as usize,
                                    raw.flags,
                                ) {
                                    pc = inst.next_pc();
                                    continue 'dispatch;
                                }
                                break 'dispatch unchecked::SegmentExit::Miss(after_pc);
                            }
                            RegOp::Call => {
                                let inst = fetched.narrow::<{ RegOp::Call as u8 }>();
                                crate::diagnostics::count!(dispatched_call_construct_ops);
                                let raw = inst.raw();
                                let argc = raw.imm as usize;
                                let discard = (raw.flags & 0x40) != 0;
                                let eff_dst = if discard { NO_REG } else { raw.a };
                                let callee_reg = inst.reg_b();
                                if regs
                                    .get(callee_reg)
                                    .as_function()
                                    .is_some_and(|f| f.native_entry.is_some())
                                {
                                    if super::vm_fast_native::try_fast_native_slice_call_in_regs(
                                        regs.as_slice_mut(&tables),
                                        frame.realm(),
                                        eff_dst,
                                        None,
                                        callee_reg.raw_u16(),
                                        callee_reg.raw_u16() + 1,
                                        argc,
                                    ) {
                                        pc = inst.next_pc();
                                        continue 'dispatch;
                                    }
                                } else if !SLOW {
                                    if let Some(next_frame) =
                                        ctx.try_fast_call_or_resolved(frame, after_pc, raw, false)
                                    {
                                        break 'switch next_frame;
                                    }
                                    crate::diagnostics::count!(in_dispatch_fast_call_fallbacks);
                                }
                                break 'dispatch unchecked::SegmentExit::Miss(after_pc);
                            }
                            RegOp::CallLocal => {
                                crate::diagnostics::count!(dispatched_call_construct_ops);
                                if !SLOW {
                                    if let Some(next_frame) =
                                        ctx.try_fast_call_local(frame, after_pc, fetched.raw())
                                    {
                                        break 'switch next_frame;
                                    }
                                    crate::diagnostics::count!(in_dispatch_fast_call_fallbacks);
                                }
                                break 'dispatch unchecked::SegmentExit::Miss(after_pc);
                            }
                            RegOp::CallGlobal => {
                                crate::diagnostics::count!(dispatched_call_construct_ops);
                                if !SLOW {
                                    if let Some(next_frame) =
                                        ctx.try_fast_call_global(frame, after_pc, fetched.raw())
                                    {
                                        break 'switch next_frame;
                                    }
                                    crate::diagnostics::count!(in_dispatch_fast_call_fallbacks);
                                }
                                break 'dispatch unchecked::SegmentExit::Miss(after_pc);
                            }
                            RegOp::New => {
                                crate::diagnostics::count!(dispatched_call_construct_ops);
                                break 'dispatch unchecked::SegmentExit::Miss(after_pc);
                            }
                            RegOp::CallResolved => {
                                let inst = fetched.narrow::<{ RegOp::CallResolved as u8 }>();
                                crate::diagnostics::count!(dispatched_call_construct_ops);
                                let raw = inst.raw();
                                let argc = raw.imm as usize;
                                let discard = (raw.flags & 0x40) != 0;
                                let eff_dst = if discard { NO_REG } else { raw.a };
                                if regs
                                    .get_checked(raw.b as usize + 1, &tables)
                                    .and_then(Value::as_function)
                                    .is_some_and(|f| f.native_entry.is_some())
                                {
                                    if super::vm_fast_native::try_fast_native_slice_call_in_regs(
                                        regs.as_slice_mut(&tables),
                                        frame.realm(),
                                        eff_dst,
                                        Some(raw.b),
                                        raw.b + 1,
                                        raw.b + 2,
                                        argc,
                                    ) {
                                        pc = inst.next_pc();
                                        continue 'dispatch;
                                    }
                                } else if !SLOW {
                                    if let Some(next_frame) =
                                        ctx.try_fast_call_or_resolved(frame, after_pc, raw, true)
                                    {
                                        break 'switch next_frame;
                                    }
                                    crate::diagnostics::count!(in_dispatch_fast_call_fallbacks);
                                }
                                break 'dispatch unchecked::SegmentExit::Miss(after_pc);
                            }
                            RegOp::CallResolvedGuardedMathUnary => {
                                let inst = fetched
                                    .narrow::<{ RegOp::CallResolvedGuardedMathUnary as u8 }>();
                                crate::diagnostics::count!(dispatched_call_construct_ops);
                                let raw = inst.raw();
                                if super::vm_call::try_guarded_math_unary_in_regs(
                                    regs.as_slice_mut(&tables),
                                    raw.a,
                                    raw.b,
                                ) {
                                    pc = inst.next_pc();
                                    continue 'dispatch;
                                }
                                break 'dispatch unchecked::SegmentExit::Miss(after_pc);
                            }
                            RegOp::Unary => {
                                let inst = fetched.narrow::<{ RegOp::Unary as u8 }>();
                                crate::diagnostics::count!(dispatched_numeric_ops);
                                if inline_data::try_number_unary(
                                    &mut regs,
                                    active,
                                    inst.reg_a(),
                                    inst.reg_b(),
                                    inst.flags(),
                                ) {
                                    pc = inst.next_pc();
                                    continue 'dispatch;
                                }
                                break 'dispatch unchecked::SegmentExit::Miss(after_pc);
                            }
                            RegOp::ToPropertyKeyForAccess => {
                                let inst =
                                    fetched.narrow::<{ RegOp::ToPropertyKeyForAccess as u8 }>();
                                crate::diagnostics::count!(dispatched_computed_property_ops);
                                if inline_data::try_fast_to_property_key_for_access(
                                    &mut regs,
                                    active,
                                    inst.reg_a(),
                                    inst.reg_b(),
                                    inst.flags(),
                                ) {
                                    pc = inst.next_pc();
                                    continue 'dispatch;
                                }
                                break 'dispatch unchecked::SegmentExit::Miss(after_pc);
                            }
                            RegOp::ToNumeric => {
                                let inst = fetched.narrow::<{ RegOp::ToNumeric as u8 }>();
                                crate::diagnostics::count!(dispatched_numeric_ops);
                                let dst = inst.reg_a();
                                let src = inst.reg_b();
                                if let Some(number) = regs.get(src).as_number() {
                                    if dst != src {
                                        super::frame_bank::store_number_slot(
                                            regs.get_mut(dst),
                                            number,
                                        );
                                    }
                                    pc = inst.next_pc();
                                    continue 'dispatch;
                                }
                                break 'dispatch unchecked::SegmentExit::Miss(after_pc);
                            }
                            RegOp::Update => {
                                let inst = fetched.narrow::<{ RegOp::Update as u8 }>();
                                crate::diagnostics::count!(dispatched_numeric_ops);
                                let op = decode_update_op(inst.flags());
                                if let Some(number) = regs.get(inst.reg_b()).as_number() {
                                    let next = match op {
                                        qjs_ast::UpdateOp::Increment => number + 1.0,
                                        qjs_ast::UpdateOp::Decrement => number - 1.0,
                                    };
                                    super::frame_bank::store_number_slot(
                                        regs.get_mut(inst.reg_a()),
                                        next,
                                    );
                                    pc = inst.next_pc();
                                    continue 'dispatch;
                                }
                                break 'dispatch unchecked::SegmentExit::Miss(after_pc);
                            }
                            RegOp::UpdateLocal => {
                                let inst = fetched.narrow::<{ RegOp::UpdateLocal as u8 }>();
                                crate::diagnostics::count!(dispatched_numeric_ops);
                                if active.active_reference_count == 0
                                    && inline_data::try_update_local_number(&mut regs, active, inst)
                                {
                                    pc = inst.next_pc();
                                    continue 'dispatch;
                                }
                                break 'dispatch unchecked::SegmentExit::Miss(after_pc);
                            }
                            RegOp::Add => {
                                let inst = fetched.narrow::<{ RegOp::Add as u8 }>();
                                crate::diagnostics::count!(dispatched_numeric_ops);
                                if inline_specialized::try_add(
                                    &mut regs, &tables, active, &meta, inst,
                                ) {
                                    pc = inst.next_pc();
                                    continue 'dispatch;
                                }
                                break 'dispatch unchecked::SegmentExit::Miss(after_pc);
                            }
                            RegOp::Sub => {
                                let inst = fetched.narrow::<{ RegOp::Sub as u8 }>();
                                crate::diagnostics::count!(dispatched_numeric_ops);
                                if inline_specialized::try_sub(
                                    &mut regs, &tables, active, &meta, inst,
                                ) {
                                    pc = inst.next_pc();
                                    continue 'dispatch;
                                }
                                break 'dispatch unchecked::SegmentExit::Miss(after_pc);
                            }
                            RegOp::Mul => {
                                let inst = fetched.narrow::<{ RegOp::Mul as u8 }>();
                                crate::diagnostics::count!(dispatched_numeric_ops);
                                if inline_specialized::try_mul(
                                    &mut regs, &tables, active, &meta, inst,
                                ) {
                                    pc = inst.next_pc();
                                    continue 'dispatch;
                                }
                                break 'dispatch unchecked::SegmentExit::Miss(after_pc);
                            }
                            RegOp::AddConst => {
                                let inst = fetched.narrow::<{ RegOp::AddConst as u8 }>();
                                crate::diagnostics::count!(dispatched_numeric_ops);
                                if inline_specialized::try_add_const(
                                    &mut regs,
                                    &tables,
                                    active,
                                    &meta,
                                    tables.constants(),
                                    inst,
                                ) {
                                    pc = inst.next_pc();
                                    continue 'dispatch;
                                }
                                break 'dispatch unchecked::SegmentExit::Miss(after_pc);
                            }
                            RegOp::StrictEqConst => {
                                let inst = fetched.narrow::<{ RegOp::StrictEqConst as u8 }>();
                                crate::diagnostics::count!(dispatched_numeric_ops);
                                if inline_specialized::try_strict_eq_const(
                                    &mut regs,
                                    &tables,
                                    active,
                                    &meta,
                                    tables.constants(),
                                    inst,
                                ) {
                                    pc = inst.next_pc();
                                    continue 'dispatch;
                                }
                                break 'dispatch unchecked::SegmentExit::Miss(after_pc);
                            }
                            RegOp::Binary => {
                                let inst = fetched.narrow::<{ RegOp::Binary as u8 }>();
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
                                            lhs.idx(),
                                            rhs.idx(),
                                            dst.idx(),
                                        )
                                    } else {
                                        active.fast_read_two_hot(lhs.idx(), rhs.idx())
                                    }
                                } else {
                                    active.fast_read_opt_two_hot(
                                        lhs.idx(),
                                        (flags & FLAG_BIN_LHS_LOCAL) != 0,
                                        rhs.idx(),
                                        (flags & FLAG_BIN_RHS_LOCAL) != 0,
                                    ) && (!assign_dst || active.fast_assign_slot_hot(dst.idx()))
                                };
                                if fast_ok {
                                    if let (Some(left), Some(right)) =
                                        (regs.get(lhs).as_number(), regs.get(rhs).as_number())
                                    {
                                        break 'num_bin (
                                            left,
                                            right,
                                            op_code,
                                            dst,
                                            assign_dst,
                                            inst.next_pc(),
                                        );
                                    }
                                    if inline_data::try_non_number_binary_fast(
                                        regs.as_slice_mut(&tables),
                                        dst.raw_u16(),
                                        lhs.raw_u16(),
                                        rhs.raw_u16(),
                                        flags,
                                    ) {
                                        pc = inst.next_pc();
                                        continue 'dispatch;
                                    }
                                    break 'dispatch unchecked::SegmentExit::Miss(after_pc);
                                }
                                if inline_data::try_binary_slow(
                                    regs.as_slice_mut(&tables),
                                    active,
                                    &meta,
                                    dst.raw_u16(),
                                    lhs.raw_u16(),
                                    rhs.raw_u16(),
                                    flags,
                                ) {
                                    pc = inst.next_pc();
                                    continue 'dispatch;
                                }
                                break 'dispatch unchecked::SegmentExit::Miss(after_pc);
                            }
                            RegOp::BinaryConst => {
                                let inst = fetched.narrow::<{ RegOp::BinaryConst as u8 }>();
                                crate::diagnostics::count!(dispatched_numeric_ops);
                                let flags = inst.flags();
                                let lhs_local = (flags & FLAG_BIN_LHS_LOCAL) != 0;
                                let assign_dst = (flags & FLAG_BIN_ASSIGN_DST) != 0;
                                let op_code = flags & FLAG_BIN_OP_MASK;
                                let dst = inst.reg_a();
                                let lhs = inst.reg_b();
                                let const_idx = inst.const_c();
                                let fast_ok = if lhs_local {
                                    if assign_dst {
                                        active.fast_read_one_and_assign_hot(lhs.idx(), dst.idx())
                                    } else {
                                        active.fast_read_slot_hot(lhs.idx())
                                    }
                                } else {
                                    !assign_dst || active.fast_assign_slot_hot(dst.idx())
                                };
                                if fast_ok {
                                    if let (Some(left), Some(right)) = (
                                        regs.get(lhs).as_number(),
                                        tables.const_at(const_idx).as_number(),
                                    ) {
                                        break 'num_bin (
                                            left,
                                            right,
                                            op_code,
                                            dst,
                                            assign_dst,
                                            inst.next_pc(),
                                        );
                                    }
                                    if inline_data::try_binary_const_non_number(
                                        regs.as_slice_mut(&tables),
                                        tables.constants(),
                                        dst.raw_u16(),
                                        lhs.raw_u16(),
                                        const_idx.idx(),
                                        flags,
                                    ) {
                                        pc = inst.next_pc();
                                        continue 'dispatch;
                                    }
                                    break 'dispatch unchecked::SegmentExit::Miss(after_pc);
                                }
                                if inline_data::try_binary_const_slow(
                                    regs.as_slice_mut(&tables),
                                    active,
                                    &meta,
                                    tables.constants(),
                                    dst.raw_u16(),
                                    lhs.raw_u16(),
                                    const_idx.idx(),
                                    flags,
                                ) {
                                    pc = inst.next_pc();
                                    continue 'dispatch;
                                }
                                break 'dispatch unchecked::SegmentExit::Miss(after_pc);
                            }
                            RegOp::CmpLtJumpFalse => {
                                let inst = fetched.narrow::<{ RegOp::CmpLtJumpFalse as u8 }>();
                                crate::diagnostics::count!(dispatched_branch_return_ops);
                                if let Some(cond) = inline_specialized::try_cmp_lt_jump_false(
                                    &mut regs, &tables, active, &meta, inst,
                                ) {
                                    if !cond {
                                        break 'branch inst.jump_target(code);
                                    }
                                    pc = inst.next_pc();
                                    continue 'dispatch;
                                }
                                break 'dispatch unchecked::SegmentExit::Miss(after_pc);
                            }
                            RegOp::CmpConstStrictEqJumpFalse => {
                                let inst =
                                    fetched.narrow::<{ RegOp::CmpConstStrictEqJumpFalse as u8 }>();
                                crate::diagnostics::count!(dispatched_branch_return_ops);
                                if let Some(cond) =
                                    inline_specialized::try_cmp_const_strict_eq_jump_false(
                                        &mut regs,
                                        &tables,
                                        active,
                                        &meta,
                                        tables.constants(),
                                        inst,
                                    )
                                {
                                    if !cond {
                                        break 'branch inst.jump_target(code);
                                    }
                                    pc = inst.next_pc();
                                    continue 'dispatch;
                                }
                                break 'dispatch unchecked::SegmentExit::Miss(after_pc);
                            }
                            RegOp::CompareJumpFalse => {
                                let inst = fetched.narrow::<{ RegOp::CompareJumpFalse as u8 }>();
                                crate::diagnostics::count!(dispatched_branch_return_ops);
                                if let Some(cond) = inline_data::try_compare_jump_false(
                                    &mut regs,
                                    &tables,
                                    active,
                                    &meta,
                                    inst.reg_a(),
                                    inst.reg_b(),
                                    inst.reg_c(),
                                    inst.flags(),
                                ) {
                                    if !cond {
                                        break 'branch inst.jump_target(code);
                                    }
                                    pc = inst.next_pc();
                                    continue 'dispatch;
                                }
                                break 'dispatch unchecked::SegmentExit::Miss(after_pc);
                            }
                            RegOp::CompareConstJumpFalse => {
                                let inst =
                                    fetched.narrow::<{ RegOp::CompareConstJumpFalse as u8 }>();
                                crate::diagnostics::count!(dispatched_branch_return_ops);
                                if let Some(cond) = inline_data::try_compare_const_jump_false(
                                    &mut regs,
                                    &tables,
                                    active,
                                    &meta,
                                    tables.constants(),
                                    inst.reg_a(),
                                    inst.reg_b(),
                                    inst.const_c(),
                                    inst.flags(),
                                ) {
                                    if !cond {
                                        break 'branch inst.jump_target(code);
                                    }
                                    pc = inst.next_pc();
                                    continue 'dispatch;
                                }
                                break 'dispatch unchecked::SegmentExit::Miss(after_pc);
                            }
                            RegOp::CompareGlobalConstJumpFalse => {
                                let inst = fetched
                                    .narrow::<{ RegOp::CompareGlobalConstJumpFalse as u8 }>();
                                crate::diagnostics::count!(dispatched_branch_return_ops);
                                let op = decode_binary_op(inst.flags());
                                let cache = tables.global_cache_at(inst.global_cache_b());
                                if let Some(cond) = inline_data::try_compare_global_const_numbers(
                                    active,
                                    &meta,
                                    tables.constants(),
                                    cache,
                                    inst.const_c().idx(),
                                    op,
                                ) {
                                    if !cond {
                                        super::frame_bank::store_bool_slot(
                                            regs.get_mut(inst.reg_a()),
                                            false,
                                        );
                                        break 'branch inst.jump_target(code);
                                    }
                                    pc = inst.next_pc();
                                    continue 'dispatch;
                                }
                                break 'dispatch unchecked::SegmentExit::Miss(after_pc);
                            }
                            RegOp::Jump => {
                                let inst = fetched.narrow::<{ RegOp::Jump as u8 }>();
                                crate::diagnostics::count!(dispatched_branch_return_ops);
                                break 'branch inst.jump_target(code);
                            }
                            RegOp::JumpIfFalse => {
                                let inst = fetched.narrow::<{ RegOp::JumpIfFalse as u8 }>();
                                crate::diagnostics::count!(dispatched_branch_return_ops);
                                let src = inst.reg_a();
                                if (inst.flags() & FLAG_SRC_LOCAL) != 0
                                    && !active.fast_read_slot_hot(src.idx())
                                {
                                    break 'dispatch unchecked::SegmentExit::Miss(after_pc);
                                }
                                if !is_truthy(regs.get(src)) {
                                    break 'branch inst.jump_target(code);
                                }
                                pc = inst.next_pc();
                                continue 'dispatch;
                            }
                            RegOp::JumpIfTrue => {
                                let inst = fetched.narrow::<{ RegOp::JumpIfTrue as u8 }>();
                                crate::diagnostics::count!(dispatched_branch_return_ops);
                                let src = inst.reg_a();
                                if (inst.flags() & FLAG_SRC_LOCAL) != 0
                                    && !active.fast_read_slot_hot(src.idx())
                                {
                                    break 'dispatch unchecked::SegmentExit::Miss(after_pc);
                                }
                                if is_truthy(regs.get(src)) {
                                    break 'branch inst.jump_target(code);
                                }
                                pc = inst.next_pc();
                                continue 'dispatch;
                            }
                            RegOp::JumpIfNotNullish => {
                                let inst = fetched.narrow::<{ RegOp::JumpIfNotNullish as u8 }>();
                                crate::diagnostics::count!(dispatched_branch_return_ops);
                                let src = inst.reg_a();
                                if (inst.flags() & FLAG_SRC_LOCAL) != 0
                                    && !active.fast_read_slot_hot(src.idx())
                                {
                                    break 'dispatch unchecked::SegmentExit::Miss(after_pc);
                                }
                                if !regs.get(src).is_nullish() {
                                    break 'branch inst.jump_target(code);
                                }
                                pc = inst.next_pc();
                                continue 'dispatch;
                            }
                            RegOp::RequireObjectCoercible => {
                                let inst =
                                    fetched.narrow::<{ RegOp::RequireObjectCoercible as u8 }>();
                                crate::diagnostics::count!(dispatched_general_ops);
                                let src = inst.reg_a();
                                if (inst.flags() & FLAG_SRC_LOCAL) != 0
                                    && !active.fast_read_slot_hot(src.idx())
                                {
                                    break 'dispatch unchecked::SegmentExit::Miss(after_pc);
                                }
                                if !regs.get(src).is_nullish() {
                                    pc = inst.next_pc();
                                    continue 'dispatch;
                                }
                                break 'dispatch unchecked::SegmentExit::Miss(after_pc);
                            }
                            RegOp::RequireCallable => {
                                let inst = fetched.narrow::<{ RegOp::RequireCallable as u8 }>();
                                crate::diagnostics::count!(dispatched_general_ops);
                                if regs.get(inst.reg_a()).as_function().is_some() {
                                    pc = inst.next_pc();
                                    continue 'dispatch;
                                }
                                break 'dispatch unchecked::SegmentExit::Miss(after_pc);
                            }
                            RegOp::Typeof
                            | RegOp::NewArray
                            | RegOp::NewConstArray
                            | RegOp::NewObjectLiteral
                            | RegOp::NewObjectDataLiteral
                            | RegOp::ForInKeyIsEnumerable => {
                                let next_pc = fetched.next_pc_inline_general();
                                crate::diagnostics::count!(dispatched_general_ops);
                                let raw = fetched.raw();
                                if inline_data::try_inline_general_op(
                                    regs.as_slice_mut(&tables),
                                    frame.realm(),
                                    raw,
                                    &frame.bytecode().reg_code,
                                ) {
                                    pc = next_pc;
                                    continue 'dispatch;
                                }
                                break 'dispatch unchecked::SegmentExit::Miss(after_pc);
                            }
                            RegOp::Return => {
                                crate::diagnostics::count!(dispatched_branch_return_ops);
                                if !SLOW
                                    && let Some(next_frame) =
                                        ctx.try_fast_return(frame, fetched.raw())
                                {
                                    break 'switch next_frame;
                                }
                                break 'dispatch unchecked::SegmentExit::Miss(after_pc);
                            }
                            _ => {
                                crate::diagnostics::count!(dispatched_general_ops);
                                break 'dispatch unchecked::SegmentExit::Miss(after_pc);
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
                        break 'dispatch unchecked::SegmentExit::Miss(after_pc);
                    }
                    pc = num_next_pc;
                    continue 'dispatch;
                };
                if target.is_before(after_pc) {
                    crate::diagnostics::count!(loop_backedges);
                    if ctx.interrupt_state().get() != 0 {
                        break 'dispatch unchecked::SegmentExit::Interrupt(target);
                    }
                }
                pc = target;
                continue 'dispatch;
            };
            frame = next_frame;
            frame.apply_regs(&mut regs);
            active_ref = frame.active_ref();
            code = frame.code_ref();
            tables = frame.tables();
            pc = frame.resume_pc();
            #[cfg(debug_assertions)]
            {
                authority_at_entry = active_ref.get().authoritative_slots;
            }
        };
        let depth = ctx.fast_depth(frame);
        match exit {
            unchecked::SegmentExit::Interrupt(target) => (
                code.pc_index(target),
                unchecked::SegmentTag::Interrupt,
                RegInst::new(RegOp::Unreachable),
                depth,
            ),
            unchecked::SegmentExit::Miss(after) => (
                code.after_pc_index(after),
                unchecked::SegmentTag::Miss,
                code.inst_copy_prev(after),
                depth,
            ),
        }
    }
}
