//! Calls and completions decided for an opcode that missed in the dispatch loop.
//!
//! Before a miss ends the segment, [`ExecCtx::resume_after_miss`] gets one look
//! at the opcode. It handles the ways of reaching a JS function that the loop's
//! own trampolines do not know: bound functions, `call`, `apply` and
//! `Reflect.apply` (`calls.rs`), accessors, `super` lookups and private members
//! (`members.rs`). It answers with the frame to run next, or `None`, and then
//! the segment ends as if nobody had asked. The loop's arms know nothing of
//! this, and an opcode with no form here costs one comparison.
//!
//! Invariants:
//! - A form is decided completely before any register, binding or cell changes,
//!   so `None` always leaves the opcode intact for the general path.
//! - Everything runs under Invariant B7: no `FrameStorage` buffer grows, no user
//!   code runs, and what cannot be decided without them is declined.
//! - The loop trusts a function without calls to run no other code: it enters
//!   one above registers that hold promoted bindings, and borrows it from a
//!   variable that can change. An accessor entered here can run other code, so
//!   [`Miss::admit`] looks at the frames below, and [`Miss::open`] first gives a
//!   borrowed caller its own reference.
//! - [`Miss`] is the only access to the frame. A callee gets its frame in three
//!   steps that each consume the one before: [`Miss::admit`] checks that it
//!   fits, [`Miss::open`] claims the space, and [`Entering::enter`] makes it the
//!   top frame once its arguments are in place.

use super::exec_frame::{
    ExecCtx, ExecFrameRef, PROMOTED_CALL_GUARD, exec_frame_callee_fn_raw, fast_read_slot_128,
    is_fast_object_receiver, load_local_value_for_call,
};
use super::{AfterPc, VerifiedInsts};
use crate::bytecode::frame_bank::{
    BORROWED_ANCESTOR_FLAG, BORROWED_CALLER_UPVALUE_FLAG, BORROWED_PAYLOAD_MASK, CLEAN_SIMPLE,
    EXEC_ENTRY_FRAME, EXEC_HAS_COLD_ENV, EXEC_IN_SEGMENT, EXEC_STATIC_ACTIVE, EntryColdEnv,
    ExecFrame, HAS_AUX, HAS_INLINE_CELLS, HAS_OWNER, INLINE_CELL_BASE_MASK, NO_AUX, PREFIX,
    RECEIVER, pack_exec_tail, store_into_undefined_slot,
};
use crate::bytecode::ir::{Bytecode, TPL_GLOBAL_ISOLATED};
use crate::bytecode::reg_code::{RegInst, RegOp};
use crate::bytecode::vm::ActiveFrameCache;
use crate::bytecode::vm::inline_data::FrameMeta;
use crate::bytecode::vm_bindings::clone_local_value;
use crate::bytecode::vm_call_fast::{
    PLAN_GLOBAL_ISOLATED, PLAN_HAS_INLINE_CELLS, PLAN_IN_DISPATCH, PLAN_LAZY_ARGUMENTS,
    PLAN_NO_THIS, PLAN_UNKNOWN, resolve_frame_call_plan,
};
use crate::bytecode::vm_call_indirect::ArgumentWindow;
use crate::context::Realm;
use crate::{Function, Value};

mod calls;
mod members;

/// An opcode that missed, on the segment's top frame.
struct Miss<'a, 's, 'c> {
    ctx: &'a ExecCtx<'c>,
    frame: ExecFrameRef<'s, 'c>,
    after: AfterPc<'s>,
    inst: &'c RegInst,
}

/// What the frame of an admitted callee needs.
struct Admitted {
    /// `undefined` for a callee that does not use its `this`.
    receiver: Value,
    plan: u16,
    argc: usize,
    /// Registers of the frame, the raw argument tail included.
    width: usize,
}

/// A callee's frame under construction. Its callee and receiver are in place;
/// its arguments are not.
struct Entering<'a, 's, 'c> {
    ctx: &'a ExecCtx<'c>,
    caller: ExecFrameRef<'s, 'c>,
    registers: *mut Value,
    bytecode: *const Bytecode,
    plan: u16,
    width: usize,
    receiver_flag: u32,
}

