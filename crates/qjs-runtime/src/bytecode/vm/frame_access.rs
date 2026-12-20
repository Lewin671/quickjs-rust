//! Active-frame cache, cold-frame storage, and uniform frame accessors on [`Vm`].
//!
//! Invariant: `(frame.flags & CLEAN_SIMPLE != 0) == storage.frame_cold(idx).is_none()`.
//! Clean-simple frames (direct-leaf frames, including realm and direct-mutable
//! upvalues, with no scopes/try/with/eval) keep the low 32 bits of their live
//! `local_init_mask` in `frame.written: u32` across calls and store zero heap
//! allocations. Bits 32 and above always equal `DirectLeafTemplate::local_init_mask`:
//! admission rejects any authoritative high slot not initialized at entry, and every
//! writer of a high bit demotes the frame. Any promotion or cold feature demotes the
//! frame into a pooled `Box<ColdFrame>` in `FrameStorage::aux`.

use std::{cell::RefCell, rc::Rc};

use crate::{
    Bytecode, Function, Value,
    binding::BindingCell,
    context::{ActivationContext, CreationContext},
    function::Realm,
};

use super::super::frame_bank::{
    CLEAN_GLOBAL_SCRIPT, CLEAN_SIMPLE, DIRECT_EVAL_WITH_STACK, DIRECT_MUTABLE_UPVALUES,
    EXEC_STATIC_ACTIVE, ExecFrame, FAST_CAPTURED_CELLS, FAST_RECEIVED_INDEX_BITS, HAS_GLOBAL_ROOT,
    HAS_INLINE_CELLS, HAS_MODULE_IMPORTS, LAZY_ARGUMENTS, LEXICAL_THIS, PREFIX,
    PROMOTE_GLOBAL_SLOTS, PROMOTE_RO_UPVALUES, READONLY_UPVALUES, REFERENCE_HOOKS, ROOT_FULL_ENV,
    STRICT, clear_slot, store_slot,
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

/// Hot-frame binding masks cached inline on [`Vm`] for the active top frame.
/// Never copied onto a caller stack for `CLEAN_SIMPLE` calls: only `pc` and
/// `local_init_mask as u32` are flushed to the caller's 64-byte `FrameHeader`.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ActiveFrameCache {
    pub(in crate::bytecode) slow_flags: u8,
    /// Bit 0 (`ALL_LOCALS_FAST_READ`): every local `0..num_locals` is authoritative and initialized.
    /// Bit 1 (`ALL_LOCALS_FAST_ASSIGN`): every local `0..num_locals` is also mutable.
    pub(in crate::bytecode) fast_local_flags: u8,
    pub(in crate::bytecode) active_reference_count: u16,
    pub(in crate::bytecode) binding_scope_raw: u16,
    pub(in crate::bytecode) local_init_mask: u128,
    pub(in crate::bytecode) fast_read_locals: u128,
    pub(in crate::bytecode) fast_store_locals: u128,
    pub(in crate::bytecode) fast_assign_locals: u128,
    pub(in crate::bytecode) authoritative_slots: u128,
    pub(in crate::bytecode) initialized_mutable_slots: u128,
    pub(in crate::bytecode) realm_binding_slots: u128,
    pub(in crate::bytecode) realm_binding_generation: u64,
    /// Debug-only latch set whenever a slot's authority leaves its register
    /// (`ensure_upvalue_for_parent_slot` or dynamic-scope installation) during
    /// a dispatch segment; cleared at every segment boundary (`Vm::dispatch`)
    /// and asserted clear at every statically flagged local read/assign/update.
    #[cfg(debug_assertions)]
    pub(in crate::bytecode) authority_changed_in_segment: bool,
}

impl Default for ActiveFrameCache {
    fn default() -> Self {
        Self {
            slow_flags: 0,
            fast_local_flags: 0,
            active_reference_count: 0,
            binding_scope_raw: NO_BINDING_SCOPE,
            local_init_mask: 0,
            fast_read_locals: 0,
            fast_store_locals: 0,
            fast_assign_locals: 0,
            authoritative_slots: 0,
            initialized_mutable_slots: 0,
            realm_binding_slots: 0,
            realm_binding_generation: 0,
            #[cfg(debug_assertions)]
            authority_changed_in_segment: false,
        }
    }
}

impl ActiveFrameCache {
    #[cfg_attr(debug_assertions, inline(never))]
    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(in crate::bytecode) fn fast_read_slot_hot(&self, slot: usize) -> bool {
        (self.fast_local_flags & ALL_LOCALS_FAST_READ) != 0
            || (slot < 64 && ((self.fast_read_locals as u64) & (1_u64 << slot)) != 0)
    }

