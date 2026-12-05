//! Verification, soundness, Miri Tree Borrows, and randomized fuzzer tests for
//! [`super::verified_code`]. Zero `unsafe` in this test module.

use qjs_parser::parse_script;

use super::compile_script;
use super::global_binding_cache::GlobalBindingCache;
use super::ir::PropertyNameId;
use super::named_property_cache::NamedPropertyCache;
use super::reg_code::{
    FLAG_BIN_ASSIGN_DST, FLAG_BIN_LHS_LOCAL, FLAG_BIN_RHS_LOCAL, FLAG_SET_DISCARD,
    FLAG_SET_NAMED_OBJ_THIS, FLAG_SRC_LOCAL, FLAG_UPDATE_PRODUCE_VALUE, NO_REG, NamedGetSite,
    NamedSetSite, RegInst, RegOp, TryHandlerDef,
};
use super::verified_code::{
    FetchStep, ReceiverOperand, TableLengths, VerifiedCode, VerifiedOp, VerifyErrorKind,
    with_verified_frame,
};
use crate::Value;

fn base_tables() -> TableLengths {
    TableLengths {
        num_constants: 2,
        num_strings: 2,
        num_global_caches: 2,
        num_append_strings: 1,
        num_append_globals: 1,
        num_with_sites: 1,
        num_named_get_sites: 2,
        num_named_set_sites: 2,
        num_arrays: 1,
        num_const_arrays: 1,
        num_templates: 1,
        num_regexps: 1,
        num_object_shapes: 1,
        num_enum_caches: 1,
        num_object_rests: 1,
        num_functions: 1,
        num_classes: 1,
        num_iter_scopes: 1,
        num_try_handlers: 0,
    }
}

fn dummy_named_get_sites(n: usize) -> Vec<NamedGetSite> {
    (0..n)
        .map(|i| {
            NamedGetSite::new(
                std::rc::Rc::from(format!("p{i}")),
                PropertyNameId::UNASSIGNED,
                NamedPropertyCache::default(),
            )
        })
        .collect()
}

fn dummy_named_set_sites(n: usize) -> Vec<NamedSetSite> {
    (0..n)
        .map(|i| NamedSetSite {
            key: std::rc::Rc::from(format!("s{i}")),
            name: PropertyNameId::UNASSIGNED,
            cache: None,
        })
        .collect()
}

fn dummy_global_caches(n: usize) -> Vec<GlobalBindingCache> {
    (0..n)
        .map(|i| GlobalBindingCache::new(&format!("g{i}"), &[], false))
        .collect()
}

