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
                .map(|v| match v {
                    Value::String(s) => s.clone(),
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
