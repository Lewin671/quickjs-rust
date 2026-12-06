//! Single-pass ECMAScript RegExp compiler: pattern -> AST -> compact bytecode,
//! pre-compiled `CompiledClass` tables, `SearchHint` FIRST-set dataflow, and
//! statically verified register-stack depth.

use std::collections::HashMap;

use qjs_unicode::{self as unicode, normalize_ranges, regexp_canonicalize};

use super::bytecode::{
    CompiledClass, CompiledRegexp, DIGIT_RANGES, LINE_TERMINATOR_RANGES, NonAsciiSet,
    RGI_EMOJI_COMPONENT_RANGES, ReOp, RegExpFlags, SearchHint, SimpleRepeatAtom, WHITESPACE_RANGES,
    WORD_RANGES, invert_ranges, property_set_to_ranges, write_i32,
};
use super::validation::pattern_units;
use crate::value::JsStringBuilder;
use crate::{JsString, RuntimeError};

const MAX_COMPILE_DEPTH: usize = 512;
const MAX_BYTECODE_BYTES: usize = 1 << 20;
const MAX_REG_STACK: u16 = 1024;
const MAX_CAPTURES: usize = 65_535;

/// Compiles a validated RegExp pattern and compile-time flags into an immutable
/// `CompiledRegexp`.
pub(crate) fn compile(
    source: &JsString,
    flags: RegExpFlags,
) -> Result<CompiledRegexp, RuntimeError> {
    let pattern = pattern_units(source, flags.unicode_mode());
    let group_scan = scan_groups(&pattern, flags.unicode_sets())?;
    let mut parser = Parser {
        pattern: &pattern,
        pos: 0,
        flags,
        total_captures: group_scan.total_captures,
        named_groups: &group_scan.named_groups,
        next_capture: 0,
    };
    let ast = parser.parse_disjunction(0)?;
    let search_hint = compute_search_hint(&ast, flags);

    let mut emitter = Emitter {
        code: Vec::with_capacity(pattern.len().saturating_mul(2).max(16)),
        classes: Vec::new(),
        ascii_literals: Vec::new(),
        flags,
    };
    emitter.emit(&ast, false)?;
    emitter.emit_op(ReOp::Match)?;

    let max_reg_stack = compute_max_reg_stack(&emitter.code)?;
    let group_names = if group_scan.has_named_groups {
        group_scan.group_names.into_boxed_slice()
    } else {
        Box::default()
    };

    Ok(CompiledRegexp {
        code: emitter.code.into_boxed_slice(),
        classes: emitter.classes.into_boxed_slice(),
        ascii_literals: emitter.ascii_literals.into_boxed_slice(),
        capture_count: group_scan.total_captures as u16,
        max_reg_stack,
        flags,
        group_names,
        search_hint,
    })
}

struct GroupScan {
    total_captures: usize,
    group_names: Vec<Option<JsString>>,
    named_groups: HashMap<JsString, u16>,
    has_named_groups: bool,
}

fn scan_groups(pattern: &[u32], unicode_sets: bool) -> Result<GroupScan, RuntimeError> {
    let mut group_names = Vec::new();
    let mut named_groups = HashMap::new();
    let mut has_named_groups = false;
    let mut i = 0usize;
    let mut class_depth = 0usize;

    while i < pattern.len() {
        let cp = pattern[i];
        if cp == u('\\') {
            i = (i + 2).min(pattern.len());
            continue;
        }
        if cp == u('[') {
            if class_depth == 0 || unicode_sets {
                class_depth += 1;
            }
            i += 1;
            continue;
        }
        if cp == u(']') {
            class_depth = class_depth.saturating_sub(1);
            i += 1;
            continue;
        }
        if class_depth == 0 && cp == u('(') {
            if pattern.get(i + 1) == Some(&u('?')) {
                match pattern.get(i + 2).copied() {
                    Some(0x003A | 0x003D | 0x0021) => {
                        // (?: (?= (?!
                        i += 3;
                        continue;
                    }
                    Some(0x003C)
                        if matches!(pattern.get(i + 3).copied(), Some(0x003D | 0x0021)) =>
                    {
                        // (?<= (?<!
                        i += 4;
                        continue;
                    }
                    Some(0x003C) => {
                        if let Some((name, gt_pos)) = decode_group_name(pattern, i + 3) {
                            let slot = group_names.len();
                            if slot >= MAX_CAPTURES {
                                return Err(compile_error("too many capturing groups"));
                            }
                            has_named_groups = true;
                            named_groups.insert(name.clone(), slot as u16);
                            group_names.push(Some(name));
                            i = gt_pos + 1;
                            continue;
                        }
                    }
                    _ => {}
                }
            }
            if group_names.len() >= MAX_CAPTURES {
                return Err(compile_error("too many capturing groups"));
            }
            group_names.push(None);
        }
        i += 1;
    }

    Ok(GroupScan {
        total_captures: group_names.len(),
        group_names,
        named_groups,
        has_named_groups,
    })
}

enum Node {
    Empty,
    Seq(Vec<Node>),
    Alt(Vec<Node>),
    Char(u32),
    Dot,
    Class(CompiledClass),
    LineStart,
    LineEnd,
    WordBoundary {
        negated: bool,
    },
    Backref(u16),
    Group {
        capture: Option<u16>,
        body: Box<Node>,
    },
    Lookaround {
        behind: bool,
        positive: bool,
        body: Box<Node>,
    },
    Repeat {
        body: Box<Node>,
        min: u32,
        max: Option<u32>,
        greedy: bool,
    },
}

struct Parser<'a> {
    pattern: &'a [u32],
    pos: usize,
    flags: RegExpFlags,
    total_captures: usize,
    named_groups: &'a HashMap<JsString, u16>,
    next_capture: usize,
}

impl<'a> Parser<'a> {
    fn parse_disjunction(&mut self, depth: usize) -> Result<Node, RuntimeError> {
        if depth > MAX_COMPILE_DEPTH {
            return Err(compile_error(
                "regular expression group nesting depth exceeded",
            ));
        }
        let first = self.parse_alternative(depth)?;
        if self.peek() != Some(u('|')) {
            return Ok(first);
        }
        let mut alts = vec![first];
        while self.peek() == Some(u('|')) {
            self.pos += 1;
            alts.push(self.parse_alternative(depth)?);
        }
        Ok(Node::Alt(alts))
    }

    fn parse_alternative(&mut self, depth: usize) -> Result<Node, RuntimeError> {
        let mut items = Vec::new();
        while let Some(cp) = self.peek() {
            if cp == u('|') || (cp == u(')') && depth > 0) {
                break;
            }
            let atom = self.parse_term(depth)?;
            items.push(atom);
        }
        Ok(match items.len() {
            0 => Node::Empty,
            1 => items.pop().expect("len == 1"),
            _ => Node::Seq(items),
        })
    }

