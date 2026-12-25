//! Compact UCD 17.0.0 property lookup, decoding, set algebra, and caching.
//!
//! Range streams in `data::RANGE_DATA` are delta-varint encoded with
//! alternating-singleton RLE. Properties are materialized on first query into
//! `CACHE` so steady-state matching runs direct binary search on flat
//! `&'static [(u32, u32)]` slices with zero startup allocation.

use std::cmp::Ordering;
use std::sync::OnceLock;

use crate::case_fold::normalize_ranges;
use crate::data::{
    BIN_BASE, BIN_ID_CONTINUE, BIN_ID_START, BIN_NAMES, GC_CN, GC_CO, GC_CS, GC_NAMES, NAME_BYTES,
    NUM_PROPS, OP_COMPLEMENT, OP_COMPLEMENT_UNION, OP_RAW, OP_UNION, OP_UNION_XOR, OP_XOR,
    RANGE_DATA, RANGE_OFFSETS, RECIPE_ARGS, RECIPE_BASE, RECIPES, SCRIPT_BASE, SCRIPT_COMMON,
    SCRIPT_NAMES, SCRIPT_STREAM_BASE, SCRIPT_UNKNOWN_ID, SCX_BASE, SCX_BASE_SCRIPT, SCX_PROP_ID,
    SCX_STREAM_BASE,
};

pub(crate) const ID_START_PROP: usize = BIN_ID_START;
pub(crate) const ID_CONTINUE_PROP: usize = BIN_ID_CONTINUE;
pub(crate) const GC_CN_PROP: usize = GC_CN;
pub(crate) const GC_CO_PROP: usize = GC_CO;
pub(crate) const SCRIPT_UNKNOWN: u8 = SCRIPT_UNKNOWN_ID;

type RangeBox = Box<[(u32, u32)]>;

// Allocate the per-property OnceLock table lazily so `Once`'s non-zero
// `INCOMPLETE` sentinel does not bloat `.data` on disk (saving ~8.7 KiB).
static CACHE: OnceLock<Box<[OnceLock<RangeBox>]>> = OnceLock::new();

fn cache() -> &'static [OnceLock<RangeBox>] {
    CACHE.get_or_init(|| {
        (0..NUM_PROPS)
            .map(|_| OnceLock::new())
            .collect::<Vec<_>>()
            .into_boxed_slice()
    })
}

pub(crate) fn lookup_binary(name: &str) -> Option<&'static [(u32, u32)]> {
    let idx = lookup_name(BIN_NAMES, name)?;
    Some(prop_ranges(BIN_BASE + usize::from(idx)))
}

pub(crate) fn lookup_gc(name: &str) -> Option<&'static [(u32, u32)]> {
    let idx = lookup_name(GC_NAMES, name)?;
    Some(prop_ranges(usize::from(idx)))
}

pub(crate) fn lookup_script_id(name: &str) -> Option<u8> {
    lookup_name(SCRIPT_NAMES, name)
}

pub(crate) fn script_ranges_by_id(script_idx: u8) -> &'static [(u32, u32)] {
    prop_ranges(SCRIPT_BASE + usize::from(script_idx))
}

pub(crate) fn script_ext_ranges_by_id(script_idx: u8) -> &'static [(u32, u32)] {
    prop_ranges(usize::from(SCX_PROP_ID[usize::from(script_idx)]))
}

pub(crate) fn prop_ranges(id: usize) -> &'static [(u32, u32)] {
    cache()[id].get_or_init(|| build_prop(id).into_boxed_slice())
}

fn lookup_name(table: &[(u16, u8, u8)], query: &str) -> Option<u8> {
    let query = query.as_bytes();
    let idx = table
        .binary_search_by(|&(off, len, _)| {
            let start = usize::from(off);
            let end = start + usize::from(len);
            NAME_BYTES[start..end].cmp(query)
        })
        .ok()?;
    Some(table[idx].2)
}

fn prop_vec(id: usize) -> Vec<(u32, u32)> {
    if let Some(cached) = CACHE.get().and_then(|c| c[id].get()) {
        return cached.to_vec();
    }
    build_prop(id)
}

fn extend_prop(id: usize, out: &mut Vec<(u32, u32)>) {
    if let Some(cached) = CACHE.get().and_then(|c| c[id].get()) {
        out.extend_from_slice(cached);
    } else {
        out.extend(build_prop(id));
    }
}

fn union_args(arg_ids: &[u16]) -> Vec<(u32, u32)> {
    let mut all = Vec::new();
    for &dep in arg_ids {
        extend_prop(usize::from(dep), &mut all);
    }
    normalize_ranges(all)
}

