use crate::{Value, eval};

#[test]
fn evaluates_date_utc_time_setters() {
    assert_eq!(
        eval(
            "var d = new Date('1970-01-02T03:04:05.006Z'); var result = d.setUTCHours(10); [result, d.toISOString()].join('|');"
        ),
        Ok(Value::string(
            "122645006|1970-01-02T10:04:05.006Z".to_owned().into()
        ))
    );
    assert_eq!(
        eval(
            "var d = new Date('1970-01-02T03:04:05.006Z'); var result = d.setUTCHours(10, 11, 12, 13); [result, d.toISOString()].join('|');"
        ),
        Ok(Value::string(
            "123072013|1970-01-02T10:11:12.013Z".to_owned().into()
        ))
    );
    assert_eq!(
        eval(
            "var d = new Date('1970-01-02T03:04:05.006Z'); var result = d.setUTCHours(24); [result, d.toISOString()].join('|');"
        ),
        Ok(Value::string(
            "173045006|1970-01-03T00:04:05.006Z".to_owned().into()
        ))
    );
    assert_eq!(
        eval(
            "var d = new Date('1970-01-02T03:04:05.006Z'); var result = d.setUTCMinutes(30); [result, d.toISOString()].join('|');"
        ),
        Ok(Value::string(
            "99005006|1970-01-02T03:30:05.006Z".to_owned().into()
        ))
    );
    assert_eq!(
        eval(
            "var d = new Date('1970-01-02T03:04:05.006Z'); var result = d.setUTCMinutes(30, 31, 32); [result, d.toISOString()].join('|');"
        ),
        Ok(Value::string(
            "99031032|1970-01-02T03:30:31.032Z".to_owned().into()
        ))
    );
    assert_eq!(
        eval(
            "var d = new Date('1970-01-02T03:04:05.006Z'); var result = d.setUTCSeconds(40); [result, d.toISOString()].join('|');"
        ),
        Ok(Value::string(
            "97480006|1970-01-02T03:04:40.006Z".to_owned().into()
        ))
    );
    assert_eq!(
        eval(
            "var d = new Date('1970-01-02T03:04:05.006Z'); var result = d.setUTCSeconds(40, 41); [result, d.toISOString()].join('|');"
        ),
        Ok(Value::string(
            "97480041|1970-01-02T03:04:40.041Z".to_owned().into()
        ))
    );
    assert_eq!(
        eval(
            "var d = new Date('1970-01-02T03:04:05.006Z'); var result = d.setUTCMilliseconds(500); [result, d.toISOString()].join('|');"
        ),
        Ok(Value::string(
            "97445500|1970-01-02T03:04:05.500Z".to_owned().into()
        ))
    );
    assert_eq!(
        eval(
            "var d = new Date(NaN); Number.isNaN(d.setUTCHours(1, 2, 3, 4)) && Number.isNaN(d.getTime());"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(
            "var d = new Date(0); Number.isNaN(d.setUTCSeconds(undefined, 1)) && Number.isNaN(d.getTime());"
        ),
        Ok(Value::boolean(true))
    );
    assert_eq!(
        eval(
            "var d = new Date(0); Number.isNaN(d.setUTCMilliseconds()) && Number.isNaN(d.getTime());"
        ),
        Ok(Value::boolean(true))
    );
}

#[test]
fn date_setters_coerce_arguments_before_invalid_date_return() {
    assert_eq!(
        eval(
            "var d = new Date(NaN); var calls = 0; \
             var value = { valueOf() { calls++; d.setTime(0); return 1; } }; \
             var result = d.setDate(value); \
             calls + ':' + Number.isNaN(result) + ':' + d.getTime();"
        ),
        Ok(Value::string("1:true:0".to_owned().into()))
    );
    assert_eq!(
        eval(
            "var d = new Date(NaN); var effects = []; \
             var month = { valueOf() { effects.push('month'); return 0; } }; \
             var date = { valueOf() { effects.push('date'); d.setTime(0); return 1; } }; \
             var result = d.setMonth(month, date); \
             effects.join(',') + ':' + Number.isNaN(result) + ':' + d.getTime();"
        ),
        Ok(Value::string("month,date:true:0".to_owned().into()))
    );
    assert_eq!(
        eval(
            "var d = new Date(NaN); var calls = 0; \
             var value = { valueOf() { calls++; d.setTime(0); return 1; } }; \
             var result = d.setUTCHours(value); \
             calls + ':' + Number.isNaN(result) + ':' + d.getTime();"
        ),
        Ok(Value::string("1:true:0".to_owned().into()))
    );
}

#[test]
fn date_setters_coerce_optional_arguments_with_environment() {
    assert_eq!(
        eval(
            "var d = new Date('2016-07-07T11:36:23.002Z'); var calls = 0; \
             var month = { valueOf() { calls++; return 2; } }; \
             d.setFullYear(2016, month); calls + ':' + d.toISOString();"
        ),
        Ok(Value::string(
            "1:2016-03-07T11:36:23.002Z".to_owned().into()
        ))
    );
    assert_eq!(
        eval(
            "var d = new Date('2016-07-07T11:36:23.002Z'); var calls = 0; \
             var day = { valueOf() { calls++; return 2; } }; \
             d.setUTCMonth(6, day); calls + ':' + d.toISOString();"
        ),
        Ok(Value::string(
            "1:2016-07-02T11:36:23.002Z".to_owned().into()
        ))
    );
}

#[test]
fn date_fast_natives_preserve_getters_setters_statics_and_fallbacks() {
    // Date.now, Date.UTC (numeric fast path + extra ignored args + non-Number fallback),
    // and all 12 Date.prototype getters/valueOf including via Function.prototype.call.
    assert_eq!(
        eval(
            "(function () { \
                var now = Date.now(); \
                var utc = Date.UTC(2024, 1, 29, 12, 34, 56, 789); \
                var extraIgnored = 0; \
                var utcExtra = Date.UTC(2024, 1, 29, 12, 34, 56, 789, { valueOf() { extraIgnored++; return 1; } }); \
                var coerced = 0; \
                var utcCoerced = Date.UTC({ valueOf() { coerced++; return 2024; } }, 0, 1); \
                var d = new Date(utc); \
                var parts = [ \
                    d.getTime(), \
                    d.valueOf(), \
                    d.getTimezoneOffset(), \
                    d.getYear(), \
                    d.getUTCFullYear(), \
                    d.getUTCMonth(), \
                    d.getUTCDate(), \
                    d.getUTCDay(), \
                    d.getUTCHours(), \
                    d.getUTCMinutes(), \
                    d.getUTCSeconds(), \
                    d.getUTCMilliseconds() \
                ]; \
                var viaCall = Date.prototype.getUTCFullYear.call(d); \
                var nanDate = new Date(NaN); \
                var nanGetters = Number.isNaN(nanDate.getTime()) \
                    && Number.isNaN(nanDate.getTimezoneOffset()) \
                    && Number.isNaN(nanDate.getUTCFullYear()) \
                    && Number.isNaN(nanDate.getYear()); \
                return [ \
                    Number.isFinite(now) && now > 0, \
                    utc === utcExtra && extraIgnored === 0, \
                    utcCoerced === Date.UTC(2024, 0, 1) && coerced === 1, \
                    parts.join(','), \
                    viaCall === 2024, \
                    nanGetters \
                ].join('|'); \
            })();"
        ),
        Ok(Value::string(
            "true|true|true|1709210096789,1709210096789,0,124,2024,1,29,4,12,34,56,789|true|true"
                .into()
        ))
    );

    // Hot-loop fast setters, NaN-date resurrection (setUTCFullYear/setYear) vs non-mutation,
    // setTime extra-arg / undefined / empty-arg handling, and Function.prototype.call forwarding.
    assert_eq!(
        eval(
            "(function () { \
                var d = new Date(0); \
                for (var i = 0; i < 8; i++) { \
                    d.setUTCFullYear(2020 + i, 5, 15); \
                    d.setUTCMonth(6, 20); \
                    d.setUTCDate(21); \
                    d.setUTCHours(8, 9, 10, 11); \
                    d.setUTCMinutes(22, 33, 44); \
                    d.setUTCSeconds(55, 66); \
                    d.setUTCMilliseconds(77); \
                } \
                var isoAfterLoop = d.toISOString(); \
                var resurrected = new Date(NaN); \
                resurrected.setUTCFullYear(2025, 0, 2); \
                var resIso = resurrected.toISOString(); \
                var yearRes = new Date(NaN); \
                yearRes.setYear(99); \
                var yearIso = yearRes.toISOString(); \
                var stillNaN = new Date(NaN); \
                var nanMutResults = [ \
                    stillNaN.setUTCMonth(1), \
                    stillNaN.setUTCDate(2), \
                    stillNaN.setUTCHours(3, 4, 5, 6), \
                    stillNaN.setUTCMinutes(4), \
                    stillNaN.setUTCSeconds(5), \
                    stillNaN.setUTCMilliseconds(6) \
                ].every(Number.isNaN) && Number.isNaN(stillNaN.getTime()); \
                var st = new Date(0); \
                var extraRan = 0; \
                var stVal = st.setTime(5000, { valueOf() { extraRan++; return 1; } }); \
                var stViaCall = Date.prototype.setTime.call(st, 6000); \
                var stUndef = Number.isNaN(st.setTime(undefined)) && Number.isNaN(st.getTime()); \
                st.setTime(0); \
                var stEmpty = Number.isNaN(st.setTime()) && Number.isNaN(st.getTime()); \
                st.setTime(0); \
                var undefSecond = Number.isNaN(st.setUTCFullYear(2020, undefined)) && Number.isNaN(st.getTime()); \
                st.setTime(0); \
                var clipped = Number.isNaN(st.setTime(8.64e15 + 1)) && Number.isNaN(st.getTime()); \
                return [isoAfterLoop, resIso, yearIso, nanMutResults, stVal, extraRan, stViaCall, stUndef, stEmpty, undefSecond, clipped].join('|'); \
            })();"
        ),
        Ok(Value::string(
            "2027-07-21T08:22:55.077Z|2025-01-02T00:00:00.000Z|1999-01-01T00:00:00.000Z|true|5000|0|6000|true|true|true|true"
                .into()
        ))
    );

    // Non-Date receiver must throw TypeError on both getters and setters.
    assert_eq!(
        eval(
            "(function () { \
                var methods = [ \
                    Date.prototype.getTime, Date.prototype.getUTCFullYear, Date.prototype.valueOf, \
                    Date.prototype.setTime, Date.prototype.setYear, Date.prototype.setUTCFullYear, \
                    Date.prototype.setUTCMonth, Date.prototype.setUTCDate, Date.prototype.setUTCHours, \
                    Date.prototype.setUTCMinutes, Date.prototype.setUTCSeconds, Date.prototype.setUTCMilliseconds \
                ]; \
                for (var i = 0; i < methods.length; i++) { \
                    var threw = false; \
                    try { methods[i].call({}, 1); } catch (e) { threw = e instanceof TypeError; } \
                    if (!threw) return false; \
                } \
                return true; \
            })();"
        ),
        Ok(Value::boolean(true))
    );
}
