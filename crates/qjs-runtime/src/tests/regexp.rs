use crate::{EvalErrorKind, Value, eval, eval_classified};

#[test]
fn rejects_invalid_regexp_literal_at_parse_phase() {
    // A regexp literal with an invalid pattern/flags must fail before the
    // script body runs, mirroring Test262's `negative: phase: parse` cases.
    for source in [
        "throw 'unreached'; /]/u;",
        "throw 'unreached'; /}/u;",
        "throw 'unreached'; /(/;",
        "throw 'unreached'; /a/gg;",
        "throw 'unreached'; /\\2(a)/u;",
        "throw 'unreached'; /.(?<!.){2,3}/;",
        "throw 'unreached'; /a/biu;",
        "throw 'unreached'; /[\\d-a]/u;",
        "throw 'unreached'; /[%-\\d]/u;",
        "throw 'unreached'; /[\\s-\\d]/u;",
        "throw 'unreached'; /[\\uFFFF-\\p{Hex}]/u;",
        "throw 'unreached'; /(?<a>\\a)/u;",
        "throw 'unreached'; /\\x/u;",
        "throw 'unreached'; /\\u123/u;",
        "throw 'unreached'; /[\\B]/u;",
        "throw 'unreached'; /[\\c0]/u;",
    ] {
        let error = eval_classified(source).expect_err("invalid regexp literal must fail");
        // Invalid regexp literals are parse-phase errors (kind=parse), so the
        // harness accepts them for Test262 `negative: phase: parse` cases.
        assert_eq!(error.kind, EvalErrorKind::Parse, "source: {source}");
        assert!(
            error.message.contains("SyntaxError"),
            "expected SyntaxError, got {} for {source}",
            error.message
        );
    }
}

#[test]
fn rejects_malformed_named_group_specifiers_at_parse_phase() {
    // `(?<name>` must be a well-formed RegExpIdentifierName; a malformed name
    // is a parse-phase SyntaxError for regexp literals (Test262
    // `negative: phase: parse`).
    for source in [
        "throw 'unreached'; /(?<>a)/;",            // empty name
        "throw 'unreached'; /(?<42a>a)/;",         // non-identifier-start digit
        "throw 'unreached'; /(?<a.b>a)/;",         // punctuator in name
        "throw 'unreached'; /(?<a)/;",             // unterminated name
        "throw 'unreached'; /(?<\\u2764>a)/;",     // a non-ID code point
        "throw 'unreached'; /(?<\\uD800>a)/u;",    // lone surrogate
        "throw 'unreached'; /(?<\\u{1f98a}>a)/u;", // astral non-ID (emoji)
    ] {
        let error = eval_classified(source).expect_err("invalid group name must fail");
        assert_eq!(error.kind, EvalErrorKind::Parse, "source: {source}");
        assert!(
            error.message.contains("SyntaxError"),
            "expected SyntaxError, got {} for {source}",
            error.message
        );
    }
}

#[test]
fn accepts_well_formed_named_group_specifiers() {
    // Plain, `$`/`_`, `\u` escape, raw astral ID_Start, CJK, and a ZWJ part are
    // all valid RegExpIdentifierName forms regardless of the `u` flag.
    for source in [
        "/(?<name>a)/.source",
        "/(?<$_a>a)/.source",
        "/(?<\\u0041>a)/.source",
        "/(?<\\u{1d453}o>a)/u.source",
        "/(?<\u{1d453}\u{1d45c}\u{1d465}>a)/u.source",
        "/(?<\u{72f8}>a)/u.source",
    ] {
        assert!(
            eval(source).is_ok(),
            "expected a valid group name to compile: {source}"
        );
    }
    // The group is usable: backreference and `.groups` access still work.
    assert_eq!(
        eval("let m = 'ab'.match(/(?<g>a)(?<h>b)/); m.groups.g + m.groups.h"),
        Ok(Value::string("ab".to_owned().into()))
    );
}

#[test]
fn accepts_valid_regexp_literal_during_compilation() {
    assert_eq!(
        eval("/[0-9]+/g.source;"),
        Ok(Value::string("[0-9]+".to_owned().into()))
    );
    // A genuine `new RegExp(...)` with a runtime-built invalid pattern still
    // fails at runtime, not at the parse/early stage.
    let error = eval_classified("new RegExp('(');").expect_err("invalid pattern must fail");
    assert_eq!(error.kind, EvalErrorKind::Runtime);
}

