//! Generator object runtime: the suspend/resume state machine backing
//! `function*` bodies and the `next`/`return`/`throw` protocol methods.
//!
//! Suspendable bodies allocate their `FrameStorage` and stable `Box<ColdFrame>`
//! once before the prologue. A suspension retains that exact `FrameStorage`
//! and `ColdFrame` allocation; resume attaches it to the single concrete
//! `Vm<'static, '_>` without monomorphizing a second dispatch loop or copying
//! registers. Synchronous JS calls made inside a generator push/pop above
//! frame 0 on the attached `FrameStorage` and unwind cleanly before suspension.

use std::rc::Rc;

use crate::{ObjectRef, RuntimeError, Value};

use crate::bytecode::frame_bank::FrameStorage;
use crate::bytecode::ir::Bytecode;
use crate::bytecode::vm::Vm;
use crate::bytecode::vm_result::Completion;

/// The lifecycle state of a generator object (ES2023 27.5.3 [[GeneratorState]]).
pub(crate) enum GeneratorState {
    /// Body not started: first `next` runs from the retained initial/prologue PC.
    SuspendedStart(SuspendedActivation),
    /// Suspended at a `yield`: the next resume re-enters the saved VM.
    SuspendedYield(SuspendedActivation),
    /// Currently running: re-entrancy is a TypeError.
    Executing,
    /// Finished (return or uncaught throw): further `next` returns
    /// `{ value: undefined, done: true }`.
    Completed,
}

impl GeneratorState {
    pub(crate) fn visit_gc_edges(&self, visitor: &mut crate::gc::GcVisitor<'_>) {
        match self {
            Self::SuspendedStart(activation) | Self::SuspendedYield(activation) => {
                activation.visit_gc_edges(visitor);
            }
            Self::Executing | Self::Completed => {}
        }
    }

    pub(crate) fn defer_children(self, pending: &mut Vec<Value>) {
        match self {
            Self::SuspendedStart(activation) | Self::SuspendedYield(activation) => {
                activation.defer_children(pending);
            }
            Self::Executing | Self::Completed => {}
        }
    }
}

impl SuspendedActivation {
    #[inline]
    pub(crate) fn realm(&self) -> Option<&crate::function::Realm> {
        self.0.root_env.as_deref().map(|env| env.realm())
    }

    pub(crate) fn visit_gc_edges(&self, visitor: &mut crate::gc::GcVisitor<'_>) {
        self.0.storage.visit_gc_edges(visitor);
        if let Some(root_env) = &self.0.root_env {
            root_env.visit_gc_edges(visitor);
        }
    }

    #[cold]
    #[inline(never)]
    pub(crate) fn defer_children(mut self, pending: &mut Vec<Value>) {
        self.0.storage.defer_children(pending);
        if let Some(root_env) = self.0.root_env.take() {
            (*root_env).release_into(pending);
        }
    }
}

/// A suspended owning record, including semantic state and its resume kind.
/// Boxed so `GeneratorState` stays two words and recursive `yield*` frames do
/// not carry `FrameStorage` / `ActivationContext` by value across the C stack.
pub(crate) struct SuspendedActivation(Box<SuspendedActivationData>);

struct SuspendedActivationData {
    storage: FrameStorage,
    root_env: Option<Box<crate::context::ActivationContext>>,
    suspension: SuspensionKind,
    resume_dst: Option<u16>,
    cached_active: Option<crate::bytecode::vm::ActiveFrameCache>,
    /// True only immediately after a clean depth-0 `Yield` from
    /// `try_fast_resume_generator_next`, proving `storage.fast_frames[0]` is
    /// pre-populated, `resume_dst` slot is `Value::undefined()`, and all
    /// fast-resume structural invariants hold without re-checking.
    fast_resume_ready: bool,
}

#[derive(Clone, Copy)]
enum SuspensionKind {
    Ordinary,
    /// Transient handoff from `try_fast_resume_generator_next`: the resume
    /// value was already delivered into `resume_dst` and fast-segment execution
    /// ran up to a slow opcode/interrupt, so `run_from_yield` must continue
    /// directly via `vm.run_completion()` without rewriting `resume_dst`.
    ResumedMidSegment,
    DelegateYield,
    DelegateYieldAsync,
    DelegateYieldReturnAwait,
    DelegateAwait,
    DelegateAwaitReturn,
    DelegateAwaitReturnValue,
}

/// How a suspended generator is resumed.
pub(crate) enum Resume {
    /// `next(v)`: deliver `v` as the value of the `yield` expression.
    Next(Value),
    /// `return(v)`: inject a return completion at the yield point so enclosing
    /// `finally` blocks run.
    Return(Value),
    /// `return(v)` after the async-generator driver has already awaited `v`.
    /// The injected return completion is the same, but the driver must not
    /// unwrap the resulting completion value a second time.
    ReturnAlreadyAwaited(Value),
    /// `throw(v)`: inject `v` as a thrown exception at the yield point.
    Throw(Value),
}

/// The outcome of resuming a generator, mapped to an iterator result by the
/// caller.
pub(crate) enum GeneratorOutcome {
    /// The body yielded: `{ value, done: false }`, state SuspendedYield.
    Yield(Value),
    /// The body suspended inside a `yield*`: the carried value is the inner
    /// iterator's result object, returned to the caller unwrapped (the spec
    /// hands back the inner result without rebuilding it). State SuspendedYield.
    YieldDelegate(Value),
    /// The body suspended at an `await` (`Op::Await`): the carried value is the
    /// operand being awaited. The async/async-generator driver resolves it and
    /// resumes the body via a promise reaction. State SuspendedYield. Plain
    /// generators never produce this (they emit no `Op::Await`).
    Await(Value),
    /// The body returned (or a `return(v)` completed it): `{ value, done: true }`.
    Return(Value),
    /// The body returned after async `yield*` already awaited the injected
    /// return value. Async-generator request settlement must not await it again.
    ReturnAlreadyAwaited(Value),
}

