//! Unit tests for the object representation.
//!
//! Split out of `object.rs`, which holds the representation itself: the
//! property storage kinds, the slot and shape accessors, and the ordinary
//! object protocol. The tests are about the same subject but are not part of
//! reading it.

use std::{collections::HashMap, mem, rc::Rc};

use super::{ObjectData, ObjectLiteralShape, ObjectRef, OwnDataPropertyWrite};
use crate::{Property, Value};

#[test]
fn array_index_keys_accept_only_canonical_decimal_spellings() {
    use super::array_index_property_key as parse;
    assert_eq!(parse("0"), Some(0));
    assert_eq!(parse("7"), Some(7));
    assert_eq!(parse("4294967294"), Some(u32::MAX - 1));
    // `u32::MAX` is the length bound, never an index.
    assert_eq!(parse("4294967295"), None);
    assert_eq!(parse("4294967296"), None);
    // Non-canonical spellings name ordinary string properties instead.
    assert_eq!(parse(""), None);
    assert_eq!(parse("00"), None);
    assert_eq!(parse("01"), None);
    assert_eq!(parse("+1"), None);
    assert_eq!(parse("-1"), None);
    assert_eq!(parse(" 1"), None);
    assert_eq!(parse("1 "), None);
    assert_eq!(parse("1.0"), None);
    assert_eq!(parse("1e2"), None);
    assert_eq!(parse("0x1"), None);
    assert_eq!(parse("99999999999"), None);
}

#[test]
fn cloned_object_is_a_pointer_sized_shared_handle() {
    let domain = crate::property::atom::AtomDomain::new();
    let object = ObjectRef::new(HashMap::new(), &domain);
    let cloned = object.clone();

    assert!(object.ptr_eq(&cloned));
    assert!(object.ptr_eq(&cloned));
    assert_eq!(
        mem::size_of::<ObjectRef>(),
        mem::size_of::<Rc<ObjectData>>()
    );
}

#[test]
fn ordinary_object_keeps_cold_state_unallocated() {
    let domain = crate::property::atom::AtomDomain::new();
    let object = ObjectRef::new_ordered(
        vec![
            ("a".to_owned(), Value::number(1.0)),
            ("b".to_owned(), Value::number(2.0)),
        ],
        &domain,
    );

    assert_eq!(object.get("a"), Some(Value::number(1.0)));
    assert!(object.own_property_symbols().is_empty());
    assert!(object.own_to_string_tag().is_none());
    assert!(object.0.cold.get().is_none());
    #[cfg(all(target_pointer_width = "64", not(feature = "portable-value")))]
    assert_eq!(mem::size_of::<ObjectData>(), 88);
    #[cfg(any(not(target_pointer_width = "64"), feature = "portable-value"))]
    assert_eq!(mem::size_of::<ObjectData>(), 96);
}

#[test]
fn ordinary_object_enters_dictionary_above_shared_shape_width() {
    let domain = crate::property::atom::AtomDomain::new();
    let object = ObjectRef::new(HashMap::new(), &domain);

    for index in 0..128 {
        object.set(format!("field{index}"), Value::number(index as f64));
    }

    let dynamic_index = 128;
    object.set(
        format!("field{dynamic_index}"),
        Value::number(dynamic_index as f64),
    );

    assert_eq!(
        object.own_property_names(),
        (0..=128)
            .map(|index| format!("field{index}"))
            .collect::<Vec<_>>()
    );
}

#[test]
fn ordinary_object_retains_shared_static_property_key() {
    let domain = crate::property::atom::AtomDomain::new();
    let object = ObjectRef::new(HashMap::new(), &domain);
    let key: Rc<str> = Rc::from("field");

    object.set_shared_key(Rc::clone(&key), Value::number(1.0));

    assert_eq!(object.get("field"), Some(Value::number(1.0)));
}

#[test]
fn small_object_removal_preserves_property_order() {
    let domain = crate::property::atom::AtomDomain::new();
    let object = ObjectRef::new(HashMap::new(), &domain);
    object.set("first".to_owned(), Value::number(1.0));
    object.set("second".to_owned(), Value::number(2.0));
    object.set("third".to_owned(), Value::number(3.0));

    assert!(object.delete_own_property("second"));
    object.set("second".to_owned(), Value::number(4.0));

    assert_eq!(object.own_property_names(), ["first", "third", "second"]);
}

