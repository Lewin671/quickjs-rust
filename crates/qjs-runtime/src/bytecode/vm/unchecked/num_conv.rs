//! Fast unchecked-conversion numeric helpers guarded by tight range checks.
//!
//! All functions here maintain exact ECMA-262 numeric semantics while avoiding
//! unnecessary saturating `f64 -> i32/i64` clamp sequences on the common finite
//! in-range path.

/// Fast ECMA-262 `ToInt32` for an already-`f64` Number.
///
/// For `|number| < 2^32` (which rejects `NaN` and `+/-Infinity`), truncating to
/// `i64` via `f64::to_int_unchecked::<i64>` and taking the low 32 bits (`as i32`)
/// compiles to a single `cvttsd2si` on x86_64 (`fcvtzs` on aarch64) and matches
/// `ToInt32` modulo `2^32` identically. Out-of-range, infinite, and `NaN` inputs
/// delegate to [`crate::to_int32_number`].
#[inline(always)]
pub(in crate::bytecode) fn to_int32_fast(number: f64) -> i32 {
    const TWO_32: f64 = 4_294_967_296.0;
    if number.abs() < TWO_32 {
        debug_assert!(
            number.is_finite() && number > (i64::MIN as f64) && number < (i64::MAX as f64)
        );
        // SAFETY: `number.abs() < 2^32` returns false for NaN and +/-Infinity and
        // bounds the truncated value strictly within `(-2^32, 2^32)`, well inside
        // `[i64::MIN, i64::MAX]`, so `f64::to_int_unchecked::<i64>` cannot UB.
        return (unsafe { number.to_int_unchecked::<i64>() }) as i32;
    }
    crate::to_int32_number(number)
}

#[cfg(test)]
mod tests {
    use super::to_int32_fast;

    #[test]
    fn to_int32_fast_matches_reference_across_boundary_and_special_values() {
        let two_31 = 2_147_483_648.0_f64;
        let two_32 = 4_294_967_296.0_f64;
        let two_53 = 9_007_199_254_740_992.0_f64;
        let samples = [
            f64::NAN,
            f64::INFINITY,
            f64::NEG_INFINITY,
            0.0,
            -0.0,
            0.5,
            -0.5,
            1.0,
            -1.0,
            1.9,
            -1.9,
            42.999_999,
            -42.999_999,
            two_31 - 1.0,
            two_31,
            two_31 + 1.0,
            -two_31 + 1.0,
            -two_31,
            -two_31 - 1.0,
            two_32 - 1.0,
            two_32 - 0.1,
            f64::from_bits(two_32.to_bits() - 1),
            two_32,
            two_32 + 1.0,
            -two_32 + 1.0,
            -two_32 + 0.1,
            -f64::from_bits(two_32.to_bits() - 1),
            -two_32,
            -two_32 - 1.0,
            two_53 - 1.0,
            two_53,
            -two_53 + 1.0,
            -two_53,
            1e20,
            -1e20,
            f64::MAX,
            f64::MIN,
            f64::MIN_POSITIVE,
            -f64::MIN_POSITIVE,
        ];
        for x in samples {
            assert_eq!(
                to_int32_fast(x),
                crate::to_int32_number(x),
                "to_int32_fast mismatch for {x:?} (bits={:#018x})",
                x.to_bits()
            );
        }
    }
}
