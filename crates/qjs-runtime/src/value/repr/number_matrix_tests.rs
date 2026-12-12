//! Exhaustive 22-case numeric, NaN-canonicalization, `Option<Value>` niche,
//! and representation matrix tests (Stage 9 proposal §5.2 + Lead Amendment 4).

use num_bigint::BigInt;

use crate::{JsString, Value, ValueKind, eval as eval_script};

#[test]
fn case_01_positive_and_negative_zero_round_trip_and_object_is() {
    let pos = Value::number(0.0);
    let neg = Value::number(-0.0);
    assert_eq!(
        pos.as_number().map(f64::to_bits),
        Some(0x0000_0000_0000_0000)
    );
    assert_eq!(
        neg.as_number().map(f64::to_bits),
        Some(0x8000_0000_0000_0000)
    );
    assert!(pos.same_value(&Value::number(0.0)));
    assert!(neg.same_value(&Value::number(-0.0)));
    assert!(!pos.same_value(&neg));
    assert_eq!(
        eval_script("[Object.is(+0, -0), Object.is(-0, -0), 1 / (-0) === -Infinity].join(',')"),
        Ok(Value::string_from_utf8("false,true,true"))
    );
}

#[test]
fn case_02_negative_zero_arithmetic_and_bitwise_coercion() {
    assert_eq!(
        eval_script(
            "[Object.is(-1 * 0, -0), Object.is(-0 + 0, +0), Object.is(-0 + -0, -0), Object.is(-0 | 0, +0)].join(',')"
        ),
        Ok(Value::string_from_utf8("true,true,true,true"))
    );
}

#[test]
fn case_03_to_int32_and_to_uint32_boundaries() {
    assert_eq!(
        eval_script(
            "[(-2147483649 | 0), (-2147483648 | 0), (2147483647 | 0), (2147483648 | 0), (4294967295 >>> 0), (4294967296 >>> 0), (-1 >>> 0)].join(',')"
        ),
        Ok(Value::string_from_utf8(
            "2147483647,-2147483648,2147483647,-2147483648,4294967295,0,4294967295"
        ))
    );
}

#[test]
fn case_04_safe_integer_boundaries() {
    assert_eq!(
        eval_script(
            "[Number.MAX_SAFE_INTEGER === 9007199254740991, Number.MIN_SAFE_INTEGER === -9007199254740991, Number.MAX_SAFE_INTEGER + 1 === Number.MAX_SAFE_INTEGER + 2].join(',')"
        ),
        Ok(Value::string_from_utf8("true,true,true"))
    );
}

#[test]
fn case_05_subnormals_and_f64_max_exact_bit_round_trip() {
    for bits in [
        0x0000_0000_0000_0001_u64, // +MIN_POSITIVE_SUBNORMAL
        0x8000_0000_0000_0001_u64, // -MIN_POSITIVE_SUBNORMAL
        0x0010_0000_0000_0000_u64, // +MIN_POSITIVE
        0x8010_0000_0000_0000_u64, // -MIN_POSITIVE
        0x7fef_ffff_ffff_ffff_u64, // +f64::MAX
        0xffef_ffff_ffff_ffff_u64, // -f64::MAX
    ] {
        let v = Value::number(f64::from_bits(bits));
        assert!(v.is_number());
        assert_eq!(v.as_number().map(f64::to_bits), Some(bits));
    }
}

#[test]
fn case_06_infinities_and_canonical_nan_variants() {
    assert_eq!(
        Value::number(f64::INFINITY).as_number().map(f64::to_bits),
        Some(0x7ff0_0000_0000_0000)
    );
    assert_eq!(
        Value::number(f64::NEG_INFINITY)
            .as_number()
            .map(f64::to_bits),
        Some(0xfff0_0000_0000_0000)
    );
    for nan_bits in [
        0x7ff8_0000_0000_0000_u64, // +qNaN
        0xfff8_0000_0000_0000_u64, // -qNaN
        0x7ff0_0000_0000_0001_u64, // +sNaN
        0xfff0_0000_0000_0001_u64, // -sNaN
        0x7fff_ffff_ffff_ffff_u64, // max +NaN payload
        0xffff_ffff_ffff_ffff_u64, // max -NaN payload
        0x7ff8_0000_cafe_f00d_u64, // arbitrary custom NaN payload
    ] {
        let v = Value::number(f64::from_bits(nan_bits));
        assert!(v.is_number(), "NaN {nan_bits:#018x} must remain a number");
        assert!(v.is_primitive());
        let decoded = v.as_number().expect("number");
        assert!(decoded.is_nan());
        assert_eq!(decoded.to_bits(), 0x7ff8_0000_0000_0000);
    }
}

