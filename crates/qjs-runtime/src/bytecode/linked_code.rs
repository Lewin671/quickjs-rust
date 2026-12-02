//! Per-domain linking of a body's named property operands to atoms.
//!
//! A named property opcode (`GetPropNamed`, `SetPropNamed`) carries a
//! [`PropertyNameId`] into its body's [`PropertyNamePool`]: the symbolic
//! names, deduplicated by exact text and assigned once when the `Bytecode` is
//! built. The pool holds names, never atom ids, so the same compiled code
//! (a cached eval blueprint, a `Function` body, a module) can run under any
//! atom domain.
//!
//! The first named operation a body runs under a domain links it: every pool
//! name is interned once and the resulting atoms are cached on the body.
//! Every later dispatch under that domain indexes the cached link; it never
//! interns, hashes or compares a name.
//!
//! The invariant that keeps foreign ids out: an atom is only read from a link
//! whose recorded domain is the domain the caller asked for. The primary link
//! belongs to the first domain and never changes, so a dispatch borrows its
//! atom without a reference-count update. A body run under another domain,
//! or after its primary domain died, uses a short bounded list of foreign
//! links that re-intern by content; those dispatches clone the atom out so no
//! borrow of the list survives the operation. A link records its domain
//! weakly, which pins the domain's allocation, so a later domain at a reused
//! address can never match a dead domain's link.
//!
//! Per-body IC domain guard (`IcDomainGuard`): `LayoutId` is monotonic starting
//! at 1 within each `AtomDomain`, so a shared `Bytecode` executed under a second
//! domain (for example via repeated `eval_bytecode(&bc)` calls) must never reuse
//! `LayoutId`s recorded under an earlier domain. `Bytecode::ic_domain` holds a
//! `WeakAtomDomain` (pinning the owning domain's allocation so its address can
//! never be reused while cached) alongside a cached `Cell<usize>` pointer for a
//! single-compare check at every VM entry (`Vm::with_frame_bytecode`) and user
//! function creation (`Function::new_user_compiled_inner`) — adding zero
//! instructions to `Vm::dispatch` or per-op hot paths.
//!
//! When a body is entered or instantiated under a different domain:
//! - If the primary owning domain is dead (`!owner.is_live()`) and no root `Vm`
//!   is actively executing the body (`active_roots == 0`), both
//!   `bind_ic_domain_for_root` and `bind_ic_domain_for_function` rebind in place:
//!   they clear every site table (`named_get_sites`, `named_set_sites`,
//!   `global_caches`, `local_global_caches`, `enum_caches`) and per-realm
//!   `template_objects` (releasing all strong old-domain objects/cells/layouts)
//!   before replacing the weak handle, with zero clones.
//! - If the primary owning domain is still live (or a root `Vm` is actively
//!   executing — including if a host leaked a `Vm` with `std::mem::forget`,
//!   which safely falls back to the foreign cache without mutating live sites),
//!   the guard keeps a per-domain cache (`foreign`) of exactly one fresh
//!   `Rc<Bytecode>` clone per `(body, domain)`, pruned when its domain dies.
//!   Past `MAX_FOREIGN_IC_DOMAINS` entries only idle clones (no closure or
//!   frame holds them) are evicted, so a domain with live closures always finds
//!   its clone again and all closures of that body in that domain share one
//!   warm IC table. A dead primary still answers a domain from its existing
//!   clone. Template objects are keyed by `(site, realm)` and the table is
//!   shared by the primary and every clone, so template identity never depends
//!   on which clone runs; rebinding prunes only entries of dead realms.
//!
//! `MegaTable` is strictly per-domain on `AtomDomain` (verifying
//! `store.domain().ptr_eq(domain)` on every probe), so no IC site or
//! megamorphic entry can alias across domains.

use std::cell::{Cell, OnceCell, RefCell};
use std::fmt;
use std::ops::Deref;
use std::rc::Rc;

use crate::RuntimeError;
use crate::property::atom::{Atom, AtomDomain, WeakAtomDomain};
use crate::value::name_hash::NameMap;

use super::ir::{Bytecode, Op};

/// Foreign-domain links kept per body beyond the primary one.
const MAX_FOREIGN_LINKS: usize = 4;

/// Foreign-domain IC/template body clones kept per body beyond the primary one.
const MAX_FOREIGN_IC_DOMAINS: usize = 4;

/// The index of a named property operand in its body's name pool.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct PropertyNameId(u32);

impl PropertyNameId {
    /// The value the compiler emits; `Bytecode` construction assigns the
    /// real index before the code can run.
    pub(super) const UNASSIGNED: Self = Self(u32::MAX);

    fn index(self) -> usize {
        self.0 as usize
    }
}

