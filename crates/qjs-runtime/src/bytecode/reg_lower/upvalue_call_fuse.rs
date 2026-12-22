//! Hoisted read-only local stability analysis and post-link received-upvalue
//! call fusion for [`super::verify_and_lower`].
//!
//! When an enclosing non-global, non-dynamic function has a hoisted
//! `FunctionDeclaration` (or non-TDZ `var` / unaliased simple parameter) that is
//! initialized before any child closure can execute and has zero writes anywhere
//! in the compilation unit, any child closure receiving that binding as an
//! upvalue can evaluate call arguments before loading the callee without
//! changing ECMA-262 evaluation or TDZ order.
//!
//! Soundness invariants:
//! - Lexical `let`/`const` bindings are NEVER admitted, so a closure invoked
//!   before a `const` declaration line still loads the upvalue and throws
//!   `ReferenceError` before evaluating argument expressions.
//! - Descendant write analysis walks `CaptureRoute` slots exhaustively across
//!   every nested function and class body (never name-based subtraction), so
//!   inner block-scoped shadowing (`{ let f = 1; }`) can never mask a write to
//!   an outer captured binding.

use std::rc::Rc;

use crate::bytecode::binding_captures::CaptureRoute;
use crate::bytecode::binding_plan::BindingPlan;
use crate::bytecode::frame_bank::FAST_RECEIVED_INDEX_BITS;
use crate::bytecode::ir::{
    Bytecode, ClassDefinition, ClassElementDef, ClassPrivateElementDef, Local, LocalSlotAccess, Op,
};
use crate::bytecode::reg_code::{
    CALL_CONTIGUOUS_ARGS_TAG, FLAG_BIN_ASSIGN_DST, FLAG_CALL_ARG0_TEMP, FLAG_CALL_ARG1_TEMP,
    FLAG_DST_ASSIGN_LOCAL, FLAG_GET_ASSIGN_DST, NO_REG, RegInst, RegOp,
};
use crate::bytecode::vm::unchecked::{
    VerifiedInsts, is_dispatch_terminator, op_has_jump_target_imm,
};

use super::static_locals::StaticLocalProof;

/// Exhaustive classification of whether a lowered `RegInst` writes a frame
/// local slot or introduces a dynamic scope hazard.
///
/// Returns `None` if `inst` is a dynamic-scope operation (`eval` / `with`),
/// `Some(Some(slot))` if `inst` writes local `slot`, or `Some(None)` if `inst`
/// cannot write any frame local slot.
fn reg_inst_written_local_slot(inst: RegInst) -> Option<Option<usize>> {
    match inst.op {
        RegOp::CallDirectEval
        | RegOp::CallDirectEvalSpread
        | RegOp::EnterWith
        | RegOp::StoreIdentWith
        | RegOp::StoreResolvedIdentWith
        | RegOp::DeleteIdentWith => None,

        RegOp::StoreLocal
        | RegOp::AssignLocal
        | RegOp::StoreConstLocal
        | RegOp::ClearLocal
        | RegOp::UpdateLocal => Some(Some(usize::from(inst.a))),

        RegOp::StoreGlobalSloppy
        | RegOp::StoreLocalOrGlobalSloppy
        | RegOp::AppendStringLiteralLocal => Some(Some(usize::from(inst.b))),

        RegOp::UpdateGlobal => Some(((inst.flags >> 2) != 0).then_some(usize::from(inst.b))),

        RegOp::BinaryGlobal => {
            Some((inst.imm != 0 && inst.imm != 2).then_some(usize::from(inst.a)))
        }

        RegOp::Binary
        | RegOp::Add
        | RegOp::Sub
        | RegOp::Mul
        | RegOp::BinaryConst
        | RegOp::AddConst
        | RegOp::StrictEqConst => {
            Some(((inst.flags & FLAG_BIN_ASSIGN_DST) != 0).then_some(usize::from(inst.a)))
        }

        RegOp::GetPropNamed
        | RegOp::GetThisPropNamed
        | RegOp::GetPropIndex
        | RegOp::Unary
        | RegOp::ToPropertyKeyForAccess => {
            Some(((inst.flags & FLAG_DST_ASSIGN_LOCAL) != 0).then_some(usize::from(inst.a)))
        }

        RegOp::GetProp => {
            Some(((inst.flags & FLAG_GET_ASSIGN_DST) != 0).then_some(usize::from(inst.a)))
        }

        RegOp::LoadConst
        | RegOp::Dup
        | RegOp::ClearReg
        | RegOp::LoadLocal
        | RegOp::LoadLocalOrUndefined
        | RegOp::LoadThis
        | RegOp::GetThisMethodNamed
        | RegOp::LoadNewTarget
        | RegOp::AppendStringLiteralGlobal
        | RegOp::DefineGlobalVar
        | RegOp::LoadGlobal
        | RegOp::StoreGlobalStrict
        | RegOp::TypeofGlobal
        | RegOp::DeleteIdent
        | RegOp::ExitWith
        | RegOp::LoadIdentWith
        | RegOp::ResolveIdentWith
        | RegOp::LoadResolvedIdentWith
        | RegOp::TypeofIdentWith
        | RegOp::NewArray
        | RegOp::NewConstArray
        | RegOp::ExtendArray
        | RegOp::NewTemplateObject
        | RegOp::NewRegExp
        | RegOp::NewObjectLiteral
        | RegOp::NewObjectDataLiteral
        | RegOp::EnterDisposableScope
        | RegOp::RegisterDisposable
        | RegOp::RegisterAsyncDisposable
        | RegOp::DisposeScope
        | RegOp::DisposeAsyncStep
        | RegOp::DisposeAsyncRejected
        | RegOp::SetComputedFunctionName
        | RegOp::DefineObjectProperty
        | RegOp::CopyObjectSpread
        | RegOp::EnumerateKeys
        | RegOp::ForInKeyIsEnumerable
        | RegOp::BindingBoundary
        | RegOp::Typeof
        | RegOp::GetMethodNamed
        | RegOp::SetProp
        | RegOp::SetPropNamed
        | RegOp::SetPropIndex
        | RegOp::GetPrivate
        | RegOp::SetPrivate
        | RegOp::PrivateIn
        | RegOp::DeleteProp
        | RegOp::GetIterator
        | RegOp::GetAsyncIterator
        | RegOp::AsyncIteratorComplete
        | RegOp::IteratorStep
        | RegOp::IteratorRest
        | RegOp::IteratorClose
        | RegOp::ObjectRestExcluding
        | RegOp::RequireObjectCoercible
        | RegOp::RequireCallable
        | RegOp::Call
        | RegOp::CallLocal
        | RegOp::CallGlobal
        | RegOp::CallSpread
        | RegOp::CallResolved
        | RegOp::CallResolvedGuardedMathUnary
        | RegOp::CallResolvedSpread
        | RegOp::New
        | RegOp::NewSpread
        | RegOp::SuperCall
        | RegOp::SuperCallSpread
        | RegOp::NewFunction
        | RegOp::NewClass
        | RegOp::BeginClass
        | RegOp::DefineClassElement
        | RegOp::FinishClass
        | RegOp::SuperGet
        | RegOp::SuperReference
        | RegOp::SuperGetComputed
        | RegOp::SuperSet
        | RegOp::SuperSetComputed
        | RegOp::SuperMethod
        | RegOp::SuperMethodComputed
        | RegOp::ToString
        | RegOp::ToPropertyKey
        | RegOp::ToNumeric
        | RegOp::Update
        | RegOp::Jump
        | RegOp::JumpIfFalse
        | RegOp::JumpIfTrue
        | RegOp::JumpIfNotNullish
        | RegOp::CompareJumpFalse
        | RegOp::CmpLtJumpFalse
        | RegOp::CompareConstJumpFalse
        | RegOp::CmpConstStrictEqJumpFalse
        | RegOp::CompareGlobalConstJumpFalse
        | RegOp::AbruptJump
        | RegOp::FreshIterationScope
        | RegOp::EnterTry
        | RegOp::ExitTry
        | RegOp::BeginFinally
        | RegOp::EndFinally
        | RegOp::Return
        | RegOp::ReturnFinalizing
        | RegOp::Throw
        | RegOp::ThrowReferenceError
        | RegOp::FunctionPrologueEnd
        | RegOp::Yield
        | RegOp::Await
        | RegOp::YieldDelegate
        | RegOp::ImportCall
        | RegOp::ImportMeta
        | RegOp::Unreachable => Some(None),
    }
}