#[test]
fn small_object_enumerates_indices_before_strings() {
    let domain = crate::property::atom::AtomDomain::new();
    let object = ObjectRef::new(HashMap::new(), &domain);
    object.set("10".to_owned(), Value::number(10.0));
    object.set("label".to_owned(), Value::number(0.0));
    object.set("2".to_owned(), Value::number(2.0));

    assert_eq!(object.own_property_names(), ["2", "10", "label"]);
}

#[test]
fn existing_own_data_write_updates_or_rejects_without_slow_path() {
    let domain = crate::property::atom::AtomDomain::new();
    let object = ObjectRef::new_ordered(vec![("writable".to_owned(), Value::number(1.0))], &domain);
    object.define_property(
        "readonly".to_owned(),
        Property::data(Value::number(2.0), true, false, true),
    );

    assert!(matches!(
        object.write_existing_own_data_property("writable", &Value::number(3.0)),
        OwnDataPropertyWrite::Written
    ));
    assert_eq!(object.get("writable"), Some(Value::number(3.0)));
    assert!(matches!(
        object.write_existing_own_data_property("readonly", &Value::number(4.0)),
        OwnDataPropertyWrite::ReadOnly
    ));
    assert_eq!(object.get("readonly"), Some(Value::number(2.0)));
    assert!(matches!(
        object.write_existing_own_data_property("missing", &Value::number(5.0)),
        OwnDataPropertyWrite::NeedsSlowPath
    ));
}

#[test]
fn literal_data_writes_preserve_slots_until_descriptor_mutation() {
    let domain = crate::property::atom::AtomDomain::new();
    let shape = ObjectLiteralShape::new(vec!["a".into(), "b".into()]);
    let object = ObjectRef::with_literal_pair(
        shape,
        [Value::number(1.0), Value::number(2.0)],
        None,
        &domain,
    );

    assert!(matches!(
        object.write_existing_own_data_property("a", &Value::number(3.0)),
        OwnDataPropertyWrite::Written
    ));
    assert_eq!(object.get("a"), Some(Value::number(3.0)));

    object.define_property(
        "a".to_owned(),
        Property::data(Value::number(4.0), false, false, true),
    );

    let descriptor = object.own_property("a").expect("defined property");
    assert_eq!(descriptor.value, Value::number(4.0));
    assert!(!descriptor.enumerable);
    assert!(!descriptor.writable);
}

#[test]
fn module_namespace_own_data_write_stays_on_slow_path() {
    let domain = crate::property::atom::AtomDomain::new();
    let object = ObjectRef::new_ordered(vec![("exported".to_owned(), Value::number(1.0))], &domain);
    object.mark_module_namespace_exotic();

    assert!(matches!(
        object.write_existing_own_data_property("exported", &Value::number(2.0)),
        OwnDataPropertyWrite::NeedsSlowPath
    ));
    assert_eq!(object.get("exported"), Some(Value::number(1.0)));
}

/// A literal's shared shape identifies its layout, so a value overwritten in
/// place keeps the cached slot valid; redefining the slot as an accessor is
/// what invalidates it.
#[test]
fn literal_slot_survives_value_writes_and_misses_on_accessors() {
    let domain = crate::property::atom::AtomDomain::new();
    let shape = ObjectLiteralShape::new(vec!["a".into(), "b".into()]);
    let object = ObjectRef::with_literal_pair(
        shape,
        [Value::number(1.0), Value::number(2.0)],
        None,
        &domain,
    );
    let (cached_shape, slot) = object.layout_data_slot("b").expect("literal slot");
    assert_eq!(slot, 1);
    assert!(matches!(
        object.write_existing_own_data_property("b", &Value::number(5.0)),
        OwnDataPropertyWrite::Written
    ));
    assert_eq!(
        object.layout_data_slot_value(&cached_shape, slot),
        Some(Value::number(5.0))
    );
    assert!(object.layout_data_slot("b").is_some());

    object.define_property(
        "b".to_owned(),
        Property::accessor(Some(Value::undefined()), None, true, true),
    );
    assert_eq!(object.layout_data_slot_value(&cached_shape, slot), None);
    assert!(object.layout_data_slot("b").is_none());
}

