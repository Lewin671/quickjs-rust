//! Unified in-dispatch [`ExecFrame`] stack handles (`ExecFrameRef`, `ActiveRef`,
//! `ActiveAccess`, `ExecCtx`) and compact T0/R0 call/return trampolines.
//!
//! This child module inherits `#[allow(unsafe_code)]` from `unchecked` and
//! exposes only safe branded APIs to `dispatch.rs`, `vm.rs`, `frame_meta.rs`,
//! `inline_data.rs`, and `inline_props.rs`. Soundness rests on seven structural
//! invariants (including Invariant B7):
//!
//! 1. **Disjoint aliasing (`ActiveAccess`)**: `ActiveAccess::Unique` is handed
//!    out only for `EXEC_ENTRY_FRAME` (`vm_active`, exclusively borrowed by
//!    `enter_fast_segment`) or dynamic non-static `CLEAN_SIMPLE` frames using
//!    `ExecCtx::scratch_active`; immutable `&DirectLeafTemplate::clean_active*`
//!    (`EXEC_STATIC_ACTIVE`) is strictly `ActiveAccess::Shared`.
//! 2. **Monotonic non-overlapping register windows & provenance**: every
//!    `ExecFrame::regs_ptr` in Phase 1 is derived from `ExecCtx::regs_base`
//!    (`storage.registers.as_mut_ptr()`), refreshed on entry and R0 return,
//!    monotonically increases by `cur.width + PREFIX` on push, and is verified
//!    `callee_regs_ptr + callee_width <= regs_end` before any write.
//! 3. **Owned callee rooting**: every pushed JS function frame stores an owned
//!    `Value::Function` in `prefix[0]` (`regs_ptr.sub(PREFIX)`), rooting
//!    `ExecFrame::bytecode`, `ExecFrame::realm`, and `DirectLeafTemplate` for
//!    the entire lifetime of the frame across arbitrary segment exits.
//! 4. **Stack-scoped `EntryColdEnv`**: `EXEC_HAS_COLD_ENV` is set ONLY on
//!    `entry_frame` during Phase 1 and unconditionally cleared on Phase-1 exit.
//! 5. **Exact `js_frames` parity**: fast push increments `js_frames` only when
//!    `js_frames < max_js_frames`, and fast return decrements it.
//! 6. **Clean register teardown**: fast return clears every written register
//!    and prefix slot back to `Value::undefined()`.
//! 7. **Invariant B7 (`FrameStorage` capacity & growth)**: neither
//!    `storage.frames` nor `storage.registers` is ever grown or reallocated
//!    inside Phase 1. Every inline push checks `next_ptr < frame_cap_end` and
//!    `cur_width + PREFIX + callee_width <= avail_slots` before writing, writes
//!    new `ExecFrame`s via `ptr::write`, and Phase-1 exit commits
//!    `(*end_frame).pc = exit_pc` and `storage.frames.set_len(new_len)` before
//!    dropping all Phase-1 handles.

use std::cell::Cell;
use std::marker::PhantomData;
use std::ptr::NonNull;

use super::{AfterPc, Brand, CodeRef, Pc, RegWindow, SegmentTag, VerifiedInsts, VerifiedTables};
use crate::bytecode::frame_bank::{
    BORROWED_ANCESTOR_DELTA_MASK, BORROWED_ANCESTOR_FLAG, BORROWED_GLOBAL_CACHE_FLAG, CLEAN_SIMPLE,
    CONSTRUCT, DIRECT_EVAL_WITH_STACK, DIRECT_MUTABLE_UPVALUES, EXEC_ENTRY_FRAME,
    EXEC_HAS_COLD_ENV, EXEC_IN_SEGMENT, EXEC_IS_ROOT, EXEC_STATIC_ACTIVE, EntryColdEnv, ExecFrame,
    FAST_CAPTURED_CELLS, FAST_RECEIVED_INDEX_BITS, FrameAux, HAS_AUX, HAS_GLOBAL_ROOT,
    HAS_INLINE_CELLS, HAS_OWNER, LAZY_ARGUMENTS, NO_AUX, OwnerChunk, PREFIX, PROMOTE_EXTRA_GLOBALS,
    PROMOTE_GLOBAL_SLOTS, PROMOTE_RO_UPVALUES, PROMOTED_GLOBALS, PROMOTED_RO_UPVALUES,
    READONLY_UPVALUES, RECEIVER, TARGET, WRITTEN_RANGE_COUNT_MANY, WRITTEN_RANGE_COUNT_SHIFT,
    clear_slot, pack_inline_cell_prefix3, store_slot, unpack_inline_cell_base,
    unpack_inline_cell_init_mask,
};
use crate::bytecode::frame_stack::is_constructor_return_object;
use crate::bytecode::ir::{Bytecode, FrameTemplate};
use crate::bytecode::reg_code::{
    FLAG_CALL_ARG0_TEMP, FLAG_CALL_ARG1_TEMP, FLAG_SRC_LOCAL, NO_REG, RegInst, RegOp,
};
use crate::bytecode::vm::frame_access::{ALL_LOCALS_FAST_READ, compute_fast_local_flags};
use crate::bytecode::vm::inline_data::FrameMeta;
use crate::bytecode::vm::promoted_globals::{
    clear_ro_upvalues_slice, try_promote_ro_upvalues_slice,
};
use crate::bytecode::vm::{ActiveFrameCache, ColdFrame, NO_BINDING_SCOPE};
use crate::bytecode::vm_bindings::clone_local_value;
use crate::bytecode::vm_call_fast::{PLAN_GLOBAL_ISOLATED, PLAN_IN_DISPATCH, PLAN_NO_THIS};
use crate::bytecode::vm_fast_native::try_fast_native_borrowed_args_values;
use crate::context::{ActivationContext, Realm};
use crate::property::atom::AtomDomain;
use crate::{Function, Value};

pub(super) const PROMOTED_CALL_GUARD: u32 = PROMOTED_GLOBALS | PROMOTED_RO_UPVALUES;

/// Single-bitmask gate for hot `EXEC_STATIC_ACTIVE` R0 return invariant.
const R0_REQUIRE_MASK: u32 = CLEAN_SIMPLE
    | CONSTRUCT
    | TARGET
    | HAS_OWNER
    | HAS_AUX
    | EXEC_HAS_COLD_ENV
    | HAS_INLINE_CELLS
    | LAZY_ARGUMENTS;

/// Single-bitmask gate for general R0 return eligibility on `cur.flags` inside
/// `try_fast_return_slow_cold` (admits `CONSTRUCT`, `TARGET`, `HAS_OWNER`,
/// `EXEC_HAS_COLD_ENV`, `HAS_INLINE_CELLS`, and `LAZY_ARGUMENTS` on `CLEAN_SIMPLE` frames).
const R0_SLOW_REQUIRE_MASK: u32 = CLEAN_SIMPLE | HAS_AUX;

/// Flags disqualifying a `HAS_AUX` `ColdFrame` caller from cross-segment R0
/// return without exiting Phase 1 (active promotion, pending global promotion,
/// or `SLOW = true` direct-eval `with` stack).
const COLD_CALLER_DISQUALIFY_MASK: u32 = DIRECT_EVAL_WITH_STACK
    | PROMOTED_GLOBALS
    | PROMOTED_RO_UPVALUES
    | PROMOTE_GLOBAL_SLOTS
    | PROMOTE_EXTRA_GLOBALS;

/// Decodes `(arg0, arg1, argc, dst, temp_flags)` from a verified `CallLocal`
/// or `CallGlobal` instruction so out-of-line call helpers stay at `<= 5` GPRs.
#[inline(always)]
pub(super) fn decode_call_local_or_global(raw: &RegInst) -> (usize, usize, usize, u16, u8) {
    let argc = (raw.flags & 0x03) as usize;
    let temp_flags = raw.flags & (FLAG_CALL_ARG0_TEMP | FLAG_CALL_ARG1_TEMP);
    let dst = if (raw.flags & 0x40) != 0 {
        NO_REG
    } else {
        raw.a
    };
    let (arg0, arg1) = if raw.op == RegOp::CallLocal {
        (usize::from(raw.c), raw.imm as usize)
    } else {
        debug_assert_eq!(raw.op, RegOp::CallGlobal);
        (usize::from(raw.b), usize::from(raw.c))
    };
    (arg0, arg1, argc, dst, temp_flags)
}

/// Clears caller temporary argument slots (`FLAG_CALL_ARG0_TEMP` / `FLAG_CALL_ARG1_TEMP`)
/// after a `CallLocal` or `CallGlobal` instruction has committed.
///
/// # Safety
/// `arg0` (when `argc >= 1` and `FLAG_CALL_ARG0_TEMP` is set) and `arg1` (when
/// `argc >= 2` and `FLAG_CALL_ARG1_TEMP` is set) must lie within the caller's live
/// register window starting at `regs_base`.
#[inline(always)]
pub(super) unsafe fn clear_temp_call_args(
    regs_base: *mut Value,
    arg0: usize,
    arg1: usize,
    argc: usize,
    temp_flags: u8,
) {
    // SAFETY: Caller verified `arg0` and `arg1` are valid in-bounds caller slots.
    unsafe {
        if argc >= 1 && (temp_flags & FLAG_CALL_ARG0_TEMP) != 0 {
            crate::bytecode::frame_bank::clear_slot_cold(&mut *regs_base.add(arg0));
        }
        if argc >= 2 && (temp_flags & FLAG_CALL_ARG1_TEMP) != 0 {
            crate::bytecode::frame_bank::clear_slot_cold(&mut *regs_base.add(arg1));
        }
    }
}