    #[cfg_attr(debug_assertions, inline(never))]
    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(in crate::bytecode) fn fast_read_two_hot(&self, s1: usize, s2: usize) -> bool {
        if (self.fast_local_flags & ALL_LOCALS_FAST_READ) != 0 {
            return true;
        }
        if (s1 | s2) < 64 {
            let mask = (1_u64 << s1) | (1_u64 << s2);
            return ((self.fast_read_locals as u64) & mask) == mask;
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
            return ((self.fast_read_locals as u64) & read_mask) == read_mask
                && ((self.fast_assign_locals as u64) & (1_u64 << dst)) != 0;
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
            return ((self.fast_read_locals as u64) & (1_u64 << src)) != 0
                && ((self.fast_assign_locals as u64) & (1_u64 << dst)) != 0;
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
        (!l1 || (s1 < 64 && ((self.fast_read_locals as u64) & (1_u64 << s1)) != 0))
            && (!l2 || (s2 < 64 && ((self.fast_read_locals as u64) & (1_u64 << s2)) != 0))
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
        let low = self.fast_read_locals as u64;
        (!l1 || (s1 < 64 && (low & (1_u64 << s1)) != 0))
            && (!l2 || (s2 < 64 && (low & (1_u64 << s2)) != 0))
            && (!l3 || (s3 < 64 && (low & (1_u64 << s3)) != 0))
    }

    #[cfg_attr(debug_assertions, inline(never))]
    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(in crate::bytecode) fn fast_assign_slot_hot(&self, slot: usize) -> bool {
        (self.fast_local_flags & ALL_LOCALS_FAST_ASSIGN) != 0
            || (slot < 64 && ((self.fast_assign_locals as u64) & (1_u64 << slot)) != 0)
    }

    #[cfg(debug_assertions)]
    #[inline]
    pub(in crate::bytecode) fn debug_assert_segment_authority_intact(&self) {
        debug_assert!(
            !self.authority_changed_in_segment,
            "slot authority changed during fast dispatch segment without exiting <false> mode"
        );
    }

    #[allow(dead_code)]
    #[inline]
    pub(in crate::bytecode) fn debug_fast_read_slot(&self, slot: usize) -> bool {
        #[cfg(debug_assertions)]
        self.debug_assert_segment_authority_intact();
        slot < 128 && (self.fast_read_locals & (1_u128 << slot)) != 0
    }

    #[allow(dead_code)]
    #[inline]
    pub(in crate::bytecode) fn debug_fast_assign_slot(&self, slot: usize) -> bool {
        #[cfg(debug_assertions)]
        self.debug_assert_segment_authority_intact();
        slot < 128 && (self.fast_assign_locals & (1_u128 << slot)) != 0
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
        slot < u128::BITS as usize && self.authoritative_slots & (1_u128 << slot) != 0
    }

    #[inline(always)]
    pub(in crate::bytecode) fn recompute_fast_local_masks(
        &mut self,
        mutable_mask: u128,
        num_locals: usize,
        direct_eval_with_stack: bool,
    ) {
        let auth = self.authoritative_slots;
        let init = self.local_init_mask;
        self.fast_store_locals = auth & mutable_mask;
        if direct_eval_with_stack {
            self.fast_read_locals = 0;
            self.fast_assign_locals = 0;
            self.fast_local_flags = 0;
        } else {
            self.fast_read_locals = auth & init;
            self.fast_assign_locals = auth & mutable_mask & init;
            self.fast_local_flags = compute_fast_local_flags(
                all_locals_mask(num_locals),
                self.fast_read_locals,
                self.fast_assign_locals,
            );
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
    pub(in crate::bytecode) stop_at_prologue: bool,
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
    pub(in crate::bytecode) promoted_globals:
        Option<Box<super::promoted_globals::PromotedGlobalsCache>>,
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
            stop_at_prologue: false,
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
            promoted_globals: None,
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

    pub(in crate::bytecode) fn defer_children(&mut self, pending: &mut Vec<Value>) {
        for cell in self.local_upvalues.drain(..).flatten() {
            cell.release_into(pending);
        }
        for cell in self.upvalues.drain(..) {
            cell.release_into(pending);
        }
        if let Some(mut scopes) = self.scope_instances.get_mut().take() {
            scopes.defer_children(pending);
        }
        if let Some(cell) = self.derived_this_cell.take() {
            cell.release_into(pending);
        }
        for region in self.class_regions.drain(..) {
            region.defer_children(pending);
        }
        for reference in self.resolved_bindings.drain(..).flatten() {
            reference.release_into(pending);
        }
        for mut finally in self.finally_stack.drain(..) {
            finally.defer_children(pending);
        }
        if let Some(mut abrupt) = self.pending_abrupt.take() {
            abrupt.defer_children(pending);
        }
        for mut value in self.with_stack.drain(..) {
            crate::value::teardown::defer_if_last(&mut value, pending);
        }
        for mut scope in self.disposable_scopes.drain(..) {
            scope.defer_children(pending);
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
        self.stop_at_prologue = false;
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
        self.promoted_globals = None;
    }
}

#[inline(always)]
pub(in crate::bytecode) fn resolve_frame_bytecode_and_realm<'a>(
    is_root: bool,
    root_bytecode: Option<&'a Bytecode>,
    root_env: Option<&'a ActivationContext>,
    prefix: &'a [Value],
    flags: u32,
    program: Option<&'a Bytecode>,
    owner: Option<&'a ActivationContext>,
) -> (&'a Bytecode, &'a Realm) {
    if !is_root
        && program.is_none()
        && owner.is_none()
        && let Some(f) = (prefix[0]).as_function()
    {
        return (
            f.bytecode.as_deref().expect("active callee bytecode"),
            f.creation_realm(),
        );
    }
    if is_root
        && let (Some(bc), Some(env)) = (root_bytecode.or(program), root_env)
        && (flags & ROOT_FULL_ENV) != 0
    {
        return (bc, env.realm());
    }
    resolve_frame_bytecode_and_realm_slow(
        is_root,
        root_bytecode,
        root_env,
        prefix,
        flags,
        program,
        owner,
    )
}

#[cold]
#[inline(never)]
fn resolve_frame_bytecode_and_realm_slow<'a>(
    is_root: bool,
    root_bytecode: Option<&'a Bytecode>,
    root_env: Option<&'a ActivationContext>,
    prefix: &'a [Value],
    flags: u32,
    program: Option<&'a Bytecode>,
    owner: Option<&'a ActivationContext>,
) -> (&'a Bytecode, &'a Realm) {
    (
        resolve_frame_bytecode(is_root, root_bytecode, prefix, program),
        resolve_frame_realm(is_root, flags, root_env, prefix, owner),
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
    owner: Option<&'a ActivationContext>,
) -> Option<&'a Value> {
    if is_root && (flags & ROOT_FULL_ENV) != 0 {
        return root_env.expect("root activation").initialized_receiver();
    }
    if let Some(env) = owner {
        return env.initialized_receiver();
    }
    if (flags & LEXICAL_THIS) == 0 {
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
    owner: Option<&'a ActivationContext>,
) -> Option<&'a crate::binding::ScopeCursor> {
    if is_root && (flags & ROOT_FULL_ENV) != 0 {
        return root_env.expect("root activation").scope_cursor();
    }
    owner.and_then(|env| env.scope_cursor())
}

#[inline(always)]
pub(in crate::bytecode) fn resolve_local_upvalue_cell<'a>(
    prefix: &'a [Value],
    flags: u32,
    cold: Option<&'a ColdFrame>,
    bytecode: &Bytecode,
    slot: usize,
) -> Option<&'a BindingCell> {
    if (flags & (READONLY_UPVALUES | DIRECT_MUTABLE_UPVALUES)) != 0
        && let Some(owner) = (prefix[0]).as_function()
    {
        if slot < FAST_RECEIVED_INDEX_BITS {
            let idx = bytecode.fast_received_index[slot];
            if idx != u8::MAX {
                return owner.upvalues.get(idx as usize);
            }
        } else if let Some(&Some(index)) = bytecode.binding_plan.received_indices.get(slot) {
            return owner.upvalues.get(index);
        }
    }
    cold.and_then(|c| c.local_upvalues.get(slot))
        .and_then(Option::as_ref)
}

