//! Segment-entry proof boundary for `Vm::dispatch` inside `vm::unchecked`.
//!
//! Enforces Invariant B7 (`FrameStorage` capacity & growth): pre-reserves
//! `frames` and `registers` headroom strictly BEFORE minting Phase-1 pointers,
//! prepares `storage.frames[entry_idx]` in place (zero shadow-frame stack),
//! commits ONLY `(*end_frame).pc = exit_pc` and `storage.frames.set_len(new_len)`
//! on exit, and demotes any Phase-1 `PROMOTED_RO_UPVALUES` frames before
//! returning control to Phase 2.

use std::cell::Cell;
use std::marker::PhantomData;
use std::ptr::NonNull;

use super::exec_frame::{
    ActiveRef, ExecCtx, ExecFramePtr, ExecFrameRef, FastSegmentRunner, SegmentOutcome,
    exec_frame_callee_fn, flush_cold_active_cold, pc_ptr_to_index,
};
use super::{Brand, Pc, RegWindow, SegmentTag};
use crate::Value;
use crate::bytecode::frame_bank::{
    BORROWED_ANCESTOR_DELTA_MASK, BORROWED_ANCESTOR_FLAG, BORROWED_CALLER_UPVALUE_FLAG,
    BORROWED_GLOBAL_CACHE_FLAG, BORROWED_PAYLOAD_MASK, CLEAN_SIMPLE, DIRECT_MUTABLE_UPVALUES,
    EXEC_ENTRY_FRAME, EXEC_HAS_COLD_ENV, EXEC_IN_SEGMENT, EXEC_IS_ROOT, EXEC_STATIC_ACTIVE,
    EXEC_TRANSIENT_FLAGS, EntryColdEnv, ExecFrame, FrameStorage, HAS_AUX, HAS_INLINE_CELLS,
    HAS_OWNER, NO_AUX, PREFIX, PROMOTE_RO_UPVALUES, PROMOTED_RO_UPVALUES, READONLY_UPVALUES,
    pack_exec_tail, pack_inline_cell_prefix3, store_into_undefined_slot, unpack_inline_cell_base,
};
use crate::bytecode::ir::Bytecode;
use crate::bytecode::reg_code::{RegInst, RegOp};
use crate::bytecode::vm::ActiveFrameCache;
use crate::bytecode::vm::frame_access::resolve_frame_bytecode_and_realm;
use crate::bytecode::vm::promoted_globals::{
    PROMO_GLOBALS, PROMO_RO_UPVALUES, clear_ro_upvalues_slice,
};
use crate::bytecode::vm_bindings::clone_local_value;
use crate::context::{ActivationContext, Realm};

pub(super) const MIN_FRAME_HEADROOM: usize = 32;
pub(super) const MIN_REG_HEADROOM: usize = 256;
pub(super) const MIN_CELL_HEADROOM: usize = 64;

#[cold]
#[inline(never)]
pub(super) fn reserve_fast_headroom(storage: &mut FrameStorage, top_end: usize) {
    let frames_len = storage.frames.len();
    if storage.frames.capacity() - frames_len < MIN_FRAME_HEADROOM {
        storage.frames.reserve(MIN_FRAME_HEADROOM);
    }
    let min_regs = top_end.saturating_add(MIN_REG_HEADROOM);
    if storage.registers.len() < min_regs {
        storage.registers.resize(min_regs, Value::undefined());
    }
    let min_cells = storage.cell_top.saturating_add(MIN_CELL_HEADROOM);
    if storage.cells.len() < min_cells {
        storage.cells.resize_with(min_cells, || None);
    }
}

