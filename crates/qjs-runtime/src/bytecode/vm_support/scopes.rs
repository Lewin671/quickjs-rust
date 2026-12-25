//! Instantiate immutable scope descriptors into escaping positional cell leases.
//!
//! The compiler's PC map chooses active scopes after normal or abrupt control
//! flow. Cached leases retain cells only, never frame storage or name values.

use crate::binding::{
    AccessPolicy, CellReference, ScopeCursor, ScopeDescriptorRef, ScopeId, ScopeKind, ScopeLease,
    VarHolder, VariableEnvIdentity,
};
use crate::bytecode::vm::Vm;
use std::rc::Rc;

#[derive(Default)]
pub(in crate::bytecode) struct ScopeInstances {
    activation: u64,
    leases: Vec<Option<Rc<ScopeLease>>>,
    holders: Vec<Option<Rc<VarHolder>>>,
    holder_only_root: Option<Rc<ScopeLease>>,
    with_base: usize,
}

impl ScopeInstances {
    pub(in crate::bytecode) fn visit_gc_edges(&self, visitor: &mut crate::gc::GcVisitor<'_>) {
        for lease in self.leases.iter().flatten() {
            visitor.visit_scope_lease(lease);
        }
        for holder in self.holders.iter().flatten() {
            visitor.visit_var_holder(holder);
        }
        if let Some(lease) = &self.holder_only_root {
            visitor.visit_scope_lease(lease);
        }
    }

    pub(in crate::bytecode) fn defer_children(&mut self, pending: &mut Vec<crate::Value>) {
        for lease in self.leases.drain(..).flatten() {
            ScopeLease::release_into(lease, pending);
        }
        for holder in self.holders.drain(..).flatten() {
            if let Some(holder) = Rc::into_inner(holder) {
                holder.release_into(pending);
            }
        }
        if let Some(lease) = self.holder_only_root.take() {
            ScopeLease::release_into(lease, pending);
        }
    }
}