/// Out-of-line cold argument staging for `CallLocal` / `CallGlobal` when at
/// least one argument is a temporary (`temp_flags != 0`) AND `argc > copy_count`
/// (excess caller arguments that must be cleared), taking 5 GPR arguments so
/// hot callers incur zero inline `clear_slot_cold` / `Value::drop` glue.
///
/// # Safety
/// Caller verified `raw` operand bounds in `regs_base`, `param_base + copy_count`
/// bounds in `callee_regs_ptr`, and that `callee_regs_ptr[param_base..param_base + copy_count]`
/// are initialized to `Value::undefined()`.
#[cold]
#[inline(never)]
unsafe fn stage_call_local_temp_args_mismatch(
    regs_base: *mut Value,
    callee_regs_ptr: *mut Value,
    param_base: usize,
    copy_count: usize,
    raw: &RegInst,
) {
    let (arg0, arg1, argc, _dst, temp_flags) = decode_call_local_or_global(raw);
    debug_assert_ne!(temp_flags, 0);
    debug_assert!(argc > copy_count);
    // SAFETY: Caller verified all source and destination slot bounds and
    // initialized `Undefined` destination parameter slots.
    unsafe {
        if argc >= 1 {
            if copy_count >= 1 {
                let v0 = if (temp_flags & FLAG_CALL_ARG0_TEMP) != 0 {
                    std::ptr::replace(regs_base.add(arg0), Value::undefined())
                } else {
                    clone_local_value(&*regs_base.add(arg0))
                };
                crate::bytecode::frame_bank::store_into_undefined_slot(
                    &mut *callee_regs_ptr.add(param_base),
                    v0,
                );
            } else if (temp_flags & FLAG_CALL_ARG0_TEMP) != 0 {
                crate::bytecode::frame_bank::clear_slot_cold(&mut *regs_base.add(arg0));
            }
            if argc >= 2 {
                if copy_count >= 2 {
                    let v1 = if (temp_flags & FLAG_CALL_ARG1_TEMP) != 0 {
                        std::ptr::replace(regs_base.add(arg1), Value::undefined())
                    } else {
                        clone_local_value(&*regs_base.add(arg1))
                    };
                    crate::bytecode::frame_bank::store_into_undefined_slot(
                        &mut *callee_regs_ptr.add(param_base + 1),
                        v1,
                    );
                } else if (temp_flags & FLAG_CALL_ARG1_TEMP) != 0 {
                    crate::bytecode::frame_bank::clear_slot_cold(&mut *regs_base.add(arg1));
                }
            }
        }
    }
}

/// Stages `0..=2` arguments for a committed `CallLocal` / `CallGlobal` push:
/// - `temp_flags == 0`: straight-line clone copy with zero temp checks.
/// - `temp_flags != 0 && argc == copy_count`: inline move/clone with zero
///   `clear_slot_cold` / drop glue and zero out-of-line call.
/// - `temp_flags != 0 && argc > copy_count`: delegates excess-arg clearing to
///   `#[cold] #[inline(never)] stage_call_local_temp_args_mismatch`.
///
/// # Safety
/// Caller verified `arg0`/`arg1` bounds in `regs_base`, `param_base + copy_count`
/// bounds in `callee_regs_ptr`, and that `callee_regs_ptr[param_base..param_base + copy_count]`
/// are initialized to `Value::undefined()`.
#[inline(always)]
pub(super) unsafe fn stage_call_local_args(
    regs_base: *mut Value,
    callee_regs_ptr: *mut Value,
    param_base: usize,
    arg0: usize,
    arg1: usize,
    copy_count: usize,
    raw: &RegInst,
) {
    let temp_flags = raw.flags & (FLAG_CALL_ARG0_TEMP | FLAG_CALL_ARG1_TEMP);
    // SAFETY: Caller verified all source and destination slot bounds and
    // initialized `Undefined` destination parameter slots.
    unsafe {
        if temp_flags == 0 {
            if copy_count >= 1 {
                crate::bytecode::frame_bank::store_into_undefined_slot(
                    &mut *callee_regs_ptr.add(param_base),
                    clone_local_value(&*regs_base.add(arg0)),
                );
                if copy_count >= 2 {
                    crate::bytecode::frame_bank::store_into_undefined_slot(
                        &mut *callee_regs_ptr.add(param_base + 1),
                        clone_local_value(&*regs_base.add(arg1)),
                    );
                }
            }
        } else if ((raw.flags & 0x03) as usize) == copy_count {
            if copy_count >= 1 {
                let v0 = if (temp_flags & FLAG_CALL_ARG0_TEMP) != 0 {
                    std::ptr::replace(regs_base.add(arg0), Value::undefined())
                } else {
                    clone_local_value(&*regs_base.add(arg0))
                };
                crate::bytecode::frame_bank::store_into_undefined_slot(
                    &mut *callee_regs_ptr.add(param_base),
                    v0,
                );
                if copy_count >= 2 {
                    let v1 = if (temp_flags & FLAG_CALL_ARG1_TEMP) != 0 {
                        std::ptr::replace(regs_base.add(arg1), Value::undefined())
                    } else {
                        clone_local_value(&*regs_base.add(arg1))
                    };
                    crate::bytecode::frame_bank::store_into_undefined_slot(
                        &mut *callee_regs_ptr.add(param_base + 1),
                        v1,
                    );
                }
            }
        } else {
            stage_call_local_temp_args_mismatch(
                regs_base,
                callee_regs_ptr,
                param_base,
                copy_count,
                raw,
            );
        }
    }
}

/// Outcome returned by `enter_fast_segment` / `resume_fast_generator_segment`
/// after committing `(*end_frame).pc`, `storage.frames.set_len(new_len)`, and
/// demoting any Phase-1 `PROMOTED_RO_UPVALUES` frames.
#[derive(Clone, Copy)]
pub(in crate::bytecode) struct SegmentOutcome {
    pub(in crate::bytecode) pc: usize,
    pub(in crate::bytecode) tag: SegmentTag,
    pub(in crate::bytecode) inst: RegInst,
    pub(in crate::bytecode) end_idx: usize,
    pub(in crate::bytecode) still_entry: bool,
    pub(in crate::bytecode) entry_survived: bool,
    pub(in crate::bytecode) active_synced: bool,
}

#[inline(always)]
pub(super) fn plain_call_admits_in_dispatch(
    func: &Function,
    call_plan: u16,
    caller_flags: u32,
) -> bool {
    (call_plan & PLAN_IN_DISPATCH) != 0
        && ((caller_flags & PROMOTED_CALL_GUARD) == 0 || (call_plan & PLAN_GLOBAL_ISOLATED) != 0)
        && ((call_plan & PLAN_NO_THIS) != 0 || (func.is_strict && !func.lexical_this))
}

#[inline(always)]
pub(super) fn bit_in_u128(mask: u128, slot: usize) -> bool {
    if slot < 64 {
        ((mask as u64) & (1_u64 << slot)) != 0
    } else if slot < 128 {
        (((mask >> 64) as u64) & (1_u64 << (slot - 64))) != 0
    } else {
        false
    }
}

#[inline(always)]
pub(super) fn fast_read_slot_128(active: &ActiveFrameCache, slot: usize) -> bool {
    bit_in_u128(active.fast_read_locals, slot)
}

#[inline(always)]
pub(super) fn is_fast_object_receiver(value: &Value) -> bool {
    if let Some(object) = value.as_object() {
        !crate::symbol::is_symbol_primitive(object)
    } else {
        value.as_array().is_some() || value.as_function().is_some()
    }
}

/// Computes the instruction index of `pc_ptr` relative to `(*bytecode).reg_code.insts`.
///
/// # Safety
/// `bytecode` must be valid and `pc_ptr` must lie within `(*bytecode).reg_code.insts`.
#[inline(always)]
pub(super) unsafe fn pc_ptr_to_index(bytecode: *const Bytecode, pc_ptr: *const RegInst) -> u32 {
    // SAFETY: Caller verified `bytecode` and `pc_ptr` provenance.
    unsafe {
        let base = (&*bytecode).reg_code.insts.as_ptr();
        let off = pc_ptr.offset_from(base);
        debug_assert!(off >= 0 && (off as usize) <= (&*bytecode).reg_code.insts.len());
        off as u32
    }
}

// ── Safe branded read-only accessors for `FrameMeta` (confined inside `unchecked`) ──

/// 8-byte `Copy` pointer handle to an active [`ExecFrame`] retaining full
/// `storage.frames` Vec allocation provenance so borrowed-callee `READONLY_UPVALUES`
/// / `DIRECT_MUTABLE_UPVALUES` frames can read their caller's register slot
/// soundly under Miri Stacked Borrows.
#[derive(Clone, Copy)]
pub(in crate::bytecode::vm) struct ExecFramePtr<'r> {
    ptr: NonNull<ExecFrame>,
    _marker: PhantomData<&'r ExecFrame>,
}

impl<'r> ExecFramePtr<'r> {
    /// # Safety
    /// `ptr` must be non-null and point to a live `ExecFrame` inside `storage.frames`
    /// with full `storage.frames` Vec provenance for `'r`.
    #[inline(always)]
    pub(super) unsafe fn from_ptr(ptr: *const ExecFrame) -> Self {
        debug_assert!(!ptr.is_null());
        Self {
            // SAFETY: Caller guarantees non-null valid `ExecFrame` pointer.
            ptr: unsafe { NonNull::new_unchecked(ptr.cast_mut()) },
            _marker: PhantomData,
        }
    }

    #[inline(always)]
    pub(in crate::bytecode::vm) fn as_ref(self) -> &'r ExecFrame {
        // SAFETY: `self.ptr` points to a live initialized `ExecFrame` for `'r`.
        unsafe { self.ptr.as_ref() }
    }
}

#[inline(always)]
pub(in crate::bytecode::vm) fn exec_frame_prefix(frame: &ExecFrame) -> &[Value] {
    debug_assert!(!frame.regs_ptr.is_null());
    // SAFETY: Every active Phase-1 `ExecFrame` has `PREFIX` slots immediately
    // before `frame.regs_ptr` within `storage.registers` (Invariant 2).
    unsafe { std::slice::from_raw_parts(frame.regs_ptr.sub(PREFIX), PREFIX) }
}

/// Resolves the active frame's callee [`Function`], supporting both owned
/// `prefix[0]` frames and same-segment borrowed-callee `EXEC_STATIC_ACTIVE` frames.
///
/// # Safety
/// `frame_ptr` must be a live `ExecFrame` with full `storage.frames` provenance.
#[inline(always)]
pub(super) unsafe fn exec_frame_callee_fn_raw<'r>(
    frame_ptr: *const ExecFrame,
) -> Option<&'r Function> {
    // SAFETY: Caller guarantees `frame_ptr` is live with full `storage.frames` provenance.
    unsafe {
        let f = &*frame_ptr;
        debug_assert!(!f.regs_ptr.is_null());
        if let Some(func) = (*f.regs_ptr.sub(PREFIX)).as_function() {
            return Some(func);
        }
        if (f.flags & (EXEC_STATIC_ACTIVE | EXEC_HAS_COLD_ENV)) == EXEC_STATIC_ACTIVE {
            debug_assert_eq!(f.flags & HAS_INLINE_CELLS, 0);
            let slot = f.aux_or_written();
            if slot < BORROWED_GLOBAL_CACHE_FLAG {
                let caller = &*frame_ptr.sub(1);
                debug_assert!(!caller.regs_ptr.is_null());
                return (*caller.regs_ptr.add(slot as usize)).as_function();
            }
            if (slot & BORROWED_ANCESTOR_FLAG) != 0 && slot != NO_AUX {
                let delta = (slot & BORROWED_ANCESTOR_DELTA_MASK) as usize;
                debug_assert!(delta > 0);
                let ancestor = &*frame_ptr.sub(delta);
                debug_assert!(!ancestor.regs_ptr.is_null());
                return (*ancestor.regs_ptr.sub(PREFIX)).as_function();
            }
            debug_assert!(
                slot == NO_AUX
                    || (f.flags
                        & (READONLY_UPVALUES | DIRECT_MUTABLE_UPVALUES | FAST_CAPTURED_CELLS))
                        == 0,
                "borrowed global/upvalue callee frames must not capture upvalues"
            );
        }
        None
    }
}

