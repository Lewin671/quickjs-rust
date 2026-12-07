//! Compact in-dispatch fast-frame stack (`FastFrame`), branded handles
//! (`FrameRef`, `ActiveRef`, `ActiveAccess`, `FastCtx`), segment entry
//! (`enter_fast_segment`), and cold lazy `FrameHeader` materialization
//! (`materialize_fast_frames`).
//!
//! This child module inherits `#[allow(unsafe_code)]` from `unchecked` and
//! exposes only safe branded APIs to `vm.rs`, `inline_data.rs`, and
//! `inline_props.rs`. Soundness rests on seven structural invariants:
//!
//! 1. **Disjoint aliasing (`ActiveAccess`)**: `ActiveAccess::Unique` is handed
//!    out only for depth-0 `vm_active` (exclusively borrowed by
//!    `enter_fast_segment`); immutable `&DirectLeafTemplate::clean_active` is
//!    strictly `ActiveAccess::Shared`.
//! 2. **Monotonic non-overlapping register windows & provenance**: every
//!    `FastFrame::regs_ptr` is derived from `storage.registers.as_mut_ptr()`,
//!    monotonically increases by `cur.width + PREFIX`, and is verified
//!    `callee_regs_ptr + callee_width <= regs_end` before any write.
//! 3. **Borrowed callee liveness (`FAST_BORROWED_CALLEE`)**: `callee_val_ptr`
//!    points to an authoritative initialized local in the caller's window
//!    (`< callee_regs_ptr`); `materialize_fast_frames` clones borrowed callees
//!    into `prefix[0]` before any unwind, GC, or caller mutation.
//! 4. **Live code/realm/domain pointers**: every fast callee's `Function` stays
//!    alive in `prefix[0]` or `callee_val_ptr` for the entire lifetime of its
//!    `FastFrame`, keeping `Bytecode`, `Realm`, `AtomDomain`, and
//!    `DirectLeafTemplate::clean_active` valid for `'c`.
//! 5. **Exact `js_frames` parity**: fast push increments `js_frames` only when
//!    `js_frames < max_js_frames`, and fast return decrements it.
//! 6. **Clean register teardown**: fast return clears every written register
//!    and prefix slot back to `Value::undefined()`.
//! 7. **Structural pointer lifetime across `Vec` growth**: neither
//!    `storage.fast_frames` nor `storage.registers` is ever grown or
//!    reallocated inside `enter_fast_segment`. Any growth happens only after
//!    leaving the fast segment and materializing pending frames; verified by
//!    entry/exit `debug_assert!`s on both buffer pointers and lengths.

use std::cell::Cell;
use std::marker::PhantomData;
use std::ptr::NonNull;

use super::{Brand, CodeRef, Pc, RegWindow, SegmentTag, VerifiedInsts, VerifiedTables};
use crate::bytecode::frame_bank::{
    FrameHeader, FrameStorage, LEXICAL_THIS, PREFIX, RECEIVER, TARGET, store_into_undefined_slot,
};
use crate::bytecode::ir::Bytecode;
use crate::bytecode::reg_code::{NO_REG, RegInst, RegOp};
use crate::bytecode::vm::ActiveFrameCache;
use crate::bytecode::vm::frame_access::resolve_frame_bytecode_and_realm;
use crate::bytecode::vm::inline_data::FrameMeta;
use crate::context::{ActivationContext, CallSlotRef, Realm};
use crate::property::atom::AtomDomain;
use crate::{Function, Value};

pub(in crate::bytecode) const FAST_BORROWED_CALLEE: u8 = 1 << 0;
pub(in crate::bytecode) const FAST_IS_ROOT: u8 = 1 << 1;

