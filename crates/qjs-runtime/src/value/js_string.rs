//! Primary Latin-1 / UTF-16 JavaScript string storage.
//!
//! Every [`JsString`] stores its exact ECMAScript UTF-16 code-unit sequence in
//! canonical width form:
//! - [`UnitStorage::Latin1`] when all code units are `<= 0x00FF`.
//! - [`UnitStorage::Wide`] when at least one code unit is `> 0x00FF` (including
//!   isolated UTF-16 surrogates `0xD800..=0xDFFF` and supplementary pairs).
//!
//! Because width is canonical, `len_units` and `unit_at` are $O(1)$, `PartialEq`
//! compares backing slices directly without transcoding, `Ord` orders by UTF-16
//! code units, and `Hash` agrees across every construction path. No permanent
//! duplicate UTF-8 buffer or RegExp character view is retained.

use std::cell::{Cell, RefCell};
use std::cmp::Ordering;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::rc::Rc;

use super::heap_rc::{HeapRc, HeapWeak};

const ASCII_UNKNOWN: u8 = 0;
const ASCII_YES: u8 = 1;
const ASCII_NO: u8 = 2;

/// Bits `30..32` of `StringData::key_gen_and_ascii` store the 2-bit ASCII flag;
/// bits `0..30` store the domain generation (`key_recycle_gen` or `intern_gen`).
const ASCII_SHIFT: u32 = 30;
const KEY_GEN_MASK: u32 = (1 << ASCII_SHIFT) - 1;

/// Sentinel in [`StringData::key_id`] recording that this string was absent
/// from `key_domain` at `intern_gen == key_gen`. `AtomDomain` caps live `KeyId`
/// values at `u32::MAX - 1`, so this sentinel never aliases a live atom.
const KEY_ID_ABSENT: u32 = u32::MAX;

const SURROGATE_ESCAPE_SENTINEL_BASE: u32 = 0xF0000;

/// Borrowed code-unit view of a [`JsString`].
#[derive(Clone, Copy, Debug)]
pub enum StringUnits<'a> {
    /// All code units are in `0x00..=0xFF`; each byte equals its `u16` code unit.
    Latin1(&'a [u8]),
    /// At least one code unit is `> 0x00FF` (or borrowed from an arbitrary `&[u16]`).
    Wide(&'a [u16]),
}

impl<'a> StringUnits<'a> {
    /// Length in UTF-16 code units.
    #[inline]
    #[must_use]
    pub fn len(self) -> usize {
        match self {
            Self::Latin1(bytes) => bytes.len(),
            Self::Wide(units) => units.len(),
        }
    }

    /// Whether the sequence has zero code units.
    #[inline]
    #[must_use]
    pub fn is_empty(self) -> bool {
        self.len() == 0
    }

    /// Reads the UTF-16 code unit at `index` in $O(1)$.
    #[inline]
    #[must_use]
    pub fn unit_at(self, index: usize) -> Option<u16> {
        match self {
            Self::Latin1(bytes) => bytes.get(index).copied().map(u16::from),
            Self::Wide(units) => units.get(index).copied(),
        }
    }

    /// Decodes the ECMAScript code point starting at `index` (`String.prototype.codePointAt`).
    ///
    /// A leading surrogate followed by a trailing surrogate decodes to their
    /// supplementary scalar value (`0x10000..=0x10FFFF`); any other in-bounds
    /// unit (including an isolated surrogate or the trailing half of a pair)
    /// returns its 16-bit code-unit value.
    #[inline]
    #[must_use]
    pub fn code_point_at(self, index: usize) -> Option<u32> {
        self.code_point_step_at(index).map(|(cp, _)| cp)
    }

    /// Steps forward from `index`, returning `(code_point, next_index)`.
    ///
    /// A surrogate pair `[hi, lo]` at `(index, index + 1)` decodes to its
    /// supplementary scalar and advances by 2 UTF-16 units; all other positions
    /// advance by 1 unit.
    #[inline]
    #[must_use]
    pub fn code_point_step_at(self, index: usize) -> Option<(u32, usize)> {
        match self {
            Self::Latin1(bytes) => bytes.get(index).map(|&byte| (u32::from(byte), index + 1)),
            Self::Wide(units) => {
                let first = *units.get(index)?;
                if (0xD800..=0xDBFF).contains(&first)
                    && let Some(&second) = units.get(index + 1)
                    && (0xDC00..=0xDFFF).contains(&second)
                {
                    let cp = 0x10000
                        + ((u32::from(first) - 0xD800) << 10)
                        + (u32::from(second) - 0xDC00);
                    return Some((cp, index + 2));
                }
                Some((u32::from(first), index + 1))
            }
        }
    }

    /// Steps backward from `index`, returning `(code_point, prev_index)`.
    ///
    /// A surrogate pair `[hi, lo]` at `(index - 2, index - 1)` decodes to its
    /// supplementary scalar and retreats by 2 UTF-16 units.
    #[inline]
    #[must_use]
    pub fn code_point_step_before(self, index: usize) -> Option<(u32, usize)> {
        let prev = index.checked_sub(1)?;
        match self {
            Self::Latin1(bytes) => bytes.get(prev).map(|&byte| (u32::from(byte), prev)),
            Self::Wide(units) => {
                let last = *units.get(prev)?;
                if (0xDC00..=0xDFFF).contains(&last)
                    && let Some(hi_index) = prev.checked_sub(1)
                    && let Some(&first) = units.get(hi_index)
                    && (0xD800..=0xDBFF).contains(&first)
                {
                    let cp =
                        0x10000 + ((u32::from(first) - 0xD800) << 10) + (u32::from(last) - 0xDC00);
                    return Some((cp, hi_index));
                }
                Some((u32::from(last), prev))
            }
        }
    }

    /// True when `index` points at the trailing surrogate of a `[high, low]` pair.
    #[inline]
    #[must_use]
    pub fn is_trailing_surrogate_at(self, index: usize) -> bool {
        match self {
            Self::Latin1(_) => false,
            Self::Wide(units) => {
                index > 0
                    && matches!(
                        (units.get(index - 1), units.get(index)),
                        (Some(0xD800..=0xDBFF), Some(0xDC00..=0xDFFF))
                    )
            }
        }
    }

    /// `AdvanceStringIndex(S, index, unicode)` in $O(1)$ without allocating.
    #[inline]
    #[must_use]
    pub fn advance_index(self, index: usize, unicode: bool) -> usize {
        if !unicode {
            return index + 1;
        }
        match self {
            Self::Latin1(_) => index + 1,
            Self::Wide(units) => {
                if matches!(
                    (units.get(index), units.get(index + 1)),
                    (Some(0xD800..=0xDBFF), Some(0xDC00..=0xDFFF))
                ) {
                    index + 2
                } else {
                    index + 1
                }
            }
        }
    }

    /// Sub-view of `start..end` without allocating.
    #[inline]
    #[must_use]
    pub fn subslice(self, start: usize, end: usize) -> Self {
        match self {
            Self::Latin1(bytes) => Self::Latin1(&bytes[start..end]),
            Self::Wide(units) => Self::Wide(&units[start..end]),
        }
    }

    /// Allocates an owned canonical [`JsString`] from `start..end`.
    #[must_use]
    pub fn slice_to_js_string(self, start: usize, end: usize) -> JsString {
        if start >= end {
            return JsString::default();
        }
        match self {
            Self::Latin1(bytes) => JsString::from_latin1(bytes[start..end].to_vec()),
            Self::Wide(units) => JsString::from_units(&units[start..end]),
        }
    }

    /// Iterates the UTF-16 code units in order.
    #[inline]
    pub fn iter(self) -> CodeUnitsIter<'a> {
        match self {
            Self::Latin1(bytes) => CodeUnitsIter::Latin1(bytes.iter()),
            Self::Wide(units) => CodeUnitsIter::Wide(units.iter()),
        }
    }

    /// Reports whether `unit` is an ECMAScript `WhiteSpace` or `LineTerminator`
    /// code point (`TrimString` / `StrWhiteSpace`).
    #[inline]
    #[must_use]
    pub const fn is_ecmascript_whitespace(unit: u16) -> bool {
        matches!(
            unit,
            0x0009..=0x000D
                | 0x0020
                | 0x00A0
                | 0x1680
                | 0x2000..=0x200A
                | 0x2028
                | 0x2029
                | 0x202F
                | 0x205F
                | 0x3000
                | 0xFEFF
        )
    }

    /// Returns `(start, end)` bounds after trimming ECMAScript whitespace on
    /// the requested sides.
    #[must_use]
    pub fn trim_range(self, trim_start: bool, trim_end: bool) -> (usize, usize) {
        match self {
            Self::Latin1(bytes) => {
                let is_ws = |b: u8| matches!(b, 0x09..=0x0D | 0x20 | 0xA0);
                let mut start = 0;
                let mut end = bytes.len();
                if trim_start {
                    while start < end && is_ws(bytes[start]) {
                        start += 1;
                    }
                }
                if trim_end {
                    while end > start && is_ws(bytes[end - 1]) {
                        end -= 1;
                    }
                }
                (start, end)
            }
            Self::Wide(units) => {
                let mut start = 0;
                let mut end = units.len();
                if trim_start {
                    while start < end && Self::is_ecmascript_whitespace(units[start]) {
                        start += 1;
                    }
                }
                if trim_end {
                    while end > start && Self::is_ecmascript_whitespace(units[end - 1]) {
                        end -= 1;
                    }
                }
                (start, end)
            }
        }
    }

    /// Trims leading and trailing ECMAScript whitespace.
    #[must_use]
    pub fn trim_ecmascript(self) -> Self {
        let (start, end) = self.trim_range(true, true);
        self.subslice(start, end)
    }

    /// Trims leading ECMAScript whitespace.
    #[must_use]
    pub fn trim_start_ecmascript(self) -> Self {
        let (start, end) = self.trim_range(true, false);
        self.subslice(start, end)
    }

    /// Returns this slice as ASCII `&str` (borrowed for `Latin1`, owned if `Wide`
    /// with all remaining units `< 0x80`), or `None` if any unit is `>= 0x80`.
    #[must_use]
    pub fn as_ascii_cow(self) -> Option<std::borrow::Cow<'a, str>> {
        match self {
            Self::Latin1(bytes) => bytes.is_ascii().then(|| {
                std::borrow::Cow::Borrowed(
                    std::str::from_utf8(bytes).expect("verified ASCII bytes"),
                )
            }),
            Self::Wide(units) => {
                if units.iter().any(|&u| u >= 0x80) {
                    return None;
                }
                let ascii: Vec<u8> = units.iter().map(|&u| u as u8).collect();
                Some(std::borrow::Cow::Owned(
                    String::from_utf8(ascii).expect("verified ASCII units"),
                ))
            }
        }
    }

    /// Returns the longest leading ASCII (`< 0x80`) prefix of this slice.
    #[must_use]
    pub fn ascii_prefix_cow(self) -> std::borrow::Cow<'a, str> {
        match self {
            Self::Latin1(bytes) => {
                let end = bytes.iter().position(|&b| b >= 0x80).unwrap_or(bytes.len());
                std::borrow::Cow::Borrowed(
                    std::str::from_utf8(&bytes[..end]).expect("verified ASCII prefix"),
                )
            }
            Self::Wide(units) => {
                let end = units.iter().position(|&u| u >= 0x80).unwrap_or(units.len());
                let ascii: Vec<u8> = units[..end].iter().map(|&u| u as u8).collect();
                std::borrow::Cow::Owned(String::from_utf8(ascii).expect("verified ASCII prefix"))
            }
        }
    }
}

