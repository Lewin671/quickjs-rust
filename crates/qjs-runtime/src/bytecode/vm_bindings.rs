//! Binding access for the interpreter: local
//! and global loads and stores through their canonical locations.
//!
//! A local slot is *authoritative* (a bit in `authoritative_slots`) when no
//! name-addressed state can supersede it; such a slot is read and written
//! directly, and the accelerator tiers rely on that bit. Every other slot --
//! one captured in a cell or selected through a realm/module/dynamic route --
//! uses that canonical location. Promotion clears the old slot and changes the
//! mask at an instruction boundary before execution continues.

use crate::{
    GLOBAL_THIS_BINDING, Property, RuntimeError, Value, function::BindingCell, property_value,
    value::OwnDataPropertyWrite,
};

use super::{ir::Bytecode, vm::Vm};

impl Vm<'_, '_> {
    /// Realm `globalThis` object handle. `crate::context::ActivationContext::global_this` already
    /// resolves this from a plain `Option<Value>` field set once at realm
    /// construction (see `RealmState::new`), so this is just the `Value` ->
    /// `ObjectRef` narrowing — no `RefCell` borrow or `HashMap` lookup, unlike
    /// `self.realm.borrow().get(GLOBAL_THIS_BINDING)`.
    #[inline(always)]
    pub(super) fn cached_global_this(&self) -> Option<crate::ObjectRef> {
        match self.realm().global_this().map(crate::Value::into_owned) {
            Some(crate::ValueOwned::Object(global_this)) => Some(global_this),
            _ => None,
        }
    }

    #[inline(always)]
    fn is_global_lexical_binding(&self, name: &str) -> bool {
        self.realm()
            .cell(name)
            .is_some_and(|cell| cell.metadata().kind == crate::binding::BindingKind::Lexical)
    }

    #[inline(always)]
    fn is_realm_binding_cell(&self, name: &str, cell: &BindingCell) -> bool {
        self.realm().is_binding_cell(name, cell)
    }

    #[inline]
    fn module_import_value(&self, local_name: &str) -> Option<Result<Value, RuntimeError>> {
        let (bindings, exported) = self.creation_context_ref().imports().get(local_name)?;
        Some(bindings.cell(exported).map_or_else(
            || {
                Err(RuntimeError {
                    thrown: None,
                    message: format!("ReferenceError: undefined identifier `{local_name}`"),
                })
            },
            |cell| cell.read(),
        ))
    }

    #[inline]
    fn replace_existing_realm(&self, name: &str, value: Value) -> bool {
        let Some(cell) = self.realm().cell(name) else {
            return false;
        };
        cell.publish_object_value(value)
    }

    #[inline]
    pub(super) fn remove_realm(&self, name: &str) -> Option<Value> {
        let realm = self.realm();
        let removed = realm.get_value(name);
        if let Some(cell) = realm.cell(name) {
            cell.invalidate_object_route();
        }
        realm.remove_value(name);
        removed
    }

    pub(super) fn enter_function_body(&mut self) {
        if !self.has_global_binding_root()
            && !self.current_bytecode().parameter_slots().is_empty()
            && self.current_bytecode().creates_capturing_closures()
        {
            let linked = {
                let top = self.top_index();
                let header = &self.runtime.active_storage.frames[top];
                let local_upvalues = header
                    .cold
                    .as_deref()
                    .map_or(&[][..], |cold| &cold.local_upvalues);
                self.current_bytecode()
                    .link_frame_write_capabilities(local_upvalues)
            };
            #[cfg(feature = "perf-counters")]
            crate::diagnostics::update(|c| {
                c.initialized_mutable_frame_routes +=
                    u64::from((linked & !self.active.initialized_mutable_slots).count_ones())
            });
            self.active.initialized_mutable_slots |= linked;
        }
        if let Some((source, target)) = self.current_bytecode().binding_plan.arguments_body_copy {
            self.local_upvalue_cell(target)
                .expect("body arguments cell")
                .copy_initialized_from(
                    self.local_upvalue_cell(source)
                        .expect("parameter arguments cell"),
                )
                .expect("initialized mutable argument-copy routes");
            self.clear_local_slot(target);
        }
        if let Some(scope) = self
            .current_bytecode()
            .binding_plan
            .pc_scopes
            .get(self.ip())
        {
            let target = self.current_bytecode().binding_plan.scopes[scope.0].variable_target;
            self.env_mut().select_variable_boundary(target);
        }
    }

