use std::collections::HashMap;

use crate::builtins::install::{
    BuiltinMethod, install_function_methods_with_extras, install_global_binding,
};
use crate::{Function, NativeFunction, ObjectRef, Property, Value, symbol};

const ARRAY_PROTOTYPE_METHODS: &[BuiltinMethod] = &[
    BuiltinMethod::new("at", 1, NativeFunction::ArrayPrototypeAt),
    BuiltinMethod::new("concat", 1, NativeFunction::ArrayPrototypeConcat),
    BuiltinMethod::new("copyWithin", 2, NativeFunction::ArrayPrototypeCopyWithin),
    BuiltinMethod::new("entries", 0, NativeFunction::ArrayPrototypeEntries),
    BuiltinMethod::new("every", 1, NativeFunction::ArrayPrototypeEvery),
    BuiltinMethod::new("fill", 1, NativeFunction::ArrayPrototypeFill),
    BuiltinMethod::new("flat", 0, NativeFunction::ArrayPrototypeFlat),
    BuiltinMethod::new("flatMap", 1, NativeFunction::ArrayPrototypeFlatMap),
    BuiltinMethod::new("filter", 1, NativeFunction::ArrayPrototypeFilter),
    BuiltinMethod::new("find", 1, NativeFunction::ArrayPrototypeFind),
    BuiltinMethod::new("findIndex", 1, NativeFunction::ArrayPrototypeFindIndex),
    BuiltinMethod::new("findLast", 1, NativeFunction::ArrayPrototypeFindLast),
    BuiltinMethod::new(
        "findLastIndex",
        1,
        NativeFunction::ArrayPrototypeFindLastIndex,
    ),
    BuiltinMethod::new("forEach", 1, NativeFunction::ArrayPrototypeForEach),
    BuiltinMethod::new("includes", 1, NativeFunction::ArrayPrototypeIncludes),
    BuiltinMethod::new("join", 1, NativeFunction::ArrayPrototypeJoin),
    BuiltinMethod::new("indexOf", 1, NativeFunction::ArrayPrototypeIndexOf),
    BuiltinMethod::new("keys", 0, NativeFunction::ArrayPrototypeKeys),
    BuiltinMethod::new("lastIndexOf", 1, NativeFunction::ArrayPrototypeLastIndexOf),
    BuiltinMethod::new("map", 1, NativeFunction::ArrayPrototypeMap),
    BuiltinMethod::new("pop", 0, NativeFunction::ArrayPrototypePop),
    BuiltinMethod::new("push", 1, NativeFunction::ArrayPrototypePush),
    BuiltinMethod::new("reduce", 1, NativeFunction::ArrayPrototypeReduce),
    BuiltinMethod::new("reduceRight", 1, NativeFunction::ArrayPrototypeReduceRight),
    BuiltinMethod::new("reverse", 0, NativeFunction::ArrayPrototypeReverse),
    BuiltinMethod::new("shift", 0, NativeFunction::ArrayPrototypeShift),
    BuiltinMethod::new("slice", 2, NativeFunction::ArrayPrototypeSlice),
    BuiltinMethod::new("some", 1, NativeFunction::ArrayPrototypeSome),
    BuiltinMethod::new("sort", 1, NativeFunction::ArrayPrototypeSort),
    BuiltinMethod::new("splice", 2, NativeFunction::ArrayPrototypeSplice),
    BuiltinMethod::new("toString", 0, NativeFunction::ArrayPrototypeToString),
    BuiltinMethod::new(
        "toLocaleString",
        0,
        NativeFunction::ArrayPrototypeToLocaleString,
    ),
    BuiltinMethod::new("toReversed", 0, NativeFunction::ArrayPrototypeToReversed),
    BuiltinMethod::new("toSpliced", 2, NativeFunction::ArrayPrototypeToSpliced),
    BuiltinMethod::new("toSorted", 1, NativeFunction::ArrayPrototypeToSorted),
    BuiltinMethod::new("unshift", 1, NativeFunction::ArrayPrototypeUnshift),
    BuiltinMethod::new("values", 0, NativeFunction::ArrayPrototypeValues),
    BuiltinMethod::new("with", 2, NativeFunction::ArrayPrototypeWith),
];

