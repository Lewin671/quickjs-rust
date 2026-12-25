//! Compiled RegExp bytecode format, pre-compiled character classes, and
//! unanchored search hints.
//!
//! All instructions are stored in a flat `Box<[u8]>` stream executed by the
//! iterative backtracking VM in `vm.rs`. Character classes compile once into an
//! ASCII `u128` bitmap plus a normalized non-ASCII range/property matcher,
//! pre-closed under ECMAScript `Canonicalize` when `/i` is set.

use crate::JsString;
use qjs_unicode::{PropertySet, normalize_ranges, regexp_case_fold_closure};

/// Compile-time RegExp matching flags (excludes runtime-only `g`, `y`, `d`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub(crate) struct RegExpFlags(u8);

impl RegExpFlags {
    pub(crate) const IGNORE_CASE: u8 = 1 << 0;
    pub(crate) const MULTILINE: u8 = 1 << 1;
    pub(crate) const DOT_ALL: u8 = 1 << 2;
    pub(crate) const UNICODE: u8 = 1 << 3;
    pub(crate) const UNICODE_SETS: u8 = 1 << 4;

    #[inline]
    pub(crate) const fn new(
        ignore_case: bool,
        multiline: bool,
        dot_all: bool,
        unicode: bool,
        unicode_sets: bool,
    ) -> Self {
        let mut bits = 0u8;
        if ignore_case {
            bits |= Self::IGNORE_CASE;
        }
        if multiline {
            bits |= Self::MULTILINE;
        }
        if dot_all {
            bits |= Self::DOT_ALL;
        }
        if unicode {
            bits |= Self::UNICODE;
        }
        if unicode_sets {
            bits |= Self::UNICODE_SETS;
        }
        Self(bits)
    }

    #[inline]
    pub(crate) const fn ignore_case(self) -> bool {
        (self.0 & Self::IGNORE_CASE) != 0
    }

    #[inline]
    pub(crate) const fn multiline(self) -> bool {
        (self.0 & Self::MULTILINE) != 0
    }

    #[inline]
    pub(crate) const fn dot_all(self) -> bool {
        (self.0 & Self::DOT_ALL) != 0
    }

    /// True when either `u` (`unicode`) or `v` (`unicodeSets`) mode is active.
    #[inline]
    pub(crate) const fn unicode_mode(self) -> bool {
        (self.0 & (Self::UNICODE | Self::UNICODE_SETS)) != 0
    }

    #[inline]
    pub(crate) const fn unicode_sets(self) -> bool {
        (self.0 & Self::UNICODE_SETS) != 0
    }

    /// Dense index in `0..24` for `ProgramCache` partitioning.
    /// `u` and `v` are mutually exclusive in valid RegExp flags.
    #[inline]
    pub(crate) const fn table_index(self) -> usize {
        let low = (self.0 & 0x07) as usize; // i | m<<1 | s<<2
        let mode = if self.unicode_sets() {
            2
        } else if (self.0 & Self::UNICODE) != 0 {
            1
        } else {
            0
        };
        mode * 8 + low
    }
}

/// Non-ASCII membership representation for a `CompiledClass`.
#[derive(Clone)]
pub(crate) enum NonAsciiSet {
    /// No code point `>= 128` matches.
    Empty,
    /// Every code point `>= 128` matches (e.g. `[^"\\\n\r]`, `\D`).
    All,
    /// Sorted, disjoint, inclusive `(start, end)` ranges for code points `>= 128`.
    Ranges(Box<[(u32, u32)]>),
    /// Direct static Unicode property table (only used when no extra case-folding
    /// or union with other atoms is needed).
    Property { set: PropertySet, negated: bool },
}

impl NonAsciiSet {
    #[inline]
    pub(crate) fn contains(&self, cp: u32) -> bool {
        debug_assert!(cp >= 128);
        match self {
            Self::Empty => false,
            Self::All => true,
            Self::Ranges(ranges) => ranges_contain(ranges, cp),
            Self::Property { set, negated } => set.contains(cp) != *negated,
        }
    }
}