/// Cold Phase-1 exit commit when the active frame changed (`!still_entry`):
/// locates the contiguous `EXEC_IN_SEGMENT` suffix ending at `end_idx` and
/// walks it **forward** (`first_seg_idx..=end_idx`) so every caller's `base`
/// and `prefix[0]` are materialized before any child frame materializes a
/// borrowed callee (`caller.regs[slot]`, `BORROWED_ANCESTOR_FLAG`,
/// `BORROWED_CALLER_UPVALUE_FLAG`, or `BORROWED_GLOBAL_CACHE_FLAG`).
///
/// # Safety
/// `frame_base[0..=end_idx]` must be live initialized `ExecFrame`s and
/// `regs_base` must be the current `storage.registers` allocation.
#[cold]
#[inline(never)]
pub(super) unsafe fn commit_switched_frames_cold(
    frame_base: *mut ExecFrame,
    regs_base: *mut Value,
    boundary_depth: usize,
    end_idx: usize,
    exit_pc: usize,
) {
    // SAFETY: Caller guarantees `frame_base[0..=end_idx]` and `regs_base` validity.
    unsafe {
        let mut first_seg_idx = end_idx + 1;
        let mut scan = end_idx;
        loop {
            if ((*frame_base.add(scan)).flags & EXEC_IN_SEGMENT) == 0 {
                break;
            }
            first_seg_idx = scan;
            if scan == boundary_depth {
                break;
            }
            scan -= 1;
        }
        for i in first_seg_idx..=end_idx {
            let f = &mut *frame_base.add(i);
            f.flags &= !(EXEC_IN_SEGMENT | EXEC_IS_ROOT | EXEC_HAS_COLD_ENV);
            f.base = f.regs_ptr.offset_from(regs_base) as u32;
            if i < end_idx && !f.resume_pc.is_null() {
                f.pc = pc_ptr_to_index(f.bytecode, f.resume_pc);
            }
            if (f.flags & HAS_INLINE_CELLS) != 0 {
                // Never retain a raw `cells_ptr` past Phase 1; `cell_base` persists in `prefix[3]`.
                f.tail = pack_exec_tail(0, NO_AUX);
            } else if i > boundary_depth
                && (f.flags & (CLEAN_SIMPLE | EXEC_STATIC_ACTIVE))
                    == (CLEAN_SIMPLE | EXEC_STATIC_ACTIVE)
            {
                let callee_slot = f.aux_or_written();
                if callee_slot != NO_AUX {
                    let callee_regs = f.regs_ptr;
                    if (callee_slot & BORROWED_ANCESTOR_FLAG) != 0 {
                        let delta = (callee_slot & BORROWED_ANCESTOR_DELTA_MASK) as usize;
                        debug_assert!(delta > 0 && i >= delta);
                        let ancestor = &*frame_base.add(i - delta);
                        let ancestor_regs = regs_base.add(ancestor.base as usize);
                        store_into_undefined_slot(
                            &mut *callee_regs.sub(PREFIX),
                            clone_local_value(&*ancestor_regs.sub(PREFIX)),
                        );
                    } else if (callee_slot & BORROWED_CALLER_UPVALUE_FLAG) != 0 {
                        let upv_idx = (callee_slot & BORROWED_PAYLOAD_MASK) as usize;
                        let caller = &*frame_base.add(i - 1);
                        let caller_regs = regs_base.add(caller.base as usize);
                        let caller_fn = (*caller_regs.sub(PREFIX))
                            .as_function()
                            .expect("borrowed caller-upvalue frame requires materialized caller");
                        let ok = caller_fn.upvalues[upv_idx]
                            .copy_value_into(&mut *callee_regs.sub(PREFIX));
                        debug_assert!(ok, "stable readonly upvalue cell must be initialized");
                    } else if (callee_slot & BORROWED_GLOBAL_CACHE_FLAG) != 0 {
                        let str_idx = (callee_slot & BORROWED_PAYLOAD_MASK) as usize;
                        let caller = &*frame_base.add(i - 1);
                        let caller_bc = &*caller.bytecode;
                        let ok = caller_bc.reg_code.global_caches()[str_idx]
                            .copy_pinned_callee_into(&mut *callee_regs.sub(PREFIX));
                        debug_assert!(ok, "borrowed global-cache callee must be pinned");
                    } else {
                        let caller = &*frame_base.add(i - 1);
                        let caller_regs = regs_base.add(caller.base as usize);
                        store_into_undefined_slot(
                            &mut *callee_regs.sub(PREFIX),
                            clone_local_value(&*caller_regs.add(callee_slot as usize)),
                        );
                    }
                    f.set_aux_or_written(NO_AUX);
                }
            }
        }
        let end_f = &mut *frame_base.add(end_idx);
        end_f.pc = exit_pc as u32;
        end_f.resume_pc = std::ptr::null();
    }
}

