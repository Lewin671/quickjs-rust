//! Compact, self-contained UCD 17.0.0 Unicode normalization (NFC, NFD, NFKC, NFKD).
//!
//! Tables in `norm_data.rs` are delta-varint encoded (~16.5 KiB total, zero
//! relocations) and decoded lazily into `OnceLock` caches on first non-ASCII
//! normalization call so ASCII inputs and startup pay zero allocation cost.

use std::cmp::Ordering;
use std::sync::OnceLock;

use crate::norm_data::{
    CANON_COUNT, CANON_DATA, CCC_DATA, CCC_RUN_COUNT, COMP_COUNT, COMPAT_COUNT, COMPAT_DATA,
};

const S_BASE: u32 = 0xAC00;
const L_BASE: u32 = 0x1100;
const V_BASE: u32 = 0x1161;
const T_BASE: u32 = 0x11A7;
const L_COUNT: u32 = 19;
const V_COUNT: u32 = 21;
const T_COUNT: u32 = 28;
const N_COUNT: u32 = V_COUNT * T_COUNT;
const S_COUNT: u32 = L_COUNT * N_COUNT;

#[derive(Clone, Copy)]
enum CanonDecomp {
    One(char),
    Two { a: char, b: char, composable: bool },
    Three(char, char, char),
}

struct CanonTables {
    entries: Box<[(u32, CanonDecomp)]>,
    comp: Box<[(u64, char)]>,
}

struct CompatTables {
    entries: Box<[(u32, u16, u8)]>,
    chars: Box<[char]>,
}

type CccRuns = Box<[(u32, u32, u8)]>;

static CCC_CACHE: OnceLock<CccRuns> = OnceLock::new();
static CANON_CACHE: OnceLock<CanonTables> = OnceLock::new();
static COMPAT_CACHE: OnceLock<CompatTables> = OnceLock::new();

/// Normalizes `input` to Unicode Normalization Form C (NFC).
pub fn nfc(input: &str) -> String {
    normalize_impl(input, false, true)
}

/// Normalizes `input` to Unicode Normalization Form D (NFD).
pub fn nfd(input: &str) -> String {
    normalize_impl(input, false, false)
}

/// Normalizes `input` to Unicode Normalization Form KC (NFKC).
pub fn nfkc(input: &str) -> String {
    normalize_impl(input, true, true)
}

/// Normalizes `input` to Unicode Normalization Form KD (NFKD).
pub fn nfkd(input: &str) -> String {
    normalize_impl(input, true, false)
}

fn normalize_impl(input: &str, compat: bool, compose: bool) -> String {
    if input.is_ascii() {
        return input.to_owned();
    }
    let ccc_runs = ccc_table();
    let canon = canon_tables();
    let compat_tbl = compat.then(compat_tables);

    let mut buf = Vec::with_capacity(input.len());
    for ch in input.chars() {
        decompose_char(ch, canon, compat_tbl, &mut buf);
    }
    canonical_order(&mut buf, ccc_runs);
    if compose {
        recompose_in_place(&mut buf, ccc_runs, &canon.comp);
    }
    buf.into_iter().collect()
}

fn decompose_char(
    ch: char,
    canon: &CanonTables,
    compat: Option<&CompatTables>,
    out: &mut Vec<char>,
) {
    let cp = ch as u32;
    if cp <= 0x7F {
        out.push(ch);
        return;
    }
    if (S_BASE..S_BASE + S_COUNT).contains(&cp) {
        let s = cp - S_BASE;
        let l = L_BASE + s / N_COUNT;
        let v = V_BASE + (s % N_COUNT) / T_COUNT;
        let t = s % T_COUNT;
        out.push(char::from_u32(l).expect("valid Hangul L"));
        out.push(char::from_u32(v).expect("valid Hangul V"));
        if t != 0 {
            out.push(char::from_u32(T_BASE + t).expect("valid Hangul T"));
        }
        return;
    }
    if let Some(tbl) = compat {
        if let Ok(idx) = tbl.entries.binary_search_by_key(&cp, |&(k, _, _)| k) {
            let (_, start, len) = tbl.entries[idx];
            let start = usize::from(start);
            out.extend_from_slice(&tbl.chars[start..start + usize::from(len)]);
            return;
        }
    }
    decompose_canon_rec(ch, canon, out);
}

