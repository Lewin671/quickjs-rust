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

use super::{AfterPc, Brand, CodeRef, Pc, RegWindow, SegmentTag, VerifiedInsts, VerifiedTables};
use crate::bytecode::frame_bank::{
    CLEAN_SIMPLE, FAST_CAPTURED_CELLS, FrameHeader, FrameStorage, LEXICAL_THIS, PREFIX,
    READONLY_UPVALUES, RECEIVER, STRICT, TARGET, clear_slot, store_into_undefined_slot, store_slot,
};
use crate::bytecode::ir::Bytecode;
use crate::bytecode::reg_code::{FLAG_SRC_LOCAL, NO_REG, RegInst, RegOp};
use crate::bytecode::vm::ActiveFrameCache;
use crate::bytecode::vm::frame_access::{ALL_LOCALS_FAST_READ, resolve_frame_bytecode_and_realm};
use crate::bytecode::vm::inline_data::FrameMeta;
use crate::bytecode::vm_bindings::clone_local_value;
use crate::bytecode::vm_call_fast::{
    FAST_CALL_IN_DISPATCH, FAST_CALL_KIND_MASK, FAST_CALL_NO_THIS, FAST_CALL_READONLY_UPVALUES,
};
use crate::context::{ActivationContext, CallSlotRef, Realm};
use crate::property::atom::AtomDomain;
use crate::{Function, Value};

