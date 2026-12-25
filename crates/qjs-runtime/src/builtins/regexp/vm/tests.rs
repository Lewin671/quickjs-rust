use super::{RegexpMatch, RegexpScratch, exec_match};
use crate::JsString;
use crate::regexp::bytecode::{RegExpFlags, SearchHint};
use crate::regexp::compiler;

/// Compiles `source` and matches it once, as `exec` does through the realm's
/// program cache.
#[allow(clippy::too_many_arguments)]
fn prepared_match_js(
    source: &JsString,
    input: &JsString,
    start_index: usize,
    ignore_case: bool,
    unicode: bool,
    dot_all: bool,
    multiline: bool,
    exact_start: bool,
) -> Option<RegexpMatch> {
    let flags = RegExpFlags::new(ignore_case, multiline, dot_all, unicode, false);
    let program =
        compiler::compile_with_stack_window(source, flags, None).expect("valid test regexp");
    let mut scratch = RegexpScratch::default();
    exec_match(
        &program,
        input,
        start_index,
        exact_start,
        &mut scratch,
        None,
    )
    .expect("regexp test execution must not fail")
}

#[allow(clippy::too_many_arguments)]
fn prepared_match(
    source: &str,
    input: &JsString,
    start_index: usize,
    ignore_case: bool,
    unicode: bool,
    dot_all: bool,
    multiline: bool,
    exact_start: bool,
) -> Option<RegexpMatch> {
    prepared_match_js(
        &JsString::from(source),
        input,
        start_index,
        ignore_case,
        unicode,
        dot_all,
        multiline,
        exact_start,
    )
}

/// Test wrapper keeping the historical six-argument signature (multiline off).
fn regexp_match_range(
    source: &str,
    input: &str,
    start_index: usize,
    ignore_case: bool,
    unicode: bool,
    dot_all: bool,
) -> Option<RegexpMatch> {
    prepared_match(
        source,
        &crate::JsString::from(input),
        start_index,
        ignore_case,
        unicode,
        dot_all,
        false,
        false,
    )
}

fn regexp_match_range_inner(
    source: &str,
    input: &crate::JsString,
    start_index: usize,
    ignore_case: bool,
    unicode: bool,
    dot_all: bool,
    multiline: bool,
) -> Option<RegexpMatch> {
    prepared_match(
        source,
        input,
        start_index,
        ignore_case,
        unicode,
        dot_all,
        multiline,
        false,
    )
}

fn regexp_match_at(
    source: &str,
    input: &crate::JsString,
    start_index: usize,
    ignore_case: bool,
    unicode: bool,
    dot_all: bool,
    multiline: bool,
) -> Option<RegexpMatch> {
    prepared_match(
        source,
        input,
        start_index,
        ignore_case,
        unicode,
        dot_all,
        multiline,
        true,
    )
}

#[test]
fn captures_greedy_quantified_group_range() {
    let matched = regexp_match_range(r"([0-9]+)", "31", 0, false, false, false).unwrap();
    assert_eq!((matched.start, matched.end), (0, 2));
    assert_eq!(matched.captures, vec![Some((0, 2))]);
}

#[test]
fn greedy_simple_atom_backtracks_against_trailing_atom() {
    // The linear-scan fast path for `\d+` must still backtrack so the trailing
    // `5` can match: the greedy run gives back its last digit.
    let matched = regexp_match_range(r"\d+5", "12345", 0, false, false, false).unwrap();
    assert_eq!((matched.start, matched.end), (0, 5));

    // Anchored class repetition over the whole input, then `$`.
    let matched = regexp_match_range(r"^[a-z]+$", "abcdef", 0, false, false, false).unwrap();
    assert_eq!((matched.start, matched.end), (0, 6));
    assert!(regexp_match_range(r"^[a-z]+$", "abc1", 0, false, false, false).is_none());
}

#[test]
fn fixed_width_simple_atoms_preserve_greedy_and_lazy_retries() {
    let greedy = regexp_match_range(r"^[a-c]+c$", "abcc", 0, false, false, false).unwrap();
    assert_eq!((greedy.start, greedy.end), (0, 4));

    let lazy = regexp_match_range(r"^\d+?3$", "123", 0, false, false, false).unwrap();
    assert_eq!((lazy.start, lazy.end), (0, 3));

    // Unicode mode retains explicit boundaries because one dot can consume a
    // surrogate pair; this also guards the fixed-width admission boundary.
    let input = JsString::from_units(&[0xD83D, 0xDE00, 0x78]);
    let unicode = regexp_match_range_inner(r"^.+x$", &input, 0, false, true, false, false).unwrap();
    // Matcher coordinates are UTF-16 code-unit offsets.
    assert_eq!((unicode.start, unicode.end), (0, 3));
}

#[test]
fn exact_simple_atoms_preserve_captures_and_unicode_advancement() {
    // The literal, class, and decimal escape all have an implicit `{1}`
    // quantifier. Their direct route must retain the surrounding capture.
    let matched = regexp_match_range(r"^(a)[b]\d$", "ab7", 0, false, false, false).unwrap();
    assert_eq!((matched.start, matched.end), (0, 3));
    assert_eq!(matched.captures, vec![Some((0, 1))]);

    // In Unicode mode a direct `.` route must advance past the entire
    // surrogate pair, rather than accepting its high code-unit half.
    let input = JsString::from_units(&[0xD83D, 0xDE00]);
    let matched = regexp_match_range_inner(r"^.$", &input, 0, false, true, false, false).unwrap();
    assert_eq!((matched.start, matched.end), (0, 2));
}

#[test]
fn lazy_simple_atom_takes_shortest_run() {
    let matched = regexp_match_range(r"a.*?c", "axxcxxc", 0, false, false, false).unwrap();
    assert_eq!((matched.start, matched.end), (0, 4));
}

#[test]
fn streamed_simple_repetition_preserves_first_full_match_priority() {
    let greedy = regexp_match_range(r"a*(a|aa)", "aa", 0, false, false, false).unwrap();
    assert_eq!((greedy.start, greedy.end), (0, 2));
    assert_eq!(greedy.captures, vec![Some((1, 2))]);

    let lazy = regexp_match_range(r"a*?(a|aa)", "aa", 0, false, false, false).unwrap();
    assert_eq!((lazy.start, lazy.end), (0, 1));
    assert_eq!(lazy.captures, vec![Some((0, 1))]);
}

#[test]
fn streamed_compound_repetition_backtracks_to_first_full_match() {
    // The repeated group first consumes every `a`. Its trailing `aa` then
    // forces the streamed choice walker to retry an earlier accept state
    // without losing the capture from the final retained repetition.
    let greedy = regexp_match_range(r"^(a|aa)*aa$", "aaa", 0, false, false, false).unwrap();
    assert_eq!((greedy.start, greedy.end), (0, 3));
    assert_eq!(greedy.captures, vec![Some((0, 1))]);

    // Lazy traversal tries the zero-count continuation first, then expands
    // just far enough for the same full match.
    let lazy = regexp_match_range(r"^(a|aa)*?aa$", "aaa", 0, false, false, false).unwrap();
    assert_eq!((lazy.start, lazy.end), (0, 3));
    assert_eq!(lazy.captures, vec![Some((0, 1))]);
}

#[test]
fn capture_free_repeated_groups_preserve_ordered_choices() {
    let greedy = regexp_match_range(r"^(?:a|aa)*aa$", "aaa", 0, false, false, false).unwrap();
    assert_eq!((greedy.start, greedy.end), (0, 3));

    let lazy = regexp_match_range(r"^(?:a|aa)*?aa$", "aaa", 0, false, false, false).unwrap();
    assert_eq!((lazy.start, lazy.end), (0, 3));

    let nested = regexp_match_range(r"^(?:(?:a|aa)+)+b$", "aaab", 0, false, false, false).unwrap();
    assert_eq!((nested.start, nested.end), (0, 4));

    let empty = regexp_match_range(r"^(?:a?)*a$", "a", 0, false, false, false).unwrap();
    assert_eq!((empty.start, empty.end), (0, 1));
}

#[test]
fn nested_repeated_groups_keep_collected_outcomes_isolated() {
    let greedy = regexp_match_range(r"^((a|aa)+)+b$", "aaab", 0, false, false, false).unwrap();
    assert_eq!((greedy.start, greedy.end), (0, 4));
    assert_eq!(greedy.captures, vec![Some((0, 3)), Some((2, 3))]);

    let lazy = regexp_match_range(r"^((a|aa)+?)+?b$", "aaab", 0, false, false, false).unwrap();
    assert_eq!((lazy.start, lazy.end), (0, 4));
    assert_eq!(lazy.captures, vec![Some((2, 3)), Some((2, 3))]);
}

