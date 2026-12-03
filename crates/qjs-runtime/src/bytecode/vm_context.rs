//! Stack borrows and RAII shared-stack parking for effectful VM segments.
//!
//! Non-reentrant read-only queries use [`Vm::unparked_context`]. Every path
//! that can re-enter JavaScript (native calls, getters/setters, `ToPrimitive`,
//! Proxy traps, iterators, `using`, `with`, class initializers, direct `eval`,
//! host callbacks) parks `Vm::storage` into `RuntimeServices::active_storage`
//! through [`ParkedVmContext`] so Rust->JS re-entry pushes frames onto the
//! single active `FrameStorage` without borrowing parked registers or holding
//! any `RefCell` borrow across JS.

use super::frame_bank::{FrameContext, PREFIX, ROOT_FULL_ENV};
use super::vm::Vm;
use crate::Value;
use crate::context::{ActivationBorrow, CallSeed, Context};

/// RAII guard that parks `Vm::storage` in `RuntimeServices::active_storage`
/// while holding the top frame's `FrameContext` and 4 prefix slots on the Rust
/// stack (zero clones, zero heap allocations). On drop (normal return, error,
/// or unwind), restores `storage`, `FrameContext` (retaining any lazily
/// materialized `ContextOwner`), prefix slots, and `Vm::active`.
pub(super) struct ParkedVmContext<'vm, 'a, 's> {
    vm: &'vm mut Vm<'a, 's>,
    top_idx: usize,
    is_root_full_env: bool,
    service: FrameContext,
    prefix: [Value; PREFIX],
}

impl<'vm, 'a, 's> ParkedVmContext<'vm, 'a, 's> {
    #[inline]
    pub(super) fn context(&mut self) -> Context<'_> {
        if self.is_root_full_env {
            return Context {
                runtime: self.vm.runtime,
                activation: ActivationBorrow::Full(
                    self.vm.root_env.as_deref_mut().expect("root activation"),
                ),
                native: None,
            };
        }
        if self.service.owner.get().is_some() {
            return Context {
                runtime: self.vm.runtime,
                activation: ActivationBorrow::Full(
                    self.service.owner.get_mut().expect("owner present"),
                ),
                native: None,
            };
        }
        let Value::Function(function) = &self.prefix[0] else {
            unreachable!("indexed frame must carry callee function");
        };
        Context {
            runtime: self.vm.runtime,
            activation: ActivationBorrow::Indexed {
                state: &mut self.service,
                seed: CallSeed {
                    function,
                    prefix: &self.prefix,
                },
            },
            native: None,
        }
    }
}

impl Drop for ParkedVmContext<'_, '_, '_> {
    fn drop(&mut self) {
        let mut storage = self
            .vm
            .runtime
            .active_storage
            .take()
            .expect("parked active_storage must be restored");
        debug_assert_eq!(storage.frames.len(), self.top_idx + 1);
        if !self.is_root_full_env {
            let base = self.service.base as usize;
            storage.frames[self.top_idx].service =
                std::mem::replace(&mut self.service, FrameContext::empty(0));
            let target = &mut storage.registers[base - PREFIX..base];
            for (dst, src) in target.iter_mut().zip(self.prefix.iter_mut()) {
                *dst = std::mem::replace(src, Value::Undefined);
            }
        }
        self.vm.storage = storage;
        self.vm.load_active_from_top();
    }
}

impl<'a, 's> Vm<'a, 's> {
    /// Parks `self.storage` into `self.runtime.active_storage` so any Rust->JS
    /// re-entry invoked through the returned guard's [`Context`] executes on
    /// the shared stack above the current frame.
    #[inline]
    pub(super) fn park_context(&mut self) -> ParkedVmContext<'_, 'a, 's> {
        self.flush_active_to_top();
        let top_idx = self.storage.frames.len() - 1;
        let is_root_full_env = top_idx == self.boundary_depth
            && (self.storage.frames[top_idx].flags & ROOT_FULL_ENV) != 0;
        let mut prefix = [const { Value::Undefined }; PREFIX];
        let service = if is_root_full_env {
            FrameContext::empty(0)
        } else {
            let base = self.storage.frames[top_idx].service.base as usize;
            let svc = std::mem::replace(
                &mut self.storage.frames[top_idx].service,
                FrameContext::empty(base as u32),
            );
            let slots = &mut self.storage.registers[base - PREFIX..base];
            for (dst, src) in prefix.iter_mut().zip(slots.iter_mut()) {
                *dst = std::mem::replace(src, Value::Undefined);
            }
            svc
        };
        debug_assert!(
            self.runtime.active_storage.is_none(),
            "active_storage must be empty while Vm owns storage"
        );
        self.runtime.active_storage = Some(std::mem::take(&mut self.storage));
        ParkedVmContext {
            vm: self,
            top_idx,
            is_root_full_env,
            service,
            prefix,
        }
    }

    /// Runs `f` with a [`Context`] whose `RuntimeServices::active_storage`
    /// holds this VM's parked `FrameStorage`.
    #[inline]
    pub(super) fn with_parked_context<R>(&mut self, f: impl FnOnce(&mut Context<'_>) -> R) -> R {
        let mut parked = self.park_context();
        f(&mut parked.context())
    }

    /// Lightweight unparked [`Context`] borrow for strictly non-reentrant
    /// read-only queries (intrinsic prototype lookups, `capture_error_origin`,
    /// `try_fast_global_native_call`, and top-level `drain_promise_jobs`).
    #[inline]
    pub(super) fn unparked_context(&mut self) -> Context<'_> {
        let top = self.storage.frames.len() - 1;
        let header = &mut self.storage.frames[top];
        if top == self.boundary_depth && (header.flags & ROOT_FULL_ENV) != 0 {
            return Context {
                runtime: self.runtime,
                activation: ActivationBorrow::Full(
                    self.root_env.as_deref_mut().expect("root activation"),
                ),
                native: None,
            };
        }
        if header.service.owner.get().is_some() {
            return Context {
                runtime: self.runtime,
                activation: ActivationBorrow::Full(
                    header.service.owner.get_mut().expect("owner present"),
                ),
                native: None,
            };
        }
        let base = header.service.base as usize;
        let prefix = &self.storage.registers[base - PREFIX..base];
        let Value::Function(function) = &prefix[0] else {
            unreachable!("indexed frame must carry callee function");
        };
        Context {
            runtime: self.runtime,
            activation: ActivationBorrow::Indexed {
                state: &mut header.service,
                seed: CallSeed {
                    function,
                    prefix: prefix.try_into().expect("four call-prefix slots"),
                },
            },
            native: None,
        }
    }
}
