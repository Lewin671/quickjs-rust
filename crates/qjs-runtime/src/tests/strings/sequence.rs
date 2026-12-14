use crate::{Value, eval};

#[test]
fn evaluates_string_sequence_builtins() {
    assert_eq!(
        eval("'a'.concat('b', 3, true);"),
        Ok(Value::string("ab3true".to_owned().into()))
    );
    assert_eq!(
        eval("'abcdef'.slice(1, 4);"),
        Ok(Value::string("bcd".to_owned().into()))
    );
    assert_eq!(
        eval("'abcdef'.slice(-3);"),
        Ok(Value::string("def".to_owned().into()))
    );
    assert_eq!(
        eval(
            "function f() {} f.valueOf = function() { return 'gnulluna'; }; f.toString = function() { return f; }; Function.prototype.slice = String.prototype.slice; f.slice(null, Function().slice(f, 5).length);"
        ),
        Ok(Value::string("gnull".to_owned().into()))
    );
    assert_eq!(
        eval("String.prototype.split.length;"),
        Ok(Value::number(2.0))
    );
    assert_eq!(
        eval("'hello'.split('l').join('|');"),
        Ok(Value::string("he||o".to_owned().into()))
    );
    assert_eq!(
        eval("'hello'.split('l', 2).join('|');"),
        Ok(Value::string("he|".to_owned().into()))
    );
    assert_eq!(
        eval("'hello'.split(undefined).join('|');"),
        Ok(Value::string("hello".to_owned().into()))
    );
    assert_eq!(
        eval("'abc'.split('', 2).join('|');"),
        Ok(Value::string("a|b".to_owned().into()))
    );
    assert_eq!(eval("'abc'.split('x').length;"), Ok(Value::number(1.0)));
    assert_eq!(eval("'abc'.split('b', 0).length;"), Ok(Value::number(0.0)));
    assert_eq!(
        eval("'hello'.split(/l/).join('|');"),
        Ok(Value::string("he||o".to_owned().into()))
    );
    assert_eq!(
        eval("'hello'.split(/l/, 2).join('|');"),
        Ok(Value::string("he|".to_owned().into()))
    );
    assert_eq!(
        eval("'one two three'.split(/ /, 2).join('|');"),
        Ok(Value::string("one|two".to_owned().into()))
    );
    assert_eq!(
        eval("'abc'.split(/[a-z]/).join('|');"),
        Ok(Value::string("|||".to_owned().into()))
    );
    assert_eq!(
        eval("'x'.split(/.?/).join('|');"),
        Ok(Value::string("|".to_owned().into()))
    );
    assert_eq!(
        eval("'x'.split(/\\w/).join('|');"),
        Ok(Value::string("|".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let calls = 0; let separator = {}; separator[Symbol.split] = function(input, limit) { calls++; return this === separator && input === 'abc' && limit === 'limit' ? 'ok' : 'bad'; }; 'abc'.split(separator, 'limit') + ':' + calls;"
        ),
        Ok(Value::string("ok:1".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let separator = { toString: function() { return '2'; }, valueOf: function() { throw 'bad'; } }; separator[Symbol.split] = null; 'a2b2c'.split(separator).join('|');"
        ),
        Ok(Value::string("a|b|c".to_owned().into()))
    );
    assert_eq!(
        eval(
            "Object.defineProperty(String.prototype, Symbol.split, { configurable: true, get: function() { throw 'bad'; } }); let out = 'a,b,c'.split(',').join('|'); delete String.prototype[Symbol.split]; out;"
        ),
        Ok(Value::string("a|b|c".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let caught = false; let separator = {}; separator[Symbol.split] = 1; try { 'abc'.split(separator); } catch (error) { caught = error instanceof TypeError; } caught;"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval("'hello'.split(new RegExp).join('|');"),
        Ok(Value::string("h|e|l|l|o".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let original = RegExp.prototype[Symbol.split]; RegExp.prototype[Symbol.split] = function(input, limit) { return this.source + ':' + input + ':' + limit; }; let result = 'abc'.split(/b/, 7); RegExp.prototype[Symbol.split] = original; result;"
        ),
        Ok(Value::string("b:abc:7".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let called = false; let separator = { toString: function() { called = true; return 'x'; } }; 'abc'.split(separator, 0); called;"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval("String.prototype.substring.length;"),
        Ok(Value::number(2.0))
    );
    assert_eq!(
        eval("String.prototype.substr.length;"),
        Ok(Value::number(2.0))
    );
    assert_eq!(
        eval("'abcdef'.substring(1, 4);"),
        Ok(Value::string("bcd".to_owned().into()))
    );
    assert_eq!(
        eval("'abcdef'.substring(4, 1);"),
        Ok(Value::string("bcd".to_owned().into()))
    );
    assert_eq!(
        eval("'abcdef'.substring(-3, 2);"),
        Ok(Value::string("ab".to_owned().into()))
    );
    assert_eq!(
        eval("'abcdef'.substring(3);"),
        Ok(Value::string("def".to_owned().into()))
    );
    assert_eq!(
        eval(
            "function f() {} f.valueOf = function() { return 'gnulluna'; }; Function.prototype.substring = String.prototype.substring; f.substring(null, Function());"
        ),
        Ok(Value::string(crate::JsString::default()))
    );
    assert_eq!(
        eval("'abcdef'.substr(1, 3);"),
        Ok(Value::string("bcd".to_owned().into()))
    );
    assert_eq!(
        eval("'abcdef'.substr(-2);"),
        Ok(Value::string("ef".to_owned().into()))
    );
    assert_eq!(
        eval("'abcdef'.substr(-20, 2);"),
        Ok(Value::string("ab".to_owned().into()))
    );
    assert_eq!(
        eval("'abcdef'.substr(2, -1);"),
        Ok(Value::string(crate::JsString::default()))
    );
    assert_eq!(
        eval("'abcdef'.substr(2, 2.8);"),
        Ok(Value::string("cd".to_owned().into()))
    );
    assert_eq!(
        eval("'abcdef'.substr(Infinity, 1);"),
        Ok(Value::string(crate::JsString::default()))
    );
    assert_eq!(
        eval("'a😀bc'.slice(1, 3) + ':' + 'a😀bc'.substr(1, 2) + ':' + 'a😀bc'.substring(3, 1);"),
        Ok(Value::string("😀:😀:😀".to_owned().into()))
    );
    assert_eq!(
        eval("'😀x'.slice(0, 1).charCodeAt(0) + ':' + '😀x'.slice(1, 2).charCodeAt(0);"),
        Ok(Value::string("55357:56832".to_owned().into()))
    );
    assert_eq!(
        eval(
            "'abcdef'.slice(NaN, Infinity) + ':' + 'abcdef'.slice(-Infinity, -1) + ':' + 'abcdef'.slice(Infinity, -Infinity);"
        ),
        Ok(Value::string("abcdef:abcde:".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let log = ''; let receiver = { toString: function() { log += 'this'; return 'abcdef'; } }; let start = { valueOf: function() { log += ':start'; return 1; } }; let end = { valueOf: function() { log += ':end'; return 4; } }; let out = String.prototype.slice.call(receiver, start, end); out + ':' + log;"
        ),
        Ok(Value::string("bcd:this:start:end".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let converted = false; let index = { valueOf: function() { converted = true; return 1; } }; let caught = false; try { String.prototype.slice.call(Symbol('x'), index, 2); } catch (error) { caught = error instanceof TypeError; } caught + ':' + converted;"
        ),
        Ok(Value::string("true:false".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let caught = false; try { ''.repeat(Infinity); } catch (error) { caught = error instanceof RangeError; } caught;"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(
            "let caught = false; try { ''.repeat(-1); } catch (error) { caught = error instanceof RangeError; } caught;"
        ),
        Ok(Value::boolean(true))
    );
}

#[test]
fn preserves_utf16_at_the_surrogate_sentinel_boundary() {
    let direct_source = format!(
        "let direct = '{}'; let escaped = '\\u{{F0000}}'; let point = String.fromCodePoint(0xF0000); let units = String.fromCharCode(0xDB80, 0xDC00); [direct.length, direct.codePointAt(0), direct.charCodeAt(0), direct.charCodeAt(1), direct === escaped, direct === point, direct === units].join(':');",
        '\u{F0000}'
    );
    assert_eq!(
        eval(&direct_source),
        Ok(Value::string(
            "2:983040:56192:56320:true:true:true".to_owned().into()
        ))
    );

    assert_eq!(
        eval(
            "let value = '\\u{F0000}'; [value.slice(0, 1).charCodeAt(0), value.slice(1, 2).charCodeAt(0), value.substring(0, 1).charCodeAt(0), value.substring(1, 2).charCodeAt(0), value.substr(0, 1).charCodeAt(0), value.substr(1, 1).charCodeAt(0)].join(':');"
        ),
        Ok(Value::string(
            "56192:56320:56192:56320:56192:56320".to_owned().into()
        ))
    );

    assert_eq!(
        eval(
            "let lone = String.fromCharCode(0xD800); [lone.length, lone.codePointAt(0), lone.charCodeAt(0), lone.slice(0, 1) === lone, lone.substring(0, 1) === lone, lone.substr(0, 1) === lone].join(':');"
        ),
        Ok(Value::string(
            "1:55296:55296:true:true:true".to_owned().into()
        ))
    );

    let template_source = format!(
        "function tag(strings) {{ return strings[0].length + ':' + strings.raw[0].length; }} [tag`{}`, tag`\\u{{F0000}}`].join(':');",
        '\u{F0000}'
    );
    assert_eq!(
        eval(&template_source),
        Ok(Value::string("2:2:2:9".to_owned().into()))
    );

    assert_eq!(
        eval(
            "let value = '\\u{F0000}'; let iterated = Array.from(value)[0]; let decoded = decodeURIComponent('%F3%B0%80%80'); [iterated === value, iterated.length, value.toLowerCase() === value, value.toUpperCase() === value, decoded === value, decoded.length].join(':');"
        ),
        Ok(Value::string("true:2:true:true:true:2".to_owned().into()))
    );

    assert_eq!(
        eval(
            "let value = '\\u{F0000}'; [/.*/u.exec(value)[0] === value, /./u.exec(value)[0] === value, /./u.exec(value)[0].length, /./.exec(value)[0].charCodeAt(0), /^(.)$/u.exec(value)[1] === value, value.match(/./gu).length, value.match(/./g).length, new RegExp(value, 'u').test(value)].join(':');"
        ),
        Ok(Value::string(
            "true:true:2:56192:true:1:2:true".to_owned().into()
        ))
    );

    assert_eq!(
        eval(
            "let value = '\\u{F0000}'; let parts = value.split(''); [encodeURIComponent(value), String.raw({raw: [value]}) === value, value.concat(value).length, value.repeat(2).length, ''.padEnd(2, value) === value, value.replace(/(.)/u, '$1') === value, value.replaceAll(value, value) === value, parts.length, parts[0].charCodeAt(0), parts[1].charCodeAt(0)].join(':');"
        ),
        Ok(Value::string(
            "%F3%B0%80%80:true:4:4:true:true:true:2:56192:56320"
                .to_owned()
                .into()
        ))
    );

    assert_eq!(
        eval(
            "let value = '\\u{F0000}'; let lone = String.fromCharCode(0xD800); let fromEval = eval(\"'\" + value + \"'\"); let loneFromEval = eval(\"'\" + lone + \"'\"); let fromFunction = Function(\"return '\" + value + \"';\")(); [fromEval === value, fromEval.length, loneFromEval === lone, loneFromEval.length, fromFunction === value, fromFunction.length].join(':');"
        ),
        Ok(Value::string("true:2:true:1:true:2".to_owned().into()))
    );
}

#[test]
fn evaluates_string_html_builtins() {
    assert_eq!(
        eval("'x'.bold() + ':' + 'x'.italics() + ':' + 'x'.fixed();"),
        Ok(Value::string(
            "<b>x</b>:<i>x</i>:<tt>x</tt>".to_owned().into()
        ))
    );
    assert_eq!(
        eval("'x'.big() + ':' + 'x'.small() + ':' + 'x'.blink();"),
        Ok(Value::string(
            "<big>x</big>:<small>x</small>:<blink>x</blink>"
                .to_owned()
                .into()
        ))
    );
    assert_eq!(
        eval("'x'.strike() + ':' + 'x'.sub() + ':' + 'x'.sup();"),
        Ok(Value::string(
            "<strike>x</strike>:<sub>x</sub>:<sup>x</sup>"
                .to_owned()
                .into()
        ))
    );
    assert_eq!(
        eval("'x'.anchor('a') + ':' + 'x'.link('https://e.test') + ':' + 'x'.fontcolor('red') + ':' + 'x'.fontsize(3);"),
        Ok(Value::string(
            "<a name=\"a\">x</a>:<a href=\"https://e.test\">x</a>:<font color=\"red\">x</font>:<font size=\"3\">x</font>".to_owned().into()
        ))
    );
    assert_eq!(
        eval("'x'.anchor('a\"b') + ':' + String.prototype.bold.call(7);"),
        Ok(Value::string(
            "<a name=\"a&quot;b\">x</a>:<b>7</b>".to_owned().into()
        ))
    );
    assert!(eval("String.prototype.bold.call(null);").is_err());
    assert!(eval("String.prototype.link.call(undefined, 'x');").is_err());
}

#[test]
fn repeat_beyond_max_length_throws_range_error() {
    // Result length must stay within the 2^30-1 string-length limit. The
    // accepted boundary is exercised against QuickJS-NG, not here, to avoid
    // allocating a gigabyte-scale string in the unit test.
    assert!(eval("'a'.repeat(1073741824);").is_err());
    assert!(eval("'ab'.repeat(1073741824);").is_err());
}

#[test]
fn slice_and_substring_keep_code_unit_boundaries() {
    // The memoized length and ASCII state must not change which code units a
    // range selects, including across a surrogate pair and a lone surrogate.
    assert_eq!(
        eval(
            "var wide = 'a\\u{1F600}b';\
             [wide.length, wide.slice(1, 3), wide.slice(1, 2) === '\\uD83D',\
              wide.substring(3), wide.slice(-1), wide.slice(2, 1)].join('|');"
        ),
        Ok(Value::string("4|\u{1F600}|true|b|b|".to_owned().into()))
    );
    assert_eq!(
        eval(
            "var s = 'abcdef'; [s.slice(1, 4), s.substring(4, 1), s.slice(-2), s.slice(9)].join('|');"
        ),
        Ok(Value::string("bcd|bcd|ef|".to_owned().into()))
    );
    // A mutated binding is a new value, so its length is measured afresh.
    assert_eq!(
        eval("var s = 'ab'; var first = s.slice(0, 2); s += 'cd'; first + ':' + s.slice(0, 4);"),
        Ok(Value::string("ab:abcd".to_owned().into()))
    );
}

#[test]
fn fast_string_concat_covers_primitives_wide_and_bailouts() {
    assert_eq!(
        eval(
            r#"
            function run() {
                let s = "hi";
                let zero = s.concat();
                let one = s.concat("!");
                let emptyLeft = "".concat("abc");
                let emptyRight = "abc".concat("");
                let multi = "a".concat("b", 1, -0, NaN, Infinity, -Infinity, 1.5, true, false, undefined, null);
                let wide = "a".concat("😀", "b", "文");
                let numRecv = String.prototype.concat.call(42, "-", true);
                let boolRecv = String.prototype.concat.call(false, "!");

                // Coercion side-effect order must bail cleanly to slow path.
                let order = [];
                let objOut = "x".concat(
                    { toString() { order.push("s1"); return "A"; } },
                    { valueOf() { order.push("v2"); return "B"; }, toString: null }
                );
                let recvObj = String.prototype.concat.call(
                    { toString() { order.push("recv"); return "R"; } },
                    "!"
                );

                // Symbol arg and null/undefined receiver must throw TypeError.
                let symErr = false;
                try { "a".concat(Symbol("s")); } catch (e) { symErr = e instanceof TypeError; }
                let nullErr = false;
                try { String.prototype.concat.call(null, "a"); } catch (e) { nullErr = e instanceof TypeError; }
                let undefErr = false;
                try { String.prototype.concat.call(undefined, "a"); } catch (e) { undefErr = e instanceof TypeError; }

                return [
                    zero, one, emptyLeft, emptyRight, multi, wide, numRecv, boolRecv,
                    objOut, recvObj, order.join(","), symErr, nullErr, undefErr
                ].join("|");
            }
            run();
            "#
        ),
        Ok(Value::string(
            "hi|hi!|abc|abc|ab10NaNInfinity-Infinity1.5truefalseundefinednull|a😀b文|42-true|false!|xAB|R!|s1,v2,recv|true|true|true"
                .into()
        ))
    );
}

#[test]
fn fast_string_split_covers_delimiters_limits_and_symbol_split() {
    assert_eq!(
        eval(
            r#"
            function run() {
                const chars = "abc".split("").join(":");
                const wideChars = "a😀b".split("");
                const emptyByEmpty = "".split("").length;
                const emptyByComma = "".split(",");
                const oneChar = ",a,,b,".split(",").join("|");
                const multiChar = "xx--yy--".split("--").join("|");
                const noMatch = "hello".split("z").join("|");
                const undefSep = "abc".split().join("|");
                const undefSepZero = "abc".split(undefined, 0).length;
                const lim0 = "a,b,c".split(",", 0).length;
                const lim1 = "a,b,c".split(",", 1).join("|");
                const limFrac = "a,b,c".split(",", 2.9).join("|");
                const limNeg = "a,b,c".split(",", -1).join("|");
                const limHuge = "a,b,c".split(",", 0xffffffff).join("|");
                const limNan = "a,b,c".split(",", NaN).length;

                let limObjHits = 0;
                const limObj = "a,b,c".split(",", { valueOf() { limObjHits += 1; return 2; } }).join("|");

                // ES2025: primitive string separator does NOT access String.prototype[Symbol.split],
                // while boxed new String(",") and Proxy separators DO.
                let protoSplitHits = 0;
                Object.defineProperty(String.prototype, Symbol.split, {
                    configurable: true,
                    value(str, lim) {
                        protoSplitHits += 1;
                        return ["patched", str, String(this), String(lim)];
                    }
                });
                const primRes = "a,b".split(",").join("|");
                const boxedRes = "a,b".split(new String(","), 5).join("|");
                delete String.prototype[Symbol.split];

                let proxyHits = 0;
                const proxySep = new Proxy({}, {
                    get(t, k) {
                        if (k === Symbol.split) {
                            return function(str) { proxyHits += 1; return [str, "proxy"]; };
                        }
                        return undefined;
                    }
                });
                const proxyRes = "hi".split(proxySep).join("|");

                let nullErr = false;
                try { String.prototype.split.call(null, ","); } catch (e) { nullErr = e instanceof TypeError; }

                return [
                    chars,
                    wideChars.length + ":" + wideChars[1].charCodeAt(0) + ":" + wideChars[2].charCodeAt(0),
                    emptyByEmpty,
                    emptyByComma.length + ":" + (emptyByComma[0] === ""),
                    oneChar,
                    multiChar,
                    noMatch,
                    undefSep,
                    undefSepZero,
                    lim0,
                    lim1,
                    limFrac,
                    limNeg,
                    limHuge,
                    limNan,
                    limObj,
                    limObjHits,
                    primRes,
                    boxedRes,
                    protoSplitHits,
                    proxyRes,
                    proxyHits,
                    nullErr
                ].join("/");
            }
            run();
            "#
        ),
        Ok(Value::string(
            "a:b:c/4:55357:56832/0/1:true/|a||b|/xx|yy|/hello/abc/0/0/a/a|b/a|b|c/a|b|c/0/a|b/1/a|b/patched|a,b|,|5/1/hi|proxy/1/true"
                .into()
        ))
    );
}
