//! Function named authority. Lazy defaults publish into the same store before
//! any structural edit, preserving their original order without a side index.
use super::*;
use crate::value::layout::NamedStore;

impl Function {
    pub(crate) fn has_compat_caller(&self) -> bool {
        !self.is_strict
            && self.constructable
            && self.bound.is_none()
            && !self.is_generator
            && !self.is_async
    }
    pub(crate) fn virtual_named_probe_bytes(
        &self,
        key: &[u8],
    ) -> Option<crate::value::named::Virtual> {
        use crate::value::named::Virtual;
        if key == b"length" && self.auxiliary.implicit_length_property.get() {
            Some(Virtual::FunctionLength)
        } else if key == b"name" && self.auxiliary.implicit_name_property.get() {
            Some(Virtual::FunctionName)
        } else if key == b"prototype" && self.auxiliary.lazy_default_prototype.get() {
            Some(Virtual::FunctionPrototype)
        } else {
            None
        }
    }
    pub(crate) fn virtual_named_value(&self, hook: crate::value::named::Virtual) -> Option<Value> {
        use crate::value::named::Virtual;
        Some(match hook {
            Virtual::FunctionLength => Value::number(self.params.length() as f64),
            Virtual::FunctionName => Value::string(self.name_js_string_or_empty()),
            Virtual::FunctionPrototype => {
                self.ensure_default_prototype();
                self.own_property("prototype")?.value
            }
            Virtual::FunctionCaller => Value::undefined(),
            Virtual::FunctionArguments => Value::null(),
            _ => return None,
        })
    }
    pub(crate) fn named_shape_flavor(&self) -> u16 {
        0x100
            | u16::from(self.auxiliary.implicit_name_property.get())
            | (u16::from(self.auxiliary.implicit_length_property.get()) << 1)
            | (u16::from(self.auxiliary.lazy_default_prototype.get()) << 2)
            | (u16::from(
                !self.is_strict
                    && self.constructable
                    && self.bound.is_none()
                    && !self.is_generator
                    && !self.is_async,
            ) << 3)
    }
    pub(super) fn initialize_named(&self) {
        let Some(realm) = self.realm() else {
            return;
        };
        if let Some(seed) = realm.function_named_seed(self.named_shape_flavor()) {
            *self.named.borrow_mut() = seed;
            if self.native.is_none() {
                realm.atoms().gc().register_function(self);
            }
            return;
        }
        self.initialize_named_with_prototype(None);
    }

    /// Initial authority for an unpublished function, without mutation checks.
    pub(super) fn initialize_named_with_prototype(&self, prototype: Option<Prototype>) {
        let domain = self.property_domain();
        *self.named.borrow_mut() =
            crate::value::layout::NamedStorage::new(domain, prototype, self.named_shape_flavor());
        if self.native.is_none() {
            domain.gc().register_function(self);
        }
    }
    fn refresh_named_flavor(&self) {
        self.named
            .borrow_mut()
            .set_flavor(self.named_shape_flavor());
    }
    pub(crate) fn named_version(&self) -> Option<crate::value::layout::LayoutVersion> {
        self.named.borrow().version()
    }
    pub(crate) fn first_prototype_data(
        &self,
        v: &crate::value::layout::LayoutVersion,
        slot: u32,
    ) -> Option<Value> {
        self.named.borrow().first_prototype_data(v, slot)
    }
    pub(crate) fn named_matches(&self, v: &crate::value::layout::LayoutVersion) -> bool {
        self.named.borrow().matches(v)
    }
    pub(crate) fn chain_dependency(&self) -> Option<crate::value::layout::StructuralDependency> {
        self.named.borrow().chain_dependency()
    }

    #[inline(always)]
    pub(crate) fn with_named<R>(&self, read: impl FnOnce(Option<&NamedStore>) -> R) -> R {
        let named = self.named.borrow();
        read(named.store())
    }

    /// Direct monomorphic own-data slot load guarded by `LayoutVersion`
    /// (covering both shared and dictionary function stores). Releases the
    /// `RefCell` borrow before dropping any overwritten value in `dst`.
    #[inline(always)]
    pub(crate) fn load_own_version_slot_into(
        &self,
        expected: &crate::value::layout::LayoutVersion,
        slot: usize,
        dst: &mut Value,
    ) -> bool {
        let named = self.named.borrow();
        let Some(store) = named.store() else {
            return false;
        };
        if !store.matches_own_version(expected) {
            return false;
        }
        let Some(value) = store.slot_value(slot) else {
            return false;
        };
        let cloned = crate::bytecode::frame_bank::clone_value_fast(value);
        drop(named);
        crate::bytecode::frame_bank::store_slot(dst, cloned);
        true
    }

