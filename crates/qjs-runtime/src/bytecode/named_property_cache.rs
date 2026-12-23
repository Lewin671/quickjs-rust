//! Per-site mono/four-way/mega caches over complete pure lookup outcomes.
//! Layout identity implies [[Prototype]]; inherited hits use one prototype
//! generation plus a weak prototype constant or live unstable-holder slot.
//! Own slots always load live; ICs never own a receiver or heap constant.
//! The first mono entry is immutable. Disable its marker before replacement;
//! its inactive weak metadata survives only until this bounded site is dropped.
//! Shared bytecode sites use Rc handles; loop-owned sites keep this same data
//! inline in their existing program vector. Code clones start local sites cold.
//!
//! Cross-domain `LayoutId` safety: `LayoutId` is monotonic within one
//! `AtomDomain` starting at 1, so bare numeric ids could alias across domains
//! if a shared `Bytecode` executes under a second domain.
//! `Bytecode::bind_ic_domain_for_root` / `bind_ic_domain_for_function` guard
//! every VM entry (`Vm::with_frame_bytecode`) and user-function creation
//! (`Function::new_user_compiled_inner`) with a `WeakAtomDomain`-pinned owner
//! check: sequential root domain switches clear every site table (`named_get_sites`,
//! `named_set_sites`, `global_caches`, `local_global_caches`, `enum_caches`)
//! before dropping the old weak handle, and re-entrant roots or second-domain
//! closures receive a fresh `Bytecode` clone with unshared IC sites — adding
//! zero instructions to `Vm::dispatch`. `MegaTable` lives per-domain on
//! `AtomDomain` and checks `store.domain().ptr_eq(domain)` on every probe, so
//! it never shares entries across domains.
use crate::property::atom::{AtomDomain, KeyLease, WeakKeyLease};
use crate::value::{
    AccessorHalf, OwnDataPropertyWrite, POLY_MISSING_BIT, POLY_NON_OWN_BIT, POLY_READONLY_BIT,
    POLY_SLOT_MASK, POLY_WRITABLE_BIT, PolySharedMatch,
    layout::{LayoutVersion, StructuralDependency},
    named::{NamedTarget, Probe, Virtual, WeakTarget},
};
use crate::{ObjectRef, Property, Value};
use std::{
    cell::{Cell, OnceCell, RefCell},
    ops::Deref,
    rc::Rc,
};
mod constants;
mod misses;
mod stores;
pub(crate) use constants::Constant;
#[cfg(test)]
mod constant_tests;
#[cfg(test)]
mod tests;
use stores::AddEntry;
#[derive(Clone, Debug)]
pub(super) struct NamedPropertyCache(Rc<CacheData>);
#[derive(Debug, Default)]
pub(super) struct CacheData {
    first: OnceCell<Entry>,
    first_active: Cell<bool>,
    has_add: Cell<bool>,
    state: RefCell<State>,
    /// Fast-path monomorphic layout ID within the site's domain (`0` = inactive).
    /// Used for both own-shared data reads (`MONO_PROTO_CONST_BIT == 0`) and
    /// monomorphic prototype-constant reads (`MONO_PROTO_CONST_BIT == 1`).
    /// Never reused; never a raw pointer.
    mono_layout_id: Cell<u64>,
    /// Low 29 bits = slot index (`<= MAX_LAYOUT_SLOT`, shared layouts cap at
    /// `DICTIONARY_WIDTH = 128`); bit 29 = `MONO_WRITABLE_BIT`;
    /// bit 30 = `MONO_VERIFY_BIT`; bit 31 = `MONO_PROTO_CONST_BIT` (sign bit).
    mono_slot_flags: Cell<u32>,
    local_slot: Option<u16>,
}
const MONO_SLOT_MASK: u32 = crate::value::layout::MAX_LAYOUT_SLOT;
const MONO_WRITABLE_BIT: u32 = 1 << 29;
const MONO_VERIFY_BIT: u32 = 1 << 30;
const MONO_PROTO_CONST_BIT: u32 = 1 << 31;
/// Sentinel `mono_layout_id` for `Entries::Mega` sites (`AtomDomain::next_layout_id`
/// aborts before ever minting `u64::MAX`). Paired with `MONO_PROTO_CONST_BIT`
/// so `get_hot_own_shared_into` falls straight into `get_slow_into` with zero
/// extra instructions in `Vm::dispatch`, and `get_slow_into` jumps directly to
/// `MegaTable` without borrowing `self.state`.
const MONO_MEGA_SENTINEL: u64 = u64::MAX;
const _: () = assert!(MONO_SLOT_MASK == 0x1fff_ffff);
#[derive(Debug)]
struct SharedPolyData {
    /// Never-reused `LayoutId`s within the site's domain (`0` = empty or foreign/non-ordinary).
    layout_ids: [u64; 4],
    /// Low 29 bits = slot index (`POLY_SLOT_MASK`); bits 29..31 = `POLY_*_BIT` kind flags.
    slots: [u32; 4],
    entries: [Entry; 4],
}
#[derive(Debug, Default)]
struct State {
    entries: Entries,
    key: Option<WeakKeyLease>,
    add: Option<Box<[Option<AddEntry>; 4]>>,
    #[cfg(debug_assertions)]
    name: Option<crate::JsString>,
}
#[derive(Debug, Default)]
enum Entries {
    #[default]
    Empty,
    MonoFirst,
    Mono(Box<Entry>),
    Poly(Box<[Entry; 4]>),
    SharedPoly(Box<SharedPolyData>),
    Mega,
}
#[derive(Clone, Debug)]
struct Entry {
    version: LayoutVersion,
    slot: u32,
    flags: u32,
    chain: Option<Box<Chain>>,
}
#[derive(Clone, Debug)]
struct Chain {
    holder: Option<WeakTarget>,
    validity: StructuralDependency,
    constant: Option<Constant>,
}
const DATA: u32 = 0;
const ACCESSOR: u32 = 1;
const MISSING: u32 = 2;
const VIRTUAL: u32 = 3;
const OWN: u32 = 1 << 3;
const WRITABLE: u32 = 1 << 4;
const WRITE_FORBIDDEN: u32 = 1 << 5;
const VERIFY: u32 = 1 << 6;
const FIRST_HOLDER: u32 = 1 << 7;
const SHARED: u32 = 1 << 8;
#[cfg(target_pointer_width = "64")]
const _: () = assert!(std::mem::size_of::<Entry>() == 32);
#[cfg(all(target_pointer_width = "64", not(debug_assertions)))]
const _: () = assert!(std::mem::size_of::<CacheData>() <= 112);
#[derive(Debug)]
pub(super) enum ReadOutcome {
    Value(Value),
    Accessor(Property),
}
#[cfg(any(test, debug_assertions))]
impl ReadOutcome {
    fn value(self) -> Option<Value> {
        match self {
            Self::Value(v) => Some(v),
            _ => None,
        }
    }
}
#[derive(Clone)]
struct Resolution {
    probe: Probe,
    holder: Option<WeakTarget>,
    inherited: bool,
    first_holder: bool,
}
impl Resolution {
    #[cfg(any(test, debug_assertions))]
    fn identity(&self) -> Option<(u8, usize)> {
        if self.inherited {
            self.holder.as_ref().map(WeakTarget::identity)
        } else {
            None
        }
    }
    fn fetch(&self, target: NamedTarget<'_>) -> Option<ReadOutcome> {
        if self.probe == Probe::Missing {
            return Some(ReadOutcome::Value(Value::undefined()));
        }
        if self.inherited {
            self.holder
                .as_ref()?
                .upgrade()?
                .with_named_target(|t| fetch_probe(t, self.probe))?
        } else {
            fetch_probe(target, self.probe)
        }
    }
}
fn fetch_probe(target: NamedTarget<'_>, probe: Probe) -> Option<ReadOutcome> {
    Some(match probe {
        Probe::Data { slot, .. } => ReadOutcome::Value(target.load_data(slot)?),
        Probe::Accessor { slot } => ReadOutcome::Accessor(target.load_accessor(slot)?),
        Probe::Virtual(hook) => ReadOutcome::Value(target.virtual_value(hook)?),
        Probe::Missing => ReadOutcome::Value(Value::undefined()),
        Probe::Exotic => return None,
    })
}
impl Default for NamedPropertyCache {
    fn default() -> Self {
        Self(Rc::new(CacheData::default()))
    }
}
impl Deref for NamedPropertyCache {
    type Target = CacheData;
    #[inline(always)]
    fn deref(&self) -> &CacheData {
        &self.0
    }
}
impl NamedPropertyCache {
    pub(super) fn for_local(slot: usize) -> Self {
        Self(Rc::new(CacheData {
            local_slot: u16::try_from(slot).ok(),
            ..CacheData::default()
        }))
    }

