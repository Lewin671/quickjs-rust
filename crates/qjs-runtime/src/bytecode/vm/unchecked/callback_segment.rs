//! Runs every callback of a native loop inside one fast segment.
//!
//! [`CallbackSegment`] is the runner of a segment whose entry frame is the
//! callback's. It alternates between the loop body, which consumes the last
//! result and writes the next arguments into the frame's parameter registers,
//! and the dispatch loop, which runs the callback. Between two callbacks only
//! what the last one could have changed is reset, so the cost of entering and
//! committing a segment is paid once per loop instead of once per element.
//!
//! The segment holds raw pointers into `FrameStorage`. The loop body cannot
//! reach it: `CallbackLoop::step` gets no `Context`, so it can neither run JS
//! nor push a frame. Whatever the dispatch loop cannot finish leaves the
//! segment like any other miss, with the callback's frame intact.

use super::exec_frame::{ActiveRef, ExecCtx, ExecFrameRef, FastSegmentRunner};
use super::{Pc, RegWindow, SegmentTag};
use crate::Value;
use crate::bytecode::frame_bank::{ExecFrame, clear_slot, store_into_undefined_slot};
use crate::bytecode::reg_code::{FLAG_SRC_LOCAL, RegInst, RegOp};
use crate::bytecode::vm::ActiveFrameCache;
use crate::bytecode::vm::callback_session::{CallbackArguments, CallbackLoop, LoopStep};
use crate::bytecode::vm::dispatch::DispatchSegment;

/// What one callback may leave behind in its frame, and the registers its
/// parameters occupy. Every range lies below the frame's `num_registers`.
pub(in crate::bytecode::vm) struct CallbackFrame<'a> {
    pub(in crate::bytecode::vm) first_parameter: usize,
    /// Parameters the callee declares among the arguments the loop passes.
    pub(in crate::bytecode::vm) parameters: usize,
    pub(in crate::bytecode::vm) written: &'a [std::ops::Range<u16>],
    pub(in crate::bytecode::vm) num_registers: usize,
    pub(in crate::bytecode::vm) active: &'a ActiveFrameCache,
}

pub(in crate::bytecode::vm) struct CallbackSegment<'l> {
    pub(in crate::bytecode::vm) body: &'l mut dyn CallbackLoop,
    pub(in crate::bytecode::vm) frame: CallbackFrame<'l>,
    /// The arguments of the first callback, moved into its frame.
    pub(in crate::bytecode::vm) arguments: &'l mut [Value],
    /// Set when the loop body left; the callback's frame is then unused.
    pub(in crate::bytecode::vm) left: &'l mut bool,
}

impl<'r, 'c> FastSegmentRunner<'r, 'c> for CallbackSegment<'_> {
    type Output = (usize, SegmentTag, RegInst, usize);

    #[cfg_attr(debug_assertions, inline(never))]
    #[cfg_attr(not(debug_assertions), inline(always))]
    fn run<'s>(
        self,
        ctx: &ExecCtx<'c>,
        frame: ExecFrameRef<'s, 'c>,
        mut regs: RegWindow<'s, 'r>,
        active: ActiveRef<'s, 'c>,
        pc: Pc<'s>,
    ) -> Self::Output {
        let Self {
            body,
            frame: callee,
            arguments,
            left,
        } = self;
        let entry_index = ctx.frame_index(frame);
        let regs_base = regs.base.as_ptr();
        let frame_ptr: *mut ExecFrame = frame.ptr.as_ptr();
        // SAFETY: `frame` is the live entry frame of this segment.
        let (entry_flags, entry_tail) = unsafe { ((*frame_ptr).flags, (*frame_ptr).tail) };
        debug_assert!(callee.first_parameter + callee.parameters <= callee.num_registers);
        debug_assert!(callee.num_registers <= usize::from(frame.get().width));
        // SAFETY: The parameter range lies in the entry frame's window, which
        // `enter_fast_segment` checked against `storage.registers`. The slice
        // is dead before the next dispatch, the only other user of these
        // registers.
        let parameters = || unsafe {
            std::slice::from_raw_parts_mut(regs_base.add(callee.first_parameter), callee.parameters)
        };
        let entry_pc = || frame.code_ref().pc_index(pc);
        for (slot, argument) in parameters().iter_mut().zip(&mut *arguments) {
            store_into_undefined_slot(slot, std::mem::replace(argument, Value::undefined()));
        }
        for unseen in arguments.iter_mut().skip(callee.parameters) {
            *unseen = Value::undefined();
        }
        loop {
            crate::diagnostics::count!(ordinary_call_attempts);
            crate::diagnostics::count!(direct_leaf_frames);
            if ctx.interrupt_state().get() != 0 {
                return (
                    entry_pc(),
                    SegmentTag::Interrupt,
                    RegInst::new(RegOp::Unreachable),
                    entry_index,
                );
            }
            let exit = DispatchSegment::<false>.run(ctx, frame, regs.reborrow(), active, pc);
            let (_, tag, inst, end_index) = exit;
            let returned = usize::from(inst.a);
            if end_index != entry_index
                || tag != SegmentTag::Miss
                || inst.op != RegOp::Return
                || ctx.interrupt_state().get() != 0
                || ((inst.flags & FLAG_SRC_LOCAL) != 0
                    && !active.get().fast_read_slot_hot(returned))
            {
                return exit;
            }
            // SAFETY: `inst` is a verified `Return` of the entry frame, so
            // `returned < num_registers`; the written ranges were computed for
            // the same bytecode. `active` points to the session's own cache,
            // which nothing borrows between two dispatches, and `frame_ptr` to
            // the live entry frame. In-segment calls moved its `resume_pc` and
            // may have repacked its `tail`; its flags do not change.
            let result = unsafe {
                let base = regs_base;
                debug_assert!(returned < callee.num_registers);
                let result = std::ptr::replace(base.add(returned), Value::undefined());
                for range in callee.written {
                    debug_assert!(usize::from(range.end) <= callee.num_registers);
                    let mut slot = base.add(usize::from(range.start));
                    let end = base.add(usize::from(range.end));
                    while slot < end {
                        clear_slot(&mut *slot);
                        slot = slot.add(1);
                    }
                }
                #[cfg(debug_assertions)]
                for index in 0..callee.num_registers {
                    debug_assert!(
                        (*base.add(index)).is_undefined(),
                        "callback left a value in register {index}"
                    );
                }
                active.ptr.as_ptr().write(*callee.active);
                debug_assert_eq!((*frame_ptr).flags, entry_flags);
                (*frame_ptr).flags = entry_flags;
                (*frame_ptr).tail = entry_tail;
                result
            };
            if body.step(Some(result), &mut CallbackArguments::new(parameters())) == LoopStep::Leave
            {
                *left = true;
                return (
                    entry_pc(),
                    SegmentTag::Miss,
                    RegInst::new(RegOp::Unreachable),
                    entry_index,
                );
            }
        }
    }
}
