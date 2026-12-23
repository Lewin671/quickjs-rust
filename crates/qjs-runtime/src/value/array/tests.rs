use std::{mem, rc::Rc};

use super::{ArrayData, ArrayRef, MAX_DENSE_STORAGE_LENGTH};
use crate::{Property, Value};

#[test]
fn cloned_array_is_a_pointer_sized_shared_handle() {
    eprintln!(
        "S2 sizes: ArrayData={} ArrayColdData={}",
        mem::size_of::<ArrayData>(),
        mem::size_of::<super::ArrayColdData>()
    );
    assert_eq!(mem::size_of::<ArrayData>(), 56);
    assert_eq!(mem::size_of::<super::ArrayColdData>(), 40);
    let array = ArrayRef::new_in_domain(&crate::property::atom::AtomDomain::new(), Vec::new());
    let cloned = array.clone();

    assert!(array.ptr_eq(&cloned));
    assert!(array.ptr_eq(&cloned));
    assert_eq!(mem::size_of::<ArrayRef>(), mem::size_of::<Rc<ArrayData>>());
}

#[test]
fn distinct_dense_write_leases_fail_closed_for_aliases_and_borrow_conflicts() {
    let first = ArrayRef::new_in_domain(
        &crate::property::atom::AtomDomain::new(),
        vec![Value::number(1.0)],
    );
    let second = ArrayRef::new_in_domain(
        &crate::property::atom::AtomDomain::new(),
        vec![Value::number(2.0)],
    );

    let mut invoked = false;
    assert!(
        ArrayRef::with_distinct_dense_writable_elements(&[first.clone(), first.clone()], |_| {
            invoked = true
        },)
        .is_none()
    );
    assert!(!invoked);

    let held_lease = second.0.elements.borrow_mut();
    assert!(
        ArrayRef::with_distinct_dense_writable_elements(&[first.clone(), second.clone()], |_| {
            invoked = true
        },)
        .is_none()
    );
    assert!(!invoked);
    drop(held_lease);
    assert!(first.0.elements.try_borrow_mut().is_ok());

    assert!(
        ArrayRef::with_distinct_dense_writable_elements(
            &[first.clone(), second.clone()],
            |elements| {
                elements[0][0] = Value::number(3.0);
                elements[1][0] = Value::number(5.0);
            },
        )
        .is_some()
    );
    assert_eq!(first.get(0), Some(Value::number(3.0)));
    assert_eq!(second.get(0), Some(Value::number(5.0)));
}

#[test]
fn dense_read_leases_allow_aliases_and_fail_closed_on_mutable_borrows() {
    let first = ArrayRef::new_in_domain(
        &crate::property::atom::AtomDomain::new(),
        vec![Value::number(1.0)],
    );
    let second = ArrayRef::new_in_domain(
        &crate::property::atom::AtomDomain::new(),
        vec![Value::number(2.0)],
    );

    assert_eq!(
        ArrayRef::with_dense_readable_element_sets(&[first.clone(), first.clone()], |elements| {
            elements[0][0].clone() == elements[1][0].clone()
        },),
        Some(true)
    );

    let held_lease = second.0.elements.borrow_mut();
    let mut invoked = false;
    assert!(
        ArrayRef::with_dense_readable_element_sets(&[first.clone(), second.clone()], |_| {
            invoked = true
        },)
        .is_none()
    );
    assert!(!invoked);
    drop(held_lease);
    assert!(second.0.elements.try_borrow_mut().is_ok());
}

#[test]
fn named_probes_leave_packed_arrays_without_cold_or_value_storage() {
    let array = ArrayRef::new_in_domain(
        &crate::property::atom::AtomDomain::new(),
        vec![Value::null()],
    );
    for _ in 0..1000 {
        assert!(array.with_named(|s| s.is_none()));
        let target = crate::value::named::NamedTarget::Array(&array);
        assert_eq!(
            target.probe_js(&crate::JsString::from("indexOf"), None),
            crate::value::named::Probe::Missing
        );
    }
    assert!(array.0.cold.get().is_none());
    assert!(array.with_named(|store| store.is_none()));
}

