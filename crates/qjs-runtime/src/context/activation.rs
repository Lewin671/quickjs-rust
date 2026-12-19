//! Activation identity, scope roots and execution mode. Ordinary entry mints no
//! variable identity and allocates no holder/lease: the identity is minted on
//! first demand (exposure or a continuation view), and exposure attaches cells
//! and holders to it. Views retain identity, never slot values.
//!
//! Inline storage is cleared independently of this semantic owner. Escaped
//! identities/cells are never pooled; poison guards cleared register stacks.
use super::{CreationContext, LexicalCallContext, OwnerKind};
use crate::binding::{ScopeCursor, ScopeId, ScopeLease, VariableEnvIdentity};
use std::{cell::Cell, rc::Rc};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ExecutionMode {
    Script,
    Module,
    Function,
    Eval,
    Field,
    StaticBlock,
    ClassKey,
}
impl From<OwnerKind> for ExecutionMode {
    fn from(kind: OwnerKind) -> Self {
        match kind {
            OwnerKind::Script => Self::Script,
            OwnerKind::Module => Self::Module,
            OwnerKind::Function => Self::Function,
            OwnerKind::Field => Self::Field,
            OwnerKind::StaticBlock => Self::StaticBlock,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum GlobalCodeMode {
    Script,
    Eval,
}

#[derive(Clone, Default)]
pub(crate) struct ScopeRoots {
    pub(crate) module_root: bool,
    pub(crate) cursor: Option<ScopeCursor>,
    pub(crate) entry: Option<Rc<ScopeLease>>,
    pub(crate) global: Option<GlobalCodeMode>,
    pub(crate) saved_references: Option<SavedReferences>,
}

pub(crate) struct ActivationContext {
    pub(crate) creation: Rc<CreationContext>,
    pub(crate) call: LexicalCallContext,
    pub(crate) scopes: Option<Box<ScopeRoots>>,
    /// Zero until first demanded (`variable_identity`); realms mint from one.
    variable_activation: Cell<u64>,
    variable_boundary_raw: u32,
    pub(crate) mode: ExecutionMode,
    pub(crate) strict: bool,
}
pub(crate) type SavedReferences = Vec<(usize, crate::binding::ResolvedReference)>;

impl ActivationContext {
    pub(crate) fn new(creation: Rc<CreationContext>, mode: ExecutionMode) -> Self {
        Self {
            creation,
            call: LexicalCallContext::default(),
            scopes: None,
            variable_activation: Cell::new(0),
            variable_boundary_raw: 0,
            mode,
            strict: false,
        }
    }

    /// An activation whose call owner is known at entry, built in one step.
    #[inline]
    pub(crate) fn for_call(
        creation: Rc<CreationContext>,
        call: LexicalCallContext,
        strict: bool,
    ) -> Self {
        let mode = match &call {
            LexicalCallContext::Inline(owner) => {
                debug_assert_ne!(
                    owner.kind,
                    OwnerKind::Module,
                    "module roots use set_call_owner"
                );
                owner.kind.into()
            }
            _ => ExecutionMode::Function,
        };
        Self {
            creation,
            call,
            scopes: None,
            variable_activation: Cell::new(0),
            variable_boundary_raw: 0,
            mode,
            strict,
        }
    }

    #[inline]
    pub(crate) fn scopes_mut(&mut self) -> &mut ScopeRoots {
        self.scopes.get_or_insert_with(Box::default)
    }

    #[inline]
    pub(crate) fn has_saved_references(&self) -> bool {
        self.scopes
            .as_ref()
            .is_some_and(|s| s.saved_references.as_ref().is_some_and(|r| !r.is_empty()))
    }

    /// This activation's variable identity, minted on first demand so an
    /// ordinary call that never exposes a scope pays nothing for it.
    pub(crate) fn variable_identity(&self) -> VariableEnvIdentity {
        let mut activation = self.variable_activation.get();
        if activation == 0 {
            activation = self.creation.realm.atoms().next_variable_identity();
            self.variable_activation.set(activation);
        }
        VariableEnvIdentity {
            activation,
            boundary: ScopeId(self.variable_boundary_raw as usize),
        }
    }

    pub(crate) fn select_variable_boundary(&mut self, scope: ScopeId) {
        self.variable_boundary_raw = scope.0 as u32;
    }

    pub(crate) fn adopt_variable_identity(&mut self, identity: VariableEnvIdentity) {
        self.variable_activation.set(identity.activation);
        self.variable_boundary_raw = identity.boundary.0 as u32;
    }

    pub(crate) fn retain_continuation(&mut self) -> Self {
        // A view shares this activation's identity, so mint it first.
        let identity = self.variable_identity();
        let mut scopes = self.scopes.clone();
        if let Some(s) = scopes.as_mut() {
            s.saved_references = None;
        }
        Self {
            creation: self.creation.clone(),
            call: self.call.shared_view(),
            scopes,
            variable_activation: Cell::new(identity.activation),
            variable_boundary_raw: identity.boundary.0 as u32,
            mode: self.mode,
            strict: self.strict,
        }
    }

    pub(crate) fn visit_gc_edges(&self, visitor: &mut crate::gc::GcVisitor<'_>) {
        visitor.visit_creation_context(&self.creation);
        match &self.call {
            LexicalCallContext::None => {}
            LexicalCallContext::Inline(owner) => owner.visit_gc_edges(visitor),
            LexicalCallContext::Shared(owner) => visitor.visit_call_owner(owner),
        }
        if let Some(scopes) = &self.scopes {
            if let Some(cursor) = &scopes.cursor {
                cursor.visit_gc_edges(visitor);
            }
            if let Some(entry) = &scopes.entry {
                visitor.visit_scope_lease(entry);
            }
            if let Some(saved) = &scopes.saved_references {
                for (_, reference) in saved {
                    reference.visit_gc_edges(visitor);
                }
            }
        }
    }

    pub(crate) fn release_into(self, pending: &mut Vec<crate::Value>) {
        self.call.release_into(pending);
        if let Some(scopes) = self.scopes {
            if let Some(cursor) = scopes.cursor {
                cursor.release_into(pending);
            }
            if let Some(entry) = scopes.entry {
                ScopeLease::release_into(entry, pending);
            }
            if let Some(saved) = scopes.saved_references {
                for (_, reference) in saved {
                    reference.release_into(pending);
                }
            }
        }
        if let Some(creation) = Rc::into_inner(self.creation)
            && let Some(private) = creation.private
        {
            private.release_into(pending);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::function::new_realm_sharing_atoms;
    use crate::property::atom::AtomDomain;
    use std::collections::HashMap;
    #[test]
    fn calls_get_identity_before_exposure_and_views_keep_it() {
        let atoms = AtomDomain::new();
        let realm = new_realm_sharing_atoms(HashMap::new(), atoms.clone());
        let root = ActivationContext::new(CreationContext::root(realm), ExecutionMode::Script);
        let first = ActivationContext::new(root.creation.clone(), ExecutionMode::Function);
        let second = ActivationContext::new(root.creation.clone(), ExecutionMode::Function);
        assert_ne!(first.variable_identity(), second.variable_identity());
        assert!(first.scope_cursor().is_none());
        assert!(second.scope_cursor().is_none());
        let other_realm = new_realm_sharing_atoms(HashMap::new(), atoms);
        let other =
            ActivationContext::new(CreationContext::root(other_realm), ExecutionMode::Function);
        assert_ne!(first.variable_identity(), other.variable_identity());
        assert_ne!(second.variable_identity(), other.variable_identity());
    }
}