#[inline(always)]
fn is_fast_object_receiver(value: &Value) -> bool {
    match value.view() {
        crate::ValueView::Array(_) | crate::ValueView::Function(_) => true,
        crate::ValueView::Object(object) => !crate::symbol::is_symbol_primitive(object),
        _ => false,
    }
}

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

    #[inline(always)]
    pub(in crate::bytecode::vm) fn active_ref(&self) -> ActiveRef<'s, 'c> {
        ActiveRef {
            ptr: self.get().active_ptr,
            _marker: PhantomData,
        }
    }

    #[inline(always)]
    pub(in crate::bytecode::vm) fn resume_pc(&self) -> Pc<'s> {
        Pc(self.get().resume_pc, Brand::new())
    }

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
    frame_limit: *mut FastFrame,
    regs_end: *mut Value,
    vm_active: *mut ActiveFrameCache,
    js_frames: &'c Cell<usize>,
    max_js_frames: usize,
    interrupt_state: &'c Cell<u8>,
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

    /// Out-of-line in-dispatch `Return` trampoline (Design B).
    ///
    /// Clears the callee's written register ranges and prefix slots, drops
    /// `js_frames` by 1, writes `ret_val` into `caller.regs_ptr[dst]` via
    /// `store_slot` (dropping the previous value exactly once, Amendment 2),
    /// and returns `Some(caller)`.
    #[inline(never)]
    pub(in crate::bytecode::vm) fn try_fast_return<'s>(
        &self,
        frame: FrameRef<'s, 'c>,
        raw: &RegInst,
    ) -> Option<FrameRef<'s, 'c>> {
        let frame_ptr = frame.ptr.as_ptr();
        if frame_ptr == self.frame_base {
            return None;
        }
        // SAFETY: `frame_ptr > self.frame_base` lies in `storage.fast_frames`,
        // so `*frame_ptr` is an in-dispatch `CLEAN_SIMPLE`, non-`CONSTRUCT`
        // `FastFrame` with a valid caller at `frame_ptr.sub(1)` (Invariants 2, 6, 7).
        unsafe {
            let cur = &*frame_ptr;
            let src_reg = usize::from(raw.a);
            if src_reg >= usize::from(cur.width) {
                return None;
            }
            if (raw.flags & FLAG_SRC_LOCAL) != 0 && !(*cur.active_ptr).fast_read_slot_hot(src_reg) {
                return None;
            }
            let regs_base = cur.regs_ptr;
            let ret_val = std::ptr::replace(regs_base.add(src_reg), Value::undefined());
            let range_count = cur.written_range_count;
            if range_count >= 1 {
                let (s0, e0) = cur.written_ranges[0];
                let mut p = regs_base.add(usize::from(s0));
                let end_p = regs_base.add(usize::from(e0));
                while p < end_p {
                    clear_slot(&mut *p);
                    p = p.add(1);
                }
                if range_count >= 2 {
                    let (s1, e1) = cur.written_ranges[1];
                    let mut p = regs_base.add(usize::from(s1));
                    let end_p = regs_base.add(usize::from(e1));
                    while p < end_p {
                        clear_slot(&mut *p);
                        p = p.add(1);
                    }
                }
            }
            if (cur.header_flags & RECEIVER) != 0 {
                clear_slot(&mut *regs_base.sub(PREFIX - 1));
            }
            if (cur.fast_flags & FAST_BORROWED_CALLEE) == 0 {
                clear_slot(&mut *regs_base.sub(PREFIX));
            }
            self.js_frames.set(self.js_frames.get() - 1);
            let dst = cur.dst;
            let caller_ptr = frame_ptr.sub(1);
            let caller = &*caller_ptr;
            // Amendment 2: `store_slot` drops any live value in `caller.regs_ptr[dst]`
            // exactly once, including when `dst` held the borrowed callee (`f = f()`).
            if dst != NO_REG {
                debug_assert!(usize::from(dst) < usize::from(caller.width));
                store_slot(&mut *caller.regs_ptr.add(usize::from(dst)), ret_val);
            } else {
                drop(ret_val);
            }
            crate::diagnostics::count!(in_dispatch_fast_returns);
            Some(FrameRef::from_ptr(caller_ptr))
        }
    }

    /// Out-of-line in-dispatch `CallLocal` trampoline (Design B).
    #[inline(never)]
    pub(in crate::bytecode::vm) fn try_fast_call_local<'s>(
        &self,
        frame: FrameRef<'s, 'c>,
        after_pc: AfterPc<'s>,
        raw: &RegInst,
    ) -> Option<FrameRef<'s, 'c>> {
        let frame_ptr = frame.ptr.as_ptr();
        if !self.allow_fast_calls
            || self.interrupt_state.get() != 0
            || frame_ptr >= self.frame_limit
        {
            return None;
        }
        let js_frames = self.js_frames.get();
        if js_frames >= self.max_js_frames {
            return None;
        }
        let argc = (raw.flags & 0x03) as usize;
        let callee_slot = usize::from(raw.b);
        let arg0 = usize::from(raw.c);
        let arg1 = raw.imm as usize;
        let discard = (raw.flags & 0x40) != 0;
        let dst = if discard { NO_REG } else { raw.a };
        // SAFETY: `frame_ptr < self.frame_limit` lies in `storage.fast_frames`,
        // all caller register bounds and `avail_slots` are checked before any
        // write, and no `Vec` grows inside `enter_fast_segment` (Invariants 2, 3, 4, 7).
        unsafe {
            let cur = &mut *frame_ptr;
            let cur_width = usize::from(cur.width);
            if callee_slot >= cur_width
                || (argc >= 1 && arg0 >= cur_width)
                || (argc >= 2 && arg1 >= cur_width)
                || (dst != NO_REG && usize::from(dst) >= cur_width)
            {
                return None;
            }
            let active_ref = &*cur.active_ptr;
            let all_fast = (active_ref.fast_local_flags & ALL_LOCALS_FAST_READ) != 0;
            let low = active_ref.fast_read_locals as u64;
            if !all_fast && argc >= 1 {
                if arg0 >= 64 || (low & (1_u64 << arg0)) == 0 {
                    return None;
                }
                if argc >= 2 && (arg1 >= 64 || (low & (1_u64 << arg1)) == 0) {
                    return None;
                }
            }
            let callee_fast = all_fast || (callee_slot < 64 && (low & (1_u64 << callee_slot)) != 0);
            if callee_fast {
                let regs_base = cur.regs_ptr;
                let callee_val_ptr = regs_base.add(callee_slot) as *const Value;
                let func = (*callee_val_ptr).as_function()?;
                let raw_kind = func.fast_call_kind.get();
                if (raw_kind & (FAST_CALL_IN_DISPATCH | FAST_CALL_NO_THIS))
                    != (FAST_CALL_IN_DISPATCH | FAST_CALL_NO_THIS)
                    || func.lexical_scope_proof.get() != 0
                {
                    return None;
                }
                let bc = func.bytecode.as_deref()?;
                let tpl = bc.direct_leaf_template()?;
                let callee_width = usize::from(tpl.num_registers);
                let avail_slots = self.regs_end.offset_from(regs_base) as usize;
                let callee_rel = cur_width + PREFIX;
                if callee_rel + callee_width > avail_slots {
                    return None;
                }
                let callee_regs_ptr = regs_base.add(callee_rel);
                cur.resume_pc = after_pc.0;
                let copy_count = argc.min(usize::from(tpl.param_count));
                if copy_count >= 1 {
                    let param_base = usize::from(tpl.contiguous_param_base);
                    debug_assert!(param_base + copy_count <= callee_width);
                    store_into_undefined_slot(
                        &mut *callee_regs_ptr.add(param_base),
                        clone_local_value(&*regs_base.add(arg0)),
                    );
                    if copy_count >= 2 {
                        store_into_undefined_slot(
                            &mut *callee_regs_ptr.add(param_base + 1),
                            clone_local_value(&*regs_base.add(arg1)),
                        );
                    }
                }
                let realm = func.creation_realm();
                let mut callee_flags = CLEAN_SIMPLE;
                if (raw_kind & FAST_CALL_KIND_MASK) == FAST_CALL_READONLY_UPVALUES {
                    callee_flags |= READONLY_UPVALUES | FAST_CAPTURED_CELLS;
                }
                if func.is_strict {
                    callee_flags |= STRICT;
                }
                if func.lexical_this {
                    callee_flags |= LEXICAL_THIS;
                }
                let next_ptr = frame_ptr.add(1);
                *next_ptr = FastFrame {
                    regs_ptr: callee_regs_ptr,
                    active_ptr: &tpl.clean_active as *const ActiveFrameCache,
                    resume_pc: bc.reg_code.insts.as_ptr(),
                    code_base: bc.reg_code.insts.as_ptr(),
                    verified: &bc.reg_code.insts as *const VerifiedInsts,
                    bytecode: bc as *const Bytecode,
                    realm: realm as *const Realm,
                    domain: realm.atoms() as *const AtomDomain,
                    header: std::ptr::null(),
                    root_env: std::ptr::null(),
                    callee_val_ptr,
                    regs_base_idx: cur.regs_base_idx + cur.width as u32 + PREFIX as u32,
                    callee_source_slot: cur.regs_base_idx + callee_slot as u32,
                    header_flags: callee_flags,
                    argc: argc as u32,
                    width: tpl.num_registers,
                    written_ranges: tpl.written_ranges_inline,
                    dst,
                    written_range_count: tpl.written_range_count,
                    fast_flags: FAST_BORROWED_CALLEE,
                };
                self.js_frames.set(js_frames + 1);
                crate::diagnostics::count!(ordinary_call_attempts);
                crate::diagnostics::count!(in_dispatch_fast_calls);
                return Some(FrameRef::from_ptr(next_ptr));
            }

            // Received-upvalue callee path (cloned into callee prefix[0]).
            if (cur.header_flags & FAST_CAPTURED_CELLS) != 0
                && let Some(&idx) = (&*cur.bytecode).fast_received_index.get(callee_slot)
                && idx != u8::MAX
                && let Some(owner) = cur.callee_fn()
                && let Some(cell) = owner.upvalues.get(usize::from(idx))
            {
                let maybe_func = {
                    let guard = cell.borrow_state();
                    if let crate::binding::BindingState::Initialized(val) = &*guard
                        && let Some(f) = val.as_function()
                    {
                        let rk = f.fast_call_kind.get();
                        if (rk & (FAST_CALL_IN_DISPATCH | FAST_CALL_NO_THIS))
                            == (FAST_CALL_IN_DISPATCH | FAST_CALL_NO_THIS)
                            && f.lexical_scope_proof.get() == 0
                        {
                            Some((f.clone(), rk))
                        } else {
                            None
                        }
                    } else {
                        None
                    }
                };
                if let Some((func, raw_kind)) = maybe_func {
                    return self.push_owned_borrowed_args_frame(
                        frame_ptr, after_pc, func, raw_kind, arg0, arg1, argc, dst,
                    );
                }
            }
            None
        }
    }

    /// Out-of-line in-dispatch `CallGlobal` trampoline (Design B).
    #[inline(never)]
    pub(in crate::bytecode::vm) fn try_fast_call_global<'s>(
        &self,
        frame: FrameRef<'s, 'c>,
        after_pc: AfterPc<'s>,
        raw: &RegInst,
    ) -> Option<FrameRef<'s, 'c>> {
        let frame_ptr = frame.ptr.as_ptr();
        if !self.allow_fast_calls
            || self.interrupt_state.get() != 0
            || frame_ptr >= self.frame_limit
        {
            return None;
        }
        let js_frames = self.js_frames.get();
        if js_frames >= self.max_js_frames {
            return None;
        }
        let argc = (raw.flags & 0x03) as usize;
        let str_idx = raw.imm as usize;
        let arg0 = usize::from(raw.b);
        let arg1 = usize::from(raw.c);
        let discard = (raw.flags & 0x40) != 0;
        let dst = if discard { NO_REG } else { raw.a };
        // SAFETY: `frame_ptr < self.frame_limit` points to the active initialized `FastFrame`.
        unsafe {
            let cur = &*frame_ptr;
            let cur_width = usize::from(cur.width);
            if (argc >= 1 && arg0 >= cur_width)
                || (argc >= 2 && arg1 >= cur_width)
                || (dst != NO_REG && usize::from(dst) >= cur_width)
            {
                return None;
            }
            let active_ref = &*cur.active_ptr;
            if (active_ref.fast_local_flags & ALL_LOCALS_FAST_READ) == 0 && argc >= 1 {
                let low = active_ref.fast_read_locals as u64;
                if arg0 >= 64 || (low & (1_u64 << arg0)) == 0 {
                    return None;
                }
                if argc >= 2 && (arg1 >= 64 || (low & (1_u64 << arg1)) == 0) {
                    return None;
                }
            }
            let cur_bc = &*cur.bytecode;
            let cache = cur_bc.reg_code.global_caches().get(str_idx)?;
            let meta = cur.meta();
            if !meta.can_fast_read_global(active_ref, cache) {
                return None;
            }
            let Some(crate::bytecode::vm_call_fast::BorrowedCalleeAction::JsLeaf { func, kind }) =
                cache.load_borrowed_callee(cur.realm())
            else {
                return None;
            };
            if (kind & (FAST_CALL_IN_DISPATCH | FAST_CALL_NO_THIS))
                != (FAST_CALL_IN_DISPATCH | FAST_CALL_NO_THIS)
                || func.lexical_scope_proof.get() != 0
            {
                return None;
            }
            self.push_owned_borrowed_args_frame(
                frame_ptr, after_pc, func, kind, arg0, arg1, argc, dst,
            )
        }
    }

    /// # Safety
    /// Caller verified `frame_ptr < self.frame_limit`, `arg0`/`arg1`/`dst`
    /// bounds, `FAST_CALL_IN_DISPATCH | FAST_CALL_NO_THIS`, and
    /// `self.js_frames.get() < self.max_js_frames`.
    #[allow(clippy::too_many_arguments)]
    #[inline(always)]
    unsafe fn push_owned_borrowed_args_frame<'s>(
        &self,
        frame_ptr: *mut FastFrame,
        after_pc: AfterPc<'s>,
        func: Function,
        raw_kind: u8,
        arg0: usize,
        arg1: usize,
        argc: usize,
        dst: u16,
    ) -> Option<FrameRef<'s, 'c>> {
        // SAFETY: Preconditions established by caller; `avail_slots` checked before `add`.
        unsafe {
            let cur = &mut *frame_ptr;
            let cur_width = usize::from(cur.width);
            let regs_base = cur.regs_ptr;
            let (
                callee_width,
                callee_code_base,
                callee_verified,
                callee_bc_ptr,
                callee_realm_ptr,
                callee_domain_ptr,
                callee_active_ptr,
                param_count,
                param_base,
                written_ranges,
                written_range_count,
                is_strict,
                lexical_this,
            ) = {
                let bc = func.bytecode.as_deref()?;
                let tpl = bc.direct_leaf_template()?;
                let realm = func.creation_realm();
                (
                    usize::from(tpl.num_registers),
                    bc.reg_code.insts.as_ptr(),
                    &bc.reg_code.insts as *const VerifiedInsts,
                    bc as *const Bytecode,
                    realm as *const Realm,
                    realm.atoms() as *const AtomDomain,
                    &tpl.clean_active as *const ActiveFrameCache,
                    usize::from(tpl.param_count),
                    usize::from(tpl.contiguous_param_base),
                    tpl.written_ranges_inline,
                    tpl.written_range_count,
                    func.is_strict,
                    func.lexical_this,
                )
            };
            let avail_slots = self.regs_end.offset_from(regs_base) as usize;
            let callee_rel = cur_width + PREFIX;
            if callee_rel + callee_width > avail_slots {
                return None;
            }
            let callee_regs_ptr = regs_base.add(callee_rel);
            cur.resume_pc = after_pc.0;
            let prefix0_ptr = callee_regs_ptr.sub(PREFIX);
            store_into_undefined_slot(&mut *prefix0_ptr, Value::function(func));

            let copy_count = argc.min(param_count);
            if copy_count >= 1 {
                debug_assert!(param_base + copy_count <= callee_width);
                store_into_undefined_slot(
                    &mut *callee_regs_ptr.add(param_base),
                    clone_local_value(&*regs_base.add(arg0)),
                );
                if copy_count >= 2 {
                    store_into_undefined_slot(
                        &mut *callee_regs_ptr.add(param_base + 1),
                        clone_local_value(&*regs_base.add(arg1)),
                    );
                }
            }
            let mut callee_flags = CLEAN_SIMPLE;
            if (raw_kind & FAST_CALL_KIND_MASK) == FAST_CALL_READONLY_UPVALUES {
                callee_flags |= READONLY_UPVALUES | FAST_CAPTURED_CELLS;
            }
            if is_strict {
                callee_flags |= STRICT;
            }
            if lexical_this {
                callee_flags |= LEXICAL_THIS;
            }
            let callee_base_idx = cur.regs_base_idx + cur.width as u32 + PREFIX as u32;
            let next_ptr = frame_ptr.add(1);
            *next_ptr = FastFrame {
                regs_ptr: callee_regs_ptr,
                active_ptr: callee_active_ptr,
                resume_pc: callee_code_base,
                code_base: callee_code_base,
                verified: callee_verified,
                bytecode: callee_bc_ptr,
                realm: callee_realm_ptr,
                domain: callee_domain_ptr,
                header: std::ptr::null(),
                root_env: std::ptr::null(),
                callee_val_ptr: prefix0_ptr,
                regs_base_idx: callee_base_idx,
                callee_source_slot: callee_base_idx - PREFIX as u32,
                header_flags: callee_flags,
                argc: argc as u32,
                width: callee_width as u16,
                written_ranges,
                dst,
                written_range_count,
                fast_flags: 0,
            };
            self.js_frames.set(self.js_frames.get() + 1);
            crate::diagnostics::count!(ordinary_call_attempts);
            crate::diagnostics::count!(in_dispatch_fast_calls);
            Some(FrameRef::from_ptr(next_ptr))
        }
    }

    /// Out-of-line in-dispatch `Call` / `CallResolved` trampoline (Design B).
    #[inline(never)]
    pub(in crate::bytecode::vm) fn try_fast_call_or_resolved<'s>(
        &self,
        frame: FrameRef<'s, 'c>,
        after_pc: AfterPc<'s>,
        raw: &RegInst,
        resolved: bool,
    ) -> Option<FrameRef<'s, 'c>> {
        let frame_ptr = frame.ptr.as_ptr();
        if !self.allow_fast_calls
            || self.interrupt_state.get() != 0
            || frame_ptr >= self.frame_limit
        {
            return None;
        }
        let js_frames = self.js_frames.get();
        if js_frames >= self.max_js_frames {
            return None;
        }
        let argc = raw.imm as usize;
        let discard = (raw.flags & 0x40) != 0;
        let dst = if discard { NO_REG } else { raw.a };
        let base_reg = usize::from(raw.b);
        let callee_reg = if resolved { base_reg + 1 } else { base_reg };
        let arg_start = callee_reg + 1;
        // SAFETY: All caller register bounds and `avail_slots` are checked
        // before mutating any register or switching frames (Invariants 2, 4, 7).
        unsafe {
            let cur = &mut *frame_ptr;
            let cur_width = usize::from(cur.width);
            if arg_start
                .checked_add(argc)
                .is_none_or(|end| end > cur_width)
                || (dst != NO_REG && usize::from(dst) >= cur_width)
            {
                return None;
            }
            let regs_base = cur.regs_ptr;
            let func = (*regs_base.add(callee_reg)).as_function()?;
            let raw_kind = func.fast_call_kind.get();
            if resolved {
                if (raw_kind & FAST_CALL_IN_DISPATCH) == 0 || func.lexical_scope_proof.get() != 0 {
                    return None;
                }
                if (raw_kind & FAST_CALL_NO_THIS) == 0
                    && !func.is_strict
                    && !is_fast_object_receiver(&*regs_base.add(base_reg))
                {
                    return None;
                }
            } else if (raw_kind & (FAST_CALL_IN_DISPATCH | FAST_CALL_NO_THIS))
                != (FAST_CALL_IN_DISPATCH | FAST_CALL_NO_THIS)
                || func.lexical_scope_proof.get() != 0
            {
                return None;
            }
            let bc = func.bytecode.as_deref()?;
            let tpl = bc.direct_leaf_template()?;
            let callee_width = usize::from(tpl.num_registers);
            let avail_slots = self.regs_end.offset_from(regs_base) as usize;
            let callee_rel = cur_width + PREFIX;
            if callee_rel + callee_width > avail_slots {
                return None;
            }
            let callee_regs_ptr = regs_base.add(callee_rel);
            let callee_code_base = bc.reg_code.insts.as_ptr();
            let callee_verified = &bc.reg_code.insts as *const VerifiedInsts;
            let callee_bc_ptr = bc as *const Bytecode;
            let realm = func.creation_realm();
            let callee_realm_ptr = realm as *const Realm;
            let callee_domain_ptr = realm.atoms() as *const AtomDomain;
            let callee_active_ptr = &tpl.clean_active as *const ActiveFrameCache;
            let param_count = usize::from(tpl.param_count);
            let param_base = usize::from(tpl.contiguous_param_base);
            let written_ranges = tpl.written_ranges_inline;
            let written_range_count = tpl.written_range_count;
            let is_strict = func.is_strict;
            let lexical_this = func.lexical_this;

            // Commit: move callee (and optional receiver) into callee prefix.
            cur.resume_pc = after_pc.0;
            let callee_val = std::ptr::replace(regs_base.add(callee_reg), Value::undefined());
            let prefix0_ptr = callee_regs_ptr.sub(PREFIX);
            store_into_undefined_slot(&mut *prefix0_ptr, callee_val);

            let mut callee_flags = CLEAN_SIMPLE;
            if resolved {
                if (raw_kind & FAST_CALL_NO_THIS) == 0 {
                    let recv = std::ptr::replace(regs_base.add(base_reg), Value::undefined());
                    if !recv.is_undefined() {
                        store_into_undefined_slot(&mut *callee_regs_ptr.sub(PREFIX - 1), recv);
                        callee_flags |= RECEIVER;
                    } else {
                        std::mem::forget(recv);
                    }
                } else {
                    clear_slot(&mut *regs_base.add(base_reg));
                }
            }
            if (raw_kind & FAST_CALL_KIND_MASK) == FAST_CALL_READONLY_UPVALUES {
                callee_flags |= READONLY_UPVALUES | FAST_CAPTURED_CELLS;
            }
            if is_strict {
                callee_flags |= STRICT;
            }
            if lexical_this {
                callee_flags |= LEXICAL_THIS;
            }

            let copy_count = argc.min(param_count);
            debug_assert!(param_base + copy_count <= callee_width);
            for i in 0..copy_count {
                let arg = std::ptr::replace(regs_base.add(arg_start + i), Value::undefined());
                store_into_undefined_slot(&mut *callee_regs_ptr.add(param_base + i), arg);
            }
            for i in copy_count..argc {
                clear_slot(&mut *regs_base.add(arg_start + i));
            }

            let callee_base_idx = cur.regs_base_idx + cur.width as u32 + PREFIX as u32;
            let next_ptr = frame_ptr.add(1);
            *next_ptr = FastFrame {
                regs_ptr: callee_regs_ptr,
                active_ptr: callee_active_ptr,
                resume_pc: callee_code_base,
                code_base: callee_code_base,
                verified: callee_verified,
                bytecode: callee_bc_ptr,
                realm: callee_realm_ptr,
                domain: callee_domain_ptr,
                header: std::ptr::null(),
                root_env: std::ptr::null(),
                callee_val_ptr: prefix0_ptr,
                regs_base_idx: callee_base_idx,
                callee_source_slot: callee_base_idx - PREFIX as u32,
                header_flags: callee_flags,
                argc: argc as u32,
                width: callee_width as u16,
                written_ranges,
                dst,
                written_range_count,
                fast_flags: 0,
            };
            self.js_frames.set(js_frames + 1);
            crate::diagnostics::count!(ordinary_call_attempts);
            crate::diagnostics::count!(in_dispatch_fast_calls);
            Some(FrameRef::from_ptr(next_ptr))
        }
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
    crate::diagnostics::count!(in_dispatch_fast_frame_materializations);
    #[cfg(feature = "perf-counters")]
    crate::diagnostics::update(|c| c.in_dispatch_materialized_frames += fast_depth as u64);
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
        let mut root = minimal_root();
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

    fn minimal_root() -> HostRoot {
        let atoms = crate::property::atom::AtomDomain::new();
        let global = Value::object(crate::ObjectRef::new(
            std::collections::HashMap::new(),
            &atoms,
        ));
        let mut values = std::collections::HashMap::new();
        values.insert(crate::GLOBAL_THIS_BINDING.into(), global);
        values.insert("undefined".into(), Value::undefined());
        HostRoot::new(crate::context::new_realm_sharing_atoms(values, atoms))
    }

    #[test]
    fn fast_chain_growth_self_overwrite_and_all_trampolines_under_miri() {
        let root = minimal_root();
        // Pre-size registers tightly before entering to force mid-chain register headroom growth
        // alongside mid-chain `fast_frames` growth past the initial 64-entry buffer (Amendment 1).
        let src = r#"
            function addGlobal(a, b) {
                return a + b;
            }
            function wideCallee(x) {
                var a0=x,a1=1,a2=2,a3=3,a4=4,a5=5,a6=6,a7=7,a8=8,a9=9,
                    b0=0,b1=1,b2=2,b3=3,b4=4,b5=5,b6=6,b7=7,b8=8,b9=9,
                    c0=0,c1=1,c2=2,c3=3,c4=4,c5=5,c6=6,c7=7,c8=8,c9=9,
                    d0=0,d1=1,d2=2,d3=3,d4=4,d5=5,d6=6,d7=7,d8=8,d9=9;
                return a0 + a9 + b9 + c9 + d9;
            }
            function runAll() {
                // 1. CallLocal (borrowed local) + f = f() self-overwrite (Amendment 2).
                var f = function(v) { return { out: v + 5 }; };
                f = f(10);
                var r1 = f.out;

                // 2. CallGlobal (0/1/2 args) + Call (extra args discarded, missing args undefined).
                var s = 0;
                for (var i = 0; i < 4; i++) {
                    s += addGlobal(i, 2);
                }
                var dyn = [addGlobal];
                var r2 = s + dyn[0](1, 2, 99, 100);

                // 3. CallResolved with sloppy and strict object receivers.
                var obj = {
                    base: 7,
                    inc: function(v) { return this.base + v; },
                    strictInc: function(v) { "use strict"; return typeof this + ":" + (this.base + v); },
                };
                var r3 = obj.inc(3) + "|" + obj.strictInc(1);

                // 4. Deep recursion past 64 fast_frames AND calling wideCallee at depth > 64
                //    (forces both `fast_frames` and `registers` Vec growth outside 'segment, Amendment 1).
                var wide = wideCallee;
                function rec(selfFn, wideFn, n) {
                    if (n <= 0) return wideFn(4);
                    return 1 + selfFn(selfFn, wideFn, n - 1);
                }
                // Warm `rec` and `wide` so `fast_call_kind` is populated before the deep chain.
                // First `rec(..., 72)` exercises mid-chain `registers` growth; second exercises
                // mid-chain `fast_frames` growth past 64 in a single segment (Amendment 1).
                var warmup = rec(rec, wide, 1);
                var first72 = rec(rec, wide, 72);
                var r4 = rec(rec, wide, 72) + (first72 - 112) + (warmup - 41);

                // 5. Nested fast chain throw + finally unwind.
                var fin = "";
                function boom(selfFn, n) {
                    if (n <= 0) throw "nested";
                    return selfFn(selfFn, n - 1);
                }
                try {
                    try {
                        boom(boom, 5);
                    } finally {
                        fin += "inner,";
                    }
                } catch (e) {
                    fin += e;
                }

                return r1 + ";" + r2 + ";" + r3 + ";" + r4 + ";" + fin;
            }
            runAll();
        "#;
        let program = qjs_parser::parse_script(src).expect("parse");
        let bc = crate::compile_script(&program).expect("compile");
        let (mut runtime, activation) = root.into_parts();
        // Miri assigns independent synthetic addresses to each stack allocation,
        // so `anchor.abs_diff(current_stack_addr())` is meaningless under Miri.
        #[cfg(miri)]
        {
            runtime.stack_policy = std::rc::Rc::new(crate::stack_policy::StackPolicy::new(
                crate::RuntimeOptions {
                    native_stack_bytes: usize::MAX,
                    ..crate::RuntimeOptions::default()
                },
            ));
        }
        let mut vm = crate::bytecode::vm::Vm::new(&bc, &mut runtime, activation).expect("vm");
        let out = vm.run().expect("eval");
        assert_eq!(
            out,
            Value::string_from_utf8("15;17;10|object:8;112;inner,nested")
        );
        // Verify BOTH `fast_frames` (past initial 64) and `registers` grew cleanly
        // outside `enter_fast_segment` (Invariant 7, Amendment 1).
        let ff_len = vm.runtime.active_storage.fast_frames.len();
        let reg_len = vm.runtime.active_storage.registers.len();
        drop(vm);
        assert!(
            ff_len > 64,
            "expected fast_frames to grow past 64 during depth-72 recursion, got {ff_len}"
        );
        assert!(
            reg_len > 256,
            "expected registers to grow past initial headroom, got {reg_len}"
        );
    }
}