    pub(super) fn initialize_script_global_bindings(
        bytecode: &Bytecode,
        realm: &crate::function::Realm,
    ) -> Result<(), RuntimeError> {
        let is_module = bytecode
            .binding_plan
            .scopes
            .first()
            .is_some_and(|scope| scope.kind == crate::binding::ScopeKind::Module);
        let global_this =
            realm
                .get_value(GLOBAL_THIS_BINDING)
                .and_then(|value| match value.into_owned() {
                    crate::ValueOwned::Object(object) => Some(object),
                    _ => None,
                });
        if !is_module {
            for name in bytecode.global_lexical_names() {
                if name.starts_with('\0') {
                    continue;
                }
                if realm.cell(name).is_some_and(|cell| {
                    cell.metadata().kind == crate::binding::BindingKind::Lexical
                }) {
                    return Err(RuntimeError {
                        thrown: None,
                        message: format!(
                            "SyntaxError: global lexical declaration `{name}` conflicts with an existing lexical binding"
                        ),
                    });
                }
                if let Some(global_this) = &global_this
                    && global_this
                        .own_property(name)
                        .is_some_and(|property| !property.configurable)
                {
                    return Err(RuntimeError {
                        thrown: None,
                        message: format!(
                            "SyntaxError: global lexical declaration `{name}` conflicts with an existing var binding"
                        ),
                    });
                }
            }
            for name in bytecode.hoisted_local_names() {
                if name.starts_with('\0') {
                    continue;
                }
                if realm.cell(name).is_some_and(|cell| {
                    cell.metadata().kind == crate::binding::BindingKind::Lexical
                }) {
                    return Err(RuntimeError {
                        thrown: None,
                        message: format!(
                            "SyntaxError: global var declaration `{name}` conflicts with a global lexical binding"
                        ),
                    });
                }
                if let Some(global_this) = &global_this
                    && !global_this.has_own_property(name)
                    && !global_this.is_extensible()
                {
                    return Err(RuntimeError {
                        thrown: None,
                        message: format!("TypeError: cannot declare global binding `{name}`"),
                    });
                }
            }
        }
        for name in bytecode.hoisted_local_names() {
            if let Some(property) = global_this
                .as_ref()
                .and_then(|object| object.own_property(name))
            {
                realm.insert_value(name.to_owned(), property.value);
            } else {
                realm.entry_or_insert_value(name.to_owned(), Value::undefined());
                if let Some(global_this) = &global_this {
                    global_this.define_property(
                        name.to_owned(),
                        Property::data(Value::undefined(), true, true, false),
                    );
                }
            }
        }
        Ok(())
    }

    pub(super) fn refresh_authoritative_slots(&mut self) {
        let ro_slots = self.direct_readonly_upvalue_slots();
        let _ = self.env_mut();
        let top = self.top_index();
        let header = &self.runtime.active_storage.frames[top];
        let base = header.service.base as usize;
        let prefix = &self.runtime.active_storage.registers[base - super::frame_bank::PREFIX..base];
        let bytecode = super::vm::frame_access::resolve_frame_bytecode(
            top == self.boundary_depth,
            self.root_bytecode,
            prefix,
            header.program.as_deref(),
        );
        let env = if top == self.boundary_depth
            && (header.flags & super::frame_bank::ROOT_FULL_ENV) != 0
        {
            self.root_env.as_deref().expect("root activation")
        } else {
            header
                .service
                .owner
                .get()
                .map(|b| &**b)
                .expect("materialized activation")
        };
        let local_upvalues = header
            .cold
            .as_deref()
            .map_or(&[][..], |cold| &cold.local_upvalues);
        let auth = Self::initial_authoritative_slots(bytecode, local_upvalues, env) & !ro_slots;
        let direct_realm_binding_slots = self.active.realm_binding_slots & ro_slots;
        let realm_gen = env.realm().binding_cells().generation();
        let realm_slots = Self::initial_realm_binding_slots(bytecode, local_upvalues, env)
            | direct_realm_binding_slots;
        self.active.authoritative_slots = auth;
        self.active.realm_binding_generation = realm_gen;
        self.active.realm_binding_slots = realm_slots;
        self.recompute_fast_local_masks();
    }

    /// Re-validates existing `realm_binding_slots` bits against the current
    /// `realm.binding_cells().generation()` after a slow-path op bumped the
    /// generation (for example creating a new sloppy global in a top-level
    /// script). Any slot whose `local_upvalues[slot]` cell is no longer the
    /// realm's live binding cell for that name is cleared from the mask;
    /// slots that were never in `realm_binding_slots` are never added.
    #[cold]
    #[inline(never)]
    pub(super) fn refresh_realm_binding_slots_if_stale(&mut self) {
        let realm_gen = self.realm().binding_cells().generation();
        if self.active.realm_binding_generation == realm_gen {
            return;
        }
        let top = self.top_index();
        let header = &self.runtime.active_storage.frames[top];
        let base = header.service.base as usize;
        let prefix = &self.runtime.active_storage.registers[base - super::frame_bank::PREFIX..base];
        let bytecode = super::vm::frame_access::resolve_frame_bytecode(
            top == self.boundary_depth,
            self.root_bytecode,
            prefix,
            header.program.as_deref(),
        );
        let local_upvalues = header
            .cold
            .as_deref()
            .map_or(&[][..], |cold| &cold.local_upvalues);
        let realm = self.realm();
        let mut mask = self.active.realm_binding_slots;
        let mut remaining = mask;
        while remaining != 0 {
            let slot = remaining.trailing_zeros() as usize;
            remaining &= remaining - 1;
            let still_live = bytecode
                .locals
                .get(slot)
                .zip(local_upvalues.get(slot).and_then(Option::as_ref))
                .is_some_and(|(local, cell)| realm.is_binding_cell(&local.name, cell));
            if !still_live {
                mask &= !(1_u128 << slot);
            }
        }
        self.active.realm_binding_slots = mask;
        self.active.realm_binding_generation = realm_gen;
    }