#[inline(always)]
pub(in crate::bytecode::vm) fn exec_frame_callee_fn<'r>(
    frame: ExecFramePtr<'r>,
) -> Option<&'r Function> {
    // SAFETY: `frame.ptr` retains full `storage.frames` provenance for `'r`.
    unsafe { exec_frame_callee_fn_raw(frame.ptr.as_ptr()) }
}

/// Resolves an own Scope-0 captured `BindingCell` stored inline in
/// `FrameStorage::cells` for a `HAS_INLINE_CELLS` Phase-1 frame.
#[inline(always)]
pub(in crate::bytecode::vm) fn exec_frame_inline_cell<'r>(
    frame: ExecFramePtr<'r>,
    slot: usize,
) -> Option<&'r crate::binding::BindingCell> {
    let f = frame.as_ref();
    if (f.flags & HAS_INLINE_CELLS) == 0 || slot >= 64 {
        return None;
    }
    // SAFETY: `HAS_INLINE_CELLS` guarantees `f.bytecode` has a `FrameTemplate`
    // and either `(*f.tail).cells_ptr` (when `EXEC_HAS_COLD_ENV`) or `f.tail`
    // points to the live inline cell slice inside `storage.cells` for `'r`.
    unsafe {
        let tpl = (&*f.bytecode).frame_template()?;
        let cidx = tpl.fast_cell_index[slot];
        if cidx == u8::MAX {
            return None;
        }
        let cells_ptr = if (f.flags & EXEC_HAS_COLD_ENV) != 0 {
            (*f.tail).cells_ptr
        } else {
            f.tail.cast::<Option<crate::binding::BindingCell>>()
        };
        if cells_ptr.is_null() {
            return None;
        }
        (*cells_ptr.add(usize::from(cidx))).as_ref()
    }
}

#[inline(always)]
pub(in crate::bytecode::vm) fn exec_frame_bytecode(frame: &ExecFrame) -> &Bytecode {
    debug_assert!(!frame.bytecode.is_null());
    // SAFETY: `frame.bytecode` is rooted by `prefix[0]`, `aux.program`, or
    // `Vm::root_bytecode` for the entire lifetime of this frame (Invariant 3).
    unsafe { &*frame.bytecode }
}

#[inline(always)]
pub(in crate::bytecode::vm) fn exec_frame_realm(frame: &ExecFrame) -> &Realm {
    debug_assert!(!frame.realm.is_null());
    // SAFETY: `frame.realm` is always directly populated and rooted by
    // `prefix[0]`, `owners`, or `Vm::root_env` for the lifetime of this frame (Invariant 3).
    unsafe { &*frame.realm }
}

#[inline(always)]
pub(in crate::bytecode::vm) fn exec_frame_copy_static_active(
    frame: &ExecFrame,
) -> ActiveFrameCache {
    debug_assert_ne!(frame.flags & EXEC_STATIC_ACTIVE, 0);
    debug_assert!(!frame.active_ptr.is_null());
    // SAFETY: `EXEC_STATIC_ACTIVE` guarantees `frame.active_ptr` points to an
    // immutable `&DirectLeafTemplate::clean_active*` rooted by `prefix[0]` (Invariant 3).
    unsafe { *frame.active_ptr }
}

#[inline(always)]
pub(in crate::bytecode::vm) fn exec_frame_cold(frame: &ExecFrame) -> Option<&ColdFrame> {
    if (frame.flags & EXEC_HAS_COLD_ENV) == 0 {
        return None;
    }
    // SAFETY: `EXEC_HAS_COLD_ENV` guarantees `frame.tail` points to the live
    // stack-scoped `EntryColdEnv` for the duration of Phase 1 (Invariant 4).
    unsafe {
        let ptr = (*frame.tail).cold;
        if ptr.is_null() { None } else { Some(&*ptr) }
    }
}

#[inline(always)]
pub(in crate::bytecode::vm) fn exec_frame_promoted_globals(
    frame: &ExecFrame,
) -> Option<&crate::bytecode::vm::promoted_globals::PromotedGlobalsCache> {
    if (frame.flags & EXEC_HAS_COLD_ENV) == 0 {
        return None;
    }
    // SAFETY: `EXEC_HAS_COLD_ENV` guarantees `frame.tail` points to the live
    // stack-scoped `EntryColdEnv` and `promoted` points into the frame's
    // immutable Phase-1 `ColdFrame::promoted_globals` (Invariant 4).
    unsafe {
        let ptr = (*frame.tail).promoted;
        if ptr.is_null() { None } else { Some(&*ptr) }
    }
}

#[inline(always)]
pub(in crate::bytecode::vm) fn exec_frame_owner(frame: &ExecFrame) -> Option<&ActivationContext> {
    if (frame.flags & EXEC_HAS_COLD_ENV) == 0 {
        return None;
    }
    // SAFETY: `EXEC_HAS_COLD_ENV` guarantees `frame.tail` is live (Invariant 4).
    unsafe {
        let ptr = (*frame.tail).owner;
        if ptr.is_null() { None } else { Some(&*ptr) }
    }
}

#[inline(always)]
pub(in crate::bytecode::vm) fn exec_frame_root_env(
    frame: &ExecFrame,
) -> Option<&ActivationContext> {
    if (frame.flags & EXEC_HAS_COLD_ENV) == 0 {
        return None;
    }
    // SAFETY: `EXEC_HAS_COLD_ENV` guarantees `frame.tail` is live (Invariant 4).
    unsafe {
        let ptr = (*frame.tail).root_env;
        if ptr.is_null() { None } else { Some(&*ptr) }
    }
}

#[inline(always)]
pub(in crate::bytecode::vm) fn exec_frame_is_root(frame: &ExecFrame) -> bool {
    (frame.flags & EXEC_IS_ROOT) != 0
}

/// Cold teardown for returning `ExecFrame`s with `>2` written register ranges.
///
/// # Safety
/// `cur` must be a live `CLEAN_SIMPLE` `ExecFrame` (`EXEC_HAS_COLD_ENV == 0`)
/// and `regs_base` must point to `cur.width` live register slots.
#[cold]
#[inline(never)]
unsafe fn clear_written_ranges_cold(cur: &ExecFrame, regs_base: *mut Value) {
    debug_assert_eq!(cur.flags & EXEC_HAS_COLD_ENV, 0);
    // SAFETY: Caller proved `cur` has `written_ranges` payload and `regs_base` is valid.
    unsafe {
        let width = usize::from(cur.width);
        let regs = std::slice::from_raw_parts_mut(regs_base, width);
        for range in (&*cur.bytecode).reg_code.written_ranges.iter() {
            let start = usize::from(range.start);
            let end = usize::from(range.end).min(width);
            if let Some(slice) = regs.get_mut(start..end) {
                for slot in slice {
                    clear_slot(slot);
                }
            }
        }
    }
}

/// Callback-free local read for non-`fast_read_locals` `CallLocal`/`CallGlobal`
/// operands (global-root script `local_global_caches`, `FAST_CAPTURED_CELLS`
/// received upvalues, and warm captured cells).
///
/// # Safety
/// `slot < usize::from(cur.width)` and `cur` is a live Phase-1 `ExecFrame`.
#[inline]
pub(super) unsafe fn load_local_value_for_call(
    frame_ptr: *const ExecFrame,
    active: &ActiveFrameCache,
    slot: usize,
    dst: &mut Value,
) -> bool {
    // SAFETY: Caller verified `frame_ptr` is a live Phase-1 `ExecFrame` and `slot < width`.
    let cur = unsafe { &*frame_ptr };
    if (active.fast_local_flags & ALL_LOCALS_FAST_READ) != 0 || fast_read_slot_128(active, slot) {
        // SAFETY: `slot < cur.width` was verified by the caller (Invariant 2).
        let val = clone_local_value(unsafe { &*cur.regs_ptr.add(slot) });
        store_slot(dst, val);
        return true;
    }
    let flags = cur.flags;
    if (flags & HAS_GLOBAL_ROOT) != 0 {
        // SAFETY: `frame_ptr` retains full `storage.frames` provenance.
        let meta = FrameMeta::from_exec_frame_ptr(unsafe { ExecFramePtr::from_ptr(frame_ptr) });
        if slot < 128
            && (flags & DIRECT_EVAL_WITH_STACK) == 0
            && (active.realm_binding_slots & (1_u128 << slot)) != 0
            && !active.has_binding_scope()
            && !meta.bytecode().contains_direct_eval()
            && meta.scope_cursor_is_none()
            && exec_frame_realm(cur).binding_cells().generation() == active.realm_binding_generation
            && let Some(cell) = meta.local_upvalue_cell(slot)
            && cell.copy_value_into(dst)
        {
            return true;
        }
        if meta.fast_global_guards(active)
            && let Some(Some(cache)) = meta.bytecode().reg_code.local_global_caches.get(slot)
        {
            return cache.try_load_into(exec_frame_realm(cur), dst);
        }
        return false;
    }
    if (flags & FAST_CAPTURED_CELLS) != 0 && slot < FAST_RECEIVED_INDEX_BITS {
        let idx = exec_frame_bytecode(cur).fast_received_index[slot];
        if idx != u8::MAX
            // SAFETY: `frame_ptr` points to a live `ExecFrame` with full `storage.frames` provenance.
            && let Some(owner) = unsafe { exec_frame_callee_fn_raw(frame_ptr) }
            && let Some(cell) = owner.upvalues.get(usize::from(idx))
        {
            return cell.copy_value_into(dst);
        }
    }
    if slot < 128 && (flags & DIRECT_EVAL_WITH_STACK) == 0 {
        // SAFETY: `frame_ptr` retains full `storage.frames` provenance.
        let meta = FrameMeta::from_exec_frame_ptr(unsafe { ExecFramePtr::from_ptr(frame_ptr) });
        let bit = 1_u128 << slot;
        if !active.has_binding_scope()
            && !meta.bytecode().contains_direct_eval()
            && meta.scope_cursor_is_none()
            && ((flags & (READONLY_UPVALUES | DIRECT_MUTABLE_UPVALUES)) != 0
                || (active.initialized_mutable_slots & bit) != 0
                || ((active.realm_binding_slots & bit) != 0
                    && exec_frame_realm(cur).binding_cells().generation()
                        == active.realm_binding_generation))
            && let Some(cell) = meta.local_upvalue_cell(slot)
        {
            return cell.copy_value_into(dst);
        }
        if (meta.indexed_cell_slots() & bit) != 0
            && let Some(cell) = meta.local_upvalue_cell(slot)
        {
            return cell.copy_value_into(dst);
        }
    }
    false
}