/// Exercises every decoded branded operand of `verified` through `with_verified_frame`,
/// proving every `VerifiedCode::verify`-accepted instruction accesses only in-bounds
/// registers, constants, sites, caches, and PCs without tripping any `debug_assert!`.
fn exercise_verified_code(
    verified: &VerifiedCode,
    constants: &[Value],
    get_sites: &[NamedGetSite],
    set_sites: &[NamedSetSite],
    global_caches: &[GlobalBindingCache],
) {
    let mut regs = vec![Value::Number(1.0); usize::from(verified.num_registers())];
    let orig_len = verified.orig_len();
    if orig_len == 0 {
        assert!(
            with_verified_frame(
                &mut regs,
                constants,
                verified,
                get_sites,
                set_sites,
                global_caches,
                0,
                |_, _, _| (),
            )
            .is_none()
        );
        return;
    }
    // Step straight through every instruction from pc=0 until the trailing sentinel.
    let visited = with_verified_frame(
        &mut regs,
        constants,
        verified,
        get_sites,
        set_sites,
        global_caches,
        0,
        |mut regs, mut cursor, tables| {
            let mut count = 0usize;
            loop {
                let op = match cursor.fetch() {
                    FetchStep::Inst(next, op) => {
                        cursor = next;
                        op
                    }
                    FetchStep::Terminal(exit_pc, inst) => {
                        assert_eq!(inst.op, RegOp::Unreachable);
                        assert!(exit_pc <= orig_len + 1);
                        break count;
                    }
                };
                count += 1;
                match op {
                    VerifiedOp::LoadConst { dst, constant } => {
                        let c = tables.constant(constant).clone();
                        *regs.get_mut(dst) = c;
                    }
                    VerifiedOp::Dup { dst, src } => {
                        regs.copy_slot_fast(dst, src);
                    }
                    VerifiedOp::ClearReg { reg } | VerifiedOp::ClearLocal { slot: reg } => {
                        *regs.get_mut(reg) = Value::Undefined;
                    }
                    VerifiedOp::LoadLocal { dst, slot }
                    | VerifiedOp::StoreLocal {
                        slot: dst,
                        src: slot,
                        ..
                    }
                    | VerifiedOp::AssignLocal {
                        slot: dst,
                        src: slot,
                        ..
                    }
                    | VerifiedOp::Unary { dst, src: slot, .. }
                    | VerifiedOp::ToPropertyKeyForAccess { dst, src: slot, .. }
                    | VerifiedOp::ToNumeric { dst, src: slot }
                    | VerifiedOp::Update { dst, src: slot, .. } => {
                        let _ = regs.get(slot);
                        *regs.get_mut(dst) = Value::Number(2.0);
                    }
                    VerifiedOp::StoreConstLocal { slot, constant, .. } => {
                        let _ = tables.constant(constant);
                        *regs.get_mut(slot) = Value::Number(3.0);
                    }
                    VerifiedOp::LoadThis { dst } => {
                        *regs.get_mut(dst) = Value::Undefined;
                    }
                    VerifiedOp::GetPropNamed {
                        dst,
                        receiver,
                        site,
                        ..
                    } => {
                        let _ = tables.named_get_site(site);
                        let src = match receiver {
                            ReceiverOperand::Temp(r) | ReceiverOperand::Local(r) => r,
                        };
                        if let Some((s, d)) = regs.get_src_dst_mut(src, dst) {
                            let _ = s;
                            *d = Value::Undefined;
                        } else {
                            *regs.get_mut(dst) = Value::Undefined;
                        }
                    }
                    VerifiedOp::GetThisPropNamed { dst, site, .. }
                    | VerifiedOp::GetThisMethodNamed { dst, site } => {
                        let _ = tables.named_get_site(site);
                        *regs.get_mut(dst) = Value::Undefined;
                    }
                    VerifiedOp::GetMethodNamed { site, .. } => {
                        let _ = tables.named_get_site(site);
                    }
                    VerifiedOp::SetPropNamed { site, .. } => {
                        let _ = tables.named_set_site(site);
                    }
                    VerifiedOp::GetProp { dst, obj, key, .. } => {
                        let _ = (regs.get(obj), regs.get(key));
                        *regs.get_mut(dst) = Value::Undefined;
                    }
                    VerifiedOp::SetProp { obj, key, val, .. } => {
                        let _ = (regs.get(obj), regs.get(key), regs.get(val));
                    }
                    VerifiedOp::Call { callee, .. } | VerifiedOp::CallResolved { callee, .. } => {
                        let _ = regs.get(callee);
                    }
                    VerifiedOp::UpdateLocal { slot, dst, .. } => {
                        let _ = regs.get_mut(slot);
                        if let Some(d) = dst {
                            *regs.get_mut(d) = Value::Number(4.0);
                        }
                    }
                    VerifiedOp::Add { dst, lhs, rhs, .. }
                    | VerifiedOp::Sub { dst, lhs, rhs, .. }
                    | VerifiedOp::Mul { dst, lhs, rhs, .. }
                    | VerifiedOp::Binary { dst, lhs, rhs, .. } => {
                        let _ = (regs.get(lhs), regs.get(rhs));
                        *regs.get_mut(dst) = Value::Number(5.0);
                    }
                    VerifiedOp::AddConst {
                        dst, lhs, constant, ..
                    }
                    | VerifiedOp::StrictEqConst {
                        dst, lhs, constant, ..
                    }
                    | VerifiedOp::BinaryConst {
                        dst, lhs, constant, ..
                    } => {
                        let _ = (regs.get(lhs), tables.constant(constant));
                        *regs.get_mut(dst) = Value::Number(6.0);
                    }
                    VerifiedOp::CmpLtJumpFalse {
                        dst,
                        lhs,
                        rhs,
                        target,
                        ..
                    }
                    | VerifiedOp::CompareJumpFalse {
                        dst,
                        lhs,
                        rhs,
                        target,
                        ..
                    } => {
                        let _ = (regs.get(lhs), regs.get(rhs));
                        *regs.get_mut(dst) = Value::Boolean(false);
                        let _ = target.index();
                    }
                    VerifiedOp::CmpConstStrictEqJumpFalse {
                        dst,
                        lhs,
                        constant,
                        target,
                        ..
                    }
                    | VerifiedOp::CompareConstJumpFalse {
                        dst,
                        lhs,
                        constant,
                        target,
                        ..
                    } => {
                        let _ = (regs.get(lhs), tables.constant(constant));
                        *regs.get_mut(dst) = Value::Boolean(false);
                        let _ = target.index();
                    }
                    VerifiedOp::CompareGlobalConstJumpFalse {
                        dst,
                        cache,
                        constant,
                        target,
                        ..
                    } => {
                        let _ = (tables.global_cache(cache), tables.constant(constant));
                        *regs.get_mut(dst) = Value::Boolean(false);
                        let _ = target.index();
                    }
                    VerifiedOp::Jump { target } => {
                        let _ = target.index();
                    }
                    VerifiedOp::JumpIfFalse { cond, target, .. }
                    | VerifiedOp::JumpIfTrue { cond, target, .. }
                    | VerifiedOp::JumpIfNotNullish { cond, target, .. } => {
                        let _ = (regs.get(cond), target.index());
                    }
                    VerifiedOp::RequireObjectCoercible { val, .. }
                    | VerifiedOp::RequireCallable { val } => {
                        let _ = regs.get(val);
                    }
                    VerifiedOp::BindingBoundary { .. }
                    | VerifiedOp::GlobalOp(_)
                    | VerifiedOp::GetPropIndex { .. }
                    | VerifiedOp::SetPropIndex { .. }
                    | VerifiedOp::CallResolvedGuardedMathUnary { .. }
                    | VerifiedOp::CallLocalOrGlobalOrNew
                    | VerifiedOp::InlineGeneral(_)
                    | VerifiedOp::Return
                    | VerifiedOp::Slow => {}
                }
                if count > orig_len + 1 {
                    panic!("exceeded linear sweep length");
                }
            }
        },
    )
    .expect("non-empty verified code enters frame");
    assert!(visited <= orig_len);
}

