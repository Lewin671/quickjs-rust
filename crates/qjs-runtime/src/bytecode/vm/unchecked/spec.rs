//! Exhaustive operand-kind specification table (`op_spec`) driving both
//! construction-time verification (`VerifiedInsts::verify`) and compile-time
//! checked accessors on `OpInst`.

use crate::bytecode::reg_code::RegOp;

/// Complete ordered table of all [`RegOp`] discriminants, statically checked
/// below so `ALL_REG_OPS[op as usize] == op` for every variant.
pub(in crate::bytecode) const ALL_REG_OPS: &[RegOp] = &[
    RegOp::LoadConst,
    RegOp::Dup,
    RegOp::ClearReg,
    RegOp::LoadLocal,
    RegOp::LoadLocalOrUndefined,
    RegOp::StoreLocal,
    RegOp::AssignLocal,
    RegOp::StoreConstLocal,
    RegOp::ClearLocal,
    RegOp::LoadThis,
    RegOp::GetThisPropNamed,
    RegOp::GetThisMethodNamed,
    RegOp::LoadNewTarget,
    RegOp::AppendStringLiteralLocal,
    RegOp::AppendStringLiteralGlobal,
    RegOp::DefineGlobalVar,
    RegOp::LoadGlobal,
    RegOp::StoreGlobalStrict,
    RegOp::StoreGlobalSloppy,
    RegOp::StoreLocalOrGlobalSloppy,
    RegOp::UpdateGlobal,
    RegOp::TypeofGlobal,
    RegOp::DeleteIdent,
    RegOp::EnterWith,
    RegOp::ExitWith,
    RegOp::LoadIdentWith,
    RegOp::ResolveIdentWith,
    RegOp::LoadResolvedIdentWith,
    RegOp::StoreIdentWith,
    RegOp::StoreResolvedIdentWith,
    RegOp::TypeofIdentWith,
    RegOp::DeleteIdentWith,
    RegOp::NewArray,
    RegOp::NewConstArray,
    RegOp::ExtendArray,
    RegOp::NewTemplateObject,
    RegOp::NewRegExp,
    RegOp::NewObjectLiteral,
    RegOp::NewObjectDataLiteral,
    RegOp::EnterDisposableScope,
    RegOp::RegisterDisposable,
    RegOp::RegisterAsyncDisposable,
    RegOp::DisposeScope,
    RegOp::DisposeAsyncStep,
    RegOp::DisposeAsyncRejected,
    RegOp::SetComputedFunctionName,
    RegOp::DefineObjectProperty,
    RegOp::CopyObjectSpread,
    RegOp::EnumerateKeys,
    RegOp::ForInKeyIsEnumerable,
    RegOp::BindingBoundary,
    RegOp::Typeof,
    RegOp::GetPropNamed,
    RegOp::GetMethodNamed,
    RegOp::GetPropIndex,
    RegOp::GetProp,
    RegOp::SetProp,
    RegOp::SetPropNamed,
    RegOp::SetPropIndex,
    RegOp::GetPrivate,
    RegOp::SetPrivate,
    RegOp::PrivateIn,
    RegOp::DeleteProp,
    RegOp::GetIterator,
    RegOp::GetAsyncIterator,
    RegOp::AsyncIteratorComplete,
    RegOp::IteratorStep,
    RegOp::IteratorRest,
    RegOp::IteratorClose,
    RegOp::ObjectRestExcluding,
    RegOp::RequireObjectCoercible,
    RegOp::RequireCallable,
    RegOp::Call,
    RegOp::CallLocal,
    RegOp::CallGlobal,
    RegOp::CallDirectEval,
    RegOp::CallSpread,
    RegOp::CallDirectEvalSpread,
    RegOp::CallResolved,
    RegOp::CallResolvedGuardedMathUnary,
    RegOp::CallResolvedSpread,
    RegOp::New,
    RegOp::NewSpread,
    RegOp::SuperCall,
    RegOp::SuperCallSpread,
    RegOp::NewFunction,
    RegOp::NewClass,
    RegOp::BeginClass,
    RegOp::DefineClassElement,
    RegOp::FinishClass,
    RegOp::SuperGet,
    RegOp::SuperReference,
    RegOp::SuperGetComputed,
    RegOp::SuperSet,
    RegOp::SuperSetComputed,
    RegOp::SuperMethod,
    RegOp::SuperMethodComputed,
    RegOp::ToString,
    RegOp::ToPropertyKey,
    RegOp::ToPropertyKeyForAccess,
    RegOp::ToNumeric,
    RegOp::Unary,
    RegOp::Update,
    RegOp::UpdateLocal,
    RegOp::Binary,
    RegOp::Add,
    RegOp::Sub,
    RegOp::Mul,
    RegOp::BinaryConst,
    RegOp::AddConst,
    RegOp::StrictEqConst,
    RegOp::BinaryGlobal,
    RegOp::Jump,
    RegOp::JumpIfFalse,
    RegOp::JumpIfTrue,
    RegOp::JumpIfNotNullish,
    RegOp::CompareJumpFalse,
    RegOp::CmpLtJumpFalse,
    RegOp::CompareConstJumpFalse,
    RegOp::CmpConstStrictEqJumpFalse,
    RegOp::CompareGlobalConstJumpFalse,
    RegOp::AbruptJump,
    RegOp::FreshIterationScope,
    RegOp::EnterTry,
    RegOp::ExitTry,
    RegOp::BeginFinally,
    RegOp::EndFinally,
    RegOp::Return,
    RegOp::Throw,
    RegOp::ThrowReferenceError,
    RegOp::FunctionPrologueEnd,
    RegOp::Yield,
    RegOp::Await,
    RegOp::YieldDelegate,
    RegOp::ImportCall,
    RegOp::ImportMeta,
    RegOp::Unreachable,
];

