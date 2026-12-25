//! Compact verified register bytecode (`RegCode`) executed by the single VM.
//!
//! Each compiled [`Bytecode`] lowers its transient stack [`Op`] sequence into a
//! flat slice of 12-byte [`RegInst`] instructions plus compact side tables for
//! variable-sized or cold payloads. Frame register storage is contiguous:
//! `regs[0..num_locals]` holds local slots and `regs[num_locals..num_registers]`
//! holds expression temporaries.

use std::rc::Rc;

use qjs_ast::{BinaryOp, FunctionParams, ObjectPropertyKind, UnaryOp, UpdateOp};

use crate::{JsString, value::ObjectLiteralShape};

use crate::bytecode::enumerate_keys_cache::EnumerateKeysCache;
use crate::bytecode::global_binding_cache::GlobalBindingCache;
use crate::bytecode::ir::{
    ArrayElementKind, Bytecode, ClassDefinition, ComputedNameKind, Finalizer, ObjectPropertyMeta,
    ObjectRestExclusion, PropertyNameId,
};
use crate::bytecode::named_property_cache::NamedPropertyCache;

/// Sentinel register operand indicating "no register" (e.g. when a property read
/// fuses its receiver from a local slot carried in `inst.c`).
pub(in crate::bytecode) const NO_REG: u16 = u16::MAX;

/// Flag on `RegOp::CallResolvedSpread` (`imm == 2`, `c == arguments_slot`)
/// indicating that argument 1 (`regs[b + 3]`) was intentionally left
/// unmaterialized so `fn.apply(thisArg, arguments)` can forward
/// `LAZY_ARGUMENTS` directly on the out-of-dispatch cold path without
/// allocating an `Arguments` object or touching hot `CallResolved` dispatch.
pub(in crate::bytecode) const FLAG_CALL_RESOLVED_LAZY_ARGS: u8 = 0x80;

// Flag bit layout for `RegOp::Binary` and `RegOp::BinaryConst`
// (low 5 bits encode `BinaryOp`, 0..=24).
pub(in crate::bytecode) const FLAG_BIN_OP_MASK: u8 = 0x1f;
pub(in crate::bytecode) const FLAG_BIN_LHS_LOCAL: u8 = 0x20;
pub(in crate::bytecode) const FLAG_BIN_RHS_LOCAL: u8 = 0x40;
pub(in crate::bytecode) const FLAG_BIN_ASSIGN_DST: u8 = 0x80;
/// Static local-authority bit for specialized binary ops (`Add`, `Sub`, `Mul`,
/// `AddConst`, `StrictEqConst`), whose embedded `BinaryOp` codes are all `< 16`
/// (`0, 1, 2, 10`). Masked off before forwarding to generic binary miss/slow paths.
pub(in crate::bytecode) const FLAG_SPEC_BIN_STATIC: u8 = 0x10;
/// Static local-authority bit for `RegOp::BinaryConst` (bit 6 is unused because
/// `FLAG_BIN_RHS_LOCAL` is never set on `BinaryConst`). Masked off before
/// forwarding to generic slow/cold paths.
pub(in crate::bytecode) const FLAG_BIN_CONST_STATIC: u8 = 0x40;
/// Static local-authority sentinel carried in `RegInst::imm` for `RegOp::Binary`
/// (whose `flags` byte uses all 8 bits and whose `imm` is otherwise always `0`).
pub(in crate::bytecode) const BIN_STATIC_IMM: u32 = 1;

// Flag bit layout for `RegOp::CompareJumpFalse` and `RegOp::CompareConstJumpFalse`
// (low 5 bits encode `BinaryOp`, 0..=24).
pub(in crate::bytecode) const FLAG_CMP_OP_MASK: u8 = 0x1f;
pub(in crate::bytecode) const FLAG_CMP_LHS_LOCAL: u8 = 0x20;
pub(in crate::bytecode) const FLAG_CMP_RHS_LOCAL: u8 = 0x40;
pub(in crate::bytecode) const FLAG_CMP_POP_FALLTHROUGH: u8 = 0x80;
/// Static local-authority bit for specialized compare-jump ops
/// (`CmpLtJumpFalse` = 16, `CmpConstStrictEqJumpFalse` = 10, both even).
/// Masked off before forwarding to generic compare miss/slow paths.
pub(in crate::bytecode) const FLAG_SPEC_CMP_STATIC: u8 = 0x01;
/// Static local-authority bit for `RegOp::CompareConstJumpFalse` (bit 6 is
/// unused because `FLAG_CMP_RHS_LOCAL` is never set on `CompareConstJumpFalse`).
/// Masked off before forwarding to generic slow/cold paths.
pub(in crate::bytecode) const FLAG_CMP_CONST_STATIC: u8 = 0x40;

// Flag bit layout for `RegOp::Unary` (low 4 bits encode `UnaryOp`, 0..=6).
pub(in crate::bytecode) const FLAG_UNARY_OP_MASK: u8 = 0x0f;
pub(in crate::bytecode) const FLAG_UNARY_SRC_LOCAL: u8 = 0x10;
/// Static local-authority bit for `RegOp::Unary` (bit 5 is unused on `Unary`).
/// Masked off before forwarding to generic slow/cold paths.
pub(in crate::bytecode) const FLAG_UNARY_STATIC: u8 = 0x20;