/// Iterator over the `u16` code units of a [`JsString`] or [`StringUnits`].
#[derive(Clone, Debug)]
pub enum CodeUnitsIter<'a> {
    Latin1(std::slice::Iter<'a, u8>),
    Wide(std::slice::Iter<'a, u16>),
}

impl Iterator for CodeUnitsIter<'_> {
    type Item = u16;

    #[inline]
    fn next(&mut self) -> Option<u16> {
        match self {
            Self::Latin1(iter) => iter.next().copied().map(u16::from),
            Self::Wide(iter) => iter.next().copied(),
        }
    }

    #[inline]
    fn size_hint(&self) -> (usize, Option<usize>) {
        let len = self.len();
        (len, Some(len))
    }
}

impl DoubleEndedIterator for CodeUnitsIter<'_> {
    #[inline]
    fn next_back(&mut self) -> Option<u16> {
        match self {
            Self::Latin1(iter) => iter.next_back().copied().map(u16::from),
            Self::Wide(iter) => iter.next_back().copied(),
        }
    }
}

impl ExactSizeIterator for CodeUnitsIter<'_> {
    #[inline]
    fn len(&self) -> usize {
        match self {
            Self::Latin1(iter) => iter.len(),
            Self::Wide(iter) => iter.len(),
        }
    }
}

#[derive(Clone, Debug)]
enum UnitStorage {
    Latin1(Vec<u8>),
    Wide(Vec<u16>),
}

impl UnitStorage {
    #[inline]
    fn as_units(&self) -> StringUnits<'_> {
        match self {
            Self::Latin1(bytes) => StringUnits::Latin1(bytes),
            Self::Wide(units) => StringUnits::Wide(units),
        }
    }

    #[inline]
    fn len(&self) -> usize {
        match self {
            Self::Latin1(bytes) => bytes.len(),
            Self::Wide(units) => units.len(),
        }
    }

    fn upgrade_to_wide(&mut self, extra: usize) -> &mut Vec<u16> {
        match self {
            Self::Wide(units) => {
                units.reserve(extra);
                units
            }
            Self::Latin1(bytes) => {
                let mut wide = Vec::with_capacity(bytes.len().saturating_add(extra));
                wide.extend(bytes.iter().map(|&byte| u16::from(byte)));
                *self = Self::Wide(wide);
                match self {
                    Self::Wide(units) => units,
                    Self::Latin1(_) => unreachable!(),
                }
            }
        }
    }
}

pub(crate) struct StringData {
    units: UnitStorage,
    /// Allocation identity of the `AtomDomain` owning `key_id`/`key_gen`,
    /// pinned by `key_owner`'s `WeakAtomDomain` while non-zero so the address
    /// cannot be freed and reused by a later domain.
    key_domain: Cell<usize>,
    /// `0` = uncached, `1..u32::MAX` = cached `KeyId`, `u32::MAX` = cached absent.
    key_id: Cell<u32>,
    /// Top 2 bits: ASCII memo (`0..=2`). Low 30 bits: `key_recycle_gen` when
    /// `key_id` is a live `KeyId`, or `intern_gen` when `key_id == KEY_ID_ABSENT`.
    key_gen_and_ascii: Cell<u32>,
    key_owner: RefCell<Option<crate::property::atom::WeakAtomDomain>>,
    #[cfg(test)]
    ascii_scans: Cell<usize>,
}

impl fmt::Debug for StringData {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StringData")
            .field("units", &self.units)
            .field("key_id", &self.key_id.get())
            .field("ascii", &self.ascii_state())
            .finish()
    }
}

impl StringData {
    #[inline(always)]
    fn ascii_state(&self) -> u8 {
        (self.key_gen_and_ascii.get() >> ASCII_SHIFT) as u8
    }

