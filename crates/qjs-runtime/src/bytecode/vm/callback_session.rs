//! Native loops that call one JS function many times.
//!
//! `forEach`, `reduce`, a sort and the like differ in how they read elements
//! and use results, not in how they call. Each implements [`CallbackLoop`], and
//! [`run_callback_loop`] runs it: in one segment for all calls when the callee
//! can keep its frame (`unchecked/callback_segment.rs`), else through the
//! ordinary native-to-JS call.
//!
//! Invariant: a loop body runs no JS. When it needs the host -- a getter, a
//! proxy, a conversion -- it leaves, which pops the callback's frame, and its
//! owner does that work and runs the loop again. A callback that cannot finish
//! in the fast segment completes in the general VM, and the next call starts a
//! new session, so everything a cold operation may change is read afresh.

use super::super::frame_bank::{
    CLEAN_SIMPLE, EXEC_STATIC_ACTIVE, NO_AUX, SEGMENT_PROMOTABLE, receiver,
    store_into_undefined_slot,
};
use super::super::ir::{Bytecode, FrameTemplate};
use super::super::reg_code::NO_REG;
use super::super::vm_call_fast::{
    PLAN_CLEAN_SIMPLE, PLAN_HAS_INLINE_CELLS, PLAN_LAZY_ARGUMENTS,
    frame_call_plan_if_admitted_for_argc,
};
use super::{
    ActiveFrameCache, Vm, finish_t4_after_segment_exit,
    unchecked::{self, CallbackFrame, CallbackSegment},
};
use crate::{
    Function, RuntimeError, Value,
    context::{Context, RuntimeServices},
};

/// Most arguments a native loop passes (`reduce`).
const MAX_ARGUMENTS: usize = 4;

/// Whether the loop calls again.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum LoopStep {
    Call,
    Leave,
}

/// The argument registers of the next callback, all `undefined` before
/// [`CallbackLoop::step`] writes them.
pub(crate) struct CallbackArguments<'a> {
    slots: &'a mut [Value],
}

impl<'a> CallbackArguments<'a> {
    #[inline(always)]
    pub(super) fn new(slots: &'a mut [Value]) -> Self {
        Self { slots }
    }

    /// Whether the callee can see argument `index`.
    #[inline(always)]
    pub(crate) fn wants(&self, index: usize) -> bool {
        index < self.slots.len()
    }

    /// Passes argument `index`, once per call; one the callee cannot see is
    /// dropped.
    #[inline(always)]
    pub(crate) fn put(&mut self, index: usize, value: Value) {
        if let Some(slot) = self.slots.get_mut(index) {
            store_into_undefined_slot(slot, value);
        }
    }
}

/// The body of a native loop around a callback.
pub(crate) trait CallbackLoop {
    /// Consumes the result of the previous callback, `None` when there was none
    /// or its owner already used it, and either passes the arguments of the
    /// next one or leaves, passing nothing. Why it left is for the owner to ask.
    fn step(&mut self, result: Option<Value>, arguments: &mut CallbackArguments<'_>) -> LoopStep;
}

/// A callback and what every call of it in one loop shares.
pub(crate) struct CallbackTarget<'a> {
    callee: &'a Value,
    this_value: &'a Value,
    argc: usize,
}

impl<'a> CallbackTarget<'a> {
    /// `argc` is the number of arguments [`CallbackLoop::step`] passes.
    pub(crate) fn new(callee: &'a Value, this_value: &'a Value, argc: usize) -> Self {
        debug_assert!(argc <= MAX_ARGUMENTS);
        Self {
            callee,
            this_value,
            argc,
        }
    }

    /// Whether all calls can share one frame. Not when the frame holds cells or
    /// an argument tail of its own, when each call wraps a primitive receiver
    /// afresh, or when the scope chain has a `with` object whose properties may
    /// change between calls. What the answer rests on is fixed when the closure
    /// is created; what may change is checked by each [`run_session`].
    fn pin(&self) -> Option<PinnedCallee<'a>> {
        let function = self.callee.as_function()?;
        if function.lexical_scope_proof.get() != 0
            || !crate::function::is_direct_leaf_function(self.callee)
        {
            return None;
        }
        let plan = frame_call_plan_if_admitted_for_argc(function, self.argc)?;
        let bytecode = function.bytecode.as_deref()?;
        let template = bytecode.frame_template()?;
        let parameters = self.argc.min(template.param_slots.len());
        let shares_frame = (plan
            & (PLAN_CLEAN_SIMPLE | PLAN_LAZY_ARGUMENTS | PLAN_HAS_INLINE_CELLS))
            == PLAN_CLEAN_SIMPLE
            && (template.contiguous_param_base != NO_REG || parameters == 0)
            && (!template.uses_this()
                || function.is_strict
                || function.lexical_this
                || self.this_value.is_nullish()
                || self.this_value.is_object());
        shares_frame.then_some(PinnedCallee {
            function,
            bytecode,
            template,
            plan,
            parameters,
        })
    }
}

