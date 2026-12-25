//! Cold resolution and bounded cache admission. No miss/update code is inlined
//! into typed, compact, wide or interpreter dispatch. All hooks stay outside borrows.
use super::*;
use crate::value::layout::NamedStore;
impl CacheData {
    #[cold]
    #[inline(never)]
    pub(super) fn resolve_read(
        &self,
        target: NamedTarget<'_>,
        name: &crate::JsString,
        key: Option<&KeyLease>,
    ) -> Option<Resolution> {
        if let Some(key) = key {
            return resolve(target, name, Some(key));
        }
        let cached = self
            .state
            .borrow()
            .key
            .as_ref()
            .and_then(WeakKeyLease::upgrade)
            .filter(|key| target.owns_key(key));
        let key = if let Some(key) = cached {
            Some(key)
        } else {
            count_event(target, Event::Hash);
            let key = target.find_js_key(name);
            self.state.borrow_mut().key = key.as_ref().map(KeyLease::downgrade);
            key
        };
        resolve(target, name, key.as_ref())
    }
    #[cold]
    #[inline(never)]
    pub(super) fn read_target(
        &self,
        target: NamedTarget<'_>,
        name: &crate::JsString,
        key: Option<&KeyLease>,
        site_domain: Option<&AtomDomain>,
    ) -> Option<ReadOutcome> {
        if self.mono_layout_id.get() == MONO_MEGA_SENTINEL
            || matches!(self.state.borrow().entries, Entries::Mega)
        {
            let resolution = self.resolve_read(target, name, key)?;
            if let (Some(domain), Some(key)) = (site_domain, key) {
                record_mega_resolution(domain, target, key, &resolution);
            }
            return resolution.fetch(target);
        }
        if let Some(value) = self.cached(target, false) {
            return Some(value);
        }
        if let Some(value) = self.cached(target, true) {
            return Some(value);
        }
        let resolution = self.resolve_read(target, name, key)?;
        self.record_resolution(target, name, &resolution, site_domain);
        if self.mono_layout_id.get() == MONO_MEGA_SENTINEL
            && let (Some(domain), Some(key)) = (site_domain, key)
        {
            record_mega_resolution(domain, target, key, &resolution);
        }
        resolution.fetch(target)
    }

