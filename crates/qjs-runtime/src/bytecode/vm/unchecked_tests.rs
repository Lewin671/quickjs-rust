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

        let valid_imm = if op == RegOp::CallResolvedGuardedMathUnary {
            1
        } else {
            0
        };
        let valid = RegInst::full(op, 0, 0, 0, 0, valid_imm);
        let stream = vec![valid, RegInst::op_a(RegOp::Return, 0)].into_boxed_slice();
        assert!(
            verify_with_counts(stream, 4, 1, 1, 1, 1).is_ok(),
            "valid instruction for {op:?} failed verification"
        );

        let solo = vec![valid].into_boxed_slice();
        let solo_res = verify_with_counts(solo, 4, 1, 1, 1, 1);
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
                code.pc_index(i1.next_pc()),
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
                code.after_pc_index(f2.after_pc()),
                SegmentTag::Miss,
                code.inst_copy_prev(f2.after_pc()),
            )
        },
    );
    assert_eq!(tag2, SegmentTag::Miss);
    assert_eq!(pc_end, 3);
    assert_eq!(ret_inst.op, RegOp::Return);
}

#[test]
fn verifies_flag_dependent_operand_fields_for_both_flag_polarities() {
    use crate::bytecode::reg_code::{
        FLAG_SET_KEY_LOCAL, FLAG_SET_OBJ_LOCAL, FLAG_UPDATE_PRODUCE_VALUE, NO_REG,
    };

    // 1. RegIfBIsNoReg (GetPropNamed): when b == NO_REG, c must be < num_registers;
    //    when b != NO_REG, b must be < num_registers and c is ignored.
    let valid_get_reg = vec![
        RegInst::full(RegOp::GetPropNamed, 0, 0, NO_REG, 1, 0),
        RegInst::op_a(RegOp::Return, 0),
    ]
    .into_boxed_slice();
    assert!(verify_with_counts(valid_get_reg, 2, 0, 1, 0, 0).is_ok());

    let bad_get_reg = vec![
        RegInst::full(RegOp::GetPropNamed, 0, 0, NO_REG, 2, 0),
        RegInst::op_a(RegOp::Return, 0),
    ]
    .into_boxed_slice();
    assert_eq!(
        verify_with_counts(bad_get_reg, 2, 0, 1, 0, 0).unwrap_err(),
        VerifyError::RegOutOfBounds {
            pc: 0,
            reg: 2,
            num_registers: 2,
        }
    );

    let valid_get_local = vec![
        RegInst::full(RegOp::GetPropNamed, 0, 0, 1, 999, 0),
        RegInst::op_a(RegOp::Return, 0),
    ]
    .into_boxed_slice();
    assert!(verify_with_counts(valid_get_local, 2, 0, 1, 0, 0).is_ok());

    // 2. RegIfUpdateProducesValue (UpdateLocal): when FLAG_UPDATE_PRODUCE_VALUE is set,
    //    b (dst) must be < num_registers; when clear, b is ignored.
    let valid_update_prod = vec![
        RegInst::full(RegOp::UpdateLocal, FLAG_UPDATE_PRODUCE_VALUE, 0, 1, 0, 0),
        RegInst::op_a(RegOp::Return, 0),
    ]
    .into_boxed_slice();
    assert!(verify_with_counts(valid_update_prod, 2, 0, 0, 0, 0).is_ok());

    let bad_update_prod = vec![
        RegInst::full(RegOp::UpdateLocal, FLAG_UPDATE_PRODUCE_VALUE, 0, 2, 0, 0),
        RegInst::op_a(RegOp::Return, 0),
    ]
    .into_boxed_slice();
    assert_eq!(
        verify_with_counts(bad_update_prod, 2, 0, 0, 0, 0).unwrap_err(),
        VerifyError::RegOutOfBounds {
            pc: 0,
            reg: 2,
            num_registers: 2,
        }
    );

    let valid_update_discard = vec![
        RegInst::full(RegOp::UpdateLocal, 0, 0, 999, 0, 0),
        RegInst::op_a(RegOp::Return, 0),
    ]
    .into_boxed_slice();
    assert!(verify_with_counts(valid_update_discard, 2, 0, 0, 0, 0).is_ok());

    // 3. RegIfSetObjNotLocal & RegIfSetKeyNotLocal (SetProp):
    //    when FLAG_SET_OBJ_LOCAL is clear, a must be < num_registers (when set, a is ignored);
    //    when FLAG_SET_KEY_LOCAL is clear, b must be < num_registers (when set, b is ignored).
    let bad_set_obj = vec![
        RegInst::full(RegOp::SetProp, FLAG_SET_KEY_LOCAL, 2, 999, 0, 0),
        RegInst::op_a(RegOp::Return, 0),
    ]
    .into_boxed_slice();
    assert_eq!(
        verify_with_counts(bad_set_obj, 2, 0, 0, 0, 0).unwrap_err(),
        VerifyError::RegOutOfBounds {
            pc: 0,
            reg: 2,
            num_registers: 2,
        }
    );

    let bad_set_key = vec![
        RegInst::full(RegOp::SetProp, FLAG_SET_OBJ_LOCAL, 999, 2, 0, 0),
        RegInst::op_a(RegOp::Return, 0),
    ]
    .into_boxed_slice();
    assert_eq!(
        verify_with_counts(bad_set_key, 2, 0, 0, 0, 0).unwrap_err(),
        VerifyError::RegOutOfBounds {
            pc: 0,
            reg: 2,
            num_registers: 2,
        }
    );

    let valid_set_both_local = vec![
        RegInst::full(
            RegOp::SetProp,
            FLAG_SET_OBJ_LOCAL | FLAG_SET_KEY_LOCAL,
            999,
            888,
            1,
            0,
        ),
        RegInst::op_a(RegOp::Return, 0),
    ]
    .into_boxed_slice();
    assert!(verify_with_counts(valid_set_both_local, 2, 0, 0, 0, 0).is_ok());
}