// Single-source local flag for `Return`, `JumpIfFalse`, `JumpIfTrue`,
// `JumpIfNotNullish`, `RequireObjectCoercible`, `ToPropertyKeyForAccess`,
// `StoreLocal`, and `AssignLocal`.
pub(in crate::bytecode) const FLAG_SRC_LOCAL: u8 = 0x01;
/// Static local-authority bit for `JumpIfFalse`, `JumpIfTrue`, `JumpIfNotNullish`,
/// `RequireObjectCoercible`, and `Return` when `FLAG_SRC_LOCAL` is set.
pub(in crate::bytecode) const FLAG_SRC_STATIC: u8 = 0x02;
/// Static local-authority bit for `LoadLocal`, `StoreLocal`, `AssignLocal`, and
/// `StoreConstLocal` (bit 0 on `StoreConstLocal` is `FLAG_STORE_CONST_ASSIGN`).
pub(in crate::bytecode) const FLAG_LOCAL_OP_STATIC: u8 = 0x80;
pub(in crate::bytecode) const FLAG_STORE_CONST_ASSIGN: u8 = 0x01;

// Flag bit layout for `RegOp::SetProp`.
pub(in crate::bytecode) const FLAG_SET_STRICT: u8 = 0x01;
pub(in crate::bytecode) const FLAG_SET_OBJ_LOCAL: u8 = 0x02;
pub(in crate::bytecode) const FLAG_SET_VAL_LOCAL: u8 = 0x04;
pub(in crate::bytecode) const FLAG_SET_KEY_LOCAL: u8 = 0x08;
pub(in crate::bytecode) const FLAG_SET_PROP_STATIC: u8 = 0x10;
pub(in crate::bytecode) const FLAG_SET_DISCARD: u8 = 0x80;

// Flag bit layout for `RegOp::SetPropNamed` and `RegOp::SetPropIndex`.
pub(in crate::bytecode) const FLAG_SET_NAMED_OBJ_LOCAL: u8 = 0x02;
pub(in crate::bytecode) const FLAG_SET_NAMED_OBJ_THIS: u8 = 0x04;
pub(in crate::bytecode) const FLAG_SET_NAMED_VAL_LOCAL: u8 = 0x08;
pub(in crate::bytecode) const FLAG_SET_NAMED_STATIC: u8 = 0x10;

// Flag bit layout for `RegOp::GetProp`.
pub(in crate::bytecode) const FLAG_GET_OBJ_LOCAL: u8 = 0x01;
pub(in crate::bytecode) const FLAG_GET_KEY_LOCAL: u8 = 0x02;
pub(in crate::bytecode) const FLAG_GET_PROP_STATIC: u8 = 0x04;
pub(in crate::bytecode) const FLAG_GET_ASSIGN_DST: u8 = 0x80;

// Destination-targeting local-assignment flag shared by `GetPropNamed`,
// `GetThisPropNamed`, `GetPropIndex`, `Unary`, and `ToPropertyKeyForAccess`.
// Written strictly after every throwing or user-code operation completes.
pub(in crate::bytecode) const FLAG_DST_ASSIGN_LOCAL: u8 = 0x80;
/// Static local-authority bit for `GetPropNamed`, `GetThisPropNamed`, and `GetPropIndex`.
pub(in crate::bytecode) const FLAG_GET_NAMED_STATIC: u8 = 0x01;

// Flag bit layout for `RegOp::BindingBoundary`.
pub(in crate::bytecode) const FLAG_BOUNDARY_HAS_STARTS: u8 = 0x04;

// Flag bit layout for `RegOp::UpdateLocal`.
pub(in crate::bytecode) const FLAG_UPDATE_OP_MASK: u8 = 0x01;
pub(in crate::bytecode) const FLAG_UPDATE_PRODUCE_VALUE: u8 = 0x02;
pub(in crate::bytecode) const FLAG_UPDATE_POSTFIX: u8 = 0x04;
pub(in crate::bytecode) const FLAG_UPDATE_STATIC: u8 = 0x80;

// Flag bit layout for `RegOp::CallLocal` and `RegOp::CallGlobal` (low 2 bits
// encode `argc` in `0..=2`, or `CALL_CONTIGUOUS_ARGS_TAG` (`0x03`) for
// contiguous `3..=u16::MAX` temporary arguments starting at `dst + 1`; bit 6
// (`0x40`) encodes `discard`).
//
// When `(flags & 0x03) == CALL_CONTIGUOUS_ARGS_TAG`:
// - `FLAG_CALL_ARG0_TEMP` and `FLAG_CALL_ARG1_TEMP` must be `0`.
// - `CallLocal`: `a = dst`, `b = callee_slot (< 128)`, `c = arg_start (== a + 1, >= num_locals)`,
//   `imm = argc (3..=u16::MAX, c + argc <= num_registers)`.
// - `CallGlobal`: `a = dst`, `b = arg_start (== a + 1, >= num_locals)`,
//   `c = argc (3..=u16::MAX, b + argc <= num_registers)`, `imm = str_idx`.
pub(in crate::bytecode) const CALL_CONTIGUOUS_ARGS_TAG: u8 = 0x03;
pub(in crate::bytecode) const FLAG_CALL_ARG0_TEMP: u8 = 0x08;
pub(in crate::bytecode) const FLAG_CALL_ARG1_TEMP: u8 = 0x10;

