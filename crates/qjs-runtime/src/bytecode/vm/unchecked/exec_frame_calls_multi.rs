//! In-dispatch contiguous multi-argument (`argc >= 3`, `CALL_CONTIGUOUS_ARGS_TAG`)
//! call trampolines for `RegOp::CallLocal` and `RegOp::CallGlobal`.
//!
//! Child module of `vm::unchecked`, inheriting `#![allow(unsafe_code)]` from
//! `vm::unchecked::mod`.

use super::AfterPc;
use super::exec_frame::{
    ExecCtx, ExecFramePtr, ExecFrameRef, PROMOTED_CALL_GUARD, exec_frame_realm, fast_read_slot_128,
    plain_call_admits_in_dispatch,
};
use super::exec_frame_calls::{
    clear_extra_args_cold, move_args_5_to_8, move_args_many_cold, resolve_captured_caller_owner,
};
use crate::bytecode::frame_bank::{
    BORROWED_ANCESTOR_DELTA_MASK, BORROWED_ANCESTOR_FLAG, BORROWED_CALLER_UPVALUE_FLAG,
    BORROWED_GLOBAL_CACHE_FLAG, BORROWED_PAYLOAD_MASK, CONSTRUCT, EXEC_ENTRY_FRAME,
    EXEC_HAS_COLD_ENV, EXEC_IS_ROOT, EXEC_STATIC_ACTIVE, EntryColdEnv, ExecFrame,
    FAST_CAPTURED_CELLS, HAS_INLINE_CELLS, HAS_OWNER, INLINE_CELL_BASE_MASK, LAZY_ARGUMENTS,
    NO_AUX, PREFIX, PROMOTED_GLOBALS, RECEIVER, TARGET, pack_exec_tail, store_into_undefined_slot,
};
use crate::bytecode::global_binding_cache::{BorrowedStaticCallee, is_borrowed_static_eligible};
use crate::bytecode::ir::{Bytecode, FrameTemplate};
use crate::bytecode::reg_code::{CALL_CONTIGUOUS_ARGS_TAG, NO_REG, RegInst};
use crate::bytecode::vm::frame_access::ALL_LOCALS_FAST_READ;
use crate::bytecode::vm::inline_data::FrameMeta;
use crate::bytecode::vm::promoted_globals::promoted_slots_mask;
use crate::bytecode::vm_bindings::clone_local_value;
use crate::bytecode::vm_call_fast::{
    BorrowedCalleeAction, PLAN_GLOBAL_ISOLATED, PLAN_HAS_INLINE_CELLS, PLAN_LAZY_ARGUMENTS,
    PLAN_PLAIN_NO_RECV_FAST, PLAN_UNKNOWN, resolve_frame_call_plan,
};
use crate::context::Realm;
use crate::{Function, Value};

/// Moves `copy_count` contiguous call arguments (`<= argc`) from caller temp
/// slots `src_args..src_args + copy_count` into `dst_args..dst_args + copy_count`
/// (initialized to `Value::undefined()`), and clears any surplus caller temp
/// arguments in `src_args + copy_count .. src_args + argc`.
///
/// # Safety
/// `src_args..src_args.add(argc)` and `dst_args..dst_args.add(copy_count)` must
/// be non-overlapping valid `Value` ranges, `copy_count <= argc`, and
/// `dst_args..dst_args.add(copy_count)` must hold `Value::undefined()`.
#[inline(always)]
unsafe fn move_contiguous_args(
    src_args: *mut Value,
    dst_args: *mut Value,
    argc: usize,
    copy_count: usize,
) {
    debug_assert!(copy_count <= argc);
    // SAFETY: Caller verified non-overlapping valid ranges and `Undefined` dst slots.
    unsafe {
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
            clear_extra_args_cold(src_args.add(copy_count), argc - copy_count);
        }
    }
}

/// Leaf-safe contiguous argument move when `argc <= param_count` and
/// `argc <= 8` (zero out-of-line calls, zero surplus argument clears).
///
/// # Safety
/// `src_args..src_args.add(argc)` and `dst_args..dst_args.add(argc)` must be
/// non-overlapping valid `Value` ranges, `argc <= 8`, and destination slots
/// must hold `Value::undefined()`.
#[inline(always)]
unsafe fn move_contiguous_args_exact_le8(src_args: *mut Value, dst_args: *mut Value, argc: usize) {
    debug_assert!(argc <= 8);
    // SAFETY: Caller verified non-overlapping valid ranges and `Undefined` dst slots.
    unsafe {
        let mut k = 0;
        while k < argc {
            let v = std::ptr::replace(src_args.add(k), Value::undefined());
            store_into_undefined_slot(&mut *dst_args.add(k), v);
            k += 1;
        }
    }
}