#[test]
fn enforces_op_spec_const_invariants() {
    use crate::bytecode::reg_code::{FLAG_UPDATE_PRODUCE_VALUE, NO_REG};

    let () = StoreOrAssignInst::_CHECK;
    let () = GetNamedInst::_CHECK;

    for (idx, &op) in ALL_REG_OPS.iter().enumerate() {
        assert_eq!(reg_op_from_u8(idx as u8), op);
        assert_eq!(is_dispatch_terminator(op), op_spec(op).terminator);
    }

    let insts = vec![
        RegInst::full(RegOp::LoadConst, 0, 0, 0, 0, 0),
        RegInst::full(RegOp::CompareGlobalConstJumpFalse, 0, 0, 0, 0, 0),
        RegInst::full(RegOp::GetPropNamed, 0, 0, NO_REG, 1, 0),
        RegInst::full(RegOp::SetPropNamed, 0, 0, 1, 0, 0),
        RegInst::full(RegOp::UpdateLocal, FLAG_UPDATE_PRODUCE_VALUE, 0, 1, 0, 0),
        RegInst::full(RegOp::SetProp, 0, 0, 1, 1, 0),
        RegInst::full(RegOp::StoreLocal, 0, 0, 1, 0, 0),
        RegInst::op_a(RegOp::Return, 0),
    ]
    .into_boxed_slice();
    let verified = verify_with_counts(insts, 2, 1, 1, 1, 1).expect("valid");
    let mut regs = vec![Value::undefined(), Value::number(1.0)];
    let (_, tag, _) = enter_segment_fn(&mut regs, &verified, 0, |code, _regs, tables, pc0| {
        let f0 = code.fetch(pc0).narrow::<{ RegOp::LoadConst as u8 }>();
        let _ = tables.const_at(f0.const_imm());
        let f1 = code
            .fetch(f0.next_pc())
            .narrow::<{ RegOp::CompareGlobalConstJumpFalse as u8 }>();
        let _ = tables.global_cache_at(f1.global_cache_b());
        let _ = tables.const_at(f1.const_c());
        let f2 = code.fetch(f1.next_pc()).narrow_get_named();
        let _ = tables.named_get_site_at(f2.named_get_site_imm());
        let f3 = code
            .fetch(f2.step().advance())
            .narrow::<{ RegOp::SetPropNamed as u8 }>();
        let _ = tables.named_set_site_at(f3.named_set_site_imm());
        let f4 = code
            .fetch(f3.next_pc())
            .narrow::<{ RegOp::UpdateLocal as u8 }>();
        let _ = f4.update_local_dst();
        let f5 = code
            .fetch(f4.next_pc())
            .narrow::<{ RegOp::SetProp as u8 }>();
        let _ = f5.set_prop_obj_reg();
        let _ = f5.set_prop_key_reg();
        let f6 = code.fetch(f5.next_pc()).narrow_store_or_assign();
        let _ = (f6.reg_a(), f6.reg_b(), f6.assign());
        let f7 = code.fetch(f6.step().advance());
        (
            code.after_pc_index(f7.after_pc()),
            SegmentTag::Miss,
            code.inst_copy_prev(f7.after_pc()),
        )
    });
    assert_eq!(tag, SegmentTag::Miss);
}

#[test]
fn segment_oob_error_distinguishes_pc_and_register_window_bounds() {
    let script = qjs_parser::parse_script("1 + 2;").unwrap();
    let bytecode = crate::bytecode::compile_script(&script).unwrap();
    let (mut runtime, activation) = crate::context::HostRoot::script().into_parts();
    let mut vm = crate::bytecode::vm::Vm::new(&bytecode, &mut runtime, activation).unwrap();
    let len = bytecode.reg_code.insts.len();
    let base_err = || crate::RuntimeError {
        thrown: None,
        message: "bytecode instruction pointer out of bounds".to_owned(),
    };
    vm.top_header_mut().pc = len as u32;
    let mut err_pc = base_err();
    vm.refine_segment_oob_error(&mut err_pc);
    assert_eq!(err_pc.message, "bytecode instruction pointer out of bounds");
    vm.top_header_mut().pc = 0;
    let mut err_reg = base_err();
    vm.refine_segment_oob_error(&mut err_reg);
    assert_eq!(
        err_reg.message,
        "bytecode frame register window shorter than verified register count"
    );
}

