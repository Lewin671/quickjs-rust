use std::collections::HashMap;

use crate::builtins::install::{
    BuiltinMethod, install_function_methods_with_extras, install_global_binding,
};
use crate::{Function, NativeFunction, ObjectRef, Property, Value};

const NUMBER_PROTOTYPE_METHODS: &[BuiltinMethod] = &[
    BuiltinMethod::new(
        "toExponential",
        1,
        NativeFunction::NumberPrototypeToExponential,
    ),
    BuiltinMethod::new("toFixed", 1, NativeFunction::NumberPrototypeToFixed),
    BuiltinMethod::new("toPrecision", 1, NativeFunction::NumberPrototypeToPrecision),
    BuiltinMethod::new("toString", 1, NativeFunction::NumberPrototypeToString),
    BuiltinMethod::new(
        "toLocaleString",
        0,
        NativeFunction::NumberPrototypeToLocaleString,
    ),
    BuiltinMethod::new("valueOf", 0, NativeFunction::NumberPrototypeValueOf),
];

const NUMBER_CONSTANTS: &[(&str, f64)] = &[
    ("EPSILON", f64::EPSILON),
    ("MAX_SAFE_INTEGER", 9_007_199_254_740_991.0),
    ("MAX_VALUE", f64::MAX),
    ("MIN_SAFE_INTEGER", -9_007_199_254_740_991.0),
    ("MIN_VALUE", f64::from_bits(1)),
    ("NaN", f64::NAN),
    ("NEGATIVE_INFINITY", f64::NEG_INFINITY),
    ("POSITIVE_INFINITY", f64::INFINITY),
];

const NUMBER_STATIC_METHODS: &[BuiltinMethod] = &[
    BuiltinMethod::new("isFinite", 1, NativeFunction::NumberIsFinite),
    BuiltinMethod::new("isInteger", 1, NativeFunction::NumberIsInteger),
    BuiltinMethod::new("isNaN", 1, NativeFunction::NumberIsNaN),
    BuiltinMethod::new("isSafeInteger", 1, NativeFunction::NumberIsSafeInteger),
];

#[cold]
#[inline(never)]
pub(crate) fn install_number(
    env: &mut crate::context::Context<'_>,
    global_this: &Value,
    object_prototype: ObjectRef,
) {
    let number_prototype =
        ObjectRef::with_prototype(HashMap::new(), Some(object_prototype), env.realm().atoms());
    env.realm()
        .initialize_number_prototype(number_prototype.clone());
    number_prototype.set_number_data(0.0);

    let number_function = Function::new_native_constructor_with_prototype(
        "Number",
        1,
        NativeFunction::Number,
        Property::fixed_non_enumerable(Value::object(number_prototype.clone())),
        env.realm(),
    );

    let mut proto_entries = Vec::with_capacity(1 + NUMBER_PROTOTYPE_METHODS.len());
    proto_entries.push((
        "constructor",
        Property::non_enumerable(Value::function(number_function.clone())),
    ));
    append_builtin_methods(&mut proto_entries, NUMBER_PROTOTYPE_METHODS, env.realm());
    number_prototype.define_builtin_properties(proto_entries);

    let parse_float_value = Value::function(Function::new_native_static(
        Some("parseFloat"),
        1,
        NativeFunction::ParseFloat,
        false,
        env.realm(),
    ));
    let parse_int_value = Value::function(Function::new_native_static(
        Some("parseInt"),
        2,
        NativeFunction::ParseInt,
        false,
        env.realm(),
    ));
    let constants = build_number_constants(NUMBER_CONSTANTS);
    install_function_methods_with_extras(
        &number_function,
        constants,
        NUMBER_STATIC_METHODS,
        vec![
            (
                "parseFloat",
                Property::non_enumerable(parse_float_value.clone()),
            ),
            (
                "parseInt",
                Property::non_enumerable(parse_int_value.clone()),
            ),
        ],
        env.realm(),
    );

    install_global_binding(env, global_this, "Number", Value::function(number_function));
    install_global_binding(env, global_this, "parseFloat", parse_float_value);
    install_global_binding(env, global_this, "parseInt", parse_int_value);
}

#[cold]
#[inline(never)]
fn append_builtin_methods(
    entries: &mut Vec<(&'static str, Property)>,
    methods: &[BuiltinMethod],
    realm: &crate::function::Realm,
) {
    for method in methods {
        entries.push((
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
}

#[cold]
#[inline(never)]
fn build_number_constants(specs: &[(&'static str, f64)]) -> Vec<(&'static str, Property)> {
    specs
        .iter()
        .map(|&(name, value)| {
            (
                name,
                Property::data(Value::number(value), false, false, false),
            )
        })
        .collect()
}

pub(crate) fn is_number_object(object: &ObjectRef) -> bool {
    object.number_data().is_some()
}