/// Read or exclusive access to the active frame's [`ActiveFrameCache`].
///
/// `EXEC_ENTRY_FRAME` owns `Vm::active` (`Unique`), dynamic `CLEAN_SIMPLE`
/// frames own `ExecCtx::scratch_active` (`Unique`), and `EXEC_STATIC_ACTIVE`
/// frames borrow immutable `&DirectLeafTemplate::clean_active*` (`Shared`),
/// structurally preventing `&mut` aliasing UB on templates (Invariant 1).
pub(in crate::bytecode::vm) enum ActiveAccess<'a> {
    Unique(&'a mut ActiveFrameCache),
    Shared(&'a ActiveFrameCache),
}

impl<'a> ActiveAccess<'a> {
    #[inline(always)]
    pub(in crate::bytecode::vm) fn get(&self) -> &ActiveFrameCache {
        match self {
            Self::Unique(active) => active,
            Self::Shared(active) => active,
        }
    }

    #[inline(always)]
    pub(in crate::bytecode::vm) fn get_mut(&mut self) -> Option<&mut ActiveFrameCache> {
        match self {
            Self::Unique(active) => Some(active),
            Self::Shared(_) => None,
        }
    }
}

/// Safe branded read-only handle to the active [`ActiveFrameCache`].
#[derive(Clone, Copy)]
pub(in crate::bytecode::vm) struct ActiveRef<'s, 'c> {
    pub(super) ptr: NonNull<ActiveFrameCache>,
    pub(super) _marker: PhantomData<(Brand<'s>, &'c ActiveFrameCache)>,
}

impl<'s, 'c> ActiveRef<'s, 'c> {
    #[inline(always)]
    pub(in crate::bytecode::vm) fn get(&self) -> &'c ActiveFrameCache {
        // SAFETY: `self.ptr` points to `vm_active`, `scratch_active`, or an
        // immutable `&DirectLeafTemplate::clean_active*`, live for `'c` (Invariant 1).
        unsafe { self.ptr.as_ref() }
    }
}

/// Safe branded handle to the active [`ExecFrame`] slot in `FrameStorage::frames`.
/// `NonNull` niche lets `Option<ExecFrameRef>` return in a single register.
#[derive(Clone, Copy)]
pub(in crate::bytecode::vm) struct ExecFrameRef<'s, 'c> {
    pub(super) ptr: NonNull<ExecFrame>,
    _marker: PhantomData<(Brand<'s>, &'c ExecFrame)>,
}

pub(in crate::bytecode::vm) type FrameRef<'s, 'c> = ExecFrameRef<'s, 'c>;

impl<'s, 'c> ExecFrameRef<'s, 'c> {
    #[inline(always)]
    pub(super) fn from_ptr(ptr: *mut ExecFrame) -> Self {
        debug_assert!(!ptr.is_null());
        Self {
            // SAFETY: Every `ExecFrame` pointer inside `storage.frames` is non-null.
            ptr: unsafe { NonNull::new_unchecked(ptr) },
            _marker: PhantomData,
        }
    }

    #[inline(always)]
    pub(super) fn get(&self) -> &'c ExecFrame {
        // SAFETY: `self.ptr` points to the live initialized `ExecFrame` slot in
        // `storage.frames`, which is never reallocated during `'s` (Invariant B7).
        unsafe { self.ptr.as_ref() }
    }

    #[inline(always)]
    fn verified_insts(&self) -> &'c VerifiedInsts {
        // SAFETY: `bytecode` is live for `'c` (Invariant 3).
        unsafe { &(&*self.get().bytecode).reg_code.insts }
    }

    #[inline(always)]
    pub(in crate::bytecode::vm) fn code_ref(&self) -> CodeRef<'s, 'c> {
        let verified = self.verified_insts();
        CodeRef {
            base: verified.as_ptr(),
            #[cfg(debug_assertions)]
            len: verified.insts.len(),
            _marker: PhantomData,
        }
    }

    #[inline(always)]
    pub(in crate::bytecode::vm) fn tables(&self) -> VerifiedTables<'s, 'c> {
        VerifiedTables {
            verified: self.verified_insts(),
            regs_len: usize::from(self.get().width),
            _marker: PhantomData,
        }
    }

    #[inline(always)]
    pub(in crate::bytecode::vm) fn meta(&self) -> FrameMeta<'c> {
        // SAFETY: `self.ptr` retains full `storage.frames` provenance for `'c`.
        FrameMeta::from_exec_frame_ptr(unsafe { ExecFramePtr::from_ptr(self.ptr.as_ptr()) })
    }

    #[inline(always)]
    pub(in crate::bytecode::vm) fn header_flags(&self) -> u32 {
        self.get().flags
    }

    #[inline(always)]
    pub(in crate::bytecode::vm) fn promoted_globals(
        &self,
    ) -> Option<&'c crate::bytecode::vm::promoted_globals::PromotedGlobalsCache> {
        exec_frame_promoted_globals(self.get())
    }

    #[inline(always)]
    pub(in crate::bytecode::vm) fn owner(&self) -> Option<&'c ActivationContext> {
        exec_frame_owner(self.get())
    }

    #[inline(always)]
    pub(in crate::bytecode::vm) fn bytecode(&self) -> &'c Bytecode {
        exec_frame_bytecode(self.get())
    }

    #[inline(always)]
    pub(in crate::bytecode::vm) fn realm(&self) -> &'c Realm {
        exec_frame_realm(self.get())
    }

    #[inline(always)]
    pub(in crate::bytecode::vm) fn domain(&self) -> &'c AtomDomain {
        self.realm().atoms()
    }

    #[inline(always)]
    pub(in crate::bytecode::vm) fn prefix(&self) -> &'c [Value] {
        exec_frame_prefix(self.get())
    }

    #[inline(always)]
    pub(in crate::bytecode::vm) fn root_env(&self) -> Option<&'c ActivationContext> {
        exec_frame_root_env(self.get())
    }

    #[inline(always)]
    pub(in crate::bytecode::vm) fn is_root(&self) -> bool {
        exec_frame_is_root(self.get())
    }

    #[inline(always)]
    pub(in crate::bytecode::vm) fn active_ref(&self) -> ActiveRef<'s, 'c> {
        let ptr = self.get().active_ptr;
        debug_assert!(!ptr.is_null());
        ActiveRef {
            // SAFETY: Every active `ExecFrame::active_ptr` is non-null (Invariant 1).
            ptr: unsafe { NonNull::new_unchecked(ptr) },
            _marker: PhantomData,
        }
    }

    #[inline(always)]
    pub(in crate::bytecode::vm) fn active_access(&self) -> ActiveAccess<'_> {
        let f = self.get();
        if (f.flags & (EXEC_STATIC_ACTIVE | EXEC_ENTRY_FRAME)) == EXEC_STATIC_ACTIVE {
            // SAFETY: `EXEC_STATIC_ACTIVE` without `EXEC_ENTRY_FRAME` points to
            // immutable `&DirectLeafTemplate::clean_active*` (Invariant 1).
            ActiveAccess::Shared(unsafe { &*f.active_ptr })
        } else {
            // SAFETY: `EXEC_ENTRY_FRAME` owns `vm_active` and dynamic `CLEAN_SIMPLE`
            // frames own `scratch_active` exclusively while active (Invariant 1).
            ActiveAccess::Unique(unsafe { &mut *f.active_ptr })
        }
    }

    #[inline(always)]
    pub(in crate::bytecode::vm) fn resume_pc(&self) -> Pc<'s> {
        let ptr = self.get().resume_pc;
        debug_assert!(!ptr.is_null());
        Pc(ptr, Brand::new())
    }

    #[inline(always)]
    pub(in crate::bytecode::vm) fn apply_regs<'r>(&self, regs: &mut RegWindow<'s, 'r>) {
        let f = self.get();
        debug_assert!(!f.regs_ptr.is_null());
        // SAFETY: Every active `ExecFrame::regs_ptr` lies within `storage.registers` (Invariant 2).
        regs.base = unsafe { NonNull::new_unchecked(f.regs_ptr) };
        #[cfg(debug_assertions)]
        {
            regs.len = usize::from(f.width);
        }
    }
}

/// Segment-scoped execution context passed into `run_frame_dispatch`.
///
/// Every field is `Freeze` (`&Cell<T>` references, never inline `Cell<T>`) and
/// `&ExecCtx` is never escaped to raw pointers, preserving LLVM `readonly` and
/// argument promotion across `try_fast_return` and `try_fast_call_*`.
#[derive(Clone, Copy)]
pub(in crate::bytecode::vm) struct ExecCtx<'c> {
    pub(super) frame_base: *mut ExecFrame,
    /// Upper pointer bound folding `allow_fast_calls`, `storage.frames.capacity()`,
    /// and `stack_policy.max_js_frames()` into a single `next_ptr >= self.frame_limit`
    /// comparison on every in-dispatch push (`frame_base` when `!allow_fast_calls`).
    pub(super) frame_limit: *mut ExecFrame,
    pub(super) min_return_ptr: *mut ExecFrame,
    pub(super) regs_base: *mut Value,
    pub(super) regs_end: *mut Value,
    pub(super) cells_base: *mut Option<crate::binding::BindingCell>,
    pub(super) cells_end: *mut Option<crate::binding::BindingCell>,
    pub(super) cells_next: *const Cell<*mut Option<crate::binding::BindingCell>>,
    pub(super) aux_base: *mut Option<FrameAux>,
    #[cfg(debug_assertions)]
    pub(super) aux_len: usize,
    pub(super) scratch_active: *mut ActiveFrameCache,
    pub(super) interrupt_state: &'c Cell<u8>,
    pub(super) promoted_ro_count: *const Cell<u32>,
    // Cold cross-segment R0 metadata (never touched on the hot static R0/T0 path).
    pub(super) owners_root: *mut OwnerChunk,
    pub(super) root_env_ptr: *const ActivationContext,
    pub(super) boundary_ptr: *mut ExecFrame,
    pub(super) cold_env_slot: *mut EntryColdEnv,
    pub(super) active_cold_frame: *const Cell<*mut ExecFrame>,
    pub(super) active_cold_saved_tail: *const Cell<*const EntryColdEnv>,
}