// Flag bit layout for `RegOp::CallResolvedGuardedMathUnary` with `imm == 2`
// (low 3 bits encode [`GuardedMathBinaryOp`], bit 6 (`0x40`) encodes `discard`).
pub(in crate::bytecode) const FLAG_MATH_BIN_OP_MASK: u8 = 0x07;

// High-bit tag in `RegInst::imm` for `RegOp::CallResolvedGuardedMathUnary`
// identifying a zero-`HeapRc` fused global intrinsic `Math.<op>` call:
// - `imm`: `FUSED_GLOBAL_MATH_BIT | ((op as u32) << 24) | math_global_cache_idx`
// - `flags`: bit 0 = `FLAG_FUSED_MATH_ARG0_CONST`, bit 1 = `FLAG_FUSED_MATH_ARG1_CONST`,
//   bit 6 (`0x40`) = `discard`.
pub(in crate::bytecode) const FUSED_GLOBAL_MATH_BIT: u32 = 0x8000_0000;
pub(in crate::bytecode) const FUSED_GLOBAL_MATH_CACHE_MASK: u32 = 0x00FF_FFFF;
pub(in crate::bytecode) const FUSED_GLOBAL_MATH_OP_SHIFT: u32 = 24;
pub(in crate::bytecode) const FUSED_GLOBAL_MATH_OP_MASK: u32 = 0x7F;
pub(in crate::bytecode) const FLAG_FUSED_MATH_ARG0_CONST: u8 = 0x01;
pub(in crate::bytecode) const FLAG_FUSED_MATH_ARG1_CONST: u8 = 0x02;

/// Compact 7-bit selector for fused global `Math.<op>` calls encoded on
/// `RegOp::CallResolvedGuardedMathUnary` with [`FUSED_GLOBAL_MATH_BIT`] set.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub(in crate::bytecode) enum FusedMathOp {
    Abs = 0,
    Sqrt = 1,
    Floor = 2,
    Ceil = 3,
    Trunc = 4,
    Round = 5,
    Sin = 6,
    Cos = 7,
    Tan = 8,
    Exp = 9,
    Log = 10,
    Acos = 11,
    Acosh = 12,
    Asin = 13,
    Asinh = 14,
    Atan = 15,
    Atanh = 16,
    Cbrt = 17,
    Cosh = 18,
    Expm1 = 19,
    Log1p = 20,
    Log10 = 21,
    Log2 = 22,
    Sinh = 23,
    Tanh = 24,
    Sign = 25,
    Fround = 26,
    Clz32 = 27,
    Pow = 28,
    Imul = 29,
    Atan2 = 30,
    Min = 31,
    Max = 32,
}

impl FusedMathOp {
    #[inline]
    pub(in crate::bytecode) fn from_name(name: &str) -> Option<Self> {
        match name {
            "abs" => Some(Self::Abs),
            "sqrt" => Some(Self::Sqrt),
            "floor" => Some(Self::Floor),
            "ceil" => Some(Self::Ceil),
            "trunc" => Some(Self::Trunc),
            "round" => Some(Self::Round),
            "sin" => Some(Self::Sin),
            "cos" => Some(Self::Cos),
            "tan" => Some(Self::Tan),
            "exp" => Some(Self::Exp),
            "log" => Some(Self::Log),
            "acos" => Some(Self::Acos),
            "acosh" => Some(Self::Acosh),
            "asin" => Some(Self::Asin),
            "asinh" => Some(Self::Asinh),
            "atan" => Some(Self::Atan),
            "atanh" => Some(Self::Atanh),
            "cbrt" => Some(Self::Cbrt),
            "cosh" => Some(Self::Cosh),
            "expm1" => Some(Self::Expm1),
            "log1p" => Some(Self::Log1p),
            "log10" => Some(Self::Log10),
            "log2" => Some(Self::Log2),
            "sinh" => Some(Self::Sinh),
            "tanh" => Some(Self::Tanh),
            "sign" => Some(Self::Sign),
            "fround" => Some(Self::Fround),
            "clz32" => Some(Self::Clz32),
            "pow" => Some(Self::Pow),
            "imul" => Some(Self::Imul),
            "atan2" => Some(Self::Atan2),
            "min" => Some(Self::Min),
            "max" => Some(Self::Max),
            _ => None,
        }
    }

    #[inline(always)]
    pub(in crate::bytecode) const fn from_code(code: u8) -> Option<Self> {
        match code {
            0 => Some(Self::Abs),
            1 => Some(Self::Sqrt),
            2 => Some(Self::Floor),
            3 => Some(Self::Ceil),
            4 => Some(Self::Trunc),
            5 => Some(Self::Round),
            6 => Some(Self::Sin),
            7 => Some(Self::Cos),
            8 => Some(Self::Tan),
            9 => Some(Self::Exp),
            10 => Some(Self::Log),
            11 => Some(Self::Acos),
            12 => Some(Self::Acosh),
            13 => Some(Self::Asin),
            14 => Some(Self::Asinh),
            15 => Some(Self::Atan),
            16 => Some(Self::Atanh),
            17 => Some(Self::Cbrt),
            18 => Some(Self::Cosh),
            19 => Some(Self::Expm1),
            20 => Some(Self::Log1p),
            21 => Some(Self::Log10),
            22 => Some(Self::Log2),
            23 => Some(Self::Sinh),
            24 => Some(Self::Tanh),
            25 => Some(Self::Sign),
            26 => Some(Self::Fround),
            27 => Some(Self::Clz32),
            28 => Some(Self::Pow),
            29 => Some(Self::Imul),
            30 => Some(Self::Atan2),
            31 => Some(Self::Min),
            32 => Some(Self::Max),
            _ => None,
        }
    }

