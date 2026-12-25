use super::{PropertySet, data, is_id_continue, is_id_start, resolve_property};

fn matches(body: &str, code_point: u32) -> bool {
    resolve_property(body)
        .expect("property should resolve")
        .contains(code_point)
}

fn fnv_mix(hash: u64, value: u64) -> u64 {
    (hash ^ value).wrapping_mul(0x0100_0000_01b3)
}

fn fnv_str(mut hash: u64, text: &str) -> u64 {
    for &byte in text.as_bytes() {
        hash = fnv_mix(hash, u64::from(byte));
    }
    fnv_mix(hash, 0xff)
}

fn fnv_ranges(mut hash: u64, ranges: &[(u32, u32)]) -> u64 {
    for &(start, end) in ranges {
        hash = fnv_mix(hash, u64::from(start));
        hash = fnv_mix(hash, u64::from(end));
    }
    fnv_mix(hash, ranges.len() as u64)
}

fn assert_normalized_and_contains_boundaries(set: PropertySet) {
    let PropertySet::Ranges(ranges) = set else {
        return;
    };
    assert!(!ranges.is_empty(), "property ranges must be non-empty");
    let mut prev_end: Option<u32> = None;
    for &(start, end) in ranges {
        assert!(start <= end && end <= 0x10_FFFF);
        if let Some(prev) = prev_end {
            assert!(
                start > prev + 1,
                "ranges must be strictly disjoint and non-adjacent: ({prev:#x}, {start:#x})"
            );
        }
        if start > 0 {
            assert!(!set.contains(start - 1));
        }
        assert!(set.contains(start));
        assert!(set.contains(start + (end - start) / 2));
        assert!(set.contains(end));
        if end < 0x10_FFFF {
            assert!(!set.contains(end + 1));
        }
        prev_end = Some(end);
    }
}

fn entry_name(entry: &(u16, u8, u8)) -> &'static str {
    let start = usize::from(entry.0);
    let end = start + usize::from(entry.1);
    std::str::from_utf8(&data::NAME_BYTES[start..end]).expect("ASCII name")
}

#[test]
fn general_category_lone_and_qualified() {
    // Decimal_Number via short, long, alias, and qualified forms.
    for body in [
        "Nd",
        "Decimal_Number",
        "gc=Nd",
        "gc=digit",
        "General_Category=Decimal_Number",
    ] {
        assert!(matches(body, 0x30), "`{body}` should match '0'");
        assert!(!matches(body, 0x41), "`{body}` should not match 'A'");
    }
}

#[test]
fn general_category_groups() {
    assert!(matches("L", 0x41)); // letter
    assert!(matches("Letter", 0x41));
    assert!(!matches("L", 0x30));
    assert!(matches("N", 0x30)); // number
    assert!(matches("P", '!' as u32)); // punctuation
}

#[test]
fn binary_properties() {
    assert!(matches("ASCII", 0x41));
    assert!(!matches("ASCII", 0x100));
    assert!(matches("Any", 0x10FFFF));
    assert!(matches("White_Space", 0x20));
    assert!(matches("Alphabetic", 0x41));
    assert!(matches("Alpha", 0x41)); // alias
    assert!(matches("Hex_Digit", 0x46));
}

#[test]
fn scripts_and_extensions() {
    assert!(matches("Script=Latin", 0x41));
    assert!(matches("sc=Latn", 0x41)); // script alias
    assert!(matches("Script=Greek", 0x3B1));
    assert!(matches("Script_Extensions=Latin", 0x41));
    assert!(matches("scx=Grek", 0x3B1));
}

#[test]
fn unknown_script_covers_unassigned_private_use_and_surrogates() {
    assert!(matches("Script=Unknown", 0x038B)); // unassigned
    assert!(matches("Script=Zzzz", 0xE000)); // private-use
    assert!(matches("sc=Unknown", 0xD800)); // surrogate
    assert!(matches("Script_Extensions=Unknown", 0x038B));
    assert!(matches("scx=Zzzz", 0xE000));
    assert!(!matches("Script=Unknown", 0x41));
    assert!(!matches("Script_Extensions=Unknown", 0x41));
}

