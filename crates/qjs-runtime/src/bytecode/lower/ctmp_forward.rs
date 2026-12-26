//! Same-block single-definition `compiler_temporary` copy forwarding analysis.
//!
//! Identifies `compiler_temporary` slots that have exactly one `Op::StoreLocal`
//! definition in the entire function and whose every read (`Op::LoadLocal`,
//! `Op::GetPropNamed` with `cache.local_slot()`, or `Op::GetPropIndex` with an
//! encoded local receiver) falls strictly inside the same basic block after
//! that definition, with no intervening block boundaries, pins, or reference
//! events. When the stored value is a private unaliased initialized local (or
//! stable `this`) that is not mutated before the temporary's last read, the
//! lowerer elides `StoreLocal(ctmp)` and forwards every read to the source
//! operand directly.

use crate::bytecode::ir::{Finalizer, Local, ObjectRestExclusion, Op, decode_index_receiver};

use super::{PC_HARD_BARRIER, PC_PINNED, PC_REF_EVENT, UNREACHABLE_DEPTH};

pub(super) struct CtmpForwardPlan {
    /// Indexed by `def_pc` (where `code[def_pc]` is `Op::StoreLocal(ctmp)`),
    /// storing `last_use_pc as u32` or `u32::MAX` when absent; empty when no
    /// definitions qualify.
    def_last_use: Vec<u32>,
    /// Flat sorted `(slot << 32) | pc` entries recording every write or clear
    /// to local slots `< 128`. Empty when `def_last_use` is empty.
    slot_writes: Vec<u64>,
}

impl CtmpForwardPlan {
    fn empty() -> Self {
        Self {
            def_last_use: Vec::new(),
            slot_writes: Vec::new(),
        }
    }

    pub(super) fn last_use_for_def(&self, def_pc: usize) -> Option<usize> {
        self.def_last_use
            .get(def_pc)
            .copied()
            .filter(|&v| v != u32::MAX)
            .map(|v| v as usize)
    }

    pub(super) fn is_slot_written_in(&self, slot: usize, start_pc: usize, end_pc: usize) -> bool {
        if slot >= 128 {
            return true;
        }
        let slot_hi = (slot as u64) << 32;
        let lo_key = slot_hi | (start_pc as u64);
        let hi_key = slot_hi | (end_pc as u64);
        let idx = self.slot_writes.partition_point(|&entry| entry < lo_key);
        self.slot_writes
            .get(idx)
            .is_some_and(|&entry| entry <= hi_key)
    }
}

#[derive(Clone, Copy)]
enum SlotState {
    Unused,
    SingleDef {
        def_pc: usize,
        block: u32,
        last_use: usize,
    },
    Disqualified,
}

fn is_block_ending_op(op: &Op) -> bool {
    matches!(
        op,
        Op::BindingBoundary { .. }
            | Op::EnterTry(_)
            | Op::ExitTry
            | Op::EndFinally(_)
            | Op::Jump(_)
            | Op::JumpIfFalse(_)
            | Op::JumpIfTrue(_)
            | Op::JumpIfNotNullish(_)
            | Op::AbruptJump(_)
            | Op::Return
            | Op::Throw
            | Op::ThrowReferenceError(_)
            | Op::Yield
            | Op::Await
            | Op::YieldDelegate { .. }
            | Op::FreshIterationScope(_)
            | Op::EnterWith
            | Op::ExitWith
            | Op::EnterDisposableScope
            | Op::DisposeScope(_)
            | Op::DisposeAsyncStep(_)
            | Op::FunctionPrologueEnd
    )
}