    #[inline(always)]
    pub(in crate::bytecode) const fn is_binary(self) -> bool {
        (self as u8) >= (Self::Pow as u8)
    }

    #[inline(always)]
    pub(in crate::bytecode) const fn arity(self) -> usize {
        if self.is_binary() { 2 } else { 1 }
    }

    #[inline(always)]
    pub(in crate::bytecode) const fn method_name(self) -> &'static str {
        match self {
            Self::Abs => "abs",
            Self::Sqrt => "sqrt",
            Self::Floor => "floor",
            Self::Ceil => "ceil",
            Self::Trunc => "trunc",
            Self::Round => "round",
            Self::Sin => "sin",
            Self::Cos => "cos",
            Self::Tan => "tan",
            Self::Exp => "exp",
            Self::Log => "log",
            Self::Acos => "acos",
            Self::Acosh => "acosh",
            Self::Asin => "asin",
            Self::Asinh => "asinh",
            Self::Atan => "atan",
            Self::Atanh => "atanh",
            Self::Cbrt => "cbrt",
            Self::Cosh => "cosh",
            Self::Expm1 => "expm1",
            Self::Log1p => "log1p",
            Self::Log10 => "log10",
            Self::Log2 => "log2",
            Self::Sinh => "sinh",
            Self::Tanh => "tanh",
            Self::Sign => "sign",
            Self::Fround => "fround",
            Self::Clz32 => "clz32",
            Self::Pow => "pow",
            Self::Imul => "imul",
            Self::Atan2 => "atan2",
            Self::Min => "min",
            Self::Max => "max",
        }
    }
}

/// Compact 3-bit selector for 2-arg `RegOp::CallResolvedGuardedMathUnary` (`imm == 2`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub(in crate::bytecode) enum GuardedMathBinaryOp {
    Pow = 0,
    Imul = 1,
    Atan2 = 2,
    Min = 3,
    Max = 4,
}

impl GuardedMathBinaryOp {
    #[inline]
    pub(in crate::bytecode) fn from_name(name: &str) -> Option<Self> {
        match name {
            "pow" => Some(Self::Pow),
            "imul" => Some(Self::Imul),
            "atan2" => Some(Self::Atan2),
            "min" => Some(Self::Min),
            "max" => Some(Self::Max),
            _ => None,
        }
    }

    #[inline(always)]
    pub(in crate::bytecode) const fn from_code(code: u8) -> Option<Self> {
        match code {
            0 => Some(Self::Pow),
            1 => Some(Self::Imul),
            2 => Some(Self::Atan2),
            3 => Some(Self::Min),
            4 => Some(Self::Max),
            _ => None,
        }
    }

    #[inline(always)]
    pub(in crate::bytecode) const fn native_function(self) -> crate::NativeFunction {
        match self {
            Self::Pow => crate::NativeFunction::MathPow,
            Self::Imul => crate::NativeFunction::MathImul,
            Self::Atan2 => crate::NativeFunction::MathAtan2,
            Self::Min => crate::NativeFunction::MathMin,
            Self::Max => crate::NativeFunction::MathMax,
        }
    }
}