    pub(super) fn load_global(&mut self, name: &str) -> Result<Value, RuntimeError> {
        if name != "this"
            && let Some(reference) = self.resolve_scope_binding(name, self.execution_is_strict())?
        {
            return self.read_scope_binding(&reference);
        }
        if name != "this" && self.has_global_binding_root() {
            return self.read_global_binding(name)?.ok_or_else(|| RuntimeError {
                thrown: None,
                message: format!("ReferenceError: undefined identifier `{name}`"),
            });
        }
        if name != "this" && self.scope_cursor().is_some() {
            if let Some(value) = self.module_import_value(name) {
                return value;
            }
            if let Some(value) = self.realm().get_value(name) {
                return Ok(value);
            }
            if let Some(value) = self.global_this_property_value(name)? {
                return Ok(value);
            }
            return Err(RuntimeError {
                thrown: None,
                message: format!("ReferenceError: undefined identifier `{name}`"),
            });
        }
        if name == "this" {
            return self.this_value();
        }
        if self.is_global_lexical_binding(name)
            && let Some(cell) = self.realm_binding_cell(name)
        {
            return cell.read();
        }
        if !self.current_bytecode().global_scope
            && let Some(slot) = self.current_bytecode().local_slot(name)
            && self
                .current_bytecode()
                .local_is_sloppy_global_fallback(slot)
            && let Some(value) = self.local_slot_value(slot)
        {
            return Ok(value);
        }
        if let Some(value) = self.module_import_value(name) {
            return value;
        }
        if self.current_bytecode().global_scope
            && let Some(slot) = self.current_bytecode().local_slot(name)
            && self.current_bytecode().local_is_body_hoist_only(slot)
            && !self.current_bytecode().local_is_compiler_temporary(slot)
            && let Some(value) = self.global_this_property(name)
        {
            return Ok(value);
        }
        if let Some(value) = self.realm().get_value(name) {
            return Ok(value);
        }
        if let Some(value) = self.global_this_property_value(name)? {
            return Ok(value);
        }
        Err(RuntimeError {
            thrown: None,
            message: format!("ReferenceError: undefined identifier `{name}`"),
        })
    }

    /// Global object bindings use HasProperty, including the prototype chain.
    /// Get retains globalThis as receiver and invokes an inherited getter once.
    /// None means the name is unresolvable (typeof may then return undefined).
    pub(super) fn global_this_property_value(
        &mut self,
        name: &str,
    ) -> Result<Option<Value>, RuntimeError> {
        let Some(global_this) = self.cached_global_this() else {
            return Ok(None);
        };
        let global = Value::object(global_this);
        self.with_context(|env| {
            if !crate::property::has_property(global.clone(), env, name)? {
                return Ok(None);
            }
            property_value(global, name, env).map(Some)
        })
    }

    pub(super) fn load_new_target(&self) -> Value {
        if let Some(env) = self.owner_env_ref() {
            return env.lexical_new_target().unwrap_or(Value::undefined());
        }
        let prefix = self.top_prefix();
        match (prefix[0]).view() {
            crate::ValueView::Function(f) if f.lexical_this => f
                .lexical_call()
                .and_then(|owner| owner.new_target().cloned())
                .unwrap_or(Value::undefined()),
            crate::ValueView::Function(_) => prefix[2].clone(),
            _ => Value::undefined(),
        }
    }

    /// Reads an own property of the realm's `globalThis` object, if any.
    pub(super) fn global_this_property(&self, name: &str) -> Option<Value> {
        let global_this = self.cached_global_this()?;
        global_this
            .own_property(name)
            .map(|property| property.value)
    }

    fn has_realm_or_global_this_binding(&self, name: &str) -> bool {
        self.realm().contains(name) || self.global_this_property(name).is_some()
    }

    /// Whether `slot` can hold this frame's view of the global binding of its
    /// own name: the realm's cell for it, a global-code `var` hoist, or a
    /// sloppy assignment fallback. A global store refreshes only such slots;
    /// another local that merely shares the name is never touched.
    pub(super) fn is_global_mirror_slot(&self, slot: usize) -> bool {
        self.slot_is_realm_binding(slot)
            || self
                .current_bytecode()
                .locals
                .get(slot)
                .is_some_and(|local| {
                    !local.compiler_temporary
                        && (local.sloppy_global_fallback
                            || self.current_bytecode().global_scope
                                && self.current_bytecode().local_is_body_hoist_only(slot))
                })
    }

    /// After a global store, re-derives a frame copy of the binding held in
    /// `slot` (see [`Self::is_global_mirror_slot`]) from the canonical one: a
    /// cell is canonical already; a copy becomes the global object's own data
    /// property value, or is dropped when the store left none (a setter ran,
    /// a lexical took the write, or the property is an accessor), so loads
    /// resolve the binding again.
    pub(super) fn refresh_global_slot_copy(&mut self, slot: usize, name: &str) {
        let fresh = (!self.is_global_lexical_binding(name))
            .then(|| self.global_this_own_property(name))
            .flatten()
            .filter(|property| !property.is_accessor())
            .map(|property| property.value);
        match self.local_upvalue_cell(slot) {
            // The realm's own cell is the binding; an invalidated route
            // already makes loads resolve the current global.
            Some(cell)
                if self.is_realm_binding_cell(name, cell) || cell.object_route_is_invalidated() => {
            }
            Some(_) => {
                if let Some(fresh) = fresh {
                    let _ = self.store_local(slot, fresh);
                }
            }
            None => {
                if self.is_local_initialized(slot) {
                    self.set_local_opt(slot, fresh);
                }
            }
        }
    }

