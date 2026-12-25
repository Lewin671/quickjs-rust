use std::collections::HashMap;

use crate::builtins::install::{
    BuiltinMethod, install_function_methods_with_extras, install_global_binding,
};
use crate::{Function, NativeFunction, ObjectRef, Property, Value, string_prototype, symbol};

const STRING_PROTOTYPE_METHODS: &[BuiltinMethod] = &[
    BuiltinMethod::new("at", 1, NativeFunction::StringPrototypeAt),
    BuiltinMethod::new("anchor", 1, NativeFunction::StringPrototypeAnchor),
    BuiltinMethod::new("big", 0, NativeFunction::StringPrototypeBig),
    BuiltinMethod::new("blink", 0, NativeFunction::StringPrototypeBlink),
    BuiltinMethod::new("bold", 0, NativeFunction::StringPrototypeBold),
    BuiltinMethod::new("charAt", 1, NativeFunction::StringPrototypeCharAt),
    BuiltinMethod::new("charCodeAt", 1, NativeFunction::StringPrototypeCharCodeAt),
    BuiltinMethod::new("codePointAt", 1, NativeFunction::StringPrototypeCodePointAt),
    BuiltinMethod::new("concat", 1, NativeFunction::StringPrototypeConcat),
    BuiltinMethod::new("endsWith", 1, NativeFunction::StringPrototypeEndsWith),
    BuiltinMethod::new("fixed", 0, NativeFunction::StringPrototypeFixed),
    BuiltinMethod::new("fontcolor", 1, NativeFunction::StringPrototypeFontcolor),
    BuiltinMethod::new("fontsize", 1, NativeFunction::StringPrototypeFontsize),
    BuiltinMethod::new("includes", 1, NativeFunction::StringPrototypeIncludes),
    BuiltinMethod::new("indexOf", 1, NativeFunction::StringPrototypeIndexOf),
    BuiltinMethod::new("italics", 0, NativeFunction::StringPrototypeItalics),
    BuiltinMethod::new(
        "isWellFormed",
        0,
        NativeFunction::StringPrototypeIsWellFormed,
    ),
    BuiltinMethod::new("lastIndexOf", 1, NativeFunction::StringPrototypeLastIndexOf),
    BuiltinMethod::new("link", 1, NativeFunction::StringPrototypeLink),
    BuiltinMethod::new(
        "localeCompare",
        1,
        NativeFunction::StringPrototypeLocaleCompare,
    ),
    BuiltinMethod::new("match", 1, NativeFunction::StringPrototypeMatch),
    BuiltinMethod::new("matchAll", 1, NativeFunction::StringPrototypeMatchAll),
    BuiltinMethod::new("normalize", 0, NativeFunction::StringPrototypeNormalize),
    BuiltinMethod::new("padEnd", 1, NativeFunction::StringPrototypePadEnd),
    BuiltinMethod::new("padStart", 1, NativeFunction::StringPrototypePadStart),
    BuiltinMethod::new("repeat", 1, NativeFunction::StringPrototypeRepeat),
    BuiltinMethod::new("replace", 2, NativeFunction::StringPrototypeReplace),
    BuiltinMethod::new("replaceAll", 2, NativeFunction::StringPrototypeReplaceAll),
    BuiltinMethod::new("search", 1, NativeFunction::StringPrototypeSearch),
    BuiltinMethod::new("slice", 2, NativeFunction::StringPrototypeSlice),
    BuiltinMethod::new("small", 0, NativeFunction::StringPrototypeSmall),
    BuiltinMethod::new("split", 2, NativeFunction::StringPrototypeSplit),
    BuiltinMethod::new("startsWith", 1, NativeFunction::StringPrototypeStartsWith),
    BuiltinMethod::new("strike", 0, NativeFunction::StringPrototypeStrike),
    BuiltinMethod::new("substr", 2, NativeFunction::StringPrototypeSubstr),
    BuiltinMethod::new("substring", 2, NativeFunction::StringPrototypeSubstring),
    BuiltinMethod::new("sub", 0, NativeFunction::StringPrototypeSub),
    BuiltinMethod::new("sup", 0, NativeFunction::StringPrototypeSup),
    BuiltinMethod::new("toLowerCase", 0, NativeFunction::StringPrototypeToLowerCase),
    BuiltinMethod::new(
        "toLocaleLowerCase",
        0,
        NativeFunction::StringPrototypeToLocaleLowerCase,
    ),
    BuiltinMethod::new(
        "toLocaleUpperCase",
        0,
        NativeFunction::StringPrototypeToLocaleUpperCase,
    ),
    BuiltinMethod::new(
        "toWellFormed",
        0,
        NativeFunction::StringPrototypeToWellFormed,
    ),
    BuiltinMethod::new("trim", 0, NativeFunction::StringPrototypeTrim),
    BuiltinMethod::new("trimEnd", 0, NativeFunction::StringPrototypeTrimEnd),
    BuiltinMethod::new("trimStart", 0, NativeFunction::StringPrototypeTrimStart),
    BuiltinMethod::new("toString", 0, NativeFunction::StringPrototypeToString),
    BuiltinMethod::new("toUpperCase", 0, NativeFunction::StringPrototypeToUpperCase),
    BuiltinMethod::new("valueOf", 0, NativeFunction::StringPrototypeValueOf),
];