#[test]
fn valid_bytecode_and_trailing_sentinel_step_cleanly() {
    let tables = base_tables();
    // Non-terminal stream (no Return/Throw) plus a jump targeting `orig_len` (index 3).
    let insts = vec![
        RegInst::op_a_imm(RegOp::LoadConst, 2, 0),
        RegInst::op_ab(RegOp::Dup, 3, 2),
        RegInst::op_imm(RegOp::Jump, 3),
    ];
    let verified = VerifiedCode::verify(insts, 2, 4, tables, &[]).expect("valid stream");
    assert_eq!(verified.orig_len(), 3);

    let constants = [Value::Number(42.0), Value::Boolean(true)];
    let get_sites = dummy_named_get_sites(2);
    let set_sites = dummy_named_set_sites(2);
    let global_caches = dummy_global_caches(2);
    let mut regs = vec![Value::Undefined; 4];

    // Follow the Jump(3) -> lands on trailing Unreachable sentinel at index 3 cleanly.
    let (exit_pc, terminal_op) = with_verified_frame(
        &mut regs,
        &constants,
        &verified,
        &get_sites,
        &set_sites,
        &global_caches,
        0,
        |mut regs, mut cursor, tables| loop {
            match cursor.fetch() {
                FetchStep::Inst(next, op) => {
                    cursor = next;
                    match op {
                        VerifiedOp::LoadConst { dst, constant } => {
                            *regs.get_mut(dst) = tables.constant(constant).clone();
                        }
                        VerifiedOp::Dup { dst, src } => regs.copy_slot_fast(dst, src),
                        VerifiedOp::Jump { target } => cursor.jump(target),
                        _ => unreachable!(),
                    }
                }
                FetchStep::Terminal(exit_pc, inst) => break (exit_pc, inst.op),
            }
        },
    )
    .expect("entered frame");

    assert_eq!(exit_pc, 4);
    assert_eq!(terminal_op, RegOp::Unreachable);
    assert_eq!(regs[2], Value::Number(42.0));
    assert_eq!(regs[3], Value::Number(42.0));
}