#[test]
fn dense_array_keeps_cold_state_out_of_line() {
    let array_data_size = mem::size_of::<ArrayData>();
    assert!(
        array_data_size <= 56,
        "dense array header grew to {array_data_size} bytes"
    );

    let array = ArrayRef::new_in_domain(
        &crate::property::atom::AtomDomain::new(),
        vec![Value::number(1.0), Value::number(2.0), Value::number(3.0)],
    );
    assert!(array.0.cold.get().is_none());
    assert_eq!(array.get(2), Some(Value::number(3.0)));
    assert!(
        array.0.cold.get().is_none(),
        "dense reads must not allocate cold array state"
    );

    let no_hole_literal = ArrayRef::new_sparse_in_domain(
        &crate::property::atom::AtomDomain::new(),
        vec![Value::number(4.0)],
        Vec::new(),
    );
    assert_eq!(no_hole_literal.get(0), Some(Value::number(4.0)));
    assert!(
        no_hole_literal.0.cold.get().is_none(),
        "an array literal with no holes stays on the dense constructor path"
    );

    assert!(array.delete_index(1));
    assert!(array.0.cold.get().is_some());
    assert_eq!(array.get(1), None);
}

#[test]
fn direct_dense_index_read_only_checks_the_target_element() {
    let array = ArrayRef::new_in_domain(
        &crate::property::atom::AtomDomain::new(),
        vec![
            Value::number(11.0),
            Value::number(13.0),
            Value::number(17.0),
        ],
    );

    assert!(array.delete_index(1));
    array.define_property(
        "2".to_owned(),
        Property::data(Value::number(19.0), false, false, false),
    );
    assert!(!array.set(2, Value::number(23.0)));
    // Even if a dense slot were present alongside a cold descriptor, the
    // target-key guard must still reject the direct dense read.
    array.0.cold().holes.borrow_mut().remove(2);

    assert_eq!(array.direct_dense_index_value(0), Some(Value::number(11.0)));
    assert_eq!(array.direct_dense_index_value(1), None);
    assert_eq!(array.direct_dense_index_value(2), None);
    assert_eq!(array.direct_dense_index_value(3), None);
}

#[test]
fn dense_writable_lease_allows_existing_elements_on_sealed_arrays() {
    let array = ArrayRef::new_in_domain(
        &crate::property::atom::AtomDomain::new(),
        vec![Value::number(1.0), Value::number(2.0)],
    );
    array.seal();
    array.set_length_writable(false);

    assert_eq!(
        array.with_dense_writable_elements(|elements| {
            elements[1] = Value::number(3.0);
            elements.len()
        }),
        Some(2)
    );
    assert_eq!(array.get(1), Some(Value::number(3.0)));
}

#[test]
fn dense_writable_lease_rejects_frozen_sparse_and_special_elements() {
    let frozen = ArrayRef::new_in_domain(
        &crate::property::atom::AtomDomain::new(),
        vec![Value::number(1.0)],
    );
    frozen.freeze();
    assert!(frozen.with_dense_writable_elements(|_| ()).is_none());

    let sparse = ArrayRef::new_in_domain(
        &crate::property::atom::AtomDomain::new(),
        vec![Value::number(1.0), Value::number(2.0)],
    );
    assert!(sparse.delete_index(1));
    assert!(sparse.with_dense_writable_elements(|_| ()).is_none());

    let described = ArrayRef::new_in_domain(
        &crate::property::atom::AtomDomain::new(),
        vec![Value::number(1.0)],
    );
    described.define_property(
        "0".to_owned(),
        Property::data(Value::number(1.0), false, true, false),
    );
    assert!(described.with_dense_writable_elements(|_| ()).is_none());
}