/// Opcode tag for [`RegInst`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub(in crate::bytecode) enum RegOp {
    LoadConst,
    Dup,
    ClearReg,
    LoadLocal,
    LoadLocalOrUndefined,
    StoreLocal,
    AssignLocal,
    StoreConstLocal,
    ClearLocal,
    LoadThis,
    GetThisPropNamed,
    GetThisMethodNamed,
    LoadNewTarget,
    AppendStringLiteralLocal,
    AppendStringLiteralGlobal,
    DefineGlobalVar,
    LoadGlobal,
    StoreGlobalStrict,
    StoreGlobalSloppy,
    StoreLocalOrGlobalSloppy,
    UpdateGlobal,
    TypeofGlobal,
    DeleteIdent,
    EnterWith,
    ExitWith,
    LoadIdentWith,
    ResolveIdentWith,
    LoadResolvedIdentWith,
    StoreIdentWith,
    StoreResolvedIdentWith,
    TypeofIdentWith,
    DeleteIdentWith,
    NewArray,
    NewConstArray,
    ExtendArray,
    NewTemplateObject,
    NewRegExp,
    NewObjectLiteral,
    NewObjectDataLiteral,
    EnterDisposableScope,
    RegisterDisposable,
    RegisterAsyncDisposable,
    DisposeScope,
    DisposeAsyncStep,
    DisposeAsyncRejected,
    SetComputedFunctionName,
    DefineObjectProperty,
    CopyObjectSpread,
    EnumerateKeys,
    ForInKeyIsEnumerable,
    BindingBoundary,
    Typeof,
    GetPropNamed,
    GetMethodNamed,
    GetPropIndex,
    GetProp,
    SetProp,
    SetPropNamed,
    SetPropIndex,
    GetPrivate,
    SetPrivate,
    PrivateIn,
    DeleteProp,
    GetIterator,
    GetAsyncIterator,
    AsyncIteratorComplete,
    IteratorStep,
    IteratorRest,
    IteratorClose,
    ObjectRestExcluding,
    RequireObjectCoercible,
    RequireCallable,
    Call,
    CallLocal,
    CallGlobal,
    CallDirectEval,
    CallSpread,
    CallDirectEvalSpread,
    CallResolved,
    CallResolvedGuardedMathUnary,
    CallResolvedSpread,
    New,
    NewSpread,
    SuperCall,
    SuperCallSpread,
    NewFunction,
    NewClass,
    BeginClass,
    DefineClassElement,
    FinishClass,
    SuperGet,
    SuperReference,
    SuperGetComputed,
    SuperSet,
    SuperSetComputed,
    SuperMethod,
    SuperMethodComputed,
    ToString,
    ToPropertyKey,
    ToPropertyKeyForAccess,
    ToNumeric,
    Unary,
    Update,
    UpdateLocal,
    Binary,
    Add,
    Sub,
    Mul,
    BinaryConst,
    AddConst,
    StrictEqConst,
    BinaryGlobal,
    Jump,
    JumpIfFalse,
    JumpIfTrue,
    JumpIfNotNullish,
    CompareJumpFalse,
    CmpLtJumpFalse,
    CompareConstJumpFalse,
    CmpConstStrictEqJumpFalse,
    CompareGlobalConstJumpFalse,
    AbruptJump,
    FreshIterationScope,
    EnterTry,
    ExitTry,
    EndFinally,
    Throw,
    /// The last opcode `run_frame_dispatch` handles; see [`LAST_HOT_OP`].
    Return,
    ThrowReferenceError,
    /// Collects the arguments a rest parameter takes; see
    /// `Vm::load_rest_arguments`.
    LoadRestArguments,
    FunctionPrologueEnd,
    Yield,
    Await,
    YieldDelegate,
    ImportCall,
    ImportMeta,
    Unreachable,
}

/// The dispatch loop handles no opcode above this one. At exactly 127 the
/// range check in front of its jump table is a single bit test; any other bound
/// costs every dispatched instruction one more. Adding a hot opcode means moving
/// a cold one behind `Return`.
const LAST_HOT_OP: u8 = 127;
const _: () = assert!(RegOp::Return as u8 == LAST_HOT_OP);

// Keep every in-dispatch `RegOp` (`..=RegOp::Return`) within `0..=127` so
// `dispatch.rs` switch bounds stay a 3-byte `testb %dil, %dil` sign test
// rather than `cmpq $128, %rdi`.
const _: () = assert!((RegOp::Return as usize) < 128);

impl RegOp {
    /// Returns the embedded 5-bit `BinaryOp` code required in `inst.flags` for
    /// specialized arithmetic/comparison ops, or `None` for other opcodes.
    #[cfg(any(debug_assertions, test))]
    #[inline(always)]
    pub(in crate::bytecode) const fn specialized_binary_op_code(self) -> Option<u8> {
        match self {
            Self::Add | Self::AddConst => Some(0),
            Self::Sub => Some(1),
            Self::Mul => Some(2),
            Self::StrictEqConst | Self::CmpConstStrictEqJumpFalse => Some(10),
            Self::CmpLtJumpFalse => Some(16),
            _ => None,
        }
    }
}

/// Fixed-width 12-byte register instruction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(C)]
pub(in crate::bytecode) struct RegInst {
    pub(in crate::bytecode) op: RegOp,
    pub(in crate::bytecode) flags: u8,
    pub(in crate::bytecode) a: u16,
    pub(in crate::bytecode) b: u16,
    pub(in crate::bytecode) c: u16,
    pub(in crate::bytecode) imm: u32,
}

const _: () = {
    assert!(std::mem::size_of::<RegInst>() == 12);
    assert!(std::mem::size_of::<RegInst>() <= 16);
    assert!(std::mem::align_of::<RegInst>() == 4);
};

impl RegInst {
    #[inline]
    pub(in crate::bytecode) const fn new(op: RegOp) -> Self {
        Self::full(op, 0, 0, 0, 0, 0)
    }

    #[inline]
    pub(in crate::bytecode) const fn full(
        op: RegOp,
        flags: u8,
        a: u16,
        b: u16,
        c: u16,
        imm: u32,
    ) -> Self {
        Self {
            op,
            flags,
            a,
            b,
            c,
            imm,
        }
    }

    #[inline]
    pub(in crate::bytecode) const fn op_a(op: RegOp, a: u16) -> Self {
        Self::full(op, 0, a, 0, 0, 0)
    }

    #[inline]
    pub(in crate::bytecode) const fn op_ab(op: RegOp, a: u16, b: u16) -> Self {
        Self::full(op, 0, a, b, 0, 0)
    }

    #[inline]
    pub(in crate::bytecode) const fn op_abc(op: RegOp, a: u16, b: u16, c: u16) -> Self {
        Self::full(op, 0, a, b, c, 0)
    }

    #[inline]
    pub(in crate::bytecode) const fn op_imm(op: RegOp, imm: u32) -> Self {
        Self::full(op, 0, 0, 0, 0, imm)
    }

    #[inline]
    pub(in crate::bytecode) const fn op_a_imm(op: RegOp, a: u16, imm: u32) -> Self {
        Self::full(op, 0, a, 0, 0, imm)
    }