impl<'c> ExecCtx<'c> {
    #[inline(always)]
    pub(in crate::bytecode::vm) fn interrupt_state(&self) -> &'c Cell<u8> {
        self.interrupt_state
    }

    #[inline(always)]
    pub(in crate::bytecode::vm) fn frame_index<'s>(&self, frame: ExecFrameRef<'s, 'c>) -> usize {
        // SAFETY: `frame.ptr` lies within `[frame_base, frames_cap)` in the
        // non-reallocated `storage.frames` buffer (Invariant B7).
        let idx = unsafe { frame.ptr.as_ptr().offset_from(self.frame_base) };
        debug_assert!(idx >= 0);
        idx as usize
    }

    /// Cold helper installing a dynamic (`!static_active_base`) or RO-upvalue-promoted
    /// callee's `ActiveFrameCache` and flags, keeping the hot static-active call path
    /// completely free of 128-byte copies and stack spills.
    ///
    /// # Safety
    /// `callee_regs_ptr..callee_regs_ptr + tpl.num_registers` must be valid live
    /// `Value::undefined()` register slots inside `storage.registers`.
    #[cold]
    #[inline(never)]
    pub(super) unsafe fn install_dynamic_or_promoted_callee_active(
        &self,
        callee_regs_ptr: *mut Value,
        func: &Function,
        tpl: &FrameTemplate,
        callee_flags: u32,
    ) -> (u32, *mut ActiveFrameCache) {
        // SAFETY: Caller verified `callee_regs_ptr` bounds and live `func`/`tpl`.
        unsafe {
            if (callee_flags & READONLY_UPVALUES) != 0 && tpl.ro_upvalue_promotion_enabled() {
                if tpl.static_active_base() {
                    // Attempt zero-copy static promotion: promote every received
                    // upvalue `< 64` into `callee_regs_ptr` and point straight at
                    // `&tpl.clean_active_promoted_ro`.
                    let mut all_ok = !tpl.received_upvalues.is_empty();
                    let regs_slice = std::slice::from_raw_parts_mut(
                        callee_regs_ptr,
                        usize::from(tpl.num_registers),
                    );
                    for &(slot, upvalue_idx) in tpl.received_upvalues.iter() {
                        let s = usize::from(slot);
                        if s >= 64
                            || s >= regs_slice.len()
                            || !func
                                .upvalues
                                .get(usize::from(upvalue_idx))
                                .is_some_and(|cell| cell.copy_value_into(&mut regs_slice[s]))
                        {
                            all_ok = false;
                            break;
                        }
                    }
                    if all_ok {
                        let c = &*self.promoted_ro_count;
                        c.set(c.get() + 1);
                        return (
                            callee_flags
                                | PROMOTE_RO_UPVALUES
                                | PROMOTED_RO_UPVALUES
                                | EXEC_STATIC_ACTIVE,
                            std::ptr::from_ref(&tpl.clean_active_promoted_ro).cast_mut(),
                        );
                    }
                    clear_ro_upvalues_slice(regs_slice, tpl);
                    return (
                        callee_flags | EXEC_STATIC_ACTIVE,
                        std::ptr::from_ref(&tpl.clean_active).cast_mut(),
                    );
                }
                // Dynamic low locals + RO promotion -> `scratch_active`.
                let slot = self.scratch_active;
                slot.write(tpl.clean_active);
                let regs_slice =
                    std::slice::from_raw_parts_mut(callee_regs_ptr, usize::from(tpl.num_registers));
                let mut flags = callee_flags;
                if try_promote_ro_upvalues_slice(regs_slice, &mut *slot, func, tpl) != 0 {
                    flags |= PROMOTE_RO_UPVALUES | PROMOTED_RO_UPVALUES;
                    let c = &*self.promoted_ro_count;
                    c.set(c.get() + 1);
                }
                return (flags, slot);
            }

            if tpl.static_active_base() {
                let active_ref = if (callee_flags & DIRECT_MUTABLE_UPVALUES) != 0
                    && func.has_initialized_mutable_upvalues()
                {
                    &tpl.clean_active_init_mutable
                } else {
                    &tpl.clean_active
                };
                return (
                    callee_flags | EXEC_STATIC_ACTIVE,
                    std::ptr::from_ref(active_ref).cast_mut(),
                );
            }

            // Dynamic low locals: populate `scratch_active`.
            let slot = self.scratch_active;
            if (callee_flags & DIRECT_MUTABLE_UPVALUES) != 0
                && func.has_initialized_mutable_upvalues()
            {
                slot.write(tpl.clean_active_init_mutable);
            } else {
                slot.write(tpl.clean_active);
            }
            (callee_flags, slot)
        }
    }

    /// Computes callee `flags` and `active_ptr` for an admitted
    /// `FAST_CALL_IN_DISPATCH` callee using the precomputed `fast_exec_flags`
    /// and `fast_active_ptr` cached once on [`Function`] by `resolve_fast_call_kind`.
    ///
    /// # Safety
    /// `callee_regs_ptr..callee_regs_ptr + tpl.num_registers` must lie inside
    /// `storage.registers`.
    #[inline(always)]
    pub(super) unsafe fn install_callee_active_and_flags(
        &self,
        callee_regs_ptr: *mut Value,
        func: &Function,
        tpl: &FrameTemplate,
        _call_plan: u16,
    ) -> (u32, *mut ActiveFrameCache) {
        let callee_flags = func.fast_exec_flags.get();
        let callee_active_ptr = func.fast_active_ptr.get();
        debug_assert_ne!(callee_flags, 0);
        if !callee_active_ptr.is_null() {
            (callee_flags, callee_active_ptr)
        } else {
            // SAFETY: Caller verified `callee_regs_ptr` bounds.
            unsafe {
                self.install_dynamic_or_promoted_callee_active(
                    callee_regs_ptr,
                    func,
                    tpl,
                    callee_flags,
                )
            }
        }
    }

    /// Evaluates a pure native builtin in place without exiting Phase 1,
    /// clearing any committed temporary argument slots before storing `dst` and
    /// resuming the caller at `after_pc`.
    ///
    /// # Safety
    /// `frame_ptr` is a live `ExecFrame` and `raw` is a verified `CallLocal` or
    /// `CallGlobal` instruction whose operand slots are in bounds.
    #[inline(never)]
    pub(super) unsafe fn try_fast_native_values_in_frame<'s>(
        &self,
        frame_ptr: *mut ExecFrame,
        after_pc: AfterPc<'s>,
        func: &Function,
        args: &mut [Value],
        raw: &RegInst,
    ) -> Option<ExecFrameRef<'s, 'c>> {
        let (arg0, arg1, _argc, dst, temp_flags) = decode_call_local_or_global(raw);
        // SAFETY: Caller verified `frame_ptr`, `arg0`, `arg1`, and `dst` bounds.
        unsafe {
            let cur = &mut *frame_ptr;
            let result = try_fast_native_borrowed_args_values(exec_frame_realm(cur), func, args)?;
            clear_temp_call_args(cur.regs_ptr, arg0, arg1, args.len(), temp_flags);
            if dst != NO_REG {
                store_slot(&mut *cur.regs_ptr.add(usize::from(dst)), result);
            }
            cur.resume_pc = after_pc.0;
            Some(ExecFrameRef::from_ptr(frame_ptr))
        }
    }

    /// Single-hop in-frame fast native call for `CallLocal` / `CallGlobal` with
    /// fast-readable arguments (5 GPR arguments, zero `[Value; 2]` buffer on
    /// 0-arg and 1-arg calls, and zero `clone_local_value` on 1-arg temporary
    /// operands).
    ///
    /// # Safety
    /// `frame_ptr` is a live `ExecFrame` and `raw` is a verified `CallLocal` or
    /// `CallGlobal` instruction whose operand slots are in bounds.
    // SAFETY: `.qjs_hot.*` is an executable text section merged into `.text.qjs_hot`.
    #[cfg_attr(
        all(target_os = "linux", not(debug_assertions), not(test)),
        unsafe(link_section = ".qjs_hot.170_native_local")
    )]
    #[inline(never)]
    pub(super) unsafe fn try_fast_native_local_in_frame<'s>(
        &self,
        frame_ptr: *mut ExecFrame,
        after_pc: AfterPc<'s>,
        func: &Function,
        raw: &RegInst,
    ) -> Option<ExecFrameRef<'s, 'c>> {
        let (arg0, arg1, argc, dst, temp_flags) = decode_call_local_or_global(raw);
        // SAFETY: Caller verified `frame_ptr`, `arg0`, `arg1`, and `dst` bounds.
        unsafe {
            let cur = &mut *frame_ptr;
            let realm = exec_frame_realm(cur);
            if argc == 0 {
                let result = try_fast_native_borrowed_args_values(realm, func, &mut [])?;
                if dst != NO_REG {
                    store_slot(&mut *cur.regs_ptr.add(usize::from(dst)), result);
                }
                cur.resume_pc = after_pc.0;
                return Some(ExecFrameRef::from_ptr(frame_ptr));
            }
            if argc == 1 {
                if (temp_flags & FLAG_CALL_ARG0_TEMP) != 0 {
                    // `eval_fast_native_in_place` Invariant 1 guarantees `args` is
                    // never mutated when returning `None`.
                    let result = try_fast_native_borrowed_args_values(
                        realm,
                        func,
                        std::slice::from_mut(&mut *cur.regs_ptr.add(arg0)),
                    )?;
                    if dst != NO_REG && usize::from(dst) == arg0 {
                        store_slot(&mut *cur.regs_ptr.add(arg0), result);
                    } else {
                        crate::bytecode::frame_bank::clear_slot_cold(&mut *cur.regs_ptr.add(arg0));
                        if dst != NO_REG {
                            store_slot(&mut *cur.regs_ptr.add(usize::from(dst)), result);
                        }
                    }
                    cur.resume_pc = after_pc.0;
                    return Some(ExecFrameRef::from_ptr(frame_ptr));
                }
                let mut arg = clone_local_value(&*cur.regs_ptr.add(arg0));
                let result = try_fast_native_borrowed_args_values(
                    realm,
                    func,
                    std::slice::from_mut(&mut arg),
                )?;
                if dst != NO_REG {
                    store_slot(&mut *cur.regs_ptr.add(usize::from(dst)), result);
                }
                cur.resume_pc = after_pc.0;
                return Some(ExecFrameRef::from_ptr(frame_ptr));
            }
            debug_assert_eq!(argc, 2);
            let mut args = [
                clone_local_value(&*cur.regs_ptr.add(arg0)),
                clone_local_value(&*cur.regs_ptr.add(arg1)),
            ];
            let result = try_fast_native_borrowed_args_values(realm, func, &mut args)?;
            clear_temp_call_args(cur.regs_ptr, arg0, arg1, 2, temp_flags);
            if dst != NO_REG {
                store_slot(&mut *cur.regs_ptr.add(usize::from(dst)), result);
            }
            cur.resume_pc = after_pc.0;
            Some(ExecFrameRef::from_ptr(frame_ptr))
        }
    }

    /// Detaches the single active `EXEC_HAS_COLD_ENV` holder (if any), restoring
    /// its packed `tail` (`aux_idx` or `written_ranges_hi`) and clearing
    /// `EXEC_HAS_COLD_ENV`.
    ///
    /// # Safety
    /// Any non-null pointer stored in `self.active_cold_frame` must point to a
    /// live `ExecFrame` in `storage.frames`.
    #[inline(never)]
    pub(super) unsafe fn detach_active_cold_env(&self) {
        // SAFETY: `active_cold_frame` and `active_cold_saved_tail` live on the
        // segment entry stack frame for the entire duration of Phase 1.
        unsafe {
            let holder = (*self.active_cold_frame).replace(std::ptr::null_mut());
            if !holder.is_null() {
                (*holder).tail = (*self.active_cold_saved_tail).get();
                (*holder).flags &= !EXEC_HAS_COLD_ENV;
            }
        }
    }

    /// Attaches the segment's single stack-scoped `EntryColdEnv` to a caller
    /// resumed via cross-segment R0 return when it needs `cold`, `owner`, or
    /// `root_env` during Phase 1.
    ///
    /// # Safety
    /// `caller_ptr` must be a live `ExecFrame` inside `storage.frames` with
    /// `EXEC_HAS_COLD_ENV == 0`, and `caller_idx == caller_ptr - self.frame_base`.
    #[inline(never)]
    unsafe fn attach_cold_env_for_caller(
        &self,
        caller_ptr: *mut ExecFrame,
        caller_flags: u32,
        caller_idx: usize,
        caller_is_root: bool,
    ) {
        // SAFETY: `caller_ptr`, `aux_base`, `owners_root`, and `cold_env_slot`
        // are valid for the entire Phase-1 segment.
        unsafe {
            self.detach_active_cold_env();
            let cold_ptr = if (caller_flags & HAS_AUX) != 0 {
                let aux_idx = (*caller_ptr).aux_idx();
                if aux_idx != NO_AUX {
                    #[cfg(debug_assertions)]
                    debug_assert!((aux_idx as usize) < self.aux_len);
                    (*self.aux_base.add(aux_idx as usize))
                        .as_ref()
                        .and_then(|a| a.cold.as_deref())
                        .map_or(std::ptr::null(), std::ptr::from_ref)
                } else {
                    std::ptr::null()
                }
            } else {
                std::ptr::null()
            };
            let owner_ptr = if (caller_flags & HAS_OWNER) != 0 && !self.owners_root.is_null() {
                (*self.owners_root).get_entry_ptr(caller_idx)
            } else {
                std::ptr::null()
            };
            let root_env = if caller_is_root {
                self.root_env_ptr
            } else {
                std::ptr::null()
            };
            let cells_ptr = if (caller_flags & HAS_INLINE_CELLS) != 0 {
                let caller_regs = (*caller_ptr).regs_ptr;
                let cell_base = unpack_inline_cell_base(&*caller_regs.sub(PREFIX).add(3));
                self.cells_base.add(cell_base).cast_const()
            } else {
                std::ptr::null()
            };
            if !cold_ptr.is_null() || !owner_ptr.is_null() || !root_env.is_null() {
                let promoted = if cold_ptr.is_null() {
                    std::ptr::null()
                } else {
                    (*cold_ptr)
                        .promoted_globals
                        .as_deref()
                        .map_or(std::ptr::null(), std::ptr::from_ref)
                };
                self.cold_env_slot.write(EntryColdEnv {
                    cold: cold_ptr,
                    promoted,
                    owner: owner_ptr,
                    root_env,
                    cells_ptr,
                });
                (*self.active_cold_saved_tail).set((*caller_ptr).tail);
                (*self.active_cold_frame).set(caller_ptr);
                (*caller_ptr).tail = self.cold_env_slot;
                (*caller_ptr).flags |= EXEC_HAS_COLD_ENV;
            }
        }
    }

    /// Cold flush of a non-entry dynamic `CLEAN_SIMPLE` or `HAS_AUX` caller's
    /// `scratch_active` state before a nested push overwrites `scratch_active`.
    ///
    /// # Safety
    /// `frame_ptr` must point to a live non-entry, non-static `ExecFrame`.
    #[cold]
    #[inline(never)]
    unsafe fn flush_dynamic_caller_active_cold(&self, frame_ptr: *mut ExecFrame) {
        // SAFETY: Caller guarantees `frame_ptr` is the live active `ExecFrame`.
        unsafe {
            if ((*frame_ptr).flags & EXEC_HAS_COLD_ENV) != 0 {
                self.detach_active_cold_env();
            }
            let flags = (*frame_ptr).flags;
            if (flags & (CLEAN_SIMPLE | HAS_AUX)) == CLEAN_SIMPLE {
                let mask = (*(*frame_ptr).active_ptr).local_init_mask as u32;
                if (flags & HAS_INLINE_CELLS) != 0 {
                    let prefix3 = &mut *(*frame_ptr).regs_ptr.sub(PREFIX).add(3);
                    let cell_base = unpack_inline_cell_base(prefix3);
                    *prefix3 = pack_inline_cell_prefix3(cell_base, mask);
                } else {
                    (*frame_ptr).set_aux_or_written(mask);
                }
                (*frame_ptr).active_ptr = std::ptr::null_mut();
            } else if (flags & HAS_AUX) != 0 {
                flush_cold_active_cold(frame_ptr, self.aux_base);
                (*frame_ptr).active_ptr = std::ptr::null_mut();
            }
        }
    }

    /// 2-instruction hot gate (`(flags & (EXEC_STATIC_ACTIVE | EXEC_ENTRY_FRAME)) == 0`)
    /// flushing dynamic `scratch_active` state before pushing a callee.
    ///
    /// # Safety
    /// `frame_ptr` must point to the active `ExecFrame`.
    #[inline(always)]
    pub(super) unsafe fn flush_caller_active_before_push(&self, frame_ptr: *mut ExecFrame) {
        // SAFETY: Caller guarantees `frame_ptr` is the live active `ExecFrame`.
        unsafe {
            if ((*frame_ptr).flags & (EXEC_STATIC_ACTIVE | EXEC_ENTRY_FRAME)) == 0 {
                self.flush_dynamic_caller_active_cold(frame_ptr);
            }
        }
    }

    /// Out-of-line general R0 return path for dynamic (`!EXEC_STATIC_ACTIVE`),
    /// `CONSTRUCT`, `TARGET`, or `HAS_OWNER` `CLEAN_SIMPLE` callees returning
    /// to `CLEAN_SIMPLE` (with or without `HAS_OWNER`) or eligible `HAS_AUX`
    /// `ColdFrame` callers (including root/global-root frames with `EntryColdEnv`).
    ///
    /// # Safety
    /// `frame_ptr > self.min_return_ptr >= self.frame_base` lies in `storage.frames`.
    #[inline(never)]
    unsafe fn try_fast_return_slow_cold<'s>(
        &self,
        frame_ptr: *mut ExecFrame,
        raw: &RegInst,
    ) -> Option<ExecFrameRef<'s, 'c>> {
        // SAFETY: Caller verified `frame_ptr > self.min_return_ptr >= self.frame_base`.
        unsafe {
            let cur_flags = (*frame_ptr).flags;
            if (cur_flags & R0_SLOW_REQUIRE_MASK) != CLEAN_SIMPLE {
                return None;
            }
            let src_reg = usize::from(raw.a);
            debug_assert!(src_reg < usize::from((*frame_ptr).width));
            if (raw.flags & FLAG_SRC_LOCAL) != 0
                && !(*(*frame_ptr).active_ptr).fast_read_slot_hot(src_reg)
            {
                return None;
            }
            let caller_ptr = frame_ptr.sub(1);
            let caller_flags = (*caller_ptr).flags;
            let caller_is_cold = if (caller_flags & (EXEC_STATIC_ACTIVE | EXEC_ENTRY_FRAME)) != 0 {
                false
            } else if (caller_flags & (CLEAN_SIMPLE | HAS_AUX)) == CLEAN_SIMPLE {
                if (*caller_ptr).bytecode.is_null() || (*caller_ptr).realm.is_null() {
                    return None;
                }
                false
            } else if (caller_flags & HAS_AUX) != 0
                && (caller_flags & COLD_CALLER_DISQUALIFY_MASK) == 0
                && can_reload_cold_caller(
                    caller_ptr,
                    self.aux_base,
                    #[cfg(debug_assertions)]
                    self.aux_len,
                )
            {
                true
            } else {
                return None;
            };

            // Committed to R0 return: detach `cur`'s `EntryColdEnv` first so
            // `cur.tail` carries its original `written_ranges_hi` / `aux_or_written`.
            if (cur_flags & EXEC_HAS_COLD_ENV) != 0 {
                self.detach_active_cold_env();
            }
            let cur = &*frame_ptr;
            let regs_base = cur.regs_ptr;
            let raw_ret = std::ptr::replace(regs_base.add(src_reg), Value::undefined());
            let ret_val = if (cur_flags & CONSTRUCT) != 0 && !is_constructor_return_object(&raw_ret)
            {
                drop(raw_ret);
                std::ptr::replace(regs_base.sub(PREFIX - 1), Value::undefined())
            } else {
                raw_ret
            };
            let wrc = (cur_flags >> WRITTEN_RANGE_COUNT_SHIFT) & 0x3;
            if (cur_flags & HAS_INLINE_CELLS) != 0 {
                if wrc != 0 {
                    clear_written_ranges_cold(cur, regs_base);
                }
                self.release_inline_cells_on_return(cur, regs_base);
            } else if wrc != 0 {
                if wrc == WRITTEN_RANGE_COUNT_MANY {
                    clear_written_ranges_cold(cur, regs_base);
                } else {
                    let wr = ((cur.tail.addr() as u64 >> 32) as u32).to_ne_bytes();
                    let mut p = regs_base.add(usize::from(wr[0]));
                    let end_p = regs_base.add(usize::from(wr[1]));
                    while p < end_p {
                        clear_slot(&mut *p);
                        p = p.add(1);
                    }
                    if wrc == 2 {
                        let wr = ((cur.tail.addr() as u64 >> 32) as u32).to_ne_bytes();
                        let mut p = regs_base.add(usize::from(wr[2]));
                        let end_p = regs_base.add(usize::from(wr[3]));
                        while p < end_p {
                            clear_slot(&mut *p);
                            p = p.add(1);
                        }
                    }
                }
            }
            if (cur_flags & LAZY_ARGUMENTS) != 0 {
                let num_regs = usize::from((&*cur.bytecode).reg_code.num_registers);
                let full_width = usize::from(cur.width);
                if full_width > num_regs {
                    clear_reg_range_cold(regs_base, num_regs, full_width);
                }
            }
            if (cur_flags & HAS_INLINE_CELLS) != 0
                || (cur_flags & EXEC_STATIC_ACTIVE) == 0
                || (cur.tail.addr() as u32) == NO_AUX
            {
                clear_slot(&mut *regs_base.sub(PREFIX));
            }
            if (cur_flags & RECEIVER) != 0 {
                clear_slot(&mut *regs_base.sub(PREFIX - 1));
            }
            if (cur_flags & TARGET) != 0 {
                clear_slot(&mut *regs_base.sub(PREFIX - 2));
            }
            if (cur_flags & PROMOTED_RO_UPVALUES) != 0 {
                let counter = if (cur_flags & EXEC_ENTRY_FRAME) == 0 {
                    self.promoted_ro_count
                } else {
                    std::ptr::null()
                };
                clear_promoted_ro_upvalues_on_return(cur, regs_base, counter);
            }
            let dst = cur.dst;
            if (cur_flags & HAS_OWNER) != 0 && !self.owners_root.is_null() {
                let cur_idx = frame_ptr.offset_from(self.frame_base) as usize;
                (*self.owners_root).clear_entry(cur_idx);
            }

            let caller_is_root = caller_ptr == self.boundary_ptr;
            let caller_regs = if (caller_flags & EXEC_IN_SEGMENT) != 0 {
                (*caller_ptr).regs_ptr
            } else {
                let r = self.regs_base.add((*caller_ptr).base as usize);
                (*caller_ptr).regs_ptr = r;
                (*caller_ptr).flags =
                    caller_flags | EXEC_IN_SEGMENT | if caller_is_root { EXEC_IS_ROOT } else { 0 };
                if (caller_flags & HAS_INLINE_CELLS) != 0 {
                    let cell_base = unpack_inline_cell_base(&*r.sub(PREFIX).add(3));
                    (*caller_ptr).tail = self
                        .cells_base
                        .add(cell_base)
                        .cast_const()
                        .cast::<EntryColdEnv>();
                }
                if (*caller_ptr).resume_pc.is_null() {
                    refresh_caller_resume_pc_cold(caller_ptr);
                }
                r
            };
            if dst != NO_REG {
                debug_assert!(usize::from(dst) < usize::from((*caller_ptr).width));
                store_slot(&mut *caller_regs.add(usize::from(dst)), ret_val);
            } else {
                drop(ret_val);
            }
            if caller_is_cold {
                reload_cold_caller_active_cold(caller_ptr, self.aux_base, self.scratch_active);
            } else if (caller_flags & (EXEC_STATIC_ACTIVE | EXEC_ENTRY_FRAME)) == 0 {
                reload_dynamic_caller_active_cold(caller_ptr, self.scratch_active);
            }
            if (caller_flags & EXEC_HAS_COLD_ENV) == 0
                && ((caller_flags & (HAS_AUX | HAS_OWNER)) != 0
                    || (caller_is_root && !self.root_env_ptr.is_null()))
            {
                let caller_idx = caller_ptr.offset_from(self.frame_base) as usize;
                self.attach_cold_env_for_caller(
                    caller_ptr,
                    caller_flags,
                    caller_idx,
                    caller_is_root,
                );
            }
            crate::diagnostics::count!(in_dispatch_fast_returns);
            Some(ExecFrameRef::from_ptr(caller_ptr))
        }
    }

    /// Compact out-of-line in-dispatch `Return` trampoline (R0).
    ///
    /// Hot path handles same-segment `EXEC_STATIC_ACTIVE` callees returning to
    /// `EXEC_STATIC_ACTIVE` or `EXEC_ENTRY_FRAME` callers with zero `js_frames`
    /// traffic and single-branch rare-cleanup checks; cross-segment caller
    /// refresh is outlined into `refresh_cross_segment_caller_cold`, while
    /// dynamic/`CONSTRUCT`/`HAS_OWNER`/`ColdFrame` returns route via
    /// `try_fast_return_slow_cold`.
    // SAFETY: `.qjs_hot.*` is an executable text section merged into `.text.qjs_hot`.
    #[cfg_attr(
        all(target_os = "linux", not(debug_assertions), not(test)),
        unsafe(link_section = ".qjs_hot.140_return")
    )]
    #[inline(never)]
    pub(in crate::bytecode::vm) fn try_fast_return<'s>(
        &self,
        frame: ExecFrameRef<'s, 'c>,
        inst: super::OpInst<'s, 'c, { crate::bytecode::reg_code::RegOp::Return as u8 }>,
    ) -> Option<ExecFrameRef<'s, 'c>> {
        let raw = inst.raw();
        let frame_ptr = frame.ptr.as_ptr();
        #[cfg(debug_assertions)]
        // SAFETY: `frame_ptr` is a live `ExecFrame` with valid `bytecode`.
        unsafe {
            debug_assert_inst_in_frame(frame_ptr, raw);
        }
        if frame_ptr <= self.min_return_ptr {
            return None;
        }
        // SAFETY: `frame_ptr > self.min_return_ptr >= self.frame_base` lies in
        // `storage.frames`, so `frame_ptr` and `frame_ptr.sub(1)` are both live
        // initialized `ExecFrame`s (Invariant B7).
        unsafe {
            let cur_flags = (*frame_ptr).flags;
            let caller_ptr = frame_ptr.sub(1);
            if (cur_flags & (EXEC_STATIC_ACTIVE | CONSTRUCT | LAZY_ARGUMENTS | HAS_INLINE_CELLS))
                != EXEC_STATIC_ACTIVE
                || ((*caller_ptr).flags & (EXEC_STATIC_ACTIVE | EXEC_ENTRY_FRAME)) == 0
            {
                return self.try_fast_return_slow_cold(frame_ptr, raw);
            }
            let cur = &*frame_ptr;
            debug_assert_eq!(cur_flags & R0_REQUIRE_MASK, CLEAN_SIMPLE);
            debug_assert_eq!(
                cur_flags & (CONSTRUCT | HAS_INLINE_CELLS | LAZY_ARGUMENTS),
                0
            );
            let src_reg = usize::from(raw.a);
            debug_assert!(src_reg < usize::from(cur.width));
            if (raw.flags & FLAG_SRC_LOCAL) != 0 && !(*cur.active_ptr).fast_read_slot_hot(src_reg) {
                return None;
            }

            let regs_base = cur.regs_ptr;
            let ret_val = std::ptr::replace(regs_base.add(src_reg), Value::undefined());
            let wrc = (cur_flags >> WRITTEN_RANGE_COUNT_SHIFT) & 0x3;
            if wrc != 0 {
                if wrc == WRITTEN_RANGE_COUNT_MANY {
                    clear_written_ranges_cold(cur, regs_base);
                } else {
                    let wr = ((cur.tail.addr() as u64 >> 32) as u32).to_ne_bytes();
                    let mut p = regs_base.add(usize::from(wr[0]));
                    let end_p = regs_base.add(usize::from(wr[1]));
                    while p < end_p {
                        clear_slot(&mut *p);
                        p = p.add(1);
                    }
                    if wrc == 2 {
                        let wr2 = (((*frame_ptr).tail.addr() as u64 >> 32) as u32).to_ne_bytes();
                        clear_reg_range_cold(regs_base, usize::from(wr2[2]), usize::from(wr2[3]));
                    }
                }
            }
            if (cur.tail.addr() as u32) == NO_AUX {
                clear_slot(&mut *regs_base.sub(PREFIX));
            }
            if (cur_flags & RECEIVER) != 0 {
                clear_slot(&mut *regs_base.sub(PREFIX - 1));
            }
            if (cur_flags & PROMOTED_RO_UPVALUES) != 0 {
                let counter = if (cur_flags & EXEC_ENTRY_FRAME) == 0 {
                    self.promoted_ro_count
                } else {
                    std::ptr::null()
                };
                clear_promoted_ro_upvalues_on_return(cur, regs_base, counter);
            }

            let caller_regs = if ((*caller_ptr).flags & EXEC_IN_SEGMENT) != 0 {
                (*caller_ptr).regs_ptr
            } else {
                refresh_cross_segment_caller_cold(caller_ptr, self.regs_base, self.cells_base)
            };
            let dst = cur.dst;
            if (dst as i16) != -1 {
                debug_assert!(usize::from(dst) < usize::from((*caller_ptr).width));
                store_slot(&mut *caller_regs.add(usize::from(dst)), ret_val);
            } else {
                drop(ret_val);
            }
            crate::diagnostics::count!(in_dispatch_fast_returns);
            Some(ExecFrameRef::from_ptr(caller_ptr))
        }
    }
}

