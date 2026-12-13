//! In-dispatch call trampolines (`CallLocal`, `CallGlobal`, `Call`, `CallResolved`)
//! pushing unified [`ExecFrame`]s directly onto `FrameStorage::frames` under
//! Invariant B7.
//!
//! Child module of `vm::unchecked`, inheriting `#![allow(unsafe_code)]` from
//! `vm::unchecked::mod`.

#[cfg(debug_assertions)]
use super::exec_frame::debug_assert_inst_in_frame;
use super::exec_frame::{
    ExecCtx, ExecFramePtr, ExecFrameRef, PROMOTED_CALL_GUARD, bit_in_u128,
    exec_frame_callee_fn_raw, exec_frame_realm, fast_read_slot_128, is_fast_object_receiver,
    load_local_value_for_call, pack_call_meta, plain_call_admits_in_dispatch,
};
use super::{AfterPc, OpInst};
use crate::bytecode::frame_bank::{
    CLEAN_GLOBAL_SCRIPT, EXEC_STATIC_ACTIVE, ExecFrame, FAST_CAPTURED_CELLS, HAS_GLOBAL_ROOT,
    NO_AUX, PREFIX, PROMOTED_GLOBALS, RECEIVER, clear_slot, pack_exec_tail,
    store_into_undefined_slot,
};
use crate::bytecode::ir::{Bytecode, DirectLeafTemplate};
use crate::bytecode::reg_code::{NO_REG, RegInst, RegOp};
use crate::bytecode::vm::frame_access::ALL_LOCALS_FAST_READ;
use crate::bytecode::vm::inline_data::FrameMeta;
use crate::bytecode::vm::promoted_globals::promoted_slots_mask;
use crate::bytecode::vm_bindings::clone_local_value;
use crate::bytecode::vm_call_fast::{
    BorrowedCalleeAction, FAST_CALL_GLOBAL_ISOLATED, FAST_CALL_IN_DISPATCH, FAST_CALL_NO_THIS,
    FAST_CALL_UNKNOWN, classify_borrowed_callee, resolve_fast_call_kind,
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
        // SAFETY: `frame_ptr` is within `[frame_base, frames_cap)`.
        let next_ptr = unsafe { frame_ptr.add(1) };
        if self.interrupt_state.get() != 0 || next_ptr >= self.frame_limit {
            return None;
        }
        let argc = (raw.flags & 0x03) as usize;
        let callee_slot = usize::from(raw.b);
        let arg0 = usize::from(raw.c);
        let arg1 = raw.imm as usize;
        let discard = (raw.flags & 0x40) != 0;
        let dst = if discard { NO_REG } else { raw.a };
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
            debug_assert!(dst == NO_REG || usize::from(dst) < cur_width);
            let active_ref = &*cur.active_ptr;
            let all_fast = (active_ref.fast_local_flags & ALL_LOCALS_FAST_READ) != 0;
            let args_fast = all_fast
                || (argc == 0
                    || (fast_read_slot_128(active_ref, arg0)
                        && (argc < 2 || fast_read_slot_128(active_ref, arg1))));
            let callee_fast = all_fast || fast_read_slot_128(active_ref, callee_slot);
            if callee_fast && args_fast {
                let regs_base = cur.regs_ptr;
                let callee_val_ptr = regs_base.add(callee_slot) as *const Value;
                let func = (*callee_val_ptr).as_function()?;
                if func.native_entry.is_some() {
                    return self.try_fast_native_local_in_frame(
                        frame_ptr, after_pc, func, arg0, arg1, argc, dst,
                    );
                }
                let raw_kind = func.fast_call_kind.get();
                if (raw_kind & FAST_CALL_IN_DISPATCH) == 0 {
                    if raw_kind == FAST_CALL_UNKNOWN {
                        return self.try_fast_call_local_slow(frame_ptr, after_pc, raw);
                    }
                    return None;
                }
                if ((cur.flags & PROMOTED_CALL_GUARD) != 0
                    && (raw_kind & FAST_CALL_GLOBAL_ISOLATED) == 0)
                    || ((raw_kind & FAST_CALL_NO_THIS) == 0
                        && (!func.is_strict || func.lexical_this))
                    || func.lexical_scope_proof.get() != 0
                {
                    return None;
                }
                debug_assert!(func.bytecode.is_some());
                // SAFETY: `FAST_CALL_IN_DISPATCH` is set only when `func.bytecode` and
                // `DirectLeafTemplate` are both present (`resolve_fast_call_kind`).
                let bc = func.bytecode.as_deref().unwrap_unchecked();
                debug_assert!(bc.direct_leaf_template().is_some());
                let tpl = bc.direct_leaf_template().unwrap_unchecked();
                let callee_width = usize::from(tpl.num_registers);
                let avail_slots = self.regs_end.offset_from(regs_base) as usize;
                let callee_rel = cur_width + PREFIX;
                if callee_rel + callee_width > avail_slots {
                    return None;
                }
                self.flush_caller_active_before_push(frame_ptr);
                let callee_regs_ptr = regs_base.add(callee_rel);
                let (callee_flags, callee_active_ptr) =
                    self.install_callee_active_and_flags(callee_regs_ptr, func, tpl, raw_kind);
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
                if copy_count >= 1 {
                    let param_base = usize::from(tpl.contiguous_param_base);
                    debug_assert!(param_base + copy_count <= callee_width);
                    store_into_undefined_slot(
                        &mut *callee_regs_ptr.add(param_base),
                        clone_local_value(&*regs_base.add(arg0)),
                    );
                    if copy_count >= 2 {
                        store_into_undefined_slot(
                            &mut *callee_regs_ptr.add(param_base + 1),
                            clone_local_value(&*regs_base.add(arg1)),
                        );
                    }
                }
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
            // Direct `FAST_CAPTURED_CELLS` received-upvalue path:
            // single `Function::clone()`, zero `[Value; 2]` staging, shared helper.
            if args_fast
                && (cur.flags & FAST_CAPTURED_CELLS) != 0
                && let Some(&idx) = (&*cur.bytecode).fast_received_index.get(callee_slot)
                && idx != u8::MAX
                && let Some(owner) = exec_frame_callee_fn_raw(frame_ptr)
                && let Some(cell) = owner.upvalues.get(usize::from(idx))
            {
                let maybe_func = {
                    let guard = cell.borrow_state();
                    if let crate::binding::BindingState::Initialized(val) = &*guard
                        && let Some(f) = val.as_function()
                    {
                        let rk = f.fast_call_kind.get();
                        if plain_call_admits_in_dispatch(f, rk, cur.flags) {
                            Some((f.clone(), rk))
                        } else {
                            None
                        }
                    } else {
                        None
                    }
                };
                if let Some((func, raw_kind)) = maybe_func {
                    return self.push_owned_borrowed_args_frame(
                        frame_ptr,
                        after_pc,
                        func,
                        arg0,
                        arg1,
                        pack_call_meta(raw_kind, argc, dst),
                    );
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
        let callee_slot = usize::from(raw.b);
        let arg0 = usize::from(raw.c);
        let arg1 = raw.imm as usize;
        let discard = (raw.flags & 0x40) != 0;
        let dst = if discard { NO_REG } else { raw.a };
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
                        let rk = f.fast_call_kind.get();
                        plain_call_admits_in_dispatch(f, rk, cur.flags).then(|| (f.clone(), rk))
                    } else {
                        None
                    }
                };
                if let Some((func, raw_kind)) = maybe_func
                    && let Some(bc) = func.bytecode.as_deref()
                    && let Some(tpl) = bc.direct_leaf_template()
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
                        for (k, arg_slot) in [(0, arg0), (1, arg1)].into_iter().take(argc) {
                            let ok = if all_fast || fast_read_slot_128(active_ref, arg_slot) {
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
                            self.flush_caller_active_before_push(frame_ptr);
                            let next_ptr = frame_ptr.add(1);
                            let (callee_flags, callee_active_ptr) = self
                                .install_callee_active_and_flags(
                                    callee_regs_ptr,
                                    &func,
                                    tpl,
                                    raw_kind,
                                );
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
            self.try_fast_call_local_cold(frame_ptr, after_pc, callee_slot, arg0, arg1, argc, dst)
        }
    }

    #[cold]
    #[inline(never)]
    #[allow(clippy::too_many_arguments)]
    unsafe fn try_fast_call_local_cold<'s>(
        &self,
        frame_ptr: *mut ExecFrame,
        after_pc: AfterPc<'s>,
        callee_slot: usize,
        arg0: usize,
        arg1: usize,
        argc: usize,
        dst: u16,
    ) -> Option<ExecFrameRef<'s, 'c>> {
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
                if !load_local_value_for_call(frame_ptr, active_ref, arg0, &mut arg_vals[0]) {
                    return None;
                }
                if argc >= 2
                    && !load_local_value_for_call(frame_ptr, active_ref, arg1, &mut arg_vals[1])
                {
                    return None;
                }
            }

            match action {
                BorrowedCalleeAction::Native(func) => self.try_fast_native_values_in_frame(
                    frame_ptr,
                    after_pc,
                    &func,
                    &mut arg_vals[..argc],
                    dst,
                ),
                BorrowedCalleeAction::JsLeaf { func, kind } => {
                    if !plain_call_admits_in_dispatch(&func, kind, cur.flags) {
                        return None;
                    }
                    self.push_owned_values_frame(
                        frame_ptr, after_pc, func, kind, arg_vals, argc, dst,
                    )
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
        // SAFETY: `frame_ptr` is within `[frame_base, frames_cap)`.
        let next_ptr = unsafe { frame_ptr.add(1) };
        if self.interrupt_state.get() != 0 || next_ptr >= self.frame_limit {
            return None;
        }
        let argc = (raw.flags & 0x03) as usize;
        let str_idx = raw.imm as usize;
        let arg0 = usize::from(raw.b);
        let arg1 = usize::from(raw.c);
        let discard = (raw.flags & 0x40) != 0;
        let dst = if discard { NO_REG } else { raw.a };
        // SAFETY: `frame_ptr` points to the active initialized `ExecFrame`, and
        // `VerifiedInsts::verify_with_static_proof` proved `arg0`/`arg1`/`dst`
        // and `str_idx` bounds once at verification time.
        unsafe {
            let cur = &*frame_ptr;
            let cur_width = usize::from(cur.width);
            debug_assert!(argc < 1 || arg0 < cur_width);
            debug_assert!(argc < 2 || arg1 < cur_width);
            debug_assert!(dst == NO_REG || usize::from(dst) < cur_width);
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
            let action = cache.load_borrowed_callee(exec_frame_realm(cur))?;
            let args_fast = (active_ref.fast_local_flags & ALL_LOCALS_FAST_READ) != 0
                || (argc == 0
                    || (fast_read_slot_128(active_ref, arg0)
                        && (argc < 2 || fast_read_slot_128(active_ref, arg1))));
            match action {
                BorrowedCalleeAction::JsLeaf { func, kind } => {
                    if !plain_call_admits_in_dispatch(&func, kind, cur.flags) {
                        return None;
                    }
                    if args_fast {
                        self.push_owned_borrowed_args_frame(
                            frame_ptr,
                            after_pc,
                            func,
                            arg0,
                            arg1,
                            pack_call_meta(kind, argc, dst),
                        )
                    } else {
                        self.try_fast_call_global_cold_args(
                            frame_ptr, after_pc, func, kind, arg0, arg1, argc, dst,
                        )
                    }
                }
                BorrowedCalleeAction::Native(func) => {
                    if args_fast {
                        self.try_fast_native_local_in_frame(
                            frame_ptr, after_pc, &func, arg0, arg1, argc, dst,
                        )
                    } else {
                        self.try_fast_native_cold_args_in_frame(
                            frame_ptr, after_pc, &func, arg0, arg1, argc, dst,
                        )
                    }
                }
                BorrowedCalleeAction::NotFast => None,
            }
        }
    }

    /// Shared out-of-line owned-callee push with direct register-to-register
    /// argument copy (used by both `try_fast_call_local`'s `FAST_CAPTURED_CELLS`
    /// received-upvalue fast path and `try_fast_call_global`, avoiding any
    /// intermediate `[Value; 2]` staging buffer or drop glue).
    ///
    /// # Safety
    /// Caller verified `frame_ptr.add(1) < self.frame_cap_end`, `arg0`/`arg1`/`dst`
    /// bounds, `plain_call_admits_in_dispatch`, and `js_frames < max_js_frames`.
    #[inline(never)]
    unsafe fn push_owned_borrowed_args_frame<'s>(
        &self,
        frame_ptr: *mut ExecFrame,
        after_pc: AfterPc<'s>,
        func: Function,
        arg0: usize,
        arg1: usize,
        packed_meta: u64,
    ) -> Option<ExecFrameRef<'s, 'c>> {
        let raw_kind = packed_meta as u8;
        let argc = ((packed_meta >> 8) & 0xff) as usize;
        let dst = (packed_meta >> 16) as u16;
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
                // SAFETY: `FAST_CALL_IN_DISPATCH` is set only when `func.bytecode` and
                // `DirectLeafTemplate` are both present (`resolve_fast_call_kind`).
                let bc = func.bytecode.as_deref().unwrap_unchecked();
                debug_assert!(bc.direct_leaf_template().is_some());
                let tpl = bc.direct_leaf_template().unwrap_unchecked();
                let callee_width = usize::from(tpl.num_registers);
                let avail_slots = self.regs_end.offset_from(regs_base) as usize;
                if cur_width + PREFIX + callee_width > avail_slots {
                    return None;
                }
                self.flush_caller_active_before_push(frame_ptr);
                let callee_regs_ptr = regs_base.add(cur_width + PREFIX);
                let (callee_flags, callee_active_ptr) =
                    self.install_callee_active_and_flags(callee_regs_ptr, &func, tpl, raw_kind);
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
            if copy_count >= 1 {
                debug_assert!(param_base + copy_count <= callee_width);
                store_into_undefined_slot(
                    &mut *callee_regs_ptr.add(param_base),
                    clone_local_value(&*regs_base.add(arg0)),
                );
                if copy_count >= 2 {
                    store_into_undefined_slot(
                        &mut *callee_regs_ptr.add(param_base + 1),
                        clone_local_value(&*regs_base.add(arg1)),
                    );
                }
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
    /// Caller verified `frame_ptr.add(1) < self.frame_limit`, bounds,
    /// `plain_call_admits_in_dispatch`, and `js_frames < max_js_frames`.
    #[allow(clippy::too_many_arguments)]
    #[cold]
    #[inline(never)]
    unsafe fn try_fast_call_global_cold_args<'s>(
        &self,
        frame_ptr: *mut ExecFrame,
        after_pc: AfterPc<'s>,
        func: Function,
        kind: u8,
        arg0: usize,
        arg1: usize,
        argc: usize,
        dst: u16,
    ) -> Option<ExecFrameRef<'s, 'c>> {
        // SAFETY: Caller established preconditions.
        unsafe {
            let active_ref = &*(*frame_ptr).active_ptr;
            let mut arg_vals = [Value::undefined(), Value::undefined()];
            if argc >= 1
                && !load_local_value_for_call(frame_ptr, active_ref, arg0, &mut arg_vals[0])
            {
                return None;
            }
            if argc >= 2
                && !load_local_value_for_call(frame_ptr, active_ref, arg1, &mut arg_vals[1])
            {
                return None;
            }
            self.push_owned_values_frame(frame_ptr, after_pc, func, kind, arg_vals, argc, dst)
        }
    }

    /// # Safety
    /// Caller verified `frame_ptr` is live and `arg0`, `arg1`, `dst` are in bounds.
    #[allow(clippy::too_many_arguments)]
    #[cold]
    #[inline(never)]
    unsafe fn try_fast_native_cold_args_in_frame<'s>(
        &self,
        frame_ptr: *mut ExecFrame,
        after_pc: AfterPc<'s>,
        func: &Function,
        arg0: usize,
        arg1: usize,
        argc: usize,
        dst: u16,
    ) -> Option<ExecFrameRef<'s, 'c>> {
        // SAFETY: Caller established preconditions.
        unsafe {
            let active_ref = &*(*frame_ptr).active_ptr;
            let mut arg_vals = [Value::undefined(), Value::undefined()];
            if argc >= 1
                && !load_local_value_for_call(frame_ptr, active_ref, arg0, &mut arg_vals[0])
            {
                return None;
            }
            if argc >= 2
                && !load_local_value_for_call(frame_ptr, active_ref, arg1, &mut arg_vals[1])
            {
                return None;
            }
            self.try_fast_native_values_in_frame(
                frame_ptr,
                after_pc,
                func,
                &mut arg_vals[..argc],
                dst,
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
        raw_kind: u8,
        mut arg_vals: [Value; 2],
        argc: usize,
        dst: u16,
    ) -> Option<ExecFrameRef<'s, 'c>> {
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
                // SAFETY: `FAST_CALL_IN_DISPATCH` is set only when `func.bytecode` and
                // `DirectLeafTemplate` are both present (`resolve_fast_call_kind`).
                let bc = func.bytecode.as_deref().unwrap_unchecked();
                debug_assert!(bc.direct_leaf_template().is_some());
                let tpl = bc.direct_leaf_template().unwrap_unchecked();
                let callee_width = usize::from(tpl.num_registers);
                let avail_slots = self.regs_end.offset_from(regs_base) as usize;
                if cur_width + PREFIX + callee_width > avail_slots {
                    return None;
                }
                self.flush_caller_active_before_push(frame_ptr);
                let callee_regs_ptr = regs_base.add(cur_width + PREFIX);
                let (callee_flags, callee_active_ptr) =
                    self.install_callee_active_and_flags(callee_regs_ptr, &func, tpl, raw_kind);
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
            if copy_count >= 1 {
                debug_assert!(param_base + copy_count <= callee_width);
                let v0 = std::mem::replace(&mut arg_vals[0], Value::undefined());
                store_into_undefined_slot(&mut *callee_regs_ptr.add(param_base), v0);
                if copy_count >= 2 {
                    let v1 = std::mem::replace(&mut arg_vals[1], Value::undefined());
                    store_into_undefined_slot(&mut *callee_regs_ptr.add(param_base + 1), v1);
                }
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

    /// Cold `FAST_CALL_UNKNOWN` resolution + retry for `try_fast_call_or_resolved`.
    ///
    /// # Safety
    /// `raw` must come from a verified `OpInst` belonging to `frame`'s active
    /// `VerifiedInsts` slice with opcode `Call` (`!resolved`) or `CallResolved` (`resolved`).
    #[cold]
    #[inline(never)]
    unsafe fn resolve_and_retry_call_or_resolved<'s>(
        &self,
        frame: ExecFrameRef<'s, 'c>,
        after_pc: AfterPc<'s>,
        raw: &RegInst,
        resolved: bool,
    ) -> Option<ExecFrameRef<'s, 'c>> {
        let base_reg = usize::from(raw.b);
        let callee_reg = if resolved { base_reg + 1 } else { base_reg };
        let kind = {
            // SAFETY: Caller verified `callee_reg < cur.width` and that
            // `regs_ptr[callee_reg]` holds a live `Value::Function`.
            let func = unsafe { (*frame.get().regs_ptr.add(callee_reg)).as_function()? };
            resolve_fast_call_kind(func)
        };
        debug_assert_ne!(kind, FAST_CALL_UNKNOWN);
        if (kind & FAST_CALL_IN_DISPATCH) == 0 {
            return None;
        }
        // SAFETY: `raw` provenance and opcode match caller's preconditions.
        unsafe { self.try_fast_call_or_resolved(frame, after_pc, raw, resolved) }
    }

    /// Branded in-dispatch `Call` trampoline delegating to the shared
    /// non-generic `try_fast_call_or_resolved` body.
    #[inline(always)]
    pub(in crate::bytecode::vm) fn try_fast_call<'s>(
        &self,
        frame: ExecFrameRef<'s, 'c>,
        after_pc: AfterPc<'s>,
        inst: OpInst<'s, 'c, { RegOp::Call as u8 }>,
    ) -> Option<ExecFrameRef<'s, 'c>> {
        // SAFETY: `inst` is a verified `RegOp::Call` instruction for segment `'s`.
        unsafe { self.try_fast_call_or_resolved(frame, after_pc, inst.raw(), false) }
    }

    /// Branded in-dispatch `CallResolved` trampoline delegating to the shared
    /// non-generic `try_fast_call_or_resolved` body.
    #[inline(always)]
    pub(in crate::bytecode::vm) fn try_fast_call_resolved<'s>(
        &self,
        frame: ExecFrameRef<'s, 'c>,
        after_pc: AfterPc<'s>,
        inst: OpInst<'s, 'c, { RegOp::CallResolved as u8 }>,
    ) -> Option<ExecFrameRef<'s, 'c>> {
        // SAFETY: `inst` is a verified `RegOp::CallResolved` instruction for segment `'s`.
        unsafe { self.try_fast_call_or_resolved(frame, after_pc, inst.raw(), true) }
    }

    /// Out-of-line in-dispatch `Call` / `CallResolved` trampoline pushing
    /// directly onto `storage.frames` (Invariant B7).
    ///
    /// # Safety
    /// `raw` must come from a verified `OpInst` for `frame`'s active bytecode
    /// matching `Call` (`!resolved`) or `CallResolved` (`resolved`).
    #[inline(never)]
    unsafe fn try_fast_call_or_resolved<'s>(
        &self,
        frame: ExecFrameRef<'s, 'c>,
        after_pc: AfterPc<'s>,
        raw: &RegInst,
        resolved: bool,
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
        let callee_reg = if resolved { base_reg + 1 } else { base_reg };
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
            let raw_kind = func.fast_call_kind.get();
            if (raw_kind & FAST_CALL_IN_DISPATCH) == 0 {
                if raw_kind == FAST_CALL_UNKNOWN {
                    return self.resolve_and_retry_call_or_resolved(frame, after_pc, raw, resolved);
                }
                return None;
            }
            if func.lexical_scope_proof.get() != 0
                || ((cur.flags & PROMOTED_CALL_GUARD) != 0
                    && (raw_kind & FAST_CALL_GLOBAL_ISOLATED) == 0)
            {
                return None;
            }
            if resolved {
                if (raw_kind & FAST_CALL_NO_THIS) == 0
                    && !func.is_strict
                    && !is_fast_object_receiver(&*regs_base.add(base_reg))
                {
                    return None;
                }
            } else if (raw_kind & FAST_CALL_NO_THIS) == 0 && (!func.is_strict || func.lexical_this)
            {
                return None;
            }
            debug_assert!(func.bytecode.is_some());
            // SAFETY: `FAST_CALL_IN_DISPATCH` is set only when `func.bytecode` and
            // `DirectLeafTemplate` are both present (`resolve_fast_call_kind`).
            let bc = func.bytecode.as_deref().unwrap_unchecked();
            debug_assert!(bc.direct_leaf_template().is_some());
            let tpl = bc.direct_leaf_template().unwrap_unchecked();
            let callee_width = usize::from(tpl.num_registers);
            let avail_slots = self.regs_end.offset_from(regs_base) as usize;
            let callee_rel = cur_width + PREFIX;
            if callee_rel + callee_width > avail_slots {
                return None;
            }
            self.flush_caller_active_before_push(frame_ptr);
            let callee_regs_ptr = regs_base.add(callee_rel);
            let callee_bc_ptr = bc as *const Bytecode;
            let callee_resume_pc = bc.reg_code.insts.as_ptr();
            let tpl_ptr = tpl as *const DirectLeafTemplate;
            let param_count = usize::from(tpl.param_count);
            let param_base = usize::from(tpl.contiguous_param_base);

            (*frame_ptr).resume_pc = after_pc.0;
            let callee_val = std::ptr::replace(regs_base.add(callee_reg), Value::undefined());
            let prefix0_ptr = callee_regs_ptr.sub(PREFIX);
            store_into_undefined_slot(&mut *prefix0_ptr, callee_val);

            let mut recv_flag = 0_u32;
            if resolved {
                if (raw_kind & FAST_CALL_NO_THIS) == 0 {
                    let recv = std::ptr::replace(regs_base.add(base_reg), Value::undefined());
                    if !recv.is_undefined() {
                        store_into_undefined_slot(&mut *callee_regs_ptr.sub(PREFIX - 1), recv);
                        recv_flag = RECEIVER;
                    } else {
                        std::mem::forget(recv);
                    }
                } else {
                    crate::bytecode::frame_bank::clear_slot_cold(&mut *regs_base.add(base_reg));
                }
            }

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
            } else {
                move_args_many_cold(src_args, dst_args, copy_count);
            }
            if argc > copy_count {
                clear_extra_args_cold(src_args.add(copy_count), argc - copy_count);
            }

            debug_assert!((*prefix0_ptr).as_function().is_some());
            // SAFETY: `prefix0_ptr` holds the live `Value::Function` moved above,
            // and `tpl_ptr` points into its immutable `Bytecode` (Invariant 3).
            let func_ref = (*prefix0_ptr).as_function().unwrap_unchecked();
            let tpl_ref = &*tpl_ptr;
            let (callee_flags, callee_active_ptr) =
                self.install_callee_active_and_flags(callee_regs_ptr, func_ref, tpl_ref, raw_kind);
            let callee_realm_ptr = func_ref.creation_realm() as *const Realm;
            let written_ranges_hi = tpl_ref.written_ranges_hi;
            let aux_or_written = if (callee_flags & EXEC_STATIC_ACTIVE) != 0 {
                NO_AUX
            } else {
                tpl_ref.local_init_mask as u32
            };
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

/// Cold helper moving `> 4` call arguments from caller to callee registers so
/// `try_fast_call_or_resolved` does not emit a SIMD auto-vectorization epilogue
/// for ordinary `0..=4`-argument calls.
///
/// # Safety
/// `src..src.add(count)` and `dst..dst.add(count)` must be non-overlapping
/// valid `Value` ranges with `dst` initialized to `Value::undefined()`.
#[cold]
#[inline(never)]
unsafe fn move_args_many_cold(src: *mut Value, dst: *mut Value, count: usize) {
    // SAFETY: Caller verified non-overlapping valid ranges.
    unsafe {
        for i in 0..count {
            let arg = std::ptr::replace(src.add(i), Value::undefined());
            store_into_undefined_slot(&mut *dst.add(i), arg);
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
unsafe fn clear_extra_args_cold(start: *mut Value, count: usize) {
    // SAFETY: Caller verified `start..start.add(count)` are valid live `Value` slots.
    unsafe {
        for i in 0..count {
            clear_slot(&mut *start.add(i));
        }
    }
}
