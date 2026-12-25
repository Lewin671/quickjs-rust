//! Zero-move [`Context`] borrowing across the VM<->Rust boundary.
//!
//! `FrameStorage` lives permanently on `RuntimeServices::active_storage`.
//! `Vm::context()` yields a lightweight `Context` holding either
//! `ActivationBorrow::Full` (for root full-env frames) or
//! `ActivationBorrow::Frame(top_idx)` (an integer index into `active_storage`,
//! holding zero slice references across re-entry). Crossing into Rust moves
//! zero `FrameStorage`, `FrameContext`, or prefix bytes, flushes/reloads zero
//! `ActiveFrameCache` state, and requires no drop guard: any re-entrant child
//! `Vm` pushes frames above `top_idx` and unwinds back to `top_idx + 1` on exit.

use crate::bytecode::vm::Vm;
use crate::context::{ActivationBorrow, Context};

impl Vm<'_, '_> {
    /// Borrows a re-entry-safe [`Context`] backed directly by
    /// `self.runtime.active_storage`.
    #[cfg_attr(debug_assertions, inline(never))]
    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(in crate::bytecode) fn context(&mut self) -> Context<'_> {
        let top_idx = self.runtime.active_storage.frames.len() - 1;
        if top_idx == self.boundary_depth && self.root_env.is_some() {
            Context {
                runtime: self.runtime,
                activation: ActivationBorrow::Full(
                    self.root_env.as_deref_mut().expect("root activation"),
                ),
                native: None,
            }
        } else {
            Context {
                runtime: self.runtime,
                activation: ActivationBorrow::Frame(top_idx),
                native: None,
            }
        }
    }

    /// Runs `f` with a re-entry-safe [`Context`] backed directly by
    /// `self.runtime.active_storage`.
    #[cfg_attr(debug_assertions, inline(never))]
    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(in crate::bytecode) fn with_context<R>(
        &mut self,
        f: impl FnOnce(&mut Context<'_>) -> R,
    ) -> R {
        let mut ctx = self.context();
        f(&mut ctx)
    }
}