pub(in crate::bytecode::vm) trait FastSegmentRunner<'r, 'c> {
    type Output;

    fn run<'s>(
        self,
        ctx: &ExecCtx<'c>,
        frame: ExecFrameRef<'s, 'c>,
        regs: RegWindow<'s, 'r>,
        active: ActiveRef<'s, 'c>,
        entry_pc: Pc<'s>,
    ) -> Self::Output;
}

/// Cold helper refreshing a cross-segment caller's `regs_ptr`, `EXEC_IN_SEGMENT`,
/// and `resume_pc` (when null) so `try_fast_return`'s common same-segment path
/// stays tiny and never touches `self.regs_base` or `caller.base`.
///
/// # Safety
/// `caller_ptr` must be a live initialized `ExecFrame` in `storage.frames` with
/// `EXEC_IN_SEGMENT == 0`, and `regs_base` must be the current `storage.registers` base.
#[cold]
#[inline(never)]
unsafe fn refresh_cross_segment_caller_cold(
    caller_ptr: *mut ExecFrame,
    regs_base: *mut Value,
    cells_base: *mut Option<crate::binding::BindingCell>,
) -> *mut Value {
    // SAFETY: Caller guarantees `caller_ptr`, `regs_base`, and `cells_base` validity.
    unsafe {
        let r = regs_base.add((*caller_ptr).base as usize);
        (*caller_ptr).regs_ptr = r;
        let flags = (*caller_ptr).flags | EXEC_IN_SEGMENT;
        (*caller_ptr).flags = flags;
        if (flags & HAS_INLINE_CELLS) != 0 {
            let cell_base = unpack_inline_cell_base(&*r.sub(PREFIX).add(3));
            (*caller_ptr).tail = cells_base
                .add(cell_base)
                .cast_const()
                .cast::<EntryColdEnv>();
        }
        if (*caller_ptr).resume_pc.is_null() {
            refresh_caller_resume_pc_cold(caller_ptr);
        }
        r
    }
}

