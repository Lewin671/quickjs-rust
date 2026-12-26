use super::{AtomDomain, AtomDomainExhausted};
use crate::JsString;

#[test]
fn equal_keys_share_one_atom_and_distinct_keys_do_not() {
    let domain = AtomDomain::new();
    let first = domain.intern("length");
    let again = domain.intern("length");
    let other = domain.intern("lengths");
    assert_eq!(first, again);
    assert_eq!(first.id(), again.id());
    assert_ne!(first, other);
    assert_ne!(first.id(), other.id());
    assert_eq!(domain.created_count(), 2);
}

#[test]
fn numeric_strings_keep_their_spelling() {
    let domain = AtomDomain::new();
    let one = domain.intern("1");
    let padded = domain.intern("01");
    let max = domain.intern("4294967295");
    let below_max = domain.intern("4294967294");
    let negative = domain.intern("-0");
    assert_ne!(one, padded);
    assert_eq!(one.array_index(), Some(1));
    assert_eq!(padded.array_index(), None);
    // 2^32 - 1 is not an array index; the largest one is 2^32 - 2.
    assert_eq!(max.array_index(), None);
    assert_eq!(below_max.array_index(), Some(4_294_967_294));
    assert_eq!(negative.array_index(), None);
    assert_eq!(padded.as_ascii(), Some("01"));
}

#[test]
fn lone_surrogates_are_exact_keys() {
    let domain = AtomDomain::new();
    let high = JsString::from_code_unit(0xD83D);
    let low = JsString::from_code_unit(0xDE00);
    let lone_high = domain.intern_js_string(&high);
    let lone_low = domain.intern_js_string(&low);
    let replacement = domain.intern("\u{FFFD}");
    assert_ne!(lone_high, lone_low);
    assert_ne!(lone_high, replacement);
    assert_eq!(lone_high.js_string().to_code_units(), vec![0xD83D]);
}

#[test]
fn a_pair_built_from_halves_is_the_whole_pair() {
    let domain = AtomDomain::new();
    let mut halves = JsString::from_code_unit(0xD83D);
    halves.append_in_place(&JsString::from_code_unit(0xDE00));
    let from_halves = domain.intern_js_string(&halves);
    let from_scalar = domain.intern("\u{1F600}");
    assert_eq!(from_halves, from_scalar);
    assert_eq!(from_halves.js_string(), &JsString::from("\u{1F600}"));
    // Reversed halves are not a pair and stay distinct.
    let reversed = domain.intern_js_string(&JsString::from_units(&[0xDE00, 0xD83D]));
    assert_ne!(reversed, from_scalar);
}

#[test]
fn sentinel_range_scalars_stay_distinct_from_lone_surrogates() {
    let domain = AtomDomain::new();
    let scalar = JsString::from("\u{F0000}");
    let lone = JsString::from_code_unit(0xD800);
    let scalar_atom = domain.intern_js_string(&scalar);
    let lone_atom = domain.intern_js_string(&lone);
    assert_ne!(scalar_atom, lone_atom);
    assert_eq!(
        scalar_atom.js_string().to_code_units(),
        vec![0xDB80, 0xDC00]
    );
    assert_eq!(domain.find("\u{F0000}"), Some(scalar_atom));
    assert_eq!(domain.find_js_string(&lone), Some(lone_atom));
}

#[test]
fn domains_do_not_share_identity() {
    let first = AtomDomain::new();
    let second = AtomDomain::new();
    let a = first.intern("x");
    let b = second.intern("x");
    assert_ne!(a, b);
    assert!(a.belongs_to(&first));
    assert!(!a.belongs_to(&second));
    assert!(b.belongs_to(&second));
    let weak = first.downgrade();
    assert!(weak.is(&first));
    assert!(!weak.is(&second));
}

#[test]
fn reclaimed_atoms_reuse_dead_ids() {
    let domain = AtomDomain::new();
    let first_id = domain.intern("transient").id();
    assert_eq!(domain.live_count(), 0);
    let second_id = domain.intern("transient").id();
    assert_eq!(second_id, first_id);
}

#[test]
fn key_churn_retention_is_bounded_by_live_atoms() {
    let domain = AtomDomain::new();
    let kept = domain.intern("kept");
    for index in 0..10_000 {
        let atom = domain.intern(&format!("churn{index}"));
        drop(atom);
    }
    assert_eq!(domain.live_count(), 1);
    assert!(
        domain.table_len() <= 2 * super::MIN_SWEEP_LEN,
        "{}",
        domain.table_len()
    );
    assert_eq!(domain.intern("kept"), kept);
}