#[test]
fn rejects_invalid() {
    // Loose matching (surrounding whitespace) is not allowed.
    assert!(resolve_property(" ASCII ").is_none());
    assert!(resolve_property("General_Category = Uppercase_Letter").is_none());
    // Non-binary property name used as a lone name.
    assert!(resolve_property("General_Category").is_none());
    assert!(resolve_property("Script").is_none());
    // Unsupported / non-existent properties and removed dead aliases.
    for invalid in [
        "Hyphen",
        "Other_Alphabetic",
        "Line_Break",
        "Age",
        "Block",
        "Bidi_Class",
        "Canonical_Combining_Class",
        "East_Asian_Width",
        "Word_Break",
        "kRSUnicode",
        "cjkMandarin",
        "Script=Hrkt",
        "Script=Katakana_Or_Hiragana",
        "scx=Hrkt",
        "scx=Katakana_Or_Hiragana",
        "FooBar",
        "gc=FooBar",
        "Script=Combining",
        "gc=",
    ] {
        assert!(
            resolve_property(invalid).is_none(),
            "`{invalid}` must not resolve"
        );
    }
}

#[test]
fn case_sensitive_names() {
    // Canonical names and listed aliases match; arbitrary case folding does not.
    assert!(resolve_property("ascii").is_none());
    assert!(resolve_property("DECIMAL_NUMBER").is_none());
}

#[test]
fn all_properties_match_ucd17_baseline_bit_for_bit() {
    // 1. All 99 valid binary names (53 canonical + 46 aliases).
    assert_eq!(data::BIN_NAMES.len(), 99);
    let mut h_bin = 0xcbf2_9ce4_8422_2325u64;
    for entry in data::BIN_NAMES {
        let name = entry_name(entry);
        let set = resolve_property(name).expect("binary property should resolve");
        assert_normalized_and_contains_boundaries(set);
        let PropertySet::Ranges(ranges) = set else {
            panic!("binary property `{name}` must be Ranges");
        };
        h_bin = fnv_str(h_bin, name);
        h_bin = fnv_ranges(h_bin, ranges);
    }
    assert_eq!(h_bin, 0xd661_ac2c_18c7_814e);

    // 2. All 80 valid General_Category names (38 canonical + 42 aliases),
    // verified via lone, `gc=`, and `General_Category=` forms.
    assert_eq!(data::GC_NAMES.len(), 80);
    let mut h_gc = 0xcbf2_9ce4_8422_2325u64;
    for entry in data::GC_NAMES {
        let name = entry_name(entry);
        let lone = resolve_property(name).expect("lone GC should resolve");
        let gc_short = resolve_property(&format!("gc={name}")).expect("gc= should resolve");
        let gc_long = resolve_property(&format!("General_Category={name}"))
            .expect("General_Category= should resolve");
        assert_normalized_and_contains_boundaries(lone);
        let (PropertySet::Ranges(r1), PropertySet::Ranges(r2), PropertySet::Ranges(r3)) =
            (lone, gc_short, gc_long)
        else {
            panic!("GC `{name}` must be Ranges");
        };
        assert_eq!(r1, r2);
        assert_eq!(r1, r3);
        h_gc = fnv_str(h_gc, name);
        h_gc = fnv_ranges(h_gc, r1);
    }
    assert_eq!(h_gc, 0x040a_9ecf_365d_175b);

    // 3. All 344 valid Script and Script_Extensions names.
    assert_eq!(data::SCRIPT_NAMES.len(), 344);
    let mut h_sc = 0xcbf2_9ce4_8422_2325u64;
    let mut h_scx = 0xcbf2_9ce4_8422_2325u64;
    for entry in data::SCRIPT_NAMES {
        let name = entry_name(entry);
        let sc = resolve_property(&format!("Script={name}")).expect("Script= should resolve");
        let sc_short = resolve_property(&format!("sc={name}")).expect("sc= should resolve");
        let scx = resolve_property(&format!("Script_Extensions={name}"))
            .expect("Script_Extensions= should resolve");
        let scx_short = resolve_property(&format!("scx={name}")).expect("scx= should resolve");
        assert_normalized_and_contains_boundaries(sc);
        assert_normalized_and_contains_boundaries(scx);
        h_sc = fnv_str(h_sc, name);
        h_scx = fnv_str(h_scx, name);
        match (sc, sc_short) {
            (PropertySet::ScriptUnknown, PropertySet::ScriptUnknown) => {
                h_sc = fnv_mix(h_sc, 0xdead_beef);
            }
            (PropertySet::Ranges(r1), PropertySet::Ranges(r2)) => {
                assert_eq!(r1, r2);
                h_sc = fnv_ranges(h_sc, r1);
            }
            _ => panic!("Script/sc mismatch for `{name}`"),
        }
        match (scx, scx_short) {
            (PropertySet::ScriptUnknown, PropertySet::ScriptUnknown) => {
                h_scx = fnv_mix(h_scx, 0xdead_beef);
            }
            (PropertySet::Ranges(r1), PropertySet::Ranges(r2)) => {
                assert_eq!(r1, r2);
                h_scx = fnv_ranges(h_scx, r1);
            }
            _ => panic!("Script_Extensions/scx mismatch for `{name}`"),
        }
    }
    assert_eq!(h_sc, 0x4638_dd35_06ec_2bc6);
    assert_eq!(h_scx, 0x4db0_b419_2d4e_75e6);
}

