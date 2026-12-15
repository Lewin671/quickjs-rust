//! Extended Phase-1 in-dispatch trampolines for Stage B2:
//! - `ExecCtx::try_fast_new` (`RegOp::New`, ordinary constructors & base class
//!   constructors with zero or constant-only public fields),
//! - `HAS_INLINE_CELLS` capturing-closure inline cell initialization into
//!   `FrameStorage::cells` (under Invariant B7),
//! - `LAZY_ARGUMENTS` raw-argument tail staging in `regs[num_regs..num_regs + argc]`.
//!
//! Child module of `vm::unchecked`, inheriting `#![allow(unsafe_code)]` from
//! `vm::unchecked::mod`.

#[cfg(debug_assertions)]
use super::exec_frame::debug_assert_inst_in_frame;
use super::exec_frame::{
    ExecCtx, ExecFrameRef, PROMOTED_CALL_GUARD, decode_call_local_or_global, stage_call_local_args,
};
use super::exec_frame_calls::{move_args_5_to_8, move_args_many_cold};
use super::{AfterPc, OpInst};
use crate::binding::BindingCell;
use crate::bytecode::frame_bank::{
    CONSTRUCT, EXEC_STATIC_ACTIVE, EntryColdEnv, ExecFrame, INLINE_CELL_BASE_MASK, NO_AUX, PREFIX,
    RECEIVER, clear_slot, clear_slot_cold, pack_exec_tail, pack_inline_cell_prefix3,
    store_into_undefined_slot, unpack_inline_cell_base,
};
use crate::bytecode::ir::{Bytecode, FrameTemplate};
use crate::bytecode::reg_code::{NO_REG, RegInst, RegOp};
use crate::bytecode::vm_bindings::clone_local_value;
use crate::bytecode::vm_call_fast::{
    PLAN_CONSTRUCT_CONST_FIELDS, PLAN_CONSTRUCT_IN_DISPATCH, PLAN_HAS_INLINE_CELLS,
    PLAN_LAZY_ARGUMENTS, PLAN_NO_THIS, PLAN_UNKNOWN, resolve_frame_call_plan,
};
use crate::context::Realm;
use crate::{Function, Value};

impl<'c> ExecCtx<'c> {
    /// Initializes own Scope-0 captured `BindingCell`s into `FrameStorage::cells`
    /// for a newly staged `HAS_INLINE_CELLS` callee window.
    ///
    /// # Safety
    /// Caller must have verified `cells_next + tpl.cell_slots.len() <= self.cells_end`,
    /// staged positional parameters into `callee_regs_ptr`, and kept `prefix[3]`
    /// as `Value::undefined()`.
    #[inline(never)]
    pub(super) unsafe fn init_inline_cells_unchecked(
        &self,
        callee_regs_ptr: *mut Value,
        tpl: &FrameTemplate,
        bc: &Bytecode,
    ) -> *const Option<BindingCell> {
        // SAFETY: Caller verified `cells_next + cell_count <= self.cells_end`
        // and valid `callee_regs_ptr` with `PREFIX` slots before it.
        unsafe {
            let cell_count = tpl.cell_slots.len();
            debug_assert!(cell_count > 0);
            let next_cell = &*self.cells_next;
            let cell_ptr = next_cell.get();
            debug_assert!(cell_ptr.add(cell_count) <= self.cells_end);
            next_cell.set(cell_ptr.add(cell_count));

            let cell_base = cell_ptr.offset_from(self.cells_base) as usize;
            debug_assert!((cell_base as u64) <= INLINE_CELL_BASE_MASK);
            store_into_undefined_slot(
                &mut *callee_regs_ptr.sub(PREFIX).add(3),
                pack_inline_cell_prefix3(cell_base, tpl.local_init_mask as u32),
            );

            for (cidx, &slot_u16) in tpl.cell_slots.iter().enumerate() {
                let slot = usize::from(slot_u16);
                let bit = 1_u128 << slot;
                let initial = if (tpl.cell_param_mask & bit) != 0 {
                    Some(std::ptr::replace(
                        callee_regs_ptr.add(slot),
                        Value::undefined(),
                    ))
                } else if (tpl.cell_hoisted_mask & bit) != 0 {
                    Some(Value::undefined())
                } else {
                    None
                };
                let meta = bc.binding_meta(slot).expect("inline cell binding metadata");
                let dst_cell = &mut *cell_ptr.add(cidx);
                debug_assert!(dst_cell.is_none());
                *dst_cell = Some(BindingCell::with_metadata(meta, initial));
            }
            cell_ptr.cast_const()
        }
    }

