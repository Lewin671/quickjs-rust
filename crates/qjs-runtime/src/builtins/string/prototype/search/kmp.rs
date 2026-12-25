//! Linear-time KMP code-unit search directly over [`StringUnits`] (`&[u8]` / `&[u16]`).
//! Prefix links are built once per needle and reused across disjoint matches.

use crate::{JsString, StringUnits};

pub(super) struct UnitPattern {
    pub(super) units: Vec<u16>,
    prefix: Vec<usize>,
    #[cfg(test)]
    comparisons: std::cell::Cell<usize>,
}

impl UnitPattern {
    pub(super) fn from_js_string(search: &JsString) -> Self {
        Self::from_units(search.to_code_units())
    }

    pub(super) fn from_units(units: Vec<u16>) -> Self {
        let mut prefix = vec![0; units.len()];
        let mut matched = 0;
        for index in 1..units.len() {
            while matched > 0 && units[index] != units[matched] {
                matched = prefix[matched - 1];
            }
            if units[index] == units[matched] {
                matched += 1;
            }
            prefix[index] = matched;
        }
        Self {
            units,
            prefix,
            #[cfg(test)]
            comparisons: std::cell::Cell::new(0),
        }
    }

    pub(super) fn find_in_units(
        &self,
        input: StringUnits<'_>,
        start: usize,
        last: bool,
    ) -> Option<usize> {
        if self.units.is_empty() {
            return (start <= input.len()).then_some(if last { input.len() } else { start });
        }
        if start > input.len() {
            return None;
        }
        match input.subslice(start, input.len()) {
            StringUnits::Latin1(bytes) => {
                self.scan_iter(bytes.iter().map(|&b| u16::from(b)), start, last)
            }
            StringUnits::Wide(units) => self.scan_iter(units.iter().copied(), start, last),
        }
    }

    fn scan_iter(
        &self,
        iter: impl Iterator<Item = u16>,
        start: usize,
        last: bool,
    ) -> Option<usize> {
        let mut matched = 0;
        let mut found = None;
        for (offset, unit) in iter.enumerate() {
            loop {
                #[cfg(test)]
                self.comparisons.set(self.comparisons.get() + 1);
                if unit == self.units[matched] {
                    matched += 1;
                    break;
                }
                if matched == 0 {
                    break;
                }
                matched = self.prefix[matched - 1];
            }
            if matched == self.units.len() {
                found = Some(start + offset + 1 - matched);
                if !last {
                    return found;
                }
                matched = self.prefix[matched - 1];
            }
        }
        found
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeated_prefix_search_work_is_linear() {
        for size in [100_000, 200_000] {
            let input = vec![0xD800_u16; size];
            for length in [10, 1000] {
                let mut needle = vec![0xD800; length];
                needle.push(0xDC01);
                let pattern = UnitPattern::from_units(needle);
                for last in [false, true] {
                    pattern.comparisons.set(0);
                    assert_eq!(
                        pattern.find_in_units(StringUnits::Wide(&input), 0, last),
                        None
                    );
                    assert!(pattern.comparisons.get() <= 2 * size);
                }
            }
        }
    }

    #[test]
    fn reverse_search_keeps_overlapping_matches() {
        let pattern = UnitPattern::from_js_string(&JsString::from("aba"));
        assert_eq!(
            pattern.find_in_units(StringUnits::Latin1(b"ababa"), 0, true),
            Some(2)
        );
    }
}
