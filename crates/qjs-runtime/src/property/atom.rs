//! Runtime property-key identity and weak interning.
//!
//! Strings use exact canonical UTF-16 code-unit equality (`JsString`); symbols
//! use object identity in one ID namespace. All Latin-1 property names
//! (`0x00..=0xFF`, a strict superset of ASCII) probe an inline `Box<[u8]>`
//! table with zero UTF-8 validation or allocation from `&[u8]`, ASCII `&str`,
//! or Latin-1 `&JsString`; Wide UTF-16 keys (containing any unit `> 0xFF`,
//! including isolated surrogates) probe a disjoint `Box<[u16]>` table keyed
//! directly by code-unit content.

use std::cell::{Cell, OnceCell, RefCell};
#[cfg(test)]
use std::collections::HashMap;
use std::fmt;
use std::num::{NonZeroU32, NonZeroU64};
use std::rc::{Rc, Weak};

use crate::value::array_index_from_latin1_bytes;
use crate::value::name_hash::NameMap;
use crate::{JsString, ObjectRef, Value};

/// Smallest table size that triggers a sweep of dead entries.
const MIN_SWEEP_LEN: usize = 64;

/// Marks an atom whose key is not a canonical array index.
const NO_ARRAY_INDEX: u32 = u32::MAX;

/// Inclusive bounds of per-domain cached small-integer property key strings.
const SMALL_INT_KEY_MIN: i32 = -512;
pub(crate) const SMALL_INT_KEY_MAX: i32 = 511;
const SMALL_INT_KEY_LEN: usize = (SMALL_INT_KEY_MAX - SMALL_INT_KEY_MIN + 1) as usize;

/// An ID borrowed from a live lease. Recycling cannot outlive that lease.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct KeyId(NonZeroU32);

/// Monotonic, never-reused shape/dictionary layout identity within one
/// [`AtomDomain`]. Zero is reserved as an uncached/empty sentinel.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) struct LayoutId(NonZeroU64);

impl LayoutId {
    #[inline(always)]
    pub(crate) fn get(self) -> u64 {
        self.0.get()
    }
}

/// String operands use the same namespace as all other property keys.
pub(crate) type AtomId = KeyId;

impl KeyId {
    #[inline(always)]
    pub(crate) fn get(self) -> u32 {
        self.0.get()
    }

    #[inline(always)]
    pub(crate) fn from_raw(raw: u32) -> Option<Self> {
        NonZeroU32::new(raw).map(Self)
    }
}

/// The domain ran out of ids. Reported instead of wrapping, because a wrapped
/// id would alias a live atom.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct AtomDomainExhausted;

pub(crate) struct KeyRecord {
    id: AtomId,
    /// String units or a strong symbol identity, owned only by live leases.
    kind: KeyKind,
    /// The canonical array index this key denotes, or [`NO_ARRAY_INDEX`].
    array_index: u32,
    /// The owning domain. Weak, so atoms never keep a dead domain's table
    /// alive; compared only by allocation identity.
    domain: Weak<DomainState>,
}

impl Drop for KeyRecord {
    fn drop(&mut self) {
        if let Some(domain) = self.domain.upgrade() {
            domain.free_ids.borrow_mut().push(self.id);
        }
    }
}

enum KeyKind {
    String(JsString),
    Symbol(ObjectRef),
}

/// An owned reference to one interned property key.
///
/// Cloning bumps a reference count. Equality is entry identity, which within
/// one domain is equality of UTF-16 code units.
#[derive(Clone)]
pub(crate) struct KeyLease(Rc<KeyRecord>);

/// A find-only link that cannot pin a dead property key or its domain.
#[derive(Clone, Debug)]
pub(crate) struct WeakKeyLease(Weak<KeyRecord>);
impl WeakKeyLease {
    pub(crate) fn upgrade(&self) -> Option<KeyLease> {
        self.0.upgrade().map(KeyLease)
    }
}

/// Named bytecode operands are string key leases.
pub(crate) type Atom = KeyLease;

impl KeyLease {
    pub(crate) fn downgrade(&self) -> WeakKeyLease {
        WeakKeyLease(Rc::downgrade(&self.0))
    }

    pub(crate) fn id(&self) -> AtomId {
        self.0.id
    }

    /// The canonical `JsString` of this key.
    #[inline]
    pub(crate) fn js_string(&self) -> &JsString {
        match &self.0.kind {
            KeyKind::String(text) => text,
            KeyKind::Symbol(_) => panic!("symbol lease used as a named string operand"),
        }
    }

    #[inline]
    pub(crate) fn string(&self) -> Option<&JsString> {
        match &self.0.kind {
            KeyKind::String(text) => Some(text),
            KeyKind::Symbol(_) => None,
        }
    }

