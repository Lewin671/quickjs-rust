//! Single canonical compile-time metadata table for every [`RegOp`].
//!
//! Eliminates repeated 137-arm opcode `match` tables across
//! `vm/unchecked/spec.rs` and `reg_lower/{static_locals,branch_diversity,
//! upvalue_call_fuse,verify,single_op}.rs`. Every lookup is a `const` O(1)
//! array index into [`REG_OP_META`] (zero runtime VM dispatch impact), and
//! adding a new [`RegOp`] variant is a compile error here until classified.

use crate::bytecode::reg_code::{
    FLAG_BIN_CONST_STATIC, FLAG_CMP_CONST_STATIC, FLAG_GET_NAMED_STATIC, FLAG_GET_PROP_STATIC,
    FLAG_LOCAL_OP_STATIC, FLAG_SET_NAMED_STATIC, FLAG_SET_PROP_STATIC, FLAG_SPEC_BIN_STATIC,
    FLAG_SPEC_CMP_STATIC, FLAG_SRC_STATIC, FLAG_UNARY_STATIC, FLAG_UPDATE_STATIC, RegOp,
};

use super::StaticMark;

// Encoded `FieldKind` discriminants shared with `vm/unchecked/spec.rs`.
pub(crate) const FIELD_OTHER: u8 = 0;
pub(crate) const FIELD_REG: u8 = 1;
pub(crate) const FIELD_OPT_REG: u8 = 2;
pub(crate) const FIELD_REG_IF_B_IS_NO_REG: u8 = 3;
pub(crate) const FIELD_REG_IF_UPDATE_PRODUCES_VALUE: u8 = 4;
pub(crate) const FIELD_REG_IF_SET_OBJ_NOT_LOCAL: u8 = 5;
pub(crate) const FIELD_REG_IF_SET_KEY_NOT_LOCAL: u8 = 6;
pub(crate) const FIELD_CONST: u8 = 7;
pub(crate) const FIELD_GLOBAL_CACHE: u8 = 8;

// Encoded `ImmKind` discriminants shared with `vm/unchecked/spec.rs`.
pub(crate) const IMM_OTHER: u8 = 0;
pub(crate) const IMM_JUMP_TARGET: u8 = 1;
pub(crate) const IMM_CONST: u8 = 2;
pub(crate) const IMM_NAMED_GET_SITE: u8 = 3;
pub(crate) const IMM_NAMED_SET_SITE: u8 = 4;
pub(crate) const IMM_SET_PROP_LOCAL_SLOTS: u8 = 5;

/// Classification of how a `RegInst` writes a frame local slot (or introduces
/// a dynamic-scope write hazard), shared by `upvalue_call_fuse` and `verify`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub(in crate::bytecode::reg_lower) enum LocalWriteKind {
    None,
    DynamicHazard,
    SlotA,
    SlotB,
    UpdateGlobal,
    BinaryGlobal,
    /// Writes `inst.a` when `FLAG_BIN_ASSIGN_DST` is set (`require_fast_local = false`).
    AssignDstBin,
    /// Writes `inst.a` when `FLAG_DST_ASSIGN_LOCAL` is set (`require_fast_local = true`).
    AssignDstLocal,
    /// Writes `inst.a` when `FLAG_GET_ASSIGN_DST` is set (`require_fast_local = true`).
    AssignDstGetProp,
}

/// Classification of which frame registers a pre-specialization `RegInst` may
/// write, driving `single_op::compute_written_ranges`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub(in crate::bytecode::reg_lower) enum WrittenRegsKind {
    None,
    RegA,
    RegB,
    RegAB,
    RegAPair,
    Custom,
    SpecializedUnreachable,
}

/// Classification of which temporary registers a `RegInst` may read or write,
/// driving `upvalue_call_fuse::inst_may_touch_temp_reg`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub(in crate::bytecode::reg_lower) enum TempTouchKind {
    None,
    RegA,
    RegB,
    RegAB,
    RegABC,
    RangeABOpt,
    RangeAB,
    CallLocal,
    CallGlobal,
    Conservative,
}

