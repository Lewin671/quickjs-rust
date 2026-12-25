//! Unicode tables and canonical WTF-16 text shared by the lexer and runtime.
//!
//! The range tables under this crate are generated from the Unicode Character
//! Database 17.0.0 (`data.rs`, decoded on demand by `tables.rs`). Resolution
//! follows the ECMAScript `RegExp` grammar
//! (sec-static-semantics-unicodematchproperty-p and friends): property and
//! value names match the canonical Unicode names and their listed aliases
//! exactly, with no loose matching.

/// Compact UCD 17.0.0 Unicode normalization (NFC, NFD, NFKC, NFKD).
pub mod normalize;
/// Canonical string builders and the lone-surrogate sentinel convention.
pub mod wtf16;

mod case_fold;
mod data;
mod norm_data;
mod tables;

pub use case_fold::{normalize_ranges, regexp_canonicalize, regexp_case_fold_closure};

/// A resolved property escape: a sorted, non-overlapping set of code-point
/// ranges, optionally negated for `\P{...}`.
///
/// `Copy` so callers can resolve a property once at match setup and cheaply
/// carry the static range slice through the per-character matching loop.
#[derive(Clone, Copy)]
pub enum PropertySet {
    Ranges(&'static [(u32, u32)]),
    ScriptUnknown,
}

impl PropertySet {
    pub fn contains(&self, code_point: u32) -> bool {
        match self {
            Self::Ranges(ranges) => ranges_contain(ranges, code_point),
            Self::ScriptUnknown => script_unknown_contains(code_point),
        }
    }
}

/// Resolve a `\p{...}` body (the text between the braces) into a property set.
///
/// Returns `None` when the body is not a valid Unicode property expression, in
/// which case the regular expression is a SyntaxError.
pub fn resolve_property(body: &str) -> Option<PropertySet> {
    if let Some((name, value)) = body.split_once('=') {
        resolve_property_value(name, value)
    } else {
        resolve_lone(body).map(PropertySet::Ranges)
    }
}

fn resolve_property_value(name: &str, value: &str) -> Option<PropertySet> {
    // No loose matching: names/values must not carry surrounding whitespace.
    if has_extra_whitespace(name) || has_extra_whitespace(value) {
        return None;
    }
    match name {
        "General_Category" | "gc" => tables::lookup_gc(value).map(PropertySet::Ranges),
        "Script" | "sc" => {
            let script_id = tables::lookup_script_id(value)?;
            if script_id == tables::SCRIPT_UNKNOWN {
                Some(PropertySet::ScriptUnknown)
            } else {
                Some(PropertySet::Ranges(tables::script_ranges_by_id(script_id)))
            }
        }
        "Script_Extensions" | "scx" => {
            let script_id = tables::lookup_script_id(value)?;
            if script_id == tables::SCRIPT_UNKNOWN {
                Some(PropertySet::ScriptUnknown)
            } else {
                Some(PropertySet::Ranges(tables::script_ext_ranges_by_id(
                    script_id,
                )))
            }
        }
        _ => None,
    }
}

fn resolve_lone(name: &str) -> Option<&'static [(u32, u32)]> {
    if has_extra_whitespace(name) {
        return None;
    }
    // A lone name is either a binary property name or a General_Category value.
    tables::lookup_binary(name).or_else(|| tables::lookup_gc(name))
}

fn has_extra_whitespace(text: &str) -> bool {
    text.is_empty() || text != text.trim()
}

/// True if `code_point` carries the Unicode `ID_Start` property. The RegExp
/// `GroupName` grammar (`RegExpIdentifierName`) is defined in terms of
/// `ID_Start`/`ID_Continue` independently of the `u` flag.
#[inline]
pub fn is_id_start(code_point: u32) -> bool {
    if code_point < 128 {
        return matches!(code_point, 0x41..=0x5A | 0x61..=0x7A);
    }
    ranges_contain(tables::prop_ranges(tables::ID_START_PROP), code_point)
}

/// True if `code_point` carries the Unicode `ID_Continue` property.
#[inline]
pub fn is_id_continue(code_point: u32) -> bool {
    if code_point < 128 {
        return matches!(code_point, 0x30..=0x39 | 0x41..=0x5A | 0x5F | 0x61..=0x7A);
    }
    ranges_contain(tables::prop_ranges(tables::ID_CONTINUE_PROP), code_point)
}

fn ranges_contain(ranges: &[(u32, u32)], code_point: u32) -> bool {
    ranges
        .binary_search_by(|&(start, end)| {
            if code_point < start {
                std::cmp::Ordering::Greater
            } else if code_point > end {
                std::cmp::Ordering::Less
            } else {
                std::cmp::Ordering::Equal
            }
        })
        .is_ok()
}

fn script_unknown_contains(code_point: u32) -> bool {
    (0xD800..=0xDFFF).contains(&code_point)
        || ranges_contain(tables::prop_ranges(tables::GC_CN_PROP), code_point)
        || ranges_contain(tables::prop_ranges(tables::GC_CO_PROP), code_point)
}

#[cfg(test)]
mod tests;
