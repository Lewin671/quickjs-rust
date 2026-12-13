//! Service views borrow a full activation or index directly into
//! `RuntimeServices::active_storage`. Only demand for semantic Context state
//! allocates an owner; metadata queries and VM<->Rust boundary crossings move
//! zero frame or prefix bytes and hold zero slice references across re-entry.
use super::{ActivationContext, CreationContext};
use crate::bytecode::frame_bank::{FrameStorage, LEXICAL_THIS, PREFIX};
use crate::{Function, Value};
use std::rc::Rc;

#[inline(always)]
fn frame_prefix(storage: &FrameStorage, idx: usize) -> (&Function, &[Value]) {
    let base = storage.frames[idx].base as usize;
    let prefix = &storage.registers[base - PREFIX..base];
    let crate::ValueView::Function(function) = (prefix[0]).view() else {
        unreachable!("indexed frame must carry callee function");
    };
    (function, prefix)
}

#[cold]
#[inline(never)]
fn materialize_frame_activation(storage: &FrameStorage, idx: usize) -> Box<ActivationContext> {
    crate::diagnostics::count!(indexed_context_materializations);
    let (function, prefix) = frame_prefix(storage, idx);
    let mut context = crate::function::enter_indexed_activation_with_creation(
        function,
        function.creation_context().clone(),
    );
    crate::function::bind_indexed_call_owner(
        function,
        &mut context,
        prefix[1].clone(),
        (!matches!(prefix[2].view(), crate::ValueView::Undefined)).then(|| prefix[2].clone()),
    );
    Box::new(context)
}

