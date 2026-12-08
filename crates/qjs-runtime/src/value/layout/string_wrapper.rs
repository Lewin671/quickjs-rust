//! Realm-owned metadata for an intrinsic String wrapper's fixed own length.
//! The template owns no values; its prototype is already a realm intrinsic.
use super::*;
pub(crate) struct StringWrapperLayout {
    layout: Rc<Layout>,
    prototype: Option<Rc<crate::Prototype>>,
}
impl StringWrapperLayout {
    pub(crate) fn new(domain: &AtomDomain, prototype: crate::ObjectRef) -> Self {
        let mut store = NamedStore::string_wrapper(domain, Some(prototype), 0.0);
        store.materialize_layout();
        Self {
            layout: store.layout,
            prototype: store.prototype.map(Rc::new),
        }
    }
    pub(crate) fn instantiate(&self, length: f64) -> NamedStore {
        let store = NamedStore {
            layout: self.layout.clone(),
            prototype: self.prototype.as_deref().cloned(),
            values: ValueSlots::one(Value::number(length)),
            cold: ColdStorage::default(),
        };
        store.verify();
        store
    }
    pub(crate) fn visit_gc_edges(&self, visitor: &mut crate::gc::GcVisitor<'_>) {
        if let Some(prototype) = &self.prototype {
            visitor.visit_shared_prototype(prototype);
        }
    }
}
impl NamedStore {
    /// Unobserved String construction installs the final exotic flavor first.
    pub(crate) fn string_wrapper(
        domain: &AtomDomain,
        prototype: Option<crate::ObjectRef>,
        length: f64,
    ) -> Self {
        let mut store =
            Self::empty_with_prototype(domain, prototype.map(crate::Prototype::Object), 3);
        store.insert_text(
            "length",
            Property::data(Value::number(length), false, false, false),
        );
        store
    }
}
