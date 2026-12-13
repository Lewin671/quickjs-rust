//! Cold lazy materialization of in-dispatch [`FastFrame`]s into
//! `FrameStorage::frames` on segment exit (`Miss` or `Interrupt`).

use super::fast_frame::{FAST_BORROWED_CALLEE, FAST_OWNED_ACTIVE};
use crate::bytecode::frame_bank::{
    FrameHeader, FrameStorage, LEXICAL_THIS, PREFIX, PROMOTE_RO_UPVALUES, PROMOTED_RO_UPVALUES,
    RECEIVER, TARGET, store_into_undefined_slot,
};
use crate::bytecode::vm::ActiveFrameCache;
use crate::bytecode::vm::promoted_globals::{clear_ro_upvalues_slice, demote_ro_upvalues_state};
use crate::context::CallSlotRef;

/// Materializes `1..=fast_depth` in-dispatch `FastFrame`s into `storage.frames`
/// when a nested fast frame exits `'dispatch` via `Miss` or `Interrupt`.
#[cold]
#[inline(never)]
pub(in crate::bytecode) fn materialize_fast_frames(
    storage: &mut FrameStorage,
    base_top_idx: usize,
    fast_depth: usize,
    exit_pc: usize,
    is_miss: bool,
    vm_active: &mut ActiveFrameCache,
) {
    debug_assert!(fast_depth > 0 && fast_depth < storage.fast_frames.len());
    crate::diagnostics::count!(in_dispatch_fast_frame_materializations);
    #[cfg(feature = "perf-counters")]
    crate::diagnostics::update(|c| c.in_dispatch_materialized_frames += fast_depth as u64);
    // 1. Update depth-0 frame's resume PC from `fast_frames[0].resume_pc`.
    let f0 = storage.fast_frames[0];
    debug_assert!(!f0.resume_pc.is_null());
    // SAFETY: `f0.resume_pc` was derived from `(*f0.bytecode).reg_code.insts.as_ptr()`.
    let f0_pc = unsafe {
        f0.resume_pc
            .offset_from((*f0.bytecode).reg_code.insts.as_ptr())
    } as u32;
    storage.frames[base_top_idx].pc = f0_pc;

    // 2. Push `FrameHeader`s for fast depths `1..=fast_depth`.
    let mut any_promoted_ro = false;
    for d in 1..=fast_depth {
        let ff = storage.fast_frames[d];
        let base = ff.regs_base_idx as usize;
        if (ff.fast_flags & FAST_BORROWED_CALLEE) != 0 {
            let src_slot = ff.callee_source_slot as usize;
            let callee_clone = storage.registers[src_slot].clone();
            store_into_undefined_slot(&mut storage.registers[base - PREFIX], callee_clone);
        }
        any_promoted_ro |= (ff.header_flags & PROMOTED_RO_UPVALUES) != 0;
        let strip_flags = if is_miss {
            LEXICAL_THIS | PROMOTED_RO_UPVALUES | PROMOTE_RO_UPVALUES
        } else {
            LEXICAL_THIS | PROMOTED_RO_UPVALUES
        };
        let mut header = FrameHeader::new(
            base,
            usize::from(ff.width),
            ff.dst,
            ff.argc as usize,
            ff.header_flags & !strip_flags,
        );
        // SAFETY: `ff.active_ptr` points either to `storage.fast_actives[d]`
        // (unmodified since segment exit) or immutable `DirectLeafTemplate::clean_active`.
        header.written = unsafe { (*ff.active_ptr).local_init_mask as u32 };
        header.pc = if d == fast_depth {
            exit_pc as u32
        } else {
            debug_assert!(!ff.resume_pc.is_null());
            // SAFETY: `ff.resume_pc` was derived from `(*ff.bytecode).reg_code.insts.as_ptr()`.
            unsafe {
                ff.resume_pc
                    .offset_from((*ff.bytecode).reg_code.insts.as_ptr()) as u32
            }
        };
        if (ff.header_flags & LEXICAL_THIS) != 0 {
            header.service.routes.receiver.set(CallSlotRef::LEXICAL);
            header.service.routes.target.set(CallSlotRef::LEXICAL);
            header.service.routes.home.set(CallSlotRef::LEXICAL);
        } else {
            header.service.routes.receiver.set(CallSlotRef::PREFIX);
            header
                .service
                .routes
                .target
                .set(if (ff.header_flags & TARGET) != 0 {
                    CallSlotRef::PREFIX
                } else {
                    CallSlotRef::ABSENT
                });
            header.service.routes.home.set(CallSlotRef::CALLEE);
        }
        debug_assert!(
            (ff.header_flags & RECEIVER) == 0
                || !storage.registers[base - PREFIX + 1].is_undefined()
        );
        storage.frames.push(header);
    }

    // 3. Demote any `PROMOTED_RO_UPVALUES` frames AFTER all `FAST_BORROWED_CALLEE`
    //    clones above have read caller registers, then install top `ActiveFrameCache`.
    if any_promoted_ro {
        demote_materialized_ro_upvalues(storage, fast_depth, is_miss);
    }
    let top_ff = storage.fast_frames[fast_depth];
    // SAFETY: `top_ff.active_ptr` points either to `storage.fast_actives[fast_depth]`
    // (demoted above if `PROMOTED_RO_UPVALUES`) or immutable `DirectLeafTemplate::clean_active`.
    *vm_active = unsafe { *top_ff.active_ptr };
}

#[cold]
#[inline(never)]
fn demote_materialized_ro_upvalues(storage: &mut FrameStorage, fast_depth: usize, is_miss: bool) {
    for d in 1..=fast_depth {
        let ff = storage.fast_frames[d];
        if (ff.header_flags & PROMOTED_RO_UPVALUES) != 0 {
            // SAFETY: `ff.bytecode` is kept alive by the callee in `prefix[0]`
            // (cloned above) and `ff.active_ptr` points to this depth's exclusive
            // `storage.fast_actives[d]` slot (`FAST_OWNED_ACTIVE`).
            let tpl = unsafe { (&*ff.bytecode).direct_leaf_template() };
            if let Some(tpl) = tpl {
                let base = ff.regs_base_idx as usize;
                let width = usize::from(ff.width);
                clear_ro_upvalues_slice(&mut storage.registers[base..base + width], tpl);
                debug_assert!((ff.fast_flags & FAST_OWNED_ACTIVE) != 0);
                // SAFETY: `FAST_OWNED_ACTIVE` guarantees unique mutable access to `ff.active_ptr`.
                demote_ro_upvalues_state(unsafe { &mut *ff.active_ptr }, tpl);
                if is_miss && d == fast_depth {
                    tpl.note_ro_upvalue_demote(1);
                }
            }
        }
    }
}
