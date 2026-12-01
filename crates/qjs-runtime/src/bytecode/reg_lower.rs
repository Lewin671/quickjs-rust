//! Worklist abstract-interpretation stack verifier and register bytecode lowerer.
//!
//! Every [`Bytecode`] lowers its transient stack [`Op`] stream through
//! [`verify_and_lower`] at the end of compilation. Reachable control-flow paths
//! and exception handlers are verified to agree on exact operand-stack depths
//! without underflow, mapping stack depth `d` to contiguous register
//! `num_locals + d`. No `Vec<Op>` interpreter remains at runtime.

use std::collections::HashMap;
use std::rc::Rc;

use qjs_ast::BinaryOp;

use super::binding_plan::BindingPlan;
use super::global_binding_cache::GlobalBindingCache;
use super::ir::{Local, Op, decode_index_receiver};
use super::reg_code::{
    AppendGlobalSite, FunctionTemplate, NO_REG, NamedGetSite, NamedSetSite, RegCode, RegInst,
    RegOp, TemplateSite, TryHandlerDef, WithIdentSite, encode_binary_op, encode_computed_name_kind,
    encode_object_property_meta, encode_unary_op, encode_update_op,
};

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

#[derive(Default)]
struct SideTables {
    string_pool: HashMap<String, u32>,
    strings: Vec<String>,
    append_string_pool: HashMap<crate::JsString, u32>,
    append_strings: Vec<crate::JsString>,
    append_globals: Vec<AppendGlobalSite>,
    with_sites: Vec<WithIdentSite>,
    named_get_sites: Vec<NamedGetSite>,
    named_set_sites: Vec<NamedSetSite>,
    arrays: Vec<Box<[super::ir::ArrayElementKind]>>,
    const_arrays: Vec<Rc<[crate::Value]>>,
    templates: Vec<TemplateSite>,
    object_shapes: Vec<Rc<crate::value::ObjectLiteralShape>>,
    enum_caches: Vec<super::enumerate_keys_cache::EnumerateKeysCache>,
    object_rests: Vec<Box<[super::ir::ObjectRestExclusion]>>,
    functions: Vec<FunctionTemplate>,
    classes: Vec<Rc<super::ir::ClassDefinition>>,
    iter_scopes: Vec<Box<[usize]>>,
    try_handlers: Vec<TryHandlerDef>,
}

impl SideTables {
    fn intern_string(&mut self, text: String) -> u32 {
        if let Some(&idx) = self.string_pool.get(&text) {
            return idx;
        }
        let idx = u32::try_from(self.strings.len()).expect("string table overflow");
        self.string_pool.insert(text.clone(), idx);
        self.strings.push(text);
        idx
    }

    fn intern_append_string(&mut self, text: crate::JsString) -> u32 {
        if let Some(&idx) = self.append_string_pool.get(&text) {
            return idx;
        }
        let idx = u32::try_from(self.append_strings.len()).expect("append string table overflow");
        self.append_string_pool.insert(text.clone(), idx);
        self.append_strings.push(text);
        idx
    }

    fn push_with_site(
        &mut self,
        name: String,
        slot: Option<usize>,
        object_slot: usize,
        is_strict: bool,
    ) -> u32 {
        let idx = u32::try_from(self.with_sites.len()).expect("with site table overflow");
        self.with_sites.push(WithIdentSite {
            name,
            slot,
            object_slot,
            is_strict,
        });
        idx
    }
}

