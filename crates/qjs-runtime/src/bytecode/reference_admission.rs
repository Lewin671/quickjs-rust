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
use crate::context::{ActivationContext, CreationContext};
use std::rc::{Rc, Weak};

/// Lightweight structural inputs for reference-plan admission without forcing
/// eager `ActivationContext` materialization on indexed frames.
#[derive(Clone, Copy)]
pub(super) struct AdmissionContext<'a> {
    pub(super) creation: &'a Rc<CreationContext>,
    pub(super) has_scope_cursor: bool,
    pub(super) has_global_root: bool,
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
    pub(super) fn needs_dynamic_resolution<'a>(
        &self,
        ctx: impl Into<AdmissionContext<'a>>,
    ) -> bool {
        let ctx = ctx.into();
        self.dynamic || !self.sites.is_empty() && !self.simple_context(ctx)
    }

    /// Whether the whole activation may run without any reference event.
    pub(super) fn can_skip<'a>(&self, ctx: impl Into<AdmissionContext<'a>>) -> bool {
        let ctx = ctx.into();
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

    /// Whether every checked reference site in this plan is currently bound
    /// under `ctx`'s realm generation and `globalThis` layout.
    ///
    /// When `true` and the frame has no active saved references
    /// (`active_reference_count == 0`), no binding scope, and no direct-eval
    /// `with` stack, `run_frame_dispatch::<false>` may elide `BindingBoundary`
    /// across the segment under two closure invariants:
    ///
    /// 1. **Structural closure of `<false>`**: every opcode arm in
    ///    `run_frame_dispatch::<false>` either finishes on a pure fast path
    ///    (`break 'seq`) without running user JS, or misses (`break 'dispatch`)
    ///    back to `Vm::dispatch`, which re-runs `must_use_slow_dispatch`
    ///    (re-checking `all_bound_now`) before entering the next segment.
    ///    `allow_fast_calls` is disabled when `REFERENCE_HOOKS != 0`, so JS
    ///    callees always exit the segment.
    /// 2. **Whitelist closure of in-segment native calls**: `RegOp::Call`
    ///    attempts `vm_fast_native::try_fast_native_slice_call_in_regs`
    ///    (`crates/qjs-runtime/src/bytecode/vm/dispatch.rs:469`) before
    ///    checking `allow_fast_calls`, staying in-segment on hit. Soundness
    ///    therefore depends on `eval_fast_native_in_place`
    ///    (`crates/qjs-runtime/src/bytecode/vm_fast_native.rs:160`) admitting
    ///    only natives that cannot re-enter the JS VM, run user code, or
    ///    unbind/modify global object properties (all 100 admitted
    ///    `NativeFunction` variants were audited by the lead at `091372f5`).
    pub(super) fn all_bound_now<'a>(&self, ctx: impl Into<AdmissionContext<'a>>) -> bool {
        let ctx = ctx.into();
        if self.needs_dynamic_resolution(ctx) {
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
                return cache.all_bound;
            }
        }
        self.prove(ctx).all_bound
    }

    /// Fast inline check for `RegOp::BindingBoundary` when `binding_scope` is
    /// `None` and `active_reference_count == 0`: returns `true` when every
    /// start in `event_index` is elidable under the current structural proof.
    #[inline(always)]
    pub(super) fn try_elide_event_inline<'a>(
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
    pub(super) fn start_elidable<'a>(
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
    pub(super) fn select_checked_starts(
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
    pub(super) fn cleanup_checked(&self, pc: usize, env: &mut crate::context::Context<'_>) {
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

#[cfg(test)]
mod tests {
    use crate::{Runtime, Value};

    #[test]
    fn segment_reference_elision_switches_back_to_slow_after_mid_frame_delete() {
        let rt = Runtime::new();
        let realm = rt.main_realm();
        // Configurable globals `x` and `z` start bound so the function enters
        // `run_frame_dispatch::<false>` via `all_bound_now`; `delZ()` deletes
        // `globalThis.z` on a segment-exiting call, forcing the next segment to
        // switch back to `SLOW = true` and save an unresolvable reference for
        // `z` BEFORE the RHS creates `globalThis.z = 99` (ES2025 6.2.5.6).
        assert_eq!(
            realm.eval(
                r#"
                globalThis.x = 1;
                globalThis.z = 2;
                function delZ() { delete globalThis.z; return 10; }
                function run() {
                    'use strict';
                    x = delZ();
                    let threw = false;
                    try {
                        z = (globalThis.z = 99, 7);
                    } catch (e) {
                        threw = e instanceof ReferenceError;
                    }
                    return x + ':' + threw + ':' + globalThis.z;
                }
                run();
                "#
            ),
            Ok(Value::string("10:true:99".into()))
        );
    }

    #[test]
    fn segment_reference_elision_handles_sloppy_global_loop_and_lexical_shadow() {
        let rt = Runtime::new();
        let realm = rt.main_realm();
        assert_eq!(
            realm.eval(
                r#"
                bitwiseVal = 4294967296;
                for (var i = 0; i < 200; i++) {
                    bitwiseVal = bitwiseVal & i;
                }
                bitwiseVal;
                "#
            ),
            Ok(Value::number(0.0))
        );
        assert_eq!(
            realm.eval(
                r#"
                globalThis.shad = 1;
                function bump() { shad = 5; return shad; }
                let before = bump();
                before;
                "#
            ),
            Ok(Value::number(5.0))
        );
        assert_eq!(
            realm.eval("let shad = 50; let after = bump(); after + ':' + globalThis.shad;"),
            Ok(Value::string("5:5".into()))
        );
    }

    #[test]
    fn segment_reference_elision_preserves_in_segment_native_and_post_delete_slow_switch() {
        let rt = Runtime::new();
        let realm = rt.main_realm();
        // Configurable sloppy globals updated through in-segment whitelisted
        // natives (`Math.imul` / `Math.floor`, `vm_fast_native.rs:160`) keep
        // the native call between `BindingBoundary` and `PutValue` inside a
        // single `<false>` segment on a `REFERENCE_HOOKS` frame, and a later
        // `delete` still exits and switches back to `SLOW = true` before the
        // strict-mode delete-before-RHS-creation assignment.
        assert_eq!(
            realm.eval(
                r#"
                globalThis.acc = 1;
                globalThis.target = 2;
                const imul = Math.imul;
                const floor = Math.floor;
                function runNativeThenDelete() {
                    'use strict';
                    for (let i = 1; i <= 50; i++) {
                        acc = imul(acc + floor(i + 0.7), 3) & 0xffff;
                    }
                    const afterLoop = acc;
                    delete globalThis.target;
                    let threw = false;
                    try {
                        target = (globalThis.target = 77, floor(9.8));
                    } catch (e) {
                        threw = e instanceof ReferenceError;
                    }
                    return afterLoop + ':' + threw + ':' + globalThis.target;
                }
                runNativeThenDelete();
                "#
            ),
            Ok(Value::string("9216:true:77".into()))
        );
    }
}
