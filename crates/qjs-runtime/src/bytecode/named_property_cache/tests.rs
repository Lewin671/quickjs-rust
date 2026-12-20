//! Structural proof tests inspect hits as well as observable JavaScript results.
use super::*;
use crate::property::atom::AtomDomain;
use crate::{Function, NativeFunction, Property};
use std::collections::HashMap;

pub(super) fn object(domain: &AtomDomain, name: &str, value: f64) -> ObjectRef {
    let object = ObjectRef::new(HashMap::new(), domain);
    object.set(name.into(), Value::number(value));
    object
}
#[test]
fn mono_hit_shares_layout_loads_live_values_and_does_not_pin_keys_or_receivers() {
    let domain = AtomDomain::limited_for_test(1);
    let owner = crate::value::layout::PropertyOwner::new(domain.clone());
    let a = object(&domain, "old", 1.0);
    let b = object(&domain, "old", 2.0);
    let id = domain.find("old").unwrap().id();
    let cache = NamedPropertyCache::default();
    cache.update(&a, "old", &Value::null());
    assert_eq!(cache.get(&b), Some(Value::number(2.0)));
    b.set("old".into(), Value::number(3.0));
    assert_eq!(cache.get(&b), Some(Value::number(3.0)));
    let weak = a.downgrade();
    drop(a);
    drop(b);
    drop(owner);
    assert!(weak.upgrade().is_none());
    let new = domain.try_intern("new").unwrap();
    assert_eq!(new.id(), id);
    let c = object(&domain, "new", 4.0);
    assert!(
        cache.get(&c).is_none(),
        "recycled key ID must not validate the expired layout"
    );
}
#[test]
fn site_promotes_to_four_ways_then_stays_megamorphic() {
    let domain = AtomDomain::new();
    let cache = NamedPropertyCache::default();
    let mut objects = Vec::new();
    for index in 0..5 {
        let o = object(&domain, "x", index as f64);
        for extra in 0..index {
            o.set(format!("extra{extra}"), Value::null());
        }
        cache.update(&o, "x", &Value::null());
        objects.push(o);
        if index < 4 {
            for o in &objects {
                assert!(cache.get(o).is_some());
            }
        }
    }
    assert!(matches!(cache.0.state.borrow().entries, Entries::Mega));
    cache.update(&objects[0], "x", &Value::null());
    assert!(cache.get(&objects[0]).is_none());
}
#[test]
fn inherited_guards_first_edge_and_all_chain_nodes_and_value_writes() {
    let domain = AtomDomain::new();
    let _owner = crate::value::layout::PropertyOwner::new(domain.clone());
    let holder = object(&domain, "x", 1.0);
    let middle = ObjectRef::with_prototype(HashMap::new(), Some(holder.clone()), &domain);
    let receiver = ObjectRef::with_prototype(HashMap::new(), Some(middle.clone()), &domain);
    let other = ObjectRef::with_prototype(HashMap::new(), Some(holder.clone()), &domain);
    assert_ne!(
        receiver.layout_revision(),
        other.layout_revision(),
        "prototype identity belongs to the layout"
    );
    let cache = NamedPropertyCache::default();
    assert_eq!(cache.read_object(&receiver, "x"), Some(Value::number(1.0)));
    assert!(
        cache.get(&other).is_none(),
        "equal layouts do not prove equal first edges"
    );
    holder.set("x".into(), Value::number(9.0));
    assert!(cache.get(&receiver).is_none());
    assert_eq!(cache.read_object(&receiver, "x"), Some(Value::number(9.0)));
    middle.set("x".into(), Value::number(2.0));
    assert!(cache.get(&receiver).is_none());
    assert_eq!(cache.read_object(&receiver, "x"), Some(Value::number(2.0)));
    middle.delete_own_property("x");
    assert!(cache.get(&receiver).is_none());
    assert_eq!(cache.read_object(&receiver, "x"), Some(Value::number(9.0)));
    middle.set_prototype(None).unwrap();
    assert!(cache.get(&receiver).is_none());
}
#[test]
fn dictionary_reconfiguration_and_epoch_rollover_retire_slots_before_reuse() {
    let domain = AtomDomain::new();
    let o = object(&domain, "x", 1.0);
    for i in 0..130 {
        o.set(format!("p{i}"), Value::null());
    }
    let cache = NamedPropertyCache::default();
    cache.update(&o, "x", &Value::null());
    o.test_set_layout_epoch(u64::MAX);
    o.delete_own_property("x");
    o.set("other".into(), Value::number(4.0));
    assert!(cache.get(&o).is_none());
    o.set("x".into(), Value::number(5.0));
    cache.update(&o, "x", &Value::null());
    o.define_property(
        "x".into(),
        Property::data(Value::number(6.0), true, false, true),
    );
    assert!(cache.get(&o).is_none());
    cache.update(&o, "x", &Value::null());
    assert!(matches!(
        cache.write(&o, "x", &Value::null()),
        Some(OwnDataPropertyWrite::ReadOnly)
    ));
}
#[test]
fn array_and_function_own_named_slots_use_the_same_cache_and_lazy_hooks() {
    let domain = AtomDomain::new();
    let array = crate::ArrayRef::new_in_domain(&domain, vec![]);
    array.set_property("x".into(), Value::number(1.0));
    let value = Value::array(array.clone());
    let cache = NamedPropertyCache::default();
    let key = domain.intern("x");
    assert_eq!(
        cache.read_value(&value, &key, None),
        Some(Value::number(1.0))
    );
    array.set_property("x".into(), Value::number(2.0));
    assert_eq!(cache.get_value(&value, None), Some(Value::number(2.0)));
    assert!(matches!(
        cache.write_value(&value, &Value::number(3.0)),
        Some(OwnDataPropertyWrite::Written)
    ));
    let f = Function::new_native_in_domain(Some("f"), 1, NativeFunction::MathAbs, false, &domain);
    let fvalue = Value::function(f.clone());
    let names = NamedPropertyCache::default();
    assert_eq!(
        names.read_value(&fvalue, &domain.intern("name"), None),
        Some(Value::string("f".into()))
    );
    f.define_property(
        "name".into(),
        Property::data(Value::string("g".into()), false, false, true),
    );
    assert_eq!(
        names.read_value(&fvalue, &domain.intern("name"), None),
        Some(Value::string("g".into()))
    );
    assert_eq!(f.own_property_names(), ["length", "name"]);
}
#[test]
fn accessors_are_never_admitted_and_inherited_entries_never_write_holder() {
    let domain = AtomDomain::new();
    let holder = object(&domain, "x", 1.0);
    let receiver = ObjectRef::with_prototype(HashMap::new(), Some(holder.clone()), &domain);
    let cache = NamedPropertyCache::default();
    cache.read_object(&receiver, "x");
    assert!(cache.write(&receiver, "x", &Value::null()).is_none());
    holder.define_property("x".into(), Property::accessor(None, None, true, true));
    assert!(cache.get(&receiver).is_none());
    assert!(cache.read_object(&receiver, "x").is_none());
    cache.clear();
}

#[cfg(feature = "perf-counters")]
#[test]
fn own_hit_has_no_id_probe_text_hash_or_descriptor_path() {
    let domain = AtomDomain::new();
    let o = object(&domain, "x", 1.0);
    let cache = NamedPropertyCache::default();
    cache.update(&o, "x", &Value::null());
    // Verification intentionally resolves the key and semantic result again.
    #[cfg(debug_assertions)]
    let cache = modified_first(&cache, |e| e.flags &= !VERIFY);
    crate::diagnostics::reset_counters();
    assert_eq!(cache.get(&o), Some(Value::number(1.0)));
    let c = crate::diagnostics::counters().unwrap();
    assert_eq!(c.ic_object_hits, 1);
    assert_eq!(c.ic_object_probes, 0);
    assert_eq!(c.property_text_probes, 0);
    assert_eq!(c.property_id_probes, 0);
}

#[test]
fn namespace_live_binding_hooks_cannot_borrow_an_ordinary_shape_entry() {
    let domain = AtomDomain::new();
    let ordinary = object(&domain, "x", 1.0);
    let namespace = object(&domain, "x", 2.0);
    namespace.mark_module_namespace_exotic();
    let cache = NamedPropertyCache::default();
    cache.update(&ordinary, "x", &Value::null());
    assert!(cache.get(&namespace).is_none());
    assert!(cache.read_object(&namespace, "x").is_none());
    assert!(cache.write(&namespace, "x", &Value::null()).is_none());
}

#[test]
fn ic_entry_and_site_sizes_are_explicit() {
    assert_eq!(std::mem::size_of::<Entry>(), 32);
    assert_eq!(std::mem::size_of::<NamedPropertyCache>(), 8);
    eprintln!(
        "S2 sizes: entry={} site-state={} site-handle={}",
        std::mem::size_of::<Entry>(),
        std::mem::size_of::<State>(),
        std::mem::size_of::<NamedPropertyCache>()
    );
}

#[test]
fn absent_text_reads_never_create_key_records() {
    let domain = AtomDomain::new();
    let object = ObjectRef::new(HashMap::new(), &domain);
    let cache = NamedPropertyCache::default();
    for _ in 0..10_000 {
        assert_eq!(
            cache.read_object(&object, "neverInstalled"),
            Some(Value::undefined())
        );
    }
    assert!(domain.find("neverInstalled").is_none());
}

#[test]
fn ordinary_root_churn_preserves_uncapped_shared_prototype_generation() {
    let domain = AtomDomain::new();
    let holder = object(&domain, "m", 7.0);
    let middle = ObjectRef::with_prototype(HashMap::new(), Some(holder.clone()), &domain);
    let receiver = ObjectRef::with_prototype(HashMap::new(), Some(middle.clone()), &domain);
    let sites: Vec<_> = (0..600).map(|_| NamedPropertyCache::default()).collect();
    for site in &sites {
        assert_eq!(site.read_object(&receiver, "m"), Some(Value::number(7.0)));
    }
    for i in 0..1000 {
        let ordinary = ObjectRef::with_prototype(HashMap::new(), Some(middle.clone()), &domain);
        ordinary.set("v".into(), Value::number(i as f64));
    }
    for site in &sites {
        assert_eq!(site.get(&receiver), Some(Value::number(7.0)));
    }
    holder.set("m".into(), Value::number(8.0));
    assert!(sites[0].get(&receiver).is_none());
    assert_eq!(
        sites[0].read_object(&receiver, "m"),
        Some(Value::number(8.0))
    );
    holder.set("new".into(), Value::null());
    assert!(sites.iter().all(|s| s.get(&receiver).is_none()));
}