pub(super) fn verify_and_lower(
    code: Vec<Op>,
    plan: &mut BindingPlan,
    locals: &[Local],
    global_scope: bool,
    num_constants: usize,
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
        if event.pc < len {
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
        StoreConstLocal {
            slot: u16,
            const_idx: u32,
            assign: bool,
        },
        GetThisPropNamed {
            fused_idx: u32,
        },
    }

    // Decide verified multi-op peepholes before computing final PC map.
    let can_fast_local = |slot: usize| -> bool {
        slot < 128
            && locals
                .get(slot)
                .is_some_and(|l| !l.is_received_upvalue() && !l.sloppy_global_fallback)
    };
    let mut peephole = vec![FusedPeephole::None; len];
    let mut skip_op = vec![false; len];
    let mut fused_this_gets: Vec<Option<NamedGetSite>> = Vec::new();
    let mut pc = 0_usize;
    while pc < len {
        if depths[pc].is_none() {
            pc += 1;
            continue;
        }
        if pc + 3 < len
            && !has_reference_event[pc]
            && !pinned[pc + 1]
            && !pinned[pc + 2]
            && !pinned[pc + 3]
            && let (Op::LoadLocal(lhs), Op::ToNumeric, Op::Update(uop), Op::AssignLocal(dst_slot)) =
                (&code[pc], &code[pc + 1], &code[pc + 2], &code[pc + 3])
            && lhs == dst_slot
            && can_fast_local(*lhs)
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
        if pc + 4 < len
            && !has_reference_event[pc]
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
            && can_fast_local(*lhs)
            && can_fast_local(*rhs)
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
            && can_fast_local(*lhs)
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
        if pc + 2 < len
            && !has_reference_event[pc]
            && !pinned[pc + 1]
            && !pinned[pc + 2]
            && let (Op::LoadLocal(lhs), Op::LoadLocal(rhs), Op::Binary(binop)) =
                (&code[pc], &code[pc + 1], &code[pc + 2])
            && can_fast_local(*lhs)
            && can_fast_local(*rhs)
        {
            if pc + 3 < len
                && !pinned[pc + 3]
                && let Op::AssignLocal(dst_slot) = &code[pc + 3]
                && can_fast_local(*dst_slot)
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
            && can_fast_local(*lhs)
            && *c_idx <= u16::MAX as usize
        {
            if pc + 3 < len
                && !pinned[pc + 3]
                && let Op::AssignLocal(dst_slot) = &code[pc + 3]
                && can_fast_local(*dst_slot)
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
                (Op::LoadConst(c_idx), Op::AssignLocal(slot)) if can_fast_local(*slot) => {
                    peephole[pc] = FusedPeephole::StoreConstLocal {
                        slot: *slot as u16,
                        const_idx: *c_idx as u32,
                        assign: true,
                    };
                    skip_op[pc + 1] = true;
                    pc += 2;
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
            // Relational/equality operators always yield a Boolean primitive, so
            // an unpinned Pop on the fallthrough arm holds no heap reference.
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
            if immediately_overwrites_temp(&code[pc + 1])
                && matches!(peephole[pc + 1], FusedPeephole::None)
            {
                skip_op[pc] = true;
            } else if let Op::Jump(target) = code[pc + 1]
                && target < len
                && immediately_overwrites_temp(&code[target])
                && matches!(peephole[target], FusedPeephole::None)
            {
                skip_op[pc] = true;
            }
        }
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
        // Unreachable instructions still lower nested functions/classes and
        // exposure opcodes with safe dummy temporary registers (at depth
        // `max_depth.max(4)` clamped or `effect.peek`), then guard execution
        // if somehow jumped to.
        let effect = stack_effect(&op);
        let d = reachable.unwrap_or(effect.peek);
        let dummy_safe = reachable.is_some();

        let inst = match peephole[old_pc] {
            FusedPeephole::UpdateLocal { slot, op } => {
                RegInst::full(RegOp::UpdateLocal, encode_update_op(op), slot, 0, 0, 0)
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

    let global_caches: Box<[GlobalBindingCache]> = tables
        .strings
        .iter()
        .map(|name| GlobalBindingCache::new(name, locals, global_scope))
        .collect::<Vec<_>>()
        .into_boxed_slice();
    let strings = tables.strings.into_boxed_slice();
    debug_assert_eq!(strings.len(), global_caches.len());

    RegCode {
        insts: insts.into_boxed_slice(),
        num_locals: num_locals_u16,
        num_registers,
        strings,
        global_caches,
        append_strings: tables.append_strings.into_boxed_slice(),
        append_globals: tables.append_globals.into_boxed_slice(),
        with_sites: tables.with_sites.into_boxed_slice(),
        named_get_sites: tables.named_get_sites.into_boxed_slice(),
        named_set_sites: tables.named_set_sites.into_boxed_slice(),
        arrays: tables.arrays.into_boxed_slice(),
        const_arrays: tables.const_arrays.into_boxed_slice(),
        templates: tables.templates.into_boxed_slice(),
        object_shapes: tables.object_shapes.into_boxed_slice(),
        enum_caches: tables.enum_caches.into_boxed_slice(),
        object_rests: tables.object_rests.into_boxed_slice(),
        functions: tables.functions.into_boxed_slice(),
        classes: tables.classes.into_boxed_slice(),
        iter_scopes: tables.iter_scopes.into_boxed_slice(),
        try_handlers: tables.try_handlers.into_boxed_slice(),
    }
}

fn lower_single_op(
    op: Op,
    d: usize,
    t: &dyn Fn(usize) -> u16,
    pc_start: &[usize],
    tables: &mut SideTables,
) -> RegInst {
    match op {
        Op::BindingBoundary { event, cleanup } => RegInst::full(
            RegOp::BindingBoundary,
            u8::from(cleanup) | (u8::from(event.is_some()) << 1),
            0,
            0,
            0,
            event.unwrap_or(0) as u32,
        ),
        Op::LoadConst(index) => RegInst::op_a_imm(RegOp::LoadConst, t(d), index as u32),
        Op::Pop => RegInst::op_a(RegOp::ClearReg, t(d - 1)),
        Op::Dup => RegInst::op_ab(RegOp::Dup, t(d), t(d - 1)),
        Op::LoadLocal(slot) => RegInst::op_ab(RegOp::LoadLocal, t(d), slot as u16),
        Op::LoadLocalOrUndefined(slot) => {
            RegInst::op_ab(RegOp::LoadLocalOrUndefined, t(d), slot as u16)
        }
        Op::StoreLocal(slot) => RegInst::op_ab(RegOp::StoreLocal, slot as u16, t(d - 1)),
        Op::AssignLocal(slot) => RegInst::op_ab(RegOp::AssignLocal, slot as u16, t(d - 1)),
        Op::ClearLocal(slot) => RegInst::op_a(RegOp::ClearLocal, slot as u16),
        Op::LoadThis => RegInst::op_a(RegOp::LoadThis, t(d)),
        Op::LoadNewTarget => RegInst::op_a(RegOp::LoadNewTarget, t(d)),
        Op::AppendStringLiteralLocal {
            slot,
            value,
            discard,
        } => {
            let str_idx = tables.intern_append_string(value);
            RegInst::full(
                RegOp::AppendStringLiteralLocal,
                u8::from(discard),
                if discard { NO_REG } else { t(d) },
                slot as u16,
                0,
                str_idx,
            )
        }
        Op::AppendStringLiteralGlobal {
            name,
            value,
            is_strict,
            discard,
        } => {
            let idx =
                u32::try_from(tables.append_globals.len()).expect("append global table overflow");
            tables.append_globals.push(AppendGlobalSite { name, value });
            RegInst::full(
                RegOp::AppendStringLiteralGlobal,
                u8::from(is_strict) | (u8::from(discard) << 1),
                if discard { NO_REG } else { t(d) },
                0,
                0,
                idx,
            )
        }
        Op::DefineGlobalVar(name) => {
            RegInst::op_a_imm(RegOp::DefineGlobalVar, t(d - 1), tables.intern_string(name))
        }
        Op::LoadGlobal(name) => {
            RegInst::op_a_imm(RegOp::LoadGlobal, t(d), tables.intern_string(name))
        }
        Op::StoreGlobalStrict(name) => RegInst::op_a_imm(
            RegOp::StoreGlobalStrict,
            t(d - 1),
            tables.intern_string(name),
        ),
        Op::StoreGlobalSloppy { slot, name } => RegInst::op_ab_imm(
            RegOp::StoreGlobalSloppy,
            t(d - 1),
            slot as u16,
            tables.intern_string(name),
        ),
        Op::StoreLocalOrGlobalSloppy { slot, name } => RegInst::op_ab_imm(
            RegOp::StoreLocalOrGlobalSloppy,
            t(d - 1),
            slot as u16,
            tables.intern_string(name),
        ),
        Op::TypeofGlobal(name) => {
            RegInst::op_a_imm(RegOp::TypeofGlobal, t(d), tables.intern_string(name))
        }
        Op::DeleteIdent(name) => {
            RegInst::op_a_imm(RegOp::DeleteIdent, t(d), tables.intern_string(name))
        }
        Op::EnterWith => RegInst::op_a(RegOp::EnterWith, t(d - 1)),
        Op::ExitWith => RegInst::new(RegOp::ExitWith),
        Op::LoadIdentWith {
            name,
            slot,
            is_strict,
        } => RegInst::op_a_imm(
            RegOp::LoadIdentWith,
            t(d),
            tables.push_with_site(name, slot, 0, is_strict),
        ),
        Op::ResolveIdentWith {
            name,
            slot,
            object_slot,
        } => RegInst::op_imm(
            RegOp::ResolveIdentWith,
            tables.push_with_site(name, slot, object_slot, false),
        ),
        Op::LoadResolvedIdentWith {
            name,
            slot,
            object_slot,
            is_strict,
        } => RegInst::op_a_imm(
            RegOp::LoadResolvedIdentWith,
            t(d),
            tables.push_with_site(name, slot, object_slot, is_strict),
        ),
        Op::StoreIdentWith {
            name,
            slot,
            is_strict,
        } => RegInst::op_a_imm(
            RegOp::StoreIdentWith,
            t(d - 1),
            tables.push_with_site(name, slot, 0, is_strict),
        ),
        Op::StoreResolvedIdentWith {
            name,
            slot,
            object_slot,
            is_strict,
        } => RegInst::op_a_imm(
            RegOp::StoreResolvedIdentWith,
            t(d - 1),
            tables.push_with_site(name, slot, object_slot, is_strict),
        ),
        Op::TypeofIdentWith { name, slot } => RegInst::op_a_imm(
            RegOp::TypeofIdentWith,
            t(d),
            tables.push_with_site(name, slot, 0, false),
        ),
        Op::DeleteIdentWith { name, slot } => RegInst::op_a_imm(
            RegOp::DeleteIdentWith,
            t(d),
            tables.push_with_site(name, slot, 0, false),
        ),
        Op::NewArray { elements } => {
            let count = elements
                .iter()
                .filter(|el| !matches!(el, super::ir::ArrayElementKind::Elision))
                .count();
            let idx = u32::try_from(tables.arrays.len()).expect("array table overflow");
            tables.arrays.push(elements.into_boxed_slice());
            RegInst::op_ab_imm(
                RegOp::NewArray,
                t(d - count),
                u16::try_from(count).expect("array element count u16"),
                idx,
            )
        }
        Op::NewConstArray(values) => {
            let idx = u32::try_from(tables.const_arrays.len()).expect("const array table overflow");
            tables.const_arrays.push(values);
            RegInst::op_a_imm(RegOp::NewConstArray, t(d), idx)
        }
        Op::ExtendArray { elements } => {
            let count = elements
                .iter()
                .filter(|el| !matches!(el, super::ir::ArrayElementKind::Elision))
                .count();
            let idx = u32::try_from(tables.arrays.len()).expect("array table overflow");
            tables.arrays.push(elements.into_boxed_slice());
            RegInst::op_ab_imm(
                RegOp::ExtendArray,
                t(d - 1 - count),
                u16::try_from(count).expect("array element count u16"),
                idx,
            )
        }
        Op::NewTemplateObject { site, cooked, raw } => {
            let idx = u32::try_from(tables.templates.len()).expect("template table overflow");
            tables.templates.push(TemplateSite {
                site,
                cooked: cooked.into_boxed_slice(),
                raw: raw.into_boxed_slice(),
            });
            RegInst::op_a_imm(RegOp::NewTemplateObject, t(d), idx)
        }
        Op::NewObjectLiteral => RegInst::op_a(RegOp::NewObjectLiteral, t(d)),
        Op::NewObjectDataLiteral { shape } => {
            let count = shape.input_len();
            let idx =
                u32::try_from(tables.object_shapes.len()).expect("object shape table overflow");
            tables.object_shapes.push(shape);
            RegInst::op_ab_imm(
                RegOp::NewObjectDataLiteral,
                t(d - count),
                u16::try_from(count).expect("object shape count u16"),
                idx,
            )
        }
        Op::EnterDisposableScope => RegInst::new(RegOp::EnterDisposableScope),
        Op::RegisterDisposable => RegInst::op_a(RegOp::RegisterDisposable, t(d - 1)),
        Op::RegisterAsyncDisposable => RegInst::op_a(RegOp::RegisterAsyncDisposable, t(d - 1)),
        Op::DisposeScope => RegInst::new(RegOp::DisposeScope),
        Op::DisposeAsyncStep => RegInst::op_a(RegOp::DisposeAsyncStep, t(d)),
        Op::DisposeAsyncRejected => RegInst::op_a(RegOp::DisposeAsyncRejected, t(d - 1)),
        Op::SetComputedFunctionName(kind) => RegInst::full(
            RegOp::SetComputedFunctionName,
            encode_computed_name_kind(kind),
            t(d - 2),
            t(d - 1),
            0,
            0,
        ),
        Op::DefineObjectProperty(meta) => RegInst::full(
            RegOp::DefineObjectProperty,
            encode_object_property_meta(meta),
            t(d - 3),
            t(d - 2),
            t(d - 1),
            0,
        ),
        Op::CopyObjectSpread => RegInst::op_ab(RegOp::CopyObjectSpread, t(d - 2), t(d - 1)),
        Op::EnumerateKeys { cache } => {
            let idx = u32::try_from(tables.enum_caches.len()).expect("enum cache overflow");
            tables.enum_caches.push(cache);
            RegInst::op_ab_imm(RegOp::EnumerateKeys, t(d - 1), t(d - 1), idx)
        }
        Op::ForInKeyIsEnumerable => {
            RegInst::op_abc(RegOp::ForInKeyIsEnumerable, t(d - 2), t(d - 2), t(d - 1))
        }
        Op::GetPropNamed { key, name, cache } => {
            let fused_local = cache.local_slot().is_some();
            let idx =
                u32::try_from(tables.named_get_sites.len()).expect("named get table overflow");
            tables
                .named_get_sites
                .push(NamedGetSite::new(key, name, cache));
            RegInst::op_ab_imm(
                RegOp::GetPropNamed,
                if fused_local { t(d) } else { t(d - 1) },
                if fused_local { NO_REG } else { t(d - 1) },
                idx,
            )
        }
        Op::GetPropIndex(encoded) => {
            let (index, local_slot) = decode_index_receiver(encoded);
            let fused = local_slot.map(|s| u16::try_from(s).expect("local receiver u16"));
            RegInst::full(
                RegOp::GetPropIndex,
                0,
                if fused.is_some() { t(d) } else { t(d - 1) },
                if fused.is_some() { NO_REG } else { t(d - 1) },
                fused.unwrap_or(NO_REG),
                u32::try_from(index).expect("property index u32"),
            )
        }
        Op::GetProp => RegInst::op_abc(RegOp::GetProp, t(d - 2), t(d - 2), t(d - 1)),
        Op::SetProp { is_strict } => RegInst::full(
            RegOp::SetProp,
            u8::from(is_strict),
            t(d - 3),
            t(d - 2),
            t(d - 1),
            0,
        ),
        Op::SetPropNamed {
            key,
            name,
            cache,
            is_strict,
        } => {
            let idx =
                u32::try_from(tables.named_set_sites.len()).expect("named set table overflow");
            tables
                .named_set_sites
                .push(NamedSetSite { key, name, cache });
            RegInst::full(
                RegOp::SetPropNamed,
                u8::from(is_strict),
                t(d - 2),
                t(d - 2),
                t(d - 1),
                idx,
            )
        }
        Op::SetPropIndex { index, is_strict } => RegInst::full(
            RegOp::SetPropIndex,
            u8::from(is_strict),
            t(d - 2),
            t(d - 2),
            t(d - 1),
            u32::try_from(index).expect("property index u32"),
        ),
        Op::GetPrivate(name) => RegInst::op_ab_imm(
            RegOp::GetPrivate,
            t(d - 1),
            t(d - 1),
            tables.intern_string(name),
        ),
        Op::SetPrivate(name) => RegInst::full(
            RegOp::SetPrivate,
            0,
            t(d - 2),
            t(d - 2),
            t(d - 1),
            tables.intern_string(name),
        ),
        Op::PrivateIn(name) => RegInst::op_ab_imm(
            RegOp::PrivateIn,
            t(d - 1),
            t(d - 1),
            tables.intern_string(name),
        ),
        Op::DeleteProp { is_strict } => RegInst::full(
            RegOp::DeleteProp,
            u8::from(is_strict),
            t(d - 2),
            t(d - 2),
            t(d - 1),
            0,
        ),
        Op::GetIterator => RegInst::op_ab(RegOp::GetIterator, t(d - 1), t(d - 1)),
        Op::GetAsyncIterator => RegInst::op_ab(RegOp::GetAsyncIterator, t(d - 1), t(d - 1)),
        Op::AsyncIteratorComplete { done_slot } => RegInst::op_abc(
            RegOp::AsyncIteratorComplete,
            t(d - 1),
            t(d - 1),
            done_slot as u16,
        ),
        Op::IteratorStep { done_slot } => RegInst::full(
            RegOp::IteratorStep,
            0,
            t(d - 2),
            t(d - 2),
            t(d - 1),
            done_slot as u32,
        ),
        Op::IteratorRest { done_slot } => RegInst::full(
            RegOp::IteratorRest,
            0,
            t(d - 2),
            t(d - 2),
            t(d - 1),
            done_slot as u32,
        ),
        Op::IteratorClose { swallow } => {
            RegInst::full(RegOp::IteratorClose, u8::from(swallow), t(d - 1), 0, 0, 0)
        }
        Op::ObjectRestExcluding { excluded } => {
            let idx = u32::try_from(tables.object_rests.len()).expect("object rest table overflow");
            tables.object_rests.push(excluded.into_boxed_slice());
            RegInst::op_ab_imm(RegOp::ObjectRestExcluding, t(d - 1), t(d - 1), idx)
        }
        Op::RequireObjectCoercible => RegInst::op_a(RegOp::RequireObjectCoercible, t(d - 1)),
        Op::RequireCallable => RegInst::op_a(RegOp::RequireCallable, t(d - 1)),
        Op::Call(argc) => RegInst::op_ab_imm(
            RegOp::Call,
            t(d - argc - 1),
            t(d - argc - 1),
            u32::try_from(argc).expect("call argc u32"),
        ),
        Op::CallDirectEval { argc, is_strict } => RegInst::full(
            RegOp::CallDirectEval,
            u8::from(is_strict),
            t(d - argc - 1),
            t(d - argc - 1),
            0,
            u32::try_from(argc).expect("eval argc u32"),
        ),
        Op::CallSpread => RegInst::op_abc(RegOp::CallSpread, t(d - 2), t(d - 2), t(d - 1)),
        Op::CallDirectEvalSpread { is_strict } => RegInst::full(
            RegOp::CallDirectEvalSpread,
            u8::from(is_strict),
            t(d - 2),
            t(d - 2),
            t(d - 1),
            0,
        ),
        Op::CallResolved(argc) => RegInst::op_ab_imm(
            RegOp::CallResolved,
            t(d - argc - 2),
            t(d - argc - 2),
            u32::try_from(argc).expect("call argc u32"),
        ),
        Op::CallResolvedGuardedMathUnary => {
            RegInst::op_ab(RegOp::CallResolvedGuardedMathUnary, t(d - 3), t(d - 3))
        }
        Op::CallResolvedSpread => {
            RegInst::op_abc(RegOp::CallResolvedSpread, t(d - 3), t(d - 3), t(d - 2))
        }
        Op::New(argc) => RegInst::op_ab_imm(
            RegOp::New,
            t(d - argc - 1),
            t(d - argc - 1),
            u32::try_from(argc).expect("construct argc u32"),
        ),
        Op::NewSpread => RegInst::op_abc(RegOp::NewSpread, t(d - 2), t(d - 2), t(d - 1)),
        Op::SuperCall(argc) => RegInst::op_ab_imm(
            RegOp::SuperCall,
            t(d - argc),
            t(d - argc),
            u32::try_from(argc).expect("super call argc u32"),
        ),
        Op::SuperCallSpread => RegInst::op_ab(RegOp::SuperCallSpread, t(d - 1), t(d - 1)),
        Op::NewFunction {
            name,
            has_name_binding,
            params,
            local_names,
            lexical_captures,
            bytecode,
            constructable,
            is_strict,
            lexical_this,
            lexical_arguments,
            is_generator,
            is_async,
            source_text,
        } => {
            let idx = u32::try_from(tables.functions.len()).expect("function table overflow");
            tables.functions.push(FunctionTemplate {
                name,
                has_name_binding,
                params,
                local_names,
                lexical_captures: lexical_captures.into_boxed_slice(),
                bytecode,
                constructable,
                is_strict,
                lexical_this,
                lexical_arguments,
                is_generator,
                is_async,
                source_text,
            });
            RegInst::op_a_imm(RegOp::NewFunction, t(d), idx)
        }
        Op::NewClass { definition } => {
            let idx = u32::try_from(tables.classes.len()).expect("class table overflow");
            tables.classes.push(definition);
            RegInst::op_imm(RegOp::NewClass, idx)
        }
        Op::BeginClass { has_heritage } => RegInst::full(
            RegOp::BeginClass,
            u8::from(has_heritage),
            if has_heritage { t(d - 1) } else { NO_REG },
            0,
            0,
            0,
        ),
        Op::DefineClassElement {
            index,
            computed_key,
        } => RegInst::full(
            RegOp::DefineClassElement,
            u8::from(computed_key),
            if computed_key { t(d - 1) } else { NO_REG },
            0,
            0,
            u32::try_from(index).expect("class element index u32"),
        ),
        Op::FinishClass => RegInst::op_a(RegOp::FinishClass, t(d)),
        Op::SuperGet { key } => RegInst::op_a_imm(RegOp::SuperGet, t(d), tables.intern_string(key)),
        Op::SuperReference => RegInst::op_a(RegOp::SuperReference, t(d)),
        Op::SuperGetComputed => RegInst::op_a(RegOp::SuperGetComputed, t(d - 3)),
        Op::SuperSet { key, is_strict } => RegInst::full(
            RegOp::SuperSet,
            u8::from(is_strict),
            t(d - 1),
            t(d - 1),
            0,
            tables.intern_string(key),
        ),
        Op::SuperSetComputed { is_strict } => RegInst::full(
            RegOp::SuperSetComputed,
            u8::from(is_strict),
            t(d - 4),
            0,
            0,
            0,
        ),
        Op::SuperMethod { key } => {
            RegInst::op_a_imm(RegOp::SuperMethod, t(d), tables.intern_string(key))
        }
        Op::SuperMethodComputed => RegInst::op_a(RegOp::SuperMethodComputed, t(d - 3)),
        Op::Typeof => RegInst::op_ab(RegOp::Typeof, t(d - 1), t(d - 1)),
        Op::ToString => RegInst::op_ab(RegOp::ToString, t(d - 1), t(d - 1)),
        Op::ToPropertyKey => RegInst::op_ab(RegOp::ToPropertyKey, t(d - 1), t(d - 1)),
        Op::ToPropertyKeyForAccess => {
            RegInst::op_ab(RegOp::ToPropertyKeyForAccess, t(d - 1), t(d - 1))
        }
        Op::ToNumeric => RegInst::op_ab(RegOp::ToNumeric, t(d - 1), t(d - 1)),
        Op::Unary(unary) => RegInst::full(
            RegOp::Unary,
            encode_unary_op(unary),
            t(d - 1),
            t(d - 1),
            0,
            0,
        ),
        Op::Update(update) => RegInst::full(
            RegOp::Update,
            encode_update_op(update),
            t(d - 1),
            t(d - 1),
            0,
            0,
        ),
        Op::Binary(binary) => RegInst::full(
            RegOp::Binary,
            encode_binary_op(binary),
            t(d - 2),
            t(d - 2),
            t(d - 1),
            0,
        ),
        Op::Jump(target) => RegInst::op_imm(
            RegOp::Jump,
            u32::try_from(pc_start[target]).expect("jump target u32"),
        ),
        Op::JumpIfFalse(target) => RegInst::op_a_imm(
            RegOp::JumpIfFalse,
            t(d - 1),
            u32::try_from(pc_start[target]).expect("jump target u32"),
        ),
        Op::JumpIfTrue(target) => RegInst::op_a_imm(
            RegOp::JumpIfTrue,
            t(d - 1),
            u32::try_from(pc_start[target]).expect("jump target u32"),
        ),
        Op::JumpIfNotNullish(target) => RegInst::op_a_imm(
            RegOp::JumpIfNotNullish,
            t(d - 1),
            u32::try_from(pc_start[target]).expect("jump target u32"),
        ),
        Op::AbruptJump(target) => RegInst::op_imm(
            RegOp::AbruptJump,
            u32::try_from(pc_start[target]).expect("abrupt jump target u32"),
        ),
        Op::FreshIterationScope(slots) => {
            let idx = u32::try_from(tables.iter_scopes.len()).expect("iter scope table overflow");
            tables.iter_scopes.push(slots.into_boxed_slice());
            RegInst::op_imm(RegOp::FreshIterationScope, idx)
        }
        Op::EnterTry {
            catch,
            finally,
            end,
            catch_scope,
            cleanup_slots,
        } => {
            let idx = u32::try_from(tables.try_handlers.len()).expect("try handler table overflow");
            tables.try_handlers.push(TryHandlerDef {
                catch: catch.map(|pc| pc_start[pc]),
                finally: finally.map(|pc| pc_start[pc]),
                end: pc_start[end],
                catch_scope,
                cleanup_slots: cleanup_slots.into_boxed_slice(),
            });
            RegInst::op_a_imm(RegOp::EnterTry, t(d), idx)
        }
        Op::ExitTry => RegInst::new(RegOp::ExitTry),
        Op::BeginFinally(end) => RegInst::op_imm(
            RegOp::BeginFinally,
            u32::try_from(pc_start[end]).expect("finally end u32"),
        ),
        Op::EndFinally => RegInst::new(RegOp::EndFinally),
        Op::Return => RegInst::op_a(RegOp::Return, t(d - 1)),
        Op::Throw => RegInst::op_a(RegOp::Throw, t(d - 1)),
        Op::ThrowReferenceError(message) => {
            RegInst::op_imm(RegOp::ThrowReferenceError, tables.intern_string(message))
        }
        Op::FunctionPrologueEnd => RegInst::new(RegOp::FunctionPrologueEnd),
        Op::Yield => RegInst::op_a(RegOp::Yield, t(d - 1)),
        Op::Await => RegInst::op_a(RegOp::Await, t(d - 1)),
        Op::YieldDelegate {
            iterator_slot,
            next_slot,
            async_delegate,
        } => RegInst::full(
            RegOp::YieldDelegate,
            u8::from(async_delegate),
            t(d - 1),
            iterator_slot as u16,
            next_slot as u16,
            0,
        ),
        Op::ImportCall { has_options } => RegInst::full(
            RegOp::ImportCall,
            u8::from(has_options),
            if has_options { t(d - 2) } else { t(d - 1) },
            if has_options { t(d - 1) } else { NO_REG },
            0,
            0,
        ),
        Op::ImportMeta => RegInst::op_a(RegOp::ImportMeta, t(d)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Value;
    use crate::bytecode::ir::Local;

    fn test_local(name: &str) -> Local {
        Local {
            name: name.to_owned(),
            compiler_temporary: false,
            hoisted: true,
            hoisted_function: false,
            parameter: false,
            catch_binding: false,
            mutable: true,
            from_env: false,
            sloppy_global_fallback: false,
        }
    }

    #[test]
    fn reg_inst_fits_compact_12_byte_budget() {
        assert_eq!(std::mem::size_of::<RegInst>(), 12);
        assert!(std::mem::size_of::<RegInst>() <= 16);
    }

    #[test]
    #[should_panic(expected = "bytecode stack underflow")]
    fn verifier_rejects_stack_underflow() {
        let mut plan = BindingPlan::default();
        verify_and_lower(vec![Op::Return], &mut plan, &[], false, 0);
    }

    #[test]
    #[should_panic(expected = "bytecode stack depth mismatch at pc")]
    fn verifier_rejects_inconsistent_join_depths() {
        let mut plan = BindingPlan::default();
        verify_and_lower(
            vec![
                Op::LoadConst(0),
                Op::JumpIfFalse(3),
                Op::LoadConst(0),
                Op::Return,
            ],
            &mut plan,
            &[],
            false,
            1,
        );
    }

    #[test]
    fn verifier_maps_locals_and_temporaries_and_fuses_compare_jump() {
        let script = qjs_parser::parse_script(
            "function sum(n) { var t = 0; for (var i = 0; i < n; i++) { t += i; } return t; } \
             function cmp(a, b) { if (a.x < b.y) return 1; return 0; }",
        )
        .unwrap();
        let compiled = crate::bytecode::compile_script(&script).unwrap();
        let sum_bc = &compiled.reg_code.functions[0].bytecode;
        assert_eq!(usize::from(sum_bc.reg_code.num_locals), sum_bc.locals.len());
        assert!(sum_bc.reg_code.num_registers >= sum_bc.reg_code.num_locals + 2);
        assert!(
            sum_bc
                .reg_code
                .insts
                .iter()
                .any(|inst| inst.op == RegOp::CompareLocalsJumpFalse)
        );
        assert!(
            sum_bc
                .reg_code
                .insts
                .iter()
                .any(|inst| inst.op == RegOp::UpdateLocal)
        );
        let cmp_bc = &compiled.reg_code.functions[1].bytecode;
        assert!(
            cmp_bc
                .reg_code
                .insts
                .iter()
                .any(|inst| inst.op == RegOp::CompareJumpFalse)
        );
    }

    #[test]
    fn async_disposal_loop_verifies_uniform_stack_depth() {
        let script =
            qjs_parser::parse_script("async function f() { await using x = null; return 1; }")
                .unwrap();
        let compiled = crate::bytecode::compile_script(&script).unwrap();
        let f_bc = &compiled.reg_code.functions[0].bytecode;
        assert!(
            f_bc.reg_code
                .insts
                .iter()
                .any(|inst| inst.op == RegOp::DisposeAsyncStep)
        );
        let _ = test_local("unused");
        let _ = Value::Undefined;
    }

    #[test]
    fn peephole_update_and_compare_preserve_tdz_bigint_valueof_and_short_circuit() {
        assert_eq!(
            crate::eval(
                "function probe() {\
                    let bi = 1n; bi++; ++bi; bi--;\
                    let obj = { valueOf() { return 9; } }; obj++;\
                    let captured = 5; const rd = () => captured; captured++; --captured;\
                    let tdz = false; try { x++; let x = 1; } catch (e) { tdz = e instanceof ReferenceError; }\
                    let cst = false; try { const c = 1; c++; } catch (e) { cst = e instanceof TypeError; }\
                    let nan = NaN; let selfNe = (nan !== nan) && (bi > 1n);\
                    let scFalse = (captured > 100) && 'unreachable';\
                    let scLocalFalse = (captured < 2) && 'unreachable';\
                    return [bi.toString(), obj, rd(), tdz, cst, selfNe, scFalse, scLocalFalse].join(':');\
                }\
                probe();"
            ),
            Ok(Value::String("2:10:5:true:true:true:false:false".into()))
        );
    }

    #[test]
    fn fuses_three_address_local_ops_and_this_named_reads() {
        let script = qjs_parser::parse_script(
            "function compute(a, b) { let c = 10; c = a + b; let d = c * 3; return (a - b) + d + this.scale; }",
        )
        .unwrap();
        let compiled = crate::bytecode::compile_script(&script).unwrap();
        let insts = &compiled.reg_code.functions[0].bytecode.reg_code.insts;
        assert!(
            insts
                .iter()
                .any(|i| i.op == RegOp::StoreConstLocal && i.flags == 0)
        );
        assert!(
            insts
                .iter()
                .any(|i| i.op == RegOp::BinaryLocals && (i.flags & 0x80) != 0)
        );
        assert!(
            insts
                .iter()
                .any(|i| i.op == RegOp::BinaryLocals && (i.flags & 0x80) == 0)
        );
        assert!(insts.iter().any(|i| i.op == RegOp::BinaryLocalConst));
        assert!(insts.iter().any(|i| i.op == RegOp::GetThisPropNamed));
    }

    #[test]
    fn three_address_local_ops_preserve_nan_neg_zero_bigint_valueof_tdz_and_const() {
        assert_eq!(
            crate::eval(
                "function run() {\
                    let pz = 0, nz = -0;\
                    let sumNegZero = 1 / (nz + nz);\
                    let mulNegZero = 1 / (nz * 1);\
                    let nan = NaN, one = 1;\
                    let nanChecks = [nan < one, nan <= one, nan > one, nan >= one, nan === nan, nan !== nan].join(',');\
                    let biA = 10n, biB = 25n;\
                    biA = biA + biB;\
                    let mixErr = false;\
                    try { let m = biA + one; } catch (e) { mixErr = e instanceof TypeError; }\
                    let x = 10;\
                    let mutator = { valueOf() { x = 99; return 5; } };\
                    let y = x + mutator;\
                    let z = 10;\
                    let mut2 = { valueOf() { z = 77; return 4; } };\
                    z = z + mut2;\
                    let tdzSrc = false;\
                    try { let r = uninit + 1; let uninit = 2; } catch (e) { tdzSrc = e instanceof ReferenceError; }\
                    let tdzConstAssign = false;\
                    try { uninit2 = 5; let uninit2 = 2; } catch (e) { tdzConstAssign = e instanceof ReferenceError; }\
                    let rhsRan = 0, constErr = false;\
                    try { const k = 1; let side = { valueOf() { rhsRan++; return 2; } }; k = k + side; } catch (e) { constErr = e instanceof TypeError; }\
                    let constLitErr = false;\
                    try { const k2 = 1; k2 = 9; } catch (e) { constLitErr = e instanceof TypeError; }\
                    return [sumNegZero, mulNegZero, nanChecks, biA.toString(), mixErr, x, y, z, tdzSrc, tdzConstAssign, rhsRan, constErr, constLitErr].join('|');\
                }\
                run();"
            ),
            Ok(Value::String(
                "-Infinity|-Infinity|false,false,false,false,false,true|35|true|99|15|14|true|true|1|true|true".into()
            ))
        );
    }

    #[test]
    fn inline_upvalues_and_this_named_ic_handle_tdz_sloppy_boxing_and_string_proto_mutation() {
        assert_eq!(
            crate::eval(
                "function upvalueSuite() {\
                    let x = 0;\
                    const incLet = () => { x = x + 1; return x; };\
                    var v = 10;\
                    const incVar = () => { v = v + 2; v = 50; return v; };\
                    const k = 7;\
                    function addReadonly(n) { return n + k; }\
                    const readBefore = () => late;\
                    let tdzCaught = false;\
                    try { readBefore(); } catch (e) { tdzCaught = e instanceof ReferenceError; }\
                    let late = 33;\
                    return [incLet(), incLet(), incVar(), addReadonly(5), tdzCaught, readBefore()].join(':');\
                }\
                function sloppyThis() { return (typeof this) + ':' + (this instanceof Number) + ':' + this.valueOf(); }\
                class Base {}\
                class Sub extends Base {\
                    constructor() {\
                        let preSuperTdz = false;\
                        try { void this.prop; } catch (e) { preSuperTdz = e instanceof ReferenceError; }\
                        super();\
                        this.prop = 19;\
                        this.ok = preSuperTdz && this.prop === 19;\
                    }\
                }\
                const origSlice = String.prototype.slice;\
                function callSlice(s) { return s.slice(1, 3); }\
                const before = callSlice('abcd') + ',' + callSlice('wxyz');\
                String.prototype.slice = function() { 'use strict'; return 'patched:' + (typeof this) + ':' + this; };\
                const patched = callSlice('hi');\
                Object.defineProperty(String.prototype, 'slice', {\
                    configurable: true,\
                    get() { 'use strict'; return () => 'getter:' + (typeof this) + ':' + this; }\
                });\
                const viaGetter = callSlice('yo');\
                delete String.prototype.slice;\
                const afterDelete = typeof ('abc'.slice);\
                Object.defineProperty(String.prototype, 'slice', {\
                    value: origSlice, writable: true, enumerable: false, configurable: true\
                });\
                const restored = callSlice('abcd');\
                [upvalueSuite(), sloppyThis.call(7), new Sub().ok, before, patched, viaGetter, afterDelete, restored].join('|');"
            ),
            Ok(Value::String(
                "1:2:50:12:true:33|object:true:7|true|bc,xy|patched:string:hi|getter:string:yo|undefined|bc".into()
            ))
        );
    }
}