    #[inline]
    pub(in crate::bytecode) const fn op_ab_imm(op: RegOp, a: u16, b: u16, imm: u32) -> Self {
        Self::full(op, 0, a, b, 0, imm)
    }
}

#[derive(Clone, Debug)]
pub(in crate::bytecode) struct NamedGetSite {
    #[cfg(test)]
    pub(in crate::bytecode) key: Rc<str>,
    pub(in crate::bytecode) js_key: JsString,
    pub(in crate::bytecode) name: PropertyNameId,
    pub(in crate::bytecode) cache: NamedPropertyCache,
    pub(in crate::bytecode) is_length: bool,
    pub(in crate::bytecode) is_non_index: bool,
    pub(in crate::bytecode) is_non_canonical_numeric: bool,
}

impl NamedGetSite {
    pub(in crate::bytecode) fn new(
        key: Rc<str>,
        name: PropertyNameId,
        cache: NamedPropertyCache,
    ) -> Self {
        let is_length = &*key == "length";
        let is_non_index = !is_length
            && crate::string::canonical_string_index(&key).is_none()
            && crate::array_index_property_key(&key).is_none();
        let is_non_canonical_numeric = !is_length
            && (!matches!(
                key.as_bytes().first(),
                Some(b'0'..=b'9' | b'-' | b'N' | b'I')
            ) || crate::typed_array::canonical_numeric_index(&key).is_none());
        let js_key = JsString::from(&*key);
        Self {
            #[cfg(test)]
            key,
            js_key,
            name,
            cache,
            is_length,
            is_non_index,
            is_non_canonical_numeric,
        }
    }
}

#[derive(Clone, Debug)]
pub(in crate::bytecode) struct NamedSetSite {
    pub(in crate::bytecode) key: Rc<str>,
    pub(in crate::bytecode) name: PropertyNameId,
    pub(in crate::bytecode) cache: Option<NamedPropertyCache>,
}

#[derive(Clone, Debug)]
pub(in crate::bytecode) struct AppendGlobalSite {
    pub(in crate::bytecode) name: String,
    pub(in crate::bytecode) value: JsString,
}

#[derive(Clone, Debug)]
pub(in crate::bytecode) struct WithIdentSite {
    pub(in crate::bytecode) name: String,
    pub(in crate::bytecode) slot: Option<usize>,
    pub(in crate::bytecode) object_slot: usize,
    pub(in crate::bytecode) is_strict: bool,
}

#[derive(Clone, Debug)]
pub(in crate::bytecode) struct TemplateSite {
    pub(in crate::bytecode) site: usize,
    pub(in crate::bytecode) cooked: Box<[Option<JsString>]>,
    pub(in crate::bytecode) raw: Box<[JsString]>,
}

#[derive(Clone, Debug)]
pub(in crate::bytecode) struct FunctionTemplate {
    pub(in crate::bytecode) name: Option<JsString>,
    pub(in crate::bytecode) has_name_binding: bool,
    pub(in crate::bytecode) params: Rc<FunctionParams>,
    pub(in crate::bytecode) local_names: Rc<Vec<String>>,
    pub(in crate::bytecode) lexical_captures: Box<[(String, usize)]>,
    pub(in crate::bytecode) bytecode: Rc<Bytecode>,
    pub(in crate::bytecode) constructable: bool,
    pub(in crate::bytecode) is_strict: bool,
    pub(in crate::bytecode) lexical_this: bool,
    pub(in crate::bytecode) lexical_arguments: bool,
    pub(in crate::bytecode) is_generator: bool,
    pub(in crate::bytecode) is_async: bool,
    pub(in crate::bytecode) static_no_capture_call_plan: u16,
    pub(in crate::bytecode) source_text: Option<JsString>,
}

/// One protected region (`EnterTry`). In positional code ([`RegCode::positional_try`])
/// it is reached only through [`TrySpan`]s; otherwise `RegOp::EnterTry` indexes it.
#[derive(Clone, Debug)]
pub(in crate::bytecode) struct TryHandlerDef {
    pub(in crate::bytecode) catch: Option<usize>,
    pub(in crate::bytecode) finally: Option<Finalizer>,
    /// First instruction after the region, catch body included.
    pub(in crate::bytecode) end: usize,
    /// First instruction of the region.
    pub(in crate::bytecode) start: usize,
    /// Register that receives the thrown value; operand stack depth at entry.
    pub(in crate::bytecode) base_reg: u16,
}

/// Instructions `start..end` run with `handler` live, in `catch_active` state
/// once the thrown value has taken the catch. Spans nest properly and are
/// ordered by start, outer before inner; `parent` is the enclosing span.
#[derive(Clone, Copy, Debug)]
pub(in crate::bytecode) struct TrySpan {
    pub(in crate::bytecode) start: u32,
    pub(in crate::bytecode) end: u32,
    pub(in crate::bytecode) handler: u32,
    pub(in crate::bytecode) catch_active: bool,
    pub(in crate::bytecode) parent: u32,
}

pub(in crate::bytecode) const NO_TRY_SPAN: u32 = u32::MAX;