impl<'c> ExecCtx<'c> {
    /// The frame to run next when the opcode that ends at `after` and missed on
    /// `frame` can be finished, or its callee entered, without the host.
    #[cold]
    #[inline(never)]
    pub(in crate::bytecode::vm) fn resume_after_miss<'s>(
        &self,
        frame: ExecFrameRef<'s, 'c>,
        after: AfterPc<'s>,
    ) -> Option<ExecFrameRef<'s, 'c>> {
        let miss = Miss::new(self, frame, after);
        match miss.inst.op {
            RegOp::CallResolved if miss.is_forwarding_method() => {
                calls::call_resolved(self, frame, after)
            }
            RegOp::Call => calls::call_register(self, frame, after),
            RegOp::CallLocal => calls::call_local(self, frame, after),
            RegOp::CallGlobal => calls::call_global(self, frame, after),
            RegOp::CallResolvedSpread => calls::apply_own_arguments(self, frame, after),
            RegOp::GetPropNamed => members::get_named(self, frame, after),
            RegOp::GetThisPropNamed => members::get_this_named(self, frame, after),
            RegOp::GetMethodNamed => members::get_method_named(self, frame, after),
            RegOp::GetThisMethodNamed => members::get_this_method_named(self, frame, after),
            RegOp::SetPropNamed => members::set_named(self, frame, after),
            RegOp::SuperGet | RegOp::SuperMethod => members::super_get(self, frame, after),
            RegOp::GetPrivate => members::get_private(self, frame, after),
            RegOp::SetPrivate => members::set_private(self, frame, after),
            _ => None,
        }
    }
}

/// Access to the frame, and the two ways to go on.
impl<'a, 's, 'c> Miss<'a, 's, 'c> {
    #[inline(always)]
    fn new(ctx: &'a ExecCtx<'c>, frame: ExecFrameRef<'s, 'c>, after: AfterPc<'s>) -> Self {
        Self {
            ctx,
            frame,
            after,
            // SAFETY: `after` is one past an instruction of the code that
            // `frame` runs, which lives for `'c` and never changes.
            inst: unsafe { &*after.0.sub(1) },
        }
    }

    #[inline(always)]
    fn header(&self) -> &ExecFrame {
        self.frame.get()
    }

    #[inline(always)]
    fn registers(&self) -> &[Value] {
        let frame = self.header();
        // SAFETY: `regs_ptr..regs_ptr + width` is the register window of the
        // live top frame (Invariant 2). While `self` is borrowed nothing else
        // writes it: the dispatch loop has returned and `registers_mut` needs
        // `&mut self`.
        unsafe { std::slice::from_raw_parts(frame.regs_ptr, usize::from(frame.width)) }
    }

    #[inline(always)]
    fn registers_mut(&mut self) -> &mut [Value] {
        let frame = self.header();
        // SAFETY: as in `registers`; `&mut self` makes this the only window.
        unsafe { std::slice::from_raw_parts_mut(frame.regs_ptr, usize::from(frame.width)) }
    }