    pub(crate) fn with_named_mut<R>(&self, edit: impl FnOnce(&mut NamedStore) -> R) -> R {
        let mut named = self.named.borrow_mut();
        let register_native = self.native.is_some()
            && matches!(*named, crate::value::layout::NamedStorage::Empty { .. });
        let result = edit(named.store_mut());
        drop(named);
        if register_native && let Some(realm) = self.realm() {
            realm.atoms().gc().register_function(self);
        }
        result
    }

    fn materialize_default_data_properties(&self) {
        let length = self.auxiliary.implicit_length_property.replace(false);
        let name = self.auxiliary.implicit_name_property.replace(false);
        let prototype = self.auxiliary.lazy_default_prototype.get();
        if !length && !name && !prototype {
            return;
        }
        let flavor = self.named_shape_flavor();
        if length && name {
            let length_value = Value::number(self.params.length() as f64);
            let name_value = Value::string(self.name_js_string_or_empty());
            if self.named.borrow_mut().materialize_function_defaults(
                flavor,
                length_value,
                name_value,
                prototype,
            ) {
                if self.native.is_some()
                    && let Some(realm) = self.realm()
                {
                    realm.atoms().gc().register_function(self);
                }
                return;
            }
        }
        self.refresh_named_flavor();
        self.with_named_mut(|store| {
            if length {
                store.insert_text("length", self.default_length_property());
            }
            if name {
                store.insert_text("name", self.default_name_property());
            }
            // Reserve the original slot, without creating the prototype object.
            // The hook replaces this value before any observable read of it.
            if prototype && store.get_text("prototype").is_none() {
                store.insert_text(
                    "prototype",
                    Property::data(Value::undefined(), false, true, false),
                );
            }
        });
    }

    fn ensure_default_prototype(&self) {
        if !self.auxiliary.lazy_default_prototype.get() {
            return;
        }
        self.materialize_default_data_properties();
        self.auxiliary.lazy_default_prototype.set(false);
        self.refresh_named_flavor();
        let prototype = ObjectRef::with_prototype(
            HashMap::new(),
            self.creation
                .as_ref()
                .and_then(|creation| creation.realm.object_prototype()),
            self.property_domain(),
        );
        prototype.define_non_enumerable("constructor".to_owned(), Value::function(self.clone()));
        self.with_named_mut(|store| {
            store.insert_text(
                "prototype",
                Property::data(Value::object(prototype), false, true, false),
            );
        });
    }

    pub(crate) fn is_extensible(&self) -> bool {
        self.auxiliary.extensible.get()
    }
    pub(crate) fn ptr_eq(&self, other: &Self) -> bool {
        crate::value::heap_rc::HeapRc::ptr_eq(&self.0, &other.0)
    }
    pub(crate) fn address(&self) -> usize {
        crate::value::heap_rc::HeapRc::as_ptr(&self.0) as usize
    }

    #[inline(always)]
    pub(crate) fn gc_slot(&self) -> u32 {
        crate::value::heap_rc::HeapRc::gc_slot(&self.0)
    }

    #[inline(always)]
    pub(crate) fn set_gc_slot(&self, slot: u32) {
        crate::value::heap_rc::HeapRc::set_gc_slot(&self.0, slot);
    }

    pub(crate) fn prevent_extensions(&self) {
        self.ensure_default_prototype();
        self.auxiliary.extensible.set(false);
    }
    pub(crate) fn seal(&self) {
        self.materialize_default_data_properties();
        self.ensure_default_prototype();
        self.prevent_extensions();
        self.auxiliary.sealed.set(true);
        self.with_named_mut(|store| store.transform_descriptors(false));
    }
    pub(crate) fn is_sealed(&self) -> bool {
        self.ensure_default_prototype();
        !self.is_extensible()
            && self.auxiliary.sealed.get()
            && self
                .with_named(|store| store.is_none_or(|s| s.descriptors().all(|p| !p.configurable)))
    }
    pub(crate) fn freeze(&self) {
        self.seal();
        self.auxiliary.frozen.set(true);
        self.with_named_mut(|store| store.transform_descriptors(true));
    }
    pub(crate) fn is_frozen(&self) -> bool {
        self.ensure_default_prototype();
        !self.is_extensible()
            && self.auxiliary.frozen.get()
            && self.with_named(|store| {
                store.is_none_or(|s| s.descriptors().all(|p| !p.configurable && !p.writable))
            })
    }