/// Verified register bytecode and immutable side tables for one script or function body.
#[derive(Clone, Debug, Default)]
pub(in crate::bytecode) struct RegCode {
    pub(in crate::bytecode) insts: crate::bytecode::vm::unchecked::VerifiedInsts,
    pub(in crate::bytecode) num_locals: u16,
    pub(in crate::bytecode) num_registers: u16,
    pub(in crate::bytecode) written_ranges: Box<[std::ops::Range<u16>]>,
    pub(in crate::bytecode) strings: Box<[String]>,
    pub(in crate::bytecode) local_global_caches: Rc<[Option<GlobalBindingCache>]>,
    pub(in crate::bytecode) append_strings: Box<[JsString]>,
    pub(in crate::bytecode) append_globals: Box<[AppendGlobalSite]>,
    pub(in crate::bytecode) with_sites: Box<[WithIdentSite]>,
    pub(in crate::bytecode) arrays: Box<[Box<[ArrayElementKind]>]>,
    pub(in crate::bytecode) const_arrays: Box<[Rc<[crate::Value]>]>,
    pub(in crate::bytecode) templates: Box<[TemplateSite]>,
    pub(in crate::bytecode) regexps: Box<[(JsString, JsString)]>,
    pub(in crate::bytecode) object_shapes: Rc<[Rc<ObjectLiteralShape>]>,
    pub(in crate::bytecode) enum_caches: Rc<[EnumerateKeysCache]>,
    pub(in crate::bytecode) object_rests: Box<[Box<[ObjectRestExclusion]>]>,
    pub(in crate::bytecode) functions: Box<[FunctionTemplate]>,
    pub(in crate::bytecode) classes: Box<[Rc<ClassDefinition>]>,
    pub(in crate::bytecode) iter_scopes: Box<[Box<[usize]>]>,
    /// Handler state is a function of the program counter: `TryRegions::spans`
    /// names the live handlers at each instruction and no `EnterTry`/`ExitTry`
    /// executes. False keeps the run-time `try_stack`.
    pub(in crate::bytecode) positional_try: bool,
    /// Behind one pointer, `None` without a region: only an unwind reads it, and
    /// the fields around it are read on every call.
    pub(in crate::bytecode) try_regions: Option<Box<TryRegions>>,
}

#[derive(Clone, Debug)]
pub(in crate::bytecode) struct TryRegions {
    pub(in crate::bytecode) handlers: Box<[TryHandlerDef]>,
    /// Empty unless the code is positional.
    pub(in crate::bytecode) spans: Box<[TrySpan]>,
}

impl RegCode {
    pub(in crate::bytecode) fn try_handlers(&self) -> &[TryHandlerDef] {
        self.try_regions
            .as_ref()
            .map_or(&[], |regions| &regions.handlers)
    }

    pub(in crate::bytecode) fn try_spans(&self) -> &[TrySpan] {
        self.try_regions
            .as_ref()
            .map_or(&[], |regions| &regions.spans)
    }

    /// Innermost span containing instruction `pc`, or [`NO_TRY_SPAN`].
    pub(in crate::bytecode) fn innermost_try_span(&self, pc: usize) -> u32 {
        // Spans nest and are ordered by start, outer before inner, so the last
        // one that starts at or before `pc` or one of its parents contains it.
        let spans = self.try_spans();
        let started = spans.partition_point(|span| span.start as usize <= pc);
        let mut id = started.checked_sub(1).map_or(NO_TRY_SPAN, |id| id as u32);
        while let Some(span) = spans.get(id as usize)
            && span.end as usize <= pc
        {
            id = span.parent;
        }
        id
    }

    #[inline(always)]
    pub(in crate::bytecode) fn named_get_sites(&self) -> &Rc<[NamedGetSite]> {
        self.insts.named_get_sites()
    }

    #[inline(always)]
    pub(in crate::bytecode) fn named_set_sites(&self) -> &Rc<[NamedSetSite]> {
        self.insts.named_set_sites()
    }

    #[inline(always)]
    pub(in crate::bytecode) fn global_caches(&self) -> &Rc<[GlobalBindingCache]> {
        self.insts.global_caches()
    }

    /// Clones `RegCode` with fresh per-domain inline caches, cloning `insts`
    /// once without the double copy of `RegCode::clone()` followed by overwrite.
    pub(in crate::bytecode) fn clone_with_fresh_domain_state(&self) -> Self {
        Self {
            insts: self.insts.clone_with_fresh_caches(),
            num_locals: self.num_locals,
            num_registers: self.num_registers,
            written_ranges: self.written_ranges.clone(),
            strings: self.strings.clone(),
            local_global_caches: self
                .local_global_caches
                .iter()
                .cloned()
                .collect::<Vec<_>>()
                .into(),
            append_strings: self.append_strings.clone(),
            append_globals: self.append_globals.clone(),
            with_sites: self.with_sites.clone(),
            arrays: self.arrays.clone(),
            const_arrays: self.const_arrays.clone(),
            templates: self.templates.clone(),
            regexps: self.regexps.clone(),
            object_shapes: self.object_shapes.clone(),
            enum_caches: self
                .enum_caches
                .iter()
                .map(|_| EnumerateKeysCache::default())
                .collect::<Vec<_>>()
                .into(),
            object_rests: self.object_rests.clone(),
            functions: self.functions.clone(),
            classes: self.classes.clone(),
            iter_scopes: self.iter_scopes.clone(),
            positional_try: self.positional_try,
            try_regions: self.try_regions.clone(),
        }
    }
}