#[test]
fn capture_bearing_repeated_group_choices_remain_failure_atomic() {
    let matched = regexp_match_range(r"^((a|aa)+)+?aa$", "aaaa", 0, false, false, false).unwrap();
    assert_eq!((matched.start, matched.end), (0, 4));
    assert_eq!(matched.captures, vec![Some((0, 2)), Some((1, 2))]);

    // Exhausting the same nested choice graph at successive candidate starts
    // must not expose a retained capture or an active pooled state.
    let matched = regexp_match_range(r"((a|aa)+)+z", "xxaaaaz", 0, false, false, false).unwrap();
    assert_eq!((matched.start, matched.end), (2, 7));
    assert_eq!(matched.captures, vec![Some((2, 6)), Some((5, 6))]);
    assert!(regexp_match_range(r"^((a|aa)+)+z$", "aaaa", 0, false, false, false).is_none());
}

#[test]
fn nested_simple_repetitions_keep_boundary_scratch_isolated() {
    let matched =
        regexp_match_range(r"^(a+b+)+c$", "aaabbbaaabbc", 0, false, false, false).unwrap();
    assert_eq!((matched.start, matched.end), (0, 12));
    assert_eq!(matched.captures, vec![Some((6, 11))]);

    let backtracked = regexp_match_range(r"^a+ab+$", "aaabb", 0, false, false, false).unwrap();
    assert_eq!((backtracked.start, backtracked.end), (0, 5));
}

#[test]
fn first_match_failure_restores_state_for_the_next_alternative() {
    // The first alternative advances through a simple repetition before its
    // continuation fails. The second alternative must start at the original
    // index with untouched captures.
    let matched = regexp_match_range(r"^a+b$|^(a)$", "a", 0, false, false, false).unwrap();
    assert_eq!((matched.start, matched.end), (0, 1));
    assert_eq!(matched.captures, vec![Some((0, 1))]);

    // Exercise the same rollback after candidate-start scanning has skipped a
    // prefix, so the restored index is not always zero.
    let matched = regexp_match_range(r"a+b|(a)", "za", 0, false, false, false).unwrap();
    assert_eq!((matched.start, matched.end), (1, 2));
    assert_eq!(matched.captures, vec![Some((1, 2))]);
}

#[test]
fn candidate_start_reuse_clears_captures_from_failed_attempts() {
    // At start zero the first alternative writes capture 1 before `y` fails,
    // and no alternative succeeds. The next candidate start must reuse the
    // capture buffer with only capture 2 set by the successful alternative.
    let matched = regexp_match_range(r"(?:x(a)y)|(a)", "xa", 0, false, false, false).unwrap();
    assert_eq!((matched.start, matched.end), (1, 2));
    assert_eq!(matched.captures, vec![None, Some((1, 2))]);
}

#[test]
fn capture_journal_restores_nested_alternatives_and_negative_lookahead() {
    // The first nested alternative writes capture 1 before its continuation
    // fails. The second alternative and its backreference must observe an
    // untouched first slot.
    let matched = regexp_match_range(r"^(?:(a)c|(b))\2$", "bb", 0, false, false, false).unwrap();
    assert_eq!((matched.start, matched.end), (0, 2));
    assert_eq!(matched.captures, vec![None, Some((0, 1))]);

    // A negative lookahead always discards captures from its body, including
    // a capture written before a later atom makes the assertion body fail.
    let matched = regexp_match_range(r"^(?!(a)b)(a)$", "a", 0, false, false, false).unwrap();
    assert_eq!((matched.start, matched.end), (0, 1));
    assert_eq!(matched.captures, vec![None, Some((0, 1))]);
}

#[test]
fn optional_zero_width_group_uses_the_zero_count_capture_state() {
    // Derived from:
    // test/built-ins/RegExp/lookahead-quantifier-match-groups.js
    let unquantified =
        regexp_match_range(r"(?:(?=(abc)))a", "abc", 0, false, false, false).unwrap();
    assert_eq!(unquantified.captures, vec![Some((0, 3))]);

    for source in [r"(?:(?=(abc)))?a", r"(?:(?=(abc))){0,1}a"] {
        let matched = regexp_match_range(source, "abc", 0, false, false, false).unwrap();
        assert_eq!((matched.start, matched.end), (0, 1));
        assert_eq!(matched.captures, vec![None], "{source}");
    }

    let required =
        regexp_match_range(r"(?:(?=(abc))){1,1}a", "abc", 0, false, false, false).unwrap();
    assert_eq!(required.captures, vec![Some((0, 3))]);
}

#[test]
fn js_string_slice_units_preserves_surrogate_pairs_and_halves() {
    let text = JsString::from("A😀B");
    assert_eq!(text.slice_units(1, 3), "😀");
    assert_eq!(text.slice_units(1, 2).to_code_units(), vec![0xD83D]);
    assert_eq!(text.slice_units(2, 3).to_code_units(), vec![0xDE00]);
    assert_eq!(text.slice_units(1, 3).to_code_units(), vec![0xD83D, 0xDE00]);
}

#[test]
fn unicode_pua_scalar_is_one_quantified_atom() {
    let scalar = JsString::from_utf8_str("\u{F0000}");
    let input = scalar.repeat_units(2);

    let plus = prepared_match_js(
        &JsString::concat_all(&[scalar.clone(), JsString::from("+")]),
        &input,
        0,
        false,
        true,
        false,
        false,
        false,
    )
    .expect("plus must consume both scalar values");
    assert_eq!((plus.start, plus.end), (0, 4));

    let counted = prepared_match_js(
        &JsString::concat_all(&[scalar.clone(), JsString::from("{2}")]),
        &input,
        0,
        false,
        true,
        false,
        false,
        false,
    )
    .expect("counted repetition must consume both scalar values");
    assert_eq!((counted.start, counted.end), (0, 4));

    let lookbehind = prepared_match_js(
        &JsString::concat_all(&[JsString::from("(?<="), scalar, JsString::from("{2})$")]),
        &input,
        0,
        false,
        true,
        false,
        false,
        false,
    )
    .expect("reverse matcher must treat the pair as one scalar atom");
    assert_eq!((lookbehind.start, lookbehind.end), (4, 4));
}

#[test]
fn unicode_backreferences_compare_code_points_across_utf16_pairs() {
    let from_utf8 = JsString::from_utf8_str("\u{F0000}");
    let from_units = JsString::from_units(&[0xDB80, 0xDC00]);
    for input in [
        JsString::concat_all(&[from_utf8.clone(), from_units.clone()]),
        JsString::concat_all(&[from_units.clone(), from_utf8.clone()]),
    ] {
        let matched = regexp_match_range_inner(r"^(.)\1$", &input, 0, false, true, false, false)
            .expect("equivalent scalar representations must match a backreference");
        assert_eq!((matched.start, matched.end), (0, 4));
    }

    let reverse_input = JsString::concat_all(&[from_units, from_utf8]);
    assert!(
        regexp_match_range_inner(r"(?<=\1(.))$", &reverse_input, 0, false, true, false, false)
            .is_some()
    );
}

#[test]
fn unicode_backreferences_never_consume_half_a_canonical_pair() {
    let canonical_pair = JsString::from_utf8_str("\u{10000}");
    let lone_high = JsString::from_code_unit(0xD800);
    let forward_input = JsString::concat_all(&[lone_high, canonical_pair.clone()]);
    assert!(
        regexp_match_range_inner(r"^(.)\1", &forward_input, 0, false, true, false, false).is_none()
    );

    let lone_low = JsString::from_code_unit(0xDC00);
    let reverse_input = JsString::concat_all(&[canonical_pair, lone_low]);
    assert!(
        regexp_match_range_inner(r"(?<=\1(.))$", &reverse_input, 0, false, true, false, false)
            .is_none()
    );
}

#[test]
fn unicode_code_unit_escape_does_not_match_a_pair_high_half() {
    let scalar = JsString::from_utf8_str("\u{F0000}");
    assert!(regexp_match_range_inner(r"^\uDB80", &scalar, 0, false, true, false, false).is_none());
    assert!(regexp_match_range_inner(r"^\uDB80+", &scalar, 0, false, true, false, false).is_none());
    assert!(
        regexp_match_range_inner(r"^\u{F0000}$", &scalar, 0, false, true, false, false).is_some()
    );
}