#[test]
fn symbols_share_the_namespace_but_only_alias_by_identity() {
    let domain = AtomDomain::new();
    let first = crate::ObjectRef::new(std::collections::HashMap::new(), &domain);
    let second = crate::ObjectRef::new(std::collections::HashMap::new(), &domain);
    let text = domain.intern("same description");
    let a = domain.intern_symbol(&first);
    let again = domain.intern_symbol(&first);
    let b = domain.intern_symbol(&second);
    assert_eq!(a, again);
    assert_ne!(a, b);
    assert_ne!(a.id(), text.id());
    assert_ne!(b.id(), text.id());
    assert!(a.symbol().unwrap().ptr_eq(&first));
    assert_eq!(a.string(), None);
    assert_eq!(a.array_index(), None);
    assert_eq!(domain.lease(a.id()), Some(a.clone()));
    let id = a.id();
    drop(a);
    drop(again);
    assert!(domain.lease(id).is_none());
}

#[test]
fn symbol_and_directory_churn_is_swept_with_text_indices() {
    let domain = AtomDomain::new();
    for _ in 0..1000 {
        let symbol = crate::ObjectRef::new(std::collections::HashMap::new(), &domain);
        let lease = domain.intern_symbol(&symbol);
        assert!(domain.lease(lease.id()).is_some());
    }
    assert_eq!(domain.live_count(), 0);
    assert!(domain.table_len() <= super::MIN_SWEEP_LEN);
    let table = domain.0.table.borrow();
    assert!(table.symbols.len() <= super::MIN_SWEEP_LEN);
}

#[test]
fn test_cap_counts_simultaneously_live_records_and_reuses_both_kinds() {
    let domain = AtomDomain::with_limit(2);
    let symbol = crate::ObjectRef::new(std::collections::HashMap::new(), &domain);
    let a = domain.try_intern("a").unwrap();
    let b = domain.try_intern_symbol(&symbol).unwrap();
    assert_eq!(domain.try_intern("full"), Err(AtomDomainExhausted));
    assert_eq!(domain.find("a"), Some(a.clone()));
    let id = a.id();
    drop(a);
    let new = domain.try_intern("reused").unwrap();
    assert_eq!(new.id(), id);
    drop(b);
    assert!(domain.try_intern_symbol(&symbol).is_ok());
}

#[test]
fn latin1_non_ascii_keys_share_canonical_latin1_table() {
    let domain = AtomDomain::new();
    let from_str = domain.intern("caf\u{00E9}");
    let from_bytes = domain.intern_latin1(b"caf\xe9");
    let from_js = domain.intern_js_string(&JsString::from("caf\u{00E9}"));
    assert_eq!(from_str, from_bytes);
    assert_eq!(from_str, from_js);
    assert_eq!(domain.find("caf\u{00E9}"), Some(from_str.clone()));
    assert_eq!(domain.find_latin1(b"caf\xe9"), Some(from_str.clone()));
    assert_eq!(
        domain.find_js_string(&JsString::from("caf\u{00E9}")),
        Some(from_str)
    );
    let wide = domain.intern("\u{03B1}");
    assert_eq!(domain.find("\u{03B1}"), Some(wide.clone()));
    assert_eq!(
        domain.find_js_string(&JsString::from("\u{03B1}")),
        Some(wide)
    );
    let table = domain.0.table.borrow();
    assert_eq!(table.latin1_entries.len(), 1);
    assert_eq!(table.wide_entries.len(), 1);
}

#[test]
fn layout_ids_are_monotonic_and_key_recycle_gen_tracks_reuse() {
    let domain = AtomDomain::new();
    let id1 = domain.next_layout_id();
    let id2 = domain.next_layout_id();
    let id3 = domain.next_layout_id();
    assert!(id1.get() < id2.get() && id2.get() < id3.get());
    assert_eq!(domain.key_recycle_gen(), 0);
    let temp = domain.intern("temp");
    let temp_id = temp.id();
    assert_eq!(domain.key_recycle_gen(), 0);
    drop(temp);
    let reused = domain.intern("reused");
    assert_eq!(reused.id(), temp_id);
    assert_eq!(domain.key_recycle_gen(), 1);
}

