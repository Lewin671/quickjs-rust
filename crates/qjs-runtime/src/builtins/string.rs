//! ECMAScript String built-in constructor, prototype methods, and exotic
//! index properties operating directly on [`JsString`] (`Latin1 | Wide`) code units.

use crate::JsString;

mod constructor;
mod indexing;
mod install;
mod iterator;
mod object_keys;
mod property;
mod prototype;

pub(crate) use object_keys::StringObjectKeys;

pub(crate) use constructor::{
    construct_string_wrapper, define_string_data, is_string_object, native_string,
    native_string_from_char_code, native_string_from_code_point, native_string_raw,
    string_from_code_point_numbers, string_object_value,
};
pub(crate) use indexing::canonical_string_index;
pub(crate) use install::{install_string, install_string_well_known_symbols};
pub(crate) use iterator::{native_string_iterator_next, native_string_prototype_iterator};
pub(crate) use property::{
    string_has_own_js_property, string_own_js_property_descriptor, string_own_property_descriptor,
    string_own_property_keys, string_own_property_names, string_property,
};
pub(crate) use prototype::{
    StringHtmlKind, StringPadKind, ascii_case, checked_string_length, ends_with_code_units,
    find_code_units, native_string_prototype_at, native_string_prototype_char_at,
    native_string_prototype_char_code_at, native_string_prototype_code_point_at,
    native_string_prototype_concat, native_string_prototype_ends_with,
    native_string_prototype_html, native_string_prototype_includes,
    native_string_prototype_index_of, native_string_prototype_is_well_formed,
    native_string_prototype_last_index_of, native_string_prototype_locale_compare,
    native_string_prototype_match, native_string_prototype_match_all,
    native_string_prototype_normalize, native_string_prototype_pad, native_string_prototype_repeat,
    native_string_prototype_replace, native_string_prototype_replace_all,
    native_string_prototype_search, native_string_prototype_slice, native_string_prototype_split,
    native_string_prototype_starts_with, native_string_prototype_substr,
    native_string_prototype_substring, native_string_prototype_to_lower_case,
    native_string_prototype_to_string, native_string_prototype_to_upper_case,
    native_string_prototype_to_well_formed, native_string_prototype_trim,
    native_string_prototype_trim_end, native_string_prototype_trim_start, push_substitution,
    starts_with_code_units, substitution_length,
};

/// Reads one UTF-16 code unit from `value` in O(1).
#[cfg(test)]
#[inline]
pub(crate) fn js_string_code_unit_at(value: &JsString, index: usize) -> Option<u16> {
    value.unit_at(index)
}

/// Returns the UTF-16 code-unit length of `value` in O(1).
#[cfg(test)]
#[inline]
pub(crate) fn js_string_code_unit_len(value: &JsString) -> usize {
    value.len_units()
}

/// Returns the one-code-unit [`JsString`] for `code_unit` (sharing the cached
/// ASCII table for `code_unit < 128`).
#[cfg(test)]
#[inline]
pub(crate) fn js_string_from_code_unit(code_unit: u16) -> JsString {
    JsString::from_code_unit(code_unit)
}

/// AdvanceStringIndex over `input` in UTF-16 code-unit coordinates.
#[inline]
pub(crate) fn advance_js_string_index(input: &JsString, index: usize, unicode: bool) -> usize {
    input.units().advance_index(index, unicode)
}

#[cfg(test)]
mod tests {
    use super::{js_string_code_unit_at, js_string_code_unit_len, js_string_from_code_unit};
    use crate::JsString;

    #[test]
    fn code_unit_len_and_at_preserve_bmp_astral_and_lone_surrogates() {
        let lone_surrogates = JsString::from_units(&[0xD800, 0xDC00, 0xDFFF]);
        for (value, expected) in [
            (JsString::from("ascii"), vec![0x61, 0x73, 0x63, 0x69, 0x69]),
            (JsString::from("café"), vec![0x63, 0x61, 0x66, 0xE9]),
            (JsString::from("A😀文"), vec![0x41, 0xD83D, 0xDE00, 0x6587]),
            (lone_surrogates, vec![0xD800, 0xDC00, 0xDFFF]),
            (JsString::from("\u{F0000}"), vec![0xDB80, 0xDC00]),
        ] {
            assert_eq!(js_string_code_unit_len(&value), expected.len());
            assert_eq!(value.to_code_units(), expected);
            for (index, code_unit) in expected.iter().enumerate() {
                assert_eq!(js_string_code_unit_at(&value, index), Some(*code_unit));
            }
            assert_eq!(js_string_code_unit_at(&value, expected.len()), None);
        }
    }

    #[test]
    fn host_utf8_egress_recombines_pairs_and_replaces_lone_surrogates() {
        let canonical = JsString::from_units(&[0xDB80, 0xDC00, 0xD800, 0x41]);
        assert_eq!(canonical.to_utf8_lossy(), "\u{F0000}\u{FFFD}A");
        assert_eq!(JsString::from("\u{F07FF}").to_utf8_lossy(), "\u{F07FF}");
    }

    #[test]
    fn private_use_code_points_expand_to_exact_utf16_pairs() {
        for code_point in 0xF0000..0xF0800 {
            let value = JsString::from_code_point(code_point);
            let mut buffer = [0; 2];
            let expected = char::from_u32(code_point)
                .expect("private-use code point is valid")
                .encode_utf16(&mut buffer)
                .to_vec();
            assert_eq!(value.to_code_units(), expected, "U+{code_point:05X}");
            assert_eq!(value.len_units(), 2, "U+{code_point:05X}");
        }
    }

    #[test]
    fn one_code_unit_strings_share_ascii_buffers() {
        let first = js_string_from_code_unit(b'a'.into());
        let second = js_string_from_code_unit(b'a'.into());
        assert!(JsString::ptr_eq(&first, &second));
        assert_eq!(first.as_ascii(), Some("a"));
        assert!(!first.is_unique());
        let latin1 = js_string_from_code_unit(0xE9);
        assert!(latin1.eq_str("é"));
        assert!(latin1.as_latin1().is_some());
        assert_eq!(
            js_string_code_unit_at(&js_string_from_code_unit(0xD800), 0),
            Some(0xD800)
        );
        assert_eq!(
            crate::eval(
                "var t = 'abc'; t[0] + t[2] + t[3] + t[-1] + 'é'[0] + t.charAt(1) + t.charAt(-1) + t.charAt(NaN) + t.charAt() + t.charAt(9) + String.fromCharCode(65) + String.fromCharCode(0x1F600) + String.fromCharCode(-1).charCodeAt(0);"
            ),
            Ok(crate::Value::string(
                "acundefinedundefinedébaaA\u{f600}65535".into()
            ))
        );
    }
}