impl Vm<'_, '_> {
    /// Re-entry creates new private lexical locations even when the previous
    /// instance escaped while still in TDZ. Declaration Init does not replace
    /// a cell already captured in this same scope instance.
    #[inline(never)]
    pub(in crate::bytecode) fn update_binding_scope(&mut self, pc: usize) {
        let Some(next) = self
            .current_bytecode()
            .binding_plan
            .pc_scopes
            .get(pc)
            .copied()
        else {
            return;
        };
        let Some(previous) = self.binding_scope() else {
            return;
        };
        if previous == next {
            return;
        }
        let authority_before = self.active.authoritative_slots;
        let owner = self.clone_current_bytecode();
        let scopes = &owner.binding_plan.scopes;
        let poisoning = self.runtime.binding_debug.poisoning();
        let can_release_inner =
            !poisoning && !self.runtime.binding_debug.forcing() && !owner.has_dynamic_scope_tree();
        if poisoning || can_release_inner {
            let mut exited = Some(previous);
            while let Some(id) = exited {
                let mut target = Some(next);
                let mut still_active = false;
                while let Some(active) = target {
                    if active == id {
                        still_active = true;
                        break;
                    }
                    target = scopes[active.0].parent;
                }
                if still_active {
                    break;
                }
                if matches!(
                    scopes[id.0].kind,
                    ScopeKind::Block | ScopeKind::Catch | ScopeKind::Loop | ScopeKind::ClassName
                ) {
                    for binding in &scopes[id.0].declarations {
                        let slot = owner.binding_plan.bindings[binding.0].slot.0;
                        if owner.locals[slot].from_env || owner.locals[slot].compiler_temporary {
                            continue;
                        }
                        if !poisoning && self.local_upvalue_cell(slot).is_none() {
                            continue;
                        }
                        if poisoning {
                            // A released private slot has no observer. Escaped
                            // cells and leases retain their own storage untouched.
                            self.set_local(slot, crate::Value::number(f64::NAN));
                        }
                        self.clear_local_slot(slot);
                        if let Some(cold) = self.cold_opt_mut()
                            && let Some(route) = cold.local_upvalues.get_mut(slot)
                        {
                            *route = None;
                        }
                        if slot < u128::BITS as usize {
                            self.active.authoritative_slots |= 1_u128 << slot;
                        }
                    }
                    if let Some(cold) = self.cold()
                        && let Some(instances) = cold.scope_instances.borrow_mut().as_mut()
                    {
                        if let Some(lease) = instances.leases.get_mut(id.0) {
                            *lease = None;
                        }
                        if let Some(holder) = instances.holders.get_mut(id.0) {
                            *holder = None;
                        }
                    }
                }
                exited = scopes[id.0].parent;
            }
        }
        let mut current = Some(next);
        while let Some(id) = current {
            let mut old = Some(previous);
            let mut common = false;
            while let Some(prior) = old {
                if prior == id {
                    common = true;
                    break;
                }
                old = scopes[prior.0].parent;
            }
            if common {
                break;
            }
            current = scopes[id.0].parent;
            if !matches!(
                scopes[id.0].kind,
                ScopeKind::Block | ScopeKind::Catch | ScopeKind::Loop | ScopeKind::ClassName
            ) {
                continue;
            }
            for binding in &scopes[id.0].declarations {
                let meta = &owner.binding_plan.bindings[binding.0];
                let slot = meta.slot.0;
                if owner.locals[slot].from_env || owner.locals[slot].compiler_temporary {
                    continue;
                }
                self.clear_local_slot(slot);
                if let Some(cold) = self.cold_opt_mut()
                    && let Some(route) = cold.local_upvalues.get_mut(slot)
                {
                    *route = None;
                }
                if slot < u128::BITS as usize {
                    self.active.authoritative_slots |= 1_u128 << slot;
                }
            }
        }
        self.recompute_fast_local_masks();
        let keep_binding_scope = if can_release_inner {
            let has_unexpected_live_cell = self.cold().is_some_and(|cold| {
                cold.local_upvalues.iter().enumerate().any(|(slot, route)| {
                    route.is_some()
                        && owner.binding_plan.cell_slots.binary_search(&slot).is_err()
                        && (owner.locals[slot].compiler_temporary
                            || !owner.locals[slot].name.starts_with("\0class_"))
                        && !owner
                            .binding_plan
                            .realm_lexical_slots
                            .get(slot)
                            .copied()
                            .unwrap_or(false)
                        && !(owner.global_scope && owner.locals[slot].hoisted)
                })
            });
            let mut active_inner = has_unexpected_live_cell;
            let mut scan = (!active_inner).then_some(next);
            while let Some(id) = scan {
                if matches!(
                    scopes[id.0].kind,
                    ScopeKind::Block | ScopeKind::Catch | ScopeKind::Loop | ScopeKind::ClassName
                ) {
                    let has_live_route = scopes[id.0].declarations.iter().any(|binding| {
                        let slot = owner.binding_plan.bindings[binding.0].slot.0;
                        !owner.locals[slot].from_env
                            && !owner.locals[slot].compiler_temporary
                            && self.local_upvalue_cell(slot).is_some()
                    });
                    let has_live_instance = self.cold().is_some_and(|cold| {
                        cold.scope_instances.borrow().as_ref().is_some_and(|inst| {
                            inst.leases.get(id.0).is_some_and(Option::is_some)
                                || inst.holders.get(id.0).is_some_and(Option::is_some)
                        })
                    });
                    if has_live_route || has_live_instance {
                        active_inner = true;
                        break;
                    }
                }
                scan = scopes[id.0].parent;
            }
            active_inner
        } else {
            true
        };
        if keep_binding_scope {
            self.set_binding_scope(Some(next));
            self.active.slow_flags |= crate::bytecode::vm::SLOW_SCOPES;
        } else {
            self.set_binding_scope(None);
            self.active.slow_flags &= !crate::bytecode::vm::SLOW_SCOPES;
        }
        if self.active.authoritative_slots != authority_before {
            self.active.slow_flags |= crate::bytecode::vm::SLOW_AUTHORITY;
        }
        #[cfg(debug_assertions)]
        {
            self.active.authority_changed_in_segment = true;
        }
        if keep_binding_scope {
            self.force_binding_exposure(next);
        }
        self.verify_binding_authority();
    }

    pub(in crate::bytecode) fn read_global_binding(
        &mut self,
        name: &str,
    ) -> Result<Option<crate::Value>, crate::RuntimeError> {
        if let Some(cell) = self.realm_binding_cell(name) {
            if cell.metadata().kind == crate::binding::BindingKind::Lexical {
                return cell.read().map(Some);
            }
            if let Some(value) = cell.value_if_initialized() {
                return Ok(Some(value));
            }
        }
        let Some(base) = self.realm().global_this() else {
            return Ok(None);
        };
        if name == "this" {
            return Ok(Some(base));
        }
        self.with_context(|env| {
            if !crate::property::has_property(base.clone(), env, name)? {
                return Ok(None);
            }
            crate::property_value(base, name, env).map(Some)
        })
    }

