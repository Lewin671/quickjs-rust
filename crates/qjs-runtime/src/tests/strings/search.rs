use crate::{Value, eval};

#[test]
fn evaluates_string_search_builtins() {
    assert_eq!(eval("'abc'.startsWith('ab');"), Ok(Value::boolean(true)));
    assert_eq!(eval("'abc'.startsWith('bc', 1);"), Ok(Value::boolean(true)));
    assert_eq!(
        eval("'abc'.startsWith('bc', 2);"),
        Ok(Value::boolean(false))
    );
    assert_eq!(
        eval(
            "let caught = false; try { ''.startsWith(/./); } catch (error) { caught = error instanceof TypeError; } caught;"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval("let re = /a/; re[Symbol.match] = false; '/a/'.startsWith(re);"),
        Ok(Value::boolean(true))
    );
    assert!(
        eval("let search = { get [Symbol.match]() { throw new Error('match'); } }; ''.startsWith(search);")
            .is_err()
    );
    assert_eq!(eval("'abc'.endsWith('bc');"), Ok(Value::boolean(true)));
    assert_eq!(eval("'abc'.endsWith('ab', 2);"), Ok(Value::boolean(true)));
    assert_eq!(eval("'abc'.endsWith('bc', 2);"), Ok(Value::boolean(false)));
    assert_eq!(
        eval(
            "let caught = false; try { ''.endsWith(/./); } catch (error) { caught = error instanceof TypeError; } caught;"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval("let re = /c/; re[Symbol.match] = false; '/c/'.endsWith(re);"),
        Ok(Value::boolean(true))
    );
    assert!(
        eval("let search = { get [Symbol.match]() { throw new Error('match'); } }; ''.endsWith(search);")
            .is_err()
    );
    assert_eq!(eval("'abc'.indexOf('b');"), Ok(Value::number(1.0)));
    assert_eq!(eval("'abc'.indexOf('b', 2);"), Ok(Value::number(-1.0)));
    assert_eq!(
        eval("'aaaa'.indexOf('aa', 'Infinity');"),
        Ok(Value::number(-1.0))
    );
    assert_eq!(eval("'aaaa'.indexOf('aa', {});"), Ok(Value::number(0.0)));
    assert_eq!(
        eval("'abc'.indexOf({ toString: function() { return 'b'; } });"),
        Ok(Value::number(1.0))
    );
    assert_eq!(
        eval(
            "let caught = false; try { ''.indexOf(Object(Symbol('search'))); } catch (error) { caught = error instanceof TypeError; } caught;"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(
            "let caught = false; try { ''.indexOf('', Object(Symbol('position'))); } catch (error) { caught = error instanceof TypeError; } caught;"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(eval("'abc'.includes('b');"), Ok(Value::boolean(true)));
    assert_eq!(eval("'abc'.includes('b', 2);"), Ok(Value::boolean(false)));
    assert_eq!(
        eval(
            "let caught = false; try { ''.includes(/./); } catch (error) { caught = error instanceof TypeError; } caught;"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval("let re = /b/; re[Symbol.match] = false; 'a /b/ c'.includes(re);"),
        Ok(Value::boolean(true))
    );
    assert!(
        eval("let search = { get [Symbol.match]() { throw new Error('match'); } }; ''.includes(search);")
            .is_err()
    );
    assert_eq!(
        eval("String.prototype.lastIndexOf.length;"),
        Ok(Value::number(1.0))
    );
    assert_eq!(
        eval("String.prototype.search.length;"),
        Ok(Value::number(1.0))
    );
    assert_eq!(eval("'abc'.search(/b/);"), Ok(Value::number(1.0)));
    assert_eq!(eval("'abc'.search(/z/);"), Ok(Value::number(-1.0)));
    assert_eq!(eval("'abc'.search('b');"), Ok(Value::number(1.0)));
    assert_eq!(
        eval(
            "let calls = 0; let searcher = { [Symbol.search]: function(input) { calls = calls + 1; return this === searcher && input === 'abc' ? 42 : -1; } }; 'abc'.search(searcher) + ':' + calls;"
        ),
        Ok(Value::string("42:1".to_owned().into()))
    );
    assert!(eval("let searcher = { get [Symbol.search]() { throw new Error('search'); } }; ''.search(searcher);").is_err());
    assert_eq!(
        eval(
            "let searcher = { [Symbol.search]: null, toString: function() { return '\\\\d'; } }; 'ab3'.search(searcher);"
        ),
        Ok(Value::number(2.0))
    );
    assert_eq!(
        eval(
            "let original = RegExp.prototype[Symbol.search]; RegExp.prototype[Symbol.search] = function(input) { return this.source + ':' + input; }; let result = 'abc'.search('b'); RegExp.prototype[Symbol.search] = original; result;"
        ),
        Ok(Value::string("b:abc".to_owned().into()))
    );
    assert_eq!(
        eval("new String('test string').search(/String/i);"),
        Ok(Value::number(5.0))
    );
    assert_eq!(eval("'canal'.lastIndexOf('a');"), Ok(Value::number(3.0)));
    assert_eq!(eval("'canal'.lastIndexOf('a', 2);"), Ok(Value::number(1.0)));
    assert_eq!(eval("'canal'.lastIndexOf('x');"), Ok(Value::number(-1.0)));
    assert_eq!(eval("'abc'.lastIndexOf('', 1);"), Ok(Value::number(1.0)));
    assert_eq!(eval("'abc'.lastIndexOf('', 99);"), Ok(Value::number(3.0)));
    assert_eq!(
        eval(
            "'ABBABAB'.lastIndexOf({ toString: function() { return 'AB'; } }, { valueOf: function() { return NaN; } });"
        ),
        Ok(Value::number(5.0))
    );
    assert_eq!(
        eval(
            "'ABBABAB'.lastIndexOf('AB', { valueOf: function() { return {}; }, toString: function() {} });"
        ),
        Ok(Value::number(5.0))
    );
    assert_eq!(
        eval("String.prototype.replaceAll.length;"),
        Ok(Value::number(2.0))
    );
    assert_eq!(
        eval("String.prototype.replace.length;"),
        Ok(Value::number(2.0))
    );
    assert_eq!(
        eval("'foo foo'.replace('foo', 'bar');"),
        Ok(Value::string("bar foo".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let calls = 0; let search = { [Symbol.replace]: function(input, replacement) { calls = calls + 1; return this === search && input === 'abc' && replacement === 7 ? 42 : -1; } }; 'abc'.replace(search, 7) + ':' + calls;"
        ),
        Ok(Value::string("42:1".to_owned().into()))
    );
    assert!(
        eval("let search = { get [Symbol.replace]() { throw new Error('replace'); } }; ''.replace(search, 'x');")
            .is_err()
    );
    assert_eq!(
        eval(
            "let search = { [Symbol.replace]: null, toString: function() { return '3'; } }; 'ab3c'.replace(search, '<foo>');"
        ),
        Ok(Value::string("ab<foo>c".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let search = { toString: function() { throw 'search'; } }; let replacement = { toString: function() { throw 'replacement'; } }; try { 'abc'.replace(search, replacement); } catch (error) { error; }"
        ),
        Ok(Value::string("search".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let search = { toString: function() { return 'b'; } }; let replacement = { toString: function() { throw 'replacement'; } }; try { 'abc'.replace(search, replacement); } catch (error) { error; }"
        ),
        Ok(Value::string("replacement".to_owned().into()))
    );
    assert_eq!(
        eval("'abc'.replace('', '-');"),
        Ok(Value::string("-abc".to_owned().into()))
    );
    assert_eq!(
        eval("'aba'.replace('a', '[$&:$`:$\\']');"),
        Ok(Value::string("[a::ba]ba".to_owned().into()))
    );
    assert_eq!(
        eval("'foo-x-bar'.replace(/(x)($^)?/, '|$01:$02:$10:$20|');"),
        Ok(Value::string("foo-|x::x0:0|-bar".to_owned().into()))
    );
    assert_eq!(
        eval("'uid=31'.replace(/(uid=)(\\d+)/, '$11' + 15);"),
        Ok(Value::string("uid=115".to_owned().into()))
    );
    assert_eq!(
        eval(
            "'a-b-a'.replace('a', function(match, position, input) { return match + position + input.length; });"
        ),
        Ok(Value::string("a05-b-a".to_owned().into()))
    );
    assert_eq!(
        eval(
            "'abc12 def34'.replace(/([a-z]+)([0-9]+)/, function() { return arguments[2] + arguments[1]; });"
        ),
        Ok(Value::string("12abc def34".to_owned().into()))
    );
    assert_eq!(
        eval("'a1b2'.replace(/(\\d)/g, '[$1:$&]');"),
        Ok(Value::string("a[1:1]b[2:2]".to_owned().into()))
    );
    assert_eq!(
        eval("'aaaaaaaaaa,aaaaaaaaaaaaaaa'.replace(/^(a+)\\1*,\\1+$/, '$1');"),
        Ok(Value::string("aaaaa".to_owned().into()))
    );
    assert_eq!(
        eval("'asdf'.replace(new RegExp(undefined, 'g'), '1');"),
        Ok(Value::string("1a1s1d1f1".to_owned().into()))
    );
    assert!(
        eval(
            "let x = '1'.repeat(1 << 20); let rep = '$1'.repeat(1 << 16); x.replace(/(.+)/g, rep);"
        )
        .is_err()
    );
    assert_eq!(
        eval(
            "let calls = 0; let re = /(.+)/g; re.exec = function() { calls = calls + 1; return null; }; 'abc'.replace(re, '$1') + ':' + calls;"
        ),
        Ok(Value::string("abc:1".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let d = Object.getOwnPropertyDescriptor(String.prototype, 'replace'); (d.value === String.prototype.replace) + ':' + d.writable + ':' + d.enumerable + ':' + d.configurable;"
        ),
        Ok(Value::string("true:true:false:true".to_owned().into()))
    );
    assert_eq!(
        eval("'foo foo'.replaceAll('foo', 'bar');"),
        Ok(Value::string("bar bar".to_owned().into()))
    );
    assert_eq!(
        eval("'abc'.replaceAll('', '-');"),
        Ok(Value::string("-a-b-c-".to_owned().into()))
    );
    assert_eq!(
        eval("'aba'.replaceAll('a', '[$&:$`:$\\']');"),
        Ok(Value::string("[a::ba]b[a:ab:]".to_owned().into()))
    );
    assert_eq!(
        eval(
            "'a-b-a'.replaceAll('a', function(match, position, input) { return match + position + input.length; });"
        ),
        Ok(Value::string("a05-b-a45".to_owned().into()))
    );
    assert_eq!(
        eval("'a1b2'.replaceAll(/(\\d)/g, '[$1:$&]');"),
        Ok(Value::string("a[1:1]b[2:2]".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let caught = false; try { 'abc'.replaceAll(/a/, 'x'); } catch (error) { caught = error instanceof TypeError; } caught;"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(
            "let calls = 0; let search = { [Symbol.match]: true, get flags() { calls = calls + 1; return 'g'; }, toString: function() { return 'a'; } }; 'aba'.replaceAll(search, 'x') + ':' + calls;"
        ),
        Ok(Value::string("xbx:1".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let search = { [Symbol.match]: false, get flags() { throw new Error('flags'); }, toString: function() { return 'a'; } }; 'aba'.replaceAll(search, 'x');"
        ),
        Ok(Value::string("xbx".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let caught = false; let search = { [Symbol.match]: true, flags: undefined }; try { 'abc'.replaceAll(search, 'x'); } catch (error) { caught = error instanceof TypeError; } caught;"
        ),
        Ok(Value::boolean(true))
    );
    assert!(
        eval(
            "let search = { get [Symbol.match]() { throw new Error('match'); }, toString: function() { throw new Error('toString'); } }; ''.replaceAll(search, 'x');"
        )
        .is_err()
    );
    assert_eq!(
        eval(
            "let calls = 0; let search = /./g; Object.defineProperty(search, Symbol.replace, { value: function(input, replacement) { calls = calls + 1; return this === search && input == 'abc' && replacement === 7 ? 42 : -1; } }); new String('abc').replaceAll(search, 7) + ':' + calls;"
        ),
        Ok(Value::string("42:1".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let poisoned = 0; let poison = { toString: function() { poisoned = poisoned + 1; throw new Error('poison'); } }; let search = /./g; Object.defineProperty(search, Symbol.replace, { value: function(input, replacement) { return input === poison && replacement === poison ? 'ok' : 'bad'; } }); ''.replaceAll.call(poison, search, poison) + ':' + poisoned;"
        ),
        Ok(Value::string("ok:0".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let search = { [Symbol.replace]: null, toString: function() { return 'a'; } }; 'aba'.replaceAll(search, 'x');"
        ),
        Ok(Value::string("xbx".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let caught = false; let search = { [Symbol.match]: false, [Symbol.replace]: 1, toString: function() { throw new Error('toString'); } }; try { ''.replaceAll(search, 'x'); } catch (error) { caught = error instanceof TypeError; } caught;"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(
            "let called = 0; class RE extends RegExp { [Symbol.replace](...args) { const actual = super[Symbol.replace](...args); called += 1; return actual; } toString() { throw 'searchValue'; } } let result = ''; for (const [[source, flags], input, replacement] of [[['b', 'g'], 'abc abc abc', 'z']]) { const search = new RE(source, flags); called = 0; result = input.replaceAll(search, replacement) + ':' + called; } result;"
        ),
        Ok(Value::string("azc azc azc:1".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let called = 0; let calls = 0; class RE extends RegExp { [Symbol.replace](...args) { const actual = super[Symbol.replace](...args); called += 1; return actual; } } for (const [source, input] of [['(a)', 'aaa abc']]) { const search = new RE(source, 'g'); called = 0; calls = 0; input.replaceAll(search, function(match, capture, position, string) { calls += (match === 'a' && capture === 'a' && string === input) ? 1 : 0; return 'z'; }); } called + ':' + calls;"
        ),
        Ok(Value::string("1:4".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let called = 0; class RE extends RegExp { [Symbol.replace](...args) { const actual = super[Symbol.replace](...args); called += 1; return actual; } } let out = []; for (const [[source, flags], input, replacement] of [[['b', 'g'], 'abc abc abc', 'z'], [['a(b)(ca)', 'g'], 'abcabcabcabc', '$2-$1']]) { called = 0; out.push(input.replaceAll(new RE(source, flags), replacement) + ':' + called); } out.join('|');"
        ),
        Ok(Value::string(
            "azc azc azc:1|ca-bbcca-bbc:1".to_owned().into()
        ))
    );
    assert_eq!(
        eval(
            "let called = 0; let calls; class RE extends RegExp { [Symbol.replace](...args) { const actual = super[Symbol.replace](...args); called += 1; return actual; } } function getFn(value) { return function(...args) { calls.push([this].concat(args)); return value; }; } const t = (function() { return this; })(); const input = 'aaa abc'; called = 0; calls = []; let actual = input.replaceAll(new RE('(a)', 'g'), getFn('z')); actual + ':' + called + ':' + calls.length + ':' + (calls[0][0] === t) + ':' + calls[3][3];"
        ),
        Ok(Value::string("zzz zbc:1:4:true:4".to_owned().into()))
    );
}

#[test]
fn evaluates_string_match_basic_regexp() {
    assert_eq!(
        eval("'abc'.match(/b/)[0];"),
        Ok(Value::string("b".to_owned().into()))
    );
    assert_eq!(eval("'abc'.match(/z/);"), Ok(Value::null()));
    assert_eq!(eval("'abc'.match(/b/).index;"), Ok(Value::number(1.0)));
    assert_eq!(
        eval("'abc'.match(/b/).input;"),
        Ok(Value::string("abc".to_owned().into()))
    );
}

#[test]
fn evaluates_string_match_global_regexp() {
    assert_eq!(
        eval("'343443444'.match(/34/g).length;"),
        Ok(Value::number(3.0))
    );
    assert_eq!(
        eval("'343443444'.match(/34/g)[1];"),
        Ok(Value::string("34".to_owned().into()))
    );
    assert_eq!(
        eval("'123456abcde7890'.match(/\\d{2}/g).join(',');"),
        Ok(Value::string("12,34,56,78,90".to_owned().into()))
    );
    assert_eq!(eval("'abc'.match(/\\d/g);"), Ok(Value::null()));
}

#[test]
fn evaluates_string_match_coercions() {
    assert_eq!(
        eval(
            "let calls = 0; let matcher = { [Symbol.match]: function(input) { calls = calls + 1; return this === matcher && input === 'abc' ? 42 : -1; } }; 'abc'.match(matcher) + ':' + calls;"
        ),
        Ok(Value::string("42:1".to_owned().into()))
    );
    assert!(
        eval(
            "let matcher = { get [Symbol.match]() { throw new Error('match'); } }; ''.match(matcher);"
        )
        .is_err()
    );
    assert_eq!(
        eval(
            "let matcher = { [Symbol.match]: null, toString: function() { return '\\\\d'; } }; 'ab3'.match(matcher)[0];"
        ),
        Ok(Value::string("3".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let original = RegExp.prototype[Symbol.match]; let calls = 0; RegExp.prototype[Symbol.match] = function(input) { calls = calls + 1; return this.source + ':' + input; }; let result = 'abc'.match('b'); RegExp.prototype[Symbol.match] = original; result + ':' + calls;"
        ),
        Ok(Value::string("b:abc:1".to_owned().into()))
    );
    assert_eq!(
        eval("String.prototype.match.call(12345, /34/)[0];"),
        Ok(Value::string("34".to_owned().into()))
    );
    assert_eq!(
        eval("'12345'.match(34)[0];"),
        Ok(Value::string("34".to_owned().into()))
    );
    assert_eq!(eval("'12345'.match(34).index;"), Ok(Value::number(2.0)));
    assert_eq!(eval("'undefined'.match().length;"), Ok(Value::number(1.0)));
    assert_eq!(eval("'undefined'.match().index;"), Ok(Value::number(0.0)));
    assert_eq!(
        eval("'ABBABAB'.match({ toString: function() { return 'AB'; } })[0];"),
        Ok(Value::string("AB".to_owned().into()))
    );
    assert_eq!(
        eval(
            "'ABBAB1ABAB1BBAA'.match({ toString: function() { return {}; }, valueOf: function() { return 1; } })[0];"
        ),
        Ok(Value::string("1".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let caught; try { 'ABBABAB'.match({ toString: function() { throw 'intostr'; } }); } catch (error) { caught = error; } caught;"
        ),
        Ok(Value::string("intostr".to_owned().into()))
    );
}

#[test]
fn evaluates_string_match_all_symbol_dispatch() {
    assert_eq!(
        eval("String.prototype.matchAll.length;"),
        Ok(Value::number(1.0))
    );
    assert_eq!(
        eval(
            "let d = Object.getOwnPropertyDescriptor(String.prototype, 'matchAll'); (d.value === String.prototype.matchAll) + ':' + d.writable + ':' + d.enumerable + ':' + d.configurable;"
        ),
        Ok(Value::string("true:true:false:true".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let calls = 0; let matcher = { [Symbol.matchAll]: function(input) { calls = calls + 1; return this === matcher && input === 'abc' ? 42 : -1; } }; 'abc'.matchAll(matcher) + ':' + calls;"
        ),
        Ok(Value::string("42:1".to_owned().into()))
    );
    assert_eq!(
        eval(
            "String.prototype.matchAll.call(12345, { [Symbol.matchAll]: function(input) { return input; } });"
        ),
        Ok(Value::string("12345".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let caught = false; try { ''.matchAll({ [Symbol.matchAll]: 1 }); } catch (error) { caught = error instanceof TypeError; } caught;"
        ),
        Ok(Value::boolean(true))
    );
    assert!(
        eval(
            "let matcher = { get [Symbol.matchAll]() { throw new Error('matchAll'); } }; ''.matchAll(matcher);"
        )
        .is_err()
    );
    assert!(eval("new String.prototype.matchAll();").is_err());
}

#[test]
fn evaluates_string_match_all_regexp_iterator() {
    assert_eq!(
        eval(
            "Array.from('a1 a2'.matchAll(/a./g)).map(function(match) { return match[0] + ':' + match.index + ':' + match.input; }).join('|');"
        ),
        Ok(Value::string("a1:0:a1 a2|a2:3:a1 a2".to_owned().into()))
    );
    assert_eq!(
        eval(
            "Array.from('-null-'.matchAll(null)).map(function(match) { return match[0] + ':' + match.index; }).join('|');"
        ),
        Ok(Value::string("null:1".to_owned().into()))
    );
    assert_eq!(
        eval(
            "Array.from('a'.matchAll()).map(function(match) { return match[0] + ':' + match.index; }).join('|');"
        ),
        Ok(Value::string(":0|:1".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let original = RegExp.prototype[Symbol.matchAll]; let calls = 0; RegExp.prototype[Symbol.matchAll] = function(input) { calls = calls + 1; return this.source + ':' + this.flags + ':' + input; }; let result = 'abc'.matchAll('b'); RegExp.prototype[Symbol.matchAll] = original; result + ':' + calls;"
        ),
        Ok(Value::string("b:g:abc:1".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let caught = false; try { ''.matchAll(/a/); } catch (error) { caught = error instanceof TypeError; } caught;"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(
            "let regexp = /a/g; Object.defineProperty(regexp, 'flags', { value: undefined }); let caught = false; try { ''.matchAll(regexp); } catch (error) { caught = error instanceof TypeError; } caught;"
        ),
        Ok(Value::boolean(true))
    );
}

#[test]
fn rejects_string_match_null_or_undefined_this() {
    assert_eq!(
        eval(
            "let caught = false; try { String.prototype.match.call(null, /./); } catch (error) { caught = error instanceof TypeError; } caught;"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(
            "let caught = false; try { String.prototype.match.call(undefined, /./); } catch (error) { caught = error instanceof TypeError; } caught;"
        ),
        Ok(Value::boolean(true))
    );
}

#[test]
fn rejects_string_match_all_null_or_undefined_this() {
    assert_eq!(
        eval(
            "let caught = false; try { String.prototype.matchAll.call(null, /./); } catch (error) { caught = error instanceof TypeError; } caught;"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(
            "let caught = false; try { String.prototype.matchAll.call(undefined, /./); } catch (error) { caught = error instanceof TypeError; } caught;"
        ),
        Ok(Value::boolean(true))
    );
}

#[test]
fn replace_all_scans_forward_without_repeating_regions() {
    // Matching and assembling both walk the subject once. The results must
    // still match the reference engine exactly, including surrogate pairs,
    // empty searches, function replacements, and `$` substitutions.
    assert_eq!(
        eval(
            "['aXbXc'.replaceAll('X','-'),\
              '\\u{1F600}a\\u{1F600}'.replaceAll('a','b'),\
              'aaa'.replaceAll('','-'),\
              'abc'.replace('b','[$&]'),\
              'a\\u{1F600}b'.replaceAll('\\u{1F600}','X'),\
              'xaxbx'.replaceAll('x', function (m, i) { return '[' + i + ']'; }),\
              'abcabc'.replaceAll('bc', '$`|$\\'')].join(';')"
        ),
        Ok(Value::string(
            "a-b-c;\u{1F600}b\u{1F600};-a-a-a-;a[b]c;aXb;[0]a[2]b[4];aa|abcaabca|"
                .to_owned()
                .into()
        ))
    );
    // Many matches over a long subject stay linear and correct.
    assert_eq!(
        eval(
            "var t = 'ab'.repeat(500); var r = t.replaceAll('b', 'c');\
             [r.length, r.slice(0, 4), r.indexOf('b')].join(':');"
        ),
        Ok(Value::string("1000:acac:-1".to_owned().into()))
    );
}

#[test]
fn prefix_and_suffix_tests_read_the_receiver_in_place() {
    assert_eq!(
        eval(
            "['abc'.startsWith('ab'), 'abc'.startsWith('b', 1), 'abc'.startsWith('b'),\
              'abc'.endsWith('bc'), 'abc'.endsWith('b', 2), 'abc'.endsWith('b'),\
              'abc'.includes('bc'), 'abc'.includes('c', 2), 'abc'.includes('a', 99),\
              'abc'.startsWith(''), 'abc'.endsWith(''), ''.startsWith(''),\
              'abc'.startsWith('abcd'), 'abc'.endsWith('zabc')].join(':')"
        ),
        Ok(Value::string(
            "true:true:false:true:true:false:true:true:false:true:true:true:false:false"
                .to_owned()
                .into()
        ))
    );
    // Non-ASCII receivers keep working, and a regexp argument still throws.
    assert_eq!(
        eval(
            "var threw = false; try { 'abc'.startsWith(/a/); } catch (error) { threw = error instanceof TypeError; }\
             [threw, '\\u00e9x'.startsWith('\\u00e9'), '\\u00e9x'.endsWith('x'),\
              '\\u00e9x'.includes('x'), '\\u{1F600}b'.endsWith('b')].join(':');"
        ),
        Ok(Value::string("true:true:true:true:true".to_owned().into()))
    );
}

#[test]
fn index_of_searches_from_a_byte_offset() {
    assert_eq!(
        eval(
            "['abcabc'.indexOf('b'), 'abcabc'.indexOf('b', 2), 'abc'.indexOf('z'),\
              'abc'.indexOf(''), 'abc'.indexOf('', 99), 'aa'.indexOf('a', -5),\
              'abc'.indexOf('abc'), 'abc'.indexOf('bc', 1)].join(':')"
        ),
        Ok(Value::string("1:4:-1:0:3:0:0:1".to_owned().into()))
    );
}

#[test]
fn string_replace_fast_path_and_spec_fallbacks() {
    assert_eq!(
        eval(
            r##"
            function run() {
                // Fast path: plain primitive strings (ASCII, Latin-1, UTF-16/surrogates)
                const basic = "foo-bar-foo".replace("foo", "baz");
                const prefix = "abcdef".replace("ab", "");
                const suffix = "abcdef".replace("ef", "");
                const whole = "abc".replace("abc", "XY");
                const toEmpty = "a".replace("a", "");
                const toSingle = "ab".replace("b", "");
                const notFound = "hello".replace("zzz", "!");
                const emptySearchEmpty = "".replace("", "x");
                const emptySearchNonEmpty = "abc".replace("", "x");
                const emptyBoth = "abc".replace("", "");
                const latin1 = "caf\u00e9 latte".replace("\u00e9", "e");
                const wideMatch = "a\u{1F600}b\u{1F600}c".replace("\u{1F600}", "!");
                const wideReplace = "a-b".replace("-", "\u{1F600}");
                const viaCall = String.prototype.replace.call("hello", "ell", "i");

                // Fallbacks: '$' substitution patterns must run full spec
                const dollarEsc = "abc".replace("b", "$$");
                const dollarMatch = "abc".replace("b", "[$&]");
                const dollarPre = "abc".replace("b", "[$`]");
                const dollarPost = "abc".replace("b", "[$']");
                const dollarWide = "a\u{1F600}c".replace("\u{1F600}", "[$&]");

                // Fallbacks: RegExp, custom Symbol.replace, function replacer, non-string args
                const rxGlobal = "a1b2c3".replace(/\d/g, "#");
                let symCalls = 0;
                const customSearch = {
                    [Symbol.replace](s, r) {
                        symCalls++;
                        return s + ":" + r;
                    }
                };
                const symRes = "hi".replace(customSearch, "ok");
                const fnRes = "a1b".replace("1", (m, off, s) => m + "@" + off + "/" + s);
                const undefSearch = "xundefinedy".replace(undefined, "Z");
                const omittedRep = "abc".replace("b");
                const objRecv = String.prototype.replace.call({ toString() { return "obj"; } }, "b", "B");

                // Receiver null/undefined throws TypeError
                let nullErr = false, undefErr = false;
                try { String.prototype.replace.call(null, "a", "b"); } catch (e) { nullErr = e instanceof TypeError; }
                try { String.prototype.replace.call(undefined, "a", "b"); } catch (e) { undefErr = e instanceof TypeError; }

                return [
                    basic, prefix, suffix, whole, toEmpty, toSingle, notFound,
                    emptySearchEmpty, emptySearchNonEmpty, emptyBoth,
                    latin1, wideMatch, wideReplace, viaCall,
                    dollarEsc, dollarMatch, dollarPre, dollarPost, dollarWide,
                    rxGlobal, symCalls, symRes, fnRes, undefSearch, omittedRep, objRecv,
                    nullErr, undefErr
                ].join("|");
            }
            run();
            "##
        ),
        Ok(Value::string(
            "baz-bar-foo|cdef|abcd|XY||a|hello|x|xabc|abc|cafe latte|a!b\u{1F600}c|a\u{1F600}b|hio|a$c|a[b]c|a[a]c|a[c]c|a[\u{1F600}]c|a#b#c#|1|hi:ok|a1@1/a1bb|xZy|aundefinedc|oBj|true|true"
                .into()
        ))
    );
}
