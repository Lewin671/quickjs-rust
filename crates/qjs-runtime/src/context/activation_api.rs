//! Canonical typed activation queries and declaration services. No factory here
//! copies lexical names/values or manufactures another execution environment.
use super::{ActivationContext, Realm};
use crate::{Value, binding::DynamicBindings, function::BindingCell, private::PrivateEnvironment};
use std::rc::Rc;

impl ActivationContext {
    pub(crate) fn creation_context(&self) -> Rc<crate::context::CreationContext> {
        self.creation.clone()
    }

    pub(crate) fn creation_context_ref(&self) -> &Rc<crate::context::CreationContext> {
        &self.creation
    }

    pub(crate) fn set_call_owner(&mut self, owner: crate::context::CallOwner) {
        self.mode = owner.kind.into();
        if owner.kind == crate::context::OwnerKind::Module
            && !matches!(
                self.creation.referrer,
                crate::context::ScriptOrModule::Module(_)
            )
        {
            Rc::make_mut(&mut self.creation).referrer.select_module();
        }
        self.call = crate::context::LexicalCallContext::Inline(owner);
    }

    pub(crate) fn inherit_call_owner(&mut self, owner: Rc<crate::context::CallOwner>) {
        self.call = crate::context::LexicalCallContext::Shared(owner);
    }

    pub(crate) fn capture_call_owner(&mut self) -> Option<Rc<crate::context::CallOwner>> {
        self.call.capture()
    }

    pub(crate) fn receiver_seed(&self) -> Option<Value> {
        self.call.owner().and_then(|owner| owner.this.read().ok())
    }

    /// Borrow the canonical initialized receiver for callback-free fast paths.
    /// Derived-this cells keep their checked read path and cannot be borrowed.
    pub(crate) fn initialized_receiver(&self) -> Option<&Value> {
        match &self.call.owner()?.this {
            crate::context::ThisBinding::Initialized(value) => Some(value),
            crate::context::ThisBinding::Derived(_) => None,
        }
    }

    pub(crate) fn this_value(&self) -> Result<Value, crate::RuntimeError> {
        self.call
            .owner()
            .map_or(Ok(Value::Undefined), |owner| owner.this.read())
    }

    pub(crate) fn lexical_new_target(&self) -> Option<Value> {
        self.call
            .owner()
            .and_then(|owner| owner.new_target().cloned())
    }

    pub(crate) fn home_object(&self) -> Option<Value> {
        self.call.owner().and_then(|owner| owner.home().cloned())
    }

    pub(crate) fn super_constructor(&self) -> Option<Value> {
        self.call
            .owner()
            .and_then(|owner| owner.super_constructor().cloned())
    }

    pub(crate) fn active_constructor(&self) -> Option<Value> {
        self.call
            .owner()
            .and_then(|owner| owner.active_constructor().cloned())
    }

    pub(crate) fn owner_kind(&self) -> Option<crate::context::OwnerKind> {
        self.call.owner().map(|owner| owner.kind)
    }

    pub(crate) fn execution_state(&self) -> (crate::context::ExecutionMode, bool) {
        (self.mode, self.strict)
    }

    pub(crate) fn set_execution_state(
        &mut self,
        mode: crate::context::ExecutionMode,
        strict: bool,
    ) {
        self.mode = mode;
        self.strict = strict;
    }

    pub(crate) fn module_host(&self) -> Option<crate::module::ModuleHostRef> {
        self.module_host_ref().cloned()
    }

    pub(crate) fn module_host_ref(&self) -> Option<&crate::module::ModuleHostRef> {
        self.creation.referrer.host()
    }

    pub(crate) fn set_module_host(&mut self, host: crate::module::ModuleHostRef) {
        if self
            .module_host_ref()
            .is_some_and(|old| Rc::ptr_eq(old, &host))
        {
            return;
        }
        Rc::make_mut(&mut self.creation).referrer.set_host(host);
    }