    #[inline(always)]
    fn active(&self) -> &'c ActiveFrameCache {
        self.frame.active_ref().get()
    }

    #[inline(always)]
    fn meta(&self) -> FrameMeta<'c> {
        self.frame.meta()
    }

    #[inline(always)]
    fn realm(&self) -> &'c Realm {
        self.frame.realm()
    }

    #[inline(always)]
    fn code(&self) -> &'c VerifiedInsts {
        &self.frame.bytecode().reg_code.insts
    }

    /// The initialized local `slot`, if its register holds it.
    #[inline(always)]
    fn register_local(&self, slot: u16) -> Option<&Value> {
        let slot = usize::from(slot);
        if !fast_read_slot_128(self.active(), slot) {
            return None;
        }
        self.registers().get(slot)
    }

    /// A copy of the initialized local `slot`.
    #[inline(always)]
    fn local(&self, slot: u16) -> Option<Value> {
        if let Some(value) = self.register_local(slot) {
            return Some(clone_local_value(value));
        }
        self.captured_local(usize::from(slot))
    }

    #[inline(never)]
    fn captured_local(&self, slot: usize) -> Option<Value> {
        if slot >= usize::from(self.header().width) {
            return None;
        }
        let mut value = Value::undefined();
        // SAFETY: the frame is live and `slot` lies in its window.
        unsafe {
            load_local_value_for_call(self.frame.ptr.as_ptr(), self.active(), slot, &mut value)
        }
        .then_some(value)
    }

    /// Whether the frame runs an ordinary function body whose callee and
    /// receiver are in its prefix.
    #[inline(always)]
    fn has_plain_activation(&self) -> bool {
        (self.header().flags & (CLEAN_SIMPLE | EXEC_HAS_COLD_ENV | HAS_OWNER | HAS_AUX))
            == CLEAN_SIMPLE
    }

    /// Whether a frame of this segment, from this one down, holds bindings in
    /// registers that code which is not global-isolated could read or write.
    ///
    /// The loop checks only the frame that calls, because an isolated function
    /// calls nothing. Here it can: through an accessor. So the frames below an
    /// isolated one count as well, down to the first that is not isolated, which
    /// was entered only because nothing below it is promoted.
    #[inline(always)]
    fn runs_over_promoted_registers(&self) -> bool {
        let mut frame = self.frame.ptr.as_ptr();
        // SAFETY: the walk starts at the live top frame, and the slot below a
        // frame that is not the lowest one is initialized. `bytecode` is live in
        // every frame that carries `EXEC_IN_SEGMENT`.
        unsafe {
            loop {
                let flags = (*frame).flags;
                if (flags & PROMOTED_CALL_GUARD) != 0 {
                    return true;
                }
                if (flags & EXEC_ENTRY_FRAME) != 0
                    || frame == self.ctx.frame_base
                    || !(*(*frame).bytecode)
                        .frame_template()
                        .is_some_and(|template| template.has_flag(TPL_GLOBAL_ISOLATED))
                {
                    return false;
                }
                frame = frame.sub(1);
                if ((*frame).flags & EXEC_IN_SEGMENT) == 0 {
                    return false;
                }
            }
        }
    }

    /// Checks everything that could keep `callee` from running in this segment
    /// with `argc` arguments and `receiver` as its `this`.
    #[inline(always)]
    fn admit(&self, callee: &Function, receiver: &Value, argc: usize) -> Option<Admitted> {
        let ctx = self.ctx;
        // SAFETY: the top frame lies below `frame_limit`'s allocation end, so
        // the slot after it is at most one past the end.
        let next = unsafe { self.frame.ptr.as_ptr().add(1) };
        if ctx.interrupt_state.get() != 0 || next >= ctx.frame_limit {
            return None;
        }
        let mut plan = callee.frame_call_plan.get();
        if plan == PLAN_UNKNOWN {
            plan = resolve_frame_call_plan(callee);
        }
        if (plan & PLAN_IN_DISPATCH) == 0
            || ((plan & PLAN_GLOBAL_ISOLATED) == 0 && self.runs_over_promoted_registers())
            || ((plan & PLAN_NO_THIS) == 0
                && !callee.is_strict
                && !is_fast_object_receiver(receiver))
        {
            return None;
        }
        debug_assert_eq!(callee.lexical_scope_proof.get(), 0);
        let template = callee.bytecode.as_deref()?.frame_template()?;
        let registers = usize::from(template.num_registers);
        let width = if (plan & PLAN_LAZY_ARGUMENTS) != 0 {
            registers + argc
        } else {
            registers
        };
        let frame = self.header();
        // SAFETY: `regs_ptr` and `regs_end` belong to `storage.registers`.
        let available = unsafe { ctx.regs_end.offset_from(frame.regs_ptr) } as usize;
        if width > usize::from(u16::MAX) || usize::from(frame.width) + PREFIX + width > available {
            return None;
        }
        if (plan & PLAN_HAS_INLINE_CELLS) != 0 {
            // SAFETY: `cells_next`, `cells_base` and `cells_end` belong to
            // `storage.cells`.
            let (used, free) = unsafe {
                let next = (*ctx.cells_next).get();
                (
                    next.offset_from(ctx.cells_base) as u64,
                    ctx.cells_end.offset_from(next) as usize,
                )
            };
            if free < template.cell_slots.len() || used > INLINE_CELL_BASE_MASK {
                return None;
            }
        }
        Some(Admitted {
            receiver: if (plan & PLAN_NO_THIS) != 0 {
                Value::undefined()
            } else {
                clone_local_value(receiver)
            },
            plan,
            argc,
            width,
        })
    }

    /// Claims the space above this frame for `callee`, which `admit` accepted
    /// as `call`. Its return goes to the opcode's successor.
    #[inline(always)]
    fn open(self, callee: Function, call: Admitted) -> Entering<'a, 's, 'c> {
        debug_assert_eq!(callee.frame_call_plan.get(), call.plan);
        let Admitted {
            receiver,
            plan,
            argc,
            width,
        } = call;
        let ctx = self.ctx;
        let caller = self.frame.ptr.as_ptr();
        // SAFETY: `admit` found room for this frame above `caller`: one
        // `ExecFrame`, `PREFIX + width` registers, which are undefined above the
        // top frame, and the inline cells. Nothing was pushed since, because
        // `self` is still the frame `admit` looked at. `PLAN_IN_DISPATCH` means
        // that the callee has a body and a template, which `prefix[0]` keeps
        // alive from here on.
        unsafe {
            ctx.flush_caller_active_before_push(caller);
            own_callee_borrowed_from_cell(caller);
            (*caller).resume_pc = self.after.0;
            let prefix = (*caller).regs_ptr.add(usize::from((*caller).width));
            let bytecode: *const Bytecode = callee.bytecode.as_deref().unwrap_unchecked();
            debug_assert_eq!(
                width,
                usize::from((*bytecode).reg_code.num_registers)
                    + if (plan & PLAN_LAZY_ARGUMENTS) != 0 {
                        argc
                    } else {
                        0
                    }
            );
            store_into_undefined_slot(&mut *prefix, Value::function(callee));
            let receiver_flag = if receiver.is_undefined() { 0 } else { RECEIVER };
            store_into_undefined_slot(&mut *prefix.add(1), receiver);
            Entering {
                ctx,
                caller: self.frame,
                registers: prefix.add(PREFIX),
                bytecode,
                plan,
                width,
                receiver_flag,
            }
        }
    }

    /// Goes on behind the opcode, whose effects are complete.
    #[inline(always)]
    fn finish(self) -> ExecFrameRef<'s, 'c> {
        // SAFETY: the frame is live, and `after` is inside its code because no
        // opcode finished here ends a block.
        unsafe { (*self.frame.ptr.as_ptr()).resume_pc = self.after.0 };
        self.frame
    }
}