/// Demotes any Phase-1 `PROMOTED_RO_UPVALUES` frames remaining on
/// `storage.frames` after segment exit (`Miss` or `Interrupt`).
#[cold]
#[inline(never)]
pub(super) fn demote_promoted_ro_frames(
    storage: &mut FrameStorage,
    skip_idx: Option<usize>,
    exit_tag: SegmentTag,
    exit_pc: usize,
) {
    let is_miss = exit_tag == SegmentTag::Miss;
    let is_interrupt = exit_tag == SegmentTag::Interrupt;
    let len = storage.frames.len();
    for idx in 0..len {
        if skip_idx == Some(idx) {
            continue;
        }
        let flags = storage.frames[idx].flags;
        if (flags & PROMOTED_RO_UPVALUES) == 0 {
            continue;
        }
        let base = storage.frames[idx].base as usize;
        let width = usize::from(storage.frames[idx].width);
        let bc_ptr = storage.frames[idx].bytecode;
        debug_assert!(!bc_ptr.is_null());
        // SAFETY: `bc_ptr` is rooted by `prefix[0]` on this live frame (Invariant 3).
        let tpl = unsafe { (&*bc_ptr).frame_template() };
        if let Some(tpl) = tpl {
            clear_ro_upvalues_slice(&mut storage.registers[base..base + width], tpl);
            let is_top = idx + 1 == len;
            let frame_pc = if is_top {
                exit_pc as u32
            } else {
                storage.frames[idx].pc
            };
            let strip = if is_miss {
                if frame_pc < tpl.ro_loop_min_pc {
                    // Pre-loop prologue miss: charge one demote so functions that
                    // repeatedly miss/return before their loop saturate and stop
                    // promoting, while keeping `PROMOTE_RO_UPVALUES` armed on this
                    // frame while still under the limit so real loops re-promote
                    // and reset the counter upon completing cleanly.
                    if is_top {
                        tpl.note_ro_upvalue_demote(1);
                    }
                    if tpl.ro_upvalue_promotion_enabled() {
                        PROMOTED_RO_UPVALUES
                    } else {
                        PROMOTED_RO_UPVALUES | PROMOTE_RO_UPVALUES
                    }
                } else if frame_pc > tpl.ro_loop_max_pc {
                    // Post-loop epilogue miss: loop already completed cleanly.
                    if is_top {
                        tpl.reset_ro_upvalue_demotes();
                    }
                    PROMOTED_RO_UPVALUES | PROMOTE_RO_UPVALUES
                } else {
                    if is_top {
                        tpl.note_ro_upvalue_demote(1);
                    }
                    PROMOTED_RO_UPVALUES | PROMOTE_RO_UPVALUES
                }
            } else {
                if is_interrupt
                    && is_top
                    && tpl.ro_loop_min_pc <= frame_pc
                    && frame_pc <= tpl.ro_loop_max_pc
                {
                    tpl.reset_ro_upvalue_demotes();
                }
                PROMOTED_RO_UPVALUES
            };
            let frame = &mut storage.frames[idx];
            frame.flags &= !strip;
            if (frame.flags & EXEC_STATIC_ACTIVE) != 0 {
                frame.active_ptr = std::ptr::from_ref(&tpl.clean_active).cast_mut();
            }
        }
    }
}