#[test]
fn absent_and_accessor_entries_cache_pure_outcomes_and_invalidate_on_shadowing() {
    let domain = AtomDomain::new();
    let holder = ObjectRef::new(HashMap::new(), &domain);
    let receiver = ObjectRef::with_prototype(HashMap::new(), Some(holder.clone()), &domain);
    let cache = NamedPropertyCache::default();
    cache.read_object(&receiver, "absent");
    assert_eq!(cache.get(&receiver), Some(Value::undefined()));
    holder.define_property("absent".into(), Property::accessor(None, None, true, true));
    assert!(cache.get(&receiver).is_none());
    let value = Value::object(receiver.clone());
    assert!(matches!(
        cache.read_outcome(&value, "absent"),
        Some(ReadOutcome::Accessor(_))
    ));
    assert!(cache.accessor(&value).is_some());
    receiver.set("absent".into(), Value::number(3.0));
    assert!(cache.accessor(&value).is_none());
    assert_eq!(
        cache.read_object(&receiver, "absent"),
        Some(Value::number(3.0))
    );
}

#[test]
fn dead_dictionary_guards_do_not_make_a_site_megamorphic() {
    let domain = AtomDomain::new();
    let cache = NamedPropertyCache::default();
    for _ in 0..20 {
        let object = object(&domain, "x", 1.0);
        for i in 0..130 {
            object.set(format!("p{i}"), Value::null());
        }
        cache.read_object(&object, "x");
        assert!(matches!(
            cache.0.state.borrow().entries,
            Entries::MonoFirst | Entries::Mono(_)
        ));
    }
}

#[cfg(debug_assertions)]
#[test]
#[should_panic(expected = "IC complete outcome differs")]
fn verifier_rejects_a_data_hit_when_pure_lookup_is_exotic() {
    let domain = AtomDomain::new();
    let object = object(&domain, "x", 1.0);
    let cache = NamedPropertyCache::default();
    cache.read_object(&object, "x");
    // Simulate an invalid admission: the slot still loads, but the semantic
    // receiver has become a namespace exotic. Verification must fail loudly.
    object.mark_module_namespace_exotic();
    let cache = modified_first(&cache, |entry| {
        entry.version = object.with_named(|s| s.version());
        entry.flags |= VERIFY;
    });
    cache.0.state.borrow_mut().name = Some("x".into());
    cache.get(&object);
}

#[test]
fn shared_poly_promotes_to_versioned_guards_when_a_dictionary_arrives() {
    let domain = AtomDomain::new();
    let _owner = crate::value::layout::PropertyOwner::new(domain.clone());
    let a = object(&domain, "x", 1.0);
    let b = object(&domain, "x", 2.0);
    b.set("y".into(), Value::null());
    let cache = NamedPropertyCache::default();
    cache.read_object(&a, "x");
    cache.read_object(&b, "x");
    assert!(matches!(
        cache.0.state.borrow().entries,
        Entries::SharedPoly(_)
    ));
    let dict = object(&domain, "x", 3.0);
    for i in 0..130 {
        dict.set(format!("p{i}"), Value::null());
    }
    cache.read_object(&dict, "x");
    assert!(matches!(cache.0.state.borrow().entries, Entries::Poly(_)));
    dict.define_property("x".into(), Property::accessor(None, None, true, true));
    assert!(cache.get(&dict).is_none());
    assert_eq!(cache.get(&a), Some(Value::number(1.0)));
    assert_eq!(cache.get(&b), Some(Value::number(2.0)));
}

#[cfg(feature = "perf-counters")]
#[test]
fn shared_poly_hits_use_no_text_id_or_descriptor_probe() {
    let domain = AtomDomain::new();
    let _owner = crate::value::layout::PropertyOwner::new(domain.clone());
    let a = object(&domain, "x", 1.0);
    let b = object(&domain, "x", 2.0);
    b.set("y".into(), Value::null());
    let cache = NamedPropertyCache::default();
    cache.read_object(&a, "x");
    cache.read_object(&b, "x");
    #[cfg(debug_assertions)]
    if let Entries::SharedPoly(ways) = &mut cache.0.state.borrow_mut().entries {
        for way in ways.entries.iter_mut() {
            way.flags &= !VERIFY;
        }
    }
    crate::diagnostics::reset_counters();
    assert_eq!(cache.get(&a), Some(Value::number(1.0)));
    assert_eq!(cache.get(&b), Some(Value::number(2.0)));
    let c = crate::diagnostics::counters().unwrap();
    assert_eq!(c.ic_object_hits, 2);
    assert_eq!(c.property_text_probes, 0);
    assert_eq!(c.property_id_probes, 0);
}

#[test]
fn numeric_hits_read_live_types_without_invalidating_shared_shapes() {
    let domain = AtomDomain::new();
    let _owner = crate::value::layout::PropertyOwner::new(domain.clone());
    let object = object(&domain, "x", 1.0);
    let cache = NamedPropertyCache::default();
    cache.read_object(&object, "x");
    let version = object.layout_revision();
    assert_eq!(cache.get_number(&object), Some(1.0));
    object.set("x".into(), Value::string("changed".into()));
    assert_eq!(object.layout_revision(), version);
    assert_eq!(cache.get_number(&object), None);
    assert_eq!(cache.get(&object), Some(Value::string("changed".into())));
    object.set("x".into(), Value::number(7.0));
    assert_eq!(cache.get_number(&object), Some(7.0));
}

#[cfg(feature = "perf-counters")]
#[test]
fn megamorphic_reads_reuse_static_names_without_pinning_dead_keys() {
    let domain = AtomDomain::new();
    let _owner = crate::value::layout::PropertyOwner::new(domain.clone());
    let cache = NamedPropertyCache::default();
    let mut objects = Vec::new();
    for i in 0..5 {
        let o = object(&domain, "x", i as f64);
        for j in 0..i {
            o.set(format!("p{j}"), Value::null());
        }
        cache.read_object(&o, "x");
        objects.push(o);
    }
    assert!(matches!(cache.0.state.borrow().entries, Entries::Mega));
    crate::diagnostics::reset_counters();
    for i in 0..1000 {
        assert_eq!(
            cache.read_object(&objects[i % 5], "x"),
            Some(Value::number((i % 5) as f64))
        );
    }
    let c = crate::diagnostics::counters().unwrap();
    assert_eq!(c.property_text_probes, 0);
    assert_eq!(c.property_atoms_created, 0);
    assert_eq!(c.property_id_probes, 1000);
}

#[test]
fn append_recipe_reuses_prefix_and_retires_on_prototype_and_integrity_changes() {
    let domain = AtomDomain::new();
    let _owner = crate::value::layout::PropertyOwner::new(domain.clone());
    let parent = ObjectRef::new(HashMap::new(), &domain);
    let make = || ObjectRef::with_prototype(HashMap::new(), Some(parent.clone()), &domain);
    let cache = NamedPropertyCache::default();
    let first = make();
    let key = domain.intern("x");
    let before = first.with_named(|s| s.version());
    let write = first.write_or_create_data_key(&key, &Value::number(1.0), false);
    assert!(write.created);
    cache.record_data_slot(
        &first,
        &key,
        write.cache_slot.unwrap(),
        Some(before),
        true,
        Some(&domain),
    );
    assert!(cache.0.state.borrow().add.is_some());
    let next = make();
    assert!(
        cache.write_hot(&next, &Value::null()).is_none(),
        "loop writes must not add"
    );
    assert!(matches!(
        cache.write(&next, "x", &Value::null()),
        Some(OwnDataPropertyWrite::Written)
    ));
    assert_eq!(next.own_property("x").unwrap().value, Value::null());
    assert_eq!(next.layout_revision(), first.layout_revision());
    let sealed = make();
    sealed.prevent_extensions();
    assert!(cache.write(&sealed, "x", &Value::null()).is_none());
    parent.define_property("x".into(), Property::data(Value::null(), true, false, true));
    assert!(cache.write(&make(), "x", &Value::null()).is_none());
    next.define_property("x".into(), Property::data(Value::null(), true, false, true));
    assert!(cache.write(&next, "x", &Value::null()).is_none());
}

#[test]
fn append_recipe_counts_indices_and_keeps_values_live_without_pinning_receiver() {
    let domain = AtomDomain::new();
    let _owner = crate::value::layout::PropertyOwner::new(domain.clone());
    let cache = NamedPropertyCache::default();
    let first = ObjectRef::new(HashMap::new(), &domain);
    let key = domain.intern("2");
    let before = first.with_named(|s| s.version());
    let write = first.write_or_create_data_key(&key, &Value::null(), false);
    cache.record_data_slot(
        &first,
        &key,
        write.cache_slot.unwrap(),
        Some(before),
        true,
        Some(&domain),
    );
    let weak = first.downgrade();
    drop(first);
    assert!(weak.upgrade().is_none());
    let next = ObjectRef::new(HashMap::new(), &domain);
    assert!(matches!(
        cache.write(&next, "2", &Value::number(2.0)),
        Some(OwnDataPropertyWrite::Written)
    ));
    assert!(next.has_own_index_property());
    assert_eq!(next.own_property_names(), vec!["2"]);
    assert!(matches!(
        cache.write(&next, "2", &Value::null()),
        Some(OwnDataPropertyWrite::Written)
    ));
    assert_eq!(next.own_property("2").unwrap().value, Value::null());
}

#[test]
fn numeric_store_loads_live_types_and_rejects_reconfigured_descriptors() {
    let domain = AtomDomain::new();
    let _owner = crate::value::layout::PropertyOwner::new(domain.clone());
    let o = object(&domain, "x", 1.0);
    let cache = NamedPropertyCache::default();
    cache.update(&o, "x", &Value::undefined());
    let version = o.layout_revision();
    assert!(cache.write_number(&o, -0.0));
    assert!(o.get("x").unwrap().same_value(&Value::number(-0.0)));
    o.set("x".into(), Value::string("changed".into()));
    assert!(cache.write_number(&o, f64::NAN));
    assert!(
        matches!(o.get("x").as_ref().map(|v| v.view()), Some(crate::ValueView::Number(n)) if n.is_nan())
    );
    assert_eq!(version, o.layout_revision());
    o.define_property(
        "x".into(),
        Property::data(Value::number(4.0), true, false, true),
    );
    assert!(!cache.write_number(&o, 5.0));
    assert_eq!(o.get("x"), Some(Value::number(4.0)));
}

