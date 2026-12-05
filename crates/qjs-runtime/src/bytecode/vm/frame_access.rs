//! Active-frame cache, cold-frame storage, and uniform frame accessors on [`Vm`].
//!
//! Invariant: `(header.flags & CLEAN_SIMPLE != 0) == header.cold.is_none()`.
//! Clean-simple frames (direct-leaf frames, including realm and direct-mutable
//! upvalues, with no scopes/try/with/eval) keep the low 32 bits of their live
//! `local_init_mask` in `header.written: u32` across calls and store zero heap
//! allocations. Bits 32 and above always equal `DirectLeafTemplate::local_init_mask`:
//! admission rejects any authoritative high slot not initialized at entry, and every
//! writer of a high bit demotes the frame. Any promotion or cold feature demotes the
//! frame into a pooled `Box<ColdFrame>`.

use std::{cell::RefCell, rc::Rc};

use crate::{
    Bytecode, Function, Value,
    binding::BindingCell,
    context::{ActivationContext, CallSlotRef, CreationContext},
    function::Realm,
};

use super::super::frame_bank::{
    CLEAN_SIMPLE, CLEAN_SIMPLE_INIT_MASK_BITS, DIRECT_EVAL_WITH_STACK, DIRECT_MUTABLE_UPVALUES,
    FrameHeader, HAS_GLOBAL_ROOT, HAS_MODULE_IMPORTS, PREFIX, READONLY_UPVALUES, REFERENCE_HOOKS,
    ROOT_FULL_ENV, STOP_AT_PROLOGUE, STRICT, store_slot,
};
use super::super::frame_program::FrameBytecode;
use super::super::reference_admission::AdmissionContext;
use super::super::vm_result::ResumeMode;
use super::super::vm_try::TryFrame;
use super::{NO_BINDING_SCOPE, Vm};

pub(in crate::bytecode) const ALL_LOCALS_FAST_READ: u8 = 1 << 0;
pub(in crate::bytecode) const ALL_LOCALS_FAST_ASSIGN: u8 = 1 << 1;

#[inline(always)]
pub(in crate::bytecode) fn all_locals_mask(num_locals: usize) -> u128 {
    if num_locals == 0 || num_locals > 128 {
        0
    } else if num_locals == 128 {
        u128::MAX
    } else {
        (1_u128 << num_locals) - 1
    }
}

#[inline(always)]
pub(in crate::bytecode) fn compute_fast_local_flags(
    all_mask: u128,
    fast_read: u128,
    fast_assign: u128,
) -> u8 {
    if all_mask == 0 || (fast_read & all_mask) != all_mask {
        return 0;
    }
    if (fast_assign & all_mask) == all_mask {
        ALL_LOCALS_FAST_READ | ALL_LOCALS_FAST_ASSIGN
    } else {
        ALL_LOCALS_FAST_READ
    }
}

/// Compact 40-byte low-64-slot local binding masks shared by `DirectLeafTemplate`
/// and `ActiveFrameCache` so `<= 64`-local `CLEAN_SIMPLE` transitions copy one
/// 40-byte block instead of 128 bytes of scalar `u128` fields.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[repr(C)]
pub(in crate::bytecode) struct LowLocalMasks {
    pub(in crate::bytecode) local_init: u64,
    pub(in crate::bytecode) fast_read: u64,
    pub(in crate::bytecode) fast_store: u64,
    pub(in crate::bytecode) fast_assign: u64,
    pub(in crate::bytecode) authoritative: u64,
}

impl LowLocalMasks {
    #[inline(always)]
    pub(in crate::bytecode) fn is_zero(&self) -> bool {
        (self.local_init | self.fast_read | self.fast_store | self.fast_assign | self.authoritative)
            == 0
    }
}

/// Hot-frame binding masks cached inline on [`Vm`] for the active top frame.
/// Never copied onto a caller stack for `CLEAN_SIMPLE` calls: only `pc` and
/// `low.local_init as u32` are flushed to the caller's 64-byte `FrameHeader`.
///
/// Layout invariant: the first 48 bytes hold the hot flags plus low-64-slot
/// masks; `extra_dirty` tracks whether the cold 80-byte tail (`high`,
/// `initialized_mutable_slots`, `realm_binding_slots`) may contain non-zero
/// bits:
/// - `0`: `high`, `initialized_mutable_slots`, and `realm_binding_slots` are all zero.
/// - `1`: `high` is all zero; upvalue masks may be non-zero.
/// - `2`: any cold mask may be non-zero.
#[derive(Clone, Copy)]
#[repr(C)]
pub(in crate::bytecode) struct ActiveFrameCache {
    pub(in crate::bytecode) slow_flags: u8,
    /// Bit 0 (`ALL_LOCALS_FAST_READ`): every local `0..num_locals` is authoritative and initialized.
    /// Bit 1 (`ALL_LOCALS_FAST_ASSIGN`): every local `0..num_locals` is also mutable.
    pub(in crate::bytecode) fast_local_flags: u8,
    pub(in crate::bytecode) extra_dirty: u8,
    pub(in crate::bytecode) _pad: u8,
    pub(in crate::bytecode) active_reference_count: u16,
    pub(in crate::bytecode) binding_scope_raw: u16,
    pub(in crate::bytecode) low: LowLocalMasks,
    pub(in crate::bytecode) high: LowLocalMasks,
    pub(in crate::bytecode) initialized_mutable_slots: u128,
    pub(in crate::bytecode) realm_binding_slots: u128,
    pub(in crate::bytecode) realm_binding_generation: u64,
}

impl Default for ActiveFrameCache {
    fn default() -> Self {
        Self {
            slow_flags: 0,
            fast_local_flags: 0,
            extra_dirty: 0,
            _pad: 0,
            active_reference_count: 0,
            binding_scope_raw: NO_BINDING_SCOPE,
            low: LowLocalMasks::default(),
            high: LowLocalMasks::default(),
            initialized_mutable_slots: 0,
            realm_binding_slots: 0,
            realm_binding_generation: 0,
        }
    }
}

impl ActiveFrameCache {
    #[inline(always)]
    #[allow(clippy::too_many_arguments)]
    pub(in crate::bytecode) fn from_full_masks(
        fast_local_flags: u8,
        active_reference_count: u16,
        binding_scope_raw: u16,
        local_init_mask: u128,
        fast_read_locals: u128,
        fast_store_locals: u128,
        fast_assign_locals: u128,
        authoritative_slots: u128,
        initialized_mutable_slots: u128,
        realm_binding_slots: u128,
        realm_binding_generation: u64,
    ) -> Self {
        let high = LowLocalMasks {
            local_init: (local_init_mask >> 64) as u64,
            fast_read: (fast_read_locals >> 64) as u64,
            fast_store: (fast_store_locals >> 64) as u64,
            fast_assign: (fast_assign_locals >> 64) as u64,
            authoritative: (authoritative_slots >> 64) as u64,
        };
        let extra_dirty = if !high.is_zero() {
            2
        } else if (initialized_mutable_slots | realm_binding_slots) != 0 {
            1
        } else {
            0
        };
        Self {
            slow_flags: 0,
            fast_local_flags,
            extra_dirty,
            _pad: 0,
            active_reference_count,
            binding_scope_raw,
            low: LowLocalMasks {
                local_init: local_init_mask as u64,
                fast_read: fast_read_locals as u64,
                fast_store: fast_store_locals as u64,
                fast_assign: fast_assign_locals as u64,
                authoritative: authoritative_slots as u64,
            },
            high,
            initialized_mutable_slots,
            realm_binding_slots,
            realm_binding_generation,
        }
    }

