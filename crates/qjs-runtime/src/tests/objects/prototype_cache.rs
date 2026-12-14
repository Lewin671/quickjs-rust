//! Invalidation of the per-site cache for prototype-resolved property reads.
//!
//! A site that reads a property the receiver does not own caches *where* the
//! answer came from -- the receiver's direct prototype and the slot within it
//! -- rather than the value.
//!
//! The cache is per *site*, so every test here reads through one function,
//! `read`, both to warm the entry and again after invalidating it. Reading
//! `o.probe` inline after the loop instead would consult a different site's
//! empty cache and pass no matter what the guards do -- which is how the first
//! draft of this file passed with two of the three guards deleted.
use crate::{Value, eval};

/// One shared site, warmed past the point where an entry is installed, then
/// asked again after `mutate` runs.
fn through_one_site(setup: &str, mutate: &str) -> String {
    format!(
        "function read(o) {{ return o.probe; }}
         {setup}
         var before;
         for (var w = 0; w < 40; w++) {{ before = read(subject); }}
         {mutate}
         before + ',' + read(subject);"
    )
}

const KIND: &str = "function Kind() {}
     Kind.prototype.probe = 'proto';
     var subject = new Kind();";

#[test]
fn an_own_property_added_after_warming_shadows_the_cached_prototype_slot() {
    let source = through_one_site(KIND, "subject.probe = 'own';");
    assert_eq!(eval(&source), Ok(Value::string("proto,own".into())));
}

#[test]
fn reassigning_the_prototype_property_is_observed_without_reinstalling() {
    // The entry names a slot, not a value, so an ordinary assignment through
    // the prototype must be visible immediately.
    let source = through_one_site(KIND, "Kind.prototype.probe = 'second';");
    assert_eq!(eval(&source), Ok(Value::string("proto,second".into())));
}

#[test]
fn deleting_the_prototype_property_stops_the_cached_answer() {
    let source = through_one_site(KIND, "delete Kind.prototype.probe;");
    assert_eq!(eval(&source), Ok(Value::string("proto,undefined".into())));
}

#[test]
fn a_property_inserted_before_the_cached_one_does_not_shift_the_answer() {
    // A prototype that gains another property may move the cached slot's
    // contents. The layout guard is what keeps the stale index from being
    // read as if it still named `probe`.
    let source = through_one_site(
        KIND,
        "delete Kind.prototype.probe;
         Kind.prototype.inserted = 'other';
         Kind.prototype.probe = 'reinstalled';",
    );
    assert_eq!(eval(&source), Ok(Value::string("proto,reinstalled".into())));
}

#[test]
fn replacing_the_receivers_prototype_stops_the_cached_answer() {
    let source = through_one_site(KIND, "Object.setPrototypeOf(subject, { probe: 'second' });");
    assert_eq!(eval(&source), Ok(Value::string("proto,second".into())));
}

#[test]
fn a_prototype_property_turned_into_an_accessor_runs_the_getter() {
    let source = format!(
        "function read(o) {{ return o.probe; }}
         {KIND}
         var before;
         for (var w = 0; w < 40; w++) {{ before = read(subject); }}
         var calls = 0;
         Object.defineProperty(Kind.prototype, 'probe', {{
             get: function () {{ calls++; return 'accessor'; }},
             configurable: true
         }});
         before + ',' + read(subject) + ',' + calls;"
    );
    assert_eq!(eval(&source), Ok(Value::string("proto,accessor,1".into())));
}

#[test]
fn one_site_serves_receivers_of_different_prototypes() {
    // The entry is keyed on the holder, so instances of one constructor share
    // it. Four alternating prototypes exercise every cache slot at once.
    let source = "function make(tag) {
             function Kind() {}
             Kind.prototype.probe = tag;
             return new Kind();
         }
         var kinds = [make('a'), make('b'), make('c'), make('d')];
         function read(o) { return o.probe; }
         for (var i = 0; i < 200; i++) { read(kinds[i % 4]); }
         var all = '';
         for (var j = 0; j < 4; j++) { all += read(kinds[j]); }
         all;";
    assert_eq!(eval(source), Ok(Value::string("abcd".into())));
}

