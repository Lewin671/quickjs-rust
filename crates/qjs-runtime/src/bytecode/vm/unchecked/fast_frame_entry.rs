//! Segment-entry proof boundary for `Vm::dispatch` inside `vm::unchecked`.
//!
//! Initializes depth-0 `FastFrame` on `storage.fast_frames`, proves buffer
//! stability across the segment (Invariant 7), and routes through the cold
//! generator flag wrapper only when the `RuntimeGroup` has created at least
//! one generator.

use std::marker::PhantomData;
use std::ptr::NonNull;

use super::fast_frame::{
    ActiveRef, FAST_DEPTH_ZERO, FAST_IS_ROOT, FAST_OWNED_ACTIVE, FAST_PROMOTED_GUARD, FastCtx,
    FastFrame, FastSegmentRunner, FrameRef,
};
use super::{Brand, Pc, RegWindow, SegmentTag};
use crate::Value;
use crate::bytecode::frame_bank::{FrameHeader, FrameStorage, PREFIX};
use crate::bytecode::ir::Bytecode;
use crate::bytecode::reg_code::{RegInst, RegOp};
use crate::bytecode::vm::ActiveFrameCache;
use crate::bytecode::vm::frame_access::resolve_frame_bytecode_and_realm;
use crate::context::{ActivationContext, Realm};

#[cold]
#[inline(never)]
fn ensure_fast_buffers(storage: &mut FrameStorage, min_fast_frames: usize) {
    if storage.fast_frames.len() < min_fast_frames {
        storage
            .fast_frames
            .resize(min_fast_frames, FastFrame::zeroed());
    }
    let fast_frames_len = storage.fast_frames.len();
    if storage.fast_actives.len() < fast_frames_len {
        storage
            .fast_actives
            .resize(fast_frames_len, ActiveFrameCache::default());
    }
}

/// Single segment-entry proof boundary for `Vm::dispatch`, initializing depth-0
/// `FastFrame` on `storage.fast_frames` and proving buffer stability across the
/// segment (Invariant 7).
#[allow(clippy::too_many_arguments)]
#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
pub(in crate::bytecode::vm) fn enter_fast_segment<
    'r,
    'c,
    T: FastSegmentRunner<'r, 'c, Output = (usize, SegmentTag, RegInst, usize)>,