/// Classification of how a `RegInst` participates in `branch_diversity`'s
/// `executed_path_signature` and `withhold_cost`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub(in crate::bytecode::reg_lower) enum DiversityKind {
    Default,
    GetMethodNamed,
    SpecBin,
    SpecBinConst,
    Binary,
    BinaryConst,
    StrictEqConst,
    Unary,
    GetPropNamedOrIndex,
    GetThisPropNamed,
    GetProp,
    SetProp,
    SetPropNamedOrIndex,
    StoreOrAssignLocal,
    UpdateLocal,
    LoadOrStoreConstLocal,
    RequireObjectCoercible,
}

/// Complete compile-time metadata record for a single [`RegOp`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::bytecode::reg_lower) struct RegOpMeta {
    pub(crate) a: u8,
    pub(crate) b: u8,
    pub(crate) c: u8,
    pub(crate) imm: u8,
    pub(crate) terminator: bool,
    pub(in crate::bytecode::reg_lower) static_mark: Option<StaticMark>,
    pub(in crate::bytecode::reg_lower) local_write: LocalWriteKind,
    pub(in crate::bytecode::reg_lower) written_regs: WrittenRegsKind,
    pub(in crate::bytecode::reg_lower) temp_touch: TempTouchKind,
    pub(in crate::bytecode::reg_lower) diversity: DiversityKind,
}

impl RegOpMeta {
    const DEFAULT: Self = Self {
        a: FIELD_OTHER,
        b: FIELD_OTHER,
        c: FIELD_OTHER,
        imm: IMM_OTHER,
        terminator: false,
        static_mark: None,
        local_write: LocalWriteKind::None,
        written_regs: WrittenRegsKind::None,
        temp_touch: TempTouchKind::Conservative,
        diversity: DiversityKind::Default,
    };

    const fn spec(mut self, a: u8, b: u8, c: u8, imm: u8) -> Self {
        self.a = a;
        self.b = b;
        self.c = c;
        self.imm = imm;
        self
    }

    const fn term(mut self) -> Self {
        self.terminator = true;
        self
    }

    const fn sflag(mut self, bit: u8) -> Self {
        self.static_mark = Some(StaticMark::Flag(bit));
        self
    }

    const fn sbin_imm(mut self) -> Self {
        self.static_mark = Some(StaticMark::BinaryImm);
        self
    }

    const fn lwrite(mut self, kind: LocalWriteKind) -> Self {
        self.local_write = kind;
        self
    }

    const fn written(mut self, kind: WrittenRegsKind) -> Self {
        self.written_regs = kind;
        self
    }

    const fn touch(mut self, kind: TempTouchKind) -> Self {
        self.temp_touch = kind;
        self
    }

    const fn div(mut self, kind: DiversityKind) -> Self {
        self.diversity = kind;
        self
    }

    #[inline(always)]
    pub(in crate::bytecode::reg_lower) const fn is_cond_jump(self) -> bool {
        self.imm == IMM_JUMP_TARGET && !self.terminator
    }
}

macro_rules! define_reg_op_meta {
    ($($op:ident => $meta:expr,)*) => {
        /// Complete ordered table of all [`RegOp`] discriminants, statically
        /// verified so `ALL_REG_OPS[op as usize] == op` for every variant.
        pub(in crate::bytecode) const ALL_REG_OPS: &[RegOp] = &[
            $(RegOp::$op,)*
        ];

        /// Exhaustive O(1) metadata table indexed by `RegOp as usize`.
        pub(in crate::bytecode::reg_lower) const REG_OP_META: [RegOpMeta; (RegOp::Unreachable as usize) + 1] = {
            use DiversityKind as D;
            use LocalWriteKind as L;
            use RegOpMeta as M;
            use TempTouchKind as T;
            use WrittenRegsKind as W;
            const O: u8 = FIELD_OTHER;
            const R: u8 = FIELD_REG;
            const OR: u8 = FIELD_OPT_REG;
            const RNB: u8 = FIELD_REG_IF_B_IS_NO_REG;
            const RUP: u8 = FIELD_REG_IF_UPDATE_PRODUCES_VALUE;
            const RSO: u8 = FIELD_REG_IF_SET_OBJ_NOT_LOCAL;
            const RSK: u8 = FIELD_REG_IF_SET_KEY_NOT_LOCAL;
            const FC: u8 = FIELD_CONST;
            const FG: u8 = FIELD_GLOBAL_CACHE;
            const IO: u8 = IMM_OTHER;
            const IJ: u8 = IMM_JUMP_TARGET;
            const IC: u8 = IMM_CONST;
            const IG: u8 = IMM_NAMED_GET_SITE;
            const IS: u8 = IMM_NAMED_SET_SITE;
            const ISP: u8 = IMM_SET_PROP_LOCAL_SLOTS;
            [$($meta,)*]
        };

        // Compile-time exhaustiveness guard: adding a `RegOp` variant fails here
        // until it is classified in `define_reg_op_meta!`.
        const fn _assert_exhaustive(op: RegOp) {
            match op {
                $(RegOp::$op => {},)*
            }
        }
    };
}

