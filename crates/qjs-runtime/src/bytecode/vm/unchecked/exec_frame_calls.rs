//! In-dispatch call trampolines (`CallLocal`, `CallGlobal`, `Call`, `CallResolved`)
//! pushing unified [`ExecFrame`]s directly onto `FrameStorage::frames` under
//! Invariant B7.
//!
//! Child module of `vm::unchecked`, inheriting `#![allow(unsafe_code)]` from
//! `vm::unchecked::mod`.

#[cfg(debug_assertions)]
use super::exec_frame::debug_assert_inst_in_frame;
use super::exec_frame::{
    ExecCtx, ExecFramePtr, ExecFrameRef, PROMOTED_CALL_GUARD, bit_in_u128, clear_temp_call_args,
    decode_call_local_or_global, exec_frame_callee_fn_raw, exec_frame_realm, fast_read_slot_128,
    is_fast_object_receiver, load_local_value_for_call, plain_call_admits_in_dispatch,
    stage_call_local_args,
};
use super::{AfterPc, OpInst};
use crate::bytecode::frame_bank::{
    BORROWED_ANCESTOR_DELTA_MASK, BORROWED_ANCESTOR_FLAG, CLEAN_GLOBAL_SCRIPT, CONSTRUCT,
    EXEC_ENTRY_FRAME, EXEC_HAS_COLD_ENV, EXEC_IS_ROOT, EXEC_STATIC_ACTIVE, EntryColdEnv, ExecFrame,
    FAST_CAPTURED_CELLS, HAS_GLOBAL_ROOT, HAS_INLINE_CELLS, HAS_OWNER, LAZY_ARGUMENTS, NO_AUX,
    PREFIX, PROMOTED_GLOBALS, RECEIVER, TARGET, clear_slot, pack_exec_tail,
    store_into_undefined_slot,
};
use crate::bytecode::ir::{Bytecode, FrameTemplate};
use crate::bytecode::reg_code::{
    FLAG_CALL_ARG0_TEMP, FLAG_CALL_ARG1_TEMP, FLAG_CALL_CONTIGUOUS_TEMPS, NO_REG, RegInst, RegOp,
};
use crate::bytecode::vm::frame_access::ALL_LOCALS_FAST_READ;
use crate::bytecode::vm::inline_data::FrameMeta;
use crate::bytecode::vm::promoted_globals::promoted_slots_mask;
use crate::bytecode::vm_bindings::clone_local_value;
use crate::bytecode::vm_call_fast::{
    BorrowedCalleeAction, PLAN_GLOBAL_ISOLATED, PLAN_HAS_INLINE_CELLS, PLAN_IN_DISPATCH,
    PLAN_LAZY_ARGUMENTS, PLAN_NO_THIS, PLAN_PLAIN_NO_RECV_FAST, PLAN_UNKNOWN,
    classify_borrowed_callee, resolve_frame_call_plan,
};
use crate::context::Realm;
use crate::{Function, Value};