    /// Returns the full own-property descriptor of a `globalThis` property so
    /// callers can inspect attribute flags such as `writable`.
    /// The realm binding's current value for `name`, which is the authority a
    /// global read resolves to.
    pub(super) fn global_this_own_property(&self, name: &str) -> Option<Property> {
        let global_this = self.cached_global_this()?;
        global_this.own_property(name)
    }

    pub(super) fn local_slot_targets_non_writable_global(&self, slot: usize, name: &str) -> bool {
        let is_global_shadow = self.current_bytecode().global_scope
            && self.current_bytecode().local_is_body_hoist_only(slot)
            && !self.current_bytecode().local_is_compiler_temporary(slot);
        let is_sloppy_fallback = self
            .current_bytecode()
            .locals
            .get(slot)
            .is_some_and(|local| local.sloppy_global_fallback);
        (is_global_shadow || is_sloppy_fallback)
            && self
                .global_this_own_property(name)
                .is_some_and(|property| !property.writable)
    }

    fn parameter_binding_crosses_body_with(&self, bc: &super::ir::Bytecode, slot: usize) -> bool {
        bc.contains_direct_eval()
            && (bc.locals[slot].parameter || bc.binding_plan.arguments_slot == Some(slot))
            && !self.in_parameter_prologue()
            && bc
                .binding_plan
                .scopes
                .get(1)
                .is_some_and(|scope| scope.variable_target.0 == 1)
    }

    fn parameter_binding_crosses_body(&self, slot: usize) -> bool {
        self.parameter_binding_crosses_body_with(self.current_bytecode(), slot)
    }

    fn reference_binding_name(bytecode: &super::ir::Bytecode, slot: usize) -> &str {
        bytecode.binding_plan.local_bindings[slot]
            .map_or(bytecode.locals[slot].name.as_str(), |id| {
                bytecode.binding_plan.bindings[id.0].name.as_str()
            })
    }

    #[inline(always)]
    pub(super) fn load_local(&mut self, slot: usize) -> Result<Value, RuntimeError> {
        if self.slot_is_authoritative(slot) {
            if slot >= self.num_locals() {
                return Err(RuntimeError {
                    thrown: None,
                    message: "bytecode local index out of bounds".to_owned(),
                });
            }
            return match self.get_local(slot) {
                Some(value) => Ok(clone_local_value(value)),
                None => Err(RuntimeError {
                    thrown: None,
                    message: format!(
                        "ReferenceError: undefined identifier `{}`",
                        self.current_bytecode().locals[slot].name
                    ),
                }),
            };
        }
        self.load_local_slow(slot)
    }

    #[inline(never)]
    fn load_local_slow(&mut self, slot: usize) -> Result<Value, RuntimeError> {
        let bc = self.current_bytecode();
        if slot < 128
            && !self.has_global_binding_root()
            && (bc.binding_plan.indexed_cells & (1_u128 << slot)) != 0
            && let Some(cell) = self.local_upvalue_cell(slot)
        {
            crate::diagnostics::count!(indexed_cell_reads);
            return cell.read();
        }
        let local = &bc.locals[slot];
        if local.sloppy_global_fallback {
            let name = local.name.clone();
            return self.load_global(&name);
        }
        if bc.is_direct_eval_code()
            && local.hoisted
            && !local.compiler_temporary
            && self.scope_cursor().is_some()
        {
            let name = local.name.clone();
            return self.load_global(&name);
        }
        if (local.is_received_upvalue()
            && (bc.contains_direct_eval() || self.scope_cursor().is_some()))
            || self.parameter_binding_crosses_body_with(bc, slot)
        {
            let owner = self.clone_current_bytecode();
            let name = Self::reference_binding_name(&owner, slot);
            if let Some(reference) = self.resolve_scope_binding(name, self.execution_is_strict())? {
                return self.read_scope_binding(&reference);
            }
        }
        if self.slot_is_realm_binding(slot)
            && let Some(cell) = self.local_upvalue_cell(slot)
        {
            if !cell.object_route_is_invalidated() {
                return cell.read();
            }
            let name = self.current_bytecode().locals[slot].name.clone();
            return self.load_global(&name);
        }
        if self.has_global_binding_root()
            && self
                .current_bytecode()
                .locals
                .get(slot)
                .is_some_and(|local| local.hoisted && !local.parameter && !local.compiler_temporary)
        {
            let name = self.current_bytecode().locals[slot].name.clone();
            return self
                .read_global_binding(&name)?
                .ok_or_else(|| RuntimeError {
                    thrown: None,
                    message: format!("ReferenceError: undefined identifier `{name}`"),
                });
        }
        if self.current_bytecode().locals[slot].name != "this"
            && let Some(cell) = self.local_upvalue_cell(slot)
        {
            return cell.read();
        }
        if let Some(value) = self.upvalue_slot_value(slot) {
            return Ok(value);
        }
        if let Some(local) = self.current_bytecode().locals.get(slot)
            && local.is_received_upvalue()
            && let Some(value) = self.module_import_value(&local.name)
        {
            return value;
        }
        if slot >= self.num_locals() {
            return Err(RuntimeError {
                thrown: None,
                message: "bytecode local index out of bounds".to_owned(),
            });
        }
        match self.get_local(slot) {
            Some(value) => Ok(value.clone()),
            None => Err(RuntimeError {
                thrown: None,
                message: format!(
                    "ReferenceError: undefined identifier `{}`",
                    self.current_bytecode().locals[slot].name
                ),
            }),
        }
    }

