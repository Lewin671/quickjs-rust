//! Worklist abstract-interpretation stack verifier and register bytecode lowerer.
//!
//! Every [`Bytecode`] lowers its transient stack [`Op`] stream through
//! [`verify_and_lower`] at the end of compilation. Reachable control-flow paths
//! and exception handlers are verified to agree on exact operand-stack depths
//! without underflow, mapping stack depth `d` to contiguous register
//! `num_locals + d`. No `Vec<Op>` interpreter remains at runtime.
//!
//! `Op::FunctionPrologueEnd` is omitted during lowering whenever the function
//! is not a generator and `enter_function_body` would change nothing anyone can
//! see (`Bytecode::prologue_end_is_unobservable`).

use std::rc::Rc;

use qjs_ast::BinaryOp;

use super::binding_plan::BindingPlan;
use super::global_binding_cache::GlobalBindingCache;
use super::ir::{Local, Op, decode_index_receiver};
use super::reg_code::{
    FLAG_BIN_OP_MASK, FLAG_CMP_OP_MASK, NO_REG, NO_TRY_SPAN, RegCode, RegInst, RegOp, TryRegions,
    TrySpan,
};
use super::try_regions::{NO_SPAN, RegionPlan};

mod branch_diversity;
mod ctmp_forward;
mod exits;
mod math_fuse;
mod must_init;
mod operand_binary;
mod operand_ops;
mod operand_resolve;
mod single_op;
mod static_locals;
mod upvalue_call_fuse;
#[cfg(any(debug_assertions, test))]
mod verify;
use operand_resolve::lower_with_operand_resolution;
use single_op::compute_written_ranges;
pub(in crate::bytecode) use static_locals::{StaticLocalProof, verify_static_local_flags};
#[cfg(any(debug_assertions, test))]
use verify::verify_reg_code;

pub(super) const UNREACHABLE_DEPTH: u32 = u32::MAX;
pub(super) const PC_PINNED: u8 = 1 << 0;
pub(super) const PC_HARD_BARRIER: u8 = 1 << 1;
pub(super) const PC_REF_EVENT: u8 = 1 << 2;

thread_local! {
    static EMPTY_CONSTANTS: Rc<[crate::Value]> = Rc::from([]);
    static EMPTY_NAMED_GET_SITES: Rc<[super::reg_code::NamedGetSite]> = Rc::from([]);
    static EMPTY_NAMED_SET_SITES: Rc<[super::reg_code::NamedSetSite]> = Rc::from([]);
    static EMPTY_GLOBAL_CACHES: Rc<[GlobalBindingCache]> = Rc::from([]);
    static EMPTY_LOCAL_GLOBAL_CACHES: Rc<[Option<GlobalBindingCache>]> = Rc::from([]);
    static EMPTY_OBJECT_SHAPES: Rc<[Rc<crate::value::ObjectLiteralShape>]> = Rc::from([]);
    static EMPTY_ENUM_CACHES: Rc<[super::enumerate_keys_cache::EnumerateKeysCache]> = Rc::from([]);
}

fn rc_slice_or_empty<T: 'static>(
    vec: Vec<T>,
    empty: &'static std::thread::LocalKey<Rc<[T]>>,
) -> Rc<[T]> {
    if vec.is_empty() {
        empty.with(Rc::clone)
    } else {
        Rc::from(vec)
    }
}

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
        | Op::DisposeScope(_)
        | Op::NewClass { .. }
        | Op::FreshIterationScope(_)
        | Op::EnterTry { .. }
        | Op::ExitTry
        | Op::EndFinally(_)
        | Op::FunctionPrologueEnd => (0, 0, 0, true),

        Op::LoadConst(_)
        | Op::LoadLocal(_)
        | Op::LoadLocalOrUndefined(_)
        | Op::LoadThis
        | Op::LoadNewTarget
        | Op::LoadRestArguments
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
        | Op::IteratorStep { .. }
        | Op::ImportMeta => (0, 0, 1, true),

        Op::SuperReference | Op::SuperMethod { .. } | Op::DisposeAsyncStep(_) => (0, 0, 2, true),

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
        | Op::DisposeAsyncRejected(_)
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

