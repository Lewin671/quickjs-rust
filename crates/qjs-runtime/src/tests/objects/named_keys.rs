//! Statically named property operands resolve to the same keys as their
//! computed spellings, and to nothing else, whatever form a key is stored in.

use crate::{Value, eval};

fn string(text: &str) -> Value {
    Value::string_from_utf8(text)
}

#[test]
fn named_and_computed_spellings_reach_one_property() {
    assert_eq!(
        eval(
            "var o = {}; o.k = 1; o['k'] += 1; o['' + 'k'] *= 5;
             var r = o.k; delete o.k; r + ':' + ('k' in o) + ':' + Object.keys(o).length;"
        ),
        Ok(string("10:false:0"))
    );
}

#[test]
fn numeric_spellings_stay_distinct() {
    assert_eq!(
        eval(
            "var o = { '01': 'padded', 1: 'index' };
             [o['01'], o[1], o['1'], o[01], Object.keys(o).join()].join('|');"
        ),
        Ok(string("padded|index|index|index|1,01"))
    );
    // A named operand that spells a canonical index still reaches the
    // indexed element of an array, and a non-canonical one does not.
    assert_eq!(
        eval("var a = ['x', 'y']; var r = { l: a.length }; r.l + ':' + a['1'] + ':' + a['01'];"),
        Ok(string("2:y:undefined"))
    );
}

#[test]
fn surrogate_keys_match_by_code_units() {
    // Lone halves are exact keys, distinct from each other and from U+FFFD.
    // (A key built by joining two halves still misses the literal pair's key
    // on the computed path: stores compare stored bytes until T056 M1.2.)
    assert_eq!(
        eval(
            "var o = {}; o['\\u{1F600}'] = 'pair'; o['\\uD83D'] = 'lone';
             [o['\\u{1F600}'], o['\\uD83D'], o['\\uDE00'], o['\\uFFFD'], Object.keys(o).length].join('|');"
        ),
        Ok(string("pair|lone|||2"))
    );
    // An astral identifier name is a named operand.
    assert_eq!(
        eval("var o = {}; o.\u{102A7} = 3; o['\\u{102A7}'] + o.\u{102A7};"),
        Ok(Value::number(6.0))
    );
}

#[test]
fn symbols_and_private_names_never_alias_strings() {
    assert_eq!(
        eval(
            "var s = Symbol('k'); var o = { k: 'string' }; o[s] = 'symbol';
             class C { #k = 'private'; read(x) { return x.#k + ':' + x.k; } }
             var c = new C(); c.k = 'public';
             [o.k, o[s], o['Symbol(k)'], c.read(c)].join('|');"
        ),
        Ok(string("string|symbol||private:public"))
    );
}

#[test]
fn named_access_preserves_accessors_and_proxies() {
    assert_eq!(
        eval(
            "var log = [];
             var target = { get g() { log.push('get:' + (this === p)); return 1; } };
             var p = new Proxy(target, {
                 get(t, key, receiver) { log.push('trap:' + String(key)); return Reflect.get(t, key, receiver); },
                 set(t, key, value, receiver) { log.push('set:' + String(key)); return Reflect.set(t, key, value, receiver); }
             });
             p.g; p.v = 2;
             log.join();"
        ),
        Ok(string("trap:g,get:true,set:v"))
    );
}

#[test]
fn enumeration_order_survives_named_insertion_and_reinsertion() {
    assert_eq!(
        eval(
            "var o = {}; o.b = 1; o[2] = 1; o.a = 1; o[1] = 1; delete o.b; o.b = 2;
             Object.keys(o).join();"
        ),
        Ok(string("1,2,a,b"))
    );
}

#[test]
fn objects_cross_eval_function_and_module_code_by_key() {
    assert_eq!(
        eval(
            "var shared = { a: 1 };
             var viaFunction = new Function('o', 'o.b = o.a + 1; return o.b;');
             var viaEval = eval('shared.c = viaFunction(shared) + 1; shared.c');
             [shared.a, shared.b, shared.c, viaEval].join();"
        ),
        Ok(string("1,2,3,3"))
    );
}

#[test]
fn computed_local_keyed_reads_handle_accessors_prototypes_proxies_and_exotics() {
    assert_eq!(
        eval(
            "function readLocal(o, k) {
                 var out = o[k];
                 return out;
             }
             function readAlias(o, k) {
                 o = o[k];
                 return o;
             }
             var proto = { inherited: 10, get pg() { return this.x + 1; } };
             var obj = Object.create(proto);
             obj.x = 41;
             obj['caf\u{00E9}'] = 'latin1';
             obj['\u{2603}'] = 'bmp';
             obj['\u{1F600}'] = 'pair';
             var getterCalls = 0;
             Object.defineProperty(obj, 'g', { get() { getterCalls++; return this.x; } });

             var nullObj = Object.create(null);
             nullObj.hit = 7;

             var proxyLog = [];
             var proxyTarget = { a: 3 };
             var proxy = new Proxy(proxyTarget, {
                 get(t, k, r) { proxyLog.push(String(k)); return Reflect.get(t, k, r); }
             });
             var childOfProxy = Object.create(proxy);

             var ta = new Int32Array([11, 22]);
             ta.extra = 99;
             var strObj = new String('ab');
             var sym = Symbol('s');
             Symbol.prototype.symProp = 'fromSymProto';

             var r = [
                 readLocal(obj, 'x'),
                 readLocal(obj, 'caf\u{00E9}'),
                 readLocal(obj, '\u{2603}'),
                 readLocal(obj, '\u{1F600}'),
                 readLocal(obj, 'inherited'),
                 readLocal(obj, 'missing'),
                 readLocal(obj, 'g'),
                 readLocal(obj, 'pg'),
                 readAlias(obj, 'x'),
                 readLocal(nullObj, 'hit'),
                 readLocal(nullObj, 'miss'),
                 readLocal(proxy, 'a'),
                 readLocal(childOfProxy, 'a'),
                 readLocal(ta, '0'),
                 readLocal(ta, '-1'),
                 readLocal(ta, '1.5'),
                 readLocal(ta, 'extra'),
                 readLocal(ta, -1),
                 readLocal(ta, 1e9),
                 readLocal(strObj, '0'),
                 readLocal(strObj, '2'),
                 readLocal(strObj, 'length'),
                 readLocal(sym, 'symProp'),
             ];
             Object.setPrototypeOf(obj, { inherited: 20 });
             r.push(readLocal(obj, 'inherited'), getterCalls, proxyLog.join(','));
             r.join('|');"
        ),
        Ok(string(
            "41|latin1|bmp|pair|10||41|42|41|7||3|3|11|||99|||a||2|fromSymProto|20|1|a,a"
        ))
    );
}