fn collect_private_written_parent_slots(def: &ClassPrivateElementDef) -> Option<(u128, u128)> {
    match def {
        ClassPrivateElementDef::Field { initializer, .. } => match initializer {
            Some(init) => collect_child_written_parent_slots(&init.bytecode),
            None => Some((0, 0)),
        },
        ClassPrivateElementDef::Method { def, .. }
        | ClassPrivateElementDef::Getter { def, .. }
        | ClassPrivateElementDef::Setter { def, .. } => {
            collect_child_written_parent_slots(&def.bytecode)
        }
    }
}

/// Walks a `ClassDefinition`'s constructor and elements (each private element
/// appears once in `elements`, avoiding duplicate visits of `private_elements`).
fn collect_class_written_parent_slots(def: &ClassDefinition) -> Option<(u128, u128)> {
    let (mut parent_locals, mut parent_upvals) =
        collect_child_written_parent_slots(&def.constructor.bytecode)?;
    for element in &def.elements {
        let (l, u) = match element {
            ClassElementDef::Method(m) => collect_child_written_parent_slots(&m.bytecode)?,
            ClassElementDef::StaticBlock(s) => collect_child_written_parent_slots(&s.bytecode)?,
            ClassElementDef::Field(f) => match &f.initializer {
                Some(init) => collect_child_written_parent_slots(&init.bytecode)?,
                None => (0, 0),
            },
            ClassElementDef::Private(p) => collect_private_written_parent_slots(p)?,
        };
        parent_locals |= l;
        parent_upvals |= u;
    }
    Some((parent_locals, parent_upvals))
}

/// Slot-exact descendant write analysis over `CaptureRoute`s.
///
/// Returns `Some((written_parent_locals, written_parent_upvalues))`, where:
/// - bit `s` of `written_parent_locals` is set iff `bc` or any descendant may
///   write to the parent's local slot `s` (via `CaptureRoute::ParentLocal(s)`),
/// - bit `u` of `written_parent_upvalues` is set iff `bc` or any descendant may
///   write to the parent's received upvalue `u` (via `CaptureRoute::ParentUpvalue(u)`).
///
/// Returns `None` on any dynamic scope (`eval`/`with`/`dynamic_scope_tree`),
/// any `CaptureRoute::Named`, mismatched received-upvalue metadata, or an
/// upvalue write above bit 127 — signaling callers to conservatively disqualify
/// all candidate slots.
fn collect_child_written_parent_slots(bc: &Bytecode) -> Option<(u128, u128)> {
    if bc.contains_direct_eval() || bc.contains_with() || bc.binding_plan.dynamic_scope_tree {
        return None;
    }
    let received_slots = bc.received_upvalue_slots();
    if received_slots.len() != bc.binding_plan.received.len() {
        return None;
    }
    if bc
        .binding_plan
        .received
        .iter()
        .any(|r| matches!(r, CaptureRoute::Named))
    {
        return None;
    }

    let mut written_locals = vec![false; bc.locals.len()];
    for &inst in bc.reg_code.insts.iter() {
        if let Some(slot) = reg_inst_written_local_slot(inst)?
            && let Some(flag) = written_locals.get_mut(slot)
        {
            *flag = true;
        }
    }

    let mut gc_written_locals = 0_u128;
    let mut gc_written_upvals = 0_u128;
    for func_tpl in &bc.reg_code.functions {
        let (l, u) = collect_child_written_parent_slots(&func_tpl.bytecode)?;
        gc_written_locals |= l;
        gc_written_upvals |= u;
    }
    for class_def in &bc.reg_code.classes {
        let (l, u) = collect_class_written_parent_slots(class_def)?;
        gc_written_locals |= l;
        gc_written_upvals |= u;
    }

    let mut parent_locals = 0_u128;
    let mut parent_upvals = 0_u128;
    for (upval_idx, (&child_slot, route)) in received_slots
        .iter()
        .zip(bc.binding_plan.received.iter())
        .enumerate()
    {
        let written_self = written_locals.get(child_slot).copied().unwrap_or(true);
        let written_desc = upval_idx >= 128
            || (gc_written_upvals & (1_u128 << upval_idx)) != 0
            || (child_slot < 128 && (gc_written_locals & (1_u128 << child_slot)) != 0);
        if written_self || written_desc {
            match *route {
                CaptureRoute::ParentLocal(parent_slot) => {
                    if parent_slot.0 >= 128 {
                        return None;
                    }
                    parent_locals |= 1_u128 << parent_slot.0;
                }
                CaptureRoute::ParentUpvalue(parent_idx) => {
                    if parent_idx >= 128 {
                        return None;
                    }
                    parent_upvals |= 1_u128 << parent_idx;
                }
                CaptureRoute::Named => return None,
            }
        }
    }
    Some((parent_locals, parent_upvals))
}

fn collect_descendant_written_parent_locals(code: &[Op]) -> Option<u128> {
    let mut written_parent_locals = 0_u128;
    for op in code {
        match op {
            Op::NewFunction { bytecode, .. } => {
                let (l, _) = collect_child_written_parent_slots(bytecode)?;
                written_parent_locals |= l;
            }
            Op::NewClass { definition } => {
                let (l, _) = collect_class_written_parent_slots(definition)?;
                written_parent_locals |= l;
            }
            _ => {}
        }
    }
    Some(written_parent_locals)
}