    /// Zero-copy `&str` borrow when this key is an ASCII string (`<= 0x7F`).
    #[cfg(test)]
    #[inline]
    pub(crate) fn as_ascii(&self) -> Option<&str> {
        self.string().and_then(JsString::as_ascii)
    }

    #[inline]
    pub(crate) fn eq_str(&self, other: &str) -> bool {
        self.string().is_some_and(|text| text.eq_str(other))
    }

    /// The array index this key denotes when it is the canonical decimal form
    /// of an integer below 2^32 - 1. `"01"` and `"4294967295"` are not.
    #[inline]
    pub(crate) fn array_index(&self) -> Option<u32> {
        (self.0.array_index != NO_ARRAY_INDEX).then_some(self.0.array_index)
    }

    pub(crate) fn symbol(&self) -> Option<&ObjectRef> {
        match &self.0.kind {
            KeyKind::Symbol(symbol) => Some(symbol),
            KeyKind::String(_) => None,
        }
    }

    /// Whether `domain` interned this atom.
    pub(crate) fn belongs_to(&self, domain: &AtomDomain) -> bool {
        std::ptr::eq(self.0.domain.as_ptr(), Rc::as_ptr(&domain.0))
    }
}

impl PartialEq for KeyLease {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for KeyLease {}

impl fmt::Debug for KeyLease {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_tuple("Atom")
            .field(&self.0.id.get())
            .field(&self.string())
            .finish()
    }
}

/// Direct-mapped fast cache capacity for live interned symbol lookups
/// (lazily allocated on first `try_intern_symbol`, 0 B on startup).
const SYMBOL_FAST_LEN: usize = 16;
/// Direct-mapped negative cache capacity for absent symbol lookups.
const SYMBOL_MISS_LEN: usize = 4;

type SymbolFastTable = [(usize, Weak<KeyRecord>); SYMBOL_FAST_LEN];

#[inline(always)]
fn symbol_fast_index(addr: usize) -> usize {
    ((addr >> 5) ^ (addr >> 11)) & (SYMBOL_FAST_LEN - 1)
}

#[inline(always)]
fn symbol_miss_index(addr: usize) -> usize {
    ((addr >> 5) ^ (addr >> 10)) & (SYMBOL_MISS_LEN - 1)
}

struct AtomTable {
    latin1_entries: NameMap<Box<[u8]>, Weak<KeyRecord>>,
    wide_entries: NameMap<Box<[u16]>, Weak<KeyRecord>>,
    symbols: NameMap<usize, Weak<KeyRecord>>,
    /// Lazily allocated direct-mapped weak cache for hot symbol probes
    /// (`Symbol.iterator`, `Symbol.toStringTag`, etc.), bypassing `NameMap`
    /// hashing on hits while never pinning dead `KeyRecord`s.
    symbol_fast: Option<Box<SymbolFastTable>>,
    /// Direct O(1) lookup by `KeyId` (`by_id[id.get() as usize]`) so cached
    /// `KeyId`s on `JsString` can upgrade to a `KeyLease` without hashing.
    by_id: Vec<Weak<KeyRecord>>,
    #[cfg(test)]
    directory: HashMap<KeyId, Weak<KeyRecord>>,
    /// The next id to hand out; `None` once `u32::MAX` has been issued.
    next_id: Option<NonZeroU32>,
    sweep_at: usize,
    created: u64,
    limit: u32,
}

impl AtomTable {
    #[cold]
    #[inline(never)]
    fn cache_symbol_fast(&mut self, addr: usize, weak: Weak<KeyRecord>) {
        let fast = self
            .symbol_fast
            .get_or_insert_with(|| Box::new(std::array::from_fn(|_| (0, Weak::new()))));
        fast[symbol_fast_index(addr)] = (addr, weak);
    }

    fn total_len(&self) -> usize {
        self.latin1_entries.len() + self.wide_entries.len() + self.symbols.len()
    }

    #[inline]
    fn record_by_id(&mut self, id: KeyId, entry: &Rc<KeyRecord>) {
        let idx = id.get() as usize;
        if idx >= self.by_id.len() {
            self.by_id.resize_with(idx + 1, Weak::new);
        }
        self.by_id[idx] = Rc::downgrade(entry);
    }

    fn allocate_id(&mut self) -> Result<AtomId, AtomDomainExhausted> {
        let id = self
            .next_id
            .filter(|id| id.get() <= self.limit)
            .ok_or(AtomDomainExhausted)?;
        self.next_id = id.checked_add(1);
        Ok(KeyId(id))
    }