    #[cold]
    #[inline(never)]
    pub(in crate::bytecode) fn clear_extra_cold(&mut self) {
        self.high = LowLocalMasks::default();
        self.initialized_mutable_slots = 0;
        self.realm_binding_slots = 0;
        self.extra_dirty = 0;
    }

    #[cold]
    #[inline(never)]
    pub(in crate::bytecode) fn clear_high_cold(&mut self) {
        self.high = LowLocalMasks::default();
        self.extra_dirty = 1;
    }

    #[inline(always)]
    pub(in crate::bytecode) fn install_clean_low(
        &mut self,
        low: LowLocalMasks,
        fast_local_flags: u8,
    ) {
        if self.extra_dirty != 0 {
            self.clear_extra_cold();
        }
        self.slow_flags = 0;
        self.fast_local_flags = fast_local_flags;
        self.active_reference_count = 0;
        self.binding_scope_raw = NO_BINDING_SCOPE;
        self.low = low;
    }

    #[inline(always)]
    pub(in crate::bytecode) fn install_clean_low_with_upvalues(
        &mut self,
        low: LowLocalMasks,
        fast_local_flags: u8,
        initialized_mutable_slots: u128,
        realm_binding_slots: u128,
    ) {
        if self.extra_dirty == 2 {
            self.clear_high_cold();
        }
        self.slow_flags = 0;
        self.fast_local_flags = fast_local_flags;
        self.extra_dirty = 1;
        self.active_reference_count = 0;
        self.binding_scope_raw = NO_BINDING_SCOPE;
        self.low = low;
        self.initialized_mutable_slots = initialized_mutable_slots;
        self.realm_binding_slots = realm_binding_slots;
        self.realm_binding_generation = u64::MAX;
    }

    #[cold]
    #[inline(never)]
    pub(in crate::bytecode) fn install_clean_high_cold(
        &mut self,
        tpl: &super::super::ir::DirectLeafTemplate,
        initialized_mutable_slots: u128,
        realm_binding_slots: u128,
    ) {
        *self = Self::from_full_masks(
            tpl.fast_local_flags,
            0,
            NO_BINDING_SCOPE,
            tpl.local_init_mask,
            tpl.fast_read_locals,
            tpl.fast_store_locals,
            tpl.fast_assign_locals,
            tpl.base_authoritative_slots,
            initialized_mutable_slots,
            realm_binding_slots,
            u64::MAX,
        );
    }

    #[inline(always)]
    pub(in crate::bytecode) fn local_init_mask(&self) -> u128 {
        u128::from(self.low.local_init) | (u128::from(self.high.local_init) << 64)
    }

    #[inline(always)]
    pub(in crate::bytecode) fn fast_read_locals(&self) -> u128 {
        u128::from(self.low.fast_read) | (u128::from(self.high.fast_read) << 64)
    }

    #[inline(always)]
    pub(in crate::bytecode) fn fast_store_locals(&self) -> u128 {
        u128::from(self.low.fast_store) | (u128::from(self.high.fast_store) << 64)
    }

    #[inline(always)]
    pub(in crate::bytecode) fn fast_assign_locals(&self) -> u128 {
        u128::from(self.low.fast_assign) | (u128::from(self.high.fast_assign) << 64)
    }

    #[inline(always)]
    pub(in crate::bytecode) fn authoritative_slots(&self) -> u128 {
        u128::from(self.low.authoritative) | (u128::from(self.high.authoritative) << 64)
    }

    #[inline(always)]
    pub(in crate::bytecode) fn set_authoritative_slots(&mut self, value: u128) {
        self.low.authoritative = value as u64;
        let hi = (value >> 64) as u64;
        self.high.authoritative = hi;
        if hi != 0 {
            self.extra_dirty = 2;
        }
    }

    #[inline(always)]
    pub(in crate::bytecode) fn set_authoritative_bit(&mut self, slot: usize) {
        debug_assert!(slot < 128);
        if slot < 64 {
            self.low.authoritative |= 1_u64 << slot;
        } else {
            self.high.authoritative |= 1_u64 << (slot - 64);
            self.extra_dirty = 2;
        }
    }

    #[inline(always)]
    pub(in crate::bytecode) fn clear_authoritative_bit(&mut self, slot: usize) {
        debug_assert!(slot < 128);
        if slot < 64 {
            self.low.authoritative &= !(1_u64 << slot);
        } else {
            self.high.authoritative &= !(1_u64 << (slot - 64));
        }
    }

    #[inline(always)]
    pub(in crate::bytecode) fn set_local_init_bit(&mut self, slot: usize) {
        debug_assert!(slot < 128);
        if slot < 64 {
            self.low.local_init |= 1_u64 << slot;
        } else {
            self.high.local_init |= 1_u64 << (slot - 64);
            self.extra_dirty = 2;
        }
    }

    #[inline(always)]
    pub(in crate::bytecode) fn clear_local_init_bit(&mut self, slot: usize) {
        debug_assert!(slot < 128);
        if slot < 64 {
            self.low.local_init &= !(1_u64 << slot);
        } else {
            self.high.local_init &= !(1_u64 << (slot - 64));
        }
    }

    #[inline(always)]
    pub(in crate::bytecode) fn clear_local_fast_bit(&mut self, slot: usize) {
        debug_assert!(slot < 128);
        if slot < 64 {
            let clear = !(1_u64 << slot);
            self.low.local_init &= clear;
            self.low.fast_read &= clear;
            self.low.fast_assign &= clear;
        } else {
            let clear = !(1_u64 << (slot - 64));
            self.high.local_init &= clear;
            self.high.fast_read &= clear;
            self.high.fast_assign &= clear;
        }
    }

    #[inline(always)]
    pub(in crate::bytecode) fn local_init_bit(&self, slot: usize) -> bool {
        if slot < 64 {
            (self.low.local_init & (1_u64 << slot)) != 0
        } else {
            slot < 128 && (self.high.local_init & (1_u64 << (slot - 64))) != 0
        }
    }

    #[inline(always)]
    pub(in crate::bytecode) fn fast_read_bit(&self, slot: usize) -> bool {
        if slot < 64 {
            (self.low.fast_read & (1_u64 << slot)) != 0
        } else {
            slot < 128 && (self.high.fast_read & (1_u64 << (slot - 64))) != 0
        }
    }

    #[inline(always)]
    pub(in crate::bytecode) fn fast_store_bit(&self, slot: usize) -> bool {
        if slot < 64 {
            (self.low.fast_store & (1_u64 << slot)) != 0
        } else {
            slot < 128 && (self.high.fast_store & (1_u64 << (slot - 64))) != 0
        }
    }

    #[inline(always)]
    pub(in crate::bytecode) fn fast_assign_bit(&self, slot: usize) -> bool {
        if slot < 64 {
            (self.low.fast_assign & (1_u64 << slot)) != 0
        } else {
            slot < 128 && (self.high.fast_assign & (1_u64 << (slot - 64))) != 0
        }
    }

    #[cfg_attr(debug_assertions, inline(never))]
    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(in crate::bytecode) fn fast_read_slot_hot(&self, slot: usize) -> bool {
        (self.fast_local_flags & ALL_LOCALS_FAST_READ) != 0
            || (slot < 64 && (self.low.fast_read & (1_u64 << slot)) != 0)
    }

    #[cfg_attr(debug_assertions, inline(never))]
    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(in crate::bytecode) fn fast_read_two_hot(&self, s1: usize, s2: usize) -> bool {
        if (self.fast_local_flags & ALL_LOCALS_FAST_READ) != 0 {
            return true;
        }
        if (s1 | s2) < 64 {
            let mask = (1_u64 << s1) | (1_u64 << s2);
            return (self.low.fast_read & mask) == mask;
        }
        false
    }