/// Cold helper computing `caller.resume_pc` from `caller.bytecode` + `caller.pc`
/// when returning via R0 into a caller pushed by Phase 2 (`resume_pc == null`).
/// Kept as a free function so `&ExecCtx` never escapes `try_fast_return`.
///
/// # Safety
/// `caller_ptr` must be a live initialized `ExecFrame` in `storage.frames`.
#[cold]
#[inline(never)]
unsafe fn refresh_caller_resume_pc_cold(caller_ptr: *mut ExecFrame) {
    // SAFETY: `caller_ptr` is live in `storage.frames` and `caller.pc` is within
    // `(*caller.bytecode).reg_code.insts`.
    unsafe {
        let caller = &mut *caller_ptr;
        let verified = &(&*caller.bytecode).reg_code.insts;
        debug_assert!((caller.pc as usize) < verified.len());
        caller.resume_pc = verified.as_ptr().add(caller.pc as usize);
    }
}

/// Cold reconstruction of `scratch_active` when R0 returns into a dynamic
/// (`!EXEC_STATIC_ACTIVE`, `!EXEC_ENTRY_FRAME`) `CLEAN_SIMPLE` caller frame.
/// Kept as a free function so `&ExecCtx` never escapes `try_fast_return`.
///
/// # Safety
/// `caller_ptr` must point to a live `CLEAN_SIMPLE` `ExecFrame` inside
/// `storage.frames` and `scratch_active` must point to the segment's scratch slot.
#[inline(never)]
unsafe fn reload_dynamic_caller_active_cold(
    caller_ptr: *mut ExecFrame,
    scratch_active: *mut ActiveFrameCache,
) {
    // SAFETY: Caller verified `caller_ptr` and `scratch_active` validity.
    unsafe {
        let caller_flags = (*caller_ptr).flags;
        let bc = &*(*caller_ptr).bytecode;
        let tpl = bc
            .frame_template()
            .expect("CLEAN_SIMPLE caller has FrameTemplate");
        let init_lo = if (caller_flags & HAS_INLINE_CELLS) != 0 {
            unpack_inline_cell_init_mask(&*(*caller_ptr).regs_ptr.sub(PREFIX).add(3))
        } else {
            (*caller_ptr).aux_or_written()
        };
        let init = (tpl.local_init_mask & !0xffff_ffff_u128) | u128::from(init_lo);
        let auth = tpl.base_authoritative_slots;
        let fast_store = tpl.fast_store_locals;
        let mut fast_read = auth & init;
        if (caller_flags & PROMOTED_RO_UPVALUES) != 0 {
            fast_read |=
                tpl.clean_active_promoted_ro.fast_read_locals & !tpl.clean_active.fast_read_locals;
        }
        let fast_assign = fast_store & init;
        let callee = exec_frame_callee_fn_raw(caller_ptr);
        let ims = tpl.cell_init_mutable_mask
            | if (caller_flags & DIRECT_MUTABLE_UPVALUES) != 0
                && callee.is_some_and(|f| f.has_initialized_mutable_upvalues())
            {
                tpl.initialized_mutable_cells
            } else {
                0_u128
            };
        let rbs = callee.map_or(0_u128, |f| {
            f.realm_upvalue_slots & tpl.received_upvalue_mask
        });
        scratch_active.write(ActiveFrameCache {
            slow_flags: 0,
            fast_local_flags: compute_fast_local_flags(tpl.all_locals_mask, fast_read, fast_assign),
            active_reference_count: 0,
            binding_scope_raw: NO_BINDING_SCOPE,
            local_init_mask: init,
            fast_read_locals: fast_read,
            fast_store_locals: fast_store,
            fast_assign_locals: fast_assign,
            authoritative_slots: auth,
            initialized_mutable_slots: ims,
            realm_binding_slots: rbs,
            realm_binding_generation: u64::MAX,
            #[cfg(debug_assertions)]
            authority_changed_in_segment: false,
        });
        (*caller_ptr).active_ptr = scratch_active;
    }
}

