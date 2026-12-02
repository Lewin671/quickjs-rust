//! Worklist abstract-interpretation stack verifier and register bytecode lowerer.
//!
//! Every [`Bytecode`] lowers its transient stack [`Op`] stream through
//! [`verify_and_lower`] at the end of compilation. Reachable control-flow paths
//! and exception handlers are verified to agree on exact operand-stack depths
//! without underflow, mapping stack depth `d` to contiguous register
//! `num_locals + d`. No `Vec<Op>` interpreter remains at runtime.
//!
//! `Op::FunctionPrologueEnd` is omitted during lowering whenever the function
//! is not a generator and `enter_function_body` has provably no work
//! (no parameter-closure capability linking, no `arguments_body_copy`, and no
//! split parameter/body variable target).

use std::rc::Rc;

use qjs_ast::BinaryOp;

use super::binding_plan::BindingPlan;
use super::global_binding_cache::GlobalBindingCache;
use super::ir::{Local, Op, decode_index_receiver};
use super::reg_code::{
    NO_REG, NamedGetSite, RegCode, RegInst, RegOp, encode_binary_op, encode_update_op,
};

mod single_op;
use single_op::{SideTables, compute_written_ranges, lower_single_op};

struct OpStackEffect {
    pops: usize,
    peek: usize,
    pushes: usize,
    falls_through: bool,
}

fn stack_effect(op: &Op) -> OpStackEffect {
    let (pops, peek, pushes, falls_through) = match op {
        Op::BindingBoundary { .. }
        | Op::ClearLocal(_)
        | Op::ExitWith
        | Op::ResolveIdentWith { .. }
        | Op::EnterDisposableScope
        | Op::DisposeScope
        | Op::NewClass { .. }
        | Op::FreshIterationScope(_)
        | Op::EnterTry { .. }
        | Op::ExitTry
        | Op::BeginFinally(_)
        | Op::EndFinally
        | Op::FunctionPrologueEnd => (0, 0, 0, true),

        Op::LoadConst(_)
        | Op::LoadLocal(_)
        | Op::LoadLocalOrUndefined(_)
        | Op::LoadThis
        | Op::LoadNewTarget
        | Op::LoadGlobal(_)
        | Op::TypeofGlobal(_)
        | Op::DeleteIdent(_)
        | Op::LoadIdentWith { .. }
        | Op::LoadResolvedIdentWith { .. }
        | Op::TypeofIdentWith { .. }
        | Op::DeleteIdentWith { .. }
        | Op::NewTemplateObject { .. }
        | Op::NewRegExp { .. }
        | Op::NewConstArray(_)
        | Op::NewObjectLiteral
        | Op::NewFunction { .. }
        | Op::FinishClass
        | Op::SuperGet { .. }
        | Op::ImportMeta => (0, 0, 1, true),

        Op::SuperReference | Op::SuperMethod { .. } | Op::DisposeAsyncStep => (0, 0, 2, true),

        Op::AppendStringLiteralLocal { discard, .. }
        | Op::AppendStringLiteralGlobal { discard, .. } => (0, 0, usize::from(!*discard), true),

        Op::StoreLocal(_)
        | Op::AssignLocal(_)
        | Op::DefineGlobalVar(_)
        | Op::StoreGlobalStrict(_)
        | Op::StoreGlobalSloppy { .. }
        | Op::StoreLocalOrGlobalSloppy { .. }
        | Op::EnterWith
        | Op::StoreIdentWith { .. }
        | Op::StoreResolvedIdentWith { .. }
        | Op::DisposeAsyncRejected
        | Op::IteratorClose { .. }
        | Op::Pop => (1, 1, 0, true),

        Op::Dup => (0, 1, 1, true),

        Op::RegisterDisposable
        | Op::RegisterAsyncDisposable
        | Op::RequireObjectCoercible
        | Op::RequireCallable
        | Op::JumpIfFalse(_)
        | Op::JumpIfTrue(_)
        | Op::JumpIfNotNullish(_) => (0, 1, 0, true),

        Op::SetComputedFunctionName(_) => (0, 2, 0, true),
        Op::DefineObjectProperty(_) => (2, 3, 0, true),
        Op::CopyObjectSpread => (1, 2, 0, true),

        Op::NewArray { elements } => {
            let count = elements
                .iter()
                .filter(|el| !matches!(el, super::ir::ArrayElementKind::Elision))
                .count();
            (count, count, 1, true)
        }
        Op::ExtendArray { elements } => {
            let count = elements
                .iter()
                .filter(|el| !matches!(el, super::ir::ArrayElementKind::Elision))
                .count();
            (count, count + 1, 0, true)
        }
        Op::NewObjectDataLiteral { shape } => {
            let count = shape.input_len();
            (count, count, 1, true)
        }

        Op::EnumerateKeys { .. }
        | Op::GetIterator
        | Op::GetAsyncIterator
        | Op::AsyncIteratorComplete { .. }
        | Op::ObjectRestExcluding { .. }
        | Op::GetPrivate(_)
        | Op::PrivateIn(_)
        | Op::SuperSet { .. }
        | Op::SuperCallSpread
        | Op::Typeof
        | Op::ToString
        | Op::ToPropertyKey
        | Op::ToPropertyKeyForAccess
        | Op::ToNumeric
        | Op::Unary(_)
        | Op::Update(_)
        | Op::Yield
        | Op::Await
        | Op::YieldDelegate { .. } => (1, 1, 1, true),

        Op::GetPropNamed { cache, .. } => {
            let pops = usize::from(cache.local_slot().is_none());
            (pops, pops, 1, true)
        }
        Op::GetPropIndex(encoded) => {
            let (_, local_slot) = decode_index_receiver(*encoded);
            let pops = usize::from(local_slot.is_none());
            (pops, pops, 1, true)
        }

        Op::ForInKeyIsEnumerable
        | Op::IteratorStep { .. }
        | Op::IteratorRest { .. }
        | Op::GetProp
        | Op::SetPropNamed { .. }
        | Op::SetPropIndex { .. }
        | Op::SetPrivate(_)
        | Op::DeleteProp { .. }
        | Op::CallSpread
        | Op::CallDirectEvalSpread { .. }
        | Op::NewSpread
        | Op::Binary(_) => (2, 2, 1, true),

        Op::SetProp { .. }
        | Op::SuperGetComputed
        | Op::CallResolvedGuardedMathUnary
        | Op::CallResolvedSpread => (3, 3, 1, true),

        Op::SuperMethodComputed => (3, 3, 2, true),
        Op::SuperSetComputed { .. } => (4, 4, 1, true),

        Op::Call(argc) | Op::CallDirectEval { argc, .. } | Op::New(argc) => {
            (argc + 1, argc + 1, 1, true)
        }
        Op::CallResolved(argc) => (argc + 2, argc + 2, 1, true),
        Op::SuperCall(argc) => (*argc, *argc, 1, true),

        Op::BeginClass { has_heritage } => {
            let pops = usize::from(*has_heritage);
            (pops, pops, 0, true)
        }
        Op::DefineClassElement { computed_key, .. } => {
            let pops = usize::from(*computed_key);
            (pops, pops, 0, true)
        }
        Op::ImportCall { has_options } => {
            let pops = 1 + usize::from(*has_options);
            (pops, pops, 1, true)
        }

        Op::Jump(_) | Op::AbruptJump(_) => (0, 0, 0, false),
        Op::Return | Op::Throw => (1, 1, 0, false),
        Op::ThrowReferenceError(_) => (0, 0, 0, false),
    };
    OpStackEffect {
        pops,
        peek,
        pushes,
        falls_through,
    }
}