#[test]
fn case_07_int32_overflow_promotes_cleanly_to_exact_f64() {
    assert_eq!(
        eval_script(
            "[2147483647 + 1, -2147483648 - 1, 100000 * 100000, -(-2147483648), 2 ** 53 - 1].join(',')"
        ),
        Ok(Value::string_from_utf8(
            "2147483648,-2147483649,10000000000,2147483648,9007199254740991"
        ))
    );
}

#[test]
fn case_08_negative_dividend_and_negative_zero_remainder() {
    assert_eq!(
        eval_script(
            "[Object.is(-4 % 2, -0), Object.is(-0 % 1, -0), (-5 % 2), (-1.5 % 1), Number.isNaN(1 % 0)].join(',')"
        ),
        Ok(Value::string_from_utf8("true,true,-1,-0.5,true"))
    );
}

#[test]
fn case_09_division_by_zero_and_fractional_results() {
    assert_eq!(
        eval_script(
            "[1 / 0 === Infinity, -1 / 0 === -Infinity, 1 / -0 === -Infinity, -1 / -0 === Infinity, Number.isNaN(0 / 0), 1 / 2 === 0.5].join(',')"
        ),
        Ok(Value::string_from_utf8("true,true,true,true,true,true"))
    );
}

#[test]
fn case_10_bitwise_and_shifts_on_non_int32_numbers() {
    assert_eq!(
        eval_script(
            "[(NaN | 0), (Infinity | 0), (-Infinity | 0), (1e20 | 0), (Math.pow(2, 32) | 0), (1 << 32), (-1 >>> 0), (0x80000000 >> 1)].join(',')"
        ),
        Ok(Value::string_from_utf8(
            "0,0,0,1661992960,0,1,4294967295,-1073741824"
        ))
    );
}

#[test]
fn case_11_number_to_string_and_property_keys() {
    assert_eq!(
        eval_script(
            "[String(-0), String(0), String(2147483648), String(0.5), ({ [-0]: 'a' })['0'], ({ [1.0]: 'b' })['1']].join(',')"
        ),
        Ok(Value::string_from_utf8("0,0,2147483648,0.5,a,b"))
    );
}

#[test]
fn case_12_dense_array_index_boundaries() {
    assert_eq!(
        eval_script(
            "const a = [10, 20]; [a[-0], a[1.0], a[1.5], a[-1], a[4294967295], a[4294967296]].map(String).join(',')"
        ),
        Ok(Value::string_from_utf8(
            "10,20,undefined,undefined,undefined,undefined"
        ))
    );
}

#[test]
fn case_13_map_and_set_key_same_value_zero() {
    assert_eq!(
        eval_script(
            "const m = new Map(); m.set(-0, 'z'); m.set(NaN, 'n'); const s = new Set([-0, +0, NaN, 0/0]); [m.get(+0), Object.is([...m.keys()][0], +0), m.get(0/0), s.size].join(',')"
        ),
        Ok(Value::string_from_utf8("z,true,n,2"))
    );
}

#[test]
fn case_14_typed_array_and_dataview_nan_and_float_bit_preservation() {
    assert_eq!(
        eval_script(
            "const buf = new ArrayBuffer(8); const dv = new DataView(buf); dv.setUint32(0, 0xffff1234, false); dv.setUint32(4, 0x56789abc, false); const f = dv.getFloat64(0, false); [Number.isNaN(f), dv.getUint32(0, false) === 0xffff1234, dv.getUint32(4, false) === 0x56789abc].join(',')"
        ),
        Ok(Value::string_from_utf8("true,true,true"))
    );
}

#[test]
fn case_15_bigint_and_number_strict_mixed_operations() {
    assert_eq!(
        eval_script(
            "[1n == 1, 1n === 1, 0n == -0, 1n < 1.5, 2n > 1.5, 1n < NaN, 1n > NaN, (() => { try { return 1n + 1; } catch (e) { return e.name; } })()].join(',')"
        ),
        Ok(Value::string_from_utf8(
            "true,false,true,true,true,false,false,TypeError"
        ))
    );
}

#[test]
fn case_16_json_stringify_and_parse_numeric_edge_cases() {
    assert_eq!(
        eval_script(
            "[JSON.stringify([-0, NaN, Infinity, -Infinity, 1e21]), Object.is(JSON.parse('-0'), -0)].join('|')"
        ),
        Ok(Value::string_from_utf8("[0,null,null,null,1e+21]|true"))
    );
}