#[test]
fn dense_writable_lease_fails_closed_on_borrow_conflict() {
    let array = ArrayRef::new_in_domain(
        &crate::property::atom::AtomDomain::new(),
        vec![Value::number(1.0)],
    );
    let outstanding_read = array.0.elements.borrow();
    assert!(array.with_dense_writable_elements(|_| ()).is_none());
    drop(outstanding_read);
    assert!(array.with_dense_writable_elements(|_| ()).is_some());
}

#[test]
fn dense_index_store_allows_holes_below_a_non_writable_length_only() {
    let array = ArrayRef::new_with_length_in_domain(&crate::property::atom::AtomDomain::new(), 2);
    array.set_length_writable(false);

    assert!(array.dense_index_store_eligible(0));
    assert!(array.dense_index_store_eligible(1));
    assert!(!array.dense_index_store_eligible(2));

    assert!(array.set(0, Value::number(7.0)));
    assert!(!array.set(2, Value::number(11.0)));
    assert_eq!(array.len(), 2);
    assert_eq!(array.get(0), Some(Value::number(7.0)));
    assert_eq!(array.get(2), None);
}

#[test]
fn hole_tail_append_lease_materializes_only_below_the_existing_length() {
    let writer = ArrayRef::new_with_length_in_domain(&crate::property::atom::AtomDomain::new(), 3);
    writer.set_length_writable(false);
    let source = ArrayRef::new_in_domain(
        &crate::property::atom::AtomDomain::new(),
        vec![Value::number(2.0), Value::number(3.0), Value::number(5.0)],
    );

    assert_eq!(
        ArrayRef::with_dense_hole_tail_append_and_readable_elements(
            &[source.clone(), writer.clone()],
            1,
            0,
            |writer, readable, logical_length| {
                assert_eq!(logical_length, 3);
                writer.extend(readable[0].iter().cloned());
                writer.len()
            },
        ),
        Some(3)
    );
    assert_eq!(writer.len(), 3);
    assert_eq!(writer.to_vec(), source.to_vec());
    assert!(!writer.is_length_writable());

    assert!(
        ArrayRef::with_dense_hole_tail_append_and_readable_elements(
            &[source, writer],
            1,
            3,
            |_, _, _| (),
        )
        .is_none()
    );
}

#[test]
fn hole_tail_append_lease_rejects_integrity_shape_and_descriptor_hazards() {
    let readable = ArrayRef::new_in_domain(
        &crate::property::atom::AtomDomain::new(),
        vec![Value::number(1.0)],
    );
    let invoke = |writer: ArrayRef, start_index| {
        let mut invoked = false;
        let result = ArrayRef::with_dense_hole_tail_append_and_readable_elements(
            &[readable.clone(), writer],
            1,
            start_index,
            |_, _, _| invoked = true,
        );
        (result, invoked)
    };

    let non_extensible =
        ArrayRef::new_with_length_in_domain(&crate::property::atom::AtomDomain::new(), 1);
    non_extensible.prevent_extensions();
    assert_eq!(invoke(non_extensible, 0), (None, false));

    let sealed = ArrayRef::new_with_length_in_domain(&crate::property::atom::AtomDomain::new(), 1);
    sealed.seal();
    assert_eq!(invoke(sealed, 0), (None, false));

    let frozen = ArrayRef::new_with_length_in_domain(&crate::property::atom::AtomDomain::new(), 1);
    frozen.freeze();
    assert_eq!(invoke(frozen, 0), (None, false));

    let sparse_prefix = ArrayRef::new_sparse_in_domain(
        &crate::property::atom::AtomDomain::new(),
        vec![Value::number(1.0), Value::undefined()],
        vec![1],
    );
    sparse_prefix.set_len(3);
    assert_eq!(invoke(sparse_prefix, 2), (None, false));

    let described =
        ArrayRef::new_with_length_in_domain(&crate::property::atom::AtomDomain::new(), 2);
    described.define_property(
        "0".to_owned(),
        Property::data(Value::number(7.0), false, true, true),
    );
    assert_eq!(invoke(described, 1), (None, false));

    let wrong_start =
        ArrayRef::new_with_length_in_domain(&crate::property::atom::AtomDomain::new(), 2);
    assert!(wrong_start.set(0, Value::number(1.0)));
    assert_eq!(invoke(wrong_start, 0), (None, false));

    let oversized = ArrayRef::new_with_length_in_domain(
        &crate::property::atom::AtomDomain::new(),
        MAX_DENSE_STORAGE_LENGTH + 1,
    );
    assert_eq!(invoke(oversized, MAX_DENSE_STORAGE_LENGTH), (None, false));
}