#[cfg(debug_assertions)]
fn modified_first(cache: &NamedPropertyCache, edit: impl FnOnce(&mut Entry)) -> NamedPropertyCache {
    let fresh = NamedPropertyCache::default();
    let mut entry = cache.0.first.get().expect("warm first").clone();
    edit(&mut entry);
    fresh.0.first.set(entry).unwrap();
    {
        let mut state = fresh.0.state.borrow_mut();
        state.entries = Entries::MonoFirst;
        state.name = cache.0.state.borrow().name.clone();
    }
    fresh.0.first_active.set(true);
    fresh
}

#[test]
fn immutable_mono_hits_read_live_slots_without_borrowing_mutable_metadata() {
    let domain = AtomDomain::new();
    let o = object(&domain, "x", 1.0);
    let cache = NamedPropertyCache::default();
    cache.update(&o, "x", &Value::undefined());
    #[cfg(debug_assertions)]
    let cache = modified_first(&cache, |e| e.flags &= !VERIFY);
    let clone = cache.clone();
    let _exclusive_metadata = cache.0.state.borrow_mut();
    assert_eq!(clone.get(&o), Some(Value::number(1.0)));
    assert_eq!(clone.get_number(&o), Some(1.0));
    assert!(clone.write_number(&o, -0.0));
    assert!(clone.get_number(&o).unwrap().is_sign_negative());
    o.set("x".into(), Value::string("live".into()));
    assert_eq!(clone.get(&o), Some(Value::string("live".into())));
    assert_eq!(clone.get_number(&o), None);
}
#[test]
fn first_guard_is_disabled_on_promotion_and_stays_disabled_after_clear() {
    let domain = AtomDomain::new();
    let a = object(&domain, "x", 1.0);
    let b = object(&domain, "before", 0.0);
    b.set("x".into(), Value::number(2.0));
    let cache = NamedPropertyCache::default();
    cache.read_object(&a, "x");
    assert!(cache.0.first_active.get());
    assert_eq!(cache.read_object(&b, "x"), Some(Value::number(2.0)));
    assert!(!cache.0.first_active.get());
    assert_eq!(cache.get(&a), Some(Value::number(1.0)));
    cache.clear();
    cache.read_object(&b, "x");
    assert!(!cache.0.first_active.get());
    assert!(cache.get(&a).is_none());
    assert_eq!(cache.get(&b), Some(Value::number(2.0)));
    let weak = a.downgrade();
    drop(a);
    assert!(
        weak.upgrade().is_none(),
        "inactive token cannot pin its receiver"
    );
    eprintln!(
        "S2 cache sizes: cache={} state={} entry={}",
        std::mem::size_of::<CacheData>(),
        std::mem::size_of::<State>(),
        std::mem::size_of::<Entry>()
    );
}

#[test]
fn boxed_string_length_is_ordinary_data_while_indices_stay_exotic() {
    let domain = AtomDomain::new();
    let object = ObjectRef::new(HashMap::new(), &domain);
    object.set_string_data("a😀".into());
    object.define_property(
        "length".into(),
        Property::data(Value::number(3.0), false, false, false),
    );
    object.defer_string_indices();
    let cache = NamedPropertyCache::default();
    assert_eq!(
        cache.read_object(&object, "length"),
        Some(Value::number(3.0))
    );
    assert_eq!(cache.get_number(&object), Some(3.0));
    assert!(!cache.write_number(&object, 9.0));
    assert_eq!(
        object.own_property("length").unwrap().value,
        Value::number(3.0)
    );
    let indices = NamedPropertyCache::default();
    assert!(indices.read_object(&object, "0").is_none());
    assert_eq!(object.get("0"), Some(Value::string("a".into())));
}

#[test]
fn owned_and_shared_sites_use_the_same_live_slots_and_clear_protocol() {
    let domain = AtomDomain::new();
    let object = object(&domain, "x", 1.0);
    let shared = NamedPropertyCache::for_local(7);
    let owned = CacheData {
        local_slot: Some(7),
        ..CacheData::local_site()
    };
    for cache in [&*shared, &owned] {
        cache.update(&object, "x", &Value::undefined());
    }
    assert!(owned.write_number(&object, -0.0));
    assert!(shared.get_number(&object).unwrap().is_sign_negative());
    let cloned = owned.clone();
    assert_eq!(cloned.local_slot(), Some(7));
    assert!(
        cloned.hot_mono().is_none(),
        "a code clone learns fresh local feedback"
    );
    for cache in [&*shared, &owned] {
        cache.clear();
        assert_eq!(cache.local_slot(), Some(7));
        assert!(cache.get(&object).is_none());
    }
    let weak = object.downgrade();
    drop(object);
    assert!(weak.upgrade().is_none());
    assert_eq!(
        std::mem::size_of::<NamedPropertyCache>(),
        std::mem::size_of::<Rc<()>>()
    );
}

#[test]
fn megamorphic_store_sites_do_not_capture_unused_before_write_roots() {
    let domain = AtomDomain::new();
    let _owner = crate::value::layout::PropertyOwner::new(domain.clone());
    let parent = ObjectRef::new(HashMap::new(), &domain);
    let receiver = ObjectRef::with_prototype(HashMap::new(), Some(parent), &domain);
    let cache = NamedPropertyCache::default();
    cache.0.state.borrow_mut().entries = Entries::Mega;
    assert!(cache.before_write_version(&receiver).is_none());
}

#[test]
fn own_slot_admission_publishes_rebased_full_array_and_function_authorities() {
    let domain = AtomDomain::new();
    let _owner = crate::value::layout::PropertyOwner::new(domain.clone());
    let parent = ObjectRef::new(HashMap::new(), &domain);
    let array = crate::ArrayRef::new_in_domain(&domain, vec![]);
    let function =
        Function::new_native_in_domain(Some("f"), 0, NativeFunction::MathAbs, false, &domain);
    let fill = |store: &mut crate::value::layout::NamedStore| {
        store.insert_text("old", Property::enumerable(Value::null()));
        store.remove_text("old");
        store.set_prototype(Some(crate::Prototype::Object(parent.clone())));
        store.insert_text("x", Property::enumerable(Value::number(9.0)));
    };
    array.with_named_mut(fill);
    function.with_named_mut(fill);
    for value in [Value::array(array), Value::function(function)] {
        let cache = NamedPropertyCache::default();
        assert_eq!(
            cache.read_value(&value, &domain.intern("x"), None),
            Some(Value::number(9.0))
        );
        assert_eq!(cache.get_value(&value, None), Some(Value::number(9.0)));
    }
}

#[test]
fn shared_own_witness_retires_on_dictionary_conversion_and_private_reconfiguration() {
    let domain = AtomDomain::new();
    let _owner = crate::value::layout::PropertyOwner::new(domain.clone());
    let object = object(&domain, "x", 1.0);
    let shared = NamedPropertyCache::default();
    assert_eq!(shared.read_object(&object, "x"), Some(Value::number(1.0)));
    assert_ne!(shared.0.first.get().unwrap().flags & SHARED, 0);
    object.set("x".into(), Value::number(2.0));
    assert_eq!(shared.get(&object), Some(Value::number(2.0)));
    for i in 0..130 {
        object.set(format!("p{i}"), Value::null());
    }
    assert!(shared.get(&object).is_none());
    let private = NamedPropertyCache::default();
    assert_eq!(private.read_object(&object, "x"), Some(Value::number(2.0)));
    assert_eq!(private.0.first.get().unwrap().flags & SHARED, 0);
    object.delete_own_property("x");
    object.set("x".into(), Value::number(3.0));
    assert!(private.get(&object).is_none());
    assert_eq!(private.read_object(&object, "x"), Some(Value::number(3.0)));
}

#[test]
fn layout_id_fast_paths_isolate_foreign_domains_and_handle_poly_and_writes() {
    let domain_a = AtomDomain::new();
    let domain_b = AtomDomain::new();
    let _owner_a = crate::value::layout::PropertyOwner::new(domain_a.clone());
    let _owner_b = crate::value::layout::PropertyOwner::new(domain_b.clone());
    // Construct identical shapes in two independent domains so numeric LayoutIds coincide.
    let obj_a = object(&domain_a, "x", 11.0);
    let obj_b = object(&domain_b, "y", 99.0);
    assert_eq!(
        obj_a.with_named(|s| s.layout_id().get()),
        obj_b.with_named(|s| s.layout_id().get())
    );
    let cache = NamedPropertyCache::default();
    let name_x = crate::JsString::from("x");
    let res = cache
        .resolve_read(NamedTarget::Object(&obj_a), &name_x, None)
        .unwrap();
    cache.record_resolution(NamedTarget::Object(&obj_a), &name_x, &res, Some(&domain_a));
    assert_ne!(cache.0.mono_layout_id.get(), 0);
    let mut dst = Value::undefined();
    assert!(cache.get_hot_own_shared_into(&domain_a, None, None, &obj_a, &mut dst));
    assert_eq!(dst, Value::number(11.0));
    // Foreign domain with identical numeric LayoutId must NOT hit mono fast path.
    let mut foreign_dst = Value::undefined();
    assert!(!cache.get_hot_own_shared_into(&domain_a, None, None, &obj_b, &mut foreign_dst));
    assert_eq!(foreign_dst, Value::undefined());
    // Monomorphic owned write updates live slot and rejects foreign domain.
    assert!(matches!(
        cache.write_owned_in_domain(&domain_a, &obj_a, Value::number(22.0)),
        Ok(OwnDataPropertyWrite::Written)
    ));
    assert_eq!(obj_a.get("x"), Some(Value::number(22.0)));
    assert!(
        cache
            .write_owned_in_domain(&domain_a, &obj_b, Value::number(33.0))
            .is_err()
    );
    assert_eq!(obj_b.get("y"), Some(Value::number(99.0)));
    // Promote to SharedPoly and verify parallel LayoutId lookup.
    let obj_a2 = object(&domain_a, "x", 44.0);
    obj_a2.set("extra".into(), Value::null());
    let res2 = cache
        .resolve_read(NamedTarget::Object(&obj_a2), &name_x, None)
        .unwrap();
    cache.record_resolution(
        NamedTarget::Object(&obj_a2),
        &name_x,
        &res2,
        Some(&domain_a),
    );
    assert_eq!(cache.0.mono_layout_id.get(), 0);
    assert!(matches!(
        cache.0.state.borrow().entries,
        Entries::SharedPoly(_)
    ));
    assert!(cache.get_hot_own_shared_into(&domain_a, None, None, &obj_a, &mut dst));
    assert_eq!(dst, Value::number(22.0));
    assert!(cache.get_hot_own_shared_into(&domain_a, None, None, &obj_a2, &mut dst));
    assert_eq!(dst, Value::number(44.0));
    assert!(!cache.get_hot_own_shared_into(&domain_a, None, None, &obj_b, &mut foreign_dst));
}