    fn sweep_if_due(&mut self) {
        if self.total_len() < self.sweep_at {
            return;
        }
        self.latin1_entries
            .retain(|_, entry| entry.strong_count() > 0);
        self.wide_entries
            .retain(|_, entry| entry.strong_count() > 0);
        self.symbols.retain(|_, entry| entry.strong_count() > 0);
        if let Some(fast) = self.symbol_fast.as_deref_mut() {
            for slot in fast.iter_mut() {
                if slot.0 != 0 && slot.1.strong_count() == 0 {
                    *slot = (0, Weak::new());
                }
            }
        }
        #[cfg(test)]
        self.directory.retain(|_, entry| entry.strong_count() > 0);
        self.sweep_at = (self.total_len() * 2).max(MIN_SWEEP_LEN);
    }
}

/// Immutable runtime-group debug configuration. No per-site or per-loop getenv.
#[derive(Clone, Copy, Debug)]
pub(crate) struct IcPolicy {
    pub(crate) enabled: bool,
    pub(crate) verify: bool,
}

struct DomainState {
    next_variable: Cell<u64>,
    /// Monotonic never-reused shape/dictionary layout identity counter.
    next_layout_id: Cell<u64>,
    /// Incremented whenever a numeric `KeyId` is popped from `free_ids`.
    key_recycle_gen: Cell<u32>,
    /// Incremented (saturating at `u32::MAX`) whenever a new atom is interned.
    /// Guards negative (`Absent`) key caches on [`JsString`].
    intern_gen: Cell<u32>,
    /// Incremented whenever a new symbol atom is interned (`0` means no symbol
    /// has been interned in this domain yet). Guards `symbol_miss_*`.
    symbol_intern_gen: Cell<u32>,
    /// Direct-mapped negative cache `(symbol_addr, symbol_intern_gen)` avoiding
    /// `RefCell` borrows and `NameMap` probes on repeated uninterned symbol lookups.
    symbol_miss_addr: [Cell<usize>; SYMBOL_MISS_LEN],
    symbol_miss_gen: [Cell<u32>; SYMBOL_MISS_LEN],
    /// Bumped whenever any extensible variable holder in the domain gains or
    /// loses a binding (`binding::VarHolder`); scope proofs cache it.
    holder_epoch: Cell<u64>,
    runtime_group: RefCell<Weak<crate::context::GroupState>>,
    gc: crate::gc::GcWeakLists,
    well_known_symbols: RefCell<Vec<crate::value::ObjectWeakRef>>,
    symbol_registry: RefCell<Option<crate::value::ObjectWeakRef>>,
    ic_policy: IcPolicy,
    table: RefCell<AtomTable>,
    free_ids: RefCell<Vec<KeyId>>,
    // Only an attachment, never a strong root: layout owners retain the domain.
    shape_owner: RefCell<Weak<crate::value::layout::OwnerState>>,
    /// Lazily allocated bounded megamorphic cache (0 B until first megamorphic site).
    mega_cache: OnceCell<Box<crate::property::mega_cache::MegaTable>>,
    /// Lazily interned string keys for the iteration protocol (`done`, `value`, `next`, `return`).
    iter_keys: OnceCell<Box<WellKnownIterKeys>>,
    /// Lazily allocated cache of canonical `JsString`s for small integer property keys
    /// (`-512..=511`) so repeated numeric-to-string key coercions reuse cached `KeyId`s.
    small_int_strings: OnceCell<RefCell<Box<[Option<JsString>; SMALL_INT_KEY_LEN]>>>,
}

pub(crate) struct WellKnownIterKeys {
    pub(crate) done: KeyLease,
    pub(crate) value: KeyLease,
    pub(crate) next: KeyLease,
    pub(crate) ret: KeyLease,
}

/// An owned atom interning domain. Cloning shares the domain.
#[derive(Clone)]
pub(crate) struct AtomDomain(Rc<DomainState>);

impl AtomDomain {
    /// Mints a monotonic, never-reused [`LayoutId`] within this domain.
    /// `u64::MAX` is reserved for `MONO_MEGA_SENTINEL` (checked_add aborts
    /// before returning `u64::MAX`).
    #[inline]
    pub(crate) fn next_layout_id(&self) -> LayoutId {
        let current = self.0.next_layout_id.get();
        let Some(next) = current.checked_add(1) else {
            std::process::abort();
        };
        debug_assert_ne!(current, u64::MAX);
        self.0.next_layout_id.set(next);
        LayoutId(NonZeroU64::new(current).expect("layout id starts at 1"))
    }

    /// Generation incremented whenever a numeric `KeyId` is recycled.
    #[inline(always)]
    pub(crate) fn key_recycle_gen(&self) -> u32 {
        self.0.key_recycle_gen.get()
    }

    /// Generation incremented whenever a new atom is interned in this domain.
    #[inline(always)]
    pub(crate) fn intern_gen(&self) -> u32 {
        self.0.intern_gen.get()
    }

