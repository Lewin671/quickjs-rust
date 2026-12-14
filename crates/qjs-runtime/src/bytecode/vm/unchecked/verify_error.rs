//! Rejection reasons returned by [`super::VerifiedInsts::verify`] and
//! [`super::VerifiedInsts::verify_with_static_proof`] (enforced in both debug
//! and release builds).

use crate::bytecode::reg_code::RegOp;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::bytecode) enum VerifyError {
    MissingTerminator {
        last_op: RegOp,
    },
    RegOutOfBounds {
        pc: usize,
        reg: u16,
        num_registers: u16,
    },
    JumpOutOfBounds {
        pc: usize,
        target: u32,
        len: usize,
    },
    ConstOutOfBounds {
        pc: usize,
        index: usize,
        num_constants: usize,
    },
    NamedGetSiteOutOfBounds {
        pc: usize,
        index: usize,
        num_sites: usize,
    },
    NamedSetSiteOutOfBounds {
        pc: usize,
        index: usize,
        num_sites: usize,
    },
    GlobalCacheOutOfBounds {
        pc: usize,
        index: usize,
        num_caches: usize,
    },
    InvalidStaticLocalFlag {
        pc: usize,
        slot: u16,
    },
    InvalidCallArgc {
        pc: usize,
        op: RegOp,
        argc: u8,
    },
    InvalidCallFlags {
        pc: usize,
        op: RegOp,
        flags: u8,
    },
}