    /// Creates a fresh, unshared cold site keeping only immutable site metadata
    /// (`local_slot`), used when a second concurrently live `AtomDomain`
    /// clones a shared `Bytecode`.
    pub(super) fn fresh_copy(&self) -> Self {
        Self(Rc::new((*self.0).clone()))
    }
}
impl Clone for CacheData {
    /// A code clone keeps its immutable configuration and learns its own sites.
    fn clone(&self) -> Self {
        Self {
            local_slot: self.local_slot,
            ..Self::local_site()
        }
    }
}
impl Entry {
    fn empty() -> Self {
        Self {
            version: LayoutVersion::empty(),
            slot: 0,
            flags: DATA | OWN,
            chain: None,
        }
    }
    /// Returns `Some(None)` for an empty way, `Some(Some(packed_slot))` for an
    /// admitted shared-poly way, or `None` if this entry requires `Entries::Poly`.
    fn shared_poly_slot(&self) -> Option<Option<u32>> {
        if !self.version.is_shared() {
            return None;
        }
        if !self.version.is_alive() {
            return (self.flags == (DATA | OWN) && self.slot == 0 && self.chain.is_none())
                .then_some(None);
        }
        if self.flags & (7 | OWN) == DATA | OWN
            && self.chain.is_none()
            && self.slot <= POLY_SLOT_MASK
        {
            let mut packed = self.slot & POLY_SLOT_MASK;
            if self.flags & WRITE_FORBIDDEN == 0 {
                if self.flags & WRITABLE != 0 {
                    packed |= POLY_WRITABLE_BIT;
                } else {
                    packed |= POLY_READONLY_BIT;
                }
            }
            return Some(Some(packed));
        }
        if self.flags & 7 == MISSING {
            return Some(Some(POLY_NON_OWN_BIT | POLY_MISSING_BIT));
        }
        if self.flags & (7 | OWN) == DATA
            && self.chain.as_ref().is_some_and(|c| c.constant.is_some())
        {
            return Some(Some(POLY_NON_OWN_BIT));
        }
        None
    }
    fn probe(&self) -> Probe {
        match self.flags & 7 {
            DATA => Probe::Data {
                slot: self.slot,
                writable: self.flags & WRITABLE != 0,
            },
            ACCESSOR => Probe::Accessor { slot: self.slot },
            MISSING => Probe::Missing,
            VIRTUAL => Probe::Virtual(match self.slot {
                0 => Virtual::ArrayLength,
                1 => Virtual::FunctionName,
                2 => Virtual::FunctionLength,
                3 => Virtual::FunctionPrototype,
                4 => Virtual::FunctionCaller,
                _ => Virtual::FunctionArguments,
            }),
            _ => unreachable!(),
        }
    }
    #[inline]
    fn matches(&self, target: NamedTarget<'_>) -> bool {
        (if self.flags & SHARED != 0 {
            target.matches_shared_version(&self.version)
        } else {
            target.matches_version(&self.version)
        }) && self.chain.as_ref().is_none_or(|c| c.validity.is_valid())
    }
    #[cfg(debug_assertions)]
    fn resolution(&self) -> Resolution {
        Resolution {
            probe: self.probe(),
            holder: self.chain.as_ref().and_then(|c| c.holder.clone()),
            inherited: self.chain.is_some(),
            first_holder: self.flags & FIRST_HOLDER != 0,
        }
    }
    fn fetch(&self, target: NamedTarget<'_>) -> Option<ReadOutcome> {
        if self.probe() == Probe::Missing {
            return Some(ReadOutcome::Value(Value::undefined()));
        }
        if let Some(chain) = &self.chain {
            if let Some(constant) = &chain.constant {
                return constant.fetch();
            }
            chain
                .holder
                .as_ref()?
                .upgrade()?
                .with_named_target(|t| fetch_probe(t, self.probe()))?
        } else {
            fetch_probe(target, self.probe())
        }
    }
    fn same_guard(&self, e: &Self) -> bool {
        self.version == e.version
    }
    fn stale(&self) -> bool {
        !self.version.is_alive() || self.chain.as_ref().is_some_and(|c| !c.validity.is_valid())
    }
}
impl Entries {
    fn mono<'a>(&'a self, first: &'a OnceCell<Entry>) -> Option<&'a Entry> {
        match self {
            Self::MonoFirst => first.get(),
            Self::Mono(e) => Some(e),
            _ => None,
        }
    }
    fn find<'a>(
        &'a self,
        target: NamedTarget<'_>,
        first: &'a OnceCell<Entry>,
    ) -> Option<&'a Entry> {
        match self {
            Self::MonoFirst | Self::Mono(_) => self.mono(first).filter(|e| e.matches(target)),
            Self::Poly(entries) => entries.iter().find(|e| e.matches(target)),
            Self::SharedPoly(poly) => poly.entries.iter().find(|e| e.matches(target)),
            _ => None,
        }
    }
    fn poly(
        ways: Box<[Entry; 4]>,
        site_domain: Option<&AtomDomain>,
        allow_string_wrapper: bool,
    ) -> Self {
        let mut layout_ids = [0_u64; 4];
        let mut slots = [0_u32; 4];
        let mut all_shared_poly = true;
        for i in 0..4 {
            let Some(packed_opt) = ways[i].shared_poly_slot() else {
                all_shared_poly = false;
                break;
            };
            if let Some(packed) = packed_opt {
                let allow_sw = allow_string_wrapper && (packed & POLY_NON_OWN_BIT) != 0;
                if let Some(domain) = site_domain {
                    if let Some((id, _)) = ways[i].version.shared_layout_id_in(domain, allow_sw) {
                        layout_ids[i] = id.get();
                        slots[i] = packed;
                    } else {
                        all_shared_poly = false;
                        break;
                    }
                }
            }
        }
        if all_shared_poly {
            Self::SharedPoly(Box::new(SharedPolyData {
                layout_ids,
                slots,
                entries: *ways,
            }))
        } else {
            Self::Poly(ways)
        }
    }
    fn record(
        &mut self,
        entry: Entry,
        first: &OnceCell<Entry>,
        site_domain: Option<&AtomDomain>,
        allow_string_wrapper: bool,
    ) {
        match self {
            Self::Empty if first.get().is_none() => {
                first.set(entry).expect("first monomorphic entry");
                *self = Self::MonoFirst;
            }
            Self::Empty => *self = Self::Mono(Box::new(entry)),
            Self::MonoFirst => {
                let old = first.get().expect("first entry");
                if old.same_guard(&entry)
                    && old.slot == entry.slot
                    && old.flags == entry.flags
                    && !old.stale()
                {
                    return;
                }
                if old.same_guard(&entry) || old.stale() {
                    *self = Self::Mono(Box::new(entry));
                } else {
                    *self = Self::poly(
                        Box::new([old.clone(), entry, Entry::empty(), Entry::empty()]),
                        site_domain,
                        allow_string_wrapper,
                    );
                }
            }
            Self::Mono(old) if old.same_guard(&entry) || old.stale() => **old = entry,
            Self::Mono(_) => {
                let Self::Mono(old) = std::mem::take(self) else {
                    unreachable!()
                };
                *self = Self::poly(
                    Box::new([*old, entry, Entry::empty(), Entry::empty()]),
                    site_domain,
                    allow_string_wrapper,
                );
            }
            Self::Poly(_) | Self::SharedPoly(_) => {
                let mut ways = match std::mem::take(self) {
                    Self::Poly(ways) => ways,
                    Self::SharedPoly(poly) => Box::new(poly.entries),
                    _ => unreachable!(),
                };
                if let Some(slot) = ways.iter_mut().find(|e| e.same_guard(&entry) || e.stale()) {
                    *slot = entry;
                    for way in ways.iter_mut() {
                        if way.stale() {
                            *way = Entry::empty();
                        }
                    }
                    *self = Self::poly(ways, site_domain, allow_string_wrapper);
                } else {
                    crate::diagnostics::count!(ic_poly_overflow_to_mega);
                    *self = Self::Mega;
                }
            }
            Self::Mega => {}
        }
    }
}