    fn parse_term(&mut self, depth: usize) -> Result<Node, RuntimeError> {
        let cp = self.pattern[self.pos];
        let (node, quantifiable) = match cp {
            0x005E => {
                // ^
                self.pos += 1;
                (Node::LineStart, false)
            }
            0x0024 => {
                // $
                self.pos += 1;
                (Node::LineEnd, false)
            }
            0x002E => {
                // .
                self.pos += 1;
                (Node::Dot, true)
            }
            0x005B => {
                // [
                let cls = self.parse_char_class(depth)?;
                (Node::Class(cls), true)
            }
            0x0028 => {
                // (
                self.parse_group(depth)?
            }
            0x005C => {
                // \
                self.parse_escape()?
            }
            _ => {
                self.pos += 1;
                (Node::Char(cp), true)
            }
        };

        if quantifiable && let Some((min, max, greedy)) = self.try_parse_quantifier() {
            if min == 1 && max == Some(1) {
                return Ok(node);
            }
            return Ok(Node::Repeat {
                body: Box::new(node),
                min,
                max,
                greedy,
            });
        }
        Ok(node)
    }

    fn parse_group(&mut self, depth: usize) -> Result<(Node, bool), RuntimeError> {
        self.pos += 1; // skip '('
        let kind = if self.peek() == Some(u('?')) {
            match self.pattern.get(self.pos + 1).copied() {
                Some(0x003A) => {
                    self.pos += 2;
                    ParsedGroupKind::NonCapturing
                }
                Some(0x003D) => {
                    self.pos += 2;
                    ParsedGroupKind::Lookaround {
                        behind: false,
                        positive: true,
                    }
                }
                Some(0x0021) => {
                    self.pos += 2;
                    ParsedGroupKind::Lookaround {
                        behind: false,
                        positive: false,
                    }
                }
                Some(0x003C) => match self.pattern.get(self.pos + 2).copied() {
                    Some(0x003D) => {
                        self.pos += 3;
                        ParsedGroupKind::Lookaround {
                            behind: true,
                            positive: true,
                        }
                    }
                    Some(0x0021) => {
                        self.pos += 3;
                        ParsedGroupKind::Lookaround {
                            behind: true,
                            positive: false,
                        }
                    }
                    _ => {
                        if let Some((_, gt_pos)) = decode_group_name(self.pattern, self.pos + 2) {
                            let slot = self.next_capture as u16;
                            self.next_capture += 1;
                            self.pos = gt_pos + 1;
                            ParsedGroupKind::Capturing(slot)
                        } else {
                            let slot = self.next_capture as u16;
                            self.next_capture += 1;
                            ParsedGroupKind::Capturing(slot)
                        }
                    }
                },
                _ => {
                    let slot = self.next_capture as u16;
                    self.next_capture += 1;
                    ParsedGroupKind::Capturing(slot)
                }
            }
        } else {
            let slot = self.next_capture as u16;
            self.next_capture += 1;
            ParsedGroupKind::Capturing(slot)
        };

        let body = self.parse_disjunction(depth + 1)?;
        if self.peek() == Some(u(')')) {
            self.pos += 1;
        }
        match kind {
            ParsedGroupKind::NonCapturing => Ok((
                Node::Group {
                    capture: None,
                    body: Box::new(body),
                },
                true,
            )),
            ParsedGroupKind::Capturing(slot) => Ok((
                Node::Group {
                    capture: Some(slot),
                    body: Box::new(body),
                },
                true,
            )),
            ParsedGroupKind::Lookaround { behind, positive } => {
                // Annex B allows quantifying lookahead in non-Unicode mode.
                let quantifiable = !behind && !self.flags.unicode_mode();
                Ok((
                    Node::Lookaround {
                        behind,
                        positive,
                        body: Box::new(body),
                    },
                    quantifiable,
                ))
            }
        }
    }

    fn parse_escape(&mut self) -> Result<(Node, bool), RuntimeError> {
        let start = self.pos;
        let Some(&escaped) = self.pattern.get(start + 1) else {
            self.pos += 1;
            return Ok((Node::Char(u('\\')), true));
        };
        let unicode = self.flags.unicode_mode();
        let ignore_case = self.flags.ignore_case();

        match escaped {
            0x0062 => {
                // \b
                self.pos = start + 2;
                return Ok((Node::WordBoundary { negated: false }, false));
            }
            0x0042 => {
                // \B
                self.pos = start + 2;
                return Ok((Node::WordBoundary { negated: true }, false));
            }
            0x0064 | 0x0044 => {
                // \d \D
                self.pos = start + 2;
                let cls = CompiledClass::from_ranges(
                    DIGIT_RANGES.to_vec(),
                    escaped == 0x0044,
                    false,
                    unicode,
                );
                return Ok((Node::Class(cls), true));
            }
            0x0073 | 0x0053 => {
                // \s \S
                self.pos = start + 2;
                let cls = CompiledClass::from_ranges(
                    WHITESPACE_RANGES.to_vec(),
                    escaped == 0x0053,
                    false,
                    unicode,
                );
                return Ok((Node::Class(cls), true));
            }
            0x0077 | 0x0057 => {
                // \w \W (in i+u mode, fold closure includes 0x017F and 0x212A)
                self.pos = start + 2;
                let cls = CompiledClass::from_ranges(
                    WORD_RANGES.to_vec(),
                    escaped == 0x0057,
                    ignore_case && unicode,
                    unicode,
                );
                return Ok((Node::Class(cls), true));
            }
            0x0070 | 0x0050 if unicode => {
                if let Some((cls, next)) =
                    parse_property_escape_class(self.pattern, start, self.flags)
                {
                    self.pos = next;
                    return Ok((Node::Class(cls), true));
                }
            }
            0x006B if unicode || !self.named_groups.is_empty() => {
                if self.pattern.get(start + 2) == Some(&u('<'))
                    && let Some((name, gt_pos)) = decode_group_name(self.pattern, start + 3)
                    && let Some(&slot) = self.named_groups.get(&name)
                {
                    self.pos = gt_pos + 1;
                    return Ok((Node::Backref(slot), true));
                }
            }
            _ => {}
        }

        // Numeric backreference (\1..\N) vs legacy octal / \0
        if is_ascii_digit(escaped) {
            if escaped != u('0') {
                let mut end = start + 1;
                let mut val = 0usize;
                while let Some(d) = self.pattern.get(end).and_then(|&c| to_digit(c, 10)) {
                    val = val.saturating_mul(10).saturating_add(d as usize);
                    end += 1;
                }
                if val >= 1 && val <= self.total_captures {
                    self.pos = end;
                    return Ok((Node::Backref((val - 1) as u16), true));
                }
            }
            if !unicode {
                if let Some((oct, next)) = parse_legacy_octal(self.pattern, start) {
                    self.pos = next;
                    return Ok((Node::Char(oct), true));
                }
                self.pos = start + 2;
                return Ok((Node::Char(escaped), true));
            }
            // unicode mode: \0
            self.pos = start + 2;
            return Ok((Node::Char(0), true));
        }

        if let Some((val, next)) = parse_char_escape(self.pattern, start, unicode, false) {
            self.pos = next;
            return Ok((Node::Char(val), true));
        }

        self.pos = start + 2;
        Ok((Node::Char(control_escape_char(escaped)), true))
    }