/// Compact frame record stored in `FrameStorage::fast_frames` for in-dispatch
/// JS->JS call/return switching.
#[repr(C)]
#[derive(Clone, Copy)]
pub(in crate::bytecode) struct FastFrame {
    pub(super) regs_ptr: *mut Value,
    pub(super) active_ptr: *const ActiveFrameCache,
    pub(super) resume_pc: *const RegInst,
    pub(super) code_base: *const RegInst,
    pub(super) verified: *const VerifiedInsts,
    pub(super) bytecode: *const Bytecode,
    pub(super) realm: *const Realm,
    pub(super) domain: *const AtomDomain,
    pub(super) header: *const FrameHeader,
    pub(super) root_env: *const ActivationContext,
    pub(super) callee_val_ptr: *const Value,
    pub(super) regs_base_idx: u32,
    pub(super) callee_source_slot: u32,
    pub(super) header_flags: u32,
    pub(super) argc: u32,
    pub(super) width: u16,
    pub(super) written_ranges: [(u16, u16); 2],
    pub(super) dst: u16,
    pub(super) written_range_count: u8,
    pub(super) fast_flags: u8,
}

impl FastFrame {
    pub(in crate::bytecode) const fn zeroed() -> Self {
        Self {
            regs_ptr: std::ptr::null_mut(),
            active_ptr: std::ptr::null(),
            resume_pc: std::ptr::null(),
            code_base: std::ptr::null(),
            verified: std::ptr::null(),
            bytecode: std::ptr::null(),
            realm: std::ptr::null(),
            domain: std::ptr::null(),
            header: std::ptr::null(),
            root_env: std::ptr::null(),
            callee_val_ptr: std::ptr::null(),
            regs_base_idx: 0,
            callee_source_slot: 0,
            header_flags: 0,
            argc: 0,
            width: 0,
            written_ranges: [(0, 0), (0, 0)],
            dst: NO_REG,
            written_range_count: 0,
            fast_flags: 0,
        }
    }

    #[inline(always)]
    pub(in crate::bytecode::vm) fn code_ref<'s, 'c>(&self) -> CodeRef<'s, 'c> {
        CodeRef {
            base: self.code_base,
            #[cfg(debug_assertions)]
            // SAFETY: `self.verified` is valid for `'c` while this `FastFrame` is active (Invariant 4).
            len: unsafe { (&*self.verified).insts.len() },
            _marker: PhantomData,
        }
    }

    #[inline(always)]
    pub(in crate::bytecode::vm) fn tables<'s, 'c>(&self) -> VerifiedTables<'s, 'c> {
        VerifiedTables {
            // SAFETY: `self.verified` is valid for `'c` and `self.width >= verified.num_registers` (Invariant 4).
            verified: unsafe { &*self.verified },
            regs_len: usize::from(self.width),
            _marker: PhantomData,
        }
    }

    #[inline(always)]
    pub(in crate::bytecode::vm) fn prefix(&self) -> &[Value] {
        // SAFETY: Every active frame has `PREFIX` slots immediately before `self.regs_ptr`
        // within `storage.registers` (Invariant 2).
        unsafe { std::slice::from_raw_parts(self.regs_ptr.sub(PREFIX), PREFIX) }
    }

    #[inline(always)]
    pub(in crate::bytecode::vm) fn header(&self) -> Option<&FrameHeader> {
        if self.header.is_null() {
            None
        } else {
            // SAFETY: Non-null `self.header` points to the live depth-0 `FrameHeader`.
            Some(unsafe { &*self.header })
        }
    }

    #[inline(always)]
    pub(in crate::bytecode::vm) fn header_flags(&self) -> u32 {
        self.header_flags
    }

    #[inline(always)]
    pub(in crate::bytecode::vm) fn callee_fn(&self) -> Option<&Function> {
        if self.callee_val_ptr.is_null() {
            None
        } else {
            // SAFETY: Non-null `self.callee_val_ptr` points to a live `Value::Function`
            // strictly before `self.regs_ptr` (Invariant 3).
            unsafe { (*self.callee_val_ptr).as_function() }
        }
    }

    #[inline(always)]
    pub(in crate::bytecode::vm) fn bytecode(&self) -> &Bytecode {
        // SAFETY: `self.bytecode` is live for the duration of this frame inside `'dispatch` (Invariant 4).
        unsafe { &*self.bytecode }
    }

    #[inline(always)]
    pub(in crate::bytecode::vm) fn realm(&self) -> &Realm {
        // SAFETY: `self.realm` is live for the duration of this frame inside `'dispatch` (Invariant 4).
        unsafe { &*self.realm }
    }