#[test]
fn a_receiver_whose_own_property_is_deleted_falls_back_to_the_prototype() {
    let source = "function read(o) { return o.probe; }
         function Kind() { this.probe = 'own'; }
         Kind.prototype.probe = 'proto';
         var subject = new Kind();
         var before;
         for (var w = 0; w < 40; w++) { before = read(subject); }
         delete subject.probe;
         var after;
         for (var v = 0; v < 40; v++) { after = read(subject); }
         before + ',' + after;";
    assert_eq!(eval(source), Ok(Value::string("own,proto".into())));
}

#[test]
fn an_inherited_accessor_is_never_answered_from_the_cache() {
    // The getter must run on every read, so the count is the assertion.
    let source = "function read(o) { return o.probe; }
         function Kind() {}
         var calls = 0;
         Object.defineProperty(Kind.prototype, 'probe', {
             get: function () { calls++; return calls; }
         });
         var subject = new Kind();
         var last = 0;
         for (var i = 0; i < 40; i++) { last = read(subject); }
         last + ',' + calls;";
    assert_eq!(eval(source), Ok(Value::string("40,40".into())));
}

#[test]
fn dynamic_prototype_slots_revalidate_at_the_same_read_site() {
    // Past a dozen properties a prototype built by assignment keeps dynamic
    // storage, whose slots a removal renumbers.
    let padding = (1..20)
        .map(|i| format!("Kind.prototype.field{i} = {i};"))
        .collect::<String>();
    let setup = format!(
        "function Kind() {{}}
         {padding}
         Kind.prototype.probe = 'proto';
         var subject = new Kind();"
    );
    for (mutate, expected) in [
        ("subject.probe = 'own';", "proto,own"),
        ("Kind.prototype.probe = 'second';", "proto,second"),
        ("delete Kind.prototype.probe;", "proto,undefined"),
        ("delete Kind.prototype.field1;", "proto,proto"),
        (
            "delete Kind.prototype.field3; delete Kind.prototype.probe;
             Kind.prototype.field3 = 'wrong'; Kind.prototype.probe = 'reinstalled';",
            "proto,reinstalled",
        ),
        (
            "Object.defineProperty(Kind.prototype, 'probe', {
                get: function() { return this === subject ? 'getter' : 'wrong'; }
             });",
            "proto,getter",
        ),
    ] {
        let source = through_one_site(&setup, mutate);
        assert_eq!(
            eval(&source),
            Ok(Value::string(expected.into())),
            "{mutate}"
        );
    }
}

#[test]
fn literal_prototype_slots_revalidate_at_the_same_read_site_in_both_executors() {
    // Exercise several shared-layout widths. Direct eval forces
    // the general VM; the plain read body can use the compact executor.
    for fields in [2, 4, 20] {
        let padding = (1..fields)
            .map(|i| format!(", field{i}: {i}"))
            .collect::<String>();
        let setup = format!(
            "function Kind() {{}}
             Kind.prototype = {{ probe: 'proto'{padding} }};
             var subject = new Kind();"
        );
        for (mutate, expected) in [
            ("subject.probe = 'own';", "proto,own"),
            ("Kind.prototype.probe = 'second';", "proto,second"),
            ("delete Kind.prototype.probe;", "proto,undefined"),
            (
                "delete Kind.prototype.probe; Kind.prototype.extra = 'wrong';
                 Kind.prototype.probe = 'reinstalled';",
                "proto,reinstalled",
            ),
            (
                "Object.setPrototypeOf(subject, {probe: 'new prototype'});",
                "proto,new prototype",
            ),
            (
                "Object.defineProperty(Kind.prototype, 'probe', {
                    get: function() { return this === subject ? 'getter' : 'wrong'; }
                 });",
                "proto,getter",
            ),
            (
                "Object.freeze(Kind.prototype); Kind.prototype.probe = 'ignored';",
                "proto,proto",
            ),
            (
                "Object.setPrototypeOf(subject, new Proxy({}, {
                    get: function(target, key, receiver) {
                        return receiver === subject ? 'proxy' : 'wrong';
                    }
                 }));",
                "proto,proxy",
            ),
        ] {
            let source = through_one_site(&setup, mutate);
            for force_vm in [false, true] {
                let source = if force_vm {
                    source.replace("return o.probe;", "eval(''); return o.probe;")
                } else {
                    source.clone()
                };
                assert_eq!(
                    eval(&source),
                    Ok(Value::string(expected.into())),
                    "{fields} fields, force_vm={force_vm}: {mutate}"
                );
            }
        }
    }
}

