//! Exhaustive local-slot access classification for stack-IR [`Op`]s.
//!
//! This module is the single source of truth for every frame-local slot
//! directly read, written, initialized, or cleared by an [`Op`], including
//! fused local receivers on [`Op::GetPropNamed`], [`Op::GetPropIndex`], and
//! [`Op::SetPropNamed`]. Because [`Op::for_each_local_slot_access`] matches
//! every [`Op`] variant without a wildcard arm (and destructures slot/cache
//! fields explicitly), adding a new `Op` variant or adding a slot-bearing
//! field fails to compile until it is classified here, preventing silent drift
//! between TDZ analysis, readonly upvalue detection, and slot-use tracking.
//! For that guarantee to hold, no arm may use `{ .. }`: every variant with
//! fields destructures them, binding the ones it ignores to `_` by name.

impl super::Bytecode {
    /// Recomputes [`super::FrameTemplate`] after post-lowering `RegCode` /
    /// `BindingPlan` mutation (for example `reg_lower::upvalue_call_fuse`).
    pub(in crate::bytecode) fn recompute_frame_template(&mut self) {
        self.frame_template = super::FrameTemplate::compute(self);
    }
}

/// Whether a callee's instructions leave the caller's promoted registers alone
/// while the callee runs inside the segment. Anything that could run other code
/// (a throw, a getter, a coercion) misses, and leaving the segment writes the
/// promoted registers back first.
pub(super) fn is_reg_code_global_isolated(insts: &[crate::bytecode::reg_code::RegInst]) -> bool {
    use crate::bytecode::reg_code::RegOp;
    insts.iter().all(|inst| {
        matches!(
            inst.op,
            RegOp::LoadConst
                | RegOp::Dup
                | RegOp::ClearReg
                | RegOp::LoadLocal
                | RegOp::LoadLocalOrUndefined
                | RegOp::StoreLocal
                | RegOp::AssignLocal
                | RegOp::StoreConstLocal
                | RegOp::ClearLocal
                | RegOp::Typeof
                | RegOp::ToNumeric
                | RegOp::Unary
                | RegOp::Update
                | RegOp::UpdateLocal
                | RegOp::Binary
                | RegOp::Add
                | RegOp::Sub
                | RegOp::Mul
                | RegOp::BinaryConst
                | RegOp::AddConst
                | RegOp::StrictEqConst
                | RegOp::Jump
                | RegOp::JumpIfFalse
                | RegOp::JumpIfTrue
                | RegOp::JumpIfNotNullish
                | RegOp::CompareJumpFalse
                | RegOp::CmpLtJumpFalse
                | RegOp::CompareConstJumpFalse
                | RegOp::CmpConstStrictEqJumpFalse
                | RegOp::LoadThis
                | RegOp::GetThisPropNamed
                | RegOp::GetPropNamed
                | RegOp::SetPropNamed
                | RegOp::Return
                | RegOp::Throw
                | RegOp::LoadRestArguments
                | RegOp::EndFinally
                | RegOp::RequireObjectCoercible
                | RegOp::RequireCallable
                | RegOp::Unreachable
        )
    })
}

#[inline(never)]
pub(in crate::bytecode) fn backward_branch_loop_span(
    insts: &[crate::bytecode::reg_code::RegInst],
) -> Option<(usize, usize)> {
    use crate::bytecode::reg_code::RegOp;
    let mut min_loop = usize::MAX;
    let mut max_loop = 0_usize;
    for (pc, inst) in insts.iter().enumerate() {
        let is_branch = matches!(
            inst.op,
            RegOp::Jump
                | RegOp::JumpIfFalse
                | RegOp::JumpIfTrue
                | RegOp::JumpIfNotNullish
                | RegOp::CompareJumpFalse
                | RegOp::CmpLtJumpFalse
                | RegOp::CompareConstJumpFalse
                | RegOp::CmpConstStrictEqJumpFalse
                | RegOp::CompareGlobalConstJumpFalse
        );
        if is_branch {
            let target = inst.imm as usize;
            if target <= pc {
                min_loop = min_loop.min(target);
                max_loop = max_loop.max(pc);
            }
        }
    }
    (min_loop <= max_loop).then_some((min_loop, max_loop))
}

