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
use crate::bytecode::reference_plan::{ReferencePlan, ReferenceTarget};
use crate::context::{ActivationContext, CreationContext};
use std::rc::{Rc, Weak};

/// Lightweight structural inputs for reference-plan admission without forcing
/// eager `ActivationContext` materialization on indexed frames.
#[derive(Clone, Copy)]
pub(in crate::bytecode) struct AdmissionContext<'a> {
    pub(in crate::bytecode) creation: &'a Rc<CreationContext>,
    pub(in crate::bytecode) has_scope_cursor: bool,
    pub(in crate::bytecode) has_global_root: bool,
}

impl<'a> From<&'a ActivationContext> for AdmissionContext<'a> {
    #[inline(always)]
    fn from(env: &'a ActivationContext) -> Self {
        Self {
            creation: env.creation_context_ref(),
            has_scope_cursor: env.scope_cursor().is_some(),
            has_global_root: env.has_global_binding_root(),
        }
    }
}

/// Per-site proof bits.
const BOUND: u8 = 1;
const IMMUTABLE: u8 = 1 << 1;
/// Fast `Cell` mirror bits on `ReferencePlan::fast_flags` (valid only when
/// `ctx.creation.imports().is_empty()`).
const FAST_ALL_BOUND: u8 = 1;
const FAST_SKIP: u8 = 1 << 1;

#[derive(Clone, Debug)]
pub(in crate::bytecode) struct AdmissionCache {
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
    fn same_identity(&self, ctx: AdmissionContext<'_>) -> bool {
        if Weak::as_ptr(&self.realm) != Rc::as_ptr(&ctx.creation.realm) {
            return false;
        }
        let imports = ctx.creation.imports();
        match &self.imports {
            None => imports.is_empty(),
            Some(cached) => Weak::as_ptr(cached) == Rc::as_ptr(imports),
        }
    }

    fn same_structure(&self, ctx: AdmissionContext<'_>) -> bool {
        let realm = &ctx.creation.realm;
        self.generation == realm.binding_cells().generation()
            && realm
                .global_object()
                .is_some_and(|global| global.layout_matches(&self.layout))
    }
}

impl ReferencePlan {
    /// The activation's binding chain is static between this body and the
    /// global environment, so a Name site can only resolve globally.
    fn simple_context(&self, ctx: AdmissionContext<'_>) -> bool {
        !ctx.has_scope_cursor && (!self.sloppy_eval || self.global_code || ctx.has_global_root)
    }

