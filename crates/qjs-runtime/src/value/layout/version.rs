//! Shared guards are allocation identities. Only private dictionaries carry an
//! epoch; zero is reserved for immutable shared layouts and is never recycled.
use super::*;
#[derive(Clone, Debug)]
pub(crate) struct LayoutVersion {
    layout: Weak<Layout>,
    epoch: u64,
}
impl PartialEq for LayoutVersion {
    fn eq(&self, other: &Self) -> bool {
        self.epoch == other.epoch && self.layout.ptr_eq(&other.layout)
    }
}
impl Eq for LayoutVersion {}
impl LayoutVersion {
    pub(super) fn shared(layout: &Rc<Layout>) -> Self {
        Self {
            layout: Rc::downgrade(layout),
            epoch: 0,
        }
    }
    #[inline(always)]
    pub(super) fn matches_layout(&self, layout: &Rc<Layout>, epoch: u64) -> bool {
        self.layout.as_ptr() == Rc::as_ptr(layout) && (self.epoch == 0 || self.epoch == epoch)
    }
    pub(crate) fn empty() -> Self {
        Self {
            layout: Weak::new(),
            epoch: 0,
        }
    }
    #[inline(always)]
    pub(crate) fn is_shared(&self) -> bool {
        self.epoch == 0
    }
    #[inline(always)]
    pub(super) fn matches_identity(&self, layout: &Rc<Layout>) -> bool {
        self.layout.as_ptr() == Rc::as_ptr(layout)
    }
    pub(crate) fn is_alive(&self) -> bool {
        self.layout.strong_count() > 0
    }
    /// Returns the monotonic `LayoutId` iff this version guards a live,
    /// published, non-dictionary ordinary-object (`flavor == 0`) layout inside
    /// `domain`. Used only on cold IC recording/promotion.
    pub(crate) fn shared_ordinary_layout_id_in(
        &self,
        domain: &AtomDomain,
    ) -> Option<crate::property::atom::LayoutId> {
        self.shared_layout_id_in(domain, false).map(|(id, _)| id)
    }

    /// Returns `(LayoutId, epoch)` iff this version guards a live, published,
    /// ordinary-object (`flavor == 0`) layout inside `domain` — either a
    /// shared layout (`epoch == 0`) or a private dictionary layout
    /// (`epoch >= 1`). Used only on cold IC recording/promotion.
    pub(crate) fn ordinary_layout_id_and_epoch_in(
        &self,
        domain: &AtomDomain,
    ) -> Option<(crate::property::atom::LayoutId, u64)> {
        let layout = self.layout.upgrade()?;
        if layout.flavor != 0
            || layout.deferred_seed
            || layout.transient
            || !layout.domain.ptr_eq(domain)
        {
            return None;
        }
        if layout.dictionary {
            (self.epoch != 0).then_some((layout.id, self.epoch))
        } else {
            (self.epoch == 0).then_some((layout.id, 0))
        }
    }

    /// Returns `(LayoutId, is_ordinary)` iff this version guards a live,
    /// published, non-dictionary layout inside `domain` whose flavor is either
    /// ordinary (`0`) or, when `allow_string_wrapper` is true (proven non-index
    /// read key), `StringWrapper` (`3`, e.g. `String.prototype` or `new String`).
    /// Used only on cold IC recording/promotion.
    pub(crate) fn shared_layout_id_in(
        &self,
        domain: &AtomDomain,
        allow_string_wrapper: bool,
    ) -> Option<(crate::property::atom::LayoutId, bool)> {
        if self.epoch != 0 {
            return None;
        }
        let layout = self.layout.upgrade()?;
        let is_ordinary = layout.flavor == 0;
        if layout.dictionary
            || layout.deferred_seed
            || layout.transient
            || !(is_ordinary || (allow_string_wrapper && layout.flavor == 3))
            || !layout.domain.ptr_eq(domain)
        {
            return None;
        }
        Some((layout.id, is_ordinary))
    }
}
impl NamedStore {
    pub(crate) fn version(&self) -> LayoutVersion {
        LayoutVersion {
            layout: Rc::downgrade(self.guard_layout()),
            epoch: if self.layout.dictionary {
                self.epoch().max(1)
            } else {
                0
            },
        }
    }
    /// Own shared entries cannot name an empty deferred receiver. This guard
    /// intentionally compiles to one identity comparison, including poly masks.
    #[inline(always)]
    pub(crate) fn matches_shared_identity(&self, expected: &LayoutVersion) -> bool {
        expected.matches_identity(&self.layout)
    }
    /// A present own slot proves that its layout has already been published.
    #[inline(always)]
    pub(crate) fn matches_own_version(&self, expected: &LayoutVersion) -> bool {
        Rc::as_ptr(&self.layout) == expected.layout.as_ptr()
            && (expected.epoch == 0 || expected.epoch == self.layout.epoch.get())
    }
    #[inline(always)]
    pub(crate) fn matches_version(&self, expected: &LayoutVersion) -> bool {
        self.matches_own_version(expected)
            || (self.needs_publication()
                && self
                    .cold
                    .guard()
                    .is_some_and(|layout| expected.matches_layout(layout, 0)))
    }
}
impl Clone for Layout {
    fn clone(&self) -> Self {
        self.copied(self.dictionary)
    }
}
#[derive(Clone, Debug)]
pub(crate) struct StructuralDependency(Rc<std::cell::Cell<bool>>);
impl StructuralDependency {
    pub(super) fn new() -> Self {
        Self(Rc::new(std::cell::Cell::new(true)))
    }
    pub(crate) fn is_valid(&self) -> bool {
        self.0.get()
    }
    pub(super) fn invalidate(&self) {
        self.0.set(false)
    }
}
