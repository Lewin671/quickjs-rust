//! Zero-copy 8-byte read-only handle (`FrameMeta`) over the active
//! [`FastFrame`] for out-of-line Tier B helpers in `Vm::dispatch`.

use super::unchecked::FastFrame;
use super::*;
use crate::bytecode::frame_bank::{
    DIRECT_EVAL_WITH_STACK, DIRECT_MUTABLE_UPVALUES, FAST_RECEIVED_INDEX_BITS, FrameHeader,
    HAS_GLOBAL_ROOT, HAS_MODULE_IMPORTS, LEXICAL_THIS, READONLY_UPVALUES,
};
use crate::bytecode::global_binding_cache::GlobalBindingCache;
use crate::bytecode::vm::frame_access::{
    resolve_frame_initialized_receiver, resolve_frame_scope_cursor, resolve_is_local_initialized,
    resolve_local_upvalue_cell,
};

/// Zero-copy 8-byte read-only handle to the active [`FastFrame`] metadata
/// passed to out-of-line Tier B helpers.
#[derive(Clone, Copy)]
pub(super) struct FrameMeta<'r>(&'r FastFrame);

impl<'r> FrameMeta<'r> {
    #[inline(always)]
    pub(super) fn from_fast_frame(frame: &'r FastFrame) -> Self {
        Self(frame)
    }

    #[inline(always)]
    pub(super) fn prefix(&self) -> &'r [Value] {
        self.0.prefix()
    }

    #[inline(always)]
    pub(super) fn header(&self) -> Option<&'r FrameHeader> {
        self.0.header()
    }

    #[inline(always)]
    pub(super) fn header_flags(&self) -> u32 {
        self.0.header_flags()
    }

    #[inline(always)]
    pub(super) fn callee_fn(&self) -> Option<&'r crate::Function> {
        self.0.callee_fn()
    }

    #[inline(always)]
    pub(super) fn bytecode(&self) -> &'r Bytecode {
        self.0.bytecode()
    }

    #[inline(always)]
    pub(super) fn realm(&self) -> &'r Realm {
        self.0.realm()
    }

    #[inline(always)]
    pub(super) fn domain(&self) -> &'r crate::property::atom::AtomDomain {
        self.0.domain()
    }

    #[inline(always)]
    pub(super) fn root_env(&self) -> Option<&'r crate::context::ActivationContext> {
        self.0.root_env()
    }

    #[inline(always)]
    pub(super) fn is_root(&self) -> bool {
        self.0.is_root()
    }

    #[inline(always)]
    pub(super) fn direct_eval_with_stack(&self) -> bool {
        (self.header_flags() & DIRECT_EVAL_WITH_STACK) != 0
    }

    #[inline(always)]
    pub(super) fn has_global_binding_root(&self) -> bool {
        (self.header_flags() & HAS_GLOBAL_ROOT) != 0
    }

    #[inline(always)]
    pub(super) fn has_module_imports(&self) -> bool {
        (self.header_flags() & HAS_MODULE_IMPORTS) != 0
    }

    #[inline(always)]
    pub(super) fn scope_cursor_is_none(&self) -> bool {
        match self.header() {
            Some(header) => resolve_frame_scope_cursor(
                self.is_root(),
                self.header_flags(),
                self.root_env(),
                header,
            )
            .is_none(),
            None => true,
        }
    }

    #[inline(always)]
    pub(super) fn indexed_cell_slots(&self) -> u128 {
        if self.has_global_binding_root() {
            0
        } else {
            self.bytecode().binding_plan.indexed_cells
        }
    }

    #[inline(always)]
    pub(super) fn cold_local_upvalues(&self) -> Option<&'r [Option<BindingCell>]> {
        self.header()?
            .cold
            .as_deref()
            .map(|cold| cold.local_upvalues.as_slice())
    }

    #[inline(always)]
    pub(super) fn local_upvalue_cell(&self, slot: usize) -> Option<&'r BindingCell> {
        if (self.header_flags() & (READONLY_UPVALUES | DIRECT_MUTABLE_UPVALUES)) != 0
            && let Some(owner) = self.callee_fn()
        {
            if slot < FAST_RECEIVED_INDEX_BITS {
                let idx = self.bytecode().fast_received_index[slot];
                if idx != u8::MAX {
                    return owner.upvalues.get(idx as usize);
                }
            } else if let Some(&Some(index)) =
                self.bytecode().binding_plan.received_indices.get(slot)
            {
                return owner.upvalues.get(index);
            }
            return None;
        }
        if let Some(header) = self.header() {
            resolve_local_upvalue_cell(self.prefix(), header, self.bytecode(), slot)
        } else {
            None
        }
    }

    #[inline(always)]
    pub(super) fn is_local_initialized(&self, active: &ActiveFrameCache, slot: usize) -> bool {
        if slot < 128 {
            (active.local_init_mask & (1_u128 << slot)) != 0
        } else if let Some(header) = self.header() {
            resolve_is_local_initialized(active, header, slot)
        } else {
            false
        }
    }

    #[inline(always)]
    pub(super) fn initialized_receiver(&self) -> Option<&'r Value> {
        if let Some(header) = self.header() {
            resolve_frame_initialized_receiver(
                self.is_root(),
                self.header_flags(),
                self.root_env(),
                self.prefix(),
                header,
            )
        } else if (self.header_flags() & LEXICAL_THIS) == 0 {
            Some(&self.prefix()[1])
        } else {
            None
        }
    }

    #[inline(always)]
    pub(super) fn fast_global_guards(&self, active: &ActiveFrameCache) -> bool {
        let hf = self.header_flags();
        if (hf & crate::bytecode::frame_bank::CLEAN_SIMPLE) != 0 {
            debug_assert!(
                !active.has_binding_scope()
                    && active.active_reference_count == 0
                    && !self.direct_eval_with_stack()
                    && self.scope_cursor_is_none()
                    && !self.has_module_imports()
            );
            return true;
        }
        if (hf & crate::bytecode::frame_bank::CLEAN_GLOBAL_SCRIPT) != 0 {
            debug_assert!(
                !self.direct_eval_with_stack()
                    && self.scope_cursor_is_none()
                    && !self.has_module_imports()
            );
            return !active.has_binding_scope() && active.active_reference_count == 0;
        }
        !active.has_binding_scope()
            && active.active_reference_count == 0
            && !self.direct_eval_with_stack()
            && self.scope_cursor_is_none()
            && !self.has_module_imports()
    }

    #[inline(always)]
    pub(super) fn can_fast_read_global(
        &self,
        active: &ActiveFrameCache,
        cache: &GlobalBindingCache,
    ) -> bool {
        if !self.fast_global_guards(active) {
            return false;
        }
        if !self.has_global_binding_root() {
            if cache.sloppy_fallback_slot != NO_REG
                && self.is_local_initialized(active, cache.sloppy_fallback_slot as usize)
            {
                return false;
            }
            if cache.has_global_hoist_slot {
                return false;
            }
        }
        true
    }
}

