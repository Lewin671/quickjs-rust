//! ECMAScript RegExp `Canonicalize` (ES2025 22.2.2.8.2) and compile-time
//! character-class case-folding closure.

use std::collections::HashMap;
use std::sync::OnceLock;

/// Canonicalizes a code unit (`unicode == false`) or code point (`unicode == true`)
/// for case-insensitive (`i`) ECMAScript RegExp matching.
#[inline]
pub fn regexp_canonicalize(cp: u32, unicode: bool) -> u32 {
    if cp < 128 {
        if unicode {
            if (0x41..=0x5A).contains(&cp) {
                return cp + 32;
            }
        } else if (0x61..=0x7A).contains(&cp) {
            return cp - 32;
        }
        return cp;
    }
    regexp_canonicalize_non_ascii(cp, unicode)
}

#[inline(never)]
fn regexp_canonicalize_non_ascii(cp: u32, unicode: bool) -> u32 {
    if !unicode {
        if cp > 0xFFFF {
            return cp;
        }
        let Some(ch) = char::from_u32(cp) else {
            return cp;
        };
        let mut upper = ch.to_uppercase();
        if let (Some(first), None) = (upper.next(), upper.next()) {
            let u = first as u32;
            if (128..=0xFFFF).contains(&u) {
                return u;
            }
        }
        return cp;
    }

    let Some(ch) = char::from_u32(cp) else {
        return cp;
    };
    let mut lower = ch.to_lowercase();
    let base = match (lower.next(), lower.next()) {
        (Some(first), None) => first as u32,
        _ => cp,
    };
    // Simple Case Folding (C + S) equivalences not unified by single-char
    // `char::to_lowercase()` alone.
    match base {
        0x00B5 => 0x03BC,          // MICRO SIGN -> GREEK SMALL LETTER MU
        0x017F => 0x0073,          // LATIN SMALL LETTER LONG S -> 's'
        0x0345 | 0x1FBE => 0x03B9, // COMBINING GREEK YPOGEGRAMMENI / PROSGEGRAMMENI -> iota
        0x03C2 => 0x03C3,          // GREEK SMALL LETTER FINAL SIGMA -> sigma
        0x03D0 => 0x03B2,          // GREEK BETA SYMBOL -> beta
        0x03D1 => 0x03B8,          // GREEK THETA SYMBOL -> theta
        0x03D5 => 0x03C6,          // GREEK PHI SYMBOL -> phi
        0x03D6 => 0x03C0,          // GREEK PI SYMBOL -> pi
        0x03F0 => 0x03BA,          // GREEK KAPPA SYMBOL -> kappa
        0x03F1 => 0x03C1,          // GREEK RHO SYMBOL -> rho
        0x03F5 => 0x03B5,          // GREEK LUNATE EPSILON SYMBOL -> epsilon
        0x1C80 => 0x0432,          // CYRILLIC SMALL LETTER ROUNDED VE
        0x1C81 => 0x0434,          // CYRILLIC SMALL LETTER LONG-LEGGED DE
        0x1C82 => 0x043E,          // CYRILLIC SMALL LETTER NARROW O
        0x1C83 => 0x0441,          // CYRILLIC SMALL LETTER WIDE ES
        0x1C84 | 0x1C85 => 0x0442, // CYRILLIC SMALL LETTER TALL/THREE-LEGGED TE
        0x1C86 => 0x044A,          // CYRILLIC SMALL LETTER TALL HARD SIGN
        0x1C87 => 0x0463,          // CYRILLIC SMALL LETTER TALL YAT
        0x1C88 => 0xA64B,          // CYRILLIC SMALL LETTER UNBLENDED UK
        0x1E9B => 0x1E61,          // LATIN SMALL LETTER LONG S WITH DOT ABOVE
        0x1FD3 => 0x0390,          // GREEK SMALL LETTER IOTA WITH DIALYTIKA AND OXIA
        0x1FE3 => 0x03B0,          // GREEK SMALL LETTER UPSILON WITH DIALYTIKA AND OXIA
        0xFB05 => 0xFB06,          // LATIN SMALL LIGATURE LONG S T -> ST
        other => other,
    }
}

/// Precomputed sorted `(member_cp, canonical_cp)` pairs and reverse equivalence
/// buckets for every code point participating in a non-trivial equivalence class.
struct FoldEquivalenceIndex {
    /// Sorted by `member_cp`; every entry is `(member_cp, bucket_index)`.
    members: Vec<(u32, u32)>,
    /// Each bucket holds all code points sharing one canonical value (len >= 2).
    buckets: Vec<Vec<u32>>,
}