#[test]
fn adversarial_malformed_reg_insts_are_rejected_in_debug_and_release() {
    let tables = base_tables();

    // 1. Invalid register counts (num_locals > num_registers, or num_registers == NO_REG).
    assert_eq!(
        VerifiedCode::verify(vec![RegInst::new(RegOp::ExitWith)], 5, 4, tables, &[])
            .unwrap_err()
            .kind,
        VerifyErrorKind::InvalidRegisterCounts
    );
    assert_eq!(
        VerifiedCode::verify(vec![RegInst::new(RegOp::ExitWith)], 0, NO_REG, tables, &[])
            .unwrap_err()
            .kind,
        VerifyErrorKind::InvalidRegisterCounts
    );

    // 2. Out-of-range a, b, c.
    assert_eq!(
        VerifiedCode::verify(vec![RegInst::op_a(RegOp::ClearReg, 4)], 2, 4, tables, &[])
            .unwrap_err()
            .kind,
        VerifyErrorKind::RegOutOfBounds
    );
    assert_eq!(
        VerifiedCode::verify(vec![RegInst::op_ab(RegOp::Dup, 1, 4)], 2, 4, tables, &[])
            .unwrap_err()
            .kind,
        VerifyErrorKind::RegOutOfBounds
    );
    assert_eq!(
        VerifiedCode::verify(
            vec![RegInst::full(RegOp::Binary, 0, 2, 2, 4, 0)],
            2,
            4,
            tables,
            &[]
        )
        .unwrap_err()
        .kind,
        VerifyErrorKind::RegOutOfBounds
    );
    assert_eq!(
        VerifiedCode::verify(
            vec![RegInst::op_ab(RegOp::LoadLocal, 2, 2)],
            2,
            4,
            tables,
            &[]
        )
        .unwrap_err()
        .kind,
        VerifyErrorKind::LocalOutOfBounds
    );

    // 3. Bad constant / site / global cache / jump indices.
    assert_eq!(
        VerifiedCode::verify(
            vec![RegInst::op_a_imm(RegOp::LoadConst, 2, 2)],
            2,
            4,
            tables,
            &[]
        )
        .unwrap_err()
        .kind,
        VerifyErrorKind::ConstOutOfBounds
    );
    assert_eq!(
        VerifiedCode::verify(
            vec![RegInst::op_a_imm(RegOp::GetThisPropNamed, 2, 2)],
            2,
            4,
            tables,
            &[]
        )
        .unwrap_err()
        .kind,
        VerifyErrorKind::SiteOutOfBounds
    );
    assert_eq!(
        VerifiedCode::verify(
            vec![RegInst::full(RegOp::SetPropNamed, 0, 2, 2, 3, 2)],
            2,
            4,
            tables,
            &[]
        )
        .unwrap_err()
        .kind,
        VerifyErrorKind::SiteOutOfBounds
    );
    assert_eq!(
        VerifiedCode::verify(
            vec![RegInst::op_a_imm(RegOp::LoadGlobal, 2, 2)],
            2,
            4,
            tables,
            &[]
        )
        .unwrap_err()
        .kind,
        VerifyErrorKind::GlobalCacheOutOfBounds
    );
    assert_eq!(
        VerifiedCode::verify(vec![RegInst::op_imm(RegOp::Jump, 2)], 2, 4, tables, &[])
            .unwrap_err()
            .kind,
        VerifyErrorKind::JumpOutOfBounds
    );

    // 4. Call / CallResolved `b + argc` overflow (both > num_registers and u32::MAX wrap).
    assert_eq!(
        VerifiedCode::verify(
            vec![RegInst::op_ab_imm(RegOp::Call, 2, 2, 2)],
            2,
            4,
            tables,
            &[]
        )
        .unwrap_err()
        .kind,
        VerifyErrorKind::RangeOverflow
    );
    assert_eq!(
        VerifiedCode::verify(
            vec![RegInst::op_ab_imm(RegOp::Call, 2, 2, u32::MAX)],
            2,
            4,
            tables,
            &[]
        )
        .unwrap_err()
        .kind,
        VerifyErrorKind::RangeOverflow
    );
    assert_eq!(
        VerifiedCode::verify(
            vec![RegInst::op_ab_imm(RegOp::CallResolved, 2, 3, 0)],
            2,
            4,
            tables,
            &[]
        )
        .unwrap_err()
        .kind,
        VerifyErrorKind::RangeOverflow
    );

    // 5. NO_REG misuse across conditional-operand ops.
    assert_eq!(
        VerifiedCode::verify(
            vec![RegInst::full(RegOp::GetPropNamed, 0, 2, 1, 1, 0)],
            2,
            4,
            tables,
            &[]
        )
        .unwrap_err()
        .kind,
        VerifyErrorKind::InvalidNoReg
    );
    assert_eq!(
        VerifiedCode::verify(
            vec![RegInst::full(RegOp::GetPropNamed, 0, 2, NO_REG, 2, 0)],
            2,
            4,
            tables,
            &[]
        )
        .unwrap_err()
        .kind,
        VerifyErrorKind::LocalOutOfBounds
    );
    assert_eq!(
        VerifiedCode::verify(
            vec![RegInst::full(RegOp::UpdateLocal, 0, 0, 2, 0, 0)],
            2,
            4,
            tables,
            &[]
        )
        .unwrap_err()
        .kind,
        VerifyErrorKind::InvalidNoReg
    );
    assert_eq!(
        VerifiedCode::verify(
            vec![RegInst::full(
                RegOp::UpdateLocal,
                FLAG_UPDATE_PRODUCE_VALUE,
                0,
                NO_REG,
                0,
                0
            )],
            2,
            4,
            tables,
            &[]
        )
        .unwrap_err()
        .kind,
        VerifyErrorKind::RegOutOfBounds
    );
    assert_eq!(
        VerifiedCode::verify(
            vec![RegInst::full(
                RegOp::SetPropNamed,
                FLAG_SET_NAMED_OBJ_THIS | FLAG_SET_DISCARD,
                NO_REG,
                0,
                2,
                0
            )],
            2,
            4,
            tables,
            &[]
        )
        .unwrap_err()
        .kind,
        VerifyErrorKind::InvalidNoReg
    );
    assert_eq!(
        VerifiedCode::verify(
            vec![RegInst::full(RegOp::GetMethodNamed, 0, 3, NO_REG, 0, 0)],
            2,
            4,
            tables,
            &[]
        )
        .unwrap_err()
        .kind,
        VerifyErrorKind::RangeOverflow
    );

    // 6. TryHandler target out of bounds.
    let mut t_try = tables;
    t_try.num_try_handlers = 1;
    let bad_handler = TryHandlerDef {
        catch: Some(5),
        finally: None,
        end: 1,
        catch_scope: None,
        cleanup_slots: Box::new([]),
    };
    assert_eq!(
        VerifiedCode::verify(
            vec![RegInst::op_a_imm(RegOp::EnterTry, 2, 0)],
            2,
            4,
            t_try,
            &[bad_handler]
        )
        .unwrap_err()
        .kind,
        VerifyErrorKind::TryHandlerOutOfBounds
    );
}