pub(crate) fn is_suspended_at_plain_yield(generator: &ObjectRef) -> bool {
    let slot = generator.generator_state().borrow();
    matches!(
        slot.as_ref(),
        Some(GeneratorState::SuspendedYield(record))
            if matches!(record.0.suspension, SuspensionKind::Ordinary)
    )
}

impl Vm<'static, '_> {
    /// Detach the exact owning `FrameStorage` and root activation into a
    /// `SuspendedActivation` (reusing `slot` when provided so yield/resume
    /// allocates zero heap memory); the now-empty `Vm` drops without returning
    /// anything to `StackPool`.
    #[inline]
    fn detach_into_record(
        &mut self,
        slot: Option<Box<SuspendedActivationData>>,
        suspension: SuspensionKind,
    ) -> SuspendedActivation {
        debug_assert_eq!(self.runtime.active_storage.frames.len(), 1);
        let cached_active = Some(self.active);
        let resume_dst = self
            .runtime
            .active_storage
            .frame_cold(0)
            .map(|c| c.resume_dst);
        let storage = std::mem::take(&mut self.runtime.active_storage);
        let root_env = self.root_env.take();
        match slot {
            Some(mut boxed) => {
                boxed.storage = storage;
                boxed.root_env = root_env;
                boxed.suspension = suspension;
                boxed.resume_dst = resume_dst;
                boxed.cached_active = cached_active;
                boxed.fast_resume_ready = false;
                SuspendedActivation(boxed)
            }
            None => SuspendedActivation(Box::new(SuspendedActivationData {
                storage,
                root_env,
                suspension,
                resume_dst,
                cached_active,
                fast_resume_ready: false,
            })),
        }
    }
}

/// Temporarily stashes an outer caller's `RuntimeServices::active_storage` while
/// a suspended generator or async activation runs on its own dedicated
/// `FrameStorage`. Any native callbacks invoked inside the generator share the
/// generator's `FrameStorage`, and on yield, return, or throw this guard
/// restores the outer caller's active storage intact.
struct SavedActiveStorage<'s> {
    runtime: &'s mut crate::context::RuntimeServices,
    pushed: bool,
}

impl<'s> SavedActiveStorage<'s> {
    #[inline]
    fn enter(runtime: &'s mut crate::context::RuntimeServices) -> Self {
        let pushed = !runtime.active_storage.frames.is_empty()
            || runtime.active_storage.registers.capacity() > 0
            || runtime.active_storage.frames.capacity() > 0;
        if pushed {
            let storage = std::mem::take(&mut runtime.active_storage);
            runtime.saved_active_storages.push(storage);
        }
        Self { runtime, pushed }
    }
}

#[cold]
#[inline(never)]
fn recycle_leftover_active_storage(runtime: &mut crate::context::RuntimeServices) {
    let leftover = std::mem::take(&mut runtime.active_storage);
    runtime.frame_stacks.put(leftover);
}

impl Drop for SavedActiveStorage<'_> {
    fn drop(&mut self) {
        debug_assert!(
            self.runtime.active_storage.frames.is_empty(),
            "generator must not leave frames on active_storage on exit"
        );
        if self.runtime.active_storage.registers.capacity() > 0
            || self.runtime.active_storage.frames.capacity() > 0
        {
            recycle_leftover_active_storage(self.runtime);
        }
        if self.pushed {
            self.runtime.active_storage = self
                .runtime
                .saved_active_storages
                .pop()
                .expect("saved active_storage must match enter");
        }
    }
}

impl SuspendedActivation {
    /// Attach services for one segment onto the single concrete `Vm`, consuming
    /// the unique `FrameStorage` owner without allocating or copying registers,
    /// and returning the empty box so re-suspension reuses it with zero allocs.
    #[inline]
    fn attach<'s>(
        mut self,
        runtime: &'s mut crate::context::RuntimeServices,
    ) -> (Vm<'static, 's>, Box<SuspendedActivationData>) {
        debug_assert!(runtime.active_storage.frames.is_empty());
        self.0.storage.poison = cfg!(debug_assertions) && runtime.binding_debug.poisoning();
        self.0.fast_resume_ready = false;
        std::mem::swap(&mut runtime.active_storage, &mut self.0.storage);
        let root_env = self.0.root_env.take();
        let cached_active = self.0.cached_active.take();
        let mut vm = Vm {
            runtime,
            root_bytecode: None,
            root_env,
            active: cached_active.unwrap_or_default(),
            boundary_depth: 0,
        };
        if cached_active.is_none() {
            vm.load_active_from_top();
            vm.refresh_authoritative_slots();
        } else if vm.runtime.binding_debug.forcing()
            || vm.active.realm_binding_generation != vm.realm().binding_cells().generation()
        {
            vm.refresh_authoritative_slots();
        }
        vm.reset_segment();
        vm.set_stop_at_prologue(false);
        vm.verify_binding_authority();
        (vm, self.0)
    }
}

/// Prepare all owned call state before publishing a suspendable activation.
/// Argument slices are consumed into slots/owned recipes here; parameter
/// initializers still execute at the driver's existing prologue boundary.
pub(crate) fn prepare_suspended_start(
    bytecode: Rc<Bytecode>,
    activation: crate::context::ActivationContext,
    upvalues: Vec<crate::function::BindingCell>,
    with_stack: Vec<Value>,
    inputs: Option<crate::function::CallInputs<'_>>,
    runtime: &mut crate::context::RuntimeServices,
) -> SuspendedActivation {
    runtime.stack_policy.mark_has_generators();
    let saved = SavedActiveStorage::enter(runtime);
    let mut vm = Vm::with_new_storage_frame_bytecode(
        crate::bytecode::frame_program::FrameBytecode::Shared(bytecode),
        saved.runtime,
        activation,
        upvalues,
        with_stack,
        None,
        inputs,
    );
    vm.detach_into_record(None, SuspensionKind::Ordinary)
}

