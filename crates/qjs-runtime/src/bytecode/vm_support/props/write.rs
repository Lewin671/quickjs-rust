use crate::value::OwnDataPropertyWrite;
use crate::{PropertyKey, RuntimeError, Value, symbol};

use super::chain::{delete_property_key, prototype_chain_has_proxy};
use crate::bytecode::ir::NamedPropertyCache;
use crate::bytecode::named_property_cache::ReadOutcome;
use crate::bytecode::vm::Vm;
use crate::bytecode::vm::accessor_ops::PropertyWrite;
use crate::bytecode::vm_set::property_set_uses_setter;

impl Vm<'_, '_> {
    /// Stores a statically named property, reusing the paired read cache only
    /// after it has proved an ordinary own data-property slot.
    pub(in crate::bytecode) fn set_named_prop(
        &mut self,
        object: Value,
        value: Value,
        key_str: &str,
        key: &crate::property::atom::Atom,
        cache: Option<&NamedPropertyCache>,
        is_strict: bool,
    ) -> Result<PropertyWrite, RuntimeError> {
        if !self.is_global_object(&object)
            && let Some(receiver) = object.as_ordinary_object()
        {
            let _ = key_str;
            if let Some(result) = cache
                .and_then(|cache| cache.write_in_domain(self.realm().atoms(), receiver, &value))
            {
                match result {
                    OwnDataPropertyWrite::Written => {
                        return Ok(PropertyWrite::Done(value));
                    }
                    OwnDataPropertyWrite::ReadOnly => {
                        if is_strict {
                            return Err(RuntimeError::type_error("cannot set property"));
                        }
                        return Ok(PropertyWrite::Done(value));
                    }
                    OwnDataPropertyWrite::NeedsSlowPath => {}
                }
            }
            if let Some(property) = cache.and_then(|cache| cache.hot_mono_accessor(&object))
                && let Some(setter) = Self::admitted_setter(&property, &object)
            {
                return Ok(PropertyWrite::Setter(setter, value));
            }
            let before = cache.and_then(|cache| cache.before_write_version(receiver));
            let write = receiver.write_or_create_data_key(key, &value, false);
            match write.result {
                OwnDataPropertyWrite::Written => {
                    if let (Some(cache), Some(slot)) = (cache, write.cache_slot) {
                        cache.record_data_slot(
                            receiver,
                            key,
                            slot,
                            before,
                            write.created,
                            Some(self.realm().atoms()),
                        );
                    }
                    return Ok(PropertyWrite::Done(value));
                }
                OwnDataPropertyWrite::ReadOnly => {
                    if is_strict {
                        return Err(RuntimeError::type_error("cannot set property"));
                    }
                    return Ok(PropertyWrite::Done(value));
                }
                OwnDataPropertyWrite::NeedsSlowPath => {
                    // An accessor, or a chain that only [[Set]] can walk.
                    let domain = Some(self.realm().atoms());
                    let found = match cache {
                        Some(cache) => cache.read_outcome_after_data_miss(&object, key, domain),
                        None => Self::ordinary_accessor(&object, key.js_string())
                            .map(ReadOutcome::Accessor),
                    };
                    if let Some(ReadOutcome::Accessor(property)) = found
                        && let Some(setter) = Self::admitted_setter(&property, &object)
                    {
                        return Ok(PropertyWrite::Setter(setter, value));
                    }
                }
            }
        }
        self.set_property_value(
            object,
            PropertyKey::String(key.js_string().clone()),
            value,
            is_strict,
        )
        .map(PropertyWrite::Done)
    }

    /// `store_global_binding`'s data-property write for a hoisted global
    /// var whose slot holds the realm's own cell for it: the global object's
    /// property is written by name and the cell through its handle, with no
    /// realm-table lookup while the table's generation is the one the slot
    /// was derived at, and one lookup of this name otherwise; either proves
    /// the cell is still the realm's for `name` (so no global lexical shares
    /// it). Never allocates the name. `None` leaves anything else to the
    /// by-name path.
    pub(in crate::bytecode) fn try_store_realm_var_cell(
        &mut self,
        slot: usize,
        name: &str,
        value: &Value,
        is_strict: bool,
    ) -> Option<Result<(), RuntimeError>> {
        if !self.slot_is_realm_binding(slot) {
            return None;
        }
        let cell = self.local_upvalue_cell(slot)?.clone();
        if cell.metadata().kind != crate::binding::BindingKind::ObjectStorage
            || self.realm().binding_cells().generation() != self.active.realm_binding_generation
                && !self
                    .realm_binding_cell(name)
                    .is_some_and(|canonical| canonical.ptr_eq(&cell))
        {
            return None;
        }
        let Some(crate::ValueOwned::Object(global_this)) =
            self.realm().global_this().map(crate::Value::into_owned)
        else {
            return None;
        };
        match global_this.write_existing_own_data_property(name, value) {
            OwnDataPropertyWrite::Written => {
                cell.publish_object_value(value.clone());
                Some(Ok(()))
            }
            OwnDataPropertyWrite::ReadOnly if is_strict => Some(Err(RuntimeError::type_error_fmt(
                format_args!("Cannot assign to read only property '{name}'"),
            ))),
            OwnDataPropertyWrite::ReadOnly => Some(Ok(())),
            OwnDataPropertyWrite::NeedsSlowPath => None,
        }
    }

