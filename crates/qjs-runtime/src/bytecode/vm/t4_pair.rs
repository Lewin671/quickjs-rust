//! Pinned single-segment T4 direct-leaf pair execution for native comparator
//! loops (e.g. `Array.prototype.sort` / `toSorted`).
//!
//! Instead of pushing and popping the callee's 64-byte `ExecFrame`, resolving
//! receiver/bytecode/template metadata, and updating `js_frames` on every
//! comparison (`O(n log n)`), a `CLEAN_SIMPLE` static-active comparator frame
//! is pushed once before the sort loop and reused across comparisons. Any
//! non-Return exit (exception, deopt, interrupt, or caller-demotion) or
//! non-numeric return value unpins cleanly before re-entering JS.

use super::super::frame_bank::{
    CLEAN_SIMPLE, DIRECT_MUTABLE_UPVALUES, EXEC_STATIC_ACTIVE, ExecFrame, FAST_CAPTURED_CELLS,
    HAS_AUX, HAS_OWNER, NO_AUX, PREFIX, READONLY_UPVALUES, SEGMENT_PROMOTABLE, STRICT,
    WRITTEN_RANGE_COUNT_MANY, clear_slot, clear_written, receiver, store_into_undefined_slot,
};
use super::super::ir::TPL_PROMOTE_EXTRA_GLOBALS;
use super::super::reg_code::{FLAG_SRC_LOCAL, NO_REG, RegOp};
use super::super::vm_bindings::clone_local_value;
use super::super::vm_call_fast::{
    PLAN_CLEAN_SIMPLE, PLAN_DIRECT_MUTABLE_UPVALUES, PLAN_HAS_INLINE_CELLS, PLAN_LAZY_ARGUMENTS,
    PLAN_NO_UPVALUES, PLAN_READONLY_UPVALUES, PLAN_SLOPPY_DIRECT, PLAN_UPVALUE_KIND_MASK,
};
use super::{
    ActiveFrameCache, Vm, dispatch::DispatchSegment, eval_shared_stack_direct_leaf_pair,
    finish_t4_after_segment_exit, unchecked,
};
use crate::{RuntimeError, Value, context::RuntimeServices};

struct PinnedState {
    boundary_depth: usize,
    top: usize,
    callee_base: usize,
    num_regs: usize,
    copy_count: usize,
    param_base: usize,
    initial_flags: u32,
    frame_template: ExecFrame,
    active_template: ActiveFrameCache,
    active: ActiveFrameCache,
    static_fast_read_locals: u128,
    written_range_count: u8,
    written_ranges_hi: u64,
    saved_js_frames: usize,
}

/// Reusable pinned T4 comparator session for two-argument direct-leaf JS
/// functions. Callers must call [`Self::unpin`] before returning or invoking
/// any re-entrant JS operation (such as `ToNumber` on a non-number result).
pub(crate) struct PinnedDirectLeafPair {
    callee: Value,
    call_plan: u16,
    pinned: Option<PinnedState>,
}

