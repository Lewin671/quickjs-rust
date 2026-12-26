//! Megamorphic append admissions share the `Missing` kind with megamorphic
//! reads, so they are admitted only when the appended property is also
//! proven absent from the whole prototype chain.
use super::*;
use crate::property::atom::AtomDomain;
use crate::value::layout::NamedStore;
use std::collections::HashMap;

/// Mutates `proto` (or links it to `holder`, which owns the key) after admission.
type ChainEdit = fn(&ObjectRef, &ObjectRef);

fn megamorphic_site() -> NamedPropertyCache {
    let cache = NamedPropertyCache::default();
    cache.0.state.borrow_mut().entries = Entries::Mega;
    cache.0.mono_layout_id.set(MONO_MEGA_SENTINEL);
    cache
}

fn receiver(domain: &AtomDomain, proto: &ObjectRef) -> ObjectRef {
    let object = ObjectRef::with_prototype(HashMap::new(), Some(proto.clone()), domain);
    object.set("tag".into(), Value::number(1.0));
    object.with_named_mut(NamedStore::materialize_layout);
    object
}

/// Appends `name` to a fresh `{ tag }` receiver and records the store the way
/// a megamorphic `SetPropNamed` site does after the slow path created it.
fn append_at_site(
    cache: &NamedPropertyCache,
    domain: &AtomDomain,
    proto: &ObjectRef,
    key: &KeyLease,
    name: &str,
) {
    let object = receiver(domain, proto);
    object.set(name.into(), Value::number(1.0));
    cache
        .0
        .record_data_slot(&object, key, 1, None, true, Some(domain));
}

fn read_hit(domain: &AtomDomain, object: &ObjectRef, key: &KeyLease) -> Option<Value> {
    let mut dst = Value::number(-1.0);
    domain
        .mega_lookup_into(object, key, &mut dst)
        .then_some(dst)
}

#[test]
fn megamorphic_append_is_not_admitted_when_prototype_has_the_key() {
    let domain = AtomDomain::new();
    let _owner = crate::value::layout::PropertyOwner::new(domain.clone());
    if !domain.ic_policy().enabled {
        return;
    }
    let key = domain.intern("shadowed");
    let proto = ObjectRef::new(HashMap::new(), &domain);
    proto.set("shadowed".into(), Value::number(5.0));
    let cache = megamorphic_site();
    append_at_site(&cache, &domain, &proto, &key, "shadowed");
    let sibling = receiver(&domain, &proto);
    assert_eq!(
        read_hit(&domain, &sibling, &key),
        None,
        "a read of the before-layout must not see the inherited key as missing"
    );
    assert!(!domain.mega_write_linked_shared(&sibling, &key, &Value::number(2.0)));
    assert_eq!(sibling.get("shadowed"), Some(Value::number(5.0)));
}

#[test]
fn megamorphic_append_hits_while_key_is_absent_and_misses_after_chain_changes() {
    let domain = AtomDomain::new();
    let _owner = crate::value::layout::PropertyOwner::new(domain.clone());
    if !domain.ic_policy().enabled {
        return;
    }
    let key = domain.intern("added");
    let cases: [(&str, ChainEdit); 4] = [
        ("data added to prototype", |proto, _| {
            proto.set("added".into(), Value::number(7.0));
        }),
        ("setter added to prototype", |proto, _| {
            proto.define_property(
                "added".into(),
                Property::accessor(None, Some(Value::undefined()), false, true),
            );
        }),
        ("read-only data added to prototype", |proto, _| {
            proto.define_property(
                "added".into(),
                Property::data(Value::number(7.0), false, false, true),
            );
        }),
        ("prototype's prototype replaced", |proto, holder| {
            proto.set_prototype(Some(holder.clone())).unwrap();
        }),
    ];
    for (label, mutate) in cases {
        let proto = ObjectRef::new(HashMap::new(), &domain);
        let holder = ObjectRef::new(HashMap::new(), &domain);
        holder.set("added".into(), Value::number(9.0));
        let cache = megamorphic_site();
        append_at_site(&cache, &domain, &proto, &key, "added");

        let reader = receiver(&domain, &proto);
        assert_eq!(
            read_hit(&domain, &reader, &key),
            Some(Value::undefined()),
            "{label}: proven-missing key reads as absent"
        );
        let writer = receiver(&domain, &proto);
        assert!(
            domain.mega_write_linked_shared(&writer, &key, &Value::number(3.0)),
            "{label}: proven-missing key appends in place"
        );
        assert_eq!(writer.get("added"), Some(Value::number(3.0)));

        mutate(&proto, &holder);
        let reader = receiver(&domain, &proto);
        assert_eq!(read_hit(&domain, &reader, &key), None, "{label}: read");
        let writer = receiver(&domain, &proto);
        assert!(
            !domain.mega_write_linked_shared(&writer, &key, &Value::number(3.0)),
            "{label}: shared write"
        );
        assert!(
            domain
                .mega_write_linked_owned(&writer, &key, Value::number(3.0))
                .is_err(),
            "{label}: owned write"
        );
        assert!(writer.own_property("added").is_none(), "{label}");
    }
}