/// Returns a bitmask of local slots `< 128` in the current function that are
/// provably non-TDZ (initialized during hoisted function/var or simple-parameter
/// instantiation before any statement or closure can execute) and write-free
/// across the current function and every nested closure/class.
///
/// Always returns `0` for `global_scope`, dynamic scope trees (`eval`/`with`),
/// or functions with non-trivial parameter prologues (`prologue_end > 0`), and
/// Computes per-local stability start PCs (`0..128`) for unaliased non-global,
/// non-dynamic functions without parameter-expression prologues.
///
/// For each local `slot < 128`, `stable_from_pc[slot]` is:
/// - `0` when the local is never written/cleared after frame entry or hoisted
///   function/var prologue (including non-TDZ `var` bindings with a single
///   `InitStore` in the non-suspending entry straight-line prefix).
/// - `init_pc + 1` when a lexical `const`/`let` binding has zero writes/clears
///   and a single `InitStore` at `init_pc < entry_straight_line_end` in a
///   non-suspending function: `init_pc` strictly dominates every `op_pc > init_pc`,
///   so any closure instantiated at `op_pc > init_pc` can never observe TDZ or
///   a subsequent mutation.
/// - `usize::MAX` otherwise (unstable).
fn compute_stable_local_pcs(
    code: &[Op],
    plan: &BindingPlan,
    locals: &[Local],
    global_scope: bool,
) -> Option<[usize; 128]> {
    if global_scope || plan.dynamic_scope_tree || plan.prologue_end.is_some_and(|p| p > 0) {
        return None;
    }
    if !code
        .iter()
        .any(|op| matches!(op, Op::NewFunction { .. } | Op::NewClass { .. }))
    {
        return None;
    }

    let mut mapped_or_args_mask = 0_u128;
    if let Some(slot) = plan.arguments_slot
        && slot < 128
    {
        mapped_or_args_mask |= 1_u128 << slot;
    }
    if let Some((_, target)) = plan.arguments_body_copy
        && target < 128
    {
        mapped_or_args_mask |= 1_u128 << target;
    }
    for slot in plan.parameters.mapped_slots.iter().flatten() {
        if *slot < 128 {
            mapped_or_args_mask |= 1_u128 << *slot;
        }
    }

    let mut candidates = 0_u128;
    for (slot, local) in locals.iter().enumerate().take(128) {
        let bit = 1_u128 << slot;
        if !local.sloppy_global_fallback
            && !local.compiler_temporary
            && !local.is_received_upvalue()
            && local.name != "this"
            && (mapped_or_args_mask & bit) == 0
        {
            candidates |= bit;
        }
    }
    if candidates == 0 {
        return None;
    }

    let has_suspension_ops = code
        .iter()
        .any(|op| matches!(op, Op::Yield | Op::Await | Op::YieldDelegate { .. }));

    // Hoisted FunctionDeclarations are instantiated at the start of the body
    // via pure `NewFunction` + `StoreLocal` pairs (with optional scope-entry
    // `BindingBoundary` / `FunctionPrologueEnd` metadata) before any user code runs.
    let mut hoisted_prologue_end = 0_usize;
    for (pc, op) in code.iter().enumerate() {
        let allowed = match op {
            Op::FunctionPrologueEnd | Op::BindingBoundary { .. } | Op::NewFunction { .. } => true,
            Op::StoreLocal(slot) => locals.get(*slot).is_some_and(|l| l.hoisted_function),
            _ => false,
        };
        if allowed {
            hoisted_prologue_end = pc + 1;
        } else {
            break;
        }
    }

    // Entry straight-line prefix: every `pc < entry_straight_line_end` executes
    // strictly in order from `pc = 0` before any branch, jump, try handler,
    // return/throw, with/iteration scope, or suspension point, and no jump or
    // exception handler targets `0..=pc`. Thus any `init_pc < entry_straight_line_end`
    // executes at most once per activation and strictly dominates every `op_pc > init_pc`.
    let mut entry_straight_line_end = 0_usize;
    for (pc, op) in code.iter().enumerate() {
        let breaks_entry = matches!(
            op,
            Op::Jump(_)
                | Op::JumpIfFalse(_)
                | Op::JumpIfTrue(_)
                | Op::JumpIfNotNullish(_)
                | Op::AbruptJump(_)
                | Op::EnterTry { .. }
                | Op::ExitTry
                | Op::BeginFinally(_)
                | Op::EndFinally
                | Op::Return
                | Op::Throw
                | Op::ThrowReferenceError(_)
                | Op::EnterWith
                | Op::ExitWith
                | Op::FreshIterationScope(_)
                | Op::EnterDisposableScope
                | Op::DisposeScope
                | Op::Yield
                | Op::Await
                | Op::YieldDelegate { .. }
        );
        if breaks_entry {
            break;
        }
        entry_straight_line_end = pc + 1;
    }
    if entry_straight_line_end > 0 {
        for op in code {
            match *op {
                Op::Jump(t)
                | Op::JumpIfFalse(t)
                | Op::JumpIfTrue(t)
                | Op::JumpIfNotNullish(t)
                | Op::AbruptJump(t)
                | Op::BeginFinally(t) => {
                    entry_straight_line_end = entry_straight_line_end.min(t);
                }
                Op::EnterTry {
                    catch,
                    finally,
                    end,
                    ..
                } => {
                    if let Some(c) = catch {
                        entry_straight_line_end = entry_straight_line_end.min(c);
                    }
                    if let Some(f) = finally {
                        entry_straight_line_end = entry_straight_line_end.min(f);
                    }
                    entry_straight_line_end = entry_straight_line_end.min(end);
                }
                _ => {}
            }
            if entry_straight_line_end == 0 {
                break;
            }
        }
    }

    let mut init_counts = [0_u8; 128];
    let mut first_init_pc = [usize::MAX; 128];
    let mut has_clear = 0_u128;
    let mut max_clear_pc = [0_usize; 128];
    let mut disqualified = 0_u128;
    for (pc, op) in code.iter().enumerate() {
        op.for_each_local_slot_access(|slot, access| {
            if slot >= 128 {
                return;
            }
            let bit = 1_u128 << slot;
            if (candidates & bit) == 0 {
                return;
            }
            match access {
                LocalSlotAccess::ObserveRead => {}
                LocalSlotAccess::ObserveWrite => {
                    disqualified |= bit;
                }
                LocalSlotAccess::Clear => {
                    has_clear |= bit;
                    max_clear_pc[slot] = pc;
                }
                LocalSlotAccess::InitStore => {
                    if init_counts[slot] == 0 {
                        init_counts[slot] = 1;
                        first_init_pc[slot] = pc;
                    } else {
                        disqualified |= bit;
                    }
                }
            }
        });
    }

    let descendant_written = collect_descendant_written_parent_locals(code)?;
    disqualified |= descendant_written;

    let surviving = candidates & !disqualified;
    if surviving == 0 {
        return None;
    }

    let mut stable_from_pc = [usize::MAX; 128];
    let mut any_stable = false;
    let mut rem = surviving;
    while rem != 0 {
        let slot = rem.trailing_zeros() as usize;
        rem &= rem - 1;
        let bit = 1_u128 << slot;
        let cleared = (has_clear & bit) != 0;
        let local = &locals[slot];
        let from_pc = match init_counts[slot] {
            0 => {
                if !cleared && (local.parameter || local.hoisted) && !local.hoisted_function {
                    0
                } else {
                    usize::MAX
                }
            }
            1 => {
                let init_pc = first_init_pc[slot];
                if !cleared && local.hoisted_function && init_pc < hoisted_prologue_end {
                    0
                } else if !has_suspension_ops
                    && init_pc > 0
                    && init_pc < entry_straight_line_end
                    && (!cleared || max_clear_pc[slot] < init_pc)
                    && matches!(
                        &code[init_pc - 1],
                        Op::NewFunction { bytecode, .. }
                            if bytecode.frame_template().is_some_and(|tpl| !tpl.uses_this())
                    )
                {
                    if local.hoisted && !cleared {
                        0
                    } else {
                        init_pc + 1
                    }
                } else {
                    usize::MAX
                }
            }
            _ => usize::MAX,
        };
        if from_pc != usize::MAX {
            stable_from_pc[slot] = from_pc;
            any_stable = true;
        }
    }
    any_stable.then_some(stable_from_pc)
}

/// Computes the bitmask of local slots (`< 128`) in the current function that
/// are globally read-only from `pc = 0` (hoisted functions, parameters, and
/// non-TDZ `var` bindings with at most one entry-block initialization and zero
/// writes/clears anywhere in this function or its descendants).
pub(super) fn compute_hoisted_readonly_locals_mask(
    code: &[Op],
    plan: &BindingPlan,
    locals: &[Local],
    global_scope: bool,
) -> u128 {
    let Some(stable_from_pc) = compute_stable_local_pcs(code, plan, locals, global_scope) else {
        return 0;
    };
    let mut mask = 0_u128;
    for (slot, &from_pc) in stable_from_pc.iter().enumerate() {
        if from_pc == 0 {
            mask |= 1_u128 << slot;
        }
    }
    mask
}