#[test]
fn pointer_pc_handles_boundary_fetches_jumps_and_all_segment_exits() {
    // Stream of length 4:
    //   0: Jump -> 2          (forward jump)
    //   1: Jump -> 3          (jump to last instruction `len - 1`)
    //   2: Jump -> 0          (backward jump to first instruction `0`)
    //   3: Return r0          (last instruction, terminator)
    let insts = vec![
        RegInst::op_imm(RegOp::Jump, 2),
        RegInst::op_imm(RegOp::Jump, 3),
        RegInst::op_imm(RegOp::Jump, 0),
        RegInst::op_a(RegOp::Return, 0),
    ]
    .into_boxed_slice();
    let verified = verify_with_counts(insts, 1, 0, 0, 0, 0).expect("valid");
    let mut regs = vec![Value::number(7.0)];

    // 1. Entry at first instruction (0): forward jump to 2, backward jump to 0
    //    checking `is_before`, then Interrupt exit at index 0.
    let (pc_int0, tag_int0, _) = enter_segment_fn(&mut regs, &verified, 0, |code, _, _, pc0| {
        assert_eq!(code.pc_index(pc0), 0);
        let f0 = code.fetch(pc0);
        let after0 = f0.after_pc();
        assert_eq!(code.after_pc_index(after0), 1);
        let t2 = f0.narrow::<{ RegOp::Jump as u8 }>().jump_target(code);
        assert!(!t2.is_before(after0));
        assert_eq!(code.pc_index(t2), 2);

        let f2 = code.fetch(t2);
        let after2 = f2.after_pc();
        assert_eq!(code.after_pc_index(after2), 3);
        let t0 = f2.narrow::<{ RegOp::Jump as u8 }>().jump_target(code);
        assert!(t0.is_before(after2));
        assert_eq!(code.pc_index(t0), 0);

        (
            code.pc_index(t0),
            SegmentTag::Interrupt,
            RegInst::new(RegOp::Unreachable),
        )
    });
    assert_eq!(tag_int0, SegmentTag::Interrupt);
    assert_eq!(pc_int0, 0);

    // 2. Entry at 1: jump directly to last instruction (len - 1 = 3),
    //    verify Interrupt exit at last instruction (3) and Miss exit at 3
    //    (where `after_pc` is one-past-end `base.add(len)`).
    let (pc_int_last, tag_int_last, _) =
        enter_segment_fn(&mut regs, &verified, 1, |code, _, _, pc1| {
            let f1 = code.fetch(pc1);
            let t_last = f1.narrow::<{ RegOp::Jump as u8 }>().jump_target(code);
            assert!(!t_last.is_before(f1.after_pc()));
            assert_eq!(code.pc_index(t_last), 3);
            (
                code.pc_index(t_last),
                SegmentTag::Interrupt,
                RegInst::new(RegOp::Unreachable),
            )
        });
    assert_eq!(tag_int_last, SegmentTag::Interrupt);
    assert_eq!(pc_int_last, 3);

    let (pc_miss_last, tag_miss_last, inst_last) =
        enter_segment_fn(&mut regs, &verified, 3, |code, _, _, pc3| {
            assert_eq!(code.pc_index(pc3), 3);
            let f3 = code.fetch(pc3);
            assert_eq!(f3.op(), RegOp::Return);
            let after3 = f3.after_pc();
            assert_eq!(code.after_pc_index(after3), 4);
            (
                code.after_pc_index(after3),
                SegmentTag::Miss,
                code.inst_copy_prev(after3),
            )
        });
    assert_eq!(tag_miss_last, SegmentTag::Miss);
    assert_eq!(pc_miss_last, 4);
    assert_eq!(inst_last.op, RegOp::Return);

    // 3. Miss exit at index 0 (first instruction).
    let (pc_miss0, tag_miss0, inst0) =
        enter_segment_fn(&mut regs, &verified, 0, |code, _, _, pc0| {
            let f0 = code.fetch(pc0);
            let after0 = f0.after_pc();
            (
                code.after_pc_index(after0),
                SegmentTag::Miss,
                code.inst_copy_prev(after0),
            )
        });
    assert_eq!(tag_miss0, SegmentTag::Miss);
    assert_eq!(pc_miss0, 1);
    assert_eq!(inst0.op, RegOp::Jump);
    assert_eq!(inst0.imm, 2);

    // 4. OutOfBounds exits: entry_pc == len, empty stream, and undersized regs.
    let (pc_oob, tag_oob, _) = enter_segment_fn(&mut regs, &verified, 4, |_, _, _, _| {
        unreachable!("oob entry_pc must not enter runner")
    });
    assert_eq!(tag_oob, SegmentTag::OutOfBounds);
    assert_eq!(pc_oob, 4);

    let empty = verify_with_counts(Box::new([]), 0, 0, 0, 0, 0).expect("empty valid");
    let (_, tag_empty, _) = enter_segment_fn(&mut regs, &empty, 0, |_, _, _, _| {
        unreachable!("empty stream must exit OutOfBounds")
    });
    assert_eq!(tag_empty, SegmentTag::OutOfBounds);

    let mut no_regs: Vec<Value> = Vec::new();
    let (pc_small, tag_small, _) = enter_segment_fn(&mut no_regs, &verified, 0, |_, _, _, _| {
        unreachable!("undersized regs must exit OutOfBounds")
    });
    assert_eq!(tag_small, SegmentTag::OutOfBounds);
    assert_eq!(pc_small, 0);

    // 5. Single-instruction stream (first == last == index 0): Miss exit at one-past-end.
    let solo = verify_with_counts(
        vec![RegInst::op_a(RegOp::Return, 0)].into_boxed_slice(),
        1,
        0,
        0,
        0,
        0,
    )
    .expect("solo valid");
    let (pc_solo, tag_solo, inst_solo) =
        enter_segment_fn(&mut regs, &solo, 0, |code, _, _, pc0| {
            assert_eq!(code.pc_index(pc0), 0);
            let f0 = code.fetch(pc0);
            let after0 = f0.after_pc();
            assert_eq!(code.after_pc_index(after0), 1);
            (
                code.after_pc_index(after0),
                SegmentTag::Miss,
                code.inst_copy_prev(after0),
            )
        });
    assert_eq!(tag_solo, SegmentTag::Miss);
    assert_eq!(pc_solo, 1);
    assert_eq!(inst_solo.op, RegOp::Return);
}