#[cold]
#[inline(never)]
fn resolve_entry_bc_realm_cold(
    storage: &FrameStorage,
    entry_idx: usize,
    base: usize,
    entry_flags: u32,
    is_root: bool,
    root_bytecode: Option<&Bytecode>,
    root_env: Option<&ActivationContext>,
) -> (*const Bytecode, *const Realm, *const RegInst, usize, usize) {
    let prefix = &storage.registers[base - PREFIX..base];
    let (bytecode, realm) = resolve_frame_bytecode_and_realm(
        is_root,
        root_bytecode,
        root_env,
        prefix,
        entry_flags,
        storage.frame_program(entry_idx),
        storage.owner_at(entry_idx),
    );
    let verified = &bytecode.reg_code.insts;
    (
        bytecode as *const Bytecode,
        realm as *const Realm,
        verified.as_ptr(),
        verified.len(),
        usize::from(verified.num_registers),
    )
}

/// Single segment-entry proof boundary for `Vm::dispatch`, running directly on
/// `storage.frames` (unified `ExecFrame`) under Invariant B7.
#[allow(clippy::too_many_arguments)]
#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
pub(in crate::bytecode::vm) fn enter_fast_segment<
    'r,
    'c,
    T: FastSegmentRunner<'r, 'c, Output = (usize, SegmentTag, RegInst, usize)>,