/// Stores the callee of `frame` in its own prefix if a captured variable holds
/// it. The loop borrows it from there also when the variable can change, because
/// a callee that calls nothing cannot change it; the function about to be
/// entered can.
///
/// # Safety
/// `frame` must be the live top frame of the segment.
#[inline(always)]
unsafe fn own_callee_borrowed_from_cell(frame: *mut ExecFrame) {
    const FORM: u32 =
        CLEAN_SIMPLE | EXEC_STATIC_ACTIVE | EXEC_ENTRY_FRAME | EXEC_HAS_COLD_ENV | HAS_INLINE_CELLS;
    // SAFETY: the frame is live, and without `EXEC_HAS_COLD_ENV` and
    // `HAS_INLINE_CELLS` its tail holds the borrow tag.
    unsafe {
        if ((*frame).flags & FORM) != (CLEAN_SIMPLE | EXEC_STATIC_ACTIVE) {
            return;
        }
        let tag = (*frame).aux_or_written();
        // `NO_AUX` has the ancestor bit as well.
        if (tag & (BORROWED_ANCESTOR_FLAG | BORROWED_CALLER_UPVALUE_FLAG))
            == BORROWED_CALLER_UPVALUE_FLAG
        {
            own_callee_from_cell(frame, (tag & BORROWED_PAYLOAD_MASK) as usize);
        }
    }
}

