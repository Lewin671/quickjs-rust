//! Out-of-line fast-segment register bytecode dispatch loop (`run_frame_dispatch`).
//!
//! Invariant: runs inside [`super::unchecked::enter_fast_segment`], keeping all
//! raw-pointer invariants behind the branded safe API of `vm::unchecked` while
//! executing in-dispatch JS-to-JS calls and returns without per-call prologue
//! or `FrameStep` indirect-jump overhead.

use super::*;
use crate::bytecode::frame_bank;
use crate::bytecode::reg_code::{FLAG_SRC_STATIC, FLAG_STORE_CONST_ASSIGN};
use crate::bytecode::{vm_call, vm_fast_native};

pub(super) struct DispatchSegment<const SLOW: bool>;

impl<'r, 'c, const SLOW: bool> unchecked::FastSegmentRunner<'r, 'c> for DispatchSegment<SLOW> {
    type Output = (usize, unchecked::SegmentTag, RegInst, usize);

    #[cfg_attr(debug_assertions, inline(never))]
    #[cfg_attr(not(debug_assertions), inline(always))]
    fn run<'s>(
        self,
        ctx: &unchecked::FastCtx<'c>,
        mut frame: unchecked::FrameRef<'s, 'c>,
        regs: unchecked::RegWindow<'s, 'r>,
        entry_active: unchecked::ActiveRef<'s, 'c>,
        pc: Pc<'s>,
    ) -> (usize, unchecked::SegmentTag, RegInst, usize) {
        let exit = run_frame_dispatch::<SLOW>(ctx, &mut frame, regs, entry_active, pc);
        let code = frame.code_ref();
        let depth = ctx.fast_depth(frame);
        match exit {
            unchecked::SegmentExit::Interrupt(target) => (
                code.pc_index(target),
                unchecked::SegmentTag::Interrupt,
                RegInst::new(RegOp::Unreachable),
                depth,
            ),
            unchecked::SegmentExit::Miss(after) => (
                code.after_pc_index(after),
                unchecked::SegmentTag::Miss,
                code.inst_copy_prev(after),
                depth,
            ),
        }
    }
}

#[inline(always)]
fn apply_frame_switch<'s, 'r, 'c>(
    nf: unchecked::FrameRef<'s, 'c>,
    frame: &mut unchecked::FrameRef<'s, 'c>,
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

