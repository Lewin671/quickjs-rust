use std::cmp::Ordering;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::rc::Rc;

use super::super::heap_rc::HeapRc;
use super::{
    ASCII_NO, ASCII_UNKNOWN, ASCII_YES, CodeUnitsIter, JsString, JsStringBuilder, StringData,
    UnitStorage,
};

impl JsString {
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