#[test]
fn evaluates_regexp_constructor_identity() {
    assert_eq!(
        eval("typeof RegExp;"),
        Ok(Value::string("function".to_owned().into()))
    );
    assert_eq!(eval("RegExp.length;"), Ok(Value::number(2.0)));
    assert_eq!(
        eval("new RegExp() instanceof RegExp;"),
        Ok(Value::boolean(true))
    );
    assert_eq!(eval("/./ instanceof RegExp;"), Ok(Value::boolean(true)));
    assert!(eval("[].find(/./);").is_err());
    assert_eq!(
        eval("Object.prototype.toString.call(new RegExp());"),
        Ok(Value::string("[object RegExp]".to_owned().into()))
    );
    assert_eq!(
        eval("new RegExp('test').toString();"),
        Ok(Value::string("/test/".to_owned().into()))
    );
    assert_eq!(
        eval("let obj = { constructor: RegExp }; obj[Symbol.match] = true; RegExp(obj) === obj;"),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(
            "let obj = { source: 'source text', flags: 'i' }; obj[Symbol.match] = []; let result = new RegExp(obj); Object.getPrototypeOf(result) === RegExp.prototype && result.source + ':' + result.flags;"
        ),
        Ok(Value::string("source text:i".to_owned().into()))
    );
    assert_eq!(
        crate::eval_test262(
            "let other = __quickjsRustCreateRealm().global; \
             let realmPrototype = other.RegExp.prototype; \
             let C = other.eval('(function() {})'); \
             C.prototype = null; \
             delete other.RegExp; \
             Object.getPrototypeOf(Reflect.construct(RegExp, [], C)) === realmPrototype;"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(
            "let obj = { source: 'source text' }; Object.defineProperty(obj, 'flags', { get: function() { throw 'flags'; } }); obj[Symbol.match] = true; let result = new RegExp(obj, 'g'); result.source + ':' + result.flags;"
        ),
        Ok(Value::string("source text:g".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let thrown = {}; let obj = {}; Object.defineProperty(obj, 'source', { get: function() { throw thrown; } }); obj[Symbol.match] = true; let caught = false; try { new RegExp(obj); } catch (error) { caught = error === thrown; } caught;"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval("/test/.toString();"),
        Ok(Value::string("/test/".to_owned().into()))
    );
    assert_eq!(
        eval("/\\n/iyg.toString();"),
        Ok(Value::string("/\\n/giy".to_owned().into()))
    );
    assert_eq!(
        eval("/test/.test('a test value');"),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval("/missing/.test('a test value');"),
        Ok(Value::boolean(false))
    );
    assert_eq!(
        eval(
            "let re = new RegExp(''); let d = Object.getOwnPropertyDescriptor(re, 'lastIndex'); re.lastIndex + ':' + d.writable + ':' + d.enumerable + ':' + d.configurable;"
        ),
        Ok(Value::string("0:true:false:false".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let re = /./; let d = Object.getOwnPropertyDescriptor(re, 'lastIndex'); d.writable + ':' + d.enumerable + ':' + d.configurable;"
        ),
        Ok(Value::string("true:false:false".to_owned().into()))
    );
}

#[test]
fn exposes_regexp_species_accessor() {
    assert_eq!(
        eval("RegExp[Symbol.species] === RegExp;"),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(
            "let desc = Object.getOwnPropertyDescriptor(RegExp, Symbol.species); let receiver = {}; [desc.get.call(receiver) === receiver, desc.set === undefined, desc.enumerable, desc.configurable, desc.get.name, desc.get.length].join(':');"
        ),
        Ok(Value::string(
            "true:true:false:true:get [Symbol.species]:0"
                .to_owned()
                .into()
        ))
    );
}

#[test]
fn evaluates_regexp_escape() {
    assert_eq!(
        eval("typeof RegExp.escape;"),
        Ok(Value::string("function".to_owned().into()))
    );
    assert_eq!(eval("RegExp.escape.length;"), Ok(Value::number(1.0)));
    assert_eq!(
        eval("RegExp.escape('abc123');"),
        Ok(Value::string("\\x61bc123".to_owned().into()))
    );
    assert_eq!(
        eval(r#"RegExp.escape('^$\\.*+?()[]{}|/');"#),
        Ok(Value::string(
            "\\^\\$\\\\\\.\\*\\+\\?\\(\\)\\[\\]\\{\\}\\|\\/"
                .to_owned()
                .into()
        ))
    );
    assert_eq!(
        eval(r#"RegExp.escape(",-=<>#&!%:;@~'`\"");"#),
        Ok(Value::string(
            "\\x2c\\x2d\\x3d\\x3c\\x3e\\x23\\x26\\x21\\x25\\x3a\\x3b\\x40\\x7e\\x27\\x60\\x22"
                .to_owned()
                .into()
        ))
    );
    assert_eq!(
        eval("RegExp.escape('\\t\\n\\v\\f\\r ');"),
        Ok(Value::string("\\t\\n\\v\\f\\r\\x20".to_owned().into()))
    );
    assert_eq!(
        eval("RegExp.escape(String.fromCharCode(0x00a0, 0x2028, 0xfeff));"),
        Ok(Value::string("\\xa0\\u2028\\ufeff".to_owned().into()))
    );
    assert_eq!(
        eval(r#"RegExp.escape("\ud800\udc00");"#),
        Ok(Value::string("\\ud800\\udc00".to_owned().into()))
    );
    assert_eq!(
        eval("RegExp.escape(String.fromCharCode(0x100));"),
        Ok(Value::string(String::from_utf16(&[0x100]).unwrap().into()))
    );
    assert!(eval("RegExp.escape(123);").is_err());
    assert!(eval("RegExp.escape(null);").is_err());
}

#[test]
fn evaluates_regexp_prototype_compile() {
    assert_eq!(
        eval("typeof RegExp.prototype.compile;"),
        Ok(Value::string("function".to_owned().into()))
    );
    assert_eq!(
        eval("RegExp.prototype.compile.length;"),
        Ok(Value::number(2.0))
    );
    assert_eq!(
        eval(
            "let re = /abc/gi; let same = re.compile('def'); (same === re) + ':' + re.source + ':' + re.flags + ':' + re.test('def') + ':' + re.test('DEF') + ':' + re.lastIndex;"
        ),
        Ok(Value::string("true:def::true:false:0".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let re = /abc/g; let source = /def/i; source.lastIndex = 4; re.lastIndex = 9; let same = re.compile(source); (same === re) + ':' + (source.lastIndex === 4) + ':' + re.source + ':' + re.flags + ':' + re.test('DEF') + ':' + re.lastIndex;"
        ),
        Ok(Value::string("true:true:def:i:true:0".to_owned().into()))
    );
    assert_eq!(
        eval("let re = /abc/; re.compile(); re.source + ':' + re.test('');"),
        Ok(Value::string("(?:):true".to_owned().into()))
    );
    assert!(eval("RegExp.prototype.compile.call({}, 'abc');").is_err());
    assert!(eval("RegExp.prototype.compile.call(null, 'abc');").is_err());
    assert!(eval("/abc/.compile(/def/, 'g');").is_err());
    assert_eq!(
        eval(
            "let re = /abc/; Object.defineProperty(re, 'lastIndex', { value: 45, writable: false }); let caught = false; try { re.compile(/def/g); } catch (error) { caught = error instanceof TypeError; } caught + ':' + re.toString() + ':' + re.lastIndex;"
        ),
        Ok(Value::string("true:/def/g:45".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let re = /test262/gi; let caught = false; try { re.compile('', 'igi'); } catch (error) { caught = error instanceof SyntaxError; } caught + ':' + re.toString() + ':' + re.test('TEsT262');"
        ),
        Ok(Value::string("true:/test262/gi:true".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let re = /test262/gi; let caught = false; try { re.compile('.{2,1}'); } catch (error) { caught = error instanceof SyntaxError; } caught + ':' + re.toString() + ':' + re.test('TEsT262');"
        ),
        Ok(Value::string("true:/test262/gi:true".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let caught = false; try { new RegExp('^[z-a]$'); } catch (error) { caught = error instanceof SyntaxError; } caught;"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(
            "let re = /test262/gi; let caught = false; try { re.compile('\\\\2', 'u'); } catch (error) { caught = error instanceof SyntaxError; } caught + ':' + re.toString() + ':' + re.test('TEsT262');"
        ),
        Ok(Value::string("true:/test262/gi:true".to_owned().into()))
    );
}

#[test]
fn evaluates_regexp_prototype_accessors() {
    assert_eq!(
        eval("/test/g.source;"),
        Ok(Value::string("test".to_owned().into()))
    );
    assert_eq!(eval("/test/g.global;"), Ok(Value::boolean(true)));
    assert_eq!(eval("/test/s.dotAll;"), Ok(Value::boolean(true)));
    assert_eq!(eval("/test/.dotAll;"), Ok(Value::boolean(false)));
    assert_eq!(eval("/./s.test('\\n');"), Ok(Value::boolean(true)));
    assert_eq!(eval("/./.test('\\n');"), Ok(Value::boolean(false)));
    assert_eq!(eval("/^.$/.test('\\u{10300}');"), Ok(Value::boolean(false)));
    assert_eq!(eval("/^.$/u.test('\\u{10300}');"), Ok(Value::boolean(true)));
    assert_eq!(eval("/test/i.ignoreCase;"), Ok(Value::boolean(true)));
    assert_eq!(eval("/test/m.multiline;"), Ok(Value::boolean(true)));
    assert_eq!(eval("/test/.unicodeSets;"), Ok(Value::boolean(false)));
    assert_eq!(eval("/test/v.unicodeSets;"), Ok(Value::boolean(true)));
    assert_eq!(
        eval("RegExp.prototype.unicodeSets;"),
        Ok(Value::undefined())
    );
    assert_eq!(
        eval("Object.getOwnPropertyDescriptor(RegExp.prototype, 'unicodeSets').get.name;"),
        Ok(Value::string("get unicodeSets".to_owned().into()))
    );
    assert!(eval("Object.create(RegExp.prototype).unicodeSets;").is_err());
    assert_eq!(
        eval("new RegExp('.', 'v').unicodeSets;"),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval("/test/v.flags;"),
        Ok(Value::string("v".to_owned().into()))
    );
    assert_eq!(
        eval("/test/vdgy.flags;"),
        Ok(Value::string("dgvy".to_owned().into()))
    );
    assert!(eval("new RegExp('.', 'uv');").is_err());
    assert!(eval("new RegExp('.', 'vu');").is_err());
    assert!(eval("new RegExp('[(]', 'v');").is_err());
    assert_eq!(eval("/test/.global;"), Ok(Value::boolean(false)));
    assert_eq!(
        eval("/test/iyg.flags;"),
        Ok(Value::string("giy".to_owned().into()))
    );
    assert_eq!(
        eval("new RegExp('').source;"),
        Ok(Value::string("(?:)".to_owned().into()))
    );
    assert_eq!(
        eval("new RegExp('/').source;"),
        Ok(Value::string("\\/".to_owned().into()))
    );
    assert_eq!(
        eval("eval('/' + new RegExp('/').source + '/').test('/');"),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(r#"/\u{1d306}/u.source;"#),
        Ok(Value::string("\\u{1d306}".to_owned().into()))
    );
    assert_eq!(
        eval(r#"/\ud834\udf06/u.test("𝌆");"#),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(r#"/\ud834\udf06/u.test("\ud834\udf06");"#),
        Ok(Value::boolean(true))
    );
    assert_eq!(eval(r#"/\u{1d306}/u.test("𝌆");"#), Ok(Value::boolean(true)));
    assert_eq!(
        eval(r#"/\u{1d306}/u.test("\ud834\udf06");"#),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(r#"/\u{1d306}/u.test("x𝌆y");"#),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(r#"/\u{1d306}/u.exec("x𝌆y").index;"#),
        Ok(Value::number(1.0))
    );
    assert_eq!(
        eval(r#"/[\u{1d306}]/u.test("𝌆");"#),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(
            "let re = eval('/' + new RegExp('\\n').source + '/'); re.test('\\n') && re.test('_\\n_') && !re.test('n');"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(
            "let re = eval('/' + new RegExp('\\r').source + '/'); re.test('\\r') && !re.test('r');"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval("new RegExp(String.fromCharCode(0x2028)).source;"),
        Ok(Value::string("\\u2028".to_owned().into()))
    );
    assert_eq!(
        eval("Object.getOwnPropertyDescriptor(RegExp.prototype, 'global').set;"),
        Ok(Value::undefined())
    );
    assert_eq!(
        eval("Object.getOwnPropertyDescriptor(RegExp.prototype, 'global').enumerable;"),
        Ok(Value::boolean(false))
    );
    assert_eq!(
        eval("Object.getOwnPropertyDescriptor(RegExp.prototype, 'global').configurable;"),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval("RegExp.prototype.source;"),
        Ok(Value::string("(?:)".to_owned().into()))
    );
    assert_eq!(
        eval("RegExp.prototype.flags;"),
        Ok(Value::string(String::new().into()))
    );
    assert_eq!(eval("RegExp.prototype.global;"), Ok(Value::undefined()));
    assert_eq!(eval("RegExp.prototype.dotAll;"), Ok(Value::undefined()));
    assert_eq!(
        eval(
            "let get = Object.getOwnPropertyDescriptor(RegExp.prototype, 'source').get; let caught = false; try { get.call({}); } catch (error) { caught = error instanceof TypeError; } caught;"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(
            "let get = Object.getOwnPropertyDescriptor(RegExp.prototype, 'source').get; let caught = false; try { get.call(Symbol()); } catch (error) { caught = error instanceof TypeError; } caught;"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(
            "let get = Object.getOwnPropertyDescriptor(RegExp.prototype, 'flags').get; function throwsTypeError(value) { try { get.call(value); return false; } catch (error) { return error instanceof TypeError; } } throwsTypeError(undefined) + ':' + throwsTypeError(null) + ':' + throwsTypeError(4) + ':' + throwsTypeError('string') + ':' + throwsTypeError(false) + ':' + throwsTypeError(Symbol()) + ':' + throwsTypeError(4n);"
        ),
        Ok(Value::string(
            "true:true:true:true:true:true:true".to_owned().into()
        ))
    );
    assert_eq!(
        eval(
            "let get = Object.getOwnPropertyDescriptor(RegExp.prototype, 'global').get; \
             let caught = false; \
             try { get.call({ global: true }); } catch (error) { caught = error instanceof TypeError; } \
             caught;"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(
            "function Test262Error() {} \
             Test262Error.prototype.toString = function() { return 'Test262Error'; }; \
             /a\\n/.source;"
        ),
        Ok(Value::string("a\\n".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let re = /a/; \
             Object.defineProperty(re, 'source', { get: function() { return 'own'; } }); \
             re.source;"
        ),
        Ok(Value::string("own".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let original = Object.getOwnPropertyDescriptor(RegExp.prototype, 'source'); \
             Object.defineProperty(RegExp.prototype, 'source', { get: function() { return 'prototype'; }, configurable: true }); \
             let result = /a/.source; \
             Object.defineProperty(RegExp.prototype, 'source', original); \
             result;"
        ),
        Ok(Value::string("prototype".to_owned().into()))
    );
}

#[test]
fn regexp_prototype_accessors_throw_getter_realm_type_error_cross_realm() {
    assert_eq!(
        eval(
            "var realmGlobal = Object.create(globalThis);
             function makeNativeError(name) {
                 return function NativeError() {
                     return Reflect.construct(
                         globalThis[name],
                         globalThis.Array.prototype.slice.call(arguments),
                         new.target || NativeError
                     );
                 };
             }
             var crossRealmTypeError = makeNativeError('TypeError');
             var crossRealmTypeErrorPrototype = Object.create(null);
             Object.defineProperty(crossRealmTypeErrorPrototype, 'constructor', {
                 value: crossRealmTypeError,
                 writable: true,
                 configurable: true
             });
             crossRealmTypeError.prototype = crossRealmTypeErrorPrototype;
             realmGlobal.TypeError = crossRealmTypeError;

             var crossRealmRegExpPrototype = Object.create(RegExp.prototype);
             var descriptor = Object.getOwnPropertyDescriptor(RegExp.prototype, 'global');
             Object.defineProperty(crossRealmRegExpPrototype, 'global', {
                 get: function() {
                     if (this === crossRealmRegExpPrototype) {
                         return undefined;
                     }
                     if (this === RegExp.prototype) {
                         throw new realmGlobal.TypeError('bad receiver');
                     }
                     return descriptor.get.call(this);
                 },
                 configurable: descriptor.configurable
             });

             var otherGetter = Object.getOwnPropertyDescriptor(
                 crossRealmRegExpPrototype,
                 'global'
             ).get;
             try {
                 otherGetter.call(RegExp.prototype);
                 false;
             } catch (error) {
                 error instanceof realmGlobal.TypeError && !(error instanceof TypeError);
             }"
        ),
        Ok(Value::boolean(true))
    );
}

#[test]
fn evaluates_regexp_exec_literal_match() {
    assert_eq!(
        eval("/test/.exec('a test value')[0];"),
        Ok(Value::string("test".to_owned().into()))
    );
    assert_eq!(eval("/missing/.exec('a test value');"), Ok(Value::null()));
    assert_eq!(
        eval("/test/.exec('a test value').index;"),
        Ok(Value::number(2.0))
    );
    assert_eq!(
        eval("/test/.exec('a test value').input;"),
        Ok(Value::string("a test value".to_owned().into()))
    );
    assert_eq!(
        eval("RegExp('\\\\u0037+').exec('a777b')[0];"),
        Ok(Value::string("777".to_owned().into()))
    );
    assert_eq!(
        eval("RegExp('\\\\s+').exec('a \\t b')[0].length;"),
        Ok(Value::number(3.0))
    );
    assert_eq!(
        eval("new RegExp('\\\\cA').test('\\x01');"),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(
            "let re = new RegExp('\\\\c' + String.fromCharCode(0x0410)); re.test('\\\\c' + String.fromCharCode(0x0410)) + ':' + re.test('c' + String.fromCharCode(0x0410));"
        ),
        Ok(Value::string("true:false".to_owned().into()))
    );
    assert_eq!(
        eval(
            "new RegExp('[\\\\c!]').test('\\\\') + ':' + new RegExp('[\\\\c!]').test('c') + ':' + new RegExp('[\\\\c!]').test('!') + ':' + new RegExp('[\\\\c!]').test('\\x01');"
        ),
        Ok(Value::string("true:true:true:false".to_owned().into()))
    );
    assert_eq!(
        eval(
            r#"/\k<a>/.test("k<a>") + ":" + /\k<a>\1/.test("k<a>\x01") + ":" + /\1(b)\k<a>/.test("bk<a>");"#
        ),
        Ok(Value::string("true:true:true".to_owned().into()))
    );
    assert_eq!(
        eval(
            "/\\s/.test('\\u0085') + ':' + /\\S/.test('\\u0085') + ':' + /[\\s]/.test('\\u202f') + ':' + /[\\S]/.test('\\u180e');"
        ),
        Ok(Value::string("false:true:true:true".to_owned().into()))
    );
    assert_eq!(
        eval("/String/i.exec('test string')[0];"),
        Ok(Value::string("string".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let r = /[\\d][\\12-\\14]{1,}[^\\d]/.exec('line1\\n\\n\\n\\n\\nline2'); r.length + ':' + r.index + ':' + r[0];"
        ),
        Ok(Value::string("1:4:1\n\n\n\n\nl".to_owned().into()))
    );
    assert_eq!(
        eval(
            "/]/.test(']') + ':' + /{/.test('{') + ':' + /}/.test('}') + ':' + /x{o}x/.test('x{o}x');"
        ),
        Ok(Value::string("true:true:true:true".to_owned().into()))
    );
    assert_eq!(
        eval(
            "/\\00/.exec('\\x00')[0].charCodeAt(0) + ':' + /\\07/.exec('\\x07')[0].charCodeAt(0) + ':' + /\\0111/.exec('\\x091')[0].length + ':' + /\\0003/.exec('\\x003')[0].length;"
        ),
        Ok(Value::string("0:7:2:2".to_owned().into()))
    );
}

#[test]
fn evaluates_regexp_exec_global_last_index() {
    assert_eq!(
        eval(
            "let re = /34/g; let first = re.exec('343443444'); first[0] + ':' + first.index + ':' + re.lastIndex;"
        ),
        Ok(Value::string("34:0:2".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let re = /34/g; re.exec('343443444'); let second = re.exec('343443444'); second[0] + ':' + second.index + ':' + re.lastIndex;"
        ),
        Ok(Value::string("34:2:4".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let re = /34/g; re.lastIndex = 8; re.exec('343443444') === null && re.lastIndex === 0;"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(
            "let re = /./ug; let match = re.exec('\\uD834\\uDF06'); match.index + ':' + match[0].length + ':' + re.lastIndex;"
        ),
        Ok(Value::string("0:2:2".to_owned().into()))
    );
    assert_eq!(
        eval("/a/u.exec('\\uD834\\uDF06a').index;"),
        Ok(Value::number(2.0))
    );
    assert_eq!(
        eval(
            "let re = /(?:)/ug; re.lastIndex = 3; re.exec('\\uD834\\uDF06') === null && re.lastIndex === 0;"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(
            "let gets = 0; let counter = { valueOf: function() { gets = gets + 1; return 0; } }; let re = /a/; re.lastIndex = counter; let result = re.exec('nbc'); (result === null) + ':' + (re.lastIndex === counter) + ':' + gets;"
        ),
        Ok(Value::string("true:true:1".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let gets = 0; let counter = { valueOf: function() { gets = gets + 1; return 0; } }; let re = /./; re.lastIndex = counter; let result = re.exec('abc'); result[0] + ':' + (re.lastIndex === counter) + ':' + gets;"
        ),
        Ok(Value::string("a:true:1".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let re = /./g; Object.defineProperty(re, 'lastIndex', { writable: false }); let caught = false; try { re.exec('abc'); } catch (error) { caught = error instanceof TypeError; } caught + ':' + re.lastIndex;"
        ),
        Ok(Value::string("true:0".to_owned().into()))
    );
}

#[test]
fn evaluates_regexp_symbol_search() {
    assert_eq!(
        eval("RegExp.prototype[Symbol.search].name;"),
        Ok(Value::string("[Symbol.search]".to_owned().into()))
    );
    assert_eq!(eval("/b/[Symbol.search]('abc');"), Ok(Value::number(1.0)));
    assert_eq!(eval("/z/[Symbol.search]('abc');"), Ok(Value::number(-1.0)));
    assert_eq!(
        eval(
            "let value = 86; let re = { get lastIndex() { return value; }, set lastIndex(next) { value = next; }, exec() { value = null; return null; } }; RegExp.prototype[Symbol.search].call(re); value;"
        ),
        Ok(Value::number(86.0))
    );
    assert_eq!(
        eval(
            "let re = { exec() { return Symbol(); } }; let caught = false; try { RegExp.prototype[Symbol.search].call(re, 'a'); } catch (error) { caught = error instanceof TypeError; } caught;"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval("/\\udf06/u[Symbol.search]('\\ud834\\udf06');"),
        Ok(Value::number(-1.0))
    );
}

#[test]
fn evaluates_regexp_symbol_match_all() {
    assert_eq!(
        eval("typeof RegExp.prototype[Symbol.matchAll];"),
        Ok(Value::string("function".to_owned().into()))
    );
    assert_eq!(
        eval("RegExp.prototype[Symbol.matchAll].length;"),
        Ok(Value::number(1.0))
    );
    assert_eq!(
        eval("RegExp.prototype[Symbol.matchAll].name;"),
        Ok(Value::string("[Symbol.matchAll]".to_owned().into()))
    );
    assert_eq!(
        eval(
            "Array.from(/a./g[Symbol.matchAll]('a1 a2')).map(function(match) { return match[0] + ':' + match.index + ':' + match.input; }).join('|');"
        ),
        Ok(Value::string("a1:0:a1 a2|a2:3:a1 a2".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let re = /a/g; re.lastIndex = 1; let result = Array.from(re[Symbol.matchAll]('aba')).map(function(match) { return match.index; }).join(','); re.lastIndex + ':' + result;"
        ),
        Ok(Value::string("1:2".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let it = RegExp.prototype[Symbol.matchAll].call(/a/, 'aba'); let first = it.next(); let second = it.next(); first.value.index + ':' + first.value[0] + ':' + second.done;"
        ),
        Ok(Value::string("0:a:true".to_owned().into()))
    );
    assert_eq!(
        eval(
            "Array.from(/(?:)/g[Symbol.matchAll]('a')).map(function(match) { return match.index; }).join(',');"
        ),
        Ok(Value::string("0,1".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let proto = Object.getPrototypeOf(/./[Symbol.matchAll]('')); \
             let d = Object.getOwnPropertyDescriptor(proto, 'next'); \
             typeof d.value + ':' + d.value.length + ':' + d.value.name + ':' + d.writable + ':' + d.enumerable + ':' + d.configurable;"
        ),
        Ok(Value::string(
            "function:0:next:true:false:true".to_owned().into()
        ))
    );
    assert_eq!(
        eval(
            "let saved = RegExp.prototype.exec; \
             RegExp.prototype.exec = undefined; \
             let result = Array.from(/\\w/g[Symbol.matchAll]('a*b')).map(function(match) { return match[0] + ':' + match.index; }).join('|'); \
             RegExp.prototype.exec = saved; \
             result;"
        ),
        Ok(Value::string("a:0|b:2".to_owned().into()))
    );
}

#[test]
fn regexp_match_all_uses_species_constructor() {
    // The matcher is built through SpeciesConstructor(R, %RegExp%), invoked once
    // with (R, flags) before R's lastIndex is read.
    assert_eq!(
        eval(
            "let re = /\\d/u; let args; \
             re.constructor = { [Symbol.species]: function() { args = arguments; return /\\w/g; } }; \
             let iter = re[Symbol.matchAll]('a*b'); \
             args.length + ':' + (args[0] === re) + ':' + args[1] + ':' + Array.from(iter).map(m => m[0]).join(',');"
        ),
        Ok(Value::string("2:true:u:a".to_owned().into()))
    );
    // A non-object, non-undefined constructor (including a Symbol) is a TypeError.
    assert!(eval("let re = /./; re.constructor = null; re[Symbol.matchAll]('');").is_err());
    assert!(eval("let re = /./; re.constructor = Symbol(); re[Symbol.matchAll]('');").is_err());
    // ToLength(lastIndex) runs and its coercion is observable.
    assert!(
        eval("let re = /./; re.lastIndex = { valueOf() { throw new TypeError('x'); } }; re[Symbol.matchAll]('');")
            .is_err()
    );
}

#[test]
fn evaluates_regexp_symbol_match() {
    assert_eq!(
        eval(
            "typeof RegExp.prototype[Symbol.match] + ':' + RegExp.prototype[Symbol.match].length + ':' + RegExp.prototype[Symbol.match].name;"
        ),
        Ok(Value::string("function:1:[Symbol.match]".to_owned().into()))
    );
    assert_eq!(
        eval("RegExp.prototype[Symbol.match].call(/a./, 'a1 a2')[0];"),
        Ok(Value::string("a1".to_owned().into()))
    );
    assert_eq!(
        eval("RegExp.prototype[Symbol.match].call(/a./g, 'a1 a2').join('|');"),
        Ok(Value::string("a1|a2".to_owned().into()))
    );
    assert_eq!(
        eval("RegExp.prototype[Symbol.match].call(/z/g, 'a1 a2');"),
        Ok(Value::null())
    );
    assert_eq!(
        eval("let re = /(?:)/g; re[Symbol.match]('a').join('|') + ':' + re.lastIndex;"),
        Ok(Value::string("|:0".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let calls = 0; let re = { global: false, exec(input) { calls = calls + 1; return { 0: input + ':' + calls, index: 0, length: 1 }; } }; RegExp.prototype[Symbol.match].call(re, 123)[0];"
        ),
        Ok(Value::string("123:1".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let re = { flags: 'g', lastIndex: 0, exec() { if (this.lastIndex === 0) { this.lastIndex = 1; return { 0: 'a', index: 0, length: 1 }; } return null; } }; RegExp.prototype[Symbol.match].call(re, 'abc').join('|') + ':' + re.lastIndex;"
        ),
        Ok(Value::string("a:1".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let re = { get flags() { throw 'flags'; }, get global() { throw 'global'; }, exec() { return null; } }; let caught = false; try { RegExp.prototype[Symbol.match].call(re, 'abc'); } catch (error) { caught = error === 'flags'; } caught;"
        ),
        Ok(Value::boolean(true))
    );
}

#[test]
fn evaluates_regexp_symbol_replace() {
    assert_eq!(
        eval(
            "typeof RegExp.prototype[Symbol.replace] + ':' + RegExp.prototype[Symbol.replace].length + ':' + RegExp.prototype[Symbol.replace].name;"
        ),
        Ok(Value::string(
            "function:2:[Symbol.replace]".to_owned().into()
        ))
    );
    assert_eq!(
        eval("RegExp.prototype[Symbol.replace].call(/a./, 'a1 a2', 'x');"),
        Ok(Value::string("x a2".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let obj = { get flags() { throw new Error('flags'); }, get global() { throw new Error('global'); } }; \
             try { RegExp.prototype[Symbol.replace].call(obj, '', ''); 'none'; } catch (error) { error.message; }"
        ),
        Ok(Value::string("flags".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let re = /./g; \
             Object.defineProperty(re, 'flags', { get: function() { return { [Symbol.toPrimitive]: function(hint) { if (hint === 'string') { throw new Error('coerce'); } } }; } }); \
             Object.defineProperty(re, 'global', { get: function() { throw new Error('global'); } }); \
             try { re[Symbol.replace]('', ''); 'none'; } catch (error) { error.message; }"
        ),
        Ok(Value::string("coerce".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let re = /./; \
             Object.defineProperty(re, 'unicode', { get: function() { throw new Error('unicode'); } }); \
             try { re[Symbol.replace]('', ''); 'none'; } catch (error) { error.message; }"
        ),
        Ok(Value::string("unicode".to_owned().into()))
    );
    assert_eq!(
        eval("RegExp.prototype[Symbol.replace].call(/a(.)/g, 'a1 a2', '[$1:$&]');"),
        Ok(Value::string("[1:a1] [2:a2]".to_owned().into()))
    );
    assert_eq!(
        eval(
            "RegExp.prototype[Symbol.replace].call(/(\\d)/g, 'a1b2', function(match, digit, position, input) { return digit + ':' + position + ':' + input.length; });"
        ),
        Ok(Value::string("a1:1:4b2:3:4".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let original = 'a1a2'; let seen = []; \
             let result = /a/g[Symbol.replace](original, function(match, position, input) { \
                 seen.push(input === original, input.length, input.charAt(position + 1)); \
                 return input.charAt(position + 1); \
             }); result + ':' + seen.join(',');"
        ),
        Ok(Value::string("1122:true,4,1,true,4,2".to_owned().into()))
    );
    assert_eq!(
        eval("let re = /(?:)/g; 'a'.replace(re, '-');"),
        Ok(Value::string("-a-".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let re = /^|\\udf06/g; \
             Object.defineProperty(re, 'unicode', { writable: true }); \
             re.unicode = false; \
             let falsy = re[Symbol.replace]('\\ud834\\udf06', 'XXX'); \
             re.unicode = true; \
             let truthy = re[Symbol.replace]('\\ud834\\udf06', 'XXX'); \
             [falsy.length, falsy.charCodeAt(3), falsy.slice(4), truthy.length, truthy.charCodeAt(3), truthy.charCodeAt(4)].join(':');"
        ),
        Ok(Value::string("7:55348:XXX:5:55348:57094".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let re = /a/g; re.lastIndex = 1; let result = re[Symbol.replace]('aba', 'x'); result + ':' + re.lastIndex;"
        ),
        Ok(Value::string("xbx:0".to_owned().into()))
    );
    // A non-functional replace performs ToObject(namedCaptures) eagerly when
    // `exec` reports groups, so `groups: null` throws a TypeError even when the
    // replacement string has no `$<name>` reference.
    assert_eq!(
        eval(
            "var re = /./; re.exec = function () { return { length: 1, 0: '', index: 0, groups: null }; }; \
             try { re[Symbol.replace]('bar', ''); 'no throw'; } catch (error) { error instanceof TypeError ? 'TypeError' : 'other'; }"
        ),
        Ok(Value::string("TypeError".to_owned().into()))
    );
    // `undefined` groups (the common case) are left untouched.
    assert_eq!(
        eval(
            "var re = /./; re.exec = function () { return { length: 1, 0: 'b', index: 0, groups: undefined }; }; \
             re[Symbol.replace]('bar', 'X');"
        ),
        Ok(Value::string("Xar".to_owned().into()))
    );
    // The prepared native loop must remain disabled when `exec` is observable,
    // both for an own override and for a mutated intrinsic prototype.
    assert_eq!(
        eval(
            "let calls = 0; let re = /a/g; \
             re.exec = function(input) { calls += 1; return calls === 1 ? { length: 1, 0: 'a', index: 0, groups: undefined } : null; }; \
             re[Symbol.replace]('a', 'x') + ':' + calls;"
        ),
        Ok(Value::string("x:2".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let saved = RegExp.prototype.exec; let calls = 0; \
             RegExp.prototype.exec = function(input) { calls += 1; return saved.call(this, input); }; \
             let result = (/a/g)[Symbol.replace]('aba', 'x'); \
             RegExp.prototype.exec = saved; result + ':' + calls;"
        ),
        Ok(Value::string("xbx:3".to_owned().into()))
    );
    assert_eq!(
        eval("'a1b2'.replace(/(?<digit>\\d)/g, '<$<digit>>');"),
        Ok(Value::string("a<1>b<2>".to_owned().into()))
    );
    assert_eq!(
        eval(
            "'A\\u{1F600}B\\u{1F600}C'.replace(/\\u{1F600}/gu, 'x') + ':' + \
             'A\\u{1F600}B'.replace(/\\u{1F600}/u, \"[$`][$&][$']\");"
        ),
        Ok(Value::string("AxBxC:A[A][\u{1F600}][B]B".to_owned().into()))
    );
}

#[test]
fn evaluates_regexp_exec_and_test_sticky_last_index() {
    assert_eq!(
        eval("let re = /abc/y; re.test('abc') + ':' + re.lastIndex;"),
        Ok(Value::string("true:3".to_owned().into()))
    );
    assert_eq!(
        eval("let re = /b/y; re.test('ab') + ':' + re.lastIndex;"),
        Ok(Value::string("false:0".to_owned().into()))
    );
    assert_eq!(
        eval("let re = /./y; re.lastIndex = 1; re.test('a') + ':' + re.lastIndex;"),
        Ok(Value::string("false:0".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let re = /b/y; re.lastIndex = 1; let result = re.exec('abc'); result[0] + ':' + result.index + ':' + re.lastIndex;"
        ),
        Ok(Value::string("b:1:2".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let re = /c/y; Object.defineProperty(re, 'lastIndex', { writable: false }); let caught = false; try { re.test('abc'); } catch (error) { caught = error instanceof TypeError; } caught;"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(r#"let re = /^\p{Surrogate}+$/u; re.test('\uD800') + ':' + re.test('A');"#),
        Ok(Value::string("true:false".to_owned().into()))
    );
}

#[test]
fn evaluates_regexp_exec_captures() {
    assert_eq!(
        eval(r#"'Boston, MA 02134'.match(/([\d]{5})([-\ ]?[\d]{4})?$/).length;"#),
        Ok(Value::number(3.0))
    );
    assert_eq!(
        eval(r#"'Boston, MA 02134'.match(/([\d]{5})([-\ ]?[\d]{4})?$/)[1];"#),
        Ok(Value::string("02134".to_owned().into()))
    );
    assert_eq!(
        eval(r#"'Boston, MA 02134'.match(/([\d]{5})([-\ ]?[\d]{4})?$/)[2];"#),
        Ok(Value::undefined())
    );
    assert_eq!(
        eval(r#"/(uid=)(\d+)/.exec('uid=31')[1] + '|' + /(uid=)(\d+)/.exec('uid=31')[2];"#),
        Ok(Value::string("uid=|31".to_owned().into()))
    );
    assert_eq!(
        eval(r#"/((x))/.exec('foo-x-bar')[1] + '|' + /((x))/.exec('foo-x-bar')[2];"#),
        Ok(Value::string("x|x".to_owned().into()))
    );
}

#[test]
fn evaluates_regexp_exec_empty_non_capturing_group() {
    assert_eq!(eval("RegExp().exec('').length;"), Ok(Value::number(1.0)));
    assert_eq!(
        eval("RegExp().exec('undefined').index;"),
        Ok(Value::number(0.0))
    );
}

#[test]
fn evaluates_regexp_symbol_split() {
    assert_eq!(
        eval("RegExp.prototype[Symbol.split].name;"),
        Ok(Value::string("[Symbol.split]".to_owned().into()))
    );
    assert_eq!(
        eval("RegExp.prototype[Symbol.split].length;"),
        Ok(Value::number(2.0))
    );
    assert_eq!(
        eval("/d/[Symbol.split]('abcdefg').join('|');"),
        Ok(Value::string("abc|efg".to_owned().into()))
    );
    assert_eq!(
        eval("/x/[Symbol.split]('axbxcxdxe', 3).join('|');"),
        Ok(Value::string("a|b|c".to_owned().into()))
    );
    assert_eq!(
        eval("/c(d)(e)/[Symbol.split]('abcdefg', 2).join('|');"),
        Ok(Value::string("ab|d".to_owned().into()))
    );
    assert_eq!(
        eval("/(?:)/[Symbol.split]('').length;"),
        Ok(Value::number(0.0))
    );
    assert_eq!(
        eval("/./[Symbol.split]('').join('|');"),
        Ok(Value::string(crate::JsString::default()))
    );
    assert_eq!(
        eval("let result = /\\uDF06/u[Symbol.split]('\\uD834\\uDF06'); result.length;"),
        Ok(Value::number(1.0))
    );
    assert_eq!(
        eval(
            "let result = /./u[Symbol.split]('\\uD834\\uDF06'); result.length + ':' + result.join('|');"
        ),
        Ok(Value::string("2:|".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let thrown = {}; let obj = { flags: '', get constructor() { throw thrown; } }; let caught = false; try { RegExp.prototype[Symbol.split].call(obj, 'abc'); } catch (error) { caught = error === thrown; } caught;"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(
            "let obj = { flags: '', constructor: false }; let caught = false; try { RegExp.prototype[Symbol.split].call(obj, 'abc'); } catch (error) { caught = error instanceof TypeError; } caught;"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(
            "let flagsArg; let re = {}; re.flags = 'i'; re.constructor = function() {}; re.constructor[Symbol.species] = function(_, flags) { flagsArg = flags; return /b/y; }; RegExp.prototype[Symbol.split].call(re, 'abc').join('|') + ':' + flagsArg;"
        ),
        Ok(Value::string("a|c:iy".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let re = /x/; re.constructor = function() {}; re.constructor[Symbol.species] = 1; let caught = false; try { re[Symbol.split]('abc'); } catch (error) { caught = error instanceof TypeError; } caught;"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(
            "let re = /a/; Object.defineProperty(re, Symbol.match, { get: function() { re.compile('b'); } }); let result = re[Symbol.split]('abba'); result.length + ':' + result.join('|');"
        ),
        Ok(Value::string("3:a||a".to_owned().into()))
    );
}

#[test]
fn evaluates_regexp_exec_date_format_shape() {
    assert_eq!(
        eval(
            r#"/^(Sun|Mon|Tue|Wed|Thu|Fri|Sat) (Jan|Feb|Mar|Apr|May|Jun|Jul|Aug|Sep|Oct|Nov|Dec) [0-9]{2} [0-9]{4} [0-9]{2}:[0-9]{2}:[0-9]{2} GMT[+-][0-9]{4}( \(.+\))?$/.exec(new Date(0).toString()) !== null;"#
        ),
        Ok(Value::boolean(true))
    );
}

#[test]
fn evaluates_regexp_named_capture_groups() {
    // The `groups` object exposes named captures and is null-prototyped.
    assert_eq!(
        eval(
            r#"let m = /(?<year>\d{4})-(?<month>\d{2})/.exec("2024-06"); m.groups.year + "/" + m.groups.month;"#
        ),
        Ok(Value::string("2024/06".to_owned().into()))
    );
    assert_eq!(
        eval(r#"Object.getPrototypeOf(/(?<a>.)/.exec("x").groups);"#),
        Ok(Value::null())
    );
    // `groups` is undefined when there are no named groups.
    assert_eq!(
        eval(r#"/(\d+)/.exec("42").groups;"#),
        Ok(Value::undefined())
    );
    // Unmatched named groups are present with value undefined.
    assert_eq!(
        eval(
            r#"let m = /(?<a>x)|(?<b>y)/.exec("y"); m.groups.a === undefined && m.groups.b === "y";"#
        ),
        Ok(Value::boolean(true))
    );
    // `\k<name>` backreferences.
    assert_eq!(
        eval(r#"/(?<c>.)\k<c>/.test("aa");"#),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(r#"/^(?<c>.)\k<c>$/.test("ab");"#),
        Ok(Value::boolean(false))
    );
    // `$<name>` substitution in String.prototype.replace.
    assert_eq!(
        eval(r#""2024-06".replace(/(?<y>\d{4})-(?<m>\d{2})/, "$<m>/$<y>");"#),
        Ok(Value::string("06/2024".to_owned().into()))
    );
    // Lookahead and lookbehind assertions.
    assert_eq!(
        eval(r#"/(?<=\$)\d+/.exec("$100")[0];"#),
        Ok(Value::string("100".to_owned().into()))
    );
    assert_eq!(eval(r#"/q(?=u)/.test("queue");"#), Ok(Value::boolean(true)));
    assert_eq!(
        eval(r#"/q(?!u)/.test("queue");"#),
        Ok(Value::boolean(false))
    );
}

#[test]
fn evaluates_regexp_match_indices_d_flag() {
    // No `indices` property without the `d` flag.
    assert_eq!(eval(r#"/a/.exec("a").indices;"#), Ok(Value::undefined()));
    // Whole-match and capture index pairs are code-unit positions.
    assert_eq!(
        eval(
            r#"let m = /(a)(b)/d.exec("xab"); m.indices[0].join(",") + ":" + m.indices[1].join(",") + ":" + m.indices[2].join(",");"#
        ),
        Ok(Value::string("1,3:1,2:2,3".to_owned().into()))
    );
    // Unmatched optional groups produce undefined entries.
    assert_eq!(
        eval(r#"let m = /(a)(b)?/d.exec("a"); m.indices[2];"#),
        Ok(Value::undefined())
    );
    // The indices array carries a `groups` object for named captures, or
    // undefined when there are none.
    assert_eq!(
        eval(r#"/a/d.exec("a").indices.groups;"#),
        Ok(Value::undefined())
    );
    assert_eq!(
        eval(r#"let m = /(?<g>b)/d.exec("ab"); m.indices.groups.g.join(",");"#),
        Ok(Value::string("1,2".to_owned().into()))
    );
    assert_eq!(
        eval(r#"Object.getPrototypeOf(/(?<g>b)/d.exec("ab").indices.groups);"#),
        Ok(Value::null())
    );
    // Astral matches report code-unit (UTF-16) positions under the `u` flag.
    assert_eq!(
        eval(
            r#"let m = /(?<emoji>\u{1F600})/du.exec("x\u{1F600}y"); m.indices.groups.emoji.join(",");"#
        ),
        Ok(Value::string("1,3".to_owned().into()))
    );
}

#[test]
fn word_boundary_assertions_match_zero_width() {
    // `\b` / `\B` are zero-width word-boundary assertions, not the literal `b`.
    assert_eq!(
        eval(r#"/\bp/.exec("pilot soviet")[0];"#),
        Ok(Value::string("p".to_owned().into()))
    );
    assert_eq!(
        eval(r#"/\bword\b/.test("a word here");"#),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(r#"/\Bevil\B/.test("devils");"#),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(r#""the cat sat".match(/\bcat\b/)[0];"#),
        Ok(Value::string("cat".to_owned().into()))
    );
    assert_eq!(
        eval(r#"/\bcat\b/.test("category");"#),
        Ok(Value::boolean(false))
    );
}

#[test]
fn null_character_escape_in_unicode_mode_matches_nul() {
    // In unicode mode `\0` (not followed by a decimal digit) is the NUL
    // character escape, not the literal `0`.
    assert_eq!(
        eval(r#"/\0/u.test(String.fromCharCode(0));"#),
        Ok(Value::boolean(true))
    );
    assert_eq!(eval(r#"/\0/u.test("0");"#), Ok(Value::boolean(false)));
    // Non-unicode `\0` is the legacy octal NUL escape and is unchanged.
    assert_eq!(
        eval(r#"/\0/.test(String.fromCharCode(0));"#),
        Ok(Value::boolean(true))
    );
    assert_eq!(eval(r#"/\0/.test("0");"#), Ok(Value::boolean(false)));
}

#[test]
fn null_character_escape_in_unicode_character_class_matches_nul() {
    // Character classes use the same `\0` CharacterEscape semantics under `u`.
    assert_eq!(
        eval(r#"/[\0]/u.test(String.fromCharCode(0));"#),
        Ok(Value::boolean(true))
    );
    assert_eq!(eval(r#"/[\0]/u.test("0");"#), Ok(Value::boolean(false)));
    assert_eq!(
        eval(r#"/[\0-\u0001]/u.test(String.fromCharCode(1));"#),
        Ok(Value::boolean(true))
    );
}

#[test]
fn unicode_mode_rejects_legacy_octal_and_invalid_decimal_escapes() {
    assert_eq!(eval(r#"/(a)\1/u.test("aa");"#), Ok(Value::boolean(true)));
    assert!(eval(r#"new RegExp("\\00", "u");"#).is_err());
    assert!(eval(r#"new RegExp("\\01", "u");"#).is_err());
    assert!(eval(r#"new RegExp("\\1", "u");"#).is_err());
    assert!(eval(r#"new RegExp("[\\00]", "u");"#).is_err());
    assert!(eval(r#"new RegExp("[\\1]", "u");"#).is_err());
    assert!(eval(r#"/\00/u;"#).is_err());
    assert!(eval(r#"/[\1]/u;"#).is_err());
}

#[test]
fn unicode_mode_rejects_invalid_identity_escapes() {
    for source in [
        r#"new RegExp("\\a", "u");"#,
        r#"new RegExp("\\x", "u");"#,
        r#"new RegExp("\\x1", "u");"#,
        r#"new RegExp("\\u", "u");"#,
        r#"new RegExp("\\u123", "u");"#,
        r#"new RegExp("\\u{}", "u");"#,
        r#"new RegExp("[\\a]", "u");"#,
        r#"new RegExp("[\\B]", "u");"#,
        r#"new RegExp("[\\x1]", "u");"#,
        r#"new RegExp("[\\u123]", "u");"#,
        r#"new RegExp("[\\c0]", "u");"#,
    ] {
        assert!(eval(source).is_err(), "source: {source}");
    }
    assert_eq!(
        eval(r#"new RegExp("\\x41", "u").test("A");"#),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(r#"new RegExp("[\\-\\]\\b\\x41\\u0042\\u{43}]", "u").test("-");"#),
        Ok(Value::boolean(true))
    );
}

#[test]
fn named_group_unicode_escapes_decode_to_property_key() {
    // A `(?<A>...)` name must be decoded to `A` so the match's `groups`
    // object and `\k<...>` backreference use the decoded key.
    assert_eq!(
        eval(r#"new RegExp("(?<\\u0041>x)").exec("x").groups.A;"#),
        Ok(Value::string("x".to_owned().into()))
    );
    assert_eq!(
        eval(r#"/(?<\u{03C0}>a)/u.exec("bab").groups.\u{03C0};"#),
        Ok(Value::string("a".to_owned().into()))
    );
    // A `\k<\u...>` backreference resolves against the decoded name.
    assert_eq!(
        eval(r#"/(?<A>.)\k<A>/.test("aa");"#),
        Ok(Value::boolean(true))
    );
}

#[test]
fn unicode_sets_flag_uses_unicode_matching_mode() {
    assert_eq!(
        eval(r#"/\p{Script=Han}/v.exec("𠮷a")[0];"#),
        Ok(Value::string("𠮷".to_owned().into()))
    );
    assert_eq!(
        eval(r#"/./v.exec("𠮷")[0];"#),
        Ok(Value::string("𠮷".to_owned().into()))
    );
    assert_eq!(
        eval(r#""𠮷a𠮷".replace(/𠮷/gv, "x");"#),
        Ok(Value::string("xax".to_owned().into()))
    );
}

#[test]
fn escaped_character_class_range_endpoints_match() {
    // Regression: `/[\x3a-\x40]/` was a SyntaxError because the `\xHH` endpoint
    // left its hex digits to be misread as the range.
    assert_eq!(
        eval(r#"/[\x3a-\x40]/.test(":");"#),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(r#"/[\x2a-\x2f]/.test("*");"#),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(r#"/[\x3A-\x40]/.test(":");"#),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(r#"/[\u003a-\u0040]/.test(":");"#),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(r#"/[\x3a-\x40]/u.test(":");"#),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(r#"/[\x3a-\x40]/v.test(":");"#),
        Ok(Value::boolean(true))
    );
    assert_eq!(eval(r#"/[a-\x62]/.test("b");"#), Ok(Value::boolean(true)));
    assert_eq!(eval(r#"/[\x61-b]/.test("a");"#), Ok(Value::boolean(true)));
    // A descending escaped range remains a SyntaxError.
    assert_eq!(
        eval(
            r#"var ok = false; try { new RegExp("[\\x40-\\x30]"); } catch (error) { ok = error instanceof SyntaxError; } ok;"#
        ),
        Ok(Value::boolean(true))
    );
}

#[test]
fn unicode_bare_sentinel_scalar_quantifiers_bind_the_whole_code_point() {
    assert_eq!(
        eval(
            "var v = '\u{F0000}', x = v + v; \
             /\u{F0000}+/u.exec(x)[0].length + ':' + \
             /\u{F0000}{2}/u.test(x) + ':' + \
             /\u{F0000}{2}/u.exec(x)[0].length + ':' + \
             new RegExp(v + '+', 'u').exec(x)[0].length + ':' + \
             /\\u{F0000}+/u.exec(x)[0].length + ':' + \
             /[\u{F0000}]+/u.exec(x)[0].length + ':' + \
             new RegExp(v + '+', 'v').exec(x)[0].length + ':' + \
             new RegExp(v + '{2}', 'v').test(x) + ':' + \
             /\u{F0000}+/v.exec(x)[0].length + ':' + \
             /\u{F0000}{2}/v.exec(x)[0].length + ':' + \
             /[\u{F0000}]+/v.exec(x)[0].length;"
        ),
        Ok(Value::string(
            "4:true:4:4:4:4:4:true:4:4:4".to_owned().into()
        ))
    );
}

#[test]
fn unicode_matching_keeps_rust_astral_scalars_separate_from_lone_surrogates() {
    assert_eq!(
        eval(
            "let low = String.fromCharCode(0xDC00); \
             let value = '😀' + low; \
             [
               /😀/u.test(value),
               /😀/u.exec(value)[0].length,
               /\\uDC00/u.test(value),
               value.search(/\\uDC00/u),
               /^😀\\uDC00$/u.test(value)
             ].join(':');"
        ),
        Ok(Value::string("true:2:true:2:true".to_owned().into()))
    );
}

#[test]
fn unicode_lookbehind_never_starts_inside_a_canonical_surrogate_pair() {
    assert_eq!(
        eval(
            "let scalar = '\u{F0000}'; \
             let doubled = scalar + scalar; \
             [
               /(?<=(.))$/u.exec(scalar)[1].length,
               /(?<=([\\s\\S]))$/u.exec(scalar)[1].length,
               /(?<=(.)\\1)$/u.exec(doubled)[1].length,
               /(?<=\\1(.))$/u.exec(doubled)[1].length
             ].join(':');"
        ),
        Ok(Value::string("2:2:2:2".to_owned().into()))
    );
}

#[test]
fn unicode_flags_do_not_match_fixed_high_surrogate_inside_scalar() {
    assert_eq!(
        eval(
            "let scalar = '\u{F0000}'; \
             [
               /\\uDB80/u.test(scalar),
               /\\uDB80+/u.test(scalar),
               /\\uDB80/v.test(scalar),
               /\\uDB80+/v.test(scalar),
               /\\u{F0000}/u.test(scalar),
               /\\u{F0000}/v.test(scalar)
             ].join(':');"
        ),
        Ok(Value::string(
            "false:false:false:false:true:true".to_owned().into()
        ))
    );
}

#[test]
fn non_unicode_astral_literal_matches_code_units() {
    assert_eq!(eval(r#"/𠮷/.test("𠮷");"#), Ok(Value::boolean(true)));
    assert_eq!(eval(r#""𠮷".search(/𠮷/);"#), Ok(Value::number(0.0)));
}

#[test]
fn unicode_sets_rgi_emoji_repetition_fast_path() {
    assert_eq!(
        eval(r#"/^\p{RGI_Emoji}+$/v.test("🪉🪏🪽");"#),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(r#"/^\p{RGI_Emoji}+$/v.test("👨🏻‍🐰‍👨🏼");"#),
        Ok(Value::boolean(true))
    );
}

#[test]
fn memoized_matcher_view_keeps_mode_specific_indices() {
    // The character view a match indexes is memoized on the subject string.
    // Unicode and non-Unicode modes index it differently, and a mutated
    // binding must not reuse a stale view.
    assert_eq!(
        eval(
            "var text = 'a\\u{1F600}b\\u{1F600}c';\
             var wide = text.match(/./gu).length;\
             var units = text.match(/./g).length;\
             var first = /\\u{1F600}/u.exec(text)[0];\
             var idx = text.search(/b/);\
             [wide, units, first === '\\u{1F600}', idx].join(':');"
        ),
        Ok(Value::string("5:7:true:3".to_owned().into()))
    );
    // Repeated `/g` scans over one subject return the same matches each time.
    assert_eq!(
        eval(
            "var text = 'ab'.repeat(50); var re = /b/g; var counts = [];\
             for (var round = 0; round < 3; round++) { re.lastIndex = 0; var n = 0, m; while ((m = re.exec(text))) n++; counts.push(n); }\
             counts.join(',');"
        ),
        Ok(Value::string("50,50,50".to_owned().into()))
    );
    // An appended string is a different value, so the new subject matches its
    // own contents.
    assert_eq!(
        eval("var s = 'aa'; s.match(/a/g).length; s += 'aaa'; s.match(/a/g).length;"),
        Ok(Value::number(5.0))
    );
    // Captures and named groups slice the same view.
    assert_eq!(
        eval(
            "var m = /(?<first>\\w)(\\w)/.exec('xy'); [m[0], m[1], m[2], m.groups.first, m.index].join(':');"
        ),
        Ok(Value::string("xy:x:y:x:0".to_owned().into()))
    );
}

#[test]
fn regexp_split_counts_code_units_and_recombines_pairs() {
    // `Symbol.split` walks `lastIndex`, which counts UTF-16 code units, so its
    // segment boundaries must too — mixing in scalar-value indices dropped a
    // code unit from a segment starting inside a supplementary character. The
    // segments themselves recombine a surrogate pair into its scalar value.
    assert_eq!(
        eval(
            "['\\u{1F600}a\\u{1F600}b'.split(/a/u).join('|'),\
              '\\u{1F600}a\\u{1F600}b'.split(/a/).join('|'),\
              'a\\u{1F600}b'.split(/\\u{1F600}/u).join('|'),\
              String(/../.exec('\\u{1F600}')[0]),\
              'a1b2c'.split(/(\\d)/).join('|'),\
              'a,b,,c'.split(/,/).join('|'),\
              'abc'.split(/x/).join('|'),\
              'a,b,c'.split(/,/, 2).join('|')].join(';')"
        ),
        Ok(Value::string(
            "\u{1F600}|\u{1F600}b;\u{1F600}|\u{1F600}b;a|b;\u{1F600};a|1|b|2|c;a|b||c;abc;a|b"
                .to_owned()
                .into()
        ))
    );
    // An unpaired surrogate keeps its own identity when the split lands between
    // the halves of a pair.
    assert_eq!(
        eval(
            "var parts = '\\u{1F600}'.split(/(?:)/);\
             [parts.length, parts[0].charCodeAt(0).toString(16), parts[1].charCodeAt(0).toString(16)].join(':');"
        ),
        Ok(Value::string("2:d83d:de00".to_owned().into()))
    );
}

#[test]
fn exec_and_test_read_each_flag_and_group_name() {
    assert_eq!(
        eval(
            "var out = [];
             var g = /a(b)?/g; var s = 'ab a ab';
             var m; while ((m = g.exec(s)) !== null) out.push(m[0] + '@' + m.index + ':' + m[1] + ':' + g.lastIndex);
             var named = /(?<word>\\w+) (?<rest>\\w+)/.exec('hello world');
             out.push(named.groups.word + '/' + named.groups.rest, /x/.exec('y'));
             var sticky = /b/y; sticky.lastIndex = 1;
             out.push(sticky.test('ab'), sticky.lastIndex, /B/i.test('abc'), /^b/m.test('a\\nb'),
                      /a.c/s.test('a\\nc'), /\\u{1F600}/u.test('\\u{1F600}'), /a/d.exec('ba').indices[0].join());
             out.push(/(a)|(b)/.exec('b').length, /(?:x)/.exec('x').groups);
             out.join('|');"
        ),
        Ok(Value::string(
            "ab@0:b:2|a@3:undefined:4|ab@5:b:7|hello/world||true|2|true|true|true|true|1,2|3|"
                .into()
        ))
    );
}

#[test]
fn last_index_writes_in_place_and_a_read_only_one_still_throws() {
    assert_eq!(
        eval(
            "var r = /a/g; Object.defineProperty(r, 'lastIndex', { writable: false }); \
             var t; try { 'aa'.replace(r, 'b'); t = 'no'; } catch (e) { t = e instanceof TypeError; } \
             var q = /a/g; q.exec('xa'); var s = /o/g; var n = 0; while (s.exec('foo boo')) n++; \
             t + ':' + q.lastIndex + ':' + n + ':' + s.lastIndex;"
        ),
        Ok(Value::string("true:2:4:0".to_owned().into()))
    );
}

#[test]
fn regexp_prototype_test_honors_exec_override_and_spec_order() {
    assert_eq!(
        eval(
            r#"
            const log = [];
            const r = /abc/;
            r.exec = function(s) {
                log.push("own:" + s + ":" + (this === r));
                return {};
            };
            const ownObj = r.test("xyz");

            r.exec = function(s) {
                log.push("null:" + s);
                return null;
            };
            const ownNull = r.test("abc");

            r.exec = function() { return 42; };
            let primErr = false;
            try { r.test("abc"); } catch (e) { primErr = e instanceof TypeError; }

            r.exec = 123;
            const nonCallableFallback = r.test("abc") + ":" + r.test("zzz");

            const plain = { exec(s) { log.push("plain:" + s); return s === "ok" ? [] : null; } };
            const plainRes = RegExp.prototype.test.call(plain, "ok") + ":" + RegExp.prototype.test.call(plain, "no");

            let plainBadExec = false;
            try { RegExp.prototype.test.call({ exec: 1 }, "x"); } catch (e) { plainBadExec = e instanceof TypeError; }

            let symThisErr = false;
            try { RegExp.prototype.test.call(Symbol("s"), "x"); } catch (e) { symThisErr = e instanceof TypeError; }

            const order = [];
            const orderObj = {
                get exec() {
                    order.push("get-exec");
                    return function(s) { order.push("call:" + s); return {}; };
                }
            };
            const arg = { toString() { order.push("toString"); return "hi"; } };
            const orderRes = RegExp.prototype.test.call(orderObj, arg);

            let getterErr = false;
            const throwExec = /a/;
            Object.defineProperty(throwExec, "exec", { get() { throw new RangeError("boom"); } });
            try { throwExec.test("a"); } catch (e) { getterErr = e instanceof RangeError; }

            const proxyExec = new Proxy(function(s) { return s === "p" ? new Proxy({}, {}) : null; }, {});
            const proxyRecv = new Proxy({ exec: proxyExec }, {});
            const proxyRes = RegExp.prototype.test.call(proxyRecv, "p") + ":" + RegExp.prototype.test.call(proxyRecv, "q");

            class SubRe extends RegExp {
                exec(s) {
                    log.push("sub:" + s);
                    return s === "yes" ? {} : null;
                }
            }
            const sub = new SubRe("nomatch");
            const subRes = sub.test("yes") + ":" + sub.test("no");

            const origExec = RegExp.prototype.exec;
            let protoRes;
            try {
                RegExp.prototype.exec = function(s) {
                    log.push("proto:" + s);
                    return s === "hit" ? {} : null;
                };
                protoRes = /zzz/.test("hit") + ":" + /zzz/.test("miss");
            } finally {
                RegExp.prototype.exec = origExec;
            }

            [
                ownObj,
                ownNull,
                primErr,
                nonCallableFallback,
                plainRes,
                plainBadExec,
                symThisErr,
                orderRes,
                order.join(","),
                getterErr,
                proxyRes,
                subRes,
                protoRes,
                log.join(",")
            ].join("|");
            "#
        ),
        Ok(Value::string(
            "true|false|true|true:false|true:false|true|true|true|toString,get-exec,call:hi|true|true:false|true:false|true:false|own:xyz:true,null:abc,plain:ok,plain:no,sub:yes,sub:no,proto:hit,proto:miss"
                .into()
        ))
    );
}

#[test]
fn regexp_exec_unifies_non_callable_fallback_and_callable_proxy_across_symbol_methods() {
    assert_eq!(
        eval(
            r#"
            const r = /a/;
            r.exec = 1;
            const fallbackMatch = String("a".match(r));
            const fallbackReplace = "a".replace(r, "b");
            const fallbackSearch = "a".search(r);
            const fallbackSplit = "bab".split(r).join(",");

            const rg = /a/g;
            rg.exec = 1;
            const fallbackMatchAll = Array.from("aba".matchAll(rg), m => m[0]).join(",");

            // Non-RegExp receiver with non-callable exec throws TypeError.
            const nonReErrors = [
                () => RegExp.prototype[Symbol.match].call({ exec: 1, flags: "" }, "a"),
                () => RegExp.prototype[Symbol.replace].call({ exec: 1, flags: "" }, "a", "b"),
                () => RegExp.prototype[Symbol.search].call({ exec: 1 }, "a"),
                () => RegExp.prototype[Symbol.split].call(
                    { constructor: { [Symbol.species]: function() { return { exec: 1 }; } }, flags: "" },
                    "a"
                ),
            ].map(fn => {
                try { fn(); return false; } catch (e) { return e instanceof TypeError; }
            }).join(",");

            // Callable Proxy exec works across all RegExpExec callers, including Proxy match objects.
            let proxyCalls = 0;
            const rp = /a/;
            rp.exec = new Proxy(function() { proxyCalls += 1; return null; }, {});
            const proxyMatch = "a".match(rp);
            const proxyReplace = "a".replace(rp, "b");
            const proxySearch = "a".search(rp);

            const searchProxyResult = {
                exec: new Proxy(() => new Proxy({ index: 7 }, {}), {})
            };
            const proxyResultIndex = RegExp.prototype[Symbol.search].call(searchProxyResult, "abc");

            class SubProxyRe extends RegExp {
                constructor(p, f) {
                    super(p, f);
                    this.exec = new Proxy(function() { proxyCalls += 1; return null; }, {});
                }
            }
            const proxySplit = "bab".split(new SubProxyRe("a")).join(",");
            const proxyMatchAll = Array.from("aba".matchAll(new SubProxyRe("a", "g"))).length;

            [
                fallbackMatch,
                fallbackReplace,
                fallbackSearch,
                fallbackSplit,
                fallbackMatchAll,
                nonReErrors,
                proxyMatch,
                proxyReplace,
                proxySearch,
                proxyResultIndex,
                proxySplit,
                proxyMatchAll,
                proxyCalls
            ].join("|");
            "#
        ),
        Ok(Value::string(
            "a|b|0|b,b|a,a|true,true,true,true||a|-1|7|bab|0|7".into()
        ))
    );
}
