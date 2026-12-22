//! Single register-bytecode VM: concrete `Vm<'a, 's>` backed by contiguous
//! [`FrameStorage`] and unified 64-byte [`ExecFrame`]s, and the single register
//! dispatch loop (`Vm::dispatch::<false>` and `Vm::dispatch::<true>`).
//!
//! Synchronous JS->JS calls push 64-byte `ExecFrame`s and register windows
//! directly onto `Vm::storage` in O(1) Rust stack space with zero shadow-frame
//! materialization or per-call `FrameState` copying. Within each non-reentrant
//! segment, `Vm::dispatch` binds `regs: RegWindow` once so hot opcode arms
//! address `regs[r]` directly without recomputing `base + r` or reloading
//! `storage.frames.last()`.

use super::DirectCallSlots;
use super::frame_bank::{DIRECT_EVAL_WITH_STACK, PREFIX, SEGMENT_PROMOTABLE};
use super::frame_program::{FrameBytecode, FrameProgramView};
use super::frame_stack::FrameExit;
use super::ir::{Bytecode, NamedPropertyCache};
use super::reg_code::{
    FLAG_BIN_ASSIGN_DST, FLAG_BIN_CONST_STATIC, FLAG_BIN_LHS_LOCAL, FLAG_BIN_OP_MASK,
    FLAG_BIN_RHS_LOCAL, FLAG_CALL_ARG0_TEMP, FLAG_CALL_ARG1_TEMP, FLAG_CMP_CONST_STATIC,
    FLAG_SPEC_BIN_STATIC, FLAG_SPEC_CMP_STATIC, FLAG_SRC_LOCAL, FLAG_STORE_CONST_ASSIGN,
    FLAG_UNARY_STATIC, NO_REG, RegInst, RegOp, decode_binary_op, decode_object_property_meta,
    decode_update_op,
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

pub(in crate::bytecode) mod accessor_ops;
pub(super) mod dispatch;
pub(super) mod frame_access;
mod frame_meta;
mod general_ops;
mod inline_compare;
mod inline_data;
pub(super) mod inline_math;
mod inline_props;
mod inline_specialized;
pub(crate) mod promoted_globals;
mod prop_ops;
mod rare_ops;
mod t4_pair;
pub(super) mod unchecked;

use dispatch::DispatchSegment;
pub(crate) use frame_access::ActiveFrameCache;
pub(in crate::bytecode) use frame_access::ColdFrame;
pub(crate) use t4_pair::PinnedDirectLeafPair;
pub(crate) use unchecked::to_int32_fast;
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

#[derive(Clone, Copy)]
enum DirectLeafArgs<'a> {
    Slice(&'a [Value]),
    Pair(&'a Value, &'a Value),
}

impl<'a> DirectLeafArgs<'a> {
    #[inline(always)]
    fn len(self) -> usize {
        match self {
            Self::Slice(s) => s.len(),
            Self::Pair(_, _) => 2,
        }
    }

    #[inline(always)]
    fn is_empty(self) -> bool {
        self.len() == 0
    }

    #[inline(always)]
    fn get(self, idx: usize) -> &'a Value {
        match self {
            Self::Slice(s) => &s[idx],
            Self::Pair(a, b) => {
                debug_assert!(idx < 2);
                if idx == 0 { a } else { b }
            }
        }
    }
}

/// Executes an admitted direct-leaf JS function (or direct-construct class/fn)
/// Runs an admitted `FrameTemplate` callee directly on the active shared
/// `FrameStorage` (or a pooled `FrameStorage` at depth 0 for host entry) —
/// using the unified `FrameTemplate` + `ExecFrame` push with zero
/// `ActivationContext`, `DirectCallSlots`, or `ColdFrame` allocation, and a
/// direct single-segment fast path for non-construct callbacks (`boundary_depth > 0`).
#[inline(never)]
pub(super) fn eval_shared_stack_direct_leaf(
    callee: Value,
    this_value: Value,
    target: Option<Value>,
    arguments: &[Value],
    runtime: &mut crate::context::RuntimeServices,
    call_plan: u16,
    is_construct: bool,
) -> Result<Value, RuntimeError> {
    eval_shared_stack_direct_leaf_inner(
        callee,
        this_value,
        target,
        DirectLeafArgs::Slice(arguments),
        runtime,
        call_plan,
        is_construct,
    )
}

/// Borrowed two-argument direct-leaf entry for native higher-order loops (e.g.,
/// `Array.prototype.sort` comparators), cloning `(left, right)` directly into
/// callee registers without staging a temporary `[Value; 2]` clone pair.
#[inline(never)]
pub(super) fn eval_shared_stack_direct_leaf_pair(
    callee: Value,
    left: &Value,
    right: &Value,
    runtime: &mut crate::context::RuntimeServices,
    call_plan: u16,
) -> Result<Value, RuntimeError> {
    eval_shared_stack_direct_leaf_inner(
        callee,
        Value::undefined(),
        None,
        DirectLeafArgs::Pair(left, right),
        runtime,
        call_plan,
        false,
    )
}

