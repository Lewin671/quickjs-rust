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

#[test]
fn fast_date_formatting_and_getters_handle_extreme_years_negative_epochs_and_invalid_dates() {
    assert_eq!(
        eval(
            r#"
            function run() {
                const epoch = new Date(0);
                const preEpoch = new Date(-1);
                const yearZero = new Date("0000-01-01T00:00:00.000Z");
                const negOne = new Date("-000001-07-01T12:34:56.789Z");
                const minDate = new Date(-8640000000000000);
                const maxDate = new Date(8640000000000000);
                const year10000 = new Date("+010000-03-04T05:06:07.008Z");
                const leap = new Date("2000-02-29T23:59:59.999Z");
                const inv = new Date(NaN);

                let invIsoRangeErr = false;
                try { inv.toISOString(); } catch (e) { invIsoRangeErr = e instanceof RangeError; }
                let badRecvErrs = 0;
                for (const fn of [
                    Date.prototype.toISOString,
                    Date.prototype.toUTCString,
                    Date.prototype.toDateString,
                    Date.prototype.toString,
                    Date.prototype.toTimeString,
                ]) {
                    try { fn.call({}); } catch (e) { if (e instanceof TypeError) badRecvErrs++; }
                }

                const preComps = [
                    preEpoch.getUTCFullYear(), preEpoch.getUTCMonth(), preEpoch.getUTCDate(),
                    preEpoch.getUTCDay(), preEpoch.getUTCHours(), preEpoch.getUTCMinutes(),
                    preEpoch.getUTCSeconds(), preEpoch.getUTCMilliseconds(),
                ].join(",");
                const leapComps = [
                    leap.getFullYear(), leap.getMonth(), leap.getDate(), leap.getDay(),
                    leap.getHours(), leap.getMinutes(), leap.getSeconds(), leap.getMilliseconds(),
                ].join(",");
                const invComps = [
                    Number.isNaN(inv.getUTCFullYear()), Number.isNaN(inv.getUTCMonth()),
                    Number.isNaN(inv.getUTCDate()), Number.isNaN(inv.getUTCDay()),
                    Number.isNaN(inv.getUTCHours()), Number.isNaN(inv.getUTCMinutes()),
                    Number.isNaN(inv.getUTCSeconds()), Number.isNaN(inv.getUTCMilliseconds()),
                ].every(Boolean);

                return [
                    epoch.toISOString(),
                    epoch.toUTCString(),
                    yearZero.toISOString(),
                    yearZero.toUTCString(),
                    negOne.toISOString(),
                    negOne.toUTCString(),
                    negOne.toDateString(),
                    negOne.toTimeString(),
                    negOne.toString(),
                    year10000.toISOString(),
                    year10000.toUTCString(),
                    year10000.toDateString(),
                    minDate.toISOString(),
                    maxDate.toISOString(),
                    inv.toUTCString(),
                    inv.toString(),
                    inv.toDateString(),
                    inv.toTimeString(),
                    invIsoRangeErr,
                    badRecvErrs,
                    preComps,
                    leapComps,
                    invComps,
                ].join("|");
            }
            run();
            "#
        ),
        Ok(Value::string(
            "1970-01-01T00:00:00.000Z|Thu, 01 Jan 1970 00:00:00 GMT|0000-01-01T00:00:00.000Z|Sat, 01 Jan 0000 00:00:00 GMT|-000001-07-01T12:34:56.789Z|Thu, 01 Jul -0001 12:34:56 GMT|Thu Jul 01 -0001|12:34:56 GMT+0000|Thu Jul 01 -0001 12:34:56 GMT+0000|+010000-03-04T05:06:07.008Z|Sat, 04 Mar 10000 05:06:07 GMT|Sat Mar 04 10000|-271821-04-20T00:00:00.000Z|+275760-09-13T00:00:00.000Z|Invalid Date|Invalid Date|Invalid Date|Invalid Date|true|5|1969,11,31,3,23,59,59,999|2000,1,29,2,23,59,59,999|true"
                .into()
        ))
    );
}