/// Out-of-line fast-segment bytecode dispatch loop (S14.5).
///
/// Runs the entire in-dispatch JS-to-JS call/return chain inside one
/// `#[inline(never)]` function separated from `Vm::dispatch`, eliminating both
/// per-call/return prologue/epilogue and the outer 7-way `FrameStep` indirect
/// jump while keeping loop-carried `pc`, `regs_ptr`, `active_ref`, and `frame`
/// in callee-saved registers with no per-opcode `active_ref` load or stack
/// reload in non-call arms.
#[inline(never)]
fn run_frame_dispatch<'s, 'r, 'c, const SLOW: bool>(
    ctx: &unchecked::FastCtx<'c>,
    frame_out: &mut unchecked::FrameRef<'s, 'c>,
    mut regs: unchecked::RegWindow<'s, 'r>,
    mut active_ref: unchecked::ActiveRef<'s, 'c>,
    mut pc: Pc<'s>,
) -> unchecked::SegmentExit<'s> {
    let mut frame = *frame_out;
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
                let debug_admission = if !SLOW
                    && (frame.header_flags() & crate::bytecode::frame_bank::REFERENCE_HOOKS) != 0
                {
                    frame.header().map(|header| {
                        let hf = frame.header_flags();
                        let is_root = frame.is_root();
                        let root_env = frame.root_env();
                        AdmissionContext {
                            creation: resolve_frame_creation(
                                is_root,
                                hf,
                                root_env,
                                frame.prefix(),
                                header.service.owner.get().map(|b| &**b),
                            ),
                            has_scope_cursor: resolve_frame_scope_cursor(
                                is_root, hf, root_env, header,
                            )
                            .is_some(),
                            has_global_root: (hf & HAS_GLOBAL_ROOT) != 0,
                        }
                    })
                } else {
                    None
                };
                inline_data::verify_dispatch_interval_inner::<SLOW>(
                    active,
                    frame.header_flags(),
                    frame.bytecode(),
                    debug_admission,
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
                            RegOp::BindingBoundary => {
                                let inst = fetched.narrow::<{ RegOp::BindingBoundary as u8 }>();
                                crate::diagnostics::count!(binding_boundary_events);
                                crate::diagnostics::count!(dispatched_general_ops);
                                if SLOW {
                                    let Some(header) = frame.header() else {
                                        break 'dispatch;
                                    };
                                    let hf = frame.header_flags();
                                    let is_root = frame.is_root();
                                    let root_env = frame.root_env();
                                    let admission = AdmissionContext {
                                        creation: resolve_frame_creation(
                                            is_root,
                                            hf,
                                            root_env,
                                            frame.prefix(),
                                            header.service.owner.get().map(|b| &**b),
                                        ),
                                        has_scope_cursor: resolve_frame_scope_cursor(
                                            is_root, hf, root_env, header,
                                        )
                                        .is_some(),
                                        has_global_root: (hf & HAS_GLOBAL_ROOT) != 0,
                                    };
                                    if !active.has_binding_scope()
                                        && active.active_reference_count == 0
                                        && ((inst.flags() & 2) == 0
                                            || frame
                                                .bytecode()
                                                .binding_plan
                                                .references
                                                .try_elide_event_inline(
                                                    inst.raw().imm as usize,
                                                    admission,
                                                ))
                                    {
                                        break 'seq inst.step();
                                    }
                                    break 'dispatch;
                                }
                                break 'seq inst.step();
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
                                let tables = frame.tables();
                                if inline_data::try_fast_clear_local(
                                    regs.as_slice_mut(&tables),
                                    frame.active_access(),
                                    frame.header_flags(),
                                    inst.reg_a().idx(),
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
                                let tables = frame.tables();
                                if inline_data::try_private_store::<SLOW>(
                                    &mut regs,
                                    &tables,
                                    frame,
                                    active_ref,
                                    frame.meta(),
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
                                    frame.meta(),
                                    tables.constants(),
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
                                if (frame.header_flags() & DIRECT_EVAL_WITH_STACK) == 0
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
                                let tables = frame.tables();
                                if inline_data::try_fast_global_op(
                                    regs.as_slice_mut(&tables),
                                    frame.active_access(),
                                    frame.meta(),
                                    raw,
                                    &frame.bytecode().reg_code,
                                    tables.constants(),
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
                                let tables = frame.tables();
                                let site = tables.named_get_site_at(inst.named_get_site_imm());
                                if inline_props::try_fast_get_this_method_named(
                                    regs.as_slice_mut(&tables),
                                    frame.meta(),
                                    inst.reg_a().raw_u16(),
                                    site,
                                ) {
                                    break 'seq inst.step();
                                }
                                break 'dispatch;
                            }
                            RegOp::GetMethodNamed => {
                                let inst = fetched.narrow::<{ RegOp::GetMethodNamed as u8 }>();
                                crate::diagnostics::count!(dispatched_named_property_ops);
                                crate::diagnostics::count!(named_property_reads);
                                let tables = frame.tables();
                                let site = tables.named_get_site_at(inst.named_get_site_imm());
                                let raw = inst.raw();
                                if inline_props::try_fast_get_method_named(
                                    regs.as_slice_mut(&tables),
                                    active,
                                    frame.meta(),
                                    raw.a,
                                    raw.b,
                                    raw.c,
                                    site,
                                ) {
                                    break 'seq inst.step();
                                }
                                break 'dispatch;
                            }
                            RegOp::SetPropNamed => {
                                let inst = fetched.narrow::<{ RegOp::SetPropNamed as u8 }>();
                                crate::diagnostics::count!(dispatched_named_property_ops);
                                crate::diagnostics::count!(named_property_writes);
                                let tables = frame.tables();
                                let site = tables.named_set_site_at(inst.named_set_site_imm());
                                if inline_props::try_fast_set_named::<SLOW>(
                                    regs.as_slice_mut(&tables),
                                    active,
                                    frame.meta(),
                                    inst.raw(),
                                    site,
                                ) {
                                    break 'seq inst.step();
                                }
                                break 'dispatch;
                            }
                            RegOp::GetPropIndex => {
                                let inst = fetched.narrow::<{ RegOp::GetPropIndex as u8 }>();
                                crate::diagnostics::count!(dispatched_computed_property_ops);
                                crate::diagnostics::count!(computed_property_reads);
                                let raw = inst.raw();
                                let tables = frame.tables();
                                if inline_props::try_fast_get_index(
                                    regs.as_slice_mut(&tables),
                                    active,
                                    raw.a,
                                    raw.b,
                                    raw.c,
                                    raw.imm as usize,
                                    raw.flags,
                                ) {
                                    break 'seq inst.step();
                                }
                                break 'dispatch;
                            }
                            RegOp::GetProp => {
                                let inst = fetched.narrow::<{ RegOp::GetProp as u8 }>();
                                crate::diagnostics::count!(dispatched_computed_property_ops);
                                crate::diagnostics::count!(computed_property_reads);
                                let raw = inst.raw();
                                if inline_props::try_fast_get_prop_dense_hot::<SLOW>(
                                    &mut regs, active, inst,
                                ) || {
                                    let tables = frame.tables();
                                    inline_props::try_fast_get_prop(
                                        regs.as_slice_mut(&tables),
                                        active,
                                        frame.meta(),
                                        raw.a,
                                        raw.b,
                                        raw.c,
                                        raw.flags,
                                    )
                                } {
                                    break 'seq inst.step();
                                }
                                break 'dispatch;
                            }
                            RegOp::SetProp => {
                                let inst = fetched.narrow::<{ RegOp::SetProp as u8 }>();
                                crate::diagnostics::count!(dispatched_computed_property_ops);
                                crate::diagnostics::count!(computed_property_writes);
                                let raw = inst.raw();
                                if inline_props::try_fast_set_prop_dense_hot::<SLOW>(
                                    &mut regs, active, inst,
                                ) || {
                                    let tables = frame.tables();
                                    inline_props::try_fast_set_prop(
                                        regs.as_slice_mut(&tables),
                                        active,
                                        frame.meta(),
                                        raw.a,
                                        raw.b,
                                        raw.c,
                                        raw.imm,
                                        raw.flags,
                                    )
                                } {
                                    break 'seq inst.step();
                                }
                                break 'dispatch;
                            }
                            RegOp::SetPropIndex => {
                                let inst = fetched.narrow::<{ RegOp::SetPropIndex as u8 }>();
                                crate::diagnostics::count!(dispatched_computed_property_ops);
                                crate::diagnostics::count!(computed_property_writes);
                                let raw = inst.raw();
                                let tables = frame.tables();
                                if inline_props::try_fast_set_index(
                                    regs.as_slice_mut(&tables),
                                    active,
                                    frame.meta(),
                                    raw.a,
                                    raw.b,
                                    raw.c,
                                    raw.imm as usize,
                                    raw.flags,
                                ) {
                                    break 'seq inst.step();
                                }
                                break 'dispatch;
                            }
                            RegOp::Call => {
                                let inst = fetched.narrow::<{ RegOp::Call as u8 }>();
                                crate::diagnostics::count!(dispatched_call_construct_ops);
                                let raw = inst.raw();
                                let argc = raw.imm as usize;
                                let discard = (raw.flags & 0x40) != 0;
                                let eff_dst = if discard { NO_REG } else { raw.a };
                                let callee_reg = inst.reg_b();
                                if regs
                                    .get(callee_reg)
                                    .as_function()
                                    .is_some_and(|f| f.native_entry.is_some())
                                {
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
                                } else if !SLOW {
                                    if ctx.allow_fast_calls()
                                        && let Some(nf) = ctx.try_fast_call_or_resolved(
                                            frame,
                                            pc.after_pc(),
                                            raw,
                                            false,
                                        )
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
                            RegOp::CallLocal => {
                                crate::diagnostics::count!(dispatched_call_construct_ops);
                                if !SLOW {
                                    if ctx.allow_fast_calls()
                                        && let Some(nf) = ctx.try_fast_call_local(
                                            frame,
                                            pc.after_pc(),
                                            pc.inst_ref(),
                                        )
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
                                    if ctx.allow_fast_calls()
                                        && let Some(nf) = ctx.try_fast_call_global(
                                            frame,
                                            pc.after_pc(),
                                            pc.inst_ref(),
                                        )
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
                                break 'dispatch;
                            }
                            RegOp::CallResolved => {
                                let inst = fetched.narrow::<{ RegOp::CallResolved as u8 }>();
                                crate::diagnostics::count!(dispatched_call_construct_ops);
                                let raw = inst.raw();
                                let argc = raw.imm as usize;
                                let discard = (raw.flags & 0x40) != 0;
                                let eff_dst = if discard { NO_REG } else { raw.a };
                                let tables = frame.tables();
                                if regs
                                    .get_checked(raw.b as usize + 1, &tables)
                                    .and_then(Value::as_function)
                                    .is_some_and(|f| f.native_entry.is_some())
                                {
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
                                } else if !SLOW {
                                    if ctx.allow_fast_calls()
                                        && let Some(nf) = ctx.try_fast_call_or_resolved(
                                            frame,
                                            pc.after_pc(),
                                            raw,
                                            true,
                                        )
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
                            RegOp::CallResolvedGuardedMathUnary => {
                                let inst = fetched
                                    .narrow::<{ RegOp::CallResolvedGuardedMathUnary as u8 }>();
                                crate::diagnostics::count!(dispatched_call_construct_ops);
                                let raw = inst.raw();
                                let tables = frame.tables();
                                if vm_call::try_guarded_math_unary_in_regs(
                                    regs.as_slice_mut(&tables),
                                    raw.a,
                                    raw.b,
                                ) {
                                    break 'seq inst.step();
                                }
                                break 'dispatch;
                            }
                            RegOp::Unary => {
                                let inst = fetched.narrow::<{ RegOp::Unary as u8 }>();
                                crate::diagnostics::count!(dispatched_numeric_ops);
                                if inline_data::try_number_unary(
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
                                if let Some(number) = regs.get(src).as_number() {
                                    if dst != src {
                                        frame_bank::store_number_slot(regs.get_mut(dst), number);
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
                                    frame_bank::store_number_slot(regs.get_mut(inst.reg_a()), next);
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
                                let tables = frame.tables();
                                if inline_specialized::try_add::<SLOW>(
                                    &mut regs,
                                    &tables,
                                    active,
                                    frame.meta(),
                                    inst,
                                ) {
                                    break 'seq inst.step();
                                }
                                break 'dispatch;
                            }
                            RegOp::Sub => {
                                let inst = fetched.narrow::<{ RegOp::Sub as u8 }>();
                                crate::diagnostics::count!(dispatched_numeric_ops);
                                let tables = frame.tables();
                                if inline_specialized::try_sub::<SLOW>(
                                    &mut regs,
                                    &tables,
                                    active,
                                    frame.meta(),
                                    inst,
                                ) {
                                    break 'seq inst.step();
                                }
                                break 'dispatch;
                            }
                            RegOp::Mul => {
                                let inst = fetched.narrow::<{ RegOp::Mul as u8 }>();
                                crate::diagnostics::count!(dispatched_numeric_ops);
                                let tables = frame.tables();
                                if inline_specialized::try_mul::<SLOW>(
                                    &mut regs,
                                    &tables,
                                    active,
                                    frame.meta(),
                                    inst,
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
                                    &mut regs,
                                    &tables,
                                    active,
                                    frame.meta(),
                                    tables.constants(),
                                    inst,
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
                                    &mut regs,
                                    &tables,
                                    active,
                                    frame.meta(),
                                    tables.constants(),
                                    inst,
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
                                let fast_ok = if both_local {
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
                                };
                                if fast_ok {
                                    if let (Some(left), Some(right)) =
                                        (regs.get(lhs).as_number(), regs.get(rhs).as_number())
                                    {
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
                                let tables = frame.tables();
                                if inline_data::try_binary_slow(
                                    regs.as_slice_mut(&tables),
                                    active,
                                    frame.meta(),
                                    dst.raw_u16(),
                                    lhs.raw_u16(),
                                    rhs.raw_u16(),
                                    flags,
                                ) {
                                    break 'seq inst.step();
                                }
                                break 'dispatch;
                            }
                            RegOp::BinaryConst => {
                                let inst = fetched.narrow::<{ RegOp::BinaryConst as u8 }>();
                                crate::diagnostics::count!(dispatched_numeric_ops);
                                let flags = inst.flags();
                                let lhs_local = (flags & FLAG_BIN_LHS_LOCAL) != 0;
                                let assign_dst = (flags & FLAG_BIN_ASSIGN_DST) != 0;
                                let op_code = flags & FLAG_BIN_OP_MASK;
                                let dst = inst.reg_a();
                                let lhs = inst.reg_b();
                                let const_idx = inst.const_c();
                                let fast_ok = if lhs_local {
                                    if assign_dst {
                                        active.fast_read_one_and_assign_hot(lhs.idx(), dst.idx())
                                    } else {
                                        active.fast_read_slot_hot(lhs.idx())
                                    }
                                } else {
                                    !assign_dst || active.fast_assign_slot_hot(dst.idx())
                                };
                                let tables = frame.tables();
                                if fast_ok {
                                    if let (Some(left), Some(right)) = (
                                        regs.get(lhs).as_number(),
                                        tables.const_at(const_idx).as_number(),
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
                                        flags,
                                    ) {
                                        break 'seq inst.step();
                                    }
                                    break 'dispatch;
                                }
                                if inline_data::try_binary_const_slow(
                                    regs.as_slice_mut(&tables),
                                    active,
                                    frame.meta(),
                                    tables.constants(),
                                    dst.raw_u16(),
                                    lhs.raw_u16(),
                                    const_idx.idx(),
                                    flags,
                                ) {
                                    break 'seq inst.step();
                                }
                                break 'dispatch;
                            }
                            RegOp::CmpLtJumpFalse => {
                                let inst = fetched.narrow::<{ RegOp::CmpLtJumpFalse as u8 }>();
                                crate::diagnostics::count!(dispatched_branch_return_ops);
                                let tables = frame.tables();
                                if let Some(cond) = inline_specialized::try_cmp_lt_jump_false::<SLOW>(
                                    &mut regs,
                                    &tables,
                                    active,
                                    frame.meta(),
                                    inst,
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
                                        &mut regs,
                                        &tables,
                                        active,
                                        frame.meta(),
                                        tables.constants(),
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
                            RegOp::CompareJumpFalse => {
                                let inst = fetched.narrow::<{ RegOp::CompareJumpFalse as u8 }>();
                                crate::diagnostics::count!(dispatched_branch_return_ops);
                                let tables = frame.tables();
                                if let Some(cond) = inline_data::try_compare_jump_false(
                                    &mut regs,
                                    &tables,
                                    active,
                                    frame.meta(),
                                    inst.reg_a(),
                                    inst.reg_b(),
                                    inst.reg_c(),
                                    inst.flags(),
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
                                if let Some(cond) = inline_data::try_compare_const_jump_false(
                                    &mut regs,
                                    &tables,
                                    active,
                                    frame.meta(),
                                    tables.constants(),
                                    inst.reg_a(),
                                    inst.reg_b(),
                                    inst.const_c(),
                                    inst.flags(),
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
                                let op = decode_binary_op(inst.flags());
                                let tables = frame.tables();
                                let cache = tables.global_cache_at(inst.global_cache_b());
                                if let Some(cond) = inline_data::try_compare_global_const_numbers(
                                    active,
                                    frame.meta(),
                                    tables.constants(),
                                    cache,
                                    inst.const_c().idx(),
                                    op,
                                ) {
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
                                let raw = inst.raw();
                                let tables = frame.tables();
                                if frame_meta::try_fast_new_function(
                                    regs.as_slice_mut(&tables),
                                    active,
                                    frame.meta(),
                                    raw.a,
                                    raw.imm as usize,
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
                                let raw = inst.raw();
                                let tables = frame.tables();
                                if inline_data::try_load_local_or_undefined(
                                    regs.as_slice_mut(&tables),
                                    active,
                                    frame.meta(),
                                    raw.a,
                                    raw.b as usize,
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
                                        let tables = frame.tables();
                                        let Some(t) = inline_data::try_jump_cond_slow(
                                            regs.as_slice_mut(&tables),
                                            active,
                                            frame.meta(),
                                            src.idx(),
                                            0,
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
                            RegOp::RequireCallable => {
                                let inst = fetched.narrow::<{ RegOp::RequireCallable as u8 }>();
                                crate::diagnostics::count!(dispatched_general_ops);
                                if regs.get(inst.reg_a()).as_function().is_some() {
                                    break 'seq inst.step();
                                }
                                break 'dispatch;
                            }
                            RegOp::Typeof
                            | RegOp::NewArray
                            | RegOp::NewConstArray
                            | RegOp::NewObjectLiteral
                            | RegOp::NewObjectDataLiteral
                            | RegOp::ForInKeyIsEnumerable => {
                                crate::diagnostics::count!(dispatched_general_ops);
                                let inst = fetched.narrow_inline_general();
                                let raw = inst.raw();
                                let tables = frame.tables();
                                if inline_data::try_inline_general_op(
                                    regs.as_slice_mut(&tables),
                                    frame.realm(),
                                    raw,
                                    &frame.bytecode().reg_code,
                                ) {
                                    break 'seq inst.step();
                                }
                                break 'dispatch;
                            }
                            RegOp::Return => {
                                crate::diagnostics::count!(dispatched_branch_return_ops);
                                if !SLOW
                                    && !frame.is_depth_zero()
                                    && let Some(nf) = ctx.try_fast_return(frame, pc.inst_ref())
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
