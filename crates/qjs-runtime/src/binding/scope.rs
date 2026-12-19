//! Escaping lexical environments and own eval declaration holders.
//!
//! Leases retain immutable descriptors and positional cells, never a frame or
//! a slot pointer. An extensible variable holder owns only its declarations;
//! walking parent leases keeps later parent additions visible without forks.
//! Every holder add/delete bumps its domain's holder epoch, the key under
//! which a closure's `resolves_globally` proof lets it enter without the chain.

use super::{BindingCell, BindingMetaRef, ScopeDescriptor, ScopeId};
use crate::{RuntimeError, Value, value::name_hash::NameMap};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct VariableEnvIdentity {
    pub(crate) activation: u64,
    pub(crate) boundary: ScopeId,
}

#[derive(Clone, Debug, Default)]
pub(crate) struct ScopeDescriptors(pub(crate) Box<[ScopeDescriptor]>);
impl std::ops::Deref for ScopeDescriptors {
    type Target = [ScopeDescriptor];
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

#[derive(Clone, Debug)]
pub(crate) struct ScopeDescriptorRef {
    pub(crate) owner: Rc<ScopeDescriptors>,
    pub(crate) id: ScopeId,
}
impl std::ops::Deref for ScopeDescriptorRef {
    type Target = ScopeDescriptor;
    fn deref(&self) -> &Self::Target {
        &self.owner[self.id.0]
    }
}

pub(crate) struct VarHolder {
    pub(crate) identity: VariableEnvIdentity,
    entries: RefCell<NameMap<String, BindingCell>>,
    structure: Cell<u64>,
    /// Every structural change also bumps the domain's holder epoch.
    domain: crate::property::atom::AtomDomain,
    /// Whether the owning body can suspend (yield/await) after creating this
    /// holder, so that its code may run, and declare, while a closure over
    /// it is executing.
    suspendable: bool,
}

impl std::fmt::Debug for VarHolder {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("VarHolder")
            .field("identity", &self.identity)
            .field("entries", &self.entries)
            .field("structure", &self.structure)
            .field("suspendable", &self.suspendable)
            .finish()
    }
}

impl VarHolder {
    pub(crate) fn new(
        identity: VariableEnvIdentity,
        domain: crate::property::atom::AtomDomain,
        suspendable: bool,
    ) -> Self {
        Self {
            identity,
            entries: RefCell::default(),
            structure: Cell::new(0),
            domain,
            suspendable,
        }
    }
    /// Whether this holder binds any name `wanted` selects.
    fn binds_any(&self, wanted: impl Fn(&str) -> bool) -> bool {
        self.entries.borrow().keys().any(|name| wanted(name))
    }
    pub(crate) fn cell(&self, name: &str) -> Option<BindingCell> {
        self.entries.borrow().get(name).cloned()
    }
    pub(crate) fn contains(&self, name: &str) -> bool {
        self.entries.borrow().contains_key(name)
    }
    pub(crate) fn insert_cell(&self, name: String, cell: BindingCell) {
        self.entries.borrow_mut().insert(name, cell);
        self.changed();
    }

