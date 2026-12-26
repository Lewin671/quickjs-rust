//! Identifier-reference evaluation intervals in the existing instruction stream.
//! Sites capture their lexical scope before RHS lowering can enter another scope.
//! The plan owns no values; bank entries exist only while an evaluation is live.
//! Runtime elision of those intervals is decided in `reference_admission`.
use crate::binding::{BindingKind, ScopeId, ScopeKind};
use crate::bytecode::ir::{Bytecode, Op};

#[derive(Clone, Copy, Debug)]
pub(in crate::bytecode) struct ReferenceId(pub(in crate::bytecode) usize);

#[derive(Clone, Debug)]
pub(in crate::bytecode) struct ReferenceDraft {
    pub(in crate::bytecode) name: String,
    pub(in crate::bytecode) start: usize,
    pub(in crate::bytecode) scope: ScopeId,
    pub(in crate::bytecode) strict: bool,
    pub(in crate::bytecode) read: Option<usize>,
    pub(in crate::bytecode) store: Option<usize>,
    pub(in crate::bytecode) end: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::bytecode) enum ReferenceTarget {
    Received,
    Parameter,
    EvalVariable,
    Name,
    With,
}

#[derive(Clone, Debug)]
pub(in crate::bytecode) struct ReferenceSite {
    pub(in crate::bytecode) name: String,
    pub(in crate::bytecode) start: usize,
    pub(in crate::bytecode) scope: ScopeId,
    pub(in crate::bytecode) strict: bool,
    pub(in crate::bytecode) target: ReferenceTarget,
    pub(in crate::bytecode) lifetime: usize,
    pub(in crate::bytecode) append: bool,
    /// A global Name site with no read at its own start. Only such a site
    /// can observe its start resolvability later: a site that reads at its
    /// start throws there when unresolvable, before any RHS effect.
    pub(in crate::bytecode) checked: bool,
}

#[derive(Clone, Debug)]
pub(in crate::bytecode) struct ReferenceLifetime {
    pub(in crate::bytecode) bank: usize,
    pub(in crate::bytecode) start: usize,
    pub(in crate::bytecode) end: usize,
    pub(in crate::bytecode) temporary: Option<usize>,
}

#[derive(Clone, Debug, Default)]
pub(in crate::bytecode) struct ReferenceEvent {
    /// The original operation, after its explicit boundary. Admission/store
    /// routing uses this PC; the checkpoint carries this event's index.
    pub(in crate::bytecode) pc: usize,
    pub(in crate::bytecode) starts: Vec<usize>,
    pub(in crate::bytecode) read: Option<usize>,
    pub(in crate::bytecode) store: Option<usize>,
}

#[derive(Debug, Default)]
pub(in crate::bytecode) struct ReferencePlan {
    pub(in crate::bytecode) sites: Vec<ReferenceSite>,
    pub(in crate::bytecode) lifetimes: Vec<ReferenceLifetime>,
    pub(in crate::bytecode) explicit: Vec<Option<usize>>,
    pub(in crate::bytecode) events: Vec<ReferenceEvent>,
    pub(in crate::bytecode) sloppy_eval: bool,
    pub(in crate::bytecode) global_code: bool,
    /// Any with, eval-variable or parameter site, or explicit with reference:
    /// these always select through the VM's dynamic resolver.
    pub(in crate::bytecode) dynamic: bool,
    /// Whether any site is `checked`.
    pub(in crate::bytecode) has_checked: bool,
    /// Statically proven `!has_scope_cursor && !sloppy_eval` (no enclosing or
    /// inner dynamic scope can attach a `ScopeCursor`).
    pub(in crate::bytecode) static_simple_context: bool,
    /// Lock-free `Cell` mirrors of `AdmissionCache` for import-free realms
    /// (`fast_flags`: bit 0 = `all_bound`, bit 1 = `skip`). Keyed by monotonic
    /// `RealmState::uid()` so dropped/recreated realms never alias.
    pub(in crate::bytecode) fast_realm_uid: std::cell::Cell<u64>,
    pub(in crate::bytecode) fast_realm_gen: std::cell::Cell<u64>,
    pub(in crate::bytecode) fast_layout_id: std::cell::Cell<u64>,
    pub(in crate::bytecode) fast_flags: std::cell::Cell<u8>,
    /// Structural admission proofs (`reference_admission`); never values.
    pub(in crate::bytecode) admission:
        std::cell::RefCell<Option<crate::bytecode::reference_admission::AdmissionCache>>,
}