#[test]
fn case_17_math_builtins_zero_and_nan_semantics() {
    assert_eq!(
        eval_script(
            "[Object.is(Math.min(-0, 0), -0), Object.is(Math.max(-0, 0), +0), Object.is(Math.abs(-0), +0), Object.is(Math.sign(-0), -0), Math.imul(0xffffffff, 5), Math.clz32(0)].join(',')"
        ),
        Ok(Value::string_from_utf8("true,true,true,true,-5,32"))
    );
}

#[test]
fn case_18_string_and_number_coercions_and_number_is_integer() {
    assert_eq!(
        eval_script(
            "[Number.isInteger(-0), Number.isInteger(1.0), Number.isInteger(1.5), Number.isInteger(NaN), Number.isInteger(Infinity), Object.is(+'-0', -0)].join(',')"
        ),
        Ok(Value::string_from_utf8("true,true,false,false,false,true"))
    );
}

#[test]
fn case_19_equality_and_same_value_zero_across_encodings() {
    assert_eq!(
        eval_script(
            "[-0 === 0, 1 === 1.0, NaN === NaN, Object.is(NaN, NaN), [NaN].includes(NaN)].join(',')"
        ),
        Ok(Value::string_from_utf8("true,true,false,true,true"))
    );
}

#[test]
fn case_20_extreme_nan_payloads_never_misclassified_and_buffer_untouched() {
    for raw in [
        0xffff_ffff_ffff_ffff_u64,
        0xfff8_0000_0000_0001_u64,
        0x7ff0_0000_0000_0001_u64,
    ] {
        let v = Value::number(f64::from_bits(raw));
        assert_eq!(v.kind(), ValueKind::Number);
        assert!(v.is_number());
        assert!(!v.is_undefined());
        assert!(!v.is_null());
        assert!(!v.is_boolean());
        assert!(!v.is_string());
        assert!(!v.is_bigint());
        assert_eq!(v.as_number().map(f64::to_bits), Some(0x7ff8_0000_0000_0000));
    }
}

#[test]
fn case_21_option_value_niche_and_clone_drop_round_trips() {
    let cases: [Option<Value>; 7] = [
        None,
        Some(Value::number(0.0)),
        Some(Value::number(-0.0)),
        Some(Value::undefined()),
        Some(Value::null()),
        Some(Value::boolean(false)),
        Some(Value::string(JsString::from("hello"))),
    ];
    assert!(cases[0].is_none());
    assert_eq!(
        cases[1]
            .as_ref()
            .and_then(Value::as_number)
            .map(f64::to_bits),
        Some(0x0000_0000_0000_0000)
    );
    assert_eq!(
        cases[2]
            .as_ref()
            .and_then(Value::as_number)
            .map(f64::to_bits),
        Some(0x8000_0000_0000_0000)
    );
    assert!(cases[3].as_ref().is_some_and(Value::is_undefined));
    assert!(cases[4].as_ref().is_some_and(Value::is_null));
    assert_eq!(cases[5].as_ref().and_then(Value::as_boolean), Some(false));
    assert_eq!(
        cases[6].as_ref().and_then(Value::as_js_string),
        Some(&JsString::from("hello"))
    );

    // Exercise clone, COW mutable string borrow, bigint, and debug poison under Miri.
    let mut s = Value::string(JsString::from("abc"));
    let s_clone = s.clone();
    s.as_js_string_mut()
        .expect("mutable string")
        .append_in_place(&JsString::from("def"));
    assert_eq!(s.as_js_string(), Some(&JsString::from("abcdef")));
    assert_eq!(s_clone.as_js_string(), Some(&JsString::from("abc")));

    let big = Value::bigint(BigInt::from(999_999_999_i64));
    let big_clone = big.clone();
    assert_eq!(big, big_clone);
    assert_eq!(
        big.into_bigint().map(|b| b.unwrap_or_clone()),
        Some(BigInt::from(999_999_999_i64))
    );

    let poison = Value::debug_poison();
    assert!(poison.is_debug_poison());
    assert!(poison.is_primitive());
    assert!(!poison.is_number());
    assert!(!poison.is_undefined());
    let poison_clone = poison.clone();
    assert!(poison_clone.is_debug_poison());
}

