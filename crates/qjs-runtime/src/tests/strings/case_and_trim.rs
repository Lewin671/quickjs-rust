use crate::{Value, eval};

#[test]
fn evaluates_string_case_and_trim_builtins() {
    assert_eq!(
        eval("'abc'.toString();"),
        Ok(Value::string("abc".to_owned().into()))
    );
    assert_eq!(
        eval("'abc'.valueOf();"),
        Ok(Value::string("abc".to_owned().into()))
    );
    assert_eq!(
        eval("(new String('abc')).toString();"),
        Ok(Value::string("abc".to_owned().into()))
    );
    assert_eq!(
        eval("(new String('abc')).valueOf();"),
        Ok(Value::string("abc".to_owned().into()))
    );
    assert_eq!(
        eval("'ABC'.toLocaleLowerCase();"),
        Ok(Value::string("abc".to_owned().into()))
    );
    assert_eq!(
        eval("'abc'.toLocaleUpperCase();"),
        Ok(Value::string("ABC".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let lower = Object.getOwnPropertyDescriptor(String.prototype, 'toLocaleLowerCase'); let upper = Object.getOwnPropertyDescriptor(String.prototype, 'toLocaleUpperCase'); (lower.value === String.prototype.toLocaleLowerCase) + ':' + lower.writable + ':' + lower.enumerable + ':' + lower.configurable + '|' + (upper.value === String.prototype.toLocaleUpperCase) + ':' + upper.writable + ':' + upper.enumerable + ':' + upper.configurable;"
        ),
        Ok(Value::string(
            "true:true:false:true|true:true:false:true"
                .to_owned()
                .into()
        ))
    );
    assert_eq!(
        eval(
            "let caught = false; try { String.prototype.toString.call(false); } catch (error) { caught = error instanceof TypeError; } caught;"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval("typeof Symbol;"),
        Ok(Value::string("function".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let caught = false; try { String.prototype.toString.call(Symbol('desc')); } catch (error) { caught = error instanceof TypeError; } caught;"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(
            "let caught = false; try { String.prototype.valueOf.call({ toString: function() { return 'str'; } }); } catch (error) { caught = error instanceof TypeError; } caught;"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval("String.prototype.toLowerCase.length;"),
        Ok(Value::number(0.0))
    );
    assert_eq!(
        eval("String.prototype.toUpperCase.length;"),
        Ok(Value::number(0.0))
    );
    assert_eq!(
        eval("'AbC123'.toLowerCase();"),
        Ok(Value::string("abc123".to_owned().into()))
    );
    assert_eq!(
        eval("'AbC123'.toUpperCase();"),
        Ok(Value::string("ABC123".to_owned().into()))
    );
    assert_eq!(
        eval("String.prototype.isWellFormed.length;"),
        Ok(Value::number(0.0))
    );
    assert_eq!(
        eval("String.prototype.toWellFormed.length;"),
        Ok(Value::number(0.0))
    );
    assert_eq!(eval("'abc'.isWellFormed();"), Ok(Value::boolean(true)));
    assert_eq!(
        eval("'\\uD83D\\uDCA9'.isWellFormed();"),
        Ok(Value::boolean(true))
    );
    assert_eq!(eval("'\\uD83D'.isWellFormed();"), Ok(Value::boolean(false)));
    assert_eq!(eval("'\\uDCA9'.isWellFormed();"), Ok(Value::boolean(false)));
    assert_eq!(
        eval("'\\uD83D'.toWellFormed().charCodeAt(0);"),
        Ok(Value::number(0xFFFD as f64))
    );
    assert_eq!(
        eval("'\\uDCA9A'.toWellFormed().charCodeAt(0);"),
        Ok(Value::number(0xFFFD as f64))
    );
    assert_eq!(
        eval("'\\uD83D\\uDCA9'.toWellFormed() === '\\uD83D\\uDCA9';"),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval("String.fromCodePoint(0x1F4A9).toWellFormed() === String.fromCodePoint(0x1F4A9);"),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval("'  abc  '.trim();"),
        Ok(Value::string("abc".to_owned().into()))
    );
    assert_eq!(
        eval("'\\uFEFFabc\\uFEFF'.trim();"),
        Ok(Value::string("abc".to_owned().into()))
    );
    assert_eq!(
        eval(
            "'\\u0009\\u000A\\u000B\\u000C\\u000D\\u0020\\u00A0\\u1680\\u2000\\u2001\\u2002\\u2003\\u2004\\u2005\\u2006\\u2007\\u2008\\u2009\\u200A\\u2028\\u2029\\u202F\\u205F\\u3000\\uFEFF'.trim();"
        ),
        Ok(Value::string(crate::JsString::default()))
    );
    assert_eq!(
        eval("String.prototype.trim.call(new RegExp(/test/));"),
        Ok(Value::string("/test/".to_owned().into()))
    );
    assert_eq!(
        eval("'  abc  '.trimStart();"),
        Ok(Value::string("abc  ".to_owned().into()))
    );
    assert_eq!(
        eval("'  abc  '.trimLeft();"),
        Ok(Value::string("abc  ".to_owned().into()))
    );
    assert_eq!(
        eval("'  abc  '.trimEnd();"),
        Ok(Value::string("  abc".to_owned().into()))
    );
    assert_eq!(
        eval("'  abc  '.trimRight();"),
        Ok(Value::string("  abc".to_owned().into()))
    );
    assert_eq!(
        eval("String.prototype.trim.length;"),
        Ok(Value::number(0.0))
    );
    assert_eq!(
        eval("String.prototype.trimStart.length;"),
        Ok(Value::number(0.0))
    );
    assert_eq!(
        eval("String.prototype.trimEnd.length;"),
        Ok(Value::number(0.0))
    );
    assert_eq!(
        eval("String.prototype.trimLeft.length;"),
        Ok(Value::number(0.0))
    );
    assert_eq!(
        eval("String.prototype.trimRight.length;"),
        Ok(Value::number(0.0))
    );
    assert_eq!(
        eval("String.prototype.trimLeft === String.prototype.trimStart;"),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval("String.prototype.trimRight === String.prototype.trimEnd;"),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval("Object.getOwnPropertyDescriptor(String.prototype, 'charAt').enumerable;"),
        Ok(Value::boolean(false))
    );
}

#[test]
fn ascii_case_mapping_matches_the_general_mapping() {
    assert_eq!(
        eval(
            "var plain = 'already lower 123';
             [plain.toLowerCase() === plain, 'HeLLo, World!'.toLowerCase(),
              'HeLLo, World!'.toUpperCase(), 'ABC'.toUpperCase(), ''.toLowerCase().length,
              'ÀBÇ'.toLowerCase(), 'straße'.toUpperCase(), 'İ'.toLowerCase().length,
              String.prototype.toLowerCase.call(new String('XyZ')),
              String.prototype.toUpperCase.call(12)].join('|');"
        ),
        Ok(Value::string(
            "true|hello, world!|HELLO, WORLD!|ABC|0|àbç|STRASSE|2|xyz|12".into()
        ))
    );
}