pub(crate) enum ActivationBorrow<'a> {
    Full(&'a mut ActivationContext),
    Frame(usize),
}
impl<'a> From<&'a mut ActivationContext> for ActivationBorrow<'a> {
    fn from(value: &'a mut ActivationContext) -> Self {
        Self::Full(value)
    }
}
impl ActivationBorrow<'_> {
    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn reborrow(&mut self) -> ActivationBorrow<'_> {
        match self {
            Self::Full(value) => ActivationBorrow::Full(value),
            Self::Frame(idx) => ActivationBorrow::Frame(*idx),
        }
    }
    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn creation_context_ref<'a>(
        &'a self,
        storage: &'a FrameStorage,
    ) -> &'a Rc<CreationContext> {
        match self {
            Self::Full(value) => value.creation_context_ref(),
            Self::Frame(idx) => match storage.owner_at(*idx) {
                Some(ctx) => ctx.creation_context_ref(),
                None => frame_prefix(storage, *idx).0.creation_context(),
            },
        }
    }
    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn strict(&self, storage: &FrameStorage) -> bool {
        match self {
            Self::Full(value) => value.strict,
            Self::Frame(idx) => match storage.owner_at(*idx) {
                Some(ctx) => ctx.strict,
                None => frame_prefix(storage, *idx).0.is_strict,
            },
        }
    }
    pub(crate) fn receiver_seed(&self, storage: &FrameStorage) -> Option<Value> {
        match self {
            Self::Full(value) => value.receiver_seed(),
            Self::Frame(idx) => match storage.owner_at(*idx) {
                Some(ctx) => ctx.receiver_seed(),
                None => {
                    let (function, prefix) = frame_prefix(storage, *idx);
                    match function.lexical_call() {
                        Some(owner) => owner.this.read().ok(),
                        None => Some(prefix[1].clone()),
                    }
                }
            },
        }
    }
    pub(crate) fn initialized_receiver<'a>(
        &'a self,
        storage: &'a FrameStorage,
    ) -> Option<&'a Value> {
        match self {
            Self::Full(value) => value.initialized_receiver(),
            Self::Frame(idx) => {
                if let Some(ctx) = storage.owner_at(*idx) {
                    return ctx.initialized_receiver();
                }
                let frame = &storage.frames[*idx];
                if (frame.flags & LEXICAL_THIS) == 0 {
                    let base = frame.base as usize;
                    Some(&storage.registers[base - PREFIX + 1])
                } else {
                    self.ensure(storage).initialized_receiver()
                }
            }
        }
    }
    pub(crate) fn this_value(&self, storage: &FrameStorage) -> Result<Value, crate::RuntimeError> {
        match self {
            Self::Full(value) => value.this_value(),
            Self::Frame(idx) => match storage.owner_at(*idx) {
                Some(context) => context.this_value(),
                None => {
                    let (function, prefix) = frame_prefix(storage, *idx);
                    match function.lexical_call() {
                        Some(owner) => owner.this.read(),
                        None => Ok(prefix[1].clone()),
                    }
                }
            },
        }
    }
    pub(crate) fn scope_cursor<'a>(
        &'a self,
        storage: &'a FrameStorage,
    ) -> Option<&'a crate::binding::ScopeCursor> {
        match self {
            Self::Full(ctx) => ctx.scope_cursor(),
            Self::Frame(idx) => storage.owner_at(*idx).and_then(|ctx| ctx.scope_cursor()),
        }
    }
    pub(crate) fn has_module_imports(&self, storage: &FrameStorage) -> bool {
        !self.creation_context_ref(storage).imports().is_empty()
    }
    pub(crate) fn has_module_live_bindings(&self, storage: &FrameStorage) -> bool {
        match self {
            Self::Full(ctx) => ctx.has_module_live_bindings(),
            Self::Frame(idx) => storage
                .owner_at(*idx)
                .is_some_and(|ctx| ctx.has_module_live_bindings()),
        }
    }
    pub(crate) fn has_saved_references(&self, storage: &FrameStorage) -> bool {
        match self {
            Self::Full(ctx) => ctx.has_saved_references(),
            Self::Frame(idx) => storage
                .owner_at(*idx)
                .is_some_and(|ctx| ctx.has_saved_references()),
        }
    }
    pub(crate) fn has_module_import(&self, storage: &FrameStorage, name: &str) -> bool {
        self.creation_context_ref(storage)
            .imports()
            .contains_key(name)
    }
    pub(crate) fn module_import_cell(
        &self,
        storage: &FrameStorage,
        name: &str,
    ) -> Option<crate::function::BindingCell> {
        let (bindings, exported) = self.creation_context_ref(storage).imports().get(name)?;
        bindings.cell(exported)
    }
    pub(crate) fn module_live_binding_cell(
        &self,
        storage: &FrameStorage,
        name: &str,
    ) -> Option<crate::function::BindingCell> {
        match self {
            Self::Full(ctx) => ctx.module_live_binding_cell(name),
            Self::Frame(idx) => storage
                .owner_at(*idx)
                .and_then(|ctx| ctx.module_live_binding_cell(name)),
        }
    }
    /// Materializes an immutable `ActivationContext` on demand. Because
    /// `ActivationContext.scopes` has no interior mutability, immutable borrows
    /// cannot install dynamic scopes or a `with` stack, so `FAST_CAPTURED_CELLS`
    /// remains valid until a mutable borrow (`ensure_mut` or `Vm::env_mut`)
    /// clears it.
    #[inline]
    pub(crate) fn ensure<'a>(&'a self, storage: &'a FrameStorage) -> &'a ActivationContext {
        match self {
            Self::Full(value) => value,
            Self::Frame(idx) => {
                storage.ensure_owner(*idx, || materialize_frame_activation(storage, *idx))
            }
        }
    }
    #[inline]
    pub(crate) fn ensure_mut<'a>(
        &'a mut self,
        storage: &'a mut FrameStorage,
    ) -> &'a mut ActivationContext {
        match self {
            Self::Full(value) => value,
            Self::Frame(idx) => {
                // A mutable borrow may install dynamic scopes even when an
                // earlier `ensure` already materialized the owner.
                storage.frames[*idx].clear_fast_captured_cells();
                if storage.owner_at(*idx).is_none() {
                    let context = materialize_frame_activation(storage, *idx);
                    storage.set_owner(*idx, context);
                }
                storage.owner_mut(*idx).expect("materialized service owner")
            }
        }
    }
}