    #[inline(always)]
    fn set_ascii_state(&self, ascii: u8) {
        let gen_bits = self.key_gen_and_ascii.get() & KEY_GEN_MASK;
        self.key_gen_and_ascii
            .set((u32::from(ascii) << ASCII_SHIFT) | gen_bits);
    }

    #[inline(always)]
    fn key_gen(&self) -> u32 {
        self.key_gen_and_ascii.get() & KEY_GEN_MASK
    }

    #[inline(always)]
    fn set_key_gen(&self, key_gen: u32) {
        debug_assert!(key_gen <= KEY_GEN_MASK);
        let ascii_bits = self.key_gen_and_ascii.get() & !KEY_GEN_MASK;
        self.key_gen_and_ascii
            .set(ascii_bits | (key_gen & KEY_GEN_MASK));
    }

    #[inline]
    fn from_storage(units: UnitStorage, ascii: u8) -> Self {
        debug_assert!(
            match &units {
                UnitStorage::Latin1(_) => true,
                UnitStorage::Wide(wide) => wide.iter().any(|&unit| unit > 0xFF),
            },
            "non-canonical Wide UnitStorage containing only Latin-1 code units"
        );
        debug_assert!(
            !matches!(
                (&units, ascii),
                (UnitStorage::Wide(_), ASCII_YES | ASCII_UNKNOWN)
            ),
            "Wide UnitStorage must always set ASCII_NO"
        );
        Self {
            units,
            key_domain: Cell::new(0),
            key_id: Cell::new(0),
            key_gen_and_ascii: Cell::new(u32::from(ascii) << ASCII_SHIFT),
            key_owner: RefCell::new(None),
            #[cfg(test)]
            ascii_scans: Cell::new(0),
        }
    }

    #[inline]
    fn invalidate_on_mutate(&mut self, next_ascii: u8) {
        self.key_domain.set(0);
        self.key_id.set(0);
        self.key_gen_and_ascii
            .set(u32::from(next_ascii) << ASCII_SHIFT);
        *self.key_owner.get_mut() = None;
    }
}

impl Clone for StringData {
    fn clone(&self) -> Self {
        Self {
            units: self.units.clone(),
            key_domain: Cell::new(0),
            key_id: Cell::new(0),
            key_gen_and_ascii: Cell::new(u32::from(self.ascii_state()) << ASCII_SHIFT),
            key_owner: RefCell::new(None),
            #[cfg(test)]
            ascii_scans: Cell::new(0),
        }
    }
}

/// An immutable JavaScript string value backed by canonical `Latin1 | Wide` code units.
#[repr(transparent)]
#[derive(Clone, Debug)]
pub struct JsString(HeapRc<StringData>);

/// Non-owning IC constant; upgrading never reconstructs a dead string.
#[derive(Clone, Debug)]
pub(crate) struct WeakJsString(HeapWeak<StringData>);

impl WeakJsString {
    pub(crate) fn upgrade(&self) -> Option<JsString> {
        self.0.upgrade().map(JsString)
    }
}

/// Incremental builder that stays `Latin1` until a code unit `> 0x00FF` is pushed.
#[derive(Clone, Debug)]
pub(crate) struct JsStringBuilder {
    units: UnitStorage,
    ascii: u8,
}

impl Default for JsStringBuilder {
    #[inline]
    fn default() -> Self {
        Self::new()
    }
}

impl JsStringBuilder {
    #[inline]
    pub(crate) fn new() -> Self {
        Self {
            units: UnitStorage::Latin1(Vec::new()),
            ascii: ASCII_YES,
        }
    }

    #[inline]
    pub(crate) fn with_capacity(capacity: usize) -> Self {
        Self {
            units: UnitStorage::Latin1(Vec::with_capacity(capacity)),
            ascii: ASCII_YES,
        }
    }

    #[inline]
    pub(crate) fn len_units(&self) -> usize {
        self.units.len()
    }

    #[inline]
    pub(crate) fn reserve(&mut self, additional: usize) {
        match &mut self.units {
            UnitStorage::Latin1(bytes) => bytes.reserve(additional),
            UnitStorage::Wide(units) => units.reserve(additional),
        }
    }

    #[inline]
    pub(crate) fn truncate(&mut self, len: usize) {
        match &mut self.units {
            UnitStorage::Latin1(bytes) => {
                if len < bytes.len() {
                    bytes.truncate(len);
                    if len == 0 {
                        self.ascii = ASCII_YES;
                    } else if self.ascii == ASCII_NO {
                        self.ascii = ASCII_UNKNOWN;
                    }
                }
            }
            UnitStorage::Wide(units) => {
                if len < units.len() {
                    units.truncate(len);
                }
            }
        }
    }

    #[inline]
    pub(crate) fn push_ascii_byte(&mut self, byte: u8) {
        debug_assert!(byte.is_ascii());
        match &mut self.units {
            UnitStorage::Latin1(bytes) => bytes.push(byte),
            UnitStorage::Wide(units) => units.push(u16::from(byte)),
        }
    }

    #[inline]
    pub(crate) fn push_unit(&mut self, unit: u16) {
        if unit <= 0xFF {
            if unit > 0x7F && self.ascii == ASCII_YES {
                self.ascii = ASCII_NO;
            }
            match &mut self.units {
                UnitStorage::Latin1(bytes) => bytes.push(unit as u8),
                UnitStorage::Wide(units) => units.push(unit),
            }
        } else {
            self.ascii = ASCII_NO;
            self.units.upgrade_to_wide(1).push(unit);
        }
    }

    #[inline]
    pub(crate) fn push_code_point(&mut self, code_point: u32) {
        if code_point <= 0xFFFF {
            self.push_unit(code_point as u16);
        } else {
            self.ascii = ASCII_NO;
            let offset = code_point - 0x10000;
            let high = 0xD800 + ((offset >> 10) as u16);
            let low = 0xDC00 + ((offset & 0x3FF) as u16);
            let wide = self.units.upgrade_to_wide(2);
            wide.push(high);
            wide.push(low);
        }
    }

    #[inline]
    pub(crate) fn push_char(&mut self, ch: char) {
        self.push_code_point(ch as u32);
    }

    #[inline]
    pub(crate) fn push_str(&mut self, suffix: &str) {
        if suffix.is_empty() {
            return;
        }
        if suffix.is_ascii() {
            match &mut self.units {
                UnitStorage::Latin1(bytes) => bytes.extend_from_slice(suffix.as_bytes()),
                UnitStorage::Wide(units) => {
                    units.extend(suffix.bytes().map(u16::from));
                }
            }
            return;
        }
        self.ascii = ASCII_NO;
        match &mut self.units {
            UnitStorage::Latin1(bytes) => {
                if suffix.chars().all(|ch| (ch as u32) <= 0xFF) {
                    bytes.reserve(suffix.chars().count());
                    bytes.extend(suffix.chars().map(|ch| ch as u8));
                } else {
                    let wide = self.units.upgrade_to_wide(suffix.len());
                    wide.extend(suffix.encode_utf16());
                }
            }
            UnitStorage::Wide(units) => {
                units.extend(suffix.encode_utf16());
            }
        }
    }

    #[inline]
    pub(crate) fn push_units(&mut self, suffix: StringUnits<'_>) {
        match suffix {
            StringUnits::Latin1(src) => {
                if src.is_empty() {
                    return;
                }
                if self.ascii == ASCII_YES && !src.is_ascii() {
                    self.ascii = ASCII_NO;
                }
                match &mut self.units {
                    UnitStorage::Latin1(dst) => dst.extend_from_slice(src),
                    UnitStorage::Wide(dst) => dst.extend(src.iter().map(|&b| u16::from(b))),
                }
            }
            StringUnits::Wide(src) => {
                if src.is_empty() {
                    return;
                }
                // A subslice of a Wide string could contain only <= 0xFF units.
                if matches!(self.units, UnitStorage::Latin1(_))
                    && src.iter().all(|&unit| unit <= 0xFF)
                {
                    if self.ascii == ASCII_YES && src.iter().any(|&unit| unit > 0x7F) {
                        self.ascii = ASCII_NO;
                    }
                    if let UnitStorage::Latin1(dst) = &mut self.units {
                        dst.extend(src.iter().map(|&unit| unit as u8));
                    }
                    return;
                }
                self.ascii = ASCII_NO;
                self.units.upgrade_to_wide(src.len()).extend_from_slice(src);
            }
        }
    }

