//! Service views borrow a full activation or index directly into
//! `RuntimeServices::active_storage`. Only demand for semantic Context state
//! allocates an owner; metadata queries and VM<->Rust boundary crossings move
//! zero frame or prefix bytes and hold zero slice references across re-entry.
use super::{ActivationContext, CreationContext};
use crate::bytecode::frame_bank::{FrameStorage, PREFIX};
use crate::{Function, Value};
use std::{
    cell::{Cell, OnceCell},
    rc::Rc,
};

#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
#[repr(transparent)]
pub(crate) struct CallSlotRef(pub(crate) u32);
impl CallSlotRef {
    pub(crate) const ABSENT: Self = Self(0);
    pub(crate) const PREFIX: Self = Self(1);
    pub(crate) const LEXICAL: Self = Self(2);
    pub(crate) const CALLEE: Self = Self(3);
    pub(crate) const CONTEXT: Self = Self(4);
}
#[derive(Default)]
#[repr(C)]
pub(crate) struct CallRoutes {
    pub(crate) receiver: Cell<CallSlotRef>,
    pub(crate) target: Cell<CallSlotRef>,
    pub(crate) home: Cell<CallSlotRef>,
}
pub(crate) type ContextOwner = OnceCell<Box<ActivationContext>>;

#[inline(always)]
fn frame_prefix(storage: &FrameStorage, idx: usize) -> (&Function, &[Value]) {
    let base = storage.frames[idx].service.base as usize;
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
    let state = &storage.frames[idx].service;
    state.routes.receiver.set(CallSlotRef::CONTEXT);
    state.routes.target.set(CallSlotRef::CONTEXT);
    state.routes.home.set(CallSlotRef::CONTEXT);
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
            Self::Frame(idx) => match storage.frames[*idx].service.owner.get() {
                Some(ctx) => ctx.creation_context_ref(),
                None => frame_prefix(storage, *idx).0.creation_context(),
            },
        }
    }
    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(crate) fn strict(&self, storage: &FrameStorage) -> bool {
        match self {
            Self::Full(value) => value.strict,
            Self::Frame(idx) => match storage.frames[*idx].service.owner.get() {
                Some(ctx) => ctx.strict,
                None => frame_prefix(storage, *idx).0.is_strict,
            },
        }
    }
    pub(crate) fn receiver_seed(&self, storage: &FrameStorage) -> Option<Value> {
        match self {
            Self::Full(value) => value.receiver_seed(),
            Self::Frame(idx) => match storage.frames[*idx].service.owner.get() {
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
                let state = &storage.frames[*idx].service;
                if state.routes.receiver.get() == CallSlotRef::PREFIX {
                    let base = state.base as usize;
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
            Self::Frame(idx) => match storage.frames[*idx].service.owner.get() {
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
            Self::Frame(idx) => storage.frames[*idx]
                .service
                .owner
                .get()
                .and_then(|ctx| ctx.scope_cursor()),
        }
    }
    pub(crate) fn has_module_imports(&self, storage: &FrameStorage) -> bool {
        !self.creation_context_ref(storage).imports().is_empty()
    }
    pub(crate) fn has_module_live_bindings(&self, storage: &FrameStorage) -> bool {
        match self {
            Self::Full(ctx) => ctx.has_module_live_bindings(),
            Self::Frame(idx) => storage.frames[*idx]
                .service
                .owner
                .get()
                .is_some_and(|ctx| ctx.has_module_live_bindings()),
        }
    }
    pub(crate) fn has_saved_references(&self, storage: &FrameStorage) -> bool {
        match self {
            Self::Full(ctx) => ctx.has_saved_references(),
            Self::Frame(idx) => storage.frames[*idx]
                .service
                .owner
                .get()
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
            Self::Frame(idx) => storage.frames[*idx]
                .service
                .owner
                .get()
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
            Self::Frame(idx) => storage.frames[*idx]
                .service
                .owner
                .get_or_init(|| materialize_frame_activation(storage, *idx)),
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
                if storage.frames[*idx].service.owner.get().is_none() {
                    let context = materialize_frame_activation(storage, *idx);
                    let _ = storage.frames[*idx].service.owner.set(context);
                }
                storage.frames[*idx]
                    .service
                    .owner
                    .get_mut()
                    .expect("materialized service owner")
            }
        }
    }
}