#[test]
fn disjoint_borrows_and_aliasing_guard_under_tree_borrows() {
    let tables = base_tables();
    // Three Dup instructions encoding (a < b), (a > b), and (a == b).
    let insts = vec![
        RegInst::op_ab(RegOp::Dup, 0, 3),
        RegInst::op_ab(RegOp::Dup, 3, 0),
        RegInst::op_ab(RegOp::Dup, 2, 2),
    ];
    let verified = VerifiedCode::verify(insts, 2, 4, tables, &[]).expect("valid");
    let constants = [Value::Undefined, Value::Undefined];
    let get_sites = dummy_named_get_sites(2);
    let set_sites = dummy_named_set_sites(2);
    let global_caches = dummy_global_caches(2);
    let mut regs = vec![
        Value::Number(10.0),
        Value::Number(20.0),
        Value::Number(30.0),
        Value::Number(40.0),
    ];

    with_verified_frame(
        &mut regs,
        &constants,
        &verified,
        &get_sites,
        &set_sites,
        &global_caches,
        0,
        |mut regs, mut cursor, _| {
            // a < b
            let FetchStep::Inst(next, VerifiedOp::Dup { dst, src }) = cursor.fetch() else {
                panic!("expected Dup");
            };
            cursor = next;
            let (ra, rb) = regs.reg_pair_mut(dst, src).expect("disjoint a < b");
            std::mem::swap(ra, rb);
            let (s_ref, d_mut) = regs.get_src_dst_mut(src, dst).expect("disjoint src/dst");
            assert_eq!(*s_ref, Value::Number(10.0));
            *d_mut = Value::Number(41.0);

            // a > b
            let FetchStep::Inst(next, VerifiedOp::Dup { dst, src }) = cursor.fetch() else {
                panic!("expected Dup");
            };
            cursor = next;
            let (ra, rb) = regs.reg_pair_mut(dst, src).expect("disjoint a > b");
            std::mem::swap(ra, rb);
            let (s_ref, d_mut) = regs.get_src_dst_mut(src, dst).expect("disjoint src/dst");
            assert_eq!(*s_ref, Value::Number(10.0));
            *d_mut = Value::Number(42.0);

            // a == b must return None (never UB!)
            let FetchStep::Inst(_, VerifiedOp::Dup { dst, src }) = cursor.fetch() else {
                panic!("expected Dup");
            };
            assert!(regs.reg_pair_mut(dst, src).is_none());
            assert!(regs.get_src_dst_mut(src, dst).is_none());
        },
    )
    .expect("entered");
    assert_eq!(regs[0], Value::Number(10.0));
    assert_eq!(regs[3], Value::Number(42.0));
}

