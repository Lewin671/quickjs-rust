//! Exhaustive operand-kind specification view (`op_spec`) driving both
//! construction-time verification (`VerifiedInsts::verify`) and compile-time
//! checked accessors on `OpInst`.
//!
//! Backed by the single canonical `RegOp` metadata table in
//! `reg_lower/static_locals/op_meta.rs` (via [`StaticLocalProof`]) so operand
//! specifications, static-local marks, local-write classifications, and
//! lowerer analyses stay synchronized in one place.

use crate::bytecode::reg_code::RegOp;
use crate::bytecode::reg_lower::StaticLocalProof;

/// Complete ordered table of all [`RegOp`] discriminants, statically checked
/// so `ALL_REG_OPS[op as usize] == op` for every variant.
pub(in crate::bytecode) const ALL_REG_OPS: &[RegOp] = StaticLocalProof::ALL_REG_OPS;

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

#[inline(always)]
const fn decode_field(code: u8) -> FieldKind {
    match code {
        0 => FieldKind::Other,
        1 => FieldKind::Reg,
        2 => FieldKind::OptReg,
        3 => FieldKind::RegIfBIsNoReg,
        4 => FieldKind::RegIfUpdateProducesValue,
        5 => FieldKind::RegIfSetObjNotLocal,
        6 => FieldKind::RegIfSetKeyNotLocal,
        7 => FieldKind::Const,
        8 => FieldKind::GlobalCache,
        _ => panic!("invalid FieldKind code in REG_OP_META"),
    }
}

#[inline(always)]
const fn decode_imm(code: u8) -> ImmKind {
    match code {
        0 => ImmKind::Other,
        1 => ImmKind::JumpTarget,
        2 => ImmKind::Const,
        3 => ImmKind::NamedGetSite,
        4 => ImmKind::NamedSetSite,
        5 => ImmKind::SetPropLocalSlots,
        _ => panic!("invalid ImmKind code in REG_OP_META"),
    }
}

/// Single authoritative, **exhaustive** operand-kind table for every [`RegOp`]
/// (no wildcard arm). Drives both `VerifiedInsts::verify` and every
/// compile-time checked accessor on `OpInst`.
#[inline(always)]
pub(in crate::bytecode::vm) const fn op_spec(op: RegOp) -> OpSpec {
    let (a, b, c, imm, terminator) = StaticLocalProof::raw_op_spec(op);
    OpSpec {
        a: decode_field(a),
        b: decode_field(b),
        c: decode_field(c),
        imm: decode_imm(imm),
        terminator,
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