pub(super) fn compute_promote_ro_upvalues(
    insts: &[crate::bytecode::reg_code::RegInst],
    received_upvalues_len: usize,
    received_upvalue_mask: u128,
) -> Option<(u32, u32)> {
    use crate::bytecode::reg_code::{
        FLAG_BIN_LHS_LOCAL, FLAG_BIN_RHS_LOCAL, FLAG_CALL_ARG0_TEMP, FLAG_CALL_ARG1_TEMP,
        FLAG_CMP_LHS_LOCAL, FLAG_CMP_RHS_LOCAL, FLAG_SRC_LOCAL, FLAG_UNARY_SRC_LOCAL, RegOp,
    };
    if received_upvalues_len == 0 || received_upvalues_len > 8 || (received_upvalue_mask >> 64) != 0
    {
        return None;
    }
    let (min_loop, max_loop) = backward_branch_loop_span(insts)?;
    let ro_mask = received_upvalue_mask as u64;
    let has_ro = |slot: u16| slot < 64 && (ro_mask & (1_u64 << slot)) != 0;
    let mut reads_ro = false;
    for inst in &insts[min_loop..=max_loop] {
        match inst.op {
            RegOp::StoreGlobalStrict
            | RegOp::StoreGlobalSloppy
            | RegOp::StoreLocalOrGlobalSloppy
            | RegOp::UpdateGlobal
            | RegOp::New
            | RegOp::NewSpread
            | RegOp::SuperCall
            | RegOp::SuperCallSpread
            | RegOp::CallSpread
            | RegOp::CallResolved
            | RegOp::CallGlobal
            | RegOp::GetMethodNamed
            | RegOp::CallResolvedSpread
            | RegOp::CallDirectEval
            | RegOp::CallDirectEvalSpread
            | RegOp::NewObjectLiteral
            | RegOp::NewObjectDataLiteral
            | RegOp::NewArray
            | RegOp::NewConstArray
            | RegOp::NewFunction
            | RegOp::NewClass
            | RegOp::GetIterator
            | RegOp::GetAsyncIterator
            | RegOp::IteratorStep
            | RegOp::EnumerateKeys
            | RegOp::ForInKeyIsEnumerable
            | RegOp::Yield
            | RegOp::YieldDelegate
            | RegOp::Await
            | RegOp::EnterTry
            | RegOp::Throw
            | RegOp::DeleteIdent
            | RegOp::DeleteProp => return None,
            RegOp::BinaryGlobal => {
                if inst.imm >= 2 {
                    return None;
                }
                let rhs_kind = inst.flags >> 5;
                if (rhs_kind == 1 && has_ro(inst.c)) || (rhs_kind == 3 && has_ro(inst.b)) {
                    reads_ro = true;
                }
            }
            RegOp::LoadLocal | RegOp::LoadLocalOrUndefined if has_ro(inst.b) => {
                reads_ro = true;
            }
            RegOp::CallLocal => {
                let argc_tag = inst.flags & 0x03;
                if has_ro(inst.b)
                    || (argc_tag != crate::bytecode::reg_code::CALL_CONTIGUOUS_ARGS_TAG
                        && ((argc_tag >= 1
                            && (inst.flags & FLAG_CALL_ARG0_TEMP) == 0
                            && has_ro(inst.c))
                            || (argc_tag >= 2
                                && (inst.flags & FLAG_CALL_ARG1_TEMP) == 0
                                && inst.imm < 64
                                && has_ro(inst.imm as u16))))
                {
                    reads_ro = true;
                }
            }
            RegOp::CallResolvedGuardedMathUnary
                if (inst.imm & crate::bytecode::reg_code::FUSED_GLOBAL_MATH_BIT) != 0 =>
            {
                return None;
            }
            RegOp::Add | RegOp::Sub | RegOp::Mul | RegOp::Binary
                if ((inst.flags & FLAG_BIN_LHS_LOCAL) != 0 && has_ro(inst.b))
                    || ((inst.flags & FLAG_BIN_RHS_LOCAL) != 0 && has_ro(inst.c)) =>
            {
                reads_ro = true;
            }
            RegOp::AddConst | RegOp::StrictEqConst | RegOp::BinaryConst
                if (inst.flags & FLAG_BIN_LHS_LOCAL) != 0 && has_ro(inst.b) =>
            {
                reads_ro = true;
            }
            RegOp::CompareJumpFalse | RegOp::CmpLtJumpFalse
                if ((inst.flags & FLAG_CMP_LHS_LOCAL) != 0 && has_ro(inst.b))
                    || ((inst.flags & FLAG_CMP_RHS_LOCAL) != 0 && has_ro(inst.c)) =>
            {
                reads_ro = true;
            }
            RegOp::CompareConstJumpFalse | RegOp::CmpConstStrictEqJumpFalse
                if (inst.flags & FLAG_CMP_LHS_LOCAL) != 0 && has_ro(inst.b) =>
            {
                reads_ro = true;
            }
            RegOp::GetPropNamed | RegOp::GetPropIndex
                if inst.b == crate::bytecode::reg_code::NO_REG && has_ro(inst.c) =>
            {
                reads_ro = true;
            }
            RegOp::GetProp
                if ((inst.flags & crate::bytecode::reg_code::FLAG_GET_OBJ_LOCAL) != 0
                    && has_ro(inst.b))
                    || ((inst.flags & crate::bytecode::reg_code::FLAG_GET_KEY_LOCAL) != 0
                        && has_ro(inst.c)) =>
            {
                reads_ro = true;
            }
            RegOp::SetPropNamed | RegOp::SetPropIndex
                if ((inst.flags & crate::bytecode::reg_code::FLAG_SET_NAMED_OBJ_LOCAL) != 0
                    && has_ro(inst.b))
                    || ((inst.flags & crate::bytecode::reg_code::FLAG_SET_NAMED_VAL_LOCAL)
                        != 0
                        && has_ro(inst.c)) =>
            {
                reads_ro = true;
            }
            RegOp::Unary if (inst.flags & FLAG_UNARY_SRC_LOCAL) != 0 && has_ro(inst.b) => {
                reads_ro = true;
            }
            RegOp::JumpIfFalse | RegOp::JumpIfTrue | RegOp::JumpIfNotNullish | RegOp::Return
                if (inst.flags & FLAG_SRC_LOCAL) != 0 && has_ro(inst.a) =>
            {
                reads_ro = true;
            }
            _ => {}
        }
    }
    reads_ro.then_some((min_loop as u32, max_loop as u32))
}