    pub(in crate::bytecode) fn symbol_primitive_set_fails(
        &mut self,
        object: &Value,
        key: &crate::PropertyKey,
    ) -> bool {
        let Some(symbol_object) = object.as_object() else {
            return false;
        };
        if !symbol::is_symbol_primitive(symbol_object) {
            return false;
        }
        if matches!(
            key,
            crate::PropertyKey::String(_) | crate::PropertyKey::Index(_)
        ) {
            return false;
        }
        let env = self.context();
        if property_set_uses_setter(object, key, &env) {
            return false;
        }
        // A Proxy anywhere in the prototype chain may carry a `set` trap that
        // `property_set_uses_setter` cannot inspect; the assignment must still
        // be attempted so the trap observes it. Only a plain data write onto the
        // Symbol primitive is the silent no-op (strict TypeError).
        !crate::constructor_named_prototype(&env, "Symbol").is_some_and(|prototype| {
            prototype_chain_has_proxy(Some(crate::Prototype::Object(prototype)))
        })
    }

    pub(in crate::bytecode) fn delete_prop(
        &mut self,
        obj_reg: u16,
        key_reg: u16,
        is_strict: bool,
    ) -> Result<Value, RuntimeError> {
        let key_value = self.take_reg(key_reg);
        let object = self.take_reg(obj_reg);
        let key = self.coerce_property_key(key_value)?;
        let result = self.with_context(|env| delete_property_key(object, &key, env))?;
        if is_strict && matches!(result.view(), crate::ValueView::Boolean(false)) {
            return Err(RuntimeError::msg(
                "cannot delete non-configurable property in strict mode",
            ));
        }
        Ok(result)
    }

    pub(in crate::bytecode) fn store_global_strict(
        &mut self,
        name: &str,
        value: Value,
    ) -> Result<(), RuntimeError> {
        if let Some(reference) = self.resolve_scope_binding(name, true)? {
            return self.assign_scope_binding(&reference, value, true);
        }
        if self.has_global_binding_root() {
            return self.store_global_binding(name, value, true);
        }
        if self.has_module_import(name) {
            return Err(RuntimeError::type_error("assignment to constant variable"));
        }
        let slot = self
            .current_bytecode()
            .local_slot(name)
            .filter(|&slot| self.is_global_mirror_slot(slot));
        self.store_bound_global(slot, name, value, true)
    }

    /// The global store every interpreter path takes once no scope, module
    /// import or binding root intercepts `name`. A realm var slot whose cell
    /// provably still names an own writable data property of the global
    /// object (no global lexical can share the name) is written through that
    /// cell; anything else is the exact
    /// [`crate::binding::set_bound_global`]. Either way a frame copy of the
    /// binding in `slot` is then refreshed so later loads see the canonical
    /// binding.
    pub(in crate::bytecode) fn store_bound_global(
        &mut self,
        slot: Option<usize>,
        name: &str,
        value: Value,
        strict: bool,
    ) -> Result<(), RuntimeError> {
        if let Some(slot) = slot
            && let Some(result) = self.try_store_realm_var_cell(slot, name, &value, strict)
        {
            self.clear_local_slot(slot);
            return result;
        }
        let result = self.store_global_binding(name, value, strict);
        if let Some(slot) = slot {
            self.refresh_global_slot_copy(slot, name);
        }
        result
    }

    /// Resolves the local slot by name before delegating. Used only by
    /// callers without a compile-time-known slot (indirect/dynamic paths);
    /// the compiled `Op::StoreGlobalSloppy { slot, .. }` dispatch already
    /// knows the slot and calls [`Self::store_global_sloppy_at_slot`]
    /// directly instead, skipping this name-table hash lookup.
    pub(in crate::bytecode) fn store_global_sloppy(
        &mut self,
        name: &str,
        value: Value,
    ) -> Result<(), RuntimeError> {
        let slot = self.current_bytecode().local_slot(name);
        self.store_global_sloppy_with_slot(slot, name, value)
    }

    /// A hoisted global `var`'s slot is known at compile time (the emitting
    /// branch only fires when the name is already in the bytecode's hoisted
    /// set), so `Op::StoreGlobalSloppy { slot, name }` carries it directly —
    /// this skips the `bytecode.local_slot(name)` hash lookup that
    /// [`Self::store_global_sloppy`] still has to perform for callers without
    /// a pre-resolved slot.
    pub(in crate::bytecode) fn store_global_sloppy_at_slot(
        &mut self,
        slot: usize,
        name: &str,
        value: Value,
    ) -> Result<(), RuntimeError> {
        self.store_global_sloppy_with_slot(Some(slot), name, value)
    }

    fn store_global_sloppy_with_slot(
        &mut self,
        slot: Option<usize>,
        name: &str,
        value: Value,
    ) -> Result<(), RuntimeError> {
        if let Some(reference) = self.resolve_scope_binding(name, false)? {
            return self.assign_scope_binding(&reference, value, false);
        }
        if self.has_global_binding_root() {
            if let Some(slot) = slot
                && let Some(result) = self.try_store_realm_var_cell(slot, name, &value, false)
            {
                return result;
            }
            return self.store_global_binding(name, value, false);
        }
        if self.has_module_import(name) {
            return Err(RuntimeError::type_error("assignment to constant variable"));
        }
        let slot = slot.filter(|&slot| self.is_global_mirror_slot(slot));
        self.store_bound_global(slot, name, value, false)
    }
}
