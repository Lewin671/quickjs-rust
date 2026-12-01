//! The positions a match can begin at.

use super::escapes::PropertyCache;
use super::fast_scan::{SimpleAtom, simple_atom_matcher};
use super::groups::{GroupKind, closing_group, group_alternatives, group_kind};
use super::{MatchOptions, atom_end, quantifier};
use crate::value::StringUnits;

pub(super) struct StartFilter {
    atom_pcs: Vec<usize>,
    at_input_start: bool,
    ascii: u128,
}

impl StartFilter {
    pub(super) fn analyze(
        pattern: &[u32],
        alternatives: &[(usize, usize)],
        properties: &PropertyCache,
        options: MatchOptions,
    ) -> Option<Self> {
        let mut filter = Self {
            atom_pcs: Vec::new(),
            at_input_start: false,
            ascii: 0,
        };
        for &(start, end) in alternatives {
            if !filter.add_sequence(pattern, start, end, properties, options, 0) {
                return None;
            }
        }
        let atoms = filter.atoms(pattern, properties, options);
        for code in 0..128_u8 {
            let buf = [code];
            let text = StringUnits::Latin1(&buf);
            if atoms
                .iter()
                .any(|atom| atom.step(text, 0, properties, options).is_some())
            {
                filter.ascii |= 1 << code;
            }
        }
        Some(filter)
    }

    fn add_sequence(
        &mut self,
        pattern: &[u32],
        mut pc: usize,
        end: usize,
        properties: &PropertyCache,
        options: MatchOptions,
        depth: usize,
    ) -> bool {
        if depth > super::MAX_MATCHER_RECURSION {
            return false;
        }
        while pc < end {
            match pattern[pc] {
                0x005E => {
                    if options.multiline {
                        return false;
                    }
                    self.at_input_start = true;
                    return true;
                }
                0x0028 => {
                    let body = match group_kind(pattern, pc) {
                        GroupKind::Capturing => pc + 1,
                        GroupKind::NonCapturing => pc + 3,
                        GroupKind::Named { body_offset } => pc + body_offset,
                        GroupKind::Lookahead { .. } | GroupKind::Lookbehind { .. } => {
                            return false;
                        }
                    };
                    let Some(close) = closing_group(pattern, pc) else {
                        return false;
                    };
                    if quantifier(pattern, close + 1).min == 0 {
                        return false;
                    }
                    return group_alternatives(pattern, body, close).all(|(start, end)| {
                        self.add_sequence(pattern, start, end, properties, options, depth + 1)
                    });
                }
                0x005C if matches!(pattern.get(pc + 1).copied(), Some(0x0062 | 0x0042)) => {
                    return false;
                }
                _ => {
                    let Some(next) = atom_end(pattern, pc, properties, options.unicode) else {
                        return false;
                    };
                    match simple_atom_matcher(pattern, pc, properties, options) {
                        None | Some(SimpleAtom::Property(_)) => return false,
                        Some(_) => {}
                    }
                    self.atom_pcs.push(pc);
                    let quantifier = quantifier(pattern, next);
                    if quantifier.min > 0 {
                        return true;
                    }
                    pc = quantifier.next_pc;
                }
            }
        }
        false
    }

    pub(super) fn atoms<'p>(
        &self,
        pattern: &'p [u32],
        properties: &PropertyCache,
        options: MatchOptions,
    ) -> Vec<SimpleAtom<'p>> {
        self.atom_pcs
            .iter()
            .filter_map(|&pc| simple_atom_matcher(pattern, pc, properties, options))
            .collect()
    }

    #[inline]
    pub(super) fn admits(
        &self,
        atoms: &[SimpleAtom<'_>],
        text: StringUnits<'_>,
        start: usize,
        properties: &PropertyCache,
        options: MatchOptions,
    ) -> bool {
        if self.at_input_start && start == 0 {
            return true;
        }
        match text.unit_at(start) {
            Some(unit) if unit < 128 => self.ascii & (1 << unit) != 0,
            Some(_) => atoms
                .iter()
                .any(|atom| atom.step(text, start, properties, options).is_some()),
            None => false,
        }
    }
}