/// Outcome of the inline monomorphic own-shared read check in [`CacheData::get_mono_own_shared`].
pub(super) enum MonoOwnSharedGet {
    /// Monomorphic own-shared slot hit, returning the cloned property value in registers.
    Hit(Value),
    /// Active monomorphic site missed this object's layout (do not enter `get_slow_into`).
    MonoMiss,
    /// Site is not a monomorphic own-shared entry (empty, polymorphic, prototype, megamorphic);
    /// caller should route to [`CacheData::get_slow_into`].
    NonMono,
}

impl CacheData {
    /// Fresh metadata owned directly by one compiled program site.
    pub(super) fn local_site() -> Self {
        Self::default()
    }
    #[inline(always)]
    fn hot_mono(&self) -> Option<&Entry> {
        if self.first_active.get() {
            self.first.get()
        } else {
            None
        }
    }
    #[cfg(debug_assertions)]
    #[cold]
    #[inline(never)]
    fn verify_hot(&self, entry: &Entry, target: NamedTarget<'_>) {
        assert!(self.first_active.get());
        assert!(std::ptr::eq(entry, self.first.get().expect("active first")));
        if entry.flags & VERIFY != 0 {
            self.verify_entry(&self.state.borrow(), entry, target);
        }
    }
    #[cfg(debug_assertions)]
    #[cold]
    #[inline(never)]
    fn verify_mono(&self, target: NamedTarget<'_>) {
        let state = self.state.borrow();
        let entry = state.entries.mono(&self.first).expect("active mono entry");
        self.verify_entry(&state, entry, target);
    }
    pub(super) fn local_slot(&self) -> Option<usize> {
        self.local_slot.map(usize::from)
    }
    fn sync_mono_fast_path(
        &self,
        state: &State,
        site_domain: Option<&AtomDomain>,
        allow_string_wrapper: bool,
    ) {
        if matches!(state.entries, Entries::Mega) {
            self.mono_slot_flags.set(MONO_PROTO_CONST_BIT);
            self.mono_layout_id.set(MONO_MEGA_SENTINEL);
            return;
        }
        if let Some(entry) = state.entries.mono(&self.first)
            && let Some(domain) = site_domain
            && let Some((id, is_ordinary)) = entry
                .version
                .shared_layout_id_in(domain, allow_string_wrapper)
        {
            if entry.flags & (7 | OWN | SHARED) == DATA | OWN | SHARED
                && entry.slot <= MONO_SLOT_MASK
            {
                debug_assert!((entry.slot as usize) < crate::value::layout::DICTIONARY_WIDTH);
                let mut raw = entry.slot & MONO_SLOT_MASK;
                if is_ordinary && entry.flags & (WRITABLE | WRITE_FORBIDDEN) == WRITABLE {
                    raw |= MONO_WRITABLE_BIT;
                }
                if entry.flags & VERIFY != 0 {
                    raw |= MONO_VERIFY_BIT;
                }
                self.mono_slot_flags.set(raw);
                self.mono_layout_id.set(id.get());
                return;
            }
            if matches!(state.entries, Entries::MonoFirst)
                && entry.flags & (7 | OWN | SHARED) == DATA | SHARED
                && entry.chain.as_ref().is_some_and(|c| c.constant.is_some())
            {
                let mut raw = MONO_PROTO_CONST_BIT;
                if entry.flags & VERIFY != 0 {
                    raw |= MONO_VERIFY_BIT;
                }
                self.mono_slot_flags.set(raw);
                self.mono_layout_id.set(id.get());
                return;
            }
        }
        self.mono_layout_id.set(0);
        self.mono_slot_flags.set(0);
    }
    fn cached(&self, target: NamedTarget<'_>, accessor: bool) -> Option<ReadOutcome> {
        let state = self.state.borrow();
        // The monomorphic own-data path has one authority borrow: token compare
        // and a slot load, without Weak creation or descriptor/index access.
        if !accessor
            && let Some(entry) = state.entries.mono(&self.first)
            && entry.flags & 7 == DATA
            && entry.flags & OWN != 0
        {
            let Some(value) = target.load_matched_data(&entry.version, entry.slot) else {
                count_event(target, Event::Miss);
                return None;
            };
            #[cfg(debug_assertions)]
            self.verify_entry(&state, entry, target);
            count_event(target, Event::Hit);
            return Some(ReadOutcome::Value(value));
        }
        let Some(entry) = state.entries.find(target, &self.first) else {
            count_event(target, Event::Miss);
            return None;
        };
        #[cfg(debug_assertions)]
        self.verify_entry(&state, entry, target);
        if (entry.flags & 7 == ACCESSOR) != accessor {
            return None;
        }
        count_event(target, Event::Hit);
        entry.fetch(target)
    }
    #[cfg(debug_assertions)]
    #[cold]
    #[inline(never)]
    fn verify_entry(&self, state: &State, entry: &Entry, target: NamedTarget<'_>) {
        if entry.flags & VERIFY == 0 {
            return;
        }
        let name = state.name.as_ref().expect("verified site name");
        let expected = entry.resolution();
        let generic = resolve(target, name, None);
        assert!(
            generic.as_ref().is_some_and(|g| g.probe == expected.probe
                && g.inherited == expected.inherited
                && g.first_holder == expected.first_holder
                && g.identity() == expected.identity()),
            "IC complete outcome differs from pure generic lookup: {name}"
        );
        if let Some(constant) = entry.chain.as_ref().and_then(|c| c.constant.as_ref()) {
            let actual = constant.fetch();
            let expected = generic.and_then(|g| g.fetch(target));
            match (actual, expected) {
                (Some(ReadOutcome::Value(a)), Some(ReadOutcome::Value(b))) => {
                    assert!(a.same_value(&b))
                }
                (Some(ReadOutcome::Accessor(a)), Some(ReadOutcome::Accessor(b))) => {
                    assert_eq!(a.getter(), b.getter());
                    assert_eq!(a.setter(), b.setter());
                }
                (None, _) => (), // Dead weak payload must miss, never resurrect.
                _ => panic!("prototype constant differs from live lookup: {name}"),
            }
        }
    }
    // Keep the data-only hit ABI small. The descriptor outcome belongs to the
    // cold accessor path and must not inflate every typed/compact read frame.
    #[inline(always)]
    fn data_value(&self, target: NamedTarget<'_>) -> Option<Value> {
        if let Some(entry) = self.hot_mono() {
            if (entry.flags & 7) == ACCESSOR {
                return None;
            }
            if (entry.flags & 7) == MISSING {
                if entry.matches(target) {
                    #[cfg(debug_assertions)]
                    self.verify_hot(entry, target);
                    count_event(target, Event::Hit);
                    return Some(Value::undefined());
                }
                crate::diagnostics::count!(ic_misses_mono_site);
                count_event(target, Event::Miss);
                return None;
            }
            if entry.flags & (7 | OWN) == DATA | OWN {
                return self.versioned_own_value(entry, target);
            }
            if entry.flags & 7 == DATA
                && entry.matches(target)
                && let Some(constant) = entry.chain.as_ref().and_then(|c| c.constant.as_ref())
            {
                let value = constant.data();
                #[cfg(debug_assertions)]
                if value.is_some() {
                    self.verify_hot(entry, target);
                }
                count_event(
                    target,
                    if value.is_some() {
                        Event::Hit
                    } else {
                        Event::Miss
                    },
                );
                return value;
            }
            if entry.flags & (7 | FIRST_HOLDER) == DATA | FIRST_HOLDER
                && entry.chain.as_ref().is_some_and(|c| c.validity.is_valid())
                && let Some(value) = target.first_prototype_data(&entry.version, entry.slot)
            {
                #[cfg(debug_assertions)]
                self.verify_hot(entry, target);
                count_event(target, Event::Hit);
                return Some(value);
            }
        }
        self.data_value_other(target)
    }
    #[inline]
    fn versioned_own_value(&self, entry: &Entry, target: NamedTarget<'_>) -> Option<Value> {
        let value = target.load_matched_data(&entry.version, entry.slot);
        #[cfg(debug_assertions)]
        if value.is_some() {
            self.verify_hot(entry, target);
        }
        count_event(
            target,
            if value.is_some() {
                Event::Hit
            } else {
                crate::diagnostics::count!(ic_misses_mono_site);
                Event::Miss
            },
        );
        value
    }
    #[inline(never)]
    fn data_value_other(&self, target: NamedTarget<'_>) -> Option<Value> {
        let state = self.state.borrow();
        if let Some(entry) = state.entries.mono(&self.first)
            && entry.flags & (7 | OWN) == DATA | OWN
        {
            let value = target.load_matched_data(&entry.version, entry.slot);
            #[cfg(debug_assertions)]
            if value.is_some() {
                self.verify_entry(&state, entry, target);
            }
            count_event(
                target,
                if value.is_some() {
                    Event::Hit
                } else {
                    crate::diagnostics::count!(ic_misses_mono_site);
                    Event::Miss
                },
            );
            return value;
        }
        if let Some(entry) = state.entries.mono(&self.first)
            && (entry.flags & 7) == MISSING
        {
            if entry.matches(target) {
                #[cfg(debug_assertions)]
                self.verify_entry(&state, entry, target);
                count_event(target, Event::Hit);
                return Some(Value::undefined());
            }
            crate::diagnostics::count!(ic_misses_mono_site);
            count_event(target, Event::Miss);
            return None;
        }
        if let Some(entry) = state.entries.mono(&self.first)
            && entry.flags & 7 == DATA
            && entry.matches(target)
            && let Some(constant) = entry.chain.as_ref().and_then(|c| c.constant.as_ref())
        {
            let value = constant.data();
            #[cfg(debug_assertions)]
            if value.is_some() {
                self.verify_entry(&state, entry, target);
            }
            count_event(
                target,
                if value.is_some() {
                    Event::Hit
                } else {
                    crate::diagnostics::count!(ic_misses_mono_site);
                    Event::Miss
                },
            );
            return value;
        }
        if let Some(entry) = state.entries.mono(&self.first)
            && entry.flags & (7 | FIRST_HOLDER) == DATA | FIRST_HOLDER
            && entry.chain.as_ref().is_some_and(|c| c.validity.is_valid())
            && let Some(value) = target.first_prototype_data(&entry.version, entry.slot)
        {
            #[cfg(debug_assertions)]
            self.verify_entry(&state, entry, target);
            count_event(target, Event::Hit);
            return Some(value);
        }
        self.data_value_multiple(&state, target)
    }
    #[inline]
    fn data_value_multiple(&self, state: &State, target: NamedTarget<'_>) -> Option<Value> {
        if let Entries::SharedPoly(poly) = &state.entries {
            let entries = &poly.entries;
            let own = target
                .with_store(|store| {
                    // Independent pointer comparisons expose parallel loads and
                    // avoid a serial branch chain at a polymorphic site.
                    let mask = u32::from(store.matches_shared_identity(&entries[0].version))
                        | (u32::from(store.matches_shared_identity(&entries[1].version)) << 1)
                        | (u32::from(store.matches_shared_identity(&entries[2].version)) << 2)
                        | (u32::from(store.matches_shared_identity(&entries[3].version)) << 3);
                    if mask == 0 {
                        return None;
                    }
                    let entry = &entries[mask.trailing_zeros() as usize];
                    if entry.flags & (7 | OWN) != DATA | OWN {
                        return None;
                    }
                    #[cfg(debug_assertions)]
                    self.verify_entry(state, entry, target);
                    store.load_guarded_data(entry.slot as usize)
                })
                .flatten();
            if own.is_some() {
                count_event(target, Event::Hit);
                return own;
            }
        }
        if let Entries::Poly(entries) = &state.entries {
            // Compare all own guards and load while the authority is borrowed
            // once. No Weak traffic, repeated RefCell borrow or ID probe.
            let own = target
                .with_store(|store| {
                    entries
                        .iter()
                        .find(|entry| {
                            entry.flags & (7 | OWN) == DATA | OWN
                                && store.matches_own_version(&entry.version)
                        })
                        .and_then(|entry| {
                            #[cfg(debug_assertions)]
                            self.verify_entry(state, entry, target);
                            store.load_guarded_data(entry.slot as usize)
                        })
                })
                .flatten();
            if own.is_some() {
                count_event(target, Event::Hit);
                return own;
            }
        }
        self.data_value_slow(state, target)
    }
    #[cold]
    #[inline(never)]
    fn data_value_slow(&self, state: &State, target: NamedTarget<'_>) -> Option<Value> {
        let Some(entry) = state.entries.find(target, &self.first) else {
            match &state.entries {
                Entries::Empty => {
                    crate::diagnostics::count!(ic_misses_empty_site);
                }
                Entries::MonoFirst | Entries::Mono(_) => {
                    crate::diagnostics::count!(ic_misses_mono_site);
                }
                Entries::Poly(_) | Entries::SharedPoly(_) => {
                    crate::diagnostics::count!(ic_misses_poly_site);
                }
                Entries::Mega => {
                    crate::diagnostics::count!(ic_misses_mega_site);
                }
            }
            count_event(target, Event::Miss);
            return None;
        };
        #[cfg(debug_assertions)]
        self.verify_entry(state, entry, target);
        if let Some(constant) = entry.chain.as_ref().and_then(|c| c.constant.as_ref()) {
            return constant.data();
        }
        let probe = entry.probe();
        if matches!(probe, Probe::Accessor { .. }) {
            return None;
        }
        count_event(target, Event::Hit);
        if probe == Probe::Missing {
            return Some(Value::undefined());
        }
        let load = |t: NamedTarget<'_>| match probe {
            Probe::Data { slot, .. } => t.load_data(slot),
            Probe::Virtual(hook) => t.virtual_value(hook),
            _ => None,
        };
        if let Some(chain) = &entry.chain {
            chain.holder.as_ref()?.upgrade()?.with_named_target(load)?
        } else {
            load(target)
        }
    }
    #[inline(always)]
    pub(super) fn get_value(
        &self,
        value: &Value,
        _env: Option<&crate::context::Context<'_>>,
    ) -> Option<Value> {
        if let Some(object) = value.as_object() {
            return self.data_value(NamedTarget::Object(object));
        }
        self.get_non_object(value)
    }
    // Retain the same guards/hits for every family without multiplying their
    // receiver-specific borrows through the ordinary-object dispatch loop.
    #[inline(always)]
    fn get_non_object(&self, value: &Value) -> Option<Value> {
        value.with_named_target(|t| self.data_value(t))?
    }
    #[inline(always)]
    pub(super) fn get(&self, object: &ObjectRef) -> Option<Value> {
        self.data_value(NamedTarget::Object(object))
    }

    #[cfg(debug_assertions)]
    #[cold]
    #[inline(never)]
    fn verify_mega_hit(&self, target: NamedTarget<'_>, key: &KeyLease, dst: &Value) {
        let generic = resolve(target, key.js_string(), Some(key))
            .and_then(|res| res.fetch(target))
            .and_then(ReadOutcome::value);
        match generic {
            Some(expected) => assert!(
                dst.same_value(&expected),
                "MegaTable hit differs from pure generic lookup: {:?}",
                key.js_string()
            ),
            None => panic!(
                "MegaTable hit where pure generic lookup returned exotic/accessor: {:?}",
                key.js_string()
            ),
        }
    }
    /// Direct monomorphic own-data / prototype-constant read for `Function`
    /// receivers (`moment.fn`, `fn.call`, etc.), avoiding `NamedTarget` enum
    /// dispatch and `Option<Value>` `sret` copies while staying outside
    /// `Vm::dispatch`.
    #[inline(never)]
    pub(super) fn get_function_into(&self, func: &crate::Function, dst: &mut Value) -> bool {
        let target = NamedTarget::Function(func);
        if let Some(entry) = self.hot_mono() {
            if (entry.flags & 7) == ACCESSOR {
                return false;
            }
            let kind_own = entry.flags & (7 | OWN);
            if kind_own == DATA | OWN {
                let hit = func.load_own_version_slot_into(&entry.version, entry.slot as usize, dst);
                #[cfg(debug_assertions)]
                if hit {
                    self.verify_hot(entry, target);
                }
                if !hit {
                    crate::diagnostics::count!(ic_misses_mono_site);
                }
                count_event(target, if hit { Event::Hit } else { Event::Miss });
                return hit;
            }
            if kind_own == DATA
                && let Some(chain) = entry.chain.as_deref()
                && let Some(constant) = chain.constant.as_ref()
            {
                let hit = func.named_matches(&entry.version)
                    && chain.validity.is_valid()
                    && constant.copy_data_into(dst);
                #[cfg(debug_assertions)]
                if hit {
                    self.verify_hot(entry, target);
                }
                if !hit {
                    crate::diagnostics::count!(ic_misses_mono_site);
                }
                count_event(target, if hit { Event::Hit } else { Event::Miss });
                return hit;
            }
            if (entry.flags & 7) == MISSING {
                if entry.matches(target) {
                    #[cfg(debug_assertions)]
                    self.verify_hot(entry, target);
                    crate::bytecode::frame_bank::clear_slot(dst);
                    count_event(target, Event::Hit);
                    return true;
                }
                crate::diagnostics::count!(ic_misses_mono_site);
                count_event(target, Event::Miss);
                return false;
            }
        }
        if let Some(val) = self.data_value_other(target) {
            crate::bytecode::frame_bank::store_slot(dst, val);
            true
        } else {
            false
        }
    }

    /// Writes a cached data value for non-ordinary receivers (`Array`,
    /// `Function`, `Map`, `Set`) directly into `dst`, avoiding `Option<Value>`
    /// `sret` copies on hot prototype-constant method lookups while staying
    /// out-of-line so `try_fast_get_method_named` stays compact.
    #[inline(never)]
    pub(super) fn get_value_into(&self, value: &Value, dst: &mut Value) -> bool {
        value
            .with_named_target(|target| {
                if let Some(entry) = self.hot_mono() {
                    if (entry.flags & 7) == ACCESSOR {
                        return false;
                    }
                    let kind_own = entry.flags & (7 | OWN);
                    if kind_own == DATA
                        && let Some(chain) = entry.chain.as_deref()
                        && let Some(constant) = chain.constant.as_ref()
                    {
                        let hit = entry.matches(target) && constant.copy_data_into(dst);
                        #[cfg(debug_assertions)]
                        if hit {
                            self.verify_hot(entry, target);
                        }
                        if !hit {
                            crate::diagnostics::count!(ic_misses_mono_site);
                        }
                        count_event(target, if hit { Event::Hit } else { Event::Miss });
                        return hit;
                    }
                    if kind_own == DATA | OWN {
                        if let Some(val) = self.versioned_own_value(entry, target) {
                            crate::bytecode::frame_bank::store_slot(dst, val);
                            return true;
                        }
                        return false;
                    }
                    if (entry.flags & 7) == MISSING {
                        if entry.matches(target) {
                            #[cfg(debug_assertions)]
                            self.verify_hot(entry, target);
                            crate::bytecode::frame_bank::clear_slot(dst);
                            count_event(target, Event::Hit);
                            return true;
                        }
                        crate::diagnostics::count!(ic_misses_mono_site);
                        count_event(target, Event::Miss);
                        return false;
                    }
                    if entry.flags & (7 | FIRST_HOLDER) == DATA | FIRST_HOLDER
                        && entry
                            .chain
                            .as_deref()
                            .is_some_and(|c| c.validity.is_valid())
                        && let Some(val) = target.first_prototype_data(&entry.version, entry.slot)
                    {
                        #[cfg(debug_assertions)]
                        self.verify_hot(entry, target);
                        count_event(target, Event::Hit);
                        crate::bytecode::frame_bank::store_slot(dst, val);
                        return true;
                    }
                }
                if let Some(val) = self.data_value_other(target) {
                    crate::bytecode::frame_bank::store_slot(dst, val);
                    true
                } else {
                    false
                }
            })
            .unwrap_or(false)
    }

    /// Minimal inline monomorphic own-shared data read for `Vm::dispatch`.
    /// Keyed by never-reused `LayoutId` + live `AtomDomain`, returning the
    /// hit value by register so the caller can tail-merge the destination
    /// overwrite drop. Non-monomorphic IC states (versioned own, prototype
    /// constant, first-holder prototype, polymorphic, megamorphic) return
    /// [`MonoOwnSharedGet::NonMono`] so the caller calls [`Self::get_slow_into`]
    /// directly with the already-resolved receiver and destination slot.
    #[cfg_attr(debug_assertions, inline(never))]
    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(super) fn get_mono_own_shared(
        &self,
        domain: &AtomDomain,
        object: &ObjectRef,
    ) -> MonoOwnSharedGet {
        let expected_id = self.mono_layout_id.get();
        if expected_id != 0 {
            let raw = self.mono_slot_flags.get();
            if (raw as i32) >= 0 {
                let slot = (raw & MONO_SLOT_MASK) as usize;
                if let Some(value) = object.load_shared_slot_by_id(domain, expected_id, slot) {
                    #[cfg(debug_assertions)]
                    if (raw & MONO_VERIFY_BIT) != 0 {
                        self.verify_mono(NamedTarget::Object(object));
                    }
                    count_event(NamedTarget::Object(object), Event::Hit);
                    return MonoOwnSharedGet::Hit(value);
                }
                crate::diagnostics::count!(ic_misses_mono_site);
                count_event(NamedTarget::Object(object), Event::Miss);
                return MonoOwnSharedGet::MonoMiss;
            }
        }
        MonoOwnSharedGet::NonMono
    }

    #[cfg_attr(debug_assertions, inline(never))]
    #[cfg_attr(not(debug_assertions), inline(always))]
    pub(super) fn get_hot_own_shared_into(
        &self,
        domain: &AtomDomain,
        bytecode: Option<&crate::Bytecode>,
        site_name: Option<crate::bytecode::linked_code::PropertyNameId>,
        object: &ObjectRef,
        dst: &mut Value,
    ) -> bool {
        let expected_id = self.mono_layout_id.get();
        if expected_id != 0 {
            let raw = self.mono_slot_flags.get();
            if (raw as i32) >= 0 {
                let slot = (raw & MONO_SLOT_MASK) as usize;
                if object.load_shared_slot_by_id_into(domain, expected_id, slot, dst) {
                    #[cfg(debug_assertions)]
                    if (raw & MONO_VERIFY_BIT) != 0 {
                        self.verify_mono(NamedTarget::Object(object));
                    }
                    count_event(NamedTarget::Object(object), Event::Hit);
                    return true;
                }
                crate::diagnostics::count!(ic_misses_mono_site);
                count_event(NamedTarget::Object(object), Event::Miss);
                return false;
            }
        }
        self.get_slow_into(domain, bytecode, site_name, object, dst)
    }

    /// Tier-B monomorphic prototype-constant / own-shared method read for
    /// `try_fast_get_method_named` and `try_fast_get_this_method_named`.
    /// Checks `MONO_PROTO_CONST_BIT` first so prototype-method hits avoid
    /// `get_slow_into` and `RefCell<State>` borrows completely.
    #[inline(always)]
    pub(super) fn get_hot_method_into(
        &self,
        domain: &AtomDomain,
        bytecode: Option<&crate::Bytecode>,
        site_name: Option<crate::bytecode::linked_code::PropertyNameId>,
        object: &ObjectRef,
        dst: &mut Value,
    ) -> bool {
        let expected_id = self.mono_layout_id.get();
        if expected_id.wrapping_sub(1) < (MONO_MEGA_SENTINEL - 1) {
            let raw = self.mono_slot_flags.get();
            if (raw as i32) < 0 {
                debug_assert!(self.first_active.get());
                if object.matches_shared_layout_id(domain, expected_id)
                    && let Some(entry) = self.first.get()
                    && let Some(chain) = entry.chain.as_deref()
                    && chain.validity.is_valid()
                    && let Some(constant) = chain.constant.as_ref()
                {
                    let hit = constant.copy_data_into(dst);
                    #[cfg(debug_assertions)]
                    if hit && (raw & MONO_VERIFY_BIT) != 0 {
                        self.verify_hot(entry, NamedTarget::Object(object));
                    }
                    count_event(
                        NamedTarget::Object(object),
                        if hit { Event::Hit } else { Event::Miss },
                    );
                    return hit;
                }
                crate::diagnostics::count!(ic_misses_mono_site);
                count_event(NamedTarget::Object(object), Event::Miss);
                return false;
            }
            let slot = (raw & MONO_SLOT_MASK) as usize;
            if object.load_shared_slot_by_id_into(domain, expected_id, slot, dst) {
                #[cfg(debug_assertions)]
                if (raw & MONO_VERIFY_BIT) != 0 {
                    self.verify_mono(NamedTarget::Object(object));
                }
                count_event(NamedTarget::Object(object), Event::Hit);
                return true;
            }
            crate::diagnostics::count!(ic_misses_mono_site);
            count_event(NamedTarget::Object(object), Event::Miss);
            return false;
        }
        self.get_slow_into(domain, bytecode, site_name, object, dst)
    }

    #[cold]
    #[inline(never)]
    fn get_slow_state_cold(
        &self,
        state: &State,
        domain: &AtomDomain,
        bytecode: Option<&crate::Bytecode>,
        site_name: Option<crate::bytecode::linked_code::PropertyNameId>,
        object: &ObjectRef,
        dst: &mut Value,
    ) -> bool {
        let target = NamedTarget::Object(object);
        match &state.entries {
            Entries::Mega => {
                if let (Some(bc), Some(name_id)) = (bytecode, site_name)
                    && let Some(key) = bc.linked_property_name_if_linked(domain, name_id)
                    && domain.mega_lookup_linked_into(object, key, dst)
                {
                    #[cfg(debug_assertions)]
                    if domain.ic_policy().verify {
                        self.verify_mega_hit(target, key, dst);
                    }
                    count_event(target, Event::Hit);
                    return true;
                }
                crate::diagnostics::count!(ic_misses_mega_site);
                count_event(target, Event::Miss);
                false
            }
            Entries::SharedPoly(_) | Entries::Poly(_) => {
                if let Some(value) = self.data_value_multiple(state, target) {
                    crate::bytecode::frame_bank::store_slot(dst, value);
                    return true;
                }
                false
            }
            Entries::MonoFirst | Entries::Mono(_) => {
                if let Some(entry) = state.entries.mono(&self.first) {
                    if entry.flags & (7 | OWN) == DATA | OWN {
                        let value = target.load_matched_data(&entry.version, entry.slot);
                        #[cfg(debug_assertions)]
                        if value.is_some() {
                            self.verify_entry(state, entry, target);
                        }
                        count_event(
                            target,
                            if value.is_some() {
                                Event::Hit
                            } else {
                                Event::Miss
                            },
                        );
                        if let Some(value) = value {
                            crate::bytecode::frame_bank::store_slot(dst, value);
                            return true;
                        }
                        return false;
                    }
                    if entry.flags & 7 == DATA
                        && entry.matches(target)
                        && let Some(constant) =
                            entry.chain.as_ref().and_then(|c| c.constant.as_ref())
                    {
                        let hit = constant.copy_data_into(dst);
                        #[cfg(debug_assertions)]
                        if hit {
                            self.verify_entry(state, entry, target);
                        }
                        count_event(target, if hit { Event::Hit } else { Event::Miss });
                        return hit;
                    }
                    if entry.flags & (7 | FIRST_HOLDER) == DATA | FIRST_HOLDER
                        && entry.chain.as_ref().is_some_and(|c| c.validity.is_valid())
                        && let Some(value) = target.first_prototype_data(&entry.version, entry.slot)
                    {
                        #[cfg(debug_assertions)]
                        self.verify_entry(state, entry, target);
                        count_event(target, Event::Hit);
                        crate::bytecode::frame_bank::store_slot(dst, value);
                        return true;
                    }
                }
                if let Some(value) = self.data_value_slow(state, target) {
                    crate::bytecode::frame_bank::store_slot(dst, value);
                    return true;
                }
                false
            }
            Entries::Empty => {
                crate::diagnostics::count!(ic_misses_empty_site);
                count_event(target, Event::Miss);
                false
            }
        }
    }

    #[inline(never)]
    pub(super) fn get_slow_into(
        &self,
        domain: &AtomDomain,
        bytecode: Option<&crate::Bytecode>,
        site_name: Option<crate::bytecode::linked_code::PropertyNameId>,
        object: &ObjectRef,
        dst: &mut Value,
    ) -> bool {
        let target = NamedTarget::Object(object);
        let expected_id = self.mono_layout_id.get();
        if expected_id == MONO_MEGA_SENTINEL {
            if let (Some(bc), Some(name_id)) = (bytecode, site_name)
                && let Some(key) = bc.linked_property_name_if_linked(domain, name_id)
                && domain.mega_lookup_linked_into(object, key, dst)
            {
                #[cfg(debug_assertions)]
                if domain.ic_policy().verify {
                    self.verify_mega_hit(target, key, dst);
                }
                count_event(target, Event::Hit);
                return true;
            }
            crate::diagnostics::count!(ic_misses_mega_site);
            count_event(target, Event::Miss);
            return false;
        }
        if let Some(entry) = self.hot_mono() {
            if (entry.flags & 7) == ACCESSOR {
                return false;
            }
            if expected_id != 0 && (self.mono_slot_flags.get() as i32) < 0 {
                if object.matches_shared_layout_id(domain, expected_id)
                    && let Some(chain) = entry.chain.as_deref()
                    && chain.validity.is_valid()
                    && let Some(constant) = chain.constant.as_ref()
                {
                    let hit = constant.copy_data_into(dst);
                    #[cfg(debug_assertions)]
                    if hit {
                        self.verify_hot(entry, target);
                    }
                    if !hit {
                        crate::diagnostics::count!(ic_misses_mono_site);
                    }
                    count_event(target, if hit { Event::Hit } else { Event::Miss });
                    return hit;
                }
                crate::diagnostics::count!(ic_misses_mono_site);
                count_event(target, Event::Miss);
                return false;
            }
            let kind_own = entry.flags & (7 | OWN);
            if kind_own == DATA | OWN {
                let hit =
                    object.load_own_version_slot_into(&entry.version, entry.slot as usize, dst);
                #[cfg(debug_assertions)]
                if hit {
                    self.verify_hot(entry, target);
                }
                if !hit {
                    crate::diagnostics::count!(ic_misses_mono_site);
                }
                count_event(target, if hit { Event::Hit } else { Event::Miss });
                return hit;
            }
            if (entry.flags & 7) == MISSING {
                if entry.matches(target) {
                    #[cfg(debug_assertions)]
                    self.verify_hot(entry, target);
                    crate::bytecode::frame_bank::clear_slot(dst);
                    count_event(target, Event::Hit);
                    return true;
                }
                crate::diagnostics::count!(ic_misses_mono_site);
                count_event(target, Event::Miss);
                return false;
            }
            if kind_own == DATA
                && let Some(chain) = entry.chain.as_deref()
            {
                if let Some(constant) = chain.constant.as_ref() {
                    let hit = entry.matches(target) && constant.copy_data_into(dst);
                    #[cfg(debug_assertions)]
                    if hit {
                        self.verify_hot(entry, target);
                    }
                    if !hit {
                        crate::diagnostics::count!(ic_misses_mono_site);
                    }
                    count_event(target, if hit { Event::Hit } else { Event::Miss });
                    return hit;
                }
                if (entry.flags & FIRST_HOLDER) != 0 {
                    if chain.validity.is_valid()
                        && let Some(value) = target.first_prototype_data(&entry.version, entry.slot)
                    {
                        #[cfg(debug_assertions)]
                        self.verify_hot(entry, target);
                        count_event(target, Event::Hit);
                        crate::bytecode::frame_bank::store_slot(dst, value);
                        return true;
                    }
                    crate::diagnostics::count!(ic_misses_mono_site);
                    count_event(target, Event::Miss);
                    return false;
                }
            }
            if (entry.flags & 7) == ACCESSOR {
                return false;
            }
            let state = self.state.borrow();
            return self.get_slow_state_cold(&state, domain, bytecode, site_name, object, dst);
        }
        let state = self.state.borrow();
        if let Entries::SharedPoly(poly) = &state.entries {
            match object.load_poly_shared_by_id_into(domain, &poly.layout_ids, &poly.slots, dst) {
                PolySharedMatch::Loaded(way) => {
                    #[cfg(debug_assertions)]
                    self.verify_entry(&state, &poly.entries[way], target);
                    #[cfg(not(debug_assertions))]
                    let _ = way;
                    count_event(target, Event::Hit);
                    return true;
                }
                PolySharedMatch::CheckChain(way) => {
                    let entry = &poly.entries[way];
                    if (poly.slots[way] & POLY_MISSING_BIT) == 0 {
                        if let Some(chain) = entry.chain.as_deref()
                            && chain.validity.is_valid()
                            && let Some(constant) = chain.constant.as_ref()
                        {
                            let hit = constant.copy_data_into(dst);
                            #[cfg(debug_assertions)]
                            if hit {
                                self.verify_entry(&state, entry, target);
                            }
                            if !hit {
                                crate::diagnostics::count!(ic_misses_poly_site);
                            }
                            count_event(target, if hit { Event::Hit } else { Event::Miss });
                            return hit;
                        }
                    } else if entry.chain.as_deref().is_none_or(|c| c.validity.is_valid()) {
                        #[cfg(debug_assertions)]
                        self.verify_entry(&state, entry, target);
                        crate::bytecode::frame_bank::clear_slot(dst);
                        count_event(target, Event::Hit);
                        return true;
                    }
                    crate::diagnostics::count!(ic_misses_poly_site);
                    count_event(target, Event::Miss);
                    return false;
                }
                PolySharedMatch::Miss => {}
            }
        }
        if let Entries::Mono(entry) = &state.entries {
            if (entry.flags & 7) == ACCESSOR {
                return false;
            }
            let kind_own = entry.flags & (7 | OWN);
            if kind_own == DATA | OWN {
                let hit =
                    object.load_own_version_slot_into(&entry.version, entry.slot as usize, dst);
                #[cfg(debug_assertions)]
                if hit {
                    self.verify_entry(&state, entry, target);
                }
                if !hit {
                    crate::diagnostics::count!(ic_misses_mono_site);
                }
                count_event(target, if hit { Event::Hit } else { Event::Miss });
                return hit;
            }
            if (entry.flags & 7) == MISSING {
                if entry.matches(target) {
                    #[cfg(debug_assertions)]
                    self.verify_entry(&state, entry, target);
                    crate::bytecode::frame_bank::clear_slot(dst);
                    count_event(target, Event::Hit);
                    return true;
                }
                crate::diagnostics::count!(ic_misses_mono_site);
                count_event(target, Event::Miss);
                return false;
            }
            if kind_own == DATA
                && let Some(chain) = entry.chain.as_deref()
            {
                if let Some(constant) = chain.constant.as_ref() {
                    let hit = entry.matches(target) && constant.copy_data_into(dst);
                    #[cfg(debug_assertions)]
                    if hit {
                        self.verify_entry(&state, entry, target);
                    }
                    if !hit {
                        crate::diagnostics::count!(ic_misses_mono_site);
                    }
                    count_event(target, if hit { Event::Hit } else { Event::Miss });
                    return hit;
                }
                if (entry.flags & FIRST_HOLDER) != 0 {
                    if chain.validity.is_valid()
                        && let Some(value) = target.first_prototype_data(&entry.version, entry.slot)
                    {
                        #[cfg(debug_assertions)]
                        self.verify_entry(&state, entry, target);
                        count_event(target, Event::Hit);
                        crate::bytecode::frame_bank::store_slot(dst, value);
                        return true;
                    }
                    crate::diagnostics::count!(ic_misses_mono_site);
                    count_event(target, Event::Miss);
                    return false;
                }
            }
        }
        self.get_slow_state_cold(&state, domain, bytecode, site_name, object, dst)
    }
    #[cfg(test)]
    pub(super) fn get_number(&self, object: &ObjectRef) -> Option<f64> {
        if let Some(entry) = self.hot_mono()
            && entry.flags & (7 | OWN) == DATA | OWN
        {
            let value = object.with_named(|store| {
                if !store.matches_own_version(&entry.version) {
                    return None;
                }
                store.load_guarded_number(entry.slot as usize)
            });
            #[cfg(debug_assertions)]
            if value.is_some() {
                self.verify_hot(entry, NamedTarget::Object(object));
            }
            count_event(
                NamedTarget::Object(object),
                if value.is_some() {
                    Event::Hit
                } else {
                    Event::Miss
                },
            );
            return value;
        }
        self.get_number_other(object)
    }
    #[cfg(test)]
    #[cold]
    #[inline(never)]
    fn get_number_other(&self, object: &ObjectRef) -> Option<f64> {
        let state = self.state.borrow();
        let value = object.with_named(|store| {
            let entry = match &state.entries {
                Entries::MonoFirst | Entries::Mono(_)
                    if state.entries.mono(&self.first).is_some_and(|e| {
                        e.flags & (7 | OWN) == DATA | OWN && store.matches_own_version(&e.version)
                    }) =>
                {
                    state.entries.mono(&self.first).expect("mono guard")
                }
                Entries::SharedPoly(poly) => {
                    let ways = &poly.entries;
                    let mask = u32::from(store.matches_shared_identity(&ways[0].version))
                        | (u32::from(store.matches_shared_identity(&ways[1].version)) << 1)
                        | (u32::from(store.matches_shared_identity(&ways[2].version)) << 2)
                        | (u32::from(store.matches_shared_identity(&ways[3].version)) << 3);
                    if mask == 0 {
                        return None;
                    }
                    let entry = &ways[mask.trailing_zeros() as usize];
                    if entry.flags & (7 | OWN) != DATA | OWN {
                        return None;
                    }
                    entry
                }
                Entries::Poly(ways) => ways.iter().find(|e| {
                    e.flags & (7 | OWN) == DATA | OWN && store.matches_own_version(&e.version)
                })?,
                _ => return None,
            };
            let number = store.load_guarded_number(entry.slot as usize)?;
            #[cfg(debug_assertions)]
            self.verify_entry(&state, entry, NamedTarget::Object(object));
            Some(number)
        });
        count_event(
            NamedTarget::Object(object),
            if value.is_some() {
                Event::Hit
            } else {
                Event::Miss
            },
        );
        value
    }
    #[inline(always)]
    pub(super) fn hot_mono_accessor(&self, value: &Value) -> Option<Property> {
        let entry = self.hot_mono()?;
        if (entry.flags & 7) != ACCESSOR {
            return None;
        }
        self.hot_mono_accessor_hit(entry, value)
    }
    #[inline(never)]
    fn hot_mono_accessor_hit(&self, entry: &Entry, value: &Value) -> Option<Property> {
        value.with_named_target(|t| {
            if !entry.matches(t) {
                count_event(t, Event::Miss);
                return None;
            }
            #[cfg(debug_assertions)]
            self.verify_hot(entry, t);
            count_event(t, Event::Hit);
            match entry.fetch(t) {
                Some(ReadOutcome::Accessor(p)) => Some(p),
                _ => None,
            }
        })?
    }
    /// The getter of the accessor property this site has cached for `value`.
    #[inline(always)]
    pub(super) fn cached_getter(&self, value: &Value) -> Option<crate::Function> {
        self.cached_accessor_half(value, AccessorHalf::Get)
    }
    /// The setter of the accessor property this site has cached for `value`.
    #[inline(always)]
    pub(super) fn cached_setter(&self, value: &Value) -> Option<crate::Function> {
        self.cached_accessor_half(value, AccessorHalf::Set)
    }
    #[inline(always)]
    fn cached_accessor_half(&self, value: &Value, half: AccessorHalf) -> Option<crate::Function> {
        let (Some(object), Some(entry)) = (value.as_ordinary_object(), self.hot_mono()) else {
            return self.accessor(value)?.accessor_half(half);
        };
        let target = NamedTarget::Object(object);
        if (entry.flags & 7) != ACCESSOR || !entry.matches(target) {
            return None;
        }
        #[cfg(debug_assertions)]
        self.verify_hot(entry, target);
        count_event(target, Event::Hit);
        match entry.chain.as_deref() {
            None => object.own_accessor_half(entry.slot as usize, half),
            Some(Chain {
                constant: Some(constant),
                ..
            }) => constant.accessor_half(half),
            Some(_) => match entry.fetch(target)? {
                ReadOutcome::Accessor(property) => property.accessor_half(half),
                ReadOutcome::Value(_) => None,
            },
        }
    }
    pub(super) fn has_cached_native_getter(
        &self,
        value: &Value,
        expected: crate::function::NativeFunction,
    ) -> bool {
        value
            .with_named_target(|t| {
                if let Some(entry) = self.hot_mono() {
                    if (entry.flags & 7) != ACCESSOR {
                        return false;
                    }
                    if !entry.matches(t) {
                        count_event(t, Event::Miss);
                        return false;
                    }
                    if entry
                        .chain
                        .as_deref()
                        .and_then(|c| c.constant.as_ref())
                        .is_some_and(|c| c.has_native_getter(expected))
                    {
                        #[cfg(debug_assertions)]
                        self.verify_hot(entry, t);
                        count_event(t, Event::Hit);
                        return true;
                    }
                    return false;
                }
                let state = self.state.borrow();
                let Some(entry) = state.entries.find(t, &self.first) else {
                    return false;
                };
                if (entry.flags & 7) != ACCESSOR {
                    return false;
                }
                if entry
                    .chain
                    .as_deref()
                    .and_then(|c| c.constant.as_ref())
                    .is_some_and(|c| c.has_native_getter(expected))
                {
                    #[cfg(debug_assertions)]
                    self.verify_entry(&state, entry, t);
                    count_event(t, Event::Hit);
                    return true;
                }
                false
            })
            .unwrap_or(false)
    }
    pub(super) fn accessor(&self, value: &Value) -> Option<Property> {
        value.with_named_target(|t| {
            if let Some(entry) = self.hot_mono() {
                if (entry.flags & 7) != ACCESSOR {
                    return None;
                }
                if !entry.matches(t) {
                    count_event(t, Event::Miss);
                    return None;
                }
                #[cfg(debug_assertions)]
                self.verify_hot(entry, t);
                count_event(t, Event::Hit);
                return match entry.fetch(t) {
                    Some(ReadOutcome::Accessor(p)) => Some(p),
                    _ => None,
                };
            }
            match self.cached(t, true) {
                Some(ReadOutcome::Accessor(p)) => Some(p),
                _ => None,
            }
        })?
    }
    #[cold]
    #[inline(never)]
    pub(super) fn read_outcome_after_data_miss(
        &self,
        value: &Value,
        key: &KeyLease,
        site_domain: Option<&AtomDomain>,
    ) -> Option<ReadOutcome> {
        value.with_named_target(|t| {
            self.read_target_after_data_miss(t, key.js_string(), Some(key), site_domain)
        })?
    }
    #[cfg(test)]
    #[inline(always)]
    pub(super) fn read_value(
        &self,
        value: &Value,
        key: &KeyLease,
        env: Option<&crate::context::Context<'_>>,
    ) -> Option<Value> {
        self.get_value(value, env)
            .or_else(|| self.read_key_slow(value, key, env.map(|e| e.realm().atoms())))
    }
    #[cfg(test)]
    #[cold]
    #[inline(never)]
    fn read_key_slow(
        &self,
        value: &Value,
        key: &KeyLease,
        site_domain: Option<&AtomDomain>,
    ) -> Option<Value> {
        value.with_named_target(|t| {
            self.read_target_after_data_miss(t, key.js_string(), Some(key), site_domain)
                .and_then(ReadOutcome::value)
        })?
    }
    pub(super) fn read_outcome(&self, value: &Value, name: &str) -> Option<ReadOutcome> {
        self.read_outcome_in_domain(value, name, None)
    }
    pub(super) fn read_outcome_in_domain(
        &self,
        value: &Value,
        name: &str,
        site_domain: Option<&AtomDomain>,
    ) -> Option<ReadOutcome> {
        let name_js = crate::JsString::from(name);
        value.with_named_target(|t| self.read_target(t, &name_js, None, site_domain))?
    }
    #[cfg(test)]
    pub(super) fn read_object(&self, object: &ObjectRef, name: &str) -> Option<Value> {
        self.get(object)
            .or_else(|| self.read_object_slow(object, name))
    }
    #[cfg(test)]
    #[cold]
    #[inline(never)]
    fn read_object_slow(&self, object: &ObjectRef, name: &str) -> Option<Value> {
        let name_js = crate::JsString::from(name);
        self.read_target(NamedTarget::Object(object), &name_js, None, None)
            .and_then(ReadOutcome::value)
    }
    pub(super) fn clear(&self) {
        let mut state = self.state.borrow_mut();
        self.first_active.set(false);
        self.has_add.set(false);
        self.mono_layout_id.set(0);
        self.mono_slot_flags.set(0);
        state.entries = Entries::Empty;
        state.key = None;
        state.add = None;
        #[cfg(debug_assertions)]
        {
            state.name = None;
        }
    }
    #[cfg(test)]
    pub(super) fn mono_layout_id_for_test(&self) -> u64 {
        self.mono_layout_id.get()
    }
    #[cfg(test)]
    pub(super) fn has_add_for_test(&self) -> bool {
        self.has_add.get() || self.state.borrow().add.is_some()
    }
}
/// One pure chain walk on a miss. No cell construction/registration, getters,
/// coercion, lazy installation, storage allocation or interning is permitted.
#[cold]
#[inline(never)]
fn resolve(
    target: NamedTarget<'_>,
    name: &crate::JsString,
    key: Option<&KeyLease>,
) -> Option<Resolution> {
    count_event(target, Event::Probe);
    if key.is_none() {
        count_event(target, Event::Hash)
    }
    let probe = target.probe_js(name, key);
    if probe == Probe::Exotic {
        return None;
    }
    if probe != Probe::Missing {
        return Some(Resolution {
            probe,
            holder: None,
            inherited: false,
            first_holder: false,
        });
    }
    let Some(mut proto) = target.prototype() else {
        return Some(Resolution {
            probe: Probe::Missing,
            holder: None,
            inherited: false,
            first_holder: false,
        });
    };
    for depth in 0..64 {
        let value = proto.to_value();
        let (probe, holder, next) = value.with_named_target(|t| {
            count_event(t, Event::Probe);
            (t.probe_js(name, key), t.downgrade(), t.prototype())
        })?;
        if probe == Probe::Exotic {
            return None;
        }
        if probe != Probe::Missing {
            return Some(Resolution {
                probe,
                holder: Some(holder),
                inherited: true,
                first_holder: depth == 0,
            });
        }
        let Some(next) = next else {
            return Some(Resolution {
                probe: Probe::Missing,
                holder: None,
                inherited: true,
                first_holder: false,
            });
        };
        proto = next;
    }
    None
}
#[derive(Clone, Copy)]
enum Event {
    Hit,
    Miss,
    Probe,
    Hash,
}
#[inline(always)]
fn count_event(target: NamedTarget<'_>, event: Event) {
    #[cfg(feature = "perf-counters")]
    crate::diagnostics::update(|c| {
        let kind = target.kind().unwrap_or(9);
        let count = match (kind, event) {
            (0, Event::Hit) => &mut c.ic_object_hits,
            (0, Event::Miss) => &mut c.ic_object_misses,
            (0, Event::Probe) => &mut c.ic_object_probes,
            (0, Event::Hash) => &mut c.ic_object_hashes,
            (1, Event::Hit) => &mut c.ic_typed_array_hits,
            (1, Event::Miss) => &mut c.ic_typed_array_misses,
            (1, Event::Probe) => &mut c.ic_typed_array_probes,
            (1, Event::Hash) => &mut c.ic_typed_array_hashes,
            (2, Event::Hit) => &mut c.ic_array_prototype_hits,
            (2, Event::Miss) => &mut c.ic_array_prototype_misses,
            (2, Event::Probe) => &mut c.ic_array_prototype_probes,
            (2, Event::Hash) => &mut c.ic_array_prototype_hashes,
            (3, Event::Hit) => &mut c.ic_string_wrapper_hits,
            (3, Event::Miss) => &mut c.ic_string_wrapper_misses,
            (3, Event::Probe) => &mut c.ic_string_wrapper_probes,
            (3, Event::Hash) => &mut c.ic_string_wrapper_hashes,
            (4, Event::Hit) => &mut c.ic_array_hits,
            (4, Event::Miss) => &mut c.ic_array_misses,
            (4, Event::Probe) => &mut c.ic_array_probes,
            (4, Event::Hash) => &mut c.ic_array_hashes,
            (5 | 6, Event::Hit) => &mut c.ic_function_hits,
            (5 | 6, Event::Miss) => &mut c.ic_function_misses,
            (5 | 6, Event::Probe) => &mut c.ic_function_probes,
            (5 | 6, Event::Hash) => &mut c.ic_function_hashes,
            (7, Event::Hit) => &mut c.ic_map_hits,
            (7, Event::Miss) => &mut c.ic_map_misses,
            (7, Event::Probe) => &mut c.ic_map_probes,
            (7, Event::Hash) => &mut c.ic_map_hashes,
            (8, Event::Hit) => &mut c.ic_set_hits,
            (8, Event::Miss) => &mut c.ic_set_misses,
            (8, Event::Probe) => &mut c.ic_set_probes,
            (8, Event::Hash) => &mut c.ic_set_hashes,
            (_, Event::Hit) => &mut c.ic_exotic_hits,
            (_, Event::Miss) => &mut c.ic_exotic_misses,
            (_, Event::Probe) => &mut c.ic_exotic_probes,
            (_, Event::Hash) => &mut c.ic_exotic_hashes,
        };
        *count += 1;
    });
    #[cfg(not(feature = "perf-counters"))]
    let _ = (target, event);
}