const STRING_STATIC_METHODS: &[BuiltinMethod] = &[
    BuiltinMethod::new("fromCharCode", 1, NativeFunction::StringFromCharCode),
    BuiltinMethod::new("fromCodePoint", 1, NativeFunction::StringFromCodePoint),
    BuiltinMethod::new("raw", 1, NativeFunction::StringRaw),
];

#[cold]
#[inline(never)]
pub(crate) fn install_string(
    env: &mut crate::context::Context<'_>,
    global_this: &Value,
    object_prototype: ObjectRef,
) {
    let string_prototype =
        ObjectRef::with_prototype(HashMap::new(), Some(object_prototype), env.realm().atoms());
    env.realm()
        .initialize_string_prototype(string_prototype.clone());
    super::constructor::define_string_data(&string_prototype, &crate::JsString::from(""), env);
    let string_function = Function::new_native_constructor_with_prototype(
        "String",
        1,
        NativeFunction::String,
        Property::fixed_non_enumerable(Value::object(string_prototype.clone())),
        env.realm(),
    );

    let mut proto_entries = Vec::with_capacity(3 + STRING_PROTOTYPE_METHODS.len());
    proto_entries.push((
        "constructor",
        Property::non_enumerable(Value::function(string_function.clone())),
    ));
    let mut trim_start = None;
    let mut trim_end = None;
    for method in STRING_PROTOTYPE_METHODS {
        let value = Value::function(Function::new_native_static(
            Some(method.name),
            usize::from(method.length),
            method.native,
            false,
            env.realm(),
        ));
        if method.native == NativeFunction::StringPrototypeTrimStart {
            trim_start = Some(value.clone());
        } else if method.native == NativeFunction::StringPrototypeTrimEnd {
            trim_end = Some(value.clone());
        }
        proto_entries.push((method.name, Property::non_enumerable(value)));
    }
    if let Some(trim_start) = trim_start {
        proto_entries.push(("trimLeft", Property::non_enumerable(trim_start)));
    }
    if let Some(trim_end) = trim_end {
        proto_entries.push(("trimRight", Property::non_enumerable(trim_end)));
    }
    string_prototype.define_builtin_properties(proto_entries);

    install_function_methods_with_extras(
        &string_function,
        Vec::new(),
        STRING_STATIC_METHODS,
        Vec::new(),
        env.realm(),
    );
    install_global_binding(env, global_this, "String", Value::function(string_function));
}

#[cold]
#[inline(never)]
pub(crate) fn install_string_well_known_symbols(env: &crate::context::Context<'_>) {
    let Some(prototype) = string_prototype(env) else {
        return;
    };
    let Some(iterator) = symbol::iterator_symbol(env) else {
        return;
    };
    prototype.define_symbol_property(
        iterator,
        Property::non_enumerable(Value::function(Function::new_native_static(
            Some("[Symbol.iterator]"),
            0,
            NativeFunction::StringPrototypeIterator,
            false,
            env.realm(),
        ))),
    );
}
