//! One exclusive key lookup for ordinary data writes and dynamic additions.
//! No storage borrow crosses a callback; prototype exceptions decline before effects.
use super::*;
use crate::property::atom::KeyLease;

/// Outcome and cache metadata from the same exclusive lookup. No miss proof
/// survives this operation or crosses an observable callback.
pub(crate) struct OrdinaryDataWrite {
    pub(crate) result: OwnDataPropertyWrite,
    pub(crate) cache_slot: Option<usize>,
    pub(crate) created: bool,
}
impl ObjectRef {
    pub(crate) fn write_or_create_data_key(
        &self,
        key: &KeyLease,
        value: &Value,
        chain_proven: bool,
    ) -> OrdinaryDataWrite {
        self.write_or_create_data_key_impl(key, value, chain_proven, false, true)
    }
    pub(crate) fn write_or_create_computed_data_key(
        &self,
        key: &KeyLease,
        value: &Value,
    ) -> OrdinaryDataWrite {
        self.write_or_create_data_key_impl(key, value, false, true, true)
    }
    /// `write_or_create_computed_data_key` that declines, before any effect,
    /// a write that would create an own array-index property. Overwriting an
    /// existing one is still a plain write: only creation changes what
    /// `has_own_index_property` reports to a reader of this object's
    /// prototype-chain facts.
    pub(crate) fn write_or_create_computed_data_key_without_index_creation(
        &self,
        key: &KeyLease,
        value: &Value,
    ) -> OrdinaryDataWrite {
        self.write_or_create_data_key_impl(key, value, false, true, false)
    }
    fn write_or_create_data_key_impl(
        &self,
        key: &KeyLease,
        value: &Value,
        chain_proven: bool,
        dynamic: bool,
        create_index: bool,
    ) -> OrdinaryDataWrite {
        let decline = || OrdinaryDataWrite {
            result: OwnDataPropertyWrite::NeedsSlowPath,
            cache_slot: None,
            created: false,
        };
        if self.is_symbol_primitive()
            || self.is_typed_array_exotic()
            || self.is_module_namespace_exotic()
            || self.is_array_prototype_exotic()
            || self.is_global_object_flagged()
        {
            return decline();
        }
        if self.0.flag(super::flags::STRING_INDICES)
            && self.virtual_index_property_js(key.js_string()).is_some()
        {
            return OrdinaryDataWrite {
                result: OwnDataPropertyWrite::ReadOnly,
                ..decline()
            };
        }
        let mut store = self.0.properties.borrow_mut();
        let normalized;
        let key = if key.belongs_to(store.domain()) {
            key
        } else {
            normalized = store.domain().intern_js_string(key.js_string());
            &normalized
        };
        let append_slot = store.len();
        let lookup = store.lookup(key).expect("normalized receiver key");
        let lookup = match lookup.write_existing(value) {
            Ok((result, slot)) => {
                if matches!(result, OwnDataPropertyWrite::Written) {
                    self.maybe_register_gc_value_in(value, store.domain());
                }
                return OrdinaryDataWrite {
                    cache_slot: matches!(result, OwnDataPropertyWrite::Written).then_some(slot),
                    result,
                    created: false,
                };
            }
            Err(lookup) => lookup,
        };
        if !create_index && key.array_index().is_some() {
            return decline();
        }
        if !chain_proven {
            let mut current = lookup.prototype();
            loop {
                match current {
                    None => break,
                    Some(Prototype::Object(parent)) => {
                        if parent.is_symbol_primitive()
                            || parent.blocks_inline_object_props()
                            || parent.is_module_namespace_exotic()
                            || parent.is_array_prototype_exotic()
                        {
                            return decline();
                        }
                        if let Some(p) = parent.own_property_js(key.js_string()) {
                            if p.is_accessor() || !p.writable {
                                return decline();
                            }
                            break;
                        }
                        current = parent.prototype_slot();
                    }
                    Some(_) => return decline(),
                }
            }
        }
        if !self.is_extensible() {
            return OrdinaryDataWrite {
                result: OwnDataPropertyWrite::ReadOnly,
                ..decline()
            };
        }
        let created = true;
        let slot = append_slot;
        if dynamic {
            lookup.define_dynamic(Property::enumerable(value.clone()));
        } else {
            lookup.define(Property::enumerable(value.clone()));
        }
        if created && key.array_index().is_some() {
            self.0
                .index_property_count
                .set(self.0.index_property_count.get() + 1);
        }
        self.maybe_register_gc_value_in(value, store.domain());
        drop(store);

        OrdinaryDataWrite {
            result: OwnDataPropertyWrite::Written,
            cache_slot: Some(slot),
            created,
        }
    }
}