fn build_prop(id: usize) -> Vec<(u32, u32)> {
    if id < GC_CN {
        decode_stream(id)
    } else if id == GC_CN {
        let mut all = Vec::new();
        for i in 0..GC_CN {
            decode_stream_into(i, &mut all);
        }
        invert_ranges(&normalize_ranges(all))
    } else if id < SCRIPT_BASE {
        let (op, a, b) = RECIPES[id - RECIPE_BASE];
        let a = usize::from(a);
        let b = usize::from(b);
        match op {
            OP_RAW => decode_stream(a),
            OP_UNION => union_args(&RECIPE_ARGS[a..a + b]),
            OP_COMPLEMENT => invert_ranges(&prop_vec(a)),
            OP_COMPLEMENT_UNION => invert_ranges(&union_args(&RECIPE_ARGS[a..a + b])),
            OP_XOR => xor_ranges(&prop_vec(a), &decode_stream(b)),
            OP_UNION_XOR => {
                let count = usize::from(RECIPE_ARGS[a]);
                let base = union_args(&RECIPE_ARGS[a + 1..a + 1 + count]);
                xor_ranges(&base, &decode_stream(b))
            }
            _ => unreachable!("invalid property recipe op"),
        }
    } else if id < SCRIPT_COMMON {
        decode_stream(SCRIPT_STREAM_BASE + (id - SCRIPT_BASE))
    } else if id == SCRIPT_COMMON {
        let mut all = Vec::new();
        for i in 0..(SCRIPT_COMMON - SCRIPT_BASE) {
            decode_stream_into(SCRIPT_STREAM_BASE + i, &mut all);
        }
        extend_prop(GC_CN, &mut all);
        extend_prop(GC_CO, &mut all);
        extend_prop(GC_CS, &mut all);
        invert_ranges(&normalize_ranges(all))
    } else {
        let scx_idx = id - SCX_BASE;
        let sc_id = SCRIPT_BASE + usize::from(SCX_BASE_SCRIPT[scx_idx]);
        xor_ranges(&prop_vec(sc_id), &decode_stream(SCX_STREAM_BASE + scx_idx))
    }
}

fn decode_stream(stream_idx: usize) -> Vec<(u32, u32)> {
    let mut out = Vec::new();
    decode_stream_into(stream_idx, &mut out);
    out
}

fn decode_stream_into(stream_idx: usize, out: &mut Vec<(u32, u32)>) {
    let start = usize::from(RANGE_OFFSETS[stream_idx]);
    let end = usize::from(RANGE_OFFSETS[stream_idx + 1]);
    let bytes = &RANGE_DATA[start..end];
    let mut cursor = 0usize;
    let mut prev = 0u32;
    let mut first = true;

    while cursor < bytes.len() {
        if !first && bytes[cursor] == 0 {
            cursor += 1;
            let run = read_varint(bytes, &mut cursor) + 3;
            for _ in 0..run {
                let cp = prev + 1;
                out.push((cp, cp));
                prev = cp + 1;
            }
            continue;
        }
        let raw = read_varint(bytes, &mut cursor);
        let (tag, s) = if first {
            first = false;
            (raw, raw >> 1)
        } else {
            let tag = raw - 1;
            let gap = (tag >> 1) + 1;
            (tag, prev + gap)
        };
        let e = if (tag & 1) != 0 {
            s + read_varint(bytes, &mut cursor) + 1
        } else {
            s
        };
        out.push((s, e));
        prev = e + 1;
    }
}

fn read_varint(bytes: &[u8], cursor: &mut usize) -> u32 {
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

/// Computes the symmetric difference of two sorted, disjoint, non-adjacent
/// inclusive range slices via a linear merge of half-open boundary points.
fn xor_ranges(a: &[(u32, u32)], b: &[(u32, u32)]) -> Vec<(u32, u32)> {
    let next_pt = |ranges: &[(u32, u32)], idx: usize| -> Option<u32> {
        let &(start, end) = ranges.get(idx >> 1)?;
        Some(if (idx & 1) == 0 { start } else { end + 1 })
    };
    let mut ia = 0usize;
    let mut ib = 0usize;
    let mut out = Vec::new();
    let mut open: Option<u32> = None;

    loop {
        let pt = match (next_pt(a, ia), next_pt(b, ib)) {
            (Some(pa), Some(pb)) => match pa.cmp(&pb) {
                Ordering::Less => {
                    ia += 1;
                    pa
                }
                Ordering::Greater => {
                    ib += 1;
                    pb
                }
                Ordering::Equal => {
                    ia += 1;
                    ib += 1;
                    continue;
                }
            },
            (Some(pa), None) => {
                ia += 1;
                pa
            }
            (None, Some(pb)) => {
                ib += 1;
                pb
            }
            (None, None) => break,
        };
        if let Some(start) = open.take() {
            out.push((start, pt - 1));
        } else {
            open = Some(pt);
        }
    }
    debug_assert!(open.is_none());
    out
}

fn invert_ranges(ranges: &[(u32, u32)]) -> Vec<(u32, u32)> {
    xor_ranges(&[(0, 0x10_FFFF)], ranges)
}