    #[inline]
    pub(crate) fn push_js_string(&mut self, suffix: &JsString) {
        match suffix.units() {
            StringUnits::Latin1(src) => {
                if src.is_empty() {
                    return;
                }
                match suffix.0.ascii_state() {
                    ASCII_YES => {}
                    ASCII_NO => {
                        if self.ascii == ASCII_YES {
                            self.ascii = ASCII_NO;
                        }
                    }
                    _ => {
                        if self.ascii == ASCII_YES {
                            self.ascii = ASCII_UNKNOWN;
                        }
                    }
                }
                match &mut self.units {
                    UnitStorage::Latin1(dst) => dst.extend_from_slice(src),
                    UnitStorage::Wide(dst) => dst.extend(src.iter().map(|&b| u16::from(b))),
                }
            }
            StringUnits::Wide(src) => {
                // Full `JsString` Wide storage always contains at least one unit > 0xFF.
                self.ascii = ASCII_NO;
                self.units.upgrade_to_wide(src.len()).extend_from_slice(src);
            }
        }
    }

    #[inline]
    pub(crate) fn push_slice(&mut self, source: &JsString, start: usize, end: usize) {
        if start >= end {
            return;
        }
        self.push_units(source.units().subslice(start, end));
    }

    #[inline]
    pub(crate) fn push_units_slice(&mut self, units: StringUnits<'_>, start: usize, end: usize) {
        if start >= end {
            return;
        }
        self.push_units(units.subslice(start, end));
    }

    #[inline]
    pub(crate) fn finish(self) -> JsString {
        match self.units {
            UnitStorage::Latin1(bytes) => JsString(HeapRc::new(StringData::from_storage(
                UnitStorage::Latin1(bytes),
                self.ascii,
            ))),
            UnitStorage::Wide(units) => JsString::from_u16_vec(units),
        }
    }
}

impl fmt::Write for JsStringBuilder {
    #[inline]
    fn write_str(&mut self, s: &str) -> fmt::Result {
        self.push_str(s);
        Ok(())
    }

    #[inline]
    fn write_char(&mut self, c: char) -> fmt::Result {
        self.push_char(c);
        Ok(())
    }
}

thread_local! {
    static ASCII_CODE_UNIT_STRINGS: Vec<JsString> = (0..128_u8)
        .map(|byte| {
            JsString(HeapRc::new(StringData::from_storage(
                UnitStorage::Latin1(vec![byte]),
                ASCII_YES,
            )))
        })
        .collect();
}

impl JsString {
    #[inline(always)]
    #[allow(dead_code)]
    pub(crate) fn into_heap_rc(self) -> HeapRc<StringData> {
        self.0
    }

    #[inline(always)]
    #[allow(dead_code)]
    pub(crate) fn from_heap_rc(inner: HeapRc<StringData>) -> Self {
        Self(inner)
    }

    pub(crate) fn downgrade(&self) -> WeakJsString {
        WeakJsString(HeapRc::downgrade(&self.0))
    }

    /// Constructs a [`JsString`] from Latin-1 bytes (`0x00..=0xFF`).
    #[must_use]
    pub fn from_latin1(bytes: Vec<u8>) -> Self {
        let ascii = if bytes.is_empty() {
            ASCII_YES
        } else {
            ASCII_UNKNOWN
        };
        Self(HeapRc::new(StringData::from_storage(
            UnitStorage::Latin1(bytes),
            ascii,
        )))
    }

    /// Constructs a canonical [`JsString`] from UTF-16 code units, narrowing to
    /// `Latin1` when every unit is `<= 0x00FF`.
    #[must_use]
    pub fn from_units(units: &[u16]) -> Self {
        if units.is_empty() {
            return Self::default();
        }
        if units.len() == 1 {
            return Self::from_code_unit(units[0]);
        }
        let mut all_ascii = true;
        let mut all_latin1 = true;
        for &unit in units {
            if unit > 0xFF {
                all_latin1 = false;
                break;
            }
            if unit > 0x7F {
                all_ascii = false;
            }
        }
        if all_latin1 {
            let bytes = units.iter().map(|&unit| unit as u8).collect();
            let ascii = if all_ascii { ASCII_YES } else { ASCII_NO };
            Self(HeapRc::new(StringData::from_storage(
                UnitStorage::Latin1(bytes),
                ascii,
            )))
        } else {
            Self(HeapRc::new(StringData::from_storage(
                UnitStorage::Wide(units.to_vec()),
                ASCII_NO,
            )))
        }
    }

    /// Constructs a canonical [`JsString`] from an owned `Vec<u16>`, reusing the
    /// allocation when any unit is `> 0x00FF` and narrowing to `Latin1` otherwise.
    #[must_use]
    pub fn from_u16_vec(units: Vec<u16>) -> Self {
        if units.is_empty() {
            return Self::default();
        }
        if units.len() == 1 {
            return Self::from_code_unit(units[0]);
        }
        let mut all_ascii = true;
        let mut all_latin1 = true;
        for &unit in &units {
            if unit > 0xFF {
                all_latin1 = false;
                break;
            }
            if unit > 0x7F {
                all_ascii = false;
            }
        }
        if all_latin1 {
            let bytes = units.into_iter().map(|unit| unit as u8).collect();
            let ascii = if all_ascii { ASCII_YES } else { ASCII_NO };
            Self(HeapRc::new(StringData::from_storage(
                UnitStorage::Latin1(bytes),
                ascii,
            )))
        } else {
            Self(HeapRc::new(StringData::from_storage(
                UnitStorage::Wide(units),
                ASCII_NO,
            )))
        }
    }

    /// Returns a 1-unit [`JsString`], sharing cached buffers for ASCII `0..128`.
    #[inline]
    #[must_use]
    pub fn from_code_unit(code_unit: u16) -> Self {
        if code_unit < 128 {
            return ASCII_CODE_UNIT_STRINGS.with(|table| table[usize::from(code_unit)].clone());
        }
        if code_unit <= 0xFF {
            return Self(HeapRc::new(StringData::from_storage(
                UnitStorage::Latin1(vec![code_unit as u8]),
                ASCII_NO,
            )));
        }
        Self(HeapRc::new(StringData::from_storage(
            UnitStorage::Wide(vec![code_unit]),
            ASCII_NO,
        )))
    }

    /// Returns a 1- or 2-unit [`JsString`] for a code point `0..=0x10FFFF`
    /// (including isolated surrogates `0xD800..=0xDFFF`).
    #[inline]
    #[must_use]
    pub fn from_code_point(code_point: u32) -> Self {
        if code_point <= 0xFFFF {
            Self::from_code_unit(code_point as u16)
        } else {
            let offset = code_point - 0x10000;
            let high = 0xD800 + ((offset >> 10) as u16);
            let low = 0xDC00 + ((offset & 0x3FF) as u16);
            Self(HeapRc::new(StringData::from_storage(
                UnitStorage::Wide(vec![high, low]),
                ASCII_NO,
            )))
        }
    }