/// Runs a generator's parameter prologue synchronously, returning a record
/// suspended at the start of the body. Mirrors `FunctionDeclarationInstantiation`
/// running at the call: a parameter-binding error (a destructuring failure or a
/// throwing default initializer) propagates here, before the generator object is
/// observable, instead of on the first `next`.
pub(crate) fn start_suspended_at_body(
    start: SuspendedActivation,
    runtime: &mut crate::context::RuntimeServices,
) -> Result<GeneratorState, RuntimeError> {
    runtime.stack_policy.mark_has_generators();
    let saved = SavedActiveStorage::enter(runtime);
    let (mut vm, slot) = start.attach(saved.runtime);
    vm.set_stop_at_prologue(true);
    let result = vm.run_completion();
    match result {
        // Suspended exactly at the prologue boundary: capture the body-start
        // state for the first resume.
        Ok(Completion::PrologueEnd) => Ok(GeneratorState::SuspendedStart(
            vm.detach_into_record(Some(slot), SuspensionKind::Ordinary),
        )),
        // A function with no executable prologue suspension (should not happen,
        // since every compiled function emits the marker) — treat a clean return
        // as an empty body that has already finished is wrong here, so surface a
        // structured error rather than silently mis-driving the generator.
        Ok(_) => Err(RuntimeError {
            thrown: None,
            message: "generator prologue did not reach the body boundary".to_owned(),
        }),
        Err(error) => Err(error),
    }
}

/// Outcome of running an async function body up to its next `await` or
/// completion without wrapping the activation in an internal `ObjectRef`.
pub(crate) enum AsyncRunOutcome {
    Return(Value),
    Await {
        awaited: Value,
        activation: SuspendedActivation,
    },
}

/// Whether an async function body satisfies the direct slot-backed call
/// preconditions for `prepare_full_frame_into_storage` (enabling
/// `READONLY_UPVALUES | FAST_CAPTURED_CELLS` and skipping per-call
/// `upvalues.clone()`, `initial_slots`, `initial_local_upvalues`, and
/// `initial_realm_binding_slots`). Unlike `CLEAN_SIMPLE`, full frames own a
/// `ColdFrame` and lazily promote captured own locals in
/// `ensure_upvalue_for_parent_slot`, so nested capturing closures are supported
/// as long as no eager `arguments`/module/dynamic-scope cell is required.
#[inline]
fn can_seed_async_direct_call_slots(
    function: &crate::Function,
    bytecode: &Bytecode,
    activation: &crate::context::ActivationContext,
) -> bool {
    (!function.lexical_this || (!bytecode.uses_lexical_this() && !bytecode.reads_new_target()))
        && (!function.lexical_arguments || !bytecode.reads_arguments())
        && !function.is_generator
        && !function.has_name_binding
        && function.lexical_scope().is_none()
        && activation.entry_scope().is_none()
        && activation.derived_this_cell().is_none()
        && !activation.has_module_live_bindings()
        && !bytecode.global_scope
        && !bytecode.binding_plan.has_realm_lexicals
        && !bytecode.has_rest_parameter()
        && !bytecode.needs_arguments_object()
        && bytecode.binding_plan.arguments_slot.is_none()
        && bytecode.binding_plan.arguments_body_copy.is_none()
        && !bytecode.has_dynamic_scope_tree()
        && !bytecode.contains_direct_eval()
        && !bytecode.contains_with()
        && !bytecode.contains_super_operation()
}

/// Starts and drives an async function body in a single `Vm` segment until its
/// first `await` or completion. If the body completes synchronously (returns or
/// throws before any `await`), zero `SuspendedActivation` box or context
/// `ObjectRef` is allocated and the warm `FrameStorage` returns straight to
/// `frame_stacks`.
#[inline(never)]
pub(crate) fn run_async_start(
    function: &crate::Function,
    bytecode: Rc<Bytecode>,
    activation: crate::context::ActivationContext,
    inputs: Option<crate::function::CallInputs<'_>>,
    runtime: &mut crate::context::RuntimeServices,
) -> Result<AsyncRunOutcome, RuntimeError> {
    runtime.stack_policy.mark_has_generators();
    let saved = SavedActiveStorage::enter(runtime);
    let mut vm = if let Some(call_inputs) = inputs.as_ref()
        && can_seed_async_direct_call_slots(function, &bytecode, &activation)
    {
        let parameter_slots = bytecode.parameter_slots();
        let direct_call_slots = crate::bytecode::DirectCallSlots {
            parameter_slots,
            arguments: call_inputs.arguments,
            upvalues: crate::bytecode::DirectCallUpvalues::Function(function),
            realm_upvalue_slots: function.realm_upvalue_slots,
        };
        Vm::with_new_storage_frame_bytecode(
            crate::bytecode::frame_program::FrameBytecode::Shared(Rc::clone(&bytecode)),
            saved.runtime,
            activation,
            Vec::new(),
            Vec::new(),
            Some(direct_call_slots),
            None,
        )
    } else {
        Vm::with_new_storage_frame_bytecode(
            crate::bytecode::frame_program::FrameBytecode::Shared(bytecode),
            saved.runtime,
            activation,
            function.upvalues.clone(),
            Vec::new(),
            None,
            inputs,
        )
    };
    finish_async_run(vm.run_completion(), &mut vm, None)
}

/// Runs a pre-staged `SuspendedActivation` from its initial PC until its first
/// `await` or completion (used by top-level-await ES modules).
pub(crate) fn run_async_activation_from_start(
    start: SuspendedActivation,
    runtime: &mut crate::context::RuntimeServices,
) -> Result<AsyncRunOutcome, RuntimeError> {
    runtime.stack_policy.mark_has_generators();
    let saved = SavedActiveStorage::enter(runtime);
    let (mut vm, slot) = start.attach(saved.runtime);
    finish_async_run(vm.run_completion(), &mut vm, Some(slot))
}