    pub(crate) fn declare(&self, name: &str) -> BindingCell {
        if let Some(cell) = self.cell(name) {
            return cell;
        }
        let cell = BindingCell::with_metadata(
            BindingMetaRef::dynamic(name.to_owned(), true, true),
            Some(Value::undefined()),
        );
        self.entries
            .borrow_mut()
            .insert(name.to_owned(), cell.clone());
        self.changed();
        cell
    }
    pub(crate) fn delete(&self, name: &str) -> bool {
        let mut entries = self.entries.borrow_mut();
        if entries
            .get(name)
            .is_some_and(|cell| !cell.metadata().deletable)
        {
            return false;
        }
        let removed = entries.remove(name).is_some();
        drop(entries);
        if removed {
            self.changed();
        }
        true
    }
    fn changed(&self) {
        let Some(next) = self.structure.get().checked_add(1) else {
            std::process::abort();
        };
        self.structure.set(next);
        self.domain.bump_holder_epoch();
    }
    pub(crate) fn visit_gc_edges(&self, visitor: &mut crate::gc::GcVisitor<'_>) {
        if let Ok(entries) = self.entries.try_borrow() {
            for cell in entries.values() {
                visitor.visit_binding_cell(cell);
            }
        }
    }
    pub(crate) fn clear_cycle_edges(&self) {
        if let Ok(mut entries) = self.entries.try_borrow_mut() {
            entries.clear();
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum AccessPolicy {
    Mutable,
    Import,
}

#[derive(Clone, Debug)]
pub(crate) struct CellReference {
    pub(crate) cell: BindingCell,
    pub(crate) access: AccessPolicy,
}
impl CellReference {
    pub(crate) fn read(&self) -> Result<Value, RuntimeError> {
        self.cell.read()
    }
    pub(crate) fn assign(&self, value: Value, strict: bool) -> Result<(), RuntimeError> {
        if self.access == AccessPolicy::Import {
            // An indirect import binding rejects writes without reading the
            // exporter's cell; its TDZ is observable only through GetBindingValue.
            return Err(RuntimeError {
                thrown: None,
                message: "TypeError: assignment to constant variable".to_owned(),
            });
        }
        self.cell.assign(value, strict)
    }
}

#[derive(Debug)]
pub(crate) struct ScopeLease {
    pub(crate) descriptor: ScopeDescriptorRef,
    pub(crate) parent: Option<Rc<ScopeLease>>,
    pub(crate) cells: Box<[CellReference]>,
    pub(crate) object: Option<Value>,
    pub(crate) own_vars: Option<Rc<VarHolder>>,
}
impl ScopeLease {
    pub(crate) fn binding(&self, name: &str) -> Option<CellReference> {
        if self.cells.is_empty() {
            return None;
        }
        let id = self.descriptor.lookup.get(name)?;
        let ordinal = self
            .descriptor
            .declarations
            .binary_search_by_key(&id.0, |declared| declared.0)
            .ok()?;
        let binding = self.cells.get(ordinal)?;
        if self.descriptor.kind == super::ScopeKind::Eval
            && matches!(
                binding.cell.metadata().kind,
                super::BindingKind::Var | super::BindingKind::Function
            )
        {
            return None;
        }
        Some(binding.clone())
    }

    pub(crate) fn visit_gc_edges(&self, visitor: &mut crate::gc::GcVisitor<'_>) {
        if let Some(parent) = &self.parent {
            visitor.visit_scope_lease(parent);
        }
        for binding in &self.cells {
            visitor.visit_binding_cell(&binding.cell);
        }
        if let Some(object) = &self.object {
            visitor.visit_value(object);
        }
        if let Some(vars) = &self.own_vars {
            visitor.visit_var_holder(vars);
        }
    }

    fn defer_own_children(&mut self, pending: &mut Vec<Value>) {
        if !self.cells.is_empty() {
            for binding in std::mem::take(&mut self.cells).into_vec() {
                binding.cell.release_into(pending);
            }
        }
        if let Some(mut object) = self.object.take() {
            crate::value::teardown::defer_if_last(&mut object, pending);
        }
        if let Some(vars) = self.own_vars.take()
            && let Some(vars) = Rc::into_inner(vars)
        {
            vars.release_into(pending);
        }
    }

    pub(crate) fn release_into(rc: Rc<Self>, pending: &mut Vec<Value>) {
        let mut current = Some(rc);
        while let Some(rc) = current {
            let Ok(mut lease) = Rc::try_unwrap(rc) else {
                break;
            };
            lease.defer_own_children(pending);
            current = lease.parent.take();
        }
    }
}

impl Drop for ScopeLease {
    fn drop(&mut self) {
        let has_unique_parent = self
            .parent
            .as_ref()
            .is_some_and(|parent| Rc::strong_count(parent) == 1);
        let has_children = !self.cells.is_empty()
            || self.object.is_some()
            || self
                .own_vars
                .as_ref()
                .is_some_and(|vars| Rc::strong_count(vars) == 1);
        if !has_unique_parent && !has_children {
            return;
        }
        self.drop_iterative();
    }
}

impl ScopeLease {
    #[cold]
    #[inline(never)]
    fn drop_iterative(&mut self) {
        let mut pending = Vec::new();
        self.defer_own_children(&mut pending);
        if let Some(parent) = self.parent.take() {
            Self::release_into(parent, &mut pending);
        }
        if !pending.is_empty() {
            crate::value::teardown::release(pending);
        }
    }
}

impl VarHolder {
    pub(crate) fn release_into(self, pending: &mut Vec<Value>) {
        for (_, cell) in self.entries.into_inner() {
            cell.release_into(pending);
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct ScopeCursor {
    pub(crate) head: Rc<ScopeLease>,
    pub(crate) variable: Rc<ScopeLease>,
}
impl ScopeCursor {
    pub(crate) fn release_into(self, pending: &mut Vec<Value>) {
        ScopeLease::release_into(self.head, pending);
        ScopeLease::release_into(self.variable, pending);
    }
    /// Fixed declarative mappings can be omitted when the child's compiled
    /// routes cannot select any of them. Extensible holders and with objects
    /// always require live crossing lookup, including future declarations.
    pub(crate) fn needs_crossing_lookup(&self, mut name_is_free: impl FnMut(&str) -> bool) -> bool {
        let mut current = Some(self.head.as_ref());
        while let Some(scope) = current {
            if scope.object.is_some()
                || scope.own_vars.is_some()
                || scope
                    .cells
                    .iter()
                    .any(|binding| name_is_free(&binding.cell.metadata().name))
            {
                return true;
            }
            current = scope.parent.as_deref();
        }
        false
    }

    /// Whether this chain, now and for as long as a call of a closure over it
    /// runs, resolves the closure's free names (`free_names`, sorted) to the
    /// global environment and its captured names (`captured`, sorted by name)
    /// to exactly the cells it received: no with object, no fixed cell of a
    /// free name, no fixed cell of a captured name other than the received
    /// one, no holder binding either kind of name, and no holder whose owner
    /// can suspend and declare mid-call. Holder changes bump the epoch of
    /// their `domain`, which a cached proof keys on; a holder of another
    /// domain fails the proof.
    pub(crate) fn resolves_globally(
        &self,
        free_names: &[String],
        captured: &[(&str, &BindingCell)],
        domain: &crate::property::atom::AtomDomain,
    ) -> bool {
        let is_free = |name: &str| {
            free_names
                .binary_search_by(|free| free.as_str().cmp(name))
                .is_ok()
        };
        let received = |name: &str| {
            let start = captured.partition_point(|(captured, _)| *captured < name);
            let end = captured.partition_point(|(captured, _)| *captured <= name);
            &captured[start..end]
        };
        let mut current = Some(self.head.as_ref());
        while let Some(scope) = current {
            if scope.object.is_some()
                || scope.cells.iter().any(|binding| {
                    let name = binding.cell.metadata().name.as_str();
                    is_free(name)
                        || received(name)
                            .iter()
                            .any(|(_, cell)| !cell.ptr_eq(&binding.cell))
                })
                || scope.own_vars.as_ref().is_some_and(|holder| {
                    holder.suspendable
                        || !holder.domain.ptr_eq(domain)
                        || holder.binds_any(|name| is_free(name) || !received(name).is_empty())
                })
            {
                return false;
            }
            current = scope.parent.as_deref();
        }
        true
    }

    /// An expression's self name belongs outside its parameter environment.
    /// Calls and escaping descendants share its cell; ordinary body bindings
    /// can shadow it without changing it.
    pub(crate) fn with_function_name(
        parent: Option<Self>,
        cell: BindingCell,
        plan: &super::FunctionNamePlan,
    ) -> Self {
        let id = ScopeId(0);
        crate::diagnostics::count!(scope_lease_allocations);
        let lease = Rc::new(ScopeLease {
            descriptor: ScopeDescriptorRef {
                owner: plan.scopes.clone(),
                id,
            },
            parent: parent.as_ref().map(|cursor| cursor.head.clone()),
            cells: vec![CellReference {
                cell,
                access: AccessPolicy::Mutable,
            }]
            .into_boxed_slice(),
            object: None,
            own_vars: None,
        });
        Self {
            head: lease.clone(),
            variable: parent.map_or(lease, |cursor| cursor.variable),
        }
    }

    /// Declaration ownership never follows a lookup into a parent holder.
    pub(crate) fn declare_var(&self, name: &str) -> BindingCell {
        debug_assert_eq!(
            self.variable
                .own_vars
                .as_ref()
                .expect("variable holder")
                .identity
                .boundary,
            self.variable.descriptor.id
        );
        if let Some(binding) = self.variable.binding(name) {
            return binding.cell;
        }
        self.variable
            .own_vars
            .as_ref()
            .expect("variable lease owns its holder")
            .declare(name)
    }
    pub(crate) fn validate_eval_declaration(
        &self,
        name: &str,
        in_parameters: bool,
    ) -> Result<(), RuntimeError> {
        let mut scope = Some(self.head.clone());
        while let Some(lease) = scope {
            if let Some(binding) = lease.binding(name) {
                let kind = binding.cell.metadata().kind;
                if kind == super::BindingKind::Lexical
                    || in_parameters
                        && matches!(
                            kind,
                            super::BindingKind::Parameter | super::BindingKind::Arguments
                        )
                {
                    return Err(RuntimeError {
                        thrown: None,
                        message: format!("SyntaxError: eval declaration conflicts with `{name}`"),
                    });
                }
            }
            if Rc::ptr_eq(&lease, &self.variable) {
                break;
            }
            scope = lease.parent.clone();
        }
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn lookup(&self, name: &str) -> Option<CellReference> {
        let mut scope = Some(self.head.clone());
        while let Some(lease) = scope {
            if let Some(binding) = lease.binding(name) {
                return Some(binding);
            }
            if let Some(cell) = lease.own_vars.as_ref().and_then(|holder| holder.cell(name)) {
                return Some(CellReference {
                    cell,
                    access: AccessPolicy::Mutable,
                });
            }
            scope = lease.parent.clone();
        }
        None
    }
}

#[derive(Clone, Debug)]
pub(crate) enum ResolvedReference {
    Global(super::GlobalReference),
    Cell {
        binding: CellReference,
    },
    Holder {
        holder: Rc<VarHolder>,
        name: String,
    },
    Property {
        base: Value,
        name: String,
        strict: bool,
        with_environment: bool,
    },
    Unresolvable,
}

impl ResolvedReference {
    pub(crate) fn visit_gc_edges(&self, visitor: &mut crate::gc::GcVisitor<'_>) {
        match self {
            Self::Global(global) => global.visit_gc_edges(visitor),
            Self::Cell { binding } => visitor.visit_binding_cell(&binding.cell),
            Self::Holder { holder, .. } => visitor.visit_var_holder(holder),
            Self::Property { base, .. } => visitor.visit_value(base),
            Self::Unresolvable => {}
        }
    }

    pub(crate) fn release_into(self, pending: &mut Vec<Value>) {
        match self {
            Self::Global(_) | Self::Unresolvable => {}
            Self::Cell { binding } => binding.cell.release_into(pending),
            Self::Holder { holder, .. } => {
                if let Some(holder) = Rc::into_inner(holder) {
                    holder.release_into(pending);
                }
            }
            Self::Property { mut base, .. } => {
                crate::value::teardown::defer_if_last(&mut base, pending);
            }
        }
    }
}

impl ScopeCursor {
    pub(crate) fn visit_gc_edges(&self, visitor: &mut crate::gc::GcVisitor<'_>) {
        visitor.visit_scope_lease(&self.head);
        visitor.visit_scope_lease(&self.variable);
    }
    pub(crate) fn resolve(
        &self,
        name: &str,
        strict: bool,
        env: &mut crate::context::Context<'_>,
    ) -> Result<ResolvedReference, RuntimeError> {
        let mut scope = Some(self.head.clone());
        while let Some(lease) = scope {
            if let Some(object) = &lease.object {
                if crate::property::has_property(object.clone(), env, name)? {
                    let blocked = match crate::symbol::unscopables_symbol(env) {
                        Some(symbol) => {
                            let unscopables = crate::property_value_key(
                                object.clone(),
                                &crate::PropertyKey::Symbol(symbol),
                                env,
                            )?;
                            if matches!(
                                unscopables.view(),
                                crate::ValueView::Object(_)
                                    | crate::ValueView::Array(_)
                                    | crate::ValueView::Function(_)
                                    | crate::ValueView::Proxy(_)
                            ) {
                                crate::is_truthy(&crate::property_value(unscopables, name, env)?)
                            } else {
                                false
                            }
                        }
                        None => false,
                    };
                    if !blocked {
                        return Ok(ResolvedReference::Property {
                            base: object.clone(),
                            name: name.to_owned(),
                            strict,
                            with_environment: true,
                        });
                    }
                }
            } else if let Some(binding) = lease.binding(name) {
                return Ok(ResolvedReference::Cell { binding });
            }
            if let Some(holder) = &lease.own_vars
                && holder.contains(name)
            {
                return Ok(ResolvedReference::Holder {
                    holder: holder.clone(),
                    name: name.to_owned(),
                });
            }
            scope = lease.parent.clone();
        }
        Ok(ResolvedReference::Unresolvable)
    }
}

impl ResolvedReference {
    pub(crate) fn read(
        &self,
        env: &mut crate::context::Context<'_>,
    ) -> Result<Value, RuntimeError> {
        match self {
            Self::Global(reference) => reference.read(env),
            Self::Cell { binding } => binding.read(),
            Self::Holder { holder, name } => holder
                .cell(name)
                .ok_or_else(|| missing_binding(name))?
                .read(),
            Self::Property {
                base, name, strict, ..
            } => {
                if !crate::property::has_property(base.clone(), env, name)? {
                    if *strict {
                        return Err(RuntimeError {
                            thrown: None,
                            message: format!("ReferenceError: undefined identifier `{name}`"),
                        });
                    }
                    return Ok(Value::undefined());
                }
                crate::property_value(base.clone(), name, env)
            }
            Self::Unresolvable => Err(RuntimeError {
                thrown: None,
                message: "ReferenceError: unresolvable binding".to_owned(),
            }),
        }
    }
    pub(crate) fn assign(
        &self,
        value: Value,
        strict: bool,
        env: &mut crate::context::Context<'_>,
    ) -> Result<(), RuntimeError> {
        match self {
            Self::Global(reference) => reference.assign(value, env),
            Self::Cell { binding } => binding.assign(value, strict),
            Self::Holder { holder, name } => {
                let cell = match holder.cell(name) {
                    Some(cell) => cell,
                    None if strict => return Err(missing_binding(name)),
                    None => holder.declare(name),
                };
                cell.assign(value, strict)
            }
            Self::Property {
                base, name, strict, ..
            } => {
                if !crate::property::has_property(base.clone(), env, name)? && *strict {
                    return Err(RuntimeError {
                        thrown: None,
                        message: format!("ReferenceError: undefined identifier `{name}`"),
                    });
                }
                let written =
                    crate::bytecode::set_object_property(base.clone(), name.clone(), value, env)?;
                if let Some(object) = base.as_object() {
                    env.sync_realm_global_object_property(object, name);
                }
                if !written && *strict {
                    return Err(RuntimeError {
                        thrown: None,
                        message: "TypeError: cannot set property".to_owned(),
                    });
                }
                Ok(())
            }
            Self::Unresolvable => Err(RuntimeError {
                thrown: None,
                message: "ReferenceError: unresolvable binding".to_owned(),
            }),
        }
    }
    pub(crate) fn delete(
        &self,
        env: &mut crate::context::Context<'_>,
    ) -> Result<bool, RuntimeError> {
        match self {
            Self::Global(reference) => reference.delete(env),
            Self::Holder { holder, name } => Ok(holder.delete(name)),
            Self::Cell { .. } => Ok(false),
            Self::Property { base, name, .. } => crate::bytecode::delete_object_property(
                base.clone(),
                &crate::PropertyKey::from(name.as_str()),
                env,
            ),
            Self::Unresolvable => Ok(true),
        }
    }
}

fn missing_binding(name: &str) -> RuntimeError {
    RuntimeError {
        thrown: None,
        message: format!("ReferenceError: undefined identifier `{name}`"),
    }
}
