//! Graph edge visitor (`GcVisitor`) for discovery, trial deletion, and strong marking.

use std::{cell::RefCell, rc::Rc};

use crate::{
    ArrayRef, Bytecode, Function, MapRef, ObjectRef, Prototype, SetRef, Value,
    array::ArrayFromAsyncState,
    binding::{BindingCell, DynamicBindings, ScopeLease, VarHolder},
    bytecode::{CachedTemplate, ClassDefinition, IcDomainGuard},
    context::{CallOwner, CreationContext, ModuleContext, ModuleImports, Realm},
    function::{InstanceElementInitializer, LazyArguments, NativeCaptures},
    module::{ImportMetaSlot, ModuleGraph, ModuleHostRef},
    private::{PrivateEnvironment, PrivateState, PrivateStorage},
    property::atom::AtomDomain,
    proxy::ProxyRef,
    value::{
        AccessorState, IteratorHelperSlots, NamespaceAliasMap, Property, layout::NamedStorage,
    },
};

use super::{GcId, GcIdentityMap, SnapshotEntry, VisitorAction, node::GcNode, pack_gc_id};

pub(crate) struct GcVisitor<'a> {
    pub(super) domain: &'a AtomDomain,
    pub(super) action: VisitorAction<'a>,
}

impl<'a> GcVisitor<'a> {
    #[inline]
    pub(crate) fn domain(&self) -> &'a AtomDomain {
        self.domain
    }

    #[inline]
    pub(crate) fn follows_weak_map_values(&self) -> bool {
        !matches!(self.action, VisitorAction::MarkStrong { .. })
    }

    #[inline]
    fn record_slotted(
        &mut self,
        slot: u32,
        set_slot: impl FnOnce(u32),
        raw_id: (u8, usize),
        make_node: impl FnOnce() -> GcNode,
    ) {
        let unvisited = crate::value::heap_rc::GC_SLOT_UNVISITED;
        match &mut self.action {
            VisitorAction::Discover { nodes, .. } => {
                if slot != unvisited {
                    nodes[slot as usize].in_degree += 1;
                } else {
                    let idx = u32::try_from(nodes.len()).expect("GC snapshot exceeds u32::MAX");
                    debug_assert!(idx != unvisited);
                    set_slot(idx);
                    nodes.push(SnapshotEntry {
                        identity: pack_gc_id(raw_id),
                        node: make_node(),
                        in_degree: 1,
                        trial_count: 0,
                        marked: false,
                    });
                }
            }
            VisitorAction::TrialDelete { nodes, .. } => {
                if slot != unvisited {
                    let idx = slot as usize;
                    debug_assert!(
                        nodes[idx].trial_count > 0,
                        "trial_count underflow on GC node kind {}",
                        raw_id.0
                    );
                    nodes[idx].trial_count = nodes[idx].trial_count.saturating_sub(1);
                }
            }
            VisitorAction::MarkStrong {
                nodes, mark_queue, ..
            } => {
                if slot != unvisited {
                    let idx = slot as usize;
                    if !nodes[idx].marked {
                        nodes[idx].marked = true;
                        mark_queue.push_back(idx);
                    }
                }
            }
        }
    }

    #[inline(always)]
    fn record_id(&mut self, raw_id: (u8, usize), make_node: impl FnOnce() -> GcNode) {
        let id = pack_gc_id(raw_id);
        if self.record_id_existing(id) {
            let node = make_node();
            self.insert_discovered_id(id, node);
        }
    }

    #[inline(never)]
    fn record_id_existing(&mut self, id: GcId) -> bool {
        match &mut self.action {
            VisitorAction::Discover {
                nodes, index_map, ..
            } => {
                if let Some(&idx) = index_map.get(&id) {
                    nodes[idx].in_degree += 1;
                    false
                } else {
                    true
                }
            }
            VisitorAction::TrialDelete { nodes, index_map } => {
                if let Some(&target_idx) = index_map.get(&id) {
                    debug_assert!(
                        nodes[target_idx].trial_count > 0,
                        "trial_count underflow on GC node kind {}",
                        (id >> 56) as u8
                    );
                    nodes[target_idx].trial_count = nodes[target_idx].trial_count.saturating_sub(1);
                }
                false
            }
            VisitorAction::MarkStrong {
                nodes,
                index_map,
                mark_queue,
            } => {
                if let Some(&target_idx) = index_map.get(&id)
                    && !nodes[target_idx].marked
                {
                    nodes[target_idx].marked = true;
                    mark_queue.push_back(target_idx);
                }
                false
            }
        }
    }

    #[inline(never)]
    fn insert_discovered_id(&mut self, id: GcId, node: GcNode) {
        if let VisitorAction::Discover {
            nodes, index_map, ..
        } = &mut self.action
        {
            let idx = nodes.len();
            index_map.insert(id, idx);
            nodes.push(SnapshotEntry {
                identity: id,
                node,
                in_degree: 1,
                trial_count: 0,
                marked: false,
            });
        }
    }

    #[inline]
    pub(crate) fn visit_value(&mut self, value: &Value) {
        if !value.is_heap_value() {
            return;
        }
        match value.view() {
            crate::ValueView::Object(v) => self.visit_object(v),
            crate::ValueView::Array(v) => self.visit_array(v),
            crate::ValueView::Function(v) => self.visit_function(v),
            crate::ValueView::Proxy(v) => self.visit_proxy(v),
            crate::ValueView::Map(v) => self.visit_map(v),
            crate::ValueView::Set(v) => self.visit_set(v),
            crate::ValueView::Number(_)
            | crate::ValueView::BigInt(_)
            | crate::ValueView::String(_)
            | crate::ValueView::Boolean(_)
            | crate::ValueView::Null
            | crate::ValueView::Undefined => {}
        }
    }

    #[cold]
    #[inline(never)]
    fn push_foreign_domain(&mut self, foreign: AtomDomain) {
        if let VisitorAction::Discover {
            foreign_domains, ..
        } = &mut self.action
            && !foreign.ptr_eq(self.domain)
            && foreign
                .runtime_group_if_live()
                .is_some_and(|group| group.live_services() == 0)
            && !foreign_domains.iter().any(|seen| seen.ptr_eq(&foreign))
        {
            foreign_domains.push(foreign);
        }
    }

    #[inline(always)]
    fn record_foreign_domain(&mut self, foreign: impl FnOnce() -> Option<AtomDomain>) {
        if matches!(self.action, VisitorAction::Discover { .. })
            && let Some(domain) = foreign()
        {
            self.push_foreign_domain(domain);
        }
    }

    #[inline]
    pub(crate) fn visit_object(&mut self, object: &ObjectRef) {
        if !object.is_in_domain(self.domain) {
            self.record_foreign_domain(|| object.atom_domain());
            return;
        }
        self.record_slotted(
            object.gc_slot(),
            |idx| object.set_gc_slot(idx),
            (1, object.address()),
            || GcNode::Object(object.clone()),
        );
    }

    #[inline]
    pub(crate) fn visit_array(&mut self, array: &ArrayRef) {
        if !array.is_in_domain(self.domain) {
            self.record_foreign_domain(|| array.atom_domain());
            return;
        }
        self.record_slotted(
            array.gc_slot(),
            |idx| array.set_gc_slot(idx),
            (2, array.address()),
            || GcNode::Array(array.clone()),
        );
    }

    #[inline]
    pub(crate) fn visit_function(&mut self, function: &Function) {
        if !function.is_in_domain(self.domain) {
            self.record_foreign_domain(|| function.atom_domain());
            return;
        }
        self.record_slotted(
            function.gc_slot(),
            |idx| function.set_gc_slot(idx),
            (3, function.address()),
            || GcNode::Function(function.clone()),
        );
    }

    #[inline]
    pub(crate) fn visit_proxy(&mut self, proxy: &ProxyRef) {
        if !proxy.is_in_domain(self.domain) {
            self.record_foreign_domain(|| proxy.atom_domain());
            return;
        }
        self.record_slotted(
            proxy.gc_slot(),
            |idx| proxy.set_gc_slot(idx),
            (4, proxy.address()),
            || GcNode::Proxy(proxy.clone()),
        );
    }

    #[inline]
    pub(crate) fn visit_map(&mut self, map: &MapRef) {
        if !map.is_in_domain(self.domain) {
            self.record_foreign_domain(|| map.atom_domain());
            return;
        }
        self.record_slotted(
            map.gc_slot(),
            |idx| map.set_gc_slot(idx),
            (5, map.address()),
            || GcNode::Map(map.clone()),
        );
    }

    #[inline]
    pub(crate) fn visit_set(&mut self, set: &SetRef) {
        if !set.is_in_domain(self.domain) {
            self.record_foreign_domain(|| set.atom_domain());
            return;
        }
        self.record_slotted(
            set.gc_slot(),
            |idx| set.set_gc_slot(idx),
            (6, set.address()),
            || GcNode::Set(set.clone()),
        );
    }

    #[inline]
    pub(crate) fn visit_prototype(&mut self, prototype: &Prototype) {
        match prototype {
            Prototype::Object(v) => self.visit_object(v),
            Prototype::Array(v) => self.visit_array(v.array_ref()),
            Prototype::Function(v) => self.visit_function(v),
            Prototype::Proxy(v) => self.visit_proxy(v),
            Prototype::Map(v) => self.visit_map(v),
            Prototype::Set(v) => self.visit_set(v),
        }
    }

    #[inline]
    pub(crate) fn visit_property(&mut self, property: &Property) {
        self.visit_value(&property.value);
        if let Some(acc) = property.shared_accessors_ref() {
            self.visit_accessor(acc);
        }
    }

    #[inline]
    pub(crate) fn visit_binding_cell(&mut self, cell: &BindingCell) {
        self.record_slotted(
            cell.gc_slot(),
            |idx| cell.set_gc_slot(idx),
            (7, cell.address()),
            || GcNode::BindingCell(cell.clone()),
        );
    }

    #[inline]
    pub(crate) fn visit_accessor(&mut self, accessor: &Rc<AccessorState>) {
        self.record_id((8, Rc::as_ptr(accessor) as usize), || {
            GcNode::Accessor(Rc::clone(accessor))
        });
    }

    #[inline]
    pub(crate) fn visit_named_storage(&mut self, storage: &Rc<NamedStorage>) {
        self.record_id((9, Rc::as_ptr(storage) as usize), || {
            GcNode::NamedStorage(Rc::clone(storage))
        });
    }

    #[inline]
    pub(crate) fn visit_shared_prototype(&mut self, prototype: &Rc<Prototype>) {
        self.record_id((10, Rc::as_ptr(prototype) as usize), || {
            GcNode::SharedPrototype(Rc::clone(prototype))
        });
    }

    #[inline]
    pub(crate) fn visit_scope_lease(&mut self, lease: &Rc<ScopeLease>) {
        self.record_id((11, Rc::as_ptr(lease) as usize), || {
            GcNode::ScopeLease(Rc::clone(lease))
        });
    }

    #[inline]
    pub(crate) fn visit_var_holder(&mut self, holder: &Rc<VarHolder>) {
        self.record_id((12, Rc::as_ptr(holder) as usize), || {
            GcNode::VarHolder(Rc::clone(holder))
        });
    }

    #[inline]
    pub(crate) fn visit_call_owner(&mut self, owner: &Rc<CallOwner>) {
        self.record_id((13, Rc::as_ptr(owner) as usize), || {
            GcNode::CallOwner(Rc::clone(owner))
        });
    }

    #[inline]
    pub(crate) fn visit_creation_context(&mut self, creation: &Rc<CreationContext>) {
        self.record_id((14, Rc::as_ptr(creation) as usize), || {
            GcNode::CreationContext(Rc::clone(creation))
        });
    }

    #[inline]
    pub(crate) fn visit_native_captures(&mut self, captures: &Rc<NativeCaptures>) {
        self.record_id((15, Rc::as_ptr(captures) as usize), || {
            GcNode::NativeCaptures(Rc::clone(captures))
        });
    }

    #[inline]
    pub(crate) fn visit_instance_elements(
        &mut self,
        elements: &Rc<Vec<InstanceElementInitializer>>,
    ) {
        if !elements.is_empty() {
            self.record_id((16, Rc::as_ptr(elements) as usize), || {
                GcNode::InstanceElements(Rc::clone(elements))
            });
        }
    }

    #[inline]
    pub(crate) fn visit_private_storage(&mut self, storage: &PrivateStorage) {
        self.record_id((17, storage.address()), || {
            GcNode::PrivateStorage(storage.clone())
        });
    }

    #[inline]
    pub(crate) fn visit_private_environment(&mut self, env: &PrivateEnvironment) {
        let bindings = env.bindings_rc();
        self.record_id((19, Rc::as_ptr(bindings) as usize), || {
            GcNode::PrivateEnvBindings(Rc::clone(bindings))
        });
        if let Some(outer) = env.outer_rc() {
            self.record_id((18, Rc::as_ptr(outer) as usize), || {
                GcNode::PrivateEnvOuter(Rc::clone(outer))
            });
        }
        if let Some(proto) = env.type_error_prototype() {
            self.visit_object(proto);
        }
    }

    #[inline]
    pub(crate) fn visit_private_state(&mut self, state: &PrivateState) {
        if let Some(storage) = &state.storage {
            self.visit_private_storage(storage);
        }
        if let Some(env) = &state.environment {
            self.visit_private_environment(env);
        }
    }

    #[inline]
    pub(crate) fn visit_iterator_helper(&mut self, helper: &Rc<IteratorHelperSlots>) {
        self.record_id((20, Rc::as_ptr(helper) as usize), || {
            GcNode::IteratorHelper(Rc::clone(helper))
        });
    }

    #[inline]
    pub(crate) fn visit_lazy_arguments(&mut self, lazy: &Rc<LazyArguments>) {
        self.record_id((21, Rc::as_ptr(lazy) as usize), || {
            GcNode::LazyArguments(Rc::clone(lazy))
        });
    }

    #[inline]
    pub(crate) fn visit_realm(&mut self, realm: &Realm) {
        if !realm.atoms().ptr_eq(self.domain) {
            self.record_foreign_domain(|| Some(realm.atoms().clone()));
            return;
        }
        self.record_id((22, Rc::as_ptr(realm) as usize), || {
            GcNode::Realm(Rc::clone(realm))
        });
    }

    #[inline]
    pub(crate) fn visit_dynamic_bindings(&mut self, bindings: &DynamicBindings) {
        self.record_id((23, bindings.address()), || {
            GcNode::DynamicBindings(bindings.clone())
        });
    }

    #[inline]
    pub(crate) fn visit_module_context(&mut self, module: &Rc<ModuleContext>) {
        self.record_id((24, Rc::as_ptr(module) as usize), || {
            GcNode::ModuleContext(Rc::clone(module))
        });
    }

    #[inline]
    pub(crate) fn visit_module_imports(&mut self, imports: &ModuleImports) {
        if !imports.is_empty() {
            self.record_id((25, Rc::as_ptr(imports) as usize), || {
                GcNode::ModuleImports(Rc::clone(imports))
            });
        }
    }

    #[inline]
    pub(crate) fn visit_module_host(&mut self, host: &ModuleHostRef) {
        self.record_id((26, Rc::as_ptr(host) as usize), || {
            GcNode::ModuleHost(Rc::clone(host))
        });
    }

    #[inline]
    pub(crate) fn visit_module_graph(&mut self, graph: &Rc<RefCell<ModuleGraph>>) {
        self.record_id((27, Rc::as_ptr(graph) as usize), || {
            GcNode::ModuleGraph(Rc::clone(graph))
        });
    }

    #[inline]
    pub(crate) fn visit_bytecode(&mut self, bytecode: &Rc<Bytecode>) {
        self.record_id((28, Rc::as_ptr(bytecode) as usize), || {
            GcNode::Bytecode(Rc::clone(bytecode))
        });
    }

    #[inline]
    pub(crate) fn visit_template_cache(&mut self, cache: &Rc<RefCell<Vec<CachedTemplate>>>) {
        self.record_id((29, Rc::as_ptr(cache) as usize), || {
            GcNode::TemplateCache(Rc::clone(cache))
        });
    }

    #[inline]
    pub(crate) fn visit_class_definition(&mut self, class: &Rc<ClassDefinition>) {
        self.record_id((30, Rc::as_ptr(class) as usize), || {
            GcNode::ClassDefinition(Rc::clone(class))
        });
    }

    #[inline]
    pub(crate) fn visit_ic_domain_guard(&mut self, guard: &IcDomainGuard) {
        self.record_id((31, guard.address()), || {
            GcNode::IcDomainGuard(guard.clone())
        });
    }

    #[inline]
    pub(crate) fn visit_array_from_async(&mut self, state: &Rc<RefCell<ArrayFromAsyncState>>) {
        self.record_id((32, Rc::as_ptr(state) as usize), || {
            GcNode::ArrayFromAsync(Rc::clone(state))
        });
    }

    #[inline]
    pub(crate) fn visit_module_namespace_aliases(&mut self, aliases: &Rc<NamespaceAliasMap>) {
        if !aliases.is_empty() {
            self.record_id((33, Rc::as_ptr(aliases) as usize), || {
                GcNode::ModuleNamespaceAliases(Rc::clone(aliases))
            });
        }
    }

    #[inline]
    pub(crate) fn visit_import_meta_slot(&mut self, slot: &ImportMetaSlot) {
        self.record_id((34, Rc::as_ptr(slot) as usize), || {
            GcNode::ImportMetaSlot(Rc::clone(slot))
        });
    }
}

pub(super) fn push_unique_seed(
    node: GcNode,
    nodes: &mut Vec<SnapshotEntry>,
    index_map: &mut GcIdentityMap<usize>,
) {
    let id = node.identity();
    if let Some(slot) = node.inline_gc_slot() {
        let unvisited = crate::value::heap_rc::GC_SLOT_UNVISITED;
        if slot != unvisited {
            debug_assert!(nodes.get(slot as usize).is_some_and(|e| e.identity == id));
            return;
        }
        let idx = u32::try_from(nodes.len()).expect("GC snapshot exceeds u32::MAX");
        debug_assert!(idx != unvisited);
        node.set_inline_gc_slot(idx);
        nodes.push(SnapshotEntry {
            identity: id,
            node,
            in_degree: 0,
            trial_count: 0,
            marked: false,
        });
        return;
    }
    if let std::collections::hash_map::Entry::Vacant(entry) = index_map.entry(id) {
        let idx = nodes.len();
        entry.insert(idx);
        nodes.push(SnapshotEntry {
            identity: id,
            node,
            in_degree: 0,
            trial_count: 0,
            marked: false,
        });
    }
}