#[test]
fn mega_cache_is_lazy_keyed_by_layout_id_epoch_and_invalidates_mutations_and_realms() {
    let domain = AtomDomain::new();
    let _owner = crate::value::layout::PropertyOwner::new(domain.clone());
    assert!(
        !domain.has_mega_cache(),
        "MegaTable must stay unallocated until first megamorphic site"
    );
    let key_x = domain.intern("x");
    let cache = NamedPropertyCache::default();
    let proto = object(&domain, "x", 100.0);
    // Drive site to Entries::Mega with 5 distinct shapes.
    let mut objs = Vec::new();
    for i in 0..5 {
        let o = ObjectRef::with_prototype(HashMap::new(), Some(proto.clone()), &domain);
        for e in 0..i {
            o.set(format!("k{e}"), Value::null());
        }
        o.set("x".into(), Value::number(i as f64));
        let val = cache.read_target(
            NamedTarget::Object(&o),
            key_x.js_string(),
            Some(&key_x),
            Some(&domain),
        );
        assert_eq!(
            val.and_then(ReadOutcome::value),
            Some(Value::number(i as f64))
        );
        objs.push(o);
    }
    assert!(matches!(cache.0.state.borrow().entries, Entries::Mega));
    assert!(domain.has_mega_cache());
    // Own-data hit on MegaTable reads live value updates.
    objs[4].set("x".into(), Value::number(42.0));
    let mut dst = Value::undefined();
    assert!(domain.mega_lookup_into(&objs[4], &key_x, &mut dst));
    assert_eq!(dst, Value::number(42.0));
    // Deleting own property transitions layout and invalidates MegaTable hit.
    objs[4].delete_own_property("x");
    assert!(!domain.mega_lookup_into(&objs[4], &key_x, &mut dst));
    // Inherited constant on megamorphic site hits MegaTable and invalidates on prototype mutation.
    let inherited_obj = ObjectRef::with_prototype(HashMap::new(), Some(proto.clone()), &domain);
    assert_eq!(
        cache
            .read_target(
                NamedTarget::Object(&inherited_obj),
                key_x.js_string(),
                Some(&key_x),
                Some(&domain),
            )
            .and_then(ReadOutcome::value),
        Some(Value::number(100.0))
    );
    assert!(domain.mega_lookup_into(&inherited_obj, &key_x, &mut dst));
    assert_eq!(dst, Value::number(100.0));
    // Mutating prototype value invalidates inherited constant.
    proto.set("x".into(), Value::number(200.0));
    assert!(!domain.mega_lookup_into(&inherited_obj, &key_x, &mut dst));
    // Re-populate with updated prototype value, then redefine as accessor -> never cached.
    assert_eq!(
        cache
            .read_target(
                NamedTarget::Object(&inherited_obj),
                key_x.js_string(),
                Some(&key_x),
                Some(&domain),
            )
            .and_then(ReadOutcome::value),
        Some(Value::number(200.0))
    );
    assert!(domain.mega_lookup_into(&inherited_obj, &key_x, &mut dst));
    proto.define_property("x".into(), Property::accessor(None, None, true, true));
    assert!(!domain.mega_lookup_into(&inherited_obj, &key_x, &mut dst));
    // Re-read accessor: must NOT populate MegaTable.
    let acc = cache.read_target(
        NamedTarget::Object(&inherited_obj),
        key_x.js_string(),
        Some(&key_x),
        Some(&domain),
    );
    assert!(matches!(acc, Some(ReadOutcome::Accessor(_))));
    assert!(!domain.mega_lookup_into(&inherited_obj, &key_x, &mut dst));
    // Dictionary-mode object: MegaTable tracks epoch and retires on add/delete/redefine.
    let dict = object(&domain, "x", 7.0);
    for i in 0..130 {
        dict.set(format!("d{i}"), Value::null());
    }
    assert!(dict.with_named(|s| s.is_dictionary()));
    assert_eq!(
        cache
            .read_target(
                NamedTarget::Object(&dict),
                key_x.js_string(),
                Some(&key_x),
                Some(&domain),
            )
            .and_then(ReadOutcome::value),
        Some(Value::number(7.0))
    );
    assert!(domain.mega_lookup_into(&dict, &key_x, &mut dst));
    assert_eq!(dst, Value::number(7.0));
    dict.set("x".into(), Value::number(8.0));
    assert!(domain.mega_lookup_into(&dict, &key_x, &mut dst));
    assert_eq!(dst, Value::number(8.0));
    dict.define_property("x".into(), Property::accessor(None, None, true, true));
    assert!(!domain.mega_lookup_into(&dict, &key_x, &mut dst));
    // Foreign domain with identical numeric LayoutId cannot hit this domain's MegaTable.
    let foreign_domain = AtomDomain::new();
    let _foreign_owner = crate::value::layout::PropertyOwner::new(foreign_domain.clone());
    let foreign_obj = object(&foreign_domain, "x", 999.0);
    assert!(!domain.mega_lookup_into(&foreign_obj, &key_x, &mut dst));

    // KeyId recycling invalidates Missing & InheritedConstant entries via key_recycle_gen.
    let lim = AtomDomain::limited_for_test(2);
    let _lim_owner = crate::value::layout::PropertyOwner::new(lim.clone());
    let empty_obj = ObjectRef::new(HashMap::new(), &lim);
    let dead_key = lim.intern("transient_miss");
    let dead_id = dead_key.id();
    let miss_cache = NamedPropertyCache::default();
    miss_cache.0.state.borrow_mut().entries = Entries::Mega;
    assert_eq!(
        miss_cache
            .read_target(
                NamedTarget::Object(&empty_obj),
                dead_key.js_string(),
                Some(&dead_key),
                Some(&lim),
            )
            .and_then(ReadOutcome::value),
        Some(Value::undefined())
    );
    assert!(lim.mega_lookup_into(&empty_obj, &dead_key, &mut dst));
    drop(dead_key);
    let recycled = lim.intern("recycled_key");
    assert_eq!(recycled.id(), dead_id);
    assert!(
        !lim.mega_lookup_into(&empty_obj, &recycled, &mut dst),
        "recycled KeyId must not hit stale MegaKind::Missing entry"
    );
}

#[test]
fn mega_cache_end_to_end_js_handles_prototypes_accessors_proxies_and_realms() {
    // Exercises megamorphic GetPropNamed in-segment hits through JS across:
    // prototype mutation, add/delete, redefine as accessor, __proto__ change,
    // Proxy prototype, and switching between realms created in one RuntimeGroup.
    let result = crate::eval_test262(
        r#"
        function readX(o) { return o.x; }
        // Drive readX megamorphic (>4 shapes)
        let shapes = [
            { x: 1 },
            { a: 0, x: 2 },
            { a: 0, b: 0, x: 3 },
            { a: 0, b: 0, c: 0, x: 4 },
            { a: 0, b: 0, c: 0, d: 0, x: 5 },
            { a: 0, b: 0, c: 0, d: 0, e: 0, x: 6 },
        ];
        let sum = 0;
        for (let r = 0; r < 3; r++) {
            for (let s of shapes) sum += readX(s);
        }
        if (sum !== 63) throw new Error("own mega mismatch: " + sum);

        // Prototype mutation & add/delete & __proto__ swap
        let p1 = { x: 10 };
        let p2 = { x: 20 };
        let child = Object.create(p1);
        if (readX(child) !== 10 || readX(child) !== 10) throw new Error("proto hit");
        p1.x = 11;
        if (readX(child) !== 11 || readX(child) !== 11) throw new Error("proto write");
        child.x = 12;
        if (readX(child) !== 12 || readX(child) !== 12) throw new Error("shadow add");
        delete child.x;
        if (readX(child) !== 11 || readX(child) !== 11) throw new Error("shadow del");
        Object.setPrototypeOf(child, p2);
        if (readX(child) !== 20 || readX(child) !== 20) throw new Error("setPrototypeOf");

        // Redefine own property as accessor
        let calls = 0;
        let target = { a: 0, b: 0, c: 0, d: 0, e: 0, x: 6 };
        if (readX(target) !== 6 || readX(target) !== 6) throw new Error("pre-accessor");
        Object.defineProperty(target, "x", { get() { calls++; return 77; }, configurable: true });
        if (readX(target) !== 77 || readX(target) !== 77 || calls !== 2) throw new Error("accessor");

        // Redefine prototype property as accessor
        let pcalls = 0;
        Object.defineProperty(p2, "x", { get() { pcalls++; return 88; }, configurable: true });
        if (readX(child) !== 88 || readX(child) !== 88 || pcalls !== 2) throw new Error("proto accessor");

        // Missing property then added on prototype
        let mproto = {};
        let mchild = Object.create(mproto);
        if (readX(mchild) !== undefined || readX(mchild) !== undefined) throw new Error("missing");
        mproto.x = 55;
        if (readX(mchild) !== 55 || readX(mchild) !== 55) throw new Error("missing->proto");

        // Proxy in prototype chain must never be cached
        let proxyCalls = 0;
        let proxyProto = new Proxy({}, { get(t, k) { proxyCalls++; return k === "x" ? 99 : undefined; } });
        let pchild = Object.create(proxyProto);
        if (readX(pchild) !== 99 || readX(pchild) !== 99 || proxyCalls !== 2) throw new Error("proxy");

        // Switch realms between hits at the same megamorphic site
        let other = __quickjsRustCreateRealm().global;
        function readTag(o) { return o.tag; }
        for (let i = 0; i < 6; i++) {
            let o = {};
            for (let j = 0; j < i; j++) o["p" + j] = j;
            o.tag = i;
            readTag(o);
        }
        Object.prototype.tag = "realmA";
        other.eval('Object.prototype.tag = "realmB";');
        let aObj = {};
        let bObj = other.eval('({})');
        if (readTag(aObj) !== "realmA" || readTag(aObj) !== "realmA") throw new Error("realmA");
        if (readTag(bObj) !== "realmB" || readTag(bObj) !== "realmB") throw new Error("realmB");
        if (readTag(aObj) !== "realmA") throw new Error("realmA-again");
        delete Object.prototype.tag;
        if (readTag(aObj) !== undefined || readTag(bObj) !== "realmB") throw new Error("realmA-del");

        true;
        "#,
    );
    assert_eq!(result, Ok(Value::boolean(true)));
}

