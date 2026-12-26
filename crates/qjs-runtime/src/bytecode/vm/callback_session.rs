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
    CLEAN_SIMPLE, DIRECT_MUTABLE_UPVALUES, EXEC_STATIC_ACTIVE, FAST_CAPTURED_CELLS, NO_AUX,
    READONLY_UPVALUES, SEGMENT_PROMOTABLE, STRICT, receiver, store_into_undefined_slot,
};
use super::super::ir::{Bytecode, FrameTemplate, TPL_HAS_SUPER, TPL_PROMOTE_EXTRA_GLOBALS};
use super::super::reg_code::NO_REG;
use super::super::vm_call_fast::{
    PLAN_CLEAN_SIMPLE, PLAN_DIRECT_MUTABLE_UPVALUES, PLAN_HAS_INLINE_CELLS, PLAN_LAZY_ARGUMENTS,
    PLAN_NO_UPVALUES, PLAN_READONLY_UPVALUES, PLAN_SLOPPY_DIRECT, PLAN_UPVALUE_KIND_MASK,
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
    /// afresh, when the callee uses `super`, or when the scope chain has a
    /// `with` object whose properties may change between calls. Pre-computes
    /// the loop-invariant `ActiveFrameCache`, frame flags, and receiver once so
    /// re-entering [`run_session`] after a cold exit pays no repeated setup.
    fn pin(&self, runtime: &mut RuntimeServices) -> Option<PinnedCallee<'a>> {
        let function = self.callee.as_function()?;
        if function.lexical_scope_proof.get() != 0 {
            return None;
        }
        let plan = frame_call_plan_if_admitted_for_argc(function, self.argc)?;
        let bytecode = function.bytecode.as_deref()?;
        let template = bytecode.frame_template()?;
        let parameters = self.argc.min(template.param_slots.len());
        let shares_frame = (plan
            & (PLAN_CLEAN_SIMPLE | PLAN_LAZY_ARGUMENTS | PLAN_HAS_INLINE_CELLS))
            == PLAN_CLEAN_SIMPLE
            && !template.has_flag(TPL_HAS_SUPER)
            && (template.contiguous_param_base != NO_REG || parameters == 0)
            && (!template.uses_this()
                || function.is_strict
                || function.lexical_this
                || self.this_value.is_nullish()
                || crate::conversion::is_object_like(self.this_value));
        if !shares_frame {
            return None;
        }
        let (initial, flags, written) = if template.static_active_base() {
            let kind = plan & PLAN_UPVALUE_KIND_MASK;
            let promote_ro =
                kind == PLAN_READONLY_UPVALUES && template.ro_upvalue_promotion_enabled();
            let promote_extra_globals = matches!(kind, PLAN_NO_UPVALUES | PLAN_SLOPPY_DIRECT)
                && template.has_flag(TPL_PROMOTE_EXTRA_GLOBALS)
                && function.creation_context().imports().is_empty();
            if promote_ro || promote_extra_globals {
                return None;
            }
            let kind_flag = if kind == PLAN_READONLY_UPVALUES {
                READONLY_UPVALUES | FAST_CAPTURED_CELLS
            } else if kind >= PLAN_DIRECT_MUTABLE_UPVALUES {
                DIRECT_MUTABLE_UPVALUES | FAST_CAPTURED_CELLS
            } else {
                0_u32
            };
            let src = if kind >= PLAN_DIRECT_MUTABLE_UPVALUES
                && function.has_initialized_mutable_upvalues()
            {
                &template.clean_active_init_mutable
            } else {
                &template.clean_active
            };
            let mut active = *src;
            if kind != PLAN_NO_UPVALUES && function.realm_upvalue_slots != 0 {
                active.realm_binding_slots =
                    function.realm_upvalue_slots & template.received_upvalue_mask;
            }
            let flags = CLEAN_SIMPLE | kind_flag | if function.is_strict { STRICT } else { 0 };
            (active, flags, NO_AUX)
        } else {
            let mut active = ActiveFrameCache::default();
            let (flags, written) = Vm::install_clean_direct_leaf_active_into(
                &mut active,
                function,
                template,
                plan,
                false,
            )?;
            if (flags & SEGMENT_PROMOTABLE) != 0 {
                return None;
            }
            (active, flags, written)
        };
        let uses_receiver = template.uses_this() && !function.lexical_this;
        let cached_receiver = if !uses_receiver {
            Value::undefined()
        } else if function.is_strict || crate::conversion::is_object_like(self.this_value) {
            self.this_value.clone()
        } else {
            // Sloppy non-lexical `this` with `null` or `undefined` coerces to
            // the callee's realm `globalThis`, identical across all iterations.
            receiver(function, None, true, runtime)
        };
        Some(PinnedCallee {
            function,
            bytecode,
            template,
            initial,
            flags,
            written,
            receiver: cached_receiver,
            uses_receiver,
            parameters,
        })
    }
}