    /// Releases a returning `HAS_INLINE_CELLS` frame's inline cell slice back
    /// into `FrameStorage::cells` and clears `prefix[3]`.
    ///
    /// # Safety
    /// `cur` must be the top live `HAS_INLINE_CELLS` `ExecFrame` inside Phase 1.
    #[cold]
    #[inline(never)]
    pub(super) unsafe fn release_inline_cells_on_return(
        &self,
        cur: &ExecFrame,
        regs_base: *mut Value,
    ) {
        // SAFETY: `cur` is the top `HAS_INLINE_CELLS` frame; its cell slice lies
        // at the top of `storage.cells[..cells_next]`.
        unsafe {
            let prefix3 = &mut *regs_base.sub(PREFIX).add(3);
            let cell_base = unpack_inline_cell_base(prefix3);
            clear_slot(prefix3);
            let bc = &*cur.bytecode;
            let tpl = bc.frame_template().expect("HAS_INLINE_CELLS template");
            let count = tpl.cell_slots.len();
            let cell_ptr = self.cells_base.add(cell_base);
            debug_assert!(cell_ptr.add(count) <= self.cells_end);
            for cidx in 0..count {
                *cell_ptr.add(cidx) = None;
            }
            let next_cell = &*self.cells_next;
            if next_cell.get() == cell_ptr.add(count) {
                next_cell.set(cell_ptr);
            }
        }
    }

