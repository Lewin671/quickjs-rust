//! Unit and Miri tests for `bytecode::vm::unchecked`.
//!
//! Enforces `#![deny(unsafe_code)]` to verify that all tests exercise only the
//! safe branded-index API.
#![deny(unsafe_code)]

use std::rc::Rc;

use super::*;
use crate::bytecode::ir::{NamedPropertyCache, PropertyNameId};

fn dummy_consts(n: usize) -> Rc<[Value]> {
    vec![Value::undefined(); n].into()
}

fn dummy_get_sites(n: usize) -> Rc<[NamedGetSite]> {
    (0..n)
        .map(|_| {
            NamedGetSite::new(
                Rc::from("x"),
                PropertyNameId::UNASSIGNED,
                NamedPropertyCache::default(),
            )
        })
        .collect::<Vec<_>>()
        .into()
}

fn dummy_set_sites(n: usize) -> Rc<[NamedSetSite]> {
    (0..n)
        .map(|_| NamedSetSite {
            key: Rc::from("x"),
            name: PropertyNameId::UNASSIGNED,
            cache: Some(NamedPropertyCache::default()),
        })
        .collect::<Vec<_>>()
        .into()
}

fn dummy_global_caches(n: usize) -> Rc<[GlobalBindingCache]> {
    (0..n)
        .map(|_| GlobalBindingCache::new("g", &[], false))
        .collect::<Vec<_>>()
        .into()
}

fn verify_with_counts(
    insts: Box<[RegInst]>,
    num_registers: u16,
    num_constants: usize,
    num_named_get_sites: usize,
    num_named_set_sites: usize,
    num_global_caches: usize,
) -> Result<VerifiedInsts, VerifyError> {
    VerifiedInsts::verify(
        insts,
        num_registers,
        dummy_consts(num_constants),
        dummy_get_sites(num_named_get_sites),
        dummy_set_sites(num_named_set_sites),
        dummy_global_caches(num_global_caches),
    )
}

struct FnRunner<F>(F);

impl<'r, 'c, F> SegmentRunner<'r, 'c> for FnRunner<F>
where
    F: for<'s> FnOnce(
        CodeRef<'s, 'c>,
        RegWindow<'s, 'r>,
        VerifiedTables<'s, 'c>,
        Pc<'s>,
    ) -> (usize, SegmentTag, RegInst),
{
    type Output = (usize, SegmentTag, RegInst);

    fn run<'s>(
        self,
        code: CodeRef<'s, 'c>,
        regs: RegWindow<'s, 'r>,
        tables: VerifiedTables<'s, 'c>,
        entry_pc: Pc<'s>,
    ) -> (usize, SegmentTag, RegInst) {
        (self.0)(code, regs, tables, entry_pc)
    }
}

fn enter_segment_fn<'r, 'c>(
    regs: &'r mut [Value],
    verified: &'c VerifiedInsts,
    entry_pc: usize,
    f: impl for<'s> FnOnce(
        CodeRef<'s, 'c>,
        RegWindow<'s, 'r>,
        VerifiedTables<'s, 'c>,
        Pc<'s>,
    ) -> (usize, SegmentTag, RegInst),
) -> (usize, SegmentTag, RegInst) {
    enter_segment(regs, verified, entry_pc, FnRunner(f))
}

#[test]
fn walks_every_reg_op_and_enforces_op_spec_table() {
    assert_eq!(ALL_REG_OPS.len(), (RegOp::Unreachable as usize) + 1);
    for (idx, &op) in ALL_REG_OPS.iter().enumerate() {
        assert_eq!(op as usize, idx, "missing or misordered RegOp at {idx}");
        let spec = op_spec(op);

        let valid = RegInst::full(op, 0, 0, 0, 0, 0);
        let stream = vec![valid, RegInst::op_a(RegOp::Return, 0)].into_boxed_slice();
        assert!(
            verify_with_counts(stream, 1, 1, 1, 1, 1).is_ok(),
            "valid instruction for {op:?} failed verification"
        );

        let solo = vec![valid].into_boxed_slice();
        let solo_res = verify_with_counts(solo, 1, 1, 1, 1, 1);
        if spec.terminator {
            assert!(solo_res.is_ok(), "terminator {op:?} rejected solo");
        } else {
            assert_eq!(
                solo_res.unwrap_err(),
                VerifyError::MissingTerminator { last_op: op }
            );
        }

        if spec.a == FieldKind::Reg {
            let bad = RegInst::full(op, 0, 1, 0, 0, 0);
            let s = vec![bad, RegInst::op_a(RegOp::Return, 0)].into_boxed_slice();
            assert_eq!(
                verify_with_counts(s, 1, 1, 1, 1, 1).unwrap_err(),
                VerifyError::RegOutOfBounds {
                    pc: 0,
                    reg: 1,
                    num_registers: 1
                }
            );
        }
        if spec.imm == ImmKind::JumpTarget {
            let bad = RegInst::full(op, 0, 0, 0, 0, 2);
            let s = vec![bad, RegInst::op_a(RegOp::Return, 0)].into_boxed_slice();
            assert_eq!(
                verify_with_counts(s, 1, 1, 1, 1, 1).unwrap_err(),
                VerifyError::JumpOutOfBounds {
                    pc: 0,
                    target: 2,
                    len: 2
                }
            );
        }
    }
}