fn verify_stack_depths(
    code: &[Op],
    num_locals: usize,
    num_constants: usize,
) -> (Vec<Option<usize>>, usize) {
    let len = code.len();
    assert!(
        num_locals < NO_REG as usize,
        "local register count {num_locals} exceeds u16 register limit"
    );
    if len == 0 {
        return (Vec::new(), 0);
    }

    let mut depths: Vec<Option<usize>> = vec![None; len];
    let mut worklist = Vec::with_capacity(len);
    let mut max_depth = 0_usize;

    let seed =
        |target: usize, depth: usize, depths: &mut [Option<usize>], worklist: &mut Vec<usize>| {
            assert!(
                target < len,
                "bytecode jump/handler target {target} out of bounds (len {len})"
            );
            if let Some(existing) = depths[target] {
                assert_eq!(
                    existing, depth,
                    "bytecode stack depth mismatch at pc {target}: {existing} vs {depth}"
                );
            } else {
                depths[target] = Some(depth);
                worklist.push(target);
            }
        };

    seed(0, 0, &mut depths, &mut worklist);

    while let Some(pc) = worklist.pop() {
        let depth = depths[pc].expect("worklist entry has depth");
        max_depth = max_depth.max(depth);
        let op = &code[pc];
        validate_operands(op, num_locals, num_constants, len);
        let effect = stack_effect(op);
        assert!(
            depth >= effect.peek,
            "bytecode stack underflow at pc {pc} ({op:?}): depth {depth} < required {}",
            effect.peek
        );
        let after = depth - effect.pops + effect.pushes;
        max_depth = max_depth.max(after);

        match op {
            Op::Jump(target)
            | Op::JumpIfFalse(target)
            | Op::JumpIfTrue(target)
            | Op::JumpIfNotNullish(target)
            | Op::AbruptJump(target) => {
                seed(*target, after, &mut depths, &mut worklist);
            }
            Op::EnterTry { catch, finally, .. } => {
                if let Some(catch_pc) = catch {
                    max_depth = max_depth.max(depth + 1);
                    seed(*catch_pc, depth + 1, &mut depths, &mut worklist);
                }
                if let Some(finally_pc) = finally {
                    seed(*finally_pc, depth, &mut depths, &mut worklist);
                }
            }
            _ => {}
        }

        if effect.falls_through && pc + 1 < len {
            seed(pc + 1, after, &mut depths, &mut worklist);
        }
    }

    assert!(
        num_locals
            .checked_add(max_depth)
            .is_some_and(|total| total < NO_REG as usize),
        "total frame registers ({num_locals} + {max_depth}) exceed u16 register limit"
    );

    (depths, max_depth)
}

fn validate_operands(op: &Op, num_locals: usize, num_constants: usize, code_len: usize) {
    match op {
        Op::LoadConst(index) => {
            assert!(
                *index < num_constants && *index <= u32::MAX as usize,
                "constant index {index} out of bounds ({num_constants})"
            );
        }
        Op::LoadLocal(slot)
        | Op::LoadLocalOrUndefined(slot)
        | Op::StoreLocal(slot)
        | Op::AssignLocal(slot)
        | Op::ClearLocal(slot)
        | Op::AppendStringLiteralLocal { slot, .. }
        | Op::StoreGlobalSloppy { slot, .. }
        | Op::StoreLocalOrGlobalSloppy { slot, .. }
        | Op::AsyncIteratorComplete { done_slot: slot }
        | Op::IteratorStep { done_slot: slot }
        | Op::IteratorRest { done_slot: slot } => {
            assert!(
                *slot < num_locals,
                "local slot {slot} out of bounds ({num_locals})"
            );
        }
        Op::YieldDelegate {
            iterator_slot,
            next_slot,
            ..
        } => {
            assert!(*iterator_slot < num_locals && *next_slot < num_locals);
        }
        Op::EnterTry { end, .. } | Op::BeginFinally(end) => {
            assert!(
                *end <= code_len,
                "region end {end} out of bounds ({code_len})"
            );
        }
        _ => {}
    }
}

fn is_fusable_compare(op: BinaryOp) -> bool {
    matches!(
        op,
        BinaryOp::Lt
            | BinaryOp::Le
            | BinaryOp::Gt
            | BinaryOp::Ge
            | BinaryOp::Eq
            | BinaryOp::StrictEq
            | BinaryOp::Ne
            | BinaryOp::StrictNe
    )
}

fn immediately_overwrites_temp(op: &Op) -> bool {
    matches!(
        op,
        Op::LoadConst(_)
            | Op::LoadLocal(_)
            | Op::LoadLocalOrUndefined(_)
            | Op::NewConstArray(_)
            | Op::NewObjectLiteral
    )
}

