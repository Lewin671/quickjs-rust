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
