use crate::{Value, eval};

#[test]
fn evaluates_math_builtins() {
    assert_eq!(
        eval("typeof Math;"),
        Ok(Value::string("object".to_owned().into()))
    );
    assert_eq!(
        eval("Object.prototype.toString.call(Math);"),
        Ok(Value::string("[object Math]".to_owned().into()))
    );
    assert_eq!(
        eval("typeof Math.PI;"),
        Ok(Value::string("number".to_owned().into()))
    );
    assert_eq!(eval("NaN === NaN;"), Ok(Value::boolean(false)));
    assert_eq!(eval("Infinity === 1 / 0;"), Ok(Value::boolean(true)));
    assert_eq!(eval("Math.abs.length;"), Ok(Value::number(1.0)));
    assert_eq!(eval("Math.acos.length;"), Ok(Value::number(1.0)));
    assert_eq!(eval("Math.acosh.length;"), Ok(Value::number(1.0)));
    assert_eq!(eval("Math.asin.length;"), Ok(Value::number(1.0)));
    assert_eq!(eval("Math.asinh.length;"), Ok(Value::number(1.0)));
    assert_eq!(eval("Math.atan.length;"), Ok(Value::number(1.0)));
    assert_eq!(eval("Math.atan2.length;"), Ok(Value::number(2.0)));
    assert_eq!(eval("Math.atanh.length;"), Ok(Value::number(1.0)));
    assert_eq!(eval("Math.cbrt.length;"), Ok(Value::number(1.0)));
    assert_eq!(eval("Math.cos.length;"), Ok(Value::number(1.0)));
    assert_eq!(eval("Math.cosh.length;"), Ok(Value::number(1.0)));
    assert_eq!(eval("Math.exp.length;"), Ok(Value::number(1.0)));
    assert_eq!(eval("Math.expm1.length;"), Ok(Value::number(1.0)));
    assert_eq!(eval("Math.f16round.length;"), Ok(Value::number(1.0)));
    assert_eq!(eval("Math.fround.length;"), Ok(Value::number(1.0)));
    assert_eq!(eval("Math.hypot.length;"), Ok(Value::number(2.0)));
    assert_eq!(eval("Math.log.length;"), Ok(Value::number(1.0)));
    assert_eq!(eval("Math.log1p.length;"), Ok(Value::number(1.0)));
    assert_eq!(eval("Math.log10.length;"), Ok(Value::number(1.0)));
    assert_eq!(eval("Math.log2.length;"), Ok(Value::number(1.0)));
    assert_eq!(eval("Math.max.length;"), Ok(Value::number(2.0)));
    assert_eq!(eval("Math.min.length;"), Ok(Value::number(2.0)));
    assert_eq!(eval("Math.pow.length;"), Ok(Value::number(2.0)));
    assert_eq!(eval("Math.random.length;"), Ok(Value::number(0.0)));
    assert_eq!(eval("Math.sqrt.length;"), Ok(Value::number(1.0)));
    assert_eq!(eval("Math.sumPrecise.length;"), Ok(Value::number(1.0)));
    assert_eq!(eval("Math.round.length;"), Ok(Value::number(1.0)));
    assert_eq!(eval("Math.sign.length;"), Ok(Value::number(1.0)));
    assert_eq!(eval("Math.sin.length;"), Ok(Value::number(1.0)));
    assert_eq!(eval("Math.sinh.length;"), Ok(Value::number(1.0)));
    assert_eq!(eval("Math.clz32.length;"), Ok(Value::number(1.0)));
    assert_eq!(eval("Math.imul.length;"), Ok(Value::number(2.0)));
    assert_eq!(eval("Math.tan.length;"), Ok(Value::number(1.0)));
    assert_eq!(eval("Math.tanh.length;"), Ok(Value::number(1.0)));
    assert_eq!(eval("Math.trunc.length;"), Ok(Value::number(1.0)));
    assert_eq!(eval("Math.abs(-7);"), Ok(Value::number(7.0)));
    assert_eq!(
        eval("1 / Math.abs(-0) === Infinity;"),
        Ok(Value::boolean(true))
    );
    assert_eq!(eval("Math.ceil(1.2);"), Ok(Value::number(2.0)));
    assert_eq!(eval("Math.floor(1.8);"), Ok(Value::number(1.0)));
    assert_eq!(eval("Math.trunc(-1.8);"), Ok(Value::number(-1.0)));
    assert_eq!(eval("Math.max(1, 9, 3);"), Ok(Value::number(9.0)));
    assert_eq!(eval("Math.max() === -Infinity;"), Ok(Value::boolean(true)));
    assert_eq!(eval("Math.min(1, -9, 3);"), Ok(Value::number(-9.0)));
    assert_eq!(eval("Math.min() === Infinity;"), Ok(Value::boolean(true)));
    assert_eq!(
        eval("1 / Math.max(-0, 0) === Infinity;"),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval("1 / Math.min(-0, 0) === -Infinity;"),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval("Math.max(1, NaN) === Math.max(1, NaN);"),
        Ok(Value::boolean(false))
    );
    assert_eq!(
        eval("Math.min(1, NaN) === Math.min(1, NaN);"),
        Ok(Value::boolean(false))
    );
    assert_eq!(eval("Math.pow(2, 8);"), Ok(Value::number(256.0)));
    assert_eq!(
        eval(
            "let random = Math.random(); typeof random === 'number' && random >= 0 && random < 1;"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval("Math.pow(2, NaN) === Math.pow(2, NaN);"),
        Ok(Value::boolean(false))
    );
    assert_eq!(
        eval("Math.pow(1, NaN) === Math.pow(1, NaN);"),
        Ok(Value::boolean(false))
    );
    assert_eq!(eval("Math.sqrt(81);"), Ok(Value::number(9.0)));
    assert_eq!(
        eval("Math.sqrt(-1) === Math.sqrt(-1);"),
        Ok(Value::boolean(false))
    );
    assert_eq!(eval("Math.round(1.5);"), Ok(Value::number(2.0)));
    assert_eq!(eval("Math.round(-1.5);"), Ok(Value::number(-1.0)));
    assert_eq!(
        eval("1 / Math.round(-0.4) === -Infinity;"),
        Ok(Value::boolean(true))
    );
    assert_eq!(eval("Math.sign(-7);"), Ok(Value::number(-1.0)));
    assert_eq!(eval("Math.sign(7);"), Ok(Value::number(1.0)));
    assert_eq!(
        eval("1 / Math.sign(-0) === -Infinity;"),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval("Math.sign(NaN) === Math.sign(NaN);"),
        Ok(Value::boolean(false))
    );
    assert_eq!(eval("Math.clz32(0);"), Ok(Value::number(32.0)));
    assert_eq!(eval("Math.clz32(1);"), Ok(Value::number(31.0)));
    assert_eq!(eval("Math.clz32(4294967295);"), Ok(Value::number(0.0)));
    assert_eq!(eval("Math.imul(2, 4);"), Ok(Value::number(8.0)));
    assert_eq!(eval("Math.imul(-1, 8);"), Ok(Value::number(-8.0)));
    assert_eq!(eval("Math.imul(4294967295, 5);"), Ok(Value::number(-5.0)));
    assert_eq!(eval("Math.sin(0);"), Ok(Value::number(0.0)));
    assert_eq!(eval("Math.cos(0);"), Ok(Value::number(1.0)));
    assert_eq!(eval("Math.tan(0);"), Ok(Value::number(0.0)));
    assert_eq!(eval("Math.asin(0);"), Ok(Value::number(0.0)));
    assert_eq!(eval("Math.atan(0);"), Ok(Value::number(0.0)));
    assert_eq!(eval("Math.atan2(0, 1);"), Ok(Value::number(0.0)));
    assert_eq!(eval("Math.cbrt(27);"), Ok(Value::number(3.0)));
    assert_eq!(eval("Math.exp(0);"), Ok(Value::number(1.0)));
    assert_eq!(eval("Math.log(1);"), Ok(Value::number(0.0)));
    assert_eq!(eval("Math.log10(1000);"), Ok(Value::number(3.0)));
    assert_eq!(eval("Math.log2(8);"), Ok(Value::number(3.0)));
    assert_eq!(
        eval("Math.acos(NaN) === Math.acos(NaN);"),
        Ok(Value::boolean(false))
    );
    assert_eq!(
        eval("Math.log(-1) === Math.log(-1);"),
        Ok(Value::boolean(false))
    );
    assert_eq!(
        eval("Math.log10(0) === -Infinity;"),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval("Math.log2(0) === -Infinity;"),
        Ok(Value::boolean(true))
    );
    assert_eq!(eval("Math.acosh(1);"), Ok(Value::number(0.0)));
    assert_eq!(eval("Math.asinh(0);"), Ok(Value::number(0.0)));
    assert_eq!(eval("Math.atanh(0);"), Ok(Value::number(0.0)));
    assert_eq!(
        eval("Math.atanh(1) === Infinity;"),
        Ok(Value::boolean(true))
    );
    assert_eq!(eval("Math.cosh(0);"), Ok(Value::number(1.0)));
    assert_eq!(eval("Math.expm1(0);"), Ok(Value::number(0.0)));
    assert_eq!(
        eval("Math.f16round(1.00048828125);"),
        Ok(Value::number(1.0))
    );
    assert_eq!(
        eval("Math.f16round(1.0009765625);"),
        Ok(Value::number(1.0009765625))
    );
    assert_eq!(eval("Math.f16round(65519);"), Ok(Value::number(65504.0)));
    assert_eq!(
        eval("Math.f16round(65520) === Infinity;"),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval("1 / Math.f16round(-0) === -Infinity;"),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval("Math.f16round(NaN) === Math.f16round(NaN);"),
        Ok(Value::boolean(false))
    );
    assert_eq!(eval("Math.fround(1.5);"), Ok(Value::number(1.5)));
    assert_eq!(
        eval("1 / Math.fround(-0) === -Infinity;"),
        Ok(Value::boolean(true))
    );
    assert_eq!(eval("Math.hypot(3, 4);"), Ok(Value::number(5.0)));
    assert_eq!(eval("Math.hypot();"), Ok(Value::number(0.0)));
    assert_eq!(
        eval("Math.hypot(Infinity, NaN) === Infinity;"),
        Ok(Value::boolean(true))
    );
    assert_eq!(eval("Math.log1p(0);"), Ok(Value::number(0.0)));
    assert_eq!(eval("Math.sumPrecise([1, 2, 3]);"), Ok(Value::number(6.0)));
    assert_eq!(
        eval("Math.sumPrecise([1e30, 0.1, -1e30]);"),
        Ok(Value::number(0.1))
    );
    assert_eq!(
        eval("1 / Math.sumPrecise([]) === -Infinity;"),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval("Math.sumPrecise([Infinity, -Infinity]) === Math.sumPrecise([Infinity, -Infinity]);"),
        Ok(Value::boolean(false))
    );
    assert_eq!(
        eval(
            "let caught = false; try { Math.sumPrecise([1, '2']); } catch (error) { caught = error instanceof TypeError; } caught;"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval("function* values() { yield 1; yield 2; } Math.sumPrecise(values());"),
        Ok(Value::number(3.0))
    );
    assert_eq!(
        eval(
            "let values = [4]; values[Symbol.iterator] = function* () { yield 1; yield 2; }; Math.sumPrecise(values);"
        ),
        Ok(Value::number(3.0))
    );
    assert_eq!(
        eval(
            "let closed = 0; let iterator = { next() { return { done: false, value: {} }; }, return() { closed += 1; return {}; } }; let iterable = { [Symbol.iterator]() { return iterator; } }; let caught = false; try { Math.sumPrecise(iterable); } catch (error) { caught = error instanceof TypeError; } caught && closed === 1;"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval("Math.log1p(-1) === -Infinity;"),
        Ok(Value::boolean(true))
    );
    assert_eq!(eval("Math.sinh(0);"), Ok(Value::number(0.0)));
    assert_eq!(eval("Math.tanh(Infinity);"), Ok(Value::number(1.0)));
    assert_eq!(
        eval("1 / Math.tanh(-0) === -Infinity;"),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval("Math.propertyIsEnumerable('PI');"),
        Ok(Value::boolean(false))
    );
    assert_eq!(
        eval("Object.getOwnPropertyDescriptor(Math, 'PI').writable;"),
        Ok(Value::boolean(false))
    );
    assert_eq!(
        eval(
            "let d = Object.getOwnPropertyDescriptor(Math, 'random'); d.enumerable + ':' + d.writable + ':' + d.configurable;"
        ),
        Ok(Value::string("false:true:true".to_owned().into()))
    );
    assert!(eval("new Math.abs(1);").is_err());
}

#[test]
fn preserves_math_abs_counted_loop_observability() {
    assert_eq!(
        eval(
            "(function () { var sum = 0; for (var i = 0; i < 100; i++) { sum += Math.abs(-1); } return sum; })();"
        ),
        Ok(Value::number(100.0))
    );
    assert_eq!(
        eval(
            "(function () { var reads = 0; Object.defineProperty(Math, 'abs', { configurable: true, get: function () { reads += 1; return function (value) { return value < 0 ? -value : value; }; } }); var sum = 0; for (var i = 0; i < 4; i++) { sum += Math.abs(-1); } return reads === 4 && sum === 4; })();"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(
            "(function () { var conversions = 0; var value = { valueOf: function () { conversions += 1; return -1; } }; var sum = 0; for (var i = 0; i < 4; i++) { sum += Math.abs(value); } return conversions === 4 && sum === 4; })();"
        ),
        Ok(Value::boolean(true))
    );
}

#[test]
fn detached_unary_math_natives_preserve_primitive_and_coercion_semantics() {
    assert_eq!(
        eval(
            "(function () { var sin = Math.sin; var sqrt = Math.sqrt; var ceil = Math.ceil; return sin(0, 99) === 0 && sqrt(81) === 9 && 1 / ceil(-0.1) === -Infinity && Number.isNaN(sin()); })();"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(
            "(function () { var sin = Math.sin; var sqrt = Math.sqrt; var conversions = 0; var value = { valueOf: function () { conversions += 1; return 0; } }; return sin(value) === 0 && sqrt('81') === 9 && conversions === 1; })();"
        ),
        Ok(Value::boolean(true))
    );
}

#[test]
fn detached_math_pow_preserves_primitive_and_coercion_semantics() {
    assert_eq!(
        eval(
            "(function () { var pow = Math.pow; return pow(2, 8, 99) === 256 && Number.isNaN(pow()) && pow(undefined, 0) === 1 && Number.isNaN(pow(1, Infinity)) && 1 / pow(-0, 3) === -Infinity; })();"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(
            "(function () { var pow = Math.pow; var conversions = []; var base = { valueOf: function () { conversions.push('base'); return 2; } }; var exponent = { valueOf: function () { conversions.push('exponent'); return 3; } }; return pow(base, exponent) === 8 && pow('4', 0.5) === 2 && conversions.join(',') === 'base,exponent'; })();"
        ),
        Ok(Value::boolean(true))
    );
}

#[test]
fn number_exponentiate_matches_ecma262_across_ieee754_matrix() {
    fn spec_number_exponentiate(base: f64, exponent: f64) -> f64 {
        if exponent.is_nan() {
            return f64::NAN;
        }
        if exponent == 0.0 {
            return 1.0;
        }
        if base.is_nan() {
            return f64::NAN;
        }
        let is_odd_integral =
            exponent.is_finite() && exponent.fract() == 0.0 && (exponent % 2.0).abs() == 1.0;
        if base == f64::INFINITY {
            return if exponent > 0.0 { f64::INFINITY } else { 0.0 };
        }
        if base == f64::NEG_INFINITY {
            return if exponent > 0.0 {
                if is_odd_integral {
                    f64::NEG_INFINITY
                } else {
                    f64::INFINITY
                }
            } else if is_odd_integral {
                -0.0
            } else {
                0.0
            };
        }
        if base == 0.0 {
            let neg_zero = base.is_sign_negative();
            return if exponent > 0.0 {
                if neg_zero && is_odd_integral {
                    -0.0
                } else {
                    0.0
                }
            } else if neg_zero && is_odd_integral {
                f64::NEG_INFINITY
            } else {
                f64::INFINITY
            };
        }
        if exponent.is_infinite() {
            let abs = base.abs();
            if abs == 1.0 {
                return f64::NAN;
            }
            return if (abs > 1.0) == (exponent > 0.0) {
                f64::INFINITY
            } else {
                0.0
            };
        }
        if base < 0.0 && exponent.fract() != 0.0 {
            return f64::NAN;
        }
        base.powf(exponent)
    }

    let pos_subnormal = f64::from_bits(1);
    let neg_subnormal = f64::from_bits((1_u64 << 63) | 1);
    let bases = [
        f64::NAN,
        f64::NEG_INFINITY,
        -4.0,
        -2.0,
        -1.0,
        -0.5,
        neg_subnormal,
        -0.0,
        0.0,
        pos_subnormal,
        0.5,
        1.0,
        2.0,
        4.0,
        f64::INFINITY,
    ];
    let exponents = [
        f64::NAN,
        f64::NEG_INFINITY,
        -2.0,
        -1.0,
        -0.5,
        -0.0,
        0.0,
        0.5,
        1.0,
        2.0,
        3.0,
        f64::INFINITY,
    ];

    for base in bases {
        for exponent in exponents {
            let actual = crate::operations::number_exponentiate(base, exponent);
            let expected = spec_number_exponentiate(base, exponent);
            if expected.is_nan() {
                assert!(
                    actual.is_nan(),
                    "expected NaN for ({base:?}) ** ({exponent:?}), got {actual:?}"
                );
            } else if expected == 0.0 || expected.is_infinite() {
                assert_eq!(
                    actual.to_bits(),
                    expected.to_bits(),
                    "sign/bit mismatch for ({base:?}) ** ({exponent:?}): got {actual:?} ({:#x}), expected {expected:?} ({:#x})",
                    actual.to_bits(),
                    expected.to_bits()
                );
            } else {
                let diff = (actual - expected).abs();
                let tol = expected.abs() * 1e-15;
                assert!(
                    diff <= tol,
                    "value mismatch for ({base:?}) ** ({exponent:?}): got {actual:?}, expected {expected:?}"
                );
            }
        }
    }

    assert_eq!(
        eval(
            "(function () { \
                return [ \
                    Object.is(Math.pow(-0, 0.5), 0), \
                    Object.is((-0) ** 0.5, 0), \
                    Object.is(Math.pow(-0, -0.5), Infinity), \
                    Object.is((-0) ** -0.5, Infinity), \
                    Object.is(Math.pow(-Infinity, 0.5), Infinity), \
                    Object.is(Math.pow(-Infinity, -0.5), 0), \
                    Object.is(Math.pow(-Infinity, -1), -0), \
                    Object.is(Math.pow(Infinity, -1), 0), \
                    Object.is(Math.pow(-0, -1), -Infinity), \
                    Object.is(Math.pow(0, -1), Infinity), \
                    Object.is(Math.pow(-0, 2), 0), \
                    Object.is(Math.pow(-0, 1), -0), \
                    Object.is(Math.pow(NaN, 0), 1), \
                    Object.is(Math.pow(NaN, -0), 1), \
                    Number.isNaN(Math.pow(-4, 0.5)), \
                    Number.isNaN(Math.pow(-4, -0.5)), \
                    Math.pow(9, 0.5) === 3, \
                    Math.pow(4, -0.5) === 0.5, \
                    Math.pow(3, 2) === 9 \
                ].every(Boolean); \
            })();"
        ),
        Ok(Value::boolean(true))
    );
}