#[test]
fn reenter_verified_frame_after_register_storage_reallocation_and_suspend_resume() {
    let tables = base_tables();
    let insts = vec![
        RegInst::op_a_imm(RegOp::LoadConst, 0, 0),
        RegInst::op_a_imm(RegOp::LoadConst, 1, 1),
        RegInst::op_ab(RegOp::Dup, 2, 0),
    ];
    let verified = VerifiedCode::verify(insts, 2, 4, tables, &[]).expect("valid");
    let constants = [Value::Number(7.0), Value::Number(9.0)];
    let get_sites = dummy_named_get_sites(2);
    let set_sites = dummy_named_set_sites(2);
    let global_caches = dummy_global_caches(2);

    // Start with a tight Vec<Value> (capacity 4) so growing it forces reallocation.
    let mut storage: Vec<Value> = Vec::with_capacity(4);
    storage.resize(4, Value::Undefined);
    let ptr_before = storage.as_ptr();

    // Segment 1: execute instruction 0, then suspend at pc = 1 (ending branded scope!).
    let saved_pc = with_verified_frame(
        &mut storage[0..4],
        &constants,
        &verified,
        &get_sites,
        &set_sites,
        &global_caches,
        0,
        |mut regs, cursor, tables| {
            let FetchStep::Inst(cursor, VerifiedOp::LoadConst { dst, constant }) = cursor.fetch()
            else {
                panic!("expected LoadConst");
            };
            *regs.get_mut(dst) = tables.constant(constant).clone();
            cursor.pc()
        },
    )
    .expect("segment 1");
    assert_eq!(saved_pc, 1);

    // Branded frame is now DEAD. Simulate a nested call growing `FrameStorage::registers`,
    // forcing the backing Vec to reallocate to a new heap buffer.
    storage.resize(1024, Value::Undefined);
    let ptr_after = storage.as_ptr();
    assert_ne!(
        ptr_before, ptr_after,
        "simulated storage growth must move backing buffer"
    );

    // Segment 2: re-enter `with_verified_frame` on the moved storage at `saved_pc = 1`.
    let final_pc = with_verified_frame(
        &mut storage[0..4],
        &constants,
        &verified,
        &get_sites,
        &set_sites,
        &global_caches,
        saved_pc,
        |mut regs, mut cursor, tables| {
            let FetchStep::Inst(next, VerifiedOp::LoadConst { dst, constant }) = cursor.fetch()
            else {
                panic!("expected LoadConst");
            };
            cursor = next;
            *regs.get_mut(dst) = tables.constant(constant).clone();
            let FetchStep::Inst(next, VerifiedOp::Dup { dst, src }) = cursor.fetch() else {
                panic!("expected Dup");
            };
            cursor = next;
            regs.copy_slot_fast(dst, src);
            cursor.pc()
        },
    )
    .expect("segment 2");
    assert_eq!(final_pc, 3);
    assert_eq!(storage[0], Value::Number(7.0));
    assert_eq!(storage[1], Value::Number(9.0));
    assert_eq!(storage[2], Value::Number(7.0));

    // Re-entering at `pc == orig_len` must be rejected cleanly with `None`.
    assert!(
        with_verified_frame(
            &mut storage[0..4],
            &constants,
            &verified,
            &get_sites,
            &set_sites,
            &global_caches,
            final_pc,
            |_, _, _| (),
        )
        .is_none()
    );
}