#[test]
fn hole_tail_append_lease_rejects_aliases_and_borrow_conflicts() {
    let writer = ArrayRef::new_with_length_in_domain(&crate::property::atom::AtomDomain::new(), 2);
    assert!(
        ArrayRef::with_dense_hole_tail_append_and_readable_elements(
            &[writer.clone(), writer.clone()],
            1,
            0,
            |_, _, _| (),
        )
        .is_none()
    );

    let readable = ArrayRef::new_in_domain(
        &crate::property::atom::AtomDomain::new(),
        vec![Value::number(1.0)],
    );
    let held_writer_read = writer.0.elements.borrow();
    assert!(
        ArrayRef::with_dense_hole_tail_append_and_readable_elements(
            &[readable.clone(), writer.clone()],
            1,
            0,
            |_, _, _| (),
        )
        .is_none()
    );
    drop(held_writer_read);

    let held_readable_write = readable.0.elements.borrow_mut();
    assert!(
        ArrayRef::with_dense_hole_tail_append_and_readable_elements(
            &[readable.clone(), writer.clone()],
            1,
            0,
            |_, _, _| (),
        )
        .is_none()
    );
    drop(held_readable_write);
}

#[test]
fn sparse_maximum_length_coexists_with_integrity_flags() {
    assert_eq!(
        crate::eval(
            "let a=new Array(4294967295);Object.defineProperty(a,'length',{writable:false});a[4294967294]=7;Object.freeze(a);a[4294967294]=8;a.length=1;a.length===4294967295 && a[4294967294]===7 && Object.isFrozen(a);"
        ),
        Ok(crate::Value::boolean(true))
    );
}

#[test]
fn holes_keep_the_seed_and_named_mutation_alone_forks_the_authority() {
    let domain = crate::property::atom::AtomDomain::new();
    let array = ArrayRef::new_in_domain(&domain, Vec::new());
    array.set_len(5);
    // Growing length leaves an implicit tail without initializing `cold`.
    assert!(array.0.cold.get().is_none());
    assert!(array.set(2, Value::number(2.0)));
    let cold = array.0.cold.get().unwrap();
    assert!(cold.named.get().is_none());
    assert!(
        array
            .0
            .seed
            .take()
            .map(|seed| {
                array.0.seed.set(Some(seed));
                true
            })
            .unwrap_or(false)
    );
    assert!(array.property("absent").is_none());
    assert!(array.own_property_symbols().is_empty());
    array.delete_property("absent");
    assert!(cold.named.get().is_none());
    assert!(array.try_overwrite_dense_index(2, &Value::number(3.0)));
    assert!(!array.try_overwrite_dense_index(1, &Value::number(4.0)));
    array.define_property("named".into(), Property::enumerable(Value::boolean(true)));
    assert!(cold.named.get().is_some());
    assert!(array.0.seed.take().is_none());
    assert_eq!(array.get(2), Some(Value::number(3.0)));
    assert_eq!(array.property("named").unwrap().value, Value::boolean(true));
}