    fn parse_char_class(&mut self, depth: usize) -> Result<CompiledClass, RuntimeError> {
        let unicode = self.flags.unicode_mode();
        let ignore_case = self.flags.ignore_case();
        let max_cp = if unicode { 0x10_FFFF } else { 0xFFFF };
        self.pos += 1; // skip '['
        let inverted = if self.peek() == Some(u('^')) {
            self.pos += 1;
            true
        } else {
            false
        };

        // Fast path for standalone `[^]` (matches any code unit / code point).
        if inverted && self.peek() == Some(u(']')) {
            self.pos += 1;
            return Ok(CompiledClass {
                ascii_mask: u128::MAX,
                non_ascii: NonAsciiSet::All,
            });
        }

        let mut ranges: Vec<(u32, u32)> = Vec::new();
        let mut set_op: Option<u32> = None; // for v-mode `&&` or `--`
        let mut pending_rhs = false;

        while let Some(cp) = self.peek() {
            if cp == u(']') {
                self.pos += 1;
                break;
            }
            if self.flags.unicode_sets()
                && !pending_rhs
                && self.pattern.get(self.pos + 1) == Some(&cp)
                && (cp == u('&') || cp == u('-'))
            {
                set_op = Some(cp);
                pending_rhs = true;
                self.pos += 2;
                continue;
            }

            let operand_ranges = if self.flags.unicode_sets() && cp == u('[') {
                if depth > MAX_COMPILE_DEPTH {
                    return Err(compile_error("regular expression nesting depth exceeded"));
                }
                let nested = self.parse_char_class(depth + 1)?;
                compiled_class_to_ranges(&nested, max_cp)
            } else {
                let first = self.parse_class_atom()?;
                if self.peek() == Some(u('-'))
                    && self.pattern.get(self.pos + 1) != Some(&u(']'))
                    && !(self.flags.unicode_sets()
                        && self.pattern.get(self.pos + 1) == Some(&u('-')))
                {
                    let dash_pos = self.pos;
                    match first {
                        ClassAtom::Single(low) => {
                            self.pos += 1; // consume '-'
                            match self.parse_class_atom()? {
                                ClassAtom::Single(high) if low <= high => {
                                    vec![(low, high)]
                                }
                                _ => {
                                    // Annex B fallback: treat '-' as literal
                                    self.pos = dash_pos;
                                    vec![(low, low)]
                                }
                            }
                        }
                        ClassAtom::Ranges(r) => r,
                    }
                } else {
                    match first {
                        ClassAtom::Single(c) => vec![(c, c)],
                        ClassAtom::Ranges(r) => r,
                    }
                }
            };

            if pending_rhs {
                let lhs = if ignore_case {
                    qjs_unicode::regexp_case_fold_closure(&ranges, unicode)
                } else {
                    normalize_ranges(ranges)
                };
                let rhs = if ignore_case {
                    qjs_unicode::regexp_case_fold_closure(&operand_ranges, unicode)
                } else {
                    normalize_ranges(operand_ranges)
                };
                ranges = match set_op {
                    Some(0x0026) => intersect_ranges(&lhs, &rhs),
                    Some(0x002D) => subtract_ranges(&lhs, &rhs),
                    _ => {
                        let mut u_vec = lhs;
                        u_vec.extend(rhs);
                        u_vec
                    }
                };
                pending_rhs = false;
            } else {
                ranges.extend(operand_ranges);
            }
        }

        Ok(CompiledClass::from_ranges(
            ranges,
            inverted,
            ignore_case,
            unicode,
        ))
    }

    fn parse_class_atom(&mut self) -> Result<ClassAtom, RuntimeError> {
        let start = self.pos;
        let cp = self.pattern[start];
        if cp != u('\\') {
            self.pos += 1;
            return Ok(ClassAtom::Single(cp));
        }
        let Some(&escaped) = self.pattern.get(start + 1) else {
            self.pos += 1;
            return Ok(ClassAtom::Single(u('\\')));
        };
        let unicode = self.flags.unicode_mode();
        let ignore_case = self.flags.ignore_case();
        let max_cp = if unicode { 0x10_FFFF } else { 0xFFFF };

        match escaped {
            0x0064 => {
                self.pos = start + 2;
                return Ok(ClassAtom::Ranges(DIGIT_RANGES.to_vec()));
            }
            0x0044 => {
                self.pos = start + 2;
                return Ok(ClassAtom::Ranges(invert_ranges(DIGIT_RANGES, max_cp)));
            }
            0x0073 => {
                self.pos = start + 2;
                return Ok(ClassAtom::Ranges(WHITESPACE_RANGES.to_vec()));
            }
            0x0053 => {
                self.pos = start + 2;
                return Ok(ClassAtom::Ranges(invert_ranges(WHITESPACE_RANGES, max_cp)));
            }
            0x0077 => {
                self.pos = start + 2;
                let mut r = WORD_RANGES.to_vec();
                if ignore_case && unicode {
                    r.push((0x017F, 0x017F));
                    r.push((0x212A, 0x212A));
                }
                return Ok(ClassAtom::Ranges(r));
            }
            0x0057 => {
                self.pos = start + 2;
                let mut r = WORD_RANGES.to_vec();
                if ignore_case && unicode {
                    r.push((0x017F, 0x017F));
                    r.push((0x212A, 0x212A));
                }
                return Ok(ClassAtom::Ranges(invert_ranges(
                    &normalize_ranges(r),
                    max_cp,
                )));
            }
            0x0070 | 0x0050 if unicode => {
                if let Some((ranges, next)) =
                    parse_property_escape_ranges(self.pattern, start, self.flags)
                {
                    self.pos = next;
                    return Ok(ClassAtom::Ranges(ranges));
                }
            }
            0x0062 => {
                // \b inside [...] is backspace 0x08
                self.pos = start + 2;
                return Ok(ClassAtom::Single(0x0008));
            }
            _ => {}
        }

        if !unicode && is_ascii_digit(escaped) {
            if let Some((oct, next)) = parse_legacy_octal(self.pattern, start) {
                self.pos = next;
                return Ok(ClassAtom::Single(oct));
            }
            self.pos = start + 2;
            return Ok(ClassAtom::Single(escaped));
        }
        if unicode && escaped == u('0') {
            self.pos = start + 2;
            return Ok(ClassAtom::Single(0));
        }

        if let Some((val, next)) = parse_char_escape(self.pattern, start, unicode, true) {
            self.pos = next;
            return Ok(ClassAtom::Single(val));
        }

        self.pos = start + 2;
        Ok(ClassAtom::Single(control_escape_char(escaped)))
    }