#[test]
fn case_22_hardware_nan_results_decode_as_canonical_nan() {
    use std::hint::black_box;
    for val in [
        black_box(0.0_f64) / black_box(0.0_f64),
        black_box(f64::INFINITY) - black_box(f64::INFINITY),
        black_box(0.0_f64) * black_box(f64::INFINITY),
    ] {
        let v = Value::number(val);
        let decoded = v.as_number().expect("number");
        assert!(decoded.is_nan());
        assert_eq!(decoded.to_bits(), 0x7ff8_0000_0000_0000);
    }
    assert_eq!(
        eval_script(
            "[Object.is(0 / 0, NaN), Object.is(Infinity - Infinity, NaN), Object.is(0 * Infinity, NaN)].join(',')"
        ),
        Ok(Value::string_from_utf8("true,true,true"))
    );
}

#[cfg(all(target_pointer_width = "64", not(feature = "portable-value")))]
#[test]
fn packed_encoded_number_tripwire_rejects_every_non_canonical_nan_and_tag() {
    use super::packed::{DOUBLE_OFFSET, ENCODED_CANON_NAN, is_valid_encoded_number};

    // Valid endpoints.
    assert!(is_valid_encoded_number(DOUBLE_OFFSET)); // +0.0
    assert!(is_valid_encoded_number(0x7ff1_ffff_ffff_ffff)); // +f64::MAX
    assert!(is_valid_encoded_number(0x7ff2_0000_0000_0000)); // +Infinity
    assert!(is_valid_encoded_number(ENCODED_CANON_NAN)); // canonical +qNaN
    assert!(is_valid_encoded_number(0x8002_0000_0000_0000)); // -0.0
    assert!(is_valid_encoded_number(0xfff1_ffff_ffff_ffff)); // -f64::MAX
    assert!(is_valid_encoded_number(0xfff2_0000_0000_0000)); // -Infinity

    // Rejected boundaries (Lead Amendment 4).
    assert!(!is_valid_encoded_number(0)); // Option::None niche
    assert!(!is_valid_encoded_number(0x0000_0000_0000_0008)); // heap pointer
    assert!(!is_valid_encoded_number(0x0001_0000_0000_0003)); // Undefined
    assert!(!is_valid_encoded_number(0x0001_ffff_ffff_ffff)); // below DOUBLE_OFFSET
    assert!(!is_valid_encoded_number(0x7ff2_0000_0000_0001)); // non-canonical +sNaN
    assert!(!is_valid_encoded_number(0x7ff9_ffff_ffff_ffff)); // just below ENCODED_CANON_NAN
    assert!(!is_valid_encoded_number(0x7ffa_0000_0000_0001)); // just above ENCODED_CANON_NAN
    assert!(!is_valid_encoded_number(0x8001_ffff_ffff_ffff)); // wrapped positive NaN
    assert!(!is_valid_encoded_number(0xfff2_0000_0000_0001)); // smallest negative NaN
    assert!(!is_valid_encoded_number(0xfffa_0000_0000_0000)); // x86_64 -QNaN
    assert!(!is_valid_encoded_number(0xffff_ffff_ffff_ffff)); // max negative NaN
}

#[test]
fn in_place_primitive_overwrites_and_cold_drops() {
    use crate::bytecode::frame_bank::{
        clear_slot, clear_slot_cold, copy_value_into_slot, store_bool_slot, store_number_slot,
        store_slot,
    };

    let mut num = Value::number(1.5);
    assert!(num.overwrite_if_number(f64::from_bits(0x7ff8_0000_0000_1234)));
    assert_eq!(
        num.as_number().map(f64::to_bits),
        Some(0x7ff8_0000_0000_0000)
    );
    assert!(num.overwrite_if_number(4.0));
    assert!(num.add_if_number(2.5));
    assert_eq!(num.as_number(), Some(6.5));
    assert!(!num.overwrite_if_boolean(true));

    let mut flag = Value::boolean(false);
    assert!(!flag.overwrite_if_number(1.0));
    assert!(!flag.add_if_number(1.0));
    assert!(flag.overwrite_if_boolean(true));
    assert_eq!(flag.as_boolean(), Some(true));

    let mut slot = Value::string_from_utf8("heap-owner");
    assert!(slot.is_heap_value());
    store_number_slot(&mut slot, 42.0);
    assert!(!slot.is_heap_value());
    assert_eq!(slot.as_number(), Some(42.0));

    let shared = Value::string_from_utf8("shared-heap");
    copy_value_into_slot(&mut slot, &shared);
    assert!(slot.is_heap_value());
    clear_slot_cold(&mut slot);
    assert!(slot.is_undefined());
    assert_eq!(
        shared.string_to_utf8_lossy().as_deref(),
        Some("shared-heap")
    );

    store_slot(&mut slot, shared);
    store_bool_slot(&mut slot, false);
    assert_eq!(slot.as_boolean(), Some(false));
    clear_slot(&mut slot);
    assert!(slot.is_undefined());
}
