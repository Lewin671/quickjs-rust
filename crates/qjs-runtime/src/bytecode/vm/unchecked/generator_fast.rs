//! Scoped `StackPolicy`-hosted fast-call flag and lean generator-segment entry
//! inside `vm::unchecked`.
//!
//! Keeps `ctx` out of `try_inline_general_op`'s signature in `run_frame_dispatch`
//! (preventing LLVM's x86_64 register allocator from promoting `ctx` into `%r15`
//! and evicting the NaN-boxing tag constant `0xFFFE_0000_0000_0000` in hot
//! loops), keeps `&FastCtx` completely unescaped and `Freeze` for LLVM
//! `readonly`/argument promotion, avoids thread-local storage (`tlv_get_addr`),
//! and skips flag install/restore when the `RuntimeGroup` has never created a
//! generator.

use std::cell::Cell;
use std::marker::PhantomData;
use std::ptr::NonNull;

use super::fast_frame::{
    ActiveRef, FAST_DEPTH_ZERO, FAST_IS_ROOT, FAST_OWNED_ACTIVE, FastCtx, FastFrame,
    FastSegmentRunner, FrameRef,
};
use super::{Brand, Pc, RegWindow, SegmentTag};
use crate::bytecode::frame_bank::{FrameHeader, FrameStorage, PREFIX};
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

/// Cold wrapper invoked by `enter_fast_segment` only after the first generator
/// activation has been prepared in this `RuntimeGroup`, keeping the hot
/// non-generator segment entry completely free of stack spills and post-call
/// guard restores.
#[cold]
#[inline(never)]
#[allow(clippy::too_many_arguments)]
pub(super) fn run_segment_with_generator_flag<'s, 'r, 'c, T>(
    policy: &'c StackPolicy,
    allow_fast_calls: bool,
    ctx: &FastCtx<'c>,
    frame: FrameRef<'s, 'c>,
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

#[cold]
#[inline(never)]
fn ensure_generator_fast_buffers(storage: &mut FrameStorage) {
    if storage.fast_frames.len() < 32 {
        storage.fast_frames.resize(32, FastFrame::zeroed());
    }
    let len = storage.fast_frames.len();
    if storage.fast_actives.len() < len {
        storage
            .fast_actives
            .resize(len, ActiveFrameCache::default());
    }
}

