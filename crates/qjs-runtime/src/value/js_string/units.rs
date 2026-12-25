use super::JsString;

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