#[inline(never)]
pub(super) fn analyze_ctmp_forwarding(
    code: &[Op],
    locals: &[Local],
    depths: &[u32],
    pc_flags: &[u8],
) -> CtmpForwardPlan {
    if !locals.iter().any(|l| l.compiler_temporary) {
        return CtmpForwardPlan::empty();
    }
    let num_locals = locals.len();
    let mut states = vec![SlotState::Unused; num_locals];
    let mut slot_writes: Vec<u64> = Vec::new();

    let mut block_id = 0_u32;
    let mut prev_ended = true;

    let record_write = |slot: usize, pc: usize, slot_writes: &mut Vec<u64>| {
        if slot < 128 {
            slot_writes.push(((slot as u64) << 32) | (pc as u64));
        }
    };
    let disqualify = |slot: usize, states: &mut [SlotState]| {
        if let Some(st) = states.get_mut(slot) {
            *st = SlotState::Disqualified;
        }
    };
    let record_read = |slot: usize, pc: usize, cur_block: u32, states: &mut [SlotState]| {
        let Some(st) = states.get_mut(slot) else {
            return;
        };
        match *st {
            SlotState::SingleDef {
                def_pc,
                block,
                last_use,
            } if block == cur_block && pc > def_pc => {
                *st = SlotState::SingleDef {
                    def_pc,
                    block,
                    last_use: last_use.max(pc),
                };
            }
            _ => {
                *st = SlotState::Disqualified;
            }
        }
    };

    for (pc, op) in code.iter().enumerate() {
        let reachable = depths[pc] != UNREACHABLE_DEPTH;
        let flags = pc_flags[pc];
        let is_blocked = (flags & (PC_HARD_BARRIER | PC_REF_EVENT)) != 0;
        let is_boundary = !reachable || (flags & (PC_PINNED | PC_HARD_BARRIER | PC_REF_EVENT)) != 0;
        if prev_ended || is_boundary {
            block_id += 1;
        }
        let cur_block = block_id;

        // Exhaustive match over `Op` so no local-slot access can ever be missed.
        match op {
            Op::StoreLocal(slot) => {
                let slot = *slot;
                record_write(slot, pc, &mut slot_writes);
                if let Some(st) = states.get_mut(slot) {
                    if reachable
                        && !is_blocked
                        && locals.get(slot).is_some_and(|l| l.compiler_temporary)
                        && matches!(*st, SlotState::Unused)
                    {
                        *st = SlotState::SingleDef {
                            def_pc: pc,
                            block: cur_block,
                            last_use: pc,
                        };
                    } else {
                        *st = SlotState::Disqualified;
                    }
                }
            }
            Op::LoadLocal(slot) => {
                if !reachable || is_blocked {
                    disqualify(*slot, &mut states);
                } else {
                    record_read(*slot, pc, cur_block, &mut states);
                }
            }
            Op::GetPropNamed { cache, .. } => {
                if let Some(slot) = cache.local_slot() {
                    if !reachable || is_blocked {
                        disqualify(slot, &mut states);
                    } else {
                        record_read(slot, pc, cur_block, &mut states);
                    }
                }
            }
            Op::GetPropIndex(encoded) => {
                let (_, local_slot) = decode_index_receiver(*encoded);
                if let Some(slot) = local_slot {
                    if !reachable || is_blocked {
                        disqualify(slot, &mut states);
                    } else {
                        record_read(slot, pc, cur_block, &mut states);
                    }
                }
            }
            Op::AssignLocal(slot)
            | Op::ClearLocal(slot)
            | Op::AppendStringLiteralLocal { slot, .. }
            | Op::AsyncIteratorComplete { done_slot: slot }
            | Op::IteratorRest { done_slot: slot } => {
                record_write(*slot, pc, &mut slot_writes);
                disqualify(*slot, &mut states);
            }
            Op::StoreGlobalSloppy { slot, .. } | Op::StoreLocalOrGlobalSloppy { slot, .. } => {
                let s = *slot as usize;
                record_write(s, pc, &mut slot_writes);
                disqualify(s, &mut states);
            }
            Op::IteratorStep {
                iterator_slot,
                next_slot,
                done_slot,
            } => {
                disqualify(*iterator_slot, &mut states);
                disqualify(*next_slot, &mut states);
                record_write(*done_slot, pc, &mut slot_writes);
                disqualify(*done_slot, &mut states);
            }
            Op::LoadLocalOrUndefined(slot) => {
                disqualify(*slot, &mut states);
            }
            Op::LoadIdentWith(info) | Op::TypeofIdentWith(info) | Op::DeleteIdentWith(info) => {
                if let Some(s) = info.slot {
                    disqualify(s, &mut states);
                }
            }
            Op::ResolveIdentWith(info) | Op::LoadResolvedIdentWith(info) => {
                if let Some(s) = info.slot {
                    disqualify(s, &mut states);
                }
                record_write(info.object_slot, pc, &mut slot_writes);
                disqualify(info.object_slot, &mut states);
            }
            Op::StoreIdentWith(info) => {
                if let Some(s) = info.slot {
                    record_write(s, pc, &mut slot_writes);
                    disqualify(s, &mut states);
                }
            }
            Op::StoreResolvedIdentWith(info) => {
                if let Some(s) = info.slot {
                    record_write(s, pc, &mut slot_writes);
                    disqualify(s, &mut states);
                }
                disqualify(info.object_slot, &mut states);
            }
            Op::ObjectRestExcluding { excluded } => {
                for excl in excluded {
                    if let ObjectRestExclusion::Local(s) = excl {
                        disqualify(*s, &mut states);
                    }
                }
            }
            Op::EndFinally(completion)
            | Op::DisposeScope(completion)
            | Op::DisposeAsyncStep(completion)
            | Op::DisposeAsyncRejected(completion) => {
                for s in [completion.kind(), completion.value()] {
                    record_write(s, pc, &mut slot_writes);
                    disqualify(s, &mut states);
                }
            }
            Op::EnterTry(enter) => {
                if let Some(Finalizer { completion, .. }) = enter.finally {
                    for s in [completion.kind(), completion.value()] {
                        record_write(s, pc, &mut slot_writes);
                        disqualify(s, &mut states);
                    }
                }
            }
            Op::FreshIterationScope(slots) => {
                for &s in slots {
                    record_write(s, pc, &mut slot_writes);
                    disqualify(s, &mut states);
                }
            }
            Op::YieldDelegate {
                iterator_slot,
                next_slot,
                ..
            } => {
                record_write(*iterator_slot, pc, &mut slot_writes);
                record_write(*next_slot, pc, &mut slot_writes);
                disqualify(*iterator_slot, &mut states);
                disqualify(*next_slot, &mut states);
            }
            // All remaining `Op` variants do not name any frame local slot.
            Op::BindingBoundary { .. }
            | Op::LoadConst(_)
            | Op::Pop
            | Op::Dup
            | Op::LoadThis
            | Op::LoadNewTarget
            | Op::LoadRestArguments
            | Op::AppendStringLiteralGlobal(_)
            | Op::DefineGlobalVar(_)
            | Op::LoadGlobal(_)
            | Op::StoreGlobalStrict(_)
            | Op::TypeofGlobal(_)
            | Op::DeleteIdent(_)
            | Op::EnterWith
            | Op::ExitWith
            | Op::NewArray { .. }
            | Op::NewConstArray(_)
            | Op::ExtendArray { .. }
            | Op::NewTemplateObject(_)
            | Op::NewRegExp { .. }
            | Op::NewObjectLiteral
            | Op::NewObjectDataLiteral { .. }
            | Op::EnterDisposableScope
            | Op::RegisterDisposable
            | Op::RegisterAsyncDisposable
            | Op::SetComputedFunctionName { .. }
            | Op::DefineObjectProperty(_)
            | Op::CopyObjectSpread
            | Op::EnumerateKeys { .. }
            | Op::ForInKeyIsEnumerable
            | Op::GetIterator
            | Op::GetAsyncIterator
            | Op::RequireObjectCoercible
            | Op::GetProp
            | Op::SetProp { .. }
            | Op::SetPropNamed { .. }
            | Op::SetPropIndex { .. }
            | Op::GetPrivate(_)
            | Op::SetPrivate(_)
            | Op::PrivateIn(_)
            | Op::DeleteProp { .. }
            | Op::RequireCallable
            | Op::Call(_)
            | Op::CallDirectEval { .. }
            | Op::CallSpread
            | Op::CallDirectEvalSpread { .. }
            | Op::IteratorClose { .. }
            | Op::New(_)
            | Op::NewSpread
            | Op::NewFunction(_)
            | Op::NewClass { .. }
            | Op::BeginClass { .. }
            | Op::DefineClassElement { .. }
            | Op::FinishClass
            | Op::SuperGet { .. }
            | Op::SuperReference
            | Op::SuperGetComputed
            | Op::SuperSet { .. }
            | Op::SuperSetComputed { .. }
            | Op::SuperMethod { .. }
            | Op::SuperMethodComputed
            | Op::CallResolved(_)
            | Op::CallResolvedGuardedMathUnary
            | Op::CallResolvedSpread
            | Op::SuperCall(_)
            | Op::SuperCallSpread
            | Op::Typeof
            | Op::ToString
            | Op::ToPropertyKey
            | Op::ToPropertyKeyForAccess
            | Op::ToNumeric
            | Op::Unary(_)
            | Op::Update(_)
            | Op::Binary(_)
            | Op::Jump(_)
            | Op::JumpIfFalse(_)
            | Op::JumpIfTrue(_)
            | Op::JumpIfNotNullish(_)
            | Op::AbruptJump(_)
            | Op::ExitTry
            | Op::Return
            | Op::Throw
            | Op::ThrowReferenceError(_)
            | Op::FunctionPrologueEnd
            | Op::Yield
            | Op::Await
            | Op::ImportCall { .. }
            | Op::ImportMeta => {}
        }

        prev_ended = !reachable || is_blocked || is_block_ending_op(op);
    }

    let mut def_last_use: Vec<u32> = Vec::new();
    for st in states {
        if let SlotState::SingleDef {
            def_pc, last_use, ..
        } = st
            && last_use > def_pc
            && let Ok(last_u32) = u32::try_from(last_use)
            && last_u32 != u32::MAX
        {
            if def_last_use.is_empty() {
                def_last_use.resize(code.len(), u32::MAX);
            }
            def_last_use[def_pc] = last_u32;
        }
    }

    if def_last_use.is_empty() {
        return CtmpForwardPlan::empty();
    }
    slot_writes.sort_unstable();

    CtmpForwardPlan {
        def_last_use,
        slot_writes,
    }
}