    #[inline(always)]
    pub(in crate::bytecode::vm) fn domain(&self) -> &AtomDomain {
        // SAFETY: `self.domain` is live for the duration of this frame inside `'dispatch` (Invariant 4).
        unsafe { &*self.domain }
    }

    #[inline(always)]
    pub(in crate::bytecode::vm) fn root_env(&self) -> Option<&ActivationContext> {
        if self.root_env.is_null() {
            None
        } else {
            // SAFETY: Non-null `self.root_env` points to the live root `ActivationContext`.
            Some(unsafe { &*self.root_env })
        }
    }

    #[inline(always)]
    pub(in crate::bytecode::vm) fn is_root(&self) -> bool {
        (self.fast_flags & FAST_IS_ROOT) != 0
    }

    #[allow(dead_code)]
    #[inline(always)]
    pub(in crate::bytecode::vm) fn meta(&self) -> FrameMeta<'_> {
        FrameMeta::from_fast_frame(self)
    }
}

/// Read or exclusive access to the active frame's [`ActiveFrameCache`].
///
/// Depth-0 frames own `Vm::active` (`Unique`); depth `> 0` static-active fast
/// frames borrow immutable `&DirectLeafTemplate::clean_active` (`Shared`),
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
    ptr: *const ActiveFrameCache,
    _marker: PhantomData<(Brand<'s>, &'c ActiveFrameCache)>,
}

impl<'s, 'c> ActiveRef<'s, 'c> {
    #[inline(always)]
    pub(in crate::bytecode::vm) fn get(&self) -> &'c ActiveFrameCache {
        // SAFETY: `self.ptr` points either to `vm_active` (depth 0) or immutable
        // `DirectLeafTemplate::clean_active` (depth > 0), live for `'c` (Invariant 1).
        unsafe { &*self.ptr }
    }
}

/// Safe branded handle to the active [`FastFrame`] slot in `FrameStorage::fast_frames`.
/// `NonNull` niche lets `Option<FrameRef>` return in a single register (`%rax`).
#[derive(Clone, Copy)]
pub(in crate::bytecode::vm) struct FrameRef<'s, 'c> {
    ptr: NonNull<FastFrame>,
    _marker: PhantomData<(Brand<'s>, &'c FastFrame)>,
}

impl<'s, 'c> FrameRef<'s, 'c> {
    #[inline(always)]
    fn from_ptr(ptr: *mut FastFrame) -> Self {
        debug_assert!(!ptr.is_null());
        Self {
            // SAFETY: Every `FastFrame` pointer inside `storage.fast_frames` is non-null.
            ptr: unsafe { NonNull::new_unchecked(ptr) },
            _marker: PhantomData,
        }
    }

    #[inline(always)]
    fn get(&self) -> &'c FastFrame {
        // SAFETY: `self.ptr` points to the live initialized `FastFrame` slot in
        // `storage.fast_frames`, which is never reallocated during `'s` (Invariant 7).
        unsafe { self.ptr.as_ref() }
    }

    #[inline(always)]
    pub(in crate::bytecode::vm) fn code_ref(&self) -> CodeRef<'s, 'c> {
        self.get().code_ref()
    }

    #[inline(always)]
    pub(in crate::bytecode::vm) fn tables(&self) -> VerifiedTables<'s, 'c> {
        self.get().tables()
    }

    #[inline(always)]
    pub(in crate::bytecode::vm) fn meta(&self) -> FrameMeta<'c> {
        FrameMeta::from_fast_frame(self.get())
    }

    #[inline(always)]
    pub(in crate::bytecode::vm) fn header(&self) -> Option<&'c FrameHeader> {
        self.get().header()
    }

    #[inline(always)]
    pub(in crate::bytecode::vm) fn header_flags(&self) -> u32 {
        self.get().header_flags()
    }

    #[inline(always)]
    pub(in crate::bytecode::vm) fn bytecode(&self) -> &'c Bytecode {
        self.get().bytecode()
    }

    #[inline(always)]
    pub(in crate::bytecode::vm) fn realm(&self) -> &'c Realm {
        self.get().realm()
    }

    #[inline(always)]
    pub(in crate::bytecode::vm) fn prefix(&self) -> &'c [Value] {
        self.get().prefix()
    }

    #[inline(always)]
    pub(in crate::bytecode::vm) fn root_env(&self) -> Option<&'c ActivationContext> {
        self.get().root_env()
    }

    #[inline(always)]
    pub(in crate::bytecode::vm) fn is_root(&self) -> bool {
        self.get().is_root()
    }

    #[allow(dead_code)]
    #[inline(always)]
    pub(in crate::bytecode::vm) fn active_ref(&self) -> ActiveRef<'s, 'c> {
        ActiveRef {
            ptr: self.get().active_ptr,
            _marker: PhantomData,
        }
    }

    #[allow(dead_code)]
    #[inline(always)]
    pub(in crate::bytecode::vm) fn resume_pc(&self) -> Pc<'s> {
        Pc(self.get().resume_pc, Brand::new())
    }

    #[allow(dead_code)]
    #[inline(always)]
    pub(in crate::bytecode::vm) fn apply_regs<'r>(&self, regs: &mut RegWindow<'s, 'r>) {
        let f = self.get();
        regs.base = f.regs_ptr;
        #[cfg(debug_assertions)]
        {
            regs.len = usize::from(f.width);
        }
    }
}

