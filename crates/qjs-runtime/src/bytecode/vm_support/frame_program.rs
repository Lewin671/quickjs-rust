//! What code a frame runs, and who owns it.
//!
//! A frame owns a handle on its bytecode ([`FrameBytecode`]): borrowed for a
//! root script or eval body, a shared `Rc` for an ordinary call, so a callee's
//! frame does not depend on anything with its caller's lifetime.
//!
//! Slices into that bytecode cannot live in the frame -- they would point into
//! a value the frame also owns -- so the selected instruction stream lives in
//! [`FrameProgramView`], derived once per interpreter activation from a
//! *stack-local* clone of the handle. The view borrows that local rather than
//! the VM, which is what lets an instruction handler mutate the VM while the
//! current instruction stays borrowed. The two loop-accelerator slices
//! (`LoopPlanView`: typed loop programs and numeric-mutation plans) are
//! derived from the same owner at the backward edge that needs them.
//!
//! The invariant that keeps this sound:
//!
//! > While a `FrameProgramView` is alive, the frame it was derived from must
//! > not be replaced. A handler may *request* that the driver enter, leave, or
//! > suspend a frame; the driver drops the view before acting on it.
//!
//! Re-selecting a frame's instruction stream (`refresh_virtual_object_execution`)
//! therefore only updates selection inputs. The next activation derives the
//! stream those inputs imply. A caller that needs the stream re-selected from
//! *inside* the dispatch loop must return a restart boundary rather than
//! replace code underneath a live view.

use std::ops::Deref;
use std::rc::Rc;

use crate::bytecode::ir::Bytecode;
use crate::bytecode::reg_code::{RegCode, RegInst};

/// A frame's handle on the bytecode it runs.
///
/// Root scripts and eval bodies are entered through a public API that already
/// owns their bytecode for the duration, so they stay borrowed and pay
/// nothing. An ordinary call owns a shared handle, which is what makes the
/// frame independent of its caller's lifetime.
pub(in crate::bytecode) enum FrameBytecode<'root> {
    Borrowed(&'root Bytecode),
    Shared(Rc<Bytecode>),
}

impl Clone for FrameBytecode<'_> {
    fn clone(&self) -> Self {
        match self {
            Self::Borrowed(bytecode) => Self::Borrowed(bytecode),
            Self::Shared(bytecode) => Self::Shared(Rc::clone(bytecode)),
        }
    }
}

impl Deref for FrameBytecode<'_> {
    type Target = Bytecode;

    fn deref(&self) -> &Self::Target {
        match self {
            Self::Borrowed(bytecode) => bytecode,
            Self::Shared(bytecode) => bytecode,
        }
    }
}

impl<'root> From<&'root Bytecode> for FrameBytecode<'root> {
    fn from(bytecode: &'root Bytecode) -> Self {
        Self::Borrowed(bytecode)
    }
}

impl From<Rc<Bytecode>> for FrameBytecode<'_> {
    fn from(bytecode: Rc<Bytecode>) -> Self {
        Self::Shared(bytecode)
    }
}

/// The instruction stream one interpreter activation runs.
pub(in crate::bytecode) struct FrameProgramView<'a> {
    pub(in crate::bytecode) bytecode: &'a Bytecode,
    pub(in crate::bytecode) reg_code: &'a RegCode,
    pub(in crate::bytecode) insts: &'a [RegInst],
}

impl<'a> FrameProgramView<'a> {
    pub(in crate::bytecode) fn new(bytecode: &'a Bytecode) -> Self {
        Self {
            bytecode,
            reg_code: &bytecode.reg_code,
            insts: &bytecode.reg_code.insts,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bytecode::ir::Bytecode;
    use std::rc::Weak;

    fn empty_bytecode() -> Bytecode {
        Bytecode::new(Vec::new(), Vec::new(), Vec::new())
    }

    #[test]
    fn a_shared_frame_handle_keeps_its_bytecode_alive_on_its_own() {
        let observer: Weak<Bytecode>;
        let frame_handle = {
            let owner = Rc::new(empty_bytecode());
            observer = Rc::downgrade(&owner);
            FrameBytecode::Shared(owner)
        };
        assert!(
            observer.upgrade().is_some(),
            "the frame handle must be the surviving owner"
        );
        assert_eq!(frame_handle.reg_code.insts.len(), 0);
        drop(frame_handle);
        assert!(
            observer.upgrade().is_none(),
            "dropping the frame handle must release the bytecode"
        );
    }

    #[test]
    fn a_borrowed_and_a_shared_handle_derive_the_same_program() {
        let owner = Rc::new(empty_bytecode());
        let borrowed = FrameBytecode::Borrowed(&owner);
        let shared = FrameBytecode::Shared(Rc::clone(&owner));

        let from_borrowed = FrameProgramView::new(&borrowed);
        let from_shared = FrameProgramView::new(&shared);

        assert!(std::ptr::eq(from_borrowed.bytecode, from_shared.bytecode));
        assert!(std::ptr::eq(from_borrowed.insts, from_shared.insts));
    }

    #[test]
    fn cloning_a_handle_shares_rather_than_copies_the_body() {
        let owner = Rc::new(empty_bytecode());
        let handle = FrameBytecode::Shared(Rc::clone(&owner));
        let clone = handle.clone();
        assert_eq!(Rc::strong_count(&owner), 3);
        assert!(std::ptr::eq(&*handle, &*clone));
    }
    #[test]
    fn repeated_borrowed_eval_entries_keep_the_original_compilation_owner() {
        let owner = Rc::new(empty_bytecode());
        for _ in 0..3 {
            let (mut runtime, activation) = crate::context::HostRoot::script().into_parts();
            let vm = crate::bytecode::vm::Vm::new_with_globals(&owner, &mut runtime, activation);
            assert!(std::ptr::eq(vm.current_bytecode(), owner.as_ref()));
        }
    }
}