#[test]
fn rejects_malformed_reg_code_missing_terminator() {
    let insts = vec![RegInst::op_ab(RegOp::Dup, 0, 1)].into_boxed_slice();
    assert_eq!(
        verify_with_counts(insts, 2, 0, 0, 0, 0).unwrap_err(),
        VerifyError::MissingTerminator {
            last_op: RegOp::Dup
        }
    );
}

#[test]
fn rejects_malformed_reg_code_operand_out_of_bounds() {
    let insts = vec![
        RegInst::op_abc(RegOp::Add, 0, 1, 2),
        RegInst::op_a(RegOp::Return, 0),
    ]
    .into_boxed_slice();
    assert_eq!(
        verify_with_counts(insts, 2, 0, 0, 0, 0).unwrap_err(),
        VerifyError::RegOutOfBounds {
            pc: 0,
            reg: 2,
            num_registers: 2
        }
    );

    let bad_set_prop = vec![
        RegInst::full(
            RegOp::SetProp,
            FLAG_SET_OBJ_LOCAL | FLAG_SET_KEY_LOCAL,
            0,
            0,
            0,
            (5 << 16) | 1,
        ),
        RegInst::op_a(RegOp::Return, 0),
    ]
    .into_boxed_slice();
    assert_eq!(
        verify_with_counts(bad_set_prop, 4, 0, 0, 0, 0).unwrap_err(),
        VerifyError::RegOutOfBounds {
            pc: 0,
            reg: 5,
            num_registers: 4
        }
    );

    let bad_update = vec![
        RegInst::full(RegOp::UpdateLocal, FLAG_UPDATE_PRODUCE_VALUE, 0, 3, 0, 0),
        RegInst::op_a(RegOp::Return, 0),
    ]
    .into_boxed_slice();
    assert_eq!(
        verify_with_counts(bad_update, 2, 0, 0, 0, 0).unwrap_err(),
        VerifyError::RegOutOfBounds {
            pc: 0,
            reg: 3,
            num_registers: 2
        }
    );
}

#[test]
fn rejects_malformed_reg_code_jump_target_out_of_bounds() {
    let insts = vec![
        RegInst::op_imm(RegOp::Jump, 2),
        RegInst::op_a(RegOp::Return, 0),
    ]
    .into_boxed_slice();
    assert_eq!(
        verify_with_counts(insts, 1, 0, 0, 0, 0).unwrap_err(),
        VerifyError::JumpOutOfBounds {
            pc: 0,
            target: 2,
            len: 2
        }
    );
}

#[test]
fn rejects_malformed_reg_code_table_indices_out_of_bounds() {
    let bad_const = vec![
        RegInst::op_a_imm(RegOp::LoadConst, 0, 1),
        RegInst::op_a(RegOp::Return, 0),
    ]
    .into_boxed_slice();
    assert_eq!(
        verify_with_counts(bad_const, 1, 1, 0, 0, 0).unwrap_err(),
        VerifyError::ConstOutOfBounds {
            pc: 0,
            index: 1,
            num_constants: 1
        }
    );

    let bad_get_site = vec![
        RegInst::full(RegOp::GetThisPropNamed, 0, 0, 0, 0, 1),
        RegInst::op_a(RegOp::Return, 0),
    ]
    .into_boxed_slice();
    assert_eq!(
        verify_with_counts(bad_get_site, 1, 0, 1, 0, 0).unwrap_err(),
        VerifyError::NamedGetSiteOutOfBounds {
            pc: 0,
            index: 1,
            num_sites: 1
        }
    );

    let bad_set_site = vec![
        RegInst::full(RegOp::SetPropNamed, 0, 0, 0, 0, 1),
        RegInst::op_a(RegOp::Return, 0),
    ]
    .into_boxed_slice();
    assert_eq!(
        verify_with_counts(bad_set_site, 1, 0, 0, 1, 0).unwrap_err(),
        VerifyError::NamedSetSiteOutOfBounds {
            pc: 0,
            index: 1,
            num_sites: 1
        }
    );

    let bad_global_cache = vec![
        RegInst::full(RegOp::CompareGlobalConstJumpFalse, 0, 0, 1, 0, 1),
        RegInst::op_a(RegOp::Return, 0),
    ]
    .into_boxed_slice();
    assert_eq!(
        verify_with_counts(bad_global_cache, 1, 1, 0, 0, 1).unwrap_err(),
        VerifyError::GlobalCacheOutOfBounds {
            pc: 0,
            index: 1,
            num_caches: 1
        }
    );
}