#[test]
fn verified_insts_rejects_unjustified_static_local_flags() {
    use crate::bytecode::reg_code::{
        FLAG_LOCAL_OP_STATIC, FLAG_SPEC_BIN_STATIC, FLAG_SRC_LOCAL, FLAG_SRC_STATIC,
        FLAG_UPDATE_STATIC,
    };
    use crate::bytecode::reg_lower::StaticLocalProof;

    // 1. Default `VerifiedInsts::verify` (no static proof) rejects any static flag bit.
    let flagged_load = RegInst::full(RegOp::LoadLocal, FLAG_LOCAL_OP_STATIC, 1, 0, 0, 0);
    let err = VerifiedInsts::verify(
        vec![flagged_load, RegInst::op_a(RegOp::Return, 1)].into_boxed_slice(),
        2,
        Rc::from([]),
        Rc::from([]),
        Rc::from([]),
        Rc::from([]),
    )
    .expect_err("unproven FLAG_LOCAL_OP_STATIC must be rejected");
    assert_eq!(err, VerifyError::InvalidStaticLocalFlag { pc: 0, slot: 1 });

    // 2. `verify_with_static_proof` rejects a read before initialization (TDZ).
    let proof_uninit = StaticLocalProof {
        allow_static_locals: true,
        read_eligible: 0b11,
        assign_eligible: 0b11,
        update_eligible: 0b11,
        entry_init: 0b01, // slot 0 initialized, slot 1 NOT initialized
    };
    let bad_tdz_read = RegInst::full(RegOp::LoadLocal, FLAG_LOCAL_OP_STATIC, 2, 1, 0, 0);
    let err_tdz = VerifiedInsts::verify_with_static_proof(
        vec![bad_tdz_read, RegInst::op_a(RegOp::Return, 2)].into_boxed_slice(),
        3,
        Rc::from([]),
        Rc::from([]),
        Rc::from([]),
        Rc::from([]),
        &[],
        &[],
        Some(&proof_uninit),
    )
    .expect_err("reading uninitialized slot with FLAG_LOCAL_OP_STATIC must be rejected");
    assert_eq!(
        err_tdz,
        VerifyError::InvalidStaticLocalFlag { pc: 0, slot: 1 }
    );

    // 3. After declaration `StoreLocal(1)`, reading slot 1 with static flag is accepted,
    //    and clearing slot 1 with `ClearLocal(1)` makes a subsequent static read fail again.
    let valid_after_store = VerifiedInsts::verify_with_static_proof(
        vec![
            RegInst::full(RegOp::StoreLocal, 0, 1, 0, 0, 0),
            RegInst::full(RegOp::LoadLocal, FLAG_LOCAL_OP_STATIC, 2, 1, 0, 0),
            RegInst::full(RegOp::Return, FLAG_SRC_LOCAL | FLAG_SRC_STATIC, 1, 0, 0, 0),
        ]
        .into_boxed_slice(),
        3,
        Rc::from([]),
        Rc::from([]),
        Rc::from([]),
        Rc::from([]),
        &[],
        &[],
        Some(&proof_uninit),
    );
    assert!(valid_after_store.is_ok());

    let bad_after_clear = VerifiedInsts::verify_with_static_proof(
        vec![
            RegInst::full(RegOp::StoreLocal, 0, 1, 0, 0, 0),
            RegInst::op_a(RegOp::ClearLocal, 1),
            RegInst::full(RegOp::UpdateLocal, FLAG_UPDATE_STATIC, 1, NO_REG, 0, 0),
            RegInst::op_a(RegOp::Return, 0),
        ]
        .into_boxed_slice(),
        3,
        Rc::from([]),
        Rc::from([]),
        Rc::from([]),
        Rc::from([]),
        &[],
        &[],
        Some(&proof_uninit),
    )
    .expect_err("static UpdateLocal after ClearLocal must be rejected");
    assert_eq!(
        bad_after_clear,
        VerifyError::InvalidStaticLocalFlag { pc: 2, slot: 1 }
    );

    // 4. Ineligible slot (e.g. captured / immutable assign target) is rejected.
    let proof_const_slot0 = StaticLocalProof {
        allow_static_locals: true,
        read_eligible: 0b01,
        assign_eligible: 0, // slot 0 is immutable
        update_eligible: 0,
        entry_init: 0b01,
    };
    let bad_assign = VerifiedInsts::verify_with_static_proof(
        vec![
            RegInst::full(
                RegOp::Add,
                FLAG_SPEC_BIN_STATIC | crate::bytecode::reg_code::FLAG_BIN_ASSIGN_DST,
                0,
                1,
                2,
                0,
            ),
            RegInst::op_a(RegOp::Return, 0),
        ]
        .into_boxed_slice(),
        3,
        Rc::from([]),
        Rc::from([]),
        Rc::from([]),
        Rc::from([]),
        &[],
        &[],
        Some(&proof_const_slot0),
    )
    .expect_err("static Add assigning immutable slot must be rejected");
    assert_eq!(
        bad_assign,
        VerifyError::InvalidStaticLocalFlag { pc: 0, slot: 0 }
    );

    // 5. Forged static stamps on `Binary` (imm), `BinaryConst`,
    //    `CompareConstJumpFalse`, and `Unary` are rejected without proof and
    //    when operands fail eligibility or must-init checks.
    use crate::bytecode::reg_code::{
        BIN_STATIC_IMM, FLAG_BIN_ASSIGN_DST, FLAG_BIN_CONST_STATIC, FLAG_BIN_LHS_LOCAL,
        FLAG_CMP_CONST_STATIC, FLAG_CMP_LHS_LOCAL, FLAG_DST_ASSIGN_LOCAL, FLAG_UNARY_SRC_LOCAL,
        FLAG_UNARY_STATIC,
    };
    let one_const = Rc::from([Value::number(1.0)]);

    // 5a. Without static proof: all 4 forged stamps fail.
    for forged in [
        RegInst::full(RegOp::Binary, 0, 1, 0, 1, BIN_STATIC_IMM),
        RegInst::full(RegOp::Binary, 0, 1, 0, 1, 2),
        RegInst::full(RegOp::BinaryConst, FLAG_BIN_CONST_STATIC, 1, 0, 0, 0),
        RegInst::full(
            RegOp::CompareConstJumpFalse,
            FLAG_CMP_CONST_STATIC,
            1,
            0,
            0,
            1,
        ),
        RegInst::full(
            RegOp::Unary,
            FLAG_UNARY_SRC_LOCAL | FLAG_UNARY_STATIC,
            1,
            0,
            0,
            0,
        ),
    ] {
        let err = VerifiedInsts::verify(
            vec![forged, RegInst::op_a(RegOp::Return, 1)].into_boxed_slice(),
            3,
            Rc::clone(&one_const),
            Rc::from([]),
            Rc::from([]),
            Rc::from([]),
        )
        .expect_err("forged static stamp without proof must be rejected");
        assert_eq!(err, VerifyError::InvalidStaticLocalFlag { pc: 0, slot: 1 });
    }

    // 5b. With proof: invalid `Binary.imm = 2` is rejected; TDZ / immutable
    //     operand on Binary/BinaryConst/CompareConstJumpFalse/Unary is rejected;
    //     `Unary` with FLAG_UNARY_STATIC and neither local bit is rejected.
    let bad_bin_imm = VerifiedInsts::verify_with_static_proof(
        vec![
            RegInst::full(RegOp::Binary, 0, 2, 0, 0, 2),
            RegInst::op_a(RegOp::Return, 2),
        ]
        .into_boxed_slice(),
        3,
        Rc::clone(&one_const),
        Rc::from([]),
        Rc::from([]),
        Rc::from([]),
        &[],
        &[],
        Some(&proof_uninit),
    )
    .expect_err("Binary with imm=2 must be rejected");
    assert_eq!(
        bad_bin_imm,
        VerifyError::InvalidStaticLocalFlag { pc: 0, slot: 2 }
    );

    let bad_bin_const_tdz = VerifiedInsts::verify_with_static_proof(
        vec![
            RegInst::full(
                RegOp::BinaryConst,
                FLAG_BIN_LHS_LOCAL | FLAG_BIN_CONST_STATIC,
                2,
                1,
                0,
                0,
            ),
            RegInst::op_a(RegOp::Return, 2),
        ]
        .into_boxed_slice(),
        3,
        Rc::clone(&one_const),
        Rc::from([]),
        Rc::from([]),
        Rc::from([]),
        &[],
        &[],
        Some(&proof_uninit),
    )
    .expect_err("BinaryConst reading uninitialized slot 1 must be rejected");
    assert_eq!(
        bad_bin_const_tdz,
        VerifyError::InvalidStaticLocalFlag { pc: 0, slot: 1 }
    );

    let bad_cmp_const_tdz = VerifiedInsts::verify_with_static_proof(
        vec![
            RegInst::full(
                RegOp::CompareConstJumpFalse,
                FLAG_CMP_LHS_LOCAL | FLAG_CMP_CONST_STATIC,
                2,
                1,
                0,
                1,
            ),
            RegInst::op_a(RegOp::Return, 2),
        ]
        .into_boxed_slice(),
        3,
        Rc::clone(&one_const),
        Rc::from([]),
        Rc::from([]),
        Rc::from([]),
        &[],
        &[],
        Some(&proof_uninit),
    )
    .expect_err("CompareConstJumpFalse reading uninitialized slot 1 must be rejected");
    assert_eq!(
        bad_cmp_const_tdz,
        VerifyError::InvalidStaticLocalFlag { pc: 0, slot: 1 }
    );

    let bad_unary_no_local = VerifiedInsts::verify_with_static_proof(
        vec![
            RegInst::full(RegOp::Unary, FLAG_UNARY_STATIC, 2, 0, 0, 0),
            RegInst::op_a(RegOp::Return, 2),
        ]
        .into_boxed_slice(),
        3,
        Rc::clone(&one_const),
        Rc::from([]),
        Rc::from([]),
        Rc::from([]),
        &[],
        &[],
        Some(&proof_uninit),
    )
    .expect_err("Unary with FLAG_UNARY_STATIC and no local flags must be rejected");
    assert_eq!(
        bad_unary_no_local,
        VerifyError::InvalidStaticLocalFlag { pc: 0, slot: 2 }
    );

    let bad_unary_const_dst = VerifiedInsts::verify_with_static_proof(
        vec![
            RegInst::full(
                RegOp::Unary,
                FLAG_DST_ASSIGN_LOCAL | FLAG_UNARY_STATIC,
                0,
                2,
                0,
                0,
            ),
            RegInst::op_a(RegOp::Return, 0),
        ]
        .into_boxed_slice(),
        3,
        Rc::clone(&one_const),
        Rc::from([]),
        Rc::from([]),
        Rc::from([]),
        &[],
        &[],
        Some(&proof_const_slot0),
    )
    .expect_err("Unary assigning immutable slot 0 must be rejected");
    assert_eq!(
        bad_unary_const_dst,
        VerifyError::InvalidStaticLocalFlag { pc: 0, slot: 0 }
    );

    let bad_bin_const_dst = VerifiedInsts::verify_with_static_proof(
        vec![
            RegInst::full(RegOp::Binary, FLAG_BIN_ASSIGN_DST, 0, 2, 2, BIN_STATIC_IMM),
            RegInst::op_a(RegOp::Return, 0),
        ]
        .into_boxed_slice(),
        3,
        Rc::clone(&one_const),
        Rc::from([]),
        Rc::from([]),
        Rc::from([]),
        &[],
        &[],
        Some(&proof_const_slot0),
    )
    .expect_err("Binary assigning immutable slot 0 must be rejected");
    assert_eq!(
        bad_bin_const_dst,
        VerifyError::InvalidStaticLocalFlag { pc: 0, slot: 0 }
    );

    // 5c. Valid static stamps on all 4 ops pass load-time verification.
    let valid_four = VerifiedInsts::verify_with_static_proof(
        vec![
            RegInst::full(RegOp::Binary, FLAG_BIN_LHS_LOCAL, 2, 0, 2, BIN_STATIC_IMM),
            RegInst::full(
                RegOp::BinaryConst,
                FLAG_BIN_LHS_LOCAL | FLAG_BIN_ASSIGN_DST | FLAG_BIN_CONST_STATIC,
                0,
                0,
                0,
                0,
            ),
            RegInst::full(
                RegOp::Unary,
                FLAG_UNARY_SRC_LOCAL | FLAG_DST_ASSIGN_LOCAL | FLAG_UNARY_STATIC,
                0,
                0,
                0,
                0,
            ),
            RegInst::full(
                RegOp::CompareConstJumpFalse,
                FLAG_CMP_LHS_LOCAL | FLAG_CMP_CONST_STATIC,
                2,
                0,
                0,
                4,
            ),
            RegInst::op_a(RegOp::Return, 0),
        ]
        .into_boxed_slice(),
        3,
        Rc::clone(&one_const),
        Rc::from([]),
        Rc::from([]),
        Rc::from([]),
        &[],
        &[],
        Some(&proof_uninit),
    );
    assert!(
        valid_four.is_ok(),
        "valid 4 static stamps must verify: {valid_four:?}"
    );
}