/// Pre-compiled character class. All ASCII membership (`0..128`) is answered in
/// two instructions from `ascii_mask`; non-ASCII membership uses `non_ascii`.
/// Both parts are already case-folded when the pattern has `/i`.
#[derive(Clone)]
pub(crate) struct CompiledClass {
    pub(crate) ascii_mask: u128,
    pub(crate) non_ascii: NonAsciiSet,
}

impl CompiledClass {
    #[inline]
    pub(crate) fn matches(&self, cp: u32) -> bool {
        if cp < 128 {
            ((self.ascii_mask >> cp) & 1) != 0
        } else {
            self.non_ascii.contains(cp)
        }
    }

    #[inline]
    pub(crate) fn is_universal(&self) -> bool {
        self.ascii_mask == u128::MAX && matches!(self.non_ascii, NonAsciiSet::All)
    }

    /// Builds a `CompiledClass` from arbitrary inclusive ranges, optionally
    /// closing under `Canonicalize` (when `ignore_case`) and inverting (`[^...]`).
    pub(crate) fn from_ranges(
        raw_ranges: Vec<(u32, u32)>,
        inverted: bool,
        ignore_case: bool,
        unicode: bool,
    ) -> Self {
        let max_cp = if unicode { 0x10_FFFF } else { 0xFFFF };
        let normalized = if ignore_case {
            regexp_case_fold_closure(&raw_ranges, unicode)
        } else {
            normalize_ranges(raw_ranges)
        };
        let final_ranges = if inverted {
            invert_ranges(&normalized, max_cp)
        } else {
            normalized
        };
        Self::from_normalized_ranges(&final_ranges, max_cp)
    }

    /// Builds directly from already-normalized, already-folded/inverted ranges.
    pub(crate) fn from_normalized_ranges(ranges: &[(u32, u32)], max_cp: u32) -> Self {
        let mut ascii_mask = 0u128;
        let mut non_ascii_ranges = Vec::new();
        for &(start, end) in ranges {
            if start > end {
                continue;
            }
            if start < 128 {
                let ascii_end = end.min(127);
                for b in start..=ascii_end {
                    ascii_mask |= 1u128 << b;
                }
            }
            if end >= 128 {
                non_ascii_ranges.push((start.max(128), end.min(max_cp)));
            }
        }
        let non_ascii = if non_ascii_ranges.is_empty() {
            NonAsciiSet::Empty
        } else if non_ascii_ranges.len() == 1
            && non_ascii_ranges[0].0 == 128
            && non_ascii_ranges[0].1 >= max_cp
        {
            NonAsciiSet::All
        } else {
            NonAsciiSet::Ranges(non_ascii_ranges.into_boxed_slice())
        };
        Self {
            ascii_mask,
            non_ascii,
        }
    }

    /// Builds a `CompiledClass` for a standalone Unicode property escape `\p{...}` / `\P{...}`.
    pub(crate) fn from_property(set: PropertySet, negated: bool, flags: RegExpFlags) -> Self {
        if !flags.ignore_case() {
            let mut ascii_mask = 0u128;
            for b in 0..128u32 {
                if set.contains(b) != negated {
                    ascii_mask |= 1u128 << b;
                }
            }
            return Self {
                ascii_mask,
                non_ascii: NonAsciiSet::Property { set, negated },
            };
        }
        let ranges = property_escape_ranges(set, negated, flags);
        Self::from_normalized_ranges(&ranges, 0x10_FFFF)
    }

    /// Computes the union of two `CompiledClass` values (used for FIRST-set `SearchHint`).
    pub(crate) fn union(&self, other: &Self, unicode: bool) -> Self {
        let max_cp = if unicode { 0x10_FFFF } else { 0xFFFF };
        let ascii_mask = self.ascii_mask | other.ascii_mask;
        let non_ascii = match (&self.non_ascii, &other.non_ascii) {
            (NonAsciiSet::All, _) | (_, NonAsciiSet::All) => NonAsciiSet::All,
            (NonAsciiSet::Empty, rhs) => rhs.clone(),
            (lhs, NonAsciiSet::Empty) => lhs.clone(),
            (lhs, rhs) => {
                let mut combined = non_ascii_to_ranges(lhs, max_cp);
                combined.extend(non_ascii_to_ranges(rhs, max_cp));
                let merged = normalize_ranges(combined);
                if merged.len() == 1 && merged[0].0 == 128 && merged[0].1 >= max_cp {
                    NonAsciiSet::All
                } else {
                    NonAsciiSet::Ranges(merged.into_boxed_slice())
                }
            }
        };
        Self {
            ascii_mask,
            non_ascii,
        }
    }
}