/// Segment-scoped fast-call context passed into `Vm::dispatch`.
pub(in crate::bytecode::vm) struct FastCtx<'c> {
    frame_base: *mut FastFrame,
    #[allow(dead_code)]
    frame_limit: *mut FastFrame,
    #[allow(dead_code)]
    regs_end: *mut Value,
    vm_active: *mut ActiveFrameCache,
    #[allow(dead_code)]
    js_frames: &'c Cell<usize>,
    #[allow(dead_code)]
    max_js_frames: usize,
    interrupt_state: &'c Cell<u8>,
    #[allow(dead_code)]
    allow_fast_calls: bool,
}

impl<'c> FastCtx<'c> {
    #[inline(always)]
    pub(in crate::bytecode::vm) fn interrupt_state(&self) -> &'c Cell<u8> {
        self.interrupt_state
    }

    #[inline(always)]
    pub(in crate::bytecode::vm) fn active_access<'s>(
        &self,
        frame: FrameRef<'s, 'c>,
        active: ActiveRef<'s, 'c>,
    ) -> ActiveAccess<'_> {
        if frame.ptr.as_ptr() == self.frame_base {
            // SAFETY: At depth 0, `vm_active` was exclusively borrowed by
            // `enter_fast_segment` and no other reference to `vm_active` exists
            // for the lifetime of this returned `ActiveAccess` (Invariant 1).
            ActiveAccess::Unique(unsafe { &mut *self.vm_active })
        } else {
            // SAFETY: At depth > 0, `active.ptr` points to immutable
            // `DirectLeafTemplate::clean_active` (Invariant 1).
            ActiveAccess::Shared(unsafe { &*active.ptr })
        }
    }

    #[inline(always)]
    pub(in crate::bytecode::vm) fn fast_depth<'s>(&self, frame: FrameRef<'s, 'c>) -> usize {
        // SAFETY: `frame.ptr` is always in `[frame_base, frame_limit]` within
        // the non-reallocated `storage.fast_frames` buffer (Invariant 7).
        let depth = unsafe { frame.ptr.as_ptr().offset_from(self.frame_base) };
        debug_assert!(depth >= 0);
        depth as usize
    }
}

pub(in crate::bytecode::vm) trait FastSegmentRunner<'r, 'c> {
    type Output;