impl<'c> ExecCtx<'c> {
    /// Out-of-line in-dispatch `CallLocal` trampoline pushing directly onto
    /// `storage.frames` (Invariant B7).
    #[inline(never)]
    pub(in crate::bytecode::vm) fn try_fast_call_local<'s>(
        &self,
        frame: ExecFrameRef<'s, 'c>,
        after_pc: AfterPc<'s>,
        inst: OpInst<'s, 'c, { RegOp::CallLocal as u8 }>,
    ) -> Option<ExecFrameRef<'s, 'c>> {
        let raw = inst.raw();
        let frame_ptr = frame.ptr.as_ptr();
        #[cfg(debug_assertions)]
        // SAFETY: `frame_ptr` is a live `ExecFrame` with valid `bytecode`.
        unsafe {
            debug_assert_inst_in_frame(frame_ptr, raw);
        }
        if (raw.flags & FLAG_CALL_CONTIGUOUS_TEMPS) != 0 {
            // SAFETY: `frame_ptr` and `raw` are verified live frame / instruction pointers.
            return unsafe { self.dispatch_call_local_contiguous(frame_ptr, after_pc, raw) };
        }
        // SAFETY: `frame_ptr` is within `[frame_base, frames_cap)`.
        let next_ptr = unsafe { frame_ptr.add(1) };
        if self.interrupt_state.get() != 0 || next_ptr >= self.frame_limit {
            return None;
        }
        let argc = (raw.flags & 0x03) as usize;
        let callee_slot = usize::from(raw.b);
        let arg0 = usize::from(raw.c);
        let arg1 = raw.imm as usize;
        // SAFETY: `next_ptr < self.frame_limit` lies in `storage.frames` spare
        // capacity and respects `allow_fast_calls` & `max_js_frames`; caller
        // register bounds are proven by `VerifiedInsts::verify_with_static_proof`
        // (`cur.width >= verified.num_registers`), and `avail_slots` is checked
        // before any write (Invariant B7).
        unsafe {
            let cur = &*frame_ptr;
            let cur_width = usize::from(cur.width);
            debug_assert!(callee_slot < cur_width);
            debug_assert!(argc < 1 || arg0 < cur_width);
            debug_assert!(argc < 2 || arg1 < cur_width);
            let active_ref = &*cur.active_ptr;
            let all_fast = (active_ref.fast_local_flags & ALL_LOCALS_FAST_READ) != 0;
            let fast_ok = if all_fast {
                true
            } else {
                fast_read_slot_128(active_ref, callee_slot)
                    && (argc == 0
                        || (((raw.flags & FLAG_CALL_ARG0_TEMP) != 0
                            || fast_read_slot_128(active_ref, arg0))
                            && (argc < 2
                                || (raw.flags & FLAG_CALL_ARG1_TEMP) != 0
                                || fast_read_slot_128(active_ref, arg1))))
            };
            if !fast_ok {
                return self.try_fast_call_local_non_fast(frame_ptr, after_pc, raw);
            }
            let regs_base = cur.regs_ptr;
            let callee_val_ptr = regs_base.add(callee_slot) as *const Value;
            let func = (*callee_val_ptr).as_function()?;
            if func.native_entry.is_some() {
                return self.try_fast_native_local_in_frame(frame_ptr, after_pc, func, raw);
            }
            let plan = func.frame_call_plan.get();
            if (plan & PLAN_PLAIN_NO_RECV_FAST) == 0 {
                if plan == PLAN_UNKNOWN {
                    return self.try_fast_call_local_slow(frame_ptr, after_pc, raw);
                }
                if plain_call_admits_in_dispatch(func, plan, cur.flags) {
                    return self.push_extended_call_local_or_global(
                        frame_ptr,
                        after_pc,
                        func.clone(),
                        raw,
                    );
                }
                return None;
            }
            if (cur.flags & PROMOTED_CALL_GUARD) != 0 && (plan & PLAN_GLOBAL_ISOLATED) == 0 {
                return None;
            }
            debug_assert_eq!(func.lexical_scope_proof.get(), 0);
            debug_assert!(func.bytecode.is_some());
            // SAFETY: `PLAN_PLAIN_NO_RECV_FAST` implies `PLAN_IN_DISPATCH`, so
            // `func.bytecode` and `FrameTemplate` are both present (`resolve_frame_call_plan`).
            let bc = func.bytecode.as_deref().unwrap_unchecked();
            debug_assert!(bc.frame_template().is_some());
            let tpl = bc.frame_template().unwrap_unchecked();
            let callee_width = usize::from(tpl.num_registers);
            let avail_slots = self.regs_end.offset_from(regs_base) as usize;
            let callee_rel = cur_width + PREFIX;
            if callee_rel + callee_width > avail_slots {
                return None;
            }
            self.flush_caller_active_before_push(frame_ptr);
            let callee_regs_ptr = regs_base.add(callee_rel);
            let (callee_flags, callee_active_ptr) =
                self.install_callee_active_and_flags(callee_regs_ptr, func, tpl, plan);
            (*frame_ptr).resume_pc = after_pc.0;
            // Borrow `callee` from `caller.regs[callee_slot]` (zero `Rc::clone`
            // on call, zero `Rc::drop` on return) for ALL `EXEC_STATIC_ACTIVE`
            // `CallLocal` frames (including `READONLY_UPVALUES`/`DIRECT_MUTABLE_UPVALUES`);
            // materialized into `prefix[0]` on Phase-1 exit if surviving.
            let aux_or_written = if (callee_flags & EXEC_STATIC_ACTIVE) != 0 {
                callee_slot as u32
            } else {
                store_into_undefined_slot(
                    &mut *callee_regs_ptr.sub(PREFIX),
                    clone_local_value(&*callee_val_ptr),
                );
                tpl.local_init_mask as u32
            };
            let copy_count = argc.min(usize::from(tpl.param_count));
            let param_base = usize::from(tpl.contiguous_param_base);
            debug_assert!(copy_count == 0 || param_base + copy_count <= callee_width);
            stage_call_local_args(
                regs_base,
                callee_regs_ptr,
                param_base,
                arg0,
                arg1,
                copy_count,
                raw,
            );
            let dst = if (raw.flags & 0x40) != 0 {
                NO_REG
            } else {
                raw.a
            };
            debug_assert!(dst == NO_REG || usize::from(dst) < cur_width);
            let realm = func.creation_realm();
            next_ptr.write(ExecFrame {
                regs_ptr: callee_regs_ptr,
                active_ptr: callee_active_ptr,
                resume_pc: bc.reg_code.insts.as_ptr(),
                bytecode: bc as *const Bytecode,
                realm: realm as *const Realm,
                tail: pack_exec_tail(tpl.written_ranges_hi, aux_or_written),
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
            Some(ExecFrameRef::from_ptr(next_ptr))
        }
    }

    /// Out-of-line non-fast `CallLocal` path handling `FAST_CAPTURED_CELLS`
    /// received-upvalue callees (self-recursive or owned) and delegating
    /// remaining cases to `try_fast_call_local_slow` (4 GPR args).
    ///
    /// # Safety
    /// Caller verified `frame_ptr.add(1) < self.frame_limit` and all register
    /// bounds against `cur.width`.
    #[inline(never)]
    unsafe fn try_fast_call_local_non_fast<'s>(
        &self,
        frame_ptr: *mut ExecFrame,
        after_pc: AfterPc<'s>,
        raw: &RegInst,
    ) -> Option<ExecFrameRef<'s, 'c>> {
        let argc = (raw.flags & 0x03) as usize;
        let callee_slot = usize::from(raw.b);
        let arg0 = usize::from(raw.c);
        let arg1 = raw.imm as usize;
        // SAFETY: Preconditions established by `try_fast_call_local`.
        unsafe {
            let cur = &*frame_ptr;
            let active_ref = &*cur.active_ptr;
            let all_fast = (active_ref.fast_local_flags & ALL_LOCALS_FAST_READ) != 0;
            let args_fast = if all_fast {
                true
            } else {
                argc == 0
                    || (((raw.flags & FLAG_CALL_ARG0_TEMP) != 0
                        || fast_read_slot_128(active_ref, arg0))
                        && (argc < 2
                            || (raw.flags & FLAG_CALL_ARG1_TEMP) != 0
                            || fast_read_slot_128(active_ref, arg1)))
            };
            // Direct `FAST_CAPTURED_CELLS` received-upvalue path:
            // zero-`Rc::clone` self-recursive push when `f.address() == owner.address()`
            // and `cur` is a non-entry static-active frame; otherwise single
            // `Function::clone()` with zero `[Value; 2]` staging via shared helper.
            if args_fast
                && (cur.flags & FAST_CAPTURED_CELLS) != 0
                && let Some(&idx) = (&*cur.bytecode).fast_received_index.get(callee_slot)
                && idx != u8::MAX
                && let Some(owner) = exec_frame_callee_fn_raw(frame_ptr)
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
                enum FastCapturedCallee {
                    None,
                    SelfRecursive(u32),
                    Owned(Function, u16),
                }
                let resolved = {
                    let guard = cell.borrow_state();
                    if let crate::binding::BindingState::Initialized(val) = &*guard
                        && let Some(f) = val.as_function()
                    {
                        let plan = f.frame_call_plan.get();
                        let self_borrowed_slot = if f.address() == owner.address()
                            && (plan & PLAN_PLAIN_NO_RECV_FAST) != 0
                            && (cur.flags & SELF_REC_MASK) == EXEC_STATIC_ACTIVE
                        {
                            let fn_addr = f.address();
                            let cur_slot = cur.aux_or_written();
                            if cur_slot == NO_AUX {
                                (*cur.regs_ptr.sub(PREFIX))
                                    .as_function()
                                    .is_some_and(|anc| anc.address() == fn_addr)
                                    .then_some(BORROWED_ANCESTOR_FLAG | 1)
                            } else if (cur_slot & BORROWED_ANCESTOR_FLAG) != 0 {
                                let d = cur_slot & BORROWED_ANCESTOR_DELTA_MASK;
                                let next_d = d + 1;
                                if next_d < BORROWED_ANCESTOR_FLAG {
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
                            }
                        } else {
                            None
                        };
                        if let Some(borrowed_slot) = self_borrowed_slot {
                            FastCapturedCallee::SelfRecursive(borrowed_slot)
                        } else if plain_call_admits_in_dispatch(f, plan, cur.flags) {
                            FastCapturedCallee::Owned(f.clone(), plan)
                        } else {
                            FastCapturedCallee::None
                        }
                    } else {
                        FastCapturedCallee::None
                    }
                };
                match resolved {
                    FastCapturedCallee::SelfRecursive(borrowed_slot) => {
                        let cur_bc = &*cur.bytecode;
                        let tpl = cur_bc.frame_template().unwrap_unchecked();
                        let regs_base = cur.regs_ptr;
                        let callee_width = usize::from(cur.width);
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
                        stage_call_local_args(
                            regs_base,
                            callee_regs_ptr,
                            param_base,
                            arg0,
                            arg1,
                            copy_count,
                            raw,
                        );
                        let dst = if (raw.flags & 0x40) != 0 {
                            NO_REG
                        } else {
                            raw.a
                        };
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
                        return Some(ExecFrameRef::from_ptr(next_ptr));
                    }
                    FastCapturedCallee::Owned(func, plan) => {
                        if (plan & (PLAN_HAS_INLINE_CELLS | PLAN_LAZY_ARGUMENTS)) != 0 {
                            return self.push_extended_call_local_or_global(
                                frame_ptr, after_pc, func, raw,
                            );
                        }
                        return self.push_owned_borrowed_args_frame(frame_ptr, after_pc, func, raw);
                    }
                    FastCapturedCallee::None => {}
                }
            }
            self.try_fast_call_local_slow(frame_ptr, after_pc, raw)
        }
    }

    /// Cold-path `CallLocal` resolver for captured-cell / global-root-script
    /// callees or arguments and native callees.
    ///
    /// # Safety
    /// Caller verified `frame_ptr.add(1) < self.frame_cap_end`, `js_frames < max_js_frames`,
    /// and all register bounds against `cur.width`.
    #[inline(never)]
    unsafe fn try_fast_call_local_slow<'s>(
        &self,
        frame_ptr: *mut ExecFrame,
        after_pc: AfterPc<'s>,
        raw: &RegInst,
    ) -> Option<ExecFrameRef<'s, 'c>> {
        let argc = (raw.flags & 0x03) as usize;
        let temp_flags = raw.flags & (FLAG_CALL_ARG0_TEMP | FLAG_CALL_ARG1_TEMP);
        let arg0_temp = (temp_flags & FLAG_CALL_ARG0_TEMP) != 0;
        let arg1_temp = (temp_flags & FLAG_CALL_ARG1_TEMP) != 0;
        let callee_slot = usize::from(raw.b);
        let arg0 = usize::from(raw.c);
        let arg1 = raw.imm as usize;
        let dst = if (raw.flags & 0x40) != 0 {
            NO_REG
        } else {
            raw.a
        };
        // SAFETY: Preconditions established by `try_fast_call_local`.
        unsafe {
            let cur = &*frame_ptr;
            let active_ref = &*cur.active_ptr;
            let rslots = active_ref.realm_binding_slots;
            if (cur.flags & CLEAN_GLOBAL_SCRIPT) != 0
                && !active_ref.has_binding_scope()
                && active_ref.active_reference_count == 0
                && bit_in_u128(rslots, callee_slot)
                && exec_frame_realm(cur).binding_cells().generation()
                    == active_ref.realm_binding_generation
                && let Some(upvalues) =
                    FrameMeta::from_exec_frame_ptr(ExecFramePtr::from_ptr(frame_ptr))
                        .cold_local_upvalues()
                && let Some(cell) = upvalues.get(callee_slot).and_then(Option::as_ref)
            {
                let maybe_func = {
                    let guard = cell.borrow_state();
                    if let crate::binding::BindingState::Initialized(val) = &*guard
                        && let Some(f) = val.as_function()
                    {
                        let plan = f.frame_call_plan.get();
                        ((plan & (PLAN_HAS_INLINE_CELLS | PLAN_LAZY_ARGUMENTS)) == 0
                            && plain_call_admits_in_dispatch(f, plan, cur.flags))
                        .then(|| (f.clone(), plan))
                    } else {
                        None
                    }
                };
                if let Some((func, plan)) = maybe_func
                    && let Some(bc) = func.bytecode.as_deref()
                    && let Some(tpl) = bc.frame_template()
                {
                    let cur_width = usize::from((*frame_ptr).width);
                    let regs_base = (*frame_ptr).regs_ptr;
                    let callee_width = usize::from(tpl.num_registers);
                    let avail_slots = self.regs_end.offset_from(regs_base) as usize;
                    if cur_width + PREFIX + callee_width <= avail_slots {
                        let callee_regs_ptr = regs_base.add(cur_width + PREFIX);
                        let param_base = usize::from(tpl.contiguous_param_base);
                        let copy_count = argc.min(usize::from(tpl.param_count));
                        let all_fast = (active_ref.fast_local_flags & ALL_LOCALS_FAST_READ) != 0;
                        let mut args_ok = true;
                        for (k, arg_slot, is_temp) in [(0, arg0, arg0_temp), (1, arg1, arg1_temp)]
                            .into_iter()
                            .take(argc)
                        {
                            let ok = if is_temp
                                || all_fast
                                || fast_read_slot_128(active_ref, arg_slot)
                            {
                                if k < copy_count {
                                    store_into_undefined_slot(
                                        &mut *callee_regs_ptr.add(param_base + k),
                                        clone_local_value(&*regs_base.add(arg_slot)),
                                    );
                                }
                                true
                            } else if bit_in_u128(rslots, arg_slot)
                                && let Some(arg_cell) =
                                    upvalues.get(arg_slot).and_then(Option::as_ref)
                            {
                                if k < copy_count {
                                    arg_cell
                                        .copy_value_into(&mut *callee_regs_ptr.add(param_base + k))
                                } else {
                                    arg_cell.is_initialized()
                                }
                            } else {
                                false
                            };
                            if !ok {
                                if k == 1 && copy_count >= 1 {
                                    clear_slot(&mut *callee_regs_ptr.add(param_base));
                                }
                                args_ok = false;
                                break;
                            }
                        }
                        if args_ok {
                            clear_temp_call_args(regs_base, arg0, arg1, argc, temp_flags);
                            self.flush_caller_active_before_push(frame_ptr);
                            let next_ptr = frame_ptr.add(1);
                            let (callee_flags, callee_active_ptr) = self
                                .install_callee_active_and_flags(callee_regs_ptr, &func, tpl, plan);
                            let callee_bc_ptr = bc as *const Bytecode;
                            let callee_resume_pc = bc.reg_code.insts.as_ptr();
                            let callee_realm_ptr = func.creation_realm() as *const Realm;
                            let written_ranges_hi = tpl.written_ranges_hi;
                            let aux_or_written = if (callee_flags & EXEC_STATIC_ACTIVE) != 0 {
                                NO_AUX
                            } else {
                                tpl.local_init_mask as u32
                            };
                            (*frame_ptr).resume_pc = after_pc.0;
                            let prefix0_ptr = callee_regs_ptr.sub(PREFIX);
                            store_into_undefined_slot(&mut *prefix0_ptr, Value::function(func));
                            next_ptr.write(ExecFrame {
                                regs_ptr: callee_regs_ptr,
                                active_ptr: callee_active_ptr,
                                resume_pc: callee_resume_pc,
                                bytecode: callee_bc_ptr,
                                realm: callee_realm_ptr,
                                tail: pack_exec_tail(written_ranges_hi, aux_or_written),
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
                }
            }
            self.try_fast_call_local_cold(frame_ptr, after_pc, raw)
        }
    }

    #[cold]
    #[inline(never)]
    unsafe fn try_fast_call_local_cold<'s>(
        &self,
        frame_ptr: *mut ExecFrame,
        after_pc: AfterPc<'s>,
        raw: &RegInst,
    ) -> Option<ExecFrameRef<'s, 'c>> {
        let callee_slot = usize::from(raw.b);
        let (arg0, arg1, argc, dst, temp_flags) = decode_call_local_or_global(raw);
        if (temp_flags & FLAG_CALL_CONTIGUOUS_TEMPS) != 0 {
            return None;
        }
        // SAFETY: Preconditions established by `try_fast_call_local`.
        unsafe {
            let cur = &*frame_ptr;
            let active_ref = &*cur.active_ptr;
            let action = if (active_ref.fast_local_flags & ALL_LOCALS_FAST_READ) != 0
                || fast_read_slot_128(active_ref, callee_slot)
            {
                classify_borrowed_callee(&*cur.regs_ptr.add(callee_slot))
            } else if (cur.flags & HAS_GLOBAL_ROOT) != 0 {
                let meta = FrameMeta::from_exec_frame_ptr(ExecFramePtr::from_ptr(frame_ptr));
                if !meta.fast_global_guards(active_ref) {
                    return None;
                }
                if callee_slot < 128
                    && !meta.bytecode().contains_direct_eval()
                    && (active_ref.realm_binding_slots & (1_u128 << callee_slot)) != 0
                    && exec_frame_realm(cur).binding_cells().generation()
                        == active_ref.realm_binding_generation
                    && let Some(cell) = meta.local_upvalue_cell(callee_slot)
                {
                    let guard = cell.borrow_state();
                    if let crate::binding::BindingState::Initialized(val) = &*guard {
                        classify_borrowed_callee(val)
                    } else {
                        return None;
                    }
                } else if let Some(Some(cache)) = meta
                    .bytecode()
                    .reg_code
                    .local_global_caches
                    .get(callee_slot)
                {
                    cache.load_borrowed_callee(exec_frame_realm(cur))?
                } else {
                    return None;
                }
            } else {
                let mut callee_val = Value::undefined();
                if !load_local_value_for_call(frame_ptr, active_ref, callee_slot, &mut callee_val) {
                    return None;
                }
                classify_borrowed_callee(&callee_val)
            };

            let mut arg_vals = [Value::undefined(), Value::undefined()];
            if argc >= 1 {
                if (temp_flags & FLAG_CALL_ARG0_TEMP) != 0 {
                    arg_vals[0] = clone_local_value(&*(*frame_ptr).regs_ptr.add(arg0));
                } else if !load_local_value_for_call(frame_ptr, active_ref, arg0, &mut arg_vals[0])
                {
                    return None;
                }
                if argc >= 2 {
                    if (temp_flags & FLAG_CALL_ARG1_TEMP) != 0 {
                        arg_vals[1] = clone_local_value(&*(*frame_ptr).regs_ptr.add(arg1));
                    } else if !load_local_value_for_call(
                        frame_ptr,
                        active_ref,
                        arg1,
                        &mut arg_vals[1],
                    ) {
                        return None;
                    }
                }
            }

            match action {
                BorrowedCalleeAction::Native(func) => self.try_fast_native_values_in_frame(
                    frame_ptr,
                    after_pc,
                    &func,
                    &mut arg_vals[..argc],
                    raw,
                ),
                BorrowedCalleeAction::JsLeaf { func, plan } => {
                    if !plain_call_admits_in_dispatch(&func, plan, (*frame_ptr).flags) {
                        return None;
                    }
                    let pushed = self.push_owned_values_frame(
                        frame_ptr, after_pc, func, plan, arg_vals, argc, dst,
                    )?;
                    clear_temp_call_args((*frame_ptr).regs_ptr, arg0, arg1, argc, temp_flags);
                    Some(pushed)
                }
                BorrowedCalleeAction::NotFast => None,
            }
        }
    }

    #[cold]
    #[inline(never)]
    unsafe fn dispatch_call_local_contiguous<'s>(
        &self,
        frame_ptr: *mut ExecFrame,
        after_pc: AfterPc<'s>,
        raw: &RegInst,
    ) -> Option<ExecFrameRef<'s, 'c>> {
        // SAFETY: Forwarded directly from `try_fast_call_local` with verified `frame_ptr` and `raw`.
        unsafe { self.try_fast_call_local_contiguous(frame_ptr, after_pc, raw) }
    }

    /// Out-of-line `-O3` handler for `CallLocal(FLAG_CALL_CONTIGUOUS_TEMPS)`
    /// (`argc` in `3..=16`), keeping the `0..=2`-arg `try_fast_call_local` hot
    /// path completely free of contiguous-temp codegen and GPR spills.
    ///
    /// # Safety
    /// Caller verified `frame_ptr` is a live `ExecFrame` and `raw` is a verified
    /// `CallLocal` with `FLAG_CALL_CONTIGUOUS_TEMPS` set.
    #[inline(never)]
    unsafe fn try_fast_call_local_contiguous<'s>(
        &self,
        frame_ptr: *mut ExecFrame,
        after_pc: AfterPc<'s>,
        raw: &RegInst,
    ) -> Option<ExecFrameRef<'s, 'c>> {
        // SAFETY: `frame_ptr` is within `[frame_base, frames_cap)`.
        let next_ptr = unsafe { frame_ptr.add(1) };
        if self.interrupt_state.get() != 0 || next_ptr >= self.frame_limit {
            return None;
        }
        let callee_slot = usize::from(raw.b);
        let argc = usize::from(raw.c);
        let arg0 = usize::from(raw.a) + 1;
        let dst = if (raw.flags & 0x40) != 0 {
            NO_REG
        } else {
            raw.a
        };
        // SAFETY: Preconditions established by `try_fast_call_local` and verified bytecode.
        unsafe {
            let cur = &*frame_ptr;
            let cur_width = usize::from(cur.width);
            debug_assert!(callee_slot < cur_width);
            debug_assert!(arg0 + argc <= cur_width);
            let active_ref = &*cur.active_ptr;
            let all_fast = (active_ref.fast_local_flags & ALL_LOCALS_FAST_READ) != 0;
            if all_fast || fast_read_slot_128(active_ref, callee_slot) {
                let regs_base = cur.regs_ptr;
                let callee_val_ptr = regs_base.add(callee_slot) as *const Value;
                let func = (*callee_val_ptr).as_function()?;
                if func.native_entry.is_some() {
                    return self.try_fast_native_local_in_frame(frame_ptr, after_pc, func, raw);
                }
                let plan = func.frame_call_plan.get();
                if (plan & PLAN_PLAIN_NO_RECV_FAST) == 0 {
                    if plain_call_admits_in_dispatch(func, plan, cur.flags) {
                        return self.push_extended_call_local_or_global(
                            frame_ptr,
                            after_pc,
                            func.clone(),
                            raw,
                        );
                    }
                    return None;
                }
                if (cur.flags & PROMOTED_CALL_GUARD) != 0 && (plan & PLAN_GLOBAL_ISOLATED) == 0 {
                    return None;
                }
                debug_assert_eq!(func.lexical_scope_proof.get(), 0);
                debug_assert!(func.bytecode.is_some());
                let bc = func.bytecode.as_deref().unwrap_unchecked();
                debug_assert!(bc.frame_template().is_some());
                let tpl = bc.frame_template().unwrap_unchecked();
                let callee_width = usize::from(tpl.num_registers);
                let avail_slots = self.regs_end.offset_from(regs_base) as usize;
                let callee_rel = cur_width + PREFIX;
                if callee_rel + callee_width > avail_slots {
                    return None;
                }
                self.flush_caller_active_before_push(frame_ptr);
                let callee_regs_ptr = regs_base.add(callee_rel);
                let (callee_flags, callee_active_ptr) =
                    self.install_callee_active_and_flags(callee_regs_ptr, func, tpl, plan);
                (*frame_ptr).resume_pc = after_pc.0;
                let aux_or_written = if (callee_flags & EXEC_STATIC_ACTIVE) != 0 {
                    callee_slot as u32
                } else {
                    store_into_undefined_slot(
                        &mut *callee_regs_ptr.sub(PREFIX),
                        clone_local_value(&*callee_val_ptr),
                    );
                    tpl.local_init_mask as u32
                };
                let copy_count = argc.min(usize::from(tpl.param_count));
                let param_base = usize::from(tpl.contiguous_param_base);
                debug_assert!(copy_count == 0 || param_base + copy_count <= callee_width);
                stage_contiguous_temp_args(
                    regs_base.add(arg0),
                    callee_regs_ptr.add(param_base),
                    argc,
                    copy_count,
                );
                debug_assert!(dst == NO_REG || usize::from(dst) < cur_width);
                let realm = func.creation_realm();
                next_ptr.write(ExecFrame {
                    regs_ptr: callee_regs_ptr,
                    active_ptr: callee_active_ptr,
                    resume_pc: bc.reg_code.insts.as_ptr(),
                    bytecode: bc as *const Bytecode,
                    realm: realm as *const Realm,
                    tail: pack_exec_tail(tpl.written_ranges_hi, aux_or_written),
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
                && let Some(owner) = exec_frame_callee_fn_raw(frame_ptr)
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
                enum FastCapturedCallee {
                    None,
                    SelfRecursive(u32),
                    Owned(Function, u16),
                }
                let resolved = {
                    let guard = cell.borrow_state();
                    if let crate::binding::BindingState::Initialized(val) = &*guard
                        && let Some(f) = val.as_function()
                    {
                        let plan = f.frame_call_plan.get();
                        let self_borrowed_slot = if f.address() == owner.address()
                            && (plan & PLAN_PLAIN_NO_RECV_FAST) != 0
                            && (cur.flags & SELF_REC_MASK) == EXEC_STATIC_ACTIVE
                        {
                            let fn_addr = f.address();
                            let cur_slot = cur.aux_or_written();
                            if cur_slot == NO_AUX {
                                (*cur.regs_ptr.sub(PREFIX))
                                    .as_function()
                                    .is_some_and(|anc| anc.address() == fn_addr)
                                    .then_some(BORROWED_ANCESTOR_FLAG | 1)
                            } else if (cur_slot & BORROWED_ANCESTOR_FLAG) != 0 {
                                let d = cur_slot & BORROWED_ANCESTOR_DELTA_MASK;
                                let next_d = d + 1;
                                if next_d < BORROWED_ANCESTOR_FLAG {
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
                            }
                        } else {
                            None
                        };
                        if let Some(borrowed_slot) = self_borrowed_slot {
                            FastCapturedCallee::SelfRecursive(borrowed_slot)
                        } else if plain_call_admits_in_dispatch(f, plan, cur.flags) {
                            FastCapturedCallee::Owned(f.clone(), plan)
                        } else {
                            FastCapturedCallee::None
                        }
                    } else {
                        FastCapturedCallee::None
                    }
                };
                match resolved {
                    FastCapturedCallee::SelfRecursive(borrowed_slot) => {
                        let cur_bc = &*cur.bytecode;
                        let tpl = cur_bc.frame_template().unwrap_unchecked();
                        let regs_base = cur.regs_ptr;
                        let callee_width = usize::from(cur.width);
                        let avail_slots = self.regs_end.offset_from(regs_base) as usize;
                        let callee_rel = callee_width + PREFIX;
                        if callee_rel + callee_width > avail_slots {
                            return None;
                        }
                        let callee_regs_ptr = regs_base.add(callee_rel);
                        (*frame_ptr).resume_pc = after_pc.0;
                        let copy_count = argc.min(usize::from(tpl.param_count));
                        let param_base = usize::from(tpl.contiguous_param_base);
                        debug_assert!(copy_count == 0 || param_base + copy_count <= callee_width);
                        stage_contiguous_temp_args(
                            regs_base.add(arg0),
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
                        return Some(ExecFrameRef::from_ptr(next_ptr));
                    }
                    FastCapturedCallee::Owned(func, plan) => {
                        if (plan & (PLAN_HAS_INLINE_CELLS | PLAN_LAZY_ARGUMENTS)) != 0 {
                            return self.push_extended_call_local_or_global(
                                frame_ptr, after_pc, func, raw,
                            );
                        }
                        return self.push_owned_borrowed_args_frame(frame_ptr, after_pc, func, raw);
                    }
                    FastCapturedCallee::None => {}
                }
            }
            let rslots = active_ref.realm_binding_slots;
            if (cur.flags & CLEAN_GLOBAL_SCRIPT) != 0
                && !active_ref.has_binding_scope()
                && active_ref.active_reference_count == 0
                && bit_in_u128(rslots, callee_slot)
                && exec_frame_realm(cur).binding_cells().generation()
                    == active_ref.realm_binding_generation
                && let Some(upvalues) =
                    FrameMeta::from_exec_frame_ptr(ExecFramePtr::from_ptr(frame_ptr))
                        .cold_local_upvalues()
                && let Some(cell) = upvalues.get(callee_slot).and_then(Option::as_ref)
            {
                let maybe_func = {
                    let guard = cell.borrow_state();
                    if let crate::binding::BindingState::Initialized(val) = &*guard
                        && let Some(f) = val.as_function()
                    {
                        let plan = f.frame_call_plan.get();
                        plain_call_admits_in_dispatch(f, plan, cur.flags).then(|| (f.clone(), plan))
                    } else {
                        None
                    }
                };
                if let Some((func, plan)) = maybe_func {
                    if (plan & (PLAN_HAS_INLINE_CELLS | PLAN_LAZY_ARGUMENTS)) != 0 {
                        return self
                            .push_extended_call_local_or_global(frame_ptr, after_pc, func, raw);
                    }
                    return self.push_owned_borrowed_args_frame(frame_ptr, after_pc, func, raw);
                }
            }
            None
        }
    }

    #[cold]
    #[inline(never)]
    unsafe fn dispatch_call_global_contiguous<'s>(
        &self,
        frame_ptr: *mut ExecFrame,
        after_pc: AfterPc<'s>,
        raw: &RegInst,
    ) -> Option<ExecFrameRef<'s, 'c>> {
        // SAFETY: Forwarded directly from `try_fast_call_global` with verified `frame_ptr` and `raw`.
        unsafe { self.try_fast_call_global_contiguous(frame_ptr, after_pc, raw) }
    }

    /// Out-of-line `-O3` handler for `CallGlobal(FLAG_CALL_CONTIGUOUS_TEMPS)`
    /// (`argc` in `3..=16`), keeping the `0..=2`-arg `try_fast_call_global` hot
    /// path completely free of contiguous-temp codegen and GPR spills.
    ///
    /// # Safety
    /// Caller verified `frame_ptr` is a live `ExecFrame` and `raw` is a verified
    /// `CallGlobal` with `FLAG_CALL_CONTIGUOUS_TEMPS` set.
    #[inline(never)]
    unsafe fn try_fast_call_global_contiguous<'s>(
        &self,
        frame_ptr: *mut ExecFrame,
        after_pc: AfterPc<'s>,
        raw: &RegInst,
    ) -> Option<ExecFrameRef<'s, 'c>> {
        // SAFETY: `frame_ptr` is within `[frame_base, frames_cap)`.
        let next_ptr = unsafe { frame_ptr.add(1) };
        if self.interrupt_state.get() != 0 || next_ptr >= self.frame_limit {
            return None;
        }
        let argc = usize::from(raw.b);
        let arg0 = usize::from(raw.a) + 1;
        let str_idx = raw.imm as usize;
        let dst = if (raw.flags & 0x40) != 0 {
            NO_REG
        } else {
            raw.a
        };
        // SAFETY: Preconditions established by `try_fast_call_global` and verified bytecode.
        unsafe {
            let cur = &*frame_ptr;
            let cur_width = usize::from(cur.width);
            debug_assert!(arg0 + argc <= cur_width);
            let active_ref = &*cur.active_ptr;
            let cur_bc = &*cur.bytecode;
            let caches = cur_bc.reg_code.global_caches();
            debug_assert!(str_idx < caches.len());
            let cache = caches.get_unchecked(str_idx);
            let meta = FrameMeta::from_exec_frame_ptr(ExecFramePtr::from_ptr(frame_ptr));
            if !meta.can_fast_read_global(active_ref, cache) {
                return None;
            }
            if (cur.flags & PROMOTED_GLOBALS) != 0
                && cache.mirror_slot != NO_REG
                && usize::from(cache.mirror_slot) < 64
                && (promoted_slots_mask(active_ref) & (1_u64 << cache.mirror_slot)) != 0
            {
                return None;
            }
            let realm = exec_frame_realm(cur);
            let action = match cache.load_global_call_target(realm, cur.bytecode)? {
                crate::bytecode::global_binding_cache::GlobalCallTarget::SelfRecursive(fn_addr) => {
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
                            if next_d < BORROWED_ANCESTOR_FLAG {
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
                            let tpl = cur_bc.frame_template().unwrap_unchecked();
                            let regs_base = cur.regs_ptr;
                            let callee_width = usize::from(cur.width);
                            let avail_slots = self.regs_end.offset_from(regs_base) as usize;
                            let callee_rel = callee_width + PREFIX;
                            if callee_rel + callee_width > avail_slots {
                                return None;
                            }
                            let callee_regs_ptr = regs_base.add(callee_rel);
                            (*frame_ptr).resume_pc = after_pc.0;
                            let copy_count = argc.min(usize::from(tpl.param_count));
                            let param_base = usize::from(tpl.contiguous_param_base);
                            debug_assert!(
                                copy_count == 0 || param_base + copy_count <= callee_width
                            );
                            stage_contiguous_temp_args(
                                regs_base.add(arg0),
                                callee_regs_ptr.add(param_base),
                                argc,
                                copy_count,
                            );
                            debug_assert!(dst == NO_REG || usize::from(dst) < cur_width);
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
                            return Some(ExecFrameRef::from_ptr(next_ptr));
                        }
                    }
                    cache.load_borrowed_callee(realm)?
                }
                crate::bytecode::global_binding_cache::GlobalCallTarget::Action(action) => action,
            };
            match action {
                BorrowedCalleeAction::JsLeaf { func, plan } => {
                    if !plain_call_admits_in_dispatch(&func, plan, cur.flags) {
                        return None;
                    }
                    if (plan & (PLAN_HAS_INLINE_CELLS | PLAN_LAZY_ARGUMENTS)) != 0 {
                        self.push_extended_call_local_or_global(frame_ptr, after_pc, func, raw)
                    } else {
                        self.push_owned_borrowed_args_frame(frame_ptr, after_pc, func, raw)
                    }
                }
                BorrowedCalleeAction::Native(func) => {
                    self.try_fast_native_local_in_frame(frame_ptr, after_pc, &func, raw)
                }
                BorrowedCalleeAction::NotFast => None,
            }
        }
    }

    /// Out-of-line in-dispatch `CallGlobal` trampoline.
    #[inline(never)]
    pub(in crate::bytecode::vm) fn try_fast_call_global<'s>(
        &self,
        frame: ExecFrameRef<'s, 'c>,
        after_pc: AfterPc<'s>,
        inst: OpInst<'s, 'c, { RegOp::CallGlobal as u8 }>,
    ) -> Option<ExecFrameRef<'s, 'c>> {
        let raw = inst.raw();
        let frame_ptr = frame.ptr.as_ptr();
        #[cfg(debug_assertions)]
        // SAFETY: `frame_ptr` is a live `ExecFrame` with valid `bytecode`.
        unsafe {
            debug_assert_inst_in_frame(frame_ptr, raw);
        }
        if (raw.flags & FLAG_CALL_CONTIGUOUS_TEMPS) != 0 {
            // SAFETY: `frame_ptr` and `raw` are verified live frame / instruction pointers.
            return unsafe { self.dispatch_call_global_contiguous(frame_ptr, after_pc, raw) };
        }
        // SAFETY: `frame_ptr` is within `[frame_base, frames_cap)`.
        let next_ptr = unsafe { frame_ptr.add(1) };
        if self.interrupt_state.get() != 0 || next_ptr >= self.frame_limit {
            return None;
        }
        let argc = (raw.flags & 0x03) as usize;
        let arg0 = usize::from(raw.b);
        let arg1 = usize::from(raw.c);
        let str_idx = raw.imm as usize;
        // SAFETY: `frame_ptr` points to the active initialized `ExecFrame`, and
        // `VerifiedInsts::verify_with_static_proof` proved operand and `str_idx`
        // bounds once at verification time.
        unsafe {
            let cur = &*frame_ptr;
            let cur_width = usize::from(cur.width);
            debug_assert!(argc < 1 || arg0 < cur_width);
            debug_assert!(argc < 2 || arg1 < cur_width);
            let _ = cur_width;
            let active_ref = &*cur.active_ptr;
            let cur_bc = &*cur.bytecode;
            let caches = cur_bc.reg_code.global_caches();
            debug_assert!(str_idx < caches.len());
            let cache = caches.get_unchecked(str_idx);
            let meta = FrameMeta::from_exec_frame_ptr(ExecFramePtr::from_ptr(frame_ptr));
            if !meta.can_fast_read_global(active_ref, cache) {
                return None;
            }
            if (cur.flags & PROMOTED_GLOBALS) != 0
                && cache.mirror_slot != NO_REG
                && usize::from(cache.mirror_slot) < 64
                && (promoted_slots_mask(active_ref) & (1_u64 << cache.mirror_slot)) != 0
            {
                return None;
            }
            let all_fast = (active_ref.fast_local_flags & ALL_LOCALS_FAST_READ) != 0;
            let args_fast = if all_fast {
                true
            } else {
                argc == 0
                    || (((raw.flags & FLAG_CALL_ARG0_TEMP) != 0
                        || fast_read_slot_128(active_ref, arg0))
                        && (argc < 2
                            || (raw.flags & FLAG_CALL_ARG1_TEMP) != 0
                            || fast_read_slot_128(active_ref, arg1)))
            };
            let realm = exec_frame_realm(cur);
            let action = if args_fast {
                match cache.load_global_call_target(realm, cur.bytecode)? {
                    crate::bytecode::global_binding_cache::GlobalCallTarget::SelfRecursive(
                        fn_addr,
                    ) => {
                        // Exclude `EXEC_ENTRY_FRAME`: on segment entry `entry_frame.active_ptr`
                        // points to the stack-scoped `vm_active` (`&mut ActiveFrameCache`),
                        // never `&tpl.clean_active*`. Hop 1 from `entry_frame` must go through
                        // `push_owned_borrowed_args_frame` so child frames hold a rooted
                        // immutable `&tpl.clean_active*`, while hops 2..N use this fast path.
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
                                if next_d < BORROWED_ANCESTOR_FLAG {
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
                                let tpl = cur_bc.frame_template().unwrap_unchecked();
                                let regs_base = cur.regs_ptr;
                                let callee_width = usize::from(cur.width);
                                let avail_slots = self.regs_end.offset_from(regs_base) as usize;
                                let callee_rel = callee_width + PREFIX;
                                if callee_rel + callee_width > avail_slots {
                                    return None;
                                }
                                let callee_regs_ptr = regs_base.add(callee_rel);
                                (*frame_ptr).resume_pc = after_pc.0;
                                let copy_count = argc.min(usize::from(tpl.param_count));
                                let param_base = usize::from(tpl.contiguous_param_base);
                                debug_assert!(
                                    copy_count == 0 || param_base + copy_count <= callee_width
                                );
                                stage_call_local_args(
                                    regs_base,
                                    callee_regs_ptr,
                                    param_base,
                                    arg0,
                                    arg1,
                                    copy_count,
                                    raw,
                                );
                                let dst = if (raw.flags & 0x40) != 0 {
                                    NO_REG
                                } else {
                                    raw.a
                                };
                                debug_assert!(dst == NO_REG || usize::from(dst) < cur_width);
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
                                return Some(ExecFrameRef::from_ptr(next_ptr));
                            }
                        }
                        cache.load_borrowed_callee(realm)?
                    }
                    crate::bytecode::global_binding_cache::GlobalCallTarget::Action(action) => {
                        action
                    }
                }
            } else {
                cache.load_borrowed_callee(realm)?
            };
            match action {
                BorrowedCalleeAction::JsLeaf { func, plan } => {
                    if !plain_call_admits_in_dispatch(&func, plan, cur.flags) {
                        return None;
                    }
                    if args_fast {
                        if (plan & (PLAN_HAS_INLINE_CELLS | PLAN_LAZY_ARGUMENTS)) != 0 {
                            self.push_extended_call_local_or_global(frame_ptr, after_pc, func, raw)
                        } else {
                            self.push_owned_borrowed_args_frame(frame_ptr, after_pc, func, raw)
                        }
                    } else {
                        self.try_fast_call_global_cold_args(frame_ptr, after_pc, func, raw)
                    }
                }
                BorrowedCalleeAction::Native(func) => {
                    if args_fast {
                        self.try_fast_native_local_in_frame(frame_ptr, after_pc, &func, raw)
                    } else {
                        self.try_fast_native_cold_args_in_frame(frame_ptr, after_pc, &func, raw)
                    }
                }
                BorrowedCalleeAction::NotFast => None,
            }
        }
    }

    /// Shared out-of-line owned-callee push with direct register-to-register
    /// argument copy (used by both `try_fast_call_local_non_fast`'s
    /// `FAST_CAPTURED_CELLS` received-upvalue fast path and
    /// `try_fast_call_global`, taking 5 GPR args with zero `[Value; 2]` staging).
    ///
    /// # Safety
    /// Caller verified `frame_ptr.add(1) < self.frame_limit`, `raw` operand
    /// bounds, `plain_call_admits_in_dispatch`, and `js_frames < max_js_frames`.
    #[inline(never)]
    unsafe fn push_owned_borrowed_args_frame<'s>(
        &self,
        frame_ptr: *mut ExecFrame,
        after_pc: AfterPc<'s>,
        func: Function,
        raw: &RegInst,
    ) -> Option<ExecFrameRef<'s, 'c>> {
        let (arg0, arg1, argc, dst, _temp_flags) = decode_call_local_or_global(raw);
        let call_plan = func.frame_call_plan.get();
        debug_assert_ne!(call_plan, PLAN_UNKNOWN);
        // SAFETY: Preconditions established by caller; `avail_slots` checked before `add`.
        unsafe {
            let cur = &*frame_ptr;
            let cur_width = usize::from(cur.width);
            let regs_base = cur.regs_ptr;
            let next_ptr = frame_ptr.add(1);
            let (
                callee_width,
                callee_bc_ptr,
                callee_resume_pc,
                callee_realm_ptr,
                callee_flags,
                callee_active_ptr,
                param_count,
                param_base,
                written_ranges_hi,
                aux_or_written,
            ) = {
                debug_assert!(func.bytecode.is_some());
                // SAFETY: `PLAN_IN_DISPATCH` is set only when `func.bytecode` and
                // `FrameTemplate` are both present (`resolve_frame_call_plan`).
                let bc = func.bytecode.as_deref().unwrap_unchecked();
                debug_assert!(bc.frame_template().is_some());
                let tpl = bc.frame_template().unwrap_unchecked();
                let callee_width = usize::from(tpl.num_registers);
                let avail_slots = self.regs_end.offset_from(regs_base) as usize;
                if cur_width + PREFIX + callee_width > avail_slots {
                    return None;
                }
                self.flush_caller_active_before_push(frame_ptr);
                let callee_regs_ptr = regs_base.add(cur_width + PREFIX);
                let (callee_flags, callee_active_ptr) =
                    self.install_callee_active_and_flags(callee_regs_ptr, &func, tpl, call_plan);
                let realm = func.creation_realm();
                (
                    callee_width,
                    bc as *const Bytecode,
                    bc.reg_code.insts.as_ptr(),
                    realm as *const Realm,
                    callee_flags,
                    callee_active_ptr,
                    usize::from(tpl.param_count),
                    usize::from(tpl.contiguous_param_base),
                    tpl.written_ranges_hi,
                    if (callee_flags & EXEC_STATIC_ACTIVE) != 0 {
                        NO_AUX
                    } else {
                        tpl.local_init_mask as u32
                    },
                )
            };
            let callee_regs_ptr = regs_base.add(cur_width + PREFIX);
            (*frame_ptr).resume_pc = after_pc.0;
            let prefix0_ptr = callee_regs_ptr.sub(PREFIX);
            store_into_undefined_slot(&mut *prefix0_ptr, Value::function(func));
            let copy_count = argc.min(param_count);
            debug_assert!(copy_count == 0 || param_base + copy_count <= callee_width);
            if (raw.flags & FLAG_CALL_CONTIGUOUS_TEMPS) != 0 {
                stage_contiguous_temp_args(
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
            next_ptr.write(ExecFrame {
                regs_ptr: callee_regs_ptr,
                active_ptr: callee_active_ptr,
                resume_pc: callee_resume_pc,
                bytecode: callee_bc_ptr,
                realm: callee_realm_ptr,
                tail: pack_exec_tail(written_ranges_hi, aux_or_written),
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

    /// # Safety
    /// Caller verified `frame_ptr.add(1) < self.frame_limit`, `raw` bounds,
    /// `plain_call_admits_in_dispatch`, and `js_frames < max_js_frames`.
    #[cold]
    #[inline(never)]
    unsafe fn try_fast_call_global_cold_args<'s>(
        &self,
        frame_ptr: *mut ExecFrame,
        after_pc: AfterPc<'s>,
        func: Function,
        raw: &RegInst,
    ) -> Option<ExecFrameRef<'s, 'c>> {
        let (arg0, arg1, argc, dst, temp_flags) = decode_call_local_or_global(raw);
        let plan = func.frame_call_plan.get();
        debug_assert_ne!(plan, PLAN_UNKNOWN);
        // SAFETY: Caller established preconditions.
        unsafe {
            let active_ref = &*(*frame_ptr).active_ptr;
            let mut arg_vals = [Value::undefined(), Value::undefined()];
            if argc >= 1 {
                if (temp_flags & FLAG_CALL_ARG0_TEMP) != 0 {
                    arg_vals[0] = clone_local_value(&*(*frame_ptr).regs_ptr.add(arg0));
                } else if !load_local_value_for_call(frame_ptr, active_ref, arg0, &mut arg_vals[0])
                {
                    return None;
                }
            }
            if argc >= 2 {
                if (temp_flags & FLAG_CALL_ARG1_TEMP) != 0 {
                    arg_vals[1] = clone_local_value(&*(*frame_ptr).regs_ptr.add(arg1));
                } else if !load_local_value_for_call(frame_ptr, active_ref, arg1, &mut arg_vals[1])
                {
                    return None;
                }
            }
            let pushed =
                self.push_owned_values_frame(frame_ptr, after_pc, func, plan, arg_vals, argc, dst)?;
            clear_temp_call_args((*frame_ptr).regs_ptr, arg0, arg1, argc, temp_flags);
            Some(pushed)
        }
    }

    /// # Safety
    /// Caller verified `frame_ptr` is live and `raw` operand slots are in bounds.
    #[cold]
    #[inline(never)]
    unsafe fn try_fast_native_cold_args_in_frame<'s>(
        &self,
        frame_ptr: *mut ExecFrame,
        after_pc: AfterPc<'s>,
        func: &Function,
        raw: &RegInst,
    ) -> Option<ExecFrameRef<'s, 'c>> {
        let (arg0, arg1, argc, _dst, temp_flags) = decode_call_local_or_global(raw);
        // SAFETY: Caller established preconditions.
        unsafe {
            let active_ref = &*(*frame_ptr).active_ptr;
            let mut arg_vals = [Value::undefined(), Value::undefined()];
            if argc >= 1 {
                if (temp_flags & FLAG_CALL_ARG0_TEMP) != 0 {
                    arg_vals[0] = clone_local_value(&*(*frame_ptr).regs_ptr.add(arg0));
                } else if !load_local_value_for_call(frame_ptr, active_ref, arg0, &mut arg_vals[0])
                {
                    return None;
                }
            }
            if argc >= 2 {
                if (temp_flags & FLAG_CALL_ARG1_TEMP) != 0 {
                    arg_vals[1] = clone_local_value(&*(*frame_ptr).regs_ptr.add(arg1));
                } else if !load_local_value_for_call(frame_ptr, active_ref, arg1, &mut arg_vals[1])
                {
                    return None;
                }
            }
            self.try_fast_native_values_in_frame(
                frame_ptr,
                after_pc,
                func,
                &mut arg_vals[..argc],
                raw,
            )
        }
    }

    /// # Safety
    /// Caller verified `frame_ptr.add(1) < self.frame_cap_end`, `dst` bounds,
    /// `plain_call_admits_in_dispatch`, and `js_frames < max_js_frames`.
    #[allow(clippy::too_many_arguments)]
    #[inline(never)]
    unsafe fn push_owned_values_frame<'s>(
        &self,
        frame_ptr: *mut ExecFrame,
        after_pc: AfterPc<'s>,
        func: Function,
        call_plan: u16,
        mut arg_vals: [Value; 2],
        argc: usize,
        dst: u16,
    ) -> Option<ExecFrameRef<'s, 'c>> {
        let has_inline_cells = (call_plan & PLAN_HAS_INLINE_CELLS) != 0;
        let lazy_args = (call_plan & PLAN_LAZY_ARGUMENTS) != 0;
        // SAFETY: Preconditions established by caller; `avail_slots` checked before `add`.
        unsafe {
            let cur = &*frame_ptr;
            let cur_width = usize::from(cur.width);
            let regs_base = cur.regs_ptr;
            let next_ptr = frame_ptr.add(1);
            let (
                num_regs,
                callee_width,
                callee_bc_ptr,
                callee_resume_pc,
                callee_realm_ptr,
                callee_flags,
                callee_active_ptr,
                tpl_ptr,
                param_count,
                param_base,
                written_ranges_hi,
                aux_or_written,
            ) = {
                debug_assert!(func.bytecode.is_some());
                // SAFETY: `PLAN_IN_DISPATCH` is set only when `func.bytecode` and
                // `FrameTemplate` are both present (`resolve_frame_call_plan`).
                let bc = func.bytecode.as_deref().unwrap_unchecked();
                debug_assert!(bc.frame_template().is_some());
                let tpl = bc.frame_template().unwrap_unchecked();
                let num_regs = usize::from(tpl.num_registers);
                let callee_width = if lazy_args { num_regs + argc } else { num_regs };
                if callee_width > usize::from(u16::MAX) {
                    return None;
                }
                let avail_slots = self.regs_end.offset_from(regs_base) as usize;
                if cur_width + PREFIX + callee_width > avail_slots {
                    return None;
                }
                if has_inline_cells {
                    let next_cell = (*self.cells_next).get();
                    let cell_base = next_cell.offset_from(self.cells_base) as usize;
                    if self.cells_end.offset_from(next_cell) < tpl.cell_slots.len() as isize
                        || (cell_base as u64) > crate::bytecode::frame_bank::INLINE_CELL_BASE_MASK
                    {
                        return None;
                    }
                }
                self.flush_caller_active_before_push(frame_ptr);
                let callee_regs_ptr = regs_base.add(cur_width + PREFIX);
                let (callee_flags, callee_active_ptr) =
                    self.install_callee_active_and_flags(callee_regs_ptr, &func, tpl, call_plan);
                let realm = func.creation_realm();
                (
                    num_regs,
                    callee_width,
                    bc as *const Bytecode,
                    bc.reg_code.insts.as_ptr(),
                    realm as *const Realm,
                    callee_flags,
                    callee_active_ptr,
                    tpl as *const FrameTemplate,
                    usize::from(tpl.param_count),
                    usize::from(tpl.contiguous_param_base),
                    tpl.written_ranges_hi,
                    if (callee_flags & EXEC_STATIC_ACTIVE) != 0 {
                        NO_AUX
                    } else {
                        tpl.local_init_mask as u32
                    },
                )
            };
            let callee_regs_ptr = regs_base.add(cur_width + PREFIX);
            (*frame_ptr).resume_pc = after_pc.0;
            let prefix0_ptr = callee_regs_ptr.sub(PREFIX);
            store_into_undefined_slot(&mut *prefix0_ptr, Value::function(func));

            if lazy_args && argc >= 1 {
                store_into_undefined_slot(
                    &mut *callee_regs_ptr.add(num_regs),
                    clone_local_value(&arg_vals[0]),
                );
                if argc >= 2 {
                    store_into_undefined_slot(
                        &mut *callee_regs_ptr.add(num_regs + 1),
                        clone_local_value(&arg_vals[1]),
                    );
                }
            }
            let copy_count = argc.min(param_count);
            if copy_count >= 1 {
                debug_assert!(param_base + copy_count <= num_regs);
                let v0 = std::mem::replace(&mut arg_vals[0], Value::undefined());
                store_into_undefined_slot(&mut *callee_regs_ptr.add(param_base), v0);
                if copy_count >= 2 {
                    let v1 = std::mem::replace(&mut arg_vals[1], Value::undefined());
                    store_into_undefined_slot(&mut *callee_regs_ptr.add(param_base + 1), v1);
                }
            }
            let tail = if has_inline_cells {
                self.init_inline_cells_unchecked(callee_regs_ptr, &*tpl_ptr, &*callee_bc_ptr)
                    .cast::<EntryColdEnv>()
            } else {
                pack_exec_tail(written_ranges_hi, aux_or_written)
            };
            next_ptr.write(ExecFrame {
                regs_ptr: callee_regs_ptr,
                active_ptr: callee_active_ptr,
                resume_pc: callee_resume_pc,
                bytecode: callee_bc_ptr,
                realm: callee_realm_ptr,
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

    /// Cold `PLAN_UNKNOWN` resolution + retry for `try_fast_call_or_resolved`.
    ///
    /// # Safety
    /// `raw` must come from a verified `OpInst` belonging to `frame`'s active
    /// `VerifiedInsts` slice with opcode `Call` (`!RESOLVED`) or `CallResolved` (`RESOLVED`).
    #[cold]
    #[inline(never)]
    unsafe fn resolve_and_retry_call_or_resolved<'s, const RESOLVED: bool>(
        &self,
        frame: ExecFrameRef<'s, 'c>,
        after_pc: AfterPc<'s>,
        raw: &RegInst,
    ) -> Option<ExecFrameRef<'s, 'c>> {
        let base_reg = usize::from(raw.b);
        let callee_reg = if RESOLVED { base_reg + 1 } else { base_reg };
        let plan = {
            // SAFETY: Caller verified `callee_reg < cur.width`.
            let func = unsafe { (*frame.get().regs_ptr.add(callee_reg)).as_function()? };
            resolve_frame_call_plan(func)
        };
        debug_assert_ne!(plan, PLAN_UNKNOWN);
        if (plan & PLAN_IN_DISPATCH) == 0 {
            return None;
        }
        // SAFETY: `raw` provenance and opcode match caller's preconditions.
        unsafe { self.try_fast_call_or_resolved::<RESOLVED>(frame, after_pc, raw) }
    }

    /// Branded in-dispatch `Call` trampoline delegating to the specialized
    /// `try_fast_call_or_resolved::<false>` body.
    #[inline(always)]
    pub(in crate::bytecode::vm) fn try_fast_call<'s>(
        &self,
        frame: ExecFrameRef<'s, 'c>,
        after_pc: AfterPc<'s>,
        inst: OpInst<'s, 'c, { RegOp::Call as u8 }>,
    ) -> Option<ExecFrameRef<'s, 'c>> {
        // SAFETY: `inst` is a verified `RegOp::Call` instruction for segment `'s`.
        unsafe { self.try_fast_call_or_resolved::<false>(frame, after_pc, inst.raw()) }
    }

    /// Branded in-dispatch `CallResolved` trampoline delegating to the specialized
    /// `try_fast_call_or_resolved::<true>` body.
    #[inline(always)]
    pub(in crate::bytecode::vm) fn try_fast_call_resolved<'s>(
        &self,
        frame: ExecFrameRef<'s, 'c>,
        after_pc: AfterPc<'s>,
        inst: OpInst<'s, 'c, { RegOp::CallResolved as u8 }>,
    ) -> Option<ExecFrameRef<'s, 'c>> {
        // SAFETY: `inst` is a verified `RegOp::CallResolved` instruction for segment `'s`.
        unsafe { self.try_fast_call_or_resolved::<true>(frame, after_pc, inst.raw()) }
    }

    /// Specialized out-of-line in-dispatch `Call` (`RESOLVED == false`) /
    /// `CallResolved` (`RESOLVED == true`) trampoline pushing directly onto
    /// `storage.frames` (Invariant B7).
    ///
    /// # Safety
    /// `raw` must come from a verified `OpInst` for `frame`'s active bytecode
    /// matching `Call` (`!RESOLVED`) or `CallResolved` (`RESOLVED`).
    #[inline(never)]
    unsafe fn try_fast_call_or_resolved<'s, const RESOLVED: bool>(
        &self,
        frame: ExecFrameRef<'s, 'c>,
        after_pc: AfterPc<'s>,
        raw: &RegInst,
    ) -> Option<ExecFrameRef<'s, 'c>> {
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
        let callee_reg = if RESOLVED { base_reg + 1 } else { base_reg };
        let arg_start = callee_reg + 1;
        // SAFETY: `next_ptr < self.frame_limit` lies in `storage.frames` spare
        // capacity and enforces `allow_fast_calls` & `max_js_frames`; caller
        // register bounds are proven by `VerifiedInsts::verify_with_static_proof`,
        // and `avail_slots` is checked before mutating any slot (Invariant B7).
        unsafe {
            let cur = &*frame_ptr;
            let cur_width = usize::from(cur.width);
            debug_assert!(arg_start + argc <= cur_width);
            debug_assert!(dst == NO_REG || usize::from(dst) < cur_width);
            let regs_base = cur.regs_ptr;
            let func = (*regs_base.add(callee_reg)).as_function()?;
            let plan = func.frame_call_plan.get();
            if !RESOLVED {
                if (plan & PLAN_PLAIN_NO_RECV_FAST) == 0 {
                    if plan == PLAN_UNKNOWN {
                        return self
                            .resolve_and_retry_call_or_resolved::<false>(frame, after_pc, raw);
                    }
                    if plain_call_admits_in_dispatch(func, plan, cur.flags) {
                        return self
                            .push_extended_call_or_resolved(frame_ptr, after_pc, raw, false, plan);
                    }
                    return None;
                }
                if (cur.flags & PROMOTED_CALL_GUARD) != 0 && (plan & PLAN_GLOBAL_ISOLATED) == 0 {
                    return None;
                }
                debug_assert_eq!(func.lexical_scope_proof.get(), 0);
            } else {
                if (plan & PLAN_IN_DISPATCH) == 0 {
                    if plan == PLAN_UNKNOWN {
                        return self
                            .resolve_and_retry_call_or_resolved::<true>(frame, after_pc, raw);
                    }
                    return None;
                }
                if (cur.flags & PROMOTED_CALL_GUARD) != 0 && (plan & PLAN_GLOBAL_ISOLATED) == 0 {
                    return None;
                }
                debug_assert_eq!(func.lexical_scope_proof.get(), 0);
                if (plan & PLAN_NO_THIS) == 0
                    && !func.is_strict
                    && !is_fast_object_receiver(&*regs_base.add(base_reg))
                {
                    return None;
                }
                if (plan & (PLAN_HAS_INLINE_CELLS | PLAN_LAZY_ARGUMENTS)) != 0 {
                    return self
                        .push_extended_call_or_resolved(frame_ptr, after_pc, raw, true, plan);
                }
            }
            debug_assert!(func.bytecode.is_some());
            // SAFETY: `PLAN_IN_DISPATCH` is set only when `func.bytecode` and
            // `FrameTemplate` are both present (`resolve_frame_call_plan`).
            let bc = func.bytecode.as_deref().unwrap_unchecked();
            debug_assert!(bc.frame_template().is_some());
            let tpl = bc.frame_template().unwrap_unchecked();
            let callee_width = usize::from(tpl.num_registers);
            let avail_slots = self.regs_end.offset_from(regs_base) as usize;
            let callee_rel = cur_width + PREFIX;
            if callee_rel + callee_width > avail_slots {
                return None;
            }
            let callee_bc_ptr = bc as *const Bytecode;
            let tpl_ptr = tpl as *const FrameTemplate;
            self.flush_caller_active_before_push(frame_ptr);
            let callee_regs_ptr = regs_base.add(callee_rel);
            let callee_resume_pc = (*callee_bc_ptr).reg_code.insts.as_ptr();
            let param_count = usize::from((*tpl_ptr).param_count);
            let param_base = usize::from((*tpl_ptr).contiguous_param_base);
            (*frame_ptr).resume_pc = after_pc.0;
            let callee_val = std::ptr::replace(regs_base.add(callee_reg), Value::undefined());
            let prefix0_ptr = callee_regs_ptr.sub(PREFIX);
            store_into_undefined_slot(&mut *prefix0_ptr, callee_val);

            let recv_flag = if RESOLVED {
                if (plan & PLAN_NO_THIS) == 0 {
                    let recv = std::ptr::replace(regs_base.add(base_reg), Value::undefined());
                    if !recv.is_undefined() {
                        store_into_undefined_slot(&mut *callee_regs_ptr.sub(PREFIX - 1), recv);
                        RECEIVER
                    } else {
                        std::mem::forget(recv);
                        0_u32
                    }
                } else {
                    crate::bytecode::frame_bank::clear_slot_cold(&mut *regs_base.add(base_reg));
                    0_u32
                }
            } else {
                0_u32
            };

            let copy_count = argc.min(param_count);
            debug_assert!(param_base + copy_count <= callee_width);
            let src_args = regs_base.add(arg_start);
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
                clear_extra_args_cold(src_args.add(copy_count), argc - copy_count);
            }

            // Re-read `func` from `prefix[0]` after argument moves so all
            // live values during argument copy fit in caller-saved registers
            // (`x0..x17`, zero callee-saved register spills on arm64).
            let func_ref = (*prefix0_ptr).as_function().unwrap_unchecked();
            let fast_flags = func_ref.fast_exec_flags.get();
            let fast_active_ptr = func_ref.fast_active_ptr.get();
            let (callee_flags, callee_active_ptr, aux_or_written) = if !fast_active_ptr.is_null() {
                (fast_flags, fast_active_ptr, NO_AUX)
            } else {
                let (cf, ap) = self.install_dynamic_or_promoted_callee_active(
                    callee_regs_ptr,
                    func_ref,
                    &*tpl_ptr,
                    fast_flags,
                );
                let aux = if (cf & EXEC_STATIC_ACTIVE) != 0 {
                    NO_AUX
                } else {
                    (*tpl_ptr).local_init_mask as u32
                };
                (cf, ap, aux)
            };
            let callee_realm_ptr = func_ref.creation_realm() as *const Realm;
            let written_ranges_hi = (*tpl_ptr).written_ranges_hi;
            next_ptr.write(ExecFrame {
                regs_ptr: callee_regs_ptr,
                active_ptr: callee_active_ptr,
                resume_pc: callee_resume_pc,
                bytecode: callee_bc_ptr,
                realm: callee_realm_ptr,
                tail: pack_exec_tail(written_ranges_hi, aux_or_written),
                base: 0,
                pc: 0,
                flags: callee_flags | recv_flag,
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

/// Hot out-of-line helper ownership-transferring `5..=8` call arguments from
/// caller to callee registers without bloating the `0..=4` inline path in
/// `try_fast_call_or_resolved` or incurring `#[cold]` code-layout penalties.
///
/// # Safety
/// `count` must be in `5..=8`, `src..src.add(count)` and `dst..dst.add(count)`
/// must be non-overlapping valid `Value` ranges, and `dst..dst.add(count)` must
/// be initialized to `Value::undefined()`.
#[inline(never)]
pub(super) unsafe fn move_args_5_to_8(src: *mut Value, dst: *mut Value, count: usize) {
    debug_assert!((5..=8).contains(&count));
    // SAFETY: Caller verified `count` in `5..=8`, non-overlapping valid ranges,
    // and `dst..dst.add(count)` initialized to `Value::undefined()` (which owns
    // no heap resources, so overwriting via `copy_nonoverlapping` drops nothing).
    unsafe {
        #[cfg(debug_assertions)]
        for i in 0..count {
            debug_assert!(
                (*dst.add(i)).is_undefined(),
                "move_args_5_to_8 requires Undefined destination slots"
            );
        }
        std::ptr::copy_nonoverlapping(src, dst, 4);
        src.write(Value::undefined());
        src.add(1).write(Value::undefined());
        src.add(2).write(Value::undefined());
        src.add(3).write(Value::undefined());

        std::ptr::copy_nonoverlapping(src.add(4), dst.add(4), 1);
        src.add(4).write(Value::undefined());
        if count >= 6 {
            std::ptr::copy_nonoverlapping(src.add(5), dst.add(5), 1);
            src.add(5).write(Value::undefined());
            if count >= 7 {
                std::ptr::copy_nonoverlapping(src.add(6), dst.add(6), 1);
                src.add(6).write(Value::undefined());
                if count == 8 {
                    std::ptr::copy_nonoverlapping(src.add(7), dst.add(7), 1);
                    src.add(7).write(Value::undefined());
                }
            }
        }
    }
}

/// Cold helper moving `> 8` call arguments from caller to callee registers so
/// `try_fast_call_or_resolved` does not emit a SIMD auto-vectorization epilogue
/// for ordinary `0..=4`-argument calls.
///
/// # Safety
/// `src..src.add(count)` and `dst..dst.add(count)` must be non-overlapping
/// valid `Value` ranges with `dst` initialized to `Value::undefined()`.
#[cold]
#[inline(never)]
pub(super) unsafe fn move_args_many_cold(src: *mut Value, dst: *mut Value, count: usize) {
    // SAFETY: Caller verified non-overlapping valid ranges and `dst` initialized
    // to `Value::undefined()`.
    unsafe {
        #[cfg(debug_assertions)]
        for i in 0..count {
            debug_assert!(
                (*dst.add(i)).is_undefined(),
                "move_args_many_cold requires Undefined destination slots"
            );
        }
        std::ptr::copy_nonoverlapping(src, dst, count);
        for i in 0..count {
            src.add(i).write(Value::undefined());
        }
    }
}

/// Moves `copy_count` contiguous caller temp arguments from `src_args` into
/// `dst_args` (initialized to `Value::undefined()`) and clears any surplus
/// caller arguments `copy_count..argc`.
///
/// # Safety
/// `src_args..src_args.add(argc)` and `dst_args..dst_args.add(copy_count)` must
/// be non-overlapping valid `Value` ranges with `dst_args` initialized to
/// `Value::undefined()` and `copy_count <= argc`.
#[inline(never)]
pub(super) unsafe fn stage_contiguous_temp_args(
    src_args: *mut Value,
    dst_args: *mut Value,
    argc: usize,
    copy_count: usize,
) {
    debug_assert!(copy_count <= argc);
    // SAFETY: Preconditions established by caller.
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

/// Cold helper clearing surplus call arguments (`argc > param_count`) so
/// `try_fast_call_or_resolved` has zero inline `drop_erased_header` calls in
/// its hot commit path.
///
/// # Safety
/// `start..start.add(count)` must point to valid live `Value` slots.
#[cold]
#[inline(never)]
pub(super) unsafe fn clear_extra_args_cold(start: *mut Value, count: usize) {
    // SAFETY: Caller verified `start..start.add(count)` are valid live `Value` slots.
    unsafe {
        for i in 0..count {
            clear_slot(&mut *start.add(i));
        }
    }
}