#[inline(always)]
fn eval_shared_stack_direct_leaf_inner(
    callee: Value,
    this_value: Value,
    target: Option<Value>,
    arguments: DirectLeafArgs<'_>,
    runtime: &mut crate::context::RuntimeServices,
    call_plan: u16,
    is_construct: bool,
) -> Result<Value, RuntimeError> {
    use super::vm_call_fast::{PLAN_CLEAN_SIMPLE, PLAN_HAS_INLINE_CELLS, PLAN_LAZY_ARGUMENTS};

    let lazy_args = (call_plan & PLAN_LAZY_ARGUMENTS) != 0;
    let has_inline_cells = (call_plan & PLAN_HAS_INLINE_CELLS) != 0;
    let Some(func) = callee.as_function() else {
        unreachable!("eval_shared_stack_direct_leaf requires a Function callee");
    };
    let (
        num_regs,
        uses_this,
        lexical_this,
        copy_count,
        contiguous_param_base,
        bc_ptr,
        realm_ptr,
        written_range_count,
        written_ranges_hi,
    ) = {
        let bc = func.bytecode.as_deref().expect("checked template bytecode");
        let tpl = bc.frame_template().expect("checked frame template");
        (
            usize::from(tpl.num_registers),
            tpl.uses_this(),
            func.lexical_this,
            arguments.len().min(tpl.param_slots.len()),
            tpl.contiguous_param_base,
            std::ptr::from_ref(bc),
            std::ptr::from_ref(func.creation_realm()),
            tpl.written_range_count,
            tpl.written_ranges_hi,
        )
    };
    let width = if lazy_args {
        num_regs + arguments.len()
    } else {
        num_regs
    };
    let recv = if is_construct {
        this_value
    } else {
        super::frame_bank::receiver(func, Some(this_value), uses_this, runtime)
    };
    let boundary_depth = Vm::prepare_active_storage(runtime);
    let forcing = runtime.binding_debug.forcing();

    // Fast unified single-segment T4 path for nested callbacks (`boundary_depth > 0`,
    // `CLEAN_SIMPLE`, non-construct, non-forcing, non-poison, unpromoted).
    if boundary_depth > 0
        && !is_construct
        && !forcing
        && !runtime.active_storage.poison
        && (call_plan & PLAN_CLEAN_SIMPLE) != 0
        && width <= usize::from(u16::MAX)
        && runtime.stack_policy.interrupt_state_cell().get() == 0
        && runtime.stack_policy.js_frames() < runtime.stack_policy.max_js_frames()
        && !runtime.stack_policy.is_native_stack_exhausted()
    {
        use super::vm_call_fast::{
            PLAN_DIRECT_MUTABLE_UPVALUES, PLAN_READONLY_UPVALUES, PLAN_UPVALUE_KIND_MASK,
        };
        let (mut active, add_flags, written, act_ptr, can_static, static_fast_read_locals) = {
            let bc = func.bytecode.as_deref().expect("checked template bytecode");
            let tpl = bc.frame_template().expect("checked frame template");
            let kind = call_plan & PLAN_UPVALUE_KIND_MASK;
            let promote_ro = kind == PLAN_READONLY_UPVALUES && tpl.ro_upvalue_promotion_enabled();
            let promote_extra_globals = matches!(
                kind,
                super::vm_call_fast::PLAN_NO_UPVALUES | super::vm_call_fast::PLAN_SLOPPY_DIRECT
            ) && tpl.has_flag(super::ir::TPL_PROMOTE_EXTRA_GLOBALS)
                && func.creation_context().imports().is_empty();
            if promote_ro || promote_extra_globals {
                (
                    ActiveFrameCache::default(),
                    super::frame_bank::PROMOTE_EXTRA_GLOBALS,
                    0,
                    std::ptr::null_mut(),
                    false,
                    0,
                )
            } else if tpl.static_active_base() && target.is_none() {
                let kind_flag = if kind == PLAN_READONLY_UPVALUES {
                    super::frame_bank::READONLY_UPVALUES | super::frame_bank::FAST_CAPTURED_CELLS
                } else if kind >= PLAN_DIRECT_MUTABLE_UPVALUES {
                    super::frame_bank::DIRECT_MUTABLE_UPVALUES
                        | super::frame_bank::FAST_CAPTURED_CELLS
                } else {
                    0_u32
                };
                let src = if kind >= PLAN_DIRECT_MUTABLE_UPVALUES
                    && func.has_initialized_mutable_upvalues()
                {
                    &tpl.clean_active_init_mutable
                } else {
                    &tpl.clean_active
                };
                let flags = super::frame_bank::CLEAN_SIMPLE
                    | kind_flag
                    | if func.is_strict {
                        super::frame_bank::STRICT
                    } else {
                        0
                    }
                    | if has_inline_cells {
                        super::frame_bank::HAS_INLINE_CELLS
                    } else {
                        0
                    }
                    | if lazy_args {
                        super::frame_bank::LAZY_ARGUMENTS
                    } else {
                        0
                    };
                let mut active = *src;
                if kind != super::vm_call_fast::PLAN_NO_UPVALUES && func.realm_upvalue_slots != 0 {
                    active.realm_binding_slots =
                        func.realm_upvalue_slots & tpl.received_upvalue_mask;
                }
                (
                    active,
                    flags,
                    super::frame_bank::NO_AUX,
                    std::ptr::from_ref(src).cast_mut(),
                    true,
                    src.fast_read_locals,
                )
            } else {
                let mut active = ActiveFrameCache::default();
                let (add_flags, written) = Vm::install_clean_direct_leaf_active_into(
                    &mut active,
                    func,
                    tpl,
                    call_plan,
                    false,
                )
                .expect("PLAN_CLEAN_SIMPLE without forcing always installs active");
                (active, add_flags, written, std::ptr::null_mut(), false, 0)
            }
        };
        if (add_flags & SEGMENT_PROMOTABLE) == 0
            && (!has_inline_cells
                || (runtime.active_storage.cell_top as u64)
                    <= super::frame_bank::INLINE_CELL_BASE_MASK)
        {
            let initial_flags = add_flags
                | if can_static {
                    super::frame_bank::EXEC_STATIC_ACTIVE
                } else {
                    0
                };
            let initial_written = if can_static {
                super::frame_bank::NO_AUX
            } else {
                written
            };
            let callee_base = runtime.active_storage.push_clean_direct_leaf(
                callee,
                recv,
                target,
                width,
                arguments.len(),
                NO_REG,
                initial_flags,
                initial_written,
                lexical_this,
            )?;
            let top = runtime.active_storage.frames.len() - 1;
            let frame_hdr = &mut runtime.active_storage.frames[top];
            frame_hdr.active_ptr = act_ptr;
            frame_hdr.bytecode = bc_ptr;
            frame_hdr.realm = realm_ptr;
            let inline_ok = stage_t4_arguments(
                &mut runtime.active_storage,
                top,
                callee_base,
                num_regs,
                copy_count,
                contiguous_param_base,
                arguments,
                lazy_args,
                has_inline_cells,
            );
            debug_assert!(inline_ok);
            let saved_js_frames = runtime.stack_policy.js_frames_cell().get();
            runtime
                .stack_policy
                .js_frames_cell()
                .set(saved_js_frames + 1);
            let outcome = unchecked::enter_fast_segment(
                &mut runtime.active_storage,
                top,
                boundary_depth,
                &mut active,
                None,
                None,
                true,
                &runtime.stack_policy,
                true,
                0,
                DispatchSegment::<false>,
            );
            let fast_ret_readable = (outcome.inst.flags & FLAG_SRC_LOCAL) == 0
                || if can_static {
                    let s = outcome.inst.a as usize;
                    s < 128 && (static_fast_read_locals & (1_u128 << s)) != 0
                } else {
                    active.fast_read_slot_hot(outcome.inst.a as usize)
                };
            if outcome.still_entry
                && outcome.tag == unchecked::SegmentTag::Miss
                && outcome.inst.op == RegOp::Return
                && runtime.stack_policy.interrupt_state_cell().get() == 0
                && fast_ret_readable
            {
                let storage = &mut runtime.active_storage;
                let ret_val = std::mem::replace(
                    &mut storage.registers[callee_base + outcome.inst.a as usize],
                    Value::undefined(),
                );
                let (before_frame, frame_tail) = storage.registers.split_at_mut(callee_base);
                if written_range_count == 0 {
                    // Nothing written in frame registers.
                } else if u32::from(written_range_count)
                    == super::frame_bank::WRITTEN_RANGE_COUNT_MANY
                {
                    let bc = before_frame[callee_base - PREFIX]
                        .as_function()
                        .expect("T4 callee function")
                        .bytecode
                        .as_deref()
                        .expect("T4 callee bytecode");
                    super::frame_bank::clear_written(
                        &mut frame_tail[..num_regs],
                        &bc.reg_code.written_ranges,
                        false,
                    );
                } else {
                    let wr = ((written_ranges_hi >> 32) as u32).to_ne_bytes();
                    for slot in &mut frame_tail[usize::from(wr[0])..usize::from(wr[1])] {
                        super::frame_bank::clear_slot(slot);
                    }
                    if written_range_count == 2 {
                        for slot in &mut frame_tail[usize::from(wr[2])..usize::from(wr[3])] {
                            super::frame_bank::clear_slot(slot);
                        }
                    }
                }
                if lazy_args && width > num_regs {
                    for slot in &mut frame_tail[num_regs..width] {
                        super::frame_bank::clear_slot(slot);
                    }
                }
                let _ = storage.pop_clean_simple();
                runtime.stack_policy.js_frames_cell().set(saved_js_frames);
                return Ok(ret_val);
            }
            return finish_t4_after_segment_exit(
                runtime,
                active,
                boundary_depth,
                top,
                initial_flags,
                saved_js_frames,
                outcome,
            );
        }
    }

    let pair_buf;
    let arg_slice = match arguments {
        DirectLeafArgs::Slice(slice) => slice,
        DirectLeafArgs::Pair(a, b) => {
            pair_buf = [
                super::vm_bindings::clone_local_value(a),
                super::vm_bindings::clone_local_value(b),
            ];
            &pair_buf[..]
        }
    };
    let mut vm = push_shared_stack_direct_leaf(
        callee,
        recv,
        target,
        arg_slice,
        runtime,
        call_plan,
        is_construct,
        boundary_depth,
        num_regs,
        width,
        lexical_this,
        copy_count,
        contiguous_param_base,
    )?;
    let result = vm.run();
    if result.is_ok() {
        finish_shared_stack_direct_leaf(&mut vm);
    }
    result
}

