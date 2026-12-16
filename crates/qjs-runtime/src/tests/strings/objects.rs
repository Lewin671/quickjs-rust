use crate::{Value, eval};

#[test]
fn evaluates_string_objects() {
    assert_eq!(
        eval("typeof new String('abc');"),
        Ok(Value::string("object".to_owned().into()))
    );
    assert_eq!(
        eval("let s = new String('abc'); s.constructor === String;"),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval("let s = new String('abc'); s.valueOf();"),
        Ok(Value::string("abc".to_owned().into()))
    );
    assert_eq!(
        eval("let s = new String('abc'); s.toString();"),
        Ok(Value::string("abc".to_owned().into()))
    );
    assert_eq!(eval("new String('abc').length;"), Ok(Value::number(3.0)));
    assert_eq!(
        eval("let s = new String('abc'); s[1];"),
        Ok(Value::string("b".to_owned().into()))
    );
    assert_eq!(
        eval("let s = new String('abc'); try { s.length = 1; } catch (error) {} s.length;"),
        Ok(Value::number(3.0))
    );
    assert_eq!(
        eval("let s = new String('abc'); s == 'abc';"),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval("let s = new String('abc'); s !== 'abc';"),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval("Object.prototype.toString.call(new String('abc'));"),
        Ok(Value::string("[object String]".to_owned().into()))
    );
    assert_eq!(
        eval("new String('abc').charAt(2);"),
        Ok(Value::string("c".to_owned().into()))
    );
}

#[test]
fn string_prototype_is_empty_string_object() {
    assert_eq!(
        eval(
            "[
                String.prototype == '',
                String.prototype.valueOf(),
                String.prototype.length,
                Object.prototype.isPrototypeOf(String.prototype),
                (delete String.prototype.toString,
                 Object.prototype.toString.call(String.prototype))
             ].join('|');"
        ),
        Ok(Value::string(
            "true||0|true|[object String]".to_owned().into()
        ))
    );
}

#[test]
fn boxed_character_values_preserve_all_latin1_and_wide_code_units() {
    assert_eq!(
        eval(
            "function sloppyBox() { return this; }
             let units = [];
             for (let n = 0; n < 256; n++) units.push(n);
             units.push(256, 0xd800, 0xdfff, 0xffff);
             for (let n of units) {
                 let text = String.fromCharCode(n);
                 let boxes = [new String(text), Object(text), sloppyBox.call(text)];
                 for (let box of boxes) {
                     let descriptor = Object.getOwnPropertyDescriptor(box, '0');
                     if (box.length !== 1 || box[0] !== text ||
                         descriptor.value !== text || !descriptor.enumerable ||
                         descriptor.writable || descriptor.configurable) throw n;
                 }
             }
             true;"
        ),
        Ok(Value::boolean(true))
    );
}

#[test]
fn boxed_character_sharing_preserves_copy_on_write_subclasses_and_proxy_invariants() {
    assert_eq!(
        eval(
            "class Text extends String {}
             let original = 'aaé\u{1f680}';
             let first = new Text(original);
             let second = Object(original);
             let changed = first[0];
             changed += 'x';
             let proxy = new Proxy(first, {});
             let same = Object.defineProperty(first, '0', {value: 'a'}) === first;
             let rejected = false;
             try { Object.defineProperty(first, '0', {value: 'z'}); }
             catch (error) { rejected = error instanceof TypeError; }
             [first instanceof Text, first[0], second[0], changed,
              first[3].charCodeAt(0), first[4].charCodeAt(0),
              Object.keys(first).join(','), Reflect.set(proxy, '0', 'z'),
              Reflect.deleteProperty(proxy, '0'),
              Reflect.getOwnPropertyDescriptor(proxy, '0').writable,
              same, rejected, first.valueOf() === original].join('|');"
        ),
        Ok(Value::string(
            "true|a|a|ax|55357|56960|0,1,2,3,4|false|false|false|true|true|true"
                .to_owned()
                .into()
        ))
    );
}

#[test]
fn string_objects_install_index_properties_with_shared_and_fresh_keys() {
    // Short wrappers take realm-shared keys; indices past the shared range
    // get their own. Attributes, order and values must not differ.
    assert_eq!(
        eval(
            "var long = '';
             for (var i = 0; i < 70; i++) long += String.fromCharCode(97 + i % 26);
             var wrapped = new String(long), boxed = Object('\\uD83D\\uDE00x');
             var d = Object.getOwnPropertyDescriptor(wrapped, '65');
             [Object.keys(new String(7)).join(), wrapped[3] + wrapped[65], wrapped.length,
              d.value + d.writable + d.enumerable + d.configurable,
              Object.getOwnPropertyNames(boxed).join(), boxed[0].length, boxed.length,
              Object.getOwnPropertyDescriptor(new String('ab'), 'length').writable,
              Object.keys(new String('')).length].join('|');"
        ),
        Ok(Value::string(
            "0|dn|70|nfalsetruefalse|0,1,2,length|1|3|false|0"
                .to_owned()
                .into()
        ))
    );
}