    pub(super) fn local_slot_value(&self, slot: usize) -> Option<Value> {
        if let Some(cell) = self.local_upvalue_cell(slot) {
            return cell.value_if_initialized();
        }
        self.get_local(slot).cloned()
    }

    pub(super) fn upvalue_slot_value(&self, slot: usize) -> Option<Value> {
        self.local_upvalue_cell(slot)
            .and_then(BindingCell::value_if_initialized)
    }

    pub(super) fn load_local_or_undefined(&self, slot: usize) -> Result<Value, RuntimeError> {
        if let Some(value) = self.upvalue_slot_value(slot) {
            return Ok(value);
        }
        if let Some(local) = self.current_bytecode().locals.get(slot)
            && local.is_received_upvalue()
            && let Some(value) = self.module_import_value(&local.name)
        {
            return value;
        }
        if slot >= self.num_locals() {
            return Err(RuntimeError {
                thrown: None,
                message: "bytecode local index out of bounds".to_owned(),
            });
        }
        Ok(self.get_local(slot).cloned().unwrap_or(Value::undefined()))
    }

    #[inline(always)]
    pub(super) fn store_local(&mut self, slot: usize, value: Value) -> Result<(), RuntimeError> {
        if slot < 128 && (self.active.fast_store_locals & (1_u128 << slot)) != 0 {
            self.set_local(slot, value);
            return Ok(());
        }
        self.store_local_slow(slot, value)
    }

    #[inline(never)]
    fn store_local_slow(&mut self, slot: usize, value: Value) -> Result<(), RuntimeError> {
        if self.has_global_binding_root()
            && self
                .current_bytecode()
                .locals
                .get(slot)
                .is_some_and(|local| local.hoisted && !local.parameter && !local.compiler_temporary)
        {
            if !self.current_bytecode().locals[slot].hoisted_function {
                let strict = self.execution_is_strict();
                let res = {
                    let name = self.current_bytecode().locals[slot].name.clone();
                    self.try_store_realm_var_cell(slot, &name, &value, strict)
                };
                if let Some(result) = res {
                    return result;
                }
            }
            let name = self.current_bytecode().locals[slot].name.clone();
            if self.current_bytecode().locals[slot].hoisted_function
                && let Some(crate::ValueOwned::Object(global)) =
                    self.realm().global_this().map(crate::Value::into_owned)
            {
                let configurable = self
                    .owner_env_ref()
                    .is_none_or(|env| env.global_function_configurable());
                let property = match global.own_property(&name) {
                    Some(mut property) if !property.configurable => {
                        property.value = value.clone();
                        property
                    }
                    _ => Property::data(value.clone(), true, true, configurable),
                };
                global.define_property(name.clone(), property);
                self.realm().insert_value(name, value);
                return Ok(());
            }
            return self.store_global_binding(&name, value, self.execution_is_strict());
        }
        // Read only the `Copy` slot metadata up front so the hot local write
        // never clones the `Local` (its owned `name` would be a heap
        // allocation on every assignment); the binding name is resolved by
        // reference, and only on the cold capture/global-sync paths.
        let (mutable, from_env, hoisted, module_import) = {
            let local_meta =
                self.current_bytecode()
                    .locals
                    .get(slot)
                    .ok_or_else(|| RuntimeError {
                        thrown: None,
                        message: "bytecode local index out of bounds".to_owned(),
                    })?;
            (
                local_meta.mutable,
                local_meta.from_env,
                local_meta.hoisted,
                self.module_import_cell(&local_meta.name)
                    .zip(self.local_upvalue_cell(slot))
                    .is_some_and(|(import, selected)| import.ptr_eq(selected)),
            )
        };
        if module_import {
            return Err(RuntimeError {
                thrown: None,
                message: "TypeError: assignment to constant variable".to_owned(),
            });
        }
        let upvalue_initialized = self
            .local_upvalue_cell(slot)
            .is_some_and(BindingCell::is_initialized);
        if slot >= self.num_locals() {
            return Err(RuntimeError {
                thrown: None,
                message: "bytecode local index out of bounds".to_owned(),
            });
        }
        if !mutable && (self.is_local_initialized(slot) || upvalue_initialized) {
            return Err(RuntimeError {
                thrown: None,
                message: "TypeError: assignment to constant variable".to_owned(),
            });
        }
        let uses_shared_cell = if let Some(upvalue) = self.local_upvalue_cell(slot) {
            if upvalue.is_initialized() {
                upvalue.assign(value.clone(), self.execution_is_strict())?;
            } else {
                upvalue.initialize(value.clone())?;
            }
            true
        } else {
            false
        };
        // `shared_realm_cell` only matters through the first `syncs_global_var`
        // disjunct, which is unreachable when `hoisted` (its `!hoisted` term is
        // false) — skip the hash lookup entirely for the common hoisted-var
        // case instead of computing a value that can't affect the result.
        let syncs_global_var = if hoisted {
            self.current_bytecode().global_scope
                && self.current_bytecode().local_is_body_hoist_only(slot)
                && !self.current_bytecode().local_is_compiler_temporary(slot)
        } else {
            let shared_realm_cell = self.local_upvalue_cell(slot).is_some_and(|cell| {
                self.is_realm_binding_cell(&self.current_bytecode().locals[slot].name, cell)
            });
            (from_env && (!uses_shared_cell || shared_realm_cell))
                || (self.current_bytecode().global_scope
                    && self.current_bytecode().local_is_body_hoist_only(slot)
                    && !self.current_bytecode().local_is_compiler_temporary(slot))
        };
        if uses_shared_cell {
            self.clear_local_slot(slot);
        } else if syncs_global_var {
            self.set_local(slot, value.clone());
        } else {
            self.set_local(slot, value);
            return Ok(());
        }
        let global_this = if syncs_global_var {
            self.cached_global_this()
        } else {
            None
        };
        if let Some(global_this) = global_this {
            // A plain writable data property (the common case for a hoisted
            // `var`'s global slot) is a single hashed lookup here instead of
            // the `has_own_property` existence check plus a second hashed
            // `set()` lookup; accessors and non-existent/read-only properties
            // fall back to the original two-lookup path unchanged.
            match global_this.write_existing_own_data_property(
                &self.current_bytecode().locals[slot].name,
                &value,
            ) {
                OwnDataPropertyWrite::Written => {
                    let name = self.current_bytecode().locals[slot].name.clone();
                    if self.realm().contains(&name) {
                        self.realm().insert_value(name, value);
                    }
                }
                OwnDataPropertyWrite::ReadOnly => {}
                OwnDataPropertyWrite::NeedsSlowPath => {
                    if global_this.has_own_property(&self.current_bytecode().locals[slot].name) {
                        let name = self.current_bytecode().locals[slot].name.clone();
                        global_this.set(name.clone(), value.clone());
                        if self.realm().contains(&name) {
                            self.realm().insert_value(name, value);
                        }
                    }
                }
            }
        }
        Ok(())
    }