/// Cold handoff when a T4 single-segment fast entry exits on a non-Return miss,
/// frame switch, or interrupt: dispatches `outcome` directly without rewinding
/// `pc` or re-entering `enter_fast_segment` for the same missed instruction.
#[cold]
#[inline(never)]
fn finish_t4_after_segment_exit(
    runtime: &mut crate::context::RuntimeServices,
    active: ActiveFrameCache,
    boundary_depth: usize,
    top: usize,
    initial_flags: u32,
    saved_js_frames: usize,
    outcome: unchecked::SegmentOutcome,
) -> Result<Value, RuntimeError> {
    let mut vm = Vm {
        runtime,
        root_bytecode: None,
        root_env: None,
        active,
        boundary_depth,
    };
    if !outcome.still_entry && !outcome.active_synced {
        vm.finish_switched_fast_segment(top, 0, outcome);
    }
    let base_len = boundary_depth + 1;
    match outcome.tag {
        unchecked::SegmentTag::OutOfBounds => {
            let mut err = RuntimeError {
                thrown: None,
                message: "bytecode instruction pointer out of bounds".to_owned(),
            };
            vm.refine_segment_oob_error(&mut err);
            vm.runtime
                .stack_policy
                .js_frames_cell()
                .set(saved_js_frames);
            return Err(err);
        }
        unchecked::SegmentTag::Interrupt => {
            if let Err(err) =
                vm.handle_segment_interrupt(top, 0, outcome.still_entry, initial_flags)
            {
                vm.runtime
                    .stack_policy
                    .js_frames_cell()
                    .set(saved_js_frames);
                return Err(err);
            }
        }
        unchecked::SegmentTag::Miss => {
            crate::diagnostics::count!(fast_segment_miss_exits);
            let miss_res = vm.dispatch_cold_op(outcome.inst);
            match miss_res {
                Ok(None) => {}
                Ok(Some(FrameExit::Completed(completion)))
                    if vm.runtime.active_storage.frames.len() == base_len =>
                {
                    if vm.runtime.stack_policy.is_interrupted() {
                        vm.runtime
                            .stack_policy
                            .js_frames_cell()
                            .set(saved_js_frames);
                        return Err(RuntimeError::interrupted());
                    }
                    let out = match completion {
                        super::vm_result::Completion::Return(v) => Ok(v),
                        _ => Err(RuntimeError {
                            thrown: None,
                            message: "unexpected suspension in non-generator frame".to_owned(),
                        }),
                    };
                    if out.is_ok() {
                        finish_shared_stack_direct_leaf(&mut vm);
                    }
                    vm.runtime
                        .stack_policy
                        .js_frames_cell()
                        .set(saved_js_frames);
                    return out;
                }
                Err(mut error) if vm.runtime.active_storage.frames.len() == base_len => {
                    if vm.runtime.stack_policy.is_interrupted() {
                        vm.runtime
                            .stack_policy
                            .js_frames_cell()
                            .set(saved_js_frames);
                        return Err(RuntimeError::interrupted());
                    }
                    vm.refine_segment_oob_error(&mut error);
                    vm.runtime
                        .stack_policy
                        .js_frames_cell()
                        .set(saved_js_frames);
                    return Err(error);
                }
                Ok(Some(exit)) => {
                    let policy = std::rc::Rc::clone(&vm.runtime.stack_policy);
                    if let Err(err) = vm.settle_stacked_exit(Ok(exit), &policy) {
                        vm.runtime
                            .stack_policy
                            .js_frames_cell()
                            .set(saved_js_frames);
                        return Err(err);
                    }
                }
                Err(error) => {
                    let policy = std::rc::Rc::clone(&vm.runtime.stack_policy);
                    if let Err(err) = vm.settle_stacked_exit(Err(error), &policy) {
                        vm.runtime
                            .stack_policy
                            .js_frames_cell()
                            .set(saved_js_frames);
                        return Err(err);
                    }
                }
            }
        }
    }
    // `vm.run()` -> `run_completion()` saves/restores `js_frames` via
    // `scoped_js_frames()` and pushes every frame in `boundary_depth..frames.len()`;
    // restore `saved_js_frames` so `run_completion` accounts for all live frames exactly once.
    vm.runtime
        .stack_policy
        .js_frames_cell()
        .set(saved_js_frames);
    let result = vm.run();
    if result.is_ok() {
        finish_shared_stack_direct_leaf(&mut vm);
    }
    debug_assert_eq!(
        vm.runtime.stack_policy.js_frames_cell().get(),
        saved_js_frames
    );
    result
}

#[allow(clippy::too_many_arguments)]
#[inline]
fn stage_t4_arguments(
    storage: &mut super::frame_bank::FrameStorage,
    top: usize,
    callee_base: usize,
    num_regs: usize,
    copy_count: usize,
    contiguous_param_base: u16,
    arguments: DirectLeafArgs<'_>,
    lazy_args: bool,
    has_inline_cells: bool,
) -> bool {
    if copy_count > 0 {
        if contiguous_param_base != NO_REG {
            let param_base = usize::from(contiguous_param_base);
            let callee_regs = &mut storage.registers
                [callee_base + param_base..callee_base + param_base + copy_count];
            for (k, dst_slot) in callee_regs.iter_mut().enumerate() {
                super::frame_bank::store_into_undefined_slot(
                    dst_slot,
                    super::vm_bindings::clone_local_value(arguments.get(k)),
                );
            }
        } else {
            let (before, callee_tail) = storage.registers.split_at_mut(callee_base);
            let Some(callee_fn) = (before[callee_base - PREFIX]).as_function() else {
                unreachable!("pushed template callee");
            };
            let param_slots = &callee_fn
                .bytecode
                .as_deref()
                .expect("checked bytecode")
                .frame_template()
                .expect("checked template")
                .param_slots;
            for (k, &slot) in param_slots.iter().take(copy_count).enumerate() {
                super::frame_bank::store_into_undefined_slot(
                    &mut callee_tail[slot as usize],
                    super::vm_bindings::clone_local_value(arguments.get(k)),
                );
            }
        }
    }
    if lazy_args && !arguments.is_empty() {
        let raw_dst = &mut storage.registers
            [callee_base + num_regs..callee_base + num_regs + arguments.len()];
        for (k, dst_slot) in raw_dst.iter_mut().enumerate() {
            super::frame_bank::store_into_undefined_slot(
                dst_slot,
                super::vm_bindings::clone_local_value(arguments.get(k)),
            );
        }
    }
    if has_inline_cells {
        let bc = {
            let func = storage.registers[callee_base - PREFIX]
                .as_function()
                .expect("checked callee function");
            std::rc::Rc::clone(func.bytecode.as_ref().expect("checked bytecode"))
        };
        let tpl = bc.frame_template().expect("checked frame template");
        return super::vm_call_fast::populate_inline_cells_for_frame(
            storage,
            top,
            callee_base,
            tpl,
            &bc,
        );
    }
    true
}