#[cfg(not(debug_assertions))]
#[cold]
#[inline(never)]
fn invalid_bytecode(msg: &'static str) -> ! {
    panic!("{msg}");
}

#[inline(never)]
fn verify_stack_depths(code: &[Op], num_locals: usize, num_constants: usize) -> (Vec<u32>, usize) {
    let len = code.len();
    #[cfg(debug_assertions)]
    assert!(
        num_locals < NO_REG as usize,
        "local register count {num_locals} exceeds u16 register limit"
    );
    #[cfg(not(debug_assertions))]
    if num_locals >= NO_REG as usize {
        invalid_bytecode("local register count exceeds u16 limit");
    }
    if len == 0 {
        return (Vec::new(), 0);
    }

    let mut depths: Vec<u32> = vec![UNREACHABLE_DEPTH; len];
    let mut worklist: Vec<usize> = Vec::new();
    let mut max_depth = 0_usize;

    let seed = |target: usize,
                cur_pc: usize,
                in_linear_pass: bool,
                depth: usize,
                depths: &mut [u32],
                worklist: &mut Vec<usize>| {
        #[cfg(debug_assertions)]
        assert!(
            target < len,
            "bytecode jump/handler target {target} out of bounds (len {len})"
        );
        #[cfg(not(debug_assertions))]
        if target >= len {
            invalid_bytecode("bytecode target out of bounds");
        }
        let depth_u32 = depth as u32;
        let existing = depths[target];
        if existing != UNREACHABLE_DEPTH {
            #[cfg(debug_assertions)]
            assert_eq!(
                existing as usize, depth,
                "bytecode stack depth mismatch at pc {target}: {existing} vs {depth}"
            );
            #[cfg(not(debug_assertions))]
            if existing != depth_u32 {
                invalid_bytecode("bytecode stack depth mismatch");
            }
        } else {
            depths[target] = depth_u32;
            if !in_linear_pass || target <= cur_pc {
                worklist.push(target);
            }
        }
    };

    depths[0] = 0;

    let mut next_linear = 0_usize;
    loop {
        let (pc, in_linear_pass) = if next_linear < len {
            let pc = next_linear;
            next_linear += 1;
            if depths[pc] == UNREACHABLE_DEPTH {
                continue;
            }
            (pc, true)
        } else if let Some(pc) = worklist.pop() {
            (pc, false)
        } else {
            break;
        };

        let depth = depths[pc] as usize;
        max_depth = max_depth.max(depth);
        let op = &code[pc];
        validate_operands(op, num_locals, num_constants, len);
        let effect = stack_effect(op);
        #[cfg(debug_assertions)]
        assert!(
            depth >= effect.peek,
            "bytecode stack underflow at pc {pc} ({op:?}): depth {depth} < required {}",
            effect.peek
        );
        #[cfg(not(debug_assertions))]
        if depth < effect.peek {
            invalid_bytecode("bytecode stack underflow");
        }
        let after = depth - effect.pops + effect.pushes;
        max_depth = max_depth.max(after);

        match op {
            Op::Jump(target)
            | Op::JumpIfFalse(target)
            | Op::JumpIfTrue(target)
            | Op::JumpIfNotNullish(target)
            | Op::AbruptJump(target) => {
                seed(
                    *target,
                    pc,
                    in_linear_pass,
                    after,
                    &mut depths,
                    &mut worklist,
                );
            }
            Op::EnterTry { catch, finally, .. } => {
                if let Some(catch_pc) = catch {
                    max_depth = max_depth.max(depth + 1);
                    seed(
                        *catch_pc,
                        pc,
                        in_linear_pass,
                        depth + 1,
                        &mut depths,
                        &mut worklist,
                    );
                }
                if let Some(finally_pc) = finally {
                    seed(
                        finally_pc.target,
                        pc,
                        in_linear_pass,
                        depth,
                        &mut depths,
                        &mut worklist,
                    );
                }
            }
            // The lowered dispatch on the completion kind needs one register.
            Op::EndFinally(_) => max_depth = max_depth.max(depth + 1),
            _ => {}
        }

        if effect.falls_through && pc + 1 < len {
            seed(
                pc + 1,
                pc,
                in_linear_pass,
                after,
                &mut depths,
                &mut worklist,
            );
        }
    }

    let valid_total = num_locals
        .checked_add(max_depth)
        .is_some_and(|total| total < NO_REG as usize);
    #[cfg(debug_assertions)]
    assert!(
        valid_total,
        "total frame registers ({num_locals} + {max_depth}) exceed u16 register limit"
    );
    #[cfg(not(debug_assertions))]
    if !valid_total {
        invalid_bytecode("total frame registers exceed u16 limit");
    }

    (depths, max_depth)
}

