//! Store ICs reuse live slots or a string-only old-layout to new-layout append.
//! Set-add additionally guards the transitive prototype validity generation.
use super::*;
use crate::value::layout::AppendRecipe;
#[derive(Debug)]
pub(super) struct AddEntry {
    recipe: AppendRecipe,
    validity: Option<StructuralDependency>,
}
impl CacheData {
    /// Snapshot only when this site can use the old-layout append proof.
    pub(in crate::bytecode) fn before_write_version(
        &self,
        object: &ObjectRef,
    ) -> Option<LayoutVersion> {
        if matches!(self.state.borrow().entries, Entries::Mega) {
            return None;
        }
        object.with_named(|store| store.domain().ic_policy().enabled.then(|| store.version()))
    }

    #[cold]
    #[inline(never)]
    pub(in crate::bytecode) fn record_data_slot(
        &self,
        object: &ObjectRef,
        key: &KeyLease,
        slot: usize,
        before: Option<LayoutVersion>,
        created: bool,
        site_domain: Option<&AtomDomain>,
    ) {
        let target = NamedTarget::Object(object);
        self.record_resolution(
            target,
            key.js_string(),
            &Resolution {
                probe: Probe::Data {
                    slot: slot as u32,
                    writable: true,
                },
                holder: None,
                inherited: false,
                first_holder: false,
            },
            site_domain,
        );
        if !created || !target.policy().enabled || object.named_kind() != Some(0) {
            return;
        }
        let Some(before) = before else {
            return;
        };
        let validity = if target.prototype().is_some() {
            let Some(validity) = target.chain_dependency() else {
                return;
            };
            Some(validity)
        } else {
            None
        };
        if let Some(recipe) = object.with_named(|s| s.append_recipe(before, slot)) {
            let boxed = Box::new(AddEntry { recipe, validity });
            if self.first_add.get().is_none() {
                let _ = self.first_add.set(boxed);
                self.first_add_active.set(true);
            } else {
                self.first_add_active.set(false);
                self.state.borrow_mut().add = Some(boxed);
            }
        }
    }
    #[cfg(test)]
    pub(in crate::bytecode) fn write_number(&self, object: &ObjectRef, number: f64) -> bool {
        if let Some(entry) = self.hot_mono() {
            return object.with_named_mut(|store| {
                entry.flags & (7 | OWN | WRITABLE | WRITE_FORBIDDEN) == DATA | OWN | WRITABLE
                    && store.matches_own_version(&entry.version)
                    && store.overwrite_guarded_number(entry.slot as usize, number)
            });
        }
        self.write_number_other(object, number)
    }
    #[cfg(test)]
    #[cold]
    #[inline(never)]
    fn write_number_other(&self, object: &ObjectRef, number: f64) -> bool {
        let state = self.state.borrow();
        object.with_named_mut(|store| {
            let entry = match &state.entries {
                Entries::MonoFirst | Entries::Mono(_) => {
                    state.entries.mono(&self.first).expect("mono")
                }
                Entries::Poly(entries) => {
                    let Some(entry) = entries
                        .iter()
                        .find(|entry| store.matches_own_version(&entry.version))
                    else {
                        return false;
                    };
                    entry
                }
                Entries::SharedOwnPoly(poly) => {
                    let Some(entry) = poly
                        .entries
                        .iter()
                        .find(|entry| store.matches_own_version(&entry.version))
                    else {
                        return false;
                    };
                    entry
                }
                _ => return false,
            };
            entry.flags & (7 | OWN | WRITABLE | WRITE_FORBIDDEN) == DATA | OWN | WRITABLE
                && store.matches_own_version(&entry.version)
                && store.overwrite_guarded_number(entry.slot as usize, number)
        })
    }
    #[cfg(test)]
    pub(in crate::bytecode) fn write_value(
        &self,
        value: &Value,
        new: &Value,
    ) -> Option<OwnDataPropertyWrite> {
        value.with_named_target(|t| {
            if let Some(entry) = self.hot_mono()
                && entry.flags & (7 | OWN | WRITABLE | WRITE_FORBIDDEN) == DATA | OWN | WRITABLE
                && let Some(result) = t.write_matched_data(&entry.version, entry.slot, new)
            {
                return Some(result);
            }
            self.write_target(t, new, true)
        })?
    }
    #[inline(always)]
    pub(super) fn hot_add(&self) -> Option<&AddEntry> {
        if self.first_add_active.get() {
            self.first_add.get().map(Box::as_ref)
        } else {
            None
        }
    }