    #[cfg_attr(debug_assertions, inline(never))]
    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(in crate::bytecode) fn fast_read_two_and_assign_hot(
        &self,
        s1: usize,
        s2: usize,
        dst: usize,
    ) -> bool {
        if (self.fast_local_flags & ALL_LOCALS_FAST_ASSIGN) != 0 {
            return true;
        }
        if (s1 | s2 | dst) < 64 {
            let read_mask = (1_u64 << s1) | (1_u64 << s2);
            return (self.low.fast_read & read_mask) == read_mask
                && (self.low.fast_assign & (1_u64 << dst)) != 0;
        }
        false
    }

    #[cfg_attr(debug_assertions, inline(never))]
    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(in crate::bytecode) fn fast_read_one_and_assign_hot(&self, src: usize, dst: usize) -> bool {
        if (self.fast_local_flags & ALL_LOCALS_FAST_ASSIGN) != 0 {
            return true;
        }
        if (src | dst) < 64 {
            return (self.low.fast_read & (1_u64 << src)) != 0
                && (self.low.fast_assign & (1_u64 << dst)) != 0;
        }
        false
    }

    #[cfg_attr(debug_assertions, inline(never))]
    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(in crate::bytecode) fn fast_read_opt_two_hot(
        &self,
        s1: usize,
        l1: bool,
        s2: usize,
        l2: bool,
    ) -> bool {
        if (self.fast_local_flags & ALL_LOCALS_FAST_READ) != 0 {
            return true;
        }
        (!l1 || (s1 < 64 && (self.low.fast_read & (1_u64 << s1)) != 0))
            && (!l2 || (s2 < 64 && (self.low.fast_read & (1_u64 << s2)) != 0))
    }

    #[cfg_attr(debug_assertions, inline(never))]
    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(in crate::bytecode) fn fast_read_opt_three_hot(
        &self,
        s1: usize,
        l1: bool,
        s2: usize,
        l2: bool,
        s3: usize,
        l3: bool,
    ) -> bool {
        if (self.fast_local_flags & ALL_LOCALS_FAST_READ) != 0 {
            return true;
        }
        let low = self.low.fast_read;
        (!l1 || (s1 < 64 && (low & (1_u64 << s1)) != 0))
            && (!l2 || (s2 < 64 && (low & (1_u64 << s2)) != 0))
            && (!l3 || (s3 < 64 && (low & (1_u64 << s3)) != 0))
    }

    #[cfg_attr(debug_assertions, inline(never))]
    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(in crate::bytecode) fn fast_assign_slot_hot(&self, slot: usize) -> bool {
        (self.fast_local_flags & ALL_LOCALS_FAST_ASSIGN) != 0
            || (slot < 64 && (self.low.fast_assign & (1_u64 << slot)) != 0)
    }

    #[inline(always)]
    pub(in crate::bytecode) fn has_binding_scope(&self) -> bool {
        self.binding_scope_raw != NO_BINDING_SCOPE
    }

    #[inline(always)]
    pub(in crate::bytecode) fn binding_scope(&self) -> Option<crate::binding::ScopeId> {
        (self.binding_scope_raw != NO_BINDING_SCOPE)
            .then_some(crate::binding::ScopeId(self.binding_scope_raw as usize))
    }

    #[inline(always)]
    pub(in crate::bytecode) fn set_binding_scope(
        &mut self,
        scope: Option<crate::binding::ScopeId>,
    ) {
        self.binding_scope_raw = scope.map_or(NO_BINDING_SCOPE, |s| {
            u16::try_from(s.0).expect("scope id fits in u16")
        });
    }

    #[inline(always)]
    pub(in crate::bytecode) fn slot_is_authoritative(&self, slot: usize) -> bool {
        if slot < 64 {
            (self.low.authoritative & (1_u64 << slot)) != 0
        } else {
            slot < 128 && (self.high.authoritative & (1_u64 << (slot - 64))) != 0
        }
    }

    #[inline(always)]
    pub(in crate::bytecode) fn recompute_fast_local_masks(
        &mut self,
        mutable_mask: u128,
        num_locals: usize,
        direct_eval_with_stack: bool,
    ) {
        let auth = self.authoritative_slots();
        let init = self.local_init_mask();
        let fast_store = auth & mutable_mask;
        self.low.fast_store = fast_store as u64;
        self.high.fast_store = (fast_store >> 64) as u64;
        if direct_eval_with_stack {
            self.low.fast_read = 0;
            self.high.fast_read = 0;
            self.low.fast_assign = 0;
            self.high.fast_assign = 0;
            self.fast_local_flags = 0;
        } else {
            let fast_read = auth & init;
            let fast_assign = fast_store & init;
            self.low.fast_read = fast_read as u64;
            self.high.fast_read = (fast_read >> 64) as u64;
            self.low.fast_assign = fast_assign as u64;
            self.high.fast_assign = (fast_assign >> 64) as u64;
            self.fast_local_flags =
                compute_fast_local_flags(all_locals_mask(num_locals), fast_read, fast_assign);
        }
        if !self.high.is_zero() {
            self.extra_dirty = 2;
        }
    }
}

/// Pooled cold state attached to any frame that is not `CLEAN_SIMPLE`
/// (generic/eval/root/generator frames, dynamic high locals, boxed captured
/// cells, `try`, `with`, `using`, class regions, or live reference banks).
pub(in crate::bytecode) struct ColdFrame {
    pub(in crate::bytecode) local_init_mask: u128,
    pub(in crate::bytecode) authoritative_slots: u128,
    pub(in crate::bytecode) initialized_mutable_slots: u128,
    pub(in crate::bytecode) realm_binding_slots: u128,
    pub(in crate::bytecode) realm_binding_generation: u64,
    pub(in crate::bytecode) active_reference_count: u16,
    pub(in crate::bytecode) binding_scope_raw: u16,
    pub(in crate::bytecode) local_upvalues: Vec<Option<BindingCell>>,
    pub(in crate::bytecode) local_init_extra: Vec<bool>,
    pub(in crate::bytecode) upvalues: Vec<BindingCell>,
    pub(in crate::bytecode) scope_instances:
        RefCell<Option<Box<super::super::vm_scopes::ScopeInstances>>>,
    pub(in crate::bytecode) derived_this_cell: Option<BindingCell>,
    pub(in crate::bytecode) class_regions: Vec<super::super::vm_class_region::ClassKeyContinuation>,
    pub(in crate::bytecode) active_reference_lifetimes: Vec<usize>,
    pub(in crate::bytecode) resolved_bindings: Vec<Option<crate::binding::ResolvedReference>>,
    pub(in crate::bytecode) sloppy_global_names: Vec<String>,
    pub(in crate::bytecode) try_stack: Vec<TryFrame>,
    pub(in crate::bytecode) finally_stack: Vec<super::super::vm_try::FinallyFrame>,
    pub(in crate::bytecode) pending_abrupt: Option<super::super::vm_try::PendingAbrupt>,
    pub(in crate::bytecode) resume_mode: Option<ResumeMode>,
    pub(in crate::bytecode) resume_dst: u16,
    pub(in crate::bytecode) with_stack: Vec<Value>,
    pub(in crate::bytecode) disposable_scopes: Vec<super::super::vm_dispose::DisposableScope>,
}