    #[inline(always)]
    pub(super) fn assign_local(&mut self, slot: usize, value: Value) -> Result<(), RuntimeError> {
        if (self.current_bytecode().locals[slot].is_received_upvalue()
            && (self.current_bytecode().contains_direct_eval() || self.scope_cursor().is_some()))
            || self.parameter_binding_crosses_body(slot)
        {
            let owner = self.clone_current_bytecode();
            let name = Self::reference_binding_name(&owner, slot);
            if let Some(reference) = self.resolve_scope_binding(name, self.execution_is_strict())? {
                return self.assign_scope_binding(&reference, value, self.execution_is_strict());
            }
        }
        if slot < 128 && (self.active.fast_assign_locals & (1_u128 << slot)) != 0 {
            self.set_local(slot, value);
            return Ok(());
        }
        self.assign_local_slow(slot, value)
    }

    #[inline(never)]
    fn assign_local_slow(&mut self, slot: usize, value: Value) -> Result<(), RuntimeError> {
        if slot < 128
            && self.active.initialized_mutable_slots & (1_u128 << slot) != 0
            && let Some(cell) = self.local_upvalue_cell(slot)
        {
            cell.replace_initialized_mutable(value);
            return Ok(());
        }
        if self.slot_is_authoritative(slot)
            && self
                .current_bytecode()
                .locals
                .get(slot)
                .is_some_and(|local| local.mutable)
        {
            if slot >= self.num_locals() {
                return Err(RuntimeError {
                    thrown: None,
                    message: "bytecode local index out of bounds".to_owned(),
                });
            }
            if self.is_local_initialized(slot) {
                self.set_local(slot, value);
                return Ok(());
            }
            return Err(RuntimeError {
                thrown: None,
                message: format!(
                    "ReferenceError: undefined identifier `{}`",
                    self.current_bytecode().locals[slot].name
                ),
            });
        }
        if let Some(cell) = self.local_upvalue_cell(slot) {
            let name = &self.current_bytecode().locals[slot].name;
            if self
                .module_import_cell(name)
                .is_some_and(|import| import.ptr_eq(cell))
            {
                return Err(RuntimeError {
                    thrown: None,
                    message: "TypeError: assignment to constant variable".into(),
                });
            }
            // Assignment checks state/policy without reading a lazy value.
            cell.check_assignment(self.execution_is_strict())?;
            return self.store_local(slot, value);
        }
        if self.is_local_initialized(slot) {
            self.store_local(slot, value)
        } else {
            Err(RuntimeError {
                thrown: None,
                message: format!(
                    "ReferenceError: undefined identifier `{}`",
                    self.current_bytecode().locals[slot].name
                ),
            })
        }
    }