    /// Encodes genuine host UTF-8 scalar text into UTF-16 code units.
    ///
    /// Real Private-Use scalars `U+F0000..=U+F07FF` encode to their 2-unit UTF-16
    /// surrogate pair (`[0xDB80..=0xDB81, 0xDC00..=0xDFFF]`).
    #[must_use]
    pub fn from_utf8_str(text: &str) -> Self {
        if text.is_empty() {
            return Self::default();
        }
        if text.len() == 1 {
            return Self::from_code_unit(u16::from(text.as_bytes()[0]));
        }
        if text.is_ascii() {
            return Self(HeapRc::new(StringData::from_storage(
                UnitStorage::Latin1(text.as_bytes().to_vec()),
                ASCII_YES,
            )));
        }
        if text.chars().all(|ch| (ch as u32) <= 0xFF) {
            let bytes = text.chars().map(|ch| ch as u8).collect();
            return Self(HeapRc::new(StringData::from_storage(
                UnitStorage::Latin1(bytes),
                ASCII_NO,
            )));
        }
        Self(HeapRc::new(StringData::from_storage(
            UnitStorage::Wide(text.encode_utf16().collect()),
            ASCII_NO,
        )))
    }

    /// Encodes an owned Rust `String` into UTF-16 code units, reusing its `Vec<u8>`
    /// allocation directly when ASCII.
    #[must_use]
    pub fn from_utf8_string(text: String) -> Self {
        if text.is_empty() {
            return Self::default();
        }
        if text.len() == 1 {
            return Self::from_code_unit(u16::from(text.as_bytes()[0]));
        }
        if text.is_ascii() {
            return Self(HeapRc::new(StringData::from_storage(
                UnitStorage::Latin1(text.into_bytes()),
                ASCII_YES,
            )));
        }
        Self::from_utf8_str(&text)
    }

    /// Decodes an AST literal produced by `qjs-lexer` / `qjs-parser`, where
    /// isolated surrogates (and the two halves of real `U+F0000..=U+F07FF` scalars)
    /// are carried via `qjs_unicode::wtf16` sentinels (`U+F0000..=U+F07FF`).
    #[must_use]
    pub fn from_lexer_wtf16(text: &str) -> Self {
        if text.is_empty() {
            return Self::default();
        }
        if text.len() == 1 {
            return Self::from_code_unit(u16::from(text.as_bytes()[0]));
        }
        if text.is_ascii() {
            return Self(HeapRc::new(StringData::from_storage(
                UnitStorage::Latin1(text.as_bytes().to_vec()),
                ASCII_YES,
            )));
        }
        let mut builder = JsStringBuilder::with_capacity(text.len());
        for character in text.chars() {
            if let Some(unit) = qjs_unicode::wtf16::surrogate_escape_code_unit(character) {
                builder.push_unit(unit);
            } else {
                builder.push_char(character);
            }
        }
        builder.finish()
    }

    /// Encodes this runtime [`JsString`] into the lexer's lossless WTF-16 source
    /// representation (`LexOptions { wtf16_source: true }`) for `eval`, `Function`,
    /// `$262.evalScript`, and opaque module specifiers.
    #[must_use]
    pub fn to_lexer_wtf16(&self) -> String {
        if let Some(ascii) = self.as_ascii() {
            return ascii.to_owned();
        }
        match self.units() {
            StringUnits::Latin1(bytes) => bytes.iter().map(|&b| char::from(b)).collect(),
            StringUnits::Wide(units) => {
                let mut out = String::with_capacity(units.len() * 3);
                let mut index = 0;
                while index < units.len() {
                    let first = units[index];
                    if (0xD800..=0xDBFF).contains(&first)
                        && let Some(&second) = units.get(index + 1)
                        && (0xDC00..=0xDFFF).contains(&second)
                    {
                        let scalar = 0x10000
                            + ((u32::from(first) - 0xD800) << 10)
                            + (u32::from(second) - 0xDC00);
                        if (SURROGATE_ESCAPE_SENTINEL_BASE..SURROGATE_ESCAPE_SENTINEL_BASE + 0x800)
                            .contains(&scalar)
                        {
                            out.push(
                                char::from_u32(
                                    SURROGATE_ESCAPE_SENTINEL_BASE + u32::from(first) - 0xD800,
                                )
                                .expect("valid sentinel"),
                            );
                            out.push(
                                char::from_u32(
                                    SURROGATE_ESCAPE_SENTINEL_BASE + u32::from(second) - 0xD800,
                                )
                                .expect("valid sentinel"),
                            );
                        } else {
                            out.push(char::from_u32(scalar).expect("valid supplementary scalar"));
                        }
                        index += 2;
                    } else if (0xD800..=0xDFFF).contains(&first) {
                        out.push(
                            char::from_u32(
                                SURROGATE_ESCAPE_SENTINEL_BASE + u32::from(first) - 0xD800,
                            )
                            .expect("valid sentinel"),
                        );
                        index += 1;
                    } else {
                        out.push(char::from_u32(u32::from(first)).expect("valid BMP scalar"));
                        index += 1;
                    }
                }
                out
            }
        }
    }

    /// Constructs a canonical Wide [`JsString`] directly from UTF-16 code units
    /// known to contain at least one unit `> 0x00FF`.
    pub(crate) fn from_wide_canonical(units: &[u16]) -> Self {
        Self(HeapRc::new(StringData::from_storage(
            UnitStorage::Wide(units.to_vec()),
            ASCII_NO,
        )))
    }