/// Resumes a suspended async activation directly by value, delivering `value`
/// (or throwing it when `is_throw` is true) at the `await` point and reusing
/// its `Box<SuspendedActivationData>` slot on any subsequent `await`.
///
/// Fast-paths clean fulfillment resumes directly via `run_fast_generator_segment`
/// on the activation's own `FrameStorage`, handling `RegOp::Await` and depth-0
/// `RegOp::Return` without `SavedActiveStorage`, `attach`, `Vm`, or `Vm::dispatch_fast`.
#[inline(never)]
pub(crate) fn resume_async_activation(
    mut activation: SuspendedActivation,
    value: Value,
    is_throw: bool,
    runtime: &mut crate::context::RuntimeServices,
) -> Result<AsyncRunOutcome, RuntimeError> {
    if !is_throw && !runtime.binding_debug.forcing() && !activation.0.storage.poison {
        match try_fast_resume_async_step(&mut activation, value, runtime) {
            FastAsyncStep::Await(awaited) => {
                return Ok(AsyncRunOutcome::Await {
                    awaited,
                    activation,
                });
            }
            FastAsyncStep::Return(ret) => {
                return Ok(AsyncRunOutcome::Return(ret));
            }
            FastAsyncStep::NotEligible(value) => {
                return resume_async_slow(activation, value, false, runtime);
            }
            FastAsyncStep::ContinueMidSegment => {
                return resume_async_slow(activation, Value::undefined(), false, runtime);
            }
        }
    }
    resume_async_slow(activation, value, is_throw, runtime)
}

enum FastAsyncStep {
    Await(Value),
    Return(Value),
    NotEligible(Value),
    ContinueMidSegment,
}

/// Checks cold fast-resume structural invariants shared by
/// `try_fast_resume_async_step` and `try_fast_resume_generator_next`.
fn is_fast_resume_eligible(data: &SuspendedActivationData) -> bool {
    use crate::bytecode::frame_bank::{DIRECT_EVAL_WITH_STACK, ROOT_FULL_ENV};
    if !matches!(data.suspension, SuspensionKind::Ordinary)
        || data.storage.frames.len() != 1
        || data.storage.poison
    {
        return false;
    }
    let Some(active) = data.cached_active.as_ref() else {
        return false;
    };
    let header = &data.storage.frames[0];
    if active.has_binding_scope()
        || active.active_reference_count != 0
        || (header.flags & DIRECT_EVAL_WITH_STACK) != 0
        || (header.flags & ROOT_FULL_ENV) == 0
        || data.storage.frame_program(0).is_none()
    {
        return false;
    }
    let Some(root_env) = data.root_env.as_deref() else {
        return false;
    };
    data.resume_dst.is_some()
        && (active.realm_binding_slots == 0
            || active.realm_binding_generation == root_env.realm().binding_cells().generation())
}

#[inline(always)]
fn try_fast_resume_async_step(
    activation: &mut SuspendedActivation,
    value: Value,
    runtime: &mut crate::context::RuntimeServices,
) -> FastAsyncStep {
    use crate::bytecode::frame_bank::store_slot;
    use crate::bytecode::reg_code::{FLAG_SRC_LOCAL, RegOp};
    use crate::bytecode::vm::dispatch::run_fast_generator_segment;
    use crate::bytecode::vm::unchecked::SegmentTag;

    let data = &mut *activation.0;
    let warm_fast_frame = if data.fast_resume_ready {
        let active = data.cached_active.as_ref().expect("warm cached_active");
        if active.realm_binding_slots != 0 {
            let root_env = data.root_env.as_deref().expect("warm root_env");
            if active.realm_binding_generation != root_env.realm().binding_cells().generation() {
                return FastAsyncStep::NotEligible(value);
            }
        }
        true
    } else if is_fast_resume_eligible(data) {
        false
    } else {
        return FastAsyncStep::NotEligible(value);
    };

    let base = data.storage.frames[0].base as usize;
    let resume_dst = data.resume_dst.expect("verified resume_dst") as usize;
    store_slot(&mut data.storage.registers[base + resume_dst], value);

    let cached_active = data.cached_active.as_mut().expect("verified cached_active");
    cached_active.slow_flags = 0;
    #[cfg(debug_assertions)]
    {
        cached_active.authority_changed_in_segment = false;
    }
    let root_env = data.root_env.as_deref().expect("verified root_env");

    struct FastCallsGuard<'a> {
        cell: &'a std::cell::Cell<bool>,
        prev: bool,
    }
    impl Drop for FastCallsGuard<'_> {
        #[inline(always)]
        fn drop(&mut self) {
            self.cell.set(self.prev);
        }
    }
    let fast_calls_cell = root_env
        .realm()
        .group()
        .stack_policy()
        .active_fast_calls_cell();
    let prev_fast_calls = fast_calls_cell.replace(true);
    let _guard = FastCallsGuard {
        cell: fast_calls_cell,
        prev: prev_fast_calls,
    };

    let outcome =
        run_fast_generator_segment(&mut data.storage, cached_active, root_env, warm_fast_frame);
    drop(_guard);

    let Some(outcome) = outcome else {
        data.fast_resume_ready = false;
        data.suspension = SuspensionKind::ResumedMidSegment;
        return FastAsyncStep::ContinueMidSegment;
    };

    if matches!(outcome.tag, SegmentTag::Miss)
        && outcome.end_idx == 0
        && !runtime.stack_policy.is_interrupted()
    {
        if outcome.inst.op == RegOp::Await {
            let header = &mut data.storage.frames[0];
            let await_base = header.base as usize;
            header.pc = outcome.pc as u32;
            header.resume_pc = std::ptr::null();
            data.resume_dst = Some(outcome.inst.a);
            data.fast_resume_ready = true;
            let awaited = std::mem::replace(
                &mut data.storage.registers[await_base + outcome.inst.a as usize],
                Value::undefined(),
            );
            return FastAsyncStep::Await(awaited);
        }
        if outcome.inst.op == RegOp::Return {
            let src = outcome.inst.a;
            let src_is_local = (outcome.inst.flags & FLAG_SRC_LOCAL) != 0;
            let can_fast_return = data
                .storage
                .frame_program(0)
                .is_some_and(|bc| bc.reg_code.positional_try)
                && (!src_is_local
                    || (usize::from(src) < u128::BITS as usize
                        && (cached_active.fast_read_locals & (1_u128 << src)) != 0));
            if can_fast_return {
                let ret_base = data.storage.frames[0].base as usize;
                let ret = std::mem::replace(
                    &mut data.storage.registers[ret_base + usize::from(src)],
                    Value::undefined(),
                );
                let general = runtime.frame_stacks.general();
                data.storage.unwind_to(0, &general);
                let storage = std::mem::take(&mut data.storage);
                runtime.frame_stacks.put(storage);
                return FastAsyncStep::Return(ret);
            }
        }
    }

    data.fast_resume_ready = false;
    mark_record_mid_segment(activation, outcome.pc, outcome.tag, outcome.end_idx);
    FastAsyncStep::ContinueMidSegment
}