    /// Cold miss handler when the caller already probed the data cache (via
    /// `get_value` / `get_hot_own_shared_into`) and got a miss. Avoids repeating
    /// `cached(target, false)` and `cached(target, true)` RefCell scans on every
    /// miss while still preserving cached-accessor bailouts.
    #[cold]
    #[inline(never)]
    pub(super) fn read_target_after_data_miss(
        &self,
        target: NamedTarget<'_>,
        name: &crate::JsString,
        key: Option<&KeyLease>,
        site_domain: Option<&AtomDomain>,
    ) -> Option<ReadOutcome> {
        if self.mono_layout_id.get() == MONO_MEGA_SENTINEL {
            let resolution = self.resolve_read(target, name, key)?;
            if let (Some(domain), Some(key)) = (site_domain, key) {
                record_mega_resolution(domain, target, key, &resolution);
            }
            return resolution.fetch(target);
        }
        {
            let state = self.state.borrow();
            if matches!(state.entries, Entries::Mega) {
                drop(state);
                let resolution = self.resolve_read(target, name, key)?;
                if let (Some(domain), Some(key)) = (site_domain, key) {
                    record_mega_resolution(domain, target, key, &resolution);
                }
                return resolution.fetch(target);
            }
            if let Some(entry) = state.entries.find(target, &self.first)
                && entry.flags & 7 == ACCESSOR
            {
                #[cfg(debug_assertions)]
                self.verify_entry(&state, entry, target);
                count_event(target, Event::Hit);
                return entry.fetch(target);
            }
        }
        let resolution = self.resolve_read(target, name, key)?;
        self.record_resolution(target, name, &resolution, site_domain);
        if self.mono_layout_id.get() == MONO_MEGA_SENTINEL
            && let (Some(domain), Some(key)) = (site_domain, key)
        {
            record_mega_resolution(domain, target, key, &resolution);
        }
        resolution.fetch(target)
    }
    #[cold]
    #[inline(never)]
    pub(in crate::bytecode) fn record_existing_data(
        &self,
        object: &ObjectRef,
        name: &crate::JsString,
        site_domain: Option<&AtomDomain>,
    ) -> bool {
        let target = NamedTarget::Object(object);
        let Some(resolution) = self.resolve_read(target, name, None) else {
            return false;
        };
        if !matches!(resolution.probe, Probe::Data { .. } | Probe::Virtual(_)) {
            return false;
        }
        self.record_resolution(target, name, &resolution, site_domain);
        true
    }
    #[cold]
    #[inline(never)]
    pub(in crate::bytecode) fn read_or_record_string_prototype(
        &self,
        proto: &ObjectRef,
        atom: &crate::property::atom::Atom,
        site_domain: Option<&AtomDomain>,
    ) -> Option<Value> {
        let key = atom.js_string();
        if !is_non_index_string_wrapper_key(key) {
            return None;
        }
        let target = NamedTarget::Object(proto);
        let key_opt = site_domain.filter(|d| atom.belongs_to(d)).map(|_| atom);
        let resolution = self.resolve_read(target, key, key_opt)?;
        if matches!(resolution.probe, Probe::Accessor { .. } | Probe::Exotic) {
            return None;
        }
        self.record_resolution(target, key, &resolution, site_domain);
        if self.mono_layout_id.get() == MONO_MEGA_SENTINEL
            && let Some(domain) = site_domain
        {
            if let Some(lease) = key_opt {
                record_mega_resolution(domain, target, lease, &resolution);
            } else if let Some(lease) = domain.find_js_string(key) {
                record_mega_resolution(domain, target, &lease, &resolution);
            }
        }
        match resolution.fetch(target)? {
            ReadOutcome::Value(value) => Some(value),
            ReadOutcome::Accessor(_) => None,
        }
    }
    #[cold]
    #[inline(never)]
    pub(super) fn record_resolution(
        &self,
        target: NamedTarget<'_>,
        name: &crate::JsString,
        resolution: &Resolution,
        site_domain: Option<&AtomDomain>,
    ) {
        if matches!(self.state.borrow().entries, Entries::Mega) {
            return;
        }
        let policy = target.policy();
        if !policy.enabled {
            return;
        }
        // Publish ordinary bound metadata once so own hits stay direct.
        // Present array/function named slots prove Full storage and publish too.
        // Compact Empty authorities already carry their root, but Full storage
        // can be cleared and rebased to a seed. Missing/inherited/virtual cases
        // retain the general cold guard until publication; do not allocate a
        // Full authority solely to record a pure empty/virtual read.
        match target {
            NamedTarget::Object(o) => o.with_named_mut(NamedStore::materialize_layout),
            NamedTarget::Map(m) => m
                .object_ref()
                .with_named_mut(NamedStore::materialize_layout),
            NamedTarget::Set(s) => s
                .object_ref()
                .with_named_mut(NamedStore::materialize_layout),
            NamedTarget::Array(a)
                if !resolution.inherited
                    && matches!(
                        resolution.probe,
                        Probe::Data { .. } | Probe::Accessor { .. }
                    ) =>
            {
                a.with_named_mut(NamedStore::materialize_layout);
            }
            NamedTarget::Function(f)
                if !resolution.inherited
                    && matches!(
                        resolution.probe,
                        Probe::Data { .. } | Probe::Accessor { .. }
                    ) =>
            {
                f.with_named_mut(NamedStore::materialize_layout);
            }
            _ => {}
        }
        let Some(version) = target.version() else {
            return;
        };
        let mut flags = if resolution.inherited { 0 } else { OWN };
        if version.is_shared() {
            flags |= SHARED;
        }
        if resolution.first_holder {
            flags |= FIRST_HOLDER;
        }
        let slot = match resolution.probe {
            Probe::Data { slot, writable } => {
                flags |= DATA | if writable { WRITABLE } else { 0 };
                slot
            }
            Probe::Accessor { slot } => {
                flags |= ACCESSOR;
                slot
            }
            Probe::Missing => {
                flags |= MISSING;
                0
            }
            Probe::Virtual(h) => {
                flags |= VIRTUAL;
                match h {
                    Virtual::ArrayLength => 0,
                    Virtual::FunctionName => 1,
                    Virtual::FunctionLength => 2,
                    Virtual::FunctionPrototype => 3,
                    Virtual::FunctionCaller => 4,
                    Virtual::FunctionArguments => 5,
                }
            }
            Probe::Exotic => return,
        };
        if name.eq_str("globalThis")
            || matches!(target, NamedTarget::Object(o) if o.is_global_object_flagged())
        {
            flags |= WRITE_FORBIDDEN
        }
        if policy.verify {
            flags |= VERIFY
        }
        let chain = if resolution.inherited {
            let Some(validity) = target.chain_dependency() else {
                return;
            };
            Some(Box::new(Chain {
                holder: resolution.holder.clone(),
                constant: resolution
                    .holder
                    .as_ref()
                    .and_then(|h| Constant::admit(h, resolution.probe)),
                validity,
            }))
        } else {
            None
        };
        let mut state = self.state.borrow_mut();
        #[cfg(debug_assertions)]
        if policy.verify {
            state.name = Some(name.clone())
        }
        self.first_active.set(false);
        self.mono_layout_id.set(0);
        self.mono_slot_flags.set(0);
        let allow_sw_key = is_non_index_string_wrapper_key(name);
        state.entries.record(
            Entry {
                version,
                slot,
                flags,
                chain,
            },
            &self.first,
            site_domain,
            allow_sw_key,
        );
        if matches!(state.entries, Entries::Mega) {
            state.add = None;
            self.has_add.set(false);
        }
        self.first_active
            .set(matches!(state.entries, Entries::MonoFirst));
        let allow_string_wrapper = allow_sw_key
            && state
                .entries
                .mono(&self.first)
                .is_some_and(|e| e.version.is_shared());
        self.sync_mono_fast_path(&state, site_domain, allow_string_wrapper);
    }
    #[cfg(test)]
    #[cold]
    #[inline(never)]
    pub(in crate::bytecode) fn update(&self, object: &ObjectRef, name: &str, _value: &Value) {
        let target = NamedTarget::Object(object);
        let name_js = crate::JsString::from(name);
        if let Some(r) = self.resolve_read(target, &name_js, None) {
            self.record_resolution(target, &name_js, &r, None)
        }
    }
}