#[test]
fn typeof_name_literals_compare_by_identity_and_by_text() {
    // `typeof` results and literals naming them share one instance; a string
    // built with the same text, or an appended copy, still compares equal.
    assert_eq!(
        eval(
            "function f(x) { return typeof x === 'number'; }
             var s = 'num'; s += 'ber';
             var t = 'number'; t += '';
             [f(1), f('1'), s === 'number', t === 'number', typeof s === 'string',
              'number' === 'object', ('obj' + 'ect') == typeof null,
              ['number', 'object'].indexOf(typeof {})].join(',');"
        ),
        Ok(crate::Value::string(
            "true,false,true,true,true,false,true,1".to_owned().into()
        ))
    );
}

#[test]
fn string_wrapper_index_properties_are_defined_when_observed() {
    // A wrapper defines its index properties only when its property table is
    // read by index or as a whole; every observation below must match a
    // wrapper that defined them eagerly.
    assert_eq!(
        eval(
            "var out = []; \
             var s = new String(\"ab\"); \
             s.foo = 1; \
             out.push(Object.getOwnPropertyNames(s).join()); \
             out.push(JSON.stringify(Object.getOwnPropertyDescriptor(s, \"1\"))); \
             out.push(s[1], \"0\" in s, s.hasOwnProperty(\"1\"), s.hasOwnProperty(\"2\"), delete s[0], s[0]); \
             try { Object.defineProperty(s, \"0\", { value: \"z\" }); out.push(\"no throw\"); } catch (e) { out.push(e instanceof TypeError); } \
             out.push(Object.keys(s).join()); \
             var keys = []; for (var k in s) keys.push(k); out.push(keys.join()); \
             s[1] = \"q\"; out.push(s[1]); \
             out.push(Object.isFrozen(Object.freeze(new String(\"xy\")))); \
             String.prototype.probe = function () { return this.length + \":\" + this[1] + \":\" + typeof this + \":\" + Object.keys(this).join(); }; \
             out.push(\"cd\".probe()); \
             String.prototype.plain = function () { return this.replace(\"c\", \"C\") + this.toUpperCase(); }; \
             out.push(\"cd\".plain()); \
             var t = new String(\"hi\"); t[5] = \"x\"; out.push(Object.getOwnPropertyNames(t).join(), t.length); \
             out.push(Object.entries(new String(\"ok\")).join(\"|\")); \
             out.push(Reflect.ownKeys(new String(\"12\")).join()); \
             out.join(\" \");"
        ),
        Ok(Value::string(
            "0,1,length,foo {\"value\":\"b\",\"writable\":false,\"enumerable\":true,\"configurable\":false} b true true false false a true 0,1,foo 0,1,foo b true 2:d:object:0,1 CdCD 0,1,5,length 2 0,o|1,k 0,1,length"
                .to_owned()
                .into()
        ))
    );
}

#[test]
fn string_wrapper_to_primitive_follows_overridden_methods() {
    // The intrinsic `toString`/`valueOf` answer a wrapper's [[StringData]]
    // without a call; any override, on the wrapper or its prototype, runs.
    assert_eq!(
        eval(
            "var r = []; \
             var s = new String(\"a\"); \
             r.push(s + \"\", new String(\"x\") + 1, +new String(\"5\"), `${new String(\"t\")}`); \
             s.valueOf = function () { return \"v\"; }; r.push(s + \"\", String(s)); \
             var saved = String.prototype.valueOf; \
             String.prototype.valueOf = function () { return \"pv\"; }; \
             r.push(new String(\"b\") + \"\", String(new String(\"b\"))); \
             String.prototype.valueOf = saved; \
             var savedTo = String.prototype.toString; \
             String.prototype.toString = function () { return \"pt\"; }; \
             r.push(new String(\"c\") + \"\", String(new String(\"c\")), `${new String(\"c\")}`); \
             String.prototype.toString = savedTo; \
             String.prototype[Symbol.toPrimitive] = function (hint) { return \"sym:\" + hint; }; \
             r.push(new String(\"d\") + \"\", `${new String(\"d\")}`); \
             delete String.prototype[Symbol.toPrimitive]; \
             var n = new String(\"e\"); Object.setPrototypeOf(n, null); \
             try { n + \"\"; r.push(\"no\"); } catch (e) { r.push(e instanceof TypeError); } \
             r.push(new String(\"f\") + \"\"); \
             r.join(\",\");"
        ),
        Ok(Value::string(
            "a,x1,5,t,v,a,pv,b,c,pt,pt,sym:default,sym:string,true,f"
                .to_owned()
                .into()
        ))
    );
}