#[inline(never)]
fn resume_async_slow(
    activation: SuspendedActivation,
    value: Value,
    is_throw: bool,
    runtime: &mut crate::context::RuntimeServices,
) -> Result<AsyncRunOutcome, RuntimeError> {
    let suspension = activation.0.suspension;
    runtime.stack_policy.mark_has_generators();
    let saved = SavedActiveStorage::enter(runtime);
    let (mut vm, slot) = activation.attach(saved.runtime);
    if !matches!(suspension, SuspensionKind::ResumedMidSegment) {
        if is_throw {
            vm.throw_value(value)?;
        } else {
            let dst = slot.resume_dst.unwrap_or_else(|| {
                vm.cold()
                    .map_or(vm.num_locals() as u16, |cold| cold.resume_dst)
            });
            vm.write_reg(dst, value);
        }
    }
    finish_async_run(vm.run_completion(), &mut vm, Some(slot))
}

fn finish_async_run(
    result: Result<Completion, RuntimeError>,
    vm: &mut Vm<'static, '_>,
    slot: Option<Box<SuspendedActivationData>>,
) -> Result<AsyncRunOutcome, RuntimeError> {
    match result {
        Ok(Completion::Await(awaited))
        | Ok(Completion::Yield(awaited))
        | Ok(Completion::YieldDelegate(awaited)) => {
            let activation = vm.detach_into_record(slot, SuspensionKind::Ordinary);
            Ok(AsyncRunOutcome::Await {
                awaited,
                activation,
            })
        }
        Ok(Completion::Return(value)) => Ok(AsyncRunOutcome::Return(value)),
        Ok(Completion::PrologueEnd) => Err(RuntimeError::msg(
            "unexpected prologue boundary in a running async body",
        )),
        Ok(
            Completion::YieldDelegateAsync(awaited)
            | Completion::YieldDelegateAwait(awaited)
            | Completion::YieldDelegateAwaitReturn(awaited)
            | Completion::YieldDelegateAwaitReturnValue(awaited),
        ) => {
            let activation = vm.detach_into_record(slot, SuspensionKind::Ordinary);
            Ok(AsyncRunOutcome::Await {
                awaited,
                activation,
            })
        }
        Err(error) => Err(error),
    }
}

/// Extracts a suspended activation stored on an internal async context object,
/// transitioning its slot to `Completed`.
pub(crate) fn take_suspended_activation(context: &ObjectRef) -> Option<SuspendedActivation> {
    let mut slot = context.generator_state().borrow_mut();
    match slot.replace(GeneratorState::Completed) {
        Some(GeneratorState::SuspendedYield(activation))
        | Some(GeneratorState::SuspendedStart(activation)) => Some(activation),
        other => {
            *slot = other;
            None
        }
    }
}

/// Stores a suspended async activation on an internal async context object so
/// pending promise reactions can hold a GC-traced reference to it.
pub(crate) fn store_suspended_activation(context: &ObjectRef, activation: SuspendedActivation) {
    *context.generator_state().borrow_mut() = Some(GeneratorState::SuspendedYield(activation));
}

/// Drives the prepared owner from its initial PC or completed prologue.
#[inline(never)]
fn run_from_start(
    start: SuspendedActivation,
    runtime: &mut crate::context::RuntimeServices,
) -> Result<(GeneratorState, GeneratorOutcome), RuntimeError> {
    runtime.stack_policy.mark_has_generators();
    let saved = SavedActiveStorage::enter(runtime);
    let (mut vm, slot) = start.attach(saved.runtime);
    let result = vm.run_completion();
    drive(result, &mut vm, slot)
}