impl Clone for ReferencePlan {
    fn clone(&self) -> Self {
        Self {
            sites: self.sites.clone(),
            lifetimes: self.lifetimes.clone(),
            explicit: self.explicit.clone(),
            events: self.events.clone(),
            sloppy_eval: self.sloppy_eval,
            global_code: self.global_code,
            dynamic: self.dynamic,
            has_checked: self.has_checked,
            static_simple_context: self.static_simple_context,
            fast_realm_uid: std::cell::Cell::new(0),
            fast_realm_gen: std::cell::Cell::new(0),
            fast_layout_id: std::cell::Cell::new(0),
            fast_flags: std::cell::Cell::new(0),
            admission: std::cell::RefCell::new(None),
        }
    }
}

impl ReferencePlan {
    pub(in crate::bytecode) fn compile(
        bytecode: &Bytecode,
        code: &[Op],
        drafts: Vec<ReferenceDraft>,
        enclosing_dynamic_scope: bool,
    ) -> Self {
        let sloppy_eval = code.iter().any(|op| {
            matches!(
                op,
                Op::CallDirectEval {
                    is_strict: false,
                    ..
                } | Op::CallDirectEvalSpread {
                    is_strict: false,
                    ..
                }
            )
        });
        let static_simple_context =
            !enclosing_dynamic_scope && !bytecode.binding_plan.dynamic_scope_tree && !sloppy_eval;
        let mut plan = Self {
            sloppy_eval,
            global_code: bytecode.global_scope,
            static_simple_context,
            ..Self::default()
        };
        let mut events: Vec<ReferenceEvent> = Vec::new();
        fn event_at(events: &mut Vec<ReferenceEvent>, pc: usize) -> &mut ReferenceEvent {
            match events.binary_search_by_key(&pc, |event| event.pc) {
                Ok(idx) => &mut events[idx],
                Err(idx) => {
                    events.insert(
                        idx,
                        ReferenceEvent {
                            pc,
                            ..ReferenceEvent::default()
                        },
                    );
                    &mut events[idx]
                }
            }
        }
        for draft in drafts {
            let store = draft.store.expect("finished reference site");
            let Some(target) = target_kind(bytecode, code, &draft, store) else {
                continue;
            };
            // A global Name site that reads the exact same name at its own
            // start (either compound/update `draft.read == Some(draft.start)`,
            // an immediate `Op::LoadGlobal(name)` on the RHS, or a top-level
            // hoisted `var` `Op::LoadLocal(slot)` of the same name such as
            // `x = x & i`) throws ReferenceError at `draft.start` before any
            // RHS effect when unresolvable, so it never needs a start check.
            let reads_same_at_start = draft.read == Some(draft.start)
                || matches!(code.get(draft.start), Some(Op::LoadGlobal(n)) if n == &draft.name)
                || (static_simple_context
                    && bytecode.global_scope
                    && matches!(
                        code.get(draft.start),
                        Some(Op::LoadLocal(slot))
                            if bytecode.locals.get(*slot).is_some_and(|l| {
                                l.hoisted
                                    && !l.parameter
                                    && !l.compiler_temporary
                                    && l.name == draft.name
                            })
                    ));
            let checked = target == ReferenceTarget::Name && !reads_same_at_start;
            // When `simple_context` is statically true (top-level Script/Module
            // or a function with no enclosing or inner `with`/direct `eval`),
            // every `Received` site and every unchecked `Name` site is always
            // `start_elidable` and needs no runtime `BindingBoundary`.
            if (static_simple_context || bytecode.global_scope)
                && target == ReferenceTarget::Name
                && !checked
            {
                continue;
            }
            if static_simple_context && target == ReferenceTarget::Received {
                continue;
            }
            let index = plan.sites.len();
            let lifetime = plan.lifetimes.len();
            plan.lifetimes.push(ReferenceLifetime {
                bank: bytecode.locals.len() + index,
                start: draft.start,
                end: draft.end,
                temporary: None,
            });
            let append = matches!(
                code[store],
                Op::AppendStringLiteralLocal { .. } | Op::AppendStringLiteralGlobal(_)
            );
            event_at(&mut events, draft.start).starts.push(index);
            if let Some(read) = draft.read {
                event_at(&mut events, read).read = Some(index);
            }
            event_at(&mut events, store).store = Some(index);
            plan.sites.push(ReferenceSite {
                name: draft.name,
                start: draft.start,
                scope: draft.scope,
                strict: draft.strict,
                target,
                lifetime,
                append,
                checked,
            });
        }
        let mut consumers: Vec<(Option<usize>, Option<usize>)> = Vec::new();
        for (pc, op) in code.iter().enumerate() {
            match op {
                Op::LoadResolvedIdentWith(info) => {
                    if consumers.len() <= info.object_slot {
                        consumers.resize(info.object_slot + 1, (None, None));
                    }
                    consumers[info.object_slot].0 = Some(pc);
                }
                Op::StoreResolvedIdentWith(info) => {
                    if consumers.len() <= info.object_slot {
                        consumers.resize(info.object_slot + 1, (None, None));
                    }
                    consumers[info.object_slot].1 = Some(pc);
                }
                _ => {}
            }
        }
        for (pc, op) in code.iter().enumerate() {
            let Op::ResolveIdentWith(info) = op else {
                continue;
            };
            let object_slot = info.object_slot;
            let (read, store) = consumers[object_slot];
            let end = store.or(read).expect("explicit reference has a consumer") + 1;
            if plan.explicit.len() <= object_slot {
                plan.explicit.resize(object_slot + 1, None);
            }
            let lifetime = plan.lifetimes.len();
            plan.explicit[object_slot] = Some(lifetime);
            plan.lifetimes.push(ReferenceLifetime {
                bank: object_slot,
                start: pc,
                end,
                temporary: Some(object_slot),
            });
        }
        plan.dynamic = !plan.explicit.is_empty()
            || plan.sites.iter().any(|site| {
                matches!(
                    site.target,
                    ReferenceTarget::With
                        | ReferenceTarget::EvalVariable
                        | ReferenceTarget::Parameter
                )
            });
        plan.has_checked = plan.sites.iter().any(|site| site.checked);
        plan.events = events;
        plan
    }
}