    pub(crate) fn set_module_import(
        &mut self,
        local_name: String,
        bindings: DynamicBindings,
        exported: String,
    ) {
        let module = Rc::make_mut(&mut self.creation).module_mut();
        Rc::make_mut(&mut module.imports).insert(local_name, (bindings, exported));
    }

    pub(crate) fn module_import_value(
        &self,
        local_name: &str,
    ) -> Option<Result<Value, crate::RuntimeError>> {
        let (bindings, exported) = self.creation.imports().get(local_name)?;
        Some(bindings.cell(exported).map_or_else(
            || {
                Err(crate::RuntimeError {
                    thrown: None,
                    message: format!("ReferenceError: undefined identifier `{local_name}`"),
                })
            },
            |cell| cell.read(),
        ))
    }

    pub(crate) fn module_import_cell(&self, local_name: &str) -> Option<BindingCell> {
        let (bindings, exported) = self.creation.imports().get(local_name)?;
        bindings.cell(exported)
    }

    pub(crate) fn has_module_import(&self, local_name: &str) -> bool {
        self.creation.imports().contains_key(local_name)
    }

    pub(crate) fn has_module_imports(&self) -> bool {
        !self.creation.imports().is_empty()
    }

    pub(crate) fn set_module_live_bindings(&mut self, bindings: DynamicBindings) {
        self.mode = crate::context::ExecutionMode::Module;
        self.scopes_mut().module_root = true;
        Rc::make_mut(&mut self.creation).module_mut().live = Some(bindings);
    }

    pub(crate) fn has_module_live_bindings(&self) -> bool {
        self.scopes.as_ref().is_some_and(|s| s.module_root)
            && self
                .creation
                .module
                .as_ref()
                .is_some_and(|module| module.live.is_some())
    }

    pub(crate) fn module_live_binding_cell(&self, name: &str) -> Option<BindingCell> {
        if !self.has_module_live_bindings() {
            return None;
        }
        self.creation.module.as_ref()?.live.as_ref()?.cell(name)
    }

    pub(crate) fn realm(&self) -> &Realm {
        &self.creation.realm
    }

    pub(crate) fn declare_global_lexical(
        &self,
        meta: crate::binding::BindingMetaRef,
    ) -> BindingCell {
        if let Some(cell) = self.creation.realm.cell(&meta.name) {
            if cell.metadata().kind == crate::binding::BindingKind::Lexical {
                return cell;
            }
            cell.invalidate_object_route();
        }
        let name = meta.name.clone();
        let cell = BindingCell::with_metadata(meta, None);
        self.creation
            .realm
            .binding_cells()
            .insert_cell(name, cell.clone());
        cell
    }

    pub(crate) fn is_global_lexical_binding(&self, name: &str) -> bool {
        self.creation
            .realm
            .cell(name)
            .is_some_and(|cell| cell.metadata().kind == crate::binding::BindingKind::Lexical)
    }

    pub(crate) fn is_immutable_lexical_binding(&self, name: &str) -> bool {
        self.creation.realm.cell(name).is_some_and(|cell| {
            cell.metadata().kind == crate::binding::BindingKind::Lexical && !cell.metadata().mutable
        })
    }

    pub(crate) fn private_environment(&self) -> Option<PrivateEnvironment> {
        self.creation.private.clone()
    }

    pub(crate) fn select_global_bindings(&mut self, global: bool) {
        if global {
            let scopes = self.scopes_mut();
            scopes.global = Some(super::activation::GlobalCodeMode::Eval);
            scopes.entry = None;
        } else if let Some(scopes) = self.scopes.as_mut() {
            scopes.global = None;
            scopes.entry = None;
        }
    }

    pub(crate) fn select_script_bindings(&mut self) {
        let scopes = self.scopes_mut();
        scopes.global = Some(super::activation::GlobalCodeMode::Script);
        scopes.entry = None;
    }

    pub(crate) fn global_function_configurable(&self) -> bool {
        self.scopes.as_ref().and_then(|s| s.global)
            != Some(super::activation::GlobalCodeMode::Script)
    }

    pub(crate) fn selected_global_this(&self) -> Option<Value> {
        self.realm().global_this()
    }

