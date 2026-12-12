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
//!    `enter_fast_segment`) or depth `d > 0` slots in `storage.fast_actives`
//!    (`FAST_OWNED_ACTIVE`, disjoint per depth); immutable
//!    `&DirectLeafTemplate::clean_active` is strictly `ActiveAccess::Shared`.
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
//! 7. **Structural pointer lifetime across `Vec` growth**: none of
//!    `storage.fast_frames`, `storage.fast_actives`, or `storage.registers` is
//!    ever grown or reallocated inside `enter_fast_segment`. Any growth happens
//!    only after leaving the fast segment and materializing pending frames;
//!    verified by entry/exit `debug_assert!`s on all three buffer pointers and
//!    lengths.

use std::cell::Cell;
use std::marker::PhantomData;
use std::ptr::NonNull;

use super::{AfterPc, Brand, CodeRef, Pc, RegWindow, SegmentTag, VerifiedInsts, VerifiedTables};
use crate::bytecode::frame_bank::{
    CLEAN_SIMPLE, DIRECT_EVAL_WITH_STACK, DIRECT_MUTABLE_UPVALUES, FAST_CAPTURED_CELLS,
    FAST_RECEIVED_INDEX_BITS, FrameHeader, FrameStorage, HAS_GLOBAL_ROOT, LEXICAL_THIS, PREFIX,
    READONLY_UPVALUES, RECEIVER, STRICT, TARGET, clear_slot, store_into_undefined_slot, store_slot,
};
use crate::bytecode::ir::{Bytecode, DirectLeafTemplate};
use crate::bytecode::reg_code::{FLAG_SRC_LOCAL, NO_REG, RegInst, RegOp};
use crate::bytecode::vm::ActiveFrameCache;
use crate::bytecode::vm::frame_access::{ALL_LOCALS_FAST_READ, resolve_frame_bytecode_and_realm};
use crate::bytecode::vm::inline_data::FrameMeta;
use crate::bytecode::vm_bindings::clone_local_value;
use crate::bytecode::vm_call_fast::{
    BorrowedCalleeAction, FAST_CALL_DIRECT_MUTABLE_UPVALUES, FAST_CALL_IN_DISPATCH,
    FAST_CALL_KIND_MASK, FAST_CALL_NO_THIS, FAST_CALL_NO_UPVALUES, FAST_CALL_READONLY_UPVALUES,
    FAST_CALL_SLOPPY_DIRECT, FAST_CALL_UNKNOWN, classify_borrowed_callee, resolve_fast_call_kind,
};
use crate::bytecode::vm_fast_native::try_fast_native_borrowed_args_values;
use crate::context::{ActivationContext, CallSlotRef, Realm};
use crate::property::atom::AtomDomain;
use crate::{Function, Value};

#[inline(always)]
fn plain_call_admits_in_dispatch(func: &Function, raw_kind: u8) -> bool {
    (raw_kind & FAST_CALL_IN_DISPATCH) != 0
        && ((raw_kind & FAST_CALL_NO_THIS) != 0 || (func.is_strict && !func.lexical_this))
        && func.lexical_scope_proof.get() == 0
}

#[inline(always)]
fn bit_in_u128(mask: u128, slot: usize) -> bool {
    if slot < 64 {
        ((mask as u64) & (1_u64 << slot)) != 0
    } else if slot < 128 {
        (((mask >> 64) as u64) & (1_u64 << (slot - 64))) != 0
    } else {
        false
    }
}

#[inline(always)]
fn fast_read_slot_128(active: &ActiveFrameCache, slot: usize) -> bool {
    bit_in_u128(active.fast_read_locals, slot)
}