impl<'c> ExecCtx<'c> {
    /// Cold tail-callable first-call warmer for `PLAN_UNKNOWN` contiguous calls
    /// so `try_fast_call_local_contiguous` stays free of non-tail `bl` calls.
    ///
    /// # Safety
    /// Same preconditions as [`Self::push_owned_contiguous`] except `func`'s
    /// `frame_call_plan` may be `PLAN_UNKNOWN`.
    #[cold]
    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    unsafe fn resolve_plan_and_push_contiguous<'s>(
        &self,
        frame_ptr: *mut ExecFrame,
        after_pc: AfterPc<'s>,
        func: Function,
        arg_start: usize,
        argc: usize,
        dst: u16,
    ) -> Option<ExecFrameRef<'s, 'c>> {
        let plan = resolve_frame_call_plan(&func);
        // SAFETY: Caller verified `frame_ptr` is live and operand bounds are valid.
        unsafe {
            if plain_call_admits_in_dispatch(&func, plan, (*frame_ptr).flags) {
                return self
                    .push_owned_contiguous(frame_ptr, after_pc, func, plan, arg_start, argc, dst);
            }
        }
        None
    }

    /// Zero-`Rc::clone` / zero-`Rc::drop` push for a `CALL_CONTIGUOUS_ARGS_TAG`
    /// `CallGlobal` targeting a rooted [`BorrowedStaticCallee`].
    ///
    /// # Safety
    /// Caller verified `frame_ptr.add(1) < self.frame_limit`, `arg_start + argc <= cur.width`,
    /// `dst == NO_REG || dst < cur.width`, and that `desc` is rooted by `aux_tag`.
    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    unsafe fn push_borrowed_static_contiguous<'s>(
        &self,
        frame_ptr: *mut ExecFrame,
        after_pc: AfterPc<'s>,
        desc: &BorrowedStaticCallee,
        aux_tag: u32,
        arg_start: usize,
        argc: usize,
        dst: u16,
    ) -> Option<ExecFrameRef<'s, 'c>> {
        debug_assert_ne!(aux_tag, NO_AUX);
        // SAFETY: Caller verified `frame_ptr` and argument bounds; `avail_slots`
        // is checked before mutating any callee register slot.
        unsafe {
            let cur = &*frame_ptr;
            if (cur.flags & PROMOTED_CALL_GUARD) != 0 && (desc.plan & PLAN_GLOBAL_ISOLATED) == 0 {
                return None;
            }
            let cur_width = usize::from(cur.width);
            debug_assert!(arg_start + argc <= cur_width);
            debug_assert!(dst == NO_REG || usize::from(dst) < cur_width);
            let callee_width = usize::from(desc.callee_width);
            let regs_base = cur.regs_ptr;
            let avail_slots = self.regs_end.offset_from(regs_base) as usize;
            let callee_rel = cur_width + PREFIX;
            if callee_rel + callee_width > avail_slots {
                return None;
            }
            self.flush_caller_active_before_push(frame_ptr);
            let next_ptr = frame_ptr.add(1);
            let callee_regs_ptr = regs_base.add(callee_rel);
            (*frame_ptr).resume_pc = after_pc.0;
            let copy_count = argc.min(usize::from(desc.param_count));
            let param_base = usize::from(desc.param_base);
            debug_assert!(copy_count == 0 || param_base + copy_count <= callee_width);
            move_contiguous_args(
                regs_base.add(arg_start),
                callee_regs_ptr.add(param_base),
                argc,
                copy_count,
            );
            next_ptr.write(ExecFrame {
                regs_ptr: callee_regs_ptr,
                active_ptr: desc.active_ptr,
                resume_pc: desc.resume_pc,
                bytecode: desc.bytecode,
                realm: desc.realm,
                tail: pack_exec_tail(desc.written_ranges_hi, aux_tag),
                base: 0,
                pc: 0,
                flags: desc.callee_flags,
                width: desc.callee_width,
                dst,
            });
            crate::diagnostics::count!(ordinary_call_attempts);
            crate::diagnostics::count!(direct_leaf_frames);
            crate::diagnostics::count!(same_vm_frame_entries);
            crate::diagnostics::count!(in_dispatch_fast_calls);
            Some(ExecFrameRef::from_ptr(next_ptr))
        }
    }

    /// Push for a `CALL_CONTIGUOUS_ARGS_TAG` self-recursive call (`CallLocal`
    /// overflow fallback or `CallGlobal`) borrowing the ancestor `Function` via
    /// `borrowed_slot`.
    ///
    /// # Safety
    /// Caller verified `frame_ptr.add(1) < self.frame_limit`, `cur` is a
    /// non-entry static-active self-recursive frame, and `arg_start + argc <= cur.width`.
    #[inline(never)]
    unsafe fn push_self_recursive_contiguous<'s>(
        &self,
        frame_ptr: *mut ExecFrame,
        after_pc: AfterPc<'s>,
        borrowed_slot: u32,
        arg_start: usize,
        argc: usize,
        dst: u16,
    ) -> Option<ExecFrameRef<'s, 'c>> {
        // SAFETY: Caller verified `frame_ptr`, self-recursion invariants, and arg bounds.
        unsafe {
            let cur = &*frame_ptr;
            let cur_bc = &*cur.bytecode;
            let tpl = cur_bc.frame_template().unwrap_unchecked();
            let regs_base = cur.regs_ptr;
            let callee_width = usize::from(cur.width);
            debug_assert!(arg_start + argc <= callee_width);
            debug_assert!(dst == NO_REG || usize::from(dst) < callee_width);
            let avail_slots = self.regs_end.offset_from(regs_base) as usize;
            let callee_rel = callee_width + PREFIX;
            if callee_rel + callee_width > avail_slots {
                return None;
            }
            let next_ptr = frame_ptr.add(1);
            let callee_regs_ptr = regs_base.add(callee_rel);
            (*frame_ptr).resume_pc = after_pc.0;
            let copy_count = argc.min(usize::from(tpl.param_count));
            let param_base = usize::from(tpl.contiguous_param_base);
            debug_assert!(copy_count == 0 || param_base + copy_count <= callee_width);
            move_contiguous_args(
                regs_base.add(arg_start),
                callee_regs_ptr.add(param_base),
                argc,
                copy_count,
            );
            debug_assert_eq!(cur.flags & EXEC_ENTRY_FRAME, 0);
            let wr_hi = (cur.tail.addr() as u64) & !0xFFFF_FFFF_u64;
            next_ptr.write(ExecFrame {
                regs_ptr: callee_regs_ptr,
                active_ptr: cur.active_ptr,
                resume_pc: cur_bc.reg_code.insts.as_ptr(),
                bytecode: cur.bytecode,
                realm: cur.realm,
                tail: pack_exec_tail(wr_hi, borrowed_slot),
                base: 0,
                pc: 0,
                flags: cur.flags & !(EXEC_IS_ROOT | RECEIVER | TARGET),
                width: cur.width,
                dst,
            });
            crate::diagnostics::count!(ordinary_call_attempts);
            crate::diagnostics::count!(direct_leaf_frames);
            crate::diagnostics::count!(same_vm_frame_entries);
            crate::diagnostics::count!(in_dispatch_fast_calls);
            Some(ExecFrameRef::from_ptr(next_ptr))
        }
    }

    /// Push for a `CALL_CONTIGUOUS_ARGS_TAG` owned JS callee (`PLAN_IN_DISPATCH`,
    /// including `PLAN_HAS_INLINE_CELLS` and `PLAN_LAZY_ARGUMENTS`).
    ///
    /// # Safety
    /// Caller verified `frame_ptr.add(1) < self.frame_limit`, `arg_start + argc <= cur.width`,
    /// `dst == NO_REG || dst < cur.width`, and `plain_call_admits_in_dispatch(&func, plan, cur.flags)`.
    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    unsafe fn push_owned_contiguous<'s>(
        &self,
        frame_ptr: *mut ExecFrame,
        after_pc: AfterPc<'s>,
        func: Function,
        plan: u16,
        arg_start: usize,
        argc: usize,
        dst: u16,
    ) -> Option<ExecFrameRef<'s, 'c>> {
        debug_assert_ne!(plan, PLAN_UNKNOWN);
        let has_inline_cells = (plan & PLAN_HAS_INLINE_CELLS) != 0;
        let lazy_args = (plan & PLAN_LAZY_ARGUMENTS) != 0;
        // SAFETY: Caller verified bounds and admission; `avail_slots` & `cells` checked before writes.
        unsafe {
            let cur = &*frame_ptr;
            let cur_width = usize::from(cur.width);
            debug_assert!(arg_start + argc <= cur_width);
            debug_assert!(dst == NO_REG || usize::from(dst) < cur_width);
            let regs_base = cur.regs_ptr;
            let next_ptr = frame_ptr.add(1);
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
            let src_args = regs_base.add(arg_start);
            if lazy_args {
                for k in 0..argc {
                    store_into_undefined_slot(
                        &mut *callee_regs_ptr.add(num_regs + k),
                        clone_local_value(&*src_args.add(k)),
                    );
                }
            }
            let copy_count = argc.min(param_count);
            debug_assert!(copy_count == 0 || param_base + copy_count <= num_regs);
            move_contiguous_args(src_args, callee_regs_ptr.add(param_base), argc, copy_count);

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

    /// Out-of-line in-dispatch `CallLocal` trampoline for `CALL_CONTIGUOUS_ARGS_TAG`
    /// (`argc >= 3`, contiguous moved temp arguments starting at `raw.c`).
    ///
    /// # Safety
    /// Caller verified `frame_ptr` is a live `ExecFrame` within `[frame_base, frames_cap)`
    /// and `raw` is a verified `RegOp::CallLocal` with `(raw.flags & 0x03) == CALL_CONTIGUOUS_ARGS_TAG`.
    // SAFETY: `.qjs_hot.*` is an executable text section merged into `.text.qjs_hot`.
    #[cfg_attr(
        all(target_os = "linux", not(debug_assertions), not(test)),
        unsafe(link_section = ".qjs_hot.150_call_local_contig")
    )]
    #[inline(never)]
    pub(super) unsafe fn try_fast_call_local_contiguous<'s>(
        &self,
        frame_ptr: *mut ExecFrame,
        after_pc: AfterPc<'s>,
        raw: &RegInst,
    ) -> Option<ExecFrameRef<'s, 'c>> {
        debug_assert_eq!(raw.flags & 0x03, CALL_CONTIGUOUS_ARGS_TAG);
        // SAFETY: `frame_ptr` is within `[frame_base, frames_cap)`.
        let next_ptr = unsafe { frame_ptr.add(1) };
        if self.interrupt_state.get() != 0 || next_ptr >= self.frame_limit {
            return None;
        }
        let callee_slot = usize::from(raw.b);
        let arg_start = usize::from(raw.c);
        let argc = raw.imm as usize;
        let dst = if (raw.flags & 0x40) != 0 {
            NO_REG
        } else {
            raw.a
        };
        // SAFETY: Caller verified `frame_ptr` and `raw` bounds (disjoint `callee_slot`
        // from `[raw.a, arg_start + argc)` proven by `verify_call_or_method_inst`).
        unsafe {
            let cur = &*frame_ptr;
            let cur_width = usize::from(cur.width);
            debug_assert!(callee_slot < cur_width);
            debug_assert!(arg_start + argc <= cur_width);
            debug_assert!(dst == NO_REG || usize::from(dst) < cur_width);
            let active_ref = &*cur.active_ptr;
            if (active_ref.fast_local_flags & ALL_LOCALS_FAST_READ) != 0
                || fast_read_slot_128(active_ref, callee_slot)
            {
                let regs_base = cur.regs_ptr;
                let callee_val_ptr = regs_base.add(callee_slot) as *const Value;
                let func = (*callee_val_ptr).as_function()?;
                if func.native_entry.is_some() {
                    return None;
                }
                let plan = func.frame_call_plan.get();
                if plan == PLAN_UNKNOWN {
                    return self.resolve_plan_and_push_contiguous(
                        frame_ptr,
                        after_pc,
                        func.clone(),
                        arg_start,
                        argc,
                        dst,
                    );
                }
                if (plan & PLAN_PLAIN_NO_RECV_FAST) == 0 {
                    if plain_call_admits_in_dispatch(func, plan, cur.flags) {
                        return self.push_owned_contiguous(
                            frame_ptr,
                            after_pc,
                            func.clone(),
                            plan,
                            arg_start,
                            argc,
                            dst,
                        );
                    }
                    return None;
                }
                if (cur.flags & PROMOTED_CALL_GUARD) != 0 && (plan & PLAN_GLOBAL_ISOLATED) == 0 {
                    return None;
                }
                debug_assert_eq!(func.lexical_scope_proof.get(), 0);
                let bc = func.bytecode.as_deref().unwrap_unchecked();
                let tpl = bc.frame_template().unwrap_unchecked();
                let callee_width = usize::from(tpl.num_registers);
                let avail_slots = self.regs_end.offset_from(regs_base) as usize;
                let callee_rel = cur_width + PREFIX;
                if callee_rel + callee_width > avail_slots {
                    return None;
                }
                let callee_active_ptr = func.fast_active_ptr.get();
                let callee_flags = func.fast_exec_flags.get();
                let param_count = usize::from(tpl.param_count);
                if (cur.flags & (EXEC_STATIC_ACTIVE | EXEC_ENTRY_FRAME)) == 0
                    || callee_active_ptr.is_null()
                    || argc > param_count
                    || argc > 8
                {
                    return self.push_owned_contiguous(
                        frame_ptr,
                        after_pc,
                        func.clone(),
                        plan,
                        arg_start,
                        argc,
                        dst,
                    );
                }
                let callee_regs_ptr = regs_base.add(callee_rel);
                (*frame_ptr).resume_pc = after_pc.0;
                let param_base = usize::from(tpl.contiguous_param_base);
                debug_assert!(argc == 0 || param_base + argc <= callee_width);
                move_contiguous_args_exact_le8(
                    regs_base.add(arg_start),
                    callee_regs_ptr.add(param_base),
                    argc,
                );
                let realm = func.creation_realm();
                debug_assert_ne!(callee_flags & EXEC_STATIC_ACTIVE, 0);
                next_ptr.write(ExecFrame {
                    regs_ptr: callee_regs_ptr,
                    active_ptr: callee_active_ptr,
                    resume_pc: bc.reg_code.insts.as_ptr(),
                    bytecode: bc as *const Bytecode,
                    realm: realm as *const Realm,
                    tail: pack_exec_tail(tpl.written_ranges_hi, callee_slot as u32),
                    base: 0,
                    pc: 0,
                    flags: callee_flags,
                    width: tpl.num_registers,
                    dst,
                });
                crate::diagnostics::count!(ordinary_call_attempts);
                crate::diagnostics::count!(direct_leaf_frames);
                crate::diagnostics::count!(same_vm_frame_entries);
                crate::diagnostics::count!(in_dispatch_fast_calls);
                return Some(ExecFrameRef::from_ptr(next_ptr));
            }

            if (cur.flags & FAST_CAPTURED_CELLS) != 0
                && let Some(&idx) = (&*cur.bytecode).fast_received_index.get(callee_slot)
                && idx != u8::MAX
                && let Some((owner, next_self_rec_slot)) = resolve_captured_caller_owner(frame_ptr)
                && let Some(cell) = owner.upvalues.get(usize::from(idx))
            {
                const SELF_REC_MASK: u32 = EXEC_STATIC_ACTIVE
                    | EXEC_ENTRY_FRAME
                    | EXEC_HAS_COLD_ENV
                    | HAS_INLINE_CELLS
                    | LAZY_ARGUMENTS
                    | CONSTRUCT
                    | HAS_OWNER
                    | PROMOTED_CALL_GUARD;
                let guard = cell.borrow_state();
                if let crate::binding::BindingState::Initialized(val) = &*guard
                    && let Some(f) = val.as_function()
                {
                    let plan = f.frame_call_plan.get();
                    if plan == PLAN_UNKNOWN {
                        let func = f.clone();
                        drop(guard);
                        return self.resolve_plan_and_push_contiguous(
                            frame_ptr, after_pc, func, arg_start, argc, dst,
                        );
                    }
                    let cur_bc = &*cur.bytecode;
                    let regs_base = cur.regs_ptr;
                    let avail_slots = self.regs_end.offset_from(regs_base) as usize;
                    let callee_rel = cur_width + PREFIX;
                    if next_self_rec_slot != NO_AUX
                        && (cur.flags & SELF_REC_MASK) == EXEC_STATIC_ACTIVE
                        && f.address() == owner.address()
                        && (plan & PLAN_PLAIN_NO_RECV_FAST) != 0
                    {
                        let tpl = cur_bc.frame_template().unwrap_unchecked();
                        let param_count = usize::from(tpl.param_count);
                        if callee_rel + cur_width > avail_slots {
                            drop(guard);
                            return None;
                        }
                        if argc <= param_count && argc <= 8 {
                            drop(guard);
                            let callee_regs_ptr = regs_base.add(callee_rel);
                            (*frame_ptr).resume_pc = after_pc.0;
                            let param_base = usize::from(tpl.contiguous_param_base);
                            debug_assert!(argc == 0 || param_base + argc <= cur_width);
                            move_contiguous_args_exact_le8(
                                regs_base.add(arg_start),
                                callee_regs_ptr.add(param_base),
                                argc,
                            );
                            debug_assert_eq!(cur.flags & EXEC_ENTRY_FRAME, 0);
                            let wr_hi = (cur.tail.addr() as u64) & !0xFFFF_FFFF_u64;
                            next_ptr.write(ExecFrame {
                                regs_ptr: callee_regs_ptr,
                                active_ptr: cur.active_ptr,
                                resume_pc: cur_bc.reg_code.insts.as_ptr(),
                                bytecode: cur.bytecode,
                                realm: cur.realm,
                                tail: pack_exec_tail(wr_hi, next_self_rec_slot),
                                base: 0,
                                pc: 0,
                                flags: cur.flags & !(EXEC_IS_ROOT | RECEIVER | TARGET),
                                width: cur.width,
                                dst,
                            });
                            crate::diagnostics::count!(ordinary_call_attempts);
                            crate::diagnostics::count!(direct_leaf_frames);
                            crate::diagnostics::count!(same_vm_frame_entries);
                            crate::diagnostics::count!(in_dispatch_fast_calls);
                            return Some(ExecFrameRef::from_ptr(next_ptr));
                        }
                        drop(guard);
                        return self.push_self_recursive_contiguous(
                            frame_ptr,
                            after_pc,
                            next_self_rec_slot,
                            arg_start,
                            argc,
                            dst,
                        );
                    }
                    if plain_call_admits_in_dispatch(f, plan, cur.flags) {
                        if (plan & (PLAN_HAS_INLINE_CELLS | PLAN_LAZY_ARGUMENTS)) == 0 {
                            let callee_active_ptr = f.fast_active_ptr.get();
                            let callee_flags = f.fast_exec_flags.get();
                            let bc = f.bytecode.as_deref().unwrap_unchecked();
                            let tpl = bc.frame_template().unwrap_unchecked();
                            let callee_width = usize::from(tpl.num_registers);
                            let param_count = usize::from(tpl.param_count);
                            if callee_rel + callee_width > avail_slots {
                                drop(guard);
                                return None;
                            }
                            if (cur.flags & (EXEC_STATIC_ACTIVE | EXEC_ENTRY_FRAME)) != 0
                                && !callee_active_ptr.is_null()
                                && argc <= param_count
                                && argc <= 8
                            {
                                let callee_regs_ptr = regs_base.add(callee_rel);
                                let can_borrow =
                                    is_borrowed_static_eligible(plan, callee_flags, tpl)
                                        && ((plan & PLAN_GLOBAL_ISOLATED) != 0
                                            || (callee_slot < 64
                                                && (cur_bc.stable_readonly_upvalue_slots
                                                    & (1_u64 << callee_slot))
                                                    != 0)
                                            || cell.is_permanently_immutable());
                                let aux_tag = if can_borrow {
                                    BORROWED_CALLER_UPVALUE_FLAG | u32::from(idx)
                                } else {
                                    store_into_undefined_slot(
                                        &mut *callee_regs_ptr.sub(PREFIX),
                                        Value::function(f.clone()),
                                    );
                                    NO_AUX
                                };
                                let bc_ptr = bc as *const Bytecode;
                                let resume_pc = bc.reg_code.insts.as_ptr();
                                let realm_ptr = f.creation_realm() as *const Realm;
                                let param_base = usize::from(tpl.contiguous_param_base);
                                let written_ranges_hi = tpl.written_ranges_hi;
                                drop(guard);
                                (*frame_ptr).resume_pc = after_pc.0;
                                debug_assert!(argc == 0 || param_base + argc <= callee_width);
                                move_contiguous_args_exact_le8(
                                    regs_base.add(arg_start),
                                    callee_regs_ptr.add(param_base),
                                    argc,
                                );
                                debug_assert_ne!(callee_flags & EXEC_STATIC_ACTIVE, 0);
                                next_ptr.write(ExecFrame {
                                    regs_ptr: callee_regs_ptr,
                                    active_ptr: callee_active_ptr,
                                    resume_pc,
                                    bytecode: bc_ptr,
                                    realm: realm_ptr,
                                    tail: pack_exec_tail(written_ranges_hi, aux_tag),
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
                                return Some(ExecFrameRef::from_ptr(next_ptr));
                            }
                        }
                        let func = f.clone();
                        drop(guard);
                        return self.push_owned_contiguous(
                            frame_ptr, after_pc, func, plan, arg_start, argc, dst,
                        );
                    }
                }
                drop(guard);
            }
            None
        }
    }

    /// Out-of-line in-dispatch `CallGlobal` trampoline for `CALL_CONTIGUOUS_ARGS_TAG`
    /// (`argc >= 3`, contiguous moved temp arguments starting at `raw.b`).
    ///
    /// # Safety
    /// Caller verified `frame_ptr` is a live `ExecFrame` within `[frame_base, frames_cap)`
    /// and `raw` is a verified `RegOp::CallGlobal` with `(raw.flags & 0x03) == CALL_CONTIGUOUS_ARGS_TAG`.
    // SAFETY: `.qjs_hot.*` is an executable text section merged into `.text.qjs_hot`.
    #[cfg_attr(
        all(target_os = "linux", not(debug_assertions), not(test)),
        unsafe(link_section = ".qjs_hot.160_call_global_contig")
    )]
    #[inline(never)]
    pub(super) unsafe fn try_fast_call_global_contiguous<'s>(
        &self,
        frame_ptr: *mut ExecFrame,
        after_pc: AfterPc<'s>,
        raw: &RegInst,
    ) -> Option<ExecFrameRef<'s, 'c>> {
        debug_assert_eq!(raw.flags & 0x03, CALL_CONTIGUOUS_ARGS_TAG);
        // SAFETY: `frame_ptr` is within `[frame_base, frames_cap)`.
        let next_ptr = unsafe { frame_ptr.add(1) };
        if self.interrupt_state.get() != 0 || next_ptr >= self.frame_limit {
            return None;
        }
        let arg_start = usize::from(raw.b);
        let argc = usize::from(raw.c);
        let str_idx = raw.imm as usize;
        let dst = if (raw.flags & 0x40) != 0 {
            NO_REG
        } else {
            raw.a
        };
        // SAFETY: Caller verified `frame_ptr` and `raw` bounds (`verify_call_or_method_inst`).
        unsafe {
            let cur = &*frame_ptr;
            let active_ref = &*cur.active_ptr;
            let cur_bc = &*cur.bytecode;
            let caches = cur_bc.reg_code.global_caches();
            debug_assert!(str_idx < caches.len());
            let cache = caches.get_unchecked(str_idx);
            let meta = FrameMeta::from_exec_frame_ptr(ExecFramePtr::from_ptr(frame_ptr));
            if !meta.can_fast_read_global(active_ref, cache) {
                return None;
            }
            let action = if (cur.flags & PROMOTED_GLOBALS) != 0
                && cache.mirror_slot != NO_REG
                && usize::from(cache.mirror_slot) < 64
                && (promoted_slots_mask(active_ref) & (1_u64 << cache.mirror_slot)) != 0
            {
                let callee_val = &*cur.regs_ptr.add(usize::from(cache.mirror_slot));
                crate::bytecode::vm_call_fast::classify_borrowed_callee(callee_val)
            } else {
                let realm = exec_frame_realm(cur);
                match cache.load_global_call_target(realm, cur.bytecode)? {
                    crate::bytecode::global_binding_cache::GlobalCallTarget::SelfRecursive(
                        fn_addr,
                    ) => {
                        const SELF_REC_MASK: u32 = EXEC_STATIC_ACTIVE
                            | EXEC_ENTRY_FRAME
                            | EXEC_HAS_COLD_ENV
                            | HAS_INLINE_CELLS
                            | LAZY_ARGUMENTS
                            | CONSTRUCT
                            | HAS_OWNER
                            | PROMOTED_CALL_GUARD;
                        if (cur.flags & SELF_REC_MASK) == EXEC_STATIC_ACTIVE {
                            let cur_slot = cur.aux_or_written();
                            let borrowed_slot = if cur_slot == NO_AUX {
                                (*cur.regs_ptr.sub(PREFIX))
                                    .as_function()
                                    .is_some_and(|anc| anc.address() == fn_addr)
                                    .then_some(BORROWED_ANCESTOR_FLAG | 1)
                            } else if (cur_slot & BORROWED_ANCESTOR_FLAG) != 0 {
                                let d = cur_slot & BORROWED_ANCESTOR_DELTA_MASK;
                                let next_d = d + 1;
                                if next_d <= BORROWED_ANCESTOR_DELTA_MASK {
                                    let anc = &*frame_ptr.sub(d as usize);
                                    (*anc.regs_ptr.sub(PREFIX))
                                        .as_function()
                                        .is_some_and(|af| af.address() == fn_addr)
                                        .then_some(BORROWED_ANCESTOR_FLAG | next_d)
                                } else {
                                    None
                                }
                            } else {
                                None
                            };
                            if let Some(borrowed_slot) = borrowed_slot {
                                return self.push_self_recursive_contiguous(
                                    frame_ptr,
                                    after_pc,
                                    borrowed_slot,
                                    arg_start,
                                    argc,
                                    dst,
                                );
                            }
                        }
                        cache.load_borrowed_callee(realm)?
                    }
                    crate::bytecode::global_binding_cache::GlobalCallTarget::BorrowedPinned(
                        desc,
                    ) => {
                        if str_idx <= BORROWED_PAYLOAD_MASK as usize {
                            return self.push_borrowed_static_contiguous(
                                frame_ptr,
                                after_pc,
                                &desc,
                                BORROWED_GLOBAL_CACHE_FLAG | (str_idx as u32),
                                arg_start,
                                argc,
                                dst,
                            );
                        }
                        cache.load_borrowed_callee(realm)?
                    }
                    crate::bytecode::global_binding_cache::GlobalCallTarget::Action(action) => {
                        action
                    }
                }
            };
            match action {
                BorrowedCalleeAction::JsLeaf { func, plan } => {
                    if !plain_call_admits_in_dispatch(&func, plan, cur.flags) {
                        return None;
                    }
                    self.push_owned_contiguous(
                        frame_ptr, after_pc, func, plan, arg_start, argc, dst,
                    )
                }
                BorrowedCalleeAction::Native(_) | BorrowedCalleeAction::NotFast => None,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::Value;

    #[test]
    fn flattened_captured_calls_cover_self_rec_borrowed_owned_native_and_surplus_args() {
        let out = crate::eval(
            r#"
            (function () {
                const fl = Math.floor;
                const mx = Math.max;
                function add2(a, b) { return a + b; }
                function add6(a, b, c, d, e, f) { return add2(a + b + c, d + e + f); }
                function add7(a, b, c, d, e, f, g) { return add6(a + g, b, c, d, e, f); }
                function ack(m, n) {
                    if (m === 0) return n + 1;
                    if (n === 0) return ack(m - 1, 1);
                    return ack(m - 1, ack(m, n - 1));
                }
                function tak(x, y, z) {
                    if (y >= x) return z;
                    return tak(tak(x - 1, y, z), tak(y - 1, z, x), tak(z - 1, x, y));
                }
                function oneParam(a) { return a * 3; }
                let acc = 0;
                for (let i = 0; i < 40; i++) {
                    acc += fl(i + 0.7) + mx(i, 10);
                    acc += add2(i, i + 1);
                    acc += add7(1, 2, 3, 4, 5, 6, i);
                    // Surplus temp arguments (argc > param_count) on both 2-arg and contiguous paths.
                    acc += oneParam(i + 1, i + 2);
                    acc += oneParam(i + 1, i + 2, i + 3, i + 4);
                }
                const a = ack(3, 4);
                const t = tak(12, 8, 4);
                // Direct local-register contiguous call warming PLAN_UNKNOWN on first invocation.
                const local4 = function (a, b, c, d) { return (a ^ b) + (c ^ d); };
                let loc = 0;
                for (let i = 0; i < 20; i++) loc += local4(i, i + 1, i + 2, i + 3);
                return [acc, a, t, loc].join("|");
            })();
            "#,
        );
        assert_eq!(out, Ok(Value::string("9755|125|5|184".into())));
    }
}
