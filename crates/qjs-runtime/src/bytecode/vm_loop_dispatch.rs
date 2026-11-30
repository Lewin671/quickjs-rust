//! Loop-plan dispatch at ordinary backward edges.
//!
//! Two independent accelerators can claim a loop region: the numeric
//! mutation loop and the typed loop. Each is free
//! to decline at run time -- a higher-priority plan that matched an
//! instruction range may still refuse once the loop's values are known -- so
//! the edge consults them in priority order and falls through to a plain jump
//! when none applies.
//!
//! Keeping that decision in its own module separates "which accelerator runs
//! this region" from the interpreter's opcode dispatch, and gives the probe
//! chain one place to be measured.

use super::typed_loop::TypedLoopProgram;
use super::vm::Vm;
use super::vm_numeric_mutation_loop::NumericMutationLoopPlan;

/// The compiled loop accelerators available at one backward edge.
///
/// The caller passes these in rather than the accelerators reading them off
/// `FrameState`, so the slices borrow from whatever bytecode owner the caller
/// holds -- for the interpreter, the activation's stack-local handle
/// (`frame_program.rs`) -- and the frame need not borrow its bytecode.
#[derive(Clone, Copy)]
pub(super) struct LoopPlanView<'a> {
    pub(super) typed: &'a [TypedLoopProgram],
    /// The body's shared plans. A frame that has diverged holds its own
    /// override in `FrameState`, which still wins over this.
    pub(super) shared_numeric_mutation: &'a [NumericMutationLoopPlan],
}

impl<'a> LoopPlanView<'a> {
    /// The accelerators for `bytecode`, compiling each family on first use.
    pub(super) fn for_bytecode(bytecode: &'a super::ir::Bytecode) -> Self {
        Self {
            typed: bytecode
                .typed_loop_programs
                .get_or_init(|| super::typed_loop::compile_all(bytecode)),
            shared_numeric_mutation: bytecode
                .numeric_mutation_loop_plans
                .get_or_init(|| NumericMutationLoopPlan::compile_all(bytecode)),
        }
    }
}

impl<'a, F: crate::bytecode::vm::VmFrame<'a>> Vm<'a, '_, F> {
    /// Frame-local numeric mutation loop plans, materialized from the shared
    /// bytecode plans on first deoptimization. Suppressing or rewriting a plan
    /// must not affect other invocations of the same function, so the frame
    /// takes its own copy exactly when it first needs to diverge.
    pub(super) fn frame_numeric_mutation_loop_plans(
        &mut self,
        shared: &[super::vm_numeric_mutation_loop::NumericMutationLoopPlan],
    ) -> &mut Vec<super::vm_numeric_mutation_loop::NumericMutationLoopPlan> {
        self.current
            .cold_mut()
            .numeric_mutation_loop_plans
            .get_or_insert_with(|| shared.to_vec())
    }

    /// Performs one bytecode jump while preserving the counted-loop
    /// accelerators attached to ordinary backward edges. Returns whether an
    /// accelerator took the loop; a declined edge only moved `ip`.
    pub(super) fn jump_with_loop_plans(
        &mut self,
        plans: LoopPlanView<'_>,
        target: usize,
        backedge: usize,
    ) -> bool {
        if target >= backedge {
            self.ip = target;
            return false;
        }
        if self.runtime.stack_policy.has_interrupt() {
            self.ip = target;
            return false;
        }
        // Count each reason a backward edge never reaches the accelerators,
        // so a declined loop cannot hide outside `loop_backedges`.
        if self.env.scope_cursor().is_some() {
            crate::diagnostics::count!(scope_blocked_loop_edges);
            self.ip = target;
            return false;
        }
        if self.reference_hooks
            && !self
                .bytecode
                .binding_plan
                .references
                .can_skip_range(target, backedge, &self.env)
        {
            crate::diagnostics::count!(reference_blocked_loop_edges);
            #[cfg(feature = "perf-counters")]
            if std::env::var_os("QJS_TL_TRACE").is_some() {
                eprintln!("TLBLOCK references region {target}..{backedge}");
            }
            self.ip = target;
            return false;
        }
        crate::diagnostics::count!(loop_backedges);
        let claimed = if super::vm_numeric_mutation_loop::try_run_numeric_mutation_loop(
            self, plans, target, backedge,
        ) {
            Some("numeric-mutation")
        } else if super::typed_loop::try_run_typed_loop(self, plans, target, backedge) {
            Some("typed")
        } else {
            None
        };
        // With the typed-loop trace on, name the accelerator that claimed
        // the edge (the typed tier also reports its own `TLRUN`).
        #[cfg(feature = "perf-counters")]
        if let Some(kind) = claimed
            && std::env::var_os("QJS_TL_TRACE").is_some()
        {
            eprintln!("TLCLAIM {kind} region {target}..{backedge}");
        }
        if claimed.is_some() {
            crate::diagnostics::count!(loop_plan_entries);
            return true;
        }
        // Reaching here means both accelerators were consulted and both
        // declined, so the whole probe chain was overhead on this edge.
        crate::diagnostics::count!(declined_loop_plan_edges);
        // With the typed-loop trace on, name the edge: a histogram of these
        // lines weights each region that runs interpreted by its iterations.
        #[cfg(feature = "perf-counters")]
        if std::env::var_os("QJS_TL_TRACE").is_some() {
            eprintln!("TLEDGE region {target}..{backedge}");
        }
        self.ip = target;
        false
    }
}