#[test]
fn literal_prototype_methods_observe_replacement_and_receiver_shadowing() {
    assert_eq!(
        eval(
            "var a = {m: function() { return this.x + 1; }, spare: 0};
             var b = {m: function() { return this.x + 2; }, spare: 0};
             var subjects = [Object.create(a), Object.create(b)];
             subjects[0].x = 10; subjects[1].x = 20;
             function call(o) { return o.m(); }
             for (var i = 0; i < 80; i++) call(subjects[i % 2]);
             a.m = function() { return this.x + 3; };
             subjects[1].m = function() { return this.x + 4; };
             var first = call(subjects[0]) + ',' + call(subjects[1]);
             delete subjects[1].m;
             first + ',' + call(subjects[1]);"
        ),
        Ok(Value::string("13,24,22".into()))
    );
}

#[test]
fn monomorphic_set_prop_named_and_method_ic_respect_descriptors_setters_and_globals() {
    assert_eq!(
        eval(
            r#"
            function Body(x, label) {
                this.x = x;
                this.label = label;
            }
            Body.prototype.step = function(dx, tag) {
                this.x = this.x + dx;
                this.label = tag;
                return this.read();
            };
            Body.prototype.read = function() {
                return this.x + ":" + this.label;
            };

            function writeObj(o, v) {
                o.x = v;
                return o.x;
            }
            function writeStrict(o, v) {
                "use strict";
                o.x = v;
            }
            function writeDiscardedHeap(o, s) {
                o.label = s + "!";
            }

            // Warm monomorphic `this.x = ...` and `this.read()` plus `obj.x = ...`.
            const b = new Body(1, "init");
            for (let i = 0; i < 40; i++) {
                b.step(1, "s" + i);
                writeObj(b, i);
                writeDiscardedHeap(b, "h" + i);
            }
            const afterWarm = b.read();

            // Alternating heap <-> primitive overwrite on the same warmed site.
            writeObj(b, "str");
            const asStr = b.x;
            writeObj(b, 99);
            const asNum = b.x;

            // Read-only own property on same shape: sloppy no-op, strict TypeError.
            const ro = new Body(10, "ro");
            Object.defineProperty(ro, "x", { writable: false });
            writeObj(ro, 77);
            let strictRoErr = false;
            try { writeStrict(ro, 77); } catch (e) { strictRoErr = e instanceof TypeError; }

            // Own and inherited setters after warming on plain data objects.
            let setterLog = [];
            const ownSet = { set x(v) { setterLog.push("own:" + v); }, get x() { return -1; } };
            writeObj(ownSet, 5);
            const protoSet = { set x(v) { setterLog.push("proto:" + v); } };
            const inhSet = Object.create(protoSet);
            writeObj(inhSet, 6);

            // Non-extensible object refuses adding new property.
            const nonExt = Object.preventExtensions({});
            writeObj(nonExt, 12);
            let strictNonExtErr = false;
            try { writeStrict(nonExt, 12); } catch (e) { strictNonExtErr = e instanceof TypeError; }

            // Global object writes via warmed site must still update global bindings.
            var globalSentinel = 0;
            function writeGlobal(o, v) {
                o.globalSentinel = v;
            }
            const dummy = { globalSentinel: 1 };
            for (let i = 0; i < 20; i++) writeGlobal(dummy, i);
            writeGlobal(globalThis, 321);

            // Prototype method invalidation (MonoFirst -> Mono) and getter replacement.
            Body.prototype.read = function() { return "v2:" + this.x; };
            let v2Res = "";
            for (let i = 0; i < 20; i++) v2Res = b.read();
            let getterHits = 0;
            Object.defineProperty(Body.prototype, "read", {
                configurable: true,
                get() {
                    getterHits += 1;
                    return function() { return "getter:" + this.x; };
                }
            });
            const getterRes = b.read();

            // Primitive string method call site.
            function sliceOne(s) { return s.slice(1); }
            let sliced = "";
            for (let i = 0; i < 20; i++) sliced = sliceOne("hello");

            [
                afterWarm, asStr, asNum,
                ro.x, strictRoErr,
                setterLog.join(","),
                "x" in nonExt, strictNonExtErr,
                globalSentinel,
                v2Res, getterRes, getterHits,
                sliced
            ].join("|");
            "#
        ),
        Ok(Value::string(
            "39:h39!|str|99|10|true|own:5,proto:6|false|true|321|v2:99|getter:99|1|ello".into()
        ))
    );
}