    #[inline(always)]
    pub(super) fn slot_is_realm_binding(&self, slot: usize) -> bool {
        slot < u128::BITS as usize && self.active.realm_binding_slots & (1_u128 << slot) != 0
    }

    pub(super) fn store_local_or_global_sloppy(
        &mut self,
        slot: usize,
        name: &str,
        value: Value,
    ) -> Result<(), RuntimeError> {
        if let Some(reference) = self.resolve_scope_binding(name, false)? {
            return self.assign_scope_binding(&reference, value, false);
        }
        // Host script entry can add a global lexical after this bytecode was
        // compiled. Its canonical cell wins over the sloppy fallback slot;
        // publishing an object-cache value cannot assign a declarative.
        if self.is_global_lexical_binding(name) {
            return self.store_global_binding(name, value, false);
        }

        if self.has_module_import(name) {
            return Err(RuntimeError {
                thrown: None,
                message: "TypeError: assignment to constant variable".to_owned(),
            });
        }
        let is_sloppy_global_fallback = self
            .current_bytecode()
            .locals
            .get(slot)
            .is_some_and(|local| local.sloppy_global_fallback);
        if is_sloppy_global_fallback
            && self.is_local_initialized(slot)
            && let Some(crate::ValueOwned::Object(global_this)) =
                self.realm().global_this().map(crate::Value::into_owned)
        {
            match global_this.write_existing_own_data_property(name, &value) {
                OwnDataPropertyWrite::Written => {
                    if !self.replace_existing_realm(name, value.clone()) {
                        self.realm().insert_value(name.to_owned(), value.clone());
                    }
                    if self.local_upvalue_cell(slot).is_some() {
                        self.clear_local_slot(slot);
                    } else {
                        self.set_local(slot, value);
                    }
                    return Ok(());
                }
                OwnDataPropertyWrite::ReadOnly => return Ok(()),
                OwnDataPropertyWrite::NeedsSlowPath => {}
            }
        }
        if is_sloppy_global_fallback {
            return self.store_bound_global(Some(slot), name, value, false);
        }
        if slot >= self.num_locals() {
            return Err(RuntimeError {
                thrown: None,
                message: "bytecode local index out of bounds".to_owned(),
            });
        }
        if self.is_local_initialized(slot) {
            if self.has_realm_or_global_this_binding(name) {
                self.store_global_binding(name, value.clone(), false)?;
                self.mirror_global_write_in_slot(slot, value)?;
            } else {
                self.store_local(slot, value)?;
            }
            Ok(())
        } else {
            self.store_global_sloppy(name, value)?;
            self.record_sloppy_global_name(name);
            let global_value = self.load_global(name)?;
            self.set_local(slot, global_value);
            Ok(())
        }
    }

    /// After a sloppy global write already reached the global binding,
    /// mirrors it into the fallback slot. A captured realm cell whose object
    /// route was invalidated (deleted or replaced by an accessor) no longer
    /// names that binding: loads already fall through to the current global,
    /// so the stale cell is left untouched rather than written a second time.
    fn mirror_global_write_in_slot(
        &mut self,
        slot: usize,
        value: Value,
    ) -> Result<(), RuntimeError> {
        if self
            .local_upvalue_cell(slot)
            .is_some_and(BindingCell::object_route_is_invalidated)
        {
            return Ok(());
        }
        self.store_local(slot, value)
    }

    pub(super) fn clear_local(&mut self, slot: usize) -> Result<(), RuntimeError> {
        if slot >= self.num_locals() {
            return Err(RuntimeError {
                thrown: None,
                message: "bytecode local index out of bounds".into(),
            });
        }
        let refresh_upvalue = self
            .current_bytecode()
            .locals
            .get(slot)
            .is_some_and(|local| !local.is_received_upvalue())
            && self.local_upvalue_cell(slot).is_some_and(|cell| {
                let name = &self.current_bytecode().locals[slot].name;
                cell.is_initialized()
                    && !self.is_realm_binding_cell(name, cell)
                    && !self
                        .module_live_binding_cell(name)
                        .is_some_and(|canonical| canonical.ptr_eq(cell))
            });
        self.clear_local_slot(slot);
        if refresh_upvalue
            && let Some(cold) = self.top_header_mut().cold.as_deref_mut()
            && let Some(upvalue) = cold.local_upvalues.get_mut(slot)
        {
            *upvalue = upvalue.as_ref().map(BindingCell::fresh_uninitialized);
        }
        Ok(())
    }

    pub(super) fn define_global_var(
        &mut self,
        name: String,
        value: Value,
    ) -> Result<(), RuntimeError> {
        let Some(global_this) = self.cached_global_this() else {
            return Err(RuntimeError {
                thrown: None,
                message: "global object binding is missing".to_owned(),
            });
        };
        if global_this.has_own_property(&name) {
            global_this.set(name.clone(), value.clone());
            let value = global_this
                .own_property(&name)
                .map(|property| property.value)
                .unwrap_or(value);
            self.realm().insert_value(name.clone(), value);
            self.clear_global_var_local(&name);

            return Ok(());
        }
        global_this.define_property(
            name.clone(),
            Property::data(value.clone(), true, true, false),
        );
        self.realm().insert_value(name.clone(), value);
        self.clear_global_var_local(&name);

        Ok(())
    }