    /// O(1) upgrade of a validated `KeyId` to a live `KeyLease` without hashing.
    #[inline]
    pub(crate) fn lease_by_id(&self, id: KeyId) -> Option<KeyLease> {
        self.0
            .table
            .borrow()
            .by_id
            .get(id.get() as usize)
            .and_then(Weak::upgrade)
            .map(KeyLease)
    }

    #[inline(always)]
    fn bump_intern_gen(&self) {
        self.0
            .intern_gen
            .set(self.0.intern_gen.get().saturating_add(1));
    }

    /// Returns a domain-cached canonical [`JsString`] for small integers
    /// (`-512..=511`) so repeated numeric property-key coercions avoid string
    /// formatting and preserve cached `KeyId` / absence metadata.
    #[inline]
    pub(crate) fn small_int_string(&self, value: i32) -> Option<JsString> {
        if !(SMALL_INT_KEY_MIN..=SMALL_INT_KEY_MAX).contains(&value) {
            return None;
        }
        let idx = (value - SMALL_INT_KEY_MIN) as usize;
        let cell = self
            .0
            .small_int_strings
            .get_or_init(|| RefCell::new(Box::new(std::array::from_fn(|_| None))));
        let mut table = cell.borrow_mut();
        if let Some(existing) = &table[idx] {
            return Some(existing.clone());
        }
        let text = JsString::from(value.to_string());
        table[idx] = Some(text.clone());
        Some(text)
    }

    /// Probes the domain's bounded megamorphic cache for an ordinary object or
    /// `String` wrapper/prototype in this domain when `key` is already proven
    /// to belong to `self` (e.g., from `Bytecode::linked_property_name_if_linked`),
    /// writing directly into `dst` after releasing all `RefCell` borrows.
    #[inline]
    pub(crate) fn mega_lookup_linked_into(
        &self,
        object: &ObjectRef,
        key: &KeyLease,
        dst: &mut Value,
    ) -> bool {
        crate::diagnostics::count!(ic_mega_lookups);
        let Some(table) = self.0.mega_cache.get() else {
            crate::diagnostics::count!(ic_mega_misses_empty);
            return false;
        };
        debug_assert!(self.0.ic_policy.enabled);
        debug_assert!(key.belongs_to(self));
        if !object.is_ordinary_or_string_wrapper_named() {
            crate::diagnostics::count!(ic_mega_misses_invalid);
            return false;
        }
        table.probe_into(self, object, key.id().get(), dst)
    }

    /// Overwrites an own writable data slot via the domain's bounded
    /// megamorphic cache from `&Value` for a non-global ordinary object whose
    /// `key` is proven linked to `self`.
    #[inline]
    pub(crate) fn mega_write_linked_shared(
        &self,
        object: &ObjectRef,
        key: &KeyLease,
        value: &Value,
    ) -> bool {
        crate::diagnostics::count!(ic_mega_lookups);
        let Some(table) = self.0.mega_cache.get() else {
            crate::diagnostics::count!(ic_mega_misses_empty);
            return false;
        };
        debug_assert!(self.0.ic_policy.enabled);
        debug_assert!(key.belongs_to(self));
        debug_assert!(!object.is_global_object_flagged());
        if !object.is_ordinary_named() {
            crate::diagnostics::count!(ic_mega_misses_invalid);
            return false;
        }
        table.write_shared_into(self, object, key.id().get(), value)
    }

    /// Overwrites an own writable data slot via the domain's bounded
    /// megamorphic cache moving `value` in for a non-global ordinary object
    /// whose `key` is proven linked to `self`.
    #[inline]
    pub(crate) fn mega_write_linked_owned(
        &self,
        object: &ObjectRef,
        key: &KeyLease,
        value: Value,
    ) -> Result<(), Value> {
        crate::diagnostics::count!(ic_mega_lookups);
        let Some(table) = self.0.mega_cache.get() else {
            crate::diagnostics::count!(ic_mega_misses_empty);
            return Err(value);
        };
        debug_assert!(self.0.ic_policy.enabled);
        debug_assert!(key.belongs_to(self));
        debug_assert!(!object.is_global_object_flagged());
        if !object.is_ordinary_named() {
            crate::diagnostics::count!(ic_mega_misses_invalid);
            return Err(value);
        }
        table.write_owned_into(self, object, key.id().get(), value)
    }

    /// Probes the domain's bounded megamorphic cache for an ordinary object in
    /// this domain, releasing all `RefCell` borrows before writing `dst`.
    #[cfg(test)]
    #[inline]
    pub(crate) fn mega_lookup_into(
        &self,
        object: &ObjectRef,
        key: &KeyLease,
        dst: &mut Value,
    ) -> bool {
        crate::diagnostics::count!(ic_mega_lookups);
        let Some(table) = self.0.mega_cache.get() else {
            crate::diagnostics::count!(ic_mega_misses_empty);
            return false;
        };
        if !self.0.ic_policy.enabled || !key.belongs_to(self) || !object.is_ordinary_named() {
            crate::diagnostics::count!(ic_mega_misses_invalid);
            return false;
        }
        table.probe_into(self, object, key.id().get(), dst)
    }