    /// Borrows the primary `Latin1 | Wide` code-unit slice.
    #[inline]
    #[must_use]
    pub fn units(&self) -> StringUnits<'_> {
        self.0.units.as_units()
    }

    /// Returns the `Latin1` byte slice when all code units are `<= 0x00FF`.
    #[inline]
    #[must_use]
    pub fn as_latin1(&self) -> Option<&[u8]> {
        match &self.0.units {
            UnitStorage::Latin1(bytes) => Some(bytes),
            UnitStorage::Wide(_) => None,
        }
    }

    /// Number of UTF-16 code units in $O(1)$.
    #[inline]
    #[must_use]
    pub fn len_units(&self) -> usize {
        self.0.units.len()
    }

    /// Whether this string has zero code units.
    #[inline]
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.len_units() == 0
    }

    /// Reads the UTF-16 code unit at `index` in $O(1)$.
    #[inline]
    #[must_use]
    pub fn unit_at(&self, index: usize) -> Option<u16> {
        self.units().unit_at(index)
    }

    /// Decodes the ECMAScript code point starting at `index`.
    #[inline]
    #[must_use]
    pub fn code_point_at(&self, index: usize) -> Option<u32> {
        self.units().code_point_at(index)
    }

    /// Slices `start..end` in UTF-16 code-unit coordinates, clamping to `len_units`
    /// and narrowing `Wide` slices back to `Latin1` when all units are `<= 0x00FF`.
    #[must_use]
    pub fn slice_units(&self, start: usize, end: usize) -> Self {
        let len = self.len_units();
        let start = start.min(len);
        let end = end.min(len);
        if start >= end {
            return Self::default();
        }
        if start == 0 && end == len {
            return self.clone();
        }
        match &self.0.units {
            UnitStorage::Latin1(bytes) => {
                let ascii = if self.0.ascii_state() == ASCII_YES {
                    ASCII_YES
                } else {
                    ASCII_UNKNOWN
                };
                Self(HeapRc::new(StringData::from_storage(
                    UnitStorage::Latin1(bytes[start..end].to_vec()),
                    ascii,
                )))
            }
            UnitStorage::Wide(units) => Self::from_units(&units[start..end]),
        }
    }

    /// Repeats this string `count` times, preserving exact encoding invariants.
    #[must_use]
    pub fn repeat_units(&self, count: usize) -> Self {
        if count == 0 || self.is_empty() {
            return Self::default();
        }
        if count == 1 {
            return self.clone();
        }
        match &self.0.units {
            UnitStorage::Latin1(bytes) => Self(HeapRc::new(StringData::from_storage(
                UnitStorage::Latin1(bytes.repeat(count)),
                self.0.ascii_state(),
            ))),
            UnitStorage::Wide(units) => Self(HeapRc::new(StringData::from_storage(
                UnitStorage::Wide(units.repeat(count)),
                ASCII_NO,
            ))),
        }
    }

    /// Reports whether every code unit is ASCII (`<= 0x7F`), memoizing on first scan.
    #[inline]
    #[must_use]
    pub fn is_ascii(&self) -> bool {
        match self.0.ascii_state() {
            ASCII_YES => true,
            ASCII_NO => false,
            _ => match &self.0.units {
                UnitStorage::Latin1(bytes) => {
                    #[cfg(test)]
                    self.0.ascii_scans.set(self.0.ascii_scans.get() + 1);
                    let ascii = bytes.is_ascii();
                    self.0
                        .set_ascii_state(if ascii { ASCII_YES } else { ASCII_NO });
                    ascii
                }
                UnitStorage::Wide(_) => {
                    self.0.set_ascii_state(ASCII_NO);
                    false
                }
            },
        }
    }

    #[cfg(test)]
    pub(crate) fn ascii_scan_count(&self) -> usize {
        self.0.ascii_scans.get()
    }

    /// Zero-copy `&str` borrow when this string is ASCII (`<= 0x7F`).
    #[inline]
    #[must_use]
    pub fn as_ascii(&self) -> Option<&str> {
        if !self.is_ascii() {
            return None;
        }
        match &self.0.units {
            UnitStorage::Latin1(bytes) => std::str::from_utf8(bytes).ok(),
            UnitStorage::Wide(_) => None,
        }
    }

    /// Compares directly against a Latin-1 byte slice without UTF-8 validation
    /// or allocation.
    #[inline]
    #[must_use]
    pub(crate) fn eq_latin1(&self, other: &[u8]) -> bool {
        match &self.0.units {
            UnitStorage::Latin1(bytes) => bytes.as_slice() == other,
            UnitStorage::Wide(_) => false,
        }
    }

    /// Compares against a Rust UTF-8 `&str` without allocating.
    #[inline]
    #[must_use]
    pub fn eq_str(&self, other: &str) -> bool {
        if other.len() < self.len_units() {
            return false;
        }
        if other.is_ascii() {
            return match &self.0.units {
                UnitStorage::Latin1(bytes) => bytes.as_slice() == other.as_bytes(),
                UnitStorage::Wide(_) => false,
            };
        }
        if self.0.ascii_state() == ASCII_YES {
            return false;
        }
        self.code_units_iter().eq(other.encode_utf16())
    }

    /// Whether any code unit equals the ASCII byte `needle`.
    #[inline]
    #[must_use]
    pub fn contains_ascii(&self, needle: u8) -> bool {
        debug_assert!(needle.is_ascii());
        match &self.0.units {
            UnitStorage::Latin1(bytes) => bytes.contains(&needle),
            UnitStorage::Wide(units) => units.contains(&u16::from(needle)),
        }
    }

    /// Converts to host UTF-8, recombining surrogate pairs and replacing isolated
    /// surrogates with `U+FFFD`.
    #[must_use]
    pub fn to_utf8_lossy(&self) -> String {
        if let Some(ascii) = self.as_ascii() {
            return ascii.to_owned();
        }
        match &self.0.units {
            UnitStorage::Latin1(bytes) => bytes.iter().map(|&b| char::from(b)).collect(),
            UnitStorage::Wide(units) => char::decode_utf16(units.iter().copied())
                .map(|decoded| decoded.unwrap_or(char::REPLACEMENT_CHARACTER))
                .collect(),
        }
    }

    /// Converts to host UTF-8 if well-formed, or returns `Err(unpaired_surrogate)`.
    pub fn to_utf8_strict(&self) -> Result<String, u16> {
        if let Some(ascii) = self.as_ascii() {
            return Ok(ascii.to_owned());
        }
        match &self.0.units {
            UnitStorage::Latin1(bytes) => Ok(bytes.iter().map(|&b| char::from(b)).collect()),
            UnitStorage::Wide(units) => char::decode_utf16(units.iter().copied())
                .map(|decoded| decoded.map_err(|err| err.unpaired_surrogate()))
                .collect(),
        }
    }

    /// `IsStringWellFormedUnicode`: true iff no isolated surrogates appear.
    #[must_use]
    pub fn is_well_formed(&self) -> bool {
        match &self.0.units {
            UnitStorage::Latin1(_) => true,
            UnitStorage::Wide(units) => {
                let mut index = 0;
                while index < units.len() {
                    let unit = units[index];
                    if (0xD800..=0xDBFF).contains(&unit) {
                        if !units
                            .get(index + 1)
                            .is_some_and(|next| (0xDC00..=0xDFFF).contains(next))
                        {
                            return false;
                        }
                        index += 2;
                    } else if (0xDC00..=0xDFFF).contains(&unit) {
                        return false;
                    } else {
                        index += 1;
                    }
                }
                true
            }
        }
    }

    /// `String.prototype.toWellFormed`: replaces isolated surrogates with `U+FFFD`,
    /// returning a shared clone when already well-formed.
    #[must_use]
    pub fn to_well_formed(&self) -> Self {
        if self.is_well_formed() {
            return self.clone();
        }
        let UnitStorage::Wide(units) = &self.0.units else {
            return self.clone();
        };
        let mut out = Vec::with_capacity(units.len());
        let mut index = 0;
        while index < units.len() {
            let unit = units[index];
            if (0xD800..=0xDBFF).contains(&unit) {
                if let Some(&next) = units.get(index + 1)
                    && (0xDC00..=0xDFFF).contains(&next)
                {
                    out.push(unit);
                    out.push(next);
                    index += 2;
                } else {
                    out.push(0xFFFD);
                    index += 1;
                }
            } else if (0xDC00..=0xDFFF).contains(&unit) {
                out.push(0xFFFD);
                index += 1;
            } else {
                out.push(unit);
                index += 1;
            }
        }
        Self::from_u16_vec(out)
    }

    /// Iterates the UTF-16 code units without allocating.
    #[inline]
    pub fn code_units_iter(&self) -> CodeUnitsIter<'_> {
        self.units().iter()
    }

    /// Materializes a fresh `Vec<u16>` of all code units.
    #[must_use]
    pub fn to_code_units(&self) -> Vec<u16> {
        match &self.0.units {
            UnitStorage::Latin1(bytes) => bytes.iter().map(|&b| u16::from(b)).collect(),
            UnitStorage::Wide(units) => units.clone(),
        }
    }

    /// Concatenates a slice of [`JsString`]s into one canonical [`JsString`].
    #[must_use]
    pub fn concat_all(parts: &[Self]) -> Self {
        match parts {
            [] => Self::default(),
            [only] => only.clone(),
            parts => {
                let total_len = parts.iter().map(Self::len_units).sum();
                let mut builder = JsStringBuilder::with_capacity(total_len);
                for part in parts {
                    builder.push_js_string(part);
                }
                builder.finish()
            }
        }
    }

    /// COW in-place append of `suffix`, cloning the backing buffer if shared and
    /// upgrading `Latin1 -> Wide` in place when `suffix` is `Wide`.
    pub fn append_in_place(&mut self, suffix: &Self) {
        if suffix.is_empty() {
            return;
        }
        // Handle `s.append_in_place(&s)` safely by cloning the Rc handle (O(1))
        // before `Rc::make_mut` detaches `self.0`.
        let suffix = suffix.clone();
        let prev_ascii = self.0.ascii_state();
        let suffix_ascii = suffix.0.ascii_state();
        let data = HeapRc::make_mut(&mut self.0);
        let next_ascii = match (&data.units, &suffix.0.units) {
            (UnitStorage::Latin1(_), UnitStorage::Latin1(_)) => match (prev_ascii, suffix_ascii) {
                (ASCII_YES, ASCII_YES) => ASCII_YES,
                (ASCII_NO, _) | (_, ASCII_NO) => ASCII_NO,
                _ => ASCII_UNKNOWN,
            },
            _ => ASCII_NO,
        };
        data.invalidate_on_mutate(next_ascii);
        match (&mut data.units, &suffix.0.units) {
            (UnitStorage::Latin1(dst), UnitStorage::Latin1(src)) => {
                dst.extend_from_slice(src);
            }
            (UnitStorage::Wide(dst), UnitStorage::Wide(src)) => {
                dst.extend_from_slice(src);
            }
            (UnitStorage::Wide(dst), UnitStorage::Latin1(src)) => {
                dst.extend(src.iter().map(|&b| u16::from(b)));
            }
            (UnitStorage::Latin1(_), UnitStorage::Wide(src)) => {
                data.units.upgrade_to_wide(src.len()).extend_from_slice(src);
            }
        }
    }

    /// COW in-place append of host UTF-8 scalar text `suffix`.
    pub fn append_str_in_place(&mut self, suffix: &str) {
        if suffix.is_empty() {
            return;
        }
        let prev_ascii = self.0.ascii_state();
        let data = HeapRc::make_mut(&mut self.0);
        if suffix.is_ascii() {
            let next_ascii = match (&data.units, prev_ascii) {
                (UnitStorage::Latin1(_), ASCII_YES) => ASCII_YES,
                (UnitStorage::Latin1(_), ASCII_NO) => ASCII_NO,
                (UnitStorage::Latin1(_), _) => ASCII_UNKNOWN,
                (UnitStorage::Wide(_), _) => ASCII_NO,
            };
            data.invalidate_on_mutate(next_ascii);
            match &mut data.units {
                UnitStorage::Latin1(dst) => dst.extend_from_slice(suffix.as_bytes()),
                UnitStorage::Wide(dst) => dst.extend(suffix.bytes().map(u16::from)),
            }
            return;
        }
        data.invalidate_on_mutate(ASCII_NO);
        match &mut data.units {
            UnitStorage::Latin1(dst) => {
                if suffix.chars().all(|ch| (ch as u32) <= 0xFF) {
                    dst.extend(suffix.chars().map(|ch| ch as u8));
                } else {
                    data.units
                        .upgrade_to_wide(suffix.len())
                        .extend(suffix.encode_utf16());
                }
            }
            UnitStorage::Wide(dst) => {
                dst.extend(suffix.encode_utf16());
            }
        }
    }

    /// COW in-place append of known-ASCII bytes without scanning for UTF-8 validity.
    pub(crate) fn append_ascii_bytes_in_place(&mut self, suffix: &[u8]) {
        debug_assert!(suffix.is_ascii());
        if suffix.is_empty() {
            return;
        }
        let prev_ascii = self.0.ascii_state();
        let data = HeapRc::make_mut(&mut self.0);
        let next_ascii = match (&data.units, prev_ascii) {
            (UnitStorage::Latin1(_), ASCII_YES) => ASCII_YES,
            (UnitStorage::Latin1(_), ASCII_NO) => ASCII_NO,
            (UnitStorage::Latin1(_), _) => ASCII_UNKNOWN,
            (UnitStorage::Wide(_), _) => ASCII_NO,
        };
        data.invalidate_on_mutate(next_ascii);
        match &mut data.units {
            UnitStorage::Latin1(dst) => dst.extend_from_slice(suffix),
            UnitStorage::Wide(dst) => dst.extend(suffix.iter().copied().map(u16::from)),
        }
    }

    #[cfg(test)]
    pub(crate) fn allocation_addr(&self) -> usize {
        HeapRc::as_ptr(&self.0) as usize
    }

    /// Pre-populates this string's cached `KeyId` when constructed inside an
    /// `AtomDomain`'s `KeyRecord`. Stores only a weak domain anchor, creating
    /// no reference cycle.
    #[inline]
    pub(crate) fn pre_populate_key_cache(
        &self,
        domain: &crate::property::atom::AtomDomain,
        id: crate::property::atom::KeyId,
    ) {
        self.store_present_cache(domain, id);
    }

    #[inline]
    fn store_present_cache(
        &self,
        domain: &crate::property::atom::AtomDomain,
        id: crate::property::atom::KeyId,
    ) {
        debug_assert_ne!(id.get(), KEY_ID_ABSENT);
        let recycle_gen = domain.key_recycle_gen();
        if recycle_gen >= KEY_GEN_MASK {
            return;
        }
        // Clear `key_domain` before swapping `key_owner` so `key_domain` never
        // observes a domain whose `WeakAtomDomain` is not live in `key_owner`.
        self.0.key_domain.set(0);
        *self.0.key_owner.borrow_mut() = Some(domain.downgrade());
        self.0.key_id.set(id.get());
        self.0.set_key_gen(recycle_gen);
        self.0.key_domain.set(domain.identity_ptr());
    }

    #[inline]
    fn store_absent_cache(&self, domain: &crate::property::atom::AtomDomain) {
        let intern_gen = domain.intern_gen();
        if intern_gen >= KEY_GEN_MASK {
            return;
        }
        self.0.key_domain.set(0);
        *self.0.key_owner.borrow_mut() = Some(domain.downgrade());
        self.0.key_id.set(KEY_ID_ABSENT);
        self.0.set_key_gen(intern_gen);
        self.0.key_domain.set(domain.identity_ptr());
    }

    /// Lock-free (`Cell`-only) lookup of this string's `KeyId` in `domain`.
    ///
    /// On hit (present or absent), performs zero `RefCell` borrows, zero
    /// `Weak::upgrade()` calls, zero `Rc` refcount traffic, and zero `AtomTable`
    /// probes. Sound because `key_owner` pins `domain`'s allocation address via
    /// `WeakAtomDomain`, `key_recycle_gen` guards live-id reassignment, and
    /// `intern_gen` guards negative (`Absent`) entries.
    #[inline(always)]
    pub(crate) fn property_key_id(
        &self,
        domain: &crate::property::atom::AtomDomain,
    ) -> Option<crate::property::atom::KeyId> {
        if self.0.key_domain.get() == domain.identity_ptr() {
            let raw = self.0.key_id.get();
            if raw != KEY_ID_ABSENT {
                if self.0.key_gen() == domain.key_recycle_gen() {
                    return crate::property::atom::KeyId::from_raw(raw);
                }
            } else if self.0.key_gen() == domain.intern_gen() {
                return None;
            }
        }
        self.property_key_id_miss(domain)
    }

    #[cold]
    #[inline(never)]
    fn property_key_id_miss(
        &self,
        domain: &crate::property::atom::AtomDomain,
    ) -> Option<crate::property::atom::KeyId> {
        let Some(key) = domain.find_js_string(self) else {
            self.store_absent_cache(domain);
            return None;
        };
        let id = key.id();
        self.store_present_cache(domain, id);
        Some(id)
    }

    /// Memoized non-owning lease for a computed string property key. Reads never
    /// intern or pin dead atoms; COW mutation clears this metadata and foreign
    /// domains cannot hit.
    #[inline(always)]
    pub(crate) fn property_key_lease(
        &self,
        domain: &crate::property::atom::AtomDomain,
    ) -> Option<crate::property::atom::KeyLease> {
        if self.0.key_domain.get() == domain.identity_ptr() {
            let raw = self.0.key_id.get();
            if raw != KEY_ID_ABSENT {
                if self.0.key_gen() == domain.key_recycle_gen()
                    && let Some(id) = crate::property::atom::KeyId::from_raw(raw)
                {
                    if let Some(lease) = domain.lease_by_id(id) {
                        return Some(lease);
                    }
                    // The atom died and has not yet been recycled, so it cannot
                    // currently exist in `domain`.
                    return None;
                }
            } else if self.0.key_gen() == domain.intern_gen() {
                return None;
            }
        }
        self.property_key_lease_miss(domain)
    }

    #[cold]
    #[inline(never)]
    fn property_key_lease_miss(
        &self,
        domain: &crate::property::atom::AtomDomain,
    ) -> Option<crate::property::atom::KeyLease> {
        let Some(key) = domain.find_js_string(self) else {
            self.store_absent_cache(domain);
            return None;
        };
        self.store_present_cache(domain, key.id());
        Some(key)
    }

    /// Memoized interning lease for write/define paths. Reuses an already-live
    /// lease in `domain` without probing the hash table, and stores a non-owning
    /// weak domain anchor + cached `KeyId` on miss.
    #[inline(always)]
    pub(crate) fn intern_property_key_lease(
        &self,
        domain: &crate::property::atom::AtomDomain,
    ) -> crate::property::atom::KeyLease {
        if self.0.key_domain.get() == domain.identity_ptr() {
            let raw = self.0.key_id.get();
            if raw != 0
                && raw != KEY_ID_ABSENT
                && self.0.key_gen() == domain.key_recycle_gen()
                && let Some(id) = crate::property::atom::KeyId::from_raw(raw)
                && let Some(lease) = domain.lease_by_id(id)
            {
                return lease;
            }
        }
        self.intern_property_key_lease_miss(domain)
    }

    #[cold]
    #[inline(never)]
    fn intern_property_key_lease_miss(
        &self,
        domain: &crate::property::atom::AtomDomain,
    ) -> crate::property::atom::KeyLease {
        let key = domain.intern_js_string(self);
        self.store_present_cache(domain, key.id());
        key
    }

    /// Reports whether two values share one backing allocation.
    #[inline]
    #[must_use]
    pub fn ptr_eq(left: &Self, right: &Self) -> bool {
        HeapRc::ptr_eq(&left.0, &right.0)
    }

    /// Reports whether this handle is the sole owner of its buffer.
    #[inline]
    #[must_use]
    pub fn is_unique(&self) -> bool {
        HeapRc::strong_count(&self.0) == 1 && HeapRc::weak_count(&self.0) == 0
    }
}