impl FoldEquivalenceIndex {
    fn build(unicode: bool) -> Self {
        let max_cp = if unicode { 0x10_FFFF } else { 0xFFFF };
        let mut by_canon: HashMap<u32, Vec<u32>> = HashMap::new();
        for cp in 0..=max_cp {
            if (0xD800..=0xDFFF).contains(&cp) {
                continue;
            }
            let canon = regexp_canonicalize(cp, unicode);
            if canon != cp {
                by_canon
                    .entry(canon)
                    .or_insert_with(|| vec![canon])
                    .push(cp);
            }
        }
        let mut buckets = Vec::with_capacity(by_canon.len());
        let mut members = Vec::new();
        for mut group in by_canon.into_values() {
            for i in 1..group.len() {
                let mut j = i;
                while j > 0 && group[j] < group[j - 1] {
                    group.swap(j, j - 1);
                    j -= 1;
                }
            }
            group.dedup();
            if group.len() < 2 {
                continue;
            }
            let bucket_id = buckets.len() as u32;
            for &cp in &group {
                members.push((cp, bucket_id));
            }
            buckets.push(group);
        }
        sort_u32_pairs(&mut members);
        Self { members, buckets }
    }
}

fn sort_u32_pairs(slice: &mut [(u32, u32)]) {
    fn sift_down(slice: &mut [(u32, u32)], mut root: usize, end: usize) {
        loop {
            let mut child = root * 2 + 1;
            if child >= end {
                break;
            }
            if child + 1 < end && slice[child] < slice[child + 1] {
                child += 1;
            }
            if slice[root] >= slice[child] {
                break;
            }
            slice.swap(root, child);
            root = child;
        }
    }
    let len = slice.len();
    if len <= 1 {
        return;
    }
    for start in (0..len / 2).rev() {
        sift_down(slice, start, len);
    }
    for end in (1..len).rev() {
        slice.swap(0, end);
        sift_down(slice, 0, end);
    }
}

fn equivalence_index(unicode: bool) -> &'static FoldEquivalenceIndex {
    static UNICODE_INDEX: OnceLock<FoldEquivalenceIndex> = OnceLock::new();
    static LEGACY_INDEX: OnceLock<FoldEquivalenceIndex> = OnceLock::new();
    if unicode {
        UNICODE_INDEX.get_or_init(|| FoldEquivalenceIndex::build(true))
    } else {
        LEGACY_INDEX.get_or_init(|| FoldEquivalenceIndex::build(false))
    }
}

/// Closes a sorted or unsorted slice of inclusive `(start, end)` ranges under
/// ECMAScript `Canonicalize(ch, unicode)` and returns normalized, sorted,
/// disjoint inclusive ranges.
pub fn regexp_case_fold_closure(ranges: &[(u32, u32)], unicode: bool) -> Vec<(u32, u32)> {
    let mut out: Vec<(u32, u32)> = ranges.to_vec();
    let idx = equivalence_index(unicode);
    for &(start, end) in ranges {
        if start > end {
            continue;
        }
        // Binary-search the first member >= start, then scan while <= end.
        let pos = idx.members.partition_point(|&(cp, _)| cp < start);
        for &(cp, bucket_id) in &idx.members[pos..] {
            if cp > end {
                break;
            }
            for &equiv in &idx.buckets[bucket_id as usize] {
                out.push((equiv, equiv));
            }
        }
    }
    normalize_ranges(out)
}

/// Sorts and merges overlapping or adjacent inclusive `(start, end)` ranges.
pub fn normalize_ranges(mut ranges: Vec<(u32, u32)>) -> Vec<(u32, u32)> {
    ranges.retain(|&(s, e)| s <= e);
    if ranges.len() <= 1 {
        return ranges;
    }
    sort_u32_pairs(&mut ranges);
    let mut merged: Vec<(u32, u32)> = Vec::with_capacity(ranges.len());
    let mut current = ranges[0];
    for &(start, end) in &ranges[1..] {
        if start <= current.1.saturating_add(1) {
            if end > current.1 {
                current.1 = end;
            }
        } else {
            merged.push(current);
            current = (start, end);
        }
    }
    merged.push(current);
    merged
}