#[test]
fn end_to_end_eval_through_verified_code_under_miri() {
    let result = crate::eval(
        "function fib(n) {
            let a = 0, b = 1;
            for (let i = 0; i < n; i++) {
                const t = a + b;
                a = b;
                b = t;
            }
            return a;
         }
         function* gen(x) {
            yield x + 1;
            yield x + 2;
         }
         const obj = { v: 10 };
         const arr = [1, 2, 3];
         arr[1] = obj.v + fib(7);
         const g = gen(arr[1]);
         let caught = 0;
         try {
            eval('throw 5');
         } catch (e) {
            caught = e;
         } finally {
            caught += 1;
         }
         g.next().value + g.next().value + caught;",
    )
    .expect("eval succeeds");
    // fib(7) = 13, arr[1] = 23, gen yields 24 + 25 = 49, caught = 6 => 55.
    assert_eq!(result, Value::Number(55.0));
}

#[test]
fn randomized_verifier_mutation_fuzzer() {
    // Compile a rich JS seed program covering loops, globals, properties, calls,
    // arrays, closures, try/catch, and specialized arithmetic ops.
    let src = "
        var g = 1;
        function f(a, b, o) {
            let s = 0;
            for (let i = 0; i < a; i++) {
                s = s + i * b + o.x;
                if (s === 10) s += 1;
            }
            return s + g;
        }
        f(3, 2, { x: 1 });
    ";
    let script = parse_script(src).expect("parse");
    let compiled = compile_script(&script).expect("compile");
    let fn_bc = &compiled.reg_code.functions[0].bytecode;
    let base_insts = fn_bc.reg_code.insts().to_vec();
    let num_locals = fn_bc.reg_code.num_locals();
    let num_registers = fn_bc.reg_code.num_registers();
    let tables = TableLengths {
        num_constants: fn_bc.constants.len(),
        num_strings: fn_bc.reg_code.strings.len(),
        num_global_caches: fn_bc.reg_code.global_caches.len(),
        num_append_strings: fn_bc.reg_code.append_strings.len(),
        num_append_globals: fn_bc.reg_code.append_globals.len(),
        num_with_sites: fn_bc.reg_code.with_sites.len(),
        num_named_get_sites: fn_bc.reg_code.named_get_sites.len(),
        num_named_set_sites: fn_bc.reg_code.named_set_sites.len(),
        num_arrays: fn_bc.reg_code.arrays.len(),
        num_const_arrays: fn_bc.reg_code.const_arrays.len(),
        num_templates: fn_bc.reg_code.templates.len(),
        num_regexps: fn_bc.reg_code.regexps.len(),
        num_object_shapes: fn_bc.reg_code.object_shapes.len(),
        num_enum_caches: fn_bc.reg_code.enum_caches.len(),
        num_object_rests: fn_bc.reg_code.object_rests.len(),
        num_functions: fn_bc.reg_code.functions.len(),
        num_classes: fn_bc.reg_code.classes.len(),
        num_iter_scopes: fn_bc.reg_code.iter_scopes.len(),
        num_try_handlers: fn_bc.reg_code.try_handlers.len(),
    };

    // Deterministic xorshift64* PRNG.
    let mut rng: u64 = 0x5EED_8100_C0DE_CAFE;
    let mut next_u64 = || -> u64 {
        rng ^= rng >> 12;
        rng ^= rng << 25;
        rng ^= rng >> 27;
        rng.wrapping_mul(0x2545_F491_4F6C_DD1D)
    };

    let interesting_u16 = [
        0u16,
        1,
        num_locals.saturating_sub(1),
        num_locals,
        num_registers.saturating_sub(1),
        num_registers,
        num_registers.saturating_add(1),
        127,
        128,
        NO_REG,
    ];
    let interesting_u32 = [
        0u32,
        1,
        base_insts.len() as u32,
        (base_insts.len() + 1) as u32,
        fn_bc.constants.len() as u32,
        u32::from(NO_REG),
        u32::MAX,
    ];
    let interesting_flags = [
        0u8,
        FLAG_SRC_LOCAL,
        FLAG_BIN_LHS_LOCAL,
        FLAG_BIN_RHS_LOCAL,
        FLAG_BIN_ASSIGN_DST,
        FLAG_SET_DISCARD,
        FLAG_SET_NAMED_OBJ_THIS,
        0x40,
        0xff,
    ];

    let seeds: usize = if cfg!(miri) { 250 } else { 20_000 };
    let mut accepted = 0usize;
    let mut rejected = 0usize;

    for _ in 0..seeds {
        let mut mutated = base_insts.clone();
        let edits = 1 + (next_u64() as usize % 3);
        for _ in 0..edits {
            let idx = next_u64() as usize % mutated.len();
            let field = next_u64() % 6;
            match field {
                0 => {
                    mutated[idx].a = interesting_u16[next_u64() as usize % interesting_u16.len()];
                }
                1 => {
                    mutated[idx].b = interesting_u16[next_u64() as usize % interesting_u16.len()];
                }
                2 => {
                    mutated[idx].c = interesting_u16[next_u64() as usize % interesting_u16.len()];
                }
                3 => {
                    mutated[idx].imm = interesting_u32[next_u64() as usize % interesting_u32.len()];
                }
                4 => {
                    mutated[idx].flags =
                        interesting_flags[next_u64() as usize % interesting_flags.len()];
                }
                _ => {
                    // Swap op with another instruction's op from the same function.
                    let other = next_u64() as usize % mutated.len();
                    mutated[idx].op = base_insts[other].op;
                }
            }
        }
        match VerifiedCode::verify(
            mutated,
            num_locals,
            num_registers,
            tables,
            &fn_bc.reg_code.try_handlers,
        ) {
            Ok(verified) => {
                accepted += 1;
                exercise_verified_code(
                    &verified,
                    &fn_bc.constants,
                    &fn_bc.reg_code.named_get_sites,
                    &fn_bc.reg_code.named_set_sites,
                    &fn_bc.reg_code.global_caches,
                );
            }
            Err(_) => {
                rejected += 1;
            }
        }
    }
    assert!(
        accepted > 0 && rejected > 0,
        "fuzzer must exercise both accept ({accepted}) and reject ({rejected}) paths"
    );
}