#[test]
fn counted_simple_atom_respects_bounds() {
    let matched = regexp_match_range(r"a{2,3}", "aaaa", 0, false, false, false).unwrap();
    assert_eq!((matched.start, matched.end), (0, 3));
    assert!(regexp_match_range(r"a{2,3}", "a", 0, false, false, false).is_none());
}

#[test]
fn property_escape_repetition_matches_full_run() {
    let text = "z".repeat(5000);
    let matched = regexp_match_range(r"^\p{L}+$", &text, 0, false, true, false).unwrap();
    assert_eq!((matched.start, matched.end), (0, 5000));
    let mut mixed = text.clone();
    mixed.push('1');
    assert!(regexp_match_range(r"^\p{L}+$", &mixed, 0, false, true, false).is_none());
}

#[test]
fn captures_nested_group_ranges() {
    let matched = regexp_match_range(r"((x))", "foo-x-bar", 0, false, false, false).unwrap();
    assert_eq!((matched.start, matched.end), (4, 5));
    assert_eq!(matched.captures, vec![Some((4, 5)), Some((4, 5))]);
}

#[test]
fn matches_numbered_backreferences() {
    let matched = regexp_match_range(
        r"^(a+)\1*,\1+$",
        "aaaaaaaaaa,aaaaaaaaaaaaaaa",
        0,
        false,
        false,
        false,
    )
    .unwrap();
    assert_eq!((matched.start, matched.end), (0, 26));
    assert_eq!(matched.captures, vec![Some((0, 5))]);
}

#[test]
fn unicode_character_classes_match_surrogate_pairs_as_code_points() {
    let high = JsString::from_code_unit(0xD834);
    let low = JsString::from_code_unit(0xDF06);
    let pattern = JsString::concat_all(&[
        JsString::from("["),
        high.clone(),
        low.clone(),
        JsString::from("]"),
    ]);
    let input = JsString::from_units(&[0xD834, 0xDF06]);

    let matched = prepared_match_js(&pattern, &input, 0, false, true, false, false, false).unwrap();
    assert_eq!((matched.start, matched.end), (0, 2));
    assert!(prepared_match_js(&pattern, &high, 0, false, true, false, false, false).is_none());
    assert!(prepared_match_js(&pattern, &low, 0, false, true, false, false, false).is_none());
}

#[test]
fn unicode_character_class_escapes_advance_over_surrogate_pairs() {
    let input = JsString::from_units(&[0xD800, 0xDC00]);

    let matched = regexp_match_range_inner(r"^\S$", &input, 0, false, true, false, false).unwrap();
    assert_eq!((matched.start, matched.end), (0, 2));
    let matched = regexp_match_range_inner(r"^\D$", &input, 0, false, true, false, false).unwrap();
    assert_eq!((matched.start, matched.end), (0, 2));
    let matched = regexp_match_range_inner(r"^\W$", &input, 0, false, true, false, false).unwrap();
    assert_eq!((matched.start, matched.end), (0, 2));

    assert!(regexp_match_range_inner(r"^\S$", &input, 0, false, false, false, false).is_none());
}

#[test]
fn legacy_decimal_escapes_define_character_class_ranges() {
    let matched = regexp_match_range(r"[\12-\14]+", "\n\n", 0, false, false, false).unwrap();
    assert_eq!((matched.start, matched.end), (0, 2));
    assert!(regexp_match_range(r"[\12-\14]+", "\t", 0, false, false, false).is_none());
}

#[test]
fn legacy_octal_escapes_match_top_level_atoms() {
    let matched = regexp_match_range(r"\00", "\u{0000}", 0, false, false, false).unwrap();
    assert_eq!((matched.start, matched.end), (0, 1));
    let matched = regexp_match_range(r"\07", "\u{0007}", 0, false, false, false).unwrap();
    assert_eq!((matched.start, matched.end), (0, 1));
    let matched = regexp_match_range(r"\0111", "\u{0009}1", 0, false, false, false).unwrap();
    assert_eq!((matched.start, matched.end), (0, 2));
    let matched = regexp_match_range(r"\0003", "\u{0000}3", 0, false, false, false).unwrap();
    assert_eq!((matched.start, matched.end), (0, 2));
}

#[test]
fn hex_escapes_match_code_units() {
    // `\xHH` decodes two hex digits to a single code unit, as a top-level atom
    // and inside a character class (including as a range bound).
    let matched = regexp_match_range(r"\x41", "A", 0, false, false, false).unwrap();
    assert_eq!((matched.start, matched.end), (0, 1));
    assert!(regexp_match_range(r"\x41", "x41", 0, false, false, false).is_none());
    let matched = regexp_match_range(r"[\x5D]", "]", 0, false, false, false).unwrap();
    assert_eq!((matched.start, matched.end), (0, 1));
    assert!(regexp_match_range(r"[\x5D]", "x", 0, false, false, false).is_none());
    let matched = regexp_match_range(r"[\xC0-\xD6]", "\u{00C7}", 0, false, false, false).unwrap();
    assert_eq!((matched.start, matched.end), (0, 1));
    assert!(regexp_match_range(r"[\xC0-\xD6]", "A", 0, false, false, false).is_none());
    // Unicode mode and case-insensitive matching.
    let matched = regexp_match_range(r"\x41", "A", 0, false, true, false).unwrap();
    assert_eq!((matched.start, matched.end), (0, 1));
    let matched = regexp_match_range(r"\x41", "a", 0, true, false, false).unwrap();
    assert_eq!((matched.start, matched.end), (0, 1));
    // Annex B: `\x` without two hex digits is a literal `x`.
    let matched = regexp_match_range(r"\x4", "x4", 0, false, false, false).unwrap();
    assert_eq!((matched.start, matched.end), (0, 2));
}

#[test]
fn unicode_ignore_case_uses_simple_case_folding() {
    assert!(regexp_match_range(r"\u212a", "k", 0, true, false, false).is_none());
    assert!(regexp_match_range(r"\u212a", "K", 0, true, false, false).is_none());
    assert!(regexp_match_range(r"\u212a", "k", 0, false, true, false).is_none());
    assert!(regexp_match_range(r"\u212a", "K", 0, false, true, false).is_none());

    let matched = regexp_match_range(r"\u212a", "k", 0, true, true, false).unwrap();
    assert_eq!((matched.start, matched.end), (0, 1));
    let matched = regexp_match_range(r"\u212a", "K", 0, true, true, false).unwrap();
    assert_eq!((matched.start, matched.end), (0, 1));

    let simple_pairs = [
        (r"\u0390", "\u{1fd3}"),
        (r"\u1fd3", "\u{0390}"),
        (r"\u03b0", "\u{1fe3}"),
        (r"\u1fe3", "\u{03b0}"),
        (r"\ufb05", "\u{fb06}"),
        (r"\ufb06", "\u{fb05}"),
    ];
    for (pattern, text) in simple_pairs {
        let matched = regexp_match_range(pattern, text, 0, true, true, false).unwrap();
        assert_eq!((matched.start, matched.end), (0, 1));
        assert!(regexp_match_range(pattern, text, 0, true, false, false).is_none());
    }

    assert!(regexp_match_range(r"\u0390", "\u{03b9}", 0, true, true, false).is_none());
}

#[test]
fn legacy_class_control_escapes_match_digits_and_underscore() {
    let matched = regexp_match_range(r"[\c0]", "\u{0010}", 0, false, false, false).unwrap();
    assert_eq!((matched.start, matched.end), (0, 1));
    let matched = regexp_match_range(r"[\c_]", "\u{001f}", 0, false, false, false).unwrap();
    assert_eq!((matched.start, matched.end), (0, 1));
    let matched = regexp_match_range(r"[\c00]+", "0\u{0010}", 0, false, false, false).unwrap();
    assert_eq!((matched.start, matched.end), (0, 2));
    assert!(regexp_match_range(r"\c0", "\u{0010}", 0, false, false, false).is_none());
}

#[test]
fn annex_b_control_escape_fallbacks_match_literals() {
    let matched = regexp_match_range(r"\cA", "\u{0001}", 0, false, false, false).unwrap();
    assert_eq!((matched.start, matched.end), (0, 1));
    assert!(regexp_match_range(r"\cЖ", "cЖ", 0, false, false, false).is_none());
    let matched = regexp_match_range(r"\cЖ", r"\cЖ", 0, false, false, false).unwrap();
    assert_eq!((matched.start, matched.end), (0, 3));

    let matched = regexp_match_range(r"[\c!]+", r"\c!", 0, false, false, false).unwrap();
    assert_eq!((matched.start, matched.end), (0, 3));
    assert!(regexp_match_range(r"[\c!]", "\u{0001}", 0, false, false, false).is_none());
    let matched =
        regexp_match_range(r"[0-9A-Za-z_\$(|)\[\]\/\\^]", "$", 0, false, false, false).unwrap();
    assert_eq!((matched.start, matched.end), (0, 1));
}