    #[inline]
    fn try_apply_hot_add_owned(
        &self,
        object: &ObjectRef,
        value: Value,
    ) -> Result<OwnDataPropertyWrite, Value> {
        let Some(add) = self.hot_add() else {
            return Err(value);
        };
        if object.named_kind() != Some(0)
            || !object.is_extensible()
            || !add
                .validity
                .as_ref()
                .is_none_or(StructuralDependency::is_valid)
        {
            return Err(value);
        }
        let mut cell = Some(value);
        let ok = object.with_named_mut(|store| {
            let val = cell.take().expect("owned add value");
            match add.recipe.apply_owned(store, val) {
                Ok(()) => true,
                Err(restored) => {
                    cell = Some(restored);
                    false
                }
            }
        });
        if ok {
            object.note_cached_append(add.recipe.is_index());
            Ok(OwnDataPropertyWrite::Written)
        } else {
            Err(cell.unwrap_or(Value::Undefined))
        }
    }

    #[inline(never)]
    fn write_target(
        &self,
        target: NamedTarget<'_>,
        value: &Value,
        allow_add: bool,
    ) -> Option<OwnDataPropertyWrite> {
        let state = self.state.borrow();
        if let NamedTarget::Object(object) = target {
            let mut appended = None;
            let result = object.with_named_mut(|store| {
                let entry = match &state.entries {
                    Entries::MonoFirst | Entries::Mono(_) => state.entries.mono(&self.first),
                    Entries::Poly(es) => es.iter().find(|e| store.matches_own_version(&e.version)),
                    Entries::SharedOwnPoly(poly) => poly
                        .entries
                        .iter()
                        .find(|e| store.matches_own_version(&e.version)),
                    _ => None,
                };
                if let Some(e) = entry
                    && e.flags & (7 | OWN | WRITE_FORBIDDEN) == DATA | OWN
                    && store.matches_own_version(&e.version)
                {
                    if e.flags & WRITABLE == 0 {
                        return Some(OwnDataPropertyWrite::ReadOnly);
                    }
                    return store
                        .overwrite_guarded_data(e.slot as usize, value.clone())
                        .then_some(OwnDataPropertyWrite::Written);
                }
                if !allow_add {
                    return None;
                }
                let add = state
                    .add
                    .as_deref()
                    .or_else(|| self.first_add.get().map(Box::as_ref))?;
                if object.named_kind() != Some(0)
                    || !object.is_extensible()
                    || !add
                        .validity
                        .as_ref()
                        .is_none_or(StructuralDependency::is_valid)
                {
                    return None;
                }
                if !add.recipe.apply(store, value.clone()) {
                    return None;
                }
                appended = Some(add.recipe.is_index());
                Some(OwnDataPropertyWrite::Written)
            });
            if let Some(index) = appended {
                object.note_cached_append(index);
            }
            return result;
        }
        let entry = state.entries.find(target, &self.first)?;
        if entry.flags & (7 | OWN | WRITE_FORBIDDEN) != DATA | OWN {
            return None;
        }
        if entry.flags & WRITABLE == 0 {
            return Some(OwnDataPropertyWrite::ReadOnly);
        }
        target.write_matched_data(&entry.version, entry.slot, value)
    }

    #[inline(never)]
    fn write_object_other_owned(
        &self,
        object: &ObjectRef,
        value: Value,
    ) -> Result<OwnDataPropertyWrite, Value> {
        let state = self.state.borrow();
        let mut appended = None;
        let mut cell = Some(value);
        let ok = object.with_named_mut(|store| {
            let entry = match &state.entries {
                Entries::MonoFirst | Entries::Mono(_) => state.entries.mono(&self.first),
                Entries::Poly(es) => es.iter().find(|e| store.matches_own_version(&e.version)),
                Entries::SharedOwnPoly(poly) => poly
                    .entries
                    .iter()
                    .find(|e| store.matches_own_version(&e.version)),
                _ => None,
            };
            if let Some(e) = entry
                && e.flags & (7 | OWN | WRITABLE | WRITE_FORBIDDEN) == DATA | OWN | WRITABLE
                && store.matches_own_version(&e.version)
            {
                let val = cell.take().expect("owned poly write value");
                if store.overwrite_guarded_data(e.slot as usize, val) {
                    return true;
                }
                return false;
            }
            let Some(add) = state
                .add
                .as_deref()
                .or_else(|| self.first_add.get().map(Box::as_ref))
            else {
                return false;
            };
            if object.named_kind() != Some(0)
                || !object.is_extensible()
                || !add
                    .validity
                    .as_ref()
                    .is_none_or(StructuralDependency::is_valid)
            {
                return false;
            }
            let val = cell.take().expect("owned add value");
            match add.recipe.apply_owned(store, val) {
                Ok(()) => {
                    appended = Some(add.recipe.is_index());
                    true
                }
                Err(restored) => {
                    cell = Some(restored);
                    false
                }
            }
        });
        if let Some(index) = appended {
            object.note_cached_append(index);
        }
        if ok {
            Ok(OwnDataPropertyWrite::Written)
        } else {
            Err(cell.unwrap_or(Value::Undefined))
        }
    }