fn decompose_canon_rec(ch: char, canon: &CanonTables, out: &mut Vec<char>) {
    let cp = ch as u32;
    if cp <= 0x7F {
        out.push(ch);
        return;
    }
    let Ok(idx) = canon.entries.binary_search_by_key(&cp, |&(k, _)| k) else {
        out.push(ch);
        return;
    };
    match canon.entries[idx].1 {
        CanonDecomp::One(c) => out.push(c),
        CanonDecomp::Two { a, b, composable } => {
            if composable {
                decompose_canon_rec(a, canon, out);
                decompose_canon_rec(b, canon, out);
            } else {
                out.push(a);
                out.push(b);
            }
        }
        CanonDecomp::Three(a, b, c) => {
            out.push(a);
            out.push(b);
            out.push(c);
        }
    }
}

fn canonical_order(buf: &mut [char], ccc_runs: &[(u32, u32, u8)]) {
    let mut i = 0;
    while i < buf.len() {
        if ccc(ccc_runs, buf[i]) == 0 {
            i += 1;
            continue;
        }
        let start = i;
        i += 1;
        while i < buf.len() && ccc(ccc_runs, buf[i]) != 0 {
            i += 1;
        }
        for j in (start + 1)..i {
            let ch = buf[j];
            let ch_ccc = ccc(ccc_runs, ch);
            let mut k = j;
            while k > start && ccc(ccc_runs, buf[k - 1]) > ch_ccc {
                buf[k] = buf[k - 1];
                k -= 1;
            }
            buf[k] = ch;
        }
    }
}

fn recompose_in_place(buf: &mut Vec<char>, ccc_runs: &[(u32, u32, u8)], comp: &[(u64, char)]) {
    let mut write = 0usize;
    let mut starter: Option<usize> = None;
    let mut last_ccc = 0u8;

    for read in 0..buf.len() {
        let ch = buf[read];
        let ch_ccc = ccc(ccc_runs, ch);
        if let Some(si) = starter {
            let unblocked = last_ccc == 0 || last_ccc < ch_ccc;
            if unblocked {
                if let Some(composed) = compose_pair(comp, buf[si], ch) {
                    buf[si] = composed;
                    continue;
                }
            }
        }
        if ch_ccc == 0 {
            starter = Some(write);
            last_ccc = 0;
        } else if starter.is_some() {
            last_ccc = ch_ccc;
        }
        buf[write] = ch;
        write += 1;
    }
    buf.truncate(write);
}

#[inline]
fn ccc(runs: &[(u32, u32, u8)], ch: char) -> u8 {
    let cp = ch as u32;
    if cp < 0x0300 {
        return 0;
    }
    runs.binary_search_by(|&(start, end, _)| {
        if cp < start {
            Ordering::Greater
        } else if cp > end {
            Ordering::Less
        } else {
            Ordering::Equal
        }
    })
    .map_or(0, |idx| runs[idx].2)
}

#[inline]
fn compose_pair(comp: &[(u64, char)], a: char, b: char) -> Option<char> {
    let ac = a as u32;
    let bc = b as u32;
    if bc <= 0x7F {
        return None;
    }
    if (L_BASE..L_BASE + L_COUNT).contains(&ac) && (V_BASE..V_BASE + V_COUNT).contains(&bc) {
        let l = ac - L_BASE;
        let v = bc - V_BASE;
        return char::from_u32(S_BASE + (l * V_COUNT + v) * T_COUNT);
    }
    if (S_BASE..S_BASE + S_COUNT).contains(&ac)
        && (ac - S_BASE) % T_COUNT == 0
        && (T_BASE + 1..T_BASE + T_COUNT).contains(&bc)
    {
        return char::from_u32(ac + (bc - T_BASE));
    }
    let key = (u64::from(ac) << 21) | u64::from(bc);
    comp.binary_search_by_key(&key, |&(k, _)| k)
        .ok()
        .map(|idx| comp[idx].1)
}

fn ccc_table() -> &'static [(u32, u32, u8)] {
    CCC_CACHE.get_or_init(|| {
        let mut runs = Vec::with_capacity(CCC_RUN_COUNT);
        let mut cur = 0usize;
        let mut prev = 0u32;
        while cur < CCC_DATA.len() {
            let tag = read_uvar(CCC_DATA, &mut cur);
            let start = prev + (tag >> 1);
            let end = if (tag & 1) != 0 {
                start + read_uvar(CCC_DATA, &mut cur) + 1
            } else {
                start
            };
            let class = CCC_DATA[cur];
            cur += 1;
            runs.push((start, end, class));
            prev = end + 1;
        }
        runs.into_boxed_slice()
    })
}

