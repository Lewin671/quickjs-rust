//! Out-of-line fast-segment register bytecode dispatch loop (`run_frame_dispatch`).
//!
//! Invariant: runs inside [`super::unchecked::enter_fast_segment`], keeping all
//! raw-pointer invariants behind the branded safe API of `vm::unchecked` while
//! executing in-dispatch JS-to-JS calls and returns without per-call prologue
//! or `FrameStep` indirect-jump overhead.

use super::*;
use crate::bytecode::frame_bank;
use crate::bytecode::reg_code::{
    BIN_STATIC_IMM, FLAG_BIN_CONST_STATIC, FLAG_SRC_STATIC, FLAG_STORE_CONST_ASSIGN,
};
use crate::bytecode::{vm_call, vm_fast_native};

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
        mut regs: unchecked::RegWindow<'s, 'r>,
        mut active_ref: unchecked::ActiveRef<'s, 'c>,
        mut pc: Pc<'s>,
    ) -> (usize, unchecked::SegmentTag, RegInst, usize) {
        loop {
            let exit = if SLOW {
                run_frame_dispatch_slow(ctx, &mut frame, regs.reborrow(), active_ref, pc)
            } else {
                run_frame_dispatch_fast(ctx, &mut frame, regs.reborrow(), active_ref, pc)
            };
            let code = frame.code_ref();
            match exit {
                unchecked::SegmentExit::Interrupt(target) => {
                    let end_idx = ctx.frame_index(frame);
                    return (
                        code.pc_index(target),
                        unchecked::SegmentTag::Interrupt,
                        RegInst::new(RegOp::Unreachable),
                        end_idx,
                    );
                }
                unchecked::SegmentExit::Miss(after) => {
                    let inst = code.inst_copy_prev(after);
                    if matches!(
                        inst.op,
                        RegOp::GetPropIndex
                            | RegOp::UpdateLocal
                            | RegOp::GetPropNamed
                            | RegOp::GetThisPropNamed
                            | RegOp::GetProp
                    ) && let Some(next_pc) =
                        code.resume_after(after, frame.bytecode().reg_code.insts.len())
                    {
                        frame.apply_regs(&mut regs);
                        if try_handle_cold_segment_miss(frame, regs.reborrow(), &inst) {
                            active_ref = frame.active_ref();
                            pc = next_pc;
                            continue;
                        }
                    }
                    let end_idx = ctx.frame_index(frame);
                    return (
                        code.after_pc_index(after),
                        unchecked::SegmentTag::Miss,
                        inst,
                        end_idx,
                    );
                }
            }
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

/// Out-of-line fast-mode (`SLOW = false`) bytecode dispatch loop entry.
///
/// Pinned at `.text.qjs_hot + 0x0` on Linux ELF builds so unrelated crate edits,
/// `#[cold]` section growth, and crate-metadata hash shifts cannot perturb its
/// 32B/64B fetch-window alignment.
// SAFETY: `.qjs_hot.*` is an executable text section merged into `.text.qjs_hot`
// (`ALIGN(4096)`, `INSERT BEFORE .text` in `crates/qjs-cli/hot-sections-elf.ld`)
// with identical ABI, linkage, and visibility as `.text.*`.
#[cfg_attr(
    all(target_os = "linux", not(debug_assertions), not(test)),
    allow(unsafe_code),
    unsafe(link_section = ".qjs_hot.000_dispatch_fast")
)]
#[inline(never)]
fn run_frame_dispatch_fast<'s, 'r, 'c>(
    ctx: &unchecked::ExecCtx<'c>,
    frame_out: &mut unchecked::ExecFrameRef<'s, 'c>,
    regs: unchecked::RegWindow<'s, 'r>,
    active_ref: unchecked::ActiveRef<'s, 'c>,
    pc: Pc<'s>,
) -> unchecked::SegmentExit<'s> {
    run_frame_dispatch_body::<false>(ctx, frame_out, regs, active_ref, pc)
}