/// Checks whether a non-entry `HAS_AUX` `ColdFrame` caller can safely resume in
/// Phase 1 without exiting `run_frame_dispatch` (no active binding scope, no
/// active references, no `>=128` local init flags, no promoted globals).
///
/// # Safety
/// `caller_ptr` is a live `HAS_AUX` `ExecFrame` (`EXEC_HAS_COLD_ENV == 0`) and
/// `aux_base` points to `storage.aux`.
#[inline(always)]
unsafe fn can_reload_cold_caller(
    caller_ptr: *const ExecFrame,
    aux_base: *mut Option<FrameAux>,
    #[cfg(debug_assertions)] aux_len: usize,
) -> bool {
    // SAFETY: `caller_ptr` has `HAS_AUX` and `EXEC_HAS_COLD_ENV == 0`.
    unsafe {
        if (*caller_ptr).bytecode.is_null() || (*caller_ptr).realm.is_null() {
            return false;
        }
        let aux_idx = (*caller_ptr).aux_idx();
        if aux_idx == NO_AUX {
            return false;
        }
        #[cfg(debug_assertions)]
        debug_assert!((aux_idx as usize) < aux_len);
        let Some(cold) = (*aux_base.add(aux_idx as usize))
            .as_ref()
            .and_then(|a| a.cold.as_deref())
        else {
            return false;
        };
        cold.binding_scope_raw == NO_BINDING_SCOPE
            && cold.active_reference_count == 0
            && cold.local_init_extra.is_empty()
    }
}

/// Reloads a non-entry `HAS_AUX` `ColdFrame` caller's `ActiveFrameCache` into
/// `scratch_active` after an R0 return.
///
/// # Safety
/// `can_reload_cold_caller(caller_ptr, aux_base)` must be `true`.
#[inline(never)]
unsafe fn reload_cold_caller_active_cold(
    caller_ptr: *mut ExecFrame,
    aux_base: *mut Option<FrameAux>,
    scratch_active: *mut ActiveFrameCache,
) {
    // SAFETY: Caller verified `can_reload_cold_caller` and `scratch_active`.
    unsafe {
        let caller = &mut *caller_ptr;
        let aux_idx = caller.aux_idx();
        let cold = (*aux_base.add(aux_idx as usize))
            .as_ref()
            .and_then(|a| a.cold.as_deref())
            .expect("verified ColdFrame");
        let bc = &*caller.bytecode;
        let mut active = ActiveFrameCache {
            slow_flags: 0,
            fast_local_flags: 0,
            active_reference_count: 0,
            binding_scope_raw: NO_BINDING_SCOPE,
            local_init_mask: cold.local_init_mask,
            fast_read_locals: 0,
            fast_store_locals: 0,
            fast_assign_locals: 0,
            authoritative_slots: cold.authoritative_slots,
            initialized_mutable_slots: cold.initialized_mutable_slots,
            realm_binding_slots: cold.realm_binding_slots,
            realm_binding_generation: cold.realm_binding_generation,
            #[cfg(debug_assertions)]
            authority_changed_in_segment: false,
        };
        active.recompute_fast_local_masks(bc.mutable_mask(), bc.locals.len(), false);
        scratch_active.write(active);
        caller.active_ptr = scratch_active;
    }
}

/// Flushes a non-entry `HAS_AUX` `ColdFrame`'s live `scratch_active`
/// `local_init_mask` back into `storage.aux[aux_idx].cold` before a nested
/// push or Phase-1 exit.
///
/// # Safety
/// `frame_ptr` is a live non-entry `HAS_AUX` `ExecFrame` (`EXEC_HAS_COLD_ENV == 0`)
/// whose `active_ptr` points to `scratch_active`, and `aux_base` points to `storage.aux`.
#[cold]
#[inline(never)]
pub(super) unsafe fn flush_cold_active_cold(
    frame_ptr: *mut ExecFrame,
    aux_base: *mut Option<FrameAux>,
) {
    // SAFETY: Caller verified `frame_ptr` is a non-entry `HAS_AUX` frame and `aux_base` is valid.
    unsafe {
        let frame = &*frame_ptr;
        let aux_idx = frame.aux_idx();
        if aux_idx == NO_AUX || frame.active_ptr.is_null() {
            return;
        }
        if let Some(cold) = (*aux_base.add(aux_idx as usize))
            .as_mut()
            .and_then(|a| a.cold.as_deref_mut())
        {
            cold.local_init_mask = (*frame.active_ptr).local_init_mask;
        }
    }
}

/// Debug-only check that a branded `OpInst` belongs to `frame_ptr`'s active
/// verified instruction slice.
///
/// # Safety
/// `frame_ptr` must point to a live initialized `ExecFrame` with a valid `bytecode` pointer.
#[cfg(debug_assertions)]
pub(super) unsafe fn debug_assert_inst_in_frame(frame_ptr: *const ExecFrame, raw: &RegInst) {
    // SAFETY: Caller guarantees `frame_ptr` and `(*frame_ptr).bytecode` are valid.
    unsafe {
        let verified = &(&*(*frame_ptr).bytecode).reg_code.insts;
        let range = verified.as_ptr_range();
        let ptr = std::ptr::from_ref(raw);
        debug_assert!(
            ptr >= range.start && ptr < range.end,
            "OpInst does not belong to active ExecFrame bytecode"
        );
    }
}

/// Cold helper clearing a second written register range (`wrc == 2`) on fast
/// return so `ExecCtx::try_fast_return` avoids duplicating the clearing loop
/// and keeps its callee-saved register footprint minimal on the `wrc == 1` path.
///
/// # Safety
/// `regs_base.add(start)..regs_base.add(end)` must lie within the callee's live
/// register window inside `storage.registers`.
#[cold]
#[inline(never)]
unsafe fn clear_reg_range_cold(regs_base: *mut Value, start: usize, end: usize) {
    // SAFETY: Caller guarantees `start..end` lies within the callee register window.
    unsafe {
        let mut p = regs_base.add(start);
        let end_p = regs_base.add(end);
        while p < end_p {
            clear_slot(&mut *p);
            p = p.add(1);
        }
    }
}

/// Cold helper clearing promoted RO upvalue slots on fast return so
/// `ExecCtx::try_fast_return` stays compact on ordinary unpromoted returns.
///
/// # Safety
/// `cur.bytecode` and `regs_base..regs_base + cur.width` must be valid; if
/// `promoted_ro_count` is non-null, it must point to the segment's live counter.
#[cold]
#[inline(never)]
unsafe fn clear_promoted_ro_upvalues_on_return(
    cur: &ExecFrame,
    regs_base: *mut Value,
    promoted_ro_count: *const Cell<u32>,
) {
    // SAFETY: Caller verified `cur` is a live `ExecFrame` with valid `bytecode` and `regs_base`.
    unsafe {
        if let Some(tpl) = (&*cur.bytecode).frame_template() {
            clear_ro_upvalues_slice(
                std::slice::from_raw_parts_mut(regs_base, usize::from(cur.width)),
                tpl,
            );
        }
        if !promoted_ro_count.is_null() {
            let c = &*promoted_ro_count;
            c.set(c.get() - 1);
        }
    }
}

#[cfg(test)]
pub(in crate::bytecode::vm) use super::exec_frame_entry::enter_fast_segment;

#[cfg(test)]
#[path = "exec_frame_tests.rs"]
mod tests;