#[test]
fn mono_proto_const_ic_handles_same_shape_different_protos_set_proto_mutations_and_cross_realm() {
    let result = crate::eval_test262(
        r#"
        // 1. Two same-shape objects with different prototypes hitting one method & read site.
        const protoA = { m() { return "A:" + this.x; }, tag: "pA" };
        const protoB = { m() { return "B:" + this.x; }, tag: "pB" };
        const a1 = Object.create(protoA); a1.x = 1;
        const a2 = Object.create(protoA); a2.x = 2;
        const b1 = Object.create(protoB); b1.x = 3;
        function callM(o) { return o.m(); }
        function readTag(o) { return o.tag; }
        // Warm monomorphic proto-const fast path on protoA.
        for (let i = 0; i < 10; i++) {
            if (callM(a1) !== "A:1" || callM(a2) !== "A:2") throw new Error("warm-A");
            if (readTag(a1) !== "pA" || readTag(a2) !== "pA") throw new Error("warm-tag-A");
        }
        // Same own-property shape {x}, different prototype -> must NOT alias LayoutId.
        if (callM(b1) !== "B:3" || readTag(b1) !== "pB") throw new Error("diff-proto-B");
        if (callM(a1) !== "A:1" || readTag(a1) !== "pA") throw new Error("still-A");

        // 2. Object.setPrototypeOf and __proto__ assignment after warmup.
        const spA = { f() { return 10 + this.v; } };
        const spB = { f() { return 20 + this.v; } };
        const target = Object.create(spA); target.v = 5;
        function callF(o) { return o.f(); }
        for (let i = 0; i < 10; i++) {
            if (callF(target) !== 15) throw new Error("setProto-warm");
        }
        Object.setPrototypeOf(target, spB);
        if (callF(target) !== 25) throw new Error("setProto-after");
        target.__proto__ = spA;
        if (callF(target) !== 15) throw new Error("dunder-proto-after");

        // 3. Prototype method replaced, deleted, or shadowed by own property after warmup.
        const mp = { run() { return "orig"; } };
        const inst1 = Object.create(mp); inst1.k = 1;
        const inst2 = Object.create(mp); inst2.k = 2;
        function callRun(o) { return o.run(); }
        for (let i = 0; i < 10; i++) {
            if (callRun(inst1) !== "orig" || callRun(inst2) !== "orig") throw new Error("mp-warm");
        }
        // Replace prototype method
        mp.run = function() { return "replaced:" + this.k; };
        if (callRun(inst1) !== "replaced:1" || callRun(inst2) !== "replaced:2") throw new Error("mp-replaced");
        // Shadow with own property on inst1 only
        inst1.run = function() { return "own:" + this.k; };
        if (callRun(inst1) !== "own:1" || callRun(inst2) !== "replaced:2") throw new Error("mp-shadowed");
        // Delete prototype method
        delete mp.run;
        let delThrew = false;
        try { callRun(inst2); } catch (e) { delThrew = e instanceof TypeError; }
        if (!delThrew) throw new Error("mp-deleted-must-throw");
        if (callRun(inst1) !== "own:1") throw new Error("mp-own-survives-delete");

        // 4. Cross-realm receiver hitting a warmed-up monomorphic method IC site.
        const other = __quickjsRustCreateRealm().global;
        const localProto = { id() { return "local:" + this.n; } };
        const localObj = Object.create(localProto); localObj.n = 7;
        const foreignObj = other.eval(`
            const p = { id() { return "foreign:" + this.n; } };
            const o = Object.create(p); o.n = 9; o;
        `);
        function callId(o) { return o.id(); }
        for (let i = 0; i < 10; i++) {
            if (callId(localObj) !== "local:7") throw new Error("realm-warm");
        }
        if (callId(foreignObj) !== "foreign:9") throw new Error("realm-foreign");
        if (callId(localObj) !== "local:7") throw new Error("realm-local-after");

        // 5. Same-register read (`x = x.next`) for own, inherited, getter, and throwing.
        function walkOwn(head) {
            let x = head;
            let count = 0;
            while (x) { count++; x = x.next; }
            return count;
        }
        const n3 = { next: null };
        const n2 = { next: n3 };
        const n1 = { next: n2 };
        if (walkOwn(n1) !== 3) throw new Error("same-reg-own");
        const inhProto = { next: n3 };
        const inhNode = Object.create(inhProto);
        if (walkOwn(inhNode) !== 2) throw new Error("same-reg-inherited");
        let getterHits = 0;
        const gNode = { get next() { getterHits++; return null; } };
        if (walkOwn(gNode) !== 1 || getterHits !== 1) throw new Error("same-reg-getter");
        const throwNode = { get next() { throw new RangeError("boom"); } };
        let sameRegThrew = false;
        try { walkOwn(throwNode); } catch (e) { sameRegThrew = e instanceof RangeError; }
        if (!sameRegThrew) throw new Error("same-reg-throw");

        // 6. `this.x = v` on writable, non-writable, accessor, and frozen receivers.
        function setThisX(v) { "use strict"; return (this.x = v); }
        const w = { x: 0 };
        for (let i = 0; i < 10; i++) {
            if (setThisX.call(w, i) !== i || w.x !== i) throw new Error("this-writable");
        }
        const nw = {};
        Object.defineProperty(nw, "x", { value: 1, writable: false });
        let nwThrew = false;
        try { setThisX.call(nw, 2); } catch (e) { nwThrew = e instanceof TypeError; }
        if (!nwThrew || nw.x !== 1) throw new Error("this-nonwritable");
        let setVal = 0;
        const acc = { set x(v) { setVal = v * 2; } };
        if (setThisX.call(acc, 6) !== 6 || setVal !== 12) throw new Error("this-accessor");
        const frz = Object.freeze({ x: 3 });
        let frzThrew = false;
        try { setThisX.call(frz, 4); } catch (e) { frzThrew = e instanceof TypeError; }
        if (!frzThrew || frz.x !== 3) throw new Error("this-frozen");

        true;
        "#,
    );
    assert_eq!(result, Ok(Value::boolean(true)));
}

#[test]
fn string_wrapper_non_index_mono_ic_and_invalidation() {
    // 1. Unit-level: StringWrapper (flavor == 3) admits non-index keys into
    //    mono_layout_id (read-only, never MONO_WRITABLE_BIT), while rejecting
    //    index keys, "length", and foreign domains.
    let domain = AtomDomain::new();
    let _owner = crate::value::layout::PropertyOwner::new(domain.clone());
    let string_proto = ObjectRef::with_prototype(HashMap::new(), None, &domain);
    string_proto.set_string_data(crate::JsString::from("abc"));
    string_proto.defer_string_indices();
    string_proto.set("slice".into(), Value::number(7.0));
    assert_eq!(string_proto.named_kind(), Some(3));

    let foreign_domain = AtomDomain::new();
    let _foreign_owner = crate::value::layout::PropertyOwner::new(foreign_domain.clone());
    let foreign_string = ObjectRef::with_prototype(HashMap::new(), None, &foreign_domain);
    foreign_string.set_string_data(crate::JsString::from("abc"));
    foreign_string.defer_string_indices();
    foreign_string.set("slice".into(), Value::number(99.0));

    let slice_cache = NamedPropertyCache::default();
    let slice_name = crate::JsString::from("slice");
    let slice_res = slice_cache
        .resolve_read(NamedTarget::Object(&string_proto), &slice_name, None)
        .expect("slice resolves");
    slice_cache.record_resolution(
        NamedTarget::Object(&string_proto),
        &slice_name,
        &slice_res,
        Some(&domain),
    );
    if domain.ic_policy().enabled {
        assert_ne!(
            slice_cache.0.mono_layout_id.get(),
            0,
            "non-index StringWrapper key should populate mono_layout_id"
        );
        assert_eq!(
            slice_cache.0.mono_slot_flags.get() & MONO_WRITABLE_BIT,
            0,
            "StringWrapper must never set MONO_WRITABLE_BIT"
        );
        let mut dst = Value::undefined();
        assert!(slice_cache.get_hot_own_shared_into(&domain, None, None, &string_proto, &mut dst));
        assert_eq!(dst, Value::number(7.0));
        // Foreign domain StringWrapper must miss cleanly.
        let mut foreign_dst = Value::undefined();
        assert!(!slice_cache.get_hot_own_shared_into(
            &domain,
            None,
            None,
            &foreign_string,
            &mut foreign_dst
        ));
        // Live data overwrite is reflected immediately through the shared slot.
        string_proto.set("slice".into(), Value::number(11.0));
        assert!(slice_cache.get_hot_own_shared_into(&domain, None, None, &string_proto, &mut dst));
        assert_eq!(dst, Value::number(11.0));
        // Deleting the property transitions layout and misses the old mono_layout_id.
        string_proto.delete_own_property("slice");
        assert!(!slice_cache.get_hot_own_shared_into(&domain, None, None, &string_proto, &mut dst));
    } else {
        assert_eq!(slice_cache.0.mono_layout_id.get(), 0);
    }

    // Index key on StringWrapper must never enter mono_layout_id.
    let idx_cache = NamedPropertyCache::default();
    let idx_name = crate::JsString::from("0");
    assert!(
        idx_cache
            .resolve_read(NamedTarget::Object(&string_proto), &idx_name, None)
            .is_none()
    );
    assert_eq!(idx_cache.0.mono_layout_id.get(), 0);

    // 2. End-to-end JS semantics: string.slice, new String("abc")[0] vs .slice,
    //    String.prototype mutation, accessor redefinition, deletion, and cross-realm.
    let result = crate::eval_test262(
        r#"
        function callSlice(s, a, b) { return s.slice(a, b); }
        let acc = "";
        for (let i = 0; i < 16; i++) acc += callSlice("abcdef", 1, 4);
        if (acc !== "bcd".repeat(16)) throw new Error("prim-slice");

        const boxed = new String("xyz");
        if (boxed[0] !== "x" || boxed[1] !== "y" || boxed.length !== 3) {
            throw new Error("boxed-index");
        }
        if (callSlice(boxed, 1, 3) !== "yz") throw new Error("boxed-slice");

        // Cross-realm boxed string uses its own realm's String.prototype.
        const realm2 = __quickjsRustCreateRealm().global;
        const otherBoxed = realm2.eval('String.prototype.slice = () => "other"; new String("xyz")');
        if (callSlice(otherBoxed, 0, 2) !== "other") throw new Error("cross-realm-boxed");
        if (callSlice("abcdef", 1, 4) !== "bcd") throw new Error("prim-still-local");

        // Mutate String.prototype.slice to a replacement function.
        const origSlice = String.prototype.slice;
        String.prototype.slice = function(a, b) { return "patched:" + origSlice.call(this, a, b); };
        if (callSlice("abcdef", 0, 2) !== "patched:ab") throw new Error("mutated-prim");
        if (callSlice(boxed, 0, 2) !== "patched:xy") throw new Error("mutated-boxed");

        // Redefine String.prototype.slice as an accessor.
        let getterCalls = 0;
        Object.defineProperty(String.prototype, "slice", {
            configurable: true,
            get() {
                getterCalls++;
                return origSlice;
            }
        });
        if (callSlice("hello", 1, 4) !== "ell" || getterCalls !== 1) throw new Error("accessor-prim");

        // Delete String.prototype.slice and restore.
        delete String.prototype.slice;
        let missingThrew = false;
        try { callSlice("hello", 0, 1); } catch (e) { missingThrew = e instanceof TypeError; }
        if (!missingThrew) throw new Error("deleted-slice");
        String.prototype.slice = origSlice;
        if (callSlice("hello", 0, 2) !== "he") throw new Error("restored-slice");
        true;
        "#,
    );
    assert_eq!(result, Ok(Value::boolean(true)));
}

