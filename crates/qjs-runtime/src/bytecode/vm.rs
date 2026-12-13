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
use super::frame_bank::{DIRECT_EVAL_WITH_STACK, PREFIX, SEGMENT_PROMOTABLE};
use super::frame_program::{FrameBytecode, FrameProgramView};
use super::frame_stack::FrameExit;
use super::ir::{Bytecode, NamedPropertyCache};
use super::reg_code::{
    FLAG_BIN_ASSIGN_DST, FLAG_BIN_LHS_LOCAL, FLAG_BIN_OP_MASK, FLAG_BIN_RHS_LOCAL,
    FLAG_SPEC_BIN_STATIC, FLAG_SPEC_CMP_STATIC, FLAG_SRC_LOCAL, FLAG_STORE_CONST_ASSIGN, NO_REG,
    RegInst, RegOp, decode_binary_op, decode_object_property_meta, decode_update_op,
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

pub(super) mod dispatch;
pub(super) mod frame_access;
mod frame_meta;
mod general_ops;
mod inline_compare;
mod inline_data;
mod inline_props;
mod inline_specialized;
pub(crate) mod promoted_globals;
mod prop_ops;
mod rare_ops;
pub(super) mod unchecked;

use dispatch::DispatchSegment;
pub(in crate::bytecode) use frame_access::{ActiveFrameCache, ColdFrame};
use unchecked::{Pc, Reg};

#[cold]
#[inline(always)]
fn cold_dynamic_local_fallback_marker() {}

/// Marks an unflagged dynamic `ActiveFrameCache` fallback branch cold in the
/// `<false>` fast dispatch loop so LLVM keeps the statically-proven local fast
/// path straight-line and never hoists `active` reloads across the flag test.
#[inline(always)]
pub(super) fn cold_if_fast<const SLOW: bool>() {
    if !SLOW {
        cold_dynamic_local_fallback_marker();
    }
}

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
    runtime.group.collect_for_debt_if_quiescent();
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
        #[cfg(debug_assertions)]
        {
            self.active.authority_changed_in_segment = false;
        }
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
        #[cfg(debug_assertions)]
        {
            self.active.authority_changed_in_segment = false;
        }
        // Note: `binding_debug.forcing()` is debug-only (`cfg!(debug_assertions)`
        // in `binding/debug.rs`), so in release builds `SLOW` reduces to
        // `has_binding_scope() || active_reference_count != 0 || direct_eval_with_stack()`.
        // Frames with `REFERENCE_HOOKS` stay in `SLOW = false` while no saved
        // reference is live, eliding `BindingBoundary` inline and switching to
        // `SLOW = true` only when a reference is actually saved.
        if self.active.has_binding_scope()
            || self.active.active_reference_count != 0
            || self.direct_eval_with_stack()
            || self.runtime.binding_debug.forcing()
        {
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
            #[cfg(debug_assertions)]
            {
                self.active.authority_changed_in_segment = false;
            }
            let top_idx = self.runtime.active_storage.frames.len() - 1;
            let flags = self.runtime.active_storage.frames[top_idx].flags;
            // In release builds `binding_debug.forcing()` folds to `false`, so
            // `must_slow` reduces to `has_binding_scope() || active_reference_count != 0 ||
            // DIRECT_EVAL_WITH_STACK`.
            let must_slow = self.active.has_binding_scope()
                || self.active.active_reference_count != 0
                || (flags & DIRECT_EVAL_WITH_STACK) != 0
                || self.runtime.binding_debug.forcing();
            if must_slow != SLOW {
                return Ok(FrameExit::SwitchMode);
            }
            self.verify_binding_authority();
            let authority_at_entry = self.active.authoritative_slots;
            let is_root = top_idx == self.boundary_depth;
            let allow_fast_calls = !SLOW
                && !self.runtime.binding_debug.forcing()
                && !self.runtime.active_storage.poison;
            if !SLOW && (flags & SEGMENT_PROMOTABLE) != 0 {
                if let Some(exit) = self.dispatch_promoted_segment(
                    top_idx,
                    flags,
                    is_root,
                    allow_fast_calls,
                    authority_at_entry,
                )? {
                    return Ok(exit);
                }
                continue 'frame;
            }
            let root_env = self.root_env.as_deref();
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
                &self.runtime.stack_policy,
                allow_fast_calls,
                false,
                DispatchSegment::<SLOW>,
            );
            let authority_at_entry = if fast_depth == 0 {
                self.runtime.active_storage.frames[top_idx].pc = pc as u32;
                authority_at_entry
            } else {
                self.finish_nested_fast_segment(top_idx, 0, pc, exit_tag, fast_depth)
            };
            match exit_tag {
                unchecked::SegmentTag::OutOfBounds => {
                    return Err(RuntimeError {
                        thrown: None,
                        message: "bytecode instruction pointer out of bounds".to_owned(),
                    });
                }
                unchecked::SegmentTag::Interrupt => {
                    self.handle_segment_interrupt(top_idx, 0, fast_depth, flags)?;
                    continue 'frame;
                }
                unchecked::SegmentTag::Miss => {}
            }
            if let Some(exit) = self.dispatch_segment_miss::<SLOW>(slow_inst, authority_at_entry)? {
                return Ok(exit);
            }
        }
    }

    #[inline(always)]
    fn dispatch_segment_miss<const SLOW: bool>(
        &mut self,
        slow_inst: RegInst,
        authority_at_entry: u128,
    ) -> Result<Option<FrameExit>, RuntimeError> {
        match slow_inst.op {
            RegOp::Return
                if self.try_fast_return_to_caller(
                    slow_inst.a,
                    (slow_inst.flags & FLAG_SRC_LOCAL) != 0,
                ) =>
            {
                return Ok(None);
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
                        Some(FrameExit::PushedFrame) => return Ok(None),
                        Some(other) => return Ok(Some(other)),
                        None => {}
                    }
                } else if let Some(exit) = self.handle_call_or_return_miss(slow_inst)? {
                    match exit {
                        FrameExit::PushedFrame => return Ok(None),
                        other => return Ok(Some(other)),
                    }
                }
            }
            RegOp::Call | RegOp::CallResolved | RegOp::Return | RegOp::CallGlobal | RegOp::New => {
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
                        FrameExit::PushedFrame => return Ok(None),
                        other => return Ok(Some(other)),
                    }
                }
            }
            _ => {
                if let Some(exit) =
                    self.handle_segment_miss::<SLOW>(slow_inst, authority_at_entry)?
                {
                    match exit {
                        FrameExit::PushedFrame => return Ok(None),
                        other => return Ok(Some(other)),
                    }
                }
            }
        }

        if !SLOW && self.active.slow_flags != 0 {
            if self.active.has_binding_scope()
                || self.active.authoritative_slots != authority_at_entry
            {
                return Ok(Some(FrameExit::RefreshBindings));
            }
            self.active.slow_flags = 0;
            #[cfg(debug_assertions)]
            {
                self.active.authority_changed_in_segment = false;
            }
        }
        Ok(None)
    }

    #[cold]
    #[inline(never)]
    fn dispatch_promoted_segment(
        &mut self,
        top_idx: usize,
        flags: u32,
        is_root: bool,
        allow_fast_calls: bool,
        authority_at_entry: u128,
    ) -> Result<Option<FrameExit>, RuntimeError> {
        let promoted = self.try_enter_segment_promotion(top_idx, flags);
        let root_env = self.root_env.as_deref();
        let (pc, exit_tag, slow_inst, fast_depth) = unchecked::enter_fast_segment(
            &mut self.runtime.active_storage,
            top_idx,
            &mut self.active,
            self.root_bytecode,
            root_env,
            is_root,
            &self.runtime.stack_policy,
            allow_fast_calls,
            promoted != 0,
            DispatchSegment::<false>,
        );
        let authority_at_entry = if fast_depth == 0 {
            self.runtime.active_storage.frames[top_idx].pc = pc as u32;
            if promoted != 0 {
                self.finish_segment_promotion_depth0(top_idx, promoted, pc, exit_tag);
            }
            authority_at_entry
        } else {
            self.finish_nested_fast_segment(top_idx, promoted, pc, exit_tag, fast_depth)
        };
        match exit_tag {
            unchecked::SegmentTag::OutOfBounds => Err(RuntimeError {
                thrown: None,
                message: "bytecode instruction pointer out of bounds".to_owned(),
            }),
            unchecked::SegmentTag::Interrupt => {
                self.handle_segment_interrupt(top_idx, promoted, fast_depth, flags)?;
                Ok(None)
            }
            unchecked::SegmentTag::Miss => {
                self.dispatch_segment_miss::<false>(slow_inst, authority_at_entry)
            }
        }
    }

    #[cold]
    #[inline(never)]
    fn finish_nested_fast_segment(
        &mut self,
        top_idx: usize,
        promoted: u8,
        pc: usize,
        exit_tag: unchecked::SegmentTag,
        fast_depth: usize,
    ) -> u128 {
        // Restore depth-0 active masks and clear promotion flags BEFORE
        // `materialize_fast_frames` flushes `self.active` to `cold`, then
        // flush/clear depth-0 slots AFTER `FAST_BORROWED_CALLEE` clones.
        if promoted != 0 {
            self.restore_segment_promotion_state(top_idx, promoted);
        }
        self.flush_active_to_top();
        unchecked::materialize_fast_frames(
            &mut self.runtime.active_storage,
            top_idx,
            fast_depth,
            pc,
            exit_tag == unchecked::SegmentTag::Miss,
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
            self.runtime
                .active_storage
                .fast_actives
                .resize(new_len, ActiveFrameCache::default());
        }
        if promoted != 0 {
            self.finish_segment_promotion_slots(top_idx, promoted, pc, exit_tag, fast_depth);
        }
        self.active.authoritative_slots
    }

    #[cold]
    #[inline(never)]
    fn handle_segment_interrupt(
        &mut self,
        top_idx: usize,
        promoted: u8,
        fast_depth: usize,
        flags: u32,
    ) -> Result<(), RuntimeError> {
        if promoted == 0
            && fast_depth == 0
            && self.runtime.active_storage.frames[top_idx].cold.is_some()
        {
            self.reset_global_promotion_cooldown(top_idx, flags);
        }
        self.runtime.stack_policy.poll_interrupt_slow()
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
                let raw_flags = if inst.op == RegOp::Binary {
                    inst.flags
                } else {
                    inst.flags & !FLAG_SPEC_BIN_STATIC
                };
                let op = decode_binary_op(raw_flags & FLAG_BIN_OP_MASK);
                self.op_binary(inst.a, inst.b, inst.c, op, raw_flags)?;
                return Ok(None);
            }
            RegOp::CompareJumpFalse | RegOp::CmpLtJumpFalse => {
                let raw_flags = if inst.op == RegOp::CmpLtJumpFalse {
                    inst.flags & !FLAG_SPEC_CMP_STATIC
                } else {
                    inst.flags
                };
                self.op_compare_jump_false(inst.a, inst.b, inst.c, raw_flags, inst.imm as usize)?;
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
                    (inst.flags & FLAG_STORE_CONST_ASSIGN) != 0,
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
                let raw_flags = if inst.op == RegOp::BinaryConst {
                    inst.flags
                } else {
                    inst.flags & !FLAG_SPEC_BIN_STATIC
                };
                let op = decode_binary_op(raw_flags & FLAG_BIN_OP_MASK);
                self.op_binary_const(constants, inst.a, inst.b, inst.c as usize, op, raw_flags)?;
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
                    inst.imm as u8,
                )?;
                return Ok(None);
            }
            RegOp::CompareConstJumpFalse | RegOp::CmpConstStrictEqJumpFalse => {
                let raw_flags = if inst.op == RegOp::CmpConstStrictEqJumpFalse {
                    inst.flags & !FLAG_SPEC_CMP_STATIC
                } else {
                    inst.flags
                };
                self.op_compare_const_jump_false(
                    constants,
                    inst.a,
                    inst.b,
                    inst.c as usize,
                    raw_flags,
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
        let value = match value.into_owned() {
            crate::ValueOwned::Array(array) => match array.try_take_plain_dense_elements() {
                Ok(values) => return Ok(values),
                Err(array) => Value::array(array),
            },
            other => other.into_value(),
        };
        self.with_context(|env| crate::array::array_like_values_with_env(value, context, env))
    }
}