define_reg_op_meta! {
    LoadConst => M::DEFAULT.spec(R, O, O, IC).written(W::RegA).touch(T::RegA),
    Dup => M::DEFAULT.spec(R, R, O, IO).written(W::RegA).touch(T::RegAB),
    ClearReg => M::DEFAULT.spec(R, O, O, IO).touch(T::RegA),
    LoadLocal => M::DEFAULT.spec(R, R, O, IO).sflag(FLAG_LOCAL_OP_STATIC).written(W::RegA).touch(T::RegA).div(D::LoadOrStoreConstLocal),
    LoadLocalOrUndefined => M::DEFAULT.written(W::RegA).touch(T::RegA),
    StoreLocal => M::DEFAULT.spec(R, R, O, IO).sflag(FLAG_LOCAL_OP_STATIC).lwrite(L::SlotA).written(W::RegA).touch(T::RegB).div(D::StoreOrAssignLocal),
    AssignLocal => M::DEFAULT.spec(R, R, O, IO).sflag(FLAG_LOCAL_OP_STATIC).lwrite(L::SlotA).written(W::RegA).touch(T::RegB).div(D::StoreOrAssignLocal),
    StoreConstLocal => M::DEFAULT.spec(R, O, O, IC).sflag(FLAG_LOCAL_OP_STATIC).lwrite(L::SlotA).written(W::RegA).touch(T::None).div(D::LoadOrStoreConstLocal),
    ClearLocal => M::DEFAULT.spec(R, O, O, IO).lwrite(L::SlotA).touch(T::None),
    LoadThis => M::DEFAULT.spec(R, O, O, IO).written(W::RegA).touch(T::RegA),
    GetThisPropNamed => M::DEFAULT.spec(R, O, O, IG).sflag(FLAG_GET_NAMED_STATIC).lwrite(L::AssignDstLocal).written(W::RegA).touch(T::RegA).div(D::GetThisPropNamed),
    GetThisMethodNamed => M::DEFAULT.spec(R, O, O, IG).written(W::RegAPair).touch(T::RangeABOpt),
    LoadNewTarget => M::DEFAULT.written(W::RegA).touch(T::RegA),
    AppendStringLiteralLocal => M::DEFAULT.lwrite(L::SlotB).written(W::RegAB),
    AppendStringLiteralGlobal => M::DEFAULT.written(W::RegA),
    DefineGlobalVar => M::DEFAULT,
    LoadGlobal => M::DEFAULT.written(W::RegA).touch(T::RegA),
    StoreGlobalStrict => M::DEFAULT.touch(T::RegA),
    StoreGlobalSloppy => M::DEFAULT.lwrite(L::SlotB).written(W::RegB).touch(T::RegA),
    StoreLocalOrGlobalSloppy => M::DEFAULT.lwrite(L::SlotB).written(W::RegB).touch(T::RegA),
    UpdateGlobal => M::DEFAULT.lwrite(L::UpdateGlobal).written(W::RegB).touch(T::None),
    TypeofGlobal => M::DEFAULT.written(W::RegA).touch(T::RegA),
    DeleteIdent => M::DEFAULT.written(W::RegA),
    EnterWith => M::DEFAULT.lwrite(L::DynamicHazard),
    ExitWith => M::DEFAULT,
    LoadIdentWith => M::DEFAULT.written(W::RegA),
    ResolveIdentWith => M::DEFAULT,
    LoadResolvedIdentWith => M::DEFAULT.written(W::RegA),
    StoreIdentWith => M::DEFAULT.lwrite(L::DynamicHazard).written(W::Custom),
    StoreResolvedIdentWith => M::DEFAULT.lwrite(L::DynamicHazard).written(W::Custom),
    TypeofIdentWith => M::DEFAULT.written(W::RegA),
    DeleteIdentWith => M::DEFAULT.lwrite(L::DynamicHazard).written(W::RegA),
    NewArray => M::DEFAULT.written(W::RegA).touch(T::RangeAB),
    NewConstArray => M::DEFAULT.written(W::RegA).touch(T::RegA),
    ExtendArray => M::DEFAULT.touch(T::RangeAB),
    NewTemplateObject => M::DEFAULT.written(W::RegA).touch(T::RegA),
    NewRegExp => M::DEFAULT.written(W::RegA).touch(T::RegA),
    NewObjectLiteral => M::DEFAULT.written(W::RegA).touch(T::RegA),
    NewObjectDataLiteral => M::DEFAULT.written(W::RegA).touch(T::RangeAB),
    EnterDisposableScope => M::DEFAULT,
    RegisterDisposable => M::DEFAULT,
    RegisterAsyncDisposable => M::DEFAULT,
    DisposeScope => M::DEFAULT,
    DisposeAsyncStep => M::DEFAULT.written(W::RegAPair),
    DisposeAsyncRejected => M::DEFAULT,
    SetComputedFunctionName => M::DEFAULT,
    DefineObjectProperty => M::DEFAULT.touch(T::RangeAB),
    CopyObjectSpread => M::DEFAULT.touch(T::RangeAB),
    EnumerateKeys => M::DEFAULT.written(W::RegA).touch(T::RegAB),
    ForInKeyIsEnumerable => M::DEFAULT.written(W::RegA),
    BindingBoundary => M::DEFAULT,
    Typeof => M::DEFAULT.written(W::RegA).touch(T::RegAB),
    GetPropNamed => M::DEFAULT.spec(R, OR, RNB, IG).sflag(FLAG_GET_NAMED_STATIC).lwrite(L::AssignDstLocal).written(W::RegA).touch(T::RegAB).div(D::GetPropNamedOrIndex),
    GetMethodNamed => M::DEFAULT.spec(R, OR, RNB, IG).written(W::Custom).touch(T::RangeABOpt).div(D::GetMethodNamed),
    GetPropIndex => M::DEFAULT.spec(R, OR, RNB, IO).sflag(FLAG_GET_NAMED_STATIC).lwrite(L::AssignDstLocal).written(W::RegA).touch(T::RegAB).div(D::GetPropNamedOrIndex),
    GetProp => M::DEFAULT.spec(R, R, R, IO).sflag(FLAG_GET_PROP_STATIC).lwrite(L::AssignDstGetProp).written(W::RegA).touch(T::RegABC).div(D::GetProp),
    SetProp => M::DEFAULT.spec(RSO, RSK, R, ISP).sflag(FLAG_SET_PROP_STATIC).written(W::RegA).touch(T::RegABC).div(D::SetProp),
    SetPropNamed => M::DEFAULT.spec(O, OR, R, IS).sflag(FLAG_SET_NAMED_STATIC).written(W::RegA).touch(T::RegABC).div(D::SetPropNamedOrIndex),
    SetPropIndex => M::DEFAULT.sflag(FLAG_SET_NAMED_STATIC).written(W::RegA).touch(T::RegABC).div(D::SetPropNamedOrIndex),
    GetPrivate => M::DEFAULT.written(W::RegA),
    SetPrivate => M::DEFAULT.written(W::RegA),
    PrivateIn => M::DEFAULT.written(W::RegA),
    DeleteProp => M::DEFAULT.written(W::RegA),
    GetIterator => M::DEFAULT.written(W::RegA).touch(T::RegAB),
    GetAsyncIterator => M::DEFAULT.written(W::RegA).touch(T::RegAB),
    AsyncIteratorComplete => M::DEFAULT.written(W::Custom),
    IteratorStep => M::DEFAULT.written(W::Custom),
    IteratorRest => M::DEFAULT.written(W::Custom),
    IteratorClose => M::DEFAULT,
    ObjectRestExcluding => M::DEFAULT.written(W::RegA),
    RequireObjectCoercible => M::DEFAULT.spec(R, O, O, IO).sflag(FLAG_SRC_STATIC).touch(T::RegA).div(D::RequireObjectCoercible),
    RequireCallable => M::DEFAULT.spec(R, O, O, IO).touch(T::RegA),
    Call => M::DEFAULT.spec(O, R, O, IO).written(W::RegA).touch(T::RangeAB),
    CallLocal => M::DEFAULT.written(W::Custom).touch(T::CallLocal),
    CallGlobal => M::DEFAULT.written(W::Custom).touch(T::CallGlobal),
    CallDirectEval => M::DEFAULT.lwrite(L::DynamicHazard).written(W::RegA),
    CallSpread => M::DEFAULT.written(W::RegA).touch(T::RangeAB),
    CallDirectEvalSpread => M::DEFAULT.lwrite(L::DynamicHazard).written(W::RegA),
    CallResolved => M::DEFAULT.written(W::RegA).touch(T::RangeAB),
    CallResolvedGuardedMathUnary => M::DEFAULT.written(W::RegA).touch(T::RangeAB),
    CallResolvedSpread => M::DEFAULT.written(W::Custom).touch(T::RangeAB),
    New => M::DEFAULT.written(W::RegA).touch(T::RangeAB),
    NewSpread => M::DEFAULT.written(W::RegA).touch(T::RangeAB),
    SuperCall => M::DEFAULT.written(W::RegA),
    SuperCallSpread => M::DEFAULT.written(W::RegA),
    NewFunction => M::DEFAULT.written(W::RegA).touch(T::RegA),
    NewClass => M::DEFAULT,
    BeginClass => M::DEFAULT,
    DefineClassElement => M::DEFAULT,
    FinishClass => M::DEFAULT.written(W::RegA),
    SuperGet => M::DEFAULT.spec(R, O, O, IG).written(W::RegA),
    SuperReference => M::DEFAULT.written(W::RegAPair),
    SuperGetComputed => M::DEFAULT.written(W::RegA),
    SuperSet => M::DEFAULT.written(W::RegA),
    SuperSetComputed => M::DEFAULT.written(W::RegA),
    SuperMethod => M::DEFAULT.spec(R, O, O, IG).written(W::RegAPair),
    SuperMethodComputed => M::DEFAULT.written(W::RegAPair),
    ToString => M::DEFAULT.written(W::RegA).touch(T::RegAB),
    ToPropertyKey => M::DEFAULT.written(W::RegA).touch(T::RegAB),
    ToPropertyKeyForAccess => M::DEFAULT.spec(R, R, O, IO).lwrite(L::AssignDstLocal).written(W::RegA).touch(T::RegAB),
    ToNumeric => M::DEFAULT.spec(R, R, O, IO).written(W::RegA).touch(T::RegAB),
    Unary => M::DEFAULT.spec(R, R, O, IO).sflag(FLAG_UNARY_STATIC).lwrite(L::AssignDstLocal).written(W::RegA).touch(T::RegAB).div(D::Unary),
    Update => M::DEFAULT.spec(R, R, O, IO).written(W::RegA).touch(T::RegAB),
    UpdateLocal => M::DEFAULT.spec(R, RUP, O, IO).sflag(FLAG_UPDATE_STATIC).lwrite(L::SlotA).written(W::Custom).touch(T::RegB).div(D::UpdateLocal),
    Binary => M::DEFAULT.spec(R, R, R, IO).sbin_imm().lwrite(L::AssignDstBin).written(W::RegA).touch(T::RegABC).div(D::Binary),
    Add => M::DEFAULT.spec(R, R, R, IO).sflag(FLAG_SPEC_BIN_STATIC).lwrite(L::AssignDstBin).written(W::SpecializedUnreachable).touch(T::RegABC).div(D::SpecBin),
    Sub => M::DEFAULT.spec(R, R, R, IO).sflag(FLAG_SPEC_BIN_STATIC).lwrite(L::AssignDstBin).written(W::SpecializedUnreachable).touch(T::RegABC).div(D::SpecBin),
    Mul => M::DEFAULT.spec(R, R, R, IO).sflag(FLAG_SPEC_BIN_STATIC).lwrite(L::AssignDstBin).written(W::SpecializedUnreachable).touch(T::RegABC).div(D::SpecBin),
    BinaryConst => M::DEFAULT.spec(R, R, FC, IO).sflag(FLAG_BIN_CONST_STATIC).lwrite(L::AssignDstBin).written(W::RegA).touch(T::RegAB).div(D::BinaryConst),
    AddConst => M::DEFAULT.spec(R, R, FC, IO).sflag(FLAG_SPEC_BIN_STATIC).lwrite(L::AssignDstBin).written(W::SpecializedUnreachable).touch(T::RegAB).div(D::SpecBinConst),
    StrictEqConst => M::DEFAULT.spec(R, R, FC, IO).sflag(FLAG_SPEC_BIN_STATIC).lwrite(L::AssignDstBin).written(W::SpecializedUnreachable).touch(T::RegAB).div(D::StrictEqConst),
    BinaryGlobal => M::DEFAULT.lwrite(L::BinaryGlobal).written(W::Custom).touch(T::RegA),
    Jump => M::DEFAULT.spec(O, O, O, IJ).term(),
    JumpIfFalse => M::DEFAULT.spec(R, O, O, IJ).sflag(FLAG_SRC_STATIC),
    JumpIfTrue => M::DEFAULT.spec(R, O, O, IJ).sflag(FLAG_SRC_STATIC),
    JumpIfNotNullish => M::DEFAULT.spec(R, O, O, IJ).sflag(FLAG_SRC_STATIC),
    CompareJumpFalse => M::DEFAULT.spec(R, R, R, IJ).written(W::RegA),
    CmpLtJumpFalse => M::DEFAULT.spec(R, R, R, IJ).sflag(FLAG_SPEC_CMP_STATIC).written(W::SpecializedUnreachable),
    CompareConstJumpFalse => M::DEFAULT.spec(R, R, FC, IJ).sflag(FLAG_CMP_CONST_STATIC).written(W::RegA),
    CmpConstStrictEqJumpFalse => M::DEFAULT.spec(R, R, FC, IJ).sflag(FLAG_SPEC_CMP_STATIC).written(W::SpecializedUnreachable),
    CompareGlobalConstJumpFalse => M::DEFAULT.spec(R, FG, FC, IJ).written(W::RegA),
    AbruptJump => M::DEFAULT.term(),
    FreshIterationScope => M::DEFAULT,
    EnterTry => M::DEFAULT.written(W::RegA),
    ExitTry => M::DEFAULT,
    EndFinally => M::DEFAULT,
    Throw => M::DEFAULT.term(),
    Return => M::DEFAULT.spec(R, O, O, IO).term().sflag(FLAG_SRC_STATIC),
    ThrowReferenceError => M::DEFAULT.term(),
    LoadRestArguments => M::DEFAULT.written(W::RegA).touch(T::RegA),
    FunctionPrologueEnd => M::DEFAULT,
    Yield => M::DEFAULT.term().written(W::RegA),
    Await => M::DEFAULT.term().written(W::RegA),
    YieldDelegate => M::DEFAULT.term().written(W::Custom),
    ImportCall => M::DEFAULT.written(W::RegA),
    ImportMeta => M::DEFAULT.written(W::RegA).touch(T::RegA),
    Unreachable => M::DEFAULT.term(),
}

const _: () = {
    let _ = _assert_exhaustive;
    assert!(ALL_REG_OPS.len() == (RegOp::Unreachable as usize) + 1);
    let mut i = 0;
    while i < ALL_REG_OPS.len() {
        let op = ALL_REG_OPS[i];
        assert!(op as usize == i);
        let m = REG_OP_META[i];
        let breaks_traj = m.terminator || m.imm == IMM_JUMP_TARGET;
        let is_div_default = matches!(m.diversity, DiversityKind::Default);
        let is_div_get_method = matches!(m.diversity, DiversityKind::GetMethodNamed);
        if m.static_mark.is_some() && !breaks_traj {
            assert!(!is_div_default && !is_div_get_method);
        } else {
            assert!(is_div_default || is_div_get_method);
        }
        i += 1;
    }
};

#[inline(always)]
pub(in crate::bytecode::reg_lower) const fn reg_op_meta(op: RegOp) -> RegOpMeta {
    REG_OP_META[op as usize]
}

#[inline(always)]
pub(in crate::bytecode) const fn raw_op_spec(op: RegOp) -> (u8, u8, u8, u8, bool) {
    let m = REG_OP_META[op as usize];
    (m.a, m.b, m.c, m.imm, m.terminator)
}