#[test]
fn owned_dense_overwrites_ignore_other_holes_and_respect_live_descriptors() {
    let domain = crate::property::atom::AtomDomain::new();
    let array = ArrayRef::new_in_domain(&domain, vec![Value::number(1.0), Value::number(2.0)]);
    array.delete_index(0);
    array.prevent_extensions();
    assert!(array.try_overwrite_dense_index(1, &Value::number(-0.0)));
    assert!(array.get(1).unwrap().same_value(&Value::number(-0.0)));
    assert!(!array.try_overwrite_dense_index(0, &Value::number(3.0)));
    array.freeze();
    assert!(!array.try_overwrite_dense_index(1, &Value::number(4.0)));
    let other = ArrayRef::new_in_domain(&domain, vec![Value::number(1.0)]);
    other.define_property(
        "0".into(),
        Property::data(Value::number(5.0), true, false, true),
    );
    assert!(!other.try_overwrite_dense_index(0, &Value::number(6.0)));
}

#[test]
fn array_set_preserves_descriptors_and_reports_rejection() {
    let domain = crate::property::atom::AtomDomain::new();
    let array = ArrayRef::new_in_domain(
        &domain,
        vec![Value::number(1.0), Value::number(2.0), Value::number(3.0)],
    );
    array.define_property(
        "1".into(),
        Property::data(Value::number(20.0), false, true, false),
    );
    assert!(array.set(1, Value::number(21.0)));
    assert_eq!(array.get(1), None);
    let desc = array
        .property("1")
        .expect("described index stays in named store");
    assert_eq!(desc.value, Value::number(21.0));
    assert!(!desc.enumerable);
    assert!(desc.writable);
    assert!(!desc.configurable);

    array.define_property(
        "2".into(),
        Property::data(Value::number(30.0), true, false, true),
    );
    assert!(!array.set(2, Value::number(31.0)));
    assert_eq!(array.property("2").unwrap().value, Value::number(30.0));

    array.set_length_writable(false);
    assert!(!array.set(3, Value::number(4.0)));
    assert!(!array.set(MAX_DENSE_STORAGE_LENGTH + 5, Value::number(5.0)));
    assert_eq!(array.len(), 3);

    let sparse = ArrayRef::new_in_domain(&domain, Vec::new());
    let sparse_idx = MAX_DENSE_STORAGE_LENGTH + 7;
    sparse.define_property(
        sparse_idx.to_string(),
        Property::data(Value::number(1.0), false, true, false),
    );
    assert!(sparse.set(sparse_idx, Value::number(2.0)));
    let sparse_desc = sparse.property(&sparse_idx.to_string()).unwrap();
    assert_eq!(sparse_desc.value, Value::number(2.0));
    assert!(!sparse_desc.enumerable);
    assert!(!sparse_desc.configurable);

    sparse.prevent_extensions();
    assert!(sparse.set(sparse_idx, Value::number(3.0)));
    sparse.define_property(
        sparse_idx.to_string(),
        Property::data(Value::number(4.0), false, true, false),
    );
    assert_eq!(
        sparse.property(&sparse_idx.to_string()).unwrap().value,
        Value::number(4.0)
    );
    assert!(!sparse.set(0, Value::number(9.0)));
    assert!(!sparse.set(sparse_idx + 1, Value::number(9.0)));
    assert_eq!(sparse.len(), sparse_idx + 1);
}