#[test]
fn annex_b_malformed_named_backreferences_are_identity_escapes() {
    let matched = regexp_match_range(r"\k<a>", "k<a>", 0, false, false, false).unwrap();
    assert_eq!((matched.start, matched.end), (0, 4));
    let matched = regexp_match_range(r"\k<a>\1", "k<a>\u{0001}", 0, false, false, false).unwrap();
    assert_eq!((matched.start, matched.end), (0, 5));
    let matched = regexp_match_range(r"\1(b)\k<a>", "bk<a>", 0, false, false, false).unwrap();
    assert_eq!((matched.start, matched.end), (0, 5));
}

#[test]
fn pattern_source_compiles_as_written_without_rewriting() {
    // A pattern without spaces must not be compiled as a different, spaced
    // pattern, whatever text it happens to spell.
    let compact = "^(Sun|Mon|Tue|Wed|Thu|Fri|Sat)(Jan|Feb|Mar|Apr|May|Jun|Jul|Aug|Sep|Oct|Nov|Dec)[0-9]{2}[0-9]{4}[0-9]{2}:[0-9]{2}:[0-9]{2}GMT[+-][0-9]{4}(\\(.+\\))?$";
    let spaced_input = "Mon Jan 01 2020 00:00:00 GMT+0000";
    assert!(regexp_match_range(compact, spaced_input, 0, false, false, false).is_none());
    let compact_input = "MonJan01202000:00:00GMT+0000";
    let matched = regexp_match_range(compact, compact_input, 0, false, false, false).unwrap();
    assert_eq!((matched.start, matched.end), (0, compact_input.len()));
}

#[test]
fn top_level_alternatives_match_leftmost_first() {
    let matched = regexp_match_range("1|12", "123", 0, false, false, false).unwrap();
    assert_eq!((matched.start, matched.end), (0, 1));

    let matched = regexp_match_range("2|12", "1.012", 0, false, false, false).unwrap();
    assert_eq!((matched.start, matched.end), (3, 5));
}

#[test]
fn top_level_alternatives_ignore_character_class_pipes() {
    let matched = regexp_match_range("[a|b]c|de", "bc", 0, false, false, false).unwrap();
    assert_eq!((matched.start, matched.end), (0, 2));

    let matched = regexp_match_range("[a|b]c|de", "de", 0, false, false, false).unwrap();
    assert_eq!((matched.start, matched.end), (0, 2));
}

#[test]
fn lazy_quantifiers_try_shorter_matches_first() {
    let matched = regexp_match_range("a+?", "aaa", 0, false, false, false).unwrap();
    assert_eq!((matched.start, matched.end), (0, 1));

    let matched = regexp_match_range("a??a", "a", 0, false, false, false).unwrap();
    assert_eq!((matched.start, matched.end), (0, 1));

    let matched = regexp_match_range("a[a-z]{2,4}?", "abcdefghi", 0, false, false, false).unwrap();
    assert_eq!((matched.start, matched.end), (0, 3));
}

#[test]
fn lazy_simple_atom_requires_its_minimum_before_the_continuation() {
    assert!(regexp_match_range("^a{3,}?$", "aa", 0, false, false, false).is_none());
    let matched = regexp_match_range("a{2,}?", "aaaa", 0, false, false, false).unwrap();
    assert_eq!((matched.start, matched.end), (0, 2));
    let matched = regexp_match_range("^a{2,}?$", "aaaa", 0, false, false, false).unwrap();
    assert_eq!((matched.start, matched.end), (0, 4));
    let matched = regexp_match_range("a{0}?b", "ab", 0, false, false, false).unwrap();
    assert_eq!((matched.start, matched.end), (1, 2));
}

#[test]
fn lazy_simple_atom_stops_at_its_upper_bound_and_first_atom_failure() {
    // From index 0 the lazy run may not exceed two repetitions, so the match
    // starts one position later.
    let matched = regexp_match_range("a{1,2}?b", "aaab", 0, false, false, false).unwrap();
    assert_eq!((matched.start, matched.end), (1, 4));
    // The class run ends at `x`; the continuation never sees a later `;`.
    assert!(regexp_match_range("^[^x]*?;", "abx;", 0, false, false, false).is_none());
}