    fn try_parse_quantifier(&mut self) -> Option<(u32, Option<u32>, bool)> {
        let (min, max, mut next) = match self.peek()? {
            0x003F => (0, Some(1), self.pos + 1), // ?
            0x002A => (0, None, self.pos + 1),    // *
            0x002B => (1, None, self.pos + 1),    // +
            0x007B => parse_counted_quantifier(self.pattern, self.pos)?,
            _ => return None,
        };
        let greedy = if self.pattern.get(next) == Some(&u('?')) {
            next += 1;
            false
        } else {
            true
        };
        self.pos = next;
        Some((min, max, greedy))
    }

    #[inline]
    fn peek(&self) -> Option<u32> {
        self.pattern.get(self.pos).copied()
    }
}

enum ParsedGroupKind {
    NonCapturing,
    Capturing(u16),
    Lookaround { behind: bool, positive: bool },
}

enum ClassAtom {
    Single(u32),
    Ranges(Vec<(u32, u32)>),
}

// ---------------------------------------------------------------------------
// FIRST-set dataflow for SearchHint (general compiler analysis)
// ---------------------------------------------------------------------------

struct FirstInfo {
    /// Every match must start at `pos == 0`.
    anchored_start: bool,
    /// At least one alternative is anchored at `pos == 0` (so `pos == 0` must be
    /// admitted even if `first` doesn't match `text[0]`).
    also_at_start: bool,
    /// May match at `pos > 0` without consuming any character from `first`.
    nullable_non_anchored: bool,
    /// Union of possible first characters for matches at `pos > 0` (or all positions).
    first: CompiledClass,
}

fn empty_class() -> CompiledClass {
    CompiledClass {
        ascii_mask: 0,
        non_ascii: NonAsciiSet::Empty,
    }
}

fn universal_class() -> CompiledClass {
    CompiledClass {
        ascii_mask: u128::MAX,
        non_ascii: NonAsciiSet::All,
    }
}

fn compute_search_hint(root: &Node, flags: RegExpFlags) -> SearchHint {
    let info = analyze_first(root, flags);
    if info.anchored_start {
        return SearchHint::AnchoredStart;
    }
    if info.nullable_non_anchored || info.first.is_universal() {
        return SearchHint::None;
    }
    if !info.also_at_start
        && matches!(info.first.non_ascii, NonAsciiSet::Empty)
        && info.first.ascii_mask.count_ones() == 1
    {
        return SearchHint::AsciiByte(info.first.ascii_mask.trailing_zeros() as u8);
    }
    SearchHint::FirstChar {
        class: info.first,
        also_at_start: info.also_at_start,
    }
}

fn analyze_first(node: &Node, flags: RegExpFlags) -> FirstInfo {
    let unicode = flags.unicode_mode();
    let ignore_case = flags.ignore_case();
    match node {
        Node::Empty | Node::LineEnd | Node::WordBoundary { .. } | Node::Lookaround { .. } => {
            FirstInfo {
                anchored_start: false,
                also_at_start: false,
                nullable_non_anchored: true,
                first: empty_class(),
            }
        }
        Node::LineStart => {
            if !flags.multiline() {
                FirstInfo {
                    anchored_start: true,
                    also_at_start: true,
                    nullable_non_anchored: false,
                    first: empty_class(),
                }
            } else {
                FirstInfo {
                    anchored_start: false,
                    also_at_start: false,
                    nullable_non_anchored: true,
                    first: empty_class(),
                }
            }
        }
        Node::Char(cp) => FirstInfo {
            anchored_start: false,
            also_at_start: false,
            nullable_non_anchored: false,
            first: CompiledClass::from_ranges(vec![(*cp, *cp)], false, ignore_case, unicode),
        },
        Node::Dot => {
            let first = if flags.dot_all() {
                universal_class()
            } else {
                CompiledClass::from_ranges(LINE_TERMINATOR_RANGES.to_vec(), true, false, unicode)
            };
            FirstInfo {
                anchored_start: false,
                also_at_start: false,
                nullable_non_anchored: false,
                first,
            }
        }
        Node::Class(cls) => FirstInfo {
            anchored_start: false,
            also_at_start: false,
            nullable_non_anchored: false,
            first: cls.clone(),
        },
        Node::Backref(_) => FirstInfo {
            anchored_start: false,
            also_at_start: false,
            nullable_non_anchored: true,
            first: universal_class(),
        },
        Node::Group { body, .. } => analyze_first(body, flags),
        Node::Repeat { body, min, max, .. } => {
            if *max == Some(0) {
                return FirstInfo {
                    anchored_start: false,
                    also_at_start: false,
                    nullable_non_anchored: true,
                    first: empty_class(),
                };
            }
            let inner = analyze_first(body, flags);
            if *min == 0 {
                FirstInfo {
                    anchored_start: false,
                    also_at_start: inner.also_at_start,
                    nullable_non_anchored: true,
                    first: inner.first,
                }
            } else {
                inner
            }
        }
        Node::Seq(items) => {
            let mut anchored_start = false;
            let mut also_at_start = false;
            let mut nullable_non_anchored = true;
            let mut first = empty_class();
            for item in items {
                let info = analyze_first(item, flags);
                if info.anchored_start {
                    anchored_start = true;
                    also_at_start = true;
                    nullable_non_anchored = false;
                    break;
                }
                also_at_start |= info.also_at_start;
                first = first.union(&info.first, unicode);
                if !info.nullable_non_anchored {
                    nullable_non_anchored = false;
                    break;
                }
            }
            FirstInfo {
                anchored_start,
                also_at_start,
                nullable_non_anchored,
                first,
            }
        }
        Node::Alt(alts) => {
            let mut anchored_start = !alts.is_empty();
            let mut also_at_start = false;
            let mut nullable_non_anchored = false;
            let mut first = empty_class();
            for alt in alts {
                let info = analyze_first(alt, flags);
                anchored_start &= info.anchored_start;
                also_at_start |= info.also_at_start;
                nullable_non_anchored |= info.nullable_non_anchored;
                first = first.union(&info.first, unicode);
            }
            FirstInfo {
                anchored_start,
                also_at_start,
                nullable_non_anchored,
                first,
            }
        }
    }
}

fn may_match_empty(node: &Node) -> bool {
    match node {
        Node::Empty
        | Node::LineStart
        | Node::LineEnd
        | Node::WordBoundary { .. }
        | Node::Lookaround { .. }
        | Node::Backref(_) => true,
        Node::Char(_) | Node::Dot | Node::Class(_) => false,
        Node::Group { body, .. } => may_match_empty(body),
        Node::Repeat { body, min, max, .. } => {
            *max == Some(0) || *min == 0 || may_match_empty(body)
        }
        Node::Seq(items) => items.iter().all(may_match_empty),
        Node::Alt(alts) => alts.iter().any(may_match_empty),
    }
}

