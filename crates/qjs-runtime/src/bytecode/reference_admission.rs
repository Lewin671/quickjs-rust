//! Runtime elision of compiled reference sites (`reference_plan`).
//!
//! B3b2 selects an identifier reference before its RHS. A global Name site
//! may skip that selection, and keep no saved reference, exactly when one of
//! these holds at its start:
//!
//! - its global HasBinding is already true without observable work: the name
//!   is a global lexical, a module import, or an own property of the ordinary
//!   global object. A bound global-environment reference and a late
//!   resolution then run the same steps at PutValue/GetValue (ES2025
//!   9.1.1.4.5 SetMutableBinding consults the declarative record, then the
//!   object record's HasProperty), whatever the RHS deletes or declares,
//!   because every tier's unselected store is exactly that Put
//!   (`crate::binding::set_bound_global` or a proven own-data fast path);
//! - the site reads its reference at its own start (compound/update/append):
//!   an unresolvable read throws there, before any RHS effect.
//!
//! Every other Name start still selects (and saves) its reference, so an
//! originally unresolvable name keeps its unresolvability even if the RHS
//! creates a property or a global lexical. Proofs are cached per plan and
//! hold structural facts only: realm/import identity, the global object's
//! layout version and the realm binding-table generation. Value writes never
//! invalidate them; a lexical or non-configurable property proof is permanent
//! because neither binding can be removed.
use super::reference_plan::{ReferencePlan, ReferenceTarget};
use crate::context::ActivationContext;
use std::rc::{Rc, Weak};

/// Per-site proof bits.
const BOUND: u8 = 1;
const IMMUTABLE: u8 = 1 << 1;

#[derive(Clone, Debug)]
pub(super) struct AdmissionCache {
    realm: Weak<crate::context::RealmState>,
    /// `None` for a creation without module imports.
    imports: Option<Weak<crate::context::ModuleImportMap>>,
    generation: u64,
    layout: crate::value::layout::LayoutVersion,
    sites: Box<[u8]>,
    /// Every checked site is currently bound: starts elide while structure holds.
    all_bound: bool,
    /// Every checked site is permanently bound: no activation needs events.
    skip: bool,
}

impl AdmissionCache {
    fn same_identity(&self, env: &ActivationContext) -> bool {
        if Weak::as_ptr(&self.realm) != Rc::as_ptr(env.realm()) {
            return false;
        }
        let imports = env.creation.imports();
        match &self.imports {
            None => imports.is_empty(),
            Some(cached) => Weak::as_ptr(cached) == Rc::as_ptr(imports),
        }
    }

    fn same_structure(&self, env: &ActivationContext) -> bool {
        let realm = env.realm();
        self.generation == realm.binding_cells().generation()
            && realm
                .global_object()
                .is_some_and(|global| global.layout_matches(&self.layout))
    }
}

impl ReferencePlan {
    /// The activation's binding chain is static between this body and the
    /// global environment, so a Name site can only resolve globally.
    fn simple_context(&self, env: &ActivationContext) -> bool {
        env.scope_cursor().is_none()
            && (!self.sloppy_eval || self.global_code || env.has_global_binding_root())
    }

    /// Whether this activation needs the VM's dynamic reference resolver for
    /// some site.
    pub(super) fn needs_dynamic_resolution(&self, env: &ActivationContext) -> bool {
        self.dynamic || !self.sites.is_empty() && !self.simple_context(env)
    }

    /// Whether the whole activation may run without any reference event.
    pub(super) fn can_skip(&self, env: &ActivationContext) -> bool {
        if self.needs_dynamic_resolution(env) {
            crate::diagnostics::count!(reference_admission_dynamic);
            return false;
        }
        if !self.has_checked {
            return true;
        }
        {
            let cache = self.admission.borrow();
            if let Some(cache) = cache.as_ref()
                && cache.same_identity(env)
                && (cache.skip || cache.same_structure(env))
            {
                crate::diagnostics::count!(reference_admission_cache_hits);
                if !cache.skip {
                    crate::diagnostics::count!(reference_admission_checkpoints);
                }
                return cache.skip;
            }
        }
        let skip = self.prove(env).skip;
        if !skip {
            crate::diagnostics::count!(reference_admission_checkpoints);
        }
        skip
    }

    /// Fast inline check for `RegOp::BindingBoundary` when `binding_scope` is
    /// `None` and `active_reference_count == 0`: returns `true` when every
    /// start in `event_index` is elidable under the current structural proof.
    #[inline(always)]
    pub(super) fn try_elide_event_inline(
        &self,
        event_index: usize,
        env: &ActivationContext,
    ) -> bool {
        if self.dynamic || !self.simple_context(env) {
            return false;
        }
        let starts_len = self.events[event_index].starts.len();
        if starts_len == 0 {
            return true;
        }
        if !self.has_checked {
            #[cfg(feature = "perf-counters")]
            crate::diagnostics::update(|c| c.reference_start_elisions += starts_len as u64);
            return true;
        }
        let cache = self.admission.borrow();
        let Some(cache) = cache.as_ref() else {
            return false;
        };
        if cache.all_bound && cache.same_identity(env) && (cache.skip || cache.same_structure(env))
        {
            #[cfg(feature = "perf-counters")]
            crate::diagnostics::update(|c| {
                c.reference_admission_cache_hits += starts_len as u64;
                c.reference_start_elisions += starts_len as u64;
            });
            return true;
        }
        false
    }