/// Non-materializing `NewFunction` fast path for zero-capture plain closures
/// created inside `CLEAN_SIMPLE` fast frames (no upvalues, no `with`/eval
/// scope cursor, no generator/async intrinsic wiring, no lexical call owner).
#[inline(never)]
pub(super) fn try_fast_new_function<'s, 'c>(
    mut regs: super::unchecked::RegWindow<'s, '_>,
    frame: super::unchecked::FrameRef<'s, 'c>,
    inst: super::unchecked::NonTermInst<'s, 'c>,
) -> bool {
    let active = frame.active_ref().get();
    let meta = frame.meta();
    let raw = inst.raw();
    let dst = raw.a;
    let fn_idx = raw.imm as usize;
    let tables = frame.tables();
    let regs = regs.as_slice_mut(&tables);
    if (meta.header_flags() & crate::bytecode::frame_bank::CLEAN_SIMPLE) == 0
        || active.has_binding_scope()
        || !meta.scope_cursor_is_none()
        || meta.bytecode().contains_direct_eval()
    {
        return false;
    }
    let Some(tpl) = meta.bytecode().reg_code.functions.get(fn_idx) else {
        return false;
    };
    if !tpl.bytecode.binding_plan.received.is_empty()
        || tpl.is_generator
        || tpl.is_async
        || (tpl.lexical_this && tpl.bytecode.needs_lexical_owner())
        || tpl.bytecode.has_dynamic_scope_tree()
    {
        return false;
    }
    let Some(callee) = meta.callee_fn() else {
        return false;
    };
    if meta
        .header()
        .is_some_and(|header| header.service.owner.get().is_some())
    {
        return false;
    }
    let creation = callee.creation_context();
    let function = crate::Function::new_user_compiled(crate::function::CompiledUserFunction {
        name: tpl.name.clone(),
        has_name_binding: tpl.has_name_binding,
        params: std::rc::Rc::clone(&tpl.params),
        creation: std::rc::Rc::clone(creation),
        bytecode: std::rc::Rc::clone(&tpl.bytecode),
        source_text: tpl.source_text.clone(),
        local_names: std::rc::Rc::clone(&tpl.local_names),
        constructable: tpl.constructable,
        is_strict: tpl.is_strict,
        lexical_this: tpl.lexical_this,
        lexical_arguments: tpl.lexical_arguments,
        lexical_call: None,
        is_generator: false,
        is_async: false,
        is_class_constructor: false,
        is_derived_constructor: false,
        owner_kind: crate::context::OwnerKind::Function,
        home_object: None,
        super_constructor: None,
        lexical_scope: None,
        upvalues: Vec::new(),
    });
    if tpl.static_no_capture_fast_call_kind != 0 && creation.imports().is_empty() {
        function
            .fast_call_kind
            .set(tpl.static_no_capture_fast_call_kind);
    }
    crate::bytecode::frame_bank::store_slot(&mut regs[dst as usize], Value::function(function));
    true
}