/// Propagates the current function's stable read-only local mask into nested
/// child functions and class bodies after `link_children`, fusing flushed
/// received-upvalue `LoadLocal(t, slot) + <args> + Call(t, t, argc)` sequences
/// into `CallLocal`.
pub(super) fn fuse_child_hoisted_readonly_calls(
    code: &mut [Op],
    plan: &BindingPlan,
    locals: &[Local],
    global_scope: bool,
) {
    let Some(stable_from_pc) = compute_stable_local_pcs(code, plan, locals, global_scope) else {
        return;
    };
    let mut base_stable = 0_u128;
    let mut delayed = [(0_usize, 0_u128); 128];
    let mut delayed_len = 0_usize;
    for (slot, &from_pc) in stable_from_pc.iter().enumerate() {
        if from_pc == 0 {
            base_stable |= 1_u128 << slot;
        } else if from_pc != usize::MAX {
            delayed[delayed_len] = (from_pc, 1_u128 << slot);
            delayed_len += 1;
        }
    }
    let delayed = &delayed[..delayed_len];
    for (op_pc, op) in code.iter_mut().enumerate() {
        match op {
            Op::NewFunction { bytecode, .. } => {
                let mut parent_stable = base_stable;
                for &(from_pc, bit) in delayed {
                    if from_pc <= op_pc {
                        parent_stable |= bit;
                    }
                }
                if parent_stable != 0 {
                    propagate_stable_upvalues_into_child(bytecode, parent_stable, 0);
                }
            }
            Op::NewClass { definition } => {
                let mut parent_stable = base_stable;
                for &(from_pc, bit) in delayed {
                    if from_pc <= op_pc {
                        parent_stable |= bit;
                    }
                }
                if parent_stable != 0 {
                    propagate_into_class_def(definition, parent_stable, 0);
                }
            }
            _ => {}
        }
    }
}

fn propagate_into_class_def(
    definition: &mut Rc<ClassDefinition>,
    parent_local_stable: u128,
    parent_upvalue_stable: u128,
) {
    let def = Rc::make_mut(definition);
    propagate_stable_upvalues_into_child(
        &mut def.constructor.bytecode,
        parent_local_stable,
        parent_upvalue_stable,
    );
    let mut priv_idx = 0_usize;
    for element in &mut def.elements {
        match element {
            ClassElementDef::Method(m) => {
                propagate_stable_upvalues_into_child(
                    &mut m.bytecode,
                    parent_local_stable,
                    parent_upvalue_stable,
                );
            }
            ClassElementDef::StaticBlock(s) => {
                propagate_stable_upvalues_into_child(
                    &mut s.bytecode,
                    parent_local_stable,
                    parent_upvalue_stable,
                );
            }
            ClassElementDef::Field(f) => {
                if let Some(init) = &mut f.initializer {
                    propagate_stable_upvalues_into_child(
                        &mut init.bytecode,
                        parent_local_stable,
                        parent_upvalue_stable,
                    );
                }
            }
            ClassElementDef::Private(p) => {
                // `compiler_class.rs` pushes every private element into both
                // `elements` and `private_elements` in lockstep order. Rewrite
                // once and mirror the updated `Rc<Bytecode>` into `private_elements`.
                propagate_into_private(p, parent_local_stable, parent_upvalue_stable);
                if let Some(slot) = def.private_elements.get_mut(priv_idx) {
                    *slot = p.clone();
                }
                priv_idx += 1;
            }
        }
    }
    for p in def.private_elements.iter_mut().skip(priv_idx) {
        propagate_into_private(p, parent_local_stable, parent_upvalue_stable);
    }
}

fn propagate_into_private(
    def: &mut ClassPrivateElementDef,
    parent_local_stable: u128,
    parent_upvalue_stable: u128,
) {
    match def {
        ClassPrivateElementDef::Field { initializer, .. } => {
            if let Some(init) = initializer {
                propagate_stable_upvalues_into_child(
                    &mut init.bytecode,
                    parent_local_stable,
                    parent_upvalue_stable,
                );
            }
        }
        ClassPrivateElementDef::Method { def, .. }
        | ClassPrivateElementDef::Getter { def, .. }
        | ClassPrivateElementDef::Setter { def, .. } => {
            propagate_stable_upvalues_into_child(
                &mut def.bytecode,
                parent_local_stable,
                parent_upvalue_stable,
            );
        }
    }
}

fn propagate_stable_upvalues_into_child(
    child_rc: &mut Rc<Bytecode>,
    parent_local_stable: u128,
    parent_upvalue_stable: u128,
) {
    if child_rc.binding_plan.dynamic_scope_tree {
        return;
    }
    let mut child_received_stable = 0_u128;
    let mut child_slot_stable = 0_u128;
    for (upval_idx, (&slot, route)) in child_rc
        .received_upvalue_slots()
        .iter()
        .zip(child_rc.binding_plan.received.iter())
        .enumerate()
    {
        let is_stable = match *route {
            CaptureRoute::ParentLocal(parent_slot) => {
                parent_slot.0 < 128 && (parent_local_stable & (1_u128 << parent_slot.0)) != 0
            }
            CaptureRoute::ParentUpvalue(parent_idx) => {
                parent_idx < 128 && (parent_upvalue_stable & (1_u128 << parent_idx)) != 0
            }
            CaptureRoute::Named => false,
        };
        if is_stable {
            if upval_idx < 128 {
                child_received_stable |= 1_u128 << upval_idx;
            }
            if slot < FAST_RECEIVED_INDEX_BITS
                && child_rc
                    .locals
                    .get(slot)
                    .is_some_and(|l| !l.sloppy_global_fallback)
            {
                child_slot_stable |= 1_u128 << slot;
            }
        }
    }
    if child_slot_stable == 0 && child_received_stable == 0 {
        return;
    }
    let child = Rc::make_mut(child_rc);
    if child_slot_stable != 0 {
        child.stable_readonly_upvalue_slots |= child_slot_stable as u64;
        rewrite_child_reg_code_for_stable_callees(child, child_slot_stable);
    }
    if child_received_stable != 0 {
        for func_tpl in child.reg_code.functions.iter_mut() {
            propagate_stable_upvalues_into_child(&mut func_tpl.bytecode, 0, child_received_stable);
        }
        for class_def in child.reg_code.classes.iter_mut() {
            propagate_into_class_def(class_def, 0, child_received_stable);
        }
    }
}

fn op_breaks_fusion_window(op: RegOp) -> bool {
    is_dispatch_terminator(op)
        || op_has_jump_target_imm(op)
        || matches!(
            op,
            RegOp::EnterTry
                | RegOp::ExitTry
                | RegOp::BeginFinally
                | RegOp::EndFinally
                | RegOp::BindingBoundary
                | RegOp::EnterWith
                | RegOp::ExitWith
                | RegOp::FreshIterationScope
                | RegOp::FunctionPrologueEnd
                | RegOp::EnterDisposableScope
                | RegOp::DisposeScope
                | RegOp::DisposeAsyncStep
                | RegOp::DisposeAsyncRejected
        )
}