/// Cold teardown for returning fast frames with more than two disjoint written
/// register ranges (`written_range_count == u8::MAX`).
///
/// # Safety
/// `regs_base` must point to `width` live register slots of the returning frame
/// and `bytecode` must remain valid for the duration of the call.
#[cold]
#[inline(never)]
unsafe fn clear_written_from_bytecode(
    regs_base: *mut Value,
    width: usize,
    bytecode: *const Bytecode,
) {
    // SAFETY: Caller proved `regs_base..regs_base + width` and `bytecode` are live.
    unsafe {
        let regs = std::slice::from_raw_parts_mut(regs_base, width);
        for range in (&*bytecode).reg_code.written_ranges.iter() {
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
/// `slot < usize::from(cur.width)` and `cur` is a live `FastFrame`.
#[inline]
unsafe fn load_local_value_for_call(
    cur: &FastFrame,
    active: &ActiveFrameCache,
    slot: usize,
    dst: &mut Value,
) -> bool {
    if (active.fast_local_flags & ALL_LOCALS_FAST_READ) != 0 || fast_read_slot_128(active, slot) {
        // SAFETY: `slot < cur.width` was verified by the caller (Invariant 2).
        let val = clone_local_value(unsafe { &*cur.regs_ptr.add(slot) });
        store_slot(dst, val);
        return true;
    }
    let flags = cur.header_flags;
    if (flags & HAS_GLOBAL_ROOT) != 0 {
        let meta = cur.meta();
        if slot < 128
            && (flags & DIRECT_EVAL_WITH_STACK) == 0
            && (active.realm_binding_slots & (1_u128 << slot)) != 0
            && !active.has_binding_scope()
            && !meta.bytecode().contains_direct_eval()
            && meta.scope_cursor_is_none()
            && cur.realm().binding_cells().generation() == active.realm_binding_generation
            && let Some(cell) = meta.local_upvalue_cell(slot)
            && cell.copy_value_into(dst)
        {
            return true;
        }
        if meta.fast_global_guards(active)
            && let Some(Some(cache)) = meta.bytecode().reg_code.local_global_caches.get(slot)
        {
            return cache.try_load_into(cur.realm(), dst);
        }
        return false;
    }
    if (flags & FAST_CAPTURED_CELLS) != 0 && slot < FAST_RECEIVED_INDEX_BITS {
        let idx = cur.bytecode().fast_received_index[slot];
        if idx != u8::MAX
            && let Some(owner) = cur.callee_fn()
            && let Some(cell) = owner.upvalues.get(usize::from(idx))
        {
            return cell.copy_value_into(dst);
        }
    }
    if slot < 128 && (flags & DIRECT_EVAL_WITH_STACK) == 0 {
        let meta = cur.meta();
        let bit = 1_u128 << slot;
        if !active.has_binding_scope()
            && !meta.bytecode().contains_direct_eval()
            && meta.scope_cursor_is_none()
            && ((flags & (READONLY_UPVALUES | DIRECT_MUTABLE_UPVALUES)) != 0
                || (active.initialized_mutable_slots & bit) != 0
                || ((active.realm_binding_slots & bit) != 0
                    && cur.realm().binding_cells().generation() == active.realm_binding_generation))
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

#[inline(always)]
fn is_fast_object_receiver(value: &Value) -> bool {
    if let Some(object) = value.as_object() {
        !crate::symbol::is_symbol_primitive(object)
    } else {
        value.as_array().is_some() || value.as_function().is_some()
    }
}

pub(in crate::bytecode) const FAST_BORROWED_CALLEE: u8 = 1 << 0;
pub(in crate::bytecode) const FAST_IS_ROOT: u8 = 1 << 1;
pub(in crate::bytecode) const FAST_OWNED_ACTIVE: u8 = 1 << 2;
pub(in crate::bytecode) const FAST_DEPTH_ZERO: u8 = 1 << 3;

/// Compact frame record stored in `FrameStorage::fast_frames` for in-dispatch
/// JS->JS call/return switching.
#[repr(C)]
#[derive(Clone, Copy)]
pub(in crate::bytecode) struct FastFrame {
    pub(super) regs_ptr: *mut Value,
    pub(super) active_ptr: *mut ActiveFrameCache,
    pub(super) resume_pc: *const RegInst,
    pub(super) bytecode: *const Bytecode,
    pub(super) realm: *const Realm,
    pub(super) header: *const FrameHeader,
    pub(super) root_env: *const ActivationContext,
    pub(super) callee_val_ptr: *const Value,
    pub(super) regs_base_idx: u32,
    pub(super) callee_source_slot: u32,
    pub(super) header_flags: u32,
    pub(super) argc: u32,
    pub(super) written_ranges: [(u16, u16); 2],
    pub(super) width: u16,
    pub(super) dst: u16,
    pub(super) written_range_count: u8,
    pub(super) fast_flags: u8,
}

impl FastFrame {
    pub(in crate::bytecode) const fn zeroed() -> Self {
        Self {
            regs_ptr: std::ptr::null_mut(),
            active_ptr: std::ptr::null_mut(),
            resume_pc: std::ptr::null(),
            bytecode: std::ptr::null(),
            realm: std::ptr::null(),
            header: std::ptr::null(),
            root_env: std::ptr::null(),
            callee_val_ptr: std::ptr::null(),
            regs_base_idx: 0,
            callee_source_slot: 0,
            header_flags: 0,
            argc: 0,
            written_ranges: [(0, 0), (0, 0)],
            width: 0,
            dst: NO_REG,
            written_range_count: 0,
            fast_flags: 0,
        }
    }

    #[inline(always)]
    fn verified_insts<'c>(&self) -> &'c VerifiedInsts {
        // SAFETY: `self.bytecode` is valid for `'c` while this `FastFrame` is active (Invariant 4).
        unsafe { &(&*self.bytecode).reg_code.insts }
    }

    #[inline(always)]
    pub(in crate::bytecode::vm) fn code_ref<'s, 'c>(&self) -> CodeRef<'s, 'c> {
        let verified = self.verified_insts();
        CodeRef {
            base: verified.as_ptr(),
            #[cfg(debug_assertions)]
            len: verified.insts.len(),
            _marker: PhantomData,
        }
    }

    #[inline(always)]
    pub(in crate::bytecode::vm) fn tables<'s, 'c>(&self) -> VerifiedTables<'s, 'c> {
        VerifiedTables {
            verified: self.verified_insts(),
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
        self.realm().atoms()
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
    ptr: NonNull<ActiveFrameCache>,
    _marker: PhantomData<(Brand<'s>, &'c ActiveFrameCache)>,
}

impl<'s, 'c> ActiveRef<'s, 'c> {
    #[inline(always)]
    pub(in crate::bytecode::vm) fn get(&self) -> &'c ActiveFrameCache {
        // SAFETY: `self.ptr` points either to `vm_active` (depth 0) or immutable
        // `DirectLeafTemplate::clean_active` (depth > 0), live for `'c` (Invariant 1).
        unsafe { self.ptr.as_ref() }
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
    pub(in crate::bytecode::vm) fn domain(&self) -> &'c AtomDomain {
        self.get().domain()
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
    pub(in crate::bytecode::vm) fn is_depth_zero(&self) -> bool {
        (self.get().fast_flags & FAST_DEPTH_ZERO) != 0
    }

    #[inline(always)]
    pub(in crate::bytecode::vm) fn active_ref(&self) -> ActiveRef<'s, 'c> {
        let ptr = self.get().active_ptr;
        debug_assert!(!ptr.is_null());
        ActiveRef {
            // SAFETY: Every active `FastFrame::active_ptr` is non-null (Invariant 1).
            ptr: unsafe { NonNull::new_unchecked(ptr) },
            _marker: PhantomData,
        }
    }

    #[inline(always)]
    pub(in crate::bytecode::vm) fn active_access(&self) -> ActiveAccess<'_> {
        let f = self.get();
        if (f.fast_flags & FAST_OWNED_ACTIVE) != 0 {
            // SAFETY: `FAST_OWNED_ACTIVE` is set only for frames owning an
            // exclusively borrowed `ActiveFrameCache` (depth-0 `vm_active`,
            // Invariant 1), and `active_ptr` retains its mutable provenance.
            ActiveAccess::Unique(unsafe { &mut *f.active_ptr })
        } else {
            // SAFETY: Without `FAST_OWNED_ACTIVE`, `active_ptr` points to
            // immutable `DirectLeafTemplate::clean_active` (Invariant 1).
            ActiveAccess::Shared(unsafe { &*f.active_ptr })
        }
    }

    #[inline(always)]
    pub(in crate::bytecode::vm) fn resume_pc(&self) -> Pc<'s> {
        Pc(self.get().resume_pc, Brand::new())
    }

    #[inline(always)]
    pub(in crate::bytecode::vm) fn apply_regs<'r>(&self, regs: &mut RegWindow<'s, 'r>) {
        let f = self.get();
        debug_assert!(!f.regs_ptr.is_null());
        // SAFETY: Every active `FastFrame::regs_ptr` lies within `storage.registers` (Invariant 2).
        regs.base = unsafe { NonNull::new_unchecked(f.regs_ptr) };
        #[cfg(debug_assertions)]
        {
            regs.len = usize::from(f.width);
        }
    }
}

/// Segment-scoped fast-call context passed into `Vm::dispatch`.
pub(in crate::bytecode) struct FastCtx<'c> {
    frame_base: *mut FastFrame,
    frame_limit: *mut FastFrame,
    fast_actives_base: *mut ActiveFrameCache,
    regs_end: *mut Value,
    js_frames: &'c Cell<usize>,
    max_js_frames: usize,
    interrupt_state: &'c Cell<u8>,
    allow_fast_calls: bool,
}

impl<'c> FastCtx<'c> {
    #[inline(always)]
    pub(in crate::bytecode) fn interrupt_state(&self) -> &'c Cell<u8> {
        self.interrupt_state
    }

    #[inline(always)]
    pub(in crate::bytecode) fn js_frames(&self) -> &'c Cell<usize> {
        self.js_frames
    }

    #[inline(always)]
    pub(in crate::bytecode) fn max_js_frames(&self) -> usize {
        self.max_js_frames
    }

    #[inline(always)]
    pub(in crate::bytecode) fn allow_fast_calls(&self) -> bool {
        self.allow_fast_calls
    }

    #[inline(always)]
    pub(in crate::bytecode::vm) fn fast_depth<'s>(&self, frame: FrameRef<'s, 'c>) -> usize {
        // SAFETY: `frame.ptr` is always in `[frame_base, frame_limit]` within
        // the non-reallocated `storage.fast_frames` buffer (Invariant 7).
        let depth = unsafe { frame.ptr.as_ptr().offset_from(self.frame_base) };
        debug_assert!(depth >= 0);
        depth as usize
    }

    /// Cold path for `install_callee_active_and_flags`: populates the per-depth
    /// `storage.fast_actives` slot for frames needing owned `ActiveFrameCache`
    /// state (`!static_active_safe`, `DIRECT_MUTABLE_UPVALUES`, or
    /// `realm_upvalue_slots != 0`), keeping the hot static-active trampolines
    /// free of a 136-byte stack frame copy.
    ///
    /// # Safety
    /// `next_ptr` must lie in `(self.frame_base, self.frame_limit]` so its
    /// depth indexes a valid disjoint slot in `storage.fast_actives`.
    #[inline(never)]
    unsafe fn install_owned_callee_active(
        &self,
        next_ptr: *mut FastFrame,
        tpl: &DirectLeafTemplate,
        init_mutable: u128,
        realm_binding_slots: u128,
    ) -> *mut ActiveFrameCache {
        // SAFETY: `next_ptr` is within `(self.frame_base, self.frame_limit]` and
        // `storage.fast_actives.len() >= storage.fast_frames.len()` (Invariant 7).
        unsafe {
            let next_depth = next_ptr.offset_from(self.frame_base) as usize;
            let slot = self.fast_actives_base.add(next_depth);
            *slot = tpl.clean_active;
            (*slot).initialized_mutable_slots = init_mutable;
            (*slot).realm_binding_slots = realm_binding_slots;
            slot
        }
    }

    /// Computes callee `header_flags`, `active_ptr`, and `FAST_OWNED_ACTIVE`
    /// flag for an admitted `FAST_CALL_IN_DISPATCH` callee at `next_ptr`.
    ///
    /// # Safety
    /// `next_ptr` must lie in `(self.frame_base, self.frame_limit]` so its
    /// depth indexes a valid disjoint slot in `storage.fast_actives`.
    #[inline(always)]
    unsafe fn install_callee_active_and_flags(
        &self,
        next_ptr: *mut FastFrame,
        func: &Function,
        tpl: &DirectLeafTemplate,
        raw_kind: u8,
    ) -> (u32, *mut ActiveFrameCache, u8) {
        let base_kind = raw_kind & FAST_CALL_KIND_MASK;
        debug_assert!(matches!(
            base_kind,
            FAST_CALL_NO_UPVALUES
                | FAST_CALL_READONLY_UPVALUES
                | FAST_CALL_DIRECT_MUTABLE_UPVALUES
                | FAST_CALL_SLOPPY_DIRECT
        ));
        let (kind_flag, init_mutable, realm_binding_slots) =
            if base_kind == FAST_CALL_READONLY_UPVALUES {
                (
                    READONLY_UPVALUES | FAST_CAPTURED_CELLS,
                    0_u128,
                    func.realm_upvalue_slots & tpl.received_upvalue_mask,
                )
            } else if base_kind >= FAST_CALL_DIRECT_MUTABLE_UPVALUES {
                (
                    DIRECT_MUTABLE_UPVALUES | FAST_CAPTURED_CELLS,
                    if func.has_initialized_mutable_upvalues() {
                        tpl.initialized_mutable_cells
                    } else {
                        0_u128
                    },
                    func.realm_upvalue_slots & tpl.received_upvalue_mask,
                )
            } else {
                (0_u32, 0_u128, 0_u128)
            };
        let mut callee_flags = CLEAN_SIMPLE | kind_flag;
        if func.is_strict {
            callee_flags |= STRICT;
        }
        if func.lexical_this {
            callee_flags |= LEXICAL_THIS;
        }
        if tpl.static_active_safe && init_mutable == 0 && realm_binding_slots == 0 {
            (
                callee_flags,
                std::ptr::from_ref(&tpl.clean_active).cast_mut(),
                0,
            )
        } else {
            // SAFETY: Caller satisfies `install_owned_callee_active`'s contract.
            let active_slot = unsafe {
                self.install_owned_callee_active(next_ptr, tpl, init_mutable, realm_binding_slots)
            };
            (callee_flags, active_slot, FAST_OWNED_ACTIVE)
        }
    }

    /// Evaluates a pure native builtin in place without materializing the
    /// active fast chain, resuming the caller at `after_pc`.
    ///
    /// # Safety
    /// `frame_ptr` is a live `FastFrame` and `dst` is either `NO_REG` or `< cur.width`.
    #[inline(never)]
    unsafe fn try_fast_native_values_in_frame<'s>(
        &self,
        frame_ptr: *mut FastFrame,
        after_pc: AfterPc<'s>,
        func: &Function,
        args: &mut [Value],
        dst: u16,
    ) -> Option<FrameRef<'s, 'c>> {
        // SAFETY: Caller verified `frame_ptr` and `dst` bounds.
        unsafe {
            let cur = &mut *frame_ptr;
            let result = try_fast_native_borrowed_args_values(cur.realm(), func, args)?;
            if dst != NO_REG {
                store_slot(&mut *cur.regs_ptr.add(usize::from(dst)), result);
            }
            cur.resume_pc = after_pc.0;
            Some(FrameRef::from_ptr(frame_ptr))
        }
    }

    /// # Safety
    /// `frame_ptr` is a live `FastFrame` and `arg0`, `arg1`, `dst` are in bounds.
    #[allow(clippy::too_many_arguments)]
    #[inline(never)]
    unsafe fn try_fast_native_local_in_frame<'s>(
        &self,
        frame_ptr: *mut FastFrame,
        after_pc: AfterPc<'s>,
        func: &Function,
        arg0: usize,
        arg1: usize,
        argc: usize,
        dst: u16,
    ) -> Option<FrameRef<'s, 'c>> {
        // SAFETY: Caller verified `frame_ptr`, `arg0`, `arg1`, and `dst` bounds.
        unsafe {
            let cur = &*frame_ptr;
            let mut buf = [Value::undefined(), Value::undefined()];
            if argc >= 1 {
                buf[0] = clone_local_value(&*cur.regs_ptr.add(arg0));
                if argc >= 2 {
                    buf[1] = clone_local_value(&*cur.regs_ptr.add(arg1));
                }
            }
            self.try_fast_native_values_in_frame(frame_ptr, after_pc, func, &mut buf[..argc], dst)
        }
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
            if range_count == u8::MAX {
                clear_written_from_bytecode(regs_base, usize::from(cur.width), cur.bytecode);
            } else if range_count >= 1 {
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
            let args_fast = all_fast
                || (argc == 0
                    || (fast_read_slot_128(active_ref, arg0)
                        && (argc < 2 || fast_read_slot_128(active_ref, arg1))));
            let callee_fast = all_fast || fast_read_slot_128(active_ref, callee_slot);
            if callee_fast && args_fast {
                let regs_base = cur.regs_ptr;
                let callee_val_ptr = regs_base.add(callee_slot) as *const Value;
                let func = (*callee_val_ptr).as_function()?;
                if func.native_entry.is_some() {
                    return self.try_fast_native_local_in_frame(
                        frame_ptr, after_pc, func, arg0, arg1, argc, dst,
                    );
                }
                let raw_kind = func.fast_call_kind.get();
                if (raw_kind & FAST_CALL_IN_DISPATCH) == 0 {
                    if raw_kind == FAST_CALL_UNKNOWN {
                        return self.try_fast_call_local_slow(
                            frame_ptr,
                            after_pc,
                            callee_slot,
                            arg0,
                            arg1,
                            argc,
                            dst,
                        );
                    }
                    return None;
                }
                if ((raw_kind & FAST_CALL_NO_THIS) == 0 && (!func.is_strict || func.lexical_this))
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
                let next_ptr = frame_ptr.add(1);
                let (callee_flags, callee_active_ptr, active_flag) =
                    self.install_callee_active_and_flags(next_ptr, func, tpl, raw_kind);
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
                *next_ptr = FastFrame {
                    regs_ptr: callee_regs_ptr,
                    active_ptr: callee_active_ptr,
                    resume_pc: bc.reg_code.insts.as_ptr(),
                    bytecode: bc as *const Bytecode,
                    realm: realm as *const Realm,
                    header: std::ptr::null(),
                    root_env: std::ptr::null(),
                    callee_val_ptr,
                    regs_base_idx: cur.regs_base_idx + cur.width as u32 + PREFIX as u32,
                    callee_source_slot: cur.regs_base_idx + callee_slot as u32,
                    header_flags: callee_flags,
                    argc: argc as u32,
                    written_ranges: tpl.written_ranges_inline,
                    width: tpl.num_registers,
                    dst,
                    written_range_count: tpl.written_range_count,
                    fast_flags: FAST_BORROWED_CALLEE | active_flag,
                };
                self.js_frames.set(js_frames + 1);
                crate::diagnostics::count!(ordinary_call_attempts);
                crate::diagnostics::count!(direct_leaf_frames);
                crate::diagnostics::count!(same_vm_frame_entries);
                crate::diagnostics::count!(in_dispatch_fast_calls);
                return Some(FrameRef::from_ptr(next_ptr));
            }
            // Direct `FAST_CAPTURED_CELLS` received-upvalue path (Mechanism 1):
            // single `Function::clone()`, zero `[Value; 2]` staging, shared helper.
            if args_fast
                && (cur.header_flags & FAST_CAPTURED_CELLS) != 0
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
                        if plain_call_admits_in_dispatch(f, rk) {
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
            self.try_fast_call_local_slow(frame_ptr, after_pc, callee_slot, arg0, arg1, argc, dst)
        }
    }

    /// Cold-path `CallLocal` resolver for captured-cell / global-root-script
    /// callees or arguments and native callees.
    ///
    /// # Safety
    /// Caller verified `frame_ptr < self.frame_limit`, `js_frames < max_js_frames`,
    /// and all register bounds against `cur.width`.
    #[allow(clippy::too_many_arguments)]
    #[inline(never)]
    unsafe fn try_fast_call_local_slow<'s>(
        &self,
        frame_ptr: *mut FastFrame,
        after_pc: AfterPc<'s>,
        callee_slot: usize,
        arg0: usize,
        arg1: usize,
        argc: usize,
        dst: u16,
    ) -> Option<FrameRef<'s, 'c>> {
        // SAFETY: Preconditions established by `try_fast_call_local`.
        unsafe {
            let cur = &*frame_ptr;
            let active_ref = &*cur.active_ptr;
            // Direct `HAS_GLOBAL_ROOT` top-level `function`/`var` call fast path:
            // checks global guards once, resolves callee + args directly from
            // `cold.local_upvalues` / `regs` into `callee_regs_ptr` without
            // `load_local_value_for_call`, `[Value; 2]` staging, or
            // `push_owned_values_frame`.
            let rslots = active_ref.realm_binding_slots;
            if (cur.header_flags & HAS_GLOBAL_ROOT) != 0 && bit_in_u128(rslots, callee_slot) {
                let meta = cur.meta();
                if !meta.fast_global_guards(active_ref) {
                    return None;
                }
                if !meta.bytecode().contains_direct_eval()
                    && cur.realm().binding_cells().generation()
                        == active_ref.realm_binding_generation
                    && let Some(upvalues) = meta.cold_local_upvalues()
                    && let Some(cell) = upvalues.get(callee_slot).and_then(Option::as_ref)
                {
                    let maybe_func = {
                        let guard = cell.borrow_state();
                        if let crate::binding::BindingState::Initialized(val) = &*guard
                            && let Some(f) = val.as_function()
                        {
                            let rk = f.fast_call_kind.get();
                            plain_call_admits_in_dispatch(f, rk).then(|| (f.clone(), rk))
                        } else {
                            None
                        }
                    };
                    if let Some((func, raw_kind)) = maybe_func
                        && let Some(bc) = func.bytecode.as_deref()
                        && let Some(tpl) = bc.direct_leaf_template()
                    {
                        let cur_mut = &mut *frame_ptr;
                        let cur_width = usize::from(cur_mut.width);
                        let regs_base = cur_mut.regs_ptr;
                        let callee_width = usize::from(tpl.num_registers);
                        let avail_slots = self.regs_end.offset_from(regs_base) as usize;
                        if cur_width + PREFIX + callee_width <= avail_slots {
                            let callee_regs_ptr = regs_base.add(cur_width + PREFIX);
                            let param_base = usize::from(tpl.contiguous_param_base);
                            let copy_count = argc.min(usize::from(tpl.param_count));
                            let mut args_ok = true;
                            let mut wrote = 0usize;
                            let all_fast =
                                (active_ref.fast_local_flags & ALL_LOCALS_FAST_READ) != 0;
                            for (k, arg_slot) in [(0usize, arg0), (1usize, arg1)] {
                                if k >= argc {
                                    break;
                                }
                                if all_fast || fast_read_slot_128(active_ref, arg_slot) {
                                    if k < copy_count {
                                        store_into_undefined_slot(
                                            &mut *callee_regs_ptr.add(param_base + k),
                                            clone_local_value(&*regs_base.add(arg_slot)),
                                        );
                                        wrote += 1;
                                    }
                                } else if bit_in_u128(rslots, arg_slot)
                                    && let Some(arg_cell) =
                                        upvalues.get(arg_slot).and_then(Option::as_ref)
                                {
                                    if k < copy_count {
                                        if !arg_cell.copy_value_into(
                                            &mut *callee_regs_ptr.add(param_base + k),
                                        ) {
                                            args_ok = false;
                                            break;
                                        }
                                        wrote += 1;
                                    } else if !arg_cell.is_initialized() {
                                        args_ok = false;
                                        break;
                                    }
                                } else {
                                    args_ok = false;
                                    break;
                                }
                            }
                            if args_ok {
                                let next_ptr = frame_ptr.add(1);
                                let (callee_flags, callee_active_ptr, active_flag) = self
                                    .install_callee_active_and_flags(
                                        next_ptr, &func, tpl, raw_kind,
                                    );
                                let callee_code_base = bc.reg_code.insts.as_ptr();
                                let callee_bc_ptr = bc as *const Bytecode;
                                let callee_realm_ptr = func.creation_realm() as *const Realm;
                                let written_ranges = tpl.written_ranges_inline;
                                let written_range_count = tpl.written_range_count;
                                cur_mut.resume_pc = after_pc.0;
                                let prefix0_ptr = callee_regs_ptr.sub(PREFIX);
                                store_into_undefined_slot(&mut *prefix0_ptr, Value::function(func));
                                let callee_base_idx =
                                    cur_mut.regs_base_idx + cur_mut.width as u32 + PREFIX as u32;
                                *next_ptr = FastFrame {
                                    regs_ptr: callee_regs_ptr,
                                    active_ptr: callee_active_ptr,
                                    resume_pc: callee_code_base,
                                    bytecode: callee_bc_ptr,
                                    realm: callee_realm_ptr,
                                    header: std::ptr::null(),
                                    root_env: std::ptr::null(),
                                    callee_val_ptr: prefix0_ptr,
                                    regs_base_idx: callee_base_idx,
                                    callee_source_slot: callee_base_idx - PREFIX as u32,
                                    header_flags: callee_flags,
                                    argc: argc as u32,
                                    written_ranges,
                                    width: callee_width as u16,
                                    dst,
                                    written_range_count,
                                    fast_flags: active_flag,
                                };
                                self.js_frames.set(self.js_frames.get() + 1);
                                crate::diagnostics::count!(ordinary_call_attempts);
                                crate::diagnostics::count!(direct_leaf_frames);
                                crate::diagnostics::count!(same_vm_frame_entries);
                                crate::diagnostics::count!(in_dispatch_fast_calls);
                                return Some(FrameRef::from_ptr(next_ptr));
                            }
                            for k in 0..wrote {
                                clear_slot(&mut *callee_regs_ptr.add(param_base + k));
                            }
                        }
                    }
                }
            }
            self.try_fast_call_local_cold(frame_ptr, after_pc, callee_slot, arg0, arg1, argc, dst)
        }
    }

    #[cold]
    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    unsafe fn try_fast_call_local_cold<'s>(
        &self,
        frame_ptr: *mut FastFrame,
        after_pc: AfterPc<'s>,
        callee_slot: usize,
        arg0: usize,
        arg1: usize,
        argc: usize,
        dst: u16,
    ) -> Option<FrameRef<'s, 'c>> {
        // SAFETY: Preconditions established by `try_fast_call_local`.
        unsafe {
            let cur = &*frame_ptr;
            let active_ref = &*cur.active_ptr;
            let action = if (active_ref.fast_local_flags & ALL_LOCALS_FAST_READ) != 0
                || fast_read_slot_128(active_ref, callee_slot)
            {
                classify_borrowed_callee(&*cur.regs_ptr.add(callee_slot))
            } else if (cur.header_flags & HAS_GLOBAL_ROOT) != 0 {
                let meta = cur.meta();
                if !meta.fast_global_guards(active_ref) {
                    return None;
                }
                if callee_slot < 128
                    && !meta.bytecode().contains_direct_eval()
                    && (active_ref.realm_binding_slots & (1_u128 << callee_slot)) != 0
                    && cur.realm().binding_cells().generation()
                        == active_ref.realm_binding_generation
                    && let Some(cell) = meta.local_upvalue_cell(callee_slot)
                {
                    let guard = cell.borrow_state();
                    if let crate::binding::BindingState::Initialized(val) = &*guard {
                        classify_borrowed_callee(val)
                    } else {
                        return None;
                    }
                } else if let Some(Some(cache)) = meta
                    .bytecode()
                    .reg_code
                    .local_global_caches
                    .get(callee_slot)
                {
                    cache.load_borrowed_callee(cur.realm())?
                } else {
                    return None;
                }
            } else {
                let mut callee_val = Value::undefined();
                if !load_local_value_for_call(cur, active_ref, callee_slot, &mut callee_val) {
                    return None;
                }
                classify_borrowed_callee(&callee_val)
            };

            let mut arg_vals = [Value::undefined(), Value::undefined()];
            if argc >= 1 {
                if !load_local_value_for_call(cur, active_ref, arg0, &mut arg_vals[0]) {
                    return None;
                }
                if argc >= 2 && !load_local_value_for_call(cur, active_ref, arg1, &mut arg_vals[1])
                {
                    return None;
                }
            }

            match action {
                BorrowedCalleeAction::Native(func) => self.try_fast_native_values_in_frame(
                    frame_ptr,
                    after_pc,
                    &func,
                    &mut arg_vals[..argc],
                    dst,
                ),
                BorrowedCalleeAction::JsLeaf { func, kind } => {
                    if !plain_call_admits_in_dispatch(&func, kind) {
                        return None;
                    }
                    self.push_owned_values_frame(
                        frame_ptr, after_pc, func, kind, arg_vals, argc, dst,
                    )
                }
                BorrowedCalleeAction::NotFast => None,
            }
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
            let cur_bc = &*cur.bytecode;
            let cache = cur_bc.reg_code.global_caches().get(str_idx)?;
            let meta = cur.meta();
            if !meta.can_fast_read_global(active_ref, cache) {
                return None;
            }
            let action = cache.load_borrowed_callee(cur.realm())?;
            let args_fast = (active_ref.fast_local_flags & ALL_LOCALS_FAST_READ) != 0
                || (argc == 0
                    || (fast_read_slot_128(active_ref, arg0)
                        && (argc < 2 || fast_read_slot_128(active_ref, arg1))));
            match action {
                BorrowedCalleeAction::JsLeaf { func, kind } => {
                    if !plain_call_admits_in_dispatch(&func, kind) {
                        return None;
                    }
                    if args_fast {
                        self.push_owned_borrowed_args_frame(
                            frame_ptr, after_pc, func, kind, arg0, arg1, argc, dst,
                        )
                    } else {
                        self.try_fast_call_global_cold_args(
                            frame_ptr, after_pc, func, kind, arg0, arg1, argc, dst,
                        )
                    }
                }
                BorrowedCalleeAction::Native(func) => {
                    if args_fast {
                        self.try_fast_native_local_in_frame(
                            frame_ptr, after_pc, &func, arg0, arg1, argc, dst,
                        )
                    } else {
                        self.try_fast_native_cold_args_in_frame(
                            frame_ptr, after_pc, &func, arg0, arg1, argc, dst,
                        )
                    }
                }
                BorrowedCalleeAction::NotFast => None,
            }
        }
    }

    /// Shared out-of-line owned-callee push with direct register-to-register
    /// argument copy (used by both `try_fast_call_local`'s `FAST_CAPTURED_CELLS`
    /// received-upvalue fast path and `try_fast_call_global`, avoiding any
    /// intermediate `[Value; 2]` staging buffer or drop glue).
    ///
    /// # Safety
    /// Caller verified `frame_ptr < self.frame_limit`, `arg0`/`arg1`/`dst`
    /// bounds, `plain_call_admits_in_dispatch`, and `js_frames < max_js_frames`.
    #[allow(clippy::too_many_arguments)]
    #[inline(never)]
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
            let next_ptr = frame_ptr.add(1);
            let (
                callee_width,
                callee_code_base,
                callee_bc_ptr,
                callee_realm_ptr,
                callee_flags,
                callee_active_ptr,
                active_flag,
                param_count,
                param_base,
                written_ranges,
                written_range_count,
            ) = {
                let bc = func.bytecode.as_deref()?;
                let tpl = bc.direct_leaf_template()?;
                let callee_width = usize::from(tpl.num_registers);
                let avail_slots = self.regs_end.offset_from(regs_base) as usize;
                if cur_width + PREFIX + callee_width > avail_slots {
                    return None;
                }
                let (callee_flags, callee_active_ptr, active_flag) =
                    self.install_callee_active_and_flags(next_ptr, &func, tpl, raw_kind);
                let realm = func.creation_realm();
                (
                    callee_width,
                    bc.reg_code.insts.as_ptr(),
                    bc as *const Bytecode,
                    realm as *const Realm,
                    callee_flags,
                    callee_active_ptr,
                    active_flag,
                    usize::from(tpl.param_count),
                    usize::from(tpl.contiguous_param_base),
                    tpl.written_ranges_inline,
                    tpl.written_range_count,
                )
            };
            let callee_regs_ptr = regs_base.add(cur_width + PREFIX);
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
            let callee_base_idx = cur.regs_base_idx + cur.width as u32 + PREFIX as u32;
            *next_ptr = FastFrame {
                regs_ptr: callee_regs_ptr,
                active_ptr: callee_active_ptr,
                resume_pc: callee_code_base,
                bytecode: callee_bc_ptr,
                realm: callee_realm_ptr,
                header: std::ptr::null(),
                root_env: std::ptr::null(),
                callee_val_ptr: prefix0_ptr,
                regs_base_idx: callee_base_idx,
                callee_source_slot: callee_base_idx - PREFIX as u32,
                header_flags: callee_flags,
                argc: argc as u32,
                written_ranges,
                width: callee_width as u16,
                dst,
                written_range_count,
                fast_flags: active_flag,
            };
            self.js_frames.set(self.js_frames.get() + 1);
            crate::diagnostics::count!(ordinary_call_attempts);
            crate::diagnostics::count!(direct_leaf_frames);
            crate::diagnostics::count!(same_vm_frame_entries);
            crate::diagnostics::count!(in_dispatch_fast_calls);
            Some(FrameRef::from_ptr(next_ptr))
        }
    }

    /// # Safety
    /// Caller verified `frame_ptr < self.frame_limit`, bounds, `plain_call_admits_in_dispatch`,
    /// and `js_frames < max_js_frames`.
    #[allow(clippy::too_many_arguments)]
    #[cold]
    #[inline(never)]
    unsafe fn try_fast_call_global_cold_args<'s>(
        &self,
        frame_ptr: *mut FastFrame,
        after_pc: AfterPc<'s>,
        func: Function,
        kind: u8,
        arg0: usize,
        arg1: usize,
        argc: usize,
        dst: u16,
    ) -> Option<FrameRef<'s, 'c>> {
        // SAFETY: Caller established preconditions.
        unsafe {
            let cur = &*frame_ptr;
            let active_ref = &*cur.active_ptr;
            let mut arg_vals = [Value::undefined(), Value::undefined()];
            if argc >= 1 && !load_local_value_for_call(cur, active_ref, arg0, &mut arg_vals[0]) {
                return None;
            }
            if argc >= 2 && !load_local_value_for_call(cur, active_ref, arg1, &mut arg_vals[1]) {
                return None;
            }
            self.push_owned_values_frame(frame_ptr, after_pc, func, kind, arg_vals, argc, dst)
        }
    }

    /// # Safety
    /// Caller verified `frame_ptr` is live and `arg0`, `arg1`, `dst` are in bounds.
    #[allow(clippy::too_many_arguments)]
    #[cold]
    #[inline(never)]
    unsafe fn try_fast_native_cold_args_in_frame<'s>(
        &self,
        frame_ptr: *mut FastFrame,
        after_pc: AfterPc<'s>,
        func: &Function,
        arg0: usize,
        arg1: usize,
        argc: usize,
        dst: u16,
    ) -> Option<FrameRef<'s, 'c>> {
        // SAFETY: Caller established preconditions.
        unsafe {
            let cur = &*frame_ptr;
            let active_ref = &*cur.active_ptr;
            let mut arg_vals = [Value::undefined(), Value::undefined()];
            if argc >= 1 && !load_local_value_for_call(cur, active_ref, arg0, &mut arg_vals[0]) {
                return None;
            }
            if argc >= 2 && !load_local_value_for_call(cur, active_ref, arg1, &mut arg_vals[1]) {
                return None;
            }
            self.try_fast_native_values_in_frame(
                frame_ptr,
                after_pc,
                func,
                &mut arg_vals[..argc],
                dst,
            )
        }
    }

    /// # Safety
    /// Caller verified `frame_ptr < self.frame_limit`, `dst` bounds,
    /// `plain_call_admits_in_dispatch`, and `js_frames < max_js_frames`.
    #[allow(clippy::too_many_arguments)]
    #[inline(never)]
    unsafe fn push_owned_values_frame<'s>(
        &self,
        frame_ptr: *mut FastFrame,
        after_pc: AfterPc<'s>,
        func: Function,
        raw_kind: u8,
        mut arg_vals: [Value; 2],
        argc: usize,
        dst: u16,
    ) -> Option<FrameRef<'s, 'c>> {
        // SAFETY: Preconditions established by caller; `avail_slots` checked before `add`.
        unsafe {
            let cur = &mut *frame_ptr;
            let cur_width = usize::from(cur.width);
            let regs_base = cur.regs_ptr;
            let next_ptr = frame_ptr.add(1);
            let (
                callee_width,
                callee_code_base,
                callee_bc_ptr,
                callee_realm_ptr,
                callee_flags,
                callee_active_ptr,
                active_flag,
                param_count,
                param_base,
                written_ranges,
                written_range_count,
            ) = {
                let bc = func.bytecode.as_deref()?;
                let tpl = bc.direct_leaf_template()?;
                let callee_width = usize::from(tpl.num_registers);
                let avail_slots = self.regs_end.offset_from(regs_base) as usize;
                if cur_width + PREFIX + callee_width > avail_slots {
                    return None;
                }
                let (callee_flags, callee_active_ptr, active_flag) =
                    self.install_callee_active_and_flags(next_ptr, &func, tpl, raw_kind);
                let realm = func.creation_realm();
                (
                    callee_width,
                    bc.reg_code.insts.as_ptr(),
                    bc as *const Bytecode,
                    realm as *const Realm,
                    callee_flags,
                    callee_active_ptr,
                    active_flag,
                    usize::from(tpl.param_count),
                    usize::from(tpl.contiguous_param_base),
                    tpl.written_ranges_inline,
                    tpl.written_range_count,
                )
            };
            let callee_regs_ptr = regs_base.add(cur_width + PREFIX);
            cur.resume_pc = after_pc.0;
            let prefix0_ptr = callee_regs_ptr.sub(PREFIX);
            store_into_undefined_slot(&mut *prefix0_ptr, Value::function(func));

            let copy_count = argc.min(param_count);
            if copy_count >= 1 {
                debug_assert!(param_base + copy_count <= callee_width);
                let v0 = std::mem::replace(&mut arg_vals[0], Value::undefined());
                store_into_undefined_slot(&mut *callee_regs_ptr.add(param_base), v0);
                if copy_count >= 2 {
                    let v1 = std::mem::replace(&mut arg_vals[1], Value::undefined());
                    store_into_undefined_slot(&mut *callee_regs_ptr.add(param_base + 1), v1);
                }
            }
            let callee_base_idx = cur.regs_base_idx + cur.width as u32 + PREFIX as u32;
            *next_ptr = FastFrame {
                regs_ptr: callee_regs_ptr,
                active_ptr: callee_active_ptr,
                resume_pc: callee_code_base,
                bytecode: callee_bc_ptr,
                realm: callee_realm_ptr,
                header: std::ptr::null(),
                root_env: std::ptr::null(),
                callee_val_ptr: prefix0_ptr,
                regs_base_idx: callee_base_idx,
                callee_source_slot: callee_base_idx - PREFIX as u32,
                header_flags: callee_flags,
                argc: argc as u32,
                written_ranges,
                width: callee_width as u16,
                dst,
                written_range_count,
                fast_flags: active_flag,
            };
            self.js_frames.set(self.js_frames.get() + 1);
            crate::diagnostics::count!(ordinary_call_attempts);
            crate::diagnostics::count!(direct_leaf_frames);
            crate::diagnostics::count!(same_vm_frame_entries);
            crate::diagnostics::count!(in_dispatch_fast_calls);
            Some(FrameRef::from_ptr(next_ptr))
        }
    }

    /// Cold `FAST_CALL_UNKNOWN` resolution + retry for `try_fast_call_or_resolved`.
    /// Kept out of line as a terminal exit so resolving a first-time callee
    /// never extends register live ranges across the hot `Call`/`CallResolved` body.
    #[cold]
    #[inline(never)]
    fn resolve_and_retry_call_or_resolved<'s>(
        &self,
        frame: FrameRef<'s, 'c>,
        after_pc: AfterPc<'s>,
        raw: &RegInst,
        resolved: bool,
        func: &Function,
    ) -> Option<FrameRef<'s, 'c>> {
        let kind = resolve_fast_call_kind(func);
        debug_assert_ne!(kind, FAST_CALL_UNKNOWN);
        if (kind & FAST_CALL_IN_DISPATCH) == 0 {
            return None;
        }
        self.try_fast_call_or_resolved(frame, after_pc, raw, resolved)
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
            if (raw_kind & FAST_CALL_IN_DISPATCH) == 0 {
                if raw_kind == FAST_CALL_UNKNOWN {
                    return self
                        .resolve_and_retry_call_or_resolved(frame, after_pc, raw, resolved, func);
                }
                return None;
            }
            if func.lexical_scope_proof.get() != 0 {
                return None;
            }
            if resolved {
                if (raw_kind & FAST_CALL_NO_THIS) == 0
                    && !func.is_strict
                    && !is_fast_object_receiver(&*regs_base.add(base_reg))
                {
                    return None;
                }
            } else if (raw_kind & FAST_CALL_NO_THIS) == 0 && (!func.is_strict || func.lexical_this)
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
            let next_ptr = frame_ptr.add(1);
            let (mut callee_flags, callee_active_ptr, active_flag) =
                self.install_callee_active_and_flags(next_ptr, func, tpl, raw_kind);
            let callee_code_base = bc.reg_code.insts.as_ptr();
            let callee_bc_ptr = bc as *const Bytecode;
            let realm = func.creation_realm();
            let callee_realm_ptr = realm as *const Realm;
            let param_count = usize::from(tpl.param_count);
            let param_base = usize::from(tpl.contiguous_param_base);
            let written_ranges = tpl.written_ranges_inline;
            let written_range_count = tpl.written_range_count;

            // Commit: move callee (and optional receiver) into callee prefix.
            cur.resume_pc = after_pc.0;
            let callee_val = std::ptr::replace(regs_base.add(callee_reg), Value::undefined());
            let prefix0_ptr = callee_regs_ptr.sub(PREFIX);
            store_into_undefined_slot(&mut *prefix0_ptr, callee_val);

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
            *next_ptr = FastFrame {
                regs_ptr: callee_regs_ptr,
                active_ptr: callee_active_ptr,
                resume_pc: callee_code_base,
                bytecode: callee_bc_ptr,
                realm: callee_realm_ptr,
                header: std::ptr::null(),
                root_env: std::ptr::null(),
                callee_val_ptr: prefix0_ptr,
                regs_base_idx: callee_base_idx,
                callee_source_slot: callee_base_idx - PREFIX as u32,
                header_flags: callee_flags,
                argc: argc as u32,
                written_ranges,
                width: callee_width as u16,
                dst,
                written_range_count,
                fast_flags: active_flag,
            };
            self.js_frames.set(js_frames + 1);
            crate::diagnostics::count!(ordinary_call_attempts);
            crate::diagnostics::count!(direct_leaf_frames);
            crate::diagnostics::count!(same_vm_frame_entries);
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
            argc: header_ref.argc,
            written_ranges: [(0, 0), (0, 0)],
            width: width as u16,
            dst: header_ref.dst as u16,
            written_range_count: 0,
            fast_flags: FAST_OWNED_ACTIVE
                | FAST_DEPTH_ZERO
                | if is_root { FAST_IS_ROOT } else { 0 },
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
            // SAFETY: `vm_active_ptr` comes from `&mut ActiveFrameCache` (non-null).
            ptr: unsafe { NonNull::new_unchecked(vm_active_ptr) },
            _marker: PhantomData,
        },
        Pc(entry_ptr, brand),
    );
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