    /// Inserts a verified pure megamorphic resolution into this domain's
    /// bounded cache (lazily allocating the `MEGA_TABLE_LEN`-entry table on first use).
    pub(crate) fn mega_record(
        &self,
        layout_id: LayoutId,
        epoch: u64,
        key: &KeyLease,
        admission: crate::property::mega_cache::MegaAdmission,
    ) {
        if !self.0.ic_policy.enabled || !key.belongs_to(self) {
            return;
        }
        let table = self
            .0
            .mega_cache
            .get_or_init(|| Box::new(crate::property::mega_cache::MegaTable::default()));
        table.insert(
            layout_id,
            epoch,
            key.id(),
            self.key_recycle_gen(),
            admission,
        );
    }

    #[cfg(test)]
    pub(crate) fn has_mega_cache(&self) -> bool {
        self.0.mega_cache.get().is_some()
    }

    fn pop_recycled_id(&self) -> Option<KeyId> {
        let id = self.0.free_ids.borrow_mut().pop()?;
        let Some(next) = self.0.key_recycle_gen.get().checked_add(1) else {
            std::process::abort();
        };
        self.0.key_recycle_gen.set(next);
        Some(id)
    }

    /// Logical activation identities share the communicating-realm boundary.
    /// Never recycle or wrap an identity while a scope can retain it.
    pub(crate) fn next_variable_identity(&self) -> u64 {
        let current = self.0.next_variable.get();
        let Some(next) = current.checked_add(1) else {
            std::process::abort();
        };
        self.0.next_variable.set(next);
        crate::diagnostics::count!(typed_variable_identities);
        current
    }

    /// The current extensible-holder structure epoch.
    pub(crate) fn holder_epoch(&self) -> u64 {
        self.0.holder_epoch.get()
    }

    pub(crate) fn bump_holder_epoch(&self) {
        let Some(next) = self.0.holder_epoch.get().checked_add(1) else {
            std::process::abort();
        };
        self.0.holder_epoch.set(next);
    }

    /// Cached interned string keys for the iteration protocol (`done`, `value`,
    /// `next`, `return`). Zero heap allocation or hash lookup after first use.
    #[inline]
    pub(crate) fn iter_keys(&self) -> &WellKnownIterKeys {
        self.0.iter_keys.get_or_init(|| {
            Box::new(WellKnownIterKeys {
                done: self.intern("done"),
                value: self.intern("value"),
                next: self.intern("next"),
                ret: self.intern("return"),
            })
        })
    }

    pub(crate) fn new() -> Self {
        // Reserve `u32::MAX` as the absent sentinel in `JsString`'s key cache.
        Self::with_limit(u32::MAX - 1)
    }

    #[cfg(test)]
    pub(crate) fn limited_for_test(limit: u32) -> Self {
        Self::with_limit(limit)
    }

    fn with_limit(limit: u32) -> Self {
        let limit = limit.min(u32::MAX - 1);
        Self(Rc::new(DomainState {
            next_variable: Cell::new(1),
            next_layout_id: Cell::new(1),
            key_recycle_gen: Cell::new(0),
            intern_gen: Cell::new(1),
            symbol_intern_gen: Cell::new(0),
            symbol_miss_addr: std::array::from_fn(|_| Cell::new(0)),
            symbol_miss_gen: std::array::from_fn(|_| Cell::new(0)),
            holder_epoch: Cell::new(0),
            runtime_group: RefCell::new(Weak::new()),
            gc: crate::gc::GcWeakLists::default(),
            well_known_symbols: RefCell::new(Vec::new()),
            symbol_registry: RefCell::new(None),
            ic_policy: IcPolicy {
                enabled: std::env::var_os("QJS_DISABLE_IC").is_none(),
                verify: cfg!(debug_assertions) && std::env::var_os("QJS_VERIFY_IC").is_some(),
            },
            free_ids: RefCell::new(Vec::new()),
            shape_owner: RefCell::new(Weak::new()),
            mega_cache: OnceCell::new(),
            iter_keys: OnceCell::new(),
            small_int_strings: OnceCell::new(),
            table: RefCell::new(AtomTable {
                latin1_entries: NameMap::default(),
                wide_entries: NameMap::default(),
                symbols: NameMap::default(),
                symbol_fast: None,
                by_id: Vec::new(),
                #[cfg(test)]
                directory: HashMap::new(),
                next_id: Some(NonZeroU32::MIN),
                sweep_at: MIN_SWEEP_LEN,
                created: 0,
                limit,
            }),
        }))
    }

