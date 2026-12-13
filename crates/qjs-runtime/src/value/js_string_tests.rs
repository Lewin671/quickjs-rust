use super::{JsString, KEY_ID_ABSENT, StringUnits};
use crate::property::atom::AtomDomain;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};

fn hash_of(value: &JsString) -> u64 {
    let mut hasher = DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

#[test]
fn latin1_and_wide_storage_enforce_canonical_width_and_slice_narrowing() {
    let ascii = JsString::from("abc");
    assert!(ascii.is_ascii());
    assert_eq!(ascii.as_ascii(), Some("abc"));
    assert!(matches!(ascii.units(), StringUnits::Latin1(b"abc")));

    let latin1 = JsString::from("café\u{00FF}");
    assert!(!latin1.is_ascii());
    assert_eq!(latin1.as_ascii(), None);
    assert!(matches!(latin1.units(), StringUnits::Latin1(_)));
    assert_eq!(latin1.len_units(), 5);
    assert_eq!(latin1.unit_at(3), Some(0x00E9));
    assert_eq!(latin1.unit_at(4), Some(0x00FF));

    let wide = JsString::from("café😀");
    assert!(!wide.is_ascii());
    assert!(matches!(wide.units(), StringUnits::Wide(_)));
    assert_eq!(wide.len_units(), 6);
    assert_eq!(wide.code_point_at(4), Some(0x1F600));
    assert_eq!(wide.code_point_at(5), Some(0xDE00));

    let narrowed = wide.slice_units(0, 4);
    assert!(matches!(narrowed.units(), StringUnits::Latin1(_)));
    assert_eq!(narrowed, JsString::from("café"));
    assert_eq!(hash_of(&narrowed), hash_of(&JsString::from("café")));
}

#[test]
fn sentinel_range_scalars_and_lone_surrogates_never_collide() {
    let pua_scalar = JsString::from("\u{F0000}");
    let lone_high = JsString::from_code_unit(0xD800);
    let lone_pua_high = JsString::from_code_unit(0xDB80);
    assert_eq!(pua_scalar.len_units(), 2);
    assert_eq!(pua_scalar.to_code_units(), vec![0xDB80, 0xDC00]);
    assert_eq!(lone_high.len_units(), 1);
    assert_eq!(lone_high.to_code_units(), vec![0xD800]);
    assert_ne!(pua_scalar, lone_high);
    assert_ne!(pua_scalar, lone_pua_high);
    assert_eq!(pua_scalar.to_utf8_lossy(), "\u{F0000}");
    assert_eq!(lone_high.to_utf8_lossy(), "\u{FFFD}");

    // Lexer WTF-16 round-trip preserves both losslessly.
    assert_eq!(
        JsString::from_lexer_wtf16(&pua_scalar.to_lexer_wtf16()),
        pua_scalar
    );
    assert_eq!(
        JsString::from_lexer_wtf16(&lone_high.to_lexer_wtf16()),
        lone_high
    );
}

#[test]
fn cow_append_preserves_aliases_and_upgrades_latin1_to_wide() {
    let original = JsString::from("abc");
    let mut copy = original.clone();
    assert!(JsString::ptr_eq(&original, &copy));
    copy.append_str_in_place("d");
    assert!(!JsString::ptr_eq(&original, &copy));
    assert_eq!(original.as_ascii(), Some("abc"));
    assert_eq!(copy.as_ascii(), Some("abcd"));

    copy.append_in_place(&JsString::from_code_unit(0xD800));
    assert!(matches!(copy.units(), StringUnits::Wide(_)));
    assert_eq!(copy.len_units(), 5);
    assert_eq!(copy.unit_at(4), Some(0xD800));
}

#[test]
fn ordering_and_hashing_match_utf16_code_units_across_encodings() {
    let latin1 = JsString::from("\u{00FF}");
    let bmp = JsString::from("\u{0100}");
    let astral = JsString::from("\u{10000}"); // [0xD800, 0xDC00]
    let fffd = JsString::from("\u{FFFD}"); // [0xFFFD]
    assert!(latin1 < bmp);
    assert!(bmp < astral);
    // In UTF-16 code-unit order, U+10000 (0xD800 0xDC00) < U+FFFD (0xFFFD)!
    assert!(astral < fffd);

    let mut built = JsString::from_code_unit(0xD83D);
    built.append_in_place(&JsString::from_code_unit(0xDE00));
    let direct = JsString::from("😀");
    assert_eq!(built, direct);
    assert_eq!(hash_of(&built), hash_of(&direct));
}

#[test]
fn property_key_memo_is_find_only_domain_checked_and_cleared_on_mutation() {
    let a = AtomDomain::new();
    let b = AtomDomain::new();
    let mut text = JsString::from("key");
    assert!(text.property_key_lease(&a).is_none());
    assert!(a.find("key").is_none());
    let ak = a.intern("key");
    let bk = b.intern("key");
    assert_eq!(text.property_key_lease(&a), Some(ak.clone()));
    assert_eq!(text.property_key_lease(&b), Some(bk));
    let alias = text.clone();
    text.append_str_in_place("2");
    assert!(text.property_key_lease(&a).is_none());
    assert_eq!(alias.property_key_lease(&a), Some(ak));
    drop(alias);
    text.append_str_in_place("3");
    assert_eq!(text.0.key_domain.get(), 0);
    assert_eq!(text.0.key_id.get(), 0);
    assert!(text.0.key_owner.borrow().is_none());
}

#[test]
fn intern_property_key_lease_reuses_live_lease_and_clears_on_mutation() {
    let a = AtomDomain::new();
    let b = AtomDomain::new();
    let mut text = JsString::from("dynamicKey");
    let ak = text.intern_property_key_lease(&a);
    assert_eq!(text.property_key_lease(&a), Some(ak.clone()));
    assert_eq!(text.intern_property_key_lease(&a), ak);
    let bk = text.intern_property_key_lease(&b);
    assert!(bk.belongs_to(&b));
    assert_eq!(text.property_key_lease(&b), Some(bk.clone()));
    text.append_str_in_place("_mut");
    assert_eq!(text.0.key_domain.get(), 0);
    assert_eq!(text.0.key_id.get(), 0);
    assert!(text.0.key_owner.borrow().is_none());
    assert!(text.property_key_lease(&a).is_none());
    let ak2 = text.intern_property_key_lease(&a);
    assert_ne!(ak2, ak);
}

#[test]
fn property_key_id_caches_present_absent_and_invalidates_on_intern_or_recycle() {
    let domain = AtomDomain::limited_for_test(2);
    let text = JsString::from("alpha");
    assert_eq!(text.property_key_id(&domain), None);
    assert_eq!(text.0.key_id.get(), KEY_ID_ABSENT);
    assert_eq!(text.0.key_domain.get(), domain.identity_ptr());

    // Interning bumps `intern_gen`, invalidating the negative cache.
    let alpha = domain.intern("alpha");
    assert_eq!(alpha.js_string().0.key_id.get(), alpha.id().get());
    assert_eq!(text.property_key_id(&domain), Some(alpha.id()));
    assert_eq!(text.0.key_id.get(), alpha.id().get());

    // Recycling an unrelated id bumps `key_recycle_gen`, and `alpha` re-validates.
    let beta = domain.intern("beta");
    drop(beta);
    let gamma = domain.intern("gamma");
    assert_eq!(text.property_key_id(&domain), Some(alpha.id()));
    assert_eq!(text.0.key_gen(), domain.key_recycle_gen());

    // Dropping `alpha` and recycling its id for `"delta"` must not alias `text`.
    let alpha_id = alpha.id();
    drop(alpha);
    let delta = domain.intern("delta");
    assert_eq!(delta.id(), alpha_id);
    assert_eq!(text.property_key_id(&domain), None);
    drop(gamma);
    drop(delta);
}
