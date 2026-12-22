//! Lower semantic checkpoints before code is shared or a tier map is built.
//! One transient relocation owns every PC rewrite; ordinary operations do not
//! poll scope/reference side tables. Jump and resume entries include cleanup.
use super::binding_plan::BindingPlan;
use super::ir::Op;
use std::collections::{BTreeMap, BTreeSet};

pub(super) fn lower(raw_code: &mut Vec<Op>, plan: &mut BindingPlan, num_locals: usize) {
    let len = raw_code.len();
    if len == 0 {
        return;
    }
    let needs_checkpoint = compute_needs_checkpoint(raw_code, plan);
    // All-transparent trees need only a bulk scope fill, not a relocation.
    if plan.references.events.is_empty()
        && plan.references.lifetimes.is_empty()
        && plan
            .scopes
            .iter()
            .skip(1)
            .all(|scope| transparent(scope, plan, &needs_checkpoint))
    {
        plan.pc_scopes.fill(crate::binding::ScopeId(0));
        return;
    }
    // Non-dynamic, non-captured scopes without a checkpointed descendant own no
    // cells, with object or separate variable holder; per-entry TDZ is enforced
    // directly by `Op::ClearLocal`.
    let mut canonical = Vec::with_capacity(plan.scopes.len());
    for scope in plan.scopes.iter() {
        let parent = scope
            .parent
            .filter(|_| transparent(scope, plan, &needs_checkpoint));
        canonical.push(parent.map_or(scope.id, |parent| canonical[parent.0]));
    }
    for scope in &mut plan.pc_scopes {
        *scope = canonical[scope.0];
    }
    let scopes = &plan.pc_scopes;
    let references = &plan.references;
    let mut points = BTreeSet::new();
    for pc in 1..len {
        if scopes[pc] != scopes[pc - 1] {
            points.insert(pc);
        }
    }
    points.extend(references.events.iter().map(|event| event.pc));
    let mut cleanup_points: BTreeSet<_> =
        references.lifetimes.iter().map(|life| life.end).collect();
    points.extend(cleanup_points.iter().copied());
    if points.is_empty() {
        return;
    }
    for (pc, op) in raw_code.iter().enumerate() {
        match op {
            Op::Jump(target)
            | Op::JumpIfFalse(target)
            | Op::JumpIfTrue(target)
            | Op::JumpIfNotNullish(target)
            | Op::AbruptJump(target) => {
                let crosses_scope = *target < len && scopes[pc] != scopes[*target];
                let leaves_reference = references.lifetimes.iter().any(|life| {
                    pc >= life.start
                        && pc < life.end
                        && !(*target >= life.start && *target < life.end)
                });
                if crosses_scope || leaves_reference {
                    points.insert(*target);
                }
                if leaves_reference {
                    cleanup_points.insert(*target);
                }
            }
            Op::EnterTry { catch, finally, .. } => {
                let entries = [*catch, finally.map(|finally| finally.target)];
                points.extend(entries.iter().flatten());
                cleanup_points.extend(entries.iter().flatten());
            }
            Op::Yield | Op::Await | Op::YieldDelegate { .. } => {
                points.insert(pc);
                points.insert(pc + 1);
            }
            _ => {}
        }
    }
    debug_assert!(points.iter().all(|&pc| pc <= len));
    let events: BTreeMap<_, _> = references
        .events
        .iter()
        .enumerate()
        .map(|(index, event)| (event.pc, index))
        .collect();
    let mut boundary = Vec::with_capacity(len + 1);
    let mut next = 0;
    let mut point_cursor = points.iter().copied().peekable();
    for pc in 0..=len {
        boundary.push(next);
        if point_cursor.peek() == Some(&pc) {
            point_cursor.next();
            next += 1;
        }
        if pc < len {
            next += 1;
        }
    }
    let mut code = Vec::with_capacity(next);
    let mut pc_scopes = Vec::with_capacity(next);
    let mut point_cursor = points.iter().copied().peekable();
    for (pc, mut op) in std::mem::take(raw_code).into_iter().enumerate() {
        if point_cursor.peek() == Some(&pc) {
            point_cursor.next();
            code.push(Op::BindingBoundary {
                event: events.get(&pc).copied(),
                cleanup: cleanup_points.contains(&pc),
            });
            pc_scopes.push(scopes[pc]);
        }
        relocate_op(&mut op, pc, &boundary);
        code.push(op);
        pc_scopes.push(scopes[pc]);
    }
    if points.contains(&len) {
        code.push(Op::BindingBoundary {
            event: events.get(&len).copied(),
            cleanup: cleanup_points.contains(&len),
        });
        pc_scopes.push(scopes[len - 1]);
    }
    for site in &mut plan.references.sites {
        site.start = boundary[site.start];
    }
    for life in &mut plan.references.lifetimes {
        life.start = boundary[life.start];
        life.end = boundary[life.end];
    }
    for event in &mut plan.references.events {
        event.pc = operation_pc(&boundary, event.pc);
    }
    for site in &mut plan.exposure.sites {
        site.pc = operation_pc(&boundary, site.pc);
    }
    plan.prologue_end = plan.prologue_end.map(|pc| operation_pc(&boundary, pc));
    plan.pc_scopes = pc_scopes.into_boxed_slice();
    *raw_code = code;
    plan.validate(num_locals, raw_code.len());
}

