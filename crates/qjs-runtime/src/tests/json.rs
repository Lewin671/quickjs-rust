use crate::{Value, eval};

#[test]
fn evaluates_json_builtins() {
    assert_eq!(
        eval("typeof JSON;"),
        Ok(Value::string("object".to_owned().into()))
    );
    assert_eq!(
        eval("Object.prototype.toString.call(JSON);"),
        Ok(Value::string("[object JSON]".to_owned().into()))
    );
    assert_eq!(eval("JSON.parse.length;"), Ok(Value::number(2.0)));
    assert_eq!(eval("JSON.rawJSON.length;"), Ok(Value::number(1.0)));
    assert_eq!(eval("JSON.isRawJSON.length;"), Ok(Value::number(1.0)));
    assert_eq!(eval("JSON.stringify.length;"), Ok(Value::number(3.0)));
    assert_eq!(eval("JSON.parse('null');"), Ok(Value::null()));
    assert_eq!(eval("JSON.parse('true');"), Ok(Value::boolean(true)));
    assert_eq!(eval("JSON.parse('-12.5e2');"), Ok(Value::number(-1250.0)));
    assert_eq!(
        eval("JSON.parse('\"text\"');"),
        Ok(Value::string("text".to_owned().into()))
    );
    assert_eq!(
        eval("JSON.parse('\"line\\\\nfeed\"');"),
        Ok(Value::string("line\nfeed".to_owned().into()))
    );
    assert_eq!(
        eval("JSON.parse('[1, true, null]')[1];"),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval("let value = JSON.parse('{\"a\":1,\"b\":[2]}'); value.b[0];"),
        Ok(Value::number(2.0))
    );
    assert_eq!(
        eval("JSON.stringify({a: 1, b: [true, null], c: undefined});"),
        Ok(Value::string(
            "{\"a\":1,\"b\":[true,null]}".to_owned().into()
        ))
    );
    assert_eq!(
        eval("JSON.stringify(['x', undefined, NaN, Infinity]);"),
        Ok(Value::string("[\"x\",null,null,null]".to_owned().into()))
    );
    assert_eq!(eval("JSON.stringify(undefined);"), Ok(Value::undefined()));
    assert_eq!(
        eval("JSON.stringify(JSON.rawJSON(1.1));"),
        Ok(Value::string("1.1".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let parsed = JSON.parse(JSON.stringify({x: JSON.rawJSON('true'), y: JSON.rawJSON('\"text\"')})); parsed.x + ':' + parsed.y;"
        ),
        Ok(Value::string("true:text".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let raw = JSON.rawJSON(null); Object.getPrototypeOf(raw) === null && Object.hasOwn(raw, 'rawJSON') && Object.getOwnPropertyNames(raw).join() === 'rawJSON' && Object.isFrozen(raw) && JSON.isRawJSON(raw) && !JSON.isRawJSON({ rawJSON: 'null' });"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(
            "let caught = false; try { JSON.parse('{bad'); } catch (error) { caught = error instanceof SyntaxError; } caught;"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(
            "let caught = false; try { JSON.rawJSON([]); } catch (error) { caught = error instanceof SyntaxError; } caught;"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(
            "let caught = false; try { JSON.rawJSON('{\"x\":1}'); } catch (error) { caught = error instanceof SyntaxError; } caught;"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(
            "let rejected = 0; for (let text of ['', ' 1', '1 ', '\\t1', '1\\n', '\\r1', '1\\r']) { try { JSON.rawJSON(text); } catch (error) { if (error instanceof SyntaxError) rejected++; } } rejected;"
        ),
        Ok(Value::number(7.0))
    );
}

#[test]
fn json_parse_preserves_ordered_data_property_semantics() {
    assert_eq!(
        eval(
            r#"
            let setterCalls = 0;
            Object.defineProperty(Object.prototype, 'inherited', {
                set: function() { setterCalls++; },
                configurable: true
            });
            let value = JSON.parse('{"b":1,"2":2,"a":3,"1":4,"b":5,"__proto__":6,"inherited":7,"01":8,"4294967295":9}');
            let descriptor = Object.getOwnPropertyDescriptor(value, 'b');
            let result = [
                Object.getOwnPropertyNames(value).join(','),
                value.b,
                descriptor.writable + ':' + descriptor.enumerable + ':' + descriptor.configurable,
                Object.getPrototypeOf(value) === Object.prototype,
                setterCalls,
                value.__proto__,
                value.inherited
            ].join('|');
            delete Object.prototype.inherited;
            result;
            "#,
        ),
        Ok(Value::string(
            "1,2,b,a,__proto__,inherited,01,4294967295|5|true:true:true|true|0|6|7"
                .to_owned()
                .into(),
        ))
    );
}

#[test]
fn json_parse_preserves_small_and_dynamic_storage_order_after_mutation() {
    assert_eq!(
        eval(
            r#"
            let small = JSON.parse('{"2":2,"b":2,"1":1,"c":3,"d":4,"e":5,"f":6,"g":7}');
            let large = JSON.parse('{"a":1,"b":2,"c":3,"d":4,"e":5,"f":6,"g":7,"h":8,"i":9}');
            let collapsed = JSON.parse('{"a":1,"b":2,"c":3,"d":4,"e":5,"f":6,"g":7,"h":8,"a":9}');
            delete small.b;
            small.b = 8;
            delete large.a;
            large.a = 10;
            delete collapsed.b;
            collapsed.b = 10;
            Object.keys(small).join(',') + '|' + Object.keys(large).join(',') + '|' +
                Object.keys(collapsed).join(',') + ':' + collapsed.a;
            "#,
        ),
        Ok(Value::string(
            "1,2,c,d,e,f,g,b|b,c,d,e,f,g,h,i,a|a,c,d,e,f,g,h,b:9"
                .to_owned()
                .into(),
        ))
    );
}

#[test]
fn json_parse_duplicate_heavy_object_keeps_first_order_and_last_values() {
    assert_eq!(
        eval(
            r#"
            let value = JSON.parse('{"a":0,"b":1,"c":2,"d":3,"a":4,"b":5,"c":6,"d":7,"a":8,"b":9,"c":10,"d":11,"a":12,"b":13,"c":14,"d":15,"a":16,"b":17,"c":18,"d":19,"a":20,"b":21,"c":22,"d":23,"a":24,"b":25,"c":26,"d":27,"a":28,"b":29,"c":30,"d":31}');
            Object.keys(value).join(',') + '|' + [value.a, value.b, value.c, value.d].join(',');
            "#,
        ),
        Ok(Value::string("a,b,c,d|28,29,30,31".to_owned().into()))
    );
}

#[test]
fn json_stringify_observes_replacer_and_wrapper_semantics() {
    assert_eq!(
        eval(
            "let n = new Number(10); n.toString = function() { return 'toString'; }; n.valueOf = function() { throw new Error('bad'); }; JSON.stringify({10: 1, toString: 2}, [n]);"
        ),
        Ok(Value::string("{\"toString\":2}".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let s = new String('str'); s.toString = function() { return 'toString'; }; s.valueOf = function() { throw new Error('bad'); }; JSON.stringify({str: 1, toString: 2}, [s]);"
        ),
        Ok(Value::string("{\"toString\":2}".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let value = {}; let wrapper; JSON.stringify(value, function() { wrapper = this; }); Object.getPrototypeOf(wrapper) === Object.prototype && Object.getOwnPropertyNames(wrapper).join() === '' && Object.getOwnPropertyDescriptor(wrapper, '').value === value;"
        ),
        Ok(Value::boolean(true))
    );
}

#[test]
fn json_stringify_space_and_primitive_wrappers_use_conversion() {
    assert_eq!(
        eval("JSON.stringify({first: undefined, keep: 1, last: function() {}}, null, 2);"),
        Ok(Value::string("{\n  \"keep\": 1\n}".to_owned().into()))
    );
    assert_eq!(
        eval("JSON.stringify({a:{b:1}}, null, new Number(2));"),
        Ok(Value::string(
            "{\n  \"a\": {\n    \"b\": 1\n  }\n}".to_owned().into()
        ))
    );
    assert_eq!(
        eval(
            "let n = new Number(1); n.valueOf = function() { return 3; }; JSON.stringify({a:1}, null, n);"
        ),
        Ok(Value::string("{\n   \"a\": 1\n}".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let s = new String('x'); s.toString = function() { return '--'; }; JSON.stringify({a:1}, null, s);"
        ),
        Ok(Value::string("{\n--\"a\": 1\n}".to_owned().into()))
    );
    assert_eq!(
        eval("let n = new Number(1); n.valueOf = function() { return 2; }; JSON.stringify([n]);"),
        Ok(Value::string("[2]".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let s = new String('x'); s.toString = function() { return 'ok'; }; JSON.stringify([s]);"
        ),
        Ok(Value::string("[\"ok\"]".to_owned().into()))
    );
}

#[test]
fn json_stringify_to_json_proxy_and_cycle_semantics() {
    assert_eq!(
        eval("let a = [true]; a.toJSON = function() {}; JSON.stringify(a);"),
        Ok(Value::undefined())
    );
    assert_eq!(
        eval("JSON.stringify({ toJSON: function() { return [false]; } });"),
        Ok(Value::string("[false]".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let objectProxy = new Proxy({}, { getOwnPropertyDescriptor() { return { value: 1, writable: true, enumerable: true, configurable: true }; }, get() { return 1; }, ownKeys() { return ['a', 'b']; } }); JSON.stringify(new Proxy(objectProxy, {}));"
        ),
        Ok(Value::string("{\"a\":1,\"b\":1}".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let arr = []; let circular = [arr]; arr.toJSON = function() { return circular; }; let caught = false; try { JSON.stringify(circular); } catch (error) { caught = error instanceof TypeError; } caught;"
        ),
        Ok(Value::boolean(true))
    );
}

#[test]
fn json_stringify_escapes_strings_and_unpaired_surrogates() {
    assert_eq!(
        eval(r#"JSON.stringify("😀\"\\\\\b\f\n\r\t\u0001");"#),
        Ok(Value::string(
            r#""😀\"\\\\\b\f\n\r\t\u0001""#.to_owned().into()
        ))
    );
    assert_eq!(
        eval("JSON.stringify(String.fromCharCode(0xD83D, 0xDE00));"),
        Ok(Value::string("\"😀\"".to_owned().into()))
    );
    assert_eq!(
        eval("JSON.stringify(String.fromCharCode(0xD834));"),
        Ok(Value::string("\"\\ud834\"".to_owned().into()))
    );
}

#[test]
fn json_preserves_wtf16_at_the_surrogate_sentinel_boundary() {
    let direct_source = format!(
        "let direct = '{}'; let parsed = JSON.parse('\\\"{}\\\"'); let escaped = JSON.parse('\\\"\\\\udb80\\\\udc00\\\"'); let lone = JSON.parse('\\\"\\\\ud800\\\"'); [parsed === direct, parsed.length, escaped === direct, escaped.length, lone.length, lone.charCodeAt(0), JSON.parse(JSON.stringify(direct)) === direct].join(':');",
        '\u{F0000}', '\u{F0000}'
    );
    assert_eq!(
        eval(&direct_source),
        Ok(Value::string(
            "true:2:true:2:1:55296:true".to_owned().into()
        ))
    );
}

#[test]
fn json_parse_reviver_observes_context_and_forward_modifications() {
    assert_eq!(
        eval(
            r#"
            let log = [];
            let value = JSON.parse('{"a":1,"b":2,"a":3}', function(key, value, context) {
                if (key !== '') log.push(key + ':' + value + ':' + context.source);
                return value;
            });
            value.a + '|' + log.join(',');
            "#,
        ),
        Ok(Value::string("3|a:3:3,b:2:2".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let log = []; JSON.parse('{\"a\":1,\"b\":[2]}', function(k, v, c) { log.push(k + ':' + String(c.source)); return v; }); log.join('|');"
        ),
        Ok(Value::string(
            "a:1|0:2|b:undefined|:undefined".to_owned().into()
        ))
    );
    assert_eq!(
        eval(
            "let log = []; let out = JSON.parse('[1,2]', function(k, v, c) { log.push(k + ':' + String(v) + ':' + String(c.source)); if (k === '0') this[1] = 3; return this[k]; }); out.join(',') + '|' + log.join('|');"
        ),
        Ok(Value::string(
            "1,3|0:1:1|1:3:undefined|:1,3:undefined".to_owned().into()
        ))
    );
    assert_eq!(
        eval(
            "let wrapper; JSON.parse('2', function() { wrapper = this; }); Object.getPrototypeOf(wrapper) === Object.prototype && Object.getOwnPropertyNames(wrapper).join() === '' && Object.getOwnPropertyDescriptor(wrapper, '').value === 2;"
        ),
        Ok(Value::boolean(true))
    );
}

#[test]
fn json_parse_reviver_uses_property_internal_methods() {
    assert_eq!(
        eval(
            r#"
            let gets = 0;
            let observed = '';
            JSON.parse('[0,1]', function(k, v, c) {
                if (k === '0') {
                    Object.defineProperty(this, '1', {
                        configurable: true,
                        get: function() { gets++; return 1; }
                    });
                }
                if (k === '1') observed = gets + ':' + v + ':' + c.source;
                return v;
            });
            observed + '|' + gets;
            "#,
        ),
        Ok(Value::string("1:1:1|1".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let object = JSON.parse('{\"a\":1,\"b\":2}', function(k, v) { if (k === 'a') Object.defineProperty(this, 'b', { configurable: false }); if (k === 'b') return 22; return v; }); object.a + ':' + object.b;"
        ),
        Ok(Value::string("1:2".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let array = JSON.parse('[1,2]', function(k, v) { if (k === '0') Object.defineProperty(this, '1', { configurable: false }); if (k === '1') return; return v; }); array[0] + ':' + array.hasOwnProperty('1') + ':' + array[1];"
        ),
        Ok(Value::string("1:true:2".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let marker = {}; let bad = new Proxy([0], { deleteProperty() { throw marker; } }); let caught = false; try { JSON.parse('[0,0]', function(k, v) { if (k === '0') this[1] = bad; }); } catch (error) { caught = error === marker; } caught;"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(
            "let marker = {}; let bad = new Proxy({}, { ownKeys() { throw marker; } }); let caught = false; try { JSON.parse('[0,0]', function(k, v) { if (k === '0') this[1] = bad; return v; }); } catch (error) { caught = error === marker; } caught;"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(
            "let target = { a: 1 }; let proxy = new Proxy(target, { ownKeys() { return ['a']; }, getOwnPropertyDescriptor() { return { value: 1, enumerable: true, configurable: true }; }, get(t, k) { return t[k]; } }); let log = []; JSON.parse('[0,0]', function(k, v) { if (k === '0') this[1] = proxy; log.push(k); return v; }); log.join(',');"
        ),
        Ok(Value::string("0,a,1,".to_owned().into()))
    );
}

#[test]
fn stringify_escapes_only_what_needs_escaping_between_plain_runs() {
    assert_eq!(
        eval(
            r#"[JSON.stringify("plain"), JSON.stringify('q"b\\s/'),
                JSON.stringify("\b\f\n\r\t\u0001\u001f\u007f"),
                JSON.stringify("héllo 世界 😀"), JSON.stringify("\ud800x\udfff"),
                JSON.stringify("a😀b"), JSON.stringify("\udc00\ud800"),
                JSON.stringify({ "k\"ey": "v " })].join("|");"#
        ),
        Ok(Value::string(
            "\"plain\"|\"q\\\"b\\\\s/\"|\"\\b\\f\\n\\r\\t\\u0001\\u001f\u{7f}\"|\"héllo 世界 😀\"|\"\\ud800x\\udfff\"|\"a😀b\"|\"\\udc00\\ud800\"|{\"k\\\"ey\":\"v \"}"
                .to_owned()
                .into()
        ))
    );
}

#[test]
fn stringify_reads_array_elements_by_index_and_writes_numbers_in_place() {
    assert_eq!(
        eval(
            "var out = []; \
             var a = [1, , 3]; out.push(JSON.stringify(a)); \
             Object.defineProperty(Array.prototype, 1, { get: function () { return \"proto\"; }, configurable: true }); \
             var holey = JSON.stringify([0, , 2]); delete Array.prototype[1]; out.push(holey); \
             out.push(JSON.stringify([{ toJSON: function (k) { return \"k\" + k; } }, 5])); \
             out.push(JSON.stringify([7, 8], function (k, v) { return typeof v === \"number\" ? k + \":\" + v : v; })); \
             out.push(JSON.stringify([-0, 1e21, 1e-7, 0.000001, 1.5, NaN, -Infinity, 123456789012345680000, 2 ** 53])); \
             out.push(JSON.stringify([[1, [2, [3]]], { a: [4] }])); \
             out.push(\"a\" + 1.5, 1e21 + \"\", -0 + \"\", \"x\" + null + undefined + true, 0.000001 + \"s\", 1e-7 + \"s\", 123 + \"px\"); \
             out.join(\"|\");"
        ),
        Ok(Value::string(
            "[1,null,3]|[0,\"proto\",2]|[\"k0\",5]|[\"0:7\",\"1:8\"]|[0,1e+21,1e-7,0.000001,1.5,null,null,123456789012345680000,9007199254740992]|[[1,[2,[3]]],{\"a\":[4]}]|a1.5|1e+21|0|xnullundefinedtrue|0.000001s|1e-7s|123px"
                .to_owned()
                .into()
        ))
    );
}

#[test]
fn parse_shares_repeated_keys_without_sharing_objects() {
    assert_eq!(
        eval(
            "var out = []; \
             var rows = JSON.parse('[{\"a\":1,\"b\":2},{\"a\":3,\"b\":4,\"a\":5},{\"__proto__\":7,\"b\\\\u0041\":8}]'); \
             out.push(rows.map(function (r) { return Object.keys(r).join(\"+\") + \"=\" + Object.keys(r).map(function (k) { return r[k]; }).join(\"+\"); }).join(\";\")); \
             out.push(Object.getPrototypeOf(rows[2]) === Object.prototype, rows[2].__proto__); \
             var big = \"{\"; for (var i = 0; i < 300; i++) big += (i ? \",\" : \"\") + '\"k' + i + '\":' + i; big += \"}\"; \
             var o = JSON.parse(big); out.push(Object.keys(o).length, o.k299, o.k0); \
             var rs = JSON.parse('[{\"x\":1},{\"x\":2}]'); rs[0].x = 9; rs[0].y = 1; out.push(rs[1].x, Object.keys(rs[1]).join()); \
             out.join(\"|\");"
        ),
        Ok(Value::string(
            "a+b=1+2;a+b=5+4;__proto__+bA=7+8|true|7|300|299|0|2|x"
                .to_owned()
                .into()
        ))
    );
}
