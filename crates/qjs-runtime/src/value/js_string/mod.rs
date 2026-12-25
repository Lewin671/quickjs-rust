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
use std::fmt;

use super::heap_rc::{HeapRc, HeapWeak};

mod builder;
mod key_cache;
mod ops;
mod units;

pub(crate) use builder::JsStringBuilder;
pub use units::{CodeUnitsIter, StringUnits};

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

#[cfg(all(target_pointer_width = "64", not(test)))]
const _: () = {
    assert!(std::mem::size_of::<UnitStorage>() == 32);
    // 64 B `StringData` + 16 B `HeapHeader` = 80 B, staying in the exact same
    // 80 B allocator size class as the prior 56 B layout.
    assert!(std::mem::size_of::<StringData>() == 64);
};

#[cfg(test)]
#[path = "../js_string_tests.rs"]
mod tests;