pub(super) fn verify_and_lower(
    code: Vec<Op>,
    plan: &mut BindingPlan,
    locals: &[Local],
    global_scope: bool,
    num_constants: usize,
    elide_prologue_end: bool,
) -> RegCode {
    let num_locals = locals.len();
    let len = code.len();
    let (depths, max_depth) = verify_stack_depths(&code, num_locals, num_constants);
    let num_locals_u16 = u16::try_from(num_locals).expect("verified local count");
    let num_registers = u16::try_from(num_locals + max_depth).expect("verified register count");
    if len == 0 {
        return RegCode {
            num_locals: num_locals_u16,
            num_registers,
            ..RegCode::default()
        };
    }

    let mut pinned = vec![false; len + 1];
    pinned[0] = true;
    for (pc, op) in code.iter().enumerate() {
        match op {
            Op::BindingBoundary { .. } if pc < len => {
                pinned[pc + 1] = true;
            }
            Op::BindingBoundary { .. } => {}
            Op::Jump(t)
            | Op::JumpIfFalse(t)
            | Op::JumpIfTrue(t)
            | Op::JumpIfNotNullish(t)
            | Op::AbruptJump(t) => pinned[*t] = true,
            Op::BeginFinally(end) => pinned[*end] = true,
            Op::EnterTry {
                catch,
                finally,
                end,
                ..
            } => {
                pinned[*end] = true;
                if let Some(c) = catch {
                    pinned[*c] = true;
                }
                if let Some(f) = finally {
                    pinned[*f] = true;
                }
            }
            _ => {}
        }
    }
    for site in &plan.references.sites {
        pinned[site.start] = true;
    }
    for life in &plan.references.lifetimes {
        pinned[life.start] = true;
        pinned[life.end] = true;
    }
    for event in &plan.references.events {
        pinned[event.pc] = true;
    }
    for site in &plan.exposure.sites {
        pinned[site.pc] = true;
    }
    if let Some(pc) = plan.prologue_end {
        pinned[pc] = true;
    }

    let mut has_reference_event = vec![false; len];
    for event in &plan.references.events {
        if (event.read.is_some() || event.store.is_some()) && event.pc < len {
            has_reference_event[event.pc] = true;
        }
    }

    #[derive(Clone, Copy)]
    enum FusedPeephole {
        None,
        UpdateLocal {
            slot: u16,
            op: qjs_ast::UpdateOp,
        },
        UpdateGlobal {
            kind: u8,
            slot: u16,
            op: qjs_ast::UpdateOp,
        },
        BinaryAssignLocal {
            dst: u16,
            op: BinaryOp,
        },
        DiscardSetProp,
        FusedGetProp {
            flags: u8,
            assign_dst: u16,
            obj_local: u16,
            key_local: u16,
        },
        FusedSetProp {
            extra_flags: u8,
            obj_local: u16,
            key_local: u16,
            val_local: u16,
        },
        FusedSetPropNamed {
            extra_flags: u8,
            obj_local: u16,
            val_local: u16,
        },
        CompareJumpFalse {
            op: BinaryOp,
            target_old_pc: usize,
        },
        CompareLocalsJumpFalse {
            lhs: u16,
            rhs: u16,
            op: BinaryOp,
            target_old_pc: usize,
        },
        CompareLocalConstJumpFalse {
            lhs: u16,
            const_idx: u16,
            op: BinaryOp,
            target_old_pc: usize,
        },
        CompareGlobalConstJumpFalse {
            const_idx: u16,
            op: BinaryOp,
            target_old_pc: usize,
        },
        BinaryLocals {
            dst: u16,
            lhs: u16,
            rhs: u16,
            op: BinaryOp,
            assign_dst: bool,
        },
        BinaryLocalConst {
            dst: u16,
            lhs: u16,
            const_idx: u16,
            op: BinaryOp,
            assign_dst: bool,
        },
        BinaryGlobal {
            rhs_kind: u8,
            rhs_idx: u16,
            op: BinaryOp,
        },
        StoreConstLocal {
            slot: u16,
            const_idx: u32,
            assign: bool,
        },
        GetThisPropNamed {
            fused_idx: u32,
        },
        GetThisMethodNamed {
            fused_idx: u32,
        },
        GetMethodNamed {
            local_slot: u16,
            fused_idx: u32,
        },
        CallLocal {
            flags: u8,
            callee_slot: u16,
            arg0_slot: u16,
            arg1_slot: u16,
        },
        CallGlobal {
            flags: u8,
            arg0_slot: u16,
            arg1_slot: u16,
        },
        DiscardCall,
    }

    // Decide verified multi-op peepholes before computing final PC map.
    let can_fast_local = |slot: usize| -> bool {
        slot < 128
            && locals
                .get(slot)
                .is_some_and(|l| !l.is_received_upvalue() && !l.sloppy_global_fallback)
    };
    let can_non_sloppy_local = |slot: usize| -> bool {
        slot < 128 && locals.get(slot).is_some_and(|l| !l.sloppy_global_fallback)
    };
    let can_call_local_callee = |slot: usize| -> bool {
        can_fast_local(slot)
            || (slot < 32 && locals.get(slot).is_some_and(|l| !l.sloppy_global_fallback))
    };
    let can_short_string_idx = len <= (u16::MAX as usize) / 2;
    let mut peephole = vec![FusedPeephole::None; len];
    let mut skip_op = vec![false; len];
    let mut fused_this_gets: Vec<Option<NamedGetSite>> = Vec::new();
    let mut fused_global_rhs: Vec<String> = Vec::new();
    let mut pc = 0_usize;
    while pc < len {
        if depths[pc].is_none() {
            pc += 1;
            continue;
        }
        // `LoadLocal(callee) | LoadGlobal(name) + 0..=2 LoadLocal(arg) + Call(argc) [+ Pop]`
        if matches!(code[pc], Op::LoadLocal(_) | Op::LoadGlobal(_)) && !has_reference_event[pc] {
            let mut matched_call = false;
            for argc in [2_usize, 1, 0] {
                let call_pc = pc + 1 + argc;
                if call_pc >= len {
                    continue;
                }
                let Op::Call(c_argc) = &code[call_pc] else {
                    continue;
                };
                if *c_argc != argc {
                    continue;
                }
                if (1..=argc + 1).any(|off| pinned[pc + off])
                    || (1..=argc).any(|off| has_reference_event[pc + off])
                {
                    continue;
                }
                let mut arg0 = NO_REG;
                let mut arg1 = NO_REG;
                let mut args_ok = true;
                for k in 0..argc {
                    if let Op::LoadLocal(a_slot) = &code[pc + 1 + k]
                        && can_fast_local(*a_slot)
                    {
                        if k == 0 {
                            arg0 = *a_slot as u16;
                        } else {
                            arg1 = *a_slot as u16;
                        }
                    } else {
                        args_ok = false;
                        break;
                    }
                }
                if !args_ok {
                    continue;
                }
                let discard = call_pc + 1 < len
                    && !has_reference_event[call_pc]
                    && !pinned[call_pc + 1]
                    && matches!(code[call_pc + 1], Op::Pop);
                let flags = (argc as u8) | if discard { 0x40 } else { 0 };
                match &code[pc] {
                    Op::LoadLocal(callee_slot) if can_call_local_callee(*callee_slot) => {
                        peephole[pc] = FusedPeephole::CallLocal {
                            flags,
                            callee_slot: *callee_slot as u16,
                            arg0_slot: arg0,
                            arg1_slot: arg1,
                        };
                        for item in skip_op.iter_mut().take(call_pc + 1).skip(pc + 1) {
                            *item = true;
                        }
                        if discard {
                            skip_op[call_pc + 1] = true;
                            pc = call_pc + 2;
                        } else {
                            pc = call_pc + 1;
                        }
                        matched_call = true;
                        break;
                    }
                    Op::LoadGlobal(_) => {
                        peephole[pc] = FusedPeephole::CallGlobal {
                            flags,
                            arg0_slot: arg0,
                            arg1_slot: arg1,
                        };
                        for item in skip_op.iter_mut().take(call_pc + 1).skip(pc + 1) {
                            *item = true;
                        }
                        if discard {
                            skip_op[call_pc + 1] = true;
                            pc = call_pc + 2;
                        } else {
                            pc = call_pc + 1;
                        }
                        matched_call = true;
                        break;
                    }
                    _ => {}
                }
            }
            if matched_call {
                continue;
            }
        }
        if pc + 3 < len
            && !has_reference_event[pc]
            && !pinned[pc + 1]
            && !pinned[pc + 2]
            && !pinned[pc + 3]
            && let (Op::LoadLocal(lhs), Op::ToNumeric, Op::Update(uop), Op::AssignLocal(dst_slot)) =
                (&code[pc], &code[pc + 1], &code[pc + 2], &code[pc + 3])
            && lhs == dst_slot
            && !has_reference_event[pc + 3]
            && can_non_sloppy_local(*lhs)
        {
            peephole[pc] = FusedPeephole::UpdateLocal {
                slot: *lhs as u16,
                op: *uop,
            };
            skip_op[pc + 1] = true;
            skip_op[pc + 2] = true;
            skip_op[pc + 3] = true;
            pc += 4;
            continue;
        }
        if pc + 3 < len
            && !has_reference_event[pc]
            && !pinned[pc + 1]
            && !pinned[pc + 2]
            && !pinned[pc + 3]
            && let (Op::LoadGlobal(load_name), Op::ToNumeric, Op::Update(uop)) =
                (&code[pc], &code[pc + 1], &code[pc + 2])
        {
            let store_match = match &code[pc + 3] {
                Op::StoreGlobalStrict(store_name) if store_name == load_name => Some((0_u8, 0_u16)),
                Op::StoreGlobalSloppy { slot, name }
                    if name == load_name && *slot <= u16::MAX as usize =>
                {
                    Some((1_u8, *slot as u16))
                }
                Op::StoreLocalOrGlobalSloppy { slot, name }
                    if name == load_name && *slot <= u16::MAX as usize =>
                {
                    Some((2_u8, *slot as u16))
                }
                _ => None,
            };
            if let Some((kind, slot)) = store_match {
                peephole[pc] = FusedPeephole::UpdateGlobal {
                    kind,
                    slot,
                    op: *uop,
                };
                skip_op[pc + 1] = true;
                skip_op[pc + 2] = true;
                skip_op[pc + 3] = true;
                pc += 4;
                continue;
            }
        }
        // `LoadLocal(obj) + LoadLocal(key) + (LoadLocal(val) | LoadConst(c)) + SetProp [+ Pop]`
        if pc + 3 < len
            && !has_reference_event[pc]
            && !has_reference_event[pc + 1]
            && !has_reference_event[pc + 2]
            && !pinned[pc + 1]
            && !pinned[pc + 2]
            && !pinned[pc + 3]
            && let (Op::LoadLocal(obj_slot), Op::LoadLocal(key_slot), Op::SetProp { .. }) =
                (&code[pc], &code[pc + 1], &code[pc + 3])
            && can_fast_local(*obj_slot)
            && can_fast_local(*key_slot)
        {
            match &code[pc + 2] {
                Op::LoadLocal(val_slot) if can_fast_local(*val_slot) => {
                    let discard = pc + 4 < len
                        && !has_reference_event[pc + 3]
                        && !pinned[pc + 4]
                        && matches!(code[pc + 4], Op::Pop);
                    skip_op[pc] = true;
                    skip_op[pc + 1] = true;
                    skip_op[pc + 2] = true;
                    peephole[pc + 3] = FusedPeephole::FusedSetProp {
                        extra_flags: 0x02 | 0x04 | if discard { 0x80 } else { 0 },
                        obj_local: *obj_slot as u16,
                        key_local: *key_slot as u16,
                        val_local: *val_slot as u16,
                    };
                    if discard {
                        skip_op[pc + 4] = true;
                        pc += 5;
                    } else {
                        pc += 4;
                    }
                    continue;
                }
                Op::LoadConst(_) => {
                    let discard = pc + 4 < len
                        && !has_reference_event[pc + 3]
                        && !pinned[pc + 4]
                        && matches!(code[pc + 4], Op::Pop);
                    skip_op[pc] = true;
                    skip_op[pc + 1] = true;
                    peephole[pc + 3] = FusedPeephole::FusedSetProp {
                        extra_flags: 0x02 | if discard { 0x80 } else { 0 },
                        obj_local: *obj_slot as u16,
                        key_local: *key_slot as u16,
                        val_local: NO_REG,
                    };
                    if discard {
                        skip_op[pc + 4] = true;
                        pc += 5;
                    } else {
                        pc += 4;
                    }
                    continue;
                }
                _ => {}
            }
        }
        if pc + 4 < len
            && !has_reference_event[pc]
            && !has_reference_event[pc + 1]
            && !pinned[pc + 1]
            && !pinned[pc + 2]
            && !pinned[pc + 3]
            && !pinned[pc + 4]
            && let (
                Op::LoadLocal(lhs),
                Op::LoadLocal(rhs),
                Op::Binary(binop),
                Op::JumpIfFalse(target),
                Op::Pop,
            ) = (
                &code[pc],
                &code[pc + 1],
                &code[pc + 2],
                &code[pc + 3],
                &code[pc + 4],
            )
            && can_non_sloppy_local(*lhs)
            && can_non_sloppy_local(*rhs)
            && is_fusable_compare(*binop)
        {
            peephole[pc] = FusedPeephole::CompareLocalsJumpFalse {
                lhs: *lhs as u16,
                rhs: *rhs as u16,
                op: *binop,
                target_old_pc: *target,
            };
            skip_op[pc + 1] = true;
            skip_op[pc + 2] = true;
            skip_op[pc + 3] = true;
            skip_op[pc + 4] = true;
            pc += 5;
            continue;
        }
        if pc + 4 < len
            && !has_reference_event[pc]
            && !pinned[pc + 1]
            && !pinned[pc + 2]
            && !pinned[pc + 3]
            && !pinned[pc + 4]
            && let (
                Op::LoadLocal(lhs),
                Op::LoadConst(c_idx),
                Op::Binary(binop),
                Op::JumpIfFalse(target),
                Op::Pop,
            ) = (
                &code[pc],
                &code[pc + 1],
                &code[pc + 2],
                &code[pc + 3],
                &code[pc + 4],
            )
            && can_non_sloppy_local(*lhs)
            && *c_idx <= u16::MAX as usize
            && is_fusable_compare(*binop)
        {
            peephole[pc] = FusedPeephole::CompareLocalConstJumpFalse {
                lhs: *lhs as u16,
                const_idx: *c_idx as u16,
                op: *binop,
                target_old_pc: *target,
            };
            skip_op[pc + 1] = true;
            skip_op[pc + 2] = true;
            skip_op[pc + 3] = true;
            skip_op[pc + 4] = true;
            pc += 5;
            continue;
        }
        if pc + 4 < len
            && can_short_string_idx
            && !has_reference_event[pc]
            && !pinned[pc + 1]
            && !pinned[pc + 2]
            && !pinned[pc + 3]
            && !pinned[pc + 4]
            && let (
                Op::LoadGlobal(_),
                Op::LoadConst(c_idx),
                Op::Binary(binop),
                Op::JumpIfFalse(target),
                Op::Pop,
            ) = (
                &code[pc],
                &code[pc + 1],
                &code[pc + 2],
                &code[pc + 3],
                &code[pc + 4],
            )
            && *c_idx <= u16::MAX as usize
            && is_fusable_compare(*binop)
        {
            peephole[pc] = FusedPeephole::CompareGlobalConstJumpFalse {
                const_idx: *c_idx as u16,
                op: *binop,
                target_old_pc: *target,
            };
            skip_op[pc + 1] = true;
            skip_op[pc + 2] = true;
            skip_op[pc + 3] = true;
            skip_op[pc + 4] = true;
            pc += 5;
            continue;
        }
        if pc + 2 < len
            && !has_reference_event[pc]
            && !has_reference_event[pc + 1]
            && !pinned[pc + 1]
            && !pinned[pc + 2]
            && let (Op::LoadLocal(lhs), Op::LoadLocal(rhs), Op::Binary(binop)) =
                (&code[pc], &code[pc + 1], &code[pc + 2])
            && can_non_sloppy_local(*lhs)
            && can_non_sloppy_local(*rhs)
        {
            if pc + 3 < len
                && !has_reference_event[pc + 3]
                && !pinned[pc + 3]
                && let Op::AssignLocal(dst_slot) = &code[pc + 3]
                && can_non_sloppy_local(*dst_slot)
            {
                peephole[pc] = FusedPeephole::BinaryLocals {
                    dst: *dst_slot as u16,
                    lhs: *lhs as u16,
                    rhs: *rhs as u16,
                    op: *binop,
                    assign_dst: true,
                };
                skip_op[pc + 1] = true;
                skip_op[pc + 2] = true;
                skip_op[pc + 3] = true;
                pc += 4;
            } else {
                peephole[pc] = FusedPeephole::BinaryLocals {
                    dst: 0,
                    lhs: *lhs as u16,
                    rhs: *rhs as u16,
                    op: *binop,
                    assign_dst: false,
                };
                skip_op[pc + 1] = true;
                skip_op[pc + 2] = true;
                pc += 3;
            }
            continue;
        }
        if pc + 2 < len
            && !has_reference_event[pc]
            && !pinned[pc + 1]
            && !pinned[pc + 2]
            && let (Op::LoadLocal(lhs), Op::LoadConst(c_idx), Op::Binary(binop)) =
                (&code[pc], &code[pc + 1], &code[pc + 2])
            && can_non_sloppy_local(*lhs)
            && *c_idx <= u16::MAX as usize
        {
            if pc + 3 < len
                && !has_reference_event[pc + 3]
                && !pinned[pc + 3]
                && let Op::AssignLocal(dst_slot) = &code[pc + 3]
                && can_non_sloppy_local(*dst_slot)
            {
                peephole[pc] = FusedPeephole::BinaryLocalConst {
                    dst: *dst_slot as u16,
                    lhs: *lhs as u16,
                    const_idx: *c_idx as u16,
                    op: *binop,
                    assign_dst: true,
                };
                skip_op[pc + 1] = true;
                skip_op[pc + 2] = true;
                skip_op[pc + 3] = true;
                pc += 4;
            } else {
                peephole[pc] = FusedPeephole::BinaryLocalConst {
                    dst: 0,
                    lhs: *lhs as u16,
                    const_idx: *c_idx as u16,
                    op: *binop,
                    assign_dst: false,
                };
                skip_op[pc + 1] = true;
                skip_op[pc + 2] = true;
                pc += 3;
            }
            continue;
        }
        if pc + 2 < len
            && can_short_string_idx
            && !has_reference_event[pc]
            && !has_reference_event[pc + 1]
            && !pinned[pc + 1]
            && !pinned[pc + 2]
            && let (Op::LoadGlobal(_), Op::Binary(binop)) = (&code[pc], &code[pc + 2])
        {
            let rhs_match = match &code[pc + 1] {
                Op::LoadGlobal(rhs_name) => {
                    let idx = u16::try_from(fused_global_rhs.len()).expect("fused global rhs u16");
                    fused_global_rhs.push(rhs_name.clone());
                    Some((0_u8, idx))
                }
                Op::LoadLocal(rhs_slot) if can_non_sloppy_local(*rhs_slot) => {
                    Some((1_u8, *rhs_slot as u16))
                }
                Op::LoadConst(c_idx) if *c_idx <= u16::MAX as usize => Some((2_u8, *c_idx as u16)),
                _ => None,
            };
            if let Some((rhs_kind, rhs_idx)) = rhs_match {
                peephole[pc] = FusedPeephole::BinaryGlobal {
                    rhs_kind,
                    rhs_idx,
                    op: *binop,
                };
                skip_op[pc + 1] = true;
                skip_op[pc + 2] = true;
                pc += 3;
                continue;
            }
        }
        if pc + 2 < len
            && !has_reference_event[pc]
            && !has_reference_event[pc + 1]
            && !pinned[pc + 1]
            && !pinned[pc + 2]
        {
            match (&code[pc], &code[pc + 1], &code[pc + 2]) {
                (Op::LoadLocal(obj_slot), Op::LoadLocal(key_slot), Op::GetProp)
                    if can_fast_local(*obj_slot) && can_fast_local(*key_slot) =>
                {
                    let assign_dst = if pc + 3 < len
                        && !has_reference_event[pc + 2]
                        && !pinned[pc + 3]
                        && let Op::AssignLocal(dst_slot) = &code[pc + 3]
                        && can_fast_local(*dst_slot)
                    {
                        Some(*dst_slot as u16)
                    } else {
                        None
                    };
                    skip_op[pc] = true;
                    skip_op[pc + 1] = true;
                    peephole[pc + 2] = FusedPeephole::FusedGetProp {
                        flags: 0x01 | 0x02 | if assign_dst.is_some() { 0x80 } else { 0 },
                        assign_dst: assign_dst.unwrap_or(NO_REG),
                        obj_local: *obj_slot as u16,
                        key_local: *key_slot as u16,
                    };
                    if assign_dst.is_some() {
                        skip_op[pc + 3] = true;
                        pc += 4;
                    } else {
                        pc += 3;
                    }
                    continue;
                }
                (Op::LoadThis, Op::LoadLocal(val_slot), Op::SetPropNamed { .. })
                    if can_fast_local(*val_slot) =>
                {
                    let discard = pc + 3 < len
                        && !has_reference_event[pc + 2]
                        && !pinned[pc + 3]
                        && matches!(code[pc + 3], Op::Pop);
                    skip_op[pc] = true;
                    skip_op[pc + 1] = true;
                    peephole[pc + 2] = FusedPeephole::FusedSetPropNamed {
                        extra_flags: 0x04 | 0x08 | if discard { 0x80 } else { 0 },
                        obj_local: NO_REG,
                        val_local: *val_slot as u16,
                    };
                    if discard {
                        skip_op[pc + 3] = true;
                        pc += 4;
                    } else {
                        pc += 3;
                    }
                    continue;
                }
                (Op::LoadThis, Op::LoadConst(_), Op::SetPropNamed { .. }) => {
                    let discard = pc + 3 < len
                        && !has_reference_event[pc + 2]
                        && !pinned[pc + 3]
                        && matches!(code[pc + 3], Op::Pop);
                    skip_op[pc] = true;
                    peephole[pc + 2] = FusedPeephole::FusedSetPropNamed {
                        extra_flags: 0x04 | if discard { 0x80 } else { 0 },
                        obj_local: NO_REG,
                        val_local: NO_REG,
                    };
                    if discard {
                        skip_op[pc + 3] = true;
                        pc += 4;
                    } else {
                        pc += 3;
                    }
                    continue;
                }
                (Op::LoadLocal(obj_slot), Op::LoadLocal(val_slot), Op::SetPropNamed { .. })
                    if can_fast_local(*obj_slot) && can_fast_local(*val_slot) =>
                {
                    let discard = pc + 3 < len
                        && !has_reference_event[pc + 2]
                        && !pinned[pc + 3]
                        && matches!(code[pc + 3], Op::Pop);
                    skip_op[pc] = true;
                    skip_op[pc + 1] = true;
                    peephole[pc + 2] = FusedPeephole::FusedSetPropNamed {
                        extra_flags: 0x02 | 0x08 | if discard { 0x80 } else { 0 },
                        obj_local: *obj_slot as u16,
                        val_local: *val_slot as u16,
                    };
                    if discard {
                        skip_op[pc + 3] = true;
                        pc += 4;
                    } else {
                        pc += 3;
                    }
                    continue;
                }
                (Op::LoadLocal(obj_slot), Op::LoadConst(_), Op::SetPropNamed { .. })
                    if can_fast_local(*obj_slot) =>
                {
                    let discard = pc + 3 < len
                        && !has_reference_event[pc + 2]
                        && !pinned[pc + 3]
                        && matches!(code[pc + 3], Op::Pop);
                    skip_op[pc] = true;
                    peephole[pc + 2] = FusedPeephole::FusedSetPropNamed {
                        extra_flags: 0x02 | if discard { 0x80 } else { 0 },
                        obj_local: *obj_slot as u16,
                        val_local: NO_REG,
                    };
                    if discard {
                        skip_op[pc + 3] = true;
                        pc += 4;
                    } else {
                        pc += 3;
                    }
                    continue;
                }
                (Op::LoadThis, Op::Dup, Op::GetPropNamed { key, name, cache })
                    if cache.local_slot().is_none() =>
                {
                    let fused_idx = u32::try_from(fused_this_gets.len())
                        .expect("fused method get table overflow");
                    fused_this_gets.push(Some(NamedGetSite::new(
                        Rc::clone(key),
                        *name,
                        cache.clone(),
                    )));
                    peephole[pc] = FusedPeephole::GetThisMethodNamed { fused_idx };
                    skip_op[pc + 1] = true;
                    skip_op[pc + 2] = true;
                    pc += 3;
                    continue;
                }
                (Op::LoadLocal(slot), Op::Dup, Op::GetPropNamed { key, name, cache })
                    if can_fast_local(*slot) && cache.local_slot().is_none() =>
                {
                    let fused_idx = u32::try_from(fused_this_gets.len())
                        .expect("fused method get table overflow");
                    fused_this_gets.push(Some(NamedGetSite::new(
                        Rc::clone(key),
                        *name,
                        cache.clone(),
                    )));
                    peephole[pc] = FusedPeephole::GetMethodNamed {
                        local_slot: *slot as u16,
                        fused_idx,
                    };
                    skip_op[pc + 1] = true;
                    skip_op[pc + 2] = true;
                    pc += 3;
                    continue;
                }
                _ => {}
            }
        }
        if pc + 1 < len && !has_reference_event[pc] && !pinned[pc + 1] {
            match (&code[pc], &code[pc + 1]) {
                (Op::LoadConst(c_idx), Op::StoreLocal(slot)) if can_fast_local(*slot) => {
                    peephole[pc] = FusedPeephole::StoreConstLocal {
                        slot: *slot as u16,
                        const_idx: *c_idx as u32,
                        assign: false,
                    };
                    skip_op[pc + 1] = true;
                    pc += 2;
                    continue;
                }
                (Op::LoadConst(c_idx), Op::AssignLocal(slot))
                    if !has_reference_event[pc + 1] && can_non_sloppy_local(*slot) =>
                {
                    peephole[pc] = FusedPeephole::StoreConstLocal {
                        slot: *slot as u16,
                        const_idx: *c_idx as u32,
                        assign: true,
                    };
                    skip_op[pc + 1] = true;
                    pc += 2;
                    continue;
                }
                (Op::LoadLocal(key_slot), Op::GetProp) if can_fast_local(*key_slot) => {
                    let assign_dst = if pc + 2 < len
                        && !has_reference_event[pc + 1]
                        && !pinned[pc + 2]
                        && let Op::AssignLocal(dst_slot) = &code[pc + 2]
                        && can_fast_local(*dst_slot)
                    {
                        Some(*dst_slot as u16)
                    } else {
                        None
                    };
                    skip_op[pc] = true;
                    peephole[pc + 1] = FusedPeephole::FusedGetProp {
                        flags: 0x02 | if assign_dst.is_some() { 0x80 } else { 0 },
                        assign_dst: assign_dst.unwrap_or(NO_REG),
                        obj_local: NO_REG,
                        key_local: *key_slot as u16,
                    };
                    if assign_dst.is_some() {
                        skip_op[pc + 2] = true;
                        pc += 3;
                    } else {
                        pc += 2;
                    }
                    continue;
                }
                (Op::GetProp, Op::AssignLocal(dst_slot)) if can_fast_local(*dst_slot) => {
                    peephole[pc] = FusedPeephole::FusedGetProp {
                        flags: 0x80,
                        assign_dst: *dst_slot as u16,
                        obj_local: NO_REG,
                        key_local: NO_REG,
                    };
                    skip_op[pc + 1] = true;
                    pc += 2;
                    continue;
                }
                (Op::LoadLocal(val_slot), Op::SetProp { .. }) if can_fast_local(*val_slot) => {
                    let discard = pc + 2 < len
                        && !has_reference_event[pc + 1]
                        && !pinned[pc + 2]
                        && matches!(code[pc + 2], Op::Pop);
                    skip_op[pc] = true;
                    peephole[pc + 1] = FusedPeephole::FusedSetProp {
                        extra_flags: 0x04 | if discard { 0x80 } else { 0 },
                        obj_local: NO_REG,
                        key_local: NO_REG,
                        val_local: *val_slot as u16,
                    };
                    if discard {
                        skip_op[pc + 2] = true;
                        pc += 3;
                    } else {
                        pc += 2;
                    }
                    continue;
                }
                (Op::LoadLocal(val_slot), Op::SetPropNamed { .. }) if can_fast_local(*val_slot) => {
                    let discard = pc + 2 < len
                        && !has_reference_event[pc + 1]
                        && !pinned[pc + 2]
                        && matches!(code[pc + 2], Op::Pop);
                    skip_op[pc] = true;
                    peephole[pc + 1] = FusedPeephole::FusedSetPropNamed {
                        extra_flags: 0x08 | if discard { 0x80 } else { 0 },
                        obj_local: NO_REG,
                        val_local: *val_slot as u16,
                    };
                    if discard {
                        skip_op[pc + 2] = true;
                        pc += 3;
                    } else {
                        pc += 2;
                    }
                    continue;
                }
                (Op::LoadThis, Op::GetPropNamed { key, name, cache })
                    if cache.local_slot().is_none() =>
                {
                    let fused_idx = u32::try_from(fused_this_gets.len())
                        .expect("fused this get table overflow");
                    fused_this_gets.push(Some(NamedGetSite::new(
                        Rc::clone(key),
                        *name,
                        cache.clone(),
                    )));
                    peephole[pc] = FusedPeephole::GetThisPropNamed { fused_idx };
                    skip_op[pc + 1] = true;
                    pc += 2;
                    continue;
                }
                (Op::Dup, Op::GetPropNamed { key, name, cache })
                    if cache.local_slot().is_none() =>
                {
                    let fused_idx = u32::try_from(fused_this_gets.len())
                        .expect("fused method get table overflow");
                    fused_this_gets.push(Some(NamedGetSite::new(
                        Rc::clone(key),
                        *name,
                        cache.clone(),
                    )));
                    peephole[pc] = FusedPeephole::GetMethodNamed {
                        local_slot: NO_REG,
                        fused_idx,
                    };
                    skip_op[pc + 1] = true;
                    pc += 2;
                    continue;
                }
                (Op::Binary(binop), Op::AssignLocal(dst_slot))
                    if !has_reference_event[pc + 1] && can_non_sloppy_local(*dst_slot) =>
                {
                    peephole[pc] = FusedPeephole::BinaryAssignLocal {
                        dst: *dst_slot as u16,
                        op: *binop,
                    };
                    skip_op[pc + 1] = true;
                    pc += 2;
                    continue;
                }
                (
                    Op::SetPropNamed { .. } | Op::SetProp { .. } | Op::SetPropIndex { .. },
                    Op::Pop,
                ) => {
                    peephole[pc] = FusedPeephole::DiscardSetProp;
                    skip_op[pc + 1] = true;
                    pc += 2;
                    continue;
                }
                (Op::Call(_) | Op::CallResolved(_) | Op::New(_), Op::Pop) => {
                    peephole[pc] = FusedPeephole::DiscardCall;
                    skip_op[pc + 1] = true;
                    pc += 2;
                    continue;
                }
                _ => {}
            }
        }
        if pc + 1 < len
            && !has_reference_event[pc]
            && !pinned[pc + 1]
            && let (Op::Binary(binop), Op::JumpIfFalse(target)) = (&code[pc], &code[pc + 1])
            && is_fusable_compare(*binop)
        {
            peephole[pc] = FusedPeephole::CompareJumpFalse {
                op: *binop,
                target_old_pc: *target,
            };
            skip_op[pc + 1] = true;
            if pc + 2 < len && !pinned[pc + 2] && matches!(code[pc + 2], Op::Pop) {
                skip_op[pc + 2] = true;
                pc += 3;
            } else {
                pc += 2;
            }
            continue;
        }
        pc += 1;
    }
    for pc in 0..len {
        if skip_op[pc] || depths[pc].is_none() || !matches!(code[pc], Op::Pop) {
            continue;
        }
        // Elide `ClearReg` when the popped temporary register is immediately
        // overwritten at the next instruction (or across an unconditional jump).
        if pc + 1 < len && !pinned[pc + 1] {
            if !skip_op[pc + 1]
                && immediately_overwrites_temp(&code[pc + 1])
                && matches!(peephole[pc + 1], FusedPeephole::None)
            {
                skip_op[pc] = true;
            } else if !skip_op[pc + 1]
                && let Op::Jump(target) = code[pc + 1]
                && target < len
                && !skip_op[target]
                && immediately_overwrites_temp(&code[target])
                && matches!(peephole[target], FusedPeephole::None)
            {
                skip_op[pc] = true;
            }
        }
    }
    if elide_prologue_end
        && let Some(prologue_pc) = plan.prologue_end
        && matches!(code.get(prologue_pc), Some(Op::FunctionPrologueEnd))
    {
        skip_op[prologue_pc] = true;
        plan.prologue_end = None;
    }

    let mut pc_start = Vec::with_capacity(len + 1);
    let mut next_pc = 0_usize;
    for &skipped in &skip_op {
        pc_start.push(next_pc);
        if !skipped {
            next_pc += 1;
        }
    }
    pc_start.push(next_pc);

    let mut insts = Vec::with_capacity(next_pc);
    let mut new_pc_scopes = Vec::with_capacity(next_pc);
    let mut tables = SideTables::default();
    let old_scopes = &plan.pc_scopes;
    let default_scope = old_scopes
        .first()
        .copied()
        .unwrap_or(crate::binding::ScopeId(0));

    let temp = |d: usize| -> u16 { (num_locals + d) as u16 };

    for (old_pc, op) in code.into_iter().enumerate() {
        if skip_op[old_pc] {
            continue;
        }
        let scope = old_scopes.get(old_pc).copied().unwrap_or(default_scope);
        let reachable = depths[old_pc];
        let effect = stack_effect(&op);
        let d = reachable.unwrap_or(effect.peek);
        let dummy_safe = reachable.is_some();

        let inst = match peephole[old_pc] {
            FusedPeephole::UpdateLocal { slot, op } => {
                RegInst::full(RegOp::UpdateLocal, encode_update_op(op), slot, 0, 0, 0)
            }
            FusedPeephole::UpdateGlobal {
                kind,
                slot,
                op: uop,
            } => {
                let Op::LoadGlobal(name) = op else {
                    unreachable!("verified UpdateGlobal head")
                };
                RegInst::full(
                    RegOp::UpdateGlobal,
                    encode_update_op(uop) | (kind << 2),
                    0,
                    slot,
                    0,
                    tables.intern_string(name),
                )
            }
            FusedPeephole::BinaryAssignLocal { dst, op: binop } => RegInst::full(
                RegOp::Binary,
                encode_binary_op(binop) | 0x80,
                dst,
                temp(d - 2),
                temp(d - 1),
                0,
            ),
            FusedPeephole::DiscardSetProp => {
                let mut lowered = lower_single_op(op, d, &temp, &pc_start, &mut tables);
                lowered.flags |= 0x80;
                lowered
            }
            FusedPeephole::DiscardCall => {
                let mut lowered = lower_single_op(op, d, &temp, &pc_start, &mut tables);
                lowered.flags |= 0x40;
                lowered
            }
            FusedPeephole::CallLocal {
                flags,
                callee_slot,
                arg0_slot,
                arg1_slot,
            } => RegInst::full(
                RegOp::CallLocal,
                flags,
                temp(d),
                callee_slot,
                arg0_slot,
                u32::from(arg1_slot),
            ),
            FusedPeephole::CallGlobal {
                flags,
                arg0_slot,
                arg1_slot,
            } => {
                let Op::LoadGlobal(name) = op else {
                    unreachable!("verified CallGlobal head")
                };
                RegInst::full(
                    RegOp::CallGlobal,
                    flags,
                    temp(d),
                    arg0_slot,
                    arg1_slot,
                    tables.intern_string(name),
                )
            }
            FusedPeephole::FusedGetProp {
                flags,
                assign_dst,
                obj_local,
                key_local,
            } => {
                let dst = if (flags & 0x80) != 0 {
                    assign_dst
                } else {
                    temp(d - 2)
                };
                let obj_reg = if (flags & 0x01) != 0 {
                    obj_local
                } else {
                    temp(d - 2)
                };
                let key_reg = if (flags & 0x02) != 0 {
                    key_local
                } else {
                    temp(d - 1)
                };
                RegInst::full(RegOp::GetProp, flags, dst, obj_reg, key_reg, 0)
            }
            FusedPeephole::FusedSetProp {
                extra_flags,
                obj_local,
                key_local,
                val_local,
            } => {
                let Op::SetProp { is_strict } = op else {
                    unreachable!("verified FusedSetProp")
                };
                let flags = u8::from(is_strict) | extra_flags;
                let dst = temp(d - 3);
                let val_reg = if (extra_flags & 0x04) != 0 {
                    val_local
                } else {
                    temp(d - 1)
                };
                if (extra_flags & 0x02) != 0 {
                    let packed = u32::from(obj_local) | (u32::from(key_local) << 16);
                    RegInst::full(RegOp::SetProp, flags, dst, 0, val_reg, packed)
                } else {
                    RegInst::full(RegOp::SetProp, flags, dst, temp(d - 2), val_reg, 0)
                }
            }
            FusedPeephole::FusedSetPropNamed {
                extra_flags,
                obj_local,
                val_local,
            } => {
                let mut lowered = lower_single_op(op, d, &temp, &pc_start, &mut tables);
                lowered.flags |= extra_flags;
                if (extra_flags & 0x02) != 0 {
                    lowered.b = obj_local;
                } else if (extra_flags & 0x04) != 0 {
                    lowered.b = NO_REG;
                }
                if (extra_flags & 0x08) != 0 {
                    lowered.c = val_local;
                }
                lowered
            }
            FusedPeephole::CompareJumpFalse { op, target_old_pc } => {
                let target = pc_start[target_old_pc];
                RegInst {
                    op: RegOp::CompareJumpFalse,
                    flags: encode_binary_op(op),
                    a: temp(d - 2),
                    b: temp(d - 2),
                    c: temp(d - 1),
                    imm: u32::try_from(target).expect("jump target u32"),
                }
            }
            FusedPeephole::CompareLocalsJumpFalse {
                lhs,
                rhs,
                op,
                target_old_pc,
            } => {
                let target = pc_start[target_old_pc];
                RegInst {
                    op: RegOp::CompareLocalsJumpFalse,
                    flags: encode_binary_op(op),
                    a: temp(d),
                    b: lhs,
                    c: rhs,
                    imm: u32::try_from(target).expect("jump target u32"),
                }
            }
            FusedPeephole::CompareLocalConstJumpFalse {
                lhs,
                const_idx,
                op,
                target_old_pc,
            } => {
                let target = pc_start[target_old_pc];
                RegInst {
                    op: RegOp::CompareLocalConstJumpFalse,
                    flags: encode_binary_op(op),
                    a: temp(d),
                    b: lhs,
                    c: const_idx,
                    imm: u32::try_from(target).expect("jump target u32"),
                }
            }
            FusedPeephole::CompareGlobalConstJumpFalse {
                const_idx,
                op: binop,
                target_old_pc,
            } => {
                let Op::LoadGlobal(name) = op else {
                    unreachable!("verified CompareGlobalConstJumpFalse head")
                };
                let str_idx = u16::try_from(tables.intern_string(name)).expect("global str u16");
                let target = pc_start[target_old_pc];
                RegInst {
                    op: RegOp::CompareGlobalConstJumpFalse,
                    flags: encode_binary_op(binop),
                    a: temp(d),
                    b: str_idx,
                    c: const_idx,
                    imm: u32::try_from(target).expect("jump target u32"),
                }
            }
            FusedPeephole::BinaryLocals {
                dst,
                lhs,
                rhs,
                op,
                assign_dst,
            } => RegInst {
                op: RegOp::BinaryLocals,
                flags: encode_binary_op(op) | if assign_dst { 0x80 } else { 0 },
                a: if assign_dst { dst } else { temp(d) },
                b: lhs,
                c: rhs,
                imm: 0,
            },
            FusedPeephole::BinaryLocalConst {
                dst,
                lhs,
                const_idx,
                op,
                assign_dst,
            } => RegInst {
                op: RegOp::BinaryLocalConst,
                flags: encode_binary_op(op) | if assign_dst { 0x80 } else { 0 },
                a: if assign_dst { dst } else { temp(d) },
                b: lhs,
                c: const_idx,
                imm: 0,
            },
            FusedPeephole::BinaryGlobal {
                rhs_kind,
                rhs_idx,
                op: binop,
            } => {
                let Op::LoadGlobal(lhs_name) = op else {
                    unreachable!("verified BinaryGlobal head")
                };
                let lhs_str =
                    u16::try_from(tables.intern_string(lhs_name)).expect("global lhs str u16");
                let c_val = if rhs_kind == 0 {
                    let rhs_name = std::mem::take(&mut fused_global_rhs[rhs_idx as usize]);
                    u16::try_from(tables.intern_string(rhs_name)).expect("global rhs str u16")
                } else {
                    rhs_idx
                };
                RegInst {
                    op: RegOp::BinaryGlobal,
                    flags: encode_binary_op(binop) | (rhs_kind << 5),
                    a: temp(d),
                    b: lhs_str,
                    c: c_val,
                    imm: 0,
                }
            }
            FusedPeephole::StoreConstLocal {
                slot,
                const_idx,
                assign,
            } => RegInst::full(
                RegOp::StoreConstLocal,
                u8::from(assign),
                slot,
                0,
                0,
                const_idx,
            ),
            FusedPeephole::GetThisPropNamed { fused_idx } => {
                let site = fused_this_gets[fused_idx as usize]
                    .take()
                    .expect("fused this get site");
                let site_idx =
                    u32::try_from(tables.named_get_sites.len()).expect("named get table overflow");
                tables.named_get_sites.push(site);
                RegInst::op_a_imm(RegOp::GetThisPropNamed, temp(d), site_idx)
            }
            FusedPeephole::GetThisMethodNamed { fused_idx } => {
                let site = fused_this_gets[fused_idx as usize]
                    .take()
                    .expect("fused this method site");
                let site_idx =
                    u32::try_from(tables.named_get_sites.len()).expect("named get table overflow");
                tables.named_get_sites.push(site);
                RegInst::op_a_imm(RegOp::GetThisMethodNamed, temp(d), site_idx)
            }
            FusedPeephole::GetMethodNamed {
                local_slot,
                fused_idx,
            } => {
                let site = fused_this_gets[fused_idx as usize]
                    .take()
                    .expect("fused method site");
                let site_idx =
                    u32::try_from(tables.named_get_sites.len()).expect("named get table overflow");
                tables.named_get_sites.push(site);
                if local_slot != NO_REG {
                    RegInst::full(
                        RegOp::GetMethodNamed,
                        0,
                        temp(d),
                        NO_REG,
                        local_slot,
                        site_idx,
                    )
                } else {
                    RegInst::full(
                        RegOp::GetMethodNamed,
                        0,
                        temp(d),
                        temp(d - 1),
                        NO_REG,
                        site_idx,
                    )
                }
            }
            FusedPeephole::None => {
                if !dummy_safe
                    && !matches!(
                        op,
                        Op::NewFunction { .. }
                            | Op::NewClass { .. }
                            | Op::GetPropNamed { .. }
                            | Op::SetPropNamed { .. }
                            | Op::CallDirectEval { .. }
                            | Op::CallDirectEvalSpread { .. }
                            | Op::FunctionPrologueEnd
                            | Op::BindingBoundary { .. }
                            | Op::NewTemplateObject { .. }
                            | Op::NewRegExp { .. }
                    )
                {
                    RegInst::new(RegOp::Unreachable)
                } else {
                    let safe_temp = |idx: usize| -> u16 {
                        let reg = num_locals + idx;
                        if reg < num_registers as usize {
                            reg as u16
                        } else {
                            0
                        }
                    };
                    let t = |idx: usize| -> u16 {
                        if dummy_safe {
                            temp(idx)
                        } else {
                            safe_temp(idx)
                        }
                    };
                    lower_single_op(op, d, &t, &pc_start, &mut tables)
                }
            }
        };

        insts.push(inst);
        new_pc_scopes.push(scope);
    }

    for site in &mut plan.references.sites {
        site.start = pc_start[site.start];
    }
    for life in &mut plan.references.lifetimes {
        life.start = pc_start[life.start];
        life.end = pc_start[life.end];
    }
    for event in &mut plan.references.events {
        event.pc = pc_start[event.pc];
    }
    for site in &mut plan.exposure.sites {
        site.pc = pc_start[site.pc];
    }
    plan.prologue_end = plan.prologue_end.map(|pc| pc_start[pc]);
    if !old_scopes.is_empty() {
        plan.pc_scopes = new_pc_scopes.into_boxed_slice();
    }
    plan.validate(num_locals, insts.len());

    let written_ranges = compute_written_ranges(locals, plan, &insts, &tables, num_registers);

    let global_caches: Box<[GlobalBindingCache]> = tables
        .strings
        .iter()
        .map(|name| GlobalBindingCache::new(name, locals, global_scope))
        .collect::<Vec<_>>()
        .into_boxed_slice();
    let local_global_caches: Box<[Option<GlobalBindingCache>]> = if global_scope {
        locals
            .iter()
            .map(|local| {
                (local.hoisted
                    && !local.parameter
                    && !local.compiler_temporary
                    && !local.hoisted_function)
                    .then(|| GlobalBindingCache::new(&local.name, locals, true))
            })
            .collect::<Vec<_>>()
            .into_boxed_slice()
    } else {
        Box::default()
    };
    let strings = tables.strings.into_boxed_slice();
    debug_assert_eq!(strings.len(), global_caches.len());

    RegCode {
        insts: insts.into_boxed_slice(),
        num_locals: num_locals_u16,
        num_registers,
        written_ranges,
        strings,
        global_caches,
        local_global_caches,
        append_strings: tables.append_strings.into_boxed_slice(),
        append_globals: tables.append_globals.into_boxed_slice(),
        with_sites: tables.with_sites.into_boxed_slice(),
        named_get_sites: tables.named_get_sites.into_boxed_slice(),
        named_set_sites: tables.named_set_sites.into_boxed_slice(),
        arrays: tables.arrays.into_boxed_slice(),
        const_arrays: tables.const_arrays.into_boxed_slice(),
        templates: tables.templates.into_boxed_slice(),
        regexps: tables.regexps.into_boxed_slice(),
        object_shapes: tables.object_shapes.into_boxed_slice(),
        enum_caches: tables.enum_caches.into_boxed_slice(),
        object_rests: tables.object_rests.into_boxed_slice(),
        functions: tables.functions.into_boxed_slice(),
        classes: tables.classes.into_boxed_slice(),
        iter_scopes: tables.iter_scopes.into_boxed_slice(),
        try_handlers: tables.try_handlers.into_boxed_slice(),
    }
}

#[cfg(test)]
mod tests;
