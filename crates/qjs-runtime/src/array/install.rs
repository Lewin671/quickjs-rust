use std::collections::HashMap;

use crate::{Function, NativeFunction, ObjectRef, Property, Value, symbol};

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
    let array_function =
        Function::new_native(Some("Array"), 1, NativeFunction::Array, true, env.realm());
    array_prototype.define_property(
        "length".to_owned(),
        Property::data(Value::number(0.0), false, true, false),
    );
    array_prototype.define_non_enumerable(
        "constructor".to_owned(),
        Value::function(array_function.clone()),
    );
    define_array_prototype_function(
        env.realm(),
        &array_prototype,
        "at",
        1,
        NativeFunction::ArrayPrototypeAt,
    );
    define_array_prototype_function(
        env.realm(),
        &array_prototype,
        "concat",
        1,
        NativeFunction::ArrayPrototypeConcat,
    );
    define_array_prototype_function(
        env.realm(),
        &array_prototype,
        "copyWithin",
        2,
        NativeFunction::ArrayPrototypeCopyWithin,
    );
    define_array_prototype_function(
        env.realm(),
        &array_prototype,
        "entries",
        0,
        NativeFunction::ArrayPrototypeEntries,
    );
    define_array_prototype_function(
        env.realm(),
        &array_prototype,
        "every",
        1,
        NativeFunction::ArrayPrototypeEvery,
    );
    define_array_prototype_function(
        env.realm(),
        &array_prototype,
        "fill",
        1,
        NativeFunction::ArrayPrototypeFill,
    );
    define_array_prototype_function(
        env.realm(),
        &array_prototype,
        "flat",
        0,
        NativeFunction::ArrayPrototypeFlat,
    );
    define_array_prototype_function(
        env.realm(),
        &array_prototype,
        "flatMap",
        1,
        NativeFunction::ArrayPrototypeFlatMap,
    );
    define_array_prototype_function(
        env.realm(),
        &array_prototype,
        "filter",
        1,
        NativeFunction::ArrayPrototypeFilter,
    );
    define_array_prototype_function(
        env.realm(),
        &array_prototype,
        "find",
        1,
        NativeFunction::ArrayPrototypeFind,
    );
    define_array_prototype_function(
        env.realm(),
        &array_prototype,
        "findIndex",
        1,
        NativeFunction::ArrayPrototypeFindIndex,
    );
    define_array_prototype_function(
        env.realm(),
        &array_prototype,
        "findLast",
        1,
        NativeFunction::ArrayPrototypeFindLast,
    );
    define_array_prototype_function(
        env.realm(),
        &array_prototype,
        "findLastIndex",
        1,
        NativeFunction::ArrayPrototypeFindLastIndex,
    );
    define_array_prototype_function(
        env.realm(),
        &array_prototype,
        "forEach",
        1,
        NativeFunction::ArrayPrototypeForEach,
    );
    define_array_prototype_function(
        env.realm(),
        &array_prototype,
        "includes",
        1,
        NativeFunction::ArrayPrototypeIncludes,
    );
    define_array_prototype_function(
        env.realm(),
        &array_prototype,
        "join",
        1,
        NativeFunction::ArrayPrototypeJoin,
    );
    define_array_prototype_function(
        env.realm(),
        &array_prototype,
        "indexOf",
        1,
        NativeFunction::ArrayPrototypeIndexOf,
    );
    define_array_prototype_function(
        env.realm(),
        &array_prototype,
        "keys",
        0,
        NativeFunction::ArrayPrototypeKeys,
    );
    define_array_prototype_function(
        env.realm(),
        &array_prototype,
        "lastIndexOf",
        1,
        NativeFunction::ArrayPrototypeLastIndexOf,
    );
    define_array_prototype_function(
        env.realm(),
        &array_prototype,
        "map",
        1,
        NativeFunction::ArrayPrototypeMap,
    );
    define_array_prototype_function(
        env.realm(),
        &array_prototype,
        "pop",
        0,
        NativeFunction::ArrayPrototypePop,
    );
    define_array_prototype_function(
        env.realm(),
        &array_prototype,
        "push",
        1,
        NativeFunction::ArrayPrototypePush,
    );
    define_array_prototype_function(
        env.realm(),
        &array_prototype,
        "reduce",
        1,
        NativeFunction::ArrayPrototypeReduce,
    );
    define_array_prototype_function(
        env.realm(),
        &array_prototype,
        "reduceRight",
        1,
        NativeFunction::ArrayPrototypeReduceRight,
    );
    define_array_prototype_function(
        env.realm(),
        &array_prototype,
        "reverse",
        0,
        NativeFunction::ArrayPrototypeReverse,
    );
    define_array_prototype_function(
        env.realm(),
        &array_prototype,
        "shift",
        0,
        NativeFunction::ArrayPrototypeShift,
    );
    define_array_prototype_function(
        env.realm(),
        &array_prototype,
        "slice",
        2,
        NativeFunction::ArrayPrototypeSlice,
    );
    define_array_prototype_function(
        env.realm(),
        &array_prototype,
        "some",
        1,
        NativeFunction::ArrayPrototypeSome,
    );
    define_array_prototype_function(
        env.realm(),
        &array_prototype,
        "sort",
        1,
        NativeFunction::ArrayPrototypeSort,
    );
    define_array_prototype_function(
        env.realm(),
        &array_prototype,
        "splice",
        2,
        NativeFunction::ArrayPrototypeSplice,
    );
    define_array_prototype_function(
        env.realm(),
        &array_prototype,
        "toString",
        0,
        NativeFunction::ArrayPrototypeToString,
    );
    define_array_prototype_function(
        env.realm(),
        &array_prototype,
        "toLocaleString",
        0,
        NativeFunction::ArrayPrototypeToLocaleString,
    );
    define_array_prototype_function(
        env.realm(),
        &array_prototype,
        "toReversed",
        0,
        NativeFunction::ArrayPrototypeToReversed,
    );
    define_array_prototype_function(
        env.realm(),
        &array_prototype,
        "toSpliced",
        2,
        NativeFunction::ArrayPrototypeToSpliced,
    );
    define_array_prototype_function(
        env.realm(),
        &array_prototype,
        "toSorted",
        1,
        NativeFunction::ArrayPrototypeToSorted,
    );
    define_array_prototype_function(
        env.realm(),
        &array_prototype,
        "unshift",
        1,
        NativeFunction::ArrayPrototypeUnshift,
    );
    define_array_prototype_function(
        env.realm(),
        &array_prototype,
        "values",
        0,
        NativeFunction::ArrayPrototypeValues,
    );
    symbol::define_well_known_iterator_alias(env, &array_prototype, "values");
    // Share %Array.prototype.values% so an arguments object's
    // `[Symbol.iterator]` is the same function object (spec %ArrayProto_values%).
    if let Some(values) = array_prototype.own_property("values")
        && let crate::ValueView::Function(values_fn) = (values.value).view()
    {
        env.realm().initialize_array_proto_values(values_fn.clone());
    }
    define_array_prototype_function(
        env.realm(),
        &array_prototype,
        "with",
        2,
        NativeFunction::ArrayPrototypeWith,
    );
    define_array_unscopables(env, &array_prototype);
    array_function.define_property(
        "prototype".to_owned(),
        Property::fixed_non_enumerable(Value::object(array_prototype.clone())),
    );
    symbol::define_species_accessor(env, &array_function);
    define_array_function(&array_function, "from", 1, NativeFunction::ArrayFrom);
    define_array_function(
        &array_function,
        "fromAsync",
        1,
        NativeFunction::ArrayFromAsync,
    );
    define_array_function(&array_function, "isArray", 1, NativeFunction::ArrayIsArray);
    define_array_function(&array_function, "of", 0, NativeFunction::ArrayOf);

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
    let array_value = Value::function(array_function);
    env.insert_realm("Array".to_owned(), array_value.clone());
    if let crate::ValueView::Object(global_object) = global_this.view() {
        global_object.define_non_enumerable("Array".to_owned(), array_value);
    }
}

fn define_array_prototype_function(
    realm: &crate::function::Realm,
    prototype: &ObjectRef,
    key: &str,
    length: usize,
    native: NativeFunction,
) {
    prototype.define_non_enumerable(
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

fn define_array_function(function: &Function, key: &str, length: usize, native: NativeFunction) {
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

fn define_array_unscopables(env: &crate::context::Context<'_>, prototype: &ObjectRef) {
    let Some(symbol) = symbol::unscopables_symbol(env) else {
        return;
    };

    let unscopables = ObjectRef::new(HashMap::new(), env.realm().atoms());
    for key in [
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
    ] {
        unscopables.define_property(key.to_owned(), Property::enumerable(Value::boolean(true)));
    }

    prototype.define_symbol_property(
        symbol,
        Property::data(Value::object(unscopables), false, false, true),
    );
}