#[test]
fn dictionary_keeps_order_values_and_slots_across_a_removal() {
    let domain = crate::property::atom::AtomDomain::new();
    let object = ObjectRef::with_prototype(HashMap::new(), None, &domain);
    let count = 132;
    for index in 0..count {
        object.set(format!("k{index}"), Value::number(index as f64));
    }
    let last = format!("k{}", count - 1);
    assert_eq!(object.any_storage_data_slot(&last), Some(count - 1));
    let layout = object.layout_revision();
    assert!(object.delete_own_property("k2"));
    assert_ne!(object.layout_revision(), layout);
    // The last property moved into the removed slot; the order is unchanged.
    assert_eq!(object.any_storage_data_slot(&last), Some(2));
    assert_eq!(object.get(&last), Some(Value::number((count - 1) as f64)));
    let expected: Vec<String> = (0..count)
        .filter(|&index| index != 2)
        .map(|index| format!("k{index}"))
        .collect();
    assert_eq!(object.own_property_names(), expected);
    assert!(matches!(
        object.with_named_mut(|store| store.replace_data(2, Value::number(-1.0))),
        Some(true)
    ));
    assert_eq!(object.get(&last), Some(Value::number(-1.0)));
}

#[test]
fn ordinary_creation_paths_share_surrogate_pair_key_identity() {
    let domain = crate::property::atom::AtomDomain::new();
    let literal = crate::JsString::from("😀");
    let mut built = crate::JsString::from_code_unit(0xD83D);
    built.append_in_place(&crate::JsString::from_code_unit(0xDE00));
    let small = ObjectRef::new(HashMap::new(), &domain);
    let dynamic = ObjectRef::new(HashMap::new(), &domain);
    for index in 0..13 {
        dynamic.set(format!("p{index}"), Value::undefined());
    }
    let shaped = ObjectRef::with_literal_properties(
        ObjectLiteralShape::new(vec![literal.clone()]),
        vec![Value::number(0.0)],
        None,
        &domain,
    );
    let pair = ObjectRef::with_literal_pair(
        ObjectLiteralShape::new(vec![literal.clone(), "other".into()]),
        [Value::number(0.0), Value::undefined()],
        None,
        &domain,
    );

    for object in [small, dynamic, shaped, pair] {
        for (stored, queried) in [(&literal, &built), (&built, &literal)] {
            object.set_js_string(stored, Value::number(1.0));
            assert_eq!(object.get_js(queried), Some(Value::number(1.0)));
            object.set_js_string(queried, Value::number(2.0));
            assert_eq!(object.get_js(stored), Some(Value::number(2.0)));
            assert_eq!(
                object
                    .own_property_names()
                    .iter()
                    .filter(|key| *key == &literal)
                    .count(),
                1
            );
        }
    }
}

#[test]
fn explicit_host_order_is_validated_before_key_creation() {
    let domain = crate::property::atom::AtomDomain::new();
    let make = || {
        HashMap::from([
            ("a".to_owned(), Value::number(1.0)),
            ("b".to_owned(), Value::number(2.0)),
        ])
    };
    assert!(
        ObjectRef::with_property_order(make(), vec!["a".into(), "a".into()], None, &domain)
            .is_err()
    );
    assert_eq!(domain.created_count(), 0);
    let object =
        ObjectRef::with_property_order(make(), vec!["b".into(), "a".into()], None, &domain)
            .unwrap();
    assert_eq!(object.own_property_names(), ["b", "a"]);
}

#[test]
fn string_virtual_indices_do_not_intern_or_materialize_on_reads() {
    let domain = crate::property::atom::AtomDomain::new();
    let object = ObjectRef::new(HashMap::new(), &domain);
    object.set_string_data("a😀".into());
    object.defer_string_indices();
    let count = domain.created_count();
    assert_eq!(object.get("0"), Some(Value::string("a".into())));
    assert!(object.own_property("1").is_some());
    assert_eq!(object.own_property_keys(), ["0", "1", "2"]);
    assert_eq!(object.0.properties.borrow().len(), 0);
    assert_eq!(domain.created_count(), count);
    assert!(!object.delete_own_property("0"));
}