#[test]
fn addition_honours_to_primitive_anywhere_on_the_chain() {
    assert_eq!(
        eval(
            "function run() {
                 var out = [], w = new String('w');
                 out.push('0' + w, w + 1, 1 + w);
                 var o = {}; o[Symbol.toPrimitive] = function (hint) { return 'P' + hint; };
                 out.push(o + '', Object.create(o) + '!');
                 String.prototype[Symbol.toPrimitive] = function () { return 'SP'; };
                 out.push(w + '');
                 delete String.prototype[Symbol.toPrimitive];
                 Object.prototype[Symbol.toPrimitive] = function () { return 'OP'; };
                 out.push(w + '', {} + '');
                 delete Object.prototype[Symbol.toPrimitive];
                 w.valueOf = function () { return 'own'; };
                 out.push(w + '', ({ valueOf() { return 2; } }) + 1);
                 return out.join();
             }
             run();"
        ),
        Ok(Value::string(
            "0w,w1,1w,Pdefault,Pdefault!,SP,OP,OP,own,3"
                .to_owned()
                .into()
        ))
    );
}

#[test]
fn string_primitive_missing_property_ic_and_prototype_getter_invalidation() {
    assert_eq!(
        eval(
            r#"
            function probeMono(x) { return x._isAMomentObject; }
            function probePoly(x) { return x._isAMomentObject; }
            function probeMega(x) { return x._isAMomentObject; }

            // Warm Mono (string only), SharedPoly (string + 2 shapes), Mega (>6 shapes).
            var m = 0, p = 0, g = 0;
            var polyObjs = ["2020-01-01", { _isAMomentObject: 1 }, { a: 1, _isAMomentObject: 2 }];
            var megaObjs = [
                "2020-01-01",
                { a: 1 }, { b: 1 }, { c: 1 }, { d: 1 },
                { e: 1 }, { f: 1 }, { g: 1 }, { h: 1 }
            ];
            for (var i = 0; i < 40; i++) {
                if (probeMono("2020-01-01") === undefined) m++;
                if (probePoly(polyObjs[i % polyObjs.length]) === undefined) p++;
                if (probeMega(megaObjs[i % megaObjs.length]) === undefined) g++;
            }

            // Installing a strict getter on String.prototype must invalidate all 3 ICs
            // and observe primitive `this` (`typeof this === 'string'`).
            Object.defineProperty(String.prototype, "_isAMomentObject", {
                configurable: true,
                get: function() { "use strict"; return typeof this + ":" + this.length; }
            });
            var strictOut = [
                probeMono("abc"),
                probePoly("abcd"),
                probeMega("ab")
            ].join(",");

            // Sloppy getter must observe boxed object `this`.
            Object.defineProperty(String.prototype, "_isAMomentObject", {
                configurable: true,
                get: function() { return typeof this + ":" + this.valueOf(); }
            });
            var sloppyOut = [
                probeMono("xy"),
                probePoly("z"),
                probeMega("ok")
            ].join(",");

            delete String.prototype._isAMomentObject;
            var afterDelete = (probeMono("x") === undefined) + "," +
                              (probePoly("x") === undefined) + "," +
                              (probeMega("x") === undefined);

            // Megamorphic sites must keep exotic index and `length` semantics on boxed `new String(...)`.
            function probeMegaLen(x) { return x.length; }
            function probeMegaIdx(x) { return x[0]; }
            var boxed = new String("abc");
            var shapes = [
                { a: 1, length: 1, 0: "0" }, { b: 1, length: 2, 0: "1" },
                { c: 1, length: 3, 0: "2" }, { d: 1, length: 4, 0: "3" },
                { e: 1, length: 5, 0: "4" }, { f: 1, length: 6, 0: "5" },
                "2020-01-01", boxed
            ];
            for (var j = 0; j < 24; j++) {
                probeMegaLen(shapes[j % shapes.length]);
                probeMegaIdx(shapes[j % shapes.length]);
            }
            var boxedCheck = probeMegaLen(boxed) + ":" + probeMegaIdx(boxed) + ":" +
                             probeMegaLen("hi") + ":" + probeMegaIdx("hi");
            m + ":" + p + ":" + g + "|" + strictOut + "|" + sloppyOut + "|" + afterDelete + "|" + boxedCheck;
            "#
        ),
        Ok(Value::string(
            "40:14:40|string:3,string:4,string:2|object:xy,object:z,object:ok|true,true,true|3:a:2:h"
                .to_owned()
                .into()
        ))
    );
}