fn capture_span(node: &Node) -> Option<(u16, u16)> {
    match node {
        Node::Empty
        | Node::Char(_)
        | Node::Dot
        | Node::Class(_)
        | Node::LineStart
        | Node::LineEnd
        | Node::WordBoundary { .. }
        | Node::Backref(_) => None,
        Node::Group { capture, body } => {
            let inner = capture_span(body);
            match (*capture, inner) {
                (Some(c), Some((lo, hi))) => Some((c.min(lo), c.max(hi))),
                (Some(c), None) => Some((c, c)),
                (None, other) => other,
            }
        }
        Node::Lookaround { body, .. } | Node::Repeat { body, .. } => capture_span(body),
        Node::Seq(items) | Node::Alt(items) => {
            let mut span: Option<(u16, u16)> = None;
            for child in items {
                if let Some((lo, hi)) = capture_span(child) {
                    span = Some(match span {
                        Some((s_lo, s_hi)) => (s_lo.min(lo), s_hi.max(hi)),
                        None => (lo, hi),
                    });
                }
            }
            span
        }
    }
}

// ---------------------------------------------------------------------------
// Bytecode Emitter
// ---------------------------------------------------------------------------

struct Emitter {
    code: Vec<u8>,
    classes: Vec<CompiledClass>,
    ascii_literals: Vec<u8>,
    flags: RegExpFlags,
}

impl Emitter {
    fn check_size(&self) -> Result<(), RuntimeError> {
        if self.code.len() > MAX_BYTECODE_BYTES {
            return Err(compile_error("regular expression bytecode too large"));
        }
        Ok(())
    }

    fn emit_op(&mut self, op: ReOp) -> Result<(), RuntimeError> {
        self.code.push(op as u8);
        self.check_size()
    }

    fn emit_u8(&mut self, v: u8) {
        self.code.push(v);
    }

    fn emit_u16(&mut self, v: u16) {
        self.code.extend_from_slice(&v.to_le_bytes());
    }

    fn emit_u32(&mut self, v: u32) {
        self.code.extend_from_slice(&v.to_le_bytes());
    }

    fn emit_jump_placeholder(&mut self, op: ReOp) -> Result<usize, RuntimeError> {
        self.emit_op(op)?;
        let patch_pos = self.code.len();
        self.emit_u32(0);
        Ok(patch_pos)
    }

    fn emit_jump_to(&mut self, op: ReOp, target: usize) -> Result<(), RuntimeError> {
        self.emit_op(op)?;
        let next_pc = self.code.len() + 4;
        let rel = (target as isize - next_pc as isize) as i32;
        self.code.extend_from_slice(&rel.to_le_bytes());
        Ok(())
    }

    fn patch_jump(&mut self, patch_pos: usize, target: usize) {
        let next_pc = patch_pos + 4;
        let rel = (target as isize - next_pc as isize) as i32;
        write_i32(&mut self.code, patch_pos, rel);
    }

    fn add_class(&mut self, cls: CompiledClass) -> Result<u16, RuntimeError> {
        let idx = self.classes.len();
        if idx >= u16::MAX as usize {
            return Err(compile_error(
                "too many character classes in regular expression",
            ));
        }
        self.classes.push(cls);
        Ok(idx as u16)
    }

    fn emit(&mut self, node: &Node, backward: bool) -> Result<(), RuntimeError> {
        match node {
            Node::Empty => Ok(()),
            Node::Seq(items) => self.emit_seq(items, backward),
            Node::Alt(alts) => self.emit_alt(alts, backward),
            Node::Char(cp) => self.emit_char(*cp, backward),
            Node::Dot => {
                if backward {
                    self.emit_op(ReOp::Prev)?;
                }
                self.emit_op(if self.flags.dot_all() {
                    ReOp::Any
                } else {
                    ReOp::Dot
                })?;
                if backward {
                    self.emit_op(ReOp::Prev)?;
                }
                Ok(())
            }
            Node::Class(cls) => {
                if backward {
                    self.emit_op(ReOp::Prev)?;
                }
                if cls.is_universal() {
                    self.emit_op(ReOp::Any)?;
                } else {
                    let idx = self.add_class(cls.clone())?;
                    self.emit_op(ReOp::Class)?;
                    self.emit_u16(idx);
                }
                if backward {
                    self.emit_op(ReOp::Prev)?;
                }
                Ok(())
            }
            Node::LineStart => self.emit_op(if self.flags.multiline() {
                ReOp::LineStartM
            } else {
                ReOp::LineStart
            }),
            Node::LineEnd => self.emit_op(if self.flags.multiline() {
                ReOp::LineEndM
            } else {
                ReOp::LineEnd
            }),
            Node::WordBoundary { negated } => self.emit_op(if *negated {
                ReOp::NotWordBoundary
            } else {
                ReOp::WordBoundary
            }),
            Node::Backref(slot) => {
                self.emit_op(if backward {
                    ReOp::BackrefBack
                } else {
                    ReOp::Backref
                })?;
                self.emit_u16(*slot);
                Ok(())
            }
            Node::Group { capture, body } => {
                if let Some(slot) = capture {
                    self.emit_op(if backward {
                        ReOp::SaveEnd
                    } else {
                        ReOp::SaveStart
                    })?;
                    self.emit_u16(*slot);
                    self.emit(body, backward)?;
                    self.emit_op(if backward {
                        ReOp::SaveStart
                    } else {
                        ReOp::SaveEnd
                    })?;
                    self.emit_u16(*slot);
                    Ok(())
                } else {
                    self.emit(body, backward)
                }
            }
            Node::Lookaround {
                behind,
                positive,
                body,
            } => {
                let patch = self.emit_jump_placeholder(if *positive {
                    ReOp::LookaheadPos
                } else {
                    ReOp::LookaheadNeg
                })?;
                self.emit(body, *behind)?;
                self.emit_op(ReOp::Match)?;
                let after = self.code.len();
                self.patch_jump(patch, after);
                Ok(())
            }
            Node::Repeat {
                body,
                min,
                max,
                greedy,
            } => self.emit_repeat(body, *min, *max, *greedy, backward),
        }
    }

    fn emit_seq(&mut self, items: &[Node], backward: bool) -> Result<(), RuntimeError> {
        if backward {
            for item in items.iter().rev() {
                self.emit(item, true)?;
            }
            return Ok(());
        }

        let ignore_case = self.flags.ignore_case();
        let unicode = self.flags.unicode_mode();
        let mut i = 0usize;
        while i < items.len() {
            // Coalesce consecutive ASCII literal chars into a single LiteralAscii* op.
            if let Node::Char(cp) = items[i]
                && is_coalesceable_ascii(cp, ignore_case, unicode)
            {
                let run_start = i;
                while i < items.len() {
                    if let Node::Char(c) = items[i]
                        && is_coalesceable_ascii(c, ignore_case, unicode)
                    {
                        i += 1;
                    } else {
                        break;
                    }
                }
                let run_len = i - run_start;
                if run_len >= 2
                    && self.ascii_literals.len() + run_len <= u16::MAX as usize
                    && run_len <= u16::MAX as usize
                {
                    let off = self.ascii_literals.len() as u16;
                    for item in &items[run_start..i] {
                        let Node::Char(c) = *item else { unreachable!() };
                        let b = if ignore_case {
                            (c as u8).to_ascii_lowercase()
                        } else {
                            c as u8
                        };
                        self.ascii_literals.push(b);
                    }
                    self.emit_op(if ignore_case {
                        ReOp::LiteralAsciiICase
                    } else {
                        ReOp::LiteralAscii
                    })?;
                    self.emit_u16(off);
                    self.emit_u16(run_len as u16);
                    continue;
                }
                for item in &items[run_start..i] {
                    self.emit(item, false)?;
                }
                continue;
            }
            self.emit(&items[i], false)?;
            i += 1;
        }
        Ok(())
    }