#[test]
fn s61b_shared_poly_mixed_outcomes_mega_sentinel_and_two_add_recipes() {
    let domain = AtomDomain::new();
    let _owner = crate::value::layout::PropertyOwner::new(domain.clone());
    let key_x = domain.intern("x");
    let proto = object(&domain, "x", 77.0);

    // 1. Mixed 4-way SharedPoly: OwnWritable, OwnReadOnly, Missing, InheritedConstant.
    let o_own = object(&domain, "x", 10.0);
    let o_ro = ObjectRef::new(HashMap::new(), &domain);
    o_ro.define_property(
        "x".into(),
        Property::data(Value::number(20.0), true, false, true),
    );
    o_ro.set("tag".into(), Value::number(1.0));
    let o_miss = ObjectRef::with_prototype(HashMap::new(), None, &domain);
    o_miss.set("other".into(), Value::number(2.0));
    let o_inh = ObjectRef::with_prototype(HashMap::new(), Some(proto.clone()), &domain);
    o_inh.set("inhTag".into(), Value::number(3.0));

    let cache = NamedPropertyCache::default();
    for (obj, expected) in [
        (&o_own, Value::number(10.0)),
        (&o_ro, Value::number(20.0)),
        (&o_miss, Value::undefined()),
        (&o_inh, Value::number(77.0)),
    ] {
        let res = cache
            .resolve_read(NamedTarget::Object(obj), key_x.js_string(), Some(&key_x))
            .expect("resolves");
        cache.record_resolution(
            NamedTarget::Object(obj),
            key_x.js_string(),
            &res,
            Some(&domain),
        );
        if domain.ic_policy().enabled {
            let mut dst = Value::null();
            assert!(cache.get_hot_own_shared_into(&domain, None, None, obj, &mut dst));
            assert_eq!(dst, expected);
        }
    }
    if domain.ic_policy().enabled {
        assert!(matches!(
            cache.0.state.borrow().entries,
            Entries::SharedPoly(_)
        ));
        // All 4 ways hit through SharedPoly LayoutId fast path.
        let mut dst = Value::null();
        assert!(cache.get_hot_own_shared_into(&domain, None, None, &o_own, &mut dst));
        assert_eq!(dst, Value::number(10.0));
        assert!(cache.get_hot_own_shared_into(&domain, None, None, &o_ro, &mut dst));
        assert_eq!(dst, Value::number(20.0));
        assert!(cache.get_hot_own_shared_into(&domain, None, None, &o_miss, &mut dst));
        assert_eq!(dst, Value::undefined());
        assert!(cache.get_hot_own_shared_into(&domain, None, None, &o_inh, &mut dst));
        assert_eq!(dst, Value::number(77.0));

        // SharedPoly writes: writable way writes in-place, read-only returns ReadOnly,
        // missing/inherited return None.
        assert!(matches!(
            cache.write_in_domain(&domain, &o_own, &Value::number(15.0)),
            Some(OwnDataPropertyWrite::Written)
        ));
        assert_eq!(o_own.own_property("x").unwrap().value, Value::number(15.0));
        assert!(matches!(
            cache.write_in_domain(&domain, &o_ro, &Value::number(99.0)),
            Some(OwnDataPropertyWrite::ReadOnly)
        ));
        assert_eq!(o_ro.own_property("x").unwrap().value, Value::number(20.0));
        assert!(
            cache
                .write_owned_in_domain(&domain, &o_own, Value::number(18.0))
                .is_ok()
        );
        assert_eq!(o_own.own_property("x").unwrap().value, Value::number(18.0));

        // Foreign domain with matching numeric LayoutId must NOT hit SharedPoly write.
        let foreign = AtomDomain::new();
        let _foreign_owner = crate::value::layout::PropertyOwner::new(foreign.clone());
        let foreign_obj = object(&foreign, "x", 5.0);
        assert!(
            cache
                .write_owned_in_domain(&domain, &foreign_obj, Value::number(9.0))
                .is_err()
        );
        assert_eq!(
            foreign_obj.own_property("x").unwrap().value,
            Value::number(5.0)
        );

        // Mutating prototype invalidates InheritedConstant way cleanly.
        proto.set("x".into(), Value::number(88.0));
        assert!(!cache.get_hot_own_shared_into(&domain, None, None, &o_inh, &mut dst));
        // Re-record o_inh so all 4 ways are live, then a 5th distinct shape overflows to Mega.
        let res_inh2 = cache
            .resolve_read(NamedTarget::Object(&o_inh), key_x.js_string(), Some(&key_x))
            .unwrap();
        cache.record_resolution(
            NamedTarget::Object(&o_inh),
            key_x.js_string(),
            &res_inh2,
            Some(&domain),
        );
        assert!(cache.get_hot_own_shared_into(&domain, None, None, &o_inh, &mut dst));
        assert_eq!(dst, Value::number(88.0));

        // 5th distinct shape overflows SharedPoly -> Mega with MONO_MEGA_SENTINEL!
        let o5 = ObjectRef::new(HashMap::new(), &domain);
        o5.set("z1".into(), Value::null());
        o5.set("z2".into(), Value::null());
        o5.set("x".into(), Value::number(50.0));
        let res5 = cache
            .resolve_read(NamedTarget::Object(&o5), key_x.js_string(), Some(&key_x))
            .unwrap();
        cache.record_resolution(
            NamedTarget::Object(&o5),
            key_x.js_string(),
            &res5,
            Some(&domain),
        );
        assert!(matches!(cache.0.state.borrow().entries, Entries::Mega));
        assert_eq!(cache.0.mono_layout_id.get(), MONO_MEGA_SENTINEL);
    }

    // 2. Two-recipe AddEntry: two distinct starting shapes both hit the hot add path.
    let add_cache = NamedPropertyCache::default();
    let key_z = domain.intern("z");
    let s1a = ObjectRef::new(HashMap::new(), &domain);
    s1a.set("a".into(), Value::number(1.0));
    let before1 = add_cache.before_write_version(&s1a);
    s1a.set("z".into(), Value::number(10.0));
    add_cache.record_data_slot(&s1a, &key_z, 1, before1, true, Some(&domain));

    let s2a = ObjectRef::new(HashMap::new(), &domain);
    s2a.set("b".into(), Value::number(2.0));
    let before2 = add_cache.before_write_version(&s2a);
    s2a.set("z".into(), Value::number(20.0));
    add_cache.record_data_slot(&s2a, &key_z, 1, before2, true, Some(&domain));

    if domain.ic_policy().enabled {
        let s1b = ObjectRef::new(HashMap::new(), &domain);
        s1b.set("a".into(), Value::number(3.0));
        let s2b = ObjectRef::new(HashMap::new(), &domain);
        s2b.set("b".into(), Value::number(4.0));
        assert!(matches!(
            add_cache.write_in_domain(&domain, &s1b, &Value::number(30.0)),
            Some(OwnDataPropertyWrite::Written)
        ));
        assert!(matches!(
            add_cache.write_in_domain(&domain, &s2b, &Value::number(40.0)),
            Some(OwnDataPropertyWrite::Written)
        ));
        assert_eq!(s1b.own_property("z").unwrap().value, Value::number(30.0));
        assert_eq!(s2b.own_property("z").unwrap().value, Value::number(40.0));
    }

    // 3. End-to-end JS: mixed 4-way poly (own/missing/proto-const), proto mutation,
    //    >4-shape mega transition, and 2-shape write transition.
    let result = crate::eval_test262(
        r#"
        const base = { v: 100 };
        const a = { v: 1 };
        const b = { pad: 0, v: 2 };
        const c = Object.create(null);
        c.other = 3;
        const d = Object.create(base);
        d.tag = 4;
        function readV(o) { return o.v; }
        for (let i = 0; i < 10; i++) {
            if (readV(a) !== 1 || readV(b) !== 2 || readV(c) !== undefined || readV(d) !== 100) {
                throw new Error("poly-mixed");
            }
        }
        base.v = 200;
        if (readV(d) !== 200) throw new Error("poly-proto-mut");
        // Drive site to megamorphic and verify all shapes + proto mutation.
        const e = { k1: 1, k2: 2, v: 5 };
        if (readV(e) !== 5) throw new Error("mega-5");
        for (let i = 0; i < 6; i++) {
            if (readV(a) !== 1 || readV(b) !== 2 || readV(c) !== undefined || readV(d) !== 200 || readV(e) !== 5) {
                throw new Error("mega-read");
            }
        }
        base.v = 300;
        if (readV(d) !== 300) throw new Error("mega-proto-mut");

        // 2-shape write transition at one site.
        function addZ(o, val) { o.z = val; }
        for (let i = 0; i < 8; i++) {
            const p = { a: i };
            const q = { b: i };
            addZ(p, i * 2);
            addZ(q, i * 3);
            if (p.z !== i * 2 || q.z !== i * 3) throw new Error("add2");
        }
        true;
        "#,
    );
    assert_eq!(result, Ok(Value::boolean(true)));
}