#[inline(always)]
pub(in crate::bytecode) fn resolve_is_local_initialized(
    active: &ActiveFrameCache,
    cold: Option<&ColdFrame>,
    slot: usize,
) -> bool {
    if slot < 128 {
        (active.local_init_mask & (1_u128 << slot)) != 0
    } else {
        cold.and_then(|c| c.local_init_extra.get(slot - 128))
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
    pub(in crate::bytecode) fn top_header(&self) -> &ExecFrame {
        self.runtime
            .active_storage
            .frames
            .last()
            .expect("active frame header")
    }

    #[inline(always)]
    pub(in crate::bytecode) fn top_header_mut(&mut self) -> &mut ExecFrame {
        self.runtime
            .active_storage
            .frames
            .last_mut()
            .expect("active frame header")
    }

    #[inline(always)]
    pub(in crate::bytecode) fn top_base(&self) -> usize {
        self.top_header().base as usize
    }

    #[inline(always)]
    pub(in crate::bytecode) fn top_prefix(&self) -> &[Value] {
        let base = self.top_base();
        &self.runtime.active_storage.registers[base - PREFIX..base]
    }

    #[inline(always)]
    pub(in crate::bytecode) fn regs(&self) -> &[Value] {
        let h = self.top_header();
        let base = h.base as usize;
        let width = usize::from(h.width);
        &self.runtime.active_storage.registers[base..base + width]
    }

    #[inline(always)]
    pub(in crate::bytecode) fn regs_mut(&mut self) -> &mut [Value] {
        let h = self.top_header();
        let base = h.base as usize;
        let width = usize::from(h.width);
        &mut self.runtime.active_storage.registers[base..base + width]
    }

    #[inline(always)]
    pub(in crate::bytecode) fn ip(&self) -> usize {
        self.top_header().pc as usize
    }

    #[inline(always)]
    pub(in crate::bytecode) fn set_ip(&mut self, pc: usize) {
        let h = self.top_header_mut();
        h.pc = pc as u32;
        h.resume_pc = std::ptr::null();
    }

    #[inline(always)]
    pub(in crate::bytecode) fn current_bytecode(&self) -> &Bytecode {
        let top = self.top_index();
        let storage = &self.runtime.active_storage;
        let header = &storage.frames[top];
        if !header.bytecode.is_null() {
            let bc = super::unchecked::exec_frame_bytecode(header);
            #[cfg(debug_assertions)]
            {
                let base = header.base as usize;
                let expected = resolve_frame_bytecode(
                    top == self.boundary_depth,
                    self.root_bytecode,
                    &storage.registers[base - PREFIX..base],
                    storage.frame_program(top),
                );
                debug_assert!(std::ptr::eq(bc, expected));
            }
            return bc;
        }
        let base = header.base as usize;
        resolve_frame_bytecode(
            top == self.boundary_depth,
            self.root_bytecode,
            &storage.registers[base - PREFIX..base],
            storage.frame_program(top),
        )
    }

    #[inline]
    pub(in crate::bytecode) fn clone_current_bytecode(&self) -> FrameBytecode<'a> {
        let top = self.top_index();
        let storage = &self.runtime.active_storage;
        if top == self.boundary_depth
            && let Some(bc) = self.root_bytecode
        {
            return FrameBytecode::Borrowed(bc);
        }
        if let Some(bc) = storage.frame_program_rc(top) {
            return FrameBytecode::Shared(Rc::clone(bc));
        }
        let base = storage.frames[top].base as usize;
        let f = storage.registers[base - PREFIX]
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
        let storage = &self.runtime.active_storage;
        let header = &storage.frames[top];
        if !header.realm.is_null() {
            let rl = super::unchecked::exec_frame_realm(header);
            #[cfg(debug_assertions)]
            {
                let base = header.base as usize;
                let expected = resolve_frame_realm(
                    top == self.boundary_depth,
                    header.flags,
                    self.root_env.as_deref(),
                    &storage.registers[base - PREFIX..base],
                    storage.owner_at(top),
                );
                debug_assert!(std::ptr::eq(rl, expected));
            }
            return rl;
        }
        let base = header.base as usize;
        resolve_frame_realm(
            top == self.boundary_depth,
            header.flags,
            self.root_env.as_deref(),
            &storage.registers[base - PREFIX..base],
            storage.owner_at(top),
        )
    }

    #[inline(always)]
    pub(in crate::bytecode) fn creation_context_ref(&self) -> &Rc<CreationContext> {
        let top = self.top_index();
        let storage = &self.runtime.active_storage;
        let header = &storage.frames[top];
        let base = header.base as usize;
        let owner = if (header.flags & super::super::frame_bank::HAS_OWNER) != 0
            || storage.has_unflagged_owner()
        {
            storage.owner_at(top)
        } else {
            None
        };
        resolve_frame_creation(
            top == self.boundary_depth,
            header.flags,
            self.root_env.as_deref(),
            &storage.registers[base - PREFIX..base],
            owner,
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
        self.cold().is_some_and(|cold| cold.stop_at_prologue)
    }

    #[inline(always)]
    pub(in crate::bytecode) fn set_stop_at_prologue(&mut self, value: bool) {
        if value {
            self.cold_mut().stop_at_prologue = true;
        } else if let Some(cold) = self.cold_opt_mut() {
            cold.stop_at_prologue = false;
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
            *flags = (*flags | DIRECT_EVAL_WITH_STACK)
                & !(FAST_CAPTURED_CELLS | CLEAN_GLOBAL_SCRIPT | PROMOTE_GLOBAL_SLOTS);
            #[cfg(debug_assertions)]
            {
                self.active.authority_changed_in_segment = true;
            }
        } else {
            *flags &= !DIRECT_EVAL_WITH_STACK;
        }
    }

    #[inline(always)]
    pub(in crate::bytecode) fn scope_cursor(&self) -> Option<&crate::binding::ScopeCursor> {
        let top = self.top_index();
        let storage = &self.runtime.active_storage;
        let header = &storage.frames[top];
        resolve_frame_scope_cursor(
            top == self.boundary_depth,
            header.flags,
            self.root_env.as_deref(),
            storage.owner_at(top),
        )
    }

    #[inline(always)]
    pub(in crate::bytecode) fn owner_env_ref(&self) -> Option<&ActivationContext> {
        let top = self.top_index();
        let storage = &self.runtime.active_storage;
        let header = &storage.frames[top];
        if top == self.boundary_depth && (header.flags & ROOT_FULL_ENV) != 0 {
            self.root_env.as_deref()
        } else {
            storage.owner_at(top)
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
        let flags = self.runtime.active_storage.frames[top].flags;
        if top == self.boundary_depth && (flags & ROOT_FULL_ENV) != 0 {
            return self.root_env.as_deref_mut().expect("root activation");
        }
        if (flags & super::super::frame_bank::HAS_OWNER) == 0
            && self.runtime.active_storage.owner_at(top).is_none()
        {
            self.materialize_top_owner_cold(top);
        }
        self.runtime
            .active_storage
            .owner_mut(top)
            .expect("materialized activation")
    }

    #[cold]
    #[inline(never)]
    fn materialize_top_owner_cold(&mut self, top: usize) {
        self.runtime.active_storage.frames[top].flags &= !FAST_CAPTURED_CELLS;
        let base = self.runtime.active_storage.frames[top].base as usize;
        let prefix = &self.runtime.active_storage.registers[base - PREFIX..base];
        let Some(function) = (prefix[0]).as_function() else {
            unreachable!("indexed frame must carry callee function");
        };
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
        if let Some(bc) = function.bytecode.as_deref()
            && let Some(prologue_pc) = bc.binding_plan.prologue_end
            && (self.runtime.active_storage.frames[top].pc as usize) > prologue_pc
            && let Some(scope) = bc
                .binding_plan
                .pc_scopes
                .get(prologue_pc + 1)
                .or_else(|| bc.binding_plan.pc_scopes.get(prologue_pc))
        {
            let target = bc.binding_plan.scopes[scope.0].variable_target;
            context.select_variable_boundary(target);
        }
        self.runtime
            .active_storage
            .set_owner(top, Box::new(context));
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
        if scope.is_some() {
            if (self.top_header().flags & CLEAN_SIMPLE) != 0 {
                self.demote_clean_simple_to_cold();
            }
            self.top_header_mut().flags &= !FAST_CAPTURED_CELLS;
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
            bc.frame_template().map_or_else(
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
        let storage = &self.runtime.active_storage;
        let header = &storage.frames[top];
        let flags = header.flags;
        if (flags & (READONLY_UPVALUES | DIRECT_MUTABLE_UPVALUES | HAS_INLINE_CELLS)) != 0 {
            let base = header.base as usize;
            let prefix = &storage.registers[base - PREFIX..base];
            if let Some(owner) = (prefix[0]).as_function() {
                let bytecode = if !header.bytecode.is_null() {
                    super::unchecked::exec_frame_bytecode(header)
                } else {
                    resolve_frame_bytecode(
                        top == self.boundary_depth,
                        self.root_bytecode,
                        prefix,
                        storage.frame_program(top),
                    )
                };
                if (flags & (READONLY_UPVALUES | DIRECT_MUTABLE_UPVALUES)) != 0 {
                    if slot < FAST_RECEIVED_INDEX_BITS {
                        let idx = bytecode.fast_received_index[slot];
                        if idx != u8::MAX {
                            return owner.upvalues.get(idx as usize);
                        }
                    } else if let Some(&Some(index)) =
                        bytecode.binding_plan.received_indices.get(slot)
                    {
                        return owner.upvalues.get(index);
                    }
                }
                if (flags & HAS_INLINE_CELLS) != 0
                    && slot < 64
                    && let Some(tpl) = bytecode.frame_template()
                {
                    let cidx = tpl.fast_cell_index[slot];
                    if cidx != u8::MAX && prefix[3].as_number().is_some() {
                        let cell_base =
                            crate::bytecode::frame_bank::unpack_inline_cell_base(&prefix[3]);
                        return storage
                            .cells
                            .get(cell_base + usize::from(cidx))
                            .and_then(Option::as_ref);
                    }
                }
            }
        }
        storage
            .aux_ref(header.aux_idx())
            .and_then(|a| a.cold.as_deref())
            .and_then(|c| c.local_upvalues.get(slot))
            .and_then(Option::as_ref)
    }

    #[inline(always)]
    pub(in crate::bytecode) fn upvalues(&self) -> &[BindingCell] {
        self.cold().map_or(&[], |cold| &cold.upvalues)
    }

    #[inline(always)]
    pub(in crate::bytecode) fn cold(&self) -> Option<&ColdFrame> {
        let top = self.top_index();
        self.runtime.active_storage.frame_cold(top)
    }

    #[inline(always)]
    pub(in crate::bytecode) fn cold_opt_mut(&mut self) -> Option<&mut ColdFrame> {
        let top = self.top_index();
        self.runtime.active_storage.frame_cold_mut(top)
    }

    #[inline]
    pub(in crate::bytecode) fn cold_mut(&mut self) -> &mut ColdFrame {
        let top = self.top_index();
        if self.runtime.active_storage.frame_cold(top).is_none() {
            self.demote_clean_simple_to_cold();
        }
        self.runtime
            .active_storage
            .frame_cold_mut(top)
            .unwrap_or_else(|| unreachable!("cold frame just materialized"))
    }

    #[cold]
    #[inline(never)]
    pub(in crate::bytecode) fn demote_clean_simple_to_cold(&mut self) {
        let mut cold = self.runtime.frame_stacks.general().take_cold();
        cold.local_init_mask = self.active.local_init_mask;
        cold.authoritative_slots = self.active.authoritative_slots;
        cold.initialized_mutable_slots = self.active.initialized_mutable_slots;
        cold.realm_binding_slots = self.active.realm_binding_slots;
        cold.realm_binding_generation = self.active.realm_binding_generation;
        cold.active_reference_count = self.active.active_reference_count;
        cold.binding_scope_raw = self.active.binding_scope_raw;
        let num_locals = self.num_locals();
        if num_locals > 128 {
            cold.local_init_extra.resize(num_locals - 128, false);
        }
        let top = self.top_index();
        self.migrate_special_template_state_to_cold(top, &mut cold);
        // Preserve `FAST_CAPTURED_CELLS` (its invariant depends only on absence
        // of dynamic scopes / `with` / direct eval, never on `CLEAN_SIMPLE`) and
        // `LAZY_ARGUMENTS` (which stays deferred until `arguments` or a sloppy
        // mapped parameter is actually materialized).
        self.runtime.active_storage.frames[top].flags &=
            !(CLEAN_SIMPLE | PROMOTE_RO_UPVALUES | EXEC_STATIC_ACTIVE | HAS_INLINE_CELLS);
        self.runtime.active_storage.frames[top].active_ptr = std::ptr::null_mut();
        self.runtime.active_storage.set_frame_cold(top, Some(cold));
    }

    /// Migrates any `HAS_INLINE_CELLS` cells on frame `top` into `cold`,
    /// clearing `prefix[3]` and stripping `HAS_INLINE_CELLS` from
    /// `frames[top].flags`. `LAZY_ARGUMENTS` stays deferred until demanded.
    #[cold]
    #[inline(never)]
    pub(in crate::bytecode) fn migrate_special_template_state_to_cold(
        &mut self,
        top: usize,
        cold: &mut ColdFrame,
    ) {
        let flags = self.runtime.active_storage.frames[top].flags;
        let base = self.runtime.active_storage.frames[top].base as usize;

        if (flags & HAS_INLINE_CELLS) != 0 {
            let cell_base = crate::bytecode::frame_bank::unpack_inline_cell_base(
                &self.runtime.active_storage.registers[base - PREFIX + 3],
            );
            let callee = self.runtime.active_storage.registers[base - PREFIX]
                .as_function()
                .expect("HAS_INLINE_CELLS frame carries callee")
                .clone();
            let bc = callee.bytecode.as_deref().expect("callee bytecode");
            let tpl = bc.frame_template().expect("HAS_INLINE_CELLS template");
            if cold.local_upvalues.len() < bc.locals.len() {
                cold.local_upvalues.resize_with(bc.locals.len(), || None);
            }
            for (cidx, &slot) in tpl.cell_slots.iter().enumerate() {
                let cell = self.runtime.active_storage.cells[cell_base + cidx].take();
                cold.local_upvalues[usize::from(slot)] = cell;
            }
            clear_slot(&mut self.runtime.active_storage.registers[base - PREFIX + 3]);
            if self.runtime.active_storage.cell_top == cell_base + tpl.cell_slots.len() {
                self.runtime.active_storage.cell_top = cell_base;
            }
            self.runtime.active_storage.frames[top].flags &= !HAS_INLINE_CELLS;
        }
    }

    /// Materializes a `LAZY_ARGUMENTS` frame's deferred `Arguments` object and
    /// any sloppy mapped-parameter `BindingCell`s directly into `cold`.
    #[cold]
    #[inline(never)]
    fn materialize_lazy_arguments_into_cold(&mut self, top: usize, cold: &mut ColdFrame) {
        let base = self.runtime.active_storage.frames[top].base as usize;
        let full_width = usize::from(self.runtime.active_storage.frames[top].width);
        let callee = self.runtime.active_storage.registers[base - PREFIX]
            .as_function()
            .expect("LAZY_ARGUMENTS frame carries callee")
            .clone();
        let bc = callee.bytecode.as_deref().expect("callee bytecode");
        let num_regs = usize::from(bc.reg_code.num_registers);
        let arg_slot = bc
            .binding_plan
            .arguments_slot
            .expect("LAZY_ARGUMENTS frame has arguments_slot");
        let argc = full_width.saturating_sub(num_regs);
        let mut raw_args = Vec::with_capacity(argc);
        for slot in &mut self.runtime.active_storage.registers[base + num_regs..base + full_width] {
            raw_args.push(std::mem::replace(slot, Value::undefined()));
        }
        self.runtime.active_storage.frames[top].width = num_regs as u16;
        if cold.local_upvalues.len() < bc.locals.len() {
            cold.local_upvalues.resize_with(bc.locals.len(), || None);
        }
        let sloppy_mapped = !callee.is_strict && callee.params.is_simple();
        let mut mapped: Vec<Option<BindingCell>> = Vec::with_capacity(argc);
        for (index, val_slot) in raw_args.iter_mut().enumerate() {
            if sloppy_mapped && let Some(pslot) = bc.mapped_argument_slot(index) {
                let cell = cold.local_upvalues[pslot]
                    .get_or_insert_with(|| {
                        let cur_val = std::mem::replace(
                            &mut self.runtime.active_storage.registers[base + pslot],
                            Value::undefined(),
                        );
                        let meta = bc
                            .binding_meta(pslot)
                            .expect("mapped parameter binding metadata");
                        let c = BindingCell::with_metadata(meta, Some(cur_val));
                        if pslot < 128 {
                            let bit = 1_u128 << pslot;
                            self.active.authoritative_slots &= !bit;
                            self.active.local_init_mask &= !bit;
                            if c.validates_initialized_mutable(&bc.locals[pslot].name) {
                                self.active.initialized_mutable_slots |= bit;
                            }
                        }
                        c
                    })
                    .clone();
                *val_slot = Value::undefined();
                mapped.push(Some(cell));
            } else {
                mapped.push(None);
            }
        }
        let args_value =
            crate::function::ArgumentsRecipe::materialize_direct(&callee, raw_args, mapped);
        let args_cell = BindingCell::with_metadata(
            bc.binding_meta(arg_slot)
                .expect("arguments binding metadata"),
            Some(args_value),
        );
        cold.local_upvalues[arg_slot] = Some(args_cell);
        if arg_slot < 128 {
            let bit = 1_u128 << arg_slot;
            self.active.authoritative_slots &= !bit;
            self.active.local_init_mask &= !bit;
        }
        let direct_eval_with = self.direct_eval_with_stack();
        self.active.recompute_fast_local_masks(
            bc.mutable_mask(),
            bc.locals.len(),
            direct_eval_with,
        );
        cold.local_init_mask = self.active.local_init_mask;
        cold.authoritative_slots = self.active.authoritative_slots;
        cold.initialized_mutable_slots = self.active.initialized_mutable_slots;
        self.active.slow_flags |= super::SLOW_AUTHORITY;
        #[cfg(debug_assertions)]
        {
            self.active.authority_changed_in_segment = true;
        }
    }

    #[inline(always)]
    pub(in crate::bytecode) fn ensure_lazy_arguments_materialized(&mut self) {
        if (self.top_header().flags & LAZY_ARGUMENTS) != 0 {
            self.materialize_lazy_arguments_now();
        }
    }

    #[cold]
    #[inline(never)]
    fn materialize_lazy_arguments_now(&mut self) {
        let top = self.top_index();
        if self.runtime.active_storage.frame_cold(top).is_none() {
            self.demote_clean_simple_to_cold();
        }
        let mut cold = self
            .runtime
            .active_storage
            .take_frame_cold(top)
            .expect("cold frame just ensured");
        self.materialize_lazy_arguments_into_cold(top, &mut cold);
        self.runtime.active_storage.frames[top].flags &= !LAZY_ARGUMENTS;
        self.runtime.active_storage.set_frame_cold(top, Some(cold));
    }

    /// Saves hot `self.active` state back into the active top frame's header or
    /// `ColdFrame` before pushing a callee or detaching a suspended generator.
    #[inline(always)]
    pub(in crate::bytecode) fn flush_active_to_top(&mut self) {
        let top = self.runtime.active_storage.frames.len() - 1;
        self.flush_active_to_idx(top);
    }

    #[inline(always)]
    pub(in crate::bytecode) fn flush_active_to_idx(&mut self, idx: usize) {
        let flags = self.runtime.active_storage.frames[idx].flags;
        if (flags & CLEAN_SIMPLE) != 0 {
            debug_assert!(self.runtime.active_storage.frame_cold(idx).is_none());
            if (flags & EXEC_STATIC_ACTIVE) == 0 {
                let mask = self.active.local_init_mask as u32;
                if (flags & HAS_INLINE_CELLS) != 0 {
                    let base = self.runtime.active_storage.frames[idx].base as usize;
                    let cell_base = crate::bytecode::frame_bank::unpack_inline_cell_base(
                        &self.runtime.active_storage.registers[base - PREFIX + 3],
                    );
                    self.runtime.active_storage.registers[base - PREFIX + 3] =
                        crate::bytecode::frame_bank::pack_inline_cell_prefix3(cell_base, mask);
                } else {
                    self.runtime.active_storage.frames[idx].set_aux_or_written(mask);
                }
            }
        } else {
            self.flush_active_to_cold_at(idx);
        }
    }

    #[cold]
    #[inline(never)]
    fn flush_active_to_cold_at(&mut self, idx: usize) {
        let cold = self
            .runtime
            .active_storage
            .frame_cold_mut(idx)
            .expect("non-clean frame has ColdFrame");
        cold.local_init_mask = self.active.local_init_mask;
        cold.authoritative_slots = self.active.authoritative_slots;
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
        let storage = &self.runtime.active_storage;
        let header = &storage.frames[top];
        if (header.flags & EXEC_STATIC_ACTIVE) != 0 {
            debug_assert!(storage.frame_cold(top).is_none());
            let mut active = super::unchecked::exec_frame_copy_static_active(header);
            if (header.flags & (READONLY_UPVALUES | DIRECT_MUTABLE_UPVALUES)) != 0 {
                let base = header.base as usize;
                let Some(func) = (storage.registers[base - PREFIX]).as_function() else {
                    unreachable!("CLEAN_SIMPLE frame carries callee function in prefix[0]");
                };
                if func.realm_upvalue_slots != 0 {
                    let bc = func.bytecode.as_deref().expect("active callee bytecode");
                    let tpl = bc
                        .frame_template()
                        .expect("CLEAN_SIMPLE frame has FrameTemplate");
                    active.realm_binding_slots =
                        func.realm_upvalue_slots & tpl.received_upvalue_mask;
                }
            }
            self.active = active;
        } else if (header.flags & CLEAN_SIMPLE) != 0 {
            debug_assert!(storage.frame_cold(top).is_none());
            let base = header.base as usize;
            let Some(func) = (storage.registers[base - PREFIX]).as_function() else {
                unreachable!("CLEAN_SIMPLE frame carries callee function in prefix[0]");
            };
            let bc = func.bytecode.as_deref().expect("active callee bytecode");
            let tpl = bc
                .frame_template()
                .expect("CLEAN_SIMPLE frame has FrameTemplate");
            if header.aux_or_written() == tpl.local_init_mask as u32 {
                let upv_flags = header.flags & (READONLY_UPVALUES | DIRECT_MUTABLE_UPVALUES);
                let (initialized_mutable_slots, realm_binding_slots) = if upv_flags == 0 {
                    (tpl.cell_init_mutable_mask, 0_u128)
                } else {
                    let ims = tpl.cell_init_mutable_mask
                        | if (upv_flags & DIRECT_MUTABLE_UPVALUES) != 0
                            && func.has_initialized_mutable_upvalues()
                        {
                            tpl.initialized_mutable_cells
                        } else {
                            0
                        };
                    (ims, func.realm_upvalue_slots & tpl.received_upvalue_mask)
                };
                self.active = ActiveFrameCache {
                    slow_flags: 0,
                    fast_local_flags: tpl.fast_local_flags,
                    active_reference_count: 0,
                    binding_scope_raw: NO_BINDING_SCOPE,
                    local_init_mask: tpl.local_init_mask,
                    fast_read_locals: tpl.fast_read_locals,
                    fast_store_locals: tpl.fast_store_locals,
                    fast_assign_locals: tpl.fast_assign_locals,
                    authoritative_slots: tpl.base_authoritative_slots,
                    initialized_mutable_slots,
                    realm_binding_slots,
                    realm_binding_generation: u64::MAX,
                    #[cfg(debug_assertions)]
                    authority_changed_in_segment: false,
                };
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
        let base = header.base as usize;
        let Some(func) = (self.runtime.active_storage.registers[base - PREFIX]).as_function()
        else {
            unreachable!("CLEAN_SIMPLE frame carries callee function in prefix[0]");
        };
        let bc = func.bytecode.as_deref().expect("active callee bytecode");
        let tpl = bc
            .frame_template()
            .expect("CLEAN_SIMPLE frame has FrameTemplate");
        let upv_flags = header.flags & (READONLY_UPVALUES | DIRECT_MUTABLE_UPVALUES);
        let (initialized_mutable_slots, realm_binding_slots) = if upv_flags == 0 {
            (tpl.cell_init_mutable_mask, 0_u128)
        } else {
            let ims = tpl.cell_init_mutable_mask
                | if (upv_flags & DIRECT_MUTABLE_UPVALUES) != 0
                    && func.has_initialized_mutable_upvalues()
                {
                    tpl.initialized_mutable_cells
                } else {
                    0
                };
            (ims, func.realm_upvalue_slots & tpl.received_upvalue_mask)
        };
        let init_lo = if (header.flags & HAS_INLINE_CELLS) != 0 {
            crate::bytecode::frame_bank::unpack_inline_cell_init_mask(
                &self.runtime.active_storage.registers[base - PREFIX + 3],
            )
        } else {
            header.aux_or_written()
        };
        let init = (tpl.local_init_mask & !0xffff_ffff_u128) | u128::from(init_lo);
        let auth = tpl.base_authoritative_slots;
        let fast_store = tpl.fast_store_locals;
        let fast_read = auth & init;
        let fast_assign = fast_store & init;
        self.active = ActiveFrameCache {
            slow_flags: 0,
            fast_local_flags: compute_fast_local_flags(tpl.all_locals_mask, fast_read, fast_assign),
            active_reference_count: 0,
            binding_scope_raw: NO_BINDING_SCOPE,
            local_init_mask: init,
            fast_read_locals: fast_read,
            fast_store_locals: fast_store,
            fast_assign_locals: fast_assign,
            authoritative_slots: auth,
            initialized_mutable_slots,
            realm_binding_slots,
            realm_binding_generation: u64::MAX,
            #[cfg(debug_assertions)]
            authority_changed_in_segment: false,
        };
    }

    #[cold]
    #[inline(never)]
    fn load_active_from_cold(&mut self) {
        let top = self.runtime.active_storage.frames.len() - 1;
        let storage = &self.runtime.active_storage;
        let header = &storage.frames[top];
        let base = header.base as usize;
        let bc = resolve_frame_bytecode(
            top == self.boundary_depth,
            self.root_bytecode,
            &storage.registers[base - PREFIX..base],
            storage.frame_program(top),
        );
        let mutable_mask = bc.mutable_mask();
        let num_locals = bc.locals.len();
        let direct_eval_with = (header.flags & DIRECT_EVAL_WITH_STACK) != 0;
        let cold = storage
            .frame_cold(top)
            .expect("non-clean frame has ColdFrame");
        let mut active = ActiveFrameCache {
            slow_flags: 0,
            fast_local_flags: 0,
            active_reference_count: cold.active_reference_count,
            binding_scope_raw: cold.binding_scope_raw,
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
        resolve_is_local_initialized(&self.active, self.cold(), slot)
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
            let bit = 1_u128 << slot;
            if (self.active.local_init_mask & bit) == 0 {
                debug_assert_eq!(
                    self.top_header().flags & super::super::frame_bank::EXEC_STATIC_ACTIVE,
                    0,
                    "EXEC_STATIC_ACTIVE frame must never mutate local_init_mask in set_local"
                );
                if slot >= 32 && (self.top_header().flags & CLEAN_SIMPLE) != 0 {
                    self.demote_clean_simple_to_cold();
                }
                self.active.local_init_mask |= bit;
                if (self.active.authoritative_slots & bit) != 0 && !self.direct_eval_with_stack() {
                    self.active.fast_read_locals |= bit;
                    if (self.active.fast_store_locals & bit) != 0 {
                        self.active.fast_assign_locals |= bit;
                    }
                    let all_mask = all_locals_mask(self.num_locals());
                    self.active.fast_local_flags = compute_fast_local_flags(
                        all_mask,
                        self.active.fast_read_locals,
                        self.active.fast_assign_locals,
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
            let bit = 1_u128 << slot;
            if (self.active.local_init_mask & bit) != 0 {
                debug_assert_eq!(
                    self.top_header().flags & super::super::frame_bank::EXEC_STATIC_ACTIVE,
                    0,
                    "EXEC_STATIC_ACTIVE frame must never mutate local_init_mask in clear_local_slot"
                );
                if slot >= 32 && (self.top_header().flags & CLEAN_SIMPLE) != 0 {
                    self.demote_clean_simple_to_cold();
                }
                self.active.local_init_mask &= !bit;
                self.recompute_fast_local_masks();
            }
        } else if let Some(cold) = self.runtime.active_storage.frame_cold_mut(self.top_index())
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
                let bit = 1_u128 << slot;
                if (self.active.local_init_mask & bit) != 0 {
                    debug_assert_eq!(
                        self.top_header().flags & super::super::frame_bank::EXEC_STATIC_ACTIVE,
                        0,
                        "EXEC_STATIC_ACTIVE frame must never mutate local_init_mask in take_local_slot"
                    );
                }
                if slot >= 32 && (self.top_header().flags & CLEAN_SIMPLE) != 0 {
                    self.demote_clean_simple_to_cold();
                }
                self.active.local_init_mask &= !bit;
                self.recompute_fast_local_masks();
            } else if let Some(cold) = self.runtime.active_storage.frame_cold_mut(self.top_index())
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
        let base = h.base as usize;
        let width = usize::from(h.width);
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
        let top = self.top_index();
        self.runtime
            .active_storage
            .frame_cold_mut(top)
            .and_then(|cold| cold.resume_mode.take())
    }
}