/// The distinct symbolic names of one body's named property operands.
#[derive(Clone, Debug, Default)]
pub(super) struct PropertyNamePool(Rc<[Rc<str>]>);

impl PropertyNamePool {
    /// Assigns every named property operand in `code` its pool index and
    /// returns the pool. Equal texts share one entry.
    pub(super) fn assign(code: &mut [Op]) -> Self {
        let mut ids: NameMap<Rc<str>, PropertyNameId> = NameMap::default();
        let mut names: Vec<Rc<str>> = Vec::new();
        for op in code {
            let (Op::GetPropNamed { key, name, .. } | Op::SetPropNamed { key, name, .. }) = op
            else {
                continue;
            };
            *name = match ids.get(key.as_ref()) {
                Some(id) => *id,
                None => {
                    let id = PropertyNameId(
                        u32::try_from(names.len()).expect("a name pool is smaller than its code"),
                    );
                    names.push(Rc::clone(key));
                    ids.insert(Rc::clone(key), id);
                    id
                }
            };
        }
        Self(names.into())
    }

    pub(super) fn names(&self) -> &[Rc<str>] {
        &self.0
    }

    fn link(&self, domain: &AtomDomain) -> Result<LinkedCode, RuntimeError> {
        crate::diagnostics::count!(named_operand_links);
        let atoms = self
            .0
            .iter()
            .map(|name| domain.intern(name))
            .collect::<Box<[Atom]>>();
        Ok(LinkedCode {
            domain: domain.downgrade(),
            atoms,
        })
    }
}

/// One body's pool linked to one domain: `atoms[i]` is pool name `i`.
struct LinkedCode {
    domain: WeakAtomDomain,
    atoms: Box<[Atom]>,
}

/// The cached links of one body.
#[derive(Default)]
pub(super) struct AtomLinks {
    primary: OnceCell<LinkedCode>,
    foreign: RefCell<Vec<LinkedCode>>,
}

/// Tracks the single [`AtomDomain`] that currently owns a [`Bytecode`]'s
/// inline-cache sites.
///
/// Wrapped in `Rc` so `Bytecode::clone` (which shares `Rc<CacheData>` sites)
/// shares the exact same domain guard. Holding `WeakAtomDomain` in `owner`
/// pins the domain's allocation so `domain_ptr` can never alias a later domain.
#[derive(Clone, Default)]
pub(super) struct IcDomainGuard(Rc<IcDomainState>);

#[derive(Default)]
struct IcDomainState {
    domain_ptr: Cell<usize>,
    /// Active root `Vm` instances borrowing this `Bytecode` as their primary
    /// root. If a host leaks an active `Vm` (`std::mem::forget`), this counter
    /// stays non-zero, which is safe: other domains use the cached per-domain
    /// foreign clone instead of mutating in-use sites.
    active_roots: Cell<u32>,
    owner: RefCell<Option<WeakAtomDomain>>,
    /// Exactly one fresh clone per live foreign domain, pruned when the domain
    /// dies; beyond [`MAX_FOREIGN_IC_DOMAINS`] only idle clones are evicted.
    foreign: RefCell<Vec<(WeakAtomDomain, Rc<Bytecode>)>>,
    #[cfg(test)]
    clone_count: Cell<usize>,
}

impl IcDomainGuard {
    fn for_domain(domain: &AtomDomain) -> Self {
        Self(Rc::new(IcDomainState {
            domain_ptr: Cell::new(domain.identity_ptr()),
            active_roots: Cell::new(0),
            owner: RefCell::new(Some(domain.downgrade())),
            foreign: RefCell::new(Vec::new()),
            #[cfg(test)]
            clone_count: Cell::new(0),
        }))
    }
}

impl fmt::Debug for IcDomainGuard {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("IcDomainGuard")
            .field("populated", &(self.0.domain_ptr.get() != 0))
            .finish()
    }
}

impl Clone for AtomLinks {
    /// Links are a cache of the immutable pool; a clone relinks on demand.
    fn clone(&self) -> Self {
        Self::default()
    }
}

impl fmt::Debug for AtomLinks {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AtomLinks")
            .field("primary", &self.primary.get().is_some())
            .field("foreign", &self.foreign.borrow().len())
            .finish()
    }
}

/// A named operand's atom: borrowed from the primary link, or owned when it
/// came from a foreign link.
pub(super) enum LinkedName<'a> {
    Primary(&'a Atom),
    Foreign(Atom),
}

impl Deref for LinkedName<'_> {
    type Target = Atom;

    #[inline]
    fn deref(&self) -> &Atom {
        match self {
            Self::Primary(atom) => atom,
            Self::Foreign(atom) => atom,
        }
    }
}