#[cfg(feature = "perf-counters")]
#[test]
fn ordinary_constructor_append_hit_uses_one_probe_and_no_interns_or_copies() {
    let owner = crate::value::layout::PropertyOwner::new(crate::property::atom::AtomDomain::new());
    let first = ObjectRef::new(HashMap::new(), owner.domain());
    first.set("x".into(), Value::number(1.0));
    let second = ObjectRef::new(HashMap::new(), owner.domain());
    let before = crate::diagnostics::counters().unwrap();
    second.set("x".into(), Value::number(2.0));
    let after = crate::diagnostics::counters().unwrap();
    assert_eq!(after.property_id_probes - before.property_id_probes, 1);
    assert_eq!(after.property_key_interns - before.property_key_interns, 0);
    assert_eq!(
        after.property_shape_field_copies - before.property_shape_field_copies,
        0
    );
    assert_eq!(
        after.property_transition_hits - before.property_transition_hits,
        1
    );
}

#[test]
fn nonextensible_receiver_still_calls_an_inherited_setter() {
    assert_eq!(
        crate::eval(
            "let hit = 0; let parent = { set x(v) { hit = v; } }; let child = Object.create(parent); Object.preventExtensions(child); child.x = 7; hit;"
        ),
        Ok(Value::number(7.0))
    );
}

#[test]
fn construction_routes_share_a_layout_only_after_prototypes_match() {
    let crate::ValueOwned::Array(values) = (crate::eval("function C() { this.a = 1; this.b = 2; } class K { a = 3; b = 4; } const n = Object.create(null); n.a = 5; n.b = 6; [new C(), new K(), JSON.parse('{\"a\":7,\"b\":8}'), {a:9,b:10}, n];").unwrap()).into_owned() else { panic!("expected objects"); };
    let mut layouts = Vec::new();
    for index in 0..values.len() {
        let Some(object) = values.get(index).unwrap().into_object() else {
            panic!("expected ordinary object");
        };
        assert_eq!(object.own_property_names(), ["a", "b"]);
        layouts.push(object.layout_data_slot("a").unwrap().0);
    }
    assert!(Rc::ptr_eq(&layouts[2], &layouts[3]));
    assert!(!Rc::ptr_eq(&layouts[0], &layouts[2]));
    assert!(!Rc::ptr_eq(&layouts[1], &layouts[2]));
    assert!(!Rc::ptr_eq(&layouts[4], &layouts[2]));
    let Some(reference) = values.get(2).unwrap().into_object() else {
        unreachable!()
    };
    for index in 0..values.len() {
        let Some(object) = values.get(index).unwrap().into_object() else {
            unreachable!()
        };
        object
            .set_prototype_slot(reference.prototype_slot())
            .unwrap();
        assert!(Rc::ptr_eq(
            &reference.layout_data_slot("a").unwrap().0,
            &object.layout_data_slot("a").unwrap().0
        ));
    }
}

#[test]
fn ordered_host_input_preserves_duplicates_and_observable_insertion_order() {
    let domain = crate::property::atom::AtomDomain::new();
    let object = ObjectRef::new_ordered(
        vec![
            ("value".into(), Value::number(1.0)),
            ("done".into(), Value::boolean(false)),
            ("value".into(), Value::number(2.0)),
        ],
        &domain,
    );
    assert_eq!(object.own_property_names(), ["value", "done"]);
    assert_eq!(object.get("value"), Some(Value::number(2.0)));
}

#[test]
fn string_data_cannot_be_forged_or_overwritten_by_an_ordinary_key() {
    let object = ObjectRef::new(HashMap::new(), &crate::property::atom::AtomDomain::new());
    object.set("\0StringData".into(), Value::string("forged".into()));
    assert!(object.string_data().is_none());
    object.set_string_data("actual".into());
    object.set("\0StringData".into(), Value::string("changed".into()));
    assert_eq!(object.string_data().unwrap(), "actual");
    assert_eq!(object.own_property_names(), ["\0StringData"]);
}

#[test]
fn string_payload_keeps_optional_general_extension_identity() {
    let domain = crate::property::atom::AtomDomain::new();
    let object = ObjectRef::new(HashMap::new(), &domain);
    object.set_string_data("one".into());
    assert!(object.0.cold_if_present().is_none());
    object.set_to_string_tag("kept");
    let general = object.0.cold_if_present().unwrap();
    object.set_string_data("two".into());
    assert_eq!(object.string_data().unwrap(), "two");
    assert!(std::ptr::eq(general, object.0.cold_if_present().unwrap()));
}