#[test]
fn dead_wide_and_latin1_atoms_reintern_cleanly_without_duplicate_entries() {
    let domain = AtomDomain::new();
    let wide_text = "\u{00E9}\u{0100}";
    let latin1_text = "caf\u{00E9}";
    let wide_js = JsString::from(wide_text);
    let latin1_js = JsString::from(latin1_text);

    // Intern, drop all leases (leaving dead Weak entries below sweep threshold),
    // and re-intern repeatedly.
    let mut old_wide_str = None;
    let mut old_latin1_str = None;
    for round in 0..8 {
        let w = domain.intern_js_string(&wide_js);
        let l = domain.intern_js_string(&latin1_js);
        assert_eq!(domain.find_js_string(&wide_js), Some(w.clone()));
        assert_eq!(domain.find(wide_text), Some(w.clone()));
        assert_eq!(domain.find_js_string(&latin1_js), Some(l.clone()));
        assert_eq!(domain.find(latin1_text), Some(l.clone()));
        if let Some(prev) = &old_wide_str {
            assert_eq!(
                prev,
                w.js_string(),
                "dead and live wide atoms must compare equal"
            );
        }
        if let Some(prev) = &old_latin1_str {
            assert_eq!(
                prev,
                l.js_string(),
                "dead and live latin1 atoms must compare equal"
            );
        }
        if round == 0 {
            old_wide_str = Some(w.js_string().clone());
            old_latin1_str = Some(l.js_string().clone());
        }
        {
            let table = domain.0.table.borrow();
            assert_eq!(table.wide_entries.len(), 1);
            assert_eq!(table.latin1_entries.len(), 1);
        }
        drop(w);
        drop(l);
        assert!(domain.find_js_string(&wide_js).is_none());
        assert!(domain.find_js_string(&latin1_js).is_none());
    }
}

#[test]
fn wide_property_keys_remain_visible_across_reintern_and_typeof_atom_equality() {
    let value = crate::eval(
        r#"
        var bad = 0;
        for (var i = 0; i < 300; i++) {
            var key = "键" + i;
            (function () { var o = {}; o[key] = 1; })();
            var p = {};
            p[key] = 2;
            if (!(key in p) || p[key] !== 2) bad++;
        }
        var c4 = "éĀ";
        function step() {
            var e = Object.defineProperty({}, "é", { value: 1 });
            var m = {};
            m[c4] = 2;
            return e;
        }
        step();
        var oo = {};
        oo[c4] = 7;
        var typeofEq = Object.keys({ string: 1 })[0] === typeof "a";
        bad + "|" + (c4 in oo) + "|" + oo[c4] + "|" + typeofEq;
        "#,
    )
    .expect("evaluates");
    assert_eq!(value, crate::Value::string("0|true|7|true".into()));
}

#[test]
fn find_symbol_fast_and_negative_caches_respect_interning_collisions_and_weak_expiry() {
    let domain = AtomDomain::new();
    let s1 = crate::ObjectRef::new(std::collections::HashMap::new(), &domain);
    let s2 = crate::ObjectRef::new(std::collections::HashMap::new(), &domain);
    // Before any symbol is interned: fast empty miss.
    assert!(domain.find_symbol(&s1).is_none());
    assert!(domain.find_symbol(&s2).is_none());
    // Intern s1: s1 hits fast cache, s2 populates negative miss cache.
    let l1 = domain.intern_symbol(&s1);
    assert_eq!(domain.find_symbol(&s1), Some(l1.clone()));
    assert!(domain.find_symbol(&s2).is_none());
    assert!(domain.find_symbol(&s2).is_none());
    // Interning s2 must invalidate the negative miss cache immediately.
    let l2 = domain.intern_symbol(&s2);
    assert_eq!(domain.find_symbol(&s2), Some(l2.clone()));
    assert_eq!(domain.find_symbol(&s1), Some(l1.clone()));
    // Create > SYMBOL_FAST_LEN symbols to force direct-mapped collisions and
    // verify fallback + promotion both return exact leases.
    let mut extras = Vec::new();
    for _ in 0..32 {
        let sym = crate::ObjectRef::new(std::collections::HashMap::new(), &domain);
        let lease = domain.intern_symbol(&sym);
        extras.push((sym, lease));
    }
    for (sym, lease) in &extras {
        assert_eq!(domain.find_symbol(sym), Some(lease.clone()));
        assert_eq!(domain.find_symbol(sym), Some(lease.clone()));
    }
    // Dropping a lease must cause find_symbol to return None (no pinning).
    drop(l1);
    assert!(domain.find_symbol(&s1).is_none());
    assert!(domain.find_symbol(&s1).is_none());
    let l1_again = domain.intern_symbol(&s1);
    assert_eq!(domain.find_symbol(&s1), Some(l1_again));
    drop(l2);
    assert!(domain.find_symbol(&s2).is_none());
}