impl Bytecode {
    /// Binds a root `Vm`'s bytecode to `domain`:
    /// - Fast path (no domain state or already bound to `domain`): returns `None`.
    /// - Unpopulated or previous primary domain is dead (`!owner.is_live()`)
    ///   with `active_roots == 0`: clears all IC sites and `template_objects`
    ///   in place, rebinds primary to `domain`, and returns `None` (zero clones).
    /// - Previous primary domain is still live (or `active_roots > 0`): returns
    ///   the single cached per-domain clone from `foreign` (creating at most one
    ///   clone per `(body, domain)`).
    #[inline(always)]
    pub(super) fn bind_ic_domain_for_root(&self, domain: &AtomDomain) -> Option<Rc<Self>> {
        if !self.has_domain_state {
            return None;
        }
        let state = &self.ic_domain.0;
        if state.domain_ptr.get() == domain.identity_ptr() {
            state.active_roots.set(state.active_roots.get() + 1);
            return None;
        }
        self.bind_ic_domain_slow(domain, true)
    }

    /// Decrements the active-root counter on `Vm::drop`.
    #[inline]
    pub(super) fn release_active_root(&self) {
        if self.has_domain_state {
            let active = &self.ic_domain.0.active_roots;
            let current = active.get();
            if current > 0 {
                active.set(current - 1);
            }
        }
    }

    /// Binds a user function's bytecode to its creation `domain`:
    /// - Fast path (no domain state or already bound to `domain`): returns `None`.
    /// - Unpopulated or previous primary domain is dead (`!owner.is_live()`)
    ///   with `active_roots == 0`: clears all IC sites and `template_objects`
    ///   in place, rebinds primary to `domain`, and returns `None` (zero clones).
    /// - Previous primary domain is still live: returns the single cached
    ///   per-domain clone from `foreign` so all closures of this literal in
    ///   `domain` share one warm IC table and per-realm template cache.
    #[inline(always)]
    pub(crate) fn bind_ic_domain_for_function(&self, domain: &AtomDomain) -> Option<Rc<Self>> {
        if !self.has_domain_state {
            return None;
        }
        if self.ic_domain.0.domain_ptr.get() == domain.identity_ptr() {
            return None;
        }
        self.bind_ic_domain_slow(domain, false)
    }

    #[cold]
    #[inline(never)]
    fn bind_ic_domain_slow(&self, domain: &AtomDomain, is_root: bool) -> Option<Rc<Self>> {
        let state = &self.ic_domain.0;
        let prev_ptr = state.domain_ptr.get();
        if prev_ptr == 0 {
            *state.owner.borrow_mut() = Some(domain.downgrade());
            state.domain_ptr.set(domain.identity_ptr());
            if is_root {
                state.active_roots.set(1);
            }
            return None;
        }
        let prev_live = state
            .owner
            .borrow()
            .as_ref()
            .is_some_and(WeakAtomDomain::is_live);
        if !prev_live && state.active_roots.get() == 0 {
            // A clone already serving `domain` keeps serving it, so closures
            // made before and after this point share one body.
            if let Some((_, cached)) = state.foreign.borrow().iter().find(|(w, _)| w.is(domain)) {
                return Some(Rc::clone(cached));
            }
            // Previous domain is dead and no active root borrows `self`: clear
            // all per-domain/per-realm state BEFORE dropping the previous weak
            // handle so no stale LayoutId or realm object can survive.
            self.clear_all_domain_state();
            state.foreign.borrow_mut().retain(|(w, _)| w.is_live());
            *state.owner.borrow_mut() = Some(domain.downgrade());
            state.domain_ptr.set(domain.identity_ptr());
            if is_root {
                state.active_roots.set(1);
            }
            return None;
        }
        // Primary domain is still live (or an active root is running): share at
        // most one clone per foreign domain.
        let mut foreign = state.foreign.borrow_mut();
        if let Some((_, cached)) = foreign.iter().find(|(w, _)| w.is(domain)) {
            return Some(Rc::clone(cached));
        }
        foreign.retain(|(w, _)| w.is_live());
        if foreign.len() >= MAX_FOREIGN_IC_DOMAINS {
            // Evict only a clone no closure or frame still uses: a clone in use
            // must stay findable so later closures of this literal in its
            // domain share it. Live domains with live closures can exceed the
            // cap; each still gets exactly one clone.
            if let Some(idle) = foreign
                .iter()
                .position(|(_, body)| Rc::strong_count(body) == 1)
            {
                foreign.remove(idle);
            }
        }
        let fresh = Rc::new(self.clone_with_fresh_domain_state(domain));
        #[cfg(test)]
        state.clone_count.set(state.clone_count.get() + 1);
        foreign.push((domain.downgrade(), Rc::clone(&fresh)));
        Some(fresh)
    }