pub(super) fn compute_promote_extra_globals(
    insts: &[crate::bytecode::reg_code::RegInst],
    received_upvalues_len: usize,
) -> bool {
    use crate::bytecode::reg_code::RegOp;
    if received_upvalues_len != 0 {
        return false;
    }
    let Some((min_loop, max_loop)) = backward_branch_loop_span(insts) else {
        return false;
    };
    insts[min_loop..=max_loop].iter().any(|inst| {
        matches!(
            inst.op,
            RegOp::StoreGlobalStrict
                | RegOp::StoreGlobalSloppy
                | RegOp::StoreLocalOrGlobalSloppy
                | RegOp::UpdateGlobal
        ) || (inst.op == RegOp::BinaryGlobal && inst.imm >= 2)
    })
}

use super::{ObjectRestExclusion, Op, decode_index_receiver};

/// Classification of a direct frame-local slot reference on a stack-IR [`Op`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::bytecode) enum LocalSlotAccess {
    /// Declaration/initialization store (`Op::StoreLocal`); initializes the
    /// slot and does not observe TDZ.
    InitStore,
    /// Resets or clears the slot (`Op::ClearLocal`, `Op::FreshIterationScope`,
    /// `Op::EnterTry` cleanup/catch clears).
    Clear,
    /// Reads (or inspects) the slot, observing TDZ if uninitialized.
    ObserveRead,
    /// Mutates or assigns the slot, observing TDZ and `const` mutability.
    ObserveWrite,
}

impl Op {
    /// Visits every frame-local slot directly read, written, initialized, or
    /// cleared by this stack-IR instruction (excluding nested function/class
    /// capture metadata).
    #[inline(always)]
    pub(in crate::bytecode) fn for_each_local_slot_access(
        &self,
        mut visit: impl FnMut(usize, LocalSlotAccess),
    ) {
        self.for_each_local_slot_access_dyn(&mut visit);
    }

