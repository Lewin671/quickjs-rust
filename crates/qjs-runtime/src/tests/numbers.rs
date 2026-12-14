use crate::{Value, eval};

#[test]
fn evaluates_number_builtins() {
    assert_eq!(
        eval("typeof Number;"),
        Ok(Value::string("function".to_owned().into()))
    );
    assert_eq!(eval("Number.length;"), Ok(Value::number(1.0)));
    assert_eq!(eval("Number();"), Ok(Value::number(0.0)));
    assert_eq!(
        eval("Number(undefined) === Number(undefined);"),
        Ok(Value::boolean(false))
    );
    assert_eq!(eval("Number('10');"), Ok(Value::number(10.0)));
    assert_eq!(eval("Number('0b11');"), Ok(Value::number(3.0)));
    assert_eq!(eval("Number('0B010');"), Ok(Value::number(2.0)));
    assert_eq!(eval("Number('0o77');"), Ok(Value::number(63.0)));
    assert_eq!(eval("Number('0O010');"), Ok(Value::number(8.0)));
    assert_eq!(eval("Number(true);"), Ok(Value::number(1.0)));
    assert_eq!(eval("Number(null);"), Ok(Value::number(0.0)));
    assert_eq!(
        eval("Number.prototype.constructor === Number;"),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval("Number.prototype.toString.length;"),
        Ok(Value::number(1.0))
    );
    assert_eq!(
        eval("Number.prototype.toLocaleString.length;"),
        Ok(Value::number(0.0))
    );
    assert_eq!(
        eval("Number.prototype.toFixed.length;"),
        Ok(Value::number(1.0))
    );
    assert_eq!(
        eval("Number.prototype.toExponential.length;"),
        Ok(Value::number(1.0))
    );
    assert_eq!(
        eval("Number.prototype.toPrecision.length;"),
        Ok(Value::number(1.0))
    );
    assert_eq!(
        eval("Number.prototype.valueOf.length;"),
        Ok(Value::number(0.0))
    );
    assert_eq!(
        eval("let n = 10; n.toString();"),
        Ok(Value::string("10".to_owned().into()))
    );
    assert_eq!(
        eval("(10).toLocaleString();"),
        Ok(Value::string("10".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let d = Object.getOwnPropertyDescriptor(Number.prototype, 'toLocaleString'); (d.value === Number.prototype.toLocaleString) + ':' + d.writable + ':' + d.enumerable + ':' + d.configurable;"
        ),
        Ok(Value::string("true:true:false:true".to_owned().into()))
    );
    assert_eq!(
        eval("let n = 255; n.toString(16);"),
        Ok(Value::string("ff".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let caught = false; try { (3).toString(1); } catch (error) { caught = error instanceof RangeError; } caught;"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(
            "let caught = false; try { (3).toString(37); } catch (error) { caught = error instanceof RangeError; } caught;"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval("let n = 1e21; n.toString();"),
        Ok(Value::string("1e+21".to_owned().into()))
    );
    assert_eq!(
        eval("let n = 1e-7; n.toString();"),
        Ok(Value::string("1e-7".to_owned().into()))
    );
    assert_eq!(
        eval("String.prototype.trim.call(1000000000000000000000);"),
        Ok(Value::string("1e+21".to_owned().into()))
    );
    assert_eq!(eval("let n = 10; n.valueOf();"), Ok(Value::number(10.0)));
    assert_eq!(
        eval("(new Number(7)).toString();"),
        Ok(Value::string("7".to_owned().into()))
    );
    assert_eq!(
        eval("(1000000000000000128).toString();"),
        Ok(Value::string("1000000000000000100".to_owned().into()))
    );
    assert_eq!(
        eval("(1.25).toFixed(1);"),
        Ok(Value::string("1.3".to_owned().into()))
    );
    assert_eq!(
        eval("(1.25).toFixed(2);"),
        Ok(Value::string("1.25".to_owned().into()))
    );
    assert_eq!(
        eval("(1000000000000000128).toFixed(0);"),
        Ok(Value::string("1000000000000000128".to_owned().into()))
    );
    assert_eq!(
        eval("(new Number(7)).toFixed(2);"),
        Ok(Value::string("7.00".to_owned().into()))
    );
    assert_eq!(
        eval("Number.prototype.toFixed.call(-0, 2);"),
        Ok(Value::string("0.00".to_owned().into()))
    );
    assert_eq!(
        eval("(1e21).toFixed(2);"),
        Ok(Value::string("1e+21".to_owned().into()))
    );
    assert_eq!(
        eval("NaN.toFixed(2);"),
        Ok(Value::string("NaN".to_owned().into()))
    );
    assert_eq!(
        eval("(12.345).toExponential();"),
        Ok(Value::string("1.2345e+1".to_owned().into()))
    );
    assert_eq!(
        eval("(12.345).toExponential(2);"),
        Ok(Value::string("1.23e+1".to_owned().into()))
    );
    assert_eq!(
        eval("(123.456).toExponential([2]);"),
        Ok(Value::string("1.23e+2".to_owned().into()))
    );
    assert_eq!(
        eval("(1).toExponential(0);"),
        Ok(Value::string("1e+0".to_owned().into()))
    );
    assert_eq!(
        eval("(25).toExponential(0);"),
        Ok(Value::string("3e+1".to_owned().into()))
    );
    assert_eq!(
        eval("(12345).toExponential(3);"),
        Ok(Value::string("1.235e+4".to_owned().into()))
    );
    assert_eq!(
        eval("Number.prototype.toExponential.call(-0, 2);"),
        Ok(Value::string("0.00e+0".to_owned().into()))
    );
    assert_eq!(
        eval("(new Number(7)).toExponential(1);"),
        Ok(Value::string("7.0e+0".to_owned().into()))
    );
    assert_eq!(
        eval("NaN.toExponential(101);"),
        Ok(Value::string("NaN".to_owned().into()))
    );
    assert_eq!(
        eval("Infinity.toExponential(101);"),
        Ok(Value::string("Infinity".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let calls = 0; NaN.toExponential({ valueOf: function() { calls++; return 1; } }); calls;"
        ),
        Ok(Value::number(1.0))
    );
    assert_eq!(
        eval("(123.456).toPrecision();"),
        Ok(Value::string("123.456".to_owned().into()))
    );
    assert_eq!(
        eval("(123.456).toPrecision(5);"),
        Ok(Value::string("123.46".to_owned().into()))
    );
    assert_eq!(
        eval("(123.456).toPrecision(2);"),
        Ok(Value::string("1.2e+2".to_owned().into()))
    );
    assert_eq!(
        eval("(123.456).toPrecision([2]);"),
        Ok(Value::string("1.2e+2".to_owned().into()))
    );
    assert_eq!(
        eval("(0.0001234).toPrecision(5);"),
        Ok(Value::string("0.00012340".to_owned().into()))
    );
    assert_eq!(
        eval("(1e-7).toPrecision(2);"),
        Ok(Value::string("1.0e-7".to_owned().into()))
    );
    assert_eq!(
        eval("(new Number(7)).toPrecision(3);"),
        Ok(Value::string("7.00".to_owned().into()))
    );
    assert_eq!(
        eval("NaN.toPrecision(101);"),
        Ok(Value::string("NaN".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let calls = 0; NaN.toPrecision({ valueOf: function() { calls++; return 1 / 0; } }); calls;"
        ),
        Ok(Value::number(1.0))
    );
    assert_eq!(eval("(new Number(7)).valueOf();"), Ok(Value::number(7.0)));
    assert_eq!(
        eval("let n = new Number(7); n.tag = Object.prototype.toString; n.tag();"),
        Ok(Value::string("[object Number]".to_owned().into()))
    );
    assert!(eval("let o = Object.create(Number.prototype); o.valueOf();").is_err());
    assert!(eval("let o = Object.create(Number.prototype); o.toFixed();").is_err());
    assert!(eval("let o = Object.create(Number.prototype); o.toExponential();").is_err());
    assert!(eval("let o = Object.create(Number.prototype); o.toPrecision();").is_err());
    assert_eq!(
        eval(
            "let caught = false; try { (3).toFixed(101); } catch (error) { caught = error instanceof RangeError; } caught;"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(
            "let caught = false; try { (3).toExponential(101); } catch (error) { caught = error instanceof RangeError; } caught;"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(
            "let caught = false; try { (3).toPrecision(0); } catch (error) { caught = error instanceof RangeError; } caught;"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval("Number('abc') === Number('abc');"),
        Ok(Value::boolean(false))
    );
    assert_eq!(
        eval("Number('0b2') === Number('0b2');"),
        Ok(Value::boolean(false))
    );
    assert_eq!(
        eval("Number('+0o10') === Number('+0o10');"),
        Ok(Value::boolean(false))
    );
    assert_eq!(
        eval("Number.NaN === Number.NaN;"),
        Ok(Value::boolean(false))
    );
    assert_eq!(
        eval("Number.POSITIVE_INFINITY === Infinity;"),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval("Number.NEGATIVE_INFINITY === -Infinity;"),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval("Number.MAX_SAFE_INTEGER;"),
        Ok(Value::number(9_007_199_254_740_991.0))
    );
    assert_eq!(
        eval("Number.MIN_SAFE_INTEGER;"),
        Ok(Value::number(-9_007_199_254_740_991.0))
    );
    assert_eq!(
        eval(
            "Number.MIN_VALUE > 0 && Number.MIN_VALUE < Number.EPSILON && Number.MIN_VALUE / 2 === 0;"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(eval("Number.isFinite.length;"), Ok(Value::number(1.0)));
    assert_eq!(eval("Number.isInteger.length;"), Ok(Value::number(1.0)));
    assert_eq!(eval("Number.isNaN.length;"), Ok(Value::number(1.0)));
    assert_eq!(eval("Number.isSafeInteger.length;"), Ok(Value::number(1.0)));
    assert_eq!(eval("Number.isFinite(10);"), Ok(Value::boolean(true)));
    assert_eq!(
        eval("Number.isFinite(Infinity);"),
        Ok(Value::boolean(false))
    );
    assert_eq!(eval("Number.isFinite('10');"), Ok(Value::boolean(false)));
    assert_eq!(eval("Number.isNaN(NaN);"), Ok(Value::boolean(true)));
    assert_eq!(eval("Number.isNaN('NaN');"), Ok(Value::boolean(false)));
    assert_eq!(eval("Number.isInteger(10);"), Ok(Value::boolean(true)));
    assert_eq!(eval("Number.isInteger(10.5);"), Ok(Value::boolean(false)));
    assert_eq!(
        eval("Number.isSafeInteger(9007199254740991);"),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval("Number.isSafeInteger(9007199254740992);"),
        Ok(Value::boolean(false))
    );
    assert_eq!(
        eval("Object.getOwnPropertyDescriptor(Number, 'NaN').writable;"),
        Ok(Value::boolean(false))
    );
    assert_eq!(eval("parseInt.length;"), Ok(Value::number(2.0)));
    assert_eq!(eval("parseFloat.length;"), Ok(Value::number(1.0)));
    assert_eq!(eval("Number.parseInt.length;"), Ok(Value::number(2.0)));
    assert_eq!(eval("Number.parseFloat.length;"), Ok(Value::number(1.0)));
    assert_eq!(
        eval("Number.parseInt === parseInt;"),
        Ok(Value::boolean(true))
    );
    assert_eq!(eval("isFinite.length;"), Ok(Value::number(1.0)));
    assert_eq!(eval("isNaN.length;"), Ok(Value::number(1.0)));
    assert_eq!(eval("isFinite(10);"), Ok(Value::boolean(true)));
    assert_eq!(eval("isFinite('10');"), Ok(Value::boolean(true)));
    assert_eq!(eval("isFinite(null);"), Ok(Value::boolean(true)));
    assert_eq!(eval("isFinite(Infinity);"), Ok(Value::boolean(false)));
    assert_eq!(eval("isFinite(undefined);"), Ok(Value::boolean(false)));
    assert_eq!(eval("isNaN(NaN);"), Ok(Value::boolean(true)));
    assert_eq!(eval("isNaN('abc');"), Ok(Value::boolean(true)));
    assert_eq!(eval("isNaN('10');"), Ok(Value::boolean(false)));
    assert_eq!(eval("isNaN(null);"), Ok(Value::boolean(false)));
    assert_eq!(eval("parseInt('15px');"), Ok(Value::number(15.0)));
    assert_eq!(eval("parseInt('0x10');"), Ok(Value::number(16.0)));
    assert_eq!(eval("parseInt('10', 2);"), Ok(Value::number(2.0)));
    assert_eq!(eval("parseInt('-10', 10);"), Ok(Value::number(-10.0)));
    assert_eq!(eval("parseInt('z', 36);"), Ok(Value::number(35.0)));
    assert_eq!(eval("parseInt('1Z\\u0660', 36);"), Ok(Value::number(71.0)));
    assert_eq!(
        eval(
            "let hits = []; parseInt({ toString() { hits.push('string'); return '11'; } }, { valueOf() { hits.push('radix'); return 2; } }) + ':' + hits.join(',');"
        ),
        Ok(Value::string("3:string,radix".to_owned().into()))
    );
    assert_eq!(
        eval("parseInt('10', 37) === NaN;"),
        Ok(Value::boolean(false))
    );
    assert_eq!(eval("parseFloat('3.5px');"), Ok(Value::number(3.5)));
    assert_eq!(eval("parseFloat('-1.25e2x');"), Ok(Value::number(-125.0)));
    assert_eq!(
        eval(
            "let hits = []; parseFloat({ toString() { hits.push('string'); return '1.5'; } }) + ':' + hits.join(',');"
        ),
        Ok(Value::string("1.5:string".to_owned().into()))
    );
    assert_eq!(
        eval("parseFloat('Infinity');"),
        Ok(Value::number(f64::INFINITY))
    );
    assert_eq!(eval("parseFloat('x') === NaN;"), Ok(Value::boolean(false)));
    assert!(eval("new Number.isNaN(NaN);").is_err());
    assert!(eval("new parseInt('10');").is_err());
    assert!(eval("new isNaN(1);").is_err());
}

#[test]
fn number_remainder_matches_ieee_fmod() {
    // The integer fast path must reproduce `fmod` exactly, including the sign
    // of a zero result and the deoptimizations for zero, overflow, and
    // non-integral or out-of-range operands.
    assert_eq!(eval("5 % 3;"), Ok(Value::number(2.0)));
    assert_eq!(eval("-5 % 3;"), Ok(Value::number(-2.0)));
    assert_eq!(eval("5 % -3;"), Ok(Value::number(2.0)));
    assert_eq!(eval("-5 % -3;"), Ok(Value::number(-2.0)));
    assert_eq!(eval("Object.is(-4 % 2, -0);"), Ok(Value::boolean(true)));
    assert_eq!(eval("Object.is(4 % 2, 0);"), Ok(Value::boolean(true)));
    assert_eq!(eval("Object.is(-0 % 3, -0);"), Ok(Value::boolean(true)));
    assert_eq!(eval("Object.is(0 % 3, 0);"), Ok(Value::boolean(true)));
    // Beyond the i32 range the fast path must defer to `fmod`.
    assert_eq!(eval("2147483648 % 7;"), Ok(Value::number(2.0)));
    assert_eq!(eval("-2147483649 % 7;"), Ok(Value::number(-3.0)));
    assert_eq!(
        eval("Object.is(-2147483648 % -1, -0);"),
        Ok(Value::boolean(true))
    );
    assert_eq!(eval("5.5 % 2;"), Ok(Value::number(1.5)));
    assert_eq!(eval("5 % 2.5;"), Ok(Value::number(0.0)));
    assert_eq!(eval("(5 % 0) !== (5 % 0);"), Ok(Value::boolean(true)));
    assert_eq!(
        eval("(Infinity % 2) !== (Infinity % 2);"),
        Ok(Value::boolean(true))
    );
    assert_eq!(eval("5 % Infinity;"), Ok(Value::number(5.0)));
    assert_eq!(eval("(NaN % 2) !== (NaN % 2);"), Ok(Value::boolean(true)));
    // The compound-assignment and loop paths share the same helper.
    assert_eq!(
        eval("var total = 0; for (var i = 0; i < 10; i++) { total += i % 4; } total;"),
        Ok(Value::number(13.0))
    );
    assert_eq!(
        eval("var x = -9; x %= 4; Object.is(x, -1);"),
        Ok(Value::boolean(true))
    );
}

#[test]
fn integral_numbers_format_like_the_float_formatter() {
    assert_eq!(
        eval(
            "[0, -0, 7, -7, 10, 1234567890, -999999999999999, 999999999999999, 1e15,
              123456789012345680, 2 ** 53, -(2 ** 53), 1.5, -0.25, 1e21, 5e-7].map(String).join(',');"
        ),
        Ok(Value::string(
            "0,0,7,-7,10,1234567890,-999999999999999,999999999999999,1000000000000000,\
             123456789012345680,9007199254740992,-9007199254740992,1.5,-0.25,1e+21,5e-7"
                .into()
        ))
    );
    assert_eq!(
        eval("var s = ''; for (var i = -3; i <= 3; i++) s += i + ';'; s + (42).toString();"),
        Ok(Value::string("-3;-2;-1;0;1;2;3;42".into()))
    );
}

#[test]
fn bitwise_to_int32_to_uint32_and_bitwise_not_preserve_ecmascript_edges() {
    const TWO_31: f64 = 2_147_483_648.0;
    const TWO_32: f64 = 4_294_967_296.0;
    const TWO_53: f64 = 9_007_199_254_740_992.0;

    let int32_cases: &[(f64, i32, u32)] = &[
        (f64::NAN, 0, 0),
        (f64::INFINITY, 0, 0),
        (f64::NEG_INFINITY, 0, 0),
        (0.0, 0, 0),
        (-0.0, 0, 0),
        (1.0, 1, 1),
        (-1.0, -1, u32::MAX),
        (0.9, 0, 0),
        (-0.9, 0, 0),
        (1.9, 1, 1),
        (-1.9, -1, u32::MAX),
        (f64::from(i32::MAX), i32::MAX, 0x7fff_ffff),
        (f64::from(i32::MIN), i32::MIN, 0x8000_0000),
        (TWO_31, i32::MIN, 0x8000_0000),
        (TWO_31 + 1.0, i32::MIN + 1, 0x8000_0001),
        (-TWO_31 - 1.0, i32::MAX, 0x7fff_ffff),
        (f64::from(u32::MAX), -1, u32::MAX),
        (TWO_32, 0, 0),
        (TWO_32 + 5.0, 5, 5),
        (-TWO_32 - 5.0, -5, u32::MAX - 4),
        (TWO_53, 0, 0),
        (TWO_53 - 1.0, -1, u32::MAX),
        (f64::MAX, 0, 0),
        (f64::MIN, 0, 0),
        (f64::from_bits(1), 0, 0),
        (f64::from_bits((1_u64 << 63) | 1), 0, 0),
    ];
    for &(input, expected_i32, expected_u32) in int32_cases {
        assert_eq!(
            crate::to_int32_number(input),
            expected_i32,
            "to_int32_number({input:?})"
        );
        assert_eq!(
            crate::to_uint32_number(input),
            expected_u32,
            "to_uint32_number({input:?})"
        );
    }

    assert_eq!(
        eval(
            "(function () { \
                var vals = [0, -0, 1, -1, 42, -42, 1.9, -1.9, 2147483647, -2147483648, 2147483648, 4294967295, 4294967296, 4294967297, NaN, Infinity, -Infinity]; \
                var out = []; \
                for (var i = 0; i < vals.length; i++) { \
                    var x = vals[i]; \
                    out.push(~x); \
                } \
                return out.join(','); \
            })();"
        ),
        Ok(Value::string(
            "-1,-1,-2,0,-43,41,-2,0,-2147483648,2147483647,2147483647,0,-1,-2,-1,-1,-1".into()
        ))
    );

    let mut expected_acc: i32 = 0;
    for i in 0_i32..64 {
        let a = ((i as i64) * 0x9e37_79b1_i64) as i32;
        let b = (!a ^ (i << 3)) & 0x7fff_ffff;
        expected_acc = expected_acc.wrapping_add((b >> 2) | (((a as u32) >> 5) as i32));
    }
    assert_eq!(
        eval(
            "(function () { \
                var acc = 0; \
                for (var i = 0; i < 64; i++) { \
                    var a = (i * 0x9e3779b1) | 0; \
                    var b = (~a ^ (i << 3)) & 0x7fffffff; \
                    acc = (acc + ((b >> 2) | (a >>> 5))) | 0; \
                } \
                var obj = { calls: 0, valueOf() { this.calls++; return 7; } }; \
                var notObj = ~obj; \
                return [acc, notObj, obj.calls, ~1n === -2n, (-1 >>> 0) === 4294967295, (0x80000000 >>> 1) === 1073741824, (1 << -1) === -2147483648, (1 << 33) === 2].join('|'); \
            })();"
        ),
        Ok(Value::string(
            format!("{expected_acc}|-8|1|true|true|true|true|true").into()
        ))
    );
}