const _: () = {
    assert!(ALL_REG_OPS.len() == (RegOp::Unreachable as usize) + 1);
    let mut i = 0;
    while i < ALL_REG_OPS.len() {
        assert!(ALL_REG_OPS[i] as usize == i);
        i += 1;
    }
};

#[inline(always)]
pub(super) const fn reg_op_from_u8(raw: u8) -> RegOp {
    ALL_REG_OPS[raw as usize]
}

/// Operand classification for `a`, `b`, and `c` fields of a `RegInst`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::bytecode::vm) enum FieldKind {
    /// Not verified for unchecked indexing (unused, count, or checked elsewhere).
    Other,
    /// Always a register index `< num_registers`.
    Reg,
    /// Register index `< num_registers` unless equal to `NO_REG`.
    OptReg,
    /// Register index `< num_registers` iff `inst.b == NO_REG`.
    RegIfBIsNoReg,
    /// Register index `< num_registers` iff `(inst.flags & FLAG_UPDATE_PRODUCE_VALUE) != 0`.
    RegIfUpdateProducesValue,
    /// Register index `< num_registers` iff `(inst.flags & FLAG_SET_OBJ_LOCAL) == 0`.
    RegIfSetObjNotLocal,
    /// Register index `< num_registers` iff `(inst.flags & FLAG_SET_KEY_LOCAL) == 0`.
    RegIfSetKeyNotLocal,
    /// Constant pool index `< num_constants`.
    Const,
    /// Global binding cache index `< num_global_caches`.
    GlobalCache,
}

/// Operand classification for the `imm` field of a `RegInst`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::bytecode::vm) enum ImmKind {
    /// Not verified for unchecked indexing.
    Other,
    /// Jump target PC `< insts.len()`.
    JumpTarget,
    /// Constant pool index `< num_constants`.
    Const,
    /// `named_get_sites` index `< num_named_get_sites`.
    NamedGetSite,
    /// `named_set_sites` index `< num_named_set_sites`.
    NamedSetSite,
    /// Packed `SetProp` local slots: lo16 is reg if `FLAG_SET_OBJ_LOCAL`,
    /// hi16 is reg if `FLAG_SET_KEY_LOCAL`.
    SetPropLocalSlots,
}

/// Complete operand-kind specification for a single [`RegOp`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::bytecode::vm) struct OpSpec {
    pub(in crate::bytecode::vm) a: FieldKind,
    pub(in crate::bytecode::vm) b: FieldKind,
    pub(in crate::bytecode::vm) c: FieldKind,
    pub(in crate::bytecode::vm) imm: ImmKind,
    /// True iff `Vm::dispatch` can never fall through to `pc + 1` after this op
    /// (it either jumps to a verified target or exits the segment).
    pub(in crate::bytecode::vm) terminator: bool,
}

impl OpSpec {
    const OTHER: Self = Self {
        a: FieldKind::Other,
        b: FieldKind::Other,
        c: FieldKind::Other,
        imm: ImmKind::Other,
        terminator: false,
    };

    const TERMINATOR: Self = Self {
        terminator: true,
        ..Self::OTHER
    };