impl Default for JsString {
    #[inline]
    fn default() -> Self {
        Self(HeapRc::new(StringData::from_storage(
            UnitStorage::Latin1(Vec::new()),
            ASCII_YES,
        )))
    }
}

impl From<String> for JsString {
    #[inline]
    fn from(text: String) -> Self {
        Self::from_utf8_string(text)
    }
}

impl From<&str> for JsString {
    #[inline]
    fn from(text: &str) -> Self {
        Self::from_utf8_str(text)
    }
}

impl From<&String> for JsString {
    #[inline]
    fn from(text: &String) -> Self {
        Self::from_utf8_str(text)
    }
}

impl From<std::borrow::Cow<'_, str>> for JsString {
    #[inline]
    fn from(text: std::borrow::Cow<'_, str>) -> Self {
        match text {
            std::borrow::Cow::Borrowed(s) => Self::from_utf8_str(s),
            std::borrow::Cow::Owned(s) => Self::from_utf8_string(s),
        }
    }
}

impl From<Rc<str>> for JsString {
    #[inline]
    fn from(text: Rc<str>) -> Self {
        Self::from_utf8_str(&text)
    }
}

impl From<&Rc<str>> for JsString {
    #[inline]
    fn from(text: &Rc<str>) -> Self {
        Self::from_utf8_str(text)
    }
}

