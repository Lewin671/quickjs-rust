//! Scoped `StackPolicy`-hosted fast-call flag and lean generator-segment entry
//! inside `vm::unchecked`, ported onto unified [`ExecFrame`] on `storage.frames`.
//!
//! Keeps `ctx` out of `try_inline_general_op`'s signature in `run_frame_dispatch`
//! (preventing LLVM's x86_64 register allocator from promoting `ctx` into `%r15`
//! and evicting the NaN-boxing tag constant `0xFFFE_0000_0000_0000` in hot
//! loops), keeps `&ExecCtx` completely unescaped and `Freeze` for LLVM
//! `readonly`/argument promotion, avoids thread-local storage (`tlv_get_addr`),
//! and skips flag install/restore when the `RuntimeGroup` has never created a
//! generator.

use std::cell::Cell;
use std::marker::PhantomData;
use std::ptr::NonNull;

use super::exec_frame::{
    ActiveRef, ExecCtx, ExecFrameRef, FastSegmentRunner, SegmentOutcome, flush_cold_active_cold,
};
use super::exec_frame_entry::{
    MIN_CELL_HEADROOM, MIN_FRAME_HEADROOM, MIN_REG_HEADROOM, commit_switched_frames_cold,
    demote_promoted_ro_frames, reserve_fast_headroom,
};
use super::{Brand, Pc, RegWindow, SegmentTag};
use crate::bytecode::frame_bank::{
    CLEAN_SIMPLE, EXEC_ENTRY_FRAME, EXEC_HAS_COLD_ENV, EXEC_IN_SEGMENT, EXEC_IS_ROOT,
    EXEC_STATIC_ACTIVE, EXEC_TRANSIENT_FLAGS, EntryColdEnv, FrameStorage, HAS_AUX,
    HAS_INLINE_CELLS, PREFIX, pack_inline_cell_prefix3, unpack_inline_cell_base,
};
use crate::bytecode::ir::Bytecode;
use crate::bytecode::reg_code::{RegInst, RegOp};
use crate::bytecode::vm::ActiveFrameCache;
use crate::context::ActivationContext;
use crate::function::Realm;
use crate::stack_policy::StackPolicy;

pub(super) struct ActiveFastCtxGuard<'c> {
    cell: Option<&'c Cell<bool>>,
    prev: bool,
}

impl<'c> ActiveFastCtxGuard<'c> {
    #[inline(always)]
    pub(super) fn install_if_needed(policy: &'c StackPolicy, allow_fast_calls: bool) -> Self {
        if policy.has_generators() {
            let cell = policy.active_fast_calls_cell();
            let prev = cell.replace(allow_fast_calls);
            Self {
                cell: Some(cell),
                prev,
            }
        } else {
            Self {
                cell: None,
                prev: false,
            }
        }
    }
}

impl Drop for ActiveFastCtxGuard<'_> {
    #[inline(always)]
    fn drop(&mut self) {
        if let Some(cell) = self.cell {
            cell.set(self.prev);
        }
    }
}

/// Out-of-line wrapper invoked by `enter_fast_segment` only after the first
/// generator activation has been prepared in this `RuntimeGroup`, keeping the
/// hot non-generator segment entry completely free of stack spills and
/// post-call guard restores while staying `-O3` optimized when generators exist.
#[inline(never)]
#[allow(clippy::too_many_arguments)]
pub(super) fn run_segment_with_generator_flag<'s, 'r, 'c, T>(
    policy: &'c StackPolicy,
    allow_fast_calls: bool,
    ctx: &ExecCtx<'c>,
    frame: ExecFrameRef<'s, 'c>,
    window: RegWindow<'s, 'r>,
    active: ActiveRef<'s, 'c>,
    entry_pc: Pc<'s>,
    runner: T,
) -> T::Output
where
    T: FastSegmentRunner<'r, 'c>,
{
    let _guard = ActiveFastCtxGuard::install_if_needed(policy, allow_fast_calls);
    runner.run(ctx, frame, window, active, entry_pc)
}