    /// PutValue on a reference bound to the selected global environment
    /// ([`crate::binding::set_bound_global`]).
    pub(in crate::bytecode) fn store_global_binding(
        &mut self,
        name: &str,
        value: crate::Value,
        strict: bool,
    ) -> Result<(), crate::RuntimeError> {
        self.with_context(|env| crate::binding::set_bound_global(name, value, strict, env))
    }

    pub(in crate::bytecode) fn resolve_scope_binding(
        &mut self,
        name: &str,
        strict: bool,
    ) -> Result<Option<crate::binding::ResolvedReference>, crate::RuntimeError> {
        let Some(cursor) = self.prepare_scope_cursor() else {
            return Ok(None);
        };
        let reference = self.with_context(|env| cursor.resolve(name, strict, env))?;
        if !matches!(reference, crate::binding::ResolvedReference::Unresolvable) {
            return Ok(Some(reference));
        }
        // A retained dynamic/self-name scope may not contain the statically
        // captured enclosing scope. Its positional cell still precedes globals.
        if let Some(binding) = self.received_binding_reference(name) {
            return Ok(Some(crate::binding::ResolvedReference::Cell { binding }));
        }
        if !self.has_global_binding_root()
            && let Some(cell) = self.module_import_cell(name)
        {
            return Ok(Some(crate::binding::ResolvedReference::Cell {
                binding: CellReference {
                    cell,
                    access: AccessPolicy::Import,
                },
            }));
        }
        let reference =
            self.with_context(|env| crate::binding::GlobalReference::select(name, strict, env))?;
        Ok(reference
            .is_bound()
            .then_some(crate::binding::ResolvedReference::Global(reference)))
    }

    /// Static captures are a fallback after live lexical crossing, before the
    /// realm. Their declaration need not have required an escaping scope lease.
    fn received_binding_reference(&self, name: &str) -> Option<CellReference> {
        let slot = *self
            .current_bytecode()
            .received_upvalue_slots()
            .iter()
            .find(|&&slot| {
                self.current_bytecode()
                    .binding_meta(slot)
                    .is_some_and(|meta| meta.name == name)
            })?;
        let cell = self.local_upvalue_cell(slot)?.clone();
        // Object-record cells are cache routes, not lexical declarations.
        // Delete/accessor redefinition invalidates them; current global
        // selection must then decide presence and run Get, including on resume.
        if cell.object_route_is_invalidated() {
            return None;
        }
        let access = if self
            .module_import_cell(name)
            .is_some_and(|import| import.ptr_eq(&cell))
        {
            AccessPolicy::Import
        } else {
            AccessPolicy::Mutable
        };
        Some(CellReference { cell, access })
    }

    pub(in crate::bytecode) fn select_binding_reference(
        &mut self,
        name: &str,
        strict: bool,
        scope: ScopeId,
    ) -> Result<crate::binding::ResolvedReference, crate::RuntimeError> {
        let cursor = self.prepare_scope_cursor_at(scope);
        if let Some(cursor) = cursor {
            let reference = self.with_context(|env| cursor.resolve(name, strict, env))?;
            if !matches!(reference, crate::binding::ResolvedReference::Unresolvable) {
                return Ok(reference);
            }
        }
        if let Some(binding) = self.received_binding_reference(name) {
            return Ok(crate::binding::ResolvedReference::Cell { binding });
        }
        self.with_context(|services| {
            if !services.has_global_binding_root()
                && let Some(cell) = services.module_import_cell(name)
            {
                return Ok(crate::binding::ResolvedReference::Cell {
                    binding: CellReference {
                        cell,
                        access: AccessPolicy::Import,
                    },
                });
            }
            Ok(crate::binding::ResolvedReference::Global(
                crate::binding::GlobalReference::select(name, strict, services)?,
            ))
        })
    }

    pub(in crate::bytecode) fn read_scope_binding(
        &mut self,
        reference: &crate::binding::ResolvedReference,
    ) -> Result<crate::Value, crate::RuntimeError> {
        self.with_context(|env| reference.read(env))
    }