#[test]
fn megamorphic_sites_respect_inherited_keys_setters_and_read_only_data() {
    let out = crate::eval(
        r#"
        const N = 24;
        const make = (proto, tag, i) => { const o = Object.create(proto); o[tag + i] = i; return o; };
        const shapes = (proto, tag) => Array.from({ length: N }, (_, i) => make(proto, tag, i));
        const out = [];
        {
            const proto = { a: 5 };
            const read = o => o.a;
            const write = (o, v) => { o.a = v; };
            const before = shapes(proto, 'pa');
            before.forEach(read);
            for (let i = 0; i < N; i++) write(make(proto, 'pa', i), 1);
            out.push(before.every(o => read(o) === 5));
        }
        {
            let hits = 0;
            const proto = {};
            const write = (o, v) => { o.b = v; };
            for (let r = 0; r < 2; r++) for (let i = 0; i < N; i++) write(make(proto, 'sb', i), 2);
            Object.defineProperty(proto, 'b', { set(v) { hits += v; }, configurable: true });
            const fresh = shapes(proto, 'sb');
            fresh.forEach(o => write(o, 1));
            out.push(hits === N && fresh.every(o => !Object.hasOwn(o, 'b')));
        }
        {
            const proto = {};
            const write = (o, v) => { o.c = v; };
            const read = o => o.c;
            const before = shapes(proto, 'rc');
            before.forEach(read);
            for (let r = 0; r < 2; r++) for (let i = 0; i < N; i++) write(make(proto, 'rc', i), 2);
            Object.defineProperty(proto, 'c', { value: 'ro', writable: false, configurable: true });
            const fresh = shapes(proto, 'rc');
            fresh.forEach(o => write(o, 1));
            out.push(fresh.every(o => !Object.hasOwn(o, 'c')) && before.every(o => read(o) === 'ro'));
        }
        {
            const proto = {};
            const write = (o, v) => { o.d = v; };
            const read = o => o.d;
            const before = shapes(proto, 'ld');
            before.forEach(read);
            for (let r = 0; r < 2; r++) for (let i = 0; i < N; i++) write(make(proto, 'ld', i), 2);
            proto.d = 'late';
            out.push(before.every(o => read(o) === 'late'));
        }
        out.join('|');
        "#,
    );
    assert_eq!(out, Ok(Value::string("true|true|true|true".into())));
}

#[test]
fn mega_table_missing_append_hits_invalidates_and_respects_extensibility_and_weak_expiry() {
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
        let sum = 0;
        for (let pass = 0; pass < 3; pass++) {
            for (let i = 0; i < 20; i++) {
                sum += stamp(makeShape(i), i + pass);
            }
        }
        let nonExt = makeShape(0);
        Object.preventExtensions(nonExt);
        let nonExtErr = "none";
        try { stamp(nonExt, 1); } catch (e) { nonExtErr = e.name; }
        let frozen = makeShape(1);
        Object.freeze(frozen);
        let frozenErr = "none";
        try { stamp(frozen, 1); } catch (e) { frozenErr = e.name; }

        let setterVal = 0;
        Object.defineProperty(Object.prototype, "loc", {
            set(v) { setterVal = v * 2; },
            get() { return setterVal; },
            configurable: true,
        });
        let afterProto = stamp(makeShape(2), 21);
        delete Object.prototype.loc;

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

    let domain = AtomDomain::new();
    let _owner = crate::value::layout::PropertyOwner::new(domain.clone());
    let key_loc = domain.intern("loc");
    let base_holder = ObjectRef::new(HashMap::new(), &domain);
    base_holder.set("tag".into(), Value::number(1.0));
    base_holder.with_named_mut(NamedStore::materialize_layout);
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
    probe_obj.with_named_mut(NamedStore::materialize_layout);
    assert!(!domain.mega_write_linked_shared(&probe_obj, &key_loc, &Value::number(7.0)));
    assert_eq!(probe_obj.get("loc"), None);
    let err_val = domain
        .mega_write_linked_owned(&probe_obj, &key_loc, Value::number(7.0))
        .expect_err("expired weak layout must miss cleanly");
    assert_eq!(err_val, Value::number(7.0));
    assert_eq!(probe_obj.get("loc"), None);
}

#[test]
fn polymorphic_function_and_array_property_ic_hits_and_invalidates() {
    let out = crate::eval(
        r#"
        function regular(x) { return x + 1; }
        const arrow = (x) => x + 2;
        function withOwn(x) { return x + 3; }
        withOwn.tag = 100;
        const bound = regular.bind(null);
        const fns = [regular, arrow, withOwn, bound];
        function invoke(f, x) { return f.call(null, x); }
        function readTag(f) { return f.tag; }
        let sum = 0;
        let tags = 0;
        for (let r = 0; r < 4; r++) {
            for (const f of fns) {
                sum += invoke(f, r);
                tags += readTag(f) || 0;
            }
        }
        // Invalidate prototype constant on Function.prototype and verify miss.
        const origCall = Function.prototype.call;
        let customHits = 0;
        Function.prototype.call = function(_t, x) { customHits++; return x * 10; };
        const afterInvalid = invoke(arrow, 5) + invoke(withOwn, 6);
        Function.prototype.call = origCall;
        // Polymorphic Array prototype method lookup across ordinary + subclassed arrays.
        class MyArr extends Array {}
        const arrs = [[1, 2], new MyArr(3, 4)];
        function sliceLen(a) { return a.slice(0).length; }
        let sl = 0;
        for (let r = 0; r < 4; r++) {
            for (const a of arrs) sl += sliceLen(a);
        }
        [sum, tags, customHits, afterInvalid, sl].join("|");
        "#,
    );
    assert_eq!(out, Ok(Value::string("52|400|2|110|16".into())));
}