const ARRAY_STATIC_METHODS: &[BuiltinMethod] = &[
    BuiltinMethod::new("from", 1, NativeFunction::ArrayFrom),
    BuiltinMethod::new("fromAsync", 1, NativeFunction::ArrayFromAsync),
    BuiltinMethod::new("isArray", 1, NativeFunction::ArrayIsArray),
    BuiltinMethod::new("of", 0, NativeFunction::ArrayOf),
];

const ARRAY_UNSCOPABLES: &[&str] = &[
    "copyWithin",
    "entries",
    "fill",
    "find",
    "findIndex",
    "findLast",
    "findLastIndex",
    "flat",
    "flatMap",
    "includes",
    "keys",
    "toReversed",
    "toSorted",
    "toSpliced",
    "values",
];

#[cold]
#[inline(never)]
pub(crate) fn install_array(
    env: &mut crate::context::Context<'_>,
    global_this: &Value,
    object_prototype: ObjectRef,
) {
    let array_prototype =
        ObjectRef::with_prototype(HashMap::new(), Some(object_prototype), env.realm().atoms());
    array_prototype.mark_array_prototype_exotic();
    env.realm()
        .initialize_array_prototype(array_prototype.clone());
    let array_function = Function::new_native_constructor_with_prototype(
        "Array",
        1,
        NativeFunction::Array,
        Property::fixed_non_enumerable(Value::object(array_prototype.clone())),
        env.realm(),
    );

    let mut proto_entries = Vec::with_capacity(2 + ARRAY_PROTOTYPE_METHODS.len());
    proto_entries.push((
        "length",
        Property::data(Value::number(0.0), false, true, false),
    ));
    proto_entries.push((
        "constructor",
        Property::non_enumerable(Value::function(array_function.clone())),
    ));
    let mut values_fn = None;
    for method in ARRAY_PROTOTYPE_METHODS {
        let function = Function::new_native_static(
            Some(method.name),
            usize::from(method.length),
            method.native,
            false,
            env.realm(),
        );
        if method.native == NativeFunction::ArrayPrototypeValues {
            values_fn = Some(function.clone());
        }
        proto_entries.push((
            method.name,
            Property::non_enumerable(Value::function(function)),
        ));
    }
    array_prototype.define_builtin_properties(proto_entries);

    // Share %Array.prototype.values% so an arguments object's
    // `[Symbol.iterator]` is the same function object (spec %ArrayProto_values%).
    if let Some(values_fn) = values_fn {
        if let Some(iterator_sym) = symbol::iterator_symbol(env) {
            array_prototype.define_symbol_property(
                iterator_sym,
                Property::non_enumerable(Value::function(values_fn.clone())),
            );
        }
        env.realm().initialize_array_proto_values(values_fn);
    }
    define_array_unscopables(env, &array_prototype);

    symbol::define_species_accessor(env, &array_function);
    install_function_methods_with_extras(
        &array_function,
        Vec::new(),
        ARRAY_STATIC_METHODS,
        Vec::new(),
        env.realm(),
    );

    env.realm().initialize_intrinsic_constructor(
        crate::context::IntrinsicConstructor::Array,
        array_function.clone(),
    );
    if let (Some(proto_dep), Some(ctor_dep)) = (
        crate::Prototype::Object(array_prototype)
            .enter_prototype_mode()
            .and_then(|state| state.token()),
        crate::Prototype::Function(array_function.clone())
            .enter_prototype_mode()
            .and_then(|state| state.token()),
    ) {
        env.realm()
            .initialize_array_species_pristine(proto_dep, ctor_dep);
    }
    install_global_binding(env, global_this, "Array", Value::function(array_function));
}

#[cold]
#[inline(never)]
fn define_array_unscopables(env: &crate::context::Context<'_>, prototype: &ObjectRef) {
    let Some(symbol) = symbol::unscopables_symbol(env) else {
        return;
    };

    let unscopables = ObjectRef::new(HashMap::new(), env.realm().atoms());
    let entries = build_unscopables_entries(ARRAY_UNSCOPABLES);
    unscopables.define_builtin_properties(entries);

    prototype.define_symbol_property(
        symbol,
        Property::data(Value::object(unscopables), false, false, true),
    );
}

#[cold]
#[inline(never)]
fn build_unscopables_entries(names: &[&'static str]) -> Vec<(&'static str, Property)> {
    names
        .iter()
        .map(|&key| (key, Property::enumerable(Value::boolean(true))))
        .collect()
}
