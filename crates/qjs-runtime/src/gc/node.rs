//! Strongly-held snapshot handles (`GcNode`) for all 34 cycle-capable heap node kinds.

use std::{cell::RefCell, rc::Rc};

use crate::{
    ArrayRef, Bytecode, Function, MapRef, ObjectRef, Prototype, SetRef, Value,
    array::ArrayFromAsyncState,
    binding::{BindingCell, DynamicBindings, ScopeLease, VarHolder},
    bytecode::{CachedTemplate, ClassDefinition, IcDomainGuard},
    context::{CallOwner, CreationContext, ModuleContext, ModuleImports, Realm},
    function::{InstanceElementInitializer, LazyArguments, NativeCaptures},
    module::{ImportMetaSlot, ModuleGraph, ModuleHostRef},
    private::{
        PrivateBinding, PrivateEnvironment, PrivateStorage, clear_private_bindings_cycle_edges,
        visit_private_bindings_gc_edges,
    },
    property::atom::AtomDomain,
    proxy::ProxyRef,
    value::{
        AccessorState, IteratorHelperSlots, NamespaceAliasMap, layout::NamedStorage, teardown,
    },
};

use super::{GcId, GcVisitor, pack_gc_id, registry::OrphanWeakHandle};

#[derive(Clone)]
pub(super) enum GcNode {
    Object(ObjectRef),
    Array(ArrayRef),
    Function(Function),
    Proxy(ProxyRef),
    Map(MapRef),
    Set(SetRef),
    BindingCell(BindingCell),
    Accessor(Rc<AccessorState>),
    NamedStorage(Rc<NamedStorage>),
    SharedPrototype(Rc<Prototype>),
    ScopeLease(Rc<ScopeLease>),
    VarHolder(Rc<VarHolder>),
    CallOwner(Rc<CallOwner>),
    CreationContext(Rc<CreationContext>),
    NativeCaptures(Rc<NativeCaptures>),
    InstanceElements(Rc<Vec<InstanceElementInitializer>>),
    PrivateStorage(PrivateStorage),
    PrivateEnvOuter(Rc<PrivateEnvironment>),
    PrivateEnvBindings(Rc<RefCell<Vec<(String, PrivateBinding)>>>),
    IteratorHelper(Rc<IteratorHelperSlots>),
    LazyArguments(Rc<LazyArguments>),
    Realm(Realm),
    DynamicBindings(DynamicBindings),
    ModuleContext(Rc<ModuleContext>),
    ModuleImports(ModuleImports),
    ModuleHost(ModuleHostRef),
    ModuleGraph(Rc<RefCell<ModuleGraph>>),
    Bytecode(Rc<Bytecode>),
    TemplateCache(Rc<RefCell<Vec<CachedTemplate>>>),
    ClassDefinition(Rc<ClassDefinition>),
    IcDomainGuard(IcDomainGuard),
    ArrayFromAsync(Rc<RefCell<ArrayFromAsyncState>>),
    ModuleNamespaceAliases(Rc<NamespaceAliasMap>),
    ImportMetaSlot(ImportMetaSlot),
}