impl Default for ColdFrame {
    fn default() -> Self {
        Self {
            local_init_mask: 0,
            authoritative_slots: 0,
            initialized_mutable_slots: 0,
            realm_binding_slots: 0,
            realm_binding_generation: 0,
            active_reference_count: 0,
            binding_scope_raw: NO_BINDING_SCOPE,
            local_upvalues: Vec::new(),
            local_init_extra: Vec::new(),
            upvalues: Vec::new(),
            scope_instances: RefCell::new(None),
            derived_this_cell: None,
            class_regions: Vec::new(),
            active_reference_lifetimes: Vec::new(),
            resolved_bindings: Vec::new(),
            sloppy_global_names: Vec::new(),
            try_stack: Vec::new(),
            finally_stack: Vec::new(),
            pending_abrupt: None,
            resume_mode: None,
            resume_dst: 0,
            with_stack: Vec::new(),
            disposable_scopes: Vec::new(),
        }
    }
}

impl ColdFrame {
    pub(in crate::bytecode) fn visit_gc_edges(&self, visitor: &mut crate::gc::GcVisitor<'_>) {
        for cell in self.local_upvalues.iter().flatten() {
            visitor.visit_binding_cell(cell);
        }
        for cell in &self.upvalues {
            visitor.visit_binding_cell(cell);
        }
        if let Ok(scopes) = self.scope_instances.try_borrow()
            && let Some(scopes) = scopes.as_deref()
        {
            scopes.visit_gc_edges(visitor);
        }
        if let Some(cell) = &self.derived_this_cell {
            visitor.visit_binding_cell(cell);
        }
        for region in &self.class_regions {
            region.visit_gc_edges(visitor);
        }
        for reference in self.resolved_bindings.iter().flatten() {
            reference.visit_gc_edges(visitor);
        }
        for finally in &self.finally_stack {
            finally.visit_gc_edges(visitor);
        }
        if let Some(pending) = &self.pending_abrupt {
            pending.visit_gc_edges(visitor);
        }
        for value in &self.with_stack {
            visitor.visit_value(value);
        }
        for scope in &self.disposable_scopes {
            scope.visit_gc_edges(visitor);
        }
    }

    pub(in crate::bytecode) fn retained_bytes(&self) -> usize {
        size_of::<Self>()
            .saturating_add(self.local_upvalues.capacity() * size_of::<Option<BindingCell>>())
            .saturating_add(self.local_init_extra.capacity() * size_of::<bool>())
            .saturating_add(self.upvalues.capacity() * size_of::<BindingCell>())
            .saturating_add(
                self.class_regions.capacity()
                    * size_of::<super::super::vm_class_region::ClassKeyContinuation>(),
            )
            .saturating_add(self.active_reference_lifetimes.capacity() * size_of::<usize>())
            .saturating_add(
                self.resolved_bindings.capacity()
                    * size_of::<Option<crate::binding::ResolvedReference>>(),
            )
            .saturating_add(self.sloppy_global_names.capacity() * size_of::<String>())
            .saturating_add(self.try_stack.capacity() * size_of::<TryFrame>())
            .saturating_add(
                self.finally_stack.capacity() * size_of::<super::super::vm_try::FinallyFrame>(),
            )
            .saturating_add(self.with_stack.capacity() * size_of::<Value>())
            .saturating_add(
                self.disposable_scopes.capacity()
                    * size_of::<super::super::vm_dispose::DisposableScope>(),
            )
    }

    pub(in crate::bytecode) fn reset(&mut self) {
        self.local_init_mask = 0;
        self.authoritative_slots = 0;
        self.initialized_mutable_slots = 0;
        self.realm_binding_slots = 0;
        self.realm_binding_generation = 0;
        self.active_reference_count = 0;
        self.binding_scope_raw = NO_BINDING_SCOPE;
        self.local_upvalues.clear();
        self.local_init_extra.clear();
        self.upvalues.clear();
        *self.scope_instances.borrow_mut() = None;
        self.derived_this_cell = None;
        self.class_regions.clear();
        self.resolved_bindings.clear();
        self.active_reference_lifetimes.clear();
        self.sloppy_global_names.clear();
        self.try_stack.clear();
        self.finally_stack.clear();
        self.pending_abrupt = None;
        self.resume_mode = None;
        self.resume_dst = 0;
        self.with_stack.clear();
        self.disposable_scopes.clear();
    }
}

#[inline(always)]
pub(in crate::bytecode) fn resolve_frame_bytecode_and_realm<'a>(
    is_root: bool,
    root_bytecode: Option<&'a Bytecode>,
    root_env: Option<&'a ActivationContext>,
    prefix: &'a [Value],
    header: &'a FrameHeader,
) -> (&'a Bytecode, &'a Realm) {
    if (header.flags & CLEAN_SIMPLE) != 0
        && let Some(f) = (prefix[0]).as_function()
    {
        return (
            f.bytecode.as_deref().expect("active callee bytecode"),
            f.creation_realm(),
        );
    }
    if !is_root
        && header.program.is_none()
        && header.service.owner.get().is_none()
        && let Some(f) = (prefix[0]).as_function()
    {
        return (
            f.bytecode.as_deref().expect("active callee bytecode"),
            f.creation_realm(),
        );
    }
    if is_root
        && let (Some(bc), Some(env)) = (root_bytecode, root_env)
        && (header.flags & ROOT_FULL_ENV) != 0
    {
        return (bc, env.realm());
    }
    resolve_frame_bytecode_and_realm_slow(is_root, root_bytecode, root_env, prefix, header)
}

#[cold]
#[inline(never)]
fn resolve_frame_bytecode_and_realm_slow<'a>(
    is_root: bool,
    root_bytecode: Option<&'a Bytecode>,
    root_env: Option<&'a ActivationContext>,
    prefix: &'a [Value],
    header: &'a FrameHeader,
) -> (&'a Bytecode, &'a Realm) {
    (
        resolve_frame_bytecode(is_root, root_bytecode, prefix, header.program.as_deref()),
        resolve_frame_realm(
            is_root,
            header.flags,
            root_env,
            prefix,
            header.service.owner.get().map(|b| &**b),
        ),
    )
}

#[inline(always)]
pub(in crate::bytecode) fn resolve_frame_bytecode<'a>(
    is_root: bool,
    root_bytecode: Option<&'a Bytecode>,
    prefix: &'a [Value],
    program: Option<&'a Bytecode>,
) -> &'a Bytecode {
    if is_root && let Some(bc) = root_bytecode {
        return bc;
    }
    if let Some(bc) = program {
        return bc;
    }
    prefix[0]
        .as_function()
        .expect("active frame must carry bytecode")
        .bytecode
        .as_deref()
        .expect("active callee bytecode")
}

#[inline(always)]
pub(in crate::bytecode) fn resolve_frame_realm<'a>(
    is_root: bool,
    flags: u32,
    root_env: Option<&'a ActivationContext>,
    prefix: &'a [Value],
    owner: Option<&'a ActivationContext>,
) -> &'a Realm {
    if is_root && (flags & ROOT_FULL_ENV) != 0 {
        return root_env.expect("root activation").realm();
    }
    if let Some(env) = owner {
        return env.realm();
    }
    prefix[0]
        .as_function()
        .expect("indexed frame must carry callee function")
        .creation_realm()
}

#[inline(always)]
pub(in crate::bytecode) fn resolve_frame_creation<'a>(
    is_root: bool,
    flags: u32,
    root_env: Option<&'a ActivationContext>,
    prefix: &'a [Value],
    owner: Option<&'a ActivationContext>,
) -> &'a Rc<CreationContext> {
    if is_root && (flags & ROOT_FULL_ENV) != 0 {
        return root_env.expect("root activation").creation_context_ref();
    }
    if let Some(env) = owner {
        return env.creation_context_ref();
    }
    prefix[0]
        .as_function()
        .expect("indexed frame must carry callee function")
        .creation_context()
}