impl PinnedDirectLeafPair {
    pub(crate) fn new(
        callee: Value,
        call_plan: u16,
        runtime: &mut RuntimeServices,
    ) -> Result<Self, RuntimeError> {
        let lazy_args = (call_plan & PLAN_LAZY_ARGUMENTS) != 0;
        let has_inline_cells = (call_plan & PLAN_HAS_INLINE_CELLS) != 0;
        if (call_plan & PLAN_CLEAN_SIMPLE) == 0 || lazy_args || has_inline_cells {
            return Ok(Self {
                callee,
                call_plan,
                pinned: None,
            });
        }
        let Some(func) = callee.as_function() else {
            unreachable!("PinnedDirectLeafPair requires a Function callee");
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
            active_template,
            add_flags,
            act_ptr,
            static_fast_read_locals,
        ) = {
            let bc = func.bytecode.as_deref().expect("checked template bytecode");
            let tpl = bc.frame_template().expect("checked frame template");
            let copy_count = 2.min(tpl.param_slots.len());
            if copy_count > 0 && tpl.contiguous_param_base == NO_REG {
                return Ok(Self {
                    callee,
                    call_plan,
                    pinned: None,
                });
            }
            let kind = call_plan & PLAN_UPVALUE_KIND_MASK;
            let promote_ro = kind == PLAN_READONLY_UPVALUES && tpl.ro_upvalue_promotion_enabled();
            let promote_extra_globals = matches!(kind, PLAN_NO_UPVALUES | PLAN_SLOPPY_DIRECT)
                && tpl.has_flag(TPL_PROMOTE_EXTRA_GLOBALS)
                && func.creation_context().imports().is_empty();
            if promote_ro || promote_extra_globals || !tpl.static_active_base() {
                return Ok(Self {
                    callee,
                    call_plan,
                    pinned: None,
                });
            }
            let kind_flag = if kind == PLAN_READONLY_UPVALUES {
                READONLY_UPVALUES | FAST_CAPTURED_CELLS
            } else if kind >= PLAN_DIRECT_MUTABLE_UPVALUES {
                DIRECT_MUTABLE_UPVALUES | FAST_CAPTURED_CELLS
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
            let flags = CLEAN_SIMPLE | kind_flag | if func.is_strict { STRICT } else { 0 };
            if (flags & SEGMENT_PROMOTABLE) != 0 {
                return Ok(Self {
                    callee,
                    call_plan,
                    pinned: None,
                });
            }
            let mut active = *src;
            if kind != PLAN_NO_UPVALUES && func.realm_upvalue_slots != 0 {
                active.realm_binding_slots = func.realm_upvalue_slots & tpl.received_upvalue_mask;
            }
            (
                usize::from(tpl.num_registers),
                tpl.uses_this(),
                func.lexical_this,
                copy_count,
                tpl.contiguous_param_base,
                std::ptr::from_ref(bc),
                std::ptr::from_ref(func.creation_realm()),
                tpl.written_range_count,
                tpl.written_ranges_hi,
                active,
                flags,
                std::ptr::from_ref(src).cast_mut(),
                src.fast_read_locals,
            )
        };
        let width = num_regs;
        let boundary_depth = Vm::prepare_active_storage(runtime);
        if boundary_depth == 0
            || runtime.binding_debug.forcing()
            || runtime.active_storage.poison
            || width > usize::from(u16::MAX)
            || runtime.stack_policy.interrupt_state_cell().get() != 0
            || runtime.stack_policy.js_frames() >= runtime.stack_policy.max_js_frames()
            || runtime.stack_policy.is_native_stack_exhausted()
        {
            return Ok(Self {
                callee,
                call_plan,
                pinned: None,
            });
        }
        let recv = receiver(func, Some(Value::undefined()), uses_this, runtime);
        let initial_flags = add_flags | EXEC_STATIC_ACTIVE;
        let callee_base = runtime.active_storage.push_clean_direct_leaf(
            callee.clone(),
            recv,
            None,
            width,
            2,
            NO_REG,
            initial_flags,
            NO_AUX,
            lexical_this,
        )?;
        let top = runtime.active_storage.frames.len() - 1;
        let frame_hdr = &mut runtime.active_storage.frames[top];
        frame_hdr.active_ptr = act_ptr;
        frame_hdr.bytecode = bc_ptr;
        frame_hdr.realm = realm_ptr;
        let frame_template = *frame_hdr;
        let saved_js_frames = runtime.stack_policy.js_frames_cell().get();
        runtime
            .stack_policy
            .js_frames_cell()
            .set(saved_js_frames + 1);
        let param_base = if copy_count == 0 {
            0
        } else {
            usize::from(contiguous_param_base)
        };
        Ok(Self {
            callee,
            call_plan,
            pinned: Some(PinnedState {
                boundary_depth,
                top,
                callee_base,
                num_regs,
                copy_count,
                param_base,
                initial_flags,
                frame_template,
                active_template,
                active: active_template,
                static_fast_read_locals,
                written_range_count,
                written_ranges_hi,
                saved_js_frames,
            }),
        })
    }

    #[inline(always)]
    pub(crate) fn eval_pair(
        &mut self,
        left: &Value,
        right: &Value,
        runtime: &mut RuntimeServices,
    ) -> Result<Value, RuntimeError> {
        crate::diagnostics::count!(ordinary_call_attempts);
        crate::diagnostics::count!(direct_leaf_frames);
        if let Some(pin) = self.pinned.as_mut() {
            let can_run_pinned = !runtime.active_storage.poison
                && runtime.stack_policy.interrupt_state_cell().get() == 0
                && !runtime.stack_policy.is_native_stack_exhausted()
                && runtime.active_storage.frames.len() == pin.top + 1
                && (runtime.active_storage.frames[pin.top].flags & (HAS_AUX | HAS_OWNER)) == 0
                && runtime.active_storage.owners.get().is_none();
            if !can_run_pinned {
                self.unpin(runtime);
                return eval_shared_stack_direct_leaf_pair(
                    self.callee.clone(),
                    left,
                    right,
                    runtime,
                    self.call_plan,
                );
            }
            runtime.active_storage.frames[pin.top] = pin.frame_template;
            pin.active = pin.active_template;
            if pin.copy_count > 0 {
                let start = pin.callee_base + pin.param_base;
                let regs = &mut runtime.active_storage.registers[start..start + pin.copy_count];
                store_into_undefined_slot(&mut regs[0], clone_local_value(left));
                if pin.copy_count > 1 {
                    store_into_undefined_slot(&mut regs[1], clone_local_value(right));
                }
            }
            let outcome = unchecked::enter_fast_segment(
                &mut runtime.active_storage,
                pin.top,
                pin.boundary_depth,
                &mut pin.active,
                None,
                None,
                true,
                &runtime.stack_policy,
                true,
                0,
                DispatchSegment::<false>,
            );
            let fast_ret_readable = (outcome.inst.flags & FLAG_SRC_LOCAL) == 0 || {
                let s = outcome.inst.a as usize;
                s < 128 && (pin.static_fast_read_locals & (1_u128 << s)) != 0
            };
            if outcome.still_entry
                && outcome.tag == unchecked::SegmentTag::Miss
                && outcome.inst.op == RegOp::Return
                && runtime.stack_policy.interrupt_state_cell().get() == 0
                && fast_ret_readable
            {
                let storage = &mut runtime.active_storage;
                let ret_val = std::mem::replace(
                    &mut storage.registers[pin.callee_base + outcome.inst.a as usize],
                    Value::undefined(),
                );
                let (before_frame, frame_tail) = storage.registers.split_at_mut(pin.callee_base);
                if pin.written_range_count == 0 {
                    // Nothing written in frame registers.
                } else if u32::from(pin.written_range_count) == WRITTEN_RANGE_COUNT_MANY {
                    let bc = before_frame[pin.callee_base - PREFIX]
                        .as_function()
                        .expect("T4 callee function")
                        .bytecode
                        .as_deref()
                        .expect("T4 callee bytecode");
                    clear_written(
                        &mut frame_tail[..pin.num_regs],
                        &bc.reg_code.written_ranges,
                        false,
                    );
                } else {
                    let wr = ((pin.written_ranges_hi >> 32) as u32).to_ne_bytes();
                    for slot in &mut frame_tail[usize::from(wr[0])..usize::from(wr[1])] {
                        clear_slot(slot);
                    }
                    if pin.written_range_count == 2 {
                        for slot in &mut frame_tail[usize::from(wr[2])..usize::from(wr[3])] {
                            clear_slot(slot);
                        }
                    }
                }
                #[cfg(debug_assertions)]
                debug_assert!(
                    frame_tail[..pin.num_regs].iter().all(Value::is_undefined),
                    "pinned T4 frame left non-undefined register after Return"
                );
                return Ok(ret_val);
            }
            let pin = self.pinned.take().expect("checked Some");
            return finish_t4_after_segment_exit(
                runtime,
                pin.active,
                pin.boundary_depth,
                pin.top,
                pin.initial_flags,
                pin.saved_js_frames,
                outcome,
            );
        }
        eval_shared_stack_direct_leaf_pair(
            self.callee.clone(),
            left,
            right,
            runtime,
            self.call_plan,
        )
    }

    pub(crate) fn unpin(&mut self, runtime: &mut RuntimeServices) {
        if let Some(pin) = self.pinned.take() {
            debug_assert_eq!(runtime.active_storage.frames.len(), pin.top + 1);
            let _ = runtime.active_storage.pop_clean_simple();
            runtime
                .stack_policy
                .js_frames_cell()
                .set(pin.saved_js_frames);
        }
    }
}