fn expand_bitset(set: PropertySet) -> Vec<bool> {
    let mut bits = vec![false; 0x11_0000];
    match set {
        PropertySet::Ranges(ranges) => {
            for &(start, end) in ranges {
                bits[start as usize..=end as usize].fill(true);
            }
        }
        PropertySet::ScriptUnknown => {
            for (cp, slot) in bits.iter_mut().enumerate() {
                *slot = set.contains(cp as u32);
            }
        }
    }
    bits
}

#[test]
fn exhaustive_all_code_points_id_and_unknown_and_algebra() {
    let id_start_bits = expand_bitset(resolve_property("ID_Start").unwrap());
    let id_continue_bits = expand_bitset(resolve_property("ID_Continue").unwrap());
    let sc_unknown = resolve_property("Script=Unknown").unwrap();
    let scx_unknown = resolve_property("Script_Extensions=Unknown").unwrap();
    let cn_bits = expand_bitset(resolve_property("Cn").unwrap());
    let co_bits = expand_bitset(resolve_property("Co").unwrap());
    let cs_bits = expand_bitset(resolve_property("Cs").unwrap());
    let assigned_bits = expand_bitset(resolve_property("Assigned").unwrap());
    let l_bits = expand_bitset(resolve_property("L").unwrap());
    let lu_bits = expand_bitset(resolve_property("Lu").unwrap());
    let ll_bits = expand_bitset(resolve_property("Ll").unwrap());
    let lt_bits = expand_bitset(resolve_property("Lt").unwrap());
    let lm_bits = expand_bitset(resolve_property("Lm").unwrap());
    let lo_bits = expand_bitset(resolve_property("Lo").unwrap());
    let cased_bits = expand_bitset(resolve_property("Cased").unwrap());
    let upper_bits = expand_bitset(resolve_property("Uppercase").unwrap());
    let lower_bits = expand_bitset(resolve_property("Lowercase").unwrap());

    let mut h_ids = 0xcbf2_9ce4_8422_2325u64;
    let mut c_ids = 0u32;
    let mut h_idc = 0xcbf2_9ce4_8422_2325u64;
    let mut c_idc = 0u32;
    let mut h_unk = 0xcbf2_9ce4_8422_2325u64;
    let mut c_unk = 0u32;

    for cp in 0..=0x10_FFFFu32 {
        let i = cp as usize;
        let ids = is_id_start(cp);
        assert_eq!(ids, id_start_bits[i], "ID_Start mismatch at {cp:#x}");
        if ids {
            h_ids = fnv_mix(h_ids, u64::from(cp));
            c_ids += 1;
        }

        let idc = is_id_continue(cp);
        assert_eq!(idc, id_continue_bits[i], "ID_Continue mismatch at {cp:#x}");
        if idc {
            h_idc = fnv_mix(h_idc, u64::from(cp));
            c_idc += 1;
        }

        let unk = sc_unknown.contains(cp);
        assert_eq!(unk, scx_unknown.contains(cp));
        assert_eq!(
            unk,
            cn_bits[i] || co_bits[i] || cs_bits[i],
            "Script=Unknown mismatch at {cp:#x}"
        );
        if unk {
            h_unk = fnv_mix(h_unk, u64::from(cp));
            c_unk += 1;
        }

        assert_eq!(assigned_bits[i], !cn_bits[i]);
        assert_eq!(
            l_bits[i],
            lu_bits[i] || ll_bits[i] || lt_bits[i] || lm_bits[i] || lo_bits[i]
        );
        assert_eq!(cased_bits[i], upper_bits[i] || lower_bits[i] || lt_bits[i]);
    }

    assert_eq!((c_ids, h_ids), (145_916, 0x6677_6382_2f85_4796));
    assert_eq!((c_idc, h_idc), (149_240, 0x5183_a360_9b49_03fc));
    assert_eq!((c_unk, h_unk), (954_246, 0xf2f9_f56b_3dda_23c4));
}