/// Converts a `PropertySet` into inclusive `(start, end)` ranges.
/// Computes normalized, mode-exact ranges for a Unicode property escape
/// `\p{...}` / `\P{...}` shared by both standalone escapes and class atoms.
///
/// ES2025 order under `/i`:
/// - `u` mode: complement first (`\P{...}`), then apply simple case folding.
/// - `v` mode (`unicodeSets`): apply simple case folding first, then complement.
pub(crate) fn property_escape_ranges(
    set: PropertySet,
    negated: bool,
    flags: RegExpFlags,
) -> Vec<(u32, u32)> {
    let base = normalize_ranges(property_set_to_ranges(set));
    if !flags.ignore_case() {
        return if negated {
            invert_ranges(&base, 0x10_FFFF)
        } else {
            base
        };
    }
    if flags.unicode_sets() {
        let folded = regexp_case_fold_closure(&base, true);
        if negated {
            invert_ranges(&folded, 0x10_FFFF)
        } else {
            folded
        }
    } else {
        let raw = if negated {
            invert_ranges(&base, 0x10_FFFF)
        } else {
            base
        };
        regexp_case_fold_closure(&raw, true)
    }
}

pub(crate) fn property_set_to_ranges(set: PropertySet) -> Vec<(u32, u32)> {
    match set {
        PropertySet::Ranges(slice) => slice.to_vec(),
        PropertySet::ScriptUnknown => {
            // Collect ranges where `ScriptUnknown` holds by probing known complement;
            // rare (only when `\p{Script=Unknown}` is combined in a class or `/i`).
            let mut out = Vec::new();
            let mut in_run = false;
            let mut start = 0u32;
            for cp in 0..=0x10_FFFFu32 {
                let hit = set.contains(cp);
                if hit && !in_run {
                    start = cp;
                    in_run = true;
                } else if !hit && in_run {
                    out.push((start, cp - 1));
                    in_run = false;
                }
            }
            if in_run {
                out.push((start, 0x10_FFFF));
            }
            out
        }
    }
}

fn non_ascii_to_ranges(set: &NonAsciiSet, max_cp: u32) -> Vec<(u32, u32)> {
    match set {
        NonAsciiSet::Empty => Vec::new(),
        NonAsciiSet::All => vec![(128, max_cp)],
        NonAsciiSet::Ranges(r) => r.to_vec(),
        NonAsciiSet::Property { set, negated } => {
            let mut r = property_set_to_ranges(*set);
            if *negated {
                r = invert_ranges(&normalize_ranges(r), max_cp);
            }
            r.into_iter()
                .filter_map(|(s, e)| (e >= 128).then_some((s.max(128), e.min(max_cp))))
                .collect()
        }
    }
}

/// Computes `0..=max_cp \ ranges` for sorted, disjoint `ranges`.
pub(crate) fn invert_ranges(ranges: &[(u32, u32)], max_cp: u32) -> Vec<(u32, u32)> {
    let mut out = Vec::with_capacity(ranges.len() + 1);
    let mut cursor = 0u32;
    for &(start, end) in ranges {
        if start > max_cp {
            break;
        }
        if start > cursor {
            out.push((cursor, start - 1));
        }
        let clamped_end = end.min(max_cp);
        if clamped_end == max_cp {
            return out;
        }
        cursor = clamped_end + 1;
    }
    if cursor <= max_cp {
        out.push((cursor, max_cp));
    }
    out
}

#[inline]
fn ranges_contain(ranges: &[(u32, u32)], cp: u32) -> bool {
    let mut lo = 0usize;
    let mut hi = ranges.len();
    while lo < hi {
        let mid = lo + ((hi - lo) >> 1);
        let (start, end) = ranges[mid];
        if cp < start {
            hi = mid;
        } else if cp > end {
            lo = mid + 1;
        } else {
            return true;
        }
    }
    false
}

