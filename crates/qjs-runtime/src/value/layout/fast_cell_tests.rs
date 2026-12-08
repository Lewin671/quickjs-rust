//! Unit and re-entrancy probes for [`FastStoreCell`] and inline-4 `ValueSlots`.
//! Contains zero `unsafe` code; designed to run under both debug `RefCell`
//! checking and Miri (`-Zmiri-strict-provenance -Zmiri-tree-borrows
//! -Zmiri-symbolic-alignment-check`).

use std::collections::HashMap;

use super::{FastStoreCell, NamedStore};
#[cfg(not(miri))]
use crate::Runtime;
use crate::property::atom::AtomDomain;
use crate::{ObjectRef, Property, Value};

#[test]
fn fast_store_cell_syncs_layout_id_across_inline4_and_heap() {
    let domain = AtomDomain::new();
    let cell = FastStoreCell::new(NamedStore::empty(&domain));
    assert!(cell.is_in_domain(&domain));
    let initial_id = cell.fast_layout_id_raw();
    assert_eq!(initial_id, cell.with_ref(|s| s.layout_id().get()));

    let keys: Vec<_> = ["a", "b", "c", "d", "e"]
        .into_iter()
        .map(|k| domain.intern(k))
        .collect();

    let child = ObjectRef::new(HashMap::new(), &domain);
    cell.with_mut(|m| {
        assert!(m.define_key(
            &keys[0],
            Property::enumerable(Value::object(child.clone())),
            false,
        ));
        assert!(m.define_key(&keys[1], Property::enumerable(Value::number(2.0)), false));
        assert!(m.define_key(&keys[2], Property::enumerable(Value::number(3.0)), false));
        assert!(m.define_key(&keys[3], Property::enumerable(Value::number(4.0)), false));
    });
    let id4 = cell.fast_layout_id_raw();
    assert_eq!(id4, cell.with_ref(|s| s.layout_id().get()));
    assert_ne!(id4, initial_id);

    // Overwrite slot 0 holding the last strong ref to `child` via fast-path
    // owned write: displaced `child` must drop strictly outside the borrow.
    drop(child);
    assert!(
        cell.write_shared_slot_by_id_owned(&domain, id4, 0, Value::number(99.0))
            .is_ok()
    );

    let mut dst = Value::undefined();
    assert!(cell.load_shared_slot_by_id_into(&domain, id4, 0, &mut dst));
    assert_eq!(dst, Value::number(99.0));
    assert!(cell.load_shared_slot_by_id_into(&domain, id4, 3, &mut dst));
    assert_eq!(dst, Value::number(4.0));

    // Grow past inline-4 into Heap(Vec<Value>) and verify coherence.
    cell.with_mut(|m| {
        assert!(m.define_key(&keys[4], Property::enumerable(Value::number(5.0)), false));
    });
    let id5 = cell.fast_layout_id_raw();
    assert_eq!(id5, cell.with_ref(|s| s.layout_id().get()));
    assert!(cell.load_shared_slot_by_id_into(&domain, id5, 4, &mut dst));
    assert_eq!(dst, Value::number(5.0));

    // Delete middle slot and verify layout_id + remaining slots stay coherent.
    cell.with_mut(|m| {
        assert_eq!(m.delete_key(&keys[1]), (true, true));
    });
    assert_eq!(
        cell.fast_layout_id_raw(),
        cell.with_ref(|s| s.layout_id().get())
    );
    assert_eq!(cell.with_ref(|s| s.len()), 4);
}