/// Resumes a generator suspended at a `yield`, delivering `resume`.
#[inline(never)]
fn run_from_yield(
    record: SuspendedActivation,
    resume: Resume,
    runtime: &mut crate::context::RuntimeServices,
) -> Result<(GeneratorState, GeneratorOutcome), RuntimeError> {
    let suspension = record.0.suspension;
    runtime.stack_policy.mark_has_generators();
    let saved = SavedActiveStorage::enter(runtime);
    let (mut vm, slot) = record.attach(saved.runtime);

    // A suspension inside a `yield*` forwards the resume to the inner iterator:
    // the re-entered `Op::YieldDelegate` reads `resume_mode` and decides how to
    // drive (next/return/throw) the inner iterator and whether the outer body
    // continues, suspends again, or completes.
    match suspension {
        SuspensionKind::ResumedMidSegment => {
            let result = vm.run_completion();
            return drive(result, &mut vm, slot);
        }
        SuspensionKind::DelegateYield | SuspensionKind::DelegateYieldAsync => {
            vm.cold_mut().resume_mode = Some(match resume {
                Resume::Next(value) => crate::bytecode::vm_result::ResumeMode::Next(value),
                Resume::Return(value)
                    if matches!(suspension, SuspensionKind::DelegateYieldAsync) =>
                {
                    let record =
                        vm.detach_into_record(Some(slot), SuspensionKind::DelegateYieldReturnAwait);
                    return Ok((
                        GeneratorState::SuspendedYield(record),
                        GeneratorOutcome::Await(value),
                    ));
                }
                Resume::Return(value) | Resume::ReturnAlreadyAwaited(value) => {
                    crate::bytecode::vm_result::ResumeMode::Return(value)
                }
                Resume::Throw(value) => crate::bytecode::vm_result::ResumeMode::Throw(value),
            });
            let result = vm.run_completion();
            return drive(result, &mut vm, slot);
        }
        SuspensionKind::DelegateAwait => {
            vm.cold_mut().resume_mode = Some(match resume {
                Resume::Next(value) => crate::bytecode::vm_result::ResumeMode::Awaited(value),
                Resume::Throw(value) => {
                    crate::bytecode::vm_result::ResumeMode::AwaitRejected(value)
                }
                Resume::Return(value) | Resume::ReturnAlreadyAwaited(value) => {
                    crate::bytecode::vm_result::ResumeMode::Return(value)
                }
            });
            let result = vm.run_completion();
            return drive(result, &mut vm, slot);
        }
        SuspensionKind::DelegateYieldReturnAwait => {
            vm.cold_mut().resume_mode = Some(match resume {
                Resume::Next(value) => crate::bytecode::vm_result::ResumeMode::Return(value),
                Resume::Throw(value) => {
                    crate::bytecode::vm_result::ResumeMode::AwaitReturnValueRejected(value)
                }
                Resume::Return(value) | Resume::ReturnAlreadyAwaited(value) => {
                    crate::bytecode::vm_result::ResumeMode::Return(value)
                }
            });
            let result = vm.run_completion();
            return drive(result, &mut vm, slot);
        }
        SuspensionKind::DelegateAwaitReturn => {
            vm.cold_mut().resume_mode = Some(match resume {
                Resume::Next(value) => crate::bytecode::vm_result::ResumeMode::AwaitedReturn(value),
                Resume::Throw(value) => {
                    crate::bytecode::vm_result::ResumeMode::AwaitReturnRejected(value)
                }
                Resume::Return(value) | Resume::ReturnAlreadyAwaited(value) => {
                    crate::bytecode::vm_result::ResumeMode::Return(value)
                }
            });
            let result = vm.run_completion();
            return drive(result, &mut vm, slot);
        }
        SuspensionKind::DelegateAwaitReturnValue => {
            vm.cold_mut().resume_mode = Some(match resume {
                Resume::Next(value) => {
                    crate::bytecode::vm_result::ResumeMode::AwaitedReturnValue(value)
                }
                Resume::Throw(value) => {
                    crate::bytecode::vm_result::ResumeMode::AwaitReturnValueRejected(value)
                }
                Resume::Return(value) | Resume::ReturnAlreadyAwaited(value) => {
                    crate::bytecode::vm_result::ResumeMode::Return(value)
                }
            });
            let result = vm.run_completion();
            return drive_with_return_already_awaited(result, &mut vm, slot);
        }
        SuspensionKind::Ordinary => {}
    }

    let return_already_awaited = matches!(resume, Resume::ReturnAlreadyAwaited(_));
    let started = match resume {
        // The yield expression evaluates to the resume value.
        Resume::Next(value) => {
            let dst = slot.resume_dst.unwrap_or_else(|| {
                vm.cold()
                    .map_or(vm.num_locals() as u16, |cold| cold.resume_dst)
            });
            vm.write_reg(dst, value);
            Ok(())
        }
        // A `throw(v)` raises `v` at the yield point so the body's catch/finally
        // can handle it; an unwound throw is the generator's completion.
        Resume::Throw(value) => vm.throw_value(value),
        // A `return(v)` injects a return completion that runs enclosing finally
        // blocks; with no finally it completes the generator immediately.
        Resume::Return(value) | Resume::ReturnAlreadyAwaited(value) => match vm.return_value(value)
        {
            Ok(Some(returned)) => {
                let outcome = if return_already_awaited {
                    GeneratorOutcome::ReturnAlreadyAwaited(returned)
                } else {
                    GeneratorOutcome::Return(returned)
                };
                return Ok((GeneratorState::Completed, outcome));
            }
            Ok(None) => Ok(()),
            Err(error) => Err(error),
        },
    };
    // An injected throw/return with no handler completes the generator.
    started?;
    let result = vm.run_completion();
    if return_already_awaited {
        drive_with_return_already_awaited(result, &mut vm, slot)
    } else {
        drive(result, &mut vm, slot)
    }
}

/// Maps a body run result to a generator state transition and outcome,
/// retaining the same owning record on `yield`. Shared captures already point at the
/// same indexed cells held by their declaring frames, so suspension needs no
/// name-based capture write-back.
fn drive(
    result: Result<Completion, RuntimeError>,
    vm: &mut Vm<'static, '_>,
    slot: Box<SuspendedActivationData>,
) -> Result<(GeneratorState, GeneratorOutcome), RuntimeError> {
    match result {
        Ok(Completion::Yield(value)) => {
            let record = vm.detach_into_record(Some(slot), SuspensionKind::Ordinary);
            Ok((
                GeneratorState::SuspendedYield(record),
                GeneratorOutcome::Yield(value),
            ))
        }
        Ok(Completion::Await(value)) => {
            let record = vm.detach_into_record(Some(slot), SuspensionKind::Ordinary);
            Ok((
                GeneratorState::SuspendedYield(record),
                GeneratorOutcome::Await(value),
            ))
        }
        Ok(Completion::YieldDelegate(value)) => {
            let record = vm.detach_into_record(Some(slot), SuspensionKind::DelegateYield);
            Ok((
                GeneratorState::SuspendedYield(record),
                GeneratorOutcome::YieldDelegate(value),
            ))
        }
        Ok(Completion::YieldDelegateAsync(value)) => {
            let record = vm.detach_into_record(Some(slot), SuspensionKind::DelegateYieldAsync);
            Ok((
                GeneratorState::SuspendedYield(record),
                GeneratorOutcome::YieldDelegate(value),
            ))
        }
        Ok(Completion::YieldDelegateAwait(value)) => {
            let record = vm.detach_into_record(Some(slot), SuspensionKind::DelegateAwait);
            Ok((
                GeneratorState::SuspendedYield(record),
                GeneratorOutcome::Await(value),
            ))
        }
        Ok(Completion::YieldDelegateAwaitReturn(value)) => {
            let record = vm.detach_into_record(Some(slot), SuspensionKind::DelegateAwaitReturn);
            Ok((
                GeneratorState::SuspendedYield(record),
                GeneratorOutcome::Await(value),
            ))
        }
        Ok(Completion::YieldDelegateAwaitReturnValue(value)) => {
            let record =
                vm.detach_into_record(Some(slot), SuspensionKind::DelegateAwaitReturnValue);
            Ok((
                GeneratorState::SuspendedYield(record),
                GeneratorOutcome::Await(value),
            ))
        }
        Ok(Completion::Return(value)) => {
            Ok((GeneratorState::Completed, GeneratorOutcome::Return(value)))
        }
        Ok(Completion::PrologueEnd) => Err(RuntimeError {
            thrown: None,
            message: "unexpected prologue boundary in a running generator body".to_owned(),
        }),
        Err(error) => Err(error),
    }
}