#[test]
fn verifies_call_operand_and_cache_bounds() {
    // Valid Call, CallResolved, CallLocal, CallGlobal within num_registers = 4, caches = 1.
    let ok_calls = vec![
        RegInst::full(RegOp::Call, 0, 0, 1, 0, 2),
        RegInst::full(RegOp::CallResolved, 0x40, 99, 0, 0, 2),
        RegInst::full(RegOp::CallLocal, 2, 0, 1, 2, 3),
        RegInst::full(RegOp::CallGlobal, 2, 0, 1, 2, 0),
        RegInst::op_a(RegOp::Return, 0),
    ]
    .into_boxed_slice();
    assert!(verify_with_counts(ok_calls, 4, 0, 0, 0, 1).is_ok());

    // Call with argc spilling past num_registers.
    let bad_call_args = vec![
        RegInst::full(RegOp::Call, 0, 0, 2, 0, 2),
        RegInst::op_a(RegOp::Return, 0),
    ]
    .into_boxed_slice();
    assert!(matches!(
        verify_with_counts(bad_call_args, 4, 0, 0, 0, 0),
        Err(VerifyError::RegOutOfBounds { pc: 0, .. })
    ));

    // CallResolved with recv+callee+argc spilling past num_registers.
    let bad_resolved = vec![
        RegInst::full(RegOp::CallResolved, 0, 0, 2, 0, 1),
        RegInst::op_a(RegOp::Return, 0),
    ]
    .into_boxed_slice();
    assert!(matches!(
        verify_with_counts(bad_resolved, 4, 0, 0, 0, 0),
        Err(VerifyError::RegOutOfBounds { pc: 0, .. })
    ));

    // CallLocal with arg1 >= num_registers.
    let bad_local = vec![
        RegInst::full(RegOp::CallLocal, 2, 0, 1, 2, 4),
        RegInst::op_a(RegOp::Return, 0),
    ]
    .into_boxed_slice();
    assert!(matches!(
        verify_with_counts(bad_local, 4, 0, 0, 0, 0),
        Err(VerifyError::RegOutOfBounds { pc: 0, .. })
    ));

    // CallGlobal with out-of-bounds global cache index.
    let bad_global_cache = vec![
        RegInst::full(RegOp::CallGlobal, 1, 0, 1, 0, 1),
        RegInst::op_a(RegOp::Return, 0),
    ]
    .into_boxed_slice();
    assert!(matches!(
        verify_with_counts(bad_global_cache, 4, 0, 0, 0, 1),
        Err(VerifyError::GlobalCacheOutOfBounds { pc: 0, .. })
    ));

    // CallLocal and CallGlobal accept CALL_CONTIGUOUS_ARGS_TAG (flags & 0x03 == 3)
    // with valid contiguous args `[c..c+argc)` where `c == a + 1`, `argc >= 3`,
    // reserved temp bits clear, and (for CallLocal) `callee_slot` disjoint from
    // `[a, c + argc)`.
    let ok_local_contig = vec![
        RegInst::full(RegOp::CallLocal, 3, 2, 0, 3, 3),
        RegInst::op_a(RegOp::Return, 2),
    ]
    .into_boxed_slice();
    assert!(verify_with_counts(ok_local_contig, 6, 0, 0, 0, 0).is_ok());

    let ok_global_contig = vec![
        RegInst::full(RegOp::CallGlobal, 3, 1, 2, 3, 0),
        RegInst::op_a(RegOp::Return, 1),
    ]
    .into_boxed_slice();
    assert!(verify_with_counts(ok_global_contig, 5, 0, 0, 0, 1).is_ok());

    // Reject CallLocal contiguous mode when callee_slot aliases `[a, c + argc)`.
    let bad_local_alias = vec![
        RegInst::full(RegOp::CallLocal, 3, 0, 1, 1, 3),
        RegInst::op_a(RegOp::Return, 0),
    ]
    .into_boxed_slice();
    assert!(verify_with_counts(bad_local_alias, 5, 0, 0, 0, 0).is_err());

    // Reject CallLocal contiguous mode with `argc < 3`, `c != a + 1`, temp bits set, or OOB args.
    let bad_local_argc_small = vec![
        RegInst::full(RegOp::CallLocal, 3, 1, 0, 2, 2),
        RegInst::op_a(RegOp::Return, 1),
    ]
    .into_boxed_slice();
    assert_eq!(
        verify_with_counts(bad_local_argc_small, 6, 0, 0, 0, 0).unwrap_err(),
        VerifyError::InvalidCallArgc {
            pc: 0,
            op: RegOp::CallLocal,
            argc: 3,
        }
    );

    let bad_local_c = vec![
        RegInst::full(RegOp::CallLocal, 3, 1, 0, 3, 3),
        RegInst::op_a(RegOp::Return, 1),
    ]
    .into_boxed_slice();
    assert!(verify_with_counts(bad_local_c, 8, 0, 0, 0, 0).is_err());

    let bad_local_temp_bits = vec![
        RegInst::full(RegOp::CallLocal, 0x03 | 0x08, 1, 0, 2, 3),
        RegInst::op_a(RegOp::Return, 1),
    ]
    .into_boxed_slice();
    assert!(verify_with_counts(bad_local_temp_bits, 8, 0, 0, 0, 0).is_err());

    let bad_local_oob = vec![
        RegInst::full(RegOp::CallLocal, 3, 1, 0, 2, 3),
        RegInst::op_a(RegOp::Return, 1),
    ]
    .into_boxed_slice();
    assert!(verify_with_counts(bad_local_oob, 4, 0, 0, 0, 0).is_err());

    // Reject CallGlobal contiguous mode with `argc < 3`, `b != a + 1`, OOB args, or OOB cache.
    let bad_global_argc_small = vec![
        RegInst::full(RegOp::CallGlobal, 3, 0, 1, 2, 0),
        RegInst::op_a(RegOp::Return, 0),
    ]
    .into_boxed_slice();
    assert_eq!(
        verify_with_counts(bad_global_argc_small, 6, 0, 0, 0, 1).unwrap_err(),
        VerifyError::InvalidCallArgc {
            pc: 0,
            op: RegOp::CallGlobal,
            argc: 3,
        }
    );

    let bad_global_oob = vec![
        RegInst::full(RegOp::CallGlobal, 3, 0, 1, 3, 0),
        RegInst::op_a(RegOp::Return, 0),
    ]
    .into_boxed_slice();
    assert!(verify_with_counts(bad_global_oob, 3, 0, 0, 0, 1).is_err());

    let bad_global_cache_contig = vec![
        RegInst::full(RegOp::CallGlobal, 3, 0, 1, 3, 1),
        RegInst::op_a(RegOp::Return, 0),
    ]
    .into_boxed_slice();
    assert!(matches!(
        verify_with_counts(bad_global_cache_contig, 6, 0, 0, 0, 1),
        Err(VerifyError::GlobalCacheOutOfBounds { pc: 0, .. })
    ));

    // New respects 0x40 discard flag, and rejects OOB dst when not discarded.
    let ok_new_discard = vec![
        RegInst::full(RegOp::New, 0x40, 99, 0, 0, 0),
        RegInst::op_a(RegOp::Return, 0),
    ]
    .into_boxed_slice();
    assert!(verify_with_counts(ok_new_discard, 4, 0, 0, 0, 0).is_ok());

    let bad_new_dst = vec![
        RegInst::full(RegOp::New, 0, 4, 0, 0, 0),
        RegInst::op_a(RegOp::Return, 0),
    ]
    .into_boxed_slice();
    assert_eq!(
        verify_with_counts(bad_new_dst, 4, 0, 0, 0, 0).unwrap_err(),
        VerifyError::RegOutOfBounds {
            pc: 0,
            reg: 4,
            num_registers: 4,
        }
    );

    // Every other frame-pushing op verifies dst == NO_REG || dst < num_registers.
    for op in [
        RegOp::CallDirectEval,
        RegOp::CallSpread,
        RegOp::CallDirectEvalSpread,
        RegOp::CallResolvedSpread,
        RegOp::NewSpread,
        RegOp::SuperCall,
        RegOp::SuperCallSpread,
    ] {
        let bad = vec![
            RegInst::full(op, 0, 4, 0, 0, 0),
            RegInst::op_a(RegOp::Return, 0),
        ]
        .into_boxed_slice();
        assert_eq!(
            verify_with_counts(bad, 4, 0, 0, 0, 0).unwrap_err(),
            VerifyError::RegOutOfBounds {
                pc: 0,
                reg: 4,
                num_registers: 4,
            },
            "expected OOB dst rejection for {op:?}"
        );
        let ok_no_reg = vec![
            RegInst::full(op, 0, crate::bytecode::reg_code::NO_REG, 0, 0, 0),
            RegInst::op_a(RegOp::Return, 0),
        ]
        .into_boxed_slice();
        assert!(
            verify_with_counts(ok_no_reg, 4, 0, 0, 0, 0).is_ok(),
            "NO_REG dst should be accepted for {op:?}"
        );
    }

    // CallLocal / CallGlobal with temp-arg flags validate register bounds.
    use crate::bytecode::reg_code::{FLAG_CALL_ARG0_TEMP, FLAG_CALL_ARG1_TEMP};
    let ok_temp_calls = vec![
        RegInst::full(
            RegOp::CallLocal,
            2 | FLAG_CALL_ARG0_TEMP | FLAG_CALL_ARG1_TEMP,
            1,
            0,
            2,
            3,
        ),
        RegInst::full(
            RegOp::CallGlobal,
            2 | FLAG_CALL_ARG0_TEMP | FLAG_CALL_ARG1_TEMP,
            1,
            2,
            3,
            0,
        ),
        RegInst::op_a(RegOp::Return, 0),
    ]
    .into_boxed_slice();
    assert!(verify_with_counts(ok_temp_calls, 4, 0, 0, 0, 1).is_ok());

    let bad_temp_global = vec![
        RegInst::full(
            RegOp::CallGlobal,
            2 | FLAG_CALL_ARG0_TEMP | FLAG_CALL_ARG1_TEMP,
            1,
            2,
            4,
            0,
        ),
        RegInst::op_a(RegOp::Return, 0),
    ]
    .into_boxed_slice();
    assert_eq!(
        verify_with_counts(bad_temp_global, 4, 0, 0, 0, 1).unwrap_err(),
        VerifyError::RegOutOfBounds {
            pc: 0,
            reg: 4,
            num_registers: 4,
        }
    );

    // CallResolvedGuardedMathUnary validates imm == 1 (base..base + 3) and
    // imm == 2 (base..base + 4, valid binary op code, no reserved flag bits).
    let ok_math = vec![
        RegInst::full(RegOp::CallResolvedGuardedMathUnary, 0, 0, 0, 0, 1),
        RegInst::full(RegOp::CallResolvedGuardedMathUnary, 0x40, 99, 1, 0, 1),
        RegInst::full(RegOp::CallResolvedGuardedMathUnary, 0, 0, 0, 0, 2),
        RegInst::full(RegOp::CallResolvedGuardedMathUnary, 0x40 | 4, 99, 0, 0, 2),
        RegInst::op_a(RegOp::Return, 0),
    ]
    .into_boxed_slice();
    assert!(verify_with_counts(ok_math, 4, 0, 0, 0, 0).is_ok());

    let bad_math_unary_window = vec![
        RegInst::full(RegOp::CallResolvedGuardedMathUnary, 0, 0, 2, 0, 1),
        RegInst::op_a(RegOp::Return, 0),
    ]
    .into_boxed_slice();
    assert_eq!(
        verify_with_counts(bad_math_unary_window, 4, 0, 0, 0, 0).unwrap_err(),
        VerifyError::RegOutOfBounds {
            pc: 0,
            reg: 4,
            num_registers: 4,
        }
    );

    let bad_math_bin_window = vec![
        RegInst::full(RegOp::CallResolvedGuardedMathUnary, 0, 0, 1, 0, 2),
        RegInst::op_a(RegOp::Return, 0),
    ]
    .into_boxed_slice();
    assert_eq!(
        verify_with_counts(bad_math_bin_window, 4, 0, 0, 0, 0).unwrap_err(),
        VerifyError::RegOutOfBounds {
            pc: 0,
            reg: 4,
            num_registers: 4,
        }
    );

    let bad_math_imm = vec![
        RegInst::full(RegOp::CallResolvedGuardedMathUnary, 0, 0, 0, 0, 3),
        RegInst::op_a(RegOp::Return, 0),
    ]
    .into_boxed_slice();
    assert_eq!(
        verify_with_counts(bad_math_imm, 4, 0, 0, 0, 0).unwrap_err(),
        VerifyError::InvalidCallArgc {
            pc: 0,
            op: RegOp::CallResolvedGuardedMathUnary,
            argc: 3,
        }
    );

    let bad_math_bin_op = vec![
        RegInst::full(RegOp::CallResolvedGuardedMathUnary, 5, 0, 0, 0, 2),
        RegInst::op_a(RegOp::Return, 0),
    ]
    .into_boxed_slice();
    assert_eq!(
        verify_with_counts(bad_math_bin_op, 4, 0, 0, 0, 0).unwrap_err(),
        VerifyError::InvalidCallFlags {
            pc: 0,
            op: RegOp::CallResolvedGuardedMathUnary,
            flags: 5,
        }
    );

    let bad_math_bin_reserved = vec![
        RegInst::full(RegOp::CallResolvedGuardedMathUnary, 0x08, 0, 0, 0, 2),
        RegInst::op_a(RegOp::Return, 0),
    ]
    .into_boxed_slice();
    assert_eq!(
        verify_with_counts(bad_math_bin_reserved, 4, 0, 0, 0, 0).unwrap_err(),
        VerifyError::InvalidCallFlags {
            pc: 0,
            op: RegOp::CallResolvedGuardedMathUnary,
            flags: 0x08,
        }
    );

    // P2 defense-in-depth: reject reserved flags, mismatched temp-arg flags for argc,
    // and CallLocal callee_slot aliasing a moved temp argument (or duplicate temp args).
    for bad_inst in [
        RegInst::full(RegOp::CallLocal, 0x04, 1, 0, 2, 3),
        RegInst::full(RegOp::CallLocal, 0x80, 1, 0, 2, 3),
        RegInst::full(RegOp::CallLocal, FLAG_CALL_ARG0_TEMP, 1, 0, 2, 3),
        RegInst::full(RegOp::CallLocal, 1 | FLAG_CALL_ARG1_TEMP, 1, 0, 2, 3),
        RegInst::full(RegOp::CallLocal, 1 | FLAG_CALL_ARG0_TEMP, 1, 2, 2, 3),
        RegInst::full(RegOp::CallLocal, 2 | FLAG_CALL_ARG1_TEMP, 1, 3, 2, 3),
        RegInst::full(
            RegOp::CallLocal,
            2 | FLAG_CALL_ARG0_TEMP | FLAG_CALL_ARG1_TEMP,
            1,
            0,
            2,
            2,
        ),
        RegInst::full(RegOp::CallGlobal, 0x20, 1, 2, 3, 0),
        RegInst::full(RegOp::CallGlobal, FLAG_CALL_ARG0_TEMP, 1, 2, 3, 0),
        RegInst::full(RegOp::CallGlobal, 1 | FLAG_CALL_ARG1_TEMP, 1, 2, 3, 0),
        RegInst::full(
            RegOp::CallGlobal,
            2 | FLAG_CALL_ARG0_TEMP | FLAG_CALL_ARG1_TEMP,
            1,
            2,
            2,
            0,
        ),
    ] {
        let stream = vec![bad_inst, RegInst::op_a(RegOp::Return, 0)].into_boxed_slice();
        assert_eq!(
            verify_with_counts(stream, 4, 0, 0, 0, 1).unwrap_err(),
            VerifyError::InvalidCallFlags {
                pc: 0,
                op: bad_inst.op,
                flags: bad_inst.flags,
            },
            "expected InvalidCallFlags for {bad_inst:?}"
        );
    }
}