    /// Out-of-line Phase-1 push for `CallLocal` / `CallGlobal` targeting a
    /// `PLAN_HAS_INLINE_CELLS` or `PLAN_LAZY_ARGUMENTS` callee (5 GPR args).
    ///
    /// # Safety
    /// Caller verified `frame_ptr.add(1) < self.frame_limit`, `raw` operand
    /// bounds, `args_fast`, and `plain_call_admits_in_dispatch(&func, plan, cur.flags)`.
    #[inline(never)]
    pub(super) unsafe fn push_extended_call_local_or_global<'s>(
        &self,
        frame_ptr: *mut ExecFrame,
        after_pc: AfterPc<'s>,
        func: Function,
        raw: &RegInst,
    ) -> Option<ExecFrameRef<'s, 'c>> {
        let (arg0, arg1, argc, dst, _temp_flags) = decode_call_local_or_global(raw);
        let plan = func.frame_call_plan.get();
        debug_assert_ne!(plan, PLAN_UNKNOWN);
        // SAFETY: Caller verified frame/register bounds and plan eligibility.
        unsafe {
            let cur = &*frame_ptr;
            let cur_width = usize::from(cur.width);
            let regs_base = cur.regs_ptr;
            let next_ptr = frame_ptr.add(1);
            let has_inline_cells = (plan & PLAN_HAS_INLINE_CELLS) != 0;
            let lazy_args = (plan & PLAN_LAZY_ARGUMENTS) != 0;
            debug_assert!(func.bytecode.is_some());
            let bc = func.bytecode.as_deref().unwrap_unchecked();
            debug_assert!(bc.frame_template().is_some());
            let tpl = bc.frame_template().unwrap_unchecked();
            let num_regs = usize::from(tpl.num_registers);
            let callee_width = if lazy_args { num_regs + argc } else { num_regs };
            if callee_width > usize::from(u16::MAX) {
                return None;
            }
            let avail_slots = self.regs_end.offset_from(regs_base) as usize;
            let callee_rel = cur_width + PREFIX;
            if callee_rel + callee_width > avail_slots {
                return None;
            }
            if has_inline_cells {
                let cell_count = tpl.cell_slots.len();
                let next_cell = (*self.cells_next).get();
                let cell_base = next_cell.offset_from(self.cells_base) as usize;
                if self.cells_end.offset_from(next_cell) < cell_count as isize
                    || (cell_base as u64) > INLINE_CELL_BASE_MASK
                {
                    return None;
                }
            }

            self.flush_caller_active_before_push(frame_ptr);
            let callee_regs_ptr = regs_base.add(callee_rel);
            let (callee_flags, callee_active_ptr) =
                self.install_callee_active_and_flags(callee_regs_ptr, &func, tpl, plan);
            let bc_ptr = bc as *const Bytecode;
            let resume_pc = bc.reg_code.insts.as_ptr();
            let realm_ptr = func.creation_realm() as *const Realm;
            let tpl_ptr = tpl as *const FrameTemplate;
            let param_count = usize::from(tpl.param_count);
            let param_base = usize::from(tpl.contiguous_param_base);
            let written_ranges_hi = tpl.written_ranges_hi;
            let init_mask_lo = tpl.local_init_mask as u32;

            (*frame_ptr).resume_pc = after_pc.0;
            store_into_undefined_slot(&mut *callee_regs_ptr.sub(PREFIX), Value::function(func));

            let copy_count = argc.min(param_count);
            if lazy_args && argc >= 1 {
                if (raw.flags & crate::bytecode::reg_code::FLAG_CALL_CONTIGUOUS_TEMPS) != 0 {
                    for i in 0..argc {
                        store_into_undefined_slot(
                            &mut *callee_regs_ptr.add(num_regs + i),
                            clone_local_value(&*regs_base.add(arg0 + i)),
                        );
                    }
                } else {
                    store_into_undefined_slot(
                        &mut *callee_regs_ptr.add(num_regs),
                        clone_local_value(&*regs_base.add(arg0)),
                    );
                    if argc >= 2 {
                        store_into_undefined_slot(
                            &mut *callee_regs_ptr.add(num_regs + 1),
                            clone_local_value(&*regs_base.add(arg1)),
                        );
                    }
                }
            }
            debug_assert!(copy_count == 0 || param_base + copy_count <= num_regs);
            if (raw.flags & crate::bytecode::reg_code::FLAG_CALL_CONTIGUOUS_TEMPS) != 0 {
                super::exec_frame_calls::stage_contiguous_temp_args(
                    regs_base.add(arg0),
                    callee_regs_ptr.add(param_base),
                    argc,
                    copy_count,
                );
            } else {
                stage_call_local_args(
                    regs_base,
                    callee_regs_ptr,
                    param_base,
                    arg0,
                    arg1,
                    copy_count,
                    raw,
                );
            }

            let tail = if has_inline_cells {
                self.init_inline_cells_unchecked(callee_regs_ptr, &*tpl_ptr, &*bc_ptr)
                    .cast::<EntryColdEnv>()
            } else {
                let aux_or_written = if (callee_flags & EXEC_STATIC_ACTIVE) != 0 {
                    NO_AUX
                } else {
                    init_mask_lo
                };
                pack_exec_tail(written_ranges_hi, aux_or_written)
            };

            next_ptr.write(ExecFrame {
                regs_ptr: callee_regs_ptr,
                active_ptr: callee_active_ptr,
                resume_pc,
                bytecode: bc_ptr,
                realm: realm_ptr,
                tail,
                base: 0,
                pc: 0,
                flags: callee_flags,
                width: callee_width as u16,
                dst,
            });
            crate::diagnostics::count!(ordinary_call_attempts);
            crate::diagnostics::count!(direct_leaf_frames);
            crate::diagnostics::count!(same_vm_frame_entries);
            crate::diagnostics::count!(in_dispatch_fast_calls);
            Some(ExecFrameRef::from_ptr(next_ptr))
        }
    }

    /// Out-of-line Phase-1 push for `Call` / `CallResolved` targeting a
    /// `PLAN_HAS_INLINE_CELLS` or `PLAN_LAZY_ARGUMENTS` callee.
    ///
    /// # Safety
    /// Caller verified `frame_ptr.add(1) < self.frame_limit`, `raw` operand bounds,
    /// `PLAN_IN_DISPATCH`, `lexical_scope_proof == 0`, and receiver checks.
    #[inline(never)]
    pub(super) unsafe fn push_extended_call_or_resolved<'s>(
        &self,
        frame_ptr: *mut ExecFrame,
        after_pc: AfterPc<'s>,
        raw: &RegInst,
        resolved: bool,
        plan: u16,
    ) -> Option<ExecFrameRef<'s, 'c>> {
        let argc = raw.imm as usize;
        let discard = (raw.flags & 0x40) != 0;
        let dst = if discard { NO_REG } else { raw.a };
        let base_reg = usize::from(raw.b);
        let callee_reg = if resolved { base_reg + 1 } else { base_reg };
        let arg_start = callee_reg + 1;
        let has_inline_cells = (plan & PLAN_HAS_INLINE_CELLS) != 0;
        let lazy_args = (plan & PLAN_LAZY_ARGUMENTS) != 0;
        // SAFETY: Preconditions established by `try_fast_call_or_resolved`.
        unsafe {
            let cur = &*frame_ptr;
            let cur_width = usize::from(cur.width);
            let regs_base = cur.regs_ptr;
            let next_ptr = frame_ptr.add(1);
            let func = (*regs_base.add(callee_reg)).as_function()?;
            debug_assert!(func.bytecode.is_some());
            let bc = func.bytecode.as_deref().unwrap_unchecked();
            debug_assert!(bc.frame_template().is_some());
            let tpl = bc.frame_template().unwrap_unchecked();
            let num_regs = usize::from(tpl.num_registers);
            let callee_width = if lazy_args { num_regs + argc } else { num_regs };
            if callee_width > usize::from(u16::MAX) {
                return None;
            }
            let avail_slots = self.regs_end.offset_from(regs_base) as usize;
            let callee_rel = cur_width + PREFIX;
            if callee_rel + callee_width > avail_slots {
                return None;
            }
            if has_inline_cells {
                let cell_count = tpl.cell_slots.len();
                let next_cell = (*self.cells_next).get();
                let cell_base = next_cell.offset_from(self.cells_base) as usize;
                if self.cells_end.offset_from(next_cell) < cell_count as isize
                    || (cell_base as u64) > INLINE_CELL_BASE_MASK
                {
                    return None;
                }
            }

            self.flush_caller_active_before_push(frame_ptr);
            let callee_regs_ptr = regs_base.add(callee_rel);
            let callee_bc_ptr = bc as *const Bytecode;
            let callee_resume_pc = bc.reg_code.insts.as_ptr();
            let tpl_ptr = tpl as *const FrameTemplate;
            let param_count = usize::from(tpl.param_count);
            let param_base = usize::from(tpl.contiguous_param_base);

            (*frame_ptr).resume_pc = after_pc.0;
            let callee_val = std::ptr::replace(regs_base.add(callee_reg), Value::undefined());
            let prefix0_ptr = callee_regs_ptr.sub(PREFIX);
            store_into_undefined_slot(&mut *prefix0_ptr, callee_val);

            let mut recv_flag = 0_u32;
            if resolved {
                if (plan & PLAN_NO_THIS) == 0 {
                    let recv = std::ptr::replace(regs_base.add(base_reg), Value::undefined());
                    if !recv.is_undefined() {
                        store_into_undefined_slot(&mut *callee_regs_ptr.sub(PREFIX - 1), recv);
                        recv_flag = RECEIVER;
                    } else {
                        std::mem::forget(recv);
                    }
                } else {
                    clear_slot_cold(&mut *regs_base.add(base_reg));
                }
            }

            let src_args = regs_base.add(arg_start);
            let copy_count = argc.min(param_count);
            if lazy_args && argc > 0 {
                let raw_dst = callee_regs_ptr.add(num_regs);
                for i in 0..argc {
                    store_into_undefined_slot(
                        &mut *raw_dst.add(i),
                        clone_local_value(&*src_args.add(i)),
                    );
                }
            }
            let dst_args = callee_regs_ptr.add(param_base);
            for i in 0..copy_count {
                let v = std::ptr::replace(src_args.add(i), Value::undefined());
                store_into_undefined_slot(&mut *dst_args.add(i), v);
            }
            for i in copy_count..argc {
                clear_slot(&mut *src_args.add(i));
            }

            let callee_func = (*prefix0_ptr).as_function().unwrap_unchecked();
            let tpl_ref = &*tpl_ptr;
            let (mut callee_flags, callee_active_ptr) =
                self.install_callee_active_and_flags(callee_regs_ptr, callee_func, tpl_ref, plan);
            callee_flags |= recv_flag;
            let realm = callee_func.creation_realm();

            let tail = if has_inline_cells {
                self.init_inline_cells_unchecked(callee_regs_ptr, tpl_ref, &*callee_bc_ptr)
                    .cast::<EntryColdEnv>()
            } else {
                let aux_or_written = if (callee_flags & EXEC_STATIC_ACTIVE) != 0 {
                    NO_AUX
                } else {
                    tpl_ref.local_init_mask as u32
                };
                pack_exec_tail(tpl_ref.written_ranges_hi, aux_or_written)
            };

            next_ptr.write(ExecFrame {
                regs_ptr: callee_regs_ptr,
                active_ptr: callee_active_ptr,
                resume_pc: callee_resume_pc,
                bytecode: callee_bc_ptr,
                realm: realm as *const Realm,
                tail,
                base: 0,
                pc: 0,
                flags: callee_flags,
                width: callee_width as u16,
                dst,
            });
            crate::diagnostics::count!(ordinary_call_attempts);
            crate::diagnostics::count!(direct_leaf_frames);
            crate::diagnostics::count!(same_vm_frame_entries);
            crate::diagnostics::count!(in_dispatch_fast_calls);
            Some(ExecFrameRef::from_ptr(next_ptr))
        }
    }

    /// Out-of-line Phase-1 in-dispatch `RegOp::New` trampoline pushing
    /// constructor `ExecFrame`s directly onto `storage.frames` (Invariant B7).
    ///
    /// Admits ordinary JS constructors and base class constructors with zero or
    /// constant-only public fields; derived constructors, proxies, bound
    /// constructors, non-constructors, `new.target` readers, and non-constant
    /// field initializers return `None` before mutating any caller register so
    /// Phase 2 handles them with exact ECMA-262 `[[Construct]]` semantics.
    #[inline(never)]
    pub(in crate::bytecode::vm) fn try_fast_new<'s>(
        &self,
        frame: ExecFrameRef<'s, 'c>,
        after_pc: AfterPc<'s>,
        inst: OpInst<'s, 'c, { RegOp::New as u8 }>,
    ) -> Option<ExecFrameRef<'s, 'c>> {
        let raw = inst.raw();
        let frame_ptr = frame.ptr.as_ptr();
        #[cfg(debug_assertions)]
        // SAFETY: `frame_ptr` is a live `ExecFrame` with valid `bytecode`.
        unsafe {
            debug_assert_inst_in_frame(frame_ptr, raw);
        }
        // SAFETY: `frame_ptr` is within `[frame_base, frames_cap)`.
        let next_ptr = unsafe { frame_ptr.add(1) };
        if self.interrupt_state.get() != 0 || next_ptr >= self.frame_limit {
            return None;
        }
        let argc = raw.imm as usize;
        let discard = (raw.flags & 0x40) != 0;
        let dst = if discard { NO_REG } else { raw.a };
        let base_reg = usize::from(raw.b);
        let arg_start = base_reg + 1;
        // SAFETY: `next_ptr < self.frame_limit` lies in `storage.frames` spare
        // capacity; `VerifiedInsts::verify_with_static_proof` proved
        // `base_reg + 1 + argc <= cur.width` and `dst < cur.width`.
        unsafe {
            let cur = &*frame_ptr;
            if (cur.flags & PROMOTED_CALL_GUARD) != 0 {
                return None;
            }
            let cur_width = usize::from(cur.width);
            debug_assert!(arg_start + argc <= cur_width);
            debug_assert!(dst == NO_REG || usize::from(dst) < cur_width);
            let regs_base = cur.regs_ptr;
            let func = (*regs_base.add(base_reg)).as_function()?;
            let mut plan = func.frame_call_plan.get();
            if plan == PLAN_UNKNOWN {
                plan = resolve_frame_call_plan(func);
            }
            if (plan & PLAN_CONSTRUCT_IN_DISPATCH) == 0 {
                return None;
            }
            debug_assert_eq!(func.lexical_scope_proof.get(), 0);

            debug_assert!(func.bytecode.is_some());
            // SAFETY: `PLAN_CONSTRUCT_IN_DISPATCH` is set only when `func.bytecode`
            // and `FrameTemplate` are both present (`resolve_frame_call_plan`).
            let bc = func.bytecode.as_deref().unwrap_unchecked();
            debug_assert!(bc.frame_template().is_some());
            let tpl = bc.frame_template().unwrap_unchecked();

            let has_inline_cells = (plan & PLAN_HAS_INLINE_CELLS) != 0;
            let lazy_args = (plan & PLAN_LAZY_ARGUMENTS) != 0;
            let num_regs = usize::from(tpl.num_registers);
            let callee_width = if lazy_args { num_regs + argc } else { num_regs };
            if callee_width > usize::from(u16::MAX) {
                return None;
            }
            let avail_slots = self.regs_end.offset_from(regs_base) as usize;
            let callee_rel = cur_width + PREFIX;
            if callee_rel + callee_width > avail_slots {
                return None;
            }
            if has_inline_cells {
                let cell_count = tpl.cell_slots.len();
                let next_cell = (*self.cells_next).get();
                let cell_base = next_cell.offset_from(self.cells_base) as usize;
                if self.cells_end.offset_from(next_cell) < cell_count as isize
                    || (cell_base as u64) > INLINE_CELL_BASE_MASK
                {
                    return None;
                }
            }

            // Allocate receiver and install constant-only public fields BEFORE
            // mutating any caller register so any miss falls back cleanly.
            let instance = func.direct_instance_receiver(func.creation_realm().atoms())?;
            if (plan & PLAN_CONSTRUCT_CONST_FIELDS) != 0
                && !crate::function::try_install_constant_public_fields(func, &instance)
            {
                return None;
            }

            // Committed to in-dispatch `New` push.
            self.flush_caller_active_before_push(frame_ptr);
            let callee_regs_ptr = regs_base.add(callee_rel);
            let callee_bc_ptr = bc as *const Bytecode;
            let callee_resume_pc = bc.reg_code.insts.as_ptr();
            let tpl_ptr = tpl as *const FrameTemplate;
            let param_count = usize::from(tpl.param_count);
            let param_base = usize::from(tpl.contiguous_param_base);

            (*frame_ptr).resume_pc = after_pc.0;
            let callee_val = std::ptr::replace(regs_base.add(base_reg), Value::undefined());
            let prefix0_ptr = callee_regs_ptr.sub(PREFIX);
            store_into_undefined_slot(&mut *prefix0_ptr, callee_val);
            store_into_undefined_slot(
                &mut *callee_regs_ptr.sub(PREFIX - 1),
                Value::object(instance),
            );

            let src_args = regs_base.add(arg_start);
            let copy_count = argc.min(param_count);
            if lazy_args && argc > 0 {
                let raw_dst = callee_regs_ptr.add(num_regs);
                for i in 0..argc {
                    store_into_undefined_slot(
                        &mut *raw_dst.add(i),
                        clone_local_value(&*src_args.add(i)),
                    );
                }
            }
            let dst_args = callee_regs_ptr.add(param_base);
            if copy_count <= 4 {
                if copy_count >= 1 {
                    let a0 = std::ptr::replace(src_args, Value::undefined());
                    store_into_undefined_slot(&mut *dst_args, a0);
                    if copy_count >= 2 {
                        let a1 = std::ptr::replace(src_args.add(1), Value::undefined());
                        store_into_undefined_slot(&mut *dst_args.add(1), a1);
                        if copy_count >= 3 {
                            let a2 = std::ptr::replace(src_args.add(2), Value::undefined());
                            store_into_undefined_slot(&mut *dst_args.add(2), a2);
                            if copy_count == 4 {
                                let a3 = std::ptr::replace(src_args.add(3), Value::undefined());
                                store_into_undefined_slot(&mut *dst_args.add(3), a3);
                            }
                        }
                    }
                }
            } else if copy_count <= 8 {
                move_args_5_to_8(src_args, dst_args, copy_count);
            } else {
                move_args_many_cold(src_args, dst_args, copy_count);
            }
            if argc > copy_count {
                for i in copy_count..argc {
                    clear_slot(&mut *src_args.add(i));
                }
            }

            let callee_func = (*prefix0_ptr).as_function().unwrap_unchecked();
            let tpl_ref = &*tpl_ptr;
            let (mut callee_flags, callee_active_ptr) =
                self.install_callee_active_and_flags(callee_regs_ptr, callee_func, tpl_ref, plan);
            callee_flags |= CONSTRUCT | RECEIVER;
            let realm = callee_func.creation_realm();

            let tail = if has_inline_cells {
                self.init_inline_cells_unchecked(callee_regs_ptr, tpl_ref, &*callee_bc_ptr)
                    .cast::<EntryColdEnv>()
            } else {
                let aux_or_written = if (callee_flags & EXEC_STATIC_ACTIVE) != 0 {
                    NO_AUX
                } else {
                    tpl_ref.local_init_mask as u32
                };
                pack_exec_tail(tpl_ref.written_ranges_hi, aux_or_written)
            };

            next_ptr.write(ExecFrame {
                regs_ptr: callee_regs_ptr,
                active_ptr: callee_active_ptr,
                resume_pc: callee_resume_pc,
                bytecode: callee_bc_ptr,
                realm: realm as *const Realm,
                tail,
                base: 0,
                pc: 0,
                flags: callee_flags,
                width: callee_width as u16,
                dst,
            });
            crate::diagnostics::count!(ordinary_call_attempts);
            crate::diagnostics::count!(direct_leaf_frames);
            crate::diagnostics::count!(same_vm_frame_entries);
            crate::diagnostics::count!(in_dispatch_fast_calls);
            Some(ExecFrameRef::from_ptr(next_ptr))
        }
    }
}