fn canon_tables() -> &'static CanonTables {
    CANON_CACHE.get_or_init(|| {
        let mut entries = Vec::with_capacity(CANON_COUNT);
        let mut comp = Vec::with_capacity(COMP_COUNT);
        let mut cur = 0usize;
        let mut prev_cp = 0u32;
        let mut prev_c0 = 0i32;
        let mut prev_c1 = 0x0300i32;

        while cur < CANON_DATA.len() {
            let hdr = read_uvar(CANON_DATA, &mut cur);
            let cp = prev_cp + (hdr >> 2);
            let tag = hdr & 3;
            prev_c0 += read_svar(CANON_DATA, &mut cur);
            let c0 = char::from_u32(prev_c0 as u32).expect("valid UCD scalar");
            let decomp = match tag {
                0 => CanonDecomp::One(c0),
                1 | 3 => {
                    prev_c1 += read_svar(CANON_DATA, &mut cur);
                    let c1 = char::from_u32(prev_c1 as u32).expect("valid UCD scalar");
                    let composable = tag == 3;
                    if composable {
                        let key = (u64::from(c0 as u32) << 21) | u64::from(c1 as u32);
                        comp.push((key, char::from_u32(cp).expect("valid UCD scalar")));
                    }
                    CanonDecomp::Two {
                        a: c0,
                        b: c1,
                        composable,
                    }
                }
                2 => {
                    prev_c1 += read_svar(CANON_DATA, &mut cur);
                    let c1 = char::from_u32(prev_c1 as u32).expect("valid UCD scalar");
                    prev_c1 += read_svar(CANON_DATA, &mut cur);
                    let c2 = char::from_u32(prev_c1 as u32).expect("valid UCD scalar");
                    CanonDecomp::Three(c0, c1, c2)
                }
                _ => unreachable!(),
            };
            entries.push((cp, decomp));
            prev_cp = cp + 1;
        }
        shell_sort_comp(&mut comp);
        CanonTables {
            entries: entries.into_boxed_slice(),
            comp: comp.into_boxed_slice(),
        }
    })
}

fn compat_tables() -> &'static CompatTables {
    COMPAT_CACHE.get_or_init(|| {
        let mut entries = Vec::with_capacity(COMPAT_COUNT);
        let mut chars = Vec::new();
        let mut cur = 0usize;
        let mut prev_cp = 0u32;
        let mut prev_c = 0i32;

        while cur < COMPAT_DATA.len() {
            let hdr = read_uvar(COMPAT_DATA, &mut cur);
            let cp = prev_cp + (hdr >> 2);
            let tag = hdr & 3;
            if tag == 3 {
                let count = read_uvar(COMPAT_DATA, &mut cur) + 3;
                prev_c += read_svar(COMPAT_DATA, &mut cur);
                let base = prev_c as u32;
                for k in 0..count {
                    let start = chars.len() as u16;
                    chars.push(char::from_u32(base + k).expect("valid UCD scalar"));
                    entries.push((cp + k, start, 1));
                }
                prev_c = (base + count - 1) as i32;
                prev_cp = cp + count;
            } else {
                let len = match tag {
                    0 => 1usize,
                    1 => 2usize,
                    2 => read_uvar(COMPAT_DATA, &mut cur) as usize + 3,
                    _ => unreachable!(),
                };
                let start = chars.len() as u16;
                for _ in 0..len {
                    prev_c += read_svar(COMPAT_DATA, &mut cur);
                    chars.push(char::from_u32(prev_c as u32).expect("valid UCD scalar"));
                }
                entries.push((cp, start, len as u8));
                prev_cp = cp + 1;
            }
        }
        CompatTables {
            entries: entries.into_boxed_slice(),
            chars: chars.into_boxed_slice(),
        }
    })
}

/// Tiny gap sort for the 961-entry composition table, avoiding a `core::slice::sort`
/// monomorphization in release `.text`.
fn shell_sort_comp(items: &mut [(u64, char)]) {
    let mut gap = items.len() / 2;
    while gap > 0 {
        for i in gap..items.len() {
            let val = items[i];
            let mut j = i;
            while j >= gap && items[j - gap].0 > val.0 {
                items[j] = items[j - gap];
                j -= gap;
            }
            items[j] = val;
        }
        gap /= 2;
    }
}

fn read_uvar(bytes: &[u8], cursor: &mut usize) -> u32 {
    let mut value = 0u32;
    let mut shift = 0u32;
    loop {
        let byte = bytes[*cursor];
        *cursor += 1;
        value |= u32::from(byte & 0x7F) << shift;
        if (byte & 0x80) == 0 {
            return value;
        }
        shift += 7;
    }
}

fn read_svar(bytes: &[u8], cursor: &mut usize) -> i32 {
    let u = read_uvar(bytes, cursor);
    ((u >> 1) as i32) ^ -((u & 1) as i32)
}