    #[inline(always)]
    pub(in crate::bytecode) fn write_in_domain(
        &self,
        domain: &AtomDomain,
        object: &ObjectRef,
        value: &Value,
    ) -> Option<OwnDataPropertyWrite> {
        let expected_id = self.mono_layout_id.get();
        if expected_id != 0 {
            let raw = self.mono_slot_flags.get();
            if (raw & MONO_WRITABLE_BIT) != 0
                && object.write_shared_slot_by_id_ref(
                    domain,
                    expected_id,
                    (raw & MONO_SLOT_MASK) as usize,
                    value,
                )
            {
                return Some(OwnDataPropertyWrite::Written);
            }
        }
        if self.first_add_active.get()
            && let Ok(written) = self.try_apply_hot_add_owned(
                object,
                crate::bytecode::vm_bindings::clone_local_value(value),
            )
        {
            return Some(written);
        }
        self.write_target(NamedTarget::Object(object), value, true)
    }

    #[cfg(test)]
    #[inline(always)]
    pub(in crate::bytecode) fn write(
        &self,
        object: &ObjectRef,
        _name: &str,
        value: &Value,
    ) -> Option<OwnDataPropertyWrite> {
        if let Some(entry) = self.hot_mono()
            && entry.flags & (7 | OWN | WRITABLE | WRITE_FORBIDDEN) == DATA | OWN | WRITABLE
            && let Some(result) =
                NamedTarget::Object(object).write_matched_data(&entry.version, entry.slot, value)
        {
            return Some(result);
        }
        if self.first_add_active.get()
            && let Ok(written) = self.try_apply_hot_add_owned(
                object,
                crate::bytecode::vm_bindings::clone_local_value(value),
            )
        {
            return Some(written);
        }
        self.write_target(NamedTarget::Object(object), value, true)
    }

    #[inline(always)]
    pub(in crate::bytecode) fn write_owned_in_domain(
        &self,
        domain: &AtomDomain,
        object: &ObjectRef,
        value: Value,
    ) -> Result<OwnDataPropertyWrite, Value> {
        let expected_id = self.mono_layout_id.get();
        let value = if expected_id != 0 {
            let raw = self.mono_slot_flags.get();
            if (raw & MONO_WRITABLE_BIT) != 0 {
                match object.write_shared_slot_by_id_owned(
                    domain,
                    expected_id,
                    (raw & MONO_SLOT_MASK) as usize,
                    value,
                ) {
                    Ok(()) => return Ok(OwnDataPropertyWrite::Written),
                    Err(restored) => restored,
                }
            } else {
                value
            }
        } else {
            value
        };
        let value = if self.first_add_active.get() {
            match self.try_apply_hot_add_owned(object, value) {
                Ok(written) => return Ok(written),
                Err(restored) => restored,
            }
        } else {
            value
        };
        self.write_object_other_owned(object, value)
    }
    #[cfg(test)]
    pub(in crate::bytecode) fn write_hot(
        &self,
        object: &ObjectRef,
        value: &Value,
    ) -> Option<OwnDataPropertyWrite> {
        if let Some(entry) = self.hot_mono()
            && entry.flags & (7 | OWN | WRITABLE | WRITE_FORBIDDEN) == DATA | OWN | WRITABLE
            && let Some(result) =
                NamedTarget::Object(object).write_matched_data(&entry.version, entry.slot, value)
        {
            return Some(result);
        }
        self.write_target(NamedTarget::Object(object), value, false)
    }
}