#[test]
fn normalize_curated_hangul_combining_and_astral() {
    use super::normalize::{nfc, nfd, nfkc, nfkd};

    // ASCII fast path
    assert_eq!(nfc(""), "");
    assert_eq!(nfc("hello 123"), "hello 123");
    assert_eq!(nfd("hello 123"), "hello 123");
    assert_eq!(nfkc("hello 123"), "hello 123");
    assert_eq!(nfkd("hello 123"), "hello 123");

    // Basic Latin, Angstrom, ligatures, long-s + dot below
    assert_eq!(nfc("o\u{0308}"), "\u{00F6}");
    assert_eq!(nfd("\u{00F6}"), "o\u{0308}");
    assert_eq!(nfc("\u{212B}"), "\u{00C5}");
    assert_eq!(nfd("\u{212B}"), "A\u{030A}");
    assert_eq!(nfkc("\u{FB00}"), "ff");
    assert_eq!(nfkd("\u{1E9B}\u{0323}"), "s\u{0323}\u{0307}");
    assert_eq!(nfkc("\u{1E9B}\u{0323}"), "\u{1E69}");

    // Canonical ordering & blocking
    assert_eq!(nfd("e\u{0301}\u{0323}"), "e\u{0323}\u{0301}");
    assert_eq!(nfc("e\u{0323}\u{0301}"), "\u{1EB9}\u{0301}");
    assert_eq!(nfc("e\u{0301}\u{0323}"), "\u{1EB9}\u{0301}");
    assert_eq!(nfc("a\u{0300}\u{0301}"), "\u{00E0}\u{0301}");
    assert_eq!(nfc("\u{0300}\u{0323}a\u{0301}"), "\u{0323}\u{0300}\u{00E1}");

    // Hangul decomposition, composition, and blocking by intervening combining mark
    assert_eq!(nfd("\u{AC00}"), "\u{1100}\u{1161}");
    assert_eq!(nfd("\u{AC01}"), "\u{1100}\u{1161}\u{11A8}");
    assert_eq!(nfc("\u{1100}\u{1161}"), "\u{AC00}");
    assert_eq!(nfc("\u{1100}\u{1161}\u{11A8}"), "\u{AC01}");
    assert_eq!(nfc("\u{AC00}\u{11A8}"), "\u{AC01}");
    assert_eq!(nfc("\u{AC01}\u{11A8}"), "\u{AC01}\u{11A8}");
    assert_eq!(nfc("\u{1100}\u{0301}\u{1161}"), "\u{1100}\u{0301}\u{1161}");
    assert_eq!(nfc("\u{AC00}\u{0301}\u{11A8}"), "\u{AC00}\u{0301}\u{11A8}");

    // Indic starter+starter composition, Tibetan exclusions, astral compositions
    assert_eq!(nfc("\u{09C7}\u{09BE}"), "\u{09CB}");
    assert_eq!(nfc("\u{0F71}\u{0F72}"), "\u{0F71}\u{0F72}");
    assert_eq!(nfd("\u{0F73}"), "\u{0F71}\u{0F72}");
    assert_eq!(nfc("\u{0F73}"), "\u{0F71}\u{0F72}");
    assert_eq!(nfc("\u{11099}\u{110BA}"), "\u{1109A}");
    assert_eq!(nfc("\u{1611E}\u{1611E}\u{1611F}"), "\u{16126}");
    assert_eq!(nfc("\u{16D63}\u{16D67}\u{16D67}"), "\u{16D6A}");
    assert_eq!(nfc("\u{105D2}\u{0307}"), "\u{105C9}");
    assert_eq!(nfkc("\u{1D400}\u{FF21}\u{FF76}\u{FF9E}"), "AA\u{30AC}");

    // UAX #15 idempotence and cross-form identities
    for sample in [
        "e\u{0301}\u{0323}",
        "\u{1E9B}\u{0323}",
        "\u{1100}\u{1161}\u{11A8}\u{0301}",
        "\u{1611E}\u{1611E}\u{1611F}",
        "\u{212B}\u{FB03}\u{0F73}\u{03D3}",
    ] {
        assert_eq!(nfc(&nfd(sample)), nfc(sample));
        assert_eq!(nfd(&nfc(sample)), nfd(sample));
        assert_eq!(nfkc(&nfkd(sample)), nfkc(sample));
        assert_eq!(nfkd(&nfkc(sample)), nfkd(sample));
    }
}