#[test]
fn mono_missing_shared_poly_write_and_same_reg_get_preserve_invalidation_semantics() {
    let result = crate::eval_test262(
        r#"
        // 1. Monomorphic MISSING property read -> prototype mutation invalidates immediately.
        const proto = {};
        function readMissing(o) { return o.missingProp; }
        const m1 = Object.create(proto);
        m1.a = 1;
        const m2 = Object.create(proto);
        m2.a = 2;
        for (let i = 0; i < 10; i++) {
            if (readMissing(m1) !== undefined || readMissing(m2) !== undefined) {
                throw new Error("mono-missing");
            }
        }
        proto.missingProp = 42;
        if (readMissing(m1) !== 42 || readMissing(m2) !== 42) {
            throw new Error("mono-missing-proto-invalidate");
        }
        m1.missingProp = 99;
        if (readMissing(m1) !== 99 || readMissing(m2) !== 42) {
            throw new Error("mono-missing-own-shadow");
        }

        // 2. SharedPoly write site that also has add recipes: overwrite existing shapes,
        //    append on new objects, and respect readonly / setter invalidation.
        function setVal(o, v) { o.val = v; }
        const s1 = { a: 1, val: 0 };
        const s2 = { b: 2, val: 0 };
        for (let i = 0; i < 8; i++) {
            const fresh = { c: i };
            setVal(fresh, i);
            setVal(s1, i + 10);
            setVal(s2, i + 20);
            if (fresh.val !== i || s1.val !== i + 10 || s2.val !== i + 20) {
                throw new Error("shared-poly-write-with-add");
            }
        }
        const ro = { a: 1 };
        Object.defineProperty(ro, "val", { value: 7, writable: false, configurable: true });
        setVal(ro, 123);
        if (ro.val !== 7) throw new Error("readonly-write");

        // 3. Same-register named get (`x = x.prop`) across own-shared, array/string length, and missing.
        function walkSameReg(x) {
            x = x.next;
            x = x.next;
            return x;
        }
        const leaf = { v: 1 };
        const mid = { next: leaf };
        const head = { next: mid };
        for (let i = 0; i < 8; i++) {
            if (walkSameReg(head) !== leaf) throw new Error("same-reg-chain");
        }
        function sameRegLen(x) {
            x = x.length;
            return x;
        }
        const objLen = { length: 55 };
        for (let i = 0; i < 6; i++) {
            if (sameRegLen(objLen) !== 55 || sameRegLen([1, 2, 3]) !== 3 || sameRegLen("abcd") !== 4) {
                throw new Error("same-reg-length");
            }
        }
        true;
        "#,
    );
    assert_eq!(result, Ok(Value::boolean(true)));
}

#[test]
fn polymorphic_named_reads_same_reg_this_and_non_object() {
    let result = crate::eval_test262(
        r#"
        function readLocal(o) { return o.x; }
        function readTemp(i) { return (i % 3 === 0 ? { x: 1, a: 0 } : i % 3 === 1 ? { b: 0, x: 2 } : { c: 0, d: 0, x: 3 }).x; }
        function readSameReg(x) { x = x.next; return x; }
        function readThis() { return this.x; }

        const s0 = { x: 10, a: 1 };
        const s1 = { b: 2, x: 20 };
        const s2 = { c: 3, d: 4, x: 30 };
        const shapes = [s0, s1, s2];
        const chain0 = { next: 100, a: 1 };
        const chain1 = { b: 1, next: 200 };
        const chain2 = { c: 1, d: 2, next: 300 };
        const chains = [chain0, chain1, chain2];
        const arr = [1, 2];
        arr.tag = "arr";
        function fnObj() {}
        fnObj.tag = "fn";
        const plain = { tag: "obj" };
        function readTag(x) { x = x.tag; return x; }

        let sum = 0;
        for (let i = 0; i < 30; i++) {
            const idx = i % 3;
            sum += readLocal(shapes[idx]);
            sum += readTemp(i);
            sum += readSameReg(chains[idx]);
            sum += readThis.call(shapes[idx]);
            if (readTag(plain) !== "obj" || readTag(arr) !== "arr" || readTag(fnObj) !== "fn") {
                throw new Error("non-object-tag");
            }
        }
        // Per 3 iterations: readLocal=60, readTemp=6, readSameReg=600, readThis=60 => 726 * 10 = 7260.
        sum === 7260;
        "#,
    );
    assert_eq!(result, Ok(Value::boolean(true)));
}

#[test]
fn global_object_flag_refuses_write_ic_and_preserves_realm_sync_semantics() {
    // 1. Unit level: RealmState::new stamps GLOBAL_OBJECT on global_this,
    //    and NamedPropertyCache refuses MONO_WRITABLE_BIT, POLY_WRITABLE_BIT,
    //    add recipes, and direct writes even when a global object shares the
    //    exact same LayoutId as a cached ordinary object.
    let domain = AtomDomain::new();
    let _owner = crate::value::layout::PropertyOwner::new(domain.clone());
    let global_obj = ObjectRef::new(HashMap::new(), &domain);
    assert!(!global_obj.is_global_object_flagged());

    let mut bindings = HashMap::new();
    bindings.insert(
        crate::GLOBAL_THIS_BINDING.to_owned(),
        Value::object(global_obj.clone()),
    );
    let realm = crate::function::new_realm_sharing_atoms(bindings, domain.clone());
    assert!(global_obj.is_global_object_flagged());
    assert!(realm.is_global_object(&global_obj));

    let key_x = domain.intern("x");
    let before_global = NamedPropertyCache::default().before_write_version(&global_obj);
    global_obj.set("x".into(), Value::number(1.0));

    let global_cache = NamedPropertyCache::default();
    global_cache.record_data_slot(&global_obj, &key_x, 0, before_global, true, Some(&domain));
    assert_eq!(
        global_cache.0.mono_slot_flags.get() & MONO_WRITABLE_BIT,
        0,
        "global object must never activate MONO_WRITABLE_BIT"
    );
    assert!(
        !global_cache.0.has_add.get(),
        "global object must never record an add recipe"
    );
    assert!(
        global_cache
            .write_in_domain(&domain, &global_obj, &Value::number(2.0))
            .is_none()
    );
    assert!(
        global_cache
            .write_owned_in_domain(&domain, &global_obj, Value::number(2.0))
            .is_err()
    );
    assert!(!global_cache.write_number(&global_obj, 2.0));
    assert!(
        global_cache
            .write(&global_obj, "x", &Value::number(2.0))
            .is_none()
    );
    assert!(
        global_cache
            .write_hot(&global_obj, &Value::number(2.0))
            .is_none()
    );
    assert_eq!(global_obj.get("x"), Some(Value::number(1.0)));

    // Plain object with the EXACT same LayoutId as global_obj activates
    // MONO_WRITABLE_BIT, yet write_in_domain / write_owned_in_domain still
    // decline writes when presented with global_obj.
    let plain = ObjectRef::new(HashMap::new(), &domain);
    plain.set("x".into(), Value::number(10.0));
    assert_eq!(
        plain.with_named(|s| s.layout_id()),
        global_obj.with_named(|s| s.layout_id())
    );
    let shared_cache = NamedPropertyCache::default();
    shared_cache.record_data_slot(&plain, &key_x, 0, None, false, Some(&domain));
    if domain.ic_policy().enabled {
        assert_ne!(shared_cache.0.mono_slot_flags.get() & MONO_WRITABLE_BIT, 0);
        assert!(matches!(
            shared_cache.write_in_domain(&domain, &plain, &Value::number(11.0)),
            Some(OwnDataPropertyWrite::Written)
        ));
        assert_eq!(plain.get("x"), Some(Value::number(11.0)));
    }
    assert!(
        shared_cache
            .write_in_domain(&domain, &global_obj, &Value::number(99.0))
            .is_none()
    );
    assert!(
        shared_cache
            .write_owned_in_domain(&domain, &global_obj, Value::number(99.0))
            .is_err()
    );
    assert_eq!(global_obj.get("x"), Some(Value::number(1.0)));

    // 2. End-to-end JS: realm global binding sync, lexical shadowing,
    //    getter/setter on globalThis, sloppy `this.prop = ...`, polymorphic
    //    plain+global writes, cross-realm global writes, and expression-valued
    //    `SetPropNamed` (`!discard_res`).
    let result = crate::eval_test262(
        r#"
        var synced = 1;
        let lexShadow = "lex";
        let setterLog = [];
        Object.defineProperty(globalThis, "watched", {
            configurable: true,
            get() { return setterLog.length; },
            set(v) { setterLog.push(v); }
        });

        function writeSynced(target, val) {
            target.synced = val;
        }
        function writeThisSynced(val) {
            this.synced = val;
        }
        function writeExpr(target, val) {
            return (target.v = val);
        }

        const plain1 = { synced: 0, v: 0 };
        const plain2 = { pad: 1, synced: 0, v: 0 };
        // Warm monomorphic/polymorphic write sites on plain objects first, then hit globalThis.
        for (let i = 0; i < 8; i++) {
            writeSynced(plain1, i);
            writeSynced(plain2, i + 100);
            if (writeExpr(plain1, i * 2) !== i * 2) throw new Error("expr-plain");
        }
        writeSynced(globalThis, 77);
        if (synced !== 77 || globalThis.synced !== 77) throw new Error("sync-global");

        writeThisSynced.call(plain1, 55);
        if (plain1.synced !== 55) throw new Error("this-plain");
        writeThisSynced(88);
        if (synced !== 88 || globalThis.synced !== 88) throw new Error("this-global");

        // Lexical binding stays shadowed while globalThis property updates independently.
        globalThis.lexShadow = "prop";
        if (lexShadow !== "lex" || globalThis.lexShadow !== "prop") throw new Error("lex-shadow");

        // Accessor on globalThis runs setter even after plain-object warmup.
        function writeWatched(o, v) { o.watched = v; }
        const wPlain = { watched: 0 };
        for (let i = 0; i < 6; i++) writeWatched(wPlain, i);
        writeWatched(globalThis, "hit1");
        writeWatched(globalThis, "hit2");
        if (setterLog.join(",") !== "hit1,hit2" || globalThis.watched !== 2) {
            throw new Error("global-accessor");
        }

        // Cross-realm global object sync through a warmed polymorphic write site.
        const otherRealm = __quickjsRustCreateRealm();
        otherRealm.evalScript("var synced = 10;");
        writeSynced(otherRealm.global, 4242);
        if (otherRealm.global.eval("synced") !== 4242) throw new Error("cross-realm-sync");

        // String-key computed write on globalThis also stays synced with realm binding.
        const k = "synced";
        globalThis[k] = 999;
        if (synced !== 999) throw new Error("computed-string-global");

        // Expression-valued SetPropNamed on globalThis returns assigned value and syncs.
        const ret = writeExpr(globalThis, "ok");
        if (ret !== "ok" || globalThis.v !== "ok") throw new Error("expr-global");

        delete globalThis.watched;
        true;
        "#,
    );
    assert_eq!(result, Ok(Value::boolean(true)));
}