    fn emit_alt(&mut self, alts: &[Node], backward: bool) -> Result<(), RuntimeError> {
        if alts.is_empty() {
            return Ok(());
        }
        if alts.len() == 1 {
            return self.emit(&alts[0], backward);
        }
        let mut end_jumps = Vec::with_capacity(alts.len() - 1);
        for (idx, alt) in alts.iter().enumerate() {
            let is_last = idx + 1 == alts.len();
            if is_last {
                self.emit(alt, backward)?;
            } else {
                let split_patch = self.emit_jump_placeholder(ReOp::SplitNextFirst)?;
                self.emit(alt, backward)?;
                let jump_patch = self.emit_jump_placeholder(ReOp::Jump)?;
                end_jumps.push(jump_patch);
                let next_alt = self.code.len();
                self.patch_jump(split_patch, next_alt);
            }
        }
        let after = self.code.len();
        for patch in end_jumps {
            self.patch_jump(patch, after);
        }
        Ok(())
    }

    fn emit_char(&mut self, cp: u32, backward: bool) -> Result<(), RuntimeError> {
        if backward {
            self.emit_op(ReOp::Prev)?;
        }
        let ignore_case = self.flags.ignore_case();
        let unicode = self.flags.unicode_mode();
        if cp < 128 {
            let b = cp as u8;
            if ignore_case && b.is_ascii_alphabetic() {
                self.emit_op(ReOp::Char8ICase)?;
                self.emit_u8(b.to_ascii_lowercase());
            } else {
                self.emit_op(ReOp::Char8)?;
                self.emit_u8(b);
            }
        } else {
            let val = if ignore_case {
                regexp_canonicalize(cp, unicode)
            } else {
                cp
            };
            self.emit_op(ReOp::Char32)?;
            self.emit_u32(val);
        }
        if backward {
            self.emit_op(ReOp::Prev)?;
        }
        Ok(())
    }

    fn emit_repeat(
        &mut self,
        body: &Node,
        min: u32,
        max: Option<u32>,
        greedy: bool,
        backward: bool,
    ) -> Result<(), RuntimeError> {
        if max == Some(0) {
            return Ok(());
        }

        // Fast single-atom quantifier opcode (forward-only, capture-free, non-nullable).
        if !backward && let Some((atom_tag, atom_arg)) = self.try_simple_repeat_atom(body)? {
            let encoded_max = max.map_or(u32::MAX, |m| m.min(u32::MAX - 1));
            self.emit_op(if greedy {
                ReOp::RepeatAtomGreedy
            } else {
                ReOp::RepeatAtomLazy
            })?;
            self.emit_u8(atom_tag as u8);
            self.emit_u16(atom_arg);
            self.emit_u32(min);
            self.emit_u32(encoded_max);
            return Ok(());
        }

        let cap_span = capture_span(body);
        let needs_empty_check = may_match_empty(body);
        let split_op = if greedy {
            ReOp::SplitNextFirst
        } else {
            ReOp::SplitJumpFirst
        };

        // Case 1: min == 1, unbounded, non-nullable, capture-free (`(?:a|bc)+`)
        if min == 1 && max.is_none() && !needs_empty_check && cap_span.is_none() {
            let loop_start = self.code.len();
            self.emit(body, backward)?;
            self.emit_jump_to(
                if greedy {
                    ReOp::SplitJumpFirst
                } else {
                    ReOp::SplitNextFirst
                },
                loop_start,
            )?;
            return Ok(());
        }

        // Emit mandatory `min` iterations (empty matches allowed during 0..min).
        if min == 1 {
            self.emit_body_iter(body, cap_span, false, backward)?;
        } else if min >= 2 {
            self.emit_op(ReOp::PushCounter)?;
            self.emit_u32(min);
            let m_start = self.code.len();
            self.emit_body_iter(body, cap_span, false, backward)?;
            self.emit_jump_to(ReOp::DecLoop, m_start)?;
            self.emit_op(ReOp::PopReg)?;
        }

        // Emit optional tail (empty matches rejected when `needs_empty_check`).
        match max {
            Some(m) if m <= min => Ok(()),
            Some(m) if m == min + 1 => {
                let split_patch = self.emit_jump_placeholder(split_op)?;
                self.emit_body_iter(body, cap_span, needs_empty_check, backward)?;
                let after = self.code.len();
                self.patch_jump(split_patch, after);
                Ok(())
            }
            None => {
                let loop_start = self.code.len();
                let split_patch = self.emit_jump_placeholder(split_op)?;
                self.emit_body_iter(body, cap_span, needs_empty_check, backward)?;
                self.emit_jump_to(ReOp::Jump, loop_start)?;
                let after = self.code.len();
                self.patch_jump(split_patch, after);
                Ok(())
            }
            Some(m) => {
                let extra = m - min;
                self.emit_op(ReOp::PushCounter)?;
                self.emit_u32(extra);
                let loop_start = self.code.len();
                let split_patch = self.emit_jump_placeholder(split_op)?;
                self.emit_body_iter(body, cap_span, needs_empty_check, backward)?;
                self.emit_jump_to(ReOp::DecLoop, loop_start)?;
                let after = self.code.len();
                self.patch_jump(split_patch, after);
                self.emit_op(ReOp::PopReg)?;
                Ok(())
            }
        }
    }

    fn emit_body_iter(
        &mut self,
        body: &Node,
        cap_span: Option<(u16, u16)>,
        check_empty: bool,
        backward: bool,
    ) -> Result<(), RuntimeError> {
        if check_empty {
            self.emit_op(ReOp::PushPos)?;
        }
        if let Some((lo, hi)) = cap_span {
            self.emit_op(ReOp::ResetCaptures)?;
            self.emit_u16(lo);
            self.emit_u16(hi);
        }
        self.emit(body, backward)?;
        if check_empty {
            self.emit_op(ReOp::CheckAdvance)?;
        }
        Ok(())
    }