#[test]
fn normalize_exhaustive_all_ucd17_scalars() {
    use super::normalize::{nfc, nfd, nfkc, nfkd};

    let mut h_nfc = 0xcbf2_9ce4_8422_2325u64;
    let mut h_nfd = 0xcbf2_9ce4_8422_2325u64;
    let mut h_nfkc = 0xcbf2_9ce4_8422_2325u64;
    let mut h_nfkd = 0xcbf2_9ce4_8422_2325u64;
    let mut utf8 = [0u8; 4];

    let mix_chars = |mut h: u64, s: &str| {
        for ch in s.chars() {
            h = fnv_mix(h, u64::from(ch as u32));
        }
        fnv_mix(h, 0xFFFF_FFFF)
    };

    for cp in 0..=0x10_FFFFu32 {
        let Some(ch) = char::from_u32(cp) else {
            continue;
        };
        let s = ch.encode_utf8(&mut utf8);
        h_nfc = mix_chars(h_nfc, &nfc(s));
        h_nfd = mix_chars(h_nfd, &nfd(s));
        h_nfkc = mix_chars(h_nfkc, &nfkc(s));
        h_nfkd = mix_chars(h_nfkd, &nfkd(s));
    }

    assert_eq!(h_nfc, 0xc1a3_373a_daf6_475d);
    assert_eq!(h_nfd, 0xcdc0_3aad_e9be_ca9a);
    assert_eq!(h_nfkc, 0x6ca6_4fcb_a06d_d5b5);
    assert_eq!(h_nfkd, 0x950a_e9ed_ad43_7365);
}
