//! Out-of-line fast-segment register bytecode dispatch loop (`run_frame_dispatch`).
//!
//! Invariant: runs inside [`super::unchecked::enter_fast_segment`], keeping all
//! raw-pointer invariants behind the branded safe API of `vm::unchecked` while
//! executing hot zero-call/low-arity opcodes and in-dispatch JS-to-JS calls and
//! returns in local SSA registers (`regs`, `pc`, `frame`, `active_ref`),
//! routing secondary Phase-1 ops through 3-GPR out-of-line helpers and rare or
//! re-entrant misses to Phase 2 (`COLD_TABLE`) with zero stack-argument pushes.

use super::*;
use crate::bytecode::frame_bank;
use crate::bytecode::reg_code::{
    BIN_STATIC_IMM, FLAG_BIN_CONST_STATIC, FLAG_CMP_CONST_STATIC, FLAG_CMP_LHS_LOCAL,
    FLAG_CMP_RHS_LOCAL, FLAG_SRC_STATIC, FLAG_STORE_CONST_ASSIGN,
};

pub(super) struct DispatchSegment<const SLOW: bool>;

/// Executes one fast (`SLOW = false`) dispatch segment directly on a suspended
/// generator's own `FrameStorage`, without exposing `FastSegmentRunner` or
/// `vm::unchecked`'s branded types outside `bytecode::vm`.
#[inline(always)]
pub(in crate::bytecode) fn run_fast_generator_segment(
    storage: &mut frame_bank::FrameStorage,
    active: &mut ActiveFrameCache,
    root_env: &crate::context::ActivationContext,
    warm_fast_frame: bool,
) -> Option<unchecked::SegmentOutcome> {
    unchecked::resume_fast_generator_segment(
        storage,
        active,
        root_env,
        warm_fast_frame,
        DispatchSegment::<false>,
    )
}

impl<'r, 'c, const SLOW: bool> unchecked::FastSegmentRunner<'r, 'c> for DispatchSegment<SLOW> {
    type Output = (usize, unchecked::SegmentTag, RegInst, usize);

    #[cfg_attr(debug_assertions, inline(never))]
    #[cfg_attr(not(debug_assertions), inline(always))]
    fn run<'s>(
        self,
        ctx: &unchecked::ExecCtx<'c>,
        mut frame: unchecked::ExecFrameRef<'s, 'c>,
        regs: unchecked::RegWindow<'s, 'r>,
        entry_active: unchecked::ActiveRef<'s, 'c>,
        pc: Pc<'s>,
    ) -> (usize, unchecked::SegmentTag, RegInst, usize) {
        let exit = run_frame_dispatch::<SLOW>(ctx, &mut frame, regs, entry_active, pc);
        let code = frame.code_ref();
        let end_idx = ctx.frame_index(frame);
        match exit {
            unchecked::SegmentExit::Interrupt(target) => (
                code.pc_index(target),
                unchecked::SegmentTag::Interrupt,
                RegInst::new(RegOp::Unreachable),
                end_idx,
            ),
            unchecked::SegmentExit::Miss(after) => (
                code.after_pc_index(after),
                unchecked::SegmentTag::Miss,
                code.inst_copy_prev(after),
                end_idx,
            ),
        }
    }
}

#[inline(always)]
fn apply_frame_switch<'s, 'r, 'c>(
    nf: unchecked::ExecFrameRef<'s, 'c>,
    frame: &mut unchecked::ExecFrameRef<'s, 'c>,
    regs: &mut unchecked::RegWindow<'s, 'r>,
    active_ref: &mut unchecked::ActiveRef<'s, 'c>,
    pc: &mut Pc<'s>,
    #[cfg(debug_assertions)] authority_at_entry: &mut u128,
) {
    *frame = nf;
    frame.apply_regs(regs);
    *active_ref = frame.active_ref();
    *pc = frame.resume_pc();
    #[cfg(debug_assertions)]
    {
        *authority_at_entry = active_ref.get().authoritative_slots;
    }
}

