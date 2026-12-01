use super::MatchOptions;
use super::escapes::{
    PropertyCache, chars_equal, class_range_contains, control_letter_escape, hex_escape,
    is_ascii_digit, regexp_control_escape, regexp_whitespace, regexp_word_char, to_digit, u,
    unicode_escape,
};

pub(super) fn class_match(
    class: &[u32],
    base: usize,
    value: u32,
    properties: &PropertyCache,
    options: MatchOptions,
) -> bool {
    let (negated, class, base) = if class.first() == Some(&u('^')) {
        (true, &class[1..], base + 1)
    } else {
        (false, class, base)
    };
    let matched = class_match_positive(class, base, value, properties, options);
    if negated { !matched } else { matched }
}

fn class_match_positive(
    class: &[u32],
    base: usize,
    value: u32,
    properties: &PropertyCache,
    options: MatchOptions,
) -> bool {
    let mut index = 0;
    while index < class.len() {
        if options.unicode
            && class[index] == u('\\')
            && matches!(class.get(index + 1).copied(), Some(0x0070 | 0x0050))
            && let Some(escape) = properties.get(base + index)
        {
            if escape.set.contains(value) != escape.negated {
                return true;
            }
            index = escape.next_pc - base;
            continue;
        }
        if let Some(start) = class_atom(class, index, options) {
            if class.get(start.next_index) == Some(&u('-'))
                && let Some(end) = class_atom(class, start.next_index + 1, options)
            {
                if class_range_contains(start.value, end.value, value, options.ignore_case) {
                    return true;
                }
                index = end.next_index;
                continue;
            }

            if chars_equal(start.value, value, options.ignore_case, options.unicode) {
                return true;
            }
            index = start.next_index;
            continue;
        }

        if class[index] == u('\\')
            && class.get(index + 1).is_some()
            && class_escape_matches(class, index, value, options)
        {
            return true;
        }
        index += 2;
    }
    false
}

struct ClassAtom {
    value: u32,
    next_index: usize,
}

fn class_atom(class: &[u32], index: usize, options: MatchOptions) -> Option<ClassAtom> {
    let current = *class.get(index)?;
    if current != u('\\') {
        return Some(ClassAtom {
            value: current,
            next_index: index + 1,
        });
    }

    if let Some(escape) = unicode_escape(class, index, options.unicode) {
        return Some(ClassAtom {
            value: escape.value,
            next_index: escape.next_pc,
        });
    }
    if let Some(escape) = control_letter_escape(class, index) {
        return Some(ClassAtom {
            value: escape.value,
            next_index: escape.next_pc,
        });
    }
    if let Some(escape) = hex_escape(class, index) {
        return Some(ClassAtom {
            value: escape.value,
            next_index: escape.next_pc,
        });
    }
    if !options.unicode
        && let Some(escape) = legacy_octal_escape(class, index)
    {
        return Some(escape);
    }
    if options.unicode
        && class.get(index + 1) == Some(&u('0'))
        && !class.get(index + 2).copied().is_some_and(is_ascii_digit)
    {
        return Some(ClassAtom {
            value: 0,
            next_index: index + 2,
        });
    }
    if !options.unicode
        && let Some(escape) = legacy_control_letter_escape(class, index)
    {
        return Some(escape);
    }
    if !options.unicode && class.get(index + 1) == Some(&u('c')) {
        return Some(ClassAtom {
            value: u('\\'),
            next_index: index + 1,
        });
    }
    match class.get(index + 1).copied()? {
        0x0064 | 0x0044 | 0x0073 | 0x0053 | 0x0077 | 0x0057 => None,
        0x0062 => Some(ClassAtom {
            value: 0x0008,
            next_index: index + 2,
        }),
        escaped => Some(ClassAtom {
            value: regexp_control_escape(escaped),
            next_index: index + 2,
        }),
    }
}

fn legacy_octal_escape(class: &[u32], index: usize) -> Option<ClassAtom> {
    let mut next_index = index + 1;
    let first = to_digit(*class.get(next_index)?, 8)?;
    let max_digits = if first <= 3 { 3 } else { 2 };
    let mut value = 0u32;
    let mut digit_count = 0;
    while digit_count < max_digits {
        let Some(digit) = class.get(next_index).and_then(|&cp| to_digit(cp, 8)) else {
            break;
        };
        value = value * 8 + digit;
        digit_count += 1;
        next_index += 1;
    }

    Some(ClassAtom { value, next_index })
}

fn legacy_control_letter_escape(class: &[u32], index: usize) -> Option<ClassAtom> {
    if class.get(index + 1) != Some(&u('c')) {
        return None;
    }
    let escaped = *class.get(index + 2)?;
    if !(is_ascii_digit(escaped) || escaped == u('_')) {
        return None;
    }
    Some(ClassAtom {
        value: escaped % 32,
        next_index: index + 3,
    })
}

fn class_escape_matches(class: &[u32], index: usize, value: u32, options: MatchOptions) -> bool {
    match class.get(index + 1).copied() {
        Some(0x0064) => is_ascii_digit(value),
        Some(0x0044) => !is_ascii_digit(value),
        Some(0x0073) => regexp_whitespace(value),
        Some(0x0053) => !regexp_whitespace(value),
        Some(0x0077) => regexp_word_char(value),
        Some(0x0057) => !regexp_word_char(value),
        Some(0x0075) => unicode_escape(class, index, options.unicode).is_some_and(|escape| {
            chars_equal(value, escape.value, options.ignore_case, options.unicode)
        }),
        Some(0x0078) if hex_escape(class, index).is_some() => {
            hex_escape(class, index).is_some_and(|escape| {
                chars_equal(value, escape.value, options.ignore_case, options.unicode)
            })
        }
        Some(escaped) => chars_equal(
            regexp_control_escape(escaped),
            value,
            options.ignore_case,
            options.unicode,
        ),
        None => false,
    }
}
