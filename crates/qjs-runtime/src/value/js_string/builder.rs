use std::fmt;

use super::super::heap_rc::HeapRc;
use super::{ASCII_NO, ASCII_UNKNOWN, ASCII_YES, JsString, StringData, StringUnits, UnitStorage};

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