    #[inline]
    pub(crate) fn gc(&self) -> &crate::gc::GcWeakLists {
        &self.0.gc
    }

    pub(crate) fn sweep_unused_retained_layouts(&self) {
        crate::value::layout::PropertyOwner::sweep_unused_retained_layouts(self);
    }

    /// Interns raw Latin-1 bytes (`0x00..=0xFF`) without UTF-8 validation.
    pub(crate) fn intern_latin1(&self, bytes: &[u8]) -> Atom {
        self.try_intern_latin1(bytes)
            .unwrap_or_else(|_| key_allocation_failure())
    }

    pub(crate) fn try_intern_latin1(&self, bytes: &[u8]) -> Result<Atom, AtomDomainExhausted> {
        crate::diagnostics::count!(property_key_interns);
        crate::diagnostics::count!(property_text_probes);
        let mut table = self.0.table.borrow_mut();
        if let Some(entry) = table.latin1_entries.get(bytes).and_then(Weak::upgrade) {
            return Ok(KeyLease(entry));
        }
        let id = match self.pop_recycled_id() {
            Some(id) => id,
            None => table.allocate_id()?,
        };
        let array_index = array_index_from_latin1_bytes(bytes)
            .and_then(|index| u32::try_from(index).ok())
            .unwrap_or(NO_ARRAY_INDEX);
        let js_key = JsString::from_latin1(bytes.to_vec());
        let entry = Rc::new(KeyRecord {
            id,
            kind: KeyKind::String(js_key),
            array_index,
            domain: Rc::downgrade(&self.0),
        });
        if let KeyKind::String(ref text) = entry.kind {
            text.pre_populate_key_cache(self, id);
        }
        table.latin1_entries.remove(bytes);
        table.sweep_if_due();
        table
            .latin1_entries
            .insert(Box::from(bytes), Rc::downgrade(&entry));
        table.record_by_id(id, &entry);
        #[cfg(test)]
        table.directory.insert(id, Rc::downgrade(&entry));
        table.created += 1;
        self.bump_intern_gen();
        crate::diagnostics::count!(property_atoms_created);
        Ok(KeyLease(entry))
    }

    /// Interns canonical Wide UTF-16 code units (containing at least one unit
    /// `> 0x00FF`) keyed by slice content (`Box<[u16]>`).
    fn try_intern_wide(&self, units: &[u16]) -> Result<Atom, AtomDomainExhausted> {
        crate::diagnostics::count!(property_key_interns);
        crate::diagnostics::count!(property_text_probes);
        let mut table = self.0.table.borrow_mut();
        if let Some(entry) = table.wide_entries.get(units).and_then(Weak::upgrade) {
            return Ok(KeyLease(entry));
        }
        let id = match self.pop_recycled_id() {
            Some(id) => id,
            None => table.allocate_id()?,
        };
        let js_key = JsString::from_wide_canonical(units);
        let entry = Rc::new(KeyRecord {
            id,
            kind: KeyKind::String(js_key),
            array_index: NO_ARRAY_INDEX,
            domain: Rc::downgrade(&self.0),
        });
        if let KeyKind::String(ref text) = entry.kind {
            text.pre_populate_key_cache(self, id);
        }
        table.wide_entries.remove(units);
        table.sweep_if_due();
        table
            .wide_entries
            .insert(Box::from(units), Rc::downgrade(&entry));
        table.record_by_id(id, &entry);
        #[cfg(test)]
        table.directory.insert(id, Rc::downgrade(&entry));
        table.created += 1;
        self.bump_intern_gen();
        crate::diagnostics::count!(property_atoms_created);
        Ok(KeyLease(entry))
    }

    /// Interns host UTF-8 `text`, returning the domain's live atom for its code units.
    pub(crate) fn intern(&self, text: &str) -> Atom {
        self.try_intern(text)
            .unwrap_or_else(|_| key_allocation_failure())
    }

    pub(crate) fn try_intern(&self, text: &str) -> Result<Atom, AtomDomainExhausted> {
        if text.is_ascii() {
            return self.try_intern_latin1(text.as_bytes());
        }
        self.try_intern_js_string(&JsString::from(text))
    }

    /// Interns a [`JsString`] (preserving isolated surrogates and non-ASCII units).
    pub(crate) fn intern_js_string(&self, key: &JsString) -> Atom {
        self.try_intern_js_string(key)
            .unwrap_or_else(|_| key_allocation_failure())
    }

    pub(crate) fn try_intern_js_string(&self, key: &JsString) -> Result<Atom, AtomDomainExhausted> {
        match key.units() {
            crate::value::StringUnits::Latin1(bytes) => self.try_intern_latin1(bytes),
            crate::value::StringUnits::Wide(units) => self.try_intern_wide(units),
        }
    }