/// Conservative check returning `true` if `inst` might read or write `target_reg`
/// (which is always a temporary register `>= num_locals`).
fn inst_may_touch_temp_reg(inst: RegInst, target_reg: u16) -> bool {
    match inst.op {
        RegOp::LoadConst
        | RegOp::LoadLocal
        | RegOp::LoadLocalOrUndefined
        | RegOp::LoadThis
        | RegOp::LoadNewTarget
        | RegOp::LoadGlobal
        | RegOp::TypeofGlobal
        | RegOp::NewConstArray
        | RegOp::NewTemplateObject
        | RegOp::NewRegExp
        | RegOp::NewObjectLiteral
        | RegOp::NewFunction
        | RegOp::ImportMeta => inst.a == target_reg,
        RegOp::ClearReg | RegOp::RequireObjectCoercible | RegOp::RequireCallable => {
            inst.a == target_reg
        }
        RegOp::StoreLocal | RegOp::AssignLocal => inst.b == target_reg,
        RegOp::StoreConstLocal | RegOp::ClearLocal => false,
        RegOp::UpdateLocal => inst.b == target_reg,
        RegOp::StoreGlobalStrict | RegOp::StoreGlobalSloppy | RegOp::StoreLocalOrGlobalSloppy => {
            inst.a == target_reg
        }
        RegOp::UpdateGlobal => false,
        RegOp::Dup
        | RegOp::Unary
        | RegOp::Update
        | RegOp::ToNumeric
        | RegOp::ToString
        | RegOp::ToPropertyKey
        | RegOp::ToPropertyKeyForAccess
        | RegOp::Typeof
        | RegOp::GetIterator
        | RegOp::GetAsyncIterator
        | RegOp::EnumerateKeys => inst.a == target_reg || inst.b == target_reg,
        RegOp::BinaryConst | RegOp::AddConst | RegOp::StrictEqConst => {
            inst.a == target_reg || inst.b == target_reg
        }
        RegOp::Binary | RegOp::Add | RegOp::Sub | RegOp::Mul => {
            inst.a == target_reg || inst.b == target_reg || inst.c == target_reg
        }
        RegOp::BinaryGlobal => inst.a == target_reg,
        RegOp::GetThisPropNamed => inst.a == target_reg,
        RegOp::GetPropNamed | RegOp::GetPropIndex => inst.a == target_reg || inst.b == target_reg,
        RegOp::GetProp => inst.a == target_reg || inst.b == target_reg || inst.c == target_reg,
        RegOp::SetProp | RegOp::SetPropNamed | RegOp::SetPropIndex => {
            inst.a == target_reg || inst.b == target_reg || inst.c == target_reg
        }
        RegOp::GetMethodNamed | RegOp::GetThisMethodNamed => {
            inst.a <= target_reg || (inst.b != NO_REG && inst.b <= target_reg)
        }
        RegOp::CallLocal => {
            let argc_tag = inst.flags & 0x03;
            inst.a <= target_reg
                || (argc_tag != CALL_CONTIGUOUS_ARGS_TAG
                    && ((argc_tag >= 1
                        && (inst.flags & FLAG_CALL_ARG0_TEMP) != 0
                        && inst.c == target_reg)
                        || (argc_tag >= 2
                            && (inst.flags & FLAG_CALL_ARG1_TEMP) != 0
                            && (inst.imm as u16) == target_reg)))
        }
        RegOp::CallGlobal => {
            let argc_tag = inst.flags & 0x03;
            inst.a <= target_reg
                || (argc_tag != CALL_CONTIGUOUS_ARGS_TAG
                    && ((argc_tag >= 1
                        && (inst.flags & FLAG_CALL_ARG0_TEMP) != 0
                        && inst.b == target_reg)
                        || (argc_tag >= 2
                            && (inst.flags & FLAG_CALL_ARG1_TEMP) != 0
                            && inst.c == target_reg)))
        }
        RegOp::Call
        | RegOp::CallResolved
        | RegOp::CallResolvedGuardedMathUnary
        | RegOp::CallSpread
        | RegOp::CallResolvedSpread
        | RegOp::New
        | RegOp::NewSpread
        | RegOp::NewArray
        | RegOp::ExtendArray
        | RegOp::NewObjectDataLiteral
        | RegOp::DefineObjectProperty
        | RegOp::CopyObjectSpread => inst.a <= target_reg || inst.b <= target_reg,
        _ => true,
    }
}