    fn try_simple_repeat_atom(
        &mut self,
        body: &Node,
    ) -> Result<Option<(SimpleRepeatAtom, u16)>, RuntimeError> {
        let ignore_case = self.flags.ignore_case();
        let unicode = self.flags.unicode_mode();
        match body {
            Node::Dot => Ok(Some((
                if self.flags.dot_all() {
                    SimpleRepeatAtom::Any
                } else {
                    SimpleRepeatAtom::Dot
                },
                0,
            ))),
            Node::Char(cp) if *cp < 128 => {
                let b = *cp as u8;
                if ignore_case && b.is_ascii_alphabetic() {
                    let lower = b.to_ascii_lowercase();
                    // In unicode mode, 'k' and 's' also match U+212A and U+017F;
                    // promote to a CompiledClass so the fast loop stays 100% exact!
                    if unicode && (lower == b'k' || lower == b's') {
                        let cls = CompiledClass::from_ranges(vec![(*cp, *cp)], false, true, true);
                        let idx = self.add_class(cls)?;
                        Ok(Some((SimpleRepeatAtom::Class, idx)))
                    } else {
                        Ok(Some((SimpleRepeatAtom::Char8ICase, u16::from(lower))))
                    }
                } else {
                    Ok(Some((SimpleRepeatAtom::Char8, u16::from(b))))
                }
            }
            Node::Class(cls) => {
                if cls.is_universal() {
                    Ok(Some((SimpleRepeatAtom::Any, 0)))
                } else {
                    let idx = self.add_class(cls.clone())?;
                    Ok(Some((SimpleRepeatAtom::Class, idx)))
                }
            }
            _ => Ok(None),
        }
    }
}

#[inline]
fn is_coalesceable_ascii(cp: u32, ignore_case: bool, unicode: bool) -> bool {
    if cp >= 128 {
        return false;
    }
    if ignore_case && unicode {
        let lo = (cp as u8).to_ascii_lowercase();
        if lo == b'k' || lo == b's' {
            return false;
        }
    }
    true
}

fn compute_max_reg_stack(code: &[u8]) -> Result<u16, RuntimeError> {
    let mut pc = 0usize;
    let mut depth: i32 = 0;
    let mut max_depth: i32 = 0;
    while pc < code.len() {
        let Some(op) = ReOp::from_byte(code[pc]) else {
            return Err(compile_error("invalid regexp bytecode"));
        };
        let step = match op {
            ReOp::Match
            | ReOp::Dot
            | ReOp::Any
            | ReOp::Prev
            | ReOp::LineStart
            | ReOp::LineStartM
            | ReOp::LineEnd
            | ReOp::LineEndM
            | ReOp::WordBoundary
            | ReOp::NotWordBoundary => 1,
            ReOp::PushPos => {
                depth += 1;
                max_depth = max_depth.max(depth);
                1
            }
            ReOp::PopReg | ReOp::CheckAdvance => {
                depth = (depth - 1).max(0);
                1
            }
            ReOp::Char8 | ReOp::Char8ICase => 2,
            ReOp::Class | ReOp::SaveStart | ReOp::SaveEnd | ReOp::Backref | ReOp::BackrefBack => 3,
            ReOp::Jump
            | ReOp::SplitNextFirst
            | ReOp::SplitJumpFirst
            | ReOp::Char32
            | ReOp::LiteralAscii
            | ReOp::LiteralAsciiICase
            | ReOp::ResetCaptures
            | ReOp::DecLoop
            | ReOp::LookaheadPos
            | ReOp::LookaheadNeg => 5,
            ReOp::PushCounter => {
                depth += 1;
                max_depth = max_depth.max(depth);
                5
            }
            ReOp::RepeatAtomGreedy | ReOp::RepeatAtomLazy => 12,
        };
        if max_depth > i32::from(MAX_REG_STACK) {
            return Err(compile_error(
                "regular expression quantifier nesting too deep",
            ));
        }
        pc += step;
    }
    Ok(max_depth as u16)
}

// ---------------------------------------------------------------------------
// Escape, group-name, and range-set helpers
// ---------------------------------------------------------------------------

#[inline]
const fn u(ch: char) -> u32 {
    ch as u32
}

#[inline]
fn is_ascii_digit(cp: u32) -> bool {
    (0x30..=0x39).contains(&cp)
}

#[inline]
fn is_ascii_alphabetic(cp: u32) -> bool {
    (0x41..=0x5A).contains(&cp) || (0x61..=0x7A).contains(&cp)
}

#[inline]
fn to_digit(cp: u32, radix: u32) -> Option<u32> {
    char::from_u32(cp)?.to_digit(radix)
}

fn control_escape_char(escaped: u32) -> u32 {
    match escaped {
        0x0066 => 0x000C, // \f
        0x006E => 0x000A, // \n
        0x0072 => 0x000D, // \r
        0x0074 => 0x0009, // \t
        0x0076 => 0x000B, // \v
        other => other,
    }
}

fn parse_char_escape(
    pattern: &[u32],
    start: usize,
    unicode: bool,
    in_class: bool,
) -> Option<(u32, usize)> {
    let escaped = *pattern.get(start + 1)?;
    match escaped {
        0x0063 => {
            // \c
            if let Some(&next) = pattern.get(start + 2) {
                if is_ascii_alphabetic(next) {
                    return Some((next % 32, start + 3));
                }
                if !unicode && in_class && (is_ascii_digit(next) || next == u('_')) {
                    return Some((next % 32, start + 3));
                }
            }
            if !unicode {
                return Some((u('\\'), start + 1));
            }
            None
        }
        0x0078 => {
            // \xHH
            let h1 = to_digit(*pattern.get(start + 2)?, 16)?;
            let h2 = to_digit(*pattern.get(start + 3)?, 16)?;
            Some((h1 * 16 + h2, start + 4))
        }
        0x0075 => parse_unicode_escape(pattern, start, unicode),
        _ => None,
    }
}

fn parse_unicode_escape(pattern: &[u32], start: usize, unicode: bool) -> Option<(u32, usize)> {
    if unicode && pattern.get(start + 2) == Some(&u('{')) {
        let mut i = start + 3;
        let mut val = 0u32;
        let mut has_digit = false;
        while let Some(&cp) = pattern.get(i) {
            if cp == u('}') {
                break;
            }
            val = val.checked_mul(16)?.checked_add(to_digit(cp, 16)?)?;
            if val > 0x10_FFFF {
                return None;
            }
            has_digit = true;
            i += 1;
        }
        if has_digit && pattern.get(i) == Some(&u('}')) {
            return Some((val, i + 1));
        }
        return None;
    }
    let first = read_four_hex(pattern, start + 2)?;
    if unicode
        && (0xD800..=0xDBFF).contains(&first)
        && pattern.get(start + 6) == Some(&u('\\'))
        && pattern.get(start + 7) == Some(&u('u'))
        && let Some(second) = read_four_hex(pattern, start + 8)
        && (0xDC00..=0xDFFF).contains(&second)
    {
        let cp = ((first - 0xD800) << 10) + (second - 0xDC00) + 0x10000;
        return Some((cp, start + 12));
    }
    Some((first, start + 6))
}

fn parse_legacy_octal(pattern: &[u32], start: usize) -> Option<(u32, usize)> {
    let mut i = start + 1;
    let first = to_digit(*pattern.get(i)?, 8)?;
    let max_digits = if first <= 3 { 3 } else { 2 };
    let mut val = 0u32;
    let mut count = 0;
    while count < max_digits {
        let Some(d) = pattern.get(i).and_then(|&c| to_digit(c, 8)) else {
            break;
        };
        val = val * 8 + d;
        count += 1;
        i += 1;
    }
    Some((val, i))
}