#[test]
fn rejects_undersized_window_or_oob_entry_pc() {
    let insts = vec![
        RegInst::op_ab(RegOp::Dup, 0, 1),
        RegInst::op_a(RegOp::Return, 0),
    ]
    .into_boxed_slice();
    let verified = verify_with_counts(insts, 2, 0, 0, 0, 0).expect("valid");
    let mut too_small = vec![Value::undefined()];
    assert_eq!(
        enter_segment_fn(&mut too_small, &verified, 0, |_, _, _, _| {
            (0, SegmentTag::Miss, RegInst::new(RegOp::Unreachable))
        })
        .1,
        SegmentTag::OutOfBounds
    );

    let mut ok_regs = vec![Value::undefined(), Value::number(7.0)];
    assert_eq!(
        enter_segment_fn(&mut ok_regs, &verified, 2, |_, _, _, _| {
            (0, SegmentTag::Miss, RegInst::new(RegOp::Unreachable))
        })
        .1,
        SegmentTag::OutOfBounds
    );
}

#[test]
fn segment_break_reforms_window_safely_across_vec_reallocation() {
    let insts = vec![
        RegInst::op_a_imm(RegOp::LoadConst, 0, 0),
        RegInst::op_ab(RegOp::Dup, 1, 0),
        RegInst::op_a(RegOp::Return, 1),
    ]
    .into_boxed_slice();
    let verified = VerifiedInsts::verify(
        insts,
        2,
        Rc::from([Value::number(42.0)]),
        dummy_get_sites(1),
        dummy_set_sites(1),
        dummy_global_caches(1),
    )
    .expect("valid");
    let cloned = verified.clone_with_fresh_caches();
    assert_eq!(cloned.constants().len(), 1);
    assert_eq!(cloned.named_get_sites().len(), 1);
    assert_eq!(cloned.named_set_sites().len(), 1);
    assert_eq!(cloned.global_caches().len(), 1);

    let mut storage: Vec<Value> = Vec::with_capacity(2);
    storage.push(Value::undefined());
    storage.push(Value::undefined());
    let old_ptr = storage.as_ptr();

    // Segment 1: execute LoadConst and Dup via compile-time typed OpInst, then exit.
    let (resume_pc, tag1, _) = enter_segment_fn(
        &mut storage[0..2],
        &verified,
        0,
        |code, mut regs, tables, pc0| {
            let f0 = code.fetch(pc0);
            assert_eq!(f0.op(), RegOp::LoadConst);
            let i0 = f0.narrow::<{ RegOp::LoadConst as u8 }>();
            copy_value_into_slot(regs.get_mut(i0.reg_a()), tables.const_at(i0.const_imm()));
            let f1 = code.fetch(i0.next_pc());
            assert_eq!(f1.op(), RegOp::Dup);
            let i1 = f1.narrow::<{ RegOp::Dup as u8 }>();
            regs.copy_slot(i1.reg_a(), i1.reg_b());
            assert!(regs.get_src_dst_mut(i1.reg_a(), i1.reg_a()).is_none());
            assert_eq!(
                regs.get_checked(0, &tables).and_then(Value::as_number),
                Some(42.0)
            );
            assert!(regs.get_checked(2, &tables).is_none());
            (
                i1.next_pc().raw(),
                SegmentTag::Miss,
                code.inst_copy_prev(f1.after_pc()),
            )
        },
    );
    assert_eq!(tag1, SegmentTag::Miss);
    assert_eq!(resume_pc, 2);

    // Simulate frame growth reallocating FrameStorage::registers. `push` may
    // grow the block in place (glibc `realloc`), so move into a buffer that is
    // allocated while the old one is still live: its address must differ.
    let mut grown: Vec<Value> = Vec::with_capacity(storage.len() + 128);
    grown.append(&mut storage);
    storage = grown;
    for _ in 0..128 {
        storage.push(Value::number(99.0));
    }
    assert_ne!(storage.as_ptr(), old_ptr, "expected Vec reallocation");

    // Segment 2: re-form RegWindow on moved storage and read/mutate safely.
    let (pc_end, tag2, ret_inst) = enter_segment_fn(
        &mut storage[0..2],
        &cloned,
        1,
        |code, mut regs, tables, pc1| {
            let f1 = code.fetch(pc1);
            let i1 = f1.narrow::<{ RegOp::Dup as u8 }>();
            let dst = i1.reg_a();
            let src = i1.reg_b();
            let (src_ref, dst_mut) = regs.get_src_dst_mut(src, dst).expect("distinct");
            assert_eq!(src_ref.as_number(), Some(42.0));
            store_slot(dst_mut, Value::number(100.0));
            regs.move_slot(src, dst);
            assert_eq!(regs.get(src).as_number(), Some(100.0));
            assert!(regs.get(dst).is_undefined());
            let pc2 = i1.next_pc();
            let f2 = code.fetch(pc2);
            assert_eq!(f2.op(), RegOp::Return);
            assert_eq!(regs.as_slice_mut(&tables).len(), 2);
            (
                f2.after_pc().raw(),
                SegmentTag::Miss,
                code.inst_copy_prev(f2.after_pc()),
            )
        },
    );
    assert_eq!(tag2, SegmentTag::Miss);
    assert_eq!(pc_end, 3);
    assert_eq!(ret_inst.op, RegOp::Return);
}