#[allow(clippy::too_many_arguments)]
#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline)]
fn push_shared_stack_direct_leaf<'s>(
    callee: Value,
    recv: Value,
    target: Option<Value>,
    arguments: &[Value],
    runtime: &'s mut crate::context::RuntimeServices,
    call_plan: u16,
    is_construct: bool,
    boundary_depth: usize,
    num_regs: usize,
    width: usize,
    lexical_this: bool,
    copy_count: usize,
    contiguous_param_base: u16,
) -> Result<Vm<'static, 's>, RuntimeError> {
    let lazy_args = (call_plan & super::vm_call_fast::PLAN_LAZY_ARGUMENTS) != 0;
    let has_inline_cells = (call_plan & super::vm_call_fast::PLAN_HAS_INLINE_CELLS) != 0;
    let base_flags = if is_construct {
        super::frame_bank::CONSTRUCT
    } else {
        0
    } | if lazy_args {
        super::frame_bank::LAZY_ARGUMENTS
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
    let top = runtime.active_storage.frames.len() - 1;
    let _ = stage_t4_arguments(
        &mut runtime.active_storage,
        top,
        callee_base,
        num_regs,
        copy_count,
        contiguous_param_base,
        DirectLeafArgs::Slice(arguments),
        lazy_args,
        has_inline_cells,
    );
    let mut vm = Vm {
        runtime,
        root_bytecode: None,
        root_env: None,
        active: ActiveFrameCache::default(),
        boundary_depth,
    };
    vm.finalize_direct_leaf_push_from_top(call_plan);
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
        let flags = storage.frames[boundary_depth].flags;
        let base = storage.frames[boundary_depth].base as usize;
        let frame_width = usize::from(storage.frames[boundary_depth].width);
        let aux_idx = storage.frames[boundary_depth].aux_idx();
        let program = if aux_idx == super::frame_bank::NO_AUX {
            None
        } else {
            storage.aux[aux_idx as usize]
                .as_ref()
                .and_then(|a| a.program.as_deref())
        };
        let (before_frame, frame_tail) = storage.registers.split_at_mut(base);
        let prefix = &before_frame[base - PREFIX..base];
        let bc = frame_access::resolve_frame_bytecode(false, None, prefix, program);
        let num_regs = usize::from(bc.reg_code.num_registers);
        super::frame_bank::clear_written(
            &mut frame_tail[..num_regs.min(frame_width)],
            &bc.reg_code.written_ranges,
            storage.poison,
        );
        if (flags & super::frame_bank::LAZY_ARGUMENTS) != 0 && frame_width > num_regs {
            for slot in &mut frame_tail[num_regs..frame_width] {
                super::frame_bank::clear_slot(slot);
            }
        }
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
            self.dispatch_slow()
        } else {
            self.dispatch_fast()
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

    // SAFETY: `.qjs_hot.*` is an executable text section merged into `.text.qjs_hot`.
    #[cfg_attr(
        all(target_os = "linux", not(debug_assertions), not(test)),
        allow(unsafe_code),
        unsafe(link_section = ".qjs_hot.010_vm_dispatch_fast")
    )]
    #[inline(never)]
    fn dispatch_fast(&mut self) -> Result<FrameExit, RuntimeError> {
        self.dispatch_body::<false>()
    }

    // SAFETY: `.qjs_hot.*` is an executable text section merged into `.text.qjs_hot`.
    #[cfg_attr(
        all(target_os = "linux", not(debug_assertions), not(test)),
        allow(unsafe_code),
        unsafe(link_section = ".qjs_hot.910_vm_dispatch_slow")
    )]
    #[inline(never)]
    fn dispatch_slow(&mut self) -> Result<FrameExit, RuntimeError> {
        self.dispatch_body::<true>()
    }

    #[inline(always)]
    fn dispatch_body<const SLOW: bool>(&mut self) -> Result<FrameExit, RuntimeError> {
        'reload: loop {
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
            let is_root = top_idx == self.boundary_depth;
            let allow_fast_calls = !SLOW
                && !self.runtime.binding_debug.forcing()
                && !self.runtime.active_storage.poison;
            if !SLOW && (flags & SEGMENT_PROMOTABLE) != 0 {
                if let Some(exit) =
                    self.dispatch_promoted_segment(top_idx, flags, is_root, allow_fast_calls)?
                {
                    return Ok(exit);
                }
                continue 'reload;
            }
            let root_env = self.root_env.as_deref();
            // Phase 1: branded handles live ONLY inside `enter_fast_segment`;
            // commits `pc` & `storage.frames.set_len` before returning `&mut self`.
            let outcome = unchecked::enter_fast_segment(
                &mut self.runtime.active_storage,
                top_idx,
                self.boundary_depth,
                &mut self.active,
                self.root_bytecode,
                root_env,
                is_root,
                &self.runtime.stack_policy,
                allow_fast_calls,
                0,
                DispatchSegment::<SLOW>,
            );
            if !outcome.still_entry && !outcome.active_synced {
                self.finish_switched_fast_segment(top_idx, 0, outcome);
            }
            match outcome.tag {
                unchecked::SegmentTag::OutOfBounds => {
                    return Err(RuntimeError {
                        thrown: None,
                        message: "bytecode instruction pointer out of bounds".to_owned(),
                    });
                }
                unchecked::SegmentTag::Interrupt => {
                    self.handle_segment_interrupt(top_idx, 0, outcome.still_entry, flags)?;
                    continue 'reload;
                }
                unchecked::SegmentTag::Miss => {
                    crate::diagnostics::count!(fast_segment_miss_exits);
                }
            }
            // Phase 2: `&mut self` has sole exclusive provenance (`Vec` growth,
            // dynamic scopes, exceptions, and re-entrant calls are sound).
            if let Some(exit) = self.dispatch_cold_op(outcome.inst)? {
                return Ok(exit);
            }
        }
    }

    #[inline(always)]
    fn dispatch_cold_op(&mut self, slow_inst: RegInst) -> Result<Option<FrameExit>, RuntimeError> {
        let exit = match slow_inst.op {
            RegOp::Return => cold_return(self, slow_inst)?,
            RegOp::Call => cold_call(self, slow_inst)?,
            RegOp::CallResolved => cold_call_resolved(self, slow_inst)?,
            RegOp::CallLocal => cold_call_local(self, slow_inst)?,
            _ => COLD_TABLE[slow_inst.op as usize](self, slow_inst)?,
        };
        match exit {
            None
            | Some(FrameExit::PushedFrame | FrameExit::RefreshBindings | FrameExit::SwitchMode) => {
                Ok(None)
            }
            Some(other) => Ok(Some(other)),
        }
    }

    #[cold]
    #[inline(never)]
    fn dispatch_promoted_segment(
        &mut self,
        top_idx: usize,
        flags: u32,
        is_root: bool,
        allow_fast_calls: bool,
    ) -> Result<Option<FrameExit>, RuntimeError> {
        let promoted = self.try_enter_segment_promotion(top_idx, flags);
        let root_env = self.root_env.as_deref();
        let outcome = unchecked::enter_fast_segment(
            &mut self.runtime.active_storage,
            top_idx,
            self.boundary_depth,
            &mut self.active,
            self.root_bytecode,
            root_env,
            is_root,
            &self.runtime.stack_policy,
            allow_fast_calls,
            promoted,
            DispatchSegment::<false>,
        );
        if outcome.still_entry {
            if promoted != 0 {
                self.finish_segment_promotion_depth0(top_idx, promoted, outcome.pc, outcome.tag);
            }
        } else if !outcome.active_synced {
            self.finish_switched_fast_segment(top_idx, promoted, outcome);
        }
        match outcome.tag {
            unchecked::SegmentTag::OutOfBounds => Err(RuntimeError {
                thrown: None,
                message: "bytecode instruction pointer out of bounds".to_owned(),
            }),
            unchecked::SegmentTag::Interrupt => {
                self.handle_segment_interrupt(top_idx, promoted, outcome.still_entry, flags)?;
                Ok(None)
            }
            unchecked::SegmentTag::Miss => {
                crate::diagnostics::count!(fast_segment_miss_exits);
                self.dispatch_cold_op(outcome.inst)
            }
        }
    }

    #[cold]
    #[inline(never)]
    fn finish_switched_fast_segment(
        &mut self,
        entry_idx: usize,
        promoted: u8,
        outcome: unchecked::SegmentOutcome,
    ) -> u128 {
        if outcome.entry_survived {
            if promoted != 0 {
                self.restore_segment_promotion_state(entry_idx, promoted);
            }
            if (self.runtime.active_storage.frames[entry_idx].flags
                & super::frame_bank::EXEC_STATIC_ACTIVE)
                == 0
            {
                self.flush_active_to_idx(entry_idx);
            }
            if promoted != 0 {
                self.finish_segment_promotion_slots(
                    entry_idx,
                    promoted,
                    outcome.pc,
                    outcome.tag,
                    outcome.end_idx != entry_idx,
                );
            }
        }
        self.load_active_from_top();
        self.active.authoritative_slots
    }

    #[cold]
    #[inline(never)]
    fn handle_segment_interrupt(
        &mut self,
        top_idx: usize,
        promoted: u8,
        still_entry: bool,
        flags: u32,
    ) -> Result<(), RuntimeError> {
        if promoted == 0 {
            if still_entry && self.runtime.active_storage.frame_cold(top_idx).is_some() {
                self.reset_global_promotion_cooldown(top_idx, flags);
            }
            self.maybe_recover_ro_upvalue_demotes();
        }
        self.runtime.stack_policy.poll_interrupt_slow()
    }

    /// Bounded recovery for `FrameTemplate::ro_upvalue_demotes`: once a
    /// non-promoted hot loop reaches a clean segment interrupt inside its
    /// read-only upvalue loop span, reset the demote counter so subsequent
    /// calls can re-enter `PROMOTE_RO_UPVALUES` instead of staying permanently
    /// latched off after transient early writes.
    #[cold]
    #[inline(never)]
    fn maybe_recover_ro_upvalue_demotes(&self) {
        let cur_top = self.top_index();
        let frame = &self.runtime.active_storage.frames[cur_top];
        let base = frame.base as usize;
        let Some(func) = self.runtime.active_storage.registers[base - PREFIX].as_function() else {
            return;
        };
        let Some(bc) = func.bytecode.as_deref() else {
            return;
        };
        let Some(tpl) = bc.frame_template() else {
            return;
        };
        if !tpl.ro_upvalue_promotion_enabled()
            && tpl.has_flag(super::ir::TPL_PROMOTE_RO_UPVALUES)
            && tpl.ro_loop_min_pc <= frame.pc
            && frame.pc <= tpl.ro_loop_max_pc
        {
            tpl.reset_ro_upvalue_demotes();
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

/// Phase-2 cold handler function pointer using exact 3-GPR System V ABI
/// (`%rdi = &mut Vm`, `%rsi/%rdx = 12-byte RegInst`).
type ColdOpHandler =
    for<'a, 's> fn(&mut Vm<'a, 's>, RegInst) -> Result<Option<FrameExit>, RuntimeError>;

const NUM_REG_OPS: usize = RegOp::Unreachable as usize + 1;

macro_rules! build_cold_table {
    ($($op:ident => $handler:ident),+ $(,)?) => {{
        // Compile-time exhaustiveness guard: fails if any `RegOp` variant is missing.
        const fn _assert_exhaustive(op: RegOp) {
            match op {
                $(RegOp::$op => {},)+
            }
        }
        let _ = _assert_exhaustive;
        let mut table: [ColdOpHandler; NUM_REG_OPS] = [cold_general_op; NUM_REG_OPS];
        $(table[RegOp::$op as usize] = $handler;)+
        table
    }};
}

/// Direct-indexed Phase-2 dispatch table for every [`RegOp`] variant.
///
/// Invoked from `Vm::dispatch`'s `'reload` loop after `enter_fast_segment`
/// commits `pc` & `storage.frames.set_len` and returns sole exclusive `&mut Vm`
/// provenance, eliminating multi-level miss switches and outer `FrameExit`
/// bounces.
static COLD_TABLE: [ColdOpHandler; NUM_REG_OPS] = build_cold_table! {
    // Call / return / construct misses (no `Rc<Bytecode>` clone, tiny stack frame
    // so recursive native callbacks preserve maximum JS stack depth).
    Return => cold_return,
    CallLocal => cold_call_local,
    Call => cold_call,
    CallResolved => cold_call_resolved,
    CallGlobal => cold_call_global,
    New => cold_new,
    CallResolvedGuardedMathUnary => cold_call_resolved_guarded_math_unary,

    // Register / binding / property / ALU misses needing no `Bytecode` side tables.
    ClearLocal => cold_clear_local,
    LoadLocal => cold_load_local,
    StoreLocal => cold_store_local,
    AssignLocal => cold_assign_local,
    LoadThis => cold_load_this,
    GetPropIndex => cold_get_prop_index,
    GetProp => cold_get_prop,
    SetProp => cold_set_prop,
    SetPropIndex => cold_set_prop_index,
    Unary => cold_unary,
    ToPropertyKeyForAccess => cold_to_property_key_for_access,
    ToNumeric => cold_to_numeric,
    Update => cold_update,
    UpdateLocal => cold_update_local,
    Binary => cold_binary,
    Add => cold_binary,
    Sub => cold_binary,
    Mul => cold_binary,
    CompareJumpFalse => cold_compare_jump_false,
    CmpLtJumpFalse => cold_compare_jump_false,
    JumpIfFalse => cold_jump_if_local,
    JumpIfTrue => cold_jump_if_local,
    JumpIfNotNullish => cold_jump_if_local,
    LoadLocalOrUndefined => cold_load_local_or_undefined,
    DefineObjectProperty => cold_define_object_property,
    ForInKeyIsEnumerable => cold_for_in_key_is_enumerable,
    NewObjectLiteral => cold_new_object_literal,
    RequireObjectCoercible => cold_require_object_coercible,

    // Ops requiring `Bytecode` constants / sites / caches.
    BindingBoundary => cold_binding_boundary,
    StoreConstLocal => cold_store_const_local,
    LoadGlobal => cold_global_op,
    StoreGlobalStrict => cold_global_op,
    StoreGlobalSloppy => cold_global_op,
    StoreLocalOrGlobalSloppy => cold_global_op,
    UpdateGlobal => cold_global_op,
    BinaryGlobal => cold_global_op,
    GetPropNamed => cold_named_prop_op,
    GetThisPropNamed => cold_named_prop_op,
    GetThisMethodNamed => cold_named_prop_op,
    GetMethodNamed => cold_named_prop_op,
    SetPropNamed => cold_named_prop_op,
    BinaryConst => cold_binary_const,
    AddConst => cold_binary_const,
    StrictEqConst => cold_binary_const,
    CompareConstJumpFalse => cold_compare_const_jump_false,
    CmpConstStrictEqJumpFalse => cold_compare_const_jump_false,
    CompareGlobalConstJumpFalse => cold_compare_global_const_jump_false,

    // General ops.
    LoadConst => cold_general_op,
    Dup => cold_general_op,
    ClearReg => cold_general_op,
    AppendStringLiteralLocal => cold_general_op,
    AppendStringLiteralGlobal => cold_general_op,
    NewArray => cold_general_op,
    NewConstArray => cold_general_op,
    ExtendArray => cold_general_op,
    NewObjectDataLiteral => cold_general_op,
    EnumerateKeys => cold_general_op,
    Typeof => cold_general_op,
    FreshIterationScope => cold_general_op,
    YieldDelegate => cold_general_op,
    Jump => cold_general_op,
    Unreachable => cold_general_op,

    // Rare ops (directly invoke `run_rare_op`, skipping `run_general_op`).
    LoadNewTarget => cold_rare_op,
    DefineGlobalVar => cold_rare_op,
    TypeofGlobal => cold_rare_op,
    EnterWith => cold_rare_op,
    ExitWith => cold_rare_op,
    LoadIdentWith => cold_rare_op,
    ResolveIdentWith => cold_rare_op,
    LoadResolvedIdentWith => cold_rare_op,
    StoreIdentWith => cold_rare_op,
    StoreResolvedIdentWith => cold_rare_op,
    TypeofIdentWith => cold_rare_op,
    DeleteIdentWith => cold_rare_op,
    NewTemplateObject => cold_rare_op,
    NewRegExp => cold_rare_op,
    EnterDisposableScope => cold_rare_op,
    RegisterDisposable => cold_rare_op,
    RegisterAsyncDisposable => cold_rare_op,
    DisposeScope => cold_rare_op,
    DisposeAsyncStep => cold_rare_op,
    DisposeAsyncRejected => cold_rare_op,
    SetComputedFunctionName => cold_rare_op,
    CopyObjectSpread => cold_rare_op,
    GetIterator => cold_rare_op,
    GetAsyncIterator => cold_rare_op,
    AsyncIteratorComplete => cold_rare_op,
    IteratorStep => cold_rare_op,
    IteratorRest => cold_rare_op,
    ObjectRestExcluding => cold_rare_op,
    GetPrivate => cold_rare_op,
    SetPrivate => cold_rare_op,
    PrivateIn => cold_rare_op,
    DeleteProp => cold_rare_op,
    DeleteIdent => cold_rare_op,
    RequireCallable => cold_rare_op,
    CallDirectEval => cold_rare_op,
    CallSpread => cold_rare_op,
    CallDirectEvalSpread => cold_rare_op,
    IteratorClose => cold_rare_op,
    NewSpread => cold_rare_op,
    NewFunction => cold_rare_op,
    NewClass => cold_rare_op,
    BeginClass => cold_rare_op,
    DefineClassElement => cold_rare_op,
    FinishClass => cold_rare_op,
    SuperGet => cold_super_named_op,
    SuperReference => cold_rare_op,
    SuperGetComputed => cold_rare_op,
    SuperSet => cold_rare_op,
    SuperSetComputed => cold_rare_op,
    SuperMethod => cold_super_named_op,
    SuperMethodComputed => cold_rare_op,
    CallResolvedSpread => cold_rare_op,
    SuperCall => cold_rare_op,
    SuperCallSpread => cold_rare_op,
    ToString => cold_rare_op,
    ToPropertyKey => cold_rare_op,
    AbruptJump => cold_rare_op,
    EnterTry => cold_rare_op,
    ExitTry => cold_rare_op,
    EndFinally => cold_rare_op,
    Throw => cold_rare_op,
    ThrowReferenceError => cold_rare_op,
    LoadRestArguments => cold_rare_op,
    FunctionPrologueEnd => cold_rare_op,
    Yield => cold_rare_op,
    Await => cold_rare_op,
    ImportCall => cold_rare_op,
    ImportMeta => cold_rare_op,
};

fn cold_return(vm: &mut Vm<'_, '_>, inst: RegInst) -> Result<Option<FrameExit>, RuntimeError> {
    let src_is_local = (inst.flags & FLAG_SRC_LOCAL) != 0;
    if vm.try_fast_return_to_caller(inst.a, src_is_local) {
        return Ok(None);
    }
    vm.inline_return(inst.a, src_is_local)
}

fn cold_call_local(vm: &mut Vm<'_, '_>, inst: RegInst) -> Result<Option<FrameExit>, RuntimeError> {
    let argc_tag = inst.flags & 0x03;
    let discard = (inst.flags & 0x40) != 0;
    if argc_tag == crate::bytecode::reg_code::CALL_CONTIGUOUS_ARGS_TAG {
        return vm.op_call_local_contiguous(inst.a, inst.b, inst.imm as usize, discard);
    }
    let argc = argc_tag as usize;
    let temp_flags = inst.flags & (FLAG_CALL_ARG0_TEMP | FLAG_CALL_ARG1_TEMP);
    if let Some(exit) = vm.try_fast_call_local(
        inst.a,
        inst.b,
        inst.c,
        inst.imm as u16,
        argc,
        temp_flags,
        discard,
    )? {
        return Ok(exit);
    }
    vm.op_call_local(
        inst.a,
        inst.b,
        inst.c,
        inst.imm as u16,
        argc,
        temp_flags,
        discard,
    )
}

fn cold_call(vm: &mut Vm<'_, '_>, inst: RegInst) -> Result<Option<FrameExit>, RuntimeError> {
    vm.call_with_discard(inst.a, inst.b, inst.imm as usize, (inst.flags & 0x40) != 0)
}

fn cold_call_resolved(
    vm: &mut Vm<'_, '_>,
    inst: RegInst,
) -> Result<Option<FrameExit>, RuntimeError> {
    vm.call_resolved_with_discard(inst.a, inst.b, inst.imm as usize, (inst.flags & 0x40) != 0)
}

fn cold_call_global(vm: &mut Vm<'_, '_>, inst: RegInst) -> Result<Option<FrameExit>, RuntimeError> {
    let argc_tag = inst.flags & 0x03;
    let discard = (inst.flags & 0x40) != 0;
    if argc_tag == crate::bytecode::reg_code::CALL_CONTIGUOUS_ARGS_TAG {
        return vm.op_call_global_contiguous(
            inst.a,
            inst.imm as usize,
            usize::from(inst.c),
            discard,
        );
    }
    let argc = argc_tag as usize;
    let temp_flags = inst.flags & (FLAG_CALL_ARG0_TEMP | FLAG_CALL_ARG1_TEMP);
    vm.handle_call_global(
        inst.a,
        inst.imm as usize,
        inst.b,
        inst.c,
        argc,
        temp_flags,
        discard,
    )
}

fn cold_new(vm: &mut Vm<'_, '_>, inst: RegInst) -> Result<Option<FrameExit>, RuntimeError> {
    vm.construct_with_discard(inst.a, inst.b, inst.imm as usize, (inst.flags & 0x40) != 0)
}

fn cold_call_resolved_guarded_math_unary(
    vm: &mut Vm<'_, '_>,
    inst: RegInst,
) -> Result<Option<FrameExit>, RuntimeError> {
    vm.call_resolved_guarded_math(inst)
}

fn cold_clear_local(vm: &mut Vm<'_, '_>, inst: RegInst) -> Result<Option<FrameExit>, RuntimeError> {
    vm.op_clear_local(inst.a as usize)?;
    Ok(None)
}

fn cold_load_local(vm: &mut Vm<'_, '_>, inst: RegInst) -> Result<Option<FrameExit>, RuntimeError> {
    vm.op_load_local(inst.a, inst.b as usize)?;
    Ok(None)
}

fn cold_store_local(vm: &mut Vm<'_, '_>, inst: RegInst) -> Result<Option<FrameExit>, RuntimeError> {
    vm.op_store_local(inst.a as usize, inst.b, (inst.flags & FLAG_SRC_LOCAL) != 0)?;
    Ok(None)
}

fn cold_assign_local(
    vm: &mut Vm<'_, '_>,
    inst: RegInst,
) -> Result<Option<FrameExit>, RuntimeError> {
    vm.op_assign_local(inst.a as usize, inst.b, (inst.flags & FLAG_SRC_LOCAL) != 0)?;
    Ok(None)
}

fn cold_load_this(vm: &mut Vm<'_, '_>, inst: RegInst) -> Result<Option<FrameExit>, RuntimeError> {
    vm.op_load_this(inst.a)?;
    Ok(None)
}

fn cold_get_prop_index(
    vm: &mut Vm<'_, '_>,
    inst: RegInst,
) -> Result<Option<FrameExit>, RuntimeError> {
    vm.op_get_prop_index(inst.a, inst.b, inst.c, inst.imm as usize, inst.flags)?;
    Ok(None)
}

fn cold_get_prop(vm: &mut Vm<'_, '_>, inst: RegInst) -> Result<Option<FrameExit>, RuntimeError> {
    vm.op_get_prop(inst.a, inst.b, inst.c, inst.flags)
}

fn cold_set_prop(vm: &mut Vm<'_, '_>, inst: RegInst) -> Result<Option<FrameExit>, RuntimeError> {
    vm.op_set_prop(inst.a, inst.b, inst.c, inst.imm, inst.flags)
}

fn cold_set_prop_index(
    vm: &mut Vm<'_, '_>,
    inst: RegInst,
) -> Result<Option<FrameExit>, RuntimeError> {
    vm.op_set_prop_index(inst.a, inst.b, inst.c, inst.imm as usize, inst.flags)?;
    Ok(None)
}

fn cold_unary(vm: &mut Vm<'_, '_>, inst: RegInst) -> Result<Option<FrameExit>, RuntimeError> {
    vm.op_unary(inst.a, inst.b, inst.flags & !FLAG_UNARY_STATIC)?;
    Ok(None)
}

fn cold_to_property_key_for_access(
    vm: &mut Vm<'_, '_>,
    inst: RegInst,
) -> Result<Option<FrameExit>, RuntimeError> {
    vm.op_to_property_key_for_access(inst.a, inst.b, inst.flags)?;
    Ok(None)
}

fn cold_to_numeric(vm: &mut Vm<'_, '_>, inst: RegInst) -> Result<Option<FrameExit>, RuntimeError> {
    vm.op_to_numeric(inst.a, inst.b)?;
    Ok(None)
}

fn cold_update(vm: &mut Vm<'_, '_>, inst: RegInst) -> Result<Option<FrameExit>, RuntimeError> {
    vm.op_update(inst.a, inst.b, decode_update_op(inst.flags))?;
    Ok(None)
}

fn cold_update_local(
    vm: &mut Vm<'_, '_>,
    inst: RegInst,
) -> Result<Option<FrameExit>, RuntimeError> {
    vm.op_update_local(inst.a as usize, inst.b, inst.flags)?;
    Ok(None)
}

fn cold_binary(vm: &mut Vm<'_, '_>, inst: RegInst) -> Result<Option<FrameExit>, RuntimeError> {
    let raw_flags = if inst.op == RegOp::Binary {
        inst.flags
    } else {
        inst.flags & !FLAG_SPEC_BIN_STATIC
    };
    let op = decode_binary_op(raw_flags & FLAG_BIN_OP_MASK);
    vm.op_binary(inst.a, inst.b, inst.c, op, raw_flags)?;
    Ok(None)
}

fn cold_compare_jump_false(
    vm: &mut Vm<'_, '_>,
    inst: RegInst,
) -> Result<Option<FrameExit>, RuntimeError> {
    let raw_flags = if inst.op == RegOp::CmpLtJumpFalse {
        inst.flags & !FLAG_SPEC_CMP_STATIC
    } else {
        inst.flags
    };
    vm.op_compare_jump_false(inst.a, inst.b, inst.c, raw_flags, inst.imm as usize)?;
    Ok(None)
}

fn cold_jump_if_local(
    vm: &mut Vm<'_, '_>,
    inst: RegInst,
) -> Result<Option<FrameExit>, RuntimeError> {
    debug_assert!((inst.flags & FLAG_SRC_LOCAL) != 0);
    vm.op_jump_if_local(inst.op, inst.a as usize, inst.imm as usize)?;
    Ok(None)
}

fn cold_load_local_or_undefined(
    vm: &mut Vm<'_, '_>,
    inst: RegInst,
) -> Result<Option<FrameExit>, RuntimeError> {
    let value = vm.load_local_or_undefined(inst.b as usize)?;
    vm.write_reg(inst.a, value);
    Ok(None)
}

fn cold_define_object_property(
    vm: &mut Vm<'_, '_>,
    inst: RegInst,
) -> Result<Option<FrameExit>, RuntimeError> {
    vm.define_object_property(
        inst.a,
        inst.b,
        inst.c,
        decode_object_property_meta(inst.flags),
    )?;
    Ok(None)
}

fn cold_for_in_key_is_enumerable(
    vm: &mut Vm<'_, '_>,
    inst: RegInst,
) -> Result<Option<FrameExit>, RuntimeError> {
    vm.for_in_key_is_enumerable(inst.a, inst.b, inst.c)?;
    Ok(None)
}

fn cold_new_object_literal(
    vm: &mut Vm<'_, '_>,
    inst: RegInst,
) -> Result<Option<FrameExit>, RuntimeError> {
    vm.new_object_literal(inst.a);
    Ok(None)
}

fn cold_require_object_coercible(
    vm: &mut Vm<'_, '_>,
    inst: RegInst,
) -> Result<Option<FrameExit>, RuntimeError> {
    vm.op_require_object_coercible(inst.a, inst.flags)?;
    Ok(None)
}

fn cold_binding_boundary(
    vm: &mut Vm<'_, '_>,
    inst: RegInst,
) -> Result<Option<FrameExit>, RuntimeError> {
    let owner = vm.clone_current_bytecode();
    let program = FrameProgramView::new(&owner);
    let cleanup = (inst.flags & 1) != 0;
    let event = ((inst.flags & 2) != 0).then_some(inst.imm as usize);
    let authority = vm.active.authoritative_slots;
    vm.run_binding_boundary(&program, event, cleanup, authority)
}

fn cold_store_const_local(
    vm: &mut Vm<'_, '_>,
    inst: RegInst,
) -> Result<Option<FrameExit>, RuntimeError> {
    let owner = vm.clone_current_bytecode();
    let program = FrameProgramView::new(&owner);
    vm.op_store_const_local(
        program.bytecode.constants(),
        inst.a as usize,
        inst.imm as usize,
        (inst.flags & FLAG_STORE_CONST_ASSIGN) != 0,
    )?;
    Ok(None)
}

fn cold_global_op(vm: &mut Vm<'_, '_>, inst: RegInst) -> Result<Option<FrameExit>, RuntimeError> {
    let owner = vm.clone_current_bytecode();
    let program = FrameProgramView::new(&owner);
    let reg_code = program.reg_code;
    match inst.op {
        RegOp::LoadGlobal => {
            let idx = inst.imm as usize;
            vm.op_load_global(
                inst.a,
                &reg_code.strings[idx],
                &reg_code.global_caches()[idx],
            )?;
        }
        RegOp::StoreGlobalStrict => {
            let idx = inst.imm as usize;
            vm.op_store_global_strict(
                inst.a,
                &reg_code.strings[idx],
                &reg_code.global_caches()[idx],
            )?;
        }
        RegOp::StoreGlobalSloppy => {
            let idx = inst.imm as usize;
            vm.op_store_global_sloppy(
                inst.b as usize,
                inst.a,
                &reg_code.strings[idx],
                &reg_code.global_caches()[idx],
            )?;
        }
        RegOp::StoreLocalOrGlobalSloppy => {
            let idx = inst.imm as usize;
            vm.op_store_local_or_global_sloppy(
                inst.b as usize,
                inst.a,
                &reg_code.strings[idx],
                &reg_code.global_caches()[idx],
            )?;
        }
        RegOp::UpdateGlobal => {
            let idx = inst.imm as usize;
            let op = decode_update_op(inst.flags & 0x03);
            let kind = inst.flags >> 2;
            vm.op_update_global(
                kind,
                inst.b as usize,
                op,
                &reg_code.strings[idx],
                &reg_code.global_caches()[idx],
            )?;
        }
        RegOp::BinaryGlobal => {
            let op = decode_binary_op(inst.flags & 0x1f);
            let rhs_kind = inst.flags >> 5;
            vm.op_binary_global(
                program.bytecode.constants(),
                &reg_code.strings,
                reg_code.global_caches(),
                inst.a,
                inst.b as usize,
                inst.c as usize,
                rhs_kind,
                op,
                inst.imm as u8,
            )?;
        }
        _ => unreachable!("non-global op routed to cold_global_op"),
    }
    Ok(None)
}

fn cold_named_prop_op(
    vm: &mut Vm<'_, '_>,
    inst: RegInst,
) -> Result<Option<FrameExit>, RuntimeError> {
    let owner = vm.clone_current_bytecode();
    let program = FrameProgramView::new(&owner);
    let reg_code = program.reg_code;
    match inst.op {
        RegOp::GetPropNamed => {
            let site = &reg_code.named_get_sites()[inst.imm as usize];
            vm.op_get_prop_named(program.bytecode, inst.a, inst.b, inst.c, site, inst.flags)
        }
        RegOp::GetThisPropNamed => {
            let site = &reg_code.named_get_sites()[inst.imm as usize];
            vm.op_get_this_prop_named(program.bytecode, inst.a, site, inst.flags)
        }
        RegOp::GetThisMethodNamed => {
            let site = &reg_code.named_get_sites()[inst.imm as usize];
            vm.op_get_this_method_named(program.bytecode, inst.a, site)
        }
        RegOp::GetMethodNamed => {
            let site = &reg_code.named_get_sites()[inst.imm as usize];
            vm.op_get_method_named(program.bytecode, inst.a, inst.b, inst.c, site)
        }
        RegOp::SetPropNamed => {
            let site = &reg_code.named_set_sites()[inst.imm as usize];
            vm.op_set_prop_named(
                program.bytecode,
                inst.a,
                inst.b,
                inst.c,
                &site.key,
                site.name,
                site.cache.as_ref(),
                inst.flags,
            )
        }
        _ => unreachable!("non-named-prop op routed to cold_named_prop_op"),
    }
}

fn cold_super_named_op(
    vm: &mut Vm<'_, '_>,
    inst: RegInst,
) -> Result<Option<FrameExit>, RuntimeError> {
    let owner = vm.clone_current_bytecode();
    let program = FrameProgramView::new(&owner);
    let site = &program.reg_code.named_get_sites()[inst.imm as usize];
    vm.super_named_get(
        program.bytecode,
        inst.a,
        site,
        inst.op == RegOp::SuperMethod,
    )
}

fn cold_binary_const(
    vm: &mut Vm<'_, '_>,
    inst: RegInst,
) -> Result<Option<FrameExit>, RuntimeError> {
    let owner = vm.clone_current_bytecode();
    let program = FrameProgramView::new(&owner);
    let raw_flags = if inst.op == RegOp::BinaryConst {
        inst.flags & !FLAG_BIN_CONST_STATIC
    } else {
        inst.flags & !FLAG_SPEC_BIN_STATIC
    };
    let op = decode_binary_op(raw_flags & FLAG_BIN_OP_MASK);
    vm.op_binary_const(
        program.bytecode.constants(),
        inst.a,
        inst.b,
        inst.c as usize,
        op,
        raw_flags,
    )?;
    Ok(None)
}

fn cold_compare_const_jump_false(
    vm: &mut Vm<'_, '_>,
    inst: RegInst,
) -> Result<Option<FrameExit>, RuntimeError> {
    let owner = vm.clone_current_bytecode();
    let program = FrameProgramView::new(&owner);
    let raw_flags = if inst.op == RegOp::CmpConstStrictEqJumpFalse {
        inst.flags & !FLAG_SPEC_CMP_STATIC
    } else {
        inst.flags & !FLAG_CMP_CONST_STATIC
    };
    vm.op_compare_const_jump_false(
        program.bytecode.constants(),
        inst.a,
        inst.b,
        inst.c as usize,
        raw_flags,
        inst.imm as usize,
    )?;
    Ok(None)
}

fn cold_compare_global_const_jump_false(
    vm: &mut Vm<'_, '_>,
    inst: RegInst,
) -> Result<Option<FrameExit>, RuntimeError> {
    let owner = vm.clone_current_bytecode();
    let program = FrameProgramView::new(&owner);
    let reg_code = program.reg_code;
    let str_idx = inst.b as usize;
    vm.op_compare_global_const_jump_false(
        program.bytecode.constants(),
        inst.a,
        &reg_code.strings[str_idx],
        &reg_code.global_caches()[str_idx],
        inst.c as usize,
        decode_binary_op(inst.flags),
        inst.imm as usize,
    )?;
    Ok(None)
}

fn cold_general_op(vm: &mut Vm<'_, '_>, inst: RegInst) -> Result<Option<FrameExit>, RuntimeError> {
    let owner = vm.clone_current_bytecode();
    let program = FrameProgramView::new(&owner);
    let exit = vm.run_general_op(inst, &program)?;
    if exit.is_none() {
        vm.verify_binding_authority();
    }
    Ok(exit)
}

fn cold_rare_op(vm: &mut Vm<'_, '_>, inst: RegInst) -> Result<Option<FrameExit>, RuntimeError> {
    let owner = vm.clone_current_bytecode();
    let program = FrameProgramView::new(&owner);
    let exit = vm.run_rare_op(inst, program.reg_code)?;
    if exit.is_none() {
        vm.verify_binding_authority();
    }
    Ok(exit)
}
