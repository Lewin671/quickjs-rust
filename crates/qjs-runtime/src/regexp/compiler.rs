//! Single-pass ECMAScript RegExp compiler: pattern -> AST -> compact bytecode,
//! pre-compiled `CompiledClass` tables, `SearchHint` FIRST-set dataflow, and
//! statically verified register-stack depth.

use std::collections::HashMap;

use qjs_unicode::{self as unicode, normalize_ranges};

use super::bytecode::{
    CompiledClass, CompiledRegexp, DIGIT_RANGES, LINE_TERMINATOR_RANGES, NonAsciiSet,
    RGI_EMOJI_COMPONENT_RANGES, ReOp, RegExpFlags, SearchHint, WHITESPACE_RANGES, WORD_RANGES,
    invert_ranges, property_escape_ranges, property_set_to_ranges,
};
use super::validation::pattern_units;
use crate::value::JsStringBuilder;
use crate::{JsString, RuntimeError};

mod emit;

use emit::{Emitter, compute_max_reg_stack};

const MAX_COMPILE_DEPTH: usize = 512;
pub(super) const MAX_BYTECODE_BYTES: usize = 256 * 1024 * 1024;
pub(super) const MAX_REG_STACK: u16 = 2048;
pub(super) const MAX_CAPTURES: usize = 65_535;

/// Compiles a validated RegExp pattern and compile-time flags into an immutable
/// `CompiledRegexp`.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) fn compile(
    source: &JsString,
    flags: RegExpFlags,
) -> Result<CompiledRegexp, RuntimeError> {
    compile_with_stack_window(source, flags, None)
}