#[test]
fn lazy_simple_atom_continuations_keep_captures_backreferences_and_lookahead() {
    let matched =
        regexp_match_range(r#""([^]*?)""#, r#"x"ab"cd""#, 0, false, false, false).unwrap();
    assert_eq!((matched.start, matched.end), (1, 5));
    assert_eq!(matched.captures, vec![Some((2, 4))]);

    let matched = regexp_match_range(r"(\w+?)=\1;", "ab=ab;", 0, false, false, false).unwrap();
    assert_eq!((matched.start, matched.end), (0, 6));
    assert_eq!(matched.captures, vec![Some((0, 2))]);

    let matched = regexp_match_range(r"[^]*?(?=;)", "abc;", 0, false, false, false).unwrap();
    assert_eq!((matched.start, matched.end), (0, 3));
    let matched = regexp_match_range(r"[\s\S]*?(?!a)", "aab", 0, false, false, false).unwrap();
    assert_eq!((matched.start, matched.end), (0, 2));
}

#[test]
fn lazy_simple_atom_advances_by_code_point_in_unicode_mode() {
    let input = JsString::from_units(&[0xD83D, 0xDE00, 0xD83D, 0xDE00, u16::from(b'x')]);
    let matched =
        regexp_match_range_inner(r"^(.+?)x$", &input, 0, false, true, false, false).unwrap();
    assert_eq!(matched.end, input.len_units());
    assert_eq!(matched.captures, vec![Some((0, input.len_units() - 1))]);
    // Without `u` the same lazy dot steps one code unit and stops after one
    // half of the first pair.
    let matched = regexp_match_range_inner(r"^.+?", &input, 0, false, false, false, false).unwrap();
    assert_eq!((matched.start, matched.end), (0, 1));
}

#[test]
fn lazy_simple_atom_at_a_sticky_start_matches_only_from_that_index() {
    let input = crate::JsString::from("ab;cd;");
    let matched = regexp_match_at("[^x]*?;", &input, 3, false, false, false, false).unwrap();
    assert_eq!((matched.start, matched.end), (3, 6));
    let input = crate::JsString::from("ab;cdx");
    assert!(regexp_match_at("[^x]*?;", &input, 3, false, false, false, false).is_none());
}

#[test]
fn nested_lazy_quantified_groups_prune_duplicate_states() {
    let input = "<html>\n<body onXXX=\"alert(event.type);\">\n<p>Kibology for all</p>\n<p>All for Kibology</p>\n</body>\n</html>";
    let matched =
        regexp_match_range(r"<body.*>((.*\n?)*?)<\/body>", input, 0, true, false, false).unwrap();
    assert_eq!((matched.start, matched.end), (7, 96));
    assert_eq!(matched.captures, vec![Some((40, 89)), Some((65, 89))]);
}

#[test]
fn quantified_group_visited_states_preserve_capture_distinctions() {
    // Both alternatives reach the same input index and repetition count. The
    // first leaves capture 2 unmatched, so only the second can satisfy the
    // following backreference and trailing `b`.
    let matched =
        regexp_match_range(r"^(?:(a)|(a)){1}\2b$", "aab", 0, false, false, false).unwrap();
    assert_eq!((matched.start, matched.end), (0, 3));
    assert_eq!(matched.captures, vec![None, Some((0, 1))]);
}

#[test]
fn quantified_groups_preserve_atom_order_and_clear_skipped_captures() {
    let matched =
        regexp_match_range("(aa|aabaac|ba|b|c)*", "aabaac", 0, false, false, false).unwrap();
    assert_eq!((matched.start, matched.end), (0, 4));
    assert_eq!(matched.captures, vec![Some((2, 4))]);

    let matched =
        regexp_match_range("(z)((a+)?(b+)?(c))*", "zaacbbbcac", 0, false, false, false).unwrap();
    assert_eq!((matched.start, matched.end), (0, 10));
    assert_eq!(
        matched.captures,
        vec![
            Some((0, 1)),
            Some((8, 10)),
            Some((8, 9)),
            None,
            Some((9, 10)),
        ]
    );
}

#[test]
fn dot_excludes_line_terminators_unless_dot_all() {
    for line_terminator in ['\n', '\r', '\u{2028}', '\u{2029}'] {
        assert!(
            regexp_match_range(".", &line_terminator.to_string(), 0, false, false, false).is_none()
        );
        assert!(
            regexp_match_range(".", &line_terminator.to_string(), 0, false, false, true).is_some()
        );
    }

    assert!(regexp_match_range(".", "\u{0085}", 0, false, false, false).is_some());
    assert!(regexp_match_range(".", "\u{000b}", 0, false, false, false).is_some());
    assert!(regexp_match_range(".", "\u{000c}", 0, false, false, false).is_some());
    assert!(regexp_match_range("^.$", "\u{10300}", 0, false, false, false).is_none());
    assert!(regexp_match_range("^.$", "\u{10300}", 0, false, true, false).is_some());
}

#[test]
fn whitespace_escapes_use_ecmascript_character_set() {
    for whitespace in [
        '\t', '\n', '\u{000b}', '\u{000c}', '\r', ' ', '\u{00a0}', '\u{1680}', '\u{2000}',
        '\u{200a}', '\u{2028}', '\u{2029}', '\u{202f}', '\u{205f}', '\u{3000}', '\u{feff}',
    ] {
        let input = whitespace.to_string();
        assert!(regexp_match_range(r"^\s$", &input, 0, false, false, false).is_some());
        assert!(regexp_match_range(r"^[\s]$", &input, 0, false, false, false).is_some());
        assert!(regexp_match_range(r"^\S$", &input, 0, false, false, false).is_none());
        assert!(regexp_match_range(r"^[\S]$", &input, 0, false, false, false).is_none());
    }

    for non_whitespace in ['\u{0085}', '\u{180e}', 'A', '_', '0'] {
        let input = non_whitespace.to_string();
        assert!(regexp_match_range(r"^\s$", &input, 0, false, false, false).is_none());
        assert!(regexp_match_range(r"^[\s]$", &input, 0, false, false, false).is_none());
        assert!(regexp_match_range(r"^\S$", &input, 0, false, false, false).is_some());
        assert!(regexp_match_range(r"^[\S]$", &input, 0, false, false, false).is_some());
    }
}

#[test]
fn unicode_property_escapes_match_code_points() {
    // General_Category, scripts, and binary properties, positive and negated.
    assert!(regexp_match_range(r"^\p{Nd}$", "5", 0, false, true, false).is_some());
    assert!(regexp_match_range(r"^\p{Lu}$", "A", 0, false, true, false).is_some());
    assert!(regexp_match_range(r"^\p{Lu}$", "a", 0, false, true, false).is_none());
    assert!(regexp_match_range(r"^\P{Lu}$", "a", 0, false, true, false).is_some());
    assert!(regexp_match_range(r"^\p{L}$", "\u{00E9}", 0, false, true, false).is_some());
    assert!(regexp_match_range(r"^\p{Script=Greek}$", "\u{03B1}", 0, false, true, false).is_some());
    // Astral code point matched as a single code point.
    assert!(regexp_match_range(r"^\p{Any}$", "\u{1F600}", 0, false, true, false).is_some());
    let low = JsString::from_code_unit(0xDE00);
    let pair = JsString::from_units(&[0xD83D, 0xDE00]);
    assert!(
        regexp_match_range_inner(r"^\p{Surrogate}$", &low, 0, false, true, false, false).is_some()
    );
    assert!(
        regexp_match_range_inner(r"^\p{Surrogate}$", &pair, 0, false, true, false, false).is_none()
    );
    // Inside a character class, optionally combined with other atoms.
    assert!(regexp_match_range(r"^[\p{Nd}\p{Lu}]$", "5", 0, false, true, false).is_some());
    assert!(regexp_match_range(r"^[\p{Nd}A-F]$", "C", 0, false, true, false).is_some());
    assert!(regexp_match_range(r"^[^\p{Nd}]$", "x", 0, false, true, false).is_some());
    assert!(regexp_match_range(r"^[^\p{Nd}]$", "5", 0, false, true, false).is_none());
    // In non-unicode mode `\p` is an identity escape for the literal `p`.
    assert!(regexp_match_range(r"\p{Nd}", "p{Nd}", 0, false, false, false).is_some());
}

#[test]
fn property_escapes_resolve_once_and_match_repeatedly() {
    // Resolving the property table per character was prohibitively slow; the
    // matcher now caches each escape's resolution keyed by pattern position.
    // A long greedy repetition must still match every code point correctly.
    let letters: String = std::iter::repeat_n('a', 50_000).collect();
    let matched = regexp_match_range(r"^\p{L}+$", &letters, 0, false, true, false).unwrap();
    assert_eq!((matched.start, matched.end), (0, letters.len()));

    // A single non-letter at the end must fail the anchored match.
    let mut mixed = letters.clone();
    mixed.push('5');
    assert!(regexp_match_range(r"^\p{L}+$", &mixed, 0, false, true, false).is_none());

    // A property escape inside a class followed by a literal range still uses
    // the correct class-relative bounds after the cached escape.
    let matched = regexp_match_range(r"^[\p{Lu}a-f]+$", "ABCabf", 0, false, true, false).unwrap();
    assert_eq!((matched.start, matched.end), (0, 6));
    assert!(regexp_match_range(r"^[\p{Lu}a-f]+$", "ABCg", 0, false, true, false).is_none());

    // A negated character class with a cached property escape.
    let matched = regexp_match_range(r"^[^\p{Nd}]+$", "abc", 0, false, true, false).unwrap();
    assert_eq!((matched.start, matched.end), (0, 3));
    assert!(regexp_match_range(r"^[^\p{Nd}]+$", "ab2", 0, false, true, false).is_none());
}

#[test]
fn long_greedy_repetition_does_not_overflow_the_stack() {
    // A greedy quantified atom over a long input must not recurse per
    // repetition; the matcher uses an explicit work stack instead.
    let input: String = std::iter::repeat_n('0', 200_000).collect();
    let matched = regexp_match_range(r"^\d+$", &input, 0, false, false, false).unwrap();
    assert_eq!((matched.start, matched.end), (0, input.len()));

    // A trailing mismatch must still terminate without exploring exponential
    // backtracking states.
    let mut mismatch = input.clone();
    mismatch.push('x');
    assert!(regexp_match_range(r"^\d+$", &mismatch, 0, false, false, false).is_none());
}

#[test]
fn multiline_anchors_match_around_line_terminators() {
    // Without the multiline flag, `$` only matches at end of input.
    let input = "pairs\nmakes\tdouble";
    assert!(
        regexp_match_range_inner(
            "s$",
            &crate::JsString::from(input),
            0,
            false,
            false,
            false,
            false
        )
        .is_none()
    );
    // With multiline, `$` matches before a `\n` (the `s` in "pairs").
    let matched = regexp_match_range_inner(
        "s$",
        &crate::JsString::from(input),
        0,
        false,
        false,
        false,
        true,
    )
    .unwrap();
    assert_eq!((matched.start, matched.end), (4, 5));

    // `^` matches after a line terminator in multiline mode.
    let matched = regexp_match_range_inner(
        "^makes",
        &crate::JsString::from("pairs\nmakes"),
        0,
        false,
        false,
        false,
        true,
    )
    .unwrap();
    assert_eq!((matched.start, matched.end), (6, 11));
    assert!(
        regexp_match_range_inner(
            "^makes",
            &crate::JsString::from("pairs\nmakes"),
            0,
            false,
            false,
            false,
            false
        )
        .is_none()
    );

    // All ECMAScript line terminators are recognized.
    for terminator in ['\n', '\r', '\u{2028}', '\u{2029}'] {
        let input = format!("a{terminator}b");
        assert!(
            regexp_match_range_inner(
                "^b",
                &crate::JsString::from(&input),
                0,
                false,
                false,
                false,
                true
            )
            .is_some(),
            "`^b` should match after U+{:04X}",
            terminator as u32
        );
    }

    // Sticky multiline still honors line boundaries.
    assert!(
        regexp_match_at(
            "^b",
            &crate::JsString::from("a\nb"),
            2,
            false,
            false,
            false,
            true
        )
        .is_some()
    );
}

#[test]
fn named_groups_capture_and_backreference() {
    let matched = regexp_match_range(
        r"(?<year>\d{4})-(?<month>\d{2})",
        "2024-06",
        0,
        false,
        false,
        false,
    )
    .unwrap();
    assert_eq!((matched.start, matched.end), (0, 7));
    assert_eq!(matched.captures, vec![Some((0, 4)), Some((5, 7))]);

    // `\k<name>` matches the same text as the named group.
    let matched = regexp_match_range(r"(?<c>.)\k<c>", "abxx", 0, false, false, false).unwrap();
    assert_eq!((matched.start, matched.end), (2, 4));
    assert!(regexp_match_range(r"^(?<c>.)\k<c>$", "ab", 0, false, false, false).is_none());
}

#[test]
fn lookahead_assertions_are_zero_width() {
    let matched = regexp_match_range(r"a(?=b)", "ab", 0, false, false, false).unwrap();
    assert_eq!((matched.start, matched.end), (0, 1));
    assert!(regexp_match_range(r"a(?=b)", "ac", 0, false, false, false).is_none());

    let matched = regexp_match_range(r"a(?!b)", "ac", 0, false, false, false).unwrap();
    assert_eq!((matched.start, matched.end), (0, 1));
    assert!(regexp_match_range(r"a(?!b)", "ab", 0, false, false, false).is_none());
}

#[test]
fn lookahead_does_not_backtrack_after_continuation_fails() {
    let matched = regexp_match_range(r"(?=(a+))a*b\1", "baaabac", 0, false, false, false).unwrap();
    assert_eq!((matched.start, matched.end), (3, 6));
    assert_eq!(matched.captures, vec![Some((3, 4))]);
}

#[test]
fn lookbehind_assertions_match_preceding_text() {
    let matched = regexp_match_range(r"(?<=\$)\d+", "$100", 0, false, false, false).unwrap();
    assert_eq!((matched.start, matched.end), (1, 4));
    assert!(regexp_match_range(r"(?<=\$)\d+", "100", 0, false, false, false).is_none());

    let matched = regexp_match_range(r"(?<!\$)\d+", "a100", 0, false, false, false).unwrap();
    assert_eq!((matched.start, matched.end), (1, 4));
    // The first digit after `$` is excluded, so matching starts one later.
    let matched = regexp_match_range(r"(?<!\$)\d+", "$100", 0, false, false, false).unwrap();
    assert_eq!((matched.start, matched.end), (2, 4));
}

#[test]
fn lookbehind_repeated_groups_keep_reverse_capture_priority() {
    let matched = regexp_match_range(r"(?<=(\w){3})def", "abcdef", 0, false, false, false).unwrap();
    assert_eq!((matched.start, matched.end), (3, 6));
    assert_eq!(matched.captures, vec![Some((0, 1))]);
}

#[test]
fn lookbehind_fixed_alternatives_match_from_the_assertion_backwards() {
    let matched =
        regexp_match_range(r".*(?<=(..|...|....))(.*)", "xabcd", 0, false, false, false).unwrap();
    assert_eq!((matched.start, matched.end), (0, 5));
    assert_eq!(matched.captures, vec![Some((3, 5)), Some((5, 5))]);
}

#[test]
fn lookbehind_greedy_quantifiers_keep_widest_capture() {
    let matched = regexp_match_range(r"(?<=(b+))c", "abbbbbbc", 0, false, false, false).unwrap();
    assert_eq!((matched.start, matched.end), (7, 8));
    assert_eq!(matched.captures, vec![Some((1, 7))]);
}

#[test]
fn lookbehind_does_not_backtrack_after_continuation_fails() {
    assert!(regexp_match_range(r"(?<=([abc]+)).\1", "abcdbc", 0, false, false, false).is_none());
}

#[test]
fn lookbehind_backreferences_use_reverse_matching_order() {
    let matched = regexp_match_range(r"(?<=\1(\w+))c", "ababc", 0, false, false, false).unwrap();
    assert_eq!((matched.start, matched.end), (4, 5));
    assert_eq!(matched.captures, vec![Some((2, 4))]);

    let matched = regexp_match_range(r"(?<=(\w+)\1)c", "ababc", 0, false, false, false).unwrap();
    assert_eq!((matched.start, matched.end), (4, 5));
    assert_eq!(matched.captures, vec![Some((0, 4))]);
}

/// Whether the search skips start positions for `source` (see `SearchHint`),
/// so a test of skipped positions cannot pass vacuously.
fn filters_starts(source: &str, ignore_case: bool, multiline: bool) -> bool {
    let flags = RegExpFlags::new(ignore_case, multiline, false, false, false);
    let program = compiler::compile_with_stack_window(&JsString::from(source), flags, None)
        .expect("valid test regexp");
    !matches!(program.search_hint, SearchHint::None)
}

#[test]
fn start_filter_skips_positions_no_alternative_can_begin_at() {
    let source = r#""[^"]*"|true|-?\d+(?:\.\d*)?"#;
    assert!(filters_starts(source, false, false));
    let matched = regexp_match_range(source, "x = -12.5, y", 0, false, false, false).unwrap();
    assert_eq!((matched.start, matched.end), (4, 9));
    let matched = regexp_match_range(source, "a 7", 0, false, false, false).unwrap();
    assert_eq!((matched.start, matched.end), (2, 3));
    let matched = regexp_match_range(source, "q \"ab\" true", 1, false, false, false).unwrap();
    assert_eq!((matched.start, matched.end), (2, 6));
    assert!(regexp_match_range(source, "abc xyz", 0, false, false, false).is_none());

    assert!(filters_starts(r"B+", true, false));
    let matched = regexp_match_range(r"B+", "aabb", 0, true, false, false).unwrap();
    assert_eq!((matched.start, matched.end), (2, 4));

    assert!(filters_starts(r"(?<name>q)z|(r)", false, false));
    let matched = regexp_match_range(r"(?<name>q)z|(r)", "aqqzr", 0, false, false, false).unwrap();
    assert_eq!((matched.start, matched.end), (2, 4));
    assert_eq!(matched.captures, vec![Some((2, 3)), None]);
}

#[test]
fn start_filter_admits_only_input_start_for_a_leading_caret() {
    assert!(filters_starts(r"^ab", false, false));
    assert!(regexp_match_range(r"^ab", "abab", 1, false, false, false).is_none());
    let matched = regexp_match_range(r"^ab", "abab", 0, false, false, false).unwrap();
    assert_eq!((matched.start, matched.end), (0, 2));

    // `^` inside a leading group mixes with consuming alternatives.
    assert!(filters_starts(r"(?:^|:|,)(?:\s*\[)+", false, false));
    let matched =
        regexp_match_range(r"(?:^|:|,)(?:\s*\[)+", "a: [[x", 0, false, false, false).unwrap();
    assert_eq!((matched.start, matched.end), (1, 5));
    let matched = regexp_match_range(r"(?:^|:|,)(?:\s*\[)+", "[x", 0, false, false, false).unwrap();
    assert_eq!((matched.start, matched.end), (0, 1));

    // Under multiline `^` matches after a line terminator, so `^ab` is not
    // `AnchoredStart` (though FIRST-set still filters start chars to `'a'`).
    let ml_prog = compiler::compile_with_stack_window(
        &JsString::from(r"^ab"),
        RegExpFlags::new(false, true, false, false, false),
        None,
    )
    .expect("valid regexp");
    assert!(!matches!(ml_prog.search_hint, SearchHint::AnchoredStart));
    let matched = regexp_match_range_inner(
        r"^ab",
        &crate::JsString::from("x\nab"),
        0,
        false,
        false,
        false,
        true,
    )
    .unwrap();
    assert_eq!((matched.start, matched.end), (2, 4));
}

#[test]
fn start_filter_leaves_every_position_to_patterns_it_does_not_model() {
    for source in [r"a?", r"a*b?", r"$", r"a|"] {
        assert!(!filters_starts(source, false, false), "{source}");
    }
    // FIRST-set dataflow models optional groups and zero-width assertions too.
    for source in [r"(?:ab)?c", r"(?=a)a", r"\ba", r"(a)?b"] {
        assert!(filters_starts(source, false, false), "{source}");
    }
    let matched = regexp_match_range(r"(a)?b", "xxb", 0, false, false, false).unwrap();
    assert_eq!((matched.start, matched.end), (2, 3));
    let matched = regexp_match_range(r"\ba", "b a", 0, false, false, false).unwrap();
    assert_eq!((matched.start, matched.end), (2, 3));
}

#[test]
fn symbol_split_falls_back_when_any_spec_observable_lookup_is_modified() {
    // 1. Own `constructor` override
    assert_eq!(
        crate::eval(
            r#"
            let ctorCalls = 0;
            const re = /,/;
            re.constructor = {
                [Symbol.species]: function(src, flags) {
                    ctorCalls++;
                    return new RegExp(src, flags);
                }
            };
            const out = "a,b,c".split(re);
            ctorCalls + ":" + out.join("|");
            "#
        ),
        Ok(crate::Value::string("1:a|b|c".into()))
    );

    // 2. RegExp.prototype.constructor override
    assert_eq!(
        crate::eval(
            r#"
            let protoCtorCalls = 0;
            const orig = RegExp.prototype.constructor;
            RegExp.prototype.constructor = {
                [Symbol.species]: function(src, flags) {
                    protoCtorCalls++;
                    return new orig(src, flags);
                }
            };
            const out = "a,b".split(/,/);
            protoCtorCalls + ":" + out.join("|");
            "#
        ),
        Ok(crate::Value::string("1:a|b".into()))
    );

    // 3. RegExp[Symbol.species] override
    assert_eq!(
        crate::eval(
            r#"
            let speciesCalls = 0;
            Object.defineProperty(RegExp, Symbol.species, {
                get() {
                    speciesCalls++;
                    return function(src, flags) {
                        return new RegExp(src, flags);
                    };
                },
                configurable: true
            });
            const out = "x-y-z".split(/-/);
            speciesCalls + ":" + out.join("|");
            "#
        ),
        Ok(crate::Value::string("1:x|y|z".into()))
    );

    // 4. Own and prototype `flags` override
    assert_eq!(
        crate::eval(
            r#"
            let ownFlags = 0;
            const r1 = /a/;
            Object.defineProperty(r1, "flags", {
                get() { ownFlags++; return "i"; }
            });
            const s1 = "xAx".split(r1).join("|");

            let protoFlags = 0;
            Object.defineProperty(RegExp.prototype, "flags", {
                get() { protoFlags++; return "i"; },
                configurable: true
            });
            const s2 = "xAx".split(/a/).join("|");
            ownFlags + ":" + s1 + ";" + protoFlags + ":" + s2;
            "#
        ),
        Ok(crate::Value::string("1:x|x;1:x|x".into()))
    );

    // 5. Each of the 8 individual flag getters (own and prototype)
    for flag_prop in [
        "hasIndices",
        "global",
        "ignoreCase",
        "multiline",
        "dotAll",
        "unicode",
        "unicodeSets",
        "sticky",
    ] {
        let script = format!(
            r#"
            let ownHits = 0;
            const r1 = /,/;
            Object.defineProperty(r1, "{flag_prop}", {{
                get() {{ ownHits++; return false; }}
            }});
            const a1 = "a,b".split(r1).join("|");

            let protoHits = 0;
            const origDesc = Object.getOwnPropertyDescriptor(RegExp.prototype, "{flag_prop}");
            Object.defineProperty(RegExp.prototype, "{flag_prop}", {{
                get() {{ protoHits++; return origDesc.get.call(this); }},
                configurable: true
            }});
            const a2 = "a,b".split(/,/).join("|");
            ownHits + ":" + a1 + ";" + protoHits + ":" + a2;
            "#
        );
        assert_eq!(
            crate::eval(&script),
            Ok(crate::Value::string("1:a|b;1:a|b".into())),
            "flag getter {flag_prop} must be observable in Symbol.split"
        );
    }

    // 6. Own and prototype `Symbol.match` override (observed by `new RegExp(rx, newFlags)`)
    assert_eq!(
        crate::eval(
            r#"
            let matchHits = 0;
            const r1 = /,/;
            Object.defineProperty(r1, Symbol.match, {
                get() { matchHits++; return true; }
            });
            const a1 = "a,b".split(r1).join("|");

            let protoMatchHits = 0;
            Object.defineProperty(RegExp.prototype, Symbol.match, {
                get() { protoMatchHits++; return true; },
                configurable: true
            });
            const a2 = "a,b".split(/,/).join("|");
            (matchHits >= 1) + ":" + a1 + ";" + (protoMatchHits >= 1) + ":" + a2;
            "#
        ),
        Ok(crate::Value::string("true:a|b;true:a|b".into()))
    );

    // 7. RegExp.prototype.exec override
    assert_eq!(
        crate::eval(
            r#"
            let execCalls = 0;
            const origExec = RegExp.prototype.exec;
            RegExp.prototype.exec = function(s) {
                execCalls++;
                return origExec.call(this, s);
            };
            const out = "a,b".split(/,/).join("|");
            (execCalls > 0) + ":" + out;
            "#
        ),
        Ok(crate::Value::string("true:a|b".into()))
    );

    // 8. `lastIndex` non-writable or observable object value on receiver
    assert_eq!(
        crate::eval(
            r#"
            const r1 = /,/;
            Object.defineProperty(r1, "lastIndex", { value: 0, writable: false });
            const a1 = "a,b".split(r1).join("|");

            const r2 = /,/;
            let lastIdxReads = 0;
            r2.lastIndex = { valueOf() { lastIdxReads++; return 0; } };
            const a2 = "a,b".split(r2).join("|");
            const rep = "a,b".replace(r2, ";");
            a1 + "|" + a2 + "|" + rep + "|" + (lastIdxReads > 0);
            "#
        ),
        Ok(crate::Value::string("a|b|a|b|a;b|true".into()))
    );

    // 9. `limit` object mutating `RegExp.prototype.exec` during ToUint32(limit)
    assert_eq!(
        crate::eval(
            r#"
            let mutatedExecCalls = 0;
            const origExec = RegExp.prototype.exec;
            const limitObj = {
                valueOf() {
                    RegExp.prototype.exec = function(s) {
                        mutatedExecCalls++;
                        return origExec.call(this, s);
                    };
                    return 2;
                }
            };
            const out = "a,b,c".split(/,/, limitObj).join("|");
            (mutatedExecCalls > 0) + ":" + out;
            "#
        ),
        Ok(crate::Value::string("true:a|b".into()))
    );
}

#[test]
fn symbol_replace_falls_back_when_any_spec_observable_lookup_is_modified() {
    // 1. Prototype `flags` getter override on Symbol.replace
    assert_eq!(
        crate::eval(
            r#"
            let hits = 0;
            Object.defineProperty(RegExp.prototype, "flags", {
                get() { hits++; return ""; },
                configurable: true
            });
            const out = "aba".replace(/a/g, "X");
            hits + ":" + out;
            "#
        ),
        Ok(crate::Value::string("1:Xba".into()))
    );

    // 2. Own `exec` override on Symbol.replace
    assert_eq!(
        crate::eval(
            r#"
            let calls = 0;
            const r = /a/g;
            const orig = RegExp.prototype.exec;
            r.exec = function(s) { calls++; return orig.call(this, s); };
            const out = "aba".replace(r, "X");
            calls + ":" + out;
            "#
        ),
        Ok(crate::Value::string("3:XbX".into()))
    );

    // 3. Non-writable `lastIndex` throws TypeError on global replace
    assert_eq!(
        crate::eval(
            r#"
            const r = /a/g;
            Object.defineProperty(r, "lastIndex", { value: 0, writable: false });
            try {
                "aba".replace(r, "X");
                "no-throw";
            } catch (e) {
                e.name;
            }
            "#
        ),
        Ok(crate::Value::string("TypeError".into()))
    );

    // 4. Non-global sticky replace updates lastIndex on fast path
    assert_eq!(
        crate::eval(
            r#"
            const r = /a/y;
            r.lastIndex = 1;
            const out1 = "baa".replace(r, "X");
            const li1 = r.lastIndex;
            const out2 = "bxx".replace(r, "X");
            const li2 = r.lastIndex;
            out1 + ":" + li1 + ":" + out2 + ":" + li2;
            "#
        ),
        Ok(crate::Value::string("bXa:2:bxx:0".into()))
    );
}

#[test]
fn unicode_property_escape_case_folding_order_matches_u_and_v_modes() {
    // Defect 1 & 2: u-mode complements before folding; v-mode folds before complementing.
    // Both standalone `\P{...}` and in-class `[\P{...}]` share `property_escape_ranges`.
    assert_eq!(
        crate::eval(
            r#"
            [
                /\P{Lu}/iu.test("a"),
                /\P{Lu}/iu.test("A"),
                /[\P{Lu}]/iu.test("a"),
                /[^\P{Lu}]/iu.test("a"),
                /\P{Lu}/iv.test("a"),
                /\P{Lu}/iv.test("A"),
                /[\P{Lu}]/iv.test("a"),
                /[^\P{Lu}]/iv.test("a"),
                /\P{Ll}/iu.test("A"),
                /[\P{Ll}]/iv.test("A"),
                /\P{Lowercase}/iu.test("A"),
                /[\P{Lowercase}]/iv.test("A"),
                /\P{ASCII}/iu.test("s"),
                /\P{ASCII}/iu.test("\u017f"),
                /\P{ASCII}/iv.test("s"),
                /[\P{ASCII}]/iv.test("s"),
            ].join(",");
            "#
        ),
        Ok(crate::Value::string(
            "true,true,true,false,false,false,false,true,true,false,true,false,true,true,false,false"
                .into()
        ))
    );

    // Exhaustive code-point parity between standalone `\p`/`\P` and in-class `[\p]`/`[\P]`
    // across all 0..=0x10FFFF for Lu, Ll, Lt, Lowercase, and ASCII under both `iu` and `iv`.
    for prop in ["Lu", "Ll", "Lt", "Lowercase", "ASCII"] {
        for unicode_sets in [false, true] {
            let flags = RegExpFlags::new(true, false, false, !unicode_sets, unicode_sets);
            for negated in [false, true] {
                let esc = if negated { "P" } else { "p" };
                let standalone = compiler::compile_with_stack_window(
                    &JsString::from(format!("^\\{esc}{{{prop}}}$")),
                    flags,
                    None,
                )
                .expect("standalone property");
                let in_class = compiler::compile_with_stack_window(
                    &JsString::from(format!("^[\\{esc}{{{prop}}}]$")),
                    flags,
                    None,
                )
                .expect("in-class property");
                assert_eq!(
                    standalone.code, in_class.code,
                    "bytecode mismatch for \\{esc}{{{prop}}} v={unicode_sets}"
                );
                assert_eq!(
                    standalone.classes.len(),
                    in_class.classes.len(),
                    "class count mismatch for \\{esc}{{{prop}}} v={unicode_sets}"
                );
                if let (Some(c1), Some(c2)) = (standalone.classes.first(), in_class.classes.first())
                {
                    assert_eq!(
                        c1.ascii_mask, c2.ascii_mask,
                        "ASCII mask mismatch for \\{esc}{{{prop}}} v={unicode_sets}"
                    );
                    assert_same_non_ascii(&c1.non_ascii, &c2.non_ascii);
                }
                // Under `iv`, `[^\p{X}]` and `\P{X}` are also identical (fold then complement).
                if unicode_sets {
                    let opp_esc = if negated { "p" } else { "P" };
                    let neg_class = compiler::compile_with_stack_window(
                        &JsString::from(format!("^[^\\{opp_esc}{{{prop}}}]$")),
                        flags,
                        None,
                    )
                    .expect("negated in-class property");
                    assert_eq!(
                        standalone.code, neg_class.code,
                        "iv negated-class bytecode mismatch for \\{esc}{{{prop}}}"
                    );
                    assert_eq!(
                        standalone.classes.len(),
                        neg_class.classes.len(),
                        "iv negated-class count mismatch for \\{esc}{{{prop}}}"
                    );
                    if let (Some(c1), Some(c2)) =
                        (standalone.classes.first(), neg_class.classes.first())
                    {
                        assert_eq!(c1.ascii_mask, c2.ascii_mask);
                        assert_same_non_ascii(&c1.non_ascii, &c2.non_ascii);
                    }
                }
            }
        }
    }
}

fn assert_same_non_ascii(
    a: &super::super::bytecode::NonAsciiSet,
    b: &super::super::bytecode::NonAsciiSet,
) {
    use super::super::bytecode::NonAsciiSet;
    match (a, b) {
        (NonAsciiSet::Empty, NonAsciiSet::Empty) | (NonAsciiSet::All, NonAsciiSet::All) => {}
        (NonAsciiSet::Ranges(r1), NonAsciiSet::Ranges(r2)) => assert_eq!(r1, r2),
        _ => panic!("non-ASCII class representation mismatch"),
    }
}

#[test]
fn more_than_32767_capture_groups_preserve_exact_backtracking_and_65535_limit() {
    // Defect 3: capture slots above 65,535 (group > 32,767) must not truncate or collide
    // with UNDO_REG_* tags on backtracking.
    assert_eq!(
        crate::eval(
            r#"
            const n = 33000;
            const r1 = new RegExp("()".repeat(n - 1) + "(a)(?:x|y)");
            const m1 = r1.exec("ay");
            const r2 = new RegExp("()".repeat(n - 1) + "(?:(a)x|(b)y)");
            const m2 = r2.exec("by");
            const r3 = new RegExp("()".repeat(65534) + "(z)");
            const m3 = r3.exec("z");
            let overLimitCtor = "none";
            try {
                new RegExp("()".repeat(65536));
            } catch (e) {
                overLimitCtor = e.name;
            }
            [
                m1.length,
                m1[n],
                m2.length,
                m2[n] === undefined,
                m2[n + 1],
                m3.length,
                m3[65535],
                overLimitCtor,
            ].join(":");
            "#
        ),
        Ok(crate::Value::string(
            "33001:a:33002:true:b:65536:z:SyntaxError".into()
        ))
    );
}

#[test]
fn counted_quantifiers_compile_linearly_and_large_patterns_never_throw_at_exec() {
    // Item 4: nested counted quantifiers emit body once (linear bytecode size).
    let nested_src = format!("{}a{}", "(".repeat(20), "){2,3}".repeat(20));
    let compiled = compiler::compile_with_stack_window(
        &JsString::from(nested_src.as_str()),
        RegExpFlags::default(),
        None,
    )
    .expect("nested counted quantifier compiles cleanly");
    assert!(
        compiled.code.len() < 2048,
        "expected linear bytecode size, got {} bytes",
        compiled.code.len()
    );

    assert_eq!(
        crate::eval(
            r#"
            const nested = new RegExp("(".repeat(20) + "a" + "){2,3}".repeat(20));
            const countedOk = !nested.test("a") && /(?:a){2,3}/.exec("aaaa")[0] === "aaa";
            const lazyCounted = /(a?){2,3}?b/.exec("aab");
            const seq = "ab".repeat(50000);
            const seqOk = new RegExp(seq).test(seq);
            const altWords = [];
            for (let i = 0; i < 10000; i++) altWords.push("w" + i);
            const altRe = new RegExp(altWords.join("|"));
            const altOk = altRe.exec("w9999")[0] === "w9" && altRe.exec("zzz") === null;
            countedOk && lazyCounted[0] === "aab" && lazyCounted[1] === "a" && seqOk && altOk;
            "#
        ),
        Ok(crate::Value::boolean(true))
    );
}

#[test]
fn single_atom_capture_quantifiers_and_nested_optional_loops_stay_bounded() {
    // Items 5 & 6: RepeatCaptureAtom greedy/lazy correctness (including backtracking to 0
    // and preserving prior capture values) plus dead-register undo collapse on nested `{2}`.
    assert_eq!(
        crate::eval(
            r#"
            const g1 = /^(.)*x/.exec("abx");
            const g2 = /^(.)*b/.exec("ab");
            const g3 = /^(.)*a/.exec("a");
            const l1 = /^(.)*?b/.exec("aab");
            const l2 = /^(.)+?b/.exec("aab");
            const alt = /^(a|b|c)*x/.exec("abcbx");
            const altFail = /^(a|b)*c/.test("ababa");
            const nestOpt = new RegExp("(?:".repeat(16) + "a?" + "){2}".repeat(16));
            [
                g1[1],
                g2[1],
                g3[1] === undefined,
                l1[1],
                l2[1],
                alt[1],
                altFail,
                nestOpt.test("a"),
                nestOpt.test(""),
            ].join(":");
            "#
        ),
        Ok(crate::Value::string(
            "b:a:true:a:a:b:false:true:true".into()
        ))
    );
}

#[test]
fn single_char_alternation_with_universal_alternative_keeps_later_alternatives() {
    // A match-anything alternative must not end the coalescing scan early: a
    // later multi-character or empty alternative still forbids coalescing.
    assert_eq!(
        crate::eval(
            r#"
            const show = (m) => (m === null ? "null" : JSON.stringify(Array.from(m)));
            [
                show(/(?:[^]|ab)c/.exec("abc")),
                show(/(?:.|ab)c/s.exec("abc")),
                show(/(?:a|[\s\S]|bb)c/.exec("abbc")),
                show(/(?:[^]|)/.exec("")),
                show(/(?:[\w\W]|(a?)+?|.{2,4}b{2,}?){2,4}/.exec("")),
                show(/(?:x|[^]|y)z/.exec("qz")),
            ].join(" ");
            "#
        ),
        Ok(crate::Value::string(
            r#"["abc"] ["abc"] ["bbc"] [""] ["",""] ["qz"]"#.into()
        ))
    );
}