#[test]
fn typed_array_direct_into_dst_reads_and_writes_preserve_spec_edge_cases() {
    assert_eq!(
        eval(
            r#"
            function run() {
                const f64 = new Float64Array([1.5, -2.25]);
                const i32 = new Int32Array([-10, 20]);
                const u32 = new Uint32Array([0, 4294967295]);
                const u8 = new Uint8Array([0, 255]);
                const f32 = new Float32Array([0.5, 1.5]);
                const i16 = new Int16Array([-32768, 32767]);
                const u16 = new Uint16Array([0, 65535]);
                const i8 = new Int8Array([-128, 127]);
                const u8c = new Uint8ClampedArray([10, 250]);
                const bi64 = new BigInt64Array([-9n, 9n]);
                const bu64 = new BigUint64Array([0n, 18446744073709551615n]);

                // Overwrite heap-holding dst slot via GetProp and GetPropIndex
                let dst = { tag: "heap" };
                let idx = 1;
                dst = f64[idx];
                const rF64 = dst;
                dst = "heap-str";
                dst = i32[0];
                const rI32 = dst;

                // Same-register GetProp / GetPropIndex (dst == obj_reg)
                let same = new Int32Array([77, 88]);
                same = same[idx];
                let sameLit = new Float64Array([12.5]);
                sameLit = sameLit[0];

                // Dynamic SetProp with wrapping/clamping/non-number primitives and value result
                f64[idx] = 4.5;
                i32[idx] = 2147483648;
                u32[0] = -1;
                u8[0] = 258;
                f32[0] = 2.25;
                i16[0] = 32768;
                u16[0] = -1;
                i8[0] = 128;
                u8c[0] = 2.5;
                u8c[1] = 300;
                const keepRes = (u8[1] = "12");

                // OOB & detached reads write undefined into previously-heap dst
                let oobDst = { a: 1 };
                oobDst = f64[9];
                const oobLit = f64[9];
                const ab = new ArrayBuffer(16);
                const det = new Float64Array(ab);
                det[0] = 3.25;
                ab.transfer();
                let detDst = "alive";
                detDst = det[0 | 0];
                const detLit = det[0];

                // Resizable & length-tracking fallback
                const rab = new ArrayBuffer(16, { maxByteLength: 32 });
                const track = new Int32Array(rab);
                track[0] = 101;
                track[3] = 404;
                rab.resize(8);
                const shrunk = [track[0 | 0], track[3 | 0] === undefined];
                rab.resize(16);
                const regrown = track[3 | 0];

                // BigInt fallback
                bi64[0] = -123n;
                bu64[0] = 456n;

                return [
                    rF64, rI32, same, sameLit,
                    f64[1], i32[1], u32[0], u8[0], u8[1], keepRes,
                    f32[0], i16[0], u16[0], i8[0], u8c[0], u8c[1],
                    oobDst === undefined, oobLit === undefined,
                    detDst === undefined, detLit === undefined,
                    shrunk[0], shrunk[1], regrown,
                    String(bi64[0 | 0]), String(bu64[0])
                ].join(",");
            }
            run();
            "#
        ),
        Ok(string(
            "-2.25,-10,88,12.5,4.5,-2147483648,4294967295,2,12,12,2.25,-32768,65535,-128,2,255,true,true,true,true,101,true,0,-123,456"
        ))
    );
}