/// A callee whose calls can share one frame, with loop-invariant entry state
/// pre-computed once per [`run_callback_loop`].
struct PinnedCallee<'a> {
    function: &'a Function,
    bytecode: &'a Bytecode,
    template: &'a FrameTemplate,
    initial: ActiveFrameCache,
    flags: u32,
    written: u32,
    receiver: Value,
    uses_receiver: bool,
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
    let pinned = target.pin(env.runtime);
    loop {
        let session = match pinned.as_ref() {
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
    callee: &PinnedCallee<'_>,
    arguments: &mut [Value],
    body: &mut dyn CallbackLoop,
    runtime: &mut RuntimeServices,
) -> Result<Session, RuntimeError> {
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
    debug_assert_ne!(callee.flags & CLEAN_SIMPLE, 0);
    debug_assert_eq!(callee.flags & SEGMENT_PROMOTABLE, 0);
    crate::diagnostics::count!(shared_stack_callback_entries);
    let num_registers = usize::from(callee.template.num_registers);
    let recv = if callee.uses_receiver {
        callee.receiver.clone()
    } else {
        Value::undefined()
    };
    let top = runtime.active_storage.frames.len();
    if runtime
        .active_storage
        .push_clean_direct_leaf(
            target.callee.clone(),
            recv,
            None,
            num_registers,
            target.argc,
            NO_REG,
            callee.flags,
            callee.written,
            callee.function.lexical_this,
        )
        .is_err()
    {
        return Ok(Session::Declined);
    }
    let entry_flags = runtime.active_storage.frames[top].flags;
    debug_assert_eq!(
        (entry_flags & EXEC_STATIC_ACTIVE) != 0,
        callee.template.static_active_base()
    );
    let saved_js_frames = runtime.stack_policy.js_frames();
    runtime
        .stack_policy
        .js_frames_cell()
        .set(saved_js_frames + 1);
    let mut left = false;
    let mut active = callee.initial;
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
                first_parameter: if callee.parameters == 0 {
                    0
                } else {
                    usize::from(callee.template.contiguous_param_base)
                },
                parameters: callee.parameters,
                written: &callee.bytecode.reg_code.written_ranges,
                num_registers,
                active: &callee.initial,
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

#[cfg(test)]
mod tests {
    use crate::{Value, eval};

    #[test]
    fn callback_session_admits_upvalue_only_capturing_closures_and_preserves_this_coercion() {
        let out = eval(
            r#"
            (function () {
                // 1. Callback with TPL_ONLY_UPVALUE_CAPTURES: creates an inner closure
                //    capturing an outer upvalue (not its own locals).
                let offset = 10;
                const fns = [1, 2, 3, 4].map(function (x) {
                    offset += x;
                    return () => offset;
                });
                const sumAfter = fns.map((f) => f()).join(",");

                // 2. Sloppy Symbol `thisArg` must box afresh on each call (declines frame reuse).
                const sym = Symbol("cb");
                const boxes = [];
                [1, 2].forEach(function () {
                    boxes.push(this);
                }, sym);
                const symFresh =
                    typeof boxes[0] === "object"
                    && boxes[0] !== boxes[1]
                    && boxes[0].valueOf() === sym
                    && boxes[1].valueOf() === sym;

                // 3. Array/Object `thisArg` keeps exact identity across iterations,
                //    including across a mid-loop cold segment exit (`Object.defineProperty`).
                const ctx = [42];
                const seen = [];
                [0, 1, 2].forEach(function (v) {
                    if (v === 1) {
                        const tmp = {};
                        Object.defineProperty(tmp, "k", { value: v });
                    }
                    seen.push(this === ctx ? v : -1);
                }, ctx);

                return [offset, sumAfter, symFresh, seen.join(",")].join("|");
            })();
            "#,
        )
        .expect("callback session test");
        assert_eq!(out, Value::string("20|20,20,20,20|true|0,1,2".into()));
    }
}
