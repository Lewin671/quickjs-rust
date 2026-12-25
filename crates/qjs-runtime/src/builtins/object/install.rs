use std::collections::HashMap;

use crate::builtins::install::{
    BuiltinMethod, install_function_methods_with_extras, install_global_binding,
};
use crate::{Function, NativeFunction, ObjectRef, Property, Value};

const OBJECT_PROTOTYPE_METHODS: &[BuiltinMethod] = &[
    BuiltinMethod::new(
        "hasOwnProperty",
        1,
        NativeFunction::ObjectPrototypeHasOwnProperty,
    ),
    BuiltinMethod::new(
        "isPrototypeOf",
        1,
        NativeFunction::ObjectPrototypeIsPrototypeOf,
    ),
    BuiltinMethod::new(
        "propertyIsEnumerable",
        1,
        NativeFunction::ObjectPrototypePropertyIsEnumerable,
    ),
    BuiltinMethod::new(
        "toLocaleString",
        0,
        NativeFunction::ObjectPrototypeToLocaleString,
    ),
    BuiltinMethod::new("toString", 0, NativeFunction::ObjectPrototypeToString),
    BuiltinMethod::new("valueOf", 0, NativeFunction::ObjectPrototypeValueOf),
    BuiltinMethod::new(
        "__defineGetter__",
        2,
        NativeFunction::ObjectPrototypeDefineGetter,
    ),
    BuiltinMethod::new(
        "__defineSetter__",
        2,
        NativeFunction::ObjectPrototypeDefineSetter,
    ),
    BuiltinMethod::new(
        "__lookupGetter__",
        1,
        NativeFunction::ObjectPrototypeLookupGetter,
    ),
    BuiltinMethod::new(
        "__lookupSetter__",
        1,
        NativeFunction::ObjectPrototypeLookupSetter,
    ),
];

const OBJECT_STATIC_METHODS: &[BuiltinMethod] = &[
    BuiltinMethod::new("assign", 2, NativeFunction::ObjectAssign),
    BuiltinMethod::new("create", 2, NativeFunction::ObjectCreate),
    BuiltinMethod::new("defineProperty", 3, NativeFunction::ObjectDefineProperty),
    BuiltinMethod::new(
        "defineProperties",
        2,
        NativeFunction::ObjectDefineProperties,
    ),
    BuiltinMethod::new("getPrototypeOf", 1, NativeFunction::ObjectGetPrototypeOf),
    BuiltinMethod::new(
        "getOwnPropertyDescriptor",
        2,
        NativeFunction::ObjectGetOwnPropertyDescriptor,
    ),
    BuiltinMethod::new(
        "getOwnPropertyDescriptors",
        1,
        NativeFunction::ObjectGetOwnPropertyDescriptors,
    ),
    BuiltinMethod::new(
        "getOwnPropertyNames",
        1,
        NativeFunction::ObjectGetOwnPropertyNames,
    ),
    BuiltinMethod::new(
        "getOwnPropertySymbols",
        1,
        NativeFunction::ObjectGetOwnPropertySymbols,
    ),
    BuiltinMethod::new("fromEntries", 1, NativeFunction::ObjectFromEntries),
    BuiltinMethod::new("groupBy", 2, NativeFunction::ObjectGroupBy),
    BuiltinMethod::new("freeze", 1, NativeFunction::ObjectFreeze),
    BuiltinMethod::new("hasOwn", 2, NativeFunction::ObjectHasOwn),
    BuiltinMethod::new("is", 2, NativeFunction::ObjectIs),
    BuiltinMethod::new("isExtensible", 1, NativeFunction::ObjectIsExtensible),
    BuiltinMethod::new("isFrozen", 1, NativeFunction::ObjectIsFrozen),
    BuiltinMethod::new("isSealed", 1, NativeFunction::ObjectIsSealed),
    BuiltinMethod::new(
        "preventExtensions",
        1,
        NativeFunction::ObjectPreventExtensions,
    ),
    BuiltinMethod::new("seal", 1, NativeFunction::ObjectSeal),
    BuiltinMethod::new("setPrototypeOf", 2, NativeFunction::ObjectSetPrototypeOf),
    BuiltinMethod::new("entries", 1, NativeFunction::ObjectEntries),
    BuiltinMethod::new("keys", 1, NativeFunction::ObjectKeys),
    BuiltinMethod::new("values", 1, NativeFunction::ObjectValues),
];

#[cold]
#[inline(never)]
pub(crate) fn install_object(
    env: &mut crate::context::Context<'_>,
    global_this: &Value,
) -> ObjectRef {
    let realm = env.realm();
    let object_prototype = ObjectRef::new(HashMap::new(), realm.atoms());
    object_prototype.mark_immutable_prototype_exotic();
    realm.initialize_object_prototype(object_prototype.clone());

    let function_prototype =
        Function::new_native_static(Some(""), 0, NativeFunction::FunctionPrototype, false, realm);
    function_prototype
        .set_internal_prototype_slot(Some(crate::Prototype::Object(object_prototype.clone())))
        .expect("bootstrap prototype");
    realm.initialize_function_prototype(crate::Prototype::Function(function_prototype));

    let object_function =
        Function::new_native_without_prototype("Object", 1, NativeFunction::Object, realm);

    let mut proto_entries = Vec::with_capacity(OBJECT_PROTOTYPE_METHODS.len() + 2);
    proto_entries.push((
        "constructor",
        Property::non_enumerable(Value::function(object_function.clone())),
    ));
    for method in OBJECT_PROTOTYPE_METHODS {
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
    proto_entries.push((
        "__proto__",
        Property::accessor(
            Some(Value::function(Function::new_native_static(
                Some("get __proto__"),
                0,
                NativeFunction::ObjectPrototypeGetProto,
                false,
                realm,
            ))),
            Some(Value::function(Function::new_native_static(
                Some("set __proto__"),
                1,
                NativeFunction::ObjectPrototypeSetProto,
                false,
                realm,
            ))),
            false,
            true,
        ),
    ));
    object_prototype.define_builtin_properties(proto_entries);

    install_function_methods_with_extras(
        &object_function,
        vec![(
            "prototype",
            Property::fixed_non_enumerable(Value::object(object_prototype.clone())),
        )],
        OBJECT_STATIC_METHODS,
        Vec::new(),
        realm,
    );

    install_global_binding(env, global_this, "Object", Value::function(object_function));
    object_prototype
}