fn drive_with_return_already_awaited(
    result: Result<Completion, RuntimeError>,
    vm: &mut Vm<'static, '_>,
    slot: Box<SuspendedActivationData>,
) -> Result<(GeneratorState, GeneratorOutcome), RuntimeError> {
    match result {
        Ok(Completion::Return(value)) => Ok((
            GeneratorState::Completed,
            GeneratorOutcome::ReturnAlreadyAwaited(value),
        )),
        other => drive(other, vm, slot),
    }
}

/// Resumes the generator backing `generator`, applying `resume` and returning
/// the iterator-result outcome. Enforces the `Executing` re-entrancy guard and
/// transitions the stored state on every path.
pub(crate) fn resume_generator(
    generator: &ObjectRef,
    resume: Resume,
    caller_env: &mut crate::context::Context<'_>,
) -> Result<GeneratorOutcome, RuntimeError> {
    resume_generator_with_runtime(generator, resume, caller_env.runtime)
}

/// Resumes `generator` directly against `runtime` without constructing an
/// intermediate `Context` or allocating a `{ value, done }` result object.
pub(crate) fn resume_generator_with_runtime(
    generator: &ObjectRef,
    resume: Resume,
    runtime: &mut crate::context::RuntimeServices,
) -> Result<GeneratorOutcome, RuntimeError> {
    let state = {
        let mut slot = generator.generator_state().borrow_mut();
        match slot.as_ref() {
            None => {
                return Err(RuntimeError {
                    thrown: None,
                    message: "TypeError: not a generator object".to_owned(),
                });
            }
            Some(GeneratorState::Executing) => {
                return Err(RuntimeError {
                    thrown: None,
                    message: "TypeError: generator is already running".to_owned(),
                });
            }
            Some(_) => {}
        }
        slot.replace(GeneratorState::Executing)
            .expect("state present")
    };

    match state {
        GeneratorState::Executing => unreachable!("guarded above"),
        GeneratorState::Completed => {
            *generator.generator_state().borrow_mut() = Some(GeneratorState::Completed);
            completed_outcome(resume)
        }
        GeneratorState::SuspendedStart(start) => match resume {
            Resume::Next(_) => finish(generator, run_from_start(start, runtime)),
            Resume::Return(value) => {
                *generator.generator_state().borrow_mut() = Some(GeneratorState::Completed);
                Ok(GeneratorOutcome::Return(value))
            }
            Resume::ReturnAlreadyAwaited(value) => {
                *generator.generator_state().borrow_mut() = Some(GeneratorState::Completed);
                Ok(GeneratorOutcome::ReturnAlreadyAwaited(value))
            }
            Resume::Throw(value) => {
                *generator.generator_state().borrow_mut() = Some(GeneratorState::Completed);
                Err(throw_completion(value))
            }
        },
        GeneratorState::SuspendedYield(record) => {
            finish(generator, run_from_yield(record, resume, runtime))
        }
    }
}

fn finish(
    generator: &ObjectRef,
    result: Result<(GeneratorState, GeneratorOutcome), RuntimeError>,
) -> Result<GeneratorOutcome, RuntimeError> {
    match result {
        Ok((state, outcome)) => {
            *generator.generator_state().borrow_mut() = Some(state);
            Ok(outcome)
        }
        Err(error) => {
            *generator.generator_state().borrow_mut() = Some(GeneratorState::Completed);
            Err(error)
        }
    }
}

fn completed_outcome(resume: Resume) -> Result<GeneratorOutcome, RuntimeError> {
    match resume {
        Resume::Next(_) => Ok(GeneratorOutcome::Return(Value::undefined())),
        Resume::Return(value) => Ok(GeneratorOutcome::Return(value)),
        Resume::ReturnAlreadyAwaited(value) => Ok(GeneratorOutcome::ReturnAlreadyAwaited(value)),
        Resume::Throw(value) => Err(throw_completion(value)),
    }
}

pub(crate) fn throw_completion(value: Value) -> RuntimeError {
    RuntimeError {
        thrown: Some(Box::new(value.clone())),
        message: format!("throw statement executed: {}", crate::error_value(value)),
    }
}