>(
    storage: &'r mut FrameStorage,
    entry_idx: usize,
    boundary_depth: usize,
    vm_active: &'r mut ActiveFrameCache,
    root_bytecode: Option<&'c Bytecode>,
    root_env: Option<&'c ActivationContext>,
    is_root: bool,
    stack_policy: &'c crate::stack_policy::StackPolicy,
    allow_fast_calls: bool,
    promoted_mode: u8,
    runner: T,
) -> SegmentOutcome {
    storage.sync_unflagged_owners();

    let (base, width, entry_pc, entry_flags, cached_bc, cached_rl) = {
        let frame = &storage.frames[entry_idx];
        (
            frame.base as usize,
            usize::from(frame.width),
            frame.pc as usize,
            frame.flags,
            frame.bytecode,
            frame.realm,
        )
    };
    debug_assert!(base >= PREFIX && base + width <= storage.registers.len());

    let (bytecode_ptr, realm_ptr, code_base, insts_len, num_regs) =
        if !cached_bc.is_null() && !cached_rl.is_null() {
            // SAFETY: Once populated, `frame.bytecode` and `frame.realm` are
            // rooted by `prefix[0]`, `aux.program`, `owners`, `root_bytecode`,
            // or `root_env` for the lifetime of this frame (Invariant 3).
            let verified = unsafe { &(&*cached_bc).reg_code.insts };
            (
                cached_bc,
                cached_rl,
                verified.as_ptr(),
                verified.len(),
                usize::from(verified.num_registers),
            )
        } else {
            resolve_entry_bc_realm_cold(
                storage,
                entry_idx,
                base,
                entry_flags,
                is_root,
                root_bytecode,
                root_env,
            )
        };

    if entry_pc >= insts_len || width < num_regs {
        return SegmentOutcome {
            pc: entry_pc,
            tag: SegmentTag::OutOfBounds,
            inst: RegInst::new(RegOp::Unreachable),
            end_idx: entry_idx,
            still_entry: true,
            entry_survived: true,
            active_synced: false,
        };
    }

    // Invariant B7: pre-reserve headroom strictly BEFORE minting raw pointers.
    if allow_fast_calls {
        let top_end = base + width;
        if storage.frames.capacity() - storage.frames.len() < MIN_FRAME_HEADROOM
            || storage.registers.len() - top_end < MIN_REG_HEADROOM
            || storage.cells.len() - storage.cell_top < MIN_CELL_HEADROOM
        {
            reserve_fast_headroom(storage, top_end);
        }
    }

    // Mint all Phase-1 raw buffer roots BEFORE deriving any `EntryColdEnv`
    // pointers so `EntryColdEnv::{cold,owner,cells_ptr}` and cross-segment R0
    // accesses share identical provenance under Miri Stacked Borrows (Invariant B7).
    let frames_cap = storage.frames.capacity();
    let frame_base = storage.frames.as_mut_ptr();
    let regs_total_len = storage.registers.len();
    let regs_base = storage.registers.as_mut_ptr();
    let cells_total_len = storage.cells.len();
    let cells_base = storage.cells.as_mut_ptr();
    let entry_cell_top = storage.cell_top;
    #[cfg(debug_assertions)]
    let aux_len = storage.aux.len();
    let aux_base = storage.aux.as_mut_ptr();
    let owners_root = storage
        .owners
        .get_mut()
        .map_or(std::ptr::null_mut(), |b| std::ptr::from_mut(&mut **b));
    let root_env_ptr = root_env.map_or(std::ptr::null(), std::ptr::from_ref);
    debug_assert!(entry_idx < storage.frames.len() && storage.frames.len() <= frames_cap);
    debug_assert!(boundary_depth <= entry_idx);

    let entry_cells_ptr = if (entry_flags & HAS_INLINE_CELLS) != 0 {
        // SAFETY: `entry_flags & HAS_INLINE_CELLS != 0` stores `cell_base` in `prefix[3]`
        // within `storage.cells[..cells_total_len]`.
        unsafe {
            let cell_base = unpack_inline_cell_base(&*regs_base.add(base - PREFIX + 3));
            debug_assert!(cell_base <= cells_total_len);
            cells_base.add(cell_base).cast_const()
        }
    } else {
        std::ptr::null()
    };

    let mut cold_env_slot = std::mem::MaybeUninit::<EntryColdEnv>::uninit();
    let cold_env_ptr = cold_env_slot.as_mut_ptr();
    // SAFETY: `entry_ptr` is initialized; `aux_base` covers `0..aux_len` and
    // `owners_root` is either null or points to the live `OwnerChunk` list.
    let needs_cold_env =
        if (entry_flags & (HAS_AUX | HAS_OWNER)) != 0 || (is_root && !root_env_ptr.is_null()) {
            let cold_ptr = if (entry_flags & HAS_AUX) != 0 {
                // SAFETY: `entry_idx < storage.frames.len()`, so `frame_base.add(entry_idx)` is live.
                let aux_idx = unsafe { (*frame_base.add(entry_idx)).aux_or_written() };
                if aux_idx != NO_AUX {
                    #[cfg(debug_assertions)]
                    debug_assert!((aux_idx as usize) < aux_len);
                    // SAFETY: `aux_idx < storage.aux.len()` is a live `FrameAux` slot in `aux_base`.
                    unsafe {
                        (*aux_base.add(aux_idx as usize))
                            .as_ref()
                            .and_then(|a| a.cold.as_deref())
                            .map_or(std::ptr::null(), std::ptr::from_ref)
                    }
                } else {
                    std::ptr::null()
                }
            } else {
                std::ptr::null()
            };
            let owner_ptr = if (entry_flags & HAS_OWNER) != 0 && !owners_root.is_null() {
                // SAFETY: `owners_root` is the live `OwnerChunk` list derived from `storage.owners`.
                unsafe { (*owners_root).get_entry_ptr(entry_idx) }
            } else {
                std::ptr::null()
            };
            let entry_root_env = if is_root {
                root_env_ptr
            } else {
                std::ptr::null()
            };
            if !cold_ptr.is_null() || !owner_ptr.is_null() || !entry_root_env.is_null() {
                // SAFETY: `cold_env_ptr` points to the live stack slot `cold_env_slot`,
                // and `cold_ptr` (when non-null) points to the immutable `ColdFrame`.
                unsafe {
                    let promoted = if cold_ptr.is_null() {
                        std::ptr::null()
                    } else {
                        (*cold_ptr)
                            .promoted_globals
                            .as_deref()
                            .map_or(std::ptr::null(), std::ptr::from_ref)
                    };
                    cold_env_ptr.write(EntryColdEnv {
                        cold: cold_ptr,
                        promoted,
                        owner: owner_ptr,
                        root_env: entry_root_env,
                        cells_ptr: entry_cells_ptr,
                    });
                }
                true
            } else {
                false
            }
        } else {
            false
        };

    let entry_js_frames = stack_policy.js_frames_cell().get();
    let max_js_frames = stack_policy.max_js_frames();
    let limit_idx = if allow_fast_calls {
        entry_idx
            .saturating_add(1)
            .saturating_add(max_js_frames.saturating_sub(entry_js_frames))
            .min(frames_cap)
    } else {
        0
    };
    // SAFETY: All indices verified against `frames_cap`, `regs_total_len`, and `cells_total_len`;
    // no Vec is touched through `storage` until `runner.run` returns.
    let (
        frame_limit,
        entry_ptr,
        boundary_ptr,
        min_return_ptr,
        regs_ptr,
        regs_end,
        cells_end,
        cells_next_init,
    ) = unsafe {
        let boundary_ptr = frame_base.add(boundary_depth);
        (
            frame_base.add(limit_idx),
            frame_base.add(entry_idx),
            boundary_ptr,
            if promoted_mode == PROMO_GLOBALS {
                frame_base.add(entry_idx)
            } else {
                boundary_ptr
            },
            regs_base.add(base),
            regs_base.add(regs_total_len),
            cells_base.add(cells_total_len),
            cells_base.add(entry_cell_top),
        )
    };
    let cells_next = Cell::new(cells_next_init);

    let vm_active_ptr = vm_active as *mut ActiveFrameCache;
    let mut scratch_active_slot = std::mem::MaybeUninit::<ActiveFrameCache>::uninit();
    let scratch_active_ptr = scratch_active_slot.as_mut_ptr();
    let promoted_ro_count = Cell::new(0_u32);

    // SAFETY: `entry_ptr` points to the live initialized `storage.frames[entry_idx]`.
    let (saved_active_ptr, saved_tail) = unsafe {
        let f = &mut *entry_ptr;
        let saved_active = f.active_ptr;
        let saved_tail = f.tail;
        f.regs_ptr = regs_ptr;
        f.active_ptr = vm_active_ptr;
        f.bytecode = bytecode_ptr;
        f.realm = realm_ptr;
        if needs_cold_env {
            f.tail = cold_env_ptr.cast_const();
        } else if !entry_cells_ptr.is_null() {
            f.tail = entry_cells_ptr.cast::<EntryColdEnv>();
        }
        f.flags = (f.flags & !EXEC_TRANSIENT_FLAGS)
            | EXEC_ENTRY_FRAME
            | EXEC_IN_SEGMENT
            | if is_root { EXEC_IS_ROOT } else { 0 }
            | if needs_cold_env { EXEC_HAS_COLD_ENV } else { 0 };
        (saved_active, saved_tail)
    };
    let active_cold_frame = Cell::new(if needs_cold_env {
        entry_ptr
    } else {
        std::ptr::null_mut()
    });
    let active_cold_saved_tail = Cell::new(saved_tail);

    let brand = Brand::new();
    let window = RegWindow {
        // SAFETY: `regs_ptr` is derived from `storage.registers.as_mut_ptr()` (non-null).
        base: unsafe { NonNull::new_unchecked(regs_ptr) },
        #[cfg(debug_assertions)]
        len: width,
        _marker: PhantomData,
    };
    let ctx = ExecCtx {
        frame_base,
        frame_limit,
        min_return_ptr,
        regs_base,
        regs_end,
        cells_base,
        cells_end,
        cells_next: &cells_next as *const Cell<*mut Option<crate::binding::BindingCell>>,
        aux_base,
        #[cfg(debug_assertions)]
        aux_len,
        scratch_active: scratch_active_ptr,
        interrupt_state: stack_policy.interrupt_state_cell(),
        promoted_ro_count: &promoted_ro_count as *const Cell<u32>,
        owners_root,
        root_env_ptr,
        boundary_ptr,
        cold_env_slot: cold_env_ptr,
        active_cold_frame: &active_cold_frame as *const Cell<*mut ExecFrame>,
        active_cold_saved_tail: &active_cold_saved_tail as *const Cell<*const EntryColdEnv>,
    };
    // SAFETY: `entry_pc < insts_len` was verified above.
    let entry_pc_ptr = unsafe { code_base.add(entry_pc) };
    let active_ref = ActiveRef {
        // SAFETY: `vm_active_ptr` comes from `&mut ActiveFrameCache` (non-null).
        ptr: unsafe { NonNull::new_unchecked(vm_active_ptr) },
        _marker: PhantomData,
    };

    let (exit_pc, exit_tag, exit_inst, end_idx) = if stack_policy.has_generators() {
        super::generator_fast::run_segment_with_generator_flag(
            stack_policy,
            allow_fast_calls,
            &ctx,
            ExecFrameRef::from_ptr(entry_ptr),
            window,
            active_ref,
            Pc(entry_pc_ptr, brand),
            runner,
        )
    } else {
        runner.run(
            &ctx,
            ExecFrameRef::from_ptr(entry_ptr),
            window,
            active_ref,
            Pc(entry_pc_ptr, brand),
        )
    };

    let new_len = end_idx + 1;
    debug_assert!(new_len <= frames_cap);
    if end_idx != entry_idx {
        let new_js_frames =
            (entry_js_frames as isize + (end_idx as isize - entry_idx as isize)) as usize;
        stack_policy.js_frames_cell().set(new_js_frames);
    }

    // Commit Phase-1 frame state strictly BEFORE `set_len` and dropping `scratch_active_slot`.
    // SAFETY: `end_idx < frames_cap` and every slot in `0..new_len` is initialized
    // (either pre-existing on entry or written via `ptr::write` by inline pushes).
    let (still_entry, entry_survived, active_synced) = unsafe {
        // Detach any active `EntryColdEnv` holder FIRST so every frame's `tail`
        // holds its original packed `aux_idx` / `written_ranges_hi` before flush/commit.
        if !active_cold_frame.get().is_null() {
            ctx.detach_active_cold_env();
        }
        let end_ptr = frame_base.add(end_idx);
        let end_flags = (*end_ptr).flags;
        let still = (end_flags & EXEC_ENTRY_FRAME) != 0;
        let survived = if still {
            (*end_ptr).pc = exit_pc as u32;
            (*end_ptr).resume_pc = std::ptr::null();
            true
        } else {
            if (end_flags
                & (CLEAN_SIMPLE
                    | EXEC_STATIC_ACTIVE
                    | EXEC_ENTRY_FRAME
                    | HAS_AUX
                    | EXEC_HAS_COLD_ENV))
                == CLEAN_SIMPLE
            {
                let mask = (*(*end_ptr).active_ptr).local_init_mask as u32;
                if (end_flags & HAS_INLINE_CELLS) != 0 {
                    let prefix3 = &mut *(*end_ptr).regs_ptr.sub(PREFIX).add(3);
                    let cell_base = unpack_inline_cell_base(prefix3);
                    *prefix3 = pack_inline_cell_prefix3(cell_base, mask);
                } else {
                    (*end_ptr).set_aux_or_written(mask);
                }
                (*end_ptr).active_ptr = std::ptr::null_mut();
            } else if (end_flags & (HAS_AUX | EXEC_ENTRY_FRAME | EXEC_HAS_COLD_ENV)) == HAS_AUX {
                flush_cold_active_cold(end_ptr, aux_base);
                (*end_ptr).active_ptr = std::ptr::null_mut();
            }
            commit_switched_frames_cold(frame_base, regs_base, boundary_depth, end_idx, exit_pc);
            entry_idx < new_len && ((*entry_ptr).flags & EXEC_ENTRY_FRAME) != 0
        };
        if survived {
            let ef = &mut *entry_ptr;
            ef.flags &= !EXEC_TRANSIENT_FLAGS;
            ef.active_ptr = saved_active_ptr;
            if (ef.flags & HAS_INLINE_CELLS) != 0 {
                ef.tail = saved_tail;
            }
        }
        let synced = !still
            && promoted_ro_count.get() == 0
            && (end_flags & EXEC_STATIC_ACTIVE) != 0
            && (!survived || (promoted_mode == 0 && (entry_flags & EXEC_STATIC_ACTIVE) != 0));
        if synced {
            let mut act = *(*end_ptr).active_ptr;
            if (end_flags & (READONLY_UPVALUES | DIRECT_MUTABLE_UPVALUES)) != 0
                && let Some(func) = exec_frame_callee_fn(ExecFramePtr::from_ptr(end_ptr))
                && func.realm_upvalue_slots != 0
                && let Some(tpl) = (&*(*end_ptr).bytecode).frame_template()
            {
                act.realm_binding_slots = func.realm_upvalue_slots & tpl.received_upvalue_mask;
            }
            *vm_active = act;
        }
        (still, survived, synced)
    };

    // All Phase-1 handles are now dead. Commit `storage.frames` length and
    // `storage.cell_top` (Invariant B7).
    // SAFETY: `new_len <= frames_cap`, `ExecFrame: Copy`, `0..new_len` are initialized,
    // and `cells_next` lies within `storage.cells[..cells_total_len]`.
    unsafe {
        storage.frames.set_len(new_len);
        storage.cell_top = cells_next.get().offset_from(cells_base) as usize;
    }

    // Invariant B7 post-condition checks: zero Vec reallocation inside Phase 1
    // and zero leaked transient flags past Phase-1 exit.
    debug_assert_eq!(
        storage.frames.as_mut_ptr(),
        frame_base,
        "storage.frames reallocated during fast segment"
    );
    debug_assert_eq!(
        storage.frames.capacity(),
        frames_cap,
        "storage.frames capacity changed during fast segment"
    );
    debug_assert_eq!(
        storage.registers.as_mut_ptr(),
        regs_base,
        "storage.registers reallocated during fast segment"
    );
    debug_assert_eq!(
        storage.registers.len(),
        regs_total_len,
        "storage.registers length changed during fast segment"
    );
    debug_assert_eq!(
        storage.cells.as_mut_ptr(),
        cells_base,
        "storage.cells reallocated during fast segment"
    );
    debug_assert_eq!(
        storage.cells.len(),
        cells_total_len,
        "storage.cells length changed during fast segment"
    );
    // Every frame this segment pushed, and the callers it may have returned
    // into; checking the whole stack would make deep recursion quadratic.
    debug_assert!(
        storage.frames[entry_idx.min(end_idx).saturating_sub(64)..]
            .iter()
            .all(|f| (f.flags & EXEC_TRANSIENT_FLAGS) == 0),
        "Phase-1 transient ExecFrame flags leaked past segment exit"
    );

    if promoted_ro_count.get() != 0 {
        demote_promoted_ro_frames(
            storage,
            if promoted_mode == PROMO_RO_UPVALUES && entry_survived {
                Some(entry_idx)
            } else {
                None
            },
            exit_tag,
            exit_pc,
        );
    }

    SegmentOutcome {
        pc: exit_pc,
        tag: exit_tag,
        inst: exit_inst,
        end_idx,
        still_entry,
        entry_survived,
        active_synced,
    }
}