    pub(in crate::bytecode) fn assign_scope_binding(
        &mut self,
        reference: &crate::binding::ResolvedReference,
        value: crate::Value,
        strict: bool,
    ) -> Result<(), crate::RuntimeError> {
        self.with_context(|env| reference.assign(value, strict, env))
    }

    pub(in crate::bytecode) fn prepare_scope_cursor(&mut self) -> Option<ScopeCursor> {
        let id = self
            .current_bytecode()
            .binding_plan
            .pc_scopes
            .get(self.ip().saturating_sub(1))
            .copied()
            .unwrap_or(ScopeId(0));
        self.prepare_scope_cursor_at(id)
    }

    pub(in crate::bytecode) fn prepare_scope_cursor_at(
        &mut self,
        id: ScopeId,
    ) -> Option<ScopeCursor> {
        if !self.current_bytecode().has_dynamic_scope_tree()
            && self.scope_cursor().is_none()
            && self.with_stack().is_empty()
        {
            return None;
        }

        if self.has_global_binding_root()
            && id.0 == 0
            && self.scope_cursor().is_none()
            && !self.current_bytecode().binding_plan.scopes[0]
                .declarations
                .iter()
                .any(|id| {
                    let meta = &self.current_bytecode().binding_plan.bindings[id.0];
                    meta.kind == crate::binding::BindingKind::Lexical
                        && !self.current_bytecode().binding_plan.realm_lexical_slots[meta.slot.0]
                })
        {
            return None;
        }
        let top = self.top_index();
        // Fast O(1) path for immutable activation scopes (`ScopeId(0)` and
        // `ScopeKind::FunctionBody`): once cached, their declarations are
        // already promoted and their cells are never replaced mid-activation
        // (neither `FreshIterationScope` nor `update_binding_scope` touches
        // them).
        {
            let current = self.current_bytecode();
            let descriptor = &current.binding_plan.scopes[id.0];
            if !current.is_direct_eval_code()
                && (id.0 == 0 || descriptor.kind == ScopeKind::FunctionBody)
                && descriptor.kind != ScopeKind::With
                && let Some(cold) = self.runtime.active_storage.frame_cold(top)
                && let Some(instances) = cold.scope_instances.borrow().as_deref()
                && let Some(head) = instances.leases.get(id.0).and_then(Option::as_ref)
            {
                let variable_id = descriptor.variable_target;
                let variable = if variable_id == id {
                    Some(head.clone())
                } else if descriptor.parent == Some(variable_id) {
                    head.parent.clone()
                } else {
                    None
                };
                if let Some(variable) = variable {
                    #[cfg(debug_assertions)]
                    {
                        let storage = &self.runtime.active_storage;
                        let header = &storage.frames[top];
                        let base = header.base as usize;
                        let prefix =
                            &storage.registers[base - crate::bytecode::frame_bank::PREFIX..base];
                        debug_assert!(self.debug_scope_lease_cells_match(
                            current,
                            descriptor,
                            head,
                            prefix,
                            header.flags,
                            Some(cold),
                        ));
                    }
                    return Some(ScopeCursor {
                        head: head.clone(),
                        variable,
                    });
                }
            }
        }
        // Promote before borrowing lease storage. The lease owns only cells;
        // no pointer into the declaring frame can escape.
        let owner = self.clone_current_bytecode();
        let mut scope = Some(id);
        while let Some(scope_id) = scope {
            let descriptor = &owner.binding_plan.scopes[scope_id.0];
            let immutable_cached = (scope_id.0 == 0 || descriptor.kind == ScopeKind::FunctionBody)
                && descriptor.kind != ScopeKind::With
                && self
                    .runtime
                    .active_storage
                    .frame_cold(top)
                    .is_some_and(|cold| {
                        cold.scope_instances
                            .borrow()
                            .as_deref()
                            .and_then(|inst| inst.leases.get(scope_id.0))
                            .is_some_and(Option::is_some)
                    });
            if immutable_cached {
                scope = descriptor.parent;
                continue;
            }
            let mut decl_idx = 0;
            while decl_idx < descriptor.declarations.len() {
                let missing_slot = {
                    let storage = &self.runtime.active_storage;
                    let header = &storage.frames[top];
                    let flags = header.flags;
                    let base = header.base as usize;
                    let prefix =
                        &storage.registers[base - crate::bytecode::frame_bank::PREFIX..base];
                    let cold = storage
                        .aux_ref(header.aux_idx())
                        .and_then(|a| a.cold.as_deref());
                    let mut found = None;
                    while decl_idx < descriptor.declarations.len() {
                        let meta =
                            &owner.binding_plan.bindings[descriptor.declarations[decl_idx].0];
                        decl_idx += 1;
                        if crate::bytecode::vm::frame_access::resolve_local_upvalue_cell(
                            prefix,
                            flags,
                            cold,
                            &owner,
                            meta.slot.0,
                        )
                        .is_none()
                            && !(descriptor.kind == ScopeKind::Eval
                                && matches!(
                                    meta.kind,
                                    crate::binding::BindingKind::Var
                                        | crate::binding::BindingKind::Function
                                ))
                        {
                            found = Some(meta.slot.0);
                            break;
                        }
                    }
                    found
                };
                if let Some(slot) = missing_slot {
                    self.ensure_upvalue_for_parent_slot(slot);
                }
            }
            scope = descriptor.parent;
        }
        let has_instances = self
            .runtime
            .active_storage
            .frame_cold(top)
            .is_some_and(|cold| cold.scope_instances.borrow().is_some());
        if !has_instances {
            let activation_id = self.env_mut().variable_identity().activation;
            let cold = self.cold_mut();
            let mut storage = cold.scope_instances.borrow_mut();
            if storage.is_none() {
                *storage = Some(Box::new(ScopeInstances {
                    activation: activation_id,
                    ..ScopeInstances::default()
                }));
            }
        }
        let mut storage = self
            .runtime
            .active_storage
            .frame_cold(top)
            .expect("cold frame")
            .scope_instances
            .borrow_mut();
        let instances = storage.as_mut().expect("initialized scope instances");
        let mut current = Some(id);
        let mut with_depth = 0;
        while let Some(scope) = current {
            let descriptor = &owner.binding_plan.scopes[scope.0];
            with_depth += usize::from(descriptor.kind == ScopeKind::With);
            current = descriptor.parent;
        }
        instances.with_base = self.with_stack().len().saturating_sub(with_depth);
        let head = self.instantiate_scope(&owner, id, instances);
        let variable_id = owner.binding_plan.scopes[id.0].variable_target;
        let variable = if owner.is_direct_eval_code() {
            self.scope_cursor()
                .map(|cursor| cursor.variable.clone())
                .unwrap_or_else(|| {
                    if variable_id == id {
                        head.clone()
                    } else {
                        self.instantiate_scope(&owner, variable_id, instances)
                    }
                })
        } else if variable_id == id {
            head.clone()
        } else if owner.binding_plan.scopes[id.0].parent == Some(variable_id) {
            head.parent
                .clone()
                .unwrap_or_else(|| self.instantiate_scope(&owner, variable_id, instances))
        } else {
            self.instantiate_scope(&owner, variable_id, instances)
        };
        Some(ScopeCursor { head, variable })
    }