pub(super) fn rewrite_child_reg_code_for_stable_callees(child: &mut Bytecode, stable_slots: u128) {
    let old_insts: &[RegInst] = &child.reg_code.insts;
    let old_len = old_insts.len();
    if old_len < 2 {
        return;
    }
    let num_locals = child.reg_code.num_locals;
    let mut has_stable_load = false;
    let mut has_call = false;
    for inst in old_insts {
        if inst.op == RegOp::Call {
            has_call = true;
        } else if inst.op == RegOp::LoadLocal
            && inst.a >= num_locals
            && usize::from(inst.b) < FAST_RECEIVED_INDEX_BITS
            && (stable_slots & (1_u128 << inst.b)) != 0
        {
            has_stable_load = true;
        }
        if has_stable_load && has_call {
            break;
        }
    }
    if !(has_stable_load && has_call) {
        return;
    }

    let mut pinned = vec![false; old_len + 1];
    pinned[0] = true;
    for inst in old_insts {
        if op_has_jump_target_imm(inst.op) || inst.op == RegOp::BeginFinally {
            let target = inst.imm as usize;
            if target <= old_len {
                pinned[target] = true;
            }
        }
    }
    for handler in &child.reg_code.try_handlers {
        if let Some(c) = handler.catch
            && c <= old_len
        {
            pinned[c] = true;
        }
        if let Some(f) = handler.finally
            && f <= old_len
        {
            pinned[f] = true;
        }
        if handler.end <= old_len {
            pinned[handler.end] = true;
        }
    }
    for span in &child.reg_code.try_spans {
        pinned[span.start as usize] = true;
        pinned[span.end as usize] = true;
    }
    for site in &child.binding_plan.references.sites {
        if site.start <= old_len {
            pinned[site.start] = true;
        }
    }
    for life in &child.binding_plan.references.lifetimes {
        if life.start <= old_len {
            pinned[life.start] = true;
        }
        if life.end <= old_len {
            pinned[life.end] = true;
        }
    }
    for event in &child.binding_plan.references.events {
        if event.pc <= old_len {
            pinned[event.pc] = true;
        }
    }
    for site in &child.binding_plan.exposure.sites {
        if site.pc <= old_len {
            pinned[site.pc] = true;
        }
    }
    if let Some(pc) = child.binding_plan.prologue_end
        && pc <= old_len
    {
        pinned[pc] = true;
    }

    let mut deleted = vec![false; old_len];
    let mut replacements: Vec<(usize, RegInst)> = Vec::new();
    for load_pc in 0..old_len {
        let load = old_insts[load_pc];
        if load.op != RegOp::LoadLocal {
            continue;
        }
        let base_reg = load.a;
        let callee_slot = load.b;
        if base_reg < num_locals
            || usize::from(callee_slot) >= FAST_RECEIVED_INDEX_BITS
            || (stable_slots & (1_u128 << callee_slot)) == 0
        {
            continue;
        }
        for (scan, &inst) in old_insts.iter().enumerate().skip(load_pc + 1) {
            if pinned[scan] {
                break;
            }
            if inst.op == RegOp::Call && inst.a == base_reg && inst.b == base_reg {
                let discard_flag = inst.flags & 0x40;
                if inst.imm <= 2 {
                    let argc = inst.imm as u8;
                    let arg0 = if argc >= 1 { base_reg + 1 } else { NO_REG };
                    let arg1 = if argc >= 2 {
                        u32::from(base_reg + 2)
                    } else {
                        u32::from(NO_REG)
                    };
                    let temp_flags = (if argc >= 1 { FLAG_CALL_ARG0_TEMP } else { 0 })
                        | (if argc >= 2 { FLAG_CALL_ARG1_TEMP } else { 0 });
                    deleted[load_pc] = true;
                    replacements.push((
                        scan,
                        RegInst::full(
                            RegOp::CallLocal,
                            argc | discard_flag | temp_flags,
                            base_reg,
                            callee_slot,
                            arg0,
                            arg1,
                        ),
                    ));
                    break;
                }
                if inst.imm <= u32::from(u16::MAX)
                    && let Some(arg_start) = base_reg.checked_add(1)
                {
                    deleted[load_pc] = true;
                    replacements.push((
                        scan,
                        RegInst::full(
                            RegOp::CallLocal,
                            CALL_CONTIGUOUS_ARGS_TAG | discard_flag,
                            base_reg,
                            callee_slot,
                            arg_start,
                            inst.imm,
                        ),
                    ));
                    break;
                }
            }
            if op_breaks_fusion_window(inst.op) || inst_may_touch_temp_reg(inst, base_reg) {
                break;
            }
        }
    }

    if replacements.is_empty() {
        return;
    }

    let mut patched: Vec<RegInst> = old_insts.to_vec();
    for (pc, inst) in replacements {
        patched[pc] = inst;
    }

    let mut old_to_new = vec![0_usize; old_len + 1];
    let mut new_insts = Vec::with_capacity(old_len);
    let has_pc_scopes = !child.binding_plan.pc_scopes.is_empty();
    let mut new_pc_scopes = Vec::with_capacity(if has_pc_scopes {
        child.binding_plan.pc_scopes.len()
    } else {
        0
    });
    for (pc, inst) in patched.into_iter().enumerate() {
        old_to_new[pc] = new_insts.len();
        if !deleted[pc] {
            new_insts.push(inst);
            if let Some(&scope) = child.binding_plan.pc_scopes.get(pc) {
                new_pc_scopes.push(scope);
            }
        }
    }
    old_to_new[old_len] = new_insts.len();

    for inst in &mut new_insts {
        if op_has_jump_target_imm(inst.op) || inst.op == RegOp::BeginFinally {
            inst.imm = u32::try_from(old_to_new[inst.imm as usize]).expect("relocated pc u32");
        }
    }
    for handler in &mut child.reg_code.try_handlers {
        if let Some(c) = &mut handler.catch {
            *c = old_to_new[*c];
        }
        if let Some(f) = &mut handler.finally {
            *f = old_to_new[*f];
        }
        handler.end = old_to_new[handler.end];
        handler.start = old_to_new[handler.start];
    }
    let relocate = |pc: u32| u32::try_from(old_to_new[pc as usize]).expect("relocated pc u32");
    for span in &mut child.reg_code.try_spans {
        span.start = relocate(span.start);
        span.end = relocate(span.end);
    }
    for site in &mut child.binding_plan.references.sites {
        site.start = old_to_new[site.start];
    }
    for life in &mut child.binding_plan.references.lifetimes {
        life.start = old_to_new[life.start];
        life.end = old_to_new[life.end];
    }
    for event in &mut child.binding_plan.references.events {
        event.pc = old_to_new[event.pc];
    }
    for site in &mut child.binding_plan.exposure.sites {
        site.pc = old_to_new[site.pc];
    }
    child.binding_plan.prologue_end = child.binding_plan.prologue_end.map(|pc| old_to_new[pc]);
    if has_pc_scopes {
        child.binding_plan.pc_scopes = new_pc_scopes.into_boxed_slice();
    }
    child
        .binding_plan
        .validate(child.locals.len(), new_insts.len());

    let static_proof = StaticLocalProof::compute(
        &child.locals,
        &child.binding_plan,
        !child.global_scope,
        child.global_scope,
        false,
        child.contains_direct_eval(),
        child.contains_with(),
    );
    let constants = Rc::from(child.reg_code.insts.constants());
    let named_get_sites = Rc::clone(child.reg_code.named_get_sites());
    let named_set_sites = Rc::clone(child.reg_code.named_set_sites());
    let global_caches = Rc::clone(child.reg_code.global_caches());
    child.reg_code.insts = VerifiedInsts::verify_with_static_proof(
        new_insts.into_boxed_slice(),
        child.reg_code.num_registers,
        constants,
        named_get_sites,
        named_set_sites,
        global_caches,
        &child.reg_code.iter_scopes,
        &child.reg_code.try_handlers,
        Some(&static_proof),
    )
    .expect("upvalue_call_fuse produced valid RegCode");
    child.recompute_frame_template();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bytecode::reg_code::{FLAG_MATH_BIN_OP_MASK, GuardedMathBinaryOp};

    fn lower_script(src: &str) -> crate::bytecode::ir::Bytecode {
        let program = qjs_parser::parse_script(src).expect("parse script");
        crate::compile_script(&program).expect("compile script")
    }

    #[test]
    fn call_local_temp_const_args_hoisted_readonly_fusion_and_tdz_safety() {
        // 1. Hoisted-readonly inner function `fib` fuses both `fib(n - 1)` and `fib(n - 2)`
        //    into `CallLocal` with `FLAG_CALL_ARG0_TEMP` and zero `RegOp::Call`.
        let code = lower_script(
            "function outer() { \
               function fib(n) { return n <= 1 ? n : fib(n - 1) + fib(n - 2); } \
               return fib(5); \
             }",
        );
        let outer_bc = &code.reg_code.functions[0].bytecode;
        let fib_bc = &outer_bc.reg_code.functions[0].bytecode;
        let fib_insts = &*fib_bc.reg_code.insts;
        let call_locals: Vec<_> = fib_insts
            .iter()
            .filter(|i| i.op == RegOp::CallLocal)
            .collect();
        assert_eq!(
            call_locals.len(),
            2,
            "expected 2 CallLocal ops in fib: {fib_insts:?}"
        );
        assert!(
            call_locals
                .iter()
                .all(|i| (i.flags & 0x03) == 1 && (i.flags & FLAG_CALL_ARG0_TEMP) != 0),
            "expected argc=1 + FLAG_CALL_ARG0_TEMP on fib CallLocal ops: {call_locals:?}"
        );
        assert!(
            !fib_insts.iter().any(|i| i.op == RegOp::Call),
            "fib should not retain generic RegOp::Call: {fib_insts:?}"
        );

        // 2. TDZ `const` upvalue MUST NOT fuse `LoadLocal` across argument evaluation.
        let tdz_code = lower_script(
            "function outer() { \
               function inner() { return c(side()); } \
               const c = () => 1; \
               return inner; \
             }",
        );
        let tdz_outer = &tdz_code.reg_code.functions[0].bytecode;
        let tdz_inner = &tdz_outer.reg_code.functions[0].bytecode;
        assert!(
            !tdz_inner
                .reg_code
                .insts
                .iter()
                .any(|i| i.op == RegOp::CallLocal),
            "TDZ const upvalue must not fuse into CallLocal: {:?}",
            &*tdz_inner.reg_code.insts
        );

        // 3. Mutated hoisted function MUST NOT fuse across argument evaluation.
        let mut_code = lower_script(
            "function outer() { \
               function f(x) { return x; } \
               function inner(a) { return f((f = () => 0, a)); } \
               return inner; \
             }",
        );
        let mut_outer = &mut_code.reg_code.functions[0].bytecode;
        let mut_inner = &mut_outer.reg_code.functions[1].bytecode;
        assert!(
            !mut_inner
                .reg_code
                .insts
                .iter()
                .any(|i| i.op == RegOp::CallLocal),
            "mutated hoisted function must not fuse into CallLocal: {:?}",
            &*mut_inner.reg_code.insts
        );

        // 3b. Shadowed-let mutator MUST NOT mask outer write in direct OR sibling closure calls.
        let direct_shadow_code = lower_script(
            "function outer() { \
               function f(x) { return x; } \
               function mutator() { f = (x) => x + 100; { let f = 1; } } \
               return f((mutator(), 5)); \
             }",
        );
        let direct_outer = &direct_shadow_code.reg_code.functions[0].bytecode;
        assert!(
            !direct_outer
                .reg_code
                .insts
                .iter()
                .any(|i| i.op == RegOp::CallLocal && i.b == 0),
            "direct shadowed-let mutator must disqualify f from CallLocal: {:?}",
            &*direct_outer.reg_code.insts
        );
        let shadow_mut_code = lower_script(
            "function outer() { \
               function f(x) { return x; } \
               function mutator() { f = (x) => x + 100; { let f = 1; } } \
               function caller(a) { return f((mutator(), a)); } \
               return caller(5); \
             }",
        );
        let shadow_outer = &shadow_mut_code.reg_code.functions[0].bytecode;
        let shadow_caller = &shadow_outer.reg_code.functions[2].bytecode;
        assert!(
            !shadow_caller
                .reg_code
                .insts
                .iter()
                .any(|i| i.op == RegOp::CallLocal && i.b == 0),
            "shadowed-let mutator must disqualify f from CallLocal fusion: {:?}",
            &*shadow_caller.reg_code.insts
        );

        // 3c. `try { return f(n - 1); } finally { x = 1; }` fuses cleanly and keeps `frame_template`.
        let tf_code = lower_script(
            "function outer() { \
               let x = 0; \
               function f(n) { \
                 if (n <= 0) return 0; \
                 try { return f(n - 1); } finally { x = 1; } \
               } \
               return f(3); \
             }",
        );
        let tf_outer = &tf_code.reg_code.functions[0].bytecode;
        let tf_f = &tf_outer.reg_code.functions[0].bytecode;
        assert!(
            tf_f.reg_code.insts.iter().any(|i| i.op == RegOp::CallLocal),
            "try/finally recursive hoisted function should fuse into CallLocal: {:?}",
            &*tf_f.reg_code.insts
        );
        assert!(tf_f.frame_template().is_some());

        // 3d. Explicitly test `rewrite_child_reg_code_for_stable_callees` when
        //     `pc_scopes.len() == insts.len() - 1` (trailing synthetic `RegOp::Unreachable`).
        let unreach_code = lower_script(
            "function outer() { \
               function f(n) { return n <= 0 ? 0 : f(n - 1); } \
               return f(3); \
             }",
        );
        let mut synthetic_child = (*unreach_code.reg_code.functions[0]
            .bytecode
            .reg_code
            .functions[0]
            .bytecode)
            .clone();
        let mut raw_insts: Vec<RegInst> = synthetic_child.reg_code.insts.to_vec();
        let call_idx = raw_insts
            .iter()
            .position(|i| i.op == RegOp::CallLocal)
            .expect("CallLocal in fib-like child");
        let call_local = raw_insts[call_idx];
        let insert_at = call_idx - 1;
        raw_insts[call_idx] = RegInst::full(RegOp::Call, 0, call_local.a, call_local.a, 0, 1);
        raw_insts.insert(
            insert_at,
            RegInst::op_ab(RegOp::LoadLocal, call_local.a, call_local.b),
        );
        for inst in &mut raw_insts {
            if op_has_jump_target_imm(inst.op) && (inst.imm as usize) > insert_at {
                inst.imm += 1;
            }
        }
        raw_insts.push(RegInst::new(RegOp::Unreachable));
        let scopes_len = raw_insts.len() - 1;
        synthetic_child.binding_plan.pc_scopes =
            vec![crate::binding::ScopeId(0); scopes_len].into_boxed_slice();
        let constants = Rc::from(synthetic_child.reg_code.insts.constants());
        let named_get = Rc::clone(synthetic_child.reg_code.named_get_sites());
        let named_set = Rc::clone(synthetic_child.reg_code.named_set_sites());
        let global_caches = Rc::clone(synthetic_child.reg_code.global_caches());
        let synthetic_proof = StaticLocalProof::compute(
            &synthetic_child.locals,
            &synthetic_child.binding_plan,
            true,
            false,
            false,
            false,
            false,
        );
        synthetic_child.reg_code.insts = VerifiedInsts::verify_with_static_proof(
            raw_insts.into_boxed_slice(),
            synthetic_child.reg_code.num_registers,
            constants,
            named_get,
            named_set,
            global_caches,
            &synthetic_child.reg_code.iter_scopes,
            &synthetic_child.reg_code.try_handlers,
            Some(&synthetic_proof),
        )
        .expect("valid synthetic child");
        rewrite_child_reg_code_for_stable_callees(&mut synthetic_child, 1_u128 << call_local.b);
        assert_eq!(
            synthetic_child.binding_plan.pc_scopes.len() + 1,
            synthetic_child.reg_code.insts.len()
        );
        assert!(
            synthetic_child
                .reg_code
                .insts
                .iter()
                .any(|i| i.op == RegOp::CallLocal)
        );
        assert!(synthetic_child.frame_template().is_some());

        // 4. CallGlobal accepts constant/local arguments with temp flags, while keeping
        //    `LoadGlobal` ahead of potentially effectful argument expressions (`x + 1`).
        let global_code = lower_script("function g(x) { return glob(1, 42) + glob(x, 7); }");
        let g_insts = &*global_code.reg_code.functions[0].bytecode.reg_code.insts;
        let call_globals: Vec<_> = g_insts
            .iter()
            .filter(|i| i.op == RegOp::CallGlobal)
            .collect();
        assert_eq!(
            call_globals.len(),
            2,
            "expected 2 CallGlobal in g: {g_insts:?}"
        );
        assert_eq!(
            call_globals[0].flags & (0x03 | FLAG_CALL_ARG0_TEMP | FLAG_CALL_ARG1_TEMP),
            2 | FLAG_CALL_ARG0_TEMP | FLAG_CALL_ARG1_TEMP
        );
        assert_eq!(
            call_globals[1].flags & (0x03 | FLAG_CALL_ARG0_TEMP | FLAG_CALL_ARG1_TEMP),
            2 | FLAG_CALL_ARG1_TEMP
        );

        // Local callee with temp + const args emits CallLocal with both temp flags.
        let local_temp_code = lower_script("function h(fn, x) { return fn(x + 1, 42); }");
        let h_insts = &*local_temp_code.reg_code.functions[0]
            .bytecode
            .reg_code
            .insts;
        let h_calls: Vec<_> = h_insts
            .iter()
            .filter(|i| i.op == RegOp::CallLocal)
            .collect();
        assert_eq!(h_calls.len(), 1, "expected CallLocal in h: {h_insts:?}");
        assert_eq!(
            h_calls[0].flags & (0x03 | FLAG_CALL_ARG0_TEMP | FLAG_CALL_ARG1_TEMP),
            2 | FLAG_CALL_ARG0_TEMP | FLAG_CALL_ARG1_TEMP
        );
    }

    #[test]
    fn guarded_math_binary_lowering_emission_and_guards() {
        use crate::bytecode::reg_code::{
            FUSED_GLOBAL_MATH_BIT, FUSED_GLOBAL_MATH_OP_MASK, FUSED_GLOBAL_MATH_OP_SHIFT,
            FusedMathOp,
        };
        let code = lower_script(
            "function f(a, b) { \
               return Math.pow(a, b) + Math.imul(a, b) + Math.atan2(a, b) + Math.min(a, b) + Math.max(a, b); \
             }",
        );
        let f_insts = &*code.reg_code.functions[0].bytecode.reg_code.insts;
        let ops: Vec<_> = f_insts
            .iter()
            .filter_map(|i| {
                if i.op != RegOp::CallResolvedGuardedMathUnary {
                    return None;
                }
                if i.imm == 2 {
                    GuardedMathBinaryOp::from_code(i.flags & FLAG_MATH_BIN_OP_MASK)
                } else if (i.imm & FUSED_GLOBAL_MATH_BIT) != 0 {
                    match FusedMathOp::from_code(
                        ((i.imm >> FUSED_GLOBAL_MATH_OP_SHIFT) & FUSED_GLOBAL_MATH_OP_MASK) as u8,
                    )? {
                        FusedMathOp::Pow => Some(GuardedMathBinaryOp::Pow),
                        FusedMathOp::Imul => Some(GuardedMathBinaryOp::Imul),
                        FusedMathOp::Atan2 => Some(GuardedMathBinaryOp::Atan2),
                        FusedMathOp::Min => Some(GuardedMathBinaryOp::Min),
                        FusedMathOp::Max => Some(GuardedMathBinaryOp::Max),
                        _ => None,
                    }
                } else {
                    None
                }
            })
            .collect();
        assert_eq!(
            ops,
            vec![
                GuardedMathBinaryOp::Pow,
                GuardedMathBinaryOp::Imul,
                GuardedMathBinaryOp::Atan2,
                GuardedMathBinaryOp::Min,
                GuardedMathBinaryOp::Max,
            ]
        );

        // Shadowed local Math, wrong arity (1 or 3 args), and compound assignment before unrelated call
        // must NOT emit 2-arg CallResolvedGuardedMathUnary.
        let neg_code = lower_script(
            "function neg(a, b, c, other) { \
               const r1 = Math.pow(a); \
               const r2 = Math.max(a, b, c); \
               Math.pow += 1; \
               const r3 = other.fn(a, b); \
               { const Math = { pow: (x, y) => x - y }; return r1 + r2 + r3 + Math.pow(a, b); } \
             }",
        );
        let neg_insts = &*neg_code.reg_code.functions[0].bytecode.reg_code.insts;
        assert!(
            !neg_insts.iter().any(|i| {
                i.op == RegOp::CallResolvedGuardedMathUnary
                    && (i.imm == 2
                        || ((i.imm & FUSED_GLOBAL_MATH_BIT) != 0
                            && FusedMathOp::from_code(
                                ((i.imm >> FUSED_GLOBAL_MATH_OP_SHIFT) & FUSED_GLOBAL_MATH_OP_MASK)
                                    as u8,
                            )
                            .is_some_and(FusedMathOp::is_binary)))
            }),
            "unexpected 2-arg CallResolvedGuardedMathUnary in neg: {neg_insts:?}"
        );
    }

    #[test]
    fn entry_block_var_and_dominated_const_upvalue_call_fusion() {
        // 1. Entry-block single-init `var helper = ...` is globally stable for
        //    both hoisted functions and later closures in non-suspending IIFEs.
        let umd_code = lower_script(
            "(function() { \
               var helper = function(x) { return x + 1; }; \
               function hoistedCaller(a) { return helper(a * 2); } \
               var laterCaller = function(a) { return helper(a + 3); }; \
               return hoistedCaller(4) + laterCaller(5); \
             })",
        );
        let umd_iife = &umd_code.reg_code.functions[0].bytecode;
        let hoisted_insts = &*umd_iife.reg_code.functions[0].bytecode.reg_code.insts;
        let later_insts = &*umd_iife.reg_code.functions[2].bytecode.reg_code.insts;
        assert!(
            hoisted_insts.iter().any(|i| i.op == RegOp::CallLocal),
            "expected CallLocal for hoistedCaller calling entry-block var: {hoisted_insts:?}"
        );
        assert!(
            later_insts.iter().any(|i| i.op == RegOp::CallLocal),
            "expected CallLocal for laterCaller calling entry-block var: {later_insts:?}"
        );

        // 2. Dominated `const` fuses into closures created AFTER init_pc, while
        //    hoisted functions BEFORE init_pc still preserve TDZ ReferenceError order.
        let const_code = lower_script(
            "function outer() { \
               function early() { return c(side()); } \
               const c = function(x) { return x + 1; }; \
               const late = function(x) { return c(x + 2); }; \
               return [early, late]; \
             }",
        );
        let const_outer = &const_code.reg_code.functions[0].bytecode;
        let early_insts = &*const_outer.reg_code.functions[0].bytecode.reg_code.insts;
        let late_insts = &*const_outer.reg_code.functions[2].bytecode.reg_code.insts;
        assert!(
            !early_insts.iter().any(|i| i.op == RegOp::CallLocal),
            "hoisted closure before const init must not fuse: {early_insts:?}"
        );
        assert!(
            late_insts.iter().any(|i| i.op == RegOp::CallLocal),
            "dominated closure after const init must fuse: {late_insts:?}"
        );

        // 3. Generator suspending before `var helper = ...` must NOT fuse into hoisted closure.
        let gen_code = lower_script(
            "function* gen() { \
               function early() { return h(side()); } \
               yield early; \
               var h = function(x) { return x; }; \
             }",
        );
        let gen_outer = &gen_code.reg_code.functions[0].bytecode;
        let gen_early = &*gen_outer.reg_code.functions[0].bytecode.reg_code.insts;
        assert!(
            !gen_early.iter().any(|i| i.op == RegOp::CallLocal),
            "generator suspension before var init must disqualify fusion: {gen_early:?}"
        );

        // 4. Native-builtin aliases (`var nativeAlias = Math.abs`) must NOT fuse
        //    into `CallLocal` (would bypass `Call`'s fast in-place native path).
        let native_code = lower_script(
            "(function() { \
               var nativeAlias = Math.abs; \
               function callNative(x) { return nativeAlias(x - 1); } \
               return callNative(-5); \
             })",
        );
        let native_iife = &native_code.reg_code.functions[0].bytecode;
        let call_native = &*native_iife.reg_code.functions[0].bytecode.reg_code.insts;
        assert!(
            !call_native.iter().any(|i| i.op == RegOp::CallLocal),
            "native-builtin var alias must not fuse into CallLocal: {call_native:?}"
        );

        // 5. Sloppy `this`-using constructors (`var Ctor = function(x) { this.x = x; }`)
        //    must NOT fuse into `CallLocal` (plain calls fail `plain_call_admits_in_dispatch`).
        let ctor_code = lower_script(
            "(function() { \
               var Ctor = function(x) { this.x = x; return this; }; \
               function callCtor(a) { return Ctor(a + 1); } \
               return callCtor(3); \
             })",
        );
        let ctor_iife = &ctor_code.reg_code.functions[0].bytecode;
        let call_ctor = &*ctor_iife.reg_code.functions[0].bytecode.reg_code.insts;
        assert!(
            !call_ctor.iter().any(|i| i.op == RegOp::CallLocal),
            "this-using var constructor must not fuse into CallLocal: {call_ctor:?}"
        );
    }
}