#[test]
fn non_term_inst_followed_by_compound_string_store_miri() {
    // Direct AssignLocal after Add.
    let direct = verify_with_counts(
        vec![
            RegInst::op_abc(RegOp::Add, 2, 0, 1),
            RegInst::op_ab(RegOp::AssignLocal, 0, 2),
            RegInst::op_a(RegOp::Return, 0),
        ]
        .into_boxed_slice(),
        3,
        0,
        0,
        0,
        0,
    )
    .expect("direct store");
    let mut regs = vec![Value::undefined(); 3];
    let mut seen_direct = false;
    enter_segment_fn(&mut regs, &direct, 0, |code, _regs, _tables, pc| {
        let fetched = pc.fetch(
            #[cfg(debug_assertions)]
            code,
        );
        let inst = fetched.narrow::<{ RegOp::Add as u8 }>().as_non_term();
        seen_direct = inst.followed_by_compound_string_store();
        (0, SegmentTag::Miss, RegInst::new(RegOp::Unreachable))
    });
    assert!(seen_direct);

    // Dup + BindingBoundary chain before StoreGlobalSloppy.
    let chain = verify_with_counts(
        vec![
            RegInst::op_abc(RegOp::Add, 2, 0, 1),
            RegInst::op_ab(RegOp::Dup, 2, 2),
            RegInst::new(RegOp::BindingBoundary),
            RegInst::full(RegOp::StoreGlobalSloppy, 0, 2, 0, 0, 0),
            RegInst::op_a(RegOp::Return, 2),
        ]
        .into_boxed_slice(),
        3,
        0,
        0,
        0,
        1,
    )
    .expect("chain store");
    let mut seen_chain = false;
    enter_segment_fn(&mut regs, &chain, 0, |code, _regs, _tables, pc| {
        let fetched = pc.fetch(
            #[cfg(debug_assertions)]
            code,
        );
        let inst = fetched.narrow::<{ RegOp::Add as u8 }>().as_non_term();
        seen_chain = inst.followed_by_compound_string_store();
        (0, SegmentTag::Miss, RegInst::new(RegOp::Unreachable))
    });
    assert!(seen_chain);

    // Dup + BindingBoundary followed by Return terminator (must NOT step past Return).
    let term = verify_with_counts(
        vec![
            RegInst::op_abc(RegOp::Add, 2, 0, 1),
            RegInst::op_ab(RegOp::Dup, 2, 2),
            RegInst::new(RegOp::BindingBoundary),
            RegInst::op_a(RegOp::Return, 2),
        ]
        .into_boxed_slice(),
        3,
        0,
        0,
        0,
        0,
    )
    .expect("term");
    let mut seen_term = true;
    enter_segment_fn(&mut regs, &term, 0, |code, _regs, _tables, pc| {
        let fetched = pc.fetch(
            #[cfg(debug_assertions)]
            code,
        );
        let inst = fetched.narrow::<{ RegOp::Add as u8 }>().as_non_term();
        seen_term = inst.followed_by_compound_string_store();
        (0, SegmentTag::Miss, RegInst::new(RegOp::Unreachable))
    });
    assert!(!seen_term);
}