/// Out-of-line slow-mode (`SLOW = true`) bytecode dispatch loop entry.
// SAFETY: `.qjs_hot.*` is an executable text section merged into `.text.qjs_hot`
// (`INSERT BEFORE .text` in `crates/qjs-cli/hot-sections-elf.ld`) with identical
// ABI, linkage, and visibility as `.text.*`.
#[cfg_attr(
    all(target_os = "linux", not(debug_assertions), not(test)),
    allow(unsafe_code),
    unsafe(link_section = ".qjs_hot.900_dispatch_slow")
)]
#[inline(never)]
fn run_frame_dispatch_slow<'s, 'r, 'c>(
    ctx: &unchecked::ExecCtx<'c>,
    frame_out: &mut unchecked::ExecFrameRef<'s, 'c>,
    regs: unchecked::RegWindow<'s, 'r>,
    active_ref: unchecked::ActiveRef<'s, 'c>,
    pc: Pc<'s>,
) -> unchecked::SegmentExit<'s> {
    run_frame_dispatch_body::<true>(ctx, frame_out, regs, active_ref, pc)
}

/// Shared fast/slow bytecode dispatch loop body, always inlined into
/// `run_frame_dispatch_fast` and `run_frame_dispatch_slow`.
///
/// Runs the entire in-dispatch JS-to-JS call/return chain directly on unified
/// `ExecFrame`s in `storage.frames`, eliminating shadow-frame materialization
/// while keeping loop-carried `pc`, `regs_ptr`, `active_ref`, and `frame` in
/// callee-saved registers with no per-opcode `active_ref` load or stack reload
/// in non-call arms.
#[inline(always)]
fn run_frame_dispatch_body<'s, 'r, 'c, const SLOW: bool>(
    ctx: &unchecked::ExecCtx<'c>,
    frame_out: &mut unchecked::ExecFrameRef<'s, 'c>,
    mut regs: unchecked::RegWindow<'s, 'r>,
    mut active_ref: unchecked::ActiveRef<'s, 'c>,
    mut pc: Pc<'s>,
) -> unchecked::SegmentExit<'s> {
    let mut frame = *frame_out;
    let num_off = crate::value::DoubleOffset::pinned();
    #[cfg(debug_assertions)]
    let mut authority_at_entry = active_ref.get().authoritative_slots;
    'frame: loop {
        let domain = frame.domain();
        'dispatch: loop {
            unchecked::pin_dispatch_regs(&regs);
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
                                let inst = fetched.narrow::<{ RegOp::BindingBoundary as u8 }>();
                                crate::diagnostics::count!(binding_boundary_events);
                                crate::diagnostics::count!(dispatched_general_ops);
                                if inline_data::try_elide_binding_boundary(frame, inst.raw()) {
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
                            RegOp::LoadLocal => {
                                let inst = fetched.narrow::<{ RegOp::LoadLocal as u8 }>();
                                crate::diagnostics::count!(dispatched_local_binding_ops);
                                crate::diagnostics::count!(dispatched_load_local_ops);
                                let tables = frame.tables();
                                if inline_data::try_private_load::<SLOW>(
                                    &mut regs,
                                    &tables,
                                    active,
                                    frame.meta(),
                                    inst.reg_a(),
                                    inst.reg_b(),
                                    inst.flags(),
                                ) {
                                    break 'seq inst.step();
                                }
                                break 'dispatch;
                            }
                            RegOp::StoreLocal | RegOp::AssignLocal => {
                                let inst = fetched.narrow_store_or_assign();
                                crate::diagnostics::count!(dispatched_local_binding_ops);
                                let assign = inst.assign();
                                if assign {
                                    crate::diagnostics::count!(dispatched_assign_local_ops);
                                } else {
                                    crate::diagnostics::count!(dispatched_store_local_ops);
                                }
                                if inline_data::try_private_store::<SLOW>(
                                    &mut regs,
                                    frame,
                                    active_ref,
                                    inst.reg_a(),
                                    inst.reg_b(),
                                    assign,
                                    inst.flags(),
                                ) {
                                    break 'seq inst.step();
                                }
                                break 'dispatch;
                            }
                            RegOp::StoreConstLocal => {
                                let inst = fetched.narrow::<{ RegOp::StoreConstLocal as u8 }>();
                                crate::diagnostics::count!(dispatched_local_binding_ops);
                                let assign = (inst.flags() & FLAG_STORE_CONST_ASSIGN) != 0;
                                if assign {
                                    crate::diagnostics::count!(dispatched_assign_local_ops);
                                } else {
                                    crate::diagnostics::count!(dispatched_store_local_ops);
                                }
                                let tables = frame.tables();
                                if inline_data::try_store_const_local::<SLOW>(
                                    &mut regs,
                                    &tables,
                                    frame,
                                    active_ref,
                                    inst.reg_a(),
                                    inst.const_imm(),
                                    assign,
                                    inst.flags(),
                                ) {
                                    break 'seq inst.step();
                                }
                                break 'dispatch;
                            }
                            RegOp::LoadThis => {
                                let inst = fetched.narrow::<{ RegOp::LoadThis as u8 }>();
                                crate::diagnostics::count!(dispatched_global_binding_ops);
                                if (frame.header_flags()
                                    & (DIRECT_EVAL_WITH_STACK | frame_bank::PROMOTED_GLOBALS))
                                    == 0
                                    && let Some(receiver) = frame.meta().initialized_receiver()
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
                                    crate::diagnostics::count!(dispatched_global_binding_ops);
                                    if raw.op == RegOp::UpdateGlobal {
                                        crate::diagnostics::count!(dispatched_numeric_ops);
                                    }
                                }
                                if inline_data::try_fast_global_op(regs.reborrow(), frame, inst) {
                                    break 'seq inst.step();
                                }
                                break 'dispatch;
                            }
                            RegOp::GetPropNamed | RegOp::GetThisPropNamed => {
                                let inst = fetched.narrow_get_named();
                                crate::diagnostics::count!(dispatched_named_property_ops);
                                crate::diagnostics::count!(named_property_reads);
                                let tables = frame.tables();
                                let site = tables.named_get_site_at(inst.named_get_site_imm());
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
                            RegOp::GetThisMethodNamed => {
                                let inst = fetched.narrow::<{ RegOp::GetThisMethodNamed as u8 }>();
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
                            RegOp::GetMethodNamed => {
                                let inst = fetched.narrow::<{ RegOp::GetMethodNamed as u8 }>();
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
                            RegOp::SetPropNamed => {
                                let inst = fetched.narrow::<{ RegOp::SetPropNamed as u8 }>();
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
                            RegOp::GetPropIndex => {
                                let inst = fetched.narrow::<{ RegOp::GetPropIndex as u8 }>();
                                crate::diagnostics::count!(dispatched_computed_property_ops);
                                crate::diagnostics::count!(computed_property_reads);
                                if inline_props::try_fast_get_index::<SLOW>(&mut regs, active, inst)
                                {
                                    break 'seq inst.step();
                                }
                                break 'dispatch;
                            }
                            RegOp::GetProp => {
                                let inst = fetched.narrow::<{ RegOp::GetProp as u8 }>();
                                crate::diagnostics::count!(dispatched_computed_property_ops);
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
                                crate::diagnostics::count!(dispatched_computed_property_ops);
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
                            RegOp::SetPropIndex => {
                                let inst = fetched.narrow::<{ RegOp::SetPropIndex as u8 }>();
                                crate::diagnostics::count!(dispatched_computed_property_ops);
                                crate::diagnostics::count!(computed_property_writes);
                                if inline_props::try_fast_set_index(regs.reborrow(), frame, inst) {
                                    break 'seq inst.step();
                                }
                                break 'dispatch;
                            }
                            RegOp::Call => {
                                let inst = fetched.narrow::<{ RegOp::Call as u8 }>();
                                crate::diagnostics::count!(dispatched_call_construct_ops);
                                let callee_reg = inst.reg_b();
                                match regs.classify_callee(callee_reg) {
                                    unchecked::CalleeCheck::Native => {
                                        let raw = inst.raw();
                                        let argc = raw.imm as usize;
                                        let discard = (raw.flags & 0x40) != 0;
                                        let eff_dst = if discard { NO_REG } else { raw.a };
                                        let tables = frame.tables();
                                        if vm_fast_native::try_fast_native_slice_call_in_regs(
                                            regs.as_slice_mut(&tables),
                                            frame.realm(),
                                            eff_dst,
                                            None,
                                            callee_reg.raw_u16(),
                                            callee_reg.raw_u16() + 1,
                                            argc,
                                        ) {
                                            break 'seq inst.step();
                                        }
                                    }
                                    unchecked::CalleeCheck::Js if !SLOW => {
                                        if let Some(nf) =
                                            ctx.try_fast_call(frame, pc.after_pc(), inst)
                                        {
                                            apply_frame_switch(
                                                nf,
                                                &mut frame,
                                                &mut regs,
                                                &mut active_ref,
                                                &mut pc,
                                                #[cfg(debug_assertions)]
                                                &mut authority_at_entry,
                                            );
                                            continue 'frame;
                                        }
                                        crate::diagnostics::count!(in_dispatch_fast_call_fallbacks);
                                    }
                                    _ => {}
                                }
                                break 'dispatch;
                            }
                            RegOp::CallLocal => {
                                crate::diagnostics::count!(dispatched_call_construct_ops);
                                if !SLOW {
                                    let inst = fetched.narrow::<{ RegOp::CallLocal as u8 }>();
                                    if let Some(nf) =
                                        ctx.try_fast_call_local(frame, pc.after_pc(), inst)
                                    {
                                        apply_frame_switch(
                                            nf,
                                            &mut frame,
                                            &mut regs,
                                            &mut active_ref,
                                            &mut pc,
                                            #[cfg(debug_assertions)]
                                            &mut authority_at_entry,
                                        );
                                        continue 'frame;
                                    }
                                    crate::diagnostics::count!(in_dispatch_fast_call_fallbacks);
                                }
                                break 'dispatch;
                            }
                            RegOp::CallGlobal => {
                                crate::diagnostics::count!(dispatched_call_construct_ops);
                                if !SLOW {
                                    let inst = fetched.narrow::<{ RegOp::CallGlobal as u8 }>();
                                    if let Some(nf) =
                                        ctx.try_fast_call_global(frame, pc.after_pc(), inst)
                                    {
                                        apply_frame_switch(
                                            nf,
                                            &mut frame,
                                            &mut regs,
                                            &mut active_ref,
                                            &mut pc,
                                            #[cfg(debug_assertions)]
                                            &mut authority_at_entry,
                                        );
                                        continue 'frame;
                                    }
                                    crate::diagnostics::count!(in_dispatch_fast_call_fallbacks);
                                }
                                break 'dispatch;
                            }
                            RegOp::New => {
                                crate::diagnostics::count!(dispatched_call_construct_ops);
                                if !SLOW {
                                    let inst = fetched.narrow::<{ RegOp::New as u8 }>();
                                    if let Some(nf) = ctx.try_fast_new(frame, pc.after_pc(), inst) {
                                        apply_frame_switch(
                                            nf,
                                            &mut frame,
                                            &mut regs,
                                            &mut active_ref,
                                            &mut pc,
                                            #[cfg(debug_assertions)]
                                            &mut authority_at_entry,
                                        );
                                        continue 'frame;
                                    }
                                    crate::diagnostics::count!(in_dispatch_fast_call_fallbacks);
                                }
                                break 'dispatch;
                            }
                            RegOp::CallResolved => {
                                let inst = fetched.narrow::<{ RegOp::CallResolved as u8 }>();
                                crate::diagnostics::count!(dispatched_call_construct_ops);
                                match regs.classify_callee(inst.callee_reg()) {
                                    unchecked::CalleeCheck::Native => {
                                        let raw = inst.raw();
                                        let argc = raw.imm as usize;
                                        let discard = (raw.flags & 0x40) != 0;
                                        let eff_dst = if discard { NO_REG } else { raw.a };
                                        let tables = frame.tables();
                                        if vm_fast_native::try_fast_native_slice_call_in_regs(
                                            regs.as_slice_mut(&tables),
                                            frame.realm(),
                                            eff_dst,
                                            Some(raw.b),
                                            raw.b + 1,
                                            raw.b + 2,
                                            argc,
                                        ) {
                                            break 'seq inst.step();
                                        }
                                    }
                                    unchecked::CalleeCheck::Js if !SLOW => {
                                        if let Some(nf) =
                                            ctx.try_fast_call_resolved(frame, pc.after_pc(), inst)
                                        {
                                            apply_frame_switch(
                                                nf,
                                                &mut frame,
                                                &mut regs,
                                                &mut active_ref,
                                                &mut pc,
                                                #[cfg(debug_assertions)]
                                                &mut authority_at_entry,
                                            );
                                            continue 'frame;
                                        }
                                        crate::diagnostics::count!(in_dispatch_fast_call_fallbacks);
                                    }
                                    _ => {}
                                }
                                break 'dispatch;
                            }
                            RegOp::CallResolvedGuardedMathUnary => {
                                let inst = fetched
                                    .narrow::<{ RegOp::CallResolvedGuardedMathUnary as u8 }>();
                                crate::diagnostics::count!(dispatched_call_construct_ops);
                                if try_guarded_math_in_regs(regs.reborrow(), frame, inst.raw()) {
                                    break 'seq inst.step();
                                }
                                break 'dispatch;
                            }
                            RegOp::Unary => {
                                let inst = fetched.narrow::<{ RegOp::Unary as u8 }>();
                                crate::diagnostics::count!(dispatched_numeric_ops);
                                if inline_data::try_number_unary::<SLOW>(
                                    &mut regs,
                                    active,
                                    inst.reg_a(),
                                    inst.reg_b(),
                                    inst.flags(),
                                    num_off,
                                ) {
                                    break 'seq inst.step();
                                }
                                break 'dispatch;
                            }
                            RegOp::ToPropertyKeyForAccess => {
                                let inst =
                                    fetched.narrow::<{ RegOp::ToPropertyKeyForAccess as u8 }>();
                                crate::diagnostics::count!(dispatched_computed_property_ops);
                                if inline_data::try_fast_to_property_key_for_access(
                                    &mut regs,
                                    active,
                                    inst.reg_a(),
                                    inst.reg_b(),
                                    inst.flags(),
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
                                if let Some(number) = regs.get(src).as_number_pinned(num_off) {
                                    if dst != src {
                                        frame_bank::store_number_slot_pinned(
                                            regs.get_mut(dst),
                                            number,
                                            num_off,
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
                                if let Some(number) =
                                    regs.get(inst.reg_b()).as_number_pinned(num_off)
                                {
                                    let next = match op {
                                        qjs_ast::UpdateOp::Increment => number + 1.0,
                                        qjs_ast::UpdateOp::Decrement => number - 1.0,
                                    };
                                    frame_bank::store_number_slot_pinned(
                                        regs.get_mut(inst.reg_a()),
                                        next,
                                        num_off,
                                    );
                                    break 'seq inst.step();
                                }
                                break 'dispatch;
                            }
                            RegOp::UpdateLocal => {
                                let inst = fetched.narrow::<{ RegOp::UpdateLocal as u8 }>();
                                crate::diagnostics::count!(dispatched_numeric_ops);
                                if inline_data::try_update_local_number::<SLOW>(
                                    &mut regs, active, inst, num_off,
                                ) {
                                    break 'seq inst.step();
                                }
                                break 'dispatch;
                            }
                            RegOp::Add => {
                                let inst = fetched.narrow::<{ RegOp::Add as u8 }>();
                                crate::diagnostics::count!(dispatched_numeric_ops);
                                if inline_specialized::try_add::<SLOW>(
                                    &mut regs, frame, active, inst, num_off,
                                ) {
                                    break 'seq inst.step();
                                }
                                break 'dispatch;
                            }
                            RegOp::Sub => {
                                let inst = fetched.narrow::<{ RegOp::Sub as u8 }>();
                                crate::diagnostics::count!(dispatched_numeric_ops);
                                if inline_specialized::try_sub::<SLOW>(
                                    &mut regs, frame, active, inst, num_off,
                                ) {
                                    break 'seq inst.step();
                                }
                                break 'dispatch;
                            }
                            RegOp::Mul => {
                                let inst = fetched.narrow::<{ RegOp::Mul as u8 }>();
                                crate::diagnostics::count!(dispatched_numeric_ops);
                                if inline_specialized::try_mul::<SLOW>(
                                    &mut regs, frame, active, inst, num_off,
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
                                    &mut regs, &tables, frame, active, inst, num_off,
                                ) {
                                    break 'seq inst.step();
                                }
                                break 'dispatch;
                            }
                            RegOp::StrictEqConst => {
                                let inst = fetched.narrow::<{ RegOp::StrictEqConst as u8 }>();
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
                                const BOTH_LOCAL: u8 = FLAG_BIN_LHS_LOCAL | FLAG_BIN_RHS_LOCAL;
                                let flags = inst.flags();
                                let op_code = flags & FLAG_BIN_OP_MASK;
                                let dst = inst.reg_a();
                                let lhs = inst.reg_b();
                                let rhs = inst.reg_c();
                                let assign_dst = (flags & FLAG_BIN_ASSIGN_DST) != 0;
                                let both_local = (flags & BOTH_LOCAL) == BOTH_LOCAL;
                                let fast_ok = if !SLOW
                                    && inst.imm_usize() == BIN_STATIC_IMM as usize
                                {
                                    #[cfg(debug_assertions)]
                                    {
                                        active.debug_assert_segment_authority_intact();
                                        if (flags & FLAG_BIN_LHS_LOCAL) != 0 {
                                            debug_assert!(active.debug_fast_read_slot(lhs.idx()));
                                        }
                                        if (flags & FLAG_BIN_RHS_LOCAL) != 0 {
                                            debug_assert!(active.debug_fast_read_slot(rhs.idx()));
                                        }
                                        if assign_dst {
                                            debug_assert!(active.debug_fast_assign_slot(dst.idx()));
                                        }
                                    }
                                    true
                                } else {
                                    cold_if_fast::<SLOW>();
                                    if both_local {
                                        if assign_dst {
                                            active.fast_read_two_and_assign_hot(
                                                lhs.idx(),
                                                rhs.idx(),
                                                dst.idx(),
                                            )
                                        } else {
                                            active.fast_read_two_hot(lhs.idx(), rhs.idx())
                                        }
                                    } else {
                                        active.fast_read_opt_two_hot(
                                            lhs.idx(),
                                            (flags & FLAG_BIN_LHS_LOCAL) != 0,
                                            rhs.idx(),
                                            (flags & FLAG_BIN_RHS_LOCAL) != 0,
                                        ) && (!assign_dst || active.fast_assign_slot_hot(dst.idx()))
                                    }
                                };
                                if fast_ok {
                                    if let (Some(left), Some(right)) = (
                                        regs.get(lhs).as_number_pinned(num_off),
                                        regs.get(rhs).as_number_pinned(num_off),
                                    ) {
                                        break 'num_bin (
                                            left,
                                            right,
                                            op_code,
                                            dst,
                                            assign_dst,
                                            inst.as_non_term(),
                                        );
                                    }
                                    let tables = frame.tables();
                                    if inline_data::try_non_number_binary_fast(
                                        regs.as_slice_mut(&tables),
                                        dst.raw_u16(),
                                        lhs.raw_u16(),
                                        rhs.raw_u16(),
                                        flags,
                                    ) {
                                        break 'seq inst.step();
                                    }
                                    break 'dispatch;
                                }
                                if inline_data::try_binary_slow(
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
                                let clean_flags = flags & !FLAG_BIN_CONST_STATIC;
                                let lhs_local = (clean_flags & FLAG_BIN_LHS_LOCAL) != 0;
                                let assign_dst = (clean_flags & FLAG_BIN_ASSIGN_DST) != 0;
                                let op_code = clean_flags & FLAG_BIN_OP_MASK;
                                let dst = inst.reg_a();
                                let lhs = inst.reg_b();
                                let const_idx = inst.const_c();
                                let fast_ok = if !SLOW && (flags & FLAG_BIN_CONST_STATIC) != 0 {
                                    #[cfg(debug_assertions)]
                                    {
                                        active.debug_assert_segment_authority_intact();
                                        if lhs_local {
                                            debug_assert!(active.debug_fast_read_slot(lhs.idx()));
                                        }
                                        if assign_dst {
                                            debug_assert!(active.debug_fast_assign_slot(dst.idx()));
                                        }
                                    }
                                    true
                                } else {
                                    cold_if_fast::<SLOW>();
                                    if lhs_local {
                                        if assign_dst {
                                            active
                                                .fast_read_one_and_assign_hot(lhs.idx(), dst.idx())
                                        } else {
                                            active.fast_read_slot_hot(lhs.idx())
                                        }
                                    } else {
                                        !assign_dst || active.fast_assign_slot_hot(dst.idx())
                                    }
                                };
                                if fast_ok {
                                    let tables = frame.tables();
                                    if let (Some(left), Some(right)) = (
                                        regs.get(lhs).as_number_pinned(num_off),
                                        tables.const_at(const_idx).as_number_pinned(num_off),
                                    ) {
                                        break 'num_bin (
                                            left,
                                            right,
                                            op_code,
                                            dst,
                                            assign_dst,
                                            inst.as_non_term(),
                                        );
                                    }
                                    if inline_data::try_binary_const_non_number(
                                        regs.as_slice_mut(&tables),
                                        tables.constants(),
                                        dst.raw_u16(),
                                        lhs.raw_u16(),
                                        const_idx.idx(),
                                        clean_flags,
                                    ) {
                                        break 'seq inst.step();
                                    }
                                    break 'dispatch;
                                }
                                if inline_data::try_binary_const_slow(
                                    regs.reborrow(),
                                    frame,
                                    inst.as_non_term(),
                                ) {
                                    break 'seq inst.step();
                                }
                                break 'dispatch;
                            }
                            RegOp::CmpLtJumpFalse => {
                                let inst = fetched.narrow::<{ RegOp::CmpLtJumpFalse as u8 }>();
                                crate::diagnostics::count!(dispatched_branch_return_ops);
                                if let Some(cond) = inline_specialized::try_cmp_lt_jump_false::<SLOW>(
                                    &mut regs, frame, active, inst, num_off,
                                ) {
                                    if !cond {
                                        break 'branch inst.jump_target(frame.code_ref());
                                    }
                                    break 'seq inst.step();
                                }
                                break 'dispatch;
                            }
                            RegOp::CmpConstStrictEqJumpFalse => {
                                let inst =
                                    fetched.narrow::<{ RegOp::CmpConstStrictEqJumpFalse as u8 }>();
                                crate::diagnostics::count!(dispatched_branch_return_ops);
                                let tables = frame.tables();
                                if let Some(cond) =
                                    inline_specialized::try_cmp_const_strict_eq_jump_false::<SLOW>(
                                        &mut regs, &tables, frame, active, inst,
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
                                let inst = fetched.narrow::<{ RegOp::CompareJumpFalse as u8 }>();
                                crate::diagnostics::count!(dispatched_branch_return_ops);
                                if let Some(cond) = inline_data::try_compare_jump_false(
                                    &mut regs, frame, active, inst, num_off,
                                ) {
                                    if !cond {
                                        break 'branch inst.jump_target(frame.code_ref());
                                    }
                                    break 'seq inst.step();
                                }
                                break 'dispatch;
                            }
                            RegOp::CompareConstJumpFalse => {
                                let inst =
                                    fetched.narrow::<{ RegOp::CompareConstJumpFalse as u8 }>();
                                crate::diagnostics::count!(dispatched_branch_return_ops);
                                let tables = frame.tables();
                                if let Some(cond) = inline_data::try_compare_const_jump_false::<SLOW>(
                                    &mut regs, &tables, frame, active, inst, num_off,
                                ) {
                                    if !cond {
                                        break 'branch inst.jump_target(frame.code_ref());
                                    }
                                    break 'seq inst.step();
                                }
                                break 'dispatch;
                            }
                            RegOp::CompareGlobalConstJumpFalse => {
                                let inst = fetched
                                    .narrow::<{ RegOp::CompareGlobalConstJumpFalse as u8 }>();
                                crate::diagnostics::count!(dispatched_branch_return_ops);
                                if let Some(cond) =
                                    inline_data::try_compare_global_const_numbers(frame, inst)
                                {
                                    if !cond {
                                        frame_bank::store_bool_slot(
                                            regs.get_mut(inst.reg_a()),
                                            false,
                                        );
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
                            RegOp::LoadLocalOrUndefined => {
                                let inst =
                                    fetched.narrow::<{ RegOp::LoadLocalOrUndefined as u8 }>();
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
                            RegOp::JumpIfFalse => {
                                let inst = fetched.narrow::<{ RegOp::JumpIfFalse as u8 }>();
                                crate::diagnostics::count!(dispatched_branch_return_ops);
                                let src = inst.reg_a();
                                let flags = inst.flags();
                                let take = if !SLOW && (flags & FLAG_SRC_STATIC) != 0 {
                                    debug_assert!(active.debug_fast_read_slot(src.idx()));
                                    !is_truthy(regs.get(src))
                                } else if (flags & FLAG_SRC_LOCAL) != 0 {
                                    cold_if_fast::<SLOW>();
                                    if !active.fast_read_slot_hot(src.idx()) {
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
                                    }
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
                                if !SLOW && (flags & FLAG_SRC_STATIC) != 0 {
                                    debug_assert!(active.debug_fast_read_slot(src.idx()));
                                } else if (flags & FLAG_SRC_LOCAL) != 0 {
                                    cold_if_fast::<SLOW>();
                                    if !active.fast_read_slot_hot(src.idx()) {
                                        break 'dispatch;
                                    }
                                }
                                if is_truthy(regs.get(src)) {
                                    break 'branch inst.jump_target(frame.code_ref());
                                }
                                break 'seq inst.step();
                            }
                            RegOp::JumpIfNotNullish => {
                                let inst = fetched.narrow::<{ RegOp::JumpIfNotNullish as u8 }>();
                                crate::diagnostics::count!(dispatched_branch_return_ops);
                                let src = inst.reg_a();
                                let flags = inst.flags();
                                if !SLOW && (flags & FLAG_SRC_STATIC) != 0 {
                                    debug_assert!(active.debug_fast_read_slot(src.idx()));
                                } else if (flags & FLAG_SRC_LOCAL) != 0 {
                                    cold_if_fast::<SLOW>();
                                    if !active.fast_read_slot_hot(src.idx()) {
                                        break 'dispatch;
                                    }
                                }
                                if !regs.get(src).is_nullish() {
                                    break 'branch inst.jump_target(frame.code_ref());
                                }
                                break 'seq inst.step();
                            }
                            RegOp::RequireObjectCoercible => {
                                let inst =
                                    fetched.narrow::<{ RegOp::RequireObjectCoercible as u8 }>();
                                crate::diagnostics::count!(dispatched_general_ops);
                                let src = inst.reg_a();
                                let flags = inst.flags();
                                if !SLOW && (flags & FLAG_SRC_STATIC) != 0 {
                                    debug_assert!(active.debug_fast_read_slot(src.idx()));
                                } else if (flags & FLAG_SRC_LOCAL) != 0 {
                                    cold_if_fast::<SLOW>();
                                    if !active.fast_read_slot_hot(src.idx()) {
                                        break 'dispatch;
                                    }
                                }
                                if !regs.get(src).is_nullish() {
                                    break 'seq inst.step();
                                }
                                break 'dispatch;
                            }
                            RegOp::BindingBoundary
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
                                crate::diagnostics::count!(dispatched_general_ops);
                                let inst = fetched.narrow_inline_general();
                                if inline_data::try_inline_general_op(regs.reborrow(), frame, inst)
                                {
                                    break 'seq inst.step();
                                }
                                break 'dispatch;
                            }
                            RegOp::Return => {
                                crate::diagnostics::count!(dispatched_branch_return_ops);
                                if !SLOW {
                                    let inst = fetched.narrow::<{ RegOp::Return as u8 }>();
                                    if let Some(nf) = ctx.try_fast_return(frame, inst) {
                                        apply_frame_switch(
                                            nf,
                                            &mut frame,
                                            &mut regs,
                                            &mut active_ref,
                                            &mut pc,
                                            #[cfg(debug_assertions)]
                                            &mut authority_at_entry,
                                        );
                                        continue 'frame;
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
                        num_off,
                    ) {
                        break 'dispatch;
                    }
                    break 'seq num_inst.step();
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
    }
    *frame_out = frame;
    unchecked::SegmentExit::Miss(pc.after_pc())
}

#[cold]
#[inline(never)]
fn try_handle_cold_segment_miss<'s, 'c>(
    frame: unchecked::FrameRef<'s, 'c>,
    regs: unchecked::RegWindow<'s, '_>,
    raw: &RegInst,
) -> bool {
    match raw.op {
        RegOp::UpdateLocal => inline_data::try_update_captured_local_number_raw(regs, frame, raw),
        RegOp::GetPropIndex | RegOp::GetPropNamed | RegOp::GetThisPropNamed | RegOp::GetProp => {
            inline_props::try_fast_get_cold_miss(regs, frame, raw)
        }
        _ => false,
    }
}

/// Out-of-line 3-GPR helper for `RegOp::CallResolvedGuardedMathUnary`, covering
/// both 1-arg (`raw.imm == 1`) and 2-arg (`raw.imm == 2`) guarded `Math` calls
/// so `frame.tables()` and `regs.as_slice_mut` stay out of `run_frame_dispatch`.
// SAFETY: `.qjs_hot.*` is an executable text section merged into `.text.qjs_hot`.
#[cfg_attr(
    all(target_os = "linux", not(debug_assertions), not(test)),
    allow(unsafe_code),
    unsafe(link_section = ".qjs_hot.310_guarded_math")
)]
#[inline(never)]
fn try_guarded_math_in_regs<'s, 'c>(
    mut regs: unchecked::RegWindow<'s, '_>,
    frame: unchecked::FrameRef<'s, 'c>,
    raw: &RegInst,
) -> bool {
    let tables = frame.tables();
    let slice = regs.as_slice_mut(&tables);
    let num_off = crate::value::DoubleOffset::pinned();
    if (raw.imm & crate::bytecode::reg_code::FUSED_GLOBAL_MATH_BIT) != 0 {
        return super::inline_math::try_fused_global_math_in_regs(slice, frame, raw, num_off);
    }
    if raw.imm == 1 {
        vm_call::try_guarded_math_unary_in_regs(
            slice,
            raw.a,
            raw.b,
            (raw.flags & 0x40) != 0,
            num_off,
        )
    } else {
        vm_call::try_guarded_math_binary_in_regs(slice, raw, num_off)
    }
}