/// Lean fast-segment entry for resuming a suspended plain generator directly
/// from `try_fast_resume_generator_next` using the enclosing segment's active
/// `FastCtx`. Returns `None` if no fast segment is active, fast calls are
/// disabled, an interrupt is pending, or the JS frame depth limit is reached.
///
/// When `warm_fast_frame` is `true`, the caller proves that
/// `storage.fast_frames[0]` and `storage.fast_actives` were already prepared
/// by a prior fast-segment yield of the exact same `SuspendedActivationData`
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
) -> Option<(usize, SegmentTag, RegInst, usize)> {
    let policy = root_env.realm().group().stack_policy();
    let interrupt_state = policy.interrupt_state_cell();
    if !policy.active_fast_calls_cell().get() || interrupt_state.get() != 0 {
        return None;
    }
    let js_frames = policy.js_frames_cell();
    let max_js_frames = policy.max_js_frames();
    let prev_js_frames = js_frames.get();
    if prev_js_frames >= max_js_frames {
        return None;
    }

    let (frame_base, frame_limit, fast_actives_base, regs_end, window, entry_ptr, brand) =
        if warm_fast_frame {
            let header_ref = &storage.frames[0];
            let entry_pc = header_ref.pc as usize;
            let frame_base = storage.fast_frames.as_mut_ptr();
            let fast_frames_len = storage.fast_frames.len();
            let fast_actives_base = storage.fast_actives.as_mut_ptr();
            let regs_storage_ptr = storage.registers.as_mut_ptr();
            let regs_total_len = storage.registers.len();
            // SAFETY: `warm_fast_frame` guarantees `fast_frames[0]` was initialized
            // for this exact `Box<SuspendedActivationData>` with no intervening
            // reallocation or slow-path attach.
            let (regs_ptr, code_base, insts_len, _width) = unsafe {
                let f0 = &*frame_base;
                debug_assert_eq!(
                    f0.regs_ptr,
                    regs_storage_ptr.add(header_ref.service.base as usize)
                );
                debug_assert_eq!(f0.active_ptr, vm_active as *mut ActiveFrameCache);
                debug_assert_eq!(f0.header, header_ref as *const FrameHeader);
                debug_assert_eq!(f0.root_env, root_env as *const ActivationContext);
                debug_assert!(
                    fast_frames_len >= 32 && storage.fast_actives.len() >= fast_frames_len
                );
                let verified = &(*f0.bytecode).reg_code.insts;
                (
                    f0.regs_ptr,
                    verified.as_ptr(),
                    verified.len(),
                    usize::from(f0.width),
                )
            };
            if entry_pc >= insts_len {
                return Some((
                    entry_pc,
                    SegmentTag::OutOfBounds,
                    RegInst::new(RegOp::Unreachable),
                    0,
                ));
            }
            let brand = Brand::new();
            // SAFETY: `fast_frames_len >= 32`, `regs_total_len` is live, `entry_pc < insts_len`.
            unsafe {
                (
                    frame_base,
                    frame_base.add(fast_frames_len - 1),
                    fast_actives_base,
                    regs_storage_ptr.add(regs_total_len),
                    RegWindow {
                        base: NonNull::new_unchecked(regs_ptr),
                        #[cfg(debug_assertions)]
                        len: _width,
                        _marker: PhantomData,
                    },
                    code_base.add(entry_pc),
                    brand,
                )
            }
        } else {
            let header_ref = &storage.frames[0];
            let bytecode = header_ref.program.as_deref()?;
            let base = header_ref.service.base as usize;
            let width = header_ref.width as usize;
            let entry_pc = header_ref.pc as usize;
            let header_flags = header_ref.flags;
            let argc = header_ref.argc;
            let dst = header_ref.dst as u16;
            let header_ptr = header_ref as *const FrameHeader;

            let verified = &bytecode.reg_code.insts;
            let insts_len = verified.len();
            let num_regs = usize::from(verified.num_registers);
            if entry_pc >= insts_len || width < num_regs {
                return Some((
                    entry_pc,
                    SegmentTag::OutOfBounds,
                    RegInst::new(RegOp::Unreachable),
                    0,
                ));
            }

            let bytecode_ptr = bytecode as *const Bytecode;
            let realm_ptr = root_env.realm() as *const Realm;
            let code_base = verified.as_ptr();
            let regs_total_len = storage.registers.len();
            let regs_storage_ptr = storage.registers.as_mut_ptr();
            debug_assert!(base >= PREFIX && base + width <= regs_total_len);
            // SAFETY: `base >= PREFIX` and `base + width <= regs_total_len` are
            // `FrameStorage` invariants for every active frame.
            let (regs_ptr, regs_end) = unsafe {
                (
                    regs_storage_ptr.add(base),
                    regs_storage_ptr.add(regs_total_len),
                )
            };

            if storage.fast_frames.len() < 32
                || storage.fast_actives.len() < storage.fast_frames.len()
            {
                ensure_generator_fast_buffers(storage);
            }
            let fast_frames_len = storage.fast_frames.len();
            let frame_base = storage.fast_frames.as_mut_ptr();
            let fast_actives_base = storage.fast_actives.as_mut_ptr();
            // SAFETY: `fast_frames_len >= 32 >= 1`.
            let frame_limit = unsafe { frame_base.add(fast_frames_len - 1) };
            let vm_active_ptr = vm_active as *mut ActiveFrameCache;

            // SAFETY: `frame_base` points to `storage.fast_frames[0]`.
            unsafe {
                *frame_base = FastFrame {
                    regs_ptr,
                    active_ptr: vm_active_ptr,
                    resume_pc: std::ptr::null(),
                    bytecode: bytecode_ptr,
                    realm: realm_ptr,
                    header: header_ptr,
                    root_env: root_env as *const ActivationContext,
                    callee_val_ptr: std::ptr::null(),
                    regs_base_idx: base as u32,
                    callee_source_slot: 0,
                    header_flags,
                    argc,
                    written_ranges: [(0, 0), (0, 0)],
                    width: width as u16,
                    dst,
                    written_range_count: 0,
                    fast_flags: FAST_OWNED_ACTIVE | FAST_DEPTH_ZERO | FAST_IS_ROOT,
                };
            }

            let brand = Brand::new();
            let window = RegWindow {
                // SAFETY: `regs_ptr` is derived from `storage.registers.as_mut_ptr()` (non-null).
                base: unsafe { NonNull::new_unchecked(regs_ptr) },
                #[cfg(debug_assertions)]
                len: width,
                _marker: PhantomData,
            };
            // SAFETY: `entry_pc < insts_len` was verified above.
            let entry_ptr = unsafe { code_base.add(entry_pc) };
            (
                frame_base,
                frame_limit,
                fast_actives_base,
                regs_end,
                window,
                entry_ptr,
                brand,
            )
        };

    let ctx = FastCtx {
        frame_base,
        frame_limit,
        fast_actives_base,
        regs_end,
        js_frames,
        max_js_frames,
        interrupt_state,
        allow_fast_calls: true,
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
    let vm_active_ptr = vm_active as *mut ActiveFrameCache;
    let out = runner.run(
        &ctx,
        FrameRef::from_ptr(frame_base),
        window,
        ActiveRef {
            // SAFETY: `vm_active_ptr` comes from `&mut ActiveFrameCache` (non-null).
            ptr: unsafe { NonNull::new_unchecked(vm_active_ptr) },
            _marker: PhantomData,
        },
        Pc(entry_ptr, brand),
    );
    drop(_reset);
    Some(out)
}