/// Materializes `1..=fast_depth` in-dispatch `FastFrame`s into `storage.frames`
/// when a nested fast frame exits `'dispatch` via `Miss` or `Interrupt`.
#[cold]
#[inline(never)]
pub(in crate::bytecode) fn materialize_fast_frames(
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
    // SAFETY: `f0.resume_pc` was derived from `(*f0.bytecode).reg_code.insts.as_ptr()`.
    let f0_pc = unsafe {
        f0.resume_pc
            .offset_from((*f0.bytecode).reg_code.insts.as_ptr())
    } as u32;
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
        // SAFETY: `ff.active_ptr` points either to `storage.fast_actives[d]`
        // (unmodified since segment exit) or immutable `DirectLeafTemplate::clean_active`.
        header.written = unsafe { (*ff.active_ptr).local_init_mask as u32 };
        header.pc = if d == fast_depth {
            exit_pc as u32
        } else {
            debug_assert!(!ff.resume_pc.is_null());
            // SAFETY: `ff.resume_pc` was derived from `(*ff.bytecode).reg_code.insts.as_ptr()`.
            unsafe {
                ff.resume_pc
                    .offset_from((*ff.bytecode).reg_code.insts.as_ptr()) as u32
            }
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
    // SAFETY: `top_ff.active_ptr` points either to `storage.fast_actives[fast_depth]`
    // (unmodified since segment exit) or immutable `DirectLeafTemplate::clean_active`.
    *vm_active = unsafe { *top_ff.active_ptr };
}

#[cfg(test)]
#[path = "fast_frame_tests.rs"]
mod tests;