#[inline(always)]
pub(in crate::bytecode) fn resolve_frame_initialized_receiver<'a>(
    is_root: bool,
    flags: u32,
    root_env: Option<&'a ActivationContext>,
    prefix: &'a [Value],
    header: &'a FrameHeader,
) -> Option<&'a Value> {
    if is_root && (flags & ROOT_FULL_ENV) != 0 {
        return root_env.expect("root activation").initialized_receiver();
    }
    if let Some(env) = header.service.owner.get() {
        return env.initialized_receiver();
    }
    if header.service.routes.receiver.get() == CallSlotRef::PREFIX {
        Some(&prefix[1])
    } else {
        None
    }
}

#[inline(always)]
pub(in crate::bytecode) fn resolve_frame_scope_cursor<'a>(
    is_root: bool,
    flags: u32,
    root_env: Option<&'a ActivationContext>,
    header: &'a FrameHeader,
) -> Option<&'a crate::binding::ScopeCursor> {
    if is_root && (flags & ROOT_FULL_ENV) != 0 {
        return root_env.expect("root activation").scope_cursor();
    }
    header
        .service
        .owner
        .get()
        .and_then(|env| env.scope_cursor())
}

#[inline(always)]
pub(in crate::bytecode) fn resolve_local_upvalue_cell<'a>(
    prefix: &'a [Value],
    header: &'a FrameHeader,
    bytecode: &Bytecode,
    slot: usize,
) -> Option<&'a BindingCell> {
    if (header.flags & (READONLY_UPVALUES | DIRECT_MUTABLE_UPVALUES)) != 0
        && let Some(owner) = (prefix[0]).as_function()
    {
        if slot < CLEAN_SIMPLE_INIT_MASK_BITS {
            let idx = bytecode.fast_received_index[slot];
            if idx != u8::MAX {
                return owner.upvalues.get(idx as usize);
            }
        } else if let Some(&Some(index)) = bytecode.binding_plan.received_indices.get(slot) {
            return owner.upvalues.get(index);
        }
    }
    header
        .cold
        .as_deref()
        .and_then(|cold| cold.local_upvalues.get(slot))
        .and_then(Option::as_ref)
}

#[inline(always)]
pub(in crate::bytecode) fn resolve_is_local_initialized(
    active: &ActiveFrameCache,
    header: &FrameHeader,
    slot: usize,
) -> bool {
    if slot < 128 {
        active.local_init_bit(slot)
    } else {
        header
            .cold
            .as_deref()
            .and_then(|cold| cold.local_init_extra.get(slot - 128))
            .copied()
            .unwrap_or(false)
    }
}