impl GcNode {
    #[inline]
    pub(super) fn identity(&self) -> GcId {
        let raw = match self {
            Self::Object(v) => (1, v.address()),
            Self::Array(v) => (2, v.address()),
            Self::Function(v) => (3, v.address()),
            Self::Proxy(v) => (4, v.address()),
            Self::Map(v) => (5, v.address()),
            Self::Set(v) => (6, v.address()),
            Self::BindingCell(v) => (7, v.address()),
            Self::Accessor(v) => (8, Rc::as_ptr(v) as usize),
            Self::NamedStorage(v) => (9, Rc::as_ptr(v) as usize),
            Self::SharedPrototype(v) => (10, Rc::as_ptr(v) as usize),
            Self::ScopeLease(v) => (11, Rc::as_ptr(v) as usize),
            Self::VarHolder(v) => (12, Rc::as_ptr(v) as usize),
            Self::CallOwner(v) => (13, Rc::as_ptr(v) as usize),
            Self::CreationContext(v) => (14, Rc::as_ptr(v) as usize),
            Self::NativeCaptures(v) => (15, Rc::as_ptr(v) as usize),
            Self::InstanceElements(v) => (16, Rc::as_ptr(v) as usize),
            Self::PrivateStorage(v) => (17, v.address()),
            Self::PrivateEnvOuter(v) => (18, Rc::as_ptr(v) as usize),
            Self::PrivateEnvBindings(v) => (19, Rc::as_ptr(v) as usize),
            Self::IteratorHelper(v) => (20, Rc::as_ptr(v) as usize),
            Self::LazyArguments(v) => (21, Rc::as_ptr(v) as usize),
            Self::Realm(v) => (22, Rc::as_ptr(v) as usize),
            Self::DynamicBindings(v) => (23, v.address()),
            Self::ModuleContext(v) => (24, Rc::as_ptr(v) as usize),
            Self::ModuleImports(v) => (25, Rc::as_ptr(v) as usize),
            Self::ModuleHost(v) => (26, Rc::as_ptr(v) as usize),
            Self::ModuleGraph(v) => (27, Rc::as_ptr(v) as usize),
            Self::Bytecode(v) => (28, Rc::as_ptr(v) as usize),
            Self::TemplateCache(v) => (29, Rc::as_ptr(v) as usize),
            Self::ClassDefinition(v) => (30, Rc::as_ptr(v) as usize),
            Self::IcDomainGuard(v) => (31, v.address()),
            Self::ArrayFromAsync(v) => (32, Rc::as_ptr(v) as usize),
            Self::ModuleNamespaceAliases(v) => (33, Rc::as_ptr(v) as usize),
            Self::ImportMetaSlot(v) => (34, Rc::as_ptr(v) as usize),
        };
        pack_gc_id(raw)
    }

    #[inline]
    pub(super) fn inline_gc_slot(&self) -> Option<u32> {
        Some(match self {
            Self::Object(v) => v.gc_slot(),
            Self::Array(v) => v.gc_slot(),
            Self::Function(v) => v.gc_slot(),
            Self::Proxy(v) => v.gc_slot(),
            Self::Map(v) => v.gc_slot(),
            Self::Set(v) => v.gc_slot(),
            Self::BindingCell(v) => v.gc_slot(),
            _ => return None,
        })
    }

    #[inline]
    pub(super) fn set_inline_gc_slot(&self, slot: u32) {
        match self {
            Self::Object(v) => v.set_gc_slot(slot),
            Self::Array(v) => v.set_gc_slot(slot),
            Self::Function(v) => v.set_gc_slot(slot),
            Self::Proxy(v) => v.set_gc_slot(slot),
            Self::Map(v) => v.set_gc_slot(slot),
            Self::Set(v) => v.set_gc_slot(slot),
            Self::BindingCell(v) => v.set_gc_slot(slot),
            _ => {}
        }
    }

    #[inline]
    pub(super) fn strong_count(&self) -> usize {
        match self {
            Self::Object(v) => v.strong_count(),
            Self::Array(v) => v.strong_count(),
            Self::Function(v) => v.strong_count(),
            Self::Proxy(v) => v.strong_count(),
            Self::Map(v) => v.strong_count(),
            Self::Set(v) => v.strong_count(),
            Self::BindingCell(v) => v.strong_count(),
            Self::Accessor(v) => Rc::strong_count(v),
            Self::NamedStorage(v) => Rc::strong_count(v),
            Self::SharedPrototype(v) => Rc::strong_count(v),
            Self::ScopeLease(v) => Rc::strong_count(v),
            Self::VarHolder(v) => Rc::strong_count(v),
            Self::CallOwner(v) => Rc::strong_count(v),
            Self::CreationContext(v) => Rc::strong_count(v),
            Self::NativeCaptures(v) => Rc::strong_count(v),
            Self::InstanceElements(v) => Rc::strong_count(v),
            Self::PrivateStorage(v) => v.strong_count(),
            Self::PrivateEnvOuter(v) => Rc::strong_count(v),
            Self::PrivateEnvBindings(v) => Rc::strong_count(v),
            Self::IteratorHelper(v) => Rc::strong_count(v),
            Self::LazyArguments(v) => Rc::strong_count(v),
            Self::Realm(v) => Rc::strong_count(v),
            Self::DynamicBindings(v) => v.strong_count(),
            Self::ModuleContext(v) => Rc::strong_count(v),
            Self::ModuleImports(v) => Rc::strong_count(v),
            Self::ModuleHost(v) => Rc::strong_count(v),
            Self::ModuleGraph(v) => Rc::strong_count(v),
            Self::Bytecode(v) => Rc::strong_count(v),
            Self::TemplateCache(v) => Rc::strong_count(v),
            Self::ClassDefinition(v) => Rc::strong_count(v),
            Self::IcDomainGuard(v) => v.strong_count(),
            Self::ArrayFromAsync(v) => Rc::strong_count(v),
            Self::ModuleNamespaceAliases(v) => Rc::strong_count(v),
            Self::ImportMetaSlot(v) => Rc::strong_count(v),
        }
    }

