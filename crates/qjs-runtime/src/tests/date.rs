use crate::{Value, eval};

#[test]
fn evaluates_date_builtins() {
    assert_eq!(
        eval("typeof Date;"),
        Ok(Value::string("function".to_owned().into()))
    );
    assert_eq!(eval("Date.length;"), Ok(Value::number(7.0)));
    assert_eq!(eval("Date.parse.length;"), Ok(Value::number(1.0)));
    assert_eq!(eval("Date.UTC.length;"), Ok(Value::number(7.0)));
    assert_eq!(
        eval("Date.prototype.getTime.length;"),
        Ok(Value::number(0.0))
    );
    assert_eq!(
        eval("Date.prototype.getFullYear.length;"),
        Ok(Value::number(0.0))
    );
    assert_eq!(
        eval("Date.prototype.getMonth.length;"),
        Ok(Value::number(0.0))
    );
    assert_eq!(
        eval("Date.prototype.getDate.length;"),
        Ok(Value::number(0.0))
    );
    assert_eq!(
        eval("Date.prototype.getDay.length;"),
        Ok(Value::number(0.0))
    );
    assert_eq!(
        eval("Date.prototype.getHours.length;"),
        Ok(Value::number(0.0))
    );
    assert_eq!(
        eval("Date.prototype.getMinutes.length;"),
        Ok(Value::number(0.0))
    );
    assert_eq!(
        eval("Date.prototype.getSeconds.length;"),
        Ok(Value::number(0.0))
    );
    assert_eq!(
        eval("Date.prototype.getMilliseconds.length;"),
        Ok(Value::number(0.0))
    );
    assert_eq!(
        eval("Date.prototype.getYear.length;"),
        Ok(Value::number(0.0))
    );
    assert_eq!(
        eval("Date.prototype.getUTCFullYear.length;"),
        Ok(Value::number(0.0))
    );
    assert_eq!(
        eval("Date.prototype.toJSON.length;"),
        Ok(Value::number(1.0))
    );
    assert_eq!(
        eval("Date.prototype.setTime.length;"),
        Ok(Value::number(1.0))
    );
    assert_eq!(
        eval("Date.prototype.setYear.length;"),
        Ok(Value::number(1.0))
    );
    assert_eq!(
        eval("Date.prototype.setFullYear.length;"),
        Ok(Value::number(3.0))
    );
    assert_eq!(
        eval("Date.prototype.setMonth.length;"),
        Ok(Value::number(2.0))
    );
    assert_eq!(
        eval("Date.prototype.setDate.length;"),
        Ok(Value::number(1.0))
    );
    assert_eq!(
        eval("Date.prototype.setHours.length;"),
        Ok(Value::number(4.0))
    );
    assert_eq!(
        eval("Date.prototype.setMinutes.length;"),
        Ok(Value::number(3.0))
    );
    assert_eq!(
        eval("Date.prototype.setSeconds.length;"),
        Ok(Value::number(2.0))
    );
    assert_eq!(
        eval("Date.prototype.setMilliseconds.length;"),
        Ok(Value::number(1.0))
    );
    assert_eq!(
        eval("Date.prototype.setUTCDate.length;"),
        Ok(Value::number(1.0))
    );
    assert_eq!(
        eval("Date.prototype.setUTCFullYear.length;"),
        Ok(Value::number(3.0))
    );
    assert_eq!(
        eval("Date.prototype.setUTCHours.length;"),
        Ok(Value::number(4.0))
    );
    assert_eq!(
        eval("Date.prototype.setUTCMilliseconds.length;"),
        Ok(Value::number(1.0))
    );
    assert_eq!(
        eval("Date.prototype.setUTCMinutes.length;"),
        Ok(Value::number(3.0))
    );
    assert_eq!(
        eval("Date.prototype.setUTCMonth.length;"),
        Ok(Value::number(2.0))
    );
    assert_eq!(
        eval("Date.prototype.setUTCSeconds.length;"),
        Ok(Value::number(2.0))
    );
    assert_eq!(eval("new Date(0).getTime();"), Ok(Value::number(0.0)));
    assert_eq!(eval("new Date(0).valueOf();"), Ok(Value::number(0.0)));
    assert_eq!(
        eval("new Date(0).toISOString();"),
        Ok(Value::string("1970-01-01T00:00:00.000Z".to_owned().into()))
    );
    assert_eq!(
        eval("new Date(1899, 0).getYear();"),
        Ok(Value::number(-1.0))
    );
    assert_eq!(eval("new Date(1900, 0).getYear();"), Ok(Value::number(0.0)));
    assert_eq!(
        eval("new Date(1970, 0).getYear();"),
        Ok(Value::number(70.0))
    );
    assert_eq!(
        eval("new Date(2000, 0).getYear();"),
        Ok(Value::number(100.0))
    );
    assert_eq!(
        eval("Number.isNaN(new Date(NaN).getYear());"),
        Ok(Value::boolean(true))
    );
    assert!(eval("Date.prototype.getYear.call({});").is_err());
    assert_eq!(
        eval("new Date(8640000000000000).toISOString();"),
        Ok(Value::string(
            "+275760-09-13T00:00:00.000Z".to_owned().into()
        ))
    );
    assert_eq!(
        eval("new Date(-8640000000000000).toISOString();"),
        Ok(Value::string(
            "-271821-04-20T00:00:00.000Z".to_owned().into()
        ))
    );
    assert_eq!(
        eval("Date.UTC(1970, 0, 2, 3, 4, 5, 6);"),
        Ok(Value::number(97_445_006.0))
    );
    assert_eq!(eval("Date.UTC(1970);"), Ok(Value::number(0.0)));
    assert_eq!(
        eval("Date.UTC(2016, 6, 5, 15, 34, 45, 876);"),
        Ok(Value::number(1_467_732_885_876.0))
    );
    assert_eq!(
        eval("Date.UTC(-0.999999, 0);"),
        Ok(Value::number(-2_208_988_800_000.0))
    );
    assert_eq!(eval("Date.UTC(70.999999, 0);"), Ok(Value::number(0.0)));
    assert_eq!(
        eval("Date.UTC(99.999999, 0);"),
        Ok(Value::number(915_148_800_000.0))
    );
    assert_eq!(
        eval(
            "var log = ''; function arg(name, value) { return { valueOf: function () { log += name; return value; } }; } Date.UTC(arg('y', 1970), arg('m', NaN), arg('d', 1), arg('h', 2), arg('i', 3), arg('s', 4), arg('x', 5)); log;"
        ),
        Ok(Value::string("ymdhisx".to_owned().into()))
    );
    assert_eq!(
        eval(
            "var log = ''; function arg(name, value) { return { valueOf: function () { log += name; if (value === 'throw') { throw new TypeError(); } return value; } }; } try { Date.UTC(arg('y', 1970), arg('m', 'throw'), arg('d', 1)); } catch (error) {} log;"
        ),
        Ok(Value::string("ym".to_owned().into()))
    );
    assert_eq!(
        eval("Date.UTC(1970, 0, 1, 80063993375, 29, 1, -288230376151711740);"),
        Ok(Value::number(29_312.0))
    );
    assert_eq!(
        eval("Date.UTC(1970, 0, 213503982336, 0, 0, 0, -18446744073709552000);"),
        Ok(Value::number(34_447_360.0))
    );
    assert_eq!(
        eval("Date.parse('1970-01-02T03:04:05.006Z');"),
        Ok(Value::number(97_445_006.0))
    );
    assert_eq!(
        eval("Date.parse('1970-01-02T03:04:05.006');"),
        Ok(Value::number(97_445_006.0))
    );
    assert_eq!(eval("Date.parse('1970-01-01');"), Ok(Value::number(0.0)));
    assert_eq!(
        eval("Number.isNaN(Date.parse('-000000-03-31T00:45Z'));"),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval("Date.parse('+275760-09-13T00:00:00.000Z');"),
        Ok(Value::number(8_640_000_000_000_000.0))
    );
    assert_eq!(
        eval("Date.parse('-271821-04-20T00:00:00.000Z');"),
        Ok(Value::number(-8_640_000_000_000_000.0))
    );
    assert_eq!(
        eval("Number.isNaN(Date.parse('+275760-09-13T00:00:00.001Z'));"),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(
            "let zero = new Date(0); \
             [Date.parse(zero.toString()), Date.parse(zero.toUTCString()), Date.parse(zero.toISOString())].join('|');"
        ),
        Ok(Value::string("0|0|0".to_owned().into()))
    );
    assert_eq!(
        eval("new Date('1970-01-02T03:04:05.006Z').toISOString();"),
        Ok(Value::string("1970-01-02T03:04:05.006Z".to_owned().into()))
    );
    assert_eq!(
        eval("new Date('1970-01-02T03:04:05.006Z').toUTCString();"),
        Ok(Value::string(
            "Fri, 02 Jan 1970 03:04:05 GMT".to_owned().into()
        ))
    );
    assert_eq!(
        eval("Date.prototype.toGMTString === Date.prototype.toUTCString;"),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(
            "let d = Object.getOwnPropertyDescriptor(Date.prototype, 'getMonth'); (d.value === Date.prototype.getMonth) + ':' + d.writable + ':' + d.enumerable + ':' + d.configurable;"
        ),
        Ok(Value::string("true:true:false:true".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let d = Object.getOwnPropertyDescriptor(Date.prototype, 'setMonth'); (d.value === Date.prototype.setMonth) + ':' + d.writable + ':' + d.enumerable + ':' + d.configurable;"
        ),
        Ok(Value::string("true:true:false:true".to_owned().into()))
    );
    assert_eq!(
        eval(
            "let d = Object.getOwnPropertyDescriptor(Date.prototype, 'toLocaleString'); (d.value === Date.prototype.toLocaleString) + ':' + d.writable + ':' + d.enumerable + ':' + d.configurable;"
        ),
        Ok(Value::string("true:true:false:true".to_owned().into()))
    );
    assert_eq!(
        eval("new Date('1970-01-02T03:04:05.006Z').toGMTString();"),
        Ok(Value::string(
            "Fri, 02 Jan 1970 03:04:05 GMT".to_owned().into()
        ))
    );
    assert_eq!(
        eval("new Date('1970-01-02T03:04:05.006Z').toJSON();"),
        Ok(Value::string("1970-01-02T03:04:05.006Z".to_owned().into()))
    );
    assert_eq!(
        eval(
            "var d = new Date(0); var result = d.setTime(97445006.9); [result, d.getTime(), d.toISOString()].join('|');"
        ),
        Ok(Value::string(
            "97445006|97445006|1970-01-02T03:04:05.006Z"
                .to_owned()
                .into()
        ))
    );
    assert_eq!(
        eval("var d = new Date(0); Number.isNaN(d.setTime(NaN)) && Number.isNaN(d.getTime());"),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval("var d = new Date(0); Number.isNaN(d.setTime(8640000000000001));"),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(
            "var d = new Date(1970, 1, 2, 3, 4, 5); var result = d.setYear(71); [result, d.toISOString()].join('|');"
        ),
        Ok(Value::string(
            "34311845000|1971-02-02T03:04:05.000Z".to_owned().into()
        ))
    );
    assert_eq!(
        eval("var d = new Date(1970, 0); d.setYear(50.999999); d.getFullYear();"),
        Ok(Value::number(1950.0))
    );
    assert_eq!(
        eval("var d = new Date(1970, 0); d.setYear(100); d.getFullYear();"),
        Ok(Value::number(100.0))
    );
    assert_eq!(
        eval(
            "var d = new Date(NaN); var result = d.setYear(71); [result, d.toISOString()].join('|');"
        ),
        Ok(Value::string(
            "31536000000|1971-01-01T00:00:00.000Z".to_owned().into()
        ))
    );
    assert_eq!(
        eval("var d = new Date(0); Number.isNaN(d.setYear()) && Number.isNaN(d.getTime());"),
        Ok(Value::boolean(true))
    );
    assert!(eval("Date.prototype.setYear.call({}, 0);").is_err());
    assert_eq!(
        eval(
            "var d = new Date('1970-06-02T03:04:05.006Z'); var result = d.setUTCFullYear(2000); [result, d.toISOString()].join('|');"
        ),
        Ok(Value::string(
            "959915045006|2000-06-02T03:04:05.006Z".to_owned().into()
        ))
    );
    assert_eq!(
        eval(
            "var d = new Date('1970-01-02T03:04:05.006Z'); d.setUTCFullYear(1, 1, 3); d.toISOString();"
        ),
        Ok(Value::string("0001-02-03T03:04:05.006Z".to_owned().into()))
    );
    assert_eq!(
        eval(
            "var d = new Date(NaN); var result = d.setUTCFullYear(1); [result, d.toISOString()].join('|');"
        ),
        Ok(Value::string(
            "-62135596800000|0001-01-01T00:00:00.000Z".to_owned().into()
        ))
    );
    assert_eq!(
        eval("var d = new Date(0); Number.isNaN(d.setUTCFullYear(undefined));"),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(
            "var d = new Date('1970-01-31T03:04:05.006Z'); var result = d.setUTCMonth(1); [result, d.toISOString()].join('|');"
        ),
        Ok(Value::string(
            "5281445006|1970-03-03T03:04:05.006Z".to_owned().into()
        ))
    );
    assert_eq!(
        eval(
            "var d = new Date('1970-01-31T03:04:05.006Z'); var result = d.setUTCMonth(1, 1); [result, d.toISOString()].join('|');"
        ),
        Ok(Value::string(
            "2689445006|1970-02-01T03:04:05.006Z".to_owned().into()
        ))
    );
    assert_eq!(
        eval("var d = new Date('1970-01-31T03:04:05.006Z'); d.setUTCMonth(-1); d.toISOString();"),
        Ok(Value::string("1969-12-31T03:04:05.006Z".to_owned().into()))
    );
    assert_eq!(
        eval(
            "var d = new Date(NaN); Number.isNaN(d.setUTCMonth(6, 7)) && Number.isNaN(d.getTime());"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval("var d = new Date(0); Number.isNaN(d.setUTCMonth(undefined, 1));"),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(
            "var d = new Date('1970-01-31T03:04:05.006Z'); var result = d.setUTCDate(1); [result, d.toISOString()].join('|');"
        ),
        Ok(Value::string(
            "11045006|1970-01-01T03:04:05.006Z".to_owned().into()
        ))
    );
    assert_eq!(
        eval(
            "var d = new Date('1970-01-31T03:04:05.006Z'); var result = d.setUTCDate(32); [result, d.toISOString()].join('|');"
        ),
        Ok(Value::string(
            "2689445006|1970-02-01T03:04:05.006Z".to_owned().into()
        ))
    );
    assert_eq!(
        eval(
            "var d = new Date('1970-01-31T03:04:05.006Z'); var result = d.setUTCDate(0); [result, d.toISOString()].join('|');"
        ),
        Ok(Value::string(
            "-75354994|1969-12-31T03:04:05.006Z".to_owned().into()
        ))
    );
    assert_eq!(
        eval("var d = new Date(NaN); Number.isNaN(d.setUTCDate(1)) && Number.isNaN(d.getTime());"),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(
            "var d = new Date(0); Number.isNaN(d.setUTCDate(undefined)) && Number.isNaN(d.getTime());"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval("Number.isNaN(new Date(8640000000000001).getTime());"),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval("Number.isNaN(new Date(Infinity).getTime());"),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval("new Date(97445006.9).getTime();"),
        Ok(Value::number(97_445_006.0))
    );
    assert_eq!(
        eval("Object.is(new Date(-0).getTime(), 0);"),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval("new Date(2016, 0).getFullYear();"),
        Ok(Value::number(2016.0))
    );
    assert_eq!(
        eval("new Date(2016, 0, 1, 0, 0, 0, -1).getFullYear();"),
        Ok(Value::number(2015.0))
    );
    assert_eq!(
        eval("Number.isNaN(new Date(NaN).getFullYear());"),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(
            "let caught = false; try { Date.prototype.getFullYear.call({}); } catch (error) { caught = error instanceof TypeError; } caught;"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval("Number.isNaN(Date.UTC(275760, 8, 13, 0, 0, 0, 1));"),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval("Number.isNaN(new Date(275760, 8, 13, 0, 0, 0, 1).getTime());"),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval("new Date('0020-01-01T00:00:00Z').toUTCString();"),
        Ok(Value::string(
            "Wed, 01 Jan 0020 00:00:00 GMT".to_owned().into()
        ))
    );
    assert_eq!(
        eval("new Date(NaN).toUTCString();"),
        Ok(Value::string("Invalid Date".to_owned().into()))
    );
    assert_eq!(eval("new Date(NaN).toJSON();"), Ok(Value::null()));
    assert_eq!(
        eval("JSON.stringify(new Date('1970-01-02T03:04:05.006Z'));"),
        Ok(Value::string(
            "\"1970-01-02T03:04:05.006Z\"".to_owned().into()
        ))
    );
    assert_eq!(
        eval("JSON.stringify({when: new Date('1970-01-02T03:04:05.006Z')});"),
        Ok(Value::string(
            "{\"when\":\"1970-01-02T03:04:05.006Z\"}".to_owned().into()
        ))
    );
    assert_eq!(
        eval("JSON.stringify(new Date(NaN));"),
        Ok(Value::string("null".to_owned().into()))
    );
    assert_eq!(
        eval(
            "var d = new Date('1970-01-02T03:04:05.006Z'); d.toISOString = function () { return 'custom'; }; d.toJSON();"
        ),
        Ok(Value::string("custom".to_owned().into()))
    );
    assert_eq!(
        eval(
            "[new Date('2016-12-31T23:59:59.999Z').getUTCFullYear(), new Date('2016-12-31T23:59:59.999Z').getUTCMonth(), new Date('2016-12-31T23:59:59.999Z').getUTCDate(), new Date('2016-12-31T23:59:59.999Z').getUTCDay(), new Date('2016-12-31T23:59:59.999Z').getUTCHours(), new Date('2016-12-31T23:59:59.999Z').getUTCMinutes(), new Date('2016-12-31T23:59:59.999Z').getUTCSeconds(), new Date('2016-12-31T23:59:59.999Z').getUTCMilliseconds()].join('|');"
        ),
        Ok(Value::string("2016|11|31|6|23|59|59|999".to_owned().into()))
    );
    assert_eq!(
        eval("Number.isNaN(new Date(NaN).getUTCFullYear());"),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(
            "var d = new Date(0); var ignored = { valueOf: function () { throw new Error('must not convert'); } }; [d.getTime(ignored), d.getUTCFullYear(ignored), d.valueOf(ignored)].join('|');"
        ),
        Ok(Value::string("0|1970|0".to_owned().into()))
    );
    assert!(eval("Date.prototype.getTime.call({});").is_err());
    assert!(eval("Date.prototype.getUTCFullYear.call({});").is_err());
    assert!(eval("Date.prototype.setTime.call({}, 0);").is_err());
    assert!(eval("Date.prototype.toJSON.call({});").is_err());
    assert!(eval("Date.prototype.toUTCString.call({});").is_err());
}

#[test]
fn date_constructor_uses_new_target_realm_default_prototype() {
    assert_eq!(
        crate::eval_test262(
            "let other = __quickjsRustCreateRealm().global; \
             let realmPrototype = other.Date.prototype; \
             let C = other.eval('(function() {})'); \
             C.prototype = null; \
             delete other.Date; \
             Object.getPrototypeOf(Reflect.construct(Date, [0], C)) === realmPrototype;"
        ),
        Ok(Value::boolean(true))
    );
}

#[test]
fn date_parse_rejects_out_of_range_month_and_day() {
    // Month > 12 or day > 31 is invalid in every ISO form (date-only,
    // year-month, and date+time), not just the date+time path.
    for source in [
        "2020-13-01",
        "2020-01-32",
        "2020-13",
        "2020-13-01T00:00:00Z",
        "2020-01-32T00:00:00Z",
    ] {
        assert_eq!(
            eval(&format!("Number.isNaN(Date.parse('{source}'));")),
            Ok(Value::boolean(true)),
            "expected NaN for {source}"
        );
    }
    // In-range date-only and year-month values still parse.
    assert_eq!(
        eval("Date.parse('2020-12-31');"),
        Ok(Value::number(1609372800000.0))
    );
    assert_eq!(
        eval("Date.parse('2020-12');"),
        Ok(Value::number(1606780800000.0))
    );
}

#[test]
fn new_date_from_date_object_copies_value_without_coercion() {
    // `new Date(dateObject)` uses the existing [[DateValue]] directly, without
    // calling the argument's toString/valueOf/Symbol.toPrimitive.
    assert_eq!(
        eval(
            "var d = new Date(1438560000000);
             d.toString = function () { throw new Error('toString'); };
             d.valueOf = function () { throw new Error('valueOf'); };
             d[Symbol.toPrimitive] = function () { throw new Error('toPrimitive'); };
             new Date(d).getTime();"
        ),
        Ok(Value::number(1438560000000.0))
    );
}