    fn run<'s>(
        self,
        ctx: &FastCtx<'c>,
        frame: FrameRef<'s, 'c>,
        regs: RegWindow<'s, 'r>,
        active: ActiveRef<'s, 'c>,
        entry_pc: Pc<'s>,
    ) -> Self::Output;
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
    js_frames: &'c Cell<usize>,
    max_js_frames: usize,
    interrupt_state: &'c Cell<u8>,
    allow_fast_calls: bool,
    runner: T,
) -> (usize, SegmentTag, RegInst, usize) {
    let header_ref = &storage.frames[top_idx];
    let base = header_ref.service.base as usize;
    let width = header_ref.width as usize;
    let entry_pc = header_ref.pc as usize;
    let header_flags = header_ref.flags;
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
    let (bytecode_ptr, realm_ptr, domain_ptr, verified_ptr, code_base, insts_len, num_regs) = {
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
            realm.atoms() as *const AtomDomain,
            verified as *const VerifiedInsts,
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

    // Invariant 7: Any `fast_frames` sizing happens strictly BEFORE minting any
    // `FrameRef`, and never inside `runner.run`.
    let min_fast_frames = if allow_fast_calls { 64 } else { 1 };
    if storage.fast_frames.len() < min_fast_frames {
        storage
            .fast_frames
            .resize(min_fast_frames, FastFrame::zeroed());
    }
    let fast_frames_len = storage.fast_frames.len();
    let frame_base = storage.fast_frames.as_mut_ptr();
    // SAFETY: `fast_frames_len >= min_fast_frames >= 1`.
    let frame_limit = unsafe { frame_base.add(fast_frames_len - 1) };
    let vm_active_ptr = vm_active as *mut ActiveFrameCache;
    let active_const_ptr = vm_active_ptr as *const ActiveFrameCache;
    // SAFETY: `frame_base` points to `storage.fast_frames[0]`.
    unsafe {
        *frame_base = FastFrame {
            regs_ptr,
            active_ptr: active_const_ptr,
            resume_pc: std::ptr::null(),
            code_base,
            verified: verified_ptr,
            bytecode: bytecode_ptr,
            realm: realm_ptr,
            domain: domain_ptr,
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
            argc: header_ref.argc,
            width: width as u16,
            written_ranges: [(0, 0), (0, 0)],
            dst: header_ref.dst as u16,
            written_range_count: 0,
            fast_flags: if is_root { FAST_IS_ROOT } else { 0 },
        };
    }

    let brand = Brand::new();
    let window = RegWindow {
        base: regs_ptr,
        #[cfg(debug_assertions)]
        len: width,
        _marker: PhantomData,
    };
    let ctx = FastCtx {
        frame_base,
        frame_limit,
        regs_end,
        vm_active: vm_active_ptr,
        js_frames,
        max_js_frames,
        interrupt_state,
        allow_fast_calls,
    };
    // SAFETY: `entry_pc < insts_len` was verified above.
    let entry_ptr = unsafe { code_base.add(entry_pc) };
    let out = runner.run(
        &ctx,
        FrameRef::from_ptr(frame_base),
        window,
        ActiveRef {
            ptr: active_const_ptr,
            _marker: PhantomData,
        },
        Pc(entry_ptr, brand),
    );
    // Invariant 7: neither `storage.fast_frames` nor `storage.registers` may
    // grow or reallocate while `FrameRef` / `RegWindow` are live.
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

/// Materializes `1..=fast_depth` in-dispatch `FastFrame`s into `storage.frames`
/// when a nested fast frame exits `'dispatch` via `Miss` or `Interrupt`.
#[cold]
#[inline(never)]
pub(in crate::bytecode::vm) fn materialize_fast_frames(
    storage: &mut FrameStorage,
    base_top_idx: usize,
    fast_depth: usize,
    exit_pc: usize,
    vm_active: &mut ActiveFrameCache,
) {
    debug_assert!(fast_depth > 0 && fast_depth < storage.fast_frames.len());
    // 1. Update depth-0 frame's resume PC from `fast_frames[0].resume_pc`.
    let f0 = storage.fast_frames[0];
    debug_assert!(!f0.resume_pc.is_null());
    // SAFETY: `f0.resume_pc` was derived from `f0.code_base` within the same slice.
    let f0_pc = unsafe { f0.resume_pc.offset_from(f0.code_base) } as u32;
    storage.frames[base_top_idx].pc = f0_pc;

    // 2. Push `FrameHeader`s for fast depths `1..=fast_depth`.
    for d in 1..=fast_depth {
        let ff = storage.fast_frames[d];
        let base = ff.regs_base_idx as usize;
        if (ff.fast_flags & FAST_BORROWED_CALLEE) != 0 {
            let src_slot = ff.callee_source_slot as usize;
            let callee_clone = storage.registers[src_slot].clone();
            store_into_undefined_slot(&mut storage.registers[base - PREFIX], callee_clone);
        }
        let mut header = FrameHeader::new(
            base,
            usize::from(ff.width),
            ff.dst,
            ff.argc as usize,
            ff.header_flags & !LEXICAL_THIS,
        );
        // SAFETY: `ff.active_ptr` points to immutable `DirectLeafTemplate::clean_active`.
        header.written = unsafe { (*ff.active_ptr).local_init_mask as u32 };
        header.pc = if d == fast_depth {
            exit_pc as u32
        } else {
            debug_assert!(!ff.resume_pc.is_null());
            // SAFETY: `ff.resume_pc` was derived from `ff.code_base` within the same slice.
            unsafe { ff.resume_pc.offset_from(ff.code_base) as u32 }
        };
        if (ff.header_flags & LEXICAL_THIS) != 0 {
            header.service.routes.receiver.set(CallSlotRef::LEXICAL);
            header.service.routes.target.set(CallSlotRef::LEXICAL);
            header.service.routes.home.set(CallSlotRef::LEXICAL);
        } else {
            header.service.routes.receiver.set(CallSlotRef::PREFIX);
            header
                .service
                .routes
                .target
                .set(if (ff.header_flags & TARGET) != 0 {
                    CallSlotRef::PREFIX
                } else {
                    CallSlotRef::ABSENT
                });
            header.service.routes.home.set(CallSlotRef::CALLEE);
        }
        debug_assert!(
            (ff.header_flags & RECEIVER) == 0
                || !storage.registers[base - PREFIX + 1].is_undefined()
        );
        storage.frames.push(header);
    }

    // 3. Install top materialized frame's `ActiveFrameCache` into `vm_active`.
    let top_ff = storage.fast_frames[fast_depth];
    // SAFETY: `top_ff.active_ptr` points to immutable `DirectLeafTemplate::clean_active`.
    *vm_active = unsafe { *top_ff.active_ptr };
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bytecode::frame_bank::CLEAN_SIMPLE;
    use crate::context::HostRoot;

    #[test]
    fn enter_fast_segment_depth0_and_active_access_under_miri() {
        let root = HostRoot::script();
        let program = qjs_parser::parse_script("1 + 2;").expect("parse");
        let bc = crate::compile_script(&program).expect("compile");
        let width = usize::from(bc.reg_code.num_registers).max(4);
        let mut storage = FrameStorage::default();
        storage
            .push(
                Value::undefined(),
                Value::undefined(),
                None,
                width,
                0,
                NO_REG,
                crate::bytecode::frame_bank::ROOT_FULL_ENV,
            )
            .expect("push root frame");
        let mut vm_active = ActiveFrameCache::default();
        let js_frames = Cell::new(1);
        let interrupt_state = Cell::new(0);

        struct Depth0Probe;
        impl<'r, 'c> FastSegmentRunner<'r, 'c> for Depth0Probe {
            type Output = (usize, SegmentTag, RegInst, usize);
            fn run<'s>(
                self,
                ctx: &FastCtx<'c>,
                frame: FrameRef<'s, 'c>,
                regs: RegWindow<'s, 'r>,
                active: ActiveRef<'s, 'c>,
                entry_pc: Pc<'s>,
            ) -> Self::Output {
                assert!(frame.is_root());
                assert_eq!(ctx.fast_depth(frame), 0);
                // Depth 0 must yield ActiveAccess::Unique and mutate vm_active cleanly.
                {
                    let mut access = ctx.active_access(frame, active);
                    assert!(access.get_mut().is_some());
                    access.get_mut().unwrap().local_init_mask = 0x55;
                }
                assert_eq!(active.get().local_init_mask, 0x55);
                let code = frame.code_ref();
                let _tables = frame.tables();
                let _ = regs;
                (
                    code.pc_index(entry_pc),
                    SegmentTag::Miss,
                    RegInst::new(RegOp::Return),
                    0,
                )
            }
        }

        let (pc, tag, _, depth) = enter_fast_segment(
            &mut storage,
            0,
            &mut vm_active,
            Some(&bc),
            Some(&root.activation),
            true,
            &js_frames,
            64,
            &interrupt_state,
            true,
            Depth0Probe,
        );
        assert_eq!(pc, 0);
        assert_eq!(tag, SegmentTag::Miss);
        assert_eq!(depth, 0);
        assert_eq!(vm_active.local_init_mask, 0x55);
    }

    #[test]
    fn materialize_fast_frames_clones_borrowed_callee_and_sets_pcs_under_miri() {
        let mut root = HostRoot::script();
        let program =
            qjs_parser::parse_script("function f(x) { return x + 1; } f;").expect("parse");
        let bc = crate::compile_script(&program).expect("compile");
        let func_val = crate::bytecode::eval_bytecode_in_realm(
            &bc,
            root.activation.realm(),
            &mut root.runtime,
            None,
        )
        .expect("eval");
        let func = func_val.as_function().expect("function");
        let callee_bc = func.bytecode.as_deref().expect("bytecode");
        let tpl = callee_bc.direct_leaf_template().expect("tpl");

        let mut storage = FrameStorage::default();
        storage
            .push(
                Value::undefined(),
                Value::undefined(),
                None,
                4,
                0,
                NO_REG,
                CLEAN_SIMPLE,
            )
            .expect("push depth0");
        let needed = PREFIX + 4 + PREFIX + usize::from(tpl.num_registers);
        storage.reserve(needed).expect("reserve");
        let d0_base = storage.frames[0].service.base as usize;
        storage.registers[d0_base] = func_val.clone();
        let d1_base = d0_base + 4 + PREFIX;

        storage.fast_frames.resize(4, FastFrame::zeroed());
        let d0_code = bc.reg_code.insts.as_ptr();
        let d1_code = callee_bc.reg_code.insts.as_ptr();
        // SAFETY: `d0_base`, `d1_base` are within `storage.registers` and `bc.reg_code.insts.len() >= 2`.
        let (d0_regs_ptr, d1_regs_ptr, d0_callee_ptr, d0_resume_pc) = unsafe {
            (
                storage.registers.as_mut_ptr().add(d0_base),
                storage.registers.as_mut_ptr().add(d1_base),
                storage.registers.as_ptr().add(d0_base),
                d0_code.add(1),
            )
        };
        storage.fast_frames[0] = FastFrame {
            regs_ptr: d0_regs_ptr,
            active_ptr: std::ptr::null(),
            resume_pc: d0_resume_pc,
            code_base: d0_code,
            verified: &bc.reg_code.insts,
            bytecode: &bc,
            realm: root.activation.realm(),
            domain: root.activation.realm().atoms(),
            header: &storage.frames[0],
            root_env: &root.activation,
            callee_val_ptr: std::ptr::null(),
            regs_base_idx: d0_base as u32,
            callee_source_slot: 0,
            header_flags: CLEAN_SIMPLE,
            argc: 0,
            width: 4,
            written_ranges: [(0, 0), (0, 0)],
            dst: NO_REG,
            written_range_count: 0,
            fast_flags: FAST_IS_ROOT,
        };
        storage.fast_frames[1] = FastFrame {
            regs_ptr: d1_regs_ptr,
            active_ptr: &tpl.clean_active,
            resume_pc: d1_code,
            code_base: d1_code,
            verified: &callee_bc.reg_code.insts,
            bytecode: callee_bc,
            realm: func.creation_realm(),
            domain: func.creation_realm().atoms(),
            header: std::ptr::null(),
            root_env: std::ptr::null(),
            callee_val_ptr: d0_callee_ptr,
            regs_base_idx: d1_base as u32,
            callee_source_slot: d0_base as u32,
            header_flags: CLEAN_SIMPLE,
            argc: 1,
            width: tpl.num_registers,
            written_ranges: tpl.written_ranges_inline,
            dst: 2,
            written_range_count: tpl.written_range_count,
            fast_flags: FAST_BORROWED_CALLEE,
        };

        let mut vm_active = ActiveFrameCache::default();
        materialize_fast_frames(&mut storage, 0, 1, 0, &mut vm_active);

        assert_eq!(storage.frames.len(), 2);
        assert_eq!(storage.frames[0].pc, 1);
        assert_eq!(storage.frames[1].pc, 0);
        assert_eq!(storage.frames[1].dst, 2);
        assert!(storage.registers[d1_base - PREFIX].as_function().is_some());
        assert_eq!(vm_active.local_init_mask, tpl.clean_active.local_init_mask);
        // Clean up registers before dropping storage.
        storage.unwind();
    }
}
