#[cfg(test)]
use super::super::heap_rc::HeapRc;
use super::{JsString, KEY_GEN_MASK, KEY_ID_ABSENT};

impl JsString {
    #[cfg(test)]
    pub(crate) fn allocation_addr(&self) -> usize {
        HeapRc::as_ptr(&self.0) as usize
    }

    /// Pre-populates this string's cached `KeyId` when constructed inside an
    /// `AtomDomain`'s `KeyRecord`. Stores only a weak domain anchor, creating
    /// no reference cycle.
    #[inline]
    pub(crate) fn pre_populate_key_cache(
        &self,
        domain: &crate::property::atom::AtomDomain,
        id: crate::property::atom::KeyId,
    ) {
        self.store_present_cache(domain, id);
    }

    #[inline]
    fn store_present_cache(
        &self,
        domain: &crate::property::atom::AtomDomain,
        id: crate::property::atom::KeyId,
    ) {
        debug_assert_ne!(id.get(), KEY_ID_ABSENT);
        let recycle_gen = domain.key_recycle_gen();
        if recycle_gen >= KEY_GEN_MASK {
            return;
        }
        // Clear `key_domain` before swapping `key_owner` so `key_domain` never
        // observes a domain whose `WeakAtomDomain` is not live in `key_owner`.
        self.0.key_domain.set(0);
        *self.0.key_owner.borrow_mut() = Some(domain.downgrade());
        self.0.key_id.set(id.get());
        self.0.set_key_gen(recycle_gen);
        self.0.key_domain.set(domain.identity_ptr());
    }

    #[inline]
    fn store_absent_cache(&self, domain: &crate::property::atom::AtomDomain) {
        let intern_gen = domain.intern_gen();
        if intern_gen >= KEY_GEN_MASK {
            return;
        }
        self.0.key_domain.set(0);
        *self.0.key_owner.borrow_mut() = Some(domain.downgrade());
        self.0.key_id.set(KEY_ID_ABSENT);
        self.0.set_key_gen(intern_gen);
        self.0.key_domain.set(domain.identity_ptr());
    }

    /// Lock-free (`Cell`-only) lookup of this string's `KeyId` in `domain`.
    ///
    /// On hit (present or absent), performs zero `RefCell` borrows, zero
    /// `Weak::upgrade()` calls, zero `Rc` refcount traffic, and zero `AtomTable`
    /// probes. Sound because `key_owner` pins `domain`'s allocation address via
    /// `WeakAtomDomain`, `key_recycle_gen` guards live-id reassignment, and
    /// `intern_gen` guards negative (`Absent`) entries.
    #[inline(always)]
    pub(crate) fn property_key_id(
        &self,
        domain: &crate::property::atom::AtomDomain,
    ) -> Option<crate::property::atom::KeyId> {
        if self.0.key_domain.get() == domain.identity_ptr() {
            let raw = self.0.key_id.get();
            if raw != KEY_ID_ABSENT {
                if self.0.key_gen() == domain.key_recycle_gen() {
                    return crate::property::atom::KeyId::from_raw(raw);
                }
            } else if self.0.key_gen() == domain.intern_gen() {
                return None;
            }
        }
        self.property_key_id_miss(domain)
    }

    #[cold]
    #[inline(never)]
    fn property_key_id_miss(
        &self,
        domain: &crate::property::atom::AtomDomain,
    ) -> Option<crate::property::atom::KeyId> {
        let Some(key) = domain.find_js_string(self) else {
            self.store_absent_cache(domain);
            return None;
        };
        let id = key.id();
        self.store_present_cache(domain, id);
        Some(id)
    }

    /// Memoized non-owning lease for a computed string property key. Reads never
    /// intern or pin dead atoms; COW mutation clears this metadata and foreign
    /// domains cannot hit.
    #[inline(always)]
    pub(crate) fn property_key_lease(
        &self,
        domain: &crate::property::atom::AtomDomain,
    ) -> Option<crate::property::atom::KeyLease> {
        if self.0.key_domain.get() == domain.identity_ptr() {
            let raw = self.0.key_id.get();
            if raw != KEY_ID_ABSENT {
                if self.0.key_gen() == domain.key_recycle_gen()
                    && let Some(id) = crate::property::atom::KeyId::from_raw(raw)
                {
                    if let Some(lease) = domain.lease_by_id(id) {
                        return Some(lease);
                    }
                    // The atom died and has not yet been recycled, so it cannot
                    // currently exist in `domain`.
                    return None;
                }
            } else if self.0.key_gen() == domain.intern_gen() {
                return None;
            }
        }
        self.property_key_lease_miss(domain)
    }

    #[cold]
    #[inline(never)]
    fn property_key_lease_miss(
        &self,
        domain: &crate::property::atom::AtomDomain,
    ) -> Option<crate::property::atom::KeyLease> {
        let Some(key) = domain.find_js_string(self) else {
            self.store_absent_cache(domain);
            return None;
        };
        self.store_present_cache(domain, key.id());
        Some(key)
    }

    /// Memoized interning lease for write/define paths. Reuses an already-live
    /// lease in `domain` without probing the hash table, and stores a non-owning
    /// weak domain anchor + cached `KeyId` on miss.
    #[inline(always)]
    pub(crate) fn intern_property_key_lease(
        &self,
        domain: &crate::property::atom::AtomDomain,
    ) -> crate::property::atom::KeyLease {
        if self.0.key_domain.get() == domain.identity_ptr() {
            let raw = self.0.key_id.get();
            if raw != 0
                && raw != KEY_ID_ABSENT
                && self.0.key_gen() == domain.key_recycle_gen()
                && let Some(id) = crate::property::atom::KeyId::from_raw(raw)
                && let Some(lease) = domain.lease_by_id(id)
            {
                return lease;
            }
        }
        self.intern_property_key_lease_miss(domain)
    }

    #[cold]
    #[inline(never)]
    fn intern_property_key_lease_miss(
        &self,
        domain: &crate::property::atom::AtomDomain,
    ) -> crate::property::atom::KeyLease {
        let key = domain.intern_js_string(self);
        self.store_present_cache(domain, key.id());
        key
    }
}