#[test]
fn verify_fused_global_math_bounds() {
    use crate::bytecode::reg_code::{
        FLAG_FUSED_MATH_ARG0_CONST, FLAG_FUSED_MATH_ARG1_CONST, FUSED_GLOBAL_MATH_BIT,
        FUSED_GLOBAL_MATH_OP_SHIFT, FusedMathOp,
    };
    let caches: Rc<[GlobalBindingCache]> = vec![GlobalBindingCache::new("Math", &[], false)].into();
    let consts: Rc<[Value]> = Rc::from([Value::number(-0.5), Value::number(2.0)]);

    // Valid unary and binary fused global Math instructions pass; bad op/const/flags fail.
    let sin_imm = FUSED_GLOBAL_MATH_BIT | ((FusedMathOp::Sin as u32) << FUSED_GLOBAL_MATH_OP_SHIFT);
    let pow_imm = FUSED_GLOBAL_MATH_BIT | ((FusedMathOp::Pow as u32) << FUSED_GLOBAL_MATH_OP_SHIFT);
    assert!(
        VerifiedInsts::verify(
            vec![
                RegInst::full(RegOp::CallResolvedGuardedMathUnary, 0, 2, 0, 0, sin_imm),
                RegInst::full(
                    RegOp::CallResolvedGuardedMathUnary,
                    FLAG_FUSED_MATH_ARG1_CONST,
                    2,
                    0,
                    0,
                    pow_imm,
                ),
                RegInst::full(
                    RegOp::CallResolvedGuardedMathUnary,
                    FLAG_FUSED_MATH_ARG0_CONST | 0x40,
                    99,
                    1,
                    0,
                    sin_imm,
                ),
                RegInst::op_a(RegOp::Return, 2),
            ]
            .into_boxed_slice(),
            4,
            Rc::clone(&consts),
            Rc::from([]),
            Rc::from([]),
            Rc::clone(&caches),
        )
        .is_ok()
    );

    let bad_op_imm = FUSED_GLOBAL_MATH_BIT | (99_u32 << FUSED_GLOBAL_MATH_OP_SHIFT);
    assert!(matches!(
        VerifiedInsts::verify(
            vec![
                RegInst::full(RegOp::CallResolvedGuardedMathUnary, 0, 2, 0, 0, bad_op_imm),
                RegInst::op_a(RegOp::Return, 2),
            ]
            .into_boxed_slice(),
            4,
            Rc::clone(&consts),
            Rc::from([]),
            Rc::from([]),
            Rc::clone(&caches),
        ),
        Err(VerifyError::InvalidCallFlags {
            pc: 0,
            op: RegOp::CallResolvedGuardedMathUnary,
            ..
        })
    ));

    assert!(matches!(
        VerifiedInsts::verify(
            vec![
                RegInst::full(
                    RegOp::CallResolvedGuardedMathUnary,
                    FLAG_FUSED_MATH_ARG0_CONST,
                    2,
                    5,
                    0,
                    sin_imm,
                ),
                RegInst::op_a(RegOp::Return, 2),
            ]
            .into_boxed_slice(),
            4,
            Rc::clone(&consts),
            Rc::from([]),
            Rc::from([]),
            Rc::clone(&caches),
        ),
        Err(VerifyError::ConstOutOfBounds {
            pc: 0,
            index: 5,
            ..
        })
    ));
}