#[test]
fn fast_store_cell_direct_reentrancy_and_orphan_sweep_under_miri() {
    use crate::Prototype;

    // Directly exercises `FastStoreCell` + `MutStore` + `DeferredDrops` +
    // `ObjectData::drop -> drop_orphaned -> sweep_orphaned_domain ->
    // host.visit_gc_edges()` + deferred `PrototypeState::reparent` without
    // `Runtime::new()` so Miri runs it cleanly under `--release` Tree Borrows,
    // Strict Provenance, and Symbolic Alignment Check.
    let domain = AtomDomain::new();
    let proto_a = ObjectRef::new(HashMap::new(), &domain);
    let proto_b = ObjectRef::new(HashMap::new(), &domain);
    let host = ObjectRef::with_prototype(HashMap::new(), Some(proto_a.clone()), &domain);
    let child1 = ObjectRef::new(HashMap::new(), &domain);
    let child2 = ObjectRef::new(HashMap::new(), &domain);
    let child3 = ObjectRef::new(HashMap::new(), &domain);

    host.set("a".into(), Value::object(child1.clone()));
    host.set("b".into(), Value::object(child2.clone()));
    host.set("c".into(), Value::number(3.0));
    host.set("d".into(), Value::object(child3.clone()));
    // Enter prototype mode on `host` and `proto_a` so `set_prototype` triggers
    // deferred `Prototype::enter_prototype_mode` + `PrototypeState::reparent`.
    let _ = Prototype::Object(host.clone()).enter_prototype_mode();

    // Arm orphan-sweep on every object in `domain` (simulating `Runtime::drop`).
    child1.arm_orphan_sweep();
    child2.arm_orphan_sweep();
    child3.arm_orphan_sweep();
    proto_a.arm_orphan_sweep();
    drop(child1);
    drop(child2);
    drop(child3);
    drop(proto_a);

    // 1. Overwrite slot 0 through `MutStore::set_key_if_allowed` (drops `child1`,
    //    which invokes `drop_orphaned -> sweep_orphaned_domain -> host.visit_gc_edges`).
    host.set("a".into(), Value::number(11.0));
    assert_eq!(host.get("a"), Some(Value::number(11.0)));

    // 2. Overwrite slot 1 through fast IC `write_shared_slot_by_id_owned` (drops `child2`).
    let id = host.with_named(|s| s.layout_id().get());
    assert!(
        host.write_shared_slot_by_id_owned(&domain, id, 1, Value::number(22.0))
            .is_ok()
    );
    assert_eq!(host.get("b"), Some(Value::number(22.0)));

    // 3. Delete slot 3 through `MutStore::delete_key` (drops `child3`).
    assert!(host.delete_own_property("d"));
    assert_eq!(host.get("d"), None);

    // 4. Reparent prototype through `MutStore::set_prototype` (runs
    //    `Prototype::enter_prototype_mode` on `proto_b` and drops `proto_a`
    //    strictly outside `host`'s exclusive borrow).
    host.set_prototype(Some(proto_b.clone())).unwrap();
    assert!(
        host.prototype_slot()
            .is_some_and(|p| matches!(p, Prototype::Object(o) if o.ptr_eq(&proto_b)))
    );

    // 5. Self-referential overwrite `host.c = host; host.c = 0` via fast ref write.
    let id_after = host.with_named(|s| s.layout_id().get());
    assert!(host.write_shared_slot_by_id_ref(&domain, id_after, 2, &Value::object(host.clone())));
    assert!(host.write_shared_slot_by_id_ref(&domain, id_after, 2, &Value::number(0.0)));
    assert_eq!(host.get("c"), Some(Value::number(0.0)));
}

#[cfg(not(miri))]
#[test]
fn fast_store_cell_reentrant_getter_mutating_same_object() {
    let val = crate::eval(
        r#"
        let o = { a: 1, b: 2, c: 3 };
        let count = 0;
        Object.defineProperty(o, "g", {
            configurable: true,
            get() {
                count++;
                // Mutate inline-4 -> heap, overwrite, and delete on same object!
                this.d = count;
                this.e = count * 10;
                this.a = this.a + 1;
                if (count === 2) delete this.b;
                return this.a + this.e;
            }
        });
        let r1 = o.g;
        let r2 = o.g;
        r1 * 1000 + r2;
        "#,
    )
    .unwrap();
    // r1: a=2, e=10 -> 12; r2: a=3, e=20 -> 23 -> 12023
    assert_eq!(val, Value::number(12023.0));
}