    /// Whether this activation needs the VM's dynamic reference resolver for
    /// some site.
    pub(in crate::bytecode) fn needs_dynamic_resolution<'a>(
        &self,
        ctx: impl Into<AdmissionContext<'a>>,
    ) -> bool {
        let ctx = ctx.into();
        self.dynamic || !self.sites.is_empty() && !self.simple_context(ctx)
    }

    /// Whether the whole activation may run without any reference event.
    pub(in crate::bytecode) fn can_skip<'a>(&self, ctx: impl Into<AdmissionContext<'a>>) -> bool {
        let ctx = ctx.into();
        debug_assert!(
            !self.static_simple_context || !ctx.has_scope_cursor,
            "static_simple_context bytecode executed with a runtime scope_cursor"
        );
        if self.needs_dynamic_resolution(ctx) {
            crate::diagnostics::count!(reference_admission_dynamic);
            return false;
        }
        if !self.has_checked {
            return true;
        }
        {
            let cache = self.admission.borrow();
            if let Some(cache) = cache.as_ref()
                && cache.same_identity(ctx)
                && (cache.skip || cache.same_structure(ctx))
            {
                crate::diagnostics::count!(reference_admission_cache_hits);
                if !cache.skip {
                    crate::diagnostics::count!(reference_admission_checkpoints);
                }
                return cache.skip;
            }
        }
        let skip = self.prove(ctx).skip;
        if !skip {
            crate::diagnostics::count!(reference_admission_checkpoints);
        }
        skip
    }

    /// Fast lock-free check for top-level import-free global-root frames whose
    /// `simple_context` is statically true (`!has_scope_cursor && has_global_root`).
    /// Avoids `resolve_frame_creation` on hot checked-reference boundaries.
    /// Lock-free `BindingBoundary` start elision during a `PROMOTED_GLOBALS`
    /// segment where `globalThis`'s layout ID and `realm_gen` are already
    /// proven invariant for the entire segment (zero `RefCell` borrows).
    #[inline(always)]
    pub(in crate::bytecode) fn try_elide_promoted_global_start_fast(
        &self,
        event_index: usize,
        realm_uid: u64,
        realm_gen: u64,
        global_layout_id: u64,
    ) -> bool {
        if self.dynamic {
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
        let fast = self.fast_flags.get();
        if fast != 0 && self.fast_realm_uid.get() == realm_uid {
            let valid = (fast & FAST_SKIP) != 0
                || ((fast & FAST_ALL_BOUND) != 0
                    && self.fast_realm_gen.get() == realm_gen
                    && self.fast_layout_id.get() == global_layout_id);
            if valid {
                #[cfg(feature = "perf-counters")]
                crate::diagnostics::update(|c| {
                    c.reference_admission_cache_hits += starts_len as u64;
                    c.reference_start_elisions += starts_len as u64;
                });
                return true;
            }
        }
        false
    }

    pub(in crate::bytecode) fn try_elide_global_start_fast(
        &self,
        event_index: usize,
        realm: &crate::function::Realm,
    ) -> bool {
        if self.dynamic {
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
        let fast = self.fast_flags.get();
        if fast != 0 && self.fast_realm_uid.get() == realm.uid() {
            let valid = (fast & FAST_SKIP) != 0
                || ((fast & FAST_ALL_BOUND) != 0
                    && self.fast_realm_gen.get() == realm.binding_cells().generation()
                    && {
                        let lid = self.fast_layout_id.get();
                        lid != 0
                            && realm
                                .global_object()
                                .is_some_and(|g| g.matches_shared_layout_id(realm.atoms(), lid))
                    });
            if valid {
                #[cfg(feature = "perf-counters")]
                crate::diagnostics::update(|c| {
                    c.reference_admission_cache_hits += starts_len as u64;
                    c.reference_start_elisions += starts_len as u64;
                });
                return true;
            }
        }
        false
    }

    /// Fast inline check for `RegOp::BindingBoundary` when `binding_scope` is
    /// `None` and `active_reference_count == 0`: returns `true` when every
    /// start in `event_index` is elidable under the current structural proof.
    #[inline(always)]
    pub(in crate::bytecode) fn try_elide_event_inline<'a>(
        &self,
        event_index: usize,
        ctx: impl Into<AdmissionContext<'a>>,
    ) -> bool {
        let ctx = ctx.into();
        if self.dynamic || !self.simple_context(ctx) {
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
        let fast = self.fast_flags.get();
        if fast != 0
            && ctx.creation.imports().is_empty()
            && self.fast_realm_uid.get() == ctx.creation.realm.uid()
        {
            let realm = &ctx.creation.realm;
            let valid = (fast & FAST_SKIP) != 0
                || ((fast & FAST_ALL_BOUND) != 0
                    && self.fast_realm_gen.get() == realm.binding_cells().generation()
                    && {
                        let lid = self.fast_layout_id.get();
                        lid != 0
                            && realm
                                .global_object()
                                .is_some_and(|g| g.matches_shared_layout_id(realm.atoms(), lid))
                    });
            if valid {
                #[cfg(feature = "perf-counters")]
                crate::diagnostics::update(|c| {
                    c.reference_admission_cache_hits += starts_len as u64;
                    c.reference_start_elisions += starts_len as u64;
                });
                return true;
            }
        }
        let cache = self.admission.borrow();
        let Some(cache) = cache.as_ref() else {
            return false;
        };
        if cache.all_bound && cache.same_identity(ctx) && (cache.skip || cache.same_structure(ctx))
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
    pub(in crate::bytecode) fn start_elidable<'a>(
        &self,
        index: usize,
        ctx: impl Into<AdmissionContext<'a>>,
    ) -> bool {
        let ctx = ctx.into();
        let site = &self.sites[index];
        match site.target {
            ReferenceTarget::With | ReferenceTarget::EvalVariable | ReferenceTarget::Parameter => {
                false
            }
            _ if !self.simple_context(ctx) => false,
            ReferenceTarget::Received => true,
            ReferenceTarget::Name => !site.checked || self.name_bound(index, ctx),
        }
    }

    /// Selects every start of `event` that cannot be elided, before any RHS
    /// effect, into the activation's saved references.
    #[cfg(test)]
    #[cold]
    #[inline(never)]
    pub(in crate::bytecode) fn select_checked_starts(
        &self,
        event: usize,
        env: &mut crate::context::Context<'_>,
    ) -> Result<(), crate::RuntimeError> {
        for &index in &self.events[event].starts {
            if self.start_elidable(index, env.caller()) {
                continue;
            }
            let site = &self.sites[index];
            debug_assert!(site.checked && self.simple_context(env.caller().into()));
            let reference = crate::binding::GlobalReference::select(&site.name, site.strict, env)?;
            env.caller_mut()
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
    pub(in crate::bytecode) fn cleanup_checked(
        &self,
        pc: usize,
        env: &mut crate::context::Context<'_>,
    ) {
        if !env
            .activation
            .has_saved_references(&env.runtime.active_storage)
        {
            return;
        }
        crate::diagnostics::count!(reference_cleanup_boundaries);
        if let Some(scopes) = env.caller_mut().scopes.as_mut()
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

    fn name_bound(&self, index: usize, ctx: AdmissionContext<'_>) -> bool {
        {
            let cache = self.admission.borrow();
            if let Some(cache) = cache.as_ref()
                && cache.same_identity(ctx)
            {
                let proof = cache.sites[index];
                if proof & IMMUTABLE != 0 {
                    crate::diagnostics::count!(reference_admission_cache_hits);
                    return true;
                }
                if cache.same_structure(ctx) {
                    crate::diagnostics::count!(reference_admission_cache_hits);
                    return proof & BOUND != 0;
                }
            }
        }
        self.prove(ctx).sites[index] & BOUND != 0
    }

    /// Recomputes every site's proof by name. Lookups may materialize lazy
    /// global properties, so the layout is captured after all of them.
    #[cold]
    #[inline(never)]
    fn prove(&self, ctx: AdmissionContext<'_>) -> std::cell::Ref<'_, AdmissionCache> {
        crate::diagnostics::count!(reference_admission_cache_misses);
        let realm = &ctx.creation.realm;
        let imports = ctx.creation.imports();
        let global = realm.global_object();
        let sites: Box<[u8]> = self
            .sites
            .iter()
            .map(|site| match site.target {
                ReferenceTarget::Received => BOUND | IMMUTABLE,
                ReferenceTarget::Name
                    if imports.contains_key(&site.name)
                        || realm.cell(&site.name).is_some_and(|c| {
                            c.metadata().kind == crate::binding::BindingKind::Lexical
                        }) =>
                {
                    BOUND | IMMUTABLE
                }
                ReferenceTarget::Name => global
                    .as_ref()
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
        let layout = global.map_or_else(
            crate::value::layout::LayoutVersion::empty,
            crate::ObjectRef::layout_revision,
        );
        let generation = realm.binding_cells().generation();
        if all_bound && imports.is_empty() {
            let lid = layout
                .shared_ordinary_layout_id_in(realm.atoms())
                .map_or(0, |id| id.get());
            let mut flags = 0_u8;
            if skip {
                flags |= FAST_SKIP | FAST_ALL_BOUND;
            } else if lid != 0 {
                flags |= FAST_ALL_BOUND;
            }
            self.fast_realm_uid.set(realm.uid());
            self.fast_realm_gen.set(generation);
            self.fast_layout_id.set(lid);
            self.fast_flags.set(flags);
        } else {
            self.fast_flags.set(0);
            self.fast_realm_uid.set(0);
            self.fast_realm_gen.set(0);
            self.fast_layout_id.set(0);
        }
        *self.admission.borrow_mut() = Some(AdmissionCache {
            realm: Rc::downgrade(realm),
            imports: (!imports.is_empty()).then(|| Rc::downgrade(imports)),
            generation,
            layout,
            sites,
            all_bound,
            skip,
        });
        std::cell::Ref::map(self.admission.borrow(), |cache| {
            cache.as_ref().expect("admission proof just stored")
        })
    }
}