/// # Safety
/// As for [`own_callee_borrowed_from_cell`], and the callee of `frame` must be
/// borrowed from received variable `index` of the function that called it.
#[inline(never)]
unsafe fn own_callee_from_cell(frame: *mut ExecFrame, index: usize) {
    // SAFETY: a borrowed callee's caller is the live frame below, and nothing
    // ran since the borrow that could have replaced the variable's value.
    unsafe {
        let caller = exec_frame_callee_fn_raw(frame.sub(1));
        let owned = caller
            .and_then(|caller| caller.upvalues.get(index))
            .is_some_and(|cell| cell.copy_value_into(&mut *(*frame).regs_ptr.sub(PREFIX)));
        assert!(owned, "a borrowed callee is in its caller's variable");
        (*frame).set_aux_or_written(NO_AUX);
    }
}

impl<'s, 'c> Entering<'_, 's, 'c> {
    /// The caller's registers and the callee's arguments.
    #[inline(always)]
    fn parts(&mut self) -> (&mut [Value], ArgumentWindow<'_>) {
        let caller = self.caller.get();
        // SAFETY: the caller's window and the callee's are two live, disjoint
        // ranges of `storage.registers` (`Miss::open`), reached only through
        // `self`. The callee in `prefix[0]` keeps its template alive.
        unsafe {
            let template = (*self.bytecode).frame_template().unwrap_unchecked();
            (
                std::slice::from_raw_parts_mut(caller.regs_ptr, usize::from(caller.width)),
                ArgumentWindow::new(
                    std::slice::from_raw_parts_mut(self.registers, self.width),
                    &template.param_slots,
                    ((self.plan & PLAN_LAZY_ARGUMENTS) != 0)
                        .then_some(usize::from(template.num_registers)),
                ),
            )
        }
    }

    /// Makes the callee the top frame. Its result goes to the caller's `dst`.
    #[inline(always)]
    fn enter(self, dst: u16) -> ExecFrameRef<'s, 'c> {
        let Self {
            ctx,
            caller,
            registers,
            bytecode,
            plan,
            width,
            receiver_flag,
        } = self;
        // SAFETY: `Miss::open` claimed the space and stored the callee, whose
        // body and template live as long as `prefix[0]` holds it.
        unsafe {
            let callee = (*registers.sub(PREFIX)).as_function().unwrap_unchecked();
            let template = (*bytecode).frame_template().unwrap_unchecked();
            let (flags, active_ptr) =
                ctx.install_callee_active_and_flags(registers, callee, template, plan);
            let tail = if (plan & PLAN_HAS_INLINE_CELLS) != 0 {
                ctx.init_inline_cells_unchecked(registers, template, &*bytecode)
                    .cast::<EntryColdEnv>()
            } else {
                let written = if (flags & EXEC_STATIC_ACTIVE) != 0 {
                    NO_AUX
                } else {
                    template.local_init_mask as u32
                };
                pack_exec_tail(template.written_ranges_hi, written)
            };
            let next = caller.ptr.as_ptr().add(1);
            next.write(ExecFrame {
                regs_ptr: registers,
                active_ptr,
                resume_pc: (*bytecode).reg_code.insts.as_ptr(),
                bytecode,
                realm: callee.creation_realm(),
                tail,
                base: 0,
                pc: 0,
                flags: flags | receiver_flag,
                width: width as u16,
                dst,
            });
            crate::diagnostics::count!(ordinary_call_attempts);
            crate::diagnostics::count!(direct_leaf_frames);
            crate::diagnostics::count!(same_vm_frame_entries);
            crate::diagnostics::count!(in_dispatch_fast_calls);
            ExecFrameRef::from_ptr(next)
        }
    }
}