/// Built-in shorthand escape ranges.
pub(crate) const DIGIT_RANGES: &[(u32, u32)] = &[(0x30, 0x39)];
pub(crate) const WORD_RANGES: &[(u32, u32)] =
    &[(0x30, 0x39), (0x41, 0x5A), (0x5F, 0x5F), (0x61, 0x7A)];
pub(crate) const WHITESPACE_RANGES: &[(u32, u32)] = &[
    (0x0009, 0x000D),
    (0x0020, 0x0020),
    (0x00A0, 0x00A0),
    (0x1680, 0x1680),
    (0x2000, 0x200A),
    (0x2028, 0x2029),
    (0x202F, 0x202F),
    (0x205F, 0x205F),
    (0x3000, 0x3000),
    (0xFEFF, 0xFEFF),
];
pub(crate) const LINE_TERMINATOR_RANGES: &[(u32, u32)] =
    &[(0x000A, 0x000A), (0x000D, 0x000D), (0x2028, 0x2029)];
pub(crate) const RGI_EMOJI_COMPONENT_RANGES: &[(u32, u32)] = &[
    (0x200D, 0x200D),
    (0x2300, 0x23FF),
    (0x2600, 0x27BF),
    (0x2B00, 0x2BFF),
    (0xFE0F, 0xFE0F),
    (0x1F1E6, 0x1F1FF),
    (0x1F300, 0x1FAFF),
    (0xE0020, 0xE007F),
];

/// Pre-compiled unanchored (`!sticky`) search accelerator.
#[derive(Clone)]
pub(crate) enum SearchHint {
    /// Every alternative begins with non-multiline `^`. Only `pos == 0` can match.
    AnchoredStart,
    /// Every match starts with a fixed case-sensitive ASCII byte.
    AsciiByte(u8),
    /// Every match starts with a character admitted by `class` (and also `pos == 0`
    /// when `also_at_start` is true, e.g. `(?:^|:|,)`).
    FirstChar {
        class: CompiledClass,
        also_at_start: bool,
    },
    /// No first-character restriction (may match empty or any character).
    None,
}

/// Opcode tags for the compiled RegExp bytecode VM.
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum ReOp {
    Match = 0,
    Jump = 1,
    SplitNextFirst = 2,
    SplitJumpFirst = 3,
    Char8 = 4,
    Char8ICase = 5,
    Char32 = 6,
    LiteralAscii = 7,
    LiteralAsciiICase = 8,
    Dot = 9,
    Any = 10,
    Class = 11,
    Prev = 12,
    LineStart = 13,
    LineStartM = 14,
    LineEnd = 15,
    LineEndM = 16,
    WordBoundary = 17,
    NotWordBoundary = 18,
    SaveStart = 19,
    SaveEnd = 20,
    ResetCaptures = 21,
    Backref = 22,
    BackrefBack = 23,
    PushCounter = 24,
    DecLoop = 25,
    PopReg = 26,
    PushPos = 27,
    CheckAdvance = 28,
    RepeatAtomGreedy = 29,
    RepeatAtomLazy = 30,
    LookaheadPos = 31,
    LookaheadNeg = 32,
    Class32 = 33,
    RepeatHeadGreedy = 34,
    RepeatHeadLazy = 35,
    RepeatInc = 36,
    CheckAdvanceMin = 37,
    RepeatCaptureAtomGreedy = 38,
    RepeatCaptureAtomLazy = 39,
}