    /// Looks up a live lease by raw Latin-1 bytes without UTF-8 validation or allocation.
    #[inline]
    pub(crate) fn find_latin1(&self, bytes: &[u8]) -> Option<KeyLease> {
        crate::diagnostics::count!(property_text_probes);
        self.0
            .table
            .borrow()
            .latin1_entries
            .get(bytes)
            .and_then(Weak::upgrade)
            .map(KeyLease)
    }

    /// Looks up a live lease by canonical Wide UTF-16 code units without allocation.
    #[inline]
    pub(crate) fn find_wide(&self, units: &[u16]) -> Option<KeyLease> {
        crate::diagnostics::count!(property_text_probes);
        self.0
            .table
            .borrow()
            .wide_entries
            .get(units)
            .and_then(Weak::upgrade)
            .map(KeyLease)
    }

    /// Looks up a live lease by `&str` without allocating on ASCII property names.
    #[inline]
    pub(crate) fn find(&self, text: &str) -> Option<KeyLease> {
        if text.is_ascii() {
            return self.find_latin1(text.as_bytes());
        }
        let non_ascii = JsString::from(text);
        self.find_js_string(&non_ascii)
    }

    /// Looks up a live lease by [`JsString`] without allocating or running `from_utf8`.
    #[inline]
    pub(crate) fn find_js_string(&self, key: &JsString) -> Option<KeyLease> {
        match key.units() {
            crate::value::StringUnits::Latin1(bytes) => self.find_latin1(bytes),
            crate::value::StringUnits::Wide(units) => self.find_wide(units),
        }
    }

    #[inline]
    fn bump_symbol_intern_gen(&self) {
        let next = self.0.symbol_intern_gen.get().wrapping_add(1);
        if next == 0 {
            for slot in &self.0.symbol_miss_gen {
                slot.set(0);
            }
            self.0.symbol_intern_gen.set(1);
        } else {
            self.0.symbol_intern_gen.set(next);
        }
    }

    pub(crate) fn find_symbol(&self, symbol: &ObjectRef) -> Option<KeyLease> {
        crate::diagnostics::count!(property_symbol_probes);
        let sym_gen = self.0.symbol_intern_gen.get();
        if sym_gen == 0 {
            return None;
        }
        let addr = symbol.address();
        let miss_idx = symbol_miss_index(addr);
        if self.0.symbol_miss_addr[miss_idx].get() == addr
            && self.0.symbol_miss_gen[miss_idx].get() == sym_gen
        {
            return None;
        }
        {
            let table = self.0.table.borrow();
            if let Some(fast) = table.symbol_fast.as_deref() {
                let (cached_addr, ref weak) = fast[symbol_fast_index(addr)];
                if cached_addr == addr
                    && let Some(entry) = weak.upgrade()
                {
                    return Some(KeyLease(entry));
                }
            }
        }
        self.find_symbol_slow(addr, sym_gen, miss_idx)
    }

    #[cold]
    #[inline(never)]
    fn find_symbol_slow(&self, addr: usize, sym_gen: u32, miss_idx: usize) -> Option<KeyLease> {
        let found = self
            .0
            .table
            .borrow()
            .symbols
            .get(&addr)
            .and_then(Weak::upgrade);
        if let Some(entry) = found {
            if let Ok(mut table) = self.0.table.try_borrow_mut() {
                table.cache_symbol_fast(addr, Rc::downgrade(&entry));
            }
            return Some(KeyLease(entry));
        }
        self.0.symbol_miss_addr[miss_idx].set(addr);
        self.0.symbol_miss_gen[miss_idx].set(sym_gen);
        None
    }

    /// Symbols are interned by identity, never by description. A live lease
    /// pins its symbol, so its address cannot be reused while indexed.
    pub(crate) fn intern_symbol(&self, symbol: &ObjectRef) -> KeyLease {
        self.try_intern_symbol(symbol)
            .unwrap_or_else(|_| key_allocation_failure())
    }

    fn try_intern_symbol(&self, symbol: &ObjectRef) -> Result<KeyLease, AtomDomainExhausted> {
        crate::diagnostics::count!(property_key_interns);
        crate::diagnostics::count!(property_symbol_probes);
        let addr = symbol.address();
        let mut table = self.0.table.borrow_mut();
        if let Some(entry) = table.symbols.get(&addr).and_then(Weak::upgrade) {
            table.cache_symbol_fast(addr, Rc::downgrade(&entry));
            return Ok(KeyLease(entry));
        }
        let id = match self.pop_recycled_id() {
            Some(id) => id,
            None => table.allocate_id()?,
        };
        let entry = Rc::new(KeyRecord {
            id,
            kind: KeyKind::Symbol(symbol.clone()),
            array_index: NO_ARRAY_INDEX,
            domain: Rc::downgrade(&self.0),
        });
        table.sweep_if_due();
        let weak = Rc::downgrade(&entry);
        table.symbols.insert(addr, weak.clone());
        table.cache_symbol_fast(addr, weak);
        table.record_by_id(id, &entry);
        #[cfg(test)]
        table.directory.insert(id, Rc::downgrade(&entry));
        table.created += 1;
        self.bump_intern_gen();
        self.bump_symbol_intern_gen();
        crate::diagnostics::count!(property_atoms_created);
        Ok(KeyLease(entry))
    }