    /// Returns `true` when `child` (and all of its descendants) can never be
    /// shadowed or invalidated by a non-strict direct `eval` executing in
    /// `parent`: `child` has no dynamic scope tree, references zero free/global
    /// names, and captures exclusively `parent`'s own statically declared
    /// non-deletable locals without a separate body `VarHolder` shadowing
    /// parameters or a function-expression self-name.
    fn closure_immune_to_parent_direct_eval(
        parent: &crate::bytecode::ir::Bytecode,
        child: &crate::bytecode::ir::Bytecode,
    ) -> bool {
        if parent.global_scope
            || parent.is_direct_eval_code()
            || parent.self_name_binding().is_some()
            || !child.global_names().is_empty()
            || !parent
                .binding_plan
                .scopes
                .iter()
                .all(|s| s.kind != ScopeKind::FunctionBody || s.variable_target == ScopeId(0))
        {
            return false;
        }
        // `Local::is_received_upvalue` already distinguishes outer upvalues
        // from own parameters and hoisted `var` bindings (both of which also
        // carry `from_env == true` for compatibility entry).
        child.binding_plan.received.iter().all(|route| {
            matches!(
                *route,
                crate::bytecode::binding_captures::CaptureRoute::ParentLocal(slot)
                    if parent.locals.get(slot.0).is_some_and(|local| {
                        !local.is_received_upvalue() && !local.sloppy_global_fallback
                    })
            )
        })
    }

