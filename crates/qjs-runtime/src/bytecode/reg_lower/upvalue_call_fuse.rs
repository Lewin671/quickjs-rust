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
//! Soundness invariant: lexical `let`/`const` bindings are NEVER admitted, so a
//! closure invoked before a `const` declaration line still loads the upvalue
//! and throws `ReferenceError` before evaluating argument expressions.

use std::collections::HashSet;
use std::rc::Rc;

use crate::bytecode::binding_captures::CaptureRoute;
use crate::bytecode::binding_plan::BindingPlan;
use crate::bytecode::frame_bank::FAST_RECEIVED_INDEX_BITS;
use crate::bytecode::ir::{
    Bytecode, ClassElementDef, ClassPrivateElementDef, Local, LocalSlotAccess, Op,
};
use crate::bytecode::reg_code::{FLAG_CALL_ARG0_TEMP, FLAG_CALL_ARG1_TEMP, NO_REG, RegInst, RegOp};
use crate::bytecode::vm::unchecked::{
    VerifiedInsts, is_dispatch_terminator, op_has_jump_target_imm,
};

use super::static_locals::StaticLocalProof;

fn collect_written_names_from_bytecode<'a>(bc: &'a Bytecode, out: &mut HashSet<&'a str>) {
    for name in bc.closure_written_binding_names_ref() {
        out.insert(name.as_str());
    }
}

fn collect_written_names_from_private<'a>(
    def: &'a ClassPrivateElementDef,
    out: &mut HashSet<&'a str>,
) {
    match def {
        ClassPrivateElementDef::Field { initializer, .. } => {
            if let Some(init) = initializer {
                collect_written_names_from_bytecode(&init.bytecode, out);
            }
        }
        ClassPrivateElementDef::Method { def, .. }
        | ClassPrivateElementDef::Getter { def, .. }
        | ClassPrivateElementDef::Setter { def, .. } => {
            collect_written_names_from_bytecode(&def.bytecode, out);
        }
    }
}

fn collect_descendant_written_names<'a>(code: &'a [Op], out: &mut HashSet<&'a str>) {
    for op in code {
        match op {
            Op::NewFunction { bytecode, .. } => {
                collect_written_names_from_bytecode(bytecode, out);
            }
            Op::NewClass { definition } => {
                collect_written_names_from_bytecode(&definition.constructor.bytecode, out);
                for element in &definition.elements {
                    match element {
                        ClassElementDef::Method(def) => {
                            collect_written_names_from_bytecode(&def.bytecode, out);
                        }
                        ClassElementDef::StaticBlock(def) => {
                            collect_written_names_from_bytecode(&def.bytecode, out);
                        }
                        ClassElementDef::Field(def) => {
                            if let Some(init) = &def.initializer {
                                collect_written_names_from_bytecode(&init.bytecode, out);
                            }
                        }
                        ClassElementDef::Private(def) => {
                            collect_written_names_from_private(def, out);
                        }
                    }
                }
                for def in &definition.private_elements {
                    collect_written_names_from_private(def, out);
                }
            }
            _ => {}
        }
    }
}

/// Returns a bitmask of local slots `< 128` in the current function that are
/// provably non-TDZ (initialized during hoisted function/var or simple-parameter
/// instantiation before any statement or closure can execute) and write-free
/// across the current function and every nested closure/class.
///
/// Always returns `0` for `global_scope`, dynamic scope trees (`eval`/`with`),
/// or functions with non-trivial parameter prologues (`prologue_end > 0`), and
/// never admits `let`/`const` lexicals.
pub(super) fn compute_hoisted_readonly_locals_mask(
    code: &[Op],
    plan: &BindingPlan,
    locals: &[Local],
    global_scope: bool,
) -> u128 {
    if global_scope || plan.dynamic_scope_tree || plan.prologue_end.is_some_and(|p| p > 0) {
        return 0;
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
            && (local.hoisted_function || local.hoisted || local.parameter)
        {
            candidates |= bit;
        }
    }
    if candidates == 0 {
        return 0;
    }

    // Hoisted FunctionDeclarations are instantiated at the start of the body
    // via pure `NewFunction` + `StoreLocal` pairs before any user code runs.
    let mut hoisted_prologue_end = 0_usize;
    for (pc, op) in code.iter().enumerate() {
        let allowed = match op {
            Op::FunctionPrologueEnd | Op::NewFunction { .. } => true,
            Op::StoreLocal(slot) => locals.get(*slot).is_some_and(|l| l.hoisted_function),
            _ => false,
        };
        if allowed {
            hoisted_prologue_end = pc + 1;
        } else {
            break;
        }
    }

    let mut init_stores = [0_u8; 128];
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
                LocalSlotAccess::ObserveWrite | LocalSlotAccess::Clear => {
                    disqualified |= bit;
                }
                LocalSlotAccess::InitStore => {
                    if locals[slot].hoisted_function
                        && pc < hoisted_prologue_end
                        && init_stores[slot] == 0
                    {
                        init_stores[slot] = 1;
                    } else {
                        disqualified |= bit;
                    }
                }
            }
        });
    }

    let mut child_written = HashSet::new();
    collect_descendant_written_names(code, &mut child_written);

    let mut result = candidates & !disqualified;
    let mut rem = result;
    while rem != 0 {
        let slot = rem.trailing_zeros() as usize;
        rem &= rem - 1;
        let bit = 1_u128 << slot;
        let local = &locals[slot];
        if child_written.contains(local.name.as_str())
            || (local.hoisted_function && init_stores[slot] != 1)
        {
            result &= !bit;
        }
    }
    result
}