#[test]
fn prototype_cycle_checks_walk_deep_chains_without_recursion() {
    use crate::Prototype;
    let domain = crate::property::atom::AtomDomain::new();
    let root = ObjectRef::new(HashMap::new(), &domain);
    let mut head = root.clone();
    for _ in 0..16_000 {
        head = ObjectRef::with_prototype(HashMap::new(), Some(head), &domain);
    }
    assert!(Prototype::Object(head.clone()).would_cycle(&root));
    assert!(!Prototype::Object(head).would_cycle(&ObjectRef::new(HashMap::new(), &domain)));
}

#[test]
fn cycle_walk_terminates_for_host_created_cycles_and_still_finds_targets() {
    use crate::Prototype;
    let domain = crate::property::atom::AtomDomain::new();
    let a = ObjectRef::new(HashMap::new(), &domain);
    let b = ObjectRef::with_prototype(HashMap::new(), Some(a.clone()), &domain);
    // Bypass the JS cycle-rejecting API solely to prove walk termination.
    a.with_named_mut(|s| s.set_prototype(Some(Prototype::Object(b.clone()))));
    let unrelated = ObjectRef::new(HashMap::new(), &domain);
    assert!(!Prototype::Object(a.clone()).would_cycle(&unrelated));
    assert!(Prototype::Object(a.clone()).would_cycle(&b));
    a.with_named_mut(|s| s.set_prototype(None));
    b.with_named_mut(|s| s.set_prototype(None));
}

