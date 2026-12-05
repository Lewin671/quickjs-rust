use std::collections::HashMap;

use crate::{Function, NativeFunction, ObjectRef, Property, Value, string_prototype, symbol};

const STRING_PROTOTYPE_METHODS: &[(&str, usize, NativeFunction)] = &[
    ("at", 1, NativeFunction::StringPrototypeAt),
    ("anchor", 1, NativeFunction::StringPrototypeAnchor),
    ("big", 0, NativeFunction::StringPrototypeBig),
    ("blink", 0, NativeFunction::StringPrototypeBlink),
    ("bold", 0, NativeFunction::StringPrototypeBold),
    ("charAt", 1, NativeFunction::StringPrototypeCharAt),
    ("charCodeAt", 1, NativeFunction::StringPrototypeCharCodeAt),
    ("codePointAt", 1, NativeFunction::StringPrototypeCodePointAt),
    ("concat", 1, NativeFunction::StringPrototypeConcat),
    ("endsWith", 1, NativeFunction::StringPrototypeEndsWith),
    ("fixed", 0, NativeFunction::StringPrototypeFixed),
    ("fontcolor", 1, NativeFunction::StringPrototypeFontcolor),
    ("fontsize", 1, NativeFunction::StringPrototypeFontsize),
    ("includes", 1, NativeFunction::StringPrototypeIncludes),
    ("indexOf", 1, NativeFunction::StringPrototypeIndexOf),
    ("italics", 0, NativeFunction::StringPrototypeItalics),
    (
        "isWellFormed",
        0,
        NativeFunction::StringPrototypeIsWellFormed,
    ),
    ("lastIndexOf", 1, NativeFunction::StringPrototypeLastIndexOf),
    ("link", 1, NativeFunction::StringPrototypeLink),
    (
        "localeCompare",
        1,
        NativeFunction::StringPrototypeLocaleCompare,
    ),
    ("match", 1, NativeFunction::StringPrototypeMatch),
    ("matchAll", 1, NativeFunction::StringPrototypeMatchAll),
    ("normalize", 0, NativeFunction::StringPrototypeNormalize),
    ("padEnd", 1, NativeFunction::StringPrototypePadEnd),
    ("padStart", 1, NativeFunction::StringPrototypePadStart),
    ("repeat", 1, NativeFunction::StringPrototypeRepeat),
    ("replace", 2, NativeFunction::StringPrototypeReplace),
    ("replaceAll", 2, NativeFunction::StringPrototypeReplaceAll),
    ("search", 1, NativeFunction::StringPrototypeSearch),
    ("slice", 2, NativeFunction::StringPrototypeSlice),
    ("small", 0, NativeFunction::StringPrototypeSmall),
    ("split", 2, NativeFunction::StringPrototypeSplit),
    ("startsWith", 1, NativeFunction::StringPrototypeStartsWith),
    ("strike", 0, NativeFunction::StringPrototypeStrike),
    ("substr", 2, NativeFunction::StringPrototypeSubstr),
    ("substring", 2, NativeFunction::StringPrototypeSubstring),
    ("sub", 0, NativeFunction::StringPrototypeSub),
    ("sup", 0, NativeFunction::StringPrototypeSup),
    ("toLowerCase", 0, NativeFunction::StringPrototypeToLowerCase),
    (
        "toLocaleLowerCase",
        0,
        NativeFunction::StringPrototypeToLocaleLowerCase,
    ),
    (
        "toLocaleUpperCase",
        0,
        NativeFunction::StringPrototypeToLocaleUpperCase,
    ),
    (
        "toWellFormed",
        0,
        NativeFunction::StringPrototypeToWellFormed,
    ),
    ("trim", 0, NativeFunction::StringPrototypeTrim),
    ("trimEnd", 0, NativeFunction::StringPrototypeTrimEnd),
    ("trimStart", 0, NativeFunction::StringPrototypeTrimStart),
    ("toString", 0, NativeFunction::StringPrototypeToString),
    ("toUpperCase", 0, NativeFunction::StringPrototypeToUpperCase),
    ("valueOf", 0, NativeFunction::StringPrototypeValueOf),
];

pub(crate) fn install_string(
    env: &mut crate::context::Context<'_>,
    global_this: &Value,
    object_prototype: ObjectRef,
) {
    let string_prototype = ObjectRef::with_prototype(
        HashMap::new(),
        Some(object_prototype.clone()),
        env.realm().atoms(),
    );
    env.realm()
        .initialize_string_prototype(string_prototype.clone());
    super::constructor::define_string_data(&string_prototype, &crate::JsString::from(""), env);
    let string_function =
        Function::new_native(Some("String"), 1, NativeFunction::String, true, env.realm());
    string_prototype.define_non_enumerable(
        "constructor".to_owned(),
        Value::function(string_function.clone()),
    );
    for (name, length, native) in STRING_PROTOTYPE_METHODS {
        define_object_method(env.realm(), &string_prototype, name, *length, *native);
    }
    define_object_alias(&string_prototype, "trimLeft", "trimStart");
    define_object_alias(&string_prototype, "trimRight", "trimEnd");
    string_function.define_property(
        "prototype".to_owned(),
        Property::fixed_non_enumerable(Value::object(string_prototype)),
    );
    define_function_property(
        &string_function,
        "fromCharCode",
        1,
        NativeFunction::StringFromCharCode,
    );
    define_function_property(
        &string_function,
        "fromCodePoint",
        1,
        NativeFunction::StringFromCodePoint,
    );
    define_function_property(&string_function, "raw", 1, NativeFunction::StringRaw);
    let string_value = Value::function(string_function);
    env.insert_realm("String".to_owned(), string_value.clone());
    if let crate::ValueView::Object(global_object) = global_this.view() {
        global_object.define_non_enumerable("String".to_owned(), string_value);
    }
}

pub(crate) fn install_string_well_known_symbols(env: &crate::context::Context<'_>) {
    let Some(prototype) = string_prototype(env) else {
        return;
    };
    let Some(iterator) = symbol::iterator_symbol(env) else {
        return;
    };
    prototype.define_symbol_property(
        iterator,
        Property::non_enumerable(Value::function(Function::new_native(
            Some("[Symbol.iterator]"),
            0,
            NativeFunction::StringPrototypeIterator,
            false,
            env.realm(),
        ))),
    );
}

fn define_object_method(
    realm: &crate::function::Realm,
    object: &ObjectRef,
    key: &str,
    length: usize,
    native: NativeFunction,
) {
    object.define_non_enumerable(
        key.to_owned(),
        Value::function(Function::new_native(
            Some(key),
            length,
            native,
            false,
            realm,
        )),
    );
}

fn define_object_alias(object: &ObjectRef, key: &str, target: &str) {
    if let Some(value) = object.get(target) {
        object.define_non_enumerable(key.to_owned(), value);
    }
}

fn define_function_property(function: &Function, key: &str, length: usize, native: NativeFunction) {
    function.define_property(
        key.to_owned(),
        Property::non_enumerable(Value::function(Function::new_native(
            Some(key),
            length,
            native,
            false,
            function.creation_realm(),
        ))),
    );
}