#[test]
fn dense_and_sparse_constructors_preserve_storage_and_builtin_array_semantics() {
    let domain = crate::property::atom::AtomDomain::new();

    let dense = ArrayRef::new_in_domain(&domain, vec![Value::number(1.0), Value::number(2.0)]);
    assert!(dense.0.cold.get().is_none());
    assert_eq!(dense.len(), 2);
    assert_eq!(dense.get(0), Some(Value::number(1.0)));
    assert_eq!(dense.get(1), Some(Value::number(2.0)));

    let empty_len = ArrayRef::new_with_length_in_domain(&domain, 4);
    assert!(empty_len.0.cold.get().is_none());
    assert_eq!(empty_len.len(), 4);
    assert_eq!(empty_len.get(0), None);
    assert_eq!(empty_len.get(3), None);

    let no_holes_sparse = ArrayRef::new_sparse_in_domain(
        &domain,
        vec![Value::number(10.0), Value::number(20.0)],
        Vec::new(),
    );
    assert!(no_holes_sparse.0.cold.get().is_none());
    assert_eq!(no_holes_sparse.get(1), Some(Value::number(20.0)));

    let all_holes_sparse = ArrayRef::new_sparse_in_domain(
        &domain,
        vec![Value::undefined(), Value::undefined(), Value::undefined()],
        vec![0, 1, 2],
    );
    assert!(all_holes_sparse.0.cold.get().is_none());
    assert_eq!(all_holes_sparse.len(), 3);
    assert_eq!(all_holes_sparse.get(0), None);
    assert_eq!(all_holes_sparse.get(2), None);

    let partial_holes = ArrayRef::new_sparse_in_domain(
        &domain,
        vec![Value::number(1.0), Value::undefined(), Value::number(3.0)],
        vec![1],
    );
    assert!(partial_holes.0.cold.get().is_some());
    assert_eq!(partial_holes.get(0), Some(Value::number(1.0)));
    assert_eq!(partial_holes.get(1), None);
    assert_eq!(partial_holes.get(2), Some(Value::number(3.0)));

    let out = crate::eval(
        r#"
        const lit = [1, 2, 3];
        const sparseLit = [1, , 3];
        const allHolesLit = [, , ,];
        const byCtor = Array(3);
        const sliced = lit.slice(1);
        const keys = Object.keys({ a: 1, b: 2 });
        const split = "x,y,z".split(",");
        [
            lit.length,
            0 in lit,
            1 in sparseLit,
            2 in sparseLit,
            allHolesLit.length,
            0 in allHolesLit,
            byCtor.length,
            0 in byCtor,
            sliced.join(":"),
            keys.join(":"),
            split.join(":"),
        ].join("|");
        "#,
    )
    .expect("eval");
    assert_eq!(
        out,
        Value::string_from_utf8("3|true|false|true|3|false|3|false|2:3|a:b|x:y:z")
    );
}

#[test]
fn array_storage_invariants_and_packed_state_recovery() {
    let domain = crate::property::atom::AtomDomain::new();

    // 1. Direct define_property with default data attrs stays dense (never initializes cold).
    let defined = ArrayRef::new_in_domain(&domain, Vec::new());
    for idx in 0..5 {
        defined.define_property(
            idx.to_string(),
            Property::data(Value::number(idx as f64), true, true, true),
        );
    }
    assert!(defined.0.cold.get().is_none());
    assert!(!defined.has_holes_or_indexed_named());
    assert_eq!(defined.direct_dense_index_fast(3), Some(Value::number(3.0)));

    // 2. Non-indexed named property does not block dense indexed fast paths.
    let tagged = ArrayRef::new_in_domain(&domain, vec![Value::number(10.0), Value::number(20.0)]);
    assert!(tagged.set_property("tag".to_owned(), Value::string("v1".into())));
    assert!(tagged.0.state.named_materialized());
    assert!(!tagged.has_holes_or_indexed_named());
    assert_eq!(tagged.direct_dense_index_fast(1), Some(Value::number(20.0)));
    assert!(tagged.try_overwrite_dense_index_fast(1, &Value::number(25.0)));
    assert_eq!(tagged.get(1), Some(Value::number(25.0)));
    assert_eq!(tagged.with_dense_readable_elements(|e| e.len()), Some(2));

    // 3. Temporary hole creation & recovery restores HAS_HOLES == false and dense fast path.
    let holey = ArrayRef::new_in_domain(
        &domain,
        vec![Value::number(1.0), Value::number(2.0), Value::number(3.0)],
    );
    assert!(holey.delete_index(1));
    assert!(holey.0.state.has_holes());
    assert_eq!(holey.direct_dense_index_fast(0), None);
    assert!(holey.set(1, Value::number(20.0)));
    assert!(!holey.0.state.has_holes());
    assert_eq!(holey.direct_dense_index_fast(1), Some(Value::number(20.0)));
    assert!(holey.try_overwrite_dense_index_fast(2, &Value::number(30.0)));

    // 4. Tail delete pops without initializing cold; set_len grow keeps implicit tail.
    let tail = ArrayRef::new_in_domain(&domain, vec![Value::number(1.0), Value::number(2.0)]);
    assert!(tail.delete_index(1));
    assert!(tail.0.cold.get().is_none());
    assert_eq!(tail.len(), 2);
    assert_eq!(tail.get(1), None);
    tail.set_len(100);
    assert!(tail.0.cold.get().is_none());
    assert_eq!(tail.len(), 100);

    // 5. Re-defining an indexed accessor back to default data descriptor recovers dense storage.
    let recovered = ArrayRef::new_in_domain(&domain, vec![Value::number(1.0), Value::number(2.0)]);
    recovered.define_property(
        "0".to_owned(),
        Property::data(Value::number(9.0), false, true, true),
    );
    assert!(recovered.0.state.has_indexed_named());
    assert_eq!(recovered.direct_dense_index_fast(1), None);
    recovered.define_property(
        "0".to_owned(),
        Property::data(Value::number(7.0), true, true, true),
    );
    assert!(!recovered.0.state.has_indexed_named());
    assert!(!recovered.0.state.has_holes());
    assert_eq!(
        recovered.direct_dense_index_fast(0),
        Some(Value::number(7.0))
    );
}