    pub(crate) fn set_js_property(&self, key: &crate::JsString, value: Value) {
        if let Some(mut property) = self.own_property_js(key) {
            if property.writable {
                property.value = value;
                self.define_js_property(key, property);
            }
        } else if self.is_extensible() {
            self.define_js_property(key, Property::enumerable(value));
        }
    }
    pub(crate) fn define_property(&self, key: String, property: Property) {
        self.define_property_str(&key, property);
    }
    pub(crate) fn define_property_str(&self, key: &str, property: Property) {
        self.prepare_prototype_slot_edit(key == "prototype");
        self.with_named_mut(|store| {
            store.insert_text(key, property);
        });
    }
    pub(crate) fn define_js_property(&self, key: &crate::JsString, property: Property) {
        self.prepare_prototype_slot_edit(key.eq_str("prototype"));
        self.with_named_mut(|store| {
            store.insert_js_string(key, property);
        });
    }
    /// Installs a batch of built-in properties onto this function in one shared
    /// `Layout` build, preserving `["length", "name", ...]` ordering and
    /// lazy-prototype invariants.
    pub(crate) fn define_builtin_properties(&self, entries: Vec<(&str, Property)>) {
        if entries.is_empty() {
            return;
        }
        let edits_prototype = entries.iter().any(|(key, _)| *key == "prototype");
        self.prepare_prototype_slot_edit(edits_prototype);
        self.with_named_mut(|store| {
            let domain = store.domain().clone();
            let leased: Vec<_> = entries
                .into_iter()
                .map(|(key, prop)| {
                    let lease = domain.find(key).unwrap_or_else(|| domain.intern(key));
                    (lease, prop)
                })
                .collect();
            store.define_batch_properties(leased);
        });
    }
    fn prepare_prototype_slot_edit(&self, edits_prototype: bool) {
        let clearing_lazy_proto =
            edits_prototype && self.auxiliary.lazy_default_prototype.replace(false);
        let needs_defaults = self.auxiliary.implicit_length_property.get()
            || self.auxiliary.implicit_name_property.get()
            || self.auxiliary.lazy_default_prototype.get();
        if needs_defaults {
            self.materialize_default_data_properties();
        } else if clearing_lazy_proto {
            self.refresh_named_flavor();
        }
    }
    pub(crate) fn own_index_property(&self, index: u32) -> Option<Property> {
        let mut buf = [0_u8; 16];
        let key = crate::PropertyKey::format_u32_stack(index, &mut buf);
        self.with_named(|s| s.and_then(|s| s.get_text(key)))
    }
    pub(crate) fn own_property(&self, key: &str) -> Option<Property> {
        if key == "length" && self.auxiliary.implicit_length_property.get() {
            return Some(self.default_length_property());
        }
        if key == "name" && self.auxiliary.implicit_name_property.get() {
            return Some(self.default_name_property());
        }
        if key == "prototype" {
            self.ensure_default_prototype();
        }
        self.with_named(|s| s.and_then(|s| s.get_text(key)))
    }
    pub(crate) fn own_property_js(&self, key: &crate::JsString) -> Option<Property> {
        if key.eq_str("length") && self.auxiliary.implicit_length_property.get() {
            return Some(self.default_length_property());
        }
        if key.eq_str("name") && self.auxiliary.implicit_name_property.get() {
            return Some(self.default_name_property());
        }
        if key.eq_str("prototype") {
            self.ensure_default_prototype();
        }
        self.with_named(|s| s.and_then(|s| s.get_js_string(key)))
    }
    pub(crate) fn own_property_keys(&self) -> Vec<crate::JsString> {
        self.ordered_property_names(|p| p.enumerable)
    }
    pub(crate) fn own_property_names(&self) -> Vec<crate::JsString> {
        self.ordered_property_names(|_| true)
    }
    fn ordered_property_names(&self, include: impl Fn(&Property) -> bool) -> Vec<crate::JsString> {
        self.materialize_default_data_properties();
        self.ensure_default_prototype();
        self.with_named(|s| {
            s.map_or_else(Vec::new, |s| {
                s.keys()
                    .into_iter()
                    .filter(|k| {
                        k.symbol().is_none()
                            && include(&s.get(k).expect("own domain").expect("own key"))
                    })
                    .map(|k| k.js_string().clone())
                    .collect()
            })
        })
    }
    #[cfg(test)]
    pub(crate) fn delete_own_property(&self, key: &str) -> bool {
        if self.own_property(key).is_some_and(|p| !p.configurable) {
            return false;
        }
        self.remove_own_property_unchecked(key);
        true
    }
    pub(crate) fn delete_own_js_property(&self, key: &crate::JsString) -> bool {
        if self.own_property_js(key).is_some_and(|p| !p.configurable) {
            return false;
        }
        self.remove_own_js_property_unchecked(key);
        true
    }
    #[cfg(test)]
    pub(crate) fn remove_own_property_unchecked(&self, key: &str) {
        self.prepare_prototype_slot_edit(key == "prototype");
        self.with_named_mut(|s| {
            if let Some(key) = s.domain().find(key) {
                s.remove(&key).expect("own domain");
            }
        });
    }
    pub(crate) fn remove_own_js_property_unchecked(&self, key: &crate::JsString) {
        self.prepare_prototype_slot_edit(key.eq_str("prototype"));
        self.with_named_mut(|s| {
            if let Some(key) = key.property_key_lease(s.domain()) {
                s.remove(&key).expect("own domain");
            }
        });
    }
    pub(crate) fn define_symbol_property(&self, symbol: ObjectRef, property: Property) {
        self.materialize_default_data_properties();
        self.with_named_mut(|s| {
            let key = s.domain().intern_symbol(&symbol);
            s.define(&key, property).expect("own domain");
        });
    }
    pub(crate) fn has_own_symbol_property(&self, symbol: &ObjectRef) -> bool {
        self.own_symbol_property(symbol).is_some()
    }
    /// Zero-clone check for `eval_instanceof_without_env`: verifies this
    /// function's direct `[[Prototype]]` is `realm`'s `%Function.prototype%`
    /// and it defines no own `[Symbol.hasInstance]` property.
    #[inline]
    pub(crate) fn has_default_proto_and_no_has_instance(
        &self,
        realm: &crate::context::RealmState,
    ) -> bool {
        let named = self.named.borrow();
        match &*named {
            crate::value::layout::NamedStorage::Empty {
                prototype: Some(proto),
                ..
            } => {
                crate::symbol::realm_has_instance_symbol_ref(realm).is_some()
                    && realm.function_prototype_matches_ptr(proto)
            }
            crate::value::layout::NamedStorage::Full(store) => {
                if !store
                    .prototype_ref()
                    .is_some_and(|proto| realm.function_prototype_matches_ptr(proto))
                {
                    return false;
                }
                let Some(sym) = crate::symbol::realm_has_instance_symbol_ref(realm) else {
                    return false;
                };
                store.domain().find_symbol(sym).is_none_or(|key| {
                    matches!(store.probe_slot(&key), crate::value::named::Probe::Missing)
                })
            }
            _ => false,
        }
    }
    pub(crate) fn own_symbol_property(&self, symbol: &ObjectRef) -> Option<Property> {
        self.with_named(|s| {
            let s = s?;
            let key = s.domain().find_symbol(symbol)?;
            s.get(&key).expect("own domain")
        })
    }
    pub(crate) fn delete_own_symbol_property(&self, symbol: &ObjectRef) -> bool {
        if self
            .own_symbol_property(symbol)
            .is_some_and(|p| !p.configurable)
        {
            return false;
        }
        self.with_named_mut(|s| {
            if let Some(key) = s.domain().find_symbol(symbol) {
                s.remove(&key).expect("own domain");
            }
        });
        true
    }
    pub(crate) fn own_property_symbols(&self) -> Vec<ObjectRef> {
        self.with_named(|s| {
            s.map_or_else(Vec::new, |s| {
                s.keys()
                    .into_iter()
                    .filter_map(|k| k.symbol().cloned())
                    .collect()
            })
        })
    }
}

impl Function {}