    const fn new(a: FieldKind, b: FieldKind, c: FieldKind, imm: ImmKind, terminator: bool) -> Self {
        Self {
            a,
            b,
            c,
            imm,
            terminator,
        }
    }
}

/// Single authoritative, **exhaustive** operand-kind table for every [`RegOp`]
/// (no wildcard arm). Drives both `VerifiedInsts::verify` and every
/// compile-time checked accessor on `OpInst`.
#[inline(always)]
pub(in crate::bytecode::vm) const fn op_spec(op: RegOp) -> OpSpec {
    use FieldKind as F;
    use ImmKind as I;
    match op {
        // --- Hot register / constant / binding ops ---
        RegOp::BindingBoundary => OpSpec::OTHER,
        RegOp::LoadConst | RegOp::StoreConstLocal => {
            OpSpec::new(F::Reg, F::Other, F::Other, I::Const, false)
        }
        RegOp::Dup
        | RegOp::LoadLocal
        | RegOp::StoreLocal
        | RegOp::AssignLocal
        | RegOp::Unary
        | RegOp::ToPropertyKeyForAccess
        | RegOp::ToNumeric
        | RegOp::Update => OpSpec::new(F::Reg, F::Reg, F::Other, I::Other, false),
        RegOp::ClearReg
        | RegOp::ClearLocal
        | RegOp::LoadThis
        | RegOp::RequireObjectCoercible
        | RegOp::RequireCallable => OpSpec::new(F::Reg, F::Other, F::Other, I::Other, false),
        RegOp::UpdateLocal => OpSpec::new(
            F::Reg,
            F::RegIfUpdateProducesValue,
            F::Other,
            I::Other,
            false,
        ),

        // --- Property access ops ---
        RegOp::GetPropNamed | RegOp::GetMethodNamed => {
            OpSpec::new(F::Reg, F::OptReg, F::RegIfBIsNoReg, I::NamedGetSite, false)
        }
        RegOp::GetThisPropNamed | RegOp::GetThisMethodNamed => {
            OpSpec::new(F::Reg, F::Other, F::Other, I::NamedGetSite, false)
        }
        RegOp::SetPropNamed => OpSpec::new(F::Other, F::OptReg, F::Reg, I::NamedSetSite, false),
        RegOp::GetProp => OpSpec::new(F::Reg, F::Reg, F::Reg, I::Other, false),
        RegOp::SetProp => OpSpec::new(
            F::RegIfSetObjNotLocal,
            F::RegIfSetKeyNotLocal,
            F::Reg,
            I::SetPropLocalSlots,
            false,
        ),
        RegOp::GetPropIndex => OpSpec::new(F::Reg, F::OptReg, F::RegIfBIsNoReg, I::Other, false),
        RegOp::SetPropIndex => OpSpec::OTHER,

        // --- Arithmetic / binary ops ---
        RegOp::Add | RegOp::Sub | RegOp::Mul | RegOp::Binary => {
            OpSpec::new(F::Reg, F::Reg, F::Reg, I::Other, false)
        }
        RegOp::AddConst | RegOp::StrictEqConst | RegOp::BinaryConst => {
            OpSpec::new(F::Reg, F::Reg, F::Const, I::Other, false)
        }

        // --- Calls ---
        RegOp::Call => OpSpec::new(F::Other, F::Reg, F::Other, I::Other, false),
        RegOp::CallLocal
        | RegOp::CallGlobal
        | RegOp::CallDirectEval
        | RegOp::CallSpread
        | RegOp::CallDirectEvalSpread
        | RegOp::CallResolved
        | RegOp::CallResolvedGuardedMathUnary
        | RegOp::CallResolvedSpread
        | RegOp::New
        | RegOp::NewSpread
        | RegOp::SuperCall
        | RegOp::SuperCallSpread => OpSpec::OTHER,

        // --- Branches & fused compare-jumps ---
        RegOp::Jump => OpSpec::new(F::Other, F::Other, F::Other, I::JumpTarget, true),
        RegOp::JumpIfFalse | RegOp::JumpIfTrue | RegOp::JumpIfNotNullish => {
            OpSpec::new(F::Reg, F::Other, F::Other, I::JumpTarget, false)
        }
        RegOp::CompareJumpFalse | RegOp::CmpLtJumpFalse => {
            OpSpec::new(F::Reg, F::Reg, F::Reg, I::JumpTarget, false)
        }
        RegOp::CompareConstJumpFalse | RegOp::CmpConstStrictEqJumpFalse => {
            OpSpec::new(F::Reg, F::Reg, F::Const, I::JumpTarget, false)
        }
        RegOp::CompareGlobalConstJumpFalse => {
            OpSpec::new(F::Reg, F::GlobalCache, F::Const, I::JumpTarget, false)
        }

        // --- Dispatch terminators (always exit 'dispatch without falling through) ---
        RegOp::Return => OpSpec::new(F::Reg, F::Other, F::Other, I::Other, true),
        RegOp::Throw
        | RegOp::ThrowReferenceError
        | RegOp::AbruptJump
        | RegOp::Unreachable
        | RegOp::Yield
        | RegOp::Await
        | RegOp::YieldDelegate => OpSpec::TERMINATOR,

        RegOp::LoadGlobal | RegOp::StoreGlobalStrict => {
            OpSpec::new(F::Reg, F::Other, F::Other, I::Other, false)
        }
        RegOp::StoreGlobalSloppy | RegOp::StoreLocalOrGlobalSloppy => {
            OpSpec::new(F::Reg, F::Reg, F::Other, I::Other, false)
        }

        // --- Other cold / segment-exit opcodes (checked in OOL / frame handlers) ---
        RegOp::LoadLocalOrUndefined
        | RegOp::LoadNewTarget
        | RegOp::AppendStringLiteralLocal
        | RegOp::AppendStringLiteralGlobal
        | RegOp::DefineGlobalVar
        | RegOp::UpdateGlobal
        | RegOp::TypeofGlobal
        | RegOp::DeleteIdent
        | RegOp::EnterWith
        | RegOp::ExitWith
        | RegOp::LoadIdentWith
        | RegOp::ResolveIdentWith
        | RegOp::LoadResolvedIdentWith
        | RegOp::StoreIdentWith
        | RegOp::StoreResolvedIdentWith
        | RegOp::TypeofIdentWith
        | RegOp::DeleteIdentWith
        | RegOp::NewArray
        | RegOp::NewConstArray
        | RegOp::ExtendArray
        | RegOp::NewTemplateObject
        | RegOp::NewRegExp
        | RegOp::NewObjectLiteral
        | RegOp::NewObjectDataLiteral
        | RegOp::EnterDisposableScope
        | RegOp::RegisterDisposable
        | RegOp::RegisterAsyncDisposable
        | RegOp::DisposeScope
        | RegOp::DisposeAsyncStep
        | RegOp::DisposeAsyncRejected
        | RegOp::SetComputedFunctionName
        | RegOp::DefineObjectProperty
        | RegOp::CopyObjectSpread
        | RegOp::EnumerateKeys
        | RegOp::ForInKeyIsEnumerable
        | RegOp::GetPrivate
        | RegOp::SetPrivate
        | RegOp::PrivateIn
        | RegOp::DeleteProp
        | RegOp::GetIterator
        | RegOp::GetAsyncIterator
        | RegOp::AsyncIteratorComplete
        | RegOp::IteratorStep
        | RegOp::IteratorRest
        | RegOp::IteratorClose
        | RegOp::ObjectRestExcluding
        | RegOp::NewFunction
        | RegOp::NewClass
        | RegOp::BeginClass
        | RegOp::DefineClassElement
        | RegOp::FinishClass
        | RegOp::SuperGet
        | RegOp::SuperReference
        | RegOp::SuperGetComputed
        | RegOp::SuperSet
        | RegOp::SuperSetComputed
        | RegOp::SuperMethod
        | RegOp::SuperMethodComputed
        | RegOp::Typeof
        | RegOp::ToString
        | RegOp::ToPropertyKey
        | RegOp::BinaryGlobal
        | RegOp::FreshIterationScope
        | RegOp::EnterTry
        | RegOp::ExitTry
        | RegOp::BeginFinally
        | RegOp::EndFinally
        | RegOp::FunctionPrologueEnd
        | RegOp::ImportCall
        | RegOp::ImportMeta => OpSpec::OTHER,
    }
}

/// Returns `true` iff `op` is a dispatch terminator according to [`op_spec`].
#[inline(always)]
pub(in crate::bytecode) const fn is_dispatch_terminator(op: RegOp) -> bool {
    op_spec(op).terminator
}

/// True iff `op.imm` holds a jump-target PC (`ImmKind::JumpTarget` or `AbruptJump`).
pub(in crate::bytecode) const fn op_has_jump_target_imm(op: RegOp) -> bool {
    matches!(op_spec(op).imm, ImmKind::JumpTarget) || matches!(op, RegOp::AbruptJump)
}