#[test]
fn create_list_from_array_like_respects_implicit_tail_holes_and_getters() {
    let out = crate::eval(
        r#"
        const f = (...args) => args.length + ":" + args.map(x => String(x)).join(",");
        const r1 = Reflect.apply(f, null, new Array(3));
        const a = [1];
        a.length = 3;
        const r2 = Reflect.apply(f, null, a);
        const r3 = f.apply(null, new Array(2));
        const b = [10, 20];
        Object.defineProperty(b, "1", { get() { return 99; }, configurable: true });
        const r4 = Reflect.apply(f, null, b);
        const c = [1, , 3];
        Array.prototype[1] = 77;
        let r5;
        try {
            r5 = Reflect.apply(f, null, c);
        } finally {
            delete Array.prototype[1];
        }
        const proxyKeys = Reflect.ownKeys(new Proxy({}, {
            ownKeys() {
                const k = ["a"];
                k.length = 2;
                Object.defineProperty(k, "1", { get() { return "b"; }, configurable: true });
                return k;
            },
            getOwnPropertyDescriptor(_, p) {
                return { value: 1, configurable: true, enumerable: true, writable: true };
            }
        }));
        [r1, r2, r3, r4, r5, proxyKeys.join(",")].join("|");
        "#,
    )
    .expect("eval");
    assert_eq!(
        out,
        Value::string_from_utf8(
            "3:undefined,undefined,undefined|3:1,undefined,undefined|2:undefined,undefined|2:10,99|3:1,77,3|a,b"
        )
    );
}

#[test]
fn array_set_length_preserves_descending_deletion_order_and_typed_array_proto_lookup() {
    let out = crate::eval(
        r#"
        const a = [1, 2, 3];
        Object.defineProperty(a, 2, { configurable: false });
        let threw = false;
        try {
            (() => {
                "use strict";
                a.length = 0;
            })();
        } catch (e) {
            threw = e instanceof TypeError;
        }
        const b = [10, 20];
        Object.defineProperty(b, 5, { value: 50, configurable: false });
        b.length = 0;

        const c = new Array(3);
        Object.setPrototypeOf(c, new Uint8Array([10, 20, 30]));
        const viaApply = Reflect.apply((...xs) => xs.join(","), null, c);

        [
            threw,
            a.length,
            0 in a,
            1 in a,
            a[0],
            a[1],
            a[2],
            b.length,
            0 in b,
            1 in b,
            b[5],
            viaApply,
        ].join("|");
        "#,
    )
    .expect("eval");
    assert_eq!(
        out,
        Value::string_from_utf8("true|3|true|true|1|2|3|6|true|true|50|10,20,30")
    );
}