    fn clear_global_var_local(&mut self, name: &str) {
        if !self.current_bytecode().global_scope {
            return;
        }
        let Some(slot) = self.current_bytecode().local_slot(name) else {
            return;
        };
        if self.current_bytecode().local_is_body_hoist_only(slot) {
            self.clear_local_slot(slot);
        }
    }

    /// `delete identifier` in non-strict mode (sloppy): attempts to delete the
    /// binding. Declared variables (var/let/const/function in any scope) cannot
    /// be deleted (returns false). Global properties on `globalThis` that are
    /// configurable can be deleted (returns true). A non-existent binding also
    /// returns true.
    pub(super) fn delete_ident(&mut self, name: &str) -> Result<bool, RuntimeError> {
        if let Some(reference) = self.resolve_scope_binding(name, false)? {
            return self.with_context(|env| reference.delete(env));
        }
        if self.prepare_scope_cursor().is_some() {
            return Ok(true);
        }
        // Deletion asks whether a declarative binding exists, without GetValue.
        // TDZ and cell authority must not turn that location into absence.
        let owner = self.clone_current_bytecode();
        let mut scope = owner
            .binding_plan
            .pc_scopes
            .get(self.ip().saturating_sub(1))
            .copied();
        while let Some(id) = scope {
            let descriptor = &owner.binding_plan.scopes[id.0];
            if descriptor.lookup.contains_key(name) {
                return Ok(false);
            }
            scope = descriptor.parent;
        }
        if let Some(slot) = owner.local_slot(name)
            && owner.locals[slot].is_received_upvalue()
            && self.local_upvalue_cell(slot).is_some_and(|cell| {
                cell.metadata().kind != crate::binding::BindingKind::ObjectStorage
            })
        {
            return Ok(false);
        }
        let deleted = (|| {
            let is_sloppy_global = self
                .current_bytecode()
                .sloppy_global_assignment_names()
                .contains(&name.to_owned());
            // Local scope bindings (var/let/const/param) are never deletable,
            // but sloppy global assignments that happen to occupy a local slot
            // are configurable properties on globalThis and CAN be deleted.
            if !is_sloppy_global {
                if let Some(slot) = self.current_bytecode().local_slot(name) {
                    if self.is_local_initialized(slot) {
                        return false;
                    }
                }
                // Non-global frame locals (e.g. captured from outer function scope)
                // are also undeletable.
            }
            // For globals, check the globalThis property descriptor. Only
            // configurable properties (bare assignments like `x = 1`) can be
            // deleted. `var` declarations are non-configurable.
            let Some(global_this) = self.cached_global_this() else {
                return true;
            };
            if !global_this.has_own_property(name) {
                // Name exists in realm but not on globalThis — it's a lexical
                // binding from a script-level `let`/`const`; undeletable.
                if self.realm().contains(name) {
                    return false;
                }
                return true;
            }
            let deleted = global_this.delete_own_property(name);
            if deleted {
                self.remove_realm(name);
                // Clear the cached local slot if the sloppy global was mirrored there.
                if let Some(slot) = self.current_bytecode().local_slot(name) {
                    self.clear_local_slot(slot);
                    if let Some(cold) = self.top_header_mut().cold.as_deref_mut()
                        && let Some(upvalue) = cold.local_upvalues.get_mut(slot)
                    {
                        *upvalue = None;
                    }
                }
            }
            deleted
        })();
        Ok(deleted)
    }

    pub(super) fn record_sloppy_global_name(&mut self, name: &str) {
        if !self
            .sloppy_global_names()
            .iter()
            .any(|existing| existing == name)
        {
            self.cold_mut().sloppy_global_names.push(name.to_owned());
        }
    }

    /// Replaces each captured loop binding with a fresh per-iteration cell.
    pub(super) fn fresh_iteration_scope(&mut self, slots: &[usize]) {
        for &slot in slots {
            let has_cell = self
                .cold()
                .and_then(|cold| cold.local_upvalues.get(slot))
                .is_some_and(Option::is_some);
            if !has_cell {
                continue;
            }
            if let Some(cold) = self.top_header_mut().cold.as_deref_mut()
                && let Some(upvalue) = cold.local_upvalues.get_mut(slot)
            {
                *upvalue = upvalue.as_ref().map(BindingCell::fresh_for_iteration);
            }
            self.clear_local_slot(slot);
        }
    }

    pub(super) fn drain_promise_jobs(&mut self) -> Result<(), RuntimeError> {
        let mut env = self.context();
        crate::promise::drain_promise_jobs(&mut env)?;
        Ok(())
    }
}

/// Clones a slot value, keeping the four immediate variants off the general
/// `Value::clone` path so a local read never reaches refcount code it cannot
/// need. Shared with the interpreter's inline `LoadLocal` fast path.
#[cfg_attr(debug_assertions, inline(never))]
#[cfg_attr(not(debug_assertions), inline(always))]
pub(super) fn clone_local_value(value: &Value) -> Value {
    super::frame_bank::clone_value_fast(value)
}