#[test]
fn property_ic_mono_poly_mega_and_computed_string_reads_preserve_semantics() {
    assert_eq!(
        eval(
            r#"
            function readX(o) { return o.x; }
            function writeX(o, v) { 'use strict'; o.x = v; }
            function callM(o) { return o.m(); }
            function readFnProp(f) { return f.tag; }
            function readFnCall(f) { return f.call; }
            function readDyn(o, k) {
                let out = { prev: 1 };
                out = o[k];
                return out;
            }
            function readDynSameObj(o, k) { o = o[k]; return o; }
            function readDynSameKey(o, k) { k = o[k]; return k; }

            // 1. Monomorphic own data, prototype constant, function props, and writes
            const proto = { x: 100, m() { return this.a + 1; } };
            const mono1 = Object.create(proto); mono1.a = 10;
            const mono2 = Object.create(proto); mono2.a = 20;
            const protoConstReads = [readX(mono1), readX(mono2), callM(mono1), callM(mono2)];
            proto.x = 200;
            const afterProtoMut = readX(mono1);

            const f1 = function() {}; f1.tag = "F1";
            const f2 = function() {}; f2.tag = "F2";
            const fnReads = [
                readFnProp(f1), readFnProp(f2),
                readFnCall(f1) === Function.prototype.call,
                readFnCall(f2) === Function.prototype.call
            ];

            // 2. Monomorphic & polymorphic writes: primitive, heap, read-only, accessor
            const w1 = { x: 1 };
            const w2 = { y: 0, x: 2 };
            const wRo = Object.defineProperty({}, "x", { value: 7, writable: false });
            let accVal = 0;
            const wAcc = { get x() { return accVal; }, set x(v) { accVal = v * 2; } };
            writeX(w1, 10);
            writeX(w1, "str");
            writeX(w1, { nested: 3 });
            writeX(w1, 42);
            writeX(w2, 99);
            let roThrew = false;
            try { writeX(wRo, 8); } catch (e) { roThrew = e instanceof TypeError; }
            writeX(wAcc, 21);

            // 3. Megamorphic (>4 shapes) own-data, missing, inherited constant, dictionary
            const mProto = { inherited: "P1" };
            const shapes = [
                Object.assign(Object.create(mProto), { a: 1, x: 11 }),
                Object.assign(Object.create(mProto), { b: 1, x: 22 }),
                Object.assign(Object.create(mProto), { c: 1, x: 33 }),
                Object.assign(Object.create(mProto), { d: 1, x: 44 }),
                Object.assign(Object.create(mProto), { e: 1, x: 55 }),
                Object.assign(Object.create(mProto), { f: 1, x: 66 }),
            ];
            function megaRead(o) { return o.x; }
            function megaMissing(o) { return o.nope; }
            function megaInherited(o) { return o.inherited; }
            let megaSum = 0;
            for (let r = 0; r < 3; r++) {
                for (const s of shapes) megaSum += megaRead(s);
            }
            const megaMissAllUndef = shapes.every(s => megaMissing(s) === undefined)
                && shapes.every(s => megaMissing(s) === undefined);
            const megaInhBefore = shapes.every(s => megaInherited(s) === "P1")
                && shapes.every(s => megaInherited(s) === "P1");
            mProto.inherited = "P2";
            const megaInhAfter = shapes.every(s => megaInherited(s) === "P2");

            // Dictionary object on megamorphic site
            const dict = { a: 1, b: 2, x: 77 };
            delete dict.a;
            const dictBefore = megaRead(dict);
            dict.x = 88;
            const dictUpdated = megaRead(dict);
            delete dict.x;
            const dictDeleted = megaRead(dict) === undefined;

            // 4. Computed string-key reads (ordinary, null-proto, same-reg, String wrapper)
            const plain = { k: 5, s: "hi" };
            const nullP = Object.create(null); nullP.k = 9;
            const strWrap = new String("xyz");
            strWrap.custom = "own";
            const dynRes = [
                readDyn(plain, "k"),
                readDyn(plain, "missing") === undefined,
                readDyn(nullP, "k"),
                readDyn(nullP, "missing") === undefined,
                readDynSameObj(plain, "s"),
                readDynSameKey(plain, "k"),
                readDyn(strWrap, "0"),
                readDyn(strWrap, "2"),
                readDyn(strWrap, "length"),
                readDyn(strWrap, "custom"),
                readDyn(strWrap, "missing") === undefined,
                typeof readDyn(strWrap, "slice"),
            ];

            [
                ...protoConstReads, afterProtoMut,
                ...fnReads,
                w1.x, w2.x, roThrew, wRo.x, accVal,
                megaSum, megaMissAllUndef, megaInhBefore, megaInhAfter,
                dictBefore, dictUpdated, dictDeleted,
                ...dynRes
            ].join("|");
            "#
        ),
        Ok(string(
            "100|100|11|21|200|F1|F2|true|true|42|99|true|7|42|693|true|true|true|77|88|true|5|true|9|true|hi|5|x|z|3|own|true|function"
        ))
    );
}