fn target_kind(
    bytecode: &Bytecode,
    code: &[Op],
    draft: &ReferenceDraft,
    store: usize,
) -> Option<ReferenceTarget> {
    let slot = match &code[store] {
        Op::StoreIdentWith(_) | Op::StoreResolvedIdentWith(_) => {
            return Some(ReferenceTarget::With);
        }
        Op::StoreLocal(slot)
        | Op::AssignLocal(slot)
        | Op::AppendStringLiteralLocal { slot, .. } => Some(*slot),
        _ => None,
    };
    let Some(slot) = slot else {
        return Some(ReferenceTarget::Name);
    };
    let local = &bytecode.locals[slot];
    if local.is_received_upvalue() {
        return Some(ReferenceTarget::Received);
    }
    if bytecode.binding_plan.scopes[0].kind == ScopeKind::Eval && local.hoisted {
        return Some(ReferenceTarget::EvalVariable);
    }
    let parameter = local.parameter || bytecode.binding_plan.arguments_slot == Some(slot);
    let body = bytecode.binding_plan.scopes[draft.scope.0]
        .variable_target
        .0
        != 0;
    if parameter && body && bytecode.contains_direct_eval() {
        return Some(ReferenceTarget::Parameter);
    }
    let kind = bytecode.binding_plan.local_bindings[slot]
        .map(|id| bytecode.binding_plan.bindings[id.0].kind);
    debug_assert!(!matches!(kind, Some(BindingKind::Received)));
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lhs_scope_is_recorded_before_rhs_enters_class_name_scope() {
        let script =
            qjs_parser::parse_script("let x=1; x=class x { [(eval('0'),'m')](){} };").unwrap();
        let bytecode = crate::bytecode::compiler::compile_script(&script).unwrap();
        let site = bytecode
            .binding_plan
            .references
            .sites
            .iter()
            .find(|site| site.name == "x");
        // An owned lexical needs no saved reference at all.
        assert!(site.is_none());
        let script = qjs_parser::parse_script("x=class x { [(eval('0'),'m')](){} };").unwrap();
        let bytecode = crate::bytecode::compiler::compile_script(&script).unwrap();
        let site = bytecode
            .binding_plan
            .references
            .sites
            .iter()
            .find(|site| site.name == "x")
            .unwrap();
        assert_eq!(site.scope, ScopeId(0));
        assert_ne!(bytecode.binding_plan.pc_scopes[site.start], site.scope);
        let lifetime = &bytecode.binding_plan.references.lifetimes[site.lifetime];
        assert!(lifetime.bank >= bytecode.locals.len());
        assert!(lifetime.end > lifetime.start);
    }
}