#[inline]
fn validate_operands(op: &Op, num_locals: usize, num_constants: usize, code_len: usize) {
    let ok = match op {
        Op::LoadConst(index) => *index < num_constants && *index <= u32::MAX as usize,
        Op::LoadLocal(slot)
        | Op::LoadLocalOrUndefined(slot)
        | Op::StoreLocal(slot)
        | Op::AssignLocal(slot)
        | Op::ClearLocal(slot)
        | Op::AppendStringLiteralLocal { slot, .. }
        | Op::StoreGlobalSloppy { slot, .. }
        | Op::StoreLocalOrGlobalSloppy { slot, .. }
        | Op::AsyncIteratorComplete { done_slot: slot }
        | Op::IteratorRest { done_slot: slot } => *slot < num_locals,
        Op::IteratorStep {
            iterator_slot,
            next_slot,
            done_slot,
        } => *iterator_slot < num_locals && *next_slot < num_locals && *done_slot < num_locals,
        Op::YieldDelegate {
            iterator_slot,
            next_slot,
            ..
        } => *iterator_slot < num_locals && *next_slot < num_locals,
        Op::EnterTry { end, .. } => *end <= code_len,
        _ => true,
    };
    #[cfg(debug_assertions)]
    assert!(
        ok,
        "invalid bytecode operand ({op:?}) for locals={num_locals} constants={num_constants} len={code_len}"
    );
    #[cfg(not(debug_assertions))]
    if !ok {
        invalid_bytecode("bytecode operand out of bounds");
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

pub(super) fn verify_and_lower(
    mut code: Vec<Op>,
    plan: &mut BindingPlan,
    locals: &[Local],
    global_scope: bool,
    mut constants: Vec<crate::Value>,
    elide_prologue_end: bool,
    static_proof: &StaticLocalProof,
) -> RegCode {
    let hoisted_readonly_mask =
        upvalue_call_fuse::fuse_child_hoisted_readonly_calls(&mut code, plan, locals, global_scope);
    let mut regions = RegionPlan::compute(&code);
    regions.intern_completion_kinds(&mut constants);
    let num_constants = constants.len();
    let num_locals = locals.len();
    let len = code.len();
    let (depths, max_depth) = verify_stack_depths(&code, num_locals, num_constants);
    let num_locals_u16 = u16::try_from(num_locals).expect("verified local count");
    let num_registers = u16::try_from(num_locals + max_depth).expect("verified register count");
    if len == 0 {
        return RegCode {
            num_locals: num_locals_u16,
            num_registers,
            positional_try: regions.positional,
            ..RegCode::default()
        };
    }

    let mut pc_flags = vec![0_u8; len + 1];
    pc_flags[0] = PC_PINNED;
    for (pc, op) in code.iter().enumerate() {
        match op {
            Op::BindingBoundary { .. } if pc < len => {
                pc_flags[pc + 1] |= PC_PINNED;
            }
            Op::BindingBoundary { .. } => {}
            Op::Jump(t)
            | Op::JumpIfFalse(t)
            | Op::JumpIfTrue(t)
            | Op::JumpIfNotNullish(t)
            | Op::AbruptJump(t) => pc_flags[*t] |= PC_PINNED,
            Op::EnterTry {
                catch,
                finally,
                end,
                ..
            } => {
                pc_flags[*end] |= PC_PINNED;
                if let Some(c) = catch {
                    pc_flags[*c] |= PC_PINNED;
                }
                if let Some(f) = finally {
                    pc_flags[f.target] |= PC_PINNED;
                }
            }
            _ => {}
        }
    }
    for span in &regions.spans {
        pc_flags[span.start] |= PC_PINNED;
        pc_flags[span.end] |= PC_PINNED;
    }
    for end_finally in regions.finalizer_end_pcs() {
        pc_flags[end_finally + 1] |= PC_PINNED;
    }
    for site in &plan.references.sites {
        pc_flags[site.start] |= PC_PINNED;
    }
    for life in &plan.references.lifetimes {
        pc_flags[life.start] |= PC_PINNED;
        pc_flags[life.end] |= PC_PINNED;
    }
    for event in &plan.references.events {
        pc_flags[event.pc] |= PC_PINNED;
        if (event.read.is_some() || event.store.is_some()) && event.pc < len {
            pc_flags[event.pc] |= PC_REF_EVENT;
        }
    }
    for site in &plan.exposure.sites {
        pc_flags[site.pc] |= PC_PINNED | PC_HARD_BARRIER;
    }
    if let Some(pc) = plan.prologue_end {
        pc_flags[pc] |= PC_PINNED | PC_HARD_BARRIER;
    }

    let lowered = lower_with_operand_resolution(
        code,
        plan,
        locals,
        &constants,
        global_scope,
        &depths,
        num_registers,
        elide_prologue_end,
        &pc_flags,
        hoisted_readonly_mask,
        &regions,
    );
    let mut insts = lowered.insts;
    let new_pc_scopes = lowered.pc_scopes;
    let pc_start = lowered.pc_start;
    let tables = lowered.tables;
    let try_spans = map_try_spans(&regions, &pc_start);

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
    if !plan.pc_scopes.is_empty() {
        plan.pc_scopes = new_pc_scopes.into_boxed_slice();
    }
    plan.validate(num_locals, insts.len());
    let written_ranges = compute_written_ranges(locals, plan, &insts, &tables, num_registers);
    select_specialized_ops(&mut insts);
    if insts
        .last()
        .is_some_and(|inst| !super::vm::unchecked::is_dispatch_terminator(inst.op))
    {
        insts.push(RegInst::new(RegOp::Unreachable));
    }
    static_locals::stamp_static_local_flags(
        &mut insts,
        &tables.iter_scopes,
        &tables.try_handlers,
        static_proof,
    );
    #[cfg(any(debug_assertions, test))]
    verify_reg_code(
        &insts,
        locals,
        num_locals_u16,
        num_registers,
        num_constants,
        &depths,
        &pc_start,
        &tables,
        &written_ranges,
    );

    let global_caches: Rc<[GlobalBindingCache]> = if tables.strings.is_empty() {
        EMPTY_GLOBAL_CACHES.with(Rc::clone)
    } else {
        tables
            .strings
            .iter()
            .map(|name| GlobalBindingCache::new(name, locals, global_scope))
            .collect::<Vec<_>>()
            .into()
    };
    let local_global_caches: Rc<[Option<GlobalBindingCache>]> =
        if global_scope && !locals.is_empty() {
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
                .into()
        } else {
            EMPTY_LOCAL_GLOBAL_CACHES.with(Rc::clone)
        };
    let strings = tables.strings.into_boxed_slice();
    debug_assert_eq!(strings.len(), global_caches.len());

    let verified_insts = super::vm::unchecked::VerifiedInsts::verify_with_static_proof(
        insts.into_boxed_slice(),
        num_registers,
        rc_slice_or_empty(constants, &EMPTY_CONSTANTS),
        rc_slice_or_empty(tables.named_get_sites, &EMPTY_NAMED_GET_SITES),
        rc_slice_or_empty(tables.named_set_sites, &EMPTY_NAMED_SET_SITES),
        global_caches,
        &tables.iter_scopes,
        &tables.try_handlers,
        Some(static_proof),
    )
    .expect("reg_lower produced malformed RegCode");

    RegCode {
        insts: verified_insts,
        num_locals: num_locals_u16,
        num_registers,
        written_ranges,
        strings,
        local_global_caches,
        append_strings: tables.append_strings.into_boxed_slice(),
        append_globals: tables.append_globals.into_boxed_slice(),
        with_sites: tables.with_sites.into_boxed_slice(),
        arrays: tables.arrays.into_boxed_slice(),
        const_arrays: tables.const_arrays.into_boxed_slice(),
        templates: tables.templates.into_boxed_slice(),
        regexps: tables.regexps.into_boxed_slice(),
        object_shapes: rc_slice_or_empty(tables.object_shapes, &EMPTY_OBJECT_SHAPES),
        enum_caches: rc_slice_or_empty(tables.enum_caches, &EMPTY_ENUM_CACHES),
        object_rests: tables.object_rests.into_boxed_slice(),
        functions: tables.functions.into_boxed_slice(),
        classes: tables.classes.into_boxed_slice(),
        iter_scopes: tables.iter_scopes.into_boxed_slice(),
        positional_try: regions.positional,
        try_regions: (!tables.try_handlers.is_empty()).then(|| {
            Box::new(TryRegions {
                handlers: tables.try_handlers.into_boxed_slice(),
                spans: try_spans,
            })
        }),
    }
}

/// Maps the op-index spans to instruction indices, dropping spans that cover no
/// instruction (their region executes nothing) and re-pointing each `parent` at
/// the nearest surviving enclosing span.
#[inline(never)]
fn map_try_spans(regions: &RegionPlan, pc_start: &[usize]) -> Box<[TrySpan]> {
    if !regions.positional {
        return Box::default();
    }
    let mut new_id: Vec<u32> = vec![NO_TRY_SPAN; regions.spans.len()];
    let mut out: Vec<TrySpan> = Vec::with_capacity(regions.spans.len());
    for (id, span) in regions.spans.iter().enumerate() {
        let start = pc_start[span.start];
        let end = pc_start[span.end];
        // Surviving enclosing span (dropped ones inherit their own parent).
        let mut parent = span.parent;
        while parent != NO_SPAN && new_id[parent] == NO_TRY_SPAN {
            parent = regions.spans[parent].parent;
        }
        if start >= end {
            continue;
        }
        new_id[id] = single_op::checked_u32(out.len());
        out.push(TrySpan {
            start: single_op::checked_u32(start),
            end: single_op::checked_u32(end),
            handler: single_op::checked_u32(span.handler),
            catch_active: span.catch_active,
            parent: if parent == NO_SPAN {
                NO_TRY_SPAN
            } else {
                new_id[parent]
            },
        });
    }
    out.into_boxed_slice()
}

/// Late op-selection pass: rewrites measured high-frequency generic `Binary`,
/// `BinaryConst`, `CompareJumpFalse`, and `CompareConstJumpFalse` instructions
/// into dedicated `RegOp`s while preserving `flags`, `a`, `b`, `c`, and `imm`
/// verbatim so every slow path delegates directly to the generic handlers and
/// no earlier pass learns about specialized ops.
#[inline(never)]
fn select_specialized_ops(insts: &mut [RegInst]) {
    for inst in insts {
        inst.op = match inst.op {
            RegOp::Binary => match inst.flags & FLAG_BIN_OP_MASK {
                0 => RegOp::Add,
                1 => RegOp::Sub,
                2 => RegOp::Mul,
                _ => RegOp::Binary,
            },
            RegOp::BinaryConst => match inst.flags & FLAG_BIN_OP_MASK {
                0 => RegOp::AddConst,
                10 => RegOp::StrictEqConst,
                _ => RegOp::BinaryConst,
            },
            RegOp::CompareJumpFalse => match inst.flags & FLAG_CMP_OP_MASK {
                16 => RegOp::CmpLtJumpFalse,
                _ => RegOp::CompareJumpFalse,
            },
            RegOp::CompareConstJumpFalse => match inst.flags & FLAG_CMP_OP_MASK {
                10 => RegOp::CmpConstStrictEqJumpFalse,
                _ => RegOp::CompareConstJumpFalse,
            },
            op => op,
        };
    }
}

#[cfg(test)]
mod tests;