    #[inline(never)]
    fn for_each_local_slot_access_dyn(&self, visit: &mut dyn FnMut(usize, LocalSlotAccess)) {
        use LocalSlotAccess::{Clear, InitStore, ObserveRead, ObserveWrite};
        match self {
            Self::LoadLocal(slot) | Self::LoadLocalOrUndefined(slot) => visit(*slot, ObserveRead),
            Self::StoreLocal(slot) => visit(*slot, InitStore),
            Self::ClearLocal(slot) => visit(*slot, Clear),
            Self::AssignLocal(slot)
            | Self::AppendStringLiteralLocal {
                slot,
                value: _,
                discard: _,
            }
            | Self::StoreGlobalSloppy { slot, name: _ }
            | Self::StoreLocalOrGlobalSloppy { slot, name: _ } => visit(*slot, ObserveWrite),
            Self::LoadIdentWith {
                name: _,
                slot,
                is_strict: _,
            }
            | Self::TypeofIdentWith { name: _, slot }
            | Self::DeleteIdentWith { name: _, slot } => {
                if let Some(slot) = *slot {
                    visit(slot, ObserveRead);
                }
            }
            Self::ResolveIdentWith {
                name: _,
                slot,
                object_slot,
            } => {
                if let Some(slot) = *slot {
                    visit(slot, ObserveRead);
                }
                visit(*object_slot, ObserveWrite);
            }
            Self::LoadResolvedIdentWith {
                name: _,
                slot,
                object_slot,
                is_strict: _,
            } => {
                if let Some(slot) = *slot {
                    visit(slot, ObserveRead);
                }
                visit(*object_slot, ObserveRead);
            }
            Self::StoreIdentWith {
                name: _,
                slot,
                is_strict: _,
            } => {
                if let Some(slot) = *slot {
                    visit(slot, ObserveWrite);
                }
            }
            Self::StoreResolvedIdentWith {
                name: _,
                slot,
                object_slot,
                is_strict: _,
            } => {
                if let Some(slot) = *slot {
                    visit(slot, ObserveWrite);
                }
                visit(*object_slot, ObserveRead);
            }
            Self::GetPropNamed {
                key: _,
                name: _,
                cache,
            } => {
                if let Some(slot) = cache.local_slot() {
                    visit(slot, ObserveRead);
                }
            }
            Self::GetPropIndex(encoded) => {
                if let (_, Some(slot)) = decode_index_receiver(*encoded) {
                    visit(slot, ObserveRead);
                }
            }
            Self::SetPropNamed {
                key: _,
                name: _,
                cache,
                is_strict: _,
            } => {
                if let Some(slot) = cache.as_ref().and_then(|c| c.local_slot()) {
                    visit(slot, ObserveRead);
                }
            }
            Self::AsyncIteratorComplete { done_slot } | Self::IteratorRest { done_slot } => {
                visit(*done_slot, ObserveWrite)
            }
            Self::IteratorStep {
                iterator_slot,
                next_slot,
                done_slot,
            } => {
                visit(*iterator_slot, ObserveRead);
                visit(*next_slot, ObserveRead);
                visit(*done_slot, ObserveWrite);
            }
            Self::ObjectRestExcluding { excluded } => {
                for item in excluded {
                    if let ObjectRestExclusion::Local(slot) = *item {
                        visit(slot, ObserveRead);
                    }
                }
            }
            Self::YieldDelegate {
                iterator_slot,
                next_slot,
                async_delegate: _,
            } => {
                visit(*iterator_slot, ObserveWrite);
                visit(*next_slot, ObserveWrite);
            }
            Self::EndFinally(completion)
            | Self::DisposeScope(completion)
            | Self::DisposeAsyncStep(completion)
            | Self::DisposeAsyncRejected(completion) => {
                visit(completion.kind(), ObserveWrite);
                visit(completion.value(), ObserveWrite);
            }
            Self::EnterTry {
                catch: _,
                finally,
                end: _,
            } => {
                if let Some(finally) = finally {
                    visit(finally.completion.kind(), ObserveWrite);
                    visit(finally.completion.value(), ObserveWrite);
                }
            }
            Self::FreshIterationScope(slots) => {
                for &slot in slots {
                    visit(slot, Clear);
                }
            }
            Self::LoadConst(_)
            | Self::LoadThis
            | Self::LoadNewTarget
            | Self::LoadRestArguments
            | Self::AppendStringLiteralGlobal {
                name: _,
                value: _,
                is_strict: _,
                discard: _,
            }
            | Self::DefineGlobalVar(_)
            | Self::LoadGlobal(_)
            | Self::StoreGlobalStrict(_)
            | Self::TypeofGlobal(_)
            | Self::EnterWith
            | Self::ExitWith
            | Self::Pop
            | Self::Dup
            | Self::NewArray { elements: _ }
            | Self::NewConstArray(_)
            | Self::ExtendArray { elements: _ }
            | Self::NewTemplateObject {
                site: _,
                cooked: _,
                raw: _,
            }
            | Self::NewRegExp {
                pattern: _,
                flags: _,
            }
            | Self::NewObjectLiteral
            | Self::NewObjectDataLiteral { shape: _ }
            | Self::EnterDisposableScope
            | Self::RegisterDisposable
            | Self::RegisterAsyncDisposable
            | Self::SetComputedFunctionName(_)
            | Self::DefineObjectProperty(_)
            | Self::CopyObjectSpread
            | Self::EnumerateKeys { cache: _ }
            | Self::ForInKeyIsEnumerable
            | Self::GetIterator
            | Self::GetAsyncIterator
            | Self::RequireObjectCoercible
            | Self::GetProp
            | Self::SetProp { is_strict: _ }
            | Self::GetPrivate(_)
            | Self::SetPrivate(_)
            | Self::PrivateIn(_)
            | Self::DeleteProp { is_strict: _ }
            | Self::DeleteIdent(_)
            | Self::RequireCallable
            | Self::Call(_)
            | Self::CallDirectEval {
                argc: _,
                is_strict: _,
            }
            | Self::CallSpread
            | Self::CallDirectEvalSpread { is_strict: _ }
            | Self::IteratorClose { swallow: _ }
            | Self::New(_)
            | Self::NewSpread
            | Self::NewFunction {
                name: _,
                has_name_binding: _,
                params: _,
                local_names: _,
                lexical_captures: _,
                bytecode: _,
                constructable: _,
                is_strict: _,
                lexical_this: _,
                lexical_arguments: _,
                is_generator: _,
                is_async: _,
                source_text: _,
            }
            | Self::NewClass { definition: _ }
            | Self::BeginClass { has_heritage: _ }
            | Self::DefineClassElement {
                index: _,
                computed_key: _,
            }
            | Self::FinishClass
            | Self::SuperGet { key: _, name: _ }
            | Self::SuperReference
            | Self::SuperGetComputed
            | Self::SuperSet {
                key: _,
                is_strict: _,
            }
            | Self::SuperSetComputed { is_strict: _ }
            | Self::SuperMethod { key: _, name: _ }
            | Self::SuperMethodComputed
            | Self::CallResolved(_)
            | Self::CallResolvedGuardedMathUnary
            | Self::CallResolvedSpread
            | Self::SuperCall(_)
            | Self::SuperCallSpread
            | Self::Typeof
            | Self::ToString
            | Self::ToPropertyKey
            | Self::ToPropertyKeyForAccess
            | Self::ToNumeric
            | Self::Unary(_)
            | Self::Update(_)
            | Self::Binary(_)
            | Self::Jump(_)
            | Self::JumpIfFalse(_)
            | Self::JumpIfTrue(_)
            | Self::JumpIfNotNullish(_)
            | Self::AbruptJump(_)
            | Self::ExitTry
            | Self::Return
            | Self::Throw
            | Self::ThrowReferenceError(_)
            | Self::FunctionPrologueEnd
            | Self::Yield
            | Self::Await
            | Self::ImportCall { has_options: _ }
            | Self::ImportMeta
            | Self::SetPropIndex {
                index: _,
                is_strict: _,
            }
            | Self::BindingBoundary {
                event: _,
                cleanup: _,
            } => {}
        }
    }
}