    pub(super) fn arm_orphan_sweep(&self) -> Option<OrphanWeakHandle> {
        match self {
            // Primitive Symbols are immutable, prototype-free leaf allocations
            // (and may be retained by layout `KeyRecord`s); they can never pin
            // a cycle and drop directly via `Rc` when released.
            Self::Object(v) if !v.is_symbol_primitive() => {
                v.arm_orphan_sweep();
                Some(OrphanWeakHandle::Object(v.downgrade()))
            }
            Self::Array(v) => {
                v.arm_orphan_sweep();
                Some(OrphanWeakHandle::Array(v.downgrade()))
            }
            Self::Function(v) => {
                v.arm_orphan_sweep();
                Some(OrphanWeakHandle::Function(v.downgrade()))
            }
            Self::Proxy(v) => {
                v.arm_orphan_sweep();
                Some(OrphanWeakHandle::Proxy(v.downgrade()))
            }
            Self::Map(v) => {
                v.arm_orphan_sweep();
                Some(OrphanWeakHandle::Map(v.downgrade()))
            }
            Self::Set(v) => {
                v.arm_orphan_sweep();
                Some(OrphanWeakHandle::Set(v.downgrade()))
            }
            _ => None,
        }
    }

    #[inline]
    pub(super) fn is_primary(&self) -> bool {
        matches!(
            self,
            Self::Object(_)
                | Self::Array(_)
                | Self::Function(_)
                | Self::Proxy(_)
                | Self::Map(_)
                | Self::Set(_)
                | Self::BindingCell(_)
        )
    }

    /// Whether this node corresponds to one unit of `GcWeakLists::allocation_debt`
    /// (the six cycle-tracked JS heap containers registered via `bump_debt()`).
    #[inline]
    pub(super) fn is_tracked_allocation(&self) -> bool {
        matches!(
            self,
            Self::Object(_)
                | Self::Array(_)
                | Self::Function(_)
                | Self::Proxy(_)
                | Self::Map(_)
                | Self::Set(_)
        )
    }

    pub(super) fn visit_edges(&self, visitor: &mut GcVisitor<'_>) {
        match self {
            Self::Object(v) => v.visit_gc_edges(visitor),
            Self::Array(v) => v.visit_gc_edges(visitor),
            Self::Function(v) => v.visit_gc_edges(visitor),
            Self::Proxy(v) => v.visit_gc_edges(visitor),
            Self::Map(v) => v.visit_gc_edges(visitor),
            Self::Set(v) => v.visit_gc_edges(visitor),
            Self::BindingCell(v) => v.visit_gc_edges(visitor),
            Self::Accessor(v) => v.visit_gc_edges(visitor),
            Self::NamedStorage(v) => v.visit_gc_edges(visitor),
            Self::SharedPrototype(v) => visitor.visit_prototype(v),
            Self::ScopeLease(v) => v.visit_gc_edges(visitor),
            Self::VarHolder(v) => v.visit_gc_edges(visitor),
            Self::CallOwner(v) => v.visit_gc_edges(visitor),
            Self::CreationContext(v) => v.visit_gc_edges(visitor),
            Self::NativeCaptures(v) => v.visit_gc_edges(visitor),
            Self::InstanceElements(v) => {
                InstanceElementInitializer::visit_slice_gc_edges(v, visitor)
            }
            Self::PrivateStorage(v) => v.visit_gc_edges(visitor),
            Self::PrivateEnvOuter(v) => visitor.visit_private_environment(v),
            Self::PrivateEnvBindings(v) => visit_private_bindings_gc_edges(v, visitor),
            Self::IteratorHelper(v) => v.visit_gc_edges(visitor),
            Self::LazyArguments(v) => v.visit_gc_edges(visitor),
            Self::Realm(v) => v.visit_gc_edges(visitor),
            Self::DynamicBindings(v) => v.visit_gc_edges(visitor),
            Self::ModuleContext(v) => v.visit_gc_edges(visitor),
            Self::ModuleImports(v) => {
                for (bindings, _) in v.values() {
                    visitor.visit_dynamic_bindings(bindings);
                }
            }
            Self::ModuleHost(v) => {
                if let Ok(host) = v.try_borrow() {
                    host.visit_gc_edges(visitor);
                }
            }
            Self::ModuleGraph(v) => {
                if let Ok(graph) = v.try_borrow() {
                    graph.visit_gc_edges(visitor);
                }
            }
            Self::Bytecode(v) => v.visit_gc_edges(visitor),
            Self::TemplateCache(v) => {
                let domain = visitor.domain();
                if let Ok(entries) = v.try_borrow() {
                    for entry in entries.iter() {
                        if entry
                            .realm
                            .upgrade()
                            .is_some_and(|realm| realm.atoms().ptr_eq(domain))
                        {
                            visitor.visit_value(&entry.value);
                        }
                    }
                }
            }
            Self::ClassDefinition(v) => v.visit_gc_edges(visitor),
            Self::IcDomainGuard(v) => v.visit_gc_edges(visitor),
            Self::ArrayFromAsync(v) => {
                if let Ok(state) = v.try_borrow() {
                    state.visit_gc_edges(visitor);
                }
            }
            Self::ModuleNamespaceAliases(v) => {
                for (bindings, _) in v.values() {
                    visitor.visit_dynamic_bindings(bindings);
                }
            }
            Self::ImportMetaSlot(v) => {
                if let Ok(slot) = v.try_borrow()
                    && let Some(meta) = slot.as_ref()
                {
                    visitor.visit_object(meta);
                }
            }
        }
    }