/// A callee whose calls can share one frame.
#[derive(Clone, Copy)]
struct PinnedCallee<'a> {
    function: &'a Function,
    bytecode: &'a Bytecode,
    template: &'a FrameTemplate,
    plan: u16,
    /// Parameters the callee declares among the arguments the loop passes.
    parameters: usize,
}

/// Runs `body` until it leaves. An error is the callback's.
pub(crate) fn run_callback_loop(
    target: &CallbackTarget<'_>,
    body: &mut dyn CallbackLoop,
    env: &mut Context<'_>,
) -> Result<(), RuntimeError> {
    let mut slots = [const { Value::undefined() }; MAX_ARGUMENTS];
    let arguments = &mut slots[..target.argc];
    // Before anything is set up, so that a loop without calls costs none.
    if body.step(None, &mut CallbackArguments::new(arguments)) == LoopStep::Leave {
        return Ok(());
    }
    let pinned = target.pin();
    loop {
        let session = match pinned {
            Some(callee) => run_session(target, callee, arguments, body, env.runtime)?,
            None => Session::Declined,
        };
        let result = match session {
            Session::Left => return Ok(()),
            Session::Returned(value) => value,
            Session::Declined => {
                let result = crate::function::call_function_slice(
                    target.callee,
                    target.this_value.clone(),
                    arguments,
                    env,
                )?;
                arguments.fill(Value::undefined());
                result
            }
        };
        if body.step(Some(result), &mut CallbackArguments::new(arguments)) == LoopStep::Leave {
            return Ok(());
        }
    }
}

enum Session {
    /// The loop body left.
    Left,
    /// A callback finished outside the segment with this result.
    Returned(Value),
    /// No session is possible now; the arguments are untouched.
    Declined,
}

/// Calls the callback with `arguments`, then runs the loop on from there.
/// `arguments` are `undefined` afterwards unless it declines.
fn run_session(
    target: &CallbackTarget<'_>,
    callee: PinnedCallee<'_>,
    arguments: &mut [Value],
    body: &mut dyn CallbackLoop,
    runtime: &mut RuntimeServices,
) -> Result<Session, RuntimeError> {
    let PinnedCallee {
        function,
        bytecode,
        template,
        plan,
        parameters,
    } = callee;
    let boundary_depth = runtime.active_storage.frames.len();
    if boundary_depth == 0
        || runtime.binding_debug.forcing()
        || runtime.active_storage.poison
        || runtime.stack_policy.interrupt_state_cell().get() != 0
        || runtime.stack_policy.js_frames() >= runtime.stack_policy.max_js_frames()
        || runtime.stack_policy.is_native_stack_exhausted()
    {
        return Ok(Session::Declined);
    }
    let mut initial = ActiveFrameCache::default();
    let Some((flags, written)) =
        Vm::install_clean_direct_leaf_active_into(&mut initial, function, template, plan, false)
    else {
        return Ok(Session::Declined);
    };
    if (flags & SEGMENT_PROMOTABLE) != 0 {
        return Ok(Session::Declined);
    }
    debug_assert_ne!(flags & CLEAN_SIMPLE, 0);
    crate::diagnostics::count!(shared_stack_callback_entries);
    let num_registers = usize::from(template.num_registers);
    let receiver = receiver(
        function,
        Some(target.this_value.clone()),
        template.uses_this(),
        runtime,
    );
    let top = runtime.active_storage.frames.len();
    if runtime
        .active_storage
        .push_clean_direct_leaf(
            target.callee.clone(),
            receiver,
            None,
            num_registers,
            target.argc,
            NO_REG,
            flags,
            if template.static_active_base() {
                NO_AUX
            } else {
                written
            },
            function.lexical_this,
        )
        .is_err()
    {
        return Ok(Session::Declined);
    }
    let entry_flags = runtime.active_storage.frames[top].flags;
    debug_assert_eq!(
        (entry_flags & EXEC_STATIC_ACTIVE) != 0,
        template.static_active_base()
    );
    let saved_js_frames = runtime.stack_policy.js_frames();
    runtime
        .stack_policy
        .js_frames_cell()
        .set(saved_js_frames + 1);
    let mut left = false;
    let mut active = initial;
    let outcome = unchecked::enter_fast_segment(
        &mut runtime.active_storage,
        top,
        boundary_depth,
        &mut active,
        None,
        None,
        true,
        &runtime.stack_policy,
        true,
        0,
        CallbackSegment {
            body,
            frame: CallbackFrame {
                first_parameter: if parameters == 0 {
                    0
                } else {
                    usize::from(template.contiguous_param_base)
                },
                parameters,
                written: &bytecode.reg_code.written_ranges,
                num_registers,
                active: &initial,
            },
            arguments,
            left: &mut left,
        },
    );
    if left {
        let _ = runtime.active_storage.pop_clean_simple();
        runtime.stack_policy.js_frames_cell().set(saved_js_frames);
        return Ok(Session::Left);
    }
    finish_t4_after_segment_exit(
        runtime,
        active,
        boundary_depth,
        top,
        entry_flags,
        saved_js_frames,
        outcome,
    )
    .map(Session::Returned)
}
