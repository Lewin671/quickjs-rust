use std::collections::HashMap;

use crate::builtins::install::{
    BuiltinMethod, install_function_methods_with_extras, install_global_binding,
};
use crate::{Function, NativeFunction, ObjectRef, Property, Value, symbol};

const DATE_PROTOTYPE_METHODS_BEFORE_UTC: &[BuiltinMethod] = &[
    BuiltinMethod::new("getTime", 0, NativeFunction::DatePrototypeGetTime),
    BuiltinMethod::new(
        "getTimezoneOffset",
        0,
        NativeFunction::DatePrototypeGetTimezoneOffset,
    ),
    BuiltinMethod::new("getYear", 0, NativeFunction::DatePrototypeGetYear),
    BuiltinMethod::new(
        "getFullYear",
        0,
        NativeFunction::DatePrototypeGetUtcFullYear,
    ),
    BuiltinMethod::new("getMonth", 0, NativeFunction::DatePrototypeGetUtcMonth),
    BuiltinMethod::new("getDate", 0, NativeFunction::DatePrototypeGetUtcDate),
    BuiltinMethod::new("getDay", 0, NativeFunction::DatePrototypeGetUtcDay),
    BuiltinMethod::new("getHours", 0, NativeFunction::DatePrototypeGetUtcHours),
    BuiltinMethod::new("getMinutes", 0, NativeFunction::DatePrototypeGetUtcMinutes),
    BuiltinMethod::new("getSeconds", 0, NativeFunction::DatePrototypeGetUtcSeconds),
    BuiltinMethod::new(
        "getMilliseconds",
        0,
        NativeFunction::DatePrototypeGetUtcMilliseconds,
    ),
    BuiltinMethod::new("setYear", 1, NativeFunction::DatePrototypeSetYear),
    BuiltinMethod::new("getUTCDate", 0, NativeFunction::DatePrototypeGetUtcDate),
    BuiltinMethod::new("getUTCDay", 0, NativeFunction::DatePrototypeGetUtcDay),
    BuiltinMethod::new(
        "getUTCFullYear",
        0,
        NativeFunction::DatePrototypeGetUtcFullYear,
    ),
    BuiltinMethod::new("getUTCHours", 0, NativeFunction::DatePrototypeGetUtcHours),
    BuiltinMethod::new(
        "getUTCMilliseconds",
        0,
        NativeFunction::DatePrototypeGetUtcMilliseconds,
    ),
    BuiltinMethod::new(
        "getUTCMinutes",
        0,
        NativeFunction::DatePrototypeGetUtcMinutes,
    ),
    BuiltinMethod::new("getUTCMonth", 0, NativeFunction::DatePrototypeGetUtcMonth),
    BuiltinMethod::new(
        "getUTCSeconds",
        0,
        NativeFunction::DatePrototypeGetUtcSeconds,
    ),
    BuiltinMethod::new("setTime", 1, NativeFunction::DatePrototypeSetTime),
    BuiltinMethod::new(
        "setFullYear",
        3,
        NativeFunction::DatePrototypeSetUtcFullYear,
    ),
    BuiltinMethod::new("setMonth", 2, NativeFunction::DatePrototypeSetUtcMonth),
    BuiltinMethod::new("setDate", 1, NativeFunction::DatePrototypeSetUtcDate),
    BuiltinMethod::new("setHours", 4, NativeFunction::DatePrototypeSetUtcHours),
    BuiltinMethod::new("setMinutes", 3, NativeFunction::DatePrototypeSetUtcMinutes),
    BuiltinMethod::new("setSeconds", 2, NativeFunction::DatePrototypeSetUtcSeconds),
    BuiltinMethod::new(
        "setMilliseconds",
        1,
        NativeFunction::DatePrototypeSetUtcMilliseconds,
    ),
    BuiltinMethod::new("setUTCDate", 1, NativeFunction::DatePrototypeSetUtcDate),
    BuiltinMethod::new(
        "setUTCFullYear",
        3,
        NativeFunction::DatePrototypeSetUtcFullYear,
    ),
    BuiltinMethod::new("setUTCHours", 4, NativeFunction::DatePrototypeSetUtcHours),
    BuiltinMethod::new(
        "setUTCMilliseconds",
        1,
        NativeFunction::DatePrototypeSetUtcMilliseconds,
    ),
    BuiltinMethod::new(
        "setUTCMinutes",
        3,
        NativeFunction::DatePrototypeSetUtcMinutes,
    ),
    BuiltinMethod::new("setUTCMonth", 2, NativeFunction::DatePrototypeSetUtcMonth),
    BuiltinMethod::new(
        "setUTCSeconds",
        2,
        NativeFunction::DatePrototypeSetUtcSeconds,
    ),
    BuiltinMethod::new("toDateString", 0, NativeFunction::DatePrototypeToDateString),
    BuiltinMethod::new("toLocaleString", 0, NativeFunction::DatePrototypeToString),
    BuiltinMethod::new(
        "toLocaleDateString",
        0,
        NativeFunction::DatePrototypeToDateString,
    ),
    BuiltinMethod::new(
        "toLocaleTimeString",
        0,
        NativeFunction::DatePrototypeToTimeString,
    ),
    BuiltinMethod::new("toISOString", 0, NativeFunction::DatePrototypeToISOString),
    BuiltinMethod::new("toJSON", 1, NativeFunction::DatePrototypeToJson),
    BuiltinMethod::new("toString", 0, NativeFunction::DatePrototypeToString),
    BuiltinMethod::new("toTimeString", 0, NativeFunction::DatePrototypeToTimeString),
];