    pub(super) fn clear_cycle_edges(&self, domain: &AtomDomain, pending: &mut Vec<Value>) {
        match self {
            Self::Object(v) => v.clear_cycle_edges(pending),
            Self::Array(v) => v.clear_cycle_edges(pending),
            Self::Function(v) => v.clear_cycle_edges(pending),
            Self::Proxy(v) => v.clear_cycle_edges(pending),
            Self::Map(v) => v.clear_cycle_edges(pending),
            Self::Set(v) => v.clear_cycle_edges(pending),
            Self::BindingCell(v) => v.clear_cycle_edges(pending),
            Self::VarHolder(v) => v.clear_cycle_edges(),
            Self::PrivateStorage(v) => v.clear_cycle_edges(pending),
            Self::PrivateEnvBindings(v) => clear_private_bindings_cycle_edges(v, pending),
            Self::IteratorHelper(v) => v.clear_cycle_edges(pending),
            Self::LazyArguments(v) => v.clear_cycle_edges(pending),
            Self::Realm(v) => v.clear_cycle_edges(pending),
            Self::DynamicBindings(v) => v.clear_cycle_edges(),
            Self::ModuleGraph(v) => {
                if let Ok(mut graph) = v.try_borrow_mut() {
                    graph.clear_cycle_edges(pending);
                }
            }
            Self::Bytecode(v) => v.clear_cycle_edges(domain),
            Self::TemplateCache(v) => {
                if let Ok(mut entries) = v.try_borrow_mut() {
                    let mut idx = 0;
                    while idx < entries.len() {
                        let belongs_to_domain = entries[idx]
                            .realm
                            .upgrade()
                            .is_none_or(|realm| realm.atoms().ptr_eq(domain));
                        if belongs_to_domain {
                            let mut removed = entries.swap_remove(idx);
                            teardown::defer_if_last(&mut removed.value, pending);
                        } else {
                            idx += 1;
                        }
                    }
                }
            }
            Self::IcDomainGuard(v) => v.clear_cycle_edges(domain),
            Self::ArrayFromAsync(v) => {
                if let Ok(mut state) = v.try_borrow_mut() {
                    state.clear_cycle_edges(pending);
                }
            }
            Self::ImportMetaSlot(v) => {
                if let Ok(mut slot) = v.try_borrow_mut() {
                    *slot = None;
                }
            }
            Self::Accessor(_)
            | Self::NamedStorage(_)
            | Self::SharedPrototype(_)
            | Self::ScopeLease(_)
            | Self::CallOwner(_)
            | Self::CreationContext(_)
            | Self::NativeCaptures(_)
            | Self::InstanceElements(_)
            | Self::PrivateEnvOuter(_)
            | Self::ModuleContext(_)
            | Self::ModuleImports(_)
            | Self::ModuleHost(_)
            | Self::ClassDefinition(_)
            | Self::ModuleNamespaceAliases(_) => {}
        }
    }
}