#[test]
fn shared_slot_by_id_ref_and_poly_writes_handle_all_value_transitions_and_guards() {
    use super::{POLY_NON_OWN_BIT, POLY_READONLY_BIT, POLY_WRITABLE_BIT};
    let domain = crate::property::atom::AtomDomain::new();
    let other_domain = crate::property::atom::AtomDomain::new();
    let _owner = crate::value::layout::PropertyOwner::new(domain.clone());
    let _other_owner = crate::value::layout::PropertyOwner::new(other_domain.clone());

    let obj = ObjectRef::new_ordered(
        vec![
            ("a".to_owned(), Value::number(1.0)),
            ("b".to_owned(), Value::boolean(false)),
        ],
        &domain,
    );
    let obj_id = obj.with_named(|s| s.layout_id().get());
    assert_ne!(obj_id, 0);

    // 1. Monomorphic ref write: Number -> Number (including -0.0 and NaN)
    assert!(obj.write_shared_slot_by_id_ref(&domain, obj_id, 0, &Value::number(-0.0)));
    assert!(
        obj.get("a")
            .unwrap()
            .as_number()
            .unwrap()
            .is_sign_negative()
    );
    assert!(obj.write_shared_slot_by_id_ref(&domain, obj_id, 0, &Value::number(f64::NAN)));
    assert!(obj.get("a").unwrap().as_number().unwrap().is_nan());
    assert!(obj.write_shared_slot_by_id_ref(&domain, obj_id, 0, &Value::number(42.5)));
    assert_eq!(obj.get("a"), Some(Value::number(42.5)));

    // 2. Immediate <-> Immediate / Number transitions (zero heap traffic)
    assert!(obj.write_shared_slot_by_id_ref(&domain, obj_id, 0, &Value::undefined()));
    assert_eq!(obj.get("a"), Some(Value::undefined()));
    assert!(obj.write_shared_slot_by_id_ref(&domain, obj_id, 0, &Value::null()));
    assert_eq!(obj.get("a"), Some(Value::null()));
    assert!(obj.write_shared_slot_by_id_ref(&domain, obj_id, 0, &Value::boolean(true)));
    assert_eq!(obj.get("a"), Some(Value::boolean(true)));
    assert!(obj.write_shared_slot_by_id_ref(&domain, obj_id, 0, &Value::number(7.0)));
    assert_eq!(obj.get("a"), Some(Value::number(7.0)));

    // 3. Number -> Heap, Heap -> Heap, Heap -> Number transitions
    let heap_str = Value::string("hello".into());
    let heap_obj = Value::object(ObjectRef::new(HashMap::new(), &domain));
    assert!(obj.write_shared_slot_by_id_ref(&domain, obj_id, 0, &heap_str));
    assert_eq!(obj.get("a"), Some(heap_str.clone()));
    assert!(obj.write_shared_slot_by_id_ref(&domain, obj_id, 0, &heap_obj));
    assert!(obj.get("a").unwrap().same_value(&heap_obj));
    assert!(obj.write_shared_slot_by_id_ref(&domain, obj_id, 0, &Value::number(99.0)));
    assert_eq!(obj.get("a"), Some(Value::number(99.0)));

    // 4. Layout ID mismatch and foreign domain mismatch reject without mutation
    assert!(!obj.write_shared_slot_by_id_ref(&domain, obj_id + 1, 0, &Value::number(0.0)));
    assert!(!obj.write_shared_slot_by_id_ref(&other_domain, obj_id, 0, &Value::number(0.0)));
    assert_eq!(obj.get("a"), Some(Value::number(99.0)));

    // 5. Prototype-mode invalidation via prepare_guarded_write:
    //    first write invalidates an armed structural dependency immediately,
    //    and four writes retire prototype value stability.
    let child = ObjectRef::with_prototype(HashMap::new(), Some(obj.clone()), &domain);
    let dep = crate::value::named::NamedTarget::Object(&child)
        .chain_dependency()
        .expect("armed prototype dependency");
    assert!(dep.is_valid());
    assert!(obj.with_named(|s| s.prototype_values_stable()));
    assert!(obj.write_shared_slot_by_id_ref(&domain, obj_id, 0, &Value::number(123.0)));
    assert!(!dep.is_valid());
    for n in [124.0, 125.0, 126.0] {
        assert!(obj.write_shared_slot_by_id_ref(&domain, obj_id, 0, &Value::number(n)));
    }
    assert!(!obj.with_named(|s| s.prototype_values_stable()));
    assert_eq!(obj.get("a"), Some(Value::number(126.0)));

    // 6. Polymorphic ref & owned writes: Writable, ReadOnly, NonOwn, and Layout mismatch
    let ro = ObjectRef::new(HashMap::new(), &domain);
    ro.define_property(
        "a".to_owned(),
        Property::data(Value::number(5.0), true, false, true),
    );
    let ro_id = ro.with_named(|s| s.layout_id().get());
    let non_own = ObjectRef::new_ordered(vec![("z".to_owned(), Value::number(1.0))], &domain);
    let non_own_id = non_own.with_named(|s| s.layout_id().get());

    let layout_ids = [obj_id, ro_id, non_own_id, 0];
    let slots = [POLY_WRITABLE_BIT, POLY_READONLY_BIT, POLY_NON_OWN_BIT, 0];

    // Writable way: Number -> Number, Number -> Bool -> Heap -> Number
    assert!(matches!(
        obj.write_poly_shared_slot_by_id_ref(&domain, &layout_ids, &slots, &Value::number(321.0)),
        Some(OwnDataPropertyWrite::Written)
    ));
    assert_eq!(obj.get("a"), Some(Value::number(321.0)));
    assert!(matches!(
        obj.write_poly_shared_slot_by_id_ref(&domain, &layout_ids, &slots, &Value::boolean(false)),
        Some(OwnDataPropertyWrite::Written)
    ));
    assert_eq!(obj.get("a"), Some(Value::boolean(false)));
    assert!(matches!(
        obj.write_poly_shared_slot_by_id_ref(&domain, &layout_ids, &slots, &heap_str),
        Some(OwnDataPropertyWrite::Written)
    ));
    assert_eq!(obj.get("a"), Some(heap_str.clone()));
    assert!(matches!(
        obj.write_poly_shared_slot_by_id_ref(&domain, &layout_ids, &slots, &Value::number(12.0)),
        Some(OwnDataPropertyWrite::Written)
    ));
    assert_eq!(obj.get("a"), Some(Value::number(12.0)));

    // ReadOnly way reports ReadOnly and leaves slot untouched
    assert!(matches!(
        ro.write_poly_shared_slot_by_id_ref(&domain, &layout_ids, &slots, &Value::number(888.0)),
        Some(OwnDataPropertyWrite::ReadOnly)
    ));
    assert_eq!(ro.get("a"), Some(Value::number(5.0)));

    // NonOwn way and foreign domain miss cleanly
    assert!(
        non_own
            .write_poly_shared_slot_by_id_ref(&domain, &layout_ids, &slots, &Value::number(1.0))
            .is_none()
    );
    assert!(
        obj.write_poly_shared_slot_by_id_ref(
            &other_domain,
            &layout_ids,
            &slots,
            &Value::number(1.0)
        )
        .is_none()
    );

    // Owned mono & poly writes: primitive -> heap, heap -> primitive, mismatch restores value
    assert!(
        obj.write_shared_slot_by_id_owned(&domain, obj_id, 0, Value::undefined())
            .is_ok()
    );
    assert!(
        obj.write_shared_slot_by_id_owned(&domain, obj_id, 0, heap_str.clone())
            .is_ok()
    );
    assert_eq!(obj.get("a"), Some(heap_str.clone()));
    assert!(
        obj.write_poly_shared_slot_by_id_owned(&domain, &layout_ids, &slots, Value::null())
            .is_ok()
    );
    assert_eq!(obj.get("a"), Some(Value::null()));
    let returned = ro
        .write_poly_shared_slot_by_id_owned(&domain, &layout_ids, &slots, Value::number(77.0))
        .unwrap_err();
    assert_eq!(returned, Value::number(77.0));
    assert_eq!(ro.get("a"), Some(Value::number(5.0)));
}

