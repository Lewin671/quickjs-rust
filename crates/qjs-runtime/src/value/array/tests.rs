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

    assert!(Rc::ptr_eq(&array.0, &cloned.0));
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
    array.0.cold().holes.borrow_mut().remove(&2);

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

    let cold = array.0.cold();
    let outstanding_holes_write = cold.holes.borrow_mut();
    assert!(array.with_dense_writable_elements(|_| ()).is_none());
    drop(outstanding_holes_write);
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
        ArrayRef::new_with_length_in_domain(&crate::property::atom::AtomDomain::new(), 1);
    described.define_property(
        "0".to_owned(),
        Property::data(Value::number(7.0), true, true, true),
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

    let cold = writer.0.cold();
    let held_holes = cold.holes.borrow_mut();
    assert!(
        ArrayRef::with_dense_hole_tail_append_and_readable_elements(
            &[readable, writer.clone()],
            1,
            0,
            |_, _, _| (),
        )
        .is_none()
    );
    drop(held_holes);
}