    /// Whether selection at `index`'s start may be elided now (see module
    /// header). False sends the start through full ordered resolution.
    pub(super) fn start_elidable(&self, index: usize, env: &ActivationContext) -> bool {
        let site = &self.sites[index];
        match site.target {
            ReferenceTarget::With | ReferenceTarget::EvalVariable | ReferenceTarget::Parameter => {
                false
            }
            _ if !self.simple_context(env) => false,
            ReferenceTarget::Received => true,
            ReferenceTarget::Name => !site.checked || self.name_bound(index, env),
        }
    }

    /// Selects every start of `event` that cannot be elided, before any RHS
    /// effect, into the activation's saved references.
    #[cfg(test)]
    #[cold]
    #[inline(never)]
    pub(super) fn select_checked_starts(
        &self,
        event: usize,
        env: &mut crate::context::Context<'_>,
    ) -> Result<(), crate::RuntimeError> {
        for &index in &self.events[event].starts {
            if self.start_elidable(index, &env.activation) {
                continue;
            }
            let site = &self.sites[index];
            debug_assert!(site.checked && self.simple_context(&env.activation));
            let reference = crate::binding::GlobalReference::select(&site.name, site.strict, env)?;
            env.activation
                .scopes_mut()
                .saved_references
                .get_or_insert_with(Default::default)
                .push((
                    site.lifetime,
                    crate::binding::ResolvedReference::Global(reference),
                ));
        }
        Ok(())
    }

    #[cfg(test)]
    pub(super) fn cleanup_checked(&self, pc: usize, env: &mut crate::context::Context<'_>) {
        if !env.activation.has_saved_references() {
            return;
        }
        crate::diagnostics::count!(reference_cleanup_boundaries);
        if let Some(scopes) = env.activation.scopes.as_mut()
            && let Some(entries) = &mut scopes.saved_references
        {
            entries.retain(|(index, _)| {
                let life = &self.lifetimes[*index];
                pc >= life.start && pc < life.end
            });
            if entries.is_empty() {
                scopes.saved_references = None;
            }
        }
    }

    fn name_bound(&self, index: usize, env: &ActivationContext) -> bool {
        {
            let cache = self.admission.borrow();
            if let Some(cache) = cache.as_ref()
                && cache.same_identity(env)
            {
                let proof = cache.sites[index];
                if proof & IMMUTABLE != 0 {
                    crate::diagnostics::count!(reference_admission_cache_hits);
                    return true;
                }
                if cache.same_structure(env) {
                    crate::diagnostics::count!(reference_admission_cache_hits);
                    return proof & BOUND != 0;
                }
            }
        }
        self.prove(env).sites[index] & BOUND != 0
    }

    /// Recomputes every site's proof by name. Lookups may materialize lazy
    /// global properties, so the layout is captured after all of them.
    #[cold]
    #[inline(never)]
    fn prove(&self, env: &ActivationContext) -> std::cell::Ref<'_, AdmissionCache> {
        crate::diagnostics::count!(reference_admission_cache_misses);
        let realm = env.realm();
        let global = realm.global_object();
        let sites: Box<[u8]> = self
            .sites
            .iter()
            .map(|site| match site.target {
                ReferenceTarget::Received => BOUND | IMMUTABLE,
                ReferenceTarget::Name
                    if env.has_module_import(&site.name)
                        || env.is_global_lexical_binding(&site.name) =>
                {
                    BOUND | IMMUTABLE
                }
                ReferenceTarget::Name => global
                    .and_then(|global| global.own_property(&site.name))
                    .map_or(0, |property| {
                        if property.configurable {
                            BOUND
                        } else {
                            BOUND | IMMUTABLE
                        }
                    }),
                _ => 0,
            })
            .collect();
        let all_bound = self
            .sites
            .iter()
            .zip(sites.iter())
            .all(|(site, proof)| !site.checked || proof & BOUND != 0);
        let skip = self
            .sites
            .iter()
            .zip(sites.iter())
            .all(|(site, proof)| !site.checked || proof & IMMUTABLE != 0);
        let imports = env.creation.imports();
        *self.admission.borrow_mut() = Some(AdmissionCache {
            realm: Rc::downgrade(realm),
            imports: (!imports.is_empty()).then(|| Rc::downgrade(imports)),
            generation: realm.binding_cells().generation(),
            layout: global.map_or_else(
                crate::value::layout::LayoutVersion::empty,
                crate::ObjectRef::layout_revision,
            ),
            sites,
            all_bound,
            skip,
        });
        std::cell::Ref::map(self.admission.borrow(), |cache| {
            cache.as_ref().expect("admission proof just stored")
        })
    }
}