impl ReOp {
    #[inline]
    pub(crate) fn from_byte(b: u8) -> Option<Self> {
        match b {
            0 => Some(Self::Match),
            1 => Some(Self::Jump),
            2 => Some(Self::SplitNextFirst),
            3 => Some(Self::SplitJumpFirst),
            4 => Some(Self::Char8),
            5 => Some(Self::Char8ICase),
            6 => Some(Self::Char32),
            7 => Some(Self::LiteralAscii),
            8 => Some(Self::LiteralAsciiICase),
            9 => Some(Self::Dot),
            10 => Some(Self::Any),
            11 => Some(Self::Class),
            12 => Some(Self::Prev),
            13 => Some(Self::LineStart),
            14 => Some(Self::LineStartM),
            15 => Some(Self::LineEnd),
            16 => Some(Self::LineEndM),
            17 => Some(Self::WordBoundary),
            18 => Some(Self::NotWordBoundary),
            19 => Some(Self::SaveStart),
            20 => Some(Self::SaveEnd),
            21 => Some(Self::ResetCaptures),
            22 => Some(Self::Backref),
            23 => Some(Self::BackrefBack),
            24 => Some(Self::PushCounter),
            25 => Some(Self::DecLoop),
            26 => Some(Self::PopReg),
            27 => Some(Self::PushPos),
            28 => Some(Self::CheckAdvance),
            29 => Some(Self::RepeatAtomGreedy),
            30 => Some(Self::RepeatAtomLazy),
            31 => Some(Self::LookaheadPos),
            32 => Some(Self::LookaheadNeg),
            33 => Some(Self::Class32),
            34 => Some(Self::RepeatHeadGreedy),
            35 => Some(Self::RepeatHeadLazy),
            36 => Some(Self::RepeatInc),
            37 => Some(Self::CheckAdvanceMin),
            38 => Some(Self::RepeatCaptureAtomGreedy),
            39 => Some(Self::RepeatCaptureAtomLazy),
            _ => None,
        }
    }
}

/// Sub-tag for single-atom fast quantifier opcodes (`RepeatAtomGreedy` / `RepeatAtomLazy`).
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum SimpleRepeatAtom {
    Char8 = 0,
    Char8ICase = 1,
    Dot = 2,
    Any = 3,
    Class = 4,
}

impl SimpleRepeatAtom {
    #[inline]
    pub(crate) fn from_byte(b: u8) -> Self {
        match b {
            0 => Self::Char8,
            1 => Self::Char8ICase,
            2 => Self::Dot,
            3 => Self::Any,
            _ => Self::Class,
        }
    }
}

/// Immutable compiled regular-expression program cached in `ProgramCache`.
pub(crate) struct CompiledRegexp {
    pub(crate) code: Box<[u8]>,
    pub(crate) classes: Box<[CompiledClass]>,
    pub(crate) ascii_literals: Box<[u8]>,
    pub(crate) capture_count: u16,
    pub(crate) max_reg_stack: u16,
    pub(crate) flags: RegExpFlags,
    pub(crate) group_names: Box<[Option<JsString>]>,
    pub(crate) search_hint: SearchHint,
}

impl CompiledRegexp {
    #[inline]
    pub(crate) fn group_names(&self) -> &[Option<JsString>] {
        &self.group_names
    }
}

#[inline(always)]
pub(crate) fn read_u16(code: &[u8], pc: usize) -> u16 {
    u16::from_le_bytes(code[pc..pc + 2].try_into().expect("regexp bytecode u16"))
}

#[inline(always)]
pub(crate) fn read_u32(code: &[u8], pc: usize) -> u32 {
    u32::from_le_bytes(code[pc..pc + 4].try_into().expect("regexp bytecode u32"))
}

#[inline(always)]
pub(crate) fn read_i32(code: &[u8], pc: usize) -> i32 {
    i32::from_le_bytes(code[pc..pc + 4].try_into().expect("regexp bytecode i32"))
}

#[inline]
pub(crate) fn write_i32(code: &mut [u8], pos: usize, val: i32) {
    let bytes = val.to_le_bytes();
    code[pos..pos + 4].copy_from_slice(&bytes);
}

#[inline]
pub(crate) fn is_line_terminator(cp: u32) -> bool {
    matches!(cp, 0x000A | 0x000D | 0x2028 | 0x2029)
}

#[inline]
pub(crate) fn is_word_char(cp: u32, ignore_case: bool, unicode: bool) -> bool {
    if cp < 128 {
        matches!(cp, 0x30..=0x39 | 0x41..=0x5A | 0x5F | 0x61..=0x7A)
    } else {
        ignore_case && unicode && matches!(cp, 0x017F | 0x212A)
    }
}
