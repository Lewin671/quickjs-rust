//! Stage 5b verification tests for primary `Latin1 | Wide` `JsString` storage,
//! canonical encoding invariants, property/collection keys, WTF-16 eval
//! round-trips, direct `StringUnits` RegExp matching, and linear `charCodeAt`.

use std::time::Instant;

use crate::{JsString, StringUnits, Value, eval, eval_test262};

#[test]
fn latin1_and_wide_js_values_preserve_canonical_encoding_equality_order_and_collections() {
    let Ok(Value::String(latin1)) = eval("('café😀').slice(0, 4)") else {
        panic!("expected sliced string");
    };
    assert!(matches!(latin1.units(), StringUnits::Latin1(_)));
    assert_eq!(latin1, JsString::from("café"));

    let Ok(Value::String(upgraded)) = eval(
        "let base = 'abc';
         const alias = base;
         base += '\\u00FF';
         const stillLatin1 = base;
         base += '\\uD800';
         if (alias !== 'abc' || stillLatin1 !== 'abc\\u00FF') {
           throw new Error('COW alias mutated');
         }
         base;",
    ) else {
        panic!("expected upgraded string");
    };
    assert!(matches!(upgraded.units(), StringUnits::Wide(_)));
    assert_eq!(upgraded.to_code_units(), vec![97, 98, 99, 0x00FF, 0xD800]);

    let narrowed = upgraded.slice_units(0, 4);
    assert!(matches!(narrowed.units(), StringUnits::Latin1(_)));
    assert_eq!(narrowed.to_code_units(), vec![97, 98, 99, 0x00FF]);

    assert_eq!(
        eval(
            "const latin1FromSlice = ('café😀').slice(0, 4);
             const latin1FromCodes = String.fromCharCode(99, 97, 102, 0xE9);
             const pairFromHalves = String.fromCharCode(0xD83D) + String.fromCharCode(0xDE00);
             const loneHigh = String.fromCharCode(0xD800);
             const loneLow = String.fromCharCode(0xDC00);
             const pua = '\\u{F0000}';
             const puaHigh = String.fromCharCode(0xDB80);
             const fffd = '\\uFFFD';

             const map = new Map();
             map.set('café', 1);
             map.set(latin1FromSlice, 2);
             map.set('😀', 3);
             map.set(pairFromHalves, 4);
             map.set(loneHigh, 'lone-high');
             map.set(loneLow, 'lone-low');
             map.set(pua, 'pua');
             map.set(puaHigh, 'pua-high');
             map.set(fffd, 'fffd');

             const set = new Set(['café', latin1FromSlice, latin1FromCodes, '😀', pairFromHalves]);

             [
               map.get(latin1FromCodes),
               map.get('😀'),
               map.get(loneHigh),
               map.get(loneLow),
               map.get(pua),
               map.get(puaHigh),
               map.get(fffd),
               map.size,
               set.size,
               '\\u00FF' < '\\u0100',
               '\\u{10000}' < '\\uFFFD',
               pua.length + ':' + loneHigh.length + ':' + puaHigh.length
             ].join('|');"
        ),
        Ok(Value::String(
            "2|4|lone-high|lone-low|pua|pua-high|fffd|7|2|true|true|2:1:1".into()
        ))
    );
}

#[test]
fn property_keys_json_uri_and_eval_preserve_lone_surrogates_and_pua_scalars() {
    assert_eq!(
        eval_test262(
            "const loneHigh = String.fromCharCode(0xD800);
             const loneLow = String.fromCharCode(0xDC00);
             const pua = '\\u{F0000}';
             const puaHigh = String.fromCharCode(0xDB80);
             const fffd = '\\uFFFD';

             const obj = {};
             obj[loneHigh] = 'high';
             obj[loneLow] = 'low';
             obj[pua] = 'pua';
             obj[puaHigh] = 'puaHigh';
             obj[fffd] = 'fffd';

             const parsed = JSON.parse('{\"a\":\"\\\\ud800\",\"b\":\"\\u{F0000}\"}');
             const evalRoundTrip = eval('\"' + pua + '\" + String.fromCharCode(0xD800)');
             const fnRoundTrip = new Function('return \"' + pua + '\";')();
             const scriptRoundTrip = __quickjsRustEvalScript('\"' + pua + '\"');
             const tag = (s) => s[0].length + ':' + s.raw[0].length;
             const tagged = eval('tag`\\u{F0000}`');

             [
               obj[loneHigh],
               obj[loneLow],
               obj[pua],
               obj[puaHigh],
               obj[fffd],
               Reflect.ownKeys(obj).length,
               JSON.stringify(loneHigh) === '\"\\\\ud800\"',
               JSON.stringify(pua) === '\"\\u{F0000}\"',
               parsed.a === loneHigh && parsed.b === pua,
               escape(loneHigh) === '%uD800' && unescape('%uD800') === loneHigh,
               evalRoundTrip.length === 3
                 && evalRoundTrip.codePointAt(0) === 0xF0000
                 && evalRoundTrip.charCodeAt(2) === 0xD800,
               fnRoundTrip === pua && scriptRoundTrip === pua,
               tagged
             ].join('|');"
        ),
        Ok(Value::String(
            "high|low|pua|puaHigh|fffd|5|true|true|true|true|true|true|2:2".into()
        ))
    );
}

