//! Differential unit oracles for Latin1/Wide code-unit search and split.

use super::*;

#[test]
fn search_bounds_include_interior_pair_positions() {
    let low = JsString::from_code_unit(0xDE00);
    let high = JsString::from_code_unit(0xD83D);
    let hay = JsString::from("😀x😀");
    let short = JsString::from("😀x");
    let pair = JsString::from("😀");
    let empty = JsString::default();
    let x = JsString::from("x");
    let x_pair = JsString::from("x😀");
    assert_eq!(find(&hay, &low, 0), Some(1));
    assert_eq!(find(&hay, &low, 2), Some(4));
    assert_eq!(rfind(&hay, &high, 2), Some(0));
    assert_eq!(rfind(&hay, &low, 4), Some(4));
    assert!(starts_with(&short, &low, 1));
    assert!(ends_with(&short, &high, 1));
    assert_eq!(find(&pair, &empty, 2), Some(2));
    assert_eq!(find(&pair, &empty, 3), None);
    assert_eq!(find(&hay, &pair, 1), Some(3));
    assert_eq!(find(&hay, &x, 1), Some(2));
    assert_eq!(rfind(&hay, &pair, 1), Some(0));
    assert_eq!(rfind(&hay, &x, 1), None);
    assert_eq!(rfind(&hay, &x_pair, 2), Some(2));
}

#[test]
fn canonical_search_agrees_with_unit_oracle() {
    let mut needles = vec![
        JsString::from("a"),
        JsString::from("é"),
        JsString::from("😀"),
        JsString::from("\u{F0000}"),
        JsString::from("\u{F07FF}"),
        JsString::default(),
        JsString::from_code_unit(0xD83D),
        JsString::from_code_unit(0xDE00),
    ];
    needles.shrink_to_fit();
    for left in &needles {
        for right in &needles {
            let mut input = left.clone();
            input.append_in_place(right);
            let units = input.to_code_units();
            for needle in &needles {
                let search = needle.to_code_units();
                for bound in 0..=units.len() + 1 {
                    let same_at = |p: usize| units.get(p..p + search.len()) == Some(&search);
                    let forward = (bound..=units.len()).find(|&p| same_at(p));
                    let reverse = (0..=bound.min(units.len())).rev().find(|&p| same_at(p));
                    assert_eq!(
                        find(&input, needle, bound),
                        forward,
                        "{input:?} {needle:?} {bound}"
                    );
                    assert_eq!(
                        rfind(&input, needle, bound),
                        reverse,
                        "{input:?} {needle:?} {bound}"
                    );
                }
            }
        }
    }
}

#[test]
fn real_private_use_scalars_and_lone_halves_stay_distinct() {
    for scalar in 0xF0000..=0xF07FF {
        let pattern = JsString::from_code_point(scalar);
        let units = pattern.to_code_units();
        let mut builder = JsStringBuilder::with_capacity(12);
        builder.push_str("😀");
        builder.push_js_string(&pattern);
        builder.push_str("é");
        builder.push_js_string(&pattern);
        builder.push_str("😀");
        let input = builder.finish();
        assert_eq!(find(&input, &pattern, 0), Some(2));
        assert_eq!(rfind(&input, &pattern, usize::MAX), Some(5));
        for (offset, unit) in units.iter().enumerate() {
            assert_eq!(
                find(&input, &JsString::from_code_unit(*unit), 2),
                Some(2 + offset)
            );
        }
        assert_eq!(find(&pattern, &JsString::from("😀"), 0), None);
    }
}

#[test]
fn repeated_matches_advance_unit_offsets_and_split_boundaries() {
    for needle in [
        JsString::from("é"),
        JsString::from_code_unit(0xDE00),
        JsString::from_units(&[0xDB80, 0xDC00]),
    ] {
        let mut input = JsString::from("😀");
        input.append_in_place(&needle);
        input.append_in_place(&JsString::from("😀"));
        input.append_in_place(&needle);
        let units = input.to_code_units();
        let pattern = needle.to_code_units();
        let mut expected = Vec::new();
        let mut start = 0;
        while start + pattern.len() <= units.len() {
            if units[start..start + pattern.len()] == pattern {
                expected.push(start);
                start += pattern.len();
            } else {
                start += 1;
            }
        }
        let matches = match_positions(&input, &needle, false);
        assert_eq!(
            matches.iter().map(|m| m.start).collect::<Vec<_>>(),
            expected
        );
        assert_eq!(match_positions(&input, &needle, true).len(), 1);
        let mut parts = Vec::new();
        let mut previous = 0;
        for position in expected {
            parts.push(JsString::from_units(&units[previous..position]));
            previous = position + pattern.len();
        }
        parts.push(JsString::from_units(&units[previous..]));
        for limit in 0..=parts.len() + 1 {
            let split = split_code_units(&input, &needle, limit);
            let actual: Vec<_> = split
                .iter()
                .map(|v| match v.view() {
                    crate::ValueView::String(s) => s.clone(),
                    _ => unreachable!(),
                })
                .collect();
            assert_eq!(
                actual,
                parts.iter().take(limit).cloned().collect::<Vec<_>>()
            );
        }
    }
}

