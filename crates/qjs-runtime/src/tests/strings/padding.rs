use crate::{Value, eval};

#[test]
fn evaluates_string_padding_and_repeat_builtins() {
    assert_eq!(
        eval("String.prototype.padStart.length;"),
        Ok(Value::number(1.0))
    );
    assert_eq!(
        eval("String.prototype.padEnd.length;"),
        Ok(Value::number(1.0))
    );
    assert_eq!(
        eval("'abc'.padStart(7, 'def');"),
        Ok(Value::string("defdabc".to_owned().into()))
    );
    assert_eq!(
        eval("'abc'.padEnd(7, 'def');"),
        Ok(Value::string("abcdefd".to_owned().into()))
    );
    assert_eq!(
        eval("'abc'.padStart(5);"),
        Ok(Value::string("  abc".to_owned().into()))
    );
    assert_eq!(
        eval("'abc'.padEnd(5);"),
        Ok(Value::string("abc  ".to_owned().into()))
    );
    assert_eq!(
        eval("'abc'.padStart(5, '');"),
        Ok(Value::string("abc".to_owned().into()))
    );
    assert_eq!(
        eval("'abc'.padEnd(2, '*');"),
        Ok(Value::string("abc".to_owned().into()))
    );
    assert_eq!(
        eval("'ab'.repeat(3);"),
        Ok(Value::string("ababab".to_owned().into()))
    );
    assert_eq!(
        eval("'ab'.repeat(0);"),
        Ok(Value::string(crate::JsString::default()))
    );
    assert_eq!(
        eval("'ab'.repeat(2.8);"),
        Ok(Value::string("abab".to_owned().into()))
    );
    assert_eq!(
        eval("let str = ''; let i = 0; while (i < 10000) { str += '.'; i++; } str.length;"),
        Ok(Value::number(10000.0))
    );
    assert_eq!(
        eval(
            "var str = ''; var i = 0; while (i < 10000) { str += '.'; i++; } str.length + ':' + globalThis.str.length;"
        ),
        Ok(Value::string("10000:10000".to_owned().into()))
    );
    assert_eq!(
        eval("let value = 1; value += 'x';"),
        Ok(Value::string("1x".to_owned().into()))
    );
    assert!(eval("'ab'.repeat(-1);").is_err());
    assert!(eval("'ab'.repeat(Infinity);").is_err());
    assert_eq!(
        eval(
            r#"
            let log = "";
            function observer(name, string, value) {
                return {
                    toString: function() { log = log + "|toString:" + name; return string; },
                    valueOf: function() { log = log + "|valueOf:" + name; return value; }
                };
            }
            let receiver = observer("receiver", {}, "abc");
            let maxLength = observer("maxLength", 11, {});
            let fillString = observer("fillString", {}, "def");
            let result = String.prototype.padStart.call(receiver, maxLength, fillString);
            result + log;
            "#
        ),
        Ok(Value::string(
            "defdefdeabc|toString:receiver|valueOf:receiver|valueOf:maxLength|toString:maxLength|toString:fillString|valueOf:fillString"
                .to_owned().into()
        ))
    );
}

#[test]
fn pad_beyond_max_length_throws_range_error() {
    // Padding past the 2^30-1 string-length limit throws instead of allocating
    // a multi-gigabyte string.
    assert!(eval("'a'.padStart(1073741824);").is_err());
    assert!(eval("'a'.padEnd(2147483648);").is_err());
}

#[test]
fn fast_repeat_and_pad_handle_counts_surrogates_and_bailouts() {
    assert_eq!(
        eval(
            r#"
            function run() {
                const r0 = "ab".repeat(0);
                const rNegZero = "ab".repeat(-0);
                const rNegFrac = "ab".repeat(-0.5);
                const rNan = "ab".repeat(NaN);
                const rUndef = "ab".repeat();
                const rFrac = "ab".repeat(2.9);
                const rWide = "😀".repeat(2);
                const rEmptyHuge = "".repeat(1e30);
                let rNegErr = false;
                try { "a".repeat(-1); } catch (e) { rNegErr = e instanceof RangeError; }
                let rInfErr = false;
                try { "a".repeat(Infinity); } catch (e) { rInfErr = e instanceof RangeError; }
                let rObjHits = 0;
                const rObj = "x".repeat({ valueOf() { rObjHits += 1; return 3; } });

                // padStart / padEnd fast paths and UTF-16 surrogate truncation.
                const psSpace = "5".padStart(3);
                const peSpace = "5".padEnd(3);
                const psZero = "7".padStart(4, "0");
                const peZero = "7".padEnd(4, "0");
                const psEmptyFill = "ab".padStart(6, "");
                const peEmptyFill = "ab".padEnd(6, "");
                const psNoOp = "abcd".padStart(2, "0");
                const peUndefLen = "ab".padEnd();
                const psNegLen = "ab".padStart(-5, "0");
                const psNanLen = "ab".padStart(NaN, "0");
                const psFracLen = "a".padStart(4.9, "01");
                // Surrogate pair "😀" is 2 UTF-16 code units; padding "x" (len 1) to 4 needs 3 units: "😀" + high surrogate 0xD83D.
                const psWide = "x".padStart(4, "😀");
                const peWide = "x".padEnd(4, "😀");
                const psWideText = "😀".padStart(4);

                // ES2025 step 4: when maxLength <= len, fillString is NOT coerced.
                let skippedCoercion = true;
                const psSkip = "abc".padStart(2, { toString() { skippedCoercion = false; return "0"; } });

                // Object maxLength/fillString must still coerce via slow path.
                let padObjHits = 0;
                const psObj = "a".padStart(
                    { valueOf() { padObjHits += 1; return 3; } },
                    { toString() { padObjHits += 10; return "z"; } }
                );

                return [
                    r0, rNegZero, rNegFrac, rNan, rUndef, rFrac, rWide, rEmptyHuge,
                    rNegErr, rInfErr, rObj, rObjHits,
                    psSpace, peSpace, psZero, peZero, psEmptyFill, peEmptyFill,
                    psNoOp, peUndefLen, psNegLen, psNanLen, psFracLen,
                    psWide.length + ":" + psWide.charCodeAt(2),
                    peWide.length + ":" + peWide.charCodeAt(3),
                    psWideText,
                    psSkip, skippedCoercion,
                    psObj, padObjHits
                ].join("|");
            }
            run();
            "#
        ),
        Ok(Value::string(
            "|||||abab|😀😀||true|true|xxx|1|  5|5  |0007|7000|ab|ab|abcd|ab|ab|ab|010a|4:55357|4:55357|  😀|abc|true|zza|11"
                .into()
        ))
    );
}