>(
    storage: &'r mut FrameStorage,
    top_idx: usize,
    vm_active: &'r mut ActiveFrameCache,
    root_bytecode: Option<&'c Bytecode>,
    root_env: Option<&'c ActivationContext>,
    is_root: bool,
    stack_policy: &'c crate::stack_policy::StackPolicy,
    allow_fast_calls: bool,
    has_promoted: bool,
    runner: T,
) -> (usize, SegmentTag, RegInst, usize) {
    let header_ref = &storage.frames[top_idx];
    let base = header_ref.service.base as usize;
    let width = header_ref.width as usize;
    let entry_pc = header_ref.pc as usize;
    let header_flags = header_ref.flags;
    let header_argc = header_ref.argc;
    let header_dst = header_ref.dst as u16;
    let header_ptr = header_ref as *const FrameHeader;

    let regs_total_len = storage.registers.len();
    let regs_storage_ptr = storage.registers.as_mut_ptr();
    debug_assert!(base >= PREFIX && base + width <= regs_total_len);
    // SAFETY: `base >= PREFIX` and `base + width <= regs_total_len` are
    // `FrameStorage` invariants for every active frame.
    let (prefix_ptr, regs_ptr, regs_end) = unsafe {
        (
            regs_storage_ptr.add(base - PREFIX) as *const Value,
            regs_storage_ptr.add(base),
            regs_storage_ptr.add(regs_total_len),
        )
    };
    let (bytecode_ptr, realm_ptr, code_base, insts_len, num_regs) = {
        // SAFETY: `prefix_ptr` is valid for `PREFIX` immutable elements in `storage.registers`.
        let prefix = unsafe { std::slice::from_raw_parts(prefix_ptr, PREFIX) };
        // SAFETY: `header_ptr` points to the live `storage.frames[top_idx]` while `frames` is unmodified.
        let header = unsafe { &*header_ptr };
        let (bytecode, realm) =
            resolve_frame_bytecode_and_realm(is_root, root_bytecode, root_env, prefix, header);
        let verified = &bytecode.reg_code.insts;
        (
            bytecode as *const Bytecode,
            realm as *const Realm,
            verified.as_ptr(),
            verified.len(),
            usize::from(verified.num_registers),
        )
    };
    if entry_pc >= insts_len || width < num_regs {
        return (
            entry_pc,
            SegmentTag::OutOfBounds,
            RegInst::new(RegOp::Unreachable),
            0,
        );
    }

    // Invariant 7: Any `fast_frames` / `fast_actives` sizing happens strictly
    // BEFORE minting any `FrameRef`, and never inside `runner.run`.
    // 32 entries (~7.4 KiB for both buffers) stays well inside `StackPool`'s
    // 16 KiB retention budget while doubling cleanly up to 512 on deep chains.
    let min_fast_frames = if allow_fast_calls { 32 } else { 1 };
    if storage.fast_frames.len() < min_fast_frames
        || storage.fast_actives.len() < storage.fast_frames.len()
    {
        ensure_fast_buffers(storage, min_fast_frames);
    }
    let fast_frames_len = storage.fast_frames.len();
    let fast_actives_len = storage.fast_actives.len();
    let frame_base = storage.fast_frames.as_mut_ptr();
    let fast_actives_base = storage.fast_actives.as_mut_ptr();
    // SAFETY: `fast_frames_len >= min_fast_frames >= 1`.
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
            root_env: root_env.map_or(std::ptr::null(), |e| e as *const ActivationContext),
            callee_val_ptr: if is_root {
                std::ptr::null()
            } else {
                prefix_ptr
            },
            regs_base_idx: base as u32,
            callee_source_slot: 0,
            header_flags,
            argc: header_argc,
            written_ranges: [(0, 0), (0, 0)],
            width: width as u16,
            dst: header_dst,
            written_range_count: 0,
            fast_flags: FAST_OWNED_ACTIVE
                | FAST_DEPTH_ZERO
                | if is_root { FAST_IS_ROOT } else { 0 }
                | if has_promoted { FAST_PROMOTED_GUARD } else { 0 },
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
    let ctx = FastCtx {
        frame_base,
        frame_limit,
        fast_actives_base,
        regs_end,
        js_frames: stack_policy.js_frames_cell(),
        max_js_frames: stack_policy.max_js_frames(),
        interrupt_state: stack_policy.interrupt_state_cell(),
        allow_fast_calls,
    };
    // SAFETY: `entry_pc < insts_len` was verified above.
    let entry_ptr = unsafe { code_base.add(entry_pc) };
    let active_ref = ActiveRef {
        // SAFETY: `vm_active_ptr` comes from `&mut ActiveFrameCache` (non-null).
        ptr: unsafe { NonNull::new_unchecked(vm_active_ptr) },
        _marker: PhantomData,
    };
    let out = if stack_policy.has_generators() {
        super::generator_fast::run_segment_with_generator_flag(
            stack_policy,
            allow_fast_calls,
            &ctx,
            FrameRef::from_ptr(frame_base),
            window,
            active_ref,
            Pc(entry_ptr, brand),
            runner,
        )
    } else {
        runner.run(
            &ctx,
            FrameRef::from_ptr(frame_base),
            window,
            active_ref,
            Pc(entry_ptr, brand),
        )
    };
    // Invariant 7: none of `storage.fast_frames`, `storage.fast_actives`, or
    // `storage.registers` may grow or reallocate while `FrameRef` / `RegWindow` are live.
    debug_assert_eq!(
        storage.fast_frames.as_mut_ptr(),
        frame_base,
        "storage.fast_frames reallocated during fast segment"
    );
    debug_assert_eq!(
        storage.fast_frames.len(),
        fast_frames_len,
        "storage.fast_frames length changed during fast segment"
    );
    debug_assert_eq!(
        storage.fast_actives.as_mut_ptr(),
        fast_actives_base,
        "storage.fast_actives reallocated during fast segment"
    );
    debug_assert_eq!(
        storage.fast_actives.len(),
        fast_actives_len,
        "storage.fast_actives length changed during fast segment"
    );
    debug_assert_eq!(
        storage.registers.as_mut_ptr(),
        regs_storage_ptr,
        "storage.registers reallocated during fast segment"
    );
    debug_assert_eq!(
        storage.registers.len(),
        regs_total_len,
        "storage.registers length changed during fast segment"
    );
    out
}