/// Resumes a suspended plain generator for `next(undefined)` directly inside
/// the caller's fast dispatch segment, executing `resume_fast_generator_segment`
/// on the generator's own `FrameStorage` without moving `FrameStorage`, pushing
/// `SavedActiveStorage`, or allocating a `{ value, done }` result object.
///
/// Any slow opcode, `Return`, `Throw`, `yield*`, interrupt, or nested-frame
/// miss records `SuspensionKind::ResumedMidSegment` and returns `false` so
/// `Vm::iterator_step` finishes the step via `run_from_yield` with exact
/// ES2025 semantics.
#[inline(never)]
pub(crate) fn try_fast_resume_generator_next(
    generator: &ObjectRef,
) -> crate::bytecode::vm_iter_fast::FastStepOutcome {
    use crate::bytecode::frame_bank::clear_slot;
    use crate::bytecode::reg_code::RegOp;
    use crate::bytecode::vm::dispatch::run_fast_generator_segment;
    use crate::bytecode::vm::unchecked::SegmentTag;
    use crate::bytecode::vm_iter_fast::FastStepOutcome;

    let Some(state_cell) = generator.try_generator_state() else {
        return FastStepOutcome::Fallback;
    };

    let (mut record, warm_fast_frame) = {
        let mut slot = state_cell.borrow_mut();
        match slot.as_ref() {
            Some(GeneratorState::SuspendedYield(rec)) if rec.0.fast_resume_ready => {
                let active = rec.0.cached_active.as_ref().expect("warm cached_active");
                if active.realm_binding_slots != 0 {
                    let root_env = rec.0.root_env.as_deref().expect("warm root_env");
                    if active.realm_binding_generation
                        != root_env.realm().binding_cells().generation()
                    {
                        return FastStepOutcome::Fallback;
                    }
                }
                let Some(GeneratorState::SuspendedYield(rec)) =
                    slot.replace(GeneratorState::Executing)
                else {
                    unreachable!("matched SuspendedYield above")
                };
                (rec, true)
            }
            Some(GeneratorState::Completed) => return FastStepOutcome::Done,
            Some(GeneratorState::SuspendedYield(rec)) if is_fast_resume_eligible(&rec.0) => {
                let Some(GeneratorState::SuspendedYield(rec)) =
                    slot.replace(GeneratorState::Executing)
                else {
                    unreachable!("matched SuspendedYield above")
                };
                (rec, false)
            }
            _ => return FastStepOutcome::Fallback,
        }
    };

    let data = &mut *record.0;
    if !warm_fast_frame {
        let base = data.storage.frames[0].base as usize;
        let resume_dst = data.resume_dst.expect("verified resume_dst above") as usize;
        let resume_reg = &mut data.storage.registers[base + resume_dst];
        if !resume_reg.is_undefined() {
            clear_slot(resume_reg);
        }
    } else {
        #[cfg(debug_assertions)]
        {
            let base = data.storage.frames[0].base as usize;
            let resume_dst = data.resume_dst.expect("warm resume_dst") as usize;
            debug_assert!(data.storage.registers[base + resume_dst].is_undefined());
        }
    }
    let cached_active = data
        .cached_active
        .as_mut()
        .expect("verified cached_active above");
    cached_active.slow_flags = 0;
    #[cfg(debug_assertions)]
    {
        cached_active.authority_changed_in_segment = false;
    }
    let root_env = data.root_env.as_deref().expect("verified root_env above");

    let Some(outcome) =
        run_fast_generator_segment(&mut data.storage, cached_active, root_env, warm_fast_frame)
    else {
        *state_cell.borrow_mut() = Some(GeneratorState::SuspendedYield(record));
        return FastStepOutcome::Fallback;
    };

    if matches!(outcome.tag, SegmentTag::Miss)
        && outcome.end_idx == 0
        && outcome.inst.op == RegOp::Yield
    {
        let header = &mut data.storage.frames[0];
        let yield_base = header.base as usize;
        header.pc = outcome.pc as u32;
        header.resume_pc = std::ptr::null();
        data.resume_dst = Some(outcome.inst.a);
        data.fast_resume_ready = true;
        let yielded = std::mem::replace(
            &mut data.storage.registers[yield_base + outcome.inst.a as usize],
            Value::undefined(),
        );
        *state_cell.borrow_mut() = Some(GeneratorState::SuspendedYield(record));
        return FastStepOutcome::Value(yielded);
    }

    data.fast_resume_ready = false;
    finish_generator_non_yield(state_cell, record, outcome.pc, outcome.tag, outcome.end_idx);
    FastStepOutcome::Fallback
}

#[cold]
#[inline(never)]
fn mark_record_mid_segment(
    record: &mut SuspendedActivation,
    exit_pc: usize,
    exit_tag: crate::bytecode::vm::unchecked::SegmentTag,
    end_idx: usize,
) {
    use crate::bytecode::frame_bank::CLEAN_SIMPLE;
    use crate::bytecode::vm::unchecked::SegmentTag;

    let data = &mut *record.0;
    if end_idx == 0 {
        let resume_pc = if matches!(exit_tag, SegmentTag::Miss) {
            exit_pc.saturating_sub(1)
        } else {
            exit_pc
        };
        data.storage.frames[0].pc = resume_pc as u32;
        data.storage.frames[0].resume_pc = std::ptr::null();
    } else {
        let cached_active = data
            .cached_active
            .as_mut()
            .expect("verified cached_active above");
        if (data.storage.frames[0].flags
            & (CLEAN_SIMPLE | crate::bytecode::frame_bank::EXEC_STATIC_ACTIVE))
            == CLEAN_SIMPLE
        {
            data.storage.frames[0].set_aux_or_written(cached_active.local_init_mask as u32);
        } else if (data.storage.frames[0].flags & CLEAN_SIMPLE) == 0
            && let Some(cold) = data.storage.frame_cold_mut(0)
        {
            cold.local_init_mask = cached_active.local_init_mask;
            cold.authoritative_slots = cached_active.authoritative_slots;
            cold.initialized_mutable_slots = cached_active.initialized_mutable_slots;
            cold.realm_binding_slots = cached_active.realm_binding_slots;
            cold.realm_binding_generation = cached_active.realm_binding_generation;
            cold.active_reference_count = cached_active.active_reference_count;
            cold.binding_scope_raw = cached_active.binding_scope_raw;
        }
        if matches!(exit_tag, SegmentTag::Miss)
            && let Some(top) = data.storage.frames.last_mut()
        {
            top.pc = top.pc.saturating_sub(1);
            top.resume_pc = std::ptr::null();
        }
        data.cached_active = None;
    }
    data.suspension = SuspensionKind::ResumedMidSegment;
}

#[cold]
#[inline(never)]
fn finish_generator_non_yield(
    state_cell: &std::cell::RefCell<Option<GeneratorState>>,
    mut record: SuspendedActivation,
    exit_pc: usize,
    exit_tag: crate::bytecode::vm::unchecked::SegmentTag,
    end_idx: usize,
) {
    mark_record_mid_segment(&mut record, exit_pc, exit_tag, end_idx);
    *state_cell.borrow_mut() = Some(GeneratorState::SuspendedYield(record));
}

#[cfg(test)]
mod owner_tests;