#[test]
fn latin1_search_avoids_ascii_scans_and_handles_non_ascii_and_periodic_needles() {
    // Non-ASCII Latin-1 (0x80..=0xFF) multi-byte needles for find, rfind, split, match_positions.
    let hay = JsString::from_latin1(b"caf\xe9\xfffoo\xe9\xffbar\xe9\xff".to_vec());
    let needle2 = JsString::from_latin1(b"\xe9\xff".to_vec());
    let needle3 = JsString::from_latin1(b"\xe9\xffb".to_vec());
    let needle4 = JsString::from_latin1(b"foo\xe9".to_vec());
    assert_eq!(find(&hay, &needle2, 0), Some(3));
    assert_eq!(find(&hay, &needle2, 4), Some(8));
    assert_eq!(find(&hay, &needle2, 9), Some(13));
    assert_eq!(find(&hay, &needle2, 14), None);
    assert_eq!(rfind(&hay, &needle2, usize::MAX), Some(13));
    assert_eq!(rfind(&hay, &needle2, 12), Some(8));
    assert_eq!(rfind(&hay, &needle2, 7), Some(3));
    assert_eq!(rfind(&hay, &needle2, 2), None);
    assert_eq!(find(&hay, &needle3, 0), Some(8));
    assert_eq!(rfind(&hay, &needle3, usize::MAX), Some(8));
    assert_eq!(find(&hay, &needle4, 0), Some(5));
    assert_eq!(rfind(&hay, &needle4, usize::MAX), Some(5));
    assert_eq!(hay.ascii_scan_count(), 0);
    assert_eq!(needle2.ascii_scan_count(), 0);

    let split = split_code_units(&hay, &needle2, usize::MAX);
    let split_strs: Vec<JsString> = split
        .into_iter()
        .map(|v| match v.into_owned() {
            crate::ValueOwned::String(s) => s,
            _ => unreachable!(),
        })
        .collect();
    assert_eq!(
        split_strs,
        vec![
            JsString::from("caf"),
            JsString::from("foo"),
            JsString::from("bar"),
            JsString::default(),
        ]
    );
    let matches = match_positions(&hay, &needle2, false);
    assert_eq!(
        matches.iter().map(|m| (m.start, m.end)).collect::<Vec<_>>(),
        vec![(3, 5), (8, 10), (13, 15)]
    );
    assert_eq!(hay.ascii_scan_count(), 0);

    // Periodic adversarial inputs trigger the linear KMP fallback in both directions.
    let mut big = vec![b'a'; 20_000];
    big.push(b'b');
    big.extend(std::iter::repeat_n(b'a', 20_000));
    let big_str = JsString::from_latin1(big);
    let mut fwd_needle = vec![b'a'; 400];
    fwd_needle.push(b'b');
    fwd_needle.push(b'a');
    let fwd_str = JsString::from_latin1(fwd_needle);
    assert_eq!(find(&big_str, &fwd_str, 0), Some(19_600));
    assert_eq!(rfind(&big_str, &fwd_str, usize::MAX), Some(19_600));
    let mut miss_needle = vec![b'a'; 400];
    miss_needle.push(b'c');
    miss_needle.push(b'a');
    let miss_str = JsString::from_latin1(miss_needle);
    assert_eq!(find(&big_str, &miss_str, 0), None);
    assert_eq!(rfind(&big_str, &miss_str, usize::MAX), None);
    assert_eq!(big_str.ascii_scan_count(), 0);

    // Repeated searches over one periodic haystack (split, replaceAll) hit the
    // KMP fallback on every call and still find every match.
    let mut periodic_needle = vec![b'a'; 149];
    periodic_needle.push(b'b');
    periodic_needle.extend(std::iter::repeat_n(b'a', 150));
    let mut periodic = Vec::new();
    for _ in 0..40 {
        periodic.extend_from_slice(&periodic_needle);
        periodic.extend(std::iter::repeat_n(b'a', 50));
    }
    let periodic_str = JsString::from_latin1(periodic.clone());
    let periodic_needle_str = JsString::from_latin1(periodic_needle.clone());
    let expected: Vec<usize> = (0..=periodic.len() - periodic_needle.len())
        .filter(|&i| periodic[i..].starts_with(&periodic_needle))
        .fold(Vec::new(), |mut acc, i| {
            if acc
                .last()
                .is_none_or(|&prev| i >= prev + periodic_needle.len())
            {
                acc.push(i);
            }
            acc
        });
    let found = match_positions(&periodic_str, &periodic_needle_str, false);
    assert_eq!(found.iter().map(|m| m.start).collect::<Vec<_>>(), expected);
    assert_eq!(
        split_code_units(&periodic_str, &periodic_needle_str, usize::MAX).len(),
        expected.len() + 1
    );
}