#[cfg(not(miri))]
#[test]
fn fast_store_cell_self_referential_overwrite_and_same_reg_rc1_receiver() {
    let val = crate::eval(
        r#"
        function run() {
            let sum = 0;
            for (let i = 0; i < 64; i++) {
                // Self-referential overwrite through hot monomorphic IC:
                let o = { x: i, y: i + 1, z: i + 2, w: i + 3 };
                o.x = o;
                o.x = 0;
                sum += o.w + o.x;

                // Refcount-1 receiver overwritten in-place into same register:
                let node = { next: { val: i + 7, a: 1, b: 2, c: 3 }, a: 1, b: 2, c: 3 };
                node = node.next;
                sum += node.val;
            }
            return sum;
        }
        run();
        "#,
    )
    .unwrap();
    let expected: f64 = (0..64).map(|i| (i + 3 + i + 7) as f64).sum();
    assert_eq!(val, Value::number(expected));
}

#[cfg(not(miri))]
#[test]
fn fast_store_cell_orphan_sweep_during_property_overwrite_does_not_reenter() {
    // Create an object in a secondary Runtime, drop that Runtime so the object
    // is armed for `ORPHAN_SWEEP`, store it into an object in a live Runtime,
    // and then overwrite and delete that slot through both `MutStore` and the
    // fast IC write path. Under debug `RefCell` and Miri Tree Borrows, any
    // drop-inside-borrow that triggers `drop_orphaned()` would immediately
    // panic or trigger UB.
    let orphan_val = {
        let rt_orphan = Runtime::new();
        rt_orphan
            .main_realm()
            .eval("let a = { x: 1, y: 2 }; let b = { a }; a.b = b; a;")
            .unwrap()
    };
    let live_rt = Runtime::new();
    let host = live_rt
        .main_realm()
        .eval("({ a: 1, b: 2, c: 3, d: 4 })")
        .unwrap();
    let host_obj = host.as_object().expect("host object").clone();
    host_obj.set("a".into(), orphan_val);
    // Overwrite slot 0 holding the last reference to the orphaned cycle root:
    // triggers `ObjectData::drop -> drop_orphaned -> sweep_orphaned_domain`.
    host_obj.set("a".into(), Value::number(42.0));
    assert_eq!(host_obj.get("a"), Some(Value::number(42.0)));

    // Same-domain re-entrancy probe: drop the Runtime while holding `host2`,
    // whose slot `a` owns the last reference to `child` in the SAME orphaned
    // domain. Overwriting `host2.a = 7` drops `child` -> `drop_orphaned()` ->
    // `sweep_orphaned_domain()` -> `host2.visit_gc_edges()`. Because
    // `FastStoreCell` drops displaced values strictly after releasing its
    // borrow, `visit_gc_edges` observes an unborrowed `host2` under both debug
    // `RefCell` and release `UnsafeCell` / Miri Tree Borrows.
    let host2 = {
        let rt = Runtime::new();
        rt.main_realm()
            .eval("let child = { p: 1 }; let h = { a: child, b: 2, c: 3, d: 4 }; h;")
            .unwrap()
    };
    let host2_obj = host2.as_object().expect("host2 object").clone();
    let domain2 = host2_obj.domain();
    let id2 = host2_obj.with_named(|s| s.layout_id().get());
    host2_obj.set("a".into(), Value::number(7.0));
    assert_eq!(host2_obj.get("a"), Some(Value::number(7.0)));
    // Exercise the fast IC owned-write path on the same orphaned object too.
    let child2 = ObjectRef::new(HashMap::new(), &domain2);
    child2.arm_orphan_sweep();
    assert!(
        host2_obj
            .write_shared_slot_by_id_owned(&domain2, id2, 0, Value::object(child2))
            .is_ok()
    );
    assert!(
        host2_obj
            .write_shared_slot_by_id_owned(&domain2, id2, 0, Value::number(9.0))
            .is_ok()
    );
    assert_eq!(host2_obj.get("a"), Some(Value::number(9.0)));
}