    /// Returns `true` when `child` (and all of its descendants) can only ever
    /// observe dynamic `var`/`function` bindings inserted into `parent`'s
    /// `ScopeId(0)` `VarHolder` by a non-strict direct `eval`, never `parent`'s
    /// static `ScopeId(0)` declarative cells. Retaining a holder-only
    /// `ScopeLease` (`cells: []`, `own_vars: Some(holder)`) avoids promoting
    /// `parent`'s static locals at closure-creation time and breaks
    /// `ScopeLease -> BindingCell -> Function -> ScopeCursor -> ScopeLease`
    /// reference cycles when `parent` returns.
    fn closure_needs_only_parent_var_holder(
        &self,
        parent: &crate::bytecode::ir::Bytecode,
        child: &crate::bytecode::ir::Bytecode,
    ) -> bool {
        if parent.global_scope
            || parent.is_direct_eval_code()
            || parent.self_name_binding().is_some()
            || parent.is_strict()
            || !parent.contains_direct_eval()
            || self.scope_cursor().is_some()
            || !self.with_stack().is_empty()
            || child.has_dynamic_scope_tree()
        {
            return false;
        }
        let is_top_fn_scope = |id: ScopeId| -> bool {
            if id == ScopeId(0) {
                return true;
            }
            parent.binding_plan.scopes.get(id.0).is_some_and(|sc| {
                sc.kind == ScopeKind::FunctionBody
                    && sc.parent == Some(ScopeId(0))
                    && sc.variable_target == ScopeId(0)
            })
        };
        let active_scope = parent
            .binding_plan
            .pc_scopes
            .get(self.ip().saturating_sub(1))
            .copied()
            .unwrap_or(ScopeId(0));
        if !is_top_fn_scope(active_scope)
            || self.binding_scope().is_some_and(|s| !is_top_fn_scope(s))
        {
            return false;
        }
        let Some(root_scope) = parent.binding_plan.scopes.first() else {
            return false;
        };
        if root_scope.variable_target != ScopeId(0)
            || root_scope.kind == ScopeKind::With
            || !parent
                .binding_plan
                .scopes
                .iter()
                .all(|s| s.kind != ScopeKind::FunctionBody || s.variable_target == ScopeId(0))
        {
            return false;
        }
        if !child.binding_plan.received.iter().all(|route| {
            matches!(
                *route,
                crate::bytecode::binding_captures::CaptureRoute::ParentLocal(slot)
                    if parent.locals.get(slot.0).is_some_and(|local| {
                        !local.is_received_upvalue() && !local.sloppy_global_fallback
                    })
            )
        }) {
            return false;
        }
        let active_lookup = (active_scope != ScopeId(0))
            .then(|| &parent.binding_plan.scopes[active_scope.0].lookup);
        let bound_lookup = self
            .binding_scope()
            .filter(|&s| s != ScopeId(0) && s != active_scope)
            .map(|s| &parent.binding_plan.scopes[s.0].lookup);
        child.global_names().iter().all(|name| {
            let n = name.as_str();
            n != "arguments"
                && !root_scope.lookup.contains_key(n)
                && !active_lookup.is_some_and(|m| m.contains_key(n))
                && !bound_lookup.is_some_and(|m| m.contains_key(n))
        })
    }