    /// A borrowed numeric ID alone never keeps its record alive.
    #[cfg(test)]
    pub(crate) fn lease(&self, id: KeyId) -> Option<KeyLease> {
        self.0
            .table
            .borrow()
            .directory
            .get(&id)
            .and_then(Weak::upgrade)
            .map(KeyLease)
    }

    pub(crate) fn ic_policy(&self) -> IcPolicy {
        self.0.ic_policy
    }

    pub(crate) fn runtime_group(&self) -> &RefCell<Weak<crate::context::GroupState>> {
        &self.0.runtime_group
    }

    pub(crate) fn runtime_group_if_live(&self) -> Option<crate::context::RuntimeGroup> {
        self.0
            .runtime_group
            .try_borrow()
            .ok()?
            .upgrade()
            .map(crate::context::RuntimeGroup::from_state)
    }

    pub(crate) fn shared_well_known_symbols(&self, expected_len: usize) -> Option<Vec<ObjectRef>> {
        let guard = self.0.well_known_symbols.borrow();
        if guard.len() != expected_len {
            return None;
        }
        guard
            .iter()
            .map(crate::value::ObjectWeakRef::upgrade)
            .collect()
    }

    pub(crate) fn set_shared_well_known_symbols(&self, symbols: &[ObjectRef]) {
        *self.0.well_known_symbols.borrow_mut() =
            symbols.iter().map(ObjectRef::downgrade).collect();
    }

    pub(crate) fn shared_symbol_registry(&self) -> Option<ObjectRef> {
        self.0
            .symbol_registry
            .borrow()
            .as_ref()
            .and_then(crate::value::ObjectWeakRef::upgrade)
    }

    pub(crate) fn set_shared_symbol_registry(&self, registry: &ObjectRef) {
        *self.0.symbol_registry.borrow_mut() = Some(registry.downgrade());
    }

    pub(crate) fn shape_owner(&self) -> &RefCell<Weak<crate::value::layout::OwnerState>> {
        &self.0.shape_owner
    }

    /// A non-owning handle that identifies this domain while it lives.
    pub(crate) fn downgrade(&self) -> WeakAtomDomain {
        WeakAtomDomain(Rc::downgrade(&self.0))
    }

    /// Allocation identity guards metadata linked into this key domain.
    pub(crate) fn ptr_eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }

    /// Raw allocation identity of this domain's `DomainState`.
    ///
    /// Safe to compare against a cached pointer ONLY while a live
    /// [`WeakAtomDomain`] pins the cached allocation so it cannot be freed and
    /// reused by a later domain.
    #[inline(always)]
    pub(crate) fn identity_ptr(&self) -> usize {
        Rc::as_ptr(&self.0) as usize
    }

    /// Atoms this domain has created, including reclaimed ones.
    pub(crate) fn created_count(&self) -> u64 {
        self.0.table.borrow().created
    }

    /// Atoms some owner still holds.
    #[cfg(test)]
    pub(crate) fn live_count(&self) -> usize {
        self.0
            .table
            .borrow()
            .directory
            .values()
            .filter(|entry| entry.strong_count() > 0)
            .count()
    }

    /// Table entries, live or awaiting a sweep.
    #[cfg(test)]
    pub(crate) fn table_len(&self) -> usize {
        self.0.table.borrow().directory.len()
    }
}

impl Default for AtomDomain {
    fn default() -> Self {
        Self::new()
    }
}

impl fmt::Debug for AtomDomain {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("AtomDomain")
            .field("created", &self.created_count())
            .finish_non_exhaustive()
    }
}

/// Identifies a domain without keeping its table alive.
#[derive(Clone)]
pub(crate) struct WeakAtomDomain(Weak<DomainState>);

impl WeakAtomDomain {
    #[inline]
    pub(crate) fn is(&self, domain: &AtomDomain) -> bool {
        std::ptr::eq(self.0.as_ptr(), Rc::as_ptr(&domain.0))
    }

    pub(crate) fn is_live(&self) -> bool {
        self.0.strong_count() > 0
    }
}

/// Same non-unwinding resource failure path as Rust allocation failure.
fn key_allocation_failure() -> ! {
    std::alloc::handle_alloc_error(std::alloc::Layout::new::<KeyRecord>())
}

#[cfg(test)]
mod tests;