fn parse_counted_quantifier(pattern: &[u32], start: usize) -> Option<(u32, Option<u32>, usize)> {
    let mut i = start + 1;
    let mut min = 0u32;
    let mut has_min = false;
    while let Some(d) = pattern.get(i).and_then(|&c| to_digit(c, 10)) {
        min = min.saturating_mul(10).saturating_add(d);
        has_min = true;
        i += 1;
    }
    if !has_min {
        return None;
    }
    if pattern.get(i) == Some(&u('}')) {
        return Some((min, Some(min), i + 1));
    }
    if pattern.get(i) != Some(&u(',')) {
        return None;
    }
    i += 1;
    let mut max = 0u32;
    let mut has_max = false;
    while let Some(d) = pattern.get(i).and_then(|&c| to_digit(c, 10)) {
        max = max.saturating_mul(10).saturating_add(d);
        has_max = true;
        i += 1;
    }
    if pattern.get(i) != Some(&u('}')) {
        return None;
    }
    Some((min, has_max.then_some(max), i + 1))
}

fn parse_property_escape_body(pattern: &[u32], start: usize) -> Option<(bool, String, usize)> {
    let negated = match pattern.get(start + 1).copied()? {
        0x0070 => false,
        0x0050 => true,
        _ => return None,
    };
    if pattern.get(start + 2) != Some(&u('{')) {
        return None;
    }
    let mut i = start + 3;
    while pattern.get(i).is_some_and(|&c| c != u('}')) {
        i += 1;
    }
    if pattern.get(i) != Some(&u('}')) {
        return None;
    }
    let mut body = String::with_capacity(i - (start + 3));
    for &cp in &pattern[start + 3..i] {
        if cp >= 0x80 {
            return None;
        }
        body.push(cp as u8 as char);
    }
    Some((negated, body, i + 1))
}

fn parse_property_escape_class(
    pattern: &[u32],
    start: usize,
    flags: RegExpFlags,
) -> Option<(CompiledClass, usize)> {
    let (negated, body, next) = parse_property_escape_body(pattern, start)?;
    if flags.unicode_sets() && !negated && body == "RGI_Emoji" {
        return Some((
            CompiledClass::from_ranges(RGI_EMOJI_COMPONENT_RANGES.to_vec(), false, false, true),
            next,
        ));
    }
    let set = unicode::resolve_property(&body)?;
    Some((
        CompiledClass::from_property(set, negated, flags.ignore_case(), flags.unicode_mode()),
        next,
    ))
}

fn parse_property_escape_ranges(
    pattern: &[u32],
    start: usize,
    flags: RegExpFlags,
) -> Option<(Vec<(u32, u32)>, usize)> {
    let (negated, body, next) = parse_property_escape_body(pattern, start)?;
    if flags.unicode_sets() && !negated && body == "RGI_Emoji" {
        return Some((RGI_EMOJI_COMPONENT_RANGES.to_vec(), next));
    }
    let set = unicode::resolve_property(&body)?;
    let mut ranges = property_set_to_ranges(set);
    if negated {
        ranges = invert_ranges(&normalize_ranges(ranges), 0x10_FFFF);
    }
    Some((ranges, next))
}

fn decode_group_name(pattern: &[u32], start: usize) -> Option<(JsString, usize)> {
    let mut i = start;
    let mut name = JsStringBuilder::new();
    while let Some(&cp) = pattern.get(i) {
        if cp == u('>') {
            let built = name.finish();
            return (!built.is_empty()).then_some((built, i));
        }
        if cp == u('\\') {
            let (val, next) = parse_unicode_escape(pattern, i, true)?;
            name.push_code_point(val);
            i = next;
            continue;
        }
        if (0xD800..=0xDBFF).contains(&cp)
            && let Some(&low) = pattern.get(i + 1)
            && (0xDC00..=0xDFFF).contains(&low)
        {
            name.push_code_point(0x10000 + ((cp - 0xD800) << 10) + (low - 0xDC00));
            i += 2;
            continue;
        }
        name.push_code_point(cp);
        i += 1;
    }
    None
}

fn read_four_hex(pattern: &[u32], start: usize) -> Option<u32> {
    let mut val = 0u32;
    for offset in 0..4 {
        val = val * 16 + to_digit(*pattern.get(start + offset)?, 16)?;
    }
    Some(val)
}

fn compiled_class_to_ranges(cls: &CompiledClass, max_cp: u32) -> Vec<(u32, u32)> {
    let mut out = Vec::new();
    let mut b = 0u32;
    while b < 128 {
        if ((cls.ascii_mask >> b) & 1) != 0 {
            let s = b;
            while b < 128 && ((cls.ascii_mask >> b) & 1) != 0 {
                b += 1;
            }
            out.push((s, b - 1));
        } else {
            b += 1;
        }
    }
    match &cls.non_ascii {
        NonAsciiSet::Empty => {}
        NonAsciiSet::All => out.push((128, max_cp)),
        NonAsciiSet::Ranges(r) => out.extend_from_slice(r),
        NonAsciiSet::Property { set, negated } => {
            let mut r = property_set_to_ranges(*set);
            if *negated {
                r = invert_ranges(&normalize_ranges(r), max_cp);
            }
            for (s, e) in r {
                if e >= 128 {
                    out.push((s.max(128), e.min(max_cp)));
                }
            }
        }
    }
    normalize_ranges(out)
}

fn intersect_ranges(a: &[(u32, u32)], b: &[(u32, u32)]) -> Vec<(u32, u32)> {
    let mut out = Vec::new();
    let (mut i, mut j) = (0, 0);
    while i < a.len() && j < b.len() {
        let lo = a[i].0.max(b[j].0);
        let hi = a[i].1.min(b[j].1);
        if lo <= hi {
            out.push((lo, hi));
        }
        if a[i].1 < b[j].1 {
            i += 1;
        } else {
            j += 1;
        }
    }
    out
}

fn subtract_ranges(a: &[(u32, u32)], b: &[(u32, u32)]) -> Vec<(u32, u32)> {
    let mut out = Vec::new();
    let mut j = 0;
    for &(mut lo, hi) in a {
        while j < b.len() && b[j].1 < lo {
            j += 1;
        }
        let mut k = j;
        while k < b.len() && b[k].0 <= hi {
            if b[k].0 > lo {
                out.push((lo, b[k].0 - 1));
            }
            if b[k].1 >= hi {
                lo = hi + 1;
                break;
            }
            lo = b[k].1 + 1;
            k += 1;
        }
        if lo <= hi {
            out.push((lo, hi));
        }
    }
    out
}

fn compile_error(message: &str) -> RuntimeError {
    RuntimeError {
        thrown: None,
        message: format!("SyntaxError: {message}"),
    }
}