#[test]
fn single_dictionary_epoch_churn_evicts_stale_entries_without_degrading_ic_to_mega() {
    let domain = AtomDomain::new();
    let _owner = crate::value::layout::PropertyOwner::new(domain.clone());
    let key = domain.intern("x");

    let shaped = ObjectRef::new(HashMap::new(), &domain);
    shaped.set("x".into(), Value::number(1.0));

    // Drive `dict` into dictionary mode with > DICTIONARY_WIDTH properties.
    let dict = ObjectRef::new(HashMap::new(), &domain);
    dict.set("x".into(), Value::number(10.0));
    for i in 0..(crate::value::layout::DICTIONARY_WIDTH + 2) {
        dict.set(format!("pad{i}"), Value::number(i as f64));
    }
    assert!(dict.with_named(|s| s.is_dictionary()));

    let cache = NamedPropertyCache::default();
    // Warm with both the shaped object and the dictionary object.
    assert_eq!(
        cache
            .read_target(
                NamedTarget::Object(&shaped),
                key.js_string(),
                Some(&key),
                Some(&domain),
            )
            .and_then(ReadOutcome::value),
        Some(Value::number(1.0))
    );

    // Mutate the dictionary's structure 20 times; each edit bumps its epoch,
    // making its prior IC entry stale (`LayoutVersion::is_alive() == false`).
    // The IC must replace the stale dictionary slot instead of overflowing into
    // `Entries::Mega`.
    for i in 0..20 {
        let tmp = format!("churn{i}");
        dict.set(tmp.clone(), Value::number(i as f64));
        dict.delete_own_property(&tmp);
        dict.set("x".into(), Value::number((100 + i) as f64));

        assert_eq!(
            cache
                .read_target(
                    NamedTarget::Object(&dict),
                    key.js_string(),
                    Some(&key),
                    Some(&domain),
                )
                .and_then(ReadOutcome::value),
            Some(Value::number((100 + i) as f64))
        );
        assert_eq!(
            cache
                .read_target(
                    NamedTarget::Object(&shaped),
                    key.js_string(),
                    Some(&key),
                    Some(&domain),
                )
                .and_then(ReadOutcome::value),
            Some(Value::number(1.0))
        );
        assert!(
            !matches!(cache.0.state.borrow().entries, Entries::Mega),
            "single-dictionary epoch churn must not overflow IC site into Mega (iter {i})"
        );
    }
}

#[test]
fn stale_readonly_slot0_dictionary_never_promotes_into_shared_poly_and_misreads() {
    let domain = AtomDomain::new();
    let _owner = crate::value::layout::PropertyOwner::new(domain.clone());
    let key = domain.intern("x");

    // 1. Live dictionary whose slot 0 is a read-only configurable own data property `"x"`.
    let dict = ObjectRef::new(HashMap::new(), &domain);
    dict.define_property(
        "x".into(),
        Property::data(Value::number(10.0), true, false, true),
    );
    for i in 0..(crate::value::layout::DICTIONARY_WIDTH + 2) {
        dict.set(format!("pad{i}"), Value::number((1000 + i) as f64));
    }
    assert!(dict.with_named(|s| s.is_dictionary()));

    // 2. Two shared objects: `ephemeral` will die (leaving a stale way before `dict`).
    let cache = NamedPropertyCache::default();
    let shared_a = ObjectRef::new(HashMap::new(), &domain);
    shared_a.set("x".into(), Value::number(1.0));
    {
        let ephemeral = ObjectRef::new(HashMap::new(), &domain);
        ephemeral.set("only_here".into(), Value::number(0.0));
        ephemeral.set("x".into(), Value::number(2.0));
        let _ = cache.read_target(
            NamedTarget::Object(&ephemeral),
            key.js_string(),
            Some(&key),
            Some(&domain),
        );
        let _ = cache.read_target(
            NamedTarget::Object(&dict),
            key.js_string(),
            Some(&key),
            Some(&domain),
        );
    }
    // Now way 0 (`ephemeral`) is stale (dead Rc) and way 1 (`dict`) is live.
    // Delete `"x"` on `dict`: `swap_remove` moves the last pad into slot 0 and
    // bumps `dict`'s epoch while keeping `dict`'s `Rc<Layout>` alive.
    assert!(dict.delete_own_property("x"));

    // Record `shared_a`: way 0 is replaced and stale way 1 (`dict`) must be
    // cleared to `Entry::empty()`, never left behind as a live-Rc pointer in SharedPoly.
    assert_eq!(
        cache
            .read_target(
                NamedTarget::Object(&shared_a),
                key.js_string(),
                Some(&key),
                Some(&domain),
            )
            .and_then(ReadOutcome::value),
        Some(Value::number(1.0))
    );

    // Reading `"x"` from `dict` via both direct cache lookup and `read_target`
    // must NOT return the swapped-in `pad*` value from slot 0.
    assert_eq!(cache.get(&dict), None);
    assert_eq!(
        cache
            .read_target(
                NamedTarget::Object(&dict),
                key.js_string(),
                Some(&key),
                Some(&domain),
            )
            .and_then(ReadOutcome::value),
        Some(Value::undefined())
    );
}

#[test]
fn wave13b_mega_table_missing_append_hits_invalidates_and_respects_extensibility_and_weak_expiry() {
    // 1. JS end-to-end: >16 distinct receiver shapes appending `.loc` and `"0"`
    //    at megamorphic `SetPropNamed` sites, prototype setter invalidation,
    //    and `Object.preventExtensions` / `Object.freeze` strict TypeError.
    let out = crate::eval(
        r#"
        "use strict";
        function stamp(o, v) {
            o.loc = v;
            return o.loc;
        }
        function makeShape(i) {
            let o = {};
            o["k" + i] = i;
            return o;
        }
        // Warm >16 distinct shapes so `stamp` transitions to Entries::Mega.
        let sum = 0;
        for (let pass = 0; pass < 3; pass++) {
            for (let i = 0; i < 20; i++) {
                sum += stamp(makeShape(i), i + pass);
            }
        }
        // Verify non-extensible and frozen objects reject megamorphic append.
        let nonExt = makeShape(0);
        Object.preventExtensions(nonExt);
        let nonExtErr = "none";
        try { stamp(nonExt, 1); } catch (e) { nonExtErr = e.name; }
        let frozen = makeShape(1);
        Object.freeze(frozen);
        let frozenErr = "none";
        try { stamp(frozen, 1); } catch (e) { frozenErr = e.name; }

        // Verify prototype setter invalidates megamorphic MissingAppend.
        let setterVal = 0;
        Object.defineProperty(Object.prototype, "loc", {
            set(v) { setterVal = v * 2; },
            get() { return setterVal; },
            configurable: true,
        });
        let afterProto = stamp(makeShape(2), 21);
        delete Object.prototype.loc;

        // Verify array-index-named megamorphic append updates own-index flag.
        function stampZero(o, v) { o["0"] = v; return o["0"]; }
        let idxSum = 0;
        for (let pass = 0; pass < 2; pass++) {
            for (let i = 0; i < 16; i++) {
                let o = makeShape(i);
                idxSum += stampZero(o, i);
            }
        }
        [sum, nonExtErr, frozenErr, afterProto, setterVal, idxSum].join("|");
        "#,
    );
    assert_eq!(
        out,
        Ok(Value::string("630|TypeError|TypeError|42|42|240".into()))
    );

    // 2. Direct MegaTable Weak<Layout> expiry: once all owners of `L_after` drop,
    //    `MissingAppend` misses cleanly without pinning or panicking.
    let domain = AtomDomain::new();
    let _owner = crate::value::layout::PropertyOwner::new(domain.clone());
    let key_loc = domain.intern("loc");
    let base_holder = ObjectRef::new(HashMap::new(), &domain);
    base_holder.set("tag".into(), Value::number(1.0));
    base_holder.with_named_mut(crate::value::layout::NamedStore::materialize_layout);
    let before_id = base_holder.with_named(|s| s.layout_id());

    let (after_weak, is_index) = {
        let ephemeral = ObjectRef::new(HashMap::new(), &domain);
        ephemeral.set("tag".into(), Value::number(1.0));
        ephemeral.set("loc".into(), Value::number(99.0));
        let (bid, weak, idx) = ephemeral
            .with_named(|s| s.mega_append_plan(&key_loc, 1))
            .expect("mega append plan");
        assert_eq!(bid, before_id);
        assert!(!idx);
        (weak, idx)
    };
    // Record MissingAppend; note `ephemeral` is already dropped so `after_weak` may
    // be expired (unless kept in transition cache). Clear transition cache pressure
    // isn't needed to test direct expired Weak::new():
    domain.mega_record(
        before_id,
        0,
        &key_loc,
        crate::property::mega_cache::MegaAdmission::MissingAppend {
            slot: 1,
            after: std::rc::Weak::new(),
            is_index,
            validity: None,
        },
    );
    let _ = after_weak;
    let probe_obj = ObjectRef::new(HashMap::new(), &domain);
    probe_obj.set("tag".into(), Value::number(1.0));
    probe_obj.with_named_mut(crate::value::layout::NamedStore::materialize_layout);
    assert!(!domain.mega_write_linked_shared(&probe_obj, &key_loc, &Value::number(7.0)));
    assert_eq!(probe_obj.get("loc"), None);
    let err_val = domain
        .mega_write_linked_owned(&probe_obj, &key_loc, Value::number(7.0))
        .expect_err("expired weak layout must miss cleanly");
    assert_eq!(err_val, Value::number(7.0));
    assert_eq!(probe_obj.get("loc"), None);
}