pub(crate) fn compile_with_stack_window(
    source: &JsString,
    flags: RegExpFlags,
    stack_window: Option<(usize, usize)>,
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
    let ast = parser.parse_pattern()?;
    let search_hint = compute_search_hint(&ast, flags);

    let mut emitter = Emitter {
        code: Vec::with_capacity(pattern.len().saturating_mul(2).max(16)),
        classes: Vec::new(),
        ascii_literals: Vec::new(),
        flags,
        stack_window,
        depth: 0,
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

pub(super) enum Node {
    Empty,
    Seq(Vec<Node>),
    Alt(Vec<Node>),
    Char(u32),
    Dot,
    Class(Box<CompiledClass>),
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
    fn fold_items(mut items: Vec<Node>) -> Node {
        match items.len() {
            0 => Node::Empty,
            1 => items.pop().expect("len == 1"),
            _ => Node::Seq(items),
        }
    }

    fn fold_disjunction(&self, mut alts: Vec<Node>, items: Vec<Node>) -> Node {
        let last = Self::fold_items(items);
        if alts.is_empty() {
            return last;
        }
        alts.push(last);
        if let Some(coalesced) = try_coalesce_char_alt(&alts, self.flags) {
            return Node::Class(Box::new(coalesced));
        }
        Node::Alt(alts)
    }

    fn apply_quantifier(&mut self, node: Node, quantifiable: bool) -> Node {
        if quantifiable && let Some((min, max, greedy)) = self.try_parse_quantifier() {
            if min == 1 && max == Some(1) {
                return node;
            }
            return Node::Repeat {
                body: Box::new(node),
                min,
                max,
                greedy,
            };
        }
        node
    }

    fn parse_pattern(&mut self) -> Result<Node, RuntimeError> {
        struct OpenGroup {
            kind: Option<ParsedGroupKind>,
            alts: Vec<Node>,
            items: Vec<Node>,
        }
        let mut stack = vec![OpenGroup {
            kind: None,
            alts: Vec::new(),
            items: Vec::new(),
        }];

        while let Some(cp) = self.peek() {
            match cp {
                0x007C => {
                    // '|'
                    self.pos += 1;
                    let top = stack.last_mut().expect("root group exists");
                    let alt = Self::fold_items(std::mem::take(&mut top.items));
                    top.alts.push(alt);
                }
                0x0029 if stack.len() > 1 => {
                    // ')'
                    self.pos += 1;
                    let frame = stack.pop().expect("non-root group exists");
                    let body = self.fold_disjunction(frame.alts, frame.items);
                    let (node, quantifiable) = match frame.kind.expect("non-root kind") {
                        ParsedGroupKind::NonCapturing => (
                            Node::Group {
                                capture: None,
                                body: Box::new(body),
                            },
                            true,
                        ),
                        ParsedGroupKind::Capturing(slot) => (
                            Node::Group {
                                capture: Some(slot),
                                body: Box::new(body),
                            },
                            true,
                        ),
                        ParsedGroupKind::Lookaround { behind, positive } => {
                            // Annex B allows quantifying lookahead in non-Unicode mode.
                            let quantifiable = !behind && !self.flags.unicode_mode();
                            (
                                Node::Lookaround {
                                    behind,
                                    positive,
                                    body: Box::new(body),
                                },
                                quantifiable,
                            )
                        }
                    };
                    let node = self.apply_quantifier(node, quantifiable);
                    stack
                        .last_mut()
                        .expect("parent group exists")
                        .items
                        .push(node);
                }
                0x0028 => {
                    // '('
                    if stack.len() > MAX_COMPILE_DEPTH {
                        return Err(compile_error(
                            "regular expression group nesting depth exceeded",
                        ));
                    }
                    let kind = self.parse_group_header();
                    stack.push(OpenGroup {
                        kind: Some(kind),
                        alts: Vec::new(),
                        items: Vec::new(),
                    });
                }
                _ => {
                    let depth = stack.len() - 1;
                    let node = self.parse_non_group_term(depth)?;
                    stack
                        .last_mut()
                        .expect("root group exists")
                        .items
                        .push(node);
                }
            }
        }

        while stack.len() > 1 {
            let frame = stack.pop().expect("non-root group exists");
            let body = self.fold_disjunction(frame.alts, frame.items);
            let node = match frame.kind.expect("non-root kind") {
                ParsedGroupKind::NonCapturing => Node::Group {
                    capture: None,
                    body: Box::new(body),
                },
                ParsedGroupKind::Capturing(slot) => Node::Group {
                    capture: Some(slot),
                    body: Box::new(body),
                },
                ParsedGroupKind::Lookaround { behind, positive } => Node::Lookaround {
                    behind,
                    positive,
                    body: Box::new(body),
                },
            };
            stack
                .last_mut()
                .expect("parent group exists")
                .items
                .push(node);
        }
        let root = stack.pop().expect("root group exists");
        Ok(self.fold_disjunction(root.alts, root.items))
    }

    fn parse_non_group_term(&mut self, depth: usize) -> Result<Node, RuntimeError> {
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
                (Node::Class(Box::new(cls)), true)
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
        Ok(self.apply_quantifier(node, quantifiable))
    }

    fn parse_group_header(&mut self) -> ParsedGroupKind {
        self.pos += 1; // skip '('
        if self.peek() == Some(u('?')) {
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
                return Ok((Node::Class(Box::new(cls)), true));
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
                return Ok((Node::Class(Box::new(cls)), true));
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
                return Ok((Node::Class(Box::new(cls)), true));
            }
            0x0070 | 0x0050 if unicode => {
                if let Some((cls, next)) =
                    parse_property_escape_class(self.pattern, start, self.flags)
                {
                    self.pos = next;
                    return Ok((Node::Class(Box::new(cls)), true));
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
            first: (**cls).clone(),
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

pub(super) fn may_match_empty(node: &Node) -> bool {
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

fn contains_backref_to(node: &Node, target: u16) -> bool {
    match node {
        Node::Backref(slot) => *slot == target,
        Node::Group { body, .. } | Node::Lookaround { body, .. } | Node::Repeat { body, .. } => {
            contains_backref_to(body, target)
        }
        Node::Seq(items) | Node::Alt(items) => {
            items.iter().any(|child| contains_backref_to(child, target))
        }
        Node::Empty
        | Node::Char(_)
        | Node::Dot
        | Node::Class(_)
        | Node::LineStart
        | Node::LineEnd
        | Node::WordBoundary { .. } => false,
    }
}

/// Returns the capture range that must be reset at the start of each quantifier
/// iteration. When `body` is a capturing group `(inner)` whose `inner` contains
/// no self-backreference to the outer group, `SaveStart`/`SaveEnd` unconditionally
/// overwrite the outer slot so resetting it would only push redundant undo entries.
pub(super) fn effective_reset_span(body: &Node) -> Option<(u16, u16)> {
    if let Node::Group {
        capture: Some(id),
        body: inner,
    } = body
        && !contains_backref_to(inner, *id)
    {
        return capture_span(inner);
    }
    capture_span(body)
}

/// Coalesces a pure single-character alternation (`a|b|c`, `\d|[a-f]`, ...) into
/// one `CompiledClass`. Semantically identical in all modes (every alternative
/// matches one code unit / code point with no captures or side effects).
fn try_coalesce_char_alt(alts: &[Node], flags: RegExpFlags) -> Option<CompiledClass> {
    if alts.len() < 2 {
        return None;
    }
    let ignore_case = flags.ignore_case();
    let unicode = flags.unicode_mode();
    let max_cp = if unicode { 0x10_FFFF } else { 0xFFFF };
    let mut ascii_mask = 0u128;
    let mut non_ascii_all = false;
    let mut non_ascii_ranges: Vec<(u32, u32)> = Vec::new();
    for alt in alts {
        let mut cur = alt;
        while let Node::Group {
            capture: None,
            body,
        } = cur
        {
            cur = body;
        }
        match cur {
            Node::Char(cp) => {
                if !ignore_case && *cp < 128 {
                    ascii_mask |= 1u128 << *cp;
                } else {
                    let cls =
                        CompiledClass::from_ranges(vec![(*cp, *cp)], false, ignore_case, unicode);
                    ascii_mask |= cls.ascii_mask;
                    match cls.non_ascii {
                        NonAsciiSet::Empty => {}
                        NonAsciiSet::All => non_ascii_all = true,
                        _ => {
                            if !non_ascii_all {
                                non_ascii_ranges.extend(compiled_class_to_ranges(&cls, max_cp));
                            }
                        }
                    }
                }
            }
            Node::Dot => {
                if flags.dot_all() {
                    // Universal, but keep scanning: a later alternative that is
                    // not a single character must still reject coalescing.
                    ascii_mask = u128::MAX;
                    non_ascii_all = true;
                    continue;
                }
                let cls = CompiledClass::from_ranges(
                    LINE_TERMINATOR_RANGES.to_vec(),
                    true,
                    false,
                    unicode,
                );
                ascii_mask |= cls.ascii_mask;
                if !non_ascii_all {
                    non_ascii_ranges.extend(compiled_class_to_ranges(&cls, max_cp));
                }
            }
            Node::Class(cls) => {
                if cls.is_universal() {
                    ascii_mask = u128::MAX;
                    non_ascii_all = true;
                    continue;
                }
                ascii_mask |= cls.ascii_mask;
                match cls.non_ascii {
                    NonAsciiSet::Empty => {}
                    NonAsciiSet::All => non_ascii_all = true,
                    _ => {
                        if !non_ascii_all {
                            non_ascii_ranges.extend(compiled_class_to_ranges(cls, max_cp));
                        }
                    }
                }
            }
            _ => return None,
        }
    }
    let non_ascii = if non_ascii_all {
        NonAsciiSet::All
    } else if non_ascii_ranges.is_empty() {
        NonAsciiSet::Empty
    } else {
        let filtered: Vec<(u32, u32)> = non_ascii_ranges
            .into_iter()
            .filter_map(|(s, e)| (e >= 128).then_some((s.max(128), e.min(max_cp))))
            .collect();
        let merged = normalize_ranges(filtered);
        if merged.is_empty() {
            NonAsciiSet::Empty
        } else if merged.len() == 1 && merged[0].0 == 128 && merged[0].1 >= max_cp {
            NonAsciiSet::All
        } else {
            NonAsciiSet::Ranges(merged.into_boxed_slice())
        }
    };
    Some(CompiledClass {
        ascii_mask,
        non_ascii,
    })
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
    Some((CompiledClass::from_property(set, negated, flags), next))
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
    Some((property_escape_ranges(set, negated, flags), next))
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

pub(super) fn compile_error(message: &str) -> RuntimeError {
    RuntimeError {
        thrown: None,
        message: format!("SyntaxError: {message}"),
    }
}