const DATE_STATIC_METHODS: &[BuiltinMethod] = &[
    BuiltinMethod::new("now", 0, NativeFunction::DateNow),
    BuiltinMethod::new("parse", 1, NativeFunction::DateParse),
    BuiltinMethod::new("UTC", 7, NativeFunction::DateUtc),
];

#[cold]
#[inline(never)]
pub(crate) fn install_date(
    env: &mut crate::context::Context<'_>,
    global_this: &Value,
    object_prototype: ObjectRef,
) {
    let realm = env.realm();
    let date_prototype =
        ObjectRef::with_prototype(HashMap::new(), Some(object_prototype), realm.atoms());
    let date_function =
        Function::new_native_without_prototype("Date", 7, NativeFunction::Date, realm);

    let mut proto_entries = Vec::with_capacity(DATE_PROTOTYPE_METHODS_BEFORE_UTC.len() + 4);
    proto_entries.push((
        "constructor",
        Property::non_enumerable(Value::function(date_function.clone())),
    ));
    for method in DATE_PROTOTYPE_METHODS_BEFORE_UTC {
        proto_entries.push((
            method.name,
            Property::non_enumerable(Value::function(Function::new_native_static(
                Some(method.name),
                usize::from(method.length),
                method.native,
                false,
                realm,
            ))),
        ));
    }
    let to_utc_string = Value::function(Function::new_native_static(
        Some("toUTCString"),
        0,
        NativeFunction::DatePrototypeToUtcString,
        false,
        realm,
    ));
    proto_entries.push((
        "toUTCString",
        Property::non_enumerable(to_utc_string.clone()),
    ));
    proto_entries.push(("toGMTString", Property::non_enumerable(to_utc_string)));
    proto_entries.push((
        "valueOf",
        Property::non_enumerable(Value::function(Function::new_native_static(
            Some("valueOf"),
            0,
            NativeFunction::DatePrototypeValueOf,
            false,
            realm,
        ))),
    ));
    date_prototype.define_builtin_properties(proto_entries);

    if let Some(to_primitive) = symbol::to_primitive_symbol(env) {
        date_prototype.define_symbol_property(
            to_primitive,
            Property::data(
                Value::function(Function::new_native_static(
                    Some("[Symbol.toPrimitive]"),
                    1,
                    NativeFunction::DatePrototypeToPrimitive,
                    false,
                    env.realm(),
                )),
                false,
                false,
                true,
            ),
        );
    }

    env.realm().initialize_constructor_prototype(
        crate::context::ConstructorIntrinsic::Date,
        date_prototype.clone(),
    );
    install_function_methods_with_extras(
        &date_function,
        vec![(
            "prototype",
            Property::fixed_non_enumerable(Value::object(date_prototype)),
        )],
        DATE_STATIC_METHODS,
        Vec::new(),
        env.realm(),
    );

    install_global_binding(env, global_this, "Date", Value::function(date_function));
}