impl<'a> Vm<'a, '_> {
    #[inline(always)]
    pub(in crate::bytecode) fn top_index(&self) -> usize {
        self.runtime.active_storage.frames.len() - 1
    }

    #[inline(always)]
    pub(in crate::bytecode) fn top_header(&self) -> &FrameHeader {
        self.runtime
            .active_storage
            .frames
            .last()
            .expect("active frame header")
    }

    #[inline(always)]
    pub(in crate::bytecode) fn top_header_mut(&mut self) -> &mut FrameHeader {
        self.runtime
            .active_storage
            .frames
            .last_mut()
            .expect("active frame header")
    }

    #[inline(always)]
    pub(in crate::bytecode) fn top_base(&self) -> usize {
        self.top_header().service.base as usize
    }

    #[inline(always)]
    pub(in crate::bytecode) fn top_prefix(&self) -> &[Value] {
        let base = self.top_base();
        &self.runtime.active_storage.registers[base - PREFIX..base]
    }

    #[inline(always)]
    pub(in crate::bytecode) fn regs(&self) -> &[Value] {
        let h = self.top_header();
        let base = h.service.base as usize;
        let width = h.width as usize;
        &self.runtime.active_storage.registers[base..base + width]
    }

    #[inline(always)]
    pub(in crate::bytecode) fn regs_mut(&mut self) -> &mut [Value] {
        let h = self.top_header();
        let base = h.service.base as usize;
        let width = h.width as usize;
        &mut self.runtime.active_storage.registers[base..base + width]
    }

    #[inline(always)]
    pub(in crate::bytecode) fn ip(&self) -> usize {
        self.top_header().pc as usize
    }

    #[inline(always)]
    pub(in crate::bytecode) fn set_ip(&mut self, pc: usize) {
        self.top_header_mut().pc = pc as u32;
    }

    #[inline(always)]
    pub(in crate::bytecode) fn current_bytecode(&self) -> &Bytecode {
        let top = self.top_index();
        let header = &self.runtime.active_storage.frames[top];
        let base = header.service.base as usize;
        resolve_frame_bytecode(
            top == self.boundary_depth,
            self.root_bytecode,
            &self.runtime.active_storage.registers[base - PREFIX..base],
            header.program.as_deref(),
        )
    }

    #[inline]
    pub(in crate::bytecode) fn clone_current_bytecode(&self) -> FrameBytecode<'a> {
        let top = self.top_index();
        let header = &self.runtime.active_storage.frames[top];
        if top == self.boundary_depth
            && let Some(bc) = self.root_bytecode
        {
            return FrameBytecode::Borrowed(bc);
        }
        if let Some(bc) = &header.program {
            return FrameBytecode::Shared(Rc::clone(bc));
        }
        let base = header.service.base as usize;
        let f = self.runtime.active_storage.registers[base - PREFIX]
            .as_function()
            .expect("active frame must carry bytecode");
        FrameBytecode::Shared(Rc::clone(
            f.bytecode.as_ref().expect("active callee bytecode"),
        ))
    }

    #[inline(always)]
    pub(in crate::bytecode) fn num_locals(&self) -> usize {
        usize::from(self.current_bytecode().reg_code.num_locals)
    }

    #[inline(always)]
    pub(in crate::bytecode) fn realm(&self) -> &Realm {
        let top = self.top_index();
        let header = &self.runtime.active_storage.frames[top];
        let base = header.service.base as usize;
        resolve_frame_realm(
            top == self.boundary_depth,
            header.flags,
            self.root_env.as_deref(),
            &self.runtime.active_storage.registers[base - PREFIX..base],
            header.service.owner.get().map(|b| &**b),
        )
    }

    #[inline(always)]
    pub(in crate::bytecode) fn creation_context_ref(&self) -> &Rc<CreationContext> {
        let top = self.top_index();
        let header = &self.runtime.active_storage.frames[top];
        let base = header.service.base as usize;
        resolve_frame_creation(
            top == self.boundary_depth,
            header.flags,
            self.root_env.as_deref(),
            &self.runtime.active_storage.registers[base - PREFIX..base],
            header.service.owner.get().map(|b| &**b),
        )
    }

    #[inline(always)]
    pub(in crate::bytecode) fn admission_context(&self) -> AdmissionContext<'_> {
        AdmissionContext {
            creation: self.creation_context_ref(),
            has_scope_cursor: self.scope_cursor().is_some(),
            has_global_root: self.has_global_binding_root(),
        }
    }

    #[inline(always)]
    pub(in crate::bytecode) fn has_global_binding_root(&self) -> bool {
        (self.top_header().flags & HAS_GLOBAL_ROOT) != 0
    }

    #[inline(always)]
    pub(in crate::bytecode) fn has_module_imports(&self) -> bool {
        (self.top_header().flags & HAS_MODULE_IMPORTS) != 0
    }

    #[inline(always)]
    pub(in crate::bytecode) fn is_strict(&self) -> bool {
        (self.top_header().flags & STRICT) != 0
    }

    #[inline(always)]
    pub(in crate::bytecode) fn reference_hooks(&self) -> bool {
        (self.top_header().flags & REFERENCE_HOOKS) != 0
    }

    #[inline(always)]
    pub(in crate::bytecode) fn stop_at_prologue(&self) -> bool {
        (self.top_header().flags & STOP_AT_PROLOGUE) != 0
    }

    #[inline(always)]
    pub(in crate::bytecode) fn set_stop_at_prologue(&mut self, value: bool) {
        let flags = &mut self.top_header_mut().flags;
        if value {
            *flags |= STOP_AT_PROLOGUE;
        } else {
            *flags &= !STOP_AT_PROLOGUE;
        }
    }

    #[inline(always)]
    pub(in crate::bytecode) fn direct_eval_with_stack(&self) -> bool {
        (self.top_header().flags & DIRECT_EVAL_WITH_STACK) != 0
    }

    #[inline(always)]
    pub(in crate::bytecode) fn set_direct_eval_with_stack(&mut self, value: bool) {
        if value && (self.top_header().flags & CLEAN_SIMPLE) != 0 {
            self.demote_clean_simple_to_cold();
        }
        let flags = &mut self.top_header_mut().flags;
        if value {
            *flags |= DIRECT_EVAL_WITH_STACK;
        } else {
            *flags &= !DIRECT_EVAL_WITH_STACK;
        }
    }

    #[inline(always)]
    pub(in crate::bytecode) fn scope_cursor(&self) -> Option<&crate::binding::ScopeCursor> {
        let top = self.top_index();
        let header = &self.runtime.active_storage.frames[top];
        resolve_frame_scope_cursor(
            top == self.boundary_depth,
            header.flags,
            self.root_env.as_deref(),
            header,
        )
    }

    #[inline(always)]
    pub(in crate::bytecode) fn owner_env_ref(&self) -> Option<&ActivationContext> {
        let top = self.top_index();
        let header = &self.runtime.active_storage.frames[top];
        if top == self.boundary_depth && (header.flags & ROOT_FULL_ENV) != 0 {
            self.root_env.as_deref()
        } else {
            header.service.owner.get().map(|b| &**b)
        }
    }

    #[inline(always)]
    pub(in crate::bytecode) fn derived_this_cell(&self) -> Option<BindingCell> {
        self.owner_env_ref().and_then(|env| env.derived_this_cell())
    }

    #[inline(always)]
    pub(in crate::bytecode) fn entry_scope(&self) -> Option<&Rc<crate::binding::ScopeLease>> {
        self.owner_env_ref().and_then(|env| env.entry_scope())
    }

    #[inline(always)]
    pub(in crate::bytecode) fn private_environment(
        &self,
    ) -> Option<crate::private::PrivateEnvironment> {
        if let Some(env) = self.owner_env_ref() {
            return env.private_environment();
        }
        self.top_prefix()[0]
            .as_function()
            .and_then(|f| f.private_environment())
    }

    #[inline(always)]
    pub(in crate::bytecode) fn home_object(&self) -> Option<Value> {
        if let Some(env) = self.owner_env_ref() {
            return env.home_object();
        }
        self.top_prefix()[0]
            .as_function()
            .and_then(|f| f.home_object())
    }

    #[inline(always)]
    pub(in crate::bytecode) fn has_module_import(&self, name: &str) -> bool {
        self.creation_context_ref().imports().contains_key(name)
    }

    #[inline(always)]
    pub(in crate::bytecode) fn module_import_cell(&self, name: &str) -> Option<BindingCell> {
        let (bindings, exported) = self.creation_context_ref().imports().get(name)?;
        bindings.cell(exported)
    }

    #[inline(always)]
    pub(in crate::bytecode) fn module_live_binding_cell(&self, name: &str) -> Option<BindingCell> {
        self.owner_env_ref()
            .and_then(|env| env.module_live_binding_cell(name))
    }

    #[inline(always)]
    pub(in crate::bytecode) fn realm_binding_cell(&self, name: &str) -> Option<BindingCell> {
        self.realm().cell(name)
    }

    #[inline]
    pub(in crate::bytecode) fn this_value(&self) -> Result<Value, crate::RuntimeError> {
        if let Some(env) = self.owner_env_ref() {
            return env.this_value();
        }
        let prefix = self.top_prefix();
        if let Some(f) = prefix[0].as_function()
            && let Some(owner) = f.lexical_call()
        {
            return owner.this.read();
        }
        Ok(prefix[1].clone())
    }

    #[inline]
    pub(in crate::bytecode) fn env_mut(&mut self) -> &mut ActivationContext {
        let top = self.runtime.active_storage.frames.len() - 1;
        let header = &mut self.runtime.active_storage.frames[top];
        if top == self.boundary_depth && (header.flags & ROOT_FULL_ENV) != 0 {
            return self.root_env.as_deref_mut().expect("root activation");
        }
        if header.service.owner.get().is_none() {
            let base = header.service.base as usize;
            let prefix = &self.runtime.active_storage.registers[base - PREFIX..base];
            let Some(function) = (prefix[0]).as_function() else {
                unreachable!("indexed frame must carry callee function");
            };
            let _ = header.service.owner.get_or_init(|| {
                crate::diagnostics::count!(indexed_context_materializations);
                let mut context = crate::function::enter_indexed_activation_with_creation(
                    function,
                    function.creation_context().clone(),
                );
                crate::function::bind_indexed_call_owner(
                    function,
                    &mut context,
                    prefix[1].clone(),
                    (!prefix[2].is_undefined()).then(|| prefix[2].clone()),
                );
                header.service.routes.receiver.set(CallSlotRef::CONTEXT);
                header.service.routes.target.set(CallSlotRef::CONTEXT);
                header.service.routes.home.set(CallSlotRef::CONTEXT);
                Box::new(context)
            });
        }
        header
            .service
            .owner
            .get_mut()
            .expect("materialized activation")
    }

    #[inline(always)]
    pub(in crate::bytecode) fn has_binding_scope(&self) -> bool {
        self.active.has_binding_scope()
    }

    #[inline(always)]
    pub(in crate::bytecode) fn binding_scope(&self) -> Option<crate::binding::ScopeId> {
        self.active.binding_scope()
    }

    #[inline]
    pub(in crate::bytecode) fn set_binding_scope(
        &mut self,
        scope: Option<crate::binding::ScopeId>,
    ) {
        if scope.is_some() && (self.top_header().flags & CLEAN_SIMPLE) != 0 {
            self.demote_clean_simple_to_cold();
        }
        self.active.set_binding_scope(scope);
    }

    #[inline(always)]
    pub(in crate::bytecode) fn direct_readonly_upvalue_owner(&self) -> Option<&Function> {
        if (self.top_header().flags & (READONLY_UPVALUES | DIRECT_MUTABLE_UPVALUES)) != 0
            && let Some(f) = (self.top_prefix()[0]).as_function()
        {
            Some(f)
        } else {
            None
        }
    }

    #[inline(always)]
    pub(in crate::bytecode) fn direct_readonly_upvalue_slots(&self) -> u128 {
        if (self.top_header().flags & (READONLY_UPVALUES | DIRECT_MUTABLE_UPVALUES)) != 0 {
            let bc = self.current_bytecode();
            bc.direct_leaf_template().map_or_else(
                || bc.direct_readonly_received_upvalue_slots().unwrap_or(0),
                |tpl| tpl.received_upvalue_mask,
            )
        } else {
            0
        }
    }

    #[inline(always)]
    pub(in crate::bytecode) fn local_upvalue_cell(&self, slot: usize) -> Option<&BindingCell> {
        let top = self.top_index();
        let header = &self.runtime.active_storage.frames[top];
        let base = header.service.base as usize;
        let prefix = &self.runtime.active_storage.registers[base - PREFIX..base];
        let bytecode = resolve_frame_bytecode(
            top == self.boundary_depth,
            self.root_bytecode,
            prefix,
            header.program.as_deref(),
        );
        resolve_local_upvalue_cell(prefix, header, bytecode, slot)
    }

    #[inline(always)]
    pub(in crate::bytecode) fn upvalues(&self) -> &[BindingCell] {
        self.cold().map_or(&[], |cold| &cold.upvalues)
    }

    #[inline(always)]
    pub(in crate::bytecode) fn cold(&self) -> Option<&ColdFrame> {
        self.top_header().cold.as_deref()
    }

    #[inline]
    pub(in crate::bytecode) fn cold_mut(&mut self) -> &mut ColdFrame {
        if self.top_header().cold.is_none() {
            self.demote_clean_simple_to_cold();
        }
        self.top_header_mut()
            .cold
            .as_deref_mut()
            .unwrap_or_else(|| unreachable!("cold frame just materialized"))
    }

    #[cold]
    #[inline(never)]
    pub(in crate::bytecode) fn demote_clean_simple_to_cold(&mut self) {
        let mut cold = self.runtime.frame_stacks.general().take_cold();
        cold.local_init_mask = self.active.local_init_mask();
        cold.authoritative_slots = self.active.authoritative_slots();
        cold.initialized_mutable_slots = self.active.initialized_mutable_slots;
        cold.realm_binding_slots = self.active.realm_binding_slots;
        cold.realm_binding_generation = self.active.realm_binding_generation;
        cold.active_reference_count = self.active.active_reference_count;
        cold.binding_scope_raw = self.active.binding_scope_raw;
        let num_locals = self.num_locals();
        if num_locals > 128 {
            cold.local_init_extra.resize(num_locals - 128, false);
        }
        let header = self.top_header_mut();
        header.flags &= !CLEAN_SIMPLE;
        header.cold = Some(cold);
    }

    /// Saves hot `self.active` state back into the active top frame's header or
    /// `ColdFrame` before pushing a callee or detaching a suspended generator.
    #[inline(always)]
    pub(in crate::bytecode) fn flush_active_to_top(&mut self) {
        let top = self.runtime.active_storage.frames.len() - 1;
        let header = &mut self.runtime.active_storage.frames[top];
        if (header.flags & CLEAN_SIMPLE) != 0 {
            debug_assert!(header.cold.is_none());
            header.written = self.active.low.local_init as u32;
        } else {
            self.flush_active_to_cold();
        }
    }

    #[cold]
    #[inline(never)]
    fn flush_active_to_cold(&mut self) {
        let top = self.runtime.active_storage.frames.len() - 1;
        let cold = self.runtime.active_storage.frames[top]
            .cold
            .as_deref_mut()
            .expect("non-clean frame has ColdFrame");
        cold.local_init_mask = self.active.local_init_mask();
        cold.authoritative_slots = self.active.authoritative_slots();
        cold.initialized_mutable_slots = self.active.initialized_mutable_slots;
        cold.realm_binding_slots = self.active.realm_binding_slots;
        cold.realm_binding_generation = self.active.realm_binding_generation;
        cold.active_reference_count = self.active.active_reference_count;
        cold.binding_scope_raw = self.active.binding_scope_raw;
    }

    /// Restores `self.active` from the now-top frame after popping a callee or
    /// attaching a suspended generator.
    #[inline(always)]
    pub(in crate::bytecode) fn load_active_from_top(&mut self) {
        let top = self.runtime.active_storage.frames.len() - 1;
        let header = &self.runtime.active_storage.frames[top];
        if (header.flags & CLEAN_SIMPLE) != 0 {
            debug_assert!(header.cold.is_none());
            let base = header.service.base as usize;
            let Some(func) = (self.runtime.active_storage.registers[base - PREFIX]).as_function()
            else {
                unreachable!("CLEAN_SIMPLE frame carries callee function in prefix[0]");
            };
            let bc = func.bytecode.as_deref().expect("active callee bytecode");
            let tpl = bc
                .direct_leaf_template()
                .expect("CLEAN_SIMPLE frame has DirectLeafTemplate");
            if header.written == tpl.low_masks.local_init as u32 {
                let upv_flags = header.flags & (READONLY_UPVALUES | DIRECT_MUTABLE_UPVALUES);
                if !tpl.has_high_locals {
                    if upv_flags == 0 {
                        self.active
                            .install_clean_low(tpl.low_masks, tpl.fast_local_flags);
                    } else {
                        let ims = if (upv_flags & DIRECT_MUTABLE_UPVALUES) != 0
                            && func.has_initialized_mutable_upvalues()
                        {
                            tpl.initialized_mutable_cells
                        } else {
                            0
                        };
                        let rbs = func.realm_upvalue_slots & tpl.received_upvalue_mask;
                        self.active.install_clean_low_with_upvalues(
                            tpl.low_masks,
                            tpl.fast_local_flags,
                            ims,
                            rbs,
                        );
                    }
                } else {
                    let (ims, rbs) = if upv_flags == 0 {
                        (0_u128, 0_u128)
                    } else {
                        let ims = if (upv_flags & DIRECT_MUTABLE_UPVALUES) != 0
                            && func.has_initialized_mutable_upvalues()
                        {
                            tpl.initialized_mutable_cells
                        } else {
                            0
                        };
                        (ims, func.realm_upvalue_slots & tpl.received_upvalue_mask)
                    };
                    self.active.install_clean_high_cold(tpl, ims, rbs);
                }
            } else {
                self.load_active_clean_simple_dynamic();
            }
        } else {
            self.load_active_from_cold();
        }
    }

    #[cold]
    #[inline(never)]
    fn load_active_clean_simple_dynamic(&mut self) {
        let top = self.runtime.active_storage.frames.len() - 1;
        let header = &self.runtime.active_storage.frames[top];
        let base = header.service.base as usize;
        let Some(func) = (self.runtime.active_storage.registers[base - PREFIX]).as_function()
        else {
            unreachable!("CLEAN_SIMPLE frame carries callee function in prefix[0]");
        };
        let bc = func.bytecode.as_deref().expect("active callee bytecode");
        let tpl = bc
            .direct_leaf_template()
            .expect("CLEAN_SIMPLE frame has DirectLeafTemplate");
        let upv_flags = header.flags & (READONLY_UPVALUES | DIRECT_MUTABLE_UPVALUES);
        let (initialized_mutable_slots, realm_binding_slots) = if upv_flags == 0 {
            (0_u128, 0_u128)
        } else {
            let ims = if (upv_flags & DIRECT_MUTABLE_UPVALUES) != 0
                && func.has_initialized_mutable_upvalues()
            {
                tpl.initialized_mutable_cells
            } else {
                0
            };
            (ims, func.realm_upvalue_slots & tpl.received_upvalue_mask)
        };
        let init = (tpl.local_init_mask & !0xffff_ffff_u128) | u128::from(header.written);
        let auth = tpl.base_authoritative_slots;
        let fast_store = tpl.fast_store_locals;
        let fast_read = auth & init;
        let fast_assign = fast_store & init;
        self.active = ActiveFrameCache::from_full_masks(
            compute_fast_local_flags(tpl.all_locals_mask, fast_read, fast_assign),
            0,
            NO_BINDING_SCOPE,
            init,
            fast_read,
            fast_store,
            fast_assign,
            auth,
            initialized_mutable_slots,
            realm_binding_slots,
            u64::MAX,
        );
    }

    #[cold]
    #[inline(never)]
    fn load_active_from_cold(&mut self) {
        let top = self.runtime.active_storage.frames.len() - 1;
        let header = &self.runtime.active_storage.frames[top];
        let base = header.service.base as usize;
        let bc = resolve_frame_bytecode(
            top == self.boundary_depth,
            self.root_bytecode,
            &self.runtime.active_storage.registers[base - PREFIX..base],
            header.program.as_deref(),
        );
        let mutable_mask = bc.mutable_mask();
        let num_locals = bc.locals.len();
        let direct_eval_with = (header.flags & DIRECT_EVAL_WITH_STACK) != 0;
        let cold = header
            .cold
            .as_deref()
            .expect("non-clean frame has ColdFrame");
        let mut active = ActiveFrameCache::from_full_masks(
            0,
            cold.active_reference_count,
            cold.binding_scope_raw,
            cold.local_init_mask,
            0,
            0,
            0,
            cold.authoritative_slots,
            cold.initialized_mutable_slots,
            cold.realm_binding_slots,
            cold.realm_binding_generation,
        );
        active.recompute_fast_local_masks(mutable_mask, num_locals, direct_eval_with);
        self.active = active;
    }

    #[inline(always)]
    pub(in crate::bytecode) fn recompute_fast_local_masks(&mut self) {
        let bc = self.current_bytecode();
        let mutable = bc.mutable_mask();
        let num_locals = bc.locals.len();
        let direct_eval_with = self.direct_eval_with_stack();
        self.active
            .recompute_fast_local_masks(mutable, num_locals, direct_eval_with);
    }

    #[inline(always)]
    pub(in crate::bytecode) fn slot_is_authoritative(&self, slot: usize) -> bool {
        self.active.slot_is_authoritative(slot)
    }

    #[inline(always)]
    pub(in crate::bytecode) fn is_local_initialized(&self, slot: usize) -> bool {
        resolve_is_local_initialized(&self.active, self.top_header(), slot)
    }

    #[inline(always)]
    pub(in crate::bytecode) fn get_local(&self, slot: usize) -> Option<&Value> {
        if slot < self.num_locals() && self.is_local_initialized(slot) {
            self.regs().get(slot)
        } else {
            None
        }
    }

    #[inline(always)]
    pub(in crate::bytecode) fn get_local_mut(&mut self, slot: usize) -> Option<&mut Value> {
        if slot < self.num_locals() && self.is_local_initialized(slot) {
            self.regs_mut().get_mut(slot)
        } else {
            None
        }
    }

    #[inline]
    pub(in crate::bytecode) fn set_local(&mut self, slot: usize, value: Value) {
        debug_assert!(slot < self.num_locals());
        let base = self.top_base();
        store_slot(
            &mut self.runtime.active_storage.registers[base + slot],
            value,
        );
        if slot < 128 {
            if !self.active.local_init_bit(slot) {
                if slot >= 32 && (self.top_header().flags & CLEAN_SIMPLE) != 0 {
                    self.demote_clean_simple_to_cold();
                }
                self.active.set_local_init_bit(slot);
                if self.active.slot_is_authoritative(slot) && !self.direct_eval_with_stack() {
                    if slot < 64 {
                        let bit = 1_u64 << slot;
                        self.active.low.fast_read |= bit;
                        if (self.active.low.fast_store & bit) != 0 {
                            self.active.low.fast_assign |= bit;
                        }
                    } else {
                        let bit = 1_u64 << (slot - 64);
                        self.active.high.fast_read |= bit;
                        if (self.active.high.fast_store & bit) != 0 {
                            self.active.high.fast_assign |= bit;
                        }
                        self.active.extra_dirty = 2;
                    }
                    let all_mask = all_locals_mask(self.num_locals());
                    self.active.fast_local_flags = compute_fast_local_flags(
                        all_mask,
                        self.active.fast_read_locals(),
                        self.active.fast_assign_locals(),
                    );
                }
            }
        } else {
            self.cold_mut().local_init_extra[slot - 128] = true;
        }
    }

    #[inline]
    pub(in crate::bytecode) fn set_local_opt(&mut self, slot: usize, value: Option<Value>) {
        match value {
            Some(value) => self.set_local(slot, value),
            None => self.clear_local_slot(slot),
        }
    }

    #[inline]
    pub(in crate::bytecode) fn clear_local_slot(&mut self, slot: usize) {
        debug_assert!(slot < self.num_locals());
        let base = self.top_base();
        store_slot(
            &mut self.runtime.active_storage.registers[base + slot],
            Value::undefined(),
        );
        if slot < 128 {
            if self.active.local_init_bit(slot) {
                if slot >= 32 && (self.top_header().flags & CLEAN_SIMPLE) != 0 {
                    self.demote_clean_simple_to_cold();
                }
                self.active.clear_local_init_bit(slot);
                self.recompute_fast_local_masks();
            }
        } else if let Some(cold) = self.top_header_mut().cold.as_deref_mut()
            && let Some(flag) = cold.local_init_extra.get_mut(slot - 128)
        {
            *flag = false;
        }
    }

    #[inline]
    pub(in crate::bytecode) fn take_local_slot(&mut self, slot: usize) -> Option<Value> {
        if slot < self.num_locals() && self.is_local_initialized(slot) {
            let base = self.top_base();
            let value = std::mem::replace(
                &mut self.runtime.active_storage.registers[base + slot],
                Value::undefined(),
            );
            if slot < 128 {
                if slot >= 32 && (self.top_header().flags & CLEAN_SIMPLE) != 0 {
                    self.demote_clean_simple_to_cold();
                }
                self.active.clear_local_init_bit(slot);
                self.recompute_fast_local_masks();
            } else if let Some(cold) = self.top_header_mut().cold.as_deref_mut()
                && let Some(flag) = cold.local_init_extra.get_mut(slot - 128)
            {
                *flag = false;
            }
            Some(value)
        } else {
            None
        }
    }

    #[inline(always)]
    pub(in crate::bytecode) fn take_reg(&mut self, reg: u16) -> Value {
        let base = self.top_base();
        std::mem::replace(
            &mut self.runtime.active_storage.registers[base + reg as usize],
            Value::undefined(),
        )
    }

    #[inline(always)]
    pub(in crate::bytecode) fn peek_reg(&self, reg: u16) -> &Value {
        let base = self.top_base();
        &self.runtime.active_storage.registers[base + reg as usize]
    }

    #[inline(always)]
    pub(in crate::bytecode) fn write_reg(&mut self, reg: u16, value: Value) {
        let base = self.top_base();
        store_slot(
            &mut self.runtime.active_storage.registers[base + reg as usize],
            value,
        );
    }

    #[inline]
    pub(in crate::bytecode) fn clear_regs_from(&mut self, start_reg: usize) {
        let h = self.top_header();
        let base = h.service.base as usize;
        let width = h.width as usize;
        if let Some(slice) =
            self.runtime.active_storage.registers[base..base + width].get_mut(start_reg..)
        {
            for slot in slice {
                store_slot(slot, Value::undefined());
            }
        }
    }

    #[inline]
    pub(in crate::bytecode) fn clear_temp_regs(&mut self) {
        let nl = self.num_locals();
        self.clear_regs_from(nl);
    }

    #[inline]
    pub(in crate::bytecode) fn with_stack(&self) -> &[Value] {
        self.cold().map_or(&[], |cold| cold.with_stack.as_slice())
    }

    #[inline]
    pub(in crate::bytecode) fn sloppy_global_names(&self) -> &[String] {
        self.cold()
            .map_or(&[], |cold| cold.sloppy_global_names.as_slice())
    }

    #[inline]
    pub(in crate::bytecode) fn try_stack_is_empty(&self) -> bool {
        self.cold().is_none_or(|cold| cold.try_stack.is_empty())
    }

    #[inline]
    pub(in crate::bytecode) fn take_resume_mode(&mut self) -> Option<ResumeMode> {
        self.top_header_mut()
            .cold
            .as_deref_mut()
            .and_then(|cold| cold.resume_mode.take())
    }
}