    fn prepare_holder_only_root_cursor(&mut self) -> Option<ScopeCursor> {
        let top = self.top_index();
        if let Some(cold) = self.runtime.active_storage.frame_cold(top)
            && let Some(instances) = cold.scope_instances.borrow().as_deref()
            && let Some(lease) = instances.holder_only_root.as_ref()
        {
            return Some(ScopeCursor {
                head: lease.clone(),
                variable: lease.clone(),
            });
        }
        let has_instances = self
            .runtime
            .active_storage
            .frame_cold(top)
            .is_some_and(|cold| cold.scope_instances.borrow().is_some());
        if !has_instances {
            let activation_id = self.env_mut().variable_identity().activation;
            let cold = self.cold_mut();
            let mut storage = cold.scope_instances.borrow_mut();
            if storage.is_none() {
                *storage = Some(Box::new(ScopeInstances {
                    activation: activation_id,
                    ..ScopeInstances::default()
                }));
            }
        }
        let owner_scopes = self.current_bytecode().binding_plan.scopes.clone();
        let can_suspend = self.current_bytecode().can_suspend();
        let domain = self.realm().atoms().clone();
        let mut storage = self
            .runtime
            .active_storage
            .frame_cold(top)
            .expect("cold frame")
            .scope_instances
            .borrow_mut();
        let instances = storage.as_mut().expect("initialized scope instances");
        if let Some(lease) = instances.holder_only_root.as_ref() {
            return Some(ScopeCursor {
                head: lease.clone(),
                variable: lease.clone(),
            });
        }
        if instances.holders.is_empty() {
            instances.holders.push(None);
        }
        let holder = instances.holders[0]
            .get_or_insert_with(|| {
                Rc::new(VarHolder::new(
                    VariableEnvIdentity {
                        activation: instances.activation,
                        boundary: ScopeId(0),
                    },
                    domain,
                    can_suspend,
                ))
            })
            .clone();
        crate::diagnostics::count!(scope_lease_allocations);
        let lease = Rc::new(ScopeLease {
            descriptor: ScopeDescriptorRef {
                owner: owner_scopes,
                id: ScopeId(0),
            },
            parent: None,
            cells: Box::new([]),
            object: None,
            own_vars: Some(holder),
        });
        instances.holder_only_root = Some(lease.clone());
        Some(ScopeCursor {
            head: lease.clone(),
            variable: lease,
        })
    }

    pub(in crate::bytecode) fn closure_scope_cursor(
        &mut self,
        child: &crate::bytecode::ir::Bytecode,
    ) -> Option<ScopeCursor> {
        let current = self.current_bytecode();
        if child.has_dynamic_scope_tree()
            || self.scope_cursor().is_some_and(|cursor| {
                cursor.needs_crossing_lookup(|name| child.references_free_name_tree(name))
            })
            || !self.with_stack().is_empty()
        {
            return self.prepare_scope_cursor();
        }
        if !current.global_scope && !current.is_strict() && current.contains_direct_eval() {
            if Self::closure_immune_to_parent_direct_eval(current, child) {
                return None;
            }
            if self.closure_needs_only_parent_var_holder(current, child) {
                return self.prepare_holder_only_root_cursor();
            }
            return self.prepare_scope_cursor();
        }
        None
    }

    #[cfg(debug_assertions)]
    fn debug_scope_lease_cells_match(
        &self,
        bytecode: &crate::bytecode::ir::Bytecode,
        descriptor: &crate::binding::ScopeDescriptor,
        lease: &ScopeLease,
        prefix: &[crate::Value],
        flags: u32,
        cold: Option<&crate::bytecode::vm::frame_access::ColdFrame>,
    ) -> bool {
        lease
            .cells
            .iter()
            .zip(&descriptor.declarations)
            .all(|(binding, id)| {
                let meta = &bytecode.binding_plan.bindings[id.0];
                if descriptor.kind == ScopeKind::Eval
                    && matches!(
                        meta.kind,
                        crate::binding::BindingKind::Var | crate::binding::BindingKind::Function
                    )
                {
                    return true;
                }
                crate::bytecode::vm::frame_access::resolve_local_upvalue_cell(
                    prefix,
                    flags,
                    cold,
                    bytecode,
                    meta.slot.0,
                )
                .cloned()
                .or_else(|| {
                    (meta.name == "this")
                        .then(|| self.derived_this_cell())
                        .flatten()
                })
                .is_some_and(|cell| cell.ptr_eq(&binding.cell))
            })
    }