/// Returns true iff `name` cannot alias a virtual string-index property or
/// `"length"` on a `String` exotic object (`flavor == 3`), making its shared
/// layout safe for read-only `mono_layout_id` admission.
fn is_non_index_string_wrapper_key(name: &crate::JsString) -> bool {
    !name.eq_str("length")
        && match name.as_ascii() {
            Some(s) => {
                crate::string::canonical_string_index(s).is_none()
                    && crate::array_index_property_key(s).is_none()
            }
            None => true,
        }
}

/// Admits pure megamorphic outcomes for ordinary objects into `domain`'s
/// bounded `MegaTable`. Strictly excludes accessors, virtuals, exotics,
/// proxies, foreign domains, and untrackable prototype chains.
#[cold]
#[inline(never)]
pub(super) fn record_mega_resolution(
    domain: &AtomDomain,
    target: NamedTarget<'_>,
    key: &KeyLease,
    resolution: &Resolution,
) {
    use crate::property::mega_cache::MegaAdmission;
    if !domain.ic_policy().enabled || !key.belongs_to(domain) {
        return;
    }
    let NamedTarget::Object(object) = target else {
        return;
    };
    let kind = object.named_kind();
    let allow_ro_string_wrapper =
        kind == Some(3) && is_non_index_string_wrapper_key(key.js_string());
    if kind != Some(0) && !allow_ro_string_wrapper {
        return;
    }
    if !object.with_named(|s| s.domain().ptr_eq(domain)) {
        return;
    }
    object.with_named_mut(NamedStore::materialize_layout);
    let (layout_id, epoch) = object.with_named(|s| (s.layout_id(), s.mega_epoch()));
    let admission = match resolution.probe {
        Probe::Data { slot, writable } if !resolution.inherited => MegaAdmission::OwnData {
            slot,
            writable: writable
                && kind == Some(0)
                && !object.is_global_object_flagged()
                && !key.js_string().eq_str("globalThis"),
        },
        Probe::Data { .. } if resolution.inherited => {
            let Some(validity) = target.chain_dependency() else {
                return;
            };
            let Some(constant @ Constant::Data(_)) = resolution
                .holder
                .as_ref()
                .and_then(|h| Constant::admit(h, resolution.probe))
            else {
                return;
            };
            MegaAdmission::InheritedConstant { validity, constant }
        }
        Probe::Missing => {
            let validity = if resolution.inherited {
                let Some(validity) = target.chain_dependency() else {
                    return;
                };
                Some(validity)
            } else {
                if object.prototype_slot().is_some() {
                    return;
                }
                None
            };
            MegaAdmission::Missing { validity }
        }
        _ => return,
    };
    domain.mega_record(layout_id, epoch, key, admission);
}