fn relocate_op(op: &mut Op, _old_pc: usize, boundary: &[usize]) {
    match op {
        Op::Jump(target)
        | Op::JumpIfFalse(target)
        | Op::JumpIfTrue(target)
        | Op::JumpIfNotNullish(target)
        | Op::AbruptJump(target) => *target = boundary[*target],
        Op::EnterTry {
            catch,
            finally,
            end,
            ..
        } => {
            *end = boundary[*end];
            *catch = catch.map(|pc| boundary[pc]);
            if let Some(finally) = finally {
                finally.target = boundary[finally.target];
            }
        }
        _ => {}
    }
}

// The next boundary begins immediately after this original operation, even
// when that next position has an inserted checkpoint. No second map is needed.
fn operation_pc(boundary: &[usize], pc: usize) -> usize {
    boundary[pc + 1] - 1
}

/// Marks every scope whose declarations require live `BindingBoundary`
/// checkpoints: bodies with `eval`/`with` (`dynamic_scope_tree`) or
/// `Op::DeleteIdent` (which resolves lexical names through `pc_scopes`), any
/// scope declaring a captured binding (`cell_slots`), and every non-empty
/// ancestor of a marked scope (so `update_binding_scope` never walks through
/// an unentered ancestor and clears its live bindings).
fn compute_needs_checkpoint(raw_code: &[Op], plan: &BindingPlan) -> Vec<bool> {
    let has_delete_ident = raw_code
        .iter()
        .any(|op| matches!(op, Op::DeleteIdent(_) | Op::DeleteIdentWith { .. }));
    let force_all_non_empty = plan.dynamic_scope_tree || has_delete_ident;
    let mut marked = vec![false; plan.scopes.len()];
    for scope in plan.scopes.iter() {
        if scope.declarations.is_empty() {
            continue;
        }
        if force_all_non_empty
            || scope.declarations.iter().any(|binding| {
                let slot = plan.bindings[binding.0].slot.0;
                plan.cell_slots.binary_search(&slot).is_ok()
            })
        {
            marked[scope.id.0] = true;
        }
    }
    // Propagate upward: any non-empty ancestor of a checkpointed scope must keep
    // its own scope boundary so entering the descendant does not re-enter the
    // ancestor in `update_binding_scope`.
    for id in (0..plan.scopes.len()).rev() {
        if !marked[id] {
            continue;
        }
        let mut parent = plan.scopes[id].parent;
        while let Some(pid) = parent {
            if !plan.scopes[pid.0].declarations.is_empty() {
                if marked[pid.0] {
                    break;
                }
                marked[pid.0] = true;
            }
            parent = plan.scopes[pid.0].parent;
        }
    }
    marked
}

fn transparent(
    scope: &crate::binding::ScopeDescriptor,
    plan: &BindingPlan,
    needs_checkpoint: &[bool],
) -> bool {
    !needs_checkpoint[scope.id.0]
        && matches!(
            scope.kind,
            crate::binding::ScopeKind::Block
                | crate::binding::ScopeKind::FunctionBody
                | crate::binding::ScopeKind::Loop
                | crate::binding::ScopeKind::Catch
                | crate::binding::ScopeKind::ClassName
        )
        && scope
            .parent
            .is_some_and(|parent| scope.variable_target == plan.scopes[parent.0].variable_target)
}