    fn instantiate_scope(
        &self,
        bytecode: &crate::bytecode::ir::Bytecode,
        id: ScopeId,
        instances: &mut ScopeInstances,
    ) -> Rc<ScopeLease> {
        let descriptor = &bytecode.binding_plan.scopes[id.0];
        if id.0 == 0
            && let Some(root) = self.entry_scope()
        {
            return root.clone();
        }
        let parent = descriptor
            .parent
            .map(|id| self.instantiate_scope(bytecode, id, instances))
            .or_else(|| self.scope_cursor().map(|cursor| cursor.head.clone()));
        let top = self.top_index();
        let storage = &self.runtime.active_storage;
        let header = &storage.frames[top];
        let base = header.base as usize;
        let prefix = &storage.registers[base - crate::bytecode::frame_bank::PREFIX..base];
        let cold = storage.frame_cold(top);
        if let Some(lease) = instances.leases.get(id.0).and_then(Option::as_ref) {
            let same_parent = match (&lease.parent, &parent) {
                (None, None) => true,
                (Some(a), Some(b)) => Rc::ptr_eq(a, b),
                _ => false,
            };
            if same_parent && descriptor.kind != ScopeKind::With {
                if id.0 == 0 || descriptor.kind == ScopeKind::FunctionBody {
                    #[cfg(debug_assertions)]
                    debug_assert!(self.debug_scope_lease_cells_match(
                        bytecode,
                        descriptor,
                        lease,
                        prefix,
                        header.flags,
                        cold,
                    ));
                    return lease.clone();
                }
                if lease
                    .cells
                    .iter()
                    .zip(&descriptor.declarations)
                    .all(|(binding, id)| {
                        let slot = bytecode.binding_plan.bindings[id.0].slot.0;
                        crate::bytecode::vm::frame_access::resolve_local_upvalue_cell(
                            prefix,
                            header.flags,
                            cold,
                            bytecode,
                            slot,
                        )
                        .is_some_and(|cell| cell.ptr_eq(&binding.cell))
                    })
                {
                    return lease.clone();
                }
            }
        }
        let cells: Box<[_]> = descriptor
            .declarations
            .iter()
            .map(|id| {
                let meta = &bytecode.binding_plan.bindings[id.0];
                let cell = crate::bytecode::vm::frame_access::resolve_local_upvalue_cell(
                    prefix,
                    header.flags,
                    cold,
                    bytecode,
                    meta.slot.0,
                )
                .cloned()
                .or_else(|| {
                    (meta.name == "this")
                        .then(|| self.derived_this_cell())
                        .flatten()
                })
                .unwrap_or_else(|| {
                    if descriptor.kind == ScopeKind::Eval
                        && matches!(
                            meta.kind,
                            crate::binding::BindingKind::Var
                                | crate::binding::BindingKind::Function
                        )
                    {
                        crate::binding::BindingCell::with_metadata(
                            bytecode
                                .binding_meta(meta.slot.0)
                                .expect("binding metadata"),
                            None,
                        )
                    } else {
                        panic!(
                            "exposure missing cell: {} slot {} pc {} scope {}",
                            meta.name,
                            meta.slot.0,
                            self.ip(),
                            id.0
                        )
                    }
                });
                let access = if self
                    .module_import_cell(&meta.name)
                    .is_some_and(|import| import.ptr_eq(&cell))
                {
                    AccessPolicy::Import
                } else {
                    AccessPolicy::Mutable
                };
                CellReference { cell, access }
            })
            .collect();
        let own_vars = (descriptor.variable_target == id
            && !self.has_global_binding_root()
            && bytecode.contains_direct_eval())
        .then(|| {
            if instances.holders.len() <= id.0 {
                instances.holders.resize_with(id.0 + 1, || None);
            }
            instances.holders[id.0]
                .get_or_insert_with(|| {
                    Rc::new(VarHolder::new(
                        VariableEnvIdentity {
                            activation: instances.activation,
                            boundary: id,
                        },
                        self.realm().atoms().clone(),
                        bytecode.can_suspend(),
                    ))
                })
                .clone()
        });
        let object = (descriptor.kind == ScopeKind::With).then(|| {
            let mut current = Some(id);
            let mut depth = 0;
            while let Some(id) = current {
                let scope = &bytecode.binding_plan.scopes[id.0];
                depth += usize::from(scope.kind == ScopeKind::With);
                current = scope.parent;
            }
            // Captured with objects live in the parent lease. While the old
            // driver still passes its retained vector, its own with regions
            // occupy the tail; select the current region by lexical depth.
            self.with_stack()
                .get(instances.with_base + depth - 1)
                .cloned()
                .expect("active with region")
        });
        crate::diagnostics::count!(scope_lease_allocations);
        let lease = Rc::new(ScopeLease {
            descriptor: ScopeDescriptorRef {
                owner: bytecode.binding_plan.scopes.clone(),
                id,
            },
            parent,
            cells,
            object,
            own_vars,
        });
        if instances.leases.len() <= id.0 {
            instances.leases.resize_with(id.0 + 1, || None);
        }
        instances.leases[id.0] = Some(lease.clone());
        lease
    }
}