#[test]
fn regexp_operates_on_latin1_wide_surrogates_interior_last_index_and_lookbehind() {
    assert_eq!(
        eval(
            "const latin1 = 'café\\u00FFcafé';
             const rLatin1 = /café/g;
             const latin1Matches = [...latin1.matchAll(rLatin1)].map(m => m.index).join(',');

             // Interior surrogate lastIndex:
             // - /./uy fails at interior index 1 (resets lastIndex to 0),
             // - /./ug skips interior index 1 without rewinding to 0, matching 'a' at index 2,
             // - /./y (non-Unicode) matches the single trailing surrogate 0xDE00 at index 1.
             const stickyU = /./uy;
             stickyU.lastIndex = 1;
             const stickyURes = stickyU.exec('😀a');
             const globalU = /./ug;
             globalU.lastIndex = 1;
             const globalURes = globalU.exec('😀a');
             const stickyNonU = /./y;
             stickyNonU.lastIndex = 1;
             const stickyNonURes = stickyNonU.exec('😀a');
             const interiorInfo = [
               stickyURes === null && stickyU.lastIndex === 0,
               globalURes[0] === 'a' && globalURes.index === 2 && globalU.lastIndex === 3,
               stickyNonURes[0].charCodeAt(0) === 0xDE00 && stickyNonURes.index === 1 && stickyNonU.lastIndex === 2
             ].join(',');

             // Lookbehind and backreferences across lone surrogates and astral pairs.
             const lone = String.fromCharCode(0xD800);
             const backLone = /^(\\uD800)\\1$/.exec(lone + lone);
             const backLoneU = /^(\\uD800)\\1$/u.exec(lone + lone);
             const backPairU = /^(\\u{1F600})\\1$/u.exec('😀😀');
             const halfPairMismatch = /^(\\uD800)\\1/u.exec(lone + '\\u{10000}');
             const lbPair = /(?<=\\u{1F600})x/u.exec('😀x');
             const lbLone = /(?<=\\uD800)x/u.exec(lone + 'x');
             const lbInterior = /(?<=\\uDE00)x/u.exec('😀x');

             const replaced = ('a😀b' + lone + 'c')
               .replace(/😀/u, '[pair]')
               .replaceAll(lone, '[lone]');
             const splitU = 'a😀b'.split(/😀/u).join(':');
             const splitUnits = '😀'.split('').map(c => c.charCodeAt(0)).join(',');

             [
               latin1Matches,
               interiorInfo,
               backLone !== null && backLone[1] === lone,
               backLoneU !== null && backLoneU[1] === lone,
               backPairU !== null && backPairU[1] === '😀',
               halfPairMismatch === null,
               lbPair.index,
               lbLone.index,
               lbInterior === null,
               replaced,
               splitU,
               splitUnits
             ].join('|');"
        ),
        Ok(Value::String(
            "0,5|true,true,true|true|true|true|true|2|1|true|a[pair]b[lone]c|a:b|55357,56832"
                .into()
        ))
    );
}

#[test]
fn wide_string_char_code_at_loop_is_o1_per_unit() {
    // 4 UTF-16 units per repeat ('中' = 0x4E2D, '😀' = 0xD83D 0xDE00, lone = 0xD800)
    // * 5,000 repeats = 20,000 Wide UTF-16 code units!
    let expected_per_block: u64 = 0x4E2D + 0xD83D + 0xDE00 + 0xD800;
    let expected_sum = (expected_per_block * 5_000) as f64;

    let start = Instant::now();
    let result = eval(
        "const block = '中😀' + String.fromCharCode(0xD800);
         const s = block.repeat(5000);
         if (s.length !== 20000) throw new Error('unexpected length: ' + s.length);
         let sum = 0;
         for (let i = 0; i < s.length; i++) {
           sum += s.charCodeAt(i);
         }
         sum;",
    );
    let elapsed = start.elapsed();

    assert_eq!(result, Ok(Value::Number(expected_sum)));
    assert!(
        elapsed.as_secs() < 2,
        "20,000-unit Wide charCodeAt loop took {elapsed:?} (expected O(N) milliseconds)"
    );
}