#[inline(always)]
pub(in crate::bytecode) const fn encode_binary_op(op: BinaryOp) -> u8 {
    match op {
        BinaryOp::Add => 0,
        BinaryOp::Sub => 1,
        BinaryOp::Mul => 2,
        BinaryOp::Div => 3,
        BinaryOp::Rem => 4,
        BinaryOp::Pow => 5,
        BinaryOp::Shl => 6,
        BinaryOp::Shr => 7,
        BinaryOp::UShr => 8,
        BinaryOp::Eq => 9,
        BinaryOp::StrictEq => 10,
        BinaryOp::Ne => 11,
        BinaryOp::StrictNe => 12,
        BinaryOp::BitwiseAnd => 13,
        BinaryOp::BitwiseXor => 14,
        BinaryOp::BitwiseOr => 15,
        BinaryOp::Lt => 16,
        BinaryOp::Le => 17,
        BinaryOp::Gt => 18,
        BinaryOp::Ge => 19,
        BinaryOp::In => 20,
        BinaryOp::Instanceof => 21,
        BinaryOp::LogicalAnd => 22,
        BinaryOp::LogicalOr => 23,
        BinaryOp::NullishCoalescing => 24,
    }
}

#[inline(always)]
pub(in crate::bytecode) const fn decode_binary_op(code: u8) -> BinaryOp {
    match code {
        0 => BinaryOp::Add,
        1 => BinaryOp::Sub,
        2 => BinaryOp::Mul,
        3 => BinaryOp::Div,
        4 => BinaryOp::Rem,
        5 => BinaryOp::Pow,
        6 => BinaryOp::Shl,
        7 => BinaryOp::Shr,
        8 => BinaryOp::UShr,
        9 => BinaryOp::Eq,
        10 => BinaryOp::StrictEq,
        11 => BinaryOp::Ne,
        12 => BinaryOp::StrictNe,
        13 => BinaryOp::BitwiseAnd,
        14 => BinaryOp::BitwiseXor,
        15 => BinaryOp::BitwiseOr,
        16 => BinaryOp::Lt,
        17 => BinaryOp::Le,
        18 => BinaryOp::Gt,
        19 => BinaryOp::Ge,
        20 => BinaryOp::In,
        21 => BinaryOp::Instanceof,
        22 => BinaryOp::LogicalAnd,
        23 => BinaryOp::LogicalOr,
        _ => BinaryOp::NullishCoalescing,
    }
}

#[inline(always)]
pub(in crate::bytecode) const fn encode_unary_op(op: UnaryOp) -> u8 {
    match op {
        UnaryOp::Plus => 0,
        UnaryOp::Minus => 1,
        UnaryOp::Not => 2,
        UnaryOp::BitwiseNot => 3,
        UnaryOp::Typeof => 4,
        UnaryOp::Void => 5,
        UnaryOp::Delete => 6,
    }
}

#[inline(always)]
pub(in crate::bytecode) const fn decode_unary_op(code: u8) -> UnaryOp {
    match code {
        0 => UnaryOp::Plus,
        1 => UnaryOp::Minus,
        2 => UnaryOp::Not,
        3 => UnaryOp::BitwiseNot,
        4 => UnaryOp::Typeof,
        5 => UnaryOp::Void,
        _ => UnaryOp::Delete,
    }
}

#[inline(always)]
pub(in crate::bytecode) const fn encode_update_op(op: UpdateOp) -> u8 {
    match op {
        UpdateOp::Increment => 0,
        UpdateOp::Decrement => 1,
    }
}

#[inline(always)]
pub(in crate::bytecode) const fn decode_update_op(code: u8) -> UpdateOp {
    match code {
        0 => UpdateOp::Increment,
        _ => UpdateOp::Decrement,
    }
}

#[inline(always)]
pub(in crate::bytecode) const fn encode_computed_name_kind(kind: ComputedNameKind) -> u8 {
    match kind {
        ComputedNameKind::Plain => 0,
        ComputedNameKind::Getter => 1,
        ComputedNameKind::Setter => 2,
    }
}

#[inline(always)]
pub(in crate::bytecode) const fn decode_computed_name_kind(code: u8) -> ComputedNameKind {
    match code {
        0 => ComputedNameKind::Plain,
        1 => ComputedNameKind::Getter,
        _ => ComputedNameKind::Setter,
    }
}

#[inline(always)]
pub(in crate::bytecode) const fn encode_object_property_meta(meta: ObjectPropertyMeta) -> u8 {
    let kind_bits = match meta.kind {
        ObjectPropertyKind::Data => 0,
        ObjectPropertyKind::Getter => 1,
        ObjectPropertyKind::Setter => 2,
        ObjectPropertyKind::Spread => 3,
    };
    kind_bits | ((meta.is_proto_setter as u8) << 2)
}

#[inline(always)]
pub(in crate::bytecode) const fn decode_object_property_meta(code: u8) -> ObjectPropertyMeta {
    let kind = match code & 0b11 {
        0 => ObjectPropertyKind::Data,
        1 => ObjectPropertyKind::Getter,
        2 => ObjectPropertyKind::Setter,
        _ => ObjectPropertyKind::Spread,
    };
    ObjectPropertyMeta {
        kind,
        is_proto_setter: (code & 0b100) != 0,
    }
}