    #[inline(always)]
    pub(crate) fn has_global_binding_root(&self) -> bool {
        self.scopes.as_ref().is_some_and(|s| s.global.is_some())
    }

    pub(crate) fn entry_scope(&self) -> Option<&Rc<crate::binding::ScopeLease>> {
        self.scopes.as_ref()?.entry.as_ref()
    }

    pub(crate) fn set_eval_scope(&mut self, cursor: crate::binding::ScopeCursor, global: bool) {
        self.mode = crate::context::ExecutionMode::Eval;
        if let Some(holder) = &cursor.variable.own_vars {
            self.adopt_variable_identity(holder.identity);
        }
        let scopes = self.scopes_mut();
        scopes.module_root = false;
        scopes.entry = Some(cursor.head.clone());
        scopes.cursor = Some(cursor);
        scopes.global = global.then_some(super::activation::GlobalCodeMode::Eval);
    }

    #[inline(always)]
    pub(crate) fn scope_cursor(&self) -> Option<&crate::binding::ScopeCursor> {
        self.scopes.as_ref()?.cursor.as_ref()
    }

    pub(crate) fn set_scope_cursor(&mut self, cursor: Option<crate::binding::ScopeCursor>) {
        if let Some(cursor) = cursor {
            self.scopes_mut().cursor = Some(cursor);
        } else if let Some(scopes) = self.scopes.as_mut() {
            scopes.cursor = None;
        }
    }

    pub(crate) fn get(&self, name: &str) -> Option<Value> {
        if name == "this"
            && let Some(value) = self.receiver_seed()
        {
            return Some(value);
        }
        if let Some(value) = self.creation.realm.get_value(name) {
            return Some(value);
        }
        None
    }

    pub(crate) fn get_realm(&self, name: &str) -> Option<Value> {
        self.creation.realm.get_value(name)
    }

    pub(crate) fn global_this(&self) -> Option<Value> {
        self.selected_global_this()
    }

    pub(crate) fn realm_binding_cell(&self, name: &str) -> Option<BindingCell> {
        self.creation.realm.cell(name)
    }

    pub(crate) fn remove_realm(&self, name: &str) -> Option<Value> {
        // Capture the pre-removal value before marking the cell, matching the
        // old two-map model's behavior: a caller that already holds this
        // cell (e.g. a closure that captured the binding) observes the
        // uninitialized marker, while the returned value here is the value
        // that was live immediately before removal.
        let removed = self.creation.realm.get_value(name);
        if let Some(cell) = self.creation.realm.cell(name) {
            cell.invalidate_object_route();
        }
        self.creation.realm.remove_value(name);
        removed
    }

    pub(crate) fn is_realm_binding_cell(&self, name: &str, cell: &BindingCell) -> bool {
        self.creation.realm.is_binding_cell(name, cell)
    }

    pub(crate) fn insert_realm(&self, name: String, value: Value) -> Option<Value> {
        self.creation.realm.insert_value(name, value)
    }

    pub(crate) fn replace_existing_realm(&self, name: &str, value: Value) -> bool {
        let Some(cell) = self.creation.realm.cell(name) else {
            return false;
        };
        cell.publish_object_value(value)
    }

    pub(crate) fn replace_existing_realm_with_cell(
        &self,
        _name: &str,
        value: Value,
        cell: &BindingCell,
    ) -> bool {
        cell.publish_object_value(value)
    }

    #[cfg(test)]
    pub(crate) fn realm_contains(&self, name: &str) -> bool {
        self.creation.realm.contains(name)
    }
    pub(crate) fn derived_this_cell(&self) -> Option<BindingCell> {
        self.call
            .owner()
            .and_then(|owner| owner.this.derived_cell())
    }

    pub(crate) fn indexed_bindings_only(&self) -> bool {
        self.scope_cursor().is_none()
            && self.creation.imports().is_empty()
            && !self.has_module_live_bindings()
    }
    pub(crate) fn permits_owned_slots(&self) -> bool {
        self.creation.imports().is_empty() && !self.has_module_live_bindings()
    }
}
