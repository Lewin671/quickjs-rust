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
        let resolution = Resolution {
            probe: Probe::Data {
                slot: slot as u32,
                writable: true,
            },
            holder: None,
            inherited: false,
            first_holder: false,
        };
        self.record_resolution(target, key.js_string(), &resolution, site_domain);
        if self.mono_layout_id.get() == MONO_MEGA_SENTINEL
            && let Some(domain) = site_domain
        {
            misses::record_mega_resolution(domain, target, key, &resolution);
            if created
                && target.policy().enabled
                && object.is_ordinary_named()
                && !object.is_global_object_flagged()
                && object.with_named(|s| s.domain().ptr_eq(domain))
                && let Some((before_id, after, is_index)) =
                    object.with_named(|s| s.mega_append_plan(key, slot))
            {
                // The entry shares the `Missing` kind, so megamorphic reads of
                // the before-layout also hit it: admit it only on the same proof
                // as a `Missing` admission, i.e. the key is absent from the whole
                // prototype chain under a structural dependency token.
                let (proven_missing, validity) = match target.prototype() {
                    None => (true, None),
                    Some(proto) => {
                        let validity = target.chain_dependency();
                        let missing = validity.is_some()
                            && matches!(
                                super::resolve_prototype_chain(proto, key.js_string(), Some(key)),
                                Some(Resolution {
                                    probe: Probe::Missing,
                                    ..
                                })
                            );
                        (missing, validity)
                    }
                };
                if proven_missing {
                    domain.mega_record(
                        before_id,
                        0,
                        key,
                        crate::property::mega_cache::MegaAdmission::MissingAppend {
                            slot: slot as u32,
                            after,
                            is_index,
                            validity,
                        },
                    );
                }
            }
        }
        if !created
            || self.mono_layout_id.get() == MONO_MEGA_SENTINEL
            || !target.policy().enabled
            || !object.is_ordinary_named()
            || object.is_global_object_flagged()
        {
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
            let new_entry = AddEntry { recipe, validity };
            let mut state = self.state.borrow_mut();
            match state.add.as_deref_mut() {
                None => {
                    state.add = Some(Box::new([Some(new_entry), None, None, None]));
                }
                Some(slots) => {
                    if let Some(slot) = slots.iter_mut().find(|e| {
                        e.as_ref().is_none_or(|e| {
                            e.recipe.same_before(&new_entry.recipe) || e.recipe.is_stale()
                        })
                    }) {
                        *slot = Some(new_entry);
                    } else {
                        slots[3] = slots[2].take();
                        slots[2] = slots[1].take();
                        slots[1] = slots[0].take();
                        slots[0] = Some(new_entry);
                    }
                }
            }
            self.has_add.set(true);
        }
    }
    #[cfg(test)]
    pub(in crate::bytecode) fn write_number(&self, object: &ObjectRef, number: f64) -> bool {
        if object.is_global_object_flagged() {
            return false;
        }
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
                Entries::SharedPoly(poly) => {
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
            if matches!(t, NamedTarget::Object(o) if o.is_global_object_flagged()) {
                return None;
            }
            if let Some(entry) = self.hot_mono()
                && entry.flags & (7 | OWN | WRITABLE | WRITE_FORBIDDEN) == DATA | OWN | WRITABLE
                && let Some(result) = t.write_matched_data(&entry.version, entry.slot, new)
            {
                return Some(result);
            }
            self.write_target(t, new, true, None)
        })?
    }
    #[cfg(test)]
    #[inline]
    fn try_apply_hot_add_owned(
        &self,
        object: &ObjectRef,
        value: Value,
    ) -> Result<OwnDataPropertyWrite, Value> {
        let state = self.state.borrow();
        let Some(adds) = state.add.as_deref() else {
            return Err(value);
        };
        if object.named_kind() != Some(0)
            || object.is_global_object_flagged()
            || !object.is_extensible()
        {
            return Err(value);
        }
        let mut cell = Some(value);
        let mut appended = None;
        object.with_named_mut(|store| {
            for add in adds.iter().flatten() {
                if !add
                    .validity
                    .as_ref()
                    .is_none_or(StructuralDependency::is_valid)
                {
                    continue;
                }
                let val = cell.take().expect("owned add value");
                match add.recipe.apply_owned(store, val) {
                    Ok(()) => {
                        appended = Some(add.recipe.is_index());
                        return;
                    }
                    Err(restored) => {
                        cell = Some(restored);
                    }
                }
            }
        });
        drop(state);
        if let Some(is_index) = appended {
            object.note_cached_append(is_index);
            Ok(OwnDataPropertyWrite::Written)
        } else {
            Err(cell.unwrap_or(Value::undefined()))
        }
    }

    #[cfg(test)]
    #[inline(never)]
    fn write_target(
        &self,
        target: NamedTarget<'_>,
        value: &Value,
        allow_add: bool,
        site_domain: Option<&AtomDomain>,
    ) -> Option<OwnDataPropertyWrite> {
        let state = self.state.borrow();
        if let NamedTarget::Object(object) = target {
            if let (Some(domain), Entries::SharedPoly(poly)) = (site_domain, &state.entries)
                && let Some(res) = object.write_poly_shared_slot_by_id_ref(
                    domain,
                    &poly.layout_ids,
                    &poly.slots,
                    value,
                )
            {
                return Some(res);
            }
            let mut appended = None;
            let result = object.with_named_mut(|store| {
                let entry = match &state.entries {
                    Entries::MonoFirst | Entries::Mono(_) => state.entries.mono(&self.first),
                    Entries::Poly(es) => es.iter().find(|e| store.matches_own_version(&e.version)),
                    Entries::SharedPoly(poly) => poly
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
                let adds = state.add.as_deref()?;
                if object.named_kind() != Some(0)
                    || object.is_global_object_flagged()
                    || !object.is_extensible()
                {
                    return None;
                }
                for add in adds.iter().flatten() {
                    if !add
                        .validity
                        .as_ref()
                        .is_none_or(StructuralDependency::is_valid)
                    {
                        continue;
                    }
                    if add.recipe.apply(store, value.clone()) {
                        appended = Some(add.recipe.is_index());
                        return Some(OwnDataPropertyWrite::Written);
                    }
                }
                None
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

    /// Single-borrow slow path for `write_in_domain`: checks `SharedPoly`
    /// overwrites before `add` recipes (eliminating wasted add probes + value
    /// clones on polymorphic sites that also saw an append), checks `add`
    /// recipes once, and routes dictionary/non-shared fallback to `#[cold]`.
    #[inline(never)]
    fn write_slow_in_domain(
        &self,
        domain: &AtomDomain,
        bytecode: Option<&crate::Bytecode>,
        site_name: Option<crate::bytecode::linked_code::PropertyNameId>,
        object: &ObjectRef,
        value: &Value,
    ) -> Option<OwnDataPropertyWrite> {
        if self.mono_layout_id.get() == MONO_MEGA_SENTINEL {
            if let (Some(bc), Some(name_id)) = (bytecode, site_name)
                && let Some(key) = bc.linked_property_name_if_linked(domain, name_id)
                && domain.mega_write_linked_shared(object, key, value)
            {
                return Some(OwnDataPropertyWrite::Written);
            }
            return None;
        }
        let state = self.state.borrow();
        if let Entries::SharedPoly(poly) = &state.entries
            && let Some(res) = object.write_poly_shared_slot_by_id_ref(
                domain,
                &poly.layout_ids,
                &poly.slots,
                value,
            )
        {
            return Some(res);
        }
        if let Some(adds) = state.add.as_deref()
            && object.is_ordinary_named()
            && !object.is_global_object_flagged()
            && object.is_extensible()
        {
            let mut appended = None;
            object.with_named_mut(|store| {
                for add in adds.iter().flatten() {
                    if !add
                        .validity
                        .as_ref()
                        .is_none_or(StructuralDependency::is_valid)
                    {
                        continue;
                    }
                    if add.recipe.apply(
                        store,
                        crate::bytecode::vm_bindings::clone_local_value(value),
                    ) {
                        appended = Some(add.recipe.is_index());
                        return;
                    }
                }
            });
            drop(state);
            if let Some(is_index) = appended {
                object.note_cached_append(is_index);
                return Some(OwnDataPropertyWrite::Written);
            }
            return self.write_dict_fallback_cold(object, value);
        }
        self.write_dict_fallback_with_state_cold(&state, object, value)
    }

    #[cold]
    #[inline(never)]
    fn write_dict_fallback_cold(
        &self,
        object: &ObjectRef,
        value: &Value,
    ) -> Option<OwnDataPropertyWrite> {
        let state = self.state.borrow();
        self.write_dict_fallback_with_state_cold(&state, object, value)
    }

    #[cold]
    #[inline(never)]
    fn write_dict_fallback_with_state_cold(
        &self,
        state: &State,
        object: &ObjectRef,
        value: &Value,
    ) -> Option<OwnDataPropertyWrite> {
        object.with_named_mut(|store| {
            let entry = match &state.entries {
                Entries::MonoFirst | Entries::Mono(_) => state.entries.mono(&self.first),
                Entries::Poly(es) => es.iter().find(|e| store.matches_own_version(&e.version)),
                Entries::SharedPoly(poly) => poly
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
            None
        })
    }

    #[inline(never)]
    fn write_slow_owned_in_domain(
        &self,
        domain: &AtomDomain,
        bytecode: Option<&crate::Bytecode>,
        site_name: Option<crate::bytecode::linked_code::PropertyNameId>,
        object: &ObjectRef,
        value: Value,
    ) -> Result<OwnDataPropertyWrite, Value> {
        if self.mono_layout_id.get() == MONO_MEGA_SENTINEL {
            if let (Some(bc), Some(name_id)) = (bytecode, site_name)
                && let Some(key) = bc.linked_property_name_if_linked(domain, name_id)
            {
                return match domain.mega_write_linked_owned(object, key, value) {
                    Ok(()) => Ok(OwnDataPropertyWrite::Written),
                    Err(restored) => Err(restored),
                };
            }
            return Err(value);
        }
        let state = self.state.borrow();
        let value = if let Entries::SharedPoly(poly) = &state.entries {
            match object.write_poly_shared_slot_by_id_owned(
                domain,
                &poly.layout_ids,
                &poly.slots,
                value,
            ) {
                Ok(()) => return Ok(OwnDataPropertyWrite::Written),
                Err(restored) => restored,
            }
        } else {
            value
        };
        if let Some(adds) = state.add.as_deref()
            && object.is_ordinary_named()
            && !object.is_global_object_flagged()
            && object.is_extensible()
        {
            let mut cell = Some(value);
            let mut appended = None;
            object.with_named_mut(|store| {
                for add in adds.iter().flatten() {
                    if !add
                        .validity
                        .as_ref()
                        .is_none_or(StructuralDependency::is_valid)
                    {
                        continue;
                    }
                    let val = cell.take().expect("owned add value");
                    match add.recipe.apply_owned(store, val) {
                        Ok(()) => {
                            appended = Some(add.recipe.is_index());
                            return;
                        }
                        Err(restored) => {
                            cell = Some(restored);
                        }
                    }
                }
            });
            drop(state);
            if let Some(is_index) = appended {
                object.note_cached_append(is_index);
                return Ok(OwnDataPropertyWrite::Written);
            }
            return self.write_dict_fallback_owned_cold(object, cell.unwrap_or(Value::undefined()));
        }
        self.write_dict_fallback_owned_with_state_cold(&state, object, value)
    }

    #[cold]
    #[inline(never)]
    fn write_dict_fallback_owned_cold(
        &self,
        object: &ObjectRef,
        value: Value,
    ) -> Result<OwnDataPropertyWrite, Value> {
        let state = self.state.borrow();
        self.write_dict_fallback_owned_with_state_cold(&state, object, value)
    }

    #[cold]
    #[inline(never)]
    fn write_dict_fallback_owned_with_state_cold(
        &self,
        state: &State,
        object: &ObjectRef,
        value: Value,
    ) -> Result<OwnDataPropertyWrite, Value> {
        let mut cell = Some(value);
        let ok = object.with_named_mut(|store| {
            let entry = match &state.entries {
                Entries::MonoFirst | Entries::Mono(_) => state.entries.mono(&self.first),
                Entries::Poly(es) => es.iter().find(|e| store.matches_own_version(&e.version)),
                Entries::SharedPoly(poly) => poly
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
                return store.overwrite_guarded_data(e.slot as usize, val);
            }
            false
        });
        if ok {
            Ok(OwnDataPropertyWrite::Written)
        } else {
            Err(cell.unwrap_or(Value::undefined()))
        }
    }

    /// 4-GPR monomorphic own-writable-shared-slot write helper.
    ///
    /// Returns `Some(true)` on monomorphic hit, `Some(false)` on monomorphic
    /// miss when no append recipe exists (caller falls back to runtime slow
    /// path without loading `bytecode`/`site_name`), and `None` when the site
    /// needs `write_slow_written_in_domain` (poly/mega/add/dict).
    #[inline(always)]
    pub(in crate::bytecode) fn try_write_mono_shared(
        &self,
        domain: &AtomDomain,
        object: &ObjectRef,
        value: &Value,
    ) -> Option<bool> {
        debug_assert!(!object.is_global_object_flagged());
        let raw = self.mono_slot_flags.get();
        if (raw & MONO_WRITABLE_BIT) != 0 {
            let expected_id = self.mono_layout_id.get();
            debug_assert!(expected_id != 0 && expected_id != MONO_MEGA_SENTINEL);
            if object.write_shared_slot_by_id_ref(
                domain,
                expected_id,
                (raw & MONO_SLOT_MASK) as usize,
                value,
            ) {
                return Some(true);
            }
            if !self.has_add.get() {
                return Some(false);
            }
        }
        None
    }

    #[inline(never)]
    pub(in crate::bytecode) fn write_slow_written_in_domain(
        &self,
        domain: &AtomDomain,
        bytecode: Option<&crate::Bytecode>,
        site_name: Option<crate::bytecode::linked_code::PropertyNameId>,
        object: &ObjectRef,
        value: &Value,
    ) -> bool {
        matches!(
            self.write_slow_in_domain(domain, bytecode, site_name, object, value),
            Some(OwnDataPropertyWrite::Written)
        )
    }

    /// Boolean fast-path wrapper over `write_non_global_in_domain` for VM
    /// `SetPropNamed` handlers that only distinguish `Written` from slow-path
    /// fallback, keeping the monomorphic own-writable-shared-slot hit minimal.
    #[inline(always)]
    pub(in crate::bytecode) fn write_non_global_written_in_domain(
        &self,
        domain: &AtomDomain,
        bytecode: Option<&crate::Bytecode>,
        site_name: Option<crate::bytecode::linked_code::PropertyNameId>,
        object: &ObjectRef,
        value: &Value,
    ) -> bool {
        if let Some(hit) = self.try_write_mono_shared(domain, object, value) {
            return hit;
        }
        self.write_slow_written_in_domain(domain, bytecode, site_name, object, value)
    }

    /// Fast monomorphic/polymorphic write for an `ObjectRef` whose caller
    /// already verified `!object.blocks_inline_object_write()` (excluding
    /// global objects and primitive symbols).
    #[inline(always)]
    pub(in crate::bytecode) fn write_non_global_in_domain(
        &self,
        domain: &AtomDomain,
        object: &ObjectRef,
        value: &Value,
    ) -> Option<OwnDataPropertyWrite> {
        debug_assert!(!object.is_global_object_flagged());
        let raw = self.mono_slot_flags.get();
        if (raw & MONO_WRITABLE_BIT) != 0 {
            let expected_id = self.mono_layout_id.get();
            debug_assert!(expected_id != 0 && expected_id != MONO_MEGA_SENTINEL);
            if object.write_shared_slot_by_id_ref(
                domain,
                expected_id,
                (raw & MONO_SLOT_MASK) as usize,
                value,
            ) {
                return Some(OwnDataPropertyWrite::Written);
            }
            if !self.has_add.get() {
                return None;
            }
        }
        self.write_slow_in_domain(domain, None, None, object, value)
    }

    #[inline(always)]
    pub(in crate::bytecode) fn write_in_domain(
        &self,
        domain: &AtomDomain,
        object: &ObjectRef,
        value: &Value,
    ) -> Option<OwnDataPropertyWrite> {
        if object.is_global_object_flagged() {
            return None;
        }
        self.write_non_global_in_domain(domain, object, value)
    }

    #[cfg(test)]
    #[inline(always)]
    pub(in crate::bytecode) fn write(
        &self,
        object: &ObjectRef,
        _name: &str,
        value: &Value,
    ) -> Option<OwnDataPropertyWrite> {
        if object.is_global_object_flagged() {
            return None;
        }
        if let Some(entry) = self.hot_mono()
            && entry.flags & (7 | OWN | WRITABLE | WRITE_FORBIDDEN) == DATA | OWN | WRITABLE
            && let Some(result) =
                NamedTarget::Object(object).write_matched_data(&entry.version, entry.slot, value)
        {
            return Some(result);
        }
        if self.has_add.get()
            && let Ok(written) = self.try_apply_hot_add_owned(
                object,
                crate::bytecode::vm_bindings::clone_local_value(value),
            )
        {
            return Some(written);
        }
        self.write_target(NamedTarget::Object(object), value, true, None)
    }

    /// Fast monomorphic/polymorphic owned write for an `ObjectRef` whose
    /// caller already verified `!object.blocks_inline_object_write()`.
    #[inline(always)]
    pub(in crate::bytecode) fn write_non_global_owned_in_domain(
        &self,
        domain: &AtomDomain,
        bytecode: Option<&crate::Bytecode>,
        site_name: Option<crate::bytecode::linked_code::PropertyNameId>,
        object: &ObjectRef,
        value: Value,
    ) -> Result<OwnDataPropertyWrite, Value> {
        debug_assert!(!object.is_global_object_flagged());
        let raw = self.mono_slot_flags.get();
        let value = if (raw & MONO_WRITABLE_BIT) != 0 {
            let expected_id = self.mono_layout_id.get();
            debug_assert!(expected_id != 0 && expected_id != MONO_MEGA_SENTINEL);
            match object.write_shared_slot_by_id_owned(
                domain,
                expected_id,
                (raw & MONO_SLOT_MASK) as usize,
                value,
            ) {
                Ok(()) => return Ok(OwnDataPropertyWrite::Written),
                Err(restored) => {
                    if !self.has_add.get() {
                        return Err(restored);
                    }
                    restored
                }
            }
        } else {
            value
        };
        self.write_slow_owned_in_domain(domain, bytecode, site_name, object, value)
    }

    #[cfg(test)]
    #[inline(always)]
    pub(in crate::bytecode) fn write_owned_in_domain(
        &self,
        domain: &AtomDomain,
        object: &ObjectRef,
        value: Value,
    ) -> Result<OwnDataPropertyWrite, Value> {
        if object.is_global_object_flagged() {
            return Err(value);
        }
        self.write_non_global_owned_in_domain(domain, None, None, object, value)
    }
    #[cfg(test)]
    pub(in crate::bytecode) fn write_hot(
        &self,
        object: &ObjectRef,
        value: &Value,
    ) -> Option<OwnDataPropertyWrite> {
        if object.is_global_object_flagged() {
            return None;
        }
        if let Some(entry) = self.hot_mono()
            && entry.flags & (7 | OWN | WRITABLE | WRITE_FORBIDDEN) == DATA | OWN | WRITABLE
            && let Some(result) =
                NamedTarget::Object(object).write_matched_data(&entry.version, entry.slot, value)
        {
            return Some(result);
        }
        self.write_target(NamedTarget::Object(object), value, false, None)
    }
}