    fn clear_all_domain_state(&self) {
        for site in &self.reg_code.named_get_sites {
            site.cache.clear();
        }
        for site in &self.reg_code.named_set_sites {
            if let Some(cache) = &site.cache {
                cache.clear();
            }
        }
        for cache in &self.reg_code.global_caches {
            cache.clear();
        }
        for cache in self.reg_code.local_global_caches.iter().flatten() {
            cache.clear();
        }
        for cache in &self.reg_code.enum_caches {
            cache.clear();
        }
        // Templates are keyed by realm, not domain, and shared with live
        // foreign clones: drop only entries whose realm is gone.
        self.template_objects
            .borrow_mut()
            .retain(|entry| entry.realm.strong_count() > 0);
    }

    fn clone_with_fresh_domain_state(&self, domain: &AtomDomain) -> Self {
        let mut cloned = self.clone();
        for site in &mut cloned.reg_code.named_get_sites {
            site.cache = site.cache.fresh_copy();
        }
        for site in &mut cloned.reg_code.named_set_sites {
            if let Some(cache) = &mut site.cache {
                *cache = cache.fresh_copy();
            }
        }
        for cache in &mut cloned.reg_code.enum_caches {
            *cache = super::enumerate_keys_cache::EnumerateKeysCache::default();
        }
        cloned.ic_domain = IcDomainGuard::for_domain(domain);
        cloned
    }

    /// Number of foreign-domain clones created from this body's IC guard.
    #[cfg(test)]
    pub(super) fn ic_domain_clone_count(&self) -> usize {
        self.ic_domain.0.clone_count.get()
    }

    /// Current cached foreign-domain clone count on this body's IC guard.
    #[cfg(test)]
    pub(super) fn foreign_ic_domain_count(&self) -> usize {
        self.ic_domain.0.foreign.borrow().len()
    }

    /// O(1) non-allocating lookup of an already-linked primary-domain atom.
    #[inline(always)]
    pub(super) fn linked_property_name_if_linked(
        &self,
        domain: &AtomDomain,
        name: PropertyNameId,
    ) -> Option<&Atom> {
        let link = self.atom_links.primary.get()?;
        if link.domain.is(domain) {
            link.atoms.get(name.index())
        } else {
            None
        }
    }

    /// The atom for named operand `name` in `domain`, linking this body to
    /// `domain` on first use.
    #[inline]
    pub(super) fn linked_property_name(
        &self,
        domain: &AtomDomain,
        name: PropertyNameId,
    ) -> Result<LinkedName<'_>, RuntimeError> {
        if let Some(link) = self.atom_links.primary.get()
            && link.domain.is(domain)
            && let Some(atom) = link.atoms.get(name.index())
        {
            debug_assert!(atom.belongs_to(domain));
            return Ok(LinkedName::Primary(atom));
        }
        self.link_property_name(domain, name)
    }

    #[cold]
    #[inline(never)]
    fn link_property_name(
        &self,
        domain: &AtomDomain,
        name: PropertyNameId,
    ) -> Result<LinkedName<'_>, RuntimeError> {
        let index = name.index();
        if index >= self.property_names.names().len() {
            return Err(RuntimeError {
                thrown: None,
                message: "named property operand is not in its body's name pool".to_owned(),
            });
        }
        if self.atom_links.primary.get().is_none() {
            // Interning runs no JavaScript, so nothing can fill the cell
            // between this check and the set.
            let link = self.property_names.link(domain)?;
            let link = self.atom_links.primary.get_or_init(|| link);
            if link.domain.is(domain) {
                return Ok(LinkedName::Primary(&link.atoms[index]));
            }
        }
        let mut foreign = self.atom_links.foreign.borrow_mut();
        if let Some(link) = foreign.iter().find(|link| link.domain.is(domain)) {
            return Ok(LinkedName::Foreign(link.atoms[index].clone()));
        }
        foreign.retain(|link| link.domain.is_live());
        if foreign.len() >= MAX_FOREIGN_LINKS {
            foreign.remove(0);
        }
        let link = self.property_names.link(domain)?;
        let atom = link.atoms[index].clone();
        foreign.push(link);
        Ok(LinkedName::Foreign(atom))
    }

    /// The symbolic names of this body's named property operands.
    #[cfg(test)]
    pub(super) fn property_name_pool(&self) -> &[Rc<str>] {
        self.property_names.names()
    }

    /// Domains this body currently holds links for (primary and foreign).
    #[cfg(test)]
    pub(super) fn linked_domain_count(&self) -> usize {
        usize::from(self.atom_links.primary.get().is_some())
            + self.atom_links.foreign.borrow().len()
    }
}

#[cfg(test)]
mod tests;
