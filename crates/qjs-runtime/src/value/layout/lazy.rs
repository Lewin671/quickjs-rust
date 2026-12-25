//! Empty named authorities own only their canonical layout and explicit
//! prototype. Value storage is allocated on mutation, never on a read probe.
use super::*;
use crate::Prototype;

pub(crate) enum NamedStorage {
    Sentinel,
    Empty {
        layout: Rc<Layout>,
        prototype: Option<Rc<Prototype>>,
    },
    Full(Box<NamedStore>),
}
impl NamedStorage {
    pub(crate) fn new(domain: &AtomDomain, prototype: Option<Prototype>, flavor: u16) -> Self {
        crate::ObjectRef::realize_lazy_prototype(prototype.as_ref());
        let layout = PropertyOwner::new(domain.clone()).root_for(prototype.as_ref(), flavor);
        let prototype = NamedStore::compact_prototype(&layout, prototype);
        Self::Empty { layout, prototype }
    }
    /// Clone a cached per-realm empty `Function` seed without heap allocation
    /// or `PropertyOwner::root_for` lookup.
    #[inline]
    pub(crate) fn clone_empty_seed(&self) -> Self {
        match self {
            Self::Empty { layout, prototype } => Self::Empty {
                layout: Rc::clone(layout),
                prototype: prototype.as_ref().map(Rc::clone),
            },
            _ => panic!("function named seed must be NamedStorage::Empty"),
        }
    }
    /// Fork a realm's immutable empty seed on the first receiver mutation.
    pub(crate) fn fork_empty_store(&self) -> NamedStore {
        match self {
            Self::Empty { layout, prototype } => NamedStore {
                layout: layout.clone(),
                prototype: prototype.as_deref().cloned(),
                values: ValueSlots::Empty,
                cold: ColdStorage::default(),
            },
            _ => panic!("array seed must be an empty authority"),
        }
    }
    pub(crate) fn store(&self) -> Option<&NamedStore> {
        match self {
            Self::Full(s) => Some(s),
            _ => None,
        }
    }
    pub(crate) fn store_mut(&mut self) -> &mut NamedStore {
        if let Self::Empty { layout, prototype } = self {
            let store = NamedStore {
                layout: layout.clone(),
                prototype: prototype.as_deref().cloned(),
                values: ValueSlots::Empty,
                cold: ColdStorage::default(),
            };
            *self = Self::Full(Box::new(store));
        }
        match self {
            Self::Full(s) => s,
            _ => panic!("TDZ sentinel has no public object storage"),
        }
    }
    pub(crate) fn domain(&self) -> &AtomDomain {
        match self {
            Self::Empty { layout, .. } => &layout.domain,
            Self::Full(s) => s.domain(),
            Self::Sentinel => panic!("TDZ sentinel domain"),
        }
    }
    pub(crate) fn try_domain(&self) -> Option<&AtomDomain> {
        match self {
            Self::Empty { layout, .. } => Some(&layout.domain),
            Self::Full(s) => Some(s.domain()),
            Self::Sentinel => None,
        }
    }
    pub(crate) fn version(&self) -> Option<LayoutVersion> {
        match self {
            Self::Empty { layout, .. } => Some(LayoutVersion::shared(layout)),
            Self::Full(s) => Some(s.version()),
            Self::Sentinel => None,
        }
    }
    pub(crate) fn matches(&self, v: &LayoutVersion) -> bool {
        match self {
            Self::Empty { layout, .. } => v.matches_layout(layout, 0),
            Self::Full(s) => s.matches_version(v),
            Self::Sentinel => false,
        }
    }
    pub(crate) fn first_prototype_data(&self, version: &LayoutVersion, slot: u32) -> Option<Value> {
        match self {
            Self::Empty { prototype, .. } if self.matches(version) => {
                prototype.as_deref()?.load_guarded_data(slot)
            }
            Self::Full(s) => s.first_prototype_data(version, slot),
            _ => None,
        }
    }
    pub(crate) fn prototype_is_object(&self, expected: &crate::ObjectRef) -> bool {
        match self {
            Self::Empty { prototype, .. } => {
                matches!(prototype.as_deref(), Some(Prototype::Object(actual)) if actual.ptr_eq(expected))
            }
            Self::Full(store) => store.prototype_is_object(expected),
            Self::Sentinel => false,
        }
    }
    pub(crate) fn prototype(&self) -> Option<Prototype> {
        match self {
            Self::Empty { prototype, .. } => prototype.as_deref().cloned(),
            Self::Full(s) => s.prototype(),
            Self::Sentinel => None,
        }
    }
    pub(crate) fn chain_dependency(&self) -> Option<StructuralDependency> {
        match self {
            Self::Empty { prototype, .. } => prototype.as_deref()?.enter_prototype_mode()?.token(),
            Self::Full(s) => s.chain_dependency(),
            Self::Sentinel => None,
        }
    }
    pub(crate) fn set_prototype(&mut self, p: Option<Prototype>, flavor: u16) {
        debug_assert!(
            !matches!(&p, Some(Prototype::Object(proto)) if proto.has_lazy_builtins()),
            "caller must realize pending lazy built-ins before installing as prototype"
        );
        match self {
            Self::Empty { layout, prototype } => {
                let owner = PropertyOwner::new(layout.domain.clone());
                let next = owner.root_for(p.as_ref(), flavor);
                *prototype = NamedStore::compact_prototype(&next, p);
                *layout = next;
            }
            Self::Full(s) => s.rebase(p, flavor),
            Self::Sentinel => {}
        }
    }
    pub(crate) fn set_flavor(&mut self, flavor: u16) {
        let p = self.prototype();
        self.set_prototype(p, flavor)
    }
    pub(crate) fn materialize_function_defaults(
        &mut self,
        flavor: u16,
        length_value: Value,
        name_value: Value,
        reserve_prototype: bool,
    ) -> bool {
        let Self::Empty { layout, prototype } = self else {
            return false;
        };
        let owner = PropertyOwner::new(layout.domain.clone());
        let proto = prototype.as_deref().cloned();
        let (kind, address) = proto.as_ref().map(Prototype::identity).unwrap_or((0, 0));
        let cache_key = (kind, address, flavor, reserve_prototype);
        if let Some(target_layout) = owner
            .0
            .fn_defaults
            .borrow()
            .get(&cache_key)
            .and_then(Weak::upgrade)
            && target_layout
                .prototype
                .as_ref()
                .is_none_or(|wp| wp.upgrade().is_some())
        {
            let values = if reserve_prototype {
                let mut slots = Vec::with_capacity(4);
                slots.push(length_value);
                slots.push(name_value);
                slots.push(Value::undefined());
                ValueSlots::Heap(slots)
            } else {
                ValueSlots::Two([length_value, name_value])
            };
            *self = Self::Full(Box::new(NamedStore {
                layout: target_layout,
                prototype: proto,
                values,
                cold: ColdStorage::default(),
            }));
            return true;
        }
        let next_root = owner.root_for(proto.as_ref(), flavor);
        let mut store = NamedStore {
            layout: next_root,
            prototype: proto,
            values: ValueSlots::Empty,
            cold: ColdStorage::default(),
        };
        store.insert_text("length", Property::data(length_value, false, false, true));
        store.insert_text("name", Property::data(name_value, false, false, true));
        if reserve_prototype {
            store.insert_text(
                "prototype",
                Property::data(Value::undefined(), false, true, false),
            );
        }
        owner
            .0
            .fn_defaults
            .borrow_mut()
            .insert(cache_key, Rc::downgrade(&store.layout));
        *self = Self::Full(Box::new(store));
        true
    }
    pub(crate) fn defer_children(&mut self, pending: &mut Vec<Value>) {
        match self {
            Self::Full(s) => s.defer_children(pending),
            Self::Empty { prototype, .. } => {
                if let Some(p) = prototype.take().and_then(Rc::into_inner) {
                    let mut value = p.into_value();
                    crate::value::teardown::defer_if_last(&mut value, pending);
                }
            }
            Self::Sentinel => {}
        }
    }
    pub(crate) fn visit_gc_edges(&self, visitor: &mut crate::gc::GcVisitor<'_>) {
        match self {
            Self::Sentinel => {}
            Self::Empty { prototype, .. } => {
                if let Some(prototype) = prototype {
                    visitor.visit_shared_prototype(prototype);
                }
            }
            Self::Full(store) => store.visit_gc_edges(visitor),
        }
    }
}