impl ObjectRef {
    pub(crate) fn note_cached_append(&self, index: bool) {
        if index {
            self.0
                .index_property_count
                .set(self.0.index_property_count.get() + 1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dynamic_new_branches_use_private_maps_but_repeated_and_static_paths_share() {
        let domain = crate::property::atom::AtomDomain::new();
        let _owner = super::super::super::layout::PropertyOwner::new(domain.clone());
        let min_len = super::super::super::layout::DYNAMIC_DICTIONARY_MIN_LEN;
        let prefix_keys: Vec<_> = (0..min_len)
            .map(|i| domain.intern(&format!("p{i}")))
            .collect();
        let make_prefix = || {
            let object = ObjectRef::new(HashMap::new(), &domain);
            for key in &prefix_keys {
                object.write_or_create_data_key(key, &Value::null(), false);
            }
            object
        };

        // 1. High append misses on the empty root still keep small dynamic
        //    objects on shared shapes (no root dictionary collapse).
        let mut root_live = Vec::new();
        for i in 0..12 {
            let object = ObjectRef::new(HashMap::new(), &domain);
            object.set(format!("r{i}"), Value::null());
            root_live.push(object);
        }
        let k1 = domain.intern("dyn_a");
        let k2 = domain.intern("dyn_b");
        let mut shared_ids = Vec::new();
        for _ in 0..100 {
            let object = ObjectRef::new(HashMap::new(), &domain);
            object.write_or_create_computed_data_key(&k1, &Value::number(1.0));
            object.write_or_create_computed_data_key(&k2, &Value::number(2.0));
            assert!(!object.with_named(|store| store.is_dictionary()));
            shared_ids.push(object.with_named(|store| store.layout_id()));
        }
        assert!(shared_ids.windows(2).all(|w| w[0] == w[1]));

        // 2. Past DYNAMIC_DICTIONARY_MIN_LEN, >8 append misses on that wider
        //    layout routes uncached computed branches to private dictionaries,
        //    while repeated and static paths continue to share.
        let mut live = Vec::new();
        for i in 0..9 {
            let object = make_prefix();
            object.set(format!("k{i}"), Value::null());
            live.push(object);
        }
        let object = make_prefix();
        let key = domain.intern("new");
        assert!(matches!(
            object
                .write_or_create_computed_data_key(&key, &Value::number(1.0))
                .result,
            OwnDataPropertyWrite::Written
        ));
        assert!(object.with_named(|store| store.is_dictionary()));
        let other = domain.intern("0");
        object.write_or_create_computed_data_key(&other, &Value::null());
        object.write_or_create_computed_data_key(&key, &Value::number(2.0));
        assert_eq!(object.own_property_names()[0], "0");
        assert_eq!(object.get("new"), Some(Value::number(2.0)));

        let repeated = make_prefix();
        let key = domain.intern("k0");
        repeated.write_or_create_computed_data_key(&key, &Value::null());
        assert!(!repeated.with_named(|store| store.is_dictionary()));

        let named = make_prefix();
        named.write_or_create_data_key(&domain.intern("stable"), &Value::null(), false);
        assert!(!named.with_named(|store| store.is_dictionary()));
    }
    #[test]
    fn index_creation_can_be_declined_before_effects() {
        let domain = crate::property::atom::AtomDomain::new();
        let object = ObjectRef::new(HashMap::new(), &domain);
        let index = domain.intern("3");
        let write = |key: &KeyLease, value: f64| {
            object
                .write_or_create_computed_data_key_without_index_creation(
                    key,
                    &Value::number(value),
                )
                .result
        };
        assert!(matches!(
            write(&index, 1.0),
            OwnDataPropertyWrite::NeedsSlowPath
        ));
        assert!(!object.has_own_index_property());
        assert_eq!(object.get("3"), None);
        // A non-index key that looks numeric is an ordinary name.
        let name = domain.intern("4294967295");
        assert!(matches!(write(&name, 2.0), OwnDataPropertyWrite::Written));
        assert!(!object.has_own_index_property());
        // An existing index property is overwritten in place.
        object.write_or_create_computed_data_key(&index, &Value::null());
        assert!(matches!(write(&index, 3.0), OwnDataPropertyWrite::Written));
        assert_eq!(object.get("3"), Some(Value::number(3.0)));
    }
    #[test]
    fn computed_write_declines_accessors_and_inherited_readonly_before_effects() {
        let domain = crate::property::atom::AtomDomain::new();
        let parent = ObjectRef::new(HashMap::new(), &domain);
        parent.define_property("x".into(), Property::data(Value::null(), true, false, true));
        let object = ObjectRef::with_prototype(HashMap::new(), Some(parent), &domain);
        let key = domain.intern("x");
        assert!(matches!(
            object
                .write_or_create_computed_data_key(&key, &Value::null())
                .result,
            OwnDataPropertyWrite::NeedsSlowPath
        ));
        assert!(!object.has_own_property("x"));
        object.define_property(
            "x".into(),
            Property::accessor(Some(Value::undefined()), None, true, true),
        );
        assert!(matches!(
            object
                .write_or_create_computed_data_key(&key, &Value::null())
                .result,
            OwnDataPropertyWrite::NeedsSlowPath
        ));
        assert!(object.own_property("x").unwrap().is_accessor());
    }
}
