use crate::{Value, eval};

#[test]
fn evaluates_date_local_format_builtins() {
    assert_eq!(
        eval("Date.prototype.getTimezoneOffset.length;"),
        Ok(Value::number(0.0))
    );
    assert_eq!(
        eval("Date.prototype.toDateString.length;"),
        Ok(Value::number(0.0))
    );
    assert_eq!(
        eval("Date.prototype.toString.length;"),
        Ok(Value::number(0.0))
    );
    assert_eq!(
        eval("Date.prototype.toTimeString.length;"),
        Ok(Value::number(0.0))
    );
    assert_eq!(
        eval(
            "let f = Date.prototype[Symbol.toPrimitive]; let d = Object.getOwnPropertyDescriptor(Date.prototype, Symbol.toPrimitive); typeof f + ':' + f.length + ':' + f.name + ':' + d.writable + ':' + d.enumerable + ':' + d.configurable;"
        ),
        Ok(Value::string(
            "function:1:[Symbol.toPrimitive]:false:false:true"
                .to_owned()
                .into()
        ))
    );
    assert_eq!(
        eval(
            "let log = ''; let object = { toString: function() { log = log + 't'; return {}; }, valueOf: function() { log = log + 'v'; return 5; } }; Date.prototype[Symbol.toPrimitive].call(object, 'default') + ':' + log;"
        ),
        Ok(Value::string("5:tv".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let log = ''; let object = { toString: function() { log = log + 't'; return 'str'; }, valueOf: function() { log = log + 'v'; return 5; } }; Date.prototype[Symbol.toPrimitive].call(object, 'number') + ':' + log;"
        ),
        Ok(Value::string("5:v".to_owned().into()))
    );
    assert!(eval("Date.prototype[Symbol.toPrimitive].call({}, 'bad');").is_err());
    assert!(eval("Date.prototype[Symbol.toPrimitive].call(1, 'string');").is_err());
    assert_eq!(
        eval("new Date(0).getTimezoneOffset();"),
        Ok(Value::number(0.0))
    );
    assert_eq!(
        eval("new Date(0).toDateString();"),
        Ok(Value::string("Thu Jan 01 1970".to_owned().into()))
    );
    assert_eq!(
        eval("new Date(0).toTimeString();"),
        Ok(Value::string("00:00:00 GMT+0000".to_owned().into()))
    );
    assert_eq!(
        eval("new Date(0).toString();"),
        Ok(Value::string(
            "Thu Jan 01 1970 00:00:00 GMT+0000".to_owned().into()
        ))
    );
    assert_eq!(
        eval("new Date('0020-01-01T00:00:00Z').toDateString();"),
        Ok(Value::string("Wed Jan 01 0020".to_owned().into()))
    );
    assert_eq!(
        eval("new Date('-000001-07-01T00:00Z').toDateString();"),
        Ok(Value::string("Thu Jul 01 -0001".to_owned().into()))
    );
    assert_eq!(
        eval("new Date('-000001-07-01T00:00:00Z').toDateString();"),
        Ok(Value::string("Thu Jul 01 -0001".to_owned().into()))
    );
    assert_eq!(
        eval("new Date('-000001-07-01T00:00:00Z').toString();"),
        Ok(Value::string(
            "Thu Jul 01 -0001 00:00:00 GMT+0000".to_owned().into()
        ))
    );
    assert_eq!(
        eval("new Date('-000012-07-01T00:00:00Z').toString();"),
        Ok(Value::string(
            "Fri Jul 01 -0012 00:00:00 GMT+0000".to_owned().into()
        ))
    );
    assert_eq!(
        eval("new Date(NaN).toString();"),
        Ok(Value::string("Invalid Date".to_owned().into()))
    );
    assert_eq!(
        eval("new Date(NaN).toDateString();"),
        Ok(Value::string("Invalid Date".to_owned().into()))
    );
    assert_eq!(
        eval("new Date(NaN).toTimeString();"),
        Ok(Value::string("Invalid Date".to_owned().into()))
    );
    assert_eq!(
        eval("Number.isNaN(new Date(NaN).getTimezoneOffset());"),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(
            "let caught = false; try { new Date(8640000000000001).toISOString(); } catch (error) { caught = error instanceof RangeError; } caught;"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(
            "let caught = false; try { new Date(Infinity, 1, 70).toISOString(); } catch (error) { caught = error instanceof RangeError; } caught;"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(
            "let caught = false; try { new Date(-Infinity, 1, 70).toISOString(); } catch (error) { caught = error instanceof RangeError; } caught;"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval("Number.isNaN(new Date(1970, 0, -99999999, 0, -60, 0, -1).getTime());"),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(
            "let caught = false; try { Date.prototype.toString(); } catch (error) { caught = error instanceof TypeError; } caught;"
        ),
        Ok(Value::boolean(true))
    );
    assert!(eval("Date.prototype.toString.call({});").is_err());
    assert!(eval("Date.prototype.getTimezoneOffset.call({});").is_err());
}