impl From<char> for JsString {
    #[inline]
    fn from(value: char) -> Self {
        Self::from_code_point(value as u32)
    }
}

impl JsString {
    /// Equality check for two distinct `JsString` heap allocations: skips the
    /// redundant `ptr_eq` check, prioritizes the common Latin-1 path, rejects on
    /// length mismatch, and fast-rejects on the first byte before `memcmp`.
    #[cfg(not(feature = "portable-value"))]
    #[inline]
    pub(crate) fn eq_distinct(&self, other: &Self) -> bool {
        match (&self.0.units, &other.0.units) {
            (UnitStorage::Latin1(a), UnitStorage::Latin1(b)) => {
                if a.len() != b.len() {
                    return false;
                }
                if a.is_empty() {
                    return true;
                }
                if a[0] != b[0] {
                    return false;
                }
                a == b
            }
            (UnitStorage::Wide(a), UnitStorage::Wide(b)) => a == b,
            _ => false,
        }
    }
}

impl PartialEq for JsString {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        if HeapRc::ptr_eq(&self.0, &other.0) {
            return true;
        }
        match (&self.0.units, &other.0.units) {
            (UnitStorage::Latin1(a), UnitStorage::Latin1(b)) => a == b,
            (UnitStorage::Wide(a), UnitStorage::Wide(b)) => a == b,
            _ => false,
        }
    }
}

impl Eq for JsString {}

impl PartialEq<str> for JsString {
    #[inline]
    fn eq(&self, other: &str) -> bool {
        self.eq_str(other)
    }
}

impl PartialEq<&str> for JsString {
    #[inline]
    fn eq(&self, other: &&str) -> bool {
        self.eq_str(other)
    }
}

impl PartialEq<String> for JsString {
    #[inline]
    fn eq(&self, other: &String) -> bool {
        self.eq_str(other)
    }
}

impl PartialOrd for JsString {
    #[inline]
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for JsString {
    #[inline]
    fn cmp(&self, other: &Self) -> Ordering {
        if HeapRc::ptr_eq(&self.0, &other.0) {
            return Ordering::Equal;
        }
        match (&self.0.units, &other.0.units) {
            (UnitStorage::Latin1(a), UnitStorage::Latin1(b)) => a.cmp(b),
            (UnitStorage::Wide(a), UnitStorage::Wide(b)) => a.cmp(b),
            (UnitStorage::Latin1(a), UnitStorage::Wide(b)) => {
                a.iter().map(|&x| u16::from(x)).cmp(b.iter().copied())
            }
            (UnitStorage::Wide(a), UnitStorage::Latin1(b)) => {
                a.iter().copied().cmp(b.iter().map(|&x| u16::from(x)))
            }
        }
    }
}

impl Hash for JsString {
    #[inline]
    fn hash<H: Hasher>(&self, state: &mut H) {
        match &self.0.units {
            UnitStorage::Latin1(bytes) => {
                state.write_u8(0);
                state.write(bytes);
            }
            UnitStorage::Wide(units) => {
                state.write_u8(1);
                state.write_usize(units.len());
                let mut rest = units.as_slice();
                while let Some((chunk, tail)) = rest.split_first_chunk::<4>() {
                    let word = u64::from(chunk[0])
                        | (u64::from(chunk[1]) << 16)
                        | (u64::from(chunk[2]) << 32)
                        | (u64::from(chunk[3]) << 48);
                    state.write_u64(word);
                    rest = tail;
                }
                for &unit in rest {
                    state.write_u16(unit);
                }
            }
        }
    }
}

impl fmt::Display for JsString {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        if let Some(ascii) = self.as_ascii() {
            return formatter.write_str(ascii);
        }
        formatter.write_str(&self.to_utf8_lossy())
    }
}

#[cfg(all(target_pointer_width = "64", not(test)))]
const _: () = {
    assert!(std::mem::size_of::<UnitStorage>() == 32);
    // 64 B `StringData` + 16 B `HeapHeader` = 80 B, staying in the exact same
    // 80 B allocator size class as the prior 56 B layout.
    assert!(std::mem::size_of::<StringData>() == 64);
};

#[cfg(test)]
#[path = "js_string_tests.rs"]
mod tests;