/// Propagates the current function's hoisted-readonly local mask into nested
/// child functions after `link_children`, fusing flushed received-upvalue
/// `LoadLocal(t, slot) + <args> + Call(t, t, argc <= 2)` sequences into
/// `CallLocal` with temp-arg flags.
pub(super) fn fuse_child_hoisted_readonly_calls(
    code: &mut [Op],
    plan: &BindingPlan,
    locals: &[Local],
    global_scope: bool,
) {
    let parent_stable = compute_hoisted_readonly_locals_mask(code, plan, locals, global_scope);
    if parent_stable == 0 {
        return;
    }
    for op in code.iter_mut() {
        match op {
            Op::NewFunction { bytecode, .. } => {
                propagate_stable_upvalues_into_child(bytecode, parent_stable, 0);
            }
            Op::NewClass { definition } => {
                let def = Rc::make_mut(definition);
                propagate_stable_upvalues_into_child(
                    &mut def.constructor.bytecode,
                    parent_stable,
                    0,
                );
                for element in &mut def.elements {
                    match element {
                        ClassElementDef::Method(m) => {
                            propagate_stable_upvalues_into_child(&mut m.bytecode, parent_stable, 0);
                        }
                        ClassElementDef::StaticBlock(s) => {
                            propagate_stable_upvalues_into_child(&mut s.bytecode, parent_stable, 0);
                        }
                        ClassElementDef::Field(f) => {
                            if let Some(init) = &mut f.initializer {
                                propagate_stable_upvalues_into_child(
                                    &mut init.bytecode,
                                    parent_stable,
                                    0,
                                );
                            }
                        }
                        ClassElementDef::Private(p) => {
                            propagate_into_private(p, parent_stable, 0);
                        }
                    }
                }
                for p in &mut def.private_elements {
                    propagate_into_private(p, parent_stable, 0);
                }
            }
            _ => {}
        }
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
        rewrite_child_reg_code_for_stable_callees(child, child_slot_stable);
    }
    if child_received_stable != 0 {
        for func_tpl in child.reg_code.functions.iter_mut() {
            propagate_stable_upvalues_into_child(&mut func_tpl.bytecode, 0, child_received_stable);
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
        RegOp::Call
        | RegOp::CallLocal
        | RegOp::CallGlobal
        | RegOp::CallResolved
        | RegOp::CallResolvedGuardedMathUnary
        | RegOp::CallResolvedGuardedMathBinary
        | RegOp::CallSpread
        | RegOp::CallResolvedSpread
        | RegOp::New
        | RegOp::NewSpread
        | RegOp::NewArray
        | RegOp::ExtendArray
        | RegOp::NewObjectDataLiteral
        | RegOp::DefineObjectProperty
        | RegOp::CopyObjectSpread => {
            inst.a <= target_reg
                || (inst.op != RegOp::CallLocal
                    && inst.op != RegOp::CallGlobal
                    && inst.b <= target_reg)
        }
        _ => true,
    }
}

fn rewrite_child_reg_code_for_stable_callees(child: &mut Bytecode, stable_slots: u128) {
    let old_insts: &[RegInst] = &child.reg_code.insts;
    let old_len = old_insts.len();
    if old_len < 2 {
        return;
    }
    let num_locals = child.reg_code.num_locals;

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
            if inst.op == RegOp::Call && inst.a == base_reg && inst.b == base_reg && inst.imm <= 2 {
                let argc = inst.imm as u8;
                let discard_flag = inst.flags & 0x40;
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
    let mut new_pc_scopes = Vec::with_capacity(if has_pc_scopes { old_len } else { 0 });
    for (pc, inst) in patched.into_iter().enumerate() {
        old_to_new[pc] = new_insts.len();
        if !deleted[pc] {
            new_insts.push(inst);
            if has_pc_scopes {
                new_pc_scopes.push(child.binding_plan.pc_scopes[pc]);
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
        true,
        false,
        false,
        false,
        false,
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
}