#[test]
fn lazy_gc_registration_defers_leaf_objects_and_registers_on_cycle_edges() {
    let rt = crate::Runtime::new();
    let realm = rt.main_realm();
    let atoms = realm.raw_realm_for_test().atoms().clone();

    // Pure primitive object literals stay unregistered in `GcWeakLists::objects`.
    let leaf = realm
        .eval(r#"({ a: 1, b: "ok", c: true, d: null, e: undefined, f: 10n })"#)
        .unwrap();
    let leaf_obj = leaf.as_object().expect("leaf object");
    assert!(
        !leaf_obj.is_gc_registered(),
        "primitive-only literal object should defer GC weak-bucket registration"
    );

    // Pair literal with primitives stays unregistered; pair literal with object registers.
    let pair_prim = realm.eval(r#"({ status: "valid", value: 42 })"#).unwrap();
    assert!(!pair_prim.as_object().unwrap().is_gc_registered());
    let pair_obj = realm.eval(r#"({ status: "valid", value: {} })"#).unwrap();
    assert!(pair_obj.as_object().unwrap().is_gc_registered());

    // Writing a cycle-capable value through IC/property store registers lazily,
    // and resulting cycles are reclaimed by GC.
    let promoted = realm
        .eval(
            r#"
            function makeLeaf(n) {
                const o = { x: n, y: "str" };
                return o;
            }
            let a = makeLeaf(1);
            let b = makeLeaf(2);
            // Warm up primitive writes first, then attach an object edge.
            for (let i = 0; i < 8; i++) { a.x = i; }
            a.x = b;
            a;
            "#,
        )
        .unwrap();
    assert!(
        promoted.as_object().unwrap().is_gc_registered(),
        "writing an object into a leaf must lazily register it for cycle GC"
    );

    // End-to-end cycle created from initially-leaf objects is collected.
    realm
        .eval(
            r#"
            var __lazyWr = (function () {
                function Node(v) { this.v = v; this.next = null; }
                let n1 = new Node(1);
                let n2 = new Node(2);
                n1.next = n2;
                n2.next = n1;
                return new WeakRef(n1);
            })();
            "#,
        )
        .unwrap();
    let reclaimed = rt.collect_garbage();
    assert!(reclaimed >= 2, "expected cycle reclaimed, got {reclaimed}");
    assert_eq!(realm.eval("__lazyWr.deref()"), Ok(Value::undefined()));
    drop(promoted);
    drop(pair_obj);
    drop(pair_prim);
    drop(leaf);

    // Host-held unregistered leaf object outliving `Runtime` still tears down
    // the orphaned domain when the host finally drops it.
    let host_leaf = realm.eval(r#"({ id: 7, tag: "orphan" })"#).unwrap();
    assert!(!host_leaf.as_object().unwrap().is_gc_registered());
    let realm_weak = std::rc::Rc::downgrade(realm.raw_realm_for_test());
    drop(atoms);
    drop(rt);
    assert!(
        realm_weak.upgrade().is_some(),
        "host-held leaf object keeps its prototype/realm alive until dropped"
    );
    drop(host_leaf);
    assert!(
        realm_weak.upgrade().is_none(),
        "dropping the last host-held unregistered leaf must reclaim orphaned realm"
    );
}