/// Lean fast-segment entry for resuming a suspended plain generator directly
/// from `try_fast_resume_generator_next` on the generator's own `FrameStorage`.
/// Returns `None` if no fast segment is active, fast calls are disabled, an
/// interrupt is pending, or the JS frame depth limit is reached.
///
/// When `warm_fast_frame` is `true`, the caller proves that `storage.frames[0]`
/// already carries valid `bytecode`/`realm` pointers and pre-reserved headroom
/// from a prior fast-segment yield of the exact same `SuspendedActivationData`
/// without any intervening slow-path attach or buffer reallocation.
#[inline(always)]
pub(in crate::bytecode::vm) fn resume_fast_generator_segment<
    'r,
    T: FastSegmentRunner<'r, 'r, Output = (usize, SegmentTag, RegInst, usize)>,
>(
    storage: &'r mut FrameStorage,
    vm_active: &'r mut ActiveFrameCache,
    root_env: &'r ActivationContext,
    warm_fast_frame: bool,
    runner: T,
) -> Option<SegmentOutcome> {
    let policy = root_env.realm().group().stack_policy();
    let interrupt_state = policy.interrupt_state_cell();
    if !policy.active_fast_calls_cell().get() || interrupt_state.get() != 0 {
        return None;
    }
    let js_frames = policy.js_frames_cell();
    let max_js_frames = policy.max_js_frames();
    let prev_js_frames = js_frames.get();
    if prev_js_frames >= max_js_frames || policy.is_native_stack_exhausted() {
        return None;
    }

    let (base, width, entry_pc) = {
        let f0 = &storage.frames[0];
        (f0.base as usize, usize::from(f0.width), f0.pc as usize)
    };
    debug_assert!(base >= PREFIX && base + width <= storage.registers.len());

    let (bytecode_ptr, realm_ptr, code_base, insts_len) = if warm_fast_frame {
        let f0 = &storage.frames[0];
        let bc_ptr = f0.bytecode;
        let rl_ptr = f0.realm;
        debug_assert!(!bc_ptr.is_null() && !rl_ptr.is_null());
        debug_assert!(storage.frames.capacity() >= MIN_FRAME_HEADROOM);
        debug_assert!(storage.registers.len() >= base + width);
        // SAFETY: `warm_fast_frame` guarantees `f0.bytecode` is rooted by `aux.program`.
        let verified = unsafe { &(&*bc_ptr).reg_code.insts };
        if entry_pc >= verified.len() {
            return Some(SegmentOutcome {
                pc: entry_pc,
                tag: SegmentTag::OutOfBounds,
                inst: RegInst::new(RegOp::Unreachable),
                end_idx: 0,
                still_entry: true,
                entry_survived: true,
                active_synced: false,
            });
        }
        (bc_ptr, rl_ptr, verified.as_ptr(), verified.len())
    } else {
        storage.sync_unflagged_owners();
        let bytecode = storage.frame_program(0)?;
        let verified = &bytecode.reg_code.insts;
        let insts_len = verified.len();
        let num_regs = usize::from(verified.num_registers);
        if entry_pc >= insts_len || width < num_regs {
            return Some(SegmentOutcome {
                pc: entry_pc,
                tag: SegmentTag::OutOfBounds,
                inst: RegInst::new(RegOp::Unreachable),
                end_idx: 0,
                still_entry: true,
                entry_survived: true,
                active_synced: false,
            });
        }
        let bc_ptr = bytecode as *const Bytecode;
        let rl_ptr = root_env.realm() as *const Realm;
        let code_base = verified.as_ptr();
        let top_end = base + width;
        if storage.frames.capacity() - storage.frames.len() < MIN_FRAME_HEADROOM
            || storage.registers.len() - top_end < MIN_REG_HEADROOM
            || storage.cells.len() - storage.cell_top < MIN_CELL_HEADROOM
        {
            reserve_fast_headroom(storage, top_end);
        }
        (bc_ptr, rl_ptr, code_base, insts_len)
    };
    let _ = insts_len;

    let frames_cap = storage.frames.capacity();
    let frame_base = storage.frames.as_mut_ptr();
    let regs_total_len = storage.registers.len();
    let regs_base = storage.registers.as_mut_ptr();
    let cells_total_len = storage.cells.len();
    let cells_base = storage.cells.as_mut_ptr();
    #[cfg(debug_assertions)]
    let aux_len = storage.aux.len();
    let aux_base = storage.aux.as_mut_ptr();
    let owners_root = storage
        .owners
        .get_mut()
        .map_or(std::ptr::null_mut(), |b| std::ptr::from_mut(&mut **b));
    let root_env_ptr = root_env as *const ActivationContext;

    // Derive `cold_ptr` and `owner_ptr` from `aux_base`/`owners_root` so
    // `EntryColdEnv` and non-entry accesses share identical provenance under Miri.
    // SAFETY: `frame_base` points to live `storage.frames[0]`, `aux_base` covers
    // `storage.aux`, and `owners_root` (when non-null) is the live `OwnerChunk` list.
    let (cold_ptr, owner_ptr) = unsafe {
        let aux_idx = (*frame_base).aux_idx();
        let cold_ptr = if aux_idx != crate::bytecode::frame_bank::NO_AUX {
            #[cfg(debug_assertions)]
            debug_assert!((aux_idx as usize) < aux_len);
            (*aux_base.add(aux_idx as usize))
                .as_ref()
                .and_then(|a| a.cold.as_deref())
                .map_or(std::ptr::null(), std::ptr::from_ref)
        } else {
            std::ptr::null()
        };
        let owner_ptr = if !owners_root.is_null() {
            (*owners_root).get_entry_ptr(0)
        } else {
            std::ptr::null()
        };
        (cold_ptr, owner_ptr)
    };
    let mut cold_env_slot = EntryColdEnv {
        cold: cold_ptr,
        promoted: std::ptr::null(),
        owner: owner_ptr,
        root_env: root_env_ptr,
        cells_ptr: std::ptr::null(),
    };
    let cold_env_ptr: *mut EntryColdEnv = &mut cold_env_slot;

    let entry_js_frames = prev_js_frames + 1;
    let limit_idx = 1_usize
        .saturating_add(max_js_frames.saturating_sub(entry_js_frames))
        .min(frames_cap);
    // SAFETY: `frames_cap >= 1`, `base + width <= regs_total_len`, `entry_pc < insts_len`.
    let (frame_limit, regs_ptr, regs_end, cells_end, cells_next_init, entry_pc_ptr) = unsafe {
        (
            frame_base.add(limit_idx),
            regs_base.add(base),
            regs_base.add(regs_total_len),
            cells_base.add(cells_total_len),
            cells_base.add(storage.cell_top),
            code_base.add(entry_pc),
        )
    };
    let cells_next = Cell::new(cells_next_init);

    let vm_active_ptr = vm_active as *mut ActiveFrameCache;
    let mut scratch_active_slot = std::mem::MaybeUninit::<ActiveFrameCache>::uninit();
    let scratch_active_ptr = scratch_active_slot.as_mut_ptr();
    let promoted_ro_count = Cell::new(0_u32);

    // SAFETY: `frame_base` points to the live initialized `storage.frames[0]`.
    let (saved_active_ptr, saved_tail) = unsafe {
        let f0 = &mut *frame_base;
        let saved_active = f0.active_ptr;
        let saved_tail = f0.tail;
        f0.regs_ptr = regs_ptr;
        f0.active_ptr = vm_active_ptr;
        f0.bytecode = bytecode_ptr;
        f0.realm = realm_ptr;
        f0.tail = cold_env_ptr.cast_const();
        f0.flags = (f0.flags & !EXEC_TRANSIENT_FLAGS)
            | EXEC_ENTRY_FRAME
            | EXEC_IN_SEGMENT
            | EXEC_IS_ROOT
            | EXEC_HAS_COLD_ENV;
        (saved_active, saved_tail)
    };
    let active_cold_frame = Cell::new(frame_base);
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
        min_return_ptr: frame_base,
        regs_base,
        regs_end,
        cells_base,
        cells_end,
        cells_next: &cells_next as *const Cell<*mut Option<crate::binding::BindingCell>>,
        aux_base,
        #[cfg(debug_assertions)]
        aux_len,
        scratch_active: scratch_active_ptr,
        interrupt_state,
        promoted_ro_count: &promoted_ro_count as *const Cell<u32>,
        owners_root,
        root_env_ptr,
        boundary_ptr: frame_base,
        cold_env_slot: cold_env_ptr,
        active_cold_frame: &active_cold_frame
            as *const Cell<*mut crate::bytecode::frame_bank::ExecFrame>,
        active_cold_saved_tail: &active_cold_saved_tail as *const Cell<*const EntryColdEnv>,
    };

    struct ResetGuard<'a> {
        js_frames: &'a Cell<usize>,
        prev_js_frames: usize,
    }
    impl Drop for ResetGuard<'_> {
        #[inline(always)]
        fn drop(&mut self) {
            self.js_frames.set(self.prev_js_frames);
        }
    }
    js_frames.set(prev_js_frames + 1);
    let _reset = ResetGuard {
        js_frames,
        prev_js_frames,
    };

    let (exit_pc, exit_tag, exit_inst, end_idx) = runner.run(
        &ctx,
        ExecFrameRef::from_ptr(frame_base),
        window,
        ActiveRef {
            // SAFETY: `vm_active_ptr` comes from `&mut ActiveFrameCache` (non-null).
            ptr: unsafe { NonNull::new_unchecked(vm_active_ptr) },
            _marker: PhantomData,
        },
        Pc(entry_pc_ptr, brand),
    );
    drop(_reset);

    let new_len = end_idx + 1;
    debug_assert!(new_len <= frames_cap);

    // SAFETY: `end_idx < frames_cap` and `0..new_len` are initialized.
    unsafe {
        if !active_cold_frame.get().is_null() {
            ctx.detach_active_cold_env();
        }
        let end_ptr = frame_base.add(end_idx);
        let end_flags = (*end_ptr).flags;
        if end_idx == 0 {
            (*end_ptr).pc = exit_pc as u32;
            (*end_ptr).resume_pc = std::ptr::null();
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
            commit_switched_frames_cold(frame_base, regs_base, 0, end_idx, exit_pc);
        }
        let f0 = &mut *frame_base;
        f0.flags &= !EXEC_TRANSIENT_FLAGS;
        f0.active_ptr = saved_active_ptr;
    }

    // SAFETY: `new_len <= frames_cap`, `ExecFrame: Copy`, `0..new_len` are initialized,
    // and `cells_next` lies within `storage.cells[..cells_total_len]`.
    unsafe {
        storage.frames.set_len(new_len);
        storage.cell_top = cells_next.get().offset_from(cells_base) as usize;
    }

    if promoted_ro_count.get() != 0 {
        demote_promoted_ro_frames(storage, None, exit_tag == SegmentTag::Miss);
    }

    debug_assert!(
        storage
            .frames
            .iter()
            .all(|f| (f.flags & EXEC_TRANSIENT_FLAGS) == 0)
    );

    Some(SegmentOutcome {
        pc: exit_pc,
        tag: exit_tag,
        inst: exit_inst,
        end_idx,
        still_entry: end_idx == 0,
        entry_survived: true,
        active_synced: false,
    })
}