/// Out-of-line fast-segment bytecode dispatch loop (`'inner`).
///
/// Runs the entire in-dispatch JS-to-JS call/return chain directly on unified
/// `ExecFrame`s in `storage.frames`, keeping loop-carried `pc`, `regs_ptr`,
/// `active_ref`, and `frame` in callee-saved registers with zero stack-argument
/// pushes on x86_64.
#[inline(never)]
fn run_frame_dispatch<'s, 'r, 'c, const SLOW: bool>(
    ctx: &unchecked::ExecCtx<'c>,
    frame_out: &mut unchecked::ExecFrameRef<'s, 'c>,
    mut regs: unchecked::RegWindow<'s, 'r>,
    mut active_ref: unchecked::ActiveRef<'s, 'c>,
    mut pc: Pc<'s>,
) -> unchecked::SegmentExit<'s> {
    let mut frame = *frame_out;
    #[cfg(debug_assertions)]
    let mut authority_at_entry = active_ref.get().authoritative_slots;
    'frame: loop {
        let domain = frame.domain();
        let next_frame: unchecked::ExecFrameRef<'_, '_> = 'switch_frame: {
            'dispatch: loop {
                unchecked::pin_dispatch_regs(&regs, &active_ref);
                let active = active_ref.get();
                #[cfg(debug_assertions)]
                {
                    let code = frame.code_ref();
                    inline_data::verify_dispatch_interval_inner::<SLOW>(
                        active,
                        frame.header_flags(),
                        frame.bytecode(),
                        authority_at_entry,
                        code.pc_index(pc),
                        code.as_slice(),
                    );
                }
                #[cfg(feature = "perf-counters")]
                crate::diagnostics::update(|c| c.executed_ops += 1);

                let fetched = pc.fetch(
                    #[cfg(debug_assertions)]
                    frame.code_ref(),
                );
                let target: Pc<'_> = 'branch: {
                    let step: unchecked::PcStep<'_> = 'seq: {
                        let (cmp_left, cmp_right, cmp_flags, cmp_dst, cmp_inst): (
                            f64,
                            f64,
                            u8,
                            Reg<'_>,
                            unchecked::CmpJumpInst<'_, '_>,
                        ) = 'num_cmp: {
                            let (num_left, num_right, num_op, num_dst, num_assign_dst, num_inst): (
                                f64,
                                f64,
                                u8,
                                Reg<'_>,
                                bool,
                                unchecked::NonTermInst<'_, '_>,
                            ) = 'num_bin: {
                                match fetched.op() {
                                    RegOp::BindingBoundary if SLOW => {
                                        let inst =
                                            fetched.narrow::<{ RegOp::BindingBoundary as u8 }>();
                                        crate::diagnostics::count!(binding_boundary_events);
                                        crate::diagnostics::count!(dispatched_general_ops);
                                        if inline_data::try_elide_binding_boundary(
                                            frame,
                                            inst.raw(),
                                        ) {
                                            break 'seq inst.step();
                                        }
                                        break 'dispatch;
                                    }
                                    RegOp::LoadConst => {
                                        let inst = fetched.narrow::<{ RegOp::LoadConst as u8 }>();
                                        crate::diagnostics::count!(dispatched_load_const_ops);
                                        frame_bank::copy_value_into_slot(
                                            regs.get_mut(inst.reg_a()),
                                            frame.tables().const_at(inst.const_imm()),
                                        );
                                        break 'seq inst.step();
                                    }
                                    RegOp::Dup => {
                                        let inst = fetched.narrow::<{ RegOp::Dup as u8 }>();
                                        crate::diagnostics::count!(dispatched_stack_ops);
                                        regs.copy_slot(inst.reg_a(), inst.reg_b());
                                        break 'seq inst.step();
                                    }
                                    RegOp::ClearReg => {
                                        let inst = fetched.narrow::<{ RegOp::ClearReg as u8 }>();
                                        crate::diagnostics::count!(dispatched_stack_ops);
                                        frame_bank::clear_slot(regs.get_mut(inst.reg_a()));
                                        break 'seq inst.step();
                                    }
                                    RegOp::LoadLocal => {
                                        let inst = fetched.narrow::<{ RegOp::LoadLocal as u8 }>();
                                        crate::diagnostics::count!(dispatched_local_binding_ops);
                                        crate::diagnostics::count!(dispatched_load_local_ops);
                                        if inline_data::try_private_load::<SLOW>(
                                            &mut regs, frame, active, inst,
                                        ) {
                                            break 'seq inst.step();
                                        }
                                        break 'dispatch;
                                    }
                                    RegOp::LoadLocalOrUndefined => {
                                        let inst = fetched
                                            .narrow::<{ RegOp::LoadLocalOrUndefined as u8 }>();
                                        crate::diagnostics::count!(dispatched_local_binding_ops);
                                        crate::diagnostics::count!(dispatched_load_local_ops);
                                        if inline_data::try_load_local_or_undefined(
                                            regs.reborrow(),
                                            frame,
                                            inst.as_non_term(),
                                        ) {
                                            break 'seq inst.step();
                                        }
                                        break 'dispatch;
                                    }
                                    RegOp::ClearLocal => {
                                        let inst = fetched.narrow::<{ RegOp::ClearLocal as u8 }>();
                                        crate::diagnostics::count!(dispatched_general_ops);
                                        if inline_data::try_fast_clear_local(
                                            regs.reborrow(),
                                            frame,
                                            inst.as_non_term(),
                                        ) {
                                            break 'seq inst.step();
                                        }
                                        break 'dispatch;
                                    }
                                    RegOp::NewFunction => {
                                        let inst = fetched.narrow::<{ RegOp::NewFunction as u8 }>();
                                        crate::diagnostics::count!(dispatched_general_ops);
                                        if frame_meta::try_fast_new_function(
                                            regs.reborrow(),
                                            frame,
                                            inst.as_non_term(),
                                        ) {
                                            break 'seq inst.step();
                                        }
                                        break 'dispatch;
                                    }
                                    RegOp::StoreLocal | RegOp::AssignLocal => {
                                        let inst = fetched.narrow_store_or_assign();
                                        crate::diagnostics::count!(dispatched_local_binding_ops);
                                        if inst.assign() {
                                            crate::diagnostics::count!(dispatched_assign_local_ops);
                                        } else {
                                            crate::diagnostics::count!(dispatched_store_local_ops);
                                        }
                                        if inline_data::try_private_store::<SLOW>(
                                            &mut regs, frame, active_ref, inst,
                                        ) {
                                            break 'seq inst.step();
                                        }
                                        break 'dispatch;
                                    }
                                    RegOp::StoreConstLocal => {
                                        let inst =
                                            fetched.narrow::<{ RegOp::StoreConstLocal as u8 }>();
                                        crate::diagnostics::count!(dispatched_local_binding_ops);
                                        if (inst.flags() & FLAG_STORE_CONST_ASSIGN) != 0 {
                                            crate::diagnostics::count!(dispatched_assign_local_ops);
                                        } else {
                                            crate::diagnostics::count!(dispatched_store_local_ops);
                                        }
                                        if inline_data::try_store_const_local::<SLOW>(
                                            &mut regs, frame, active_ref, inst,
                                        ) {
                                            break 'seq inst.step();
                                        }
                                        break 'dispatch;
                                    }
                                    RegOp::LoadThis => {
                                        let inst = fetched.narrow::<{ RegOp::LoadThis as u8 }>();
                                        crate::diagnostics::count!(dispatched_global_binding_ops);
                                        if (frame.header_flags()
                                            & (DIRECT_EVAL_WITH_STACK
                                                | frame_bank::PROMOTED_GLOBALS))
                                            == 0
                                            && let Some(receiver) =
                                                frame.meta().initialized_receiver()
                                        {
                                            frame_bank::copy_value_into_slot(
                                                regs.get_mut(inst.reg_a()),
                                                receiver,
                                            );
                                            break 'seq inst.step();
                                        }
                                        break 'dispatch;
                                    }
                                    RegOp::LoadGlobal
                                    | RegOp::StoreGlobalStrict
                                    | RegOp::StoreGlobalSloppy
                                    | RegOp::StoreLocalOrGlobalSloppy
                                    | RegOp::UpdateGlobal
                                    | RegOp::BinaryGlobal => {
                                        let inst = fetched.narrow_global_op();
                                        let raw = inst.raw();
                                        if raw.op == RegOp::BinaryGlobal {
                                            crate::diagnostics::count!(dispatched_numeric_ops);
                                        } else {
                                            crate::diagnostics::count!(
                                                dispatched_global_binding_ops
                                            );
                                            if raw.op == RegOp::UpdateGlobal {
                                                crate::diagnostics::count!(dispatched_numeric_ops);
                                            }
                                        }
                                        if inline_data::try_fast_global_op(
                                            regs.reborrow(),
                                            frame,
                                            inst,
                                        ) {
                                            break 'seq inst.step();
                                        }
                                        break 'dispatch;
                                    }
                                    RegOp::GetPropNamed | RegOp::GetThisPropNamed => {
                                        let inst = fetched.narrow_get_named();
                                        crate::diagnostics::count!(dispatched_named_property_ops);
                                        crate::diagnostics::count!(named_property_reads);
                                        let tables = frame.tables();
                                        let site =
                                            tables.named_get_site_at(inst.named_get_site_imm());
                                        if inline_props::try_fast_get_named_op::<SLOW>(
                                            &mut regs,
                                            &tables,
                                            active,
                                            frame.meta(),
                                            domain,
                                            inst,
                                            site,
                                        ) {
                                            break 'seq inst.step();
                                        }
                                        break 'dispatch;
                                    }
                                    RegOp::GetMethodNamed => {
                                        let inst =
                                            fetched.narrow::<{ RegOp::GetMethodNamed as u8 }>();
                                        crate::diagnostics::count!(dispatched_named_property_ops);
                                        crate::diagnostics::count!(named_property_reads);
                                        if inline_props::try_fast_get_method_named(
                                            regs.reborrow(),
                                            frame,
                                            inst,
                                        ) {
                                            break 'seq inst.step();
                                        }
                                        break 'dispatch;
                                    }
                                    RegOp::GetThisMethodNamed => {
                                        let inst =
                                            fetched.narrow::<{ RegOp::GetThisMethodNamed as u8 }>();
                                        crate::diagnostics::count!(dispatched_named_property_ops);
                                        crate::diagnostics::count!(named_property_reads);
                                        if inline_props::try_fast_get_this_method_named(
                                            regs.reborrow(),
                                            frame,
                                            inst,
                                        ) {
                                            break 'seq inst.step();
                                        }
                                        break 'dispatch;
                                    }
                                    RegOp::SetPropNamed => {
                                        let inst =
                                            fetched.narrow::<{ RegOp::SetPropNamed as u8 }>();
                                        crate::diagnostics::count!(dispatched_named_property_ops);
                                        crate::diagnostics::count!(named_property_writes);
                                        if inline_props::try_fast_set_named::<SLOW>(
                                            regs.reborrow(),
                                            frame,
                                            inst,
                                        ) {
                                            break 'seq inst.step();
                                        }
                                        break 'dispatch;
                                    }
                                    RegOp::SetPropIndex => {
                                        let inst =
                                            fetched.narrow::<{ RegOp::SetPropIndex as u8 }>();
                                        crate::diagnostics::count!(
                                            dispatched_computed_property_ops
                                        );
                                        crate::diagnostics::count!(computed_property_writes);
                                        if inline_props::try_fast_set_index(
                                            regs.reborrow(),
                                            frame,
                                            inst,
                                        ) {
                                            break 'seq inst.step();
                                        }
                                        break 'dispatch;
                                    }
                                    RegOp::GetPropIndex => {
                                        let inst =
                                            fetched.narrow::<{ RegOp::GetPropIndex as u8 }>();
                                        crate::diagnostics::count!(
                                            dispatched_computed_property_ops
                                        );
                                        crate::diagnostics::count!(computed_property_reads);
                                        if inline_props::try_fast_get_index::<SLOW>(
                                            &mut regs, active, inst,
                                        ) {
                                            break 'seq inst.step();
                                        }
                                        break 'dispatch;
                                    }
                                    RegOp::GetProp => {
                                        let inst = fetched.narrow::<{ RegOp::GetProp as u8 }>();
                                        crate::diagnostics::count!(
                                            dispatched_computed_property_ops
                                        );
                                        crate::diagnostics::count!(computed_property_reads);
                                        if inline_props::try_fast_get_prop_dense_hot::<SLOW>(
                                            &mut regs, active, inst,
                                        ) || inline_props::try_fast_get_prop::<SLOW>(
                                            regs.reborrow(),
                                            frame,
                                            inst,
                                        ) {
                                            break 'seq inst.step();
                                        }
                                        break 'dispatch;
                                    }
                                    RegOp::SetProp => {
                                        let inst = fetched.narrow::<{ RegOp::SetProp as u8 }>();
                                        crate::diagnostics::count!(
                                            dispatched_computed_property_ops
                                        );
                                        crate::diagnostics::count!(computed_property_writes);
                                        if inline_props::try_fast_set_prop_dense_hot::<SLOW>(
                                            &mut regs, active, inst,
                                        ) || inline_props::try_fast_set_prop::<SLOW>(
                                            regs.reborrow(),
                                            frame,
                                            inst,
                                        ) {
                                            break 'seq inst.step();
                                        }
                                        break 'dispatch;
                                    }
                                    RegOp::ToPropertyKeyForAccess => {
                                        let inst = fetched
                                            .narrow::<{ RegOp::ToPropertyKeyForAccess as u8 }>();
                                        crate::diagnostics::count!(
                                            dispatched_computed_property_ops
                                        );
                                        if inline_data::try_fast_to_property_key_for_access(
                                            &mut regs, active, inst,
                                        ) {
                                            break 'seq inst.step();
                                        }
                                        break 'dispatch;
                                    }
                                    RegOp::Call => {
                                        let inst = fetched.narrow::<{ RegOp::Call as u8 }>();
                                        crate::diagnostics::count!(dispatched_call_construct_ops);
                                        match regs.classify_callee(inst.reg_b()) {
                                            unchecked::CalleeCheck::Native
                                                if inline_data::try_fast_native_call(
                                                    regs.reborrow(),
                                                    frame,
                                                    inst.as_non_term(),
                                                ) =>
                                            {
                                                break 'seq inst.step();
                                            }
                                            unchecked::CalleeCheck::Js if !SLOW => {
                                                if let Some(nf) =
                                                    ctx.try_fast_call(frame, pc.after_pc(), inst)
                                                {
                                                    break 'switch_frame nf;
                                                }
                                                crate::diagnostics::count!(
                                                    in_dispatch_fast_call_fallbacks
                                                );
                                            }
                                            _ => {}
                                        }
                                        break 'dispatch;
                                    }
                                    RegOp::CallLocal => {
                                        crate::diagnostics::count!(dispatched_call_construct_ops);
                                        if !SLOW {
                                            let inst =
                                                fetched.narrow::<{ RegOp::CallLocal as u8 }>();
                                            if let Some(nf) =
                                                ctx.try_fast_call_local(frame, pc.after_pc(), inst)
                                            {
                                                break 'switch_frame nf;
                                            }
                                            crate::diagnostics::count!(
                                                in_dispatch_fast_call_fallbacks
                                            );
                                        }
                                        break 'dispatch;
                                    }
                                    RegOp::CallGlobal => {
                                        crate::diagnostics::count!(dispatched_call_construct_ops);
                                        if !SLOW {
                                            let inst =
                                                fetched.narrow::<{ RegOp::CallGlobal as u8 }>();
                                            if let Some(nf) =
                                                ctx.try_fast_call_global(frame, pc.after_pc(), inst)
                                            {
                                                break 'switch_frame nf;
                                            }
                                            crate::diagnostics::count!(
                                                in_dispatch_fast_call_fallbacks
                                            );
                                        }
                                        break 'dispatch;
                                    }
                                    RegOp::New => {
                                        crate::diagnostics::count!(dispatched_call_construct_ops);
                                        if !SLOW {
                                            let inst = fetched.narrow::<{ RegOp::New as u8 }>();
                                            if let Some(nf) =
                                                ctx.try_fast_new(frame, pc.after_pc(), inst)
                                            {
                                                break 'switch_frame nf;
                                            }
                                            crate::diagnostics::count!(
                                                in_dispatch_fast_call_fallbacks
                                            );
                                        }
                                        break 'dispatch;
                                    }
                                    RegOp::CallResolved => {
                                        let inst =
                                            fetched.narrow::<{ RegOp::CallResolved as u8 }>();
                                        crate::diagnostics::count!(dispatched_call_construct_ops);
                                        match regs.classify_callee(inst.callee_reg()) {
                                            unchecked::CalleeCheck::Native
                                                if inline_data::try_fast_native_call(
                                                    regs.reborrow(),
                                                    frame,
                                                    inst.as_non_term(),
                                                ) =>
                                            {
                                                break 'seq inst.step();
                                            }
                                            unchecked::CalleeCheck::Js if !SLOW => {
                                                if let Some(nf) = ctx.try_fast_call_resolved(
                                                    frame,
                                                    pc.after_pc(),
                                                    inst,
                                                ) {
                                                    break 'switch_frame nf;
                                                }
                                                crate::diagnostics::count!(
                                                    in_dispatch_fast_call_fallbacks
                                                );
                                            }
                                            _ => {}
                                        }
                                        break 'dispatch;
                                    }
                                    RegOp::CallResolvedGuardedMathUnary => {
                                        let inst = fetched.narrow::<{
                                            RegOp::CallResolvedGuardedMathUnary as u8
                                        }>();
                                        crate::diagnostics::count!(dispatched_call_construct_ops);
                                        if inline_data::try_guarded_math_unary(
                                            regs.reborrow(),
                                            frame,
                                            inst,
                                        ) {
                                            break 'seq inst.step();
                                        }
                                        break 'dispatch;
                                    }
                                    RegOp::Unary => {
                                        let inst = fetched.narrow::<{ RegOp::Unary as u8 }>();
                                        crate::diagnostics::count!(dispatched_numeric_ops);
                                        if inline_data::try_number_unary::<SLOW>(
                                            &mut regs, frame, active, inst,
                                        ) {
                                            break 'seq inst.step();
                                        }
                                        break 'dispatch;
                                    }
                                    RegOp::ToNumeric => {
                                        let inst = fetched.narrow::<{ RegOp::ToNumeric as u8 }>();
                                        crate::diagnostics::count!(dispatched_numeric_ops);
                                        let dst = inst.reg_a();
                                        let src = inst.reg_b();
                                        if let Some(number) = regs.get(src).as_number() {
                                            if dst != src {
                                                frame_bank::store_number_slot(
                                                    regs.get_mut(dst),
                                                    number,
                                                );
                                            }
                                            break 'seq inst.step();
                                        }
                                        break 'dispatch;
                                    }
                                    RegOp::Update => {
                                        let inst = fetched.narrow::<{ RegOp::Update as u8 }>();
                                        crate::diagnostics::count!(dispatched_numeric_ops);
                                        let op = decode_update_op(inst.flags());
                                        if let Some(number) = regs.get(inst.reg_b()).as_number() {
                                            let next = match op {
                                                qjs_ast::UpdateOp::Increment => number + 1.0,
                                                qjs_ast::UpdateOp::Decrement => number - 1.0,
                                            };
                                            frame_bank::store_number_slot(
                                                regs.get_mut(inst.reg_a()),
                                                next,
                                            );
                                            break 'seq inst.step();
                                        }
                                        break 'dispatch;
                                    }
                                    RegOp::UpdateLocal => {
                                        let inst = fetched.narrow::<{ RegOp::UpdateLocal as u8 }>();
                                        crate::diagnostics::count!(dispatched_numeric_ops);
                                        if inline_data::try_update_local_number::<SLOW>(
                                            &mut regs, active, inst,
                                        ) {
                                            break 'seq inst.step();
                                        }
                                        break 'dispatch;
                                    }
                                    RegOp::Add => {
                                        let inst = fetched.narrow::<{ RegOp::Add as u8 }>();
                                        crate::diagnostics::count!(dispatched_numeric_ops);
                                        if inline_specialized::try_add::<SLOW>(
                                            &mut regs, frame, active, inst,
                                        ) {
                                            break 'seq inst.step();
                                        }
                                        break 'dispatch;
                                    }
                                    RegOp::Sub => {
                                        let inst = fetched.narrow::<{ RegOp::Sub as u8 }>();
                                        crate::diagnostics::count!(dispatched_numeric_ops);
                                        if inline_specialized::try_sub::<SLOW>(
                                            &mut regs, frame, active, inst,
                                        ) {
                                            break 'seq inst.step();
                                        }
                                        break 'dispatch;
                                    }
                                    RegOp::Mul => {
                                        let inst = fetched.narrow::<{ RegOp::Mul as u8 }>();
                                        crate::diagnostics::count!(dispatched_numeric_ops);
                                        if inline_specialized::try_mul::<SLOW>(
                                            &mut regs, frame, active, inst,
                                        ) {
                                            break 'seq inst.step();
                                        }
                                        break 'dispatch;
                                    }
                                    RegOp::AddConst => {
                                        let inst = fetched.narrow::<{ RegOp::AddConst as u8 }>();
                                        crate::diagnostics::count!(dispatched_numeric_ops);
                                        let tables = frame.tables();
                                        if inline_specialized::try_add_const::<SLOW>(
                                            &mut regs, &tables, frame, active, inst,
                                        ) {
                                            break 'seq inst.step();
                                        }
                                        break 'dispatch;
                                    }
                                    RegOp::StrictEqConst => {
                                        let inst =
                                            fetched.narrow::<{ RegOp::StrictEqConst as u8 }>();
                                        crate::diagnostics::count!(dispatched_numeric_ops);
                                        let tables = frame.tables();
                                        if inline_specialized::try_strict_eq_const::<SLOW>(
                                            &mut regs, &tables, frame, active, inst,
                                        ) {
                                            break 'seq inst.step();
                                        }
                                        break 'dispatch;
                                    }
                                    RegOp::Binary => {
                                        let inst = fetched.narrow::<{ RegOp::Binary as u8 }>();
                                        crate::diagnostics::count!(dispatched_numeric_ops);
                                        let flags = inst.flags();
                                        let assign_dst = (flags & FLAG_BIN_ASSIGN_DST) != 0;
                                        let dst = inst.reg_a();
                                        let lhs = inst.reg_b();
                                        let rhs = inst.reg_c();
                                        let fast_ok = if !SLOW
                                            && inst.imm_usize() == BIN_STATIC_IMM as usize
                                        {
                                            #[cfg(debug_assertions)]
                                            {
                                                active.debug_assert_segment_authority_intact();
                                                if (flags & FLAG_BIN_LHS_LOCAL) != 0 {
                                                    debug_assert!(
                                                        active.debug_fast_read_slot(lhs.idx())
                                                    );
                                                }
                                                if (flags & FLAG_BIN_RHS_LOCAL) != 0 {
                                                    debug_assert!(
                                                        active.debug_fast_read_slot(rhs.idx())
                                                    );
                                                }
                                                if assign_dst {
                                                    debug_assert!(
                                                        active.debug_fast_assign_slot(dst.idx())
                                                    );
                                                }
                                            }
                                            true
                                        } else {
                                            cold_if_fast::<SLOW>();
                                            active.fast_read_opt_two_hot(
                                                lhs.idx(),
                                                (flags & FLAG_BIN_LHS_LOCAL) != 0,
                                                rhs.idx(),
                                                (flags & FLAG_BIN_RHS_LOCAL) != 0,
                                            ) && (!assign_dst
                                                || active.fast_assign_slot_hot(dst.idx()))
                                        };
                                        if fast_ok
                                            && let (Some(left), Some(right)) = (
                                                regs.get(lhs).as_number(),
                                                regs.get(rhs).as_number(),
                                            )
                                        {
                                            break 'num_bin (
                                                left,
                                                right,
                                                flags & FLAG_BIN_OP_MASK,
                                                dst,
                                                assign_dst,
                                                inst.as_non_term(),
                                            );
                                        }
                                        if inline_data::try_binary_miss(
                                            regs.reborrow(),
                                            frame,
                                            inst.as_non_term(),
                                        ) {
                                            break 'seq inst.step();
                                        }
                                        break 'dispatch;
                                    }
                                    RegOp::BinaryConst => {
                                        let inst = fetched.narrow::<{ RegOp::BinaryConst as u8 }>();
                                        crate::diagnostics::count!(dispatched_numeric_ops);
                                        let flags = inst.flags();
                                        let assign_dst = (flags & FLAG_BIN_ASSIGN_DST) != 0;
                                        let dst = inst.reg_a();
                                        let lhs = inst.reg_b();
                                        let const_idx = inst.const_c();
                                        let fast_ok = if !SLOW
                                            && (flags & FLAG_BIN_CONST_STATIC) != 0
                                        {
                                            #[cfg(debug_assertions)]
                                            {
                                                active.debug_assert_segment_authority_intact();
                                                if (flags & FLAG_BIN_LHS_LOCAL) != 0 {
                                                    debug_assert!(
                                                        active.debug_fast_read_slot(lhs.idx())
                                                    );
                                                }
                                                if assign_dst {
                                                    debug_assert!(
                                                        active.debug_fast_assign_slot(dst.idx())
                                                    );
                                                }
                                            }
                                            true
                                        } else {
                                            cold_if_fast::<SLOW>();
                                            ((flags & FLAG_BIN_LHS_LOCAL) == 0
                                                || active.fast_read_slot_hot(lhs.idx()))
                                                && (!assign_dst
                                                    || active.fast_assign_slot_hot(dst.idx()))
                                        };
                                        if fast_ok
                                            && let (Some(left), Some(right)) = (
                                                regs.get(lhs).as_number(),
                                                frame.tables().const_at(const_idx).as_number(),
                                            )
                                        {
                                            break 'num_bin (
                                                left,
                                                right,
                                                flags & FLAG_BIN_OP_MASK,
                                                dst,
                                                assign_dst,
                                                inst.as_non_term(),
                                            );
                                        }
                                        if inline_data::try_binary_const_miss(
                                            regs.reborrow(),
                                            frame,
                                            inst.as_non_term(),
                                        ) {
                                            break 'seq inst.step();
                                        }
                                        break 'dispatch;
                                    }
                                    RegOp::CmpLtJumpFalse => {
                                        let inst =
                                            fetched.narrow::<{ RegOp::CmpLtJumpFalse as u8 }>();
                                        crate::diagnostics::count!(dispatched_branch_return_ops);
                                        if let Some(cond) =
                                            inline_specialized::try_cmp_lt_jump_false::<SLOW>(
                                                &mut regs, frame, active, inst,
                                            )
                                        {
                                            if !cond {
                                                break 'branch inst.jump_target(frame.code_ref());
                                            }
                                            break 'seq inst.step();
                                        }
                                        break 'dispatch;
                                    }
                                    RegOp::CmpConstStrictEqJumpFalse => {
                                        let inst = fetched
                                            .narrow::<{ RegOp::CmpConstStrictEqJumpFalse as u8 }>();
                                        crate::diagnostics::count!(dispatched_branch_return_ops);
                                        let tables = frame.tables();
                                        if let Some(cond) =
                                            inline_specialized::try_cmp_const_strict_eq_jump_false::<
                                                SLOW,
                                            >(
                                                &mut regs, &tables, frame, active, inst
                                            )
                                        {
                                            if !cond {
                                                break 'branch inst.jump_target(frame.code_ref());
                                            }
                                            break 'seq inst.step();
                                        }
                                        break 'dispatch;
                                    }
                                    RegOp::CompareJumpFalse => {
                                        let inst =
                                            fetched.narrow::<{ RegOp::CompareJumpFalse as u8 }>();
                                        crate::diagnostics::count!(dispatched_branch_return_ops);
                                        let flags = inst.flags();
                                        let lhs = inst.reg_b();
                                        let rhs = inst.reg_c();
                                        let fast_ok = active.fast_read_opt_two_hot(
                                            lhs.idx(),
                                            (flags & FLAG_CMP_LHS_LOCAL) != 0,
                                            rhs.idx(),
                                            (flags & FLAG_CMP_RHS_LOCAL) != 0,
                                        );
                                        if fast_ok
                                            && let (Some(l), Some(r)) = (
                                                regs.get(lhs).as_number(),
                                                regs.get(rhs).as_number(),
                                            )
                                        {
                                            break 'num_cmp (
                                                l,
                                                r,
                                                flags,
                                                inst.reg_a(),
                                                inst.as_cmp_jump(),
                                            );
                                        }
                                        if let Some(cond) =
                                            inline_data::try_compare_jump_false_general(
                                                regs.reborrow(),
                                                frame,
                                                inst.as_non_term(),
                                            )
                                        {
                                            if !cond {
                                                break 'branch inst.jump_target(frame.code_ref());
                                            }
                                            break 'seq inst.step();
                                        }
                                        break 'dispatch;
                                    }
                                    RegOp::CompareConstJumpFalse => {
                                        let inst = fetched
                                            .narrow::<{ RegOp::CompareConstJumpFalse as u8 }>();
                                        crate::diagnostics::count!(dispatched_branch_return_ops);
                                        let flags = inst.flags();
                                        let lhs = inst.reg_b();
                                        let fast_ok =
                                            if !SLOW && (flags & FLAG_CMP_CONST_STATIC) != 0 {
                                                #[cfg(debug_assertions)]
                                                {
                                                    active.debug_assert_segment_authority_intact();
                                                    if (flags & FLAG_CMP_LHS_LOCAL) != 0 {
                                                        debug_assert!(
                                                            active.debug_fast_read_slot(lhs.idx())
                                                        );
                                                    }
                                                }
                                                true
                                            } else {
                                                cold_if_fast::<SLOW>();
                                                (flags & FLAG_CMP_LHS_LOCAL) == 0
                                                    || active.fast_read_slot_hot(lhs.idx())
                                            };
                                        if fast_ok
                                            && let (Some(l), Some(r)) = (
                                                regs.get(lhs).as_number(),
                                                frame.tables().const_at(inst.const_c()).as_number(),
                                            )
                                        {
                                            break 'num_cmp (
                                                l,
                                                r,
                                                flags,
                                                inst.reg_a(),
                                                inst.as_cmp_jump(),
                                            );
                                        }
                                        if let Some(cond) =
                                            inline_data::try_compare_const_jump_false_general(
                                                regs.reborrow(),
                                                frame,
                                                inst.as_non_term(),
                                            )
                                        {
                                            if !cond {
                                                break 'branch inst.jump_target(frame.code_ref());
                                            }
                                            break 'seq inst.step();
                                        }
                                        break 'dispatch;
                                    }
                                    RegOp::CompareGlobalConstJumpFalse => {
                                        let inst = fetched
                                            .narrow::<{ RegOp::CompareGlobalConstJumpFalse as u8 }>(
                                            );
                                        crate::diagnostics::count!(dispatched_branch_return_ops);
                                        if let Some(cond) =
                                            inline_data::try_compare_global_const_jump_false(
                                                regs.reborrow(),
                                                frame,
                                                inst,
                                            )
                                        {
                                            if !cond {
                                                break 'branch inst.jump_target(frame.code_ref());
                                            }
                                            break 'seq inst.step();
                                        }
                                        break 'dispatch;
                                    }
                                    RegOp::Jump => {
                                        let inst = fetched.narrow::<{ RegOp::Jump as u8 }>();
                                        crate::diagnostics::count!(dispatched_branch_return_ops);
                                        break 'branch inst.jump_target(frame.code_ref());
                                    }
                                    RegOp::JumpIfFalse => {
                                        let inst = fetched.narrow::<{ RegOp::JumpIfFalse as u8 }>();
                                        crate::diagnostics::count!(dispatched_branch_return_ops);
                                        let src = inst.reg_a();
                                        let flags = inst.flags();
                                        let take = if !SLOW && (flags & FLAG_SRC_STATIC) != 0 {
                                            debug_assert!(active.debug_fast_read_slot(src.idx()));
                                            !is_truthy(regs.get(src))
                                        } else if (flags & FLAG_SRC_LOCAL) != 0
                                            && !active.fast_read_slot_hot(src.idx())
                                        {
                                            cold_if_fast::<SLOW>();
                                            let Some(t) = inline_data::try_jump_cond_slow(
                                                regs.reborrow(),
                                                frame,
                                                inst.as_non_term(),
                                            ) else {
                                                break 'dispatch;
                                            };
                                            t
                                        } else {
                                            !is_truthy(regs.get(src))
                                        };
                                        if take {
                                            break 'branch inst.jump_target(frame.code_ref());
                                        }
                                        break 'seq inst.step();
                                    }
                                    RegOp::JumpIfTrue => {
                                        let inst = fetched.narrow::<{ RegOp::JumpIfTrue as u8 }>();
                                        crate::diagnostics::count!(dispatched_branch_return_ops);
                                        let src = inst.reg_a();
                                        let flags = inst.flags();
                                        let take = if !SLOW && (flags & FLAG_SRC_STATIC) != 0 {
                                            debug_assert!(active.debug_fast_read_slot(src.idx()));
                                            is_truthy(regs.get(src))
                                        } else if (flags & FLAG_SRC_LOCAL) != 0
                                            && !active.fast_read_slot_hot(src.idx())
                                        {
                                            cold_if_fast::<SLOW>();
                                            let Some(t) = inline_data::try_jump_cond_slow(
                                                regs.reborrow(),
                                                frame,
                                                inst.as_non_term(),
                                            ) else {
                                                break 'dispatch;
                                            };
                                            t
                                        } else {
                                            is_truthy(regs.get(src))
                                        };
                                        if take {
                                            break 'branch inst.jump_target(frame.code_ref());
                                        }
                                        break 'seq inst.step();
                                    }
                                    RegOp::JumpIfNotNullish => {
                                        let inst =
                                            fetched.narrow::<{ RegOp::JumpIfNotNullish as u8 }>();
                                        crate::diagnostics::count!(dispatched_branch_return_ops);
                                        let src = inst.reg_a();
                                        let flags = inst.flags();
                                        let take = if !SLOW && (flags & FLAG_SRC_STATIC) != 0 {
                                            debug_assert!(active.debug_fast_read_slot(src.idx()));
                                            !regs.get(src).is_nullish()
                                        } else if (flags & FLAG_SRC_LOCAL) != 0
                                            && !active.fast_read_slot_hot(src.idx())
                                        {
                                            cold_if_fast::<SLOW>();
                                            let Some(t) = inline_data::try_jump_cond_slow(
                                                regs.reborrow(),
                                                frame,
                                                inst.as_non_term(),
                                            ) else {
                                                break 'dispatch;
                                            };
                                            t
                                        } else {
                                            !regs.get(src).is_nullish()
                                        };
                                        if take {
                                            break 'branch inst.jump_target(frame.code_ref());
                                        }
                                        break 'seq inst.step();
                                    }
                                    RegOp::BindingBoundary
                                    | RegOp::RequireObjectCoercible
                                    | RegOp::Typeof
                                    | RegOp::NewArray
                                    | RegOp::NewConstArray
                                    | RegOp::NewObjectLiteral
                                    | RegOp::NewObjectDataLiteral
                                    | RegOp::ForInKeyIsEnumerable
                                    | RegOp::GetIterator
                                    | RegOp::IteratorClose
                                    | RegOp::IteratorStep
                                    | RegOp::RequireCallable => {
                                        let inst = fetched.narrow_inline_general();
                                        if inline_data::try_inline_general_op(
                                            regs.reborrow(),
                                            frame,
                                            inst,
                                        ) {
                                            break 'seq inst.step();
                                        }
                                        break 'dispatch;
                                    }
                                    RegOp::Return => {
                                        crate::diagnostics::count!(dispatched_branch_return_ops);
                                        if !SLOW {
                                            let inst = fetched.narrow::<{ RegOp::Return as u8 }>();
                                            if let Some(nf) = ctx.try_fast_return(frame, inst) {
                                                break 'switch_frame nf;
                                            }
                                        }
                                        break 'dispatch;
                                    }
                                    _ => {
                                        crate::diagnostics::count!(dispatched_general_ops);
                                        break 'dispatch;
                                    }
                                }
                            };
                            if !inline_data::finish_num_bin_hot(
                                &mut regs,
                                num_left,
                                num_op,
                                num_right,
                                num_dst,
                                num_assign_dst,
                            ) {
                                break 'dispatch;
                            }
                            break 'seq num_inst.step();
                        };
                        if let Some(cond) = inline_data::finish_num_cmp_hot(
                            &mut regs, cmp_left, cmp_right, cmp_flags, cmp_dst,
                        ) {
                            if !cond {
                                break 'branch cmp_inst.jump_target(frame.code_ref());
                            }
                            break 'seq cmp_inst.step();
                        }
                        break 'dispatch;
                    };
                    pc = step.advance();
                    continue 'dispatch;
                };
                let backward = target.is_backward_from(pc);
                pc = target;
                if backward {
                    crate::diagnostics::count!(loop_backedges);
                    if ctx.interrupt_state().get() != 0 {
                        *frame_out = frame;
                        return unchecked::SegmentExit::Interrupt(pc);
                    }
                }
                continue 'dispatch;
            }
            break 'frame;
        };
        apply_frame_switch(
            next_frame,
            &mut frame,
            &mut regs,
            &mut active_ref,
            &mut pc,
            #[cfg(debug_assertions)]
            &mut authority_at_entry,
        );
    }
    *frame_out = frame;
    unchecked::SegmentExit::Miss(pc.after_pc())
}
